//! Spoken briefs: when an Agent starts waiting for the user, the box first plays the Character's line, then says what
//! the Agent waits for, in the Character's voice. The text is the Agent's own (its description of a tool call, or
//! the paragraph that asks), handed over by the hook only when the daemon asked for it; no model is called. Off by
//! default, and only for a box that reports `BRIEFS 1` (docs/briefs.md).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Instant;

use base64::Engine;
use serde::Deserialize;
use tracing::{info, warn};
use vibebuddy_protocol::Event;

use crate::serial_transport::Transport;
use crate::synthesis::{self, Synthesizer};
use crate::voice;

/// What the hook hands over for one wait.
#[derive(Debug, Deserialize)]
pub struct Request {
    pub agent: String,
    /// `permission` (a tool call waits for approval) or `question` (the reply asks the user something).
    pub kind: String,
    #[serde(default)]
    pub tool: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
}

/// The sentence the box says, in the language of the Agent's text; None for a request that names nothing to say.
pub fn sentence(request: &Request) -> Option<String> {
    let agent = match request.agent.as_str() {
        "claude" => "Claude Code",
        "codex" => "Codex",
        _ => return None,
    };
    let text = request.text.as_deref().map(plain).filter(|text| !text.is_empty());
    let chinese = text.as_deref().is_some_and(|text| text.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)));
    Some(match (request.kind.as_str(), text, chinese) {
        ("permission", Some(text), true) => format!("{agent} 请你批准：{text}"),
        ("permission", Some(text), false) => format!("{agent} asks for approval: {text}"),
        ("permission", None, _) => {
            let tool = request.tool.as_deref().map(plain).filter(|tool| !tool.is_empty())?;
            format!("{agent} asks for approval to use {tool}.")
        }
        ("question", Some(text), true) => format!("{agent} 问：{text}"),
        ("question", Some(text), false) => format!("{agent} asks: {text}"),
        _ => return None,
    })
}

/// Text as it is read aloud: without Markdown's emphasis and code marks, on one line.
fn plain(text: &str) -> String {
    text.replace(['*', '`'], "").split_whitespace().collect::<Vec<_>>().join(" ")
}

fn audio_event(brief: u32, seq: u32) -> Event {
    let mut event = Event::named("brief.audio");
    event.extra.insert("brief".to_owned(), brief.into());
    event.extra.insert("seq".to_owned(), seq.into());
    event
}

/// Speaks briefs one after another, in the order they came.
pub struct Briefs {
    synthesizer: Option<Arc<dyn Synthesizer>>,
    transport: Arc<dyn Transport>,
    next: AtomicU32,
    /// Held while one brief is spoken; tokio's mutex is fair, so briefs keep their order.
    speaking: Arc<tokio::sync::Mutex<()>>,
}

impl Briefs {
    pub fn new(synthesizer: Option<Arc<dyn Synthesizer>>, transport: Arc<dyn Transport>) -> Self {
        Self { synthesizer, transport, next: AtomicU32::new(1), speaking: Arc::default() }
    }

    /// Whether a brief can be spoken in this Character's voice: the user has a key for it, or the voice service does.
    pub fn can_speak(&self, character: Option<&str>) -> bool {
        self.synthesizer.as_ref().is_some_and(|synthesizer| synthesizer.speaks(&synthesis::voice_for(character)))
    }

    /// Synthesizes `text` and streams it to the box as `brief.audio`, on a task of its own.
    pub fn say(&self, text: String, character: Option<String>) -> Option<tokio::task::JoinHandle<()>> {
        let synthesizer = self.synthesizer.clone()?;
        let brief = self.next.fetch_add(1, Ordering::Relaxed);
        let (transport, speaking) = (self.transport.clone(), self.speaking.clone());
        Some(tokio::spawn(async move {
            let _speaking = speaking.lock().await;
            let spoken =
                tokio::task::spawn_blocking(move || speak(brief, &text, character.as_deref(), &*synthesizer, &*transport));
            if let Err(error) = spoken.await {
                warn!(brief, %error, "speech synthesis panicked");
            }
        }))
    }
}

/// One brief's audio, as `brief.audio` pieces and then its `end`, as a spoken reply's (`voice::speak`). Blocking.
fn speak(brief: u32, text: &str, character: Option<&str>, synthesizer: &dyn Synthesizer, transport: &dyn Transport) {
    let voice = synthesis::voice_for(character);
    let voice = voice.as_str();
    if !synthesizer.speaks(voice) {
        return;
    }
    let never_stopped = AtomicBool::new(false);
    let started = Instant::now();
    let (mut seq, mut bytes) = (0, 0);
    let result = synthesizer.synthesize(text, voice, &mut |piece| {
        bytes += piece.len();
        for chunk in piece.chunks(voice::AUDIO_BYTES) {
            let mut event = audio_event(brief, seq);
            event.extra.insert("data".to_owned(), base64::engine::general_purpose::STANDARD.encode(chunk).into());
            if !voice::send_paced(transport, event, &never_stopped) {
                return false;
            }
            seq += 1;
        }
        true
    });
    let mut end = audio_event(brief, seq);
    end.extra.insert("end".to_owned(), true.into());
    match result {
        // The text stays out of the log: it is the Agent's.
        Ok(()) => info!(brief, voice, total_ms = started.elapsed().as_millis() as u64, bytes, "brief spoken"),
        Err(error) => {
            warn!(brief, voice, %error, bytes, "speech synthesis failed; the brief is cut short");
            end.extra.insert("error".to_owned(), "synthesis".into());
        }
    }
    voice::send_paced(transport, end, &never_stopped);
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::serial_transport::TransportError;

    fn request(agent: &str, kind: &str, tool: Option<&str>, text: Option<&str>) -> Request {
        Request { agent: agent.to_owned(), kind: kind.to_owned(), tool: tool.map(str::to_owned), text: text.map(str::to_owned) }
    }

    #[test]
    fn a_brief_names_the_agent_and_what_it_waits_for() {
        let said = |agent, kind, tool, text| sentence(&request(agent, kind, tool, text));
        assert_eq!(
            said("claude", "permission", Some("Bash"), Some("Create empty file `allowed.txt`")).as_deref(),
            Some("Claude Code asks for approval: Create empty file allowed.txt")
        );
        assert_eq!(said("codex", "permission", Some("Edit"), None).as_deref(), Some("Codex asks for approval to use Edit."));
        assert_eq!(
            said("codex", "question", None, Some("Should I also update\nthe **tests**?")).as_deref(),
            Some("Codex asks: Should I also update the tests?")
        );
    }

    #[test]
    fn chinese_text_gets_a_chinese_sentence() {
        let said = |kind, text| sentence(&request("claude", kind, Some("Bash"), Some(text)));
        assert_eq!(said("permission", "删除构建目录").as_deref(), Some("Claude Code 请你批准：删除构建目录"));
        assert_eq!(said("question", "用方案 A 还是方案 B？").as_deref(), Some("Claude Code 问：用方案 A 还是方案 B？"));
    }

    #[test]
    fn nothing_to_say_is_no_brief() {
        assert!(sentence(&request("claude", "permission", None, None)).is_none());
        assert!(sentence(&request("claude", "question", None, Some("  "))).is_none());
        assert!(sentence(&request("claude", "done", None, Some("x"))).is_none());
        assert!(sentence(&request("someone", "question", None, Some("May I?"))).is_none());
    }

    #[derive(Default)]
    struct Frames(Mutex<Vec<Event>>);

    impl Transport for Frames {
        fn send(&self, frame: Vec<u8>) -> Result<(), TransportError> {
            self.0.lock().unwrap().push(serde_json::from_slice(&frame).unwrap());
            Ok(())
        }
    }

    /// Answers with `audio`, then fails when `cut`.
    struct Fake {
        audio: Vec<u8>,
        cut: bool,
        speaks: bool,
    }

    impl Synthesizer for Fake {
        fn synthesize(&self, _text: &str, _voice: &str, on_audio: &mut dyn FnMut(&[u8]) -> bool) -> Result<(), String> {
            on_audio(&self.audio);
            if self.cut { Err("cut".to_owned()) } else { Ok(()) }
        }

        fn speaks(&self, _voice: &str) -> bool {
            self.speaks
        }
    }

    async fn spoken(fake: Fake, texts: &[&str]) -> Vec<Event> {
        let frames = Arc::new(Frames::default());
        let briefs = Briefs::new(Some(Arc::new(fake)), frames.clone());
        let tasks: Vec<_> = texts.iter().filter_map(|text| briefs.say((*text).to_owned(), None)).collect();
        for task in tasks {
            task.await.unwrap();
        }
        frames.0.lock().unwrap().clone()
    }

    #[tokio::test]
    async fn a_brief_streams_as_pieces_and_an_end() {
        let audio: Vec<u8> = (0..1000u32).map(|n| n as u8).collect();
        let events = spoken(Fake { audio: audio.clone(), cut: false, speaks: true }, &["hello"]).await;
        assert!(events.iter().all(|event| event.event == "brief.audio" && event.extra["brief"] == 1));
        let seqs: Vec<u64> = events.iter().map(|event| event.extra["seq"].as_u64().unwrap()).collect();
        assert_eq!(seqs, [0, 1, 2]);
        let mut received = Vec::new();
        for event in &events[..2] {
            let data = event.extra["data"].as_str().unwrap();
            assert!(data.len() <= 768);
            received.extend(base64::engine::general_purpose::STANDARD.decode(data).unwrap());
        }
        assert_eq!(received, audio);
        assert_eq!(events[2].extra["end"], true);
        assert!(!events[2].extra.contains_key("error") && !events[2].extra.contains_key("data"));
    }

    #[tokio::test]
    async fn briefs_keep_their_order_and_a_cut_one_says_so() {
        let events = spoken(Fake { audio: vec![1, 2, 3], cut: true, speaks: true }, &["one", "two"]).await;
        let briefs: Vec<u64> = events.iter().map(|event| event.extra["brief"].as_u64().unwrap()).collect();
        assert_eq!(briefs, [1, 1, 2, 2]);
        assert_eq!(events[1].extra["error"], "synthesis");
    }

    #[tokio::test]
    async fn a_voice_nobody_can_speak_sends_nothing() {
        assert!(spoken(Fake { audio: vec![1], cut: false, speaks: false }, &["hello"]).await.is_empty());
        let briefs = Briefs::new(None, Arc::new(Frames::default()));
        assert!(!briefs.can_speak(None) && briefs.say("hello".to_owned(), None).is_none());
    }
}
