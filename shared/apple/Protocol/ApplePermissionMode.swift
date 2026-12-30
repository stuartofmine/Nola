// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

/// How far a chat may go without asking. The same three modes, words and order in every client.
nonisolated public enum ApplePermissionMode: String, CaseIterable, Codable, Identifiable, Sendable {
    case cautious, workspaceAuto = "workspace_auto", allowAll = "allow_all"

    public var id: String { rawValue }
    public var title: String { ApplePermissionText(.current)("mode." + rawValue) }
    public var detail: String { ApplePermissionText(.current)("modeDesc." + rawValue) }

    /// A run that was frozen with a stricter mode, or the same one, may go on.
    func permitsResuming(frozen: Self) -> Bool {
        Self.allCases.firstIndex(of: self)! >= Self.allCases.firstIndex(of: frozen)!
    }

    /// A chat without a mode of its own uses the default. A mode nobody knows is refused.
    static func configured(_ value: String?, default standard: Self = .workspaceAuto) throws -> Self {
        guard let value else { return standard }
        guard let mode = Self(rawValue: value) else {
            throw DecodingError.dataCorrupted(.init(codingPath: [], debugDescription: "Permission mode must be workspace_auto, cautious, or allow_all."))
        }
        return mode
    }
}
