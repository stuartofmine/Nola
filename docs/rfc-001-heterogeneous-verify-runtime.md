# RFC-001：Nola Core 异构多端协同与编译验收运行时设计方案

- **状态**：Draft（Core 收敛修订版）
- **基线兼容**：Nola 2.0.0（8-crate Rust 工作区，单一二进制 `nola`，SQLite `user_version = 2`）
- **目标拓扑**：移动端/Web 客户端（iOS / Android / Web） → Mac 主控宿主机（`nola server` + Rust Core `SuperAgent`） → Windows 11 / Linux 实机验证节点（`nola worker`）
- **核心原则**：**Single Source of Truth in Rust Core**。不引入平行 Python 调度器、独立 `nats-server`、无鉴权 `git daemon` 或第二套状态机/前端；全部状态机、派生门禁、Barrier 汇聚、权限衰减、审批门控与远端 Worker 协议统一收敛进 `nola-engine`、`nola-tools`、`nola-store` 与 `nola-app`，复用现有 `nola server`、Tailscale HTTPS 私网与四端客户端。

---

## 一、需求定义与设计边界

### 1.1 核心业务闭环

开发者在移动场景下通过现有 Nola 移动端（iOS / Android）或 Web 端向 Mac 主控宿主机下发编码或重构指令；Mac 宿主机在不触碰日常开发工作树的前提下，通过 APFS 写时复制（`clonefile(2)`）派生隔离沙盒完成代码检索与修改；随后按需扇出跨平台验收任务至私网内的 Windows 11 与 Linux `nola worker` 节点，并行完成热缓存增量编译、GUI/无头首帧抓屏，并在单端编译失败时支持按需升格为受限本地排障子 Agent（`Fixer SubAgent`）；最终将双端构建摘要与截图通过 `nola server` 推送至客户端，经人工按纪元（`epoch`）幂等审批后，在主仓库创建或快进 `refs/heads/verified/{run_id}` 分支；若人工打回（`REQUEST_CHANGES`），则携反馈进入下一纪元闭环。

### 1.2 功能性需求

- **移动异步脱手与断点追赶**：客户端下发指令后可随时锁屏断网；重回前台时通过现有 `GET /api/chat/conversations/{id}/runtime-snapshot` 与 `projection_cursor` / SSE 单调序号无损追齐最新进度、构建摘要与截图附件，不阻塞后台执行。
- **宿主机零污染隔离**：编码与试错均在同卷瞬态 CoW 克隆沙盒内完成，绝不修改 Mac 主仓库的未保存改动、`.git/index` 暂存区及当前活跃分支。
- **受控主从裂变与 Barrier 屏障汇聚**：`SuperAgent` 默认原地直跑（Inline-First），仅在物理异构边界、高噪只读考古或无交集并行任务时派生子任务，并通过 `WaitMode::All` Barrier 屏障单次批量唤醒主循环以保护前缀 KV-Cache。
- **单向权限衰减与工具隔离**：子任务权限严格收敛于父级授权真子集，结合 Clean-Slate 静态工具模板、Fork-on-Prefix `ToolGuard`、OS 级沙盒（macOS Seatbelt / Linux `bwrap` / Windows Job Object）与远端补丁二次审计，阻断越权写、symlink 逃逸、密钥泄漏与自我审批。
- **跨端分槽热缓存与确定性抓屏**：Windows 与 Linux `nola worker` 为每个并发槽位维护独立热构建工作区，按首帧就绪信号抓屏并执行窗口/进程存活/像素有效性校验。

### 1.3 范围裁剪（Non-Goals）

- **不引入独立消息中间件与平行语言运行时**：不依赖外部 `nats-server`、Python `mac_hub.py`/`worker.py` 或独立的 `web/index.html`；队列租约、事件流与制品元数据统一由 `nola-store`（SQLite WAL）与 `nola server`（HTTPS + SSE）承载。
- **不做多节点并发写同一模块的自动语义合并**：并行读写子任务在派发期即由 `SpawnGatekeeper` + `ClusterBlackboard::claim_paths` 写集相交检测硬拦截。
- **不裸露无鉴权端口与公网端口**：取消无鉴权 `git daemon`（9418）；所有控制面、源码快照分发与制品上传均走 `nola server` 的 TLS（Tailscale Serve / 局域网 HTTPS）与分角色 Bearer Token 鉴权。

---

## 二、总体架构与 Core 模块映射

### 2.1 架构分层与现有 Crate 收敛映射

| 架构分层 | 载体与源码落点 | 部署节点 | 核心职责 |
|---|---|---|---|
| 私网接入与 TLS | Tailscale（`tailscale serve`）+ `crates/nola-app/src/web_server/`（`tailcat.rs`, `auth.rs`, `paired.rs`） | 全节点入网；Mac 暴露唯一 HTTPS 入口 | 提供私网加密传输与统一入口；签发并校验分角色令牌（`client` / `worker:win` / `worker:linux`），严格隔离管理与审批权限 |
| 主控状态机与审批面 | `crates/nola-engine/src/runtime.rs`（`ConversationRuntime`, `InteractionHub`）+ `crates/nola-store/` | Mac 主控宿主机 | 持久化任务状态、事件序号、纪元审批记录、Worker 租约心跳与构建截图/补丁制品 |
| 派生门禁与屏障调度 | `crates/nola-engine/src/subagents.rs`（`SubagentManager`, `WaitMode::All`）+ `cluster_bus.rs`（`ClusterBlackboard`） | Mac 主控宿主机 | 执行 `SpawnGatekeeper` 四道硬门禁、写集冲突拦截、Barrier 批量唤醒与超时/速败取消广播 |
| 权限衰减与沙盒围栏 | `crates/nola-engine/src/policy.rs` + `crates/nola-tools/src/`（OS Sandbox / CoW / Privacy Redactor） | Mac 主控机 & 远端 Worker | `CapabilityGrant::attenuate_for_child`、路径规范化与大小写折叠检查、环境变量净室化、macOS Seatbelt / Linux `bwrap` / Windows Job Object 隔离 |
| 机内 CoW 沙盒 | `crates/nola-tools/src/`（原生调用 macOS `clonefile(2)` / Linux `FICLONE` / 回退 `git worktree`） | Mac 主控宿主机 | 毫秒级同卷写时复制克隆含编译产物的沙盒；托管 `caffeinate -i` 防休眠锁并在退出/异常时 RAII 回收 |
| 鉴权源码快照分发 | `crates/nola-app/src/web_server/workers.rs`（新增）+ `git bundle` | Mac 主控宿主机 | 推包前执行密钥扫描与跨平台路径预检，生成只读 `git bundle` 经鉴权 HTTPS 流式下发给获准 Worker，替代无鉴权 `git daemon` |
| 异构执行与抓屏面 | `nola worker` 子命令（复用同一 `nola` 二进制，`crates/nola-app/src/cli/worker.rs`） | Windows 11 / Linux 主机 | 按静态槽位并发 Pull 领单、分槽热缓存构建、周期心跳续租与取消感知、首帧抓屏、异常时运行受限 `Fixer SubAgent` 并回传 `.patch` |
| 移动与桌面遥控端 | 现有 Nola iOS / Android / macOS / Web 客户端 | 手机 / 桌面 | 复用 `runtime-snapshot`、SSE 增量投影、附件预览与 `InteractionHub` 审批卡片，支持 `APPROVE` 与 `REQUEST_CHANGES` |

### 2.2 Core 持久化模型与 HTTP/FFI 契约

遵循 Nola 2.0.0 兼容策略：新增表采用向后兼容的增量迁移（若变更 schema 版本须带版本协商与回滚保护），所有只读/变更命令同步登记至 `crates/nola-app/src/daemon/command_contract.json` 并通过 `python3 scripts/generate_command_contract.py --check` 锁步校验。

- **SQLite WAL 持久状态（`nola-store`）**：
  - `verify_nodes`：`node_id`, `os` (`windows` | `linux` | `macos`), `capabilities_json` (如 `["gui"]`), `max_slots`, `busy_slots`, `lockfile_hashes_json`, `last_heartbeat_ms`, `ttl_ms`（默认 `45_000`）。
  - `verify_runs`：`run_id`, `conversation_id`, `epoch`, `snapshot_oid`, `phase` (`CODING` | `VERIFYING` | `FIXING` | `AWAITING_APPROVAL` | `APPROVED` | `REJECTED` | `FAILED` | `CANCELLED`), `sandbox_path`, `updated_at_ms`。
  - `verify_jobs`：`job_id`, `run_id`, `epoch`, `subtask_id`, `mode` (`deterministic_job` | `agent_loop`), `target_os`, `target_cap`, `preferred_node_id`, `claimed_by_node_id`, `slot_id`, `lease_expires_at_ms`, `cancel_requested`, `status`, `result_json`。
  - `verify_approvals`：联合主键 `(run_id, epoch)`，记录 `expected_oid`, `action` (`APPROVE` | `REQUEST_CHANGES`), `feedback`, `actor_token_id`, `decided_at_ms`（数据库唯一约束天然保证同一 `(run_id, epoch)` 严格幂等单次生效）。
  - **制品存储**：复用 Core 附件/制品存储目录（带 7 天 TTL 回收策略），统一存放 `{run_id}-{epoch}-{os}.png` 与 `{run_id}-{epoch}-{subtask_id}.patch`，并记录 SHA-256。
- **鉴权 HTTP API（`crates/nola-app/src/web_server/workers.rs`）**：
  - `POST /api/workers/heartbeat`（`worker:*`）：刷新节点在线状态、槽位与热缓存哈希；响应返回当前该节点正在运行任务的 `cancel_job_ids: Vec<String>`。
  - `POST /api/workers/jobs/pull`（`worker:*`）：按节点 OS、能力标签、空闲槽位与 `lockfile_hash` 亲和性原子领取任务，签发 `45s` 租约。
  - `POST /api/workers/jobs/{job_id}/renew`（`worker:*`）：每 `15s` 续租并上报阶段进度事件；若主控已标记 `cancel_requested = true`，立即返回 `{ "cancel": true }` 触发远端杀进程组。
  - `GET /api/workers/snaps/{run_id}/{epoch}.bundle`（`worker:*`）：仅对持有该 `run_id` 有效租约的 Worker 开放流式只读快照下载。
  - `POST /api/workers/jobs/{job_id}/blobs`（`worker:*`）：仅允许写回归属于自身 `job_id` 命名空间的截图或补丁（彻底杜绝跨节点覆盖）。
  - `POST /api/workers/jobs/{job_id}/complete`（`worker:*`）：提交结构化构建摘要、退出码与制品引用。
- **客户端与控制面（复用现有 4 端契约）**：
  - 客户端通过现有 `GET /api/chat/conversations/{id}/runtime-snapshot` 与 SSE 接收验收卡片、双端截图与状态更新；
  - 审批动作走现有 `InteractionHub` 交互通道（仅 `client:*` 令牌可调用，`worker:*` 与子进程物理无权限），载荷强制绑定 `{ run_id, epoch, oid, action, feedback? }`。
- **Git 引用隔离规范**：
  - 跨机快照由临时沙盒生成只读 `git bundle` 存放在 Core 制品目录（任务完成或超 7 天自动清理），不污染主仓库任何分支；
  - 审批落盘仅在 Mac 主仓库原子更新 `refs/heads/verified/{run_id}`（`git update-ref`），绝不触碰主仓库当前检出工作区与 `.git/index`。

---

## 三、SuperAgent 派生判断门禁与 Barrier 屏障调度

### 3.1 “原地直跑优先”与四维派生触发矩阵

`SuperAgent`（运行于 `nola-engine::loop_runner`）默认原地执行，仅在满足以下四维收益边界时通过 `dispatch_subtasks(specs, join_policy)` 触发裂变：

| 任务场景 | 决策维度 | 裁决动作 | 目标执行形态 | 核心工程收益 |
|---|---|---|---|---|
| 依赖特定 OS / 编译链 / 桌面会话（Win11 MSVC 抓屏、Linux musl 构建） | 物理异构边界 | 刚性派生 | 默认派 `deterministic_job`；单端报错且主控盲修不过时升格为远端 `Fixer SubAgent` | 跨越宿主机物理边界，常规验证零额外推理 Token |
| 高噪只读代码考古或巨型日志排障（全局检索、分析数万行编译日志） | 主线 KV-Cache 防污染 | 推荐派生 | 同机只读 `Explorer SubAgent`（Clean-Slate 短前缀） | 将高噪探测关在瞬态上下文销毁，仅回传千字内摘要 |
| 修改路径无交集的独立子任务（双端并行验收、独立子模块补测） | 真实并行加速边界 | 按需派生 | 并行扇出隔离任务并在 Barrier 对齐 | 墙钟时间压缩至最慢单支 |
| 高破坏性方案探路（依赖大版本升级试编译） | 回滚成本边界 | 可选派生 | 同机 CoW 独立沙盒试跑 | 失败即删目录，主沙盒干净 |
| 同文件或紧耦合调用链修改、单步快检 | 伪分治反模式 | 拒绝派生（原地直跑） | `SuperAgent` 直接调用本地工具 | 省去冷启动 Prefill，杜绝合并冲突 |

### 3.2 “先工单、后脑子”的两级递进机制

- **`deterministic_job`（默认首选）**：远端 `nola worker` 按确定性流水线执行 `fetch bundle → 分槽热缓存检出 → 增量编译 → 首帧探针抓屏 → 有效帧校验 → 上传制品`，零大模型调用。
- **`agent_loop`（受限自治，异常升格）**：仅当某端返回平台特定编译失败、且 Mac 沙盒首轮修正仍未通过时，`SuperAgent` 才向该能力节点派发步数受限（`max_steps <= 12`）、硬超时受限（`hard_timeout_sec <= 600`）且锁死 `touch_paths` 的 `Fixer SubAgent` 原地排障。

### 3.3 运行时确定性门禁（`SpawnGatekeeper`）

`dispatch_subtasks` 在真正派发前，由 `nola-engine::subagents::SpawnGatekeeper` 同步执行四道硬拦截，不合规批次直接返回结构化错误引导主模型原地收敛：

1. **树深硬限**：默认 `max_depth = 1`（`SuperAgent → SubAgent`），禁止子 Agent 递归裂变。
2. **预算核验**：`deterministic_job` 计为 `0`，`agent_loop` 按单支保底成本预估；超出剩余预算立即拒收。
3. **节点在线快检**：实时核验 `verify_nodes` 活跃心跳表中 `target_os:target_cap` 是否在线；离线秒级报错，避免干等超时。
4. **规范化写集冲突拦截（Write-Set Intersection）**：所有 `read_write` 子任务必须声明非空 `touch_paths`；先统一经过路径规范化（禁止 `..`、绝对路径、盘符、NUL 字节，统一 Unicode NFC + 大小写折叠），再复用 `ClusterBlackboard::claim_paths` 检测任意两支是否存在相等或父子包含关系，冲突即拒收整批。

### 3.4 分槽热缓存、Pull 反压、Barrier 唤醒与取消联动

- **分槽隔离的热缓存工作区**：每个 `nola worker` 按硬件配置静态并发槽位（Windows GUI 节点固定 `1` 槽；大内存 Linux 节点可配 `2–4` 槽）。每个槽位拥有独立检出目录 `{worker_root}/slots/slot-{i}/repo`，绝不跨槽共享工作树；仅共享进程安全的全局依赖下载缓存（如 `CARGO_HOME` 缓存目录）。若某次增量构建失败且检测到 `Cargo.lock`/工具链版本变更，支持自动回退一次干净构建确认。
- **Pull 领单与心跳续租**：Worker 仅在有空闲槽位时调 `/api/workers/jobs/pull`，优先领取 `lockfile_hash` 匹配的亲和任务；执行期间每 `15s` 调 `/renew` 续租（`lease = 45s`），若节点掉线超过 `45s` 自动释放租约并上报超时。
- **Barrier 批量唤醒（保活 KV-Cache）**：主循环扇出后通过 `SubagentManager::wait_batch(WaitMode::All)` 进入 `WAITING_BARRIER`，禁止子任务逐个碎片化唤醒主循环；待全部分支完成（或触发硬超时 / 可选 `fail_fast`）后，按声明顺序组装为单条聚合观测写回主循环末尾。
- **超时/速败取消广播**：一旦 Barrier 触达硬超时、用户取消会话或触发 `fail_fast`，主控立即将同批次未完成 `verify_jobs.cancel_requested = 1`；远端 Worker 在下一次心跳或 `/renew`（最迟 `15s`，若保持 SSE 则毫秒级）收到 `cancel: true`，立即强杀子进程组（Unix `killpg` / Windows Job Object）并释放槽位。

---

## 四、四级工具集分层、单向权限衰减与防逃逸防线

### 4.1 四级执行角色与权限边界矩阵

| 执行角色 | 暴露工具集 | 文件系统读写边界 | Core 令牌与接口权限 | 越界或阻塞处置 |
|---|---|---|---|---|
| `SuperAgent`（Mac 主控） | `read_file`, `edit_file`, `write_file`, `grep_glob`, `bash`, `dispatch_subtasks`, `request_human_gate` | 读写当前 CoW 沙盒；主仓库仅允许 Core 在审批通过后原子更新 `refs/heads/verified/*` | 内部进程权限，但**无法伪造**客户端 `APPROVE` 动作（审批必须由已配对外部 `client` 令牌经 `InteractionHub` 写入） | 允许挂起并通过 `InteractionHub` 向移动端发起审批 |
| `Explorer SubAgent`（只读检索） | `read_file`, `grep_glob`, `web_fetch`（按需）, 受限只读 `bash` | 工作区只读挂载（Linux `bwrap --ro-bind` / macOS Seatbelt 只读规则） | 无任何 HTTP/Daemon 令牌；子进程净室环境无密钥 | 后台无头 Fail-Fast：写尝试立即报错 |
| `Fixer SubAgent`（远端排障） | `read_file`, `edit_file`, `write_file`, `grep_glob`, `bash` | 仅限写父级授权 `touch_paths` 子树；硬锁定 `.git/`, `.github/workflows/`, `.gitattributes`, `.gitmodules`, `.cargo/config.toml` 只读 | 宿主 `nola worker` 持有 `worker:{os}` 令牌，**绝不透传**给子进程；仅可上传自身 `job_id` 制品 | 需改越界文件时以 `status = "BLOCKED"` 交回 `SuperAgent` |
| `Deterministic Worker`（编译抓屏工单） | 无大模型工具集 | 独占当前 `slot-{i}/repo` 目录 | `worker:{os}`：仅拉取已获租约快照、续租、上传本 `job_id` 截图与结果 | 退出非零、超时或废图即杀进程组并报 `BUILD_FAILED` |

### 4.2 KV-Cache 双路径保活策略

- **Clean-Slate 独立短上下文（默认）**：`Explorer` 与远端 `Fixer` 不继承主循环长历史，直接绑定按角色固化、字段字典序锁定的静态工具 Schema（`PROFILE_EXPLORER` / `PROFILE_FIXER`），同类子任务间共享前缀缓存且物理隐藏禁用工具。
- **Fork-on-Prefix 继承父级热上下文（同机紧耦合特例）**：保持请求头部 `tools` 声明字节完全一致，在本地 `ToolGuard` 执行层拦截禁用工具并秒级返回结构化拒绝，避免击穿已预热的长前缀 KV-Cache。

### 4.3 单向权限衰减与五道防逃逸防线

1. **后台无头 Fail-Fast**：所有 `SubAgent` 强制剥离 `dispatch_subtasks` 与 `request_human_gate`，禁止后台进程静默挂起等待用户输入。
2. **OS 级运行时沙盒（覆盖三端）**：
   - **Linux**：无特权 `bwrap` 隔离沙盒根与 `$HOME`；
   - **macOS**：复用 `nola-tools` 现有 Seatbelt（`sandbox-exec`）策略，写权限仅放行 `sandbox_root` 与隔离 `TMPDIR`；
   - **Windows**：以 Job Object 绑定子进程树（`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`）并附加 `CREATE_NO_WINDOW`，防止弹窗遮挡抓屏与残留进程锁句柄。
3. **环境变量净室化（Secret Scrubbing）**：LLM API Key、Worker Bearer Token 与 Vault 密钥仅驻留宿主进程内存，派生编译与 `bash` 子进程时采用分 OS 白名单构造环境：
   - 通用：`PATH`, `LANG`, `LC_ALL`, `TERM`, `TEMP`, `TMP`, `CARGO_HOME`, `RUSTUP_HOME`, `NOLA_SMOKE_READY_FILE`；
   - macOS 补充：`DEVELOPER_DIR`, `SDKROOT`；
   - Linux 补充：`DISPLAY`, `WAYLAND_DISPLAY`, `XAUTHORITY`；
   - Windows 补充：`SYSTEMROOT`, `WINDIR`, `COMSPEC`, `APPDATA`, `LOCALAPPDATA`, `PROGRAMFILES`, `PROGRAMFILES(X86)`, `NUMBER_OF_PROCESSORS`；
   - 强制覆盖 `HOME` / `USERPROFILE` 指向隔离沙盒临时目录，并设 `GIT_TERMINAL_PROMPT=0`。
4. **远端补丁五项严格二次审计（防 Symlink 与构建钩子 RCE）**：
   - 远端节点无权推送 Git；`Fixer` 结束后，Worker 先对 `git status --porcelain -z` 逐路径过 `ToolGuard` 校验，生成 `git diff HEAD` 补丁上传；
   - Mac 主控拉回补丁后、执行 `git apply` 之前，必须解析补丁头与变更集，强制拦截：
     1. 任何 **symlink（`mode 120000`）** 或 **submodule（`mode 160000`）** 变更；
     2. 任何非白名单 **binary diff**；
     3. 任何包含 `..`、绝对路径或路径遍历的 diff 头；
     4. 任何命中 `HARD_PROTECTED_PREFIXES`（大小写折叠后匹配 `.git`、`.github/workflows`、`.gitattributes`、`.gitmodules`、`.cargo/config.toml`）的路径；
     5. 任何超出该 `Fixer` 租约 `touch_paths` 的文件路径。
5. **Core 协议层令牌作用域隔离**：
   - `web_server/auth.rs` 对令牌按角色硬鉴权：`worker:*` 令牌访问 `/api/chat/.../interactions`（审批接口）或跨 `job_id` 写入制品直接返回 `403 Forbidden`；`client` 令牌不可访问 `/api/workers/*` 内部执行接口。

### 4.4 Core 门禁与权限衰减参考设计（Rust / `nola-engine`）

```rust
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoleProfile {
    SuperAgent,
    ExplorerRo,
    FixerRw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskMode {
    DeterministicJob,
    AgentLoop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessMode {
    ReadOnly,
    ReadWrite,
}

const HARD_PROTECTED_PREFIXES: &[&str] = &[
    ".git",
    ".github/workflows",
    ".gitattributes",
    ".gitmodules",
    ".cargo/config.toml",
];

/// 严格规范化相对 POSIX 路径：拒绝空路径、绝对路径、盘符、NUL 字节与 `..`
pub fn normalize_rel_path(raw: &str) -> Result<String, String> {
    if raw.is_empty() || raw.contains('\0') {
        return Err("path must be non-empty and free of NUL bytes".into());
    }
    let replaced = raw.replace('\\', "/");
    if replaced.starts_with('/') || replaced.as_bytes().get(1) == Some(&b':') {
        return Err(format!("absolute or drive-prefixed path rejected: '{raw}'"));
    }
    let mut parts = Vec::new();
    for comp in Path::new(&replaced).components() {
        match comp {
            Component::Normal(s) => {
                let text = s.to_str().ok_or_else(|| "non-UTF8 path segment".to_string())?;
                if !text.is_empty() {
                    parts.push(text);
                }
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("path traversal rejected: '{raw}'"));
            }
        }
    }
    if parts.is_empty() {
        return Err(format!("empty normalized path: '{raw}'"));
    }
    Ok(parts.join("/"))
}

/// 大小写不敏感（适配 macOS/Windows FS）的子路径包含判定
pub fn is_subpath_ci(child_norm: &str, parent_norm: &str) -> bool {
    let c = child_norm.to_lowercase();
    let p = parent_norm.to_lowercase();
    c == p || (c.starts_with(&p) && c.as_bytes().get(p.len()) == Some(&b'/'))
}

pub fn paths_overlap_ci(a_norm: &str, b_norm: &str) -> bool {
    is_subpath_ci(a_norm, b_norm) || is_subpath_ci(b_norm, a_norm)
}

#[derive(Debug, Clone)]
pub struct CapabilityGrant {
    pub role: RoleProfile,
    pub workspace_root: PathBuf,
    pub allowed_tools: BTreeSet<String>,
    pub writable_prefixes: Vec<String>, // 均已经 normalize_rel_path 规范化，"*" 表示整沙盒
    pub depth: u8,
    pub max_depth: u8,
}

impl CapabilityGrant {
    pub fn attenuate_for_child(
        &self,
        child_role: RoleProfile,
        child_workspace: PathBuf,
        raw_touch_paths: &[String],
    ) -> Result<Self, String> {
        if self.depth >= self.max_depth {
            return Err(format!("max agent tree depth ({}) reached", self.max_depth));
        }
        if matches!(child_role, RoleProfile::SuperAgent) {
            return Err("cannot spawn a child with SuperAgent role".into());
        }
        let mut child_tools = self.allowed_tools.clone();
        child_tools.remove("dispatch_subtasks");
        child_tools.remove("request_human_gate");
        if matches!(child_role, RoleProfile::ExplorerRo) {
            child_tools.remove("edit_file");
            child_tools.remove("write_file");
        }

        let writable_prefixes = match child_role {
            RoleProfile::ExplorerRo => Vec::new(),
            RoleProfile::FixerRw => {
                if self.writable_prefixes.is_empty() || raw_touch_paths.is_empty() {
                    return Err("fixer_rw requires writable parent and non-empty touch_paths".into());
                }
                let mut normalized = Vec::with_capacity(raw_touch_paths.len());
                for tp in raw_touch_paths {
                    let norm = normalize_rel_path(tp)?;
                    if HARD_PROTECTED_PREFIXES.iter().any(|p| is_subpath_ci(&norm, p)) {
                        return Err(format!("touch_path '{norm}' hits protected prefix"));
                    }
                    let allowed_by_parent = self.writable_prefixes.iter().any(|p| {
                        p == "*" || is_subpath_ci(&norm, p)
                    });
                    if !allowed_by_parent {
                        return Err(format!("touch_path '{norm}' exceeds parent grant"));
                    }
                    normalized.push(norm);
                }
                normalized
            }
            RoleProfile::SuperAgent => unreachable!(),
        };

        Ok(Self {
            role: child_role,
            workspace_root: child_workspace
                .canonicalize()
                .map_err(|e| format!("invalid child workspace: {e}"))?,
            allowed_tools: child_tools,
            writable_prefixes,
            depth: self.depth + 1,
            max_depth: self.max_depth,
        })
    }

    /// 写路径校验（需结合 symlink-free 打开策略防止 TOCTOU）
    pub fn check_write_rel_path(&self, raw_rel: &str) -> Result<PathBuf, String> {
        if self.writable_prefixes.is_empty() {
            return Err("workspace is read-only".into());
        }
        let norm = normalize_rel_path(raw_rel)?;
        if HARD_PROTECTED_PREFIXES.iter().any(|p| is_subpath_ci(&norm, p)) {
            return Err(format!("protected metadata write blocked: '{norm}'"));
        }
        let within_lease = self
            .writable_prefixes
            .iter()
            .any(|p| p == "*" || is_subpath_ci(&norm, p));
        if !within_lease {
            return Err(format!("write '{norm}' outside leased touch_paths"));
        }
        let full = self.workspace_root.join(&norm);
        if let Ok(meta) = std::fs::symlink_metadata(&full) {
            if meta.file_type().is_symlink() {
                return Err(format!("symlink write blocked: '{norm}'"));
            }
        }
        Ok(full)
    }
}
```

---

## 五、端到端执行与异常自愈时序

1. **接单与电源防护**：手机端通过现有 Nola 客户端发单；Mac `nola server` 分配 `run_id`（`epoch = 1`），拉起绑定自身生命周期的 `/usr/bin/caffeinate -i` 防系统空闲休眠锁，写入初始事件。
2. **同卷 CoW 克隆与主线编码**：Core 调用 `clonefile(2)` 将主仓库克隆至同卷瞬态沙盒并清理残留 `.git/*.lock`；`SuperAgent` 在沙盒内改码（高噪检索先派同机 `Explorer SubAgent`）。
3. **跨平台预检、密钥扫描与快照打包**：
   - 运行本机快检（如 `cargo check`）；
   - 扫描索引树拦截大小写折叠冲突、父目录大小写分裂、Win32 保留设备名、超 `16 MiB` 未追踪大文件；
   - 运行 `nola-llm` / `nola-tools` 隐私密钥扫描，阻断 `.env` 或硬编码凭据混入快照；
   - 生成只读 `git bundle` 供已签发租约的远端 Worker 下载。
4. **门禁核验与 Barrier 扇出**：`SuperAgent` 提交 `[windows:gui, linux:headless]` 两条 `deterministic_job`；经 `SpawnGatekeeper` 核验后写入 `verify_jobs`，主循环进入 `WAITING_BARRIER`。
5. **分槽热编译、首帧抓屏与心跳续租**：双端 `nola worker` 领单至各自空闲槽位目录，拉取 bundle 并增量编译（每 `15s` `/renew` 续租并监听 `cancel`）；注入 `NOLA_SMOKE_READY_FILE`（未埋点项目支持窗口句柄 + 稳定等待兜底）启动产物，校验窗口尺寸与进程存活后抓屏、执行非单色废图检查并上传至本 `job_id` 制品空间。
6. **Barrier 唤醒、按需升格与人工审批**：
   - **双端全绿**：Barrier 单次唤醒 `SuperAgent`，通过 `InteractionHub` 挂起待审卡片（携带 `run_id`、`epoch`、`oid` 与双端截图附件）；电池模式下待审超 10 分钟可释放 `caffeinate` 锁。
   - **单端失败**：主循环在单次唤醒中拿到报错摘要，优先在 Mac 沙盒盲修一轮并递增 `epoch` 重推；若仍因平台特定问题失败，才向该节点派发锁死 `touch_paths` 与 `max_steps = 12` 的 `Fixer SubAgent`，拉回 `.patch` 经五项二次审计通过后在 Mac 沙盒 `git apply`，再跑最终双端抓屏验收。
7. **幂等落盘或打回重做**：
   - 手机点击 **`APPROVE`**：`InteractionHub` 校验 `client` 令牌与 `(run_id, epoch, oid)` 匹配，SQLite 唯一约束保证仅首次写入生效；Core 原子更新主仓库 `refs/heads/verified/{run_id}`，清理瞬态沙盒与防休眠锁。
   - 手机点击 **`REQUEST_CHANGES`**：携带用户修改意见将 `epoch + 1` 写回 `SuperAgent` 继续迭代，无需重建会话。

---

## 六、工程注意事项与跨平台系统暗坑

- **Windows Session 0 黑屏、黑框遮挡与句柄锁**：Windows `nola worker` 须运行于登录活跃的 Session 1 桌面会话（无物理屏时配合虚拟显示器驱动如 ParsecVDisplay）；派生子进程统一附加 `CREATE_NO_WINDOW` 并纳入 Job Object 统一回收；构建缓存目录需加入杀毒软件排除列表。
- **Linux 无头渲染与中文字体**：无物理桌面节点使用 `xvfb-run` 或无头 Wayland 合成器，预装 `fonts-noto-cjk` 与 `mesa/llvmpipe`，避免中文方块或图形上下文崩溃。
- **macOS APFS 同卷与 Clamshell 合盖**：源仓库与瞬态沙盒父目录须同 `st_dev` 以触发单次 `clonefile(2)`；`caffeinate -i` 无法阻止未插电合盖（Clamshell）睡眠，外宿场景需保持接电或开盖熄屏。
- **三大 OS 换行符、权限位与大小写分裂**：Worker 检出强制设置 `core.autocrlf=false`、`core.eol=lf`（Windows 额外设 `core.filemode=false`、`core.longpaths=true`）；推包前执行 Unicode NFC + 大小写折叠全路径碰撞扫描。
- **存储与临时产物回收**：Core 定时任务（`nola-modules::scheduler`）每日清理超过 7 天的 `bundle`、截图/补丁制品与孤儿沙盒目录。

---

## 七、分阶段实施与真实环境 E2E 验收门槛（DoD）

### 7.1 分阶段落地（不搞“350 行胶水”低估）

1. **Phase 1（Core 门禁与沙盒强化）**：在 `nola-engine` 落地 `normalize_rel_path`、`CapabilityGrant::attenuate_for_child`、`SpawnGatekeeper` 写集冲突与 `WaitMode::All` Barrier 批量唤醒，以及 `nola-tools` 同卷 `clonefile(2)` CoW 沙盒。
2. **Phase 2（`nola server` Worker 协议与 `nola worker` 子命令）**：在 `nola-app` 新增鉴权 Worker HTTP 路由、分槽热缓存构建、`git bundle` 安全分发、心跳续租/取消联动与补丁五项二次审计。
3. **Phase 3（四端审批卡片与真实异构联调）**：将 `(run_id, epoch, oid)` 验收卡片接入现有四端 `InteractionHub` UI，完成 Win11 / Linux 实机联调与文档/契约锁步检查。

### 7.2 真实环境 E2E 验收基线（严禁 Mock 替代）

全部通过真实 `nola` 二进制、真实 SQLite WAL、真实 HTTP/SSE 与真实异构节点验证：

1. **锁屏断网重放 E2E**：客户端发单后断开连接 3 分钟，重连后通过 `runtime-snapshot` + 游标追齐全部阶段事件与双端截图，零丢失。
2. **权限隔离与幂等审批 E2E**：
   - 使用 `worker:win` / `worker:linux` 令牌调用审批接口或写其他 `job_id` 制品返回 `403`；
   - 同一 `(run_id, epoch)` 并发提交两次 `APPROVE` 仅首次生效；提交 `REQUEST_CHANGES` 正确递增 `epoch` 并恢复主循环。
3. **路径穿越、Symlink 补丁与密钥净室 E2E**：
   - `touch_paths` 传入 `src/../.git/hooks` 或 `.GIT/config` 被 `SpawnGatekeeper` / `ToolGuard` 拦截；
   - 远端回传包含 `mode 120000` symlink 或 `.gitattributes` 修改的 `.patch` 在 Mac 侧二次审计阶段直接拒收；
   - `Fixer` 子进程内执行 `env` 不含任何 API Key 或 Worker Token。
4. **取消回收与宿主机洁净度 E2E**：
   - 触发 Barrier 超时或手动取消后，远端 Worker 在一个心跳周期内杀掉编译进程组并归还槽位；
   - 异常中止后瞬态 CoW 沙盒与 `caffeinate` 进程完全清理，Mac 主仓库 `git status` 与分支指针前后完全一致。
