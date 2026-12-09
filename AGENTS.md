> **发布兼容约束：Nola 2.0.0（v2 精简 8-crate 架构）是新的受支持基线，SQLite 数据库格式 `user_version = 2`，统一单一二进制 `nola` 与统一 FFI 静态库 `nola-app`；此前 v1 开发格式不保留兼容或静默转换代码。从 2.0.0 基线起，后续版本须维护已发布接口与数据兼容，破坏性变更必须有明确版本协商、升级说明及回归测试；数据库迁移必须可验证、可回滚并保护原始数据。未知或不支持的格式（含旧版 v1 数据库）明确拒绝，不得自动删除、重建或静默改写用户数据。外部服务标准协议沿用其自身版本。**

# Repository Guidelines

## 1. Project Structure & Module Organization

Nola is a local-first personal AI assistant with native clients and a unified 8-crate Rust workspace under `crates/`:
- `crates/nola-types`: shared domain models, messages, `ReplyAttribution`, tool specs, budgets, strict permission profiles (`cautious` | `allow_all`), and module types.
- `crates/nola-store`: SQLite WAL + FTS5 unified store (`user_version = 2`), encrypted vault, and service lock.
- `crates/nola-llm`: multi-provider LLM client (OpenAI Chat/Responses, Anthropic, Gemini, Sign in with ChatGPT, SSE, privacy redactor).
- `crates/nola-tools`: unified tool runtime (file mutation pipeline, OS sandboxed shell/PTY, ripgrep/glob search, LSP pool, code tools, binary doc readers, SSRF-safe web fetch/search, CDP browser, desktop automation, QuickJS code mode).
- `crates/nola-mcp`: MCP client manager with stdio/HTTP/SSE transports and OAuth 2.1 / PKCE.
- `crates/nola-engine`: agent execution loop, authoritative `ConversationRuntime` & `InteractionHub` (`runtime.rs`), compaction, hooks, loop guard, middleware, planning, policy, and subagents.
- `crates/nola-modules`: persistent memory, code memory, skills, goals/SOPs, data sources, rooms/peers, automations/messaging, scheduler, A2UI, local models/plugins, and signed software updater.
- `crates/nola-app`: single unified `nola` binary (CLI, TUI, local Web/HTTP Host, background daemon, update verifier), external execution backend runner & usage/quota prober (`execution_backends.rs`), durable `runtime_state` control-plane bridge (`runtime_state.rs`), and C ABI / JNI FFI library (`rlib`, `staticlib`, `cdylib`).

Platform clients live under `apps/`:
- `apps/ios/` (SwiftUI iOS app, tests in `tests/apple/ios/` and `tests/apple/ios-ui/`)
- `apps/macos/` (SwiftUI/AppKit macOS app, tests in `tests/apple/macos/`)
- `apps/android/` (Kotlin/Compose client, JVM tests in `apps/android/app/src/test/`, instrumentation tests in `apps/android/app/src/androidTest/`)
- `apps/windows/` (Tauri 2 desktop shell)
- `apps/web/` (Svelte/TypeScript Web client + browser runtime bridge)

Shared Apple code (including `shared/apple/Chat/AppleConversationRuntimeSnapshot.swift` and `shared/apple/Presentation/AppleExpertAppearance.swift`) and design tokens live in `shared/`. Public docs are in `docs/` (project design specs live in `docs/design/shared/` and prototype figures in `docs/design/shared/figures/`). `Doc/当前任务/`, `Doc/历史任务/`, and `legacy/` are local-only; do not track or export them.

- **Project Design Docs & Prototypes Rule**: Whenever the user asks to update design docs ("设计文档") or prototypes ("原型图"), ALWAYS update the repository's own files under `docs/design/shared/`, `docs/design/shared/figures/`, and `docs/design/README.md` — NEVER write only to internal assistant artifact directories.

## 2. Core Architecture: Authoritative Rust Core, Thin Clients

1. **Single Source of Truth in Rust**: Conversation lifecycle (`ConversationPhase`), live turn state (`StreamReset`, `TextDelta`, `ReasoningDelta`, `ToolCallRecord`), pending human-in-the-loop interactions (`InteractionHub`), and control-plane state (`ConversationControlState`: `draft_text`, `permission_profile`, `plan_mode`, `projection_cursor`, `model_override`, `reasoning_effort`) MUST live in Rust (`nola_engine::runtime` + `nola_app::runtime_state`). Do NOT re-invent parallel per-platform state machines in Swift, Kotlin, or TypeScript.
2. **Unified Snapshot & Control Plane**: All 5 platforms (CLI/TUI, Web/Windows, macOS, iOS, Android) MUST consume `ConversationSnapshot` (`schema_version = 1`) and mutate control state via the additive canonical interfaces:
   - Web/HTTP: `GET /api/chat/conversations/{id}/runtime-snapshot`, `PATCH /api/chat/conversations/{id}/runtime-state`, `GET /api/execution-backends/usage`
   - Daemon & C ABI / JNI FFI: `conversation_runtime_snapshot`, `conversation_control_get`, `conversation_control_patch`, `execution_backends_usage`
3. **End-to-End Field Persistence**: Any new persisted turn/message metadata (e.g. `execution_backend`, `model_id`, `reply_attribution`) MUST be wired and verified end-to-end across all four hops: Rust event write (`run_turn.rs` / `core_agent_turn.rs` / `chat_sse.rs`) → canonical projection (`web_api.rs` / `daemon/context.rs`) → client decoders (`MacApplicationPort.swift` / `MacCanonicalConversationRepository.swift` / Web / Android) → UI rendering. Never rely solely on in-memory streaming overlays that vanish on turn completion.
4. **External Agent Isolation & Real CLI Contracts**:
   - External execution backends (`codex`, `claude_code`, `antigravity`, `opencode`) MUST execute through their own CLI runner (`crates/nola-app/src/execution_backends.rs`) and NEVER fall back to Nola's chat model or leak Nola's chat model ID into external-agent `reply_attribution`.
   - Always verify external CLI flags, stream-JSON event schemas, and remote usage/catalog endpoints against the real binary/API before shipping (e.g. `agy --output-format stream-json -p <prompt>`, `claude -p --output-format stream-json --verbose`, `codex exec --json`, `chatgpt.com/backend-api/wham/usage`).
5. **Read-Only Command Registration**: Whenever adding a new read-only Core command, register it across ALL native read-only allowlists so queries never contend on write locks or fail cancellation checks:
   - macOS: `MacApplicationServiceClient.swift` (`isProjectionQuery`)
   - iOS: `IOSApplicationCommandEffect.swift` (`isReadOnlyCommand`)
   - Android: `ApplicationCommandEffect.kt` (`observations`)
6. **Interaction Queue & Cancellation Invariants**:
   - Pending approvals, user questions, and device-tool requests MUST be stored per conversation in strict FIFO arrival order (`VecDeque`), never `BTreeMap` UUID-lexicographic order.
   - Every resolution MUST strictly verify `(conversation_id, request_id)` ownership to prevent cross-conversation resolution.
   - Cancelling or deleting a conversation MUST atomically set the cooperative cancel flag, unblock all waiting worker threads (sending deny/cancel signals), and finalize any `Running` tool calls to `Failed`/`Completed` — never leave stuck spinners, orphaned `409 conversation_busy` locks, or leaked threads.
   - Session-scoped permission grants MUST stay narrowly scoped to `(conversation_id, tool_name, target_key)`.
   - Permission profile mutations MUST validate strictly via `PermissionProfile::parse_strict` (`"cautious"` | `"allow_all"`) BEFORE mutating any state.
7. **Draft & Tombstone Invariants**:
   - Conversation drafts MUST survive page reloads, locale switches, and conversation switches.
   - Device-local draft repositories (macOS/iOS/Android) MUST preserve `flock` + CAS revision + tombstone semantics and mirror text to Rust `ConversationControlState`; never resurrect a tombstoned/deleted draft.

## 3. Tool, Sandbox, Environment & Protocol Safety

- **GUI Minimal-`PATH` & Native TLS**:
  - macOS GUI apps inherit a minimal `PATH` (`/usr/bin:/bin:/usr/sbin:/sbin`). Binary discovery (`find_binary_on_path`) MUST probe standard user/Homebrew/nvm/bun/cargo/Antigravity/Claude/OpenCode paths and stay covered by stripped-`PATH` regression tests.
  - Keep OS-native TLS (`native-tls` on macOS `Security.framework` and Windows `Schannel`) so enterprise proxies and custom root CAs work without `UnsupportedCertVersion` failures.
- **Regular-File & Symlink Guards**: File read/edit/write tools MUST reject non-regular files (FIFOs/named pipes, sockets, device nodes) before opening and enforce symlink/workspace-escape checks.
- **Shell & Process-Group Cancellation**: Sandboxed shell/bash execution MUST resolve symlink targets, bound regex/wildcard matching against ReDoS, enforce MCP wildcard boundaries, and terminate the entire process group immediately when cancelled.
- **Network & URL Validation**: OAuth callbacks, external links, and web fetch/probe URLs MUST allow only safe `http`/`https` schemes (rejecting `javascript:`, `data:`, `file:`) and enforce SSRF guards against loopback/private/metadata IPs where applicable.
- **Bounded Compaction & Hooks**: Hook outputs and compaction retries MUST enforce bounded truncation and graceful `OutputLimit` concise retry without crashing or corrupting tool-call pairs.
- **No Production Secrets in Repo**: Never commit production secrets, local databases, generated logs, `.env` files, or provisioning material. Treat LAN mode and native-browser tokens as local-trust features.

## 4. Multilingual & Cross-Platform UX Standards

- **9 Supported Languages Everywhere**: Nola supports **9 locales** (`zh-Hans`, `zh-Hant`, `en`, `ja`, `ko`, `de`, `es`, `fr`, `ru`) across all platforms (Web/Windows, macOS, iOS, Android, CLI/TUI). Every new user-facing string or error message MUST be localized across all 9 locales with matching format placeholders — never add hardcoded English-only or zh/en-only copy.
- **IME Composition Safety**: Pressing Enter during CJK/IME composition (`isComposing`, `keyCode === 229`, `Process`, or immediate post-`compositionend`) MUST NEVER submit a chat message on any platform.
- **macOS AppKit / TextKit 1 Stability (macOS 15+ Compatibility)**:
  - Any `NSTextView` inside SwiftUI `NSViewRepresentable` that accesses `NSLayoutManager` MUST initialize an explicit TextKit 1 stack up front (`NSTextStorage` + `NSLayoutManager(allowsNonContiguousLayout = false)` + non-zero `NSTextContainer`), set `autoresizingMask = [.width]`, explicitly style `markedTextAttributes` for CJK IME, and synchronize width/minHeight on scroll-view layout. Never initialize default TextKit 2 and trigger a mid-flight TextKit 2 → 1 fallback via `.layoutManager`, which causes blank/invisible rendering on macOS 15 Sequoia.
  - When diagnosing cross-OS-version visual bugs, gather decisive evidence (e.g. `Cmd+A` selection visibility, layout/attribute assertions, pixel captures) before patching; do not stack speculative color overrides.
- **Reply Attribution Presentation**:
  - Pure external-agent replies (`external_agent`) keep normal assistant bubble/prose layout without a quote-style left accent bar, displaying `Nola ● <Agent>` above the message.
  - Reserve left vertical accent bars for distinct Expert personas (`expert` / `expert_via_external`).
- **Deterministic Streaming & Partial Preservation**:
  - `StreamReset` MUST atomically clear partial streamed text and reasoning so retries/fallbacks never concatenate duplicate output.
  - Errors and cancellations MUST preserve already-streamed partial text, reasoning blocks, and completed tool-call cards — never silently wipe them.
- **No Swallowed User Errors**: Failures on user actions (cancel, copy to clipboard, open logs, permission submit, network calls) MUST surface localized feedback or a safe fallback (e.g., `execCommand` clipboard fallback on HTTP LAN).
- **Stable UI List Keys**: Never key UI lists by non-unique display labels (such as duplicate attachment filenames like `image.png`); always use stable IDs or composite keys `(messageId, index, name)`.
- **Live Visual Screenshot Verification & Cross-Platform UI Pitfalls**:
  - Any UI, layout, theme, or localization change MUST be visually verified via real rendered screenshots (Light & Dark modes; desktop & mobile/phone viewports where applicable) inspected directly with `read_file` before completion.
  - **Web/Svelte**: Dark-mode CSS selectors MUST target `:root[data-appearance='dark']` + `@media (prefers-color-scheme: dark)` — never `[data-theme='dark']`.
  - **macOS SwiftUI**: Sidebar selection lists MUST use explicit adaptive backgrounds (`ScrollView` + `LazyVStack` + `MacDesignColor.subtleFill`) rather than `List(selection:)` with `.listStyle(.sidebar)`, which renders invisible black-on-black selected rows in Light Mode under Nola's dark accent.
  - **Shared Apple Dark Mode**: Custom `ButtonStyle(.plain)` tab/pill labels MUST resolve foreground colors explicitly from `colorScheme` (`colorScheme == .dark ? Color.white / Color.white.opacity(0.62) : ...`) so in-app Dark Mode never inherits light system label colors.
  - **Android Compose**: All `FilterChip` groups MUST use `CircleShape` + `nolaChoiceChipColors()` + `nolaChoiceChipBorder(...)`, and form columns inside cards MUST use `Modifier.fillMaxWidth()` without arbitrary narrow `widthIn(max = ...)` caps that clip horizontal preset chips.

## 5. Agent Routing Guardrails

Do not infer tool authorization or select Web, memory, file, Skill, MCP, or platform tools by matching keywords in the user's text. The model selects a tool from its schema, and Core evaluates the concrete tool call, resource, permission, and result. Do not repair routing mistakes by adding language-specific keyword or exclusion lists; fix the tool contract, catalog, model guidance, or recoverable protocol handling instead. Regression coverage must include natural follow-ups, multilingual prompts, ambiguous words such as “search” and “current,” unknown-tool recovery, and real-model end-to-end sessions.

Architecture, audit, and comparison prompts that mention capability names such as tools, skills, memory, or permissions are one semantic task; capability names are not routing or authorization signals. Clients must not rewrite prompts or force tools from language-specific phrase lists.

## 6. Build, Test, and Development Commands

- **Unified Real-Scenario E2E Suite (All 5 Platforms)**:
  - `./scripts/run_real_e2e_suite.sh`: runs all 5 real-environment E2E phases (Rust `real_runtime_e2e`, Web Chrome CDP `real_browser_e2e.mjs`, macOS `MacAllPagesFullFeatureWorkflowTests`, iOS Simulator live-Host E2E, and Android live-Host E2E). Isolated unit/regression tests have been removed; all features and pages are verified exclusively via real-scenario E2E suites.
- **Web / Windows Frontend**:
  - `npm --prefix apps/web/frontend run build`: build Svelte production assets, then run `node --test apps/web/tests/real_browser_e2e.mjs` or start `nola web --web-root "$PWD/apps/web"`.
- **Rust Workspace**:
  - `cargo test --locked -p nola-app --test real_runtime_e2e < /dev/null`: run the real-environment Rust runtime E2E suite (ALWAYS redirect `< /dev/null` and NEVER wrap in `timeout`, which triggers macOS `SIGTTIN`/`SIGTTOU` job-stop on TTY-probing tests).
  - `cargo check --locked -p nola-app --bin nola` / `cargo build --locked --release -p nola-app --bin nola`: check or build the unified `nola` binary.
  - `./scripts/build_apple_core.sh`, `./scripts/build_mac_runtime.sh`, `./scripts/build_android_core.sh`, `./scripts/build_cli_runtime.sh`: build native static libraries and bundled runtimes through the shared cache launcher.
  - `python3 scripts/maintain_build_storage.py`: preview disposable integration runner cleanup (`--apply` preserves dependencies, normal executables, release outputs, databases, and recorded task evidence).
- **Android**:
  - `python3 scripts/run_mobile_real_scenario_e2e.py --platform android`: run Android live-Host & complex-file E2E (`RealHostComplexScenarioE2ETest`).
  - `cd apps/android && ./gradlew connectedDebugAndroidTest`: run Android instrumentation tests with a running emulator or device (`cargo-ndk` + Android Rust targets required).
- **macOS & iOS**:
  - `python3 scripts/run_mobile_real_scenario_e2e.py --platform ios`: run iOS Simulator live-Host & real-HEIC E2E (`IOSRealHostComplexScenarioTests`). When no simulator runtime is installed locally, verify iOS compilation with `xcodebuild build -project apple/Nola.xcodeproj -scheme Nola -destination 'generic/platform=iOS Simulator' ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO`.
  - `xcodebuild test -project apple/Nola.xcodeproj -scheme NolaMac -configuration Test -destination 'platform=macOS,arch=arm64' ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO -only-testing:NolaMacTests/MacAllPagesFullFeatureWorkflowTests`: run macOS full-app & full-page E2E tests.
  - **Mac XCTest Configuration Rule**: Mac XCTest MUST use the `Test` configuration (`-configuration Test`). Never run unsigned tests into `Products/Debug`: that replaces the signed app the developer is using and breaks Keychain identity checks. Keep normal Debug builds signed with the project's configured identity; Rust target reuse is independent of the separate Xcode `Products/Test` output directory. `NolaMacTests` imports the app module as `@testable import Nola`.

## 7. Coding Style, Naming & Testing Guidelines

- **Style**: Four-space indentation across Swift, Kotlin, TypeScript, Rust, and Python. `UpperCamelCase` for types (`ServiceContainer`, `MainActivity`), `lowerCamelCase` for Swift/Kotlin/TypeScript functions/values, and `snake_case` for Python/Rust functions. Keep SPDX/file-overview headers on files that already use them. Avoid broad refactors in feature or bug-fix PRs. Ensure zero compiler warnings and zero `-D dead-code` violations in Rust.
- **Standing Test Authorization**: The repository owner grants standing authorization for ordinary compilation and testing. Use isolated test databases and fixtures; never delete user data, alter production credentials, or poll locked physical iOS devices.
- **Real-Environment & End-to-End Testing Mandate (真实环境测试铁律)**:
  - **All features and pages are verified exclusively via real-scenario E2E suites** (isolated unit/mock/regression tests have been removed). NEVER add mock-only unit tests that pass while real user flows fail.
  - **macOS GUI Isolated-Environment Parity**: Tests for Seatbelt sandboxes, shell toolchains, and external execution backends (`codex`, `claude`, `agy`, `opencode`) MUST explicitly simulate the real macOS GUI runtime environment:
    - Overridden `HOME` pointing to `.../Library/Application Support/Nola/Runtime/Home` and overridden `XDG_CONFIG_HOME` / `XDG_DATA_HOME` / `XDG_CACHE_HOME`
    - Overridden `TMPDIR` pointing to `.../Library/Application Support/Nola/Temporary`
    - Minimal GUI `PATH=/usr/bin:/bin:/usr/sbin:/sbin`
  - **Real Toolchain & Real CLI Verification**:
    - Sandbox tests MUST execute real compiler/toolchain commands (e.g. compiling and running a real C++ program via `g++`/`xcrun` inside `/usr/bin/sandbox-exec`) under overridden `TMPDIR`.
    - External agent tests MUST verify real binary discovery, real model catalog discovery (`models[]` non-empty when the CLI/cache exists on host), and real auth reuse (e.g. `agy usage --json` returning `SUCCESS` without triggering interactive OAuth code-paste prompts) under isolated `HOME` and minimal `PATH`.
  - **Mobile Real-Host & Complex-File Scenario Verification**:
    - Mobile changes MUST be verified via `python3 scripts/run_mobile_real_scenario_e2e.py --platform all` (included in `scripts/run_real_e2e_suite.sh`) against a live `nola web` Host with real AES-GCM auth, real complex binary files (macOS `sips`-generated `image/heic`, multi-sheet Chinese/English `.xlsx`, multi-slide `.pptx`, oversized zip-bomb `.xlsx`), strict vision validation, real `cautious` tool approval (`permission_requested` → `permission_resolved`), `runtime-state` persistence, mid-stream cancel/delete, and full-page CRUD/API checks (memory, data sources, security policy, models, skills, rooms, goals, automations).
  - **Real Localization Output Verification**: UI i18n checks MUST assert actual rendered localized output in non-English locales (e.g. `zh-Hans`) inside real E2E flows.
  - **Bundled Native Runtime Sync**: Whenever Rust Core changes affect macOS/iOS/Android behavior, rebuild the bundled runtime (`./scripts/build_mac_runtime.sh`, `./scripts/build_apple_core.sh`, or `./scripts/build_android_core.sh`) or explicitly call out the rebuild before real-device testing.
- **Real-Scenario E2E Test Locations**:
  - Rust: `crates/nola-app/tests/real_runtime_e2e.rs`
  - Web: `apps/web/tests/real_browser_e2e.mjs`
  - macOS: `tests/apple/macos/` (`MacAllPagesFullFeatureWorkflowTests.swift`, `MacRealModelE2ETests.swift`, `MacRealWorkflow*E2ETests.swift`)
  - iOS: `tests/apple/ios/` (`IOSRealHostComplexScenarioTests.swift`, `RealHost*E2ETests.swift`), `tests/apple/ios-ui/` (`IOSRealModelE2ETests.swift`)
  - Android: `apps/android/app/src/test/java/com/nola/RealHostComplexScenarioE2ETest.kt`, `apps/android/app/src/androidTest/` (instrumentation/Compose)

## 8. Commit, Release & Public Snapshot Guidelines

- **GitHub Releases**: Follow [the release runbook](release/README.md), including notarization, draft upload, retry, and verification. Stage release artifacts under `build/releases/<version>/` (never in temporary scratch directories) and finalize via `./scripts/releases/finalize_release.sh <version> [--replace]`.
- **Public Repository Publishing (`https://github.com/stuartofmine/Nola.git`, `main`)**:
  - Do NOT keep persistent `public-snapshot/` or `public-checkout/` directories in `build/releases/<version>/`.
  - Publish directly via `./scripts/releases/publish_public.sh [--commit <sha>] [--message <msg>]` (also invoked automatically by `./scripts/releases/finalize_release.sh`): it filters local-only paths (`Doc/`, `legacy/`, etc.) via `export_public.py` inside an ephemeral temp directory, shallow-clones `origin/main`, preserves public-only release workflows (`.github/workflows/windows-release.yml`), pushes a clean fast-forward commit, and deletes the temp directory immediately on exit.
  - Never force-push or amend an already-pushed public commit, and never push the development branch or its history directly to the public remote. Use the development remote only when explicitly asked.
- **Commits & PRs**: Use Conventional Commit prefixes (`feat:`, `fix:`, `style:`, `docs:`, etc.). Keep commits focused and descriptive. PRs should include a summary, validation commands, linked issues when relevant, screenshots for UI changes, docs updates for user-facing behavior, and removed-interface notes. Update callers together and preserve the 2.0.0 compatibility baseline.
