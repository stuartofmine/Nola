> 本文适用于 Nola 2.0.0 及后续兼容版本。[接口与数据兼容策略](../../architecture/总体设计/VERSION_COMPATIBILITY.md)

# 通知系统重设计（Core 统一收口、9 语言本地化与防骚扰策略）

更新：2026-12-08。本文定义 Nola 全平台（macOS、iOS、Android、Web/Windows、CLI/Daemon）统一通知系统的架构、防骚扰决策管线、9 语言本地化契约与跨端薄适配器接口。

![通知中心与防骚扰策略桌面端原型](figures/notification-redesign-desktop-prototype.png)

![移动端活动与结果（数据 + 动作一体化）及通知设置原型](figures/notification-redesign-mobile-prototype.png)

---

## 1. 现状问题诊断

核查当前 5 端源码后，现有通知模块存在三个结构性问题：

1. **未本地化（硬编码英文）**
   - macOS [`MacRunNotificationService.swift`](../../../apps/macos/Services/MacRunNotificationService.swift) 直接硬编码 `String(localized: "Nola answered")`、`"Nola completed the action"`、`"Nola delegated the task"` 等未接入 9 语言目录的字符串；
   - Android、iOS、Web 各自拼接标题与正文，缺乏统一 9 语言（`zh-Hans`、`zh-Hant`、`en`、`ja`、`ko`、`de`、`es`、`fr`、`ru`）覆盖。
2. **推送过于频繁（缺少抑制、分级与合并）**
   - 无前台聚焦抑制：用户正停留在当前窗口查看该会话时依然弹出系统通知并播放提示音；
   - 无覆盖合并（Collapse）：每次使用随机 UUID（`agent-completion-<UUID>`），同一会话连续完成多个子任务或自动化触发时疯狂堆叠弹窗；
   - 无重要性分级：普通回复、子代理分派（`delegationAccepted`）、定时任务、失败报错和权限审批全部使用同一优先级带声推送；
   - 无冷却节流（Cooldown）与静默时段（Quiet Hours）。
3. **逻辑分散、未收敛到 Rust Core**
   - macOS 自建 `MacNotificationHistoryRepository`（本地 JSON 文件）与 `MacRunNotificationService`；
   - iOS 自建 `NotificationManager` / `NotificationStore`；
   - Android 自建 `LocalNotificationService`；
   - Web 仅维护 `localStorage` 开关与测试通知。各端已读状态、偏好配置、去重和文案完全割裂。

---

## 2. 核心原则：Rust Core 单一事实源 + 客户端极薄投递器

```mermaid
flowchart LR
    Sources["事件源<br/>对话终态 / 权限审批 / 提问<br/>多代理编排 / 自动化 / 定时任务"] --> Engine["Rust Core 通知引擎<br/>(nola-modules::notifications)"]
    Prefs["偏好配置 & 静默时段<br/>(SQLite KV)"] --> Engine
    Focus["客户端活跃焦点上报<br/>(active_conversation_id, app_focused)"] --> Engine
    Engine --> Gate["5 重防骚扰闸门<br/>1. 语义分级<br/>2. 前台聚焦抑制<br/>3. Collapse/Dedupe 合并<br/>4. 滑动窗口冷却<br/>5. 静默时段"]
    Gate --> I18n["Core 9 语言本地化渲染<br/>(zh-Hans/zh-Hant/en/ja/ko/de/es/fr/ru)"]
    I18n --> Store["SQLite 统一收件箱<br/>(notification_item)"]
    I18n --> Dispatch["分发决策指令<br/>(should_alert_os, collapse_key, sound)"]
    Dispatch --> ThinClients["各端极薄 OS 投递器<br/>macOS/iOS UNUserNotificationCenter<br/>Android NotificationCompat<br/>Web Notification API"]
```

- **Rust Core 负责全部决策**：是否写入收件箱、是否触发 OS 系统推送、是否响铃、按什么 `collapse_key` 替换旧通知、如何合并计数、以及 9 语言标题/正文渲染。
- **客户端只做两件事**：
  1. 从 Core 读取统一收件箱列表与未读数（`notifications_list` / `/api/notifications`），并调用 `notifications_mark_read` 同步已读状态；
  2. 收到 Core 下发的 `NotificationDispatchDirective` 且 `should_alert_os == true` 时，直接用 `collapse_key` 作为系统通知标识符调用平台 API 展示，不再自行拼文案、不再维护本地 JSON 历史库。

---

## 3. 通知边界：严格白名单 vs 绝不通知项

Nola 的通知系统采用 **严格白名单（Allowlist-Only）** 策略：只通知 **Nola 自身执行的、需要用户知晓或介入的代理/自动化事项**；任何被动接入的外部/系统数据源只作为上下文（Data Sources）供对话按需读取，**严禁主动弹窗骚扰**。

### 3.1 绝不通知（硬屏蔽：不入收件箱、不弹 OS 通知）

| 类别 | 具体来源 | 屏蔽原因 |
| --- | --- | --- |
| **健康与运动统计** | HealthKit 步数/睡眠/心率摘要、旧版 `enableStepReminders` | 属于被动数据源上下文，非 Nola 代理任务；严禁主动推送 |
| **节日 / 节假日 / 订阅日历** | 系统日历公共节日、节气、纪念日、订阅日历、`aggregateCalendarNotifications` | 系统自带日历已负责提醒，Nola 不得二次重复打扰 |
| **被动数据源扫描与维护** | 联系人/生日扫描、常规提醒事项镜像、文档索引、记忆后台整理 | 后台基础设施维护，无需打扰用户 |
| **对话过程与低噪声事件** | 普通短回复（< 15s）、子代理分派（`delegation_accepted`）、工具步骤进度、用户主动取消（`cancelled`） | 仅在聊天时间线与活动页可见，绝不弹系统通知 |

> **历史清理要求**：随 Core 通知引擎落地，彻底移除旧版 iOS/macOS 中由 `Scheduler.swift` / `RulesEngine.swift` 主动扫描 HealthKit 步数与系统日历节日发通知的逻辑，并将 `enableStepReminders` / `aggregateCalendarNotifications` 等遗留开关从设置页下线。

### 3.2 四级重要性分级（仅白名单事件可进入）

所有白名单事件必须归类到以下四个明确等级，禁止“一刀切”全部弹窗：

| 等级 (`tier`) | 白名单事件 (`NotificationKind`) | 默认 OS 弹窗 | 默认提示音 | 写入收件箱 | 冷却与合并策略 |
| --- | --- | --- | --- | --- | --- |
| **`critical`** | 权限审批待确认（`approval_required`）、工具提问待回答（`question_pending`）、阻塞需要人工介入（`run_blocked`） | **开启**（仅当非当前聚焦会话） | **开启**（静默时段可配置静音） | 是 | 同会话同请求幂等去重；不因全局速率上限丢弃 |
| **`actionable`** | 多代理编排分支就绪待合并（`orchestration_ready_to_merge`）、后台长任务失败（`run_failed`）、用户显式创建的自动化执行失败（`automation_failed`） | **开启**（仅当非当前聚焦会话） | **关闭（静默横幅）** | 是 | 按 `collapse_key` 覆盖合并；同会话 60s 冷却 |
| **`digest`** | 后台长任务完成（耗时 ≥ 15s，`long_turn_completed`）、多代理编排全部完成（`orchestration_completed`）、用户显式创建且勾选提醒的自动化完成（`automation_completed`） | **默认关闭**（仅入收件箱；用户可开启聚合推送） | 关闭 | 是 | 60s 聚合窗口合并为单条摘要（如「3 项后台任务已完成」） |
| **`silent`** | 普通短回复（< 15s）、子代理分派（`delegation_accepted`）、中间工具/步骤进度、用户主动取消（`cancelled`） | **永不弹窗** | 关闭 | 否（仅聊天/活动时间线可见） | 不产生通知记录 |

---

## 4. 五重防骚扰决策管线（Anti-Spam Pipeline）

每条候选通知进入 Rust Core 后，按严格顺序通过以下 5 道闸门：

1. **语义等级过滤（Tier Gate）**
   - `silent` 直接丢弃；
   - 若用户关闭总开关或关闭对应 `tier` 开关，则 `should_alert_os = false`（`critical`/`actionable`/`digest` 仍保留在收件箱，不丢重要结果）。
2. **前台聚焦抑制（Foreground Focus Guard）**
   - 客户端在切换会话或前后台切换时上报轻量焦点状态（`app_focused: bool`、`active_conversation_id: Option<String>`，带 90s TTL）；
   - 若 `app_focused == true` 且事件归属 `active_conversation_id`，直接抑制 OS 弹窗与提示音（`should_alert_os = false`），用户已在页面内看到实时状态。
3. **幂等去重与 Collapse 合并（Dedupe & Collapse）**
   - 相同 `dedupe_key`（如 `approval:<request_id>`）完全幂等，不重复入箱也不重复推送；
   - 相同 `collapse_key`（如 `conv:<conversation_id>:completion`、`orch:<run_id>`、`auto:<automation_id>`）在活跃未读记录存在时，**原地更新**该记录的 `count += 1`、`updated_at_ms` 与聚合文案，并用同一 `collapse_key` 替换 OS 通知中心里的旧条目（macOS/iOS 传相同 `UNNotificationRequest.identifier`，Android 传相同 `tag`/`id`，Web 传相同 `Notification` `tag`）。
4. **滑动窗口冷却（Per-Scope & Global Cooldown）**
   - 同一 `collapse_key` 在冷却期内（默认 60 秒）只静默更新收件箱计数，不再次触发 OS 弹窗与响铃；
   - 全局非 `critical` 推送每分钟上限默认 2 条，超出部分自动降级为 `should_alert_os = false`（仅入箱）。
5. **静默时段（Quiet Hours）**
   - 支持按用户本地时区配置静默时段（如 `22:00`–`08:00`，默认关闭，用户可一键开启）；
   - 静默时段内所有非 `critical` 通知自动降级为静默入箱；`critical` 通知可选择静音展示或穿透。

---

## 5. 9 语言本地化契约（Core i18n）

- 收件箱持久化结构保存**语言无关的语义负载** + **按需渲染的本地化文本**：
  ```rust
  pub struct NotificationRecord {
      pub id: String,
      pub kind: NotificationKind,
      pub tier: NotificationTier,
      pub dedupe_key: String,
      pub collapse_key: String,
      pub conversation_id: Option<String>,
      pub run_id: Option<String>,
      pub count: u32,
      pub params: BTreeMap<String, String>, // e.g. { "title": "重构支付模块", "count": "3" }
      pub is_read: bool,
      pub created_at_ms: i64,
      pub updated_at_ms: i64,
  }
  ```
- Rust Core 内置完整的 **9 语言**（`zh-Hans`、`zh-Hant`、`en`、`ja`、`ko`、`de`、`es`、`fr`、`ru`）通知模板渲染器 `render_notification(kind, count, params, locale) -> (title, body)`：
  - 切换应用语言后，历史收件箱列表会**即时按新语言重新渲染**，不再永久残留创建时的旧语言英文文案；
  - 单元测试强制校验 9 种语言对全部 `NotificationKind`（单条 & 聚合多条）100% 覆盖且占位符一致。

---

## 6. 统一跨端接口与数据模型

### 6.1 Core 偏好配置 (`NotificationPreferences`)

```json
{
  "enabled": true,
  "tiers": {
    "critical": true,
    "actionable": true,
    "digest": false
  },
  "sound_for_critical": true,
  "long_task_threshold_secs": 15,
  "cooldown_secs": 60,
  "max_alerts_per_minute": 2,
  "quiet_hours": {
    "enabled": false,
    "start_hour": 22,
    "end_hour": 8,
    "allow_critical": true
  }
}
```

### 6.2 统一 API（WebHost HTTP + Daemon/FFI 同构）

| 操作 | Web/HTTP | Daemon / C ABI / JNI FFI |
| --- | --- | --- |
| 查询收件箱与未读数 | `GET /api/notifications?locale=...&unread_only=...&limit=...` | `notifications_list` |
| 标记已读 / 全部已读 | `POST /api/notifications/read` | `notifications_mark_read` |
| 删除 / 清空收件箱 | `DELETE /api/notifications/{id}` / `POST /api/notifications/clear` | `notifications_delete` / `notifications_clear` |
| 读取/更新通知偏好 | `GET /api/notifications/preferences` / `PATCH /api/notifications/preferences` | `notifications_preferences_get` / `notifications_preferences_patch` |
| 上报客户端焦点（防前台打扰） | `POST /api/notifications/focus` | `notifications_report_focus` |

---

## 7. 实施分阶段路线

1. **阶段 1（Rust Core 收口）**：实现 `nola_modules::notifications`（SQLite 收件箱、5 重防骚扰决策引擎、9 语言模板渲染与单测），暴露 WebHost + Daemon/FFI 统一接口，并在 `run_turn` / `core_agent_turn` / `orchestrator` / `automations` / `InteractionHub` 接入统一事件发射。
2. **阶段 2（各端薄适配与旧代码清理）**：
   - macOS：用 Core 接口替换 `MacNotificationHistoryRepository` 与 `MacRunNotificationService` 硬编码英文逻辑；
   - Web/Windows：接入 `GET/PATCH /api/notifications/*` 与 SSE `notification_dispatch`（带 `tag: collapse_key`），在设置页提供分级/冷却/静默时段控制；
   - iOS / Android：对接统一 FFI/Daemon 通知接口与 `collapse_key` 覆盖投递。
