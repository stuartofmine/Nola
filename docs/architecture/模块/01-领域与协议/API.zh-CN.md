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

[English](API.md)
