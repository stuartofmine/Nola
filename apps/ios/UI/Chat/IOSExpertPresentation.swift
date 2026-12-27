// SPDX-License-Identifier: AGPL-3.0-only
// Device-local appearance only. Agent identity and execution remain Core-owned.
import SwiftUI
import Combine

@MainActor
final class IOSExpertColorPreferences: ObservableObject {
    static let shared = IOSExpertColorPreferences()
    private let defaults: UserDefaults
    @Published private var stored: Data
    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        stored = defaults.data(forKey: AppleExpertAppearance.storageKey) ?? Data()
    }
    func color(for agentID: String) -> AppleExpertBubbleColor {
        AppleExpertAppearance.selected(stored, agentID: agentID)
    }
    func save(_ color: AppleExpertBubbleColor, for agentID: String) {
        guard let data = AppleExpertAppearance.saving(color, agentID: agentID, in: stored) else { return }
        stored = data
        defaults.set(data, forKey: AppleExpertAppearance.storageKey)
    }
}
