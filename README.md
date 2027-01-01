# VibeBuddy

English | [简体中文](README.zh-CN.md)

VibeBuddy is a desk pet for your AI coding agents. It lives in a small ESP32-S3 box next to your keyboard and keeps an eye on Codex, Claude Code, OpenCode, GitHub Copilot CLI, Pi, Antigravity and your GitHub Actions runs, so you don't have to. When an agent needs you, finishes, or fails, the buddy tells you with an animation, a task card and a short spoken line.

The buddy is an original character. Codex was the first agent it supported, but the device protocol isn't tied to any one client: any local program or script can send it events.

(The project used to be called VibeBuddy; the repository, the `vibebuddyd` daemon and the VibeBuddy Protocol keep that name.)

[![Watch the 2-minute intro](docs/images/intro-poster.jpg)](https://www.youtube.com/watch?v=lLEFGSrcwDA)

**Rather not build one?** A ready-to-use VibeBuddy, assembled, flashed and tested, is in stock at [vibekeys.dev](https://vibekeys.dev/vibebuddy.html?utm_source=github&utm_medium=readme&utm_campaign=vibe-buddy-launch). Everything it runs is the open-source code in this repository.

## On the box

Screen captures from a real box running the Rust firmware. Status scenes use example task names and daily stats; Pomodoro scenes show the live timer.

| Working | Input required |
| --- | --- |
| ![Working on a firmware build](docs/images/device-working.png) | ![Waiting for a review while another agent works](docs/images/device-input-required.png) |
| **Done** | **Failed** |
| ![A completed App test run](docs/images/device-done.png) | ![A failed App test run](docs/images/device-failed.png) |
| **Ready** | **Multiple agents** |
| ![The buddy waiting for activity](docs/images/device-ready.png) | ![Claude Code, Codex and CI tasks on the same screen](docs/images/device-multi-agent.png) |
| **Pomodoro focus** | **Pomodoro paused** |
| ![The 25-minute focus timer running](docs/images/device-pomodoro-focus.png) | ![The focus timer paused with K0](docs/images/device-pomodoro-paused.png) |

## What it does

- **Watches your agents.** Codex, Claude Code and GitHub Actions all feed the same stack of up to three task cards, newest on top. Each card shows which agent it is (`CX:` Codex, `CC:` Claude Code, `OC:` OpenCode, `CP:` GitHub Copilot CLI, `PI:` Pi, `AG:` Antigravity, `CI:` GitHub Actions), the session's name and the project, and how long it has been in its current state.
- **Speaks up only when it matters.** The buddy shows idle, working, needs input, done, failed and disconnected. It says one short line when an agent needs your input, finishes or fails, and stays quiet while agents work.
- **Keeps today's stats.** When nothing is going on it cycles through what got done today and now and then does a little something.

It has three modes:

- **On duty** (the default): watches your agents and calls you when something happens. Each running task gets a card with its agent's icon, three to a page; with more, the pages turn by themselves. Along the bottom it shows what each key does when you press it and when you hold it.
- **Pomodoro**: a focus timer, 25 minutes of focus and 5 of break. K0 starts, pauses and resumes, and a long press gives up; K1 switches between On duty and Pomodoro, and a long press opens the box's menu (volume, mute, status); K2 still takes you to the agent's window, and a long press mutes. Each phase ends with a chime and a spoken line, and the next one waits for you to press K0. Today's finished sessions and focus time are kept on the box, reset daily, and survive a restart.
- **Leisure**: after On duty has been idle long enough, the buddy goes off to play. After five minutes it starts little skits (patrolling, kicking a ball, reading, counting stars, hide-and-seek, startling itself awake, talking in its sleep); after half an hour it gets sleepy and dims; at night, after 90 minutes of sleep, it turns the backlight off. Any agent activity or button press brings it straight back on duty.

Some boxes have a touchscreen. On one, tap a task card (each shows a pointer at its right edge) to go to that agent's window (K2 goes to the most pressing one), swipe up or down to see more cards, tap a row of the box's menu to pick it, tap a key hint at the bottom of the menu to press that key or outside the menu to close it, and tap the buddy to pet it. Everything else stays on the keys, which work the same on every box.

Pomodoro runs entirely on the box: its timer and today's tally keep going without the Mac. Leisure's state also lives in the firmware, but it needs a live link to the daemon: if the box hears nothing from the Mac for 15 seconds it counts the link as lost, and Leisure returns to On duty until the link is back. Design notes: [`docs/pomodoro.md`](docs/pomodoro.md) and [`docs/leisure.md`](docs/leisure.md).

**Status:** the display and voice have passed on-device acceptance, and Codex, Claude Code and GitHub Actions are all connected. See [`docs/roadmap.md`](docs/roadmap.md) for what's next.

## What you need

- **The box:** a VibeBuddy (ESP32-S3, 16 MB flash, 8 MB PSRAM), with LCD, speaker and three buttons. One USB-C cable powers it, flashes it and carries events. [Order one](https://vibekeys.dev/vibebuddy.html?utm_source=github&utm_medium=readme&utm_campaign=vibe-buddy-launch) that ships assembled and flashed, or see [`docs/hardware.md`](docs/hardware.md) to build your own.
- **A Mac** (Apple silicon or Intel) with macOS 13 or later, or a Linux or Windows machine (experimental, see below).
- **At least one agent:** Codex or Claude Code. GitHub Actions support uses the `gh` CLI you're already signed in to.

## Getting started

1. Install with Homebrew: `brew install --cask second-state/tap/vibebuddy`. Or download the DMG from the [latest release](https://github.com/second-state/vibebuddy/releases/latest) (`VibeBuddy-<version>-arm64.dmg` for Apple silicon, `VibeBuddy-<version>-x86_64.dmg` for Intel) and drag VibeBuddy to Applications. Either way the app then updates itself.
2. Plug the box into the Mac.
3. Open VibeBuddy. First-run setup walks you through:
   - finding the box (it blinks so you know it's the right one), and updating its firmware if a newer one is out;
   - connecting your agents: Codex, Claude Code, OpenCode, GitHub Copilot CLI, Pi and Antigravity (you see the exact change to their hook config before it's written);
   - picking a character and writing it to the box (the default robot comes first);
   - putting the box on Wi-Fi, so this Mac reaches it without the cable;
   - launching at login.

After that VibeBuddy lives in the menu bar as Kore; open the app again any time to bring up Settings. Click Kore for a panel that tells you whether the box is online, which mode it's in and how much got done today. Settings has a sidebar with six pages: Character (who the buddy is, and the volume), Agents, Conversation (voice commands), Device (firmware updates, screenshots), General (including the interface language) and Advanced. Firmware is released on its own: when a newer one the app can run is out, VibeBuddy downloads it and Settings → Device offers to update the box, which you confirm.

K2 takes you back to where a session runs: the agent's own app, or any terminal or editor it runs in. In Ghostty, iTerm2 and Terminal it goes straight to the session's tab once you let VibeBuddy control that terminal (Settings → Agents asks for it); in Warp and Rex, and inside tmux in any terminal, it does so with nothing to allow. A session over SSH has no window to go back to.

If a release isn't signed yet, macOS blocks the first launch; allow it under System Settings → Privacy & Security.

### Linux (experimental)

For x86_64 Linux with systemd; tested on Omarchy (Arch, Hyprland). Download `VibeBuddy-<version>-linux-x86_64.tar.gz` from the [latest release](https://github.com/second-state/vibebuddy/releases/latest), then:

```bash
tar xf VibeBuddy-<version>-linux-x86_64.tar.gz
cd VibeBuddy-<version>-linux-x86_64 && ./install.sh
```

On Arch and Omarchy you can install the same release as a pacman package instead. It goes in system-wide, and a udev rule gives you access to the box without joining a group:

```bash
git clone https://github.com/second-state/vibebuddy
cd vibebuddy/packaging/aur/vibebuddy-bin && makepkg -si
systemctl --user enable --now vibebuddyd && vibebuddy-hook install
```

It will be on the AUR as `vibebuddy-bin` once AUR registration reopens. To build from source instead, run `packaging/linux/install.sh` in a checkout with a Rust toolchain; it builds everything. Either way, the script installs the binaries into `~/.local/bin`, runs `vibebuddyd` as a systemd user service, puts the VibeBuddy app in the launcher and at login, and adds the hooks to Claude Code and Codex, whichever this machine has (Codex then wants you to trust them: `/hooks` in the terminal, or Settings › Hooks in the Codex app). Run it again to upgrade. The daemon needs to be in the group that owns `/dev/ttyACM*` (`uucp` on Arch, `dialout` on Debian and Ubuntu); the script tells you if it isn't. Config lives in `~/.config/vibebuddy`, stats in `~/.local/state/vibebuddy`, and when the box is gone for 30 seconds you get a desktop notification through `notify-send`.

On Hyprland, K2 brings back the terminal window the session runs in, on whatever workspace it is; inside tmux it first switches your tmux client to the session's pane. A session over SSH has no window to go back to. The app is a tray icon (Kore; click it for settings) plus a settings window with the same pages as on the Mac, in the same korekore look. It is only a client: quitting it leaves the daemon, and the box, running. Device → Refresh shows what the box's screen shows, and Save image puts it in your Pictures folder. Character lists the Characters the script installed, plays a preview of each, and writes the one you pick to the box; Agents shows each agent's hook and connects, repairs or removes it after showing what it will write; Device offers newer firmware once the daemon has downloaded it (with a notification, once per version) and flashes a firmware zip from a file, as on the Mac. General has Launch at login. The first launch opens a short guide in the settings window: find the box (with help when it doesn't show up, and VibeBuddy firmware for a factory box), pick a character, and put the box on Wi-Fi. The script has already connected the agents and set up the start at login, so those pages are left out. Launching the app again while it runs opens the settings window. Omarchy keeps tray icons in a drawer behind the bar's chevron, so the app pins its icon to the bar the first time it runs; unpin or hide it there (right-click the chevron) and it stays that way. On Omarchy 4 the script also adds VibeBuddy's [bar plugin](https://github.com/second-state/omarchy-vibebuddy-plugin) (with the pacman package, run `omarchy plugin add https://github.com/second-state/omarchy-vibebuddy-plugin --enable` yourself): the face in the bar, with a panel for the box's status, today's stats and the volume. While the plugin is in the bar the app leaves out its tray icon, and brings it back if you disable the plugin. General → Language overrides the system language, as on the Mac. To make the settings window float on Omarchy, add `o.window("^vibebuddy$", { float = true, center = true, tag = "-default-opacity", opacity = "1.0 1.0" })` to `~/.config/hypr/hyprland.lua`: floating, centred and opaque, at the size the app asks for. Omarchy's own `floating-window` tag would pin it to 875 × 600 instead; like every Hyprland window it moves with Super + drag. To remove everything, run `vibebuddy-hook uninstall`, then `systemctl --user disable --now vibebuddyd`, then delete the files the script installed.

### Windows (experimental)

For x86_64 Windows 10 and 11. Download `VibeBuddy-<version>-windows-x86_64-setup.exe` from the [latest release](https://github.com/second-state/vibebuddy/releases/latest) and run it. The installer isn't signed yet, so SmartScreen warns first: choose More info, then Run anyway. It installs for you alone, with no admin prompt, into `%LOCALAPPDATA%\Programs\VibeBuddy`, adds VibeBuddy to the Start menu, starts it at login (a box on the installer's last page) and adds the hooks to the agents this computer has. Run a newer installer to upgrade; uninstall from Settings → Apps, which also takes the hooks out.

The app is a notification area icon (Kore; click it for settings, right-click for the menu) plus the same settings window as on Linux. Unlike on Linux, the app runs the daemon itself, as the Mac app does, so quitting it takes the box offline. Windows 10 and 11 need no driver for the box. Config lives in `%APPDATA%\VibeBuddy`, stats and the daemon's log in `%LOCALAPPDATA%\VibeBuddy`, and when the box is gone for 30 seconds you get a notification. K2 brings back the window the session runs in: the Windows Terminal window, the console, or the editor (with several Windows Terminal windows open it picks the frontmost, and it can't pick the tab). Not on Windows yet: voice commands need Developer Mode (Codex's sign-in is linked with a symlink), and Character previews don't play.

## How it works

```text
Local programs / agents / Codex / scripts
                |
                | HTTP / Unix socket
                v
             vibebuddyd
                |
                | transport abstraction
                v
          USB Serial / USB CDC
                |
                v
           ESP32-S3 box
                |
      LCD / speaker / buttons
```

- `vibebuddyd`: the local daemon. It takes in events, connects to the box, reconnects, routes and keeps state.
- `beacon`: a command-line client that only talks to `vibebuddyd` and never opens the serial port itself (planned).
- `vibebuddy-fw`: the ESP32-S3 firmware. It only handles device I/O and VibeBuddy Protocol messages.
- VibeBuddy Protocol: an extensible NDJSON protocol, independent of the transport.

### Agents

Codex and Claude Code connect through local hooks. Both feed the same aggregator, and the task card's first line is the name the agent gave the session (the Claude app's conversation title, or Codex's thread name or branch), with the project name on the second line. Without a session name the project name goes first. The project name comes from the git root, so working in a subdirectory or worktree still shows the project.

The hook is a Rust binary in [`hook/`](hook/) (`vibebuddy-hook codex` / `vibebuddy-hook claude`). The app copies it to `~/Library/Application Support/VibeBuddy/bin/` and writes it into your user-level config, so it needs no Python and keeps working if you move the app (ADR-0005).

- Codex: six events in `~/.codex/hooks.json`. After they're written, review and trust them once in Codex: `/hooks` in the terminal, or Settings › Hooks in the Codex app. See [`docs/codex-adapter.md`](docs/codex-adapter.md).
- Claude Code: eight events in `~/.claude/settings.json`. See [`docs/claude-adapter.md`](docs/claude-adapter.md).
- OpenCode: a plugin of VibeBuddy's own at `~/.config/opencode/plugins/vibebuddy.js`, which hands each event to the hook.
- GitHub Copilot CLI: a hooks file of VibeBuddy's own at `~/.copilot/hooks/vibebuddy.json`. Copilot passes no reply at the end of a turn, so a question left at the end is announced as done.
- Pi (1.1.0 or later): an extension of VibeBuddy's own at `~/.pi/agent/extensions/vibebuddy.js`, which hands each event to the hook. A dialog an extension opens mid-run counts as waiting on you.
- Antigravity (the app and the `agy` CLI): a `vibebuddy` entry of VibeBuddy's own in `~/.gemini/config/hooks.json`; your other entries stay. An app conversation's card shows the title the app's sidebar shows. Like Copilot, a question left at the end of a turn is announced as done. Antigravity's hooks say nothing when a turn waits on your approval or you cancel it: VibeBuddy reads both from the CLI's log, but the app's turns stay working while they wait, and a canceled app turn stays working until it expires. There is no link back to a conversation, so K2 brings the app or the CLI's terminal forward. The Antigravity IDE reads the same hooks file, so its turns show too, but it isn't tested.

OpenCode's, Copilot's and Pi's files belong to VibeBuddy alone: connecting writes the whole file and removing deletes it, without touching your own config.

**Privacy:** the hook only forwards session and turn IDs, event names and the working directory. It never forwards prompts, assistant replies, transcripts or tool results. Both agents share the same rule for deciding whether the assistant is waiting for your answer.

### GitHub Actions

GitHub Actions doesn't use a hook: `vibebuddyd` polls `gh run list` every 30 seconds, using your existing GitHub login. **There's nothing to configure.** The repositories to watch are the projects an agent worked in during the last hour, and `owner/repo` is read from the `origin` remote in `.git/config`. See [`docs/ci.md`](docs/ci.md).

### Sending your own events

Anything that can make an HTTP request can put a card on the box:

```bash
curl -H 'content-type: application/json' \
  --data '{"version":1,"event":"task.done","title":"Hello"}' \
  http://127.0.0.1:7331/v1/events
```

See [`docs/protocol.md`](docs/protocol.md) for the events.

A tool with sessions of its own, such as a browser extension or an agent VibeBuddy doesn't know yet, can have task cards like an agent's. It sends its lifecycle to `/v1/agent-hooks` as `external`:

```bash
curl -H 'content-type: application/json' \
  --data '{"agent":"external","session_id":"chat-1","event":"working","title":"Plan the launch","subtitle":"Marketing"}' \
  http://127.0.0.1:7331/v1/agent-hooks
```

- `event`: `working`, `needs_input`, `done`, `stopped` (interrupted or failed) or `session_end`.
- `session_id`: any text that stays the same for one session. An optional `turn_id` tells the session's turns apart.
- `title` and `subtitle`: the card's first line and its gray line. Send them when a turn starts; the turn's later events may leave them out, and the card keeps them. The box draws ASCII letters and digits only, in capitals, and a title of up to 23 characters.

These cards share one icon, and the Agents page doesn't list the tool: there is no hook for VibeBuddy to connect or remove. A box whose firmware doesn't have the icon yet shows `EX:` before the title. To say which tool a card is from, put its name in `subtitle`.

### Updates

The App and the box's firmware are released separately, and VibeBuddy looks for new versions of both ([ADR-0010](docs/adr/0010-firmware-and-app-release-separately-behind-an-update-manifest.md)). Apart from the Relay (next section), this is the only time it contacts anything on the internet:

- **When**: when it starts, once a day, and when you click Check now in Settings → General.
- **What it sends**: your platform (`macos-arm64`, `macos-x86_64`, `linux-x86_64` or `windows-x86_64`), the App's version and the box's firmware version. Nothing else: no ID, no hook data, nothing about your agents or projects. On the Mac, Sparkle also fetches the App's update feed, sending the usual User-Agent with the App's name and version; its system profiling stays off.
- **Where**: a signed list of releases at `https://updates.korekore.ai/vibebuddy/manifest.json` (and Sparkle's `appcast.xml` next to it), served by Cloudflare. The downloads themselves come from GitHub Releases.
- **What happens**: nothing is installed without you. A new App opens Sparkle's window on the Mac, where you can install, wait or skip; on Linux and Windows, General says how to upgrade. Newer firmware is downloaded and checked in the background, then Settings → Device offers it with a button.
- **Turning it off**: Settings → General → Check for updates. Builds from source have it off by default; the builds on the Releases page have it on.

### Wi-Fi and the Relay

Put the box on Wi-Fi (Settings → Device, with the box on the cable) and VibeBuddy reaches it without the cable: over the local network when this computer is on the same one, or through the VibeBuddy Relay when it isn't. The cable wins whenever it's plugged in, and moving between them doesn't drop the link ([ADR-0012](docs/adr/0012-the-relay-is-a-closed-cloudflare-service-with-pairing-not-accounts.md)). The box remembers up to 5 networks, say the office and home, and joins whichever it finds ([ADR-0023](docs/adr/0023-the-box-remembers-several-wi-fi-networks.md)); Settings → Device lists them and forgets each one.

- **Pairing**: the box and each computer have their own key. A computer pairs with the box when it's plugged in; nothing else can link to the box, over the network or the Relay.
- **What the Relay sees**: it runs on Cloudflare at `relay.korekore.ai`. While the box is on Wi-Fi it keeps a connection there, which carries its key, the names of the computers paired with it, and, while a computer is linked through the Relay, the lines that drive the box. Those lines (agent states, task titles, project names) are end-to-end encrypted between the computer and the box with the keys they exchanged when pairing, so the Relay can't read or change them; it sees which computer is linked to which box, when, and how much they send. The local network link is encrypted the same way. Firmware older than this links in the clear until it is updated over USB.
- **Turning it off**: Settings → General → Reach the box through the VibeBuddy Relay. With it off, this computer never contacts the Relay. The box still connects to it while it's on Wi-Fi; forget its networks to stop that.

### Giving the box to someone else

The box has its own key, which computers pair with when it's plugged in. Before the box changes hands, or if you think its key has leaked, give it a new one: hold K1 for the menu, then COMPUTERS → NEW ID, and confirm twice. The box makes a new key and forgets every paired computer, its Wi-Fi networks and its Relay, then restarts. Its Character, voice, volume and today's tally stay. Every computer then pairs again the next time it's plugged in, and the Wi-Fi networks are set again from the App. To forget the computers but keep the key, use FORGET ALL in the same place.

## Development

Everyday tasks live in the [`justfile`](justfile); run `just` to list them. See [`CONTRIBUTING.md`](CONTRIBUTING.md) for how to set up, test and send changes. The docs to start with are [`docs/architecture.md`](docs/architecture.md) (boundaries and decisions), [`CONTEXT.md`](CONTEXT.md) (domain terms), [`docs/pet.md`](docs/pet.md) (the buddy's design), [`docs/protocol.md`](docs/protocol.md) (protocol decisions), [`docs/references.md`](docs/references.md) (what we borrow from other projects, and where we stop) and [`LESSONS.md`](LESSONS.md) (lessons learned).

### Repository layout

```text
app/       # the macOS menu bar app (SwiftPM)
desktop/   # the Linux and Windows tray app and settings window (iced)
daemon/    # vibebuddyd
hook/      # vibebuddy-hook, the Codex and Claude Code hook
protocol/  # VibeBuddy Protocol types and codec
firmware-rs/  # vibebuddy-fw in Rust: core (no hardware) and device (hardware glue)
firmware/  # the previous C firmware (ESP-IDF), kept as a fallback
voices/    # announcement voices, one directory per voice
docs/      # architecture, protocol, hardware evidence, roadmap
tools/     # detection, flashing and asset scripts
```

### Firmware

The firmware is Rust (esp-hal + embassy, `no_std`) in two layers: [`firmware-rs/core`](firmware-rs/core) holds all the logic that doesn't touch hardware, and [`firmware-rs/device`](firmware-rs/device) is only hardware glue. The reasoning is in [ADR-0006](docs/adr/0006-firmware-in-rust-with-esp-hal.md), and the first on-device acceptance steps are in [`docs/firmware-bringup.md`](docs/firmware-bringup.md).

Install the Xtensa toolchain and espflash once (espflash builds the images), plus esptool, which writes them:

```bash
cargo install espup espflash --locked
pip install esptool
espup install --targets esp32s3
```

Connect the box's `USB-SLAVE` port, then:

```bash
just flash /dev/cu.usbmodem8401
uv run --with pyserial python tools/serial-hello.py /dev/cu.usbmodem8401
```

`just flash` builds the three images (bootloader, partition table, app) and writes them with a single esptool `write-flash`, together with a blank `otadata` so the box boots the app just written: one connection, one reset at the end. It leaves the `voices` partition and the settings area alone, so changing firmware keeps your voice.

Before flashing you can check the hardware-independent parts on the Mac: `just test-firmware` runs the firmware-core tests (state machine, drawing, serial protocol, storage, codec sequences) and compares the Rust and C firmware's screens pixel by pixel.

The firmware uses the custom partition table in [`firmware/partitions.csv`](firmware/partitions.csv) (a 4 MB app partition), because the voice assets no longer fit in the default 1 MB. espflash can't parse the custom subtype of the `voices` partition, so [`tools/make-partition-table.py`](tools/make-partition-table.py) compiles the table; the result matches ESP-IDF's `gen_esp32part.py` byte for byte.

The C firmware (`firmware/`, ESP-IDF) stays as a fallback until the Rust firmware finishes on-device acceptance: `just flash-c /dev/cu.usbmodem8401` flashes it back.

If the box is only connected through its `UART` port (the CH343 bridge, `/dev/cu.usbmodem5909…`), don't use `just flash`: with the default write block size it erases flash and then fails to write. Use [`tools/flash-bridge.sh`](tools/flash-bridge.sh), which flashes with `--no-stub` and 256-byte blocks, writing the partition table first as a test and then the app:

```bash
launchctl bootout gui/$(id -u)/com.vibebuddy.vibebuddyd
tools/build-firmware.sh
./tools/flash-bridge.sh /dev/cu.usbmodem59090668961 partition
./tools/flash-bridge.sh /dev/cu.usbmodem59090668961 app
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/com.vibebuddy.vibebuddyd.plist
```

`just flash` overwrites whatever firmware is on the box, including the factory `xiaozhi` firmware. Back it up first if you might want it back.

To find the box's serial port, run the probe once with the box unplugged and once plugged in:

```bash
./tools/detect-device.sh baseline
./tools/detect-device.sh connected
diff -ru .probe/baseline .probe/connected
```

The results can include your machine's USB device identifiers, so `.probe/` is ignored by Git.

### The app

The Mac app is a menu bar app. It carries `vibebuddyd` and `vibebuddy-hook` inside its bundle and supervises the daemon, replacing the old LaunchAgent. If it finds the old LaunchAgent, it offers to remove it and take over. Design: [`docs/app.md`](docs/app.md).

```bash
just install    # build the app, install it to /Applications and launch it
```

The app builds with SwiftPM and only needs the command-line tools. Packaging also collects third-party license notices with `cargo-about`; install the same version CI uses once, or the build stops at the license step:

```bash
cargo install cargo-about --version 0.9.2 --locked --features cli
```

`swift run --package-path app SelfTest` runs the view-model self-test.

### The daemon

Run `vibebuddyd` on its own:

```bash
cargo run -p vibebuddyd
```

By default it only listens on `127.0.0.1:7331` and finds the box by its Espressif USB Serial/JTAG ID, `VID:PID 303A:1001`. `VIBEBUDDY_BIND` changes the listen address, `VIBEBUDDY_SERIAL_PORT` names a serial port explicitly, and `VIBEBUDDY_USB_SERIAL` picks one box among several identical ones; without it, the daemon connects to the box that has reported VibeBuddy firmware to it before, and when none of several devices is that box, the app asks which one is. Either variable shows up in the app's Device tab, so a pin left set can't pass for a missing box. A box running other firmware, such as Muse, is written nothing. HTTP `202 Accepted` means the event entered the bounded send queue; whether the box actually received it is what the daemon logs from the box's reply.

Voice commands are in beta and off by default: turn them on with the Voice commands switch in Settings → Conversation, on the Mac and on Linux, and the box gets push-to-talk on a long K0. If you set your own [Groq](https://console.groq.com/keys) key under Your own keys in Settings → General, your recordings go straight to Groq, and you don't need to sign in. Without one, when you are signed in to your VibeBuddy account, our voice service recognizes your speech and uses your voice credit. A new account gets $1 of voice credit with its first command. Settings → General shows how much is left. You can also set a speech recognition server of your own there: any that works like OpenAI's, or one on your computer. Your recordings then go only to it. Or pick On this computer under Speech recognition in Settings → General: it needs no key and no sign-in, your recordings stay on the computer, and it downloads about 77 MB the first time. With none of these, the box shows SET VOICE KEY. Spoken replies need your own ElevenLabs key for now, a speech server of your own, which speaks in a voice you pick instead of the character's, or Speak replies on this computer, a switch in Settings → General: this computer then speaks them in one of three voices instead of the character's, with no key, and it downloads about 7 MB the first time. Without any of them, replies stay text. Your own Codex answers, or, if you'd rather, your own Claude Code with your own Anthropic API key (a Claude subscription can't be used). The same tab shows your last voice commands and the buddy's spoken replies, which Agent answers, and the API key. For development, `VIBEBUDDY_RESIDENT_SESSION=1` keeps them on. See [`docs/resident-session.md`](docs/resident-session.md).

The app normally supervises the daemon. On a development machine without the app you can install it as a LaunchAgent with [`packaging/com.vibebuddy.vibebuddyd.plist`](packaging/com.vibebuddy.vibebuddyd.plist), but don't run both: they'd fight over the serial port. For the app, the daemon also serves `GET /v1/status`, SSE `/v1/status/stream`, `/v1/config`, `/v1/device/{identify,volume,choice,screenshot,voice-pack,firmware}` and `/v1/daemon/restart`.

When sending through the box's CH343 UART bridge, the daemon writes in line-rate chunks: the bridge can't take more than about two hundred bytes of continuous data and garbles the content without changing its length. The native USB port doesn't have this problem. Once the box reports its build, the daemon and the firmware move the bridge from 115200 to 921600 baud, so voice commands work there too; with older firmware it stays at 115200 and voice is off there (docs/protocol.md, "Link speed on the UART bridge"). See [`LESSONS.md`](LESSONS.md).

### Releases

CI builds releases. The App and the firmware release separately (ADR-0010). [`release-app`](.github/workflows/release-app.yml) builds the Mac app on an Apple silicon runner, once for Apple silicon and once for Intel (each packed into a DMG with `app/scripts/make-dmg.sh`), the Linux tarball on Ubuntu 22.04 (`packaging/linux/make-tarball.sh`) and the Windows installer with Inno Setup (`packaging/windows/make-installer.sh`), testing on each.

- Commits on main that touch what goes into the packages (`app/`, `daemon/`, `desktop/`, `hook/`, `protocol/`, `voices/`, `packaging/`) only produce test artifacts kept for 7 days.
- A `vX.Y.Z` tag notarizes the app and publishes one GitHub Release with the DMG, the Linux tarball and the Windows installer. The tag must match `version` in `Cargo.toml`, or the build fails.
- Before releasing, write `docs/releases/vX.Y.Z.md`: a few bullets on what the version does. It opens the release notes, and CI adds the downloads after it. A `vX.Y.Z.zh-Hans.md` next to it gives the Chinese notes the App shows; without one it shows the English.
- Then releasing is one command on a clean main: `just release 0.3.0` checks that file, updates the versions in `Cargo.toml` and both lockfiles, commits, tags and pushes.
- [`release-firmware`](.github/workflows/release-firmware.yml) builds the firmware on Linux. A `firmware-vX.Y.Z` tag publishes its own Release, never marked latest, with `VibeBuddy-firmware-vX.Y.Z.zip`: the three images, `build.txt`, `version.txt` and the firmware's license notices. That zip is what the daemon downloads, and anyone can flash it from Settings → Device → Flash from file…. The tag must match `version` in `firmware-rs/device/Cargo.toml`.
- Before a firmware release, write `docs/releases/firmware-vX.Y.Z.md`: front matter naming the oldest App it runs with (`min_app: 0.4.0` between two `---` lines), then what it does. `just release-firmware 0.3.3` checks that file, bumps the version, commits, tags and pushes.
- Releasing the App and the firmware together: commit both sets of notes before either tag. Each release's manifest job checks out its own tag and needs notes for every published release, so a firmware Release whose notes came after the App's tag fails the App's manifest (v0.4.1 did; rerun `update-manifest` by hand from main to recover).
- Builds are arm64 and x86_64 (two DMGs) for the Mac, and x86_64 for Linux and Windows. The Windows installer isn't code-signed yet. The AUR package isn't published yet (see above): its source in `packaging/aur/` is still at 0.3.2, and nothing needs updating there after a release until it is. The Homebrew cask in [second-state/homebrew-tap](https://github.com/second-state/homebrew-tap) follows new releases on its own within the hour.

With the five signing secrets set on the repository, releases are signed with a Developer ID and notarized, so they open straight after download. Without them the build falls back to ad-hoc signing, and the first launch has to be allowed under Privacy & Security. [`tools/setup-release-signing.sh`](tools/setup-release-signing.sh) sets the secrets up: it walks you through requesting the certificate, packing the p12 and creating an app-specific password, then checks each one before writing it to GitHub.

After each release, [`update-manifest`](.github/workflows/update-manifest.yml) rebuilds the signed update manifest (ADR-0010) from every published release: the latest App per platform, every firmware with the oldest App it runs with, and `min_supported_app` from `Cargo.toml`. It also writes Sparkle's appcasts for the Mac App, `appcast.xml` for Apple silicon and `appcast-x86_64.xml` for Intel, each with the published DMG (checked against the manifest's sha256) signed by a second key. Each build reads only its own architecture's appcast, so an Intel App never installs the arm64 DMG. [`tools/setup-update-signing.sh`](tools/setup-update-signing.sh) creates both keys once. The private halves go to the `MANIFEST_SIGNING_KEY` and `SPARKLE_SIGNING_KEY` secrets and `~/.vibebuddy-signing`; the public halves go to `manifest/manifest-key.pub`, which the daemon trusts, and `app/sparkle-key.pub`, which `build-app.sh` writes into the App's `SUPublicEDKey`.

## License

The source code is licensed under the [GNU General Public License v3.0 or later](LICENSE). That covers everything that draws the buddy, too, since its look and animations are defined in code.

The voice audio we hold the rights to, and any artwork added later, is licensed under [CC BY-SA 4.0](LICENSE-ASSETS). The two Chinese voices in `voices/` come from Volcano Engine's speech service and aren't covered; [`LICENSE-ASSETS`](LICENSE-ASSETS) lists exactly what is.

Neither license grants rights to the name "VibeBuddy" or the buddy character as a trademark.
