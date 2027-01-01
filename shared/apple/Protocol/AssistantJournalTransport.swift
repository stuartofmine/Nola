// SPDX-License-Identifier: AGPL-3.0-only
// Current Apple wire contract. Core remains the authority for evidence acceptance.
import Foundation

nonisolated public protocol JournalJSONValue: Codable, Equatable, Sendable {
    var journalObject: [String: Self]? { get }; var journalArray: [Self]? { get }; var journalString: String? { get }
    var journalIsNull: Bool { get }; var journalBool: Bool? { get }; var journalDouble: Double? { get }; var journalInt64: Int64? { get }
}

nonisolated public extension JournalJSONValue {
    var journalBool: Bool? { (try? AppleJSONCodec.encoder.encode(self)).flatMap { try? AppleJSONCodec.decoder.decode(Bool.self, from: $0) } }
    var journalDouble: Double? { (try? AppleJSONCodec.encoder.encode(self)).flatMap { try? AppleJSONCodec.decoder.decode(Double.self, from: $0) } }
    var journalInt64: Int64? { (try? AppleJSONCodec.encoder.encode(self)).flatMap { try? AppleJSONCodec.decoder.decode(Int64.self, from: $0) } }
}

nonisolated public enum AppleCoreJSONValue: JournalJSONValue, Hashable {
    static let maximumNestingDepth = 64
    case object([String: AppleCoreJSONValue]), array([AppleCoreJSONValue]), string(String), number(Double)
    case signedInteger(Int64), unsignedInteger(UInt64), bool(Bool), null

    public var journalObject: [String: Self]? { if case .object(let v) = self { return v }; return nil }
    public var journalArray: [Self]? { if case .array(let v) = self { return v }; return nil }
    public var journalString: String? { if case .string(let v) = self { return v }; return nil }
    public var journalIsNull: Bool { self == .null }
    public var journalBool: Bool? { if case .bool(let v) = self { return v }; return nil }
    public var journalDouble: Double? {
        switch self {
        case .number(let v): return v.isFinite ? v : nil
        case .signedInteger(let v): return Double(v)
        case .unsignedInteger(let v): return Double(v)
        default: return nil
        }
    }
    public var journalInt64: Int64? {
        switch self {
        case .signedInteger(let v): return v
        case .unsignedInteger(let v): return Int64(exactly: v)
        case .number(let v): return v.isFinite && v.truncatingRemainder(dividingBy: 1) == 0 ? Int64(exactly: v) : nil
        default: return nil
        }
    }
    public var objectFields: [String: Self]? { journalObject }
    public var stringScalar: String? { journalString }

    nonisolated enum FoundationValueError: Error { case unsupportedType(String), nonFiniteNumber, excessiveNestingDepth(maximum: Int) }
    init(foundationValue value: Any) throws { self = try Self.convertFoundationValue(value, depth: 0) }

    func foundationValue(depth: Int = 0) throws -> Any {
        guard depth <= Self.maximumNestingDepth else { throw FoundationValueError.excessiveNestingDepth(maximum: Self.maximumNestingDepth) }
        switch self {
        case .object(let f): return try f.mapValues { try $0.foundationValue(depth: depth + 1) }
        case .array(let items): return try items.map { try $0.foundationValue(depth: depth + 1) }
        case .string(let v): return v
        case .bool(let v): return v
        case .number(let v): guard v.isFinite else { throw FoundationValueError.nonFiniteNumber }; return v
        case .signedInteger(let v): return v
        case .unsignedInteger(let v): return v
        case .null: return NSNull()
        }
    }

    private static func convertFoundationValue(_ value: Any, depth: Int) throws -> Self {
        guard depth <= maximumNestingDepth else { throw FoundationValueError.excessiveNestingDepth(maximum: maximumNestingDepth) }
        switch value {
        case is NSNull: return .null
        case let v as String: return .string(v)
        case let v as NSNumber:
            if CFGetTypeID(v) == CFBooleanGetTypeID() { return .bool(v.boolValue) }
            if let i = Int64(v.stringValue) { return Self.integer(i) }
            if let u = UInt64(v.stringValue) { return Self.integer(u) }
            guard v.doubleValue.isFinite else { throw FoundationValueError.nonFiniteNumber }
            return .number(v.doubleValue)
        case let v as Bool: return .bool(v)
        case let v as [Any]: return .array(try v.map { try convertFoundationValue($0, depth: depth + 1) })
        case let v as [String: Any]: return .object(try v.mapValues { try convertFoundationValue($0, depth: depth + 1) })
        default: throw FoundationValueError.unsupportedType(String(reflecting: type(of: value)))
        }
    }

    var displayString: String {
        if case let .string(v) = self { return v }
        return (try? AppleJSONCodec.sortedKeysEncoder.encode(self)).flatMap { String(data: $0, encoding: .utf8) } ?? ""
    }

    private static func integer(_ value: Int64) -> Self { (-9_007_199_254_740_991...9_007_199_254_740_991).contains(value) ? .number(Double(value)) : .signedInteger(value) }
    private static func integer(_ value: UInt64) -> Self { value <= UInt64(Int64.max) ? integer(Int64(value)) : .unsignedInteger(value) }

    public init(from decoder: Decoder) throws {
        guard decoder.codingPath.count <= Self.maximumNestingDepth else {
            throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Dynamic JSON exceeds the maximum nesting depth of \(Self.maximumNestingDepth)."))
        }
        let c = try decoder.singleValueContainer()
        if c.decodeNil() { self = .null }
        else if let v = try? c.decode(Bool.self) { self = .bool(v) }
        else if let v = try? c.decode(Int64.self) { self = Self.integer(v) }
        else if let v = try? c.decode(UInt64.self) { self = Self.integer(v) }
        else if let v = try? c.decode(Double.self) { self = .number(v) }
        else if let v = try? c.decode(String.self) { self = .string(v) }
        else if let v = try? c.decode([String: Self].self) { self = .object(v) }
        else { self = .array(try c.decode([Self].self)) }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.singleValueContainer()
        switch self {
        case .object(let v): try c.encode(v); case .array(let v): try c.encode(v); case .string(let v): try c.encode(v)
        case .number(let v): try c.encode(v); case .signedInteger(let v): try c.encode(v); case .unsignedInteger(let v): try c.encode(v)
        case .bool(let v): try c.encode(v); case .null: try c.encodeNil()
        }
    }
}

nonisolated struct AppleAssistantJournalIdentity: Codable, Hashable, Sendable { let source_store_epoch, conversation_id, run_id, assistant_message_id: String }
nonisolated struct AppleAssistantJournalCursor: Codable, Hashable, Sendable {
    let identity: AppleAssistantJournalIdentity; let sequence, record_digest: String
    func advances(_ previous: Self?, conversationID: String, observedRunID: String) -> Bool {
        guard identity.conversation_id == conversationID, identity.run_id == observedRunID, let seq = UInt64(sequence) else { return false }
        guard let previous, previous.identity == identity else { return true }
        return UInt64(previous.sequence).map { seq > $0 } ?? false
    }
}
nonisolated struct AppleAssistantJournalNotification: Decodable, Sendable { let session_id, source_host_id: String; let through: AppleAssistantJournalCursor }
nonisolated struct AppleRunMessageAdmissionCursor: Codable, Equatable, Sendable { let identity: AppleAssistantJournalIdentity; let sequence, record_digest: String }
nonisolated struct AppleRunMessageAdmissionPage<JSON: JournalJSONValue>: Codable, Sendable { let after, through, next: AppleRunMessageAdmissionCursor; let complete: Bool; let records: [JSON] }

nonisolated public struct AppleRunResult<JSON: JournalJSONValue>: Codable, Equatable, Sendable {
    struct Input: Codable, Equatable, Sendable { let watermark, applications_digest: String }
    struct Value: Codable, Equatable, Sendable {
        enum Kind: String, Codable, Sendable { case answered, incomplete, blocked, cancelled, failed, actionCompleted = "action_completed", delegationAccepted = "delegation_accepted" }
        let kind: Kind; let payload: JSON
        private enum CodingKeys: String, CodingKey { case kind }
        init(from decoder: Decoder) throws { kind = try decoder.container(keyedBy: CodingKeys.self).decode(Kind.self, forKey: .kind); payload = try JSON(from: decoder) }
        func encode(to encoder: Encoder) throws { try payload.encode(to: encoder) }

        var hasRequiredEvidenceFields: Bool {
            guard let fields = payload.journalObject else { return false }
            func validScalar(_ s: String) -> Bool { !s.isEmpty && s == s.trimmingCharacters(in: .whitespacesAndNewlines) && s.rangeOfCharacter(from: .controlCharacters) == nil }
            func text(_ k: String) -> Bool { fields[k]?.journalString.map(validScalar) ?? false }
            func refs(_ k: String, nonempty: Bool = false) -> Bool {
                guard let vals = fields[k]?.journalArray, !nonempty || !vals.isEmpty else { return false }
                var seen = Set<String>()
                return vals.allSatisfy { guard let v = $0.journalString, validScalar(v) else { return false }; return seen.insert(v).inserted }
            }
            func reason() -> Bool {
                guard let v = fields["reason"]?.journalObject, let code = v["code"]?.journalString,
                      code.range(of: "^[a-z0-9_.]+$", options: .regularExpression) != nil else { return false }
                return v["detail"]?.journalIsNull == true || v["detail"]?.journalString != nil
            }
            func effects() -> Bool {
                guard refs("observed_effect_refs"), refs("unknown_effect_refs"),
                      let obs = fields["observed_effect_refs"]?.journalArray, let unk = fields["unknown_effect_refs"]?.journalArray else { return false }
                return !unk.contains { obs.contains($0) }
            }
            switch kind {
            case .answered: return refs("answer_part_refs", nonempty: true)
            case .actionCompleted: return refs("requirement_acceptance_refs", nonempty: true)
            case .delegationAccepted: return text("task_id") && text("parent_call_id")
            case .incomplete: return reason() && refs("remaining_requirement_refs") && refs("obligation_refs") && (refs("remaining_requirement_refs", nonempty: true) || refs("obligation_refs", nonempty: true))
            case .blocked:
                guard let cond = fields["resolution_condition"]?.journalString else { return false }
                return reason() && refs("blocking_fact_refs", nonempty: true) && !cond.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            case .cancelled: return text("cancellation_id") && effects()
            case .failed: return text("error_ref") && effects()
            }
        }
    }

    let result_id, run_id, conversation_id, originating_submission_id: String; let input: Input
    let decided_at_revision, decision_event_cursor, requirement_revision, evidence_frontier: String; let value: Value
    private enum CodingKeys: String, CodingKey {
        case result_id, run_id, conversation_id, originating_submission_id, input, decided_at_revision, decision_event_cursor, requirement_revision, evidence_frontier, value
    }

    public init(from decoder: Decoder) throws {
        let f = try decoder.container(keyedBy: CodingKeys.self)
        result_id = try f.decode(String.self, forKey: .result_id); run_id = try f.decode(String.self, forKey: .run_id)
        conversation_id = try f.decode(String.self, forKey: .conversation_id); originating_submission_id = try f.decode(String.self, forKey: .originating_submission_id)
        input = try f.decode(Input.self, forKey: .input); decided_at_revision = try f.decode(String.self, forKey: .decided_at_revision)
        decision_event_cursor = try f.decode(String.self, forKey: .decision_event_cursor); requirement_revision = try f.decode(String.self, forKey: .requirement_revision)
        evidence_frontier = try f.decode(String.self, forKey: .evidence_frontier); value = try f.decode(Value.self, forKey: .value)
        let ids = [result_id, run_id, conversation_id, originating_submission_id]
        let counters = [input.watermark, decided_at_revision, decision_event_cursor, requirement_revision, evidence_frontier]
        guard ids.allSatisfy({ !$0.isEmpty && $0 == $0.trimmingCharacters(in: .whitespacesAndNewlines) && $0.rangeOfCharacter(from: .controlCharacters) == nil }),
              counters.allSatisfy({ raw in Int64(raw).map { $0 >= 0 && String($0) == raw } ?? false }),
              input.applications_digest.range(of: "^[0-9a-f]{64}$", options: .regularExpression) != nil,
              (input.watermark == "0") == (input.applications_digest == "e0aeaeba0c6a61c02edcc186902f9b41dd82835d01b780eb0e479cc513ea66dd"),
              value.hasRequiredEvidenceFields else {
            throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Run result has invalid identities, durable counters, or evidence fields"))
        }
    }
}

nonisolated struct AppleAssistantRunTerminalSeal<JSON: JournalJSONValue>: Codable, Equatable, Sendable {
    let protocol_version: UInt16; let admission: AppleRunMessageAdmissionCursor; let identity: AppleAssistantJournalIdentity
    let core_session_id, transition_id, checkpoint_revision, core_revision, event_cursor: String
    let result: AppleRunResult<JSON>; let result_digest: String; let completed_at_ms: Int64
    let entry_count, heads_count, child_receipt_count, manifest_digest, seal_digest: String
}

/// Transport-only additions never participate in a seal's digest or get
/// written back to the journal. Older peers return the bare seal.
nonisolated struct AppleAssistantRunTerminalRead<JSON: JournalJSONValue, Usage: Decodable & Sendable>: Decodable, Sendable {
    struct Page: Decodable, Sendable {
        let manifest: AppleAssistantRunTerminalManifestPage<JSON>
        let context_usage: Usage?
    }
    let seal: AppleAssistantRunTerminalSeal<JSON>
    let page: Page?

    private enum CodingKeys: String, CodingKey { case terminal_page }

    init(from decoder: Decoder) throws {
        seal = try AppleAssistantRunTerminalSeal(from: decoder)
        let container = try decoder.container(keyedBy: CodingKeys.self)
        page = try container.decodeIfPresent(Page.self, forKey: .terminal_page)
        if let page {
            guard page.manifest.seal == seal, page.manifest.after_entry == "0" else {
                throw AppleAssistantJournalCatchUpError.invalidPage
            }
        }
    }
}

nonisolated enum AppleAssistantRunTerminalManifestEntry: Codable, Sendable {
    case assistant(through: AppleAssistantJournalCursor, ordinal: Int64, createdAtMs: Int64, state: String, completedAtMs: Int64)
    case childReceipt(taskID: String, receiptID: String, parentTurnID: String, childSessionID: String?, childRunID: String?,
                      inputWatermark: Int64?, completionWatermark: Int64?, status: String, receiptDigest: String, resultDigest: String)

    private enum CodingKeys: String, CodingKey {
        case kind, through, ordinal, created_at_ms, state, completed_at_ms, task_id, receipt_id, parent_turn_id
        case child_session_id, child_run_id, input_watermark, completion_watermark, status, receipt_digest, result_digest
    }

    init(from decoder: Decoder) throws {
        let v = try decoder.container(keyedBy: CodingKeys.self)
        switch try v.decode(String.self, forKey: .kind) {
        case "assistant":
            self = .assistant(through: try v.decode(AppleAssistantJournalCursor.self, forKey: .through), ordinal: try v.decode(Int64.self, forKey: .ordinal),
                              createdAtMs: try v.decode(Int64.self, forKey: .created_at_ms), state: try v.decode(String.self, forKey: .state), completedAtMs: try v.decode(Int64.self, forKey: .completed_at_ms))
        case "child_receipt":
            self = .childReceipt(taskID: try v.decode(String.self, forKey: .task_id), receiptID: try v.decode(String.self, forKey: .receipt_id), parentTurnID: try v.decode(String.self, forKey: .parent_turn_id),
                                 childSessionID: try v.decodeIfPresent(String.self, forKey: .child_session_id), childRunID: try v.decodeIfPresent(String.self, forKey: .child_run_id),
                                 inputWatermark: try v.decodeIfPresent(Int64.self, forKey: .input_watermark), completionWatermark: try v.decodeIfPresent(Int64.self, forKey: .completion_watermark),
                                 status: try v.decode(String.self, forKey: .status), receiptDigest: try v.decode(String.self, forKey: .receipt_digest), resultDigest: try v.decode(String.self, forKey: .result_digest))
        default: throw DecodingError.dataCorruptedError(forKey: .kind, in: v, debugDescription: "Unknown terminal manifest entry")
        }
    }

    func encode(to encoder: Encoder) throws {
        var v = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .assistant(let t, let o, let c, let s, let comp):
            try v.encode("assistant", forKey: .kind); try v.encode(t, forKey: .through); try v.encode(o, forKey: .ordinal)
            try v.encode(c, forKey: .created_at_ms); try v.encode(s, forKey: .state); try v.encode(comp, forKey: .completed_at_ms)
        case .childReceipt(let tid, let rid, let ptid, let csid, let crid, let iw, let cw, let st, let rd, let resd):
            try v.encode("child_receipt", forKey: .kind); try v.encode(tid, forKey: .task_id); try v.encode(rid, forKey: .receipt_id)
            try v.encode(ptid, forKey: .parent_turn_id); try v.encode(csid, forKey: .child_session_id); try v.encode(crid, forKey: .child_run_id)
            try v.encode(iw, forKey: .input_watermark); try v.encode(cw, forKey: .completion_watermark)
            try v.encode(st, forKey: .status); try v.encode(rd, forKey: .receipt_digest); try v.encode(resd, forKey: .result_digest)
        }
    }
}

nonisolated struct AppleAssistantRunTerminalManifestPage<JSON: JournalJSONValue>: Codable, Sendable { let seal: AppleAssistantRunTerminalSeal<JSON>; let after_entry, next_entry: String; let complete: Bool; let entries: [AppleAssistantRunTerminalManifestEntry] }
nonisolated struct AppleAssistantRunTerminalReception<JSON: JournalJSONValue>: Decodable, Sendable { let seal: AppleAssistantRunTerminalSeal<JSON>; let next_entry: String; let manifest_complete, committed: Bool }
nonisolated struct AppleAssistantJournalRecord<JSON: JournalJSONValue>: Codable, Sendable {
    struct Header: Codable, Sendable { let protocol_version: UInt16; let identity: AppleAssistantJournalIdentity; let sequence, previous_record_digest, operation_id, source_commit_revision, operation_batch_digest, record_digest: String }
    let header: Header; let batch: JSON
    var inline_chunks: [AppleAssistantJournalChunk]? = nil
    var cursor: AppleAssistantJournalCursor { .init(identity: header.identity, sequence: header.sequence, record_digest: header.record_digest) }
}
nonisolated struct AppleAssistantJournalContentReference: Codable, Hashable, Sendable { let field, content_generation, utf8_bytes, chunk_count, content_root: String }
nonisolated struct AppleAssistantJournalContentNeed: Decodable, Equatable, Sendable { let part_id: String; let content, expected_prefix: AppleAssistantJournalContentReference }
nonisolated struct AppleAssistantJournalChunk: Codable, Sendable { let digest, utf8_bytes, data_base64: String }
nonisolated struct AppleAssistantJournalSnapshot: Codable, Sendable { let snapshot_id: String; let at: AppleAssistantJournalCursor }
nonisolated struct AppleAssistantJournalReceipt: Decodable, Sendable { let applied: Bool; let cursor: AppleAssistantJournalCursor }
nonisolated struct AppleAssistantJournalReceptionState: Decodable, Sendable { let after: AppleAssistantJournalCursor; let complete: Bool }

nonisolated enum AppleAssistantJournalCatchUpError: LocalizedError {
    case snapshotRequired, invalidPage
    var errorDescription: String? { switch self { case .snapshotRequired: String(localized: "a2ui.history.unavailable"); case .invalidPage: String(localized: "autogen.NolaError.ad08ccdc") } }
}

nonisolated enum AppleLiveJournalCatchUp {
    static func receive(_ hint: AppleAssistantJournalCursor, isolation: isolated (any Actor)? = #isolation,
                        synchronize: (AppleAssistantJournalCursor) async throws -> AppleAssistantJournalCursor,
                        heads: (String?) async throws -> [AppleAssistantJournalCursor]) async throws -> AppleAssistantJournalCursor? {
        do { return try await synchronize(hint) }
        catch AppleAssistantJournalCatchUpError.snapshotRequired {
            var after: String?
            for _ in 0..<64 {
                try Task.checkCancellation(); let page = try await heads(after)
                guard page.count <= 64 else { throw AppleAssistantJournalCatchUpError.invalidPage }
                for head in page {
                    let id = head.identity.assistant_message_id
                    guard head.identity.conversation_id == hint.identity.conversation_id, head.identity.run_id == hint.identity.run_id, !id.isEmpty,
                          after.map({ $0.utf8.lexicographicallyPrecedes(id.utf8) }) ?? true else { throw AppleAssistantJournalCatchUpError.invalidPage }
                    after = id; guard id == hint.identity.assistant_message_id else { continue }
                    guard head.identity == hint.identity, let latest = UInt64(head.sequence), let old = UInt64(hint.sequence), latest > old else { throw AppleAssistantJournalCatchUpError.invalidPage }
                    do { return try await synchronize(head) } catch AppleAssistantJournalCatchUpError.snapshotRequired { return nil }
                }
                if page.count < 64 { break }
            }
            throw AppleAssistantJournalCatchUpError.invalidPage
        }
    }
}

nonisolated enum AppleAssistantJournalPage<JSON: JournalJSONValue>: Decodable, Sendable {
    struct Records: Decodable, Sendable {
        let after, through, next: AppleAssistantJournalCursor
        let supersedes: AppleAssistantJournalCursor?
        let records: [AppleAssistantJournalRecord<JSON>]
        let complete: Bool
    }
    case records(Records), snapshotRequired
    private enum CodingKeys: String, CodingKey { case status }

    init(from decoder: Decoder) throws {
        let v = try decoder.container(keyedBy: CodingKeys.self)
        switch try v.decode(String.self, forKey: .status) {
        case "records": self = .records(try Records(from: decoder))
        case "snapshot_required": self = .snapshotRequired
        default: throw DecodingError.dataCorruptedError(forKey: .status, in: v, debugDescription: "Unknown journal page status")
        }
    }

    func validatedRecords(after: AppleAssistantJournalCursor, through requested: AppleAssistantJournalCursor,
                          live: Bool = false) throws -> [AppleAssistantJournalRecord<JSON>] {
        guard case .records(let page) = self else { throw AppleAssistantJournalCatchUpError.snapshotRequired }
        let through = page.through
        guard page.after == after, through.identity == requested.identity, after.identity == through.identity,
              page.records.count <= 32, let limit = UInt64(through.sequence),
              var previous = UInt64(after.sequence) else { throw AppleAssistantJournalCatchUpError.invalidPage }
        if through != requested || page.supersedes != nil {
            guard live, page.supersedes == requested, let old = UInt64(requested.sequence),
                  previous < old, old < limit, page.complete, page.next == through,
                  page.records.last?.cursor == through else { throw AppleAssistantJournalCatchUpError.invalidPage }
        }
        for record in page.records {
            guard record.header.identity == through.identity, let seq = UInt64(record.header.sequence), seq > previous, seq <= limit else { throw AppleAssistantJournalCatchUpError.invalidPage }
            previous = seq
        }
        if page.next == through && page.complete && page.records.last?.cursor != through {
            if page.records.count == 32 && previous < limit { return page.records }
            if previous < limit { throw AppleAssistantJournalCatchUpError.snapshotRequired }
        }
        guard !page.records.isEmpty, page.next == page.records.last?.cursor, page.complete == (page.next == through) else { throw AppleAssistantJournalCatchUpError.invalidPage }
        return page.records
    }
}

nonisolated enum AppleAssistantJournalReadRequest<JSON: JournalJSONValue>: Encodable, Sendable {
    case admissionHead(conversationID: String, runID: String), contextUsage(AppleAssistantJournalIdentity)
    case admissions(after: AppleRunMessageAdmissionCursor, through: AppleRunMessageAdmissionCursor), terminalSeal(conversationID: String, runID: String, includePage: Bool = false)
    case terminalManifest(AppleAssistantRunTerminalSeal<JSON>, afterEntry: String), heads(conversationID: String, runID: String, afterMessageID: String?)
    case records(after: AppleAssistantJournalCursor, through: AppleAssistantJournalCursor, live: Bool = false), open(AppleAssistantJournalCursor)
    case chunk(AppleAssistantJournalSnapshot, AppleAssistantJournalContentNeed), parts(AppleAssistantJournalSnapshot, after: String?)
    case range(AppleAssistantJournalSnapshot, partID: String, content: AppleAssistantJournalContentReference, offset: String), release(AppleAssistantJournalSnapshot)

    private enum CodingKeys: String, CodingKey {
        case operation, at, snapshot, part_id, content, chunk_index, after, through, max_records, max_encoded_bytes, include_inline_chunks, include_terminal_page, live
        case conversation_id, run_id, after_message_id, limit, seal, after_entry, identity, after_part_id, offset_bytes, limit_bytes
    }

    func encode(to encoder: Encoder) throws {
        var v = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .contextUsage(let i): try v.encode("context_usage", forKey: .operation); try v.encode(i, forKey: .identity)
        case .admissionHead(let c, let r): try v.encode("admission_head", forKey: .operation); try v.encode(c, forKey: .conversation_id); try v.encode(r, forKey: .run_id)
        case .admissions(let a, let t): try v.encode("admissions", forKey: .operation); try v.encode(a, forKey: .after); try v.encode(t, forKey: .through); try v.encode(64, forKey: .max_records); try v.encode(256 * 1024, forKey: .max_encoded_bytes)
        case .terminalSeal(let c, let r, let includePage):
            try v.encode("terminal_seal", forKey: .operation)
            try v.encode(c, forKey: .conversation_id)
            try v.encode(r, forKey: .run_id)
            if includePage { try v.encode(true, forKey: .include_terminal_page) }
        case .terminalManifest(let s, let a): try v.encode("terminal_manifest", forKey: .operation); try v.encode(s, forKey: .seal); try v.encode(a, forKey: .after_entry); try v.encode(64, forKey: .max_records); try v.encode(128 * 1024, forKey: .max_encoded_bytes)
        case .heads(let c, let r, let a): try v.encode("heads", forKey: .operation); try v.encode(c, forKey: .conversation_id); try v.encode(r, forKey: .run_id); try v.encodeIfPresent(a, forKey: .after_message_id); try v.encode(64, forKey: .limit)
        case .records(let a, let t, let live):
            try v.encode("read", forKey: .operation)
            if live { try v.encode(true, forKey: .live) }
            try v.encode(a, forKey: .after)
            try v.encode(t, forKey: .through)
            try v.encode(32, forKey: .max_records)
            try v.encode(256 * 1024, forKey: .max_encoded_bytes)
            try v.encode(true, forKey: .include_inline_chunks)
        case .open(let c): try v.encode("open_snapshot", forKey: .operation); try v.encode(c, forKey: .at)
        case .parts(let s, let a): try v.encode("parts", forKey: .operation); try v.encode(s, forKey: .snapshot); try v.encodeIfPresent(a, forKey: .after_part_id); try v.encode(64, forKey: .max_records); try v.encode(262144, forKey: .max_encoded_bytes)
        case .range(let s, let p, let c, let o): try v.encode("range", forKey: .operation); try v.encode(s, forKey: .snapshot); try v.encode(p, forKey: .part_id); try v.encode(c, forKey: .content); try v.encode(o, forKey: .offset_bytes); try v.encode(32768, forKey: .limit_bytes)
        case .chunk(let s, let n): try v.encode("record_chunk", forKey: .operation); try v.encode(s, forKey: .snapshot); try v.encode(n.part_id, forKey: .part_id); try v.encode(n.content, forKey: .content); try v.encode(n.expected_prefix.chunk_count, forKey: .chunk_index)
        case .release(let s): try v.encode("release_snapshot", forKey: .operation); try v.encode(s, forKey: .snapshot)
        }
    }
}
