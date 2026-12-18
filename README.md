# Nola

**A personal AI assistant that runs on your devices.** Chat directly from your phone, or connect to a Mac at home to read project files, work through a website, or inspect a desktop app. You choose the model, the machine that does the work, and what it can access.

[简体中文](README.zh-CN.md) · [Download](https://github.com/stuartofmine/Nola/releases) · [User guide](docs/guide/README.en.md) · [Architecture](docs/architecture/README.en.md) · [Documentation](docs/README.md)

## Install

**Homebrew (macOS Apple Silicon & Linux)**

```sh
brew tap stuartofmine/nola https://github.com/stuartofmine/Nola.git
brew install stuartofmine/nola/nola          # CLI, TUI and Web host
brew install --cask stuartofmine/nola/nola   # macOS desktop app
```

**npm (macOS, Linux & Windows)** — the official package name is `nola-cli` (not `nola`):

```sh
npm install -g nola-cli   # installs the `nola` command
npx nola-cli              # or run directly without global install
```

Native installers for macOS, Windows and Android are also available on [GitHub Releases](https://github.com/stuartofmine/Nola/releases).

## Start a conversation

1. Choose the package for your system and processor. The Mac app runs independently. A phone with a direct model connection can work without a desktop.
2. In **Models**, add a connection with the endpoint, model ID and credentials your provider requires. Choose a model that supports tool calls for the examples below.
3. Start a chat, choose the model and keep **Cautious** permissions. Try “List the document names in this workspace. Don't open them.” Expand the execution history to see what ran.

## See Nola in action

### Workspace reasoning with live diagrams & tool traces

> Read `architecture.md` and map out how Nola connects devices, tools, and coding agents.

Nola reads workspace files under an authoritative Rust permission policy, renders interactive Mermaid diagrams and structured tables with unified system typography, and keeps every tool call inspectable.

![Nola workspace chat rendering a live Mermaid architecture diagram and structured comparison table](docs/demos/hero-workspace.png)

### Unified Model & External Coding Agent Hub

Switch seamlessly between **Local models** (llama.cpp / MLX), **API providers** (OpenAI, Anthropic, Gemini, ChatGPT), and installed **External Agents** (**Codex**, **Claude Code**, **Antigravity**, **OpenCode**) — all orchestrated from one interface with isolated workspaces and per-action approvals.

![Nola Models hub showing active Codex, Claude Code, Antigravity and OpenCode external coding agents](docs/demos/model-hub.png)

### Experts, Skills, MCP & Plugins

Delegate tasks with `@Experts`, scope tools with custom **Toolsets**, connect **MCP** servers, or install **Skills & Plugins** directly from GitHub.

![Nola Experts and Skills hub with built-in workflows, MCP, toolsets and plugins](docs/demos/capabilities-hub.png)

### Unified Appearance, Reading Font & Cross-Device Control

Customize **Appearance** (System / Light / Dark), **Reading font** (System / Serif / Monospace), **9 languages**, and notification anti-spam policies across macOS, iOS, Android, and Web.

![Nola dark mode Settings showing Appearance, unified Reading font and notification policies](docs/demos/settings-dark.png)

## What runs where

Enable **Share this Mac** in **Settings → Connection** to turn your Mac into a personal Nola Host. Built-in **Tailcat** (WireGuard + DERP) remote tunneling is enabled automatically when bundled — pair your phone on LAN once, then roam onto 5G or remote Wi-Fi with automatic off-LAN tunnel renewal and zero port forwarding. For details, see [phone pairing](docs/guide/README.en.md#connect-a-phone-to-a-computer).

| Client | Runtime |
| --- | --- |
| macOS | Native SwiftUI and AppKit app with a bundled Rust runtime. Work locally or enable **Share this Mac**. |
| iPhone, iPad and Android | SwiftUI on Apple devices and Kotlin / Compose on Android. The apps embed the Rust core through C ABI or JNI. Connect directly to a model or select a paired Host. Device data requires permission on the phone. |
| Windows | Tauri 2 starts a local Host and loads the bundled Svelte interface in WebView2. |
| Web | The Host serves the interface. Workspace files and commands live on the Host machine. |
| Linux and terminal | One `nola` binary provides CLI, TUI, Web serving and background services. |

**Following a remote request.** Your phone sends the task to the selected Host. The Host loads the conversation and workspace, calls the model, checks proposed tools and asks for approval when needed. Tool results return to the model while the client displays progress. Clients can recover the conversation from a Rust runtime snapshot. Each installation has its own database. Connecting to a Host gives you access to the data it manages.

With a remote model, relevant messages, file excerpts and screenshots may go to the provider. Limit workspace and data source access to what the task needs. Keep Host credentials private.

## More ways to work

- **Choose the executor.** Use a configured API or local model. Supported desktops can also run installed, authenticated Codex, Claude Code, Antigravity and OpenCode clients.
- **Delegate a review.** Mention an expert with `@` in the composer. Toolsets narrow the available tools. The permission policy still applies to each call.
- **Connect your information.** Use memory, data sources, skills and MCP services. Schedule recurring work with automations and check Activity for results and pending decisions.

## Run the Web client

Extract the complete Linux archive. From the extracted directory, run the following command and open [Nola on localhost](http://127.0.0.1:5001).

```sh
./nola web --host 127.0.0.1 --port 5001
```

To build from source, install stable Rust and Node.js 24 or later. Run these commands at the repository root.

```sh
npm --prefix apps/web/frontend ci
npm --prefix apps/web/frontend run build
cargo build --locked -p nola-app --bin nola
./target/debug/nola web --host 127.0.0.1 --port 5001 --web-root "$PWD/apps/web"
```

[Platform guides](docs/platforms/README.md) · [Design](docs/design/README.md) · [Validation](docs/quality/VALIDATION_SCOPE.md) · [Releases](release/README.md) · [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md) · [Apache-2.0](LICENSE)

The [2.0.0 compatibility baseline](docs/architecture/总体设计/VERSION_COMPATIBILITY.en.md) defines the eight-crate Rust workspace, unified binary and SQLite format 2. Application releases are numbered independently. Nola refuses legacy v1 and unknown formats and preserves the original files.
