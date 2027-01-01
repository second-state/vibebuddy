---
status: accepted
---

# A speech server of the user's own replaces ours, and the Character's voice

Until now a voice command could be recognized only by Groq, with one fixed model, or by our voice service (ADR-0024). A spoken reply was always in its Character's voice. On 2026-12-29 dragon decided that the user can set their own speech recognition, and pick their own voice for replies. By default the Character's voice stays.

- **A speech server is an address, a model and a key if it needs one**, plus a voice for synthesis. It speaks OpenAI's API: `POST {address}/audio/transcriptions` and `POST {address}/audio/speech`. That covers OpenAI itself, many other vendors, and servers on the user's own computer or network. Recognition and synthesis are set apart from each other.
- **While one is set, nothing else is used for that job.** A server that fails or refuses the key is a failed turn or a silent reply. It never falls back to Groq, a Character's provider or our service. The user may have set it so that their voice stays at home, and a fallback would send it out without asking.
- **A voice on this computer (ADR-0030) comes first.** With "Speak replies on this computer" on, the daemon speaks the replies, and a speech server that is set waits until it is off.
- **A server that refuses a call is asked again at the next one.** This differs from a refused Groq key, which turns voice off until the key changes. A server of the user's own can be put right without a change in the App.
- **The voice the user picks speaks for every Character, in spoken replies only.** Announcements were made in advance and don't change. The lines of a Character the user makes still come from the voices of ADR-0023.
- **The daemon asks for WAV and makes the MP3 itself**, with LAME (`daemon/src/reply_audio.rs`). The box plays only MPEG-2 Layer III at 24 kHz. Servers answer at other rates, and a WAV says which. A server that makes only MP3 works when its MP3 is already 24 kHz. The firmware doesn't change.
- **This adds to the two kinds of key in ADR-0024.** The server's key is an own key: it is kept in `voice-keys.json`, goes only to that server, and is never sent back or logged. The address is shown in the App, so one with a user name, password or query in it is refused. Errors in the log say "your speech server" and not the address, which may be private.

## Considered options

- **Environment variables.** ADR-0024 took these away (`VIBEBUDDY_STT_*`), and an App user can't set them. They don't come back.
- **Only a model field for Groq.** It is less to set, but it doesn't open any other vendor or a server at home.
- **Asking the server for MP3.** Most make it at 44.1 kHz or don't say the rate, and the box drops such a reply without a word.
- **A pure Rust MP3 encoder.** The ones we found are young ports. LAME is C, which the build already compiles for SQLite, and it resamples too. It is LGPL, which fits our GPL-3.0-or-later.
- **A voice for each Character.** It is closer to what a Character is, but it is a table to fill in before the first reply sounds different.

## Consequences

- A reply goes to the server in pieces of at most 1000 characters. A server with a lower limit (Groq's own synthesis takes 200) refuses longer replies, which then stay text.
- The App doesn't try a server when it is saved. A wrong model or voice shows at the next voice command: recognition says so on the box, and a failed reply is silent, with the reason in the daemon's log.
