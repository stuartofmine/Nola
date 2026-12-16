// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Maps structured assistant state and tool activity into localized UI presentation.

import Foundation

enum MacAgentActivityPresentationPolicy {
    struct Projection: Equatable {
        let title: String
        let detail: String
    }

    static func project(title: String, detail: String) -> Projection {
        // Visibility and lifecycle semantics come from the structured Core
        // event. Presentation must never infer protocol meaning from localized
        // or misspelled status text.
        Projection(title: title, detail: detail)
    }
}

enum MacToolPresentationPolicy {
    /// Localize presentation only: canonical IDs and declared extension titles
    /// remain untouched in the journal and permission contract.
    static func displayTitle(for trace: MacAssistantTrace) -> String {
        if trace.tool != nil {
            let title = trace.title.trimmingCharacters(in: .whitespacesAndNewlines)
            if !title.isEmpty, title != "Tool", title != trace.capabilityID {
                return AppleToolDisplayName.localized(trace.capabilityID, title: title) ?? title
            }
            return displayTitle(for: trace.capabilityID, arguments: trace.arguments)
        }
        return MacToolTraceDisplayPolicy.operationTitle(for: trace)
            ?? displayTitle(for: trace.title, arguments: trace.arguments)
    }

    static func displayTitle(
        for rawTitle: String,
        arguments: String? = nil,
        mcpDescriptorData: Data? = nil
    ) -> String {
        if let mcpTitle = mcpDescriptorTitle(from: mcpDescriptorData) {
            return mcpTitle
        }
        let canonicalTitle = rawTitle.trimmingCharacters(in: .whitespacesAndNewlines)
        if let skillID = MacBuiltInSkillID(rawValue: canonicalTitle),
           let descriptor = MacBuiltInSkillRegistry.descriptors.first(where: { $0.id == skillID }) {
            return descriptor.title
        }
        let normalized = rawTitle
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .replacingOccurrences(of: "-", with: "_")
            .replacingOccurrences(of: " ", with: "_")
            .lowercased()
        if normalized == "mcp_connect" {
            if let server = mcpConnectServerTitle(in: arguments) {
                let connectVerb = NSLocalizedString("chat.host_tool.action.connect", value: "Connect", comment: "Connect MCP server verb")
                return "\(server) · \(connectVerb)"
            }
        }
        if let title = AppleToolDisplayName.localized(normalized) {
            guard Self.toolsDisplayingTarget.contains(normalized) else { return title }
            return actionTitle(title, target: primaryTarget(in: arguments, toolName: normalized))
        }
        let presentation: (key: String, fallback: String, includesTarget: Bool)?
        switch appleCoreToolPresentationMeta(normalized)?.displayCategory {
        case "read_output":
            presentation = ("chat.host_tool.name.read_output", "Read tool output", false)
        case "search_tools":
            presentation = ("chat.host_tool.name.search_tools", "Search tools", false)
        default:
            if normalized.hasPrefix("chrome_") || normalized.hasPrefix("browser_") {
                presentation = ("chat.host_tool.name.browser", "Use browser", true)
            } else if normalized.hasPrefix("computer_") {
                presentation = ("chat.host_tool.name.computer", "Control computer", false)
            } else if normalized.hasPrefix("skill_") {
                presentation = ("chat.host_tool.name.skill", "Use skill", false)
            } else if normalized.hasPrefix("sop_") {
                presentation = ("chat.host_tool.name.sop", "Run procedure", false)
            } else if normalized.hasPrefix("mcp_") || canonicalTitle.hasPrefix("mcp:") {
                if let formatted = formattedMCPToolTitle(rawTitle: canonicalTitle) {
                    return formatted
                }
                presentation = ("chat.host_tool.name.mcp", "Call MCP", false)
            } else if normalized.hasPrefix("background_") {
                presentation = ("chat.host_tool.name.background", "Background task", false)
            } else {
                presentation = nil
            }
        }
        guard let presentation else {
            let trimmed = rawTitle.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else {
                return NSLocalizedString("chat.host_tool.name.generic", value: "Tool", comment: "Generic tool display name")
            }
            // Host traces may already contain a localized presentation title.
            // Preserve it instead of producing “Unknown tool · Read file”.
            return trimmed
        }
        let title = NSLocalizedString(
            presentation.key,
            value: presentation.fallback,
            comment: "Localized Agent Host tool title"
        )
        return presentation.includesTarget ? actionTitle(title, target: primaryTarget(in: arguments, toolName: normalized)) : title
    }

    private static let toolsDisplayingTarget: Set<String> = [
        "bash", "shell", "run_command", "execute_command", "bash_command_review", "terminal_input", "pty_exec",
        "read_file", "read_text_file", "read_many_files", "notebook_read", "file_outline", "read_symbol",
        "write_file", "create_file", "append_file", "edit_file", "edit_file_lines", "multi_edit_file",
        "notebook_edit", "apply_patch", "replace_text", "replace_symbol_body", "replace_in_files",
        "rename_symbol", "format_files", "move_file", "delete_file", "remove_file", "list_dir",
        "list_directory", "file_tree", "find_files", "find_up", "project_overview", "repo_map",
        "codebase_search", "codebase_text_search", "codebase_trace", "codebase_read_symbol", "codebase_index",
        "codebase_index_status", "codebase_projects", "codebase_architecture", "codebase_query",
        "codebase_schema", "codebase_check_coverage", "codebase_changed_impact", "codebase_delete_index",
        "codebase_adr", "codebase_ingest_traces", "grep", "glob", "search_files", "ripgrep", "code_search",
        "workspace_symbols", "symbol_search", "implementation_search", "code_navigation",
        "language_service_query", "language_service_list", "call_graph", "failure_context", "failure_triage",
        "file_dependencies", "related_files", "document_search", "web_search", "web_fetch", "fetch_url",
        "chrome_native_switch_page", "chrome_native_open_page", "chrome_native_inspect",
        "chrome_native_dom_snapshot", "chrome_native_accessibility_snapshot", "chrome_native_screenshot",
        "chrome_native_click", "chrome_native_hover", "chrome_native_drag", "chrome_native_type_text",
        "chrome_native_select_option", "chrome_native_set_checked", "chrome_native_press_key",
        "chrome_native_scroll", "chrome_native_assert", "chrome_native_wait_for", "chrome_native_console_logs",
        "chrome_native_network_events", "chrome_native_storage_state",
    ]

    private static func actionTitle(_ action: String, target: String?) -> String {
        guard let target, !target.isEmpty else { return action }
        let value = target.count > 72
            ? String(target.prefix(71)) + "…"
            : target
        return "\(action) \(value)"
    }

    private static func primaryTarget(in arguments: String?, toolName: String) -> String? {
        guard let arguments,
              let data = arguments.data(using: .utf8),
              let object = try? JSONSerialization.jsonObject(with: data)
                as? [String: Any] else {
            return nil
        }
        if ["bash", "shell", "run_command", "execute_command", "bash_command_review", "pty_exec"]
            .contains(toolName),
           let command = object["command"] as? String {
            return conciseCommandTarget(command)
        }
        for key in [
            "query", "pattern", "url", "path",
            "target_path", "root", "cwd", "directory",
        ] {
            guard let value = object[key] as? String else { continue }
            let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else { continue }
            if key.contains("path") || ["root", "cwd", "directory"].contains(key) {
                return URL(fileURLWithPath: trimmed).lastPathComponent
            }
            return trimmed.split(whereSeparator: \.isNewline).first.map(String.init)
        }
        return nil
    }

    private static func conciseCommandTarget(_ command: String) -> String? {
        let tokens = command
            .split(whereSeparator: \.isWhitespace)
            .map { token in
                String(token).trimmingCharacters(in: CharacterSet(charactersIn: "\"'"))
            }
            .filter { !$0.isEmpty }
        guard !tokens.isEmpty else { return nil }
        if let outputIndex = tokens.firstIndex(of: "--output"),
           tokens.indices.contains(outputIndex + 1) {
            return URL(fileURLWithPath: tokens[outputIndex + 1]).lastPathComponent
        }
        if let script = tokens.first(where: { $0.hasSuffix(".py") || $0.hasSuffix(".sh") }) {
            return URL(fileURLWithPath: script).lastPathComponent
        }
        return URL(fileURLWithPath: tokens[0]).lastPathComponent
    }

    private static func mcpConnectServerTitle(in arguments: String?) -> String? {
        guard let arguments,
              let data = arguments.data(using: .utf8),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return nil
        }
        for key in ["server_name", "server_id"] {
            if let value = object[key] as? String {
                let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
                if !trimmed.isEmpty { return trimmed }
            }
        }
        return nil
    }

    private static func formattedMCPToolTitle(rawTitle: String) -> String? {
        if rawTitle.hasPrefix("mcp__") {
            let suffix = String(rawTitle.dropFirst("mcp__".count))
            if let separator = suffix.range(of: "__") {
                let server = String(suffix[..<separator.lowerBound]).trimmingCharacters(in: .whitespacesAndNewlines)
                let tool = String(suffix[separator.upperBound...]).trimmingCharacters(in: .whitespacesAndNewlines)
                if !server.isEmpty, !tool.isEmpty {
                    return "\(server) · \(tool)"
                }
            }
        } else if rawTitle.hasPrefix("mcp:") {
            let suffix = String(rawTitle.dropFirst("mcp:".count))
            if let separator = suffix.range(of: ":") {
                let server = String(suffix[..<separator.lowerBound]).trimmingCharacters(in: .whitespacesAndNewlines)
                let tool = String(suffix[separator.upperBound...]).trimmingCharacters(in: .whitespacesAndNewlines)
                if !server.isEmpty, !tool.isEmpty {
                    return "\(server) · \(tool)"
                }
            }
        }
        return nil
    }

    private static func mcpDescriptorTitle(from data: Data?) -> String? {
        guard let data,
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return nil
        }
        if let serverName = object["mcp_connect_server_name"] as? String {
            let trimmed = serverName.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty {
                let connectVerb = NSLocalizedString("chat.host_tool.action.connect", value: "Connect", comment: "Connect MCP server verb")
                return "\(trimmed) · \(connectVerb)"
            }
        }
        if let title = object["title"] as? String {
            let trimmed = title.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty {
                if let range = trimmed.range(of: " / ") {
                    return trimmed.replacingCharacters(in: range, with: " · ")
                }
                return trimmed
            }
        }
        if let inputNorm = object["input_normalization"] as? [String: Any],
           let route = inputNorm["mcp_route"] as? [String: Any],
           let server = route["server_id"] as? String,
           let tool = route["tool_name"] as? String {
            let serverTrimmed = server.trimmingCharacters(in: .whitespacesAndNewlines)
            let toolTrimmed = tool.trimmingCharacters(in: .whitespacesAndNewlines)
            if !serverTrimmed.isEmpty, !toolTrimmed.isEmpty {
                return "\(serverTrimmed) · \(toolTrimmed)"
            }
        }
        return nil
    }
}

enum MacAssistantStatusVisibilityPolicy {
    static func shouldShow(
        hasTraces: Bool,
        isStreaming: Bool,
        hasCommittedText: Bool,
        hasLiveActivities: Bool
    ) -> Bool {
        _ = hasCommittedText
        return hasTraces || (isStreaming && hasLiveActivities)
    }
}
