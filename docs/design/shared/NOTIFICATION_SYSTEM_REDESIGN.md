> 本文适用于 Nola 2.0.0 及后续兼容版本。[接口与数据兼容策略](../../architecture/总体设计/VERSION_COMPATIBILITY.md)

# 通知系统（Core 统一决定，各端只负责显示）

更新：2027-01-02。本文说明 Nola 各端（macOS、iOS、Android、Web/Windows、CLI/Daemon）共用的通知系统：哪些事会提醒、由谁决定、各端怎样接入。

![通知中心与防骚扰策略桌面端原型](figures/notification-redesign-desktop-prototype.png)

![移动端活动与结果（数据 + 动作一体化）及通知设置原型](figures/notification-redesign-mobile-prototype.png)

---

## 1. 为什么由 Core 决定

过去每个客户端各有一套：自己的收件箱文件、标题表、去重记录、时段判断和开关。结果是同一件事在不同设备上说法不同、重复提醒，已读状态互不相通，等待批准的后台会话反而没有任何提醒。

现在只有一个收件箱，在 Core 的数据库里。客户端不再保存通知，也不判断该不该提醒。

---

## 2. 分工

```mermaid
flowchart LR
    Sources["产生通知的地方<br/>会话结束 / 等待批准或回答 / 无法继续<br/>协作任务 / 自动化 / 连接电脑上的回复"] --> Engine["Core 收件箱<br/>(nola-modules::notifications)"]
    Prefs["三个开关与免打扰时段"] --> Engine
    Engine -->|"变更序列里的 notifications"| Client["客户端"]
    Client -->|"notifications_take：正在看的会话、<br/>已显示的通知、上次取到的时间"| Engine
    Engine -->|"要显示的、要撤回的、角标数字"| Client
    Client --> System["系统通知"]
```

- **Core**：记录事件、合并、排除正在看的会话、处理免打扰、写好 14 种语言的标题和正文，并决定是否出声。
- **客户端**：听到 `notifications` 变化后调用 `notifications_take`，把返回的通知交给系统，撤回已处理的，更新角标。点开通知时标为已读并打开会话。
- **只属于这台设备的开关**只有一个：“在这台设备上显示通知”。它跟随系统权限，不影响收件箱和其他设备。

| 客户端 | 接入位置 |
| --- | --- |
| macOS、iOS | `shared/apple/Protocol/AppleNotices.swift` |
| Android | `apps/android/.../notifications/CoreNotices.kt` |
| Web、Windows | `apps/web/frontend/src/lib/notifications.ts`、`App.svelte` |

未读通知列在各端的“活动”页里，没有另外的通知中心。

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

> iPhone 早期版本每天早上扫描日历、生日和步数并发提醒，连同 `enableStepReminders`、`aggregateCalendarNotifications`、通知频率等开关已经删除。需要这类提醒时，可以建一个定时任务。

### 3.2 四级重要性分级（仅白名单事件可进入）

所有白名单事件必须归类到以下四个明确等级，禁止“一刀切”全部弹窗：

| 等级 (`tier`) | 白名单事件 (`NotificationKind`) | 默认 OS 弹窗 | 默认提示音 | 写入收件箱 | 冷却与合并策略 |
| --- | --- | --- | --- | --- | --- |
| **`critical`** | 权限审批待确认（`approval_required`）、工具提问待回答（`question_pending`）、阻塞需要人工介入（`run_blocked`） | **开启**（不在看该会话时） | **开启**（静默时段可配置静音） | 是 | 同会话同请求幂等去重；不因全局速率上限丢弃 |
| **`actionable`** | 多代理编排分支就绪待合并（`orchestration_ready_to_merge`）、后台长任务失败（`run_failed`）、用户显式创建的自动化执行失败（`automation_failed`） | **开启**（不在看该会话时） | **关闭（静默横幅）** | 是 | 按 `collapse_key` 覆盖合并；同会话 60s 冷却 |
| **`digest`** | 后台长任务完成（耗时 ≥ 15s，`long_turn_completed`）、多代理编排全部完成（`orchestration_completed`）、用户显式创建且勾选提醒的自动化完成（`automation_completed`） | **默认关闭**（仅入收件箱；用户可开启聚合推送） | 关闭 | 是 | 60s 聚合窗口合并为单条摘要（如「3 项后台任务已完成」） |
| **`silent`** | 普通短回复（< 15s）、子代理分派（`delegation_accepted`）、中间工具/步骤进度、用户主动取消（`cancelled`） | **永不弹窗** | 关闭 | 否（仅聊天/活动时间线可见） | 不产生通知记录 |

---

## 4. 怎样避免打扰

1. **分级**：`silent` 不记录。某一级被关掉后不再提醒，但仍列在“活动”里。
2. **正在看的会话**：客户端每次调用都带上屏幕上的会话（`shown_conversation_id`），该会话的通知直接算已读，不提醒。开始下一条消息或打开会话，也会把它的通知标为已读。
3. **合并**：同一件事（`dedupe_key`）只记一次；同一会话或同一自动化的后续结果更新原来那条并累加数量，系统里的旧通知被同一标识替换。
4. **间隔**：合并后的通知在 60 秒内不重复提醒；非紧急的提醒每分钟最多两条。
5. **免打扰**：时段内只显示需要处理的事，并且不出声。自动化照常运行。

连接电脑上的回复结束时，由提出请求的那台设备的 Core 记录通知，所以手机和 Mac 都会听到。

---

## 5. 语言

收件箱保存事件类型、数量和参数，不保存写好的句子。Core 在读取时按请求的语言生成 14 种语言的标题与正文，切换语言后旧通知也随之变化。设置页的文案在 `shared/localization/notices.json`，各端共用。

---

## 6. 接口

| 操作 | Web/HTTP | Daemon / C ABI / JNI |
| --- | --- | --- |
| 取要显示与要撤回的通知 | `POST /api/notifications/take` | `notifications_take` |
| 查询收件箱 | `GET /api/notifications` | `notifications_list` |
| 标为已读（一条、一个会话或全部） | `POST /api/notifications/read` | `notifications_mark_read` |
| 删除、清空 | `DELETE /api/notifications/{id}`、`POST /api/notifications/clear` | `notifications_delete`、`notifications_clear` |
| 读取、修改偏好 | `GET`、`PATCH /api/notifications/preferences` | `notifications_preferences_get`、`notifications_preferences_patch` |

`notifications_take` 的请求带 `since_ms`（上次返回的 `until_ms`）、`shown_conversation_id`、`showing`（系统里还在显示的标识）和 `locale`；返回 `alerts`、`withdrawn`、`until_ms`、`unread_count` 和 `badge`。`badge` 只计算没有被关掉的级别。

偏好只有三个级别开关和免打扰时段：

```json
{
  "tiers": { "critical": true, "actionable": true, "digest": false },
  "quiet_hours": { "enabled": false, "start_hour": 22, "end_hour": 8 }
}
```

旧版本的总开关 `enabled` 仍可读取，但不再起作用。
