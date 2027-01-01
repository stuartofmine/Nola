// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Implements ChatMessage logic in the iOS UI layer.
// - Interfaces:
//   - ChatMessage
// - APIs:
//   - none
//
import Foundation

nonisolated enum ChatAgentTraceMeta {
    static let thinkingKey = "agentThinkingText"
    static let phaseKey = "agentTracePhase"

    static func values(thinking: String, phase: String?) -> [String: String] {
        var values: [String: String] = [:]
        let thinking = thinking.trimmingCharacters(in: .whitespacesAndNewlines)
        if !thinking.isEmpty {
            values[thinkingKey] = thinking
        }
        let phase = phase?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if !phase.isEmpty {
            values[phaseKey] = phase
        }
        return values
    }

    static func thinking(from meta: [String: String]?) -> String {
        meta?[thinkingKey] ?? ""
    }

    static func phase(from meta: [String: String]?) -> String? {
        let value = meta?[phaseKey]?.trimmingCharacters(in: .whitespacesAndNewlines)
        return value?.isEmpty == false ? value : nil
    }
}

nonisolated enum ChatConversationSurfaceMeta {
    static let liveKey = "nola.surface.live"
    static let placeholderKey = "nola.surface.placeholder"
    static let currentToolCallIDKey = "nola.surface.currentToolCallID"
    static let archivedActivityIDsKey = "nola.surface.archivedActivityIDs"
    static let stateKey = "nola.surface.messageState"
}

nonisolated struct ChatMessage: Identifiable, Equatable, Sendable {
    let id: UUID
    enum Role: Sendable { case user, assistant }
    let role: Role
    let content: String
    let includeInContext: Bool
    let thinking: String
    let thinkingFinished: Bool
    let hostToolEvents: [HostAgentToolEvent]
    let traceActivities: [AgentTraceActivity]
    let tracePhase: String?
    let taskProjection: AgentCoreTaskProjection?
    let canonicalParts: [IOSConversationProjectionV1.Part]
    let canonicalJournalCursor: IOSAssistantJournalCursor?
    let sourceReferences: [ChatSourceReference]
    let canonicalEventSequence: UInt64?
    let canonicalMessageRevision: UInt64?
    let metadata: [String: String]
    let replyAttribution: AppleReplyAttribution?
    /// Flat Host snapshots carry Core offsets; journal messages own ordered parts instead.
    let replyProgress: AppleReplyProgress?

    init(
        id: UUID = UUID(),
        role: Role,
        content: String,
        includeInContext: Bool = true,
        thinking: String = "",
        thinkingFinished: Bool = false,
        hostToolEvents: [HostAgentToolEvent] = [],
        traceActivities: [AgentTraceActivity] = [],
        tracePhase: String? = nil,
        taskProjection: AgentCoreTaskProjection? = nil,
        canonicalParts: [IOSConversationProjectionV1.Part] = [],
        canonicalJournalCursor: IOSAssistantJournalCursor? = nil,
        sourceReferences: [ChatSourceReference] = [],
        canonicalEventSequence: UInt64? = nil,
        canonicalMessageRevision: UInt64? = nil,
        metadata: [String: String] = [:],
        replyAttribution: AppleReplyAttribution? = nil,
        replyProgress: AppleReplyProgress? = nil
    ) {
        self.id = id
        self.role = role
        self.content = content
        self.includeInContext = includeInContext
        self.thinking = thinking
        self.thinkingFinished = thinkingFinished
        let resolvedHostToolEvents = IOSConversationProjectionPresenter.overlayCanonicalTools(
            on: hostToolEvents, parts: canonicalParts
        )
        self.hostToolEvents = resolvedHostToolEvents
        self.traceActivities = traceActivities
        self.tracePhase = tracePhase
        self.taskProjection = taskProjection
            ?? AgentCoreTaskProjectionMeta.decode(from: metadata, assistantMessageId: id)
        self.canonicalParts = canonicalParts
        self.canonicalJournalCursor = canonicalJournalCursor
        self.sourceReferences = sourceReferences
        self.canonicalEventSequence = canonicalEventSequence
        self.canonicalMessageRevision = canonicalMessageRevision
        self.metadata = metadata
        self.replyAttribution = replyAttribution
        self.replyProgress = replyProgress
    }
}

extension ChatMessage {
    var expertMentions: AppleExpertMentions? {
        for case .historical(_, _, let part) in canonicalParts where part.canonicalKind == "text" {
            if let mentions = part.expertMentions, mentions.runs(in: content) != nil { return mentions }
        }
        return nil
    }

    var withholdsLatestCanonicalText: Bool {
        for part in canonicalParts.reversed() {
            guard case .text(let text) = part else { continue }
            return !text.isDisclosed
        }
        return false
    }

    var disclosedCanonicalText: String {
        canonicalParts.compactMap { part -> String? in
            guard case .text(let text) = part, text.isDisclosed else { return nil }
            return text.markdown
        }.joined()
    }

    struct CompactionNote: Identifiable {
        let id: String
        let title: String
    }

    var compactionNotes: [CompactionNote] {
        canonicalParts.compactMap { part in
            guard case .journalDetail(let id, _, "context.compacted", let title, _) = part else { return nil }
            return CompactionNote(id: id, title: title)
        }
    }

    var canonicalTools: [IOSConversationProjectionV1.ToolPart] {
        canonicalParts.compactMap { part in
            guard case .tool(let value) = part else { return nil }
            return value
        }
    }

    var canonicalReasoningTitles: [String] {
        canonicalParts.compactMap { part in
            guard case .reasoning(let value) = part else { return nil }
            return value.title
        }
    }

    var canonicalAttachments: [IOSConversationProjectionV1.AttachmentPart] {
        canonicalParts.compactMap { part in
            guard case .attachment(let value) = part else { return nil }
            return value
        }
    }

    var isCanonicalLive: Bool {
        metadata[ChatConversationSurfaceMeta.liveKey] == "true"
    }
}

/// Project visible content once, so the answer, waiting dot and disclosure
/// agree even when the journal and transient stream arrive in different frames.
struct ChatAssistantPresentation {
    typealias Part = IOSConversationProjectionV1.Part
    let segments: [AppleMessagePartFlowSegment<Part>]
    let additionalReasoning: String
    let activeReasoning: String?
    let progressText: String
    let fallbackText: String
    let firstTextID: String?
    let active: Bool
    let activity: CorePresentationPolicy.ReplyActivity
    let activityTitle: String?
    let hasThoughts: Bool
    var hasStartedText: Bool { firstTextID != nil || !fallbackText.isEmpty }

    var leadingProcessSegment: AppleMessagePartFlowSegment<Part>? {
        segments.first?.kind == .process ? segments.first : nil
    }

    var nonLeadingSegments: ArraySlice<AppleMessagePartFlowSegment<Part>> {
        leadingProcessSegment == nil ? segments[...] : segments.dropFirst()
    }

    /// Keeps one stable SwiftUI view identity for `ChatSmoothStreamingMarkdownView` when a live
    /// streaming draft (`fallbackText`) commits into its single canonical `.text` part, so zero
    /// `UITextView` instances or cached Markdown partitions are destroyed at stream end.
    var primarySingleAnswerProse: (markdown: String, streaming: Bool)? {
        let rest = nonLeadingSegments
        if !fallbackText.isEmpty, rest.isEmpty {
            return (fallbackText, active)
        }
        guard fallbackText.isEmpty, rest.count == 1, let onlySegment = rest.first,
              onlySegment.kind == .content, onlySegment.parts.count == 1,
              case .text(let text) = onlySegment.parts[0],
              text.isDisclosed, !text.markdown.isEmpty else {
            return nil
        }
        return (text.markdown, active && !text.isFinal)
    }

    /// Copy, quote and share exactly the Markdown that is visible as the
    /// answer. Tool-only turns retain their labels, never private arguments
    /// or reasoning that is visible only in the expanded process.
    func textForActions(in message: ChatMessage) -> String {
        if !fallbackText.isEmpty { return fallbackText.trimmingCharacters(in: .whitespacesAndNewlines) }
        var answer = ""
        for segment in segments where segment.kind == .content {
            for case .text(let part) in segment.parts where part.isDisclosed { answer += part.markdown }
        }
        return answer.isEmpty ? message.toolActivityText : answer.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// Handoff and model preview can start a turn before a message exists.
    static func waitingForFirstPart(live: Bool, input: Bool, answer: Bool = false) -> Bool {
        CorePresentationPolicy.replyActivity(live: live, input: input, executing: false,
            answer: answer, thinking: false, history: false) == .waiting
    }

    init(message: ChatMessage, streaming: Bool, modelRetry: String? = nil, awaitingInteraction: Bool) {
        let interrupted = ChatResponseStatusPolicy.terminalState(message.metadata) != nil
        let isActive = streaming && !interrupted &&
            message.metadata[ChatConversationSurfaceMeta.stateKey] != IOSConversationProjectionV1.MessageState.completed.rawValue
        active = isActive
        var hasCanonicalText = false
        var hasReasoning = false
        var reasoningRunning = false
        var requiresInput = awaitingInteraction
        var liveSummary: String?
        var visible: [Part] = []
        for part in message.canonicalParts {
            switch part {
            case .source, .citation: continue
            case .text(let text):
                hasCanonicalText = true
                guard text.isDisclosed, text.markdown.contains(where: { !$0.isWhitespace }) else { continue }
            case .reasoning(let reasoning):
                if reasoning.state == .running { reasoningRunning = true }
                guard let summary = reasoning.summary, summary.contains(where: { !$0.isWhitespace }) else { continue }
                if reasoning.state == .running { liveSummary = summary }
                hasReasoning = true
            case .tool(let tool):
                if tool.state == .waitingForInput || tool.state == .waitingForPermission { requiresInput = true }
            default: break
            }
            visible.append(part)
        }
        func flowKind(_ part: Part) -> AppleMessagePartFlowKind? {
            switch part { case .text: .content; case .reasoning: .reasoning; case .tool: .tool; default: nil }
        }
        let events = message.hostToolEvents
        let progressIDs: Set<String> = interrupted ? [] :
            AppleMessagePartFlow.progressIDs(in: visible, id: \.partID, kind: flowKind)
        firstTextID = visible.first { part in
            guard case .text = part else { return false }
            return !progressIDs.contains(part.partID)
        }?.partID
        let hasFallbackText = !hasCanonicalText && message.content.contains(where: { !$0.isWhitespace })
        let hasExtraReasoning = !hasReasoning && message.thinking.contains(where: { !$0.isWhitespace })
        // A Host window may omit the tool rows. Its verified boundary still
        // belongs to this exact response, including a restored history.
        let split = hasFallbackText && !interrupted ? message.replyProgress?.split(message.content) : nil
        fallbackText = split?.answer ?? (hasFallbackText ? message.content : "")
        progressText = split?.progress ?? ""
        additionalReasoning = hasExtraReasoning ? message.thinking : ""
        if hasExtraReasoning && isActive {
            if let progress = message.replyProgress {
                // A nil start means there is no current public reasoning,
                // even if the snapshot still holds an earlier step's text.
                liveSummary = progress.activeReasoning(in: message.thinking)
            } else if !message.thinkingFinished {
                liveSummary = message.thinking
            }
        }
        activeReasoning = liveSummary
        hasThoughts = hasReasoning || hasExtraReasoning
        let hasProcess = split != nil || !events.isEmpty || hasExtraReasoning || hasReasoning
        let answering = hasFallbackText ? liveSummary == nil && message.replyProgress?.betweenSteps(in: message.content) != true :
            AppleMessagePartFlow.answerFollowsActivity(visible, kind: flowKind)
        // Trace carries explicit Core phase IDs. Never classify a tool by its
        // display string or treat a finished question as an outstanding input.
        let phase = message.tracePhase
        let step: String.LocalizationValue? = switch phase {
        case "compacting": "chat.assistant.phase.compacting"
        case "planning": "chat.assistant.phase.planning"
        case "searching", "retrieving": "chat.assistant.phase.searching"
        case "verifying": "chat.assistant.phase.verifying"
        default: nil
        }
        let runningTool = events.contains { $0.status == .running }
        let projection = CorePresentationPolicy.replyActivity(
            live: isActive,
            input: requiresInput || events.contains { $0.status == .permissionRequired },
            executing: modelRetry == nil && (runningTool || step != nil),
            answer: answering && (modelRetry == nil || !hasProcess),
            thinking: reasoningRunning || liveSummary != nil || phase == "thinking" || phase == "reasoning",
            history: hasProcess || !visible.isEmpty
        )
        activity = projection
        // A running tool already supplies its own title. Other live phases
        // replace the label in place, even when earlier details remain open.
        let title: String? = switch projection {
        case .thinking: modelRetry ?? L10n.chatThinkingActive
        case .executing where !runningTool: step.map { String(localized: $0) }
        default: nil
        }
        activityTitle = title
        segments = ChatExecutionProcessPolicy.segments(visible, progressIDs: progressIDs,
            needsActivity: hasProcess || projection == .waiting || title != nil)
    }
}

enum ChatMessageDraftReducer {
    /// Retains already-hydrated journal cursors, canonical parts, and attachment captions
    /// when reconciling a fresh projection window onto the currently displayed conversation,
    /// avoiding wiping N historical journal cursors and triggering N back-to-back re-hydration diffs.
    @MainActor static func preservingHydratedJournals(
        in persisted: [ChatMessage], existing: [ChatMessage]
    ) -> [ChatMessage] {
        guard !existing.isEmpty else { return persisted }
        var existingByID: [UUID: ChatMessage] = [:]
        existingByID.reserveCapacity(existing.count)
        for msg in existing { existingByID[msg.id] = msg }
        return persisted.map { rendered in
            guard let old = existingByID[rendered.id] else { return rendered }
            if rendered.role == .user && old.role == .user
                && old.metadata[ChatAttachmentMessagePayload.metadataKey] != nil
                && (old.canonicalMessageRevision == nil || old.canonicalMessageRevision == rendered.canonicalMessageRevision) {
                var metadata = old.metadata
                metadata.merge(rendered.metadata) { _, canonical in canonical }
                return ChatMessage(
                    id: rendered.id, role: rendered.role, content: old.content,
                    includeInContext: old.includeInContext, thinking: rendered.thinking,
                    thinkingFinished: rendered.thinkingFinished, hostToolEvents: rendered.hostToolEvents,
                    traceActivities: old.traceActivities, tracePhase: rendered.tracePhase,
                    taskProjection: old.taskProjection, canonicalParts: rendered.canonicalParts,
                    canonicalJournalCursor: rendered.canonicalJournalCursor,
                    sourceReferences: rendered.sourceReferences,
                    canonicalEventSequence: rendered.canonicalEventSequence,
                    canonicalMessageRevision: rendered.canonicalMessageRevision,
                    metadata: metadata, replyAttribution: rendered.replyAttribution ?? old.replyAttribution
                )
            }
            guard rendered.role == .assistant, let cursor = old.canonicalJournalCursor,
                  old.metadata["nola.canonicalMessageID"] == rendered.metadata["nola.canonicalMessageID"] else {
                return rendered
            }
            var metadata = old.metadata
            metadata.merge(rendered.metadata) { _, canonical in canonical }
            return ChatMessage(
                id: rendered.id, role: .assistant, content: old.content,
                includeInContext: old.includeInContext, thinking: old.thinking,
                thinkingFinished: old.thinkingFinished || rendered.thinkingFinished,
                hostToolEvents: old.hostToolEvents, traceActivities: old.traceActivities,
                tracePhase: rendered.tracePhase ?? old.tracePhase, taskProjection: old.taskProjection,
                canonicalParts: old.canonicalParts, canonicalJournalCursor: cursor,
                sourceReferences: old.sourceReferences,
                canonicalEventSequence: rendered.canonicalEventSequence,
                canonicalMessageRevision: rendered.canonicalMessageRevision,
                metadata: metadata, replyAttribution: rendered.replyAttribution ?? old.replyAttribution
            )
        }
    }

    @MainActor static func unappliedJournalHeads(
        _ heads: [IOSAssistantJournalCursor], in messages: [ChatMessage]
    ) -> [IOSAssistantJournalCursor] {
        guard !heads.isEmpty, !messages.isEmpty else { return heads }
        var appliedByAssistantID: [String: IOSAssistantJournalCursor] = [:]
        for msg in messages where msg.role == .assistant {
            if let cursor = msg.canonicalJournalCursor {
                appliedByAssistantID[cursor.identity.assistant_message_id] = cursor
            }
        }
        return heads.filter { head in
            guard let existing = appliedByAssistantID[head.identity.assistant_message_id],
                  existing.identity == head.identity,
                  let existingSeq = UInt64(existing.sequence),
                  let headSeq = UInt64(head.sequence) else { return true }
            return headSeq > existingSeq
        }
    }

    /// Attach complete Core task handles only to their exact journal Run owner.
    /// This remains active after model streaming has ended and on cold reload.
    @MainActor static func applyTaskProjection(
        _ projection: AgentCoreTaskProjection, in messages: inout [ChatMessage], conversationID: String
    ) {
        guard !projection.tasks.isEmpty else { return }
        for index in messages.indices where messages[index].role == .assistant {
            let current = messages[index]
            guard let identity = current.canonicalJournalCursor?.identity,
                  IOSCommittedAssistantProjection.sameConversation(identity.conversation_id, conversationID),
                  current.metadata["nola.canonicalMessageID"] == identity.assistant_message_id,
                  projection.revision >= (current.taskProjection?.revision ?? 0) else { continue }
            // The caller supplies the Core projection validated for this conversation.
            // Core session IDs are not Conversation IDs; the journal Run is
            // the exact message owner within that already-scoped projection.
            let tasks = projection.orderedTasks.filter {
                $0.ownerTurnId == identity.run_id && $0.isValid
            }
            guard !tasks.isEmpty else { continue }
            let scoped = AgentCoreTaskProjection(revision: projection.revision, order: tasks.map(\.id),
                tasks: Dictionary(uniqueKeysWithValues: tasks.map { ($0.id, $0) }),
                guidance: projection.guidance?.filter { key, _ in tasks.contains { $0.id == key } })
            guard scoped != current.taskProjection else { continue }
            messages[index] = ChatMessage(id: current.id, role: current.role, content: current.content,
                includeInContext: current.includeInContext, thinking: current.thinking,
                thinkingFinished: current.thinkingFinished, hostToolEvents: current.hostToolEvents,
                traceActivities: current.traceActivities, tracePhase: current.tracePhase,
                taskProjection: scoped,
                canonicalParts: current.canonicalParts, canonicalJournalCursor: current.canonicalJournalCursor,
                sourceReferences: current.sourceReferences, canonicalEventSequence: current.canonicalEventSequence,
                canonicalMessageRevision: current.canonicalMessageRevision, metadata: current.metadata,
                replyAttribution: current.replyAttribution)
        }
    }

    /// Journal sequence orders content only; it must never advance the Store
    /// metadata clock or allow a streaming draft to resurrect retired content.
    @MainActor @discardableResult
    static func applyJournalContent(
        _ content: IOSJournalMessageContent, in messages: inout [ChatMessage], conversationID: String
    ) -> Bool {
        let cursor = content.cursor
        guard IOSCommittedAssistantProjection.sameConversation(cursor.identity.conversation_id, conversationID),
              let sequence = UInt64(cursor.sequence),
              let index = messages.lastIndex(where: {
                  $0.role == .assistant && $0.metadata["nola.canonicalMessageID"] == cursor.identity.assistant_message_id
              }) else { return false }
        let current = messages[index]
        if let previous = current.canonicalJournalCursor {
            guard previous.identity == cursor.identity, let previousSequence = UInt64(previous.sequence),
                  sequence > previousSequence else { return false }
        }
        let reasoningFinished = !content.reasoning.isEmpty && content.parts.allSatisfy {
            if case .reasoning(let part) = $0 {
                return part.state == .completed || part.state == .sealed || part.state == .cancelled || part.state == .failed
            }
            return true
        }
        messages[index] = ChatMessage(
            id: current.id, role: current.role, content: content.text,
            includeInContext: current.includeInContext, thinking: content.reasoning,
            thinkingFinished: reasoningFinished,
            hostToolEvents: content.parts.compactMap(IOSConversationProjectionPresenter.toolEvent),
            traceActivities: current.traceActivities, tracePhase: current.tracePhase,
            taskProjection: current.taskProjection,
            canonicalParts: content.parts, canonicalJournalCursor: cursor,
            sourceReferences: IOSConversationProjectionPresenter.sourceReferences(from: content.parts),
            canonicalEventSequence: current.canonicalEventSequence,
            canonicalMessageRevision: current.canonicalMessageRevision, metadata: current.metadata,
            replyAttribution: current.replyAttribution)
        return true
    }

    /// Only durable Application facts may introduce successor user/assistant
    /// bubbles. Never reassign the streaming submission's root identity.
    @MainActor static func applyJournalPresentation(
        _ update: IOSCommittedJournalPresentation, in messages: inout [ChatMessage], conversationID: String
    ) {
        guard IOSCommittedAssistantProjection.sameConversation(update.conversationID, conversationID) else { return }
        for projected in update.messages {
            guard let rendered = IOSConversationProjectionPresenter.message(
                from: projected, activeRun: update.activeRun, surface: update.surface) else { continue }
            let index = messages.firstIndex { $0.id == rendered.id }
            let old = index.map { messages[$0] }
            guard old?.canonicalEventSequence.map({ update.eventSequence >= $0 }) ?? true,
                  old?.canonicalMessageRevision.map({ projected.revision >= $0 }) ?? true else { continue }
            var metadata = old?.metadata ?? [:]
            metadata.merge(rendered.metadata) { _, canonical in canonical }
            let journal = old?.canonicalJournalCursor != nil ? old : nil
            // The submitted attachment bubble already has separate chips. Its
            // model prompt includes the extracted document, which would resize
            // the entire timeline when the first journal update arrives.
            let keepsAttachmentCaption = rendered.role == .user && old?.role == .user
                && old?.metadata[ChatAttachmentMessagePayload.metadataKey] != nil
                && (old?.canonicalMessageRevision == nil || old?.canonicalMessageRevision == projected.revision)
            let body = keepsAttachmentCaption ? old?.content : journal?.content
            let next = ChatMessage(id: rendered.id, role: rendered.role, content: body ?? rendered.content,
                includeInContext: old?.includeInContext ?? true, thinking: journal?.thinking ?? rendered.thinking,
                thinkingFinished: journal?.thinkingFinished ?? rendered.thinkingFinished,
                hostToolEvents: journal?.hostToolEvents ?? rendered.hostToolEvents,
                traceActivities: old?.traceActivities ?? [], tracePhase: rendered.tracePhase,
                taskProjection: old?.taskProjection,
                canonicalParts: journal?.canonicalParts ?? rendered.canonicalParts,
                canonicalJournalCursor: journal?.canonicalJournalCursor,
                sourceReferences: journal?.sourceReferences ?? rendered.sourceReferences,
                canonicalEventSequence: update.eventSequence, canonicalMessageRevision: projected.revision,
                metadata: metadata,
                replyAttribution: rendered.replyAttribution ?? old?.replyAttribution)
            if let index { messages[index] = next } else { messages.append(next) }
        }
    }

    /// Merge only a committed, exact-owner query. Rich metadata must not rewind
    /// a newer streaming body; review withholding is an explicit exception.
    @MainActor @discardableResult
    static func applyCommitted(
        _ snapshot: IOSCommittedAssistantProjection,
        in messages: inout [ChatMessage],
        conversationID: String
    ) -> Bool {
        guard snapshot.belongs(to: conversationID),
              let rendered = IOSConversationProjectionPresenter.message(
                  from: snapshot.message, activeRun: snapshot.activeRun, surface: snapshot.surface
              ),
              let index = messages.lastIndex(where: { $0.id == rendered.id && $0.role == .assistant })
        else { return false }
        let current = messages[index]
        guard current.metadata["nola.canonicalMessageID"].map({ $0 == snapshot.message.messageID }) ?? true,
              current.canonicalEventSequence.map({ snapshot.eventSequence >= $0 }) ?? true,
              current.canonicalMessageRevision.map({ snapshot.message.revision >= $0 }) ?? true
        else { return false }
        var metadata = current.metadata
        metadata.merge(rendered.metadata) { _, committed in committed }
        messages[index] = ChatMessage(
            id: current.id, role: .assistant,
            content: rendered.withholdsLatestCanonicalText || current.content.isEmpty
                ? rendered.content : current.content,
            includeInContext: current.includeInContext,
            thinking: current.thinking.isEmpty ? rendered.thinking : current.thinking,
            thinkingFinished: current.thinkingFinished || rendered.thinkingFinished,
            hostToolEvents: current.hostToolEvents, traceActivities: current.traceActivities,
            tracePhase: current.tracePhase, taskProjection: current.taskProjection,
            canonicalParts: current.canonicalJournalCursor == nil ? rendered.canonicalParts : current.canonicalParts,
            canonicalJournalCursor: current.canonicalJournalCursor,
            sourceReferences: current.canonicalJournalCursor == nil ? rendered.sourceReferences : current.sourceReferences,
            canonicalEventSequence: snapshot.eventSequence,
            canonicalMessageRevision: snapshot.message.revision, metadata: metadata,
            replyAttribution: rendered.replyAttribution ?? current.replyAttribution
        )
        return true
    }

    @discardableResult
    static func upsertAssistant(
        in messages: inout [ChatMessage],
        assistantID: UUID,
        afterUserID userID: UUID,
        content: String? = nil,
        thinking: String? = nil,
        thinkingFinished: Bool? = nil,
        hostToolEvents: [HostAgentToolEvent]? = nil,
        traceActivities: [AgentTraceActivity]? = nil,
        tracePhase: String? = nil,
        taskProjection: AgentCoreTaskProjection? = nil,
        metadata: [String: String]? = nil
    ) -> Bool {
        if let index = messages.lastIndex(where: { $0.id == assistantID }) {
            let current = messages[index]
            // Once the journal owns the content, a draft may still add trace or task information.
            if current.canonicalJournalCursor != nil, metadata == nil,
               traceActivities == nil || traceActivities == current.traceActivities,
               tracePhase == nil || tracePhase == current.tracePhase,
               taskProjection == nil || taskProjection == current.taskProjection {
                return false
            }
            var resolvedMetadata = metadata ?? current.metadata
            if current.canonicalEventSequence != nil {
                for key in ["nola.canonicalMessageID", ChatConversationSurfaceMeta.liveKey,
                    ChatConversationSurfaceMeta.placeholderKey, ChatConversationSurfaceMeta.stateKey,
                    ChatConversationSurfaceMeta.archivedActivityIDsKey, ChatConversationSurfaceMeta.currentToolCallIDKey] {
                    if let value = current.metadata[key] { resolvedMetadata[key] = value }
                }
            }
            messages[index] = ChatMessage(
                id: current.id,
                role: .assistant,
                content: current.canonicalJournalCursor != nil ? current.content :
                    (current.withholdsLatestCanonicalText ? current.disclosedCanonicalText : content ?? current.content),
                includeInContext: current.includeInContext,
                thinking: current.canonicalJournalCursor != nil ? current.thinking : thinking ?? current.thinking,
                thinkingFinished: current.canonicalJournalCursor != nil ? current.thinkingFinished : thinkingFinished ?? current.thinkingFinished,
                hostToolEvents: current.canonicalJournalCursor != nil ? current.hostToolEvents : hostToolEvents ?? current.hostToolEvents,
                traceActivities: traceActivities ?? current.traceActivities,
                tracePhase: tracePhase ?? current.tracePhase,
                taskProjection: taskProjection ?? current.taskProjection,
                canonicalParts: current.canonicalParts,
                canonicalJournalCursor: current.canonicalJournalCursor,
                sourceReferences: current.sourceReferences,
                canonicalEventSequence: current.canonicalEventSequence,
                canonicalMessageRevision: current.canonicalMessageRevision,
                metadata: resolvedMetadata,
                replyAttribution: current.replyAttribution
            )
            return true
        }

        let draft = ChatMessage(
            id: assistantID,
            role: .assistant,
            content: content ?? "",
            includeInContext: true,
            thinking: thinking ?? "",
            thinkingFinished: thinkingFinished ?? false,
            hostToolEvents: hostToolEvents ?? [],
            traceActivities: traceActivities ?? [],
            tracePhase: tracePhase,
            taskProjection: taskProjection,
            metadata: metadata ?? [:]
        )
        if let userIndex = messages.firstIndex(where: { $0.id == userID }) {
            messages.insert(draft, at: min(messages.index(after: userIndex), messages.endIndex))
        } else {
            messages.append(draft)
        }
        return true
    }
}
