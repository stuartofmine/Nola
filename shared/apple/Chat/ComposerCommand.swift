// SPDX-License-Identifier: Apache-2.0
// Core-converged CLI-style slash commands shared by macOS and iOS composers.
import Foundation

nonisolated struct CoreSlashCommandResult: Decodable, Sendable {
    let ok: Bool
    let command: String?
    let kind: String
    let title: String?
    let output: String?
    let action: String?
    let argument: String?
    let prompt: String?
    let stateChanged: Bool?

    private enum CodingKeys: String, CodingKey {
        case ok, command, kind, title, output, action, argument, prompt
        case stateChanged = "state_changed"
    }
}

enum ComposerCommand: String, CaseIterable, Identifiable {
    case command, help, status, new, clear, compact, `continue`, history, config, search
    case model, thinking, allow, permissions, plan
    case stop, now, guide, tasks, jobs
    case experts, agent, rooms
    case goal, goals, resources, sources, mcp, memory, skills, tools
    case diff, checkpoints

    var id: String { rawValue }

    nonisolated var acceptsArgument: Bool {
        switch self {
        case .plan, .goal, .search, .model, .thinking, .allow, .now, .guide,
             .continue, .history, .agent, .memory, .tools, .diff:
            return true
        default:
            return false
        }
    }

    var shouldExecuteInCore: Bool {
        switch self {
        case .help, .status, .compact, .continue, .history, .config,
             .thinking, .allow, .now, .guide, .tasks, .jobs,
             .agent, .rooms, .goals, .sources, .mcp, .memory,
             .skills, .tools, .diff, .checkpoints, .new, .clear:
            return true
        default:
            return false
        }
    }

    func runsInCore(argument: String) -> Bool {
        if shouldExecuteInCore { return true }
        let trimmed = argument.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty && (self == .model || self == .plan) {
            return true
        }
        return false
    }

    nonisolated static func query(_ text: String) -> String? {
        guard text.first == "/", !text.dropFirst().contains(where: { $0.isWhitespace || $0 == "/" }) else { return nil }
        return String(text.dropFirst()).lowercased()
    }

    nonisolated static func candidates(_ text: String) -> [Self] {
        guard let query = query(text) else { return [] }
        return allCases.filter {
            query.isEmpty
                || $0.rawValue.hasPrefix(query)
                || ($0 == .command && "commands".hasPrefix(query))
                || $0.title.localizedCaseInsensitiveContains(query)
        }
    }

    nonisolated var title: String {
        let key = "composer.command.\(rawValue)"
        let localized = NSLocalizedString(key, value: "", comment: "Composer command")
        if !localized.isEmpty && localized != key {
            return localized
        }
        return Self.fallbackDescription(for: self)
    }

    nonisolated private static func fallbackDescription(for cmd: Self) -> String {
        let lang = (Bundle.main.preferredLocalizations.first ?? Locale.preferredLanguages.first ?? "en").lowercased()
        let isZh = lang.hasPrefix("zh")
        switch cmd {
        case .command: return isZh ? "打开命令面板" : "Open Command Palette"
        case .help: return isZh ? "查看所有斜杠指令" : "Show all slash commands"
        case .status: return isZh ? "查看会话、模型、权限与状态" : "Show session, model & permission status"
        case .new: return isZh ? "开启新会话" : "Start a fresh conversation"
        case .clear: return isZh ? "清空并开启新会话" : "Clear and start a new conversation"
        case .compact: return isZh ? "压缩模型上下文（保留完整历史）" : "Compact context while keeping history"
        case .continue: return isZh ? "继续当前会话" : "Continue the current session"
        case .history: return isZh ? "查看会话事件历史" : "Inspect session event history"
        case .config: return isZh ? "查看当前配置与工作区" : "Inspect active config & workspace"
        case .search: return isZh ? "搜索当前会话消息" : "Search conversation messages"
        case .model: return isZh ? "切换模型与思考强度" : "Choose model & reasoning effort"
        case .thinking: return isZh ? "设置推理思考强度" : "Set reasoning effort (auto/low/medium/high)"
        case .allow: return isZh ? "切换权限模式" : "Switch permission mode"
        case .permissions: return isZh ? "权限模式与审批设置" : "Permissions & approvals"
        case .plan: return isZh ? "开关、查看或批准计划模式" : "Toggle, inspect, or approve Plan Mode"
        case .stop: return isZh ? "停止当前回复" : "Stop active turn"
        case .now: return isZh ? "中断当前回复并立即处理" : "Interrupt turn & process immediately"
        case .guide: return isZh ? "运行中实时注入引导指令" : "Inject live steering guidance"
        case .tasks: return isZh ? "查看后台子智能体任务" : "Inspect background tasks"
        case .jobs: return isZh ? "查看后台任务" : "Inspect background jobs"
        case .experts: return isZh ? "打开专家面板" : "Open expert picker"
        case .agent: return isZh ? "切换或清除专家角色" : "Select or clear active expert"
        case .rooms: return isZh ? "列出协作房间" : "List AgentRooms"
        case .goal: return isZh ? "创建或管理自主目标" : "Manage autonomous goals"
        case .goals: return isZh ? "列出自主目标" : "List autonomous goals"
        case .resources: return isZh ? "工作区文件与上下文资源" : "Workspace files & resources"
        case .sources: return isZh ? "列出 RAG 数据源" : "List RAG data sources"
        case .mcp: return isZh ? "查看 MCP 服务状态" : "Inspect MCP servers"
        case .memory: return isZh ? "查看或检索长期记忆" : "List or search persistent memory"
        case .skills: return isZh ? "查看可用技能列表" : "List available skills"
        case .tools: return isZh ? "查看已注册工具" : "Inspect registered tools"
        case .diff: return isZh ? "查看 Git 状态与差异" : "Show Git status and diff"
        case .checkpoints: return isZh ? "列出工作区检查点" : "List workspace checkpoints"
        }
    }

    nonisolated static func parse(_ text: String) -> (command: Self?, argument: String)? {
        guard text.first == "/" else { return nil }
        if text.dropFirst().first == "/" { return nil }
        let parts = text.dropFirst().split(whereSeparator: \.isWhitespace)
        if let first = parts.first, first.contains("/") { return nil }
        let command = parts.first.flatMap { token -> Self? in
            let normalized = token.lowercased()
            if normalized == "commands" { return .command }
            return Self(rawValue: normalized)
        }
        let argument = parts.dropFirst().joined(separator: " ")
        return (command?.acceptsArgument == true || argument.isEmpty ? command : nil, argument)
    }

    static var invalidMessage: String { NSLocalizedString("composer.command.invalid", value: "Invalid command or arguments. Type / for commands.", comment: "Command validation") }
}

extension Notification.Name {
    static let nolaOpenWorkspace = Notification.Name("nola.openWorkspace")
    static let nolaSearchConversations = Notification.Name("nola.searchConversations")
}
