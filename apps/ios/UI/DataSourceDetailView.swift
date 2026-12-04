// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Implements DataSourceDetailView logic in the iOS UI layer.
// - Interfaces:
//   - DataSourceDetailView
//   - StatusCard
//   - StatView
//   - PermissionRow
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
import Contacts
import EventKit
import HealthKit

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
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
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

    @State private var isEnabled = false
    @State private var permissionStatus: AuthorizationStatus = .notDetermined
    @State private var isCheckingPermission = false
    @State private var activeAlert: DetailAlert?
    @State private var eventCount: Int = 0
    @State private var lastFetchTime: Date?
    @State private var isRefreshing = false
    @State private var errorMessage: String?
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
                        if isRefreshing || isCheckingPermission {
                            ProgressView().tint(DesignTokens.onActionColor)
                        } else {
                            Image(systemName: primaryActionIcon)
                                .contentTransition(reduceMotion ? .identity : .symbolEffect(.replace))
                        }
                        Text(primaryActionTitle)
                            .fontWeight(.semibold)
                            .contentTransition(reduceMotion ? .identity : .opacity)
                        Spacer()
                    }
                    .animation(reduceMotion ? nil : DesignTokens.responsiveAnimation, value: runtimeState.phase)
                    .frame(maxWidth: .infinity)
                    .padding(.horizontal, 16)
                    .padding(.vertical, 13)
                    .frame(minHeight: 44)
                    .contentShape(Rectangle())
                }
                .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: 15))
                .accessibilityIdentifier("data.source.primaryAction")
                .disabled(!primaryActionEnabled)

                if sourceType == .health, runtimeState.phase == .ready || healthDashboard.snapshot != nil {
                    DataSourceDetailCard(
                        title: L10n.dataSourceDetailSectionHealthOverview,
                        icon: "heart.text.square.fill",
                        tint: .red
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
                        value: lastFetchTime.map(timeAgoString) ?? NSLocalizedString("data_sources.runtime.never_read", value: "No successful read yet", comment: "No successful read")
                    )
                    Divider()
                    InfoRow(label: L10n.dataSourceDetailInfoEventCount, value: lastFetchTime == nil ? "—" : "\(eventCount)")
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
                    tint: .blue
                ) {
                    Text(sourceType.supportedEvents)
                        .font(.subheadline.weight(.medium))
                    Text(sourceType.usageDescription)
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }

                if let error = errorMessage {
                    DataSourceDetailCard(
                        title: L10n.dataSourceDetailSectionError,
                        icon: "exclamationmark.triangle.fill",
                        tint: .red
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
            await checkInitialState()
        }
        .onChange(of: scenePhase) { _, newPhase in
            guard newPhase == .active else { return }
            Task {
                if sourceType == .health {
                    await container.healthDataSource?.invalidateSyncCache()
                }
                await checkInitialState()
            }
        }
        .onReceive(NotificationCenter.default.publisher(for: .nolaHealthDataDidChange)) { _ in
            guard sourceType == .health, isEnabled else { return }
            Task { await fetchHealthDashboard() }
        }
        .refreshable {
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

    private var runtimeState: DataSourceRuntimeState {
        if isRefreshing || isCheckingPermission {
            return DataSourceRuntimeState(
                phase: .syncing,
                permission: permissionStatus,
                itemCount: lastFetchTime == nil ? nil : eventCount,
                lastReadAt: lastFetchTime,
                errorMessage: nil
            )
        }
        if let errorMessage {
            return DataSourceRuntimeState(
                phase: .error,
                permission: permissionStatus,
                itemCount: lastFetchTime == nil ? nil : eventCount,
                lastReadAt: lastFetchTime,
                errorMessage: errorMessage
            )
        }
        if sourceType == .health, !isEnabled, permissionStatus == .authorized {
            return DataSourceRuntimeState(phase: .disabled, permission: permissionStatus, itemCount: nil, lastReadAt: lastFetchTime, errorMessage: nil)
        }
        switch permissionStatus {
        case .notDetermined, .denied, .insufficient:
            return DataSourceRuntimeState(phase: .needsPermission, permission: permissionStatus, itemCount: nil, lastReadAt: lastFetchTime, errorMessage: nil)
        case .restricted, .unavailable:
            return DataSourceRuntimeState(phase: .unavailable, permission: permissionStatus, itemCount: nil, lastReadAt: lastFetchTime, errorMessage: nil)
        case .authorized:
            let phase: DataSourceRuntimePhase
            if let lastFetchTime, Date().timeIntervalSince(lastFetchTime) > 21_600 {
                phase = .stale
            } else {
                phase = .ready
            }
            return DataSourceRuntimeState(
                phase: phase,
                permission: permissionStatus,
                itemCount: lastFetchTime == nil ? nil : eventCount,
                lastReadAt: lastFetchTime,
                errorMessage: nil
            )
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
        !isRefreshing && !isCheckingPermission && runtimeState.phase != .unavailable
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
                isEnabled = true
                updateDataSourceState(true)
                await refreshData()
            case .ready, .stale, .error:
                await refreshData()
            case .checking, .syncing, .unavailable:
                break
            }
        }
    }
    
    // MARK: - Methods
    
    private func checkInitialState() async {
        guard !isCheckingPermission else { return }
        isCheckingPermission = true
        
        // Check permission status
        permissionStatus = await checkPermissionStatus()
        
        // Check if the source is enabled
        switch sourceType {
        case .health:
            isEnabled = container.healthDataSourceEnabled
        default:
            isEnabled = true // Other source types are enabled by default
        }
        
        // HealthKit read authorization is opaque. Only fetch passively when the
        // user has enabled Health so viewing a disabled source never re-enables it.
        if sourceType == .health, isEnabled, permissionStatus != .unavailable {
            await fetchHealthDashboard()
        } else if sourceType != .health, permissionStatus == .authorized {
            await fetchEventCount()
        }
        
        isCheckingPermission = false
    }
    
    private func checkPermissionStatus() async -> AuthorizationStatus {
        switch sourceType {
        case .contacts:
            let status = CNContactStore.authorizationStatus(for: .contacts)
            return AuthorizationStatus(from: status)
            
        case .calendars:
            let status = EKEventStore.authorizationStatus(for: .event)
            return AuthorizationStatus(from: status)
            
        case .reminders:
            let status = EKEventStore.authorizationStatus(for: .reminder)
            return AuthorizationStatus(from: status)
            
        case .health:
            let healthSource = container.healthDataSource ?? HealthDataSource()
            switch await healthSource.currentReadAuthorizationState() {
            case .authorized:
                return .authorized
            case .denied:
                return .denied
            case .unavailable:
                return .unavailable
            case .notDetermined:
                return .notDetermined
            }
            
        case .url:
            // Comment in English.
            return .authorized
        }
    }
    
    private func requestPermission() async {
        isCheckingPermission = true
        errorMessage = nil
        
        do {
            switch sourceType {
            case .contacts:
                let store = CNContactStore()
                let granted = try await store.requestAccess(for: .contacts)
                permissionStatus = granted ? .authorized : .denied
                
            case .calendars:
                let store = EKEventStore()
                let granted: Bool
                if #available(iOS 17.0, *) {
                    granted = try await store.requestFullAccessToEvents()
                } else {
                    granted = try await store.requestAccess(to: .event)
                }
                permissionStatus = granted ? .authorized : .denied
                
            case .reminders:
                let store = EKEventStore()
                let granted: Bool
                if #available(iOS 17.0, *) {
                    granted = try await store.requestFullAccessToReminders()
                } else {
                    granted = try await store.requestAccess(to: .reminder)
                }
                permissionStatus = granted ? .authorized : .denied
                
            case .health:
                let granted = await container.requestHealthAuthorization()
                permissionStatus = granted ? .authorized : .denied
                if granted {
                    container.healthDataSourceEnabled = true
                    isEnabled = true
                }
                
            case .url:
                permissionStatus = .authorized
            }
            
            if permissionStatus == .authorized {
                if sourceType == .health {
                    await fetchHealthDashboard()
                } else {
                    await fetchEventCount()
                }
            } else if permissionStatus == .denied {
                activeAlert = .permission
            }
            
        } catch {
            errorMessage = error.localizedDescription
            activeAlert = .error(error.localizedDescription)
        }
        
        isCheckingPermission = false
    }
    
    private func fetchEventCount() async {
        let now = Date()
        let range = sourceType == .health
            ? DateInterval(start: Calendar.current.date(byAdding: .day, value: -7, to: now) ?? now, end: now)
            : DateInterval(start: now, end: Calendar.current.date(byAdding: .day, value: 30, to: now) ?? now)
        
        do {
            let events: [RawEvent]
            
            switch sourceType {
            case .contacts:
                let source = ContactsDataSource()
                events = try await source.fetchEvents(in: range)
                
            case .calendars:
                let source = CalendarsDataSource()
                events = try await source.fetchEvents(in: range)
                
            case .reminders:
                let source = RemindersDataSource()
                events = try await source.fetchEvents(in: range)
                
            case .health:
                if let healthSource = container.healthDataSource {
                    events = try await healthSource.fetchEvents(in: range)
                } else {
                    events = []
                }
                
            case .url:
                if let fetcher = container.urlFetcher {
                    let sourcesSnapshot = fetcher.sources.filter { $0.enabled }
                    let all: [RawEvent] = try await DataSourceBatchRead.collect(reads: sourcesSnapshot.map { src in
                        { try await fetcher.fetchEvents(from: src) }
                    })
                    events = all
                } else {
                    events = []
                }
            }
            
            try Task.checkCancellation()
            await MainActor.run {
                eventCount = events.count
                lastFetchTime = Date()
                errorMessage = nil
            }
            
        } catch is CancellationError { return }
        catch {
            errorMessage = L10n.format("data_source_detail.error.fetch_failed_format", error.localizedDescription)
        }
    }
    
    private func fetchHealthDashboard() async {
        await healthDashboard.load()
        eventCount = healthDashboard.snapshot?.availableMetricCount ?? 0
        lastFetchTime = healthDashboard.snapshot?.generatedAt
        errorMessage = healthDashboard.errorMessage
        if healthDashboard.snapshot != nil, healthDashboard.errorMessage == nil {
            permissionStatus = .authorized
        }
    }
    
    private func refreshData() async {
        guard !isRefreshing else { return }
        isRefreshing = true
        errorMessage = nil

        if sourceType == .health {
            await container.healthDataSource?.invalidateSyncCache()
            await fetchHealthDashboard()
        } else {
            await fetchEventCount()
        }
        
        isRefreshing = false
    }
    
    private func updateDataSourceState(_ enabled: Bool) {
        switch sourceType {
        case .health:
            container.healthDataSourceEnabled = enabled
        default:
            break
        }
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
                .background(sourceType.color.opacity(0.10), in: RoundedRectangle(cornerRadius: 12))
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 5) {
                Text(state.statusText).font(.headline)
                Text(state.detailText)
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

struct StatusCard: View {
    let isEnabled: Bool
    let permissionStatus: AuthorizationStatus
    let eventCount: Int
    let lastFetchTime: Date?
    
    var body: some View {
        VStack(spacing: 16) {
            // Comment in English.
            HStack(spacing: 12) {
                Circle()
                    .fill(statusColor)
                    .frame(width: 12, height: 12)
                
                Text(statusText)
                    .font(.headline)
                    .foregroundColor(statusColor)
                
                Spacer()
            }
            
            // Comment in English.
            HStack(spacing: 24) {
                StatView(label: L10n.dataSourceDetailStatPermissionStatus, value: permissionStatus.displayText, color: permissionStatus.uiColor)
                StatView(label: L10n.dataSourceDetailStatSource, value: isEnabled ? L10n.dataSourceDetailStatEnabledValue : L10n.dataSourceDetailStatDisabledValue, color: isEnabled ? .green : .gray)
                if eventCount > 0 {
                    StatView(label: L10n.dataSourceDetailStatEventCount, value: "\(eventCount)", color: .blue)
                }
            }
            
            if let time = lastFetchTime {
                HStack {
                    Image(systemName: "clock.fill")
                        .font(.caption2)
                        .foregroundColor(.secondary)
                    Text(L10n.format("data_source_detail.last_updated_prefix_format", timeAgoString(from: time)))
                        .font(.caption)
                        .foregroundColor(.secondary)
                }
            }
        }
        .padding()
        .background(
            RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                .fill(DesignTokens.cardBackgroundColor)
        )
        .overlay {
            RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                .strokeBorder(Color.primary.opacity(0.08), lineWidth: 1)
        }
    }
    
    private var statusColor: Color {
        if !isEnabled {
            return .gray
        } else if permissionStatus == .authorized {
            return .green
        } else if permissionStatus == .insufficient {
            return .orange
        } else if permissionStatus == .denied {
            return .red
        } else {
            return .orange
        }
    }
    
    private var statusText: String {
        if !isEnabled {
            return L10n.dataSourceDetailStatusDisabled
        } else if permissionStatus == .authorized {
            return L10n.dataSourceDetailStatusOK
        } else if permissionStatus == .insufficient {
            return L10n.dataSourceDetailStatusInsufficient
        } else if permissionStatus == .denied {
            return L10n.dataSourceDetailStatusDenied
        } else {
            return L10n.dataSourceDetailStatusNeedsAuth
        }
    }
    
    private func timeAgoString(from date: Date) -> String {
        let interval = Date().timeIntervalSince(date)
        if interval < 60 { return L10n.relativeJustNow }
        else if interval < 3600 { return L10n.format("relative.minutes_ago", Int(interval / 60)) }
        else if interval < 86400 { return L10n.format("relative.hours_ago", Int(interval / 3600)) }
        else { return L10n.format("relative.days_ago", Int(interval / 86400)) }
    }
}

struct StatView: View {
    let label: String
    let value: String
    let color: Color
    
    var body: some View {
        VStack(spacing: 4) {
            Text(value)
                .font(.headline)
                .foregroundColor(color)
            Text(label)
                .font(.caption2)
                .foregroundColor(.secondary)
        }
    }
}

struct PermissionRow: View {
    let status: AuthorizationStatus
    let onRequestPermission: () -> Void
    
    var body: some View {
        HStack {
            Image(systemName: status.systemImage)
                .foregroundColor(status.uiColor)
            
            VStack(alignment: .leading, spacing: 4) {
                Text(L10n.dataSourceDetailPermissionAccessTitle)
                    .font(.body)
                Text(status.displayText)
                    .font(.caption)
                    .foregroundColor(.secondary)
            }
            
            Spacer()
            
            if status == .notDetermined {
                Button(L10n.dataSourceDetailPermissionRequestButton) {
                    onRequestPermission()
                }
                .buttonStyle(NolaSecondaryButtonStyle())
                .controlSize(.small)
            }
        }
    }
}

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
