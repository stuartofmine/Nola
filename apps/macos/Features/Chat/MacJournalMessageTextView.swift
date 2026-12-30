// SPDX-License-Identifier: AGPL-3.0-only
// Message text reads committed Part references. Large bodies stay paged; tool
// and permission controls continue to use their separate canonical models.
import SwiftUI
import AppKit
import AVKit
import ImageIO
import Observation

/// Tool diagnostics belong in a bounded transcript preview. The explicit
/// reader retains the full body; no nested vertical scroller steals gestures.
nonisolated enum MacJournalPlainPreview {
    static func text(_ value: String) -> String {
        String(value.prefix(4096)).split(separator: "\n", omittingEmptySubsequences: false)
            .prefix(24).joined(separator: "\n")
    }

    /// Bounded live rolling tail for streaming reasoning so users always see
    /// the latest words without re-parsing multi-kilobyte Markdown every tick.
    static func liveTail(_ value: String, maxChars: Int = 1800, maxLines: Int = 14) -> String {
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return "" }
        let suffixStr: String
        let truncatedChars: Bool
        if trimmed.count > maxChars {
            suffixStr = String(trimmed.suffix(maxChars))
            truncatedChars = true
        } else {
            suffixStr = trimmed
            truncatedChars = false
        }
        let lines = suffixStr.split(separator: "\n", omittingEmptySubsequences: false)
        if lines.count > maxLines { return "…\n" + lines.suffix(maxLines).joined(separator: "\n") }
        if truncatedChars { return "…" + suffixStr }
        return suffixStr
    }
}

/// Reuses open SQLite connections by canonical database URL via `MacApplicationPort.pooled`.
nonisolated enum MacJournalPortPool {
    static func port(for databaseURL: URL) throws -> MacApplicationPort {
        try MacApplicationPort.pooled(databaseURL: databaseURL)
    }
}

/// The transcript owns this bounded residency, not a row's temporary SwiftUI parent.
@MainActor
final class MacJournalPresentationResidency {
    private final class WeakOwner {
        weak var value: MacJournalPresentationOwner?
        init(_ value: MacJournalPresentationOwner) { self.value = value }
    }
    private var entries: [MacJournalOwnerKey: MacJournalPresentationOwner] = [:]
    private var mounted: [MacJournalOwnerKey: WeakOwner] = [:]
    private var order: [MacJournalOwnerKey] = []
    let capacity: Int
    init(capacity: Int = 16) { self.capacity = max(1, capacity) }
    var count: Int { entries.count }

    func owner(for reference: MacJournalMessageReference) -> MacJournalPresentationOwner {
        let key = reference.ownerKey
        order.removeAll { $0 == key }
        order.append(key)
        let owner = entries[key] ?? mounted[key]?.value ?? MacJournalPresentationOwner()
        entries[key] = owner
        mounted[key] = WeakOwner(owner)
        while order.count > capacity {
            let evicted = order.removeFirst()
            // A mounted row retains its owner. LRU only bounds offscreen reuse;
            // evicting a cache entry must not cancel visible UI's in-flight read.
            entries.removeValue(forKey: evicted)
        }
        mounted = mounted.filter { $0.value.value != nil }
        return owner
    }

    func retain(_ keys: Set<MacJournalOwnerKey>) {
        for (key, owner) in mounted where !keys.contains(key) { owner.value?.cancel() }
        entries = entries.filter { keys.contains($0.key) }
        mounted = mounted.filter { keys.contains($0.key) && $0.value.value != nil }
        order.removeAll { !keys.contains($0) }
    }

    func hasHydratingEntries(for keys: [MacJournalOwnerKey]) -> Bool {
        for key in keys {
            guard let owner = entries[key] ?? mounted[key]?.value else { return true }
            if owner.isHydratingInitialContent { return true }
        }
        return false
    }

    func removeAll() {
        mounted.values.forEach { $0.value?.cancel() }
        entries.removeAll()
        mounted.removeAll()
        order.removeAll()
    }
}

struct MacJournalReaderSelection: Identifiable {
    let id = UUID()
    let reference: MacJournalMessageReference
    let partID: String
    let content: MacAssistantJournalContentReference
    let presentation: MacJournalBodyPresentation
}

struct MacHistoricalReaderSelection: Identifiable {
    let id = UUID()
    let selections: [MacHistoricalPartSelection]
    let reader: MacHistoricalPartDetailModel.Reader?
}

enum MacMessageReaderSelection: Identifiable {
    case body(MacJournalReaderSelection)
    case historical(MacHistoricalReaderSelection)
    var id: UUID { switch self { case .body(let value): value.id; case .historical(let value): value.id } }
}

/// Modal residency belongs to the message, never a regroupable Part child.
@MainActor
struct MacMessageReaderPresenter: ViewModifier {
    let owner: MacJournalPresentationOwner
    func body(content: Content) -> some View {
        let epoch = owner.readerEpoch
        let presentedID = owner.readerSelection?.id
        return content
            .sheet(item: Binding(get: { owner.readerEpoch == epoch ? owner.readerSelection : nil },
                set: { owner.updateReader($0, replacing: presentedID, epoch: epoch) })) { selection in
                switch selection {
                case .body(let value):
                    MacJournalTextReader(reference: value.reference, partID: value.partID,
                        content: value.content, presentation: value.presentation)
                case .historical(let value):
                    MacHistoricalPartDetailsView(selections: value.selections, reader: value.reader)
                }
            }
            .onDisappear { owner.invalidateReaders(epoch: epoch) }
    }
}

@MainActor @Observable
final class MacJournalPresentationOwner {
    struct Projection {
        let reference: MacJournalMessageReference
        let parts: [MacAssistantJournalPart]
    }
    typealias PartsReader = @MainActor (MacJournalMessageReference, MacJournalMessageReference?, [MacAssistantJournalPart]) async throws -> [MacAssistantJournalPart]
    private final class WeakBody {
        weak var value: MacJournalBodyState?
        init(_ value: MacJournalBodyState) { self.value = value }
    }
    // Content references are capabilities bound to one exact journal cursor.
    // Publish the pair atomically, never a new Part with the previous cursor.
    private(set) var projection: Projection?
    func projection(matching reference: MacJournalMessageReference) -> Projection? {
        guard let projection, projection.reference.ownerKey == reference.ownerKey else { return nil }
        return projection
    }
    var parts: [MacAssistantJournalPart] { projection?.parts ?? [] }
    var loadedReference: MacJournalMessageReference? { projection?.reference }
    var isHydratingInitialContent: Bool {
        guard error == nil else { return false }
        if projection == nil { return true }
        return bodies.values.contains { $0.loadState == .loading && $0.error == nil }
    }
    private(set) var error: String?
    var expansions: [String: MacJournalActivityExpansion] = [:]
    var toolTechnicalExpansions: [String: Bool] = [:]
    var completedToolExpansions: [String: Bool] = [:]
    var processChoices: [String: Bool] = [:]
    private(set) var readerEpoch = UUID()
    private(set) var readerSelection: MacMessageReaderSelection?
    func openReader(_ selection: MacMessageReaderSelection, epoch: UUID) {
        guard epoch == readerEpoch else { return }
        readerSelection = selection
    }
    func updateReader(_ selection: MacMessageReaderSelection?, replacing expectedID: UUID?, epoch: UUID) {
        guard epoch == readerEpoch, readerSelection?.id == expectedID else { return }
        readerSelection = selection
    }
    func invalidateReaders(epoch expectedEpoch: UUID? = nil) {
        guard expectedEpoch == nil || expectedEpoch == readerEpoch else { return }
        readerEpoch = UUID(); readerSelection = nil
    }

    var bodyReader: MacJournalReaderSelection? {
        get { if case .body(let value)? = readerSelection { value } else { nil } }
    }
    var historicalReader: MacHistoricalReaderSelection? {
        get { if case .historical(let value)? = readerSelection { value } else { nil } }
    }
    func retainProcessExpansion(partIDs: [String], in segmentPartIDs: [String]) {
        guard !segmentPartIDs.isEmpty, partIDs.allSatisfy({ segmentPartIDs.contains($0) }),
              !segmentPartIDs.contains(where: { processChoices[$0] == false }) else { return }
        for partID in partIDs { processChoices[partID] = true }
    }
    var activityCoverage = MacJournalActivityCoverage()
    var referenceCoverage = MacJournalReferenceCoverage()
    @ObservationIgnored private var desired: MacJournalMessageReference?
    @ObservationIgnored private var worker: Task<Void, Never>?
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private var bodies: [String: MacJournalBodyState] = [:]
    @ObservationIgnored private var mountedBodies: [String: WeakBody] = [:]
    @ObservationIgnored private var bodyOrder: [String] = []
    @ObservationIgnored private let readParts: PartsReader

    init(readParts: @escaping PartsReader = { reference, base, parts in
        if let base, base.ownerKey == reference.ownerKey {
            return try await MacJournalTextRead.updatedParts(reference, from: base, existing: parts)
        }
        return try await MacJournalTextRead.parts(reference)
    }) { self.readParts = readParts }

    func request(_ reference: MacJournalMessageReference, retry: Bool = false) {
        if let existing = desired ?? loadedReference, existing.ownerKey != reference.ownerKey {
            cancel()
            projection = nil
            expansions = [:]
            toolTechnicalExpansions = [:]
            completedToolExpansions = [:]
            processChoices = [:]
            invalidateReaders()
            activityCoverage = MacJournalActivityCoverage()
            referenceCoverage = MacJournalReferenceCoverage()
            bodies = [:]
            mountedBodies = [:]
            bodyOrder = []
            error = nil
        }
        if let existing = desired ?? loadedReference, existing.ownerKey == reference.ownerKey,
           let old = UInt64(existing.cursor.sequence), let new = UInt64(reference.cursor.sequence), old > new { return }
        if desired != reference || retry { error = nil }
        desired = reference
        guard worker == nil, error == nil, loadedReference != reference || retry else { return }
        let ticket = generation
        worker = Task { [weak self] in
            guard let self else { return }
            defer { if self.generation == ticket { self.worker = nil } }
            while !Task.isCancelled, self.generation == ticket, let next = self.desired {
                do {
                    let values = try await self.readParts(next, self.loadedReference, self.parts)
                    try Task.checkCancellation()
                    guard self.generation == ticket else { return }
                    self.projection = Projection(reference: next, parts: values)
                    var activityCoverage = self.activityCoverage
                    activityCoverage.adopt(identity: next.cursor.identity,
                        partIDs: Set(values.compactMap { part in
                            switch part.metadata {
                            case .reasoning, .step, .tool, .error, .skill, .modelAttempt, .task: part.part_id
                            default: nil
                            }
                        }), taskIDs: Set(values.compactMap { part in
                            if case .task(let task) = part.metadata { return task.task_id }; return nil
                        }), failurePartIDs: Set(values.compactMap { part in
                            if case .error = part.metadata { return part.part_id }; return nil
                        }))
                    if activityCoverage != self.activityCoverage { self.activityCoverage = activityCoverage }
                    var referenceCoverage = self.referenceCoverage
                    referenceCoverage.adopt(identity: next.cursor.identity,
                        sourceIDs: Set(values.compactMap { part in
                            if case .source(let source) = part.metadata { return source.source_id }; return nil
                        }), citationIDs: Set(values.compactMap { part in
                            if case .citation(let citation) = part.metadata { return citation.citation_id }; return nil
                        }), attachmentIDs: Set(values.compactMap { part in
                            if case .attachment(let attachment) = part.metadata { return attachment.attachment_id }; return nil
                        }))
                    if referenceCoverage != self.referenceCoverage { self.referenceCoverage = referenceCoverage }
                    self.error = nil
                    if self.desired == next { return }
                } catch {
                    if !Task.isCancelled, self.generation == ticket, self.desired != next { continue }
                    if !Task.isCancelled, self.generation == ticket { self.error = error.localizedDescription }
                    return
                }
            }
        }
    }

    func body(partID: String, field: String) -> MacJournalBodyState {
        let key = "\(partID.utf8.count):\(partID)\(field)"
        bodyOrder.removeAll { $0 == key }
        bodyOrder.append(key)
        let state = bodies[key] ?? mountedBodies[key]?.value ?? MacJournalBodyState()
        bodies[key] = state
        mountedBodies[key] = WeakBody(state)
        // Keep up to 128 offscreen prefixes so multi-part conversations do not
        // constantly evict and reload journal part bodies; mounted previews
        // retain their own state and are never cancelled by another visible field.
        while bodyOrder.count > 128 { bodies.removeValue(forKey: bodyOrder.removeFirst()) }
        mountedBodies = mountedBodies.filter { $0.value.value != nil }
        return state
    }

    func completedToolsExpanded(partIDs: [String]) -> Bool {
        guard let first = partIDs.first else { return false }
        if let choice = completedToolExpansions[first] { return choice }
        // Forming a compact group must not hide a tool the user already opened.
        // Without a user choice the existing compact default remains unchanged.
        return partIDs.contains {
            let choice = expansions[$0]?.userChoice
            return choice == true || choice == nil && toolTechnicalExpansions[$0] == true
        }
    }

    func cancel() {
        generation &+= 1
        worker?.cancel()
        worker = nil
        mountedBodies.values.forEach { $0.value?.cancel() }
    }
}

/// Only the live assistant row receives the selected conversation's ordered
/// interaction. Archived tool rows never inherit a later turn's approval.
nonisolated enum MacActivityWait: Equatable, Sendable {
    case permission(String?), input

    var state: String {
        switch self {
        case .permission: "waiting_for_permission"
        case .input: "waiting_for_input"
        }
    }

    func matches(_ tool: MacAssistantJournalMetadata.Tool) -> Bool {
        switch self {
        case .permission(let callID): callID != nil && callID == tool.tool_call_id
        case .input: tool.capability_id == "request_user_input"
        }
    }
}

private struct MacActivityWaitKey: EnvironmentKey {
    static let defaultValue: MacActivityWait? = nil
}

private struct MacJournalPresentationOwnerKey: EnvironmentKey {
    static let defaultValue: MacJournalPresentationOwner? = nil
}
private struct MacJournalSingleToolKey: EnvironmentKey {
    static let defaultValue = false
}
private struct MacJournalProcessPartIDsKey: EnvironmentKey {
    static let defaultValue: [String] = []
}
extension EnvironmentValues {
    @Entry var macTranscriptVisibleHeight: CGFloat? = nil
    /// The model did not answer the live reply and is asked again.
    @Entry var macModelRetry: String? = nil
    var macActivityWait: MacActivityWait? {
        get { self[MacActivityWaitKey.self] }
        set { self[MacActivityWaitKey.self] = newValue }
    }
    var journalSingleTool: Bool {
        get { self[MacJournalSingleToolKey.self] }
        set { self[MacJournalSingleToolKey.self] = newValue }
    }
    var journalProcessPartIDs: [String] {
        get { self[MacJournalProcessPartIDsKey.self] }
        set { self[MacJournalProcessPartIDsKey.self] = newValue }
    }
    var journalPresentationOwner: MacJournalPresentationOwner? {
        get { self[MacJournalPresentationOwnerKey.self] }
        set { self[MacJournalPresentationOwnerKey.self] = newValue }
    }
}

@MainActor @Observable
final class MacJournalBodyState {
    struct Segment: Equatable {
        let partID: String
        let content: MacAssistantJournalContentReference
        var hasReadableContent: Bool { content.utf8_bytes != "0" }
    }
    struct Request: Equatable {
        let reference: MacJournalMessageReference
        let partID: String
        let content: MacAssistantJournalContentReference
        let isFinal: Bool
        let presentation: MacJournalBodyPresentation
        static func == (lhs: Self, rhs: Self) -> Bool {
            lhs.reference == rhs.reference && lhs.partID == rhs.partID
                && lhs.content == rhs.content && lhs.isFinal == rhs.isFinal && lhs.presentation == rhs.presentation
        }
        func hasSameBody(as other: Self) -> Bool {
            reference.ownerKey == other.reference.ownerKey && partID == other.partID
                && content == other.content && isFinal == other.isFinal && presentation == other.presentation
        }
    }
    private struct Snapshot {
        var text = ""
        var commandDetails: AppleToolDisplayName.CommandDetails?
        var markdownProjection: MacJournalMarkdownProjection?
        var artifacts: [MacCorePartArtifact]?
        var loadState: MacJournalPreviewLoadState = .loading
    }
    private var snapshot = Snapshot()
    var text: String { snapshot.text }
    var commandDetails: AppleToolDisplayName.CommandDetails? { snapshot.commandDetails }
    var markdownProjection: MacJournalMarkdownProjection? { snapshot.markdownProjection }
    var artifacts: [MacCorePartArtifact]? { snapshot.artifacts }
    var loadState: MacJournalPreviewLoadState { snapshot.loadState }
    var error: String?
    @ObservationIgnored private var desired: Request?
    @ObservationIgnored private var loaded: Request?
    @ObservationIgnored private var worker: Task<Void, Never>?
    @ObservationIgnored private var generation = 0

    func completeText(for content: MacAssistantJournalContentReference, in reference: MacJournalMessageReference) -> String? {
        guard loadState.isComplete, let loaded, loaded.content == content,
              loaded.reference.ownerKey == reference.ownerKey, error == nil else { return nil }
        return text
    }

    func request(_ request: Request, retry: Bool = false) {
        if let existing = desired ?? loaded, existing.reference.ownerKey != request.reference.ownerKey {
            cancel()
            snapshot = Snapshot()
            loaded = nil
            error = nil
        }
        // A failure belongs to its read request, not to this field forever.
        // In particular a newer cursor must be able to repair a stale read.
        if desired != request || retry { error = nil }
        desired = request
        guard worker == nil, error == nil, loaded?.hasSameBody(as: request) != true || retry else { return }
        let ticket = generation
        worker = Task { [weak self] in
            guard let self else { return }
            defer { if self.generation == ticket { self.worker = nil } }
            while !Task.isCancelled, self.generation == ticket, let next = self.desired {
                do {
                    var prefix = "", offset = "0", segmentIndex = 0
                    // Empty journal fields are real metadata, not unread text.
                    // They must not consume a range-read slot or leave a fully
                    // displayed empty Part labeled as a truncated preview.
                    let segments = [Segment(partID: next.partID, content: next.content)].filter(\.hasReadableContent)
                    var finished = segments.isEmpty
                    for _ in 0..<2 {
                        if finished { break }
                        let segment = segments[segmentIndex]
                        let range = try await MacJournalTextRead.range(next.reference, partID: segment.partID,
                            content: segment.content, offset: offset)
                        try Task.checkCancellation()
                        prefix += range.text
                        offset = range.next_offset_bytes
                        if range.end_of_content {
                            segmentIndex += 1
                            offset = "0"
                        }
                        finished = segmentIndex == segments.count
                        if finished { break }
                    }
                    #if DEBUG
                    let preparationStart = SuspendingClock.now
                    #endif
                    var command: AppleToolDisplayName.CommandDetails?
                    let displayed = try next.presentation.display(prefix, complete: finished) { command = $0 }
                    let artifacts = finished && next.content.field == "tool_artifacts"
                        ? try JSONDecoder().decode([MacCorePartArtifact].self, from: Data(displayed.utf8)) : nil
                    guard self.generation == ticket else { return }
                    var snapshot = Snapshot(text: displayed, commandDetails: command, artifacts: artifacts, loadState: .loaded(complete: finished))
                    if next.presentation == .markdown {
                        let seed = "\(next.partID):\(next.content.field)"
                        if next.isFinal, finished, let cached = MacJournalMarkdownProjection.cachedFinal(source: displayed, identitySeed: seed) {
                            snapshot.markdownProjection = cached
                        } else {
                            let previousProjection = self.markdownProjection ?? MacJournalMarkdownProjection(identitySeed: seed)
                            let projection = try await MacConversationReadTask.run {
                                var projection = previousProjection
                                projection.update(displayed, isFinal: next.isFinal)
                                return projection
                            }
                            if next.isFinal, finished {
                                MacJournalMarkdownProjection.storeFinal(projection, source: displayed, identitySeed: seed)
                            }
                            snapshot.markdownProjection = projection
                        }
                    }
                    try Task.checkCancellation()
                    guard self.generation == ticket else { return }
                    // Text, semantic nodes and read completeness belong to one
                    // body version. Never render the new text with old/nil nodes.
                    #if DEBUG
                    let publicationStart = SuspendingClock.now
                    #endif
                    self.snapshot = snapshot
                    self.error = nil
                    self.loaded = next
                    #if DEBUG
                    if ProcessInfo.processInfo.environment["NOLA_DIAGNOSE_BODY_HYDRATION"] == "1" {
                        let preparation = preparationStart.duration(to: publicationStart)
                        let publication = publicationStart.duration(to: .now)
                        print("journal_body_timing uptime=\(ProcessInfo.processInfo.systemUptime) bytes=\(displayed.utf8.count) prepare=\(preparation) publish=\(publication)")
                    }
                    #endif
                    if self.desired?.hasSameBody(as: next) == true { return }
                } catch {
                    if !Task.isCancelled, self.generation == ticket, self.desired != next { continue }
                    if !Task.isCancelled, self.generation == ticket { self.error = error.localizedDescription }
                    return
                }
            }
        }
    }

    func cancel() { generation &+= 1; worker?.cancel(); worker = nil }
}

nonisolated struct MacJournalActivityExpansion {
    private(set) var userChoice: Bool?
    private(set) var observedRunning = false

    func isExpanded(isRunning: Bool) -> Bool { userChoice ?? (isRunning || observedRunning) }

    mutating func observe(isRunning: Bool) { observedRunning = observedRunning || isRunning }

    mutating func toggle(isRunning: Bool) { userChoice = !isExpanded(isRunning: isRunning) }
    mutating func setExpanded(_ value: Bool) { userChoice = value }
}

/// Journal hydration feeds the same stable semantic nodes as live presentation.
/// Completion seals the existing tail; it never replaces the rendered tree.
nonisolated struct MacJournalMarkdownProjection: Sendable {
    private final class CacheEntry: @unchecked Sendable {
        let source: String
        let projection: MacJournalMarkdownProjection
        init(_ source: String, _ projection: MacJournalMarkdownProjection) { self.source = source; self.projection = projection }
    }
    private nonisolated(unsafe) static let finalCache: NSCache<NSString, CacheEntry> = {
        let cache = NSCache<NSString, CacheEntry>()
        cache.countLimit = 256
        cache.totalCostLimit = 8 * 1_024 * 1_024
        return cache
    }()

    static func cachedFinal(source: String, identitySeed: String) -> MacJournalMarkdownProjection? {
        let bytes = source.utf8.count
        guard bytes <= 128 * 1_024 else { return nil }
        let key = "\(identitySeed):\(source.hashValue):\(bytes)" as NSString
        guard let entry = finalCache.object(forKey: key), entry.source.utf8.elementsEqual(source.utf8) else { return nil }
        return entry.projection
    }

    static func storeFinal(_ projection: MacJournalMarkdownProjection, source: String, identitySeed: String) {
        let bytes = source.utf8.count
        guard bytes <= 128 * 1_024 else { return }
        let key = "\(identitySeed):\(source.hashValue):\(bytes)" as NSString
        finalCache.setObject(CacheEntry(source, projection), forKey: key, cost: max(1, bytes * 2))
    }

    private(set) var presentation = MacAssistantPresentation()
    private(set) var text = ""
    private(set) var hasStreamed = false
    private var assembler: MacSemanticStreamAssembler
    private let identitySeed: String

    var renderedSource: String {
        guard !presentation.isComplete else { return text }
        let suffix = assembler.unconfirmedTableSuffixCount
        return suffix == 0 ? text : String(text.dropLast(suffix))
    }

    init(identitySeed: String) {
        self.identitySeed = identitySeed
        assembler = MacSemanticStreamAssembler(identitySeed: identitySeed)
    }

    mutating func update(_ value: String, isFinal: Bool) {
        hasStreamed = hasStreamed || !isFinal
        let change = AuthoritativeTextReconciliation.reconcile(authoritative: value, accepted: text)
        switch change {
        case .unchanged where isFinal == presentation.isComplete:
            return
        case .unchanged where !presentation.isComplete:
            break
        case .append(let delta) where !presentation.isComplete:
            presentation.append(assembler.append(delta))
        default:
            assembler = MacSemanticStreamAssembler(identitySeed: identitySeed)
            presentation = MacAssistantPresentation()
            presentation.append(assembler.append(value))
        }
        text = value
        if isFinal {
            presentation.append(assembler.finish())
            presentation.updateMutableTextNode(nil)
        } else { presentation.updateMutableTextNode(assembler.mutableTail) }
        presentation.isComplete = isFinal
    }
}

nonisolated enum MacJournalPreviewLoadState: Equatable {
    case loading
    case loaded(complete: Bool)

    var isComplete: Bool { self == .loaded(complete: true) }
    var showsFullReader: Bool { self == .loaded(complete: false) }
}

nonisolated enum MacJournalActivityTitle {
    static func symbol(state: String) -> String {
        switch state {
        case "completed": "checkmark.circle"
        case "failed": "exclamationmark.circle"
        case "cancelled", "cancelling": "xmark.circle"
        case "stall_warning", "stall_timeout": "exclamationmark.triangle"
        case "pending", "queued": "clock"
        case "waiting", "waiting_for_input", "waiting_for_permission", "suspended", "retry_waiting": "pause.circle"
        case "sealed": "circle.dotted"
        default: "questionmark.circle"
        }
    }

    static func hasDetails(title: MacJournalText, bodies: [MacAssistantJournalContentReference]) -> Bool {
        bodies.contains { body in
            guard body.utf8_bytes != "0" else { return false }
            if body.field == "reasoning_summary" { return true }
            if case .field(let field) = title { return body.field == field }
            return false
        }
    }

    static func showsReasoning(state: String, hasDetails: Bool) -> Bool {
        // Unknown/failed states remain inspectable. Only settled empty
        // placeholders disappear; the underlying journal is untouched.
        hasDetails || !["completed", "sealed", "cancelled"].contains(state)
    }

    static func label(isReasoning: Bool, isRunning: Bool = false, inlineTitle: String?) -> String {
        // Reasoning is a typed protocol activity. Its wire title is not UI copy.
        if isReasoning { return isRunning ? String(localized: "Thinking") : String(localized: "Thinking Process") }
        return inlineTitle.flatMap { $0.isEmpty ? nil : $0 } ?? String(localized: "Step")
    }
}

nonisolated enum MacJournalFailurePresentation {
    static func canOpenModelSettings(for code: String) -> Bool {
        ["provider_failed", "authentication_failed", "chatgpt_reauthorization_required",
         "model_account_changed", "invalid_model_request", "model_unavailable",
         "quota_exhausted", "responses_protocol_error"].contains(code)
    }

    // Presentation only: exact committed codes, never provider-text matching.
    // Unknown failures retain their original journal body.
    static func message(for code: String, bundle: Bundle = .main) -> String? {
        let key: String
        switch code {
        case "responses_incomplete": key = "The model did not finish this response. You can ask it to continue."
        case "responses_timeout": key = "The model stopped sending output. Check the connection before trying again."
        case "responses_transport_error": key = "The model connection was interrupted before usable output arrived."
        case "responses_tool_transaction_incomplete": key = "The model did not finish its tool request. No tools from this response were executed."
        case "responses_provider_failed": key = "The model service reported a failure. Check its status or choose another model."
        case "provider_failed": key = "The model request failed. Check the model connection and account status in model settings before retrying."
        case "chatgpt_reauthorization_required": key = "Open model settings and sign in to or reauthorize your ChatGPT account, then retry."
        case "model_account_changed": key = "The selected model account changed. Select its current model in model settings, then retry."
        case "invalid_model_request": key = "The selected model cannot accept these request settings. Review the model protocol and conversation overrides."
        case "model_repetitive_reasoning": key = "The model repeated its reasoning without making progress. Generation was stopped; retry or select another model."
        case "responses_protocol_error": key = "The model returned an invalid response. Check the connection's API protocol."
        case "content_filtered": key = "The model service stopped this response because of its content policy."
        case "authentication_failed": key = "The model service rejected its credentials. Check the API key in model settings."
        case "quota_exhausted": key = "The model service quota is exhausted. Check your account or choose another model."
        case "rate_limited": key = "The model service is receiving too many requests. Try again later."
        case "model_unavailable": key = "The requested model or endpoint is unavailable. Check the model connection settings."
        case "context_length_exceeded": key = "The conversation exceeds the model's context limit. Compact it or choose a model with a larger context window."
        case "model_resampled": key = "The model request was restarted."
        case "invalid_compaction_summary": key = "The model returned an unusable conversation summary."
        default: return nil
        }
        return bundle.localizedString(forKey: key, value: key, table: "Chat")
    }
}

nonisolated enum MacJournalPartFlow {
    static func activityKind(_ part: MacAssistantJournalPart) -> AppleMessagePartFlowKind? {
        switch part.metadata {
        case .text: return rendersPublicTextPart(part, runDelivery: nil) ? .content : nil
        case .reasoning: return .reasoning
        case .tool(let tool): return MacToolTraceDisplayPolicy.isProtocolPlumbingTool(tool.capability_id) ? nil : .tool
        default: return nil
        }
    }

    static func progressIDs(_ parts: [MacAssistantJournalPart], delivery: MacChatMessage.DeliveryState?) -> Set<String> {
        guard delivery != .failed, delivery != .cancelled else { return [] }
        return AppleMessagePartFlow.progressIDs(in: parts, id: \.part_id, kind: activityKind)
    }

    static func segments(_ parts: [MacAssistantJournalPart], delivery: MacChatMessage.DeliveryState? = nil)
        -> [AppleMessagePartFlowSegment<MacAssistantJournalPart>] {
        let progress = progressIDs(parts, delivery: delivery)
        return AppleMessagePartFlow.segments(parts, id: \.part_id, singleActivityRow: true) { part in
            if progress.contains(part.part_id) { return .progress }
            return activityKind(part) ?? .content
        }
    }

    static func rendersPublicTextPart(_ part: MacAssistantJournalPart, runDelivery: MacChatMessage.DeliveryState?
    ) -> Bool {
        guard case .text(let text) = part.metadata, text.visibility == "public",
              let content = part.bodies.first(where: { $0.field == "markdown" }) else { return false }
        return content.utf8_bytes != "0" || (!text.is_final && runDelivery == .running)
    }
}

/// A disposable projection of one message, never a second execution state.
/// The same row handles the journal, a canonical page and live host traces.
nonisolated struct MacTurnActivitySummary {
    private(set) var runningCount = 0
    private(set) var failedCount = 0
    private(set) var cancelledCount = 0
    private(set) var completedStages: [MacExecutionStage] = []
    private(set) var waiting: String?
    private(set) var currentTitle: String?
    private(set) var currentStage: MacExecutionStage?
    private(set) var target: String?
    private(set) var journalInput: JournalInput?

    struct JournalInput: Hashable, Sendable {
        let id: String
        let capabilityID: String
        let executionStage: String?
        let content: MacAssistantJournalContentReference
    }
    private(set) var earliest: Date?
    private(set) var latest: Date?
    private(set) var answerFollows = false
    private(set) var reasoningActive = false
    private(set) var hasReasoning = false
    private(set) var hasThoughts = false
    private(set) var toolCount = 0
    private var firstCapabilityID: String?
    private var hasCompaction = false

    init() {}

    init(journal parts: [MacAssistantJournalPart], answerFollows: Bool = false) {
        self.answerFollows = answerFollows
        for part in parts {
            switch part.metadata {
            case .reasoning(let activity):
                addReasoning(running: activity.isRunning, hasText:
                    part.bodies.contains { $0.field == "reasoning_summary" && $0.utf8_bytes != "0" })
            case .tool(let tool):
                var title: String?
                if case .inline(let raw) = tool.title { title = raw }
                var uri: String?
                if case .inline(let resources) = tool.affected_resources { uri = resources.first?.uri }
                addTool(tool.capability_id, title: title, state: tool.state, uri: uri, executionStage: tool.executionStage,
                        start: tool.started_at_ms.flatMap(UInt64.init).map(Self.date),
                        end: tool.finished_at_ms.flatMap(UInt64.init).map(Self.date))
                if tool.state == "running", AppleToolDisplayName.isCommand(tool.capability_id, executionStage: tool.executionStage),
                   let input = part.bodies.first(where: { $0.field == "tool_input" }),
                   let size = Int(input.utf8_bytes), (1...16_384).contains(size) {
                    journalInput = .init(id: part.part_id, capabilityID: tool.capability_id, executionStage: tool.executionStage, content: input)
                }
            default: break
            }
        }
    }

    init(canonical parts: [MacCanonicalConversationProjectionV1.Part], answerFollows: Bool = false) {
        self.answerFollows = answerFollows
        for part in parts {
            switch part {
            case .reasoning(let value):
                addReasoning(running: value.state == .running,
                             hasText: value.summary?.contains(where: { !$0.isWhitespace }) == true)
            case .tool(let value):
                addTool(value.capabilityID, title: value.title, state: value.state.rawValue,
                        uri: value.affectedResources.first?.uri, executionStage: value.executionStage,
                        start: value.startedAtMs.map(Self.date), end: value.finishedAtMs.map(Self.date))
                if value.state == .running && AppleToolDisplayName.isCommand(value.capabilityID, executionStage: value.executionStage) {
                    target = AppleToolDisplayName.commandPreview(capabilityID: value.capabilityID, input: value.input,
                                                                 executionStage: value.executionStage)
                }
            default: break
            }
        }
    }

    init(traces: [MacAssistantTrace], answerFollows: Bool = false) {
        self.answerFollows = answerFollows
        for trace in traces {
            if trace.kind == .thinking {
                addReasoning(running: !trace.state.isTerminal, hasText: trace.detail.contains { !$0.isWhitespace })
            }
            if trace.kind == .tool {
                addTool(trace.capabilityID, title: trace.title, state: trace.state.rawValue,
                        uri: trace.affectedFiles?.first, start: trace.startedAt, end: trace.finishedAt)
                if trace.state == .running && AppleToolDisplayName.isCommand(trace.capabilityID) {
                    target = AppleToolDisplayName.commandPreview(capabilityID: trace.capabilityID, arguments: trace.arguments)
                }
            }
        }
    }

    private static func date(_ ms: UInt64) -> Date { Date(timeIntervalSince1970: Double(ms) / 1000) }

    private mutating func addReasoning(running: Bool, hasText: Bool) {
        hasReasoning = true
        hasThoughts = hasThoughts || hasText
        // A newer step supersedes an earlier reasoning indicator, even when
        // an upstream provider has not separately sealed that reasoning part.
        reasoningActive = running && hasText
    }

    private mutating func addTool(_ id: String, title: String?, state: String, uri: String?,
                                  executionStage: String? = nil, start: Date?, end: Date?) {
        // The v2 journal carries context maintenance as a tool-shaped notice.
        // Preserve its detail without counting an extra user operation.
        if id == "context.compacted", state == "completed" {
            hasCompaction = true
            return
        }
        reasoningActive = false
        if toolCount == 0 { firstCapabilityID = id }
        toolCount += 1
        // Replayed traces without a Core timestamp use .distantPast for
        // stable equality. Never measure elapsed time from that sentinel.
        if let start, start.timeIntervalSince1970 > 0 { earliest = min(earliest ?? start, start) }
        if let end, end.timeIntervalSince1970 > 0 { latest = max(latest ?? end, end) }
        switch state {
        case "completed", "sealed":
            completedStages.append(.from(capabilityID: id, executionStage: executionStage))
        case "failed", "incomplete":
            failedCount += 1
        case "cancelled":
            cancelledCount += 1
        case "waiting_for_input", "waiting_for_permission":
            if waiting == nil { waiting = state }
        case "running", "pending", "waiting":
            runningCount += 1
            let stage = MacExecutionStage.from(capabilityID: id, executionStage: executionStage)
            journalInput = nil
            let command = AppleToolDisplayName.isCommand(id, executionStage: executionStage)
            let specific = command ? nil : MacExecutionStage.concreteToolHeading(title: title, capabilityID: id)
            let label = specific.map { AppleToolDisplayName.localizedActionTitle($0, capabilityID: id) }
                ?? stage.runningNarrative
            currentStage = stage
            currentTitle = label
            target = command ? nil : MacExecutionStage.conciseTarget(from: uri).flatMap {
                label.localizedCaseInsensitiveContains($0) ? nil : $0
            }
        default: break
        }
    }

    func activity(_ delivery: MacChatMessage.DeliveryState?, input: Bool = false) -> CorePresentationPolicy.ReplyActivity {
        CorePresentationPolicy.replyActivity(
            live: delivery == .running, input: input || waiting != nil,
            executing: runningCount > 0, answer: answerFollows,
            thinking: reasoningActive, history: true
        )
    }

    var completedTitle: String {
        if toolCount == completedStages.count, let summary = MacExecutionStage.completedSummary(stages: completedStages) {
            return summary
        }
        // Never attach a failure badge to the last successful operation's title.
        if toolCount == 1, let firstCapabilityID {
            return MacToolPresentationPolicy.displayTitle(for: firstCapabilityID)
        }
        if toolCount > 1 {
            return String(format: String(localized: "process.stage.done.summary_steps",
                defaultValue: "Execution · %lld steps"), Int64(toolCount))
        }
        if hasCompaction { return MacExecutionStage.compacting.completedFragment(count: 1) }
        return hasReasoning ? String(localized: "Thinking Process") : String(localized: "Activity")
    }
}

/// Reference metadata is a compact footer; prose and interactive surfaces keep
/// their committed flow. All canonical reference IDs remain in coverage.
nonisolated struct MacJournalSourceGrouping {
    var parts: [MacAssistantJournalPart] = []
    var referenceIDs = Set<String>()
    init(_ journal: [MacAssistantJournalPart]) {
        var seen = Set<String>()
        for part in journal {
            let uri: MacJournalText
            let fallback: String
            switch part.metadata {
            case .source(let source): uri = source.uri; fallback = source.source_id
            case .citation(let citation):
                uri = citation.uri; fallback = citation.source_id
                // Distinct pinpoint citations retain their own locations/ranges.
                if citation.location != nil || citation.byte_range != nil {
                    referenceIDs.insert(part.part_id); parts.append(part); continue
                }
            default: continue
            }
            referenceIDs.insert(part.part_id)
            let key: String
            if case .inline(let value) = uri, !value.isEmpty { key = "uri:" + value }
            else { key = "source:" + fallback }
            if seen.insert(key).inserted { parts.append(part) }
        }
    }
}

nonisolated enum MacJournalRunStatus {
    static func attentionState(_ outcome: String?) -> String? {
        guard let outcome, ["failed", "blocked", "incomplete"].contains(outcome) else { return nil }
        return outcome
    }
}

nonisolated struct MacJournalCompletedToolGrouping {
    var groups: [String: [MacAssistantJournalPart]] = [:]
    var stages: [String: MacExecutionStage] = [:]
    var hiddenIDs: Set<String> = []

    init(_ parts: [MacAssistantJournalPart]) {
        var run: [MacAssistantJournalPart] = []
        var runStage: MacExecutionStage?
        func flush() {
            defer {
                run.removeAll(keepingCapacity: true)
                runStage = nil
            }
            // A short run fits the process viewport without another disclosure.
            guard run.count >= 4, let first = run.first else { return }
            groups[first.part_id] = run
            if let stage = runStage { stages[first.part_id] = stage }
            hiddenIDs.formUnion(run.dropFirst().map(\.part_id))
        }
        for part in parts {
            if case .tool(let tool) = part.metadata, tool.state == "completed" {
                let stage = MacExecutionStage.from(capabilityID: tool.capability_id, executionStage: tool.executionStage)
                if stage == .compacting {
                    flush()
                    continue
                }
                // Contiguous completion is not ownership: never fold a cell's
                // children together with another cell or a model-owned call,
                // and keep semantic stages cleanly separated.
                if let previous = run.last, case .tool(let prior) = previous.metadata,
                   prior.execution_source != tool.execution_source || runStage != stage { flush() }
                if runStage == nil { runStage = stage }
                run.append(part)
            } else if case .reasoning(let activity) = part.metadata, !activity.isRunning {
                // Interleaved completed reasoning rounds between completed tool
                // calls should not prevent same-stage completed tools from collapsing.
                continue
            } else { flush() }
        }
        flush()
    }
}

enum MacJournalTextRead {
    /// Explicit user export only. Keep one snapshot pinned for every metadata
    /// page and body range; clipboard callers publish only the complete result.
    static func markdown(_ reference: MacJournalMessageReference, historicalFallback: String,
                         answerOnly: Bool = false) async throws -> String {
        try Task.checkCancellation()
        let task = Task.detached(priority: .userInitiated) {
            let port = try MacJournalPortPool.port(for: reference.databaseURL)
            let snapshot = try port.openAssistantJournalSnapshot(at: reference.cursor)
            defer { try? port.releaseAssistantJournalSnapshot(snapshot) }
            return try await publicMarkdown(at: reference.cursor, answerOnly: answerOnly, parts: { after in
                try port.assistantJournalParts(snapshot: snapshot, afterPartID: after)
            }, range: { partID, content, offset in
                try port.assistantJournalRange(snapshot: snapshot, partID: partID, content: content, offsetBytes: offset)
            }) ?? historicalFallback
        }
        return try await withTaskCancellationHandler { try await task.value } onCancel: { task.cancel() }
    }

    /// One immutable source snapshot serves every page and body range.
    nonisolated static func publicMarkdown(at cursor: MacAssistantJournalCursor, answerOnly: Bool = false,
        parts readParts: (String?) async throws -> MacAssistantJournalPartPage,
        range readRange: (String, MacAssistantJournalContentReference, String) async throws -> MacAssistantJournalTextRange) async throws -> String? {
        var after: String?
        var seen = Set<String>()
        var markdown: [(position: UInt64, id: String, content: MacAssistantJournalContentReference)] = []
        var lastTool: UInt64?
        repeat {
            try Task.checkCancellation()
            let page = try await readParts(after)
            guard page.at == cursor else { throw MacRemoteHostError.invalidResponse }
            for part in page.parts {
                guard part.identity == cursor.identity, seen.insert(part.part_id).inserted else { throw MacRemoteHostError.invalidResponse }
                if case .historical(let value) = part.metadata, value.canonical_kind == "text" { return nil }
                if answerOnly, MacJournalPartFlow.activityKind(part) == .tool {
                    guard let position = UInt64(part.order_key.position) else { throw MacRemoteHostError.invalidResponse }
                    lastTool = max(position, lastTool ?? 0)
                }
                guard case .text(let text) = part.metadata, text.visibility == "public", part.order_key.section == "transcript",
                      let content = part.bodies.first(where: { $0.field == "markdown" }) else { continue }
                guard let position = UInt64(part.order_key.position) else { throw MacRemoteHostError.invalidResponse }
                markdown.append((position, part.part_id, content))
            }
            if let next = page.next_part_id {
                guard next == page.parts.last?.part_id, after == nil || after!.utf8.lexicographicallyPrecedes(next.utf8) else { throw MacRemoteHostError.invalidResponse }
            }
            after = page.next_part_id
        } while after != nil
        var result = ""
        if let lastTool, markdown.contains(where: { $0.position > lastTool && $0.content.utf8_bytes != "0" }) {
            markdown.removeAll { $0.position < lastTool }
        }
        for part in markdown.sorted(by: { $0.position < $1.position }) {
            var offset = "0"
            repeat {
                try Task.checkCancellation()
                let range = try await readRange(part.id, part.content, offset)
                guard range.offset_bytes == offset, range.total_utf8_bytes == part.content.utf8_bytes,
                      let start = UInt64(offset), let next = UInt64(range.next_offset_bytes), let total = UInt64(part.content.utf8_bytes),
                      start <= next, next <= total, next - start == UInt64(range.text.utf8.count), range.text.utf8.count <= 32768,
                      range.end_of_content == (next == total), range.end_of_content || next > start else { throw MacRemoteHostError.invalidResponse }
                result += range.text
                if range.end_of_content { break }
                offset = range.next_offset_bytes
            } while true
        }
        return result
    }

    static func updatedParts(_ reference: MacJournalMessageReference, from base: MacJournalMessageReference,
                             existing: [MacAssistantJournalPart]) async throws -> [MacAssistantJournalPart] {
        try Task.checkCancellation()
        guard reference.databaseURL == base.databaseURL, reference.cursor.identity == base.cursor.identity,
              let before = UInt64(base.cursor.sequence), let after = UInt64(reference.cursor.sequence),
              before <= after else { throw MacRemoteHostError.invalidResponse }
        if reference.cursor == base.cursor { return existing }
        let task = Task.detached(priority: .userInitiated) {
            try Task.checkCancellation()
            let port = try MacJournalPortPool.port(for: reference.databaseURL)
            let snapshot = try port.openAssistantJournalSnapshot(at: reference.cursor)
            defer { try? port.releaseAssistantJournalSnapshot(snapshot) }
            var values: [String: MacAssistantJournalPart] = [:]
            for part in existing {
                guard part.identity == base.cursor.identity, values[part.part_id] == nil else {
                    throw MacRemoteHostError.invalidResponse
                }
                values[part.part_id] = part
            }
            var next: String?
            var seen = Set<String>()
            repeat {
                try Task.checkCancellation()
                let page = try port.assistantJournalPartChanges(snapshot: snapshot, base: base.cursor, afterPartID: next)
                guard page.base == base.cursor, page.at == reference.cursor else {
                    throw MacRemoteHostError.invalidResponse
                }
                var previous = next
                for change in page.changes {
                    guard seen.insert(change.part_id).inserted,
                          previous == nil || previous!.utf8.lexicographicallyPrecedes(change.part_id.utf8) else {
                        throw MacRemoteHostError.invalidResponse
                    }
                    if let head = change.head {
                        guard head.identity == reference.cursor.identity, head.part_id == change.part_id else {
                            throw MacRemoteHostError.invalidResponse
                        }
                    }
                    // A nil head removes the entry. It is not an absent update.
                    values[change.part_id] = change.head
                    previous = change.part_id
                }
                if let continuation = page.next_part_id {
                    guard continuation == page.changes.last?.part_id,
                          next == nil || next!.utf8.lexicographicallyPrecedes(continuation.utf8) else {
                        throw MacRemoteHostError.invalidResponse
                    }
                }
                next = page.next_part_id
            } while next != nil
            let ordered = try values.values.map { part -> (Int, UInt64, MacAssistantJournalPart) in
                let sections = ["transcript": 0, "tasks": 1, "skills": 2, "model_attempts": 3]
                guard let section = sections[part.order_key.section], let position = UInt64(part.order_key.position) else {
                    throw MacRemoteHostError.invalidResponse
                }
                return (section, position, part)
            }.sorted { left, right in
                if left.0 != right.0 { return left.0 < right.0 }
                if left.1 != right.1 { return left.1 < right.1 }
                return left.2.part_id.utf8.lexicographicallyPrecedes(right.2.part_id.utf8)
            }
            try Task.checkCancellation()
            return ordered.map { $0.2 }
        }
        return try await withTaskCancellationHandler { try await task.value } onCancel: { task.cancel() }
    }

    static func completeSmallText(_ reference: MacJournalMessageReference, partID: String,
                                  content: MacAssistantJournalContentReference) async throws -> String? {
        guard let count = UInt64(content.utf8_bytes) else { throw MacRemoteHostError.invalidResponse }
        // Navigation metadata has a fixed read budget, independent of body
        // size. Larger values remain available through the explicit reader.
        guard count <= 32768 else { return nil }
        let result = try await range(reference, partID: partID, content: content, offset: "0")
        guard result.end_of_content else { throw MacRemoteHostError.invalidResponse }
        return result.text
    }
    static func isLocal(_ reference: MacJournalMessageReference) async throws -> Bool {
        try Task.checkCancellation()
        let task = Task.detached(priority: .userInitiated) {
            try Task.checkCancellation()
            let port = try MacJournalPortPool.port(for: reference.databaseURL)
            let head = try port.localAssistantJournalHead(identity: reference.cursor.identity)
            try Task.checkCancellation()
            return head.identity == reference.cursor.identity
        }
        return try await withTaskCancellationHandler { try await task.value } onCancel: { task.cancel() }
    }
    static func parts(_ reference: MacJournalMessageReference) async throws -> [MacAssistantJournalPart] {
        try Task.checkCancellation()
        let task = Task.detached(priority: .userInitiated) {
            try Task.checkCancellation()
            let port = try MacJournalPortPool.port(for: reference.databaseURL)
            let snapshot = try port.openAssistantJournalSnapshot(at: reference.cursor)
            defer { try? port.releaseAssistantJournalSnapshot(snapshot) }
            var result: [MacAssistantJournalPart] = []
            var after: String?
            var visited = Set<String>()
            var partIDs = Set<String>()
            repeat {
                try Task.checkCancellation()
                let page = try port.assistantJournalParts(snapshot: snapshot, afterPartID: after)
                guard page.at == reference.cursor,
                      page.parts.allSatisfy({ $0.identity == reference.cursor.identity && partIDs.insert($0.part_id).inserted }) else {
                    throw MacRemoteHostError.invalidResponse
                }
                result.append(contentsOf: page.parts)
                after = page.next_part_id
                if let after, !visited.insert(after).inserted { throw MacRemoteHostError.invalidResponse }
            } while after != nil
            return result
        }
        return try await withTaskCancellationHandler { try await task.value } onCancel: { task.cancel() }
    }

    static func range(_ reference: MacJournalMessageReference, partID: String,
                      content: MacAssistantJournalContentReference, offset: String) async throws -> MacAssistantJournalTextRange {
        try Task.checkCancellation()
        #if DEBUG
        let diagnose = ProcessInfo.processInfo.environment["NOLA_DIAGNOSE_BODY_HYDRATION"] == "1"
        let admitted = ProcessInfo.processInfo.systemUptime
        #endif
        let task = Task.detached(priority: .userInitiated) {
            try Task.checkCancellation()
            #if DEBUG
            let started = ProcessInfo.processInfo.systemUptime
            #endif
            let port = try MacJournalPortPool.port(for: reference.databaseURL)
            #if DEBUG
            let connected = ProcessInfo.processInfo.systemUptime
            #endif
            let snapshot = try port.openAssistantJournalSnapshot(at: reference.cursor)
            defer { try? port.releaseAssistantJournalSnapshot(snapshot) }
            #if DEBUG
            let opened = ProcessInfo.processInfo.systemUptime
            #endif
            let result = try port.assistantJournalRange(snapshot: snapshot, partID: partID, content: content, offsetBytes: offset)
            #if DEBUG
            if diagnose {
                print("journal_range_timing admitted=\(admitted) started=\(started) connected=\(connected) opened=\(opened) returned=\(ProcessInfo.processInfo.systemUptime) bytes=\(result.text.utf8.count)")
            }
            #endif
            try Task.checkCancellation()
            guard result.offset_bytes == offset, result.total_utf8_bytes == content.utf8_bytes,
                  let start = UInt64(offset), let next = UInt64(result.next_offset_bytes),
                  let total = UInt64(content.utf8_bytes), start <= next, next <= total,
                  next - start == UInt64(result.text.utf8.count), result.text.utf8.count <= 32768,
                  result.end_of_content == (next == total),
                  result.end_of_content || next > start else { throw MacRemoteHostError.invalidResponse }
            return result
        }
        return try await withTaskCancellationHandler { try await task.value } onCancel: { task.cancel() }
    }
}

@MainActor
struct MacJournalMessageTextView: View {
    @Environment(\.uiSurfaceContext) private var uiSurfaceContext
    let reference: MacJournalMessageReference
    var deliveryState: MacChatMessage.DeliveryState? = nil
    var onActivitiesLoaded: (MacAssistantJournalIdentity, Set<String>, Set<String>) -> Void = { _, _, _ in }
    var onSendTaskGuidance: (String, String) -> Void = { _, _ in }
    var onRequestTaskCancellation: (String) -> Void = { _ in }
    var taskGuidance: [String: AgentCoreTaskGuidanceQueue] = [:]
    var onReferencesLoaded: (MacAssistantJournalIdentity, Set<String>, Set<String>, Set<String>) -> Void = { _, _, _, _ in }
    var presentationOwner: MacJournalPresentationOwner?
    @State private var localOwner = MacJournalPresentationOwner()
    @State private var terminalOutcome: (owner: MacJournalOwnerKey, value: String)?
    @State private var terminalFeedback: (owner: MacJournalOwnerKey, value: String)?
    private var outcome: String? { terminalOutcome?.owner == reference.ownerKey ? terminalOutcome?.value : nil }
    private var owner: MacJournalPresentationOwner { presentationOwner ?? localOwner }
    private var effectiveDelivery: MacChatMessage.DeliveryState? {
        if let deliveryState { return deliveryState }
        guard let outcome else { return nil }
        if outcome == "cancelled" { return .cancelled }
        if outcome == "failed" { return .failed }
        return .completed // terminal delivery is not a claim of skill/task success
    }
    // SwiftUI may evaluate a reused row before onChange delivers its next
    // reference. Never paint the previous conversation/Run for that one frame.
    private var selectedProjection: MacJournalPresentationOwner.Projection? { owner.projection(matching: reference) }
    private var parts: [MacAssistantJournalPart] { selectedProjection?.parts ?? [] }
    private var loadedReference: MacJournalMessageReference? { selectedProjection?.reference }

    @ViewBuilder private func journalParts(_ visibleParts: [MacAssistantJournalPart],
        allParts: [MacAssistantJournalPart], reference loadedReference: MacJournalMessageReference,
        inlineReasoning: Bool = false) -> some View {
        // Owned reads still use canonical Parts. Reference metadata is grouped
        // separately; prose, tools and interactive surfaces keep their flow.
        let grouping = MacJournalCompletedToolGrouping(inlineReasoning ? allParts : [])
        // Opening the process should immediately reveal the latest reasoning.
        // Keep earlier rounds available independently, without loading their bodies.
        let activeReasoningID = inlineReasoning ? visibleParts.last(where: { part in
            guard case .reasoning(let activity) = part.metadata else { return false }
            return MacJournalActivityTitle.hasDetails(title: activity.title, bodies: part.bodies)
        })?.part_id : nil
        ForEach(visibleParts, id: \.part_id) { part in
            if let group = grouping.groups[part.part_id] {
                MacJournalCompletedToolsView(reference: loadedReference, parts: group, stage: grouping.stages[part.part_id])
            } else if grouping.hiddenIDs.contains(part.part_id) {
                EmptyView()
            } else if case .reasoning(let activity) = part.metadata {
                if MacJournalActivityTitle.showsReasoning(state: activity.state,
                    hasDetails: MacJournalActivityTitle.hasDetails(title: activity.title, bodies: part.bodies)) {
                    let showInline = part.part_id == activeReasoningID
                    MacJournalActivityView(reference: loadedReference, part: part, activity: activity, isReasoning: true,
                        inlineDetails: showInline, defaultExpanded: showInline)
                }
            } else if case .step(let activity) = part.metadata {
                MacJournalActivityView(reference: loadedReference, part: part, activity: activity, isReasoning: false)
            } else if case .tool(let tool) = part.metadata {
                if MacExecutionStage.from(capabilityID: tool.capability_id, executionStage: tool.executionStage) == .compacting {
                    MacJournalCompactionRow(tool: tool)
                } else { MacJournalToolView(reference: loadedReference, part: part, tool: tool) }
            } else if case .error(let failure) = part.metadata {
                MacJournalFailureView(reference: loadedReference, part: part, failure: failure)
            } else if case .skill(let skill) = part.metadata {
                MacJournalSkillView(reference: loadedReference, part: part, skill: skill, delivery: effectiveDelivery)
            } else if case .modelAttempt(let attempt) = part.metadata {
                MacJournalModelAttemptView(reference: loadedReference, part: part, attempt: attempt)
            } else if case .task(let task) = part.metadata {
                MacJournalTaskView(reference: loadedReference, part: part, task: task,
                    guidance: taskGuidance[task.task_id], onSendGuidance: onSendTaskGuidance,
                    onRequestCancellation: onRequestTaskCancellation)
                    .id(loadedReference.ownerKey)
            } else if case .uiSurface(let value) = part.metadata {
                if value.surface.identity.owner.conversation_id == loadedReference.cursor.identity.conversation_id,
                   value.surface.identity.owner.message_id == loadedReference.cursor.identity.assistant_message_id,
                   uiSurfaceContext != nil {
                    MacMessageReferencedSurface(reference: value.surface, summary: value.summary)
                        .environment(\.appleStreamingRevealMode, effectiveDelivery == .running ? .appendOnly : .inactive)
                        .id(value.surface.identity)
                }
            } else if case .attachment(let attachment) = part.metadata {
                MacJournalSourceView(reference: loadedReference, part: part,
                    title: attachment.name, uri: attachment.uri, mime: attachment.mime_type,
                    operation: attachment.operation, isAttachment: true)
            } else if case .source(let source) = part.metadata {
                MacJournalSourceView(reference: loadedReference, part: part,
                    title: source.title, uri: source.uri, mime: source.mime_type)
            } else if case .citation(let citation) = part.metadata {
                MacJournalSourceView(reference: loadedReference, part: part,
                    title: citation.title, uri: citation.uri, mime: citation.mime_type, location: citation.location)
            } else if case .historical(let historical) = part.metadata {
                MacJournalHistoricalPartView(reference: loadedReference, part: part, historical: historical)
                    .id(MacHistoricalJournalPartViewKey(owner: loadedReference.ownerKey, partID: part.part_id,
                        canonicalRevision: historical.canonical_revision))
            } else if case .text(let text) = part.metadata,
               MacJournalPartFlow.rendersPublicTextPart(part, runDelivery: effectiveDelivery),
               let content = part.bodies.first(where: { $0.field == "markdown" }) {
                MacJournalTextPreview(reference: loadedReference, partID: part.part_id,
                    content: content, isFinal: text.is_final, liveReply: effectiveDelivery == .running)
            }
        }
    }

    var body: some View {
        // Derive page-wide rendering decisions once from the same snapshot.
        // ForEach must not rescan all Parts (and reread the observable owner)
        // for every row when a long journal projection is published.
        let projection = selectedProjection
        let ordered = projection?.parts ?? []
        let sources = MacJournalSourceGrouping(ordered)
        let renderable = ordered.filter { part in
            guard !sources.referenceIDs.contains(part.part_id) else { return false }
            if case .tool(let value) = part.metadata {
                return !MacToolTraceDisplayPolicy.isProtocolPlumbingTool(value.capability_id)
            }
            if case .text = part.metadata {
                return MacJournalPartFlow.rendersPublicTextPart(part, runDelivery: effectiveDelivery)
            }
            return true
        }
        let waiting = effectiveDelivery == .running && owner.error == nil && sources.parts.isEmpty
            && !renderable.contains { part in
                if case .text = part.metadata {
                    return part.bodies.contains { $0.field == "markdown" && $0.utf8_bytes != "0" }
                }
                return true
            }
        return VStack(alignment: .leading, spacing: 12) {
            if let projection {
                let loadedReference = projection.reference
                let answerFollows = AppleMessagePartFlow.answerFollowsActivity(renderable, kind: MacJournalPartFlow.activityKind)
                let flow = MacJournalPartFlow.segments(renderable, delivery: effectiveDelivery)
                ForEach(flow) { segment in
                    if segment.kind == .process {
                        let summary = MacTurnActivitySummary(journal: segment.parts, answerFollows: answerFollows)
                        MacJournalProcessView(partIDs: segment.parts.map(\.part_id), summary: summary,
                                              delivery: effectiveDelivery, reference: loadedReference,
                                              answered: AppleMessagePartFlow.hasWords(renderable, kind: MacJournalPartFlow.activityKind)) { previewOnly in
                            if previewOnly {
                                journalCompactLivePreview(parts: segment.parts, reference: loadedReference)
                            } else {
                                journalParts(segment.parts, allParts: ordered,
                                    reference: loadedReference, inlineReasoning: true)
                            }
                        }
                    } else { journalParts(segment.parts, allParts: ordered, reference: loadedReference) }
                }
                if !sources.parts.isEmpty {
                    MacJournalReferenceFooter(reference: loadedReference, parts: sources.parts)
                        .id(loadedReference.ownerKey)
                }
            }
            if let state = MacJournalRunStatus.attentionState(outcome) {
                VStack(alignment: .leading, spacing: 4) {
                    MacJournalStatusText(state: state)
                    if terminalFeedback?.owner == reference.ownerKey, let feedback = terminalFeedback?.value {
                        Text(feedback).font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
                    }
                }.accessibilityIdentifier("chat.journal.runOutcome")
            }
            if let error = owner.error {
                Text(error).font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
                Button { owner.request(reference, retry: true) } label: { Image(systemName: "arrow.clockwise") }
                    .accessibilityLabel(Text("Retry"))
            }
        }
        .animation(nil, value: ordered.map(\.part_id))
        .modifier(MacReplyLeadIn(waiting: waiting))
        .environment(\.journalPresentationOwner, owner)
        .modifier(MacMessageReaderPresenter(owner: owner))
        .onChange(of: reference, initial: true) { _, value in owner.request(value) }
        // No terminal lookup (or task restart) for each streaming cursor.
        .task(id: deliveryState == .running ? nil : reference) {
            guard deliveryState != .running else { return }
            let current = reference
            let read = Task.detached(priority: .utility) {
                let port = try MacJournalPortPool.port(for: current.databaseURL)
                return try port.canonicalRunTerminal(conversationID: current.cursor.identity.conversation_id,
                    runID: current.cursor.identity.run_id)
            }
            do {
                let terminal = try await withTaskCancellationHandler { try await read.value } onCancel: { read.cancel() }
                try Task.checkCancellation()
                if let terminal, terminal.runID == current.cursor.identity.run_id,
                   terminal.conversationID == current.cursor.identity.conversation_id {
                    terminalOutcome = (current.ownerKey, terminal.result.value.kind.rawValue)
                    terminalFeedback = terminal.result.value.blockedFeedback.map { (current.ownerKey, $0) }
                }
            } catch { /* Never invent success when the canonical result cannot be read. */ }
        }
        .onChange(of: loadedReference, initial: true) { _, loaded in
            if let loaded {
                onActivitiesLoaded(loaded.cursor.identity, Set(parts.compactMap { part in
                    switch part.metadata {
                    case .reasoning, .step, .tool, .error, .skill, .modelAttempt, .task: return part.part_id
                    default: return nil
                    }
                }), Set(parts.compactMap { part in
                    if case .task(let task) = part.metadata { return task.task_id }
                    return nil
                }))
                onReferencesLoaded(loaded.cursor.identity, Set(parts.compactMap { part in
                    if case .source(let source) = part.metadata { return source.source_id }
                    return nil
                }), Set(parts.compactMap { part in
                    if case .citation(let citation) = part.metadata { return citation.citation_id }
                    return nil
                }), Set(parts.compactMap { part in
                    if case .attachment(let attachment) = part.metadata { return attachment.attachment_id }
                    return nil
                }))
            }
        }
        .onDisappear { if presentationOwner == nil { localOwner.cancel() } }
    }

    @ViewBuilder
    private func journalCompactLivePreview(parts: [MacAssistantJournalPart], reference: MacJournalMessageReference) -> some View {
        let recentTools = Array(parts.filter { MacJournalPartFlow.activityKind($0) == .tool }.suffix(5))
        ForEach(recentTools, id: \.part_id) { part in
            if case .tool(let tool) = part.metadata {
                journalCompactToolRow(tool)
            }
        }
        if let part = parts.last(where: { MacJournalPartFlow.activityKind($0) == .reasoning }),
           let summary = part.bodies.first(where: { $0.field == "reasoning_summary" }) {
            MacJournalTextPreview(reference: reference, partID: part.part_id,
                content: summary, isFinal: false, presentation: .plain,
                usesMonospacedText: false, liveTailPreview: true)
                .font(.callout).foregroundStyle(.secondary)
                .accessibilityIdentifier("chat.journal.reasoning.preview")
        }
    }

    private func journalCompactToolRow(_ tool: MacAssistantJournalMetadata.Tool) -> MacCompactLiveToolRow {
        let rawTitle: String? = if case .inline(let value) = tool.title { value } else { nil }
        let rawURI: String? = if case .inline(let resources) = tool.affected_resources { resources.first?.uri } else { nil }
        let stage = MacExecutionStage.from(capabilityID: tool.capability_id, executionStage: tool.executionStage)
        let specific = AppleToolDisplayName.isCommand(tool.capability_id, executionStage: tool.executionStage)
            ? nil
            : MacExecutionStage.concreteToolHeading(title: rawTitle, capabilityID: tool.capability_id)
        let label = specific.map { AppleToolDisplayName.localizedActionTitle($0, capabilityID: tool.capability_id) }
            ?? (tool.state == "running" ? stage.runningNarrative : MacToolPresentationPolicy.displayTitle(for: tool.capability_id))
        return MacCompactLiveToolRow(
            title: label,
            target: MacExecutionStage.conciseTarget(from: rawURI),
            state: tool.state
        )
    }
}

@MainActor
private struct MacJournalReferenceFooter: View {
    let reference: MacJournalMessageReference
    let parts: [MacAssistantJournalPart]
    @State private var showsAll = false

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 5) {
                Text("Sources", tableName: "Chat")
                Text(parts.count, format: .number)
            }.font(.caption).foregroundStyle(.secondary)
            ForEach(Array(parts.prefix(showsAll ? parts.count : 3).enumerated()), id: \.element.part_id) { index, part in
                switch part.metadata {
                case .source(let value):
                    MacJournalSourceView(reference: reference, part: part, title: value.title,
                        uri: value.uri, mime: value.mime_type, referenceNumber: index + 1)
                case .citation(let value):
                    MacJournalSourceView(reference: reference, part: part, title: value.title,
                        uri: value.uri, mime: value.mime_type, location: value.location, referenceNumber: index + 1)
                default: EmptyView()
                }
            }
            if parts.count > 3 {
                Button { showsAll.toggle() } label: {
                    (showsAll ? Text("Show fewer sources", tableName: "Chat") : Text("Show all sources", tableName: "Chat"))
                        .font(.caption).foregroundStyle(.secondary)
                        .frame(minHeight: 28).contentShape(Rectangle())
                }.buttonStyle(.plain)
                    .accessibilityIdentifier("chat.journal.sources.toggle")
                    .accessibilityValue(showsAll ? Text("Expanded", tableName: "Chat") : Text("Collapsed", tableName: "Chat"))
            }
        }.accessibilityElement(children: .contain)
            .accessibilityIdentifier("chat.journal.references")
    }
}

@MainActor
private struct MacJournalSourceView: View {
    let reference: MacJournalMessageReference
    let part: MacAssistantJournalPart
    let title: MacJournalText
    let uri: MacJournalText
    let mime: MacJournalText?
    var location: MacAssistantJournalMetadata.Location?
    var operation: MacJournalText?
    var isAttachment = false
    var referenceNumber: Int? = nil
    @State private var showsDetails = false
    @State private var resolvedTitle: String?
    @State private var resolvedTitleKey: MacJournalFieldReadKey?
    @State private var resolvedURI: String?
    @State private var resolvedKey: MacJournalFieldReadKey?

    private var uriContent: MacAssistantJournalContentReference? {
        guard case .field(let field) = uri else { return nil }
        return part.bodies.first { $0.field == field }
    }

    private var readKey: MacJournalFieldReadKey {
        .init(databaseURL: reference.databaseURL, identity: reference.cursor.identity,
            partID: part.part_id, content: uriContent)
    }

    private var address: String? { inline(uri) ?? (resolvedKey == readKey ? resolvedURI : nil) }
    private var titleReadKey: MacJournalFieldReadKey {
        let field: String? = { if case .field(let field) = title { return field }; return nil }()
        return .init(databaseURL: reference.databaseURL, identity: reference.cursor.identity,
            partID: part.part_id, content: part.bodies.first { $0.field == field })
    }
    private var name: String? { inline(title) ?? (resolvedTitleKey == titleReadKey ? resolvedTitle : nil) }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if let address {
                MacJournalArtifactList(reference: reference, artifacts: [
                    .init(uri: address, name: name ?? URL(string: address)?.host ?? address,
                        mimeType: mime.flatMap(inline), operation: operation.flatMap(inline))
                ], referenceStyle: !isAttachment, referenceNumber: referenceNumber, onDetails: { showsDetails = true })
            } else if let name {
                Text(verbatim: name).font(isAttachment ? .body : .caption).foregroundStyle(.secondary)
                if let operation = operation.flatMap(inline) {
                    Text(verbatim: operation).font(.caption).foregroundStyle(.secondary)
                }
            }
            if let location {
                HStack {
                    if let page = location.page { Text("Page"); Text(verbatim: page) }
                    if let line = location.line_start { Text("Line"); Text(verbatim: line) }
                    if let end = location.line_end { Text(verbatim: "– " + end) }
                }.font(.caption).foregroundStyle(.secondary)
                if let section = location.section.flatMap(inline) { Text(verbatim: section).font(.caption) }
            }
        }
        .contextMenu {
            Button { showsDetails = true } label: { Text("Details") }
        }
        .accessibilityAction(named: Text("Details")) { showsDetails = true }
        .popover(isPresented: $showsDetails) {
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    if let name { Text(verbatim: name).font(.callout.weight(.medium)) }
                    if let address { Text(verbatim: address).font(.caption).textSelection(.enabled) }
                    ForEach(part.bodies, id: \.field) { content in
                        MacJournalTextPreview(reference: reference, partID: part.part_id, content: content, isFinal: true,
                            presentation: content.field == "source_evidence" ? .structured("evidence") : .plain,
                            usesMonospacedText: false)
                    }
                }.padding(16)
            }.frame(width: 440, height: 300)
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier(isAttachment ? "chat.journal.attachment" : "chat.journal.source")
        .onChange(of: reference.ownerKey) { _, _ in showsDetails = false }
        .task(id: titleReadKey) {
            let key = titleReadKey
            resolvedTitle = nil; resolvedTitleKey = nil
            guard let content = key.content else { return }
            do {
                let value = try await MacJournalTextRead.completeSmallText(reference, partID: part.part_id, content: content)
                try Task.checkCancellation()
                resolvedTitle = value; resolvedTitleKey = key
            } catch { /* Unresolved titles never borrow text from another Part. */ }
        }
        .task(id: readKey) {
            let key = readKey
            resolvedURI = nil
            resolvedKey = nil
            guard let content = key.content else { return }
            do {
                let value = try await MacJournalTextRead.completeSmallText(reference,
                    partID: part.part_id, content: content)
                try Task.checkCancellation()
                resolvedURI = value
                resolvedKey = key
            } catch {
                // The existing bounded body reader exposes read/retry errors.
                // Failure to resolve navigation must never enable a stale URL.
            }
        }
    }

    private func inline(_ value: MacJournalText) -> String? {
        if case .inline(let text) = value { return text }
        return nil
    }
}

nonisolated enum MacJournalSourceFieldPresentation {
    static func isPrimary(_ field: String) -> Bool {
        ["title", "name", "citation_section", "source_snippet"].contains(field)
    }
}

@MainActor
private struct MacJournalTaskView: View {
    let reference: MacJournalMessageReference
    let part: MacAssistantJournalPart
    let task: MacAssistantJournalMetadata.Task
    let guidance: AgentCoreTaskGuidanceQueue?
    let onSendGuidance: (String, String) -> Void
    let onRequestCancellation: (String) -> Void
    @Environment(\.macTranscriptReadOnly) private var readOnly
    @State private var draft = ""
    private var terminal: Bool { task.isTerminal }
    private var taskTitle: String {
        let trimmed = task.display_key.trimmingCharacters(in: .whitespacesAndNewlines)
        return (!trimmed.isEmpty && trimmed != task.task_id && trimmed != "task.background") ? trimmed
            : String(localized: "Task")
    }

    private var isStallCondition: Bool {
        task.state == "stall_warning" || task.state == "stall_timeout"
            || task.display_key.localizedCaseInsensitiveContains("stall_warning")
            || task.display_key.localizedCaseInsensitiveContains("stall_timeout")
            || part.bodies.contains { $0.field.localizedCaseInsensitiveContains("stall") }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Label {
                    Text(verbatim: taskTitle)
                } icon: {
                    Image(systemName: isStallCondition ? "exclamationmark.triangle.fill" : "list.bullet.rectangle")
                        .foregroundStyle(isStallCondition ? MacDesignColor.warning : .primary)
                }
                Spacer(minLength: 8)
                MacJournalStatusText(state: task.state)
            }
            if isStallCondition {
                Label(task.state == "stall_timeout" || task.display_key.localizedCaseInsensitiveContains("stall_timeout")
                        ? String(localized: "Task timed out due to inactivity", table: "Chat")
                        : String(localized: "Task appears stalled", table: "Chat"),
                    systemImage: "exclamationmark.triangle.fill")
                .font(.caption.weight(.medium))
                .foregroundStyle(MacDesignColor.warning)
            }
            if let fraction = task.progress?.fraction { ProgressView(value: fraction) }
            ForEach(part.bodies, id: \.field) { content in
                MacJournalTextPreview(reference: reference, partID: part.part_id, content: content,
                    isFinal: terminal, presentation: .plain)
            }
            if let guidance, !guidance.pending.isEmpty {
                ForEach(guidance.pending) { message in
                    Text(verbatim: message.content).font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
                }
            }
            if !readOnly, task.acceptsInteraction {
                HStack {
                    if task.supportsGuidance {
                    TextField(String(localized: "Task guidance", table: "Chat"), text: $draft)
                    Button {
                        let message = draft.trimmingCharacters(in: .whitespacesAndNewlines)
                        guard task.acceptsInteraction, task.supportsGuidance, !message.isEmpty else { return }
                        onSendGuidance(task.task_id, message)
                        draft = ""
                    } label: { Image(systemName: "arrow.up") }
                        .disabled(draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                        .accessibilityLabel(Text("Task guidance", tableName: "Chat"))
                    }
                    if task.supportsCancellation {
                    Button { onRequestCancellation(task.task_id) } label: {
                        Text("Cancel task", tableName: "Chat")
                    }.disabled(task.cancel_requested)
                    }
                }
            }
            if !readOnly, task.supportsCancellation { MacOwnedTaskRecoveryView(reference: reference, taskID: task.task_id) }
            // Controls send exact Task IDs to the existing admission port;
            // display state never synthesizes an execution lease or owner.
        }.accessibilityIdentifier("chat.journal.task")
    }
}

@MainActor
private struct MacJournalStatusText: View {
    let state: String
    private var label: LocalizedStringKey {
        switch state {
        case "pending": "Pending"
        case "waiting_for_permission": "Waiting for permission"
        case "waiting_for_input": "Waiting for your answer"
        case "running": "Running"
        case "completed": "Completed"
        case "delegation_accepted": "Delegated"
        case "incomplete": "Incomplete"
        case "blocked": "Blocked"
        case "finished", "sealed": "Finished"
        case "failed": "Failed"
        case "cancelling": "Cancelling"
        case "cancelled": "Cancelled"
        case "stall_warning": "Stall warning"
        case "stall_timeout": "Timed out"
        default: "Unknown"
        }
    }

    private var style: (tint: Color, bg: Color) {
        switch state {
        case "completed", "finished": (MacDesignColor.success, MacDesignColor.success.opacity(0.13))
        case "failed": (MacDesignColor.danger, MacDesignColor.danger.opacity(0.14))
        case "running", "cancelling": (MacDesignColor.info, MacDesignColor.info.opacity(0.13))
        case "waiting_for_permission", "waiting_for_input", "stall_warning", "stall_timeout": (MacDesignColor.warning, MacDesignColor.warning.opacity(0.14))
        default: (.secondary, Color.primary.opacity(0.06))
        }
    }

    var body: some View {
        let s = style
        MacFlowingStatusText(text: Text(label), isRunning: state == "running" || state == "cancelling")
            .font(.system(size: 11, weight: .medium)).foregroundStyle(s.tint)
            .padding(.horizontal, 8).padding(.vertical, 3).background(s.bg, in: Capsule())
    }
}

@MainActor
private struct MacJournalSkillView: View {
    let reference: MacJournalMessageReference
    let part: MacAssistantJournalPart
    let skill: MacAssistantJournalMetadata.Skill
    let delivery: MacChatMessage.DeliveryState?
    @State private var showsDetails = false

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                MacJournalSkillHeader(value: .init(skill: skill, delivery: delivery)).equatable()
                Button { showsDetails.toggle() } label: {
                    Image(systemName: "info.circle").frame(width: 28, height: 28)
                }.buttonStyle(.plain).foregroundStyle(.secondary)
                    .accessibilityLabel(Text("Details"))
                    .accessibilityIdentifier("chat.journal.skill.details")
                    .popover(isPresented: $showsDetails) {
                        MacJournalSkillDetails(skillID: skill.skill_id, runID: skill.run_id, mode: skill.mode,
                            modelTurns: skill.model_turns, toolCalls: skill.tool_calls, elapsedMillis: skill.elapsed_millis)
                            .padding(16).frame(width: 280)
                    }
            }
            ForEach(part.bodies, id: \.field) { content in
                MacJournalTextPreview(reference: reference, partID: part.part_id, content: content,
                    isFinal: skill.state != "running" || (delivery != nil && delivery != .running), presentation: .plain)
            }
        }.accessibilityIdentifier("chat.journal.skill")
            .onChange(of: reference.ownerKey) { _, _ in showsDetails = false }
    }
}

/// Cursor/body changes are deliberately absent from static Skill chrome.
nonisolated struct MacJournalSkillHeaderValue: Equatable {
    let title: String
    let state: String
    let modelTurns: String
    let toolCalls: String
    let elapsedMillis: String

    init(skill: MacAssistantJournalMetadata.Skill, delivery: MacChatMessage.DeliveryState? = nil) {
        if case .inline(let name) = skill.display_name, !name.isEmpty, name != skill.skill_id { title = name }
        else { title = MacBuiltInSkillID(rawValue: skill.skill_id)?.localizedTitle ?? skill.skill_id }
        if skill.state == "running", let delivery, delivery != .running {
            state = delivery == .cancelled ? "cancelled" : "incomplete"
        } else { state = skill.state }
        modelTurns = skill.model_turns
        toolCalls = skill.tool_calls
        elapsedMillis = skill.elapsed_millis
    }
}

@MainActor
private struct MacJournalSkillHeader: View, Equatable {
    let value: MacJournalSkillHeaderValue

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Image(systemName: "sparkles")
                Text(verbatim: value.title)
                Spacer(minLength: 8)
                MacJournalStatusText(state: value.state)
            }
        }.transaction { $0.animation = nil }
    }
}

@MainActor
struct MacJournalSkillDetails: View, Equatable {
    let skillID: String
    let runID: String
    let mode: String
    var modelTurns: String? = nil
    var toolCalls: String? = nil
    var elapsedMillis: String? = nil

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let modelTurns {
                LabeledContent { Text(verbatim: modelTurns) } label: { Text("Model turns", tableName: "Chat") }
            }
            if let toolCalls {
                LabeledContent { Text(verbatim: toolCalls) } label: { Text("Tool calls", tableName: "Chat") }
            }
            if let elapsedMillis, let duration = Self.duration(elapsedMillis) {
                Text(verbatim: duration).foregroundStyle(.secondary)
            }
        }.font(.caption).textSelection(.enabled).transaction { $0.animation = nil }
    }

    static func duration(_ milliseconds: String) -> String? {
        guard let value = Int64(milliseconds), value >= 0 else { return nil }
        let formatter = DateComponentsFormatter()
        formatter.allowedUnits = [.hour, .minute, .second]
        formatter.unitsStyle = .abbreviated
        formatter.maximumUnitCount = 2
        return formatter.string(from: Double(value) / 1000)
    }
}

@MainActor
private struct MacJournalModelAttemptView: View {
    let reference: MacJournalMessageReference
    let part: MacAssistantJournalPart
    let attempt: MacAssistantJournalMetadata.ModelAttempt

    private var presentation: AppleModelAttemptPresentation {
        .init(state: attempt.state, provider: attempt.provider, model: attempt.model,
            successorAttemptID: attempt.fallback_attempt_id, successorProvider: attempt.fallback_provider,
            successorModel: attempt.fallback_model)
    }

    private var failureSummary: String? { MacJournalFailurePresentation.message(for: attempt.failure_code) }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Image(systemName: "cpu")
                Text(verbatim: presentation.modelName)
                    .font(.callout.weight(.medium))
                    .lineLimit(2)
                Spacer(minLength: 8)
                if !presentation.hasSuccessor {
                    Text(presentation.title()).font(.caption)
                        .foregroundStyle(presentation.isFailure ? MacDesignColor.danger : Color.secondary)
                }
            }
            if let failureSummary {
                Text(verbatim: failureSummary).textSelection(.enabled)
            } else { attemptBodies }
            if presentation.hasSuccessor {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text(presentation.title())
                    if let nextModel = presentation.successorModelName { Text(verbatim: nextModel) }
                }.font(.callout).foregroundStyle(.secondary)
            }
            DisclosureGroup {
                VStack(alignment: .leading, spacing: 4) {
                    if let provider = attempt.provider { Text(verbatim: provider) }
                    Text(verbatim: attempt.attempt_id)
                    Text(verbatim: attempt.failure_code)
                    if let status = attempt.http_status { Text("HTTP \(status)") }
                    if let fallback = attempt.fallback_attempt_id { Text(verbatim: fallback) }
                    if let provider = attempt.fallback_provider { Text(verbatim: provider) }
                    if failureSummary != nil { attemptBodies }
                }.font(.caption).textSelection(.enabled)
            } label: { Text("Diagnostic details", tableName: "Chat") }
            .disclosureGroupStyle(MacRowDisclosureStyle(isPlain: true))
            // A recorded retryable failure does not authorize an automatic
            // retry; the next committed attempt owns that transition.
        }.accessibilityIdentifier("chat.journal.modelAttempt")
    }

    private var attemptBodies: some View {
        ForEach(part.bodies, id: \.field) { content in
            MacJournalTextPreview(reference: reference, partID: part.part_id, content: content,
                isFinal: attempt.state != "running", presentation: .plain)
        }
    }
}

@MainActor
private struct MacJournalFailureView: View {
    let reference: MacJournalMessageReference
    let part: MacAssistantJournalPart
    let failure: MacAssistantJournalMetadata.Failure
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Label {
                Text("Error")
            } icon: {
                Image(systemName: "exclamationmark.circle")
            }.foregroundStyle(MacDesignColor.danger)
            if let summary = MacJournalFailurePresentation.message(for: failure.code) {
                Text(verbatim: summary).textSelection(.enabled)
                if MacJournalFailurePresentation.canOpenModelSettings(for: failure.code) {
                    Button("mac.window.model_center") {
                        MacMainChatNavigationHandoff.openSectionInMainWorkspace("models", openWindow: openWindow)
                    }
                        .buttonStyle(MacPressFeedbackButtonStyle())
                        .accessibilityIdentifier("chat.journal.failure.open-model-settings")
                }
                DisclosureGroup {
                    Text(verbatim: failure.code).font(.caption).textSelection(.enabled)
                    failureBody
                } label: { Text("Diagnostic details", tableName: "Chat") }
                .disclosureGroupStyle(MacRowDisclosureStyle(isPlain: true))
            } else {
                failureBody
                Text(verbatim: failure.code).font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
            }
            // Recoverability is a display fact, not permission to resubmit a
            // tool or retry an effect whose settlement may still be unknown.
        }
        .accessibilityIdentifier("chat.journal.failure")
    }

    @ViewBuilder
    private var failureBody: some View {
        if let content = part.bodies.first(where: { $0.field == "failure_message" }) {
            MacJournalTextPreview(reference: reference, partID: part.part_id,
                content: content, isFinal: true, presentation: .plain)
        }
    }
}

@MainActor
private struct MacJournalCompletedToolsView: View {
    let reference: MacJournalMessageReference
    let parts: [MacAssistantJournalPart]
    var stage: MacExecutionStage? = nil
    @Environment(\.journalPresentationOwner) private var owner
    @Environment(\.journalProcessPartIDs) private var processPartIDs
    @State private var localExpanded = false
    private var expanded: Bool {
        get { owner?.completedToolsExpanded(partIDs: parts.map(\.part_id)) ?? localExpanded }
        nonmutating set {
            if newValue { owner?.retainProcessExpansion(partIDs: parts.map(\.part_id), in: processPartIDs) }
            if let owner, let first = parts.first { owner.completedToolExpansions[first.part_id] = newValue }
            else { localExpanded = newValue }
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button { expanded.toggle() } label: {
                HStack(spacing: 8) {
                    Image(systemName: "chevron.right")
                        .rotationEffect(.degrees(expanded ? 90 : 0))
                    Label {
                        if let stage {
                            Text(verbatim: "\(stage.groupTitle) · \(parts.count)")
                        } else { Text("\(parts.count) completed tools", tableName: "Chat") }
                    } icon: { Image(systemName: stage?.symbolName ?? "checkmark.circle") }
                    Spacer(minLength: 0)
                }
                .font(.caption.weight(.medium))
                .foregroundStyle(.secondary)
                .frame(maxWidth: .infinity, minHeight: 28, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityValue(expanded ? Text("Expanded", tableName: "Chat") : Text("Collapsed", tableName: "Chat"))
            .accessibilityIdentifier("chat.journal.completedTools")
            if expanded {
                VStack(alignment: .leading, spacing: 10) {
                    ForEach(parts, id: \.part_id) { part in
                        if case .tool(let tool) = part.metadata {
                            MacJournalToolView(reference: reference, part: part, tool: tool)
                        }
                    }
                }.padding(.top, 6)
                    .macDisclosureTransition()
            }
        }
        .animation(MacDesignTokens.Motion.disclosureAnimation, value: expanded)
    }
}

nonisolated enum MacJournalToolFieldPresentation {
    static func isResult(_ field: String) -> Bool { field == "tool_summary" || field == "tool_artifacts" }
}

@MainActor
private struct MacJournalCompactionRow: View {
    let tool: MacAssistantJournalMetadata.Tool

    private var isRunning: Bool { ["running", "pending"].contains(tool.state) }

    private var labelText: String {
        if isRunning { return MacExecutionStage.compacting.runningNarrative }
        return MacExecutionStage.compacting.completedFragment(count: 1)
    }

    private var detailText: String? {
        if case .inline(let summary) = tool.summary {
            let trimmed = summary.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty { return AppleToolSummary.localized(trimmed, capabilityID: tool.capability_id) }
        }
        if case .inline(let title) = tool.title {
            let trimmed = title.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty, trimmed.caseInsensitiveCompare("context.compacted") != .orderedSame,
               trimmed.caseInsensitiveCompare("compacted") != .orderedSame,
               trimmed.caseInsensitiveCompare("Context compacted") != .orderedSame { return trimmed }
        }
        return nil
    }

    var body: some View {
        HStack(spacing: 7) {
            Image(systemName: MacExecutionStage.compacting.symbolName)
                .font(.system(size: 11, weight: .medium))
                .foregroundStyle(.secondary)
                .frame(width: 14, height: 14)
                .accessibilityHidden(true)
            Text(verbatim: labelText)
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(.secondary)
                .lineLimit(1)
            if let detailText {
                Text(verbatim: detailText)
                    .font(.system(size: 11, weight: .regular, design: .monospaced))
                    .foregroundStyle(.tertiary)
                    .lineLimit(1)
                    .truncationMode(.tail)
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 9)
        .padding(.vertical, 5)
        .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: 7, style: .continuous)
                .strokeBorder(Color.primary.opacity(0.07), lineWidth: 0.5)
        }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("chat.journal.compactionRow")
    }
}

@MainActor
struct MacJournalToolView: View {
    let reference: MacJournalMessageReference
    let part: MacAssistantJournalPart
    let tool: MacAssistantJournalMetadata.Tool
    @Environment(\.macActivityWait) private var wait
    private var visibleState: String {
        if tool.state == "running", let wait, wait.matches(tool) { return wait.state }
        return tool.state
    }
    @Environment(\.journalSingleTool) private var singleTool
    @Environment(\.locale) private var locale
    private var rawSummary: String? {
        guard case .inline(let text) = tool.summary, !text.isEmpty else { return nil }
        return text
    }
    private var localizedSummary: String? {
        rawSummary.map { AppleToolSummary.localized($0, capabilityID: tool.capability_id, locale: locale) }
    }
    private func resultPresentation(for field: String) -> MacJournalBodyPresentation {
        guard let rawSummary else { return .toolField(field) }
        return field == "tool_output_text" ? .toolResultText(summary: rawSummary) : .toolResult(summary: rawSummary)
    }
    private var isCommand: Bool {
        AppleToolDisplayName.isCommand(tool.capability_id, executionStage: tool.executionStage)
    }
    @State private var localTechnicalExpanded = false
    @Environment(\.journalPresentationOwner) private var owner
    @Environment(\.journalProcessPartIDs) private var processPartIDs
    private var technicalExpanded: Bool {
        get { owner?.toolTechnicalExpansions[part.part_id] ?? localTechnicalExpanded }
        nonmutating set {
            if newValue { owner?.retainProcessExpansion(partIDs: [part.part_id], in: processPartIDs) }
            if let owner { owner.toolTechnicalExpansions[part.part_id] = newValue }
            else { localTechnicalExpanded = newValue }
            if newValue { expanded = true }
        }
    }
    @State private var localExpanded: Bool?
    private var expanded: Bool {
        get { singleTool || (owner?.expansions[part.part_id]?.userChoice ?? localExpanded ?? (tool.state == "waiting_for_permission")) }
        nonmutating set {
            if newValue { owner?.retainProcessExpansion(partIDs: [part.part_id], in: processPartIDs) }
            if let owner {
                var expansion = owner.expansions[part.part_id] ?? MacJournalActivityExpansion()
                expansion.setExpanded(newValue)
                owner.expansions[part.part_id] = expansion
            } else { localExpanded = newValue }
        }
    }

    init(reference: MacJournalMessageReference, part: MacAssistantJournalPart,
         tool: MacAssistantJournalMetadata.Tool) {
        self.reference = reference
        self.part = part
        self.tool = tool
        // A failed call must remain visible, but must not open its potentially
        // huge raw input/result or move the user's reading position.
    }

    private var completeInput: String? {
        guard isCommand, let owner, let input = part.bodies.first(where: { $0.field == "tool_input" }) else { return nil }
        return owner.body(partID: part.part_id, field: input.field).completeText(for: input, in: reference)
    }

    private static let payloadFields: Set<String> = ["tool_input", "tool_output", "tool_output_text"]

    private func fieldLabel(_ field: String) -> LocalizedStringKey {
        switch field {
        case "tool_input": "Input"
        case "tool_output", "tool_output_text": "Output"
        case "tool_artifacts": "Artifacts"
        case "tool_resources": "Resources"
        case "title": "Title"
        case "tool_summary": "Summary"
        case "permission_domain": "Permission"
        case "permission_rationale": "Reason"
        case "permission_decision": "Decision"
        case "origin_provider_id", "origin_provider_title", "origin_namespace": "Source"
        default: "Details"
        }
    }

    @ViewBuilder
    private var toolStatusIcon: some View {
        switch visibleState {
        case "completed", "finished":
            Image(systemName: "checkmark.circle.fill").font(.system(size: 14, weight: .medium)).foregroundStyle(MacDesignColor.success).frame(width: 18, height: 18)
        case "failed":
            Image(systemName: "xmark.circle.fill").font(.system(size: 14, weight: .medium)).foregroundStyle(MacDesignColor.danger).frame(width: 18, height: 18)
        case "running", "pending", "cancelling":
            ProgressView().controlSize(.mini).scaleEffect(0.85).tint(MacDesignColor.info).frame(width: 18, height: 18)
        case "waiting_for_permission", "waiting_for_input":
            Image(systemName: "hand.raised.fill").font(.system(size: 13.5, weight: .medium)).foregroundStyle(MacDesignColor.warning).frame(width: 18, height: 18)
        case "cancelled":
            Image(systemName: "minus.circle.fill").font(.system(size: 14, weight: .medium)).foregroundStyle(.secondary).frame(width: 18, height: 18)
        default:
            Image(systemName: "wrench.and.screwdriver").font(.system(size: 13, weight: .medium)).foregroundStyle(.secondary).frame(width: 18, height: 18)
        }
    }

    var body: some View {
        DisclosureGroup(isExpanded: Binding(get: { expanded }, set: { expanded = $0 })) {
            Group {
                VStack(alignment: .leading, spacing: 10) {
                    ForEach(part.bodies.filter { MacJournalToolFieldPresentation.isResult($0.field) }, id: \.field) { content in
                        MacJournalTextPreview(reference: reference, partID: part.part_id, content: content,
                            isFinal: tool.state != "running" && tool.state != "pending",
                            presentation: .toolField(content.field), usesMonospacedText: false)
                    }
                    let payloads = part.bodies.filter { Self.payloadFields.contains($0.field) }
                    AppleToolPayload(outputTitle: String(localized: "Result"),
                                     inputTitle: isCommand ? String(localized: "Command") : String(localized: "Parameters"),
                                     hasOutput: rawSummary != nil || payloads.contains { $0.field != "tool_input" },
                                     hasInput: payloads.contains { $0.field == "tool_input" },
                                     inputCopyText: completeInput) {
                        if let localizedSummary {
                            Text(verbatim: localizedSummary).font(.callout).textSelection(.enabled)
                                .foregroundStyle(tool.state == "failed" ? MacDesignColor.danger : Color.primary)
                        }
                        ForEach(payloads.filter { $0.field != "tool_input" }, id: \.field) { content in
                            MacJournalTextPreview(reference: reference, partID: part.part_id, content: content,
                                isFinal: tool.state != "running" && tool.state != "pending",
                                presentation: resultPresentation(for: content.field))
                        }
                    } input: {
                        ForEach(payloads.filter { $0.field == "tool_input" }, id: \.field) { content in
                            MacJournalTextPreview(reference: reference, partID: part.part_id, content: content,
                                isFinal: true, presentation: isCommand ? .commandInput : .toolField(content.field))
                        }
                    }
                    DisclosureGroup(isExpanded: Binding(get: { technicalExpanded }, set: { technicalExpanded = $0 })) {
                        technicalDetails
                    } label: {
                        Text("Technical details", tableName: "Chat")
                            .font(.caption).foregroundStyle(.secondary)
                    }
                    .disclosureGroupStyle(MacRowDisclosureStyle(isPlain: true, isTool: true))
                    .accessibilityElement(children: .contain)
                    .accessibilityIdentifier("chat.journal.tool.technicalDetails")
                }
                .padding(.horizontal, singleTool ? 0 : MacRowDisclosureStyle.plainInset)
                .padding(.leading, singleTool ? 0 : 28)
                .padding(.top, singleTool ? 0 : 6)
                .onAppear {
                    // This content is mounted only after the parent opens. Keep
                    // it visible if a second call joins the same process.
                    if singleTool, owner?.expansions[part.part_id]?.userChoice != true {
                        expanded = true
                    }
                }
            }
        } label: {
            HStack(alignment: .center, spacing: 10) {
                toolStatusIcon
                VStack(alignment: .leading, spacing: 3) {
                    if !isCommand, case .inline(let title) = tool.title, !title.isEmpty, title != tool.capability_id {
                        Text(verbatim: AppleToolDisplayName.localizedActionTitle(title, capabilityID: tool.capability_id))
                            .font(.system(size: MacDesignTokens.Typography.toolCall, weight: .medium))
                            .lineLimit(2)
                    } else {
                        Text(verbatim: MacToolPresentationPolicy.displayTitle(for: tool.capability_id))
                            .font(.system(size: MacDesignTokens.Typography.toolCall, weight: .medium))
                            .lineLimit(2)
                    }
                    if !expanded, tool.state == "failed", let localizedSummary {
                        Text(verbatim: localizedSummary)
                            .font(.system(size: 12))
                            .lineLimit(2)
                            .foregroundStyle(MacDesignColor.danger)
                    }
                }
                Spacer(minLength: 8)
                MacJournalStatusText(state: visibleState)
            }
            .font(.body)
            .frame(minHeight: 30)
        }
        .disclosureGroupStyle(MacRowDisclosureStyle(isPlain: true, isTool: true, showsHeader: !singleTool))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("chat.journal.tool")
    }

    private var technicalDetails: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(verbatim: tool.capability_id + " · " + tool.tool_call_id)
                .font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
            GroupBox("Source") {
                VStack(alignment: .leading, spacing: 4) {
                    Text(verbatim: tool.origin.kind)
                    inlineValue(tool.origin.provider_title)
                    inlineValue(tool.origin.provider_id)
                    inlineValue(tool.origin.namespace)
                }.frame(maxWidth: .infinity, alignment: .leading)
            }
            if let permission = tool.permission {
                // Display facts only: all decision controls remain on
                // the independently bound live permission challenge.
                GroupBox("Permission") {
                    VStack(alignment: .leading, spacing: 4) {
                        inlineValue(permission.permission_domain)
                        inlineValue(permission.rationale)
                        inlineValue(permission.decision)
                    }.frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            if case .inline(let resources) = tool.affected_resources, !resources.isEmpty {
                GroupBox("Resources") {
                    VStack(alignment: .leading, spacing: 4) {
                        ForEach(Array(resources.enumerated()), id: \.offset) { _, resource in
                            Text(verbatim: "\(resource.resource_type) · \(resource.operation) · \(resource.uri)")
                                .textSelection(.enabled)
                        }
                    }.frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            ForEach(part.bodies.filter { !MacJournalToolFieldPresentation.isResult($0.field) && !Self.payloadFields.contains($0.field) }, id: \.field) { content in
                VStack(alignment: .leading, spacing: 4) {
                    Text(fieldLabel(content.field)).font(.caption).foregroundStyle(.secondary)
                    MacJournalTextPreview(reference: reference, partID: part.part_id, content: content,
                        isFinal: tool.state != "running" && tool.state != "pending",
                        presentation: .toolField(content.field))
                }
            }
            if let fullOutput = tool.full_output {
                GroupBox("Full output") {
                    Text(verbatim: "\(fullOutput.message_id) / \(fullOutput.part_id) / \(fullOutput.tool_call_id)")
                        .font(.caption).textSelection(.enabled)
                }
            }
        }.padding(.top, 6)
    }

    @ViewBuilder private func inlineValue(_ value: MacJournalText?) -> some View {
        if let value, case .inline(let text) = value { Text(verbatim: text).textSelection(.enabled) }
    }
}

@MainActor
struct MacJournalProcessView<Content: View>: View {
    let partIDs: [String]
    let summary: MacTurnActivitySummary
    let delivery: MacChatMessage.DeliveryState?
    var reference: MacJournalMessageReference? = nil
    var answered = false
    @Environment(\.macActivityWait) private var wait
    @State private var preview: (source: MacTurnActivitySummary.JournalInput, name: String)?
    @ViewBuilder var content: (_ previewOnly: Bool) -> Content
    @Environment(\.journalPresentationOwner) private var owner
    @Environment(\.colorSchemeContrast) private var contrast
    @State private var localChoices: [String: Bool] = [:]
    @State private var hovering = false
    @State private var measuredBody: CGSize = .zero
    @State private var isLivePinnedToBottom = true
    @State private var liveStartedAt: Date?
    @State private var displayedTitle: String?
    @Environment(\.macTranscriptVisibleHeight) private var viewportHeight

    @State private var closingPreview = false
    private var manualChoice: Bool? {
        let choices = owner?.processChoices ?? localChoices
        return AppleMessagePartFlow.expansionChoice(partIDs.lazy.compactMap { choices[$0] })
    }
    private var expanded: Bool {
        CorePresentationPolicy.replyDetailsOpen(
            live: delivery == .running, answered: answered, reasoning: summary.hasThoughts,
            calls: summary.toolCount, choice: manualChoice
        )
    }

    private var activity: CorePresentationPolicy.ReplyActivity { summary.activity(delivery, input: wait != nil) }
    // Words that lead straight to the next tool do not replace the title.
    private var passing: Bool { activity == .answer && status == nil && displayedTitle != nil && displayedTitle != heading }
    private var active: Bool { activity == .executing || activity == .thinking || passing }
    private var requiresAttention: Bool { activity == .input }
    private var commandInput: MacTurnActivitySummary.JournalInput? {
        active && summary.runningCount == 1 ? summary.journalInput : nil
    }
    private var target: String? {
        if let preview, preview.source == commandInput { return preview.name }
        return summary.target
    }
    private var status: String? {
        if requiresAttention { return wait?.state ?? summary.waiting }
        if summary.cancelledCount > 0 { return "cancelled" }
        // A later generation failure or stop belongs to the response. Leave
        // groups with confirmed results alone when the message is sealed.
        if summary.toolCount > 0 && summary.toolCount == summary.completedStages.count { return nil }
        if delivery == .cancelled { return "cancelled" }
        if delivery == .failed { return "failed" }
        return nil
    }

    private var heading: String {
        if requiresAttention {
            return status == "waiting_for_permission" ? String(localized: "Waiting for permission") : String(localized: "Waiting for your answer")
        }
        if activity == .executing { return summary.currentTitle ?? String(localized: "Thinking") }
        if activity == .thinking { return String(localized: "Thinking") }
        return summary.completedTitle
    }

    private var symbol: String? {
        if requiresAttention { return "hand.raised" }
        if activity == .executing { return summary.currentStage?.symbolName }
        if active { return nil }
        if status == "failed" { return "exclamationmark.triangle" }
        if status == "cancelled" { return "stop.circle" }
        if summary.failedCount > 0 { return "list.bullet" }
        return summary.toolCount == 0 ? nil : "checkmark.circle"
    }

    private var tint: Color {
        if requiresAttention { return MacDesignColor.warning }
        if active { return .primary.opacity(0.72) }
        return status == "failed" ? MacDesignColor.danger : .secondary
    }

    private var parallelLabel: String {
        String(format: String(localized: "%lld running in parallel", table: "Chat"), Int64(summary.runningCount))
    }

    @ViewBuilder private var elapsed: some View {
        if active, let start = summary.earliest ?? liveStartedAt {
            TimelineView(.periodic(from: .now, by: 1)) { context in
                durationLabel(from: start, to: context.date)
            }
        } else if let start = summary.earliest, let end = summary.latest {
            durationLabel(from: start, to: end)
        }
    }

    @ViewBuilder private func durationLabel(from start: Date, to end: Date) -> some View {
        if let duration = MacExecutionStage.formattedDuration(seconds: Int(end.timeIntervalSince(start))) {
            Text(verbatim: "· " + duration).font(.callout.monospacedDigit())
                .foregroundStyle(.secondary).lineLimit(1)
        }
    }

    private var label: some View {
        let title = (activity == .executing || passing) && status == nil ? displayedTitle ?? heading : heading
        let parallel = active && summary.runningCount > 1
        let detail = parallel ? parallelLabel : (active && displayedTitle == heading && !expanded ? target : nil)
        return HStack(spacing: 6) {
            if let symbol {
                Image(systemName: symbol)
                    .font(.callout.weight(.medium))
                    .foregroundStyle(tint)
                    .contentTransition(.identity)
                    .transition(.identity)
                    .accessibilityHidden(true)
            }
            AppleReplyActivityTitle(title, active: active && status == nil,
                color: requiresAttention ? .primary : nil)
                .font(.body.weight(.medium))
                .layoutPriority(2)
                .transition(.identity)
            if let detail {
                Text(verbatim: detail)
                    .font(parallel ? .callout.monospacedDigit() : .callout.monospaced())
                    .foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                    .contentTransition(.identity)
                    .transition(.identity)
            }
            if !requiresAttention, let status {
                MacJournalStatusText(state: status)
                    .layoutPriority(2)
                    .transition(.identity)
            }
            if !requiresAttention {
                elapsed
                    .transition(.identity)
                    .transaction { $0.animation = nil }
            }
            Image(systemName: "chevron.right")
                .font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                .rotationEffect(.degrees(expanded ? 90 : 0))
                .animation(ReasoningMotion.reveal, value: expanded)
                .accessibilityHidden(true)
            Spacer(minLength: 0)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, MacDesignTokens.Spacing.sm)
        .padding(.vertical, MacDesignTokens.Spacing.xs)
        .contentShape(Rectangle())
        .background(hovering ? MacDesignColor.hover : Color.clear, in: RoundedRectangle(cornerRadius: 9))
        .animation(nil, value: title)
        .animation(nil, value: symbol)
        .animation(nil, value: detail)
        .animation(.easeOut(duration: 0.14), value: hovering)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button {
                let next = !expanded
                closingPreview = !next && manualChoice == nil
                withAnimation(ReasoningMotion.reveal) {
                    if let owner { for id in partIDs { owner.processChoices[id] = next } }
                    else { for id in partIDs { localChoices[id] = next } }
                }
            } label: { label }
            .buttonStyle(.plain)
            .onHover { next in
                if next && MacTranscriptScrollActivity.isScrolling { return }
                if hovering != next { hovering = next }
            }
            .accessibilityValue(expanded ? Text("Expanded", tableName: "Chat") : Text("Collapsed", tableName: "Chat"))
            .accessibilityIdentifier("chat.journal.process.toggle")
            .task(id: commandInput) {
                // Read one small, immutable argument body only while its
                // command is still running. Completed rows stay entirely lazy.
                guard let input = commandInput, let reference else { preview = nil; return }
                do {
                    try await Task.sleep(for: .seconds(NolaReplyMotion.delay))
                    let body = try await MacJournalTextRead.range(reference, partID: input.id,
                                                              content: input.content, offset: "0")
                    try Task.checkCancellation()
                    guard body.end_of_content,
                          let name = AppleToolDisplayName.commandPreview(capabilityID: input.capabilityID, arguments: body.text,
                                                                      executionStage: input.executionStage)
                    else { return }
                    preview = (input, name)
                } catch { /* Optional preview. The tool's own reader offers retry. */ }
            }
            .task(id: heading) {
                let next = heading
                // Coalesce bursts of brief calls without delaying status,
                // approval controls, the actual event list or a final result.
                if (activity == .executing || activity == .answer) && status == nil && displayedTitle != nil {
                    do { try await Task.sleep(for: .seconds(NolaReplyMotion.delay)) }
                    catch { return }
                }
                if !Task.isCancelled, displayedTitle != next { displayedTitle = next }
            }
            ReasoningReveal(expanded: expanded) {
                let isLiveCompact = delivery == .running && manualChoice == nil
                let contentHeight = measuredBody.height
                let baseMaxHeight = viewportHeight.map { $0 * NolaReplyMotion.detailFraction } ?? .infinity
                let maxViewportHeight = isLiveCompact ? min(baseMaxHeight, 148) : baseMaxHeight
                ScrollViewReader { proxy in
                    ScrollView(.vertical, showsIndicators: contentHeight > maxViewportHeight) {
                        VStack(alignment: .leading, spacing: 6) {
                            content(manualChoice == nil || closingPreview)
                            Color.clear.frame(height: 1).id("mac-journal-process-live-bottom")
                        }
                        .frame(maxWidth: .infinity, alignment: .topLeading)
                        .padding(.horizontal, 12).padding(.top, 4).padding(.bottom, 10)
                        .transaction { if !$0.disablesAnimations { $0.animation = nil } }
                        .onGeometryChange(for: CGRect.self) { $0.frame(in: .named("mac-journal-process-scroll")) } action: { frame in
                            guard frame.height > 0, frame.width > 0 else { return }
                            let nearBottom = frame.maxY - min(frame.height, maxViewportHeight)
                                <= MacMarkdownTypography.bodySize * AppleFontScalePreference.current.multiplier
                            // Hold the live height through brief stage changes at the
                            // same width. Rewrapping invalidates that measurement.
                            var next = frame.size
                            if isLiveCompact && next.width == measuredBody.width {
                                next.height = max(next.height, contentHeight)
                            }
                            if next != measuredBody {
                                measuredBody = next
                                if nearBottom { isLivePinnedToBottom = true }
                            } else {
                                isLivePinnedToBottom = nearBottom
                            }
                        }
                    }
                    .coordinateSpace(name: "mac-journal-process-scroll")
                    .frame(height: contentHeight > 0 ? min(contentHeight, maxViewportHeight) : nil)
                    .frame(maxHeight: maxViewportHeight, alignment: .topLeading)
                    .overlay(alignment: .top) {
                        if isLiveCompact && contentHeight > maxViewportHeight && isLivePinnedToBottom {
                            LinearGradient(colors: [MacDesignColor.surfaceRaised, MacDesignColor.surfaceRaised.opacity(0)], startPoint: .top, endPoint: .bottom)
                                .frame(height: MacMarkdownTypography.bodySize * AppleFontScalePreference.current.multiplier).allowsHitTesting(false)
                        }
                    }
                    .onAppear {
                        if delivery == .running && liveStartedAt == nil { liveStartedAt = Date() }
                        if isLiveCompact && isLivePinnedToBottom { proxy.scrollTo("mac-journal-process-live-bottom", anchor: .bottom) }
                    }
                    .onDisappear {
                        measuredBody = .zero
                        isLivePinnedToBottom = true
                        closingPreview = false
                    }
                    .onChange(of: contentHeight) { _, _ in if isLiveCompact && isLivePinnedToBottom { proxy.scrollTo("mac-journal-process-live-bottom", anchor: .bottom) } }
                    .onChange(of: partIDs) { _, _ in if isLiveCompact && isLivePinnedToBottom { proxy.scrollTo("mac-journal-process-live-bottom", anchor: .bottom) } }
                }
            }
        }
        .onAppear { if delivery == .running && liveStartedAt == nil { liveStartedAt = Date() } }
        .onChange(of: delivery) { _, next in if next == .running, liveStartedAt == nil { liveStartedAt = Date() } }
        .background {
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .fill(expanded ? MacDesignColor.surfaceRaised.opacity(0.92) : Color.clear)
                .animation(ReasoningMotion.surface, value: expanded)
        }
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(
                    LinearGradient(
                        colors: requiresAttention || contrast == .increased
                            ? [Color(nsColor: .separatorColor), Color(nsColor: .separatorColor)]
                            : [Color.primary.opacity(0.12), Color.primary.opacity(0.05)],
                        startPoint: .top,
                        endPoint: .bottom
                    ),
                    lineWidth: requiresAttention || contrast == .increased ? 1 : 0.75
                )
                .opacity(expanded || requiresAttention || contrast == .increased ? 1 : 0)
                .animation(ReasoningMotion.surface, value: expanded)
        }
        .shadow(color: Color.black.opacity(expanded ? 0.06 : 0), radius: expanded ? 8 : 0, x: 0, y: expanded ? 2 : 0)
        .environment(\.journalProcessPartIDs, partIDs)
        .environment(\.journalSingleTool, summary.toolCount == 1)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("chat.journal.process")
    }
}

@MainActor
private struct MacJournalActivityView: View {
    let reference: MacJournalMessageReference
    let part: MacAssistantJournalPart
    let activity: MacAssistantJournalMetadata.Activity
    let isReasoning: Bool
    var inlineDetails = false
    var defaultExpanded = true
    @Environment(\.journalPresentationOwner) private var owner
    @State private var localExpansion = MacJournalActivityExpansion()
    private var expansion: MacJournalActivityExpansion {
        get { owner?.expansions[part.part_id] ?? localExpansion }
        nonmutating set {
            if let owner { owner.expansions[part.part_id] = newValue }
            else { localExpansion = newValue }
        }
    }
    // The enclosing process owns disclosure. Single-round reasoning opens
    // inline, while earlier completed rounds in multi-round runs stay compact.
    private var expanded: Bool { expansion.userChoice ?? defaultExpanded }

    private var hasDetails: Bool { MacJournalActivityTitle.hasDetails(title: activity.title, bodies: part.bodies) }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if inlineDetails {
                details
            } else if isReasoning || hasDetails {
                Button {
                    var next = expansion
                    next.setExpanded(!expanded)
                    expansion = next
                } label: {
                    HStack(spacing: 8) {
                        Image(systemName: "chevron.right")
                            .rotationEffect(.degrees(expanded ? 90 : 0))
                            .animation(ReasoningMotion.reveal, value: expanded)
                            .font(.caption.weight(.semibold))
                        activityLabel
                        Spacer(minLength: 0)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.vertical, 8)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityValue(expanded ? Text("Expanded", tableName: "Chat") : Text("Collapsed", tableName: "Chat"))
                .accessibilityIdentifier(isReasoning ? "chat.journal.reasoning.toggle" : "chat.journal.step.toggle")
                ReasoningReveal(expanded: expanded) { details }
            } else { activityLabel }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityIdentifier(isReasoning ? "chat.journal.reasoning" : "chat.journal.step")
        .onChange(of: activity.isRunning, initial: true) { _, running in
            expansion.observe(isRunning: running)
        }
    }

    private var details: some View {
        VStack(alignment: .leading, spacing: 8) {
            if case .field(let field) = activity.title,
               let title = part.bodies.first(where: { $0.field == field }) {
                MacJournalTextPreview(reference: reference, partID: part.part_id,
                    content: title, isFinal: !activity.isRunning)
            }
            if let summary = part.bodies.first(where: { $0.field == "reasoning_summary" }) {
                let bytes = Int(summary.utf8_bytes) ?? 0
                let useLightweightPlain = activity.isRunning || bytes > 4096
                MacJournalTextPreview(reference: reference, partID: part.part_id, content: summary,
                    isFinal: !activity.isRunning, presentation: useLightweightPlain ? .plain : .markdown,
                    usesMonospacedText: false, liveTailPreview: activity.isRunning)
            }
            if !hasDetails {
                Text(activity.isRunning ? String(localized: "Waiting for thinking content…", table: "Chat")
                    : String(localized: "No thinking details were returned.", table: "Chat"))
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
        }
        .font(.callout)
        .foregroundStyle(.secondary)
        .padding(.leading, 18)
        .padding(.top, 4)
        .padding(.bottom, 4)
    }

    private var activityLabel: some View {
        HStack(spacing: 6) {
            if isReasoning {
                if activity.isRunning {
                    MacBreathingStatusLight(diameter: 10)
                }
            } else if activity.isRunning {
                MacBreathingStatusLight(diameter: 10)
            } else { Image(systemName: MacJournalActivityTitle.symbol(state: activity.state)) }
            Text(MacJournalActivityTitle.label(isReasoning: isReasoning, isRunning: activity.isRunning,
                inlineTitle: { if case .inline(let title) = activity.title { return title }; return nil }()))
                .lineLimit(2)
            if !isReasoning && ["pending", "waiting_for_permission", "waiting_for_input", "failed", "cancelled"].contains(activity.state) {
                MacJournalStatusText(state: activity.state)
            }
        }
        .font(.body)
        .foregroundStyle(.secondary)
    }
}

@MainActor
private struct MacJournalTextPreview: View {
    let reference: MacJournalMessageReference
    let partID: String
    let content: MacAssistantJournalContentReference
    let isFinal: Bool
    var presentation: MacJournalBodyPresentation = .markdown
    var usesMonospacedText = true
    var liveTailPreview = false
    var liveReply = false
    @Environment(\.journalPresentationOwner) private var owner
    @Environment(\.journalProcessPartIDs) private var processPartIDs
    @State private var localState = MacJournalBodyState()
    @State private var attachedState: MacJournalBodyState?
    @State private var attachedOwnerKey: MacJournalOwnerKey?
    private var state: MacJournalBodyState {
        if attachedOwnerKey == reference.ownerKey, let attachedState { return attachedState }
        return owner?.body(partID: partID, field: content.field) ?? localState
    }
    private var request: MacJournalBodyState.Request {
        .init(reference: reference, partID: partID, content: content, isFinal: isFinal, presentation: presentation)
    }

    var body: some View {
        let epoch = owner?.readerEpoch
        // A reply delivered in one sealed part never visits the incremental
        // text renderer. Reveal its first read, without replaying an archive.
        let awaitingRead = state.loadState == .loading && state.error == nil
        return VStack(alignment: .leading, spacing: 8) {
            if let artifacts = state.artifacts {
                MacJournalArtifactList(reference: reference, artifacts: artifacts)
            } else if presentation == .markdown {
                // Keep one unified MacMarkdownView identity from first streaming delta
                // through sealed completion so layout spacing never jumps on finish.
                let source = state.markdownProjection?.renderedSource ?? state.text
                let liveStreaming = !isFinal && (state.markdownProjection?.hasStreamed ?? liveReply)
                MacMarkdownView(
                    markdown: source,
                    isStreaming: !isFinal,
                    animatesAppends: liveStreaming,
                    animatesInitialContent: !MacTranscriptScrollActivity.isScrolling(in: reference.cursor.identity.conversation_id)
                )
            } else {
                let previewText = (liveTailPreview && !isFinal) ? MacJournalPlainPreview.liveTail(state.text)
                    : MacJournalPlainPreview.text(state.text)
                if !previewText.isEmpty {
                    Text(verbatim: previewText)
                        .font(usesMonospacedText ? .system(.callout, design: .monospaced) : .callout)
                        .lineSpacing(3)
                        .textSelection(.enabled)
                }
                if presentation == .commandInput, let command = state.commandDetails {
                    if let note = command.note, !note.isEmpty {
                        Text(verbatim: note).font(.callout).foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                    }
                    if let options = command.options {
                        Text("Parameters").font(.callout.weight(.medium))
                        Text(verbatim: MacJournalPlainPreview.text(options))
                            .font(.system(.callout, design: .monospaced)).textSelection(.enabled)
                    }
                }
            }
            if !(liveTailPreview && !isFinal) && (state.loadState.showsFullReader
                    || (presentation != .markdown && MacJournalPlainPreview.text(state.text) != state.text)
                    || state.commandDetails?.options.map({ MacJournalPlainPreview.text($0) != $0 }) == true) {
                if !state.text.isEmpty { Text("history.preview.label", tableName: "Chat").font(.caption).foregroundStyle(.secondary) }
                Button {
                    owner?.retainProcessExpansion(partIDs: [partID], in: processPartIDs)
                    if let epoch {
                        owner?.openReader(.body(.init(reference: reference, partID: partID,
                            content: content, presentation: presentation)), epoch: epoch)
                    }
                }
                    label: { Text("history.reader.open", tableName: "Chat") }
                    .buttonStyle(.link)
                    .accessibilityIdentifier("journal-reader-open")
            }
            if let error = state.error {
                Text(error).font(.caption).foregroundStyle(.secondary)
                Button { state.request(request, retry: true) } label: { Image(systemName: "arrow.clockwise") }
                    .accessibilityLabel(Text("Retry"))
            }
        }
        .opacity(awaitingRead ? 0 : 1)
        .animation(liveReply && isFinal ? ReasoningMotion.handoff : nil, value: awaitingRead)
        .simultaneousGesture(TapGesture().onEnded { owner?.retainProcessExpansion(partIDs: [partID], in: processPartIDs) })
        .onChange(of: request, initial: true) { _, value in
            if attachedState == nil || attachedOwnerKey != reference.ownerKey {
                attachedState = state
                attachedOwnerKey = reference.ownerKey
            }
            state.request(value)
        }
        .onDisappear { if owner == nil { localState.cancel() } }
    }
}

@MainActor
struct MacJournalArtifactList: View {
    private struct ProofReadKey: Hashable {
        let owner: MacJournalOwnerKey
        let retry: Int
    }
    let reference: MacJournalMessageReference
    let artifacts: [MacCorePartArtifact]
    var referenceStyle = false
    var referenceNumber: Int? = nil
    var onDetails: (() -> Void)? = nil
    @State private var hoveredReference: Int?
    @State private var localOwner: MacJournalOwnerKey?
    @State private var proofFailed = false
    @State private var proofRetry = 0
    @Environment(\.openURL) private var openURL
    @Environment(\.macOpenFileReference) private var openFileReference

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(Array(artifacts.enumerated()), id: \.offset) { index, artifact in
                let destination = MacJournalArtifactDestination.resolve(artifact.uri, localJournal: !referenceStyle && localOwner == reference.ownerKey)
                Group {
                    if referenceStyle, case .web(let url) = destination {
                        Link(destination: url) { referenceLabel(artifact, highlighted: hoveredReference == index) }
                            .buttonStyle(.plain)
                    } else if referenceStyle {
                        Button { open(destination) } label: { referenceLabel(artifact, highlighted: hoveredReference == index) }
                            .buttonStyle(.plain).disabled(destination == nil)
                    } else if case .some(.localFile(let url)) = destination, Self.isImageArtifact(artifact, url: url) {
                        MacJournalArtifactImageThumbnail(url: url, name: artifact.name,
                            onOpen: { open(destination) },
                            fallback: { artifactLabelButton(artifact: artifact, destination: destination) }
                        )
                    } else if case .some(.localFile(let url)) = destination, Self.isVideoArtifact(artifact, url: url) {
                        MacJournalArtifactVideoCard(url: url, name: artifact.name, onOpen: { open(destination) })
                    } else { artifactLabelButton(artifact: artifact, destination: destination) }
                }
                .onHover { next in
                    if next && MacTranscriptScrollActivity.isScrolling { return }
                    let target: Int? = next ? index : nil
                    if hoveredReference != target { hoveredReference = target }
                }
                .help(artifact.uri)
                .contextMenu {
                    if case .some(.localFile(let url)) = destination {
                        Button(String(localized: "Preview")) { openFileReference(.init(url: url, line: nil, column: nil)) }
                        Button("Reveal in Finder") { NSWorkspace.shared.activateFileViewerSelecting([url]) }
                    } else if case .some(.web(let url)) = destination {
                        Button("Open Link") { openURL(url) }
                    }
                    if let onDetails { Button { onDetails() } label: { Text("Details") } }
                }
            }
            if proofFailed {
                Button { proofRetry += 1 } label: { Text("Retry") }
                    .buttonStyle(.link)
                    .accessibilityIdentifier("chat.journal.artifact.retry")
            }
        }
        .task(id: ProofReadKey(owner: reference.ownerKey, retry: proofRetry)) {
            let key = reference.ownerKey
            localOwner = nil
            proofFailed = false
            // Web references need no local-file provenance lookup, especially
            // when a research reply has dozens of citations.
            if referenceStyle || artifacts.allSatisfy({ if case .web = MacJournalArtifactDestination.resolve($0.uri, localJournal: false) { return true }; return false }) { return }
            do {
                let local = try await MacJournalTextRead.isLocal(reference)
                try Task.checkCancellation()
                localOwner = local ? key : nil
            } catch {
                // Unproven provenance never opens a local path. Retry is an
                // explicit bounded read, not a query on every stream cursor.
                if !Task.isCancelled { proofFailed = true }
            }
        }
    }

    private static func compactArtifactTypeLabel(name: String, mimeType: String?) -> String? {
        let ext = (name as NSString).pathExtension.trimmingCharacters(in: .whitespacesAndNewlines).uppercased()
        if !ext.isEmpty && ext.count <= 6 { return ext }
        guard let mime = mimeType?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(), !mime.isEmpty else { return nil }
        if mime.contains("presentation") || mime.contains("powerpoint") { return "PPTX" }
        if mime.contains("wordprocessing") || mime.contains("msword") { return "DOCX" }
        if mime.contains("spreadsheet") || mime.contains("excel") { return "XLSX" }
        if mime == "application/pdf" { return "PDF" }
        if mime.contains("zip") { return "ZIP" }
        if let slash = mime.lastIndex(of: "/") {
            let sub = String(mime[mime.index(after: slash)...]).uppercased()
            if !sub.isEmpty && sub.count <= 8 { return sub }
        }
        return nil
    }

    private func artifactLabelButton(artifact: MacCorePartArtifact, destination: MacJournalArtifactDestination?) -> some View {
        let typeLabel = Self.compactArtifactTypeLabel(name: artifact.name, mimeType: artifact.mimeType)
        return Button { open(destination) } label: {
            HStack(spacing: 7) {
                Image(systemName: "doc.text").font(.system(size: 12.5, weight: .medium)).foregroundStyle(AppleInlineReferenceStyle.linkColor)
                Text(verbatim: artifact.name).font(.system(size: 13, weight: .medium)).foregroundStyle(Color.primary).lineLimit(1).truncationMode(.middle)
                if let typeLabel {
                    Text(verbatim: typeLabel).font(.system(size: 10.5, weight: .semibold)).foregroundStyle(.secondary)
                        .padding(.horizontal, 5).padding(.vertical, 1.5)
                        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 4, style: .continuous))
                }
            }
            .padding(.horizontal, 10).padding(.vertical, 6)
            .background(MacDesignColor.surfaceRaised, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(MacDesignColor.hairline, lineWidth: 1))
            .contentShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
        }
        .buttonStyle(.plain).disabled(destination == nil)
    }

    private static func isImageArtifact(_ artifact: MacCorePartArtifact, url: URL) -> Bool {
        if artifact.mimeType?.lowercased().hasPrefix("image/") == true { return true }
        return ["png", "jpg", "jpeg", "gif", "heic", "webp", "tiff", "bmp", "svg"].contains(url.pathExtension.lowercased())
    }

    private static func isVideoArtifact(_ artifact: MacCorePartArtifact, url: URL) -> Bool {
        if artifact.mimeType?.lowercased().hasPrefix("video/") == true { return true }
        return ["mp4", "m4v", "mov", "webm"].contains(url.pathExtension.lowercased())
    }

    private func open(_ destination: MacJournalArtifactDestination?) {
        switch destination {
        case .web(let url): openURL(url)
        case .localFile(let url): openFileReference(.init(url: url, line: nil, column: nil))
        case nil: break
        }
    }

    private func referenceLabel(_ artifact: MacCorePartArtifact, highlighted: Bool) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            if let referenceNumber { Text(verbatim: "[\(referenceNumber)]").monospacedDigit() }
            Text(verbatim: artifact.name).lineLimit(2).underline(highlighted || AppleInlineReferenceStyle.safeWebURL(artifact.uri) != nil)
            if let host = AppleInlineReferenceStyle.safeWebURL(artifact.uri)?.host() {
                Text(verbatim: host).lineLimit(1).truncationMode(.middle)
            }
        }
        .font(.caption).foregroundStyle(highlighted ? Color.primary : Color(nsColor: .secondaryLabelColor))
        .frame(maxWidth: .infinity, minHeight: 28, alignment: .leading).contentShape(Rectangle())
    }
}

@MainActor
struct MacJournalArtifactVideoCard: View {
    let url: URL
    let name: String
    let onOpen: () -> Void
    @State private var player: AVPlayer?

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ZStack {
                Color.black
                if let player {
                    VideoPlayer(player: player)
                }
            }
            .frame(maxWidth: 440, minHeight: 220, maxHeight: 260)
            HStack(spacing: 8) {
                Image(systemName: "film")
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(AppleInlineReferenceStyle.linkColor)
                Text(verbatim: name)
                    .font(.system(size: 12.5, weight: .medium))
                    .foregroundStyle(Color.primary)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Spacer(minLength: 8)
                Button(action: onOpen) {
                    Text(String(localized: "Preview"))
                        .font(.system(size: 11.5, weight: .medium))
                }
                .buttonStyle(.borderless)
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 7)
            .background(MacDesignColor.surfaceRaised)
        }
        .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .strokeBorder(MacDesignColor.hairline, lineWidth: 1)
        )
        .frame(maxWidth: 440, alignment: .leading)
        .onAppear { player = AVPlayer(url: url) }
        .onDisappear { player?.pause(); player = nil }
    }
}

@MainActor
struct MacJournalArtifactImageThumbnail<Fallback: View>: View {
    let url: URL
    let name: String
    let onOpen: () -> Void
    @ViewBuilder let fallback: () -> Fallback
    @State private var image: NSImage?
    @State private var loadFailed = false
    @State private var isHovered = false
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        Group {
            if let image {
                Button(action: onOpen) {
                    VStack(alignment: .leading, spacing: 5) {
                        ZStack(alignment: .topTrailing) {
                            Image(nsImage: image).resizable().scaledToFit().frame(maxWidth: 420, maxHeight: 280)
                                .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                                .overlay {
                                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                                        .strokeBorder(Color.primary.opacity(isHovered ? 0.24 : (colorScheme == .dark ? 0.14 : 0.10)), lineWidth: isHovered ? 1.0 : 0.75)
                                }
                            if isHovered {
                                Label(String(localized: "Preview"), systemImage: "eye")
                                    .font(.system(size: 11, weight: .medium)).foregroundStyle(.primary)
                                    .padding(.horizontal, 8).padding(.vertical, 4)
                                    .background(.ultraThinMaterial, in: Capsule())
                                    .overlay { Capsule().strokeBorder(Color.primary.opacity(0.14), lineWidth: 0.5) }
                                    .padding(8).transition(.opacity)
                            }
                        }
                        Text(verbatim: name).font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                    }
                }
                .buttonStyle(.plain)
                .onHover { hovering in
                    if hovering && MacTranscriptScrollActivity.isScrolling { return }
                    if isHovered != hovering { isHovered = hovering }
                }
                .help(name)
            } else { fallback() }
        }
        .task(id: url) {
            guard !loadFailed else { return }
            let targetURL = url
            let loaded: NSImage? = await Task.detached(priority: .utility) {
                let accessed = targetURL.startAccessingSecurityScopedResource()
                defer { if accessed { targetURL.stopAccessingSecurityScopedResource() } }
                if let source = CGImageSourceCreateWithURL(targetURL as CFURL, nil) {
                    let options: [CFString: Any] = [
                        kCGImageSourceCreateThumbnailFromImageAlways: true,
                        kCGImageSourceCreateThumbnailWithTransform: true,
                        kCGImageSourceShouldCacheImmediately: true,
                        kCGImageSourceThumbnailMaxPixelSize: 840,
                    ]
                    if let cg = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) {
                        return NSImage(cgImage: cg, size: NSSize(width: cg.width, height: cg.height))
                    }
                }
                return NSImage(contentsOf: targetURL)
            }.value
            guard !Task.isCancelled else { return }
            if let loaded { image = loaded } else { loadFailed = true }
        }
    }
}

@MainActor
struct MacJournalTextReader: View {
    @Environment(\.dismiss) private var dismiss
    let reference: MacJournalMessageReference
    let partID: String
    let content: MacAssistantJournalContentReference
    let presentation: MacJournalBodyPresentation
    @State private var text = ""
    @State private var displayedText = ""
    @State private var artifacts: [MacCorePartArtifact]?
    @State private var offset = "0"
    @State private var complete = false
    @State private var loading = false
    @State private var error: String?
    @State private var pageTask: Task<Void, Never>?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                if let artifacts {
                    MacJournalArtifactList(reference: reference, artifacts: artifacts)
                } else if presentation == .markdown {
                    MacMarkdownView(markdown: displayedText, isStreaming: !complete, animatesAppends: !complete)
                } else { Text(verbatim: displayedText).font(.system(.body, design: .monospaced)).textSelection(.enabled) }
                if !complete, presentation != .markdown {
                    Text("\(offset) / \(content.utf8_bytes) bytes").font(.caption).foregroundStyle(.secondary)
                }
                if !complete {
                    Button { pageTask = Task { await loadNext() } } label: {
                        Label { Text("history.reader.next", tableName: "Chat") }
                            icon: { Image(systemName: "chevron.down") }
                    }
                        .disabled(loading)
                        .accessibilityIdentifier("journal-reader-next")
                }
                if let error {
                    Text(error).font(.caption).foregroundStyle(.secondary)
                        .accessibilityIdentifier("journal-reader-error")
                }
            }.padding(24)
        }
        .safeAreaInset(edge: .bottom) {
            HStack {
                Spacer()
                Button("Close") { dismiss() }
                    .keyboardShortcut(.cancelAction)
                    .accessibilityIdentifier("journal-reader-close")
            }
            .padding(12)
            .background(.bar)
        }
        .frame(minWidth: 600, minHeight: 400)
        .task { await loadNext() }
        .onDisappear { pageTask?.cancel(); pageTask = nil }
    }

    private func loadNext() async {
        guard !loading, !complete else { return }
        loading = true
        defer { loading = false }
        do {
            guard content.utf8_bytes != "0" else {
                displayedText = try presentation.display("", complete: true)
                complete = true
                error = nil
                return
            }
            let range = try await MacJournalTextRead.range(reference, partID: partID, content: content, offset: offset)
            try Task.checkCancellation()
            let next = text + range.text
            let finished = range.end_of_content
            let display = try presentation.display(next, complete: finished)
            let decodedArtifacts = finished && content.field == "tool_artifacts"
                ? try JSONDecoder().decode([MacCorePartArtifact].self, from: Data(display.utf8)) : nil
            text = next
            displayedText = display
            artifacts = decodedArtifacts
            offset = range.next_offset_bytes
            complete = finished
            error = nil
        } catch {
            if !Task.isCancelled { self.error = error.localizedDescription }
        }
    }
}

/// Explicit parent control; the child transcript stays read-only and Core owns every transition.
private struct MacOwnedTaskRecoveryView: View {
    let reference: MacJournalMessageReference
    let taskID: String
    @State private var inspection: MacUnknownEffectRecoveryInspection?
    @State private var pending: MacUnknownEffectRecoveryDecision?
    @State private var reason = ""
    @State private var status: String?
    @State private var busy = false
    @State private var confirming = false
    private var owner: AppleOwnedTaskRecoveryOwner {
        .init(parent_conversation_id: reference.cursor.identity.conversation_id,
              parent_run_id: reference.cursor.identity.run_id, task_id: taskID)
    }
    private func control() throws -> MacUnknownEffectRecoveryControl {
        let port = try MacApplicationPort.pooled(databaseURL: reference.databaseURL)
        switch try port.conversationSourceOwner(conversationID: owner.parent_conversation_id) {
        case .local: break
        case .remote: throw MacApplicationServiceError.rejected(String(localized: "task.recovery.source_host", table: "Chat"))
        case .unavailable: throw MacApplicationServiceError.invalidResponse
        }
        return try MacUnknownEffectRecoveryControl(client: MacApplicationServiceClient(databaseURL: reference.databaseURL))
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Button(String(localized: "Check execution status", table: "Chat")) { check() }
            if pending != nil {
                Text(String(localized: "A recovery decision is awaiting its receipt. Only that original decision can be recovered.", table: "Chat"))
                Button(String(localized: "Recover decision receipt", table: "Chat")) { resolve() }
            } else if let inspection {
                Text(String(localized: "These operations may already have taken effect. Checking status does not run them again.", table: "Chat"))
                TextField(String(localized: "Reason for this recovery decision", table: "Chat"), text: $reason, axis: .vertical)
                    .textFieldStyle(.roundedBorder).lineLimit(2...4)
                Button(String(localized: "Keep unknown and close as blocked", table: "Chat")) { confirming = true }
                    .disabled(inspection.targets.isEmpty || inspection.independentPendingEffects != 0
                              || reason.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                if inspection.independentPendingEffects != 0 {
                    Text(String(localized: "Other work is still pending. This task cannot be closed as blocked yet.", table: "Chat"))
                }
            }
            if let status { Text(status).font(.callout).foregroundStyle(.secondary) }
            if busy { ProgressView().controlSize(.small) }
        }.disabled(busy).accessibilityIdentifier("chat.task.recovery")
        .confirmationDialog(String(localized: "Keep unknown and close as blocked", table: "Chat"),
                            isPresented: $confirming, titleVisibility: .visible) {
            Button(String(localized: "Keep unknown and close as blocked", table: "Chat"), role: .destructive) { resolve() }
            Button(String(localized: "Cancel", table: "Chat"), role: .cancel) {}
        } message: {
            Text(String(localized: "Close this task as blocked without retrying. External execution may still be running; this does not undo or confirm the operation.", table: "Chat"))
        }
    }
    private func check() {
        busy = true
        Task { @MainActor in
            defer { busy = false }
            do {
                let controller = try control()
                inspection = try controller.inspectOwnedTask(owner)
                pending = try controller.pendingOwnedDecision(owner)
                status = inspection == nil && pending == nil ? String(localized: "task.recovery.none", table: "Chat") : nil
            } catch { status = error.localizedDescription }
        }
    }
    private func resolve() {
        busy = true
        Task { @MainActor in
            defer { busy = false }
            do {
                let controller = try control()
                let reply: MacUnknownEffectRecoveryReply?
                if let pending {
                    guard try controller.pendingOwnedDecision(owner) == pending else { throw MacApplicationServiceError.invalidResponse }
                    reply = try controller.recoverPending(runID: pending.runID, taskOwner: owner)
                } else {
                    guard let frozen = inspection, try controller.inspectOwnedTask(owner) == frozen else { throw MacApplicationServiceError.invalidResponse }
                    let decision = MacUnknownEffectRecoveryDecision(conversationID: frozen.conversationID,
                        runID: frozen.runID, invocationConfigDigest: frozen.invocationConfigDigest,
                        resolutionID: UUID().uuidString.lowercased(), targets: frozen.targets,
                        choice: .init(kind: .keepUnknownBlocked, reason: reason),
                        resolvedAtMs: Int64(Date().timeIntervalSince1970 * 1000))
                    reply = try controller.submitConfirmed(decision, assistantMessageID: frozen.assistantMessageID, taskOwner: owner)
                }
                guard reply?.outcome == .unknownPreservedBlocked else { throw MacApplicationServiceError.invalidResponse }
                inspection = nil; pending = nil
                status = String(localized: "The task is closed as blocked. Its earlier operations still have unknown results.", table: "Chat")
            } catch {
                status = error.localizedDescription
                pending = try? control().pendingOwnedDecision(owner)
            }
        }
    }
}
