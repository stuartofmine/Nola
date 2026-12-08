# Nola

本地优先的个人 AI 助理，包含 macOS、iOS、Android、Windows、Web 与终端客户端。

[English](README.md) · [公开源码](https://github.com/stuartofmine/Nola) · [下载](https://github.com/stuartofmine/Nola/releases) · [文档](docs/README.md)

## 功能

Nola 将对话、模型连接、本地工作区、工具执行、记忆、多代理编排与低噪音通知/活动中心整合在同一个应用中。各端共享单一权威 Rust Core，并各自拥有原生界面、系统权限与生命周期；全端完整支持 9 种语言（简体中文、繁体中文、英文、日文、韩文、德文、西班牙文、法文、俄文）。

CLI 可以通过带认证的本地 HTTP 服务，为 Web 和远程客户端提供 Host 能力。

### 外部代理、模型配置与官方账号接入

- **外部代理统一收敛到 Core**：Rust Core 维护唯一的外部代理权威注册表，统一支持 **Codex**、**Claude Code**、**Antigravity（`agy`）** 与 **OpenCode**，提供并行发现、基于文件指纹的 CLI 版本缓存、真实配额探测（Codex、Claude 与只读 `agy usage --json`）、动态模型与思考强度发现、实测 CLI 参数透传以及按操作系统区分的官方安装命令。
- **全端统一输入栏运行时胶囊**：在输入栏通过 1 枚紧凑胶囊一键切换执行引擎（Nola 或外部代理）、模型与思考强度（支持 `low` 至 `max`/`ultra`），桌面端（Web / macOS）采用弹簧浮层，移动端（iOS / Android）采用半屏 Bottom Sheet；`/models` 同步提供外部代理卡片、配额进度条与可展开模型列表。
- **官方合规协议**：**Sign in with ChatGPT** 采用 OpenAI 官方 OAuth 2.0 + PKCE（`chatgpt.tokens.use.direct` → `api.openai.com/v1`）本机专属订阅通道；**Antigravity** 通过官方 `agy acp` 协议与未修改的官方 `agy` CLI 运行。

### 专家、编排与通知中心

- **专家与混合 DAG 编排**：提供代码编写、代码审查、测试、私人秘书、画师、PPT 制作和论文写作七个起始角色，支持独立绑定模型、思考强度、工具包以及外部执行引擎（Codex / Claude Code / Antigravity / OpenCode），并支持 git worktree 隔离与合并/丢弃审阅；在图形输入框使用 `@` 即可调用。详见[专家交互设计](docs/design/shared/MULTI_AGENT_NAVIGATION.md)与[专家配置与提及](docs/design/shared/EXPERT_MENTIONS.md)。
- **低噪音通知与统一活动视图**：Rust Core 统一管理严格白名单通知引擎（拦截健康统计/节日/日历等被动噪音，4 级优先级、5 阶段防骚扰、9 语言实时渲染），并与多代理编排结果融合为桌面端与移动端统一的数据 + 内联操作视图。详见[通知系统重设计](docs/design/shared/NOTIFICATION_SYSTEM_REDESIGN.md)。

## 下载

从 [GitHub 发行页](https://github.com/stuartofmine/Nola/releases) 选择安装包或压缩包。发行页列出了可下载的平台、签名状态和校验值。

使用 Linux CLI 和 Web 客户端时，请完整解压，在解压后的目录中运行以下命令。

```sh
./nola --version
./nola --help
./nola web --host 127.0.0.1 --port 5001
```

开始对话前，先配置模型连接并选择已声明的模型。凭据只保存在本地配置或平台凭据存储中，不应提交到源码仓库。

## 架构

[中文架构指南](docs/architecture/README.md) · [English architecture guide](docs/architecture/README.en.md)

| 组件 | 实现 | 职责 |
| --- | --- | --- |
| macOS · `apps/macos/` | SwiftUI / AppKit | 原生桌面客户端与平台 Host 集成 |
| iOS · `apps/ios/` | SwiftUI | 移动客户端与 iOS 系统能力 |
| Android · `apps/android/` | Kotlin / Compose | 移动客户端、JNI 集成与 Android 系统能力 |
| Windows · `apps/windows/` | Tauri 2 / WebView2 / Svelte | 桌面客户端与受控本地 Host 集成 |
| Web · `apps/web/frontend/` | Svelte / TypeScript | 由 Rust Host 提供服务的浏览器界面 |
| 统一 Rust 工作区 · `crates/` | 8 个 Rust crate（`nola-types`、`nola-store`、`nola-llm`、`nola-tools`、`nola-mcp`、`nola-engine`、`nola-modules`、`nola-app`） | 统一 `nola` 单一可执行文件（CLI、TUI、本地 HTTP/Web Host、后台守护进程）以及 C ABI / JNI FFI 核心库 |
| Apple 共享代码 · `shared/apple/` | Swift | 共用展示组件与协议代码 |

各原生客户端拥有自己的界面；macOS App 不是 CLI 的外壳。统一 `nola` 宿主机二进制与移动端嵌入式 FFI 核心编译自同一 `crates/` 工作区，共用同一套 SQLite WAL 存储、Agent 引擎与工具/模块契约。远程 Host 访问需要认证和明确授权。

## 从源码运行

需要稳定版 Rust 和 Node.js 24 或更新版本。Apple 客户端需要 Xcode；Android 还需要 JDK 21、Android SDK/NDK、Rust Android targets 和 `cargo-ndk`；Windows 需要对应的原生工具链。

Windows x64：在 apps/windows 下运行 npm run dist:x64 构建 CPU 安装包，或者运行 npm run dist:x64:cuda 构建 NVIDIA CUDA 安装包。CUDA 包自带固定版本的 llama.cpp 和运行库，使用时只需要兼容的 NVIDIA 驱动，无须另装 CUDA Toolkit。在运行 Nola 的本机打开「模型 → API 模型 → 账户与客户端接入 → ChatGPT」，即可授权符合资格的 ChatGPT 订阅。此授权独立于 OpenAI API 密钥与 Codex 登录，仅限本机使用，不通过模型网关转发。

在仓库根目录执行：

```sh
npm --prefix apps/web/frontend ci
npm --prefix apps/web/frontend run build
cargo build --locked -p nola-app --bin nola
./target/debug/nola --help
./target/debug/nola web --host 127.0.0.1 --port 5001 --web-root "$PWD/apps/web"
```

也可运行 `./dev.sh` 执行上述本地构建与启动，使用 `WEB_HOST`、`WEB_PORT` 设置监听地址。

模型可在 Web/原生客户端设置中配置，也可运行 `nola config` 查看文件来源和宿主已保存的默认模型。保存文件后，下次启动会自动校验并应用连接、模型与默认选择。配置有误时，Nola 提示出错文件并保留已保存的模型目录。`llm.default_model` 必须引用同一份配置中声明的连接和模型。

CLI 交互中，按 `Ctrl+V` 添加剪贴板图片，也可粘贴图片的绝对路径。图片分析需要模型声明图片输入能力。权限拒绝后，用 `/allow` 查看会话权限；配置中的显式拒绝规则和操作系统权限需要在各自来源处修改，然后明确要求重试。

## 测试

按修改范围运行相应检查：

```sh
cargo test --locked --workspace --lib
npm --prefix apps/web/frontend run check
npm --prefix apps/web/frontend test
./scripts/test_mac_layers.sh contracts
./scripts/run_client_tests.sh
(cd apps/android && ./gradlew test)
```

Apple 测试脚本使用隔离的 Test 输出目录，macOS Debug 构建保留配置的签名身份。Android 设备测试需要已启动的模拟器或明确选定的设备。契约测试不等于真实模型或各平台安装验收；结果和已知限制见验收记录（本地工作记录，不随仓库分发）。

## 设计与验收

[UI 和交互设计](docs/design/README.md) · [宿主机与客户端验收总账](docs/quality/VALIDATION_SCOPE.md)

原型回放、原生界面和真实模型执行分别记录覆盖范围。原型中有某个平台不表示该平台全部业务已经实现或验收。

## 版本与兼容

**Nola 2.0.0** 确立了精简 8-crate Rust 架构、统一单一 `nola` 可执行文件与 SQLite WAL 存储格式（`user_version = 2`）作为新的受支持基线。旧版 v1 数据库会明确拒绝，不自动删除或静默改写用户数据。应用版本/build 与契约版本分别管理；外部标准协议沿用其自身的版本标识。

从本次发布起，后续版本必须维护已发布接口和用户数据的兼容性。协议变更需要明确协商，数据变更需要可验证、可回滚的迁移。未知格式明确拒绝，不自动删除或重建用户数据。详见[版本兼容策略](docs/architecture/总体设计/VERSION_COMPATIBILITY.md)。

## 更新与发布

源码与签名更新信息托管在 GitHub，完整包通过 GitHub Releases 分发。客户端检查 Ed25519 签名、平台、数据格式、文件长度和 SHA-256。检查更新和安装交接均由用户明确操作。GitHub Actions 每周续签更新信息。

维护者操作见[发布说明](release/README.md)。不要提交凭据、签名材料、数据库、日志或生成的构建产物。

## 参与贡献

[贡献指南](CONTRIBUTING.md) · [安全策略](SECURITY.md)

项目采用 [Apache-2.0](LICENSE) 许可证。

平台代码、共享模块和测试位置见[源码目录约定](docs/engineering/SOURCE_LAYOUT.md)。
