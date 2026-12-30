// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Implements DataSourceDetailView logic in the iOS UI layer.
// - Interfaces:
//   - DataSourceDetailView
//   - InfoRow
// - APIs:
//   - none
//
//
//  DataSourceDetailView.swift
//  Nola
//
// Comment in English.
//

import SwiftUI

/// A failed source must not be reported as a successful empty read.
nonisolated enum DataSourceBatchRead {
    static func collect<Value: Sendable>(reads: [@Sendable () async throws -> [Value]]) async throws -> [Value] {
        try Task.checkCancellation()
        return try await withThrowingTaskGroup(of: [Value].self) { group in
            for read in reads { group.addTask { try await read() } }
            var collected: [Value] = []
            for try await values in group { collected.append(contentsOf: values) }
            try Task.checkCancellation()
            return collected
        }
    }
}

// Comment in English.

struct DataSourceDetailView: View {
    @EnvironmentObject var container: ServiceContainer
    @Environment(\.scenePhase) private var scenePhase
    let sourceType: DataSourceType
    @Environment(\.dismiss) var dismiss
    
    private enum DetailAlert: Identifiable {
        case permission
        case error(String)

        var id: String {
            switch self {
            case .permission: return "permission"
            case .error(let message): return "error:\(message)"
            }
        }

        var title: String {
            switch self {
            case .permission: return L10n.dataSourceDetailPermissionAlertTitle
            case .error: return L10n.dataSourceDetailErrorAlertTitle
            }
        }
    }

    @ObservedObject private var statusStore = DataSourceStatusStore.shared
    @State private var activeAlert: DetailAlert?
    @State private var isRefreshing = false
    private var runtimeState: DataSourceRuntimeState { statusStore.state(for: sourceType) }
    private var permissionStatus: AuthorizationStatus { runtimeState.permission }
    @State private var policySaveError: String?
    @State private var accessPolicy: URLDataSourceAccessPolicy = .conversationOptIn
    @StateObject private var healthDashboard = HealthDashboardStore.shared

    init(sourceType: DataSourceType, healthDashboard: HealthDashboardStore? = nil) {
        self.sourceType = sourceType
        _healthDashboard = StateObject(wrappedValue: healthDashboard ?? HealthDashboardStore.shared)
    }
    
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                DataSourceDetailHero(sourceType: sourceType, state: runtimeState)

                Button {
                    performPrimaryAction()
                } label: {
                    HStack(spacing: 9) {
                        if isRefreshing {
                            ProgressView().tint(DesignTokens.choiceSelectedForegroundColor)
                        } else {
                            Image(systemName: primaryActionIcon)
                                .contentTransition(.symbolEffect(.replace))
                        }
                        Text(primaryActionTitle)
                            .fontWeight(.semibold)
                            .contentTransition(.opacity)
                        Spacer()
                    }
                    .animation(DesignTokens.responsiveAnimation, value: runtimeState.phase)
                    .frame(maxWidth: .infinity)
                    .padding(.horizontal, 16)
                    .padding(.vertical, 13)
                    .frame(minHeight: 44)
                    .contentShape(Rectangle())
                }
                .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: 15))
                .accessibilityIdentifier("data.source.primaryAction")
                .disabled(!primaryActionEnabled)

                if sourceType == .health, container.healthDataSourceEnabled, [.ready, .stale].contains(runtimeState.phase) {
                    DataSourceDetailCard(
                        title: L10n.dataSourceDetailSectionHealthOverview,
                        icon: "heart.text.square.fill",
                        tint: DesignTokens.dangerColor
                    ) {
                        HealthDashboardView(store: healthDashboard)
                    }
                }

                DataSourceDetailCard(
                    title: NSLocalizedString("data_sources.runtime.detail.access_title", value: "Access", comment: "Data source access card title"),
                    icon: "hand.raised.fill",
                    tint: sourceType.color
                ) {
                    InfoRow(label: L10n.dataSourceDetailStatPermissionStatus, value: permissionStatus.displayText)
                    Divider()
                    InfoRow(
                        label: NSLocalizedString("data_sources.runtime.detail.last_success", value: "Last successful read", comment: "Last successful read label"),
                        value: runtimeState.lastReadAt.map(timeAgoString) ?? NSLocalizedString("data_sources.runtime.never_read", value: "No successful read yet", comment: "No successful read")
                    )
                    Divider()
                    InfoRow(label: L10n.dataSourceDetailInfoEventCount, value: runtimeState.itemCount.map(String.init) ?? "—")
                }

                if sourceType != .url {
                    DataSourceDetailCard(
                        title: NSLocalizedString("data_source.policy.section", value: "Context access", comment: "Data source policy section title"),
                        icon: "switch.2",
                        tint: .teal
                    ) {
                        HStack(spacing: 12) {
                            Label(
                                NSLocalizedString("data_source.policy.title", value: "Default access", comment: "Data source policy picker title"),
                                systemImage: accessPolicy.systemImageName
                            )
                            .font(.subheadline.weight(.semibold))
                            Spacer(minLength: 8)
                            Picker(NSLocalizedString("data_source.policy.title", value: "Default access", comment: "Data source policy picker title"), selection: Binding(get: { accessPolicy }, set: saveAccessPolicy)) {
                                ForEach(URLDataSourceAccessPolicy.allCases) { policy in
                                    Text(policy.displayName).tag(policy)
                                }
                            }
                            .labelsHidden()
                            .pickerStyle(.menu)
                            .accessibilityIdentifier("data.source.access.policy")
                        }

                        Text(accessPolicy.summaryText)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                            .accessibilityIdentifier("data.source.policy.summary")

                        if let policySaveError {
                            Label(policySaveError, systemImage: "exclamationmark.circle")
                                .font(.footnote).foregroundStyle(DesignTokens.dangerColor)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                }

                DataSourceDetailCard(
                    title: NSLocalizedString("data_sources.runtime.detail.contributes_title", value: "What Nola can use", comment: "Data source contribution card title"),
                    icon: "text.viewfinder",
                    tint: DesignTokens.infoColor
                ) {
                    Text(sourceType.supportedEvents)
                        .font(.subheadline.weight(.medium))
                    Text(sourceType.usageDescription)
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }

                if let error = runtimeState.errorMessage {
                    DataSourceDetailCard(
                        title: L10n.dataSourceDetailSectionError,
                        icon: "exclamationmark.triangle.fill",
                        tint: DesignTokens.dangerColor
                    ) {
                        Text(error)
                            .font(.callout)
                            .foregroundStyle(.secondary)
                            .textSelection(.enabled)
                    }
                }
            }
            .padding(.horizontal, 16)
            .padding(.top, 12)
            .padding(.bottom, 28)
        }
        .background(DesignTokens.backgroundColor)
        .accessibilityIdentifier("data.source.detail.\(sourceType.rawValue)")
        .navigationTitle(sourceType.displayName)
        .navigationBarTitleDisplayMode(.inline)
        .task(id: sourceType) {
            accessPolicy = SystemDataSourceAccessPolicyStore(applicationRuntime: container.applicationRuntime).policy(for: sourceType)
            await refreshData()
        }
        .onChange(of: scenePhase) { _, newPhase in
            guard newPhase == .active else { return }
            Task {
                if sourceType == .health {
                    await container.healthDataSource?.invalidateSyncCache()
                }
                await refreshData()
            }
        }
        .onReceive(NotificationCenter.default.publisher(for: .nolaHealthDataDidChange)) { notification in
            guard sourceType == .health, container.healthDataSourceEnabled,
                  notification.object as? HealthDashboardStore !== healthDashboard else { return }
            Task { await refreshData() }
        }
        .refreshable {
            if sourceType == .health { await container.healthDataSource?.invalidateSyncCache() }
            await refreshData()
        }
        .alert(
            activeAlert?.title ?? "",
            isPresented: Binding(
                get: { activeAlert != nil },
                set: { if !$0 { activeAlert = nil } }
            ),
            presenting: activeAlert
        ) { alert in
            switch alert {
            case .permission:
                Button(L10n.cancel, role: .cancel) {}
                Button(L10n.permissionGoToSettings) {
                    openSettings()
                }
            case .error:
                Button(L10n.ok, role: .cancel) {}
            }
        } message: { alert in
            switch alert {
            case .permission:
                Text(L10n.format("data_source_detail.permission_alert.message_format", sourceType.displayName))
            case .error(let message):
                Text(message)
            }
        }
    }

    private func saveAccessPolicy(_ policy: URLDataSourceAccessPolicy) {
        guard policy != accessPolicy else { return }
        do {
            try SystemDataSourceAccessPolicyStore(applicationRuntime: container.applicationRuntime).setPolicy(policy, for: sourceType)
            accessPolicy = policy
            policySaveError = nil
        } catch {
            policySaveError = String(localized: "personal.capabilities.error") + "\n" + error.localizedDescription
        }
    }

    private var primaryActionTitle: String {
        switch runtimeState.phase {
        case .needsPermission:
            return permissionStatus == .notDetermined
                ? NSLocalizedString("data_sources.runtime.action.allow", value: "Allow access", comment: "Allow data source access action")
                : L10n.dataSourceDetailOpenSystemSettings
        case .error:
            return NSLocalizedString("data_sources.runtime.action.retry", value: "Try again", comment: "Retry data source action")
        case .checking, .syncing:
            return L10n.dataSourceDetailRefreshing
        case .disabled:
            return NSLocalizedString("data_sources.runtime.action.turn_on", value: "Turn on and refresh", comment: "Enable data source action")
        case .ready, .stale:
            return L10n.dataSourceDetailRefreshNow
        case .unavailable:
            return runtimeState.statusText
        }
    }

    private var primaryActionIcon: String {
        switch runtimeState.phase {
        case .needsPermission: return permissionStatus == .notDetermined ? "hand.raised.fill" : "gearshape.fill"
        case .error: return "arrow.clockwise"
        case .disabled: return "power"
        case .ready, .stale: return "arrow.clockwise"
        case .checking, .syncing: return "arrow.triangle.2.circlepath"
        case .unavailable: return "slash.circle"
        }
    }

    private var primaryActionEnabled: Bool {
        !isRefreshing && runtimeState.phase != .unavailable
    }

    private func performPrimaryAction() {
        Task {
            switch runtimeState.phase {
            case .needsPermission:
                if permissionStatus == .notDetermined {
                    await requestPermission()
                } else {
                    openSettings()
                }
            case .disabled:
                container.healthDataSourceEnabled = true
                await refreshData()
            case .ready, .stale, .error:
                if sourceType == .health { await container.healthDataSource?.invalidateSyncCache() }
                await refreshData()
            case .checking, .syncing, .unavailable:
                break
            }
        }
    }
    
    // MARK: - Methods
    
    private func requestPermission() async {
        guard !isRefreshing else { return }
        isRefreshing = true
        defer { isRefreshing = false }
        do {
            let granted = try await container.requestSourceReadAccess(sourceType)
            await statusStore.refresh(sourceType, container: container, healthDashboard: healthDashboard)
            if !granted || permissionStatus == .denied { activeAlert = .permission }
        } catch {
            activeAlert = .error(error.localizedDescription)
        }
    }

    private func refreshData() async {
        guard !isRefreshing else { return }
        isRefreshing = true
        defer { isRefreshing = false }
        await statusStore.refresh(sourceType, container: container, healthDashboard: healthDashboard)
    }

    private func openSettings() {
        if let url = URL(string: UIApplication.openSettingsURLString) {
            UIApplication.shared.open(url)
        }
    }
    
    private func timeAgoString(from date: Date) -> String {
        let interval = Date().timeIntervalSince(date)
        
        if interval < 60 {
            return L10n.relativeJustNow
        } else if interval < 3600 {
            return L10n.format("relative.minutes_ago", Int(interval / 60))
        } else if interval < 86400 {
            return L10n.format("relative.hours_ago", Int(interval / 3600))
        } else {
            return L10n.format("relative.days_ago", Int(interval / 86400))
        }
    }
}

private struct DataSourceDetailHero: View {
    let sourceType: DataSourceType
    let state: DataSourceRuntimeState

    var body: some View {
        HStack(alignment: .top, spacing: 13) {
            Image(systemName: sourceType.iconSystemName)
                .font(.title3.weight(.semibold))
                .foregroundStyle(sourceType.color)
                .frame(width: 44, height: 44)
                .background(sourceType.color.opacity(0.10), in: RoundedRectangle(cornerRadius: DesignTokens.radius_md))
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 5) {
                Text(state.statusText).font(.headline)
                TimelineView(.everyMinute) { _ in Text(state.detailText) }
                    .font(.subheadline).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 0)
        }
        .padding(17)
        .background(DesignTokens.elevatedColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                .strokeBorder(Color.primary.opacity(0.08), lineWidth: 1)
        }
    }
}

private struct DataSourceDetailCard<Content: View>: View {
    let title: String
    let icon: String
    let tint: Color
    @ViewBuilder let content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 13) {
            Label(title, systemImage: icon)
                .font(.headline)
                .foregroundStyle(tint)
            VStack(alignment: .leading, spacing: 11) {
                content
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(16)
        .background(DesignTokens.elevatedColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                .strokeBorder(Color.primary.opacity(0.08), lineWidth: 1)
        }
    }
}

// MARK: - Supporting Views

struct InfoRow: View {
    let label: String
    let value: String
    
    var body: some View {
        HStack {
            Text(label)
                .foregroundColor(.secondary)
            Spacer()
            Text(value)
                .foregroundColor(.primary)
        }
    }
}

#Preview {
    NavigationStack {
        DataSourceDetailView(sourceType: .health)
            .environmentObject(ServiceContainer())
    }
}
