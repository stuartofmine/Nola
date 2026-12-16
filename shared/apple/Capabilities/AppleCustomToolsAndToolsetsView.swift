// SPDX-License-Identifier: Apache-2.0
import SwiftUI
#if os(macOS)
import AppKit
#else
import UIKit
#endif

func toolsText(_ key: String, _ fallback: String) -> String {
    let keyed = Bundle.main.localizedString(forKey: key, value: nil, table: nil)
    if keyed != key { return keyed }
    return Bundle.main.localizedString(forKey: fallback, value: fallback, table: nil)
}

struct AppleCustomToolsAndToolsetsView: View {
    enum Section: String, CaseIterable, Identifiable {
        case toolsets
        case customTools

        var id: String { rawValue }
    }

    enum ActiveSheet: Identifiable {
        case createToolset(AppleToolsetDef?)
        case importToolset
        case createCustomTool
        case testCustomTool(AppleCustomToolDef)

        var id: String {
            switch self {
            case .createToolset: return "create-toolset"
            case .importToolset: return "import-toolset"
            case .createCustomTool: return "create-custom-tool"
            case .testCustomTool(let tool): return "test-tool-\(tool.id)"
            }
        }
    }

    @Environment(\.colorScheme) var colorScheme
    @State var selectedSection: Section = .toolsets
    @State var directory: AppleToolsetsListResponse?
    var toolsets: [AppleToolsetDef] { directory?.toolsets ?? [] }
    @State var customTools: [AppleCustomToolDef] = []
    @State var isLoading = false
    @State var errorMessage: String?
    @State var noticeMessage: String?
    @State var activeSheet: ActiveSheet?
    @State var pendingDeleteToolset: AppleToolsetDef?
    @State var pendingDeleteTool: AppleCustomToolDef?

    var body: some View {
        platformContent
        .disabled(isLoading)
        .task {
            await reloadAll()
        }
        .sheet(item: $activeSheet) { sheet in
            switch sheet {
            case .createToolset(let original):
                AppleCreateToolsetSheet(original: original, directory: directory, customTools: customTools) { newToolset in
                    try await createToolset(newToolset)
                }
            case .importToolset:
                AppleImportToolsetSheet { bundle in
                    try await importToolset(bundle)
                }
            case .createCustomTool:
                AppleCreateCustomToolSheet { tool, secret in
                    try await createCustomTool(tool, secret: secret)
                }
            case .testCustomTool(let tool):
                AppleTestCustomToolSheet(tool: tool)
            }
        }
        .confirmationDialog(
            toolsText("tools.delete_toolset.confirm_title", "Delete toolset?"),
            isPresented: Binding(
                get: { pendingDeleteToolset != nil },
                set: { if !$0 { pendingDeleteToolset = nil } }
            ),
            titleVisibility: .visible
        ) {
            if let ts = pendingDeleteToolset {
                Button(toolsText("tools.action.delete", "Delete"), role: .destructive) {
                    pendingDeleteToolset = nil
                    Task { await deleteToolset(ts) }
                }
            }
            Button(toolsText("tools.action.cancel", "Cancel"), role: .cancel) {
                pendingDeleteToolset = nil
            }
        } message: {
            if let ts = pendingDeleteToolset {
                Text(ts.name)
            }
        }
        .confirmationDialog(
            toolsText("tools.delete_tool.confirm_title", "Delete custom tool?"),
            isPresented: Binding(
                get: { pendingDeleteTool != nil },
                set: { if !$0 { pendingDeleteTool = nil } }
            ),
            titleVisibility: .visible
        ) {
            if let tool = pendingDeleteTool {
                Button(toolsText("tools.action.delete", "Delete"), role: .destructive) {
                    pendingDeleteTool = nil
                    Task { await deleteCustomTool(tool) }
                }
            }
            Button(toolsText("tools.action.cancel", "Cancel"), role: .cancel) {
                pendingDeleteTool = nil
            }
        } message: {
            if let tool = pendingDeleteTool {
                Text(tool.displayName.isEmpty ? tool.name : tool.displayName)
            }
        }
    }

    func reloadAll() async {
        isLoading = true
        defer { isLoading = false }
        do {
            let result = try await Task.detached(priority: .userInitiated) {
                let runtime = try AppleToolRuntime.toolRuntime()
                return try (runtime.toolsetDirectory(), runtime.listCustomTools())
            }.value
            directory = result.0
            customTools = result.1
            errorMessage = nil
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    private func save(_ notice: String?, operation: @escaping @Sendable (AppleToolRuntime) throws -> Void) async throws {
        try await Task.detached(priority: .userInitiated) {
            try operation(AppleToolRuntime.toolRuntime())
        }.value
        noticeMessage = notice
        await reloadAll()
    }

    private func createToolset(_ toolset: AppleToolsetDef) async throws {
        try await save(toolset.id.isEmpty ? toolsText("tools.notice.toolset_created", "Toolset created.") : nil) { runtime in
            if toolset.id.isEmpty {
                _ = try runtime.createToolset(toolset)
            } else {
                _ = try runtime.updateToolset(id: toolset.id, toolset: toolset)
            }
        }
    }

    private func importToolset(_ bundle: AppleToolsetExportBundle) async throws {
        try await save(toolsText("tools.notice.toolset_imported", "Toolset imported.")) {
            _ = try $0.importToolset(bundle: bundle)
        }
    }

    private func createCustomTool(_ tool: AppleCustomToolDef, secret: String?) async throws {
        try await save(toolsText("tools.notice.tool_created", "Custom tool created.")) {
            _ = try $0.createCustomTool(tool, secret: secret)
        }
    }

    private func change(_ notice: String?, operation: @escaping @Sendable (AppleToolRuntime) throws -> Void) async {
        isLoading = true
        defer { isLoading = false }
        do {
            try await save(notice, operation: operation)
        } catch {
            noticeMessage = nil
            errorMessage = error.localizedDescription
        }
    }

    private func deleteToolset(_ toolset: AppleToolsetDef) async {
        await change(toolsText("tools.notice.toolset_deleted", "Toolset deleted.")) {
            try $0.deleteToolset(id: toolset.id)
        }
    }

    private func deleteCustomTool(_ tool: AppleCustomToolDef) async {
        await change(toolsText("tools.notice.tool_deleted", "Custom tool deleted.")) {
            try $0.deleteCustomTool(id: tool.id)
        }
    }

    func setToolEnabled(_ tool: AppleCustomToolDef, enabled: Bool) async {
        await change(nil) { runtime in
            var updated = tool
            updated.enabled = enabled
            _ = try runtime.updateCustomTool(id: tool.id, tool: updated)
        }
    }

    func exportToolsetToClipboard(_ toolset: AppleToolsetDef) async {
        do {
            let text = try await Task.detached(priority: .userInitiated) {
                try AppleToolRuntime.toolRuntime().exportToolset(id: toolset.id).prettyPrintedJSON()
            }.value
            #if os(macOS)
            NSPasteboard.general.clearContents()
            guard NSPasteboard.general.setString(text, forType: .string) else {
                errorMessage = toolsText("tools.error.clipboard_failed", "Could not copy JSON to clipboard.")
                return
            }
            #else
            UIPasteboard.general.string = text
            #endif
            noticeMessage = toolsText("tools.notice.exported_clipboard", "Toolset JSON copied to clipboard.")
            errorMessage = nil
        } catch {
            errorMessage = error.localizedDescription
        }
    }
}
