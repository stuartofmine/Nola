// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Provides the macOS Application port backed by the Nola service protocol.

import Foundation

#if canImport(NolaCore)
import NolaCore
#endif

nonisolated enum MacApplicationPortError: LocalizedError, Equatable {
    case serviceUnavailable, invalidResponse, rejected(String)
    var errorDescription: String? {
        switch self {
        case .serviceUnavailable: String(localized: "The Nola application service is unavailable.")
        case .invalidResponse: String(localized: "The Nola application service returned an invalid response.")
        case let .rejected(message): AppleMainExpertDispatchRejection(rawValue: message)?.localizedDescription ?? message
        }
    }
}

typealias MacCanonicalProductSetting = AppleCanonicalProductSetting

nonisolated struct MacCanonicalSemanticMemoryRecord: Codable, Equatable, Sendable {
    let id, scope, kind, content: String; let summary, sensitivity: String?
    let namespace, retention, provenance: MacCanonicalJSONValue
    let tags, supersedes: [String]; let confidence, importance: Double
}

typealias MacCanonicalConversationPlan = AppleInspectorProgress.Plan

nonisolated struct MacPluginPageSummary: Codable, Identifiable, Equatable, Sendable {
    let id, pluginId, title, renderMode: String
    let titleI18n: [String: String]; let icon, url: String?
    let defaultPinned, keepAlive: Bool; let order: Int; let permissions: [String]; let dshCliAvailable: Bool?

    nonisolated private struct SidebarMeta: Decodable {
        let defaultPinned, pinned: Bool?; let order: Int?
        private enum CodingKeys: String, CodingKey { case defaultPinned = "default_pinned", pinned, order }
    }
    private enum SidebarDecodeKey: String, CodingKey { case sidebar }
    private enum CodingKeys: String, CodingKey {
        case id, title, icon, order, permissions, url
        case pluginId = "plugin_id", titleI18n = "title_i18n", renderMode = "render_mode"
        case defaultPinned = "default_pinned", keepAlive = "keep_alive", dshCliAvailable = "dsh_cli_available"
    }

    init(id: String, pluginId: String, title: String, titleI18n: [String: String] = [:], icon: String? = nil, renderMode: String = "html", defaultPinned: Bool = true, order: Int = 0, keepAlive: Bool = true, permissions: [String] = [], url: String? = nil, dshCliAvailable: Bool? = nil) {
        self.id = id; self.pluginId = pluginId; self.title = title; self.titleI18n = titleI18n
        self.icon = icon; self.renderMode = renderMode; self.defaultPinned = defaultPinned; self.order = order
        self.keepAlive = keepAlive; self.permissions = permissions; self.url = url; self.dshCliAvailable = dshCliAvailable
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let sc = try decoder.container(keyedBy: SidebarDecodeKey.self)
        let sidebar = try sc.decodeIfPresent(SidebarMeta.self, forKey: .sidebar)
        id = try c.decode(String.self, forKey: .id)
        pluginId = try c.decodeIfPresent(String.self, forKey: .pluginId) ?? id
        title = try c.decodeIfPresent(String.self, forKey: .title) ?? id
        titleI18n = try c.decodeIfPresent([String: String].self, forKey: .titleI18n) ?? [:]
        icon = try c.decodeIfPresent(String.self, forKey: .icon)
        renderMode = try c.decodeIfPresent(String.self, forKey: .renderMode) ?? "html"
        defaultPinned = try sidebar?.pinned ?? sidebar?.defaultPinned ?? c.decodeIfPresent(Bool.self, forKey: .defaultPinned) ?? true
        order = try sidebar?.order ?? c.decodeIfPresent(Int.self, forKey: .order) ?? 0
        keepAlive = try c.decodeIfPresent(Bool.self, forKey: .keepAlive) ?? true
        permissions = try c.decodeIfPresent([String].self, forKey: .permissions) ?? []
        url = try c.decodeIfPresent(String.self, forKey: .url)
        dshCliAvailable = try c.decodeIfPresent(Bool.self, forKey: .dshCliAvailable)
    }

    func localizedTitle(localeIdentifier: String = Locale.preferredLanguages.first ?? Locale.current.identifier) -> String {
        guard !titleI18n.isEmpty else { return title }
        let normalized = localeIdentifier.replacingOccurrences(of: "_", with: "-")
        if let exact = titleI18n[normalized], !exact.isEmpty { return exact }
        let lower = normalized.lowercased()
        let zhKey = (lower.hasPrefix("zh-hant") || lower.hasPrefix("zh-tw") || lower.hasPrefix("zh-hk") || lower.hasPrefix("zh-mo")) ? "zh-Hant" : (lower.hasPrefix("zh") ? "zh-Hans" : nil)
        if let zhKey, let value = titleI18n[zhKey], !value.isEmpty { return value }
        if let base = normalized.split(separator: "-").first.map(String.init),
           let value = titleI18n[base] ?? titleI18n[base.lowercased()], !value.isEmpty { return value }
        return titleI18n["en"].flatMap { $0.isEmpty ? nil : $0 } ?? title
    }

    var resolvedSymbolName: String {
        let trimmed = icon?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return trimmed.isEmpty ? "puzzlepiece.extension" : trimmed
    }

    var modeBadgeLabel: String {
        switch renderMode.lowercased() {
        case "dsh_cordis": return "DSH"; case "a2ui": return "A2UI"; case "local_service": return "LOCAL"; default: return "HTML"
        }
    }
}

nonisolated struct MacPluginPageDocument: Codable, Identifiable, Equatable, Sendable {
    let id, pluginId, title, renderMode: String; let html, url: String?; let dshCliAvailable: Bool?
    let a2ui: MacCanonicalJSONValue?

    private enum CodingKeys: String, CodingKey {
        case id, title, html, url, a2ui
        case pluginId = "plugin_id", renderMode = "render_mode", dshCliAvailable = "dsh_cli_available"
    }

    init(id: String, pluginId: String = "", title: String = "", renderMode: String = "html", html: String? = nil, url: String? = nil, dshCliAvailable: Bool? = nil, a2ui: MacCanonicalJSONValue? = nil) {
        self.id = id; self.pluginId = pluginId; self.title = title; self.renderMode = renderMode
        self.html = html; self.url = url; self.dshCliAvailable = dshCliAvailable; self.a2ui = a2ui
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        pluginId = try c.decodeIfPresent(String.self, forKey: .pluginId) ?? ""
        title = try c.decodeIfPresent(String.self, forKey: .title) ?? ""
        renderMode = try c.decodeIfPresent(String.self, forKey: .renderMode) ?? "html"
        html = try c.decodeIfPresent(String.self, forKey: .html)
        url = try c.decodeIfPresent(String.self, forKey: .url)
        dshCliAvailable = try c.decodeIfPresent(Bool.self, forKey: .dshCliAvailable)
        a2ui = try? c.decodeIfPresent(MacCanonicalJSONValue.self, forKey: .a2ui)
    }
}

typealias MacCanonicalDataSourceKind = AppleCanonicalDataSourceKind

nonisolated extension AppleCanonicalDataSourceKind {
    var symbolName: String {
        switch self {
        case .localFile: "doc.text"
        case .localFolder, .directory: "folder"
        case .http, .web: "network"
        case .rss: "dot.radiowaves.up.forward"
        case .sqlite, .database: "cylinder.split.1x2"
        case .git: "chevron.left.forwardslash.chevron.right"
        case .imap: "envelope.fill"
        case .platform: "square.stack.3d.up"
        case .mcp: "puzzlepiece.extension"
        case .custom: "tray.full"
        }
    }

    var displayTitle: String {
        switch self {
        case .localFile: String(localized: "mac.data_sources.kind.local_file", defaultValue: "Local File")
        case .localFolder, .directory: String(localized: "mac.data_sources.kind.local_folder", defaultValue: "Local Folder")
        case .http, .web: "HTTP / HTTPS"
        case .rss: String(localized: "mac.data_sources.kind.rss", defaultValue: "RSS / Atom feed")
        case .sqlite: String(localized: "mac.data_sources.kind.sqlite", defaultValue: "Local SQLite database")
        case .git: String(localized: "mac.data_sources.kind.git", defaultValue: "Local Git repository")
        case .imap: String(localized: "mac.data_sources.kind.imap", defaultValue: "Email (Gmail / IMAP)")
        case .platform: String(localized: "mac.data_sources.kind.platform", defaultValue: "Platform")
        case .database: String(localized: "mac.data_sources.kind.database", defaultValue: "Database")
        case .mcp: "MCP"
        case .custom: String(localized: "mac.data_sources.kind.custom", defaultValue: "Custom")
        }
    }

    var locationPlaceholder: String {
        switch self {
        case .localFile: "~/Documents/notes.json"
        case .localFolder, .directory: "~/Documents/notes"
        case .http, .web: "https://example.com/data.json"
        case .rss: "https://example.com/feed.xml"
        case .sqlite, .database: "~/data/app.sqlite"
        case .git: "~/Projects/my-repo"
        case .imap: "imap.gmail.com:993"
        case .platform, .mcp, .custom: ""
        }
    }

    var locationHint: String {
        switch self {
        case .localFile, .localFolder, .directory: String(localized: "mac.data_sources.form.local_hint", defaultValue: "Reads local files or folders inside authorized paths for retrieval.")
        case .http, .web: String(localized: "mac.data_sources.form.http_hint", defaultValue: "Fetches JSON, text, or HTML from an HTTP/HTTPS endpoint.")
        case .rss: String(localized: "mac.data_sources.form.rss_hint", defaultValue: "Fetches RSS/Atom XML items with full-text RAG indexing.")
        case .sqlite, .database: String(localized: "mac.data_sources.form.sqlite_hint", defaultValue: "Opens local .db/.sqlite read-only to index table schemas and sample rows.")
        case .git: String(localized: "mac.data_sources.form.git_hint", defaultValue: "Indexes repository documents and recent Git commit history for RAG.")
        case .imap: String(localized: "mac.data_sources.form.imap_hint", defaultValue: "Read-only IMAP (Gmail App Password, Outlook, iCloud, QQ, 163). Passwords stay in the encrypted local Vault; OTP codes and password-reset links are automatically redacted before reaching AI.")
        case .platform, .mcp, .custom: ""
        }
    }
}

typealias MacCanonicalDataSourceLocationKind = AppleCanonicalDataSourceLocationKind
typealias MacCanonicalDataSourceConfiguration = AppleCanonicalDataSourceConfiguration
typealias MacCanonicalDataSourceAuthorizationState = AppleCanonicalDataSourceAuthorizationState
typealias MacCanonicalDataSourceAuthorization = AppleCanonicalDataSourceAuthorization
typealias MacCanonicalDataSourceFreshnessPolicy = AppleCanonicalDataSourceFreshnessPolicy
typealias MacCanonicalDataSourceLifecycle = AppleCanonicalDataSourceLifecycle
typealias MacCanonicalDataSourceValidationStatus = AppleCanonicalDataSourceValidationStatus
typealias MacCanonicalDataSourceValidation = AppleCanonicalDataSourceValidation
typealias MacCanonicalDataSource = AppleCanonicalDataSource
typealias MacCanonicalDataSourceDraft = AppleCanonicalDataSourceDraft
typealias MacCanonicalDataSourceConfigurationUpdate = AppleCanonicalDataSourceConfigurationUpdate
typealias MacCanonicalDataSourceOverride = AppleCanonicalDataSourceOverride

nonisolated struct MacCanonicalDataSourceUsageInput: Codable, Equatable, Sendable {
    let id, sourceID, sourceTitle, consumer, purpose: String; let conversationID: String?
    let disclosedToCloud: Bool; let metadata: [String: MacCanonicalJSONValue]; let usedAtMs: Int64
    private enum CodingKeys: String, CodingKey {
        case id, consumer, purpose, metadata, sourceID = "source_id", sourceTitle = "source_title"
        case conversationID = "conversation_id", disclosedToCloud = "disclosed_to_cloud", usedAtMs = "used_at_ms"
    }
}

nonisolated struct MacCanonicalRunTerminal: Decodable, Equatable, Sendable {
    enum Status: String, Decodable, Sendable { case sealed }
    let conversationID, runID, assistantMessageID, resultDigest: String
    let status: Status; let result: MacRunResult; let completedAtMs: Int64
    private enum CodingKeys: String, CodingKey {
        case conversationID = "conversation_id", runID = "run_id", assistantMessageID = "assistant_message_id"
        case status, completedAtMs = "completed_at_ms", result, resultDigest = "result_digest"
    }
}

typealias MacExportBodyField = AppleExportBodyField
typealias MacCanonicalPartOwner = AppleCanonicalPartOwner
// A backup preserves this claim, never the Core-owned provenance authority.
typealias MacPartDerivation = ApplePartDerivation

nonisolated struct MacStoredPartDerivation: Codable, Equatable, Sendable {
    enum Provenance: String, Codable, Sendable {
        case localBranch = "local_branch", replica, archive
    }
    let derivation: MacPartDerivation
    let provenance: Provenance
}

nonisolated struct MacConversationExportPage: Codable, Sendable {
    struct Header: Codable, Equatable, Sendable {
        let id, title: String; let revision, createdAtMs, updatedAtMs: Int64; let settingsJSON: String?
        enum CodingKeys: String, CodingKey { case id, title, revision, createdAtMs = "created_at_ms", updatedAtMs = "updated_at_ms", settingsJSON = "settings_json" }
    }
    struct Part: Codable, Sendable {
        let id, kind, state: String; let ordinal, createdAtMs, updatedAtMs: Int64
        let contentDigest: String?; let contentTextUTF8Bytes: UInt64; let contentJSONUTF8Bytes: UInt64?; let hasDerivation: Bool
        enum CodingKeys: String, CodingKey {
            case id, kind, ordinal, state, hasDerivation = "has_derivation", contentDigest = "content_digest"
            case createdAtMs = "created_at_ms", updatedAtMs = "updated_at_ms"
            case contentTextUTF8Bytes = "content_text_utf8_bytes", contentJSONUTF8Bytes = "content_json_utf8_bytes"
        }
        init(id: String, kind: String, ordinal: Int64, state: String, contentDigest: String?, createdAtMs: Int64, updatedAtMs: Int64, contentTextUTF8Bytes: UInt64, contentJSONUTF8Bytes: UInt64?, hasDerivation: Bool = false) {
            self.id = id; self.kind = kind; self.ordinal = ordinal; self.state = state; self.contentDigest = contentDigest
            self.createdAtMs = createdAtMs; self.updatedAtMs = updatedAtMs; self.contentTextUTF8Bytes = contentTextUTF8Bytes
            self.contentJSONUTF8Bytes = contentJSONUTF8Bytes; self.hasDerivation = hasDerivation
        }
    }
    struct Message: Codable, Sendable {
        let id, role, status: String; let runID: String?; let ordinal, createdAtMs: Int64; let completedAtMs: Int64?; let parts: [Part]
        enum CodingKeys: String, CodingKey { case id, role, status, ordinal, parts, runID = "run_id", createdAtMs = "created_at_ms", completedAtMs = "completed_at_ms" }
    }
    let conversation: Header; let messages: [Message]; let nextOrdinal: Int64?; let hasMore: Bool
    enum CodingKeys: String, CodingKey { case conversation, messages, nextOrdinal = "next_ordinal", hasMore = "has_more" }
}

nonisolated struct MacConversationExportRange: Decodable, Sendable {
    let conversationID, messageID, partID: String; let field: MacExportBodyField
    let revision: Int64; let offsetBytes, nextOffsetBytes, totalUTF8Bytes: UInt64; let text: String; let endOfContent: Bool
    enum CodingKeys: String, CodingKey {
        case field, revision, text, conversationID = "conversation_id", messageID = "message_id", partID = "part_id"
        case offsetBytes = "offset_bytes", nextOffsetBytes = "next_offset_bytes", totalUTF8Bytes = "total_utf8_bytes", endOfContent = "end_of_content"
    }
}

typealias MacCanonicalConversationMessage = AppleCanonicalConversationMessage

nonisolated enum MacConversationTitleSource: String, Codable {
    case automatic
    case firstMessage = "first_message"
    case user
}

typealias MacCanonicalConversation = AppleCanonicalConversation

/// Versioned, UI-neutral conversation projection materialized by the Rust
/// application layer. The Mac client decodes this contract strictly and never
/// reconstructs it from Host events or diagnostic traces.
/// A display identity only. It neither exposes a Host path nor authorizes a read.
typealias MacCanonicalToolFullOutput = AppleConversationProjectionV1.FullOutput
extension MacCoreSourceLocation: AppleSourceLocationFields {}

nonisolated enum MacCoreTextReview: String, Codable, Hashable, Sendable {
    case pending, approved, rejected, interrupted
}

nonisolated struct MacCanonicalConversationProjectionV1: Decodable, Equatable, Sendable {
    let contractVersion: UInt32
    let conversationID: String
    let revision: UInt64
    let title: String
    let messages: [Message]
    let activeRun: RunActivity?
    let surface: Surface
    let contextUsage: ContextUsage

    typealias Message = AppleConversationProjectionV1.Message<Part>
    typealias Role = AppleConversationProjectionV1.Role
    typealias MessageState = AppleConversationProjectionV1.MessageState

    typealias ActivityState = AppleConversationProjectionV1.ActivityState

    typealias TextPart = AppleConversationProjectionV1.TextPart<MacCoreTextReview>
    typealias ReasoningPart = AppleConversationProjectionV1.ReasoningPart
    typealias ToolExecutionSource = AppleConversationProjectionV1.ToolExecutionSource
    typealias CodeCellIdentity = AppleConversationProjectionV1.CodeCellIdentity
    typealias ToolPart = AppleConversationProjectionV1.ToolPart<MacCoreCapabilityOrigin, MacCoreToolPermission, MacCorePartArtifact>
    typealias AffectedResource = AppleConversationProjectionV1.AffectedResource
    typealias SourcePart = AppleConversationProjectionV1.SourcePart<MacCoreSourceEvidence>
    typealias CitationPart = AppleConversationProjectionV1.CitationPart<MacCoreSourceLocation>

    typealias AttachmentPart = AppleConversationProjectionV1.AttachmentPart

    struct TaskPart: Decodable, Equatable, Sendable {
        let partID, taskID, displayKey: String; let revision: UInt64; let state: ActivityState
        let progress: Double?; let currentStep, resultRef: String?; let cancelRequested: Bool
        private enum CodingKeys: String, CodingKey {
            case revision, state, progress, partID = "part_id", taskID = "task_id"
            case displayKey = "display_key", currentStep = "current_step", resultRef = "result_ref", cancelRequested = "cancel_requested"
        }
    }

    struct SkillPart: Decodable, Equatable, Sendable {
        let partID, runID, skillID, displayName, mode: String; let revision, elapsedMillis: UInt64
        let state: ActivityState; let modelTurns, toolCalls: UInt32; let resultRef, failure: String?
        private enum CodingKeys: String, CodingKey {
            case revision, mode, state, failure, partID = "part_id", runID = "run_id", skillID = "skill_id"
            case displayName = "display_name", modelTurns = "model_turns", toolCalls = "tool_calls"
            case elapsedMillis = "elapsed_millis", resultRef = "result_ref"
        }
    }

    typealias ModelAttemptFailure = AppleConversationProjectionV1.ModelAttemptFailure
    typealias ModelAttemptPart = AppleConversationProjectionV1.ModelAttemptPart

    struct CompactionPart: Decodable, Equatable, Sendable {
        let partID, summary, sourceFingerprint: String; let revision, originalTokenCount, compactedTokenCount: UInt64
        let sourceItemIDs: [String]
        private enum CodingKeys: String, CodingKey {
            case revision, summary, partID = "part_id", sourceItemIDs = "source_item_ids"
            case sourceFingerprint = "source_fingerprint", retainedItemIDs = "retained_item_ids"
            case originalTokenCount = "original_token_count", compactedTokenCount = "compacted_token_count"
        }
        init(from decoder: Decoder) throws {
            let v = try decoder.container(keyedBy: CodingKeys.self)
            partID = try v.decode(String.self, forKey: .partID); revision = try v.decode(UInt64.self, forKey: .revision)
            summary = try v.decode(String.self, forKey: .summary)
            sourceItemIDs = try v.decodeIfPresent([String].self, forKey: .sourceItemIDs) ?? v.decodeIfPresent([String].self, forKey: .retainedItemIDs) ?? []
            sourceFingerprint = try v.decodeIfPresent(String.self, forKey: .sourceFingerprint) ?? ""
            originalTokenCount = try v.decode(UInt64.self, forKey: .originalTokenCount)
            compactedTokenCount = try v.decode(UInt64.self, forKey: .compactedTokenCount)
        }
    }

    struct ErrorPart: Decodable, Equatable, Sendable {
        let partID, code, displayKey: String; let revision: UInt64; let message: String?; let recoverable: Bool
        private enum CodingKeys: String, CodingKey { case revision, code, message, recoverable, partID = "part_id", displayKey = "display_key" }
    }

    /// Read-only historical data. Never converted into a live tool/permission Part.
    typealias HistoricalProjection = AppleConversationProjectionV1.HistoricalProjection

    struct HistoricalPart: Decodable, Equatable, Sendable {
        let partID: String
        let revision: UInt64
        let projection: HistoricalProjection
        private enum CodingKeys: String, CodingKey { case revision, projection; case partID = "part_id" }
    }

    enum Part: Decodable, Equatable, Sendable, AppleProjectionPartOwnershipCheckable {
        case historical(HistoricalPart), text(TextPart), reasoning(ReasoningPart), tool(ToolPart)
        case source(SourcePart), citation(CitationPart), attachment(AttachmentPart)
        case uiSurface(AppleUISurfacePart), uiAction(AppleUIActionPart<MacCanonicalJSONValue>)
        case task(TaskPart), skill(SkillPart), modelAttempt(ModelAttemptPart), compaction(CompactionPart), error(ErrorPart)

        private enum Kind: String, Decodable {
            case historical, text, reasoning, tool, source, citation, attachment, task, skill, compaction, error
            case modelAttempt = "model_attempt", uiSurface = "ui_surface", uiAction = "ui_action"
        }
        private enum CodingKeys: String, CodingKey { case kind }

        init(from decoder: Decoder) throws {
            switch try decoder.container(keyedBy: CodingKeys.self).decode(Kind.self, forKey: .kind) {
            case .historical: self = .historical(try HistoricalPart(from: decoder))
            case .text: self = .text(try TextPart(from: decoder))
            case .reasoning: self = .reasoning(try ReasoningPart(from: decoder))
            case .tool: self = .tool(try ToolPart(from: decoder))
            case .source: self = .source(try SourcePart(from: decoder))
            case .citation: self = .citation(try CitationPart(from: decoder))
            case .attachment: self = .attachment(try AttachmentPart(from: decoder))
            case .uiSurface: self = .uiSurface(try AppleUISurfacePart(from: decoder))
            case .uiAction: self = .uiAction(try AppleUIActionPart(from: decoder))
            case .task: self = .task(try TaskPart(from: decoder))
            case .skill: self = .skill(try SkillPart(from: decoder))
            case .modelAttempt: self = .modelAttempt(try ModelAttemptPart(from: decoder))
            case .compaction: self = .compaction(try CompactionPart(from: decoder))
            case .error: self = .error(try ErrorPart(from: decoder))
            }
        }

        var partID: String {
            switch self {
            case .historical(let v): v.partID; case .text(let v): v.partID; case .reasoning(let v): v.partID
            case .tool(let v): v.partID; case .source(let v): v.partID; case .citation(let v): v.partID
            case .attachment(let v): v.partID; case .uiSurface(let v): v.partID; case .uiAction(let v): v.partID
            case .task(let v): v.partID; case .skill(let v): v.partID; case .modelAttempt(let v): v.partID
            case .compaction(let v): v.partID; case .error(let v): v.partID
            }
        }

        func matchesMessageOwner(_ messageID: String) -> Bool {
            guard case .tool(let tool) = self, let fullOutput = tool.fullOutput else { return true }
            return fullOutput.messageID == messageID && fullOutput.partID == tool.partID && fullOutput.toolCallID == tool.toolCallID
        }
    }

    typealias RunActivity = AppleConversationProjectionV1.RunActivity
    typealias Surface = AppleConversationProjectionV1.Surface

    struct ContextUsage: Codable, Equatable, Sendable {
        struct ContextBreakdown: Codable, Equatable, Hashable, Sendable {
            let systemTokens, toolsTokens, memoryTokens, historyTokens, outputReservedTokens, remainingTokens, contextWindowTokens: UInt64
            private enum CodingKeys: String, CodingKey {
                case systemTokens = "system_tokens", toolsTokens = "tools_tokens", memoryTokens = "memory_tokens"
                case historyTokens = "history_tokens", outputReservedTokens = "output_reserved_tokens"
                case remainingTokens = "remaining_tokens", contextWindowTokens = "context_window_tokens"
            }
            init(systemTokens: UInt64 = 0, toolsTokens: UInt64 = 0, memoryTokens: UInt64 = 0, historyTokens: UInt64 = 0, outputReservedTokens: UInt64 = 0, remainingTokens: UInt64 = 0, contextWindowTokens: UInt64 = 0) {
                self.systemTokens = systemTokens; self.toolsTokens = toolsTokens; self.memoryTokens = memoryTokens
                self.historyTokens = historyTokens; self.outputReservedTokens = outputReservedTokens
                self.remainingTokens = remainingTokens; self.contextWindowTokens = contextWindowTokens
            }
            init(from decoder: Decoder) throws {
                let c = try decoder.container(keyedBy: CodingKeys.self)
                systemTokens = try c.decodeIfPresent(UInt64.self, forKey: .systemTokens) ?? 0
                toolsTokens = try c.decodeIfPresent(UInt64.self, forKey: .toolsTokens) ?? 0
                memoryTokens = try c.decodeIfPresent(UInt64.self, forKey: .memoryTokens) ?? 0
                historyTokens = try c.decodeIfPresent(UInt64.self, forKey: .historyTokens) ?? 0
                outputReservedTokens = try c.decodeIfPresent(UInt64.self, forKey: .outputReservedTokens) ?? 0
                remainingTokens = try c.decodeIfPresent(UInt64.self, forKey: .remainingTokens) ?? 0
                contextWindowTokens = try c.decodeIfPresent(UInt64.self, forKey: .contextWindowTokens) ?? 0
            }
        }
        var conversationCacheUsage: MacConversationCacheUsage? = nil
        var cacheUsage: MacPromptCacheUsage? = nil; var cacheHitRate: Double? = nil
        var contextBreakdown: ContextBreakdown? = nil
        var measurement: MacContextMeasurement? = nil; var promptCacheMeasurement: MacContextMeasurement? = nil
        var promptCacheDiagnostic: MacPromptCacheDiagnostic? = nil
        let usedTokens, windowTokens, promptTokenLimit, measuredAtRevision: UInt64; let estimated: Bool
        private enum CodingKeys: String, CodingKey {
            case measurement, estimated, cacheUsage = "cache_usage", conversationCacheUsage = "conversation_cache_usage"
            case cacheHitRate = "cache_hit_rate", contextBreakdown = "context_breakdown"
            case promptCacheMeasurement = "prompt_cache_measurement", promptCacheDiagnostic = "prompt_cache_diagnostic"
            case usedTokens = "used_tokens", windowTokens = "context_window_tokens"
            case promptTokenLimit = "prompt_token_limit", measuredAtRevision = "measured_at_revision"
        }
    }

    private enum CodingKeys: String, CodingKey {
        case revision, title, messages, surface, contractVersion = "contract_version"
        case conversationID = "conversation_id", activeRun = "active_run", contextUsage = "context_usage"
    }
}

extension AppleConversationProjectionV1 {
    typealias StructuredValue = MacCanonicalJSONValue
}

extension AppleConversationProjectionV1.HistoricalProjection {
    /// Chat text remains readable when an older structured envelope cannot
    /// be interpreted. The canonical text preview is an owner-bound Store
    /// read, so the unsupported envelope can remain available in details.
    nonisolated var visibleText: String? {
        if canonicalKind == "ui_action" { return uiActionSummary }
        return decodedText ?? (canonicalKind == "text" ? canonicalText?.text : nil)
    }
    nonisolated var statusLabel: String {
        let label = String(localized: "Historical content", table: "Chat")
        return "\(label) · \(canonicalKind) · \(status.state.rawValue)" + ((status.code ?? status.reason).map { " · \($0)" } ?? "") + (canonicalText.map { "\n" + $0.text } ?? "")
    }
}

/// A projection and the journal position from the same canonical read.
nonisolated struct MacCanonicalConversationSnapshot: Sendable {
    let projection: MacCanonicalConversationProjectionV1
    let sequence: UInt64
}

/// History position and event position are separate. Reading a window does
/// not acknowledge events on any existing subscription.
nonisolated struct MacCanonicalConversationWindow: Decodable, Sendable {
    nonisolated struct DeferredTextPart: Codable, Hashable, Sendable {
        let messageID, partID: String; let isFinal, canReadOriginal: Bool; let totalUTF8Bytes, previewUTF8Bytes: UInt64
        private enum CodingKeys: String, CodingKey, CaseIterable {
            case messageID = "message_id", partID = "part_id", isFinal = "is_final", canReadOriginal = "can_read_original"
            case totalUTF8Bytes = "total_utf8_bytes", previewUTF8Bytes = "preview_utf8_bytes"
        }
        private struct AnyKey: CodingKey {
            let stringValue: String; let intValue: Int? = nil
            init?(stringValue: String) { self.stringValue = stringValue }
            init?(intValue: Int) { nil }
        }
        init(from decoder: Decoder) throws {
            let keys = try decoder.container(keyedBy: AnyKey.self)
            guard Set(keys.allKeys.map(\.stringValue)) == Set(CodingKeys.allCases.map(\.rawValue)) else {
                throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Deferred text requires its exact canonical metadata fields"))
            }
            let v = try decoder.container(keyedBy: CodingKeys.self)
            messageID = try v.decode(String.self, forKey: .messageID); partID = try v.decode(String.self, forKey: .partID)
            isFinal = try v.decode(Bool.self, forKey: .isFinal); canReadOriginal = try v.decode(Bool.self, forKey: .canReadOriginal)
            totalUTF8Bytes = try v.decode(UInt64.self, forKey: .totalUTF8Bytes); previewUTF8Bytes = try v.decode(UInt64.self, forKey: .previewUTF8Bytes)
            guard !messageID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                throw DecodingError.dataCorruptedError(forKey: .messageID, in: v, debugDescription: "Deferred text requires a canonical message identity")
            }
            guard !partID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                throw DecodingError.dataCorruptedError(forKey: .partID, in: v, debugDescription: "Deferred text requires a canonical Part identity")
            }
            guard totalUTF8Bytes > previewUTF8Bytes else {
                throw DecodingError.dataCorruptedError(forKey: .previewUTF8Bytes, in: v, debugDescription: "Deferred text preview must be shorter than its original body")
            }
            guard !canReadOriginal || isFinal else {
                throw DecodingError.dataCorruptedError(forKey: .canReadOriginal, in: v, debugDescription: "Unversioned original text requires a final Part")
            }
        }
    }
    struct StreamOwner: Codable, Equatable, Sendable {
        enum Execution: Codable, Equatable, Sendable {
            case modelAttempt(attemptID: String), delegatedInvocation(invocationID: String)
            private enum CodingKeys: String, CodingKey { case type, attemptID = "attempt_id", invocationID = "invocation_id" }
            init(from decoder: Decoder) throws {
                let v = try decoder.container(keyedBy: CodingKeys.self)
                switch try v.decode(String.self, forKey: .type) {
                case "model_attempt":
                    guard !v.contains(.invocationID) else { throw DecodingError.dataCorruptedError(forKey: .invocationID, in: v, debugDescription: "Model ownership cannot contain invocation identity") }
                    self = .modelAttempt(attemptID: try v.decode(String.self, forKey: .attemptID))
                case "delegated_invocation":
                    guard !v.contains(.attemptID) else { throw DecodingError.dataCorruptedError(forKey: .attemptID, in: v, debugDescription: "Delegated ownership cannot contain attempt identity") }
                    self = .delegatedInvocation(invocationID: try v.decode(String.self, forKey: .invocationID))
                default: throw DecodingError.dataCorruptedError(forKey: .type, in: v, debugDescription: "Unknown execution owner")
                }
            }
            func encode(to encoder: Encoder) throws {
                var v = encoder.container(keyedBy: CodingKeys.self)
                switch self {
                case .modelAttempt(let id): try v.encode("model_attempt", forKey: .type); try v.encode(id, forKey: .attemptID)
                case .delegatedInvocation(let id): try v.encode("delegated_invocation", forKey: .type); try v.encode(id, forKey: .invocationID)
                }
            }
        }
        let messageID, partID, runID: String; let execution: Execution
        private enum CodingKeys: String, CodingKey { case messageID = "message_id", partID = "part_id", runID = "run_id", execution }
    }

    let projection: MacCanonicalConversationProjectionV1; let streamOwners: [StreamOwner]?
    let assistantJournalHeads: [MacAssistantJournalCursor]; let eventSequence, totalMessageCount: UInt64
    let beforeOrdinal: Int64?; let hasMore: Bool; let deferredTextParts: [DeferredTextPart]
    private enum CodingKeys: String, CodingKey {
        case projection, streamOwners = "stream_owners", assistantJournalHeads = "assistant_journal_heads"
        case eventSequence = "event_sequence", totalMessageCount = "total_message_count"
        case beforeOrdinal = "before_ordinal", hasMore = "has_more", deferredTextParts = "deferred_text_parts"
    }
    init(from decoder: Decoder) throws {
        let v = try decoder.container(keyedBy: CodingKeys.self)
        projection = try v.decode(MacCanonicalConversationProjectionV1.self, forKey: .projection)
        streamOwners = try v.decode([StreamOwner]?.self, forKey: .streamOwners)
        assistantJournalHeads = try v.decode([MacAssistantJournalCursor].self, forKey: .assistantJournalHeads)
        eventSequence = try v.decode(UInt64.self, forKey: .eventSequence); totalMessageCount = try v.decode(UInt64.self, forKey: .totalMessageCount)
        beforeOrdinal = try v.decodeIfPresent(Int64.self, forKey: .beforeOrdinal); hasMore = try v.decode(Bool.self, forKey: .hasMore)
        deferredTextParts = try v.decode([DeferredTextPart].self, forKey: .deferredTextParts)
    }
}

nonisolated struct MacCanonicalTextRange: Decodable, Sendable {
    let conversationID, messageID, partID: String; let offsetBytes, nextOffsetBytes, totalUTF8Bytes: UInt64; let text: String; let endOfContent: Bool
    private enum CodingKeys: String, CodingKey {
        case conversationID = "conversation_id", messageID = "message_id", partID = "part_id", text
        case offsetBytes = "offset_bytes", nextOffsetBytes = "next_offset_bytes", totalUTF8Bytes = "total_utf8_bytes", endOfContent = "end_of_content"
    }
}

/// Core-owned session read model. Projection payloads remain encoded here so
/// platform presentation types do not become part of the Store ABI.
nonisolated struct MacCanonicalSessionProjection: Decodable, Sendable {
    let conversationID, source: String; let sourceHostID: String?; let storeRevision: Int64
    let coreRevision, eventCursor, capabilityCatalogRevision, checkpointCreatedAtMs: UInt64
    let conversationProjection, taskProjection, goalProjection, memoryProjection: Data
    let memoryRuntimeProjection, skillRuntimeProjection, permissionProjection, permissionRuleSet: Data
    let contextUsage: MacCanonicalContextUsage

    private enum CodingKeys: String, CodingKey {
        case source, conversationID = "conversation_id", sourceHostID = "source_host_id", storeRevision = "store_revision"
        case coreRevision = "core_revision", eventCursor = "event_cursor", capabilityCatalogRevision = "capability_catalog_revision"
        case checkpointCreatedAtMs = "checkpoint_created_at_ms", conversationProjection = "conversation_projection"
        case taskProjection = "task_projection", goalProjection = "goal_projection", memoryProjection = "memory_projection"
        case memoryRuntimeProjection = "memory_runtime_projection", skillRuntimeProjection = "skill_runtime_projection"
        case permissionProjection = "permission_projection", permissionRuleSet = "permission_rule_set", contextUsage = "context_usage"
    }

    init(from decoder: Decoder) throws {
        let v = try decoder.container(keyedBy: CodingKeys.self)
        conversationID = try v.decode(String.self, forKey: .conversationID)
        source = try v.decodeIfPresent(String.self, forKey: .source) ?? "local"
        sourceHostID = try v.decodeIfPresent(String.self, forKey: .sourceHostID)
        storeRevision = try v.decodeIfPresent(Int64.self, forKey: .storeRevision) ?? 0
        coreRevision = try v.decodeIfPresent(UInt64.self, forKey: .coreRevision) ?? 0
        eventCursor = try v.decodeIfPresent(UInt64.self, forKey: .eventCursor) ?? 0
        capabilityCatalogRevision = try v.decodeIfPresent(UInt64.self, forKey: .capabilityCatalogRevision) ?? 0
        checkpointCreatedAtMs = try v.decodeIfPresent(UInt64.self, forKey: .checkpointCreatedAtMs) ?? 0
        conversationProjection = try Self.encodedJSONIfPresent(v, key: .conversationProjection)
        taskProjection = try Self.encodedJSON(v, key: .taskProjection)
        goalProjection = try Self.encodedJSONIfPresent(v, key: .goalProjection)
        memoryProjection = try Self.encodedJSONIfPresent(v, key: .memoryProjection)
        memoryRuntimeProjection = try Self.encodedJSONIfPresent(v, key: .memoryRuntimeProjection)
        skillRuntimeProjection = try Self.encodedJSONIfPresent(v, key: .skillRuntimeProjection)
        permissionProjection = try Self.encodedJSONIfPresent(v, key: .permissionProjection)
        permissionRuleSet = try Self.encodedJSONIfPresent(v, key: .permissionRuleSet)
        contextUsage = try v.decodeIfPresent(MacCanonicalContextUsage.self, forKey: .contextUsage)
            ?? MacCanonicalContextUsage(usedTokens: 0, contextWindowTokens: 1, promptTokenLimit: 1, usagePercent: 0, usageIsEstimated: true)
    }

    private static func encodedJSON(_ values: KeyedDecodingContainer<CodingKeys>, key: CodingKeys) throws -> Data {
        try JSONEncoder().encode(try values.decode(MacCanonicalJSONValue.self, forKey: key))
    }

    private static func encodedJSONIfPresent(_ values: KeyedDecodingContainer<CodingKeys>, key: CodingKeys) throws -> Data {
        guard let value = try values.decodeIfPresent(MacCanonicalJSONValue.self, forKey: key) else {
            return Data("{}".utf8)
        }
        return try JSONEncoder().encode(value)
    }
}

nonisolated struct MacCanonicalContextUsage: Codable, Equatable, Sendable {
    let usedTokens, contextWindowTokens, promptTokenLimit: Int; let usagePercent: Double; let usageIsEstimated: Bool
    private enum CodingKeys: String, CodingKey {
        case usedTokens = "used_tokens", contextWindowTokens = "context_window_tokens", promptTokenLimit = "prompt_token_limit"
        case usagePercent = "usage_percent", usageIsEstimated = "usage_is_estimated"
    }
}

typealias MacCanonicalJSONValue = AppleCoreJSONValue

nonisolated struct MacCanonicalMessagePartInput: Codable, Equatable, Sendable {
    let id, kind: String; let ordinal: Int64; let state, contentText: String
    let contentJSON, contentDigest: String?; let createdAtMs, updatedAtMs: Int64
}
nonisolated struct MacCanonicalMessageInput: Codable, Equatable, Sendable {
    let id: String; let runID: String?; let role, status: String; let ordinal, createdAtMs: Int64
    let completedAtMs: Int64?; let parts: [MacCanonicalMessagePartInput]
}
nonisolated struct MacCanonicalCreateConversationInput: Codable, Equatable, Sendable {
    let id, title: String; let settingsJSON: String?; let createdAtMs, updatedAtMs: Int64
    var workspaceRoot: String? = nil
}
nonisolated struct MacCanonicalConversationCreation: Codable, Equatable, Sendable {
    let created: Bool; let initialConfigurationRevision: Int64?
    enum CodingKeys: String, CodingKey { case created, initialConfigurationRevision = "initial_configuration_revision" }
}
nonisolated struct MacCanonicalImportConversationTranscriptInput: Codable, Equatable, Sendable {
    let importID, source, conversationID: String; let expectedMessageCount: Int; let messages: [MacCanonicalMessageInput]; let importedAtMs: Int64
}
nonisolated struct MacCanonicalTranscriptImportResult: Codable, Equatable, Sendable {
    let appendedMessageCount, messageCount: Int; let conversationRevision: Int64
    private enum CodingKeys: String, CodingKey { case appendedMessageCount = "appended_message_count", messageCount = "message_count", conversationRevision = "conversation_revision" }
}
nonisolated struct MacCanonicalContextTokenUsage: Codable, Equatable, Sendable {
    let estimated: Int64; let measured: Int64?; let window, promptLimit: Int64
    private enum CodingKeys: String, CodingKey { case estimated, measured, window, promptLimit = "prompt_limit" }
}
nonisolated struct MacCanonicalContextCheckpoint: Codable, Equatable, Sendable {
    let id, conversationID: String; let runID: String?; let modelProfileID, policyVersion: String
    let coveredThroughMessageID: String?; let coveredThroughSequence: Int64?
    let summaryPartID, retainedTailStartMessageID: String?
    let tokenUsage: MacCanonicalContextTokenUsage; let payloadDigest: String; let createdAtMs: Int64
    private enum CodingKeys: String, CodingKey {
        case id, conversationID = "conversation_id", runID = "run_id", modelProfileID = "model_profile_id"
        case policyVersion = "policy_version", coveredThroughMessageID = "covered_through_message_id"
        case coveredThroughSequence = "covered_through_sequence", summaryPartID = "summary_part_id"
        case retainedTailStartMessageID = "retained_tail_start_message_id", tokenUsage = "token_usage"
        case payloadDigest = "payload_digest", createdAtMs = "created_at_ms"
    }
}
nonisolated struct MacCanonicalContextContentReference: Codable, Equatable, Sendable {
    let type: String; let text: String?; let truncated: Bool?; let artifactID, blobID: String?
    private enum CodingKeys: String, CodingKey { case type, text, truncated, artifactID = "artifact_id", blobID = "blob_id" }
}
nonisolated struct MacCanonicalContextProvenance: Codable, Equatable, Sendable {
    let providerID, collectionMethod: String; let sourceRevision: String?; let disclosedToModel: Bool
    private enum CodingKeys: String, CodingKey {
        case providerID = "provider_id", collectionMethod = "collection_method"
        case sourceRevision = "source_revision", disclosedToModel = "disclosed_to_model"
    }
}
nonisolated struct MacCanonicalContextComponent: Codable, Equatable, Sendable {
    let id, checkpointID, kind: String; let sourceID, sourceURI, title, mimeType: String?
    let authorization: String; let observedAtMs, maximumAgeMinutes: Int64?; let freshness: String
    let contentReference: MacCanonicalContextContentReference; let contentDigest: String
    let estimatedTokens: Int64; let provenance: MacCanonicalContextProvenance
    private enum CodingKeys: String, CodingKey {
        case id, kind, title, authorization, freshness, provenance, checkpointID = "checkpoint_id"
        case sourceID = "source_id", sourceURI = "source_uri", mimeType = "mime_type"
        case observedAtMs = "observed_at_ms", maximumAgeMinutes = "maximum_age_minutes"
        case contentReference = "content_reference", contentDigest = "content_digest", estimatedTokens = "estimated_tokens"
    }
}

nonisolated struct MacCanonicalContextCommit: Codable, Equatable, Sendable {
    let checkpoint: MacCanonicalContextCheckpoint
    let components: [MacCanonicalContextComponent]
}

typealias MacCanonicalContextAggregate = MacCanonicalContextCommit

nonisolated struct MacCanonicalPatchConversationMetadataInput: Codable, Equatable, Sendable {
    let conversationID: String
    let expectedRevision: Int64
    let patchJSON: String
    let updatedAtMs: Int64
}

typealias MacConfigurationCommitResult = AppleConfigurationCommitResult

nonisolated extension AppleConfigurationCommitResult {
    func committedSnapshot() throws -> [String: MacCanonicalJSONValue] {
        guard status == .committed, let snapshot else {
            throw MacApplicationPortError.rejected(status == .conflict
                ? "Conversation configuration changed. Your edit is retained; reload before saving."
                : "Conversation is unavailable.")
        }
        return snapshot
    }
}

nonisolated struct MacCanonicalConversationMetadata: Codable, Equatable, Sendable {
    let id: String
    let revision: Int64
    var configurationRevision: Int64? = nil
    let settingsJSON: String?

    private enum CodingKeys: String, CodingKey {
        case id, revision
        case configurationRevision = "configuration_revision"
        case settingsJSON = "settings_json"
    }
}

typealias MacCanonicalConversationSummary = AppleCanonicalConversationSummary

nonisolated enum MacCanonicalPermissionGrantTarget: Codable, Equatable, Sendable {
    case userGlobal, host(id: String), conversation(id: String)
    private enum CodingKeys: String, CodingKey { case type, hostID = "host_id", conversationID = "conversation_id" }
    private enum Kind: String, Codable { case userGlobal = "user_global", host, conversation }
    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        switch try c.decode(Kind.self, forKey: .type) {
        case .userGlobal: self = .userGlobal
        case .host: self = .host(id: try c.decode(String.self, forKey: .hostID))
        case .conversation: self = .conversation(id: try c.decode(String.self, forKey: .conversationID))
        }
    }
    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .userGlobal: try c.encode(Kind.userGlobal, forKey: .type)
        case .host(let id): try c.encode(Kind.host, forKey: .type); try c.encode(id, forKey: .hostID)
        case .conversation(let id): try c.encode(Kind.conversation, forKey: .type); try c.encode(id, forKey: .conversationID)
        }
    }
}

nonisolated enum MacCanonicalPermissionDecision: String, Codable, Sendable { case allow, deny }

nonisolated struct MacCanonicalPermissionGrantInput: Codable, Sendable {
    let id: String; let target: MacCanonicalPermissionGrantTarget; let capabilityPattern, resourcePattern: String
    let decision: MacCanonicalPermissionDecision; let createdAtMs, updatedAtMs: Int64
    private enum CodingKeys: String, CodingKey {
        case id, target, decision, capabilityPattern = "capability_pattern", resourcePattern = "resource_pattern"
        case createdAtMs = "created_at_ms", updatedAtMs = "updated_at_ms"
    }
}

nonisolated struct MacCanonicalPermissionGrant: Codable, Sendable {
    let id: String; let target: MacCanonicalPermissionGrantTarget; let capabilityPattern, resourcePattern: String
    let decision: MacCanonicalPermissionDecision; let createdAtMs, updatedAtMs: Int64; let revokedAtMs: Int64?
    private enum CodingKeys: String, CodingKey {
        case id, target, decision, capabilityPattern = "capability_pattern", resourcePattern = "resource_pattern"
        case createdAtMs = "created_at_ms", updatedAtMs = "updated_at_ms", revokedAtMs = "revoked_at_ms"
    }
}

nonisolated struct MacCanonicalPermissionRuleSet: Codable, Sendable { let rules: [MacCanonicalPermissionRule] }

nonisolated struct MacCanonicalPermissionRule: Codable, Sendable {
    let capabilityPattern, resourcePattern, decision, source: String
    private enum CodingKeys: String, CodingKey { case decision, source, capabilityPattern = "capability_pattern", resourcePattern = "resource_pattern" }
}

nonisolated struct MacCanonicalMCPServerInput: Codable, Sendable {
    let id, displayName: String; let enabled: Bool; let configurationJSON: String
    let revision, createdAtMs, updatedAtMs: Int64; let deletedAtMs: Int64?
    private enum CodingKeys: String, CodingKey {
        case id, enabled, revision, displayName = "display_name", configurationJSON = "configuration_json"
        case createdAtMs = "created_at_ms", updatedAtMs = "updated_at_ms", deletedAtMs = "deleted_at_ms"
    }
}

typealias MacCanonicalMCPServer = AppleCanonicalMCPServer

nonisolated struct MacCanonicalModelRuntime: Codable, Equatable, Sendable {
    let hostID, profileID, phase: String; let endpointJSON: String?; let processID: Int64?
    let error: String?; let startedAtMs, stoppedAtMs: Int64?; let updatedAtMs: Int64
    private enum CodingKeys: String, CodingKey {
        case phase, error, hostID = "host_id", profileID = "profile_id", endpointJSON = "endpoint_json"
        case processID = "process_id", startedAtMs = "started_at_ms", stoppedAtMs = "stopped_at_ms", updatedAtMs = "updated_at_ms"
    }
}

nonisolated struct MacPrepareRemoteSubmissionInput: Encodable, Sendable {
    let conversationID, conversationTitle, submissionID, sourceHostID, clientID: String
    let userMessageID, userPartID, userText: String; let userContentJSON: String?
    let assistantMessageID, assistantPartID: String; let contextCheckpointID: String?; let createdAtMs: Int64
    var queuedMessageID: String? = nil
}

nonisolated struct MacExactRunInvocation: Decodable, Sendable {
    let conversationID, runID, assistantMessageID, invocationConfigDigest, status: String
    let hostInvocation: MacCanonicalJSONValue
    let coreSessionID, checkpointSHA256: String?; let checkpointRevision, checkpointEventCursor: Int64?
    private enum CodingKeys: String, CodingKey {
        case status, conversationID = "conversation_id", runID = "run_id", assistantMessageID = "assistant_message_id"
        case invocationConfigDigest = "invocation_config_digest", hostInvocation = "host_invocation"
        case coreSessionID = "core_session_id", checkpointRevision = "checkpoint_revision"
        case checkpointEventCursor = "checkpoint_event_cursor", checkpointSHA256 = "checkpoint_sha256"
    }
    init(from decoder: Decoder) throws {
        let v = try decoder.container(keyedBy: CodingKeys.self)
        conversationID = try v.decode(String.self, forKey: .conversationID); runID = try v.decode(String.self, forKey: .runID)
        assistantMessageID = try v.decode(String.self, forKey: .assistantMessageID)
        invocationConfigDigest = try v.decode(String.self, forKey: .invocationConfigDigest)
        status = try v.decode(String.self, forKey: .status); hostInvocation = try v.decode(MacCanonicalJSONValue.self, forKey: .hostInvocation)
        coreSessionID = try v.decode(String?.self, forKey: .coreSessionID); checkpointRevision = try v.decode(Int64?.self, forKey: .checkpointRevision)
        checkpointEventCursor = try v.decode(Int64?.self, forKey: .checkpointEventCursor); checkpointSHA256 = try v.decode(String?.self, forKey: .checkpointSHA256)
        let absent = coreSessionID == nil && checkpointRevision == nil && checkpointEventCursor == nil && checkpointSHA256 == nil
        let complete = coreSessionID?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false
            && checkpointRevision.map { $0 >= 0 } == true && checkpointEventCursor.map { $0 >= 0 } == true
            && checkpointSHA256.map(Self.validDigest) == true
        guard !conversationID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              !runID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              !assistantMessageID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              Self.validDigest(invocationConfigDigest), absent || complete else {
            throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Invalid exact Run invocation or Core checkpoint witness."))
        }
    }
    private static func validDigest(_ value: String) -> Bool {
        value.utf8.count == 64 && value.utf8.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
    }
}

nonisolated final class MacApplicationPort:
    AppleApplicationCommandExecutor,
    MacAutomationApplicationClient,
    MacSkillCatalogApplicationClient,
    MacLocalModelApplicationClient,
    @unchecked Sendable
{
    static let defaultDatabaseURL = MacAppEnvironment.shared.databaseURL
    static let shared = MacApplicationPort(deferredDatabaseURL: defaultDatabaseURL)

    private static let poolLock = NSLock()
    private static var portPool: [URL: MacApplicationPort] = [:]
    private static var portPoolOrder: [URL] = []

    /// Reuses open SQLite connections by canonical database URL across chat,
    /// inspector, reader, UI surfaces, and expert rooms instead of opening a
    /// new connection on every read or interaction.
    static func pooled(databaseURL: URL) throws -> MacApplicationPort {
        let canonical = databaseURL.standardizedFileURL
        if canonical == shared.databaseURL {
            return shared
        }
        poolLock.lock()
        defer { poolLock.unlock() }
        if let existing = portPool[canonical] {
            return existing
        }
        let created = try MacApplicationPort(databaseURL: canonical)
        portPool[canonical] = created
        portPoolOrder.append(canonical)
        while portPoolOrder.count > 12 {
            let evicted = portPoolOrder.removeFirst()
            portPool.removeValue(forKey: evicted)
        }
        return created
    }

    private let lock = NSLock()
    private let serviceClient: MacApplicationServiceClient
    let databaseURL: URL

    init(deferredDatabaseURL: URL) {
        databaseURL = deferredDatabaseURL.standardizedFileURL
        serviceClient = .deferred(databaseURL: databaseURL)
    }

    func prepare() throws {
        try serviceClient.prepare()
    }

    func executeAgentRoomEnvelope(_ envelope: MacCanonicalJSONValue) throws -> MacCanonicalJSONValue {
        return try execute(envelope)
    }

    func conversationRuntimeSnapshot(conversationID: String) throws -> AppleConversationRuntimeSnapshot {
        try serviceClient.conversationRuntimeSnapshot(conversationID: conversationID)
    }

    func patchConversationControlState(
        conversationID: String,
        patch: AppleConversationControlPatch
    ) throws -> AppleConversationRuntimeSnapshot {
        try serviceClient.patchConversationControlState(conversationID: conversationID, patch: patch)
    }

    func executionBackendsList(
        withUsage: Bool = true
    ) throws -> [MacRemoteExecutionBackend] {
        try serviceClient.executionBackendsList(withUsage: withUsage)
    }

    func executionBackendsUsage(
        backendID: String? = nil,
        refresh: Bool = false
    ) throws -> [MacRemoteExecutionBackend] {
        try serviceClient.executionBackendsUsage(backendID: backendID, refresh: refresh)
    }

    func preparedGoalNativeRoute(conversationID: String, goalID: String) throws -> Data {
        let response = try serviceClient.execute(commandData: Self.makeEncoder().encode(
            rpc("prepare_goal_execution", ["conversation_id": conversationID, "goal_id": goalID])))
        guard let binding = try JSONSerialization.jsonObject(with: response) as? [String: Any],
              let identity = binding["identity"] as? [String: Any],
              identity["conversation_id"] as? String == conversationID, identity["goal_id"] as? String == goalID,
              let template = binding["template"] as? [String: Any],
              let config = template["core_config"] as? [String: Any],
              let turn = config["turn_identity"] as? [String: Any],
              let invocation = turn["host_invocation"] as? [String: Any],
              let primary = invocation["primary"] as? [String: Any], primary["kind"] as? String == "native" else {
            throw MacApplicationPortError.invalidResponse
        }
        var route = primary
        route.removeValue(forKey: "kind")
        return try JSONSerialization.data(withJSONObject: route, options: [.sortedKeys])
    }

    struct GoalControlObservation: Decodable, Sendable {
        let goalID, controlToken, status: String
        let canSubmit, canPause, canResume, canCancel: Bool
        enum CodingKeys: String, CodingKey {
            case goalID = "goal_id", controlToken = "control_token", status, canSubmit = "can_submit"
            case canPause = "can_pause", canResume = "can_resume", canCancel = "can_cancel"
        }
    }
    func goalControlObservation(conversationID: String) throws -> GoalControlObservation? {
        try executeOptionalRPC("load_goal_control_observation", ["conversation_id": conversationID])
    }

    func controlIdleGoal(conversationID: String, control: AppleGoalControl) throws {
        try control.validate()
        guard control.action != .start, control.action != .resume else { throw MacApplicationPortError.invalidResponse }
        struct Receipt: Decodable {
            let conversation_id: String
            let operation_id: String
        }
        let receipt: Receipt = try executeRPC("step_goal", ["conversation_id": conversationID, "control": control])
        guard receipt.conversation_id == conversationID, receipt.operation_id == control.operationId else {
            throw MacApplicationPortError.invalidResponse
        }
    }

    func goalExecutionAssistantIdentity(conversationID: String, goalID: String, runID: String) throws -> String? {
        struct Owner: Decodable {
            let goal_id, run_id, contract_id, assistant_message_id, control_token: String
        }
        guard let owner: Owner = try executeOptionalRPC("load_goal_execution_owner", ["conversation_id": conversationID, "goal_id": goalID, "run_id": runID]) else { return nil }
        guard owner.goal_id == goalID, owner.run_id == runID,
              !owner.contract_id.isEmpty, !owner.control_token.isEmpty, !owner.assistant_message_id.isEmpty else {
            throw MacApplicationPortError.invalidResponse
        }
        return owner.assistant_message_id
    }

    func loadExactRunInvocation(
        conversationID: String, expectedRunID: String, assistantMessageID: String
    ) throws -> MacExactRunInvocation? {
        let result: MacExactRunInvocation? = try executeOptionalRPC("load_exact_run_invocation", [
            "conversation_id": conversationID, "expected_run_id": expectedRunID, "assistant_message_id": assistantMessageID
        ])
        if let result,
           result.conversationID != conversationID || result.runID != expectedRunID
            || result.assistantMessageID != assistantMessageID {
            throw MacApplicationPortError.rejected("Exact Run invocation ownership mismatch.")
        }
        return result
    }

    func archiveIncompatibleStoreAndPrepare() throws -> URL? {
        try serviceClient.archiveIncompatibleStoreAndPrepare()
    }

    init(databaseURL: URL) throws {
        let canonicalDatabaseURL = databaseURL.standardizedFileURL
        self.databaseURL = canonicalDatabaseURL
        serviceClient = try MacApplicationServiceClient(databaseURL: canonicalDatabaseURL)
        // Only install Relay hooks when unset or when constructing the canonical shared store,
        // so short-lived ephemeral ports never overwrite live hooks with a dangling `[weak self]`.
        if !NolaRelayClientTransport.hasTunnelHooks
            || canonicalDatabaseURL == MacAppEnvironment.shared.databaseURL.standardizedFileURL {
            serviceClient.installRelayTransportHooks()
        }
    }

    func assistantJournalReceptionState(sourceHostID: String, through: MacAssistantJournalCursor) throws -> MacAssistantJournalReceptionState {
        try executeRPC("assistant_journal_reception_state", ["source_host_id": sourceHostID, "through": through])
    }

    func runMessageAdmissionReceptionState(sourceHostID: String, through: MacRunMessageAdmissionCursor) throws -> MacRunMessageAdmissionCursor {
        try executeRPC("run_message_admission_reception_state", ["source_host_id": sourceHostID, "through": through])
    }

    func receiveRunMessageAdmissions(sourceHostID: String, page: MacRunMessageAdmissionPage) throws -> MacRunMessageAdmissionCursor {
        try executeRPC("receive_run_message_admissions", ["source_host_id": sourceHostID, "page": page])
    }

    func acceptRemoteRunContextUsage(sourceHostID: String, record: MacCommittedRunContextUsage) throws -> MacCommittedRunContextUsage {
        struct Command: Encodable { let type = "accept_remote_run_context_usage"; let source_host_id: String; let record: MacCommittedRunContextUsage }
        // Context usage contains canonical typed payloads (including the camelCase PromptCacheDiagnostic contract). Do not rename nested keys.
        let response = try serviceClient.execute(commandData: try JSONEncoder().encode(Command(source_host_id: sourceHostID, record: record)))
        return try Self.makeDecoder().decode(MacCommittedRunContextUsage.self, from: response)
    }

    func beginReceiveAssistantRunTerminal(sourceHostID: String, seal: MacAssistantRunTerminalSeal) throws -> MacAssistantRunTerminalReception {
        try executeRPC("begin_receive_assistant_run_terminal", ["source_host_id": sourceHostID, "seal": seal])
    }

    func stageAssistantRunTerminalManifest(sourceHostID: String, page: MacAssistantRunTerminalManifestPage) throws -> MacAssistantRunTerminalReception {
        try executeRPC("stage_assistant_run_terminal_manifest", ["source_host_id": sourceHostID, "page": page])
    }

    func commitReceivedAssistantRunTerminal(sourceHostID: String, seal: MacAssistantRunTerminalSeal) throws -> MacAssistantRunTerminalReception {
        try executeRPC("commit_received_assistant_run_terminal", ["source_host_id": sourceHostID, "seal": seal])
    }

    func openAssistantJournalSnapshot(at: MacAssistantJournalCursor) throws -> MacAssistantJournalSnapshot {
        try executeRPC("open_assistant_journal_snapshot", ["at": at])
    }

    func localAssistantJournalHead(identity: MacAssistantJournalIdentity) throws -> MacAssistantJournalCursor {
        try executeRPC("local_assistant_journal_head", ["identity": identity])
    }

    func assistantJournalParts(snapshot: MacAssistantJournalSnapshot, afterPartID: String? = nil) throws -> MacAssistantJournalPartPage {
        try executeRPC("read_assistant_journal_parts", ["snapshot": snapshot, "after_part_id": afterPartID, "max_records": 64, "max_encoded_bytes": 262144])
    }

    func assistantJournalPartChanges(snapshot: MacAssistantJournalSnapshot, base: MacAssistantJournalCursor, afterPartID: String? = nil) throws -> MacAssistantJournalPartChangePage {
        try executeRPC("read_assistant_journal_part_changes", ["snapshot": snapshot, "base": base, "after_part_id": afterPartID, "max_records": 64, "max_encoded_bytes": 262144])
    }

    func assistantJournalRange(snapshot: MacAssistantJournalSnapshot, partID: String, content: MacAssistantJournalContentReference, offsetBytes: String) throws -> MacAssistantJournalTextRange {
        try executeRPC("read_assistant_journal_range", ["snapshot": snapshot, "part_id": partID, "content": content, "offset_bytes": offsetBytes, "limit_bytes": 32768])
    }

    func releaseAssistantJournalSnapshot(_ snapshot: MacAssistantJournalSnapshot) throws {
        let _: MacCanonicalJSONValue? = try executeOptionalRPC("release_assistant_journal_snapshot", ["snapshot": snapshot])
    }

    func nextAssistantJournalContent(sourceHostID: String, record: MacAssistantJournalRecord) throws -> MacAssistantJournalContentNeed? {
        try executeOptionalRPC("next_assistant_journal_content", ["source_host_id": sourceHostID, "record": record])
    }

    func stageAssistantJournalContent(sourceHostID: String, record: MacAssistantJournalRecord, need: MacAssistantJournalContentNeed, chunk: MacAssistantJournalChunk) throws {
        let _: MacAssistantJournalContentReference = try executeRPC("stage_assistant_journal_content", [
            "input": DynamicCommand(["source_host_id": sourceHostID, "record": record, "part_id": need.part_id, "content": need.content, "expected_prefix": need.expected_prefix, "chunks": [chunk], "restart": false])
        ])
    }

    func receiveAssistantJournalRecord(sourceHostID: String, record: MacAssistantJournalRecord) throws -> MacAssistantJournalReceipt {
        try executeRPC("receive_assistant_journal_record", ["source_host_id": sourceHostID, "record": record, "chunks": [MacAssistantJournalChunk]()])
    }

    func createConversation(_ input: MacCanonicalCreateConversationInput) throws -> MacCanonicalConversationCreation {
        try execute(Command(type: "create_conversation", input: input))
    }

    func importConversationTranscript(_ input: MacCanonicalImportConversationTranscriptInput) throws -> MacCanonicalTranscriptImportResult {
        try execute(Command(type: "import_conversation_transcript", input: input))
    }

    func archiveDirectoryRevision() throws -> UInt64 {
        try execute(AppleTypedCommand(type: "archive_directory_revision"))
    }

    func beginArchiveRestore(_ input: MacBeginArchiveRestore) throws -> MacArchiveRestoreProgress {
        try execute(Command(type: "begin_archive_restore", input: input))
    }

    func stageArchiveManifest(_ input: MacStageArchiveManifest) throws -> MacArchiveRestoreProgress {
        try execute(Command(type: "stage_archive_manifest", input: input))
    }

    func commitArchiveRestore(_ input: MacCommitArchiveRestore) throws -> MacArchiveRestoreResult {
        try execute(Command(type: "commit_archive_restore", input: input))
    }

    func beginContentUpload(id: String, owner: MacContentUploadOwner, byteCount: UInt64) throws -> MacContentUploadProgress {
        try executeRPC("begin_content_upload", ["input": DynamicCommand(["upload_id": id, "owner": owner, "expected_utf8_bytes": byteCount])])
    }

    func appendContentChunk(id: String, owner: MacContentUploadOwner, offset: UInt64, text: String) throws -> MacContentUploadProgress {
        try executeRPC("append_content_chunk", ["input": DynamicCommand(["upload_id": id, "owner": owner, "offset_bytes": offset, "text": text])])
    }

    func sealContentUpload(id: String, owner: MacContentUploadOwner) throws -> MacContentUploadProgress {
        try executeRPC("seal_content_upload", ["input": DynamicCommand(["upload_id": id, "owner": owner])])
    }

    func readContentUploadChunk(id: String, owner: MacContentUploadOwner, offset: UInt64) throws -> MacContentUploadChunk {
        try executeRPC("read_content_upload_chunk", ["input": DynamicCommand(["upload_id": id, "owner": owner, "offset_bytes": offset])])
    }

    func commitContextCheckpoint(_ input: MacCanonicalContextCommit) throws -> MacCanonicalContextAggregate {
        try execute(AppleDomainEnvelope(type: "context", command: Command(type: "commit_checkpoint", input: input)))
    }

    func countContextCheckpoints(_ conversationID: String) throws -> Int {
        try execute(AppleDomainEnvelope(type: "context", command: rpc("count_checkpoints", ["conversation_id": conversationID])))
    }

    func patchConversationConfiguration(_ input: MacCanonicalPatchConversationMetadataInput) throws -> MacConfigurationCommitResult {
        try execute(Command(type: "patch_conversation_configuration", input: input))
    }

    func loadConversation(_ conversationID: String) throws -> MacCanonicalConversation? {
        try executeRPC("load_conversation", ["conversation_id": conversationID])
    }

    func loadConversationMetadata(_ conversationID: String) throws -> MacCanonicalConversationMetadata? {
        let metadata: MacCanonicalConversationMetadata? = try executeRPC("load_conversation_metadata", ["conversation_id": conversationID])
        if let metadata, metadata.id != conversationID || metadata.revision < 1 {
            throw MacApplicationPortError.rejected("Invalid conversation metadata identity or revision.")
        }
        return metadata
    }

    func loadConversationExportPage(_ conversationID: String, afterOrdinal: Int64? = nil, expectedRevision: Int64? = nil) throws -> MacConversationExportPage? {
        let page: MacConversationExportPage? = try executeRPC("load_conversation_export_page", [
            "conversation_id": conversationID, "after_ordinal": afterOrdinal, "expected_revision": expectedRevision
        ])
        if let page {
            guard page.conversation.id == conversationID, page.conversation.revision > 0,
                  expectedRevision == nil || page.conversation.revision == expectedRevision,
                  page.messages.count <= 1, page.nextOrdinal == page.messages.last?.ordinal,
                  !page.hasMore || !page.messages.isEmpty,
                  page.messages.allSatisfy({ $0.ordinal > (afterOrdinal ?? 0) && $0.parts.count <= 512 }) else {
                throw MacApplicationServiceError.invalidResponse
            }
        }
        return page
    }

    /// Independent, read-only detail query. Never applies a projection event or receipt.
    func readHistoricalPart(_ owner: MacCanonicalPartOwner, expectedConversationRevision: Int64) throws -> MacCanonicalConversationProjectionV1.HistoricalProjection? {
        let response = try serviceClient.execute(commandData: Self.makeEncoder().encode(
            rpc("read_historical_part", ["owner": owner, "expected_conversation_revision": expectedConversationRevision, "maximum_output_bytes": 32768])))
        return try Self.decodeHistoricalPart(response, owner: owner, revision: expectedConversationRevision)
    }

    static func decodeHistoricalPart(_ response: Data, owner: MacCanonicalPartOwner, revision: Int64) throws -> MacCanonicalConversationProjectionV1.HistoricalProjection? {
        guard response.count <= 32768 else { throw MacApplicationServiceError.invalidResponse }
        let value = try Self.makeDecoder().decode(Optional<MacCanonicalConversationProjectionV1.HistoricalProjection>.self, from: response)
        if let value { guard value.matches(owner: owner, revision: revision) else { throw MacApplicationServiceError.invalidResponse } }
        return value
    }

    func readConversationPartDerivation(_ owner: MacCanonicalPartOwner, expectedConversationRevision: Int64) throws -> MacStoredPartDerivation? {
        let record: MacStoredPartDerivation? = try executeRPC("read_conversation_part_derivation", [
            "owner": owner, "expected_conversation_revision": expectedConversationRevision
        ])
        if let record {
            guard record.derivation.target.owner == owner, try JSONEncoder().encode(record).count <= 24 * 1024 else {
                throw MacApplicationServiceError.invalidResponse
            }
        }
        return record
    }

    func readConversationToolSources(_ owner: MacCanonicalPartOwner, expectedConversationRevision: Int64) throws -> [MacToolSourceClaim] {
        let claims: [MacToolSourceClaim] = try executeList(
            rpc("read_conversation_tool_sources", ["owner": owner, "expected_conversation_revision": expectedConversationRevision]),
            wrapperKeys: ["claims", "tool_sources", "items"]
        )
        try MacToolSourceClaim.validate(claims, owner: owner)
        return claims
    }

    private static func validateByteRange(
        offsetBytes: UInt64, nextOffsetBytes: UInt64, totalUTF8Bytes: UInt64,
        endOfContent: Bool, utf8Count: Int, limitBytes: Int
    ) throws {
        let next = offsetBytes.addingReportingOverflow(UInt64(utf8Count))
        guard !next.overflow, nextOffsetBytes == next.partialValue, utf8Count <= limitBytes,
              nextOffsetBytes <= totalUTF8Bytes, endOfContent == (nextOffsetBytes == totalUTF8Bytes),
              endOfContent || nextOffsetBytes > offsetBytes else {
            throw MacApplicationServiceError.invalidResponse
        }
    }

    func readConversationToolSourceRange(_ owner: MacCanonicalPartOwner, sourceItemID: String, expectedConversationRevision: Int64, offsetBytes: UInt64) throws -> MacToolSourceExportRange {
        let range: MacToolSourceExportRange = try executeRPC("read_conversation_tool_source_range", [
            "owner": owner, "source_item_id": sourceItemID, "expected_conversation_revision": expectedConversationRevision,
            "offset_bytes": offsetBytes, "limit_bytes": 32768
        ])
        guard range.owner == owner, range.sourceItemID == sourceItemID,
              range.revision == expectedConversationRevision, range.offsetBytes == offsetBytes else {
            throw MacApplicationServiceError.invalidResponse
        }
        try Self.validateByteRange(offsetBytes: offsetBytes, nextOffsetBytes: range.nextOffsetBytes,
            totalUTF8Bytes: range.totalUTF8Bytes, endOfContent: range.endOfContent, utf8Count: range.text.utf8.count, limitBytes: 32768)
        return range
    }

    func readConversationExportRange(_ conversationID: String, messageID: String, partID: String, field: MacExportBodyField, expectedRevision: Int64, offsetBytes: UInt64) throws -> MacConversationExportRange {
        let range: MacConversationExportRange = try executeRPC("read_conversation_export_range", [
            "conversation_id": conversationID, "message_id": messageID, "part_id": partID,
            "field": field, "expected_revision": expectedRevision, "offset_bytes": offsetBytes, "limit_bytes": 32 * 1024
        ])
        guard range.conversationID == conversationID, range.messageID == messageID,
              range.partID == partID, range.field == field, range.revision == expectedRevision,
              range.offsetBytes == offsetBytes else {
            throw MacApplicationServiceError.invalidResponse
        }
        try Self.validateByteRange(offsetBytes: offsetBytes, nextOffsetBytes: range.nextOffsetBytes,
            totalUTF8Bytes: range.totalUTF8Bytes, endOfContent: range.endOfContent, utf8Count: range.text.utf8.count, limitBytes: 32 * 1024)
        return range
    }

    func queryCanonicalHistory(_ input: [String: Any]) throws -> [String: Any] {
        let value = try JSONDecoder().decode(MacCanonicalJSONValue.self, from: JSONSerialization.data(withJSONObject: input))
        let result: MacCanonicalJSONValue = try execute(Command(type: "query_canonical_history", input: value))
        guard let object = try JSONSerialization.jsonObject(with: JSONEncoder().encode(result)) as? [String: Any] else {
            throw MacApplicationPortError.invalidResponse
        }
        return object
    }

    func searchConversationText(_ conversationID: String, query: String, limit: Int) throws -> [MacCanonicalConversationTextMatch] {
        try executeRPC("search_conversation_text", ["conversation_id": conversationID, "query": query, "limit": limit])
    }

    /// Loads the canonical conversation projection through the Application
    /// Service projection boundary. Clients must not reconstruct a logical
    /// snapshot by combining independently paged table reads.
    func loadConversationProjectionSnapshot(_ conversationID: String) throws -> MacCanonicalConversationSnapshot {
        var offset = 0, expectedRevision: UInt64?, firstProjection: MacCanonicalConversationProjectionV1?
        var messages: [MacCanonicalConversationProjectionV1.Message] = [], messageIDs = Set<String>()
        var committedMessageIDs: [String] = [], archivedActivityPartIDs: [String] = []
        var liveMessageID: String?, currentActivityPartID: String?, activeRun: MacCanonicalConversationProjectionV1.RunActivity?
        var showAssistantPlaceholder = false, finalCursorSequence: UInt64 = 0
        while true {
            let snapshot: ProjectionSnapshot = try execute(ProjectionSnapshotCommand(
                type: "projection_snapshot", scope: .init(type: "conversation", conversationID: conversationID),
                page: .init(offset: UInt64(offset), limit: 64, expectedRevision: expectedRevision)))
            guard let record = snapshot.records.first(where: { $0.entityType == "conversation_projection" && $0.entityID == conversationID }),
                  let page = snapshot.page else { throw MacApplicationServiceError.invalidResponse }
            if expectedRevision == nil { expectedRevision = snapshot.revision; firstProjection = record.payload }
            else if snapshot.revision != expectedRevision || snapshot.cursor.sequence != finalCursorSequence { throw MacApplicationServiceError.invalidResponse }
            let projection = record.payload
            guard projection.conversationID == conversationID, projection.revision == firstProjection?.revision,
                  projection.contractVersion == firstProjection?.contractVersion, projection.surface.revision == firstProjection?.surface.revision,
                  projection.contextUsage == firstProjection?.contextUsage, !page.hasMore || !projection.messages.isEmpty else {
                throw MacApplicationServiceError.invalidResponse
            }
            let pageIDs = projection.messages.map(\.messageID)
            let surfaceIDs = projection.surface.committedMessageIDs + (projection.surface.liveMessageID.map { [$0] } ?? [])
            guard Set(pageIDs).count == pageIDs.count, Set(surfaceIDs).count == surfaceIDs.count,
                  Set(pageIDs) == Set(surfaceIDs), messageIDs.isDisjoint(with: pageIDs) else {
                throw MacApplicationServiceError.invalidResponse
            }
            messageIDs.formUnion(pageIDs)
            committedMessageIDs.append(contentsOf: projection.surface.committedMessageIDs)
            archivedActivityPartIDs.append(contentsOf: projection.surface.archivedActivityPartIDs)
            if let id = projection.surface.liveMessageID { guard liveMessageID == nil else { throw MacApplicationServiceError.invalidResponse }; liveMessageID = id }
            if let id = projection.surface.currentActivityPartID { guard currentActivityPartID == nil else { throw MacApplicationServiceError.invalidResponse }; currentActivityPartID = id }
            if let run = projection.activeRun { guard activeRun == nil || activeRun == run else { throw MacApplicationServiceError.invalidResponse }; activeRun = run }
            showAssistantPlaceholder = showAssistantPlaceholder || projection.surface.showAssistantPlaceholder
            messages.append(contentsOf: projection.messages); finalCursorSequence = snapshot.cursor.sequence
            guard page.hasMore else { break }
            offset += projection.messages.count
        }
        guard let first = firstProjection else { throw MacApplicationPortError.rejected("Conversation projection \(conversationID) does not exist.") }
        return MacCanonicalConversationSnapshot(
            projection: MacCanonicalConversationProjectionV1(
                contractVersion: first.contractVersion, conversationID: first.conversationID, revision: first.revision,
                title: first.title, messages: messages, activeRun: activeRun,
                surface: .init(revision: first.surface.revision, committedMessageIDs: committedMessageIDs, liveMessageID: liveMessageID,
                    currentActivityPartID: currentActivityPartID, archivedActivityPartIDs: archivedActivityPartIDs, showAssistantPlaceholder: showAssistantPlaceholder),
                contextUsage: first.contextUsage),
            sequence: finalCursorSequence)
    }

    func waitForConversationProjectionCursor(_ conversationID: String, afterSequence: UInt64, waitMilliseconds: Int, cancellation: MacApplicationQueryCancellation? = nil) throws -> UInt64 {
        let scope = ProjectionScope(type: "conversation", conversationID: conversationID)
        let response = try serviceClient.execute(
            commandData: Self.makeEncoder().encode(ProjectionCursorWaitCommand(type: "projection_cursor_wait", after: ProjectionCursor(scope: scope, sequence: afterSequence), waitMilliseconds: waitMilliseconds)),
            queryCancellation: cancellation)
        let cursor = try Self.makeDecoder().decode(ProjectionCursor.self, from: response)
        guard cursor.scope.type == scope.type, cursor.scope.conversationID == conversationID, cursor.sequence >= afterSequence else {
            throw MacApplicationServiceError.invalidResponse
        }
        return cursor.sequence
    }

    func loadConversationProjectionPageV1(_ conversationID: String, offset: Int, limit: Int) throws -> MacCanonicalConversationProjectionV1 {
        try executeRPC("load_conversation_projection_page_v1", ["conversation_id": conversationID, "offset": offset, "limit": limit])
    }

    func readConversationTextRange(
        _ conversationID: String, messageID: String, partID: String,
        offsetBytes: UInt64, limitBytes: Int = 32 * 1024,
        cancellation: MacApplicationQueryCancellation? = nil
    ) throws -> MacCanonicalTextRange {
        guard (4...32 * 1024).contains(limitBytes) else { throw MacApplicationServiceError.invalidResponse }
        let range: MacCanonicalTextRange = try executeRPC("read_conversation_text_range", [
            "conversation_id": conversationID, "message_id": messageID, "part_id": partID,
            "offset_bytes": offsetBytes, "limit_bytes": limitBytes
        ], cancellation: cancellation)
        guard range.conversationID == conversationID, range.messageID == messageID,
              range.partID == partID, range.offsetBytes == offsetBytes else {
            throw MacApplicationServiceError.invalidResponse
        }
        try Self.validateByteRange(offsetBytes: offsetBytes, nextOffsetBytes: range.nextOffsetBytes,
            totalUTF8Bytes: range.totalUTF8Bytes, endOfContent: range.endOfContent, utf8Count: range.text.utf8.count, limitBytes: limitBytes)
        return range
    }

    struct ActiveRunIdentity: Decodable, Sendable {
        let runID, kind: String
        let assistantMessageID, invocationConfigDigest: String?
        let nextEventSequence: Int64
        private enum CodingKeys: String, CodingKey {
            case runID = "run_id", kind, assistantMessageID = "assistant_message_id"
            case nextEventSequence = "next_event_sequence", invocationConfigDigest = "invocation_config_digest"
        }
    }

    func activeRunIdentity(conversationID: String) throws -> ActiveRunIdentity? {
        try executeOptionalRPC("active_run", ["conversation_id": conversationID])
    }

    struct PermissionConfigurationSnapshot: Decodable, Sendable {
        struct Owner: Decodable, Sendable {
            let kind: String
            let run_id, assistant_message_id: String?
            let identity: MacRemoteSubmissionIdentity?
        }
        let conversation_id, state: String
        let configuration_revision: Int64
        let owner: Owner
    }

    func permissionConfigurationSnapshot(conversationID: String, unresolvedRunIDs: [String] = [], sourceUnconfirmed: Bool = false) throws -> PermissionConfigurationSnapshot {
        let value: PermissionConfigurationSnapshot = try executeRPC("read_permission_configuration", [
            "conversation_id": conversationID, "unresolved_run_ids": unresolvedRunIDs, "source_unconfirmed": sourceUnconfirmed
        ])
        guard value.conversation_id == conversationID, value.configuration_revision > 0,
              ["inactive", "pending", "active"].contains(value.state) else {
            throw MacApplicationPortError.invalidResponse
        }
        return value
    }

    func canonicalRunTerminal(conversationID: String, runID: String) throws -> MacCanonicalRunTerminal? {
        let value: MacCanonicalRunTerminal? = try executeOptionalRPC("canonical_run_terminal", ["conversation_id": conversationID, "run_id": runID])
        guard value == nil || (value?.conversationID == conversationID && value?.runID == runID) else {
            throw MacApplicationServiceError.invalidResponse
        }
        return value
    }

    func requestRunCancellation(_ input: MacRunCancellationRequest) throws -> MacRunCancellationReceipt {
        let receipt: MacRunCancellationReceipt = try execute(Command(type: "request_run_cancellation", input: input))
        return try receipt.validated(for: input)
    }

    func inspectRunRecovery(conversationID: String, expectedRunID: String, assistantMessageID: String) throws -> MacRunRecoveryInspection {
        let value: MacRunRecoveryInspection = try executeRPC("inspect_run_recovery", [
            "conversation_id": conversationID, "expected_run_id": expectedRunID, "assistant_message_id": assistantMessageID
        ])
        guard value.conversationID == conversationID, value.runID == expectedRunID, value.assistantMessageID == assistantMessageID else {
            throw MacApplicationServiceError.invalidResponse
        }
        return value
    }

    private static func validateWindow(_ window: MacCanonicalConversationWindow, conversationID: String, beforeOrdinal: Int64?, afterSequence: UInt64? = nil) throws -> MacCanonicalConversationWindow {
        guard window.projection.conversationID == conversationID,
              afterSequence.map({ window.eventSequence > $0 }) ?? true,
              !window.hasMore || (window.beforeOrdinal != nil && !window.projection.messages.isEmpty),
              beforeOrdinal == nil || !window.hasMore || window.beforeOrdinal! < beforeOrdinal! else {
            throw MacApplicationServiceError.invalidResponse
        }
        return window
    }

    func loadConversationWindow(_ conversationID: String, beforeOrdinal: Int64? = nil, limit: Int = 64, contentByteLimit: Int = 512_000) throws -> MacCanonicalConversationWindow {
        try Self.validateWindow(try executeRPC("load_conversation_projection_window_v1", [
            "conversation_id": conversationID, "before_ordinal": beforeOrdinal, "limit": limit, "content_byte_limit": contentByteLimit, "window_only": true
        ]), conversationID: conversationID, beforeOrdinal: beforeOrdinal)
    }

    func loadConversationWindowUpdate(_ conversationID: String, afterSequence: UInt64, beforeOrdinal: Int64? = nil, limit: Int = 64, contentByteLimit: Int = 512_000) throws -> MacCanonicalConversationWindow? {
        guard let window: MacCanonicalConversationWindow = try executeRPC("load_conversation_projection_window_update_v1", [
            "conversation_id": conversationID, "before_ordinal": beforeOrdinal, "limit": limit, "content_byte_limit": contentByteLimit, "after_sequence": afterSequence
        ]) else { return nil }
        return try Self.validateWindow(window, conversationID: conversationID, beforeOrdinal: beforeOrdinal, afterSequence: afterSequence)
    }

    func loadConversationContextUsage(_ conversationID: String) throws -> MacCanonicalConversationProjectionV1.ContextUsage {
        try executeRPC("load_conversation_context_usage_v1", ["conversation_id": conversationID])
    }

    /// Durable user control; a stopped parent process is not an ownership gate.
    func requestOwnedTaskCancellation(conversationID: String, parentRunID: String, taskID: String) throws {
        struct Receipt: Decodable { let parent_conversation_id, parent_run_id, task_id: String; let cancel_requested, terminal: Bool }
        let result: Receipt = try execute(AppleDomainEnvelope(type: "runtime_task", command: rpc("request_owned_cancellation", [
            "input": DynamicCommand(["parent_conversation_id": conversationID, "parent_run_id": parentRunID, "task_id": taskID]),
            "now_ms": Int64(Date().timeIntervalSince1970 * 1_000)
        ])))
        guard result.parent_conversation_id == conversationID, result.parent_run_id == parentRunID,
              result.task_id == taskID, result.cancel_requested || result.terminal else {
            throw MacApplicationPortError.invalidResponse
        }
    }

    func taskGuidanceTransport(path: String, payload: Data, conversationID: String, parentRunID: String, coreSessionID: String? = nil) throws -> Data {
        let intent = try JSONDecoder().decode(AppleTaskGuidanceIntent.self, from: payload)
        struct Projection: Decodable {
            let conversation_id, core_session_id: String
            let task_projection: AppleLocalTaskProjection
        }
        let projection: Projection = try executeRPC("load_conversation_task_projection_v1", ["conversation_id": conversationID])
        let owned = try projection.task_projection.ownedTasks(for: conversationID)
        guard projection.conversation_id == conversationID, coreSessionID == nil || projection.core_session_id == coreSessionID,
              let task = owned.tasks[intent.taskId],
              task.ownerSessionId == projection.core_session_id else {
            throw AppleTaskGuidanceOutbox.Failure.invalidOwner
        }
        return try AppleTaskGuidanceCoreTransport.exchange(path: path, payload: payload,
            conversationId: conversationID, parentRunId: parentRunID, parentTurnId: task.ownerTurnId) { command in
                let value = try JSONDecoder().decode(MacCanonicalJSONValue.self, from: command)
                let result: MacCanonicalJSONValue = try self.execute(value)
                return try JSONEncoder().encode(result)
            }
    }

    func inspectorProgress(_ conversationID: String) throws -> AppleInspectorProgress {
        let projection: AppleInspectorProgress = try executeRPC("load_session_projection", ["conversation_id": conversationID, "view": "progress"])
        guard projection.matches(owner: conversationID, host: nil) else { throw MacApplicationPortError.invalidResponse }
        return projection
    }

    func loadSessionProjection(_ conversationID: String) throws -> MacCanonicalSessionProjection? {
        try executeRPC("load_session_projection", ["conversation_id": conversationID])
    }

    func loadPermissionProjection(_ conversationID: String, runID: String) throws -> MacCorePermissionProjection? {
        struct Response: Decodable {
            let conversation_id, run_id, session_id: String; let active_turn_id: String?
            let event_cursor, permission_projection_revision: UInt64; let permissions: MacCorePermissionProjection
        }
        guard let response: Response = try executeOptionalRPC("load_conversation_permission_projection_v1", [
            "conversation_id": conversationID, "run_id": runID, "scope": AppleTypedCommand(type: "current_run")
        ]) else { return nil }
        guard response.conversation_id == conversationID, response.run_id == runID,
              !response.session_id.isEmpty, response.permission_projection_revision == response.permissions.revision else {
            throw DecodingError.dataCorrupted(.init(codingPath: [], debugDescription: "Permission projection has another Run owner"))
        }
        if let policy = response.permissions.activePolicy {
            guard policy.runID == runID, response.active_turn_id == runID, policy.configurationRevision > 0 else {
                throw DecodingError.dataCorrupted(.init(codingPath: [], debugDescription: "Active permission policy has another Run owner or invalid revision"))
            }
        }
        return response.permissions
    }

    func listConversations(rootsOnly: Bool = false) throws -> [MacCanonicalConversationSummary] {
        let command = ProjectionSnapshotCommand(
            type: "projection_snapshot",
            scope: .init(type: rootsOnly ? "root_conversations" : "conversations", conversationID: nil),
            page: nil
        )
        let response = try serviceClient.execute(commandData: Self.makeEncoder().encode(command))
        if let snapshot = try? Self.makeDecoder().decode(ConversationListProjectionSnapshot.self, from: response) {
            return snapshot.records.compactMap { $0.entityType == "conversation_summary" ? $0.payload : nil }
        }
        return try AppleApplicationJSONCodec.decodeListResponse(response, wrapperKeys: ["conversations", "sessions", "items", "records"])
    }

    func renameConversation(_ conversationID: String, title: String, source: MacConversationTitleSource = .user, expectedRevision: UInt64? = nil, updatedAtMs: Int64) throws -> Bool {
        try executeBool(rpc("rename_conversation", [
            "conversation_id": conversationID, "title": title, "title_source": source, "updated_at_ms": updatedAtMs
        ]), expectedRevision: expectedRevision)
    }

    func deleteConversation(_ conversationID: String) throws -> Bool {
        try executeBool(rpc("delete_conversation", ["conversation_id": conversationID]))
    }

    func upsertPermissionGrant(_ input: MacCanonicalPermissionGrantInput) throws -> MacCanonicalPermissionGrant {
        struct Envelope: Decodable { let grant: MacCanonicalPermissionGrant }
        let response = try serviceClient.execute(commandData: Self.makeEncoder().encode(Command(type: "upsert_permission_grant", input: input)))
        let decoder = Self.makeDecoder()
        return try (try? decoder.decode(Envelope.self, from: response))?.grant ?? decoder.decode(MacCanonicalPermissionGrant.self, from: response)
    }

    func effectivePermissionRules(conversationID: String?, hostID: String?) throws -> MacCanonicalPermissionRuleSet {
        try executeRPC("effective_permission_grants", ["conversation_id": conversationID, "host_id": hostID])
    }

    func revokePermissionGrant(_ id: String, revokedAtMs: Int64) throws -> Bool {
        struct Envelope: Decodable { let revoked: Bool }
        let response: Envelope = try executeRPC("revoke_permission_grant", ["id": id, "revoked_at_ms": revokedAtMs])
        return response.revoked
    }

    /// Application owns reasoning admission. The native client supplies frozen
    /// route facts and never substitutes a local result when the service fails.
    func resolveReasoning(
        declaration: MacReasoningConfiguration?, wireProtocol: MacModelWireProtocol, outputLimit: Int,
        supportsReasoning: Bool, requested: MacCanonicalJSONValue, tier: String?
    ) throws -> MacCanonicalJSONValue {
        struct Resolution: Decodable { let selection: MacCanonicalJSONValue }
        let declarationValue: MacCanonicalJSONValue = try declaration.map {
            try JSONDecoder().decode(MacCanonicalJSONValue.self, from: JSONEncoder().encode($0))
        } ?? .null
        let response: Resolution = try executeRPC("resolve_model_reasoning", [
            "declaration": declarationValue, "protocol": wireProtocol.rawValue, "output_limit": outputLimit,
            "supports_reasoning": supportsReasoning, "requested": requested, "tier": tier
        ])
        return response.selection
    }

    func configureModelParameters(_ input: MacCanonicalModelProfile, expectedRevision: UInt64) throws -> UInt64 {
        let data = try Self.makeEncoder().encode(AppleDomainEnvelope.model(Command(type: "configure_parameters", input: input)))
        var revision: UInt64?
        _ = try serviceClient.execute(commandData: data, expectedRevision: expectedRevision, onCommittedRevision: { revision = $0 })
        guard let revision else { throw MacApplicationServiceError.invalidResponse }
        return revision
    }

    func replaceModelProfiles(provider: String, runtime: String, profiles: [MacCanonicalModelProfile], updatedAtMs: Int64, expectedRevisions: [String: Int64]) throws {
        let _: MacCanonicalJSONValue = try execute(AppleDomainEnvelope.model(rpc("replace_profiles", [
            "provider": provider, "runtime": runtime, "profiles": profiles, "updated_at_ms": updatedAtMs, "expected_revisions": expectedRevisions
        ])))
    }

    func reportModelRuntime(_ input: MacCanonicalModelRuntime) throws {
        let _: MacCanonicalJSONValue = try execute(AppleDomainEnvelope.model(Command(type: "report_runtime", input: input)))
    }

    func conversationPlan(_ conversationID: String) throws -> MacCanonicalConversationPlan? {
        try executeOptional(AppleDomainEnvelope.conversationPlan(rpc("get", ["conversation_id": conversationID, "view": "progress"])))
    }

    func synchronizeBuiltInSkills(_ inputs: [MacCanonicalSkillInput]) throws -> [AppleCanonicalSkillEditor] {
        try execute(AppleDomainEnvelope.skill(rpc("synchronize_built_ins", ["inputs": inputs])))
    }

    func createUserSkill(_ input: MacCanonicalSkillInput) throws -> AppleCanonicalSkillEditor {
        try execute(AppleDomainEnvelope.skill(AppleInputCommand(type: "create_user", input: input)))
    }

    func updateInstalledSkillInstructions(_ text: String, expected: AppleCanonicalSkillEditor) throws -> AppleCanonicalSkillEditor {
        let record = expected.record
        guard record.gitHubSourceURL != nil else { throw MacExtensionsServiceError.contentUnavailable }
        let input = MacCanonicalSkillInput(
            id: record.id, source: record.source, version: "user-" + UUID().uuidString,
            displayName: record.displayName, summary: record.summary, category: record.category,
            instructionsRef: record.instructionsRef, instructionsText: text, requiredTools: record.requiredTools,
            defaultMode: record.defaultMode, enabled: record.enabled, createdAtMs: record.createdAtMs,
            updatedAtMs: Int64(Date().timeIntervalSince1970 * 1_000)
        )
        return try execute(AppleDomainEnvelope.skill(AppleSkillRevisionInputCommand(
            type: "configure_user", input: input, expectedRevision: expected.revision
        )))
    }

    func restoreBuiltInSkills(_ expected: [AppleCanonicalSkillEditor], visibilityRevision: Int64?, updatedAtMs: Int64) throws -> [AppleCanonicalSkillEditor] {
        var revisions: [String: Int64] = [:]
        for snapshot in expected {
            guard revisions.updateValue(snapshot.revision, forKey: snapshot.record.id) == nil else {
                throw NSError(domain: "Nola.SkillCommand", code: 1, userInfo: [NSLocalizedDescriptionKey: "Duplicate Skill identity in restore command: \(snapshot.record.id)"])
            }
        }
        return try execute(AppleDomainEnvelope.skill(rpc("restore_built_ins", [
            "expected_revisions": revisions, "expected_visibility_revision": visibilityRevision, "updated_at_ms": updatedAtMs
        ])))
    }

    func removeBuiltInSkill(_ expected: AppleCanonicalSkillEditor, visibilityRevision: Int64?, updatedAtMs: Int64) throws -> AppleCanonicalSkillEditor {
        try execute(AppleDomainEnvelope.skill(rpc("remove_built_in", [
            "id": expected.record.id, "expected_revision": expected.revision, "expected_visibility_revision": visibilityRevision, "updated_at_ms": updatedAtMs
        ])))
    }

    func searchGitHubSkills(query: String, limit: Int = 10, cancellation: MacApplicationQueryCancellation? = nil) throws -> [MacGitHubSkillSearchResult] {
        try serviceClient.searchGitHubSkills(query: query, limit: limit, queryCancellation: cancellation)
    }

    func installGitHubSkill(source: String, skillPath: String? = nil, ref: String? = nil, name: String? = nil) throws -> MacGitHubSkillInstallResult {
        try serviceClient.installGitHubSkill(source: source, skillPath: skillPath, ref: ref, name: name)
    }

    func createMCPServer(_ input: MacCanonicalMCPServerInput) throws -> MacCanonicalMCPServer {
        try execute(AppleDomainEnvelope.mcp(AppleMCPWriteCommand(
            type: "create", id: input.id, displayName: input.displayName, enabled: input.enabled,
            configurationJSON: input.configurationJSON, expectedRevision: nil, createdAtMs: input.createdAtMs, updatedAtMs: nil
        )))
    }

    func configureMCPServer(_ expected: MacCanonicalMCPServer, displayName: String, enabled: Bool, configurationJSON: String, updatedAtMs: Int64) throws -> MacCanonicalMCPServer {
        try execute(AppleDomainEnvelope.mcp(AppleMCPWriteCommand(
            type: "configure", id: expected.id, displayName: displayName, enabled: enabled,
            configurationJSON: configurationJSON, expectedRevision: expected.revision, createdAtMs: nil, updatedAtMs: updatedAtMs
        )))
    }

    func upsertAutomation(_ input: MacCanonicalAutomationInput) throws -> MacCanonicalAutomation {
        try execute(AutomationCommandEnvelope(command: AutomationObjectCommand(type: "definition", command: Command(type: "upsert", input: input))))
    }

    func reconcileAutomations(_ input: MacCanonicalReconcileAutomationsInput) throws -> [MacCanonicalAutomation] {
        try execute(AutomationCommandEnvelope(command: AutomationObjectCommand(type: "definition", command: rpc("reconcile", [
            "inputs": input.inputs, "schedule_formats": ["nola.mac.automation.v1"], "reconciled_at_ms": input.reconciledAtMs
        ]))))
    }

    func updateCoreAutomation(id: String, fields: [String: MacCanonicalJSONValue]) throws {
        var params: [String: (any Encodable)?] = ["id": id]
        for (key, value) in fields {
            params[key] = value
        }
        let _: MacCanonicalJSONValue = try execute(
            AutomationCommandEnvelope(command: AutomationObjectCommand(type: "definition", command: rpc("update", params)))
        )
    }

    func authorizeCoreAutomation(id: String, approvedCapabilities: [String]?, isScript: Bool) throws {
        var params: [String: (any Encodable)?] = ["id": id, "confirm_safety": true]
        if let approvedCapabilities {
            params["approved_capabilities"] = approvedCapabilities
        }
        let op = isScript ? "approve_script" : "authorize"
        let _: MacCanonicalJSONValue = try execute(
            AutomationCommandEnvelope(command: AutomationObjectCommand(type: "definition", command: rpc(op, params)))
        )
    }

    func setCoreAutomationEnabled(id: String, enabled: Bool) throws {
        let op = enabled ? "resume" : "pause"
        let _: MacCanonicalJSONValue = try execute(
            AutomationCommandEnvelope(command: AutomationObjectCommand(type: "definition", command: rpc(op, ["id": id])))
        )
    }

    func deleteCoreAutomation(id: String) throws {
        _ = try executeBool(
            AutomationCommandEnvelope(command: AutomationObjectCommand(type: "definition", command: rpc("delete", ["id": id])))
        )
    }

    // Core also returns Web/CLI tasks, which have no Mac execution spec.
    private struct AutomationRow: Decodable {
        let definition: MacCanonicalAutomation?

        init(from decoder: Decoder) throws {
            let fields = try decoder.container(keyedBy: Keys.self)
            let format = try fields.decodeIfPresent(String.self, forKey: .format)
            if format == "nola.mac.automation.v1" {
                definition = try MacCanonicalAutomation(from: decoder)
                return
            }
            // Bridge Rust Core / MCP / Web / CLI automations so they appear in macOS Automation Center.
            guard let id = try fields.decodeIfPresent(String.self, forKey: .id),
                  !id.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                definition = nil
                return
            }
            let name = try fields.decodeIfPresent(String.self, forKey: .name) ?? id
            let prompt = (try fields.decodeIfPresent(String.self, forKey: .prompt)
                ?? fields.decodeIfPresent(String.self, forKey: .userPrompt)
                ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            guard !prompt.isEmpty else {
                definition = nil
                return
            }
            let enabled = try fields.decodeIfPresent(Bool.self, forKey: .enabled) ?? true
            let revision = try fields.decodeIfPresent(Int64.self, forKey: .revision) ?? 1
            let schedule = try fields.decodeIfPresent(String.self, forKey: .schedule)
                ?? fields.decodeIfPresent(String.self, forKey: .cron)
                ?? ""
            let workspaceRoot = (try fields.decodeIfPresent(String.self, forKey: .workspaceRoot)
                ?? fields.decodeIfPresent(String.self, forKey: .workspace_root)
                ?? MacAppEnvironment.shared.supportRoot.appendingPathComponent("Workspaces/Default", isDirectory: true).path)
            let updatedAtMs = try fields.decodeIfPresent(Int64.self, forKey: .updated_at_ms)
                ?? Int64(Date().timeIntervalSince1970 * 1_000)
            let createdAtMs = try fields.decodeIfPresent(Int64.self, forKey: .created_at_ms)
                ?? (try fields.decodeIfPresent(Int64.self, forKey: .authorizedAtMs))
                ?? (try fields.decodeIfPresent(Int64.self, forKey: .authorized_at_ms))
                ?? updatedAtMs
            let frequency = try fields.decodeIfPresent(String.self, forKey: .frequency) ?? "custom_cron"
            let rawTime = try fields.decodeIfPresent(String.self, forKey: .time)
            let parsedTime: (Int, Int)? = rawTime.flatMap { raw in
                let parts = raw.trimmingCharacters(in: .whitespacesAndNewlines).split(separator: ":")
                guard parts.count >= 2, let h = Int(parts[0]), let m = Int(parts[1]), (0...23).contains(h), (0...59).contains(m) else { return nil }
                return (h, m)
            }
            let rawHour = try fields.decodeIfPresent(Int.self, forKey: .hour)
            let rawMinute = try fields.decodeIfPresent(Int.self, forKey: .minute)
            let decodedHour = parsedTime?.0 ?? rawHour ?? 9
            let decodedMinute = parsedTime?.1 ?? rawMinute ?? 0
            let rawWeekday = try fields.decodeIfPresent(Int.self, forKey: .weekday)
            // Rust Core uses 1-indexed weekdays (1 = Sunday .. 7 = Saturday; 0 also maps to Sunday),
            // whereas MacAutomation stores 0-indexed weekdays (0 = Sunday .. 6 = Saturday).
            let decodedWeekday: Int = {
                guard let w = rawWeekday else { return 1 }
                if (1...7).contains(w) { return w - 1 }
                return max(0, min(6, w))
            }()
            let decodedFormat = try fields.decodeIfPresent(String.self, forKey: .automationFormat) ?? "agent"
            let notifyChannelId = try fields.decodeIfPresent(String.self, forKey: .notifyChannelId)
                ?? fields.decodeIfPresent(String.self, forKey: .notify_channel_id)
            let approvedCapabilities = try fields.decodeIfPresent([String].self, forKey: .approvedCapabilities)
                ?? fields.decodeIfPresent([String].self, forKey: .approved_capabilities)
            let authorizationApproved = try fields.decodeIfPresent(Bool.self, forKey: .authorizationApproved)
                ?? fields.decodeIfPresent(Bool.self, forKey: .authorization_approved)
            let authorizationFingerprint = try fields.decodeIfPresent(String.self, forKey: .authorizationFingerprint)
                ?? fields.decodeIfPresent(String.self, forKey: .authorization_fingerprint)
            let authorizedAtMs = try fields.decodeIfPresent(Int64.self, forKey: .authorizedAtMs)
                ?? fields.decodeIfPresent(Int64.self, forKey: .authorized_at_ms)
            let oneShot = try fields.decodeIfPresent(Bool.self, forKey: .oneShot)
                ?? fields.decodeIfPresent(Bool.self, forKey: .one_shot)
            let runAtMs = try fields.decodeIfPresent(Int64.self, forKey: .runAtMs)
                ?? fields.decodeIfPresent(Int64.self, forKey: .run_at_ms)
            let timezone = try fields.decodeIfPresent(String.self, forKey: .timezone)
            let lastRunMs = try fields.decodeIfPresent(Int64.self, forKey: .lastRunMs)
                ?? fields.decodeIfPresent(Int64.self, forKey: .last_run_ms)

            let spec = MacAutomationExecutionSpec(
                prompt: prompt,
                executionScope: .localWorkspace(root: workspaceRoot),
                permissionProfile: "workspace_auto",
                modelSelection: "use_current_default_at_admission",
                contextRefs: [],
                skillRefs: [],
                format: decodedFormat,
                cron: schedule.isEmpty ? nil : schedule,
                notifyChannelId: notifyChannelId
            )
            var meta: [String: Any] = [
                "frequency": frequency,
                "weekday": decodedWeekday,
                "hour": decodedHour,
                "minute": decodedMinute,
                "format": decodedFormat,
                "isCoreBridged": true,
                "scheduleFormat": "nola.core.automation.v1",
            ]
            if !schedule.isEmpty { meta["cron"] = schedule }
            if let notifyChannelId { meta["notifyChannelId"] = notifyChannelId }
            if let approvedCapabilities { meta["approvedCapabilities"] = approvedCapabilities }
            if let authorizationApproved { meta["authorizationApproved"] = authorizationApproved }
            if let authorizationFingerprint { meta["authorizationFingerprint"] = authorizationFingerprint }
            if let authorizedAtMs { meta["authorizedAtMs"] = authorizedAtMs }
            if let oneShot { meta["oneShot"] = oneShot }
            if let runAtMs { meta["runAtMs"] = runAtMs }
            if let timezone { meta["timezone"] = timezone }
            if let lastRunMs { meta["lastRunMs"] = lastRunMs }
            let metaJSON = (try? String(decoding: JSONSerialization.data(withJSONObject: meta, options: .sortedKeys), as: UTF8.self)) ?? "{}"
            definition = MacCanonicalAutomation(
                id: id.lowercased(),
                name: name,
                scheduleFormat: "nola.core.automation.v1",
                enabled: enabled,
                revision: revision,
                executionSpec: .agent(spec),
                metadataJSON: metaJSON,
                createdAtMs: createdAtMs,
                updatedAtMs: updatedAtMs,
                deletedAtMs: nil
            )
        }

        private enum Keys: String, CodingKey {
            case format = "schedule_format"
            case automationFormat = "format"
            case id, name, prompt, userPrompt, enabled, revision, schedule, cron, frequency
            case time, hour, minute, weekday
            case workspaceRoot, workspace_root, updated_at_ms, created_at_ms
            case notifyChannelId, notify_channel_id
            case approvedCapabilities, approved_capabilities
            case authorizationApproved, authorization_approved
            case authorizationFingerprint, authorization_fingerprint
            case authorizedAtMs, authorized_at_ms
            case oneShot, one_shot, runAtMs, run_at_ms, timezone, lastRunMs, last_run_ms
        }
    }

    func listAutomations() throws -> [MacCanonicalAutomation] {
        let rows: [AutomationRow] = try executeList(
            AutomationCommandEnvelope(command: AutomationObjectCommand(type: "definition", command: AppleTypedCommand(type: "list"))),
            wrapperKeys: ["automations", "definitions", "items", "records"]
        )
        return rows.compactMap(\.definition)
    }

    func recordDataSourceValidationSuccess(id: String, validationToken: String, contract: MacDataSourceContract, recordedAtMs: Int64) throws -> MacCanonicalDataSource {
        try execute(AppleDomainEnvelope.dataSource(AppleRecordDataSourceValidationCommand(
            id: id, validationToken: validationToken, result: AppleDataSourceValidationSuccess(contract: contract.coreContractJSON), recordedAtMs: recordedAtMs
        )))
    }

    func recordDataSourceValidationFailure(id: String, validationToken: String, code: String, diagnostic: String, recordedAtMs: Int64) throws -> MacCanonicalDataSource {
        try execute(AppleDomainEnvelope.dataSource(AppleRecordDataSourceValidationCommand(
            id: id, validationToken: validationToken, result: AppleDataSourceValidationFailure(code: code, diagnostic: diagnostic), recordedAtMs: recordedAtMs
        )))
    }

    func resolveDataSources(conversationID: String?, disclosesToCloud: Bool) throws -> [MacConversationSourceSelection] {
        try execute(AppleDomainEnvelope.dataSource(rpc("resolve_for_conversation", [
            "conversation_id": conversationID, "discloses_to_cloud": disclosesToCloud
        ])))
    }

    func setDataSourceOverride(conversationID: String, sourceID: String, value: MacCanonicalDataSourceOverride, updatedAtMs: Int64) throws -> Bool {
        try executeBool(AppleDomainEnvelope.dataSource(rpc("set_conversation_override", [
            "conversation_id": conversationID, "source_id": sourceID, "value": value, "updated_at_ms": updatedAtMs
        ])))
    }

    func dataSourceOverride(conversationID: String, sourceID: String) throws -> MacCanonicalDataSourceOverride {
        try execute(AppleDomainEnvelope.dataSource(rpc("get_conversation_override", [
            "conversation_id": conversationID, "source_id": sourceID
        ])))
    }

    func appendDataSourceUsage(_ input: MacCanonicalDataSourceUsageInput) throws -> Bool {
        try executeBool(AppleDomainEnvelope.dataSource(Command(type: "record_usage", input: input)))
    }

    func listDataSourceUsage(limit: Int = 500) throws -> [MacCanonicalDataSourceUsageInput] {
        try executeList(AppleDomainEnvelope.dataSource(AppleLimitCommand(type: "list_usage", limit: max(1, limit))), wrapperKeys: ["usage", "items", "records"])
    }

    func resolveChatModel(intent: MacChatModelIntent, defaultValueJSON: String?, candidates: [MacChatModelCandidate]) throws -> MacChatModelResolution {
        try executeRPC("resolve_chat_model", ["intent": intent, "default_value_json": defaultValueJSON, "candidates": candidates])
    }

    func prepareRemoteSubmission(_ input: MacPrepareRemoteSubmissionInput) throws -> MacRemoteSubmissionIntent {
        try execute(Command(type: "prepare_remote_submission", input: input))
    }
    func bindRemoteSubmissionRequest(identity: MacRemoteSubmissionIdentity, request: MacCanonicalJSONValue) throws -> MacRemoteSubmissionIntent {
        try executeRPC("bind_remote_submission_request", ["identity": identity, "request": request])
    }
    func remoteSubmissionIntent(conversationID: String) throws -> MacRemoteSubmissionIntent? {
        try executeOptionalRPC("read_remote_submission_intent", ["conversation_id": conversationID])
    }
    func remoteSubmissionRequest(identity: MacRemoteSubmissionIdentity, digest: String) throws -> MacCanonicalJSONValue {
        try executeRPC("read_remote_submission_request", ["identity": identity, "request_digest": digest])
    }
    func acceptRemoteSubmissionReceipt(_ receipt: MacSourceSubmissionReceipt) throws -> MacRemoteSubmissionIntent {
        try executeRPC("accept_remote_submission_receipt", ["receipt": receipt])
    }
    func abandonPreparedRemoteSubmission(_ identity: MacRemoteSubmissionIdentity) throws -> MacRemoteSubmissionIntent {
        try executeRPC("abandon_prepared_remote_submission", ["identity": identity])
    }
    func adoptObservedRemoteRun(_ receipt: MacSourceSubmissionReceipt) throws {
        let _: MacCanonicalJSONValue = try executeRPC("adopt_observed_remote_run", ["receipt": receipt])
    }

    /// Questions are canonical Run state, not a live subprocess rendezvous.
    func openUserInputWaits(conversationID: String) throws -> [MacRemoteUserInputRequest] {
        let response = try serviceClient.execute(commandData: Self.makeEncoder().encode(rpc("list_open_user_input_waits", ["conversation_id": conversationID])))
        guard let records = try JSONSerialization.jsonObject(with: response) as? [[String: Any]] else {
            throw MacApplicationServiceError.invalidResponse
        }
        return try records.map { record in
            guard let wait = MacRemoteUserInputRequest(object: record), wait.isOpen, wait.conversationID == conversationID else {
                throw MacApplicationServiceError.invalidResponse
            }
            return wait
        }
    }

    func respondToUserInputWait(_ request: MacRemoteUserInputRequest, commandID: String, answers: [MacUserInputAnswer], decline: Bool) throws -> MacUserInputWaitReceipt {
        let response: [String: Any] = decline
            ? ["type": "decline", "reason": NSNull()]
            : ["type": "answers", "answers": answers.map(\.object)]
        let command: [String: Any] = [
            "type": "respond_to_conversation_wait",
            "input": ["conversation_id": request.conversationID, "run_id": request.runID,
                      "committed_at_ms": Int64(Date().timeIntervalSince1970 * 1_000),
                      "response": ["command_id": commandID, "wait_id": request.id,
                                   "expected_revision": request.revision, "response_schema_digest": request.schemaDigest, "response": response]],
        ]
        let result = try serviceClient.execute(commandData: JSONSerialization.data(withJSONObject: command))
        guard let object = try JSONSerialization.jsonObject(with: result) as? [String: Any],
              let type = object["type"] as? String, ["applied", "replay", "conflict"].contains(type),
              let record = object["wait"] as? [String: Any],
              let wait = MacRemoteUserInputRequest(object: record),
              wait.id == request.id, wait.runID == request.runID, wait.conversationID == request.conversationID else {
            throw MacApplicationServiceError.invalidResponse
        }
        let resumePolicy = object["resume_policy"] as? String
        guard type == "conflict" || resumePolicy == "conversation_run" || resumePolicy == "task_scheduler" else {
            throw MacApplicationServiceError.invalidResponse
        }
        guard type == "conflict" || !wait.isOpen else { throw MacApplicationServiceError.invalidResponse }
        return MacUserInputWaitReceipt(disposition: type, resumePolicy: resumePolicy, wait: wait)
    }

    /// Observation only: the Host still claims the FIFO head and validates
    /// idle admission transactionally before it can execute this input.
    func idleQueuedUserCommand(conversationID: String, nowMS: Int64) throws -> MacUIQueueHead? {
        struct Active: Decodable { let run_id: String }
        let active: Active? = try executeRPC("active_run", ["conversation_id": conversationID])
        guard active == nil else { return nil }
        let head: MacUIQueueHead? = try executeRPC("peek_agent_command", ["session_id": conversationID])
        guard let head, head.kind == "user_input",
              head.user_message_id == "ui:\(head.command_id):user",
              head.lease_until_ms.map({ $0 <= nowMS }) ?? true else { return nil }
        return head
    }

    func submitUIInteraction(_ input: AppleUISubmission<MacCanonicalJSONValue>) throws -> AppleUIInteractionReceipt<MacCanonicalJSONValue> {
        let requestID = "ui-interaction:\(input.interaction.identity.owner.conversation_id):\(input.submission_id)"
        let response = try serviceClient.execute(commandData: JSONEncoder().encode(AppleUISubmitCommand(input: input)), requestID: requestID)
        return try JSONDecoder().decode(AppleUIInteractionReceipt<MacCanonicalJSONValue>.self, from: response)
    }

    func prepareInPlaceResend(_ input: ApplePrepareInPlaceResend) throws -> ApplePreparedInPlaceResend {
        try execute(Command(type: "prepare_in_place_resend", input: input))
    }

    func prepareEditedResend(_ input: ApplePrepareEditedResend) throws -> ApplePreparedEditedResend<MacCanonicalJSONValue> {
        try execute(Command(type: "prepare_edited_resend", input: input))
    }

    func loadPreparedEditedResend(_ conversationID: String) throws -> ApplePreparedEditedResend<MacCanonicalJSONValue>? {
        try executeOptionalRPC("load_prepared_edited_resend", ["conversation_id": conversationID])
    }

    func resumePendingExpertAdmission<Result: Decodable>(_ input: AppleAdmitExpertConversationMessage) throws -> Result? {
        try serviceClient.resumePendingExpertAdmission(input)
    }

    func executeExpertHost<Result: Decodable>(_ operation: AppleExpertHostOperation<MacCanonicalJSONValue>) throws -> Result {
        try serviceClient.expertHostOperation(operation)
    }

    func expertMessageSource(conversationID: String, messageID: String) throws -> AppleExpertMessageManifest<MacCanonicalJSONValue>? {
        try executeExpertHost(.loadManifest(conversationID: conversationID, messageID: messageID, authority: .local()))
    }
    func loadPreparedExpertResend(_ conversationID: String) throws -> ApplePreparedExpertResend<MacCanonicalJSONValue>? {
        try executeExpertHost(.loadPreparedResend(conversationID: conversationID, authority: .local()))
    }
    func expertChildInstructions(conversationID: String, expectedRunID: String) throws -> [AppleExpertPromptDefinition<MacCanonicalJSONValue>]? {
        try executeExpertHost(.loadChildInstructions(conversationID: conversationID, expectedRunID: expectedRunID, authority: .local()))
    }

    func listActivity(_ query: AppleActivityQuery) throws -> AppleActivityPage {
        try execute(Command(type: "list_activity", input: query))
    }
    func executeRawCommand(_ data: Data) throws -> Data {
        try serviceClient.execute(commandData: data)
    }
    func activityDetail(_ entry: AppleActivityEntry) throws -> AppleActivityDetail? {
        try executeRPC("load_activity_detail", [
            "conversation_id": entry.conversation_id, "run_id": entry.run_id, "assistant_message_id": entry.assistant_message_id
        ])
    }

    func listPluginPages() throws -> [MacPluginPageSummary] {
        try executeList(AppleTypedCommand(type: "plugin_pages_list"), wrapperKeys: ["pages", "items", "plugin_pages"])
    }

    func listCoreNotifications(unreadOnly: Bool = true, locale: String? = nil) throws -> [MacCoreNotificationItem] {
        struct Payload: Encodable {
            let type = "notifications_list"
            let unread_only: Bool
            let locale: String?
            let limit: Int
        }
        struct Envelope: Decodable {
            let items: [MacCoreNotificationItem]
        }
        let response = try serviceClient.execute(commandData: Self.makeEncoder().encode(
            Payload(unread_only: unreadOnly, locale: locale, limit: 50)
        ))
        return try Self.makeDecoder().decode(Envelope.self, from: response).items
    }

    func markCoreNotificationRead(id: String?) throws {
        if let id, !id.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            let _: MacCanonicalJSONValue = try executeRPC("notifications_mark_read", ["id": id])
        } else {
            let _: MacCanonicalJSONValue = try executeRPC("notifications_mark_read", ["all": true])
        }
    }

    func readPluginPageDocument(id: String) throws -> MacPluginPageDocument {
        try executeRPC("plugin_page_read", ["id": id])
    }

    func patchPluginPageSidebar(id: String, pinned: Bool?, order: Int?) throws {
        _ = try executeBool(rpc("plugin_page_sidebar_patch", ["id": id, "pinned": pinned, "order": order]))
    }

    func pluginStorageGet(pluginID: String, key: String) throws -> String? {
        struct Envelope: Decodable { let value: MacCanonicalJSONValue? }
        let response = try serviceClient.execute(commandData: Self.makeEncoder().encode(rpc("plugin_storage_get", ["plugin_id": pluginID, "key": key])))
        let decoder = Self.makeDecoder()
        if let envelope = try? decoder.decode(Envelope.self, from: response), let val = envelope.value {
            switch val {
            case .null: return nil
            case .string(let s): return s
            default:
                if let data = try? Self.makeEncoder().encode(val), let s = String(data: data, encoding: .utf8) { return s }
            }
        }
        if let rawValue = try? decoder.decode(String?.self, from: response) { return rawValue }
        return nil
    }

    func pluginStorageSet(pluginID: String, key: String, value: String) throws {
        _ = try executeBool(rpc("plugin_storage_set", ["plugin_id": pluginID, "key": key, "value": value]))
    }

    func pluginStorageDelete(pluginID: String, key: String) throws {
        _ = try executeBool(rpc("plugin_storage_delete", ["plugin_id": pluginID, "key": key]))
    }

    func enqueueConversationMessage(conversationID: String, content: String, mode: String = "queue", expectedRunID: String? = nil) throws -> AppleConversationQueueResponse {
        try executeRPC("conversation_queue_enqueue", ["conversation_id": conversationID, "content": content, "mode": mode, "expected_run_id": expectedRunID])
    }
    func steerQueuedMessageNow(conversationID: String, itemID: String, expectedRunID: String? = nil) throws -> AppleConversationQueueResponse {
        try executeRPC("conversation_queue_steer_now", ["conversation_id": conversationID, "item_id": itemID, "expected_run_id": expectedRunID])
    }
    func removeQueuedMessage(conversationID: String, itemID: String) throws -> AppleConversationQueueResponse {
        try executeRPC("conversation_queue_remove", ["conversation_id": conversationID, "item_id": itemID])
    }
    enum QueueAdmission: String, Sendable { case reserve, commit, release }

    /// The standalone runner and the queue-owning daemon have different runtimes.
    func queueAdmission(_ action: QueueAdmission, conversationID: String, itemID: String,
                        submissionID: String, content: String = "") throws -> AppleConversationQueueResponse {
        try executeRPC("conversation_queue_admission", [
            "action": action.rawValue, "conversation_id": conversationID,
            "queued_message_id": itemID, "submission_id": submissionID, "content": content
        ])
    }
    func popNextQueuedMessage(conversationID: String) throws -> AppleConversationQueueResponse {
        try executeRPC("conversation_queue_pop", ["conversation_id": conversationID])
    }

    func executeCommand<CommandValue: Encodable, Result: Decodable>(_ command: CommandValue) throws -> Result { try execute(command) }
    func executeOptionalCommand<CommandValue: Encodable, Result: Decodable>(_ command: CommandValue) throws -> Result? { try executeOptional(command) }
    func executeListCommand<CommandValue: Encodable, Element: Decodable>(_ command: CommandValue, wrapperKeys: [String]) throws -> [Element] { try executeList(command, wrapperKeys: wrapperKeys) }
    func executeBoolCommand<CommandValue: Encodable>(_ command: CommandValue) throws -> Bool { try executeBool(command) }

    private typealias DynamicCommand = AppleDynamicRPCCommand
    private func rpc(_ type: String, _ params: [String: (any Encodable)?] = [:]) -> AppleDynamicRPCCommand { AppleDynamicRPCCommand(type: type, params) }
    private func executeRPC<Result: Decodable>(_ type: String, _ params: [String: (any Encodable)?] = [:], cancellation: MacApplicationQueryCancellation? = nil) throws -> Result { try execute(rpc(type, params), cancellation: cancellation) }
    private func executeOptionalRPC<Result: Decodable>(_ type: String, _ params: [String: (any Encodable)?] = [:]) throws -> Result? { try executeOptional(rpc(type, params)) }

    func executeSlashCommand(conversationID: String?, input: String) throws -> CoreSlashCommandResult {
        let locale = ComposerCommand.locale
        return try executeRPC("slash_command_execute", ["conversation_id": conversationID, "input": input, "locale": locale])
    }

    private func execute<CommandValue: Encodable, Result: Decodable>(_ command: CommandValue, cancellation: MacApplicationQueryCancellation? = nil) throws -> Result {
        try Self.makeDecoder().decode(Result.self, from: try serviceClient.execute(commandData: Self.makeEncoder().encode(command), queryCancellation: cancellation))
    }
    private func executeOptional<CommandValue: Encodable, Result: Decodable>(_ command: CommandValue) throws -> Result? {
        try Self.makeDecoder().decode(Optional<Result>.self, from: try serviceClient.execute(commandData: Self.makeEncoder().encode(command)))
    }
    private func executeList<CommandValue: Encodable, Element: Decodable>(_ command: CommandValue, wrapperKeys: [String]) throws -> [Element] {
        try AppleApplicationJSONCodec.decodeListResponse(try serviceClient.execute(commandData: Self.makeEncoder().encode(command)), wrapperKeys: wrapperKeys)
    }
    private func executeBool<CommandValue: Encodable>(_ command: CommandValue, expectedRevision: UInt64? = nil) throws -> Bool {
        try AppleApplicationJSONCodec.decodeBoolResponse(try serviceClient.execute(commandData: Self.makeEncoder().encode(command), expectedRevision: expectedRevision))
    }

    private struct Command<Input: Encodable>: Encodable { let type: String; let input: Input }

    private struct ProjectionSnapshotCommand: Encodable {
        let type: String; let scope: ProjectionScope; let page: ProjectionPageRequest?
    }
    private struct ProjectionPageRequest: Encodable {
        let offset: UInt64; let limit: Int; let expectedRevision: UInt64?
        private enum CodingKeys: String, CodingKey { case offset, limit, expectedRevision = "expected_revision" }
    }
    private struct ProjectionCursorWaitCommand: Encodable {
        let type: String; let after: ProjectionCursor; let waitMilliseconds: Int
        private enum CodingKeys: String, CodingKey { case type, after, waitMilliseconds = "wait_ms" }
    }
    private struct ProjectionScope: Codable {
        let type: String; let conversationID: String?
        private enum CodingKeys: String, CodingKey { case type, conversationID = "conversation_id" }
    }
    private struct ProjectionSnapshot: Decodable {
        let revision: UInt64; let cursor: ProjectionCursor
        let records: [ProjectionRecord<MacCanonicalConversationProjectionV1>]; let page: ProjectionPage?
    }
    private struct ProjectionPage: Decodable { let offset: UInt64; let limit: Int; let hasMore: Bool }
    private struct ProjectionCursor: Codable { let scope: ProjectionScope; let sequence: UInt64 }
    private struct ProjectionRecord<Payload: Decodable>: Decodable {
        let entityType, entityID: String; let revision: UInt64; let payload: Payload
        private enum CodingKeys: String, CodingKey { case entityType = "entity_type", entityID = "entity_id", revision, payload }
    }
    private struct ConversationListProjectionSnapshot: Decodable {
        let cursor: ProjectionCursor; let records: [ProjectionRecord<MacCanonicalConversationSummary>]
    }

    private static func makeEncoder() -> JSONEncoder { AppleApplicationJSONCodec.makeEncoder() }
    private static func makeDecoder() -> JSONDecoder { AppleApplicationJSONCodec.makeDecoder() }
}

nonisolated struct MacExternalTerminalSnapshot: Decodable, Sendable, Equatable {
    let conversationID: String
    let backend: String?
    let workspace: String?
    let commandPreview: String?
    let externalSessionID: String?
    let mode: String
    let running: Bool
    let exitCode: Int?
    let screen: String?
    let rawOutput: String?
    let cols: Int?
    let rows: Int?
    let ptySessionID: String?
    let seq: UInt64

    private enum CodingKeys: String, CodingKey {
        case conversationID = "conversation_id"
        case backend, workspace, mode, running, screen, seq, cols, rows
        case ptySessionID = "pty_session_id"
        case commandPreview = "command_preview"
        case externalSessionID = "external_session_id"
        case exitCode = "exit_code"
        case rawOutput = "raw_output"
    }
}

nonisolated struct MacWorktreeFanoutMember: Decodable, Sendable, Identifiable, Equatable {
    let conversationID: String
    let label: String
    let executionBackend: String
    let modelID: String?
    let expertID: String?
    let worktreePath: String
    let branch: String
    let cleanedUp: Bool
    let running: Bool
    let filesChanged: Int
    let insertions: Int
    let deletions: Int
    let dirtyFiles: Int
    let latestReplyPreview: String

    var id: String { conversationID }

    private enum CodingKeys: String, CodingKey {
        case conversationID = "conversation_id"
        case label, branch, running
        case executionBackend = "execution_backend"
        case modelID = "model_id"
        case expertID = "expert_id"
        case worktreePath = "worktree_path"
        case cleanedUp = "cleaned_up"
        case filesChanged = "files_changed"
        case insertions, deletions
        case dirtyFiles = "dirty_files"
        case latestReplyPreview = "latest_reply_preview"
    }
}

nonisolated struct MacWorktreeFanoutGroup: Decodable, Sendable, Identifiable, Equatable {
    let fanoutID: String
    let parentConversationID: String?
    let repoRoot: String
    let baseOID: String
    let prompt: String
    let createdAtMs: Int64
    let members: [MacWorktreeFanoutMember]

    var id: String { fanoutID }

    private enum CodingKeys: String, CodingKey {
        case fanoutID = "fanout_id"
        case parentConversationID = "parent_conversation_id"
        case repoRoot = "repo_root"
        case baseOID = "base_oid"
        case prompt, members
        case createdAtMs = "created_at_ms"
    }
}

nonisolated struct MacWorktreeFanoutListResponse: Decodable, Sendable {
    let fanouts: [MacWorktreeFanoutGroup]
}

nonisolated struct MacWorktreeFanoutTargetSpec: Encodable, Sendable {
    let label: String
    let execution_backend: String
    let model_id: String?
    let expert_id: String?
}

extension MacApplicationPort {
    func externalTerminalSnapshot(conversationID: String) throws -> MacExternalTerminalSnapshot {
        try executeRPC("external_terminal_snapshot", ["conversation_id": conversationID])
    }

    func externalTerminalTakeover(
        conversationID: String,
        backend: String,
        workspace: String? = nil,
        cols: Int = 120,
        rows: Int = 32
    ) throws -> MacExternalTerminalSnapshot {
        var params: [String: (any Encodable)?] = [
            "conversation_id": conversationID,
            "backend": backend,
            "cols": cols,
            "rows": rows,
        ]
        if let workspace, !workspace.isEmpty { params["workspace"] = workspace }
        return try executeRPC("external_terminal_takeover", params)
    }

    func externalTerminalInput(conversationID: String, input: String) throws -> MacExternalTerminalSnapshot {
        try executeRPC("external_terminal_input", ["conversation_id": conversationID, "input": input])
    }

    func externalTerminalResize(conversationID: String, cols: Int, rows: Int) throws -> MacExternalTerminalSnapshot {
        try executeRPC("external_terminal_resize", ["conversation_id": conversationID, "cols": cols, "rows": rows])
    }

    func externalTerminalStop(conversationID: String) throws -> MacExternalTerminalSnapshot {
        try executeRPC("external_terminal_stop", ["conversation_id": conversationID])
    }

    func worktreeFanoutCreate(
        parentConversationID: String?,
        repoRoot: String,
        prompt: String,
        targets: [MacWorktreeFanoutTargetSpec]
    ) throws -> MacWorktreeFanoutGroup {
        var params: [String: (any Encodable)?] = [
            "repo_root": repoRoot,
            "prompt": prompt,
            "targets": targets,
        ]
        if let parentConversationID, !parentConversationID.isEmpty {
            params["parent_conversation_id"] = parentConversationID
        }
        return try executeRPC("worktree_fanout_create", params)
    }

    func worktreeFanoutList(parentConversationID: String? = nil) throws -> [MacWorktreeFanoutGroup] {
        var params: [String: (any Encodable)?] = [:]
        if let parentConversationID, !parentConversationID.isEmpty {
            params["parent_conversation_id"] = parentConversationID
        }
        let resp: MacWorktreeFanoutListResponse = try executeRPC("worktree_fanout_list", params)
        return resp.fanouts
    }

    func worktreeFanoutCleanup(fanoutID: String, keepConversationID: String? = nil) throws -> MacWorktreeFanoutGroup {
        var params: [String: (any Encodable)?] = ["fanout_id": fanoutID]
        if let keepConversationID, !keepConversationID.isEmpty {
            params["keep_conversation_id"] = keepConversationID
        }
        return try executeRPC("worktree_fanout_cleanup", params)
    }

    func botsList() throws -> [MacBotRecord] {
        let resp: MacBotListResponse = try executeRPC("bots_list", [:])
        return resp.bots
    }

    func botContext(_ id: String) throws -> AppleBotContextResponse {
        try executeRPC("bot_context_get", ["conversation_id": id])
    }

    func botGet(botID: String) throws -> MacBotDetailResponse {
        try executeRPC("bot_get", ["bot_id": botID])
    }

    func botCapabilityCatalog(botID: String?) throws -> AppleBotCapabilityCatalog {
        try executeRPC("bot_capability_catalog", ["bot_id": botID])
    }

    func botUpsert(
        id: String? = nil,
        name: String,
        description: String,
        avatarColor: String?,
        avatarImage: String? = nil,
        workspacePath: String?,
        executionBackend: String?,
        modelOverride: String?,
        reasoningEffort: String? = nil,
        permissionProfile: String? = nil,
        enabled: Bool = true,
        mobileAccessible: Bool = false,
        tags: [String] = [],
        capabilities: AppleBotCapabilities? = nil,
        expectedUpdatedAtMs: Int64? = nil
    ) throws -> MacBotDetailResponse {
        var params: [String: (any Encodable)?] = [
            "name": name,
            "description": description,
            "avatar_color": avatarColor,
            "avatar_image": avatarImage ?? "",
            "execution_backend": executionBackend,
            "model_override": modelOverride,
            "reasoning_effort": reasoningEffort,
            "permission_profile": permissionProfile,
            "enabled": enabled,
            "mobile_accessible": mobileAccessible,
            "tags": tags,
        ]
        if let id, !id.isEmpty { params["id"] = id }
        if let workspacePath, !workspacePath.isEmpty { params["workspace_path"] = workspacePath }
        if let capabilities { params["capabilities"] = capabilities }
        if let expectedUpdatedAtMs { params["expected_updated_at_ms"] = expectedUpdatedAtMs }
        return try executeRPC("bot_upsert", params)
    }

    func botDelete(botID: String) throws {
        struct Ack: Decodable { let ok: Bool? }
        let _: Ack = try executeRPC("bot_delete", ["bot_id": botID])
    }

    func botDocRead(botID: String, doc: String) throws -> String {
        struct Content: Decodable { let content: String }
        let response: Content = try executeRPC("bot_doc_read", ["bot_id": botID, "doc": doc])
        return response.content
    }

    func botDocWrite(botID: String, doc: String, content: String, expected: String) throws {
        struct Ack: Decodable { let ok: Bool? }
        let _: Ack = try executeRPC("bot_doc_write", [
            "bot_id": botID, "doc": doc, "content": content, "expected_content": expected
        ])
    }

    func botConversationCreate(botID: String, title: String? = nil) throws -> MacBotConversationResponse {
        var params: [String: (any Encodable)?] = ["bot_id": botID]
        if let title, !title.isEmpty { params["title"] = title }
        return try executeRPC("bot_conversation_create", params)
    }
}

nonisolated struct MacBotRecord: Decodable, Identifiable, Equatable, Sendable {
    let id: String
    let name: String
    let description: String
    let avatar_color: String?
    let avatar_image: String?
    let workspace_path: String
    let execution_backend: String?
    let model_override: String?
    /// Core: the chosen model was removed or turned off.
    let model_missing: Bool?
    let reasoning_effort: String?
    let permission_profile: String?
    let enabled: Bool
    let mobile_accessible: Bool?
    let tags: [String]?
    let capabilities: AppleBotCapabilities?
    let created_at_ms: Int64
    let updated_at_ms: Int64

    var isMobileAccessible: Bool { mobile_accessible ?? false }
    var resolvedTags: [String] { tags ?? [] }
}

nonisolated struct MacBotListResponse: Decodable, Sendable {
    let bots: [MacBotRecord]
}

nonisolated struct MacBotRecentConversation: Decodable, Identifiable, Equatable, Sendable {
    let conversation_id: String
    let title: String
    let updated_at_ms: Int64?
    var id: String { conversation_id }
}

nonisolated struct MacBotDetailResponse: Decodable, Sendable {
    let bot: MacBotRecord
    let docs: AppleBotWorkspaceDocs
    let conversation_count: Int?
    let recent_conversations: [MacBotRecentConversation]?
}

nonisolated struct MacBotConversationResponse: Decodable, Sendable {
    let conversation_id: String
    let workspace_root: String
}

nonisolated struct MacPluginConfiguration: Decodable, Sendable {
    struct Field: Decodable, Sendable {
        let key: String
        let type: String
        let label: String?
        let options: [String]?
        let required: Bool?
    }
    struct Target: Decodable, Sendable {
        let name: String
        let endpoint: String?
        let location: String?
        let target: String?
    }
    struct PluginMeta: Decodable, Sendable {
        let id: String?
        let name: String?
        let version: String?
        let runtime: String?
        let enabled: Bool?
    }
    struct Page: Decodable, Identifiable, Sendable {
        let id: String
        let title: String
        let render_mode: String?
    }
    struct Skill: Decodable, Identifiable, Sendable {
        let id: String
        let name: String
        let description: String?
    }
    let settings: [Field]
    let stored: [String]
    let values: [String: AppleCoreJSONValue]
    let revision: String
    let providers: [Target]
    let data_sources: [Target]
    let mcp_servers: [Target]?
    let requires: [String]
    let needs_configuration: Bool?
    let mcp_paused_for_config: Bool?
    let hooks_count: Int?
    let hooks_active: Bool?
    let hooks_enabled: Bool?
    let plugin_hooks_enabled: Bool?
    let plugin: PluginMeta?
    let pages: [Page]?
    let skills: [Skill]?
}

extension MacApplicationPort {
    struct BranchConversationResult: Decodable, Sendable {
        struct ConversationRef: Decodable, Sendable { let id: String }
        let conversation: ConversationRef
    }

    func branchConversation(_ conversationID: String) throws -> String {
        let res: BranchConversationResult = try executeRPC("branch_conversation", ["conversation_id": conversationID])
        return res.conversation.id
    }

    struct PluginSkills: Decodable, Sendable {
        struct Item: Decodable, Sendable {
            let id, name, plugin_id, description, path: String
            let enabled: Bool
        }
        let skills: [Item]
    }

    func pluginSkills() throws -> [PluginSkills.Item] {
        let list: PluginSkills = try executeRPC("plugin_skills_list")
        return list.skills
    }

    func pluginConfiguration(_ id: String, revision: String? = nil, values: [String: AppleCoreJSONValue] = [:]) throws -> MacPluginConfiguration {
        if let revision {
            return try executeRPC("plugin_configuration_save", ["plugin_id": id, "revision": revision, "values": values])
        }
        return try executeRPC("plugin_configuration_get", ["plugin_id": id])
    }
}
