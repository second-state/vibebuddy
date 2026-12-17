//! Maps the agents without a session link (OpenCode, GitHub Copilot CLI, Pi, Antigravity) onto the generic activity
//! model. Their hook already turned each agent's events into the same five, so one adapter serves them all.
//! A tool VibeBuddy doesn't know sends the same events as `external`, with the card's two lines (#321).

use serde::Deserialize;
use vibebuddy_protocol::Event;

use crate::activity::{
    ActivityId, ActivitySource, ActivityStatus, ActivityTracker, RexBlock, Surface, TmuxPane, card_title, display_title,
    project_name,
};
use crate::session_titles::{SessionTitles, git_branch};

#[derive(Debug, Default, Deserialize)]
pub struct AgentHook {
    pub agent: String,
    pub session_id: String,
    /// The turn, when the agent names it (OpenCode's prompt message, Pi's agent run); otherwise a turn is the session's latest.
    #[serde(default)]
    pub turn_id: Option<String>,
    pub event: String,
    #[serde(default)]
    pub cwd: Option<String>,
    /// The card's first line, from an `external` tool.
    #[serde(default)]
    pub title: Option<String>,
    /// The card's gray line, from an `external` tool.
    #[serde(default)]
    pub subtitle: Option<String>,
    #[serde(default)]
    pub response_kind: Option<String>,
    #[serde(default)]
    pub surface: Option<String>,
    #[serde(default)]
    pub host_bundle_id: Option<String>,
    #[serde(default)]
    pub host_ttys: Option<Vec<String>>,
    #[serde(default)]
    pub tmux_socket: Option<String>,
    #[serde(default)]
    pub tmux_pane: Option<String>,
    #[serde(default)]
    pub host_focus_url: Option<String>,
    #[serde(default)]
    pub rex_server: Option<String>,
    #[serde(default)]
    pub rex_block: Option<String>,
    #[serde(default)]
    pub host_pids: Option<Vec<u32>>,
}

/// What a tool VibeBuddy doesn't know calls itself. Its cards show the text it sends, under one icon for all such tools.
const EXTERNAL: &str = "external";

/// The task card prefix and the title used without a working directory, per agent. Anything else is refused,
/// so the box never shows a name a local process made up.
fn card_names(agent: &str) -> Option<(&'static str, &'static str)> {
    match agent {
        "opencode" => Some(("OC:", "OPENCODE")),
        "copilot" => Some(("CP:", "COPILOT")),
        "pi" => Some(("PI:", "PI")),
        "antigravity" => Some(("AG:", "ANTIGRAVITY")),
        EXTERNAL => Some(("EX:", "EXTERNAL")),
        _ => None,
    }
}

pub fn apply(tracker: &mut ActivityTracker, titles: &mut SessionTitles, hook: AgentHook) -> Option<Event> {
    let (prefix, fallback) = card_names(&hook.agent)?;
    tracker.note_workspace(hook.cwd.as_deref());
    let id = activity_id(&hook);
    let cwd = hook.cwd.as_deref();
    let project = project_name(cwd);
    // First line: the title the Antigravity app gave the conversation, else the branch, else the project name.
    let session_title = (hook.agent == "antigravity").then(|| titles.antigravity(&hook.session_id)).flatten();
    // An external tool's card shows the two lines the tool sent, and keeps them through events that carry none.
    let external = hook.agent == EXTERNAL;
    let given = |line: &Option<String>| line.clone().filter(|_| external);
    let kept = if external && hook.title.is_none() { tracker.title(&id) } else { None };
    let title = kept.unwrap_or_else(|| {
        card_title(prefix, &[given(&hook.title), session_title, cwd.and_then(git_branch)], project.as_deref(), fallback)
    });
    let subtitle = given(&hook.subtitle);
    if subtitle.is_some() || !external || !tracker.has_activity(&id) {
        tracker.note_project(&id, &display_title("", subtitle.or(project).as_deref().unwrap_or(fallback), fallback));
    }
    let source = ActivitySource::Cli {
        agent: hook.agent.clone(),
        session_id: hook.session_id.clone(),
        surface: Surface::from_hook(
            hook.surface.as_deref(),
            hook.host_bundle_id.clone(),
            hook.host_ttys.clone(),
            TmuxPane::from_hook(hook.tmux_socket.clone(), hook.tmux_pane.clone()),
            hook.host_focus_url.clone(),
            RexBlock::from_hook(hook.rex_server.clone(), hook.rex_block.clone()),
            hook.host_pids.clone(),
            None,
        ),
    };
    let mut event = match hook.event.as_str() {
        "working" => {
            // A new turn replaces the previous one; repeats within the turn only keep it alive.
            if !tracker.has_activity(&id) {
                tracker.clear_turns(&id.session_id);
            }
            tracker.observe(&id, &title, ActivityStatus::Working)
        }
        "needs_input" => tracker.require_input(&id, &title),
        "done" if hook.response_kind.as_deref() == Some("input_required") => tracker.require_input(&id, &title),
        "done" => tracker.finish(&id, &title),
        // Interrupted or failed: neither a success nor something to wait on.
        "stopped" => tracker.discard(&id, "STOPPED"),
        "session_end" => tracker.discard_session(&id.session_id, "ALL QUIET"),
        _ => None,
    };
    tracker.associate_source(&id, source);
    if let Some(event) = event.as_mut() {
        tracker.refresh_cards(event);
    }
    event
}

/// What Antigravity CLI's log shows and its hooks don't (`antigravity_log`): the turn waits on the user's approval,
/// or the user canceled it. It only moves a turn the hooks started, keeping its title and where K2 goes.
pub fn apply_log(tracker: &mut ActivityTracker, session_id: &str, waiting: bool) -> Option<Event> {
    let hook = AgentHook { agent: "antigravity".to_owned(), session_id: session_id.to_owned(), ..AgentHook::default() };
    let id = activity_id(&hook);
    let title = tracker.title(&id)?;
    let mut event = if waiting { tracker.require_input(&id, &title) } else { tracker.discard(&id, "STOPPED") };
    if let Some(event) = event.as_mut() {
        tracker.refresh_cards(event);
    }
    event
}

fn activity_id(hook: &AgentHook) -> ActivityId {
    let session_id = format!("{}:{}", hook.agent, hook.session_id);
    let key = match hook.turn_id.as_deref() {
        Some(turn) => format!("{session_id}:{turn}"),
        None => session_id.clone(),
    };
    ActivityId { session_id, key }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hook(agent: &str, event: &str, turn: Option<&str>) -> AgentHook {
        serde_json::from_value(serde_json::json!({
            "agent": agent, "session_id": "ses_1", "turn_id": turn, "event": event, "cwd": "/work/vibe-buddy",
        }))
        .expect("hook")
    }

    #[test]
    fn a_turn_is_announced_once_when_it_ends() {
        let mut tracker = ActivityTracker::default();
        assert!(apply(&mut tracker, &mut SessionTitles::disabled(), hook("opencode", "working", Some("msg_1"))).is_some());
        apply(&mut tracker, &mut SessionTitles::disabled(), hook("opencode", "working", Some("msg_1")));
        let done = apply(&mut tracker, &mut SessionTitles::disabled(), hook("opencode", "done", Some("msg_1"))).expect("announced");
        assert_eq!(done.event, "task.done");
        // OpenCode reports idle again without a new prompt: nothing more to say.
        assert!(apply(&mut tracker, &mut SessionTitles::disabled(), hook("opencode", "done", Some("msg_1"))).is_none_or(|event| event.event != "task.done"));
    }

    #[test]
    fn a_question_at_the_end_of_the_turn_waits_on_the_user() {
        let mut tracker = ActivityTracker::default();
        apply(&mut tracker, &mut SessionTitles::disabled(), hook("copilot", "working", None));
        let mut asking = hook("copilot", "done", None);
        asking.response_kind = Some("input_required".to_owned());
        let event = apply(&mut tracker, &mut SessionTitles::disabled(), asking).expect("event");
        assert_ne!(event.event, "task.done");
    }

    #[test]
    fn an_interrupted_turn_is_not_announced_as_done() {
        let mut tracker = ActivityTracker::default();
        apply(&mut tracker, &mut SessionTitles::disabled(), hook("opencode", "working", Some("msg_1")));
        apply(&mut tracker, &mut SessionTitles::disabled(), hook("opencode", "stopped", Some("msg_1")));
        let after = apply(&mut tracker, &mut SessionTitles::disabled(), hook("opencode", "done", Some("msg_1")));
        assert!(after.is_none_or(|event| event.event != "task.done"));
    }

    #[test]
    fn the_source_is_the_agents_session_in_its_terminal() {
        let mut tracker = ActivityTracker::default();
        let mut working = hook("opencode", "working", Some("msg_1"));
        working.surface = Some("host".to_owned());
        working.host_bundle_id = Some("com.mitchellh.ghostty".to_owned());
        working.host_ttys = Some(vec!["ttys016".to_owned()]);
        apply(&mut tracker, &mut SessionTitles::disabled(), working);
        assert_eq!(
            tracker.focus_source(),
            Some(ActivitySource::Cli {
                agent: "opencode".to_owned(),
                session_id: "ses_1".to_owned(),
                surface: Surface::Host {
                    bundle_id: "com.mitchellh.ghostty".to_owned(),
                    ttys: vec!["ttys016".to_owned()],
                    tmux: None,
                    focus_url: None,
                    rex: None,
                },
            })
        );
    }

    #[test]
    fn the_log_moves_only_a_turn_the_hooks_started() {
        let mut tracker = ActivityTracker::default();
        assert!(apply_log(&mut tracker, "ses_1", true).is_none(), "no hooks, no card");
        let mut working = hook("antigravity", "working", None);
        working.surface = Some("host".to_owned());
        working.host_bundle_id = Some("com.mitchellh.ghostty".to_owned());
        apply(&mut tracker, &mut SessionTitles::disabled(), working);
        let waiting = apply_log(&mut tracker, "ses_1", true).expect("waiting");
        assert_eq!(waiting.event, "agent.input_required");
        assert!(waiting.title.as_deref().is_some_and(|title| title.starts_with("AG:")));
        assert!(matches!(tracker.focus_source(), Some(ActivitySource::Cli { surface: Surface::Host { .. }, .. })));
        // Approved: the tool runs and the hooks take over again.
        apply(&mut tracker, &mut SessionTitles::disabled(), hook("antigravity", "working", None));
        let canceled = apply_log(&mut tracker, "ses_1", false);
        assert!(canceled.is_none_or(|event| event.event != "task.done"));
        assert!(apply_log(&mut tracker, "ses_1", true).is_none(), "the canceled turn is over");
    }

    #[test]
    fn an_antigravity_card_shows_the_title_the_app_gave_the_conversation() {
        let dir = std::env::temp_dir().join(format!("vibebuddy-antigravity-titles-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("conversation_summaries.db");
        let connection = rusqlite::Connection::open(&db).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE conversation_summaries (conversation_id TEXT PRIMARY KEY, title TEXT NOT NULL DEFAULT '');
                 INSERT INTO conversation_summaries VALUES ('ses_1', 'Tool Use And Shell Execution'), ('ses_2', '');",
            )
            .unwrap();
        let mut titles = SessionTitles::with_antigravity_db(db);
        let mut tracker = ActivityTracker::default();
        let mut app = hook("antigravity", "working", None);
        app.cwd = None;
        let event = apply(&mut tracker, &mut titles, app).expect("event");
        assert!(event.title.as_deref().is_some_and(|title| title.starts_with("AG:") && title.to_uppercase().contains("TOOL USE")), "{:?}", event.title);
        // A conversation with no title (the CLI's) keeps the project name; other agents never look.
        let mut cli = hook("antigravity", "working", None);
        cli.session_id = "ses_2".to_owned();
        let event = apply(&mut tracker, &mut titles, cli).expect("event");
        assert!(event.title.as_deref().is_some_and(|title| title.contains("VIBE-BUDDY")), "{:?}", event.title);
        let event = apply(&mut ActivityTracker::default(), &mut titles, hook("copilot", "working", None)).expect("event");
        assert!(event.title.as_deref().is_some_and(|title| title.contains("VIBE-BUDDY")), "{:?}", event.title);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_external_tool_card_shows_the_lines_the_tool_sent() {
        let external = |event: &str, title: Option<&str>, subtitle: Option<&str>| -> AgentHook {
            serde_json::from_value(serde_json::json!({
                "agent": "external", "session_id": "chat_1", "event": event, "title": title, "subtitle": subtitle,
            }))
            .expect("hook")
        };
        let mut tracker = ActivityTracker::default();
        let mut titles = SessionTitles::disabled();
        let working = apply(&mut tracker, &mut titles, external("working", Some("Plan the launch"), Some("Marketing"))).expect("event");
        assert_eq!(working.title.as_deref(), Some("EX:PLAN THE LAUNCH"));
        assert_eq!(working.extra["tasks"][0]["agent"], "external");
        assert_eq!(working.extra["tasks"][0]["project"], "MARKETING");
        // An event without the lines keeps the card as it is.
        let done = apply(&mut tracker, &mut titles, external("done", None, None)).expect("event");
        assert_eq!(done.event, "task.done");
        assert_eq!(done.title.as_deref(), Some("EX:PLAN THE LAUNCH"));
        assert_eq!(done.extra["tasks"][0]["project"], "MARKETING");
        // The lines are an external tool's to give: an agent VibeBuddy knows keeps its own.
        let mut posing = hook("opencode", "working", None);
        posing.title = Some("Made up".to_owned());
        let event = apply(&mut ActivityTracker::default(), &mut titles, posing).expect("event");
        assert!(event.title.as_deref().is_some_and(|title| title.starts_with("OC:") && !title.contains("MADE UP")), "{:?}", event.title);
    }

    #[test]
    fn an_external_tool_card_without_lines_says_so() {
        let bare: AgentHook =
            serde_json::from_value(serde_json::json!({ "agent": "external", "session_id": "chat_1", "event": "working" })).expect("hook");
        let event = apply(&mut ActivityTracker::default(), &mut SessionTitles::disabled(), bare).expect("event");
        assert_eq!(event.title.as_deref(), Some("EX:EXTERNAL"));
    }

    #[test]
    fn the_end_of_a_session_takes_its_cards_away() {
        let mut tracker = ActivityTracker::default();
        let mut titles = SessionTitles::disabled();
        apply(&mut tracker, &mut titles, hook("opencode", "working", Some("msg_1")));
        // A new turn replaces the session's previous one.
        apply(&mut tracker, &mut titles, hook("opencode", "working", Some("msg_2")));
        assert_eq!(tracker.report().activities.len(), 1);
        apply(&mut tracker, &mut titles, hook("opencode", "session_end", None));
        assert!(tracker.report().activities.is_empty());
    }

    #[test]
    fn an_unknown_agent_is_refused() {
        let mut tracker = ActivityTracker::default();
        assert!(apply(&mut tracker, &mut SessionTitles::disabled(), hook("made-up", "working", None)).is_none());
        assert_eq!(tracker.focus_source(), None);
    }
}
