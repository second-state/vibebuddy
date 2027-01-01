mod account;
mod activity;
mod app_server;
mod ci;
mod agent_hooks;
mod antigravity_log;
mod claude_hooks;
mod codex_hooks;
mod config;
mod edition;
mod identity;
mod lan;
mod noise_link;
mod recognition;
mod relay;
mod reply_audio;
mod resident;
mod reply_voice;
mod resident_claude;
mod link_alert;
mod local_speech;
mod local_voice;
mod making;
mod model_files;
mod occasions;
mod own_voices;
mod persona;
mod rom_flasher;
mod screenshot;
mod serial_transport;
mod session_titles;
mod source_opener;
mod speech;
mod status;
mod transfer;
mod synthesis;
mod updates;
mod vibeplay;
mod voice;
mod qwen;
mod voice_keys;
mod voice_writer;

use std::convert::Infallible;
use std::env;
use std::io::IsTerminal;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use activity::ActivityTracker;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::StatusCode;
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::routing::{get, post};
use axum::{Json, Router};
use vibebuddy_protocol::{Event, VERSION};
use chrono::Timelike;
use ci::CiWatcher;
use agent_hooks::AgentHook;
use claude_hooks::ClaudeHook;
use codex_hooks::CodexHook;
use config::Config;
use serde::Serialize;
use serial_transport::{DeviceMessage, SerialConfig, SerialTransport, Transport, TransportError};
use session_titles::SessionTitles;
use status::{DaemonInfo, DeviceState, HooksSeen, Operation, OperationKind, OperationState, Status};
use tokio::sync::{Mutex, Notify, broadcast};
use tokio_stream::StreamExt;
use tokio_stream::wrappers::BroadcastStream;
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;
use updates::Updates;

/// Once the last session hangs there are no more hook events; only a periodic sweep can free the screen.
const SWEEP_INTERVAL: Duration = Duration::from_secs(60);
/// Heartbeat interval. The device uses this cadence to judge whether the link is alive; the firmware timeout is three times it.
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);
/// Our firmware reports `DISPLAY READY` about two seconds after a reset.
const FIRMWARE_BOOT_TIMEOUT: Duration = Duration::from_secs(15);
/// Build-time git description, written by `build.rs`.
const BUILD_REVISION: &str = env!("VIBEBUDDY_BUILD");

#[derive(Clone)]
struct AppState {
    transport: Arc<dyn Transport>,
    /// All agents share one aggregator: the device has just one screen and one little buddy.
    activities: Arc<Mutex<ActivityTracker>>,
    /// Session title lookup and cache: Claude app session titles, Codex thread names and Antigravity app titles.
    titles: Arc<Mutex<SessionTitles>>,
    /// What the device looks like right now, pieced together from diagnostic lines.
    device: Arc<Mutex<DeviceState>>,
    hooks_seen: Arc<Mutex<HooksSeen>>,
    config: Arc<Mutex<Config>>,
    config_path: Option<PathBuf>,
    /// Writing a voice pack or flashing firmware; only one at a time.
    operation: Arc<Mutex<Option<Operation>>>,
    /// Broadcast of device messages: operations that wait for an ack, like voice-pack writes and screenshots, each subscribe.
    device_bus: broadcast::Sender<DeviceMessage>,
    /// Pinged whenever the status changes; the status stream pushes a new snapshot on it.
    status_changed: broadcast::Sender<()>,
    /// The app's version, reported to the device with the heartbeat; None when there is no app.
    app_version: Option<String>,
    /// The real serial worker, which must give up the port while flashing; absent in tests.
    serial: Option<Arc<SerialTransport>>,
    /// This computer's pairing key; None when it couldn't be read or made, and then nothing is paired.
    identity: Option<Arc<identity::Identity>>,
    /// Where the Relay is; the update manifest may move it.
    relay: Option<relay::RelayConfig>,
    /// Where the box's key and address are remembered; None in tests unless one sets it, so they never write
    /// over the user's own.
    state_dir: Option<PathBuf>,
    /// The update manifest and the firmware it offers; with no source, nothing is ever checked.
    updates: Arc<Mutex<Updates>>,
    /// "Check for updates" pressed: checks now instead of waiting for the daily one.
    check_updates: Arc<Notify>,
    /// The resident session voice commands go to (ADR-0017); None without a state directory, and in tests
    /// unless one sets it. Present even when switched off, so its hook events are still recognised.
    resident: Option<Arc<resident::Resident>>,
    /// Voice commands from the box (ADR-0017): its recording, and the turn being answered.
    voice: Arc<voice::Voice>,
    /// The box on the cable said `LINK NOISE` since its last `BOX KEY` (ADR-0015).
    noise_seen: Arc<std::sync::atomic::AtomicBool>,
    /// What the App said about the Character pack it last wrote (who lends a custom one, the form of address),
    /// kept in [`persona::RECORD_FILE`] in the state directory.
    written: Arc<Mutex<persona::Written>>,
    /// The connected box's company Character card (ADR-0026), with the box key it came from.
    edition_card: Arc<Mutex<Option<KeptCard>>>,
    /// The person's VibeBuddy account (ADR-0018); unavailable in tests unless one sets it.
    account: Arc<account::Account>,
    /// The user's own keys for spoken replies (ADR-0023); none can be set in tests unless one sets it.
    voice_keys: Arc<voice_keys::VoiceKeys>,
    recognition: Arc<recognition::Recognition>,
    /// The Character's voice for spoken replies, or one on this computer; can't be changed in tests unless one sets it.
    reply_voice: Arc<reply_voice::ReplyVoice>,
    /// Making a Character's line audio (ADR-0023); nothing can be made in tests unless one sets it.
    making: Arc<making::Maker>,
    /// The paired VibePlays, which get a copy of what the box gets (ADR-0025); none in tests unless one sets it.
    vibeplays: Arc<vibeplay::Hub>,
}

impl AppState {
    fn new(
        transport: Arc<dyn Transport>,
        activities: ActivityTracker,
        titles: SessionTitles,
        config_path: Option<PathBuf>,
    ) -> Self {
        let config = config_path
            .as_deref()
            .map(Config::load)
            .unwrap_or_default();
        let (device_bus, _) = broadcast::channel(1024);
        let (status_changed, _) = broadcast::channel(64);
        let account = Arc::new(account::Account::new(None, None, 7331));
        let voice_keys = Arc::new(voice_keys::VoiceKeys::new(None));
        let recognition = Arc::new(recognition::Recognition::new(None, speech::new(account.clone(), voice_keys.clone()), None));
        let reply_voice = Arc::new(reply_voice::ReplyVoice::new(None, voice_keys.clone(), synthesis::new(account.clone(), voice_keys.clone()), Arc::new(synthesis::OwnServer { keys: voice_keys.clone() }), None));
        let (vibeplays, _) = vibeplay::Hub::new(None, None, None, status_changed.clone());
        Self {
            transport,
            activities: Arc::new(Mutex::new(activities)),
            titles: Arc::new(Mutex::new(titles)),
            device: Arc::new(Mutex::new(DeviceState::default())),
            hooks_seen: Arc::new(Mutex::new(HooksSeen::default())),
            config: Arc::new(Mutex::new(config)),
            config_path,
            operation: Arc::new(Mutex::new(None)),
            device_bus,
            status_changed,
            app_version: env::var("VIBEBUDDY_APP_VERSION").ok().filter(|value| !value.is_empty()),
            serial: None,
            identity: None,
            relay: None,
            state_dir: None,
            updates: Arc::new(Mutex::new(Updates::new(None, None))),
            check_updates: Arc::new(Notify::new()),
            resident: None,
            voice: Arc::new(voice::Voice::new(None, None)),
            noise_seen: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            written: Arc::default(),
            edition_card: Arc::default(),
            making: Arc::new(making::Maker::new(None, None, account.clone(), voice_keys.clone(), Arc::new(own_voices::OwnVoices::new(None)))),
            account,
            recognition,
            reply_voice,
            voice_keys,
            vibeplays,
        }
    }

    async fn update_checks_enabled(&self) -> bool {
        self.config.lock().await.check_updates.unwrap_or_else(updates::enabled_by_default)
    }

    fn notify_status(&self) {
        let _ = self.status_changed.send(());
    }

    async fn snapshot(&self) -> Status {
        let mut device = self.device.lock().await.clone();
        device.relay_refused = self.relay.as_ref().and_then(relay::RelayConfig::refused);
        let updates = self.updates.lock().await.status(&device, self.update_checks_enabled().await);
        let (today, activities) = {
            let tracker = self.activities.lock().await;
            (tracker.today(), tracker.summaries())
        };
        Status {
            daemon: DaemonInfo {
                build: build_identity(self.app_version.as_deref()),
                revision: BUILD_REVISION.to_owned(),
                app_version: self.app_version.clone(),
            },
            device,
            today,
            activities,
            hooks: self.hooks_seen.lock().await.clone(),
            operation: self.operation.lock().await.clone(),
            config: self.config.lock().await.clone(),
            updates,
            account: self.account.status(),
            voice_keys: self.voice_keys.status(),
            recognition: self.recognition.status(),
            reply_voice: self.reply_voice.status(),
            making: self.making.status(),
            vibeplays: self.vibeplays.status().await,
        }
    }

    async fn set_operation(&self, operation: Option<Operation>) {
        *self.operation.lock().await = operation;
        self.notify_status();
    }

    async fn save_config(&self, change: impl FnOnce(&mut Config)) {
        let snapshot = {
            let mut config = self.config.lock().await;
            change(&mut config);
            config.clone()
        };
        if let Some(path) = &self.config_path
            && let Err(error) = snapshot.save(path)
        {
            warn!(%error, path = %path.display(), "failed to save config");
        }
        self.notify_status();
    }
}

#[derive(Serialize)]
struct ApiResponse {
    accepted: bool,
    message: String,
}

#[tokio::main]
async fn main() {
    let arguments: Vec<String> = env::args().skip(1).collect();
    if arguments.first().is_some_and(|first| first == "transcribe") {
        let online = || -> Arc<dyn speech::Recognizer> {
            let config = config::config_dir();
            let base = synthesis::service_base(env::var(synthesis::BASE_URL_VARIABLE).ok(), relay::release());
            speech::new(Arc::new(account::Account::new(base, config.as_deref(), 7331)), Arc::new(voice_keys::VoiceKeys::new(config.as_deref())))
        };
        let done = tokio::task::spawn_blocking(move || recognition::transcribe(&arguments[1..], online)).await;
        std::process::exit(match done {
            Ok(Ok(())) => 0,
            Ok(Err(error)) => {
                eprintln!("{error}");
                1
            }
            Err(_) => 1,
        });
    }
    let log_filter = env::var("RUST_LOG")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .and_then(|value| EnvFilter::try_new(value).ok())
        .unwrap_or_else(|| EnvFilter::new("vibebuddyd=info"));
    // Colours only for a terminal: the apps send the log to a file or the journal, where they show as escape codes.
    tracing_subscriber::fmt().with_env_filter(log_filter).with_ansi(std::io::stdout().is_terminal()).init();

    if env::args().nth(1).as_deref() == Some("speak") {
        if let Err(error) = local_voice::speak_to_file(&env::args().skip(2).collect::<Vec<_>>()) {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }

    let bind_address = env::var("VIBEBUDDY_BIND")
        .unwrap_or_else(|_| "127.0.0.1:7331".to_owned())
        .parse::<SocketAddr>()
        .unwrap_or_else(|error| panic!("invalid VIBEBUDDY_BIND: {error}"));
    let identity = match identity::identity_file().map(|path| identity::Identity::load_or_create(&path, identity::computer_name())) {
        Some(Ok(identity)) => Some(Arc::new(identity)),
        Some(Err(error)) => {
            warn!(%error, "no pairing key; boxes won't be paired with this computer");
            None
        }
        None => None,
    };
    let account = Arc::new(account::Account::new(
        synthesis::service_base(env::var(synthesis::BASE_URL_VARIABLE).ok(), relay::release()),
        config::config_dir().as_deref(),
        bind_address.port(),
    ));
    // Read the plan, and whether the Paid plan is offered, once at start: the Apps then don't wait for the account
    // card to ask before they show the Relay switch or VibeBuddy's voices.
    if account.token().is_some() {
        let account = account.clone();
        tokio::task::spawn_blocking(move || {
            if let Err(error) = account.refresh() {
                warn!(%error, "the account couldn't be read at start");
            }
        });
    }
    let mut serial_config = SerialConfig::from_env(known_box_file());
    let mut relay_config = None;
    // Paired, the box can also be reached over the local network when it isn't on the cable (ADR-0012).
    if let (Some(identity), Some(state_dir)) = (&identity, config::state_dir()) {
        serial_config = serial_config.with_lan(lan::LanConfig {
            identity: identity.clone(),
            state_dir,
            fixed_address: std::env::var("VIBEBUDDY_LAN_ADDR").ok(),
            discovery: lan::Discovery::default(),
        });
        // VIBEBUDDY_RELAY_URL points at another Relay, such as `ws://127.0.0.1:8787` under `wrangler dev`.
        let relay = relay::RelayConfig::new(identity.clone(), std::env::var("VIBEBUDDY_RELAY_URL").ok(), relay::release()).with_account(account.clone());
        serial_config = serial_config.with_relay(relay.clone());
        relay_config = Some(relay);
    }
    let pin = serial_config.pin();
    if let Some(pin) = &pin {
        warn!(variable = pin.variable, value = %pin.value, "the serial search is pinned; other boxes are ignored");
    }
    let (serial_transport, device_events) = SerialTransport::spawn(serial_config);
    let serial_transport = Arc::new(serial_transport);
    let transport: Arc<dyn Transport> = serial_transport.clone();
    let activities = match stats_file() {
        Some(path) => ActivityTracker::with_stats_file(path),
        None => ActivityTracker::default(),
    };
    let mut state = AppState::new(
        transport,
        activities,
        SessionTitles::from_home(),
        config::config_file(),
    );
    serial_transport.set_relay_enabled(state.config.lock().await.relay);
    state.serial = Some(serial_transport);
    if let Some(identity) = &identity {
        state.device.lock().await.computer_key = Some(identity.public_key());
    }
    state.identity = identity;
    state.relay = relay_config;
    state.account = account;
    state.state_dir = config::state_dir();
    if let Some(dir) = &state.state_dir {
        state.hooks_seen = Arc::new(Mutex::new(HooksSeen::load(&dir.join(HooksSeen::FILE))));
        state.written = Arc::new(Mutex::new(persona::Written::load(&dir.join(persona::RECORD_FILE))));
    }
    state.resident =state.state_dir.as_deref().map(|dir| {
        let forced = resident::enabled_by_env();
        if forced {
            warn!("{}=1 keeps voice commands on", resident::ENABLE_VARIABLE);
        }
        let resident = resident::Resident::new(forced, dir, resident::Launcher::Codex, state.activities.clone());
        Arc::new(match config::config_dir() {
            Some(config) => resident.with_settings_file(config.join(resident::SETTINGS_FILE)),
            None => resident,
        })
    });
    state.voice_keys = Arc::new(voice_keys::VoiceKeys::new(config::config_dir().as_deref()));
    let character = synthesis::new(state.account.clone(), state.voice_keys.clone());
    let server = Arc::new(synthesis::OwnServer { keys: state.voice_keys.clone() });
    let local_voice = local_voice::LocalVoice::new().map(Arc::new);
    state.reply_voice = Arc::new(reply_voice::ReplyVoice::new(config::config_dir().as_deref(), state.voice_keys.clone(), character, server, local_voice));
    let made = config::config_dir().map(|dir| dir.join("characters"));
    if let Some(made) = &made {
        let _ = making::DIR.set(made.clone());
    }
    let own_voices = Arc::new(own_voices::OwnVoices::new(config::config_dir().as_deref()));
    let _ = making::OWN.set((own_voices.clone(), state.voice_keys.clone()));
    state.making = Arc::new(making::Maker::new(
        made,
        state.account.base(),
        state.account.clone(),
        state.voice_keys.clone(),
        own_voices,
    ));
    let local = local_speech::models_dir().map(|dir| {
        let activities = state.activities.clone();
        Arc::new(local_speech::LocalRecognizer::new(dir, Box::new(move || activities.blocking_lock().recent_workspaces())))
    });
    let online = speech::new(state.account.clone(), state.voice_keys.clone());
    state.recognition = Arc::new(recognition::Recognition::new(config::config_dir().as_deref(), online, local));
    state.voice = Arc::new(voice::Voice::new(Some(state.recognition.clone()), state.resident.clone()).with_synthesizer(Some(state.reply_voice.clone())));
    if let Some(resident) = state.resident.clone() {
        let wearing = wearing(&state).await;
        tokio::spawn(async move { resident.warm(&wearing).await });
    }
    state.device.lock().await.pin = pin;
    // VibePlays (ADR-0025): found over mDNS, or at VIBEBUDDY_VIBEPLAY_ADDR, and kept connected once paired.
    let (vibeplays, vibeplay_inbound) = vibeplay::Hub::new(
        state.identity.clone(),
        state.state_dir.clone(),
        env::var(vibeplay::ADDRESS_VARIABLE).ok().filter(|value| !value.is_empty()),
        state.status_changed.clone(),
    );
    state.vibeplays = vibeplays;
    state.updates = Arc::new(Mutex::new(Updates::new(
        updates::Source::configured(),
        config::state_dir().map(|dir| dir.join("updates")),
    )));
    if let (Some(relay), Some(url)) = (&state.relay, state.updates.lock().await.relay_url()) {
        relay.offer(&url);
    }
    if let Some(relay) = &state.relay {
        state.device.lock().await.relay_server = Some(relay.url());
    }
    tokio::spawn(watch_parent());
    tokio::spawn(sweep_expired_activities(state.clone()));
    tokio::spawn(send_heartbeats(state.clone()));
    tokio::spawn(poll_ci(state.clone()));
    tokio::spawn(watch_antigravity_log(state.clone()));
    tokio::spawn(handle_device_events(state.clone(), device_events));
    tokio::spawn(state.vibeplays.clone().run());
    tokio::spawn(handle_vibeplays(state.clone(), vibeplay_inbound));
    tokio::spawn(check_for_updates(state.clone()));
    if let Some(resident) = state.resident.clone() {
        follow_resident_readiness(&state, resident);
    }
    follow_account(&state);
    follow_voice_keys(&state);
    follow_recognition(&state);
    follow_reply_voice(&state);
    follow_making(&state);
    // On macOS the app reports a lost link; elsewhere there is no app, so the daemon does it.
    if !cfg!(target_os = "macos") {
        tokio::spawn(link_alert::watch(state.clone()));
    }
    let app = app(state);
    let listener = tokio::net::TcpListener::bind(bind_address)
        .await
        .unwrap_or_else(|error| panic!("cannot listen on {bind_address}: {error}"));

    info!(address = %bind_address, "vibebuddyd started");
    axum::serve(listener, app)
        .await
        .unwrap_or_else(|error| panic!("HTTP server failed: {error}"));
}

/// Device-to-Mac events currently only allow a K2 click. Open the current activity first; when idle, return the
/// most recent locatable agent/CI source.
async fn handle_device_events(
    state: AppState,
    mut events: tokio::sync::mpsc::Receiver<DeviceMessage>,
) {
    while let Some(message) = events.recv().await {
        publish_device_message(&state, message).await;
    }
}

/// The last line our firmware writes as it boots, `READY vibebuddy-fw <version>`.
const BOOT_DONE_PREFIX: &str = "READY vibebuddy-fw ";

/// Every device message goes through here: update device state, broadcast to operations waiting for acks, and K2 opens the source.
/// Tests inject device messages here too, so it must not depend on the serial port.
async fn publish_device_message(state: &AppState, message: DeviceMessage) {
    let (changed, booted, usb_serial) = {
        let mut device = state.device.lock().await;
        let had_build = device.firmware_build.is_some();
        let changed = device.apply(&message);
        // A box linked and running our firmware speaks; VibePlays then only show (ADR-0025).
        state.vibeplays.set_box_linked(device.connected && device.firmware_build.is_some());
        (changed, !had_build && device.firmware_build.is_some(), device.usb_serial.clone())
    };
    // Our firmware reported its build: this device is the box, so prefer it when others are plugged in too.
    if booted && let (Some(serial), Some(path)) = (usb_serial, known_box_file()) {
        serial_transport::remember_box(&path, &serial);
    }
    if changed {
        state.notify_status();
    }
    // The daily greeting waits for the firmware to report its build: the box restarts when the port
    // opens, and a line sent before it is listening would be lost.
    if booted && let Some(greeting) = state.activities.lock().await.daily_greeting() {
        send_event(state, greeting);
    }
    // A box that reports its key can pair, and one at the end of this cable is ours to pair with
    // (ADR-0012). Pairing again is harmless: the box only writes flash when something changed.
    // Over the network the box refuses pairing, and what it says there isn't news about the cable.
    let on_cable = !state.device.lock().await.network;
    // The box says `LINK NOISE` just before `BOX KEY` when it links off the cable only through a Noise session
    // (ADR-0015); from then on this computer never links to it in the clear. Only the cable is believed, both ways.
    if let DeviceMessage::Line(line) = &message
        && on_cable
    {
        use std::sync::atomic::Ordering;
        if line.trim() == "LINK NOISE" {
            state.noise_seen.store(true, Ordering::Relaxed);
        } else if let Some(key) = line.strip_prefix(status::BOX_KEY_PREFIX)
            && let Some(dir) = &state.state_dir
        {
            let memory = noise_link::Memory::new(dir);
            match lan::decode_key(key.trim()) {
                Some(key) if state.noise_seen.swap(false, Ordering::Relaxed) => memory.learned(&key),
                _ => memory.forget(),
            }
        }
    }
    if let DeviceMessage::Line(line) = &message
        && on_cable
        && let Some(key) = line.strip_prefix(status::BOX_KEY_PREFIX)
        && let Some(identity) = &state.identity
    {
        send_event(state, pair_command(identity));
        send_event(state, device_command("device.pairs"));
        // The box uses the Relay its computer on the cable uses, so a development build and its box
        // meet on staging and a release and its box on production (docs/relay-protocol.md, "Which Relay").
        if let Some(url) = state.relay.as_ref().and_then(relay::RelayConfig::for_box) {
            let mut event = device_command("device.relay.set");
            event.extra.insert("url".to_owned(), url.into());
            send_event(state, event);
        }
        // Remembered so the box can be found and checked over the network later (ADR-0012). Only from the cable:
        // a key reported over the network or the Relay could be anyone's, and a new key after the box made itself
        // a new identity is believed only from the box itself (#122).
        if let Some(dir) = &state.state_dir {
            lan::remember(&lan::box_key_file(dir), key.trim());
        }
    }
    if let DeviceMessage::Line(line) = &message
        && on_cable
        && let Some(address) = line.strip_prefix(WIFI_ADDRESS_PREFIX)
        && let Some(dir) = &state.state_dir
    {
        lan::remember(&lan::box_address_file(dir), address.trim());
    }
    if let DeviceMessage::Line(line) = &message {
        handle_voice_line(state, line).await;
    }
    if matches!(message, DeviceMessage::BridgeRate { .. }) {
        offer_voice_again(state).await;
    }
    let _ = state.device_bus.send(message.clone());
    // Ask right after connecting; the device reports its mode, firmware build and voice again. Ask again when the box
    // finished booting: after a firmware update over the link it restarts while the bridge's port stays open, and
    // what it says at boot leaves out its mode, screens and decoration.
    let booted_again = matches!(&message, DeviceMessage::Line(line) if line.starts_with(BOOT_DONE_PREFIX));
    if booted_again
        || matches!(message, DeviceMessage::Connected { .. } | DeviceMessage::ConnectedNetwork { .. } | DeviceMessage::ConnectedRelay { .. })
    {
        send_event(state, device_command("device.hello"));
        // Then this computer's cards, which replace any the box kept from another computer.
        let screen = {
            let mut tracker = state.activities.lock().await;
            let mut screen = tracker.current_screen();
            tracker.stamp_live_fields(&mut screen);
            screen
        };
        send_event(state, screen);
    }
    let DeviceMessage::Event(event) = message else {
        return;
    };
    if is_k2_press(&event) {
        open_k2_source(state).await;
    } else if let Some(card) = tapped_card(&event) {
        open_card_source(state, card).await;
    } else if !event.event.starts_with("voice.") && event.event != "echo" {
        info!(event = %event.event, "ignoring unbound device event");
    }
}

/// What the daemon hears from its VibePlays (ADR-0025). None of it goes near the box's link (ADR-0011): a VibePlay
/// that connects gets the screen as it is now, and its K2 and picked card do what the box's do.
async fn handle_vibeplays(state: AppState, mut inbound: tokio::sync::mpsc::UnboundedReceiver<vibeplay::Inbound>) {
    while let Some(message) = inbound.recv().await {
        handle_vibeplay(&state, message).await;
    }
}

async fn handle_vibeplay(state: &AppState, message: vibeplay::Inbound) {
    match message {
        vibeplay::Inbound::Connected(key) => {
            let now = chrono::Local::now();
            state.vibeplays.send_to(&key, &heartbeat_event(&build_identity(state.app_version.as_deref()), now.hour(), local_day(&now)));
            let screen = {
                let mut tracker = state.activities.lock().await;
                let mut screen = tracker.viewer_screen();
                tracker.stamp_live_fields(&mut screen);
                screen
            };
            state.vibeplays.send_to(&key, &screen);
        }
        vibeplay::Inbound::Event(event) => {
            if is_k2_press(&event) {
                open_k2_source(state).await;
            } else if let Some(card) = tapped_card(&event) {
                open_card_source(state, card).await;
            }
        }
    }
}

/// Voice commands (docs/protocol.md, "Voice commands"): offered on every report of the box's build, which follows
/// hello on each new link and every reboot, and taken over native USB, the local network, the Relay and the UART bridge
/// once it runs fast enough: the audio always comes over the link (ADR-0018). On the bridge the offer waits until the
/// box and the serial worker have settled its rate ([`DeviceMessage::BridgeRate`]).
async fn handle_voice_line(state: &AppState, line: &str) -> Option<tokio::task::JoinHandle<()>> {
    if line.contains(serial_transport::BUILD_MARKER)
        && let Some(event) = voice_offer(state).await
    {
        // Off with a reason too, so the box can show it before anyone speaks.
        send_event(state, event);
    }
    if !line.starts_with("VOICE ") {
        return None;
    }
    state.voice.handle_line(line, &state.transport, &wearing(state).await)
}

/// What to tell the box about voice now: None when voice isn't set up on this computer, or while the bridge's rate
/// isn't settled yet. On the bridge at 115200 voice is off, for `slow_link`, whatever else holds.
async fn voice_offer(state: &AppState) -> Option<Event> {
    let availability = state.voice.availability();
    if availability == voice::Availability::Unset {
        return None;
    }
    let device = state.device.lock().await.clone();
    if !device.bridge {
        return Some(voice::available_event(availability));
    }
    match device.bridge_baud {
        None => {
            info!("voice waits for the UART bridge's rate to settle");
            None
        }
        Some(serial_transport::FAST_BAUD_RATE) => Some(voice::available_event(availability)),
        Some(_) => {
            info!(firmware_switches = device.bridge_switches, "voice commands off: the UART bridge runs at 115200, too slow for the audio");
            Some(voice::slow_link_event(device.bridge_switches))
        }
    }
}

/// Why voice commands can't be taken right now, for the Conversation tab: the bridge at 115200 (`bridge_firmware`
/// when the firmware can't move it, `bridge_slow` when moving it failed), or the recognizer's refusal (`signed_out`,
/// `own_key`). The resident session not being ready is the tab's `problem` already.
async fn voice_off(state: &AppState) -> Option<String> {
    let device = state.device.lock().await.clone();
    if device.connected && device.bridge && device.bridge_baud.is_some_and(|baud| baud != serial_transport::FAST_BAUD_RATE) {
        return Some(if device.bridge_switches { "bridge_slow" } else { "bridge_firmware" }.to_owned());
    }
    match state.voice.availability() {
        voice::Availability::Off(reason) if reason != "not_ready" => Some(reason.to_owned()),
        _ => None,
    }
}

/// What the buddy wears for spoken replies: the Character the box reported wearing, before it has the one last
/// written to it, with what the App said when it wrote it (a custom Character's lender, the form of address).
async fn wearing(state: &AppState) -> persona::Wearing {
    let reported = state.device.lock().await.voice.clone();
    let id = match reported {
        Some(id) => Some(id),
        None => state.config.lock().await.voice.clone(),
    };
    persona::Wearing::of(id, &*state.written.lock().await)
}

/// Tells a box that has reported its build whether voice is on now, and if not why, after the resident session's
/// readiness or the account flipped (the user's Codex installed or gone, signed in or out), or the UART bridge's rate
/// settled. Told `false`, a long K0 gives up the
/// Pomodoro phase as it did before voice.
async fn offer_voice_again(state: &AppState) {
    let booted = {
        let device = state.device.lock().await;
        device.connected && device.firmware_build.is_some()
    };
    if booted && let Some(event) = voice_offer(state).await {
        info!(on = ?event.extra.get("on"), "telling the box whether voice is on");
        send_event(state, event);
    }
}

/// Signing in or out, here or by the service refusing the session, changes the status and whether voice works.
fn follow_account(state: &AppState) {
    let mut changes = state.account.watch();
    let follower = state.clone();
    tokio::spawn(async move {
        while changes.changed().await.is_ok() {
            follower.notify_status();
            offer_voice_again(&follower).await;
        }
    });
    // The plan and the voice credit are only shown.
    let mut details = state.account.watch_details();
    let follower = state.clone();
    tokio::spawn(async move {
        while details.changed().await.is_ok() {
            follower.notify_status();
        }
    });
    // So is why the Relay turned this computer away.
    if let Some(relay) = &state.relay {
        let mut refusal = relay.watch_refusal();
        let follower = state.clone();
        tokio::spawn(async move {
            while refusal.changed().await.is_ok() {
                follower.notify_status();
            }
        });
    }
}

/// A provider refusing or taking an own key happens on a reply's or a turn's thread; the status stream hears of it
/// here, and the box, since a speech recognition server set or cleared turns voice on or off.
fn follow_voice_keys(state: &AppState) {
    let mut changes = state.voice_keys.watch();
    let follower = state.clone();
    tokio::spawn(async move {
        while changes.changed().await.is_ok() {
            follower.notify_status();
            offer_voice_again(&follower).await;
        }
    });
}

/// Picking a recognizer, and its models getting ready or failing, change the status and whether voice works. The
/// download's progress is only shown.
fn follow_recognition(state: &AppState) {
    for mut changes in [Some(state.recognition.watch()), state.recognition.watch_model()].into_iter().flatten() {
        let follower = state.clone();
        tokio::spawn(async move {
            let mut told = None;
            while changes.changed().await.is_ok() {
                follower.notify_status();
                let status = follower.recognition.status();
                let now = Some((status.choice, status.model.state));
                if told != now {
                    told = now;
                    offer_voice_again(&follower).await;
                }
            }
        });
    }
}

/// The status shows the voice picked for replies, and how far its model is.
fn follow_reply_voice(state: &AppState) {
    for mut changes in [Some(state.reply_voice.watch()), state.reply_voice.watch_model()].into_iter().flatten() {
        let follower = state.clone();
        tokio::spawn(async move {
            while changes.changed().await.is_ok() {
                follower.notify_status();
            }
        });
    }
}

/// A Character being made reports each line on its own thread; the status stream hears of it here.
fn follow_making(state: &AppState) {
    let mut changes = state.making.watch();
    let follower = state.clone();
    tokio::spawn(async move {
        while changes.changed().await.is_ok() {
            follower.notify_status();
        }
    });
}

/// Checks the resident session's readiness every [`resident::READINESS_TTL`] and tells the box each time it flips.
fn follow_resident_readiness(state: &AppState, resident: Arc<resident::Resident>) {
    let mut flips = resident.watch_ready();
    let follower = state.clone();
    tokio::spawn(async move {
        while flips.changed().await.is_ok() {
            offer_voice_again(&follower).await;
        }
    });
    tokio::spawn(async move {
        loop {
            resident.check_readiness().await;
            tokio::time::sleep(resident::READINESS_TTL).await;
        }
    });
}

async fn open_k2_source(state: &AppState) {
    {
        let sources = state.activities.lock().await.focus_sources();
        if sources.is_empty() {
            info!("K2 pressed, but there is no activity to open");
            return;
        }
        for source in sources {
            // Check a Codex thread still exists first: opening a missing thread by its link gives a blank session.
            // A source focused by its window doesn't need the thread, and on Windows the database may not know it:
            // a WSL session's database is on the Linux side.
            if let Some(thread_id) = source_opener::codex_thread_link(&source)
                && state.titles.lock().await.codex_thread_known(thread_id) == Some(false)
            {
                warn!(%thread_id, "K2 skipped a Codex thread that no longer exists");
                continue;
            }
            match source_opener::open(source).await {
                // Log the link itself: when it jumps to the wrong place, the log should say exactly where it went.
                Ok(link) => {
                    info!(%link, "K2 opened the current activity's source");
                    break;
                }
                Err(error) => warn!(%error, "K2 failed to open source, trying the next candidate"),
            }
        }
    }
}

/// A tap on a task card on a box with a touchscreen (ADR-0019): the card's id.
fn tapped_card(event: &Event) -> Option<&str> {
    (event.event == "focus").then(|| event.extra.get("task").and_then(|value| value.as_str())).flatten()
}

/// Opens the agent behind a tapped card. If it has ended since, or has nothing to open, nothing happens: opening
/// something other than what was tapped would be more confusing than nothing.
async fn open_card_source(state: &AppState, card: &str) {
    let Some(source) = state.activities.lock().await.card_source(card) else {
        info!(%card, "a tapped card's activity is gone or has no source");
        return;
    };
    match source_opener::open(source).await {
        Ok(link) => info!(%link, "opened a tapped card's source"),
        Err(error) => warn!(%error, "failed to open a tapped card's source"),
    }
}

fn is_k2_press(event: &Event) -> bool {
    event.event == "button"
        && event.extra.get("button").and_then(|value| value.as_str()) == Some("K2")
        && event.extra.get("action").and_then(|value| value.as_str()) == Some("press")
}

/// When the app supervises it, the app puts its pid in VIBEBUDDY_PARENT_PID. If the app is force-killed, the daemon
/// is adopted by launchd and its parent pid becomes 1; then exit too, rather than holding the serial port and HTTP port so
/// the next app can't start. macOS has no prctl(PR_SET_PDEATHSIG), so this has to poll.
#[cfg(unix)]
async fn watch_parent() {
    let Some(expected) = env::var("VIBEBUDDY_PARENT_PID")
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
    else {
        return;
    };
    let mut ticker = tokio::time::interval(Duration::from_secs(2));
    loop {
        ticker.tick().await;
        if std::os::unix::process::parent_id() != expected {
            info!(expected, "the supervising app is gone, exiting too");
            std::process::exit(0);
        }
    }
}

/// Windows never re-parents an orphan, so the parent pid can't tell that the app is gone. Instead a thread holds a
/// handle on the app's process from the start, which also keeps a reused pid from passing for the app, and waits on it.
#[cfg(windows)]
async fn watch_parent() {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    let Some(expected) = env::var("VIBEBUDDY_PARENT_PID")
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
    else {
        return;
    };
    // A plain thread rather than the runtime's blocking pool, which would hold up the runtime's shutdown.
    std::thread::spawn(move || {
        // SAFETY: OpenProcess takes no pointers; a null handle means the process is already gone.
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, expected) };
        if !handle.is_null() {
            // SAFETY: the handle is open until CloseHandle, which is called once.
            unsafe {
                WaitForSingleObject(handle, INFINITE);
                CloseHandle(handle);
            }
        }
        info!(expected, "the supervising app is gone, exiting too");
        std::process::exit(0);
    });
}

/// The daemon's build identifier: the git description plus the binary's own timestamp.
///
/// The timestamp is the executable's mtime, not a compile-time constant. `build.rs` only reruns when its declared
/// dependencies change; when you edit one line and relink, the time recorded at compile time doesn't update, lying to
/// you exactly when you most need it to be accurate.
fn build_identity(app_version: Option<&str>) -> String {
    let built = std::env::current_exe()
        .and_then(|path| path.metadata())
        .and_then(|metadata| metadata.modified())
        .ok()
        .map(|time| {
            chrono::DateTime::<chrono::Local>::from(time)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default();
    build_identity_from(app_version, BUILD_REVISION, &built)
}

/// When the app is present its version comes first: the device's APP row shows the app version plus the build.
fn build_identity_from(app_version: Option<&str>, revision: &str, built: &str) -> String {
    let mut parts = Vec::new();
    if let Some(version) = app_version {
        parts.push(version);
    }
    parts.push(revision);
    parts.push(built);
    parts.join(" ").trim_end().to_owned()
}

/// Where today's stats are stored. Without `HOME`, fall back to in-memory counts so the daemon still starts.
fn stats_file() -> Option<PathBuf> {
    if let Ok(path) = env::var("VIBEBUDDY_STATS_FILE") {
        return Some(PathBuf::from(path));
    }
    Some(config::state_dir()?.join("stats.json"))
}

/// The USB serial number of the device that last proved to be the box.
fn known_box_file() -> Option<PathBuf> {
    Some(config::state_dir()?.join("box-usb-serial"))
}

fn app(state: AppState) -> Router {
    Router::new()
        .route("/v1/events", post(post_event))
        .route("/v1/codex-hooks", post(post_codex_hook))
        .route("/v1/claude-hooks", post(post_claude_hook))
        .route("/v1/agent-hooks", post(post_agent_hook))
        .route("/v1/status", get(get_status))
        .route("/v1/status/stream", get(status_stream))
        .route("/v1/config", get(get_config).put(put_config))
        .route("/v1/device/identify", post(post_identify))
        .route("/v1/device/volume", post(post_volume))
        .route("/v1/device/screens", post(post_screens))
        .route("/v1/device/decoration", post(post_decoration))
        .route("/v1/device/unpair", post(post_unpair))
        .route("/v1/device/takeover", post(post_takeover))
        .route("/v1/device/wifi", post(post_wifi))
        .route("/v1/device/wifi/forget", post(post_wifi_forget))
        .route("/v1/device/wifi/scan", post(post_wifi_scan))
        .route("/v1/device/choice", post(post_choice))
        .route(
            "/v1/device/voice-pack",
            post(post_voice_pack).layer(DefaultBodyLimit::max(4 * 1024 * 1024)),
        )
        .route("/v1/device/screenshot", post(post_screenshot))
        .route("/v1/device/edition", get(get_edition))
        .route("/v1/device/edition/preview", post(post_edition_preview))
        .route("/v1/device/edition/restore", post(post_edition_restore))
        .route("/v1/device/firmware", post(post_firmware))
        .route("/v1/vibeplays/pair", post(post_vibeplay_pair))
        .route("/v1/vibeplays/forget", post(post_vibeplay_forget))
        .route("/v1/daemon/restart", post(post_restart))
        .route("/v1/updates/check", post(post_check_updates))
        .route("/v1/resident", get(get_resident))
        .route("/v1/resident/say", post(post_resident_say))
        .route("/v1/resident/history", get(get_resident_history))
        .route("/v1/resident/on", axum::routing::put(put_resident_on))
        .route("/v1/resident/brain", axum::routing::put(put_resident_brain))
        .route("/v1/resident/anthropic-key", axum::routing::put(put_anthropic_key).delete(delete_anthropic_key))
        .route("/v1/voice-keys", axum::routing::put(put_voice_keys))
        .route("/v1/recognition", axum::routing::put(put_recognition))
        .route("/v1/reply-voice", axum::routing::put(put_reply_voice))
        .route("/v1/voices", get(get_voices).post(post_voice))
        .route("/v1/voices/elevenlabs", get(get_elevenlabs_voices))
        .route("/v1/voices/{id}", axum::routing::delete(delete_voice))
        .route("/v1/characters", get(get_characters).post(post_character))
        .route("/v1/characters/presets/{id}/lines", get(get_preset_lines))
        .route("/v1/characters/{id}", axum::routing::delete(delete_character))
        .route("/v1/account", axum::routing::delete(delete_account))
        .route("/v1/account/sign-in", post(post_sign_in))
        .route("/v1/account/callback", get(get_account_callback))
        .route("/v1/account/sign-out", post(post_sign_out))
        .route("/v1/account/refresh", post(post_account_refresh))
        .route("/v1/account/upgrade", post(post_upgrade))
        .route("/v1/account/manage-plan", post(post_manage_plan))
        .with_state(state)
}

/// Capture the box's current screen and return a PNG. Refused while writing a voice pack or flashing: screenshot lines would crowd out acks.
async fn post_screenshot(State(state): State<AppState>) -> axum::response::Response {
    use axum::response::IntoResponse;
    if matches!(&*state.operation.lock().await, Some(current) if current.state == OperationState::Running) {
        return (StatusCode::CONFLICT, "another device operation is in progress").into_response();
    }
    let bus = state.device_bus.subscribe();
    let silence = screenshot::silence_timeout(state.device.lock().await.bridge);
    match screenshot::capture(state.transport.clone(), bus, silence).await {
        Ok(frame) => match screenshot::encode_png(&frame) {
            Ok(png) => ([(axum::http::header::CONTENT_TYPE, "image/png")], png).into_response(),
            Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, error).into_response(),
        },
        Err(error) => {
            // Without this line a box that ignores the request leaves no trace at all.
            warn!(%error, "screenshot failed");
            (StatusCode::BAD_GATEWAY, error).into_response()
        }
    }
}

/// A box's card and the box key it came from.
type KeptCard = (Option<String>, edition::Card);

fn no_edition() -> axum::response::Response {
    use axum::response::IntoResponse;
    (StatusCode::NOT_FOUND, Json(ApiResponse { accepted: false, message: "the box has no company edition".to_owned() })).into_response()
}

/// The connected box's company Character card (ADR-0026). The box is asked once; the card is kept while the same box,
/// with the same edition, stays connected.
async fn get_edition(State(state): State<AppState>) -> axum::response::Response {
    use axum::response::IntoResponse;
    let (edition, box_key) = {
        let device = state.device.lock().await;
        (device.edition.clone(), device.box_key.clone())
    };
    let Some(edition) = edition else { return no_edition() };
    if let Some((key, card)) = &*state.edition_card.lock().await
        && *key == box_key
        && card.id == edition.id
    {
        return Json(card.clone()).into_response();
    }
    if matches!(&*state.operation.lock().await, Some(current) if current.state == OperationState::Running) {
        return (StatusCode::CONFLICT, "another device operation is in progress").into_response();
    }
    match edition::fetch_card(state.transport.clone(), state.device_bus.subscribe()).await {
        Ok(card) => {
            *state.edition_card.lock().await = Some((box_key, card.clone()));
            Json(card).into_response()
        }
        Err(error) => {
            warn!(%error, "edition card failed");
            (StatusCode::BAD_GATEWAY, error).into_response()
        }
    }
}

/// The box plays the company Character's line.
async fn post_edition_preview(State(state): State<AppState>) -> axum::response::Response {
    use axum::response::IntoResponse;
    if state.device.lock().await.edition.is_none() {
        return no_edition();
    }
    match edition::preview(&state.transport) {
        Ok(()) => (StatusCode::ACCEPTED, Json(ApiResponse { accepted: true, message: "playing".to_owned() })).into_response(),
        Err(error) => (StatusCode::SERVICE_UNAVAILABLE, Json(ApiResponse { accepted: false, message: error })).into_response(),
    }
}

/// The box puts its company Character back on, copied from its own edition partition. It runs in the background,
/// with progress in the status as a Character pack write.
async fn post_edition_restore(State(state): State<AppState>) -> axum::response::Response {
    use axum::response::IntoResponse;
    let Some(edition) = state.device.lock().await.edition.clone() else { return no_edition() };
    if let Some(refused) = begin_operation(&state, OperationKind::VoicePack, format!("restoring {}", edition.id)).await {
        return refused.into_response();
    }
    let bus = state.device_bus.subscribe();
    let task_state = state.clone();
    tokio::spawn(async move {
        let progress_state = task_state.clone();
        let result = edition::restore(task_state.transport.clone(), bus, move |fraction| report_progress(&progress_state, fraction, None)).await;
        let operation = match result {
            Ok(voice) => {
                info!(%voice, "company Character restored");
                task_state.save_config(|config| config.voice = Some(voice.clone())).await;
                // A company Character is nobody's custom one and has no form of address (docs/characters.md).
                let record = persona::Written { id: Some(voice.clone()), lender: None, address: None };
                if let Some(dir) = &task_state.state_dir
                    && let Err(error) = record.save(&dir.join(persona::RECORD_FILE))
                {
                    warn!(%error, "failed to save what the App said about the Character");
                }
                *task_state.written.lock().await = record;
                Operation { kind: OperationKind::VoicePack, state: OperationState::Done, progress: 1.0, message: format!("wrote {voice}") }
            }
            Err(error) => {
                warn!(%error, "company Character restore failed");
                Operation { kind: OperationKind::VoicePack, state: OperationState::Failed, progress: 0.0, message: error }
            }
        };
        task_state.set_operation(Some(operation)).await;
    });
    (StatusCode::ACCEPTED, Json(ApiResponse { accepted: true, message: format!("started restoring {}", edition.id) })).into_response()
}

async fn get_status(State(state): State<AppState>) -> Json<Status> {
    Json(state.snapshot().await)
}

/// SSE: push one snapshot on connect, then a full snapshot whenever the status changes.
async fn status_stream(
    State(state): State<AppState>,
) -> Sse<impl tokio_stream::Stream<Item = Result<SseEvent, Infallible>>> {
    let changes = BroadcastStream::new(state.status_changed.subscribe()).map(|_| ());
    let stream = tokio_stream::once(()).chain(changes).then(move |()| {
        let state = state.clone();
        async move {
            let status = state.snapshot().await;
            let data = serde_json::to_string(&status).unwrap_or_default();
            Ok(SseEvent::default().event("status").data(data))
        }
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
}

async fn get_config(State(state): State<AppState>) -> Json<Config> {
    Json(state.config.lock().await.clone())
}

/// At start, once a day, and when asked. The first check waits a little, so the box has reported the firmware
/// version that goes with the request; being asked doesn't wait.
async fn check_for_updates(state: AppState) {
    let mut wait = Duration::from_secs(30);
    loop {
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = state.check_updates.notified() => {}
        }
        if state.update_checks_enabled().await {
            check_once(&state).await;
        }
        wait = updates::CHECK_EVERY;
    }
}

async fn check_once(state: &AppState) {
    let Some(source) = state.updates.lock().await.source.clone() else { return };
    let firmware_version = state.device.lock().await.firmware_version.clone();
    let fetched = tokio::task::spawn_blocking(move || updates::fetch(&source, env!("CARGO_PKG_VERSION"), firmware_version.as_deref()))
        .await
        .unwrap_or_else(|error| Err(error.to_string()));
    let wanted = match fetched {
        Ok((text, manifest)) => {
            let mut updates = state.updates.lock().await;
            let accepted = updates.accept(&text, manifest).map(|firmware| (firmware, updates.firmware_root()));
            if let (Some(relay), Some(url)) = (&state.relay, updates.relay_url()) {
                relay.offer(&url);
                state.device.lock().await.relay_server = Some(relay.url());
            }
            accepted
        }
        Err(error) => Err(error),
    };
    let error = match wanted {
        Ok((Some(firmware), Some(root))) => {
            let version = firmware.download.version.clone();
            let downloaded = tokio::task::spawn_blocking(move || updates::download(&firmware, &root))
                .await
                .unwrap_or_else(|error| Err(error.to_string()));
            match downloaded {
                Ok(dir) => {
                    info!(%version, dir = %dir.display(), "downloaded firmware");
                    None
                }
                Err(error) => Some(error),
            }
        }
        Ok(_) => None,
        Err(error) => Some(error),
    };
    if let Some(error) = &error {
        warn!(%error, "update check failed");
    }
    state.updates.lock().await.finish(error);
    state.notify_status();
}

async fn post_check_updates(State(state): State<AppState>) -> (StatusCode, Json<ApiResponse>) {
    if !state.update_checks_enabled().await || state.updates.lock().await.source.is_none() {
        return (StatusCode::CONFLICT, Json(ApiResponse { accepted: false, message: "update checks are off".to_owned() }));
    }
    state.check_updates.notify_one();
    (StatusCode::ACCEPTED, Json(ApiResponse { accepted: true, message: "checking for updates".to_owned() }))
}

async fn put_config(State(state): State<AppState>, Json(config): Json<Config>) -> Json<Config> {
    if let Some(serial) = &state.serial {
        serial.set_relay_enabled(config.relay);
    }
    state.save_config(|current| *current = config).await;
    Json(state.config.lock().await.clone())
}

fn device_command(name: &str) -> Event {
    Event::named(name)
}

/// The address the box got on Wi-Fi, which it reports over the cable.
const WIFI_ADDRESS_PREFIX: &str = "WIFI ADDRESS ";

fn pair_command(identity: &identity::Identity) -> Event {
    let mut event = device_command("device.pair");
    event.extra.insert("key".to_owned(), identity.public_key().into());
    event.extra.insert("name".to_owned(), identity.name.clone().into());
    event
}

/// Only one operation can run on the device at a time: returns None once the slot is taken, otherwise a 409 for the caller.
async fn begin_operation(
    state: &AppState,
    kind: OperationKind,
    message: String,
) -> Option<(StatusCode, Json<ApiResponse>)> {
    let mut operation = state.operation.lock().await;
    if matches!(&*operation, Some(current) if current.state == OperationState::Running) {
        return Some((
            StatusCode::CONFLICT,
            Json(ApiResponse { accepted: false, message: "another device operation is in progress".to_owned() }),
        ));
    }
    *operation = Some(Operation { kind, state: OperationState::Running, progress: 0.0, message });
    drop(operation);
    state.notify_status();
    None
}

/// Report progress from a blocking thread or the write loop. Only written while the operation is running: a late callback
/// after completion must not turn 100% back.
fn report_progress(state: &AppState, fraction: f32, message: Option<String>) {
    let state = state.clone();
    tokio::spawn(async move {
        if let Some(operation) = state.operation.lock().await.as_mut()
            && operation.state == OperationState::Running
        {
            operation.progress = fraction;
            if let Some(message) = message {
                operation.message = message;
            }
        }
        state.notify_status();
    });
}

/// Changes only what a running operation says, as when an update waits for the link.
fn report_message(state: &AppState, message: &str) {
    let state = state.clone();
    let message = message.to_owned();
    tokio::spawn(async move {
        if let Some(operation) = state.operation.lock().await.as_mut()
            && operation.state == OperationState::Running
        {
            operation.message = message;
        }
        state.notify_status();
    });
}

async fn post_identify(State(state): State<AppState>) -> (StatusCode, Json<ApiResponse>) {
    post_event(State(state), Json(device_command("device.identify"))).await
}

/// Matches the firmware's `AGENT_AUDIO_VOLUME_MIN/MAX`: the floor is above zero; muting has its own button and isn't persisted.
const VOLUME_RANGE: std::ops::RangeInclusive<u8> = 20..=100;

#[derive(serde::Deserialize)]
struct VolumeRequest {
    level: u8,
    /// Have the box play "task complete" at the new volume, so the slider isn't adjusted blind.
    #[serde(default)]
    preview: bool,
}

/// Set the volume: out-of-range values are rejected rather than adjusted for the user. The device answers with a `VOLUME` line
/// once applied, the status volume follows, and the app always shows the value on the box.
async fn post_volume(
    State(state): State<AppState>,
    Json(request): Json<VolumeRequest>,
) -> (StatusCode, Json<ApiResponse>) {
    if !VOLUME_RANGE.contains(&request.level) {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiResponse {
                accepted: false,
                message: format!("volume must be between {} and {}", VOLUME_RANGE.start(), VOLUME_RANGE.end()),
            }),
        );
    }
    let mut event = device_command("device.volume");
    event.extra.insert("level".to_owned(), request.level.into());
    if request.preview {
        event.extra.insert("preview".to_owned(), true.into());
    }
    post_event(State(state), Json(event)).await
}

/// The sets of screens the box can draw (ADR-0021).
const SCREEN_STYLES: [&str; 2] = ["robot", "korekore"];

#[derive(serde::Deserialize)]
struct ScreensRequest {
    style: String,
}

/// Choose which set of screens the box draws. The box stores the choice and answers with a `SCREENS` line, and the status
/// screens follow it.
async fn post_screens(
    State(state): State<AppState>,
    Json(request): Json<ScreensRequest>,
) -> (StatusCode, Json<ApiResponse>) {
    if !SCREEN_STYLES.contains(&request.style.as_str()) {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiResponse { accepted: false, message: format!("style must be one of {}", SCREEN_STYLES.join(", ")) }),
        );
    }
    let mut event = device_command("device.screens");
    event.extra.insert("style".to_owned(), request.style.into());
    post_event(State(state), Json(event)).await
}

/// The decorations the box can draw over its screens (ADR-0022).
const DECORATIONS: [&str; 3] = ["off", "thanksgiving", "christmas"];

#[derive(serde::Deserialize)]
struct DecorationRequest {
    name: String,
}

/// Choose the decoration the box draws over its screens. The box stores the choice and answers with a `DECORATION`
/// line, and the status decoration follows it.
async fn post_decoration(
    State(state): State<AppState>,
    Json(request): Json<DecorationRequest>,
) -> (StatusCode, Json<ApiResponse>) {
    if !DECORATIONS.contains(&request.name.as_str()) {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiResponse { accepted: false, message: format!("name must be one of {}", DECORATIONS.join(", ")) }),
        );
    }
    let mut event = device_command("device.decoration");
    event.extra.insert("name".to_owned(), request.name.into());
    post_event(State(state), Json(event)).await
}

#[derive(serde::Deserialize)]
struct UnpairRequest {
    key: String,
}

/// Forget another computer on the box. Not this one: it pairs again whenever it is plugged in.
async fn post_unpair(
    State(state): State<AppState>,
    Json(request): Json<UnpairRequest>,
) -> (StatusCode, Json<ApiResponse>) {
    let refusal = {
        let device = state.device.lock().await;
        if device.computer_key.as_deref() == Some(request.key.as_str()) {
            Some("this computer pairs again whenever it is plugged in")
        } else if !device.connected || device.box_key.is_none() {
            Some("no box that can pair is connected")
        } else {
            None
        }
    };
    if let Some(message) = refusal {
        return (StatusCode::CONFLICT, Json(ApiResponse { accepted: false, message: message.to_owned() }));
    }
    let mut event = device_command("device.unpair");
    event.extra.insert("key".to_owned(), request.key.into());
    post_event(State(state), Json(event)).await
}

/// The user chose to take the box from the computer that has it: the next try over the network or the Relay
/// asks for it outright (ADR-0011). Not from another computer's cable, which the box refuses.
async fn post_takeover(State(state): State<AppState>) -> (StatusCode, Json<ApiResponse>) {
    let refusal = {
        let device = state.device.lock().await;
        match &device.busy {
            _ if device.connected => Some("this computer already has the box"),
            Some(busy) if busy.reason == "usb" => Some("the box is on another computer's cable"),
            None => Some("the box isn't linked elsewhere"),
            Some(_) => None,
        }
    };
    if let Some(message) = refusal {
        return (StatusCode::CONFLICT, Json(ApiResponse { accepted: false, message: message.to_owned() }));
    }
    let Some(serial) = &state.serial else {
        return (StatusCode::NOT_IMPLEMENTED, Json(ApiResponse { accepted: false, message: "no link worker".to_owned() }));
    };
    serial.request_takeover();
    (StatusCode::ACCEPTED, Json(ApiResponse { accepted: true, message: "taking the box over".to_owned() }))
}

#[derive(serde::Deserialize)]
struct WifiRequest {
    ssid: String,
    password: String,
}

/// Tells the box which Wi-Fi network to join. Only over the cable: the box refuses it over the network, and
/// firmware that can't pair would show it as agent activity. The password is passed on, never logged or kept.
async fn post_wifi(State(state): State<AppState>, Json(request): Json<WifiRequest>) -> (StatusCode, Json<ApiResponse>) {
    if let Some(refused) = wifi_refusal(&state).await {
        return refused;
    }
    if request.ssid.is_empty() || request.ssid.len() > 32 || request.password.len() > 63 {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiResponse { accepted: false, message: "a network name is 1 to 32 bytes and a password at most 63".to_owned() }),
        );
    }
    let mut event = device_command("device.wifi.set");
    event.extra.insert("ssid".to_owned(), request.ssid.into());
    event.extra.insert("password".to_owned(), request.password.into());
    let response = post_event(State(state.clone()), Json(event)).await;
    if response.1.accepted {
        // The last failure was the old password's: this try says how it went once the box has tried.
        state.device.lock().await.wifi_error = None;
        state.notify_status();
    }
    response
}

#[derive(serde::Deserialize)]
struct ForgetRequest {
    ssid: Option<String>,
}

/// Forgets one network, `{"ssid": "Home"}`, or with no body every network, as an App from before several
/// networks asks. Firmware from before several networks knows one network and forgets it either way.
async fn post_wifi_forget(State(state): State<AppState>, body: axum::body::Bytes) -> (StatusCode, Json<ApiResponse>) {
    let ssid = if body.iter().all(u8::is_ascii_whitespace) {
        None
    } else {
        match serde_json::from_slice::<ForgetRequest>(&body) {
            Ok(request) => request.ssid,
            Err(_) => return (StatusCode::BAD_REQUEST, Json(ApiResponse { accepted: false, message: "expected {\"ssid\": \"name\"}".to_owned() })),
        }
    };
    if let Some(refused) = wifi_refusal(&state).await {
        return refused;
    }
    let mut event = device_command("device.wifi.forget");
    if let Some(ssid) = ssid {
        event.extra.insert("ssid".to_owned(), ssid.into());
    }
    post_event(State(state), Json(event)).await
}

/// Asks the box which networks it can hear; the answer comes back as `device.wifi_seen` in the status.
async fn post_wifi_scan(State(state): State<AppState>) -> (StatusCode, Json<ApiResponse>) {
    if let Some(refused) = wifi_refusal(&state).await {
        return refused;
    }
    post_event(State(state), Json(device_command("device.wifi.scan"))).await
}

async fn wifi_refusal(state: &AppState) -> Option<(StatusCode, Json<ApiResponse>)> {
    let device = state.device.lock().await;
    let message = if !device.connected || device.box_key.is_none() {
        "no box that can join Wi-Fi is connected"
    } else if device.network {
        "the box is linked over Wi-Fi; plug in the cable to change its network"
    } else {
        return None;
    };
    Some((StatusCode::CONFLICT, Json(ApiResponse { accepted: false, message: message.to_owned() })))
}

#[derive(serde::Deserialize)]
struct ChoiceRequest {
    usb_serial: String,
}

/// The user picked which of several devices is the box: remember it as the box, and the serial worker connects
/// to it on its next look around, as it would to a box that had reported our build.
async fn post_choice(
    State(state): State<AppState>,
    Json(request): Json<ChoiceRequest>,
) -> (StatusCode, Json<ApiResponse>) {
    let offered = state.device.lock().await.candidates.iter().any(|candidate| {
        candidate.usb_serial.as_deref().is_some_and(|serial| serial_transport::serials_equal(serial, &request.usb_serial))
    });
    if !offered {
        return (
            StatusCode::CONFLICT,
            Json(ApiResponse { accepted: false, message: "that device isn't one of the candidates".to_owned() }),
        );
    }
    let Some(path) = known_box_file() else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiResponse { accepted: false, message: "no state directory to remember the box in".to_owned() }),
        );
    };
    serial_transport::remember_box(&path, &request.usb_serial);
    info!(usb_serial = %request.usb_serial, "the user chose the box");
    (StatusCode::ACCEPTED, Json(ApiResponse { accepted: true, message: "remembered".to_owned() }))
}

/// What the App may say about a Character pack it writes, which the pack itself doesn't carry: the preset lending a
/// custom Character its voice, persona and lines, and the form of address its lines were made with.
#[derive(Default, serde::Deserialize)]
struct PackQuery {
    lender: Option<String>,
    address: Option<String>,
}

/// Write a voice pack: the request body is the pack itself. The write runs in the background with progress in the status stream.
async fn post_voice_pack(
    State(state): State<AppState>,
    axum::extract::Query(query): axum::extract::Query<PackQuery>,
    body: Bytes,
) -> (StatusCode, Json<ApiResponse>) {
    let Some(voice) = voice_writer::voice_id_of(&body) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiResponse { accepted: false, message: "request body is not a voice pack".to_owned() }),
        );
    };
    if let Some(refused) = begin_operation(&state, OperationKind::VoicePack, format!("writing {voice}")).await {
        return refused;
    }
    let bus = state.device_bus.subscribe();
    let pack = body.to_vec();
    let task_state = state.clone();
    tokio::spawn(async move {
        let progress_state = task_state.clone();
        // Firmware that takes transfers gets the pack that way: windowed, resumable, over any link (ADR-0016).
        let over_the_link = task_state.device.lock().await.transfer;
        let result = if over_the_link {
            let resuming_state = task_state.clone();
            transfer::send_image(
                task_state.transport.clone(),
                bus,
                "character",
                pack,
                move |fraction| report_progress(&progress_state, fraction, None),
                move || report_message(&resuming_state, "waiting for the link to come back"),
            )
            .await
            .and_then(|done| done.extra.get("voice").and_then(|voice| voice.as_str()).map(str::to_owned).ok_or_else(|| "the box didn't say which Character it has".to_owned()))
        } else {
            voice_writer::write_pack(task_state.transport.clone(), bus, pack, move |fraction| {
                report_progress(&progress_state, fraction, None);
            })
            .await
        };
        match result {
            Ok(written) => {
                info!(voice = %written, "voice pack written to device");
                task_state.save_config(|config| config.voice = Some(written.clone())).await;
                let record = persona::Written { id: Some(written.clone()), lender: query.lender, address: query.address };
                if let Some(dir) = &task_state.state_dir
                    && let Err(error) = record.save(&dir.join(persona::RECORD_FILE))
                {
                    warn!(%error, "failed to save what the App said about the Character");
                }
                *task_state.written.lock().await = record;
                task_state
                    .set_operation(Some(Operation {
                        kind: OperationKind::VoicePack,
                        state: OperationState::Done,
                        progress: 1.0,
                        message: format!("wrote {written}"),
                    }))
                    .await;
            }
            Err(error) => {
                warn!(%error, "voice pack write failed");
                task_state
                    .set_operation(Some(Operation {
                        kind: OperationKind::VoicePack,
                        state: OperationState::Failed,
                        progress: 0.0,
                        message: error,
                    }))
                    .await;
            }
        }
    });
    (
        StatusCode::ACCEPTED,
        Json(ApiResponse { accepted: true, message: format!("started writing {voice}") }),
    )
}

#[derive(serde::Deserialize)]
struct FirmwareRequest {
    bootloader: PathBuf,
    partition_table: PathBuf,
    app: PathBuf,
}

/// Flash firmware: the app supplies the three image paths (all inside its bundle); a blank otadata and boot_sel, when the
/// table has them, go with them so the box boots the app just written, not an older image or Muse. The serial worker releases the port,
/// the ROM protocol writes and verifies each segment, then hard-resets and the worker reconnects. Progress goes through the status stream.
async fn post_firmware(
    State(state): State<AppState>,
    Json(request): Json<FirmwareRequest>,
) -> (StatusCode, Json<ApiResponse>) {
    let mut segments = Vec::new();
    for (address, path) in [(0x0_u32, &request.bootloader), (0x8000, &request.partition_table), (0x10000, &request.app)] {
        match std::fs::read(path) {
            Ok(data) if !data.is_empty() => {
                if address == 0x8000 {
                    segments.extend(rom_flasher::blank_otadata(&data));
                    segments.extend(rom_flasher::blank_boot_sel(&data));
                }
                segments.push(rom_flasher::Segment { address, data });
            }
            _ => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(ApiResponse { accepted: false, message: format!("cannot read firmware file {}", path.display()) }),
                );
            }
        }
    }
    let (port, bridge) = {
        let device = state.device.lock().await;
        match &device.port {
            // Firmware that takes images over the link gets one that way, over whichever it is: it can roll back,
            // and it needs no cable (ADR-0016). The bootloader and partition table never change after the OTA layout.
            Some(_) if device.connected && device.transfer => {
                drop(device);
                return update_over_the_link(state, segments).await;
            }
            Some(_) if device.connected && device.network => {
                return (
                    StatusCode::CONFLICT,
                    Json(ApiResponse { accepted: false, message: "the box is linked over Wi-Fi; plug in the cable to flash it".to_owned() }),
                );
            }
            Some(port) if device.connected => (port.clone(), device.bridge),
            _ => {
                return (
                    StatusCode::CONFLICT,
                    Json(ApiResponse { accepted: false, message: "no box connected".to_owned() }),
                );
            }
        }
    };
    let Some(serial) = state.serial.clone() else {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(ApiResponse { accepted: false, message: "no serial worker".to_owned() }),
        );
    };
    if let Some(refused) = begin_operation(&state, OperationKind::Firmware, "releasing the serial port".to_owned()).await {
        return refused;
    }
    let task_state = state.clone();
    tokio::spawn(async move {
        serial.set_suspended(true);
        // Wait until the worker has actually let go of the port.
        tokio::time::sleep(Duration::from_millis(800)).await;
        let progress_state = task_state.clone();
        let result = tokio::task::spawn_blocking(move || {
            let mut report = |fraction: f32, message: &str| {
                report_progress(&progress_state, fraction, Some(message.to_owned()));
            };
            rom_flasher::flash(&port, bridge, &segments, &mut report)
        })
        .await
        .unwrap_or_else(|error| Err(format!("flash task crashed: {error}")));
        if result.is_ok() {
            // Forget the old build before the worker reconnects, so only the new firmware's own report counts as booted.
            task_state.device.lock().await.firmware_build = None;
        }
        serial.set_suspended(false);
        match result {
            Ok(()) => {
                info!("firmware flashed, waiting for the device to restart");
                await_first_boot(&task_state, FIRMWARE_BOOT_TIMEOUT).await;
            }
            Err(error) => {
                warn!(%error, "firmware flash failed");
                let operation = Operation { kind: OperationKind::Firmware, state: OperationState::Failed, progress: 0.0, message: error };
                task_state.set_operation(Some(operation)).await;
            }
        }
    });
    (StatusCode::ACCEPTED, Json(ApiResponse { accepted: true, message: "started flashing".to_owned() }))
}

/// The reset after flashing doesn't always start the new firmware: a box put into download mode by hand (K0 held while
/// plugging in) stays there until it loses power, with a dark screen. Only the firmware's own `DISPLAY READY` proves it
/// booted; until then the flash isn't done, and if it never comes the user has to replug the box. The replug wait has no
/// deadline: a stale `replug` would keep the app's onboarding from ever showing the box as found, however late it boots.
/// How long a box updated over the link may take to come back: restart, Wi-Fi, and the daemon finding it again.
const OTA_BOOT_TIMEOUT: Duration = Duration::from_secs(180);
/// Long enough for an image that fails before confirming itself to restart and be rolled back (seen on a box: about 2 s).
const OTA_SETTLE: Duration = Duration::from_secs(8);

/// Sends the app image over the link (ADR-0016), then waits for the box to come back on it. Success is the box
/// reporting its build again without `FIRMWARE ROLLED BACK`.
async fn update_over_the_link(state: AppState, segments: Vec<rom_flasher::Segment>) -> (StatusCode, Json<ApiResponse>) {
    let Some(image) = segments.into_iter().find(|segment| segment.address == 0x10000).map(|segment| segment.data) else {
        return (StatusCode::BAD_REQUEST, Json(ApiResponse { accepted: false, message: "no app image".to_owned() }));
    };
    if let Some(refused) = begin_operation(&state, OperationKind::Firmware, "sending the firmware to the box".to_owned()).await {
        return refused;
    }
    let task_state = state.clone();
    tokio::spawn(async move {
        let bus = task_state.device_bus.subscribe();
        let progress_state = task_state.clone();
        let resuming_state = task_state.clone();
        let result = transfer::send_image(
            task_state.transport.clone(),
            bus,
            "firmware",
            image,
            move |fraction| report_progress(&progress_state, fraction * 0.95, Some("sending the firmware to the box".to_owned())),
            move || report_message(&resuming_state, "waiting for the link to come back"),
        )
        .await;
        let firmware = |state, progress, message: &str| Some(Operation { kind: OperationKind::Firmware, state, progress, message: message.to_owned() });
        if let Err(error) = result {
            warn!(%error, "firmware update over the link failed");
            task_state.set_operation(firmware(OperationState::Failed, 0.0, &error)).await;
            return;
        }
        info!("firmware sent over the link, waiting for the box to restart");
        // Forget the old build, so only what the box reports after its restart counts.
        task_state.device.lock().await.firmware_build = None;
        task_state.set_operation(firmware(OperationState::Running, 0.95, "waiting for the box to restart")).await;
        if !wait_for_firmware_build(&task_state, OTA_BOOT_TIMEOUT).await {
            task_state.set_operation(firmware(OperationState::Failed, 0.0, "the box didn't come back after the update")).await;
            return;
        }
        // On the cable the new image reports its build before it confirms itself; one that fails in between restarts
        // at once, and the bootloader goes back. Over the network the box is reached only after it confirmed. So the
        // answer that counts is the one after a short wait, and the rollback comes right after its build.
        tokio::time::sleep(OTA_SETTLE).await;
        if !wait_for_firmware_build(&task_state, OTA_BOOT_TIMEOUT).await {
            task_state.set_operation(firmware(OperationState::Failed, 0.0, "the box didn't come back after the update")).await;
            return;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        if task_state.device.lock().await.rolled_back {
            warn!("the new firmware didn't confirm itself; the box went back");
            task_state.set_operation(firmware(OperationState::Failed, 0.0, "the update didn't take; the box went back to its previous firmware")).await;
        } else {
            task_state.set_operation(firmware(OperationState::Done, 1.0, "updated, box restarted")).await;
        }
    });
    (StatusCode::ACCEPTED, Json(ApiResponse { accepted: true, message: "sending the firmware to the box".to_owned() }))
}

async fn await_first_boot(state: &AppState, boot_timeout: Duration) {
    let firmware = |state, message: &str| Some(Operation { kind: OperationKind::Firmware, state, progress: 1.0, message: message.to_owned() });
    state.set_operation(firmware(OperationState::Running, "waiting for the box to restart")).await;
    if wait_for_firmware_build(state, boot_timeout).await {
        state.set_operation(firmware(OperationState::Done, "flash complete, box restarted")).await;
        return;
    }
    warn!("the box did not start the new firmware, asking for a replug");
    state.set_operation(firmware(OperationState::Replug, "firmware flashed but not started, replug the box")).await;
    firmware_build_reported(state).await;
    let mut operation = state.operation.lock().await;
    // Another operation may have started in the meantime; only finish our own.
    if operation.as_ref().is_some_and(|operation| operation.kind == OperationKind::Firmware && operation.state == OperationState::Replug) {
        *operation = firmware(OperationState::Done, "flash complete, box restarted");
        drop(operation);
        state.notify_status();
    }
}

async fn wait_for_firmware_build(state: &AppState, timeout: Duration) -> bool {
    tokio::time::timeout(timeout, firmware_build_reported(state)).await.is_ok()
}

async fn firmware_build_reported(state: &AppState) {
    while state.device.lock().await.firmware_build.is_none() {
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// The app supervises the daemon: exiting means restarting. Send the response first, then exit.
async fn post_restart() -> (StatusCode, Json<ApiResponse>) {
    tokio::spawn(async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        info!("exiting at the app's request; it will relaunch us");
        std::process::exit(0);
    });
    (StatusCode::ACCEPTED, Json(ApiResponse { accepted: true, message: "daemon is restarting".to_owned() }))
}

/// Periodically tell the device the link is still alive.
///
/// Without heartbeats, after a daemon crash or serial disconnect the device would keep showing the last state,
/// looking as if a task were still running. The worst failure for a status device is showing stale state without knowing it.
async fn send_heartbeats(state: AppState) {
    let build = build_identity(state.app_version.as_deref());
    info!(build = %build, "Mac-side build id");
    let mut ticker = tokio::time::interval(HEARTBEAT_INTERVAL);
    loop {
        ticker.tick().await;
        let now = chrono::Local::now();
        let heartbeat = heartbeat_event(&build, now.hour(), local_day(&now));
        match heartbeat.to_ndjson() {
            // A full queue means the device isn't receiving anything; a heartbeat is pointless then, so just drop it.
            Ok(frame) => drop(state.transport.send(frame)),
            Err(error) => warn!(%error, "failed to encode heartbeat"),
        }
        state.vibeplays.send(&heartbeat);
    }
}

/// The heartbeat piggybacks three things: build identifier, local hour and local date. All are repeated with every heartbeat
/// because the device may restart at any time and a one-off handshake would be lost. The hour tells the buddy whether it's day
/// or night, and the date tells the pomodoro when a new day starts: the device has no clock and shouldn't
/// join Wi-Fi just for that.
fn heartbeat_event(build: &str, hour: u32, day: u32) -> Event {
    Event {
        version: VERSION,
        event: "device.heartbeat".to_owned(),
        id: None,
        title: None,
        message: None,
        extra: [
            ("build".to_owned(), serde_json::json!(build)),
            ("hour".to_owned(), serde_json::json!(hour)),
            ("day".to_owned(), serde_json::json!(day)),
        ]
        .into_iter()
        .collect(),
    }
}

/// Local date packed into one integer YYYYMMDD: the device only needs to compare whether it changed.
fn local_day(now: &chrono::DateTime<chrono::Local>) -> u32 {
    use chrono::Datelike;
    now.year() as u32 * 10_000 + now.month() * 100 + now.day()
}

/// Reads Antigravity CLI's log for what its hooks don't say: a turn waiting on the user's approval, or canceled.
async fn watch_antigravity_log(state: AppState) {
    let Some(dir) = antigravity_log::dir() else { return };
    let mut watcher = antigravity_log::LogWatcher::default();
    let mut ticker = tokio::time::interval(antigravity_log::POLL_INTERVAL);
    loop {
        ticker.tick().await;
        for signal in watcher.poll(&dir) {
            let event = {
                let mut tracker = state.activities.lock().await;
                let (session, waiting) = match &signal {
                    antigravity_log::Signal::Waiting(session) => (session, true),
                    antigravity_log::Signal::Canceled(session) => (session, false),
                };
                agent_hooks::apply_log(&mut tracker, session, waiting).map(|mut event| {
                    tracker.stamp_live_fields(&mut event);
                    event
                })
            };
            let _ = forward(state.clone(), event).await;
        }
    }
}

/// Poll GitHub Actions. Does nothing when no repos are configured.
async fn poll_ci(state: AppState) {
    let mut watcher = CiWatcher::default();
    let mut ticker = tokio::time::interval(ci::POLL_INTERVAL);
    loop {
        ticker.tick().await;
        // Fetch before taking the lock: `gh` may run for seconds, and holding the lock meanwhile would block all hooks.
        let workspaces = state.activities.lock().await.recent_workspaces();
        let fetched = watcher.fetch(&workspaces).await;
        if fetched.is_empty() {
            continue;
        }
        let events = {
            let mut tracker = state.activities.lock().await;
            let mut events = watcher.apply(&mut tracker, fetched);
            for event in &mut events {
                tracker.stamp_live_fields(event);
            }
            events
        };
        if let Some(say) = state.activities.lock().await.take_say() {
            send_event(&state, say);
        }
        for event in events {
            info!(event = %event.event, "CI status changed");
            send_event(&state, event);
        }
    }
}

async fn sweep_expired_activities(state: AppState) {
    let mut ticker = tokio::time::interval(SWEEP_INTERVAL);
    loop {
        ticker.tick().await;
        let event = {
            let mut tracker = state.activities.lock().await;
            tracker.sweep_expired().or_else(|| tracker.new_day_screen()).map(|mut event| {
                tracker.stamp_live_fields(&mut event);
                event
            })
        };
        let Some(event) = event else {
            continue;
        };
        info!(event = %event.event, "sweep refreshed the screen (expired activity or new day)");
        send_event(&state, event);
    }
}

/// Shared path for background tasks sending events. A full queue or encoding failure is only logged and doesn't affect the next round.
fn send_event(state: &AppState, event: Event) {
    // What the box shows changed, so the apps' picture of it (the Activities in the status) did too.
    state.notify_status();
    // The same line, occasion included, goes to every VibePlay: one announcement, one occasion (ADR-0025).
    state.vibeplays.send(&event);
    match event.to_ndjson() {
        Ok(frame) => {
            if let Err(error) = state.transport.send(frame) {
                warn!(?error, "status could not be queued for sending");
            }
        }
        Err(error) => warn!(%error, "failed to encode status"),
    }
}

async fn post_event(
    State(state): State<AppState>,
    Json(event): Json<Event>,
) -> (StatusCode, Json<ApiResponse>) {
    let frame = match event.to_ndjson() {
        Ok(frame) => frame,
        Err(error) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(ApiResponse {
                    accepted: false,
                    message: error.to_string(),
                }),
            );
        }
    };
    state.vibeplays.send(&event);

    match state.transport.send(frame) {
        Ok(()) => (
            StatusCode::ACCEPTED,
            Json(ApiResponse {
                accepted: true,
                message: "event queued for the device".to_owned(),
            }),
        ),
        Err(TransportError::QueueFull) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(ApiResponse {
                accepted: false,
                message: "device send queue is full".to_owned(),
            }),
        ),
        Err(TransportError::Closed) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(ApiResponse {
                accepted: false,
                message: "serial worker has stopped".to_owned(),
            }),
        ),
    }
}

/// Notes that an agent's hook arrived, and keeps it in the state directory so a restart doesn't forget it.
async fn saw_hook(state: &AppState, slot: fn(&mut HooksSeen) -> &mut Option<chrono::DateTime<chrono::Local>>) {
    let changed = {
        let mut seen = state.hooks_seen.lock().await;
        HooksSeen::mark(slot(&mut seen), chrono::Local::now()).then(|| seen.clone())
    };
    if let (Some(seen), Some(dir)) = (changed, &state.state_dir)
        && let Err(error) = seen.save(&dir.join(HooksSeen::FILE))
    {
        warn!(%error, "couldn't save when the agents last sent a hook");
    }
    state.notify_status();
}

async fn post_codex_hook(
    State(state): State<AppState>,
    Json(hook): Json<CodexHook>,
) -> (StatusCode, Json<ApiResponse>) {
    // The resident session is an Agent, but never an Activity: no card, announcement or stats (ADR-0017).
    if let Some(resident) = &state.resident
        && resident.owns_hook(&hook.session_id, hook.thread_id.as_deref(), hook.cwd.as_deref())
    {
        tracing::debug!(event = %hook.hook_event_name, "ignoring a hook from the resident session");
        return (
            StatusCode::ACCEPTED,
            Json(ApiResponse { accepted: true, message: "resident session, ignored".to_owned() }),
        );
    }
    saw_hook(&state, |seen| &mut seen.codex).await;
    let event = {
        let mut tracker = state.activities.lock().await;
        let mut titles = state.titles.lock().await;
        codex_hooks::apply(&mut tracker, &mut titles, hook).map(|mut event| {
            tracker.stamp_live_fields(&mut event);
            event
        })
    };
    forward(state, event).await
}

async fn post_claude_hook(
    State(state): State<AppState>,
    Json(hook): Json<ClaudeHook>,
) -> (StatusCode, Json<ApiResponse>) {
    // The resident session on Claude Code is never an Activity either (ADR-0017).
    if let Some(resident) = &state.resident
        && resident.owns_claude_hook(&hook.session_id, hook.cwd.as_deref())
    {
        tracing::debug!(event = %hook.hook_event_name, "ignoring a Claude Code hook from the resident session");
        return (
            StatusCode::ACCEPTED,
            Json(ApiResponse { accepted: true, message: "resident session, ignored".to_owned() }),
        );
    }
    saw_hook(&state, |seen| &mut seen.claude).await;
    let event = {
        let mut tracker = state.activities.lock().await;
        let mut titles = state.titles.lock().await;
        claude_hooks::apply(&mut tracker, &mut titles, hook).map(|mut event| {
            tracker.stamp_live_fields(&mut event);
            event
        })
    };
    forward(state, event).await
}

async fn post_agent_hook(
    State(state): State<AppState>,
    Json(hook): Json<AgentHook>,
) -> (StatusCode, Json<ApiResponse>) {
    match hook.agent.as_str() {
        "opencode" => saw_hook(&state, |seen| &mut seen.opencode).await,
        "copilot" => saw_hook(&state, |seen| &mut seen.copilot).await,
        "pi" => saw_hook(&state, |seen| &mut seen.pi).await,
        "antigravity" => saw_hook(&state, |seen| &mut seen.antigravity).await,
        _ => state.notify_status(),
    }
    let event = {
        let mut tracker = state.activities.lock().await;
        let mut titles = state.titles.lock().await;
        agent_hooks::apply(&mut tracker, &mut titles, hook).map(|mut event| {
            tracker.stamp_live_fields(&mut event);
            event
        })
    };
    forward(state, event).await
}

async fn forward(state: AppState, event: Option<Event>) -> (StatusCode, Json<ApiResponse>) {
    // A greeting or welcome back this activity earned goes first: it speaks before the activity does.
    if let Some(say) = state.activities.lock().await.take_say() {
        send_event(&state, say);
    }
    let Some(event) = event else {
        return (
            StatusCode::ACCEPTED,
            Json(ApiResponse {
                accepted: true,
                message: "hook accepted, visible state unchanged".to_owned(),
            }),
        );
    };
    post_event(State(state), Json(event)).await
}

#[derive(serde::Deserialize)]
struct VibePlayPairRequest {
    key: String,
    code: String,
}

/// Pairs with a VibePlay by the code it shows: 200, or 400 with `code`, `full`, `closed` or `unreachable`.
async fn post_vibeplay_pair(State(state): State<AppState>, Json(request): Json<VibePlayPairRequest>) -> axum::response::Response {
    use axum::response::IntoResponse;
    match state.vibeplays.pair(request.key.trim(), request.code.trim()).await {
        Ok(()) => (StatusCode::OK, Json(serde_json::json!({"paired": true}))).into_response(),
        Err(error) => {
            info!(?error, "pairing with a VibePlay failed");
            (StatusCode::BAD_REQUEST, Json(serde_json::json!({"error": error.code()}))).into_response()
        }
    }
}

#[derive(serde::Deserialize)]
struct VibePlayForgetRequest {
    key: String,
}

async fn post_vibeplay_forget(State(state): State<AppState>, Json(request): Json<VibePlayForgetRequest>) -> (StatusCode, Json<ApiResponse>) {
    if state.vibeplays.forget(request.key.trim()) {
        (StatusCode::OK, Json(ApiResponse { accepted: true, message: "forgot the VibePlay".to_owned() }))
    } else {
        (StatusCode::NOT_FOUND, Json(ApiResponse { accepted: false, message: "no such paired VibePlay".to_owned() }))
    }
}

#[derive(serde::Deserialize)]
struct SayRequest {
    text: String,
}

#[derive(Serialize)]
struct ResidentInfo {
    /// Voice commands are on: the user's switch, or `VIBEBUDDY_RESIDENT_SESSION=1`.
    enabled: bool,
    /// `VIBEBUDDY_RESIDENT_SESSION=1` keeps them on, so the switch can't turn them off.
    forced: bool,
    thread_id: Option<String>,
    /// Goes up when a voice command's turn ends or the thread changes; the Conversation tab polls it.
    revision: u64,
    /// On, and the user's Codex was last found installed and logged in: voice commands can be taken.
    ready: bool,
    /// What is missing when it is on but not ready: `codex_missing`, `codex_logged_out`,
    /// `codex_auth_link_unavailable`, `claude_missing` or `anthropic_key_missing`.
    problem: Option<resident::Problem>,
    /// The brain voice commands go to while ready: `codex` or `claude`.
    brain: Option<resident::Brain>,
    /// The user's setting: `auto`, `codex` or `claude`.
    brain_setting: resident::BrainChoice,
    /// Whether an Anthropic API key is stored; the key itself is never sent back.
    anthropic_key_set: bool,
    /// Why the box can't take voice commands right now besides `problem`: `bridge_firmware`, `bridge_slow`,
    /// `signed_out` or `own_key` (see [`voice_off`]).
    voice_off: Option<String>,
}

/// Asking checks the resident session's readiness again when the last check is older than
/// [`resident::READINESS_TTL`]; it never starts the app-server or Claude Code.
async fn get_resident(State(state): State<AppState>) -> Json<ResidentInfo> {
    let Some(resident) = state.resident.as_ref() else {
        return Json(ResidentInfo {
            enabled: false,
            forced: false,
            thread_id: None,
            revision: 0,
            ready: false,
            problem: None,
            brain: None,
            brain_setting: resident::BrainChoice::default(),
            anthropic_key_set: false,
            voice_off: None,
        });
    };
    let readiness = resident.check_readiness().await;
    let on = resident.enabled();
    Json(ResidentInfo {
        enabled: on,
        forced: resident.forced(),
        thread_id: resident.thread_id(),
        revision: resident.revision(),
        ready: resident.ready(),
        problem: if on { readiness.problem } else { None },
        brain: if resident.ready() { readiness.brain } else { None },
        brain_setting: resident.brain_setting(),
        anthropic_key_set: resident.anthropic_key_set(),
        voice_off: if on { voice_off(&state).await } else { None },
    })
}

#[derive(serde::Deserialize)]
struct OnRequest {
    on: bool,
}

/// The user's Voice commands switch. Its own endpoint, kept out of `PUT /v1/config`. Turning it on starts the brain
/// ahead of the first command; either way the box is told again whether it may offer voice.
async fn put_resident_on(State(state): State<AppState>, Json(request): Json<OnRequest>) -> axum::response::Response {
    use axum::response::IntoResponse;
    let Some(resident) = state.resident.clone() else {
        return no_state_directory();
    };
    if let Err(error) = resident.set_on(request.on).await {
        warn!(%error, "failed to save the voice commands switch");
        return (StatusCode::INTERNAL_SERVER_ERROR, Json(ApiResponse { accepted: false, message: error.to_string() })).into_response();
    }
    if resident.enabled() {
        let wearing = wearing(&state).await;
        let warming = resident.clone();
        tokio::spawn(async move { warming.warm(&wearing).await });
        offer_voice_again(&state).await;
    } else {
        // Switched off, voice is unset rather than off for a reason, which `offer_voice_again` doesn't send: the box
        // stops offering it and has nothing to explain.
        let booted = {
            let device = state.device.lock().await;
            device.connected && device.firmware_build.is_some()
        };
        if booted {
            send_event(&state, voice::available_event(voice::Availability::Unset));
        }
    }
    get_resident(State(state)).await.into_response()
}

#[derive(serde::Deserialize)]
struct BrainRequest {
    brain: resident::BrainChoice,
}

/// Sets which brain the resident session runs on. Its own endpoint, kept out of `PUT /v1/config`.
async fn put_resident_brain(State(state): State<AppState>, Json(request): Json<BrainRequest>) -> axum::response::Response {
    use axum::response::IntoResponse;
    let Some(resident) = state.resident.clone() else {
        return no_state_directory();
    };
    if let Err(error) = resident.set_brain(request.brain).await {
        warn!(%error, "failed to save the resident session's brain setting");
        return (StatusCode::INTERNAL_SERVER_ERROR, Json(ApiResponse { accepted: false, message: error.to_string() })).into_response();
    }
    get_resident(State(state)).await.into_response()
}

#[derive(serde::Deserialize)]
struct AnthropicKeyRequest {
    api_key: String,
}

/// Stores the user's Anthropic API key for Claude Code (mode 0600, in its own file); it is never sent back or
/// logged. Its own endpoint, so an App that doesn't know it can't wipe it.
async fn put_anthropic_key(State(state): State<AppState>, Json(request): Json<AnthropicKeyRequest>) -> axum::response::Response {
    use axum::response::IntoResponse;
    if request.api_key.trim().is_empty() {
        return (StatusCode::BAD_REQUEST, Json(ApiResponse { accepted: false, message: "api_key is empty".to_owned() })).into_response();
    }
    set_anthropic_key(state, Some(request.api_key)).await
}

async fn delete_anthropic_key(State(state): State<AppState>) -> axum::response::Response {
    set_anthropic_key(state, None).await
}

async fn set_anthropic_key(state: AppState, key: Option<String>) -> axum::response::Response {
    use axum::response::IntoResponse;
    let Some(resident) = state.resident.clone() else {
        return no_state_directory();
    };
    if let Err(error) = resident.set_anthropic_key(key).await {
        warn!(%error, "failed to save the Anthropic API key");
        return (StatusCode::INTERNAL_SERVER_ERROR, Json(ApiResponse { accepted: false, message: error.to_string() })).into_response();
    }
    get_resident(State(state)).await.into_response()
}

/// Sets or clears the user's own keys (ADR-0023): `{"elevenlabs"?, "volc"?}`, each a key, or null
/// or "" to clear it, and their own speech servers (ADR-0029): `{"recognition"?, "synthesis"?}`, each
/// `{"url", "model", "voice"?, "key"?}` or null, and Qwen (ADR-0032): `{"qwen"?: {"key"?, "region"?, "voice"?}}`, where
/// a null key clears it. One left out stays. Answers what is set, as in the status; a key is
/// never sent back or logged.
async fn put_voice_keys(State(state): State<AppState>, Json(request): Json<serde_json::Map<String, serde_json::Value>>) -> axum::response::Response {
    use axum::response::IntoResponse;
    let refuse = |message: String| (StatusCode::BAD_REQUEST, Json(ApiResponse { accepted: false, message })).into_response();
    let (mut changes, mut endpoints, mut qwen) = (Vec::new(), Vec::new(), None);
    for (name, value) in request {
        if name == "qwen" {
            match serde_json::from_value::<qwen::Change>(value).map_err(|_| "qwen takes a key, a region and a voice".to_owned()).and_then(|change| change.check().map(|()| change)) {
                Ok(change) => qwen = Some(change),
                Err(message) => return refuse(message),
            }
            continue;
        }
        if let Some(service) = voice_keys::Service::named(&name) {
            let endpoint = serde_json::from_value::<Option<voice_keys::Endpoint>>(value)
                .map_err(|_| "a server needs an address and a model".to_owned())
                .and_then(|endpoint| endpoint.map(|endpoint| endpoint.checked(service)).transpose());
            match endpoint {
                Ok(endpoint) => endpoints.push((service, endpoint)),
                Err(message) => return refuse(message),
            }
            continue;
        }
        let Some(provider) = voice_keys::Provider::named(&name) else { return refuse(format!("{name} is not a provider: elevenlabs, volc, recognition, synthesis or qwen")) };
        match value {
            serde_json::Value::Null => changes.push((provider, None)),
            serde_json::Value::String(key) => changes.push((provider, Some(key))),
            _ => return refuse(format!("{name} must be a key, or null to clear it")),
        }
    }
    let saved = state.voice_keys.change(&changes, &endpoints).and_then(|()| qwen.map_or(Ok(()), |change| state.voice_keys.set_qwen(change)));
    if let Err(error) = saved {
        warn!(%error, "failed to save the own keys");
        return (StatusCode::INTERNAL_SERVER_ERROR, Json(ApiResponse { accepted: false, message: error.to_string() })).into_response();
    }
    Json(state.voice_keys.status()).into_response()
}

#[derive(serde::Deserialize)]
struct RecognitionRequest {
    choice: recognition::Choice,
}

/// Picks what hears voice commands (recognition.rs). Picking `computer` starts the download of its models; how far it
/// is comes with the status.
async fn put_recognition(State(state): State<AppState>, Json(request): Json<RecognitionRequest>) -> axum::response::Response {
    use axum::response::IntoResponse;
    if let Err(error) = state.recognition.choose(request.choice) {
        warn!(%error, "failed to save the speech recognition choice");
        return (StatusCode::INTERNAL_SERVER_ERROR, Json(ApiResponse { accepted: false, message: error.to_string() })).into_response();
    }
    Json(state.recognition.status()).into_response()
}

#[derive(serde::Deserialize)]
struct ReplyVoiceRequest {
    way: Option<reply_voice::Way>,
    voice: Option<String>,
}

/// Picks what speaks the replies, and which of this computer's voices (reply_voice.rs). Picking `computer` starts the download of its model; how far it is comes with the status.
async fn put_reply_voice(State(state): State<AppState>, Json(request): Json<ReplyVoiceRequest>) -> axum::response::Response {
    use axum::response::IntoResponse;
    if let Some(voice) = request.voice.as_ref().filter(|voice| !local_voice::voices().any(|known| known == **voice)) {
        return (StatusCode::BAD_REQUEST, Json(ApiResponse { accepted: false, message: format!("{voice} is not a voice of this computer") })).into_response();
    }
    if let Err(error) = state.reply_voice.choose(request.way, request.voice) {
        warn!(%error, "failed to save the voice for replies");
        return (StatusCode::INTERNAL_SERVER_ERROR, Json(ApiResponse { accepted: false, message: error.to_string() })).into_response();
    }
    Json(state.reply_voice.status()).into_response()
}

/// The voices a made Character can speak with: `characters/voices.tsv`, then the user's own.
async fn get_voices(State(state): State<AppState>) -> Json<Vec<making::Voice>> {
    Json(state.making.voices())
}

#[derive(serde::Deserialize)]
struct OwnVoiceRequest {
    provider: String,
    voice: String,
    name: String,
    /// What to say to try it.
    text: String,
}

#[derive(Serialize)]
struct OwnVoiceAnswer {
    voice: making::Voice,
    /// What was said, as a 16 kHz WAV file, base64.
    audio: String,
}

/// Tries a voice in the user's own account with their own key and keeps it when the provider speaks it: the voice and
/// the line it said. 400 for a request that can't be tried, 502 when the provider said no.
async fn post_voice(State(state): State<AppState>, Json(request): Json<OwnVoiceRequest>) -> axum::response::Response {
    use axum::response::IntoResponse;
    let making = state.making.clone();
    let tried = tokio::task::spawn_blocking(move || making.add_own(&request.provider, &request.voice, &request.name, &request.text)).await;
    let (status, message) = match tried {
        Ok(Ok((voice, samples))) => {
            state.notify_status();
            let audio = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, making::wav(&samples));
            return Json(OwnVoiceAnswer { voice, audio }).into_response();
        }
        Ok(Err(making::OwnVoiceError::Invalid(message))) => (StatusCode::BAD_REQUEST, message),
        Ok(Err(making::OwnVoiceError::Provider(message))) => (StatusCode::BAD_GATEWAY, message),
        Ok(Err(error)) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{error:?}")),
        Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()),
    };
    (status, Json(ApiResponse { accepted: false, message })).into_response()
}

/// The voices in the account of the user's own ElevenLabs key: `[{"voice", "name", "category"}]`. 400 without the
/// key, 502 with what ElevenLabs answered otherwise.
async fn get_elevenlabs_voices(State(state): State<AppState>) -> axum::response::Response {
    use axum::response::IntoResponse;
    let making = state.making.clone();
    let (status, message) = match tokio::task::spawn_blocking(move || making.elevenlabs_voices()).await {
        Ok(Ok(voices)) => return Json(voices).into_response(),
        Ok(Err(making::OwnVoiceError::Invalid(message))) => (StatusCode::BAD_REQUEST, message),
        Ok(Err(making::OwnVoiceError::Provider(message))) => (StatusCode::BAD_GATEWAY, message),
        Ok(Err(error)) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{error:?}")),
        Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()),
    };
    (status, Json(ApiResponse { accepted: false, message })).into_response()
}

/// Forgets one of the user's own voices: 404 for one not kept, 409 while a Character made here speaks with it.
async fn delete_voice(State(state): State<AppState>, axum::extract::Path(id): axum::extract::Path<String>) -> (StatusCode, Json<ApiResponse>) {
    let (status, message) = match state.making.remove_own(&id) {
        Ok(()) => return (StatusCode::OK, Json(ApiResponse { accepted: true, message: format!("forgot {id}") })),
        Err(making::OwnVoiceError::NotFound) => (StatusCode::NOT_FOUND, format!("{id} is not one of your voices")),
        Err(making::OwnVoiceError::InUse(names)) => (StatusCode::CONFLICT, format!("{} speak with it", names.join(", "))),
        Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{error:?}")),
    };
    (status, Json(ApiResponse { accepted: false, message }))
}

/// The Characters made here, for the App to list beside the presets.
async fn get_characters(State(state): State<AppState>) -> Json<Vec<making::MadeCharacter>> {
    Json(state.making.list())
}

/// Deletes a Character made here: 404 for one not made here, 409 while it is being made.
async fn delete_character(State(state): State<AppState>, axum::extract::Path(id): axum::extract::Path<String>) -> (StatusCode, Json<ApiResponse>) {
    let (status, message) = match state.making.delete(&id) {
        Ok(()) => return (StatusCode::OK, Json(ApiResponse { accepted: true, message: format!("deleted {id}") })),
        Err(making::DeleteError::NotFound) => (StatusCode::NOT_FOUND, format!("{id} is not a Character made here")),
        Err(making::DeleteError::Busy) => (StatusCode::CONFLICT, format!("{id} is being made")),
        Err(making::DeleteError::Io(message)) => (StatusCode::INTERNAL_SERVER_ERROR, message),
    };
    (status, Json(ApiResponse { accepted: false, message }))
}

/// A preset's lines, which a made Character starts from: `[{"occasion", "text"}]`; 404 for anything not a preset.
async fn get_preset_lines(axum::extract::Path(id): axum::extract::Path<String>) -> axum::response::Response {
    use axum::response::IntoResponse;
    match making::preset_lines(&id) {
        Some(lines) => Json(lines).into_response(),
        None => (StatusCode::NOT_FOUND, Json(ApiResponse { accepted: false, message: format!("{id} is not a preset Character") })).into_response(),
    }
}

/// Starts making a Character's line audio (`making` in the status follows it); 409 while another is being made.
async fn post_character(State(state): State<AppState>, Json(request): Json<making::Request>) -> axum::response::Response {
    use axum::response::IntoResponse;
    let (status, message) = match state.making.start(request) {
        Ok(making) => return (StatusCode::ACCEPTED, Json(making)).into_response(),
        Err(making::StartError::Busy) => (StatusCode::CONFLICT, "another Character is being made".to_owned()),
        Err(making::StartError::Invalid(message)) => (StatusCode::BAD_REQUEST, message),
        Err(making::StartError::Unavailable(message)) => (StatusCode::INTERNAL_SERVER_ERROR, message),
    };
    (status, Json(ApiResponse { accepted: false, message })).into_response()
}

#[derive(Serialize)]
struct SignInResponse {
    url: String,
}

/// Starts signing in to the VibeBuddy account (ADR-0018): the App opens the URL in the browser, which comes back to
/// [`get_account_callback`].
async fn post_sign_in(State(state): State<AppState>) -> axum::response::Response {
    use axum::response::IntoResponse;
    match state.account.start() {
        Ok(url) => Json(SignInResponse { url }).into_response(),
        Err(error) => account_refusal(&error).into_response(),
    }
}

#[derive(serde::Deserialize)]
struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
}

async fn get_account_callback(
    State(state): State<AppState>,
    axum::extract::Query(query): axum::extract::Query<CallbackQuery>,
) -> (StatusCode, axum::response::Html<String>) {
    let account = state.account.clone();
    let result = match (query.code, query.state) {
        (Some(code), Some(sign_in)) => tokio::task::spawn_blocking(move || account.finish(&code, &sign_in))
            .await
            .unwrap_or_else(|error| Err(account::AccountError::Service(error.to_string()))),
        _ => Err(account::AccountError::UnknownSignIn),
    };
    if let Err(error) = &result {
        warn!(%error, "signing in to the account failed");
    }
    state.notify_status();
    let (status, page) = account::callback_page(&result);
    (StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY), axum::response::Html(page))
}

async fn post_sign_out(State(state): State<AppState>) -> (StatusCode, Json<ApiResponse>) {
    let account = state.account.clone();
    let result = tokio::task::spawn_blocking(move || account.sign_out()).await.unwrap_or_else(|error| Err(account::AccountError::Service(error.to_string())));
    state.notify_status();
    match result {
        Ok(()) => (StatusCode::OK, Json(ApiResponse { accepted: true, message: "signed out".to_owned() })),
        Err(error) => account_refusal(&error),
    }
}

/// Reads the plan and the voice credit from the service, for the App's account card; the status stream carries them.
async fn post_account_refresh(State(state): State<AppState>) -> (StatusCode, Json<ApiResponse>) {
    let account = state.account.clone();
    match tokio::task::spawn_blocking(move || account.refresh()).await.unwrap_or_else(|error| Err(account::AccountError::Service(error.to_string()))) {
        Ok(()) => (StatusCode::OK, Json(ApiResponse { accepted: true, message: "refreshed".to_owned() })),
        Err(error) => account_refusal(&error),
    }
}

/// Opens the Paid plan's Stripe Checkout: the App opens the URL in the browser. Only when the account says
/// [`account::AccountStatus::upgrade_offered`].
async fn post_upgrade(State(state): State<AppState>) -> axum::response::Response {
    let offered = state.account.status().upgrade_offered;
    plan_page(&state, account::PlanPage::Checkout, offered).await
}

/// Opens Stripe's Customer Portal, where a Paid user changes the card or cancels.
async fn post_manage_plan(State(state): State<AppState>) -> axum::response::Response {
    plan_page(&state, account::PlanPage::Portal, true).await
}

#[derive(Serialize)]
struct PlanPageResponse {
    url: String,
}

#[derive(Serialize)]
struct PlanRefusal {
    accepted: bool,
    message: String,
    /// The service's reason on a 409: `already_paid` or `no_subscription`.
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

/// `{"url"}` on 200; otherwise the service's 409 (with its reason), 404 and 401 as they are (docs/api.md). After a
/// 409, or a 404 from Checkout, the account is read again, so the status shows the plan and the offer as they are.
async fn plan_page(state: &AppState, page: account::PlanPage, offered: bool) -> axum::response::Response {
    use axum::response::IntoResponse;
    let account = state.account.clone();
    let result = if offered {
        tokio::task::spawn_blocking(move || account.plan_page(page)).await.unwrap_or_else(|error| Err(account::AccountError::Service(error.to_string())))
    } else {
        Err(account::AccountError::NotOffered)
    };
    let error = match result {
        Ok(url) => return Json(PlanPageResponse { url }).into_response(),
        Err(error) => error,
    };
    warn!(%error, ?page, "the plan page didn't open");
    // A 409 means the plan isn't what the App thought. A 404 from Checkout means the service stopped selling, and the
    // account read before still says `upgrade_offered`. Either way, read the account again.
    let read_again = match &error {
        account::AccountError::Conflict(_) => true,
        account::AccountError::NotOffered => offered && matches!(page, account::PlanPage::Checkout),
        _ => false,
    };
    if read_again {
        let account = state.account.clone();
        if let Ok(Err(error)) = tokio::task::spawn_blocking(move || account.refresh()).await {
            warn!(%error, "the account couldn't be read again");
        }
    }
    let (status, reason) = match &error {
        account::AccountError::NotSignedIn => (StatusCode::UNAUTHORIZED, None),
        account::AccountError::NotOffered => (StatusCode::NOT_FOUND, None),
        account::AccountError::Conflict(reason) => (StatusCode::CONFLICT, Some(reason.clone())),
        other => (account_refusal(other).0, None),
    };
    state.notify_status();
    (status, Json(PlanRefusal { accepted: false, message: error.to_string(), reason })).into_response()
}

async fn delete_account(State(state): State<AppState>) -> (StatusCode, Json<ApiResponse>) {
    let account = state.account.clone();
    let result = tokio::task::spawn_blocking(move || account.delete()).await.unwrap_or_else(|error| Err(account::AccountError::Service(error.to_string())));
    state.notify_status();
    match result {
        Ok(()) => (StatusCode::OK, Json(ApiResponse { accepted: true, message: "account deleted".to_owned() })),
        Err(error) => account_refusal(&error),
    }
}

fn account_refusal(error: &account::AccountError) -> (StatusCode, Json<ApiResponse>) {
    let status = match error {
        account::AccountError::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
        account::AccountError::NotSignedIn => StatusCode::CONFLICT,
        account::AccountError::UnknownSignIn => StatusCode::BAD_REQUEST,
        account::AccountError::Service(_) => StatusCode::BAD_GATEWAY,
        account::AccountError::Conflict(_) => StatusCode::CONFLICT,
        account::AccountError::NotOffered => StatusCode::NOT_FOUND,
    };
    (status, Json(ApiResponse { accepted: false, message: error.to_string() }))
}

fn no_state_directory() -> axum::response::Response {
    use axum::response::IntoResponse;
    (StatusCode::SERVICE_UNAVAILABLE, Json(ApiResponse { accepted: false, message: "no state directory".to_owned() })).into_response()
}

#[derive(serde::Deserialize)]
struct HistoryQuery {
    limit: Option<usize>,
}

/// The last voice commands and their spoken replies, read from the resident thread (default 5, at most 50).
async fn get_resident_history(
    State(state): State<AppState>,
    axum::extract::Query(query): axum::extract::Query<HistoryQuery>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let Some(resident) = state.resident.clone() else {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(ApiResponse { accepted: false, message: "no state directory".to_owned() }))
            .into_response();
    };
    match resident.history(query.limit.unwrap_or(5).clamp(1, 50)).await {
        Ok(exchanges) => Json(serde_json::json!({"thread_id": resident.thread_id(), "exchanges": exchanges})).into_response(),
        Err(error) => {
            let status = match error {
                resident::ResidentError::Disabled => StatusCode::NOT_FOUND,
                _ => StatusCode::SERVICE_UNAVAILABLE,
            };
            (status, Json(ApiResponse { accepted: false, message: error.to_string() })).into_response()
        }
    }
}

/// One voice command, typed for now: waits for the resident session's spoken replies.
async fn post_resident_say(State(state): State<AppState>, Json(request): Json<SayRequest>) -> axum::response::Response {
    use axum::response::IntoResponse;
    let Some(resident) = state.resident.clone() else {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(ApiResponse { accepted: false, message: "no state directory".to_owned() }))
            .into_response();
    };
    let text = request.text.trim();
    if text.is_empty() {
        return (StatusCode::BAD_REQUEST, Json(ApiResponse { accepted: false, message: "text is empty".to_owned() })).into_response();
    }
    let started = std::time::Instant::now();
    match resident.say(text, &wearing(&state).await).await {
        Ok(answer) => {
            info!(elapsed_ms = started.elapsed().as_millis() as u64, replies = answer.replies.len(), "voice command answered");
            Json(serde_json::json!({
                "thread_id": answer.thread_id,
                "replies": answer.replies,
                "elapsed_ms": started.elapsed().as_millis() as u64,
            }))
            .into_response()
        }
        Err(error) => {
            warn!(%error, "voice command failed");
            let status = match error {
                resident::ResidentError::Disabled => StatusCode::NOT_FOUND,
                resident::ResidentError::Timeout => StatusCode::GATEWAY_TIMEOUT,
                _ => StatusCode::SERVICE_UNAVAILABLE,
            };
            (status, Json(ApiResponse { accepted: false, message: error.to_string() })).into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    #[derive(Default)]
    struct RecordingTransport {
        frames: Mutex<Vec<Vec<u8>>>,
    }

    impl Transport for RecordingTransport {
        fn send(&self, frame: Vec<u8>) -> Result<(), TransportError> {
            self.frames.lock().expect("mutex should not be poisoned").push(frame);
            Ok(())
        }
    }

    impl RecordingTransport {
        fn events(&self) -> Vec<Event> {
            self.frames
                .lock()
                .expect("mutex should not be poisoned")
                .iter()
                .map(|frame| serde_json::from_slice(frame).expect("frame should be a valid event"))
                .collect()
        }
    }

    fn test_state(transport: Arc<RecordingTransport>) -> AppState {
        AppState::new(
            transport,
            ActivityTracker::default(),
            SessionTitles::disabled(),
            None,
        )
    }

    /// A state with a fake VibePlay paired and connected (ADR-0025).
    async fn with_vibeplay(state: &mut AppState) -> vibeplay::tests::FakeVibePlay {
        let mut fake = vibeplay::tests::fake_vibeplay(vibeplay::tests::Behaviour::default()).await;
        let (hub, inbound) = vibeplay::tests::hub_for(&fake, None);
        hub.pair(&fake.key, "123456").await.unwrap();
        state.vibeplays = hub.clone();
        tokio::spawn(hub.clone().run());
        tokio::spawn(handle_vibeplays(state.clone(), inbound));
        vibeplay::tests::wait_connected(&hub, &fake.key).await;
        assert_eq!(vibeplay::tests::next_line(&mut fake).await["event"], "device.heartbeat");
        assert_eq!(vibeplay::tests::next_line(&mut fake).await["event"], "agent.idle", "the screen as it is now");
        fake
    }

    #[tokio::test]
    async fn a_vibeplay_does_not_touch_the_box_link() {
        // ADR-0011: the box's link stays as it is. A VibePlay connecting, pressing K2 and picking a card sends the
        // box nothing and changes nothing the daemon knows about the box.
        let transport = Arc::new(RecordingTransport::default());
        let mut state = test_state(transport.clone());
        let before = serde_json::to_value(state.device.lock().await.clone()).unwrap();
        let fake = with_vibeplay(&mut state).await;
        fake.send.send(r#"{"version":1,"event":"button","button":"K2","action":"press"}"#.to_owned()).unwrap();
        fake.send.send(r#"{"version":1,"event":"focus","task":"nothing"}"#.to_owned()).unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(transport.events().is_empty(), "the box got {:?}", transport.events());
        assert_eq!(serde_json::to_value(state.device.lock().await.clone()).unwrap(), before);
        assert!(state.snapshot().await.vibeplays[0].connected);
    }

    #[tokio::test]
    async fn a_vibeplay_is_quiet_only_while_a_box_is_linked() {
        let transport = Arc::new(RecordingTransport::default());
        let mut state = test_state(transport.clone());
        let mut fake = with_vibeplay(&mut state).await;
        let done = |id: &str| {
            let mut event = Event::named("task.done");
            event.id = Some(id.to_owned());
            event
        };
        // The line with this id; the box's own screen on linking reaches the VibePlay too, and is skipped.
        async fn line_for(fake: &mut vibeplay::tests::FakeVibePlay, id: &str) -> serde_json::Value {
            loop {
                let line = vibeplay::tests::next_line(fake).await;
                if line["id"] == id {
                    return line;
                }
                assert_ne!(line["event"], "device.hello", "nothing that looks after the box");
            }
        }
        send_event(&state, done("no box"));
        assert_eq!(line_for(&mut fake, "no box").await["quiet"], false);

        publish_device_message(&state, DeviceMessage::Connected { port: "/dev/cu.x".to_owned(), bridge: false, usb_serial: None }).await;
        publish_device_message(&state, DeviceMessage::Line("DISPLAY READY BUILD v9 2026-10-01".to_owned())).await;
        let mut first_done = done("box");
        first_done.extra.insert("occasion".to_owned(), serde_json::json!("first_done_today"));
        send_event(&state, first_done);
        // The box got the same line, one occasion for both, without `quiet`; the VibePlay got it with `quiet`.
        let line = line_for(&mut fake, "box").await;
        assert_eq!((line["quiet"].as_bool(), line["occasion"].as_str()), (Some(true), Some("first_done_today")));
        assert!(transport.events().iter().any(|event| event.id.as_deref() == Some("box") && !event.extra.contains_key("quiet")));
        assert!(transport.events().iter().any(|event| event.event == "device.hello"), "the box was looked after");

        publish_device_message(&state, DeviceMessage::Disconnected).await;
        send_event(&state, done("box gone"));
        assert_eq!(line_for(&mut fake, "box gone").await["quiet"], false);
    }

    #[tokio::test]
    async fn the_account_routes_answer_without_a_service() {
        let state = test_state(Arc::new(RecordingTransport::default()));
        let response = post_sign_in(State(state.clone())).await;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let (status, _) = post_sign_out(State(state.clone())).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(!state.snapshot().await.account.available);
    }

    /// The answer's status and JSON body.
    async fn plan_answer(state: &AppState, page: account::PlanPage, offered: bool) -> (StatusCode, serde_json::Value) {
        let response = plan_page(state, page, offered).await;
        let status = response.status();
        let body = http_body_util::BodyExt::collect(response.into_body()).await.unwrap().to_bytes();
        (status, serde_json::from_slice(&body).unwrap())
    }

    fn signed_in_state(service: &str, name: &str) -> AppState {
        let mut state = test_state(Arc::new(RecordingTransport::default()));
        let dir = std::env::temp_dir().join(format!("vibebuddy-plan-{name}-{}", std::process::id()));
        account::signed_in_for_tests(&dir, "tok");
        state.account = Arc::new(account::Account::new(Some(service.to_owned()), Some(&dir), 7331));
        state
    }

    #[tokio::test]
    async fn upgrade_and_manage_plan_pass_the_service_through() {
        let (service, seen) = account::tests::serve(vec![
            (200, r#"{"url":"https://checkout.stripe.com/c/pay/cs_test_1"}"#),
            (200, r#"{"url":"https://billing.stripe.com/p/session/test_1"}"#),
            (409, r#"{"reason":"already_paid"}"#),
            // The daemon reads the account again after `already_paid`, so the status shows the Paid plan.
            (200, r#"{"id":"a","github_id":1,"plan":{"name":"paid","period_end":"2026-12-06T00:00:00.000Z"},"voice_credit_micro_usd":5000000}"#),
            (404, r#"{"error":"not_found"}"#),
            (401, r#"{"error":"unauthorized"}"#),
        ]);
        let state = signed_in_state(&service, "through");
        assert_eq!(plan_answer(&state, account::PlanPage::Checkout, true).await, (StatusCode::OK, serde_json::json!({"url": "https://checkout.stripe.com/c/pay/cs_test_1"})));
        assert_eq!(plan_answer(&state, account::PlanPage::Portal, true).await, (StatusCode::OK, serde_json::json!({"url": "https://billing.stripe.com/p/session/test_1"})));

        let (status, body) = plan_answer(&state, account::PlanPage::Checkout, true).await;
        assert_eq!((status, body["reason"].as_str()), (StatusCode::CONFLICT, Some("already_paid")));
        let paid = state.snapshot().await.account;
        assert_eq!((paid.plan.map(|plan| plan.name), paid.voice_credit_micro_usd), (Some("paid".to_owned()), Some(5_000_000)));

        let (status, body) = plan_answer(&state, account::PlanPage::Portal, true).await;
        assert_eq!((status, body["accepted"].as_bool()), (StatusCode::NOT_FOUND, Some(false)));
        assert_eq!(plan_answer(&state, account::PlanPage::Portal, true).await.0, StatusCode::UNAUTHORIZED);
        assert!(!state.snapshot().await.account.signed_in, "a revoked session signs out");

        let seen = seen.lock().unwrap();
        let paths: Vec<&str> = seen.iter().map(|request| request.split(' ').nth(1).unwrap()).collect();
        assert_eq!(paths, ["/v1/plan/checkout", "/v1/plan/portal", "/v1/plan/checkout", "/v1/account", "/v1/plan/portal", "/v1/plan/portal"]);
        assert!(seen.iter().all(|request| request.to_ascii_lowercase().contains("authorization: bearer tok")), "the session goes with each call");
    }

    #[tokio::test]
    async fn the_plan_routes_ask_nothing_when_signed_out_or_while_upgrade_is_not_offered() {
        let (service, seen) = account::tests::serve(vec![(200, r#"{"url":"https://checkout.stripe.com/c/pay/cs_test_1"}"#)]);
        let state = signed_in_state(&service, "off");
        // Not read yet, or the service said false or had no such field: the route asks the service nothing.
        assert!(!state.snapshot().await.account.upgrade_offered);
        assert_eq!(post_upgrade(State(state.clone())).await.status(), StatusCode::NOT_FOUND);
        state.account.read_upgrade_offered_for_tests(false);
        assert_eq!(post_upgrade(State(state.clone())).await.status(), StatusCode::NOT_FOUND);
        assert!(seen.lock().unwrap().is_empty());
        // The service offers it: the route asks for Checkout.
        state.account.read_upgrade_offered_for_tests(true);
        assert!(state.snapshot().await.account.upgrade_offered);
        assert_eq!(post_upgrade(State(state.clone())).await.status(), StatusCode::OK);
        assert_eq!(seen.lock().unwrap().len(), 1);

        let mut signed_out = test_state(Arc::new(RecordingTransport::default()));
        let dir = std::env::temp_dir().join(format!("vibebuddy-plan-out-{}", std::process::id()));
        signed_out.account = Arc::new(account::Account::new(Some(service), Some(&dir), 7331));
        assert_eq!(plan_answer(&signed_out, account::PlanPage::Checkout, true).await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(plan_answer(&signed_out, account::PlanPage::Portal, true).await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(seen.lock().unwrap().len(), 1, "signed out, nothing more is asked");
    }

    #[tokio::test]
    async fn a_checkout_404_reads_the_account_again_so_upgrade_goes_away() {
        let (service, seen) = account::tests::serve(vec![
            (404, r#"{"error":"not_found"}"#),
            // The service stopped selling: the account now says so.
            (200, r#"{"id":"a","github_id":1,"plan":{"name":"free"},"upgrade_offered":false}"#),
        ]);
        let state = signed_in_state(&service, "stopped");
        state.account.read_upgrade_offered_for_tests(true);
        assert_eq!(post_upgrade(State(state.clone())).await.status(), StatusCode::NOT_FOUND);
        assert!(!state.snapshot().await.account.upgrade_offered);
        let paths: Vec<String> = seen.lock().unwrap().iter().map(|request| request.split(' ').nth(1).unwrap().to_owned()).collect();
        assert_eq!(paths, ["/v1/plan/checkout", "/v1/account"]);
    }

    #[tokio::test]
    async fn a_callback_this_daemon_did_not_start_shows_a_refusal_page() {
        let mut state = test_state(Arc::new(RecordingTransport::default()));
        let dir = std::env::temp_dir().join(format!("vibebuddy-callback-{}", std::process::id()));
        state.account = Arc::new(account::Account::new(Some("http://127.0.0.1:9".to_owned()), Some(&dir), 7331));
        let callback = |code: Option<&str>, sign_in: Option<&str>| {
            get_account_callback(State(state.clone()), axum::extract::Query(CallbackQuery { code: code.map(Into::into), state: sign_in.map(Into::into) }))
        };
        let (status, page) = callback(Some("c"), Some("forged")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(page.0.contains("Not signed in"));
        assert_eq!(callback(None, None).await.0, StatusCode::BAD_REQUEST);
        assert!(!state.snapshot().await.account.signed_in);
    }

    #[tokio::test(start_paused = true)]
    async fn a_flash_is_done_only_once_the_new_firmware_reports_ready() {
        let state = test_state(Arc::new(RecordingTransport::default()));
        let waiting = tokio::spawn({
            let state = state.clone();
            async move { await_first_boot(&state, Duration::from_secs(15)).await }
        });

        tokio::time::sleep(Duration::from_secs(2)).await;
        assert_eq!(state.operation.lock().await.as_ref().map(|operation| operation.state), Some(OperationState::Running));

        publish_device_message(&state, DeviceMessage::Line("DISPLAY READY BUILD v9 2026-10-01".to_owned())).await;
        waiting.await.unwrap();
        assert_eq!(state.operation.lock().await.as_ref().map(|operation| operation.state), Some(OperationState::Done));
    }

    #[tokio::test(start_paused = true)]
    async fn a_box_that_stays_dark_asks_for_a_replug_then_finishes_after_it() {
        let state = test_state(Arc::new(RecordingTransport::default()));
        let waiting = tokio::spawn({
            let state = state.clone();
            async move { await_first_boot(&state, Duration::from_secs(15)).await }
        });

        tokio::time::sleep(Duration::from_secs(20)).await;
        assert_eq!(state.operation.lock().await.as_ref().map(|operation| operation.state), Some(OperationState::Replug));
        // No deadline on the replug: an hour later it is still waiting, not stuck in a state nothing watches.
        tokio::time::sleep(Duration::from_secs(3600)).await;
        assert_eq!(state.operation.lock().await.as_ref().map(|operation| operation.state), Some(OperationState::Replug));

        publish_device_message(&state, DeviceMessage::Line("DISPLAY READY BUILD v9 2026-10-01".to_owned())).await;
        waiting.await.unwrap();
        assert_eq!(state.operation.lock().await.as_ref().map(|operation| operation.state), Some(OperationState::Done));
    }

    #[tokio::test]
    async fn a_box_that_restarts_under_an_open_link_is_asked_again() {
        // A firmware update over the link restarts the box, but the bridge's port stays open: no `Connected`. What
        // the box said at boot leaves out its mode, screens and decoration, so it must be asked again (seen with a
        // box updated from 0.6.0 to 0.6.1, which kept the old firmware's missing decoration).
        let transport = Arc::new(RecordingTransport::default());
        let state = test_state(transport.clone());
        publish_device_message(&state, DeviceMessage::Connected { port: "/dev/cu.x".to_owned(), bridge: true, usb_serial: None }).await;
        publish_device_message(&state, DeviceMessage::Line("DISPLAY READY BUILD v0.6.0 2026-11-03".to_owned())).await;
        let hellos = || transport.events().iter().filter(|event| event.event == "device.hello").count();
        assert_eq!(hellos(), 1);

        for line in ["DISPLAY READY BUILD firmware-v0.6.1 2026-11-10", "FIRMWARE VERSION 0.6.1", "READY vibebuddy-fw 0.6.1"] {
            publish_device_message(&state, DeviceMessage::Line(line.to_owned())).await;
        }
        assert_eq!(hellos(), 2, "asked again once the box finished booting");
        let last_hello = transport.events().iter().rposition(|event| event.event == "device.hello").unwrap();
        assert!(transport.events().len() > last_hello + 1, "and given this computer's cards again");

        publish_device_message(&state, DeviceMessage::Line("DECORATION OFF".to_owned())).await;
        assert_eq!(state.device.lock().await.decoration.as_deref(), Some("off"));
    }

    #[tokio::test]
    async fn a_box_that_reports_its_key_is_paired_with_this_computer() {
        let transport = Arc::new(RecordingTransport::default());
        let mut state = test_state(transport.clone());
        let dir = std::env::temp_dir().join(format!("vibebuddy-pair-test-{}", std::process::id()));
        let identity = identity::Identity::load_or_create(&dir.join("identity"), "dragon's MacBook".to_owned()).unwrap();
        let key = identity.public_key();
        state.identity = Some(Arc::new(identity));

        publish_device_message(&state, DeviceMessage::Line("DISPLAY READY BUILD v9 2026-10-01".to_owned())).await;
        let pairs = || transport.events().into_iter().filter(|event| event.event == "device.pair").collect::<Vec<_>>();
        assert!(pairs().is_empty(), "firmware that can't pair gets no pair event");
        publish_device_message(&state, DeviceMessage::Line("BOX KEY 1Uc4Vh8Aby1bV4I08TphnmbwAm0AzHkw5RelizUGdRE".to_owned())).await;
        let pair = pairs().pop().expect("a pair event");
        assert_eq!(pair.event, "device.pair");
        assert_eq!(pair.extra["key"], key.as_str());
        assert_eq!(pair.extra["name"], "dragon's MacBook");
        assert!(
            !transport.events().iter().any(|event| event.event == "device.relay.set"),
            "nothing to give the box without a Relay"
        );
        state.relay = Some(relay::RelayConfig::new(state.identity.clone().unwrap(), None, false));
        publish_device_message(&state, DeviceMessage::Line("BOX KEY 1Uc4Vh8Aby1bV4I08TphnmbwAm0AzHkw5RelizUGdRE".to_owned())).await;
        let set = transport.events().into_iter().find(|event| event.event == "device.relay.set").expect("the Relay for the box");
        assert_eq!(set.extra["url"], relay::STAGING_URL);
        std::fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn only_the_cable_changes_the_remembered_box_key() {
        let transport = Arc::new(RecordingTransport::default());
        let mut state = test_state(transport.clone());
        let dir = std::env::temp_dir().join(format!("vibebuddy-box-key-test-{}", std::process::id()));
        state.identity = Some(Arc::new(identity::Identity::load_or_create(&dir.join("identity"), "a".to_owned()).unwrap()));
        state.state_dir = Some(dir.clone());
        let remembered = || std::fs::read_to_string(lan::box_key_file(&dir)).ok().map(|key| key.trim().to_owned());
        let old = "1Uc4Vh8Aby1bV4I08TphnmbwAm0AzHkw5RelizUGdRE";
        let new = "pm3f5yT3yi4s2P90TalP1NcUZD3xBTfETdlii-KnvWM";

        publish_device_message(&state, DeviceMessage::Connected { port: "/dev/cu.x".to_owned(), bridge: false, usb_serial: None }).await;
        publish_device_message(&state, DeviceMessage::Line(format!("BOX KEY {old}"))).await;
        assert_eq!(remembered().as_deref(), Some(old));

        // A box on the network or the Relay saying it has a new identity is not believed.
        for linked in [
            DeviceMessage::ConnectedNetwork { address: "192.168.1.23:7340".to_owned() },
            DeviceMessage::ConnectedRelay { url: "wss://relay.example".to_owned() },
        ] {
            publish_device_message(&state, linked).await;
            publish_device_message(&state, DeviceMessage::Line(format!("BOX KEY {new}"))).await;
            assert_eq!(remembered().as_deref(), Some(old));
        }

        // The box itself, on the cable, after a reset.
        publish_device_message(&state, DeviceMessage::Connected { port: "/dev/cu.x".to_owned(), bridge: false, usb_serial: None }).await;
        publish_device_message(&state, DeviceMessage::Line(format!("BOX KEY {new}"))).await;
        assert_eq!(remembered().as_deref(), Some(new));
        std::fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn wifi_is_set_only_over_the_cable_on_firmware_that_can() {
        let transport = Arc::new(RecordingTransport::default());
        let state = test_state(transport.clone());
        let request = || Json(WifiRequest { ssid: "Home".to_owned(), password: "secret".to_owned() });
        let (status, _) = post_wifi(State(state.clone()), request()).await;
        assert_eq!(status, StatusCode::CONFLICT, "nothing connected");

        publish_device_message(&state, DeviceMessage::Connected { port: "/dev/cu.x".to_owned(), bridge: false, usb_serial: None }).await;
        let (status, _) = post_wifi(State(state.clone()), request()).await;
        assert_eq!(status, StatusCode::CONFLICT, "firmware that can't pair would show it as agent activity");

        publish_device_message(&state, DeviceMessage::Line("BOX KEY 1Uc4Vh8Aby1bV4I08TphnmbwAm0AzHkw5RelizUGdRE".to_owned())).await;
        publish_device_message(&state, DeviceMessage::Line("WIFI NETWORK Home".to_owned())).await;
        publish_device_message(&state, DeviceMessage::Line("WIFI FAILED FourWayHandshakeTimeout".to_owned())).await;
        let (status, _) = post_wifi(State(state.clone()), request()).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(state.device.lock().await.wifi_error, None, "joining again forgets the old password's failure");
        let set = transport.events().into_iter().find(|event| event.event == "device.wifi.set").expect("sent");
        assert_eq!((set.extra["ssid"].as_str(), set.extra["password"].as_str()), (Some("Home"), Some("secret")));
        let (status, _) = post_wifi_forget(State(state.clone()), axum::body::Bytes::from_static(br#"{"ssid":"Home"}"#)).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        let forget = transport.events().into_iter().find(|event| event.event == "device.wifi.forget").expect("sent");
        assert_eq!(forget.extra["ssid"].as_str(), Some("Home"), "one network");
        let (status, _) = post_wifi_forget(State(state.clone()), axum::body::Bytes::from_static(b"{")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        publish_device_message(&state, DeviceMessage::ConnectedNetwork { address: "192.168.1.23:7340".to_owned() }).await;
        publish_device_message(&state, DeviceMessage::Line("BOX KEY 1Uc4Vh8Aby1bV4I08TphnmbwAm0AzHkw5RelizUGdRE".to_owned())).await;
        let (status, _) = post_wifi_forget(State(state.clone()), axum::body::Bytes::new()).await;
        assert_eq!(status, StatusCode::CONFLICT, "not over the network");
    }

    fn device_event(json: &str) -> DeviceMessage {
        DeviceMessage::Event(serde_json::from_str(json).expect("test event should parse"))
    }

    /// Wait for the `index`-th event to show up in the recording transport.
    async fn nth_event(transport: &RecordingTransport, index: usize) -> Event {
        for _ in 0..200 {
            if let Some(event) = transport.events().get(index) {
                return event.clone();
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("event {index} never showed up");
    }

    #[tokio::test]
    async fn the_last_hook_time_outlives_a_restart() {
        let dir = std::env::temp_dir().join(format!("vibebuddy-hooks-seen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut state = test_state(Arc::new(RecordingTransport::default()));
        state.state_dir = Some(dir.clone());
        let hook: CodexHook = serde_json::from_value(serde_json::json!({
            "session_id": "work",
            "turn_id": "t1",
            "hook_event_name": "UserPromptSubmit",
            "cwd": "/work/vibe-buddy",
        }))
        .unwrap();
        let _ = post_codex_hook(State(state.clone()), Json(hook)).await;
        let seen = state.hooks_seen.lock().await.clone();
        assert!(seen.codex.is_some());
        assert_eq!(HooksSeen::load(&dir.join(HooksSeen::FILE)), seen, "a restarted daemon reads it back");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn the_resident_sessions_own_hooks_make_no_card_announcement_or_stats() {
        let dir = std::env::temp_dir().join(format!("vibebuddy-main-resident-hooks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let transport = Arc::new(RecordingTransport::default());
        let mut state = test_state(transport.clone());
        state.resident = Some(Arc::new(resident::Resident::new(
            false,
            &dir,
            resident::Launcher::Codex,
            state.activities.clone(),
        )));
        let resident_cwd = dir.join("resident").display().to_string();
        for event in ["UserPromptSubmit", "PostToolUse", "Stop"] {
            let hook: CodexHook = serde_json::from_value(serde_json::json!({
                "session_id": "resident-thread",
                "turn_id": "t1",
                "hook_event_name": event,
                "cwd": resident_cwd,
            }))
            .unwrap();
            let _ = post_codex_hook(State(state.clone()), Json(hook)).await;
        }
        assert!(transport.events().is_empty());
        assert!(state.activities.lock().await.summaries().is_empty());
        assert_eq!(state.activities.lock().await.today().done, 0);

        // Any other Codex session still counts.
        let hook: CodexHook = serde_json::from_value(serde_json::json!({
            "session_id": "work",
            "turn_id": "t1",
            "hook_event_name": "UserPromptSubmit",
            "cwd": "/work/vibe-buddy",
        }))
        .unwrap();
        let _ = post_codex_hook(State(state.clone()), Json(hook)).await;
        assert_eq!(state.activities.lock().await.summaries().len(), 1);
        assert_eq!(state.snapshot().await.activities.len(), 1, "the status carries the Activities");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn the_resident_claude_sessions_hooks_make_no_card_and_the_key_is_never_sent_back() {
        let dir = resident::tests::temp_dir("main-claude");
        let transport = Arc::new(RecordingTransport::default());
        let mut state = test_state(transport.clone());
        let claude = resident_claude::tests::script();
        state.resident = Some(Arc::new(
            resident::tests::resident(&dir, &resident::tests::logged_in(), state.activities.clone())
                .with_claude(resident_claude::tests::brain(&dir, &claude, state.activities.clone())),
        ));

        let request = AnthropicKeyRequest { api_key: " ".to_owned() };
        assert_eq!(put_anthropic_key(State(state.clone()), Json(request)).await.status(), StatusCode::BAD_REQUEST);
        let request = AnthropicKeyRequest { api_key: "sk-ant-secret".to_owned() };
        let response = put_anthropic_key(State(state.clone()), Json(request)).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = http_body_util::BodyExt::collect(response.into_body()).await.unwrap().to_bytes();
        let info: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(info["anthropic_key_set"], true);
        assert!(!String::from_utf8_lossy(&body).contains("sk-ant-secret"));
        let request = BrainRequest { brain: resident::BrainChoice::Claude };
        let response = put_resident_brain(State(state.clone()), Json(request)).await;
        let body = http_body_util::BodyExt::collect(response.into_body()).await.unwrap().to_bytes();
        let info: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!((info["brain_setting"].as_str(), info["brain"].as_str(), info["ready"].as_bool()), (Some("claude"), Some("claude"), Some(true)));

        let resident = state.resident.clone().unwrap();
        resident.say("hi", &persona::Wearing::default()).await.unwrap();
        let session = resident.thread_id().unwrap();
        for event in ["UserPromptSubmit", "Stop"] {
            let hook: ClaudeHook = serde_json::from_value(serde_json::json!({
                "session_id": session,
                "prompt_id": "p1",
                "hook_event_name": event,
                "cwd": dir.join("resident").display().to_string(),
            }))
            .unwrap();
            let _ = post_claude_hook(State(state.clone()), Json(hook)).await;
        }
        assert!(transport.events().is_empty());
        assert!(state.activities.lock().await.summaries().is_empty());

        let response = delete_anthropic_key(State(state.clone())).await;
        let body = http_body_util::BodyExt::collect(response.into_body()).await.unwrap().to_bytes();
        let info: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!((info["anthropic_key_set"].as_bool(), info["problem"].as_str()), (Some(false), Some("anthropic_key_missing")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_voice_on_this_computer_is_picked_and_an_unknown_one_refused() {
        let dir = voice_keys::tests::scratch("main-reply-voice");
        let mut state = test_state(Arc::new(RecordingTransport::default()));
        let put = |state: &AppState, body: serde_json::Value| put_reply_voice(State(state.clone()), Json(serde_json::from_value(body).unwrap()));
        assert_eq!(put(&state, serde_json::json!({"way": "computer"})).await.status(), StatusCode::INTERNAL_SERVER_ERROR, "nowhere to keep it");

        let character = synthesis::new(state.account.clone(), state.voice_keys.clone());
        let local = Arc::new(local_voice::LocalVoice::in_dir(dir.join("models"), "http://127.0.0.1:9"));
        state.reply_voice = Arc::new(reply_voice::ReplyVoice::new(Some(&dir), state.voice_keys.clone(), character, Arc::new(synthesis::OwnServer { keys: state.voice_keys.clone() }), Some(local)));
        let response = put(&state, serde_json::json!({"voice": "linxi"})).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = http_body_util::BodyExt::collect(response.into_body()).await.unwrap().to_bytes();
        let answer: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(answer, serde_json::json!({"way": "character", "online": "character", "voice": "linxi", "voices": ["suqing", "linxi", "luchuan"], "model": {"state": "off"}}));
        assert_eq!(put(&state, serde_json::json!({"way": "computer", "voice": "mei"})).await.status(), StatusCode::BAD_REQUEST);
        assert_eq!(state.snapshot().await.reply_voice.way, reply_voice::Way::Character, "a refused change changes nothing");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn own_keys_are_set_and_cleared_and_never_sent_back() {
        let dir = voice_keys::tests::scratch("main");
        let mut state = test_state(Arc::new(RecordingTransport::default()));
        state.voice_keys = Arc::new(voice_keys::VoiceKeys::new(Some(&dir)));
        let put = |body: serde_json::Value| put_voice_keys(State(state.clone()), Json(serde_json::from_value(body).unwrap()));

        let response = put(serde_json::json!({"elevenlabs": "sk_eleven_secret", "volc": "volc_secret"})).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = http_body_util::BodyExt::collect(response.into_body()).await.unwrap().to_bytes();
        let answer: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let set = serde_json::json!({"set": true, "refused": false});
        let unset = serde_json::json!({"set": false, "refused": false});
        let qwen = serde_json::to_value(qwen::Status::default()).unwrap();
        assert_eq!(answer, serde_json::json!({"elevenlabs": set, "volc": set, "recognition": unset, "synthesis": unset, "qwen": qwen}));
        let status = serde_json::to_string(&state.snapshot().await).unwrap();
        assert!(status.contains(r#""voice_keys":{"elevenlabs":{"set":true"#), "{status}");
        assert!(!status.contains("secret") && !String::from_utf8_lossy(&body).contains("secret"));

        let response = put(serde_json::json!({"volc": null})).await;
        let body = http_body_util::BodyExt::collect(response.into_body()).await.unwrap().to_bytes();
        let answer: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!((answer["elevenlabs"]["set"].as_bool(), answer["volc"]["set"].as_bool()), (Some(true), Some(false)));
        assert_eq!(put(serde_json::json!({"openai": "k"})).await.status(), StatusCode::BAD_REQUEST);
        assert_eq!(put(serde_json::json!({"volc": 1})).await.status(), StatusCode::BAD_REQUEST);

        // A speech server of the user's own; a bad one changes nothing, the key beside it neither.
        let server = serde_json::json!({"url": "http://127.0.0.1:8000/v1/", "model": "whisper-1", "key": "sk_secret"});
        let response = put(serde_json::json!({"recognition": server})).await;
        let body = http_body_util::BodyExt::collect(response.into_body()).await.unwrap().to_bytes();
        let answer: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(answer["recognition"], serde_json::json!({"set": true, "refused": false, "url": "http://127.0.0.1:8000/v1", "model": "whisper-1"}));
        for bad in [serde_json::json!({"url": "nowhere", "model": "m"}), serde_json::json!({"model": "m"}), serde_json::json!("http://a/v1")] {
            assert_eq!(put(serde_json::json!({"elevenlabs": null, "recognition": bad})).await.status(), StatusCode::BAD_REQUEST);
        }
        assert!(state.voice_keys.status().recognition.set && state.voice_keys.status().elevenlabs.set);
        put(serde_json::json!({"recognition": null})).await;
        assert!(!state.voice_keys.status().recognition.set);

        let response = put(serde_json::json!({"qwen": {"key": "sk-secret", "voice": qwen::VOICES[3]}})).await;
        let body = http_body_util::BodyExt::collect(response.into_body()).await.unwrap().to_bytes();
        assert!(!String::from_utf8_lossy(&body).contains("secret"));
        let answer: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!((&answer["qwen"]["set"], &answer["qwen"]["voice"]), (&serde_json::json!(true), &serde_json::json!(qwen::VOICES[3])));
        assert_eq!(put(serde_json::json!({"volc": "k", "qwen": {"voice": "nova"}})).await.status(), StatusCode::BAD_REQUEST);
        assert!(!state.voice_keys.status().volc.set, "a bad one changes nothing");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn voices_are_listed_and_only_a_character_in_one_of_them_starts() {
        let dir = voice_keys::tests::scratch("making-main");
        let mut state = test_state(Arc::new(RecordingTransport::default()));
        state.making = Arc::new(making::Maker::new(Some(dir.clone()), None, state.account.clone(), state.voice_keys.clone(), Arc::new(own_voices::OwnVoices::new(Some(&dir)))));
        let voices = get_voices(State(state.clone())).await.0;
        assert!(voices.iter().any(|voice| voice.id == "wanwanxiaohe" && voice.provider == "volc" && !voice.own));
        let post = |voice: &str| {
            let body = serde_json::json!({"name": "Owl", "base": "ada", "voice": voice, "lines": [{"occasion": "done", "text": "Done."}]});
            post_character(State(state.clone()), Json(serde_json::from_value(body).unwrap()))
        };
        assert_eq!(post("elevenlabs:somebody").await.status(), StatusCode::BAD_REQUEST);
        assert_eq!(post("ada").await.status(), StatusCode::ACCEPTED);
        let status = serde_json::to_string(&state.snapshot().await).unwrap();
        assert!(status.contains(r#""making":{"id":"owl-"#), "{status}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_voice_of_ones_own_is_refused_without_a_key_and_an_unknown_one_isnt_forgotten() {
        let dir = voice_keys::tests::scratch("own-voice-main");
        let mut state = test_state(Arc::new(RecordingTransport::default()));
        state.making = Arc::new(making::Maker::new(Some(dir.clone()), None, state.account.clone(), state.voice_keys.clone(), Arc::new(own_voices::OwnVoices::new(Some(&dir)))));
        let post = |provider: &str| {
            let body = serde_json::json!({"provider": provider, "voice": "S_me", "name": "Me", "text": "Hi."});
            post_voice(State(state.clone()), Json(serde_json::from_value(body).unwrap()))
        };
        assert_eq!(post("volc").await.status(), StatusCode::BAD_REQUEST, "no own key");
        assert_eq!(post("openai").await.status(), StatusCode::BAD_REQUEST);
        assert_eq!(delete_voice(State(state.clone()), axum::extract::Path("own-00000000".to_owned())).await.0, StatusCode::NOT_FOUND);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_made_character_is_deleted_through_the_api_but_not_while_it_is_made() {
        let dir = voice_keys::tests::scratch("making-delete-main");
        let mut state = test_state(Arc::new(RecordingTransport::default()));
        state.making = Arc::new(making::Maker::new(Some(dir.clone()), None, state.account.clone(), state.voice_keys.clone(), Arc::new(own_voices::OwnVoices::new(Some(&dir)))));
        let body = serde_json::json!({"name": "Owl", "base": "ada", "voice": "ada", "lines": [{"occasion": "done", "text": "Done."}]});
        let started = post_character(State(state.clone()), Json(serde_json::from_value(body.clone()).unwrap())).await;
        let bytes = http_body_util::BodyExt::collect(started.into_body()).await.unwrap().to_bytes();
        let id = serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()["id"].as_str().unwrap().to_owned();
        let delete = |id: &str| delete_character(State(state.clone()), axum::extract::Path(id.to_owned()));
        // No service: the job fails at once, leaving its manifest; wait for that.
        for _ in 0..200 {
            if state.making.status().is_some_and(|status| status.state != "making") {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(dir.join(&id).join("manifest.json").is_file());
        assert_eq!(delete("..").await.0, StatusCode::NOT_FOUND);
        assert_eq!(delete("nobody-00000000").await.0, StatusCode::NOT_FOUND);
        assert_eq!(delete(&id).await.0, StatusCode::OK);
        assert!(!dir.join(&id).exists() && dir.is_dir());
        assert_eq!(delete(&id).await.0, StatusCode::NOT_FOUND);
        // One whose job runs (marked, not run) stays.
        let (running, _) = state.making.begin(&serde_json::from_value(body).unwrap()).unwrap();
        assert_eq!(delete(&running).await.0, StatusCode::CONFLICT);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_presets_lines_are_served_for_the_app_to_start_from() {
        let get = |id: &str| get_preset_lines(axum::extract::Path(id.to_owned()));
        let response = get("wanwanxiaohe").await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = http_body_util::BodyExt::collect(response.into_body()).await.unwrap().to_bytes();
        let lines: Vec<serde_json::Value> = serde_json::from_slice(&body).unwrap();
        assert_eq!(lines.len(), 55);
        assert!(lines[0]["occasion"].is_string() && lines[0]["text"].is_string(), "{:?}", lines[0]);
        assert_eq!(get("robot").await.status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn the_app_version_leads_the_build_identity() {
        assert_eq!(
            build_identity_from(Some("0.3.0"), "abc1234", "2026-09-16 10:50"),
            "0.3.0 abc1234 2026-09-16 10:50"
        );
        assert_eq!(build_identity_from(None, "abc1234", ""), "abc1234");
    }

    /// A recognizer that is never called: these tests only look at whether voice is offered.
    struct SilentRecognizer;

    impl speech::Recognizer for SilentRecognizer {
        fn recognize(&self, _wav: &[u8]) -> Result<speech::Transcript, speech::RecognitionError> {
            Ok(speech::Transcript::default())
        }
    }

    #[tokio::test]
    async fn voice_is_offered_after_each_build_report_over_every_link_and_the_fast_uart_bridge() {
        let dir = std::env::temp_dir().join(format!("vibebuddy-voice-offer-{}", std::process::id()));
        let offers = |transport: &RecordingTransport| {
            transport.events().iter().filter(|event| event.event == "voice.available").map(|event| event.extra["on"].clone()).collect::<Vec<_>>()
        };
        let build = || DeviceMessage::Line("DISPLAY READY BUILD v9 2026-10-01".to_owned());
        for enabled in [true, false] {
            let transport = Arc::new(RecordingTransport::default());
            let mut state = test_state(transport.clone());
            let resident = Arc::new(resident::Resident::new(enabled, &dir, resident::Launcher::Codex, Arc::default()));
            resident.note(None);
            state.voice = Arc::new(voice::Voice::new(Some(Arc::new(SilentRecognizer)), Some(resident)));

            publish_device_message(&state, DeviceMessage::Connected { port: "/dev/cu.x".to_owned(), bridge: false, usb_serial: None }).await;
            assert!(offers(&transport).is_empty(), "a new link starts with voice off");
            publish_device_message(&state, build()).await;
            // The box rebooting on the same link reports its build again, and forgets.
            publish_device_message(&state, build()).await;
            publish_device_message(&state, DeviceMessage::ConnectedNetwork { address: "192.168.1.23:7340".to_owned() }).await;
            publish_device_message(&state, build()).await;
            let expected = if enabled { vec![serde_json::json!(true); 3] } else { Vec::new() };
            assert_eq!(offers(&transport), expected);

            // Over the Relay too: the audio comes over the link, which is end-to-end encrypted there (ADR-0018).
            publish_device_message(&state, DeviceMessage::ConnectedRelay { url: "wss://relay.example".to_owned() }).await;
            publish_device_message(&state, build()).await;
            let expected = if enabled { vec![serde_json::json!(true); 4] } else { Vec::new() };
            assert_eq!(offers(&transport), expected, "over the Relay");
            // Over the UART bridge only once it runs fast; until its rate settles, nothing.
            publish_device_message(&state, DeviceMessage::Connected { port: "/dev/cu.wchusbserial1".to_owned(), bridge: true, usb_serial: None }).await;
            publish_device_message(&state, build()).await;
            assert_eq!(offers(&transport), expected, "not before the bridge's rate settles");
            publish_device_message(&state, DeviceMessage::BridgeRate { baud: serial_transport::FAST_BAUD_RATE, switches: true }).await;
            publish_device_message(&state, build()).await;
            let expected = if enabled { vec![serde_json::json!(true); 6] } else { Vec::new() };
            assert_eq!(offers(&transport), expected, "on the bridge at 921600, as the rate settles and on each build");

            // Firmware that can't move the bridge: off, saying why and what to do.
            publish_device_message(&state, DeviceMessage::Connected { port: "/dev/cu.wchusbserial1".to_owned(), bridge: true, usb_serial: None }).await;
            publish_device_message(&state, build()).await;
            publish_device_message(&state, DeviceMessage::BridgeRate { baud: 115_200, switches: false }).await;
            let mut expected = expected;
            if enabled {
                expected.push(serde_json::json!(false));
                let off = transport.events().last().unwrap().clone();
                assert_eq!(off.extra["reason"], "slow_link");
                assert_eq!(off.message.as_deref(), Some("Update my firmware, or use my other USB port, to talk to me."));
            }
            assert_eq!(offers(&transport), expected, "off at 115200");
            assert_eq!(voice_off(&state).await.as_deref(), Some("bridge_firmware"));
            publish_device_message(&state, DeviceMessage::BridgeRate { baud: 115_200, switches: true }).await;
            if enabled {
                assert_eq!(transport.events().last().unwrap().message.as_deref(), Some("This port is too slow for voice. Use my other USB port."));
            }
            assert_eq!(voice_off(&state).await.as_deref(), Some("bridge_slow"));
            publish_device_message(&state, DeviceMessage::Disconnected).await;
            assert_eq!(voice_off(&state).await, None, "no box, nothing about its cable");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn the_voice_commands_switch_offers_voice_to_the_box_and_withdraws_it() {
        let dir = resident::tests::temp_dir("main-switch");
        let transport = Arc::new(RecordingTransport::default());
        let mut state = test_state(transport.clone());
        let script = resident::tests::logged_in();
        let launch = script.clone();
        let resident = Arc::new(resident::Resident::new(
            false,
            &dir,
            resident::Launcher::Fake(Box::new(move || resident::tests::fake_server(launch.clone()))),
            Arc::default(),
        ));
        state.resident = Some(resident.clone());
        state.voice = Arc::new(voice::Voice::new(Some(Arc::new(SilentRecognizer)), Some(resident.clone())));
        let offers = || {
            transport
                .events()
                .iter()
                .filter(|event| event.event == "voice.available")
                .map(|event| (event.extra["on"].clone(), event.extra.get("reason").cloned()))
                .collect::<Vec<_>>()
        };
        publish_device_message(&state, DeviceMessage::Connected { port: "/dev/cu.x".to_owned(), bridge: false, usb_serial: None }).await;
        publish_device_message(&state, DeviceMessage::Line("DISPLAY READY BUILD v9 2026-10-01".to_owned())).await;
        assert!(offers().is_empty(), "off by default: the box isn't offered voice");

        let on = put_resident_on(State(state.clone()), Json(OnRequest { on: true })).await;
        assert_eq!(on.status(), StatusCode::OK);
        assert_eq!(offers(), [(serde_json::json!(true), None)]);

        put_resident_on(State(state.clone()), Json(OnRequest { on: false })).await;
        assert_eq!(offers().last(), Some(&(serde_json::json!(false), None)), "off with no reason to show");
        let Json(info) = get_resident(State(state)).await;
        assert!(!info.enabled && !info.forced);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn the_box_is_told_each_time_the_resident_session_becomes_ready_or_stops_being() {
        let dir = resident::tests::temp_dir("main-readiness-offer");
        let transport = Arc::new(RecordingTransport::default());
        let mut state = test_state(transport.clone());
        let resident = Arc::new(resident::tests::resident(&dir, &resident::tests::logged_in(), Arc::default()));
        state.resident = Some(resident.clone());
        state.voice = Arc::new(voice::Voice::new(Some(Arc::new(SilentRecognizer)), Some(resident.clone())));
        let offers = || {
            transport.events().iter().filter(|event| event.event == "voice.available").map(|event| event.extra["on"].clone()).collect::<Vec<_>>()
        };
        let settle = || tokio::time::sleep(Duration::from_millis(50));
        let build = || DeviceMessage::Line("DISPLAY READY BUILD v9 2026-10-01".to_owned());

        publish_device_message(&state, DeviceMessage::Connected { port: "/dev/cu.x".to_owned(), bridge: false, usb_serial: None }).await;
        publish_device_message(&state, build()).await;
        assert_eq!(offers(), [serde_json::json!(false)], "not offered before the session is found ready");
        assert_eq!(transport.events().last().unwrap().extra["reason"], "not_ready");

        // The first check finds Codex installed and logged in.
        follow_resident_readiness(&state, resident.clone());
        settle().await;
        assert_eq!(offers(), [serde_json::json!(false), serde_json::json!(true)]);
        resident.note(Some(resident::Problem::CodexLoggedOut));
        settle().await;
        assert_eq!(offers(), [serde_json::json!(false), serde_json::json!(true), serde_json::json!(false)], "withdrawn when the user logs out");
        assert_eq!(transport.events().last().unwrap().extra["reason"], "not_ready");
        resident.note(Some(resident::Problem::CodexMissing));
        settle().await;
        assert_eq!(offers().len(), 3, "still not ready: nothing new to tell");

        // On the UART bridge at 115200 voice stays off whatever the session does, and the box hears why each time.
        publish_device_message(&state, DeviceMessage::Connected { port: "/dev/cu.wchusbserial1".to_owned(), bridge: true, usb_serial: None }).await;
        publish_device_message(&state, build()).await;
        assert_eq!(offers().len(), 3, "nothing before the bridge's rate settles");
        publish_device_message(&state, DeviceMessage::BridgeRate { baud: 115_200, switches: false }).await;
        resident.note(None);
        settle().await;
        assert_eq!(offers()[3..], [serde_json::json!(false), serde_json::json!(false)]);
        assert_eq!(transport.events().last().unwrap().extra["reason"], "slow_link");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn signing_out_with_no_server_tells_the_box_voice_is_to_be_set_up() {
        let dir = resident::tests::temp_dir("main-own-key-offer");
        let transport = Arc::new(RecordingTransport::default());
        let mut state = test_state(transport.clone());
        let resident = Arc::new(resident::tests::resident(&dir, &resident::tests::logged_in(), Arc::default()));
        resident.note(None);
        state.account = Arc::new(account::signed_in_for_tests(&dir.join("config"), "tok"));
        state.voice_keys = Arc::new(voice_keys::VoiceKeys::new(Some(&dir.join("config"))));
        // The daemon's own recognizer: no server of the user's own, so our service while signed in.
        let recognizer = speech::new(state.account.clone(), state.voice_keys.clone());
        state.voice = Arc::new(voice::Voice::new(Some(recognizer), Some(resident)));
        let offers = || {
            transport
                .events()
                .iter()
                .filter(|event| event.event == "voice.available")
                .map(|event| (event.extra["on"].clone(), event.extra.get("reason").cloned(), event.message.clone()))
                .collect::<Vec<_>>()
        };
        let settle = || tokio::time::sleep(Duration::from_millis(50));
        publish_device_message(&state, DeviceMessage::Connected { port: "/dev/cu.x".to_owned(), bridge: false, usb_serial: None }).await;
        publish_device_message(&state, DeviceMessage::Line("DISPLAY READY BUILD v9 2026-10-01".to_owned())).await;
        follow_account(&state);
        follow_voice_keys(&state);
        assert_eq!(offers(), [(serde_json::json!(true), None, None)], "signed in, voice goes to our service");

        state.account.forget();
        settle().await;
        let (on, reason, message) = offers().last().unwrap().clone();
        assert_eq!((on, reason), (serde_json::json!(false), Some(serde_json::json!("own_key"))));
        assert_eq!(message.as_deref(), Some("Set up voice on the computer to talk to me."));
        assert_eq!(voice_off(&state).await.as_deref(), Some("own_key"));

        // A server of the user's own brings voice back, signed out or not.
        let server = voice_keys::tests::endpoint("http://127.0.0.1:9/v1", None, None);
        state.voice_keys.change(&[], &[(voice_keys::Service::Recognition, Some(server))]).unwrap();
        settle().await;
        assert_eq!(offers().last().unwrap(), &(serde_json::json!(true), None, None));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn the_resident_info_carries_a_revision_without_starting_the_app_server() {
        let dir = resident::tests::temp_dir("main-revision");
        let script = resident::tests::logged_in();
        let mut state = test_state(Arc::new(RecordingTransport::default()));
        state.resident = Some(Arc::new(resident::tests::resident(&dir, &script, Arc::default())));

        let Json(info) = get_resident(State(state.clone())).await;
        assert_eq!(
            serde_json::to_value(&info).unwrap(),
            serde_json::json!({
                "enabled": true,
                "forced": true,
                "thread_id": null,
                "revision": 0,
                "ready": true,
                "problem": null,
                "brain": "codex",
                "brain_setting": "auto",
                "anthropic_key_set": false,
                "voice_off": null,
            })
        );
        assert_eq!(script.lock().unwrap().starts, 0, "asking never starts the app-server");

        state.resident.as_ref().unwrap().say("hi", &persona::Wearing::default()).await.unwrap();
        let Json(info) = get_resident(State(state.clone())).await;
        assert_eq!(info.thread_id.as_deref(), Some("new-thread"));
        assert_eq!(info.revision, 2, "a new thread and one turn");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn status_reflects_device_lines_hooks_and_config() {
        let transport = Arc::new(RecordingTransport::default());
        let state = test_state(transport);
        publish_device_message(&state, DeviceMessage::Connected { port: "/dev/cu.test".to_owned(), bridge: true, usb_serial: None }).await;
        publish_device_message(&state, DeviceMessage::Line("MODE LEISURE".to_owned())).await;
        publish_device_message(&state, DeviceMessage::Line("VOICES hsiaoyu".to_owned())).await;
        state.hooks_seen.lock().await.codex = Some(chrono::Local::now());

        let Json(status) = get_status(State(state.clone())).await;
        assert!(status.device.connected);
        assert_eq!(status.device.mode.as_deref(), Some("leisure"));
        assert_eq!(status.device.voice.as_deref(), Some("hsiaoyu"));
        assert!(status.hooks.codex.is_some());
        assert!(status.hooks.claude.is_none());
        assert_eq!(status.config, Config::default());
        assert!(status.operation.is_none());
    }

    #[tokio::test]
    async fn the_status_stream_pushes_a_snapshot_first_and_again_on_change() {
        use axum::body::to_bytes;
        use axum::response::IntoResponse;
        use http_body_util::BodyExt;

        let transport = Arc::new(RecordingTransport::default());
        let state = test_state(transport);
        let response = status_stream(State(state.clone())).await.into_response();
        let mut body = response.into_body();
        let first = body.frame().await.expect("first snapshot is pushed").expect("frame is readable");
        let first = String::from_utf8_lossy(first.data_ref().expect("data frame")).into_owned();
        assert!(first.starts_with("event: status\n"), "{first}");
        assert!(first.contains("\"connected\":false"), "{first}");

        publish_device_message(&state, DeviceMessage::Connected { port: "/dev/cu.s".to_owned(), bridge: false, usb_serial: None }).await;
        let second = body.frame().await.expect("another snapshot is pushed after the status changes").expect("frame is readable");
        let second = String::from_utf8_lossy(second.data_ref().expect("data frame")).into_owned();
        assert!(second.contains("\"connected\":true"), "{second}");
        let _ = to_bytes; // only the frame interface is used
    }

    #[tokio::test]
    async fn config_put_is_persisted_to_the_file() {
        let dir = std::env::temp_dir().join(format!("vibebuddyd-config-{}", std::process::id()));
        let path = dir.join("config.json");
        let transport = Arc::new(RecordingTransport::default());
        let state = AppState::new(
            transport,
            ActivityTracker::default(),
            SessionTitles::disabled(),
            Some(path.clone()),
        );
        let wanted = Config { voice: Some("hsiaochen".to_owned()), notify_link: false, check_updates: Some(true), relay: false };
        let Json(returned) = put_config(State(state.clone()), Json(wanted.clone())).await;
        assert_eq!(returned, wanted);
        assert_eq!(Config::load(&path), wanted);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_screenshot_is_assembled_from_shot_lines_into_a_png() {
        let transport = Arc::new(RecordingTransport::default());
        let state = test_state(transport.clone());
        let handle = tokio::spawn({
            let state = state.clone();
            async move { post_screenshot(State(state)).await }
        });
        nth_event(&transport, 0).await;
        assert_eq!(transport.events()[0].event, "device.screenshot");
        publish_device_message(&state, DeviceMessage::Line("SHOT BEGIN 320x240 BACKLIGHT ON".to_owned())).await;
        for _ in 0..240 {
            publish_device_message(&state, DeviceMessage::Line("SHOT 0000:320".to_owned())).await;
        }
        publish_device_message(&state, DeviceMessage::Line("SHOT END".to_owned())).await;
        let response = handle.await.expect("screenshot task should not panic");
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["content-type"], "image/png");
    }

    async fn body_json(response: axum::response::Response) -> serde_json::Value {
        let body = http_body_util::BodyExt::collect(response.into_body()).await.unwrap().to_bytes();
        serde_json::from_slice(&body).unwrap()
    }

    async fn edition_box(state: &AppState) {
        for line in ["BOX KEY abc", "EDITION acme"] {
            publish_device_message(state, DeviceMessage::Line(line.to_owned())).await;
        }
    }

    #[tokio::test]
    async fn an_ordinary_box_has_no_edition_card_nor_its_commands() {
        let transport = Arc::new(RecordingTransport::default());
        let state = test_state(transport.clone());
        assert_eq!(get_edition(State(state.clone())).await.status(), StatusCode::NOT_FOUND);
        assert_eq!(post_edition_preview(State(state.clone())).await.status(), StatusCode::NOT_FOUND);
        assert_eq!(post_edition_restore(State(state.clone())).await.status(), StatusCode::NOT_FOUND);
        assert!(transport.events().is_empty(), "nothing goes to the box");
    }

    #[tokio::test]
    async fn the_edition_card_comes_from_the_box_once() {
        let transport = Arc::new(RecordingTransport::default());
        let state = test_state(transport.clone());
        edition_box(&state).await;
        let handle = tokio::spawn({
            let state = state.clone();
            async move { get_edition(State(state)).await }
        });
        assert_eq!(nth_event(&transport, 0).await.event, "device.edition");
        for line in ["CARD BEGIN acme", "CARD NAME Acme Bot", "CARD SUMMARY Says hello.", "CARD LOOK TE9P", "CARD LOOK Sw==", "CARD END"] {
            publish_device_message(&state, DeviceMessage::Line(line.to_owned())).await;
        }
        let response = handle.await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let card = serde_json::json!({"id": "acme", "name": "Acme Bot", "summary": "Says hello.", "look": "TE9PSw=="});
        assert_eq!(body_json(response).await, card);
        let again = get_edition(State(state.clone())).await;
        assert_eq!(body_json(again).await, card);
        assert_eq!(transport.events().len(), 1, "kept for the connected box");
    }

    #[tokio::test]
    async fn the_preview_plays_on_the_box() {
        let transport = Arc::new(RecordingTransport::default());
        let state = test_state(transport.clone());
        edition_box(&state).await;
        assert_eq!(post_edition_preview(State(state)).await.status(), StatusCode::ACCEPTED);
        assert_eq!(transport.events()[0].event, "device.edition.preview");
    }

    #[tokio::test]
    async fn a_restore_reports_progress_and_the_character_it_wears() {
        let transport = Arc::new(RecordingTransport::default());
        let state = test_state(transport.clone());
        edition_box(&state).await;
        assert_eq!(post_edition_restore(State(state.clone())).await.status(), StatusCode::ACCEPTED);
        assert_eq!(nth_event(&transport, 0).await.event, "device.edition.restore");
        assert_eq!(post_edition_restore(State(state.clone())).await.status(), StatusCode::CONFLICT, "one operation at a time");
        for line in ["EDITION RESTORE 0", "EDITION RESTORE 50"] {
            publish_device_message(&state, DeviceMessage::Line(line.to_owned())).await;
        }
        for _ in 0..200 {
            if state.operation.lock().await.as_ref().is_some_and(|operation| operation.progress >= 0.5) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(state.operation.lock().await.as_ref().unwrap().progress, 0.5);
        for line in ["EDITION RESTORE 100", "VOICES acme"] {
            publish_device_message(&state, DeviceMessage::Line(line.to_owned())).await;
        }
        for _ in 0..200 {
            if state.operation.lock().await.as_ref().is_some_and(|operation| operation.state != OperationState::Running) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let operation = state.operation.lock().await.clone().unwrap();
        assert_eq!((operation.kind, operation.state, operation.message.as_str()), (OperationKind::VoicePack, OperationState::Done, "wrote acme"));
        assert_eq!(state.written.lock().await.id.as_deref(), Some("acme"));
    }

    #[tokio::test]
    async fn a_failed_restore_says_why() {
        let transport = Arc::new(RecordingTransport::default());
        let state = test_state(transport.clone());
        edition_box(&state).await;
        post_edition_restore(State(state.clone())).await;
        nth_event(&transport, 0).await;
        publish_device_message(&state, DeviceMessage::Line("EDITION RESTORE FAILED flash".to_owned())).await;
        for _ in 0..200 {
            if state.operation.lock().await.as_ref().is_some_and(|operation| operation.state == OperationState::Failed) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("the restore never failed: {:?}", state.operation.lock().await);
    }

    #[tokio::test]
    async fn identify_sends_the_device_command() {
        let transport = Arc::new(RecordingTransport::default());
        let (status, _) = post_identify(State(test_state(transport.clone()))).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(transport.events()[0].event, "device.identify");
    }

    #[tokio::test]
    async fn only_an_offered_device_can_be_chosen_as_the_box() {
        let state = test_state(Arc::new(RecordingTransport::default()));
        let request = ChoiceRequest { usb_serial: "98:88:E0:06:8B:CC".to_owned() };
        let (status, Json(response)) = post_choice(State(state), Json(request)).await;
        assert_eq!(status, StatusCode::CONFLICT, "nothing was offered");
        assert!(!response.accepted);
    }

    #[tokio::test]
    async fn setting_the_volume_sends_the_level_to_the_device() {
        let transport = Arc::new(RecordingTransport::default());
        let request = VolumeRequest { level: 40, preview: true };
        let (status, _) = post_volume(State(test_state(transport.clone())), Json(request)).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        let event = &transport.events()[0];
        assert_eq!(event.event, "device.volume");
        assert_eq!(event.extra["level"], 40);
        assert_eq!(event.extra["preview"], true);
    }

    #[tokio::test]
    async fn a_volume_outside_the_range_is_refused_before_reaching_the_device() {
        let transport = Arc::new(RecordingTransport::default());
        let request = VolumeRequest { level: 10, preview: false };
        let (status, Json(response)) = post_volume(State(test_state(transport.clone())), Json(request)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(!response.accepted);
        assert!(transport.events().is_empty());
    }

    #[tokio::test]
    async fn choosing_the_screens_sends_the_style_to_the_device() {
        let transport = Arc::new(RecordingTransport::default());
        let request = ScreensRequest { style: "korekore".to_owned() };
        let (status, _) = post_screens(State(test_state(transport.clone())), Json(request)).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        let event = &transport.events()[0];
        assert_eq!(event.event, "device.screens");
        assert_eq!(event.extra["style"], "korekore");
    }

    #[tokio::test]
    async fn an_unknown_screen_style_is_refused_before_reaching_the_device() {
        let transport = Arc::new(RecordingTransport::default());
        let request = ScreensRequest { style: "Robot".to_owned() };
        let (status, Json(response)) = post_screens(State(test_state(transport.clone())), Json(request)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(!response.accepted);
        assert!(transport.events().is_empty());
    }

    #[tokio::test]
    async fn choosing_a_decoration_sends_it_to_the_device_and_an_unknown_one_is_refused() {
        let transport = Arc::new(RecordingTransport::default());
        let request = DecorationRequest { name: "christmas".to_owned() };
        let (status, _) = post_decoration(State(test_state(transport.clone())), Json(request)).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        let event = &transport.events()[0];
        assert_eq!(event.event, "device.decoration");
        assert_eq!(event.extra["name"], "christmas");
        let request = DecorationRequest { name: "Christmas".to_owned() };
        let (status, Json(response)) = post_decoration(State(test_state(transport.clone())), Json(request)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(!response.accepted);
        assert_eq!(transport.events().len(), 1);
    }

    fn no_query() -> axum::extract::Query<PackQuery> {
        axum::extract::Query(PackQuery::default())
    }

    fn sample_pack(voice: &str, payload_len: usize) -> Vec<u8> {
        let mut pack = vec![0_u8; 256 + payload_len];
        pack[0..4].copy_from_slice(b"VBVP");
        pack[16..16 + voice.len()].copy_from_slice(voice.as_bytes());
        for (index, byte) in pack[256..].iter_mut().enumerate() {
            *byte = index as u8;
        }
        pack
    }

    #[tokio::test]
    async fn writing_a_voice_pack_waits_for_each_acknowledgement() {
        let transport = Arc::new(RecordingTransport::default());
        let state = test_state(transport.clone());
        let pack = sample_pack("custom", 1000); // 1256 bytes → two chunks

        let query = PackQuery { lender: Some("ada".to_owned()), address: Some("boss".to_owned()) };
        let (status, _) = post_voice_pack(State(state.clone()), axum::extract::Query(query), Bytes::from(pack.clone())).await;
        assert_eq!(status, StatusCode::ACCEPTED);

        let begin = nth_event(&transport, 0).await;
        assert_eq!(begin.event, "voice.begin");
        assert_eq!(begin.extra["size"], 1256);
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(transport.events().len(), 1, "no chunk may be sent before ready arrives");

        publish_device_message(&state, device_event(r#"{"version":1,"event":"voice.ready","seq":-1}"#)).await;
        let first = nth_event(&transport, 1).await;
        assert_eq!(first.event, "voice.chunk");
        assert_eq!(first.extra["seq"], 0);
        assert_eq!(first.extra["crc"], crc32fast::hash(&pack[..672]));
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(transport.events().len(), 2, "the next chunk may not be sent before the ack arrives");

        publish_device_message(&state, device_event(r#"{"version":1,"event":"voice.ack","seq":0}"#)).await;
        let second = nth_event(&transport, 2).await;
        assert_eq!(second.extra["seq"], 1);
        assert_eq!(second.extra["crc"], crc32fast::hash(&pack[672..]));
        publish_device_message(&state, device_event(r#"{"version":1,"event":"voice.ack","seq":1}"#)).await;
        let end = nth_event(&transport, 3).await;
        assert_eq!(end.event, "voice.end");

        publish_device_message(&state, device_event(r#"{"version":1,"event":"voice.written","voice":"custom"}"#)).await;
        for _ in 0..200 {
            if state.operation.lock().await.as_ref().map(|op| op.state) == Some(OperationState::Done) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let operation = state.operation.lock().await.clone().expect("an operation should be recorded");
        assert_eq!(operation.state, OperationState::Done);
        assert_eq!(state.config.lock().await.voice.as_deref(), Some("custom"));
        // What the App said about it is kept: the custom Character speaks with Ada's persona and calls the user boss.
        assert_eq!(
            wearing(&state).await,
            persona::Wearing { character: Some("ada".to_owned()), address: Some("boss".to_owned()) }
        );
    }

    #[tokio::test]
    async fn a_device_error_fails_the_voice_pack_operation() {
        let transport = Arc::new(RecordingTransport::default());
        let state = test_state(transport.clone());
        let pack = sample_pack("hsiaoyu", 100);
        let _ = post_voice_pack(State(state.clone()), no_query(), Bytes::from(pack)).await;
        nth_event(&transport, 0).await;
        publish_device_message(
            &state,
            device_event(r#"{"version":1,"event":"voice.error","seq":-1,"message":"ESP_ERR_INVALID_SIZE"}"#),
        )
        .await;
        for _ in 0..200 {
            if state.operation.lock().await.as_ref().map(|op| op.state) == Some(OperationState::Failed) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let operation = state.operation.lock().await.clone().expect("an operation should be recorded");
        assert_eq!(operation.state, OperationState::Failed);
        assert!(operation.message.contains("ESP_ERR_INVALID_SIZE"), "{}", operation.message);
        assert_eq!(state.config.lock().await.voice, None);
    }

    #[tokio::test]
    async fn a_second_write_is_refused_while_one_is_running_and_garbage_is_rejected() {
        let transport = Arc::new(RecordingTransport::default());
        let state = test_state(transport.clone());
        let (status, _) = post_voice_pack(State(state.clone()), no_query(), Bytes::from_static(b"not a pack")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let _ = post_voice_pack(State(state.clone()), no_query(), Bytes::from(sample_pack("a", 10))).await;
        let (status, _) = post_voice_pack(State(state.clone()), no_query(), Bytes::from(sample_pack("b", 10))).await;
        assert_eq!(status, StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn post_event_accepts_and_frames_valid_event() {
        let transport = Arc::new(RecordingTransport::default());
        let event: Event =
            serde_json::from_str(r#"{"version":1,"event":"task.done","title":"Hello"}"#)
                .expect("test message should parse");

        let (status, Json(response)) =
            post_event(State(test_state(transport.clone())), Json(event)).await;

        assert_eq!(status, StatusCode::ACCEPTED);
        assert!(response.accepted);
        assert_eq!(
            transport.frames.lock().expect("mutex should not be poisoned").as_slice(),
            [b"{\"version\":1,\"event\":\"task.done\",\"title\":\"Hello\"}\n"]
        );
    }

    #[test]
    fn heartbeat_carries_build_local_hour_and_day() {
        let frame = heartbeat_event("abc1234 2026-09-15 12:00", 23, 20260915)
            .to_ndjson()
            .expect("heartbeat should encode");
        let text = String::from_utf8(frame).expect("heartbeat must be UTF-8");
        assert!(text.contains(r#""event":"device.heartbeat""#));
        assert!(text.contains(r#""build":"abc1234 2026-09-15 12:00""#));
        assert!(text.contains(r#""hour":23"#));
        assert!(text.contains(r#""day":20260915"#));
    }

    #[test]
    fn local_day_packs_year_month_and_day() {
        use chrono::TimeZone;
        let now = chrono::Local.with_ymd_and_hms(2026, 9, 15, 23, 59, 0).unwrap();
        assert_eq!(local_day(&now), 20260915);
    }

    #[test]
    fn a_focus_event_names_the_tapped_card() {
        let event: Event = serde_json::from_str(r#"{"version":1,"event":"focus","task":"0d4e77c3"}"#).expect("focus event should parse");
        assert_eq!(tapped_card(&event), Some("0d4e77c3"));
        let button: Event = serde_json::from_str(r#"{"version":1,"event":"button","button":"K2","action":"press"}"#).expect("button event should parse");
        assert_eq!(tapped_card(&button), None);
    }

    #[test]
    fn only_a_k2_press_requests_source_opening() {
        let event: Event = serde_json::from_str(
            r#"{"version":1,"event":"button","button":"K2","action":"press"}"#,
        )
        .expect("button event should parse");
        assert!(is_k2_press(&event));

        let release: Event = serde_json::from_str(
            r#"{"version":1,"event":"button","button":"K2","action":"release"}"#,
        )
        .expect("release event should parse");
        assert!(!is_k2_press(&release));
    }
}
