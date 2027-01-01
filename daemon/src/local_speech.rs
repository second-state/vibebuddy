//! Speech recognition on this computer, with tinyasr (daemon/vendor/tinyasr): no key, no account, and the recording
//! goes nowhere. The user picks it over the online recognizers of [`crate::speech`] in the App
//! ([`crate::recognition`]).
//!
//! The models are downloaded when it is first picked, about 77 MB, into `models/tinyasr-<commit>` in the state
//! directory: Chinese, English, the voice activity detector and the language identifier. Each is checked against its
//! sha256 before it is used. They are in memory only while it is picked.
//!
//! tinyasr recognizes in one language at a time. The Chinese model also writes the English words said inside a
//! Chinese sentence, so only a command identified as English, or one the Chinese model hears no Chinese in, goes to
//! the English model. Hot words (the Agents' names, words people say to them, and the names of the projects Agents
//! worked in lately) make it prefer those spellings.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde::Serialize;
use tokio::sync::watch;
use tracing::{info, warn};

use crate::model_files::{self, Download};
use crate::speech::{RecognitionError, Recognizer, Transcript};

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

const FILES: [&ModelFile; 4] = [&VAD, &LANGUAGE, &CHINESE, &ENGLISH];

pub fn models_dir() -> Option<PathBuf> {
    model_files::dir(&format!("tinyasr-{}", &COMMIT[..12]))
}

/// The projects Agents worked in lately, as their root directories.
pub type Projects = Box<dyn Fn() -> Vec<PathBuf> + Send + Sync>;

/// How far the models are, for the Apps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Not wanted, so not in memory; perhaps on disk.
    #[default]
    Off,
    /// Being downloaded, or loaded from disk.
    Preparing,
    Ready,
    Failed,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ModelStatus {
    pub state: State,
    /// Of the download, while there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub percent: Option<u8>,
    /// Why it failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

pub struct LocalRecognizer {
    dir: PathBuf,
    base_url: String,
    projects: Projects,
    /// The user picked it: the models are to be in memory.
    wanted: AtomicBool,
    /// Held while the models are prepared, so that is done once at a time.
    preparing: Mutex<()>,
    loaded: Mutex<Option<Arc<Loaded>>>,
    status: Mutex<ModelStatus>,
    changed: watch::Sender<()>,
}

struct Loaded {
    language: tinyasr::lid::Model,
    chinese: tinyasr::Models,
    english: tinyasr::Models,
}

impl LocalRecognizer {
    pub fn new(dir: PathBuf, projects: Projects) -> Self {
        let base_url = format!("https://raw.githubusercontent.com/dkaraush/tinyasr/{COMMIT}/models");
        Self {
            dir,
            base_url,
            projects,
            wanted: AtomicBool::new(false),
            preparing: Mutex::new(()),
            loaded: Mutex::new(None),
            status: Mutex::default(),
            changed: watch::channel(()).0,
        }
    }

    /// Its models from elsewhere.
    #[cfg(test)]
    pub fn at(self, base_url: &str) -> Self {
        Self { base_url: base_url.to_owned(), ..self }
    }

    pub fn status(&self) -> ModelStatus {
        self.status.lock().unwrap().clone()
    }

    /// Changes each time the status does.
    pub fn watch(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    /// Prepares the models in the background, also after a failure; returns at once.
    pub fn start(self: &Arc<Self>) {
        self.wanted.store(true, Ordering::SeqCst);
        if self.loaded.lock().unwrap().is_none() {
            self.set_status(ModelStatus { state: State::Preparing, ..ModelStatus::default() });
        }
        let local = self.clone();
        std::thread::spawn(move || {
            if let Err(error) = local.prepare() {
                warn!(%error, "speech recognition on this computer isn't ready");
            }
        });
    }

    /// Takes the models out of memory. A download under way is finished, for the next time.
    pub fn stop(&self) {
        self.wanted.store(false, Ordering::SeqCst);
        *self.loaded.lock().unwrap() = None;
        self.set_status(ModelStatus::default());
    }

    fn set_status(&self, status: ModelStatus) {
        let mut current = self.status.lock().unwrap();
        if *current != status {
            *current = status;
            drop(current);
            self.changed.send_replace(());
        }
    }

    /// The status of work under way, unless the user has turned it off meanwhile.
    fn report(&self, status: ModelStatus) {
        if self.wanted.load(Ordering::SeqCst) {
            self.set_status(status);
        }
    }

    /// Downloads what is missing and loads the models. Blocking.
    pub fn prepare(&self) -> Result<(), String> {
        let _one_at_a_time = self.preparing.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if self.loaded.lock().unwrap().is_some() {
            return Ok(());
        }
        self.report(ModelStatus { state: State::Preparing, ..ModelStatus::default() });
        let loaded = self.load().inspect_err(|error| self.report(ModelStatus { state: State::Failed, percent: None, problem: Some(error.clone()) }))?;
        // Under the lock, so that a stop at this moment either clears the models or is seen here.
        let mut slot = self.loaded.lock().unwrap();
        if self.wanted.load(Ordering::SeqCst) {
            *slot = Some(Arc::new(loaded));
            drop(slot);
            self.report(ModelStatus { state: State::Ready, ..ModelStatus::default() });
        }
        Ok(())
    }

    fn load(&self) -> Result<Loaded, String> {
        let missing: Vec<&ModelFile> = FILES.into_iter().filter(|model| !self.path(model).is_file()).collect();
        let total: u64 = missing.iter().map(|model| model.size).sum();
        let mut before = 0;
        for model in missing {
            self.fetch(model, &mut |so_far| {
                self.report(ModelStatus { state: State::Preparing, percent: Some(((before + so_far) * 100 / total) as u8), problem: None });
            })?;
            before += model.size;
        }
        let started = Instant::now();
        let vad = read(&self.path(&VAD))?;
        let mut language = tinyasr::lid::Model::from_bytes(&read(&self.path(&LANGUAGE))?).map_err(|error| format!("{}: {error}", LANGUAGE.name))?;
        language.set_vad(&vad).map_err(|error| format!("{}: {error}", VAD.name))?;
        let loaded = Loaded { language, chinese: self.recognizer(&CHINESE)?, english: self.recognizer(&ENGLISH)? };
        info!(ms = started.elapsed().as_millis() as u64, "speech recognition on this computer is ready");
        Ok(loaded)
    }

    fn recognizer(&self, model: &ModelFile) -> Result<tinyasr::Models, String> {
        let mut models = tinyasr::Models::load_file(self.path(model), self.path(&VAD)).map_err(|error| format!("{}: {error}", model.name))?;
        models.set_threads(std::thread::available_parallelism().map_or(1, |count| count.get().min(MAX_THREADS)));
        Ok(models)
    }

    fn path(&self, model: &ModelFile) -> PathBuf {
        self.dir.join(model.name)
    }

    /// Downloads and unpacks a model, which appears under its name only once checked and complete.
    fn fetch(&self, model: &ModelFile, progress: &mut dyn FnMut(u64)) -> Result<(), String> {
        let path = self.path(model);
        let url = format!("{}/{}.gz", self.base_url, model.name);
        info!(%url, "downloading a speech recognition model");
        let packed = self.dir.join(format!("{}.{}.gz", model.name, std::process::id()));
        model_files::download(&Download { url: &url, size: model.size, sha256: model.sha256 }, &packed, progress)?;
        let partial = model_files::partial(&path);
        let unpacked = std::fs::File::open(&packed)
            .and_then(|file| std::io::copy(&mut flate2::read::GzDecoder::new(file), &mut std::fs::File::create(&partial)?))
            .and_then(|_| std::fs::rename(&partial, &path));
        let _ = std::fs::remove_file(&packed);
        if let Err(error) = unpacked {
            let _ = std::fs::remove_file(&partial);
            return Err(format!("{}: {error}", path.display()));
        }
        Ok(())
    }
}

impl Recognizer for LocalRecognizer {
    fn recognize(&self, wav: &[u8]) -> Result<Transcript, RecognitionError> {
        let Some(loaded) = self.loaded.lock().unwrap().clone() else {
            return Err("Speech recognition on the computer isn't ready.".to_owned().into());
        };
        let (samples, rate) = parse_wav(wav)?;
        let audio = audible(without_hum(resample(&samples, rate)));
        // Nothing said: the language identifier finds no speech.
        let Some((language, _)) = loaded.language.detect(&audio, &["zh", "en"]) else { return Ok(Transcript::default()) };
        let projects: Vec<String> = (self.projects)().iter().filter_map(|root| project_name(root)).take(MAX_PROJECTS).collect();
        let hot_words: Vec<&str> = HOT_WORDS.into_iter().chain(projects.iter().map(String::as_str)).collect();
        if language != "en" {
            let heard = hear(&loaded.chinese, &language, &audio, &hot_words)?;
            if has_chinese(&heard) {
                return Ok(Transcript { text: heard, language: Some(language) });
            }
            // Accented English, which the language identifier takes for Chinese: the English model hears it better.
            let english = hear(&loaded.english, "en", &audio, &hot_words)?;
            if english.is_empty() {
                return Ok(Transcript { text: heard, language: Some(language) });
            }
            return Ok(Transcript { text: english, language: Some("en".to_owned()) });
        }
        Ok(Transcript { text: hear(&loaded.english, "en", &audio, &hot_words)?, language: Some(language) })
    }

    /// `not_ready` until the models are loaded, so the box says so before anyone speaks.
    fn refusal(&self) -> Option<&'static str> {
        self.loaded.lock().unwrap().is_none().then_some("not_ready")
    }
}

fn hear(models: &tinyasr::Models, language: &str, audio: &[f32], hot_words: &[&str]) -> Result<String, String> {
    let mut transcription = tinyasr::Transcription::new(models, language, tinyasr::DEFAULT_BEAM)?;
    transcription.set_context_phrases(hot_words, tinyasr::DEFAULT_CONTEXT_SCORE);
    transcription.push(audio);
    transcription.finish();
    let words: Vec<tinyasr::Word> = transcription.flatten().collect();
    Ok(text(&words))
}

fn has_chinese(text: &str) -> bool {
    text.chars().any(|character| matches!(character, '\u{3400}'..='\u{9fff}'))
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

/// Without what is below speech: a 4th-order Butterworth high-pass at 120 Hz. The box can record mains hum 20 dB louder
/// than the voice, and then the voice activity detector finds no speech. Before [`audible`], which would otherwise
/// measure the hum.
fn without_hum(mut samples: Vec<f32>) -> Vec<f32> {
    const CUTOFF: f64 = 120.0;
    let (sin, cos) = (std::f64::consts::TAU * CUTOFF / f64::from(RATE)).sin_cos();
    // The quality of each of its two second-order sections.
    for q in [0.541_196_1, 1.306_563] {
        let alpha = sin / (2.0 * q);
        let scale = 1.0 / (1.0 + alpha);
        let (b0, b1) = ((1.0 + cos) / 2.0 * scale, -(1.0 + cos) * scale);
        let (a1, a2) = (-2.0 * cos * scale, (1.0 - alpha) * scale);
        let (mut z1, mut z2) = (0.0, 0.0);
        for sample in &mut samples {
            let x = f64::from(*sample);
            let y = b0 * x + z1;
            z1 = b1 * x - a1 * y + z2;
            z2 = b0 * x - a2 * y;
            *sample = y as f32;
        }
    }
    samples
}

/// Centred, and brought up to an ordinary level when it is quieter: the voice activity detector takes a voice below
/// about -65 dBFS for silence, also when it stands clear of the noise. Louder recordings keep their level.
fn audible(mut samples: Vec<f32>) -> Vec<f32> {
    const ORDINARY_RMS: f32 = 0.03;
    const MAX_GAIN: f32 = 300.0;
    let count = samples.len().max(1) as f32;
    let mean = samples.iter().sum::<f32>() / count;
    let rms = (samples.iter().map(|sample| (sample - mean).powi(2)).sum::<f32>() / count).sqrt();
    let gain = (ORDINARY_RMS / rms.max(f32::MIN_POSITIVE)).clamp(1.0, MAX_GAIN);
    samples.iter_mut().for_each(|sample| *sample = (*sample - mean) * gain);
    samples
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
    fn a_quiet_recording_is_brought_up_and_an_ordinary_one_kept() {
        let at = |level: f32| -> Vec<f32> { tone(300.0, RATE).iter().map(|sample| f32::from(*sample) / 32768.0 * level + 0.1).collect() };
        assert!((loudness(&audible(at(0.001))) - 0.03).abs() < 0.001, "quiet");
        assert!((loudness(&audible(at(0.5))) - 0.1768).abs() < 0.001, "ordinary, its offset gone");
        assert_eq!(audible(vec![0.0; 100]), vec![0.0; 100]);
        assert!(audible(Vec::new()).is_empty());
    }

    #[test]
    fn mains_hum_is_taken_out_and_speech_kept() {
        let at = |hertz| without_hum(tone(hertz, RATE).iter().map(|sample| f32::from(*sample) / 32768.0).collect());
        let decibels = |hertz| 20.0 * (loudness(&at(hertz)) / 0.3536).log10();
        assert!(decibels(50.0) < -30.0, "{}", decibels(50.0));
        assert!((decibels(120.0) + 3.0).abs() < 0.1, "{}", decibels(120.0));
        for hertz in [300.0, 1_000.0, 4_000.0] {
            assert!(decibels(hertz).abs() < 0.1, "{hertz} Hz: {}", decibels(hertz));
        }
        assert!(without_hum(Vec::new()).is_empty());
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
        let local = LocalRecognizer::new(dir.clone(), Box::new(Vec::new)).at(&base);
        assert_eq!((local.status(), local.refusal()), (ModelStatus::default(), Some("not_ready")));
        local.wanted.store(true, Ordering::SeqCst);
        let error = local.prepare().unwrap_err();
        assert!(error.contains("sha256"), "{error}");
        assert_eq!(local.status(), ModelStatus { state: State::Failed, percent: None, problem: Some(error) });
        assert_eq!(local.recognize(&crate::voice::wav(&[0; 2400])).unwrap_err().reason, "unavailable");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "nothing is left behind");
        // Turned off, a failure is no longer the user's concern, nor is one that comes late.
        local.stop();
        assert!(local.prepare().is_err());
        assert_eq!(local.status(), ModelStatus::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn projects_are_hot_words_by_the_name_people_say() {
        assert_eq!(project_name(Path::new("/Users/me/vibe-buddy")).as_deref(), Some("vibe buddy"));
        assert_eq!(project_name(Path::new("/Users/me/a")), None);
        assert_eq!(project_name(Path::new("/")), None);
    }

    #[test]
    fn only_a_transcript_without_chinese_is_heard_again_as_english() {
        for text in ["让 Codex 来看", "Review 一下。"] {
            assert!(has_chinese(text), "{text}");
        }
        for text in ["What is the wedger lack in Beijing today?", "No，wait。", ""] {
            assert!(!has_chinese(text), "{text}");
        }
    }

    #[test]
    fn chinese_joins_and_english_is_spaced() {
        let word = |text: &str, join| tinyasr::Word { text: text.to_owned(), start: 0.0, end: 0.0, join };
        assert_eq!(text(&[word("让", false), word("Codex", false), word("来", false), word("看", true)]), "让 Codex 来看");
    }
}
