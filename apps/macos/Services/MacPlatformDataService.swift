// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Provides truthful macOS data-source authorization and freshness snapshots.

import Contacts
import CryptoKit
import EventKit
import Foundation
import Observation
import UserNotifications

enum MacDataAuthorization: String, Sendable {
    case available, notDetermined, denied, restricted, unavailable

    var title: String {
        switch self {
        case .available: String(localized: "Available")
        case .notDetermined: String(localized: "Permission Required")
        case .denied: String(localized: "Access Denied")
        case .restricted: String(localized: "Restricted")
        case .unavailable: String(localized: "Unavailable")
        }
    }
}

struct MacDataSourceSnapshot: Identifiable, Sendable {
    enum Kind: String, Sendable {
        case contacts, calendar, reminders, notifications, health
        var supportsChatContext: Bool { self != .notifications }
    }

    let kind: Kind
    let title, subtitle, symbol: String
    let authorization: MacDataAuthorization
    let value: String?
    let updatedAt: Date?
    let isIncludedInChat: Bool

    var id: String { kind.rawValue }
    var sourceID: String { MacDataSourceRegistry.platformSourceID(kind.rawValue) }
}

struct MacPlatformDataContext: Identifiable, Sendable {
    let sourceID, title, content: String
    let observedAt: Date?
    var authorization: MacDataAuthorization = .notDetermined
    var id: String { sourceID }

    var coreComponent: MacCoreContextComponent {
        MacCoreContextComponent(
            kind: "platform_data", id: sourceID, content: content,
            source: .init(
                uri: "nola://data-source/\(sourceID)", title: title,
                observedAt: observedAt.map { AppleJSONCodec.iso8601String(from: $0) },
                authorization: authorization.rawValue
            ), contextSourceID: sourceID
        )
    }
}

struct MacPlatformContextSelection: Sendable {
    let conversationID: String?
    let kinds: Set<MacDataSourceSnapshot.Kind>
    let stepGuidance: Bool
    var disclosesToCloud = true
}

@MainActor
@Observable
final class MacPlatformDataService {
    static let shared = MacPlatformDataService()

    var snapshots: [MacDataSourceSnapshot] = []
    var isRefreshing = false
    private(set) var validatingKinds: Set<MacDataSourceSnapshot.Kind> = []
    private(set) var requestingAccess: Set<MacDataSourceSnapshot.Kind> = []
    private(set) var permissionRequestErrors: [MacDataSourceSnapshot.Kind: String] = [:]
    var automationContextText = ""
    var automationContextUpdatedAt: Date?
    var automationContextError: String?

    @ObservationIgnored private lazy var contactStore = CNContactStore()
    @ObservationIgnored private lazy var eventStore = EKEventStore()
    private let registry: MacDataSourceRegistry
    private let preferences: UserDefaults
    @ObservationIgnored private let permissionRequest: ((MacDataSourceSnapshot.Kind) async throws -> Void)?
    private var notificationTokens: [NSObjectProtocol] = []
    @ObservationIgnored private var isMonitoringChanges = false
    @ObservationIgnored private var debouncedRefreshTask: Task<Void, Never>?
    @ObservationIgnored private var periodicRefreshTask: Task<Void, Never>?

    init(
        registry: MacDataSourceRegistry? = nil,
        startsPeriodicRefresh: Bool = !MacProcessRuntimePolicy.isRunningTests,
        preferences: UserDefaults = .standard,
        permissionRequest: ((MacDataSourceSnapshot.Kind) async throws -> Void)? = nil
    ) {
        self.registry = registry ?? .shared
        self.preferences = preferences
        self.permissionRequest = permissionRequest
        snapshots = Self.placeholderSnapshots
        if startsPeriodicRefresh {
            periodicRefreshTask = Task { @MainActor [weak self] in
                while !Task.isCancelled {
                    try? await Task.sleep(for: .seconds(900))
                    guard !Task.isCancelled else { return }
                    await self?.refresh()
                }
            }
        }
    }

    func refresh(synchronizeAutomations: Bool = true) async {
        ensureMonitoringChanges()
        guard !isRefreshing else { return }
        isRefreshing = true; defer { isRefreshing = false }
        async let contacts = contactSnapshot()
        async let calendar = calendarSnapshot()
        async let reminders = reminderSnapshot()
        async let notifications = notificationSnapshot()
        snapshots = await [contacts, calendar, reminders, notifications, healthSnapshot()]
        automationContextText = await buildAutomationContext()
        automationContextUpdatedAt = .now
        persistAutomationContextSnapshot()
        if synchronizeAutomations {
            let key = "nola.mac.personalData.automationFingerprint"
            let fingerprint = SHA256.hash(data: Data(automationContextText.utf8)).map { String(format: "%02x", $0) }.joined()
            let previous = preferences.string(forKey: key)
            preferences.set(fingerprint, forKey: key)
            if let previous, previous != fingerprint { MacAutomationStore.triggerDataChangeAutomations(for: .personalData) }
        }
    }

    func requestAccess(for kind: MacDataSourceSnapshot.Kind) async {
        guard kind != .health, requestingAccess.insert(kind).inserted else { return }
        defer { requestingAccess.remove(kind) }
        permissionRequestErrors[kind] = nil
        ensureMonitoringChanges()
        do {
            if let permissionRequest { try await permissionRequest(kind) }
            else {
                switch kind {
                case .contacts: _ = try await contactStore.requestAccess(for: .contacts)
                case .calendar: _ = try await eventStore.requestFullAccessToEvents()
                case .reminders: _ = try await eventStore.requestFullAccessToReminders()
                case .notifications: _ = try await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .badge, .sound])
                case .health: break
                }
            }
        } catch { permissionRequestErrors[kind] = error.localizedDescription }
        await refresh()
    }

    private func scheduleDebouncedRefresh() {
        debouncedRefreshTask?.cancel()
        debouncedRefreshTask = Task { @MainActor [weak self] in
            try? await Task.sleep(for: .seconds(2))
            guard !Task.isCancelled else { return }
            await self?.refresh()
        }
    }

    private func ensureMonitoringChanges() {
        guard !isMonitoringChanges else { return }
        isMonitoringChanges = true
        for name in [Notification.Name.CNContactStoreDidChange, .EKEventStoreChanged] {
            notificationTokens.append(NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.scheduleDebouncedRefresh() }
            })
        }
    }

    func setAccessPolicy(_ policy: MacDataSourceAccessPolicy, for kind: MacDataSourceSnapshot.Kind) {
        guard kind.supportsChatContext else { return }
        registry.setPolicy(policy, for: sourceID(for: kind))
        if let i = snapshots.firstIndex(where: { $0.kind == kind }) {
            let v = snapshots[i]
            snapshots[i] = MacDataSourceSnapshot(
                kind: v.kind, title: v.title, subtitle: v.subtitle, symbol: v.symbol,
                authorization: v.authorization, value: v.value, updatedAt: v.updatedAt,
                isIncludedInChat: policy == .defaultEnabled
            )
        }
    }

    func isEnabled(_ kind: MacDataSourceSnapshot.Kind, conversationID: String?) -> Bool {
        registry.isEnabled(sourceID: sourceID(for: kind), conversationID: conversationID)
    }

    func validate(_ kind: MacDataSourceSnapshot.Kind) async {
        validatingKinds.insert(kind); defer { validatingKinds.remove(kind) }
        ensureMonitoringChanges()
        let snapshot: MacDataSourceSnapshot = switch kind {
        case .contacts: await contactSnapshot()
        case .calendar: await calendarSnapshot()
        case .reminders: await reminderSnapshot()
        case .notifications: await notificationSnapshot()
        case .health: healthSnapshot()
        }
        if let i = snapshots.firstIndex(where: { $0.kind == kind }) { snapshots[i] = snapshot }
        else { snapshots.append(snapshot) }
    }

    func contextItems(
        conversationID: String?, consumer: String = "chat", purpose: String = "context",
        disclosedToCloud: Bool = true, recordsUsage: Bool = true
    ) async -> [MacPlatformDataContext] {
        await contextItems(selection: captureContextSelection(conversationID: conversationID, disclosesToCloud: disclosedToCloud),
                           consumer: consumer, purpose: purpose, recordsUsage: recordsUsage)
    }

    static func automationKind(for sourceID: String) throws -> MacDataSourceSnapshot.Kind {
        guard let kind = [MacDataSourceSnapshot.Kind.contacts, .calendar, .reminders, .health]
            .first(where: { MacDataSourceRegistry.platformSourceID($0.rawValue) == sourceID }) else {
            throw NSError(domain: "MacAutomationDependency", code: 1,
                          userInfo: [NSLocalizedDescriptionKey: "Unsupported automation dependency: \(sourceID)"])
        }
        return kind
    }

    func prepareAutomationSource(sourceID: String, purpose: String) async throws -> MacPlatformDataContext {
        let kind = try Self.automationKind(for: sourceID)
        guard isEnabled(kind, conversationID: nil), mayRead(kind) else {
            throw NSError(domain: "MacAutomationDependency", code: 2,
                          userInfo: [NSLocalizedDescriptionKey: "Automation dependency is not authorized: \(sourceID)"])
        }
        await validate(kind)
        let selection = MacPlatformContextSelection(
            conversationID: nil, kinds: [kind],
            stepGuidance: preferences.object(forKey: MacRunNotificationPreferenceKeys.stepGuidance) as? Bool ?? true
        )
        let items = await contextItems(selection: selection, consumer: "automation", purpose: purpose)
        guard isEnabled(kind, conversationID: nil), items.count == 1, let item = items.first,
              item.sourceID == sourceID, item.authorization == .available, item.observedAt != nil else {
            throw NSError(domain: "MacAutomationDependency", code: 3,
                          userInfo: [NSLocalizedDescriptionKey: "Automation dependency returned no usable data: \(sourceID)"])
        }
        return item
    }

    private func allowsHealthContext(conversationID: String?, disclosesToCloud: Bool) -> Bool {
        guard disclosesToCloud else { return true }
        guard let conversationID else { return false }
        return registry.conversationOverride(sourceID: sourceID(for: .health), conversationID: conversationID) == true
    }

    func captureContextSelection(conversationID: String?, disclosesToCloud: Bool = true) -> MacPlatformContextSelection {
        let enabled = registry.enabledSourceIDs(conversationID: conversationID, disclosesToCloud: disclosesToCloud)
        return .init(
            conversationID: conversationID,
            kinds: Set([MacDataSourceSnapshot.Kind.contacts, .calendar, .reminders, .health].filter { kind in
                enabled.contains(sourceID(for: kind)) && (kind != .health || allowsHealthContext(conversationID: conversationID, disclosesToCloud: disclosesToCloud))
            }),
            stepGuidance: preferences.object(forKey: MacRunNotificationPreferenceKeys.stepGuidance) as? Bool ?? true,
            disclosesToCloud: disclosesToCloud
        )
    }

    private func mayRead(_ kind: MacDataSourceSnapshot.Kind) -> Bool {
        guard registry.canAccess(sourceID(for: kind), permission: .readContent) else { return false }
        return switch kind {
        case .contacts: isContactAccessAvailable
        case .calendar: isEventAccessAvailable(.event)
        case .reminders: isEventAccessAvailable(.reminder)
        case .health: true
        case .notifications: false
        }
    }

    func contextItems(selection: MacPlatformContextSelection, consumer: String = "chat",
                      purpose: String = "context", recordsUsage: Bool = true) async -> [MacPlatformDataContext] {
        let cid = selection.conversationID
        func canReadSelected(_ kind: MacDataSourceSnapshot.Kind) -> Bool {
            !Self.suppressesPersonalDataReadsForTests && selection.kinds.contains(kind) && mayRead(kind)
                && registry.enabledSourceIDs(conversationID: cid, disclosesToCloud: selection.disclosesToCloud).contains(sourceID(for: kind))
        }
        var items: [MacPlatformDataContext] = []
        let loaders: [(MacDataSourceSnapshot.Kind, Bool, String, () async -> String)] = [
            (.contacts, isContactAccessAvailable, String(localized: "Contacts"), { await self.contactContext() }),
            (.calendar, isEventAccessAvailable(.event), String(localized: "Calendar"), { await self.calendarContext() }),
            (.reminders, isEventAccessAvailable(.reminder), String(localized: "Reminders"), { await self.reminderContext() }),
        ]
        for (kind, available, title, load) in loaders where canReadSelected(kind) && available {
            let text = await load()
            if !text.isEmpty, mayRead(kind) {
                items.append(.init(sourceID: sourceID(for: kind), title: title, content: text, observedAt: .now, authorization: .available))
            }
        }
        if canReadSelected(.health), allowsHealthContext(conversationID: cid, disclosesToCloud: selection.disclosesToCloud),
           let health = HealthSummarySync.latest() {
            var content = "Activity date: \(health.activityDate.formatted(date: .abbreviated, time: .omitted))\nSteps: \(Int(health.steps))\nDistance: \(String(format: "%.2f", health.distanceKilometers)) km\nActive energy: \(Int(health.activeEnergyKilocalories)) kcal\nExercise: \(Int(health.exerciseMinutes)) min"
            if selection.stepGuidance {
                content += health.steps < 5_000
                    ? "\nStep guidance: activity is low; consider adding a walk if appropriate."
                    : "\nStep guidance: current activity is on track."
            }
            items.append(.init(sourceID: sourceID(for: .health), title: String(localized: "Health"), content: content, observedAt: health.generatedAt, authorization: .available))
        }
        let stillEnabled = registry.enabledSourceIDs(conversationID: cid, disclosesToCloud: selection.disclosesToCloud)
        items = items.filter { item in stillEnabled.contains(item.sourceID) && selection.kinds.contains { sourceID(for: $0) == item.sourceID && mayRead($0) } }
        if recordsUsage {
            for item in items {
                registry.recordUsage(sourceID: item.sourceID, sourceTitle: item.title, consumer: consumer,
                                     purpose: purpose, conversationID: cid, disclosedToCloud: selection.disclosesToCloud)
            }
        }
        return items
    }

    private func buildAutomationContext() async -> String {
        await contextItems(conversationID: nil, consumer: "automation", purpose: "scheduled context refresh",
                           disclosedToCloud: false, recordsUsage: false)
            .map { "[\($0.title)]\n\($0.content)" }.joined(separator: "\n\n")
    }

    private func persistAutomationContextSnapshot() {
        let available = !automationContextText.isEmpty
        let content = """
        source: personal_data
        updated_at: \(automationContextUpdatedAt?.ISO8601Format() ?? "unknown")
        available: \(available)
        \(available ? automationContextText : "No authorized personal data source returned usable content.")
        """
        do {
            let url = Self.automationContextURL, dir = url.deletingLastPathComponent()
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: dir.path)
            try Data(content.utf8).write(to: url, options: .atomic)
            try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: url.path)
            automationContextError = nil
        } catch { automationContextError = error.localizedDescription }
    }

    static var automationContextURL: URL {
        MacAppEnvironment.shared.supportRoot.appendingPathComponent("DataSources", isDirectory: true).appendingPathComponent("personal-context.md")
    }

    private func contactSnapshot() async -> MacDataSourceSnapshot {
        let auth: MacDataAuthorization = Self.suppressesPersonalDataReadsForTests ? .notDetermined : mapContacts(CNContactStore.authorizationStatus(for: .contacts))
        var count: Int?
        if auth == .available, !Self.suppressesPersonalDataReadsForTests {
            count = await Task.detached(priority: .utility) {
                var total = 0
                do {
                    try CNContactStore().enumerateContacts(with: CNContactFetchRequest(keysToFetch: [CNContactIdentifierKey as CNKeyDescriptor])) { _, _ in total += 1 }
                    return total
                } catch { return nil }
            }.value
            if let count {
                registry.recordValidation(
                    sourceID: sourceID(for: .contacts), connectorID: "contacts.framework",
                    readerDescription: "CNContactStore.enumerateContacts",
                    schemaFields: ["identifier", "displayName", "organization", "email", "phone"],
                    redactedSample: #"{"displayName":"<redacted>","email":"<redacted>","phone":"<redacted>"}"#,
                    recordCount: count, maximumAgeMinutes: 60, observedAt: .now
                )
            } else {
                registry.recordValidationFailure(
                    sourceID: sourceID(for: .contacts), connectorID: "contacts.framework",
                    readerDescription: "CNContactStore.enumerateContacts", error: String(localized: "Contacts could not be read.")
                )
            }
        }
        return MacDataSourceSnapshot(
            kind: .contacts, title: String(localized: "Contacts"),
            subtitle: String(localized: "Names and contact details available to approved assistant actions"),
            symbol: "person.crop.circle", authorization: auth,
            value: count.map { String(format: String(localized: "%d contacts"), $0) },
            updatedAt: auth == .available ? .now : nil, isIncludedInChat: isIncluded(.contacts)
        )
    }

    private func calendarSnapshot() async -> MacDataSourceSnapshot {
        let auth: MacDataAuthorization = Self.suppressesPersonalDataReadsForTests ? .notDetermined : mapEvents(EKEventStore.authorizationStatus(for: .event))
        var count: Int?
        if auth == .available, !Self.suppressesPersonalDataReadsForTests {
            count = await Task.detached(priority: .utility) {
                let store = EKEventStore(), start = Date()
                let end = Calendar.current.date(byAdding: .day, value: 30, to: start) ?? start
                return store.events(matching: store.predicateForEvents(withStart: start, end: end, calendars: nil)).count
            }.value
            registry.recordValidation(
                sourceID: sourceID(for: .calendar), connectorID: "eventkit.events",
                readerDescription: "EKEventStore.events(next: 30 days)",
                schemaFields: ["identifier", "title", "startDate", "endDate", "location", "calendar"],
                redactedSample: #"{"title":"<redacted>","startDate":"ISO-8601","location":"<redacted>"}"#,
                recordCount: count ?? 0, maximumAgeMinutes: 15, observedAt: .now
            )
        }
        return MacDataSourceSnapshot(
            kind: .calendar, title: String(localized: "Calendar"),
            subtitle: String(localized: "Upcoming events in the next 30 days"),
            symbol: "calendar", authorization: auth,
            value: count.map { String(format: String(localized: "%d upcoming"), $0) },
            updatedAt: auth == .available ? .now : nil, isIncludedInChat: isIncluded(.calendar)
        )
    }

    private func reminderSnapshot() async -> MacDataSourceSnapshot {
        let auth: MacDataAuthorization = Self.suppressesPersonalDataReadsForTests ? .notDetermined : mapEvents(EKEventStore.authorizationStatus(for: .reminder))
        var count: Int?
        if auth == .available, !Self.suppressesPersonalDataReadsForTests {
            count = await Task.detached(priority: .utility) {
                let store = EKEventStore()
                return await withCheckedContinuation { cont in
                    store.fetchReminders(matching: store.predicateForIncompleteReminders(withDueDateStarting: nil, ending: nil, calendars: nil)) {
                        cont.resume(returning: $0?.count ?? 0)
                    }
                }
            }.value
            registry.recordValidation(
                sourceID: sourceID(for: .reminders), connectorID: "eventkit.reminders",
                readerDescription: "EKEventStore.fetchReminders(incomplete)",
                schemaFields: ["identifier", "title", "dueDate", "priority", "completed"],
                redactedSample: #"{"title":"<redacted>","dueDate":"ISO-8601","completed":false}"#,
                recordCount: count ?? 0, maximumAgeMinutes: 15, observedAt: .now
            )
        }
        return MacDataSourceSnapshot(
            kind: .reminders, title: String(localized: "Reminders"),
            subtitle: String(localized: "Incomplete reminders available to approved assistant actions"),
            symbol: "checklist", authorization: auth,
            value: count.map { String(format: String(localized: "%d incomplete"), $0) },
            updatedAt: auth == .available ? .now : nil, isIncludedInChat: isIncluded(.reminders)
        )
    }

    private func notificationSnapshot() async -> MacDataSourceSnapshot {
        let status = await UNUserNotificationCenter.current().notificationSettings().authorizationStatus
        let auth: MacDataAuthorization = switch status {
        case .authorized, .provisional, .ephemeral: .available
        case .notDetermined: .notDetermined
        case .denied: .denied
        @unknown default: .unavailable
        }
        if auth == .available {
            registry.recordValidation(
                sourceID: sourceID(for: .notifications), connectorID: "usernotifications.delivery",
                readerDescription: "UNUserNotificationCenter.notificationSettings",
                schemaFields: ["authorizationStatus", "alertSetting", "badgeSetting", "soundSetting"],
                redactedSample: #"{"authorizationStatus":"authorized"}"#,
                recordCount: 1, maximumAgeMinutes: 60, observedAt: .now, defaultPolicy: .blocked
            )
        }
        return MacDataSourceSnapshot(
            kind: .notifications, title: String(localized: "Notifications"),
            subtitle: String(localized: "Delivery for reminders, scheduled actions, and agent completion"),
            symbol: "bell", authorization: auth, value: auth == .available ? String(localized: "Enabled") : nil,
            updatedAt: .now, isIncludedInChat: false
        )
    }

    private func healthSnapshot() -> MacDataSourceSnapshot {
        if let snapshot = HealthSummarySync.latest() {
            registry.recordValidation(
                sourceID: sourceID(for: .health), connectorID: "icloud.health-summary",
                readerDescription: "HealthSummarySync.latest",
                schemaFields: ["activityDate", "steps", "distanceKilometers", "activeEnergyKilocalories", "exerciseMinutes", "heartRate"],
                redactedSample: #"{"activityDate":"YYYY-MM-DD","steps":0,"distanceKilometers":0.0}"#,
                recordCount: 1, maximumAgeMinutes: 1_440, observedAt: snapshot.generatedAt
            )
            return MacDataSourceSnapshot(
                kind: .health, title: String(localized: "Health"),
                subtitle: String(format: String(localized: "Synced aggregate from %@ for %@"),
                                 snapshot.sourceDevice, snapshot.activityDate.formatted(date: .abbreviated, time: .omitted)),
                symbol: "heart", authorization: .available,
                value: String(format: String(localized: "%@ steps · %@ kcal"),
                              Int(snapshot.steps).formatted(), Int(snapshot.activeEnergyKilocalories).formatted()),
                updatedAt: snapshot.generatedAt, isIncludedInChat: isIncluded(.health)
            )
        }
        return MacDataSourceSnapshot(
            kind: .health, title: String(localized: "Health"),
            subtitle: String(localized: "Health data is collected on iPhone and shown here only after sync"),
            symbol: "heart", authorization: .unavailable,
            value: String(localized: "iPhone sync not connected"), updatedAt: nil, isIncludedInChat: isIncluded(.health)
        )
    }

    private func contactContext() async -> String {
        guard !Self.suppressesPersonalDataReadsForTests else { return "" }
        return await Task.detached(priority: .utility) {
            var values: [String] = []
            let keys: [CNKeyDescriptor] = [
                CNContactGivenNameKey as CNKeyDescriptor, CNContactFamilyNameKey as CNKeyDescriptor,
                CNContactOrganizationNameKey as CNKeyDescriptor, CNContactEmailAddressesKey as CNKeyDescriptor,
                CNContactPhoneNumbersKey as CNKeyDescriptor,
            ]
            try? CNContactStore().enumerateContacts(with: CNContactFetchRequest(keysToFetch: keys)) { contact, stop in
                let name = [contact.givenName, contact.familyName].filter { !$0.isEmpty }.joined(separator: " ")
                var parts = [name.isEmpty ? contact.organizationName : name]
                if let email = contact.emailAddresses.first?.value as String? { parts.append(email) }
                if let phone = contact.phoneNumbers.first?.value.stringValue { parts.append(phone) }
                let line = parts.filter { !$0.isEmpty }.joined(separator: " · ")
                if !line.isEmpty { values.append(line) }
                if values.count >= 200 { stop.pointee = true }
            }
            return values.joined(separator: "\n")
        }.value
    }

    private func calendarContext() async -> String {
        guard !Self.suppressesPersonalDataReadsForTests else { return "" }
        return await Task.detached(priority: .utility) {
            let store = EKEventStore(), start = Date()
            let end = Calendar.current.date(byAdding: .day, value: 30, to: start) ?? start
            return store.events(matching: store.predicateForEvents(withStart: start, end: end, calendars: nil)).prefix(100).map {
                "\($0.startDate.formatted(date: .abbreviated, time: .shortened)) · \($0.title ?? "Untitled")\($0.location.map { " · \($0)" } ?? "")"
            }.joined(separator: "\n")
        }.value
    }

    private func reminderContext() async -> String {
        guard !Self.suppressesPersonalDataReadsForTests else { return "" }
        return await Task.detached(priority: .utility) {
            let store = EKEventStore()
            let reminders: [EKReminder] = await withCheckedContinuation { cont in
                store.fetchReminders(matching: store.predicateForIncompleteReminders(withDueDateStarting: nil, ending: nil, calendars: nil)) {
                    cont.resume(returning: $0 ?? [])
                }
            }
            return reminders.prefix(100).map { r in
                let due = r.dueDateComponents.flatMap { Calendar.current.date(from: $0) }
                    .map { " · due \($0.formatted(date: .abbreviated, time: .shortened))" } ?? ""
                return "\(r.title ?? "Untitled")\(due)"
            }.joined(separator: "\n")
        }.value
    }

    private func isEventAccessAvailable(_ type: EKEntityType) -> Bool {
        switch EKEventStore.authorizationStatus(for: type) { case .fullAccess, .authorized: true; default: false }
    }
    private static var suppressesPersonalDataReadsForTests: Bool {
        MacProcessRuntimePolicy.isRunningTests && !MacProcessRuntimePolicy.allowsSystemPermissionPrompts
    }
    private var isContactAccessAvailable: Bool {
        switch CNContactStore.authorizationStatus(for: .contacts) { case .authorized, .limited: true; default: false }
    }
    private func isIncluded(_ kind: MacDataSourceSnapshot.Kind) -> Bool {
        registry.isEnabled(sourceID: sourceID(for: kind), conversationID: nil)
    }
    private func sourceID(for kind: MacDataSourceSnapshot.Kind) -> String { MacDataSourceRegistry.platformSourceID(kind.rawValue) }

    private func mapContacts(_ status: CNAuthorizationStatus) -> MacDataAuthorization {
        switch status {
        case .authorized, .limited: .available
        case .notDetermined: .notDetermined
        case .denied: .denied
        case .restricted: .restricted
        @unknown default: .unavailable
        }
    }

    private func mapEvents(_ status: EKAuthorizationStatus) -> MacDataAuthorization {
        switch status {
        case .fullAccess, .authorized: .available
        case .writeOnly: .restricted
        case .notDetermined: .notDetermined
        case .denied: .denied
        case .restricted: .restricted
        @unknown default: .unavailable
        }
    }

    private static let placeholderSnapshots: [MacDataSourceSnapshot] = [
        .init(kind: .contacts, title: String(localized: "Contacts"), subtitle: String(localized: "Loading…"), symbol: "person.crop.circle", authorization: .unavailable, value: nil, updatedAt: nil, isIncludedInChat: false),
        .init(kind: .calendar, title: String(localized: "Calendar"), subtitle: String(localized: "Loading…"), symbol: "calendar", authorization: .unavailable, value: nil, updatedAt: nil, isIncludedInChat: false),
        .init(kind: .reminders, title: String(localized: "Reminders"), subtitle: String(localized: "Loading…"), symbol: "checklist", authorization: .unavailable, value: nil, updatedAt: nil, isIncludedInChat: false),
        .init(kind: .notifications, title: String(localized: "Notifications"), subtitle: String(localized: "Loading…"), symbol: "bell", authorization: .unavailable, value: nil, updatedAt: nil, isIncludedInChat: false),
        .init(kind: .health, title: String(localized: "Health"), subtitle: String(localized: "iPhone sync not connected"), symbol: "heart", authorization: .unavailable, value: nil, updatedAt: nil, isIncludedInChat: false),
    ]
}
