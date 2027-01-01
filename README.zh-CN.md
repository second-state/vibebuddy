# VibeBuddy

[English](README.md) | 简体中文

VibeBuddy 是给 AI 编程 Agent 配的桌面宠物。它住在键盘旁一个小小的 ESP32-S3 盒子里，替你盯着 Codex、Claude Code、OpenCode、GitHub Copilot CLI、Pi、Antigravity 和 GitHub Actions：Agent 需要你、做完了或者失败了，氛围小助手会用动画、任务卡片和一句短语音告诉你。

氛围小助手是原创角色。Codex 是第一个接入的 Agent，但设备协议不绑定某个客户端，本机任何程序或脚本都能给它发事件。

（项目原名 VibeBuddy，仓库、`vibebuddyd` 守护进程与 VibeBuddy Protocol 沿用旧名。）

[![观看 2 分钟产品介绍](docs/images/intro-poster.zh-CN.jpg)](https://www.youtube.com/watch?v=lLEFGSrcwDA)

**不想自己动手？** 组装好、刷好固件并测试过的 VibeBuddy 成品已在 [vibekeys.dev](https://vibekeys.dev/vibebuddy.html?utm_source=github&utm_medium=readme&utm_campaign=vibe-buddy-launch) 现货销售，运行的就是本仓库里的开源代码。

## 盒子上的画面

以下截图来自运行 Rust 固件的实机。状态场景使用示例任务名称和每日统计，番茄钟场景展示实际运行中的计时器。

| 工作中 | 等待输入 |
| --- | --- |
| ![正在构建固件](docs/images/device-working.png) | ![一个 Agent 等待评审，另一个继续工作](docs/images/device-input-required.png) |
| **已完成** | **失败** |
| ![App 测试运行完成](docs/images/device-done.png) | ![App 测试运行失败](docs/images/device-failed.png) |
| **待机** | **多个 Agent** |
| ![宠物等待新任务](docs/images/device-ready.png) | ![同屏显示 Claude Code、Codex 和 CI 的任务](docs/images/device-multi-agent.png) |
| **番茄钟专注** | **番茄钟暂停** |
| ![25 分钟专注计时](docs/images/device-pomodoro-focus.png) | ![按 K0 暂停专注计时](docs/images/device-pomodoro-paused.png) |

## 它做什么

- **盯着你的 Agent。** Codex、Claude Code 与 GitHub Actions 共用同一个任务卡栈，最多 3 张，最新在最上。每张卡标明是哪个 Agent（Codex 为 `CX:`，Claude Code 为 `CC:`，OpenCode 为 `OC:`，GitHub Copilot CLI 为 `CP:`，Pi 为 `PI:`，Antigravity 为 `AG:`，GitHub Actions 为 `CI:`）、会话名和项目，以及它在当前状态里待了多久。
- **有事才开口。** 氛围小助手有空闲、工作中、需要确认、完成、失败和失联几种状态。需要确认、完成和失败各播报一次短语音，工作中保持安静。
- **记着当日战绩。** 没事的时候轮播今天干了多少，偶尔做个小动作。

它有三个模式：

- **值班**（默认）：盯着 Agent，有事叫你。每个进行中的任务一张卡，带着它所属 Agent 的图标，一页三张；多于三张时自动翻页。屏幕底部写着每个键按一下和按住分别做什么。
- **番茄钟**：给你计时，专注 25 分钟、休息 5 分钟。K0 开始、暂停、继续，长按放弃；K1 在值班与番茄钟之间切换，长按打开盒子上的菜单（音量、静音、状态）；K2 照旧带你回到 Agent 所在的窗口，长按静音。阶段结束响铃并播报，下一阶段等你按 K0 再开始。今天完成了几次、专注了多久记在盒子上，按日清零，重启不丢。
- **休闲**：值班空闲够久之后它自己去玩。五分钟后开始演小剧目（巡逻、踢球、看书、数星星、躲猫猫、被自己吓醒、梦话），半小时后困了转暗睡觉，夜里睡够 90 分钟关背光。Agent 一有动静或按任何键，立刻回来值班。

部分盒子带触摸屏。在这样的盒子上，点一张任务卡（卡片右边有一个小箭头）就回到那个 Agent 的窗口（K2 去的是最要紧的那个），上下滑动可以看更多任务卡，点盒子菜单里的一行就选中它，点菜单底部的按键提示就等于按那个键，点菜单外面就关掉菜单，点小助手就是摸摸它。其余操作仍然用按键，每台盒子都一样。

番茄钟完全在盒子上运行，计时和当日次数不依赖 Mac 端。休闲的状态同样在固件里，但它需要与 daemon 的链路在线：盒子 15 秒收不到 Mac 的消息就判定链路断开，休闲随即回到值班，链路恢复前不会再进入。设计见 [`docs/pomodoro.md`](docs/pomodoro.md) 与 [`docs/leisure.md`](docs/leisure.md)。

**当前状态：** 显示与语音已通过实机验收，Codex、Claude Code 与 GitHub Actions 均已接入。接下来做什么见 [`docs/roadmap.md`](docs/roadmap.md)。

## 需要准备

- **盒子：** 一台 VibeBuddy（ESP32-S3，16 MB Flash，8 MB PSRAM），带 LCD、扬声器和三个按键。一根 USB-C 线同时供电、烧录和传事件。可以直接[购买成品](https://vibekeys.dev/vibebuddy.html?utm_source=github&utm_medium=readme&utm_campaign=vibe-buddy-launch)，组装和刷机都已完成；想自己做，硬件说明见 [`docs/hardware.md`](docs/hardware.md)。
- **一台 Mac：** Apple 芯片或 Intel，macOS 13 或更新；也可以是一台 Linux 或 Windows 机器（实验性，见下文）。
- **至少一个 Agent：** Codex 或 Claude Code。GitHub Actions 用的是你已经登录好的 `gh` 命令行。

## 上手

1. 用 Homebrew 安装：`brew install --cask second-state/tap/vibebuddy`。也可以从[最新 Release](https://github.com/second-state/vibebuddy/releases/latest) 下载 DMG（Apple 芯片用 `VibeBuddy-<版本>-arm64.dmg`，Intel 用 `VibeBuddy-<版本>-x86_64.dmg`），把 VibeBuddy 拖进「应用程序」。两种方式装好后，App 都会自己更新。
2. 把盒子插上 Mac。
3. 打开 VibeBuddy，首次启动的引导会带你：
   - 找到盒子（它会眨眼，确认是这一台），有新固件的话顺手升级；
   - 接入 Agent：Codex、Claude Code、OpenCode、GitHub Copilot CLI、Pi 和 Antigravity（写 Hook 配置前先展示改动）；
   - 挑一个角色写进盒子（默认的机器人排在第一个）；
   - 让盒子连上 Wi-Fi，这样不插线也能连到它；
   - 设置登录时启动。

之后 VibeBuddy 以 Kore 的样子住在菜单栏，随时再打开一次 App 就能调出设置。点 Kore 会弹出一个面板，告诉你盒子在不在线、什么模式、今天干了多少。设置窗左侧边栏有六页：角色（小助手是谁，以及音量）、接入、对话（语音指令）、设备（固件更新、截图）、通用（含界面语言）、高级。固件单独发布：有 App 能运行的新固件时，VibeBuddy 会自动下载，设置 → 设备会提示更新盒子，由你确认。

K2 带你回到会话所在的地方：Agent 自己的 App，或者它所在的任何终端、编辑器。在 Ghostty、iTerm2 和 Terminal 里，允许 VibeBuddy 控制这个终端后（设置 → 接入页会请求），会直接跳到会话所在的标签页；在 Warp 和 Rex 里，以及任何终端里的 tmux 中，不用授权也能做到。通过 SSH 的会话没有窗口可回。

Release 若还没签名，macOS 会拦下第一次打开，到「系统设置 → 隐私与安全性」里放行即可。

### Linux（实验性）

适用于带 systemd 的 x86_64 Linux，已在 Omarchy（Arch、Hyprland）上验证。从[最新 Release](https://github.com/second-state/vibebuddy/releases/latest) 下载 `VibeBuddy-<版本>-linux-x86_64.tar.gz`，然后：

```bash
tar xf VibeBuddy-<版本>-linux-x86_64.tar.gz
cd VibeBuddy-<版本>-linux-x86_64 && ./install.sh
```

在 Arch 和 Omarchy 上，也可以把同一个版本装成 pacman 包。它装在系统目录里，并附带一条 udev 规则，不用加组就能访问盒子：

```bash
git clone https://github.com/second-state/vibebuddy
cd vibebuddy/packaging/aur/vibebuddy-bin && makepkg -si
systemctl --user enable --now vibebuddyd && vibebuddy-hook install
```

等 AUR 重新开放注册后，它会以 `vibebuddy-bin` 上架。想从源码编译的话，在装好 Rust 工具链的仓库里运行 `packaging/linux/install.sh`，它会编译所有程序。两种方式都一样：脚本把程序装进 `~/.local/bin`，把 `vibebuddyd` 注册成 systemd 用户服务，把 VibeBuddy App 放进启动器并设为登录时启动，再给本机有的 Claude Code 和 Codex 加上 Hook（Codex 之后需要你信任它们：终端里用 `/hooks`，Codex App 里在“设置 › Hooks”）。升级时重新运行即可。daemon 要在 `/dev/ttyACM*` 所属的组里（Arch 是 `uucp`，Debian 和 Ubuntu 是 `dialout`），不在的话脚本会提示。配置放在 `~/.config/vibebuddy`，统计放在 `~/.local/state/vibebuddy`；盒子断开 30 秒后会通过 `notify-send` 弹一条桌面通知。

在 Hyprland 上，K2 会切回会话所在的终端窗口，不管它在哪个工作区；跑在 tmux 里的会话，会先把你的 tmux 客户端切到它所在的 pane。通过 SSH 的会话没有窗口可回。App 是一个托盘图标（Kore，点一下打开设置）加一个设置窗口，页面和 Mac 版一样，也是同样的 korekore 风格。它只是个客户端：退出它，daemon 和盒子照常在线。设备页点「刷新」能看到盒子当前的屏幕，「保存图片」会存进你的图片文件夹。角色页列出脚本装好的角色，每个都能试听，选中的会写进盒子；Agents 页显示每个 Agent 的 hook 状态，连接、修复或移除前会先给你看要写的内容；daemon 下载好更新的固件后，设备页会提供更新（每个版本发一次通知），也能从文件刷入固件 zip，和 Mac 上一样。通用页有「登录时启动」开关。首次启动会在设置窗口里打开一个简短的引导：找到盒子（找不到时给出排查提示，出厂盒子可以刷入 VibeBuddy 固件）、挑一个角色、让盒子连上 Wi-Fi。接入 Agent 和登录时启动脚本已经做了，所以引导里没有这两步。App 运行时再次启动它，会打开设置窗口。Omarchy 把托盘图标收在状态栏箭头后面的抽屉里，所以 App 第一次运行时会把它的图标固定（Pin）到状态栏上；之后你在那里（右键那个箭头）取消固定或隐藏它，App 不会再改回来。在 Omarchy 4 上，脚本还会装上 VibeBuddy 的[顶栏插件](https://github.com/second-state/omarchy-vibebuddy-plugin)（用 pacman 包安装的话，自己运行 `omarchy plugin add https://github.com/second-state/omarchy-vibebuddy-plugin --enable`）：顶栏上显示氛围小助手的脸，点开是盒子状态、当日战绩和音量。插件在顶栏上时，App 不再显示自己的托盘图标；停用插件，托盘图标会回来。和 Mac 版一样，可以在「通用 → 语言」里改用和系统不同的语言。想让设置窗口在 Omarchy 上浮动显示，在 `~/.config/hypr/hyprland.lua` 里加一行 `o.window("^vibebuddy$", { float = true, center = true, tag = "-default-opacity", opacity = "1.0 1.0" })`：浮动、居中、不透明，大小按 App 自己要的来。用 Omarchy 自带的 `floating-window` 标签的话，窗口会被固定成 875 × 600；和所有 Hyprland 窗口一样，按住 Super 拖动就能移动它。卸载时先运行 `vibebuddy-hook uninstall`，再运行 `systemctl --user disable --now vibebuddyd`，然后删掉脚本装的文件。

### Windows（实验性）

适用于 x86_64 的 Windows 10 和 11。从[最新 Release](https://github.com/second-state/vibebuddy/releases/latest) 下载 `VibeBuddy-<版本>-windows-x86_64-setup.exe` 并运行。安装程序还没有签名，所以 SmartScreen 会先弹出警告：点“更多信息”，再点“仍要运行”。它只为你自己安装，不需要管理员权限，装到 `%LOCALAPPDATA%\Programs\VibeBuddy`，在开始菜单里加上 VibeBuddy，登录时自动启动（安装程序最后一页有个勾选框），并给这台电脑上已有的 Agent 接上 Hook。升级时运行新版本的安装程序即可；在“设置 → 应用”里卸载，Hook 也会一起撤掉。

App 是通知区域里的一个图标（Kore；单击打开设置，右键打开菜单），加上和 Linux 一样的设置窗口。和 Linux 不同，App 自己运行 daemon，和 Mac App 一样，所以退出 App 后盒子就离线了。Windows 10 和 11 不用给盒子装驱动。配置在 `%APPDATA%\VibeBuddy`，统计数据和 daemon 的日志在 `%LOCALAPPDATA%\VibeBuddy`，盒子断开 30 秒后会弹出通知。K2 会切回会话所在的窗口：Windows Terminal 窗口、控制台窗口或编辑器（开了多个 Windows Terminal 窗口时切到最前面的那个，分不出标签页）。Windows 上暂时还没有的：语音指令要开启开发者模式（Codex 的登录信息是用符号链接接过去的）；角色试听不能播放。

## 工作原理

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

- `vibebuddyd`：本机守护进程，负责事件接入、设备连接、重连、路由和状态。
- `beacon`：只调用 `vibebuddyd` 的命令行客户端，不直接占用串口（计划中）。
- `vibebuddy-fw`：ESP32-S3 固件，仅负责设备 I/O 和 VibeBuddy Protocol 消息处理。
- VibeBuddy Protocol：与 transport 解耦的可扩展 NDJSON 协议。

### Agent 接入

Codex 与 Claude Code 都由本机 Hook 接入，两者写入同一个聚合器。任务卡第一行写 Agent 自己给会话起的名字（Claude App 的会话标题、Codex 的线程名或分支），第二行写项目名；会话没有名字时第一行就是项目名。项目名取自 git 项目根，因此在子目录或 worktree 中工作时显示的仍是项目名。

Hook 是一个 Rust 二进制 [`hook/`](hook/)（`vibebuddy-hook codex` / `vibebuddy-hook claude`），App 把它复制到 `~/Library/Application Support/VibeBuddy/bin/` 并写进用户级配置；不依赖 Python，App 挪位置也不断（ADR-0005）。

- Codex：`~/.codex/hooks.json` 的六个事件，写入后要在 Codex 里审查、信任一次（终端里用 `/hooks`，Codex App 里在“设置 › Hooks”）；详见 [`docs/codex-adapter.md`](docs/codex-adapter.md)。
- Claude Code：`~/.claude/settings.json` 的八个事件；详见 [`docs/claude-adapter.md`](docs/claude-adapter.md)。
- OpenCode：VibeBuddy 自己的插件 `~/.config/opencode/plugins/vibebuddy.js`，把每个事件交给 hook。
- GitHub Copilot CLI：VibeBuddy 自己的 hooks 文件 `~/.copilot/hooks/vibebuddy.json`。Copilot 在一轮结束时不给出回复内容，所以结尾留了问题的一轮也会播报为完成。
- Pi（1.1.0 及以上）：VibeBuddy 自己的扩展 `~/.pi/agent/extensions/vibebuddy.js`，把每个事件交给 hook。运行中扩展弹出的对话框算作在等你。
- Antigravity（App 和 `agy` CLI）：`~/.gemini/config/hooks.json` 里 VibeBuddy 自己的 `vibebuddy` 一项，你的其他项不动。App 里的会话，卡片显示 App 侧栏里的会话标题。和 Copilot 一样，结尾留了问题的一轮会播报为完成。一轮等你批准或被你取消时，Antigravity 的 hook 不发事件：VibeBuddy 从 CLI 的日志里读出这两件事；App 的一轮等批准时仍显示进行中，被取消后也一直显示进行中，直到过期。Antigravity 没有回到某个会话的链接，所以 K2 只把 App 或 CLI 所在的终端调到前面。Antigravity IDE 读同一份 hooks 文件，它的任务也会显示，但没有测试过。

OpenCode、Copilot 和 Pi 的这几个文件只属于 VibeBuddy：接入时整份写入，移除时直接删除，不动你自己的配置。

**隐私：** Hook 只转发会话与回合标识、事件名和工作目录，不转发 prompt、助手回复、transcript 或工具结果。判断助手是否在等待回答的规则两个 Agent 共用。

### GitHub Actions

GitHub Actions 不走 Hook，由 `vibebuddyd` 每 30 秒用 `gh run list` 主动轮询，沿用你已有的 GitHub 登录。**不需要配置**：关注哪些仓库由 Agent 最近一小时工作过的项目自动推导，`owner/repo` 从 `.git/config` 的 `origin` 远端读出。详见 [`docs/ci.md`](docs/ci.md)。

### 自己发事件

能发 HTTP 请求的都能往盒子上放一张卡：

```bash
curl -H 'content-type: application/json' \
  --data '{"version":1,"event":"task.done","title":"Hello"}' \
  http://127.0.0.1:7331/v1/events
```

事件列表见 [`docs/protocol.md`](docs/protocol.md)。

有自己会话的工具，比如浏览器扩展，或者 VibeBuddy 还不认识的 Agent，也可以像 Agent 一样有任务卡片。它以 `external` 的身份把生命周期发到 `/v1/agent-hooks`：

```bash
curl -H 'content-type: application/json' \
  --data '{"agent":"external","session_id":"chat-1","event":"working","title":"Plan the launch","subtitle":"Marketing"}' \
  http://127.0.0.1:7331/v1/agent-hooks
```

- `event`：`working`、`needs_input`、`done`、`stopped`（被打断或失败）或 `session_end`。
- `session_id`：任意文本，同一个会话保持不变。可选的 `turn_id` 用来区分会话里的各个回合。
- `title` 和 `subtitle`：卡片的第一行和灰色那一行。在一个回合开始时发送；这个回合之后的事件可以不带，卡片会保留它们。盒子只画 ASCII 字母和数字，全部大写，标题最多 23 个字符。

这些卡片共用一个图标，Agents 页也不会列出这个工具：没有 Hook 需要 VibeBuddy 连接或移除。固件里还没有这个图标的盒子，会在标题前显示 `EX:`。想让卡片说明来自哪个工具，就把名字写进 `subtitle`。

### 更新

App 和盒子固件分开发布，VibeBuddy 会检查两者有没有新版本（[ADR-0010](docs/adr/0010-firmware-and-app-release-separately-behind-an-update-manifest.md)）。除了中转（见下一节），这是它唯一会联网的地方：

- **什么时候**：启动时、每天一次，以及你在设置 → 通用里点「立即检查」时。
- **发送什么**：你的平台（`macos-arm64`、`macos-x86_64`、`linux-x86_64` 或 `windows-x86_64`）、App 版本和盒子的固件版本。别的都不发：没有任何标识，没有 Hook 数据，不涉及你的 Agent 和项目。在 Mac 上，Sparkle 还会拉取 App 的更新源，带上常规的 User-Agent（App 名称和版本），它的系统信息收集保持关闭。
- **从哪里**：`https://updates.korekore.ai/vibebuddy/manifest.json` 上的一份签名发布清单（Sparkle 的 `appcast.xml` 就在旁边），由 Cloudflare 提供。下载本身来自 GitHub Releases。
- **之后会怎样**：不经你同意什么都不会安装。Mac 上有新 App 时会弹出 Sparkle 的窗口，你可以安装、稍后或跳过；Linux 和 Windows 上通用页会说明怎么升级。更新的固件会在后台下载并校验，然后设置 → 设备会用一个按钮提示你更新。
- **怎么关掉**：设置 → 通用 →「检查更新」。从源码编译的默认关闭；Releases 页面上的构建默认开启。

### Wi-Fi 和中转

让盒子连上 Wi-Fi（插着线，在设置 → 设备里设置）后，不插线也能连到它：电脑和盒子在同一个网络时走局域网，不在时通过 VibeBuddy 中转。插着线时总是优先走 USB，几种方式之间切换不会断开（[ADR-0012](docs/adr/0012-the-relay-is-a-closed-cloudflare-service-with-pairing-not-accounts.md)）。盒子最多记住 5 个网络（比如公司和家里），找到哪个就连哪个（[ADR-0023](docs/adr/0023-the-box-remembers-several-wi-fi-networks.md)）；设置 → 设备里列出这些网络，每个都能单独忘掉。

- **配对**：盒子和每台电脑都有自己的密钥。电脑插上盒子时自动配对；没配对过的，不管走网络还是中转都连不上盒子。
- **中转能看到什么**：中转跑在 Cloudflare 上，地址是 `relay.korekore.ai`。盒子连着 Wi-Fi 时会一直和它保持一个连接，传的是盒子的密钥、和它配对的电脑的名字；有电脑通过中转连着盒子时，还有驱动盒子的那些消息。这些消息（Agent 状态、任务标题、项目名）在电脑和盒子之间用配对时交换的密钥做端到端加密，中转既读不到也改不了；它能看到的是哪台电脑连着哪个盒子、什么时候连的、传了多少数据。局域网连接也用同样的方式加密。更早的固件在通过 USB 更新之前仍是明文连接。
- **怎么关掉**：设置 → 通用 →「盒子不在本机旁边时，通过 VibeBuddy 中转连接它」。关掉后这台电脑不会再连中转。盒子连着 Wi-Fi 时仍会连中转；要让它停下，就让盒子忘掉这些网络。

### 把盒子交给别人

盒子有自己的密钥，电脑插上时就和它配对。盒子转手前，或者怀疑密钥泄露时，给它换一把新的：长按 K1 打开菜单，进 COMPUTERS → NEW ID，确认两次。盒子会生成新密钥，忘掉所有配对过的电脑、Wi-Fi 网络和 Relay，然后重启。角色、配音、音量和今天的统计都保留。之后每台电脑下次插上时重新配对，Wi-Fi 网络在 App 里重新设置。只想忘掉电脑、保留密钥，就用同一处的 FORGET ALL。

## 开发

日常操作都收在根目录的 [`justfile`](justfile) 里，`just` 列出全部。如何搭环境、跑测试、提交改动见 [`CONTRIBUTING.md`](CONTRIBUTING.md)（英文）。先读这些：[`docs/architecture.md`](docs/architecture.md)（边界与决定）、[`CONTEXT.md`](CONTEXT.md)（领域词汇）、[`docs/pet.md`](docs/pet.md)（氛围小助手设计）、[`docs/protocol.md`](docs/protocol.md)（协议决定）、[`docs/references.md`](docs/references.md)（外部项目的借鉴边界）和 [`LESSONS.md`](LESSONS.md)（经验教训）。

### 仓库布局

```text
app/       # macOS 菜单栏 App（SwiftPM）
desktop/   # Linux 和 Windows 的托盘 App 和设置窗口（iced）
daemon/    # vibebuddyd
hook/      # vibebuddy-hook，Codex 与 Claude Code 的 Hook
protocol/  # VibeBuddy Protocol 类型与编解码
firmware-rs/  # Rust 版 vibebuddy-fw：core（不碰硬件）与 device（硬件胶水）
firmware/  # 之前的 C 固件（ESP-IDF），保留作退路
voices/    # 播报音色，一个音色一个目录
docs/      # 架构、协议、硬件证据和路线图
tools/     # 探测、烧录与素材脚本
```

### 固件

固件是 Rust（esp-hal + embassy，`no_std`），分两层：[`firmware-rs/core`](firmware-rs/core) 放所有不碰硬件的逻辑，[`firmware-rs/device`](firmware-rs/device) 只做硬件胶水。取舍见 [ADR-0006](docs/adr/0006-firmware-in-rust-with-esp-hal.md)，第一次上机的验收步骤见 [`docs/firmware-bringup.md`](docs/firmware-bringup.md)。

先装一次 Xtensa 工具链与 espflash（用来构建镜像），再装写入用的 esptool：

```bash
cargo install espup espflash --locked
pip install esptool
espup install --targets esp32s3
```

连接盒子的 `USB-SLAVE` 口后执行：

```bash
just flash /dev/cu.usbmodem8401
uv run --with pyserial python tools/serial-hello.py /dev/cu.usbmodem8401
```

`just flash` 先构建三件套（bootloader、分区表、app）再用一次 esptool `write-flash` 写入，同时写一份空白的 `otadata`，让盒子从刚写入的 app 启动（一次连接，最后只复位一次），`voices` 分区与设置区不动，换固件不丢音色。

烧录前可以在 Mac 上验证固件里不依赖硬件的部分：`just test-firmware` 跑 firmware-core 的测试（状态机、绘制、串口协议、存储、codec 序列），并把 Rust 与 C 两份固件的画面逐像素比对。

固件使用 [`firmware/partitions.csv`](firmware/partitions.csv) 的自定义分区表（app 分区 4 MB），因为语音资产已经装不进默认的 1 MB。espflash 解析不了其中 `voices` 分区的自定义子类型，所以分区表由 [`tools/make-partition-table.py`](tools/make-partition-table.py) 编译，结果与 ESP-IDF 的 `gen_esp32part.py` 逐字节一致。

C 固件（`firmware/`，ESP-IDF）在 Rust 版实机验收完成前保留作退路：`just flash-c /dev/cu.usbmodem8401` 刷回去。

盒子若只接着 `UART` 口（CH343 桥，`/dev/cu.usbmodem5909…`），不要用 `just flash`：那条路在默认写块下会把 flash 擦掉后写不进去。用 [`tools/flash-bridge.sh`](tools/flash-bridge.sh)，它以 `--no-stub` 加 256 字节写块烧录，先单独写分区表试路，再写 app：

```bash
launchctl bootout gui/$(id -u)/com.vibebuddy.vibebuddyd
tools/build-firmware.sh
./tools/flash-bridge.sh /dev/cu.usbmodem59090668961 partition
./tools/flash-bridge.sh /dev/cu.usbmodem59090668961 app
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/com.vibebuddy.vibebuddyd.plist
```

`just flash` 会覆盖盒子上现有的固件，包括出厂的 `xiaozhi` 固件；日后可能想刷回去的话，先做好备份。

想找盒子的串口，在盒子未连接和已连接两种状态下各跑一次探测：

```bash
./tools/detect-device.sh baseline
./tools/detect-device.sh connected
diff -ru .probe/baseline .probe/connected
```

探测结果可能包含本机 USB 设备标识，`.probe/` 默认不纳入 Git。

### App

Mac 端是一个菜单栏 App，它把 `vibebuddyd` 与 `vibebuddy-hook` 带在身上并看管 daemon，取代了 LaunchAgent；发现旧的 LaunchAgent 会提议卸掉并接管。设计见 [`docs/app.md`](docs/app.md)。

```bash
just install    # 装包、装进 /Applications 并启动
```

App 用 SwiftPM 构建，只需要命令行工具。打包时还要用 `cargo-about` 收集第三方许可证，先装一次和 CI 相同的版本，否则构建会停在许可证那一步：

```bash
cargo install cargo-about --version 0.9.2 --locked --features cli
```

`swift run --package-path app SelfTest` 跑视图模型的自检。

### daemon

单独启动 `vibebuddyd`：

```bash
cargo run -p vibebuddyd
```

默认只监听 `127.0.0.1:7331`，并按 Espressif USB Serial/JTAG 的 `VID:PID 303A:1001` 自动发现设备。可用 `VIBEBUDDY_BIND` 修改监听地址、`VIBEBUDDY_SERIAL_PORT` 显式指定串口，或用 `VIBEBUDDY_USB_SERIAL` 在多块相同设备中选择目标；不指定时，daemon 连之前报出过 VibeBuddy 固件的那块；插着好几块、又都不是那块时，App 会问哪一块是盒子。这两个变量设了都会显示在 App 的设备页上，免得忘了撤的固定被当成找不到盒子。运行其他固件（比如 Muse）的盒子，daemon 不会往里写任何东西。HTTP `202 Accepted` 表示事件进入有界发送队列；设备实际接收结果以 daemon 记录的设备响应为准。

语音指令是体验版，默认关闭：在 Mac 或 Linux 的设置 → 对话里打开“语音指令”开关，盒子长按 K0 就成了按住说话。在设置 → 通用的“语音识别”里选“在线”或“本机”，录音只发给你选的这一种。“在线”有三种服务：“VibeBuddy”要登录 VibeBuddy 账户，用的是你的语音额度：新账户第一次发语音指令时获赠 1 美元，同一页显示还剩多少。“Groq”要你自己的 [Groq](https://console.groq.com/keys) 密钥，不用登录。“自己的服务”可以是任何兼容 OpenAI 接口的服务，或者你电脑上运行的服务。“本机”不用密钥，也不用登录，第一次使用要下载约 77 MB。你选的这一种还没设置好时，盒子显示 SET VOICE KEY。在同一页的“语音回复”里选由谁念出回答。“在线”可以用角色的声音，暂时要用你自己的 ElevenLabs 密钥；也可以用千问的声音，要你自己的[阿里云百炼](https://bailian.console.aliyun.com)密钥；还可以用自己的语音合成服务。“本机”用它自带的三个声音中的一个，不用密钥，第一次使用要下载约 7 MB。你选的这一种还没设置好时，回复只显示文字。由你自己的 Codex 来回答；也可以换成你自己的 Claude Code，配你自己的 Anthropic API 密钥（不能用 Claude 订阅）。这一页还列出你最近的语音指令和氛围小助手的口头回复，也在这里选由谁回答、填 API 密钥。开发时可以用 `VIBEBUDDY_RESIDENT_SESSION=1` 让它一直开着。详见 [`docs/resident-session.md`](docs/resident-session.md)。

daemon 平时由 App 看管。没有 App 的开发机可以用 [`packaging/com.vibebuddy.vibebuddyd.plist`](packaging/com.vibebuddy.vibebuddyd.plist) 装成 LaunchAgent，但两者不能同时跑，会抢串口。daemon 还为 App 提供 `GET /v1/status`、SSE `/v1/status/stream`、`/v1/config`、`/v1/device/{identify,volume,choice,screenshot,voice-pack,firmware}` 与 `/v1/daemon/restart`。

经盒子的 CH343 UART 桥发送时 daemon 按线速分段写：这条桥一次吞不下超过两百字节的连续数据，会把内容错位而长度不变；原生 USB 口不受影响。盒子报出版本后，daemon 和固件会把这条桥从 115200 提到 921600 波特，语音指令在这里也能用；固件太旧时停在 115200，这条线上语音关闭（见 docs/protocol.md 的 “Link speed on the UART bridge”）。教训见 [`LESSONS.md`](LESSONS.md)。

### 发布

发布由 CI 完成。App 和固件分开发布（ADR-0010）。[`release-app`](.github/workflows/release-app.yml) 分别在 Apple 芯片的 runner 上构建 Mac App（Apple 芯片版和 Intel 版各一个，都用 `app/scripts/make-dmg.sh` 打成 DMG）、在 Ubuntu 22.04 上构建 Linux 包（`packaging/linux/make-tarball.sh`）、用 Inno Setup 构建 Windows 安装程序（`packaging/windows/make-installer.sh`），每个平台都跑测试。

- main 上动到装包内容（`app/`、`daemon/`、`desktop/`、`hook/`、`protocol/`、`voices/`、`packaging/`）的提交只出保留 7 天的 artifact 供自测。
- 打 `vX.Y.Z` 标签才公证并发 GitHub Release，同一个 Release 里有 DMG、Linux 包和 Windows 安装程序。标签必须与 `Cargo.toml` 的 `version` 一致，否则构建失败。
- 发版前先写 `docs/releases/vX.Y.Z.md`：用几条要点说这个版本做了什么。它是发布说明的开头，CI 会在后面接上下载说明。旁边再放一份 `vX.Y.Z.zh-Hans.md`，App 就显示中文说明；没有时显示英文。
- 然后发版一条命令：在干净的 main 上 `just release 0.3.0`，它检查那份文件，更新 `Cargo.toml` 和两份锁文件里的版本号，提交、打标签、推送。
- [`release-firmware`](.github/workflows/release-firmware.yml) 在 Linux 上构建固件。打 `firmware-vX.Y.Z` 标签会发一个单独的 Release（不标为最新版），里面是 `VibeBuddy-firmware-vX.Y.Z.zip`：固件三件套、`build.txt`、`version.txt` 和固件自己的许可证声明。daemon 下载的就是这个 zip，任何人也可以在设置 → 设备「从文件刷入…」里选它。标签必须与 `firmware-rs/device/Cargo.toml` 的 `version` 一致。
- 固件发版前先写 `docs/releases/firmware-vX.Y.Z.md`：开头用 front matter 写明它能配合的最低 App 版本（两行 `---` 之间写 `min_app: 0.4.0`），然后写它做了什么。`just release-firmware 0.3.3` 检查那份文件，改版本号，提交、打标签、推送。
- App 和固件一起发时，先把两边的发布说明都提交，再打任何一个标签。每次发布的清单任务都检出自己的标签，并且要求每个已发布的 release 都有说明；固件 Release 的说明若晚于 App 标签提交，App 的清单任务就会失败（v0.4.1 就是这样；从 main 手动重跑 `update-manifest` 即可恢复）。
- Mac 出 arm64 和 x86_64 两个 DMG，Linux 和 Windows 出 x86_64。Windows 安装程序还没有代码签名。AUR 包还没上架（见上文）：`packaging/aur/` 里的打包文件还停在 0.3.2，上架之前发布后不用管它。[second-state/homebrew-tap](https://github.com/second-state/homebrew-tap) 里的 Homebrew cask 会在一小时内自动跟上新版本。

仓库配齐五个签名 secrets 后用 Developer ID 签名并公证，下载即可打开；没配时退回 ad-hoc 签名，首次打开要在「隐私与安全性」里放行。secrets 用 [`tools/setup-release-signing.sh`](tools/setup-release-signing.sh) 配：它带着走完申请证书、打包 p12、生成 App 专用密码，并逐项验证后写进 GitHub。

每次发版后，[`update-manifest`](.github/workflows/update-manifest.yml) 会根据所有已发布的 release 重新生成并签名更新清单（ADR-0010）：每个平台最新的 App、每个固件及其所需的最低 App 版本，以及 `Cargo.toml` 里的 `min_supported_app`。它还会为 Mac App 生成 Sparkle 的 appcast：Apple 芯片用 `appcast.xml`，Intel 用 `appcast-x86_64.xml`，各自用第二把钥匙给已发布的 DMG 签名（签名前会核对清单里的 sha256）。每个版本只读自己架构的 appcast，所以 Intel 版不会装上 arm64 的 DMG。两把钥匙都用 [`tools/setup-update-signing.sh`](tools/setup-update-signing.sh) 生成一次。私钥写进 `MANIFEST_SIGNING_KEY` 和 `SPARKLE_SIGNING_KEY` 两个 secret 以及 `~/.vibebuddy-signing`；公钥分别写进 `manifest/manifest-key.pub`（daemon 信任它）和 `app/sparkle-key.pub`（`build-app.sh` 把它写进 App 的 `SUPublicEDKey`）。

## 许可证

源代码以 [GNU 通用公共许可证 v3.0 或更新版本](LICENSE)（GPL-3.0-or-later）授权。氛围小助手的样子和动画都在代码里定义，因此同样适用 GPL。

我们拥有权利的播报音频，以及日后加入的美术素材，以 [CC BY-SA 4.0](LICENSE-ASSETS) 授权。`voices/` 里的两个中文音色出自火山引擎的语音服务，不在此列；具体范围以 [`LICENSE-ASSETS`](LICENSE-ASSETS) 为准。

两份许可证都不授予「VibeBuddy」名称或氛围小助手角色的商标权利。
