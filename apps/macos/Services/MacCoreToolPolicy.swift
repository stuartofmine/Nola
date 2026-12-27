// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Creates identity-bound Core v2 tool plans for this local macOS Host.
// - Remote catalogs are issued by the execution Host through MacRemoteHostService.
// - Security: Every permission approval revalidates plan freshness and manifest identity.

import ApplicationServices
import CoreGraphics
import Foundation

#if canImport(NolaCore)
import NolaCore
#endif

typealias MacCoreJSONValue = AppleCoreScalarJSON

nonisolated struct MacCoreToolPlanReceipt: Equatable, Sendable {
    let output: AgentCoreToolPolicyOutput
    let identity: AgentCoreExpectedIdentity
    let sourceManifestId: String
    let policyInput: AgentCoreToolPolicyInput

    func allowsMCP(_ descriptor: Data?, toolID: String) -> Bool {
        guard let descriptor,
              let policy = try? JSONSerialization.jsonObject(with: JSONEncoder().encode(policyInput)),
              let value = try? JSONSerialization.jsonObject(with: descriptor) as? [String: Any],
              value["id"] as? String == toolID,
              let data = try? JSONSerialization.data(withJSONObject: ["policy": policy, "descriptor": value]) else { return false }
        #if canImport(NolaCore)
        return data.withUnsafeBytes { nola_core_tool_policy_mcp_allowed($0.bindMemory(to: UInt8.self).baseAddress, $0.count) }
        #else
        return false
        #endif
    }

    func matchesPermissionChallenge(
        toolId: String,
        hostId: String,
        clientId: String,
        sessionId: String,
        policyDigest: String?,
        manifestDigest: String?,
        mcpDescriptorData: Data? = nil
    ) -> Bool {
        Int64(Date().timeIntervalSince1970 * 1_000) < output.manifestValidUntilMs
            && identity.hostId == hostId
            && identity.clientId == clientId
            && identity.sessionId == sessionId
            && policyDigest == output.policyDigest
            && manifestDigest == output.manifestDigest
            && (output.enabledTools.contains {
                $0.toolId == toolId
                    && $0.enabled
                    && $0.route == "agent_host"
                    && $0.authorization != "denied"
                    && $0.authorization != "unavailable"
                    && $0.permission != "unsupported"
            } || allowsMCP(mcpDescriptorData, toolID: toolId))
    }

    var receiptObject: [String: Any]? {
        guard let data = try? JSONEncoder().encode(output),
              var outputObject = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let identityData = try? JSONEncoder().encode(identity),
              let identityObject = try? JSONSerialization.jsonObject(with: identityData) else { return nil }
        outputObject["expected_identity"] = identityObject
        outputObject["source_manifest_id"] = sourceManifestId
        outputObject["policy_input"] = try? JSONSerialization.jsonObject(with: JSONEncoder().encode(policyInput))
        return outputObject
    }

    var receiptBase64: String? {
        guard let object = receiptObject,
              let data = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]) else { return nil }
        return data.base64EncodedString()
    }
}

enum MacCoreToolPolicyError: LocalizedError {
    case unavailable
    case incompatibleABI(UInt32)
    case invalidManifest(String)
    case invalidResponse
    case stalePlan

    var errorDescription: String? {
        switch self {
        case .unavailable:
            return String(localized: "The shared Core tool-policy runtime is unavailable.")
        case .incompatibleABI(let value):
            return String(
                format: String(localized: "Unsupported Core tool-policy ABI version: %u."),
                value
            )
        case .invalidManifest(let reason): return reason
        case .invalidResponse:
            return String(localized: "Core returned an invalid tool plan.")
        case .stalePlan:
            return String(localized: "The host tool plan expired or its manifest changed.")
        }
    }
}

nonisolated enum MacCoreToolPolicy {
    // Executed by the bound Core publisher, outside the generic file/tool registry.
    private static let coreOwnedTools = ["render_ui"]
    // Permission-receipt partitions, not a second execution registry. The Rust
    // platform_catalog_contract_tests compares their union to tools::specs(),
    // rejecting missing, duplicate and unregistered handlers.
    private static let localFileAndProcessTools: [String] = [
        "agent_config_context", "agent_context", "agent_plan_file", "agent_task_status",
        "append_file", "apply_patch", "bash", "bash_background_status",
        "bash_background_stop", "bash_background_wait", "bash_command_review", "call_graph",
        "change_review", "changed_symbols", "ci_context", "code_diagnostics", "code_navigation", "conversation_history", "conversation_recall",
        "code_search", "coding_conventions", "command_context", "context_pack",
        "delete_file", "diff_review", "document_search", "edit_file", "edit_file_lines",
        "environment_probe", "failure_context", "failure_triage", "file_dependencies", "file_outline", "file_tree",
        "find_files", "find_up", "focused_context", "format_files", "format_plan", "git_blame",
        "git_commit", "git_diff", "git_history", "git_show", "git_worktree_list", "git_worktree_create", "git_worktree_integrate", "glob", "goal_complete", "grep", "handoff_context",
        "impact_analysis", "implementation_search", "instruction_context",
        "language_service_list", "language_service_query", "terminal_input",
        "list_dir", "list_tasks", "memory_save", "memory_search", "move_file", "multi_edit_file", "nola_orchestrate", "notebook_edit",
        "notebook_read", "project_overview", "propose_agent_plan", "pty_close", "pty_exec", "pty_screenshot", "pty_write", "read_file", "read_many_files",
        "read_symbol", "read_task", "related_files", "rename_symbol", "replace_in_files", "replace_symbol_body",
        "repo_map", "request_user_input", "send_agent_message", "set_thinking_mode", "Skill", "skill_skip",
        "SOP", "sop_run_update", "spawn_agent", "delegate_expert", "stop_task", "symbol_search", "system_time",
        "test_context", "tool_output", "tool_output_find", "tool_output_list", "tool_output_read", "tool_output_search",
        "tool_search", "update_agent_todos", "validation_plan", "verification_review", "wait_task", "workspace_checkpoint",
        "workspace_access", "workspace_status", "workspace_symbols", "write_file",
    ]
    private static let webTools = ["web_search", "web_fetch", "github_skill_find", "github_skill_install"]
    private static let macProductivityTools = [
        "search_calendar_events", "create_calendar_event",
        "search_reminders", "create_reminder", "update_reminder",
    ]
    private static let browserActions = [
        "accessibility_snapshot", "assert", "click", "console_logs", "dom_snapshot", "drag", "hover",
        "inspect", "list_pages", "network_events", "open_page", "press_key", "screenshot", "scroll",
        "select_option", "set_checked", "status", "storage_state", "switch_page", "type_text", "wait_for",
    ]
    private static let unifiedBrowserTools = [
        "browser_status", "browser_start", "browser_stop", "browser_snapshot", "browser_navigate",
        "browser_click", "browser_type_text", "browser_screenshot", "browser_tabs", "browser_switch_page",
    ]
    private static let computerActions = [
        "accessibility_snapshot", "activate_app", "assert_app", "assert_clipboard", "assert_element", "assert_text",
        "assert_window", "click", "click_element", "click_text", "close_window", "copy_selection", "drag",
        "drag_element", "element_at", "find_text", "focus_element", "focus_window", "get_clipboard", "get_position",
        "hotkey", "key_down", "key_up", "list_apps", "list_displays", "list_menus", "list_windows", "mouse_down",
        "mouse_up", "move_mouse", "move_to_element", "move_to_text", "observe", "open_item",
        "perform_element_action", "perform_window_action", "press_at", "press_element", "press_key", "quit_app",
        "read_text", "screenshot", "screenshot_element", "screenshot_window", "scroll", "scroll_at", "scroll_element",
        "select_menu", "select_text", "set_clipboard", "set_element_value", "set_window_bounds", "status", "type_at",
        "type_element", "type_text", "wait", "wait_for_app", "wait_for_clipboard", "wait_for_element", "wait_for_text",
        "wait_for_window",
    ]

    static func localPlan(
        executableURL: URL,
        projectURL: URL,
        sessionId: String,
        nowMs: Int64 = Int64(Date().timeIntervalSince1970 * 1_000)
    ) throws -> MacCoreToolPlanReceipt {
        guard FileManager.default.isExecutableFile(atPath: executableURL.path) else {
            throw MacCoreToolPolicyError.invalidManifest(
                String(localized: "The local agent host is not executable.")
            )
        }
        let identity = AgentCoreExpectedIdentity(hostId: "local", clientId: "mac", sessionId: sessionId)
        let fileGrantExpiry = nowMs + 300_000
        let tools = Set(
            localFileAndProcessTools
                + coreOwnedTools
                + webTools
                + macProductivityTools
                + unifiedBrowserTools
                + browserActions.filter { $0 != "upload_file" }.map { "chrome_native_\($0)" }
                + computerActions.map { "computer_\($0)" }
        ).sorted()
        // macOS TCC state is deliberately not frozen into this signed receipt.
        // Accessibility and Screen Recording can change while an Agent Host
        // turn is suspended in System Settings. The native Mac bridge checks
        // the current OS capability immediately before each operation instead.
        let localAuthorizations = localHostAuthorizations()
        return try resolve(
            identity: identity,
            manifestId: "mac-local:agent-host-v2",
            manifestVersion: 2,
            nowMs: nowMs,
            capabilities: [
                "files_read", "files_write", "process", "network", "background", "computer", "clipboard",
                "calendar", "reminders",
            ],
            authorizations: localAuthorizations,
            toolIds: tools,
            scopedGrants: [
                .init(capability: "files_read", route: "agent_host", scope: projectURL.standardizedFileURL.path, expiresAtMs: fileGrantExpiry),
            ]
        )
    }

    static func localHostAuthorizations() -> [String: String] {
        [
            // This map reports whether the native Host can provide a
            // capability. Agent Core separately decides whether a concrete
            // invocation needs confirmation.
            "files_read": "granted",
            "files_write": "granted",
            "process": "granted",
            "network": "granted",
            "background": "granted",
            // This authorizes routing to the in-app native bridge. It does not
            // bypass macOS TCC; concrete computer tools still fail closed when
            // the running Nola app lacks the relevant system permission.
            "computer": "granted",
            "clipboard": "granted",
            "calendar": "granted",
            "reminders": "granted",
        ]
    }

    private static func resolve(
        identity: AgentCoreExpectedIdentity,
        manifestId: String,
        manifestVersion: Int64,
        nowMs: Int64,
        capabilities: [String],
        authorizations: [String: String],
        toolIds: [String],
        scopedGrants: [AgentCoreScopedGrant]
    ) throws -> MacCoreToolPlanReceipt {
        let input = AgentCoreToolPolicyInput(
            platform: "macos",
            nowMs: nowMs,
            expectedIdentity: identity,
            runtime: .init(
                manifestId: manifestId,
                manifestVersion: manifestVersion,
                issuedAtMs: nowMs,
                expiresAtMs: nowMs + 300_000,
                hostId: identity.hostId,
                clientId: identity.clientId,
                sessionId: identity.sessionId,
                routes: ["agent_host"],
                capabilities: capabilities,
                authorizations: authorizations,
                tools: toolIds.map {
                    .init(toolId: $0, handlerId: $0, schema: toolSchema(id: $0), route: "agent_host")
                }
            ),
            conversation: .init(),
            userPolicy: .init(),
            scopedGrants: scopedGrants
        )
        let output: AgentCoreToolPolicyOutput
        do {
            output = try AgentCoreToolPolicyResolver.resolveToolPolicy(input)
        } catch AgentCoreToolPolicyError.unavailable {
            throw MacCoreToolPolicyError.unavailable
        } catch AgentCoreToolPolicyError.incompatibleABI(let version) {
            throw MacCoreToolPolicyError.incompatibleABI(version)
        } catch {
            throw MacCoreToolPolicyError.invalidResponse
        }
        return .init(output: output, identity: identity, sourceManifestId: manifestId, policyInput: input)
    }

    private static func toolSchema(id: String) -> MacCoreJSONValue {
        .object([
            "type": .string("function"),
            "function": .object([
                "name": .string(id),
                "description": .string("Host-provided \(id) handler"),
                "parameters": .object([
                    "type": .string("object"),
                    "properties": .object([:]),
                    "additionalProperties": .bool(true),
                ]),
            ]),
        ])
    }

}
