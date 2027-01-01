//! Talks to `vibebuddyd` over local HTTP only, as the Mac app does: the status arrives as an SSE stream, and
//! every change goes through the daemon's API, never its files.

use std::time::Duration;

use futures::{SinkExt, Stream, StreamExt};
use serde::Deserialize;

use crate::i18n::tr;
use crate::status::{Config, Status};

const BASE: &str = "http://127.0.0.1:7331";
const RETRY: Duration = Duration::from_secs(2);

#[derive(Clone, Debug)]
pub enum Update {
    Status(Box<Status>),
    /// The daemon isn't answering; the stream keeps retrying on its own.
    Down,
}

/// Snapshots for as long as the app runs, reconnecting whenever the daemon goes away.
pub fn status_updates() -> impl Stream<Item = Update> {
    iced::stream::channel(16, async |mut output| {
        let client = reqwest::Client::new();
        loop {
            if let Ok(response) = client.get(format!("{BASE}/v1/status/stream")).send().await
                && response.status().is_success()
            {
                let mut body = response.bytes_stream();
                let mut buffer = Vec::new();
                while let Some(Ok(chunk)) = body.next().await {
                    buffer.extend_from_slice(&chunk);
                    for status in drain_events(&mut buffer) {
                        let _ = output.send(Update::Status(Box::new(status))).await;
                    }
                }
            }
            let _ = output.send(Update::Down).await;
            tokio::time::sleep(RETRY).await;
        }
    })
}

/// Takes every complete `data:` line out of `buffer`, leaving a partial line for the next chunk.
fn drain_events(buffer: &mut Vec<u8>) -> Vec<Status> {
    let mut statuses = Vec::new();
    while let Some(end) = buffer.iter().position(|byte| *byte == b'\n') {
        let line: Vec<u8> = buffer.drain(..=end).collect();
        let line = String::from_utf8_lossy(&line);
        if let Some(data) = line.trim_end().strip_prefix("data:")
            && let Ok(status) = serde_json::from_str(data.trim_start())
        {
            statuses.push(status);
        }
    }
    statuses
}

pub async fn put_config(config: Config) -> Result<Config, String> {
    let response = reqwest::Client::new()
        .put(format!("{BASE}/v1/config"))
        .json(&config)
        .send()
        .await
        .map_err(|error| error.to_string())?;
    response.json().await.map_err(|error| error.to_string())
}

/// The box reports its new volume back, and that is when the status stream shows it.
pub async fn set_volume(level: u8, preview: bool) -> Result<(), String> {
    post("/v1/device/volume", Some(serde_json::json!({ "level": level, "preview": preview }))).await
}

/// `style` is `robot` or `korekore`; the box reports a SCREENS line once it has stored it, and the status follows.
pub async fn set_screens(style: &'static str) -> Result<(), String> {
    post("/v1/device/screens", Some(serde_json::json!({ "style": style }))).await
}

/// `name` is `off`, `thanksgiving` or `christmas`; the box reports a DECORATION line once it has stored it, and the status follows.
pub async fn set_decoration(name: &'static str) -> Result<(), String> {
    post("/v1/device/decoration", Some(serde_json::json!({ "name": name }))).await
}

/// The daemon accepts the pack and writes it in the background; progress arrives in the status stream.
/// `lender` (the Character lending a custom one its voice, persona and lines) and `address` (the form of address
/// its lines carry) aren't in the pack; the daemon keeps them for the buddy's spoken replies.
pub async fn write_voice_pack(pack: Vec<u8>, lender: Option<&str>, address: Option<&str>) -> Result<(), String> {
    // Both are ids from fixed lists (`ada`, `laoban`): nothing to escape.
    let query: Vec<String> = [("lender", lender), ("address", address)]
        .into_iter()
        .filter_map(|(name, value)| Some(format!("{name}={}", value?)))
        .collect();
    let query = if query.is_empty() { String::new() } else { format!("?{}", query.join("&")) };
    let request = reqwest::Client::new()
        .post(format!("{BASE}/v1/device/voice-pack{query}"))
        .header("content-type", "application/octet-stream")
        .body(pack);
    accepted(request).await
}

/// Like the voice pack, flashing runs in the background; the daemon reads the three images from these paths.
/// Flashes the three images in `directory`: the firmware the daemon downloaded from the update manifest.
pub async fn flash_firmware(directory: std::path::PathBuf) -> Result<(), String> {
    let body = serde_json::json!({
        "bootloader": directory.join("bootloader.bin"),
        "partition_table": directory.join("partition-table.bin"),
        "app": directory.join("vibebuddy-fw.bin"),
    });
    post("/v1/device/firmware", Some(body)).await
}

pub async fn check_for_updates() -> Result<(), String> {
    post("/v1/updates/check", None).await
}

/// The daemon remembers the choice and connects to that device on its next look around.
pub async fn choose_box(usb_serial: String) -> Result<(), String> {
    post("/v1/device/choice", Some(serde_json::json!({ "usb_serial": usb_serial }))).await
}

/// Forgets another computer on the box; the daemon refuses this computer, which pairs again whenever it's plugged in.
pub async fn unpair(key: String) -> Result<(), String> {
    post("/v1/device/unpair", Some(serde_json::json!({ "key": key }))).await
}

/// Pairs with a VibePlay by the six digits it shows (docs/vibeplay.md); the error is for the user.
pub async fn pair_vibeplay(key: String, code: String) -> Result<(), String> {
    let response = reqwest::Client::new()
        .post(format!("{BASE}/v1/vibeplays/pair"))
        .json(&serde_json::json!({ "key": key, "code": code }))
        .send()
        .await
        .map_err(|error| error.to_string())?;
    if response.status().is_success() {
        return Ok(());
    }
    #[derive(Deserialize)]
    struct Refusal {
        error: String,
    }
    let reason = response.json::<Refusal>().await.map(|refusal| refusal.error).unwrap_or_default();
    Err(vibeplay_pair_error(&reason))
}

pub fn vibeplay_pair_error(reason: &str) -> String {
    match reason {
        "code" => tr("That isn't the code on the VibePlay. Check it and try again.", &[]),
        "full" => tr("This VibePlay has four computers already. Forget them on the VibePlay first.", &[]),
        "closed" => tr("The VibePlay isn't showing a code. Choose PAIR in its menu.", &[]),
        _ => tr("Couldn't reach the VibePlay. Check that it's on and on the same Wi-Fi.", &[]),
    }
}

pub async fn forget_vibeplay(key: String) -> Result<(), String> {
    post("/v1/vibeplays/forget", Some(serde_json::json!({ "key": key }))).await
}

/// Takes the box from the computer that has it; the daemon's next try over the network or the Relay asks outright.
pub async fn take_over() -> Result<(), String> {
    post("/v1/device/takeover", None).await
}

/// The password goes to the box over the cable and is kept nowhere else.
pub async fn set_wifi(ssid: String, password: String) -> Result<(), String> {
    post("/v1/device/wifi", Some(serde_json::json!({ "ssid": ssid, "password": password }))).await
}

/// The box scans; what it hears arrives in the status as `wifi_seen`.
pub async fn scan_wifi() -> Result<(), String> {
    post("/v1/device/wifi/scan", None).await
}

/// Forgets one of the networks the box knows.
pub async fn forget_wifi(ssid: String) -> Result<(), String> {
    post("/v1/device/wifi/forget", Some(serde_json::json!({ "ssid": ssid }))).await
}

pub async fn identify() -> Result<(), String> {
    post("/v1/device/identify", None).await
}

/// The box's current screen as PNG. It holds the serial port for a few seconds over the UART bridge, so it is only
/// ever taken on request.
pub async fn screenshot() -> Result<Vec<u8>, String> {
    let response = reqwest::Client::new()
        .post(format!("{BASE}/v1/device/screenshot"))
        .send()
        .await
        .map_err(|error| error.to_string())?;
    let status = response.status();
    let body = response.bytes().await.map_err(|error| error.to_string())?;
    if status.is_success() {
        Ok(body.to_vec())
    } else {
        Err(String::from_utf8_lossy(&body).trim().to_owned())
    }
}

pub async fn restart_daemon() -> Result<(), String> {
    post("/v1/daemon/restart", None).await
}

/// `GET /v1/resident`.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ResidentInfo {
    /// Voice commands (in beta) are on: the user's switch, or `VIBEBUDDY_RESIDENT_SESSION=1`.
    pub enabled: bool,
    /// `VIBEBUDDY_RESIDENT_SESSION=1` keeps them on, so the switch can't turn them off. None from an older daemon,
    /// which had only that variable.
    #[serde(default)]
    pub forced: Option<bool>,
    /// Goes up when a voice command's turn ends or the thread changes, so the Conversation tab reads the history
    /// again only then. Kept in memory: it starts again at 0 when the daemon restarts. None from an older daemon.
    #[serde(default)]
    pub revision: Option<u64>,
    /// What voice commands are missing while the session is on but not ready; None when ready, and from a daemon
    /// too old to say.
    #[serde(default)]
    pub problem: Option<Problem>,
    /// Which Agent the user wants answering; None from a daemon older than the choice.
    #[serde(default)]
    pub brain_setting: Option<BrainChoice>,
    /// Whether the daemon holds an Anthropic API key; the key itself never comes back.
    #[serde(default)]
    pub anthropic_key_set: Option<bool>,
    /// Why the box can't take voice commands right now besides `problem`: `bridge_firmware`, `bridge_slow`,
    /// `own_key` or `signed_out`. None when nothing else holds voice back, and from an older daemon.
    #[serde(default)]
    pub voice_off: Option<String>,
}

impl ResidentInfo {
    /// Why holding K0 does nothing right now, said for the user, as on the Mac; None when nothing but `problem` holds
    /// voice back, or for a reason this app doesn't know.
    pub fn voice_off_note(&self) -> Option<String> {
        Some(match self.voice_off.as_deref()? {
            "bridge_firmware" => tr("The box is on its UART bridge, and its firmware can't carry voice there. Update the firmware, or plug the cable into the box's native USB port.", &[]),
            "bridge_slow" => tr("The box is on its UART bridge, which didn't hold the speed voice needs. Plug the cable into the box's native USB port, or plug it in again to try once more.", &[]),
            "own_key" => tr("The speech recognition you picked isn't set up. Set it up, or pick another, under Speech recognition on the General page.", &[]),
            "signed_out" => tr("Voice needs this computer signed in to VibeBuddy. Sign in on the General page.", &[]),
            _ => return None,
        })
    }
}

/// Why the resident session can't take voice commands now: voice needs the user's Codex, or the user's Claude Code
/// with their own Anthropic API key.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Problem {
    CodexMissing,
    CodexLoggedOut,
    CodexAuthLinkUnavailable,
    ClaudeMissing,
    AnthropicKeyMissing,
    /// A reason this app doesn't know yet.
    #[serde(other)]
    Other,
}

/// Which Agent answers voice commands: Codex when it is ready, else Claude Code when an Anthropic API key is set
/// (`Auto`); or always the one picked.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BrainChoice {
    Auto,
    Codex,
    Claude,
    /// A setting this app doesn't know yet.
    #[serde(other)]
    Other,
}

impl BrainChoice {
    fn as_str(self) -> &'static str {
        match self {
            Self::Auto | Self::Other => "auto",
            Self::Codex => "codex",
            Self::Claude => "claude",
        }
    }
}

/// The Voice commands switch. Its own endpoint, not part of the config.
pub async fn set_resident_on(on: bool) -> Result<ResidentInfo, String> {
    let request = reqwest::Client::new().put(format!("{BASE}/v1/resident/on")).json(&serde_json::json!({"on": on}));
    resident_setting(request).await
}

/// Which Agent answers voice commands. Its own endpoint, not part of the config.
pub async fn set_resident_brain(choice: BrainChoice) -> Result<ResidentInfo, String> {
    let request = reqwest::Client::new().put(format!("{BASE}/v1/resident/brain")).json(&serde_json::json!({"brain": choice.as_str()}));
    resident_setting(request).await
}

/// Stores the user's Anthropic API key in the daemon (None removes it). The daemon never sends it back.
pub async fn set_anthropic_key(key: Option<String>) -> Result<ResidentInfo, String> {
    let client = reqwest::Client::new();
    let url = format!("{BASE}/v1/resident/anthropic-key");
    let request = match key {
        Some(key) => client.put(url).json(&serde_json::json!({"api_key": key})),
        None => client.delete(url),
    };
    resident_setting(request).await
}

/// Groq's speech recognition, which works like OpenAI's, as a server of the user's own.
pub const GROQ_URL: &str = "https://api.groq.com/openai/v1";
pub const GROQ_MODEL: &str = "whisper-large-v3-turbo";

/// A provider of spoken replies the user can give their own key for (ADR-0023, ADR-0032).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyProvider {
    ElevenLabs,
    Volc,
    Qwen,
}

impl KeyProvider {
    /// Its name in the daemon's API.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ElevenLabs => "elevenlabs",
            Self::Volc => "volc",
            Self::Qwen => "qwen",
        }
    }
}

/// What a speech server of the user's own is for (ADR-0029).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpeechServer {
    Recognition,
    Synthesis,
}

impl SpeechServer {
    /// Its name in the daemon's API.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Recognition => "recognition",
            Self::Synthesis => "synthesis",
        }
    }
}

/// A speech server as it is typed. No `Debug` of its key: messages are `Debug`.
#[derive(Clone, Default)]
pub struct SpeechServerDraft {
    pub url: String,
    pub model: String,
    /// For synthesis only.
    pub voice: String,
    /// Empty for a server that takes none.
    pub key: String,
}

impl std::fmt::Debug for SpeechServerDraft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpeechServerDraft").finish_non_exhaustive()
    }
}

impl SpeechServerDraft {
    /// Everything the server needs is typed; the daemon checks the address.
    pub fn complete(&self, server: SpeechServer) -> bool {
        let typed = |text: &str| !text.trim().is_empty();
        typed(&self.url) && typed(&self.model) && (server == SpeechServer::Recognition || typed(&self.voice)) && (!self.is_groq() || typed(&self.key))
    }

    /// Groq always needs a key, and a new user has to know where to get one.
    pub fn is_groq(&self) -> bool {
        self.url.trim().starts_with(GROQ_URL)
    }
}

/// Sets a speech server of the user's own (None clears it).
pub async fn set_speech_server(server: SpeechServer, draft: Option<SpeechServerDraft>) -> Result<(), String> {
    let value = draft.map(|draft| {
        let voice = (server == SpeechServer::Synthesis).then_some(draft.voice);
        serde_json::json!({"url": draft.url, "model": draft.model, "voice": voice, "key": draft.key})
    });
    put_voice_keys(serde_json::json!({server.as_str(): value})).await
}

/// Sets the user's own key for a provider (None clears it). The daemon never sends it back; the
/// status says it is set.
pub async fn set_voice_key(provider: KeyProvider, key: Option<String>) -> Result<(), String> {
    let value = if provider == KeyProvider::Qwen { serde_json::json!({"key": key}) } else { serde_json::json!(key) };
    put_voice_keys(serde_json::json!({provider.as_str(): value})).await
}

/// Changes where the user's own Qwen key is from (`region`), or which of Qwen's voices speaks (`voice`).
pub async fn set_qwen(field: &'static str, value: String) -> Result<(), String> {
    put_voice_keys(serde_json::json!({"qwen": {field: value}})).await
}

async fn put_voice_keys(change: serde_json::Value) -> Result<(), String> {
    let request = reqwest::Client::new().put(format!("{BASE}/v1/voice-keys")).json(&change);
    let response = request.timeout(Duration::from_secs(10)).send().await.map_err(|error| error.to_string())?;
    let status = response.status();
    if status.is_success() {
        return Ok(());
    }
    let body: serde_json::Value = response.json().await.unwrap_or_default();
    Err(body["message"].as_str().map(str::to_owned).unwrap_or_else(|| format!("the daemon answered {status}")))
}

/// Picks what hears voice commands: `service`, `server`, or `computer`, whose download this starts.
pub async fn set_recognition(choice: String) -> Result<(), String> {
    let request = reqwest::Client::new().put(format!("{BASE}/v1/recognition")).json(&serde_json::json!({"choice": choice}));
    let response = request.timeout(Duration::from_secs(10)).send().await.map_err(|error| error.to_string())?;
    let status = response.status();
    if status.is_success() {
        return Ok(());
    }
    let body: serde_json::Value = response.json().await.unwrap_or_default();
    Err(body["message"].as_str().map(str::to_owned).unwrap_or_else(|| format!("the daemon answered {status}")))
}

/// Picks what speaks the replies: `character`, `server`, or `computer`, whose download this starts.
pub async fn set_reply_way(way: String) -> Result<(), String> {
    put_reply_voice(serde_json::json!({"way": way})).await
}

/// Picks which of this computer's voices speaks the replies.
pub async fn set_reply_voice(voice: String) -> Result<(), String> {
    put_reply_voice(serde_json::json!({"voice": voice})).await
}

async fn put_reply_voice(change: serde_json::Value) -> Result<(), String> {
    let request = reqwest::Client::new().put(format!("{BASE}/v1/reply-voice")).json(&change);
    let response = request.timeout(Duration::from_secs(10)).send().await.map_err(|error| error.to_string())?;
    let status = response.status();
    if status.is_success() {
        return Ok(());
    }
    let body: serde_json::Value = response.json().await.unwrap_or_default();
    Err(body["message"].as_str().map(str::to_owned).unwrap_or_else(|| format!("the daemon answered {status}")))
}

/// The voices a made Character can speak with.
pub async fn character_voices() -> Result<Vec<crate::making::Voice>, String> {
    get_json("/v1/voices").await
}

/// Tries a voice in the user's own account with their own key, saying `text`; the daemon keeps it when the provider
/// speaks it. Answers the voice and what it said, as a 16 kHz WAV.
pub async fn add_own_voice(provider: String, voice: String, name: String, text: String) -> Result<(crate::making::Voice, Vec<u8>), String> {
    #[derive(Deserialize)]
    struct Answer {
        voice: crate::making::Voice,
        audio: String,
    }
    let body = serde_json::json!({"provider": provider, "voice": voice, "name": name, "text": text});
    // Volcano Engine may be tried on four resources, each a whole line.
    let response = reqwest::Client::new().post(format!("{BASE}/v1/voices")).json(&body).timeout(Duration::from_secs(120)).send().await.map_err(|error| error.to_string())?;
    let status = response.status();
    if !status.is_success() {
        let body: serde_json::Value = response.json().await.unwrap_or_default();
        return Err(body["message"].as_str().map(str::to_owned).unwrap_or_else(|| format!("the daemon answered {status}")));
    }
    let answer: Answer = response.json().await.map_err(|error| error.to_string())?;
    let audio = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, answer.audio).map_err(|error| error.to_string())?;
    Ok((answer.voice, audio))
}

/// The voices in the account of the user's own ElevenLabs key, its own first.
pub async fn elevenlabs_voices() -> Result<Vec<crate::making::ProviderVoice>, String> {
    get_json("/v1/voices/elevenlabs").await
}

/// Forgets one of the user's own voices; the daemon refuses while a Character made here speaks with it.
pub async fn delete_own_voice(id: String) -> Result<(), String> {
    let response = reqwest::Client::new().delete(format!("{BASE}/v1/voices/{id}")).timeout(Duration::from_secs(10)).send().await.map_err(|error| error.to_string())?;
    let status = response.status();
    if status.is_success() {
        return Ok(());
    }
    let body: serde_json::Value = response.json().await.unwrap_or_default();
    Err(body["message"].as_str().map(str::to_owned).unwrap_or_else(|| format!("the daemon answered {status}")))
}

/// The Characters made on this computer.
pub async fn made_characters() -> Result<Vec<crate::making::MadeCharacter>, String> {
    get_json("/v1/characters").await
}

/// A preset's lines, which a made Character starts from.
pub async fn preset_lines(id: &str) -> Result<Vec<crate::making::Line>, String> {
    get_json(&format!("/v1/characters/presets/{id}/lines")).await
}

/// Starts making a Character's line audio, or resumes one stopped (`request.id`); `making` in the status follows it.
pub async fn make_character(request: crate::making::Request) -> Result<crate::making::Making, String> {
    let response = reqwest::Client::new().post(format!("{BASE}/v1/characters")).json(&request).send().await.map_err(|error| error.to_string())?;
    let status = response.status();
    if status.is_success() {
        return response.json().await.map_err(|error| error.to_string());
    }
    let body: serde_json::Value = response.json().await.unwrap_or_default();
    Err(body["message"].as_str().map(str::to_owned).unwrap_or_else(|| format!("the daemon answered {status}")))
}

/// Deletes a Character made here; the daemon refuses while it is being made.
pub async fn delete_character(id: String) -> Result<(), String> {
    accepted(reqwest::Client::new().delete(format!("{BASE}/v1/characters/{id}"))).await
}

async fn get_json<T: serde::de::DeserializeOwned>(path: &str) -> Result<T, String> {
    let response = reqwest::Client::new().get(format!("{BASE}{path}")).timeout(Duration::from_secs(10)).send().await.map_err(|error| error.to_string())?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("the daemon answered {status}"));
    }
    response.json().await.map_err(|error| error.to_string())
}

async fn resident_setting(request: reqwest::RequestBuilder) -> Result<ResidentInfo, String> {
    let response = request.timeout(Duration::from_secs(10)).send().await.map_err(|error| error.to_string())?;
    let status = response.status();
    let body: serde_json::Value = response.json().await.map_err(|error| error.to_string())?;
    if !status.is_success() {
        return Err(body["message"].as_str().map(str::to_owned).unwrap_or_else(|| format!("the daemon answered {status}")));
    }
    serde_json::from_value(body).map_err(|error| error.to_string())
}

/// Asked every 2 seconds while the Conversation tab shows, so it answers quickly or not at all.
pub async fn resident_info() -> Result<ResidentInfo, HistoryError> {
    let response = reqwest::Client::new()
        .get(format!("{BASE}/v1/resident"))
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .map_err(|error| if error.is_connect() { HistoryError::DaemonDown } else { HistoryError::Unavailable(error.to_string()) })?;
    let body = response.bytes().await.map_err(|error| HistoryError::Unavailable(error.to_string()))?;
    serde_json::from_slice(&body).map_err(|error| HistoryError::Unavailable(error.to_string()))
}

/// One voice command and the buddy's spoken replies to it.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Exchange {
    pub said: String,
    pub replies: Vec<String>,
    /// When it was said; None from a daemon or thread that doesn't say.
    #[serde(default)]
    pub at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Clone, Debug)]
pub enum HistoryError {
    DaemonDown,
    /// The resident session couldn't be read (Codex missing or not logged in, say), with the daemon's reason.
    Unavailable(String),
}

/// The last `limit` voice commands and their spoken replies, oldest first. Slow the first time: the daemon may have
/// to start Codex's app-server to read the thread.
pub async fn resident_history(limit: usize) -> Result<Vec<Exchange>, HistoryError> {
    #[derive(Deserialize)]
    struct History {
        exchanges: Vec<Exchange>,
    }
    let response = reqwest::Client::new()
        .get(format!("{BASE}/v1/resident/history?limit={limit}"))
        .timeout(Duration::from_secs(60))
        .send()
        .await
        .map_err(|error| if error.is_connect() { HistoryError::DaemonDown } else { HistoryError::Unavailable(error.to_string()) })?;
    if !response.status().is_success() {
        let status = response.status();
        return Err(HistoryError::Unavailable(
            response
                .json::<serde_json::Value>()
                .await
                .ok()
                .and_then(|body| body["message"].as_str().map(str::to_owned))
                .unwrap_or_else(|| format!("the daemon answered {status}")),
        ));
    }
    let history: History = response.json().await.map_err(|error| HistoryError::Unavailable(error.to_string()))?;
    Ok(history.exchanges)
}

/// Starts signing in to the VibeBuddy account: the daemon answers with the page to open in the browser, which comes
/// back to the daemon, and the status stream then shows the account signed in.
pub async fn sign_in() -> Result<String, String> {
    #[derive(Deserialize)]
    struct SignIn {
        url: String,
    }
    let response = reqwest::Client::new()
        .post(format!("{BASE}/v1/account/sign-in"))
        .send()
        .await
        .map_err(|error| error.to_string())?;
    let status = response.status();
    let body: serde_json::Value = response.json().await.map_err(|error| error.to_string())?;
    if !status.is_success() {
        return Err(body["message"].as_str().map(str::to_owned).unwrap_or_else(|| format!("the daemon answered {status}")));
    }
    serde_json::from_value::<SignIn>(body).map(|sign_in| sign_in.url).map_err(|error| error.to_string())
}

/// The daemon's answer to `POST /v1/account/upgrade` or `/v1/account/manage-plan` (docs/api.md).
#[derive(Clone, Debug, PartialEq)]
pub enum PlanAnswer {
    /// The Stripe page to open in the browser.
    Open(String),
    /// The service's 409 reason, `already_paid` or `no_subscription`: the plan isn't what the app showed, and the
    /// daemon has read the account again.
    Conflict(String),
    /// 404: Stripe isn't set up for this service, the Paid plan isn't offered, or the daemon is too old for the route.
    NotOffered,
    /// 401: the status then shows signed out.
    NotSignedIn,
    /// Anything else, with the daemon's message when it gave one.
    Failed(Option<String>),
}

impl PlanAnswer {
    fn new(status: u16, body: serde_json::Value) -> Self {
        let text = |key: &str| body[key].as_str().map(str::to_owned);
        match status {
            200 => text("url").map_or(Self::Failed(None), Self::Open),
            409 => Self::Conflict(text("reason").unwrap_or_default()),
            404 => Self::NotOffered,
            401 => Self::NotSignedIn,
            _ => Self::Failed(text("message")),
        }
    }
}

/// A Stripe page for the account card's plan button: Checkout for Upgrade, the Customer Portal for Manage plan.
pub async fn plan_page(button: crate::status::PlanButton) -> PlanAnswer {
    let path = match button {
        crate::status::PlanButton::Upgrade => "upgrade",
        crate::status::PlanButton::ManagePlan => "manage-plan",
    };
    // After a 409 the daemon also reads the account again, two calls of up to 20 s each.
    match reqwest::Client::new().post(format!("{BASE}/v1/account/{path}")).timeout(Duration::from_secs(50)).send().await {
        Ok(response) => {
            let status = response.status().as_u16();
            PlanAnswer::new(status, response.json().await.unwrap_or_default())
        }
        Err(error) => PlanAnswer::Failed(Some(error.to_string())),
    }
}

/// Ends this computer's session only.
/// Has the daemon read today's voice use from the service; it comes back in the status.
pub async fn refresh_account() -> Result<(), String> {
    post("/v1/account/refresh", None).await
}

pub async fn sign_out() -> Result<(), String> {
    post("/v1/account/sign-out", None).await
}

/// Deletes the account and signs out everywhere; on failure the user stays signed in.
pub async fn delete_account() -> Result<(), String> {
    accepted(reqwest::Client::new().delete(format!("{BASE}/v1/account"))).await
}

async fn post(path: &str, body: Option<serde_json::Value>) -> Result<(), String> {
    let mut request = reqwest::Client::new().post(format!("{BASE}{path}"));
    if let Some(body) = body {
        request = request.json(&body);
    }
    accepted(request).await
}

async fn accepted(request: reqwest::RequestBuilder) -> Result<(), String> {
    let response = request.send().await.map_err(|error| error.to_string())?;
    if response.status().is_success() {
        return Ok(());
    }
    #[derive(Deserialize)]
    struct Rejection {
        message: String,
    }
    let status = response.status();
    Err(response
        .json::<Rejection>()
        .await
        .map(|rejection| rejection.message)
        .unwrap_or_else(|_| format!("the daemon answered {status}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plan_page_answers_decode() {
        let answer = |status: u16, body: &str| PlanAnswer::new(status, serde_json::from_str(body).unwrap_or_default());
        assert_eq!(answer(200, r#"{"url":"https://checkout.stripe.com/c/pay/cs_test_1"}"#), PlanAnswer::Open("https://checkout.stripe.com/c/pay/cs_test_1".to_owned()));
        assert_eq!(answer(200, r#"{"accepted":true}"#), PlanAnswer::Failed(None), "200 without a URL");
        assert_eq!(answer(409, r#"{"accepted":false,"message":"…","reason":"already_paid"}"#), PlanAnswer::Conflict("already_paid".to_owned()));
        assert_eq!(answer(409, r#"{"accepted":false,"message":"…","reason":"no_subscription"}"#), PlanAnswer::Conflict("no_subscription".to_owned()));
        assert_eq!(answer(404, r#"{"accepted":false,"message":"the plan isn't offered here"}"#), PlanAnswer::NotOffered);
        assert_eq!(answer(404, ""), PlanAnswer::NotOffered, "an older daemon without the route");
        assert_eq!(answer(401, r#"{"accepted":false,"message":"not signed in"}"#), PlanAnswer::NotSignedIn);
        assert_eq!(answer(502, r#"{"accepted":false,"message":"the service couldn't be reached"}"#), PlanAnswer::Failed(Some("the service couldn't be reached".to_owned())));
    }

    #[test]
    fn events_split_across_chunks_are_reassembled() {
        let mut buffer = b"event: status\ndata: {\"today\":{\"done\":2}}\n\nevent: status\ndata: {\"today\":".to_vec();
        let statuses = drain_events(&mut buffer);
        assert_eq!(statuses.len(), 1);
        assert_eq!(statuses[0].today.done, 2);
        buffer.extend_from_slice(b"{\"done\":3}}\n\n:keep-alive\n");
        let statuses = drain_events(&mut buffer);
        assert_eq!(statuses.len(), 1);
        assert_eq!(statuses[0].today.done, 3);
        assert!(buffer.is_empty());
    }

    #[test]
    fn the_resident_info_reads_its_revision_and_problem_and_an_older_daemons_without_them() {
        let parse = |json: &str| serde_json::from_str::<ResidentInfo>(json).unwrap();
        let older = parse(r#"{"enabled":true,"thread_id":null}"#);
        let nothing = ResidentInfo { enabled: true, forced: None, revision: None, problem: None, brain_setting: None, anthropic_key_set: None, voice_off: None };
        assert_eq!(older, nothing);
        assert_eq!(parse(r#"{"enabled":false,"forced":false}"#).forced, Some(false), "the switch is off and the variable unset");
        let ready = parse(r#"{"enabled":true,"thread_id":"t1","revision":7,"ready":true,"problem":null}"#);
        assert_eq!(ready, ResidentInfo { revision: Some(7), ..nothing.clone() });
        let missing = parse(r#"{"enabled":true,"thread_id":null,"revision":0,"ready":false,"problem":"codex_missing"}"#);
        assert_eq!(missing.problem, Some(Problem::CodexMissing));
        let logged_out = parse(r#"{"enabled":true,"thread_id":null,"revision":0,"ready":false,"problem":"codex_logged_out"}"#);
        assert_eq!(logged_out.problem, Some(Problem::CodexLoggedOut));
        let link = parse(r#"{"enabled":true,"ready":false,"problem":"codex_auth_link_unavailable"}"#);
        assert_eq!(link.problem, Some(Problem::CodexAuthLinkUnavailable));
        let later = parse(r#"{"enabled":true,"thread_id":null,"revision":0,"ready":false,"problem":"something_new"}"#);
        assert_eq!(later.problem, Some(Problem::Other));
    }

    #[test]
    fn a_groq_server_is_complete_only_with_its_key() {
        let mut draft = SpeechServerDraft { url: format!(" {GROQ_URL}/"), model: GROQ_MODEL.to_owned(), ..Default::default() };
        assert!(draft.is_groq() && !draft.complete(SpeechServer::Recognition));
        draft.key = "gsk_x".to_owned();
        assert!(draft.complete(SpeechServer::Recognition));
        let local = SpeechServerDraft { url: "http://127.0.0.1:8000/v1".to_owned(), model: "m".to_owned(), ..Default::default() };
        assert!(local.complete(SpeechServer::Recognition));
    }

    #[test]
    fn the_resident_info_says_why_voice_is_off() {
        let parse = |json: &str| serde_json::from_str::<ResidentInfo>(json).unwrap();
        assert_eq!(parse(r#"{"enabled":true}"#).voice_off_note(), None, "an older daemon says nothing");
        let bridge = parse(r#"{"enabled":true,"ready":true,"voice_off":"bridge_firmware"}"#);
        assert!(bridge.voice_off_note().is_some_and(|note| note.contains("UART bridge")), "{bridge:?}");
        assert_eq!(parse(r#"{"enabled":true,"voice_off":"allowance"}"#).voice_off_note(), None, "no daily allowance any more");
        assert!(parse(r#"{"enabled":true,"voice_off":"own_key"}"#).voice_off_note().is_some_and(|note| note.contains("General page")));
        assert_eq!(parse(r#"{"enabled":true,"voice_off":"something_new"}"#).voice_off_note(), None);
    }

    #[test]
    fn the_resident_info_says_which_agent_answers_and_whether_a_key_is_stored() {
        let parse = |json: &str| serde_json::from_str::<ResidentInfo>(json).unwrap();
        let claude = parse(r#"{"enabled":true,"thread_id":"s1","revision":3,"ready":true,"problem":null,"brain":"claude","brain_setting":"auto","anthropic_key_set":true}"#);
        assert_eq!((claude.brain_setting, claude.anthropic_key_set), (Some(BrainChoice::Auto), Some(true)));
        let no_key = parse(r#"{"enabled":true,"problem":"anthropic_key_missing","brain_setting":"claude","anthropic_key_set":false}"#);
        assert_eq!((no_key.problem, no_key.brain_setting), (Some(Problem::AnthropicKeyMissing), Some(BrainChoice::Claude)));
        let no_claude = parse(r#"{"enabled":true,"problem":"claude_missing","brain_setting":"something_new"}"#);
        assert_eq!((no_claude.problem, no_claude.brain_setting), (Some(Problem::ClaudeMissing), Some(BrainChoice::Other)));
        assert_eq!(BrainChoice::Other.as_str(), "auto");
    }
}
