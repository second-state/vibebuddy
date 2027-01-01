//! The daemon's status snapshot, read only as far as the app needs it, and the tray menu derived from it.
//! Mirrors `MenuState.swift` so both apps say the same thing.

use serde::{Deserialize, Serialize};

use crate::i18n::tr;

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Status {
    pub daemon: DaemonInfo,
    pub device: Device,
    pub today: Today,
    pub hooks: Hooks,
    pub operation: Option<Operation>,
    pub config: Config,
    /// What the update manifest offers (ADR-0010); absent from older daemons.
    pub updates: Option<Updates>,
    /// Every Activity, newest first, as the box's task cards show them; empty from older daemons.
    pub activities: Vec<Activity>,
    /// The VibeBuddy account this computer is signed in to (ADR-0018); older daemons don't say, which reads as not
    /// available.
    pub account: Account,
    /// Which of the user's own keys for spoken replies are set (ADR-0023); absent from older daemons.
    pub voice_keys: Option<VoiceKeys>,
    /// What hears voice commands; absent from older daemons, which can only do it online.
    pub recognition: Option<Recognition>,
    /// Whether this computer speaks the replies; absent from older daemons, which can't.
    pub reply_voice: Option<ReplyVoice>,
    /// The Character being made, or the last one made since the daemon started (ADR-0023); absent when there is none,
    /// and from older daemons.
    pub making: Option<crate::making::Making>,
    /// Every VibePlay paired with this computer or found on the network (ADR-0025); absent from older daemons.
    pub vibeplays: Option<Vec<VibePlay>>,
}

/// A VibePlay, the game handheld that shows the buddy beside the box (ADR-0025, docs/vibeplay.md).
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct VibePlay {
    pub key: String,
    pub name: String,
    /// Paired with this computer.
    pub paired: bool,
    pub connected: bool,
    pub address: Option<String>,
}

/// What hears voice commands: online, or a model on this computer.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Recognition {
    /// `service` (VibeBuddy's), `groq`, `server` (the user's own) or `computer`.
    pub choice: String,
    /// The one of them online used now, or to go back to from this computer.
    pub online: String,
    pub model: VoiceModel,
}

/// What speaks the replies.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct ReplyVoice {
    /// `character`, `server` (the user's own) or `computer`.
    pub way: String,
    /// The one of them online used now, or to go back to from this computer.
    pub online: String,
    /// The one picked of this computer's `voices`.
    pub voice: String,
    pub voices: Vec<String>,
    pub model: VoiceModel,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct VoiceModel {
    /// `off`, `preparing`, `ready` or `failed`.
    pub state: String,
    /// Of the download, while there is one.
    pub percent: Option<u8>,
    /// Why it failed.
    pub problem: Option<String>,
}

/// The daemon says only whether each key is set, and whether its provider refused it; a key never comes back.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct VoiceKeys {
    pub elevenlabs: VoiceKey,
    pub volc: VoiceKey,
    /// For speech recognition; None from a daemon before it.
    pub groq: Option<VoiceKey>,
    /// Speech servers of the user's own (ADR-0029); None from a daemon before them.
    pub recognition: Option<SpeechServer>,
    pub synthesis: Option<SpeechServer>,
    /// None from a daemon before it (ADR-0032).
    pub qwen: Option<Qwen>,
}

impl VoiceKeys {
    /// Volcano Engine is no longer offered: only a user who already set a key for it sees its key row and voices,
    /// and can keep using or clear them.
    pub fn shows_volc(&self) -> bool {
        self.volc.set
    }
}

/// A speech server of the user's own; its key never comes back, like the others.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct SpeechServer {
    pub set: bool,
    pub refused: bool,
    pub url: Option<String>,
    pub model: Option<String>,
    /// For synthesis only.
    pub voice: Option<String>,
}

impl SpeechServer {
    /// What is set, on one line: the model, the voice if it has one, and the address.
    pub fn summary(&self) -> String {
        [&self.model, &self.voice, &self.url].into_iter().flatten().map(String::as_str).collect::<Vec<_>>().join(" · ")
    }
}

/// The user's own Qwen key, without the key, and the voice it speaks in.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Qwen {
    #[serde(flatten)]
    pub key: VoiceKey,
    /// Where the key is from: `china` or `international`.
    pub region: String,
    /// The one picked of its `voices`.
    pub voice: String,
    pub voices: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct VoiceKey {
    pub set: bool,
    pub refused: bool,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Account {
    /// This build of the daemon has a service to sign in to.
    pub available: bool,
    pub signed_in: bool,
    /// An account has an email or a GitHub user, never both.
    pub email: Option<String>,
    pub github_id: Option<u64>,
    /// Looked up on GitHub when signing in; the service keeps only the id.
    pub github_login: Option<String>,
    /// The account's plan (ADR-0023), when the daemon knows.
    pub plan: Option<Plan>,
    /// The voice credit left, in millionths of a US dollar (ADR-0024); None before the account first uses our voice
    /// service, when the service couldn't read it, and from older daemons.
    pub voice_credit_micro_usd: Option<u64>,
    /// The one switch for the Paid plan: the service's answer, which the daemon reads with the plan. While it is false,
    /// the app doesn't offer the Paid plan: no Upgrade, no Free plan row, no Relay switch or refusals, and no making a
    /// Character with VibeBuddy's voices. False when signed out, and from older daemons and services.
    pub upgrade_offered: bool,
}

/// The account card's plan button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanButton {
    Upgrade,
    ManagePlan,
}

impl Account {
    /// Manage plan on Paid, Upgrade on Free while the Paid plan is offered, none otherwise.
    pub fn plan_button(&self) -> Option<PlanButton> {
        let plan = self.plan.as_ref().filter(|_| self.signed_in)?;
        if plan.paid() {
            Some(PlanButton::ManagePlan)
        } else {
            self.upgrade_offered.then_some(PlanButton::Upgrade)
        }
    }

    /// True when the plan row has a button: Manage plan on Paid, Upgrade on Free while the Paid plan is offered.
    pub fn shows_plan_row(&self) -> bool {
        self.plan_button().is_some()
    }

    /// The Relay switch on General: while the Paid plan is offered, and always for a Paid account, so stopping sales
    /// doesn't take it from someone who pays for the Relay.
    pub fn shows_relay_switch(&self) -> bool {
        self.upgrade_offered || (self.signed_in && self.plan.as_ref().is_some_and(Plan::paid))
    }

    /// The voice credit left in dollars, "$0.93", for the account card; None when the daemon doesn't know it. Cut
    /// down to the cent, so it never shows more than is left.
    pub fn voice_credit(&self) -> Option<String> {
        let cents = self.voice_credit_micro_usd? / 10_000;
        Some(format!("${}.{:02}", cents / 100, cents % 100))
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Plan {
    /// `free` or `paid`.
    pub name: String,
    /// When the billing period ends and the plan renews, RFC 3339; only on the Paid plan.
    pub period_end: Option<String>,
}

impl Plan {
    pub fn paid(&self) -> bool {
        self.name == "paid"
    }
}

/// One Activity as the daemon summarises it (daemon/src/activity.rs `ActivitySummary`).
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Activity {
    /// `codex`, `claude-code`, `github-actions`, or the agent a CLI hook names (`opencode`, `copilot`, `pi`,
    /// `antigravity`).
    pub agent: String,
    /// The task card's title, with the prefix that tells agents apart (`CC:`, `CX:`…).
    pub title: String,
    pub project: Option<String>,
    /// `working` or `needs_input`.
    pub state: String,
}

/// The daemon's view of updates; which firmware to offer is its call, as on the Mac.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Updates {
    pub enabled: bool,
    pub last_check: Option<String>,
    pub error: Option<String>,
    pub app: Option<AppOffer>,
    pub unsupported_app: bool,
    pub firmware: Option<FirmwareOffer>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct AppOffer {
    pub version: String,
    pub url: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct FirmwareOffer {
    pub version: String,
    pub notes: std::collections::BTreeMap<String, String>,
    /// The unpacked images, once the daemon has downloaded and checked them.
    pub directory: Option<std::path::PathBuf>,
    pub newer_than_box: bool,
}

impl FirmwareOffer {
    /// Release notes in the UI's language, English otherwise.
    pub fn notes(&self, chinese: bool) -> Option<&str> {
        chinese.then(|| self.notes.get("zh-Hans")).flatten().or_else(|| self.notes.get("en")).map(String::as_str)
    }
}

impl Updates {
    /// An update is offered only for a box that runs something older, and only once the firmware is on disk.
    pub fn firmware_update_available(&self) -> bool {
        self.firmware.as_ref().is_some_and(|offer| offer.newer_than_box && offer.directory.is_some())
    }

    /// The images to flash, once downloaded.
    pub fn firmware_directory(&self) -> Option<&std::path::Path> {
        self.firmware.as_ref()?.directory.as_deref()
    }
}

/// Writing a voice pack or flashing firmware; the daemon runs one at a time and reports progress here.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Operation {
    pub kind: OperationKind,
    pub state: OperationState,
    /// 0 to 1.
    pub progress: f32,
    pub message: String,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OperationKind {
    VoicePack,
    Firmware,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OperationState {
    Running,
    Done,
    Failed,
    /// Firmware written, but the box didn't start it; it needs unplugging and plugging back in.
    Replug,
}

impl Operation {
    pub fn running(&self) -> bool {
        self.state == OperationState::Running
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct DaemonInfo {
    pub build: String,
    /// The git description alone; empty from a daemon older than the field.
    pub revision: String,
}

impl DaemonInfo {
    /// What the settings window shows: the revision, or the whole build line from an older daemon.
    pub fn short_build(&self) -> &str {
        if self.revision.is_empty() { &self.build } else { &self.revision }
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Device {
    pub connected: bool,
    pub port: Option<String>,
    pub bridge: bool,
    pub mode: Option<String>,
    pub firmware_build: Option<String>,
    /// Firmware older than ADR-0010 and older daemons report none.
    pub firmware_version: Option<String>,
    pub voice: Option<String>,
    pub volume: Option<u8>,
    /// Which set of screens the box draws, `robot` or `korekore` (ADR-0021); None from firmware that predates the choice.
    pub screens: Option<String>,
    /// The decoration the box draws over its screens, `off`, `thanksgiving` or `christmas` (ADR-0022); None from firmware that
    /// predates decorations.
    pub decoration: Option<String>,
    /// Linked over the local network or the Relay; `port` is then the box's or the Relay's address.
    pub network: bool,
    pub relay: bool,
    /// Another computer has the box (ADR-0011).
    pub busy: Option<Busy>,
    /// Connected but running other firmware, as the daemon judged it (docs/architecture.md, decision 17).
    pub foreign_firmware: bool,
    /// Our firmware built for other hardware (the breadboard devkit); released firmware isn't offered to it.
    pub unsupported_board: Option<String>,
    /// An environment variable narrowing the search to one port or device; older daemons report none.
    pub pin: Option<Pin>,
    /// Devices that could be the box when there are several and none is the remembered one.
    pub candidates: Vec<Candidate>,
    /// The box's key (ADR-0012); none for firmware that can't pair, or from an older daemon.
    pub box_key: Option<String>,
    /// The firmware takes updates over any link (ADR-0016): no cable, no download mode.
    pub transfer: bool,
    /// The last image sent over the link didn't confirm itself, and the box went back (`FIRMWARE ROLLED BACK`).
    pub rolled_back: bool,
    /// This computer's key, to tell it apart in `paired_computers`.
    pub computer_key: Option<String>,
    pub paired_computers: Vec<PairedComputer>,
    /// The Wi-Fi network the box is on or trying now, and the address it got there.
    pub wifi_network: Option<String>,
    /// Every network the box knows, most recently joined first (ADR-0023); empty from older daemons.
    pub wifi_networks: Vec<String>,
    pub wifi_address: Option<String>,
    /// Why the box couldn't join the network, until it does.
    pub wifi_error: Option<String>,
    /// What the box heard on its last scan, strongest first.
    pub wifi_seen: Vec<SeenNetwork>,
    /// Why the Relay won't carry the link (ADR-0023): `signed_out`, `plan` or `unavailable`.
    pub relay_refused: Option<String>,
    /// The Relay this computer uses, and the one the box last said it uses (docs/relay-protocol.md, "Which Relay");
    /// none from older daemons, and the box's also until the box has said.
    pub relay_server: Option<String>,
    pub box_relay: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct SeenNetwork {
    pub ssid: String,
    pub rssi: i32,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Busy {
    /// By name; empty when the box didn't say.
    pub owner: String,
    /// `usb`: on that computer's cable, can't be taken. `linked`: can be taken over.
    pub reason: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct PairedComputer {
    pub key: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Pin {
    pub variable: String,
    pub value: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Candidate {
    pub port: String,
    /// What the choice is remembered by; without one the device can't be chosen.
    pub usb_serial: Option<String>,
}

impl Device {
    /// The firmware as shown in the interface: version first, then the build ID.
    pub fn firmware_label(&self) -> Option<String> {
        match (&self.firmware_version, &self.firmware_build) {
            (Some(version), Some(build)) => Some(format!("{version} · {build}")),
            (version, build) => version.clone().or_else(|| build.clone()),
        }
    }

    /// What the link section says about the Relay turning this computer away; nothing while the Paid plan isn't
    /// `offered`.
    pub fn relay_refusal(&self, offered: bool) -> Option<String> {
        if !offered {
            return None;
        }
        Some(match self.relay_refused.as_deref()? {
            "signed_out" => tr("Sign in to use the Relay.", &[]),
            "plan" => tr("The Relay needs the Paid plan.", &[]),
            _ => tr("The Relay can't check the account right now. VibeBuddy tries again later.", &[]),
        })
    }

    /// The box uses another Relay than this computer, so the two can't meet through it. Unknown until the box has said.
    pub fn relay_mismatch(&self) -> bool {
        match (&self.relay_server, &self.box_relay) {
            (Some(mine), Some(theirs)) => relay_name(mine) != relay_name(theirs),
            _ => false,
        }
    }

    /// Which Relay this computer uses, and the box's when it differs.
    pub fn relay_line(&self) -> Option<String> {
        let mine = relay_name(self.relay_server.as_deref()?);
        Some(match self.box_relay.as_deref() {
            Some(theirs) if self.relay_mismatch() => tr("This computer: %@ · Box: %@", &[&mine, &relay_name(theirs)]),
            _ => mine,
        })
    }
}

/// A Relay by its address: ours in production or staging, or another, such as one under `wrangler dev`, by its host.
fn relay_name(address: &str) -> String {
    let host = address.trim().split_once("://").map_or(address.trim(), |(_, rest)| rest);
    let host = host.split(['/', ':']).next().unwrap_or(host);
    match host {
        "relay.korekore.ai" => tr("Production", &[]),
        "relay-staging.korekore.ai" => tr("Staging", &[]),
        other => other.to_owned(),
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Today {
    pub done: u32,
    pub asks: u32,
    pub busy_seconds: u64,
}

/// When each agent's last hook event arrived, as the daemon wrote it (RFC 3339).
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Hooks {
    pub codex: Option<String>,
    pub claude: Option<String>,
    pub opencode: Option<String>,
    pub copilot: Option<String>,
    pub pi: Option<String>,
    pub antigravity: Option<String>,
}

/// The daemon owns this; the app only reads it and writes it back whole through `PUT /v1/config`.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Config {
    pub voice: Option<String>,
    pub notify_link: bool,
    /// None follows the build: on in releases CI makes, off when built from source.
    pub check_updates: Option<bool>,
    /// Reach the box through the Relay when nothing closer does (ADR-0012); on unless turned off.
    pub relay: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { voice: None, notify_link: true, check_updates: None, relay: true }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Online,
    Offline,
    DaemonDown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MenuState {
    pub icon: Icon,
    pub device_line: String,
    pub mode_line: String,
    pub today_line: String,
}

impl MenuState {
    /// `None` means the daemon isn't answering.
    pub fn derive(status: Option<&Status>) -> Self {
        let Some(status) = status else {
            return Self {
                icon: Icon::DaemonDown,
                // The tray offers to start it again: systemd may have given up after it failed to start.
                device_line: tr("daemon not responding · click to restart", &[]),
                mode_line: "—".to_owned(),
                today_line: "—".to_owned(),
            };
        };
        let device = &status.device;
        let device_line = if device.connected {
            let build = device
                .firmware_build
                .as_deref()
                .and_then(|build| build.split(' ').next())
                .unwrap_or("?");
            tr("Box online · firmware %@", &[&build])
        } else {
            match &device.busy {
                Some(busy) if busy.owner.is_empty() => tr("Box on another computer", &[]),
                Some(busy) => tr("Box with %@", &[&busy.owner]),
                None => tr("Box not found", &[]),
            }
        };
        let mode = match device.mode.as_deref() {
            Some("duty") => tr("On duty", &[]),
            Some("pomodoro") => tr("Pomodoro", &[]),
            Some("leisure") => tr("Leisure", &[]),
            _ => "—".to_owned(),
        };
        let today = &status.today;
        Self {
            icon: if device.connected { Icon::Online } else { Icon::Offline },
            device_line,
            mode_line: tr("Mode: %@", &[&mode]),
            today_line: tr(
                "Today: done %lld · asks %lld · busy %@",
                &[&today.done, &today.asks, &duration(today.busy_seconds)],
            ),
        }
    }
}

pub fn duration(seconds: u64) -> String {
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    if hours > 0 {
        tr("%lld h %lld min", &[&hours, &minutes])
    } else {
        tr("%lld min", &[&minutes])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIVE: &str = r#"{
        "daemon": {"build": "v0.2.2 2026-10-01 13:23", "app_version": null},
        "device": {"connected": true, "port": "/dev/ttyACM0", "bridge": false, "mode": "duty",
                   "firmware_build": "v0.2.1-38-ga0bffc7 2026-09-30 16:29", "voice": "xiaohe2", "volume": 40},
        "today": {"done": 8, "asks": 3, "busy_seconds": 2217},
        "hooks": {"codex": "2026-10-01T17:06:59+08:00", "claude": null},
        "operation": null,
        "config": {"voice": null, "notify_link": true}
    }"#;

    #[test]
    fn the_box_screens_parse() {
        let device: Device = serde_json::from_str(r#"{"connected": true, "port": null, "bridge": false, "screens": "korekore", "decoration": "christmas"}"#).expect("device");
        assert_eq!(device.screens.as_deref(), Some("korekore"));
        assert_eq!(device.decoration.as_deref(), Some("christmas"));
    }

    #[test]
    fn the_networks_the_box_knows_parse() {
        let device: Device = serde_json::from_str(r#"{"connected": true, "wifi_network": "Home", "wifi_networks": ["Home", "Office"]}"#).expect("device");
        assert_eq!(device.wifi_networks, ["Home", "Office"]);
        let older: Device = serde_json::from_str(r#"{"connected": true, "wifi_network": "Home"}"#).expect("device");
        assert!(older.wifi_networks.is_empty(), "an older daemon lists none");
    }

    #[test]
    fn a_live_snapshot_parses() {
        let status: Status = serde_json::from_str(LIVE).expect("status");
        assert!(status.device.connected);
        assert_eq!(status.device.volume, Some(40));
        assert_eq!(status.device.screens, None, "firmware that predates the choice says nothing");
        assert_eq!(status.today.busy_seconds, 2217);
        assert!(status.config.notify_link);
    }

    #[test]
    fn the_settings_window_shows_the_revision_alone() {
        let status: Status = serde_json::from_str(LIVE).expect("status");
        assert_eq!(status.daemon.short_build(), "v0.2.2 2026-10-01 13:23", "an older daemon has no revision");
        let newer: DaemonInfo = serde_json::from_str(
            r#"{"build": "0.4.0 v0.4.0-19-gcb7f43c 2026-10-09 17:28", "revision": "v0.4.0-19-gcb7f43c"}"#,
        )
        .expect("daemon");
        assert_eq!(newer.short_build(), "v0.4.0-19-gcb7f43c");
    }

    #[test]
    fn the_firmware_label_leads_with_the_version() {
        let mut status: Status = serde_json::from_str(LIVE).expect("status");
        assert_eq!(status.device.firmware_label().as_deref(), Some("v0.2.1-38-ga0bffc7 2026-09-30 16:29"));
        status.device.firmware_version = Some("0.2.2".to_owned());
        assert_eq!(status.device.firmware_label().as_deref(), Some("0.2.2 · v0.2.1-38-ga0bffc7 2026-09-30 16:29"));
    }

    #[test]
    fn the_menu_says_what_the_mac_app_says() {
        let status: Status = serde_json::from_str(LIVE).expect("status");
        let menu = MenuState::derive(Some(&status));
        assert_eq!(menu.icon, Icon::Online);
        // Tests run without a Chinese locale, so the English key is the text.
        assert_eq!(menu.device_line, "Box online · firmware v0.2.1-38-ga0bffc7");
        assert_eq!(menu.mode_line, "Mode: On duty");
        assert_eq!(menu.today_line, "Today: done 8 · asks 3 · busy 36 min");
    }

    #[test]
    fn no_daemon_and_no_box_read_differently() {
        assert_eq!(MenuState::derive(None).icon, Icon::DaemonDown);
        let offline = Status::default();
        assert_eq!(MenuState::derive(Some(&offline)).icon, Icon::Offline);
        assert_eq!(MenuState::derive(Some(&offline)).device_line, "Box not found");
        let mut away = Status::default();
        away.device.busy = Some(Busy { owner: "omarchy".to_owned(), reason: "linked".to_owned() });
        assert_eq!(MenuState::derive(Some(&away)).device_line, "Box with omarchy");
    }

    #[test]
    fn a_flash_waiting_for_a_replug_parses() {
        // An unknown state would fail the whole status and cut the app off from the daemon.
        let operation: Operation = serde_json::from_str(
            r#"{"kind": "firmware", "state": "replug", "progress": 1.0, "message": "firmware flashed but not started, replug the box"}"#,
        )
        .expect("operation");
        assert!(!operation.running());
    }

    #[test]
    fn firmware_is_offered_once_downloaded_and_newer_than_the_box() {
        let updates: Updates = serde_json::from_str(
            r#"{"enabled": true, "firmware": {"version": "0.4.0", "notes": {"en": "- Fix", "zh-Hans": "- 修复"},
                "directory": "/state/updates/firmware/0.4.0", "newer_than_box": true}}"#,
        )
        .expect("updates");
        assert!(updates.firmware_update_available());
        assert_eq!(updates.firmware_directory(), Some(std::path::Path::new("/state/updates/firmware/0.4.0")));
        let offer = updates.firmware.clone().unwrap();
        assert_eq!(offer.notes(true), Some("- 修复"));
        assert_eq!(offer.notes(false), Some("- Fix"));
        let mut not_downloaded = updates.clone();
        not_downloaded.firmware.as_mut().unwrap().directory = None;
        assert!(!not_downloaded.firmware_update_available());
        let mut same = updates;
        same.firmware.as_mut().unwrap().newer_than_box = false;
        assert!(!same.firmware_update_available());
        assert!(!Updates::default().firmware_update_available());
    }

    #[test]
    fn the_relays_refusal_is_explained() {
        let device: Device = serde_json::from_str(r#"{"connected":false,"relay_refused":"plan"}"#).expect("device");
        assert_eq!(device.relay_refusal(true).as_deref(), Some("The Relay needs the Paid plan."));
        assert_eq!(device.relay_refusal(false), None, "nothing about the Paid plan while it isn't offered");
        assert_eq!(Device::default().relay_refusal(true), None);
    }

    #[test]
    fn the_two_relays_are_named_and_a_mismatch_is_seen() {
        let device: Device =
            serde_json::from_str(r#"{"connected":true,"relay_server":"wss://relay-staging.korekore.ai","box_relay":"wss://relay.korekore.ai"}"#).expect("device");
        assert!(device.relay_mismatch());
        assert_eq!(device.relay_line().as_deref(), Some("This computer: Staging · Box: Production"));
        let same = Device { box_relay: Some("wss://relay-staging.korekore.ai/".to_owned()), ..device.clone() };
        assert!(!same.relay_mismatch());
        assert_eq!(same.relay_line().as_deref(), Some("Staging"));
        let unknown = Device { box_relay: None, ..device.clone() };
        assert!(!unknown.relay_mismatch(), "the box hasn't said");
        assert_eq!(Device { relay_server: Some("ws://127.0.0.1:8787".to_owned()), ..unknown }.relay_line().as_deref(), Some("127.0.0.1"));
        assert_eq!(Device::default().relay_line(), None, "an older daemon");
    }

    #[test]
    fn the_account_reads_as_not_available_from_an_older_daemon() {
        let status: Status = serde_json::from_str(LIVE).expect("status");
        assert_eq!(status.account, Account::default());
        assert!(!status.account.available);
        let account: Account = serde_json::from_str(
            r#"{"available": true, "signed_in": true, "email": null, "github_id": 60097, "github_login": "octocat"}"#,
        )
        .expect("account");
        assert!(account.available && account.signed_in);
        assert_eq!((account.github_id, account.github_login.as_deref(), account.email.clone()), (Some(60097), Some("octocat"), None));
        assert_eq!((account.voice_credit(), account.plan), (None, None));
    }

    #[test]
    fn upgrade_shows_on_free_only_with_the_switch_and_manage_plan_on_paid() {
        let free: Account = serde_json::from_str(r#"{"signed_in":true,"plan":{"name":"free"}}"#).expect("account");
        assert_eq!((free.upgrade_offered, free.plan_button()), (false, None), "the switch off, or an older daemon");
        let offered: Account = serde_json::from_str(r#"{"signed_in":true,"plan":{"name":"free"},"upgrade_offered":true}"#).expect("account");
        assert_eq!(offered.plan_button(), Some(PlanButton::Upgrade));
        let paid = Account { plan: Some(Plan { name: "paid".to_owned(), period_end: None }), upgrade_offered: false, ..offered.clone() };
        assert_eq!(paid.plan_button(), Some(PlanButton::ManagePlan), "Manage plan doesn't wait for the switch");
        assert_eq!(Account { signed_in: false, ..paid.clone() }.plan_button(), None, "signed out");
        assert_eq!(Account { plan: None, ..offered.clone() }.plan_button(), None, "before the plan is read");
        // The plan row shows with its button: on Free only while the Paid plan is offered, always on Paid.
        assert!(!free.shows_plan_row() && offered.shows_plan_row() && paid.shows_plan_row());
        // The Relay switch: while the Paid plan is offered, and always for a Paid account.
        assert!(offered.shows_relay_switch() && !free.shows_relay_switch());
        assert!(paid.shows_relay_switch(), "stopping sales doesn't take the Relay switch from a Paid account");
        assert!(!Account { signed_in: false, ..paid.clone() }.shows_relay_switch(), "signed out");
    }

    #[test]
    fn the_plan_and_the_voice_credit_decode_and_the_credit_shows_in_dollars() {
        let free: Account = serde_json::from_str(r#"{"signed_in":true,"plan":{"name":"free"}}"#).expect("account");
        assert!(!free.plan.as_ref().expect("plan").paid());
        assert_eq!(free.voice_credit(), None, "nothing before the first use");
        let paid: Plan = serde_json::from_str(r#"{"name":"paid","period_end":"2026-11-24T12:00:00.000Z"}"#).expect("plan");
        assert!(paid.paid() && paid.period_end.is_some());
        let credited: Account = serde_json::from_str(r#"{"signed_in":true,"plan":{"name":"free"},"voice_credit_micro_usd":933100}"#).expect("account");
        assert_eq!(credited.voice_credit_micro_usd, Some(933_100));
        assert_eq!(credited.voice_credit().as_deref(), Some("$0.93"));
        let credit = |micro| Account { voice_credit_micro_usd: Some(micro), ..Account::default() }.voice_credit().unwrap();
        // Cut down to the cent: a credit just under a dollar never shows as a whole one.
        assert_eq!((credit(999_933), credit(1_000_000), credit(12_345_678), credit(0)), ("$0.99".into(), "$1.00".into(), "$12.34".into(), "$0.00".into()));
    }

    #[test]
    fn own_keys_read_as_absent_from_an_older_daemon() {
        let status: Status = serde_json::from_str(LIVE).expect("status");
        assert_eq!(status.voice_keys, None);
        assert_eq!(status.recognition, None, "an older daemon can only do it online");
        let recognition: Recognition = serde_json::from_str(r#"{"choice":"computer","model":{"state":"preparing","percent":42}}"#).expect("recognition");
        assert_eq!(recognition.choice, "computer");
        assert_eq!(recognition.model, VoiceModel { state: "preparing".to_owned(), percent: Some(42), problem: None });
        assert_eq!(status.reply_voice, None, "an older daemon has only the Character's voice");
        let reply: ReplyVoice = serde_json::from_str(r#"{"way":"computer","voice":"linxi","voices":["suqing","linxi"],"model":{"state":"preparing","percent":42}}"#).expect("reply voice");
        assert!(reply.way == "computer" && reply.voice == "linxi" && reply.voices.len() == 2);
        assert_eq!(reply.model, VoiceModel { state: "preparing".to_owned(), percent: Some(42), problem: None });
        let keys: VoiceKeys = serde_json::from_str(r#"{"elevenlabs": {"set": true, "refused": true}, "volc": {"set": false, "refused": false}}"#).expect("keys");
        assert_eq!(keys, VoiceKeys { elevenlabs: VoiceKey { set: true, refused: true }, volc: VoiceKey::default(), groq: None, recognition: None, synthesis: None, qwen: None });
        let keys: VoiceKeys = serde_json::from_str(r#"{"qwen": {"set": true, "refused": true, "region": "international", "voice": "a", "voices": ["a", "b"]}}"#).expect("keys");
        let qwen = Qwen { key: VoiceKey { set: true, refused: true }, region: "international".to_owned(), voice: "a".to_owned(), voices: vec!["a".to_owned(), "b".to_owned()] };
        assert_eq!(keys.qwen, Some(qwen));
    }

    #[test]
    fn a_speech_server_reads_with_what_it_is_set_to() {
        let keys: VoiceKeys = serde_json::from_str(
            r#"{"recognition": {"set": false, "refused": false}, "synthesis": {"set": true, "refused": true, "url": "http://127.0.0.1:8880/v1", "model": "kokoro", "voice": "af_sky"}}"#,
        )
        .expect("keys");
        assert_eq!(keys.recognition, Some(SpeechServer::default()));
        let synthesis = keys.synthesis.expect("a server");
        assert!(synthesis.set && synthesis.refused);
        assert_eq!(synthesis.summary(), "kokoro · af_sky · http://127.0.0.1:8880/v1");
    }

    #[test]
    fn the_character_being_made_reads_and_is_absent_from_an_older_daemon() {
        let status: Status = serde_json::from_str(LIVE).expect("status");
        assert_eq!(status.making, None);
        let status: Status = serde_json::from_str(r#"{"making":{"id":"owl-1a2b3c4d","name":"Owl","state":"making","done":3,"total":12,"reason":null,"error":null}}"#).expect("status");
        let making = status.making.expect("making");
        assert!(making.running() && making.id == "owl-1a2b3c4d" && making.progress() == 0.25, "{making:?}");
    }

    #[test]
    fn durations_switch_to_hours() {
        assert_eq!(duration(59), "0 min");
        assert_eq!(duration(3600 + 120), "1 h 2 min");
    }
}
