// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Implements URLFetcherService logic in the iOS service layer.
// - Interfaces:
//   - URLDataFormat
//   - URLDataSource
//   - URLFetcherService
//   - URLDataResponse
//   - JSONEvent
//   - JSONEventMetadata
//   - ValidationResult
//   - URLFetcherError
// - APIs:
//   - none
//
//
//  URLFetcherService.swift
//  Nola
//
//  Service for fetching and parsing events from remote URLs.
//

import Foundation
import Combine

/// Supported URL data formats
public enum URLDataFormat: String, Codable {
    case json, icalendar, rss, html, search
    case dataSource = "data_source"
    case webhook
}

public enum URLDataSourceAccessPolicy: String, CaseIterable, Codable, Hashable, Identifiable {
    case defaultEnabled, conversationOptIn, askWhenRelevant, blocked
    public var id: String { rawValue }
    public var displayName: String {
        switch self {
        case .defaultEnabled: return NSLocalizedString("data_source.policy.default_enabled", value: "Every conversation", comment: "Data source access policy")
        case .conversationOptIn: return NSLocalizedString("data_source.policy.conversation_opt_in", value: "Per conversation", comment: "Data source access policy")
        case .askWhenRelevant: return NSLocalizedString("data_source.policy.ask_when_relevant", value: "Ask when relevant", comment: "Data source access policy")
        case .blocked: return NSLocalizedString("data_source.policy.blocked", value: "Blocked", comment: "Data source access policy")
        }
    }
}

public enum URLDataSourceValidationState: String, Codable, Hashable { case verified, verifiedEmpty, failed }
public enum URLDataSourceReadMethod: String, Codable, Hashable { case httpGet, localFileRead, directoryList, platformAPI, databaseQuery, mcpTool, hostTool, custom }

public struct URLDataSourceReadRecipe: Codable, Hashable {
    public var method: URLDataSourceReadMethod
    public var operationID: String
    public var configurationKeys: [String]
    public var outputSchemaJSON: String
    public var isUsable: Bool {
        guard !operationID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              Set(configurationKeys).count == configurationKeys.count,
              !configurationKeys.contains(where: { $0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }),
              let data = outputSchemaJSON.data(using: .utf8),
              let schema = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              schema["type"] as? String != nil else { return false }
        return true
    }
}

public struct URLDataSourceValidationContract: Codable, Hashable {
    public var sourceID: UUID
    public var connectorID: String
    public var connectorVersion: Int
    public var readerDescription: String
    public var readRecipe: URLDataSourceReadRecipe? = nil
    public var schemaFields: [String]
    public var redactedSample: String
    public var recordCount: Int
    public var maximumAgeMinutes: Int
    public var validationState: URLDataSourceValidationState
    public var validatedAt: Date
    public var observedAt: Date?
    public var isUsable: Bool { readRecipe?.isUsable == true && coreUsable }

    public mutating func configureReadRecipe(method: URLDataSourceReadMethod, operationID: String, configurationKeys: [String]) {
        let properties = Dictionary(uniqueKeysWithValues: schemaFields.sorted().map { ($0, ["type": "string"]) })
        let schema: [String: Any] = ["type": "array", "items": ["type": "object", "properties": properties]]
        let schemaData = try? JSONSerialization.data(withJSONObject: schema, options: [.sortedKeys])
        readRecipe = URLDataSourceReadRecipe(
            method: method, operationID: operationID, configurationKeys: configurationKeys,
            outputSchemaJSON: schemaData.flatMap { String(data: $0, encoding: .utf8) } ?? "{\"type\":\"array\",\"items\":{\"type\":\"object\"}}"
        )
    }
}

public struct URLDataSourceUsageRecord: Identifiable, Codable, Hashable {
    public var id: UUID
    public var sourceID: UUID
    public var sourceTitle: String
    public var consumer: String
    public var purpose: String
    public var conversationID: UUID?
    public var usedAt: Date
    public var disclosedToCloud: Bool?
    public init(id: UUID = UUID(), sourceID: UUID, sourceTitle: String, consumer: String, purpose: String, conversationID: UUID?, usedAt: Date = Date(), disclosedToCloud: Bool?) {
        self.id = id; self.sourceID = sourceID; self.sourceTitle = sourceTitle; self.consumer = consumer
        self.purpose = purpose; self.conversationID = conversationID; self.usedAt = usedAt; self.disclosedToCloud = disclosedToCloud
    }
}

/// URL data source configuration
public struct URLDataSource: Identifiable, Codable, Hashable {
    public let id: UUID
    public var url: String
    public var format: URLDataFormat
    public var kind: DataSourceKind
    public var name: String
    public var enabled: Bool
    public var lastFetchDate: Date?
    public var lastError: String?
    public var consecutiveFailures: Int = 0
    public var isRefreshing: Bool = false

    nonisolated public struct HistoryEntry: Codable, Hashable, Identifiable, Sendable {
        public let id: UUID
        public let timestamp: Date
        public let dedupeKey: String
        public let title: String
        public let details: String?
        public let eventId: String?
        public let priority: Double?
        public let tokensUsed: Int?
        public let processingDuration: Double?
        public let modelUsed: String?
        public let rawResponse: String?

        public init(id: UUID = UUID(), timestamp: Date = Date(), dedupeKey: String, title: String, details: String? = nil,
                    eventId: String? = nil, priority: Double? = nil, tokensUsed: Int? = nil,
                    processingDuration: Double? = nil, modelUsed: String? = nil, rawResponse: String? = nil) {
            self.id = id; self.timestamp = timestamp; self.dedupeKey = dedupeKey; self.title = title; self.details = details
            self.eventId = eventId; self.priority = priority; self.tokensUsed = tokensUsed
            self.processingDuration = processingDuration; self.modelUsed = modelUsed; self.rawResponse = rawResponse
        }
    }

    public var history: [HistoryEntry]
    public var sourceDescription: String?
    public var securityBookmarkData: Data?
    public var preferredModel: String?
    public var userPrompt: String?
    public var promptTemplateID: UUID?
    public var scheduledTimeISO: String?
    public var scheduleFrequency: String?
    public var scheduledWeekday: Int?
    public var scheduledDate: Date?
    public var scheduleCron: String?
    public var notifyChannelId: String?
    public var updatedAt: Date
    public var accessPolicy: URLDataSourceAccessPolicy
    public var validationContract: URLDataSourceValidationContract?
    public var accessOwnerID: String?
    public var accessRevision: UInt64
    public var accessGrants: [AgentCoreResourceGrant]
    nonisolated static let imapService = "com.nola.datasource.imap"
    var imapCredentialVersion: UUID?
    var imapAccount: String { imapCredentialVersion.map { "\(id.uuidString).\($0.uuidString)" } ?? id.uuidString }
    func matchesIMAPLogin(server: String, username: String?) -> Bool {
        kind == .imap && url == server.trimmingCharacters(in: .whitespacesAndNewlines) && imapUsername == username?.trimmingCharacters(in: .whitespacesAndNewlines)
    }
    public var imapUsername: String?
    public var imapMailbox: String?
    public var canonicalRevision: Int64? = nil

    private enum CodingKeys: String, CodingKey {
        case id, url, format, kind, name, enabled, lastFetchDate, lastError, consecutiveFailures, isRefreshing, history
        case sourceDescription, securityBookmarkData, preferredModel, userPrompt, promptTemplateID
        case scheduledTimeISO, scheduleFrequency, scheduledWeekday, scheduledDate, scheduleCron, cron
        case notifyChannelId, notifyChannelIdSnake = "notify_channel_id", updatedAt
        case accessPolicy, validationContract, accessOwnerID, accessRevision, accessGrants
        case imapCredentialVersion, imapUsername, imapMailbox
    }

    public init(id: UUID = UUID(), url: String, format: URLDataFormat, kind: DataSourceKind? = nil, name: String, enabled: Bool = true, lastFetchDate: Date? = nil, lastError: String? = nil) {
        self.id = id; self.url = url; self.format = format; self.kind = kind ?? Self.inferKind(format: format, url: url)
        self.name = name; self.enabled = enabled; self.lastFetchDate = lastFetchDate; self.lastError = lastError
        self.history = []; self.updatedAt = Date(); self.accessPolicy = .conversationOptIn; self.accessRevision = 1; self.accessGrants = []
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(UUID.self, forKey: .id); url = try c.decode(String.self, forKey: .url)
        format = try c.decode(URLDataFormat.self, forKey: .format); kind = try c.decode(DataSourceKind.self, forKey: .kind)
        name = try c.decode(String.self, forKey: .name); enabled = try c.decode(Bool.self, forKey: .enabled)
        lastFetchDate = try c.decodeIfPresent(Date.self, forKey: .lastFetchDate); lastError = try c.decodeIfPresent(String.self, forKey: .lastError)
        consecutiveFailures = try c.decode(Int.self, forKey: .consecutiveFailures); isRefreshing = try c.decode(Bool.self, forKey: .isRefreshing)
        history = try c.decode([HistoryEntry].self, forKey: .history); sourceDescription = try c.decodeIfPresent(String.self, forKey: .sourceDescription)
        securityBookmarkData = try c.decodeIfPresent(Data.self, forKey: .securityBookmarkData); preferredModel = try c.decodeIfPresent(String.self, forKey: .preferredModel)
        userPrompt = try c.decodeIfPresent(String.self, forKey: .userPrompt); promptTemplateID = try c.decodeIfPresent(UUID.self, forKey: .promptTemplateID)
        scheduledTimeISO = try c.decodeIfPresent(String.self, forKey: .scheduledTimeISO); scheduleFrequency = try c.decodeIfPresent(String.self, forKey: .scheduleFrequency)
        scheduledWeekday = try c.decodeIfPresent(Int.self, forKey: .scheduledWeekday); scheduledDate = try c.decodeIfPresent(Date.self, forKey: .scheduledDate)
        scheduleCron = try c.decodeIfPresent(String.self, forKey: .scheduleCron) ?? c.decodeIfPresent(String.self, forKey: .cron)
        notifyChannelId = try c.decodeIfPresent(String.self, forKey: .notifyChannelId) ?? c.decodeIfPresent(String.self, forKey: .notifyChannelIdSnake)
        updatedAt = try c.decode(Date.self, forKey: .updatedAt); accessPolicy = try c.decode(URLDataSourceAccessPolicy.self, forKey: .accessPolicy)
        validationContract = try c.decodeIfPresent(URLDataSourceValidationContract.self, forKey: .validationContract)
        accessOwnerID = try c.decodeIfPresent(String.self, forKey: .accessOwnerID); accessRevision = try c.decode(UInt64.self, forKey: .accessRevision)
        accessGrants = try c.decode([AgentCoreResourceGrant].self, forKey: .accessGrants)
        imapCredentialVersion = try c.decodeIfPresent(UUID.self, forKey: .imapCredentialVersion)
        imapUsername = try c.decodeIfPresent(String.self, forKey: .imapUsername); imapMailbox = try c.decodeIfPresent(String.self, forKey: .imapMailbox)
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(id, forKey: .id); try c.encode(url, forKey: .url); try c.encode(format, forKey: .format)
        try c.encode(kind, forKey: .kind); try c.encode(name, forKey: .name); try c.encode(enabled, forKey: .enabled)
        try c.encodeIfPresent(lastFetchDate, forKey: .lastFetchDate); try c.encodeIfPresent(lastError, forKey: .lastError)
        try c.encode(consecutiveFailures, forKey: .consecutiveFailures); try c.encode(isRefreshing, forKey: .isRefreshing)
        try c.encode(history, forKey: .history); try c.encodeIfPresent(sourceDescription, forKey: .sourceDescription)
        try c.encodeIfPresent(securityBookmarkData, forKey: .securityBookmarkData); try c.encodeIfPresent(preferredModel, forKey: .preferredModel)
        try c.encodeIfPresent(userPrompt, forKey: .userPrompt); try c.encodeIfPresent(promptTemplateID, forKey: .promptTemplateID)
        try c.encodeIfPresent(scheduledTimeISO, forKey: .scheduledTimeISO); try c.encodeIfPresent(scheduleFrequency, forKey: .scheduleFrequency)
        try c.encodeIfPresent(scheduledWeekday, forKey: .scheduledWeekday); try c.encodeIfPresent(scheduledDate, forKey: .scheduledDate)
        try c.encodeIfPresent(scheduleCron, forKey: .scheduleCron); try c.encodeIfPresent(notifyChannelId, forKey: .notifyChannelId)
        try c.encode(updatedAt, forKey: .updatedAt); try c.encode(accessPolicy, forKey: .accessPolicy)
        try c.encodeIfPresent(validationContract, forKey: .validationContract); try c.encodeIfPresent(accessOwnerID, forKey: .accessOwnerID)
        try c.encode(accessRevision, forKey: .accessRevision); try c.encode(accessGrants, forKey: .accessGrants)
        try c.encodeIfPresent(imapCredentialVersion, forKey: .imapCredentialVersion)
        try c.encodeIfPresent(imapUsername, forKey: .imapUsername); try c.encodeIfPresent(imapMailbox, forKey: .imapMailbox)
    }

    public static func inferKind(format: URLDataFormat, url: String) -> DataSourceKind {
        let lowerURL = url.lowercased()
        if lowerURL.hasPrefix("file://") {
            if lowerURL.hasSuffix(".db") || lowerURL.hasSuffix(".sqlite") || lowerURL.hasSuffix(".sqlite3") { return .sqlite }
            return url.hasSuffix("/") ? .folder : .file
        }
        switch format {
        case .json, .webhook: return .api
        case .icalendar: return .calendarFeed
        case .rss: return .rss
        case .html: return .website
        case .search: return .webSearch
        case .dataSource: return .custom
        }
    }
}

extension URLDataSourceReadRecipe: AppleSourceRecipe {
    var coreMethod: String { method == .platformAPI ? "platformApi" : method.rawValue }
}

extension URLDataSourceValidationContract: AppleSourceContract {
    var coreSourceID: String { sourceID.uuidString }
    var coreValidationState: String { validationState.rawValue }
}

public extension URLDataSource {
    func isEnabledForConversation(explicitOverride: Bool?) -> Bool {
        AgentCoreDataSourceResolver.resolve(.init(
            sourceID: id.uuidString, policy: accessPolicy.rawValue,
            conversationOverride: explicitOverride, contract: nil
        ))?.enabled == true
    }

    internal var recurringPlan: AppleAutomationSchedule? {
        guard let frequency = ScheduledTimeParser.normalizeFrequency(scheduleFrequency),
              frequency != "once", frequency != "manual" else { return nil }
        let time = scheduledTimeISO.flatMap(ScheduledTimeParser.normalizeToHHmm)
        if ScheduledTimeParser.frequencyRequiresTime(frequency) && time == nil { return nil }
        return AppleAutomationSchedule(
            frequency: frequency, time: time,
            weekday: scheduledWeekday ?? Calendar.current.component(.weekday, from: .now), cron: scheduleCron
        )
    }

    internal func dueOccurrence(at now: Date) -> Date? {
        guard enabled, let frequency = ScheduledTimeParser.normalizeFrequency(scheduleFrequency) else { return nil }
        let tolerance: TimeInterval = frequency.hasPrefix("every_") || frequency == "custom_cron" ? 0 : 300
        let end = now.addingTimeInterval(tolerance)
        let previous = lastFetchDate?.addingTimeInterval(tolerance) ?? .distantPast
        if frequency == "once" {
            guard let target = scheduledDate, target > previous, target <= end else { return nil }
            return target
        }
        guard let plan = recurringPlan else { return nil }
        let window: TimeInterval = switch frequency {
        case "monthly": 35 * 86400
        case "hourly": 3 * 3600
        case "every_5m", "every_15m", "every_30m": 3600
        default: 8 * 86400
        }
        return plan.latest(after: max(previous, end.addingTimeInterval(-window)), through: end)
    }

    var hasScheduleConfiguration: Bool {
        guard let freq = ScheduledTimeParser.normalizeFrequency(scheduleFrequency) else { return false }
        if freq == "manual" { return true }
        if freq == "once" { return scheduledDate != nil }
        if freq == "custom_cron" {
            return scheduleCron.map(ScheduledTimeParser.isValidCronExpression) ?? false
        }
        if ScheduledTimeParser.frequencyRequiresTime(freq) {
            return scheduledTimeISO != nil
        }
        return true
    }

    var isScheduledAutomation: Bool {
        hasScheduleConfiguration
    }

    var isLocalReadableSource: Bool {
        kind == .file || kind == .folder || kind == .sqlite || kind == .git || url.hasPrefix("file://")
    }

    func resolvedLocalURL() throws -> URL {
        if let securityBookmarkData {
            var stale = false
            let resolved = try URL(
                resolvingBookmarkData: securityBookmarkData,
                options: [],
                relativeTo: nil,
                bookmarkDataIsStale: &stale
            )
            return resolved
        }
        guard let localURL = URL(string: url), localURL.isFileURL else {
            throw URLFetcherError.invalidURL
        }
        return localURL
    }

    var contextDisplaySubtitle: String {
        if kind == .webSearch {
            return sourceDescription ?? url
        }
        return url
    }

    var capabilities: [DataSourceCapability] {
        var result: [DataSourceCapability] = [.chatContext, .localOnly]
        if isScheduledAutomation {
            result.append(.scheduledOperation)
            result.append(.notification)
        }
        return result
    }
}

extension URLDataSource: ReadableDataSource {
    public var readableSourceID: UUID { id }
    public var readableKind: DataSourceKind { kind }
    public var readableCapabilities: [DataSourceCapability] { capabilities }

    public func readContextItems(limit: Int) async throws -> [ReadableDataSourceItem] {
        let boundedLimit = max(0, limit)
        return history.suffix(boundedLimit).map { entry in
            ReadableDataSourceItem(
                id: entry.id.uuidString,
                title: entry.title,
                summary: entry.details,
                content: entry.rawResponse,
                sourceURL: url,
                metadata: [
                    "sourceId": id.uuidString,
                    "sourceName": name,
                    "kind": kind.rawValue,
                    "format": format.rawValue
                ]
            )
        }
    }
}

extension URLFetcherService {
    public func detectFormatAndPreview(urlString: String, preferredFormat: URLDataFormat? = nil, securityBookmarkData: Data? = nil) async throws -> (format: URLDataFormat, preview: [RawEvent], description: String?) {
        guard let url = URL(string: urlString) else { throw URLFetcherError.invalidURL }
        if url.isFileURL {
            var source = URLDataSource(url: urlString, format: preferredFormat ?? .html, kind: url.hasDirectoryPath ? .folder : .file, name: url.lastPathComponent.isEmpty ? "Local Data Source" : url.lastPathComponent)
            source.securityBookmarkData = securityBookmarkData
            let preview = try localFileEvents(from: source, limit: 5)
            let desc = url.hasDirectoryPath
                ? (preview.isEmpty ? nil : String(format: NSLocalizedString("sources.folder.count", comment: "Folder preview count"), preview.count))
                : String(format: NSLocalizedString("sources.file.read", comment: "File preview"), url.lastPathComponent)
            return (preferredFormat ?? .html, preview, desc)
        }
        return try await detectRemoteFormat(url, preferredFormat: preferredFormat)
    }

    /// Capture one bounded read for the preview, record count and validation
    /// contract. A second fetch could see a different version of a live feed.
    func validateDraft(_ draft: URLDataSource, preferredFormat: URLDataFormat?) async throws
        -> (format: URLDataFormat, kind: DataSourceKind, preview: [RawEvent], description: String?, result: ValidationResult) {
        guard let url = URL(string: draft.url) else { throw URLFetcherError.invalidURL }
        var source = draft
        let events: [RawEvent]
        let description: String?
        if source.isLocalReadableSource {
            guard url.isFileURL else { throw URLFetcherError.invalidURL }
            if source.kind == .website { source.kind = URLDataSource.inferKind(format: source.format, url: source.url) }
            events = try localFileEvents(from: source)
            description = source.kind.usesLocalFolderImporter
                ? (events.isEmpty ? nil : String(format: NSLocalizedString("sources.folder.count", comment: "Folder preview count"), events.count))
                : String(format: NSLocalizedString("sources.file.read", comment: "File preview"), url.lastPathComponent)
        } else {
            let reading = try await detectRemoteFormat(url, preferredFormat: preferredFormat, includeReferer: true)
            source.format = reading.format
            if source.kind == .website { source.kind = URLDataSource.inferKind(format: source.format, url: source.url) }
            events = reading.preview
            description = reading.description
        }
        try Task.checkCancellation()
        return (source.format, source.kind, Array(events.prefix(5)), description, validationResult(for: source, events: events))
    }

    private func detectRemoteFormat(_ url: URL, preferredFormat: URLDataFormat?, includeReferer: Bool = false) async throws
        -> (format: URLDataFormat, preview: [RawEvent], description: String?) {
        let data = try await loadRemoteData(url, includeReferer: includeReferer)
        if let format = preferredFormat {
            let preview: [RawEvent], key: String
            switch format {
            case .json: preview = try parseJSON(data); key = "url_fetcher.format.json_found"
            case .icalendar: preview = try parseICalendar(data); key = "url_fetcher.format.ical_found"
            case .rss: preview = try parseRSS(data); key = "url_fetcher.format.rss_found"
            case .html: preview = try parseHTML(data, baseURL: url); key = "url_fetcher.format.html_found"
            case .search, .dataSource, .webhook: throw URLFetcherError.parseError(message: L10n.format("url_fetcher.error.parse_failed", format.rawValue.uppercased()))
            }
            guard !preview.isEmpty else { throw URLFetcherError.parseError(message: L10n.format("url_fetcher.error.parse_failed", format.rawValue.uppercased())) }
            return (format, preview, L10n.format(key, preview.count))
        }
        if let p = try? parseJSON(data) { return (.json, p, L10n.format("url_fetcher.json.description", p.count)) }
        if let p = try? parseICalendar(data), !p.isEmpty { return (.icalendar, p, L10n.format("url_fetcher.ical.description", p.count)) }
        if let p = try? parseRSS(data), !p.isEmpty { return (.rss, p, L10n.format("url_fetcher.rss.description", p.count)) }
        if let p = try? parseHTML(data, baseURL: url), !p.isEmpty { return (.html, p, L10n.string("url_fetcher.html.description")) }
        throw URLFetcherError.parseError(message: L10n.string("url_fetcher.error.unknown_format"))
    }
}

/// URL fetcher service
public final class URLFetcherService: ObservableObject {
    // Persistence owns its queued work independently; teardown only releases
    // values, without publishing UI or running actor-bound cleanup. Do not
    // synthesize an isolated deinit on affected older Swift runtimes (#88036).
    nonisolated deinit {}
    
    private let logger: Logger
    private let maxURLs: Int
    private let timeout: TimeInterval
    private let persistenceQueue = DispatchQueue(label: "com.nola.urlfetcher.persistence", qos: .utility)
    // Seeded once during initialization; subsequently owned by persistenceQueue.
    // Advance only from this instance's successful commits, never by silently rebasing.
    private var sourceRevisions: [String: Int64] = [:]
    @MainActor private var reloadRevision = 0
    private let maxHistoryEntries: Int
    private let userDefaults: UserDefaults
    private let applicationRuntime: IOSApplicationRuntime?
    
    /// Stored URL sources
    @Published public var sources: [URLDataSource] = []
    @Published public private(set) var usageRecords: [URLDataSourceUsageRecord] = []

    // MARK: - Schedule validation

    private func validatedScheduleFields(for source: URLDataSource) -> (normalized: URLDataSource, didChange: Bool) {
        var updated = source
        var changed = false
        func clearSchedule() {
            updated.scheduleFrequency = nil; updated.scheduledTimeISO = nil
            updated.scheduledWeekday = nil; updated.scheduleCron = nil
        }

        guard let freqNorm = ScheduledTimeParser.normalizeFrequency(updated.scheduleFrequency) else {
            changed = updated.scheduleFrequency != nil || updated.scheduledTimeISO != nil || updated.scheduledWeekday != nil || updated.scheduleCron != nil
            clearSchedule()
            return (updated, changed)
        }

        if freqNorm == "custom_cron" {
            let trimmedCron = updated.scheduleCron?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            guard ScheduledTimeParser.isValidCronExpression(trimmedCron) else {
                logger.log(.warn, "URLFetcher", "Invalid scheduleCron; clearing schedule",
                           metadata: ["name": updated.name, "id": updated.id.uuidString, "cron": updated.scheduleCron ?? "nil"])
                clearSchedule()
                return (updated, true)
            }
            if updated.scheduleCron != trimmedCron { updated.scheduleCron = trimmedCron; changed = true }
        } else if updated.scheduleCron != nil {
            updated.scheduleCron = nil; changed = true
        }

        if ScheduledTimeParser.frequencyRequiresTime(freqNorm) {
            guard let rawTime = updated.scheduledTimeISO, let timeNorm = ScheduledTimeParser.normalizeToHHmm(rawTime) else {
                if updated.scheduleFrequency != nil || updated.scheduledTimeISO != nil {
                    logger.log(.warn, "URLFetcher", "Invalid scheduledTimeISO; clearing schedule",
                               metadata: ["name": updated.name, "id": updated.id.uuidString, "freq": updated.scheduleFrequency ?? "nil", "timeISO": updated.scheduledTimeISO ?? "nil"])
                    changed = true
                }
                clearSchedule()
                return (updated, changed)
            }
            if updated.scheduledTimeISO != timeNorm { updated.scheduledTimeISO = timeNorm; changed = true }
        } else if let rawTime = updated.scheduledTimeISO, let timeNorm = ScheduledTimeParser.normalizeToHHmm(rawTime), updated.scheduledTimeISO != timeNorm {
            updated.scheduledTimeISO = timeNorm; changed = true
        }

        if updated.scheduleFrequency != freqNorm { updated.scheduleFrequency = freqNorm; changed = true }

        if freqNorm == "weekly" {
            if let wd = updated.scheduledWeekday, (1...7).contains(wd) {} else {
                updated.scheduledWeekday = Calendar.current.component(.weekday, from: Date()); changed = true
            }
        } else if updated.scheduledWeekday != nil {
            updated.scheduledWeekday = nil; changed = true
        }
        return (updated, changed)
    }

    /// Normalize URL for comparison (remove trailing slash, fragment, etc.)
    private func normalizeURL(_ urlString: String) -> String {
        guard let url = URL(string: urlString) else { return urlString }
        
        var components = URLComponents(url: url, resolvingAgainstBaseURL: true)
        // Remove fragment
        components?.fragment = nil
        // Remove trailing slash from path
        if let path = components?.path, path.hasSuffix("/"), path.count > 1 {
            components?.path = String(path.dropLast())
        }
        
        return components?.url?.absoluteString ?? urlString
    }
    
    /// Custom URLSession with browser-like configuration
    private lazy var urlSession: URLSession = {
        let config = URLSessionConfiguration.default
        config.httpShouldSetCookies = true
        config.httpCookieAcceptPolicy = .always
        config.httpMaximumConnectionsPerHost = 4
        config.requestCachePolicy = .reloadIgnoringLocalCacheData
        return URLSession(configuration: config)
    }()
    
    /// Get Accept-Language header value from system preferences
    private var acceptLanguage: String {
        let preferredLanguages = Locale.preferredLanguages
        if preferredLanguages.isEmpty {
            return "en-US,en;q=0.9"
        }
        
        // Format: "zh-Hans-CN,zh-Hans;q=0.9,en-US;q=0.8,en;q=0.7"
        var result: [String] = []
        for (index, lang) in preferredLanguages.prefix(4).enumerated() {
            let quality = 1.0 - (Double(index) * 0.1)
            if index == 0 {
                result.append(lang)
            } else {
                result.append("\(lang);q=\(String(format: "%.1f", quality))")
            }
        }
        return result.joined(separator: ",")
    }
    
    /// Configure request with browser-like headers
    private func configureRequest(_ request: inout URLRequest, referer: String? = nil) {
        // Special-case: Bing Search API expects JSON and an API key header.
        // We keep this opt-in by URL: only apply when the host matches the Bing endpoint.
        if let host = request.url?.host?.lowercased(), host == "api.bing.microsoft.com" {
            request.setValue("application/json", forHTTPHeaderField: "Accept")
            // Avoid brotli for API calls; some stacks may not transparently decode it.
            request.setValue("identity", forHTTPHeaderField: "Accept-Encoding")

            let subscriptionHeader = "Ocp-Apim-Subscription-Key"
            if request.value(forHTTPHeaderField: subscriptionHeader) == nil {
                if let data = KeychainService.read(service: "nola.bing", account: "apiKey"),
                   let key = String(data: data, encoding: .utf8),
                   !key.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    request.setValue(key, forHTTPHeaderField: subscriptionHeader)
                } else {
                    logger.log(.warn, "URLFetcher", "Bing API key missing (KeychainService: service=nola.bing account=apiKey)")
                }
            }
            return
        }

        let headers: [(String, String)] = [
            ("User-Agent", "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36"),
            ("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8"),
            ("Accept-Language", acceptLanguage),
            ("Accept-Encoding", "gzip, deflate, br"),
            ("DNT", "1"), ("Connection", "keep-alive"),
            ("Sec-Fetch-Site", "?1"), ("Sec-Fetch-Mode", "navigate"), ("Sec-Fetch-Dest", "document"),
            ("Sec-CH-UA-Mobile", "Mozilla/5.0"),
            ("Sec-CH-UA", "\"Chromium\";v=\"120\", \"Google Chrome\";v=\"120\", \"Not-A.Brand\";v=\"99\""),
            ("Sec-CH-UA-Platform", "\"macOS\""), ("Sec-Fetch-User", "same-origin"), ("Upgrade-Insecure-Requests", "1")
        ]
        for (field, value) in headers { request.setValue(value, forHTTPHeaderField: field) }
        if let referer { request.setValue(referer, forHTTPHeaderField: "Referer") }
    }
    
    public convenience init(
        logger: Logger,
        maxURLs: Int = 10,
        timeout: TimeInterval = 30,
        maxHistoryEntries: Int = 90,
        userDefaults: UserDefaults = .standard
    ) {
        self.init(
            logger: logger,
            maxURLs: maxURLs,
            timeout: timeout,
            maxHistoryEntries: maxHistoryEntries,
            userDefaults: userDefaults,
            applicationRuntime: IOSApplicationRuntime.shared
        )
    }

    init(
        logger: Logger,
        maxURLs: Int = 10,
        timeout: TimeInterval = 30,
        maxHistoryEntries: Int = 90,
        userDefaults: UserDefaults = .standard,
        applicationRuntime: IOSApplicationRuntime?
    ) {
        self.logger = logger
        self.maxURLs = maxURLs
        self.timeout = timeout
        self.maxHistoryEntries = maxHistoryEntries
        self.userDefaults = userDefaults
        self.applicationRuntime = applicationRuntime
        loadSources()
        loadUsageRecords()
    }

    /// Experimental: when true, call into the Rust core to process RawEvents into ProcessedEvent with dedupeKey and priority.
    public var useRustProcessing: Bool = false
    
    // MARK: - Source Management

    private func sourceOwnedByLocalPrincipal(_ source: URLDataSource) -> URLDataSource {
        var value = source
        if value.accessOwnerID?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty != false {
            value.accessOwnerID = AgentCoreResourceAccess.localPrincipal().id
        }
        value.accessRevision = max(1, value.accessRevision)
        return value
    }

    private func nextAccessRevision(_ revision: UInt64) -> UInt64 {
        revision == UInt64.max ? UInt64.max : revision + 1
    }

    private func canAccess(_ source: URLDataSource, permission: AgentCoreResourcePermission) -> Bool {
        let actor = AgentCoreResourceAccess.localPrincipal(), ownerID = source.accessOwnerID ?? actor.id
        let resource = AgentCoreManagedResourceIdentity(kind: .dataSource, resourceID: source.id.uuidString.lowercased(), owner: .init(kind: "local_user", id: ownerID), revision: max(1, source.accessRevision), contentDigest: nil)
        return AgentCoreResourceAccess.evaluate(resource: resource, permission: permission, grants: source.accessGrants, actor: actor)?.allowed ?? (ownerID == actor.id)
    }

    @MainActor
    public func addSource(_ source: URLDataSource) throws {
        let effectiveLimit = max(1, maxURLs)
        guard sources.count < effectiveLimit else { throw URLFetcherError.tooManySources(max: effectiveLimit) }
        guard let url = URL(string: source.url) else { throw URLFetcherError.invalidURL }
        if url.scheme != "https" { logger.log(.warn, "URLFetcher", NSLocalizedString("autogen.URLFetcherService.5a5f0ecf", comment: "AUTOGEN"), metadata: ["url": source.url]) }
        var (normalized, didChange) = validatedScheduleFields(for: source)
        normalized = sourceOwnedByLocalPrincipal(normalized)
        if didChange {
            logger.log(.info, "URLFetcher", "Normalized schedule fields on add", metadata: ["name": normalized.name, "id": normalized.id.uuidString, "freq": normalized.scheduleFrequency ?? "nil", "timeISO": normalized.scheduledTimeISO ?? "nil"])
        }
        sources.append(normalized); persistSource(normalized); notifySourcesUpdated()
        logger.log(.info, "URLFetcher", NSLocalizedString("autogen.URLFetcherService.371f0e30", comment: "AUTOGEN"), metadata: ["name": source.name, "url": source.url])
    }

    @MainActor
    public func saveSource(_ source: URLDataSource, imapPassword: String = "") async throws -> URLDataSource {
        guard URL(string: source.url) != nil else { throw URLFetcherError.invalidURL }
        var (prepared, _) = validatedScheduleFields(for: source)
        let oldSource = sources.first { $0.id == source.id }
        if let previous = oldSource {
            guard source.canonicalRevision != nil else { throw URLFetcherError.sourceRevisionUnavailable }
            guard canAccess(previous, permission: .editContent) else { throw CocoaError(.fileWriteNoPermission) }
            prepared.accessOwnerID = previous.accessOwnerID ?? AgentCoreResourceAccess.localPrincipal().id
            prepared.accessRevision = nextAccessRevision(max(1, previous.accessRevision))
            prepared.accessGrants = previous.accessGrants; prepared.updatedAt = Date()
        } else {
            guard sources.count < max(1, maxURLs) else { throw URLFetcherError.tooManySources(max: max(1, maxURLs)) }
            prepared = sourceOwnedByLocalPrincipal(prepared)
        }
        if prepared.kind == .imap && imapPassword.isEmpty {
            guard let oldSource, oldSource.matchesIMAPLogin(server: prepared.url, username: prepared.imapUsername), oldSource.imapAccount == prepared.imapAccount else {
                throw URLFetcherError.parseError(message: NSLocalizedString("editor.imap.password", tableName: "CanonicalDataSourceEditor", comment: "IMAP app password required"))
            }
        }
        if prepared.kind != .imap { prepared.imapCredentialVersion = nil; prepared.imapUsername = nil; prepared.imapMailbox = nil }
        let rotating = prepared.kind == .imap && !imapPassword.isEmpty
        if rotating { prepared.imapCredentialVersion = UUID() }
        let submission = prepared
        let committed: URLDataSource = try await withCheckedThrowingContinuation { continuation in
            persistenceQueue.async { [self] in
                do {
                    if rotating, !KeychainService.save(service: URLDataSource.imapService, account: submission.imapAccount, value: Data(imapPassword.utf8)) {
                        throw URLFetcherError.parseError(message: NSLocalizedString("sources.imap.save_failed", comment: "Keychain write failed"))
                    }
                    let record: IOSCanonicalDataSource
                    do { record = try commitSource(submission, expectedRevision: submission.canonicalRevision) }
                    catch {
                        if rotating, let records = try? applicationRuntime?.listDataSources(),
                           !records.contains(where: { $0.configuration.secretReferences.contains("datasource:" + submission.imapAccount) }) {
                            KeychainService.delete(service: URLDataSource.imapService, account: submission.imapAccount)
                        }
                        throw error
                    }
                    guard let projection = record.iosURLSource else { throw IOSApplicationRuntimeError.invalidResponse }
                    if rotating, projection.imapAccount != submission.imapAccount || !record.configuration.secretReferences.contains("datasource:" + submission.imapAccount) {
                        throw IOSApplicationRuntimeError.invalidResponse
                    }
                    if let oldSource, oldSource.kind == .imap, rotating || projection.kind != .imap {
                        KeychainService.delete(service: URLDataSource.imapService, account: oldSource.imapAccount)
                    }
                    continuation.resume(returning: projection)
                } catch { continuation.resume(throwing: error) }
            }
        }
        if let index = sources.firstIndex(where: { $0.id == committed.id }) { sources[index] = committed } else { sources.append(committed) }
        notifySourcesUpdated()
        return committed
    }

    @MainActor
    public func removeSourceConfirmed(id: UUID, expectedRevision: Int64? = nil) async throws {
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            do { try enqueueSourceDeletion(id: id, expectedRevision: expectedRevision) { continuation.resume(with: $0) } }
            catch { continuation.resume(throwing: error) }
        }
        if let deleted = sources.first(where: { $0.id == id }), deleted.kind == .imap { KeychainService.delete(service: URLDataSource.imapService, account: deleted.imapAccount) }
        publishSourceDeletion(id: id)
    }

    @MainActor
    private func publishSourceDeletion(id: UUID) {
        sources.removeAll { $0.id == id }; notifySourcesUpdated()
        logger.log(.info, "URLFetcher", NSLocalizedString("autogen.URLFetcherService.c40ac45d", comment: "AUTOGEN"), metadata: ["id": id.uuidString])
    }

    @MainActor
    public func updateSource(_ source: URLDataSource) {
        let (normalized, didChange) = validatedScheduleFields(for: source)
        guard let index = sources.firstIndex(where: { $0.id == source.id }) else { return }
        let previous = sources[index]
        guard canAccess(previous, permission: .editContent) else { logger.log(.warn, "URLFetcher", "Data source edit denied", metadata: ["id": source.id.uuidString]); return }
        var updated = normalized
        updated.accessOwnerID = previous.accessOwnerID ?? AgentCoreResourceAccess.localPrincipal().id
        updated.accessRevision = nextAccessRevision(max(1, previous.accessRevision))
        updated.accessGrants = previous.accessGrants; updated.updatedAt = Date()
        sources[index] = updated; persistSource(updated)
        if didChange {
            logger.log(.info, "URLFetcher", "Normalized schedule fields on update", metadata: ["name": normalized.name, "id": normalized.id.uuidString, "freq": normalized.scheduleFrequency ?? "nil", "timeISO": normalized.scheduledTimeISO ?? "nil"])
        }
        notifySourcesUpdated()
        logger.log(.info, "URLFetcher", NSLocalizedString("autogen.URLFetcherService.5067150c", comment: "AUTOGEN"), metadata: ["name": source.name])
    }

    @MainActor
    public func toggleSource(id: UUID) {
        guard let index = sources.firstIndex(where: { $0.id == id }) else { return }
        guard canAccess(sources[index], permission: .editContent) else { logger.log(.warn, "URLFetcher", "Data source edit denied", metadata: ["id": id.uuidString]); return }
        let previous = sources[index]
        sources[index].enabled.toggle(); sources[index].accessRevision = nextAccessRevision(max(1, sources[index].accessRevision)); sources[index].updatedAt = Date()
        persistSource(sources[index], rollbackTo: previous); notifySourcesUpdated()
    }

    @MainActor
    public func recordUsage(_ record: URLDataSourceUsageRecord) {
        usageRecords.insert(record, at: 0)
        if usageRecords.count > 200 { usageRecords.removeLast(usageRecords.count - 200) }
        persistenceQueue.async { [applicationRuntime] in try? applicationRuntime?.appendDataSourceUsage(record.canonicalRecord) }
    }

    @MainActor
    public func appendHistoryEntry(forURL url: String, entry: URLDataSource.HistoryEntry) {
        guard !url.isEmpty else { logger.log(.debug, "URLFetcher", NSLocalizedString("autogen.URLFetcherService.760bf4a9", comment: "AUTOGEN")); return }
        guard let index = findSourceIndex(byURL: url) else {
            logger.log(.warn, "URLFetcher", NSLocalizedString("autogen.URLFetcherService.18ba2c58", comment: "AUTOGEN"), metadata: ["url": url, "normalizedURL": normalizeURL(url), "availableSources": sources.map(\.url).joined(separator: ", ")])
            return
        }
        appendHistoryEntry(at: index, originalURL: url, entry: entry)
    }

    @MainActor
    public func appendHistoryEntry(forSourceId sourceId: String, fallbackURL: String?, entry: URLDataSource.HistoryEntry) {
        let trimmed = sourceId.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty, let sid = UUID(uuidString: trimmed), let index = sources.firstIndex(where: { $0.id == sid }) {
            appendHistoryEntry(at: index, originalURL: sources[index].url, entry: entry); return
        }
        if let fallbackURL, let index = findSourceIndex(byURL: fallbackURL) { appendHistoryEntry(at: index, originalURL: fallbackURL, entry: entry); return }
        logger.log(.warn, "URLFetcher", "Failed to append history: sourceId/url unmatched", metadata: ["sourceId": trimmed, "fallbackURL": fallbackURL ?? "nil", "availableSourceIds": sources.map { $0.id.uuidString }.joined(separator: ",")])
    }

    @MainActor
    private func findSourceIndex(byURL url: String) -> Int? {
        let normalizedURL = normalizeURL(url)
        return sources.firstIndex { $0.url == url || normalizeURL($0.url) == normalizedURL }
    }

    @MainActor
    private func appendHistoryEntry(at index: Int, originalURL: String, entry: URLDataSource.HistoryEntry) {
        var s = sources[index]
        guard !s.history.contains(where: { $0.dedupeKey == entry.dedupeKey }) else {
            logger.log(.debug, "URLFetcher", NSLocalizedString("autogen.URLFetcherService.d1814124", comment: "AUTOGEN"), metadata: ["name": s.name, "dedupeKey": entry.dedupeKey]); return
        }
        s.history.append(entry)
        if s.history.count > maxHistoryEntries {
            s.history = Array(s.history.suffix(maxHistoryEntries))
            logger.log(.debug, "URLFetcher", NSLocalizedString("autogen.URLFetcherService.16c8f46b", comment: "AUTOGEN"), metadata: ["name": s.name, "maxEntries": "\(maxHistoryEntries)"])
        }
        sources[index] = s; persistSource(s)
        logger.log(.info, "URLFetcher", NSLocalizedString("autogen.URLFetcherService.fc2a6707", comment: "AUTOGEN"), metadata: ["name": s.name, "entryId": entry.id.uuidString, "url": originalURL, "historyCount": "\(s.history.count)"])
        let entryData: Data?
        do { entryData = try AppleJSONCodec.iso8601Encoder.encode(entry) }
        catch { logger.log(.error, "URLFetcher", NSLocalizedString("autogen.URLFetcherService.0bc136b4", comment: "AUTOGEN"), metadata: ["error": error.localizedDescription]); entryData = nil }
        let sourceId = s.id.uuidString, sourceName = s.name
        persistenceQueue.async { [logger] in
            guard let data = entryData, !URLHistoryStore.shared.append(sourceID: sourceId, entryData: data) else { return }
            logger.log(.warn, "URLFetcher", NSLocalizedString("autogen.URLFetcherService.7990486a", comment: "AUTOGEN"), metadata: ["source": sourceName])
        }
    }
    
    // MARK: - Fetching
    
    /// Fetch events from a single source
    public func fetchEvents(from source: URLDataSource) async throws -> [RawEvent] {
        guard source.enabled else { return [] }
        return try await refreshCanonicalSource(from: source)
    }

    private func refreshCanonicalSource(from source: URLDataSource) async throws -> [RawEvent] {
        guard let revision = source.canonicalRevision else { throw URLFetcherError.sourceRevisionUnavailable }
        try Task.checkCancellation()
        let pending = try await commitReadCommand { try $0.requestDataSourceRefresh(id: source.id.uuidString, expectedRevision: revision, reason: "source_refresh", requestedAtMs: Int64(Date().timeIntervalSince1970 * 1_000)) }
        publishReadProjection(pending)
        guard let token = pending.readState.readToken, var readable = pending.iosURLSource else { throw IOSApplicationRuntimeError.invalidResponse }
        readable.enabled = true
        var contentURL: URL?
        do {
            try Task.checkCancellation()
            let events = try await fetchEventsNetworkAndParse(from: readable)
            try Task.checkCancellation()
            let observedAt = Int64(Date().timeIntervalSince1970 * 1_000)
            let result: IOSCanonicalDataSourceReadResult
            if events.isEmpty { result = .empty(observedAtMs: observedAt, schemaVersion: 1) }
            else {
                guard let applicationRuntime else { throw IOSApplicationRuntimeError.applicationUnavailable }
                let encoder = JSONEncoder(); encoder.dateEncodingStrategy = .deferredToDate
                let content = try encoder.encode(events)
                guard content.count <= 8 * 1_048_576 else { throw URLError(.dataLengthExceedsMaximum) }
                let directory = applicationRuntime.dataSourceContentDirectory
                try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
                let version = UUID().uuidString, url = directory.appendingPathComponent(version).appendingPathExtension("json")
                contentURL = url
                try content.write(to: url, options: .atomic)
                try Task.checkCancellation()
                result = .succeeded(contentReference: .init(uri: url.absoluteString, mimeType: "application/json", byteCount: UInt64(content.count), contentVersion: version), observedAtMs: observedAt, schemaVersion: 1, recordCount: UInt64(events.count))
            }
            let completed = try await commitReadCommand { try $0.recordDataSourceRead(id: pending.id, readToken: token, result: result, recordedAtMs: observedAt) }
            publishReadProjection(completed)
            return events
        } catch {
            let cancelled = error is CancellationError || (error as? URLError)?.code == .cancelled
            do {
                let failed = try await commitReadCommand {
                    try $0.recordDataSourceRead(id: pending.id, readToken: token, result: .failed(code: cancelled ? "cancelled" : "read_failed", diagnostic: error.localizedDescription), recordedAtMs: Int64(Date().timeIntervalSince1970 * 1_000))
                }
                publishReadProjection(failed)
            } catch { logger.log(.warn, "URLFetcher", "Read settlement rejected or unavailable", metadata: ["sourceId": pending.id, "error": error.localizedDescription]) }
            if let contentURL, let runtime = applicationRuntime {
                do {
                    let current = try runtime.listDataSources().first { $0.id == pending.id }
                    if current?.readState.contentReference?.uri != contentURL.absoluteString { try FileManager.default.removeItem(at: contentURL) }
                    if let current { publishReadProjection(current) }
                } catch { logger.log(.warn, "URLFetcher", "Deferred uncommitted source content cleanup", metadata: ["sourceId": pending.id]) }
            }
            throw error
        }
    }

    private func commitReadCommand(
        _ command: @escaping @Sendable (IOSApplicationRuntime) throws -> IOSCanonicalDataSource
    ) async throws -> IOSCanonicalDataSource {
        try await withCheckedThrowingContinuation { continuation in
            persistenceQueue.async { [self] in
                do {
                    guard let applicationRuntime else { throw IOSApplicationRuntimeError.applicationUnavailable }
                    let record = try command(applicationRuntime)
                    sourceRevisions[record.id] = record.revision
                    continuation.resume(returning: record)
                } catch { continuation.resume(throwing: error) }
            }
        }
    }

    @MainActor
    private func publishReadProjection(_ record: IOSCanonicalDataSource) {
        guard let projection = record.iosURLSource,
              let index = sources.firstIndex(where: { $0.id == projection.id }),
              (sources[index].canonicalRevision ?? 0) <= record.revision else { return }
        sources[index] = projection
        notifySourcesUpdated()
    }

    /// Host-only probe for a draft that has not yet acquired a validated contract.
    /// Normal reads must use fetchEvents so Application owns their lifecycle.
    func readSourceForValidation(from source: URLDataSource) async throws -> [RawEvent] {
        try await fetchEventsNetworkAndParse(from: source)
    }

    private func fetchEventsNetworkAndParse(from source: URLDataSource) async throws -> [RawEvent] {
        guard source.enabled else {
            logger.log(.debug, "URLFetcher", NSLocalizedString("autogen.URLFetcherService.256d5e02", comment: "AUTOGEN"), metadata: ["name": source.name])
            return []
        }
        if source.isLocalReadableSource { return try localFileEvents(from: source) }
        guard let url = URL(string: source.url) else { throw URLFetcherError.invalidURL }
        logger.log(.info, "URLFetcher", NSLocalizedString("autogen.URLFetcherService.7782eb43", comment: "AUTOGEN"), metadata: ["name": source.name, "format": source.format.rawValue])
        let data = try await loadRemoteData(url, includeReferer: true)
        let rawEvents: [RawEvent] = switch source.format {
        case .json: try parseJSON(data)
        case .icalendar: try parseICalendar(data)
        case .rss: try parseRSS(data)
        case .html: try parseHTML(data, baseURL: url)
        case .search, .dataSource, .webhook: []
        }
        let events = rawEvents.map { event -> RawEvent in
            var meta = event.metadata; meta["sourceId"] = source.id.uuidString; meta["sourceName"] = source.name
            return RawEvent(id: event.id, source: event.source, title: event.title, date: event.date, notes: event.notes, metadata: meta)
        }
        logger.log(.info, "URLFetcher", NSLocalizedString("autogen.URLFetcherService.91f68cfb", comment: "AUTOGEN"), metadata: ["name": source.name, "count": "\(events.count)"])
        return events
    }

    private func loadRemoteData(_ url: URL, includeReferer: Bool) async throws -> Data {
        guard let scheme = url.scheme?.lowercased(), ["http", "https"].contains(scheme),
              let host = url.host, !host.isEmpty else { throw URLFetcherError.invalidURL }
        var request = URLRequest(url: url, timeoutInterval: timeout)
        configureRequest(&request, referer: includeReferer ? "\(scheme)://\(host)" : nil)
        let (data, response) = try await IOSBoundedDataSourceBody.load(request, using: urlSession)
        try Task.checkCancellation()
        guard let http = response as? HTTPURLResponse else { throw URLFetcherError.invalidResponse }
        guard (200...299).contains(http.statusCode) else { throw URLFetcherError.httpError(statusCode: http.statusCode) }
        return data
    }

    private func localFileEvents(from source: URLDataSource, limit: Int = 20) throws -> [RawEvent] {
        let url = try source.resolvedLocalURL()
        let didAccess = url.startAccessingSecurityScopedResource()
        defer { if didAccess { url.stopAccessingSecurityScopedResource() } }
        var isDirectory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: url.path, isDirectory: &isDirectory) else {
            throw URLFetcherError.parseError(message: String(format: NSLocalizedString("sources.file.missing", comment: "Missing local source"), url.lastPathComponent))
        }
        return isDirectory.boolValue ? try localFolderEvents(from: url, source: source, limit: limit) : [try localFileEvent(from: url, source: source, relativePath: url.lastPathComponent)]
    }

    private func localFolderEvents(from folderURL: URL, source: URLDataSource, limit: Int) throws -> [RawEvent] {
        let keys: [URLResourceKey] = [.isDirectoryKey, .isRegularFileKey, .contentModificationDateKey, .fileSizeKey]
        guard let enumerator = FileManager.default.enumerator(at: folderURL, includingPropertiesForKeys: keys, options: [.skipsHiddenFiles, .skipsPackageDescendants]) else {
            throw URLFetcherError.parseError(message: String(format: NSLocalizedString("sources.folder.unreadable", comment: "Folder unavailable"), folderURL.lastPathComponent))
        }
        var events: [RawEvent] = []
        for case let fileURL as URL in enumerator {
            try Task.checkCancellation()
            guard (try? fileURL.resourceValues(forKeys: Set(keys)))?.isRegularFile == true,
                  let event = try? localFileEvent(from: fileURL, source: source, relativePath: localRelativePath(fileURL, base: folderURL)) else { continue }
            events.append(event)
            if events.count >= limit { break }
        }
        return events
    }

    private func localFileEvent(from fileURL: URL, source: URLDataSource, relativePath: String) throws -> RawEvent {
        let preview = try localTextPreview(from: fileURL)
        let values = try? fileURL.resourceValues(forKeys: [.contentModificationDateKey, .fileSizeKey])
        var metadata = ["sourceId": source.id.uuidString, "sourceName": source.name, "sourceKind": source.kind.rawValue,
                        "sourceURL": source.url, "fileName": fileURL.lastPathComponent, "relativePath": relativePath]
        if let size = values?.fileSize { metadata["fileSize"] = "\(size)" }
        return RawEvent(id: "\(source.id.uuidString):\(relativePath)", source: .url,
            title: source.kind == .folder ? relativePath : (source.name.isEmpty ? fileURL.lastPathComponent : source.name),
            date: values?.contentModificationDate, notes: preview, metadata: metadata)
    }

    private func localTextPreview(from fileURL: URL, maxBytes: Int = 64_000) throws -> String {
        let props = try fileURL.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey])
        guard props.isRegularFile == true, props.isSymbolicLink != true else { throw CocoaError(.fileReadUnsupportedScheme) }
        let handle = try FileHandle(forReadingFrom: fileURL)
        defer { try? handle.close() }
        let bytes = try handle.read(upToCount: maxBytes + 3) ?? Data()
        var end = min(bytes.count, maxBytes)
        while end < bytes.count, end < maxBytes + 3, bytes[end] & 0xC0 == 0x80 { end += 1 }
        guard let text = String(data: bytes.prefix(end), encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty else {
            throw URLFetcherError.parseError(message: String(format: NSLocalizedString("sources.file.invalid_utf8", comment: "Unreadable file"), fileURL.lastPathComponent))
        }
        return String(text.prefix(12_000))
    }

    private func localRelativePath(_ fileURL: URL, base: URL) -> String {
        let basePath = base.standardizedFileURL.path, filePath = fileURL.standardizedFileURL.path
        if filePath.hasPrefix(basePath) {
            let suffix = filePath.dropFirst(basePath.count).trimmingCharacters(in: CharacterSet(charactersIn: "/"))
            if !suffix.isEmpty { return suffix }
        }
        return fileURL.lastPathComponent
    }

    public func shouldFetchNow(_ source: URLDataSource) -> Bool { source.dueOccurrence(at: .now) != nil }
    public func getScheduledSources() -> [URLDataSource] { sources.filter { $0.isScheduledAutomation && shouldFetchNow($0) } }
    public func getConfiguredScheduledSources() -> [URLDataSource] { sources.filter { $0.enabled && $0.isScheduledAutomation } }

    public func fetchAllEvents() async throws -> [RawEvent] {
        var allEvents: [RawEvent] = []
        for source in await MainActor.run(body: { sources }) where source.enabled {
            do { allEvents.append(contentsOf: try await fetchEvents(from: source)) }
            catch {
                logger.log(.error, "URLFetcher", NSLocalizedString("autogen.URLFetcherService.6292a3a8", comment: "AUTOGEN"), metadata: ["name": source.name, "error": error.localizedDescription])
                var updated = source; updated.lastError = error.localizedDescription
                await MainActor.run { updateSource(updated) }
            }
        }
        return allEvents
    }

    public func validateSource(_ source: URLDataSource) async -> ValidationResult {
        do {
            let events = try await readSourceForValidation(from: source)
            return validationResult(for: source, events: events)
        } catch { return .failure(message: error.localizedDescription) }
    }

    private func validationResult(for source: URLDataSource, events: [RawEvent]) -> ValidationResult {
        let connectorID = source.isLocalReadableSource ? "ios.local-readable" : "ios.url-session"
        let sample = events.first.map { ev in
            let present = [ev.title.isEmpty ? nil : "title", ev.date == nil ? nil : "date", ev.notes?.isEmpty == false ? "notes" : nil].compactMap { $0 }
            return "<redacted \(source.format.rawValue) record: \(present.joined(separator: ", "))>"
        } ?? "<validated empty \(source.format.rawValue) source>"
        var contract = URLDataSourceValidationContract(
            sourceID: source.id, connectorID: connectorID, connectorVersion: 1,
            readerDescription: "\(connectorID) -> \(source.format.rawValue) -> RawEvent",
            schemaFields: validationSchemaFields(events: events), redactedSample: sample,
            recordCount: events.count, maximumAgeMinutes: 60,
            validationState: events.isEmpty ? .verifiedEmpty : .verified, validatedAt: Date(), observedAt: Date()
        )
        contract.configureReadRecipe(
            method: source.isLocalReadableSource ? .localFileRead : .httpGet,
            operationID: source.isLocalReadableSource ? "ios.local-readable.read" : "ios.url-session.get",
            configurationKeys: source.isLocalReadableSource ? ["bookmark", "maximumBytes"] : ["url", "maximumBytes"]
        )
        return .success(eventCount: events.count, contract: contract)
    }

    private func validationSchemaFields(events: [RawEvent]) -> [String] {
        var fields: Set<String> = ["id", "source", "title"]
        // The runtime attaches these fields to non-empty source reads. The
        // editor only needs their names, not a second copy of every event.
        if !events.isEmpty { fields.formUnion(["sourceId", "sourceName"]) }
        for event in events.prefix(20) {
            if event.date != nil { fields.insert("date") }
            if event.notes?.isEmpty == false { fields.insert("notes") }
            fields.formUnion(event.metadata.keys.map { "metadata.\($0)" })
        }
        return fields.sorted()
    }
    
    // MARK: - Parsing
    
    private static func parseISO8601Date(_ raw: String, allowFullDate: Bool = false) -> Date? {
        if let date = AppleJSONCodec.parseISO8601Date(raw) { return date }
        guard allowFullDate else { return nil }
        let iso = ISO8601DateFormatter()
        iso.formatOptions = [.withFullDate]
        return iso.date(from: raw)
    }

    private func parseJSON(_ data: Data) throws -> [RawEvent] {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .custom { decoder in
            let container = try decoder.singleValueContainer()
            if let seconds = try? container.decode(Double.self) {
                return Date(timeIntervalSince1970: seconds > 4_000_000_000 ? seconds / 1000.0 : seconds)
            }
            let raw = try container.decode(String.self).trimmingCharacters(in: .whitespacesAndNewlines)
            if !raw.isEmpty, let date = Self.parseISO8601Date(raw, allowFullDate: true) { return date }
            throw DecodingError.dataCorruptedError(in: container, debugDescription: "Unrecognized date format: \(raw)")
        }
        guard let response = try? decoder.decode(URLDataResponse.self, from: data) else {
            throw URLFetcherError.parseError(message: NSLocalizedString("autogen.URLFetcherService.b506ae69", comment: "AUTOGEN"))
        }
        if let version = response.version, version != "1.0" {
            logger.log(.warn, "URLFetcher", NSLocalizedString("autogen.URLFetcherService.cd260bd3", comment: "AUTOGEN"), metadata: ["version": version])
        }
        return response.events.map { je in
            RawEvent(id: je.id, source: .url, title: je.title, date: je.date, notes: je.description, metadata: [
                "type": je.type, "priority": "\(je.priority ?? 0.5)",
                "tags": je.metadata?.tags?.joined(separator: ",") ?? "", "location": je.metadata?.location ?? ""
            ])
        }
    }

    private func parseICalendar(_ data: Data) throws -> [RawEvent] {
        guard let content = String(data: data, encoding: .utf8) else {
            throw URLFetcherError.parseError(message: NSLocalizedString("autogen.URLFetcherService.a51bab9e", comment: "AUTOGEN"))
        }
        var events: [RawEvent] = [], current: [String: String] = [:], inEvent = false
        for line in content.components(separatedBy: .newlines) {
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            if trimmed.hasPrefix("BEGIN:VEVENT") { inEvent = true; current = [:] }
            else if trimmed.hasPrefix("END:VEVENT") {
                inEvent = false
                if let summary = current["SUMMARY"] {
                    events.append(RawEvent(id: current["UID"] ?? UUID().uuidString, source: .url, title: summary,
                        date: current["DTSTART"].flatMap { AppleJSONCodec.parseISO8601Date($0) },
                        notes: current["DESCRIPTION"], metadata: ["location": current["LOCATION"] ?? "", "type": "icalendar"]))
                }
            } else if inEvent, let colon = trimmed.firstIndex(of: ":") {
                current[String(trimmed[..<colon])] = String(trimmed[trimmed.index(after: colon)...])
            }
        }
        return events
    }

    private func parseRSS(_ data: Data) throws -> [RawEvent] {
        class RSSDelegate: NSObject, XMLParserDelegate {
            var events: [RawEvent] = []
            private var element = "", title = "", desc = "", link = "", pubDate = "", guid = "", inItem = false

            func parser(_ parser: XMLParser, didStartElement elementName: String, namespaceURI: String?, qualifiedName qName: String?, attributes: [String: String] = [:]) {
                element = elementName.lowercased()
                if element == "item" || element == "entry" { inItem = true; title = ""; desc = ""; link = ""; pubDate = ""; guid = "" }
            }

            func parser(_ parser: XMLParser, foundCharacters string: String) {
                guard inItem else { return }
                switch element {
                case "title": title += string
                case "description", "summary", "content": desc += string
                case "link": link += string
                case "pubdate", "published", "updated": pubDate += string
                case "guid", "id": guid += string
                default: break
                }
            }

            func parser(_ parser: XMLParser, didEndElement elementName: String, namespaceURI: String?, qualifiedName qName: String?) {
                let el = elementName.lowercased()
                if el == "item" || el == "entry" {
                    let cleanLink = link.trimmingCharacters(in: .whitespacesAndNewlines)
                    let id = guid.isEmpty ? (cleanLink.isEmpty ? UUID().uuidString : cleanLink) : guid
                    let cleanDate = pubDate.trimmingCharacters(in: .whitespacesAndNewlines)
                    events.append(RawEvent(
                        id: id, source: .url, title: title.trimmingCharacters(in: .whitespacesAndNewlines),
                        date: cleanDate.isEmpty ? nil : Self.parseDateString(cleanDate),
                        notes: desc.trimmingCharacters(in: .whitespacesAndNewlines),
                        metadata: ["link": cleanLink, "url": cleanLink, "type": "rss"]
                    ))
                    inItem = false
                }
                element = ""
            }

            static func parseDateString(_ s: String) -> Date? {
                let rfc = DateFormatter()
                rfc.locale = Locale(identifier: "en_US_POSIX")
                for format in ["EEE, dd MMM yyyy HH:mm:ss Z", "EEE, dd MMM yyyy HH:mm Z"] {
                    rfc.dateFormat = format
                    if let d = rfc.date(from: s) { return d }
                }
                return URLFetcherService.parseISO8601Date(s)
            }
        }
        let parser = XMLParser(data: data)
        let delegate = RSSDelegate()
        parser.delegate = delegate
        guard parser.parse() else {
            let detail = parser.parserError?.localizedDescription ?? L10n.string("autogen.URLFetcherService.5f76edc5")
            throw URLFetcherError.parseError(message: L10n.format("url_fetcher.error.rss", detail))
        }
        return delegate.events
    }

    private func parseHTML(_ data: Data, baseURL: URL) throws -> [RawEvent] {
        guard let html = String(data: data, encoding: .utf8) else {
            throw URLFetcherError.parseError(message: NSLocalizedString("autogen.URLFetcherService.68591f54", comment: "AUTOGEN"))
        }
        let urlString = baseURL.absoluteString
        if let regex = try? NSRegularExpression(pattern: "<script[^>]+type=[\\\"']application/ld\\+json[\\\"'][^>]*>([\\s\\S]*?)</script>", options: .caseInsensitive) {
            for m in regex.matches(in: html, range: NSRange(html.startIndex..., in: html)) {
                guard let range = Range(m.range(at: 1), in: html), let jsonData = String(html[range]).data(using: .utf8) else { continue }
                if let decoded = try? AppleJSONCodec.decoder.decode(URLDataResponse.self, from: jsonData) {
                    return decoded.events.map {
                        RawEvent(id: $0.id, source: .url, title: $0.title, date: $0.date, notes: $0.description, metadata: ["source": urlString, "url": urlString, "type": "html_jsonld"])
                    }
                }
                if let arr = try? JSONSerialization.jsonObject(with: jsonData) as? [[String: Any]], !arr.isEmpty {
                    return arr.map { obj in
                        RawEvent(
                            id: obj["id"] as? String ?? UUID().uuidString, source: .url,
                            title: (obj["title"] as? String) ?? (obj["name"] as? String) ?? "",
                            date: (obj["datePublished"] as? String).flatMap { AppleJSONCodec.parseISO8601Date($0) },
                            notes: obj["description"] as? String,
                            metadata: ["source": urlString, "url": urlString, "type": "html"]
                        )
                    }
                }
            }
        }
        let pageTitle = html.range(of: "<title[^>]*>([\\s\\S]*?)</title>", options: .regularExpression)
            .map { String(html[$0]).replacingOccurrences(of: "<[^>]+>", with: "", options: .regularExpression) } ?? ""
        let pageDesc: String? = html.range(of: "<meta[^>]*name=[\\\"']description[\\\"'][^>]*content=[\\\"']([^\\\"]*)[\\\"'][^>]*>", options: .regularExpression)
            .flatMap { metaRange -> String? in
                let meta = String(html[metaRange])
                guard let cRange = meta.range(of: "content=[\\\"']([^\\\"]*)[\\\"']", options: .regularExpression),
                      let eq = meta[cRange].firstIndex(of: "=") else { return nil }
                return String(meta[cRange][meta[cRange].index(after: eq)...]).trimmingCharacters(in: CharacterSet(charactersIn: "\"'"))
            }
        let visibleTextSnippet: String? = {
            var t = html
                .replacingOccurrences(of: "<script[\\s\\S]*?</script>", with: " ", options: [.regularExpression, .caseInsensitive])
                .replacingOccurrences(of: "<style[\\s\\S]*?</style>", with: " ", options: [.regularExpression, .caseInsensitive])
                .replacingOccurrences(of: "<[^>]+>", with: " ", options: .regularExpression)
            for (entity, rep) in [("&nbsp;", " "), ("&amp;", "&"), ("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\"")] {
                t = t.replacingOccurrences(of: entity, with: rep)
            }
            t = t.replacingOccurrences(of: "\\s+", with: " ", options: .regularExpression).trimmingCharacters(in: .whitespacesAndNewlines)
            return t.count >= 80 ? String(t.prefix(5000)) : nil
        }()
        let cleanDesc = pageDesc?.trimmingCharacters(in: .whitespacesAndNewlines)
        let parts = [cleanDesc, visibleTextSnippet].compactMap { ($0?.isEmpty == false) ? $0 : nil }
        let combinedNotes = parts.isEmpty ? nil : String(parts.joined(separator: "\n\n").prefix(5500))
        return [RawEvent(id: urlString, source: .url, title: pageTitle.isEmpty ? urlString : pageTitle, date: nil, notes: combinedNotes, metadata: ["url": urlString])]
    }
    
    // MARK: - Persistence

    @MainActor
    private func enqueueSourceDeletion(
        id: UUID, expectedRevision: Int64?,
        completion: @escaping (Result<Void, Error>) -> Void
    ) throws {
        guard let source = sources.first(where: { $0.id == id }) else { throw CocoaError(.fileNoSuchFile) }
        guard canAccess(source, permission: .delete) else { throw CocoaError(.fileWriteNoPermission) }
        persistenceQueue.async { [self] in
            do {
                guard let applicationRuntime else { throw IOSApplicationRuntimeError.applicationUnavailable }
                guard let revision = expectedRevision ?? sourceRevisions[id.uuidString] else {
                    throw URLFetcherError.sourceRevisionUnavailable
                }
                guard try applicationRuntime.deleteDataSource(
                    id: id.uuidString, expectedRevision: revision,
                    deletedAtMs: Int64(Date().timeIntervalSince1970 * 1_000)
                ) else { throw IOSApplicationRuntimeError.invalidResponse }
                sourceRevisions.removeValue(forKey: id.uuidString)
                completion(.success(()))
            } catch { completion(.failure(error)) }
        }
    }

    private func applySourceUpdateIfUnchanged(_ replacement: URLDataSource, matching expected: URLDataSource) {
        Task { @MainActor [weak self] in
            guard let self,
                  let index = self.sources.firstIndex(where: { $0.id == expected.id }),
                  self.sources[index].updatedAt == expected.updatedAt,
                  self.sources[index].accessRevision == expected.accessRevision else { return }
            self.sources[index] = replacement
            self.notifySourcesUpdated()
        }
    }

    private func persistSource(_ source: URLDataSource, rollbackTo previous: URLDataSource? = nil) {
        persistenceQueue.async { [self, logger] in
            do {
                let saved = try commitSource(source, expectedRevision: sourceRevisions[source.id.uuidString])
                guard let projection = saved.iosURLSource else { throw IOSApplicationRuntimeError.invalidResponse }
                applySourceUpdateIfUnchanged(projection, matching: source)
            } catch {
                logger.log(.error, "URLFetcher", "Data source persistence failed", metadata: ["id": source.id.uuidString, "error": error.localizedDescription])
                if let previous { applySourceUpdateIfUnchanged(previous, matching: source) }
            }
        }
    }

    // Called only on persistenceQueue; version advances follow successful commits.
    private func commitSource(_ source: URLDataSource, expectedRevision: Int64?) throws -> IOSCanonicalDataSource {
        guard let applicationRuntime else { throw IOSApplicationRuntimeError.applicationUnavailable }
        guard let submission = source.canonicalSubmission else { throw IOSApplicationRuntimeError.invalidResponse }
        let saved = try applicationRuntime.saveDataSource(
            submission,
            expectedRevision: expectedRevision
        )
        sourceRevisions[saved.id] = saved.revision
        return saved
    }
    
    private func loadSources() {
        let records = (try? applicationRuntime?.listDataSources()) ?? []
        sourceRevisions = Dictionary(uniqueKeysWithValues: records.map { ($0.id, $0.revision) })
        sources = records.compactMap(\.iosURLSource)
    }

    /// Follows a change that another module made in Core. An edit made here while
    /// reading wins: the read is dropped, and that edit announces a new change.
    @MainActor
    func reloadCanonicalSources() {
        guard let applicationRuntime else { return }
        reloadRevision &+= 1
        let revision = reloadRevision
        let shown = sources, shownUsage = usageRecords
        persistenceQueue.async { [weak self] in
            guard let records = try? applicationRuntime.listDataSources() else { return }
            let usage = try? applicationRuntime.listDataSourceUsage(limit: 200).compactMap(\.iosUsageRecord)
            let latest = records.compactMap(\.iosURLSource)
            Task { @MainActor [weak self] in
                guard let self, self.reloadRevision == revision else { return }
                if let usage, self.usageRecords == shownUsage, usage != shownUsage { self.usageRecords = usage }
                guard self.sources == shown, latest != shown else { return }
                self.sources = latest
                // Queued after the rows changed, so a later edit is checked against the row it was made on.
                self.persistenceQueue.async { [weak self] in
                    guard let self else { return }
                    let revisions = Dictionary(records.map { ($0.id, $0.revision) }, uniquingKeysWith: max)
                    self.sourceRevisions = revisions.merging(self.sourceRevisions.filter { revisions[$0.key] != nil }, uniquingKeysWith: max)
                }
                self.notifySourcesUpdated()
            }
        }
    }

    private func loadUsageRecords() {
        usageRecords = ((try? applicationRuntime?.listDataSourceUsage(limit: 200)) ?? [])
            .compactMap(\.iosUsageRecord)
    }

    private func notifySourcesUpdated() {
        NotificationCenter.default.post(name: .nolaCustomSourcesUpdated, object: nil)
    }
}

// MARK: - Supporting Types

/// JSON data response schema
private struct URLDataResponse: Codable {
    let events: [JSONEvent]
    let version: String?
}

private struct JSONEvent: Codable {
    let id: String
    let type: String
    let title: String
    let date: Date
    let description: String?
    let priority: Double?
    let metadata: JSONEventMetadata?
}

private struct JSONEventMetadata: Codable {
    let tags: [String]?
    let location: String?
}

/// Validation result
public enum ValidationResult {
    case success(eventCount: Int, contract: URLDataSourceValidationContract)
    case failure(message: String)
    
    public var isSuccess: Bool {
        if case .success = self { return true }
        return false
    }
}

// MARK: - Errors

public enum URLFetcherError: LocalizedError {
    case sourceRevisionUnavailable
    case tooManySources(max: Int)
    case invalidURL
    case invalidResponse
    case httpError(statusCode: Int)
    case parseError(message: String)
    
    public var errorDescription: String? {
        switch self {
        case .sourceRevisionUnavailable:
            return NSLocalizedString("editor.reopen_required", tableName: "CanonicalDataSourceEditor", value: "Reopen this source before saving so its latest version can be checked.", comment: "Missing editor revision")
        case .tooManySources(let max):
            return L10n.format("url_fetcher.error.limit", max)
        case .invalidURL:
            return NSLocalizedString("autogen.URLFetcherService.87ad1b2c", comment: "AUTOGEN")
        case .invalidResponse:
            return NSLocalizedString("autogen.URLFetcherService.0d43d6d8", comment: "AUTOGEN")
        case .httpError(let code):
            switch code {
            case 401, 403: return L10n.format("url_fetcher.error.http.access", code)
            case 404, 410: return L10n.format("url_fetcher.error.http.missing", code)
            case 429, 500...599: return L10n.format("url_fetcher.error.http.retry", code)
            default: return L10n.format("url_fetcher.error.http.other", code)
            }
        case .parseError(let message):
            return message
        }
    }
}

/// Bounds the decoded HTTP body before parsers or previews can retain it.
/// Content-Length is only an early rejection hint; streamed bytes remain authoritative.
nonisolated enum IOSBoundedDataSourceBody {
    static let maximumBytes = 1_048_576

    static func load(_ request: URLRequest, using session: URLSession) async throws -> (Data, URLResponse) {
        let (bytes, response) = try await session.bytes(for: request)
        defer { bytes.task.cancel() }
        let data = try await collect(bytes, advertisedLength: response.expectedContentLength)
        return (data, response)
    }

    static func collect<Body: AsyncSequence>(
        _ bytes: Body,
        advertisedLength: Int64 = -1,
        limit: Int = maximumBytes
    ) async throws -> Data where Body.Element == UInt8, Body.AsyncIterator: SendableMetatype {
        guard limit >= 0, advertisedLength <= Int64(limit) else {
            throw URLError(.dataLengthExceedsMaximum)
        }
        try Task.checkCancellation()
        var body = Data()
        body.reserveCapacity(min(limit, 65_536))
        var iterator = bytes.makeAsyncIterator()
        while let byte = try await IOSHTTPByteIterator.next(&iterator) {
            guard body.count < limit else {
                throw URLError(.dataLengthExceedsMaximum)
            }
            if body.count % 65_536 == 0 { try Task.checkCancellation() }
            body.append(byte)
        }
        try Task.checkCancellation()
        return body
    }
}

nonisolated struct IOSCanonicalReadableSource {
    let source: URLDataSource
    let authorization: IOSCanonicalDataSourceAuthorization
    let selection: IOSCanonicalDataSourceContextSelection
    let events: [RawEvent]
}

extension URLFetcherService {
    /// Refresh only the selected source. Every suspension can invalidate its selection.
    func canonicalQuerySource(id: String, conversationID: String, disclosesToCloud: Bool,
                              offset: Int, limit: Int, matches: @escaping @Sendable (RawEvent) -> Bool) async throws -> IOSCanonicalReadableSource {
        func snapshot() async throws -> (IOSCanonicalDataSourceContextSelection, IOSCanonicalDataSource, URLDataSource) {
            try Task.checkCancellation()
            let state = try await canonicalContextSnapshot(conversationID: conversationID, disclosesToCloud: disclosesToCloud)
            guard let selection = state.selections.first(where: { $0.sourceID == id && $0.enabled }),
                  let record = state.records.first(where: { $0.id == id && $0.revision == selection.sourceRevision }),
                  let source = record.iosURLSource, source.id.uuidString == id else {
                throw IOSApplicationRuntimeError.invalidResponse
            }
            return (selection, record, source)
        }
        var (selection, record, source) = try await snapshot()
        if selection.shouldRefresh {
            _ = try await refreshCanonicalSource(from: source)
            (selection, record, source) = try await snapshot()
        }
        guard selection.usable else { throw IOSApplicationRuntimeError.invalidResponse }
        let events: [RawEvent]
        if selection.reason == .readyEmpty {
            events = []
        } else {
            guard selection.schemaVersion == 1, let reference = selection.contentReference else {
                throw IOSApplicationRuntimeError.invalidResponse
            }
            events = try await readCanonicalContextContent(reference, offset: offset, limit: limit, matches: matches)
        }
        guard try await snapshot().0 == selection else { throw IOSApplicationRuntimeError.invalidResponse }
        return .init(source: source, authorization: record.authorization, selection: selection, events: events)
    }

    private func canonicalContextSnapshot(conversationID: String, disclosesToCloud: Bool) async throws -> (records: [IOSCanonicalDataSource], selections: [IOSCanonicalDataSourceContextSelection]) {
        try await withCheckedThrowingContinuation { continuation in
            persistenceQueue.async { [self] in
                do {
                    guard let applicationRuntime else { throw IOSApplicationRuntimeError.applicationUnavailable }
                    let records = try applicationRuntime.listDataSources()
                    let selections = try applicationRuntime.resolveDataSources(conversationID: conversationID, nowMs: Int64(Date().timeIntervalSince1970 * 1_000), disclosesToCloud: disclosesToCloud)
                    continuation.resume(returning: (records, selections))
                } catch { continuation.resume(throwing: error) }
            }
        }
    }

    private func readCanonicalContextContent(_ reference: IOSCanonicalDataSourceContentReference, offset: Int, limit: Int,
                                             matches: @escaping @Sendable (RawEvent) -> Bool) async throws -> [RawEvent] {
        try await withCheckedThrowingContinuation { continuation in
            persistenceQueue.async { [self] in
                do {
                    guard let applicationRuntime,
                          reference.mimeType == "application/json",
                          reference.byteCount <= 8 * 1_048_576,
                          UUID(uuidString: reference.contentVersion) != nil,
                          let url = URL(string: reference.uri), url.isFileURL,
                          url.lastPathComponent == reference.contentVersion + ".json",
                          url.resolvingSymlinksInPath().deletingLastPathComponent() == applicationRuntime.dataSourceContentDirectory.resolvingSymlinksInPath() else {
                        throw IOSApplicationRuntimeError.invalidResponse
                    }
                    let handle = try FileHandle(forReadingFrom: url)
                    defer { try? handle.close() }
                    var data = Data()
                    while let chunk = try handle.read(upToCount: 65_536), !chunk.isEmpty {
                        guard data.count + chunk.count <= 8 * 1_048_576 else { throw URLError(.dataLengthExceedsMaximum) }
                        data.append(chunk)
                    }
                    guard UInt64(data.count) == reference.byteCount else { throw IOSApplicationRuntimeError.invalidResponse }
                    let decoder = JSONDecoder()
                    decoder.dateDecodingStrategy = .deferredToDate
                    let events = try decoder.decode([RawEvent].self, from: data)
                    // Search the entire verified artifact before paging. One extra match indicates another page.
                    let bounded = Array(events.lazy.filter(matches).dropFirst(offset).prefix(limit + 1))
                    continuation.resume(returning: bounded)
                } catch { continuation.resume(throwing: error) }
            }
        }
    }
}
