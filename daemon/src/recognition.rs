//! Which speech recognition hears voice commands: one of the ways online ([`crate::speech`]: our voice service, Groq
//! with the user's own key, or the user's own server), or this computer ([`crate::local_speech`]). The user picks in
//! the App; until they do, it is the way online that is set up. What they pick is the only one used: a recording meant
//! to stay on the computer never goes online because the models aren't ready.
//!
//! Kept in `recognition.json` in the config directory, a file of its own because `PUT /v1/config` replaces the whole
//! config, and an App that doesn't know the choice would undo it.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tracing::warn;

use crate::local_speech::{self, LocalRecognizer, ModelStatus};
use crate::speech::{self, RecognitionError, Recognizer, Transcript, Way};

const FILE: &str = "recognition.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Choice {
    /// Our voice service.
    Service,
    /// Groq, with the user's own key.
    Groq,
    /// The user's own server.
    Server,
    /// The models on this computer.
    Computer,
}

impl From<Way> for Choice {
    fn from(way: Way) -> Self {
        match way {
            Way::Service => Self::Service,
            Way::Groq => Self::Groq,
            Way::Server => Self::Server,
        }
    }
}

impl Choice {
    /// None for this computer.
    fn way(self) -> Option<Way> {
        match self {
            Self::Service => Some(Way::Service),
            Self::Groq => Some(Way::Groq),
            Self::Server => Some(Way::Server),
            Self::Computer => None,
        }
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
struct Saved {
    choice: Choice,
    /// The way online picked last, kept while this computer is picked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    online: Option<Choice>,
}

/// In `/v1/status`, and the answer to `PUT /v1/recognition`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RecognitionStatus {
    /// What is used now, whether the user picked it or not.
    pub choice: Choice,
    /// The way online: the one used now, or the one to go back to from this computer.
    pub online: Choice,
    /// The models on this computer.
    pub model: ModelStatus,
}

pub struct Recognition {
    /// None without a config directory, and in tests unless one sets it; then the choice can't be changed.
    file: Option<PathBuf>,
    /// None until the user picks.
    picked: Mutex<Option<Saved>>,
    online: Arc<speech::Recognition>,
    local: Option<Arc<LocalRecognizer>>,
    changed: watch::Sender<()>,
}

impl Recognition {
    /// Starts preparing the models if they are what the user picked.
    pub fn new(config_dir: Option<&Path>, online: Arc<speech::Recognition>, local: Option<Arc<LocalRecognizer>>) -> Self {
        let file = config_dir.map(|dir| dir.join(FILE));
        let picked = file.as_deref().and_then(load);
        if let (Some(Choice::Computer), Some(local)) = (picked.map(|saved| saved.choice), &local) {
            local.start();
        }
        Self { file, picked: Mutex::new(picked), online, local, changed: watch::channel(()).0 }
    }

    fn choice(&self) -> Choice {
        let picked = *self.picked.lock().unwrap();
        picked.map_or_else(|| self.online.unpicked().into(), |saved| saved.choice)
    }

    pub fn status(&self) -> RecognitionStatus {
        let online = self.picked.lock().unwrap().and_then(|saved| saved.online).unwrap_or_else(|| self.online.unpicked().into());
        RecognitionStatus { choice: self.choice(), online, model: self.local.as_ref().map(|local| local.status()).unwrap_or_default() }
    }

    /// Changes when the choice does; the models have a channel of their own.
    pub fn watch(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    pub fn watch_model(&self) -> Option<watch::Receiver<()>> {
        self.local.as_ref().map(|local| local.watch())
    }

    /// Picks, and saves it. Picking this computer again tries again after a failed download.
    pub fn choose(&self, choice: Choice) -> std::io::Result<()> {
        let (Some(file), Some(local)) = (&self.file, &self.local) else {
            return Err(std::io::Error::other("no directory to keep the choice and the models in"));
        };
        let mut picked = self.picked.lock().unwrap();
        let online = choice.way().map(Choice::from).or_else(|| picked.and_then(|saved| saved.online));
        let next = Saved { choice, online };
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(file, serde_json::to_string(&next).expect("serializes"))?;
        *picked = Some(next);
        match choice {
            Choice::Computer => local.start(),
            _ => local.stop(),
        }
        self.changed.send_replace(());
        Ok(())
    }
}

impl Recognizer for Recognition {
    fn recognize(&self, wav: &[u8]) -> Result<Transcript, RecognitionError> {
        match (self.choice().way(), &self.local) {
            (Some(way), _) => self.online.recognize_by(way, wav),
            (None, Some(local)) => local.recognize(wav),
            (None, None) => Err("no directory for the speech recognition models".to_owned().into()),
        }
    }

    fn refusal(&self) -> Option<&'static str> {
        match (self.choice().way(), &self.local) {
            (Some(way), _) => self.online.refusal_by(way),
            (None, Some(local)) => local.refusal(),
            (None, None) => Some("not_ready"),
        }
    }
}

fn load(path: &Path) -> Option<Saved> {
    let text = std::fs::read_to_string(path).ok()?;
    match serde_json::from_str::<Saved>(&text) {
        Ok(saved) => Some(saved),
        Err(_) => {
            warn!(path = %path.display(), "the speech recognition choice can't be read; using what is set up online");
            None
        }
    }
}

/// `vibebuddyd transcribe [--compare] <file.wav>...`: prints what is heard on this computer in each file, and with
/// `--compare` also what the online recognizer hears, which sends the recordings there.
pub fn transcribe(arguments: &[String], online: impl FnOnce() -> Arc<dyn Recognizer>) -> Result<(), String> {
    let compare = arguments.iter().any(|argument| argument == "--compare");
    let files: Vec<&String> = arguments.iter().filter(|argument| *argument != "--compare").collect();
    if files.is_empty() {
        return Err("usage: vibebuddyd transcribe [--compare] <16-bit WAV>...".to_owned());
    }
    let dir = local_speech::models_dir().ok_or("no state directory for the models")?;
    let local = Arc::new(LocalRecognizer::new(dir, Box::new(Vec::new)));
    eprintln!("loading the models (the first time, downloading about 77 MB)");
    local.start();
    local.prepare()?;
    let mut recognizers: Vec<(&str, Arc<dyn Recognizer>)> = vec![("computer", local)];
    if compare {
        recognizers.push(("online", online()));
    }
    for file in files {
        let wav = std::fs::read(file).map_err(|error| format!("{file}: {error}"))?;
        for (name, recognizer) in &recognizers {
            let started = Instant::now();
            let heard = recognizer.recognize(&wav).map_or_else(|error| format!("failed: {error}"), |heard| heard.text);
            println!("{file}\t{name}\t{} ms\t{heard}", started.elapsed().as_millis());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voice_keys::{Provider, Service, VoiceKeys};

    #[test]
    fn the_choice_is_kept_and_only_what_is_picked_is_used() {
        let dir = crate::voice_keys::tests::scratch("recognition");
        // Not a directory, so the models can't be prepared.
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("models"), "").unwrap();
        let keys = Arc::new(VoiceKeys::new(Some(&dir)));
        let account = Arc::new(crate::account::signed_in_for_tests(&dir, "tok_test"));
        let new = || {
            let local = LocalRecognizer::new(dir.join("models"), Box::new(Vec::new)).at("http://127.0.0.1:9");
            Recognition::new(Some(&dir), speech::new(account.clone(), keys.clone()), Some(Arc::new(local)))
        };
        // Until the user picks, what is set up.
        let recognition = new();
        assert_eq!((recognition.status().choice, recognition.refusal()), (Choice::Service, None));
        keys.set(&[(Provider::Groq, Some("gsk_test".to_owned()))]).unwrap();
        assert_eq!((recognition.status().choice, recognition.refusal()), (Choice::Groq, None));
        let server = crate::voice_keys::tests::endpoint("http://127.0.0.1:9/v1", None, None);
        keys.change(&[], &[(Service::Recognition, Some(server))]).unwrap();
        assert_eq!((recognition.status().choice, recognition.refusal()), (Choice::Server, None));

        // Picked, that one only: with a server and a signed-in account, Groq without a key asks for one.
        recognition.choose(Choice::Groq).unwrap();
        keys.set(&[(Provider::Groq, None)]).unwrap();
        assert_eq!((recognition.status().choice, recognition.refusal()), (Choice::Groq, Some("own_key")));
        assert_eq!(recognition.recognize(b"").unwrap_err().reason, "own_key");
        recognition.choose(Choice::Computer).unwrap();
        assert_eq!(recognition.refusal(), Some("not_ready"));
        assert!(recognition.recognize(b"").is_err());

        let again = new();
        assert_eq!((again.status().choice, again.status().online), (Choice::Computer, Choice::Groq), "it outlives the daemon, and so does the way online to go back to");
        again.choose(Choice::Service).unwrap();
        assert_eq!((again.status().choice, again.refusal(), again.status().model), (Choice::Service, None, ModelStatus::default()));
        std::fs::write(dir.join(FILE), "nonsense").unwrap();
        assert_eq!(new().status().choice, Choice::Server);
        assert!(Recognition::new(None, speech::new(account.clone(), keys.clone()), None).choose(Choice::Computer).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
