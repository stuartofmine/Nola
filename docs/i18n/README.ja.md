<div align="center">

<img src="../demos/nola-app-icon.png" alt="Nola アプリアイコン" width="84" height="84" />

# Nola

**ローカルファーストなパーソナル AI アシスタント ＆ マルチエージェント実行ランタイム**
*単一の権威ある Rust コアで macOS・iOS・Android・Windows・Linux・Web・CLI・TUI をネイティブ駆動。*

<p>
  <a href="https://huggingface.co/spaces/harness-hub/harness-leaderboard?page=lite"><img src="https://img.shields.io/badge/Harness%20Leaderboard%20Lite-%233%20%C2%B7%2066.9%25%20(Top%20Tier)-FFD21E?logo=huggingface&logoColor=000&labelColor=111827" alt="Harness Leaderboard Lite #3 · 66.9%" /></a>
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/License-AGPL--3.0--only-blue.svg" alt="AGPL-3.0-only License" /></a>
  <a href="https://github.com/stuartofmine/Nola/releases"><img src="https://img.shields.io/github/v/release/stuartofmine/Nola?display_name=tag&label=Release" alt="Latest Release" /></a>
  <img src="https://img.shields.io/badge/Core-Rust%208--Crate%20v2-orange?logo=rust" alt="Rust 8-Crate v2 Core" />
  <img src="https://img.shields.io/badge/Storage-SQLite%20WAL%20%2B%20FTS5-0f766e?logo=sqlite" alt="SQLite WAL + FTS5" />
  <img src="https://img.shields.io/badge/Platforms-macOS%20%7C%20iOS%20%7C%20Android%20%7C%20Win%20%7C%20Linux%20%7C%20Web-111827" alt="All Platforms" />
  <img src="https://img.shields.io/badge/i18n-9%20Languages-6366f1" alt="9 Languages" />
</p>

<p>
  <a href="../../README.md">English</a> ·
  <a href="../../README.zh-CN.md">简体中文</a> ·
  <a href="README.zh-TW.md">繁體中文</a> ·
  <strong>日本語</strong> ·
  <a href="README.ko.md">한국어</a> ·
  <a href="README.de.md">Deutsch</a> ·
  <a href="README.es.md">Español</a> ·
  <a href="README.fr.md">Français</a> ·
  <a href="README.ru.md">Русский</a>
</p>

<p>
  <a href="#ベンチマーク--harness-leaderboard-lite">ベンチマーク</a> ·
  <a href="#主な機能デモhd-gif">機能デモ</a> ·
  <a href="#機能マトリクス">機能一覧</a> ·
  <a href="#クイックスタート">クイックスタート</a> ·
  <a href="#ソースからのビルド">ビルドガイド</a> ·
  <a href="#アーキテクチャ">アーキテクチャ</a> ·
  <a href="../README.md">ドキュメント</a>
</p>

</div>

---

## Nola が選ばれる理由

クラウド型チャットはローカル開発環境へ安全にアクセスできず、ターミナル型エージェントは単一マシンに閉じがちです。**Nola はローカルファーストな単一 Rust コアで両者を統合します：**

- **単一の権威ある Rust コア（8-crate `v2`）** — 会話状態・ストリーミング・権限制御・FIFO 承認キュー・下書き・SQLite WAL + FTS5 を `nola-app` に集約し、4 つの同期トランスポート（**HTTP/SSE**・**Daemon JSON-RPC**・**Apple C ABI**・**Android JNI**）で全クライアントを統一。
- **全モデル ＆ 10 種の外部コーディング CLI エージェントを統合** — **18 以上のクラウド／セルフホスト LLM プリセット**、ローカル **Apple Silicon MLX / llama.cpp** に加え、**Codex**・**Claude Code**・**Antigravity CLI**・**OpenCode**・**DeepSeek Harness**・**Cursor Agent**・**Kimi Code**・**Qwen Code**・**GitHub Copilot CLI**・**Goose** の 10 種の外部 CLI をネイティブ統合（リアルタイム PTY 引き継ぎ ＆ `nola mcp-serve` ツールブリッジ対応）。
- **永続的な Bot と一時的な `@Experts`** — 独立ワークスペース（`soul.md` / `memory.md` / `agents.md`）とモバイルアクセス制御を持つ長期型 **Bot** と、レビューや調査のために会話内で即座に呼び出せる **`@Experts`** を使い分けられます。
- **ゼロ設定のクロスネットワーク接続（Tailcat P2P + E2EE リレー）** — LAN で一度ペアリングすれば、5G や外出先 Wi-Fi でも内蔵 **Tailcat（WireGuard + DERP）** とゼロ知識 **AES-256-GCM E2EE リレー** で自動接続。ポート開放も中央アカウントサーバーも不要です。
- **多層防御の権限ポリシーと OS サンドボックス** — `cautious` | `workspace_auto` | `allow_all` の 3 段階プロファイル、アクション別承認（1 回のみ / セッション中許可 / 拒否）、macOS Seatbelt サンドボックス、SSRF 防御、ローカル暗号化ボールトを標準装備。

---

## ベンチマーク — Harness Leaderboard (Lite)

Nola の単一バイナリ Rust エージェント（`nola run --json --atif-trajectory`）は、Hugging Face の [**Harness Leaderboard (Lite)**](https://huggingface.co/spaces/harness-hub/harness-leaderboard?page=lite)（モデル固定・オフライン隔離での **Terminal-Bench 2.1** 87 課題 ＋ **DeepSWE v1.1** 50 課題 ＝ **計 137 課題 / 411 試行**）において独立評価されています（ATIF-v1.7 軌跡監査：[**Harness Lens (`nola`)**](https://harness-hub-harness-lens.hf.space/#/h/nola)）：

- **総合 3 位（解決率 `66.9%`、95% CI `62.0%–72.1%`）** — 評価対象 30 ハーネス中で**統計的トップグループ（1 位タイ群）**に入り、同一課題セットの **OpenCode**（`66.8%`）・**Oppi**（`66.0%`）・**Grok Build**（`65.3%`）と同水準。差は信頼区間よりはるかに小さい。
- `DeepSeek-V4.1-Flash (low)` 構成では **DeepSWE v1.1 で `80.0%`（`40/50`）**、総合 **`77.4%`**（1 試行あたり平均 `$0.051`）を達成。

---

## 主な機能デモ（HD GIF）

> 以下のデモはすべて実稼働中の `nola` ホストとクライアントで収録し、差分最適化された軽量 **1280×800 HD GIF** です（重い動画読み込みなしで即座に再生されます）。

### 1. ワークスペース推論・リアルタイム Mermaid 図・監査可能なツール履歴

<p align="center">
  <img src="../demos/flagship-1-workspace-reasoning.gif" alt="ワークスペース推論・Mermaid 図・テーブル・ツール履歴のデモ" width="100%" />
</p>

### 2. 統合モデルハブ・オンデバイス MLX/llama.cpp ＆ 10 種の外部コーディングエージェント

<p align="center">
  <img src="../demos/flagship-2-models-and-external-agents.gif" alt="API モデル・ローカル MLX/llama.cpp・10 種の外部 CLI エージェントのデモ" width="100%" />
</p>

### 3. 永続 Bot（`soul.md` / `memory.md` / `agents.md`）＆ `@Experts` 連携

<p align="center">
  <img src="../demos/flagship-3-bots-and-experts.gif" alt="Bot Studio と @Experts 呼び出しのデモ" width="100%" />
</p>

### 4. デバイス間ホスト連携・Tailcat P2P ＆ ネイティブモバイル体験

<p align="center">
  <img src="../demos/flagship-4-cross-device-mobile.gif" alt="デスクトップホストと OLED ダーク／ライトのモバイル体験デモ" width="100%" />
  <br />
  <sub>🖥️ <a href="../demos/mac-host.gif">Mac ホスト共有 GIF</a></sub>
</p>

### 5. Skills・MCP・カスタムツールセット・自動化 ＆ ブラウザ／デスクトップ制御

<p align="center">
  <img src="../demos/flagship-5-a2ui-skills-automations.gif" alt="Skills・MCP・ツールセット・自動化・9 言語設定のデモ" width="100%" />
  <br />
  <sub>🌐 <a href="../demos/browser.gif">ブラウザ自動操作 GIF</a> · 🖱️ <a href="../demos/desktop.gif">デスクトップ制御 GIF</a></sub>
</p>

---

## 機能マトリクス

| カテゴリ | 主な機能 |
| --- | --- |
| **LLM プロバイダー** | 18+ プリセット（OpenAI Responses/Chat、Anthropic、Gemini、Sign in with ChatGPT、DeepSeek、OpenRouter、xAI、Ollama、vLLM、LM Studio 等）＋保存前モデル検出 |
| **ローカル推論** | Apple Silicon **MLX** ＆ クロスプラットフォーム **llama.cpp**（CPU / Metal / Vulkan / CUDA） |
| **外部 CLI エージェント** | **Codex**、**Claude Code**、**Antigravity CLI**、**OpenCode**、**DeepSeek Harness**、**Cursor Agent**、**Kimi Code**、**Qwen Code**、**GitHub Copilot CLI**、**Goose**（PTY 引き継ぎ ＆ `nola mcp-serve`） |
| **開発ツール** | アトミックファイル編集、ripgrep/glob、**LSP プール**、OS サンドボックス Shell/PTY、Git レビュー ＆ Worktree、QuickJS、PDF/Office/音声解析、24 KiB `OutputStore` |
| **ブラウザ ＆ デスクトップ** | マネージド CDP Chromium ＋ログイン済み Chrome 用 **Nola Native Browser Bridge**、macOS/Windows `computer` 制御、macOS カレンダー／リマインダー／メモ連携 |
| **エコシステム ＆ 自動化** | 永続 **Bot**、**`@Experts`**、**A2UI**、GitHub **Skills**、**MCP**（OAuth 2.1）、**Toolsets**、Cron 自動化、Telegram / Feishu / WeChat チャネル、全 **9 言語** 対応 |

---

## クイックスタート

```sh
# Homebrew（macOS Apple Silicon / Intel ＆ Linux）
brew tap stuartofmine/nola https://github.com/stuartofmine/Nola.git
brew install stuartofmine/nola/nola          # CLI・TUI・Web Host
brew install --cask stuartofmine/nola/nola   # macOS ネイティブアプリ

# npm（公式パッケージ名は nola-cli）
npm install -g nola-cli
npx nola-cli
```

macOS・Windows・Android・Linux 静的 `musl` バイナリは [GitHub Releases](https://github.com/stuartofmine/Nola/releases) から入手できます。

```sh
# 初期設定・対話開始・Web Host 起動
nola config init && nola config check && nola config apply
nola                                           # ターミナル対話
nola --resume                                  # 直前のセッションを再開
nola web --host 127.0.0.1 --port 5001          # ローカル Web Host 起動
```

ログイン済み Chrome タブを接続する場合は [Nola Native Browser Bridge](https://chromewebstore.google.com/detail/jehlokkgfkkahdepoanebeonapkdbbic) をインストールし、ソース実行時は以下を 1 回実行してください：

```sh
bash apps/web/native_browser/install_host.sh --extension-id jehlokkgfkkahdepoanebeonapkdbbic --server-url http://127.0.0.1:5001
```

---

## アーキテクチャ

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

## ソースからのビルド

| ターゲット | 必要なツールチェーン |
| --- | --- |
| **CLI / TUI / Web Host** | Stable **Rust**（`rustup`）、**Node.js ≥ 24**、Git |
| **静的 Linux `musl`** | **Docker** + Node.js ≥ 24 |
| **macOS / iOS / iPadOS** | macOS + **Xcode 16+**、Rust Apple ターゲット |
| **Android** | **JDK 21**、**Android SDK & NDK**、`cargo-ndk`、Rust Android ターゲット |
| **Windows（Tauri 2）** | Windows 10/11、**Rust MSVC**、VS C++ Build Tools、CMake、Node.js ≥ 24 |

```sh
# 1. CLI・TUI・Web Host
npm --prefix apps/web/frontend ci && npm --prefix apps/web/frontend run build
cargo build --locked --release -p nola-app --bin nola
./target/release/nola web --host 127.0.0.1 --port 5001 --web-root "$PWD/apps/web"

# 2. 静的 Linux musl バイナリ
./scripts/build_linux_musl_release.sh --arch x86_64

# 3. macOS（未署名テストビルドは必ず -configuration Test を指定）
rustup target add aarch64-apple-darwin
./scripts/build_apple_core.sh
xcodebuild build-for-testing -project apple/Nola.xcodeproj -scheme NolaMac -configuration Test \
  -destination 'platform=macOS,arch=arm64' ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO

# 4. iOS シミュレータ
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
xcodebuild build -project apple/Nola.xcodeproj -scheme Nola \
  -destination 'generic/platform=iOS Simulator' ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO

# 5. Android
rustup target add aarch64-linux-android x86_64-linux-android
./scripts/build_android_core.sh apps/android/app/src/main/cpp/prebuilt
cd apps/android && ./gradlew assembleDebug

# 6. Windows (PowerShell): cd apps/windows; npm ci; npm run dist:x64

# 7. 契約検証 ＆ 実環境 E2E テスト
python3 scripts/generate_command_contract.py --check
python3 scripts/check_source_layout.py && python3 scripts/check_docs.py
cargo test --locked -p nola-app --test real_runtime_e2e < /dev/null
node --test apps/web/tests/real_browser_e2e.mjs
./scripts/run_real_e2e_suite.sh
```

---

## 謝辞

Nola の構造化パッチの解析と危険なコマンドの検出は [OpenAI Codex](https://github.com/openai/codex)（Apache-2.0）を改変したものです。Bot の `soul.md` / `agents.md` / `memory.md` というファイル構成は [OpenClaw](https://github.com/openclaw/openclaw) の慣例にならっています。設計にあたっては [OpenCode](https://github.com/anomalyco/opencode) と [pi](https://github.com/earendil-works/pi) の公開ソースも参考にしました。各プロジェクトに感謝します。含まれる第三者のコードは [THIRD_PARTY_NOTICES.md](../../LICENSES/THIRD_PARTY_NOTICES.md) を参照してください。

---

## ドキュメント ＆ ライセンス

[ユーザーガイド (EN)](../guide/README.en.md) · [アーキテクチャ](../architecture/README.en.md) · [プラットフォームガイド](../platforms/README.md) · [デザイン](../design/README.md) · [リリース](../../release/README.md) · [コントリビューション](../../CONTRIBUTING.md) · [セキュリティ](../../SECURITY.md) · [AGPL-3.0-only](../../LICENSE)
