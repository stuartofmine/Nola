// SPDX-License-Identifier: Apache-2.0
// Device-local composer storage. Canonical messages and Run ledgers remain in Core.
import Foundation
import CryptoKit
import Darwin

// MARK: - Shared Draft Storage Primitives

nonisolated enum AppleDraftStorage {
    static let queue = DispatchQueue(label: "nola.conversation-drafts", qos: .utility)

    static func sha256Hex(_ data: Data) -> String {
        SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
    }

    static func sha256Hex(_ string: String) -> String {
        sha256Hex(Data(string.utf8))
    }

    /// Cross-process exclusive `flock` over a directory's `.lock` file.
    static func withDirectoryLock<T>(
        at directory: URL,
        enforceDirectoryPermissions: Bool = false,
        excludeFromBackup: Bool = false,
        lockError: @autoclosure () -> Error,
        _ body: () throws -> T
    ) throws -> T {
        try FileManager.default.createDirectory(
            at: directory,
            withIntermediateDirectories: true,
            attributes: [.posixPermissions: 0o700]
        )
        if enforceDirectoryPermissions {
            try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: directory.path)
        }
        if excludeFromBackup {
            var localDirectory = directory
            var values = URLResourceValues()
            values.isExcludedFromBackup = true
            try localDirectory.setResourceValues(values)
        }
        let descriptor = Darwin.open(
            directory.appendingPathComponent(".lock").path,
            O_CREAT | O_RDWR | O_NOFOLLOW,
            0o600
        )
        guard descriptor >= 0 else { throw lockError() }
        defer { Darwin.close(descriptor) }
        guard flock(descriptor, LOCK_EX) == 0 else { throw lockError() }
        defer { flock(descriptor, LOCK_UN) }
        return try body()
    }
}

/// Coalesces queued keystroke writes per key that have not started yet, while
/// allowing barrier operations (load/delete/submission) to fence pending entries
/// so newer saves never merge backwards across a barrier.
nonisolated final class AppleDraftSaveCoalescer<Key: Hashable, Value, Completion>: @unchecked Sendable {
    final class Batch: @unchecked Sendable {
        var value: Value
        var completions: [Completion]
        init(_ value: Value, _ completion: Completion) {
            self.value = value
            self.completions = [completion]
        }
    }

    private let lock = NSLock()
    private var pending: [Key: Batch] = [:]

    /// Enqueues a save. Returns a `Batch` only when a new serial-queue task should be scheduled;
    /// returns `nil` when coalesced into an already-queued batch.
    func enqueue(key: Key, value: Value, completion: Completion, schedule: (Batch) -> Void) {
        lock.lock()
        if let existing = pending[key] {
            existing.value = value
            existing.completions.append(completion)
            lock.unlock()
            return
        }
        let batch = Batch(value, completion)
        pending[key] = batch
        schedule(batch)
        lock.unlock()
    }

    func take(key: Key, batch: Batch) -> (value: Value, completions: [Completion]) {
        lock.lock()
        if pending[key] === batch {
            pending.removeValue(forKey: key)
        }
        let result = (batch.value, batch.completions)
        lock.unlock()
        return result
    }

    func fence(key: Key, then body: () -> Void = {}) {
        lock.lock()
        pending.removeValue(forKey: key)
        body()
        lock.unlock()
    }

    func fenceAll() {
        lock.lock()
        pending.removeAll()
        lock.unlock()
    }
}

// MARK: - macOS Draft Repository

#if os(macOS)
nonisolated struct MacConversationDraftRecord: Codable, Sendable {
    struct Attachment: Codable, Sendable {
        let url: URL
        let text: String
        let method: String
        let byteCount: Int64
        let ready: Bool
    }
    let conversationID: String
    let text: String
    let attachments: [Attachment]
    var browserSnapshot: MacConversationBrowserSnapshot? = nil
    var mentions: [AppleDraftMention]?

    func validate() throws {
        guard mentions?.isEmpty != false || AppleDraftMention.segments(mentions ?? [], in: text) != nil else {
            throw MacApplicationPortError.invalidResponse
        }
        guard !conversationID.isEmpty, text.utf8.count <= 4_000_000, attachments.count <= 100,
              attachments.reduce(text.utf8.count, { $0 + $1.text.utf8.count })
                + (try JSONEncoder().encode(browserSnapshot).count) <= 8_000_000,
              attachments.allSatisfy({ $0.url.isFileURL && $0.text.utf8.count <= 4_000_000 && $0.byteCount >= 0 }) else {
            throw MacApplicationPortError.invalidResponse
        }
    }
}

/// A serial queue preserves edit/delete order without writing on the main actor.
/// Files are local-only: never write drafts through sync-enabled product settings.
nonisolated final class MacConversationDraftRepository: @unchecked Sendable {
    private let directory: URL
    private let store: MacApplicationPort
    private var queue: DispatchQueue { AppleDraftStorage.queue }

    private struct Envelope: Codable {
        let conversationID: String
        let revision: Int64
        let deleted: Bool
        let draft: MacConversationDraftRecord?
    }

    private let coalescer = AppleDraftSaveCoalescer<String, MacConversationDraftRecord, @Sendable (Bool) -> Void>()
    // Accessed exclusively on queue; a second window cannot silently overwrite
    // an edit based on an older snapshot.
    private var revisions: [String: Int64] = [:]

    init(store: MacApplicationPort) {
        self.store = store
        self.directory = store.databaseURL.standardizedFileURL.resolvingSymlinksInPath().appendingPathExtension("drafts")
    }

    private func file(_ id: String) -> URL {
        directory.appendingPathComponent(AppleDraftStorage.sha256Hex(id) + ".json")
    }

    private func locked<T>(_ body: () throws -> T) throws -> T {
        try AppleDraftStorage.withDirectoryLock(
            at: directory,
            enforceDirectoryPermissions: true,
            excludeFromBackup: true,
            lockError: MacApplicationPortError.invalidResponse,
            body
        )
    }

    private func read(_ id: String) throws -> Envelope? {
        let url = file(id)
        guard FileManager.default.fileExists(atPath: url.path) else { return nil }
        let value = try JSONDecoder().decode(Envelope.self, from: Data(contentsOf: url))
        guard value.conversationID == id, value.revision > 0,
              value.deleted ? value.draft == nil : value.draft?.conversationID == id else {
            throw MacApplicationPortError.invalidResponse
        }
        try value.draft?.validate()
        return value
    }

    private func write(_ value: Envelope) throws {
        let url = file(value.conversationID)
        try JSONEncoder().encode(value).write(to: url, options: .atomic)
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: url.path)
    }

    private func mirrorMarker(_ id: String, revision: Int64) -> URL {
        file(id).appendingPathExtension("\(revision).pending")
    }

    private func syncDraftOutsideLock(_ value: Envelope) throws {
        guard let draft = value.draft else { return }
        _ = try store.patchConversationControlState(
            conversationID: value.conversationID,
            patch: AppleConversationControlPatch(draftText: draft.text)
        )
        let marker = mirrorMarker(value.conversationID, revision: value.revision)
        try locked {
            if FileManager.default.fileExists(atPath: marker.path) {
                try FileManager.default.removeItem(at: marker)
            }
        }
    }

    func load(_ id: String) async throws -> (draft: MacConversationDraftRecord?, mirrorFailed: Bool) {
        try await withCheckedThrowingContinuation { continuation in
            coalescer.fence(key: id) {
                queue.async { [self] in
                    do {
                        enum LocalReadResult {
                            case missing
                            case present(Envelope, needsMirrorSync: Bool)
                        }
                        let localResult: LocalReadResult = try locked {
                            guard let value = try read(id) else {
                                revisions[id] = nil
                                return .missing
                            }
                            guard !value.deleted else { throw MacApplicationPortError.invalidResponse }
                            revisions[id] = value.revision
                            let marker = mirrorMarker(value.conversationID, revision: value.revision)
                            let needsSync = value.draft != nil && FileManager.default.fileExists(atPath: marker.path)
                            return .present(value, needsMirrorSync: needsSync)
                        }
                        switch localResult {
                        case .missing:
                            let snap = try store.conversationRuntimeSnapshot(conversationID: id)
                            if !snap.control.draftText.isEmpty {
                                continuation.resume(returning: (MacConversationDraftRecord(
                                    conversationID: id,
                                    text: snap.control.draftText,
                                    attachments: []
                                ), false))
                            } else {
                                continuation.resume(returning: (nil, false))
                            }
                        case .present(let value, let needsMirrorSync):
                            if needsMirrorSync {
                                do {
                                    try syncDraftOutsideLock(value)
                                    continuation.resume(returning: (value.draft, false))
                                } catch {
                                    continuation.resume(returning: (value.draft, true))
                                }
                            } else {
                                continuation.resume(returning: (value.draft, false))
                            }
                        }
                    } catch { continuation.resume(throwing: error) }
                }
            }
        }
    }

    func save(_ record: MacConversationDraftRecord, completion: @escaping @Sendable (Bool) -> Void) {
        coalescer.enqueue(key: record.conversationID, value: record, completion: completion) { batch in
            queue.async { [self, batch] in
                let (snapshot, completions) = coalescer.take(key: record.conversationID, batch: batch)
                let succeeded: Bool
                do {
                    try snapshot.validate()
                    let (savedEnvelope, needsMirrorSync): (Envelope, Bool) = try locked {
                        let old = try read(snapshot.conversationID)
                        guard old?.deleted != true, old?.revision == revisions[snapshot.conversationID],
                              (old?.revision ?? 0) < Int64.max else { throw MacApplicationPortError.invalidResponse }
                        let revision = (old?.revision ?? 0) + 1
                        let value = Envelope(conversationID: snapshot.conversationID, revision: revision, deleted: false, draft: snapshot)
                        let marker = mirrorMarker(snapshot.conversationID, revision: revision)
                        let previousMarker = mirrorMarker(snapshot.conversationID, revision: revision - 1)
                        let shouldMirror = old?.draft?.text != snapshot.text || FileManager.default.fileExists(atPath: previousMarker.path)
                        if shouldMirror {
                            try Data().write(to: marker, options: .atomic)
                        }
                        try write(value)
                        revisions[snapshot.conversationID] = revision
                        if FileManager.default.fileExists(atPath: previousMarker.path) {
                            try FileManager.default.removeItem(at: previousMarker)
                        }
                        return (value, shouldMirror)
                    }
                    if needsMirrorSync {
                        try syncDraftOutsideLock(savedEnvelope)
                    }
                    succeeded = true
                } catch { succeeded = false }
                completions.forEach { $0(succeeded) }
            }
        }
    }

    func delete(_ id: String, completion: @escaping @Sendable (Bool) -> Void) {
        coalescer.fence(key: id) {
            queue.async { [self] in
                do {
                    // Retain only a tombstone. CAS then prevents an older window
                    // (including one that never had a draft) from resurrecting it.
                    try locked {
                        let revision = try read(id)?.revision ?? 0
                        guard revision < Int64.max else { throw MacApplicationPortError.invalidResponse }
                        try write(Envelope(conversationID: id, revision: revision + 1, deleted: true, draft: nil))
                        let marker = mirrorMarker(id, revision: revision)
                        if FileManager.default.fileExists(atPath: marker.path) { try FileManager.default.removeItem(at: marker) }
                    }
                    revisions[id] = nil
                    _ = try? store.patchConversationControlState(
                        conversationID: id,
                        patch: AppleConversationControlPatch(draftText: "")
                    )
                    completion(true)
                } catch { completion(false) }
            }
        }
    }
}
#endif

// MARK: - iOS Draft Repository

#if os(iOS)
nonisolated struct ConversationDraftSubmissionTicket: Codable, Equatable, Sendable {
    let sourceOwner: ConversationComposerDraftStore.Owner
    let conversationID: UUID
    let userMessageID: UUID
    let configurationRevision: Int64?
    let draftRevision: Int64
    let text: String
    let attachments: [ChatAttachmentDraft]
    let configuration: ConversationComposerDraftStore.ModelConfiguration?
    var mentions: [AppleDraftMention]? = nil
}

nonisolated protocol ConversationDraftRepository: Sendable {
    var identity: UUID { get }
    func pendingOwner() throws -> UUID
    func newPendingOwner() throws -> UUID
    func load(_ owner: ConversationComposerDraftStore.Owner) throws -> ConversationComposerDraftStore.Draft?
    func save(_ draft: ConversationComposerDraftStore.Draft, owner: ConversationComposerDraftStore.Owner) throws
    func remove(_ owner: ConversationComposerDraftStore.Owner) throws
    func validateForSubmission(_ owner: ConversationComposerDraftStore.Owner) throws
    func retire(_ owner: ConversationComposerDraftStore.Owner) throws
    func movePendingDraft(_ draft: ConversationComposerDraftStore.Draft, from: ConversationComposerDraftStore.Owner, to: UUID) throws
    func stageSubmission(owner: ConversationComposerDraftStore.Owner, conversationID: UUID, userMessageID: UUID,
                         configurationRevision: Int64?, draft: ConversationComposerDraftStore.Draft) throws -> ConversationDraftSubmissionTicket
    func commitSubmission(_ ticket: ConversationDraftSubmissionTicket) throws
    func retireRejectedSubmission(_ ticket: ConversationDraftSubmissionTicket) throws
    func pendingSubmissions() throws -> [ConversationDraftSubmissionTicket]
}

nonisolated final class FileConversationDraftRepository: ConversationDraftRepository, @unchecked Sendable {
    let identity = UUID()
    static let writeStatusChanged = Notification.Name("ConversationDraftRepository.writeStatusChanged")
    private var failedWrites: Set<ConversationComposerDraftStore.Owner> = []
    private static var disk: DispatchQueue { AppleDraftStorage.queue }

    private struct AttachmentReference: Codable {
        let id: UUID
        let sha256: String
        var filename: String { "\(id.uuidString)-\(sha256).json" }
    }
    private struct Manifest: Codable {
        let revision: Int64
        let deleted: Bool
        let text: String
        let attachments: [AttachmentReference]
        let configuration: ConversationComposerDraftStore.ModelConfiguration?
        var mentions: [AppleDraftMention]? = nil
        var mirrorPending: Bool? = nil
    }
    private struct SubmissionRecord: Codable { let ticket: ConversationDraftSubmissionTicket; let committed: Bool }

    private let coalescer = AppleDraftSaveCoalescer<ConversationComposerDraftStore.Owner, ConversationComposerDraftStore.Draft, Void>()
    private var revisions: [ConversationComposerDraftStore.Owner: Int64] = [:]

    private enum Failure: LocalizedError {
        case conflict, deleted
        var errorDescription: String? {
            switch self {
            case .conflict: return String(localized: "This draft changed in another window. Your local edits are kept; copy them before reopening the draft.")
            case .deleted: return String(localized: "This draft was deleted or submitted in another window. Your local edits are kept but cannot overwrite it.")
            }
        }
    }

    private let root: URL
    private let beforeManifestCommit: @Sendable () throws -> Void
    private var cachedAttachments: (owner: ConversationComposerDraftStore.Owner, revision: Int64, values: [ChatAttachmentDraft])?
    private let runtime: (() throws -> IOSApplicationRuntime)?
    private var encoder: JSONEncoder { let value = JSONEncoder(); value.outputFormatting = .sortedKeys; return value }
    private var decoder: JSONDecoder { JSONDecoder() }

    init(root: URL, runtime: (() throws -> IOSApplicationRuntime)? = nil, beforeManifestCommit: @escaping @Sendable () throws -> Void = {}) {
        self.root = root
        self.runtime = runtime
        self.beforeManifestCommit = beforeManifestCommit
    }

    static func application() -> FileConversationDraftRepository {
        if let runtime = IOSApplicationRuntime.shared { return scoped(to: runtime) }
        return .init(root: IOSApplicationRuntime.defaultDatabaseURL.appendingPathExtension("drafts"),
                     runtime: { try IOSApplicationRuntime.requireShared() })
    }

    static func scoped(to runtime: IOSApplicationRuntime) -> FileConversationDraftRepository {
        .init(root: runtime.databaseURL.standardizedFileURL.appendingPathExtension("drafts"), runtime: { runtime })
    }

    private func folder(_ owner: ConversationComposerDraftStore.Owner) -> URL {
        let name: String
        switch owner {
        case .conversation(let id): name = "conversation-\(id.uuidString)"
        case .unsent(let id): name = "draft-\(id.uuidString)"
        }
        return root.appendingPathComponent(name, isDirectory: true)
    }

    private func write(_ data: Data, to url: URL) throws {
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try data.write(to: url, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
        var parent = url.deletingLastPathComponent()
        var values = URLResourceValues(); values.isExcludedFromBackup = true
        try parent.setResourceValues(values)
    }

    private func locked<T>(_ body: () throws -> T) throws -> T {
        try AppleDraftStorage.withDirectoryLock(
            at: root,
            lockError: CocoaError(.fileWriteUnknown),
            body
        )
    }

    private func manifest(_ owner: ConversationComposerDraftStore.Owner) throws -> Manifest? {
        let url = folder(owner).appendingPathComponent("manifest.json")
        guard FileManager.default.fileExists(atPath: url.path) else { return nil }
        let value = try decoder.decode(Manifest.self, from: Data(contentsOf: url))
        guard value.revision > 0 else { throw CocoaError(.fileReadCorruptFile) }
        return value
    }

    private func editURL(_ conversation: UUID) -> URL {
        folder(.conversation(conversation)).appendingPathComponent("pending-edit.json")
    }

    private func readEdit(_ conversation: UUID) throws -> AppleMessageEditSubmission? {
        do {
            let edit = try decoder.decode(AppleMessageEditSubmission.self, from: Data(contentsOf: editURL(conversation)))
            guard UUID(uuidString: edit.sourceConversationID) == conversation else { throw CocoaError(.fileReadCorruptFile) }
            return edit
        } catch let error as CocoaError where error.code == .fileReadNoSuchFile { return nil }
    }

    func pendingEdit(_ conversation: UUID) throws -> AppleMessageEditSubmission? {
        try Self.disk.sync { try readEdit(conversation) }
    }

    func retainEdit(_ edit: AppleMessageEditSubmission, for conversation: UUID) throws {
        guard UUID(uuidString: edit.sourceConversationID) == conversation else { throw Failure.conflict }
        try Self.disk.sync { try locked {
            guard try manifest(.conversation(conversation))?.deleted != true else { throw Failure.deleted }
            if let current = try readEdit(conversation) {
                guard current == edit else { throw IOSApplicationRuntimeError.rejected(String(localized: "chat.message.pendingEdit")) }
            } else {
                try write(encoder.encode(edit), to: editURL(conversation))
            }
        } }
    }

    func clearEdit(_ edit: AppleMessageEditSubmission, for conversation: UUID) throws {
        try Self.disk.sync { try locked {
            if try readEdit(conversation) == edit { try FileManager.default.removeItem(at: editURL(conversation)) }
        } }
    }

    private func submissionURL(_ id: UUID) -> URL {
        root.appendingPathComponent("submissions", isDirectory: true).appendingPathComponent("\(id.uuidString).json")
    }

    private func fencePendingSave(for owner: ConversationComposerDraftStore.Owner? = nil) {
        if let owner { coalescer.fence(key: owner) }
        else { coalescer.fenceAll() }
    }

    func stageSubmission(owner: ConversationComposerDraftStore.Owner, conversationID: UUID, userMessageID: UUID,
                         configurationRevision: Int64?, draft: ConversationComposerDraftStore.Draft) throws -> ConversationDraftSubmissionTicket {
        fencePendingSave(for: owner)
        return try Self.disk.sync { try locked {
            try validateRevision(owner)
            let ticket = ConversationDraftSubmissionTicket(sourceOwner: owner, conversationID: conversationID,
                userMessageID: userMessageID, configurationRevision: configurationRevision,
                draftRevision: try manifest(owner)?.revision ?? 0, text: draft.text,
                attachments: draft.attachments, configuration: draft.configuration, mentions: draft.mentions)
            let url = submissionURL(userMessageID)
            if FileManager.default.fileExists(atPath: url.path) {
                guard try decoder.decode(SubmissionRecord.self, from: Data(contentsOf: url)).ticket == ticket else { throw Failure.conflict }
            } else { try write(encoder.encode(SubmissionRecord(ticket: ticket, committed: false)), to: url) }
            return ticket
        } }
    }

    func commitSubmission(_ ticket: ConversationDraftSubmissionTicket) throws {
        fencePendingSave(for: ticket.sourceOwner)
        try Self.disk.sync {
            let pendingSync: Manifest? = try locked {
                let url = submissionURL(ticket.userMessageID)
                guard FileManager.default.fileExists(atPath: url.path) else { return nil }
                let record = try decoder.decode(SubmissionRecord.self, from: Data(contentsOf: url))
                guard record.ticket == ticket else { throw Failure.conflict }
                if record.committed { try FileManager.default.removeItem(at: url); return nil }
                let current = try manifest(ticket.sourceOwner)
                var toSync: Manifest? = nil
                if current?.deleted != true && (current?.revision ?? 0) == ticket.draftRevision {
                    revisions[ticket.sourceOwner] = current?.revision ?? 0
                    switch ticket.sourceOwner {
                    case .unsent: try removeFromDisk(ticket.sourceOwner)
                    case .conversation: toSync = try saveToDisk(.init(), owner: ticket.sourceOwner)
                    }
                }
                try FileManager.default.removeItem(at: url)
                return toSync
            }
            if let pendingSync {
                try syncDraft(pendingSync, owner: ticket.sourceOwner)
            }
        }
    }

    func retireRejectedSubmission(_ ticket: ConversationDraftSubmissionTicket) throws {
        try Self.disk.sync { try locked {
            let url = submissionURL(ticket.userMessageID)
            guard FileManager.default.fileExists(atPath: url.path) else { return }
            let record = try decoder.decode(SubmissionRecord.self, from: Data(contentsOf: url))
            guard record.ticket == ticket, !record.committed else { throw Failure.conflict }
            try FileManager.default.removeItem(at: url)
        } }
    }

    func pendingSubmissions() throws -> [ConversationDraftSubmissionTicket] {
        try Self.disk.sync { try locked { try pendingSubmissionsFromDisk() } }
    }

    private func pendingSubmissionsFromDisk(removing conversation: UUID? = nil) throws -> [ConversationDraftSubmissionTicket] {
        let directory = root.appendingPathComponent("submissions", isDirectory: true)
        guard FileManager.default.fileExists(atPath: directory.path) else { return [] }
        return try FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: nil)
            .filter { $0.pathExtension == "json" }.compactMap { url in
                let record = try decoder.decode(SubmissionRecord.self, from: Data(contentsOf: url))
                if record.committed || record.ticket.conversationID == conversation {
                    try FileManager.default.removeItem(at: url)
                    return nil
                }
                return record.ticket
            }
    }

    func pendingOwner() throws -> UUID {
        try Self.disk.sync { try locked { try pendingOwnerFromDisk() } }
    }

    private func pendingOwnerFromDisk() throws -> UUID {
        let url = root.appendingPathComponent("pending-owner.json")
        if FileManager.default.fileExists(atPath: url.path) {
            let id = try decoder.decode(UUID.self, from: Data(contentsOf: url))
            if try manifest(.unsent(id))?.deleted != true { return id }
        }
        return try newPendingOwnerFromDisk()
    }

    func newPendingOwner() throws -> UUID {
        try Self.disk.sync { try locked { try newPendingOwnerFromDisk() } }
    }

    private func newPendingOwnerFromDisk() throws -> UUID {
        let url = root.appendingPathComponent("pending-owner.json")
        let id = UUID()
        try write(encoder.encode(id), to: url)
        return id
    }

    /// List previews read the text manifest, without loading attachment payloads.
    func textPreview(_ owner: ConversationComposerDraftStore.Owner) throws -> String? {
        try Self.disk.sync { try locked {
            guard let entry = try manifest(owner), !entry.deleted else { return nil }
            return entry.text
        } }
    }

    func load(_ owner: ConversationComposerDraftStore.Owner) throws -> ConversationComposerDraftStore.Draft? {
        fencePendingSave(for: owner)
        return try Self.disk.sync {
            let loaded = try locked { try loadFromDisk(owner) }
            guard let loaded else {
                if case .conversation(let id) = owner,
                   let snap = try runtime?().conversationRuntimeSnapshot(conversationID: id.uuidString),
                   !snap.control.draftText.isEmpty {
                    return .init(text: snap.control.draftText, mentions: [], attachments: [], notice: nil, configuration: nil, restored: true)
                }
                return nil
            }
            let draft = loaded.draft
            if let pendingSync = loaded.pendingSync {
                do {
                    try syncDraft(pendingSync, owner: owner)
                    reportWrite(owner, error: nil)
                } catch {
                    reportWrite(owner, error: error)
                }
            }
            return draft
        }
    }

    private func loadFromDisk(_ owner: ConversationComposerDraftStore.Owner) throws -> (draft: ConversationComposerDraftStore.Draft, pendingSync: Manifest?)? {
        let directory = folder(owner)
        guard let manifest = try manifest(owner) else {
            revisions[owner] = 0
            return nil
        }
        guard !manifest.deleted else { throw Failure.deleted }
        revisions[owner] = manifest.revision
        var failed = false
        let attachments = manifest.attachments.compactMap { reference -> ChatAttachmentDraft? in
            do {
                guard reference.sha256.count == 64, reference.sha256.allSatisfy({ $0.isHexDigit && !$0.isUppercase }) else {
                    throw CocoaError(.fileReadCorruptFile)
                }
                let data = try Data(contentsOf: directory.appendingPathComponent(reference.filename))
                guard AppleDraftStorage.sha256Hex(data) == reference.sha256 else { throw CocoaError(.fileReadCorruptFile) }
                let value = try decoder.decode(ChatAttachmentDraft.self, from: data)
                guard value.id == reference.id else { throw CocoaError(.fileReadCorruptFile) }
                return value
            } catch { failed = true; return nil }
        }
        guard manifest.mentions?.isEmpty != false || AppleDraftMention.segments(manifest.mentions ?? [], in: manifest.text) != nil else {
            throw CocoaError(.fileReadCorruptFile)
        }
        if !failed { cachedAttachments = (owner, manifest.revision, attachments) }
        let notice = failed ? NSLocalizedString("Some attachments could not be restored. Please attach them again.", comment: "Draft recovery") : nil
        let draft = ConversationComposerDraftStore.Draft(
            text: manifest.text, mentions: manifest.mentions ?? [], attachments: attachments,
            notice: notice, configuration: manifest.configuration, restored: true
        )
        return (draft, manifest.mirrorPending == true ? manifest : nil)
    }

    func save(_ draft: ConversationComposerDraftStore.Draft, owner: ConversationComposerDraftStore.Owner) throws {
        coalescer.enqueue(key: owner, value: draft, completion: ()) { batch in
            Self.disk.async { [self, batch] in
                let (snapshot, _) = coalescer.take(key: owner, batch: batch)
                do {
                    let pendingSync = try locked { try saveToDisk(snapshot, owner: owner) }
                    if let pendingSync {
                        try syncDraft(pendingSync, owner: owner)
                    }
                    reportWrite(owner, error: nil)
                } catch {
                    reportWrite(owner, error: error)
                }
            }
        }
    }

    private func reportWrite(_ owner: ConversationComposerDraftStore.Owner, error: Error?) {
        if error != nil { failedWrites.insert(owner) }
        else if failedWrites.remove(owner) == nil { return }
        let detail = error?.localizedDescription
        DispatchQueue.main.async {
            var info: [String: Any] = ["repository": self.identity, "owner": owner]
            info["detail"] = detail
            NotificationCenter.default.post(name: Self.writeStatusChanged, object: nil, userInfo: info)
        }
    }

    @discardableResult
    private func saveToDisk(_ draft: ConversationComposerDraftStore.Draft, owner: ConversationComposerDraftStore.Owner) throws -> Manifest? {
        let old = try manifest(owner)
        guard old?.deleted != true else { throw Failure.deleted }
        let expected = revisions[owner] ?? 0
        guard (old?.revision ?? 0) == expected, expected < Int64.max else { throw Failure.conflict }
        let directory = folder(owner)
        let references: [AttachmentReference]
        if let cache = cachedAttachments, let old, cache.owner == owner, cache.revision == old.revision,
           cache.values == draft.attachments {
            references = old.attachments
        } else {
            references = try draft.attachments.map { attachment in
                let data = try encoder.encode(attachment)
                let reference = AttachmentReference(id: attachment.id, sha256: AppleDraftStorage.sha256Hex(data))
                let url = directory.appendingPathComponent(reference.filename)
                if !FileManager.default.fileExists(atPath: url.path) { try write(data, to: url) }
                else if try Data(contentsOf: url) != data { throw CocoaError(.fileReadCorruptFile) }
                return reference
            }
        }
        let configuration: ConversationComposerDraftStore.ModelConfiguration?
        if case .unsent = owner { configuration = draft.configuration } else { configuration = nil }
        var value = Manifest(revision: expected + 1, deleted: false, text: draft.text, attachments: references,
                             configuration: configuration, mentions: draft.mentions)
        if case .conversation = owner, runtime != nil, old?.mirrorPending == true || old?.text != draft.text {
            value.mirrorPending = true
        }
        try beforeManifestCommit()
        try write(encoder.encode(value), to: directory.appendingPathComponent("manifest.json"))
        revisions[owner] = value.revision
        cachedAttachments = (owner, value.revision, draft.attachments)
        if old?.attachments.map(\.filename) != references.map(\.filename) {
            try cleanAttachments(in: directory, keeping: references)
        }
        return value.mirrorPending == true ? value : nil
    }

    private func syncDraft(_ value: Manifest, owner: ConversationComposerDraftStore.Owner) throws {
        guard value.mirrorPending == true, case .conversation(let id) = owner, let runtime else { return }
        _ = try runtime().patchConversationControlState(conversationID: id.uuidString,
            patch: AppleConversationControlPatch(draftText: value.text))
        try locked {
            guard let current = try manifest(owner), !current.deleted, current.revision == value.revision else { return }
            var acknowledged = current
            acknowledged.mirrorPending = nil
            try write(encoder.encode(acknowledged), to: folder(owner).appendingPathComponent("manifest.json"))
        }
    }

    private func clearMirroredDraft(for owner: ConversationComposerDraftStore.Owner) {
        guard case .conversation(let id) = owner, let runtime else { return }
        _ = try? runtime().patchConversationControlState(
            conversationID: id.uuidString,
            patch: AppleConversationControlPatch(draftText: "")
        )
    }

    private func cleanAttachments(in directory: URL, keeping references: [AttachmentReference]) throws {
        let retained = Set(references.map(\.filename))
        for url in try FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: nil) {
            let name = url.lastPathComponent
            guard name.count == 106, name.hasSuffix(".json"), UUID(uuidString: String(name.prefix(36))) != nil,
                  name.dropFirst(36).first == "-", name.dropFirst(37).prefix(64).allSatisfy(\.isHexDigit),
                  !retained.contains(name) else { continue }
            try FileManager.default.removeItem(at: url)
        }
    }

    func remove(_ owner: ConversationComposerDraftStore.Owner) throws {
        fencePendingSave(for: owner)
        try Self.disk.sync {
            try locked { try removeFromDisk(owner) }
            clearMirroredDraft(for: owner)
        }
    }

    func removeAll() throws {
        fencePendingSave()
        try Self.disk.sync {
            guard FileManager.default.fileExists(atPath: root.path) else {
                revisions.removeAll()
                cachedAttachments = nil
                return
            }
            try locked {
                let entries = try FileManager.default.contentsOfDirectory(
                    at: root,
                    includingPropertiesForKeys: nil
                )
                for entry in entries where entry.lastPathComponent != ".lock" {
                    try FileManager.default.removeItem(at: entry)
                }
                revisions.removeAll()
                cachedAttachments = nil
            }
        }
    }

    func validateForSubmission(_ owner: ConversationComposerDraftStore.Owner) throws {
        fencePendingSave(for: owner)
        try Self.disk.sync { try locked { try validateRevision(owner) } }
    }

    private func validateRevision(_ owner: ConversationComposerDraftStore.Owner) throws {
        let current = try manifest(owner)
        guard current?.deleted != true else { throw Failure.deleted }
        guard (current?.revision ?? 0) == (revisions[owner] ?? 0) else { throw Failure.conflict }
    }

    func movePendingDraft(_ draft: ConversationComposerDraftStore.Draft, from owner: ConversationComposerDraftStore.Owner, to id: UUID) throws {
        let target = ConversationComposerDraftStore.Owner.conversation(id)
        fencePendingSave(for: owner)
        fencePendingSave(for: target)
        try Self.disk.sync {
            let pendingSync: Manifest? = try locked {
                guard case .unsent = owner, try manifest(target) == nil else { throw Failure.conflict }
                try validateRevision(owner)
                let toSync = try saveToDisk(draft, owner: target)
                try removeFromDisk(owner)
                return toSync
            }
            if let pendingSync {
                try syncDraft(pendingSync, owner: target)
            }
        }
    }

    func retire(_ owner: ConversationComposerDraftStore.Owner) throws {
        fencePendingSave(for: owner)
        try Self.disk.sync {
            try locked {
                try validateRevision(owner)
                try removeFromDisk(owner)
            }
            clearMirroredDraft(for: owner)
        }
    }

    private func removeFromDisk(_ owner: ConversationComposerDraftStore.Owner) throws {
        let directory = folder(owner)
        let revision = try manifest(owner)?.revision ?? 0
        guard revision < Int64.max else { throw Failure.conflict }
        try write(encoder.encode(Manifest(revision: revision + 1, deleted: true, text: "", attachments: [], configuration: nil)),
            to: directory.appendingPathComponent("manifest.json"))
        revisions[owner] = nil
        if cachedAttachments?.owner == owner { cachedAttachments = nil }
        try cleanAttachments(in: directory, keeping: [])
        if case .conversation(let id) = owner {
            _ = try pendingSubmissionsFromDisk(removing: id)
            do { try FileManager.default.removeItem(at: editURL(id)) }
            catch let error as CocoaError where error.code == .fileNoSuchFile {}
        }
        if case .unsent(let id) = owner, try pendingOwnerFromDisk() == id {
            _ = try newPendingOwnerFromDisk()
        }
    }
}
#endif
