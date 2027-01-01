//! Spoken replies in one of Qwen's own voices, with the user's own key for Alibaba Cloud Model Studio (ADR-0032).
//!
//! `POST /api/v1/services/audio/tts/SpeechSynthesizer` with `X-DashScope-SSE: enable` answers server-sent events:
//! each `output.audio.data` is a piece of audio as base64, and the last has `output.finish_reason` `stop`. It isn't
//! OpenAI's API, so a speech server of the user's own (ADR-0029) can't be it. The audio is asked for as bare 24 kHz
//! PCM, which has no header to come again with each sentence, and [`crate::reply_audio`] makes the box's MP3 of it.

use std::io::{BufRead, BufReader, Read};
use std::sync::Arc;

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::synthesis::{split, Synthesizer, MAX_TEXT, TIMEOUT};
use crate::voice_keys::VoiceKeys;

const PATH: &str = "/api/v1/services/audio/tts/SpeechSynthesizer";
/// The model made for live use; a voice belongs to one model, so [`VOICES`] goes with it.
const MODEL: &str = "qwen-audio-3.1-tts-flash";
const RATE: u32 = 24_000;
/// The model's voices that speak more than Mandarin, the first the default: Long Anhuan, Long Anlingxin, Long
/// Anfengyue (women), Xu Nanchuan (a man) and Bella (a woman, Chinese and English).
pub const VOICES: [&str; 5] = ["longanhuan_v3.1", "longanlingxin_v3.1", "longanfengyue_v3.1", "xunanchuan_v3.1", "loongbella_v3.1"];
/// One event holds a piece of a sentence; none needs more.
const MAX_LINE: u64 = 8 * 1024 * 1024;

/// Where the key was made. A key of one region is refused in another.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Region {
    /// Beijing.
    #[default]
    China,
    /// Singapore.
    International,
}

impl Region {
    /// The hosts every workspace of a region shares. Alibaba's documentation names a host for each workspace, which
    /// the user would have to look up; these take a key of any workspace.
    fn base(self) -> &'static str {
        match self {
            Self::China => "https://dashscope.aliyuncs.com",
            Self::International => "https://dashscope-intl.aliyuncs.com",
        }
    }
}

/// What `voice-keys.json` keeps under `"qwen"`. No `Debug`: it holds a key.
#[derive(Clone, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Settings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    pub region: Region,
    /// One of [`VOICES`].
    pub voice: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self { key: None, region: Region::default(), voice: VOICES[0].to_owned() }
    }
}

/// `"qwen"` in `PUT /v1/voice-keys`: what is left out stays. No `Debug`: it holds a key.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Change {
    /// `Some(None)`, a null, clears it, as an empty one does.
    #[serde(deserialize_with = "given")]
    key: Option<Option<String>>,
    region: Option<Region>,
    voice: Option<String>,
}

fn given<'de, D: serde::Deserializer<'de>>(value: D) -> Result<Option<Option<String>>, D::Error> {
    Option::deserialize(value).map(Some)
}

impl Change {
    /// What is wrong with it, if anything.
    pub fn check(&self) -> Result<(), String> {
        if let Some(voice) = self.voice.as_ref().filter(|voice| !VOICES.contains(&voice.as_str())) {
            return Err(format!("{voice} is not a voice of Qwen's"));
        }
        if self.key.iter().flatten().any(|key| !key.trim().chars().all(|character| character.is_ascii_graphic())) {
            return Err("the key has characters no key has".to_owned());
        }
        Ok(())
    }

    /// Whether the next call is a new try for a refused key.
    pub fn tries_again(&self) -> bool {
        self.key.is_some() || self.region.is_some()
    }

    pub fn apply(self, settings: &mut Settings) {
        if let Some(key) = self.key {
            settings.key = key.map(|key| key.trim().to_owned()).filter(|key| !key.is_empty());
        }
        settings.region = self.region.unwrap_or(settings.region);
        if let Some(voice) = self.voice {
            settings.voice = voice;
        }
    }
}

/// In `/v1/status`: all but the key.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Status {
    pub set: bool,
    /// Alibaba last answered 401 to the key; cleared when it takes it again, or the key or its region changes.
    pub refused: bool,
    pub region: Region,
    pub voice: String,
    /// The voices to pick from.
    pub voices: [&'static str; VOICES.len()],
}

impl Status {
    pub fn of(settings: Settings, refused: bool) -> Self {
        // A voice of a model no longer used has gone with it.
        let voice = VOICES.into_iter().find(|voice| *voice == settings.voice).unwrap_or(VOICES[0]).to_owned();
        Self { set: settings.key.is_some(), refused, region: settings.region, voice, voices: VOICES }
    }
}

impl Default for Status {
    fn default() -> Self {
        Self::of(Settings::default(), false)
    }
}

/// Speaks every reply in the voice picked, whatever the Character.
pub struct Qwen {
    keys: Arc<VoiceKeys>,
    /// In place of the region's; only in tests.
    base: Option<String>,
}

impl Qwen {
    pub fn new(keys: Arc<VoiceKeys>) -> Self {
        Self { keys, base: None }
    }

    /// One piece of a reply; false when `on_audio` stopped it.
    fn speak(&self, text: &str, key: &str, status: &Status, on_audio: &mut dyn FnMut(&[u8]) -> bool) -> Result<bool, String> {
        static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
        let agent = AGENT.get_or_init(|| crate::speech::agent(TIMEOUT));
        let url = format!("{}{PATH}", self.base.as_deref().unwrap_or(status.region.base()));
        let body = json!({"model": MODEL, "input": {"text": text, "voice": status.voice, "format": "pcm", "sample_rate": RATE}});
        let mut response = agent
            .post(&url)
            .header("Authorization", &format!("Bearer {key}"))
            .header("Content-Type", "application/json")
            .header("X-DashScope-SSE", "enable")
            .send(body.to_string().as_bytes())
            .map_err(|error| format!("calling Qwen: {error}"))?;
        let code = response.status().as_u16();
        if code == 401 {
            self.keys.qwen_refused(true);
            return Err("Qwen refused your own key (401); the reply stays text".to_owned());
        }
        if code != 200 {
            // A 403 is an account in arrears or without the model, which a new key doesn't put right.
            let answer = response.body_mut().with_config().limit(4096).read_to_string().unwrap_or_default();
            return Err(format!("Qwen answered {code}: {}", trouble(&answer)));
        }
        self.keys.qwen_refused(false);
        let events = Events { lines: BufReader::new(response.into_body().into_reader()), audio: Vec::new(), at: 0, done: false };
        crate::reply_audio::forward(header().chain(events), "Qwen", on_audio)
    }
}

impl Synthesizer for Qwen {
    fn synthesize(&self, text: &str, _: &str, on_audio: &mut dyn FnMut(&[u8]) -> bool) -> Result<(), String> {
        let key = self.keys.qwen_key().ok_or("no key for Qwen")?;
        let status = self.keys.status().qwen;
        for piece in split(text, MAX_TEXT) {
            if !self.speak(piece, &key, &status, on_audio)? {
                break;
            }
        }
        Ok(())
    }

    fn speaks(&self, _: &str) -> bool {
        self.keys.qwen_key().is_some()
    }

    fn spoken_in(&self, _: &str) -> String {
        format!("qwen:{}", self.keys.status().qwen.voice)
    }
}

/// `code: message` of an error's JSON, or its first characters.
fn trouble(answer: &str) -> String {
    let parsed: Value = serde_json::from_str(answer).unwrap_or_default();
    let field = |name: &str| parsed.get(name).and_then(Value::as_str).filter(|text| !text.is_empty());
    let text = match (field("code"), field("message")) {
        (Some(code), Some(message)) => format!("{code}: {message}"),
        (code, message) => code.or(message).unwrap_or(answer.trim()).to_owned(),
    };
    text.chars().take(200).collect()
}

/// A WAV header for the PCM that follows, of a size not known yet.
fn header() -> std::io::Cursor<Vec<u8>> {
    let mut wav = b"RIFF\xff\xff\xff\xffWAVEfmt \x10\0\0\0\x01\0\x01\0".to_vec();
    wav.extend(RATE.to_le_bytes());
    wav.extend((RATE * 2).to_le_bytes());
    wav.extend(b"\x02\0\x10\0data\xff\xff\xff\xff");
    std::io::Cursor::new(wav)
}

/// The audio in a stream of events, which ends well only with the event that says so.
struct Events<R> {
    lines: BufReader<R>,
    /// The last event's audio, handed on up to `at`.
    audio: Vec<u8>,
    at: usize,
    done: bool,
}

impl<R: Read> Events<R> {
    /// Takes in the next line; what is not an event's data is passed over.
    fn next(&mut self) -> std::io::Result<()> {
        let mut line = Vec::new();
        if (&mut self.lines).take(MAX_LINE).read_until(b'\n', &mut line)? == 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "the stream ended early"));
        }
        let Some(data) = line.strip_prefix(b"data:") else { return Ok(()) };
        let event: Value = serde_json::from_slice(data).map_err(|_| std::io::Error::other("an event that isn't JSON"))?;
        if event.get("code").and_then(Value::as_str).is_some_and(|code| !code.is_empty()) {
            return Err(std::io::Error::other(trouble(&event.to_string())));
        }
        let output = &event["output"];
        if let Some(audio) = output["audio"]["data"].as_str() {
            self.audio = base64::engine::general_purpose::STANDARD.decode(audio).map_err(|_| std::io::Error::other("audio that isn't base64"))?;
            self.at = 0;
        }
        self.done = output["finish_reason"] == "stop";
        Ok(())
    }
}

impl<R: Read> Read for Events<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        while self.at == self.audio.len() && !self.done {
            self.next()?;
        }
        let read = buffer.len().min(self.audio.len() - self.at);
        buffer[..read].copy_from_slice(&self.audio[self.at..self.at + read]);
        self.at += read;
        Ok(read)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synthesis::tests::{chunked, serve};
    use crate::voice_keys::tests::scratch;

    fn change(body: Value) -> Change {
        serde_json::from_value(body).ok().unwrap()
    }

    fn keys(tag: &str) -> Arc<VoiceKeys> {
        let keys = Arc::new(VoiceKeys::new(Some(&scratch(tag))));
        keys.set_qwen(change(json!({"key": " sk-qwen-secret\n"}))).unwrap();
        keys
    }

    fn speak(keys: &Arc<VoiceKeys>, base: String) -> (Result<(), String>, Vec<u8>) {
        let mut audio = Vec::new();
        let qwen = Qwen { keys: keys.clone(), base: Some(base) };
        let result = qwen.synthesize("测试通过了。", "volc:mei", &mut |piece| {
            audio.extend_from_slice(piece);
            true
        });
        (result, audio)
    }

    fn event(body: &Value) -> String {
        format!("id:1\nevent:result\n:HTTP_STATUS/200\ndata:{body}\n\n")
    }

    fn sound(pcm: &[u8]) -> String {
        event(&json!({"output": {"type": "sentence-synthesis", "audio": {"data": base64::engine::general_purpose::STANDARD.encode(pcm)}}}))
    }

    /// A second of sound, cut in the middle of a sample.
    fn second() -> String {
        let pcm: Vec<u8> = (0..RATE).flat_map(|at| (((f64::from(at) * 0.115).sin() * 16_000.0) as i16).to_le_bytes()).collect();
        event(&json!({"output": {"type": "sentence-begin", "original_text": "测试通过了。"}})) + &sound(&pcm[..10_001]) + &sound(&pcm[10_001..])
    }

    fn status(code: &str, body: &str) -> Vec<u8> {
        format!("HTTP/1.1 {code}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).into_bytes()
    }

    #[test]
    fn a_reply_is_spoken_in_the_voice_picked_as_the_boxs_mp3() {
        let keys = keys("qwen-speak");
        keys.set_qwen(change(json!({"voice": "xunanchuan_v3.1"}))).unwrap();
        let end = event(&json!({"output": {"audio": {"data": "", "url": "https://example.com/a.pcm"}, "finish_reason": "stop"}, "usage": {"characters": 6}}));
        let stream = second() + &end;
        // Cut anywhere, also inside an event.
        let (base, server) = serve(chunked(&[&stream.as_bytes()[..700], &stream.as_bytes()[700..]], true));
        let (result, audio) = speak(&keys, base);
        assert_eq!(result, Ok(()));
        assert!(audio.starts_with(&[0xff, 0xf3]) && (5_000..8_000).contains(&audio.len()), "a second at 48 kbps: {}", audio.len());
        let request = server.join().unwrap();
        assert!(request.starts_with("POST /api/v1/services/audio/tts/SpeechSynthesizer HTTP/1.1\r\n"), "{request}");
        let lower = request.to_ascii_lowercase();
        assert!(lower.contains("authorization: bearer sk-qwen-secret\r\n") && lower.contains("x-dashscope-sse: enable"), "{request}");
        let body: Value = serde_json::from_str(&request[request.find('{').unwrap()..]).unwrap();
        assert_eq!(body, json!({"model": MODEL, "input": {"text": "测试通过了。", "voice": "xunanchuan_v3.1", "format": "pcm", "sample_rate": 24_000}}));
        assert_eq!(Qwen::new(keys).spoken_in("volc:mei"), "qwen:xunanchuan_v3.1");
    }

    #[test]
    fn a_stream_with_an_error_or_no_end_is_a_failure() {
        let keys = keys("qwen-cut");
        let (base, _) = serve(chunked(&[second().as_bytes()], true));
        let (result, audio) = speak(&keys, base);
        assert!(result.unwrap_err().contains("ended early") && !audio.is_empty());
        let error = second() + "event:error\n:HTTP_STATUS/400\ndata:{\"code\":\"InvalidParameter\",\"message\":\"no such voice\",\"request_id\":\"r\"}\n\n";
        let (base, _) = serve(chunked(&[error.as_bytes()], true));
        assert!(speak(&keys, base).0.unwrap_err().contains("InvalidParameter: no such voice"));
        assert!(!keys.status().qwen.refused);
    }

    #[test]
    fn a_refused_key_shows_until_it_or_its_region_changes_and_arrears_are_no_refusal() {
        let keys = keys("qwen-refused");
        let (base, _) = serve(status("403 Forbidden", r#"{"code":"Arrearage","message":"Access denied."}"#));
        assert_eq!(speak(&keys, base).0.unwrap_err(), "Qwen answered 403: Arrearage: Access denied.");
        assert!(!keys.status().qwen.refused);
        let (base, _) = serve(status("401 Unauthorized", r#"{"code":"InvalidApiKey","message":"Invalid API-key provided."}"#));
        let (result, audio) = speak(&keys, base);
        let error = result.unwrap_err();
        assert!(error.contains("refused your own key (401)") && !error.contains("secret") && audio.is_empty(), "{error}");
        assert!(keys.status().qwen.refused);
        keys.set_qwen(change(json!({"voice": VOICES[1]}))).unwrap();
        assert!(keys.status().qwen.refused, "another voice doesn't make the key good");
        keys.set_qwen(change(json!({"region": "international"}))).unwrap();
        assert!(!keys.status().qwen.refused);
    }

    #[test]
    fn what_is_left_out_stays_and_the_key_is_never_shown() {
        let dir = scratch("qwen-settings");
        let keys = VoiceKeys::new(Some(&dir));
        assert_eq!(keys.status().qwen, Status::default());
        keys.set(&[(crate::voice_keys::Provider::Volc, Some("volc".to_owned()))]).unwrap();
        keys.set_qwen(change(json!({"key": "sk-secret", "region": "international", "voice": VOICES[4]}))).unwrap();
        let again = VoiceKeys::new(Some(&dir));
        assert_eq!(serde_json::to_value(again.status().qwen).unwrap(), json!({"set": true, "refused": false, "region": "international", "voice": VOICES[4], "voices": VOICES}));
        assert_eq!((again.qwen_key().as_deref(), again.key(crate::voice_keys::Provider::Volc).as_deref()), (Some("sk-secret"), Some("volc")));
        again.set_qwen(change(json!({"key": null}))).unwrap();
        let status = again.status().qwen;
        assert_eq!((status.set, status.region, status.voice.as_str()), (false, Region::International, VOICES[4]));
        assert!(change(json!({"voice": "nova"})).check().is_err() && change(json!({"key": "a\nb"})).check().is_err());
        assert!(change(json!({"key": "sk-a\n", "voice": VOICES[2]})).check().is_ok());
        for bad in [json!({"region": "mars"}), json!({"model": "x"}), json!("sk-a")] {
            assert!(serde_json::from_value::<Change>(bad).is_err());
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
