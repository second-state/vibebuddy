# Handoff: spoken briefs (delete this file before the PR merges)

Written 2026-12-20, updated 2026-12-29 on the Mac Studio. What is left is the test on the box, which can only be plugged into the MacBook Pro. The branch is `claude/project-thread-6jp47f`; `feat/spoken-briefs` is its older half. Talk to dragon in Chinese; code, comments, commits and docs are in English.

## Goal

Better voice on VibeBuddy, in two parts dragon agreed to build together:

1. **Spoken briefs** (this branch): when an Agent starts to wait, the box says what it waits for, after the needs-input line. Read `docs/briefs.md` first; it is the design.
2. **Voice approval** (not started): answer a waiting Agent from the box. It comes after briefs, so nobody approves blind.

## Done on this branch

- Hook: `hook/src/brief.rs`, and `hook/src/main.rs` reads the daemon's answer and posts the brief when asked.
- Daemon: `daemon/src/brief.rs`, `POST /v1/briefs`, `briefs` in the config (off by default), `device.briefs` from the box's `BRIEFS 1` line.
- Docs: `docs/briefs.md`, the Brief term in `CONTEXT.md`, the privacy sections of both adapter docs, a section in `docs/protocol.md`.
- Tests: `cargo test` in `hook/` (77 pass) and in `daemon/` (468 pass, 3 ignored). No new clippy warnings.

- Firmware: reports `BRIEFS 1`, plays `brief.audio`, and follows the rules in `docs/briefs.md`, "On the box".
- Both Apps: the switch "Say what an Agent is waiting for" (General), zh-Hans, and the firmware hint.
- ADR-0028.
- On the Mac Studio, 2026-12-28: all workspace tests, the Mac App's build and SelfTest, and the localization check pass; the device firmware builds.

Not checked: the hook against a running daemon, anything on a box, and the `vibeplay-app` tests.

## Left to do, in order

1. Test on the box, below.
2. Fix what it finds, then run `cargo test --workspace` and the `vibeplay-app` tests.
3. Delete this file and open the PR when dragon asks. It needs a firmware release.

## Test on the box (MacBook Pro)

### Set up

The box and the App in `/Applications` are shared: look at the running sessions and ask dragon before steps 3 and 4.

1. Check out `claude/project-thread-6jp47f`.
2. Install the tools the README names under "Firmware" and "The app": the Xtensa toolchain, espflash, esptool and cargo-about.
3. Quit the VibeBuddy App, so its daemon frees the port. Plug in the box's `USB-SLAVE` port and find it with `ls /dev/cu.usbmodem*`. Run `just flash <port>`.
4. Run `just install`. It replaces the App in `/Applications` with this branch's App and daemon, and opens it. Note the version it replaces, to put it back later.
5. Check that Claude Code and Codex are set up on the Agents page. The App copies its own hook into place at each launch. If Codex asks to review its hooks, accept there.
6. Set an ElevenLabs key under Your own keys (General). Wear a Character with an ElevenLabs voice, or the robot.
7. Turn on "Say what an Agent is waiting for". Don't use `PUT /v1/config` with only `briefs`: it replaces the whole config.

Watch the log during the test:

```bash
tail -f ~/Library/Logs/VibeBuddy/vibebuddyd.log | grep -i brief
```

A good brief gives `BRIEF PLAYS <n>` from the box and `brief spoken` from the daemon.

### Check

| # | Do | Expect |
| --- | --- | --- |
| 1 | `curl -s 127.0.0.1:7331/v1/status` | `device.briefs` is `true`; the General page shows no firmware hint |
| 2 | Claude Code: have it run a shell command that needs approval | The line, then "Claude Code asks for approval: …" with the description, never the command |
| 3 | Claude Code: have it end its reply with a question | The line, then "Claude Code asks: …" |
| 4 | Codex: the same two | The same, with "Codex" |
| 5 | Repeat 3 in Chinese | "Claude Code 问：…" |
| 6 | Mute (K2 long) while a brief is spoken, then unmute | It stops and doesn't come back |
| 7 | Cause a wait while muted | `BRIEF DROPPED`, silence |
| 8 | K2 short while a brief is spoken; again with a tap on the task card | It stops, and the session opens |
| 9 | Hold K0 for a voice command while a brief is spoken (voice commands on) | It stops; the recording doesn't have it |
| 10 | Two sessions wait within a second or two | Both briefs are heard whole or cut by a line, never mixed |
| 11 | Pomodoro and Leisure: cause a wait in each | The line and the brief play |
| 12 | Restart the daemon (Advanced), then cause a wait | The brief plays: the count starts at 1 again |
| 13 | Change another setting in the App, then look at the switch | Still on |
| 14 | Turn the switch off, cause a wait | The line only, no `BRIEF` in the log |
| 15 | Listen on the cable, then on Wi-Fi | No gaps or noise. Note how long after the line the brief starts |

For each failure, write down the row, the time, and the log lines around it. The log has no brief text by design.

### Afterwards

The box stays on the development firmware (dragon agreed). Put the release App back if dragon wants it.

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
