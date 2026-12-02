//! Agents with no session link to jump back into: OpenCode, GitHub Copilot CLI, Pi and Antigravity. Each speaks its
//! own events; the hook turns them into five that mean the same for every such agent (`working`, `needs_input`,
//! `done`, `stopped`, `session_end`), so the daemon needs one adapter for all of them, not one per agent.
//!
//! No config is merged into the user's own: VibeBuddy owns a whole file in each agent's directory, the
//! OpenCode plugin, the Copilot hooks file or the Pi extension, so connecting writes it and removing deletes it.
//! Antigravity reads one hooks file for everything, but each hook in it is a top-level key, so VibeBuddy owns the
//! `vibebuddy` key there instead. Their contents are made here and nowhere else; the Mac app asks this binary for
//! them (`vibebuddy-hook agent-file`).

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::filter::requires_user_input;
use crate::surface;

pub const ENDPOINT: &str = "http://127.0.0.1:7331/v1/agent-hooks";
const EVENTS: [&str; 5] = ["working", "needs_input", "done", "stopped", "session_end"];
const OPENCODE_PLUGIN: &str = include_str!("opencode-plugin.js");
const PI_EXTENSION: &str = include_str!("pi-extension.js");
/// The Copilot events subscribed to, and the normalized event each one becomes.
const COPILOT_EVENTS: [(&str, &str); 6] = [
    ("userPromptSubmitted", "working"),
    ("postToolUse", "working"),
    ("notification", "needs_input"),
    ("agentStop", "done"),
    ("errorOccurred", "stopped"),
    ("sessionEnd", "session_end"),
];
/// Copilot's notifications that mean it is waiting on the user; the rest are about background work.
const COPILOT_WAITING: &str = "permission_prompt|elicitation_dialog";
/// The key VibeBuddy owns in Antigravity's hooks file: the name of its hook there.
pub const ANTIGRAVITY_KEY: &str = "vibebuddy";
/// The Antigravity events subscribed to, and the tool each one is for (tool events only). The hook runs before
/// `ask_question` only: a tool event's hook must allow the call, and keeping out of every other call leaves them alone.
const ANTIGRAVITY_EVENTS: [(&str, Option<&str>); 4] =
    [("PreInvocation", None), ("PreToolUse", Some("ask_question")), ("PostToolUse", Some("*")), ("Stop", None)];
/// How a run ended without success. Any other end is a finished turn.
const ANTIGRAVITY_FAILED: [&str; 5] =
    ["ERROR", "USER_CANCELED", "MAX_INVOCATIONS", "MAX_FORCED_INVOCATIONS", "MAX_TOKEN_BUDGET_EXCEEDED"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agent {
    OpenCode,
    Copilot,
    Pi,
    Antigravity,
}

impl Agent {
    pub const ALL: [Agent; 4] = [Agent::OpenCode, Agent::Copilot, Agent::Pi, Agent::Antigravity];

    pub fn argument(self) -> &'static str {
        match self {
            Agent::OpenCode => "opencode",
            Agent::Copilot => "copilot",
            Agent::Pi => "pi",
            Agent::Antigravity => "antigravity",
        }
    }

    pub fn from_argument(argument: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|agent| agent.argument() == argument)
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Agent::OpenCode => "OpenCode",
            Agent::Copilot => "GitHub Copilot CLI",
            Agent::Pi => "Pi",
            Agent::Antigravity => "Antigravity",
        }
    }

    /// The agent's own directory. Copilot honours `COPILOT_HOME`, Pi `PI_CODING_AGENT_DIR`.
    pub fn dir(self, home: &Path) -> PathBuf {
        match self {
            Agent::OpenCode => std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .filter(|dir| dir.is_absolute())
                .unwrap_or_else(|| home.join(".config"))
                .join("opencode"),
            Agent::Copilot => std::env::var_os("COPILOT_HOME")
                .map(PathBuf::from)
                .filter(|dir| dir.is_absolute())
                .unwrap_or_else(|| home.join(".copilot")),
            Agent::Pi => std::env::var_os("PI_CODING_AGENT_DIR")
                .map(PathBuf::from)
                .filter(|dir| dir.is_absolute())
                .unwrap_or_else(|| home.join(".pi/agent")),
            // Shared with Gemini CLI, so it alone doesn't mean Antigravity has run here: see `is_present`.
            Agent::Antigravity => home.join(".gemini"),
        }
    }

    /// Whether the agent has run here. Antigravity's app, CLI and IDE each keep a directory of their own.
    pub fn is_present(self, home: &Path) -> bool {
        match self {
            Agent::Antigravity => ["antigravity", "antigravity-cli", "antigravity-ide"]
                .iter()
                .any(|name| self.dir(home).join(name).is_dir()),
            _ => self.dir(home).is_dir(),
        }
    }

    /// The key VibeBuddy owns in the file, for an agent whose file is shared; None when the whole file is ours.
    pub fn owned_key(self) -> Option<&'static str> {
        (self == Agent::Antigravity).then_some(ANTIGRAVITY_KEY)
    }

    /// The file VibeBuddy owns in that directory.
    pub fn file(self, home: &Path) -> PathBuf {
        match self {
            Agent::OpenCode => self.dir(home).join("plugins/vibebuddy.js"),
            Agent::Copilot => self.dir(home).join("hooks/vibebuddy.json"),
            Agent::Pi => self.dir(home).join("extensions/vibebuddy.js"),
            Agent::Antigravity => self.dir(home).join("config/hooks.json"),
        }
    }

    /// What VibeBuddy owns there, pointing at the hook binary at `hook`: the whole file, or for Antigravity the
    /// value of its key, as JSON.
    pub fn file_contents(self, hook: &str) -> String {
        let hook_literal = Value::String(hook.to_owned()).to_string();
        match self {
            Agent::OpenCode => OPENCODE_PLUGIN.replace("__HOOK__", &hook_literal),
            Agent::Pi => PI_EXTENSION.replace("__HOOK__", &hook_literal),
            Agent::Antigravity => {
                let mut text = serde_json::to_string_pretty(&antigravity_hook(hook)).unwrap_or_default();
                text.push('\n');
                text
            }
            Agent::Copilot => {
                let hooks: Map<String, Value> = COPILOT_EVENTS
                    .iter()
                    .map(|(event, _)| {
                        // `exec` runs the hook without a shell, so a path with spaces needs no quoting.
                        let mut entry = json!({ "type": "command", "exec": hook, "args": ["copilot", event], "timeoutSec": 5 });
                        if *event == "notification" {
                            entry["matcher"] = json!(COPILOT_WAITING);
                        }
                        ((*event).to_owned(), json!([entry]))
                    })
                    .collect();
                let mut text = serde_json::to_string_pretty(&json!({ "version": 1, "hooks": hooks })).unwrap_or_default();
                text.push('\n');
                text
            }
        }
    }
}

/// Antigravity's hook definition. Hooks run in a shell; Windows' shells differ on quoting, so a path is quoted only
/// when it must be there.
fn antigravity_hook(hook: &str) -> Value {
    let program = if cfg!(windows) && !hook.contains(' ') { hook.to_owned() } else { format!("\"{hook}\"") };
    let hooks: Map<String, Value> = ANTIGRAVITY_EVENTS
        .iter()
        .map(|(event, tool)| {
            let handler = json!({ "type": "command", "command": format!("{program} antigravity {event}"), "timeout": 5 });
            // Tool events group their handlers under a matcher; the others list them directly.
            let entry = match tool {
                Some(tool) => json!({ "matcher": tool, "hooks": [handler] }),
                None => handler,
            };
            ((*event).to_owned(), json!([entry]))
        })
        .collect();
    Value::Object(hooks)
}

/// What the hook answers Antigravity. A tool event's answer decides the call, and an empty one blocks it, so the
/// hook allows it before anything else can go wrong; `allow` still leaves the user's own approval rules in force.
pub fn antigravity_answer(event: &str) -> &'static str {
    if event == "PreToolUse" { r#"{"decision":"allow"}"# } else { "{}" }
}

/// Antigravity passes no reply at the end of a turn, so, as for Copilot, a question left at the end is announced as
/// done. A conversation with no project has no working directory.
pub fn antigravity_payload(event: &str, source: &Value) -> Option<Map<String, Value>> {
    let normalized = match event {
        "PreInvocation" | "PostToolUse" => "working",
        "PreToolUse" if source.pointer("/toolCall/name").and_then(Value::as_str) == Some("ask_question") => "needs_input",
        // Subagents or a continuation keep the conversation going: not the end of the turn yet.
        "Stop" if source.get("fullyIdle").and_then(Value::as_bool) != Some(true) => return None,
        "Stop" => {
            let reason = source.get("terminationReason").and_then(Value::as_str).unwrap_or_default();
            if ANTIGRAVITY_FAILED.contains(&reason) { "stopped" } else { "done" }
        }
        _ => return None,
    };
    let cwd = source
        .get("cwd")
        .filter(|cwd| cwd.as_str().is_some_and(|cwd| !cwd.is_empty()))
        .or_else(|| source.pointer("/workspacePaths/0"));
    payload(Agent::Antigravity, normalized, source.get("conversationId"), None, cwd, None)
}

/// The OpenCode plugin and the Pi extension already speak the normalized events; only the fields that may leave
/// are kept.
pub fn plugin_payload(agent: Agent, source: &Value) -> Option<Map<String, Value>> {
    let event = source.get("event")?.as_str()?;
    let reply = source.get("last_assistant_message").and_then(Value::as_str);
    payload(agent, event, source.get("session_id"), source.get("turn_id"), source.get("cwd"), reply)
}

/// Copilot doesn't name the event in camelCase payloads, so the hooks file passes it as an argument.
pub fn copilot_payload(copilot_event: &str, source: &Value) -> Option<Map<String, Value>> {
    let (_, event) = COPILOT_EVENTS.iter().find(|(name, _)| *name == copilot_event)?;
    if copilot_event == "notification" {
        let kind = source.get("notification_type").and_then(Value::as_str).unwrap_or_default();
        if !COPILOT_WAITING.split('|').any(|waiting| waiting == kind) {
            return None;
        }
    }
    // Copilot hands over no reply text at the end of a turn, only a transcript path; a question left in the
    // reply is announced as done.
    payload(Agent::Copilot, event, source.get("sessionId"), None, source.get("cwd"), None)
}

fn payload(
    agent: Agent,
    event: &str,
    session_id: Option<&Value>,
    turn_id: Option<&Value>,
    cwd: Option<&Value>,
    reply: Option<&str>,
) -> Option<Map<String, Value>> {
    if !EVENTS.contains(&event) {
        return None;
    }
    let session_id = session_id?.as_str().filter(|id| !id.is_empty())?;
    let mut payload = Map::new();
    payload.insert("agent".to_owned(), Value::from(agent.argument()));
    payload.insert("session_id".to_owned(), Value::from(session_id));
    payload.insert("event".to_owned(), Value::from(event));
    for (key, value) in [("turn_id", turn_id), ("cwd", cwd)] {
        if let Some(value) = value.and_then(Value::as_str).filter(|value| !value.is_empty()) {
            payload.insert(key.to_owned(), Value::from(value));
        }
    }
    // The reply itself stays here; only the verdict goes on, as for Claude Code.
    if event == "done" && requires_user_input(reply) {
        payload.insert("response_kind".to_owned(), Value::from("input_required"));
    }
    // There is no session link to open, so whatever app the agent runs in is a host: Antigravity's app too.
    surface::write_into(&mut payload, &surface::detect(""));
    Some(payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_opencode_event_keeps_only_ids_and_the_directory() {
        let source = json!({
            "event": "working", "session_id": "ses_1", "turn_id": "msg_1", "cwd": "/work/vibe-buddy",
            "prompt": "never forwarded"
        });
        let payload = plugin_payload(Agent::OpenCode, &source).expect("payload");
        assert_eq!(payload["agent"], "opencode");
        assert_eq!(payload["event"], "working");
        assert_eq!(payload["turn_id"], "msg_1");
        assert!(!payload.contains_key("prompt"));
    }

    #[test]
    fn a_reply_ending_in_a_question_is_waiting_and_the_reply_stays_behind() {
        let source = json!({ "event": "done", "session_id": "ses_1", "last_assistant_message": "Which database should I use?" });
        let payload = plugin_payload(Agent::OpenCode, &source).expect("payload");
        assert_eq!(payload["response_kind"], "input_required");
        assert!(!payload.contains_key("last_assistant_message"));

        let done = json!({ "event": "done", "session_id": "ses_1", "last_assistant_message": "All tests pass." });
        assert!(!plugin_payload(Agent::OpenCode, &done).expect("payload").contains_key("response_kind"));
    }

    #[test]
    fn replies_captured_from_opencode_are_judged_like_claudes() {
        // Two real replies the plugin forwarded from OpenCode 1.16.2 on 2026-10-08.
        let question = "我检测到：询问意图 — 用户要我提出一个单一问题以询问其偏好的编程语言。我的方法：直接提问。\n\n你更喜欢哪种编程语言？";
        let answer = "我检测到简单（trivial）意图 — 用户要求一个单词回复。我的方法：直接回答。\nok";
        let judged = |reply: &str| {
            let source = json!({ "event": "done", "session_id": "ses_1", "last_assistant_message": reply });
            plugin_payload(Agent::OpenCode, &source).expect("payload").contains_key("response_kind")
        };
        assert!(judged(question));
        assert!(!judged(answer));
    }

    #[test]
    fn unknown_events_and_missing_sessions_are_dropped() {
        assert!(plugin_payload(Agent::OpenCode, &json!({ "event": "rm -rf", "session_id": "ses_1" })).is_none());
        assert!(plugin_payload(Agent::OpenCode, &json!({ "event": "done" })).is_none());
        assert!(copilot_payload("preToolUse", &json!({ "sessionId": "s1" })).is_none());
    }

    #[test]
    fn copilot_events_map_onto_the_shared_ones() {
        let source = json!({ "sessionId": "s1", "cwd": "/work/app", "stopReason": "end_turn" });
        let payload = copilot_payload("agentStop", &source).expect("payload");
        assert_eq!(payload["agent"], "copilot");
        assert_eq!(payload["event"], "done");
        assert_eq!(payload["session_id"], "s1");
        assert_eq!(payload["cwd"], "/work/app");
    }

    #[test]
    fn only_copilot_notifications_that_wait_on_the_user_count() {
        let asking = json!({ "sessionId": "s1", "notification_type": "permission_prompt" });
        assert_eq!(copilot_payload("notification", &asking).expect("payload")["event"], "needs_input");
        let background = json!({ "sessionId": "s1", "notification_type": "shell_completed" });
        assert!(copilot_payload("notification", &background).is_none());
    }

    #[test]
    fn the_copilot_file_runs_the_hook_without_a_shell_for_every_event() {
        let text = Agent::Copilot.file_contents("/Users/me/Library/Application Support/VibeBuddy/bin/vibebuddy-hook");
        let config: Value = serde_json::from_str(&text).expect("valid JSON");
        assert_eq!(config["version"], 1);
        for (event, _) in COPILOT_EVENTS {
            let entry = &config["hooks"][event][0];
            assert_eq!(entry["exec"], "/Users/me/Library/Application Support/VibeBuddy/bin/vibebuddy-hook");
            assert_eq!(entry["args"], json!(["copilot", event]));
        }
        assert_eq!(config["hooks"]["notification"][0]["matcher"], COPILOT_WAITING);
    }

    #[test]
    fn the_plugin_and_the_extension_point_at_the_hook_as_a_string_literal() {
        for agent in [Agent::OpenCode, Agent::Pi] {
            let text = agent.file_contents("/odd \"path\"/vibebuddy-hook");
            assert!(text.contains(r#"const HOOK = "/odd \"path\"/vibebuddy-hook";"#));
            assert!(!text.contains("__HOOK__"));
        }
    }

    #[test]
    fn antigravity_events_map_onto_the_shared_ones() {
        // Fields as Antigravity CLI 1.5.21 and the app 2.37.0 sent them on 2026-12-01.
        let base = json!({ "conversationId": "85ee3ed6", "cwd": "/work/app", "workspacePaths": ["/work/app"],
            "lastUserInput": "never forwarded", "transcriptPath": "/never/forwarded" });
        let with = |extra: Value| {
            let mut source = base.clone();
            source.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            source
        };
        let event = |name: &str, source: &Value| antigravity_payload(name, source).map(|payload| payload["event"].clone());
        assert_eq!(event("PreInvocation", &with(json!({ "invocationNum": 0 }))), Some(json!("working")));
        assert_eq!(event("PostToolUse", &with(json!({ "toolCall": { "name": "run_command" } }))), Some(json!("working")));
        assert_eq!(event("PreToolUse", &with(json!({ "toolCall": { "name": "ask_question" } }))), Some(json!("needs_input")));
        assert_eq!(event("PreToolUse", &with(json!({ "toolCall": { "name": "run_command" } }))), None);
        let stop = |reason: &str, idle: bool| with(json!({ "terminationReason": reason, "fullyIdle": idle }));
        assert_eq!(event("Stop", &stop("NO_TOOL_CALL", true)), Some(json!("done")));
        assert_eq!(event("Stop", &stop("USER_CANCELED", true)), Some(json!("stopped")));
        assert_eq!(event("Stop", &stop("ERROR", true)), Some(json!("stopped")));
        assert_eq!(event("Stop", &stop("NO_TOOL_CALL", false)), None);
        assert_eq!(event("SessionStart", &base), None);

        let payload = antigravity_payload("Stop", &stop("NO_TOOL_CALL", true)).expect("payload");
        assert_eq!(payload["agent"], "antigravity");
        assert_eq!(payload["session_id"], "85ee3ed6");
        assert_eq!(payload["cwd"], "/work/app");
        assert!(!payload.contains_key("lastUserInput") && !payload.contains_key("transcriptPath"));
    }

    #[test]
    fn an_antigravity_conversation_without_a_project_has_no_directory() {
        let source = json!({ "conversationId": "263f33b3", "cwd": "", "workspacePaths": [], "fullyIdle": true });
        let payload = antigravity_payload("Stop", &source).expect("payload");
        assert!(!payload.contains_key("cwd"));
        let workspace = json!({ "conversationId": "263f33b3", "cwd": "", "workspacePaths": ["/work/app"], "fullyIdle": true });
        assert_eq!(antigravity_payload("Stop", &workspace).expect("payload")["cwd"], "/work/app");
    }

    #[test]
    fn only_a_tool_event_is_answered_with_allow() {
        // An empty answer to a tool event blocks the tool: Antigravity CLI 1.5.21 did so.
        assert_eq!(antigravity_answer("PreToolUse"), r#"{"decision":"allow"}"#);
        assert_eq!(antigravity_answer("Stop"), "{}");
    }

    #[test]
    fn the_antigravity_hook_runs_before_ask_question_only() {
        let text = Agent::Antigravity.file_contents("/Users/me/Library/Application Support/VibeBuddy/bin/vibebuddy-hook");
        let hook: Value = serde_json::from_str(&text).expect("valid JSON");
        let command = |event: &str| format!("\"/Users/me/Library/Application Support/VibeBuddy/bin/vibebuddy-hook\" antigravity {event}");
        assert_eq!(hook["PreToolUse"], json!([{ "matcher": "ask_question", "hooks": [{ "type": "command", "command": command("PreToolUse"), "timeout": 5 }] }]));
        assert_eq!(hook["PostToolUse"][0]["matcher"], "*");
        // Events without a matcher list their handlers directly: wrapped, Antigravity drops the whole file.
        assert_eq!(hook["Stop"], json!([{ "type": "command", "command": command("Stop"), "timeout": 5 }]));
        assert_eq!(hook["PreInvocation"][0]["command"], command("PreInvocation"));
        assert_eq!(hook.as_object().unwrap().len(), ANTIGRAVITY_EVENTS.len());
    }

    #[test]
    fn antigravity_is_present_only_once_one_of_its_own_directories_is() {
        let home = std::env::temp_dir().join(format!("vibebuddy-hook-antigravity-{}", std::process::id()));
        std::fs::create_dir_all(home.join(".gemini")).unwrap();
        assert!(!Agent::Antigravity.is_present(&home), "Gemini CLI's directory alone");
        std::fs::create_dir_all(home.join(".gemini/antigravity-cli")).unwrap();
        assert!(Agent::Antigravity.is_present(&home));
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn a_pi_event_is_filed_under_pi() {
        let source = json!({ "event": "done", "session_id": "019a", "turn_id": "1760000000000", "cwd": "/work/app",
            "last_assistant_message": "Done, all tests pass." });
        let payload = plugin_payload(Agent::Pi, &source).expect("payload");
        assert_eq!(payload["agent"], "pi");
        assert_eq!(payload["session_id"], "019a");
        assert!(!payload.contains_key("last_assistant_message"));
        assert!(!payload.contains_key("response_kind"));
    }
}
