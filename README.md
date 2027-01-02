<div align="center">

<img src="docs/demos/nola-app-icon.png" alt="Nola App Icon" width="84" height="84" />

# Nola

**Local-First Personal AI Assistant & Multi-Agent Engineering Runtime**
*One authoritative Rust core powering native macOS, iOS, Android, Windows, Linux, Web, CLI & TUI.*

<p>
  <a href="https://huggingface.co/spaces/harness-hub/harness-leaderboard?page=lite"><img src="https://img.shields.io/badge/Harness%20Leaderboard%20Lite-%233%20%C2%B7%2066.9%25%20(Top%20Tier)-FFD21E?logo=huggingface&logoColor=000&labelColor=111827" alt="Harness Leaderboard Lite #3 · 66.9%" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-AGPL--3.0--only-blue.svg" alt="AGPL-3.0-only License" /></a>
  <a href="https://github.com/stuartofmine/Nola/releases"><img src="https://img.shields.io/github/v/release/stuartofmine/Nola?display_name=tag&label=Release" alt="Latest Release" /></a>
  <img src="https://img.shields.io/badge/Core-Rust%208--Crate%20v2-orange?logo=rust" alt="Rust 8-Crate v2 Core" />
  <img src="https://img.shields.io/badge/Storage-SQLite%20WAL%20%2B%20FTS5-0f766e?logo=sqlite" alt="SQLite WAL + FTS5" />
  <img src="https://img.shields.io/badge/Platforms-macOS%20%7C%20iOS%20%7C%20Android%20%7C%20Win%20%7C%20Linux%20%7C%20Web-111827" alt="All Platforms" />
  <img src="https://img.shields.io/badge/i18n-9%20Languages-6366f1" alt="9 Languages" />
</p>

<p>
  <strong>English</strong> ·
  <a href="README.zh-CN.md">简体中文</a> ·
  <a href="docs/i18n/README.zh-TW.md">繁體中文</a> ·
  <a href="docs/i18n/README.ja.md">日本語</a> ·
  <a href="docs/i18n/README.ko.md">한국어</a> ·
  <a href="docs/i18n/README.de.md">Deutsch</a> ·
  <a href="docs/i18n/README.es.md">Español</a> ·
  <a href="docs/i18n/README.fr.md">Français</a> ·
  <a href="docs/i18n/README.ru.md">Русский</a>
</p>

<p>
  <a href="#benchmark--harness-leaderboard-lite">Benchmark</a> ·
  <a href="#flagship-features-in-action">Flagship Demos</a> ·
  <a href="#capability-matrix">Capabilities</a> ·
  <a href="#quick-start">Quick Start</a> ·
  <a href="#building-from-source">Build from Source</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="docs/README.md">Documentation</a>
</p>

</div>

---

## Why Nola?

Most AI tools force an awkward trade-off: cloud chat apps can't safely touch your local repositories or desktop, while terminal coding agents trap you on one machine with zero mobile continuity or unified governance.

**Nola unifies both worlds around a single local-first Rust core:**

- **One Authoritative Rust Core, Zero Split-Brain Clients** — Conversation state, streaming turns, tool policy, FIFO approval queues, drafts, and SQLite WAL + FTS5 storage live in an 8-crate Rust workspace (`nola-app`) synchronized across 4 lockstep transports (**HTTP/SSE**, **Daemon JSON-RPC**, **Apple C ABI**, and **Android JNI**).
- **Any Model, Any Coding Agent** — Use **18+ Cloud/Self-Hosted LLM presets** (OpenAI, Anthropic, Gemini, Sign in with ChatGPT, DeepSeek, OpenRouter, Ollama, vLLM…), **on-device MLX & llama.cpp**, or orchestrate **10 External Coding CLI Agents** (**Codex**, **Claude Code**, **Antigravity CLI**, **OpenCode**, **DeepSeek Harness**, **Cursor Agent**, **Kimi Code**, **Qwen Code**, **GitHub Copilot CLI**, **Goose**) with live PTY terminal takeover and `nola mcp-serve` ecosystem tool passthrough.
- **Persistent Bots + Ephemeral `@Experts`** — Create long-lived **Bots** with isolated workspaces (`soul.md`, `memory.md`, `agents.md`) and per-Bot mobile host access, or summon temporary **`@Experts`** inline for focused code review, architecture audits, and research.
- **Zero-Config Cross-Network Mesh** — Pair your phone with your Mac/Desktop Host once on LAN, then roam seamlessly onto 5G or remote Wi-Fi via built-in **Tailcat (WireGuard + DERP)** P2P direct tunneling and zero-knowledge **AES-256-GCM E2EE Relay** fallback — zero port forwarding, zero central account server.
- **Defense-in-Depth Permissions & Sandboxing** — Strict 3-tier permission profiles (`cautious` | `workspace_auto` | `allow_all`), per-action approval gates (`Allow Once` / `Allow for Session` / `Deny`), OS sandboxing (macOS Seatbelt & process-group isolation), SSRF-safe web fetch, 24 KiB tool spill budgets, and an encrypted local credential vault.

---

## Benchmark — Harness Leaderboard (Lite)

Nola's single-binary Rust agent harness (`nola run --json --atif-trajectory`) is independently evaluated on Hugging Face's [**Harness Leaderboard (Lite)**](https://huggingface.co/spaces/harness-hub/harness-leaderboard?page=lite), which holds model weights and reasoning effort fixed across **137 real engineering tasks (411 trials)** spanning **Terminal-Bench 2.1** (87 tasks) and **DeepSWE v1.1** (50 tasks) under offline network isolation (`network_policy: deny`). Full source audit and ATIF-v1.7 trajectories are published on [**Harness Lens (`nola`)**](https://harness-hub-harness-lens.hf.space/#/h/nola).

- **#3 Overall (`66.9%`, 95% CI `62.0%–72.1%`)** — statistically **tied in the #1 top tier** across 30 evaluated coding-agent harnesses, level with the next harnesses on the same task subset (**OpenCode** `66.8%`, **Oppi** `66.0%`, **Grok Build** `65.3%`): the differences are well within the confidence interval.
- **80.0% (`40/50`) on DeepSWE v1.1** and **77.4% overall** when paired with `DeepSeek-V4.1-Flash (low)` at **$0.051 / trial**.

| Evaluation Slice (Fixed Open-Weight Models · 137 Tasks) | Terminal-Bench 2.1 (87) | DeepSWE v1.1 (50) | Overall Pass Rate | Notes |
| --- | :---: | :---: | :---: | --- |
| **Nola — Overall (3-Model Aggregate, 411 Trials)** | **67.8%** | **66.0%** | **66.9%** | **Rank #3 · Top-Tier Group** ([Live Board](https://huggingface.co/spaces/harness-hub/harness-leaderboard?page=lite)) |
| ↳ `DeepSeek-V4.1-Flash` (`low` effort) | 74.7% (`65/87`) | **80.0%** (`40/50`) | **77.4%** | $0.051 avg cost / trial |
| ↳ `GLM-5.3-Flash` (`low` effort) | 66.7% (`58/87`) | 64.0% (`32/50`) | **65.3%** | $0.079 avg cost / trial |
| ↳ `Inkling 2 Mini` (`max` effort) | 62.1% (`54/87`) | 54.0% (`27/50`) | **58.0%** | Native ATIF-v1.7 trajectory output |
| *Reference on same subset*: **OpenCode** | 64.5% | 69.1% | 66.8% | Rank #4 |
| *Reference on same subset*: **Oppi** (Hugging Face) | 69.3% | 62.7% | 66.0% | Rank #5 |
| *Reference on same subset*: **Grok Build** | 65.4% | 65.1% | 65.3% | Rank #7 |

---

## Flagship Features in Action

> Every showcase below is a delta-compressed **1280×800 HD GIF** recorded live against a real `nola` Host and client runtime — instant inline playback on GitHub with lightweight bandwidth usage.

### 1. Workspace Reasoning, Live Mermaid Diagrams & Inspectable Tool Traces

Nola inspects real workspace files under an authoritative Rust policy, streams Markdown smoothly without fighting your reading scroll, renders interactive **Mermaid diagrams**, structured tables, and syntax-highlighted code blocks, and keeps every tool call auditable.

<p align="center">
  <img src="docs/demos/flagship-1-workspace-reasoning.gif" alt="Nola workspace reasoning with live read_file tool trace, Mermaid diagram, table, and Rust code block" width="100%" />
</p>

### 2. Unified Model Hub, On-Device MLX/llama.cpp & 10 External Coding CLI Agents

Switch seamlessly between **18+ API providers**, hardware-matched **Local Models** (Apple Silicon MLX & llama.cpp), and **10 External Coding CLI Agents** (`Codex`, `Claude Code`, `Antigravity CLI`, `OpenCode`, `DeepSeek Harness`, `Cursor Agent`, `Kimi Code`, `Qwen Code`, `GitHub Copilot CLI`, `Goose`) — complete with live interactive PTY takeover and `nola mcp-serve` passthrough so external CLIs inherit Nola's MCP servers, browser, and native desktop tools.

<p align="center">
  <img src="docs/demos/flagship-2-models-and-external-agents.gif" alt="Nola Model Center showing API models, local llama.cpp/MLX models, and 10 external coding CLI agents" width="100%" />
</p>

### 3. Persistent Bots (`soul.md` / `memory.md` / `agents.md`) & Ephemeral `@Experts`

**Bots** are durable, long-lived teammates with their own isolated workspace (`soul.md`, `memory.md`, `agents.md`), custom avatar, model binding, and explicit **Mobile Host Access** toggle. **`@Experts`** are ephemeral specialists you invoke inline in any conversation for targeted review without polluting long-term memory.

<p align="center">
  <img src="docs/demos/flagship-3-bots-and-experts.gif" alt="Nola Bot Studio editing soul.md and memory.md, chatting with Bot identity, and invoking @Experts inline" width="100%" />
</p>

### 4. Cross-Device Host Pairing, Tailcat P2P & Native Mobile Experience

Use your phone to send instructions to Nola on your computer. The computer runs the task with its own models, tools, and workspace permissions. On the Mac, open **Connections → Allow control of this Mac** to start sharing. To send instructions from your Mac to a different computer, choose **Control another device**.

<p align="center">
  <img src="docs/demos/flagship-4-cross-device-mobile.gif" alt="Nola cross-device experience from desktop Host to OLED Dark and Light native mobile screens" width="100%" />
  <br />
  <sub>🖥️ <a href="docs/demos/mac-host.gif">Mac Host Sharing GIF</a></sub>
</p>

### 5. Skills, MCP, Scoped Toolsets, Automations & Browser/Desktop Control

Install **Skills** directly from GitHub, connect **MCP** servers (stdio / HTTP / SSE with OAuth 2.1 / PKCE), constrain capabilities with **Custom Toolsets**, schedule recurring **Automations** & IM channels (Telegram / Feishu / WeChat), and automate both headless/logged-in Chrome tabs and native macOS/Windows desktops.

<p align="center">
  <img src="docs/demos/flagship-5-a2ui-skills-automations.gif" alt="Nola Skills, MCP, Scoped Toolsets, Automations, and 9-locale Settings" width="100%" />
  <br />
  <sub>🌐 <a href="docs/demos/browser.gif">Browser Automation GIF</a> · 🖱️ <a href="docs/demos/desktop.gif">Desktop Control GIF</a></sub>
</p>

---

## Capability Matrix

| Category | Capabilities |
| --- | --- |
| **LLM Providers** | 18+ presets (OpenAI Responses & Chat, Anthropic, Google Gemini, Sign in with ChatGPT, DeepSeek, OpenRouter, xAI, Mistral, Groq, Together, Fireworks, Moonshot, Zhipu, MiniMax, Qwen, SiliconFlow, Ollama, vLLM, LM Studio, custom OpenAI-compatible) + pre-save model discovery |
| **Local On-Device Inference** | Native Apple Silicon **MLX** & cross-platform **llama.cpp** (CPU / Metal / Vulkan / CUDA) with hardware-matched 128K recommendations |
| **External Coding CLI Agents** | **Codex**, **Claude Code**, **Antigravity CLI**, **OpenCode**, **DeepSeek Harness**, **Cursor Agent**, **Kimi Code**, **Qwen Code**, **GitHub Copilot CLI**, **Goose** — isolated execution, live PTY takeover, and `nola mcp-serve` tool bridge |
| **Workspace & Code Tools** | Atomic file mutation pipeline, ripgrep/glob search, **LSP pool**, OS-sandboxed shell/PTY, Git review & linked worktrees, QuickJS code mode, binary readers (PDF / Office / Audio), 24 KiB `OutputStore` |
| **Browser & Desktop Control** | Managed CDP Chromium + **Nola Native Browser Bridge** extension for logged-in Chrome tabs; native macOS & Windows `computer` control; macOS Calendar, Reminders & Notes integration |
| **Bots, Experts & Ecosystem** | Persistent **Bots** (`soul.md` / `memory.md` / `agents.md`, mobile access), ephemeral **`@Experts`** & Rooms, **A2UI (`nola-ui`)** interactive surfaces, GitHub **Skills**, **MCP** (stdio/HTTP/SSE + OAuth 2.1), **Toolsets**, Pi/DSH **Plugins** |
| **Automations & Channels** | Cron/one-shot **Automations**, background **Goals/SOPs**, heterogeneous multi-machine **Worker** dispatch, **Telegram / Feishu / WeChat** messaging bridges with 6-digit sender pairing |
| **Clients & Localization** | Native **macOS** (SwiftUI/AppKit), **iOS/iPadOS** (SwiftUI), **Android** (Kotlin/Compose), **Windows** (Tauri 2), **Web** (Svelte 5), **Linux CLI & TUI** — all localized in **9 languages** |

---

## Quick Start

### 1. Install Prebuilt Packages

**Homebrew (macOS Apple Silicon / Intel & Linux)**

```sh
brew tap stuartofmine/nola https://github.com/stuartofmine/Nola.git
brew install stuartofmine/nola/nola          # CLI, TUI & Web Host
brew install --cask stuartofmine/nola/nola   # Native macOS desktop app
```

**npm (macOS & Linux)** — official package name is `nola-cli`:

```sh
npm install -g nola-cli   # installs the `nola` command
npx nola-cli              # or run directly without global install
```

**Native Installers (macOS, Windows, Android, Static Linux `musl`)**

Download signed installers and archives from [GitHub Releases](https://github.com/stuartofmine/Nola/releases).

### 2. Your First Conversation (GUI & Web)

1. Launch the native app (or run `nola web --host 127.0.0.1 --port 5001` and open `http://127.0.0.1:5001`).
2. Open **Models** → add an API connection (choose from 18 presets), download a **Local Model**, or enable any installed **External Coding Agent**.
3. Start a new chat under **Cautious** or **Workspace Auto** permissions, and try:
   > *"Inspect this workspace and map out its architecture in a Mermaid diagram."*
4. Expand any tool card to inspect exact file paths, arguments, and results. Try creating a persistent **Bot** in **Bots**, or type `@` in the composer to summon an ephemeral **`@Expert`**.

### 3. CLI, TUI & Declarative Config

```sh
# Initialize and validate declarative configuration (~/.nola/config.jsonc or project .nola/config.jsonc)
nola config init
nola config check
nola config apply

# Start an interactive terminal session in the current project (or resume the latest)
nola
nola --resume

# Launch the local Web Host
nola web --host 127.0.0.1 --port 5001

# Manage messaging channels
nola channel list
nola channel approve telegram_local 012345
```

To add a Skill from GitHub, ask Nola in a chat, open the Skills page of an app, or use `/skills install <owner>/<repo>` in the terminal.

Inside the composer (CLI, Desktop, Web, and Mobile), use slash commands such as `/help`, `/model`, `/allow`, `/plan`, `/goal`, `/compact`, and `/edit`.

### 4. Pair Your Phone & Connect Logged-in Chrome

- **Connect a phone to a computer.** On the Mac, choose **Connections → Allow control of this Mac → Phone or tablet** and create an invitation. Once the encrypted relay connects, scan the QR code in Nola on your phone. Check that both invitation IDs match before you connect. On the same trusted network you can also copy the connection setup. See the [phone pairing guide](docs/guide/README.en.md#connect-a-phone-to-a-computer).
- **Logged-in Chrome Tabs**: Install [Nola Native Browser Bridge](https://chromewebstore.google.com/detail/jehlokkgfkkahdepoanebeonapkdbbic) in Chrome. For source checkouts on macOS/Linux, register the native messaging host once:
  ```sh
  bash apps/web/native_browser/install_host.sh --extension-id jehlokkgfkkahdepoanebeonapkdbbic --server-url http://127.0.0.1:5001
  ```

---

## Architecture

Nola enforces a **Single Source of Truth** in Rust (`v2` 8-crate workspace, SQLite `user_version = 2`). Clients render canonical Rust projections and never duplicate agent state machines or permission logic.

```mermaid
flowchart TB
  subgraph Clients["Native & Web Clients (9 Locales)"]
    Mac["macOS (SwiftUI / AppKit)"]
    iOS["iOS / iPadOS (SwiftUI)"]
    Android["Android (Jetpack Compose)"]
    Win["Windows (Tauri 2 + WebView2)"]
    Web["Web (Svelte 5) & CLI / TUI"]
  end

  subgraph Transports["4 Lockstep Transports + Hybrid Mesh"]
    HTTP["HTTP / SSE & WebSocket"]
    RPC["Daemon JSON-RPC"]
    FFI["C ABI Staticlib (Apple) & JNI (Android)"]
    Mesh["Tailcat (WireGuard+DERP) + E2EE Relay"]
  end

  subgraph Core["Unified 8-Crate Rust Core (nola-app)"]
    Engine["nola-engine (Agent Loop, Runtime, Policy, Planning)"]
    Tools["nola-tools (Sandbox, Shell/PTY, LSP, CDP Browser, Desktop)"]
    Modules["nola-modules (Bots, Memory, Skills, Goals, Automations, A2UI)"]
    LLM["nola-llm & nola-mcp (18+ Providers, Local, MCP OAuth 2.1)"]
    Store["nola-store (SQLite WAL+FTS5 v2, Encrypted Vault)"]
  end

  subgraph External["External Ecosystem"]
    ExtCLI["10 External CLI Agents via nola mcp-serve & PTY"]
    Workers["Heterogeneous Verify Workers (macOS / Linux / Win)"]
  end

  Clients --> Transports --> Core
  Core <--> External
```

<details>
<summary><strong>Repository Directory Layout</strong></summary>

```text
.
├── crates/                 # Unified 8-crate Rust workspace (2.0.0 baseline)
│   ├── nola-types/         # Domain models, ReplyAttribution, strict PermissionProfile
│   ├── nola-store/         # SQLite WAL + FTS5 (user_version = 2), encrypted vault
│   ├── nola-llm/           # Multi-provider LLM client (OpenAI, Anthropic, Gemini, ChatGPT)
│   ├── nola-tools/         # File pipeline, sandboxed shell/PTY, LSP, CDP browser, desktop
│   ├── nola-mcp/           # MCP client manager (stdio/HTTP/SSE, OAuth 2.1/PKCE)
│   ├── nola-engine/        # Agent loop, ConversationRuntime, InteractionHub, policy, compaction
│   ├── nola-modules/       # Bots, memory, skills, goals, rooms, automations, A2UI, updater
│   └── nola-app/           # Unified `nola` binary (CLI/TUI/Web/Daemon) + C ABI / JNI FFI
├── apps/
│   ├── macos/              # Native SwiftUI / AppKit macOS app
│   ├── ios/                # Native SwiftUI iOS / iPadOS app
│   ├── android/            # Native Kotlin / Jetpack Compose Android app
│   ├── windows/            # Tauri 2 Windows desktop shell
│   └── web/                # Svelte 5 frontend + Chrome Native Browser Bridge extension
├── shared/                 # Shared Apple Swift layers, C ABI headers, MLX runtime, design tokens
├── docs/                   # Architecture, design specs, platform guides, RFCs, i18n READMEs
├── scripts/                # Cross-platform build, contract check, and real-environment E2E scripts
└── release/                # Release feeds, manifests, and signing documentation
```

</details>

---

## Building from Source

### Prerequisites

| Target | Required Toolchain |
| --- | --- |
| **CLI, TUI & Web Host** | Stable **Rust** (`rustup`), **Node.js ≥ 24** (`npm`), Git |
| **Static Linux `musl`** | **Docker** (Alpine 3.20 builder) + Node.js ≥ 24 |
| **macOS & iOS / iPadOS** | macOS with **Xcode 16+**, Rust Apple targets (`aarch64-apple-darwin`, `aarch64-apple-ios`, `aarch64-apple-ios-sim`) |
| **Android** | **JDK 21**, **Android SDK & NDK**, `cargo-ndk`, Rust Android targets (`aarch64-linux-android`, `x86_64-linux-android`) |
| **Windows (Tauri 2)** | Windows 10/11, **Rust MSVC**, **Visual Studio C++ Build Tools**, **CMake**, **Node.js ≥ 24**, WebView2 |

### 1. Build CLI, TUI & Web Host (macOS / Linux / Windows)

```sh
git clone https://github.com/stuartofmine/Nola.git
cd Nola

# Build the Svelte 5 Web UI bundle into apps/web/app/static/ui
npm --prefix apps/web/frontend ci
npm --prefix apps/web/frontend run build

# Build the unified `nola` binary
cargo build --locked --release -p nola-app --bin nola

# Run the Web Host locally
./target/release/nola web --host 127.0.0.1 --port 5001 --web-root "$PWD/apps/web"
```

### 2. Build Static Linux `musl` Binary (Zero-Dependency)

```sh
./scripts/build_linux_musl_release.sh --arch x86_64   # or --arch aarch64
```

### 3. Build macOS Native App (`NolaMac`)

```sh
# Install Rust macOS target if needed
rustup target add aarch64-apple-darwin

# Build the Rust Core static library & open apple/Nola.xcodeproj in Xcode
./scripts/build_apple_core.sh

# Or build & test from CLI (always use `-configuration Test` for unsigned test runs)
xcodebuild build-for-testing \
  -project apple/Nola.xcodeproj -scheme NolaMac -configuration Test \
  -destination 'platform=macOS,arch=arm64' ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO
```

### 4. Build iOS / iPadOS Native App (`Nola`)

```sh
rustup target add aarch64-apple-ios aarch64-apple-ios-sim

xcodebuild build \
  -project apple/Nola.xcodeproj -scheme Nola \
  -destination 'generic/platform=iOS Simulator' ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO
```

### 5. Build Android Native App

```sh
rustup target add aarch64-linux-android x86_64-linux-android

# Build Rust JNI static libraries & assemble the debug APK
./scripts/build_android_core.sh apps/android/app/src/main/cpp/prebuilt
cd apps/android && ./gradlew assembleDebug
```

### 6. Build Windows Desktop App (Tauri 2)

```powershell
cd apps/windows
npm ci
npm run dist:x64           # CPU build (also supports dist:x64:vulkan, dist:x64:cuda, dist:arm64)
```

### 7. Contract Checks & Real-Environment E2E Verification

Nola verifies all behavior through real-environment E2E suites (real `nola` binary, real SQLite, real Chrome CDP, real compilers):

```sh
# Verify 4-transport command contract, source layout, and documentation links
python3 scripts/generate_command_contract.py --check
python3 scripts/check_source_layout.py
python3 scripts/check_docs.py

# Run Rust Core real-runtime E2E (always redirect stdin from /dev/null)
cargo test --locked -p nola-app --test real_runtime_e2e < /dev/null

# Run real Chrome CDP Web E2E
node --test apps/web/tests/real_browser_e2e.mjs

# Run full 5-platform real E2E suite
./scripts/run_real_e2e_suite.sh
```

---

## Contributing

Because Nola spans a shared Rust core alongside CLI, Web, Windows, macOS, iOS, and Android clients, thoroughly reviewing, cross-platform testing, and maintaining external Pull Requests requires more bandwidth than we can dedicate right now. To keep full focus on product engineering and multi-platform reliability, **Nola is open source, but does not currently accept external code contributions (Pull Requests)**—only commits from the author are merged at this stage.

Bug reports, feature requests, and real-world feedback via GitHub Issues are always welcome, and you are free to fork and customize the project under the [AGPL-3.0-only license](LICENSE). See [CONTRIBUTING.md](CONTRIBUTING.md) for details.

---

## Thanks

Nola's structured patch parsing and its detection of dangerous commands are adapted from [OpenAI Codex](https://github.com/openai/codex) (Apache-2.0). The `soul.md` / `agents.md` / `memory.md` files of a Bot follow the convention of [OpenClaw](https://github.com/openclaw/openclaw). The public source of [OpenCode](https://github.com/anomalyco/opencode) and [pi](https://github.com/earendil-works/pi) was a reference while designing Nola. Thank you to all of these projects. Code from other projects is listed in [THIRD_PARTY_NOTICES.md](LICENSES/THIRD_PARTY_NOTICES.md).

---

## Documentation & Compatibility

- [User Guide (English)](docs/guide/README.en.md) · [使用指南（简体中文）](docs/guide/README.md)
- [Architecture Overview](docs/architecture/README.en.md) · [RFC-001 Heterogeneous Runtime](docs/rfc-001-heterogeneous-verify-runtime.md) · [RFC-002 Distributed E2EE Relay](docs/rfc-002-distributed-relay-hybrid-transport.md)
- [Platform Guides](docs/platforms/README.md) · [Design System](docs/design/README.md) · [Validation Scope](docs/quality/VALIDATION_SCOPE.md) · [Releases](release/README.md)
- [Contributing](CONTRIBUTING.md) · [Security Policy](SECURITY.md) · [AGPL-3.0-only License](LICENSE) · [License scope and exceptions](LICENSING.md)

> **Compatibility Baseline (`2.0.0`)**: Nola's supported baseline is the 8-crate Rust workspace, unified `nola` binary, and SQLite `user_version = 2`. Application release numbers evolve independently. Nola explicitly rejects unknown or legacy v1 database formats and never silently deletes or rewrites user data. See [VERSION_COMPATIBILITY.en.md](docs/architecture/总体设计/VERSION_COMPATIBILITY.en.md).
