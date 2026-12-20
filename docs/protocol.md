# VibeBuddy Protocol v1

VibeBuddy Protocol is the application protocol between `vibebuddyd` and a VibeBuddy device. v1 uses UTF-8 NDJSON; the transport is responsible for delivering the byte stream reliably, and the protocol doesn't depend on any particular serial port name.

## Framing

- Each message is one JSON object terminated by a single LF (`\n`).
- Receivers also accept CRLF (`\r\n`), but senders always use LF.
- Blank lines are ignored.
- A single JSON message is at most 4608 bytes, excluding the line terminator, so a firmware chunk fits one (see Firmware and Character packs over the link); firmware that doesn't report `TRANSFER 1` takes at most 1024. Anything longer is dropped as a whole line and answered with `ERROR input_too_large`.
- v1 doesn't support JSON spanning multiple lines, JSON arrays, or multiple JSON objects on one line.

## Envelope

Every message must include:

- `version`: an integer; in v1 it must equal `1`.
- `event`: a non-empty string.

Fields such as `id`, `title` and `message` are used by specific events. Stage 1 doesn't require `id`, so the Hello below is a valid message:

```json
{"version":1,"event":"task.done","title":"Hello"}
```

Receivers ignore unknown fields, so older firmware accepts newly added optional fields. An unknown `event` must still go through framing and envelope parsing; Stage 1 firmware prints its name and doesn't break the connection just because the event isn't implemented yet. An unrecognized `version` gets `ERROR unsupported_version` and must not be handled as a best guess at v1.

## Direction

The first batch of Mac-to-device events:

- `task.start`
- `task.done`
- `task.error`

What the current firmware recognizes:

- `task.start`: working; no voice.
- `agent.input_required`: needs user input; plays the needs-input line ("Hey, I need you for a sec." in the built-in voice) once.
- `task.done`: done; plays the done line ("All done!") once; after 5 seconds it goes back to the cards in `tasks` that are still open, or to idle when none are.
- `task.error` / `agent.blocked`: failed; plays the failed line ("Uh-oh, something went wrong.") once.
- `agent.idle`: back to idle; no voice.
- `device.heartbeat`: proves the link is alive; not displayed, no diagnostic line echoed, no voice.

`vibebuddyd` may attach a `tasks` array of up to 6 items, with `tasks_total`, the number of activities in all, sent or not. Items waiting for input come first, then the rest in reverse order of most recent activity, and the device draws task cards in the order given, three a page (#155). Older firmware draws the first three:

```json
{"version":1,"event":"task.start","title":"GAMMA","tasks":[{"title":"GAMMA","status":"working","elapsed_s":75},{"title":"BETA","status":"input_required","elapsed_s":900}],"stats":["7 DONE","4 ASKS","1H23 BUSY"]}
```

Each item contains `id`, `agent`, `title`, `status` and `elapsed_s`, with optional `project`; `agent` names the card's agent as the status API does (`claude-code`, `codex`, `github-actions`, `opencode`, `copilot`, `pi`, `antigravity`, `external` for a tool that sends cards of its own, or `unknown` while its source isn't known), and firmware that has an icon for it draws the icon in place of the title's prefix; `id` is eight hex digits that stay the same for an activity as long as it lasts, which a box with a touchscreen sends back when its card is tapped (see `focus` below); the current status values are `working`, `input_required`, `done` and `failed`. `title` is the card's first line: the name the agent gave the session itself (the Claude app's session title, Codex's thread name) or the branch name, falling back to the project name only when neither exists. `project` is the project name, which the device draws on the second line unless it duplicates the title. Older firmware ignores `tasks`, `project`, `id`, `agent` and `tasks_total` under the v1 rules. Future events may include `task.progress`, `task.cancelled`, `agent.waiting`, `message`, `system` and `device.status`.

`elapsed_s` is the number of seconds since the activity entered its **current state**, not since the previous event: a working card answers "how long has this turn been running", and a card waiting for input answers "how long has it been waiting". The device keeps counting on its own after receiving it, because `vibebuddyd` deduplicates and sends nothing while the visible state is unchanged, yet the number on screen has to keep ticking. And precisely because of deduplication, `elapsed_s` and `stats` are stamped onto the event only after deduplication; putting them in the snapshot would turn every tool event into a redraw, constantly knocking the working animation back to its first frame.

An event with the state and title the box already shows (`task.start` or `agent.input_required`) only brings the cards up to date. While a task waits for an answer, every change to the other cards comes as `agent.input_required` again, so the box keeps the open menu, the cards' page and the animation for such an event; a new state or title is news, which starts from the first page.

`stats` holds up to 3 lines of today's stats, which the idle screen cycles through. It's sent with every state event, not just `agent.idle`: after `task.done` the device returns to idle on its own, and that is exactly the moment the user glances over, so the cached stats must already include the task that just finished. Counts reset at each local calendar day and are persisted to `~/Library/Application Support/VibeBuddy/stats.json`; otherwise every daemon restart would zero the numbers that the screen labels as "today".

When a background task finishes but the screen still needs to show other active tasks, `vibebuddyd` attaches `"announcement":"done"` to the current state event. This is a one-shot voice notification that doesn't change the screen state; `announcement_id` identifies the corresponding turn. When the device receives it, it queues the done line to play once. Failures take the same path with `"announcement":"failed"`, playing the failed line once.

A done or needs-input announcement may carry `"occasion"`, naming a special occasion that changes only which pool of the Character's lines the box draws from: `first_done`, `milestone` or `late_night_done` on a done, `late_night_input` on a needs input (see [`characters.md`](characters.md)). The device ignores an occasion that doesn't belong to the announcement, and older firmware ignores the field and plays the ordinary line.

The first time the link comes up on a local calendar day, once the firmware has reported its build, `vibebuddyd` sends the daily greeting. It changes nothing on screen and isn't agent activity; only the three greetings may be said this way:

```json
{"version":1,"event":"buddy.say","occasion":"greeting_morning"}
```

When a change in aggregated tasks only requires redrawing an existing waiting-for-input state, `vibebuddyd` attaches `"suppress_audio":true`. The device keeps showing `agent.input_required` but doesn't replay the alert it already played. A one-shot `announcement` takes precedence over this field.

`vibebuddyd` sends a heartbeat every 5 seconds, carrying its own build identifier, the local hour and the local date:

```json
{"version":1,"event":"device.heartbeat","build":"9b642af 2026-09-14 17:41","hour":14,"day":20260915}
```

`build` is `git describe --always --tags --dirty` plus the binary's timestamp. It's repeated with every heartbeat instead of sent once in a handshake, because the device can restart at any time and a one-time handshake would get lost. The device redraws only when the value changes; otherwise it would refresh the screen every 5 seconds. `hour` is the Mac's local hour, which Leisure mode uses to tell day from night; `day` is the local date as YYYYMMDD, which resets Pomodoro's daily record. The device has no clock, and shouldn't connect to Wi-Fi just for this. When an older daemon doesn't send these fields, the device assumes daytime and never rolls over the day.

When writing to the BOX's CH343 UART bridge, the Mac writes in segments paced to line speed (waiting for each 128 bytes to drain before writing the next): this bridge can't take more than about two hundred bytes of continuous data at once, and it scrambles the content while keeping the length unchanged. The native USB port gets whole frames.

The device only displays the build identifier; it doesn't compare it with its own firmware identifier. The two sides ship on different schedules anyway, so treating a mismatch as a warning would only produce a constant stream of false alarms. When the field is missing the device shows `?`, which means the other end is an older daemon that doesn't send it yet.

If the device receives **no** message of any kind for more than 15 seconds, it considers the link lost, overlays `NO LINK` and turns the screen gray; any valid line restores it. The check is based on all messages, not just heartbeats, because when things are busy the real events alone prove the link is alive. The firmware doesn't print an `EVENT` diagnostic line for heartbeats; otherwise it would produce tens of thousands of log lines a day.

Device-to-Mac events use NDJSON as well, for example:

```json
{"version":1,"event":"button","button":"K2","action":"press"}
```

Currently only a K2 short press is reported, in every mode. K0 (Pomodoro), K1 (switch mode; long-press for the device menu, see [`device-menu.md`](device-menu.md)), a K2 long press (mute) and every key while the menu is open are consumed by the firmware itself and not reported. A short press counts only on release, because only on release do you know it wasn't the start of a long press, so reporting is deferred from press to release. See [`pomodoro.md`](pomodoro.md) for modes and Pomodoro, and [`leisure.md`](leisure.md) for Leisure. On receiving it, `vibebuddyd` picks a destination in this order: first, a task waiting for someone to answer (it's what the screen's main state shows, and it's blocking a person); next, the task most recently announced as finished (it has left the card stack and can no longer be seen on screen, whereas a task still running stays on screen and never needs K2 to find it); only then the newest work item. The destination is replaced by the next announcement, with no time window: the whole point of this device is that you're away from the computer, and expiring the destination on a wall clock would assume the user is always sitting nearby. Once an activity is chosen, where it runs decides what happens: only if it runs in the agent's own desktop app is a deeplink used (a top-level Codex activity opens its own thread, a sub-agent activity opens the parent thread that owns it, and Claude Code uses the desktop session id reported by the hook via `claude://code/continue?session=<desktop session id>`); if it runs in another app (a terminal, an editor's integrated terminal), that app is brought to the front, using a bundle id reported by the hook, so the daemon doesn't need to know the app; a session with no host (SSH, a background process) is skipped outright and the next candidate is tried. GitHub Actions opens the corresponding run. When there's no current activity, it falls back to the most recent locatable source; that destination is written to a local state file, so it survives a daemon restart. Candidates are tried one by one in this order: a Codex thread that would open by its deeplink is first checked against the local thread table, and skipped if it isn't there, so a blank session doesn't get opened. A session brought forward by its window (Windows and Linux) isn't checked: it needs no thread, and on Windows a WSL session's thread isn't in the local table. K0, K1 and long-press/release are not yet bound.

On a box with a touchscreen (ADR-0019), a tap on a task card names that card's activity instead of leaving the choice to the daemon:

```json
{"version":1,"event":"focus","task":"0d4e77c3"}
```

`task` is the `id` the card came with. `vibebuddyd` opens that activity's source the same way K2 opens its choice, on macOS and Linux alike. The `task.done` or `task.error` that announces an end puts the ended activity's card first, with status `done` or `failed`. The box draws it on the done or failed screen (the korekore screens draw it as the ticket) and drops it when it settles. A tap on that card opens the ended activity until the next end is announced. If the tapped activity has ended otherwise, or has no source to open, nothing happens and the daemon logs it: opening something other than what was tapped would be more confusing than nothing. Cards from an older daemon have no `id`, and a tap on one sends nothing.

The `READY`, `EVENT`, `TITLE` and `ERROR` lines the firmware prints are diagnostic text for verifying the on-device link, not formal device-to-Mac JSON events. In the same category are `MODE DUTY` / `POMODORO` / `LEISURE` (mode switches); `POMODORO FOCUS START` / `FOCUS END` / `BREAK START` / `BREAK END` / `PAUSED` / `RESUMED` / `STOPPED` / `BREAK SKIPPED` (Pomodoro transitions); `LEISURE ALERT` / `BORED` / `SLEEPY`, `LEISURE SKIT <name>`, `LEISURE LIGHTS OUT` / `ON` (Leisure); and `CLOCK HOUR <n>` (the received hour changed), `TALLY LOADED <count> <seconds>S DAY <date>` (the daily record restored at boot), `MUTE ON` / `OFF` (K2 long press, or the menu), `MENU OPEN` / `MENU CLOSED` (the device menu), `TOUCH CHSC5432` / `TOUCH NONE` (whether the box has a touchscreen, at boot and in answer to `device.hello`; ADR-0019), `TAP <x> <y>` (a tap on the touchscreen, in screen pixels), `SWIPE UP` / `SWIPE DOWN` (a swipe on it), `CARDS PAGE <n>/<m>` (the task cards' page turned by a finger) and `AUDIO MUTED <which line>` (a voice line swallowed while muted). Pomodoro and Leisure state lives only in the firmware; the Mac just logs it.

## Device maintenance: blink to identify and voice pack writes

These messages are the app operating on the device itself. They don't count as agent activity, don't wake Leisure mode, and don't produce `EVENT` diagnostic lines.

`device.hello` is the Mac's greeting right after connecting, sent once the box has been listened to and hasn't given itself away as other firmware (see decision 17 in [`architecture.md`](architecture.md)); a box that runs other firmware is written nothing, hello included, and `/v1/status` reports `device.foreign_firmware: true`. It is needed because mode, firmware build number, voice and volume are otherwise reported only at boot or on change, and the daemon restarts more often than the device, so without asking it would never know. The device replies with these diagnostic lines: `DISPLAY READY BUILD …`, `FIRMWARE VERSION …`, `MODE …`, `VOICES …`, `EDITION …` from a box of a company edition, `VOLUME …`, `SCREENS …` from firmware that lets the user pick the box screens, `DECORATION …` from firmware that has decorations, and `TOUCH …` from firmware that knows the touchscreen; firmware that can pair adds `BOX KEY …` after the version (see Pairing below), and firmware that links off the cable only through a Noise session puts `LINK NOISE` just before it (see Local network link). `FIRMWARE VERSION` carries the firmware version (`0.2.2`), which orders releases (ADR-0010); it is also printed at boot, and firmware older than it doesn't print it.

A box of a company edition (ADR-0026) says `EDITION <id>` right after `VOICES`, at boot and in answer to hello. The id is the company Character's, which the factory wrote to the box's `edition` partition; when the box wears that Character, `VOICES` names the same id. A box with no edition, a damaged one, or a partition table without `edition` sends no `EDITION` line. Nothing over the link writes the `edition` partition: neither a Character pack nor a firmware image touches it. `/v1/status` reports it as `device.edition`, `{"id": "<id>"}`, and as `null` for an ordinary box, for other firmware, or while no box is connected. The edition image is a 512-byte header (magic `VBED`, the id, the company Character's name and one-sentence summary, where the boot logo is, a CRC) with a Character pack at 4096 and an optional boot logo after it; the layout is in `firmware-rs/core/src/edition.rs`, and `tools/make_edition.py` builds it. The boot logo shows only after a power-on, for 2 s from when the backlight turns on; a restart from the serial port, which comes each time a computer opens it, or a restart the firmware asks for boots straight to the usual screen. The box answers hello and takes every message while the logo shows. A task's state or a mode that comes in meanwhile shows when the logo ends; only a panel (the box's menu, say) ends it at once.

The box and the daemon answer three commands about the company Character. Since 2026-12-02 no App uses them: a company edition shows only as its boot logo (ADR-0026). A box with no edition answers each of them with `ERROR no_edition`.

- `device.edition` asks for the card. The box replies with `CARD BEGIN <id>`, `CARD NAME <name>`, `CARD SUMMARY <summary>`, then `CARD LOOK <base64>` lines that hold the look (docs/characters.md) 1152 bytes at a time, so each line is under 2 KB and the pieces join into one base64 text, then `CARD END`. A Character without a look has no `CARD LOOK` line. Over the cable the lines go out at once; over the local network or the Relay one every 30 ms, as a screenshot's. The daemon serves the card as `GET /v1/device/edition`: `{"id", "name", "summary", "look"}`, the look as base64 or `null`. It asks the box once and keeps the card while the same box stays connected; 404 with no edition, 409 while another box operation runs.
- `device.edition.preview` plays the company Character's `done` line, read from the `edition` partition; the box keeps the Character it wears. Muted, it is silent, as every announcement. The daemon's `POST /v1/device/edition/preview` sends it; 404 with no edition.
- `device.edition.restore` puts the company Character back on. The box copies the pack from `edition` to `voices` itself, so nothing comes over the link, through the same steps and checks as a Character pack transfer (see Firmware and Character packs over the link): the old pack is set aside, the partition is erased, one chunk is copied per main-loop pass, and the header is written last. The box says `EDITION RESTORE 0`, then each 10 % as `EDITION RESTORE <percent>`, then `EDITION RESTORE 100`, `VOICES <id>`, and the company Character says its `done` line. A restore cut short, by power or a failure, leaves the built-in voice, and the next restore starts again. A failure says `EDITION RESTORE FAILED <code>` with a transfer error code. While another transfer or voice pack write runs, the box answers `ERROR busy`, and while a restore runs, `xfer.*` gets `xfer.error` `sequence`. The daemon's `POST /v1/device/edition/restore` answers 202 and runs it in the background as a Character pack write: `operation.kind` is `voice_pack`, its progress follows the box's, and it ends `done` with `wrote <id>`, or `failed`. 409 while another box operation runs, 404 with no edition. On a real box over the cable a restore of a 560 KB pack takes about 8 s.

`device.echo` is a link self-test: the device returns the length and CRC32 of the `data` string as `{"event":"echo","length":…,"crc":…}`, then echoes a line `ECHO …` verbatim. It's used to check whether the serial port is receiving corrupted bytes; that's how the UART bridge problem was tracked down.

`device.identify` makes the device's backlight flash rapidly for about a second, visible in any mode; onboarding uses it to confirm which box is connected. The device replies with one diagnostic line, `IDENTIFY`.

`device.volume` sets the speaker volume: `level` is the codec's 20 to 100, out-of-range values are clamped, and the value is stored in the device's NVS so it survives restarts; without `level` it's just a query. After applying it the device replies with a line `VOLUME <n>`, the same line it prints unprompted when the volume is changed from the device menu (a board without a codec replies `VOLUME ERROR` and then reports the current value); with `preview: true` it also plays the done line at the current volume, which stays silent while muted just like any other announcement. The floor is above zero: muting happens only by long-pressing K2 on the device, and is deliberately not persisted.

`device.screens` sets which set of screens the box draws (ADR-0021): `style` is `robot` (the default) or `korekore`. The box stores it in NVS so it survives restarts, and replies with a line `SCREENS ROBOT` or `SCREENS KOREKORE`; it sends the same line in answer to hello. Firmware that predates this sends no `SCREENS` line. The apps set it through `POST /v1/device/screens` with `{"style": "robot"|"korekore"}`; the daemon refuses any other style with 400. `/v1/status` reports the box's answer as `device.screens` (`robot` or `korekore`), and as `null` while the box is not connected or hasn't said.

`device.decoration` sets the decoration the box draws over either set of screens (ADR-0022): `name` is `off` (the default), `thanksgiving` or `christmas`. The box stores it beside the screens choice so it survives restarts, and replies with a line `DECORATION OFF`, `DECORATION THANKSGIVING` or `DECORATION CHRISTMAS`; it sends the same line in answer to hello. Firmware that predates this sends no `DECORATION` line, and answers an unknown name with `DECORATION ERROR` before the current one. The apps set it through `POST /v1/device/decoration` with `{"name": "off"|"thanksgiving"|"christmas"}`; the daemon refuses any other name with 400. `/v1/status` reports the box's answer as `device.decoration`, and as `null` while the box is not connected or hasn't said.

`device.screenshot` asks for the current screen. The device replies with `SHOT BEGIN 320x240 BACKLIGHT ON|OFF`, then `SHOT` lines of space-separated `rgb565:length` runs (the colour as four hex digits, row by row from the top left), then `SHOT END`; the daemon turns them into a PNG (`POST /v1/device/screenshot`), as does `tools/device-screenshot.py` over the cable. Over the cable the whole frame goes out at once, 16 runs a line. Over the local network or the Relay the device copies the frame when asked and sends one line every 30 ms, up to 180 runs (under 2 KB) a line, so it stays inside the Relay's 50 messages a second ([`relay-protocol.md`](relay-protocol.md)) and waits for room in the box's network buffer rather than drop part of a line; the picture is the screen at the moment of asking, however long the lines take. The idle screen takes one to two seconds; a screen with no two neighbouring pixels alike, about 13 s or more. Older firmware sends screenshots over the cable only, so over the network the request times out.

`device.mic.record` is a bring-up diagnostic for the microphone, over the cable only (over the network it gets `ERROR cable_only`): `ms` is the length, 100 to 5000 (default 3000), and `gain_db` the ES8311 microphone gain, 0 to 42 (default 30). The box reports what answers on I2C (`MIC PROBE`), records, then sends `MIC LEVEL` lines (RMS and peak per 100 ms), `MIC BEGIN`, one `MIC DATA <seq> <base64>` line of 576 sample bytes per main loop pass, and `MIC END <bytes> <crc32>`. The daemon never sends it; `tools/mic-record.py` does. Lines and their meaning are in [`firmware-bringup.md`](firmware-bringup.md#microphone).

Character packs (format in `firmware-rs/core/src/character_pack.rs`), and the older voice packs (`firmware-rs/core/src/voice_pack.rs`), are written into the `voices` partition without resetting and without esptool. Firmware that reports `TRANSFER 1` takes them over any link as `xfer.*` with `kind` `character` (see Firmware and Character packs over the link); the `voice.*` events below are kept for firmware without it, and go over the same link. Stop-and-wait flow control: after each chunk the Mac waits for the device's acknowledgment, and sends nothing further without one.

```json
{"version":1,"event":"voice.begin","size":1523456}
{"version":1,"event":"voice.chunk","seq":0,"crc":305419896,"data":"<base64, at most 672 bytes of raw data>"}
{"version":1,"event":"voice.end"}
```

The device's acknowledgments:

```json
{"version":1,"event":"voice.ready","seq":-1}
{"version":1,"event":"voice.ack","seq":0}
{"version":1,"event":"voice.written","voice":"wanwanxiaohe"}
{"version":1,"event":"voice.error","seq":12,"message":"ESP_ERR_INVALID_CRC"}
```

`begin` first waits for any line currently playing to finish, then erases the needed range; `size` is the whole pack's byte count, including the header: 1024 bytes for a Character pack, 256 for a voice pack, told apart by the magic in the first chunk. Chunks must arrive consecutively by `seq` starting from 0, each with at most 672 bytes of raw data, so the whole line after base64 still fits within the 1024-byte limit. `crc` is the CRC32 of the chunk's raw bytes (the same as zlib's); the device checks it right after decoding and, on a mismatch, replies `voice.error` and aborts rather than waiting until the end. The header stays in device memory; on `end` the device reads the flash back to verify the payload CRC, writes the header only if that passes, then switches to the new Character. If any step fails it replies `voice.error` and abandons the session; the firmware then sees the partition as empty and announcements fall back to the built-in voice. Announcements during a write use the built-in voice.

## Firmware and Character packs over the link

Firmware that answers `device.hello` with `TRANSFER 1` (just after `FIRMWARE VERSION`) takes a firmware image over whatever carries the link: USB, the local network or the Relay, inside the Noise session off the cable (ADR-0016, `firmware-rs/core/src/transfer.rs` and `daemon/src/transfer.rs`).

```json
{"version":1,"event":"xfer.begin","kind":"firmware","size":2820896,"sha256":"<64 hex digits>"}
{"version":1,"event":"xfer.chunk","offset":0,"round":1,"crc":305419896,"data":"<base64, at most 3072 bytes>"}
{"version":1,"event":"xfer.end"}
{"version":1,"event":"xfer.cancel"}
```

The box answers with JSON lines:

```json
{"version":1,"event":"xfer.ready","offset":0}
{"version":1,"event":"xfer.ack","offset":3072,"round":1}
{"version":1,"event":"xfer.done"}
{"version":1,"event":"xfer.error","code":"sha256"}
```

`size` and `sha256` are the app image's (`vibebuddy-fw.bin`; the bootloader and partition table never change once a box has the OTA layout). The box writes the slot it isn't running from, `ota_1` after a USB flash. Before it answers `xfer.begin` it erases what the image needs there, one 64 KB block per main-loop pass (about 15 s for 3 MB), so that while chunks arrive it only writes: an erase stops interrupts long enough to lose bytes on the UART bridge. For the same reason it writes flash a 256-byte page at a time. It checks that the first chunk starts an ESP32-S3 app image. `xfer.ready` and `xfer.ack` carry the offset the box expects next; the computer keeps up to 16 chunks unacknowledged and sends at most 40 a second, under the Relay's 50 messages a second. A chunk at any other offset changes nothing and is acknowledged with the expected offset again. `crc` is zlib's CRC32 of the chunk's raw bytes; a chunk that fails it, or whose base64 doesn't decode, is acknowledged the same way, since the UART bridge damages a line now and then (a line damaged past parsing gets `ERROR invalid_json` and no acknowledgement). `round` is optional: the box returns it in the chunk's `xfer.ack`. `vibebuddyd` starts a new round each time it sends from `xfer.ready` and each time it sends again from a gap, so it can tell answers to chunks sent before a gap, or before the link moved, from answers to the chunks it sends now. When the box acknowledges an offset again for a chunk of the current round, a chunk before it went missing, and `vibebuddyd` sends again from that offset at once, in a new round. If nothing comes back for 20 s, it asks again with `xfer.begin`. The box keeps the image's size, hash and how far it got in memory, so an `xfer.begin` for the same image, over any way of carrying the link, answers with that offset and the transfer carries on; another image starts over, and a restart forgets. When the link drops or moves, `vibebuddyd` waits up to 3 minutes for it to come back and asks again. A box the Relay reports absent (it lost power, say) counts as a dropped link: the daemon asks again only when the Relay reports it back.

On `xfer.end` the box reads the slot back, checks the length and SHA-256, writes the next `otadata` entry selecting that slot in the state NEW (in the sector that doesn't hold the running image's entry, so that one is still there to go back to), answers `xfer.done` and restarts. Nothing touches `otadata` before then, so a transfer that fails anywhere leaves the box running what it ran. The new image boots once and confirms itself early in boot, or the bootloader goes back to the old one (ADR-0013); a box that went back reports `FIRMWARE ROLLED BACK` after `TRANSFER 1` until the next update. `vibebuddyd` counts the update done when the box reports its build again without it.

`xfer.error` ends the transfer and the box forgets it. Codes: `unsupported` (another `kind`, or no OTA layout), `too_big`, `crc` (firmware before #198 only), `sha256`, `bad_image`, `flash`, `sequence` (a chunk or an end with no transfer, or an end before the last chunk), `cancelled`, `bad_message`. `vibebuddyd` takes `sequence` to mean the box forgot the transfer, say because it restarted, and asks again with `xfer.begin`, as after a dropped link. `xfer.error` carries no offset, so it can't tell which chunk an error answers; the link delivers in order, so a `sequence` that comes before `xfer.ready` answers a chunk sent before that `xfer.begin`, and the daemon ignores it.

While a transfer is under way, from `xfer.begin` until it ends however it ends, the box shows it over everything else, menu and voice command included: **UPDATING** for firmware, **NEW CHARACTER** for a pack, with a bar and the percent the box has (GETTING READY while it erases), and `K2 HOLD: CANCEL` along the bottom. Events keep updating the screen underneath. K0, K1 and a short K2 do nothing; a long K2 cancels: the box answers `xfer.error` with `cancelled`, prints `XFER CANCELLED`, and the daemon reports the update as cancelled on the box. During a firmware transfer announcements are silent (`AUDIO UPDATING <occasion>`); the box restarts at its end anyway. A transfer the computer has said nothing about for 5 minutes is given up (`XFER ABANDONED`), so a computer that went away for good doesn't leave the box's keys locked; the daemon itself waits 3 minutes for a dropped link.

`POST /v1/device/firmware` takes this path whenever the box reports `TRANSFER 1`, on the cable as well, and the ROM flasher otherwise.

`kind` `character` carries a Character pack (or an old voice pack) into the `voices` partition the same way: the same chunks, window, acknowledgements and resuming. The differences: before erasing, the box stops the line playing, which is read from that partition, and waits up to 10 s for it to finish; until the transfer ends, however it ends, the pack is set aside, announcements use the built-in voice and the robot stands in for the look. The first chunk must start with a pack's magic (`VBCP`, or `VBVP` for a voice pack), or it is `bad_image`. The header (1024 bytes, 256 for a voice pack) stays in the box's memory, and on `xfer.end` the box checks the SHA-256 over it and the payload read back, then writes the header last, so a partition with a pack half written never looks like a pack. It answers `{"version":1,"event":"xfer.done","voice":"<id>"}`, reports `VOICES <id>` and says a line in the new voice; it doesn't restart. After a failure partway the partition holds no pack, and the built-in voice speaks, as after a failed `voice.*` write. `POST /v1/device/voice-pack` takes this path whenever the box reports `TRANSFER 1`.

## Pairing

A paired computer may later link to the box over the local network or through the Relay (ADR-0012, [`relay-protocol.md`](relay-protocol.md)). Pairing happens over USB only: the cable is the proof that whoever pairs is at the box. Keys are Ed25519 public keys, 32 bytes as unpadded base64url (43 characters).

The box makes its own key the first time it boots firmware that can pair, from hardware entropy, and keeps it, with the computers paired to it, in the `link` partition, which flashing firmware never touches. It reports the key at boot and in answer to `device.hello` as `BOX KEY <key>`; that line is also how the daemon knows the firmware can pair. A box without the `link` partition (the single-slot layout) prints no `BOX KEY` and answers every pairing message with `PAIR UNAVAILABLE`.

Whenever `vibebuddyd` sees `BOX KEY`, it pairs: its own key lives in `identity` next to `config.json`, and `name` is the computer's name. Pairing again is harmless; the box only writes flash when something changed.

```json
{"version":1,"event":"device.pair","key":"<computer key>","name":"dragon's MacBook"}
{"version":1,"event":"device.unpair","key":"<computer key>"}
{"version":1,"event":"device.pairs"}
```

Replies are diagnostic lines. `device.pair` gets `PAIRED <computer key>`, or `PAIR FULL` once 16 computers are paired. `device.unpair` gets `UNPAIRED <computer key>`. `device.pairs` gets `PAIRS <n>` followed by one `PAIR <computer key> <name>` per computer. A malformed key gets `PAIR INVALID`. Names longer than 32 bytes are cut. None of these is agent activity. When the box's own menu forgets every computer (COMPUTERS, [`device-menu.md`](device-menu.md)), it prints `UNPAIRED ALL`. When the menu makes the box a new identity, it prints `NEW IDENTITY <box key>` and restarts; after that it reports the new `BOX KEY`, and the daemon remembers it only from the cable.

After pairing, the daemon asks `device.pairs`, and `/v1/status` reports `device.box_key`, `device.computer_key` (this computer) and `device.paired_computers`. `POST /v1/device/unpair` with `{"key": …}` forgets another computer; this computer is refused, since it pairs again whenever it's plugged in.

## Wi-Fi network

Set only over USB, like pairing. The box keeps up to 5 networks in the `link` partition, most recently joined first (ADR-0023), and reports only their names: at boot, in answer to hello, and on change. The passwords never leave the box.

```json
{"version":1,"event":"device.wifi.set","ssid":"Home","password":"…"}
{"version":1,"event":"device.wifi.forget","ssid":"Office"}
{"version":1,"event":"device.wifi.forget"}
{"version":1,"event":"device.wifi.scan"}
```

`device.wifi.set` adds a network, or gives a known one its new password; either way it goes first and the box joins it now. With 5 known, the one joined longest ago is forgotten. `device.wifi.forget` with an `ssid` forgets that network; without one, every network. `device.wifi.scan` asks the box which networks it hears.

The box reports its networks as `WIFI NETWORKS <count>`, then `WIFI KNOWN <ssid>` for each, most recently joined first, then `WIFI NETWORK <ssid>` for the first. With none left it reports `WIFI FORGOTTEN`. Firmware from before several networks sends only `WIFI NETWORK <ssid>`. Other replies: `WIFI INVALID` (an empty name, a name over 32 bytes, or a password over 63), or `WIFI UNAVAILABLE` (no `link` partition).

The apps go through the daemon: `POST /v1/device/wifi` with `{"ssid", "password"}`, `POST /v1/device/wifi/forget` with `{"ssid"}` (no body forgets every network), and `POST /v1/device/wifi/scan`. The daemon refuses them unless a box that reports `BOX KEY` is on the cable, and passes the password on without logging or keeping it. `/v1/status` reports `device.wifi_networks` (what the box knows; from older firmware, the one network it names), `device.wifi_network` (the one it is on or trying now), and, once the box reports `WIFI ADDRESS <ip>`, `device.wifi_address`. A scan comes back as `WIFI SEEN <count>`, then `WIFI SEEN <rssi> <channel> <ssid>` for each network heard, strongest first, or `WIFI SCAN FAILED <why>`; `/v1/status` reports it as `device.wifi_seen`, one entry per name.

At boot, and whenever it loses its network, the box scans and tries the known networks it hears, strongest first; if it hears none of them, it tries every one, most recently joined first. The network it joins goes first in the list, and the box reports the list again.

Once joined it reports `WIFI ADDRESS <ip>`, and repeats it after `WIFI NETWORK` in answer to hello, so a computer that connects later learns it too; the daemon also takes the address it reached the box at over the local network. While it tries, the box reports `WIFI CONNECTING <ssid>` for each network, then `WIFI CONNECTED` or `WIFI FAILED <why>`; when every network fails it goes again after 10 s, sooner if the networks change. `<why>` is the Wi-Fi driver's disconnect reason (`AuthenticationExpired`, `NoAccessPointFound`, …), or `password` / `ssid` when the box can't use them as given. A wrong password usually takes 10 to 15 s to fail: the network repeats the handshake before turning the box away. The daemon turns `<why>` into `device.wifi_error` for the apps to explain: `wrong_password` (the network turned the box away; `AuthenticationExpired`, `AuthenticationFailed`, `FourWayHandshakeTimeout`, `HandshakeTimeout`, `MicFailure`), `not_found` (`NoAccessPointFound`, `BeaconTimeout`), `security` (no WPA2 or open network by that name), `password`, `ssid`, or the reason as it came. Joining again clears it.

## Relay

Set only over USB, like Wi-Fi: the Relay the box connects to (docs/relay-protocol.md, "Which Relay"). The daemon sends it on every USB link, so a development build and its box use the staging Relay and a release and its box use production.

```json
{"version":1,"event":"device.relay.set","url":"wss://relay-staging.korekore.ai"}
```

`url` is `wss://` and a host name, nothing else; the box connects on port 443 to `/v1/boxes/<box-id>`. The box writes flash only when the Relay changes, and then drops its Relay socket and connects to the new one. It reports the Relay it uses as `RELAY URL <url>` at boot, in answer to hello, and in reply to `device.relay.set`; `wss://relay.korekore.ai` until a computer sets another. Other replies: `RELAY INVALID` (not a `wss://` host) and `RELAY UNAVAILABLE` (no `link` partition). Over the network or the Relay it is refused with `ERROR cable_only`.

## Local network link

Over the local network the box is the TCP server and the computer connects. The link runs inside a Noise session keyed by the pairing keys (ADR-0015, `firmware-rs/core/src/noise.rs` and `daemon/src/noise_link.rs`): `Noise_IK_25519_ChaChaPoly_SHA256`, the computer as initiator, prologue `vibebuddy-link-v2`. Both ends use their Ed25519 pairing keys converted to X25519 (the secret through its SHA-512 scalar, a public key through its Montgomery form), so nothing new is exchanged at pairing.

```text
box      {"version":1,"event":"link.noise","box":"<box key>"}
computer <first handshake message>
box      <second handshake message>
box      <sealed {"version":1,"event":"link.welcome"}>
```

Handshake messages are unpadded base64url, one per line. The first carries the payload `{"takeover":false}` (or `true`, which the user asked for). After the box's reply every line either way is one Noise transport message: the ciphertext of one VibeBuddy Protocol line, as unpadded base64url. The computer checks the key in `link.noise` against the `BOX KEY` it learned over USB, so it won't drive another box, and the second handshake message proves the box holds that key. The box answers a computer that isn't paired with `link.error` (`auth`), a first line that isn't a handshake message with `link.error` (`bad_message`), and silence with `link.error` (`timeout`) after 10 s, all in the clear, and closes. If it is linked elsewhere, its first sealed line is `link.busy` with `reason` `usb` (a computer talked over the cable in the last 15 s) or `linked` (another computer has the box), and `owner`, that computer's name when the box knows it, and it closes. The computer then waits 15 s before it asks again over the network, unless the user takes the box over: each handshake costs the box about 170 ms. A sealed line that doesn't open (tampered, replayed or lost) ends the connection; the computer connects again.

Firmware before this sends `link.challenge` instead, signs, and then talks in the clear. The daemon still links to such firmware, unless the box has spoken Noise to it before: the box prints `LINK NOISE` just before `BOX KEY`, and once the daemon has seen that over the cable, or finished a handshake, it records it (`box-noise` next to `box-key`) and never links to that box in the clear again. It forgets only when the box answers over the cable without `LINK NOISE`, that is, older firmware was flashed.

A box links to one computer at a time (ADR-0011). A paired computer gets the box when it is free, when it was the last one linked, or once the last one has been gone 10 minutes. `"takeover":true`, which the user asked for, always gets it unless the cable is in use. Whoever loses the box gets `link.unlinked` with `reason` `takeover`, `usb` or `unpaired`, and is closed. Pairing, Wi-Fi and Relay messages that come over the network are refused with `ERROR cable_only`.

On the computer's side, `vibebuddyd` remembers the box's key when it sees `BOX KEY` over USB (`box-key` in its state directory), and the address the box reports over USB once it is on Wi-Fi, `WIFI ADDRESS <ip>` (`box-address`). It connects to port 7340 there; `VIBEBUDDY_LAN_ADDR=host:port` fixes the address instead, as for the simulator (`tools/simulate-device.py --tcp 7340`).

Once on Wi-Fi the box also answers mDNS (DNS-SD) for `_vibebuddy._tcp` on port 7340, as the instance `VibeBuddy <first 8 characters of the box key>` on host `vibebuddy-<the same, lowercased, with anything but letters and digits as ->.local`, with the box key in its TXT record: `key=<box key>`. When nothing answers at the remembered address, as after the router hands the box another one while it is off the cable, `vibebuddyd` connects to whichever advertised instance carries the remembered key, and remembers that address once the handshake succeeds. mDNS only finds the box; the handshake still checks its key, so an instance that claims the key without holding it gets nowhere. The daemon starts browsing the first time the remembered address doesn't answer and keeps listening from then on (Bonjour's port on macOS and Avahi's on Linux are shared, no system service needed). A fixed `VIBEBUDDY_LAN_ADDR` turns discovery off. While linked through the Relay, the 30 s check for the local network tries both the remembered address and any advertised one. It tries the network only while no box is on the cable, and checks the cable every 2 s while linked over the network. Moving between the two is not a drop: `/v1/status` goes from one connection to the other with no `connected: false` in between, and `device.network` says which it is. Firmware that reports `TRANSFER 1` is updated over the network too (see Firmware and Character packs over the link); older firmware needs the cable.

USB stays in the clear: the cable is physical presence, as pairing already assumes.

## Voice commands (experimental)

A voice command (ADR-0017) on a box linked over USB (either port; the UART bridge once it runs at 921600, see "Link speed on the UART bridge" below) or the local network: the box records while K0 is held and streams the audio over the link; the computer turns it into text, hands it to the resident session and sends the spoken replies back. The same goes over the Relay (ADR-0018): the link is end-to-end encrypted there (ADR-0015), so the Relay carries only ciphertext.

While no Agent waits for the user, a box with Chat on chats with the buddy itself over its Relay socket instead, whether a computer is linked or not. That is proposed in ADR-0027, and its messages are in [`relay-protocol.md`](relay-protocol.md), "Chat". It uses the same push to talk, audio coding and overlay as a voice command, but none of the lines and events below.

The computer offers voice, and the box only treats a long K0 as push-to-talk while it is offered:

- `{"version":1,"event":"voice.available","on":true}`: sent after `device.hello` is answered (the daemon sends it on every `DISPLAY READY BUILD`, so a box that rebooted on the same link is told again), and again whenever it changes, when the resident session is switched on and ready (the user's Codex installed and signed in; see [`resident-session.md`](resident-session.md#readiness)) and speech recognition is configured; `"on":false` withdraws it. A box that hasn't been told, or was told `false`, keeps K0 long as it was. A new link starts with voice off until the computer says otherwise.
- `{"version":1,"event":"voice.available","on":false,"reason":"own_key","message":"Set a Groq key on the computer to talk to me."}`: voice is off, and why, so the box can show it before anyone speaks (second-state/vibebuddy#132). Sent on every `DISPLAY READY BUILD` like `on:true`, and whenever the reason changes. `reason` is `slow_link` (the box is on its UART bridge at 115200, too slow for the audio; checked first, see below), `signed_out` (the service no longer takes the computer's session; signed out with no own Groq key is `own_key`), `not_ready` (the resident session isn't ready), or `own_key` (no speech recognizer: the user has no own Groq key, or Groq refused it, and the computer isn't signed in to use our voice service; ADR-0024), checked in that order. `message` is the English text the box shows for it. The daemon no longer sends `allowance` or `global_cap` (ADR-0024: the service has no daily allowance and no global cap); firmware still knows them. `on:true` has no reason. `on:false` without a reason means voice commands aren't set up on this computer, and isn't sent on `DISPLAY READY BUILD`. Firmware before this ignores `reason` and `message`. The box keeps them: a long K0 while voice is off and Pomodoro is idle shows the voice panel with the reason's title (SLOW CABLE, SIGN IN, VOICE USED UP, VOICE PAUSED, NOT READY, SET VOICE KEY) and `message`, or a short English text of its own without one, for 6 s, and records nothing; while a phase runs, is paused or waits to start its break, a long K0 still gives it up. Withdrawn with a reason while a turn is on the screen, the screen says why instead of closing (an error already there stays), since `voice.available` can come just before that turn's own `voice.error`. A new link forgets the reason.

One recording is a turn, numbered by the box from 1 after each boot. The box sends diagnostic lines, each under 1024 bytes:

- `VOICE START <turn>`: K0 has been held for the long-press time and the box is recording. Recording starts here, a second after K0 went down, when the screen says LISTENING; nothing from before is kept.
- `VOICE DATA <turn> <seq> <predictor> <index> <base64>`: the next stretch of audio, `seq` from 0 without gaps. Audio is 24 kHz mono IMA ADPCM, two samples per byte, low nibble first, the same coding the box plays Character packs with (`firmware-rs/core/src/adpcm.rs`). `predictor` (a signed 16-bit sample) and `index` (0–88) are the coder's state before the line's first nibble, so every line decodes on its own and a lost line costs only its own stretch. At most 768 base64 characters per line.
- `VOICE END <turn> <samples>`: K0 was released, or 30 s passed; `samples` is how many were recorded, always an even number (a last sample without a partner for its byte isn't sent). It counts the samples of lines that were dropped too, so the computer can tell how much is missing.
- `VOICE CANCEL <turn>`: the recording was too short (under half a second) or the box gave it up (K2, a Pomodoro phase ending took the screen, or voice was withdrawn); the computer drops the turn.

`VOICE DATA` comes to about 21 lines and 16 KB a second, and goes over the native USB port, the local network and the Relay, inside the Relay's 50 messages a second (docs/relay-protocol.md). It goes over the UART bridge only once the bridge runs at 921600 (92 KB/s, below); at 115200 the bridge carries 11.5 KB/s, so there data lines never go, and the computer offers no voice. A data line that doesn't fit right now (the USB host isn't reading, the UART's send buffer or the network connection's buffer is full) is dropped whole rather than waited for: a gap in `seq`, never a stalled recording. `START`, `END` and `CANCEL` go everywhere the box's other lines go.

The computer answers with JSON events carrying the same `turn`:

- `voice.heard` with `text`: what was recognised (cut to fit the line), so the box can show it.
- `voice.reply` with `text`: one spoken reply, sent the moment the resident session says it; a turn may have several.
- `voice.done`: the turn is over; it comes after the last reply's audio `end`. The box leaves what it heard and the replies up for 15 s to be read (K2 closes them sooner), then goes back to what it showed before; with nothing to show, it goes back at once.
- `voice.error` with `reason` (`not_heard` when recognition returned nothing or no audio arrived, `unavailable` when recognition or the resident session failed, `busy` when another turn is still running; and from the voice service (ADR-0018): `signed_out` when the service no longer takes the computer's session; `own_key` when there is no speech recognizer, or when the service refuses the command because the account's voice credit is used up, ADR-0024) and an optional `message`; the turn is over. The account's reasons carry the same `message` as in `voice.available`, and the box shows them with the same titles. Firmware that doesn't know a reason shows it as a voice error with the `message`. It may come while the box is still recording (`busy` right after `START`): the box stops recording and sends nothing more for that turn. The box shows `message` if there is one, otherwise a short text of its own, for 6 s.

`voice.error` is also the name of the box's reply to a failed voice pack write ("Device maintenance" above). The two never meet: that one only goes from the box to the computer, this one only from the computer to the box, and it carries `turn`.

The box ignores answers for any turn but the one on its screen: after K2 closed it, after a new turn started, or after 130 s without a word from the computer (longer than the daemon's 120 s turn timeout), when it says "The computer didn't answer." (NO ANSWER) for 6 s, or closes at once if replies are already on the screen.

The computer also sends each spoken reply's audio, synthesized in the Character's voice, right after its `voice.reply`:

- `voice.audio` with `reply` (0 for the turn's first `voice.reply`, counting up), `seq` (from 0, without gaps) and `data`: base64 of the next bytes of an MP3 stream (MPEG-2 Layer III, 24 kHz mono, 48 kbps, as the voice service returns it), at most 768 base64 characters. Chunks don't follow MP3 frame boundaries; the box buffers and decodes frame by frame.
- `voice.audio` with `reply`, `seq` and `"end":true` (no `data`): that reply's audio is over. With `"error":"synthesis"` as well, synthesis failed or was cut short: the box plays what it has, keeps the text, and logs the failure instead of passing it off as a whole reply.

The box plays replies in order, one after another, and starts a reply as soon as it has enough frames, without waiting for its end. If synthesis fails the reply stays text only. While muted the box shows replies without playing them. The box plays audio only for the turn it recorded last (`voice.audio` carries `turn` like the other answers), and stops a turn's replies for good, ignoring the rest of its audio, when the Pomodoro chime is about to play (it wins), when it is muted, when a new K0 push-to-talk starts, or when the overlay closes. The overlay stays up past its read time while a reply is still being spoken. An Agent's news during a voice command (needs input, failed, done) doesn't close the overlay or cut a reply short: the overlay marks needs input and failed in yellow, and the worst of what came is announced once, when the overlay closes (`AUDIO HELD <occasion>` when it is held). A missing chunk is skipped (the decoder finds the next frame, so the reply only loses a moment); a chunk arriving after a later one is ignored.

## Spoken briefs

A box whose firmware plays briefs says `BRIEFS 1` after `DISPLAY READY BUILD`. The computer then may send `brief.audio` after a needs-input state event: what the Agent waits for, as speech. Messages and rules: [`briefs.md`](briefs.md).

## Link speed on the UART bridge

Every link over the box's CH343 UART bridge starts at 115200 baud, the rate of the ROM bootloader and of firmware before this. Once the box has reported its build (`DISPLAY READY BUILD`), the daemon on the bridge asks it to move to 921600, so voice commands' audio fits (16 KB/s against 92 KB/s). Nothing else goes to the box until the rate is settled.

1. The computer, at 115200: `{"version":1,"event":"device.baud","rate":921600}`. Only over the cable: over the network or the Relay the box answers `ERROR cable_only`.
2. The box says `BAUD SWITCH 921600` at 115200, then moves its UART once that line is out. Firmware before this answers `EVENT device.baud`, as it does any event it doesn't know; the link stays at 115200 and the computer stops asking until the box restarts. A rate the box doesn't run (anything but 115200 and 921600) gets no answer; the computer gives up after 3 s and stays at 115200.
3. The computer moves its port, waits 20 ms and sends `{"version":1,"event":"device.baud.check"}` at 921600.
4. A whole line arriving at the new rate within 2 s keeps it: the box says `BAUD 921600` and the computer sends what it held back. Otherwise the box goes back to 115200 and says `BAUD 115200`; the computer goes back too when nothing comes within 3 s.

Either end goes back to 115200 on its own when the two may no longer agree, since 115200 is where both start:

- The box, on a byte its UART can't frame or a byte that isn't UTF-8 text where it stands (a NUL, 0xF5 and above, or a continuation byte no lead byte called for: bytes sent at 115200 frame cleanly at 921600, mostly as 0x80), which means the computer reopened the port at 115200; after 30 s without a line on the UART (the computer sends a heartbeat every 5 s), and just before it restarts (then saying `BAUD 115200` at 921600 first). It says `BAUD 115200` at 115200 after going back. The line the computer sent at the wrong rate is lost.
- The computer, on reading bytes our firmware never sends (NUL, or bytes that can't be in UTF-8): the box restarted or went back. It then listens again from the start, as on a new link. A `BAUD` line from a box the computer hasn't recognised yet means our firmware lost the computer's hello at the wrong rate: the computer sends hello again at once.

The computer tries at most three times per boot of the box. Flashing over the bridge is unchanged: the ROM flasher opens the port itself at 115200 and resets the box into the ROM bootloader, which runs at 115200 whatever the firmware ran at.

The computer still writes to the bridge in pieces of at most 128 bytes, each followed by its wire time plus 1 ms (the CH343 drops bytes when pushed faster than its wire). On macOS the wire time is at the rate the port runs at. On Linux it is always at 115200: paced faster, writes through the `cdc_acm` driver arrive damaged, even at 460800 wire time, so a firmware or Character transfer takes as long as it did at 115200. On macOS at 921600 a piece arrives in 1.4 ms and fits the box's 128-byte receive FIFO whole, and the next one comes about 2.4 ms after the first began: the box empties the FIFO in that time, even while it writes a 256-byte flash page (typically under 1 ms). A line lost anyway costs an `xfer.chunk` sent again, as on any link. The few frames written while the rate changes are paced at 115200. On the box, sending is interrupt-driven from a 4 KB buffer, so writing to the UART doesn't hold up the main loop unless the buffer is full; an audio line that doesn't fit is dropped whole.

## Stage 1 error output

| Output | Meaning |
| --- | --- |
| `ERROR invalid_json` | The line isn't complete, valid JSON |
| `ERROR invalid_message` | The root isn't an object, or `version`, `event` or `title` is missing or misused |
| `ERROR unsupported_version` | `version` isn't `1` |
| `ERROR input_too_large` | A line exceeds 4608 bytes (1024 for firmware without `TRANSFER 1`) |
