// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI
@preconcurrency import UserNotifications

private let notificationMetaDateFormatter: DateFormatter = {
    let formatter = DateFormatter()
    formatter.dateStyle = .medium
    formatter.timeStyle = .medium
    return formatter
}()

struct NotificationDetailView: View {
    @EnvironmentObject var container: ServiceContainer
    @Environment(\.dismiss) private var dismiss
    let dedupeKey: String
    let notificationId: String?
    let initialEntity: NotificationEntity?

    @State private var event: ProcessedEvent? = nil
    @State private var isLoading = true
    @State private var notificationScheduledAt: Date? = nil
    @State private var hasPendingNotification = false
    @State private var lastRemovedRequest: UNNotificationRequest? = nil
    @State private var lastMarkedEntityIDs: [String] = []
    @State private var showUndoBanner = false
    @State private var undoDismissTask: Task<Void, Never>? = nil
    @State private var canonicalCreatedAt: Date? = nil
    @State private var matchedEntity: NotificationEntity? = nil
    @State private var matchedRun: LocalJSONStorage.ScheduledActionRunRecord? = nil
    @State private var isProcessing = false

    init(dedupeKey: String, notificationId: String? = nil, initialEntity: NotificationEntity? = nil) {
        self.dedupeKey = dedupeKey
        self.notificationId = notificationId
        self.initialEntity = initialEntity
        let initialEvent = initialEntity.map { Self.processedEvent(from: $0, dedupeKey: dedupeKey) }
        _event = State(initialValue: initialEvent)
        _isLoading = State(initialValue: initialEvent == nil)
        _matchedEntity = State(initialValue: initialEntity)
        _canonicalCreatedAt = State(initialValue: initialEntity?.createdAt)
    }

    private func extractDoubleCurly(_ s: String) -> String? {
        let text = s.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let start = text.range(of: "{{")?.upperBound,
              let end = text.range(of: "}}", range: start..<text.endIndex)?.lowerBound,
              start <= end else { return nil }
        let inner = text[start..<end].trimmingCharacters(in: .whitespacesAndNewlines)
        return inner.isEmpty ? nil : String(inner)
    }

    private static func processedEvent(
        from entity: NotificationEntity,
        dedupeKey: String,
        tags: [String] = ["notification"],
        extraMetadata: [String: String] = [:],
        notesOverride: String? = nil
    ) -> ProcessedEvent {
        let source = EventSource(rawValue: entity.source ?? "") ?? .reminder
        let sourceType: ProcessedEvent.SourceType
        switch source {
        case .calendar: sourceType = .calendar
        case .reminder: sourceType = .reminder
        case .url: sourceType = .url
        case .health: sourceType = .health
        case .contact: sourceType = .manual
        }
        let title = entity.title ?? entity.body ?? L10n.notificationDetailTitle
        var metadata = extraMetadata
        metadata["createdAt"] = AppleJSONCodec.iso8601String(from: entity.createdAt)
        if let recordId = entity.recordId { metadata["recordId"] = recordId }
        return ProcessedEvent(
            id: entity.id, source: source, sourceType: sourceType,
            sourceId: entity.recordId ?? "notification", title: title,
            date: entity.createdAt, start: nil, due: nil, priority: 0.5,
            tags: tags, dedupeKey: entity.dedupeKey ?? dedupeKey,
            provenance: nil, metadata: metadata,
            notes: notesOverride ?? entity.body, hash: title.hashValue
        )
    }

    private var lookupKeys: [String] {
        var keys: [String] = []
        for candidate in [notificationId, dedupeKey, initialEntity?.id, initialEntity?.dedupeKey, initialEntity?.requestId] {
            guard let trimmed = candidate?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty, !keys.contains(trimmed) else { continue }
            keys.append(trimmed)
        }
        return keys
    }

    var body: some View {
        Group {
            if isLoading {
                VStack(spacing: 12) {
                    ProgressView().progressViewStyle(CircularProgressViewStyle(tint: Color.accentColor)).scaleEffect(1.1)
                    Text(L10n.notificationLoading).font(.subheadline).foregroundColor(.secondary)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .center)
                .background(DesignTokens.backgroundColor)
            } else if let ev = event {
                ScrollView {
                    VStack(alignment: .leading, spacing: 20) {
                        headerCard(ev)
                        timelineCard(ev)
                        pendingStatusCard

                        if let prov = ev.provenance, let explain = prov["explain"]?.stringValue {
                            InfoCard(icon: "lightbulb.fill", iconColor: .yellow, title: L10n.notificationAIExplainTitle, content: extractDoubleCurly(explain) ?? explain)
                        }
                        if let notes = ev.notes, !notes.isEmpty {
                            InfoCard(icon: "note.text", iconColor: .purple, title: L10n.notificationNotesTitle, content: notes)
                        }
                        if let url = ev.metadata["url"], let u = URL(string: url) {
                            linkCard(url: u)
                        }
                        if !ev.metadata.isEmpty {
                            metadataCard(ev.metadata)
                        }

                        notificationRecordCard
                        linkedRunCard
                    }
                    .padding(16)
                    .frame(maxWidth: 720)
                    .frame(maxWidth: .infinity)
                }
                .background(DesignTokens.backgroundColor)
            } else {
                VStack(alignment: .leading, spacing: DesignTokens.spacing_md) {
                    NolaInlineEmptyState(icon: "doc.text.fill", title: L10n.notificationContentUnavailable, message: L10n.notificationContentRemoved, tint: .secondary)
                    if matchedEntity != nil || matchedRun != nil {
                        VStack(alignment: .leading, spacing: 12) {
                            notificationRecordCard
                            linkedRunCard
                        }
                        .padding(.top, 8)
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                .padding()
                .background(DesignTokens.backgroundColor)
            }
        }
        .navigationTitle(L10n.notificationDetailTitle)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .onAppear { markViewedNotificationRead() }
        .onDisappear { undoDismissTask?.cancel(); undoDismissTask = nil }
        .overlay(alignment: .bottom) { undoBannerOverlay }
        .task {
            await loadEvent()
            await loadDiagnosticContext()
        }
    }

    private func headerCard(_ ev: ProcessedEvent) -> some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(alignment: .top, spacing: 12) {
                ZStack {
                    RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous).fill(sourceColor.opacity(0.13)).frame(width: 44, height: 44)
                    Image(systemName: sourceIcon).font(.system(size: 18, weight: .semibold)).foregroundStyle(sourceColor)
                }
                VStack(alignment: .leading, spacing: 4) {
                    Text(sourceLabel).font(.subheadline.weight(.semibold)).foregroundStyle(sourceColor)
                    if let date = ev.date {
                        HStack(spacing: 4) {
                            Image(systemName: "clock").font(.caption2)
                            Text(date.formatted(date: .abbreviated, time: .shortened)).font(.caption)
                        }
                        .foregroundStyle(.secondary)
                    }
                }
                Spacer()
            }
            Text(ev.title).font(.title2.weight(.bold)).foregroundStyle(.primary).fixedSize(horizontal: false, vertical: true)
        }
        .notificationCard(fill: DesignTokens.surfaceColor, padding: 18)
        .accessibilityElement(children: .combine)
    }

    private func timelineCard(_ ev: ProcessedEvent) -> some View {
        VStack(alignment: .leading, spacing: 16) {
            if let taskTypeRaw = ev.metadata["taskType"] ?? ev.provenance?["taskType"]?.stringValue {
                HStack(spacing: 8) {
                    Image(systemName: taskTypeIcon(taskTypeRaw)).font(.caption).foregroundColor(sourceColor)
                    Text(friendlyTaskType(taskTypeRaw)).font(.subheadline).fontWeight(.semibold).foregroundColor(.primary)
                }
                .padding(.horizontal, 14).padding(.vertical, 8)
                .background(Capsule().fill(sourceColor.opacity(0.12)))
            }
            VStack(spacing: 12) {
                if let dt = canonicalCreatedAt ?? (ev.metadata["createdAt"].flatMap(AppleJSONCodec.parseISO8601Date)) {
                    TimelineRow(icon: "clock.arrow.circlepath", title: L10n.timelineAddedTime, time: dt, color: DesignTokens.infoColor)
                }
                if let sched = notificationScheduledAt {
                    TimelineRow(icon: "bell.badge", title: L10n.timelineScheduledNotification, time: sched, color: DesignTokens.warningColor)
                }
            }
        }
        .notificationCard()
    }

    @ViewBuilder
    private var pendingStatusCard: some View {
        if hasPendingNotification {
            VStack(alignment: .leading, spacing: 14) {
                HStack(spacing: 10) {
                    Image(systemName: "bell.badge.fill").font(.system(size: 16, weight: .semibold)).foregroundStyle(DesignTokens.warningColor)
                    Text(L10n.notificationPendingTitle).font(.headline)
                    Spacer()
                }
                Text(L10n.notificationScheduledNotice).font(.subheadline).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                Button {
                    guard !isProcessing else { return }
                    isProcessing = true
                    Task {
                        await performMarkAsProcessedWithUndoSupport()
                        await MainActor.run { isProcessing = false }
                    }
                } label: {
                    HStack(spacing: 8) {
                        if isProcessing {
                            ProgressView().tint(DesignTokens.choiceSelectedForegroundColor)
                        } else {
                            Image(systemName: "checkmark").font(.system(size: 14, weight: .bold))
                        }
                        Text(L10n.notificationMarkHandled).fontWeight(.semibold)
                    }
                    .frame(maxWidth: .infinity)
                }
                .buttonStyle(NolaPrimaryButtonStyle())
                .disabled(isProcessing)
            }
            .notificationCard(fill: DesignTokens.warningColor.opacity(0.08), border: DesignTokens.warningColor.opacity(0.22))
        } else {
            HStack(spacing: 12) {
                Image(systemName: "checkmark.circle.fill").font(.title3).foregroundStyle(DesignTokens.successColor)
                Text(L10n.notificationCompleteItem).font(.subheadline.weight(.semibold))
                Spacer()
            }
            .notificationCard(fill: DesignTokens.successColor.opacity(0.08), border: DesignTokens.successColor.opacity(0.22))
            .accessibilityElement(children: .combine)
        }
    }

    private func linkCard(url: URL) -> some View {
        Button { UIApplication.shared.open(url) } label: {
            HStack(spacing: 12) {
                ZStack {
                    RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous).fill(DesignTokens.infoColor.opacity(0.12)).frame(width: 40, height: 40)
                    Image(systemName: "link").font(.system(size: 16, weight: .semibold)).foregroundStyle(DesignTokens.infoColor)
                }
                VStack(alignment: .leading, spacing: 2) {
                    Text(L10n.notificationOpenRaw).font(.subheadline).fontWeight(.semibold).foregroundColor(.primary)
                    Text(L10n.notificationViewInBrowser).font(.caption).foregroundColor(.secondary)
                }
                Spacer()
                Image(systemName: "arrow.up.right").font(.subheadline.weight(.semibold)).foregroundStyle(.secondary)
            }
            .notificationCard()
        }
        .buttonStyle(PlainButtonStyle())
    }

    private func metadataCard(_ metadata: [String: String]) -> some View {
        let sorted = metadata.sorted(by: { $0.key < $1.key })
        return DisclosureGroup {
            VStack(spacing: 10) {
                ForEach(sorted, id: \.key) { pair in
                    HStack(alignment: .top, spacing: 12) {
                        Text(pair.key).font(.caption).fontWeight(.semibold).foregroundColor(.secondary).frame(width: 100, alignment: .leading)
                        Text(pair.value).font(.caption).foregroundColor(.primary).multilineTextAlignment(.leading)
                        Spacer()
                    }
                    .padding(.vertical, 6)
                    if pair.key != sorted.last?.key { Divider() }
                }
            }
            .padding(.top, 8)
        } label: {
            HStack(spacing: 8) {
                Image(systemName: "info.circle.fill").foregroundColor(DesignTokens.infoColor)
                Text(L10n.notificationDetails).font(.subheadline).fontWeight(.semibold)
            }
        }
        .disclosureGroupStyle(NolaRowDisclosureStyle())
        .notificationCard()
    }

    @ViewBuilder
    private var undoBannerOverlay: some View {
        if showUndoBanner {
            VStack(spacing: 0) {
                Spacer()
                HStack(spacing: 12) {
                    Image(systemName: "checkmark.circle.fill").font(.system(size: 24)).foregroundStyle(DesignTokens.onActionColor)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(L10n.notificationMarkedHandled).font(.subheadline).fontWeight(.semibold).foregroundStyle(DesignTokens.onActionColor)
                        Text(L10n.notificationCancelled).font(.caption).foregroundStyle(DesignTokens.onActionColor.opacity(0.9))
                    }
                    Spacer()
                    Button { undoMarkAsProcessed() } label: {
                        HStack(spacing: 6) {
                            Image(systemName: "arrow.uturn.backward.circle.fill").font(.system(size: 14))
                            Text(L10n.notificationUndo).fontWeight(.semibold)
                        }
                        .padding(.horizontal, 16).padding(.vertical, 8)
                        .background(DesignTokens.onActionColor.opacity(0.2), in: Capsule())
                        .foregroundStyle(DesignTokens.onActionColor)
                    }
                }
                .padding(16)
                .background(
                    RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                        .fill(LinearGradient(gradient: Gradient(colors: [DesignTokens.successColor, DesignTokens.successColor.opacity(0.9)]), startPoint: .topLeading, endPoint: .bottomTrailing))
                        .shadow(color: Color.black.opacity(0.2), radius: 12, x: 0, y: 4)
                )
                .padding(.horizontal, 16).padding(.bottom, 20)
                .transition(.move(edge: .bottom).combined(with: .opacity))
            }
            .animation(.spring(response: 0.4, dampingFraction: 0.8), value: showUndoBanner)
        }
    }

    @ViewBuilder
    private var notificationRecordCard: some View {
        if let entity = matchedEntity {
            VStack(alignment: .leading, spacing: 10) {
                Text(NSLocalizedString("notification.detail.record.title", value: "通知记录", comment: "Notification record title")).font(.subheadline).fontWeight(.semibold)
                detailRow(NSLocalizedString("notification.detail.field.status", value: "状态", comment: "Notification detail status"), Self.localizedNotificationStatus(entity.status.rawValue))
                detailRow(NSLocalizedString("notification.detail.field.read", value: "已读", comment: "Notification detail read"), entity.isRead ? NSLocalizedString("common.yes.zh", value: "是", comment: "Yes in Chinese") : NSLocalizedString("common.no.zh", value: "否", comment: "No in Chinese"))
                detailRow(NSLocalizedString("notification.detail.field.source", value: "来源", comment: "Notification detail source"), Self.localizedNotificationSource(entity.source))
                detailRow(NSLocalizedString("notification.detail.field.created_at", value: "创建时间", comment: "Notification detail created at"), notificationMetaDateFormatter.string(from: entity.createdAt))
                if let sentAt = entity.sentAt { detailRow(NSLocalizedString("notification.detail.field.sent_at", value: "发送时间", comment: "Notification detail sent at"), notificationMetaDateFormatter.string(from: sentAt)) }
                if let deliveredAt = entity.deliveredAt { detailRow(NSLocalizedString("notification.detail.field.delivered_at", value: "送达时间", comment: "Notification detail delivered at"), notificationMetaDateFormatter.string(from: deliveredAt)) }
                if entity.attempts > 0 { detailRow(NSLocalizedString("notification.detail.field.retry_count", value: "重试次数", comment: "Notification detail retry count"), "\(entity.attempts)") }
                if let userAction = entity.userAction, !userAction.isEmpty { detailRow(NSLocalizedString("notification.detail.field.user_action", value: "用户操作", comment: "Notification detail user action"), userAction) }
                if let dedupe = entity.dedupeKey, !dedupe.isEmpty { detailRow(NSLocalizedString("notification.detail.field.dedupe_key", value: "去重键", comment: "Notification detail dedupe key"), dedupe) }
                if !entity.requestId.isEmpty { detailRow(NSLocalizedString("notification.detail.field.request_id", value: "请求ID", comment: "Notification detail request id"), entity.requestId) }
            }
            .notificationCard()
        }
    }

    @ViewBuilder
    private var linkedRunCard: some View {
        if let run = matchedRun {
            VStack(alignment: .leading, spacing: 10) {
                Text(NSLocalizedString("notification.detail.run.title", value: "关联执行记录", comment: "Linked run title")).font(.subheadline).fontWeight(.semibold)
                detailRow(NSLocalizedString("notification.detail.run.field.result", value: "结果", comment: "Run result field"), Self.localizedNotificationStatus(run.status.rawValue))
                if let actionName = run.actionName, !actionName.isEmpty { detailRow(NSLocalizedString("notification.detail.run.field.action", value: "动作", comment: "Run action field"), actionName) }
                if let reason = run.reason, !reason.isEmpty { detailRow(NSLocalizedString("notification.detail.run.field.reason", value: "原因码", comment: "Run reason field"), reason) }
                if let failureReason = run.failureReason, !failureReason.isEmpty { detailRow(NSLocalizedString("notification.detail.run.field.failure_reason", value: "失败原因", comment: "Run failure reason field"), failureReason) }
                if let err = run.errorMessage, !err.isEmpty { detailRow(NSLocalizedString("notification.detail.run.field.error", value: "错误", comment: "Run error field"), err) }
                if let details = run.details, !details.isEmpty { detailRow(NSLocalizedString("notification.detail.run.field.details", value: "执行细节", comment: "Run details field"), details) }
                if let count = run.eventsCount { detailRow(NSLocalizedString("notification.detail.run.field.events_count", value: "事件数", comment: "Run events count field"), "\(count)") }
                detailRow(NSLocalizedString("notification.detail.run.field.started_at", value: "开始", comment: "Run started at field"), notificationMetaDateFormatter.string(from: run.startedAt))
                detailRow(NSLocalizedString("notification.detail.run.field.finished_at", value: "结束", comment: "Run finished at field"), notificationMetaDateFormatter.string(from: run.finishedAt))
            }
            .notificationCard()
        }
    }

    private func detailRow(_ key: String, _ value: String) -> some View {
        HStack(alignment: .top, spacing: 10) {
            Text(key).font(.caption).foregroundColor(.secondary).frame(width: 72, alignment: .leading)
            Text(value).font(.caption).foregroundColor(.primary).textSelection(.enabled)
            Spacer(minLength: 0)
        }
    }

    private func findNotificationEntity(in store: NotificationStore) -> NotificationEntity? {
        if let notificationId, let byId = try? store.findById(notificationId) { return byId }
        if let byId = try? store.findById(dedupeKey) { return byId }
        return (try? store.findByDedupeKey(dedupeKey))?.sorted(by: { $0.createdAt > $1.createdAt }).first
    }

    private func finishLoadingEvent(_ found: ProcessedEvent) async {
        await MainActor.run { event = found; isLoading = false }
        await loadCanonicalCreatedAt()
        await lookupPendingNotification()
    }

    private func loadEvent() async {
        let keys = lookupKeys
        if !container.recentProcessedEvents.isEmpty,
           let found = keys.lazy.compactMap({ RustInterop.findProcessedEventInList(processed: container.recentProcessedEvents, key: $0) }).first {
            await finishLoadingEvent(found)
            return
        }

        let unifiedStore = await MainActor.run { container.unifiedStorage as? FileBasedUnifiedStorage }
        if let unifiedStore {
            let all = (try? await unifiedStore.fetchProcessedEventsAsync(limit: nil)) ?? []
            let found = all.first(where: { ev in keys.contains(where: { ev.dedupeKey == $0 || ev.id == $0 }) })
                ?? all.first(where: { ev in keys.contains(where: { ev.dedupeKey.contains($0) || $0.contains(ev.dedupeKey) }) })
                ?? all.first(where: { ev in keys.contains(ev.sourceId) })
            if let found {
                await finishLoadingEvent(found)
                return
            }
        }

        if let sourcesSnapshot = await MainActor.run(body: { container.urlFetcher?.sources }), let unifiedStore {
            for source in sourcesSnapshot {
                let entries = URLHistoryStore.shared.load(sourceID: source.id.uuidString)
                if let eid = entries.first(where: { entry in keys.contains(where: { entry.dedupeKey == $0 || entry.eventId == $0 }) })?.eventId,
                   let ev = try? await unifiedStore.findProcessedEventAsync(byId: eid) {
                    await MainActor.run { event = ev; isLoading = false }
                    return
                }
            }
        }

        if let store = container.notificationStore, let e = findNotificationEntity(in: store) {
            var extraMetadata: [String: String] = [:]
            var notesOverride: String? = e.body
            if let rid = e.recordId, let journal = try? container.localJSONStorage?.getJournal(id: rid) {
                notesOverride = journal.content
                extraMetadata["journalTitle"] = journal.title
            }
            let ev = Self.processedEvent(from: e, dedupeKey: dedupeKey, tags: ["apns"], extraMetadata: extraMetadata, notesOverride: notesOverride)
            await finishLoadingEvent(ev)
            return
        }

        await MainActor.run { isLoading = false }
        await lookupPendingNotification()
    }

    private func markViewedNotificationRead() {
        do {
            _ = try container.notificationManager?.markMatchingAsRead(key: notificationId ?? dedupeKey)
        } catch {
            container.logger.log(.error, "NotificationDetailView", "Failed to mark viewed notification as read", metadata: ["error": error.localizedDescription])
        }
    }

    private func loadDiagnosticContext() async {
        let entity = container.notificationStore.flatMap { findNotificationEntity(in: $0) }
        var run: LocalJSONStorage.ScheduledActionRunRecord? = nil
        if let storage = container.localJSONStorage {
            let allRuns = (try? storage.getScheduledActionRuns(limit: 500)) ?? []
            let key = entity?.dedupeKey ?? dedupeKey
            run = allRuns.first(where: { ($0.dedupeKey ?? "") == key })
            if run == nil, let sourceId = event?.sourceId, !sourceId.isEmpty {
                run = (try? storage.getScheduledActionRuns(limit: 1, actionId: sourceId))?.first
            }
        }
        await MainActor.run {
            matchedEntity = entity
            matchedRun = run
        }
    }

    private func pendingNotificationRequest() async -> UNNotificationRequest? {
        let keys = lookupKeys
        return await withCheckedContinuation { cont in
            UNUserNotificationCenter.current().getPendingNotificationRequests { reqs in
                let match = reqs.first { req in
                    keys.contains(req.identifier) || keys.contains((req.content.userInfo["dedupeKey"] as? String) ?? "")
                }
                cont.resume(returning: match)
            }
        }
    }

    private func lookupPendingNotification() async {
        let req = await pendingNotificationRequest()
        await MainActor.run {
            hasPendingNotification = req != nil
            if let cal = req?.trigger as? UNCalendarNotificationTrigger {
                notificationScheduledAt = cal.nextTriggerDate()
            } else if let timeTrig = req?.trigger as? UNTimeIntervalNotificationTrigger {
                notificationScheduledAt = timeTrig.nextTriggerDate()
            } else {
                notificationScheduledAt = nil
            }
        }
    }

    private var sourceLabel: String {
        switch event?.sourceType {
        case .calendar: return NSLocalizedString("notification.detail.source.calendar", value: "Calendar", comment: "Calendar source label")
        case .reminder: return NSLocalizedString("autogen.NotificationDetailView.81944e48", comment: "AUTOGEN: Reminder")
        case .health: return NSLocalizedString("autogen.NotificationDetailView.28ff5ffe", comment: "AUTOGEN: Health")
        case .url: return NSLocalizedString("autogen.NotificationDetailView.640e8fc4", comment: "AUTOGEN: Scheduled URL action")
        case .manual: return NSLocalizedString("autogen.NotificationDetailView.2a4a4de8", comment: "AUTOGEN: Manual")
        default: return NSLocalizedString("autogen.NotificationDetailView.1a26edf9", comment: "AUTOGEN: Other")
        }
    }

    private var sourceIcon: String {
        switch event?.sourceType {
        case .calendar: return "calendar.circle.fill"
        case .reminder: return "checkmark.circle.fill"
        case .health: return "heart.circle.fill"
        case .url: return "link.circle.fill"
        case .manual: return "pencil.circle.fill"
        default: return "doc.circle.fill"
        }
    }

    private var sourceColor: Color {
        switch event?.sourceType {
        case .calendar: return .orange
        case .reminder: return .green
        case .health: return .red
        case .url: return .blue
        case .manual: return .gray
        default: return .gray
        }
    }

    private func friendlyTaskType(_ raw: String) -> String {
        switch raw.lowercased() {
        case "birthday": return NSLocalizedString("autogen.NotificationDetailView.25999591", comment: "AUTOGEN: Birthday reminder")
        case "reminder": return NSLocalizedString("autogen.NotificationDetailView.81944e48", comment: "AUTOGEN: Reminder")
        case "debt": return NSLocalizedString("autogen.NotificationDetailView.b6f9b4bd", comment: "AUTOGEN: Debt")
        case "custom": return NSLocalizedString("autogen.NotificationDetailView.ec7b537e", comment: "AUTOGEN: Custom task")
        default: return raw.capitalized
        }
    }

    private func taskTypeIcon(_ raw: String) -> String {
        switch raw.lowercased() {
        case "birthday": return "gift.fill"
        case "reminder": return "bell.fill"
        case "debt": return "dollarsign.circle.fill"
        case "custom": return "star.fill"
        default: return "tag.fill"
        }
    }

    private func loadCanonicalCreatedAt() async {
        guard let store = container.notificationStore else { return }
        if let entity = findNotificationEntity(in: store) {
            await MainActor.run { canonicalCreatedAt = entity.createdAt }
        }
    }

    private static func localizedNotificationStatus(_ raw: String) -> String {
        switch raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "delivered", "sent": return NSLocalizedString("activity.status.completed", value: "Completed", comment: "Notification delivered")
        case "pending", "queued", "scheduled": return NSLocalizedString("activity.status.queued", value: "Queued", comment: "Notification queued")
        case "running": return NSLocalizedString("activity.status.running", value: "Running", comment: "Running")
        case "failed", "error": return NSLocalizedString("activity.status.failed", value: "Failed", comment: "Failed")
        case "cancelled", "canceled": return NSLocalizedString("activity.status.cancelled", value: "Cancelled", comment: "Cancelled")
        default: return NSLocalizedString(raw, value: raw, comment: "Status")
        }
    }

    private static func localizedNotificationSource(_ raw: String?) -> String {
        switch raw?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "calendar": return NSLocalizedString("notifications.source.calendar", value: "Calendar", comment: "Calendar")
        case "reminder": return NSLocalizedString("notifications.source.reminder", value: "Reminder", comment: "Reminder")
        case "url", "web": return NSLocalizedString("notifications.source.web", value: "Web", comment: "Web")
        case "health": return NSLocalizedString("notifications.source.health", value: "Health", comment: "Health")
        case "contact": return NSLocalizedString("notifications.source.contact", value: "Contacts", comment: "Contacts")
        case "agent", "assistant": return NSLocalizedString("activity.agent", value: "Agent", comment: "Agent")
        case "automation", "scheduled", "plan": return NSLocalizedString("activity.plan", value: "Scheduled", comment: "Scheduled")
        case "chat", "conversation": return NSLocalizedString("tab.chat", value: "Chat", comment: "Chat")
        case "system", "", nil: return NSLocalizedString("notifications.source.system", value: "System", comment: "System")
        default:
            let s = raw ?? "-"
            return NSLocalizedString(s, value: s, comment: "Source")
        }
    }

    private func performMarkAsProcessedWithUndoSupport() async {
        let capturedRequest = await pendingNotificationRequest()
        await MainActor.run { lastRemovedRequest = capturedRequest }
        UNUserNotificationCenter.current().removePendingNotificationRequests(withIdentifiers: lookupKeys)
        await MainActor.run { container.notificationService.cancelNotification(withKey: dedupeKey) }

        var markedIds: [String] = []
        if let store = container.notificationStore {
            do {
                let matches: [NotificationEntity]
                if let notificationId, let exact = try store.findById(notificationId) { matches = [exact] }
                else if let exact = try store.findById(dedupeKey) { matches = [exact] }
                else { matches = try store.findByDedupeKey(dedupeKey) }
                for e in matches {
                    try store.markSent(id: e.id)
                    markedIds.append(e.id)
                }
            } catch {
                container.logger.log(.error, "NotificationDetailView", "Failed to mark persisted notifications as sent", metadata: ["error": error.localizedDescription])
            }
        }

        await MainActor.run {
            hasPendingNotification = false
            notificationScheduledAt = nil
            lastMarkedEntityIDs = markedIds
            showUndoBanner = true
            undoDismissTask?.cancel()
            undoDismissTask = Task { @MainActor in
                try? await Task.sleep(for: .seconds(4))
                guard !Task.isCancelled, showUndoBanner else { return }
                showUndoBanner = false
                dismiss()
            }
        }

        NotificationCenter.default.post(name: NSNotification.Name("com.nola.processedEvents.removed"), object: nil, userInfo: ["dedupeKey": dedupeKey])
        AppEventBus.postNotificationsUpdated()
    }

    private func undoMarkAsProcessed() {
        undoDismissTask?.cancel()
        undoDismissTask = nil
        Task { @MainActor in
            if let req = lastRemovedRequest {
                do { try await UNUserNotificationCenter.current().add(req) }
                catch { container.logger.log(.error, "NotificationDetailView", "Failed to re-add notification request", metadata: ["error": error.localizedDescription]) }
            }
            if let store = container.notificationStore {
                for id in lastMarkedEntityIDs {
                    do { try store.markPending(id: id) }
                    catch { container.logger.log(.error, "NotificationDetailView", "Failed to revert persisted notification", metadata: ["error": error.localizedDescription]) }
                }
            }
            AppEventBus.postNotificationsUpdated()
            hasPendingNotification = true
            showUndoBanner = false
            lastRemovedRequest = nil
            lastMarkedEntityIDs = []
        }
    }
}

private extension View {
    func notificationCard(
        fill: Color = DesignTokens.cardBackgroundColor,
        border: Color = Color.primary.opacity(0.08),
        padding: CGFloat = 16
    ) -> some View {
        let shape = RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
        return self
            .padding(padding)
            .background(shape.fill(fill))
            .overlay(shape.strokeBorder(border, lineWidth: 1))
    }
}

private extension JSONValue {
    var stringValue: String? {
        switch self {
        case .string(let s): return s
        case .number(let n): return String(n)
        case .bool(let b): return b ? "true" : "false"
        default: return nil
        }
    }
}

struct TimelineRow: View {
    let icon: String
    let title: String
    let time: Date
    let color: Color

    var body: some View {
        HStack(spacing: 12) {
            ZStack {
                Circle().fill(color.opacity(0.15)).frame(width: 36, height: 36)
                Image(systemName: icon).font(.system(size: 14)).foregroundColor(color)
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(.caption).foregroundColor(.secondary)
                Text(time.formatted(date: .abbreviated, time: .shortened)).font(.subheadline).fontWeight(.medium).foregroundColor(.primary)
            }
            Spacer()
        }
    }
}

struct InfoCard: View {
    let icon: String
    let iconColor: Color
    let title: String
    let content: String

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 10) {
                ZStack {
                    Circle().fill(iconColor.opacity(0.15)).frame(width: 32, height: 32)
                    Image(systemName: icon).font(.system(size: 14)).foregroundColor(iconColor)
                }
                Text(title).font(.subheadline).fontWeight(.semibold).foregroundColor(.primary)
                Spacer()
            }
            Text(content).font(.body).foregroundColor(.secondary).lineSpacing(6).fixedSize(horizontal: false, vertical: true)
        }
        .notificationCard()
    }
}
