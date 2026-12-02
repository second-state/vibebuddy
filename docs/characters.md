# Characters

The buddy is a role: the one presence on the box that watches the agents and speaks up for you. A **Character** is who it is right now: a look, a voice, a persona and a set of lines, always shipped together in one Character pack. The original pixel robot is the default Character, VibeBuddy. Vocabulary is in [`CONTEXT.md`](../CONTEXT.md); the decisions behind this design are ADR-0007, ADR-0008 and ADR-0009.

The work comes in two phases:

1. **Lines.** Each Character gets a persona and a pool of lines for each occasion, written in advance. The look stays the robot. This is what makes the buddy feel like someone rather than a chime.
2. **Looks.** Sprite-sheet looks for other Characters, and importing a look the user made themselves.

## Phase 1: lines

### Occasions

An announcement speaks one line, drawn from the pool for its occasion. There are five ordinary occasions and seven special ones:

| Occasion id | When | Falls back to |
| --- | --- | --- |
| `input_required` | An Activity needs input | (built-in line) |
| `done` | An Activity is done | (built-in line) |
| `failed` | An Activity failed or is blocked | (built-in line) |
| `focus_done` | Pomodoro focus ended (after the chime) | (built-in line) |
| `break_done` | Pomodoro break ended (after the chime) | (built-in line) |
| `first_done` | The first done of the local day | `done` |
| `milestone` | The 5th, 10th or 20th done of the day | `done` |
| `late_night_done` | The first done between 23:00 and 05:00 | `done` |
| `late_night_input` | The first needs input between 23:00 and 05:00 | `input_required` |
| `greeting_morning` | First link of the day, 05:00 to 12:00 | silence |
| `greeting_afternoon` | First link of the day, 12:00 to 18:00 | silence |
| `greeting_evening` | First link of the day, 18:00 to 05:00 | silence |
| `long_session` | The first done after today's busy time passes another whole hour (up to three) | `done` |
| `welcome_back` | The first activity after three quiet hours, on a day already greeted | silence |

Rules:

- **One edge, one line.** A special occasion replaces the ordinary line rather than adding a second one.
- **The rarest wins.** When several special occasions fit the same done, late night beats first done, which beats a long session, which beats a milestone.
- **Late night is once a night**, shared between done and needs input. A night runs from 23:00 to 05:00 the next morning.
- **The greeting follows the link and the work, not the power.** The box restarts every time the daemon opens the serial port, so "booted" happens many times a day; and a box left plugged in overnight never sees the link come up in the morning. The greeting fires once a local calendar day, the first time the link comes up or an Agent does something, whichever comes first. A welcome back is the same kind of line for coming back to work later in a day: an Agent doing something after three quiet hours, never right after a greeting.
- **The buddy still never speaks up on its own.** Each special occasion rides an edge that would have made a sound anyway; the daily greeting is the one exception, and it happens once a day at the moment the user plugs in or starts working.
- **Mute wins.** A muted box swallows every line, special or not. The daemon still counts the occasion as used.

The daemon decides the occasion for agent announcements, because it owns today's stats, the clock and the link. The firmware raises the two Pomodoro occasions itself, as before; they get no late-night variants.

### Drawing a line

Each occasion has a pool: about 8 lines for `input_required` and `done`, 3 to 4 for the rest, around 55 in all. The firmware picks one at random, skipping the last 3 it played for that occasion (or all but one, when the pool is smaller than four). If the occasion has no lines in the current pack, it follows the fallback column; if the pack has none of those either, it plays the built-in line.

### Rules every line follows

Whatever the persona, every line:

1. lasts at most 3 seconds, and is easy to make out from across the desk;
2. never mentions a session, a project or any code. The persona never sees them;
3. never mocks the user when something fails;
4. for `input_required` and `late_night_input`, is unmistakably a call for attention. All of a Character's needs-input lines start with the same call-out, such as "Hey".

### Forms of address

Some lines call the user something: 老板, 大佬, 哥, 姐 or 亲 in Chinese, boss, captain or buddy in English, or nothing. The user picks one per language in the App; every Character of that language then says it. The forms are a fixed list because every line is synthesized in advance (ADR-0007): a name the user typed would need speech synthesis at the moment they type it.

A line in `lines.tsv` that can carry a form of address has `{address}` where it goes. `tools/make-character.sh` synthesizes it once without a form (the `{address}` and the comma that joins it dropped) into `pack.bin`, and once with each form of the Character's language into `address/<form>.bin`, which holds only those lines, first in their pools in row order. When it writes a Character, the App swaps the lines of the picked form in for the plain ones, so the box only ever holds one form.

### Characters at launch

Four Characters launched, a woman and a man in each language, each with its own persona and pool, all spoken by Volcano Engine Doubao voices; the one still offered is below. A Character speaks one language; the App suggests Characters in the UI language first, as it did for voices.

| Character id | Language | Voice |
| --- | --- | --- |
| `wanwanxiaohe` | zh | Doubao Wanwan Xiaohe |

They replace the four voices the App used to offer: Jessica and Chris (ElevenLabs) gave way to Amanda and Jackson, since the built-in voice is still ElevenLabs Jessica and two different voices both called Jessica would only confuse; Xiaohe 2.0 was dropped, and Ahu joined so Chinese has a man's voice too; he later became a Beijinger with a Beijing-accent voice. Amanda, Jackson and Ahu were retired on 2026-10-08, once Ada, Luna and Mei joined.

With no Character pack on the box, the built-in default Character speaks Jessica's original five fixed lines.

### Characters added later

VibeBuddy is mainly for programmers in Europe and North America, so three English-speaking women followed, each with a distinct personality, then three men, Hank, Kai and Dave, so the line-up isn't all women. Their voices come from ElevenLabs Voice Design (described in words, auditioned through the box's 16 kHz ADPCM path, then saved to the account) and are synthesized with `eleven_multilingual_v2`, steadier across 55 lines than `eleven_v3`. ElevenLabs sounds native in English where Doubao's English voices don't; Chinese stays with Doubao.

| Character id | Language | Voice |
| --- | --- | --- |
| `ada` | en | ElevenLabs, a witty Londoner with a modern Southern British accent |
| `luna` | en | ElevenLabs, calm late-night lofi |
| `mei` | en | ElevenLabs, an upbeat Chinese-American from the Bay Area who says "jiayou" now and then |
| `hank` | en | ElevenLabs, a greybeard engineer in his fifties: low, dry, few words |
| `kai` | en | ElevenLabs, a laid-back surfer and developer from San Diego |
| `dave` | en | ElevenLabs, an opinionated Danish developer in his forties: fast, punchy, a light Danish accent |

Each Character card in the App carries a one-sentence summary of who they are, so users can choose between them.

### Holiday Characters

A holiday is a Character like any other: its own look, voice, persona and lines in one pack, with nothing new in the firmware, the protocol or the App. Its lines are about the season, never a date, so the Character still makes sense the week after. It ships with the App, so it must be in a release about a week before the holiday. Backgrounds and colours for a holiday are not part of a Character (the state colours carry meaning) and are not planned.

| Character id | Language | Voice | Holiday |
| --- | --- | --- | --- |
| `tom` | en | ElevenLabs, a child's voice: a little Midwestern turkey | Thanksgiving |
| `pip` | en | ElevenLabs, a child's voice: a bright, bubbly little snowman | Christmas |

Their looks were drawn with ChatGPT's image generation from the description in `look.txt` (the local image model could not keep a turkey the same across four expressions), then cut out, scaled and set in their cells the way `tools/draft-look.py` does it.

### Company Characters

A company edition (ADR-0026) is a batch of boxes a company buys as a gift. Since 2026-12-02 it differs from an ordinary box only in its boot logo: the box wears the robot, and the App shows no company card. The edition image must still carry a Character pack under the edition id, which nothing plays; korekore.ai's `/edition-flash` puts the robot's there. Company assets live in a private repo, never this one. `tools/make_edition.py <dir> <out.bin>` takes the directory's `pack.bin` and an `edition.json` (`{"id", "name", "summary"}`, the id being the pack's) and builds the edition image, checked as the firmware checks it. An optional `"logo"` in `edition.json` names an image in the directory: the box shows it full screen for 2 s after it is switched on, never after a restart from the serial port. It is scaled to fit 320 × 240, the border takes the image's top-left color and transparent pixels become black (needs Pillow). `tools/flash-factory.sh <edition.bin>` flashes a box in one pass: the bootloader, the partition table, the firmware, the robot's pack in `voices` so the box starts up wearing the robot, and the edition image in the `edition` partition; then `tools/check-edition.py` checks that the box says `EDITION <id>` and `VOICES robot`. The box reports the edition in answer to hello ([protocol.md](protocol.md)), and `/v1/status` reports it as `device.edition`.

### Where the lines come from

Lines are written in advance, never when they are spoken (ADR-0007). For each Character the repo holds:

```text
characters/<id>/
  persona.md   who they are and how they talk
  lines.tsv    occasion<TAB>line, one line per row
```

A language model drafts `lines.tsv` from `persona.md` and the rules above (`tools/draft-lines.py` asks a local one); a person listens to the synthesized result and deletes what doesn't work. Nothing in the App or the daemon calls a language model. `tools/make-character.sh` synthesizes each line with the Character's TTS voice, normalizes it and builds the Character pack, which the App bundles.

### Making a Character

Users can make a Character of their own in the App (ADR-0023): start from a preset, edit the lines, pick a voice from `characters/voices.tsv` (the presets' voices and Jessica), and bring a look. The daemon makes the line audio (`POST /v1/characters`, [app.md](app.md#how-the-app-talks-to-the-daemon)) as `tools/make-character.sh` does, without Python or ffmpeg: each line is synthesized as 16 kHz PCM, with the user's own key for the voice's provider if there is one, otherwise by the voice service with `"for":"character"`, which only the Paid plan gets. A line with `{address}` is made once without a form and once with each form of the voice's language. Each line is trimmed of silence at -50 dBFS and normalized to a -1 dBFS peak. The daemon keeps everything in `config_dir()/characters/<id>/`, laid out as `characters/<id>/` is: `audio/` and `audio-address/` with each line's PCM, named as `make-character.sh` names it, and `pack.bin` and `address/<form>.bin`, encoded with the box's own ADPCM encoder (`firmware-rs/core/src/adpcm.rs`) byte for byte as `tools/character_pack.py` packs them, plus `manifest.json` with what was asked. A refusal stops the job and keeps the lines made; making it again makes only the rest. The App packs `pack.bin` with the look as it does a preset's.

In the App (Mac and Linux, the Character tab; details in [app.md](app.md#settings-window)), "Make a Character…" starts from a preset's `lines.tsv`, which the daemon serves (`GET /v1/characters/presets/<id>/lines`): lines can be reworded or removed, but every occasion of the preset keeps at least one, and `{address}` is the only thing in braces. The look is the preset's, or one the user brings with the same importer as their own Character's; the App keeps that one as `look.bin` in the Character's directory, next to the daemon's packs, so the Character can be written again later. Written to the box, a made Character is `pack.bin` with the lines of the picked form of address swapped in from `address/<form>.bin`, as for a preset, and the look, always under the made Character's id. Made Characters are listed beside the presets and can be written again on any plan, since nothing is synthesized again; one whose job stopped shows "Resume".

### Your own voice

A made Character can also speak in a voice the user cloned or designed in their own ElevenLabs or Volcano Engine account. Since 2026-11-03 the Apps offer Volcano Engine only to a user who already set a key for it; the daemon still takes it. We don't clone voices (ADR-0023): the provider does, with its own consent checks, and the daemon keeps only where the voice is. In the make form, "Your own voice…" takes the provider, the voice (picked from those the ElevenLabs key can read, or a pasted Volcano Engine speaker id) and a name, and Try sends them with the first line to `POST /v1/voices`. The daemon says the line with the user's own key for that provider and keeps the voice in `own-voices.json` in the config directory only when the provider speaks it. A Volcano Engine speaker id doesn't say which resource it is on, so the daemon tries `seed-icl-2.0`, `seed-icl-1.0`, `seed-tts-2.0` and `seed-tts-1.0` in turn and keeps the one that answered; a refusal while trying doesn't mark the key refused. Such a voice is listed after ours, has no language, and its lines and forms of address are the base preset's. Only the user's own key makes lines in it: the voice service can't reach a voice in someone else's account, so without the key the job stops with `own_key`. The lines, once made, need no key. A spoken reply from a box wearing the Character is in that voice while the own key is set and not refused, else in the base preset's voice. A kept voice can be forgotten unless a Character made here speaks with it.

### Character pack format

One Character pack fills the `voices` partition (2 MB, unchanged), written whole over the serial protocol exactly as voice packs were (`voice.begin` / `voice.chunk` / `voice.end`). Old firmware sees an unknown magic and falls back to the built-in voice.

1024-byte header, little endian:

```text
   0  magic "VBCP"
   4  u32 format version, currently 1
   8  u32 payload length (bytes after the header)
  12  u32 payload CRC32 (zlib)
  16  char[32] character id, NUL-terminated
  48  u32 sample rate, 16000
  52  u8  audio codec, 1 = IMA ADPCM, 4 bits, mono
  53  u8  occasion count (12)
  54  u16 line count, at most 111
  56  occasion table: per occasion, u16 first line index, u16 line count (0 = no pool)
 128  line table: per line, u32 offset from the start of the pack, u32 sample count
1020  u32 CRC32 of bytes 0..1020
```

Occasions are numbered in the order of the table above. Each line's audio is a standalone IMA ADPCM stream: predictor and step index start at zero, two samples per byte, low nibble first, `ceil(samples / 2)` bytes. The firmware upsamples 16 kHz to the codec's 24 kHz with linear interpolation and duplicates it to both channels.

At 16 kHz ADPCM a second of speech is 8 KB, so the whole pool is about 0.9 MB: writing it over the UART bridge takes about three minutes, as a voice pack did.

The Pomodoro chime is no longer baked into the two Pomodoro lines. The firmware keeps one copy of each chime and plays it before whichever `focus_done` or `break_done` line it picks.

### Protocol

Agent state events gain an optional `occasion` field naming a special occasion; it only changes which pool the announcement draws from:

```json
{"version":1,"event":"task.done","occasion":"first_done","tasks":[],"stats":["1 DONE","0 ASKS","0M BUSY"]}
```

The daily greeting is a new event that changes nothing on screen:

```json
{"version":1,"event":"buddy.say","occasion":"greeting_morning"}
```

Firmware that doesn't know `occasion` ignores it and plays the ordinary line; firmware that doesn't know `buddy.say` ignores the event.

## Phase 2: looks

Each of the four Characters gets a look of its own; the code-drawn robot stays the built-in default Character's look, shown when the box has no Character pack.

The robot is a Character the user can pick again at any time: it comes first on the Character tab. Like every other Character it has its own voice: the built-in voice's five fixed lines (`voices/jessica/`), which no other Character can replace. Its pack is `characters/robot/pack.bin`, like any other Character's, built by `tools/make-robot-pack.py`; it has no look, so the box draws the robot. Its card is marked Default. Earlier versions let a preset lend the robot its voice and lines; a box written that way shows the robot's card as not in use until the robot is written again. A box with no pack at all also counts as wearing the robot.

### Four key frames, moved by the firmware

A look is four still frames, not an animation: **normal**, **eyes closed**, **happy** and **sad**. The firmware does all the moving, so a look stays something an image model, or a person, can draw consistently:

| What the buddy is doing | Frame | Motion and marks |
| --- | --- | --- |
| Idle | normal, eyes closed for a blink now and then | breathes up and down |
| Working | normal | a slight sway, `...` above the head |
| Needs input | normal | `!?` above the head |
| Done | happy | hops |
| Failed | sad | sinks a little |
| Sleeping (lost link, sleepy tier) | eyes closed | `Z` floating up; on a lost link the whole screen is gray as before |
| Walking (leisure) | normal | slides sideways with a bob, mirrored when turning |

The skits with props (the ball, the book, the stars) stay with the robot; other Characters spend leisure walking, sleeping and resting. If four frames turn out to be too stiff, optional frames can be added on top later.

### Pixel spec

Each frame is **48 wide × 64 high**, drawn at 2× (96 × 128 on screen), with at most **16 colors** shared by the four frames, one of them transparent. A chibi figure is about twice as tall as it is wide; a square frame left half of it empty, and at 64 high on screen the head already reaches the title. A mockup of an image-model figure reduced to this spec on a real screenshot held up at 16 colors.

### State colors

A sprite is never recolored by state. The status bar and the task cards carry the state colors; on a lost link the whole Character is drawn gray, like the rest of the screen.

### Where looks come from

- **Preset looks.** A local image model (Qwen-Image) draws the base figure and edits it into the other three expressions; a script reduces the colors, removes the background and aligns the frames; a person approves the result. As with lines, the tool drafts and a person decides.
- **Custom looks.** The App's Character tab takes one to four images (normal, eyes closed, happy, sad, in file name order; one image stands in for all four) on a plain white or transparent background, made with any tool; "Copy a prompt" gives a starting prompt for an image model. The App removes the background, scales and aligns the figures and reduces the colors exactly as `tools/draft-look.py` does, and writes the result as the Character `custom`. It never calls an image model (ADR-0009). The Linux app has the same importer.
- **A custom Character is a custom look.** The user picks a preset Character to lend its voice, persona and lines.

### Storage

The look travels inside the same Character pack, so changing Character rewrites the whole pack (a look adds about 6 KB). The pack format gets a new version for it; packs without a look keep drawing the robot.
