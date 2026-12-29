> 本文适用于 Nola 2.0.0 及后续兼容版本。[接口与数据兼容策略](../../总体设计/VERSION_COMPATIBILITY.md)

# MOD-12：Memory / DataSource / Automation

简体中文 · [English](README.en.md)

召回按 owner 和当前会话绑定过滤记录。数据源快照保留来源及新鲜度。自动化的一次触发绑定定义修订和执行实例；准备失败、已准入及结果待核对分别持久化。

状态：现行模块职责；2026-11-08 核对当前实现入口及依赖。规范要求、静态接线与历史运行证据分别说明，不将未复测路径标记为通过。

## 设计、输入输出与生命周期

2026-10-16 细化：自动化保留原 execution_spec 及提交摘要；claimed/preparing 与 admitted 分界明确。绑定前确定未准入异常必须持久 launch_failed；准入未知先按原 invocation 对账，不因失联重跑。详见[根因边界](../../总体设计/执行权限与证据边界_20261016.md)。

- Memory：Core 决定写入语义，Store 保存 provenance、scope、revision；Host 不私自维护长期记忆。
- DataSource：Host connector 返回读取证据与 freshness；Application 提交 snapshot；缺权限/过期/空结果不同。
- Automation：持久触发事实经相同 Application admission 创建 Run，复用授权/执行/回执链，不自建 agent loop。
- 画像归类由 Core 决定：`memory list` 的每条记录带 `profile_section`（`long_term`、`user_preferences` 或空）。写入方各用自己的 namespace，客户端不得按 namespace 过滤；会被召回的全局记忆，用户必须能看到、修改和删除。编辑器保存时，未改动的记录原样写回。
- 自动化定义由 Agent 与各端共用：`automation definition list` 每条附带解析后的 `view`（频率、时间、时区、一次性时间）。Android 据此接管没有 `execution_spec` 的定义并在本机排程。
- 输入必须包含所属用户/会话/设备与来源；原始敏感数据只按明确策略保存，不自动进入全部会话。
- 验证：关闭记忆、撤权、过期数据、重复调度、后台取消、断网重试，均使用同一 typed failure/等待契约。

## 对象封装与依赖协议

跨模块边界以[架构决策与所有权](../../总体设计/架构决策与所有权.md)及[流程与恢复](../../总体设计/跨模块流程与恢复.md)为准，本文细化本模块职责。

Memory、DataSource、Automation 为不同业务对象；不能用通用 JSON 对象混合写入规则。
所有跨边界输入输出遵循[公共信封与错误契约](../../模块契约.md)。对象命名为设计职责，不要求新增同名类型或 crate。
模块不得暴露可变内部状态；写入必须由其权威所有者处理。具体接口复用已有类型，缺少类型化边界列入整改，不用别名或额外包装宣称解耦完成。

## 当前实现入口与范围（2026-11-08）

| 源码 | 具体职责 |
| --- | --- |
| [memory.rs](../../../../crates/nola-modules/src/memory.rs) | 语义记忆命令及当前 recall 查询结构 |
| [data_source.rs](../../../../crates/nola-modules/src/data_sources.rs) | 数据源记录、快照与读取用例 |
| [automation_execution.rs](../../../../crates/nola-modules/src/automations_messaging.rs) | 发生实例、定义 revision 与实际执行绑定 |

AutomationDefinition 已有 typed execution_spec（agent/user_task）；MemoryRecord.owner、RecallQuery.binding 与 Store owner 过滤/去重已接线，移动端 profile 搜索复用 Recall。原生 workspace/turn 选择界面与真实并发模型验收不由这些接口自动推定。 逐模块差距与证据边界见[源码核对](../../总体设计/ARCHITECTURE_SOURCE_AUDIT_20261108.md)。

## 相关设计

- [MEMORY_EXECUTION_POLICY_CONTRACT](MEMORY_EXECUTION_POLICY_CONTRACT.md)
- [MEMORY_SCOPE_V2](MEMORY_SCOPE_V2.md)
- [MEMORY_RECALL_ARCHITECTURE](MEMORY_RECALL_ARCHITECTURE.md)
- [CODE_MEMORY_NATIVE_ARCHITECTURE](CODE_MEMORY_NATIVE_ARCHITECTURE.md)
- [AUTOMATION_CROSS_PLATFORM_CONTRACT](AUTOMATION_CROSS_PLATFORM_CONTRACT.md)
- [data-source-centered-architecture](data-source-centered-architecture.md)
- [BACKGROUND_DATA](BACKGROUND_DATA.md)

## 当前差距与验收

已公开的验收环境、执行方式和限制见[验收范围](../../../quality/VALIDATION_SCOPE.md)。
上述验证条目是验收要求；是否已经执行、使用的代码版本和证据必须另行记录。性能指标遵循[测量契约](../15-观测与验收/MEASUREMENT.md)，未测量项不得填写推测值。

## 原生个人记忆的数据库归属

嵌入式客户端通过当前会话所属的 `NolaCoreApplication` 句柄调用 `nola_core_application_intelligence_ingest`、`recall`、`snapshot`、`clear`（后三者使用相同前缀）。调用期间，宿主持有该句柄。打开另一个库不会改变已有句柄的读写目标。新库的个人记忆为空，读取快照没有从其他配置导入记忆的副作用，清除也仅作用于指定库。

这些入口是 ABI 1 的增量接口。原有无句柄入口在单库进程中使用唯一的库，在独立模式中沿用个人配置文件。多个库同时打开时，无句柄读取和写入返回现有错误信封，清除返回 false。旧的独立配置文件及现有数据库内容均保留；已存在的记忆是否应删除由用户决定。
