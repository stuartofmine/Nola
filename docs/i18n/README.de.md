<div align="center">

<img src="../demos/nola-app-icon.png" alt="Nola App-Symbol" width="84" height="84" />

# Nola

**Local-First Persönlicher KI-Assistent & Multi-Agent-Engineering-Laufzeit**
*Ein einziger autoritativer Rust-Kern für natives macOS, iOS, Android, Windows, Linux, Web, CLI & TUI.*

<p>
  <a href="https://huggingface.co/spaces/harness-hub/harness-leaderboard?page=lite"><img src="https://img.shields.io/badge/Harness%20Leaderboard%20Lite-%233%20%C2%B7%2066.9%25%20(Top%20Tier)-FFD21E?logo=huggingface&logoColor=000&labelColor=111827" alt="Harness Leaderboard Lite #3 · 66.9%" /></a>
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/License-AGPL--3.0--only-blue.svg" alt="AGPL-3.0-only Lizenz" /></a>
  <a href="https://github.com/stuartofmine/Nola/releases"><img src="https://img.shields.io/github/v/release/stuartofmine/Nola?display_name=tag&label=Release" alt="Aktuelle Version" /></a>
  <img src="https://img.shields.io/badge/Core-Rust%208--Crate%20v2-orange?logo=rust" alt="Rust 8-Crate v2 Core" />
  <img src="https://img.shields.io/badge/Storage-SQLite%20WAL%20%2B%20FTS5-0f766e?logo=sqlite" alt="SQLite WAL + FTS5" />
  <img src="https://img.shields.io/badge/Platforms-macOS%20%7C%20iOS%20%7C%20Android%20%7C%20Win%20%7C%20Linux%20%7C%20Web-111827" alt="Alle Plattformen" />
  <img src="https://img.shields.io/badge/i18n-9%20Sprachen-6366f1" alt="9 Sprachen" />
</p>

<p>
  <a href="../../README.md">English</a> ·
  <a href="../../README.zh-CN.md">简体中文</a> ·
  <a href="README.zh-TW.md">繁體中文</a> ·
  <a href="README.ja.md">日本語</a> ·
  <a href="README.ko.md">한국어</a> ·
  <strong>Deutsch</strong> ·
  <a href="README.es.md">Español</a> ·
  <a href="README.fr.md">Français</a> ·
  <a href="README.ru.md">Русский</a>
</p>

<p>
  <a href="#benchmark--harness-leaderboard-lite">Benchmark</a> ·
  <a href="#flaggschiff-funktionen-in-aktion">Demos (HD-GIF)</a> ·
  <a href="#funktionsmatrix">Funktionen</a> ·
  <a href="#schnellstart">Schnellstart</a> ·
  <a href="#aus-dem-quellcode-bauen">Build-Anleitung</a> ·
  <a href="#architektur">Architektur</a> ·
  <a href="../README.md">Dokumentation</a>
</p>

</div>

---

## Warum Nola?

Cloud-Chat-Apps können nicht sicher auf lokale Repositories oder den Desktop zugreifen, während Terminal-Agenten auf eine einzelne Maschine beschränkt sind. **Nola vereint beide Welten in einem einzigen Local-First-Rust-Kern:**

- **Ein autoritativer Rust-Kern (`v2`, 8 Crates)** — Konversationsstatus, Streaming, Berechtigungsrichtlinien, FIFO-Freigabewarteschlangen, Entwürfe und SQLite WAL + FTS5 leben zentral in `nola-app`, synchronisiert über 4 Transporte (**HTTP/SSE**, **Daemon JSON-RPC**, **Apple C ABI**, **Android JNI**).
- **Jedes Modell & 10 externe Coding-CLI-Agenten** — **18+ Cloud-/Self-Hosted-LLM-Voreinstellungen**, lokale **Apple Silicon MLX & llama.cpp**-Inferenz sowie **10 externe CLI-Agenten** (**Codex**, **Claude Code**, **Antigravity CLI**, **OpenCode**, **DeepSeek Harness**, **Cursor Agent**, **Kimi Code**, **Qwen Code**, **GitHub Copilot CLI**, **Goose**) mit Live-PTY-Übernahme und `nola mcp-serve`-Brücke.
- **Dauerhafte Bots + temporäre `@Experts`** — Langfristige **Bots** mit isoliertem Arbeitsbereich (`soul.md`, `memory.md`, `agents.md`) und Mobilzugriff-Schalter sowie flüchtige **`@Experts`** für gezielte Code-Reviews und Recherchen.
- **Zero-Config-Fernzugriff (Tailcat P2P + E2EE-Relay)** — Einmal im LAN koppeln und unterwegs per 5G/WLAN über eingebautes **Tailcat (WireGuard + DERP)** und Zero-Knowledge-**AES-256-GCM E2EE-Relay** verbinden — ohne Portweiterleitung oder zentrale Konten.
- **Mehrstufige Sicherheit & OS-Sandboxing** — Strenge Profile (`cautious` | `workspace_auto` | `allow_all`), aktionsbasierte Freigaben, macOS Seatbelt-Sandbox, SSRF-geschütztes Web-Fetch und verschlüsselter lokaler Tresor.

---

## Benchmark — Harness Leaderboard (Lite)

Nolas einzelnes statisches Rust-Binary (`nola run --json --atif-trajectory`) wurde unabhängig auf dem Hugging Face [**Harness Leaderboard (Lite)**](https://huggingface.co/spaces/harness-hub/harness-leaderboard?page=lite) über **137 reale Software-Engineering-Aufgaben (411 Durchläufe)** aus **Terminal-Bench 2.1** (87) und **DeepSWE v1.1** (50) bei festen Modellgewichten und Netzwerkisolation evaluiert ([**Harness Lens (`nola`)**](https://harness-hub-harness-lens.hf.space/#/h/nola)):

- **Platz #3 Gesamt (`66.9%`, 95%-KI `62.0%–72.1%`)** — statistisch in der **#1-Spitzengruppe** unter 30 getesteten Agent-Harnesses, gleichauf mit **OpenCode** (`66.8%`), **Oppi** (`66.0%`) und **Grok Build** (`65.3%`) auf denselben Aufgaben: Die Unterschiede liegen weit innerhalb des Konfidenzintervalls.
- **`80.0%` (`40/50`) auf DeepSWE v1.1** und **`77.4%` gesamt** mit `DeepSeek-V4.1-Flash (low)` bei nur `$0.051` pro Durchlauf.

---

## Flaggschiff-Funktionen in Aktion

> Alle Demos wurden live mit einem echten `nola`-Host als differenzoptimierte **1280×800 HD-GIFs** aufgezeichnet — sofortige Wiedergabe ohne schwere Video-Downloads.

### 1. Workspace-Analyse, Live-Mermaid-Diagramme & nachvollziehbare Tool-Spuren

<p align="center">
  <img src="../demos/flagship-1-workspace-reasoning.gif" alt="Nola Workspace-Analyse mit Live-Mermaid-Diagramm, Tabelle und Tool-Spuren" width="100%" />
</p>

### 2. Einheitlicher Modell-Hub, lokales MLX/llama.cpp & 10 externe Coding-Agenten

<p align="center">
  <img src="../demos/flagship-2-models-and-external-agents.gif" alt="Nola Modell-Hub mit API-Modellen, lokalem MLX/llama.cpp und 10 externen CLI-Agenten" width="100%" />
</p>

### 3. Dauerhafte Bots (`soul.md` / `memory.md` / `agents.md`) & `@Experts`

<p align="center">
  <img src="../demos/flagship-3-bots-and-experts.gif" alt="Nola Bot Studio und Inline-@Experts-Delegation" width="100%" />
</p>

### 4. Geräteübergreifendes Host-Pairing, Tailcat P2P & natives Mobil-Erlebnis

<p align="center">
  <img src="../demos/flagship-4-cross-device-mobile.gif" alt="Nola Desktop-Host bis OLED-Dark- und Light-Mobilansicht" width="100%" />
  <br />
  <sub>🖥️ <a href="../demos/mac-host.gif">Mac-Host-GIF</a></sub>
</p>

### 5. Skills, MCP, Toolsets, Automatisierungen & Browser-/Desktop-Steuerung

<p align="center">
  <img src="../demos/flagship-5-a2ui-skills-automations.gif" alt="Nola Skills, MCP, Toolsets, Automatisierungen und 9-Sprachen-Einstellungen" width="100%" />
  <br />
  <sub>🌐 <a href="../demos/browser.gif">Browser-GIF</a> · 🖱️ <a href="../demos/desktop.gif">Desktop-GIF</a></sub>
</p>

---

## Funktionsmatrix

| Bereich | Funktionen |
| --- | --- |
| **LLM-Anbieter** | 18+ Voreinstellungen (OpenAI Responses/Chat, Anthropic, Gemini, Sign in with ChatGPT, DeepSeek, OpenRouter, xAI, Ollama, vLLM, LM Studio usw.) + Modell-Erkennung vor dem Speichern |
| **Lokale Inferenz** | Apple Silicon **MLX** & plattformübergreifendes **llama.cpp** (CPU / Metal / Vulkan / CUDA) |
| **Externe CLI-Agenten** | **Codex**, **Claude Code**, **Antigravity CLI**, **OpenCode**, **DeepSeek Harness**, **Cursor Agent**, **Kimi Code**, **Qwen Code**, **GitHub Copilot CLI**, **Goose** (PTY & `nola mcp-serve`) |
| **Workspace-Werkzeuge** | Atomare Dateibearbeitung, ripgrep/glob, **LSP-Pool**, OS-Sandbox-Shell/PTY, Git-Review & Worktrees, QuickJS, PDF/Office/Audio-Reader, 24 KiB `OutputStore` |
| **Browser & Desktop** | Verwaltetes CDP Chromium + **Nola Native Browser Bridge** für eingeloggte Chrome-Tabs; natives macOS/Windows `computer`-Tool; macOS Kalender/Erinnerungen/Notizen |
| **Ökosystem & Automation** | Dauerhafte **Bots**, **`@Experts`**, **A2UI**, GitHub-**Skills**, **MCP** (OAuth 2.1), **Toolsets**, Cron-Automatisierungen, Telegram/Feishu/WeChat-Kanäle, **9 Sprachen** |

---

## Schnellstart

```sh
# Homebrew (macOS Apple Silicon / Intel & Linux)
brew tap stuartofmine/nola https://github.com/stuartofmine/Nola.git
brew install stuartofmine/nola/nola          # CLI, TUI & Web-Host
brew install --cask stuartofmine/nola/nola   # Native macOS-Desktop-App

# npm (offizieller Paketname: nola-cli)
npm install -g nola-cli
npx nola-cli
```

Native Installer für macOS, Windows, Android und statisches Linux `musl` finden Sie unter [GitHub Releases](https://github.com/stuartofmine/Nola/releases).

```sh
nola config init && nola config check && nola config apply
nola                                           # Interaktives Terminal starten
nola --resume                                  # Letzte Sitzung fortsetzen
nola web --host 127.0.0.1 --port 5001          # Lokalen Web-Host starten
```

Für eingeloggte Chrome-Tabs installieren Sie [Nola Native Browser Bridge](https://chromewebstore.google.com/detail/jehlokkgfkkahdepoanebeonapkdbbic) und registrieren den Host einmalig bei Quellcode-Starts:

```sh
bash apps/web/native_browser/install_host.sh --extension-id jehlokkgfkkahdepoanebeonapkdbbic --server-url http://127.0.0.1:5001
```

---

## Architektur

```mermaid
flowchart TB
  Clients["macOS · iOS · Android · Windows (Tauri 2) · Web (Svelte 5) · CLI / TUI"]
  Transports["HTTP/SSE · Daemon JSON-RPC · Apple C ABI · Android JNI · Tailcat + E2EE Relay"]
  Core["8-Crate Rust Core (nola-types · nola-store · nola-llm · nola-tools · nola-mcp · nola-engine · nola-modules · nola-app)"]
  External["10 External CLI Agents (nola mcp-serve & PTY) · Heterogeneous Verify Workers"]
  Clients --> Transports --> Core
  Core <--> External
```

---

## Aus dem Quellcode bauen

| Ziel | Erforderliche Toolchain |
| --- | --- |
| **CLI, TUI & Web-Host** | Stable **Rust** (`rustup`), **Node.js ≥ 24**, Git |
| **Statisches Linux `musl`** | **Docker** + Node.js ≥ 24 |
| **macOS / iOS / iPadOS** | macOS + **Xcode 16+**, Rust Apple-Targets |
| **Android** | **JDK 21**, **Android SDK & NDK**, `cargo-ndk`, Rust Android-Targets |
| **Windows (Tauri 2)** | Windows 10/11, **Rust MSVC**, VS C++ Build Tools, CMake, Node.js ≥ 24 |

```sh
# 1. CLI, TUI & Web-Host
npm --prefix apps/web/frontend ci && npm --prefix apps/web/frontend run build
cargo build --locked --release -p nola-app --bin nola
./target/release/nola web --host 127.0.0.1 --port 5001 --web-root "$PWD/apps/web"

# 2. Statisches Linux musl-Binary
./scripts/build_linux_musl_release.sh --arch x86_64

# 3. macOS (für unsignierte Tests immer -configuration Test verwenden)
rustup target add aarch64-apple-darwin
./scripts/build_apple_core.sh
xcodebuild build-for-testing -project apple/Nola.xcodeproj -scheme NolaMac -configuration Test \
  -destination 'platform=macOS,arch=arm64' ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO

# 4. iOS-Simulator
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
xcodebuild build -project apple/Nola.xcodeproj -scheme Nola \
  -destination 'generic/platform=iOS Simulator' ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO

# 5. Android
rustup target add aarch64-linux-android x86_64-linux-android
./scripts/build_android_core.sh apps/android/app/src/main/cpp/prebuilt
cd apps/android && ./gradlew assembleDebug

# 6. Windows (PowerShell): cd apps/windows; npm ci; npm run dist:x64

# 7. Vertragsprüfung & Real-Environment-E2E
python3 scripts/generate_command_contract.py --check
python3 scripts/check_source_layout.py && python3 scripts/check_docs.py
cargo test --locked -p nola-app --test real_runtime_e2e < /dev/null
node --test apps/web/tests/real_browser_e2e.mjs
./scripts/run_real_e2e_suite.sh
```

---

## Danksagung

Das Parsen strukturierter Patches und die Erkennung gefährlicher Befehle in Nola sind aus [OpenAI Codex](https://github.com/openai/codex) (Apache-2.0) übernommen und angepasst. Die Dateien `soul.md` / `agents.md` / `memory.md` eines Bots folgen der Konvention von [OpenClaw](https://github.com/openclaw/openclaw). Der öffentliche Quellcode von [OpenCode](https://github.com/anomalyco/opencode) und [pi](https://github.com/earendil-works/pi) diente beim Entwurf als Referenz. Danke an alle diese Projekte. Enthaltener Code Dritter: [THIRD_PARTY_NOTICES.md](../../LICENSES/THIRD_PARTY_NOTICES.md).

---

## Dokumentation & Lizenz

[Benutzerhandbuch (EN)](../guide/README.en.md) · [Architektur](../architecture/README.en.md) · [Plattform-Guides](../platforms/README.md) · [Design](../design/README.md) · [Releases](../../release/README.md) · [Mitwirken](../../CONTRIBUTING.md) · [Sicherheit](../../SECURITY.md) · [AGPL-3.0-only](../../LICENSE)
