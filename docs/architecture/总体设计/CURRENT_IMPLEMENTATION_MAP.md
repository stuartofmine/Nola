> 本文适用于 Nola 2.0.0 及后续兼容版本。[接口与数据兼容策略](VERSION_COMPATIBILITY.md)

# 当前实现与模块映射（8-Crate 统一架构）

简体中文 · [English](CURRENT_IMPLEMENTATION_MAP.en.md)

核对：2026-12-17。本页记录当前工作树的 8-crate 统一 Rust 工作区、部署形态与源码入口。模块是职责边界，多个模块可共用统一二进制 `nola` 与统一 FFI 库 `nola-app`。

## 1. 统一 8-Crate 工作区职责映射

| Crate | 核心职责 | 关键源码入口 |
| --- | --- | --- |
| `nola-types` | 共享领域模型、消息、`ReplyAttribution`、工具规范、预算、严格权限档位（`workspace_auto` \| `cautious` \| `allow_all`）、模型协议与能力类型 | [lib.rs](../../../crates/nola-types/src/lib.rs) · [model.rs](../../../crates/nola-types/src/model.rs) |
| `nola-store` | SQLite WAL + FTS5 统一存储（`user_version = 2`）、加密 Vault、服务锁与事务端口 | [db.rs](../../../crates/nola-store/src/db.rs) · [vault.rs](../../../crates/nola-store/src/vault.rs) |
| `nola-llm` | 多厂商 LLM 客户端（OpenAI Chat/Responses、Anthropic、Gemini、Sign in with ChatGPT、SSE、隐私脱敏）与 OS 原生 TLS（macOS/Windows） | [lib.rs](../../../crates/nola-llm/src/lib.rs) · [siwc.rs](../../../crates/nola-llm/src/siwc.rs) |
| `nola-tools` | 统一工具运行时（文件读写/补丁、OS 沙箱 Shell/PTY、ripgrep/glob、LSP、文档解析、SSRF 安全网页抓取/搜索、CDP 浏览器、桌面自动化、QuickJS Code Mode） | [lib.rs](../../../crates/nola-tools/src/lib.rs) |
| `nola-mcp` | MCP 客户端管理器（stdio / HTTP / SSE 传输、OAuth 2.1 / PKCE） | [lib.rs](../../../crates/nola-mcp/src/lib.rs) |
| `nola-engine` | Agent 执行循环、权威 `ConversationRuntime` & FIFO `InteractionHub`、上下文压缩、Hooks、循环守卫、规划、策略与子代理 | [loop_runner.rs](../../../crates/nola-engine/src/loop_runner.rs) · [runtime.rs](../../../crates/nola-engine/src/runtime.rs) · [policy.rs](../../../crates/nola-engine/src/policy.rs) |
| `nola-modules` | 持久化记忆、代码记忆、Skills、Goals/SOPs、数据源、Rooms/Peers、自动化/消息、调度器、A2UI、本地模型/插件、GUI 极简 `PATH` 探测与签名更新器 | [lib.rs](../../../crates/nola-modules/src/lib.rs) · [local_models_plugins.rs](../../../crates/nola-modules/src/local_models_plugins.rs) |
| `nola-app` | 统一单一二进制 `nola`（CLI / TUI / 本地 Web Host / 后台 Daemon / 更新校验）、外部代理流式执行与用量查询、持久 `runtime_state` 控制面桥接、统一 C ABI / JNI FFI 库（`rlib` / `staticlib` / `cdylib`） | [main.rs](../../../crates/nola-app/src/main.rs) · [execution_backends.rs](../../../crates/nola-app/src/execution_backends.rs) · [runtime_state.rs](../../../crates/nola-app/src/runtime_state.rs) · [ffi.rs](../../../crates/nola-app/src/ffi.rs) |

## 2. 15 业务模块源码入口

| 模块 | 当前源码入口 | 实际边界与约束 |
| --- | --- | --- |
| 01-领域与协议 | [nola-types/lib.rs](../../../crates/nola-types/src/lib.rs) · [model.rs](../../../crates/nola-types/src/model.rs) | 包含 `ReplyAttribution`、严格 `PermissionProfile::parse_strict` 与统一错误/快照模型；Service、C ABI、Store schema 与配对协议分别版本化。 |
| 02-Core与状态机 | [loop_runner.rs](../../../crates/nola-engine/src/loop_runner.rs) · [runtime.rs](../../../crates/nola-engine/src/runtime.rs) | 权威 `ConversationPhase`、`StreamReset`、FIFO `InteractionHub` 与取消语义唯一归属 Rust Core，禁止客户端另建状态机。 |
| 03-Application与事务 | [daemon.rs](../../../crates/nola-app/src/daemon.rs) · [runtime_state.rs](../../../crates/nola-app/src/runtime_state.rs) | Service（桌面）与嵌入式 FFI（移动）复用同一 Application 命令边界；只读查询命令须同步注册三端只读白名单。 |
| 04-存储与索引 | [nola-store/db.rs](../../../crates/nola-store/src/db.rs) · [vault.rs](../../../crates/nola-store/src/vault.rs) | `user_version = 2` 基线；拒绝静默改写或删除未知/旧版 v1 数据库。 |
| 05-执行与恢复 | [cli/run_turn.rs](../../../crates/nola-app/src/cli/run_turn.rs) · [web_server/chat_sse.rs](../../../crates/nola-app/src/web_server/chat_sse.rs) · [execution_backends.rs](../../../crates/nola-app/src/execution_backends.rs) | Nola 模型轮次走 `AgentEngine`；外部代理（`codex` / `claude_code` / `antigravity` / `opencode`）走独立 CLI 流式执行器，不回落或混入 Nola 对话模型。 |
| 06-工具与证据 | [nola-tools/lib.rs](../../../crates/nola-tools/src/lib.rs) · [nola-types/tool.rs](../../../crates/nola-types/src/tool.rs) | 读写拒绝非普通文件（FIFO/socket/设备节点）并防符号链接逃逸；Shell 取消立即终止整个进程组。 |
| 07-权限与平台 | [policy.rs](../../../crates/nola-engine/src/policy.rs) · [real_runtime_e2e.rs](../../../crates/nola-app/tests/real_runtime_e2e.rs) | 支持 `workspace_auto` \| `cautious` \| `allow_all`；会话级授权严格限定 `(conversation_id, tool_name, target_key)`；严禁按自然语言关键词推断授权。 |
| 08-模型配置与调用 | [config.rs](../../../crates/nola-app/src/config.rs) · [cli/model_siwc.rs](../../../crates/nola-app/src/cli/model_siwc.rs) · [execution_backends.rs](../../../crates/nola-app/src/execution_backends.rs) | 支持提供商目录能力发现、SIWC OAuth PKCE 令牌交换/刷新，以及外部代理 `usage_quota` 只读探测与 60s 缓存。 |
| 09-上下文与压缩 | [compaction.rs](../../../crates/nola-engine/src/compaction.rs) · [nola-llm/client.rs](../../../crates/nola-llm/src/client.rs) | Hook 输出与压缩重试有界截断，`OutputLimit` 优雅精简重试不破坏工具调用配对。 |
| 10-Goal任务与子代理 | [goals_sops.rs](../../../crates/nola-modules/src/goals_sops.rs) · [rooms_peers.rs](../../../crates/nola-modules/src/rooms_peers.rs) · [subagents.rs](../../../crates/nola-engine/src/subagents.rs) | 专家回复与外部代理回复通过 `ReplyAttribution` 持久化区分（`nola` / `expert` / `external_agent` / `expert_via_external`）。 |
| 11-Skill插件与MCP | [skills.rs](../../../crates/nola-modules/src/skills.rs) · [nola-mcp/lib.rs](../../../crates/nola-mcp/src/lib.rs) | OAuth 回调与外链强制 `http`/`https` 校验与 SSRF 防护。 |
| 12-记忆数据源与自动化 | [memory.rs](../../../crates/nola-modules/src/memory.rs) · [data_sources.rs](../../../crates/nola-modules/src/data_sources.rs) · [automations_messaging.rs](../../../crates/nola-modules/src/automations_messaging.rs) | 所有外部命令探测（含 `git`）统一经 `find_binary_on_path` 兼容 GUI 极简 `PATH`。 |
| 13-客户端投影 | [ffi.rs](../../../crates/nola-app/src/ffi.rs) · [daemon/context.rs](../../../crates/nola-app/src/daemon/context.rs) · [AppleConversationRuntimeSnapshot.swift](../../../shared/apple/Chat/AppleConversationRuntimeSnapshot.swift) | 5 端统一消费 `ConversationSnapshot` (`schema_version = 1`) 与规范投影消息（含 `reply_attribution`）。 |
| 14-远程Host与同步 | [web_server.rs](../../../crates/nola-app/src/web_server.rs) · [web_api.rs](../../../crates/nola-app/src/web_api.rs) · [transport/tailcat](../../../transport/tailcat/README.md) | 统一提供 `/api/chat/conversations/{id}/runtime-snapshot`、`/runtime-state` 与 `/api/execution-backends/usage`。 |
| 15-观测与验收 | [budget.rs](../../../crates/nola-types/src/budget.rs) · [test_mac_layers.sh](../../../scripts/test_mac_layers.sh) · [finalize_release.sh](../../../scripts/releases/finalize_release.sh) | Mac XCTest 强制使用 `-configuration Test`；发布物统一暂存于 `build/releases/<version>/`。 |

## 3. 客户端部署与原生制品

统一静态/动态库由 `crates/nola-app` 直接产出（不再存在历史 `nola_core` / `nola_mobile_bindings` 拆分）。

| 客户端 | 部署方式 | 核心入口 |
| --- | --- | --- |
| **macOS** | SwiftUI / AppKit 原生应用，通过统一 FFI 库与随包 `nola-runtime` 执行本地任务与外部代理。 | [apps/macos](../../../apps/macos) · [shared/apple](../../../shared/apple) |
| **iOS / iPadOS** | SwiftUI 应用，通过 C ABI 嵌入 `nola-app` 静态库，支持远程多宿主机观察与控制。 | [apps/ios](../../../apps/ios) · [crates/nola-app/src/ffi.rs](../../../crates/nola-app/src/ffi.rs) |
| **Android** | Kotlin / Jetpack Compose 应用，通过 JNI 嵌入 `nola-app` 动态库，支持远程多宿主机。 | [apps/android](../../../apps/android) · [crates/nola-app/src/ffi.rs](../../../crates/nola-app/src/ffi.rs) |
| **Web** | Svelte / TypeScript 前端连接 `nola web` Rust HTTP Host，通过 SSE 与 `ConversationSnapshot` 驱动界面。 | [apps/web/frontend](../../../apps/web/frontend) · [crates/nola-app/src/web_server.rs](../../../crates/nola-app/src/web_server.rs) |
| **Windows** | Tauri 2 桌面壳承载共享 Web UI，托管本机 `nola` Rust Host 进程与系统原生 TLS（Schannel）。 | [apps/windows](../../../apps/windows) |
| **CLI / TUI** | 单一 `nola` 可执行文件，同时承载交互 TUI、无头 CLI、Web Host、Daemon 与外部代理查询。 | [crates/nola-app/src/main.rs](../../../crates/nola-app/src/main.rs) · [crates/nola-app/src/cli.rs](../../../crates/nola-app/src/cli.rs) |
