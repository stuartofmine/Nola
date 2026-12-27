// SPDX-License-Identifier: AGPL-3.0-only
// Presentation only: workspace section localization keys.
import Foundation

extension MacWorkspaceSection {
    var titleKey: String {
        switch self {
        case .chat: "Conversations"
        case .bots: "Bots"
        case .models: "mac.window.model_center"
        case .pluginPage: "Runtime plugins"
        case .extensions: "Capability library"
        case .memory: "Memory & Sources"
        case .automations: "Automations"
        }
    }
}
