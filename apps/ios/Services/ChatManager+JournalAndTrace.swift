// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Agent trace reduction, committed assistant projection, and journal window presentation for ChatManager.
//
import Foundation
import Combine
import os
import SwiftUI
import UIKit
import UniformTypeIdentifiers

extension ChatManager {
    /// New words or steps arrived: whatever the reply waited for is over.
    func replyGoesOn() {
        if modelRetry != nil { modelRetry = nil }
    }

    func beginAgentTrace(conversationId: UUID?, assistantMessageID: String?) {
        replyGoesOn()
        let conversationIdentity = conversationId?.uuidString ?? ""
        let messageIdentity = assistantMessageID
        if agentTraceReducer.projection.lastSequence == 0,
           agentTraceContext.conversationId == conversationIdentity,
           agentTraceContext.messageId == messageIdentity {
            return
        }
        agentTraceReducer = AgentTraceReducer()
        webAgentTaskProjectionReducer = AgentCoreTaskProjectionReducer()
        agentTaskProjection = AgentCoreTaskProjection()
        agentTraceContext = AgentTraceContext(
            conversationId: conversationIdentity,
            messageId: messageIdentity
        )
        let projection = agentTraceReducer.projection
        if !projection.isVisuallyEquivalent(to: agentTraceProjection) {
            agentTraceProjection = projection
        }
        currentResponse = ""
        thinking = ""
        let projectedToolEvents = projection.hostToolEvents
        if !projectedToolEvents.isEmpty, hostToolEvents != projectedToolEvents {
            hostToolEvents = projectedToolEvents
        }
    }

    /// Creates the assistant run before work starts so SwiftUI can install one
    /// stable bubble identity before the first transport event arrives.
    public func prepareAgentTrace(
        conversationId: UUID?,
        canonicalAssistantMessageID: String
    ) {
        if !isConversationExecution {
            conversationId.flatMap { conversationExecutions[$0] }?.prepareAgentTrace(
                conversationId: conversationId, canonicalAssistantMessageID: canonicalAssistantMessageID)
            return
        }
        beginAgentTrace(
            conversationId: conversationId,
            assistantMessageID: canonicalAssistantMessageID
        )
    }

    @discardableResult
    func applyAgentTrace(_ event: AgentTraceEvent) -> AgentTraceApplyResult {
        let result = agentTraceReducer.apply(event)
        guard result == .applied else {
            let reason: String
            switch result {
            case .gap(let expected, let received):
                reason = "gap expected=\(expected) received=\(received)"
            case .outOfOrder(let last, let received):
                reason = "out_of_order last=\(last) received=\(received)"
            case .duplicate:
                reason = "duplicate"
            case .applied:
                reason = "applied"
            }
            logger.log(.warn, "ChatManager", "Agent trace event was not applied", metadata: [
                "kind": event.kind.rawValue,
                "sequence": String(event.sequence),
                "eventId": event.eventId,
                "reason": reason,
            ])
            return result
        }
        let projection = agentTraceReducer.projection
        if !projection.isVisuallyEquivalent(to: agentTraceProjection) {
            agentTraceProjection = projection
        }
        // Both local and remote traces are diagnostics. Text and reasoning
        // come exclusively from committed journal reads, never trace deltas.
        let projectedToolEvents = projection.hostToolEvents
        if hostToolEvents != projectedToolEvents {
            hostToolEvents = projectedToolEvents
        }
        if let usage = projection.usage,
           let conversationId = currentConversationId,
           usage.promptTokenLimit > 0 || usage.contextWindowTokens > 0 {
            // Trace is only a wakeup. Request identity, diagnostics and billing
            // are read together from their committed canonical sources.
            refreshCommittedContextUsage(conversationID: conversationId)
        }
        return result
    }

    func observeCommittedAssistant(
        conversationID: String, assistantMessageID: String, generation: UInt64
    ) {
        committedAssistantOwner = IOSCommittedAssistantOwner(
            conversationID: conversationID, assistantMessageID: assistantMessageID,
            generation: generation
        )
        committedAssistantProjection = nil
    }

    func ownsCommittedAssistantProjection(_ snapshot: IOSCommittedAssistantProjection) -> Bool {
        if !isConversationExecution { return selectedExecution?.ownsCommittedAssistantProjection(snapshot) == true }
        guard let owner = committedAssistantOwner, owner.generation == activeGenerationId else { return false }
        return snapshot.belongs(to: owner)
    }

    func refreshCommittedAssistant(owner: IOSCommittedAssistantOwner? = nil,
                                   startingAt window: IOSConversationProjectionWindowV1? = nil) async {
        guard let owner = owner ?? committedAssistantOwner,
              committedAssistantOwner == owner, activeGenerationId == owner.generation else { return }
        if let window {
            if let snapshot = IOSCommittedAssistantProjection(window: window, owner: owner) {
                // applyLocalJournalWindow has already queued the visible heads.
                publishCommittedAssistant(snapshot, owner: owner, refreshContent: false)
                return
            }
            guard window.hasMore, window.beforeOrdinal != nil else { return }
        }
        do {
            guard let snapshot = try await IOSCommittedAssistantProjection.load(
                from: container.applicationRuntime, owner: owner, beforeOrdinal: window?.beforeOrdinal
            ), !Task.isCancelled else { return }
            publishCommittedAssistant(snapshot, owner: owner)
        } catch is CancellationError { return }
        catch {
            logger.log(.warn, "ChatManager", "Failed to refresh committed assistant facts", metadata: [
                "conversationId": owner.conversationID, "error": error.localizedDescription
            ])
        }
    }

    func publishCommittedAssistant(_ snapshot: IOSCommittedAssistantProjection, owner: IOSCommittedAssistantOwner,
                                   refreshContent: Bool = true) {
        guard committedAssistantOwner == owner, activeGenerationId == owner.generation,
              snapshot.belongs(to: owner),
              committedAssistantProjection.map({ snapshot.isNotOlder(than: $0) }) ?? true else { return }
        // Cursors fence repeat queries without deeply comparing large JSON.
        if refreshContent, let cursor = snapshot.journalCursor { refreshJournalPresentations([cursor]) }
        if committedAssistantProjection?.journalCursor?.identity == snapshot.journalCursor?.identity,
           committedAssistantProjection?.eventSequence == snapshot.eventSequence,
           committedAssistantProjection?.message.revision == snapshot.message.revision,
           committedAssistantProjection?.message.state == snapshot.message.state,
           committedAssistantProjection?.activeRun == snapshot.activeRun { return }
        committedAssistantProjection = snapshot
    }

    func requireJournalSourceHost(_ provider: WebAgentProvider?) throws -> String {
        guard let host = provider?.journalSourceHostID, !host.isEmpty else {
            throw IOSApplicationRuntimeError.rejected("Remote Run requires the paired source Host identity")
        }
        return host
    }

    func requireJournalClient(_ provider: WebAgentProvider?) throws -> String {
        guard let client = provider?.observationClientID, !client.isEmpty else {
            throw IOSApplicationRuntimeError.rejected("Remote submission requires paired client identity")
        }
        return client
    }

    func ownsCommittedJournalPresentation(_ update: IOSCommittedJournalPresentation) -> Bool {
        if !isConversationExecution { return selectedExecution?.ownsCommittedJournalPresentation(update) == true }
        return update.generation == activeGenerationId && currentConversationId.map {
            IOSCommittedAssistantProjection.sameConversation($0.uuidString, update.conversationID)
        } == true
    }

    @discardableResult
    func refreshRemoteJournalPresentation(_ consumer: IOSAssistantJournalConsumer, forceWindow: Bool = false, settling: IOSCommittedAssistantOwner? = nil) async -> IOSCommittedAssistantProjection? {
        guard let admission = consumer.admissionCursor, let conversation = currentConversationId,
              IOSCommittedAssistantProjection.sameConversation(conversation.uuidString, admission.identity.conversation_id) else { return nil }
        do {
            let generation = activeGenerationId
            let isCurrent = { self.activeGenerationId == generation && self.currentConversationId == conversation }
            if let window = try await remoteJournalPresentationCache.loadIfNeeded(admission: admission,
                generation: generation, cursor: consumer.receivedAssistantCursor, force: forceWindow,
                isCurrent: isCurrent, readWindow: { before in
                    try await self.container.applicationRuntime.loadConversationProjectionWindowV1Async(
                        id: admission.identity.conversation_id, beforeOrdinal: before, limit: 80, contentByteLimit: 512_000)
                }) {
                guard isCurrent() else { return nil }
                committedJournalPresentation = IOSCommittedJournalPresentation(
                    conversationID: window.projection.conversationID, generation: activeGenerationId,
                    eventSequence: window.eventSequence, messages: window.projection.messages,
                    activeRun: window.projection.activeRun, surface: window.projection.surface)
                if let settling {
                    refreshJournalPresentations(window.assistantJournalHeads.filter { $0.identity.assistant_message_id != settling.assistantMessageID })
                    return IOSCommittedAssistantProjection(window: window, owner: settling)
                }
                refreshJournalPresentations(window.assistantJournalHeads)
            }
            guard isCurrent() else { return nil }
            if let cursor = consumer.receivedAssistantCursor { refreshJournalPresentations([cursor]) }
        } catch {
            logger.log(.warn, "ChatManager", "Could not refresh committed journal owners", metadata: ["error": error.localizedDescription])
        }
        return nil
    }

    func applyCommittedJournalText() {
        guard let content = committedAssistantJournalContent,
              let owner = committedAssistantOwner,
              content.cursor.identity.assistant_message_id == owner.assistantMessageID,
              IOSCommittedAssistantProjection.sameConversation(content.cursor.identity.conversation_id, owner.conversationID)
        else { return }
        // A verified snapshot replaces the draft, including an empty
        // reasoning channel after a reset. Only publish actual changes.
        let text = content.text, reasoning = content.reasoning
        if currentResponse != text { currentResponse = text }
        if thinking != reasoning { thinking = reasoning }
        let tools = content.parts.compactMap(IOSConversationProjectionPresenter.toolEvent)
        if hostToolEvents != tools { hostToolEvents = tools }
        let sources = IOSConversationProjectionPresenter.sourceReferences(from: content.parts)
        if sourceReferences != sources {
            sourceReferences = sources
            NotificationCenter.default.post(name: .chatAgentSourceReferencesDidChange, object: sources)
        }
        let finished = !thinking.isEmpty && content.parts.allSatisfy {
            if case .reasoning(let part) = $0 { return part.state == .completed || part.state == .sealed || part.state == .cancelled || part.state == .failed }
            return true
        }
        if thinkingFinished != finished { thinkingFinished = finished }
    }

    /// Window metadata and journal content have independent cursors. Reading
    /// content never mutates or fabricates the canonical Message metadata row.
    func refreshJournalPresentations(_ cursors: [IOSAssistantJournalCursor]) {
        if !isConversationExecution { selectedExecution?.refreshJournalPresentations(cursors); return }
        for cursor in cursors {
            guard let conversation = currentConversationId,
                  IOSCommittedAssistantProjection.sameConversation(conversation.uuidString, cursor.identity.conversation_id) else { continue }
            if let active = committedAssistantJournalContent?.cursor, active.identity == cursor.identity,
               let seen = UInt64(active.sequence), let next = UInt64(cursor.sequence), next <= seen { continue }
            if let previous = pendingJournalCursors[cursor.identity],
               (UInt64(previous.sequence) ?? 0) >= (UInt64(cursor.sequence) ?? 0) { continue }
            pendingJournalCursors[cursor.identity] = cursor
        }
        guard committedJournalReadTask == nil, !pendingJournalCursors.isEmpty else { return }
        committedJournalReadTask = Task { @MainActor [weak self] in
            guard let self else { return }
            defer { self.committedJournalReadTask = nil }
            while !self.pendingJournalCursors.isEmpty {
                let next = self.pendingJournalCursors.values.sorted { $0.identity.assistant_message_id < $1.identity.assistant_message_id }
                self.pendingJournalCursors.removeAll()
                let generation = self.activeGenerationId
                var batch: [IOSJournalMessageContent] = []
                batch.reserveCapacity(next.count)
                for cursor in next {
                    do {
                        let content = try await self.committedJournalReader.read(at: cursor)
                        batch.append(content)
                    } catch {
                        self.logger.recovery("journal_presentation", error: error, owner: cursor.identity.conversation_id)
                    }
                }
                if !batch.isEmpty {
                    self.presentJournalBatch(batch, generation: generation)
                }
            }
        }
    }

    func presentJournalBatch(_ batch: [IOSJournalMessageContent], generation: UInt64) {
        guard generation == activeGenerationId, let selected = currentConversationId else { return }
        let matching = batch.filter {
            IOSCommittedAssistantProjection.sameConversation(selected.uuidString, $0.cursor.identity.conversation_id)
        }
        guard !matching.isEmpty else { return }
        if let owner = committedAssistantOwner,
           let activeContent = matching.last(where: { $0.cursor.identity.assistant_message_id == owner.assistantMessageID }) {
            presentJournalContent(activeContent, generation: generation)
        }
        committedAssistantJournalBatch = matching
    }

    func presentJournalContent(_ content: IOSJournalMessageContent, generation: UInt64) {
        guard generation == activeGenerationId, let selected = currentConversationId,
              IOSCommittedAssistantProjection.sameConversation(selected.uuidString, content.cursor.identity.conversation_id) else { return }
        if let current = committedAssistantJournalContent?.cursor, current.identity == content.cursor.identity,
           let previous = UInt64(current.sequence), let next = UInt64(content.cursor.sequence), next <= previous { return }
        committedAssistantJournalContent = content
        applyCommittedJournalText()
    }

    func readLocalJournalPublication(_ value: AgentCoreJSONValue, generation: UInt64) async throws -> IOSJournalMessageContent {
        let cursor = try JSONDecoder().decode(IOSAssistantJournalCursor.self, from: JSONEncoder().encode(value))
        let content = try await committedJournalReader.read(at: cursor)
        presentJournalContent(content, generation: generation)
        return content
    }

    func consumeLocalJournalPublication(_ value: AgentCoreJSONValue,
        scope: inout IOSLocalJournalPublicationScope, generation: UInt64) async throws -> IOSJournalMessageContent? {
        guard generation == activeGenerationId, !Task.isCancelled else { throw CancellationError() }
        let cursor = try JSONDecoder().decode(IOSAssistantJournalCursor.self, from: JSONEncoder().encode(value))
        if try scope.needsAdmission(cursor) {
            if let window = try await IOSLocalJournalWindowAdmission.load(cursor: cursor, isCurrent: {
                generation == self.activeGenerationId && self.currentConversationId.map {
                    IOSCommittedAssistantProjection.sameConversation($0.uuidString, cursor.identity.conversation_id)
                } == true
            }, readWindow: { before in
                try await self.container.applicationRuntime.loadConversationProjectionWindowV1Async(
                    id: cursor.identity.conversation_id, beforeOrdinal: before, limit: 80, contentByteLimit: 512_000)
            }) {
                applyLocalJournalWindow(window)
                try scope.didAdmit(cursor)
            }
        }
        let content = try await IOSLocalJournalWindowAdmission.read(isCurrent: { generation == self.activeGenerationId }, operation: {
            try await self.readLocalJournalPublication(value, generation: generation)
        })
        guard generation == activeGenerationId, !Task.isCancelled else { throw CancellationError() }
        return content
    }

    func refreshTerminalJournalWindow(conversationID: String, generation: UInt64) async throws {
        // Load once, using the same revision for the visible rows and their
        // assistant. Only page farther back if this run has an older root.
        guard let window = try await IOSLocalJournalWindowAdmission.read(isCurrent: {
            generation == self.activeGenerationId && self.currentConversationId.map {
                IOSCommittedAssistantProjection.sameConversation($0.uuidString, conversationID)
            } == true
        }, operation: {
            try await self.container.applicationRuntime.loadConversationProjectionWindowV1Async(
                id: conversationID, beforeOrdinal: nil, limit: 80, contentByteLimit: 512_000)
        }) else {
            if generation == activeGenerationId && !Task.isCancelled { await refreshCommittedAssistant() }
            return
        }
        guard IOSCommittedAssistantProjection.sameConversation(window.projection.conversationID, conversationID) else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        applyLocalJournalWindow(window)
        await refreshCommittedAssistant(startingAt: window)
    }

    func refreshLocalJournalWindow(conversationID: String) throws {
        guard let selected = currentConversationId,
              IOSCommittedAssistantProjection.sameConversation(selected.uuidString, conversationID) else { return }
        let window = try container.applicationRuntime.loadConversationProjectionWindowV1(
            id: conversationID, beforeOrdinal: nil, limit: 80, contentByteLimit: 512_000)
        applyLocalJournalWindow(window)
    }

    func applyLocalJournalWindow(_ window: IOSConversationProjectionWindowV1) {
        committedJournalPresentation = IOSCommittedJournalPresentation(
            conversationID: window.projection.conversationID, generation: activeGenerationId,
            eventSequence: window.eventSequence, messages: window.projection.messages,
            activeRun: window.projection.activeRun, surface: window.projection.surface)
        let pendingHeads = window.assistantJournalHeads.filter { head in
            guard let active = committedAssistantJournalContent?.cursor,
                  active.identity == head.identity,
                  let activeSeq = UInt64(active.sequence),
                  let headSeq = UInt64(head.sequence) else { return true }
            return headSeq > activeSeq
        }
        if !pendingHeads.isEmpty {
            refreshJournalPresentations(pendingHeads)
        }
    }

    func applyAgentTrace(_ events: [AgentTraceEvent]) {
        for event in events {
            _ = applyAgentTrace(event)
        }
    }

}
