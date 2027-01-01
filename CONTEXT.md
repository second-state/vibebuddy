# VibeBuddy

VibeBuddy turns the state of local AI agents into the picture and sound of a physical pet. This document defines domain vocabulary only and records no implementation decisions; for implementation boundaries see [`docs/architecture.md`](docs/architecture.md).

## Language

### Roles and components

**VibeBuddy**:
The product name, in use since 2026-09-15 and written as one word since 2026-10-09; it was previously called AgentBeacon. From 2026-09-16 all internal names followed: the repo `vibe-buddy`, the daemon `vibebuddyd`, the hook `vibebuddy-hook`, the CLI `vibebuddy`, the VibeBuddy Protocol, the bundle id `com.vibebuddy.app`, and the local directory `VibeBuddy`.
_Avoid_: Vibe Buddy (two words, the spelling until 2026-10-09), AgentBeacon, beacond, beacon-hook (old names, only when talking about history), 氛围助手 ("vibe assistant"; that is a description, not a name)

**The buddy (氛围小助手)**:
The only anthropomorphic presence on the device: the one who watches the Agents and speaks up for you. It is a role, not a look; at any moment it wears exactly one Character. It speaks in two ways: lines, written in advance, when an announcement fires; and spoken replies, written on the spot by the resident session in its persona, when the user talks to it. Before 2026-09-15 it was called 小灯灵 ("little lamp sprite"); in code it is `buddy`.
_Avoid_: 小灯灵 (old name), pet (fine as a generic word, not when referring to this role), Pet, Codex pet, assistant (on its own it means an Agent, see below)

**Character (角色)**:
The identity the buddy currently wears: its look, its voice, its persona and its lines, which always travel together. Only one Character is active at a time. The default Character is the original pixel robot, also named VibeBuddy.
_Avoid_: skin, theme, avatar (the look alone), pet

**Agent**:
A local AI assistant observed by VibeBuddy, such as Codex or Claude Code. An Agent is the thing being observed, not part of VibeBuddy.
_Avoid_: client, AI, assistant; also never means a subagent inside Claude Code

**Adapter**:
The layer that translates between one Agent and VibeBuddy domain concepts, in both directions: the Agent's events into VibeBuddy concepts (the local privacy-filtering script and the event mapping inside the daemon), and voice commands and spoken replies into and out of that Agent's Sessions. There is one Adapter per Agent; aggregation logic does not belong to the Adapter.
_Avoid_: integration, plugin, connector

**App**:
VibeBuddy's graphical interface on the Mac: a menu bar icon plus a settings window. It handles onboarding, settings, characters and firmware, and supervises the daemon. It is not a second reminder channel; everything about Agents is said by the buddy.
_Avoid_: client, panel, console, companion app

**Firmware version (固件版本)**:
The semantic version of a firmware release, such as 0.2.2. It orders releases and decides what is offered; it is independent of the App's version. The build ID next to it on the box only identifies the exact build.
_Avoid_: build, build number (those are the build ID), firmware hash

**Update manifest (更新清单)**:
The signed list of what can be installed: the latest App per platform and every released firmware with the oldest App it needs.
_Avoid_: appcast (Sparkle's feed for the macOS App only), update server, feed

**Link (链路)**:
The connection between one computer and the box. A box has at most one link at a time, to one computer, and a computer links to at most one box. A link is carried over USB, over the local network, or through the Relay; when more than one is available, USB wins, then the local network, then the Relay. Moving the link from one way to another is not a drop; the link drops only when no way is left. When the link drops, the buddy closes its eyes and turns gray; a link failure is the only thing the App announces on its own.
_Avoid_: connection, USB, serial port, Wi-Fi (those are ways of carrying the link)

**VibePlay (掌机)**:
Our game handheld, which runs QingOS, when it shows the buddy: the task cards, today's stats and the lines, over Wi-Fi (ADR-0025, [`docs/vibeplay.md`](docs/vibeplay.md)). It is not a box and never holds the link; a computer links to one box and may at the same time talk to its paired VibePlays. While a box is linked, the VibePlay shows and doesn't speak. It pairs by a six-digit code on its screen, not over a cable.
_Avoid_: handheld on its own, viewer, second box, companion, client, VibeGame (its old name)

**Relay (中转)**:
VibeBuddy's online service that carries a link when the computer and the box can't reach each other directly, such as when they are on different networks. It passes the link along and decides nothing about Agents. It carries a link only for an account on the Paid plan. It is never required: a box works over USB or the local network without it.
_Avoid_: cloud, server, backend (too broad: later online features are not the Relay)

**Pairing (配对)**:
The lasting permission for a computer to link to a box. Pairing is done once per computer and box and needs no account; the paired computers of a box are the only ones that may link to it or take it over.
_Avoid_: binding, registration, login (an account is a separate thing, see below)

**Account (账户)**:
A person's identity with VibeBuddy's online services, needed only for features that cost us money to run: our voice service and the Relay. It belongs to a person, never to a box: the user signs in on a computer, in the App, and a box is never signed in. It is layered on pairing and changes nothing about it: linking and takeover need no account; only the Relay needs one, on the Paid plan.
_Avoid_: user (the person, not their account), box account, device registration, login (the act of signing in)

**Paid plan (付费版)**:
The one thing VibeBuddy sells: a monthly subscription on an account, paid through Stripe on the website. It opens the Relay and gives voice credit for each billing period. An account without it is on Free (免费版), which keeps everything over USB and the local network. When the plan ends, the account goes back to Free, and nothing the user has made is taken away.
_Avoid_: subscription (Stripe's word), Pro, premium, membership, VIP

**Voice credit (语音额度)**:
What an account may spend on voice through our voice service: the gift, plus the Paid plan's credit for the current billing period. The plan's credit is spent first and ends with its period; it never rolls over. When the voice credit is used up, our voice service stops for that account, and the user needs their own key. Speech made with an own key never spends it. The account page shows how much is left.
_Avoid_: allowance, quota, tokens, balance, credits (on its own)

**Gift (赠送额度)**:
The one-time 1 dollar of voice credit an account gets when it first uses our voice service. An account gets it once, and it doesn't expire.
_Avoid_: free credit, trial, bonus

**Own key (自己的密钥)**:
A key the user has with a speech provider: Groq for speech recognition, ElevenLabs or Volcano Engine for spoken replies and lines. The user sets it in the App, and it is kept only on the computer. The daemon calls the provider with it directly; it never reaches us. A computer holds no other key for voice, except one for a speech server of the user's own.
_Avoid_: token, BYOK (fine in code, not in the UI), API key on its own (the Anthropic API key is another one)

**Own speech server (自己的语音服务)**:
A server the user sets for speech recognition, for spoken replies, or for both: an address, a model, a voice for replies, and a key if it needs one. It works like OpenAI's API, and may be a vendor's or run on the user's own computer. While it is set, nothing else does that job. For replies, its voice takes the place of the Character's (ADR-0029).
_Avoid_: endpoint, custom provider (fine in code, not in the UI)

**Qwen (千问)**:
Alibaba's voices, which the user can pick for spoken replies with their own key from Alibaba Cloud Model Studio (阿里云百炼). It is neither a Character's voice nor an own speech server, and it only speaks (ADR-0032).
_Avoid_: DashScope, Tongyi (通义) in the UI

**Token Station key (Token Station 密钥)**:
The key one account uses with Token Station, the AI gateway our voice service goes through. Each account has one. We make it, and only our voice service keeps it; it never goes to a computer. It is an internal term: the UI never names it.
_Avoid_: own key (that is the user's), voice token, API key on its own

**Takeover (接管)**:
A paired computer becoming the one the box links to, ending the previous computer's link. Plugging in USB always takes over; otherwise the user takes over from the App, or another paired computer links on its own once the previous one has been gone long enough. Agent activity never moves the box between computers by itself.
_Avoid_: switch, handoff, steal

**Connection (接入)**:
The hook connection between an Agent and VibeBuddy, and its status: whether it is installed, and when the last event arrived.
_Avoid_: integration, installation, configuration

**Host (运行处)**:
Where the Agent process actually lives: its own desktop app, some other app (a terminal, an editor's integrated terminal), or no host at all (SSH, a background process). It only decides where K2 takes you back to; it plays no part in activity identity, the visible state or announcements. It is determined in the hook, the only place that can see the process environment.
_Avoid_: environment, entry point, entrypoint, surface, terminal (a terminal is just one kind of host)

### Sound

**Announcement voice (播报音色)**:
The single voice the buddy speaks with, shared by all its lines and spoken replies. It belongs to the Character and is never picked on its own: changing voice means changing Character.
_Avoid_: sound, speech (speech means the lines themselves), TTS

**Persona (人设)**:
A Character's personality and way of talking, written down so that its lines can be written in it. Lines written in a persona never see what the Agents are working on; only the resident session, writing spoken replies in it, does.
_Avoid_: system prompt (that is one way to use a persona), personality setting, style

**Line (台词)**:
One finished spoken sentence in a Character's voice. Each Character has many lines, written in advance; when an announcement fires, the device picks one of them. Lines are never written at the moment they are spoken.
_Avoid_: prompt (the firmware's old name for a clip), clip (the audio of a line), phrase, script

**Look (外观)**:
How a Character appears on screen. The default Character's look is the robot, drawn by the firmware; every other look is four still key frames (normal, eyes closed, happy, sad) carried in the Character pack, which the firmware moves and marks for each state.
_Avoid_: skin, avatar, sprite (that is the image format)

**Box screens (盒子界面)**:
The set of screens the box draws everything with: the robot screens (the default) or the korekore screens. It sets the layout, fonts and frames, never who the buddy is: either set shows any Character. The user picks it in the App, and the box keeps it across restarts (ADR-0021).
_Avoid_: theme, skin, style on its own (界面风格 is fine in talk, but the UI says box screens)

**Decoration (装饰)**:
A seasonal layer the box draws over whichever box screens it uses, one for each holiday: bunting across the top, a pile of leaves and a sheaf of wheat in the bottom corners and falling leaves and acorns for Thanksgiving, strings of lights hanging across the top, pine boughs in the bottom left corner, a small tree in the bottom right and falling snow for Christmas. It uses only things that don't depend on the layout, so one decoration is designed once and works on every set of screens. It is separate from the Character: a decoration doesn't come with one, and a Character doesn't bring one. It never hides or changes what the screen means (ADR-0022).
_Avoid_: theme, holiday skin, background (it is drawn over the screens, not under them)

**Character pack (角色包)**:
One Character bundled into a single pack: its look (unless it uses the built-in one), the audio of its lines and its name, written to a location on the device separate from the program. Changing Character means changing the Character pack, never the firmware, and the whole pack is written at once so look and voice never disagree. When the device has no Character pack, it uses the built-in default Character.
_Avoid_: voice pack (the older pack that held only five lines), 语音包, 音色包, asset pack, skin pack

**Company edition (企业定制版)**:
A batch of boxes that a company buys as a gift, each one showing the company's boot logo when it is switched on. That is the only difference from an ordinary box: the box wears the robot, and the App looks the same. It is data on the box, in its own `edition` partition, never a separate firmware or App build: one firmware and one App serve every edition and every ordinary box (ADR-0026).
_Avoid_: custom build, OEM version, white label

**Company Character (品牌角色)**:
The Character pack a company edition image carries, under the edition id. Since 2026-12-02 it is only a placeholder that the firmware checks: the factory puts the robot's pack there, and the App doesn't show it (ADR-0026).
_Avoid_: brand skin, corporate theme

**Making a Character (创建角色)**:
The user making a Character of their own in the App: a look they import, a voice picked from a list we choose, and lines that start as a preset Character's and may be edited. The computer synthesizes every line, with the user's own key or through our voice service, and builds the Character pack. No language model writes the lines.
_Avoid_: generate, clone (voices are picked, never cloned), custom skin

**Mute (静音)**:
The master switch for the device speaker, toggled only on the device: by long-pressing K2, or from the device menu. When it is on, neither announcements nor the Pomodoro chime make a sound; the screen behaves as usual. It belongs to the device alone: the Mac side doesn't record it, show it or toggle it on the device's behalf.
_Avoid_: do not disturb, DND, sound off

**Volume (音量)**:
The loudness level of the device speaker, from 20 to 100, stored on the device and kept across reboots; announcements and the Pomodoro chime share it. The App's slider is only a remote control, and it always shows the value the device reports back; the device menu changes it too. The minimum is not zero: the only way to silence the speaker is mute.
_Avoid_: loudness, volume settings (that is a place in the App's UI, not this concept)

### Voice commands

**Voice command (语音指令)**:
One sentence the user speaks to the box, turned into text and handed to the resident session as the user's own input. An Agent is the one who understands and acts on it; VibeBuddy only carries it, and never answers or executes a voice command itself.
_Avoid_: voice assistant (an assistant means an Agent), prompt (that is the Agent's own word), dictation, voice input

**Resident session (常驻会话)**:
The one long-running Agent Session every voice command goes to, so the user never has to say which work they mean. It answers from what it can see of the Activities and hands work on to other Sessions, but does no work itself: it runs no commands and changes no files. There is only one, and it is never restarted to make room: when its context grows long, it is compacted. It is an Agent that speaks as the buddy, in the persona of the Character the user picked, and changes persona when the Character changes; it is never an Activity: it makes no task cards, announcements or stats.
_Avoid_: assistant, concierge, dispatcher, main session

**Brain (大脑)**:
The Agent the resident session runs on: the user's own Codex, or the user's own Claude Code with their own Anthropic API key (never a Claude subscription). The user picks one, or leaves it automatic: Codex when it is ready, else Claude Code. Each brain has its own resident session; the UI calls the setting "Answered by".
_Avoid_: model (that is what the brain runs on), backend, engine, provider

**Spoken reply (口头回复)**:
The short sentence the resident session writes for the user to hear in answer to a voice command, synthesized when it is spoken, in the announcement voice of the Character the user picked, in the voice of a speech server the user set (ADR-0029), in a voice of Qwen's (ADR-0032), or in a voice on this computer (ADR-0030) when the user turned that on. Unlike a line, it is written at the moment it is spoken and may talk about what the Agents are doing.
_Avoid_: line (lines are written in advance), announcement, TTS, response

**Chat (聊天)**:
The user talking to the buddy itself, at any time no Agent is waiting for the user (the amber state), whether or not a computer is linked: the buddy answers in its Character's persona, through a speech-to-speech model our voice service runs, with no Agent and no resident session involved. It can't see or reach the Agents. An account turns it on for one box from a computer, and pays for it with voice credit. Proposed in ADR-0027.
_Avoid_: voice command (that goes to an Agent), brain (a brain is an Agent), assistant, Grok mode (the model may change)

### Modes

**Mode (模式)**:
What the buddy is doing for the user right now. Only one mode is active at a time, and each mode owns the whole screen. There are three: On duty, Pomodoro and Leisure. The mode decides who owns the screen, not the voice: the speaker doesn't care about modes.
_Avoid_: scene, page, view, state (that word belongs to Agents in On duty)

**On duty (值班)**:
The default mode: watch the Agents and call you when something comes up. Task cards, the buddy's expressions and today's stats all live here. As soon as an Agent does anything, the device returns to On duty.
_Avoid_: Agent mode, assistant mode ("assistant" is already ruled out by the term Agent), work mode (the user is working during Pomodoro too)

**Pomodoro (番茄钟)**:
The device's local focus timer: 25 minutes of focus, 5 minutes of break, each phase started by the user with a button. Its state lives only in the firmware and the Mac side plays no part; it is not an Activity and produces no task cards.
_Avoid_: timer, Timer, 番茄 ("tomato"), focus mode (it collides with the focus phase)

**Phase (阶段)**:
The segment the Pomodoro is currently in: focus or break, each with three run states: not started, running and paused. The end of a phase is an edge consumed exactly once, the same kind of thing as an announcement.
_Avoid_: session

**Device menu (设备菜单)**:
The box's own settings on its screen, opened by holding K1: volume, mute, giving up a Pomodoro phase, and a status view. It's stepped through with short presses and closes itself; it is an overlay, not a mode, and the mode underneath keeps running. It holds only what the box owns; everything else stays in the App.
_Avoid_: settings (that's the App's window), menu on its own (that's the App's menu bar menu)

### Touch

**Touchscreen (触摸屏)**:
A capacitive touch layer over the box's screen. Only some boxes have one: boxes of the same board differ in their screen module, and a buyer can't tell which they'll get. The firmware looks for it at boot and does without it when it isn't there, so touch only ever adds a faster way to something the keys already do, or a reaction that is pure decoration.
_Avoid_: touch panel, touch box (it's the same box), touch mode (it isn't a Mode)

**Tap (点按)**:
The one touch gesture: a finger down and up again quickly, in about the same place. A tap acts on what is under it (a task card, a menu row, a key hint, the buddy) and counts as a key press for Leisure and Boredom.
_Avoid_: click, touch on its own (that's the hardware), press (that's a key)

**Pet (摸摸)**:
A tap on the buddy. The buddy reacts on screen and nothing else changes; there is no key for it because there is nothing to do.
_Avoid_: poke, stroke

**Leisure (休闲)**:
The mode the buddy wanders off into on its own after being idle long enough in On duty. It is driven by boredom, not switched by the user; any Agent activity, a button press or a dropped link sends it straight back to On duty.
_Avoid_: entertainment mode, screensaver, idle mode (idle is a state within On duty)

**Boredom (无聊度)**:
How long the device has been continuously idle, accumulated by state rather than by message: the Agents have nothing going on, the Pomodoro isn't running, the link is healthy, and no button has been pressed. It has three levels: standby, bored and sleepy.
_Avoid_: idle time (easily confused with the idle state in On duty)

**Skit (剧目)**:
A short animation, a few seconds to a dozen or so long, played at random in Leisure mode, such as patrolling, kicking a ball or reading a book.
_Avoid_: animation, little moves (those are the blinks and stretches while idle in On duty)

### English UI terms

Fixed wording for the App's English UI and English logs. Use these words when writing English copy; don't invent synonyms.

| Chinese | English | Notes |
|---|---|---|
| 盒子 | box | The device itself; lowercase in the UI, capitalized at the start of a sentence |
| 掌机 | VibePlay | The game handheld that shows the buddy (ADR-0025); never "handheld" on its own in the UI. Its menu item for a second computer is PAIR |
| 氛围小助手 | the buddy | The character; the product name is still VibeBuddy |
| 链路 | link | The "Link" section of the settings window; when it drops, say disconnected |
| 接入 / 修复 / 移除 | Connect / Repair / Remove | The three hook actions; the settings tab is called Agents, and an agent that isn't connected shows Not set up |
| 角色 | character | Where you pick who the buddy is |
| 播报音色 | announcement voice | Part of a character, never picked on its own; on its own, just say voice |
| 内置音色 | built-in voice | Jessica (English), which ships with the firmware and speaks for the built-in default character |
| 角色包 | character pack | |
| 盒子界面 | box screens | Robot or korekore |
| 装饰 | decoration | Off, Thanksgiving or Christmas (关 / 感恩节 / 圣诞), one for each holiday; never "theme" |
| 音量 / 静音 | volume / mute | |
| 模式 | mode | |
| 值班 / 番茄钟 / 休闲 | On duty / Pomodoro / Leisure | Capitalized in the UI; duty / pomodoro / leisure in code and comments |
| 剧目 | skit | The little performances in Leisure mode |
| 设备菜单 | the box's menu | On the box's screen it's titled MENU; in the App, "the menu" means the menu bar menu |
| 当日战绩 | today's stats | Written in the menu as Today: done · asks · busy |
| 需要确认 | needs input | The voice line is Hey, I need you for a sec.; counted as asks in the stats |
| 任务卡 | task card | |
| 触摸屏 / 点按 / 摸摸 | touchscreen / tap / pet | Only some boxes have a touchscreen; on the box's STATUS view the row is TOUCH |
| 固件 / 刷入 | firmware / flash | |
| 配对 / 已配对的电脑 | pair / paired computers | On the box's menu the row is COMPUTERS; "this computer" marks the one the App runs on |
| 账户 / 登录 / 退出登录 | account / sign in / sign out | Never "log in" or "login"; the account belongs to the person, never the box |
| 付费版 / 免费版 / 升级 | Paid plan / Free / upgrade | Never "Pro" or "premium" |
| 语音额度 | voice credit | What is left of it shows on the account page; never "tokens", "allowance" or "balance" |
| 自己的密钥 | your own key | A speech provider's key; never "token" |
| 自己的语音识别服务 | your own speech recognition | A speech recognition server the user sets; never "endpoint" |
| 自选回复声音 | your own voice for replies | The voice of a speech server the user sets; not the announcement voice |
| 创建角色 | make a Character | |
| UART 桥 / 原生 USB | UART bridge / native USB | |
| 语音指令 | voice command | |
| 常驻会话 | resident session | Not shown to users so far; in the UI the buddy is the one you talk to |
| 口头回复 | spoken reply | |
| 本机声音 | voice on this computer | One of the three voices the daemon makes itself for spoken replies; not "local TTS" in the UI |
| 聊天 / 和小助手聊天 | chat / Chat with the buddy | Talking to the buddy itself while no Agent waits for the user (ADR-0027, proposed); "Chat with the buddy" is the App's switch for it; never "Grok" in the UI |
| 对话 | conversation | The settings tab (Conversation) listing voice commands and the buddy's spoken replies; shown only while the resident session is on |
| 由谁回答 / 自动 | Answered by / Automatic | The brain setting on the Conversation tab: Automatic, Codex or Claude Code; "brain" stays a code word |
| Anthropic API 密钥 | Anthropic API key | The user's own key for Claude Code; never "Claude key" or "token", and never a Claude subscription |

### Activity lifecycle

**Session**:
One complete session within an Agent process. Its identifier comes from the Agent; VibeBuddy never generates one itself.
_Avoid_: connection, session instance

**Turn**:
The unit of work from the moment the user submits an input until the assistant stops generating. Codex identifies it with `turn_id` and Claude Code with `prompt_id`; the two have aligned semantics, so Turn is a general cross-Agent concept, not one Agent's private vocabulary. An Agent can also start a Turn on its own, with no input from the user: Claude Code does so when a background task ends (a task notification), on auto-continuation and on a wakeup. Such an automatic Turn continues the user's task; it isn't a new one.
_Avoid_: round, prompt, request

**Activity**:
A piece of work VibeBuddy is currently tracking, together with its current state; the smallest unit worth its own announcement. For conversational Agents, an Activity's identity is determined by the Session and Turn together; producers with no Turn, such as training jobs or CI, supply their own identifier. An Activity disappears when it ends or expires.
_Avoid_: task, Job, Task (Task refers specifically to the on-device presentation, see below)

**Task card (任务卡)**:
How an Activity is presented on the device screen. Up to 6 are sent, three to a page; those waiting for input come first, then the most recently active. Each shows its agent's icon, or the title's prefix for an agent without one. With two pages the box turns the page itself, and a touchscreen can swipe it. In the VibeBuddy Protocol the field that carries them is named `tasks`, a historical name from v1; it doesn't change the fact that the Activity is the domain object.
_Avoid_: card, entry, Task item

### State and notifications

**Visible state (可见状态)**:
The single state snapshot that should currently be shown on the device, aggregated from all Activities. The visible state is persistent and deduplicable: an identical snapshot is not sent twice.
_Avoid_: current state, global state, snapshot

**Announcement (播报)**:
An edge notification that must be consumed exactly once, corresponding to one short voice line. An announcement doesn't change the visible state and isn't deduplicated; the same Turn must never trigger a second announcement. Task ends that land close together are merged on the device: within a short window only the first done is spoken and the rest only change the screen; a failure after a done is still spoken, and needs input always is, since it is the only announcement that blocks the user.
_Avoid_: notification, reminder, voice event

**Occasion (时机)**:
The situation an announcement is made in, which decides which lines it draws from. Ordinary occasions follow the edge itself: needs input, done, failed, focus done, break done. Special occasions are rarer readings of the same edge: first done of the day, a long session, a milestone and late night; the daily greeting and welcome back ride the first activity after a quiet spell. One edge speaks at most one line; when several occasions fit, the rarest one wins.
_Avoid_: trigger, event (that is the protocol message), case

**Milestone (里程碑)**:
A done that brings today's completion count to a round number: the 5th, 10th or 20th.
_Avoid_: streak, combo (they imply "without a failure in between", which is not counted)

**Late night (深夜)**:
The special occasion of the first done or needs input between 23:00 and 05:00, at most once a night. The buddy never speaks up at night on its own; it only changes what it says when something happens anyway.
_Avoid_: overtime, night mode

**Daily greeting (每日问候)**:
The line said once a local calendar day, the first time the link comes up or an Agent does something, whichever comes first, worded for the time of day. It is tied to the link and to the user's work, not to the box powering on, because the box restarts many times a day and may also stay plugged in for days.
_Avoid_: boot greeting, startup sound, hello (that is the device.hello event)

**Long session (长时间工作)**:
The special occasion of the first done after today's busy time passes another whole hour (one, two, three hours): the buddy tells the user to take a break.
_Avoid_: overtime, marathon

**Welcome back (久别重逢)**:
The line said when an Agent does something after the Agents have been quiet for hours on a day that has already had its greeting.
_Avoid_: reconnect (that is the link), resume

**Form of address (称呼)**:
What the buddy calls the user in some of its lines, picked from a fixed list in the App (boss, 老板, 哥…) or none at all. Every form is synthesized in advance, so the user's own name can't be one.
_Avoid_: nickname, username, name (the user's real name is never spoken)

**Today's stats (当日战绩)**:
The count of completions, the number of needs-input requests and the busy time, accumulated per local calendar day. It describes what happened during the day, not the current state, so it is only shown when idle and isn't deduplicated. A completion is a Turn the user started that ended normally, however short, or a CI run that passed. A subagent's end, an automatic Turn's end and a failure are not completions; an automatic Turn counts only when it wraps up a task whose done was put off for its subagents. The stats reset at local midnight, and the box gets the reset within a minute, with no event needed.
_Avoid_: statistics, metrics, history

**Needs input (需要确认)**:
The state of an Activity that is waiting for the user to respond. It ranks above working in the global priority, because it answers "what do I most need you to do right now".
_Avoid_: blocked, waiting, pending

**Program status (程序状态)**:
What a program says about itself to its terminal through OSC 7501: idle, working, done, blocked or error. It is a vocabulary at the edge, translated rather than adopted: blocked is Needs input (whatever its kind: permission, question or auth), working and done keep their meaning, and error, like an interrupted run's idle, ends an Activity without success.
_Avoid_: blocked, idle or error for VibeBuddy's own states
