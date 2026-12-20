//! What a spoken brief says about a wait: the Agent's own description of the tool call it wants approved, or the
//! paragraph of its reply that asks the user something. This is the only text of a session that leaves the hook,
//! and only when the daemon asks for it in its answer to the event (docs/briefs.md).

use serde_json::{Map, Value};

use crate::filter::{final_paragraph, requires_user_input};

pub const ENDPOINT: &str = "http://127.0.0.1:7331/v1/briefs";
/// The most characters of text a brief carries; longer text is cut, with an ellipsis.
const MAX_CHARS: usize = 300;

/// The brief for one Claude Code or Codex hook event; None when the event isn't a wait or has nothing to say.
/// A tool call's command and arguments never go: only the tool's name and the description the Agent wrote.
pub fn payload(agent: &str, source: &Value) -> Option<Map<String, Value>> {
    let source = source.as_object()?;
    let mut payload = Map::new();
    match source.get("hook_event_name")?.as_str()? {
        "PermissionRequest" => {
            let tool = source.get("tool_name").and_then(Value::as_str).map(str::trim).filter(|tool| !tool.is_empty());
            let description = source
                .get("tool_input")
                .and_then(|input| input.get("description"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|description| !description.is_empty());
            if tool.is_none() && description.is_none() {
                return None;
            }
            payload.insert("kind".to_owned(), "permission".into());
            if let Some(tool) = tool {
                payload.insert("tool".to_owned(), cut(tool).into());
            }
            if let Some(description) = description {
                payload.insert("text".to_owned(), cut(description).into());
            }
        }
        "Stop" => {
            let message = source.get("last_assistant_message").and_then(Value::as_str)?;
            if !requires_user_input(Some(message)) {
                return None;
            }
            payload.insert("kind".to_owned(), "question".into());
            payload.insert("text".to_owned(), cut(final_paragraph(message)?).into());
        }
        _ => return None,
    }
    payload.insert("agent".to_owned(), agent.into());
    Some(payload)
}

fn cut(text: &str) -> String {
    match text.char_indices().nth(MAX_CHARS) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_permission_brief_carries_the_description_and_never_the_command() {
        let brief = payload(
            "claude",
            &json!({
                "session_id": "s1", "hook_event_name": "PermissionRequest", "tool_name": "Bash",
                "tool_input": {"command": "curl -H 'Authorization: sk-secret' example.com", "description": "Fetch the status page"},
                "transcript_path": "/Users/someone/x.jsonl", "cwd": "/work/secret-project",
            }),
        )
        .expect("a brief");
        assert_eq!(
            Value::Object(brief),
            json!({"agent": "claude", "kind": "permission", "tool": "Bash", "text": "Fetch the status page"})
        );
    }

    #[test]
    fn a_tool_without_a_description_is_named_only() {
        let brief = payload(
            "codex",
            &json!({"hook_event_name": "PermissionRequest", "tool_name": "Edit", "tool_input": {"file_path": "/work/a.rs"}}),
        )
        .expect("a brief");
        assert_eq!(Value::Object(brief), json!({"agent": "codex", "kind": "permission", "tool": "Edit"}));
    }

    #[test]
    fn a_question_brief_is_the_last_paragraph_only() {
        let brief = payload(
            "claude",
            &json!({"hook_event_name": "Stop", "last_assistant_message": "I changed three files in the billing module.\n\nShould I also update the tests?"}),
        )
        .expect("a brief");
        assert_eq!(
            Value::Object(brief),
            json!({"agent": "claude", "kind": "question", "text": "Should I also update the tests?"})
        );
    }

    #[test]
    fn a_reply_that_asks_nothing_and_other_events_have_no_brief() {
        assert!(payload("claude", &json!({"hook_event_name": "Stop", "last_assistant_message": "All done, tests pass."})).is_none());
        assert!(payload("claude", &json!({"hook_event_name": "UserPromptSubmit", "prompt": "is this ok?"})).is_none());
        assert!(payload("claude", &json!({"hook_event_name": "PostToolUse", "tool_name": "Bash"})).is_none());
        assert!(payload("claude", &json!({"hook_event_name": "PermissionRequest"})).is_none());
    }

    #[test]
    fn long_text_is_cut_at_a_character() {
        let brief = payload(
            "claude",
            &json!({"hook_event_name": "Stop", "last_assistant_message": format!("{}吗？", "好".repeat(400))}),
        )
        .expect("a brief");
        let text = brief["text"].as_str().unwrap();
        assert_eq!(text.chars().count(), MAX_CHARS + 1);
        assert!(text.ends_with('…'));
    }
}
