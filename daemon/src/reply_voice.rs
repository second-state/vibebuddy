//! Which voice speaks the replies: the Character's ([`crate::synthesis`]), or one made on this computer
//! ([`crate::local_voice`]). The user picks in the App; the Character's unless they do. What they pick is the only one
//! used, also over a speech server of their own ([`crate::voice_keys::Endpoint`]): a reply meant to stay on the computer never goes online because the model isn't ready, it stays text.
//!
//! Kept in `reply-voice.json` in the config directory, a file of its own because `PUT /v1/config` replaces the whole
//! config, and an App that doesn't know the choice would undo it.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tracing::warn;

use crate::local_voice::{self, LocalVoice, ModelStatus};
use crate::synthesis::Synthesizer;

const FILE: &str = "reply-voice.json";

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default)]
struct Saved {
    /// Replies are spoken by this computer.
    on: bool,
    /// In which of its voices; kept while it is off.
    voice: String,
}

impl Default for Saved {
    fn default() -> Self {
        Self { on: false, voice: local_voice::voices().next().unwrap_or_default().to_owned() }
    }
}

/// In `/v1/status`, and the answer to `PUT /v1/reply-voice`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ReplyVoiceStatus {
    pub on: bool,
    pub voice: String,
    /// The voices to pick from.
    pub voices: Vec<&'static str>,
    pub model: ModelStatus,
}

pub struct ReplyVoice {
    /// None without a config directory, and in tests unless one sets it; then nothing can be changed.
    file: Option<PathBuf>,
    saved: Mutex<Saved>,
    /// Speaks in the Character's voice.
    character: Arc<dyn Synthesizer>,
    local: Option<Arc<LocalVoice>>,
    changed: watch::Sender<()>,
}

impl ReplyVoice {
    /// Starts preparing the model if it is on.
    pub fn new(config_dir: Option<&Path>, character: Arc<dyn Synthesizer>, local: Option<Arc<LocalVoice>>) -> Self {
        let file = config_dir.map(|dir| dir.join(FILE));
        let saved = file.as_deref().map(load).unwrap_or_default();
        if let (true, Some(local)) = (saved.on, &local) {
            local.start();
        }
        Self { file, saved: Mutex::new(saved), character, local, changed: watch::channel(()).0 }
    }

    pub fn status(&self) -> ReplyVoiceStatus {
        let Saved { on, voice } = self.saved.lock().unwrap().clone();
        ReplyVoiceStatus { on, voice, voices: local_voice::voices().collect(), model: self.local.as_ref().map(|local| local.status()).unwrap_or_default() }
    }

    /// Changes when the choice does; the model has a channel of its own.
    pub fn watch(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    pub fn watch_model(&self) -> Option<watch::Receiver<()>> {
        self.local.as_ref().map(|local| local.watch())
    }

    /// Changes what is given, and saves it. Turning it on again tries again after a failed download.
    pub fn choose(&self, on: Option<bool>, voice: Option<String>) -> std::io::Result<()> {
        let (Some(file), Some(local)) = (&self.file, &self.local) else {
            return Err(std::io::Error::other("no directory to keep the choice and the model in"));
        };
        let mut current = self.saved.lock().unwrap();
        let next = Saved { on: on.unwrap_or(current.on), voice: voice.unwrap_or_else(|| current.voice.clone()) };
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(file, serde_json::to_string(&next).expect("serializes"))?;
        *current = next;
        match on {
            Some(true) => local.start(),
            Some(false) => local.stop(),
            None => {}
        }
        self.changed.send_replace(());
        Ok(())
    }

    /// The voice on this computer, when that is what speaks.
    fn picked(&self) -> Option<String> {
        let saved = self.saved.lock().unwrap();
        saved.on.then(|| saved.voice.clone())
    }
}

impl Synthesizer for ReplyVoice {
    fn synthesize(&self, text: &str, voice: &str, on_audio: &mut dyn FnMut(&[u8]) -> bool) -> Result<(), String> {
        match self.picked() {
            Some(picked) => self.local.as_ref().ok_or("no directory for the voice's model")?.speak(text, &picked, on_audio),
            None => self.character.synthesize(text, voice, on_audio),
        }
    }

    fn speaks(&self, voice: &str) -> bool {
        match self.picked() {
            Some(_) => self.local.as_ref().is_some_and(|local| local.ready()),
            None => self.character.speaks(voice),
        }
    }

    fn spoken_in(&self, voice: &str) -> String {
        self.picked().map_or_else(|| self.character.spoken_in(voice), |picked| format!("local:{picked}"))
    }
}

fn load(path: &Path) -> Saved {
    let Ok(text) = std::fs::read_to_string(path) else { return Saved::default() };
    let mut saved = serde_json::from_str::<Saved>(&text).unwrap_or_else(|_| {
        warn!(path = %path.display(), "the choice of voice for replies can't be read; using the Character's");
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

    #[test]
    fn the_choice_is_kept_and_a_reply_never_goes_online_once_this_computer_is_to_speak_it() {
        let dir = crate::voice_keys::tests::scratch("reply-voice");
        // Not a directory, so the model can't be prepared.
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("models"), "").unwrap();
        let new = || ReplyVoice::new(Some(&dir), Arc::new(Character), Some(Arc::new(LocalVoice::in_dir(dir.join("models"), "http://127.0.0.1:9"))));
        let spoken = |replies: &ReplyVoice| {
            let mut heard = Vec::new();
            replies.synthesize("Hi.", "volc:mei", &mut |piece| { heard.extend_from_slice(piece); true }).map(|()| heard)
        };
        let replies = new();
        assert_eq!((replies.status().on, replies.status().voice.as_str()), (false, "suqing"));
        assert!(replies.speaks("volc:mei") && !replies.speaks("volc:other"));
        assert_eq!(spoken(&replies).unwrap(), b"volc:mei");

        // Picking a voice alone turns nothing on; turned on, a reply stays text until the model is ready.
        replies.choose(None, Some("luchuan".to_owned())).unwrap();
        assert!(!replies.status().on && replies.speaks("volc:mei"));
        replies.choose(Some(true), None).unwrap();
        assert!(!replies.speaks("volc:mei") && spoken(&replies).is_err());
        crate::local_voice::tests::make_ready(replies.local.as_ref().unwrap());
        assert!(replies.speaks("volc:other"), "for any Character");
        assert_eq!(replies.spoken_in("volc:mei"), "local:luchuan");
        assert!(spoken(&replies).unwrap().starts_with(&[0xff, 0xf3]), "the box's MP3");

        let again = new();
        assert_eq!((again.status().on, again.status().voice.as_str()), (true, "luchuan"), "it outlives the daemon");
        again.choose(Some(false), None).unwrap();
        assert_eq!((again.status().model, again.speaks("volc:mei")), (ModelStatus::default(), true));
        std::fs::write(dir.join(FILE), r#"{"on":true,"voice":"gone"}"#).unwrap();
        assert_eq!((new().status().on, new().status().voice.as_str()), (true, "suqing"));
        std::fs::write(dir.join(FILE), "nonsense").unwrap();
        assert!(!new().status().on);
        assert!(ReplyVoice::new(None, Arc::new(Character), None).choose(Some(true), None).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
