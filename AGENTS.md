> **发布兼容约束：Nola 2.0.0（v2 精简 8-crate 架构）是新的受支持基线，SQLite 数据库格式 `user_version = 2`，统一单一二进制 `nola` 与统一 FFI 静态库 `nola-app`；此前 v1 开发格式不保留兼容或静默转换代码。从 2.0.0 基线起，后续版本须维护已发布接口与数据兼容，破坏性变更必须有明确版本协商、升级说明及回归测试；数据库迁移必须可验证、可回滚并保护原始数据。未知或不支持的格式（含旧版 v1 数据库）明确拒绝，不得自动删除、重建或静默改写用户数据。外部服务标准协议沿用其自身版本。**

# Repository Guidelines

## Project Structure & Module Organization

Nola is a local-first personal AI assistant with native clients and a unified 8-crate Rust workspace under `crates/`:
- `crates/nola-types`: shared domain models, messages, tool specs, budgets, strict permission profiles (`cautious` | `allow_all`), and module types.
- `crates/nola-store`: SQLite WAL + FTS5 unified store (`user_version = 2`), encrypted vault, and service lock.
- `crates/nola-llm`: multi-provider LLM client (OpenAI Chat/Responses, Anthropic, Gemini, Sign in with ChatGPT, SSE, privacy redactor).
- `crates/nola-tools`: unified tool runtime (file mutation pipeline, OS sandboxed shell/PTY, ripgrep/glob search, LSP pool, code tools, binary doc readers, SSRF-safe web fetch/search, CDP browser, desktop automation, QuickJS code mode).
- `crates/nola-mcp`: MCP client manager with stdio/HTTP/SSE transports and OAuth 2.1 / PKCE.
- `crates/nola-engine`: agent execution loop, authoritative `ConversationRuntime` & `InteractionHub` (`runtime.rs`), compaction, hooks, loop guard, middleware, planning, policy, and subagents.
- `crates/nola-modules`: persistent memory, code memory, skills, goals/SOPs, data sources, rooms/peers, automations/messaging, scheduler, A2UI, local models/plugins, and signed software updater.
- `crates/nola-app`: single unified `nola` binary (CLI, TUI, local Web/HTTP Host, background daemon, update verifier), durable `runtime_state` control-plane bridge (`runtime_state.rs`), and C ABI / JNI FFI library (`rlib`, `staticlib`, `cdylib`).

Platform clients live under `apps/`:
- `apps/ios/` (SwiftUI iOS app, tests in `tests/apple/ios/` and `tests/apple/ios-ui/`)
- `apps/macos/` (SwiftUI/AppKit macOS app, tests in `tests/apple/macos/`)
- `apps/android/` (Kotlin/Compose client, JVM tests in `apps/android/app/src/test/`, instrumentation tests in `apps/android/app/src/androidTest/`)
- `apps/windows/` (Tauri 2 desktop shell)
- `apps/web/` (Svelte/TypeScript Web client + browser runtime bridge)

Shared Apple code (including `shared/apple/Chat/AppleConversationRuntimeSnapshot.swift`) and design tokens live in `shared/`. Public docs are in `docs/`, organized by purpose and platform. `Doc/当前任务/` and `Doc/历史任务/` are local-only records; do not track or export them. Historical implementations in `legacy/` are also local-only and must not be tracked or exported.

## Core Architecture: Authoritative Rust Core, Thin Clients

1. **Single Source of Truth in Rust**: Conversation lifecycle (`ConversationPhase`), live turn state (`StreamReset`, `TextDelta`, `ReasoningDelta`, `ToolCallRecord`), pending human-in-the-loop interactions (`InteractionHub`), and control-plane state (`ConversationControlState`: `draft_text`, `permission_profile`, `plan_mode`, `projection_cursor`, `model_override`, `reasoning_effort`) MUST live in Rust (`nola_engine::runtime` + `nola_app::runtime_state`). Do NOT re-invent parallel per-platform state machines in Swift, Kotlin, or TypeScript.
2. **Unified Snapshot & Control Plane**: All 5 platforms (CLI/TUI, Web/Windows, macOS, iOS, Android) MUST consume `ConversationSnapshot` (`schema_version = 1`) and mutate control state via the additive canonical interfaces:
   - Web/HTTP: `GET /api/chat/conversations/{id}/runtime-snapshot`, `PATCH /api/chat/conversations/{id}/runtime-state`
   - Daemon & C ABI / JNI FFI: `conversation_runtime_snapshot`, `conversation_control_get`, `conversation_control_patch`
3. **Read-Only Command Registration**: Whenever adding a new read-only Core command, register it across ALL native read-only allowlists so queries never contend on write locks or fail cancellation checks:
   - macOS: `MacApplicationServiceClient.swift` (`isProjectionQuery`)
   - iOS: `IOSApplicationCommandEffect.swift` (`isReadOnlyCommand`)
   - Android: `ApplicationCommandEffect.kt` (`observations`)
4. **Interaction Queue & Cancellation Invariants**:
   - Pending approvals, user questions, and device-tool requests MUST be stored per conversation in strict FIFO arrival order (`VecDeque`), never `BTreeMap` UUID-lexicographic order.
   - Every resolution MUST strictly verify `(conversation_id, request_id)` ownership to prevent cross-conversation resolution.
   - Cancelling or deleting a conversation MUST atomically set the cooperative cancel flag, unblock all waiting worker threads (sending deny/cancel signals), and finalize any `Running` tool calls to `Failed`/`Completed` — never leave stuck spinners, orphaned `409 conversation_busy` locks, or leaked threads.
   - Session-scoped permission grants MUST stay narrowly scoped to `(conversation_id, tool_name, target_key)`.
   - Permission profile mutations MUST validate strictly via `PermissionProfile::parse_strict` (`"cautious"` | `"allow_all"`) BEFORE mutating any state.
5. **Draft & Tombstone Invariants**:
   - Conversation drafts MUST survive page reloads, locale switches, and conversation switches.
   - Device-local draft repositories (macOS/iOS/Android) MUST preserve `flock` + CAS revision + tombstone semantics and mirror text to Rust `ConversationControlState`; never resurrect a tombstoned/deleted draft.

## Tool, Sandbox, and Protocol Safety

- **Regular-File & Symlink Guards**: File read/edit/write tools MUST reject non-regular files (FIFOs/named pipes, sockets, device nodes) before opening and enforce symlink/workspace-escape checks.
- **Shell & Process-Group Cancellation**: Sandboxed shell/bash execution MUST resolve symlink targets, bound regex/wildcard matching against ReDoS, enforce MCP wildcard boundaries, and terminate the entire process group immediately when cancelled.
- **Network & URL Validation**: OAuth callbacks, external links, and web fetch/probe URLs MUST allow only safe `http`/`https` schemes (rejecting `javascript:`, `data:`, `file:`) and enforce SSRF guards against loopback/private/metadata IPs where applicable.
- **Bounded Compaction & Hooks**: Hook outputs and compaction retries MUST enforce bounded truncation and graceful `OutputLimit` concise retry without crashing or corrupting tool-call pairs.
- **No Production Secrets in Repo**: Never commit production secrets, local databases, generated logs, `.env` files, or provisioning material. Treat LAN mode and native-browser tokens as local-trust features.

## Multilingual & Cross-Platform UX Standards

- **9 Supported Languages Everywhere**: Nola supports **9 locales** (`zh-Hans`, `zh-Hant`, `en`, `ja`, `ko`, `de`, `es`, `fr`, `ru`) across all platforms (Web/Windows, macOS, iOS, Android, CLI/TUI). Every new user-facing string or error message MUST be localized across all 9 locales with matching format placeholders — never add hardcoded English-only or zh/en-only copy.
- **IME Composition Safety**: Pressing Enter during CJK/IME composition (`isComposing`, `keyCode === 229`, `Process`, or immediate post-`compositionend`) MUST NEVER submit a chat message on any platform.
- **Deterministic Streaming & Partial Preservation**:
  - `StreamReset` MUST atomically clear partial streamed text and reasoning so retries/fallbacks never concatenate duplicate output.
  - Errors and cancellations MUST preserve already-streamed partial text, reasoning blocks, and completed tool-call cards — never silently wipe them.
- **No Swallowed User Errors**: Failures on user actions (cancel, copy to clipboard, open logs, permission submit, network calls) MUST surface localized feedback or a safe fallback (e.g., `execCommand` clipboard fallback on HTTP LAN).
- **Stable UI List Keys**: Never key UI lists by non-unique display labels (such as duplicate attachment filenames like `image.png`); always use stable IDs or composite keys `(messageId, index, name)`.

## Agent Routing Guardrails

Do not infer tool authorization or select Web, memory, file, Skill, MCP, or platform tools by matching keywords in the user's text. The model selects a tool from its schema, and Core evaluates the concrete tool call, resource, permission, and result. Do not repair routing mistakes by adding language-specific keyword or exclusion lists; fix the tool contract, catalog, model guidance, or recoverable protocol handling instead. Regression coverage must include natural follow-ups, multilingual prompts, ambiguous words such as “search” and “current,” unknown-tool recovery, and real-model end-to-end sessions.

Architecture, audit, and comparison prompts that mention capability names such as tools, skills, memory, or permissions are one semantic task; capability names are not routing or authorization signals. Clients must not rewrite prompts or force tools from language-specific phrase lists.

## Build, Test, and Development Commands

- **Web / Windows Frontend**:
  - `npm --prefix apps/web/frontend test`: run Web unit, security, contract, and 9-locale coverage tests (`node:test`).
  - `npm --prefix apps/web/frontend run build`: build Svelte production assets, then start `nola web --web-root "$PWD/apps/web"`.
- **Rust Workspace**:
  - `cargo test --locked --workspace --lib < /dev/null`: run all Rust workspace unit tests (ALWAYS redirect `< /dev/null` and NEVER wrap in `timeout`, which triggers macOS `SIGTTIN`/`SIGTTOU` job-stop on TTY-probing tests).
  - `cargo test --locked -p <crate> --lib [filter] < /dev/null`: run focused unit tests for a single crate (e.g. `nola-engine`, `nola-store`, `nola-tools`, `nola-modules`, `nola-app`).
  - `cargo check --locked -p nola-app --bin nola` / `cargo build --locked --release -p nola-app --bin nola`: check or build the unified `nola` binary.
  - `./scripts/build_apple_core.sh`, `./scripts/build_mac_runtime.sh`, `./scripts/build_android_core.sh`, `./scripts/build_cli_runtime.sh`: build native static libraries and bundled runtimes through the shared cache launcher.
- **Android**:
  - `cd apps/android && ./gradlew test` (or `./gradlew testDebugUnitTest --tests "<filter>"`): run Android JVM unit tests.
  - `cd apps/android && ./gradlew connectedDebugAndroidTest`: run Android instrumentation tests with a running emulator or device (`cargo-ndk` + Android Rust targets required).
- **macOS & iOS**:
  - `xcrun simctl list devices available`: list valid simulator destinations before running iOS tests; do not hard-code a simulator that is absent locally. When no simulator runtime is installed locally, verify iOS compilation with `xcodebuild build -project apple/Nola.xcodeproj -scheme Nola -destination 'generic/platform=iOS Simulator' ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO`.
  - `./scripts/run_client_tests.sh`: run iOS tests with bounded parallel workers and automatic cleanup of XCTest simulator clones (`PARALLEL_TEST_WORKERS=<count>`).
  - `./scripts/test_mac_layers.sh full` (or `contracts`): run macOS tests against the architecture-qualified local Mac destination without polling connected iOS devices.
  - **Mac XCTest Configuration Rule**: Mac XCTest MUST use the `Test` configuration (`-configuration Test`). Never run unsigned tests into `Products/Debug`: that replaces the signed app the developer is using and breaks Keychain identity checks. Keep normal Debug builds signed with the project's configured identity; Rust target reuse is independent of the separate Xcode `Products/Test` output directory. Note that `NolaMacTests` imports the app module as `@testable import Nola`.

## Rust Build Scope

Filtered Rust unit tests must select `--lib`; integration tests must select `--test <target>`. A bare filter still compiles every integration target and can link many large test executables without running them. For example use `cargo test -p nola-engine --lib compaction` or `cargo test -p nola-app --lib resolve_route`. Use `scripts/test_rust.sh <package> [filter]` for the bounded unit-test default. Preview disposable integration runner cleanup with `python3 scripts/maintain_build_storage.py`; `--apply` preserves dependencies, normal executables, release outputs, databases, and recorded task evidence.

## Coding Style & Naming Conventions

Follow the style already used in the touched area. Current Swift, Kotlin, TypeScript, Rust, and Python source uses four-space indentation. Use `UpperCamelCase` for types (`ServiceContainer`, `MainActivity`), `lowerCamelCase` for Swift/Kotlin/TypeScript functions and values, and `snake_case` for Python and Rust functions. Keep SPDX/file-overview headers on files that already use them. Avoid broad refactors in feature or bug-fix PRs. Ensure zero compiler warnings and zero `-D dead-code` violations in Rust.

## Testing Guidelines

The repository owner grants standing authorization for compilation and testing. Do not ask for approval again for ordinary builds or tests. Use isolated test databases and fixtures; this authorization does not permit deleting user data, changing production credentials, or polling locked physical iOS devices.

Place iOS Swift tests in `tests/apple/ios/` or `tests/apple/ios-ui/` and macOS tests in `tests/apple/macos/`, with names ending in `Tests.swift`. Android JVM tests live in `apps/android/app/src/test/`; device/Compose tests live in `apps/android/app/src/androidTest/`. Web tests live in `apps/web/frontend/src/lib/*.test.ts` (using `node:test` + Vite SSR loader when importing modules that depend on browser/Vite aliases). Rust unit tests live under `#[cfg(test)]` inside each crate in `crates/`. Add regression tests for behavior changes, API contracts, FIFO interaction ordering, cancellation unblocking, persistence, streaming message order, 9-language i18n coverage, and FFI boundaries.

## Commit & Pull Request Guidelines

For GitHub Releases, follow [the release runbook](release/README.md), including notarization, draft upload, retry and verification. When the owner asks to push or publish Nola, update the public repository `https://github.com/stuartofmine/Nola.git` on `main` by default. Use `scripts/releases/export_public.py` to produce a reviewed source snapshot from the intended commit, then commit that snapshot on top of the current public `main` in a clean, isolated checkout. Preserve the public history and independent release files. Verify the exported diff and the remote commit after pushing. Never push the development branch or its history directly to the public remote. Use the development remote only when the owner asks for it explicitly.

Git history uses Conventional Commit-style prefixes, especially `feat:` and `fix:`. Keep commits focused and descriptive, for example `feat: add chat thinking parser` or `fix: handle OAuth relay errors`. PRs should include a summary, validation commands, linked issues when relevant, screenshots for UI changes, docs updates for user-facing behavior, and removed-interface notes. Update current callers together; preserve the 2.0.0 compatibility baseline and test any subsequent versioned adapters or data migrations.
