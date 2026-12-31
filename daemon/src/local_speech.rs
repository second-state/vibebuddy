//! Speech recognition on this computer, with tinyasr (daemon/vendor/tinyasr): no key, no account, and the recording
//! goes nowhere. A prototype: off unless the daemon starts with `VIBEBUDDY_LOCAL_ASR=1`, and then it replaces the
//! recognizers of [`crate::speech`] altogether, with no fallback to them.
//!
//! The models are downloaded once, into `models/tinyasr-<commit>` in the state directory: about 43 MB at start
//! (Chinese, the voice activity detector and the language identifier), and 33 MB more the first time a command is
//! wholly in English. Each is checked against its sha256 before it is used.
//!
//! tinyasr recognizes in one language at a time. The Chinese model also writes the English words said inside a
//! Chinese sentence, so only a command identified as English goes to the English model. Hot words (the Agents' names,
//! words people say to them, and the names of the projects Agents worked in lately) make it prefer those spellings.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Instant;

use tracing::{info, warn};

use crate::model_files::{self, Download};
use crate::speech::{RecognitionError, Recognizer, Transcript};

pub const ENABLE_VARIABLE: &str = "VIBEBUDDY_LOCAL_ASR";

/// The commit daemon/vendor/tinyasr was copied from; the models must be of the same version.
const COMMIT: &str = "c2e03f26442ab2e4b9e14c3919a85eede2f86d84";
/// More threads barely help a command of a few seconds, and Agents are at work on the same computer.
const MAX_THREADS: usize = 4;
const RATE: u32 = tinyasr::SAMPLE_RATE;

const HOT_WORDS: [&str; 26] = [
    "VibeBuddy", "Claude Code", "Claude", "Codex", "Cursor", "Gemini", "GitHub Actions", "GitHub", "README", "PR", "CI", "API", "token", "daemon",
    "log", "error", "bug", "commit", "push", "merge", "main", "branch", "unit test", "function", "Rust", "Swift",
];
/// Hot words are a preference, and each one more is one more to mishear: only so many project names are added.
const MAX_PROJECTS: usize = 20;

struct ModelFile {
    /// Its name in tinyasr's `models/`, without `.gz`, and here.
    name: &'static str,
    /// Of the `.gz`, in bytes.
    size: u64,
    /// Of the `.gz`.
    sha256: &'static str,
}

const CHINESE: ModelFile = ModelFile { name: "zh.tzf", size: 37_248_441, sha256: "5c381dab6ed388ac485c957835e3fe0d67edaebf00c98163b0666dabab478eea" };
const ENGLISH: ModelFile = ModelFile { name: "en-ru-uk.tzf", size: 33_400_935, sha256: "5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53" };
const LANGUAGE: ModelFile = ModelFile { name: "tinylid.bin", size: 3_878_012, sha256: "3c5a84e8ef21c8245f07a9fe1f3ea2c0bf1366b2a2db7ecc26668d491ecf8e79" };
const VAD: ModelFile = ModelFile { name: "silero_vad.onnx", size: 1_936_861, sha256: "4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13" };

pub fn enabled_by_env() -> bool {
    std::env::var(ENABLE_VARIABLE).is_ok_and(|value| value == "1")
}

pub fn models_dir() -> Option<PathBuf> {
    model_files::dir(&format!("tinyasr-{}", &COMMIT[..12]))
}

/// The projects Agents worked in lately, as their root directories.
pub type Projects = Box<dyn Fn() -> Vec<PathBuf> + Send + Sync>;

pub struct LocalRecognizer {
    dir: PathBuf,
    base_url: String,
    projects: Projects,
    /// Held while the models load, so a failed load is tried again by the next command.
    loading: Mutex<()>,
    chinese: OnceLock<Chinese>,
    english: OnceLock<tinyasr::Models>,
}

/// What every command needs: the language identifier and the Chinese model.
struct Chinese {
    models: tinyasr::Models,
    language: tinyasr::lid::Model,
}

/// The recognizer, with its models loading (and the first time downloading) in the background.
pub fn start(dir: PathBuf, projects: Projects) -> Arc<dyn Recognizer> {
    let local = Arc::new(LocalRecognizer::new(dir, projects));
    let loader = local.clone();
    std::thread::spawn(move || {
        if let Err(error) = loader.chinese() {
            warn!(%error, "speech recognition on this computer isn't ready; the next voice command tries again");
        }
    });
    local
}

/// Prints what is heard in each WAV file: `vibebuddyd transcribe`.
pub fn transcribe_files(files: &[PathBuf]) -> Result<(), String> {
    if files.is_empty() {
        return Err("usage: vibebuddyd transcribe <16-bit WAV>...".to_owned());
    }
    let local = LocalRecognizer::new(models_dir().ok_or("no state directory for the models")?, Box::new(Vec::new));
    eprintln!("loading the models (the first time, downloading about 43 MB)");
    local.chinese()?;
    for file in files {
        let wav = std::fs::read(file).map_err(|error| format!("{}: {error}", file.display()))?;
        let started = Instant::now();
        let heard = local.recognize(&wav).map_err(|error| format!("{}: {}", file.display(), error.message))?;
        println!("{}\t{}\t{} ms\t{}", file.display(), heard.language.unwrap_or_default(), started.elapsed().as_millis(), heard.text);
    }
    Ok(())
}

impl LocalRecognizer {
    fn new(dir: PathBuf, projects: Projects) -> Self {
        let base_url = format!("https://raw.githubusercontent.com/dkaraush/tinyasr/{COMMIT}/models");
        Self { dir, base_url, projects, loading: Mutex::new(()), chinese: OnceLock::new(), english: OnceLock::new() }
    }

    fn chinese(&self) -> Result<&Chinese, String> {
        if let Some(ready) = self.chinese.get() {
            return Ok(ready);
        }
        let _loading = self.lock();
        if let Some(ready) = self.chinese.get() {
            return Ok(ready);
        }
        let started = Instant::now();
        let vad = read(&self.file(&VAD)?)?;
        let mut language = tinyasr::lid::Model::from_bytes(&read(&self.file(&LANGUAGE)?)?).map_err(|error| format!("{}: {error}", LANGUAGE.name))?;
        language.set_vad(&vad).map_err(|error| format!("{}: {error}", VAD.name))?;
        let models = self.load(&CHINESE)?;
        info!(ms = started.elapsed().as_millis() as u64, "speech recognition on this computer is ready");
        Ok(self.chinese.get_or_init(|| Chinese { models, language }))
    }

    fn english(&self) -> Result<&tinyasr::Models, String> {
        if let Some(ready) = self.english.get() {
            return Ok(ready);
        }
        let _loading = self.lock();
        if let Some(ready) = self.english.get() {
            return Ok(ready);
        }
        let models = self.load(&ENGLISH)?;
        Ok(self.english.get_or_init(|| models))
    }

    fn lock(&self) -> MutexGuard<'_, ()> {
        self.loading.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn load(&self, model: &ModelFile) -> Result<tinyasr::Models, String> {
        let mut models = tinyasr::Models::load_file(self.file(model)?, self.file(&VAD)?).map_err(|error| format!("{}: {error}", model.name))?;
        models.set_threads(std::thread::available_parallelism().map_or(1, |count| count.get().min(MAX_THREADS)));
        Ok(models)
    }

    /// The model on disk, downloaded if it isn't there yet. It appears under its name only once checked and complete.
    fn file(&self, model: &ModelFile) -> Result<PathBuf, String> {
        let path = self.dir.join(model.name);
        if path.is_file() {
            return Ok(path);
        }
        let url = format!("{}/{}.gz", self.base_url, model.name);
        info!(%url, "downloading a speech recognition model");
        let packed = self.dir.join(format!("{}.{}.gz", model.name, std::process::id()));
        model_files::download(&Download { url: &url, size: model.size, sha256: model.sha256 }, &packed, &mut |_| {})?;
        let partial = model_files::partial(&path);
        let unpacked = std::fs::File::open(&packed)
            .and_then(|file| std::io::copy(&mut flate2::read::GzDecoder::new(file), &mut std::fs::File::create(&partial)?))
            .and_then(|_| std::fs::rename(&partial, &path));
        let _ = std::fs::remove_file(&packed);
        if let Err(error) = unpacked {
            let _ = std::fs::remove_file(&partial);
            return Err(format!("{}: {error}", path.display()));
        }
        Ok(path)
    }
}

impl Recognizer for LocalRecognizer {
    fn recognize(&self, wav: &[u8]) -> Result<Transcript, RecognitionError> {
        let (samples, rate) = parse_wav(wav)?;
        // The user isn't left holding on through a download.
        if self.chinese.get().is_none() && matches!(self.loading.try_lock(), Err(std::sync::TryLockError::WouldBlock)) {
            return Err("Speech recognition is still loading. Try again soon.".to_owned().into());
        }
        let audio = resample(&samples, rate);
        let chinese = self.chinese()?;
        // Nothing said: the language identifier finds no speech.
        let Some((language, _)) = chinese.language.detect(&audio, &["zh", "en"]) else { return Ok(Transcript::default()) };
        let models = if language == "en" { self.english()? } else { &chinese.models };
        let projects: Vec<String> = (self.projects)().iter().filter_map(|root| project_name(root)).take(MAX_PROJECTS).collect();
        let hot_words: Vec<&str> = HOT_WORDS.into_iter().chain(projects.iter().map(String::as_str)).collect();
        let mut transcription = tinyasr::Transcription::new(models, &language, tinyasr::DEFAULT_BEAM)?;
        transcription.set_context_phrases(&hot_words, tinyasr::DEFAULT_CONTEXT_SCORE);
        transcription.push(&audio);
        transcription.finish();
        let words: Vec<tinyasr::Word> = transcription.flatten().collect();
        Ok(Transcript { text: text(&words), language: Some(language) })
    }
}

/// A project's name as people say it: the words of `vibe-buddy`, not its hyphen.
fn project_name(root: &Path) -> Option<String> {
    let name = root.file_name()?.to_str()?.replace(['-', '_', '.'], " ");
    let name = name.trim();
    (name.chars().count() > 2).then(|| name.to_owned())
}

fn text(words: &[tinyasr::Word]) -> String {
    let mut text = String::new();
    for word in words {
        if !word.join && !text.is_empty() {
            text.push(' ');
        }
        text.push_str(&word.text);
    }
    text.trim().to_owned()
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))
}

/// The first channel of a 16-bit PCM WAV file, from -1 to 1, and its rate.
fn parse_wav(file: &[u8]) -> Result<(Vec<f32>, u32), String> {
    if file.len() < 12 || &file[..4] != b"RIFF" || &file[8..12] != b"WAVE" {
        return Err("not a WAV file".to_owned());
    }
    let (mut at, mut format) = (12, None);
    while at + 8 <= file.len() {
        let size = u32::from_le_bytes([file[at + 4], file[at + 5], file[at + 6], file[at + 7]]) as usize;
        let body = &file[at + 8..(at + 8).saturating_add(size).min(file.len())];
        match &file[at..at + 4] {
            b"fmt " if body.len() >= 16 => {
                let channels = u16::from_le_bytes([body[2], body[3]]) as usize;
                let rate = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
                if u16::from_le_bytes([body[14], body[15]]) != 16 || channels == 0 || !(8_000..=96_000).contains(&rate) {
                    return Err("only 16-bit PCM WAV files are supported".to_owned());
                }
                format = Some((channels, rate));
            }
            b"data" => {
                let (channels, rate) = format.ok_or("the WAV file has no format before its data")?;
                let samples = body.chunks_exact(2 * channels).map(|frame| f32::from(i16::from_le_bytes([frame[0], frame[1]])) / 32768.0).collect();
                return Ok((samples, rate));
            }
            _ => {}
        }
        at = at.saturating_add(8 + size + size % 2);
    }
    Err("the WAV file has no data".to_owned())
}

/// To 16 kHz (the box records at 24 kHz), through a windowed-sinc low-pass so nothing above 8 kHz folds back.
fn resample(samples: &[f32], rate: u32) -> Vec<f32> {
    if rate == RATE {
        return samples.to_vec();
    }
    const LOBES: f64 = 16.0;
    let step = f64::from(rate) / f64::from(RATE);
    // Relative to the input's rate; a little under half the lower rate, for the filter's slope.
    let cutoff = 0.95 * (1.0 / step).min(1.0);
    let reach = LOBES / cutoff;
    let count = (samples.len() as f64 / step) as usize;
    (0..count)
        .map(|out| {
            let center = out as f64 * step;
            let first = (center - reach).ceil().max(0.0) as usize;
            let last = ((center + reach).floor() as usize).min(samples.len() - 1);
            (first..=last)
                .map(|index| {
                    let offset = index as f64 - center;
                    let x = std::f64::consts::PI * offset * cutoff;
                    let sinc = if x.abs() < 1e-9 { 1.0 } else { x.sin() / x };
                    let window = 0.5 + 0.5 * (std::f64::consts::PI * offset / reach).cos();
                    f64::from(samples[index]) * sinc * window * cutoff
                })
                .sum::<f64>() as f32
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hertz: f64, rate: u32) -> Vec<i16> {
        (0..rate).map(|n| ((std::f64::consts::TAU * hertz * f64::from(n) / f64::from(rate)).sin() * 16384.0) as i16).collect()
    }

    fn loudness(samples: &[f32]) -> f32 {
        let middle = &samples[samples.len() / 4..samples.len() * 3 / 4];
        (middle.iter().map(|sample| sample * sample).sum::<f32>() / middle.len() as f32).sqrt()
    }

    #[test]
    fn a_recording_from_the_box_is_brought_to_16_khz_without_folding() {
        let (samples, rate) = parse_wav(&crate::voice::wav(&tone(1_000.0, 24_000))).unwrap();
        assert_eq!((samples.len(), rate), (24_000, 24_000));
        let kept = resample(&samples, rate);
        assert_eq!(kept.len(), 16_000);
        assert!((loudness(&kept) - 0.3536).abs() < 0.005, "{}", loudness(&kept));
        let above: Vec<f32> = tone(10_000.0, 24_000).iter().map(|sample| f32::from(*sample) / 32768.0).collect();
        assert!(loudness(&resample(&above, 24_000)) < 0.002, "10 kHz would fold to 6 kHz");
        assert!(resample(&[], 24_000).is_empty());
    }

    #[test]
    fn files_that_are_not_16_bit_wav_are_refused() {
        for file in [&b""[..], b"RIFF", b"RIFF\0\0\0\0WAVE", b"RIFF\0\0\0\0WAVEdata\xff\xff\xff\xff\0\0"] {
            assert!(parse_wav(file).is_err(), "{file:?}");
        }
        let mut eight_bit = crate::voice::wav(&[0; 4]);
        eight_bit[34] = 8;
        assert!(parse_wav(&eight_bit).is_err());
    }

    #[test]
    fn a_model_is_used_only_when_its_sha256_is_right() {
        let base = model_files::tests::serve(b"not the model");
        let dir = crate::voice_keys::tests::scratch("local-speech");
        let local = LocalRecognizer { base_url: base, ..LocalRecognizer::new(dir.clone(), Box::new(Vec::new)) };
        let error = local.recognize(&crate::voice::wav(&[0; 2400])).unwrap_err();
        assert!(error.reason == "unavailable" && error.message.contains("sha256"), "{error}");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "nothing is left behind");
        let _ = std::fs::remove_dir_all(&dir);
        let _loading = local.loading.lock().unwrap();
        assert!(local.recognize(&crate::voice::wav(&[0; 2400])).unwrap_err().message.contains("still loading"));
    }

    #[test]
    fn projects_are_hot_words_by_the_name_people_say() {
        assert_eq!(project_name(Path::new("/Users/me/vibe-buddy")).as_deref(), Some("vibe buddy"));
        assert_eq!(project_name(Path::new("/Users/me/a")), None);
        assert_eq!(project_name(Path::new("/")), None);
    }

    #[test]
    fn chinese_joins_and_english_is_spaced() {
        let word = |text: &str, join| tinyasr::Word { text: text.to_owned(), start: 0.0, end: 0.0, join };
        assert_eq!(text(&[word("让", false), word("Codex", false), word("来", false), word("看", true)]), "让 Codex 来看");
    }
}
