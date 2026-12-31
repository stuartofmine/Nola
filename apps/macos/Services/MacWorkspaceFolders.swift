// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Asks the person for a folder, and reads the folders that older versions kept outside of Core.

import AppKit
import Foundation

/// Core keeps the folder of every chat. This app is not sandboxed, so a path is all it needs.
@MainActor
final class MacWorkspaceFolders {
    static let shared = MacWorkspaceFolders()
    private static let defaultFolderKey = "nola.mac.workspace.default"
    private static let formerPrefix = "nola.mac.workspace.access.v2."
    private let defaults: UserDefaults

    init(defaults: UserDefaults = .standard) { self.defaults = defaults }

    func choose() async -> URL? {
        let panel = NSOpenPanel()
        panel.title = String(localized: "Choose a Workspace")
        panel.message = String(localized: "Choose the default working directory for this conversation.")
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.allowsMultipleSelection = false
        panel.canCreateDirectories = false
        guard let window = NSApp.keyWindow else { return await panel.begin() == .OK ? panel.url : nil }
        return await panel.beginSheetModal(for: window) == .OK ? panel.url : nil
    }

    /// The folder that new tasks and the extension list start with. It belongs to no chat.
    func chooseDefault() async -> URL? {
        guard let selected = await choose() else { return nil }
        defaults.set(selected.path, forKey: Self.defaultFolderKey)
        return selected
    }

    var defaultFolder: URL? {
        defaults.string(forKey: Self.defaultFolderKey).map { URL(fileURLWithPath: $0, isDirectory: true) }
            ?? formerFolder(key: Self.formerPrefix + "default")
    }

    /// The folder an older version noted for a chat, when Core has none.
    func formerFolder(conversationID: String) -> URL? { formerFolder(key: Self.formerPrefix + conversationID) }

    func forget(conversationID: String) { defaults.removeObject(forKey: Self.formerPrefix + conversationID) }

    func forgetAll() {
        defaults.removeObject(forKey: Self.defaultFolderKey)
        for key in defaults.dictionaryRepresentation().keys where key.hasPrefix(Self.formerPrefix) {
            defaults.removeObject(forKey: key)
        }
    }

    private struct FormerRecord: Decodable {
        struct Grant: Decodable { let id: UUID, bookmark: Data }
        let primaryID: UUID?
        let grants: [Grant]?
    }

    private func formerFolder(key: String) -> URL? {
        guard let data = defaults.data(forKey: key), let record = try? JSONDecoder().decode(FormerRecord.self, from: data),
              let grant = record.grants?.first(where: { $0.id == record.primaryID }) else { return nil }
        var stale = false
        return try? URL(resolvingBookmarkData: grant.bookmark, options: [.withSecurityScope, .withoutUI], relativeTo: nil,
                        bookmarkDataIsStale: &stale)
    }
}
