<div align="center">

<img src="docs/demos/nola-app-icon.png" alt="Nola 应用图标" width="84" height="84" />

# Nola

**本地优先的个人 AI 助理与多代理工程运行时**
*一套权威 Rust 核心，原生驱动 macOS、iOS、Android、Windows、Linux、Web、CLI 与 TUI。*

<p>
  <a href="https://huggingface.co/spaces/harness-hub/harness-leaderboard?page=lite"><img src="https://img.shields.io/badge/Harness%20Leaderboard%20Lite-%233%20%C2%B7%2066.9%25%20(Top%20Tier)-FFD21E?logo=huggingface&logoColor=000&labelColor=111827" alt="Harness Leaderboard Lite #3 · 66.9%" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-AGPL--3.0--only-blue.svg" alt="AGPL-3.0-only 协议" /></a>
  <a href="https://github.com/stuartofmine/Nola/releases"><img src="https://img.shields.io/github/v/release/stuartofmine/Nola?display_name=tag&label=Release" alt="最新版本" /></a>
  <img src="https://img.shields.io/badge/Core-Rust%208--Crate%20v2-orange?logo=rust" alt="Rust 8-Crate v2 核心" />
  <img src="https://img.shields.io/badge/Storage-SQLite%20WAL%20%2B%20FTS5-0f766e?logo=sqlite" alt="SQLite WAL + FTS5" />
  <img src="https://img.shields.io/badge/Platforms-macOS%20%7C%20iOS%20%7C%20Android%20%7C%20Win%20%7C%20Linux%20%7C%20Web-111827" alt="全平台支持" />
  <img src="https://img.shields.io/badge/i18n-9%20种语言-6366f1" alt="9 种语言" />
</p>

<p>
  <a href="README.md">English</a> ·
  <strong>简体中文</strong> ·
  <a href="docs/i18n/README.zh-TW.md">繁體中文</a> ·
  <a href="docs/i18n/README.ja.md">日本語</a> ·
  <a href="docs/i18n/README.ko.md">한국어</a> ·
  <a href="docs/i18n/README.de.md">Deutsch</a> ·
  <a href="docs/i18n/README.es.md">Español</a> ·
  <a href="docs/i18n/README.fr.md">Français</a> ·
  <a href="docs/i18n/README.ru.md">Русский</a>
</p>

<p>
  <a href="#权威评测--harness-leaderboard-lite">评测成绩</a> ·
  <a href="#王牌功能实录">王牌功能演示</a> ·
  <a href="#核心能力全景">能力矩阵</a> ·
  <a href="#快速入门">快速入门</a> ·
  <a href="#从源码编译">编译指南</a> ·
  <a href="#架构设计">架构设计</a> ·
  <a href="docs/README.md">文档中心</a>
</p>

</div>

---

## 为什么选择 Nola？

现有 AI 工具往往在两端撕裂：云端聊天应用无法安全接触你的本地仓库与桌面环境；而终端编程代理则把工作流锁死在单台机器上，缺少移动端衔接、权限边界与多代理协同。

**Nola 以单一本地优先 Rust 核心打通两者的边界：**

- **单一权威 Rust 核心，消灭多端状态分裂** — 会话生命周期、流式输出、工具权限策略、FIFO 审批队列、草稿持久化与 SQLite WAL + FTS5 存储全部收敛在 8-crate Rust 工作区（`nola-app`）中，通过 4 条强一致传输通道（**HTTP/SSE**、**Daemon JSON-RPC**、**Apple C ABI**、**Android JNI**）同步至所有客户端。
- **全模型与 10 大外部编程代理统一编排** — 内置 **18+ 云端/自建模型预设**（OpenAI、Anthropic、Gemini、Sign in with ChatGPT、DeepSeek、OpenRouter、Ollama、vLLM 等）、端侧 **Apple Silicon MLX 与 llama.cpp**，并原生集成 **10 个外部编程 CLI 代理**（**Codex**、**Claude Code**、**Antigravity CLI**、**OpenCode**、**DeepSeek Harness**、**Cursor Agent**、**Kimi Code**、**Qwen Code**、**GitHub Copilot CLI**、**Goose**），支持实时 PTY 终端接管与 `nola mcp-serve` 全生态工具透传。
- **长期 Bot + 临时 `@专家` 双层协作** — **Bot** 拥有独立隔离工作区（`soul.md`、`memory.md`、`agents.md`）、自定义头像与移动端访问控制，适合长期沉淀；**`@专家`** 则可在任意对话中随叫随用，承担代码审查、架构核查与深度调研。
- **零配置跨网互联（Tailcat P2P + 端到端加密中继）** — 手机与 Mac / 桌面宿主机在局域网配对一次后，离开家切到 5G 或异地 Wi-Fi 自动通过内置 **Tailcat（WireGuard + DERP）** 直连并在弱网平滑回退至零知识 **AES-256-GCM E2EE 中继**，无需公网 IP、无需端口映射、无需中心账号体系。
- **纵深权限策略与操作系统级沙箱** — 严格三档权限模式（`cautious` | `workspace_auto` | `allow_all`）、逐动作审批（仅允许本次 / 本会话允许 / 拒绝）、macOS Seatbelt 与进程组隔离沙箱、SSRF 安全网页抓取、24 KiB 工具输出溢出保护与本地加密凭据保险库。

---

## 权威评测 — Harness Leaderboard (Lite)

Nola 的单一静态二进制 Rust 代理运行时（`nola run --json --atif-trajectory`）已在 Hugging Face [**Harness Leaderboard (Lite)**](https://huggingface.co/spaces/harness-hub/harness-leaderboard?page=lite) 完成独立第三方盲测：在固定开源模型权重与推理档位、断网隔离（`network_policy: deny`）条件下，横跨 **Terminal-Bench 2.1**（87 题）与 **DeepSWE v1.1**（50 题）共 **137 道真实软件工程任务（411 轮评测）**。源码审计与原生 ATIF-v1.7 轨迹已在 [**Harness Lens (`nola`)**](https://harness-hub-harness-lens.hf.space/#/h/nola) 公开可查。

- **总榜第 3 名（综合通过率 `66.9%`，95% 置信区间 `62.0%–72.1%`）** — 在全部 30 个受测编程代理框架中**统计并列第一梯队（Tied for 1st）**，与同题库的 **OpenCode**（`66.8%`）、**Oppi**（`66.0%`）、**Grok Build**（`65.3%`）处于同一水平，差距远小于置信区间。
- 搭配 `DeepSeek-V4.1-Flash (low)` 时，**DeepSWE v1.1 通过率达 `80.0%`（`40/50`）**，综合通过率 **`77.4%`**，单次任务均摊成本仅 **$0.051**。

| 评测切片（固定开源模型 · 137 题同集对比） | Terminal-Bench 2.1 (87) | DeepSWE v1.1 (50) | 综合通过率 | 备注 |
| --- | :---: | :---: | :---: | --- |
| **Nola — 三模型综合（411 Trials）** | **67.8%** | **66.0%** | **66.9%** | **总榜 #3 · 第一梯队**（[查看实时榜单](https://huggingface.co/spaces/harness-hub/harness-leaderboard?page=lite)） |
| ↳ `DeepSeek-V4.1-Flash`（`low` 推理档） | 74.7% (`65/87`) | **80.0%** (`40/50`) | **77.4%** | 单题均耗 $0.051 |
| ↳ `GLM-5.3-Flash`（`low` 推理档） | 66.7% (`58/87`) | 64.0% (`32/50`) | **65.3%** | 单题均耗 $0.079 |
| ↳ `Inkling 2 Mini`（`max` 推理档） | 62.1% (`54/87`) | 54.0% (`27/50`) | **58.0%** | 原生输出 ATIF-v1.7 审计轨迹 |
| *同题库参考基线*：**OpenCode** | 64.5% | 69.1% | 66.8% | 总榜 #4 |
| *同题库参考基线*：**Oppi**（Hugging Face） | 69.3% | 62.7% | 66.0% | 总榜 #5 |
| *同题库参考基线*：**Grok Build** | 65.4% | 65.1% | 65.3% | 总榜 #7 |

---

## 王牌功能实录

> 以下 5 组演示均为基于真实 `nola` Host 与客户端现场录制、帧间差分优化的 **1280×800 高清 GIF**，无需加载重型视频文件即可在 GitHub 页面内极速高清播放。

### 1. 工作区深度推理、实时 Mermaid 图表与可审计工具轨迹

Nola 在权威 Rust 权限策略下读取真实工作区文件，以平顺不跳动的阅读锚定流式输出 Markdown、实时渲染可交互 **Mermaid 架构图**、结构化对比表与语法高亮代码块，所有工具调用与入参出参随时可展开核验。

<p align="center">
  <img src="docs/demos/flagship-1-workspace-reasoning.gif" alt="Nola 工作区推理实录：read_file 工具轨迹、实时 Mermaid 架构图、表格与代码块" width="100%" />
</p>

### 2. 统一模型中心、端侧 MLX/llama.cpp 与 10 大外部编程代理

在一个界面内无缝切换 **18+ API 提供方**、按本机硬件自动推荐的 **本地模型（MLX / llama.cpp）**，以及 **10 大外部编程 CLI 代理**（`Codex`、`Claude Code`、`Antigravity CLI`、`OpenCode`、`DeepSeek Harness`、`Cursor Agent`、`Kimi Code`、`Qwen Code`、`GitHub Copilot CLI`、`Goose`），支持交互式 PTY 终端接管，并通过 `nola mcp-serve` 让外部代理直接复用 Nola 的 MCP、浏览器与桌面工具。

<p align="center">
  <img src="docs/demos/flagship-2-models-and-external-agents.gif" alt="Nola 模型中心：API 模型、本地 MLX/llama.cpp 与 10 大外部编程 CLI 代理" width="100%" />
</p>

### 3. 长期 Bot（`soul.md` / `memory.md` / `agents.md`）与临时 `@专家` 协同

**Bot** 是长期驻留的专属数字同事，各自拥有独立工作区（`soul.md`、`memory.md`、`agents.md`）、头像、绑定模型及宿主机「允许移动端访问」开关；**`@专家`** 则可在任意会话输入框内一键点名，以独立上下文完成代码审查与方案评估。

<p align="center">
  <img src="docs/demos/flagship-3-bots-and-experts.gif" alt="Nola Bot 工作台编辑 soul.md 与 memory.md、Bot 专属会话与 @专家 临时协同" width="100%" />
</p>

### 4. 跨设备宿主机配对、Tailcat P2P 隧道与原生移动端体验

用手机发指令时，电脑上的 Nola 使用电脑的模型、工具和工作区执行任务，操作范围受电脑的权限设置约束。在 Mac 上打开「连接 → 让其他设备控制本机」即可开启共享。想从这台 Mac 向另一台电脑发指令，选「控制其他设备」。

<p align="center">
  <img src="docs/demos/flagship-4-cross-device-mobile.gif" alt="Nola 桌面宿主机到纯黑 OLED 深色与浅色移动端跨设备体验" width="100%" />
  <br />
  <sub>🖥️ <a href="docs/demos/mac-host.gif">Mac 共享宿主机动图演示</a></sub>
</p>

### 5. Skills、MCP、自定义工具集、自动化与浏览器/桌面控制

支持一键从 GitHub 安装 **Skills**、接入 **MCP** 服务（stdio / HTTP / SSE 与 OAuth 2.1 / PKCE）、用 **工具集（Toolsets）** 收敛权限边界、配置定时 **自动化** 与即时通讯渠道（Telegram / 飞书 / 微信），并支持托管/已登录 Chrome 浏览器及原生桌面操作。

<p align="center">
  <img src="docs/demos/flagship-5-a2ui-skills-automations.gif" alt="Nola 技能中心、MCP、自定义工具集、自动化与 9 语言设置" width="100%" />
  <br />
  <sub>🌐 <a href="docs/demos/browser.gif">浏览器自动化动图</a> · 🖱️ <a href="docs/demos/desktop.gif">桌面控制动图</a></sub>
</p>

---

## 核心能力全景

| 模块 | 核心特性 |
| --- | --- |
| **云端与自建模型** | 18+ 提供方预设（OpenAI Responses/Chat、Anthropic、Google Gemini、Sign in with ChatGPT、DeepSeek、OpenRouter、xAI、Mistral、Groq、Together、Fireworks、Moonshot、智谱、MiniMax、通义千问、硅基流动、Ollama、vLLM、LM Studio 及自定义 OpenAI 兼容端点）+ 保存前无状态模型发现 |
| **本地端侧推理** | Apple Silicon 原生 **MLX** 与跨平台 **llama.cpp**（CPU / Metal / Vulkan / CUDA），按本机内存自动推荐最优 128K 量化模型 |
| **外部编程 CLI 代理** | **Codex**、**Claude Code**、**Antigravity CLI**、**OpenCode**、**DeepSeek Harness**、**Cursor Agent**、**Kimi Code**、**Qwen Code**、**GitHub Copilot CLI**、**Goose** — 独立执行环境、实时 PTY 终端接管与 `nola mcp-serve` 工具桥接 |
| **代码与工作区工具** | 原子文件修改管线、ripgrep/glob 检索、**LSP 语言服务池**、OS 沙箱 Shell/PTY、Git 审阅与 Linked Worktree、QuickJS 代码模式、二进制文档解析（PDF/Office/音频）、24 KiB `OutputStore` |
| **浏览器与桌面控制** | 托管 CDP Chromium + **Nola Native Browser Bridge** 扩展接管已登录 Chrome 标签页；macOS / Windows 原生 `computer` 桌面操控；macOS 日历、提醒事项与备忘录集成 |
| **Bot、专家与扩展生态** | 长期 **Bot**（`soul.md` / `memory.md` / `agents.md`、移动端访问权限）、临时 **`@专家`** 与协作房间、**A2UI（`nola-ui`）** 生成式交互界面、GitHub **Skills**、**MCP**（OAuth 2.1）、**工具集**、Pi/DSH **插件** |
| **自动化与消息渠道** | Cron / 一次性 **自动化**、后台 **Goal/SOP**、异构多机 **Worker** 派发、**Telegram / 飞书 / 微信** 消息桥接（6 位配对码审批） |
| **多端与国际化** | 原生 **macOS**（SwiftUI/AppKit）、**iOS/iPadOS**（SwiftUI）、**Android**（Kotlin/Compose）、**Windows**（Tauri 2）、**Web**（Svelte 5）、**Linux CLI 与 TUI** — 全端完整支持 **9 种语言** |

---

## 快速入门

### 1. 安装预编译发行包

**Homebrew（macOS Apple Silicon / Intel 与 Linux）**

```sh
brew tap stuartofmine/nola https://github.com/stuartofmine/Nola.git
brew install stuartofmine/nola/nola          # 安装 CLI、TUI 与 Web Host
brew install --cask stuartofmine/nola/nola   # 安装 macOS 原生桌面端
```

**npm（macOS 与 Linux）** — 官方包名为 `nola-cli`（注意不是 `nola`）：

```sh
npm install -g nola-cli   # 全局安装后直接使用 `nola` 命令
npx nola-cli              # 或免安装直接运行
```

**原生安装包（macOS、Windows、Android、Linux 静态 `musl` 包）**

可前往 [GitHub Releases](https://github.com/stuartofmine/Nola/releases) 直接下载对应平台安装包。

### 2. 60 秒开启第一次对话（桌面端 & Web）

1. 打开原生应用（或执行 `nola web --host 127.0.0.1 --port 5001` 并访问 `http://127.0.0.1:5001`）。
2. 进入 **模型**：添加 API 连接（支持 18+ 预设一键拉取模型）、下载 **本地模型**，或启用本机已登录的 **外部编程代理**。
3. 新建对话，保持 **谨慎（Cautious）** 或 **工作区自动（Workspace Auto）** 权限，尝试输入：
   > *「读取当前工作区的架构文档，并用 Mermaid 画出各模块协作关系。」*
4. 展开工具调用卡片核对路径与执行结果；在 **Bot** 页面创建长期专属助理，或在输入框输入 `@` 随时点名 **`@专家`**。

### 3. CLI、TUI 与声明式配置

```sh
# 初始化并校验声明式配置（~/.nola/config.jsonc 或项目 .nola/config.jsonc）
nola config init
nola config check
nola config apply

# 在当前项目启动交互式终端对话（或恢复上一次会话）
nola
nola --resume

# 启动本地 Web Host
nola web --host 127.0.0.1 --port 5001

# 从 GitHub 安装 Skill 或管理消息渠道
nola skills install 'https://github.com/<owner>/<repo>/tree/<commit>/skills/<name>'
nola channel list
nola channel approve telegram_local 012345
```

在各端输入框中均支持斜杠命令：`/help`、`/model`、`/allow`、`/plan`、`/goal`、`/compact`、`/edit`。

### 4. 手机连接宿主机与接管已登录 Chrome

- **从手机连接电脑**。在 Mac 的「连接 → 让其他设备控制本机」中开启共享，选择「手机或平板」，点「生成二维码和链接」。等加密中继连通，用手机上的 Nola 扫码，核对两端的邀请编号后再连接。在同一可信网络内也可复制连接配置直连。详见[手机连接步骤](docs/guide/README.md#从手机连接电脑)。
- **接管已登录 Chrome**：安装 Chrome 扩展 [Nola Native Browser Bridge](https://chromewebstore.google.com/detail/jehlokkgfkkahdepoanebeonapkdbbic)。若在 macOS/Linux 使用源码运行，执行一次原生桥接注册：
  ```sh
  bash apps/web/native_browser/install_host.sh --extension-id jehlokkgfkkahdepoanebeonapkdbbic --server-url http://127.0.0.1:5001
  ```

---

## 架构设计

Nola 坚持 **Rust 单一事实源（`v2` 8-crate 架构，SQLite `user_version = 2`）**，各端客户端仅负责消费权威投影并呈现实机交互，不另起平行状态机。

```mermaid
flowchart TB
  subgraph Clients["原生与 Web 客户端（9 种语言）"]
    Mac["macOS (SwiftUI / AppKit)"]
    iOS["iOS / iPadOS (SwiftUI)"]
    Android["Android (Jetpack Compose)"]
    Win["Windows (Tauri 2 + WebView2)"]
    Web["Web (Svelte 5) & CLI / TUI"]
  end

  subgraph Transports["4 条强一致传输 + 混合跨网通道"]
    HTTP["HTTP / SSE & WebSocket"]
    RPC["Daemon JSON-RPC"]
    FFI["C ABI 静态库 (Apple) & JNI (Android)"]
    Mesh["Tailcat (WireGuard+DERP) + E2EE 中继"]
  end

  subgraph Core["统一 8-Crate Rust 核心 (nola-app)"]
    Engine["nola-engine（代理循环、运行时、策略、规划）"]
    Tools["nola-tools（沙箱、Shell/PTY、LSP、CDP 浏览器、桌面）"]
    Modules["nola-modules（Bot、记忆、技能、目标、自动化、A2UI）"]
    LLM["nola-llm & nola-mcp（18+ 模型提供方、本地模型、MCP OAuth 2.1）"]
    Store["nola-store（SQLite WAL+FTS5 v2、加密保险库）"]
  end

  subgraph External["外部生态"]
    ExtCLI["10 大外部 CLI 代理（经 nola mcp-serve 与 PTY）"]
    Workers["异构验证 Worker 节点（macOS / Linux / Win）"]
  end

  Clients --> Transports --> Core
  Core <--> External
```

<details>
<summary><strong>仓库目录结构</strong></summary>

```text
.
├── crates/                 # 统一 8-crate Rust 工作区（2.0.0 兼容基线）
│   ├── nola-types/         # 领域模型、ReplyAttribution、严格 PermissionProfile
│   ├── nola-store/         # SQLite WAL + FTS5（user_version = 2）、加密保险库
│   ├── nola-llm/           # 多提供方 LLM 客户端（OpenAI、Anthropic、Gemini、ChatGPT）
│   ├── nola-tools/         # 文件管线、OS 沙箱 Shell/PTY、LSP、CDP 浏览器、桌面控制
│   ├── nola-mcp/           # MCP 客户端管理（stdio/HTTP/SSE、OAuth 2.1/PKCE）
│   ├── nola-engine/        # 代理循环、ConversationRuntime、InteractionHub、策略与压缩
│   ├── nola-modules/       # Bot、记忆、技能、目标、房间、自动化、A2UI、签名更新器
│   └── nola-app/           # 统一 `nola` 二进制（CLI/TUI/Web/Daemon）与 C ABI / JNI FFI
├── apps/
│   ├── macos/              # 原生 SwiftUI / AppKit macOS 应用
│   ├── ios/                # 原生 SwiftUI iOS / iPadOS 应用
│   ├── android/            # 原生 Kotlin / Jetpack Compose Android 应用
│   ├── windows/            # Tauri 2 Windows 桌面壳
│   └── web/                # Svelte 5 前端与 Chrome Native Browser Bridge 扩展
├── shared/                 # Apple 共用 Swift 层、C ABI 头文件、MLX 运行时、设计 Token
├── docs/                   # 架构文档、设计规范、平台指南、RFC 与多语言 README
├── scripts/                # 跨平台构建、契约校验与真实环境 E2E 脚本
└── release/                # 发布清单、更新源与签名说明
```

</details>

---

## 从源码编译

### 环境准备

| 目标平台 | 所需工具链 |
| --- | --- |
| **CLI、TUI 与 Web Host** | 稳定版 **Rust**（`rustup`）、**Node.js ≥ 24**（`npm`）、Git |
| **Linux 静态 `musl` 包** | **Docker**（Alpine 3.20 构建镜像）+ Node.js ≥ 24 |
| **macOS 与 iOS / iPadOS** | macOS + **Xcode 16+**、Rust Apple 目标（`aarch64-apple-darwin`、`aarch64-apple-ios`、`aarch64-apple-ios-sim`） |
| **Android** | **JDK 21**、**Android SDK & NDK**、`cargo-ndk`、Rust Android 目标（`aarch64-linux-android`、`x86_64-linux-android`） |
| **Windows（Tauri 2）** | Windows 10/11、**Rust MSVC**、**Visual Studio C++ 构建工具**、**CMake**、**Node.js ≥ 24**、WebView2 |

### 1. 编译 CLI、TUI 与 Web Host（macOS / Linux / Windows）

```sh
git clone https://github.com/stuartofmine/Nola.git
cd Nola

# 构建 Svelte 5 前端产物到 apps/web/app/static/ui
npm --prefix apps/web/frontend ci
npm --prefix apps/web/frontend run build

# 编译统一 `nola` 可执行文件
cargo build --locked --release -p nola-app --bin nola

# 启动本地 Web Host
./target/release/nola web --host 127.0.0.1 --port 5001 --web-root "$PWD/apps/web"
```

### 2. 编译零依赖 Linux 静态 `musl` 二进制

```sh
./scripts/build_linux_musl_release.sh --arch x86_64   # 或 --arch aarch64
```

### 3. 编译 macOS 原生应用（`NolaMac`）

```sh
# 按需安装 Rust macOS 目标
rustup target add aarch64-apple-darwin

# 编译 Rust Core 静态库，随后可在 Xcode 打开 apple/Nola.xcodeproj
./scripts/build_apple_core.sh

# 或通过命令行构建测试产物（无签名测试务必使用 `-configuration Test`，避免覆盖 Debug 签名与 Keychain）
xcodebuild build-for-testing \
  -project apple/Nola.xcodeproj -scheme NolaMac -configuration Test \
  -destination 'platform=macOS,arch=arm64' ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO
```

### 4. 编译 iOS / iPadOS 原生应用（`Nola`）

```sh
rustup target add aarch64-apple-ios aarch64-apple-ios-sim

xcodebuild build \
  -project apple/Nola.xcodeproj -scheme Nola \
  -destination 'generic/platform=iOS Simulator' ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO
```

### 5. 编译 Android 原生应用

```sh
rustup target add aarch64-linux-android x86_64-linux-android

# 编译 Rust JNI 静态库并打包 Debug APK
./scripts/build_android_core.sh apps/android/app/src/main/cpp/prebuilt
cd apps/android && ./gradlew assembleDebug
```

### 6. 编译 Windows 桌面端（Tauri 2）

```powershell
cd apps/windows
npm ci
npm run dist:x64           # CPU 版本（亦支持 dist:x64:vulkan、dist:x64:cuda、dist:arm64）
```

### 7. 契约检查与真实环境 E2E 验证

Nola 仅采用真实环境端到端测试（真实 `nola` 二进制、真实 SQLite、真实 Chrome CDP 与真实编译器）：

```sh
# 校验 4 端命令契约、源码目录结构与文档链接
python3 scripts/generate_command_contract.py --check
python3 scripts/check_source_layout.py
python3 scripts/check_docs.py

# 运行 Rust Core 真实运行时 E2E（务必重定向 `< /dev/null`）
cargo test --locked -p nola-app --test real_runtime_e2e < /dev/null

# 运行真实 Chrome CDP Web E2E
node --test apps/web/tests/real_browser_e2e.mjs

# 运行全 5 平台真实 E2E 套件
./scripts/run_real_e2e_suite.sh
```

---

## 贡献说明

Nola 覆盖 Rust 核心以及 CLI、Web、Windows、macOS、iOS 与 Android 多端实现，对外部 Pull Request 进行代码评审、跨平台实测与长期维护需要投入大量额外精力。为确保核心研发与多端稳定性打磨的投入，当前项目实行**「开放源码、暂不接受外部代码提交」**策略，现阶段仅合并作者本人的代码变更。

非常欢迎通过 GitHub Issues 反馈 Bug、提出功能建议或分享使用场景，也欢迎在遵守 [AGPL-3.0 协议](LICENSE) 的前提下自由 Fork 与定制。详见 [CONTRIBUTING.md](CONTRIBUTING.md)。

---

## 致谢

Nola 的结构化补丁解析和危险命令检测改写自 [OpenAI Codex](https://github.com/openai/codex)（Apache-2.0）。Bot 的 `soul.md` / `agents.md` / `memory.md` 文件约定受 [OpenClaw](https://github.com/openclaw/openclaw) 启发。设计过程中也参考了 [OpenCode](https://github.com/anomalyco/opencode) 和 [pi](https://github.com/earendil-works/pi) 的公开源码。感谢这些项目。包含的第三方代码见 [THIRD_PARTY_NOTICES.md](LICENSES/THIRD_PARTY_NOTICES.md)。

---

## 文档导航与兼容基线

- [使用指南（简体中文）](docs/guide/README.md) · [User Guide (English)](docs/guide/README.en.md)
- [软件架构总览](docs/architecture/README.md) · [RFC-001 异构执行运行时](docs/rfc-001-heterogeneous-verify-runtime.md) · [RFC-002 分布式 E2EE 中继](docs/rfc-002-distributed-relay-hybrid-transport.md)
- [平台构建说明](docs/platforms/README.md) · [共享设计系统](docs/design/README.md) · [测试验收范围](docs/quality/VALIDATION_SCOPE.md) · [发布流程](release/README.md)
- [贡献指南](CONTRIBUTING.md) · [安全策略](SECURITY.md) · [AGPL-3.0-only 协议](LICENSE) · [授权范围与例外](LICENSING.md)

> **兼容基线（`2.0.0`）**：项目以 8-crate Rust 工作区、统一 `nola` 二进制与 SQLite `user_version = 2` 为受支持基线，应用版本号独立演进。遇到未知或旧版 v1 数据库格式会明确拒绝打开并完整保留原始文件。详见 [VERSION_COMPATIBILITY.md](docs/architecture/总体设计/VERSION_COMPATIBILITY.md)。
