---
status: accepted
---

# This computer can speak the replies, and the Character's voice stays the default

A spoken reply needed the user's own key with a speech provider, and without one it stayed text. On 2027-01-01 dragon decided to offer a small voice that runs on the user's computer, next to the online ones, and to let the user choose. The Character's voice stays the default.

- **The model is mili-tts** (Apache-2.0): about 7 MB to download with its three voices, about 100 MB of memory, about 0.1 s a sentence on a Mac Studio, and Mandarin and English in one sentence. It is pure Rust and runs inside `vibebuddyd`, which grows by about 5 MB.
- **It is off until the user turns it on, and nothing is downloaded before that.** The App says that replies then no longer use the Character's voice. A user with no key for spoken replies is told that this is a way to hear them.
- **The user picks one of three voices, for every Character.** Announcements were made in advance and don't change.
- **While it is on, nothing else speaks a reply.** Until the model is ready, and when it fails, a reply stays text. The user may have turned it on so that their text stays at home, and a fallback would send it out without asking.

## Considered options

- **MeloTTS**, through sherpa-onnx: natural, but about 170 MB to download, and 32 MB more in `vibebuddyd`.
- **ShuoTTS**: 31 MB to download and a little less memory. dragon preferred the sound of mili-tts.
- **Downloading it with the App.** Most users would carry a model they don't use.

## Consequences

- The model's files are on Hugging Face, which some networks, such as those in mainland China, can't reach. There the download fails and the App says so. A mirror is still to be found.
- mili-tts is new and not on crates.io, so it is a git dependency at one commit, with the weights fixed by sha256. It brings a second git dependency of the same author.
- It reads some names unclearly (VibeBuddy, GitHub in two of the voices). Names it reads wrong can be given their sounds in `local_voice.rs`.
- The box plays only MP3, so LAME (LGPL-3.0) ships inside `vibebuddyd`.
