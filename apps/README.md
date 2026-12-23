# 平台代码

| 目录 | 职责 | 开发说明 |
| --- | --- | --- |
| `ios/` | SwiftUI iOS / iPadOS 客户端 | [iOS](../docs/platforms/ios/README.md) |
| `macos/` | SwiftUI / AppKit macOS 客户端与平台 Host | [macOS](../docs/platforms/macos/README.md) |
| `android/` | Kotlin / Compose 客户端与 JNI 集成 | [Android](../docs/platforms/android/README.md) |
| `windows/` | Windows 桌面壳与本地 Host 集成 | [Windows](../docs/platforms/windows/README.md) |
| `web/` | Svelte 页面、静态资源与浏览器运行时桥接 | [Web](../docs/platforms/web/README.md) |

统一 8-crate Rust 工作区与单一 `nola` 二进制（含 CLI、TUI、Web Host、守护进程及 FFI）位于 [crates/](../crates/)（详见 [CLI 文档](../docs/platforms/cli/README.md)），Apple 共用代码在 [shared/](../shared/)。跨平台边界、构建入口和测试位置见[源码目录约定](../docs/engineering/SOURCE_LAYOUT.md)。
