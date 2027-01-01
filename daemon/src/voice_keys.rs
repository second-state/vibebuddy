//! The user's own keys (ADR-0023, "Own key"): an ElevenLabs key and a Volcano Engine key for spoken replies, in
//! `voice-keys.json` in the config directory, `{"elevenlabs"?, "volc"?}`, mode 0600. A file of its own, because `PUT /v1/config` replaces the
//! whole config and an older App would wipe a key it doesn't know. The same file keeps the speech servers the user set
//! for themselves (ADR-0029), `"recognition"` and `"synthesis"`, each an [`Endpoint`], and the key, region and voice for Qwen ([`crate::qwen`]), `"qwen"`. A reply whose voice is from a provider with an own key goes straight to that provider ([`crate::synthesis`]).
//! Only which keys are set, whether a provider refused one, and a server's address, model and voice leave the daemon;
//! a key is never sent back or logged.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tracing::warn;

pub const FILE: &str = "voice-keys.json";
/// Groq's OpenAI-compatible API and its recognizer, which the Apps fill in too.
const GROQ_URL: &str = "https://api.groq.com/openai/v1";
const GROQ_MODEL: &str = "whisper-large-v3-turbo";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    ElevenLabs,
    Volc,
}

impl Provider {
    /// A provider by its name in the file, the local API and a voice's `<vendor>:` prefix.
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "elevenlabs" => Some(Self::ElevenLabs),
            "volc" => Some(Self::Volc),
            _ => None,
        }
    }

    /// The provider of a voice service voice (`elevenlabs:<id>`, `volc:<speaker>`), and its id there.
    pub fn of(voice: &str) -> Option<(Self, &str)> {
        let (vendor, id) = voice.split_once(':')?;
        Some((Self::named(vendor)?, id))
    }
}

/// What a speech server of the user's own is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    Recognition,
    Synthesis,
}

impl Service {
    /// By its name in the file and the local API.
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "recognition" => Some(Self::Recognition),
            "synthesis" => Some(Self::Synthesis),
            _ => None,
        }
    }

    /// Its path under an OpenAI-compatible base URL.
    fn path(self) -> &'static str {
        match self {
            Self::Recognition => "/audio/transcriptions",
            Self::Synthesis => "/audio/speech",
        }
    }
}

/// An OpenAI-compatible speech server the user set. No `Debug`: it holds a key.
#[derive(Clone, PartialEq, Deserialize, Serialize)]
pub struct Endpoint {
    /// The base URL, up to and including `/v1`.
    pub url: String,
    pub model: String,
    /// For synthesis only: the server's name or id for the voice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<String>,
    /// None for a server that takes none, such as one on this computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

impl Endpoint {
    /// Tidied up as it is saved, or what is wrong with it. The full address of the call is taken for its base URL,
    /// since that is what a server's documentation often shows.
    pub fn checked(self, service: Service) -> Result<Self, String> {
        let tidy = |text: String| Some(text.trim().to_owned()).filter(|text| !text.is_empty());
        let url = self.url.trim().trim_end_matches('/');
        let url = url.strip_suffix(service.path()).unwrap_or(url).trim_end_matches('/').to_owned();
        let parsed: axum::http::Uri = url.parse().map_err(|_| "the address is not a URL")?;
        if !matches!(parsed.scheme_str(), Some("http" | "https")) || parsed.host().is_none_or(str::is_empty) {
            return Err("the address must start with http:// or https://".to_owned());
        }
        // The address is shown in the App, so a password or key in it would be too.
        if parsed.authority().is_some_and(|authority| authority.as_str().contains('@')) || url.contains(['?', '#']) {
            return Err("the address must be a plain base URL, with no user name, ? or #".to_owned());
        }
        let model = tidy(self.model).ok_or("a model is needed")?;
        let voice = match service {
            Service::Recognition => None,
            Service::Synthesis => Some(self.voice.and_then(tidy).ok_or("a voice is needed")?),
        };
        let key = self.key.and_then(tidy);
        if key.as_deref().is_some_and(|key| !key.chars().all(|character| character.is_ascii_graphic())) {
            return Err("the key has characters no key has".to_owned());
        }
        Ok(Self { url, model, voice, key })
    }

    /// Where the call goes.
    pub fn call(&self, service: Service) -> String {
        format!("{}{}", self.url, service.path())
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
struct Saved {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    elevenlabs: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    volc: Option<String>,
    /// Only read: where versions up to 0.6.9 kept a Groq key for speech recognition ([`load`]).
    #[serde(default, skip_serializing)]
    groq: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recognition: Option<Endpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    synthesis: Option<Endpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    qwen: Option<crate::qwen::Settings>,
}

impl Saved {
    fn endpoint(&mut self, service: Service) -> &mut Option<Endpoint> {
        match service {
            Service::Recognition => &mut self.recognition,
            Service::Synthesis => &mut self.synthesis,
        }
    }

    fn key(&mut self, provider: Provider) -> &mut Option<String> {
        match provider {
            Provider::ElevenLabs => &mut self.elevenlabs,
            Provider::Volc => &mut self.volc,
        }
    }
}

/// In `/v1/status`: which keys are set, never a key.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct VoiceKeysStatus {
    pub elevenlabs: KeyStatus,
    pub volc: KeyStatus,
    pub recognition: EndpointStatus,
    pub synthesis: EndpointStatus,
    pub qwen: crate::qwen::Status,
}

/// A speech server of the user's own, without its key.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct EndpointStatus {
    pub set: bool,
    /// The server last answered 401 or 403; cleared when it takes a call again or is set again.
    pub refused: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voice: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct KeyStatus {
    pub set: bool,
    /// The provider last answered 401 or 403 to it; cleared when it takes it again or the key changes.
    pub refused: bool,
}

pub struct VoiceKeys {
    /// None without a config directory, and in tests unless one sets it; then no key can be set.
    file: Option<PathBuf>,
    saved: Mutex<Saved>,
    /// By [`Provider`].
    refused: Mutex<[bool; 2]>,
    /// By [`Service`].
    endpoints_refused: Mutex<[bool; 2]>,
    qwen_refused: Mutex<bool>,
    changed: watch::Sender<()>,
}

impl VoiceKeys {
    pub fn new(config_dir: Option<&Path>) -> Self {
        let file = config_dir.map(|dir| dir.join(FILE));
        let saved = file.as_deref().map(load).unwrap_or_default();
        Self { file, saved: Mutex::new(saved), refused: Mutex::default(), endpoints_refused: Mutex::default(), qwen_refused: Mutex::default(), changed: watch::channel(()).0 }
    }

    /// Changes each time a key is set or cleared, or a provider refuses or takes one.
    pub fn watch(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    pub fn status(&self) -> VoiceKeysStatus {
        let mut saved = self.saved.lock().unwrap().clone();
        let refused = *self.refused.lock().unwrap();
        let mut of = |provider: Provider| KeyStatus { set: saved.key(provider).is_some(), refused: refused[provider as usize] };
        let (elevenlabs, volc) = (of(Provider::ElevenLabs), of(Provider::Volc));
        let refused = *self.endpoints_refused.lock().unwrap();
        let mut at = |service: Service| match saved.endpoint(service).take() {
            Some(Endpoint { url, model, voice, .. }) => {
                EndpointStatus { set: true, refused: refused[service as usize], url: Some(url), model: Some(model), voice }
            }
            None => EndpointStatus::default(),
        };
        let (recognition, synthesis) = (at(Service::Recognition), at(Service::Synthesis));
        let qwen = crate::qwen::Status::of(saved.qwen.unwrap_or_default(), *self.qwen_refused.lock().unwrap());
        VoiceKeysStatus { elevenlabs, volc, recognition, synthesis, qwen }
    }

    /// The user's own server for `service`, when they set one.
    pub fn endpoint(&self, service: Service) -> Option<Endpoint> {
        self.saved.lock().unwrap().endpoint(service).clone()
    }

    pub fn key(&self, provider: Provider) -> Option<String> {
        self.saved.lock().unwrap().key(provider).clone()
    }

    /// [`Self::change`] for keys alone.
    #[cfg(test)]
    pub fn set(&self, changes: &[(Provider, Option<String>)]) -> std::io::Result<()> {
        self.change(changes, &[])
    }

    /// Sets each key, or clears it with None or an empty one, and each server of the user's own ([`Endpoint::checked`]),
    /// or clears it with None, and saves them all at once.
    pub fn change(&self, changes: &[(Provider, Option<String>)], endpoints: &[(Service, Option<Endpoint>)]) -> std::io::Result<()> {
        let Some(file) = &self.file else {
            return Err(std::io::Error::other("no config directory"));
        };
        let mut saved = self.saved.lock().unwrap();
        let mut next = saved.clone();
        for (provider, key) in changes {
            *next.key(*provider) = key.as_deref().map(str::trim).filter(|key| !key.is_empty()).map(str::to_owned);
        }
        for (service, endpoint) in endpoints {
            *next.endpoint(*service) = endpoint.clone();
        }
        crate::resident_claude::write_private(file, &serde_json::to_string(&next).expect("serializes"))?;
        *saved = next;
        let mut refused = self.refused.lock().unwrap();
        for (provider, _) in changes {
            refused[*provider as usize] = false;
        }
        drop(refused);
        let mut refused = self.endpoints_refused.lock().unwrap();
        for (service, _) in endpoints {
            refused[*service as usize] = false;
        }
        drop(refused);
        self.changed.send_replace(());
        Ok(())
    }

    pub fn qwen_key(&self) -> Option<String> {
        self.saved.lock().unwrap().qwen.as_ref()?.key.clone()
    }

    /// Changes what is given of Qwen's settings, already checked ([`crate::qwen::Change::check`]), and saves them.
    pub fn set_qwen(&self, change: crate::qwen::Change) -> std::io::Result<()> {
        let Some(file) = &self.file else {
            return Err(std::io::Error::other("no config directory"));
        };
        let mut saved = self.saved.lock().unwrap();
        let mut next = saved.clone();
        let tries_again = change.tries_again();
        change.apply(next.qwen.get_or_insert_default());
        crate::resident_claude::write_private(file, &serde_json::to_string(&next).expect("serializes"))?;
        *saved = next;
        if tries_again {
            *self.qwen_refused.lock().unwrap() = false;
        }
        self.changed.send_replace(());
        Ok(())
    }

    /// What Alibaba made of the Qwen key on its last call.
    pub fn qwen_refused(&self, refused: bool) {
        self.mark(&mut self.qwen_refused.lock().unwrap(), refused);
    }

    /// What the provider made of the key on its last call.
    pub fn refused(&self, provider: Provider, refused: bool) {
        self.mark(&mut self.refused.lock().unwrap()[provider as usize], refused);
    }

    /// Whether the user's own server turned its last call away.
    pub fn endpoint_refused(&self, service: Service, refused: bool) {
        self.mark(&mut self.endpoints_refused.lock().unwrap()[service as usize], refused);
    }

    fn mark(&self, flag: &mut bool, refused: bool) {
        if *flag != refused {
            *flag = refused;
            self.changed.send_replace(());
        }
    }
}

/// Reads the file. A Groq key from an older version becomes the user's own speech recognition server, which is what
/// Groq is to the daemon now, unless they have set one.
fn load(path: &Path) -> Saved {
    let Ok(text) = std::fs::read_to_string(path) else { return Saved::default() };
    let mut saved: Saved = serde_json::from_str(&text).unwrap_or_else(|_| {
        warn!(path = %path.display(), "the own keys file is not a JSON object of keys; ignored");
        Saved::default()
    });
    if let Some(key) = saved.groq.take() {
        saved.recognition.get_or_insert(Endpoint { url: GROQ_URL.to_owned(), model: GROQ_MODEL.to_owned(), voice: None, key: Some(key) });
        if let Err(error) = crate::resident_claude::write_private(path, &serde_json::to_string(&saved).expect("serializes")) {
            warn!(%error, "couldn't save the Groq key as a speech recognition server; tried again at the next start");
        }
    }
    saved
}

#[cfg(test)]
pub(crate) mod tests {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    pub(crate) fn scratch(tag: &str) -> PathBuf {
        let mut bytes = [0u8; 8];
        getrandom::fill(&mut bytes).unwrap();
        std::env::temp_dir().join(format!("vibebuddy-voice-keys-{tag}-{}-{}", std::process::id(), u64::from_le_bytes(bytes)))
    }

    #[cfg(unix)]
    #[test]
    fn keys_are_kept_0600_and_the_status_says_only_which_are_set() {
        let dir = scratch("file");
        let keys = VoiceKeys::new(Some(&dir));
        assert_eq!(keys.status(), VoiceKeysStatus::default());
        keys.set(&[(Provider::ElevenLabs, Some(" sk_eleven_secret \n".to_owned())), (Provider::Volc, None)]).unwrap();
        let path = dir.join(FILE);
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), r#"{"elevenlabs":"sk_eleven_secret"}"#);
        let status = keys.status();
        assert!(status.elevenlabs.set && !status.volc.set);
        assert!(!serde_json::to_string(&status).unwrap().contains("secret"));

        // Read back at start; an empty key clears it, and a key left out stays.
        let again = VoiceKeys::new(Some(&dir));
        assert_eq!(again.key(Provider::ElevenLabs).as_deref(), Some("sk_eleven_secret"));
        again.set(&[(Provider::Volc, Some("volc_secret".to_owned()))]).unwrap();
        again.set(&[(Provider::ElevenLabs, Some(" ".to_owned()))]).unwrap();
        assert_eq!((again.key(Provider::ElevenLabs), again.key(Provider::Volc).as_deref()), (None, Some("volc_secret")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_refusal_shows_until_the_key_changes() {
        let dir = scratch("refused");
        let keys = VoiceKeys::new(Some(&dir));
        keys.set(&[(Provider::Volc, Some("k".to_owned()))]).unwrap();
        let changes = keys.watch();
        keys.refused(Provider::Volc, true);
        assert!(changes.has_changed().unwrap());
        assert_eq!(keys.status().volc, KeyStatus { set: true, refused: true });
        assert!(!keys.status().elevenlabs.refused);
        keys.set(&[(Provider::Volc, Some("k2".to_owned()))]).unwrap();
        assert_eq!(keys.status().volc, KeyStatus { set: true, refused: false });
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_groq_key_from_an_older_version_becomes_the_users_own_recognition_server() {
        let dir = scratch("groq");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(FILE), r#"{"elevenlabs":"sk_eleven","groq":"gsk_old","qwen":{"key":"sk_qwen"}}"#).unwrap();
        // Read twice: the first start moves it in the file.
        for keys in [VoiceKeys::new(Some(&dir)), VoiceKeys::new(Some(&dir))] {
            let server = keys.endpoint(Service::Recognition).unwrap();
            assert_eq!((server.url.as_str(), server.model.as_str(), server.key.as_deref()), ("https://api.groq.com/openai/v1", "whisper-large-v3-turbo", Some("gsk_old")));
            assert!(keys.status().elevenlabs.set && keys.qwen_key().as_deref() == Some("sk_qwen"));
        }
        assert!(!std::fs::read_to_string(dir.join(FILE)).unwrap().contains("\"groq\""));
        // Cleared, it stays cleared.
        VoiceKeys::new(Some(&dir)).change(&[], &[(Service::Recognition, None)]).unwrap();
        assert!(VoiceKeys::new(Some(&dir)).endpoint(Service::Recognition).is_none());
        // A server the user set is kept.
        std::fs::write(dir.join(FILE), r#"{"groq":"gsk_old","recognition":{"url":"http://127.0.0.1:8000/v1","model":"m"}}"#).unwrap();
        assert_eq!(VoiceKeys::new(Some(&dir)).endpoint(Service::Recognition).unwrap().url, "http://127.0.0.1:8000/v1");
        let _ = std::fs::remove_dir_all(dir);
    }

    pub(crate) fn endpoint(url: &str, voice: Option<&str>, key: Option<&str>) -> Endpoint {
        Endpoint { url: url.to_owned(), model: "some-model".to_owned(), voice: voice.map(str::to_owned), key: key.map(str::to_owned) }
    }

    #[test]
    fn a_server_of_the_users_own_is_kept_beside_the_keys_and_its_key_never_shown() {
        let dir = scratch("endpoint");
        let keys = VoiceKeys::new(Some(&dir));
        keys.set(&[(Provider::Volc, Some("volc_secret".to_owned()))]).unwrap();
        let server = endpoint("http://127.0.0.1:8000/v1", Some("nova"), Some("sk_secret"));
        keys.change(&[], &[(Service::Synthesis, Some(server.clone()))]).unwrap();
        keys.endpoint_refused(Service::Synthesis, true);
        let again = VoiceKeys::new(Some(&dir));
        assert!(again.endpoint(Service::Synthesis) == Some(server.clone()) && again.endpoint(Service::Recognition).is_none());
        assert_eq!(again.key(Provider::Volc).as_deref(), Some("volc_secret"));
        let status = serde_json::to_value(keys.status()).unwrap();
        assert_eq!(status["recognition"], serde_json::json!({"set": false, "refused": false}));
        assert_eq!(status["synthesis"], serde_json::json!({"set": true, "refused": true, "url": "http://127.0.0.1:8000/v1", "model": "some-model", "voice": "nova"}));
        assert!(!status.to_string().contains("secret"));
        // Setting a key leaves the server; setting the server again forgets the refusal.
        keys.set(&[(Provider::Volc, None)]).unwrap();
        assert!(keys.status().synthesis.refused);
        keys.change(&[], &[(Service::Synthesis, Some(server))]).unwrap();
        assert!(!keys.status().synthesis.refused);
        keys.change(&[], &[(Service::Synthesis, None)]).unwrap();
        assert_eq!(keys.status().synthesis, EndpointStatus::default());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_servers_address_is_tidied_and_checked() {
        let checked = |url: &str, service| endpoint(url, Some(" nova "), Some(" ")).checked(service);
        let tidy = checked(" https://api.example.com/v1/audio/speech/ ", Service::Synthesis).ok().unwrap();
        assert_eq!((tidy.url.as_str(), tidy.voice.as_deref(), tidy.key.as_deref()), ("https://api.example.com/v1", Some("nova"), None));
        assert_eq!(tidy.call(Service::Synthesis), "https://api.example.com/v1/audio/speech");
        let hears = checked("http://192.168.1.5:8000/v1/", Service::Recognition).ok().unwrap();
        assert_eq!((hears.call(Service::Recognition).as_str(), hears.voice), ("http://192.168.1.5:8000/v1/audio/transcriptions", None));
        for bad in ["", "api.example.com/v1", "ftp://example.com", "https://", "https://me:pw@example.com/v1", "https://example.com/v1?key=1"] {
            assert!(checked(bad, Service::Recognition).is_err(), "{bad}");
        }
        assert!(endpoint("https://example.com/v1", None, None).checked(Service::Synthesis).is_err(), "no voice");
        assert!(endpoint("https://example.com/v1", None, Some("a\nb")).checked(Service::Recognition).is_err(), "a key that breaks the header");
        let no_model = Endpoint { model: " ".to_owned(), ..endpoint("https://example.com/v1", None, None) };
        assert!(no_model.checked(Service::Recognition).is_err());
    }

    #[test]
    fn voices_name_their_provider() {
        assert_eq!(Provider::of("elevenlabs:abc"), Some((Provider::ElevenLabs, "abc")));
        assert_eq!(Provider::of("volc:zh_female_wanwanxiaohe_moon_bigtts"), Some((Provider::Volc, "zh_female_wanwanxiaohe_moon_bigtts")));
        assert_eq!(Provider::of("en-US-JennyNeural"), None);
        assert_eq!(Provider::of("groq:whisper"), None);
    }
}
