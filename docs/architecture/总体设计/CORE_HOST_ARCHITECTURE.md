> 本文适用于 Nola 2.0.0 及后续兼容版本。[接口与数据兼容策略](VERSION_COMPATIBILITY.md)

# Core、Application 与 Host 边界

简体中文 · [English](CORE_HOST_ARCHITECTURE.en.md)

状态：现行所有权约束；2026-12-07 核对 8-crate 统一架构分层及物理部署。总定义见[软件架构总纲](SOFTWARE_DESIGN.md)。

## 输入输出与唯一写权

Core（`nola-engine` + `nola-types`）持有权威会话状态机（`ConversationRuntime`）、FIFO 交互队列（`InteractionHub`）与确定性执行循环。Application（`nola-app` 的 `daemon` / `runtime_state` / `web_server`）拥有公开用例入口、来源核验、命令幂等、持久控制面与事务协调；Host 执行 I/O 与外部代理进程，不持有第二个公开可变 Core。

Domain/Kernel 定义领域值和纯决策，Application 通过 Store Port 提交。
Store 将 inbox、领域事实、checkpoint、outbox、计量接受与投影游标按同一用例事务提交。
每条命令只提交其相关对象，不要求修改任意配置也重写整份 checkpoint。
Driver/Supervisor 领取已提交工作、处理资源和取消，Host 执行实际请求，回执再由 Application 接受。

## 实现与制品所有权（v2 8-Crate 统一基线）

| 边界 | 当前实现 | 不应沿用的历史描述 |
| --- | --- | --- |
| 领域与归属 | `nola-types`（消息、`ReplyAttribution`、权限与协议契约） | 多个客户端各自拼接字符串或猜测回复来源 |
| 权威运行时 | `nola-engine`（`ConversationRuntime`、FIFO `InteractionHub`、`AgentEngine`） | 旧 `nola_agent_engine` / `nola_kernel` 拆分或客户端并行状态机 |
| 持久存储与凭据 | `nola-store`（SQLite WAL + FTS5 `user_version = 2`、Vault、服务锁） | 薄客户端自己维护第二个业务数据库 |
| 控制面与统一投影 | `nola-app`（`runtime_state.rs`、`daemon/context.rs`、`web_api.rs` 输出 `ConversationSnapshot` v1） | 各端分别维护草稿/权限/运行态真源 |
| 外部代理执行器 | `nola-app/src/execution_backends.rs`（`codex` / `claude_code` / `antigravity` / `opencode` 真 CLI 流式运行与用量查询） | 外部代理回落到 Nola 对话模型或混入 Nola 模型 ID |
| 单一二进制与 FFI | `nola-app` 直接产出 `nola` 二进制与 C ABI / JNI `staticlib`/`cdylib` | 旧 `nola_core` / `nola_mobile_bindings` / `nola_application_bootstrap` |

依赖事实以[生成图](DEPENDENCIES.md)和[模块映射](CURRENT_IMPLEMENTATION_MAP.md)为准。

## 三类事件

| 数据 | 权威与用途 | 客户端行为 |
|---|---|---|
| canonical event / Part patch | Application 已提交的领域事实 | 按 owner、cursor、generation 幂等接受 |
| live progress / provider transport | 尚待接受的临时观察 | 可显示独立 overlay，不能制造正式消息或终态 |
| diagnostic Trace | 可丢弃诊断与追踪 | 不作为补原文、恢复任务或批准权限的来源 |

流式响应先绑定 effect/Attempt，再经 Core 与 Application 形成正式 Part 更新。
可按有界批次提交或发送提交见证 patch；View 不直接拼 provider 原文写回 Store。
订阅重连先补已提交游标，缺口不能以 Trace 猜测填充。

## Checkpoint 与恢复

checkpoint 保存当前恢复所需状态、来源引用、待办 effect、已接受水位及冻结配置。
正文可引用 canonical 内容块；恢复不能依赖 UI 缓冲或旧日志。
schema、Store、Service 与 ABI 版本各有代码中的唯一声明；本设计不维护一份容易失真的“当前数字”。
当前版本不兼容时显式拒绝，不能填默认权限或静默切换配置。

checkpoint 与相关业务事实由 Application 事务提交，不由 Host 的独立文件 effect 代替。
导出文件是已提交事实的派生材料，拥有 source revision/digest 和可重试导出意图。
恢复先发现持久未封存工作，再按原 Run binding 重建可用执行器；进程内 registry 是缓存。
新 worker 通过 fencing 接管，旧 worker 迟到结果按来源核对；租约过期不证明外部副作用结束。

## 配置与目录

会话配置可在 Run 进行中编辑，影响后续准入；活动 Run 保留冻结 invocation。
新目录版本不替换已派发调用的 schema。模型可发现新工具，但须经显式目录激活与请求边界生成新快照。
紧急撤销或平台不可用仍须在后续派发/访问时阻断，不能以快照冻结为由继续越权。
同一会话 Run 的绑定不根据窗口选中、模型显示名或当前全局默认重新解析。

## 权限、取消与完成

Core 决定应用策略，Application 保存等待/选择与来源，Host 返回 OS 和资源事实。
OS 拒绝不伪装用户 Deny，关闭窗口不伪装批准，恢复不重复申请同一已解决的决定。
本地取消信号可立即中止传输，但持久 Interrupt 必须先于其取消终态接受。
可确认停止与结果未知分别记录；不能要求所有外部效果可证实消失才允许封存带限制的结果。
无更多工具调用、finish_reason=stop 或 HTTP 200 均不单独证明任务完成；按 Core 结果/证据契约封存。

## 本地与远端

本地多进程和移动嵌入使用同一 Application 用例语义，不强制同一个二进制结构。
远端执行方的 authority 由准入 binding 固定；本地副本仅接受已认证来源的投影和计量。
同步不转移执行权或平台权限。authority 迁移须显式核对未完成工作并 fencing 原 owner。
不得按更新时间在本地 checkpoint 和远端镜像之间切换执行来源。

验收覆盖纯 Core、事务故障点、Host 实际效果、远端重连、客户端真实操作。
旧版二层分层与 Trace/原始 Core ABI 叙述保存在历史快照（本地工作记录，不随仓库分发）。
