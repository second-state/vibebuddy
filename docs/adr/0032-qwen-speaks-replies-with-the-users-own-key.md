---
status: accepted
---

# Qwen speaks replies, with the user's own key

dragon found Qwen's voices better than ElevenLabs', and on 2027-01-01 decided that Qwen comes after the speech server of ADR-0029. Qwen's synthesis is not OpenAI's API, so that server can't be Qwen.

- **Qwen is one more way to speak replies, which the user picks.** By default the Character's voice stays. Qwen speaks in its own voices, for every Character, in spoken replies only, as with ADR-0029 and ADR-0030.
- **The key is the user's own**, from Alibaba Cloud Model Studio. It is kept in `voice-keys.json`, goes only to Alibaba, and is never sent back or logged. There is no fallback: a refused key or a failed call leaves the reply as text.
- **The user says where the key was made**, China (Beijing) or International (Singapore), since a key of one region is refused in another.
- **The model is fixed**, `qwen-audio-3.1-tts-flash`, the one Alibaba makes for live use. A voice belongs to one model, so the App offers five of that model's voices rather than a field for an id.
- **The daemon asks for bare 24 kHz PCM as server-sent events** and makes the box's MP3 itself, with LAME, as it arrives. The firmware doesn't change.
- **Only a 401 marks the key as refused.** Alibaba answers 403 when an account is in arrears or lacks the model, and another key wouldn't put that right. The reason is in the daemon's log.

## Considered options

- **Asking Alibaba for MP3.** The documentation offers 24 kHz MP3, and it is less to send. Whether its stream stays one MP3 from sentence to sentence, and at what bit rate, isn't documented. PCM leaves nothing to doubt.
- **The host of the user's workspace** (`{WorkspaceId}.cn-beijing.maas.aliyuncs.com`), which the documentation now recommends. The user would have to find and type it. The shared hosts take a key of any workspace. They get no new features since September 2026 but still work.
- **The WebSocket API.** It takes text piece by piece, but a reply's text is complete before it is spoken.

## Consequences

- Written from Alibaba's documentation and tested against a stand-in server. It has not been tried with a real key, and the time to the first sound is not known.
- If Alibaba closes the shared hosts, the user will need a field for their workspace's host.
