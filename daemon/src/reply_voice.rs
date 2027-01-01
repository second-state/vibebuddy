//! Which voice speaks the replies ([`Way`]): the Character's ([`crate::synthesis::Synthesis`]), one on a speech server
//! of the user's own ([`crate::synthesis::OwnServer`]), one of Qwen's ([`crate::qwen`]), or one made on this computer ([`crate::local_voice`]). The user
//! picks in the App; until they do, it is their own server if they set one, else the Character's. What they pick is the
//! only one used: a reply meant to stay on the computer never goes online because the model isn't ready, it stays text.
//!
//! Kept in `reply-voice.json` in the config directory, a file of its own because `PUT /v1/config` replaces the whole
//! config, and an App that doesn't know the choice would undo it.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tracing::warn;

use crate::local_voice::{self, LocalVoice, ModelStatus};
use crate::qwen::Qwen;
use crate::synthesis::Synthesizer;
use crate::voice_keys::VoiceKeys;

const FILE: &str = "reply-voice.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Way {
    /// The Character's voice, from its provider.
    Character,
    /// The user's own speech server.
    Server,
    /// A voice of Qwen's, with the user's own key.
    Qwen,
    /// This computer.
    Computer,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default)]
struct Saved {
    /// None until the user picks.
    #[serde(skip_serializing_if = "Option::is_none")]
    way: Option<Way>,
    /// The way online picked last, kept while this computer is picked.
    #[serde(skip_serializing_if = "Option::is_none")]
    online: Option<Way>,
    /// Which of this computer's voices; kept while another way is picked.
    voice: String,
}

impl Default for Saved {
    fn default() -> Self {
        Self { way: None, online: None, voice: local_voice::voices().next().unwrap_or_default().to_owned() }
    }
}

/// In `/v1/status`, and the answer to `PUT /v1/reply-voice`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ReplyVoiceStatus {
    /// What is used now, whether the user picked it or not.
    pub way: Way,
    /// The way online: the one used now, or the one to go back to from this computer.
    pub online: Way,
    /// The one picked of this computer's `voices`.
    pub voice: String,
    pub voices: Vec<&'static str>,
    pub model: ModelStatus,
}

pub struct ReplyVoice {
    /// None without a config directory, and in tests unless one sets it; then nothing can be changed.
    file: Option<PathBuf>,
    saved: Mutex<Saved>,
    keys: Arc<VoiceKeys>,
    /// Speaks in the Character's voice.
    character: Arc<dyn Synthesizer>,
    /// The user's own server.
    server: Arc<dyn Synthesizer>,
    qwen: Qwen,
    local: Option<Arc<LocalVoice>>,
    changed: watch::Sender<()>,
}

impl ReplyVoice {
    /// Starts preparing the model if this computer is what the user picked.
    pub fn new(config_dir: Option<&Path>, keys: Arc<VoiceKeys>, character: Arc<dyn Synthesizer>, server: Arc<dyn Synthesizer>, local: Option<Arc<LocalVoice>>) -> Self {
        let file = config_dir.map(|dir| dir.join(FILE));
        let saved = file.as_deref().map(load).unwrap_or_default();
        if let (Some(Way::Computer), Some(local)) = (saved.way, &local) {
            local.start();
        }
        let qwen = Qwen::new(keys.clone());
        Self { file, saved: Mutex::new(saved), keys, character, server, qwen, local, changed: watch::channel(()).0 }
    }

    pub fn status(&self) -> ReplyVoiceStatus {
        let Saved { online, voice, .. } = self.saved.lock().unwrap().clone();
        ReplyVoiceStatus { way: self.way(), online: online.unwrap_or_else(|| self.unpicked()), voice, voices: local_voice::voices().collect(), model: self.local.as_ref().map(|local| local.status()).unwrap_or_default() }
    }

    /// Changes when the choice does; the model has a channel of its own.
    pub fn watch(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    pub fn watch_model(&self) -> Option<watch::Receiver<()>> {
        self.local.as_ref().map(|local| local.watch())
    }

    /// Changes what is given, and saves it. Picking this computer again tries again after a failed download.
    pub fn choose(&self, way: Option<Way>, voice: Option<String>) -> std::io::Result<()> {
        let (Some(file), Some(local)) = (&self.file, &self.local) else {
            return Err(std::io::Error::other("no directory to keep the choice and the model in"));
        };
        let mut current = self.saved.lock().unwrap();
        let online = way.filter(|way| *way != Way::Computer).or(current.online);
        let next = Saved { way: way.or(current.way), online, voice: voice.unwrap_or_else(|| current.voice.clone()) };
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(file, serde_json::to_string(&next).expect("serializes"))?;
        *current = next;
        match way {
            Some(Way::Computer) => local.start(),
            Some(_) => local.stop(),
            None => {}
        }
        self.changed.send_replace(());
        Ok(())
    }

    fn way(&self) -> Way {
        let picked = self.saved.lock().unwrap().way;
        picked.unwrap_or_else(|| self.unpicked())
    }

    /// The way used until the user picks one.
    fn unpicked(&self) -> Way {
        if self.keys.status().synthesis.set { Way::Server } else { Way::Character }
    }

    /// What speaks now: another synthesizer, or None for this computer.
    fn other(&self) -> Option<&dyn Synthesizer> {
        match self.way() {
            Way::Character => Some(&*self.character),
            Way::Server => Some(&*self.server),
            Way::Qwen => Some(&self.qwen),
            Way::Computer => None,
        }
    }
}

impl Synthesizer for ReplyVoice {
    fn synthesize(&self, text: &str, voice: &str, on_audio: &mut dyn FnMut(&[u8]) -> bool) -> Result<(), String> {
        if let Some(other) = self.other() {
            return other.synthesize(text, voice, on_audio);
        }
        let picked = self.saved.lock().unwrap().voice.clone();
        self.local.as_ref().ok_or("no directory for the voice's model")?.speak(text, &picked, on_audio)
    }

    fn speaks(&self, voice: &str) -> bool {
        match self.other() {
            Some(other) => other.speaks(voice),
            None => self.local.as_ref().is_some_and(|local| local.ready()),
        }
    }

    fn spoken_in(&self, voice: &str) -> String {
        match self.other() {
            Some(other) => other.spoken_in(voice),
            None => format!("local:{}", self.saved.lock().unwrap().voice),
        }
    }
}

fn load(path: &Path) -> Saved {
    let Ok(text) = std::fs::read_to_string(path) else { return Saved::default() };
    let mut saved = serde_json::from_str::<Saved>(&text).unwrap_or_else(|_| {
        warn!(path = %path.display(), "the choice of voice for replies can't be read; using what is set up");
        Saved::default()
    });
    if !local_voice::voices().any(|voice| voice == saved.voice) {
        saved.voice = Saved::default().voice;
    }
    saved
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Character;
    impl Synthesizer for Character {
        fn synthesize(&self, _: &str, voice: &str, on_audio: &mut dyn FnMut(&[u8]) -> bool) -> Result<(), String> {
            on_audio(voice.as_bytes());
            Ok(())
        }
        fn speaks(&self, voice: &str) -> bool {
            voice == "volc:mei"
        }
    }

    struct Server;
    impl Synthesizer for Server {
        fn synthesize(&self, _: &str, _: &str, on_audio: &mut dyn FnMut(&[u8]) -> bool) -> Result<(), String> {
            on_audio(b"server");
            Ok(())
        }
    }

    #[test]
    fn the_choice_is_kept_and_a_reply_never_goes_online_once_this_computer_is_to_speak_it() {
        let dir = crate::voice_keys::tests::scratch("reply-voice");
        // Not a directory, so the model can't be prepared.
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("models"), "").unwrap();
        let keys = Arc::new(VoiceKeys::new(Some(&dir)));
        let new = || ReplyVoice::new(Some(&dir), keys.clone(), Arc::new(Character), Arc::new(Server), Some(Arc::new(LocalVoice::in_dir(dir.join("models"), "http://127.0.0.1:9"))));
        let spoken = |replies: &ReplyVoice| {
            let mut heard = Vec::new();
            replies.synthesize("Hi.", "volc:mei", &mut |piece| { heard.extend_from_slice(piece); true }).map(|()| heard)
        };
        let replies = new();
        assert_eq!((replies.status().way, replies.status().voice.as_str()), (Way::Character, "suqing"));
        assert!(replies.speaks("volc:mei") && !replies.speaks("volc:other"));
        assert_eq!(spoken(&replies).unwrap(), b"volc:mei");

        // A server set is used until the user picks; the Character picked, it waits.
        let server = crate::voice_keys::tests::endpoint("http://127.0.0.1:9/v1", Some("nova"), None);
        keys.change(&[], &[(crate::voice_keys::Service::Synthesis, Some(server))]).unwrap();
        assert_eq!((replies.status().way, spoken(&replies).unwrap()), (Way::Server, b"server".to_vec()));
        replies.choose(Some(Way::Character), None).unwrap();
        assert_eq!((replies.status().way, spoken(&replies).unwrap()), (Way::Character, b"volc:mei".to_vec()));

        // Qwen with no key: the reply stays text, though the Character could speak it.
        replies.choose(Some(Way::Qwen), None).unwrap();
        assert!(!replies.speaks("volc:mei") && spoken(&replies).is_err());
        assert_eq!((new().status().way, replies.spoken_in("volc:mei")), (Way::Qwen, format!("qwen:{}", crate::qwen::VOICES[0])));
        keys.set_qwen(serde_json::from_value(serde_json::json!({"key": "sk"})).ok().unwrap()).unwrap();
        assert!(replies.speaks("volc:other"), "for any Character");
        replies.choose(Some(Way::Character), None).unwrap();

        // Picking a voice alone changes nothing else; with this computer picked, a reply stays text until the model is ready.
        replies.choose(None, Some("luchuan".to_owned())).unwrap();
        assert!(replies.status().way == Way::Character && replies.speaks("volc:mei"));
        replies.choose(Some(Way::Computer), None).unwrap();
        assert!(!replies.speaks("volc:mei") && spoken(&replies).is_err());
        crate::local_voice::tests::make_ready(replies.local.as_ref().unwrap());
        assert!(replies.speaks("volc:other"), "for any Character");
        assert_eq!(replies.spoken_in("volc:mei"), "local:luchuan");
        assert!(spoken(&replies).unwrap().starts_with(&[0xff, 0xf3]), "the box's MP3");

        let again = new();
        assert_eq!((again.status().way, again.status().voice.as_str()), (Way::Computer, "luchuan"), "it outlives the daemon");
        assert_eq!(again.status().online, Way::Character, "the one to go back to");
        again.choose(Some(Way::Character), None).unwrap();
        assert_eq!((again.status().model, again.speaks("volc:mei")), (ModelStatus::default(), true));
        std::fs::write(dir.join(FILE), r#"{"way":"computer","voice":"gone"}"#).unwrap();
        assert_eq!((new().status().way, new().status().voice.as_str()), (Way::Computer, "suqing"));
        std::fs::write(dir.join(FILE), "nonsense").unwrap();
        assert_eq!(new().status().way, Way::Server);
        assert!(ReplyVoice::new(None, keys, Arc::new(Character), Arc::new(Server), None).choose(Some(Way::Computer), None).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
