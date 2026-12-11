# Nola

A local-first personal AI assistant for macOS, iOS, Android, Windows, the Web and the terminal.

[中文](README.zh-CN.md) · [Source](https://github.com/stuartofmine/Nola) · [Downloads](https://github.com/stuartofmine/Nola/releases) · [Chrome Extension](https://chromewebstore.google.com/detail/jehlokkgfkkahdepoanebeonapkdbbic) · [Documentation](docs/README.md)

## What it does

Nola combines conversations, model connections, local workspaces, tool execution, memory, multi-agent orchestration, and a noise-free notification/activity center. Clients share one authoritative Rust Core; each platform owns its native interface, permissions, and lifecycle. Model inference uses the connections configured by the user, and all 9 supported languages (`zh-Hans`, `zh-Hant`, `en`, `ja`, `ko`, `de`, `es`, `fr`, `ru`) are localized end-to-end.

The CLI can expose its local Host through an authenticated HTTP service for the Web client and remote clients.

### External Agents, Models & Account Sign-in

- **External Agents**: Use **Codex**, **Claude Code**, **Antigravity**, and **OpenCode** installed on your desktop directly inside Nola, with automatic discovery, live quota status, model & reasoning-effort selection, and install hints.
- **Unified Runtime Picker**: Switch between Nola and external agents, choose models, and adjust reasoning effort from a single compact control in the chat composer across desktop and mobile.
- **Official Account Sign-in**: Supports **Sign in with ChatGPT** (local-only subscription usage) and **Antigravity** via their official protocols, alongside standard API keys and local models.

### Experts, Orchestration & Notifications

- **Experts & Multi-Agent Workflows**: Seven built-in starting roles (code writing, code review, testing, personal assistance, visual art, presentations, and academic writing) with independent models, tools, and optional external executors, plus isolated worktree review and merge. Use `@` in chat composers to mention experts. See [expert interaction design](docs/design/shared/MULTI_AGENT_NAVIGATION.md) and [expert configuration and mentions](docs/design/shared/EXPERT_MENTIONS.md).
- **Focused Notifications & Activity**: Actionable notifications and multi-agent results in one view across desktop and mobile, filtering out passive noise such as health stats or holidays. See [notification system redesign](docs/design/shared/NOTIFICATION_SYSTEM_REDESIGN.md).

## Downloads

Choose an installer or archive from the [GitHub Releases](https://github.com/stuartofmine/Nola/releases). The release page lists the available platforms, signing status and checksums. To let Nola operate your active Chrome tabs directly, install the official [Nola Native Browser Bridge](https://chromewebstore.google.com/detail/jehlokkgfkkahdepoanebeonapkdbbic) extension from the Chrome Web Store.

For the Linux CLI and Web client, extract the complete archive and run the following commands from its directory.

```sh
./nola --version
./nola --help
./nola web --host 127.0.0.1 --port 5001
```

Configure a model connection and select a declared model before starting a conversation. Credentials belong in local configuration or the platform credential store, never in source control.

## Architecture

[Architecture guide](docs/architecture/README.en.md) · [中文架构指南](docs/architecture/README.md)

| Component | Implementation | Responsibility |
| --- | --- | --- |
| macOS · `apps/macos/` | SwiftUI / AppKit | Native desktop client and platform Host integration |
| iOS · `apps/ios/` | SwiftUI | Mobile client and iOS capabilities |
| Android · `apps/android/` | Kotlin / Compose | Mobile client, JNI integration and Android capabilities |
| Windows · `apps/windows/` | Tauri 2 / WebView2 / Svelte | Desktop client and owned local Host integration |
| Web · `apps/web/frontend/` | Svelte / TypeScript | Browser interface served by the Rust Host |
| Unified Rust Workspace · `crates/` | 8 Rust crates (`nola-types`, `nola-store`, `nola-llm`, `nola-tools`, `nola-mcp`, `nola-engine`, `nola-modules`, `nola-app`) | Single `nola` binary (CLI, TUI, local HTTP/Web Host, background daemon) and C ABI / JNI FFI core library |
| Shared Apple code · `shared/apple/` | Swift | Shared presentation and protocol code |

Native clients have their own UI; the macOS client is not a CLI wrapper. The unified `nola` Host binary and embedded mobile FFI library compile from the same `crates/` workspace and share the same SQLite WAL store, agent engine, and tool/module contracts. Remote Host access requires authentication and explicit authorization.

See [source layout](docs/engineering/SOURCE_LAYOUT.md) for platform roots, shared modules and test locations.

## Build and run from source

Use stable Rust and Node.js 24 or newer. Apple clients require Xcode. Android builds additionally require JDK 21, Android SDK/NDK, Rust Android targets and `cargo-ndk`. Windows builds require the native Windows toolchain.

Windows x64: run npm run dist:x64 from apps/windows for the CPU installer, or npm run dist:x64:cuda for the NVIDIA CUDA installer. The CUDA package ships the pinned llama.cpp runtime and DLLs; users need a compatible NVIDIA driver, not a separate CUDA Toolkit. On the computer running Nola, open Models → API Models → Account and client integrations → ChatGPT to authorize eligible ChatGPT plan usage. This is separate from OpenAI API keys and Codex sign-in. The subscription route is local-only and is not exported through the model gateway.

From the repository root:

```sh
npm --prefix apps/web/frontend ci
npm --prefix apps/web/frontend run build
cargo build --locked -p nola-app --bin nola
./target/debug/nola --help
./target/debug/nola web --host 127.0.0.1 --port 5001 --web-root "$PWD/apps/web"
```

The same local build/start sequence is available as `./dev.sh`; `WEB_HOST` and `WEB_PORT` configure the listener.

For model configuration, use the Web/native settings or run `nola config` to inspect file sources and the saved Host default. Save your changes and start Nola. Startup validates the catalog and applies its connections, models and default together. If validation fails, Nola reports the file and keeps the saved catalog. `llm.default_model` must name a connection and model declared in the same configuration.

In the interactive CLI, `Ctrl+V` attaches a clipboard image; an absolute image path can also be pasted. Image analysis requires declared image-input support. After a permission denial, `/allow` opens conversation permissions. Explicit configuration denials and operating-system permissions must be changed at their source; request a retry afterward.

## Mobile data and diagnostics

- **Personal data:** On iOS, use Settings → Privacy & Data → Export Data to share JSON. On Android, use Settings → Privacy → Export readable archive to share a ZIP with Markdown transcripts. Personal exports contain user data and are not restorable device backups.
- **Diagnostics:** Open Diagnostic Logs under Settings → About & Diagnostics on iOS or Settings → About on Android. Choose Error, Warning (default), Info, or temporary Debug. Debug reverts to the saved level after 30 minutes or an app-process restart. The setting affects new client diagnostics, not Rust Core or remote hosts.
- **Sharing:** Reproduce the issue, refresh and review the preview, then use the system share sheet to save or send it as a text file. This does not attach the personal export or upload anything automatically.

## Tests

Run checks for the area being changed:

```sh
cargo test --locked --workspace --lib
npm --prefix apps/web/frontend run check
npm --prefix apps/web/frontend test
./scripts/test_mac_layers.sh contracts
./scripts/run_client_tests.sh
(cd apps/android && ./gradlew test)
```

Apple test runners use isolated Test outputs. macOS Debug builds must retain their configured signing identity. Android instrumentation tests require a running emulator or explicitly selected device. Contract tests do not constitute real-model or cross-platform installation acceptance; consult the validation record (local working notes, not distributed with the repository) for results and known gaps.

## Design and validation

[Shared UI & interaction design](docs/design/README.md) · [Remote Host and client validation](docs/quality/VALIDATION_SCOPE.md)

Prototype replays, native UI checks, and real-model execution have separate scopes. A platform shown in the prototype does not assert that every native workflow has been implemented or tested.

## Versions and compatibility

**Nola 2.0.0** establishes the lean 8-crate Rust architecture, unified `nola` binary, and SQLite WAL schema (`user_version = 2`) as the new supported baseline. Legacy v1 databases are explicitly rejected without silently deleting or rewriting user data. Application version/build numbers are separate from contract versions; external standards retain their own version identifiers.

Subsequent releases must preserve published interfaces and stored data, with explicit negotiation for protocol changes and tested, recoverable migrations for data changes. Unsupported formats are rejected without automatically deleting or rebuilding user data. See the [compatibility policy](docs/architecture/总体设计/VERSION_COMPATIBILITY.en.md).

## Updates and releases

Source and signed update metadata are hosted on GitHub; complete packages are distributed through GitHub Releases. Clients verify the Ed25519 signature, platform, data format, package length and SHA-256. Update checks and installation handoff are explicit user actions. Signed metadata is renewed weekly by GitHub Actions.

See [release instructions](release/README.md). Do not commit credentials, signing material, databases, logs or generated build artifacts.

## Contributing

[Contributing](CONTRIBUTING.md) · [Security](SECURITY.md)

Licensed under [Apache-2.0](LICENSE).
