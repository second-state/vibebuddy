---
status: proposed
---

# The buddy chats through the Relay with a speech-to-speech model our voice service runs

Meta's Muse Charm (December 2026, $299 with a year of 5G) is a pocket device with a small screen and a button that talks to an AI agent, with no phone needed. A box, and the ESP32 watch the box firmware can be ported to, could do the same over Wi-Fi. Today a box can't: every voice command goes to the resident session on the user's computer (ADR-0017), so with the computer asleep or out of reach, K0 does nothing.

We decided to add **Chat**: while no Agent is waiting for the user, a long K0 talks to the buddy itself, and the answer comes from a speech-to-speech model, Grok Voice by xAI (`grok-voice-3.0`, pinned) to begin with, that our voice service runs. The box reaches it over the Relay socket it already keeps open. Our service holds the model's key and drives the model. The box holds no credential and talks to no host but the Relay.

- **Chat is not a voice command.** A voice command still goes to an Agent through the resident session, and VibeBuddy still never answers one itself. Chat is the buddy answering for itself, in the persona of the Character it wears. It can't see the Agents, and it can't hand them work. Which one a long K0 starts follows the colour on the screen. While an Agent waits for the user (a task in `input_required`, drawn in amber), a long K0 is a voice command, as before. At any other time, with Chat on, it is Chat, whether a computer is linked or not. The user sees which one before they speak, and nothing has to guess what they meant.
- **The box talks only to the Relay.** Chat goes over the box's existing TLS WebSocket to the Relay, as `chat.*` messages next to the Relay's own (docs/relay-protocol.md, "Chat"). It is not inside `data`. The Relay passes Chat to `vibebuddy-api`, our voice service, over a Cloudflare service binding, and passes the answers back. The Relay stays a carrier: the Chat bridge is not part of the Relay's Worker (ADR-0018 keeps later online features out of it).
- **Our service drives the model.** For each box, `vibebuddy-api` opens xAI's realtime WebSocket with its own key. It sets the session itself: the Character's persona (from `characters/<id>/persona.md`) as `instructions`, an xAI voice chosen for the Character (see Open questions), the audio formats, and the tools. The box can't change any of these. The box and the service speak our protocol, not xAI's. So the model, or its vendor, can change without a firmware update.
- **Push to talk, as with voice commands.** The box records while K0 is held, in 24 kHz mono IMA ADPCM, the same coding as `VOICE DATA`. The service decodes it to PCM16 for the model, with manual turns (`turn_detection: null`, then `input_audio_buffer.commit` and `response.create` at the end of the recording). It encodes the model's 24 kHz PCM16 reply back to IMA ADPCM. The box never listens without K0 held.
- **Context lasts 30 minutes.** The service keeps one model conversation per box, and resumes it on the next turn within xAI's 30 minutes. After that, Chat starts over. We store no audio, transcripts or replies, as ADR-0018 already says.
- **Tools are only the model's own.** The model's server-side web search and X search are on, so the buddy can answer about the weather, the news or prices. There are no function tools on the box in this first version.
- **Chat belongs to an account, set from a computer.** A box is still never signed in (ADR-0018). A computer that is signed in, linked to the box and paired with it turns Chat on for that box. The App calls the switch "Chat with the buddy". The Relay's Durable Object for the box then keeps that account as the box's Chat owner. Chat is charged to that account's voice credit and needs the Paid plan, like the Relay itself (ADR-0023). The account still keeps no list of boxes: the box's Durable Object keeps the account. Turning the switch off, NEW ID on the box (a new key is a new Durable Object), or deleting the account ends it.

## Considered options

- **The box connects to xAI directly, with an ephemeral client secret.** xAI mints secrets of up to an hour for this. It saves one hop, a few tens of milliseconds against a model that takes about a second. It costs much more:
  - a second TLS session in the firmware, on RAM that is already tight. This is why ADR-0018 dropped the box calling our voice service directly.
  - anyone who reads the secret off the box can use our key until it expires, with any instructions and tools they like.
  - we could count secrets but not seconds, so voice credit couldn't be charged by use.
  - the firmware would speak xAI's protocol, so changing vendor would need a firmware update.
  - xAI doesn't serve every region, and a box in mainland China is unlikely to reach `api.x.ai` at all. Through our service, a region can get another model.
- **The user's own xAI key on the box.** The box key sits in unencrypted flash and has no hardware identity (ADR-0018). A watch is easy to lose, and its key would bill the user without limit.
- **The user's own xAI key on our server.** ADR-0023 rejects holding other people's secrets.
- **The bridge inside the Relay's Worker.** One Worker less, but the Relay would stop being a carrier. Its deploys would then carry voice billing, which ADR-0018 keeps out of it.
- **Recognition, a language model and synthesis chained by us.** We already have the parts (ADR-0024). But three calls in a row are slower than one speech-to-speech call, and Token Station has no synthesis yet.
- **Server-side voice activity detection, always listening.** It would be hands-free, but the box would stream every sound in the room. That is worse for privacy and battery, and against ADR-0019's rule that everything stays on the keys.
- **Chat only when no computer is linked.** This was the first draft. On 2026-12-09 we dropped it: a watch on the wrist is linked to a computer over the local network or the Relay for most of the day, so the buddy could almost never answer for itself. A box on the desk had the same problem.
- **Letting the model decide where a long K0 goes.** One push to talk for everything, and the model picks Chat or a voice command from what was said. The user can't tell in advance where their words go, and a wrong guess sends private talk to an Agent, or an instruction to nobody.
- **Reaching the resident session on the computer through the Relay.** That is what voice commands already do. It needs the computer on and awake, and Chat exists for when it isn't.

## Consequences

- This partly supersedes ADR-0017. The buddy now answers by itself, but only in Chat, never a voice command. `CONTEXT.md` gets the term **Chat**.
- This partly supersedes ADR-0018. The box gets a Chat owner, which the Relay keeps, not the account.
- This partly supersedes ADR-0015. Chat audio and text are not end-to-end encrypted: the Relay and our voice service carry them in the clear inside TLS, and xAI receives the audio and the persona. The README's "What the Relay sees" must say so before Chat ships.
- This sits beside ADR-0024. Our voice service gets a third key, the service's own xAI key, unless Token Station can carry xAI's realtime WebSocket (below).
- With Chat on, a voice command is possible only while an Agent waits for the user. To start new work by voice, the user turns Chat off in the App. Chat is off until an account turns it on, so nothing changes for anyone who doesn't.
- The Relay protocol goes to version 2: `chat.*` from the box, and `chat.owner` from a computer.
- The firmware routes a long K0 by the colour on the screen: to a voice command while an Agent waits for the user, to Chat at other times when the Relay offers Chat. It plays IMA ADPCM reply audio, where voice commands use MP3. The voice overlay, its titles and its timeouts stay as they are, and so does its rule that an Agent's news waits until the overlay closes: an Agent that starts waiting for the user during Chat doesn't cut the user off, and the next long K0, on an amber screen, is a voice command.
- The Mac, Linux and Windows Apps get the "Chat with the buddy" switch together, in the same release. It is shown only to a signed-in account on the Paid plan.
- The watch is just another box. Chat needs nothing the BOX doesn't have, so it is built and tested on the BOX first.

## Open questions

- **Token Station or our own xAI key.** ADR-0024 says our voice service uses only Token Station. If Token Station can proxy xAI's realtime WebSocket and charge by the second, Chat goes through it, and voice credit works as it does now. If not, `vibebuddy-api` holds one xAI key, reports each turn's seconds, and charges voice credit some other way. This needs bytefuture.
- **Price.** xAI's per-minute price for realtime voice, and the length of a session it allows, were not checked for this draft. Whether the service keeps the model connection open between turns, or opens it at each `chat.start` (about a second more), depends on them.
- **Regions.** For users xAI doesn't serve, the service could pick another speech-to-speech model per region. The protocol already allows this.
- **The Character's voice.** `CONTEXT.md` says the buddy has one announcement voice for its lines and spoken replies. Grok speaks only in xAI's voices: its built-in ones, or custom voices made with xAI's Custom Voices API. Each preset Character can be given the closest built-in voice, so in Chat the buddy would sound different from its lines. Making custom voices from our Characters' voices would close the gap, if their licences allow it.
- **Characters the user made.** They have no persona file in this repository. Until they do, Chat uses the default Character's persona and voice for them, or isn't offered.
