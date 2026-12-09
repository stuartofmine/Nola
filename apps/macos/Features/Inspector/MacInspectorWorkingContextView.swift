// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Presents attachments, retrieval, permission, and workspace controls.

import AppKit
import Observation
import SwiftUI

nonisolated private func inspectorAccessText(_ key: String, _ fallback: String) -> String {
    let localized = Bundle.main.localizedString(forKey: key, value: nil, table: nil)
    if localized != key { return localized }
    return Bundle.main.localizedString(forKey: fallback, value: fallback, table: nil)
}

nonisolated private enum MacConversationAccessGroup: String, CaseIterable, Identifiable, Sendable {
    case web
    case memory
    case files
    case clipboard
    case location
    case calendar

    var id: String { rawValue }

    var symbol: String {
        switch self {
        case .web: return "globe"
        case .memory: return "brain"
        case .files: return "doc.text"
        case .clipboard: return "doc.on.clipboard"
        case .location: return "location"
        case .calendar: return "calendar"
        }
    }

    var title: String {
        switch self {
        case .web: return inspectorAccessText("mac.inspector.access.group.web", "Web")
        case .memory: return inspectorAccessText("mac.inspector.access.group.memory", "Memory")
        case .files: return inspectorAccessText("mac.inspector.access.group.files", "Files")
        case .clipboard: return inspectorAccessText("mac.inspector.access.group.clipboard", "Clipboard")
        case .location: return inspectorAccessText("mac.inspector.access.group.location", "Location")
        case .calendar: return inspectorAccessText("mac.inspector.access.group.calendar", "Calendar")
        }
    }
}

struct MacInspectorWorkingContextView: View {
    @Bindable var model: MacWorkspaceModel
    var resourcesOnly = false
    var canReadLocalFiles = true
    @Environment(\.openWindow) private var openWindow
    @Environment(\.macOpenFileReference) private var openFileReference
    @State private var displayedMemoryDefault: Bool?
    @State private var displayedRetrievalDefault: Bool?
    @State private var blockedAccessGroups: Set<String> = []
    @State private var accessErrorMessage: String?

    private var allowsLocalFileActions: Bool {
        canReadLocalFiles && model.executionHost == .local
    }

    private func pendingAttachmentStatus(_ attachment: MacAttachment) -> String {
        switch attachment.status {
        case .extracting:
            return String(localized: "Processing")
        case .ready:
            return attachment.fileType
        case .failed:
            return String(localized: "Failed")
        }
    }

    var body: some View {
        MacInspectorSection(title: resourcesOnly ? String(localized: "inspector.resources", table: "ConversationInspector") : String(localized: "Working Context", table: "Chat"), showsTitle: resourcesOnly) {
          if resourcesOnly {
            let conversationAttachments = model.selectedConversationAttachments
            if model.attachments.isEmpty && conversationAttachments.isEmpty {
                MacInspectorEmptyState(
                    symbol: "paperclip",
                    message: String(localized: "No attached files")
                )
            }

            if !model.attachments.isEmpty {
                ForEach(model.attachments) { attachment in
                    Button {
                        openFileReference(.init(url: attachment.url, line: nil, column: nil))
                    } label: {
                        MacInspectorRow(
                            symbol: attachment.status == .failed ? "exclamationmark.doc" : "doc",
                            title: attachment.name,
                            value: pendingAttachmentStatus(attachment)
                        )
                    }
                    .buttonStyle(.plain)
                    .help(attachment.errorMessage ?? attachment.name)
                }
            }

            if !conversationAttachments.isEmpty {
                ForEach(conversationAttachments) { attachment in
                    if allowsLocalFileActions {
                        Button {
                            openFileReference(.init(url: attachment.url, line: nil, column: nil))
                        } label: {
                            MacInspectorRow(
                                symbol: "paperclip",
                                title: attachment.name,
                                value: (attachment.locationLabel as NSString).abbreviatingWithTildeInPath
                            )
                        }
                        .buttonStyle(.plain)
                        .help((attachment.url.path as NSString).abbreviatingWithTildeInPath)
                        .contextMenu {
                            Button(String(localized: "Preview")) {
                                openFileReference(.init(url: attachment.url, line: nil, column: nil))
                            }
                            Button(String(localized: "Reveal in Finder")) {
                                NSWorkspace.shared.activateFileViewerSelecting([attachment.url])
                            }
                            Button(String(localized: "Open with Default App")) {
                                NSWorkspace.shared.open(attachment.url)
                            }
                            Divider()
                            Button(String(localized: "Copy Path")) {
                                NSPasteboard.general.clearContents()
                                NSPasteboard.general.setString(attachment.url.path, forType: .string)
                            }
                        }
                    } else {
                        MacInspectorRow(
                            symbol: "paperclip",
                            title: attachment.name,
                            value: String(localized: "Remote Host")
                        )
                        .opacity(0.85)
                        .help(String(localized: "This file belongs to a remote Host.", table: "Chat"))
                        .contextMenu {
                            Button(attachment.url.isFileURL ? String(localized: "Copy Path") : String(localized: "Copy URI")) {
                                NSPasteboard.general.clearContents()
                                NSPasteboard.general.setString(
                                    attachment.url.isFileURL ? attachment.url.path : attachment.url.absoluteString,
                                    forType: .string
                                )
                            }
                        }
                    }
                }
            }
          } else {
            VStack(alignment: .leading, spacing: 6) {
                MacHorizontalDropdownBar(
                    symbol: "brain.head.profile",
                    title: String(localized: "Long-term Memory"),
                    selectionTitle: memoryOverrideDisplayTitle,
                    identifier: "mac-inspector-memory-override",
                    options: [
                        MacDropdownOption(
                            id: "default",
                            title: String(localized: "Default"),
                            isSelected: model.memoryEnabledOverride == nil
                        ) {
                            model.memoryEnabledOverride = nil
                        },
                        MacDropdownOption(
                            id: "enabled",
                            title: String(localized: "Enabled"),
                            isSelected: model.memoryEnabledOverride == true
                        ) {
                            model.memoryEnabledOverride = true
                        },
                        MacDropdownOption(
                            id: "disabled",
                            title: String(localized: "Disabled"),
                            isSelected: model.memoryEnabledOverride == false
                        ) {
                            model.memoryEnabledOverride = false
                        }
                    ]
                )
                Text(String(localized: "Use long-term memory and preferences learned across conversations."))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 2)
            }
            MacInspectorToggleRow(
                symbol: "text.magnifyingglass",
                title: String(localized: "Use Retrieval"),
                detail: String(localized: "Recall relevant indexed context for this conversation."),
                isOn: Binding(
                    get: { model.retrievalEnabledForDisplay(inheritedDefault: displayedRetrievalDefault ?? true) },
                    set: { model.retrievalEnabled = $0 }
                )
            )
            .disabled(displayedRetrievalDefault == nil && model.selectedConversation?.retrievalEnabledOverride == nil)

            conversationCapabilityAccessSection
          }
        }
        .task(id: model.modelConfigurationRevision) {
            guard !resourcesOnly else { return }
            let value = await model.memoryDefaultForDisplay()
            guard !Task.isCancelled else { return }
            displayedMemoryDefault = value
            let retrieval = await model.retrievalDefaultForDisplay()
            guard !Task.isCancelled else { return }
            displayedRetrievalDefault = retrieval
        }
        .task(id: model.selectedConversationID) {
            guard !resourcesOnly else { return }
            await loadConversationAccess()
        }
    }

    @ViewBuilder
    private var conversationCapabilityAccessSection: some View {
        let hasConversation = model.selectedConversationID != nil
        let isOverridden = !blockedAccessGroups.isEmpty

        VStack(alignment: .leading, spacing: 8) {
            Divider()
                .padding(.vertical, 2)

            HStack(spacing: 6) {
                Text(inspectorAccessText("mac.inspector.access.title", "Capability Access"))
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
                Spacer()
                if isOverridden {
                    HStack(spacing: 4) {
                        Text(inspectorAccessText("mac.inspector.access.status.overridden", "Overridden"))
                            .font(.caption2.weight(.medium))
                            .foregroundStyle(.orange)
                        Text(verbatim: "·")
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                        Button(inspectorAccessText("mac.inspector.access.reset", "Reset")) {
                            resetConversationAccess()
                        }
                        .buttonStyle(.plain)
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(Color.accentColor)
                        .accessibilityIdentifier("mac-inspector-access-reset")
                    }
                    .padding(.horizontal, 7)
                    .padding(.vertical, 2)
                    .background(Color.orange.opacity(0.12), in: Capsule())
                } else {
                    Text(inspectorAccessText("mac.inspector.access.status.inherited", "Inherited"))
                        .font(.caption2.weight(.medium))
                        .foregroundStyle(.secondary)
                        .padding(.horizontal, 7)
                        .padding(.vertical, 2)
                        .background(Color.secondary.opacity(0.12), in: Capsule())
                }
            }

            if let accessErrorMessage {
                Text(accessErrorMessage)
                    .font(.caption2)
                    .foregroundStyle(.red)
            }

            LazyVGrid(
                columns: [
                    GridItem(.flexible(), spacing: 6),
                    GridItem(.flexible(), spacing: 6),
                ],
                spacing: 6
            ) {
                ForEach(MacConversationAccessGroup.allCases) { group in
                    let isAllowed = !blockedAccessGroups.contains(group.rawValue)
                    Toggle(
                        isOn: Binding(
                            get: { isAllowed },
                            set: { allowed in
                                setConversationAccess(group: group.rawValue, allowed: allowed)
                            }
                        )
                    ) {
                        Label(group.title, systemImage: group.symbol)
                            .font(.caption)
                            .lineLimit(1)
                    }
                    .toggleStyle(.checkbox)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .disabled(!hasConversation)
                    .accessibilityIdentifier("mac-inspector-access-\(group.rawValue)")
                }
            }
        }
    }

    private func loadConversationAccess() async {
        guard let conversationID = model.selectedConversationID, !conversationID.isEmpty else {
            blockedAccessGroups = []
            accessErrorMessage = nil
            return
        }
        let result = await Task.detached(priority: .userInitiated) {
            Self.executeAccessCommand([
                "type": "get_conversation_access",
                "conversation_id": conversationID,
            ])
        }.value
        guard !Task.isCancelled, model.selectedConversationID == conversationID else { return }
        switch result {
        case .success(let blocked):
            blockedAccessGroups = blocked
            accessErrorMessage = nil
        case .failure:
            blockedAccessGroups = []
        }
    }

    private func setConversationAccess(group: String, allowed: Bool) {
        guard let conversationID = model.selectedConversationID, !conversationID.isEmpty else { return }
        let previous = blockedAccessGroups
        if allowed {
            blockedAccessGroups.remove(group)
        } else {
            blockedAccessGroups.insert(group)
        }
        Task {
            let result = await Task.detached(priority: .userInitiated) {
                Self.executeAccessCommand([
                    "type": "set_conversation_access",
                    "conversation_id": conversationID,
                    "group": group,
                    "allowed": allowed,
                ])
            }.value
            guard model.selectedConversationID == conversationID else { return }
            switch result {
            case .success(let blocked):
                blockedAccessGroups = blocked
                accessErrorMessage = nil
            case .failure(let error):
                blockedAccessGroups = previous
                accessErrorMessage = error.localizedDescription
            }
        }
    }

    private func resetConversationAccess() {
        guard let conversationID = model.selectedConversationID, !conversationID.isEmpty else { return }
        let groupsToUnblock = Array(blockedAccessGroups)
        guard !groupsToUnblock.isEmpty else { return }
        let previous = blockedAccessGroups
        blockedAccessGroups = []
        Task {
            var latestBlocked: Set<String> = []
            var firstError: Error?
            for group in groupsToUnblock {
                let result = await Task.detached(priority: .userInitiated) {
                    Self.executeAccessCommand([
                        "type": "set_conversation_access",
                        "conversation_id": conversationID,
                        "group": group,
                        "allowed": true,
                    ])
                }.value
                switch result {
                case .success(let blocked):
                    latestBlocked = blocked
                case .failure(let error):
                    if firstError == nil { firstError = error }
                }
            }
            guard model.selectedConversationID == conversationID else { return }
            if let firstError {
                blockedAccessGroups = previous
                accessErrorMessage = firstError.localizedDescription
            } else {
                blockedAccessGroups = latestBlocked
                accessErrorMessage = nil
            }
        }
    }

    nonisolated private static func executeAccessCommand(_ payload: [String: Any]) -> Result<Set<String>, Error> {
        do {
            let commandData = try JSONSerialization.data(withJSONObject: payload)
            let responseData = try MacApplicationPort.shared.executeRawCommand(commandData)
            guard let json = try JSONSerialization.jsonObject(with: responseData) as? [String: Any] else {
                return .success([])
            }
            let blocked = (json["blocked"] as? [String]) ?? []
            return .success(Set(blocked))
        } catch {
            return .failure(error)
        }
    }

    private var memoryOverrideDisplayTitle: String {
        switch model.memoryEnabledOverride {
        case .some(true):
            return String(localized: "Enabled")
        case .some(false):
            return String(localized: "Disabled")
        case .none:
            if let displayedMemoryDefault {
                let fallback = displayedMemoryDefault ? String(localized: "Enabled") : String(localized: "Disabled")
                return "\(String(localized: "Default")) · \(fallback)"
            }
            return String(localized: "Default")
        }
    }
}
