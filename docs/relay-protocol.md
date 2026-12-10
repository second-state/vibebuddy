# Relay protocol

How the daemon and the box talk to the Relay (ADR-0012). The Relay itself is the Worker `vibebuddy-relay` in the closed-source `vibebuddy-cloud` repo, which holds all of VibeBuddy's hosted services; this is the part both ends in this repo implement.

The Relay lives at `wss://relay.korekore.ai`; staging is `wss://relay-staging.korekore.ai`. Releases use production and every other build uses staging; the box uses whichever its computer on the cable uses (see "Which Relay"). The Relay never depends on update checks, which can be off.

## Which Relay

The daemon picks its Relay in this order:

1. `VIBEBUDDY_RELAY_URL`, for example `ws://127.0.0.1:8787` under `wrangler dev`.
2. In a release build only, the update manifest's optional `relay` field: a `wss://` address, used from the next connection on.
3. The build's default: `wss://relay.korekore.ai` for a release build (CI builds of a tag, compiled with `VIBEBUDDY_RELEASE_TAG=1`), `wss://relay-staging.korekore.ai` for everything else, which includes CI builds of main and builds from source.

The box follows the computer on its cable. Each time the daemon links over USB to a box that reports `BOX KEY`, it sends its own Relay with `device.relay.set` (docs/protocol.md, "Relay"), unless that Relay isn't a `wss://` host the box can use, such as a local `ws://` one. The box keeps it in the `link` partition and, if it changed, drops its Relay socket and connects to the new one. Firmware that has never been told uses `wss://relay.korekore.ai`. The Relay switch in the App (config `relay`) turns the daemon's own use of the Relay off; it doesn't change which Relay the box is given.

Two effects follow, both accepted while development builds stay inside the team:

- An App from before this rule (0.4.1 and older) never sends a Relay, so a box a development build moved to staging stays there under it. Those Apps have no Relay client, so nothing is lost; the first release App with this rule moves the box back on its first USB link.
- A box is on the Relay of the last computer it was plugged into. A user's box plugged once into a development build moves to staging, and the user's release App can then reach it over the local network or USB but not the Relay until it is plugged into that computer again. If development builds ever reach people outside the team, only an explicit opt-in should send staging to a box.

## Connecting

Both the box and a computer open a WebSocket to `wss://<relay>/v1/boxes/<box-id>`. `<box-id>` is the box's Ed25519 public key, 32 bytes as unpadded base64url (43 characters), so a box needs no registration. Every message either way is one JSON object with a `t` field. A box takes at most 4 sockets still authenticating from one IP (past that the upgrade gets HTTP 429) and at most 16 sockets in all; past 16 the oldest socket still authenticating is closed with `{"t":"error","code":"auth_timeout"}` and 4001 to make room. Authenticated sockets are bounded by one per key.

The Relay first sends `{"t":"challenge","nonce":"…"}`. The client answers:

```json
{"t":"hello","role":"box","key":"<public key>","sig":"<signature>","v":1}
```

`role` is `box` or `computer`, `key` the client's own public key, `v` the protocol version the client speaks (an integer; absent means 1), and `sig` its Ed25519 signature, base64url, over the UTF-8 bytes of

```text
vibebuddy-relay-v1\n<role>\n<box-id>\n<nonce>
```

A computer's hello also carries `"session":"<account session token>"` when it is signed in to the VibeBuddy account (ADR-0018). It is sent over TLS and is not part of the signature.

A box must use the key that is its id. A computer must be in the box's paired list. The Relay replies `{"t":"welcome","v":1}` (its own protocol version; parsers ignore fields they don't know), or `{"t":"error","code":"auth"|"not_paired"}` and closes (4001, 4003). A socket without a valid hello within 10 s gets `{"t":"error","code":"auth_timeout"}` and close 4001.

One socket per key: a new connection from the same box, or the same computer, replaces the old one (close 4002). A computer's Relay link survives the swap: the box isn't told, the new socket's `status` shows it linked, and data flows without sending `link` again.

A `v` that isn't an integer gets `{"t":"error","code":"auth"}` and close 4001. A `v` older than the Relay's minimum gets `{"t":"error","code":"upgrade"}` and close 4005: the client stops retrying and says an update is needed. The minimum is 1 today. The Relay raises its version when it adds something clients may rely on, and its minimum only when it drops support for old clients.

The Relay carries a link only for a computer whose account is on the Paid plan (ADR-0023); the box needs no account. After the paired check it asks the VibeBuddy service about the session, and refuses:

- no session, or one the service doesn't know: `{"t":"error","code":"signed_out"}` and close 4006;
- an account on Free: `{"t":"error","code":"plan"}` and close 4007;
- the service can't be reached: a computer that passed in the last 24 hours still gets through; otherwise `{"t":"error","code":"unavailable"}` and close 1013 (try again later).

While a computer is connected the Relay asks again about once an hour, and closes the socket the same way when the plan has ended; a link through it ends as if the computer had gone.

## Limits and keepalive

- A message over 8 KiB gets `{"t":"error","code":"too_big"}` and close 1009.
- Each socket may send a burst of 100 messages, refilled at 50 a second; past that it gets `{"t":"error","code":"rate"}` and close 1008. A linked computer dropped this way counts as gone.
- Clients send WebSocket ping frames every 30 s, and treat the link as dead after 75 s with no frame from the Relay, then reconnect with backoff. Ping frames keep NATs open, but the Relay can't see them.
- The sign of life the Relay does see is the exact text `{"t":"ping"}` (no spaces, no other fields), which it answers with the exact text `{"t":"pong"}` without waking. The box sends it every 30 s. While a computer is connected to the box, a box with no message and no answered ping for 75 s is closed with 4004 `silent`, and computers get `status` with `box: false`; the box reconnects with backoff, says hello again and re-sends `paired`. With no computer connected the box isn't watched. Any other text is a normal message.

## The box

- `{"t":"paired","computers":[{"key":"…","name":"…"}]}`: the full paired list, at most 16, sent after every welcome and whenever it changes. Computers no longer in it are dropped (`unlinked`, reason `unpaired`, close 4003).
- `{"t":"linked","via":"usb"|"lan","computer":"<key>"|null}`: the box linked to a computer without the Relay (`null` for an unpaired computer over USB). Any Relay link ends.
- `{"t":"unlinked"}`: that link ended. If that computer wasn't paired (`computer: null`), the Relay frees the box at once, since such a computer can't come back through it; a paired one keeps the 10-minute grace.

When the box's socket closes for any reason (a close, an error or silence), the Relay ends a USB or LAN link the box had reported as if `unlinked` had come: a paired computer gets the 10-minute grace, an unpaired one is cleared at once, and computers get `status` with `box: false` and the owner no longer linked. The box says what it is linked to again after every welcome, so a box that reconnects while still on the cable claims it again straight away.
- `{"t":"data","line":"…"}`: one line for the computer linked through the Relay. Inside a Noise session (below) it is sealed.

The Relay sends the box `{"t":"linked","computer":"<key>","name":"…"}` when a computer links through it (also right after welcome, if one is linked), `{"t":"unlinked","reason":…}` when that link ends, and `data` from that computer. Reasons for `unlinked` to the box: `gone` (the computer's socket closed or was dropped), `released` (it sent `unlink`), `unpaired`.

## A computer

After welcome the Relay sends `{"t":"status","box":<online>,"owner":{"key","name","via","linked"}|null}`, and again whenever either changes.

- `{"t":"link"}`: link if the box is free, already ours, or its computer has been gone at least 10 minutes. Answered with `{"t":"linked"}` or `{"t":"busy","reason":"linked"|"usb","owner":"<name>"}`. When the 10 minutes run out, the Relay frees the box and sends `status` with `owner: null`, so a computer told `busy` knows to ask again.
- `{"t":"takeover"}`: the user chose to take the box. Always granted unless another computer's USB cable is in (`busy`, reason `usb`).
- `{"t":"unlink"}`: give the box up.
- `{"t":"data","line":"…"}`: one line for the box, only while linked (`error`, code `not_linked`, otherwise).

A linked computer gets `{"t":"unlinked","reason":"takeover"|"moved"|"unpaired"}` when it loses the box; `moved` means it linked to the same box another way.

A computer linked through the Relay must send something at least every 75 s; the daemon's `device.heartbeat` every 5 s covers it. One that stays silent longer, such as a laptop gone to sleep, counts as gone: the grace period starts, the box gets `unlinked` with reason `gone`, and the socket is closed with 4004 `silent`. The daemon treats that as any other drop: it reconnects and asks to link again, which succeeds unless another computer linked in the meantime.

When the box reconnects to the Relay while a computer is linked through it, that computer gets `{"t":"linked"}` again. It means the box came back, perhaps after a restart: the computer starts its session over, as on a new cable connection, by sending `device.hello`.

## The session inside the Relay

The Relay carries a computer's lines but can't read or forge them (ADR-0015). Whenever the Relay links a computer to the box (`linked`, also after either reconnects), the box sends `{"version":1,"event":"link.noise","box":"<box key>"}` as `data`, and the two run the same Noise handshake as over the local network ([`protocol.md`](protocol.md), "Local network link"), each handshake message one `data` line. The box accepts a session only from the computer the Relay linked. After it every `data` line either way is one sealed line: sealing adds a 16-byte tag and base64url a third, so the box's longest line (a screenshot line under 2 KB) is under 2.8 KB, well within the 8 KiB limit. The box acts on nothing in the clear; a line that doesn't open makes it drop the session and send `link.noise` again, and makes the daemon end the link and reconnect.

The daemon starts a session whenever `link.noise` arrives and holds what it would send until the session is up, then sends `device.hello` first. A box it knows speaks Noise that hasn't sent `link.noise` 3 s after a link gets the first handshake message from the daemon anyway, and again every 10 s until a session is up: the box may have missed `linked` while it restarted, or its line may have been lost. A box with no computer from `linked` takes a handshake from any paired computer, since the Relay passes on data only from the computer it linked; a handshake while a session is up doesn't open as a line, so the box starts over with `link.noise`. While it holds lines the daemon still sends `{"t":"ping"}` every 30 s, or the Relay would count it silent. Firmware before ADR-0015 never sends `link.noise`; the daemon talks to it in the clear, unless the box has spoken Noise to it before (`box-noise`, see "Local network link"), and then it waits for `link.noise` and believes nothing in the clear.

The Relay itself is unchanged: `data` was always forwarded without being read.

## The daemon

The daemon reaches the box the closest way it can: the cable, then the local network, then the Relay (`daemon/src/relay.rs`). It moves between them without a drop: `/v1/status` goes from one connection to the next with no `connected: false` in between, and `device.network` and `device.relay` say which it is. While linked through the Relay it looks for the box on the cable every 2 s and on the local network every 30 s. It sends `link` unless the user chose Take over in the App (`POST /v1/device/takeover`), which sends `takeover` once. A `busy` answer goes to `/v1/status` as `device.busy` (`owner`, `reason`), and the daemon stays on its socket: it asks again whenever `status` shows the box free, sends `takeover` there the moment the user asks, and sends `{"t":"ping"}` every 30 s meanwhile. While linked, `status` with `box: false` means the box is gone (the link reads as down) until `linked` comes again. The Relay links a computer even while the box is away, such as when the box uses the other Relay, so the last `status` before `linked` counts too: a link that starts with `box: false` reads as down from the start. The hello carries the account's session when signed in. After `signed_out` or `plan` (close 4006 or 4007, at hello or on the hourly check) the daemon doesn't try the Relay again until the account or its plan changes: signing in or out, or a read of the account (at sign-in, or `POST /v1/account/refresh` when the App's Account tab opens) that finds the Paid plan. `unavailable` (close 1013) is a refusal like any other and backs off. `/v1/status` says why the Relay won't carry the link as `device.relay_refused` (`signed_out`, `plan` or `unavailable`) while that holds, and the Apps say so in the Device tab's link section while the box is away. Failed tries back off: 2 s when unreachable, 30 s on 429 or close 1008, 60 s on a refusal, doubling up to 5 minutes, and a link that ends within a minute counts as an unreachable try, so the daemon never reconnects in a tight loop; sockets the daemon gives up on purpose close with 1000. Which Relay it uses, and which it gives the box, is in "Which Relay"; `/v1/status` reports the daemon's as `device.relay_server` and the box's as `device.box_relay`. The Apps show them in the Device tab's box card, as Production, Staging or a host, wherever General shows the Relay switch; when the box has named a different Relay, they say so and that one cable link moves the box. The box's NETWORK view names its Relay. The user can turn the Relay off in the App's settings (config `relay`, on by default); off, the daemon doesn't try it and leaves a link through it.

The simulator plays the box on the Relay with `tools/simulate-device.py --relay ws://127.0.0.1:8787`, against `wrangler dev` in vibebuddy-cloud; `npx wrangler dev --var GRACE_MS:5000` shortens the grace period for such tests (production never sets it).

## Chat (proposed)

**This section is a proposal (ADR-0027). The Relay, the voice service and the firmware don't implement it yet.**

Chat lets the box talk to the buddy itself, whether a computer is linked or not. The box keeps one socket, its Relay socket, and puts the `chat.*` messages below on it. They sit next to the Relay's own messages, not inside `data`, because their other end is our voice service (`vibebuddy-api`), not a computer. The Relay passes them to the service over a service binding, and passes its answers back. To the box it is all one socket. Chat is not end-to-end encrypted: the Relay and the service see it in the clear inside TLS (ADR-0027, Consequences).

Chat needs protocol version 2. A box that speaks Chat says `"v":2` in its hello. A Relay that offers Chat answers `{"t":"welcome","v":2}`, and only then sends `chat.available`. A box on a version 1 Relay has no Chat, and the minimum version stays 1.

### Offered

After welcome, and whenever it changes, the Relay tells the box whether Chat is offered:

- `{"t":"chat.available","on":true}`: a long K0 may start a Chat turn.
- `{"t":"chat.available","on":false,"reason":"…","message":"…"}`: Chat is off, and why. `message` is the English text the box shows, as for `voice.available`. The reasons:
  - `off`: no account has turned Chat on for this box. The box behaves as if Chat didn't exist: a long K0 does what it does today, with no panel.
  - `plan`: the box's Chat owner is no longer on the Paid plan. Title PAID PLAN.
  - `credit`: the owner's voice credit is used up. Title VOICE USED UP.
  - `unavailable`: the voice service or the model can't be reached. Title VOICE PAUSED.

A box that hasn't been told, or was last told `off`, has no Chat.

### Which one a long K0 starts

The colour on the screen decides (ADR-0027). A long K0 starts a Chat turn only when both hold:

1. No task in the box's latest `tasks` has the status `input_required`. That is the state the box draws in amber, the one that needs the user.
2. The last `chat.available` was `on:true`.

Otherwise a long K0 follows `voice.available` exactly as before ([`protocol.md`](protocol.md), "Voice commands (experimental)"). This holds whether a computer is linked or not, over USB, the local network or the Relay: with no computer, `voice.available` is off. While Chat is offered with a reason (`plan`, `credit` or `unavailable`) and no task waits for the user, a long K0 while Pomodoro is idle shows that reason on the voice panel for 6 s and records nothing, like `voice.available` with a reason. A box that has no Chat (`off`, or never told) keeps today's behaviour.

A task that starts waiting for the user during a Chat turn doesn't close the overlay or cut the recording or the reply short, the same as during a voice command ([`protocol.md`](protocol.md), "Voice commands (experimental)"). The overlay marks it in yellow, and its line is announced once, when the overlay closes. The screen is amber by then, so the next long K0 is a voice command.

### A turn

Chat turns are numbered by the same counter as voice commands: from 1 after each boot, shared by both. The box records while K0 is held, like a voice command, and sends:

- `{"t":"chat.start","turn":<n>,"character":"<id>"}`: recording has started. `character` is the id of the Character the box wears. It is left out for the built-in default Character. The service uses it for the persona and the voice.
- `{"t":"chat.data","turn":<n>,"seq":<k>,"p":<predictor>,"i":<index>,"a":"<base64>"}`: the next stretch of audio. The coding is the same as `VOICE DATA`: 24 kHz mono IMA ADPCM, low nibble first. `seq` counts from 0 without gaps. `p` (a signed 16-bit sample) and `i` (0–88) are the coder's state before the first nibble, so each message decodes on its own. `a` holds at most 768 base64 characters, which is 48 ms. That makes about 21 messages a second, inside the Relay's 50. A message that doesn't fit the socket's buffer right now is dropped whole, which leaves a gap in `seq`.
- `{"t":"chat.end","turn":<n>,"samples":<count>}`: K0 was released, or 30 s passed. `samples` counts every sample recorded, including those in dropped messages.
- `{"t":"chat.cancel","turn":<n>}`: the recording was under half a second, or the box gave the turn up. That means K2, a Pomodoro phase ending, or Chat being withdrawn. Sent while the reply plays, it also stops the reply: the service cancels the model's response and sends nothing more for that turn.

The Relay answers with messages that carry the same `turn`:

- `{"t":"chat.heard","turn":<n>,"text":"…"}`: what the model heard, cut to fit the screen. It may come after the reply's audio has started.
- `{"t":"chat.reply","turn":<n>,"text":"…"}`: the full text of the buddy's reply, once the model has finished saying it. There is one reply per turn. The box shows it when it comes, even if the audio started earlier.
- `{"t":"chat.audio","turn":<n>,"seq":<k>,"p":<predictor>,"i":<index>,"a":"<base64>"}`: the next stretch of the reply's audio. The coding and limits are the same as `chat.data`. The box starts playing once it has 300 ms buffered, and goes quiet rather than stutter if the buffer runs dry.
- `{"t":"chat.audio","turn":<n>,"end":true}`: the reply's audio is over. With `"error":"model"` as well, the model stopped partway: the box plays what it has and keeps the text.
- `{"t":"chat.done","turn":<n>}`: the turn is over. It comes after the audio's `end`. The overlay then behaves as after `voice.done`.
- `{"t":"chat.error","turn":<n>,"reason":"…","message":"…"}`: the turn is over. The reasons:
  - `not_heard`: no speech in the audio.
  - `busy`: another turn of this box is still running.
  - `plan`, `credit`, `unavailable`: as in `chat.available`. The Relay also sends `chat.available` `on:false` with the same reason.

  The box shows `message`, or a short text of its own, for 6 s.

The box ignores Chat messages for any turn but the one on its screen. With no word from the Relay for 30 s after `chat.end`, it shows NO ANSWER. That is shorter than a voice command's 130 s, because no Agent is involved. If the Relay socket drops during a turn, the turn ends with NO ANSWER. The service drops the turn too. Muting, the Pomodoro chime and a new push to talk stop a Chat reply as they stop a spoken reply, and the box sends `chat.cancel`.

### Turning Chat on

Only a computer turns Chat on, on its own Relay socket. That computer must be paired with the box and signed in, and its account must be on the Paid plan. It doesn't have to be linked through the Relay.

- `{"t":"chat.owner","on":true}`: the computer's account becomes the box's Chat owner, in place of any earlier one. The Relay's Durable Object for the box keeps the account id. The account keeps no list of boxes. The Relay answers with `status`, or with `{"t":"error","code":"signed_out"|"plan"}`. The socket stays open after either error.
- `{"t":"chat.owner","on":false}`: Chat is off for the box. Any paired computer may send it, signed in or not.

`status` gains `"chat":{"on":<bool>,"mine":<bool>}`. `mine` is true when the Chat owner is this computer's account. The App shows "Chat with the buddy" from it. NEW ID on the box ends Chat, because a new key is a new Durable Object. So does deleting the owner account. Nothing about Chat travels over the VibeBuddy Protocol: the box learns of it only from `chat.available`.

### How the service drives the model (informative)

This part lives in the closed `vibebuddy-cloud` repo. It is here so that both sides agree on what the messages mean. The model is xAI's realtime voice API, `wss://api.x.ai/v1/realtime?model=grok-voice-3.0`, used with the service's key, server side only.

- **Connecting.** The service sends one `session.update`:
  - `instructions`: the Character's persona, plus a line saying it is the buddy and can't reach the Agents from here.
  - `voice`: the xAI voice chosen for the Character.
  - `audio.input.format` and `audio.output.format`: both `{"type":"audio/pcm","rate":24000}`, with `transport` `binary`.
  - `turn_detection`: `null`.
  - `tools`: `web_search` and `x_search`.
  - `resumption.enabled`: `true`.

  It keeps `conversation.created`'s `conversation.id` for the box. Within 30 minutes it reconnects with `?conversation_id=` so the conversation carries on.
- **`chat.start`** sends `input_audio_buffer.clear`, after connecting if needed.
- **`chat.data`** is decoded from IMA ADPCM to PCM16 and sent as binary frames.
- **`chat.end`** sends `input_audio_buffer.commit`, then `response.create`. The service then charges the turn's model time to the owner's voice credit (ADR-0027, Open questions).
- **`chat.cancel`** sends `input_audio_buffer.clear` while recording, and `response.cancel` while replying.
- **The model's events** become the box's messages:

  | Model event | Message to the box |
  | --- | --- |
  | `conversation.item.input_audio_transcription.completed` | `chat.heard` |
  | Binary audio frames (`response.output_audio.delta`) | `chat.audio`, encoded to IMA ADPCM and split into 48 ms pieces |
  | `response.output_audio_transcript.delta` | collected, then sent as one `chat.reply` |
  | `response.output_audio.done` | `chat.audio` `end` |
  | `response.done` | `chat.done` |
  | `error` | `chat.error` `unavailable` |

## Not decided yet

Noticing a box that lost power without closing its socket: the Relay shows it online until the edge notices.
