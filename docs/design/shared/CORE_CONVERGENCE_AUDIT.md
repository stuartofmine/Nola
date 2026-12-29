# 会话状态与 Core 收敛审计

本次沿一次用户操作从客户端、命令分发、SQLite 提交、运行时发布一直查到重新打开会话。覆盖原生命令、HTTP、CLI/TUI 和嵌入式设备回合。命令数量是本次检查时的快照，不能等同于逐条做过故障注入。

## iPhone 上的跨会话提示

1. 会话 A 自动保存草稿，客户端先把写入意图记入本地日志。旧路径中，Core 更新控制状态和登记命令回执分开进行。进程中断可能让写入成功却查不到回执。另有一条独立路径，Core 已明确拒绝请求，但移动端不接受附带 `error_detail` 的拒绝回执，误判为结果未知。
2. 未确定的请求会保留在日志里。命令归属识别不全、恢复时阻塞其他会话、晚到的草稿或审批错误写入当前页面，都可能让 B 看到 A 的提示。关掉提示只影响显示，下次写入仍可能遇到同一条记录。单凭提示无法确认用户设备走了哪条路径。
3. 现在 `daemon.rs::control_receipt` 通过 `runtime_state.rs::patch_control_with_commit` 一起提交控制状态、版本与回执。相同请求先校验客户端和负载摘要，恢复时返回当前快照，避免重放旧草稿覆盖新编辑。回执不重复存储草稿正文。
4. iOS 和 Android 校验拒绝回执的主字段与诊断字段是否一致。缺失证据或内容矛盾时仍保留不确定状态。iOS 新意图只查询旧回执，不代替用户重放另一项操作。需要原会话消费的恢复决定由原会话处理。
5. iOS 的提示绑定会话与当次错误。迟到的异步结果不能替其他会话报错，旧关闭操作不能关掉另一条提示。关闭不表示请求成功，也不删除尚无证据的写入。新提示使用九种语言，编号保留在内部。

## 分发与归属

唯一命令清单位于 [command_contract.json](../../../crates/nola-app/src/daemon/command_contract.json)。Rust 直接嵌入清单，Apple 和 Android 使用生成文件。清单决定传输顺序、日志与归属，权限判断仍由 Core 对实际资源执行。

| 分类 | 数量 | 核对重点 |
| --- | ---: | --- |
| 顶层观察类 | 134 | 包括有条件转写入的命令。携带租约的 observe_automation_worker 会更改状态 |
| 顶层写入类 | 116 | 包含移动端委托配置捕获、工具集、自定义工具、通知和恢复操作 |
| 混合入口 | 13 | 共 101 条嵌套观察路径，含别名。conversation_plan 即使名为 get，携带待办或计划写入字段时仍按写入处理 |
| 归属映射 | 71 | 与前三行重叠。含 7 项仅供已有日志辨认的名称，不注册新的执行入口 |

未知操作默认走写入顺序。无法可靠解析归属时保留保守的串行处理。专家通道区分操作与 peer_task_action 的子动作，自动化还要解析 definition 和 run 的下一层。不能仅凭名称前缀判断副作用。

新增命令时先核对处理器是否写库、领租约或触发执行，再改清单，运行 `python3 scripts/generate_command_contract.py`。统一测试入口会执行 `--check`，核对顶层分发字面量、分类交集、日志保留项和生成文件。生成器无法推断处理器内部新加的副作用，也无法证明每种嵌套负载都已覆盖。

## 各条路径的权威来源

| 路径 | 发现的问题与处理 | 仍留在客户端的职责 |
| --- | --- | --- |
| iOS、macOS、Android 原生命令 | 原有多份读写表对租约、委托、专家子动作等判断不同。现在共用 Core 清单及字段路径 | Swift 和 Kotlin 解析各自的信封，管理本地传输与恢复文件 |
| Web、Windows、原生配置 | 先写配置再同步控制状态会留下部分成功。runtime_state 统一校验配置版本、模型、权限、置顶和关联设置，失败整笔回滚，提交后发布 | Web 和 Windows 共用 HTTP 接口。端上保留选择器和展示缓存 |
| 手动标题与自动标题 | 原生改名分开写来源、版本与会话，Web 手动标题缺来源。统一事务保留手动来源，拒绝过期修改与首次消息覆盖，区分标题版本与配置版本 | 端上提交改名意图，接收新版本 |
| 权限与审批 | 读取旧设置可能恢复已撤销的授权。继承默认权限时同步清理相关镜像，设备请求交付时复核权限 | 端上展示审批和关闭交互，平台系统权限仍由操作系统授予 |
| Web、daemon、TUI 计划 | 分散写入模式、待办与计划内容可能导致版本脱节。nola-engine 的 PlanChange 承担版本检查和写入，runtime_state 发布结果 | 编辑内容、快捷键和渲染 |
| 设备回合 | 进程级活动记录可能让不同数据库中同名会话互相阻塞。run_journal 在所属数据库事务内检查删除标记、重复运行和忙状态，登记用户消息及执行身份 | 设备执行平台能力并回传运行与尝试标识 |
| 重试、取消与错误 | 部分桥接丢弃重置信号，正文和思考可能跨重试拼接。模型桥清空旧工具参数，设备桥传递重置，当前步骤在 Core 同步清理两条文本流，保留已完成工具 | 端上按快照更新显示，控制动画及滚动 |
| 嵌入式执行与 CLI | 嵌入式失败路径可能落空正文，CLI JSONL 重复累计流内容。现在从运行时结算结果取得正文、思考与工具记录 | CLI 保留输出协议，TUI 保留终端排版。外部执行器身份仍由原执行路径提供 |
| 置顶与归档 | 归档只存在手机本地，桌面和 Web 看不到，也不能归档。手机上对自动归档的会话点“取消归档”实际会再归档一次。规则收进 `ConversationShelf`，各端读写同一份，手机旧记录迁移一次 | 端上决定怎样分区、折叠和显示 |
| 新会话默认模型 | Android 存在本机，专家和 Bot 按 Core 里的另一个值运行。现在 API 模型的默认值写入 `chat.default_model` | 配对电脑和本机模型文件没有 Core 配置，仍由 Android 保存 |
| 新会话默认权限 | Android 的“权限与数据”改 Core，新会话却读本机旧值。iOS 新会话始终显示“工作区自主”。现在都读 Core。Android 旧值是“全部允许”时不迁移，避免扩大到专家和自动化 | 草稿里的选择只属于这个草稿 |
| 列表顺序 | Bot、专家、数据源、自动化、消息渠道、技能和插件按更新时间排列，改一项或拨一下开关，那一行就跳到最前，同一毫秒写入的初始专家顺序不定。`nola-store` 现在按创建先后列出，新的在前，内置技能固定在最后 | 端上可以按名称或下次运行时间另排 |
| 外部智能体默认项 | Mac、Web 各存一份，互相看不到。现在由 `assistant_defaults` 保存 | 端上保留选择器 |

## 复查入口

| 要核实的行为 | 代码位置 | 失败时应检查的证据 |
| --- | --- | --- |
| 不确定结果、拒绝、重放 | [命令回执](../../../crates/nola-app/src/daemon.rs) · [iOS 恢复](../../../apps/ios/Services/IOSApplicationRuntime.swift) · [Android 校验](../../../apps/android/app/src/main/java/com/nola/data/local/ApplicationReceiptValidation.kt) | 先区分已提交、冲突、明确拒绝和缺失回执。核对客户端、请求编号、命令摘要与所属会话，勿在日志输出草稿 |
| 何时需要串行 | [Rust 解析](../../../crates/nola-app/src/daemon/command_contract.rs) · [Apple 解析](../../../shared/apple/Protocol/AppleCommandRouting.swift) · [Android 解析](../../../apps/android/app/src/main/java/com/nola/data/local/ApplicationCommandEffect.kt) | 在同一信封中检查操作层级和有写入含义的附加字段，核对生成的观察路径 |
| 页面关闭后再出现提示 | [草稿状态](../../../apps/ios/UI/Chat/ConversationComposerDraftStore.swift) · [审批会话](../../../apps/ios/Services/Chat/IOSHostPermissionSession.swift) · [页面](../../../apps/ios/UI/ChatView.swift) | 区分旧错误重复发布与新操作再次失败。比较发起时的会话、当前会话和提示实例 |
| 权限、模型和计划读回 | [运行状态](../../../crates/nola-app/src/runtime_state.rs) · [计划](../../../crates/nola-engine/src/planning.rs) · [Web 结果校验](../../../apps/web/frontend/src/lib/conversationConfigurationCommit.ts) | 对比事务前后的持久化记录、版本、运行时快照及重开后的值。冲突不能发布半次更新 |
| 重试后重复或取消后丢内容 | [设备回合](../../../crates/nola-app/src/daemon/run_journal.rs) · [流记录](../../../crates/nola-app/src/daemon/live_journal.rs) · [嵌入式执行](../../../crates/nola-app/src/core_agent_turn.rs) · [CLI](../../../crates/nola-app/src/cli/run_turn.rs) | 对照运行标识、尝试序号和内容代次。重置只撤回本次生成的片段，取消后重开仍应看到已收到的有效部分 |

## GPT 实际操作与边界

使用 OpenAI Responses 接口和独立数据库，在 Web、iOS 模拟器、Android 模拟器、macOS 工作区和终端录制真实对话。普通切换会话没有复现跨会话提示。尚未在操作提交后、收到回执前精确中断进程，因此不能从这些画面判断丢回执时的完整行为。

- iOS 在翻阅历史后再提问，画面曾停在上一个回答。时间线现在只观察顶部行，发送时按当前会话定位到末尾。录屏中第二轮能跟随新内容，主动停止后保留已显示的正文。
- 在生成中直接终止应用，曾出现重新打开后只剩用户问题的情况。嵌入式 Core 用同一事务登记用户消息和本轮归属，正常结束时随回复一起清除登记。重新打开数据库时，[恢复逻辑](../../../crates/nola-app/src/daemon/host_run.rs) 只处理已退出的进程，核对会话、回合和消息后恢复已提交的片段，不重新调用模型或工具。先前版本没有登记的回合不做猜测性补写。iOS 27 模拟器使用项目默认的 Release Core 重新录制，重启没有自动发出模型请求。
- 仅恢复画面时，故事显示到第 4 段，但追问发现 GPT 只能读到前三个字母。引擎现在把回合 ID 随上下文持久化，在恢复事务内核对 ID，仅补齐与已保存前缀相符的正文和思考，保留工具调用配对。再次录制时，直接终止后重启，只问“请用一句话概括故事”，GPT 提到了 Mara、Jonah 与熄灭的灯塔。
- Android 录屏覆盖草稿、重新打开和追问，录制时间早于中断恢复改动。未验证 Windows 原生壳和物理手机。

## 现有验证入口与边界

以下为仓库已有场景说明，未作为本轮 GPT 画面证据。

- [Rust 真实环境测试](../../../crates/nola-app/tests/real_runtime_e2e.rs) 中的 real_control_receipt_recovery_across_restart_e2e 使用临时 SQLite 库关库重开，覆盖重复请求、客户端不匹配、版本冲突、回滚、租约、计划、改名和权限继承。real_device_turn_ownership_and_stream_retry_e2e 验证同名会话跨库隔离、陈旧尝试、重试与取消。real_embedded_approval_scope_and_cancellation 重新打开数据库核对取消前的正文和思考。
- [iOS 真实场景](../../../tests/apple/ios/IOSRealHostComplexScenarioTests.swift) 在 testDirectApprovalScope 中保留一条真实请求的待确认日志，检查另一个会话可继续写入、原会话恢复、明确拒绝、按归属关闭和浅深色提示。该场景构造丢回执后的状态，没有在真实用户设备上强杀进程。
- `./scripts/run_real_e2e_suite.sh` 串联 Rust、Chrome 桌面及手机视口、macOS Test、iOS 模拟器和 Android JVM 实际 Host 流程。Android 本机 JNI 执行、Windows 桌面壳及 iPhone 真机仍需分别验证。保留数据库格式和现有协议。
- 本次确认原子回执的范围是 conversation_control_patch。通用命令仍有业务写入与登记回执分离的路径。特别是涉及外部副作用的命令，进程中断后必须先核验交付证据，不能通过自动重发来消除提示。
- 草稿本地仓库仍承担文件锁、版本比较和删除标记。只输出字符串的模型接口无法撤回已交给调用方的字符串。回合结束日志、跨进程并发以及无归属命令的恢复仍是后续故障注入重点。
