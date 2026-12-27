# RFC-001：Nola Core 异构多端协同与编译验收运行时设计方案

- **状态**：Draft（Core 收敛修订版）
- **基线兼容**：Nola 2.0.0（8-crate Rust 工作区，单一二进制 `nola`，SQLite `user_version = 2`）
- **目标拓扑**：移动端/Web 客户端（iOS / Android / Web） → Mac 主控宿主机（`nola server` + Rust Core `SuperAgent`） → Windows 11 / Linux 实机验证节点（`nola worker`）
- **核心原则**：**Single Source of Truth in Rust Core**。不引入平行 Python 调度器、独立 `nats-server`、无鉴权 `git daemon` 或第二套状态机/前端；全部状态机、派生门禁、Barrier 汇聚、权限衰减、审批门控与远端 Worker 协议统一收敛进 `nola-engine`、`nola-tools`、`nola-store` 与 `nola-app`，复用现有 `nola server`、Tailscale HTTPS 私网与四端客户端。

---

## 当前实现与升级说明

下文描述目标架构。当前主控通过 `verify_work` 和 Web 验收面板共同操作 Rust Core 中的同一批运行、任务、产物和审批记录。会话的 `background_tasks` 展示当前轮任务。客户端无需另外维护任务状态。

[主 Bot 调度与执行边界](design/shared/BOT_WORKER_DELEGATION.md) 记录当前可用的执行者、参数示例和[完整回执路径](design/shared/figures/bot-worker-delegation.svg)。

- `nodes` 返回在线设备、主机可用 Bot 和执行设备明确共享的 Bot。主 Bot 在每一项的 `assignment` 中选择 `bot`、临时 `role`、设备 `node_bot` 或单纯固定设备的 `node`。未固定时按能力领取。设备 Bot 必须绑定发布该 Bot 的配对。
- Worker 心跳与领取都支持 `assignment_protocol=1`、租约协议为 2 时，才能领取新身份任务。启动节点时可为 `--model-source worker` 添加可重复的 `--share-bot <ID>`，只发布指定的本机 Bot。旧版检查继续可用。任务投影可返回 `assignment`、`claimed_by_node_id` 与 `model_source`，分别记录委派意图、接单设备和模型来源。
- 设备端默认不共享 Bot。macOS 和 Windows 可在「连接 → 协作任务配对 → 接收协作任务」核对配对信息后选择「共享本机 Bot」。要求设备使用自己的模型配置并接受模型任务。共享以机主核对过的版本为准，仅重启服务不会自动批准变更。退出时按当前 `heartbeat_id` 撤销目录，异常掉线由心跳过期处理。
- 主控使用 `dispatch` 下发一组只读任务，使用 `status` 或 `wait` 获取结果。一次等待超时会返回当前进度。显式 `cancel` 撤销整轮任务，取消正在协调的内置会话轮次也会请求停止该轮持有的批次，包括命令检查。运行记录绑定会话及工作区。
- 仅有 `assignment` 和只读 `goal`、未指定文件时，可直接发送任务文本和角色职责，不打包仓库。混合批次中该任务也不能凭自己的租约下载快照。命令、需要文件的任务和普通未指定身份的检查会把 **Git 快照及可达历史** 传给授权节点。仅向可信节点发送适合共享的仓库。文件名预检不检查历史中的敏感内容。主仓库有未提交改动时拒绝打包，单独提供的隔离沙盒可通过临时索引打包未提交改动。
- 只读检查失败后，主控可使用 `repair` 提供失败任务 ID、允许修改的已有文件，以及修复目标或明确的命令。Worker 可用模型生成补丁，也可执行指定命令并提取补丁。用户在 Web 端确认应用后，Core 校验补丁、更新专用沙盒、重新打包并复跑上一轮检查。经协商的会话模型任务可通过 `ask_coordinator` 澄清原有目标，最多三次。其他通用工具、节点自主派发和自动抓屏均未开放。
- 仅在当前轮包含确定性验证、全部只读检查成功、退出码均为零并进入 `AWAITING_APPROVAL` 后接受批准。打回后需要重新派发。批准绑定当前轮和快照 OID，创建 `refs/heads/verified/{run_id}`。重复决策返回 HTTP 409。
- macOS Worker 使用 Seatbelt，Linux Worker 依赖 Bubblewrap。构建进程没有网络权限，每个任务使用独立临时检出目录，构建工具及依赖需要在允许读取的路径中可用。Windows 原生 Worker 默认仅领取模型任务，命令执行需要下文的 Windows 沙盒。Windows Web 客户端仍可管理其他平台的节点。
- 升级时先更新主控，再更新所有 Worker。Worker 拉取时发送 `lease_protocol: 2`，后续续租、上传和完成请求原样回传本次领取的 `lease_id`。旧客户端可首次领取排队任务，过期任务仅允许协议 2 节点接管。旧 Worker 没有新版本的执行隔离，升级完成前应暂停派发。无需迁移 SQLite 数据。

### 部署协作节点

1. 在主节点 Web 端的「设备协作」中选择「配对新节点」，选择目标系统、能力和模型来源。可在目标机器调整并发数。点击「生成配对码」。每个主节点同时保留一个未兑换的八位数字码，五分钟内有效。生成新码会替换旧码。首次绑定应在有效期内完成，保留开头的零。请勿分享配对码。
2. 在目标机器选择以下一种启动方式。确认主节点地址和模型来源后启用。更换模型来源时，先卸载本地配置，在主节点撤销配对，然后重新生成配对信息。
3. 在主节点检查节点是否在线。节点心跳上报任务范围、模型来源和并发槽位。主节点派发前检查任务范围，Worker 领取和执行时再次校验。

| 启动方式 | 操作 |
| --- | --- |
| 前台 CLI | 复制主节点生成的 `nola worker --pair IP:PORT --model-source host` 命令（实际来源以选择为准），在终端按提示输入八位数字。退出进程即停止接单。 |
| 桌面 | 在 macOS 或 Windows 的「连接 → 协作任务配对」中打开「接收协作任务」，填写主节点显示的 IP 地址和端口以及八位配对码，核对后启用。macOS 使用用户 LaunchAgent，Windows 使用当前用户的登录启动项。关闭开关保留配对。 |
| 后台服务 | 将生成命令开头的 `nola worker` 改为 `nola worker install`，保留其余参数。安装后执行 `nola worker start`。固定安装路径，避免移动服务引用的可执行文件。 |

macOS 使用当前图形登录会话的 launchd，Linux 需要可用的 `systemd --user`。Windows 原生服务需要在管理员终端使用 `nola worker install --account 'DOMAIN\username' …`，使用具备服务登录权限的当前账户，按提示输入密码。普通用户可用 Windows 桌面登录启动。

- `--tasks models` 仅允许模型任务，`--tasks commands` 仅允许命令，`--tasks all` 允许两者。Windows 默认 `models`，启用命令时只支持一个并发槽位。并发数 `--slots` 范围为 1 到 32，限制同时执行的任务数量，不限制 CPU 或内存。
- `--model-source worker` 使用节点自身配置，后台服务可用 `--config` 指定绝对路径。其余来源使用主节点授权。服务配置保存在当前 Nola 主目录下的 `.nola/worker-service/profile.vault`。桌面应用的运行目录可能与终端不同。
- `nola worker status` 查看安装、启用、运行及近期心跳状态。`nola worker stop` 停用并保留配置，`nola worker start` 重新启用。`nola worker uninstall` 停止并移除本地服务和配置。退役时还需在主节点撤销配对。使用创建配置的同一账户和运行目录进行管理。

### 八位码与证书绑定

新控制端通过受保护的 `POST /api/verify/tokens` 请求 `pairing_method: "code_v1"`，返回八位配对码和主机信息。未兑换的令牌仅在主节点内存中暂存。控制端复制的 CLI 命令不含令牌或配对码。新控制端需要同步升级主节点和 Worker。旧的已配对节点保留原有身份。

Worker 使用主节点显示的数字 IP 和端口，IPv6 使用 `[地址]:端口`。引导请求只向 `/api/workers/code/start` 发送 SPAKE2 客户端公开消息。首次传输尚未确认主节点证书，禁用代理和重定向。用 SPAKE2 共享密钥验证并解密 AES-GCM 响应，取得主节点证书、模型来源和一次性兑换凭据。安装时通过固定证书的 TLS 通道请求 `/api/workers/code/claim`，原子消费邀请，领取设备令牌。每个邀请最多发起五次交换，桌面预览和确认各占一次。过期、额度耗尽、主节点重启或已兑换时重新生成。停止设备后仍应在主节点撤销不再使用的配对。

### Windows 命令隔离

Windows 原生打包脚本依据 `apps/windows/native-lock.json` 固定 [Anthropic sandbox-runtime](https://github.com/anthropics/sandbox-runtime/tree/47408b1994099a3c42dbb849e95d225dbfabaf2b/vendor/srt-win-src) 版本，校验归档 SHA-256 后用上游锁文件构建 `srt-win.exe`。独立 CLI 也需要将可信的同版本程序放在 `nola.exe` 旁。只接模型任务无需配置沙盒。

1. 选择专用 Windows 节点。在安装目录的 `bin` 中运行 `.\srt-win.exe install`，由管理员确认创建沙盒账户和 WFP 过滤规则。使用默认关闭回环的配置，不授予整个用户目录访问权。若机器已配置 Claude 的共享沙盒，先检查 `.\srt-win.exe status`，避免修改其他应用的现有设置。
2. 桌面端选择命令权限，或在生成的 CLI 命令后追加 `--tasks commands --slots 1`。启动前和每个命令执行前检查独立账户、授权状态和实际网络探测。检查失败会拒绝执行。命令通过 `srt-win exec` 以受限令牌运行，授权临时检出目录读取和任务工作目录写入。修复任务只为审核后的目标文件追加写权限。正常退出后撤销本次 ACL，并仅清理本次写入根目录的授权。
3. [上游已知限制](https://github.com/anthropics/sandbox-runtime/blob/47408b1994099a3c42dbb849e95d225dbfabaf2b/README.md#known-limitations) 包括系统服务代发和网络过滤覆盖不完整。Nola 拒绝报告残留风险或可连通路径的探测结果，常规联网机器可能无法通过。不要把该机制当成完全断网的虚拟机。不满足条件时可以明确选择仅模型任务。卸载 Worker 不会移除机器级共享账户或过滤规则。

### 进程与权限

- 常驻 Supervisor 持有节点令牌，负责心跳、拉取、续租、准备快照、上传和完成任务。每个槽位同时运行一个任务。可信节点直连使用 `runner_protocol: 3`，其他新配对使用 `runner_protocol: 2`，主控为需要访问主控模型或委托凭据的任务签发一次性票据。缺少票据时任务失败，升级时先部署主控。
- Supervisor 通过匿名管道将任务交给同一 `nola` 二进制启动的一次性 Runner。节点令牌、租约 ID 留在 Supervisor。Runner 只处理当前任务，模型任务直接返回审查结果或补丁，命令任务通过系统沙盒启动工具，工具使用独立 HOME 和清理后的环境。
- Unix 上取消、超时或失去租约会终止执行进程组。Supervisor 异常退出时 Runner 通过管道关闭检测并退出。正常完成后删除临时目录。重启时仅在当前用户拥有且组和其他用户不可写的工作目录下回收带匹配标记且可取得独占锁的遗留目录。可运行 `python3 scripts/real_worker_lifecycle_e2e.py` 验证。
- Supervisor 和 Runner 仍以同一系统用户运行。部署时使用受信任的独立系统账号并限制环境变量。每张委托票据只允许绑定一次 Runner 签名公钥和加密公钥。已受控的 Supervisor 可能替换执行程序，因此委托仅适用于可信设备。

### Worker 模型来源

在主节点本机打开 Web 验收面板，选择目标系统、能力和模型来源，生成配对命令。用复制按钮取得完整命令，在目标设备上于五分钟内首次执行。页面会隐藏令牌和证书内容。配对命令包含节点令牌，注意剪贴板和 Shell 历史记录。CLI 也可通过 `NOLA_WORKER_TOKEN` 提供节点令牌。

跨机器部署时主节点需要监听可达的局域网地址。Nola 沿用 Web 监听地址，首次配对自动分配独立的 Worker TLS 端口，重启后复用。仅监听回环地址时只能在本机测试。防火墙应允许可信设备访问配对命令中的端口。请勿将未加密的 Web 管理端口暴露到公网。

- 默认 `host`。主节点在任务租约下解析已保存 Bot 的指定模型或生效配置的 `llm.default_model`，代为调用模型。主节点下发模型名、协议和输出上限，Worker 使用这份配置和当前租约请求推理，主节点再次核对配置。主节点不下发 API Key、鉴权头或 Vault 内容。每次租约只接受一次受限推理任务，内部可有最多三次澄清和一次最终答复，不能传入自定义提示词或服务地址。
- `worker` 在启动时读取指定文件，省略 `--config` 时依次查找 Nola 主目录下的 `.nola/config.jsonc` 和 `.nola/config.json`。支持 Nola 标准连接、默认模型和 `api_key_env`。本机配置可以连接本地推理服务或远程供应商，选用前确认允许将任务目标和指定文件发送给该模型。启动时独立预检，每次执行模型任务重新读取配置。
- `delegated` 由 Runner 通过独立 TLS 连接领取主节点当前默认模型的长期 API Key，直接调用供应商。需要标准 HTTP 模型协议和 HTTPS 服务地址。本机测试允许数字回环地址。OAuth 刷新令牌、额外鉴权头及其他连接配置均不下发。三种来源均无自动回退。
- `verify_work` 的检查或修复选择 `goal` 和 `touch_paths` 发起模型任务，或选择 `command` 直接运行命令。单独的模型审查不能批准快照。仅发送选中的文本文件，最多 16 个文件、合计 48 KiB。模型修复只接受通过路径审计和试应用的补丁。
- 使用 `python3 scripts/real_worker_model_e2e.py /path/to/model.gguf` 验证来源隔离。需要本机安装 llama-server、Python cryptography 40+、已构建的 nola 和兼容模型。

### 身份、授权和升级

1. 主节点在 Vault 中保存自动生成的自签名服务器证书和私钥。八位码交换返回认证后的公开证书，旧版配对命令通过 `--trust` 提供证书。Worker 的专用客户端使用 TLS 1.3，要求服务器叶证书与配对证书逐字节一致，同时验证证书链、服务名、有效期和握手签名。首次成功连接后，Worker 将证书指纹与令牌摘要关联并写入本机 Vault。证书改变需要重新配对。连接关闭代理和重定向。用户无需配置域名、安装根证书或向模型供应商申请临时密钥。
2. Worker 在自己的 Vault 中生成并保存 Ed25519 身份。首次配对绑定设备公钥，请保护配对码及旧版含令牌的命令。后续启动时主节点用 30 秒内有效的一次性随机挑战校验身份，再发放会话令牌。同一配对只保留最近一次登录的会话，多个独立进程应分别配对。
3. 委托模式的 Worker 登录签名覆盖主节点证书指纹、令牌摘要、模型来源和随机挑战。每个 Runner 生成独立的 Ed25519 签名密钥和 X25519 接收密钥。Supervisor 通过认证会话绑定两个公钥，Runner 在独立的 TLS 连接中提交覆盖任务 ID、票据和接收公钥的签名。主节点校验签名、节点身份、租约、取消状态与当前轮次。票据只能兑换一次。命令任务不领取模型凭据。
4. 在配对面板可撤销指定授权。主节点拒绝后续认证和领取，正在执行的任务在续租失败后停止。已交付的长期 Key 仍由模型供应商认可。设备管理员或受控进程可能复制密钥，怀疑泄露时应向供应商轮换密钥。非可信设备应选择 `host` 或 `worker`。
5. 先升级主节点，再升级 Worker，重新生成配对命令。协议 2 的委托请求将被拒绝，不会退回明文授权。旧令牌可在本机数字回环地址或 HTTPS 下使用 `host` 和 `worker`，不能领取长期密钥。跨设备明文 HTTP 已停用，旧节点请升级并使用新配对命令。旧版单次凭据文件不再读取，用户原文件保持不变。切换模型来源需要重新配对。SQLite 格式保持版本 2。

### 委托凭据在内存中的生命周期

- 主节点使用 RFC 9180 HPKE Base 模式（X25519、HKDF-SHA256、AES-256-GCM）加密 API Key。固定证书的 TLS 连接认证发送方。任务 ID、票据摘要、供应商地址、模型、协议和输出上限作为附加认证数据，Worker 收到的 JSON 只含密文及路由元数据。
- Runner 将一次性接收密钥的种子保存在独立的锁定内存页。读取仓库、构造上下文、等待推理结果时保留密文。在锁页缓冲区内解密后构建请求头，发送前清零模型配置中的 Key。等待结束后仅为检查输出是否包含密钥而短暂再次解密。授权头标记为敏感，其共享缓冲区在最后一次引用释放时清零。锁页失败会终止本次委托。
- 这些措施保护的是 Nola 控制的指定缓冲区。主节点读取配置、请求鉴权、TLS 与 HTTP 库处理期间仍可能存在明文副本。不能防御管理员读取进程内存、恶意替换程序或泄露首次配对命令。模型供应商连接仍依赖系统证书信任链，Nola 的专用证书固定仅用于节点间连接。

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

### 2.3 执行电脑向主智能体提问

此扩展沿用 Nola 2.0.0 的 Worker 认证、租约和任务状态。Worker 在 `POST /api/workers/jobs/pull` 请求中附带 `question_protocol: 1`。仅当主机在该次返回的 `job` 中确认 `question_protocol: 1` 时，执行电脑才可就这份任务提问。旧版任一端省略该字段，或主机没有确认此版本，Worker 均按原流程执行。保留原有 `lease_protocol` 和 `runner_protocol` 的取值和职责。

| 操作 | 协议与约束 |
| --- | --- |
| 首次提问 | 向 `POST /api/workers/jobs/{job_id}/question` 提交非空 `lease_id`、本次提问的 `question_id` 和 `question`。编号由 1 至 64 个 ASCII 字母、数字、下划线或连字符组成，问题正文为 1 至 2048 个 UTF-8 字节。 |
| 获取答复 | 沿用同一任务、租约和问题编号。首次提交丢失回执时用原文和原编号重试，已受理后的轮询可省略正文。返回 `{ "ok": true, "question_id": "q1", "status": "pending" }` 或 `{ "ok": true, "question_id": "q1", "status": "answered", "answer": "…" }`。Worker 核对编号后再采用答复。 |
| 等待与撤销 | 等待期间照常续租并检查取消。取消、租约失效或执行权变更后停止轮询，旧持有人不得读取答复。身份或令牌范围无效时可返回 `401`、`403`。当前租约与问题不匹配时统一返回 `409 stale_lease`。 |
| 调用主机模型 | `POST /api/workers/jobs/{job_id}/model` 只接收 `lease_id` 和原样返回的 `job.model_config`。主机核对任务、租约及模型选择，自行取得凭据并构造输入。Worker 不能提交自定义提示词或端点，模型请求不可自动重放。 |

同一租约最多允许 3 次提问，每次须先取得上一题的答复。答复上限为 4096 个 UTF-8 字节。由执行电脑调用模型的任务通过 `question` 接口提问。由主机调用模型时，主机在该次模型调用中直接处理问答，执行电脑保持续租，无需代发问题。

主机 Core 根据作业找到原会话及其主智能体。Worker 无权提供会话 ID、代替用户答复或审批工具。只有通过 `verify_work` 分派且协商成功的模型任务可能返回 `waiting_for_coordinator: true`。在验收任务的 `jobs[]`、会话运行快照的 `background_tasks[]` 和会话进度的 `task_projection.tasks` 中，该标记表示任务仍在运行，执行电脑正在等待主智能体答复，用户无需操作。缺少标记时沿用原任务状态。

`verify_work` 的 `wait` 在收到问题时立即返回。只将最早一条有效请求放在 `pending_question`，内含主机生成的 `run_id`、`job_id` 和 `question_id`。主智能体用 `action: "answer"`、这三个编号及 `answer` 字段回复，随后继续等待。`batch_finished: true` 表示这一批执行已结束，仍需分别检查每个任务的状态和领取节点。纯模型检查完成时阶段回到 `CODING`，无法据此批准代码。查询和等待为只读操作，答复按外发操作走权限策略。

内置 Agent 在同一会话轮次准备结束时，会在现有执行和步数预算内短暂等候自己发起的任务。等待期间没有额外模型请求。问题或最终回执到达时，Core 提醒主智能体通过工具读取任务，只把服务端生成的标识带入提醒。执行电脑提供的文字始终按不可信的工具结果处理。若缺少用户决策，主智能体可通过 `request_user_input` 向原会话提问。进程退出后可重新查询未到期的任务，系统不会在后台自行启动新的付费会话。

这三处还可返回 `verify_check_number`（整数 1 至 16），标识 Core 自动编号的检查。客户端按语言显示“检查 1”等标题，保留原来的 `subtask_id` 和任务 ID。没有该字段时沿用原始标题。会话进度中的协作任务仅供查看，取消需针对整轮验收操作。

Windows 命令任务要求经验证的 Worker 身份、单槽和心跳中的 `command_sandbox: "srt-win-v1"`。缺少这些条件时，混合任务节点只能接收模型任务。仅请求命令的节点会收到范围错误，请升级执行电脑上的 Nola 并确认沙盒可用后重连。中继传输使用相同约束，详见 [RFC-002](rfc-002-distributed-relay-hybrid-transport.md)。

在 macOS 或 Linux 上，使用已构建的 `target/debug/nola`、`llama-server` 和支持工具调用的本地 GGUF 模型执行以下验证。第二条还需要 `transport/relay/build/nola-relay-node`。脚本在临时目录中运行真实主机、MCP 协调进程和执行节点，检查主智能体重启后能否继续答复，并核对手机任务详情收到的状态。中继场景还会验证被拒绝的模型来源不会留下设备或令牌，并在执行节点等待答复时取消整轮任务。

```sh
python3 scripts/real_worker_questions_e2e.py /path/to/model.gguf
python3 scripts/real_worker_questions_e2e.py --relay /path/to/model.gguf
NOLA_REAL_GOAL_GGUF=/path/to/model.gguf cargo test --locked -p nola-app --test real_runtime_e2e real_coordinator_resumes_worker_question -- --ignored < /dev/null
```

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
