<div align="center">

<img src="../demos/nola-app-icon.png" alt="Иконка приложения Nola" width="84" height="84" />

# Nola

**Локальный персональный ИИ-ассистент и мультиагентная инженерная среда**
*Единое авторитетное ядро на Rust для нативных клиентов macOS, iOS, Android, Windows, Linux, Web, CLI и TUI.*

<p>
  <a href="https://huggingface.co/spaces/harness-hub/harness-leaderboard?page=lite"><img src="https://img.shields.io/badge/Harness%20Leaderboard%20Lite-%233%20%C2%B7%2066.9%25%20(Top%20Tier)-FFD21E?logo=huggingface&logoColor=000&labelColor=111827" alt="Harness Leaderboard Lite #3 · 66.9%" /></a>
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/License-AGPL--3.0--only-blue.svg" alt="Лицензия AGPL-3.0-only" /></a>
  <a href="https://github.com/stuartofmine/Nola/releases"><img src="https://img.shields.io/github/v/release/stuartofmine/Nola?display_name=tag&label=Release" alt="Последний релиз" /></a>
  <img src="https://img.shields.io/badge/Core-Rust%208--Crate%20v2-orange?logo=rust" alt="Ядро Rust 8-Crate v2" />
  <img src="https://img.shields.io/badge/Storage-SQLite%20WAL%20%2B%20FTS5-0f766e?logo=sqlite" alt="SQLite WAL + FTS5" />
  <img src="https://img.shields.io/badge/Platforms-macOS%20%7C%20iOS%20%7C%20Android%20%7C%20Win%20%7C%20Linux%20%7C%20Web-111827" alt="Все платформы" />
  <img src="https://img.shields.io/badge/i18n-9%20Языков-6366f1" alt="9 языков" />
</p>

<p>
  <a href="../../README.md">English</a> ·
  <a href="../../README.zh-CN.md">简体中文</a> ·
  <a href="README.zh-TW.md">繁體中文</a> ·
  <a href="README.ja.md">日本語</a> ·
  <a href="README.ko.md">한국어</a> ·
  <a href="README.de.md">Deutsch</a> ·
  <a href="README.es.md">Español</a> ·
  <a href="README.fr.md">Français</a> ·
  <strong>Русский</strong>
</p>

<p>
  <a href="#бенчмарк--harness-leaderboard-lite">Бенчмарк</a> ·
  <a href="#флагманские-возможности-в-действии">Демо (HD GIF)</a> ·
  <a href="#матрица-возможностей">Возможности</a> ·
  <a href="#быстрый-старт">Быстрый старт</a> ·
  <a href="#сборка-из-исходного-кода">Сборка из исходников</a> ·
  <a href="#архитектура">Архитектура</a> ·
  <a href="../README.md">Документация</a>
</p>

</div>

---

## Почему Nola?

Облачные чат-приложения не могут безопасно работать с локальными репозиториями и рабочим столом, а консольные агенты привязывают вас к одной машине без мобильного доступа. **Nola объединяет оба мира вокруг единого local-first ядра на Rust:**

- **Единое авторитетное ядро на Rust (`v2`, 8 крейтов)** — Состояние диалогов, потоковый вывод, политика разрешений, FIFO-очереди подтверждений, черновики и SQLite WAL + FTS5 сосредоточены в `nola-app` и синхронизируются через 4 транспорта (**HTTP/SSE**, **Daemon JSON-RPC**, **Apple C ABI**, **Android JNI**).
- **Любые модели и 10 внешних CLI-агентов для разработки** — **18+ пресетов облачных и self-hosted LLM**, локальный инференс **Apple Silicon MLX и llama.cpp**, а также нативная оркестрация **10 внешних CLI-агентов** (**Codex**, **Claude Code**, **Antigravity CLI**, **OpenCode**, **DeepSeek Harness**, **Cursor Agent**, **Kimi Code**, **Qwen Code**, **GitHub Copilot CLI**, **Goose**) с живым перехватом PTY-терминала и мостом инструментов `nola mcp-serve`.
- **Долгоживущие Боты + временные `@Experts`** — Постоянные **Боты** с изолированной рабочей областью (`soul.md`, `memory.md`, `agents.md`) и управлением мобильным доступом, а также вызываемые по `@` временные **`@Experts`** для код-ревью и анализа архитектуры.
- **Межсетевое подключение без настройки (Tailcat P2P + E2EE-реле)** — Один раз выполните сопряжение телефона по LAN, а затем свободно переключайтесь на 5G или удалённый Wi-Fi через встроенный **Tailcat (WireGuard + DERP)** и резервный **AES-256-GCM E2EE-ретранслятор** с нулевым знанием — без проброса портов и облачных аккаунтов.
- **Многоуровневая безопасность и песочница ОС** — Профили разрешений (`cautious` | `workspace_auto` | `allow_all`), пошаговые подтверждения, песочница macOS Seatbelt, защита от SSRF и зашифрованное локальное хранилище ключей.

---

## Бенчмарк — Harness Leaderboard (Lite)

Единый бинарный Rust-агент Nola (`nola run --json --atif-trajectory`) прошёл независимое тестирование на [**Harness Leaderboard (Lite)**](https://huggingface.co/spaces/harness-hub/harness-leaderboard?page=lite) от Hugging Face на **137 реальных инженерных задачах (411 прогонов)** из **Terminal-Bench 2.1** (87) и **DeepSWE v1.1** (50) при фиксированных моделях и сетевой изоляции ([**Harness Lens (`nola`)**](https://harness-hub-harness-lens.hf.space/#/h/nola)):

- **#3 в общем зачёте (`66.9%`, 95% ДИ `62.0%–72.1%`)** — статистически в **лидирующей группе (#1)** среди 30 протестированных агентных систем, наравне с **OpenCode** (`66.8%`), **Oppi** (`66.0%`) и **Grok Build** (`65.3%`) на тех же задачах: различия намного меньше доверительного интервала.
- **`80.0%` (`40/50`) на DeepSWE v1.1** и **`77.4%` в сумме** в связке с `DeepSeek-V4.1-Flash (low)` при средней стоимости `$0.051` за прогон.

---

## Флагманские возможности в действии

> Все демонстрации записаны вживую на реальном хосте `nola` в формате оптимизированных **HD GIF 1280×800** — мгновенное воспроизведение на странице без загрузки тяжёлых видеофайлов.

### 1. Анализ рабочей области, интерактивные Mermaid-диаграммы и трассировка инструментов

<p align="center">
  <img src="../demos/flagship-1-workspace-reasoning.gif" alt="Анализ проекта с Mermaid-диаграммой, таблицей и трассировкой инструментов" width="100%" />
</p>

### 2. Единый центр моделей, локальные MLX/llama.cpp и 10 внешних CLI-агентов

<p align="center">
  <img src="../demos/flagship-2-models-and-external-agents.gif" alt="Центр моделей с API-провайдерами, MLX/llama.cpp и 10 внешними CLI-агентами" width="100%" />
</p>

### 3. Долгоживущие Боты (`soul.md` / `memory.md` / `agents.md`) и `@Experts`

<p align="center">
  <img src="../demos/flagship-3-bots-and-experts.gif" alt="Студия Ботов и вызов @Experts в чате" width="100%" />
</p>

### 4. Сопряжение устройств, Tailcat P2P и нативный мобильный интерфейс

<p align="center">
  <img src="../demos/flagship-4-cross-device-mobile.gif" alt="Кросс-устройственный опыт: от десктопного хоста до OLED Dark и Light на мобильных" width="100%" />
  <br />
  <sub>🖥️ <a href="../demos/mac-host.gif">GIF Mac Host</a></sub>
</p>

### 5. Skills, MCP, наборы инструментов, автоматизации и управление браузером/ПК

<p align="center">
  <img src="../demos/flagship-5-a2ui-skills-automations.gif" alt="Skills, MCP, Toolsets, автоматизации и настройки на 9 языках" width="100%" />
  <br />
  <sub>🌐 <a href="../demos/browser.gif">GIF браузера</a> · 🖱️ <a href="../demos/desktop.gif">GIF рабочего стола</a></sub>
</p>

---

## Матрица возможностей

| Категория | Возможности |
| --- | --- |
| **LLM-провайдеры** | 18+ пресетов (OpenAI Responses/Chat, Anthropic, Gemini, Sign in with ChatGPT, DeepSeek, OpenRouter, xAI, Ollama, vLLM, LM Studio и др.) + автообнаружение моделей |
| **Локальный инференс** | **MLX** на Apple Silicon и кроссплатформенный **llama.cpp** (CPU / Metal / Vulkan / CUDA) |
| **Внешние CLI-агенты** | **Codex**, **Claude Code**, **Antigravity CLI**, **OpenCode**, **DeepSeek Harness**, **Cursor Agent**, **Kimi Code**, **Qwen Code**, **GitHub Copilot CLI**, **Goose** (PTY и `nola mcp-serve`) |
| **Инструменты кода** | Атомарное редактирование, ripgrep/glob, **LSP-пул**, песочница shell/PTY, Git-ревью и worktree, QuickJS, чтение PDF/Office/Аудио, `OutputStore` 24 КиБ |
| **Браузер и рабочий стол** | Управляемый CDP Chromium + расширение **Nola Native Browser Bridge** для вкладок Chrome; нативное управление `computer` на macOS/Windows; Календарь/Напоминания/Заметки macOS |
| **Экосистема и автоматизация** | Постоянные **Боты**, **`@Experts`**, **A2UI**, **Skills** с GitHub, **MCP** (OAuth 2.1), **Toolsets**, cron-задачи, Telegram/Feishu/WeChat, **9 языков** |

---

## Быстрый старт

```sh
# Homebrew (macOS Apple Silicon / Intel и Linux)
brew tap stuartofmine/nola https://github.com/stuartofmine/Nola.git
brew install stuartofmine/nola/nola          # CLI, TUI и Web Host
brew install --cask stuartofmine/nola/nola   # Нативное приложение macOS

# npm (официальное имя пакета — nola-cli)
npm install -g nola-cli
npx nola-cli
```

Готовые установщики для macOS, Windows, Android и статический Linux `musl` доступны в [GitHub Releases](https://github.com/stuartofmine/Nola/releases).

```sh
nola config init && nola config check && nola config apply
nola                                           # Интерактивный терминал
nola --resume                                  # Продолжить последнюю сессию
nola web --host 127.0.0.1 --port 5001          # Локальный Web Host
```

Для работы с авторизованными вкладками Chrome установите [Nola Native Browser Bridge](https://chromewebstore.google.com/detail/jehlokkgfkkahdepoanebeonapkdbbic), а при запуске из исходников выполните один раз:

```sh
bash apps/web/native_browser/install_host.sh --extension-id jehlokkgfkkahdepoanebeonapkdbbic --server-url http://127.0.0.1:5001
```

---

## Архитектура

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

## Сборка из исходного кода

| Цель | Необходимые инструменты |
| --- | --- |
| **CLI, TUI и Web Host** | Стабильный **Rust** (`rustup`), **Node.js ≥ 24**, Git |
| **Статический Linux `musl`** | **Docker** + Node.js ≥ 24 |
| **macOS / iOS / iPadOS** | macOS + **Xcode 16+**, таргеты Rust Apple |
| **Android** | **JDK 21**, **Android SDK и NDK**, `cargo-ndk`, таргеты Rust Android |
| **Windows (Tauri 2)** | Windows 10/11, **Rust MSVC**, VS C++ Build Tools, CMake, Node.js ≥ 24 |

```sh
# 1. CLI, TUI и Web Host
npm --prefix apps/web/frontend ci && npm --prefix apps/web/frontend run build
cargo build --locked --release -p nola-app --bin nola
./target/release/nola web --host 127.0.0.1 --port 5001 --web-root "$PWD/apps/web"

# 2. Статический бинарный файл Linux musl
./scripts/build_linux_musl_release.sh --arch x86_64

# 3. macOS (для неподписанных тестов всегда используйте -configuration Test)
rustup target add aarch64-apple-darwin
./scripts/build_apple_core.sh
xcodebuild build-for-testing -project apple/Nola.xcodeproj -scheme NolaMac -configuration Test \
  -destination 'platform=macOS,arch=arm64' ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO

# 4. Симулятор iOS
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
xcodebuild build -project apple/Nola.xcodeproj -scheme Nola \
  -destination 'generic/platform=iOS Simulator' ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO

# 5. Android
rustup target add aarch64-linux-android x86_64-linux-android
./scripts/build_android_core.sh apps/android/app/src/main/cpp/prebuilt
cd apps/android && ./gradlew assembleDebug

# 6. Windows (PowerShell): cd apps/windows; npm ci; npm run dist:x64

# 7. Проверка контрактов и E2E в реальной среде
python3 scripts/generate_command_contract.py --check
python3 scripts/check_source_layout.py && python3 scripts/check_docs.py
cargo test --locked -p nola-app --test real_runtime_e2e < /dev/null
node --test apps/web/tests/real_browser_e2e.mjs
./scripts/run_real_e2e_suite.sh
```

---

## Благодарности

Разбор структурированных патчей и обнаружение опасных команд в Nola адаптированы из [OpenAI Codex](https://github.com/openai/codex) (Apache-2.0). Файлы `soul.md` / `agents.md` / `memory.md` у ботов следуют соглашению [OpenClaw](https://github.com/openclaw/openclaw). При проектировании мы также опирались на открытый исходный код [OpenCode](https://github.com/anomalyco/opencode) и [pi](https://github.com/earendil-works/pi). Спасибо всем этим проектам. Сторонний код в составе Nola: [THIRD_PARTY_NOTICES.md](../../LICENSES/THIRD_PARTY_NOTICES.md).

---

## Документация и лицензия

[Руководство пользователя (EN)](../guide/README.en.md) · [Архитектура](../architecture/README.en.md) · [Гайды по платформам](../platforms/README.md) · [Дизайн](../design/README.md) · [Релизы](../../release/README.md) · [Участие в разработке](../../CONTRIBUTING.md) · [Безопасность](../../SECURITY.md) · [AGPL-3.0-only](../../LICENSE)
