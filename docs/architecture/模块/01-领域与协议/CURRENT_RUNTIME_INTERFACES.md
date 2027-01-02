# 当前 Core 与 Host 接口

基础字段记录：2026-10-28。2026-11-08 重新核对总体接口索引、制品及模块所有权；下方专项字段仍保留其原核对范围，未重新执行每个 handler 的动态验收。本页描述已有接口，不引入新服务或新协议；不构成所有平台全部验收通过的声明。

协议或存储格式不匹配必须明确拒绝；保留原始数据。首发前开发格式不迁移；后续已发布格式的升级遵循[版本兼容政策](../../总体设计/VERSION_COMPATIBILITY.md)。A2UI 固定 v0.9.1；HTTP 路径中的 v2、SubmissionFrontier 的 protocol_version=1 与 A2UI 版本属于不同协议域，不得混用。

## CLI 启动与模型目录事务

CLI 对话、init、wiki、Web 和 server 从有效文件读取模型目录。Host 先验证来源、路由与凭据，再通过顶层 `model` 命令中的 `apply_file_catalog` 一次性提交连接、模型及默认选择。目录出错时可继续使用之前可用的默认模型；文件语法错误阻止启动。该嵌套命令没有增加新的 HTTP 路径或顶层 wire tag。[启动入口](../../../../crates/nola-app/src/config.rs) · [命令定义](../../../../crates/nola-llm/src/lib.rs) · [Application 事务](../../../../crates/nola-engine/src/catalog.rs)

## 当前实现导航（2026-11-08）

- [接口源码索引](INTERFACE_CATALOG.md)已按当前字面量路由及 command metadata 重新提取；不能把先前 235 个 tag 的记录当成当前全部命令。
- Service 的 `ProtocolFailure` 当前是 code/message/recoverable/details?；receipt outcome 只有 accepted/committed/rejected/conflict。传输不可用/提交未确认不是新的持久 receipt tag。
- 最终 Application C ABI 在 nola_mobile_bindings；nola_core 是 rlib facade 与纯辅助 ABI 实现之一。具体 schema/ABI/Service 版本取各自源码，不跨域比较数字。
- 已发现的记忆 owner、bootstrap 历史配置恢复与声明耦合差距见[源码核对](../../总体设计/ARCHITECTURE_SOURCE_AUDIT_20261108.md)，不能因 DTO 已存在就标记业务闭环完成。

## 权威与调用边界

| 层 | 当前职责 | 输入与结果 |
| --- | --- | --- |
| Core/Application | 准入、恢复、权限、Goal/Task 状态与动作裁决 | 类型化命令，原身份及版本；返回已提交回执或明确错误 |
| Store | 原子保存 checkpoint、witness、事件、outbox、投影及复制记录 | CAS 与不可变摘要校验；不把镜像变为源执行权 |
| Host/driver | 执行已 claim 的模型/工具，续租、采集平台确认、报告执行事实 | worker/generation、effect/attempt/token 与原 Run 绑定 |
| Renderer | 消费 Core/A2UI/journal 投影并提交用户操作 | 本地保留草稿、IME、焦点、滚动和动画；不另建权限或任务状态机 |

Apple 复用 Shared 协议与 SwiftUI 渲染；Android 使用现有 JNI，Web 使用 Rust Host HTTP/journal。A2UI 接入不新增 UniFFI 或浏览器 WASM Runtime。

## 源提交前置条件

> 2026-12-30 起客户端直接发送消息，不再读取此前置条件，也不冻结配置版本、父消息或模型。Host 在消息到达时使用会话自己的模型与历史；替换旧消息由 `replacement.latest_run_id` 校验。接口仅为旧版手机保留。

`POST /api/mobile/chat/agent/v2/submission-frontier`：Bearer 配对鉴权，使用现有移动加密 JSON 信封。请求为 `SubmissionFrontierRequest`：

| 字段 | 约束 |
| --- | --- |
| expected_host_id、client_id、conversation_id | 非空、无首尾空白/控制字符，至多512字节；Host必须匹配 |
| expected_run_id、assistant_message_id | 可空，但必须同时提供或同时缺省；已有历史时提供原准入 owner |

成功HTTP 200的解密载荷为 `{source_host_id, result}`；result为 `SubmissionFrontier`，包含 `protocol_version=1`、源Host/client/conversation、可空 `configuration_revision` 与 `parent_message_id`。未认证401、请求格式错误422、无法确认源前置条件409（`admission_frontier_unavailable`）。

不存在会话可返回空配置/父消息；已显式选模但从未有消息或Run的本地User会话允许读取初始配置版本，即使已有ConfigurationChanged检查点。是否有执行历史由包含隐藏消息及已封存Run的存在性查询决定，不能按checkpoint是否存在推断。已有历史不允许无owner读取执行前置条件。

客户端核对源身份与当前显示父消息，把返回值冻结为后续提交的 `expected_configuration_revision`、`expected_parent_message_id`，纳入原提交摘要。绑定后的重试沿用原值，不重新读取后伪装成同一提交。父消息不一致时保留草稿并重新加载历史。显示用的后继消息ID不能替代原Run的assistant根身份。

## 会话执行模型选择

`POST /api/mobile/chat/agent/v2/execution-selection`：同上鉴权与加密信封；请求严格拒绝未知字段。

```json
{
  "expected_host_id": "host-id",
  "conversation_id": "conversation-id",
  "action": {
    "type": "select",
    "expected_revision": 2,
    "selection": {"kind": "model", "profile_id": "profile-id", "profile_revision": 3}
  }
}
```

- action为 `read`、`select` 或 `create`。select携带配置CAS版本；create携带title与selection，复用Core原子创建/初始配置提交。
- selection为 `{kind:inherit}` 或 `{kind:model,profile_id,profile_revision}`。源Host检查profile当前版本、enabled、未删除、remote运行类型及chat能力。
- 修改的是该源会话配置，不是Host全局默认值；远程镜像不能在本地冒充源配置提交。
- 成功解密载荷为 `{source_host_id,conversation_id,result}`。read可返回read/not_found；select返回Core配置提交结果；create返回created/already_exists。客户端必须核对result状态，不能仅凭HTTP 200判断已修改。
- 未认证401；格式错误422；源/配置无法确认409，code为 `conversation_selection_unconfirmed`。

## 审批恢复与版本

`PendingPermissionRedisplay`是Core恢复证据，不是用户Allow，也不是通用风险重试授权。只有恢复事务可在核对原不可变outbox摘要、未封存Run、当前checkpoint witness、原pending审批后使用；原请求可重示，新投递仍须新的合法owner，旧owner回答拒绝。

Core revision记录流式reduce推进，Store checkpoint revision记录持久提交CAS，两者不相等。permission settlement的source revision须落在前后Core witness区间 `(previous_core_revision, next_core_revision]`，并满足原turn、effect、owner与cursor校验；禁止以Store计数器代替Core版本或删除检查来绕过冲突。

## Goal 控制能力

`load_goal_control_observation {conversation_id}`返回可空 `GoalControlObservation`：goal_id、control_token、status、can_submit、can_pause、can_resume、can_cancel。客户端按Core能力显示操作，不从自然语言、是否正在stream或枚举局部猜测能力。控制token绑定Goal/control_generation，不等于普通projection revision；操作使用既有持久控制意图与回执，丢响应后先核对原操作，不能换ID重发。

Task journal中的sealed是终态，只表示已封存，不自动表示成功。成功/失败/取消由canonical结果判断；TaskChild的只读边界依据Core execution_ownership，不能凭是否paired或是否配置模型推断。

## 远程内容同步与编码

观察原Run使用原源Host/client/conversation/Run/assistant身份；封存后待处理outbox可清理，冷读身份从canonical terminal等持久记录取得。先同步message admission，再同步context usage、journal及精确terminal frontier；传输结束或HTTP ACK不解锁业务完成。

配对会话的上下文用量只有一个来源，就是执行会话的电脑。客户端用 journal 操作 `context_usage` 向电脑取记录，电脑的 Core 用 `local_run_context_usage {identity}` 现算，`usage.context` 是完整结果。客户端把记录原样交给 `accept_remote_run_context_usage {source_host_id,record}`，本机 Core 核对来源后按会话保存一份，较早的记录不会覆盖较新的。此后 `load_conversation_context_usage_v1` 和会话列表直接返回电脑的数字，客户端不自行估算。

内容准备/接收以原记录顺序和摘要为准。另一个receiver已提交同一记录时，迟到page只有在完整header、源授权、前缀/结果/目标manifest全部核对后才能幂等确认；不重建stage，不忽略未知冲突，不推进到另一个Run。记录尚未提交时仍必须是精确next record。

`GET/HEAD /api/chat/conversations/:id`复用既有详情查询，支持列表尚未缓存的child冷开；不存在会话404。Web本地会话接口不继承移动配对接口的鉴权说明，具体按当前routes及既有会话传输契约执行。

## 会话列表与历史分页

Web 和 Windows 使用以下可选 GET 参数。省略参数时保留原有响应格式，旧 Host 忽略分页参数时，客户端将没有游标的结果视为完整历史。

- `/api/chat/conversations`、`/api/chat/conversations/{id}` 和非配对的 `/configuration` 子路径支持 `header_only=true`，跳过消息重建和用量统计。原生端通过 `load_conversation` 的同名参数读取会话头。
- `/api/chat/conversations/{id}/messages?preview_only=true` 只返回最近一条非空消息的 ID、角色和最多 640 个字符。Core 优先读取末尾 16 条事件，无法确定完整轮次时回退到完整投影。
- 会话列表的摘要只由 Core 生成：去掉 Markdown 标记，公式写成可读文字，只有界面的回复取界面的文字。原生端用 `conversation_preview` 读取，传 `text` 时按同样规则处理给定的文字。运行中或等待回应的会话显示 `live` 里的状态文字，不显示写了一半的回答。
- Token 数量的写法以 `nola_types::token_count` 为准，各端规则相同：`1.2K`、`12K`、`1.3M`。窗口是 1024 的倍数时按 1024 计，所以 `131072` 写作 `128K`，用量和窗口能直接比较。
- 工具属于哪一类（浏览器、电脑、MCP、技能、后台任务等）由 `tool_presentation_meta` 决定，工具图标按 `execution_stage` 选。客户端不从工具名猜测。
- 同一消息路径使用 `window_only=true` 时，Core 默认返回最近 80 条已提交消息，单页 `limit` 范围为 1 到 500。响应保留用量，省略原始事件。将 `beforeOrdinal` 作为下一次请求的 `before_ordinal`，直到游标为空。
- 刷新已加载范围可传 `from_ordinal`，返回从此位置到 `before_ordinal` 之前的消息，省略上界时读到末尾。该范围读取不使用单页条数限制。打开会话详情面板时才补读未展示的历史用于汇总。
- `/progress` 和 `/runtime-snapshot` 的响应带有 `follow` 标记。下一次请求传回 `follow=<标记>&wait_ms=<毫秒>`，回答、运行或待确认事项有变化时 Host 立即返回，最长等待 25 秒。没有 `follow` 的旧 Host 按固定间隔读取。
- `/runtime-snapshot` 和 `/runtime-state` 传 `locale` 时，`background_tasks` 中的协作任务附带 `view`。状态文字、进度和色调由 Core 写好，客户端直接显示。

游标表示投影后的消息位置，不能作为事件序号使用。原生命令 `load_conversation_projection_window_v1` 的 `window_only=true` 共用 Core 的分页边界计算，返回原生消息部件及 `before_ordinal`。Web 从 `runtime-snapshot` 单独恢复生成中的回答。首次分页时，Core 从 SQLite 读取参与投影的事件，合并后记录每个真实用户轮次的起始序号、消息位置、总条数与用量估算。索引仅存在当前 Store 的内存中，最多保留 16 个会话，不缓存正文。再次分页时按完整轮次读取对应的事件范围，再按消息位置裁剪。连接内写入或其他连接提交都会使索引失效。子任务会话、需要核对实时占位消息的原生请求，以及分页期间发生写入或行数不符的情况，使用完整投影。

## 源码索引

- HTTP：`crates/nola-app/src/web_server.rs`、`crates/nola-app/src/web_server/{paired,chat_sse}.rs`。
- 命令：`crates/nola-app/src/daemon.rs`、`crates/nola-app/src/daemon/{remote_submission,run_journal,remote_terminal,host_run,rooms}.rs`。
- 存储：`crates/nola-store/src/db.rs`、`crates/nola-store/src/db/{remote,session_history}.rs`。
- 客户端：`shared/apple/Protocol/RemoteSubmissionIdentity.swift`、`apps/macos/Services/MacApplicationPort.swift`、Android `ApplicationSubmissionJournal.kt`。

历史验证范围见阶段归档（本地工作记录，不随仓库分发）。本页核对不重新激活归档任务或清空的待办。


## 编辑已发送的提问

编辑后的提问在原会话里重发，三步都由 Core 决定：

1. 客户端调用 `prepare_in_place_resend {operation_id, conversation_id, message_id, expected_revision, expected_message_revision, edited_text, created_at_ms}`。Core 只保存这次编辑，不删除任何内容。同一个 `operation_id` 重复准备结果相同。
2. 新一轮真正被接纳时，Core 在同一个写事务里删除被替换的轮次并写入新的提问。应用在这之前退出，原来的对话原样保留。
3. 准备之后会话又有了新内容，或者这次编辑已经发送过，Core 拒绝启动，原对话不变。

会话在配对电脑上时，准备结果带有 `replacement {from_run_id, latest_run_id}`。客户端随提交请求原样传给电脑，电脑按同一规则替换。电脑上的会话已经往后走时返回 409，代码为 `conversation_revision_conflict`。

## 会话里的专家

- 专家由主对话委派执行。用户在输入框选择或提及专家时，请求携带 `expert_mentions`，Core 在组装这一轮的指令时加入专家说明，客户端不准备专家正文，也不单独发起专家运行。
- `agent_room.role_templates` 返回内置角色目录（唯一来源：`crates/nola-modules/src/expert_roles.rs`，含 14 种语言的名称和说明），`agent_room.readable_templates` 返回自定义模板的 `{revision, templates: [{id, name}]}`，不含正文。
- 专家通过 `selectedPromptTemplateID` 引用角色。Core 自行解析内置角色，自定义模板不能使用内置角色的 UUID。
- `expertReasoningEffort` 为可选项，缺省表示继承。
- `agent_room.rejoin` 更新一位旧成员。它核对 Room 与专家的版本，在同一事务建立新上下文并替换当前成员，旧记录保留为只读历史。

### 公开思考输出与请求控制

`reasoning` 表示可请求的思考控制能力，`stream_reasoning` 表示已收到公开思考的增量投影能力，两者独立。宿主继续按实际能力构造请求；能力为 false 不允许擅自发送未声明控制参数，也不能据此丢弃供应商已返回的公开 reasoning / summary。原生 Apple、Android 与 CLI 事件适配器应先保留公开事实，再按 `stream_reasoning` 决定增量发布；禁用增量不等于清空已收到的终态思考。加密 continuation 只进入原 continuation 通道，不作为用户思考文本。视图是否展开思考属于展示状态，不能改变物理请求或抹掉 Core Part。


## 消息部件展示与控制来源

`JournalPartMetadata::Task` 与 `TaskControl` 是当前协议中不同的判别类型。前者只展示已保存的任务事实；后者才包含明确的 `supports_guidance` / `supports_cancellation`。Web journal 适配器须保留 `task_control`，不能改成 `task` 后仅凭同名字段恢复操作能力。按钮还须核原 journal 的 source epoch / conversation / Run / assistant 身份及当前 Host；canonical Task 摘要、历史记录与不匹配 owner 均不能授予操作。查看任务结果沿现有 Core task lineage 查询，不能把 `result_ref` 当可导航会话地址。

展示按公开 Part 原始序列进行；连续 Reasoning / Tool 可组成一段，Text（含空/未批准）、Surface、Error 与其它类型均是边界。模型请求只有实际 successor attempt 关系才表示重新请求；单独出现下一个模型名不构成证明。`sealed` 只表示执行结束，不等于需求验收成功。原错误 `code` / `display_key` / `recoverable` 保留为诊断；未知翻译使用命名失败状态，不把协议 key 当正文，也不从 recoverable 推导重试授权。

展开、焦点、输入法、阅读窗口快照属于客户端瞬时状态，按实际消息与 Part 身份保存，不改 Core Run。窗口宿主须在消息层，不能只把值移到父层却仍由会被重组销毁的 Part View 呈现 modal。离开消息 / 移除 Part / 迟到旧激活回调不得打开或清理新的阅读窗口；公开字段快照不授予读取 retained/private 原文或本机文件的权限。

Web 的 `MessageReadingScope` 只保存这些瞬时选择：owner 包含当前来源与消息身份，Part key 包含投影来源、journal owner、Part ID 与语义类型；字段 revision 更新不替换正在阅读的不可变快照。移除 Part、换 owner 或停止激活会失效原回调代际，重新出现同 ID 也不能复活旧 opener。内容标签隐藏时关闭 modal，但保留当前 owner 的显式展开选择；重新激活不自动重开。Svelte 选择值须保持确切快照对象身份（`$state.raw`），以同一身份进行 modal keyed 驻留及关闭 CAS。该 scope 不解析 A2UI、不维护业务状态或权限，不新增 Core/Host 接口。

Surface 公开投影沿可信 Store ordinal / origin / owner 与现有有界历史读取合并，不能在 checkpoint 后追加全部 Surface；真实空 Rebase 后已退休 Tool/Reasoning 保只读历史，预算延迟不升级为全文。该 producer 的当前 focused Store 回归已通过；各原生桥的新产物与真实 GUI 仍单独验收。专家表单后续 Run 的完整冻结见证尚未实现，不将当前专家只读展示写成动作已接通。当前验证和未完成边界见 `Doc/当前任务/UI_PROTOTYPE_ACCEPTANCE_AUDIT_20261029.md`。

## 精确专家回执读取与终态观察

Web / mobile Host 的既有 `Submission` 精确读取与 `Submissions` 列表读取共用终态观察：只有当前 receipt 为 executing 且已有明确 execution/context 时，精确查询现 `CanonicalRunTerminal`；尚未 Begin 或仍执行时无 seal，保原 receipt；读取错误明确失败。存在 seal 后由既有 Core `ObserveExecution` 重核原 submission / context / Run / originating_submission_id 并映射 receipt 终态。精确读取不启动 dispatch、不创建替代 Run、不以正文或传输 EOF 推断完成；列表原有调度职责不移到精确读。真实 Store 回归覆盖 claim-before-Begin、running、answered seal、幂等重复及 foreign owner，当前5项 Host suite 通过。

当前专家 manifest 的可读授权仍须完整可信 template-capture witness。缺该事实的测试/不匹配 Store 明确拒绝，不因已有文本或 sealed Run 补写见证，也不放松到无授权历史查询。客户端终态后需要的 canonical revision 必须取自当前公开读；不得用准入声明的序号或本地计数伪造编辑/分支见证。

Web `TimelineMessage.canonicalSnapshot` 将 canonical Message 与返回它的真实 source Host、会话及会话 revision 配对。历史读取安装同一响应的配对信息；编辑和专家来源均从该消息读取，不借用另一个分页窗口的 revision。终态后缺少该信息时，既有消息窗口 GET 可独立补读：只对完整已验证 seal 所声明的确切用户行安装 metadata，不替换可见 Parts、已加载范围、分页游标、journal 或 Run 状态。补读等待在飞历史请求，按 owner/激活票据、Run/seal、timeline version 作 CAS；切走、新 Run 或新历史读取使旧票据失效。缺失、不匹配或读取失败保留编辑不可用，不撤销终态、不重发模型。该客户端缓存附带读取来源，不新增协议或服务端状态机。

## 宿主机可共享根目录与会话工作区切换

- `GET /api/agent/settings`（及 `/api/mobile/agent/settings`）除原有 `allowed_dirs` / `model_profiles` / `default_chat_model_resolution` 外，增量返回 `shared_root_dirs`、`default_workspace_dir`、`workspace_root`、`is_scratch_workspace` 与 `recent_workspaces`。未配置 `default_workspace_dir` 时默认使用宿主机沙盒目录（`Workspaces/Default`）。
- `GET /api/agent/settings?view=models` 与对应的移动端路径用于验证连接和选择模型。它们实时返回主机身份、权限档位、工作区、消息通道概况、模型列表及默认模型解析结果，沿用完整设置的鉴权和主机身份校验。查询钩子、外部执行后端的安装状态或可用模型时使用完整设置请求。
- `GET /api/agent/settings?view=capabilities` 及对应的移动端路径用于能力库，返回与完整设置一致的 `skills`、`mcp_servers`、`skill_settings_backup_key`，以及 `execution_backends` 中各项的 `id`、`display_name` 和 `capabilities`。权限说明来自 Core 的后端定义，读取时无需启动外部 CLI。`POST` 可带同样的查询参数精简写入回执，鉴权、主机身份检查、版本冲突检测及写入行为保持不变。旧主机可能返回完整设置，客户端按需读取。
- `POST /api/agent/settings` 校验 `shared_root_dirs` 与 `default_workspace_dir`：拒绝不存在路径、非目录路径及敏感目录（`.ssh`、`.nola`、`.aws`、`.gnupg`、`.env`、`Application Support/Nola/State` 等），并保持 `shared_root_dirs` 与 `allowed_dirs` 同步。
- `GET /api/workspace/directories?path=<optional>`（及 `/api/mobile/workspace/directories`）：只读浏览宿主机允许共享的目录。`path` 省略时返回 `shared_root_dirs` 根列表与 `recent_workspaces`；传入 `path` 时经规范化校验必须位于 `shared_root_dirs` 内且非敏感目录，返回直接子目录列表（排除隐藏目录与敏感目录）与白名单内父目录。
- `PATCH /api/chat/conversations/{id}/workspace`（及 `/api/mobile/chat/conversations/{id}/workspace`）：按会话更新 `sessions.workspace_root`。传入 `"default"` 或空串重置为 `default_workspace_dir`；传入具体路径必须通过 `validate_host_workspace_directory` 白名单与敏感路径校验，仅影响目标会话，不修改其他会话。
