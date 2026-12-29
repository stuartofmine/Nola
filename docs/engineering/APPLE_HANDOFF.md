# Apple 端交接说明

上一轮已在 Mac 上编译和验收。本文只列之后的改动，它们在 Linux 上完成，和 `cab949bd` 合并后没有用 Xcode 编译过。验收完成后请删除本文，并去掉 [README](README.md) 里的链接。

## 先编译

编译出错时先看这些文件：

- `shared/apple/Protocol/AppleCanonicalConversations.swift`（新类型 `AppleConversationShelf`）
- `shared/apple/Presentation/AppleGeneratedExternalAgents.swift`、`AppleGeneratedConceptIcons.swift`（生成的文件，确认已加入各 target）
- `apps/macos/Features/Chat/MacWorkspaceModel.swift`、`apps/macos/Services/MacCanonicalConversationRepository.swift`
- `apps/macos/Services/MacAssistantPreferences.swift`、`apps/macos/App/NolaMacApp.swift`、`apps/macos/UI/MacModelCenterView.swift`
- `apps/ios/UI/ChatConversationsSheet.swift`、`apps/ios/UI/IOSWorkspaceReadFacts.swift`、`apps/ios/LLM/WebAgentProvider.swift`、`apps/ios/Services/ConversationStore.swift`

合并时，iOS 的参数页、会话参数读取、工作台布局和 Mac 的上下文摘要都保留了 `cab949bd` 的写法，只换上了语义颜色、共用图标和圆角变量。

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

### 列表顺序

Bot、专家、数据源、自动化、消息渠道、技能和插件由 Core 按创建先后排列，新的在前。编辑或开关一项不会移动它。端上不要再按更新时间排序。

## 在界面上核对

浅色和深色都看。

macOS：

1. 右键会话可以归档和取消归档。Web 上置顶、归档后，Mac 侧栏跟着变。
2. 会话在 Mac 上打开时，用 Web 改它的模型、智能体和权限。Mac 显示新值，之后在 Mac 上再改设置、发消息都不报错。
3. 设置页打开时，用 Web 改外部智能体的默认模型，Mac 跟着变。
4. 在技能、Bot 和专家列表里开关或编辑一项，这一行留在原位。

iOS：

1. 旧版本在 iPhone 上归档过的会话，升级后仍在归档区，电脑上也能看到。电脑离线时，它们也不会回到列表里。
2. 自动归档的会话可以取消归档，而且不会马上又回到归档区。
3. 在“权限与数据”把默认权限改成谨慎，新会话的输入框旁边显示谨慎。
4. 标签栏、设置首页、工作台和会话工具的图标大小、粗细一致。
