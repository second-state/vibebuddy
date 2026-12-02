//! Antigravity's hooks say nothing while a turn waits on the user's approval, and nothing when the user cancels it.
//! Antigravity CLI writes both to its log, one file per CLI process, so this reads the lines appended to those files.
//! The log is no published format: a line it no longer finds only leaves the card working, as without this.
//! The app's log has neither line (2.37.0), so the app's turns stay working while they wait.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub const POLL_INTERVAL: Duration = Duration::from_secs(1);
/// A file not written for this long belongs to a CLI that has exited, or waits with nothing new to say.
const ACTIVE: Duration = Duration::from_secs(24 * 60 * 60);
/// At most this much of a file is read in one poll; a busy log catches up over the next polls.
const MAX_READ: u64 = 1 << 20;

/// Lines that name the conversation the CLI is working on. The approval line itself names none.
const CONVERSATION_MARKERS: [&str; 3] =
    ["Forwarding user message to conversation ", "Sending user message to conversation ", "Cancelling conversation "];
const CANCELED: &str = "Cancel requested for cascade ";
const WAITING: &str = "Surfacing tool confirmation:";

#[derive(Debug, PartialEq, Eq)]
pub enum Signal {
    /// The conversation's turn waits on the user to approve a tool call.
    Waiting(String),
    /// The user canceled the conversation's turn.
    Canceled(String),
}

/// `~/.gemini/antigravity-cli/log`.
pub fn dir() -> Option<PathBuf> {
    std::env::home_dir().map(|home| home.join(".gemini/antigravity-cli/log"))
}

#[derive(Default)]
pub struct LogWatcher {
    files: HashMap<PathBuf, Tail>,
    /// The files there at the first poll were written before the daemon started: only their conversation counts.
    started: bool,
}

#[derive(Default)]
struct Tail {
    offset: u64,
    /// The conversation the file's CLI last named.
    conversation: Option<String>,
    /// The end of the last read, when it stopped inside a line.
    partial: String,
}

impl LogWatcher {
    pub fn poll(&mut self, dir: &Path) -> Vec<Signal> {
        let first = !self.started;
        self.started = true;
        let now = SystemTime::now();
        let mut seen = Vec::new();
        let mut signals = Vec::new();
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !(name.starts_with("cli-") && name.ends_with(".log")) {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            let recent = meta.modified().is_ok_and(|modified| now.duration_since(modified).unwrap_or_default() < ACTIVE);
            if !recent {
                continue;
            }
            seen.push(path.clone());
            let tail = self.files.entry(path.clone()).or_default();
            if meta.len() < tail.offset {
                // Started over: read it from the top.
                *tail = Tail::default();
            }
            let Some(text) = read_from(&path, tail.offset) else { continue };
            tail.offset += text.len() as u64;
            let text = std::mem::take(&mut tail.partial) + &String::from_utf8_lossy(&text);
            let (lines, partial) = match text.rfind('\n') {
                Some(end) => (&text[..end], &text[end + 1..]),
                None => ("", text.as_str()),
            };
            tail.partial = partial.to_owned();
            for line in lines.lines() {
                if let Some(signal) = tail.read_line(line)
                    && !first
                {
                    signals.push(signal);
                }
            }
        }
        self.files.retain(|path, _| seen.contains(path));
        signals
    }
}

impl Tail {
    fn read_line(&mut self, line: &str) -> Option<Signal> {
        if let Some(id) = after(line, CANCELED) {
            self.conversation = Some(id.clone());
            return Some(Signal::Canceled(id));
        }
        if let Some(id) = CONVERSATION_MARKERS.iter().find_map(|marker| after(line, marker)) {
            self.conversation = Some(id);
            return None;
        }
        if line.contains(WAITING) {
            return self.conversation.clone().map(Signal::Waiting);
        }
        None
    }
}

/// The conversation id that follows `marker` in the line: a UUID.
fn after(line: &str, marker: &str) -> Option<String> {
    let start = line.find(marker)? + marker.len();
    let id = line.get(start..start + 36)?;
    let uuid = id.chars().enumerate().all(|(index, c)| match index {
        8 | 13 | 18 | 23 => c == '-',
        _ => c.is_ascii_hexdigit(),
    });
    uuid.then(|| id.to_owned())
}

fn read_from(path: &Path, offset: u64) -> Option<Vec<u8>> {
    let mut file = std::fs::File::open(path).ok()?;
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut text = Vec::new();
    file.take(MAX_READ).read_to_end(&mut text).ok()?;
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Lines as Antigravity CLI 1.5.21 wrote them on 2026-12-01.
    const SEND: &str = "I1201 18:48:18.731698     737 conversation_manager.go:1081] Forwarding user message to conversation 85ee3ed6-0a27-4afb-932b-5b41e5d65e19 (items=1, media=0)\n";
    const ASK: &str = "I1201 18:48:22.880692      45 tool_confirmation_manager.go:237] Surfacing tool confirmation: \"Bash\" at step 14\n";
    const CANCEL: &str = "I1201 18:52:35.575308    6135 cascade_manager.go:2708] Cancel requested for cascade 85ee3ed6-0a27-4afb-932b-5b41e5d65e19 (kill_background_tasks=false)\n";
    const ID: &str = "85ee3ed6-0a27-4afb-932b-5b41e5d65e19";

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vibebuddy-antigravity-log-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn append(path: &Path, text: &str) {
        use std::io::Write;
        std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap().write_all(text.as_bytes()).unwrap();
    }

    #[test]
    fn an_approval_prompt_and_a_cancel_are_read_for_the_conversation_named_before() {
        let dir = temp_dir("signals");
        let log = dir.join("cli-20261201_184805.log");
        let mut watcher = LogWatcher::default();
        assert!(watcher.poll(&dir).is_empty());
        append(&log, SEND);
        append(&log, ASK);
        assert_eq!(watcher.poll(&dir), [Signal::Waiting(ID.to_owned())]);
        assert!(watcher.poll(&dir).is_empty(), "each line is read once");
        append(&log, CANCEL);
        assert_eq!(watcher.poll(&dir), [Signal::Canceled(ID.to_owned())]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn what_was_logged_before_the_daemon_started_is_not_replayed() {
        let dir = temp_dir("history");
        let log = dir.join("cli-20261201_184805.log");
        append(&log, SEND);
        append(&log, ASK);
        let mut watcher = LogWatcher::default();
        assert!(watcher.poll(&dir).is_empty());
        // Its conversation is still known for the next prompt.
        append(&log, ASK);
        assert_eq!(watcher.poll(&dir), [Signal::Waiting(ID.to_owned())]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_line_cut_in_half_is_read_once_it_is_whole() {
        let dir = temp_dir("partial");
        let log = dir.join("cli-20261201_184805.log");
        let mut watcher = LogWatcher::default();
        watcher.poll(&dir);
        append(&log, SEND);
        append(&log, &ASK[..30]);
        assert!(watcher.poll(&dir).is_empty());
        append(&log, &ASK[30..]);
        assert_eq!(watcher.poll(&dir), [Signal::Waiting(ID.to_owned())]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_prompt_with_no_conversation_named_yet_and_other_files_are_ignored() {
        let dir = temp_dir("unknown");
        let mut watcher = LogWatcher::default();
        watcher.poll(&dir);
        append(&dir.join("cli-20261201_184805.log"), ASK);
        append(&dir.join("other.log"), SEND);
        append(&dir.join("other.log"), ASK);
        assert!(watcher.poll(&dir).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn only_a_uuid_counts_as_a_conversation() {
        assert_eq!(after(SEND, CONVERSATION_MARKERS[0]).as_deref(), Some(ID));
        assert_eq!(after("Forwarding user message to conversation ../../etc/passwd-and-more-text-here", CONVERSATION_MARKERS[0]), None);
    }
}
