# Nola

**把 AI 助理装在自己的设备上。** 在手机上直接对话，或连接书房里的 Mac，让 Nola 读取项目文件、操作网页、检查桌面应用。你选择在哪台设备执行、使用哪个模型，以及允许它做什么。

[English](README.md) · [下载安装包](https://github.com/stuartofmine/Nola/releases) · [使用指南](docs/guide/README.md) · [架构](docs/architecture/README.md) · [开发文档](docs/README.md)

## 安装

**Homebrew（macOS Apple Silicon / Linux）**

```sh
brew tap stuartofmine/nola https://github.com/stuartofmine/Nola.git
brew install stuartofmine/nola/nola          # 安装 CLI、TUI 与 Web Host
brew install --cask stuartofmine/nola/nola   # 安装 macOS 桌面端
```

**npm（macOS / Linux / Windows）** — 官方包名为 `nola-cli`（注意不是 `nola`）：

```sh
npm install -g nola-cli   # 安装后直接使用 `nola` 命令
npx nola-cli              # 或免安装直接运行
```

macOS、Windows 和 Android 原生安装包也可从 [GitHub Releases](https://github.com/stuartofmine/Nola/releases) 直接下载。

## 第一次使用

1. 从发行页选择对应系统和芯片的安装包。Mac 可以独立运行。手机直连模型时也无需启动电脑。
2. 在「模型」中添加连接，填写服务地址、模型 ID 和服务要求的凭据。想让 Nola 动手，请选支持工具调用的模型。
3. 新建对话，选择模型，保留「谨慎」权限。先试一句「列出当前工作区的文档，只读文件名」。展开执行过程，核对实际调用和结果。

## 看 Nola 做三件事

### 从笔记里找出没落实的事

> 读一下 notes.txt，把开放日准备工作按时间整理成表。

Nola 读取工作区里的文件，把时间、任务和负责人排在一起。备用麦克风还没人认领，单独留作待确认项。

![在 Nola Web 中发送请求，查看日程表并展开文件读取记录](docs/demos/chat.gif)

### 操作网页，完成一连串选择

> 在工作坊页面搜索摄影，筛选周日，把下午两点的场次加入日程。

托管浏览器可以独立启动。画面上的编号对应页面控件，筛选后 Nola 会重新定位目标。要操作已有的 Chrome 登录页面，先按[扩展连接步骤](docs/guide/README.md#已有的-chrome)设置。

![Nola 浏览器工具标注控件、输入摄影、选择周日并加入日程](docs/demos/browser.gif)

### 先了解 Mac 桌面，再决定下一步

> 查看主机的显示器列表，不要截屏。

Nola 可以先查显示器、窗口或辅助功能控件。需要看布局时，可以指定屏幕或区域。点击、输入和快捷键由执行端的系统权限控制。

![在对话里调用电脑工具，查询主屏尺寸和缩放并展开记录](docs/demos/desktop.gif)

以上三段 GIF 均为实录，按关键步骤调整了停留时间。网页是本地工作坊示例，浏览器由 Nola 工具直接驱动。两段对话使用真实 Web 客户端、Host 和工具，模型回复为预设示例。录制环境为本分支，发行版功能以对应版本说明为准。

## 客户端和服务端怎么配合

在原生 Mac 客户端打开「设置 → 连接」，开启「共享这台 Mac」即可启动随应用内置的 Host，并默认启用内置 **Tailcat（WireGuard + DERP）远程隧道**。在局域网配对手机一次后，离开家切到 5G 或异地 Wi-Fi 时隧道会自动在加密链路内续期，无需公网 IP 或端口映射即可异地控制 Mac。详见[连接步骤](docs/guide/README.md#从手机连接电脑)。

| 使用方式 | 在哪里运行 |
| --- | --- |
| macOS | SwiftUI / AppKit 原生客户端，自带 Rust 运行时。可以在本机使用，也可以开启「共享这台 Mac」。 |
| iPhone、iPad 和 Android | 分别使用 SwiftUI 和 Kotlin / Compose。通过 C ABI 或 JNI 嵌入 Rust 核心，可以直连模型，也可以选择已配对的 Host。设备数据由手机授权。 |
| Windows | Tauri 2 启动本地 Host，通过 WebView2 加载随应用分发的 Svelte 界面。 |
| Web | 浏览器加载 Host 提供的界面。工作区、文件读写和命令执行位于 Host 上。 |
| Linux 和终端 | 同一个 `nola` 可执行文件提供 CLI、TUI、Web 服务和后台运行能力。 |

**一次远程对话怎么走？** 手机把任务发给你选定的 Host。Host 加载会话和工作区，调用模型，核对工具权限，需要时向客户端请求批准。工具结果交回模型，客户端逐步显示回答。各端通过 Rust 会话快照恢复状态。连接同一 Host 才能访问它管理的数据，各设备的本地数据库独立保存。

本地优先也要看模型和工具的去向。使用云端模型时，任务相关的文字、文件片段或截图可能发给服务商。请按需开放工作区和数据源，分享 Host 时保护连接令牌。

## 还可以做什么

- **换执行方式**。使用配置好的 API 或本地模型。支持的桌面环境也可以调用已安装并登录的 Codex、Claude Code、Antigravity 或 OpenCode。
- **分配任务**。在输入框用 `@` 选择专家，例如让代码审查员检查变更。用工具集限定可选能力，审批仍由权限策略决定。
- **接入自己的资料**。按需使用记忆、数据源、技能和 MCP 服务。通过自动化安排重复任务，在活动中心查看结果和待处理事项。

## 从终端启动 Web

Linux 发行包完整解压后，在解压目录运行下列命令，再打开 [本机 Web 界面](http://127.0.0.1:5001)。

```sh
./nola web --host 127.0.0.1 --port 5001
```

从源码运行需要稳定版 Rust 和 Node.js 24 或更高版本。在仓库根目录执行以下命令。

```sh
npm --prefix apps/web/frontend ci
npm --prefix apps/web/frontend run build
cargo build --locked -p nola-app --bin nola
./target/debug/nola web --host 127.0.0.1 --port 5001 --web-root "$PWD/apps/web"
```

[平台构建](docs/platforms/README.md) · [设计](docs/design/README.md) · [测试范围](docs/quality/VALIDATION_SCOPE.md) · [发布](release/README.md) · [贡献](CONTRIBUTING.md) · [安全](SECURITY.md) · [Apache-2.0](LICENSE)

项目以 2.0.0 的八个 Rust crate、统一二进制与 SQLite 格式 2 为[兼容基线](docs/architecture/总体设计/VERSION_COMPATIBILITY.md)。应用版本号单独管理。遇到旧版 v1 或未知数据库格式会明确拒绝打开，保留原始文件。
