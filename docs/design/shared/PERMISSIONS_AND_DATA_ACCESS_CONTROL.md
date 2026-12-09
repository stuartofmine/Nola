> 本文适用于 Nola 2.0.0 及后续兼容版本。[接口与数据兼容策略](../../architecture/总体设计/VERSION_COMPATIBILITY.md)

# 权限与数据访问控制中心设计（Permissions & Data Access Control）

更新：2026-12-09。本文定义 Nola 跨 5 端（macOS / Web / Windows / iOS / Android）统一的模型数据边界、工具执行权限、已授权规则审计与会话级临时覆盖架构，消除此前分散在设置页、检查器、数据中心和环境变量中的重复与割裂入口。

---

## 1. 设计原则

1. **Rust Core 单一权威真源**：所有全局安全与数据边界策略统一归口为 `SecurityPolicySnapshot`（`schema_version = 1`，持久化于 SQLite KV `security_policy_v1` 并与 `agent_settings`、`assistant_memory_default`、`permission_rules` 双向同步），严禁客户端在 `UserDefaults` / `localStorage` 各自维护一套互不同步的权限状态。
2. **唯一全局主入口 + 唯一会话临时覆盖入口**：
   - 全局配置只放在 **「设置 → 权限与数据（Permissions & Data）」**，内分 3 个清晰页签：**数据边界**、**工具权限**、**已授权规则**。
   - 单次会话只做轻量临时覆盖，统一放在桌面/Web 右侧边栏「当前会话」及移动端「会话访问面板」。
   - 模型中心连接卡片仅展示只读数据档位徽章（点击跳转到对应设置），不重复嵌表单。
3. **严格校验、可审计、可撤销**：所有策略变更在写入前由 Rust Core 严格校验（`PermissionProfile::parse_strict`、`DataTrustTier`、`PiiRedactionMode`、`ToolDomainDecision`）；所有“始终允许”规则支持查看与一键撤销。
4. **9 语言全覆盖**：所有权限档位、能力域名称、说明和错误反馈必须覆盖全部 9 种语言（`zh-Hans`、`zh-Hant`、`en`、`ja`、`ko`、`de`、`es`、`fr`、`ru`）。

---

## 2. 三层统一心智模型

### 第一层：模型数据边界（Model Data Boundary）
回答：**「什么数据可以发给哪个模型 / 外部代理？」**

| 数据信任档位 (`DataTrustTier`) | 默认适用对象 | 允许外发的上下文 | 脱敏与拦截行为 |
| --- | --- | --- | --- |
| `local_trusted`（本地可信） | 本地模型、局域网私有部署 | 工作区文件、普通与敏感记忆、本地数据源 | 仅凭证脱敏，默认免 PII 脱敏 |
| `controlled_cloud`（受控云端） | 云端 API、ChatGPT 账户、外部代理 | 工作区文件、普通记忆、标记为 `allow-cloud-context` 的数据源 | 自动凭证 + PII 脱敏；拦截敏感记忆与 `local-only` 数据源 |
| `strict_isolated`（严格隔离） | 不可信/试用第三方模型 | 仅当前对话纯文本 | 禁止记忆、数据源、附件与工作区文件外发 |

同页统一收口：
- **PII 脱敏模式**（`auto` / `always` / `never`）：落库持久化并直接生效，不再仅依赖 `NOLA_REDACT_PII` 环境变量。
- **记忆自动召回 / 检索默认值**：单一真源同步写入，消除 `assistant_memory_default` 与 `agent_settings.auto_recall_memory` 双 key 漂移。
- **数据源云端放行清单**：5 端统一展示与切换各数据源的 `local-only` vs `allow-cloud-context`。

### 第二层：工具执行权限（Tool Execution Permissions）
回答：**「模型能对我的电脑做什么？」**

- **默认权限模式**（唯一一处）：`cautious`（谨慎确认）/ `workspace_auto`（工作区自动）/ `allow_all`（完全放行）。移除 macOS 设置中重复的“服务器模式 vs Agent 默认模式”分裂。
- **6 大能力域策略矩阵**（每域 `allow` / `ask` / `deny`）：
  1. **文件读写**（`files`）
  2. **终端与命令执行**（`shell`，含本地开发工具总开关与允许目录）
  3. **联网搜索与访问**（`network`，直接约束 `EffectivePolicy`，消除 `chat_sse.rs` 硬编码 `network_allowed = true`）
  4. **MCP 与外部服务**（`mcp`）
  5. **浏览器与桌面控制**（`browser_desktop`）
  6. **外部代理执行**（`external_agents`，统一约束 Codex / Claude Code / Antigravity / OpenCode 调用准入）

### 第三层：已授权规则（Saved Rules & Grants）
回答：**「我之前批准过哪些持久权限？如何撤销？」**

- 列出所有通过「始终允许」落库的规则（`permission_rules`），支持单条撤销与一键清空。
- 统一管理命令白名单前缀（`bash_prefixes`）。

### 会话级临时覆盖（Per-Conversation Access Override）
- 位于右侧边栏「当前会话」（桌面/Web）与「会话访问面板」（iOS/Android）。
- 覆盖本会话的 `web`、`memory`、`files`、`clipboard`、`location`、`calendar` 6 项能力访问开关，明确标示「继承全局」或「已临时覆盖 · 一键恢复默认」。

---

## 3. 统一接口契约（Additive Canonical APIs）

- **Web / HTTP Host**：
  - `GET /api/security/policy` → 返回 `SecurityPolicySnapshot`（`schema_version = 1`）
  - `PATCH /api/security/policy` → 严格校验并增量更新策略
  - `DELETE /api/security/policy/rules/{id}` / `DELETE /api/security/policy/rules` → 撤销单条或全部已保存规则
  - `GET /api/chat/conversations/{id}/access` / `PATCH /api/chat/conversations/{id}/access` → 会话能力访问覆盖
- **Daemon / C ABI / JNI FFI**：
  - `security_policy_get`（只读命令，已注册至 macOS `isProjectionQuery`、iOS `isReadOnlyCommand`、Android `observations` 白名单）
  - `security_policy_patch`
  - `security_policy_revoke_rule`
  - 既有 `get_conversation_access` / `set_conversation_access`
