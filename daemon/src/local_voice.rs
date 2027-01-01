//! Voices made on this computer: no key, no account, and the text of a reply goes nowhere. The user turns them on over
//! the Character's voice in the App ([`crate::reply_voice`]).
//!
//! The model is mili-tts (Mandarin, English and both in one sentence), run on the CPU by its own Rust libraries in this
//! process. Its voices are its own, so with it on, Characters don't sound like themselves; it speaks replies only, not
//! a Character's recorded lines.
//!
//! The model is downloaded when it is first turned on, about 7 MB with all its voices, into `models/` in the state
//! directory ([`crate::model_files`]). It is in memory only while it is on.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use mili_web::Mili;
use mp3lame_encoder::{Bitrate, Builder, Encoder, FlushGap, Mode, MonoPcm, Quality};
use serde::Serialize;
use tokio::sync::watch;
use tracing::{info, warn};

use crate::model_files::{self, Download};
use crate::synthesis;

/// Its directory under `models/`.
const MODEL: &str = "mili-tts-0.3.1";
/// The commit of the model's repository the files are from. The libraries in Cargo.toml are of a later release that
/// runs the same files.
const FILES_URL: &str = "https://huggingface.co/kevinzhow/mili-tts/resolve/0ec52ade9702862e980d4bb3e08169532c56e899";

struct ModelFile {
    /// In the model's repository.
    path: &'static str,
    size: u64,
    sha256: &'static str,
}

/// Picks the readings of characters with several, and the pauses.
const READINGS: ModelFile = ModelFile { path: "mili-yomi-zh/mili-yomi-zh-q4_1.gguf", size: 1_969_088, sha256: "fe32d8f5f578ffae197ff47a2e3851adc4b15ceafe1a2394245f40fe69d10a7d" };
/// What the voices share.
const TRUNK: ModelFile = ModelFile {
    path: "mili-tts-zh-en/mili-tts-zh-en-v0.3.0-trunk-pn1p0-q8_0.gguf",
    size: 5_067_648,
    sha256: "7d906c8c849f80d1bec8a5b61e368c3bcbd0ac3d2d1cdcf8dfcf5fe550d3b5a6",
};
/// By name, the default first: two women and a man.
const VOICES: [(&str, ModelFile); 3] = [
    ("suqing", ModelFile {
        path: "mili-tts-zh-en/mili-tts-zh-en-v0.3.0-suqing-pn1p0-q8_0.film.gguf",
        size: 128_992,
        sha256: "0bda8bbb64a0ef5a8d24eca13f08332145273f5da3faa57625a42e9263547c08",
    }),
    ("linxi", ModelFile {
        path: "mili-tts-zh-en/mili-tts-zh-en-v0.3.0-linxi-pn1p0-q8_0.film.gguf",
        size: 128_992,
        sha256: "7165b0314f631c36df56e6b89367e212087c939e13638d444d749d0fd1bae85b",
    }),
    ("luchuan", ModelFile {
        path: "mili-tts-zh-en/mili-tts-zh-en-v0.3.0-luchuan-pn1p0-q8_0.film.gguf",
        size: 128_992,
        sha256: "6e58988e787758a763e47332b47d80ca2c78d8492eabbaed4d6e4835bc118df6",
    }),
];

/// What the box plays (docs/protocol.md).
const RATE: u32 = 24_000;
/// A sentence longer than this, in UTF-16 code units, is cut at a pause, so its start isn't waited for too long.
const MAX_SENTENCE: usize = 120;

/// -1 dBFS, the peak Characters' recorded lines are brought to (tools/make-character.sh).
const PEAK: f32 = 0.89;
/// The most a quiet model is turned up, so that near silence isn't made into noise.
const MAX_GAIN: f32 = 10.0;

/// A loaded model.
trait Engine: Send + Sync {
    /// Of the samples it makes, in Hz.
    fn rate(&self) -> u32;
    /// One sentence in a voice, an index into [`VOICES`], as mono samples from -1 to 1; none when it has no sounds for
    /// the text.
    fn say(&self, sentence: &str, voice: usize) -> Result<Vec<f32>, String>;
}

/// Words of a developer's that the model reads wrong, with the sounds they have (ARPAbet).
const WORDS: &str = "\
README R IY1 D M IY0
src S AO1 R S
stdout S T AE1 N D ER0 D AW1 T
stderr S T AE1 N D ER0 D EH1 R ER0
sudo S UW1 D UW0
async EY1 S IH0 NG K
kubectl K Y UW1 B K AH0 N T R OW1 L
";

/// Has every voice loaded, in the order of [`VOICES`].
struct MiliTts(Mili);

impl Engine for MiliTts {
    fn rate(&self) -> u32 {
        self.0.sample_rate()
    }

    fn say(&self, sentence: &str, voice: usize) -> Result<Vec<f32>, String> {
        let mut samples = Vec::new();
        for part in self.0.read_bilingual(&spelled(sentence)) {
            samples.extend(self.0.synthesize_with_adapter(&part.symbols, &part.tones, voice, part.default_speed, 0.0, 0)?.audio());
        }
        Ok(samples)
    }
}

/// `sentence` with the dots inside its words written so that the model reads them: beside Chinese it ends a sentence at
/// the dot of `README.md` or `0.6.9`, and in English it says an ending such as `rs` as a word instead of its letters.
fn spelled(sentence: &str) -> String {
    let chinese = sentence.chars().any(|character| matches!(character, '\u{3400}'..='\u{9fff}' | '\u{20000}'..='\u{3ffff}'));
    let in_word = |character: char| character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-');
    let mut out = String::new();
    for word in sentence.split_inclusive(|character| !in_word(character)).flat_map(|piece| {
        let end = piece.trim_end_matches(|character| !in_word(character)).len();
        [&piece[..end], &piece[end..]]
    }) {
        let (body, stop) = word.split_at(word.trim_end_matches('.').len());
        let is_version = body.split('.').count() > 2 && body.split('.').all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()));
        match body.rsplit_once('.') {
            Some(_) if is_version && chinese => out.push_str(&body.replace('.', "点")),
            Some((name, ending)) if !name.is_empty() && ending.bytes().all(|byte| byte.is_ascii_alphabetic()) => {
                let dot = if chinese { "点" } else { " dot " };
                out.push_str(&name.replace('.', dot));
                out.push_str(dot);
                let letters = ending.len() <= 3 && !ending.contains(['a', 'e', 'i', 'o', 'u']);
                out.push_str(&if letters { apart(ending) } else { ending.to_owned() });
            }
            _ if is_letters(body) => out.push_str(&apart(body)),
            _ => out.push_str(body),
        }
        out.push_str(stop);
    }
    out
}

/// Whether `word` is said letter by letter, like `npm` or `PR`: it has no vowel, and isn't a unit or a word with its own
/// sounds.
fn is_letters(word: &str) -> bool {
    let shortest = if word.bytes().all(|byte| byte.is_ascii_uppercase()) { 2 } else { 3 };
    (shortest..=5).contains(&word.len())
        && word.bytes().all(|byte| byte.is_ascii_alphabetic() && !b"aeiouy".contains(&byte.to_ascii_lowercase()))
        && !["KB", "MB", "GB", "TB", "src", "hmm", "nth"].contains(&word)
}

/// The letters of `word` with spaces between them: run together, the model swallows some.
fn apart(word: &str) -> String {
    word.to_uppercase().chars().map(String::from).collect::<Vec<_>>().join(" ")
}

/// The voices' names, the default first.
pub fn voices() -> impl Iterator<Item = &'static str> {
    VOICES.iter().map(|(name, _)| *name)
}

/// How far the model is, for the Apps.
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

pub struct LocalVoice {
    dir: PathBuf,
    base_url: String,
    /// The user turned it on: the model is to be in memory.
    wanted: AtomicBool,
    /// Held while the model is prepared, so that is done once at a time.
    preparing: Mutex<()>,
    engine: Mutex<Option<Arc<dyn Engine>>>,
    status: Mutex<ModelStatus>,
    changed: watch::Sender<()>,
}

impl LocalVoice {
    /// None without a state directory to keep the model in.
    pub fn new() -> Option<Self> {
        Some(Self::in_dir(model_files::dir(MODEL)?, FILES_URL))
    }

    pub(crate) fn in_dir(dir: PathBuf, base_url: &str) -> Self {
        Self {
            dir,
            base_url: base_url.to_owned(),
            wanted: AtomicBool::new(false),
            preparing: Mutex::new(()),
            engine: Mutex::new(None),
            status: Mutex::default(),
            changed: watch::channel(()).0,
        }
    }

    pub fn status(&self) -> ModelStatus {
        self.status.lock().unwrap().clone()
    }

    /// Changes each time the status does.
    pub fn watch(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    /// Prepares the model in the background, also after a failure; returns at once.
    pub fn start(self: &Arc<Self>) {
        self.wanted.store(true, Ordering::SeqCst);
        if self.ready() {
            return;
        }
        self.set_status(ModelStatus { state: State::Preparing, ..ModelStatus::default() });
        let voice = self.clone();
        std::thread::spawn(move || {
            if let Err(error) = voice.prepare() {
                warn!(%error, "the voice on this computer isn't ready");
            }
        });
    }

    /// Takes the model out of memory. A download under way is finished, for the next time.
    pub fn stop(&self) {
        self.wanted.store(false, Ordering::SeqCst);
        *self.engine.lock().unwrap() = None;
        self.set_status(ModelStatus::default());
    }

    pub fn ready(&self) -> bool {
        self.engine.lock().unwrap().is_some()
    }

    /// Speaks `text` in `voice`, as [`synthesis::Synthesizer::synthesize`] does; an error until the model is ready.
    pub fn speak(&self, text: &str, voice: &str, on_audio: &mut dyn FnMut(&[u8]) -> bool) -> Result<(), String> {
        let engine = self.engine.lock().unwrap().clone().ok_or("the voice on this computer isn't ready")?;
        let voice = voices().position(|known| known == voice).ok_or("no such voice")?;
        speak(&*engine, text, voice, on_audio)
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

    /// Downloads what is missing and loads the model. Blocking.
    fn prepare(&self) -> Result<(), String> {
        let _one_at_a_time = self.preparing.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if self.ready() {
            return Ok(());
        }
        self.report(ModelStatus { state: State::Preparing, ..ModelStatus::default() });
        let engine = self.load().inspect_err(|error| self.report(ModelStatus { state: State::Failed, percent: None, problem: Some(error.clone()) }))?;
        // Under the lock, so that a stop at this moment either clears the model or is seen here.
        let mut slot = self.engine.lock().unwrap();
        if self.wanted.load(Ordering::SeqCst) {
            *slot = Some(Arc::new(engine));
            drop(slot);
            self.report(ModelStatus { state: State::Ready, ..ModelStatus::default() });
        }
        Ok(())
    }

    fn load(&self) -> Result<MiliTts, String> {
        let files: Vec<&ModelFile> = [&READINGS, &TRUNK].into_iter().chain(VOICES.iter().map(|(_, file)| file)).collect();
        let missing: Vec<&ModelFile> = files.iter().copied().filter(|file| !self.path(file).is_file()).collect();
        let total: u64 = missing.iter().map(|file| file.size).sum();
        let mut before = 0;
        for file in missing {
            let url = format!("{}/{}", self.base_url, file.path);
            info!(%url, bytes = file.size, "downloading the voice on this computer");
            model_files::download(&Download { url: &url, size: file.size, sha256: file.sha256 }, &self.path(file), &mut |so_far| {
                self.report(ModelStatus { state: State::Preparing, percent: Some(((before + so_far) * 100 / total) as u8), problem: None });
            })?;
            before += file.size;
        }
        let started = Instant::now();
        // The library borrows the weights for good, so they are read once, however often this is turned on and off.
        static WEIGHTS: OnceLock<Vec<Vec<u8>>> = OnceLock::new();
        let weights = match WEIGHTS.get() {
            Some(weights) => weights,
            None => {
                let weights = files[1..].iter().map(|file| read(&self.path(file))).collect::<Result<_, _>>()?;
                WEIGHTS.get_or_init(|| weights)
            }
        };
        let mut mili = Mili::new();
        mili.set_user_dict_en_str(WORDS)?;
        mili.load_yomi_bytes(&read(&self.path(&READINGS))?)?;
        mili.load_trunk_static(&weights[0])?;
        for voice in &weights[1..] {
            mili.load_adapter_static(voice)?;
        }
        info!(model = MODEL, ms = started.elapsed().as_millis() as u64, "the voice on this computer is ready");
        Ok(MiliTts(mili))
    }

    fn path(&self, file: &ModelFile) -> PathBuf {
        self.dir.join(file.path.rsplit('/').next().unwrap_or(file.path))
    }
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))
}

/// One sentence after another, so the first is heard while the next is made.
fn speak(engine: &dyn Engine, text: &str, voice: usize, on_audio: &mut dyn FnMut(&[u8]) -> bool) -> Result<(), String> {
    let mut mp3 = Mp3::new(engine.rate())?;
    let mut gain = None;
    for sentence in sentences(text) {
        let mut samples = engine.say(sentence, voice)?;
        if samples.is_empty() {
            continue;
        }
        // Models are quieter than the Characters' lines. The first sentence sets the gain, so that sentences keep
        // their loudness to each other; it only comes down, where a later one would clip.
        let peak = samples.iter().fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
        let by = *gain.insert((PEAK / peak).min(gain.unwrap_or(MAX_GAIN)));
        samples.iter_mut().for_each(|sample| *sample *= by);
        let encoded = mp3.encode(&samples)?;
        if !encoded.is_empty() && !on_audio(encoded) {
            return Ok(());
        }
    }
    if gain.is_none() {
        return Err("the model made no sound of the text".to_owned());
    }
    on_audio(mp3.finish()?);
    Ok(())
}

/// `text` a sentence at a time. A full stop inside a word, as in `README.md` or `3.5`, ends nothing.
fn sentences(text: &str) -> Vec<&str> {
    let mut pieces = Vec::new();
    let mut start = 0;
    let mut characters = text.char_indices().peekable();
    while let Some((at, character)) = characters.next() {
        let next = characters.peek().map(|(_, next)| *next);
        let ends = match character {
            '。' | '！' | '？' | '\n' => true,
            '.' | '!' | '?' => next.is_none_or(char::is_whitespace),
            _ => false,
        };
        if ends {
            let end = at + character.len_utf8();
            pieces.extend(synthesis::split(&text[start..end], MAX_SENTENCE));
            start = end;
        }
    }
    pieces.extend(synthesis::split(&text[start..], MAX_SENTENCE));
    pieces
}

/// Samples from -1 to 1 at any rate, as the MP3 the box plays: MPEG-2 Layer III, 24 kHz mono, 48 kbps.
pub(crate) struct Mp3 {
    encoder: Encoder,
    buffer: Vec<u8>,
}

impl Mp3 {
    pub(crate) fn new(rate: u32) -> Result<Self, String> {
        let build = || {
            Builder::new()
                .ok_or(mp3lame_encoder::BuildError::NoMem)?
                .with_num_channels(1)?
                .with_sample_rate(rate)?
                .with_output_sample_rate(std::num::NonZeroU32::new(RATE))?
                .with_mode(Mode::Mono)?
                .with_brate(Bitrate::Kbps48)?
                .with_quality(Quality::Good)?
                .with_to_write_vbr_tag(false)?
                .build()
        };
        let encoder = build().map_err(|error| format!("starting the MP3 encoder: {error}"))?;
        Ok(Self { encoder, buffer: Vec::new() })
    }

    pub(crate) fn encode(&mut self, samples: &[f32]) -> Result<&[u8], String> {
        self.buffer.clear();
        // LAME's own bound, and room for what resampling up from 8 kHz adds.
        self.buffer.reserve(mp3lame_encoder::max_required_buffer_size(samples.len() * 3));
        self.encoder.encode_to_vec(MonoPcm(samples), &mut self.buffer).map_err(|error| format!("encoding MP3: {error}"))?;
        Ok(&self.buffer)
    }

    pub(crate) fn finish(&mut self) -> Result<&[u8], String> {
        self.buffer.clear();
        self.buffer.reserve(mp3lame_encoder::max_required_buffer_size(0));
        self.encoder.flush_to_vec::<FlushGap>(&mut self.buffer).map_err(|error| format!("encoding MP3: {error}"))?;
        Ok(&self.buffer)
    }
}

/// `vibebuddyd speak [--voice <name>] <text> <file.mp3>`: writes what the box would play, and prints how long it took.
pub fn speak_to_file(arguments: &[String]) -> Result<(), String> {
    let (voice, rest) = match arguments {
        [flag, voice, rest @ ..] if flag == "--voice" => (voice.as_str(), rest),
        rest => (VOICES[0].0, rest),
    };
    let [text, file] = rest else { return Err("usage: vibebuddyd speak [--voice suqing|linxi|luchuan] <text> <file.mp3>".to_owned()) };
    let local = LocalVoice::new().ok_or("no state directory for the model")?;
    local.wanted.store(true, Ordering::SeqCst);
    local.prepare()?;
    let started = Instant::now();
    let (mut mp3, mut first) = (Vec::new(), None);
    local.speak(text, voice, &mut |piece| {
        first.get_or_insert(started.elapsed().as_millis());
        mp3.extend_from_slice(piece);
        true
    })?;
    std::fs::write(file, &mp3).map_err(|error| format!("{file}: {error}"))?;
    // 48 kbps is 6 bytes a millisecond.
    println!("{MODEL} {voice}: first audio after {} ms, all of it after {} ms, {} ms long", first.unwrap_or_default(), started.elapsed().as_millis(), mp3.len() / 6);
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use vibebuddy_firmware_core::spoken_reply::{ReplyAudio, ReplyPlayer};

    use super::*;

    #[test]
    fn sentences_end_at_their_marks_but_not_inside_a_word() {
        assert_eq!(sentences("测试通过了。Claude 改了 README.md，版本是 3.5。要提交吗？"), ["测试通过了。", "Claude 改了 README.md，版本是 3.5。", "要提交吗？"]);
        assert_eq!(sentences("Done. Two left!"), ["Done.", "Two left!"]);
        assert_eq!(sentences("no mark"), ["no mark"]);
        assert!(sentences(" 。… ").is_empty());
        assert!(sentences(&"一直说下去，".repeat(100)).iter().all(|piece| piece.encode_utf16().count() <= MAX_SENTENCE));
    }

    /// A second of 440 Hz; none when `loud` is 0.
    fn tone(rate: u32, loud: f32) -> Vec<f32> {
        let count = if loud > 0.0 { rate } else { 0 };
        (0..count).map(|at| (at as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin() * loud).collect()
    }

    /// What the box's own player makes of it: one channel of 24 kHz samples.
    fn played(mp3: &[u8]) -> Vec<i16> {
        let mut player = ReplyPlayer::new();
        let mut seq = 0;
        for data in mp3.chunks(576) {
            player.apply(ReplyAudio::Chunk { reply: 0, seq, data: data.to_vec() });
            seq += 1;
        }
        player.apply(ReplyAudio::End { reply: 0, seq });
        let mut heard = Vec::new();
        while player.pending() {
            let mut stereo = [0; 4096];
            let filled = player.fill(&mut stereo);
            heard.extend(stereo[..filled].as_chunks::<4>().0.iter().map(|pair| i16::from_le_bytes([pair[0], pair[1]])));
        }
        heard
    }

    #[test]
    fn the_box_plays_the_mp3_whatever_rate_the_model_makes() {
        for rate in [16_000, 22_050, 24_000, 44_100] {
            let mut mp3 = Mp3::new(rate).unwrap();
            let mut encoded = mp3.encode(&tone(rate, 0.5)).unwrap().to_vec();
            encoded.extend_from_slice(mp3.finish().unwrap());
            let heard = played(&encoded);
            assert!((24_000..27_500).contains(&heard.len()), "{rate} Hz: {} samples", heard.len());
            let rising = heard[6_000..18_000].windows(2).filter(|pair| pair[0] < 0 && pair[1] >= 0).count();
            assert!((218..=222).contains(&rising), "{rate} Hz: {rising} cycles in half a second of 440 Hz");
            let peak = heard[6_000..18_000].iter().map(|sample| sample.unsigned_abs()).max().unwrap();
            assert!((14_000..19_000).contains(&peak), "{rate} Hz: peak {peak} of a tone at half scale");
        }
    }

    /// A hum in place of the model, louder in the second voice; no sound for a sentence that starts with `?`.
    struct Hum;
    impl Engine for Hum {
        fn rate(&self) -> u32 {
            24_000
        }
        fn say(&self, sentence: &str, voice: usize) -> Result<Vec<f32>, String> {
            let loud = if sentence == "LOUD." || voice == 1 { 0.4 } else { 0.2 };
            Ok(tone(24_000, if sentence.starts_with('?') { 0.0 } else { loud }))
        }
    }

    /// As if the model had been downloaded and loaded.
    pub(crate) fn make_ready(local: &LocalVoice) {
        *local.engine.lock().unwrap() = Some(Arc::new(Hum));
        local.set_status(ModelStatus { state: State::Ready, ..ModelStatus::default() });
    }

    #[test]
    fn it_speaks_sentence_by_sentence_at_one_loudness_and_passes_over_what_it_cant_say() {
        let local = LocalVoice::in_dir(PathBuf::from("nowhere"), "http://127.0.0.1:9");
        assert!(local.speak("One.", "suqing", &mut |_| true).is_err(), "not ready");
        make_ready(&local);
        let mut pieces = 0;
        local.speak("One. ?two. Three.", "suqing", &mut |_| { pieces += 1; true }).unwrap();
        assert_eq!(pieces, 3, "two sentences and the end");
        let mut mp3 = Vec::new();
        local.speak("Quiet. LOUD.", "suqing", &mut |piece| { mp3.extend_from_slice(piece); true }).unwrap();
        let heard = played(&mp3);
        let peak = |range: std::ops::Range<usize>| heard[range].iter().map(|sample| sample.unsigned_abs()).max().unwrap();
        assert!((26_000..32_000).contains(&peak(6_000..18_000)), "turned up: {}", peak(6_000..18_000));
        assert!(peak(30_000..42_000) < 32_700, "not clipped: {}", peak(30_000..42_000));
        pieces = 0;
        local.speak("One. Two.", "suqing", &mut |_| { pieces += 1; false }).unwrap();
        assert_eq!(pieces, 1, "stopped");
        assert!(local.speak("?what.", "suqing", &mut |_| true).is_err(), "no sound at all");
        assert!(local.speak("One.", "mei", &mut |_| true).is_err(), "not one of its voices");
        local.stop();
        assert!(!local.ready() && local.status() == ModelStatus::default());
    }

    #[test]
    fn a_failed_download_says_why_and_can_be_tried_again() {
        let dir = crate::voice_keys::tests::scratch("local-voice");
        let local = Arc::new(LocalVoice::in_dir(dir.clone(), "http://127.0.0.1:9"));
        for _ in 0..2 {
            local.start();
            let started = Instant::now();
            while local.status().state == State::Preparing && started.elapsed().as_secs() < 10 {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let status = local.status();
            assert_eq!(status.state, State::Failed);
            assert!(status.problem.unwrap().contains("mili-yomi-zh"));
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dots_inside_words_are_written_as_they_are_said() {
        assert_eq!(spelled("改了 README.md，正在等你。"), "改了 README点M D，正在等你。");
        assert_eq!(spelled("版本 0.6.9 发布了，快了 3.5 倍。"), "版本 0点6点9 发布了，快了 3.5 倍。");
        assert_eq!(spelled("打开 example.com 看看 a.b.rs。"), "打开 example点com 看看 a点b点R S。");
        assert_eq!(spelled("v0.3.0 和 GPT-5.2"), "v0.3.0 和 GPT-5.2");
        assert_eq!(spelled("Codex changed main.rs and v0.6.9. Done..."), "Codex changed main dot R S and v0.6.9. Done...");
        assert_eq!(spelled("PR 等 CI，运行 npm install，用了 2 GB。"), "P R 等 CI，运行 N P M install，用了 2 GB。");
        assert_eq!(spelled("Look at src, the HTML and why. Mr Smith, ssh."), "Look at src, the H T M L and why. Mr Smith, S S H.");
        assert_eq!(spelled("。.a 😀 .gitignore"), "。.a 😀 .gitignore");
    }

    #[test]
    fn the_words_with_their_own_sounds_are_valid() {
        assert_eq!(Mili::new().set_user_dict_en_str(WORDS), Ok(WORDS.lines().count()));
    }

    /// Run by hand with `-- --ignored`: downloads 7 MB the first time.
    #[test]
    #[ignore = "uses the network and the state directory"]
    fn the_real_model_speaks_chinese_english_and_both_and_minds_no_symbol() {
        let local = LocalVoice::new().unwrap();
        local.wanted.store(true, Ordering::SeqCst);
        local.prepare().unwrap();
        local.stop();
        local.wanted.store(true, Ordering::SeqCst);
        local.prepare().unwrap();
        for text in ["要提交吗？", "Two agents are working.", "把 `cache` 和 timeout_ms 调到 3.5，见 https://a.b/c?d=1 😀", "~/src/main.rs:42 → «ok» 한국어 ひらがな", "A", "1"] {
            for voice in voices() {
                let mut bytes = 0;
                local.speak(text, voice, &mut |piece| { bytes += piece.len(); true }).unwrap_or_else(|error| panic!("{voice}, {text}: {error}"));
                assert!(bytes > 1000, "{voice}, {text}: {bytes} bytes");
            }
        }
    }
}
