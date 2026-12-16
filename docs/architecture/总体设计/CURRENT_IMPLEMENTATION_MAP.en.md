# Current implementation and deployment map

[简体中文](CURRENT_IMPLEMENTATION_MAP.md) · English

Checked: 2026-12-17. This page maps the current eight-crate Rust workspace, deployment forms, and source entry points. Business modules are responsibility boundaries; they share the unified `nola` executable and `nola-app` FFI library.

## Eight-crate workspace

| Crate | Responsibility | Source entry points |
| --- | --- | --- |
| `nola-types` | Shared domain models, messages, `ReplyAttribution`, tool specifications, budgets, the strict permission profiles `workspace_auto` / `cautious` / `allow_all`, and model protocol/capability types | [lib.rs](../../../crates/nola-types/src/lib.rs) · [model.rs](../../../crates/nola-types/src/model.rs) · [policy.rs](../../../crates/nola-types/src/policy.rs) |
| `nola-store` | Unified SQLite WAL + FTS5 store (`user_version = 2`), encrypted Vault, service lock, and transaction boundary | [db.rs](../../../crates/nola-store/src/db.rs) · [vault.rs](../../../crates/nola-store/src/vault.rs) |
| `nola-llm` | Multi-provider LLM clients (OpenAI Chat/Responses, Anthropic, Gemini, Sign in with ChatGPT, SSE, privacy redaction) and native TLS on macOS/Windows | [lib.rs](../../../crates/nola-llm/src/lib.rs) · [siwc.rs](../../../crates/nola-llm/src/siwc.rs) |
| `nola-tools` | Unified tool runtime: file mutation, OS-sandboxed Shell/PTY, ripgrep/glob, LSP, document readers, SSRF-safe web fetch/search, CDP browser, desktop automation, and QuickJS Code Mode | [lib.rs](../../../crates/nola-tools/src/lib.rs) |
| `nola-mcp` | MCP client manager (stdio/HTTP/SSE transports and OAuth 2.1/PKCE) | [lib.rs](../../../crates/nola-mcp/src/lib.rs) |
| `nola-engine` | Agent loop, authoritative `ConversationRuntime` and FIFO `InteractionHub`, context compaction, hooks, loop guard, planning, policy, and subagents | [loop_runner.rs](../../../crates/nola-engine/src/loop_runner.rs) · [runtime.rs](../../../crates/nola-engine/src/runtime.rs) · [policy.rs](../../../crates/nola-engine/src/policy.rs) |
| `nola-modules` | Persistent memory/code memory, skills, goals/SOPs, data sources, rooms/peers, automation/messaging, scheduler, A2UI, local models/plugins, and signed updater | [lib.rs](../../../crates/nola-modules/src/lib.rs) · [local_models_plugins.rs](../../../crates/nola-modules/src/local_models_plugins.rs) |
| `nola-app` | Unified `nola` binary (CLI/TUI, local Web Host, daemon, update verification), external-agent execution and usage queries, `runtime_state` bridge, and C ABI/JNI library (`rlib`/`staticlib`/`cdylib`) | [main.rs](../../../crates/nola-app/src/main.rs) · [execution_backends.rs](../../../crates/nola-app/src/execution_backends.rs) · [runtime_state.rs](../../../crates/nola-app/src/runtime_state.rs) · [ffi.rs](../../../crates/nola-app/src/ffi.rs) |

## Business-module source map

| Module | Current source entry points | Current boundary |
| --- | --- | --- |
| 01 · Domain and protocols | [nola-types/lib.rs](../../../crates/nola-types/src/lib.rs) · [model.rs](../../../crates/nola-types/src/model.rs) | Includes `ReplyAttribution`, strict `PermissionProfile::parse_strict`, errors, and snapshots; Service, C ABI, Store schema, and pairing protocols have separate version boundaries. |
| 02 · Core and state machine | [loop_runner.rs](../../../crates/nola-engine/src/loop_runner.rs) · [runtime.rs](../../../crates/nola-engine/src/runtime.rs) | Rust owns the authoritative conversation phase, `StreamReset`, FIFO `InteractionHub`, and cancellation semantics; clients must not create parallel state machines. |
| 03 · Application and transactions | [daemon.rs](../../../crates/nola-app/src/daemon.rs) · [runtime_state.rs](../../../crates/nola-app/src/runtime_state.rs) | Desktop Service and embedded mobile FFI share the Application command boundary. Read-only commands must stay aligned with client allowlists. |
| 04 · Storage and indexes | [db.rs](../../../crates/nola-store/src/db.rs) · [vault.rs](../../../crates/nola-store/src/vault.rs) | SQLite `user_version = 2`; unknown and legacy v1 databases are rejected without silent rewrite or deletion. |
| 05 · Execution and recovery | [run_turn.rs](../../../crates/nola-app/src/cli/run_turn.rs) · [chat_sse.rs](../../../crates/nola-app/src/web_server/chat_sse.rs) · [execution_backends.rs](../../../crates/nola-app/src/execution_backends.rs) | Nola model turns use the agent engine. Codex, Claude Code, Antigravity, and OpenCode use separate streaming CLI executors and do not fall back to Nola's chat model. |
| 06 · Tools and evidence | [nola-tools/lib.rs](../../../crates/nola-tools/src/lib.rs) · [nola-types/tool.rs](../../../crates/nola-types/src/tool.rs) | Rejects non-regular file targets and symlink escapes; Shell cancellation terminates the process group. |
| 07 · Permissions and platform | [policy.rs](../../../crates/nola-engine/src/policy.rs) · [real_runtime_e2e.rs](../../../crates/nola-app/tests/real_runtime_e2e.rs) | Supports `workspace_auto`, `cautious`, and `allow_all`; session grants are scoped to `(conversation_id, tool_name, target_key)`. Authorization is based on concrete tool calls, not natural-language keyword matching. |
| 08 · Model configuration and calls | [config.rs](../../../crates/nola-app/src/config.rs) · [model_siwc.rs](../../../crates/nola-app/src/cli/model_siwc.rs) · [execution_backends.rs](../../../crates/nola-app/src/execution_backends.rs) | Provider capability discovery, SIWC OAuth PKCE exchange/refresh, and read-only external-agent quota probes with caching. |
| 09 · Context and compaction | [compaction.rs](../../../crates/nola-engine/src/compaction.rs) · [client.rs](../../../crates/nola-llm/src/client.rs) | Hook output and compaction retries are bounded; output-limit retries preserve tool-call pairing. |
| 10 · Goals, tasks, and subagents | [goals_sops.rs](../../../crates/nola-modules/src/goals_sops.rs) · [rooms_peers.rs](../../../crates/nola-modules/src/rooms_peers.rs) · [subagents.rs](../../../crates/nola-engine/src/subagents.rs) | Persisted `ReplyAttribution` distinguishes Nola, expert, external-agent, and expert-via-external replies. |
| 11 · Skills, plugins, and MCP | [skills.rs](../../../crates/nola-modules/src/skills.rs) · [nola-mcp/lib.rs](../../../crates/nola-mcp/src/lib.rs) | OAuth callbacks and external links validate HTTP(S) schemes and apply SSRF protections. |
| 12 · Memory, data sources, and automation | [memory.rs](../../../crates/nola-modules/src/memory.rs) · [data_sources.rs](../../../crates/nola-modules/src/data_sources.rs) · [automations_messaging.rs](../../../crates/nola-modules/src/automations_messaging.rs) | External binary discovery, including Git, uses GUI-compatible minimal-PATH resolution. |
| 13 · Client projections | [ffi.rs](../../../crates/nola-app/src/ffi.rs) · [daemon/context.rs](../../../crates/nola-app/src/daemon/context.rs) · [AppleConversationRuntimeSnapshot.swift](../../../shared/apple/Chat/AppleConversationRuntimeSnapshot.swift) | Clients consume versioned `ConversationSnapshot` projections, including `reply_attribution`. |
| 14 · Remote Hosts and synchronization | [web_server.rs](../../../crates/nola-app/src/web_server.rs) · [web_api.rs](../../../crates/nola-app/src/web_api.rs) · [Tailcat](../../../transport/tailcat/README.md) | Provides conversation runtime snapshots/state and execution-backend usage endpoints. |
| 15 · Observability and acceptance | [budget.rs](../../../crates/nola-types/src/budget.rs) · [test_mac_layers.sh](../../../scripts/test_mac_layers.sh) · [finalize_release.sh](../../../scripts/releases/finalize_release.sh) | macOS XCTest uses the Test configuration; release staging uses `build/releases/<version>/`. |

## Client deployment and native artifacts

The unified library artifacts are produced by `crates/nola-app`; the former `nola_core` / `nola_mobile_bindings` split is not part of the current workspace.

| Client | Deployment | Main source entry points |
| --- | --- | --- |
| macOS | Native SwiftUI/AppKit application with the bundled Rust runtime and shared FFI library. | [apps/macos](../../../apps/macos) · [shared/apple](../../../shared/apple) |
| iOS / iPadOS | SwiftUI application embedding the `nola-app` static library through C ABI. | [apps/ios](../../../apps/ios) · [ffi.rs](../../../crates/nola-app/src/ffi.rs) |
| Android | Kotlin/Compose application embedding the `nola-app` dynamic library through JNI. | [apps/android](../../../apps/android) · [ffi.rs](../../../crates/nola-app/src/ffi.rs) |
| Web | Svelte/TypeScript frontend connecting to the Rust HTTP Host via SSE and conversation snapshots. | [apps/web/frontend](../../../apps/web/frontend) · [web_server.rs](../../../crates/nola-app/src/web_server.rs) |
| Windows | Tauri 2 desktop shell hosting the shared Web UI and local `nola` Host. | [apps/windows](../../../apps/windows) |
| CLI / TUI | The single `nola` executable provides interactive TUI, headless CLI, Web Host, daemon, and external-agent usage queries. | [main.rs](../../../crates/nola-app/src/main.rs) · [cli.rs](../../../crates/nola-app/src/cli.rs) |
