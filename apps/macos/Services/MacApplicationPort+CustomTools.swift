// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Typed macOS Application Service bridge for Custom Tools & Toolsets Core commands.

import Foundation

extension MacApplicationPort {
    nonisolated private func runCustomToolsCommand<Command: Encodable, Response: Decodable>(
        _ command: Command
    ) throws -> Response {
        let data = try JSONEncoder().encode(command)
        let responseData = try executeRawCommand(data)
        return try JSONDecoder().decode(Response.self, from: responseData)
    }

    nonisolated func listCustomTools() throws -> [AppleCustomToolDef] {
        let response: AppleCustomToolsListResponse = try runCustomToolsCommand(
            AppleCustomToolsCommands.ListCustomTools()
        )
        return response.tools
    }

    nonisolated func createCustomTool(
        _ tool: AppleCustomToolDef,
        secret: String? = nil
    ) throws -> AppleCustomToolDef {
        let trimmedSecret = secret?.trimmingCharacters(in: .whitespacesAndNewlines)
        let response: AppleCustomToolSingleResponse = try runCustomToolsCommand(
            AppleCustomToolsCommands.CreateCustomTool(
                tool: tool,
                secret: trimmedSecret?.isEmpty == true ? nil : trimmedSecret
            )
        )
        return response.tool
    }

    nonisolated func updateCustomTool(
        id: String,
        tool: AppleCustomToolDef,
        secret: String? = nil
    ) throws -> AppleCustomToolDef {
        let response: AppleCustomToolSingleResponse = try runCustomToolsCommand(
            AppleCustomToolsCommands.UpdateCustomTool(id: id, tool: tool, secret: secret)
        )
        return response.tool
    }

    @discardableResult
    nonisolated func deleteCustomTool(id: String) throws -> Bool {
        let response: AppleCustomToolDeleteResponse = try runCustomToolsCommand(
            AppleCustomToolsCommands.DeleteCustomTool(id: id)
        )
        return response.deleted
    }

    nonisolated func testCustomTool(
        id: String,
        arguments: AppleCustomToolJSONValue
    ) throws -> AppleCustomToolTestResponse {
        try runCustomToolsCommand(
            AppleCustomToolsCommands.TestCustomTool(id: id, arguments: arguments)
        )
    }

    nonisolated func listToolsets() throws -> [AppleToolsetDef] {
        try toolsetDirectory().toolsets
    }

    nonisolated func toolsetDirectory() throws -> AppleToolsetsListResponse {
        let response: AppleToolsetsListResponse = try runCustomToolsCommand(
            AppleCustomToolsCommands.ListToolsets()
        )
        return response
    }

    nonisolated func createToolset(_ toolset: AppleToolsetDef) throws -> AppleToolsetDef {
        let response: AppleToolsetSingleResponse = try runCustomToolsCommand(
            AppleCustomToolsCommands.CreateToolset(toolset: toolset)
        )
        return response.toolset
    }

    nonisolated func updateToolset(
        id: String,
        toolset: AppleToolsetDef
    ) throws -> AppleToolsetDef {
        let response: AppleToolsetSingleResponse = try runCustomToolsCommand(
            AppleCustomToolsCommands.UpdateToolset(id: id, toolset: toolset)
        )
        return response.toolset
    }

    @discardableResult
    nonisolated func deleteToolset(id: String) throws -> Bool {
        let response: AppleToolsetDeleteResponse = try runCustomToolsCommand(
            AppleCustomToolsCommands.DeleteToolset(id: id)
        )
        return response.deleted
    }

    nonisolated func exportToolset(id: String) throws -> AppleToolsetExportBundle {
        let response: AppleToolsetExportResponse = try runCustomToolsCommand(
            AppleCustomToolsCommands.ExportToolset(id: id)
        )
        return response.bundle
    }

    nonisolated func importToolset(bundle: AppleToolsetExportBundle) throws -> AppleToolsetDef {
        let response: AppleToolsetSingleResponse = try runCustomToolsCommand(
            AppleCustomToolsCommands.ImportToolset(bundle: bundle)
        )
        return response.toolset
    }
}
