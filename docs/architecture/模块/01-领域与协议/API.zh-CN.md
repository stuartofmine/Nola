# Nola 当前接口文档

客户端使用本地 Rust Host HTTP 或 Service / embedded Application 端口。每个入口独立检查来源与权限。

| 边界 | 入口与职责 | 契约与字段 |
| --- | --- | --- |
| Rust Host HTTP | `crates/nola-app/src/web_server.rs`；本机Web、配对移动端、模型管理与运行观察 | [当前运行时接口](CURRENT_RUNTIME_INTERFACES.md)；[固定路由及源码](INTERFACE_CATALOG.md#rust-host-固定路由) |
| Core Application | `ApplicationCommand`；客户端/Host经Service或embedded端口提交 | [命令tag及类型入口](INTERFACE_CATALOG.md#application-顶层命令-tag)；[Application端口](../03-Application与事务/APPLICATION_PORT_CONTRACT.md) |

## 使用规则

- 本机Web默认入口`http://127.0.0.1:5001/api`；具体监听与本地信任策略由Host配置决定。
- 配对移动接口沿用Bearer认证与加密信封；源Host、client、conversation及原Run/assistant身份分别核对。Web会话、渠道webhook和管理操作鉴权各按其handler执行，不互换凭据。
- JSON、SSE与分块journal是不同传输。SSE断开不提交取消；先查询原提交回执并按精确cursor补齐。HTTP 200/202不自动代表命令已修改配置、模型已完成或工具已停止。
- 修改请求使用领域要求的CAS/固定操作身份；重复同键同内容返回原事实，同键异内容拒绝。未知结果保持未知，不换ID重发副作用。
- A2UI v0.9.1、Application Service协议、C ABI、HTTP v2及各DTO protocol_version独立管理。字段大小写按具体类型，不能全局改名；没有旧格式回退。
- 当前接口目录列出实际route/dispatch和命令映射，并链接字段/返回类型源码。动态路径必须结合parser/handler，不能把prefix匹配概括成任意资源授权。

## 重点输入输出

提交frontier、会话选模、child准入/唤醒/恢复、Goal控制能力、审批重示、版本边界及远程usage/journal编码见[当前运行时接口](CURRENT_RUNTIME_INTERFACES.md)。模型、Skill、Plugin、Memory及移动FFI入口见[领域用例与桥接](INTERFACE_CATALOG.md#领域用例与平台桥接)。


## Web 模型目录编辑

编辑前读取 `GET /api/model-profiles`。仅编辑 `provider` 为 `openai-compatible` 且没有 `connectionId` 的配置。向 `POST /api/model-profiles/catalog/replace` 提交完整的可编辑端点列表，保留停用模型。`expectedRevisions` 包含编辑前所有可编辑模型配置的 ID 和版本号，包括准备删除的配置。Core 在同一事务中保存目录与运行配置。收到 HTTP 409 时应保留草稿，重新读取目录并核对差异后再提交。

原开发版单端点 `/configuration` 写入已并入上述接口。凭据修改先读取 `GET /api/model-endpoints/{id}/credential`，再向同一路径 POST，带回 `baseURL`、`wireProtocol`、`credentialRevision` 和 `expectedRevisions`。替换使用 `action=replace` 和非空 `secret`。清除使用 `action=clear`，不传密钥。旧版无条件 DELETE 入口已删除。

## 模型开关

`POST /api/model-profiles/availability` 打开或关闭模型，立即对所有客户端生效，不需要再保存目录。桌面与移动端用同一条命令 `model` / `set_availability`。

| 字段 | 说明 |
| --- | --- |
| `connection_id` | 连接 ID。不带 `model_ids` 时表示整个连接 |
| `model_ids` | 要切换的模型，可以写成 `model` 或 `protocol:model` |
| `profile_id` | 代替上面两项。移动端用它切换一个模型，包括只存在于该设备、没有连接的模型 |
| `enabled` | 目标状态，必填 |
| `default_model_id`、`default_pinned`、`default_profile` | 仅用于撤销：同时恢复被替换掉的默认模型 |

回答中的 `notice` 是需要告诉用户的事，没有时为 `null`。它的 `text` 是 `shared/localization/model-choice.json` 里的键（`defaultMoved`、`defaultNone`、`turnedOff`），另带 `name` 或 `count`。`undo` 是可以原样提交的撤销命令，只恢复这次真正改变的模型。关闭默认模型后，Core 会先选同一连接的下一个模型作为默认。

`model` / `list_profiles` 只列出可用的模型。带 `include_off: true` 时也列出用户关闭、但连接仍然提供的模型，它们的 `enabled` 为 `false`。只有带开关的页面需要它。

两个列表里的 `only_media: true` 表示这个模型只生成图片或视频。它保留在带开关的页面上，但不出现在对话的模型列表中。这由 Core 判断，Core 也不会把这样的模型设为默认。

`POST /api/model-connections` 另外接受 `save_connection` 与 `delete_connection`，与桌面端使用同一份连接记录。刷新模型列表的回答带 `added`，列出新发现的模型。目录保存接口可以在端点上带 `apiKey` 或 `clearApiKey: true`，模型可以带 `contextWindow`。

## 在输入框旁选择 Bot

`GET /api/bots?in_composer=1`（命令 `bots_list`，`in_composer: true`）列出可以和模型一起选择的 Bot，也就是已启用且 `show_in_composer` 不为 `false` 的 Bot。旧记录没有这个字段，按 `true` 处理。

`submit_ui_interaction` 带 `submission_id` 时保存一次界面点击。如果这次点击会发出消息，消息会和用户已填写的内容一起留在 Core 的队列里。启动这一轮时，`run_id` 用这个 `submission_id`，`user_message_id` 用 `ui:<submission_id>:user`。Core 在同一事务中把消息移出队列，并把两部分都交给模型，对话里只显示消息本身。标记为 `local` 的点击只改变界面，不启动任何回合。

命令 `conversation_choose_bot` 接受 `bot_id`（`null` 表示不使用 Bot）和可选的 `conversation_id`，返回 `{conversation_id, created, bot_id}`。没有消息的会话直接更换对象。已有消息的会话保持不变，Core 为 Bot 新建会话；带 `move_draft: true` 时未发送的草稿一起移过去。

[English](API.md)
