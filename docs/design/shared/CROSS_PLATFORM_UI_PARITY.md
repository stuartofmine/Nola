> 本文适用于 Nola 2.0.0 及后续兼容版本。[接口与数据兼容策略](../../architecture/总体设计/VERSION_COMPATIBILITY.md)

# Cross-platform UI and model configuration parity

Status: implementation in progress. This checklist is a completion gate, not a
claim that current clients already satisfy it.

Current interaction (checked 2026-12-07) is defined by [conversation design](CONVERSATION_UI_DESIGN.md), [reply attribution & external agents](REPLY_ATTRIBUTION_AND_EXTERNAL_AGENTS.md), [inline inspector behavior](CONVERSATION_INSPECTOR.md) and [client configuration ownership](../../architecture/模块/13-客户端投影/CLIENT_INTERACTION_AND_CONFIGURATION.md). “Parity” here means equivalent product semantics, permissions, data scope, and recovery; it does not require identical page composition. Phone starts with conversation browsing and separates activity, library and settings; desktop uses a single 48px bar, independent sidebar, and a right-side work inspector. Current visual prototypes are maintained under `docs/design/shared/figures/`.

The current Web conversation uses Svelte components (`apps/web/frontend/src/pages/Chat.svelte`), with one mounted model/settings owner and responsive drawers. Historical template-migration notes are archived below. This does not prove every product route or every provider workflow is complete.

Current deltas include declared native effort menus, one mobile composer surface, inline independent inspector sections, prompt-template controls in model settings on Mac/iOS, themed focus/hover states, and cancellable native/browser navigation. Platform limits are documented in the configuration ownership contract; do not mark a parity checkbox complete merely because shared Core tests pass.

## Product contract

Mac is the desktop interaction reference. Web must expose equivalent product
information, actions, configuration scope, defaults, validation, and execution
semantics, while using the accepted responsive composition in the current
prototype. Mobile adapts navigation to conversation-first work and
conversation browsing; it does not copy the desktop three-column shell.
Browser restrictions must be explained with an equivalent supported action;
silently hiding functionality is not parity. iOS and Android adapt navigation and
touch targets, not the underlying model or permission semantics.

The visual direction follows the restrained system typography, neutral surfaces,
consistent spacing, outlined icons, and accessible hierarchy described in
https://developers.openai.com/plugins/concepts/ui-guidelines . Nola retains its
identity; OpenAI branding and host-specific widget behavior are not copied.

## Required implementation and acceptance

- [ ] [Unified conversations and saved Agents](MULTI_AGENT_NAVIGATION.md): one
      conversation identity/history/composer for single and multiple participants;
      no separate Room destination or public Context conversations.
- [ ] One New conversation action (including its keyboard/menu equivalents),
      with participants selected in the unified draft. Assistant navigation and
      create/save/edit/archive/pinning only manage configuration, never open chat.
      Separate history filtering, unsent drafts without empty sessions,
      in-place participant changes, and
      immutable per-participant configuration snapshots with explicit updates.

- [x] Model center: Local / API / External Agents (with live usage/quota & refresh), consistent page header and action hierarchy.
- [ ] Svelte migration: chat, model center, overview, data sources, capabilities,
      automations, results, settings and authentication; build/packaging and
      client routing preserve Rust authentication and authorization boundaries.
- [ ] API endpoints: name, URL, credentials, explicit wire protocol, enabled state,
      model discovery, ordering, validation, save/cancel, and deletion confirmation.
- [ ] Model profiles: identity, display name, priority, allowed uses, sensitive-data
      opt-in, parameters, declared thinking capability, and availability state.
- [ ] Protocol-aware thinking: Responses declared efforts; other protocols map
      presets to actual effort/budget. No prompt rewrites or invented capability.
- [ ] Sparse per-conversation/per-model overrides win over model/global defaults;
      zero is explicit. Inheritance, reset, persistence, and scope are visible.
- [ ] Effective settings freeze at submission and reach the actual provider request
      in local and connected-host execution on all platforms.
- [x] Composer: Liquid Glass floating surface with explicit TextKit 1 high-contrast text (macOS 15+ safe), aligned hint/caret, IME composition safety, external-agent quota pill, permission/thinking footer; transcript is the sole location for streaming output.
- [ ] Overview: expanded sections, useful model/workspace actions, compact context
      usage, friendly sandbox name without exposing internal paths.
- [ ] Files: PDF and common document preview, clear unreadable/unsupported errors,
      security-scoped lifetime where applicable, safe browser-host authorization.
- [ ] Markdown: tables, math, code, emphasis, long paths, wrapping, and spacing.
- [ ] Lifecycle: progress, permissions, cancellation, errors, retry, scroll anchor,
      conversation switching, restore and relaunch preserve canonical state.
- [ ] Consistent neutral surfaces, spacing, typography, focus, contrast, dark mode,
      reduced motion, text scaling, localization, and narrow-width layout.

Each row requires executable behavioral coverage and observed rendered UI on
the affected platform. Request semantics require captured HTTP assertions, not
only view snapshots. Web/Mac parity requires matched fixtures and actions.
Window-level conversation acceptance follows VISUAL_ACCEPTANCE_CONTRACT.md.

## 当前逐页验收补充（2026-11-09）

设置分类入口使用主题语义色提供悬停、按下和足够内边距；嵌入式页面沿用宿主导航标题及转场。数据刷新不插值整页文本换行。共享组件的静态文案和动态状态都必须进入各客户端的本地化覆盖检查。

资料页的返回操作保留实际来源：从设置进入返回设置，从信息入口进入返回信息；显示返回标签和系统返回使用相同路径，不清除来源页面来硬编码目标。清单读取或保存回执不完整时保留编辑状态并显示可恢复错误；未确认保存不自动重复提交。

本轮覆盖、失败记录和未验证的平台边界见逐页验收记录（本地工作记录，不随仓库分发）。该记录不把所有验收清单勾选为完成。

## 历史证据

此前日期化进度、旧模板运行时差距和验证流水已移入历史证据（本地工作记录，不随仓库分发）。不再把其中“下一步”当作现行待办。

## 跨平台一致性补齐（2026-12）

| 能力维度 | Web / Windows | macOS | iOS | Android |
|---|---|---|---|---|
| **多宿主机名录** | Web 访问单/多宿主机独立会话 | `MacRemoteHostConfigurationStore` 多宿主机切换/重命名/移除 + 独立 Keychain | `IOSPairedHostRoster` 多宿主机切换/重命名/移除 + 独立 Keychain | `WebHostRoster` 多宿主机切换/移除 + 独立 Keystore |
| **宿主机模型与目录可见** | 聊天目录胶囊 + 目录浏览器 + 设置页配置默认/共享根目录 | 连接设置展示宿主机模型/目录 + 目录浏览切换弹窗 | 模型页展示宿主机模型/目录 + 聊天栏目录胶囊与底部选择弹窗 | 模型页展示宿主机模型/目录 + 聊天栏目录胶囊与底部选择弹窗 |
| **A2UI 渲染入口** | 仅消息内联（`ChatMessageItem`） | 仅消息内联（`MacMessageReferencedSurface`） | 仅消息内联（`IOSCanonicalMessageSurface`） | 仅消息内联（`CanonicalUiReference`） |
| **文档附件解析** | PDF / DOCX / PPTX / XLSX / XLS / ODS / ODT / RTF / DOC | 本地 PDF(+OCR) / DOCX / PPTX / XLSX / RTF / ODT / DOC | 本地 PDF(+OCR) / DOCX / PPTX / XLSX + Host 兜底 | 本地 PDF / DOCX / PPTX / XLSX + SAF 魔数识别 + Host 兜底 |
| **布局与交互打磨** | 移除 `content-visibility: auto` 裁切用户悬浮操作；错误条自动换行 | 主按钮与权限卡高对比度；分栏工具栏防挤压；移除嵌套滚动 | 移除 3 处贪婪嵌套 `ScrollView`；QuickLook 关闭按钮；双行恢复条 | 对话框 `.imePadding()`；Slider 权重与关闭按钮 |
| **9 语言覆盖** | 9 语种自动单测全覆盖 | 9 语种 `Localizable.xcstrings` | 9 语种 `.lproj/Localizable.strings`（`plutil -lint` 通过） | 9 语种 `values-*/strings.xml` |
| **统一状态快照与控制面** | `GET /runtime-snapshot` + `PATCH /runtime-state`（`ConversationSnapshot` v1） | `conversation_runtime_snapshot` + `conversation_control_patch` | `conversation_runtime_snapshot` + `conversation_control_patch` | `conversation_runtime_snapshot` + `conversation_control_patch` |
| **回复归属区分（Reply Attribution）** | `Nola ● <Agent>`（无左侧引用竖条）+ 专家左侧竖条与玻璃胶囊 | `AppleReplyAttributionHeader`（`Nola ● <Agent>` 无竖条 + 专家竖条）+ 规范投影持久化解码 | `AppleReplyAttributionHeader` + `IOSConversationProjectionV1` 解码渲染 | `ReplyAttributionHeader`（`Nola ● <Agent>` 无竖条 + 专家竖条） |
| **外部代理隔离与用量查询** | `chat_sse.rs` 真 CLI 执行器 + 模型中心外部代理用量卡片（`GET /api/execution-backends/usage`） | `run_turn.rs` 真 CLI 执行器 + 模型中心「外部代理」标签页（进度条/Credits）+ 输入框额度胶囊 | `execution_backends_usage` 只读命令注册 | `execution_backends_usage` 只读命令注册 |
| **Liquid Glass 与 macOS 15 兼容** | Fresnel 高光边缘 + 染色玻璃胶囊 | macOS 26 `.glassEffect` + macOS 15 `legacyGlassBody` + 显式 TextKit 1 输入框与代码预览 | 原生 Liquid Glass 与无障碍降级 | Material 3 染色玻璃胶囊与 Fresnel 描边 |
| **桌面顶栏与三区右侧检查器统一（2026-12-15）** | 顶栏直出 `运行中本地模型图标` + `会话内搜索` + `权限/工具集` + `任务/产物/上下文` 三分段（无双层标题栈）；上下文区补齐长期记忆/检索开关、置顶统一色板环图与分段知识面板；任务区补齐参与者与专家子会话；产物区分离附件与工作区审阅 | 唯一 48px 顶栏（含全局运行中本地模型状态图标）+ 三区独立检查器（基准实现） | 移动端底部面板/原生导航 | 移动端底部面板/原生导航 |
| **本地模型全链路体验（2026-12-15）** | 默认 `256K` / 最低 `64K` 上下文；多模型并发下载不置灰其他按钮；`llama.cpp` 异步真进度条与错误透传；测试页显式关闭/返回钮 + 就近运行/启动并测试钮；顶栏运行中图标一键停止 | 同右（`256K` 默认 / `64K` 最低、并发下载队列、`llama.cpp` 进度与卸载确认、顶栏运行态图标一键停止、测试页支持模型选择与复制输出、消除硬编码中文） | 同 Core `256K`/`64K` 契约 + 等宽进度 | 同 Core `256K`/`64K` 契约 + 应用级并发下载 + 选中即启 |
| **Web 对话页高性能渲染（2026-12-15）** | 零同步按键重排、内存缓存快捷键偏好、草稿 PATCH 不覆写 `runtimeSnapshot`、合成层单时钟流式动画、Markdown 稳定块与尾块物理分离、检查器按需计算与节流、切会话非阻塞 | 原生 TextKit 1 + 增量追加渲染 | 原生增量渲染 | Compose 稳定 Key + 增量渲染 |
