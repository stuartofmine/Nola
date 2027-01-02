<div align="center">

<img src="../demos/nola-app-icon.png" alt="Nola 應用程式圖示" width="84" height="84" />

# Nola

**本機優先的個人 AI 助理與多代理工程執行環境**
*單一權威 Rust 核心，原生驅動 macOS、iOS、Android、Windows、Linux、Web、CLI 與 TUI。*

<p>
  <a href="https://huggingface.co/spaces/harness-hub/harness-leaderboard?page=lite"><img src="https://img.shields.io/badge/Harness%20Leaderboard%20Lite-%233%20%C2%B7%2066.9%25%20(Top%20Tier)-FFD21E?logo=huggingface&logoColor=000&labelColor=111827" alt="Harness Leaderboard Lite #3 · 66.9%" /></a>
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/License-AGPL--3.0--only-blue.svg" alt="AGPL-3.0-only 授權" /></a>
  <a href="https://github.com/stuartofmine/Nola/releases"><img src="https://img.shields.io/github/v/release/stuartofmine/Nola?display_name=tag&label=Release" alt="最新版本" /></a>
  <img src="https://img.shields.io/badge/Core-Rust%208--Crate%20v2-orange?logo=rust" alt="Rust 8-Crate v2 核心" />
  <img src="https://img.shields.io/badge/Storage-SQLite%20WAL%20%2B%20FTS5-0f766e?logo=sqlite" alt="SQLite WAL + FTS5" />
  <img src="https://img.shields.io/badge/Platforms-macOS%20%7C%20iOS%20%7C%20Android%20%7C%20Win%20%7C%20Linux%20%7C%20Web-111827" alt="全平台支援" />
  <img src="https://img.shields.io/badge/i18n-9%20種語言-6366f1" alt="9 種語言" />
</p>

<p>
  <a href="../../README.md">English</a> ·
  <a href="../../README.zh-CN.md">简体中文</a> ·
  <strong>繁體中文</strong> ·
  <a href="README.ja.md">日本語</a> ·
  <a href="README.ko.md">한국어</a> ·
  <a href="README.de.md">Deutsch</a> ·
  <a href="README.es.md">Español</a> ·
  <a href="README.fr.md">Français</a> ·
  <a href="README.ru.md">Русский</a>
</p>

<p>
  <a href="#權威評測--harness-leaderboard-lite">評測成績</a> ·
  <a href="#王牌功能實錄">王牌功能展示</a> ·
  <a href="#核心能力矩陣">核心能力</a> ·
  <a href="#快速入門">快速入門</a> ·
  <a href="#從原始碼編譯">編譯指南</a> ·
  <a href="#架構設計">架構設計</a> ·
  <a href="../README.md">文件中心</a>
</p>

</div>

---

## 為什麼選擇 Nola？

多數 AI 工具迫使你在兩端妥協：雲端對話應用無法安全操作本機專案與桌面環境，而終端機程式代理則將工作流鎖死在單一電腦上，缺乏行動裝置延續性與統一權限治理。

**Nola 以單一本機優先的 Rust 核心整合兩者優勢：**

- **單一權威 Rust 核心，消除多端狀態分裂** — 對話狀態、串流輸出、工具權限策略、FIFO 核准佇列、草稿與 SQLite WAL + FTS5 儲存皆收斂於 8-crate Rust 工作區（`nola-app`），透過 4 條強一致傳輸層（**HTTP/SSE**、**Daemon JSON-RPC**、**Apple C ABI**、**Android JNI**）同步至各端。
- **全模型與 10 大外部程式 CLI 代理統一編排** — 支援 **18+ 雲端／自架模型預設**（OpenAI、Anthropic、Gemini、Sign in with ChatGPT、DeepSeek、OpenRouter、Ollama、vLLM 等）、端側 **Apple Silicon MLX 與 llama.cpp**，並原生整合 **10 個外部程式 CLI 代理**（**Codex**、**Claude Code**、**Antigravity CLI**、**OpenCode**、**DeepSeek Harness**、**Cursor Agent**、**Kimi Code**、**Qwen Code**、**GitHub Copilot CLI**、**Goose**），具備即時 PTY 終端機接管與 `nola mcp-serve` 全生態工具透傳。
- **長期 Bot + 臨時 `@專家` 雙層協作** — **Bot** 擁有獨立隔離工作區（`soul.md`、`memory.md`、`agents.md`）、自訂頭像與行動端主機存取開關；**`@專家`** 則可在任意對話中即時點名，執行程式碼審查、架構稽核與深度研究。
- **零設定跨網互聯（Tailcat P2P + 端對端加密中繼）** — 手機與 Mac／桌面主機在區域網路配對一次後，切換至 5G 或異地 Wi-Fi 時透過內建 **Tailcat（WireGuard + DERP）** 自動直連，弱網平滑回退至零知識 **AES-256-GCM E2EE 中繼**，免公網 IP、免埠轉發、免中心帳號。
- **縱深權限與作業系統層級沙箱** — 嚴格三段式權限設定檔（`cautious` | `workspace_auto` | `allow_all`）、逐動作核准（單次允許／本工作階段允許／拒絕）、macOS Seatbelt 與行程群組沙箱、SSRF 安全網頁擷取、24 KiB 工具輸出緩衝上限與本機加密憑證保險庫。

---

## 權威評測 — Harness Leaderboard (Lite)

Nola 的單一執行檔 Rust 代理執行環境（`nola run --json --atif-trajectory`）於 Hugging Face [**Harness Leaderboard (Lite)**](https://huggingface.co/spaces/harness-hub/harness-leaderboard?page=lite) 完成第三方固定權重盲測（**Terminal-Bench 2.1** 87 題 + **DeepSWE v1.1** 50 題，共 **137 道工程任務 / 411 輪測試**，`network_policy: deny`），完整 ATIF-v1.7 軌跡公開於 [**Harness Lens (`nola`)**](https://harness-hub-harness-lens.hf.space/#/h/nola)：

- **總榜第 3 名（綜合通過率 `66.9%`，95% CI `62.0%–72.1%`）** — 於 30 個受測代理框架中**統計並列第一梯隊**，與同題集的 **OpenCode**（`66.8%`）、**Oppi**（`66.0%`）、**Grok Build**（`65.3%`）處於同一水準，差距遠小於信賴區間。
- 搭配 `DeepSeek-V4.1-Flash (low)` 時，**DeepSWE v1.1 通過率達 `80.0%`（`40/50`）**，綜合通過率 **`77.4%`**（單題平均成本 `$0.051`）；搭配 `GLM-5.3-Flash (low)` 綜合通過率 **`65.3%`**。

---

## 王牌功能實錄

> 以下 5 組展示皆為於真實 `nola` 主機與用戶端實機錄製、經幀間差分最佳化的 **1280×800 高畫質 GIF**，免載入大型影片即可於頁面內流暢預覽。

### 1. 工作區深度推理、即時 Mermaid 圖表與可稽核工具軌跡

<p align="center">
  <img src="../demos/flagship-1-workspace-reasoning.gif" alt="Nola 工作區推理實錄：read_file 工具軌跡、即時 Mermaid 架構圖、表格與程式碼區塊" width="100%" />
</p>

### 2. 統一模型中心、本機 MLX/llama.cpp 與 10 大外部程式代理

<p align="center">
  <img src="../demos/flagship-2-models-and-external-agents.gif" alt="Nola 模型中心：API 模型、本機 MLX/llama.cpp 與 10 大外部程式 CLI 代理" width="100%" />
</p>

### 3. 長期 Bot（`soul.md` / `memory.md` / `agents.md`）與臨時 `@專家` 協作

<p align="center">
  <img src="../demos/flagship-3-bots-and-experts.gif" alt="Nola Bot 工作台編輯 soul.md 與 memory.md、Bot 對話與 @專家 即時點名" width="100%" />
</p>

### 4. 跨裝置主機配對、Tailcat P2P 隧道與原生行動端體驗

<p align="center">
  <img src="../demos/flagship-4-cross-device-mobile.gif" alt="Nola 桌面主機到純黑 OLED 深色與淺色原生行動端跨裝置體驗" width="100%" />
  <br />
  <sub>🖥️ <a href="../demos/mac-host.gif">Mac 共享主機動圖</a></sub>
</p>

### 5. Skills、MCP、自訂工具集、自動化與瀏覽器／桌面控制

<p align="center">
  <img src="../demos/flagship-5-a2ui-skills-automations.gif" alt="Nola 技能中心、MCP、自訂工具集、自動化與 9 語言設定" width="100%" />
  <br />
  <sub>🌐 <a href="../demos/browser.gif">瀏覽器自動化動圖</a> · 🖱️ <a href="../demos/desktop.gif">桌面控制動圖</a></sub>
</p>

---

## 核心能力矩陣

| 類別 | 核心能力 |
| --- | --- |
| **雲端與自架模型** | 18+ 提供方預設（OpenAI Responses/Chat、Anthropic、Google Gemini、Sign in with ChatGPT、DeepSeek、OpenRouter、xAI、Mistral、Groq、Ollama、vLLM、LM Studio 等）+ 儲存前模型自動探索 |
| **端側本機推理** | Apple Silicon 原生 **MLX** 與跨平台 **llama.cpp**（CPU / Metal / Vulkan / CUDA），依硬體記憶體自動推薦最佳 128K 量化模型 |
| **外部程式 CLI 代理** | **Codex**、**Claude Code**、**Antigravity CLI**、**OpenCode**、**DeepSeek Harness**、**Cursor Agent**、**Kimi Code**、**Qwen Code**、**GitHub Copilot CLI**、**Goose** — 隔離執行、即時 PTY 接管與 `nola mcp-serve` 工具橋接 |
| **工作區與程式碼工具** | 原子檔案寫入管線、ripgrep/glob 搜尋、**LSP 語言服務池**、OS 沙箱 Shell/PTY、Git 檢閱與 Linked Worktree、QuickJS、PDF/Office/音訊解析、24 KiB `OutputStore` |
| **瀏覽器與桌面控制** | 託管 CDP Chromium + **Nola Native Browser Bridge** 接管已登入 Chrome 分頁；macOS / Windows 原生 `computer` 桌面操作；macOS 行事曆、提醒事項與備忘錄整合 |
| **Bot、專家與生態系** | 長期 **Bot**（`soul.md` / `memory.md` / `agents.md`、行動存取）、臨時 **`@專家`** 與房間、**A2UI（`nola-ui`）** 生成式介面、GitHub **Skills**、**MCP**（OAuth 2.1）、**工具集**、Pi/DSH **外掛** |
| **自動化與訊息管道** | Cron／單次 **自動化**、背景 **Goal/SOP**、異質多機 **Worker** 派發、**Telegram / 飛書 / 微信** 訊息橋接 |
| **多端與在地化** | 原生 **macOS**、**iOS/iPadOS**、**Android**、**Windows（Tauri 2）**、**Web（Svelte 5）**、**Linux CLI / TUI** — 全端完整支援 **9 種語言** |

---

## 快速入門

### 1. 安裝預編譯發行版

```sh
# Homebrew（macOS Apple Silicon / Intel 與 Linux）
brew tap stuartofmine/nola https://github.com/stuartofmine/Nola.git
brew install stuartofmine/nola/nola          # 安裝 CLI、TUI 與 Web Host
brew install --cask stuartofmine/nola/nola   # 安裝 macOS 原生桌面端

# npm（macOS 與 Linux）— 官方套件名稱為 nola-cli
npm install -g nola-cli
npx nola-cli
```

macOS、Windows、Android 與 Linux 靜態 `musl` 安裝檔亦可至 [GitHub Releases](https://github.com/stuartofmine/Nola/releases) 下載。

### 2. 終端機 CLI、TUI 與 Web Host

```sh
nola config init && nola config check && nola config apply
nola                                           # 啟動互動式終端對話
nola --resume                                  # 恢復最近一次對話
nola web --host 127.0.0.1 --port 5001          # 啟動本機 Web Host
```

從 GitHub 新增 Skill：在對話中告訴 Nola、開啟應用程式的 Skill 頁面，或在終端中輸入 `/skills install <owner>/<repo>`。

### 3. 手機配對主機與已登入 Chrome 橋接

- 在 macOS 開啟 **設定 → 連線 → 共享這台 Mac**，區域網路配對一次後即可透過內建 **Tailcat** 在 5G／異地 Wi-Fi 自動續連。詳見[連線指南](../guide/README.md#从手机连接电脑)。
- 安裝 [Nola Native Browser Bridge](https://chromewebstore.google.com/detail/jehlokkgfkkahdepoanebeonapkdbbic) 擴充功能；原始碼執行時於 macOS/Linux 執行一次：
  ```sh
  bash apps/web/native_browser/install_host.sh --extension-id jehlokkgfkkahdepoanebeonapkdbbic --server-url http://127.0.0.1:5001
  ```

---

## 架構設計

```mermaid
flowchart TB
  subgraph Clients["原生與 Web 用戶端（9 種語言）"]
    Mac["macOS (SwiftUI / AppKit)"]
    iOS["iOS / iPadOS (SwiftUI)"]
    Android["Android (Jetpack Compose)"]
    Win["Windows (Tauri 2 + WebView2)"]
    Web["Web (Svelte 5) & CLI / TUI"]
  end
  subgraph Transports["4 條強一致傳輸 + 混合跨網通道"]
    HTTP["HTTP / SSE & WebSocket"]
    RPC["Daemon JSON-RPC"]
    FFI["C ABI (Apple) & JNI (Android)"]
    Mesh["Tailcat (WireGuard+DERP) + E2EE 中繼"]
  end
  subgraph Core["統一 8-Crate Rust 核心 (nola-app)"]
    Engine["nola-engine · nola-tools · nola-modules · nola-llm · nola-mcp · nola-store"]
  end
  subgraph External["外部生態"]
    ExtCLI["10 大外部 CLI 代理 (nola mcp-serve & PTY)"]
    Workers["異質驗證 Worker 節點"]
  end
  Clients --> Transports --> Core
  Core <--> External
```

---

## 從原始碼編譯

| 目標平台 | 必要工具鏈 |
| --- | --- |
| **CLI、TUI 與 Web Host** | 穩定版 **Rust**（`rustup`）、**Node.js ≥ 24**、Git |
| **Linux 靜態 `musl`** | **Docker** + Node.js ≥ 24 |
| **macOS / iOS / iPadOS** | macOS + **Xcode 16+**、Rust Apple 目標 |
| **Android** | **JDK 21**、**Android SDK & NDK**、`cargo-ndk`、Rust Android 目標 |
| **Windows（Tauri 2）** | Windows 10/11、**Rust MSVC**、Visual Studio C++ 建置工具、CMake、Node.js ≥ 24 |

```sh
# 1. CLI、TUI 與 Web Host
npm --prefix apps/web/frontend ci && npm --prefix apps/web/frontend run build
cargo build --locked --release -p nola-app --bin nola
./target/release/nola web --host 127.0.0.1 --port 5001 --web-root "$PWD/apps/web"

# 2. Linux 靜態 musl 發行檔
./scripts/build_linux_musl_release.sh --arch x86_64

# 3. macOS（無簽章測試請務必使用 -configuration Test）
rustup target add aarch64-apple-darwin
./scripts/build_apple_core.sh
xcodebuild build-for-testing -project apple/Nola.xcodeproj -scheme NolaMac -configuration Test \
  -destination 'platform=macOS,arch=arm64' ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO

# 4. iOS 模擬器
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
xcodebuild build -project apple/Nola.xcodeproj -scheme Nola \
  -destination 'generic/platform=iOS Simulator' ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO

# 5. Android
rustup target add aarch64-linux-android x86_64-linux-android
./scripts/build_android_core.sh apps/android/app/src/main/cpp/prebuilt
cd apps/android && ./gradlew assembleDebug

# 6. Windows (PowerShell): cd apps/windows; npm ci; npm run dist:x64

# 7. 契約束縛檢查與真實環境 E2E 測試
python3 scripts/generate_command_contract.py --check
python3 scripts/check_source_layout.py && python3 scripts/check_docs.py
cargo test --locked -p nola-app --test real_runtime_e2e < /dev/null
node --test apps/web/tests/real_browser_e2e.mjs
./scripts/run_real_e2e_suite.sh
```

---

## 致謝

Nola 的結構化修補程式解析與危險指令偵測改寫自 [OpenAI Codex](https://github.com/openai/codex)（Apache-2.0）。Bot 的 `soul.md` / `agents.md` / `memory.md` 檔案慣例受 [OpenClaw](https://github.com/openclaw/openclaw) 啟發。設計過程中也參考了 [OpenCode](https://github.com/anomalyco/opencode) 與 [pi](https://github.com/earendil-works/pi) 的公開原始碼。感謝這些專案。包含的第三方程式碼請見 [THIRD_PARTY_NOTICES.md](../../LICENSES/THIRD_PARTY_NOTICES.md)。

---

## 文件與授權

[使用指南](../guide/README.md) · [架構總覽](../architecture/README.md) · [平台指南](../platforms/README.md) · [設計系統](../design/README.md) · [發行說明](../../release/README.md) · [貢獻指南](../../CONTRIBUTING.md) · [安全政策](../../SECURITY.md) · [AGPL-3.0-only](../../LICENSE)
