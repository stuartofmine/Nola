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
    private struct DisplayKey: Equatable {
        let conversationID: String?
        let sourceIDs: [String]
        let revision: UInt64
        let disclosesToCloud: Bool
        let activation: UInt64
    }
    @State private var loadedKey: DisplayKey?
    @State private var displayedOverrides: [String: Bool] = [:]
    @State private var selections: [String: MacConversationSourceSelection] = [:]
    @State private var readError: String?
    @State private var activation: UInt64 = 0

    private var displayKey: DisplayKey {
        DisplayKey(conversationID: model.selectedConversationID,
            sourceIDs: platformData.snapshots.filter { $0.kind.supportsChatContext }.map(\.sourceID)
                + webSources.sources.map(\.dataSourceID), revision: dataRegistry.overrideDisplayRevision,
            disclosesToCloud: model.selectedModelOption?.isLocal != true, activation: activation)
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

            if let readError {
                VStack(alignment: .leading, spacing: 6) {
                    Label(readError, systemImage: "exclamationmark.triangle")
                        .font(.callout).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    Button(String(localized: "Retry")) { activation &+= 1 }
                        .buttonStyle(MacPressFeedbackButtonStyle())
                }
                .accessibilityIdentifier("mac-inspector-data-source-error")
            } else if loadedKey?.conversationID != key.conversationID {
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
                        || !webSources.sources.isEmpty {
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
                    if source.id != webSources.sources.last?.id {
                        Divider().padding(.leading, 44)
                    }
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
            if loadedKey?.conversationID != key.conversationID {
                loadedKey = nil
            }
            readError = nil
            do {
                let resolved = try await dataRegistry.displayedSelections(conversationID: key.conversationID, disclosesToCloud: key.disclosesToCloud)
                let values = try await dataRegistry.loadOverridesForDisplay(
                    conversationID: key.conversationID, sourceIDs: key.sourceIDs)
                guard !Task.isCancelled else { return }
                selections = resolved
                displayedOverrides = values
                loadedKey = key
            } catch {
                guard !Task.isCancelled else { return }
                readError = error.localizedDescription
            }
        }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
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
        let conversationID = model.selectedConversationID
        let policy = dataRegistry.policy(for: sourceID, fallback: fallback)
        let isLoaded = loadedKey?.conversationID == displayKey.conversationID && loadedKey != nil
        let override = isLoaded ? displayedOverrides[sourceID] : nil
        let binding = Binding(
            get: {
                isLoaded && selections[sourceID]?.enabled == true
            },
            set: { enabled in
                guard let conversationID else { return }
                dataRegistry.setConversationOverride(
                    enabled,
                    sourceID: sourceID,
                    conversationID: conversationID
                )
            }
        )

        let needsAccess = platform.map { $0.authorization != .available } ?? false
        let status = needsAccess && policy != .blocked ? platform?.authorization.title : nil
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
                    Text(status ?? sourcePolicyTitle(policy))
                        .font(.system(size: MacDesignTokens.Typography.inspectorDetail))
                        .foregroundStyle(.secondary)
                }
                Spacer(minLength: 4)
                if override != nil, let conversationID {
                    Button {
                        dataRegistry.setConversationOverride(
                            nil,
                            sourceID: sourceID,
                            conversationID: conversationID
                        )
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
                    permissionControl(platform, key: displayKey)
                } else {
                    Toggle(title, isOn: binding)
                        .toggleStyle(.macSwitchControl)
                        .accessibilityLabel(title)
                        .disabled(!isLoaded || conversationID == nil || (selections[sourceID]?.canSelect != true && override == nil) || (!isAvailable && selections[sourceID]?.enabled != true))
                        .help(readError ?? title)
                }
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
                        Task {
                            await platformData.requestAccess(for: source.kind)
                            guard model.selectedConversationID == owner else { return }
                            do {
                                let resolved = try await dataRegistry.displayedSelections(
                                    conversationID: owner, disclosesToCloud: key.disclosesToCloud)
                                guard model.selectedConversationID == owner else { return }
                                if resolved[source.sourceID]?.canSelect == true,
                                   platformData.snapshots.contains(where: { $0.kind == source.kind && $0.authorization == .available }) {
                                    dataRegistry.setConversationOverride(true, sourceID: source.sourceID, conversationID: owner)
                                }
                                activation &+= 1
                            } catch {
                                if model.selectedConversationID == owner { readError = error.localizedDescription }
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
