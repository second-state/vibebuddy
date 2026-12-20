# Spoken briefs

When an Agent starts to wait for the user, the box plays the Character's needs-input line. With briefs on, the box then says what the Agent waits for: the tool call it wants approved, or the question it asked. See "Brief" in [`CONTEXT.md`](../CONTEXT.md).

Briefs are off by default. They work for Claude Code and Codex.

Status: the hook and the daemon are done. The firmware, the switch in both Apps and the change to ADR-0007 are not. Until a box reports `BRIEFS 1`, nothing here changes what the hook sends or what the box plays.

## What is said

No model is called. The text is the Agent's own, in a fixed sentence:

| Wait | Text | Sentence |
| --- | --- | --- |
| `PermissionRequest`, the tool call has a `description` | `tool_input.description` | `Claude Code asks for approval: <description>` |
| `PermissionRequest`, no `description` | `tool_name` | `Claude Code asks for approval to use <tool>.` |
| `Stop` that waits for an answer | the last paragraph of `last_assistant_message` | `Claude Code asks: <paragraph>` |

- The sentence is Chinese (`请你批准：`, `问：`) when the text has Chinese characters.
- The hook cuts the text at 300 characters.
- The daemon removes `*` and `` ` `` and joins the lines.
- The brief is spoken in the voice of the Character the box wears, through the same synthesis as a spoken reply ([`resident-session.md`](resident-session.md), "Speech synthesis"). Without a key or a voice service for that voice, there is no brief.

Limit: when the last paragraph is a list of choices, the question is in the paragraph before it, and the brief reads only the list.

## Privacy

With briefs on, the hook sends the daemon the text in the table, and the daemon sends the sentence to the speech provider of the Character's voice (ElevenLabs or Volcano Engine, with the user's own key, or the voice service). A description can name files or projects.

- A tool call's command and its other arguments never leave the hook. Neither does the prompt, the transcript path, or any paragraph but the last.
- The text leaves the hook only after the daemon asks for it. The daemon asks only when all of these hold: the `briefs` setting is on, the linked box reported `BRIEFS 1`, the Character's voice can be spoken, and the event makes the box play the needs-input line.
- The daemon checks the same conditions again when the text arrives, and answers 409 when they don't hold.
- The daemon doesn't log the text.

## Between the hook and the daemon

1. The hook posts the event to `/v1/claude-hooks` or `/v1/codex-hooks`, as before.
2. The daemon's answer carries `"brief": true` when it wants the text.
3. The hook then posts `{"agent","kind","tool"?,"text"?}` to `POST /v1/briefs`. `agent` is `claude` or `codex`; `kind` is `permission` or `question`.
4. The daemon answers 202 and speaks the brief, 409 when briefs are off, or 400 when there is nothing to say.

The setting is `briefs` in `GET`/`PUT /v1/config`, `false` by default. `GET /v1/status` has `device.briefs`: whether the linked box plays them.

## Between the daemon and the box

- The box says `BRIEFS 1` after each `DISPLAY READY BUILD` when its firmware plays briefs.
- The daemon sends the brief's audio after the state event that carries the needs-input line:
  - `{"version":1,"event":"brief.audio","brief":<n>,"seq":<n>,"data":"<base64>"}`: the next bytes of an MP3 stream, in the format of `voice.audio` ([`protocol.md`](protocol.md), "Voice commands"), at most 768 base64 characters. `brief` counts up from 1 for each brief; `seq` counts from 0.
  - `{"version":1,"event":"brief.audio","brief":<n>,"seq":<n>,"end":true}`: that brief's audio is over. With `"error":"synthesis"`, it was cut short.
- Briefs are sent one after another, in the order the waits came.

The box plays a brief after the line that is playing. What it does when muted, in a voice command, or in another mode is the firmware's to decide and is not written yet.
