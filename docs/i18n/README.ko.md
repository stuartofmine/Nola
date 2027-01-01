<div align="center">

<img src="../demos/nola-app-icon.png" alt="Nola 앱 아이콘" width="84" height="84" />

# Nola

**로컬 퍼스트 개인 AI 어시스턴트 & 멀티 에이전트 엔지니어링 런타임**
*단일 권위 Rust 코어로 macOS · iOS · Android · Windows · Linux · Web · CLI · TUI를 네이티브 구동합니다.*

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
  <a href="README.ja.md">日本語</a> ·
  <strong>한국어</strong> ·
  <a href="README.de.md">Deutsch</a> ·
  <a href="README.es.md">Español</a> ·
  <a href="README.fr.md">Français</a> ·
  <a href="README.ru.md">Русский</a>
</p>

<p>
  <a href="#벤치마크--harness-leaderboard-lite">벤치마크</a> ·
  <a href="#핵심-기능-데모-hd-gif">핵심 데모</a> ·
  <a href="#기능-매트릭스">기능 요약</a> ·
  <a href="#빠른-시작">빠른 시작</a> ·
  <a href="#소스에서-빌드하기">빌드 가이드</a> ·
  <a href="#아키텍처">아키텍처</a> ·
  <a href="../README.md">문서</a>
</p>

</div>

---

## 왜 Nola인가요?

클라우드 채팅 앱은 로컬 저장소와 데스크톱에 안전하게 접근하기 어렵고, 터미널 코딩 에이전트는 단일 머신에 갇혀 모바일 연속성과 통합 권한 관리가 부족합니다. **Nola는 단일 로컬 퍼스트 Rust 코어로 두 세계를 하나로 결합합니다.**

- **단일 권위 Rust 코어 (8-crate `v2`)** — 대화 상태, 스트리밍, 권한 정책, FIFO 승인 큐, 임시 저장, SQLite WAL + FTS5를 `nola-app`에 통합하고 4개 동기화 전송 계층(**HTTP/SSE**, **Daemon JSON-RPC**, **Apple C ABI**, **Android JNI**)으로 모든 클라이언트를 연결합니다.
- **모든 모델 & 10개 외부 코딩 CLI 에이전트 통합** — **18+ 클라우드/자체 호스팅 LLM 프리셋**, 온디바이스 **Apple Silicon MLX & llama.cpp**, 그리고 **10개 외부 CLI 에이전트**(**Codex**, **Claude Code**, **Antigravity CLI**, **OpenCode**, **DeepSeek Harness**, **Cursor Agent**, **Kimi Code**, **Qwen Code**, **GitHub Copilot CLI**, **Goose**)를 실시간 PTY 터미널 제어 및 `nola mcp-serve` 도구 브리지와 함께 오케스트레이션합니다.
- **영구 Bot + 일시적 `@Experts`** — 독립 워크스페이스(`soul.md`, `memory.md`, `agents.md`)와 모바일 호스트 접근 제어를 갖춘 장기 **Bot**, 그리고 대화 중 즉시 호출해 코드 리뷰와 리서치를 맡길 수 있는 **`@Experts`**를 모두 지원합니다.
- **제로 설정 크로스 네트워크 메시 (Tailcat P2P + E2EE 릴레이)** — LAN에서 한 번 페어링하면 5G나 외부 Wi-Fi에서도 내장 **Tailcat(WireGuard + DERP)** 및 영지식 **AES-256-GCM E2EE 릴레이**로 포트 포워딩 없이 안전하게 연결됩니다.
- **다층 보안 권한 & OS 샌드박스** — 3단계 권한 프로필(`cautious` | `workspace_auto` | `allow_all`), 작업별 승인(1회 허용 / 세션 허용 / 거부), macOS Seatbelt 샌드박스, SSRF 방어, 암호화된 로컬 자격 증명 금고를 제공합니다.

---

## 벤치마크 — Harness Leaderboard (Lite)

Nola의 단일 바이너리 Rust 에이전트 하네스(`nola run --json --atif-trajectory`)는 Hugging Face [**Harness Leaderboard (Lite)**](https://huggingface.co/spaces/harness-hub/harness-leaderboard?page=lite)(고정 오픈 웨이트 모델 · 오프라인 격리 조건에서 **Terminal-Bench 2.1** 87개 + **DeepSWE v1.1** 50개 = **총 137개 실제 엔지니어링 과제 / 411회 시도**)에서 독립 검증되었습니다([**Harness Lens (`nola`)**](https://harness-hub-harness-lens.hf.space/#/h/nola) ATIF-v1.7 궤적 공개):

- **전체 3위 (종합 통과율 `66.9%`, 95% CI `62.0%–72.1%`)** — 평가된 30개 에이전트 하네스 중 **통계적 최상위 그룹(공동 1위권)**에 올랐으며, 동일 과제 기준 **OpenCode**(`66.8%`), **Oppi**(`66.0%`), **Grok Build**(`65.3%`)와 같은 수준입니다. 차이는 신뢰구간보다 훨씬 작습니다.
- `DeepSeek-V4.1-Flash (low)` 조합에서 **DeepSWE v1.1 `80.0%`(`40/50`)**, 종합 **`77.4%`**(시도당 평균 비용 `$0.051`)를 달성했습니다.

---

## 핵심 기능 데모 (HD GIF)

> 아래의 모든 데모는 실제 구동 중인 `nola` 호스트와 클라이언트에서 직접 녹화한 프레임 차분 최적화 **1280×800 HD GIF**로, 무거운 동영상 로딩 없이 즉시 재생됩니다.

### 1. 워크스페이스 추론, 실시간 Mermaid 다이어그램 및 도구 추적

<p align="center">
  <img src="../demos/flagship-1-workspace-reasoning.gif" alt="워크스페이스 추론, Mermaid 다이어그램 및 도구 실행 추적 데모" width="100%" />
</p>

### 2. 통합 모델 허브, 온디바이스 MLX/llama.cpp 및 10개 외부 코딩 에이전트

<p align="center">
  <img src="../demos/flagship-2-models-and-external-agents.gif" alt="API 모델, 로컬 MLX/llama.cpp 및 10개 외부 CLI 에이전트 허브 데모" width="100%" />
</p>

### 3. 영구 Bot (`soul.md` / `memory.md` / `agents.md`) & `@Experts` 협업

<p align="center">
  <img src="../demos/flagship-3-bots-and-experts.gif" alt="Bot 스튜디오 및 @Experts 인라인 호출 데모" width="100%" />
</p>

### 4. 크로스 디바이스 호스트 페어링, Tailcat P2P & 네이티브 모바일 경험

<p align="center">
  <img src="../demos/flagship-4-cross-device-mobile.gif" alt="데스크톱 호스트와 OLED 다크/라이트 네이티브 모바일 경험 데모" width="100%" />
  <br />
  <sub>🖥️ <a href="../demos/mac-host.gif">Mac 호스트 공유 GIF</a></sub>
</p>

### 5. Skills, MCP, 커스텀 툴셋, 자동화 & 브라우저/데스크톱 제어

<p align="center">
  <img src="../demos/flagship-5-a2ui-skills-automations.gif" alt="Skills, MCP, 툴셋, 자동화 및 9개 언어 설정 데모" width="100%" />
  <br />
  <sub>🌐 <a href="../demos/browser.gif">브라우저 자동화 GIF</a> · 🖱️ <a href="../demos/desktop.gif">데스크톱 제어 GIF</a></sub>
</p>

---

## 기능 매트릭스

| 영역 | 주요 기능 |
| --- | --- |
| **LLM 프로바이더** | 18+ 프리셋(OpenAI Responses/Chat, Anthropic, Gemini, Sign in with ChatGPT, DeepSeek, OpenRouter, xAI, Ollama, vLLM, LM Studio 등) + 저장 전 모델 검색 |
| **로컬 추론** | Apple Silicon **MLX** & 크로스 플랫폼 **llama.cpp** (CPU / Metal / Vulkan / CUDA) |
| **외부 CLI 에이전트** | **Codex**, **Claude Code**, **Antigravity CLI**, **OpenCode**, **DeepSeek Harness**, **Cursor Agent**, **Kimi Code**, **Qwen Code**, **GitHub Copilot CLI**, **Goose** (PTY 제어 & `nola mcp-serve`) |
| **워크스페이스 도구** | 원자적 파일 편집, ripgrep/glob, **LSP 풀**, OS 샌드박스 Shell/PTY, Git 리뷰 & Worktree, QuickJS, PDF/Office/오디오 리더, 24 KiB `OutputStore` |
| **브라우저 & 데스크톱** | 관리형 CDP Chromium + 로그인된 Chrome용 **Nola Native Browser Bridge**, macOS/Windows `computer` 제어, macOS 캘린더/미리 알림/메모 |
| **생태계 & 자동화** | 영구 **Bot**, **`@Experts`**, **A2UI**, GitHub **Skills**, **MCP**(OAuth 2.1), **Toolsets**, Cron 자동화, Telegram/Feishu/WeChat 브리지, **9개 언어** 지원 |

---

## 빠른 시작

```sh
# Homebrew (macOS Apple Silicon / Intel & Linux)
brew tap stuartofmine/nola https://github.com/stuartofmine/Nola.git
brew install stuartofmine/nola/nola          # CLI, TUI 및 Web Host
brew install --cask stuartofmine/nola/nola   # macOS 네이티브 데스크톱 앱

# npm (공식 패키지 이름은 nola-cli)
npm install -g nola-cli
npx nola-cli
```

macOS, Windows, Android, Linux 정적 `musl` 설치 파일은 [GitHub Releases](https://github.com/stuartofmine/Nola/releases)에서 다운로드할 수 있습니다.

```sh
nola config init && nola config check && nola config apply
nola                                           # 대화형 터미널 시작
nola --resume                                  # 최근 세션 이어가기
nola web --host 127.0.0.1 --port 5001          # 로컬 Web Host 실행
```

로그인된 Chrome 탭 연결은 [Nola Native Browser Bridge](https://chromewebstore.google.com/detail/jehlokkgfkkahdepoanebeonapkdbbic) 설치 후 소스 실행 시 아래를 한 번 실행하세요:

```sh
bash apps/web/native_browser/install_host.sh --extension-id jehlokkgfkkahdepoanebeonapkdbbic --server-url http://127.0.0.1:5001
```

---

## 아키텍처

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

## 소스에서 빌드하기

| 대상 | 필수 도구 |
| --- | --- |
| **CLI / TUI / Web Host** | Stable **Rust** (`rustup`), **Node.js ≥ 24**, Git |
| **정적 Linux `musl`** | **Docker** + Node.js ≥ 24 |
| **macOS / iOS / iPadOS** | macOS + **Xcode 16+**, Rust Apple 타겟 |
| **Android** | **JDK 21**, **Android SDK & NDK**, `cargo-ndk`, Rust Android 타겟 |
| **Windows (Tauri 2)** | Windows 10/11, **Rust MSVC**, VS C++ Build Tools, CMake, Node.js ≥ 24 |

```sh
# 1. CLI, TUI 및 Web Host
npm --prefix apps/web/frontend ci && npm --prefix apps/web/frontend run build
cargo build --locked --release -p nola-app --bin nola
./target/release/nola web --host 127.0.0.1 --port 5001 --web-root "$PWD/apps/web"

# 2. 정적 Linux musl 바이너리
./scripts/build_linux_musl_release.sh --arch x86_64

# 3. macOS (서명 없는 테스트 빌드는 반드시 -configuration Test 사용)
rustup target add aarch64-apple-darwin
./scripts/build_apple_core.sh
xcodebuild build-for-testing -project apple/Nola.xcodeproj -scheme NolaMac -configuration Test \
  -destination 'platform=macOS,arch=arm64' ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO

# 4. iOS 시뮬레이터
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
xcodebuild build -project apple/Nola.xcodeproj -scheme Nola \
  -destination 'generic/platform=iOS Simulator' ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO

# 5. Android
rustup target add aarch64-linux-android x86_64-linux-android
./scripts/build_android_core.sh apps/android/app/src/main/cpp/prebuilt
cd apps/android && ./gradlew assembleDebug

# 6. Windows (PowerShell): cd apps/windows; npm ci; npm run dist:x64

# 7. 계약 검증 & 실환경 E2E 테스트
python3 scripts/generate_command_contract.py --check
python3 scripts/check_source_layout.py && python3 scripts/check_docs.py
cargo test --locked -p nola-app --test real_runtime_e2e < /dev/null
node --test apps/web/tests/real_browser_e2e.mjs
./scripts/run_real_e2e_suite.sh
```

---

## 감사의 말

Nola의 구조화된 패치 분석과 위험 명령 감지는 [OpenAI Codex](https://github.com/openai/codex)(Apache-2.0)를 수정한 것입니다. Bot의 `soul.md` / `agents.md` / `memory.md` 파일 구성은 [OpenClaw](https://github.com/openclaw/openclaw)의 관례를 따릅니다. 설계 과정에서 [OpenCode](https://github.com/anomalyco/opencode)와 [pi](https://github.com/earendil-works/pi)의 공개 소스도 참고했습니다. 모든 프로젝트에 감사드립니다. 포함된 제3자 코드는 [THIRD_PARTY_NOTICES.md](../../LICENSES/THIRD_PARTY_NOTICES.md)에 있습니다.

---

## 문서 & 라이선스

[사용자 가이드 (EN)](../guide/README.en.md) · [아키텍처](../architecture/README.en.md) · [플랫폼 가이드](../platforms/README.md) · [디자인](../design/README.md) · [릴리스](../../release/README.md) · [기여하기](../../CONTRIBUTING.md) · [보안](../../SECURITY.md) · [AGPL-3.0-only](../../LICENSE)
