# Apple 端交接说明

分支 `polish/core-sync-and-ui`。这一轮改动在 Linux 上完成，没有 Xcode。本文写给在 Mac 上接手的开发者或编码助手。验收完成后请删除本文。

## 要达到的目标

- 数据和规则尽量放在 Rust，一份数据只有一个来源。
- 应用里一处数据变了，其他打开的页面和会话要跟着变。例如改了模型的上下文长度，Bot 和会话要能看到；数据源更新了，会话也要能看到。
- 视觉向 macOS 版靠拢，图标各端共用。手机保留自己的布局，不照搬桌面。
- 架构有问题可以大改，也可以删代码。

## 现状

| 范围 | 状态 |
| --- | --- |
| Rust、Web、Windows 界面层 | 自动测试通过 |
| Android | 编译通过，主要页面在 JVM 上渲染检查过，没有上真机 |
| iOS、macOS | **没有完整编译过，界面没有看过** |
| Windows 原生程序、真实模型测试 | 没有运行 |

Swift 文件逐个做过语法检查。macOS 技能目录的核心代码在 Linux 上用替身单独编译并运行过，当时去掉了 `nonisolated` 标记，所以隔离错误只能由 Xcode 查出来。

## 第一步：编译

```sh
git fetch origin && git switch polish/core-sync-and-ui && git pull
rustup target add aarch64-apple-darwin aarch64-apple-ios aarch64-apple-ios-sim
./scripts/build_apple_core.sh

xcodebuild build-for-testing \
  -project apple/Nola.xcodeproj -scheme NolaMac -configuration Test \
  -destination 'platform=macOS,arch=arm64' ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO

xcodebuild build \
  -project apple/Nola.xcodeproj -scheme Nola \
  -destination 'generic/platform=iOS Simulator' ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO
```

无签名构建 macOS 时用 `-configuration Test`，以免覆盖 Debug 的签名和 Keychain。

先修编译错误，再看界面。最可能出错的是 Swift 隔离：主要的应用 target 默认 `MainActor`，在后台任务里用到的类型需要标 `nonisolated`。先看这些文件：

- `shared/apple/Protocol/AppleCoreChanges.swift`（新文件，变动通知）
- `apps/macos/Services/MacBuiltInSkillRegistry.swift`、`MacExtensionsService.swift`、`MacCanonicalConversationRepository.swift`
- `apps/macos/Features/Chat/MacAgentRoomsView.swift`、`MacWorkspaceModel.swift`
- `apps/ios/Services/IOSApplicationRuntime.swift`、`ContextManager.swift`、`URLFetcherService.swift`

## 改动怎么工作

### 变动通知

SQLite 触发器记录变动，`crates/nola-types/src/changes.rs` 把数据表对应到主题。Apple 端由 `AppleCoreChanges` 读取，页面这样订阅：

```swift
.onCoreChange([.models, .agents]) { reload() }
```

本应用写入后立即读取，其他进程的写入最多约 1.5 秒后读到。主题名要和 Rust 的 `ChangeTopic` 一致。

自动刷新时要遵守三条：

- 不覆盖用户还没保存的编辑。
- 不禁用控件，不抢焦点。
- 不要在页面里再写一套轮询。

### 译文

内置专家和技能的译文随 Core 记录的 `localized` 字段下发，只用于显示。保存、提及和请求仍用原来的英文。用户改过名称或说明后，Core 会去掉译文。

- Core 自带的技能：`crates/nola-modules/src/skills/builtin_summaries.json`
- Mac 自带的 28 个技能：`apps/macos/Resources/NolaBuiltInSkills.bundle/localized.json`，由 Mac 同步给 Core

### 图标

源文件在 `assets/icons/*.svg`。修改后运行 `python3 scripts/generate_ui_icons.py`，不要手改 `shared/apple/SharedAssets.xcassets` 里生成的文件。设计变量同理，用 `scripts/generate_design_tokens.py` 生成。

## 第二步：在界面上核对

浅色和深色都看，另外用德语或俄语看一遍长文字。

macOS：

1. 技能页列出 28 个 Mac 技能和 7 个 Core 自带技能。后者能查看和开关，不能编辑，也没有“移除”。
2. 技能名称和说明显示当前语言的文字，不是 `nature-polishing` 这类代号。
3. 重复打开技能页不会每次都重新同步目录。
4. Bot 编辑页的模型改成了选择器。删除或停用该模型后，出现“模型不存在”的提示。
5. 其他客户端新建、改名或删除会话后，侧栏跟着更新，当前会话和草稿不丢。

iOS：

1. 改模型的上下文长度后回到会话，用量随之更新。
2. 数据源变动后，会话、数据源页和自动化页都更新。
3. Bot 或专家改名后，列表和 @ 提及都显示新名字。
4. 会话列表的预览由 Core 生成，是一行纯文字。
5. 编辑个人记忆时，没改过的多行记忆保持原样，不被拆开。
6. 逐页对照 macOS 的风格检查间距、圆角和图标。这一轮 iOS 主要改了数据同步，**界面打磨做得少**，这里还有不少工作。

自动刷新的核对方法：打开一个表单，输入一半，再从另一个窗口或客户端改同一条数据，确认输入没有丢失。

## 第三步：检查

```sh
python3 scripts/localization_coverage.py
python3 scripts/check_design_tokens.py
python3 scripts/generate_command_contract.py --check
cargo test -p nola-app --test real_runtime_e2e
git diff --check
```

iOS 测试用 `scripts/run_client_tests.sh`，用法见文件开头。`localization_coverage.py` 需要 Node 在 `PATH` 中，否则会误报 Web 和 Windows 失败。`check_docs.py`、`check_source_layout.py` 和 `check_portable_paths.py` 在这一轮之前就不通过，不用当成新问题。

## 约定

- 验证走真实的端到端流程，不加孤立的 mock 单元测试。
- 数据格式只做兼容性新增，不改已有字段的含义。
- 业务规则写进 Rust，不在 Swift 里再写一份。
- 编译没通过前不要合并到 `main`。
