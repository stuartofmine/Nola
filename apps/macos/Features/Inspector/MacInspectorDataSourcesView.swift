// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Presents conversation-scoped data-source access and override commands.

import AppKit
import Observation
import SwiftUI

struct MacInspectorDataSourcesView: View {
    @Bindable var model: MacWorkspaceModel
    let dataRegistry: MacDataSourceRegistry
    let platformData: MacPlatformDataService
    let webSources: MacWebSourceStore
    @Environment(\.openWindow) private var openWindow
    @Environment(\.locale) private var locale
    private struct DisplayKey: Equatable {
        let conversationID: String?
        let sourceIDs: [String]
        let revision: UInt64
        let model: String?
        let activation: UInt64
        let remote: Bool
    }
    @State private var loadedKey: DisplayKey?
    @State private var selections: [String: MacConversationSourceSelection] = [:]
    @State private var readError: String?
    @State private var activation: UInt64 = 0

    // Only web:* and OS adapters reside on the client. Other connectors run
    // inside the conversation's own Core via document_search.
    private var documentSources: [MacCanonicalDataSource] {
        model.executionHost == .remote ? [] : dataRegistry.customCanonicalSources
    }

    private var displayKey: DisplayKey {
        DisplayKey(conversationID: model.selectedConversationID,
            sourceIDs: platformData.snapshots.filter { $0.kind.supportsChatContext }.map(\.sourceID)
                + webSources.sources.map(\.dataSourceID) + documentSources.map(\.id), revision: dataRegistry.overrideDisplayRevision,
            model: model.executionHost == .remote ? "connectedHost:" : model.selectedModelOption?.id,
            activation: activation, remote: model.executionHost == .remote)
    }

    var body: some View {
        let key = displayKey
        MacInspectorSection(title: String(localized: "Data Sources", table: "Chat"), showsDivider: false) {
            HStack(alignment: .firstTextBaseline) {
                Text(String(localized: "Available in This Conversation", table: "Chat"))
                    .font(.system(size: MacDesignTokens.Typography.inspectorCaption, weight: .medium))
                    .foregroundStyle(.secondary)
                Spacer()
                Button {
                    MacMainChatNavigationHandoff.openSectionInMainWorkspace("memory", openWindow: openWindow)
                } label: {
                    Text(String(localized: "Manage", table: "Chat"))
                        .font(.system(size: MacDesignTokens.Typography.inspectorCaption, weight: .medium))
                }
                .buttonStyle(MacPressFeedbackButtonStyle())
                .foregroundStyle(.tint)
            }

            if key.remote {
                if let host = model.deviceSourceHost {
                    Toggle(isOn: Binding(get: { host.deviceSourceGrant != nil }, set: { enabled in
                        do {
                            guard model.deviceSourceHost == host else { throw MacRemoteHostError.notConfigured }
                            try MacRemoteHostConfigurationStore.shared.setDeviceSourceAccess(enabled, for: host)
                        } catch { readError = error.localizedDescription }
                    })) {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(String(localized: "mac.sources.share", table: "Chat")).font(.body.weight(.medium))
                            Text(verbatim: host.displayName).font(.subheadline)
                        }
                        .foregroundStyle(.primary)
                    }
                    .toggleStyle(.macSwitch)
                    .accessibilityIdentifier("mac-inspector-device-sources")
                    Text(String(localized: "mac.sources.consent", table: "Chat"))
                        .font(.subheadline).foregroundStyle(.primary).fixedSize(horizontal: false, vertical: true)
                } else {
                    Text(String(localized: "Please reconnect to the Host bound to this conversation."))
                        .font(.subheadline).foregroundStyle(.primary)
                }
            }
            if let readError {
                VStack(alignment: .leading, spacing: 6) {
                    Label(readError, systemImage: "exclamationmark.triangle")
                        .font(.callout).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    Button(String(localized: "Retry")) { activation &+= 1 }
                        .buttonStyle(MacPressFeedbackButtonStyle())
                }
                .accessibilityIdentifier("mac-inspector-data-source-error")
            } else if loadedKey != key {
                ProgressView().controlSize(.small)
                    .accessibilityLabel(String(localized: "Loading"))
            }
            if let persistenceError = dataRegistry.persistenceError {
                Label(persistenceError, systemImage: "exclamationmark.triangle")
                    .font(.callout).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("mac-inspector-data-source-save-error")
            }
            VStack(spacing: 0) {
                ForEach(platformData.snapshots.filter { $0.kind.supportsChatContext }) { snapshot in
                    conversationSourceRow(
                        sourceID: snapshot.sourceID,
                        title: snapshot.title,
                        symbol: snapshot.symbol,
                        fallback: .conversationOptIn,
                        isAvailable: snapshot.authorization == .available,
                        platform: snapshot
                    )
                    if snapshot.id != platformData.snapshots.filter({ $0.kind.supportsChatContext }).last?.id
                        || !webSources.sources.isEmpty || !documentSources.isEmpty {
                        Divider().padding(.leading, 44)
                    }
                }
                ForEach(webSources.sources) { source in
                    conversationSourceRow(
                        sourceID: source.dataSourceID,
                        title: source.name,
                        symbol: "network",
                        fallback: source.isEnabled ? .defaultEnabled : .conversationOptIn,
                        isAvailable: source.isEnabled
                    )
                    if source.id != webSources.sources.last?.id || !documentSources.isEmpty {
                        Divider().padding(.leading, 44)
                    }
                }
                ForEach(documentSources, id: \.id) { source in
                    conversationSourceRow(
                        sourceID: source.id, title: source.name, symbol: source.kind.symbolName,
                        fallback: MacDataSourceAccessPolicy(rawValue: source.accessPolicy) ?? .conversationOptIn,
                        isAvailable: selections[source.id]?.canSelect == true
                    )
                    if source.id != documentSources.last?.id { Divider().padding(.leading, 44) }
                }
            }
            .background(
                MacDesignColor.panel,
                in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
            )
            .overlay {
                RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
                    .strokeBorder(MacDesignColor.glassRim, lineWidth: 1)
            }


        }
        .task(id: key) {
            if loadedKey != key {
                loadedKey = nil
            }
            readError = nil
            do {
                let resolved = try await dataRegistry.displayedSelections(conversationID: key.conversationID, model: key.model)
                guard !Task.isCancelled else { return }
                selections = resolved
                loadedKey = key
            } catch {
                guard !Task.isCancelled else { return }
                readError = error.localizedDescription
            }
        }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            activation &+= 1
        }
        .onReceive(NotificationCenter.default.publisher(for: .nolaMacConfigurationDidChange)) { _ in
            activation &+= 1
        }
        .onCoreChange([.dataSources, .conversationState]) {
            dataRegistry.reloadCanonicalSources()
            activation &+= 1
        }
    }

    private func conversationSourceRow(
        sourceID: String,
        title: String,
        symbol: String,
        fallback: MacDataSourceAccessPolicy,
        isAvailable: Bool,
        platform: MacDataSourceSnapshot? = nil
    ) -> some View {
        let key = displayKey
        let policy = dataRegistry.policy(for: sourceID, fallback: fallback)
        let selection = loadedKey == key ? selections[sourceID] : nil
        let override = selection?.localOverride
        let isEnabled = selection?.enabled == true
        let canEnable = isAvailable && selection?.canSelect == true
        let binding = Binding(
            get: { isEnabled },
            set: { enabled in
                guard !enabled || canEnable else { return }
                setOverride(enabled, sourceID: sourceID, key: key)
            }
        )

        let needsAccess = platform.map { $0.authorization != .available } ?? false
        let status: String
        if policy == .blocked {
            status = sourcePolicyTitle(policy)
        } else if let platform, needsAccess {
            status = platform.authorization.title
        } else if selection?.canSelect == false || !isAvailable {
            status = String(localized: "Unavailable")
        } else if let override, override != .inherit {
            status = isEnabled ? String(localized: "Enabled") : String(localized: "Disabled")
        } else {
            status = sourcePolicyTitle(policy)
        }
        return VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 9) {
                Image(systemName: symbol)
                    .font(.system(size: MacDesignTokens.Typography.inspectorDetail, weight: .semibold))
                    .foregroundStyle(isAvailable ? Color.accentColor : Color.secondary)
                    .frame(width: 26, height: 26)
                    .background(
                        (isAvailable ? Color.accentColor : Color.primary).opacity(isAvailable ? 0.075 : 0.028),
                        in: Circle()
                    )
                VStack(alignment: .leading, spacing: 2) {
                    Text(title)
                        .font(.system(size: MacDesignTokens.Typography.inspectorBody, weight: .medium))
                        .lineLimit(1)
                    Text(status)
                        .font(.system(size: MacDesignTokens.Typography.inspectorDetail))
                        .foregroundStyle(.secondary)
                }
                Spacer(minLength: 4)
                if let override, override != .inherit, key.conversationID != nil {
                    Button {
                        setOverride(nil, sourceID: sourceID, key: key)
                    } label: {
                        Image(systemName: "arrow.uturn.backward.circle")
                            .font(.system(size: MacDesignTokens.Typography.inspectorDetail))
                    }
                    .buttonStyle(MacPressFeedbackButtonStyle())
                    .foregroundStyle(.secondary)
                    .help(String(localized: "Use Global Setting"))
                    .accessibilityLabel("\(title): \(String(localized: "Use Global Setting"))")
                }
                if let platform, needsAccess, policy != .blocked {
                    permissionControl(platform, key: key)
                } else {
                    Toggle(title, isOn: binding)
                        .toggleStyle(.macSwitchControl)
                        .accessibilityLabel(title)
                        .disabled(key.conversationID == nil || (!isEnabled && !canEnable))
                        .help(readError ?? title)
                }
            }
            // A restricted grant can become effective again later. Revocation
            // must also work when OS permission controls replace the switch.
            if override == .enabled, !canEnable || !isEnabled, key.conversationID != nil {
                let label = ApplePermissionText(locale)("dataSources.revokeAccess")
                Button(label) {
                    setOverride(false, sourceID: sourceID, key: key)
                }
                .buttonStyle(.borderless)
                .foregroundStyle(.tint)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.leading, 35)
                .accessibilityLabel("\(title), \(label)")
            }
            if let platform, let error = platformData.permissionRequestErrors[platform.kind] {
                Text(error)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.leading, 35)
            }
        }
        .padding(.horizontal, 9)
        .padding(.vertical, 7)
    }

    private func setOverride(_ enabled: Bool?, sourceID: String, key: DisplayKey) {
        guard let owner = key.conversationID, loadedKey == key, displayKey == key else { return }
        dataRegistry.setConversationOverride(enabled, sourceID: sourceID, conversationID: owner, model: key.model)
    }

    private func matchesTarget(_ key: DisplayKey) -> Bool {
        let current = displayKey
        return current.conversationID == key.conversationID && current.model == key.model && current.remote == key.remote
    }

    @ViewBuilder
    private func permissionControl(_ source: MacDataSourceSnapshot, key: DisplayKey) -> some View {
        Group {
            if source.authorization == .notDetermined, source.kind != .health, let owner = key.conversationID {
                if platformData.requestingAccess.contains(source.kind) {
                    ProgressView().controlSize(.small)
                        .accessibilityLabel(String(localized: "mac.data_center.permission.requesting", defaultValue: "Requesting access…"))
                } else {
                    let label = String(localized: "mac.inspector.source.authorize", defaultValue: "Allow & enable")
                    Button(label) {
                        let previous = selections[source.sourceID]?.localOverride ?? .inherit
                        Task {
                            await platformData.requestAccess(for: source.kind)
                            guard matchesTarget(key) else { return }
                            do {
                                let resolved = try await dataRegistry.displayedSelections(
                                    conversationID: owner, model: key.model)
                                guard matchesTarget(key) else { return }
                                if let row = resolved[source.sourceID], row.canSelect,
                                   (row.localOverride ?? .inherit) == previous,
                                   platformData.snapshots.contains(where: { $0.kind == source.kind && $0.authorization == .available }) {
                                    dataRegistry.setConversationOverride(true, sourceID: source.sourceID,
                                        conversationID: owner, model: key.model)
                                }
                                activation &+= 1
                            } catch {
                                if matchesTarget(key) { readError = error.localizedDescription }
                            }
                        }
                    }
                    .disabled(loadedKey != key)
                    .accessibilityLabel("\(source.title), \(label)")
                }
            } else if source.authorization == .denied || source.authorization == .restricted {
                let label = String(localized: "mac.data_center.permission.settings", defaultValue: "System Settings")
                Button(label) {
                    if let url = URL(string: source.kind.permissionSettingsURL) { NSWorkspace.shared.open(url) }
                }
                .accessibilityLabel("\(source.title), \(label)")
            }
        }
        .buttonStyle(.borderless)
        .font(.system(size: MacDesignTokens.Typography.inspectorCaption, weight: .medium))
        .foregroundStyle(.tint)
        .fixedSize(horizontal: false, vertical: true)
    }

    private func sourcePolicyTitle(_ policy: MacDataSourceAccessPolicy) -> String {
        switch policy {
        case .defaultEnabled: return String(localized: "Default On")
        case .conversationOptIn: return String(localized: "Optional")
        case .askWhenRelevant: return String(localized: "Ask When Relevant")
        case .blocked: return String(localized: "Blocked")
        }
    }
}
