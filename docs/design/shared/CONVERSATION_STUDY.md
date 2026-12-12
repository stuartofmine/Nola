# 从 Mac 到手机和 Web：让对话的起点保持稳定

2026-12-12 · 设计与实施记录，对照基线 2a39e449。沿用[视觉系统](DESIGN_SYSTEM.md)和[对话契约](CONVERSATION_UI_DESIGN.md)。前三节为客户端实拍，其余章节保留原型与设计依据。

[打开交互原型](../prototype/conversation-study.html) · [直接看回复](../prototype/conversation-study.html?page=reply&theme=dark) · [资料页](../prototype/conversation-study.html?page=library)

下载 HTML 可离线打开。点建议填入草稿，点发送预览固定样例，展开「已阅读」查看来源。右上角切换明暗。手机点左上角返回列表切页。附件、模型、权限、资料管理仅展示位置。示例不调用模型、不写数据库。

## 首轮实机与模拟器对照

左至右依次为 iOS 模拟器、Android 模拟器和手机宽度 Chrome。三端均使用真实客户端和隔离测试数据，截图按等高排列。iOS 已连接测试 Host，Android 展示未配置模型时的添加入口。Web 桌面见[浅色](figures/conversation-live-web-light.png)和[深色](figures/conversation-live-web-dark.png)。

![浅色客户端](figures/conversation-live-light.png)
![深色客户端](figures/conversation-live-dark.png)

- Web 统一欢迎区、消息与输入框的内容宽度，按容器而非屏幕决定建议列数。无模型时保留配置入口。跟随系统深色时底部导航选中项也使用深色材质。
- iOS 和 Android 共用中性画布与表面色。手机建议直接排在画布上，整行可点，字号增大时文字可换行。顶栏去掉三块独立底板，输入区只保留一层描边和焦点反馈。Android 平板欢迎区和输入区共用 760 dp 外框上限，Web 桌面上限 960 px。
- iOS 分开解码会话缓存总计和单次请求统计，避免新会话被历史读取错误遮住。真实 Host UI 测试验证中文标题、建议触控高度和草稿填入。

## 原生对话列表

[浅色实拍](figures/conversation-directory-light.webp) · [深色实拍](figures/conversation-directory-dark.webp)

左侧为 iOS，右侧为 Android。截图来自隔离测试环境，iOS 的 `ECHO_OK` 是测试服务返回的消息正文。

- 搜索保留在列表顶部，标题栏的筛选菜单可切换全部与待响应会话。启用筛选后，搜索框下方显示当前条件，轻点即可清除。
- 标题和时间同行，第二行优先展示草稿或运行状态。普通摘要去除常见 Markdown 标记，保留文件名、代码标识符和原消息。
- 当前会话用短线与字重标记。置顶与普通会话并存时，分为「已置顶」和「最近对话」。没有置顶时，普通会话无需额外标题。
- iOS 保留长按菜单、侧滑操作和专家分支。Android 可点时间下方的更多按钮或长按会话。

## 活动、资料与设置实拍

三列从左到右为 iOS 模拟器、Android 模拟器和手机宽度 Chrome。三行从上到下为活动、资料与设置。Web 沿用「信息」入口和使用记录。桌面 Web 的模型、能力库、专家与设置见[浅色对照](figures/pages-web-light.webp)和[深色对照](figures/pages-web-dark.webp)。

![活动、资料与设置浅色对照](figures/pages-live-light.webp)
![活动、资料与设置深色对照](figures/pages-live-dark.webp)

- 原生手机底栏采用短线标记当前页面，去掉悬浮胶囊。会话列表为空时优先提供新建入口，搜索和筛选在有内容或已启用筛选时显示。
- 活动页保留搜索、筛选与刷新操作，空状态直接显示在画布上。Web 仍保留独立的通知收件箱。
- iOS 和 Android 在资料入口旁显示分类数量，移除重复的总计卡片，仅在需要处理时显示异常提示。手机 Web 的说明可换行，箭头始终留在行内。
- 设置入口采用图标与分组行，模型、专家和能力库沿用各端的操作方式。Web 专家模板在窄屏内横向滚动，表单按容器宽度排列。390 px 视口下，页面宽度从 980 px 降至 390 px。
- 全局导航结构保持原样。下方原型里的消息工具摘要属于设计方向，尚未接入运行时。

### 原生手机二级页面

上下两排依次为 iOS、Android。每排从左到右为模型、专家、能力库。专家列表用头像和间距分行，能力条目将名称、图标和开关放在同一行，说明和操作分开排列。Android 模型和能力分类使用可横向滚动的文字标签，iOS 沿用系统分段控件。

[浅色页面](figures/mobile-details-light.webp) · [深色页面](figures/mobile-details-dark.webp)

## 初版原型与设计依据

Mac 最值得保留的是连续的阅读路径。用户从欢迎语移到输入框，发送后再读第一句，视线可以沿着相同的左边界移动。手机没有足够的横向空间呈现三张并排卡片，保留这种阅读路径比等比缩小卡片更重要。

![手机浅色，新对话、阅读与资料](figures/conversation-study-mobile-light.png)
![手机深色，同一组页面](figures/conversation-study-mobile-dark.png)

## 对照依据

仓库留存的 [Mac](../prototype/platform-captures/macos/chat.webp)、[iOS](../prototype/platform-captures/ios/chat.webp)、[Android](../prototype/platform-captures/android/chat.webp) 和 [Web](../prototype/web-windows/chat.webp) 截图展示了不同历史状态，不能当作同一版本的前后对比。例如 Android 旧图有四张截断的建议卡，当前代码已采用三项。下表按改动前源码判断，数值为布局约束，实际像素还受外层容器影响。

| 位置 | 观察 | 设计决定与代价 |
| --- | --- | --- |
| [MacPageChrome](../../../apps/macos/UI/MacPageChrome.swift) 与 MacEmptyConversationView | 正文上限 960，横边距 28。三项最小宽度 180，间隔 12。空间不足时纵排 | 保留同轴规则。长段落可提前换行，表格与代码可使用整列 |
| [Web 欢迎区](../../../apps/web/frontend/src/components/chat/ChatEmptyState.svelte) 和 [Chat](../../../apps/web/frontend/src/pages/Chat.svelte) | 欢迎区上限 740，消息列表 980，输入区外框 1020 且左右各留 24。建议按窗口 680 切列，侧栏会占用窗口宽度 | 用一个内容容器，宽度取 960 与可用宽度减 56 的较小值。按容器可用宽度 ≤620 切分组，面板打开时也适用。宽屏建议卡会变宽 |
| [iOS](../../../apps/ios/UI/Chat/ChatEmptyStateCard.swift) | 标题 30，紧凑行内部最小高度 58，上下再各加 14，行间 10。三项合计至少 278 pt | 去除外框和图标底板。默认行高至少 64 pt，允许增高，保留整行触控。用 SwiftUI 动态字体和 ViewThatFits 处理大字与分屏 |
| [Android](../../../apps/android/app/src/main/java/com/nola/ui/screen/chat/ChatScreen.kt) | 横边距 24 dp，单行卡圆角 18 dp，30 dp 图标底板另有边框。无模型时垂直内边距 96 dp | 采用三行可点击 Row 和细分隔。紧凑宽度横边距 18 dp，短屏优先显示配置入口。保留 BoxWithConstraints，按实际可用宽度换列 |
| 资料页 | Android 留存的浅色资料页把总数、分类数、空状态提示和入口同时展示，零值反复出现 | 数量跟随对应入口。只把可处理的异常提前，正常时整组隐藏。代价是少了汇总总数，详情仍可查统计 |

## Web 原型的阅读路径

![桌面新对话](figures/conversation-study-web-light.png)
![桌面回复](figures/conversation-study-web-dark.png)

| 区域 | 桌面 | 手机 |
| --- | --- | --- |
| 导航 | 48 高的单层工具栏，保留会话侧栏 | 使用原生返回与安全区，根页面保留平台导航。原型只展示与本次比较有关的入口 |
| 起点 | 标题 30，说明 15，下隔 24，三列间距 12 | 标题 27，说明 15，三项共用一个 18 圆角分组。标题和说明都可换行 |
| 阅读 | 正文 15，行高 1.8，段落小标题 19 | Web 与 Android 正文 16，iOS 使用 body 动态字体。表格在局部横滚 |
| 输入 | 与正文同宽，输入区圆角 24，只有输入区保留轻阴影 | 外边距 12，正文 18。附件与专家在左，执行器与发送在右。触控区 iOS 44 pt、Android 48 dp。长模型名先压缩，发送始终可达 |

普通回复直接排在画布上。外部执行器沿用「Nola ● Codex」署名，专家独享左侧强调条。成功的读取合并成一行可展开的来源摘要。审批、失败和待回答问题始终展开，保留操作和原因。发送建议只填草稿，显式确认后才发送。未配置模型时只显示配置入口，避免三个建议最终都跳向同一设置页。

## 颜色与验收

沿用 [tokens.json](../../../shared/design-tokens/tokens.json)。浅色画布 #F6F6F8，表面 #FFFFFF，正文 #111113、次文 #45454E 在画布上的对比分别为 17.5∶1、8.8∶1。深色画布 #000000，表面 #1C1C1E，正文 #F5F5F7、次文 #B8B8C2 在表面上的对比分别为 15.6∶1、8.6∶1。这里只计算纯色组合，透明材质须另测。

共享色板已采用 Mac 的次级文字、弱化文字、深色次级表面、抬升表面和边框颜色。Mac 模型页的推理强度选中项使用 `NolaSurfaceRaised`。运行 `python3 scripts/check_design_tokens.py` 可检查五端颜色映射与 72 项对比度。

1. 已验证 HTML 原型。Chrome 下 320×640、390×844、780×680、1440×900，三页面各两主题共 24 组，检查截图和页面、滚动区横向溢出。另走通建议填入、发送示例、展开来源。
2. 已核对 Web 共用列宽与移动端建议分组。后续重点核对侧栏和检查器同时打开、键盘弹起、200% 字号、德语长标题、中文输入法、键盘焦点和屏幕阅读顺序。保持九语言既有资源及权限入口。
3. 真实 Host 的 Chrome 端到端测试、iOS 与 Android 复杂文件场景均通过。iOS UI 测试覆盖四个根页面和模型、专家、能力库。另用模拟器核对原生明暗截图，Chrome 核对 320、390 和 1440 px。浏览器测试同时检查欢迎区与输入框对齐、信息列表行宽和底栏遮挡。
