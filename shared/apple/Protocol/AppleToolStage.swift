// SPDX-License-Identifier: AGPL-3.0-only
// What a tool is doing, as a stage and its icon. The names come from Core.

nonisolated extension CorePresentationPolicy {
    private static let stageNames = toolStages.map { String($0.prefix { $0 != " " }) }
    private static let stageIndex: [String: Int] = {
        var index: [String: Int] = [:]
        for (rank, row) in toolStages.enumerated() {
            for key in row.lowercased().split(separator: " ") { index[String(key)] = rank }
        }
        return index
    }()

    static func toolStage(_ name: String) -> String {
        let parts = name.lowercased().split { "_-.:/".contains($0) || $0.isWhitespace }
        let key = parts.joined(separator: "_")
        if let rank = stageIndex[key] { return stageNames[rank] }
        if parts.count > 2, let rank = stageIndex[parts.suffix(2).joined(separator: "_")] {
            return stageNames[rank]
        }
        guard let rank = parts.compactMap({ stageIndex[String($0)] }).min() else { return "working" }
        return stageNames[rank]
    }

    /// The icon of a stage, the same on the Mac and the iPhone.
    static func stageSymbol(_ stage: String) -> String {
        switch stage {
        case "reading": "doc.text"
        case "searching", "toolLookup": "magnifyingglass"
        case "editing": "pencil.line"
        case "git": "arrow.triangle.merge"
        case "building": "hammer"
        case "testing": "checkmark.seal"
        case "inspectingDevice", "inspecting_device": "iphone"
        case "command": "terminal"
        case "desktop": "macwindow"
        case "web": "globe"
        case "skill": "wand.and.stars"
        case "memory": "brain.head.profile"
        case "savingMemory": "bookmark"
        case "delegating": "arrow.triangle.branch"
        case "compacting": "arrow.down.right.and.arrow.up.left"
        case "analyzing": "sparkles"
        default: "wrench.and.screwdriver"
        }
    }
}
