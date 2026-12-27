// SPDX-License-Identifier: AGPL-3.0-only
// Stateless adapter from the versioned Core projection to iOS view models.

import Foundation
import os

nonisolated enum IOSConversationProjectionPresenter {
    static func messages(from projection: IOSConversationProjectionV1) -> [ChatMessage] {
        let byID = Dictionary(projection.messages.map { ($0.messageID, $0) }, uniquingKeysWith: { _, latest in latest })
        var seen = Set<String>()
        let orderedIDs = (
            projection.surface.committedMessageIDs
                + [projection.surface.liveMessageID].compactMap { $0 }
                + projection.messages.map(\.messageID)
        ).filter { seen.insert($0).inserted }
        return orderedIDs.compactMap { id in
            byID[id].flatMap {
                message(from: $0, activeRun: projection.activeRun, surface: projection.surface)
            }
        }
    }

    static func message(
        from projected: IOSConversationProjectionV1.Message,
        activeRun: IOSConversationProjectionV1.RunActivity?,
        surface: IOSConversationProjectionV1.Surface? = nil
    ) -> ChatMessage? {
        guard projected.role != .system else { return nil }
        let role: ChatMessage.Role = projected.role == .user ? .user : .assistant
        let content = projected.parts.compactMap { part -> String? in
            switch part {
            case .text(let value): return value.isDisclosed ? value.markdown : nil
            case .uiAction(let value): return value.summary
            case .historical(_, _, let projection):
                if projection.canonicalKind == "reasoning", projection.decodedText != nil { return nil }
                return projection.timelineText
            default: return nil
            }
        }.joined()
        let reasoning = projected.parts.compactMap { part -> String? in
            switch part {
            case .reasoning(let value): return value.summary
            case .historical(_, _, let projection) where projection.canonicalKind == "reasoning": return projection.decodedText
            default: return nil
            }
        }.joined()
        let currentToolCallID = projected.parts.compactMap { part -> String? in
            guard part.partID == surface?.currentActivityPartID,
                  case .tool(let value) = part
            else { return nil }
            return value.toolCallID
        }.first
        let ownsActivePart = activeRun?.activePartID.map { activeID in
            projected.parts.contains { $0.partID == activeID }
        } ?? false
        var metadata = ["nola.canonicalMessageID": projected.messageID]
        if role == .user, let payload = projected.attachmentPayload {
            metadata[ChatAttachmentMessagePayload.metadataKey] = payload
        }
        metadata[ChatConversationSurfaceMeta.stateKey] = projected.state.rawValue
        if projected.state == .failed, let error = projected.error {
            metadata["nola.failureMessage"] = error
        }
        if let surface {
            metadata[ChatConversationSurfaceMeta.liveKey] = String(surface.liveMessageID == projected.messageID)
            metadata[ChatConversationSurfaceMeta.placeholderKey] = String(
                surface.liveMessageID == projected.messageID && surface.showAssistantPlaceholder
            )
            metadata[ChatConversationSurfaceMeta.archivedActivityIDsKey] =
                surface.archivedActivityPartIDs.joined(separator: "\u{1F}")
            if let currentToolCallID {
                metadata[ChatConversationSurfaceMeta.currentToolCallIDKey] = currentToolCallID
            }
        }
        return ChatMessage(
            id: UUID(uuidString: projected.messageID)
                ?? IOSCanonicalMessageIdentity.stableUUID(for: projected.messageID),
            role: role,
            content: content,
            includeInContext: true,
            thinking: reasoning,
            thinkingFinished: projected.state != .running && projected.state != .pending,
            tracePhase: ownsActivePart ? activeRun?.displayKey : nil,
            canonicalParts: projected.parts,
            sourceReferences: sourceReferences(from: projected.parts),
            canonicalMessageRevision: projected.revision,
            metadata: metadata,
            replyAttribution: projected.replyAttribution
        )
    }

    nonisolated static func toolEvent(
        _ part: IOSConversationProjectionV1.Part
    ) -> HostAgentToolEvent? {
        guard case .tool(let value) = part else { return nil }
        return toolEvent(from: value)
    }

    nonisolated static func toolEvent(
        from value: IOSConversationProjectionV1.ToolPart,
        preservingPresentationFrom previous: HostAgentToolEvent? = nil
    ) -> HostAgentToolEvent {
        let presentation = previous.flatMap { $0.id == value.toolCallID ? $0 : nil }
        let status: HostAgentToolEvent.Status
        switch value.state {
        case .pending, .running, .waitingForInput: status = .running
        case .waitingForPermission: status = .permissionRequired
        case .completed, .sealed: status = .succeeded
        case .cancelled: status = .cancelled
        case .failed: status = .failed
        }
        let arguments = value.input.displayText
        let result = value.output?.displayText ?? value.outputPreview ?? ""
        if let presentation, presentation.name == value.capabilityID,
           presentation.argsPreview == arguments, presentation.display == value.title,
           presentation.status == status, presentation.text == result {
            return presentation
        }
        return HostAgentToolEvent(
            id: value.toolCallID,
            name: value.capabilityID,
            argsPreview: arguments,
            status: status,
            display: value.title,
            text: result,
            screenshotURL: presentation?.screenshotURL, finalURL: presentation?.finalURL,
            pageTitle: presentation?.pageTitle, downloadURL: presentation?.downloadURL,
            downloadFilename: presentation?.downloadFilename, screenshotWarning: presentation?.screenshotWarning,
            sensitive: presentation?.containsSensitiveData ?? false
        )
    }

    /// Canonical facts always win for an owned call, including after a late
    /// legacy draft update. Uncommitted trace is not a source of these facts.
    nonisolated static func overlayCanonicalTools(
        on events: [HostAgentToolEvent], parts: [IOSConversationProjectionV1.Part]
    ) -> [HostAgentToolEvent] {
        let tools = parts.compactMap { part -> IOSConversationProjectionV1.ToolPart? in
            guard case .tool(let tool) = part else { return nil }
            return tool
        }
        if events.isEmpty { return tools.map { toolEvent(from: $0) } }
        // Deltas and snapshots can describe the same call. Keep a single row
        // in Core order, with uncommitted events following the canonical parts.
        var byID = Dictionary(events.map { ($0.id, $0) }, uniquingKeysWith: { _, newer in newer })
        var result = [HostAgentToolEvent]()
        result.reserveCapacity(max(events.count, tools.count))
        for tool in tools {
            result.append(toolEvent(from: tool, preservingPresentationFrom: byID.removeValue(forKey: tool.toolCallID)))
        }
        for event in events where !byID.isEmpty {
            if let latest = byID.removeValue(forKey: event.id) { result.append(latest) }
        }
        return result
    }

    static func sourceReferences(from parts: [IOSConversationProjectionV1.Part]) -> [ChatSourceReference] {
        var sources = [String: IOSConversationProjectionV1.SourcePart]()
        for case .source(let source) in parts { sources[source.sourceID] = source }
        var cited = Set<String>()
        var references = [ChatSourceReference]()
        for case .citation(let citation) in parts {
            cited.insert(citation.sourceID)
            let source = sources[citation.sourceID]
            references.append(ChatSourceReference(id: citation.citationID,
                sourceID: citation.sourceID, citationID: citation.citationID,
                title: citation.title, uri: citation.uri, mimeType: citation.mimeType ?? source?.mimeType,
                location: citation.location, originToolCallID: citation.originToolCallID,
                memoryUsage: source?.evidence?.usage,
                rangeStart: citation.rangeStart, rangeEnd: citation.rangeEnd))
        }
        for case .source(let source) in parts where !cited.contains(source.sourceID) {
            references.append(ChatSourceReference(id: source.sourceID, sourceID: source.sourceID,
                title: source.title, uri: source.uri, mimeType: source.mimeType, memoryUsage: source.evidence?.usage))
        }
        return references
    }
}

/// One immutable page for a single navigation. Never reused across later opens.
nonisolated struct IOSOpeningHistory: Sendable {
    static let log = os.Logger(subsystem: "com.gaojc.Nola", category: "HistoryOpening")
    let started: ContinuousClock.Instant
    let owner: UUID
    let window: IOSConversationProjectionWindowV1
    let messages: [ChatMessage]

    /// One transfer from the selected row to its destination. The worker can
    /// run while SwiftUI builds the first navigation stack. It never caches a
    /// page for a subsequent visit, or supplies a different Core revision.
    @MainActor final class Request {
        private let owner: UUID
        private let revision: UInt64?
        private var worker: Task<IOSOpeningHistory, Error>?

        init(owner: UUID, revision: UInt64?, runtime: IOSApplicationRuntime, started: ContinuousClock.Instant) {
            self.owner = owner
            self.revision = revision
            worker = IOSOpeningHistory.start(owner: owner, runtime: runtime, started: started)
        }

        deinit { worker?.cancel() }

        func take(for id: UUID, revision: UInt64?) -> Task<IOSOpeningHistory, Error>? {
            defer { worker = nil }
            guard id == owner, revision == self.revision else {
                worker?.cancel()
                return nil
            }
            return worker
        }
    }

    static func start(owner: UUID, runtime: IOSApplicationRuntime, started: ContinuousClock.Instant = .now) -> Task<Self, Error> {
        Task.detached(priority: .userInitiated) {
            try Task.checkCancellation()
            let reading = ContinuousClock.now
            log.debug("Beginning read after \(String(describing: started.duration(to: reading)), privacy: .public)")
            let window = try runtime.loadConversationProjectionWindowV1(
                id: owner.uuidString, beforeOrdinal: nil, limit: 80, contentByteLimit: 512_000)
            try Task.checkCancellation()
            guard UUID(uuidString: window.projection.conversationID) == owner else {
                throw CocoaError(.fileReadCorruptFile)
            }
            let readEnd = ContinuousClock.now
            let messages = IOSConversationProjectionPresenter.messages(from: window.projection)
            log.debug("Read and decode \(String(describing: reading.duration(to: readEnd)), privacy: .public), present \(String(describing: readEnd.duration(to: .now)), privacy: .public)")
            return Self(started: started, owner: owner, window: window, messages: messages)
        }
    }
}
