<div align="center">

<img src="../demos/nola-mark.svg" alt="Nola" width="76" height="76" />

# Nola

**Asistente personal de IA Local-First y entorno de ingeniería multi-agente**
*Un único núcleo autoritativo en Rust que impulsa macOS, iOS, Android, Windows, Linux, Web, CLI y TUI de forma nativa.*

<p>
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/License-AGPL--3.0--only-blue.svg" alt="Licencia AGPL-3.0-only" /></a>
  <a href="https://github.com/stuartofmine/Nola/releases"><img src="https://img.shields.io/github/v/release/stuartofmine/Nola?display_name=tag&label=Release" alt="Última versión" /></a>
  <img src="https://img.shields.io/badge/Core-Rust%208--Crate%20v2-orange?logo=rust" alt="Núcleo Rust 8-Crate v2" />
  <img src="https://img.shields.io/badge/Storage-SQLite%20WAL%20%2B%20FTS5-0f766e?logo=sqlite" alt="SQLite WAL + FTS5" />
  <img src="https://img.shields.io/badge/Platforms-macOS%20%7C%20iOS%20%7C%20Android%20%7C%20Win%20%7C%20Linux%20%7C%20Web-111827" alt="Todas las plataformas" />
  <img src="https://img.shields.io/badge/i18n-9%20Idiomas-6366f1" alt="9 idiomas" />
</p>

<p>
  <a href="../../README.md">English</a> ·
  <a href="../../README.zh-CN.md">简体中文</a> ·
  <a href="README.zh-TW.md">繁體中文</a> ·
  <a href="README.ja.md">日本語</a> ·
  <a href="README.ko.md">한국어</a> ·
  <a href="README.de.md">Deutsch</a> ·
  <strong>Español</strong> ·
  <a href="README.fr.md">Français</a> ·
  <a href="README.ru.md">Русский</a>
</p>

<p>
  <a href="#funciones-estrella-en-acción">Demos (Video y GIF)</a> ·
  <a href="#matriz-de-capacidades">Capacidades</a> ·
  <a href="#inicio-rápido">Inicio rápido</a> ·
  <a href="#compilar-desde-el-código-fuente">Guía de compilación</a> ·
  <a href="#arquitectura">Arquitectura</a> ·
  <a href="../README.md">Documentación</a>
</p>

</div>

---

## ¿Por qué Nola?

Las aplicaciones de chat en la nube no pueden operar con seguridad en tus repositorios locales ni en tu escritorio, mientras que los agentes de terminal te atan a una sola máquina sin continuidad móvil. **Nola unifica ambos mundos en un solo núcleo local-first en Rust:**

- **Un único núcleo autoritativo en Rust (`v2`, 8 crates)** — El estado de conversación, el streaming, las políticas de permisos, las colas FIFO de aprobación, los borradores y SQLite WAL + FTS5 viven en `nola-app`, sincronizados a través de 4 transportes (**HTTP/SSE**, **Daemon JSON-RPC**, **Apple C ABI**, **Android JNI**).
- **Cualquier modelo y 10 agentes CLI de programación** — **18+ preajustes de LLM en la nube/autoalojados**, inferencia local **Apple Silicon MLX y llama.cpp**, y orquestación nativa de **10 agentes CLI externos** (**Codex**, **Claude Code**, **Antigravity CLI**, **OpenCode**, **DeepSeek Harness**, **Cursor Agent**, **Kimi Code**, **Qwen Code**, **GitHub Copilot CLI**, **Goose**) con toma de control PTY en vivo y puente de herramientas `nola mcp-serve`.
- **Bots persistentes + `@Experts` efímeros** — **Bots** duraderos con espacio de trabajo aislado (`soul.md`, `memory.md`, `agents.md`) y control de acceso móvil, junto a **`@Experts`** temporales invocados en línea para revisiones de código e investigación.
- **Malla sin configuración entre redes (Tailcat P2P + Relay E2EE)** — Empareja tu teléfono una vez en LAN y muévete libremente a 5G o Wi-Fi remoto mediante **Tailcat (WireGuard + DERP)** y respaldo de relay **AES-256-GCM E2EE** de conocimiento cero, sin reenvío de puertos ni cuentas centrales.
- **Seguridad en profundidad y sandboxing del SO** — Perfiles estrictos (`cautious` | `workspace_auto` | `allow_all`), aprobaciones por acción, sandbox macOS Seatbelt, web fetch protegido contra SSRF y bóveda local cifrada.

---

## Funciones estrella en acción

> Todos los videos (`.mp4`) y GIFs (`.gif`) se grabaron en vivo con un Host `nola` real. Haz clic en cualquier vista previa para abrir el video MP4 en HD.

### 1. Razonamiento de espacio de trabajo, diagramas Mermaid en vivo y trazas auditables

<p align="center">
  <a href="../demos/flagship-1-workspace-reasoning.mp4">
    <img src="../demos/flagship-1-workspace-reasoning.gif" alt="Razonamiento en espacio de trabajo con diagramas Mermaid, tablas y trazas de herramientas" width="100%" />
  </a>
  <br />
  <sub>🎬 <a href="../demos/flagship-1-workspace-reasoning.mp4">Ver video HD (MP4)</a> · 🖼️ <a href="../demos/flagship-1-workspace-reasoning.gif">GIF animado</a></sub>
</p>

### 2. Centro unificado de modelos, MLX/llama.cpp local y 10 agentes CLI de programación

<p align="center">
  <a href="../demos/flagship-2-models-and-external-agents.mp4">
    <img src="../demos/flagship-2-models-and-external-agents.gif" alt="Centro de modelos con APIs, MLX/llama.cpp local y 10 agentes CLI externos" width="100%" />
  </a>
  <br />
  <sub>🎬 <a href="../demos/flagship-2-models-and-external-agents.mp4">Ver video HD (MP4)</a> · 🖼️ <a href="../demos/flagship-2-models-and-external-agents.gif">GIF animado</a></sub>
</p>

### 3. Bots persistentes (`soul.md` / `memory.md` / `agents.md`) y `@Experts`

<p align="center">
  <a href="../demos/flagship-3-bots-and-experts.mp4">
    <img src="../demos/flagship-3-bots-and-experts.gif" alt="Estudio de Bots e invocación en línea de @Experts" width="100%" />
  </a>
  <br />
  <sub>🎬 <a href="../demos/flagship-3-bots-and-experts.mp4">Ver video HD (MP4)</a> · 🖼️ <a href="../demos/flagship-3-bots-and-experts.gif">GIF animado</a></sub>
</p>

### 4. Emparejamiento entre dispositivos, Tailcat P2P y experiencia móvil nativa

<p align="center">
  <a href="../demos/flagship-4-cross-device-mobile.mp4">
    <img src="../demos/flagship-4-cross-device-mobile.gif" alt="Experiencia entre dispositivos de escritorio a móvil OLED oscuro y claro" width="100%" />
  </a>
  <br />
  <sub>🎬 <a href="../demos/flagship-4-cross-device-mobile.mp4">Ver video HD (MP4)</a> · 🖼️ <a href="../demos/flagship-4-cross-device-mobile.gif">GIF animado</a> · 🖥️ <a href="../demos/mac-host.gif">Demo Host Mac</a></sub>
</p>

### 5. Skills, MCP, conjuntos de herramientas, automatizaciones y navegador/escritorio

<p align="center">
  <a href="../demos/flagship-5-a2ui-skills-automations.mp4">
    <img src="../demos/flagship-5-a2ui-skills-automations.gif" alt="Skills, MCP, conjuntos de herramientas, automatizaciones y ajustes en 9 idiomas" width="100%" />
  </a>
  <br />
  <sub>🎬 <a href="../demos/flagship-5-a2ui-skills-automations.mp4">Ver video HD (MP4)</a> · 🖼️ <a href="../demos/flagship-5-a2ui-skills-automations.gif">GIF animado</a> · 🌐 <a href="../demos/browser.gif">Demo Navegador</a> · 🖱️ <a href="../demos/desktop.gif">Demo Escritorio</a></sub>
</p>

---

## Matriz de capacidades

| Categoría | Capacidades |
| --- | --- |
| **Proveedores LLM** | 18+ preajustes (OpenAI Responses/Chat, Anthropic, Gemini, Sign in with ChatGPT, DeepSeek, OpenRouter, xAI, Ollama, vLLM, LM Studio, etc.) + descubrimiento previo al guardado |
| **Inferencia local** | **MLX** en Apple Silicon y **llama.cpp** multiplataforma (CPU / Metal / Vulkan / CUDA) |
| **Agentes CLI externos** | **Codex**, **Claude Code**, **Antigravity CLI**, **OpenCode**, **DeepSeek Harness**, **Cursor Agent**, **Kimi Code**, **Qwen Code**, **GitHub Copilot CLI**, **Goose** (PTY y `nola mcp-serve`) |
| **Herramientas de código** | Edición atómica, ripgrep/glob, **pool LSP**, shell/PTY aislado, revisión Git y worktrees, QuickJS, lectores PDF/Office/Audio, `OutputStore` de 24 KiB |
| **Navegador y escritorio** | Chromium CDP gestionado + extensión **Nola Native Browser Bridge** para Chrome con sesión iniciada; control `computer` en macOS/Windows; Calendario/Recordatorios/Notas en macOS |
| **Ecosistema y automatización** | **Bots** persistentes, **`@Experts`**, **A2UI**, **Skills** desde GitHub, **MCP** (OAuth 2.1), **Toolsets**, cron, Telegram/Feishu/WeChat, **9 idiomas** |

---

## Inicio rápido

```sh
# Homebrew (macOS Apple Silicon / Intel y Linux)
brew tap stuartofmine/nola https://github.com/stuartofmine/Nola.git
brew install stuartofmine/nola/nola          # CLI, TUI y Web Host
brew install --cask stuartofmine/nola/nola   # App nativa de macOS

# npm (el paquete oficial es nola-cli)
npm install -g nola-cli
npx nola-cli
```

Instaladores nativos para macOS, Windows, Android y Linux estático `musl` disponibles en [GitHub Releases](https://github.com/stuartofmine/Nola/releases).

```sh
nola config init && nola config check && nola config apply
nola                                           # Iniciar terminal interactiva
nola --resume                                  # Reanudar última sesión
nola web --host 127.0.0.1 --port 5001          # Iniciar Web Host local
```

Para controlar pestañas de Chrome con sesión iniciada, instala [Nola Native Browser Bridge](https://chromewebstore.google.com/detail/jehlokkgfkkahdepoanebeonapkdbbic) y registra el puente nativo si ejecutas desde código fuente:

```sh
bash apps/web/native_browser/install_host.sh --extension-id jehlokkgfkkahdepoanebeonapkdbbic --server-url http://127.0.0.1:5001
```

---

## Arquitectura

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

## Compilar desde el código fuente

| Plataforma | Herramientas necesarias |
| --- | --- |
| **CLI, TUI y Web Host** | **Rust** estable (`rustup`), **Node.js ≥ 24**, Git |
| **Linux estático `musl`** | **Docker** + Node.js ≥ 24 |
| **macOS / iOS / iPadOS** | macOS + **Xcode 16+**, targets Rust Apple |
| **Android** | **JDK 21**, **Android SDK y NDK**, `cargo-ndk`, targets Rust Android |
| **Windows (Tauri 2)** | Windows 10/11, **Rust MSVC**, VS C++ Build Tools, CMake, Node.js ≥ 24 |

```sh
# 1. CLI, TUI y Web Host
npm --prefix apps/web/frontend ci && npm --prefix apps/web/frontend run build
cargo build --locked --release -p nola-app --bin nola
./target/release/nola web --host 127.0.0.1 --port 5001 --web-root "$PWD/apps/web"

# 2. Binario estático Linux musl
./scripts/build_linux_musl_release.sh --arch x86_64

# 3. macOS (usa siempre -configuration Test para pruebas sin firma)
rustup target add aarch64-apple-darwin
./scripts/build_apple_core.sh
xcodebuild build-for-testing -project apple/Nola.xcodeproj -scheme NolaMac -configuration Test \
  -destination 'platform=macOS,arch=arm64' ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO

# 4. Simulador de iOS
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
xcodebuild build -project apple/Nola.xcodeproj -scheme Nola \
  -destination 'generic/platform=iOS Simulator' ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO

# 5. Android
rustup target add aarch64-linux-android x86_64-linux-android
./scripts/build_android_core.sh apps/android/app/src/main/cpp/prebuilt
cd apps/android && ./gradlew assembleDebug

# 6. Windows (PowerShell): cd apps/windows; npm ci; npm run dist:x64

# 7. Verificación de contratos y E2E en entorno real
python3 scripts/generate_command_contract.py --check
python3 scripts/check_source_layout.py && python3 scripts/check_docs.py
cargo test --locked -p nola-app --test real_runtime_e2e < /dev/null
node --test apps/web/tests/real_browser_e2e.mjs
./scripts/run_real_e2e_suite.sh
```

---

## Documentación y licencia

[Guía de usuario (EN)](../guide/README.en.md) · [Arquitectura](../architecture/README.en.md) · [Guías por plataforma](../platforms/README.md) · [Diseño](../design/README.md) · [Versiones](../../release/README.md) · [Contribuir](../../CONTRIBUTING.md) · [Seguridad](../../SECURITY.md) · [AGPL-3.0-only](../../LICENSE)
