> 本文适用于 Nola 2.0.0 及后续兼容版本。[接口与数据兼容策略](../../architecture/总体设计/VERSION_COMPATIBILITY.md)

# 统一代理架构：专家、Subagent 与多外部代理编排设计

更新：2026-12-08。本文定义 Nola Core 对**持久化专家（Expert）**、**临时子代理（Subagent）**与**外部执行代理（`codex` / `claude_code` / `antigravity` / `opencode`）**的二维正交统一架构、状态机、隔离模型、合并闸门、工具/HTTP 契约及跨端 UI 呈现。

## 0. 二维正交模型（身份与引擎解耦）

![统一 Agent 配置与多代理编排桌面端原型](figures/agent-orchestration-desktop-prototype.png)

![统一 Agent 配置与多代理编排移动端原型](figures/agent-orchestration-mobile-prototype.png)

- **维度 A — 角色与生命周期（Identity / Role）**：
  1. **专家（Saved Expert / `ExpertPeer`）**：可复用的专业角色定义（名称、职责、系统提示词、Skill、工具子集、`execution_backend`、`default_workspace_mode`、`default_verify_cmd`），支持 `@` 提及与跨会话复用。
  2. **临时子代理（Ephemeral Subagent）**：主 Agent 临场拆活派生的无名工人，任务结束即归档，不污染用户的专家目录。
- **维度 B — 执行引擎（Execution Runtime）**：
  1. **Nola 内置引擎（`nola`）**：使用已配置的 API 模型 / ChatGPT Plan / 本地 `llama.cpp` / `vLLM`，受 `nola-engine` 沙箱与叶子工具边界约束。
  2. **外部代理引擎（`codex` / `claude_code` / `antigravity` / `opencode`）**：通过各自真实 CLI 进程执行，具备独立配额探针与 `external_session_id` 原地续跑。

**统一底座**：无论角色是专家还是 Subagent，无论引擎是 Nola 内置还是外部 CLI，均由同一个 Core `ExternalAgentOrchestrator`（`crates/nola-app/src/orchestrator/`）以同一套 DAG、路径所有权锁、Git Worktree 隔离、合并闸门执行，并统一投影到 `ConversationSnapshot.background_tasks` 供五端展示。

## 1. 设计目标与原则

1. **Core 唯一控制面**：任务图（DAG）、文件所有权检查、配额门控、Worktree 生命周期、进程取消与合并闸门全部收口在 Rust Core（`crates/nola-app/src/orchestrator/`），客户端仅做投影展示与人工审批操作。
2. **硬隔离优先**：
   - 只读任务（代码审查、架构分析、安全排查）默认 `workspace_mode = "inherit"`，零拷贝复用当前工作区；
   - 写入/修改任务默认 `workspace_mode = "worktree"`，自动创建独立 Git Worktree（`.nola-worktrees/<work_id>`）与独立分支（`nola-agent/<run_short>/<work_short>`），严禁两个写入代理共享同一工作目录。
   - 支持仓库根目录 `.worktreeinclude`（每行一个相对路径），自动将未跟踪的本地配置（如 `.env`）安全复制到新建 worktree 中（拒绝路径穿越）。
3. **无关键词硬编码路由**：遵守仓库代理路由红线——不通过正则或关键词匹配决定是否调度外部代理；主 Agent（Nola Coordinator）通过结构化工具 schema（`dispatch_external_work` / `await_external_work` / `send_external_followup` / `inspect_work_diff` / `merge_or_discard_work`）自主规划拆解。
4. **严格执行隔离与配额感知**：
   - 外部代理始终通过 `execution_backends::run_external_agent_turn` 真实 CLI 进程执行，绝不静默降级为 Nola 普通聊天模型。
   - 派发前检查每个 backend 的并发槽位（默认每 backend 最大并发 `2`）及实时配额探针（`execution_backends::query_usage`）；若目标代理 `limit_reached == true`，任务进入 `waiting_quota` 状态并明确提示，不盲目拉起必然失败的进程。
5. **合并闸门（Verification & Merge Gate）**：
   - 子代理完成后不直接修改主分支；先在独立 worktree 中运行可选 `verify_cmd`（单测/构建），通过后进入 `ready_to_merge`。
   - `cautious`（默认）：等待用户或 Coordinator 审阅 diff 后显式调用 `merge` 合入主分支并清理 worktree。
   - `allow_all`：验证通过且无冲突时，允许按拓扑顺序自动合入主分支并清理 worktree；遇合并冲突立即中止合入并保留分支供人工或 Resolver 处理。

## 2. 领域模型与状态机（SQLite 持久化）

所有编排运行与子任务均作为持久化记录保存在 `Store`（`orchestration_run` / `orchestration_work_item`），进程重启后仍可查历史状态、Diff、分支与 `external_session_id`。

```mermaid
stateDiagram-v2
    [*] --> queued
    queued --> waiting_quota: 配额耗尽 (limit_reached)
    waiting_quota --> queued: 配额恢复 / 手动重试
    queued --> running: 依赖全部满足且获得并发槽位
    running --> verifying: 代理完成且配置了 verify_cmd
    running --> ready_to_merge: 代理完成 (worktree 模式无 verify_cmd)
    running --> completed: 代理完成 (inherit 只读模式)
    verifying --> ready_to_merge: 验证命令 exit 0
    verifying --> failed: 验证命令失败 (可 followup 续跑)
    ready_to_merge --> merged: 合入主分支并清理 worktree
    ready_to_merge --> discarded: 丢弃分支并清理 worktree
    ready_to_merge --> running: send_external_followup 打回续跑
    failed --> running: send_external_followup 原地续跑
    queued --> cancelled: 取消 Run
    running --> cancelled: 原子取消进程组
```

### 2.1 `OrchestrationRun`
- `id`: 唯一运行 ID（`orch_<uuid>`）
- `conversation_id`: 关联会话 ID（可选）
- `title`: 编排任务目标摘要
- `workspace_root`: 主仓库根目录
- `merge_policy`: `"cautious"` | `"allow_all"`
- `status`: `"running"` | `"completed"` | `"partial_failed"` | `"failed"` | `"cancelled"`
- `work_item_ids`: 子任务 ID 有序列表
- `created_at_ms` / `updated_at_ms`

### 2.2 `WorkItem`
- `id`, `run_id`, `title`, `prompt`
- `backend`: `"codex"` | `"claude_code"` | `"antigravity"` | `"opencode"`
- `model`: 可选外部模型覆写
- `workspace_mode`: `"inherit"` | `"worktree"`
- `owned_paths`: 声明负责的文件/目录前缀（并行写任务派发前做路径重叠拦截，防止合并冲突）
- `depends_on`: 上游 `WorkItem` ID 列表（DAG 拓扑调度）
- `verify_cmd`: 可选验证命令（在 worktree 内执行）
- `branch` / `worktree_path`: worktree 模式下分配的独立分支与路径
- `external_session_id`: 外部代理返回的真实会话 ID，用于 `send_external_followup` 原地续跑
- `status`, `output_summary`, `verify_output`, `error`, `started_at_ms`, `finished_at_ms`

## 3. 调度器执行流程

1. **校验与建图**：
   - 验证所有 `backend` 为合法外部执行代理；
   - 验证 `depends_on` 无环（拓扑检测）且引用的上游 ID 存在；
   - 验证同一并发层内的 `worktree` 写任务的 `owned_paths` 不互相重叠（如 `apps/web/` 与 `apps/web/src/Chat.svelte` 重叠则直接拒绝并要求重新切分）。
2. **后台调度循环**：
   - 按拓扑就绪顺序选取所有依赖已达成（`completed` / `ready_to_merge` / `merged`）的 `queued` 任务；
   - 检查每个 backend 的活动并发槽位与 `query_usage` 配额状态；
   - 为 `worktree` 任务自动执行 `git worktree add -b <branch> <worktree_path> HEAD` 并按 `.worktreeinclude` 复制配置；
   - 在独立后台线程调用 `execution_backends::run_external_agent_turn`，传入上游依赖的 `output_summary` 作为上下文衔接，持久化 `external_session_id` 与输出摘要；
   - 若配置了 `verify_cmd`，在 `worktree_path` 中运行验证并记录退出码与输出；
   - 任意任务取消或 Run 取消时，原子置位共享 `AtomicBool` 终止全部子代理进程。

## 4. Coordinator 工具契约

注册到 Nola Agent 工具集，供主对话模型自主编排：

| 工具名 | 作用 |
| --- | --- |
| `dispatch_external_work` | 创建 `OrchestrationRun` 并派发一个或多个外部代理 `WorkItem`（支持 `depends_on`、`owned_paths`、`workspace_mode`、`verify_cmd`、`merge_policy`） |
| `await_external_work` | 等待指定 `run_id` 或 `work_id` 完成（或轮询当前各子任务状态与输出摘要） |
| `send_external_followup` | 基于原 `external_session_id` 与同一 `worktree_path` 向已完成/失败/待合并的子任务发送追问或修复指令 |
| `inspect_work_diff` | 查看指定 `work_id` 独立 worktree 的 `git status`、`git diff --stat`、补丁片段与验证日志 |
| `merge_or_discard_work` | 将 `ready_to_merge` 的子任务分支合入主工作区并清理 worktree，或放弃该分支并清理 worktree |

## 5. WebHost / Daemon HTTP 接口

- `GET /api/orchestration/runs`：列出编排运行记录及各自 `work_items`
- `POST /api/orchestration/runs`：创建并异步启动多外部代理编排运行
- `GET /api/orchestration/runs/{id}`：查询单个运行及其全部子任务详情
- `POST /api/orchestration/runs/{id}/cancel`：原子取消运行及所有活动子任务
- `POST /api/orchestration/work/{id}/followup`：基于 `external_session_id` 续跑子任务
- `GET /api/orchestration/work/{id}/diff`：获取子任务 worktree 的 Diff 与验证报告
- `POST /api/orchestration/work/{id}/merge`：合入子任务分支并清理 worktree
- `POST /api/orchestration/work/{id}/discard`：丢弃子任务分支并清理 worktree

## 6. 演进路线

- **Phase 1（当前实现）**：SQLite 持久化 DAG + 路径所有权防冲突 + Git Worktree 自动隔离与 `.worktreeinclude` + 配额感知门控 + 并发调度/续跑/原子取消 + 验证与合并闸门 + Coordinator 工具集 + WebHost REST API。
- **Phase 2（UI 与房间联动）**：在 `Activity` / `WorkspaceReview` 面板展示多外部代理 DAG 进度与一键合入/打回；支持 Room 中 `@Codex` / `@ClaudeCode` 并发派活。
- **Phase 3（ACP 深度集成）**：接入 Agent Client Protocol 长连接，将外部代理内部的细粒度审批请求桥接到 Nola 统一的 FIFO `InteractionHub`。
