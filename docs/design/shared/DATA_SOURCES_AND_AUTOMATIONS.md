> 本文适用于 Nola 2.0.0 及后续兼容版本。[接口与数据兼容策略](../../architecture/总体设计/VERSION_COMPATIBILITY.md)

# 数据源连接器与自动化调度跨平台设计规范

> **状态**：已落地（Rust Core / CLI / Web / Windows / macOS / iOS / Android 全 5 端对齐，支持 9 种语言）  
> **更新日期**：2026-12-10

---

## 1. 视觉原型图

### 桌面端（macOS / Web / Windows）

![数据中心 Gmail/IMAP 连接器与自动化调度桌面端原型](./figures/data-sources-automations-desktop-prototype.png)

### 移动端（iOS / Android）

![数据中心 Gmail/IMAP 连接器与自动化调度移动端原型](./figures/data-sources-automations-mobile-prototype.png)

---

## 2. 架构总览：单一 Rust Core 权威 + 全类型 FTS5 RAG + 凭证隔离

```mermaid
flowchart LR
    UI["Web / macOS / iOS / Android / CLI"] -->|"GET /api/data-sources/presets<br/>POST /api/data-sources"| API["nola-app WebHost / Daemon / FFI"]
    API -->|"明文密码剥离并加密写入"| Vault["AES-256-GCM Vault<br/>data_source_secret:&lt;id&gt;"]
    API -->|"结构化配置（无明文密钥）"| Store["SQLite WAL + FTS5<br/>module_records / doc_chunks"]
    API -->|"真实只读探测 & 索引"| DS["nola-modules::data_sources<br/>localFile / localFolder / http / rss / sqlite / git / imap"]
    DS -->|"IMAP 邮件进入索引前硬拦截"| Filter["Muse 风格邮件安全过滤器<br/>拦截 OTP 验证码 / 重置密码 / Magic Link"]
    Filter --> Store
    Auto["自动化调度器 & 入站 Webhook<br/>POST /api/automations/{id}/trigger"] -->|"data_source 格式自动刷新索引"| DS
    Auto -->|"notifyChannelId 结果推送"| Msg["8 大消息通道<br/>Slack / Discord / Telegram / 企微 / 飞书 / 钉钉 / WhatsApp / Email"]
```

---

## 3. 数据源连接器规范（7 大类型）

所有连接器均由 `crates/nola-modules/src/data_sources.rs` 与 `crates/nola-modules/src/imap_source.rs` 统一执行真实只读探测（`test_data_source_connection_with_secret`）与 FTS5 全文分块索引（`index_data_source`），严禁伪造 `"verified"` 状态。

| 类型 (`kind`) | 适用场景 | 真实只读探测 | FTS5 RAG 索引能力 | 安全边界 |
| :--- | :--- | :--- | :--- | :--- |
| `localFile` | 本地单文档（Markdown / PDF / DOCX / XLSX / PPTX / CSV / JSON 等） | 常规文件检查 + 4 KiB 脱敏预览 | 文档正文提取 + 1,200 字符重叠分块 | 拒绝符号链接、非规则文件与敏感路径（`.ssh` / `.aws` / `.env` / `vault.*`） |
| `localFolder` / `directory` | 本地知识库 / 笔记目录 | 有界目录扫描（上限 200 项） | 遵循 `.gitignore`，跳过 `.git`/`node_modules`/`target`（上限 10,000 个文件，单个文件 24 MB）；只重读改动过的文件 | 同上，逐文件二次校验敏感路径 |
| `http` | 网页、JSON REST API、在线文档 | SSRF 安全 HEAD/GET 探测 + 状态码/Content-Type，支持 `metadata.headers` 自定义头 | 抓取上限 24 MB，跟随最多 5 次跳转（自定义头只发给原站点），识别 GBK 等网页编码；HTML 正文、PDF / Office 文档、格式化 JSON、纯文本入库 | 严格拦截回环/内网/元数据 IP，拒绝危险请求头（`Host`、`Proxy-Authorization` 等） |
| `rss` | RSS 2.0 / Atom 订阅源 | SSRF 安全拉取并解析 `<item>` / `<entry>` 条目数与最新标题 | 提取最多 100 篇标题、发布时间、链接与全文（无全文时取摘要）入库 | 同 HTTP SSRF 防护 |
| `sqlite` | 本地 `.db` / `.sqlite` 数据库 | `SQLITE_OPEN_READ_ONLY` 只读打开，探测非系统表/视图清单 | 提取最多 50 张表 `CREATE TABLE` schema + 每表最新 1,000 行（每表 40 万字符）入库 | 强制 `is_sensitive_local_path` 拦截 Vault 与系统库 |
| `git` | 本地 Git 代码/文档仓库 | 校验 `.git`，探测当前分支与最近 5 条提交 | 索引仓库文档 + 合成 `git-history.md`（最近 50 条提交历史） | 跳过 `.git` 内部文件与敏感路径 |
| `imap` | **Gmail / iCloud / QQ / 163 / 自定义 IMAP 邮箱** | OS 原生 TLS（`native-tls`）连接，执行只读 `LOGIN` + `EXAMINE`（**不修改已读标记**），返回 `messageCount` | 通过 `BODY.PEEK` 拉取最近 50 封（上限 200 封），RFC 2047 解码 + **Muse 风格安全过滤**后入库 | 凭证仅加密存入本地 Vault；强制硬拦截 OTP 验证码、密码重置链接与登录 Magic Link |

### 3.0 索引与检索契约
- **唯一检索入口** `data_sources::search_sources`：会话工具 `document_search`、Web 检索面板与终端 `/sources search` 都走它。检索前先把来源更新到最新；新来源由第一次检索建立索引，不需要手动点“索引”。
- **只读改动**：`doc_files` 记录每个文档的戳记；没有变化的文档不重读。索引分批写入，中途停止后从停下的地方继续；`INDEX_FORMAT` 提高后所有索引自动重建。
- **中日韩文本**：FTS 索引在原文之外附加相邻两字，整句提问也能命中。旧编码（GBK 等）的文本文件与网页按其编码读取。
- **上限可见**：没有收录的部分记在 `metadata.index_limits`，模型从 `document_search.indexed_in_part` 得知，用户从来源详情与索引结果（`indexReport`）看到。单个来源最多 50,000 个片段。

### 3.1 Muse 风格 Gmail / IMAP 安全过滤契约
- **凭证零落盘明文**：提交的 `appPassword` / `password` / `secret` 在接口层即刻写入加密 `Vault`（键名 `data_source_secret:<source_id>`），SQLite 仅保存 `metadata.hasSecret = true`；删除数据源时同步清除 Vault 密钥。
- **高危安全邮件硬拦截（`sanitize_email_for_ai`）**：
  - 匹配中/英/日/韩 OTP/2FA 验证码关键词（`verification code`、`one-time passcode`、`验证码`、`动态码`、`認証コード`、`인증 코드` 等）→ 整封正文替换为 `[REDACTED BY NOLA SECURITY FILTER: verification code / OTP email blocked]`。
  - 匹配密码重置与 Magic Link 关键词/URL（`reset your password`、`重置密码`、`reset-password`、`magic-link`、`verify-email`、`auth/callback`）→ 整封正文硬拦截替换。
  - 对放行邮件中的敏感 URL 参数（`?token=`、`&otp=`、`&code=`、`&sig=`）执行行内 `[REDACTED]` 脱敏。
  - 在 `metadata.redacted_security_emails` 记录本次拦截数量，保证可审计性。
- **快捷服务商预设（`GET /api/data-sources/presets`）**：内置 Gmail（`imap.gmail.com:993`）、iCloud（`imap.mail.me.com:993`）、QQ（`imap.qq.com:993`）、163（`imap.163.com:993`），用户点击胶囊一键填充服务器与默认 `INBOX`。

---

## 4. 自动化调度与触发规范

### 4.1 10 种调度频率
所有平台（Rust Core `scheduler.rs`、Web、macOS、iOS、Android）统一支持以下 10 种频率：

| 频率值 (`frequency`) | 说明 | 生成 Cron / 调度行为 | 是否需要 `time` (`HH:MM`) |
| :--- | :--- | :--- | :---: |
| `daily` | 每天 | `{M} {H} * * *` | 是 |
| `weekdays` | 工作日（周一至周五） | `{M} {H} * * 1-5` | 是 |
| `weekly` | 每周指定星期 | `{M} {H} * * {dow}` | 是 |
| `monthly` | 每月 1 日 | `{M} {H} 1 * *` | 是 |
| `hourly` | 每小时 | `{M} * * * *` | 是 |
| `every_30m` | 每 30 分钟 | `*/30 * * * *` | 否 |
| `every_15m` | 每 15 分钟 | `*/15 * * * *` | 否 |
| `every_5m` | 每 5 分钟 | `*/5 * * * *` | 否 |
| `custom_cron` | 自定义 5 字段 Cron | 原样使用经 `valid_cron_expression` 校验的 `cron` 字段 | 否 |
| `manual` | 仅手动 / Webhook 触发 | 空调度（后台不自动定时触发，随时支持手动或 Webhook 触发） | 否 |

### 4.2 扩展执行形态、入站 Webhook 触发与消息通道推送
1. **入站 Webhook 触发端点**：`POST /api/automations/{id}/trigger`（与 `/api/scheduled-actions/{id}/run-now` 共用安全执行管线），支持外部系统传入可选 `promptOverride` 与 `payload` JSON 注入上下文并立即触发执行。执行失败时 `/trigger` 返回 400，`/run-now` 返回 200 并在 `receipt` 中写明结果；仍在执行时返回 202。
2. **`data_source`（数据源监控）格式**：运行 Agent 提示词前，自动调用 `index_data_source(&store, source_id)` 刷新最新索引并注入刷新摘要，再让 Agent 基于 `document_search` 总结变化（例如定时同步 Gmail 收件箱并生成每日重要邮件简报）。
3. **`webhook`（Webhook 外发）格式**：通过 SSRF 安全的有界 HTTP POST 将 `{ automationId, name, prompt, scheduledAt, triggeredAt }`（触发时传入的 `payload` 附在 `prompt` 末尾） 推送至目标地址并记录响应摘要。
4. **结果自动推送（`notifyChannelId`）**：执行成功或失败后，若配置了 `notifyChannelId`，自动从加密 Vault 读取通道密钥并通过 `send_channel_message` 推送摘要至 Slack / Discord / Telegram / 企业微信 / 飞书 / 钉钉 / WhatsApp / Email / Webhook。

---

## 5. 跨平台 UI 一致性与 9 语言契约

所有新增文案均已完整本地化至 **9 种语言**（`zh-Hans`、`zh-Hant`、`en`、`ja`、`ko`、`de`、`es`、`fr`、`ru`）：

- **Web / Windows**：[DataSources.svelte](../../../apps/web/frontend/src/pages/DataSources.svelte)、[Automations.svelte](../../../apps/web/frontend/src/pages/Automations.svelte) — 胶囊服务商预设条（`.imap-preset-pill`）、盾牌安全提示卡（`.imap-security-note`）、卡片一键「建立索引」、10 频率选择器与 `custom_cron` 输入框。
- **macOS**：[MacDataCenterView.swift](../../../apps/macos/UI/MacDataCenterView.swift)、[MacAutomationCenterView.swift](../../../apps/macos/UI/MacAutomationCenterView.swift) — 原生 SwiftUI 胶囊预设条（按 `colorScheme` 自适应明暗色）、`SecureField` + Keychain、`checkmark.shield.fill` 盾牌横幅、10 频率与 Cron 校验编辑器。
- **iOS**：[URLDataSourcesView.swift](../../../apps/ios/UI/URLDataSourcesView.swift)、[ScheduledActionsView.swift](../../../apps/ios/UI/ScheduledActionsView.swift) — 横向滚动服务商胶囊、`emailAddress` 键盘优化、`SecureField` + Keychain、盾牌提示卡与完整 10 频率调度表单。
- **Android**：[DataWorkspaceScreen.kt](../../../apps/android/app/src/main/java/com/nola/ui/screen/home/DataWorkspaceScreen.kt)、[ScheduledActionsScreen.kt](../../../apps/android/app/src/main/java/com/nola/ui/screen/scheduled/ScheduledActionsScreen.kt) — Material 3 `CircleShape` + `nolaChoiceChipColors()` 预设芯片、`PasswordVisualTransformation()` 掩码输入（`@Transient` 防明文落盘）、盾牌卡片及无损 Room `MIGRATION_1_2`。
