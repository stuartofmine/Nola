// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Typed macOS Application Service bridge for Custom Tools & Toolsets Core commands.

import Foundation

extension MacApplicationPort {
    nonisolated func runCustomToolsCommand<Command: Encodable, Response: Decodable>(
        _ command: Command
    ) throws -> Response {
        let data = try JSONEncoder().encode(command)
        let responseData = try executeRawCommand(data)
        return try JSONDecoder().decode(Response.self, from: responseData)
    }
}
