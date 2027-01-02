# Apple 端交接说明

上一轮已在 Mac 上编译和验收。本文只列之后的改动，它们在 Linux 上完成，和 `2f3cf332` 合并后没有用 Xcode 编译过。验收完成后请删除本文，并去掉 [README](README.md) 里的链接。

## 先编译

编译出错时先看这些文件：

- `shared/apple/Protocol/AppleCanonicalConversations.swift`（新类型 `AppleConversationShelf`）
- `shared/apple/Presentation/AppleGeneratedExternalAgents.swift`、`AppleGeneratedConceptIcons.swift`（生成的文件，确认已加入各 target）
- `apps/macos/Features/Chat/MacWorkspaceModel.swift`、`apps/macos/Services/MacCanonicalConversationRepository.swift`
- `apps/macos/Services/MacAssistantPreferences.swift`、`apps/macos/App/NolaMacApp.swift`、`apps/macos/UI/MacModelCenterView.swift`
- `shared/apple/Presentation/AppleIdentityColor.swift`、`AppleBotIdentity.swift`、`AppleAgentRoomsView.swift`，`shared/apple/Protocol/AppleAgentRoom.swift`、`AppleAgentRoomService.swift`（颜色改由 Core 提供）
- `apps/ios/UI/DataSourcesView.swift`、`ScheduledActionsView.swift`、`SettingsView.swift`、`Chat/IOSAgentRoomsView.swift`（标题栏和选色）
- `apps/ios/UI/ChatConversationsSheet.swift`、`apps/ios/UI/IOSWorkspaceReadFacts.swift`、`apps/ios/LLM/WebAgentProvider.swift`、`apps/ios/Services/ConversationStore.swift`

合并时，iOS 的参数页、会话参数读取、工作台布局和 Mac 的上下文摘要都保留了 `2f3cf332` 的写法，只换上了语义颜色、共用图标和圆角变量。

## 改动怎么工作

### 置顶和归档

会话放在列表哪一区由 Core 决定，规则在 `crates/nola-types/src/presentation.rs` 的 `ConversationShelf`：

- 置顶和归档互斥。
- 归档后又收到用户的新消息，会话自动回到列表。
- 取消归档会重新计算闲置时间，不会马上又被自动归档。

Apple 端读 `summary.shelf`，用 `isFiled(days:active:)` 判断是否显示在归档区。修改时只发一项 `AppleConversationShelf.Change`。以前 iPhone 把归档记在本机，现在会在打开会话列表时逐条交给 Core。电脑不在线的会话留到下次再交。

Mac 保存会话其他设置时不再带上置顶状态，否则会撤销别处刚做的置顶。

### 其他客户端改了打开中的会话

`MacWorkspaceModel.followConversationDirectory` 现在也接收模型、智能体和权限的改动。会话正在运行，或本机还有未保存的修改时，先不接收，下次读取再处理。

### 默认设置

- 外部智能体启用了哪些模型、默认模型和思考强度，由 Core 的 `assistant_defaults` 保存。Mac 原来存在 `UserDefaults` 里的值会迁移一次。
- iOS 新会话的权限默认跟随“权限与数据”里的设置。在草稿里改权限，只影响这条会话。

### 图标

源文件在 `assets/icons/*.svg`。修改后运行 `python3 scripts/generate_ui_icons.py`，不要手改 `shared/apple/SharedAssets.xcassets` 里生成的文件。设计变量同理，用 `scripts/generate_design_tokens.py` 生成。

概念用哪个图标由 `assets/icons/concepts.json` 决定，生成到 `shared/apple/Presentation/AppleGeneratedConceptIcons.swift` 的 `NolaConcept`。Mac 的设置分类和检查器、iOS 的标签栏、设置首页、工作台和会话工具已改用它，例如 `NolaConcept.bots.image.frame(width: 19, height: 19)`。Mac 侧栏和系统菜单仍用 SF Symbols。请核对这些图标的大小和粗细，这里没有编译过。

### 外部智能体

Codex、Claude Code 等 10 种智能体的名称、别名和颜色只写在 `crates/nola-types/src/external_agents.rs`。修改后运行 `python3 scripts/generate_external_agents.py`，它会生成 `shared/apple/Presentation/AppleGeneratedExternalAgents.swift`。界面用 `NolaExternalAgent.find(id)` 取名称和颜色，选择器用 `NolaExternalAgent.all`，不要再写 `switch`。

### 颜色和圆角

错误、警告、成功不再用系统的 `.red`、`.orange`、`.green`：iOS 用 `DesignTokens.dangerColor` 等，Mac 用 `MacDesignColor.danger` 等，两端共用的文件用 `Color("NolaDanger")` 等。iOS 的圆角改用 `DesignTokens.radius_*`，原来零散的 7、9、11、13、14 归到了最近一级。请浏览一遍 iOS 工作台、Bot、模型和通知页，确认嵌套卡片的圆角合适。

### Bot 和专家的颜色

颜色由 Core 保存并给出，共 8 种，定义在 `crates/nola-types/src/identity_color.rs`。没选过颜色的 Bot 或专家，由 Core 按 ID 固定分配一种，所以各端看到的一样。

- Core 只给颜色名，字段都叫 `color`：Bot、专家、专家模板和会话成员都有。用 `AppleIdentityColor(core:)` 取色值，不要在端上另算。色值写在 `shared/design-tokens/tokens.json` 的 `identityColor`，由 `scripts/generate_design_tokens.py` 生成 `AppleIdentityColor.swift`。
- 修改颜色时把 `color` 传给 Core。原来存在本机的专家颜色不再读取，也不迁移，用户需要重新选一次。
- 选色控件只有一个：`AppleAgentRoomsView.swift` 里的 `AppleIdentityColorPicker`，Mac 和 iPhone 的 Bot、专家编辑页都用它。
- `AppleExpertAppearance.swift` 改名为 `AppleBotIdentity.swift`，删除了 `IOSExpertPresentation.swift`。

### iPhone 的标题栏

“新建”统一放在导航栏右侧，页面里不再重复放按钮。没有内容时，自动化页只在页面中间显示带文字的按钮。

- 自动化：`ScheduledActionsView.swift`，标识 `scheduled.create`。
- 数据源：`DataSourcesView.swift`，标识 `data.center.add`，在刷新按钮旁边。
- 页面名称和 Mac 一致：“自动化中心”和“专家”。

### 列表顺序

Bot、专家、数据源、自动化、消息渠道、技能和插件由 Core 按创建先后排列，新的在前。编辑或开关一项不会移动它。端上不要再按更新时间排序。

### 新的会话命令

`/review`、`/init`、`/fork`、`/rename`、`/archive` 由 Core 执行，菜单在生成的 `CoreComposerCatalog.swift` 里。`/fork` 返回动作 `open_conversation`，`argument` 是新会话的 ID：

- Mac 在 `MacConversationCanvas.swift` 里打开副本，iOS 在 `ChatView.swift` 里发送 `.nolaOpenChatTab`。
- 在远程电脑的会话里运行时，两端只显示结果文字，不自动打开副本。

### 命令合并

命令只在 `crates/nola-types/src/commands.rs` 定义一次，`CoreComposerCatalog.swift` 由它生成，不要手改。重复的命令已合并，旧名字输入后仍然有效，但枚举里没有了：

| 删除的枚举值 | 改用 |
| --- | --- |
| `.command` | `.help` |
| `.clear` | `.new` |
| `.config` | `.status` |
| `.allow` | `.permissions` |
| `.agent` | `.experts` |
| `.goals` | `.goal` |
| `.jobs` | `.tasks` |
| `.history` | 已删除 |

- 是否由 Core 执行、回复期间能否使用、参数提示都来自生成的 `metadata`，不再手写。
- 菜单里选中命令：参数写成 `<…>` 的先填入输入框，其余直接执行，Tab 总是填入。
- Mac 上 `/help` 打开命令菜单，iPhone 上显示文字列表。iPhone 的命令菜单仍然关闭。
- 输入框里已有文字时点 `/` 按钮，菜单只列能带参数的命令，选中后把命令放到文字前面，原文不丢。
- 命令的图标在 `ExpertMention.swift` 的 `symbol(for:)`。增加命令后这里会编译报错，补上图标即可。

### 提前结束的回复

Core 新增两种 `stop_reason`：`empty_reply`（模型没有返回内容）和 `interrupted`（Nola 在回复完成前退出）。Apple 端目前显示通用的“未完成”。Web 的文案在 `apps/web/frontend/src/lib/locales/chatPage.ts`，需要时可以照搬。

## 在界面上核对

浅色和深色都看。

macOS：

1. 右键会话可以归档和取消归档。Web 上置顶、归档后，Mac 侧栏跟着变。
2. 会话在 Mac 上打开时，用 Web 改它的模型、智能体和权限。Mac 显示新值，之后在 Mac 上再改设置、发消息都不报错。
3. 设置页打开时，用 Web 改外部智能体的默认模型，Mac 跟着变。
4. 输入 `/fork`，副本自动打开。`/rename` 和 `/archive` 之后侧栏立即更新。
5. 在技能、Bot 和专家列表里开关或编辑一项，这一行留在原位。
6. 输入 `/allow`，菜单显示 `/permissions`；按 Enter 打开权限面板。输入 `/help` 后菜单打开，继续打字可以筛选。
7. 先写一段文字，再点 `/` 按钮选 `/rename`，输入框变成“/rename 加原来的文字”。
8. 在 Mac 上改一个 Bot 和一个专家的颜色，Web 上的头像和回复颜色跟着变。反过来也一样。

iOS：

1. 旧版本在 iPhone 上归档过的会话，升级后仍在归档区，电脑上也能看到。电脑离线时，它们也不会回到列表里。
2. 自动归档的会话可以取消归档，而且不会马上又回到归档区。
3. 在“权限与数据”把默认权限改成谨慎，新会话的输入框旁边显示谨慎。
4. 标签栏、设置首页、工作台和会话工具的图标大小、粗细一致。
5. 输入 `/fork`，副本自动打开。`/rename` 和 `/archive` 之后会话列表立即更新。
6. 输入 `/help` 并发送，显示命令列表。输入 `/permissions cautious` 并发送，输入框旁边的权限变成谨慎。
7. 自动化和数据源页：右上角有“新建”，点开正常。自动化为空时，右上角没有按钮，中间的按钮可用。
8. 专家编辑页选色后保存，列表、聊天里的专家回复和 Mac 上都是新颜色。
