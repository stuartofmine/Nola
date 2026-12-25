// SPDX-License-Identifier: Apache-2.0
import PhotosUI
import SwiftUI
import UserNotifications
import UIKit

struct SettingsView: View {
    var ownsNavigationStack = true
    var rootFooter: AnyView? = nil
    var onOpenConversation: ((String) -> Void)? = nil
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
    @State private var archiveSaveFailed = false
    private var archiveDays: ApplePreferenceControl<Int> { container.archiveDaysControl }
    private var archiveSelection: Binding<Int> {
        archiveDays.binding(in: container.applicationRuntime) { saved in
            archiveSaveFailed = !saved
            if saved {
                UserDefaults.standard.set(archiveDays.value, forKey: IOSConversationOrganizationStore.autoArchiveDaysKey)
            }
        }
    }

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
        .task { await archiveDays.refresh(from: container.applicationRuntime) }
        .task { await refreshNotificationAuthorization() }
        .onChange(of: enableNotifications) { _, enabled in Task { await updateNotificationPreference(enabled: enabled) } }
        .onChange(of: scenePhase) { _, phase in
            guard phase == .active else { return }
            Task { await archiveDays.refresh(from: container.applicationRuntime) }
            Task { await refreshNotificationAuthorization(returningToApp: true) }
        }
    }

    private enum Category: String, CaseIterable {
        case general, providers, bots, agents, agent, permissionsAndData, about
        var titleKey: String {
            switch self {
            case .bots: "Bots"
            case .agents: "experts.manage"
            case .agent: "personal.capabilities.title"
            default: "settings.navigation." + rawValue
            }
        }
        var detailKey: String { titleKey + ".detail" }
        var systemSymbol: String? {
            switch self {
            case .bots: "cpu"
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
            case .bots, .agents: "nola-person"
            case .agent: "nola-execution"
            case .permissionsAndData: "nola-review"
            }
        }
    }

    private var categoryGroups: [[Category]] { [[.general], [.providers, .bots, .agents, .agent], [.permissionsAndData, .about]] }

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
                    .hubGlass(in: RoundedRectangle(cornerRadius: 18, style: .continuous), showShadow: true)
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
        .toolbarBackground(IOSHubPalette.canvas(colorScheme), for: .navigationBar)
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
                settingsSectionTitle(NSLocalizedString("model.subagent_routing.title", value: "Subagent & Tiered Routing", comment: "Subagent routing section"))
                IOSSubagentRoutingSection(runtime: container.applicationRuntime, models: ModelSelectionManager.getAvailableModels())
            }
            .navigationTitle(LocalizedStringKey(category.titleKey)).navigationBarTitleDisplayMode(.inline)
        case .providers: ModelsView(ownsNavigationStack: false).environmentObject(container)
        case .bots: IOSBotsSettingsView(onOpenConversation: onOpenConversation).environmentObject(container)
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
                        aboutRow(icon: Image(systemName: "link"), title: Text(verbatim: "GitHub")) {
                            Link(destination: URL(string: "https://github.com/stuartofmine/Nola")!) { Text(verbatim: "stuartofmine/Nola") }.font(.subheadline)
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
            VStack(alignment: .leading, spacing: 6) {
                Text(NSLocalizedString("settings.conversations.auto_archive", value: "Auto-archive inactive conversations", comment: "Auto-archive inactive conversations setting"))
                    .font(.body.weight(.medium)).fixedSize(horizontal: false, vertical: true)
                Picker(NSLocalizedString("settings.conversations.auto_archive", value: "Auto-archive inactive conversations", comment: "Auto-archive picker label"), selection: archiveSelection) {
                    Text(NSLocalizedString("settings.conversations.auto_archive_off", value: "Never", comment: "Disable auto-archive")).tag(0)
                    ForEach(CorePresentationPolicy.archiveChoices(including: archiveDays.value).dropFirst(), id: \.self) { days in
                        Text(String(format: NSLocalizedString("settings.conversations.auto_archive_days", value: "After %d days without user input", comment: "Auto-archive threshold in days"), days)).tag(days)
                    }
                }
                .disabled(!archiveDays.canEdit)
                .accessibilityIdentifier("settings.conversations.autoArchive")
                .labelsHidden().pickerStyle(.menu).tint(DesignTokens.actionColor)
                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                .padding(.horizontal, 12)
                .background(DesignTokens.choiceFillColor, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                if archiveDays.readFailed {
                    Text("settings.preference.read_failed").font(.footnote).foregroundStyle(.secondary)
                    Button("common.retry") { Task { await archiveDays.refresh(from: container.applicationRuntime) } }
                } else if archiveSaveFailed {
                    Text("settings.preference.save_failed").font(.footnote).foregroundStyle(.secondary)
                }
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
        IOSHubSectionHeader(title: title)
            .padding(.bottom, compactSpacing ? 0 : -10)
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
    private let content: Content
    private let tint: Color?

    init(tint: Color? = nil, @ViewBuilder content: () -> Content) { self.tint = tint; self.content = content() }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 18, style: .continuous)
        return VStack(spacing: 0) { content }
            .frame(maxWidth: .infinity, alignment: .leading)
            .clipShape(shape)
            .hubGlass(in: shape, accentBorder: tint?.opacity(0.34), showShadow: true)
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
            VStack(alignment: .leading, spacing: DesignTokens.spacing_xs) {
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
            VStack(alignment: .leading, spacing: DesignTokens.spacing_xs) {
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

// MARK: - Mobile Bots Settings View

nonisolated private struct IOSBotListCommand: Encodable, Sendable {
    let type = "bots_list"
}

nonisolated private struct IOSBotGetCommand: Encodable, Sendable {
    let type = "bot_get"
    let bot_id: String
}

nonisolated private struct IOSBotDeleteCommand: Encodable, Sendable {
    let type = "bot_delete"
    let bot_id: String
}

nonisolated struct IOSBotDocWriteCommand: Encodable, Sendable {
    let type = "bot_doc_write"
    let bot_id: String
    let doc: String
    let content: String
    let expected_content: String
}

nonisolated struct IOSBotReadDocument: Encodable, Sendable {
    let type = "bot_doc_read"
    let bot_id, doc: String
}

nonisolated struct IOSBotDocumentContent: Decodable, Sendable {
    let content: String
}

nonisolated private struct IOSBotUpsertCommand: Encodable, Sendable, Equatable {
    let type = "bot_upsert"
    let expected_updated_at_ms: Int64?
    let id: String?
    let name: String
    let description: String
    let avatar_color: String
    let avatar_image: String
    let model_override: String?
    let reasoning_effort: String?
    let permission_profile: String?
    let tags: [String]
    let enabled: Bool
    let capabilities: AppleBotCapabilities
}

nonisolated struct IOSBotCapabilityQuery: Encodable, Sendable {
    let type = "bot_capability_catalog"
    let bot_id: String?
}

extension AppleBotCapabilityCatalog {
    @MainActor
    static func deviceCatalog(runtime: IOSApplicationRuntime, botID: String?) async throws -> Self {
        let result: Self = try await runtime.executeQueryAsync(IOSBotCapabilityQuery(bot_id: botID))
        let rows = result.data_sources.map { item in
            guard let type = DataSourceType.allCases.first(where: { $0.conversationSourceKey == item.id }) else { return item }
            return Item(id: item.id, name: type.displayName, available: item.available)
        }
        return Self(mcp: result.mcp, data_sources: rows, skills: result.skills)
    }
}

nonisolated private struct IOSBotDetailEnvelope: Decodable, Sendable {
    let bot: IOSBotRecord
    let docs: AppleBotWorkspaceDocs
}

nonisolated private struct IOSBotUpsertResponse: Decodable, Sendable {
    let bot: IOSBotRecord
}

nonisolated struct IOSBotAck: Decodable, Sendable {
    let ok: Bool?
}

nonisolated private struct IOSBotConversationCreateCommand: Encodable, Sendable {
    let type = "bot_conversation_create"
    let bot_id: String
    let conversation_id: String
}

nonisolated struct IOSBotRecord: Decodable, Identifiable, Equatable, Sendable {
    let id: String
    let name: String
    let description: String
    let avatar_color: String?
    let avatar_image: String?
    let workspace_path: String?
    let model_override: String?
    let reasoning_effort: String?
    let permission_profile: String?
    let enabled: Bool?
    let updated_at_ms: Int64?
    let mobile_accessible: Bool?
    let tags: [String]?
    let capabilities: AppleBotCapabilities?
}

nonisolated private struct IOSBotListEnvelope: Decodable, Sendable {
    let bots: [IOSBotRecord]
}

nonisolated private struct IOSBotConversationCreated: Decodable, Sendable {
    let conversation_id: String
    let bot: IOSBotRecord?
}

nonisolated enum IOSRemoteBotAPI {
    static func list(_ client: AppleRemoteHostEndpoint) async throws -> [IOSBotRecord] {
        let response = try await AppleRemoteHostHTTP.sendDecodable(
            IOSBotListEnvelope.self, endpoint: client, url: client.url(path: "bots"), timeout: 10
        )
        return response.bots
    }

    static func create(_ client: AppleRemoteHostEndpoint, botID: String, id: UUID) async throws -> IOSHostBotBinding {
        guard !botID.isEmpty, ![".", ".."].contains(botID), !botID.contains("/") else {
            throw URLError(.badURL)
        }
        let url = client.url(path: "bots").appending(component: botID).appending(component: "conversations")
        let receipt = try await AppleRemoteHostHTTP.sendDecodable(
            IOSBotConversationCreated.self, endpoint: client, url: url, method: "POST", timeout: 15,
            jsonBody: ["conversation_id": id.uuidString], encryptBody: true
        )
        guard UUID(uuidString: receipt.conversation_id) == id,
              let bot = receipt.bot, bot.id == botID,
              let permission = IOSPermissionMode(rawValue: bot.permission_profile ?? "workspace_auto")
        else { throw URLError(.badServerResponse) }
        return IOSHostBotBinding(
            conversationID: id,
            identity: AppleBotReplyIdentity(id: bot.id, name: bot.name, avatarColor: bot.avatar_color, avatarImage: bot.avatar_image),
            permission: permission, modelOverride: bot.model_override
        )
    }
}

private struct IOSBotsSettingsView: View {
    var onOpenConversation: ((String) -> Void)?
    @EnvironmentObject var container: ServiceContainer
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.dismiss) private var dismiss
    @State private var localBots: [IOSBotRecord] = []
    @State private var hostBots: [IOSBotRecord] = []
    @State private var connectedHostName: String?
    @State private var listedHostID: String?
    @State private var loadRevision = 0
    @State private var pendingHostBot: (host: String, binding: IOSHostBotBinding)?
    @State private var loading = true
    @State private var startingBot: (id: String, fromHost: Bool)?
    @State private var errorMessage: String?
    @State private var showsCreateSheet = false
    @State private var editingBotID: String?
    @State private var pendingDeleteBot: IOSBotRecord? = nil

    @Environment(\.locale) private var locale
    private var botCopy: AppleBotText { AppleBotText(locale) }

    private func activeHostCredentials() -> (hostID: String, baseURL: URL, token: String, name: String, pinnedSHA256: String?)? {
        let profiles = IOSPairedHostRoster.loadProfiles()
        let activeID = IOSPairedHostRoster.activeHostID()
        let chosen = activeID == nil ? profiles.first : profiles.first(where: { $0.hostID == activeID })
        guard let profile = chosen, !profile.hostID.isEmpty,
              let url = profile.baseURL,
              let token = IOSPairedHostRoster.token(for: profile),
              !token.isEmpty else { return nil }
        return (profile.hostID, url, token, profile.displayName, profile.tlsCertificateSHA256)
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                if let errorMessage, !errorMessage.isEmpty {
                    NolaSettingsStatusBanner(message: errorMessage, isError: true) {
                        self.errorMessage = nil
                    }
                }

                if loading && localBots.isEmpty && hostBots.isEmpty {
                    HStack(spacing: 10) {
                        ProgressView()
                        Text(botCopy("loading"))
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                    }
                    .frame(maxWidth: .infinity, alignment: .center)
                    .padding(.vertical, 32)
                } else if localBots.isEmpty && hostBots.isEmpty {
                    VStack(alignment: .leading, spacing: 12) {
                        HStack(spacing: 10) {
                            Image(systemName: "cpu")
                                .font(.title3)
                                .foregroundStyle(.secondary)
                            Text(botCopy("empty"))
                                .font(.headline)
                        }
                    Text(botCopy("emptyMobile"))
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                        Button {
                            showsCreateSheet = true
                        } label: {
                            Label(botCopy("newBot"), systemImage: "plus")
                                .font(.subheadline.weight(.semibold))
                                .frame(maxWidth: .infinity, minHeight: 42)
                        }
                        .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: 12))
                    }
                    .padding(16)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .hubGlass(in: RoundedRectangle(cornerRadius: 18, style: .continuous), showShadow: true)
                } else {
                    if !localBots.isEmpty {
                        VStack(alignment: .leading, spacing: 10) {
                            if !hostBots.isEmpty {
                                Text(botCopy("device"))
                                    .font(.caption.weight(.semibold))
                                    .foregroundStyle(.secondary)
                                    .padding(.horizontal, 4)
                            }
                            ForEach(localBots) { bot in
                                botRowCard(bot, isHostBot: false)
                            }
                        }
                    }

                    if !hostBots.isEmpty {
                        VStack(alignment: .leading, spacing: 10) {
                            HStack(spacing: 6) {
                                Image(systemName: "desktopcomputer")
                                    .font(.caption2.weight(.semibold))
                                    .foregroundStyle(.secondary)
                                Text([botCopy("host"), connectedHostName].compactMap { $0 }.joined(separator: " · "))
                                    .font(.caption.weight(.semibold))
                                    .foregroundStyle(.secondary)
                            }
                            .padding(.horizontal, 4)
                            ForEach(hostBots) { bot in
                                botRowCard(bot, isHostBot: true)
                            }
                        }
                    }
                }
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 14)
        }
        .background(IOSHubPalette.canvas(colorScheme).ignoresSafeArea())
        .navigationTitle(botCopy("title"))
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Button {
                    showsCreateSheet = true
                } label: {
                    Image(systemName: "plus")
                }
                .accessibilityLabel(botCopy("newBot"))
            }
        }
        .sheet(isPresented: $showsCreateSheet) {
            IOSBotSettingsEditorSheet(botID: nil) {
                Task { await loadBots() }
            }
            .environmentObject(container)
        }
        .sheet(isPresented: Binding(
            get: { editingBotID != nil },
            set: { if !$0 { editingBotID = nil } }
        )) {
            if let bid = editingBotID {
                IOSBotSettingsEditorSheet(botID: bid) {
                    Task { await loadBots() }
                }
                .environmentObject(container)
            }
        }
        .task { await loadBots() }
        .refreshable { await loadBots() }
        .alert(
            botCopy("removeBot"),
            isPresented: Binding(
                get: { pendingDeleteBot != nil },
                set: { if !$0 { pendingDeleteBot = nil } }
            ),
            presenting: pendingDeleteBot
        ) { target in
            Button(botCopy("removeBot"), role: .destructive) {
                Task { await deleteLocalBot(target) }
            }
            Button(botCopy("cancel"), role: .cancel) {}
        } message: { target in
            Text(botCopy("removeNamed", ["name": target.name]) + "\n\n" + botCopy("removeConfirmMessage"))
        }
    }

    @ViewBuilder
    private func botRowCard(_ bot: IOSBotRecord, isHostBot: Bool) -> some View {
        let identity = AppleBotReplyIdentity(
            id: bot.id,
            name: bot.name,
            avatarColor: bot.avatar_color,
            avatarImage: bot.avatar_image
        )
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 12) {
                AppleBotAvatarBadge(bot: identity, size: 42)
                VStack(alignment: .leading, spacing: 3) {
                    Text(bot.name)
                        .font(.body.weight(.semibold))
                        .foregroundStyle(.primary)
                        .lineLimit(1)
                    if !bot.description.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                        Text(bot.description)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(2)
                    }
                    if let model = bot.model_override?.trimmingCharacters(in: .whitespacesAndNewlines), !model.isEmpty {
                        Text(model)
                            .font(.caption2.monospaced())
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                    }
                }
                Spacer(minLength: 8)
                if !isHostBot {
                    HStack(spacing: 6) {
                        Button {
                            editingBotID = bot.id
                        } label: {
                            Image(systemName: "slider.horizontal.3")
                                .font(.subheadline.weight(.medium))
                                .foregroundStyle(.secondary)
                                .frame(width: 34, height: 34)
                                .background(DesignTokens.rowFillColor, in: Circle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(botCopy("settings"))

                        Button {
                            pendingDeleteBot = bot
                        } label: {
                            Image(systemName: "trash")
                                .font(.subheadline.weight(.medium))
                                .foregroundStyle(.red)
                                .frame(width: 34, height: 34)
                                .background(DesignTokens.rowFillColor, in: Circle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(botCopy("removeBot"))
                    }
                }
            }

            if let tags = bot.tags, !tags.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(tags, id: \.self) { tag in
                            Text("#\(tag)")
                                .font(.caption2.weight(.medium))
                                .foregroundStyle(.secondary)
                                .padding(.horizontal, 8)
                                .padding(.vertical, 3)
                                .background(DesignTokens.rowFillColor, in: Capsule())
                        }
                    }
                }
            }

            Button {
                Task { await startConversation(with: bot, isHostBot: isHostBot) }
            } label: {
                HStack(spacing: 6) {
                    if startingBot?.id == bot.id && startingBot?.fromHost == isHostBot {
                        ProgressView().controlSize(.small)
                    } else {
                        Image(systemName: bot.enabled == false ? "pause.circle.fill" : "bubble.left.and.bubble.right.fill")
                            .font(.caption.weight(.semibold))
                    }
                    Text(verbatim: bot.enabled == false ? botCopy("paused") : botCopy("startChat"))
                        .font(.subheadline.weight(.semibold))
                }
                .frame(maxWidth: .infinity, minHeight: 40)
            }
            .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: 12))
            .disabled(startingBot != nil || bot.enabled == false)
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .hubGlass(in: RoundedRectangle(cornerRadius: 18, style: .continuous), showShadow: true)
    }

    private func loadBots() async {
        loadRevision &+= 1
        let revision = loadRevision
        loading = true
        errorMessage = nil
        defer { if loadRevision == revision { loading = false } }

        do {
            let envelope: IOSBotListEnvelope = try await container.applicationRuntime.executeQueryAsync(IOSBotListCommand())
            guard !Task.isCancelled, revision == loadRevision else { return }
            localBots = envelope.bots
        } catch {
            guard !Task.isCancelled, revision == loadRevision else { return }
            errorMessage = error.localizedDescription
        }

        guard let host = activeHostCredentials() else {
            clearHostBots()
            return
        }
        if listedHostID != host.hostID { clearHostBots() }
        do {
            let client = try WebAgentProvider.makeEndpoint(
                baseURL: host.baseURL, token: host.token, pinnedCertificateSHA256: host.pinnedSHA256
            )
            let bots = try await IOSRemoteBotAPI.list(client)
            guard !Task.isCancelled, revision == loadRevision else { return }
            guard activeHostCredentials()?.hostID == host.hostID else {
                clearHostBots()
                return
            }
            hostBots = bots
            listedHostID = host.hostID
            connectedHostName = host.name
        } catch {
            guard !Task.isCancelled, revision == loadRevision else { return }
            clearHostBots()
            if errorMessage == nil { errorMessage = String(localized: "model.web_host.error.unreachable") }
        }
    }

    private func clearHostBots() {
        hostBots = []
        listedHostID = nil
        connectedHostName = nil
    }

    private func startHostConversation(with bot: IOSBotRecord) async throws -> String {
        guard let host = activeHostCredentials(), host.hostID == listedHostID,
              let store = container.conversationStore as? any ConfiguredConversationCreationStore else {
            throw URLError(.notConnectedToInternet)
        }
        let settings = try await WebAgentProvider.fetchHostAgentSettings(
            baseURL: host.baseURL, token: host.token, pinnedCertificateSHA256: host.pinnedSHA256,
            modelsOnly: true, expectedHostID: host.hostID
        )
        guard settings.host_identity?.id == host.hostID,
              settings.host_identity?.permission_protocol_version == WebAgentProvider.hostPermissionProtocolVersion,
              activeHostCredentials()?.hostID == host.hostID else {
            throw URLError(.badServerResponse)
        }
        let binding: IOSHostBotBinding
        let recovering: Bool
        if let pending = pendingHostBot, pending.host == host.hostID, pending.binding.identity.id == bot.id {
            binding = pending.binding
            recovering = true
        } else {
            recovering = false
            let client = try WebAgentProvider.makeEndpoint(
                baseURL: host.baseURL, token: host.token, pinnedCertificateSHA256: host.pinnedSHA256
            )
            binding = try await IOSRemoteBotAPI.create(client, botID: bot.id, id: UUID())
            pendingHostBot = (host.hostID, binding)
        }
        guard let current = activeHostCredentials(), current.hostID == host.hostID,
              current.baseURL == host.baseURL, current.pinnedSHA256 == host.pinnedSHA256 else {
            throw URLError(.notConnectedToInternet)
        }
        let model = ModelSelectionManager.webBackendModel(
            baseURL: host.baseURL.absoluteString, pinnedCertificateSHA256: host.pinnedSHA256
        )
        let parameters = ModelParametersStore.shared.loadParameters(for: model.id, isLocal: false)
        try await Task.detached(priority: .userInitiated) {
            try store.attachHostBot(binding, model: model, parameters: parameters, recovering: recovering)
        }.value
        pendingHostBot = nil
        return binding.conversationID.uuidString
    }

    private func startConversation(with bot: IOSBotRecord, isHostBot: Bool) async {
        guard startingBot == nil, bot.enabled != false else { return }
        startingBot = (bot.id, isHostBot)
        errorMessage = nil
        defer { startingBot = nil }
        do {
            let convID: String
            if isHostBot {
                convID = try await startHostConversation(with: bot)
            } else {
                let clientConvID = UUID().uuidString
                let created: IOSBotConversationCreated = try await container.applicationRuntime.executeMutationAsync(
                    IOSBotConversationCreateCommand(bot_id: bot.id, conversation_id: clientConvID)
                )
                convID = created.conversation_id
                // The same Core header resolver initializes the model when
                // opening any unconfigured Bot conversation, including this one.
            }
            dismiss()
            onOpenConversation?(convID)
        } catch IOSApplicationRuntimeError.rejected("bot_paused") {
            errorMessage = botCopy("paused")
        } catch IOSApplicationRuntimeError.rejected("bot_settings_changed") {
            errorMessage = botCopy("createFailed")
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    private func deleteLocalBot(_ bot: IOSBotRecord) async {
        errorMessage = nil
        do {
            let _: IOSBotAck = try await container.applicationRuntime.executeMutationAsync(
                IOSBotDeleteCommand(bot_id: bot.id)
            )
            await loadBots()
        } catch {
            errorMessage = error.localizedDescription
        }
    }
}

/// Full-featured Bot Settings & Creation sheet (name, crop-and-preview avatar, role,
/// dedicated model override, reasoning effort, tool permission profile, tags, and workspace docs).
struct IOSBotSettingsEditorSheet: View {
    let botID: String?
    var onSaved: (() -> Void)? = nil

    @EnvironmentObject var container: ServiceContainer
    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorScheme) private var colorScheme

    private typealias DocTab = AppleBotWorkspaceDocs.Document

    @State private var name = ""
    @State private var description = ""
    @State private var color: AppleExpertBubbleColor = .teal
    @State private var avatarImage: String?
    @State private var selectedPhoto: PhotosPickerItem?
    @State private var pendingCropImage: UIImage?
    @State private var loadingPhoto = false
    @State private var capabilities = AppleBotCapabilities()
    @State private var tagsText = ""
    @State private var enabled = true
    @State private var modelOverride = ""
    @State private var reasoningEffort = ""
    @State private var permissionProfile = ""
    @State private var docs = AppleBotWorkspaceDocs()
    @State private var originalDocs = AppleBotWorkspaceDocs()
    @State private var settingsRevision: Int64?
    @State private var originalSettings: IOSBotUpsertCommand?
    @State private var conflict: (doc: DocTab, latest: String)?
    @State private var discardConflict = false
    @State private var discardChanges = false
    @State private var availableModels: [ModelInfo] = []
    @State private var loadFailed = false
    @State private var loaded = false
    @State private var activeDocTab: DocTab = .soul
    @State private var loading = false
    @State private var saving = false
    @State private var confirmsDelete = false
    @State private var error: String?

    @Environment(\.locale) private var locale
    private var botCopy: AppleBotText { AppleBotText(locale) }
    private var activeDocBinding: Binding<String> {
        Binding(get: { docs[activeDocTab] }, set: { docs[activeDocTab] = $0 })
    }

    private var settings: IOSBotUpsertCommand {
        let tags = tagsText.split(whereSeparator: { $0 == "," || $0 == "，" })
            .map { String($0).trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
        return IOSBotUpsertCommand(
            expected_updated_at_ms: settingsRevision,
            id: botID, name: name.trimmingCharacters(in: .whitespacesAndNewlines),
            description: description.trimmingCharacters(in: .whitespacesAndNewlines),
            avatar_color: color.rawValue, avatar_image: avatarImage ?? "", model_override: modelOverride,
            reasoning_effort: reasoningEffort, permission_profile: permissionProfile,
            tags: tags, enabled: enabled, capabilities: capabilities
        )
    }

    private var hasChanges: Bool {
        guard loaded else { return false }
        return settings != originalSettings || docs != originalDocs
    }

    var body: some View {
        ZStack {
        NavigationStack {
            Form {
                if loaded { editorFields }
            }
            .disabled(!loaded || saving || loadingPhoto)
            .overlay {
                if loadFailed {
                    ContentUnavailableView {
                        Label(botCopy("settings"), systemImage: "exclamationmark.triangle")
                    } description: {
                        Text(error ?? "")
                    } actions: {
                        Button(String(localized: "Retry")) { Task { await loadEditor() } }
                    }
                    .background(NolaPageBackground())
                } else if !loaded {
                    ProgressView()
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                        .background(NolaPageBackground())
                }
            }
            .safeAreaInset(edge: .top, spacing: 0) {
                if !loadFailed, let error {
                    NolaSettingsStatusBanner(message: error, isError: true) { self.error = nil }
                        .padding(.horizontal).padding(.top, 6)
                }
            }
            .navigationTitle(botCopy(botID == nil ? "newBot" : "settings"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(String(localized: "Cancel")) {
                        if hasChanges { discardChanges = true } else { dismiss() }
                    }
                    .disabled(saving)
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button {
                        Task { await submit() }
                    } label: {
                        if saving { ProgressView() }
                        else { Text(botID == nil ? botCopy("create") : String(localized: "Save")) }
                    }
                    .disabled(saving || !loaded || loadingPhoto || !hasChanges || name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
            .confirmationDialog(botCopy("removeNamed", ["name": name]), isPresented: $confirmsDelete, titleVisibility: .visible) {
                Button(botCopy("removeBot"), role: .destructive) { Task { await deleteBot() } }
                Button(String(localized: "Cancel"), role: .cancel) {}
            } message: {
                Text(botCopy("removeConfirmMessage"))
            }
            .confirmationDialog(botCopy("discardTitle"), isPresented: $discardChanges, titleVisibility: .visible) {
                Button(botCopy("discard"), role: .destructive) { dismiss() }
                Button(String(localized: "Cancel"), role: .cancel) {}
            }
            .task(id: selectedPhoto) {
                guard let item = selectedPhoto else { return }
                loadingPhoto = true
                error = nil
                defer {
                    if item == selectedPhoto {
                        selectedPhoto = nil
                        loadingPhoto = false
                    }
                }
                do {
                    guard let data = try await item.loadTransferable(type: Data.self), !Task.isCancelled else {
                        if !Task.isCancelled { error = botCopy("photoFailed") }
                        return
                    }
                    let image = await Task.detached(priority: .userInitiated) {
                        AppleInlineImage.thumbnail(data: data, maxPixels: 1600).map { UIImage(cgImage: $0) }
                    }.value
                    guard !Task.isCancelled, item == selectedPhoto else { return }
                    if let image { pendingCropImage = image }
                    else { error = botCopy("photoFailed") }
                } catch {
                    if !Task.isCancelled { self.error = error.localizedDescription }
                }
            }
            .task { if !loaded { await loadEditor() } }
            .sheet(isPresented: Binding(
                get: { conflict != nil }, set: { if !$0 { conflict = nil } }
            )) {
                if let conflict {
                    NavigationStack {
                        Form {
                            Section {
                                Text(botCopy("reviewConflict", ["doc": conflict.doc.rawValue]))
                            }
                            Section(botCopy("latest")) {
                                Text(verbatim: conflict.latest)
                                    .font(.system(.callout, design: .monospaced))
                                    .textSelection(.enabled)
                            }
                            Section(botCopy("unsaved")) {
                                TextEditor(text: activeDocBinding)
                                    .font(.system(.callout, design: .monospaced))
                                    .frame(minHeight: 150)
                            }
                            Button(botCopy("continueEditing")) { resolveConflict(keepDraft: true) }
                            Button(botCopy("useLatest"), role: .destructive) { discardConflict = true }
                        }
                        .navigationTitle(conflict.doc.rawValue)
                        .navigationBarTitleDisplayMode(.inline)
                        .toolbar {
                            ToolbarItem(placement: .cancellationAction) {
                                Button(String(localized: "Cancel")) { self.conflict = nil }
                            }
                        }
                        .confirmationDialog(botCopy("discardDocs"), isPresented: $discardConflict, titleVisibility: .visible) {
                            Button(botCopy("discard"), role: .destructive) { resolveConflict(keepDraft: false) }
                            Button(String(localized: "Cancel"), role: .cancel) {}
                        }
                    }
                }
            }
        }
        if loadingPhoto {
            ZStack {
                Color.black.opacity(0.35).ignoresSafeArea()
                ProgressView()
                    .tint(.white)
                    .scaleEffect(1.2)
                    .padding(22)
                    .background(.ultraThinMaterial, in: RoundedRectangle(cornerRadius: 14))
            }
        }
        if let img = pendingCropImage {
            IOSAvatarCropperSheet(image: img) { croppedDataURL in
                avatarImage = croppedDataURL
                pendingCropImage = nil
            } onCancel: {
                pendingCropImage = nil
            }
            .transition(.opacity)
            .zIndex(10)
        }
        }
        .interactiveDismissDisabled(saving || loadingPhoto || pendingCropImage != nil || hasChanges)
        .animation(.easeInOut(duration: 0.18), value: pendingCropImage != nil)
    }

    private var colorButtons: some View {
        ForEach(AppleExpertBubbleColor.allCases) { swatch in
            let selected = color == swatch
            Button { color = swatch } label: {
                Circle()
                    .fill(swatch.accent(colorScheme))
                    .frame(width: 28, height: 28)
                    .overlay {
                        if selected {
                            Image(systemName: "checkmark")
                                .font(.caption.bold())
                                .foregroundStyle(.white)
                        }
                    }
                    .frame(width: 44, height: 44)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(NSLocalizedString(swatch.localizationKey, comment: "Bot color"))
            .accessibilityAddTraits(selected ? .isSelected : [])
        }
    }

    @ViewBuilder
    private var editorFields: some View {
        Section(botCopy("identity")) {
            HStack(spacing: 14) {
                AppleBotAvatarBadge(
                    bot: AppleBotReplyIdentity(
                        id: botID ?? "new",
                        name: name.isEmpty ? "Bot" : name,
                        avatarColor: color.rawValue,
                        avatarImage: avatarImage
                    ),
                    size: 56
                )
                VStack(alignment: .leading, spacing: 6) {
                    PhotosPicker(selection: $selectedPhoto, matching: .images, photoLibrary: .shared()) {
                        Label(
                            avatarImage == nil
                                ? (botCopy("chooseAvatar"))
                                : (botCopy("changeAvatar")),
                            systemImage: "photo.badge.plus"
                        )
                        .font(.subheadline.weight(.medium))
                    }
                    .buttonStyle(.borderless)
                    if avatarImage != nil {
                        Button(botCopy("clearAvatar"), role: .destructive) {
                            avatarImage = nil
                        }
                        .buttonStyle(.borderless)
                        .font(.subheadline)
                    }
                }
            }
            .padding(.vertical, 4)

            TextField(botCopy("botName"), text: $name)
            VStack(alignment: .leading, spacing: 6) {
                TextField(botCopy("botRole"), text: $description, axis: .vertical)
                    .lineLimit(1...5)
                Text(botCopy("roleHint")).font(.caption).foregroundStyle(.secondary)
            }
            .padding(.vertical, 2)
            TextField(botCopy("tags"), text: $tagsText)
            Toggle(botCopy("enabled"), isOn: $enabled)
        }

        Section(botCopy("accentColor")) {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 0) { colorButtons }.fixedSize(horizontal: true, vertical: false)
                LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 0), count: 4), spacing: 0) {
                    colorButtons
                }
            }
            .frame(maxWidth: .infinity)
            .listRowInsets(EdgeInsets(top: 6, leading: 6, bottom: 6, trailing: 6))
        }

        Section(botCopy("modelReasoning")) {
            Picker(botCopy("model"), selection: $modelOverride) {
                Text(botCopy("followDefault")).tag("")
                if !modelOverride.isEmpty && !availableModels.contains(where: { $0.id == modelOverride }) {
                    Text(verbatim: modelOverride).tag(modelOverride)
                }
                ForEach(availableModels) { model in
                    Text(model.name).tag(model.id)
                }
            }
            Picker(botCopy("reasoningEffort"), selection: $reasoningEffort) {
                let efforts = ["none", "minimal", "low", "medium", "high", "xhigh", "max"]
                Text(botCopy("automatic")).tag("")
                if !reasoningEffort.isEmpty && !efforts.contains(reasoningEffort) {
                    Text(ReasoningEffortPresentation.label(reasoningEffort)).tag(reasoningEffort)
                }
                ForEach(efforts, id: \.self) { effort in
                    Text(ReasoningEffortPresentation.label(effort)).tag(effort)
                }
            }
        }
        Section {
            Picker(botCopy("permissionProfile"), selection: $permissionProfile) {
                Text(botCopy("inherit")).tag("")
                ForEach(IOSPermissionMode.allCases) { mode in
                    Text(mode.title).tag(mode.rawValue)
                }
            }
        } footer: {
            if let mode = IOSPermissionMode(rawValue: permissionProfile) {
                Text(mode.detail)
            }
        }
        Section {
            AppleBotCapabilitiesEditor(value: $capabilities) {
                try await AppleBotCapabilityCatalog.deviceCatalog(runtime: container.applicationRuntime, botID: botID)
            }
        }
        if botID != nil {
            Section(botCopy("docs")) {
                Picker(botCopy("docs"), selection: $activeDocTab) {
                    ForEach(DocTab.allCases) { tab in
                        Text(verbatim: tab.rawValue + (docs.changed(tab, since: originalDocs) ? " •" : "")).tag(tab)
                    }
                }
                .pickerStyle(.segmented)
                TextEditor(text: activeDocBinding)
                    .font(.system(.callout, design: .monospaced))
                    .autocorrectionDisabled()
                    .textInputAutocapitalization(.never)
                    .frame(minHeight: 170)
                    .accessibilityLabel(activeDocTab.rawValue)
            }
            Section {
                Button(botCopy("removeBot"), role: .destructive) { confirmsDelete = true }
            }
        }
    }

    private func loadEditor() async {
        guard !loading else { return }
        loading = true
        loadFailed = false
        error = nil
        defer { loading = false }
        let runtime = container.applicationRuntime
        do {
            if let botID {
                let detail: IOSBotDetailEnvelope = try await runtime.executeQueryAsync(IOSBotGetCommand(bot_id: botID))
                guard !Task.isCancelled else { return }
                settingsRevision = detail.bot.updated_at_ms
                enabled = detail.bot.enabled ?? true
                name = detail.bot.name
                description = detail.bot.description
                color = detail.bot.avatar_color.flatMap { AppleExpertBubbleColor(rawValue: $0.lowercased()) } ?? .teal
                avatarImage = detail.bot.avatar_image
                modelOverride = detail.bot.model_override ?? ""
                reasoningEffort = detail.bot.reasoning_effort ?? ""
                permissionProfile = detail.bot.permission_profile ?? ""
                capabilities = detail.bot.capabilities ?? AppleBotCapabilities()
                tagsText = (detail.bot.tags ?? []).joined(separator: ", ")
                docs = detail.docs
                originalDocs = detail.docs
            }
            originalSettings = settings
            loaded = true
            // Keep identity and documents available when the model catalog is slow or unavailable.
            let models = try await runtime.listModelProfilesAsync()
                .compactMap(ModelSelectionManager.modelInfo(from:)).filter { !$0.isWebBackend }
            guard !Task.isCancelled else { return }
            availableModels = models
        } catch {
            if Task.isCancelled { return }
            self.error = error.localizedDescription
            loadFailed = !loaded
        }
    }

    private func resolveConflict(keepDraft: Bool) {
        guard let conflict else { return }
        originalDocs[conflict.doc] = conflict.latest
        if !keepDraft { docs[conflict.doc] = conflict.latest }
        self.conflict = nil
    }

    private func submit() async {
        guard !saving, loaded, !loadingPhoto, conflict == nil else { return }
        saving = true
        error = nil
        defer { saving = false }
        do {
            let runtime = container.applicationRuntime
            if let botID {
                for doc in DocTab.allCases where docs.changed(doc, since: originalDocs) {
                    let draft = docs[doc]
                    do {
                        let _: IOSBotAck = try await runtime.executeMutationAsync(
                            IOSBotDocWriteCommand(bot_id: botID, doc: doc.rawValue, content: draft, expected_content: originalDocs[doc])
                        )
                        originalDocs[doc] = draft
                    } catch IOSApplicationRuntimeError.rejected("bot_document_changed") {
                        let latest: IOSBotDocumentContent = try await runtime.executeQueryAsync(
                            IOSBotReadDocument(bot_id: botID, doc: doc.rawValue)
                        )
                        activeDocTab = doc
                        conflict = (doc, latest.content)
                        return
                    }
                }
            }
            if settings != originalSettings {
                let _: IOSBotUpsertResponse = try await runtime.executeMutationAsync(settings)
            }
            onSaved?()
            dismiss()
        } catch IOSApplicationRuntimeError.rejected("bot_settings_changed") {
            self.error = botCopy("settingsChanged")
        } catch {
            self.error = error.localizedDescription
        }
    }

    private func deleteBot() async {
        guard let botID else { return }
        saving = true
        error = nil
        defer { saving = false }
        do {
            let _: IOSBotAck = try await container.applicationRuntime.executeMutationAsync(
                IOSBotDeleteCommand(bot_id: botID)
            )
            onSaved?()
            dismiss()
        } catch {
            self.error = error.localizedDescription
        }
    }
}

/// Interactive circular avatar cropper with pinch-to-zoom, pan, circular mask cutout, and live thumbnail preview.
struct IOSAvatarCropperSheet: View {
    let image: UIImage
    @Environment(\.locale) private var locale
    private var botCopy: AppleBotText { AppleBotText(locale) }
    let onConfirm: (String) -> Void
    let onCancel: () -> Void

    @State private var scale: CGFloat = 1.0
    @State private var lastScale: CGFloat = 1.0
    @State private var offset: CGSize = .zero
    @State private var lastOffset: CGSize = .zero

    var body: some View {
        GeometryReader { proxy in
            let cropDiameter = max(120, min(proxy.size.width - 48, 300))
            let baseSize = fittedBaseSize(for: cropDiameter)
            ZStack {
                Color.black.ignoresSafeArea()

                // Interactive photo layer
                Image(uiImage: image)
                    .resizable()
                    .frame(width: baseSize.width, height: baseSize.height)
                    .scaleEffect(scale)
                    .offset(offset)
                    .frame(width: proxy.size.width, height: proxy.size.height)
                    .contentShape(Rectangle())
                    .clipped()
                    .gesture(
                        SimultaneousGesture(
                            DragGesture()
                                .onChanged { value in
                                    let proposed = CGSize(
                                        width: lastOffset.width + value.translation.width,
                                        height: lastOffset.height + value.translation.height
                                    )
                                    offset = clampedOffset(proposed, scale: scale, baseSize: baseSize, cropDiameter: cropDiameter)
                                }
                                .onEnded { _ in
                                    lastOffset = offset
                                },
                            MagnificationGesture()
                                .onChanged { value in
                                    let nextScale = min(max(1.0, lastScale * value), 4.0)
                                    scale = nextScale
                                    offset = clampedOffset(offset, scale: nextScale, baseSize: baseSize, cropDiameter: cropDiameter)
                                }
                                .onEnded { _ in
                                    lastScale = scale
                                    lastOffset = offset
                                }
                        )
                    )

                // Dark scrim with circular cutout
                CircularCutoutMask(diameter: cropDiameter)
                    .fill(Color.black.opacity(0.62), style: FillStyle(eoFill: true))
                    .allowsHitTesting(false)

                Circle()
                    .strokeBorder(Color.white.opacity(0.85), lineWidth: 1.5)
                    .frame(width: cropDiameter, height: cropDiameter)
                    .allowsHitTesting(false)

                // Top instruction & bottom live preview + actions
                VStack {
                    Text(botCopy("cropHint"))
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(Color.white.opacity(0.9))
                        .padding(.top, 18)

                    Spacer()

                    // Zoom slider + Reset for effortless one-handed adjustment
                    HStack(spacing: 12) {
                        Image(systemName: "minus.magnifyingglass")
                            .font(.caption)
                            .foregroundStyle(Color.white.opacity(0.75))
                        Slider(
                            value: Binding(
                                get: { scale },
                                set: { next in
                                    scale = next
                                    lastScale = next
                                    offset = clampedOffset(offset, scale: next, baseSize: baseSize, cropDiameter: cropDiameter)
                                    lastOffset = offset
                                }
                            ),
                            in: 1.0...4.0
                        )
                        .tint(.white)
                        Image(systemName: "plus.magnifyingglass")
                            .font(.caption)
                            .foregroundStyle(Color.white.opacity(0.75))
                        Button(botCopy("reset")) {
                            withAnimation(.easeOut(duration: 0.16)) {
                                scale = 1.0
                                lastScale = 1.0
                                offset = .zero
                                lastOffset = .zero
                            }
                        }
                        .font(.caption.weight(.medium))
                        .foregroundStyle(Color.white.opacity(0.85))
                    }
                    .padding(.horizontal, 24)
                    .padding(.bottom, 10)

                    HStack(spacing: 16) {
                        Button(botCopy("cancel")) {
                            onCancel()
                        }
                        .font(.body)
                        .foregroundStyle(.white)
                        .frame(minWidth: 64, minHeight: 44)

                        Spacer()

                        // Live circular avatar preview
                        VStack(spacing: 4) {
                            Image(uiImage: image)
                                .resizable()
                                .frame(
                                    width: baseSize.width * (44 / cropDiameter),
                                    height: baseSize.height * (44 / cropDiameter)
                                )
                                .scaleEffect(scale)
                                .offset(
                                    x: offset.width * (44 / cropDiameter),
                                    y: offset.height * (44 / cropDiameter)
                                )
                                .frame(width: 44, height: 44)
                                .clipShape(Circle())
                                .overlay(Circle().strokeBorder(Color.white.opacity(0.5), lineWidth: 1))
                            Text(botCopy("preview"))
                                .font(.caption2)
                                .foregroundStyle(Color.white.opacity(0.75))
                        }

                        Spacer()

                        Button(botCopy("useAvatar")) {
                            if let dataURL = renderCroppedJPEG(baseSize: baseSize, cropDiameter: cropDiameter) {
                                onConfirm(dataURL)
                            }
                        }
                        .font(.body.weight(.semibold))
                        .foregroundStyle(Color.accentColor)
                        .frame(minWidth: 64, minHeight: 44)
                    }
                    .padding(.horizontal, 24)
                    .padding(.bottom, 26)
                }
            }
        }
    }

    private func fittedBaseSize(for cropDiameter: CGFloat) -> CGSize {
        let w = max(image.size.width, 1)
        let h = max(image.size.height, 1)
        let aspect = w / h
        if aspect >= 1 {
            return CGSize(width: cropDiameter * aspect, height: cropDiameter)
        } else {
            return CGSize(width: cropDiameter, height: cropDiameter / aspect)
        }
    }

    private func clampedOffset(_ proposed: CGSize, scale: CGFloat, baseSize: CGSize, cropDiameter: CGFloat) -> CGSize {
        let maxX = max(0, (baseSize.width * scale - cropDiameter) / 2)
        let maxY = max(0, (baseSize.height * scale - cropDiameter) / 2)
        return CGSize(
            width: min(max(proposed.width, -maxX), maxX),
            height: min(max(proposed.height, -maxY), maxY)
        )
    }

    private func renderCroppedJPEG(baseSize: CGSize, cropDiameter: CGFloat) -> String? {
        let outSide: CGFloat = 200
        let ratio = outSide / cropDiameter
        let drawW = baseSize.width * scale * ratio
        let drawH = baseSize.height * scale * ratio
        let drawX = (outSide - drawW) / 2 + offset.width * ratio
        let drawY = (outSide - drawH) / 2 + offset.height * ratio
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        format.opaque = true
        let renderer = UIGraphicsImageRenderer(size: CGSize(width: outSide, height: outSide), format: format)
        let rendered = renderer.image { context in
            UIColor.white.setFill()
            context.fill(CGRect(x: 0, y: 0, width: outSide, height: outSide))
            image.draw(in: CGRect(x: drawX, y: drawY, width: drawW, height: drawH))
        }
        guard let jpeg = rendered.jpegData(compressionQuality: 0.86) else { return nil }
        return "data:image/jpeg;base64," + jpeg.base64EncodedString()
    }
}

private struct CircularCutoutMask: Shape {
    let diameter: CGFloat
    func path(in rect: CGRect) -> Path {
        var path = Path()
        path.addRect(rect)
        let circleRect = CGRect(
            x: rect.midX - diameter / 2,
            y: rect.midY - diameter / 2,
            width: diameter,
            height: diameter
        )
        path.addEllipse(in: circleRect)
        return path
    }
}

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
