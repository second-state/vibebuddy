//! Which speech recognition hears voice commands: online ([`crate::speech`]: the user's own server, else Groq with
//! their key, else our voice service), or on this computer ([`crate::local_speech`]). The user picks in the App; online unless they do. What
//! they pick is the only one used: a recording meant to stay on the computer never goes online because the models
//! aren't ready.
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
use crate::speech::{RecognitionError, Recognizer, Transcript};

const FILE: &str = "recognition.json";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Choice {
    #[default]
    Online,
    Computer,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
struct Saved {
    #[serde(default)]
    choice: Choice,
}

/// In `/v1/status`, and the answer to `PUT /v1/recognition`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RecognitionStatus {
    pub choice: Choice,
    /// The models on this computer.
    pub model: ModelStatus,
}

pub struct Recognition {
    /// None without a config directory, and in tests unless one sets it; then the choice can't be changed.
    file: Option<PathBuf>,
    choice: Mutex<Choice>,
    online: Arc<dyn Recognizer>,
    local: Option<Arc<LocalRecognizer>>,
    changed: watch::Sender<()>,
}

impl Recognition {
    /// Starts preparing the models if they are what the user picked.
    pub fn new(config_dir: Option<&Path>, online: Arc<dyn Recognizer>, local: Option<Arc<LocalRecognizer>>) -> Self {
        let file = config_dir.map(|dir| dir.join(FILE));
        let choice = file.as_deref().map(load).unwrap_or_default();
        if let (Choice::Computer, Some(local)) = (choice, &local) {
            local.start();
        }
        Self { file, choice: Mutex::new(choice), online, local, changed: watch::channel(()).0 }
    }

    pub fn status(&self) -> RecognitionStatus {
        RecognitionStatus { choice: *self.choice.lock().unwrap(), model: self.local.as_ref().map(|local| local.status()).unwrap_or_default() }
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
        let mut current = self.choice.lock().unwrap();
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(file, serde_json::to_string(&Saved { choice }).expect("serializes"))?;
        *current = choice;
        match choice {
            Choice::Computer => local.start(),
            Choice::Online => local.stop(),
        }
        self.changed.send_replace(());
        Ok(())
    }

    fn picked(&self) -> Result<Arc<dyn Recognizer>, RecognitionError> {
        match (*self.choice.lock().unwrap(), &self.local) {
            (Choice::Online, _) => Ok(self.online.clone()),
            (Choice::Computer, Some(local)) => Ok(local.clone()),
            (Choice::Computer, None) => Err("no directory for the speech recognition models".to_owned().into()),
        }
    }
}

impl Recognizer for Recognition {
    fn recognize(&self, wav: &[u8]) -> Result<Transcript, RecognitionError> {
        self.picked()?.recognize(wav)
    }

    fn refusal(&self) -> Option<&'static str> {
        self.picked().map_or(Some("not_ready"), |picked| picked.refusal())
    }
}

fn load(path: &Path) -> Choice {
    let Ok(text) = std::fs::read_to_string(path) else { return Choice::default() };
    serde_json::from_str::<Saved>(&text).unwrap_or_else(|_| {
        warn!(path = %path.display(), "the speech recognition choice can't be read; using online");
        Saved::default()
    }).choice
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

    struct Online;
    impl Recognizer for Online {
        fn recognize(&self, _: &[u8]) -> Result<Transcript, RecognitionError> {
            Ok(Transcript { text: "online".to_owned(), language: None })
        }
    }

    #[test]
    fn the_choice_is_kept_and_a_recording_never_goes_online_once_the_computer_is_picked() {
        let dir = crate::voice_keys::tests::scratch("recognition");
        // Not a directory, so the models can't be prepared.
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("models"), "").unwrap();
        let local = || Some(Arc::new(LocalRecognizer::new(dir.join("models"), Box::new(Vec::new)).at("http://127.0.0.1:9")));
        let recognition = Recognition::new(Some(&dir), Arc::new(Online), local());
        assert_eq!((recognition.status().choice, recognition.refusal()), (Choice::Online, None));
        assert_eq!(recognition.recognize(b"").unwrap().text, "online");
        recognition.choose(Choice::Computer).unwrap();
        assert_eq!(recognition.refusal(), Some("not_ready"));
        assert!(recognition.recognize(b"").is_err());

        let again = Recognition::new(Some(&dir), Arc::new(Online), local());
        assert_eq!(again.status().choice, Choice::Computer, "it outlives the daemon");
        again.choose(Choice::Online).unwrap();
        assert_eq!((again.refusal(), again.status().model), (None, ModelStatus::default()));
        std::fs::write(dir.join(FILE), "nonsense").unwrap();
        assert_eq!(Recognition::new(Some(&dir), Arc::new(Online), local()).status().choice, Choice::Online);
        assert!(Recognition::new(None, Arc::new(Online), None).choose(Choice::Computer).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
