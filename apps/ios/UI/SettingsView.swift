// SPDX-License-Identifier: Apache-2.0
import SwiftUI
import UserNotifications
import UIKit

struct SettingsView: View {
    var ownsNavigationStack = true
    var rootFooter: AnyView? = nil
    @EnvironmentObject var container: ServiceContainer
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @Environment(\.colorScheme) private var colorScheme
    @State private var notificationAuthorizationStatus: UNAuthorizationStatus = .notDetermined
    @State private var isUpdatingNotificationAuthorization = false
    @State private var shouldEnableNotificationsAfterSettings = false
    @State private var notificationError: String?

    @AppStorage("enableNotifications") private var enableNotifications = true
    @AppStorage("enableStepReminders") private var enableStepReminders = true
    @AppStorage("aggregateCalendarNotifications") private var aggregateCalendarNotifications = true
    @AppStorage("notificationFrequency") private var notificationFrequency = "daily"
    @AppStorage(IOSConversationOrganizationStore.groupByWorkspaceKey) private var groupConversationsByWorkspace = true
    @AppStorage(IOSConversationOrganizationStore.autoArchiveDaysKey) private var conversationAutoArchiveDays = 7

    var body: some View {
        Group {
            if ownsNavigationStack {
                NavigationStack {
                    VStack(spacing: 0) {
                        content
                        if let rootFooter { rootFooter }
                    }
                }
            } else {
                content
            }
        }
        .task {
            let runtime = container.applicationRuntime
            let synced = await Task.detached { IOSConversationOrganizationStore.syncFromCore(runtime: runtime) }.value
            if let coreGroup = synced.groupByWorkspace, groupConversationsByWorkspace != coreGroup { groupConversationsByWorkspace = coreGroup }
            if let coreDays = synced.autoArchiveDays, conversationAutoArchiveDays != coreDays { conversationAutoArchiveDays = coreDays }
            await refreshNotificationAuthorization()
        }
        .onChange(of: groupConversationsByWorkspace) { _, enabled in
            let runtime = container.applicationRuntime
            Task.detached { IOSConversationOrganizationStore.persistGroupByWorkspace(enabled, runtime: runtime) }
        }
        .onChange(of: conversationAutoArchiveDays) { _, days in
            let runtime = container.applicationRuntime
            Task.detached { IOSConversationOrganizationStore.persistAutoArchiveDays(days, runtime: runtime) }
        }
        .onChange(of: enableNotifications) { _, enabled in Task { await updateNotificationPreference(enabled: enabled) } }
        .onChange(of: scenePhase) { _, phase in
            guard phase == .active else { return }
            Task { await refreshNotificationAuthorization(returningToApp: true) }
        }
    }

    private enum Category: String, CaseIterable {
        case general, providers, agents, agent, permissionsAndData, about
        var titleKey: String {
            switch self {
            case .agents: "experts.manage"
            case .agent: "personal.capabilities.title"
            default: "settings.navigation." + rawValue
            }
        }
        var detailKey: String { titleKey + ".detail" }
        var systemSymbol: String? {
            switch self {
            case .agent: "puzzlepiece.extension"
            case .permissionsAndData: "shield"
            case .about: "info.circle"
            default: nil
            }
        }
        var assetIcon: String {
            switch self {
            case .general, .about: "nola-settings"
            case .providers: "nola-models"
            case .agents: "nola-person"
            case .agent: "nola-execution"
            case .permissionsAndData: "nola-review"
            }
        }
    }

    private var categoryGroups: [[Category]] { [[.general], [.providers, .agents, .agent], [.permissionsAndData, .about]] }

    private var content: some View {
        settingsPage(title: L10n.settings, showsHeading: false, topInset: ownsNavigationStack ? 4 : DesignTokens.spacing_lg) {
            if ownsNavigationStack && horizontalSizeClass != .compact {
                IOSWorkspacePageHeading(title: L10n.settings).frame(minHeight: 64)
            }
            ForEach(categoryGroups.indices, id: \.self) { group in
                VStack(alignment: .leading, spacing: 6) {
                    settingsSectionTitle(NSLocalizedString(["settings.group.preferences", "settings.group.connections", "settings.group.security"][group], comment: "Settings group heading"), compactSpacing: true)
                    VStack(spacing: 0) {
                        ForEach(categoryGroups[group], id: \.rawValue) { category in
                            NavigationLink { destination(category) } label: { categoryLabel(category) }
                                .buttonStyle(NolaPressableButtonStyle())
                                .accessibilityIdentifier(category == .providers ? "settings.models" : "settings.category." + category.rawValue)
                            if category != categoryGroups[group].last {
                                Rectangle().fill(DesignTokens.hairlineBorderColor(for: colorScheme)).frame(height: 0.5).padding(.leading, 48).accessibilityHidden(true)
                            }
                        }
                    }
                    .padding(.horizontal, 14)
                    .glassSurface(in: RoundedRectangle(cornerRadius: 18, style: .continuous), strong: false, borderColor: DesignTokens.hairlineBorderColor(for: colorScheme), borderWidth: 0.7, interactive: false)
                }
            }
        }
        .navigationTitle(ownsNavigationStack ? "" : L10n.settings)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            if ownsNavigationStack && horizontalSizeClass == .compact {
                IOSWorkspaceToolbarHeading(title: L10n.settings, identifier: "settings.heading")
            }
        }
        .toolbarBackground(DesignTokens.backgroundColor, for: .navigationBar)
        .toolbarBackground(.visible, for: .navigationBar)
    }

    private func categoryLabel(_ category: Category) -> some View {
        HStack(spacing: 12) {
            Group {
                if let symbol = category.systemSymbol {
                    Image(systemName: symbol).font(.system(size: 17, weight: .regular))
                } else {
                    Image(category.assetIcon).renderingMode(.template).resizable().scaledToFit().frame(width: 19, height: 19)
                }
            }
            .foregroundStyle(DesignTokens.contentColor)
            .frame(width: 22, height: 22)
            Text(LocalizedStringKey(category.titleKey)).font(.body).foregroundStyle(.primary).frame(maxWidth: .infinity, alignment: .leading)
            Image("nola-chevron").renderingMode(.template).resizable().scaledToFit().frame(width: 13, height: 13).foregroundStyle(.secondary)
        }
        .frame(maxWidth: .infinity, minHeight: 50)
        .contentShape(Rectangle())
    }

    @ViewBuilder private func destination(_ category: Category) -> some View {
        switch category {
        case .general:
            settingsPage(title: NSLocalizedString(category.titleKey, comment: "General settings"), showsHeading: false) {
                settingsSectionTitle(NSLocalizedString("settings.navigation.appearance", comment: "Appearance section"))
                NolaSettingsCard { appearanceControls }
                settingsSectionTitle(NSLocalizedString("settings.language", value: "Language", comment: "Language section"))
                NolaSettingsCard {
                    Button {
                        if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url) }
                    } label: {
                        HStack(spacing: 12) {
                            Image(systemName: "globe")
                                .font(.system(size: 16, weight: .medium))
                                .foregroundStyle(DesignTokens.actionColor)
                                .frame(width: 28, height: 28)
                                .background(DesignTokens.rowFillColor, in: RoundedRectangle(cornerRadius: 7, style: .continuous))
                            Text(NSLocalizedString("settings.language", value: "Language", comment: "Language row")).font(.body).foregroundStyle(DesignTokens.contentColor)
                            Spacer()
                            Text(Locale.current.localizedString(forLanguageCode: Locale.current.language.languageCode?.identifier ?? "") ?? Locale.current.identifier)
                                .font(.subheadline).foregroundStyle(DesignTokens.secondaryContentColor)
                            Image(systemName: "arrow.up.right").font(.caption.weight(.semibold)).foregroundStyle(.tertiary)
                        }
                        .foregroundStyle(DesignTokens.contentColor)
                        .padding(.horizontal, 14).padding(.vertical, 12).frame(minHeight: 48).contentShape(Rectangle())
                    }
                    .buttonStyle(NolaPressableButtonStyle())
                    .accessibilityIdentifier("settings.general.language")
                }
                settingsSectionTitle(NSLocalizedString("settings.navigation.notifications", comment: "Notifications section"))
                notificationControls
                if let notificationError {
                    NolaSettingsStatusBanner(message: notificationError, isError: true) { self.notificationError = nil }
                }
            }
            .navigationTitle(LocalizedStringKey(category.titleKey)).navigationBarTitleDisplayMode(.inline)
        case .providers: ModelsView(ownsNavigationStack: false).environmentObject(container)
        case .agents: IOSAgentRoomsView(embeddedInNavigationStack: true).environmentObject(container)
        case .agent: PersonalCapabilitiesLibraryView().environmentObject(container)
        case .permissionsAndData: IOSPermissionsAndDataView().environmentObject(container)
        case .about: aboutPage
        }
    }

    private var aboutPage: some View {
        GeometryReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: 20) {
                    VStack(spacing: 0) {
                        aboutRow(icon: Image(systemName: "link"), title: Text("GitHub")) {
                            Link("stuartofmine/Nola", destination: URL(string: "https://github.com/stuartofmine/Nola")!).font(.subheadline)
                        }
                        Divider().padding(.leading, 34)
                        aboutRow(icon: Image(systemName: "iphone"), title: Text(NSLocalizedString("settings.about.platform", value: "Platform", comment: "Platform label"))) {
                            Text(verbatim: "iOS \(UIDevice.current.systemVersion)").font(.subheadline).foregroundStyle(.secondary)
                        }
                        Divider().padding(.leading, 34)
                        aboutRow(icon: Image(systemName: "info.circle"), title: Text(NSLocalizedString("settings.about.version", value: "App Version", comment: "App version label"))) {
                            Text(appVersionLabel).font(.subheadline).foregroundStyle(.secondary)
                        }
                        Divider().padding(.leading, 34)
                        aboutRow(
                            icon: Image("nola-person").renderingMode(.template).resizable().scaledToFit().frame(width: 19, height: 19),
                            title: Text(NSLocalizedString("settings.about.me", value: "About Me", comment: "About Me label"))
                        ) {
                            Text(NSLocalizedString("settings.about.created_by", value: "Created by Gao.", comment: "Creator attribution")).font(.subheadline).foregroundStyle(.secondary)
                        }
                        Divider().padding(.leading, 34)
                        NavigationLink { LogViewerView() } label: {
                            aboutRow(
                                icon: Image("nola-execution").renderingMode(.template).resizable().scaledToFit().frame(width: 19, height: 19),
                                title: Text(NSLocalizedString("settings.diagnostics.logs", value: "Diagnostic Logs", comment: "Diagnostic logs link"))
                            ) {
                                Image(systemName: "chevron.right").font(.caption).foregroundStyle(.tertiary)
                            }
                            .foregroundStyle(DesignTokens.contentColor)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(NolaPressableButtonStyle())
                        .accessibilityIdentifier("settings.diagnostics.logs")
                    }
                    .padding(.horizontal, 14)
                    .glassSurface(in: RoundedRectangle(cornerRadius: 18, style: .continuous), strong: false, borderColor: DesignTokens.hairlineBorderColor(for: colorScheme), borderWidth: 0.7, interactive: false)

                    AppleSoftwareUpdateSection()
                    Spacer(minLength: 24)
                    VStack(spacing: 3) {
                        Text(verbatim: "多年之前的一个黄昏")
                        Text(verbatim: "我听见巨石落下。有人在耳边轻声说")
                        Text(verbatim: "“痛苦不会摧毁痛苦的可能性……”")
                    }
                    .font(.caption).foregroundStyle(.secondary.opacity(0.72)).multilineTextAlignment(.center).frame(maxWidth: .infinity)
                }
                .padding(.horizontal, horizontalSizeClass == .regular ? 24 : 20)
                .padding(.vertical, DesignTokens.spacing_lg)
                .frame(maxWidth: DesignTokens.pageMaxWidth, minHeight: proxy.size.height, alignment: .top)
                .frame(maxWidth: .infinity)
            }
            .background(NolaPageBackground())
        }
        .navigationTitle(NSLocalizedString("settings.navigation.about", value: "About", comment: "About settings"))
        .navigationBarTitleDisplayMode(.inline)
    }

    private func aboutRow<Icon: View, Trailing: View>(icon: Icon, title: Text, @ViewBuilder trailing: () -> Trailing) -> some View {
        HStack(spacing: 12) {
            icon.frame(width: 22)
            title
            Spacer(minLength: 8)
            trailing()
        }
        .frame(minHeight: 50)
    }

    private var appearanceControls: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("settings.appearance.theme").font(.body.weight(.medium))
            AppleAppearancePicker().labelsHidden().pickerStyle(.segmented)
            NolaDivider()
            Text(AppleReadingFontPreference.pickerTitle).font(.body.weight(.medium))
            AppleReadingFontPicker().labelsHidden().pickerStyle(.segmented)
            NolaDivider()
            Text(AppleFontScalePreference.pickerTitle).font(.body.weight(.medium))
            AppleFontScalePicker().labelsHidden().pickerStyle(.segmented)
            NolaDivider()
            Text(AppleUIFontPreference.pickerTitle).font(.body.weight(.medium))
            AppleUIFontPicker().labelsHidden().pickerStyle(.segmented)
            NolaDivider()
            Text(AppleRemoteHostTimeoutPreference.pickerTitle).font(.body.weight(.medium))
            AppleRemoteHostTimeoutPicker().labelsHidden().pickerStyle(.segmented)
            NolaDivider()
            Toggle(NSLocalizedString("settings.conversations.group_by_workspace", value: "Group conversations by workspace", comment: "Toggle workspace grouping in conversation list"), isOn: $groupConversationsByWorkspace)
                .font(.body.weight(.medium))
            NolaDivider()
            VStack(alignment: .leading, spacing: 6) {
                Text(NSLocalizedString("settings.conversations.auto_archive", value: "Auto-archive inactive conversations", comment: "Auto-archive inactive conversations setting"))
                    .font(.body.weight(.medium)).fixedSize(horizontal: false, vertical: true)
                Picker(NSLocalizedString("settings.conversations.auto_archive", value: "Auto-archive inactive conversations", comment: "Auto-archive picker label"), selection: $conversationAutoArchiveDays) {
                    Text(NSLocalizedString("settings.conversations.auto_archive_off", value: "Never", comment: "Disable auto-archive")).tag(0)
                    ForEach([3, 7, 14, 30, 90], id: \.self) { days in
                        Text(String(format: NSLocalizedString("settings.conversations.auto_archive_days", value: "After %d days without user input", comment: "Auto-archive threshold in days"), days)).tag(days)
                    }
                }
                .labelsHidden().pickerStyle(.menu).tint(DesignTokens.actionColor)
                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                .padding(.horizontal, 12)
                .background(DesignTokens.choiceFillColor, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            }
        }
        .padding(.horizontal, 14).padding(.vertical, 12)
    }

    private func settingsPage<Content: View>(title: String, showsHeading: Bool = true, topInset: CGFloat = DesignTokens.spacing_lg, @ViewBuilder content: () -> Content) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                if showsHeading { IOSWorkspacePageHeading(title: title) }
                content()
            }
            .padding(.horizontal, horizontalSizeClass == .regular ? 24 : 20)
            .padding(.top, topInset)
            .padding(.bottom, DesignTokens.pageBottomInset)
            .frame(maxWidth: DesignTokens.pageMaxWidth)
            .frame(maxWidth: .infinity)
        }
        .background(NolaPageBackground())
    }

    private var notificationControls: some View {
        NolaSettingsCard {
            NolaSettingsToggleRow(icon: "bell.badge", tint: DesignTokens.actionColor, title: L10n.settingsEnableNotifications, detail: notificationStatusText, isBusy: isUpdatingNotificationAuthorization, isOn: $enableNotifications)
            if notificationAuthorizationStatus == .denied {
                NolaSettingsDivider()
                Button { openApplicationSettings() } label: {
                    NolaSettingsLinkLabel(
                        icon: "gearshape.fill", tint: DesignTokens.dangerColor,
                        title: NSLocalizedString("permission.go_to_settings", value: "Open Settings", comment: "Open system settings"),
                        detail: NSLocalizedString("settings.notifications.status.denied", value: "Blocked in iOS Settings", comment: "Notifications denied")
                    )
                }
                .buttonStyle(.plain)
            }
            Group {
                NolaSettingsDivider()
                NolaSettingsToggleRow(icon: "figure.walk", tint: DesignTokens.actionColor, title: L10n.settingsEnableStepReminders, isOn: $enableStepReminders)
                NolaSettingsDivider()
                NolaSettingsToggleRow(icon: "calendar", tint: DesignTokens.actionColor, title: L10n.settingsCalendarAggregateNotificationsTitle, isOn: $aggregateCalendarNotifications)
                NolaSettingsDivider()
                NolaSettingsPickerRow(icon: "clock", tint: DesignTokens.actionColor, title: NSLocalizedString("settings.notifications.frequency", value: "Notification Frequency", comment: "Notification frequency setting"), selection: $notificationFrequency)
            }
            .disabled(!notificationsAreUsable)
            .opacity(notificationsAreUsable ? 1 : 0.64)
        }
        .animation(.easeInOut(duration: 0.2), value: notificationsAreUsable)
    }

    private var notificationsAreUsable: Bool {
        enableNotifications && [.authorized, .provisional, .ephemeral].contains(notificationAuthorizationStatus)
    }

    private var notificationStatusText: String {
        if isUpdatingNotificationAuthorization {
            return NSLocalizedString("settings.notifications.status.updating", value: "Checking permission…", comment: "Notification permission update state")
        }
        if notificationAuthorizationStatus == .denied {
            return NSLocalizedString("settings.notifications.status.denied", value: "Blocked in iOS Settings", comment: "Notifications denied")
        }
        guard enableNotifications else {
            return NSLocalizedString("settings.notifications.status.disabled", value: "Off in Nola", comment: "Notifications disabled in app")
        }
        switch notificationAuthorizationStatus {
        case .authorized, .provisional, .ephemeral: return NSLocalizedString("settings.notifications.status.ready", value: "Allowed by iOS", comment: "Notifications authorized")
        case .denied: return NSLocalizedString("settings.notifications.status.denied", value: "Blocked in iOS Settings", comment: "Notifications denied")
        case .notDetermined: return NSLocalizedString("settings.notifications.status.not_determined", value: "Permission not requested", comment: "Notification permission not determined")
        @unknown default: return NSLocalizedString("settings.notifications.status.unavailable", value: "Permission unavailable", comment: "Notification permission unavailable")
        }
    }

    private var appVersionLabel: String {
        let short = Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "1.0"
        if let build = Bundle.main.infoDictionary?["CFBundleVersion"] as? String, !build.isEmpty, build != short { return "\(short) (\(build))" }
        return short
    }

    private func settingsSectionTitle(_ title: String, compactSpacing: Bool = false) -> some View {
        Text(title).font(.caption.weight(.semibold)).foregroundStyle(DesignTokens.secondaryContentColor)
            .padding(.horizontal, 4).padding(.bottom, compactSpacing ? 0 : -12)
    }

    @MainActor
    private func refreshNotificationAuthorization(returningToApp: Bool = false) async {
        let status = await UNUserNotificationCenter.current().notificationSettings().authorizationStatus
        notificationAuthorizationStatus = status
        let requested = shouldEnableNotificationsAfterSettings && returningToApp
        if returningToApp { shouldEnableNotificationsAfterSettings = false }
        enableNotifications = SettingsNotificationPresentation.refreshedPreference(current: enableNotifications, requestedFromSettings: requested, authorizationStatus: status)
        if notificationsAreUsable { notificationError = nil }
    }

    @MainActor
    private func updateNotificationPreference(enabled: Bool) async {
        guard enabled else { UNUserNotificationCenter.current().removeAllPendingNotificationRequests(); return }
        guard !isUpdatingNotificationAuthorization, !notificationsAreUsable else { return }
        notificationError = nil
        if SettingsNotificationPresentation.requiresSystemSettings(requestedEnabled: enabled, authorizationStatus: notificationAuthorizationStatus) {
            enableNotifications = false
            openApplicationSettings()
            return
        }
        isUpdatingNotificationAuthorization = true
        defer { isUpdatingNotificationAuthorization = false }
        do {
            let granted = try await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .badge, .sound])
            await refreshNotificationAuthorization()
            if !granted {
                enableNotifications = false
                notificationError = NSLocalizedString("settings.notifications.permission_denied", value: "Notifications are blocked by iOS. You can allow them later in Settings.", comment: "Notification permission denied guidance")
            }
        } catch {
            enableNotifications = false
            notificationError = String(format: NSLocalizedString("settings.notifications.permission_failed", value: "Could not update notification permission: %@", comment: "Notification permission update failed"), error.localizedDescription)
        }
    }

    @MainActor @discardableResult
    static func clearLocalData(container: ServiceContainer) async -> Bool {
        var completelyCleared = true
        container.chatManager.cancelAllActiveTurns()
        MLXService.shared.stop()
        await container.dataManager.clearAllDataAsync()

        let conversationStore = container.conversationStore
        let runtime = container.applicationRuntime
        let localJSONStorage = container.localJSONStorage
        let logger = container.logger
        let clearedAtMs = Int64(Date().timeIntervalSince1970 * 1_000)

        let storeCleared = await Task.detached(priority: .userInitiated) {
            var ok = true
            func attempt(_ message: String, metadata: [String: String] = [:], _ work: () throws -> Void) {
                do { try work() } catch {
                    ok = false
                    var meta = metadata; meta["error"] = error.localizedDescription
                    logger.log(.warn, "SettingsView", message, metadata: meta)
                }
            }
            if let store = conversationStore {
                attempt("Failed to list conversations for clearing") {
                    var errors: [String] = []
                    for conversation in try store.getAllConversations() {
                        do { try store.deleteConversation(conversationId: conversation.id) }
                        catch { ok = false; errors.append("\(conversation.id.uuidString): \(error.localizedDescription)") }
                        _ = try? runtime.deleteProductSetting(key: "apple.chat.expert-admission/" + conversation.id.uuidString)
                    }
                    if !errors.isEmpty { logger.log(.warn, "SettingsView", "Failed to clear some conversations", metadata: ["failedCount": "\(errors.count)", "errors": errors.joined(separator: "; ")]) }
                }
            }
            attempt("Failed to clear persisted conversation drafts") { try FileConversationDraftRepository.scoped(to: runtime).removeAll() }
            let roomService = IOSAgentRoomService(runtime: runtime)
            attempt("Failed to list agent rooms for clearing") {
                var roomIDs: [String] = []
                while true {
                    let page = try roomService.list(limit: 100, offset: roomIDs.count)
                    roomIDs.append(contentsOf: page.map(\.room.id))
                    if page.count < 100 { break }
                }
                var errors: [String] = []
                for roomID in roomIDs {
                    do { try roomService.deleteRoom(id: roomID) } catch { ok = false; errors.append("\(roomID): \(error.localizedDescription)") }
                    do { _ = try runtime.deleteProductSetting(key: "apple.room.draft/" + roomID) } catch { ok = false; errors.append("\(roomID): \(error.localizedDescription)") }
                }
                if !errors.isEmpty { logger.log(.warn, "SettingsView", "Failed to clear some agent rooms", metadata: ["failedCount": "\(errors.count)", "errors": errors.joined(separator: "; ")]) }
            }
            attempt("Failed to list local experts for clearing") {
                var errors: [String] = []
                for agent in try roomService.directory().agents {
                    do { try roomService.deleteAgent(id: agent.id) } catch { ok = false; errors.append("\(agent.id): \(error.localizedDescription)") }
                }
                if !errors.isEmpty { logger.log(.warn, "SettingsView", "Failed to clear some local experts", metadata: ["failedCount": "\(errors.count)", "errors": errors.joined(separator: "; ")]) }
            }
            if !runtime.clearIntelligence() { ok = false; logger.log(.warn, "SettingsView", "Failed to clear PersonalIntelligenceCore store") }
            attempt("Failed to clear uploaded documents") { _ = try runtime.deleteProductSetting(key: "assistant.uploaded_documents") }
            attempt("Failed to clear memories") {
                let memories = try runtime.listMemories()
                if !memories.isEmpty { _ = try runtime.replaceMemories(expected: memories, candidates: [], deletedAtMs: clearedAtMs) }
            }
            attempt("Failed to clear user skills") {
                for skill in try runtime.listSkills() where skill.source == .user {
                    attempt("Failed to clear user skill", metadata: ["skillId": skill.id]) { _ = try runtime.deleteUserSkill(id: skill.id, deletedAtMs: clearedAtMs) }
                }
            }
            attempt("Failed to clear MCP servers") {
                for server in try runtime.listMCPServers() {
                    attempt("Failed to clear MCP server", metadata: ["serverId": server.id]) { _ = try runtime.deleteMCPServer(id: server.id, deletedAtMs: clearedAtMs) }
                }
            }
            if let storage = localJSONStorage {
                attempt("Failed to clear user tasks") {
                    for task in try storage.getAllUserTasks() {
                        attempt("Failed to clear user task", metadata: ["taskId": task.id.uuidString]) { try storage.deleteUserTask(id: task.id) }
                    }
                }
            }
            return ok
        }.value
        if !storeCleared { completelyCleared = false }

        container.chatManager.currentConversationId = nil
        container.chatManager.reset()
        if let fetcher = container.urlFetcher {
            for source in fetcher.sources {
                do { try await fetcher.removeSourceConfirmed(id: source.id, expectedRevision: source.canonicalRevision) }
                catch { completelyCleared = false; container.logger.log(.warn, "SettingsView", "Failed to clear data source", metadata: ["error": error.localizedDescription]) }
            }
            if !fetcher.sources.isEmpty { completelyCleared = false }
        }
        if let notificationManager = container.notificationManager {
            do { try notificationManager.clearAll() }
            catch { completelyCleared = false; container.logger.log(.warn, "SettingsView", "Failed to clear notifications", metadata: ["error": error.localizedDescription]) }
        }
        if let promptTemplates = container.promptTemplates {
            for template in promptTemplates.templates where !template.isBuiltIn {
                do { try promptTemplates.deleteTemplate(id: template.id) }
                catch { completelyCleared = false; container.logger.log(.warn, "SettingsView", "Failed to clear custom prompt template", metadata: ["error": error.localizedDescription]) }
            }
        }
        for localModel in Array(container.modelDownloader.downloadedModels) {
            do { try await container.modelDownloader.deleteModelAsync(localModel) }
            catch { completelyCleared = false; container.logger.log(.warn, "SettingsView", "Failed to delete local model", metadata: ["error": error.localizedDescription]) }
        }
        let remainingModels = await Task.detached(priority: .userInitiated) { ModelSelectionManager.getAvailableModels() }.value
        for model in remainingModels {
            if model.isWebBackend, let baseURL = model.baseURL, let url = URL(string: baseURL) {
                NolaTailcatTransport.unregister(baseURL: url)
                NolaTailcatTransport.unregisterTransient(origin: url)
            }
            ModelSelectionManager.removeModel(model)
        }
        ModelSelectionManager.clearSelectedModel()
        ModelSelectionManager.clearAllWebHostCredentials()
        if !IOSPairedHostRoster.clearAll() { completelyCleared = false }
        _ = KeychainService.delete(service: "nola.llm", account: "baseURL")
        _ = KeychainService.delete(service: "nola.llm", account: "apiKey")
        container.chatManager.selectedModelInfo = nil
        container.useLocalModel = false
        container.configurationModel = nil
        container.reconfigureIfPossible(selectedModel: nil)
        container.summaryStorage.clearAllSummaries()
        return completelyCleared
    }

    private func openApplicationSettings() {
        guard let url = URL(string: UIApplication.openSettingsURLString) else { return }
        shouldEnableNotificationsAfterSettings = true
        UIApplication.shared.open(url) { opened in if !opened { shouldEnableNotificationsAfterSettings = false } }
    }
}

enum SettingsNotificationPresentation {
    static func refreshedPreference(current: Bool, requestedFromSettings: Bool, authorizationStatus: UNAuthorizationStatus) -> Bool {
        switch authorizationStatus {
        case .denied, .notDetermined: false
        case .authorized, .provisional, .ephemeral: current || requestedFromSettings
        @unknown default: current
        }
    }

    static func requiresSystemSettings(requestedEnabled: Bool, authorizationStatus: UNAuthorizationStatus) -> Bool {
        requestedEnabled && authorizationStatus == .denied
    }
}

private struct NolaSettingsStatusBanner: View {
    let message: String
    let isError: Bool
    let onDismiss: () -> Void
    private var tint: Color { isError ? DesignTokens.dangerColor : DesignTokens.successColor }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
        return HStack(alignment: .top, spacing: 10) {
            Image(systemName: isError ? "exclamationmark.circle.fill" : "checkmark.circle.fill").foregroundStyle(tint)
            Text(message).font(.footnote).foregroundStyle(.primary).fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
            Button(action: onDismiss) { Image(systemName: "xmark").frame(width: 44, height: 44) }
                .buttonStyle(.plain).foregroundStyle(.secondary)
                .accessibilityLabel(NSLocalizedString("common.close", value: "Close", comment: "Close action"))
        }
        .padding(14)
        .background(tint.opacity(0.08), in: shape)
        .overlay { shape.strokeBorder(tint.opacity(0.22), lineWidth: 1) }
    }
}

private struct NolaSettingsCard<Content: View>: View {
    @Environment(\.colorScheme) private var colorScheme
    private let content: Content
    private let tint: Color?

    init(tint: Color? = nil, @ViewBuilder content: () -> Content) { self.tint = tint; self.content = content() }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
        return VStack(spacing: 0) { content }
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(DesignTokens.surfaceColor, in: shape)
            .clipShape(shape)
            .overlay { shape.strokeBorder(tint?.opacity(0.28) ?? DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: tint != nil ? 1 : 0.75) }
    }
}

private struct NolaSettingsIconTile: View {
    let icon: String
    let tint: Color

    var body: some View {
        Image(systemName: icon).font(.system(size: 15, weight: .semibold)).foregroundStyle(tint)
            .frame(width: 34, height: 34)
            .background(DesignTokens.rowFillColor, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
    }
}

struct NolaSettingsLinkLabel: View {
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    let icon: String
    let tint: Color
    let title: String
    var detail: String? = nil
    var trailingIcon: String? = nil
    var isBusy = false

    var body: some View {
        let layout = dynamicTypeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 12))
            : AnyLayout(HStackLayout(spacing: 12))
        return layout {
            if isBusy {
                ProgressView().controlSize(.small).frame(width: 34, height: 34)
                    .background(tint.opacity(0.08), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                    .accessibilityLabel(title)
            } else {
                NolaSettingsIconTile(icon: icon, tint: tint)
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(.body.weight(.medium)).foregroundStyle(.primary)
                    .lineLimit(dynamicTypeSize.isAccessibilitySize ? nil : 2).fixedSize(horizontal: false, vertical: true)
                if let detail, !detail.isEmpty {
                    Text(detail).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
            }
            if !dynamicTypeSize.isAccessibilitySize { Spacer(minLength: 8) }
            if let trailingIcon, !dynamicTypeSize.isAccessibilitySize {
                Image(systemName: trailingIcon).font(.caption.weight(.semibold)).foregroundStyle(.tertiary)
            }
        }
        .frame(maxWidth: .infinity, minHeight: 48, alignment: .leading)
        .padding(.horizontal, 14).padding(.vertical, 8).contentShape(Rectangle())
    }
}

struct NolaSettingsToggleRow: View {
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    let icon: String
    let tint: Color
    let title: String
    var detail: String? = nil
    var isBusy = false
    @Binding var isOn: Bool

    private var rowLabel: some View {
        let layout = dynamicTypeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 12))
            : AnyLayout(HStackLayout(spacing: 12))
        return layout {
            NolaSettingsIconTile(icon: icon, tint: tint)
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(.body.weight(.medium))
                if let detail { Text(detail).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
            }
            if !dynamicTypeSize.isAccessibilitySize { Spacer(minLength: 8) }
        }
        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading).contentShape(Rectangle())
    }

    var body: some View {
        Group {
            if isBusy {
                HStack(spacing: 12) {
                    rowLabel
                    ProgressView().controlSize(.small).frame(width: 51).accessibilityLabel(detail ?? title)
                }
            } else if dynamicTypeSize.isAccessibilitySize {
                VStack(alignment: .leading, spacing: 12) {
                    Button { isOn.toggle() } label: { rowLabel }.buttonStyle(NolaPressableButtonStyle()).accessibilityHidden(true)
                    Toggle(title, isOn: $isOn).labelsHidden().accessibilityLabel(title).frame(maxWidth: .infinity, minHeight: 44, alignment: .trailing)
                }
            } else {
                Toggle(isOn: $isOn) { rowLabel }
            }
        }
        .frame(minHeight: detail == nil ? 58 : 66).padding(.horizontal, 14).padding(.vertical, 8)
    }
}

private struct NolaSettingsPickerRow: View {
    let icon: String
    let tint: Color
    let title: String
    @Binding var selection: String

    var body: some View {
        Menu {
            Picker(title, selection: $selection) {
                Text(L10n.settingsNotificationDaily).tag("daily")
                Text(L10n.settingsNotificationWeekly).tag("weekly")
                Text(L10n.settingsNotificationImmediate).tag("immediate")
            }
        } label: {
            HStack(spacing: 12) {
                NolaSettingsIconTile(icon: icon, tint: tint)
                Text(title).font(.body.weight(.medium)).foregroundStyle(.primary)
                Spacer(minLength: 8)
                Text(["daily": L10n.settingsNotificationDaily, "weekly": L10n.settingsNotificationWeekly, "immediate": L10n.settingsNotificationImmediate][selection] ?? selection)
                    .foregroundStyle(.secondary)
                Image(systemName: "chevron.up.chevron.down").font(.caption).foregroundStyle(.tertiary)
            }
            .frame(maxWidth: .infinity, minHeight: 58).padding(.horizontal, 14).padding(.vertical, 8).contentShape(Rectangle())
        }
        .buttonStyle(NolaPressableButtonStyle())
        .accessibilityLabel(title)
    }
}

private struct NolaSettingsDivider: View {
    @Environment(\.colorScheme) private var colorScheme
    var body: some View {
        Rectangle().fill(DesignTokens.hairlineBorderColor(for: colorScheme)).frame(height: 0.5).padding(.leading, 60).accessibilityHidden(true)
    }
}

#Preview { SettingsView().environmentObject(ServiceContainer()) }

struct ShareSheet: UIViewControllerRepresentable {
    let items: [Any]
    var onComplete: ((Bool, Error?) -> Void)? = nil

    func makeUIViewController(context: Context) -> UIActivityViewController {
        let controller = UIActivityViewController(activityItems: items, applicationActivities: nil)
        controller.completionWithItemsHandler = { _, completed, _, error in onComplete?(completed, error) }
        return controller
    }

    func updateUIViewController(_ uiViewController: UIActivityViewController, context: Context) {}
}
