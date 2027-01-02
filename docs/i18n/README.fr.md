<div align="center">

<img src="../demos/nola-app-icon.png" alt="Icône de l'application Nola" width="84" height="84" />

# Nola

**Assistant IA personnel Local-First & runtime d'ingénierie multi-agents**
*Un seul cœur Rust faisant autorité, pilotant nativement macOS, iOS, Android, Windows, Linux, Web, CLI et TUI.*

<p>
  <a href="https://huggingface.co/spaces/harness-hub/harness-leaderboard?page=lite"><img src="https://img.shields.io/badge/Harness%20Leaderboard%20Lite-%233%20%C2%B7%2066.9%25%20(Top%20Tier)-FFD21E?logo=huggingface&logoColor=000&labelColor=111827" alt="Harness Leaderboard Lite #3 · 66.9%" /></a>
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/License-AGPL--3.0--only-blue.svg" alt="Licence AGPL-3.0-only" /></a>
  <a href="https://github.com/stuartofmine/Nola/releases"><img src="https://img.shields.io/github/v/release/stuartofmine/Nola?display_name=tag&label=Release" alt="Dernière version" /></a>
  <img src="https://img.shields.io/badge/Core-Rust%208--Crate%20v2-orange?logo=rust" alt="Cœur Rust 8-Crate v2" />
  <img src="https://img.shields.io/badge/Storage-SQLite%20WAL%20%2B%20FTS5-0f766e?logo=sqlite" alt="SQLite WAL + FTS5" />
  <img src="https://img.shields.io/badge/Platforms-macOS%20%7C%20iOS%20%7C%20Android%20%7C%20Win%20%7C%20Linux%20%7C%20Web-111827" alt="Toutes plateformes" />
  <img src="https://img.shields.io/badge/i18n-9%20Langues-6366f1" alt="9 langues" />
</p>

<p>
  <a href="../../README.md">English</a> ·
  <a href="../../README.zh-CN.md">简体中文</a> ·
  <a href="README.zh-TW.md">繁體中文</a> ·
  <a href="README.ja.md">日本語</a> ·
  <a href="README.ko.md">한국어</a> ·
  <a href="README.de.md">Deutsch</a> ·
  <a href="README.es.md">Español</a> ·
  <strong>Français</strong> ·
  <a href="README.ru.md">Русский</a>
</p>

<p>
  <a href="#benchmark--harness-leaderboard-lite">Benchmark</a> ·
  <a href="#fonctionnalités-phares-en-action">Démos (GIF HD)</a> ·
  <a href="#matrice-des-capacités">Capacités</a> ·
  <a href="#démarrage-rapide">Démarrage rapide</a> ·
  <a href="#compiler-depuis-les-sources">Guide de compilation</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="../README.md">Documentation</a>
</p>

</div>

---

## Pourquoi Nola ?

Les applications cloud ne peuvent pas accéder sereinement à vos dépôts locaux ni à votre bureau, tandis que les agents en ligne de commande vous enferment sur une seule machine sans continuité mobile. **Nola réunit les deux mondes autour d'un unique cœur Rust local-first :**

- **Un seul cœur Rust faisant autorité (`v2`, 8 crates)** — État de conversation, streaming, politique d'autorisations, files FIFO d'approbation, brouillons et SQLite WAL + FTS5 résident dans `nola-app`, synchronisés via 4 transports (**HTTP/SSE**, **Daemon JSON-RPC**, **Apple C ABI**, **Android JNI**).
- **Tous les modèles & 10 agents CLI de développement** — **18+ préréglages LLM cloud/auto-hébergés**, inférence locale **Apple Silicon MLX & llama.cpp**, et orchestration native de **10 agents CLI externes** (**Codex**, **Claude Code**, **Antigravity CLI**, **OpenCode**, **DeepSeek Harness**, **Cursor Agent**, **Kimi Code**, **Qwen Code**, **GitHub Copilot CLI**, **Goose**) avec reprise PTY en direct et passerelle `nola mcp-serve`.
- **Bots persistants + `@Experts` éphémères** — **Bots** durables avec espace de travail isolé (`soul.md`, `memory.md`, `agents.md`) et contrôle d'accès mobile, complétés par des **`@Experts`** invoqués en ligne pour la revue de code et la recherche.
- **Maillage inter-réseaux sans configuration (Tailcat P2P + Relais E2EE)** — Appairez votre téléphone une fois en LAN, puis passez en 5G ou Wi-Fi distant via **Tailcat (WireGuard + DERP)** et le relais **AES-256-GCM E2EE** zéro-connaissance, sans redirection de port ni compte central.
- **Défense en profondeur & bac à sable OS** — Profils stricts (`cautious` | `workspace_auto` | `allow_all`), validations par action, sandbox macOS Seatbelt, web fetch anti-SSRF et coffre local chiffré.

---

## Benchmark — Harness Leaderboard (Lite)

Le binaire Rust autonome de Nola (`nola run --json --atif-trajectory`) est évalué indépendamment sur le [**Harness Leaderboard (Lite)**](https://huggingface.co/spaces/harness-hub/harness-leaderboard?page=lite) de Hugging Face sur **137 tâches réelles d'ingénierie logicielle (411 essais)** issues de **Terminal-Bench 2.1** (87) et **DeepSWE v1.1** (50) à poids fixes et réseau isolé ([**Harness Lens (`nola`)**](https://harness-hub-harness-lens.hf.space/#/h/nola)) :

- **3e au classement général (`66.9%`, IC 95 % `62.0%–72.1%`)** — statistiquement dans le **groupe de tête (#1)** parmi 30 *harnesses* évalués, au même niveau que **OpenCode** (`66.8%`), **Oppi** (`66.0%`) et **Grok Build** (`65.3%`) sur les mêmes tâches : les écarts sont bien inférieurs à l'intervalle de confiance.
- **`80.0%` (`40/50`) sur DeepSWE v1.1** et **`77.4%` au global** avec `DeepSeek-V4.1-Flash (low)` pour seulement `$0.051` par essai.

---

## Fonctionnalités phares en action

> Chaque démonstration est un **GIF HD 1280×800** optimisé par différence et enregistré en direct sur un véritable hôte `nola` — lecture instantanée sans téléchargement vidéo lourd.

### 1. Raisonnement sur l'espace de travail, diagrammes Mermaid en direct et traces d'outils

<p align="center">
  <img src="../demos/flagship-1-workspace-reasoning.gif" alt="Raisonnement workspace avec diagramme Mermaid en direct, tableau et traces d'outils" width="100%" />
</p>

### 2. Hub unifié de modèles, MLX/llama.cpp local & 10 agents CLI externes

<p align="center">
  <img src="../demos/flagship-2-models-and-external-agents.gif" alt="Hub modèles API, MLX/llama.cpp local et 10 agents CLI externes" width="100%" />
</p>

### 3. Bots persistants (`soul.md` / `memory.md` / `agents.md`) & `@Experts`

<p align="center">
  <img src="../demos/flagship-3-bots-and-experts.gif" alt="Studio Bots et invocation en ligne @Experts" width="100%" />
</p>

### 4. Appairage multi-appareils, Tailcat P2P & expérience mobile native

<p align="center">
  <img src="../demos/flagship-4-cross-device-mobile.gif" alt="Expérience multi-appareils bureau vers mobile OLED sombre et clair" width="100%" />
  <br />
  <sub>🖥️ <a href="../demos/mac-host.gif">GIF Hôte Mac</a></sub>
</p>

### 5. Skills, MCP, Toolsets, Automatisations & contrôle Navigateur / Bureau

<p align="center">
  <img src="../demos/flagship-5-a2ui-skills-automations.gif" alt="Skills, MCP, Toolsets, Automatisations et paramètres 9 langues" width="100%" />
  <br />
  <sub>🌐 <a href="../demos/browser.gif">GIF Navigateur</a> · 🖱️ <a href="../demos/desktop.gif">GIF Bureau</a></sub>
</p>

---

## Matrice des capacités

| Catégorie | Capacités |
| --- | --- |
| **Fournisseurs LLM** | 18+ préréglages (OpenAI Responses/Chat, Anthropic, Gemini, Sign in with ChatGPT, DeepSeek, OpenRouter, xAI, Ollama, vLLM, LM Studio, etc.) + découverte de modèles |
| **Inférence locale** | **MLX** sur Apple Silicon et **llama.cpp** multiplateforme (CPU / Metal / Vulkan / CUDA) |
| **Agents CLI externes** | **Codex**, **Claude Code**, **Antigravity CLI**, **OpenCode**, **DeepSeek Harness**, **Cursor Agent**, **Kimi Code**, **Qwen Code**, **GitHub Copilot CLI**, **Goose** (PTY & `nola mcp-serve`) |
| **Outils de code** | Édition atomique, ripgrep/glob, **pool LSP**, shell/PTY isolé, revue Git & worktrees, QuickJS, lecteurs PDF/Office/Audio, `OutputStore` 24 Kio |
| **Navigateur & bureau** | Chromium CDP géré + extension **Nola Native Browser Bridge** pour Chrome connecté ; outil natif `computer` macOS/Windows ; Calendrier/Rappels/Notes macOS |
| **Écosystème & automation** | **Bots** persistants, **`@Experts`**, **A2UI**, **Skills** GitHub, **MCP** (OAuth 2.1), **Toolsets**, tâches cron, Telegram/Feishu/WeChat, **9 langues** |

---

## Démarrage rapide

```sh
# Homebrew (macOS Apple Silicon / Intel & Linux)
brew tap stuartofmine/nola https://github.com/stuartofmine/Nola.git
brew install stuartofmine/nola/nola          # CLI, TUI & Web Host
brew install --cask stuartofmine/nola/nola   # Application macOS native

# npm (le paquet officiel est nola-cli)
npm install -g nola-cli
npx nola-cli
```

Les installeurs natifs (macOS, Windows, Android, Linux statique `musl`) sont disponibles sur [GitHub Releases](https://github.com/stuartofmine/Nola/releases).

```sh
nola config init && nola config check && nola config apply
nola                                           # Démarrer le terminal interactif
nola --resume                                  # Reprendre la dernière session
nola web --host 127.0.0.1 --port 5001          # Lancer le Web Host local
```

Pour piloter vos onglets Chrome déjà connectés, installez [Nola Native Browser Bridge](https://chromewebstore.google.com/detail/jehlokkgfkkahdepoanebeonapkdbbic), puis en exécution depuis les sources :

```sh
bash apps/web/native_browser/install_host.sh --extension-id jehlokkgfkkahdepoanebeonapkdbbic --server-url http://127.0.0.1:5001
```

---

## Architecture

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

## Compiler depuis les sources

| Cible | Chaîne d'outils requise |
| --- | --- |
| **CLI, TUI & Web Host** | **Rust** stable (`rustup`), **Node.js ≥ 24**, Git |
| **Linux statique `musl`** | **Docker** + Node.js ≥ 24 |
| **macOS / iOS / iPadOS** | macOS + **Xcode 16+**, cibles Rust Apple |
| **Android** | **JDK 21**, **Android SDK & NDK**, `cargo-ndk`, cibles Rust Android |
| **Windows (Tauri 2)** | Windows 10/11, **Rust MSVC**, VS C++ Build Tools, CMake, Node.js ≥ 24 |

```sh
# 1. CLI, TUI & Web Host
npm --prefix apps/web/frontend ci && npm --prefix apps/web/frontend run build
cargo build --locked --release -p nola-app --bin nola
./target/release/nola web --host 127.0.0.1 --port 5001 --web-root "$PWD/apps/web"

# 2. Binaire Linux statique musl
./scripts/build_linux_musl_release.sh --arch x86_64

# 3. macOS (toujours utiliser -configuration Test pour les tests non signés)
rustup target add aarch64-apple-darwin
./scripts/build_apple_core.sh
xcodebuild build-for-testing -project apple/Nola.xcodeproj -scheme NolaMac -configuration Test \
  -destination 'platform=macOS,arch=arm64' ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO

# 4. Simulateur iOS
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
xcodebuild build -project apple/Nola.xcodeproj -scheme Nola \
  -destination 'generic/platform=iOS Simulator' ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO

# 5. Android
rustup target add aarch64-linux-android x86_64-linux-android
./scripts/build_android_core.sh apps/android/app/src/main/cpp/prebuilt
cd apps/android && ./gradlew assembleDebug

# 6. Windows (PowerShell): cd apps/windows; npm ci; npm run dist:x64

# 7. Vérification des contrats & tests E2E en environnement réel
python3 scripts/generate_command_contract.py --check
python3 scripts/check_source_layout.py && python3 scripts/check_docs.py
cargo test --locked -p nola-app --test real_runtime_e2e < /dev/null
node --test apps/web/tests/real_browser_e2e.mjs
./scripts/run_real_e2e_suite.sh
```

---

## Remerciements

L'analyse des patchs structurés et la détection des commandes dangereuses de Nola sont adaptées d'[OpenAI Codex](https://github.com/openai/codex) (Apache-2.0). Les fichiers `soul.md` / `agents.md` / `memory.md` d'un Bot suivent la convention d'[OpenClaw](https://github.com/openclaw/openclaw). Le code public d'[OpenCode](https://github.com/anomalyco/opencode) et de [pi](https://github.com/earendil-works/pi) a servi de référence pendant la conception. Merci à tous ces projets. Code tiers inclus : [THIRD_PARTY_NOTICES.md](../../LICENSES/THIRD_PARTY_NOTICES.md).

---

## Documentation & Licence

[Guide utilisateur (EN)](../guide/README.en.md) · [Architecture](../architecture/README.en.md) · [Guides plateformes](../platforms/README.md) · [Design](../design/README.md) · [Versions](../../release/README.md) · [Contribuer](../../CONTRIBUTING.md) · [Sécurité](../../SECURITY.md) · [AGPL-3.0-only](../../LICENSE)
