# Handoff: spoken briefs (delete this file before the PR merges)

Written 2026-12-20 on the Mac Studio. The work goes on from a MacBook Pro with the box plugged in. Talk to dragon in Chinese; code, comments, commits and docs are in English.

## Goal

Better voice on VibeBuddy, in two parts dragon agreed to build together:

1. **Spoken briefs** (this branch): when an Agent starts to wait, the box says what it waits for, after the needs-input line. Read `docs/briefs.md` first; it is the design.
2. **Voice approval** (not started): answer a waiting Agent from the box. It comes after briefs, so nobody approves blind.

## Done on this branch

- Hook: `hook/src/brief.rs`, and `hook/src/main.rs` reads the daemon's answer and posts the brief when asked.
- Daemon: `daemon/src/brief.rs`, `POST /v1/briefs`, `briefs` in the config (off by default), `device.briefs` from the box's `BRIEFS 1` line.
- Docs: `docs/briefs.md`, the Brief term in `CONTEXT.md`, the privacy sections of both adapter docs, a section in `docs/protocol.md`.
- Tests: `cargo test` in `hook/` (77 pass) and in `daemon/` (468 pass, 3 ignored). No new clippy warnings.

Not checked: the hook against a running daemon, and anything on a box. The hook's port is fixed at 7331, which the installed App's daemon holds.

## Left to do, in order

1. **Firmware** (`firmware-rs/`): say `BRIEFS 1` after `DISPLAY READY BUILD`; play `brief.audio` after the line that is playing. Decide and write down what happens when the box is muted, in a voice command, in Pomodoro or Leisure, and when a second brief comes while one plays. The MP3 path of `voice.audio` is the model; today the box plays that audio only for the voice turn it recorded last (`firmware-rs/core/src/voice_command.rs`). Then finish the last paragraph of `docs/briefs.md`.
2. **Both Apps** (`app/` and `desktop/`): a switch for `briefs`, off by default, with text that says the Agent's words go to the speech provider, plus zh-Hans. Each App keeps its own copy of the config and writes the whole of it back, so until it knows `briefs`, any setting changed in the App turns briefs off. A box without `BRIEFS 1` needs a "update the firmware" hint (`device.briefs` in the status).
3. **ADR-0007**: lines are written in advance; a brief is not. Amend it, or add an ADR.
4. **End to end on the box**: turn `briefs` on (`PUT /v1/config`), set an ElevenLabs key, make Claude Code and Codex ask for approval and ask a question.
5. Open the PR. It needs a firmware release, and the App must tell old firmware apart (done through `BRIEFS 1`).

## Decisions dragon made

- The hook may hand over the tool call's `description` and the last paragraph of a reply that asks. Never the command.
- Off by default.
- Changing the firmware is agreed.
- The line plays first and the brief follows, so the alert is never late and a failed synthesis needs no fallback.

## Known limits

- When the last paragraph is a list of choices, the question is in the paragraph before, and the brief reads only the list.
- A tool call with no description is named only, and that sentence is always English.

## Findings for voice approval (measured 2026-12-20, Claude Code 2.1.353, codex-cli 0.179.0)

A hook's return value can steer a session; hooks are not one-way.

| Test | Claude Code | Codex |
| --- | --- | --- |
| `PermissionRequest` hook returns allow | the command runs | the command runs |
| `PermissionRequest` hook returns deny | the command doesn't run | the command doesn't run |
| `Stop` hook returns `{"decision":"block","reason":…}` | the Agent does what the reason says | the same |
| A hook that waits 150 s, timeout set to 600 | works | not tested |
| The terminal's own approval prompt while the hook waits | shown; a local answer wins | not shown until the hook returns |
| Typing while a `Stop` hook waits | queued until the hook returns | not tested |

- Allow: `{"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"allow"}}}`; deny has `"behavior":"deny","message":…`.
- A deny's message is not an instruction: Claude treats it as a tool result and refuses to follow it. Only a `Stop` reason carries an instruction.
- Steering through `Stop` means the hook must hang while it waits for the voice. Meanwhile the session shows "running Stop hook" and local typing is queued. Once the hook returns, the way in is closed, so a card that is done or idle can't be spoken to.
- The hooks' timeout is 2 s today. Waiting needs a longer one, which rewrites the user's hook config; Codex then asks the user to review the hook again.
- Not tested: the two desktop Apps.

dragon's idea for the box: a tap on a task card opens the session (as K2 does), a double tap records and sends to that session. Open question for dragon: when an Agent asked a question and stopped, should the hook hang to wait for a voice answer? One middle way: only when the box is on the Relay, so nobody is at the computer.

## Findings on subscriptions (for starting new sessions by voice)

- The resident session has three tools (`speak`, `list_activities`, `search_memories`). ADR-0017 says it starts and messages Sessions; that part was never built.
- T3 Code runs the user's own `claude` through the Agent SDK (`pathToClaudeCodeExecutable`, the `claude_code` system prompt preset, the user's own settings), never touches the login, and so uses the user's subscription.
- Anthropic's legal page forbids third parties to offer Claude.ai login or to route requests through plan credentials, but doesn't stop "an end user from signing in to the unmodified Claude Code binary with their own Claude subscription". The Agent SDK overview has a stricter sentence, so this is grey.
- So: starting the user's own Claude Code for the user's own work can likely use the subscription. The resident session (our prompt, our config dir, tools off) stays on an API key. Never read `.credentials.json`, never call Anthropic ourselves. ADR-0017's wording is stricter than the terms and may be revised.
- Codex's app-server may reuse the ChatGPT login; OpenAI allows it.

## Mind

- The box and the App in `/Applications` are shared by several sessions. Ask dragon before each flash and before quitting or reinstalling the App.
- A daemon started from a build opens the box's port.
- Billing today: voice with the user's own keys is free and so is the local network; only the Relay is paid. "Voice control over Wi-Fi" earns nothing unless the tiers change.
