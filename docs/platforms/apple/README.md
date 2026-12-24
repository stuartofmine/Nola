# Apple 共用设计

[Shared](../../../shared/apple) 提供 Apple 两端共享呈现与协议实现，平台应用仍保留自己的导航、系统权限和生命周期。

- [Apple 会话检查器](CONVERSATION_INSPECTOR.md)。
- [macOS](../macos/README.md)、[iOS / iPadOS](../ios/README.md)。
- [客户端投影契约](../../architecture/模块/13-客户端投影/README.md)、[共享视觉系统](../../design/shared/DESIGN_SYSTEM.md)。

相同 Swift 类型或共享渲染逻辑不代表两端原生窗口、系统手势、授权或长任务已分别验收。

## 在 Xcode 查日志

用 Debug 配置运行，在控制台过滤 `[Nola]`。共享日志器会输出时间（UTC）、级别、类别和脱敏后的诊断信息。查单次会话时，可以复制 `conversationIdHash` 的值再筛选。SwiftUI 自身的警告没有这个前缀，排查系统警告时请清空过滤框。

- macOS 新建会话看 `[MacConversation]`，可对照请求、选中耗时或失败码。滚动开始和结束看 `[MacTranscript]`。
- iOS 首屏显示看 `[ChatTimeline]`，其中 `latest` 表示跟随最新消息，`reading` 表示阅读历史位置。

文件按应用内的日志级别写入。默认保留警告和错误，需要保存调试信息时在应用中启用调试日志。iOS 的调试级别持续 30 分钟，可在日志页导出。macOS 默认文件为 `~/Library/Application Support/Nola/Logs/nola.log`，自定义支持目录和测试环境使用各自的 `Logs/nola.log`。每个文件最多 1,000,000 字节，保留两个归档。
