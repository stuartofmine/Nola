// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: High-signal iOS NolaCore FFI, IOSApplicationRuntime, and LocalConversationStore contract tests against isolated temp SQLite stores.

import Combine
import Foundation
import Network
import QuickLook
import SQLite3
import SwiftUI
import UIKit
import XCTest
@testable import Nola

final class IOSCoreContractsTests: XCTestCase {
    func testDiagnosticLoggingRestoresPersistentLevelAfterDebugExpiresOrRestarts() throws {
        let suite = "NolaDiagnosticPolicy-\(UUID())"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        var uptime: TimeInterval = 10
        let policy = IOSDiagnosticLogPolicy(defaults: defaults, now: { uptime })
        XCTAssertEqual(policy.effectiveLevel(), .warn)
        policy.select(.info)
        policy.select(.debug)
        uptime += IOSDiagnosticLogPolicy.debugDuration - 1
        XCTAssertEqual(policy.effectiveLevel(), .debug)
        XCTAssertEqual(IOSDiagnosticLogPolicy(defaults: defaults).effectiveLevel(), .info)
        uptime += 1
        XCTAssertEqual(policy.effectiveLevel(), .info)
        policy.select(.debug)
        policy.select(.error)
        XCTAssertEqual(policy.effectiveLevel(), .error)
    }

    func testFormActionCommitsValuesAndQueuesOneOwnedMessage() throws {
        let database = try makeTempDirectory("form-action").appendingPathComponent("state.db")
        let runtime = try IOSApplicationRuntime(databaseURL: database)
        let conversation = UUID().uuidString
        let spec: [String: Any] = [
            "type": "render_ui_surface", "conversation_id": conversation, "surface_id": "trip",
            "sendDataModel": true, "root_id": "root", "data_model": ["days": 5],
            "components": [
                ["id": "root", "component": "Column", "children": ["days", "go"]],
                ["id": "days", "component": "Slider", "label": "天数", "bind": "/days", "max": 30],
                ["id": "go", "component": "Button", "child": "label"],
                ["id": "label", "component": "Text", "text": "生成行程"]
            ]
        ]
        let command = try JSONDecoder().decode(AgentCoreJSONValue.self,
            from: JSONSerialization.data(withJSONObject: spec))
        let surface = try JSONDecoder().decode(AppleUISnapshot<AgentCoreJSONValue>.self,
            from: JSONEncoder().encode(runtime.executeAgentCommand(command)))
        let action = try XCTUnwrap(surface.nodes["go"]?.actions.values.first)
        let id = UUID().uuidString
        let receipt = try runtime.submitUIInteraction(.init(interaction: .init(identity: surface.identity,
            expected_surface_revision: surface.revision,
            edits: [.set(instanceID: "days", binding: "value", value: .signedInteger(10))], action: action),
            submission_id: id, submitted_at_ms: 1))
        XCTAssertEqual(receipt.submission_text, "生成行程\n天数: 10")
        let queued = try runtime.executeAgentCommand(.object(["type": .string("peek_agent_command"),
            "session_id": .string(conversation)]))
        let data = try XCTUnwrap(queued.objectFields?["payload_json"]?.stringScalar)
        let item = try JSONDecoder().decode(AppleUIQueuedSubmission.self, from: Data(data.utf8)).item(commandID: id)
        XCTAssertEqual(item.action.summary, receipt.submission_text)
        XCTAssertEqual(item.id, "ui:\(id):user")
    }

    @MainActor
    func testCoalescedJournalNotificationRequiresNewerHeadOfSameMessage() async throws {
        let owner = IOSAssistantJournalIdentity(source_store_epoch: "store", conversation_id: "chat",
                                                run_id: "run", assistant_message_id: "reply")
        let start = IOSAssistantJournalCursor(identity: owner, sequence: "0", record_digest: "initial")
        let hint = IOSAssistantJournalCursor(identity: owner, sequence: "2", record_digest: "old")
        let latest = IOSAssistantJournalCursor(identity: owner, sequence: "4", record_digest: "new")
        let oldPage = IOSAssistantJournalPage.records(.init(after: start, through: hint,
                                                            records: [], next: hint, complete: true))
        var applied: [IOSAssistantJournalCursor] = []
        let accepted = try await AppleLiveJournalCatchUp.receive(hint, synchronize: { cursor in
            if cursor == hint { _ = try oldPage.validatedRecords(after: start, through: hint) }
            applied.append(cursor)
            return cursor
        }, heads: { _ in [latest] })
        XCTAssertEqual(accepted, latest)
        XCTAssertEqual(applied, [latest])

        let other = IOSAssistantJournalIdentity(source_store_epoch: "another-store", conversation_id: "chat",
                                                run_id: "run", assistant_message_id: "reply")
        do {
            _ = try await AppleLiveJournalCatchUp.receive(hint, synchronize: { _ in
                throw IOSAssistantJournalCatchUpError.snapshotRequired
            }, heads: { _ in [.init(identity: other, sequence: "4", record_digest: "new")] })
            XCTFail("A different source epoch cannot supersede a retired revision")
        } catch IOSAssistantJournalCatchUpError.invalidPage {}
    }

    @MainActor
    func testBackgroundShardTransferPersistsReceiptForReattachment() async throws {
        let suite = "nola-background-test-" + UUID().uuidString
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(suite)
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        let transfers = IOSModelBackgroundTransfers(sessionID: suite, defaults: defaults, storageRoot: root)
        let parameters = NWParameters.tcp
        parameters.requiredLocalEndpoint = .hostPort(host: "127.0.0.1", port: .any)
        let listener = try NWListener(using: parameters)
        let ready = expectation(description: "fixture listening")
        listener.stateUpdateHandler = { state in if case .ready = state { ready.fulfill() } }
        listener.newConnectionHandler = { connection in
            connection.start(queue: .global())
            connection.receive(minimumIncompleteLength: 1, maximumLength: 4096) { _, _, _, _ in
                let response = Data("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".utf8)
                connection.send(content: response, completion: .contentProcessed { _ in connection.cancel() })
            }
        }
        listener.start(queue: .global())
        defer {
            listener.cancel()
            transfers.session.invalidateAndCancel()
            defaults.removePersistentDomain(forName: suite)
            try? FileManager.default.removeItem(at: root)
        }
        await fulfillment(of: [ready], timeout: 5)
        let port = try XCTUnwrap(listener.port)
        let source = try XCTUnwrap(URL(string: "http://127.0.0.1:" + String(port.rawValue) + "/config.json"))
        let model = ModelDownloader.ModelType.qwen3_5_0_8b
        let key = try XCTUnwrap(model.fileURL(fileName: "config.json", source: .huggingface)).absoluteString
        transfers.setIntent(model, source: .huggingface)
        let task = transfers.session.downloadTask(with: source)
        task.taskDescription = key
        let finished = expectation(description: "system transfer finished")
        transfers.observe(task) { _, _, error in
            XCTAssertNil(error)
            finished.fulfill()
        }
        task.resume()
        await fulfillment(of: [finished], timeout: 35)
        let reopened = IOSModelBackgroundTransfers(sessionID: suite, defaults: defaults, storageRoot: root)
        let staged = try XCTUnwrap(reopened.stagedFile(for: key))
        XCTAssertEqual(try Data(contentsOf: staged), Data("{}".utf8))
        XCTAssertNil(reopened.stagedFile(for: source.absoluteString))
        // Different catalog revisions can legitimately have different weight lengths.
        // Validate the payload recorded in the actual header; reject a truncated response.
        for bytes in [13, 31] {
            let header = Data("{\"w\":{\"dtype\":\"U8\",\"shape\":[\(bytes)],\"data_offsets\":[0,\(bytes)]}}".utf8)
            var length = UInt64(header.count).littleEndian
            var weight = withUnsafeBytes(of: &length) { Data($0) } + header + Data(repeating: 1, count: bytes)
            try weight.write(to: staged)
            XCTAssertTrue(ModelDownloader.weightPayloadIsComplete(at: staged, fileSize: Int64(weight.count)))
            weight.removeLast()
            try weight.write(to: staged)
            XCTAssertFalse(ModelDownloader.weightPayloadIsComplete(at: staged, fileSize: Int64(weight.count)))
        }
        reopened.clearIntent()
        XCTAssertNil(reopened.stagedFile(for: key))
    }

    func testAttachmentThumbnailDownsamplesLargeImage() async throws {
        let size = CGSize(width: 800, height: 400)
        let renderer = UIGraphicsImageRenderer(size: size)
        let png = renderer.pngData { ctx in
            UIColor.red.setFill()
            ctx.fill(CGRect(origin: .zero, size: size))
        }
        let thumb = try XCTUnwrap(ChatAttachmentThumbnailCache.downsample(data: png, maxPixelSize: 96))
        let pixels = max(thumb.size.width * thumb.scale, thumb.size.height * thumb.scale)
        XCTAssertLessThanOrEqual(pixels, 96)
        let base64 = png.base64EncodedString()
        XCTAssertNil(ChatAttachmentThumbnailCache.cachedImage(id: "t-1", base64: base64))
        let loaded = await ChatAttachmentThumbnailCache.loadImage(id: "t-1", base64: base64)
        XCTAssertNotNil(loaded)
        XCTAssertNotNil(ChatAttachmentThumbnailCache.cachedImage(id: "t-1", base64: base64))
        let bad = await ChatAttachmentThumbnailCache.loadImage(id: "t-2", base64: "not-an-image")
        XCTAssertNil(bad)
    }

    func testNotificationHistoryPageFiltersAndPaginates() {
        let items = (0..<5).map { i in
            NotificationEntity(
                id: "n\(i)", requestId: "r\(i)", title: i % 2 == 0 ? "alpha \(i)" : "beta \(i)",
                createdAt: Date(timeIntervalSince1970: Double(i))
            )
        }
        let q = NotificationManager.historyPage(all: items, limit: 10, offset: 0, unreadOnly: false, query: "alpha")
        XCTAssertEqual(q.map(\.id), ["n4", "n2", "n0"])
        let p = NotificationManager.historyPage(all: items, limit: 2, offset: 2, unreadOnly: false, query: nil)
        XCTAssertEqual(p.map(\.id), ["n2", "n1"])
        XCTAssertTrue(NotificationManager.historyPage(all: items, limit: 2, offset: 9, unreadOnly: false, query: nil).isEmpty)
    }

    private func makeTempDirectory(_ prefix: String) throws -> URL {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("nola-ios-contracts-\(prefix)-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: dir) }
        return dir
    }

    // MARK: - 1. Unsupported v1 / corrupt store rejection without destroying user data

    func testMarkdownRevisionsKeepParagraphsAndMessagePartsInOrder() {
        var buffer = AppleStreamingMarkdownBuffer()
        let prefix = "First paragraph.\n\n"
        for (text, streaming) in [("OK", false), ("OK_IOS", true), ("OK_IOS_EDITED_ROOT", false)] {
            buffer.receive(prefix + text, isStreaming: streaming, reduceMotion: true)
            let blocks = buffer.renderBlocks(settleTail: !streaming)
            XCTAssertEqual(blocks.map(\.markdown), [prefix, text])
            XCTAssertEqual(blocks.map(\.ordinal), [0, 1])
            XCTAssertEqual(blocks.last?.isMutableTail, streaming)
        }
        buffer.finish(with: "Corrected.")
        XCTAssertEqual(buffer.renderBlocks(settleTail: true).map(\.markdown), ["Corrected."])

        let parts: [(String, AppleMessagePartFlowKind)] = [
            ("intro", .content), ("thought", .reasoning), ("lookup", .tool), ("answer", .content)
        ]
        let segments = AppleMessagePartFlow.segments(parts, id: { $0.0 }, kind: { $0.1 })
        XCTAssertEqual(segments.map { $0.parts.map { $0.0 } }, [["intro"], ["thought", "lookup"], ["answer"]])
    }

    func testUnsupportedV1AndCorruptStoreRejectedWithoutDestroyingData() throws {
        let root = try makeTempDirectory("unsupported-store")

        // 1a. Legacy v1 DB (user_version = 1) must be rejected while preserving original rows.
        let v1DB = root.appendingPathComponent("legacy-v1.db")
        var conn: OpaquePointer?
        XCTAssertEqual(sqlite3_open(v1DB.path, &conn), SQLITE_OK)
        XCTAssertEqual(
            sqlite3_exec(conn, "CREATE TABLE preserved (val TEXT); INSERT INTO preserved VALUES ('keep-ios-v1'); PRAGMA user_version = 1;", nil, nil, nil),
            SQLITE_OK
        )
        sqlite3_close(conn)

        XCTAssertThrowsError(try IOSApplicationRuntime(databaseURL: v1DB))

        var roConn: OpaquePointer?
        XCTAssertEqual(sqlite3_open_v2(v1DB.path, &roConn, SQLITE_OPEN_READONLY, nil), SQLITE_OK)
        defer { sqlite3_close(roConn) }
        var stmt: OpaquePointer?
        XCTAssertEqual(sqlite3_prepare_v2(roConn, "SELECT val FROM preserved;", -1, &stmt, nil), SQLITE_OK)
        defer { sqlite3_finalize(stmt) }
        XCTAssertEqual(sqlite3_step(stmt), SQLITE_ROW)
        XCTAssertEqual(sqlite3_column_text(stmt, 0).map { String(cString: $0) }, "keep-ios-v1")

        // 1b. Corrupt non-SQLite file must be rejected without modifying raw bytes.
        let corruptDB = root.appendingPathComponent("corrupt.db")
        let sentinel = Data("corrupt-ios-db-sentinel".utf8)
        try sentinel.write(to: corruptDB, options: .atomic)
        XCTAssertThrowsError(try IOSApplicationRuntime(databaseURL: corruptDB))
        XCTAssertEqual(try Data(contentsOf: corruptDB), sentinel)
    }

    // MARK: - 2. Conversation & message persistence across cold reopen

    func testConversationAndMessagePersistenceAcrossColdReopen() throws {
        let root = try makeTempDirectory("conversations")
        let database = root.appendingPathComponent("nola-ios.db")

        let conversationID: UUID
        do {
            let runtime = try IOSApplicationRuntime(databaseURL: database)
            let store = try LocalConversationStore(applicationRuntime: runtime)
            conversationID = try store.createConversation(title: nil, language: "zh-Hans").id

            let userMessage = ConversationMessage(conversationId: conversationID, role: .user, text: "整理今天的会议纪要")
            let assistantMessage = ConversationMessage(conversationId: conversationID, role: .assistant, text: "已整理 3 条核心行动项。")
            try store.importMessages(
                conversationId: conversationID,
                messages: [userMessage, assistantMessage],
                source: .externalArchive
            )

            XCTAssertEqual(try store.refreshFirstMessageTitle(conversationId: conversationID), "整理今天的会议纪要")
            try store.updateConversationTitle(conversationId: conversationID, title: "会议纪要归档")
            XCTAssertEqual(try runtime.conversationTitleSource(id: conversationID.uuidString), "user")
        }

        // Cold reopen verifies durable SQLite v2 persistence.
        let reopenedRuntime = try IOSApplicationRuntime(databaseURL: database)
        let loaded = try XCTUnwrap(try reopenedRuntime.loadConversation(id: conversationID.uuidString))
        XCTAssertEqual(loaded.title, "会议纪要归档")
        XCTAssertEqual(loaded.messages.count, 2)
        XCTAssertEqual(loaded.messages[0].role, "user")
        XCTAssertEqual(loaded.messages[1].role, "assistant")

        let projection = try reopenedRuntime.loadConversationProjectionV1(id: conversationID.uuidString)
        XCTAssertEqual(projection.messages.count, 2)
        XCTAssertTrue(try reopenedRuntime.listConversations().contains(where: { $0.id == conversationID.uuidString }))
        XCTAssertTrue(try reopenedRuntime.deleteConversation(id: conversationID.uuidString))
        XCTAssertNil(try reopenedRuntime.loadConversation(id: conversationID.uuidString))
    }

    // MARK: - 3. Model profile save, load, CAS revision, and delete

    func testModelProfileSaveLoadRevisionAndDelete() throws {
        let root = try makeTempDirectory("models")
        let database = root.appendingPathComponent("nola-ios.db")
        let profileID = "ios-contract-model"

        do {
            let runtime = try IOSApplicationRuntime(databaseURL: database)
            try runtime.upsertModelProfile(IOSCanonicalModelProfile(
                id: profileID,
                displayName: "LAN Qwen",
                provider: "openai",
                modelName: "qwen3.8-flash-next-iq3_s",
                runtime: "remote",
                sourceJSON: #"{"baseURL":"https://models.example.invalid/v1","wireProtocol":"chat_completions"}"#,
                parametersJSON: "{}",
                selected: true,
                enabled: true,
                revision: 0,
                createdAtMs: 1_000,
                updatedAtMs: 1_000,
                deletedAtMs: nil
            ))

            let parameterStore = ModelParametersStore(applicationPort: runtime)
            var params = ModelParameters.webAlignedCloudDefaults
            params.temperature = 0.35
            params.maxContextLength = 65_536
            params.responseStyle = .professional
            try parameterStore.saveParameters(params, for: profileID, isLocal: false)
        }

        let reopened = try IOSApplicationRuntime(databaseURL: database)
        let saved = try XCTUnwrap(try reopened.modelProfile(id: profileID))
        XCTAssertEqual(saved.displayName, "LAN Qwen")
        XCTAssertGreaterThan(saved.revision, 0)

        let loadedParams = ModelParametersStore(applicationPort: reopened).loadParameters(for: profileID, isLocal: false)
        XCTAssertEqual(loadedParams.temperature, 0.35, accuracy: 0.001)
        XCTAssertEqual(loadedParams.maxContextLength, 65_536)
        XCTAssertEqual(loadedParams.responseStyle, .professional)

        XCTAssertTrue(try reopened.deleteModelProfile(id: profileID))
        XCTAssertNil(try reopened.modelProfile(id: profileID))
    }

    // MARK: - 4. Memory and Data Source CRUD across cold reopen

    func testMemoryAndDataSourceCRUDAcrossColdReopen() async throws {
        let root = try makeTempDirectory("memory-sources")
        let database = root.appendingPathComponent("nola-ios.db")

        let sourceID = UUID()
        let savedRevision: Int64
        do {
            let runtime = try IOSApplicationRuntime(databaseURL: database)
            let memoryStore = CanonicalChatMemoryProfileStore(applicationRuntime: runtime)
            let baseline = memoryStore.loadProfile()
            let updatedMemory = try memoryStore.saveMemoryText(
                longTermMemory: "User prefers concise Chinese technical summaries.",
                userPreferences: "Always include verification commands.",
                expected: baseline
            )
            XCTAssertEqual(updatedMemory.longTermMemory, "User prefers concise Chinese technical summaries.")

            var draft = URLDataSource(id: sourceID, url: root.appendingPathComponent("notes.md").absoluteString,
                format: .json, kind: .file, name: "Contract Notes File")
            draft.validationContract = .init(sourceID: sourceID, connectorID: "ios.file", connectorVersion: 1,
                readerDescription: "Bounded local file read", readRecipe: .init(method: .localFileRead,
                    operationID: "ios.file.read", configurationKeys: ["bookmarkReference"], outputSchemaJSON: #"{"type":"object"}"#),
                schemaFields: ["title"], redactedSample: "sample", recordCount: 1, maximumAgeMinutes: 60,
                validationState: .verified, validatedAt: Date(), observedAt: Date())
            let record = try runtime.saveDataSource(XCTUnwrap(draft.canonicalSubmission))
            let now = Int64(Date().timeIntervalSince1970 * 1_000)
            let pending = try runtime.requestDataSourceRefresh(id: record.id, expectedRevision: record.revision,
                reason: "source_refresh", requestedAtMs: now)
            let directory = runtime.dataSourceContentDirectory, version = UUID().uuidString
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            let versionURL = directory.appendingPathComponent(version).appendingPathExtension("json")
            let data = try JSONEncoder().encode([RawEvent(id: "test", source: .url, title: "CONTEXT_CANARY_7521", date: nil, notes: nil)])
            try data.write(to: versionURL)
            let source = try runtime.recordDataSourceRead(id: record.id, readToken: XCTUnwrap(pending.readState.readToken),
                result: .succeeded(contentReference: .init(uri: versionURL.absoluteString, mimeType: "application/json",
                    byteCount: UInt64(data.count), contentVersion: version), observedAtMs: now, schemaVersion: 1, recordCount: 1), recordedAtMs: now)
            savedRevision = source.revision
            XCTAssertTrue(source.defaultEnabled)
        }

        let reopened = try IOSApplicationRuntime(databaseURL: database)
        let reopenedMemory = CanonicalChatMemoryProfileStore(applicationRuntime: reopened).loadProfile()
        XCTAssertEqual(reopenedMemory.longTermMemory, "User prefers concise Chinese technical summaries.")
        XCTAssertEqual(reopenedMemory.userPreferences, "Always include verification commands.")

        let sources = try reopened.listDataSources()
        XCTAssertEqual(sources.count, 1)
        XCTAssertEqual(sources.first?.name, "Contract Notes File")
        let conversations = try LocalConversationStore(applicationRuntime: reopened)
        let owner = try conversations.createConversation(title: "Sources", language: "en").id
        let context = DefaultContextManager(store: conversations, profileStore: CanonicalChatMemoryProfileStore(applicationRuntime: reopened))
        context.urlFetcher = URLFetcherService(logger: Logger(), applicationRuntime: reopened)
        for allowed in [false, true, false] {
            try conversations.setSourceSelection(owner: owner, source: sourceID.uuidString, allowed: allowed)
            let outbound = try await context.prepareOutboundPayload(for: owner, maxTokens: 8192, additionalComponents: [], tools: [])
            XCTAssertEqual(outbound.contextComponents.contains { $0.content.stringScalar?.contains("CONTEXT_CANARY_7521") == true }, allowed)
            let selected = outbound.preparedContextHistory.filter { $0.content.contains("CONTEXT_CANARY_7521") }
            XCTAssertEqual(selected.count, allowed ? 1 : 0)
            if allowed {
                XCTAssertEqual(selected.first?.contextKind, .platformData)
                XCTAssertEqual(selected.first?.contextSourceID, sourceID.uuidString)
            }
        }
        #if targetEnvironment(simulator)
        let health = DataSourceType.health.conversationSourceKey
        for allowed in [false, true, false] {
            // Mount the real adapter only after this conversation has prepared an earlier message.
            if allowed { context.dataSources = [HealthDataSource()] }
            try conversations.setSourceSelection(owner: owner, source: health, allowed: allowed)
            let queryStart = ContinuousClock.now
            let outbound = try await context.prepareOutboundPayload(for: owner, maxTokens: 8192, additionalComponents: [], tools: [])
            XCTAssertLessThan(queryStart.duration(to: .now), .seconds(20))
            let healthMessages = outbound.preparedContextHistory.filter { $0.contextSystemSource == health }
            XCTAssertEqual(healthMessages.count, allowed ? 1 : 0)
            if allowed { XCTAssertFalse(try XCTUnwrap(healthMessages.first).content.isEmpty) }
        }
        #endif
        let calendar = DataSourceType.calendars.conversationSourceKey
        XCTAssertTrue(try IOSConversationAccess.systemSources(owner.uuidString, runtime: reopened).selectable.contains(calendar))
        try conversations.setSourceSelection(owner: owner, source: calendar, allowed: true)
        XCTAssertTrue(try conversations.allowedSystemSources(for: owner).contains(calendar))
        _ = try IOSConversationAccess.policy(owner.uuidString, runtime: reopened, change: (.calendar, false))
        let restricted = try IOSConversationAccess.systemSources(owner.uuidString, runtime: reopened)
        XCTAssertFalse(restricted.allowed.contains(calendar))
        XCTAssertFalse(restricted.selectable.contains(DataSourceType.reminders.conversationSourceKey))
        XCTAssertTrue(try reopened.deleteDataSource(id: sourceID.uuidString, expectedRevision: savedRevision, deletedAtMs: Int64(Date().timeIntervalSince1970 * 1_000)))
        XCTAssertTrue(try reopened.listDataSources().isEmpty)
    }

    // MARK: - 5. IOSModelConnectionService full flow, protocol switching (.anthropic), and discovery URL

    private final class InMemoryCredentialBox: @unchecked Sendable {
        private let lock = NSLock()
        private var storage: [String: Data] = [:]

        func makeOwner() -> IOSCloudCredentialOwner {
            IOSCloudCredentialOwner(
                save: { [weak self] account, data in
                    guard let self else { return false }
                    self.lock.lock()
                    defer { self.lock.unlock() }
                    guard self.storage[account] == nil else { return false }
                    self.storage[account] = data
                    return true
                },
                read: { [weak self] account in
                    guard let self else { return nil }
                    self.lock.lock()
                    defer { self.lock.unlock() }
                    return self.storage[account]
                },
                delete: { [weak self] account in
                    guard let self else { return }
                    self.lock.lock()
                    defer { self.lock.unlock() }
                    self.storage.removeValue(forKey: account)
                }
            )
        }
    }

    func testModelConnectionServiceLifecycleProtocolSwitchAndAnthropicDiscoveryURL() throws {
        // 5a. AppleModelCatalogDiscovery.request Anthropic /v1/models normalization & headers
        let anthropicRoot = try AppleModelCatalogDiscovery.request(
            endpoint: "https://api.anthropic.com",
            wireProtocol: "anthropic",
            secret: "sk-ant-contract-test"
        )
        XCTAssertEqual(anthropicRoot.url?.absoluteString, "https://api.anthropic.com/v1/models")
        XCTAssertEqual(anthropicRoot.value(forHTTPHeaderField: "anthropic-version"), "2023-06-01")
        XCTAssertEqual(anthropicRoot.value(forHTTPHeaderField: "x-api-key"), "sk-ant-contract-test")
        XCTAssertNil(anthropicRoot.value(forHTTPHeaderField: "Authorization"))

        let anthropicV1 = try AppleModelCatalogDiscovery.request(
            endpoint: "https://api.anthropic.com/v1",
            wireProtocol: "anthropic",
            secret: "sk-ant-contract-test"
        )
        XCTAssertEqual(anthropicV1.url?.absoluteString, "https://api.anthropic.com/v1/models")

        let anthropicSubpath = try AppleModelCatalogDiscovery.request(
            endpoint: "https://gateway.example.invalid/anthropic",
            wireProtocol: "anthropic",
            secret: "sk-ant-contract-test"
        )
        XCTAssertEqual(anthropicSubpath.url?.absoluteString, "https://gateway.example.invalid/anthropic/v1/models")

        let openaiRequest = try AppleModelCatalogDiscovery.request(
            endpoint: "https://api.openai.com/v1",
            wireProtocol: "chat_completions",
            secret: "sk-openai-contract-test"
        )
        XCTAssertEqual(openaiRequest.url?.absoluteString, "https://api.openai.com/v1/models")
        XCTAssertEqual(openaiRequest.value(forHTTPHeaderField: "Authorization"), "Bearer sk-openai-contract-test")
        XCTAssertNil(openaiRequest.value(forHTTPHeaderField: "x-api-key"))

        // 5b. IOSModelConnectionService full lifecycle against isolated temp SQLite store
        let root = try makeTempDirectory("model-connections")
        let database = root.appendingPathComponent("connections.db")
        let credentialBox = InMemoryCredentialBox()
        let credentials = credentialBox.makeOwner()
        let endpoint = "https://models.example.invalid/v1"
        let secret = "sk-ios-contract-secret"

        let createdID: String
        let anthropicProfileID: String
        do {
            let runtime = try IOSApplicationRuntime(databaseURL: database)
            let service = IOSModelConnectionService(application: runtime, credentials: credentials)

            // create (import_connection + save_account + initial profile)
            let created = try service.create(
                name: "iOS Contract Gateway",
                endpoint: endpoint,
                wireProtocol: "chat_completions",
                secret: secret,
                modelID: "contract-alpha"
            )
            createdID = created.id
            XCTAssertTrue(created.document.connection.enabled)
            XCTAssertEqual(created.document.connection.display_name, "iOS Contract Gateway")
            XCTAssertEqual(created.document.connection.base_url, endpoint)
            XCTAssertEqual(created.document.connection.protocols, ["chat_completions"])

            // list_connections
            let listed = try service.connections()
            XCTAssertTrue(listed.contains(where: { $0.id == created.id }))
            XCTAssertEqual(
                try service.credential(connectionID: created.id, endpoint: endpoint, wireProtocol: "chat_completions").secret,
                secret
            )

            // save_connection via disconnect + reconnect
            let disconnected = try service.disconnect(created)
            XCTAssertFalse(disconnected.document.connection.enabled)
            let reconnected = try service.reconnect(disconnected)
            XCTAssertTrue(reconnected.document.connection.enabled)
            XCTAssertGreaterThan(reconnected.revision, disconnected.revision)

            // refresh_connection_catalog
            let alpha = AppleModelCatalogDiscovery.Model(
                id: "contract-alpha",
                displayName: "Contract Alpha",
                reasoningLevels: ["low", "high"],
                contextWindow: 128_000,
                outputLimit: 8_192,
                modalities: ["text"],
                reasoningSupported: true,
                toolCalls: true,
                samplingParameters: true
            )
            let beta = AppleModelCatalogDiscovery.Model(
                id: "contract-beta",
                displayName: "Contract Beta",
                modalities: ["text"]
            )
            let catalogEntries: [AgentCoreJSONValue] = try [alpha, beta].map {
                try JSONDecoder().decode(AgentCoreJSONValue.self, from: $0.catalogData(wireProtocol: "chat_completions"))
            }
            let nowMs = Int64(Date().timeIntervalSince1970 * 1_000)
            let refreshed: IOSModelConnectionSnapshot = try service.command([
                "type": .string("refresh_connection_catalog"),
                "connection_id": .string(reconnected.id),
                "expected_revision": .signedInteger(reconnected.revision),
                "models": .array(catalogEntries),
                "observed_at_ms": .signedInteger(nowMs),
            ])
            XCTAssertGreaterThan(refreshed.revision, reconnected.revision)
            XCTAssertEqual(refreshed.document.catalog?.models.count, 2)

            // configure_connection_models
            let enabledKey = "chat_completions:contract-alpha"
            try service.enable(refreshed, modelIDs: [enabledKey])
            let enabledKeys = try service.enabledModels(connectionID: refreshed.id)
            XCTAssertTrue(enabledKeys.contains(enabledKey))

            // configureProtocol: .chatCompletions -> .anthropic -> .chatCompletions
            let storedAlpha = try XCTUnwrap(try runtime.listModelProfiles().first(where: { profile in
                profile.enabled && profile.deletedAtMs == nil && profile.modelName == "contract-alpha"
            }))
            let initialModel = try XCTUnwrap(ModelSelectionManager.modelInfo(from: storedAlpha))
            XCTAssertEqual(initialModel.wireProtocol, .chatCompletions)

            let anthropicModel = try service.configureProtocol(for: initialModel, wireProtocol: .anthropic)
            anthropicProfileID = anthropicModel.id
            XCTAssertEqual(anthropicModel.wireProtocol, .anthropic)
            XCTAssertEqual(anthropicModel.baseURL, endpoint)
            XCTAssertEqual(anthropicModel.effectiveUpstreamModelId, "contract-alpha")

            let connectionsAfterSwitch = try service.connections()
            let anthropicConn = try XCTUnwrap(connectionsAfterSwitch.first(where: {
                $0.document.connection.base_url == endpoint && $0.document.connection.protocols == ["anthropic"]
            }))
            XCTAssertEqual(
                try service.credential(connectionID: anthropicConn.id, endpoint: endpoint, wireProtocol: "anthropic").secret,
                secret
            )

            // Switch back from .anthropic -> .chatCompletions
            let switchedBack = try service.configureProtocol(for: anthropicModel, wireProtocol: .chatCompletions)
            XCTAssertEqual(switchedBack.wireProtocol, .chatCompletions)
            XCTAssertEqual(switchedBack.baseURL, endpoint)
            XCTAssertEqual(switchedBack.effectiveUpstreamModelId, "contract-alpha")

            // Switching to the same wire protocol is an idempotent no-op
            let sameProtocol = try service.configureProtocol(for: switchedBack, wireProtocol: .chatCompletions)
            XCTAssertEqual(sameProtocol.id, switchedBack.id)
            XCTAssertEqual(sameProtocol.wireProtocol, .chatCompletions)
        }

        // Cold reopen confirms connections and Anthropic profile persisted in SQLite v2
        let reopened = try IOSApplicationRuntime(databaseURL: database)
        let reopenedService = IOSModelConnectionService(application: reopened, credentials: credentials)
        let reopenedConnections = try reopenedService.connections()
        XCTAssertTrue(reopenedConnections.contains(where: { $0.id == createdID }))
        XCTAssertTrue(reopenedConnections.contains(where: { $0.document.connection.protocols == ["anthropic"] }))
        let persistedAnthropic = try XCTUnwrap(try reopened.modelProfile(id: anthropicProfileID))
        let persistedAnthropicInfo = try XCTUnwrap(ModelSelectionManager.modelInfo(from: persistedAnthropic))
        XCTAssertEqual(persistedAnthropicInfo.wireProtocol, .anthropic)
        XCTAssertEqual(persistedAnthropicInfo.baseURL, endpoint)
        XCTAssertEqual(persistedAnthropic.modelName, "contract-alpha")
    }

    // MARK: - 6. Local FFI daemon contracts (activity, today facts, orphan recovery, trace replay, memory jobs, interrupt)

    func testLocalFFIDaemonContractsActivityTodayFactsOrphanReplayMemoryAndInterrupt() throws {
        let root = try makeTempDirectory("ffi-daemon-contracts")
        let database = root.appendingPathComponent("daemon-contracts.db")
        let runtime = try IOSApplicationRuntime(databaseURL: database)
        let nowMs = Int64(Date().timeIntervalSince1970 * 1_000)

        // Seed a conversation and an automation run
        let store = try LocalConversationStore(applicationRuntime: runtime)
        let createdConv = try store.createConversation(title: "iOS FFI Activity Check", language: "en")
        let actualConvID = createdConv.id.uuidString
        let convID = actualConvID

        let autoRunID = "auto-run-\(UUID().uuidString.lowercased())"
        _ = try runtime.enqueueAutomationRun(IOSCanonicalAutomationRun(
            id: autoRunID,
            automationID: "auto-ios-daily",
            definitionRevision: 1,
            occurrenceKey: "2026-11-27T09:00:00Z",
            trigger: "schedule",
            status: "completed",
            attempt: 1,
            workerID: nil,
            leaseToken: nil,
            leaseUntilMs: nil,
            scheduledForMs: nowMs,
            startedAtMs: nowMs,
            finishedAtMs: nowMs + 500,
            nextRetryAtMs: nil,
            resultJSON: #"{"summary":"Completed iOS automation check"}"#,
            errorJSON: nil,
            createdAtMs: nowMs,
            updatedAtMs: nowMs + 500
        ))

        // 6a. list_activity with needs_response: false (excludes idle chats by default, includes automation runs)
        let allActivity = try IOSWorkspaceReadFacts.activity(
            runtime: runtime,
            query: AppleActivityQuery(source: nil, needs_response: false, query: "", cursor: nil, limit: 50)
        )
        XCTAssertFalse(
            allActivity.entries.contains(where: { $0.conversation_id == actualConvID && $0.source == "conversation" }),
            "default list_activity must exclude ordinary idle conversations"
        )
        XCTAssertTrue(
            allActivity.entries.contains(where: { $0.run_id == autoRunID && $0.source == "automation" }),
            "list_activity(needs_response: false) must include automation runs"
        )
        let explicitConvActivity = try IOSWorkspaceReadFacts.activity(
            runtime: runtime,
            query: AppleActivityQuery(source: "conversation", needs_response: false, query: "", cursor: nil, limit: 50)
        )
        XCTAssertTrue(
            explicitConvActivity.entries.contains(where: { $0.conversation_id == actualConvID && $0.source == "conversation" }),
            "list_activity(source: \"conversation\") preserves 2.0.0 compatibility"
        )

        // 6b. list_activity with source: "automation" (filters strictly to automation runs)
        let automationOnly = try IOSWorkspaceReadFacts.activity(
            runtime: runtime,
            query: AppleActivityQuery(source: "automation", needs_response: false, query: "", cursor: nil, limit: 50)
        )
        XCTAssertFalse(automationOnly.entries.isEmpty)
        XCTAssertTrue(automationOnly.entries.allSatisfy { $0.source == "automation" })
        XCTAssertTrue(automationOnly.entries.contains(where: { $0.run_id == autoRunID }))

        // 6c. load_today_facts
        let todaySnapshot = try IOSWorkspaceReadFacts.snapshot(runtime: runtime)
        XCTAssertTrue(
            todaySnapshot.conversations.contains(where: {
                $0.conversation_id == actualConvID && $0.title == "iOS FFI Activity Check" && $0.revision >= 1
            }),
            "load_today_facts must project the created conversation"
        )
        XCTAssertFalse(todaySnapshot.recent_conversations.isEmpty)

        // 6d. Begin an active run and test interrupt cancellation via reduce_and_commit_active_submission
        let runID = "run-ios-ffi-\(UUID().uuidString.lowercased())"
        let assistantMsgID = "\(runID):assistant"
        func beginRun(_ runID: String, assistantMsgID: String) throws -> AgentCoreJSONValue {
            try runtime.executeAgentCommand(.object([
                "type": .string("begin_assistant_turn"),
                "input": .object([
                    "conversation_id": .string(convID),
                    "conversation_title": .string("Interruptible Run"),
                    "user_message_id": .string("\(runID):user"),
                    "assistant_message_id": .string(assistantMsgID),
                    "user_text": .string("Start a run that will be interrupted"),
                    "created_at_ms": .signedInteger(nowMs),
                    "core_config": .object([
                        "session_id": .string(convID),
                        "model": .string("qwen3.8-flash-next-iq3_s"),
                    ]),
                    "submission": .object([
                        "submission_id": .string(runID),
                        "type": .string("user_message"),
                    ]),
                ]),
            ]))
        }
        XCTAssertNotEqual(try beginRun(runID, assistantMsgID: assistantMsgID), .null)

        // Normal progress re-observes the same outstanding lease. Only expiry
        // authorizes a fresh physical delivery of this outstanding request.
        func modelClaims(at time: Int64, run: String? = nil) throws -> [AgentCoreJSONValue] {
            let snapshot = try runtime.executeAgentCommand(.object([
                "type": .string("claim_committed_host_requests"),
                "input": .object([
                    "run_id": .string(run ?? runID),
                    "claimed_at_ms": .signedInteger(time),
                    "lease_expires_at_ms": .signedInteger(time + 1_000),
                ]),
            ]))
            guard case .array(let requests)? = snapshot.objectFields?["requests"] else {
                throw IOSApplicationRuntimeError.invalidResponse
            }
            return requests
        }
        var seenLeases: Set<String> = []
        let first = try modelClaims(at: nowMs)
        XCTAssertThrowsError(try DeviceAgentCoordinator.newHostDeliveries(first + [.null], seen: &seenLeases))
        XCTAssertTrue(seenLeases.isEmpty)
        XCTAssertEqual(try DeviceAgentCoordinator.newHostDeliveries(first + first, seen: &seenLeases).count, 1)
        let repeated = try modelClaims(at: nowMs + 1)
        XCTAssertEqual(first, repeated)
        XCTAssertTrue(try DeviceAgentCoordinator.newHostDeliveries(repeated, seen: &seenLeases).isEmpty)
        let reclaimed = try modelClaims(at: nowMs + 1_001)
        XCTAssertEqual(try DeviceAgentCoordinator.newHostDeliveries(reclaimed, seen: &seenLeases).count, 1)

        // A disappearing producer cannot acknowledge a stop. Recover its issued
        // lease, then exercise the explicit unknown-outcome decision.
        let orphaned = try runtime.executeAgentCommand(.object([
            "type": .string("recover_observed_orphaned_run"),
            "conversation_id": .string(convID),
            "expected_run_id": .string(runID),
            "interrupted_at_ms": .signedInteger(nowMs + 2_002),
        ]))
        XCTAssertEqual(orphaned.objectFields?["recovered"], .bool(true))
        let inspection = try XCTUnwrap(runtime.inspectUnknownEffectRecovery(conversationID: convID,
            runID: runID, assistantMessageID: assistantMsgID))
        XCTAssertFalse(inspection.retry_allowed)
        XCTAssertEqual(inspection.targets.count, 1)
        XCTAssertTrue(try modelClaims(at: nowMs + 2_002).isEmpty)
        let original = try XCTUnwrap(first.first)
        let effect = try XCTUnwrap(original.objectFields?["effect_id"])
        let stale = try DeviceAgentCoordinator.hostResponseEnvelope(request: original, payload: .object([
            "type": .string("cancellation_confirmed"), "target_effect_id": effect,
        ]), sequence: 2)
        XCTAssertThrowsError(try runtime.executeAgentCommand(.object([
            "type": .string("reduce_and_accept_host_response"),
            "input": .object(["run_id": .string(runID), "conversation_id": .string(convID), "response": stale]),
        ])))
        let decision = try inspection.confirmed(choice: .keepUnknownBlocked, reason: "keep provider outcome unknown")
        let reply = try runtime.resolveUnknownEffectRecovery(decision, requestID: UUID().uuidString.lowercased())
        XCTAssertEqual(reply.outcome, .unknownPreservedBlocked)
        let terminal = try runtime.executeAgentCommand(.object(["type": .string("canonical_run_terminal"),
            "conversation_id": .string(convID), "run_id": .string(runID)]))
        let value = terminal.objectFields?["result"]?.objectFields?["value"]?.objectFields
        XCTAssertEqual(value?["kind"], .string("blocked"))
        XCTAssertEqual(value?["blocking_fact_refs"], .array([.string(inspection.targets[0].effect_id)]))

        XCTAssertNil(try runtime.loadConversationProjectionV1(id: convID).activeRun)
        let nextID = "next-\(UUID().uuidString)"
        XCTAssertNotEqual(try beginRun(nextID, assistantMsgID: "\(nextID):assistant"), .null)
        XCTAssertEqual(try runtime.loadConversationProjectionV1(id: convID).activeRun?.runID, nextID)

        // 6e. load_exact_run_trace_replay
        let tracePage = try runtime.executeAgentCommand(.object([
            "type": .string("load_exact_run_trace_replay"),
            "conversation_id": .string(convID),
            "run_id": .string(runID),
            "assistant_message_id": .string(assistantMsgID),
            "after_sequence": .signedInteger(0),
            "limit": .signedInteger(256),
        ]))
        let traceFields = try XCTUnwrap(tracePage.objectFields)
        XCTAssertEqual(Set(traceFields.keys), ["trace_id", "through_sequence", "next_sequence", "events"])
        XCTAssertFalse((traceFields["trace_id"]?.stringScalar ?? "").isEmpty)
        if case .array = traceFields["events"] {
            // Valid array payload
        } else {
            XCTFail("Expected events array in load_exact_run_trace_replay response")
        }

        // 6f. recover_observed_orphaned_run
        let orphanResult = try runtime.executeAgentCommand(.object([
            "type": .string("recover_observed_orphaned_run"),
            "conversation_id": .string(convID),
            "expected_run_id": .string(nextID),
            "interrupted_at_ms": .signedInteger(nowMs + 1_000),
        ]))
        let orphanFields = try XCTUnwrap(orphanResult.objectFields)
        XCTAssertEqual(orphanFields["ok"], .bool(true))
        XCTAssertEqual(orphanFields["recovered"], .bool(true))
        XCTAssertEqual(orphanFields["run_id"]?.stringScalar, nextID)
        XCTAssertEqual(orphanFields["status"]?.stringScalar, "interrupted")

        // The second run was interrupted before any lease was issued.
        XCTAssertTrue(try modelClaims(at: nowMs + 2_003, run: nextID).isEmpty)
        let unissued = try runtime.executeAgentCommand(.object(["type": .string("canonical_run_terminal"),
            "conversation_id": .string(convID), "run_id": .string(nextID)]))
        XCTAssertEqual(unissued.objectFields?["result"]?.objectFields?["value"]?.objectFields?["kind"], .string("cancelled"))
        XCTAssertNil(try runtime.loadConversationProjectionV1(id: convID).activeRun)

        // 6g. query_claimable_memory_jobs
        let claimableJobs = try runtime.executeAgentCommand(.object([
            "type": .string("query_claimable_memory_jobs"),
            "input": .object([
                "conversation_id": .string(convID),
                "now_epoch_ms": .signedInteger(nowMs + 2_000),
            ]),
        ]))
        if case .array(let jobs) = claimableJobs {
            XCTAssertTrue(jobs.isEmpty)
        } else {
            XCTFail("Expected JSON array from query_claimable_memory_jobs, got \(claimableJobs)")
        }
    }

    // MARK: - 7. OpenAIProvider Anthropic wire protocol validation & request building

    func testOpenAIProviderAnthropicWireProtocolValidationAndRequestBuilding() throws {
        let baseURL = try XCTUnwrap(URL(string: "https://api.anthropic.com"))
        let fullCaps = ModelExecutionCapabilities(
            toolCalls: true,
            imageInput: true,
            reasoning: true,
            samplingParameters: true
        )

        // 7a. validateGenerationConfiguration accepts .anthropic (no longer rejected)
        let validConfig = OpenAIProvider.Config(
            baseURL: baseURL,
            apiKey: "sk-ant-test-key",
            model: "claude-sonnet-4-5",
            wireProtocol: .anthropic,
            executionCapabilities: fullCaps,
            temperature: 0.4,
            topP: 0.9,
            maxCompletionTokens: 2_048,
            presencePenalty: 0,
            frequencyPenalty: 0,
            seed: nil,
            stopSequences: ["END_MARKER"]
        )
        XCTAssertNoThrow(try OpenAIProvider.validateGenerationConfiguration(validConfig))

        // Unsupported Anthropic parameters (presencePenalty / frequencyPenalty / seed) remain rejected
        var badPresence = validConfig
        badPresence.presencePenalty = 0.5
        XCTAssertThrowsError(try OpenAIProvider.validateGenerationConfiguration(badPresence))

        var badSeed = validConfig
        badSeed.seed = 42
        XCTAssertThrowsError(try OpenAIProvider.validateGenerationConfiguration(badSeed))

        // 7b. agentCapabilities reflects .anthropic execution capabilities
        let provider = OpenAIProvider(config: validConfig)
        let caps = provider.agentCapabilities
        XCTAssertTrue(caps.streamText)
        XCTAssertTrue(caps.streamReasoning)
        XCTAssertTrue(caps.nativeToolCalls)
        XCTAssertTrue(caps.visionInput)
        XCTAssertTrue(caps.reasoning)
        XCTAssertEqual(caps.maxOutputTokens, 2_048)

        // 7c. anthropicURL normalization across root, /v1, subpath, and OpenAI-style endpoints
        XCTAssertEqual(try provider.anthropicURL().absoluteString, "https://api.anthropic.com/v1/messages")

        let v1Provider = OpenAIProvider(config: OpenAIProvider.Config(
            baseURL: try XCTUnwrap(URL(string: "https://api.anthropic.com/v1")),
            apiKey: "sk-ant-test-key",
            model: "claude-sonnet-4-5",
            wireProtocol: .anthropic
        ))
        XCTAssertEqual(try v1Provider.anthropicURL().absoluteString, "https://api.anthropic.com/v1/messages")

        let subpathProvider = OpenAIProvider(config: OpenAIProvider.Config(
            baseURL: try XCTUnwrap(URL(string: "https://gateway.example.invalid/anthropic")),
            apiKey: "sk-ant-test-key",
            model: "claude-sonnet-4-5",
            wireProtocol: .anthropic
        ))
        XCTAssertEqual(try subpathProvider.anthropicURL().absoluteString, "https://gateway.example.invalid/anthropic/v1/messages")

        let chatPathProvider = OpenAIProvider(config: OpenAIProvider.Config(
            baseURL: try XCTUnwrap(URL(string: "https://gateway.example.invalid/v1/chat/completions")),
            apiKey: "sk-ant-test-key",
            model: "claude-sonnet-4-5",
            wireProtocol: .anthropic
        ))
        XCTAssertEqual(try chatPathProvider.anthropicURL().absoluteString, "https://gateway.example.invalid/v1/messages")

        // 7d. anthropicRequest builds Anthropic Messages API headers + converted tool/message body
        let coreEnvelope: [String: Any] = [
            "system_prompt": "You are a concise assistant.",
            "messages": [
                ["role": "user", "content": "Check weather in Shanghai"],
                [
                    "role": "assistant",
                    "content": "Checking weather.",
                    "tool_calls": [
                        [
                            "id": "call_weather_1",
                            "type": "function",
                            "function": [
                                "name": "get_weather",
                                "arguments": #"{"city":"Shanghai"}"#,
                            ],
                        ]
                    ],
                ],
                [
                    "role": "tool",
                    "tool_call_id": "call_weather_1",
                    "content": #"{"temp_c":22}"#,
                ],
            ],
            "tools": [
                [
                    "type": "function",
                    "function": [
                        "name": "get_weather",
                        "description": "Lookup current weather",
                        "parameters": [
                            "type": "object",
                            "properties": ["city": ["type": "string"]],
                            "required": ["city"],
                        ],
                    ],
                ]
            ],
            "tool_choice": "auto",
        ]
        let envelopeData = try JSONSerialization.data(withJSONObject: coreEnvelope)
        let envelopeText = String(decoding: envelopeData, as: UTF8.self)
        let input = ModelInput(
            dateRange: .init(start: "", end: ""),
            candidates: [],
            userPrefs: [
                "prepared_core_payload": "true",
                "prepared_core_payload_json": envelopeText,
            ]
        )

        let request = try provider.anthropicRequest(input: input)
        XCTAssertEqual(request.httpMethod, "POST")
        XCTAssertEqual(request.url?.absoluteString, "https://api.anthropic.com/v1/messages")
        XCTAssertEqual(request.value(forHTTPHeaderField: "anthropic-version"), "2023-06-01")
        XCTAssertEqual(request.value(forHTTPHeaderField: "x-api-key"), "sk-ant-test-key")
        XCTAssertEqual(request.value(forHTTPHeaderField: "Accept"), "text/event-stream")
        XCTAssertEqual(request.value(forHTTPHeaderField: "Content-Type"), "application/json")
        XCTAssertNil(request.value(forHTTPHeaderField: "Authorization"))

        let bodyData = try XCTUnwrap(request.httpBody)
        let body = try XCTUnwrap(try JSONSerialization.jsonObject(with: bodyData) as? [String: Any])
        XCTAssertEqual(body["model"] as? String, "claude-sonnet-4-5")
        XCTAssertEqual(body["max_tokens"] as? Int, 2_048)
        XCTAssertEqual(body["stream"] as? Bool, true)
        XCTAssertEqual(body["system"] as? String, "You are a concise assistant.")
        XCTAssertEqual(body["stop_sequences"] as? [String], ["END_MARKER"])
        XCTAssertEqual(body["temperature"] as? Double ?? -1, 0.4, accuracy: 0.001)
        XCTAssertNil(body["top_p"], "Anthropic requests must not send top_p alongside temperature")

        let tools = try XCTUnwrap(body["tools"] as? [[String: Any]])
        XCTAssertEqual(tools.count, 1)
        XCTAssertEqual(tools[0]["name"] as? String, "get_weather")
        XCTAssertNotNil(tools[0]["input_schema"])
        let toolChoice = try XCTUnwrap(body["tool_choice"] as? [String: Any])
        XCTAssertEqual(toolChoice["type"] as? String, "auto")

        let messages = try XCTUnwrap(body["messages"] as? [[String: Any]])
        XCTAssertEqual(messages.count, 3)
        XCTAssertEqual(messages[0]["role"] as? String, "user")
        XCTAssertEqual(messages[1]["role"] as? String, "assistant")
        let assistantBlocks = try XCTUnwrap(messages[1]["content"] as? [[String: Any]])
        XCTAssertTrue(assistantBlocks.contains(where: { $0["type"] as? String == "tool_use" && $0["id"] as? String == "call_weather_1" }))
        XCTAssertEqual(messages[2]["role"] as? String, "user")
        let toolResultBlocks = try XCTUnwrap(messages[2]["content"] as? [[String: Any]])
        XCTAssertTrue(toolResultBlocks.contains(where: { $0["type"] as? String == "tool_result" && $0["tool_use_id"] as? String == "call_weather_1" }))
    }

    // MARK: - 8. Rendered-Geometry & Pixel-Buffer Visual Audit Helpers (iPhone & iPad, Dark & Light)

    private func iosEvidenceDirectory() throws -> URL {
        let dir = URL(fileURLWithPath: "/tmp/nola-real-e2e-evidence/ios-audit", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }

    @discardableResult
    private func assertUIImageHasVisibleInk(
        _ image: UIImage,
        minRatio: Double = 0.005,
        maxRatio: Double = 0.95,
        alphaOnly: Bool = false,
        context: String,
        file: StaticString = #filePath,
        line: UInt = #line
    ) throws -> Double {
        let cgImage = try XCTUnwrap(image.cgImage, "\(context): missing CGImage", file: file, line: line)
        let width = cgImage.width
        let height = cgImage.height
        XCTAssertGreaterThan(width, 8, "\(context): width too small (\(width))", file: file, line: line)
        XCTAssertGreaterThan(height, 8, "\(context): height too small (\(height))", file: file, line: line)

        let bytesPerRow = width * 4
        var pixels = [UInt8](repeating: 0, count: height * bytesPerRow)
        let colorSpace = CGColorSpaceCreateDeviceRGB()
        let bitmapInfo = CGImageAlphaInfo.premultipliedLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue
        guard let ctx = CGContext(
            data: &pixels,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: bytesPerRow,
            space: colorSpace,
            bitmapInfo: bitmapInfo
        ) else {
            throw NSError(domain: "IOSPixelAudit", code: 1)
        }
        ctx.draw(cgImage, in: CGRect(x: 0, y: 0, width: width, height: height))

        let totalPixels = width * height
        var inkCount = 0
        if alphaOnly {
            for idx in stride(from: 0, to: pixels.count, by: 4) {
                if pixels[idx + 3] > 20 {
                    inkCount += 1
                }
            }
        } else {
            func pixelAt(_ x: Int, _ y: Int) -> (Int, Int, Int) {
                let offset = (y * width + x) * 4
                return (Int(pixels[offset]), Int(pixels[offset + 1]), Int(pixels[offset + 2]))
            }
            let insetX = min(4, max(0, width - 1))
            let insetY = min(4, max(0, height - 1))
            let corners = [
                pixelAt(insetX, insetY),
                pixelAt(width - 1 - insetX, insetY),
                pixelAt(insetX, height - 1 - insetY),
                pixelAt(width - 1 - insetX, height - 1 - insetY),
            ]
            let bgR = corners.map(\.0).sorted()[1]
            let bgG = corners.map(\.1).sorted()[1]
            let bgB = corners.map(\.2).sorted()[1]
            for idx in stride(from: 0, to: pixels.count, by: 4) {
                let diff = abs(Int(pixels[idx]) - bgR) + abs(Int(pixels[idx + 1]) - bgG) + abs(Int(pixels[idx + 2]) - bgB)
                if pixels[idx + 3] > 16 && diff > 24 {
                    inkCount += 1
                }
            }
        }

        let ratio = Double(inkCount) / Double(max(1, totalPixels))
        XCTAssertGreaterThan(
            ratio,
            minRatio,
            "\(context): rendered bitmap appears blank or collapsed (inkRatio=\(String(format: "%.4f", ratio)))",
            file: file,
            line: line
        )
        XCTAssertLessThan(
            ratio,
            maxRatio,
            "\(context): rendered bitmap lacks contrast (inkRatio=\(String(format: "%.4f", ratio)))",
            file: file,
            line: line
        )
        return ratio
    }

    @MainActor
    private func renderSwiftUIView<V: View>(
        _ view: V,
        size: CGSize,
        style: UIUserInterfaceStyle,
        saveTo fileURL: URL? = nil,
        settleMs: UInt64 = 80
    ) async throws -> (image: UIImage, fittingSize: CGSize) {
        let colorScheme: ColorScheme = style == .dark ? .dark : .light
        let root = AnyView(
            view
                .environment(\.colorScheme, colorScheme)
                .frame(width: size.width, height: size.height, alignment: .topLeading)
                .background(style == .dark ? Color(uiColor: .systemBackground) : Color(uiColor: .systemBackground))
        )
        let hosting = UIHostingController(rootView: root)
        hosting.overrideUserInterfaceStyle = style
        hosting.view.backgroundColor = style == .dark ? .black : .white
        let activeScene = UIApplication.shared.connectedScenes
            .compactMap { $0 as? UIWindowScene }
            .first
        let window: UIWindow
        if let activeScene {
            window = UIWindow(windowScene: activeScene)
            window.frame = CGRect(origin: .zero, size: size)
        } else {
            window = UIWindow(frame: CGRect(origin: .zero, size: size))
        }
        window.overrideUserInterfaceStyle = style
        window.backgroundColor = style == .dark ? .black : .white
        window.rootViewController = hosting
        window.isHidden = false
        window.makeKeyAndVisible()
        defer {
            window.isHidden = true
            window.rootViewController = nil
        }

        hosting.view.frame = CGRect(origin: .zero, size: size)
        hosting.view.setNeedsLayout()
        hosting.view.layoutIfNeeded()
        if settleMs > 0 {
            try await Task.sleep(for: .milliseconds(settleMs))
            RunLoop.main.run(until: Date().addingTimeInterval(0.04))
        }
        hosting.view.setNeedsLayout()
        hosting.view.layoutIfNeeded()

        let fittingSize = hosting.sizeThatFits(in: CGSize(width: size.width, height: CGFloat.greatestFiniteMagnitude))
        let format = UIGraphicsImageRendererFormat.default()
        format.scale = 2.0
        let renderer = UIGraphicsImageRenderer(size: size, format: format)
        let image = renderer.image { ctx in
            let drew = hosting.view.drawHierarchy(in: CGRect(origin: .zero, size: size), afterScreenUpdates: true)
            if !drew {
                hosting.view.layer.render(in: ctx.cgContext)
            }
        }
        if let fileURL, let png = image.pngData() {
            try png.write(to: fileURL, options: .atomic)
        }
        return (image, fittingSize)
    }

    private func generateTestPNG(at url: URL, width: Int, height: Int) throws {
        let renderer = UIGraphicsImageRenderer(size: CGSize(width: width, height: height))
        let image = renderer.image { ctx in
            UIColor(red: 0.95, green: 0.96, blue: 0.98, alpha: 1.0).setFill()
            ctx.fill(CGRect(x: 0, y: 0, width: width, height: height))
            UIColor(red: 0.14, green: 0.40, blue: 0.85, alpha: 1.0).setFill()
            ctx.fill(CGRect(x: width / 10, y: height / 6, width: width * 4 / 5, height: height / 3))
            UIColor(red: 0.88, green: 0.28, blue: 0.24, alpha: 1.0).setFill()
            ctx.fill(CGRect(x: width / 5, y: height * 3 / 5, width: width * 3 / 5, height: height / 4))
        }
        try XCTUnwrap(image.pngData()).write(to: url, options: .atomic)
    }

    private func generateTestPDF(at url: URL, title: String, body: String) throws {
        let bounds = CGRect(x: 0, y: 0, width: 612, height: 792)
        let renderer = UIGraphicsPDFRenderer(bounds: bounds)
        let data = renderer.pdfData { ctx in
            ctx.beginPage()
            UIColor.white.setFill()
            ctx.fill(bounds)
            UIColor(red: 0.14, green: 0.36, blue: 0.78, alpha: 1.0).setFill()
            ctx.fill(CGRect(x: 40, y: 40, width: 532, height: 44))
            (title as NSString).draw(
                in: CGRect(x: 52, y: 50, width: 508, height: 30),
                withAttributes: [.font: UIFont.boldSystemFont(ofSize: 18), .foregroundColor: UIColor.white]
            )
            (body as NSString).draw(
                in: CGRect(x: 40, y: 110, width: 532, height: 600),
                withAttributes: [.font: UIFont.systemFont(ofSize: 14), .foregroundColor: UIColor.black]
            )
        }
        try data.write(to: url, options: .atomic)
    }

    private func decodeProjectionPart(_ object: [String: Any]) throws -> IOSConversationProjectionV1.Part {
        let data = try JSONSerialization.data(withJSONObject: object)
        return try JSONDecoder().decode(IOSConversationProjectionV1.Part.self, from: data)
    }

    // MARK: - 9. CJK-in-LaTeX Pixel Verification (Zero Blank / Zero Tofu)

    @MainActor
    func testIOSMathRendererHandlesCJKInLatexWithoutTofu() throws {
        let evidence = try iosEvidenceDirectory()
        XCTAssertTrue(IOSMathRenderer.containsNonLatinMathText(#"S_A = \lambda \cdot S_B + (\text{一小坨残差})"#))
        XCTAssertFalse(IOSMathRenderer.containsNonLatinMathText(#"S_s = \lambda S_t + UV^\top"#))

        let displayImage = try XCTUnwrap(
            IOSMathRenderer.renderCompositeImage(
                latex: #"S_A = \lambda \cdot S_B + (\text{一小坨残差})"#,
                display: true,
                fontSize: 22
            ),
            "iOS CJK display LaTeX must render cleanly"
        )
        XCTAssertGreaterThan(displayImage.size.width, 120)
        XCTAssertGreaterThanOrEqual(displayImage.size.height, 14)
        let displayAspect = displayImage.size.width / max(1, displayImage.size.height)
        XCTAssertGreaterThan(displayAspect, 1.5, "CJK display formula aspect ratio looks collapsed: \(displayImage.size)")
        XCTAssertLessThan(displayAspect, 30.0, "CJK display formula aspect ratio looks distorted: \(displayImage.size)")
        try assertUIImageHasVisibleInk(displayImage, minRatio: 0.02, maxRatio: 0.85, alphaOnly: true, context: "CJK display LaTeX")
        try displayImage.pngData()?.write(to: evidence.appendingPathComponent("ios-cjk-math-display.png"), options: .atomic)

        let subscriptImage = try XCTUnwrap(
            IOSMathRenderer.renderCompositeImage(
                latex: #"\mathcal{L}_{\text{总}} = \mathcal{L}_{\text{主}} + \lambda \mathcal{L}_{\text{正则}}"#,
                display: false,
                fontSize: 17
            ),
            "iOS CJK subscript LaTeX must render cleanly"
        )
        XCTAssertGreaterThan(subscriptImage.size.width, 80)
        XCTAssertGreaterThanOrEqual(subscriptImage.size.height, 12)
        let subAspect = subscriptImage.size.width / max(1, subscriptImage.size.height)
        XCTAssertGreaterThan(subAspect, 1.5)
        XCTAssertLessThan(subAspect, 30.0)
        try assertUIImageHasVisibleInk(subscriptImage, minRatio: 0.02, maxRatio: 0.85, alphaOnly: true, context: "CJK subscript LaTeX")
        try subscriptImage.pngData()?.write(to: evidence.appendingPathComponent("ios-cjk-math-subscript.png"), options: .atomic)
    }

    // MARK: - 10. Bounded Live Thinking Viewport at iPhone (350pt) & iPad (720pt) Widths

    @MainActor
    func testIOSBoundedLiveThinkingViewportAtIPhoneAndIPadWidths() async throws {
        let evidence = try iosEvidenceDirectory()

        func makeMixedReasoning(lines count: Int) -> String {
            (1...count).map { idx in
                "第 \(idx) 行 iOS Thinking line \(idx): analyzing sibling-conditioned delta-rule state transfer 与移动端排版稳定性。"
            }.joined(separator: "\n")
        }

        let r10 = makeMixedReasoning(lines: 10)
        let r200 = makeMixedReasoning(lines: 200)
        let r1500 = makeMixedReasoning(lines: 1500)

        let tail = ChatCanonicalExecutionProcess.liveReasoningTail(r1500)
        XCTAssertTrue(tail.contains("iOS Thinking line 1500"), "iOS liveReasoningTail must roll to trailing line 1500")
        XCTAssertTrue(tail.contains("第 1500 行"), "iOS liveReasoningTail must retain trailing CJK line")
        XCTAssertFalse(tail.contains("line 1:"), "iOS liveReasoningTail must drop early line 1")

        func measureProcessHeight(summary: String, width: CGFloat) throws -> CGFloat {
            let reasoningPart = try decodeProjectionPart([
                "kind": "reasoning",
                "part_id": "r-live-1",
                "revision": 1,
                "state": "running",
                "title": "Thinking",
                "summary": summary,
            ])
            let view = ChatCanonicalExecutionProcess(
                parts: [reasoningPart],
                events: [],
                activities: [],
                isLive: true,
                expanded: .constant(true),
                toolExpanded: { _ in .constant(false) },
                technicalExpanded: { _ in .constant(false) },
                reader: { _ in .constant(nil) }
            )
            .padding(12)
            .frame(width: width, alignment: .topLeading)

            let hosting = UIHostingController(rootView: AnyView(view.environment(\.colorScheme, .dark)))
            hosting.view.frame = CGRect(x: 0, y: 0, width: width, height: 1200)
            hosting.view.setNeedsLayout()
            hosting.view.layoutIfNeeded()
            return hosting.sizeThatFits(in: CGSize(width: width, height: CGFloat.greatestFiniteMagnitude)).height
        }

        for (deviceName, width) in [("iPhone", CGFloat(350)), ("iPad", CGFloat(720))] {
            let h10 = try measureProcessHeight(summary: r10, width: width)
            let h200 = try measureProcessHeight(summary: r200, width: width)
            let h1500 = try measureProcessHeight(summary: r1500, width: width)

            XCTAssertGreaterThan(h10, 60, "\(deviceName): 10-line live thinking collapsed (h=\(h10))")
            XCTAssertLessThanOrEqual(h200, 280, "\(deviceName): 200-line live thinking MUST stay bounded <= 280pt (h=\(h200))")
            XCTAssertLessThanOrEqual(h1500, 280, "\(deviceName): 1500-line live thinking MUST stay bounded <= 280pt (h=\(h1500))")
            XCTAssertLessThanOrEqual(
                abs(h1500 - h200),
                4.0,
                "\(deviceName): live thinking height MUST NOT explode between 200 and 1500 lines (h200=\(h200), h1500=\(h1500))"
            )
        }

        // Visual bitmap audit in Dark & Light at iPhone & iPad sizes
        let livePart = try decodeProjectionPart([
            "kind": "reasoning",
            "part_id": "r-live-visual",
            "revision": 1,
            "state": "running",
            "title": "Thinking",
            "summary": r1500,
        ])
        let processView = ChatCanonicalExecutionProcess(
            parts: [livePart],
            events: [],
            activities: [],
            isLive: true,
            expanded: .constant(true),
            toolExpanded: { _ in .constant(false) },
            technicalExpanded: { _ in .constant(false) },
            reader: { _ in .constant(nil) }
        )
        .padding(16)

        for (label, size) in [("iphone", CGSize(width: 390, height: 320)), ("ipad", CGSize(width: 760, height: 320))] {
            for (styleName, style) in [("dark", UIUserInterfaceStyle.dark), ("light", UIUserInterfaceStyle.light)] {
                let rendered = try await renderSwiftUIView(
                    processView,
                    size: size,
                    style: style,
                    saveTo: evidence.appendingPathComponent("ios-live-thinking-\(label)-\(styleName).png")
                )
                try assertUIImageHasVisibleInk(rendered.image, context: "live-thinking-\(label)-\(styleName)")
            }
        }
    }

    // MARK: - 11. ChatBubble Full Rich Render (iPhone & iPad, Dark & Light) & Right-Sidebar Inspector Routing

    @MainActor
    func testIOSChatBubbleRichRenderAndRightSidebarInspectorRouting() async throws {
        let evidence = try iosEvidenceDirectory()
        let root = try makeTempDirectory("chatbubble-audit")
        let database = root.appendingPathComponent("bubble.db")
        let runtime = try IOSApplicationRuntime(databaseURL: database)
        let container = ServiceContainer(applicationRuntime: runtime)

        let terminal = try JSONDecoder().decode(IOSConversationProjectionV1.Message.self, from: JSONSerialization.data(withJSONObject: [
            "message_id": "failed-turn", "role": "assistant", "state": "failed",
            "created_at_ms": 0, "revision": 1, "parts": [], "error": "Unsupported sampling parameter."
        ]))
        let failure = try XCTUnwrap(IOSConversationProjectionPresenter.message(from: terminal, activeRun: nil))
        XCTAssertEqual(ChatResponseStatusPolicy.failedSummary(for: failure), "Unsupported sampling parameter.")
        XCTAssertTrue(failure.content.isEmpty)

        let pngURL = root.appendingPathComponent("ios-figure.png")
        let pdfURL = root.appendingPathComponent("ios-report.pdf")
        let txtURL = root.appendingPathComponent("ios-notes.txt")
        try generateTestPNG(at: pngURL, width: 480, height: 300)
        try generateTestPDF(at: pdfURL, title: "iOS Inspector PDF", body: "Verified right-sidebar QuickLook inspector preview.")
        try "iOS inspector text fixture line 1\n中文文本预览测试\n".write(to: txtURL, atomically: true, encoding: .utf8)

        let richMarkdown = """
        ## 移动端学术与工程混合渲染审计

        兄弟分支低秩残差恒等式满足 $S_A = \\lambda \\cdot S_B + (\\text{一小坨残差})$，其中缩放系数 $\\lambda = D_s / D_t$。

        $$S_s = \\lambda S_t + UV^\\top$$

        | 平台 | 宽度 | 状态 |
        | --- | ---: | --- |
        | iPhone | 390 pt | 通过 |
        | iPad | 1024 pt | 通过 |

        ```swift
        func residualScale(_ ds: Double, _ dt: Double) -> Double {
            ds / dt
        }
        ```
        """

        let textPart = try decodeProjectionPart([
            "kind": "text",
            "part_id": "p-text-1",
            "revision": 1,
            "markdown": richMarkdown,
            "is_final": true,
        ])
        let pngPart = try decodeProjectionPart([
            "kind": "attachment",
            "part_id": "p-att-png",
            "revision": 1,
            "attachment_id": "att-png",
            "name": "ios-figure.png",
            "mime_type": "image/png",
            "uri": pngURL.absoluteString,
            "operation": "created",
        ])
        let pdfPart = try decodeProjectionPart([
            "kind": "attachment",
            "part_id": "p-att-pdf",
            "revision": 1,
            "attachment_id": "att-pdf",
            "name": "ios-report.pdf",
            "mime_type": "application/pdf",
            "uri": pdfURL.absoluteString,
            "operation": "created",
        ])

        let message = ChatMessage(
            role: .assistant,
            content: richMarkdown,
            canonicalParts: [textPart, pngPart, pdfPart]
        )

        var routedURLs: [URL] = []
        let bubble = ScrollView {
            ChatBubble(
                conversationID: UUID(),
                message: message,
                isLatestAssistant: true,
                isStreaming: false,
                isRetrieving: false,
                pendingHostPermissionRequest: nil,
                onHostPermissionDecision: { _, _ in }
            )
            .padding(16)
        }
        .environmentObject(container)
        .environment(\.iosOpenAttachmentPreview) { url in
            routedURLs.append(url)
        }

        // Measure intrinsic width/height and capture bitmaps at iPhone (390x844) & iPad (1024x768) in Dark & Light modes
        for (deviceName, viewport) in [("iphone", CGSize(width: 390, height: 844)), ("ipad", CGSize(width: 1024, height: 768))] {
            let measureHost = UIHostingController(rootView: AnyView(
                ChatBubble(
                    conversationID: UUID(),
                    message: message,
                    isLatestAssistant: true,
                    isStreaming: false,
                    isRetrieving: false,
                    pendingHostPermissionRequest: nil,
                    onHostPermissionDecision: { _, _ in }
                )
                .padding(16)
                .environmentObject(container)
            ))
            measureHost.view.frame = CGRect(origin: .zero, size: viewport)
            measureHost.view.setNeedsLayout()
            measureHost.view.layoutIfNeeded()
            let measured = measureHost.sizeThatFits(in: CGSize(width: viewport.width, height: CGFloat.greatestFiniteMagnitude))
            XCTAssertGreaterThan(measured.height, 80, "\(deviceName): ChatBubble height collapsed (\(measured.height))")
            XCTAssertLessThanOrEqual(
                measured.width,
                viewport.width + 1.0,
                "\(deviceName): ChatBubble overflowed container width (\(measured.width) > \(viewport.width))"
            )

            for (styleName, style) in [("dark", UIUserInterfaceStyle.dark), ("light", UIUserInterfaceStyle.light)] {
                let rendered = try await renderSwiftUIView(
                    bubble,
                    size: viewport,
                    style: style,
                    saveTo: evidence.appendingPathComponent("ios-chatbubble-\(deviceName)-\(styleName).png"),
                    settleMs: 120
                )
                try assertUIImageHasVisibleInk(rendered.image, context: "chatbubble-\(deviceName)-\(styleName)")
            }
        }

        // Verify right-sidebar inspector routing via \.iosOpenAttachmentPreview across png -> txt -> pdf -> nil
        final class InspectorRouterState: ObservableObject {
            @Published var previewURL: URL? = nil
            @Published var fallbackSheetCount = 0
        }
        struct InspectorRoutingHarness: View {
            @ObservedObject var state: InspectorRouterState
            var body: some View {
                VStack(spacing: 12) {
                    Text("Chat Canvas")
                        .font(.headline)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .environment(\.iosOpenAttachmentPreview) { url in
                    state.previewURL = url
                }
                .inspector(isPresented: Binding(
                    get: { state.previewURL != nil },
                    set: { if !$0 { state.previewURL = nil } }
                )) {
                    if let url = state.previewURL {
                        NavigationStack {
                            ChatAttachmentQuickLook(url: url)
                                .id(url)
                                .navigationTitle(url.lastPathComponent)
                        }
                        .inspectorColumnWidth(min: 320, ideal: 380, max: 520)
                    }
                }
            }
        }

        let routerState = InspectorRouterState()
        let host = UIHostingController(rootView: InspectorRoutingHarness(state: routerState))
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 1024, height: 768))
        window.rootViewController = host
        window.isHidden = false
        window.makeKeyAndVisible()
        defer {
            window.isHidden = true
            window.rootViewController = nil
        }

        // Verify QuickLook coordinator serves each file type accurately and inspector switches cleanly png -> txt -> pdf -> nil
        for fixture in [pngURL, txtURL, pdfURL] {
            let quickLook = ChatAttachmentQuickLook(url: fixture)
            let coordinator = quickLook.makeCoordinator()
            let controller = QLPreviewController()
            XCTAssertEqual(coordinator.numberOfPreviewItems(in: controller), 1)
            XCTAssertEqual(coordinator.previewController(controller, previewItemAt: 0).previewItemURL, fixture)

            routerState.previewURL = fixture
            try await Task.sleep(for: .milliseconds(80))
            RunLoop.main.run(until: Date().addingTimeInterval(0.02))
            XCTAssertEqual(routerState.previewURL, fixture)
            XCTAssertEqual(routerState.fallbackSheetCount, 0, "Inspector preview must not trigger modal sheet fallback")
        }
        routerState.previewURL = nil
        try await Task.sleep(for: .milliseconds(80))
        XCTAssertNil(routerState.previewURL)
    }

    // MARK: - 12. Deterministic Local Mock-HTTP Multi-Turn Streaming, Tool Execution & HTTP 400 Persistence

    private final class IOSMockLLMURLProtocol: URLProtocol {
        nonisolated(unsafe) static var handler: ((URLRequest, Int) -> (Int, [String: String], Data))?
        private static let lock = NSLock()
        private static var callCount = 0

        static func reset() {
            lock.lock()
            callCount = 0
            handler = nil
            lock.unlock()
        }

        override class func canInit(with request: URLRequest) -> Bool {
            request.url?.host == "mock-ios-llm.local"
        }

        override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }

        override func startLoading() {
            Self.lock.lock()
            Self.callCount += 1
            let index = Self.callCount
            let currentHandler = Self.handler
            Self.lock.unlock()

            guard let currentHandler, let url = request.url else {
                client?.urlProtocol(self, didFailWithError: URLError(.badURL))
                return
            }
            let (status, headers, data) = currentHandler(request, index)
            guard let response = HTTPURLResponse(
                url: url,
                statusCode: status,
                httpVersion: "HTTP/1.1",
                headerFields: headers
            ) else {
                client?.urlProtocol(self, didFailWithError: URLError(.cannotParseResponse))
                return
            }
            client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
            client?.urlProtocol(self, didLoad: data)
            client?.urlProtocolDidFinishLoading(self)
        }

        override func stopLoading() {}
    }

    @MainActor
    func testIOSMockHTTPMultiTurnStreamingToolExecutionErrorAndColdReopenPersistence() async throws {
        let root = try makeTempDirectory("ios-mock-http-multiturn")
        let database = root.appendingPathComponent("ios-multiturn.db")
        let conversationID: UUID
        let turn2RunID: String

        IOSMockLLMURLProtocol.reset()
        defer { IOSMockLLMURLProtocol.reset() }

        IOSMockLLMURLProtocol.handler = { request, index in
            if index == 1 {
                // No grant permits returning clipboard data in this conversation.
                let call = #"data: {"id":"ios-permission","choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"clipboard-1","type":"function","function":{"name":"device_clipboard_read","arguments":"{}"}}]},"finish_reason":"tool_calls"}]}"#
                return (200, ["Content-Type": "text/event-stream"], Data((call + "\n\ndata: [DONE]\n\n").utf8))
            } else if index == 2 {
                var body = request.httpBody ?? Data()
                if body.isEmpty, let stream = request.httpBodyStream {
                    stream.open()
                    defer { stream.close() }
                    var buffer = [UInt8](repeating: 0, count: 4096)
                    while true {
                        let count = stream.read(&buffer, maxLength: buffer.count)
                        guard count > 0 else { break }
                        body.append(contentsOf: buffer.prefix(count))
                    }
                }
                let messages = (try? JSONSerialization.jsonObject(with: body) as? [String: Any])?["messages"] as? [[String: Any]]
                let result = messages?.first { $0["role"] as? String == "tool" }
                XCTAssertTrue((result?["content"] as? String)?.contains("permission_denied") == true,
                              "Expected a denied tool result, got \(String(describing: result)) (body size \(body.count))")
                let args = #"{"query":"concise","limit":4}"#.replacingOccurrences(of: "\"", with: "\\\"")
                let sse = [
                    #"data: {"id":"ios-1","object":"chat.completion.chunk","created":1700000101,"model":"ios-mock-model","choices":[{"index":0,"delta":{"role":"assistant","reasoning_content":"先调用 memory_search 检索本地用户偏好记忆。"},"finish_reason":null}]}"#,
                    #"data: {"id":"ios-1","object":"chat.completion.chunk","created":1700000101,"model":"ios-mock-model","choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_ios_mem_1","type":"function","function":{"name":"memory_search","arguments":"\#(args)"}}]},"finish_reason":null}]}"#,
                    #"data: {"id":"ios-1","object":"chat.completion.chunk","created":1700000101,"model":"ios-mock-model","choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}"#,
                    "data: [DONE]",
                ].joined(separator: "\n\n") + "\n\n"
                return (200, ["Content-Type": "text/event-stream"], Data(sse.utf8))
            } else if index == 3 {
                let sse = [
                    #"data: {"id":"ios-2","object":"chat.completion.chunk","created":1700000102,"model":"ios-mock-model","choices":[{"index":0,"delta":{"role":"assistant","reasoning_content":"已拿到记忆检索结果，生成最终回答。"},"finish_reason":null}]}"#,
                    #"data: {"id":"ios-2","object":"chat.completion.chunk","created":1700000102,"model":"ios-mock-model","choices":[{"index":0,"delta":{"content":"已完成本地记忆检索：IOS_MOCK_TURN1_OK"},"finish_reason":null}]}"#,
                    #"data: {"id":"ios-2","object":"chat.completion.chunk","created":1700000102,"model":"ios-mock-model","choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}"#,
                    "data: [DONE]",
                ].joined(separator: "\n\n") + "\n\n"
                return (200, ["Content-Type": "text/event-stream"], Data(sse.utf8))
            } else {
                let errJSON = #"{"error":{"message":"Mock iOS upstream HTTP 400 invalid_request_error","type":"invalid_request_error"}}"#
                return (400, ["Content-Type": "application/json"], Data(errJSON.utf8))
            }
        }

        let sessionConfig = URLSessionConfiguration.ephemeral
        sessionConfig.protocolClasses = [IOSMockLLMURLProtocol.self]
        let mockSession = URLSession(configuration: sessionConfig)
        defer { mockSession.invalidateAndCancel() }

        let provider = OpenAIProvider(
            config: OpenAIProvider.Config(
                baseURL: try XCTUnwrap(URL(string: "https://mock-ios-llm.local/v1")),
                apiKey: "sk-ios-mock-key",
                model: "ios-mock-model",
                wireProtocol: .chatCompletions,
                executionCapabilities: ModelExecutionCapabilities(
                    toolCalls: true,
                    imageInput: false,
                    reasoning: true,
                    samplingParameters: true
                )
            ),
            streamSession: mockSession
        )
        let modelClient = TextAgentModelClient(client: provider)

        do {
            let runtime = try IOSApplicationRuntime(databaseURL: database)
            // Seed a profile memory so memory_search exercises real SQLite recall on isolated DB
            let memoryStore = CanonicalChatMemoryProfileStore(applicationRuntime: runtime)
            _ = try memoryStore.saveMemoryText(
                longTermMemory: "User prefers concise verified summaries.",
                userPreferences: "Keep replies focused.",
                expected: memoryStore.loadProfile()
            )
            // Persist model profile to verify cold reopen config durability
            try runtime.upsertModelProfile(IOSCanonicalModelProfile(
                id: "ios-mock-profile",
                displayName: "iOS Mock LLM",
                provider: "openai",
                modelName: "ios-mock-model",
                runtime: "remote",
                sourceJSON: #"{"baseURL":"https://mock-ios-llm.local/v1","wireProtocol":"chat_completions"}"#,
                parametersJSON: "{}",
                selected: true,
                enabled: true,
                revision: 0,
                createdAtMs: 1_000,
                updatedAtMs: 1_000,
                deletedAtMs: nil
            ))

            let convStore = try LocalConversationStore(applicationRuntime: runtime)
            conversationID = try convStore.createConversation(title: "iOS Mock Multi-Turn", language: "zh-Hans").id
            let convIDStr = conversationID.uuidString
            let hostExecutor = IOSAgentHostExecutor(applicationRuntime: runtime, session: mockSession)
            let config = AgentCoreRuntimeConfig(
                platform: .ios,
                executionMode: .deviceLocal,
                model: "ios-mock-model",
                grantedCapabilities: [.network],
                permissionProfile: .allowAll
            )

            // Turn 1: Streaming reasoning + memory_search tool execution + final text answer
            let turn1Identity = IOSCanonicalAgentTurnIdentity(userMessageID: UUID())
            let turn1App = IOSCanonicalAgentApplication(
                store: runtime,
                descriptor: IOSCanonicalAgentRunDescriptor(
                    conversationID: convIDStr,
                    conversationTitle: "iOS Mock Multi-Turn",
                    identity: turn1Identity,
                    userText: "请先查一下我的记忆偏好，然后回复我。",
                    userContentJSON: nil,
                    contextCheckpointID: nil
                )
            )
            let turn1Plan = try AgentCoreToolCatalog.prepareBoundPlan(
                for: .deviceLocal,
                expectedIdentity: AgentCoreExpectedIdentity(sessionId: convIDStr),
                isForeground: true,
                applicationRuntime: runtime
            )
            XCTAssertFalse(turn1Plan.output.enabledTools.contains { $0.toolId == "delegate_expert" })
            let mainPlan = try AgentCoreToolCatalog.prepareBoundPlan(
                for: .deviceLocal, expectedIdentity: turn1Plan.expectedIdentity, isForeground: true,
                applicationRuntime: runtime, includeExpertTasks: true
            )
            XCTAssertEqual(mainPlan.output.enabledTools.filter { $0.toolId == "delegate_expert" }.count, 1)
            let webTools = Set(["web_search", "web_fetch", "device_github_skill_find", "device_github_skill_install"])
            XCTAssertTrue(webTools.isSubset(of: Set(mainPlan.output.enabledTools.map(\.toolId))))
            XCTAssertTrue(try IOSConversationAccess.policy(convIDStr, runtime: runtime, change: (.web, false)).blockedTools.contains("web_search"))
            let restricted = try AgentCoreToolCatalog.prepareBoundPlan(
                for: .deviceLocal, expectedIdentity: mainPlan.expectedIdentity, isForeground: true, applicationRuntime: runtime
            )
            XCTAssertTrue(webTools.isDisjoint(with: Set(restricted.output.enabledTools.map(\.toolId))))
            let direct = await IOSAgentHostExecutor(applicationRuntime: runtime).executeBridge(
                callId: "stale", toolName: "web_search", capability: .network, arguments: .object([:]), grant: nil, sessionId: convIDStr)
            XCTAssertTrue(direct.isError)
            XCTAssertEqual(direct.output.objectFields?["error"]?.stringScalar, String(localized: "chat.access.denied"))
            XCTAssertFalse(try IOSConversationAccess.policy(UUID().uuidString, runtime: runtime).blockedTools.contains("web_search"))
            XCTAssertFalse(try IOSConversationAccess.policy(convIDStr, runtime: runtime, change: (.web, true)).blockedTools.contains("web_search"))
            let coordinator1 = DeviceAgentCoordinator(
                modelClient: modelClient,
                hostExecutor: hostExecutor,
                toolPlan: turn1Plan,
                modelSupportsToolCalls: true,
                canonicalApplication: turn1App
            )

            var turn1Completed: IOSRunResult?
            for try await event in await coordinator1.start(
                sessionId: convIDStr,
                input: "请先查一下我的记忆偏好，然后回复我。",
                history: [],
                turnIdentity: turn1Identity,
                config: config
            ) {
                if case .completed(let result) = event {
                    turn1Completed = result
                }
            }
            let result1 = try XCTUnwrap(turn1Completed, "Turn 1 must emit .completed")
            XCTAssertEqual(result1.value.kind, .answered, "Turn 1 must terminate with .answered")
            let midProjection = try runtime.loadConversationProjectionV1(id: convIDStr)
            let turn1Reply = midProjection.messages
                .filter { $0.role == .assistant }
                .flatMap(\.parts)
                .compactMap { part -> String? in
                    if case .text(let t) = part { return t.markdown }
                    return nil
                }
                .joined()
            XCTAssertTrue(turn1Reply.contains("IOS_MOCK_TURN1_OK"), "Turn 1 final content must match mock response: \(turn1Reply)")

            // Turn 2: Upstream HTTP 400 error -> must seal failed run cleanly and persist failure
            let turn2Identity = IOSCanonicalAgentTurnIdentity(userMessageID: UUID())
            turn2RunID = turn2Identity.submissionID
            let turn2App = IOSCanonicalAgentApplication(
                store: runtime,
                descriptor: IOSCanonicalAgentRunDescriptor(
                    conversationID: convIDStr,
                    conversationTitle: "iOS Mock Multi-Turn",
                    identity: turn2Identity,
                    userText: "第二轮触发 400 错误测试。",
                    userContentJSON: nil,
                    contextCheckpointID: nil
                )
            )
            let turn2Plan = try AgentCoreToolCatalog.prepareBoundPlan(
                for: .deviceLocal,
                expectedIdentity: AgentCoreExpectedIdentity(sessionId: convIDStr),
                isForeground: true,
                applicationRuntime: runtime
            )
            let coordinator2 = DeviceAgentCoordinator(
                modelClient: modelClient,
                hostExecutor: hostExecutor,
                toolPlan: turn2Plan,
                modelSupportsToolCalls: true,
                canonicalApplication: turn2App
            )

            var turn2ThrewError = false
            var turn2TerminalFailed = false
            var turn2CompletedResult: IOSRunResult?
            do {
                for try await event in await coordinator2.start(
                    sessionId: convIDStr,
                    input: "第二轮触发 400 错误测试。",
                    history: [
                        AgentCoreMessage(role: "user", content: "请先查一下我的记忆偏好，然后回复我。"),
                        AgentCoreMessage(role: "assistant", content: turn1Reply),
                    ],
                    turnIdentity: turn2Identity,
                    config: config
                ) {
                    if case .coreTurnTerminal(let terminal) = event, terminal.status == .failed {
                        turn2TerminalFailed = true
                    } else if case .completed(let res) = event {
                        turn2CompletedResult = res
                    }
                }
            } catch {
                turn2ThrewError = true
            }
            XCTAssertTrue(
                turn2ThrewError || turn2TerminalFailed || turn2CompletedResult?.value.kind == .failed,
                "Turn 2 HTTP 400 must cleanly surface an error or seal failed terminal status (result=\(String(describing: turn2CompletedResult?.value.kind)))"
            )
        }

        // Cold reopen from the EXACT same temp SQLite DB -> verify full multi-turn transcript, tool/reasoning parts, failed run seal & model profile!
        let reopened = try IOSApplicationRuntime(databaseURL: database)
        let projection = try reopened.loadConversationProjectionV1(id: conversationID.uuidString)
        XCTAssertGreaterThanOrEqual(projection.messages.count, 3, "Cold reopen must retain Turn 1 user/assistant and Turn 2 user messages")
        XCTAssertEqual(projection.messages.filter { $0.role == .user }.count, 2, "Cold reopen must retain both user turns")

        let assistantMessages = projection.messages.filter { $0.role == .assistant }
        XCTAssertGreaterThanOrEqual(assistantMessages.count, 1)
        let firstAssistant = assistantMessages[0]
        XCTAssertEqual(firstAssistant.state, .completed)
        let firstAssistantTexts = firstAssistant.parts.compactMap { part -> String? in
            if case .text(let t) = part { return t.markdown }
            return nil
        }.joined()
        XCTAssertTrue(firstAssistantTexts.contains("IOS_MOCK_TURN1_OK"), "Cold reopen must preserve Turn 1 assistant text")
        XCTAssertTrue(
            firstAssistant.parts.contains(where: { if case .tool(let tool) = $0 { return tool.capabilityID == "memory_search" }; return false }),
            "Cold reopen must preserve executed memory_search tool part"
        )
        XCTAssertTrue(
            firstAssistant.parts.contains(where: { if case .reasoning = $0 { return true }; return false }),
            "Cold reopen must preserve streamed reasoning part"
        )

        let turn2Terminal = try reopened.executeAgentCommand(.object([
            "type": .string("canonical_run_terminal"),
            "conversation_id": .string(conversationID.uuidString),
            "run_id": .string(turn2RunID),
        ]))
        let turn2Kind = turn2Terminal.objectFields?["result"]?.objectFields?["value"]?.objectFields?["kind"]
        XCTAssertEqual(turn2Kind, .string("failed"), "Cold reopen must preserve Turn 2 HTTP 400 failed terminal seal in SQLite")

        let persistedModel = try XCTUnwrap(try reopened.modelProfile(id: "ios-mock-profile"))
        XCTAssertEqual(persistedModel.modelName, "ios-mock-model")
    }

    /// Regression test for `Thread 1: EXC_BAD_ACCESS (code=2, address=0x16b60fff8)` main-thread
    /// stack overflow when evaluating `ChatView.body -> chatPrimaryContent -> chatMainContent`
    /// in unoptimized Debug (`-Onone`) builds.
    @MainActor
    func testIOSChatViewMountsAndRelayoutsWithoutMainThreadStackOverflow() async throws {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("nola-ios-chatview-stack-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: dir) }

        let runtime = try IOSApplicationRuntime(databaseURL: dir.appendingPathComponent("nola-v2.db"))
        let container = ServiceContainer(applicationRuntime: runtime)

        let rootView = NavigationStack {
            ChatView()
                .environmentObject(container)
        }

        let phone = try await renderSwiftUIView(
            rootView,
            size: CGSize(width: 390, height: 844),
            style: .dark
        )
        _ = try assertUIImageHasVisibleInk(phone.image, context: "ChatView iPhone dark full mount")

        let pad = try await renderSwiftUIView(
            rootView,
            size: CGSize(width: 1024, height: 768),
            style: .light
        )
        _ = try assertUIImageHasVisibleInk(pad.image, context: "ChatView iPad light full mount")

        // Also mount full MainTabView across all 4 root tabs to guard every root screen's Debug stack frame.
        for tab in [NolaTab.chat, .activity, .information, .settings] {
            let tabImg = try await renderSwiftUIView(
                MainTabView(initialTab: tab).environmentObject(container),
                size: CGSize(width: 390, height: 844),
                style: .dark
            )
            _ = try assertUIImageHasVisibleInk(tabImg.image, context: "MainTabView(\(tab.rawValue)) iPhone dark mount")
        }
    }

    func testReasoningProcessStopsSpinningOnceBodyTextFollowsOrCompletes() {
        let runningReasoning = IOSConversationProjectionV1.Part.reasoning(.init(
            partID: "m1:reasoning",
            revision: 1,
            state: .running,
            title: "Thinking",
            summary: "Analyzing the request..."
        ))
        let completedReasoning = IOSConversationProjectionV1.Part.reasoning(.init(
            partID: "m1:reasoning",
            revision: 2,
            state: .completed,
            title: "Thinking",
            summary: "Analyzing the request..."
        ))
        let bodyText = IOSConversationProjectionV1.Part.text(.init(
            partID: "m1:text",
            revision: 2,
            markdown: "Final answer body.",
            isFinal: false,
            review: nil
        ))

        // While reasoning is the trailing running segment, the spinner is live.
        let reasoningOnly = ChatExecutionProcessPolicy.segments([runningReasoning])
        XCTAssertTrue(ChatExecutionProcessPolicy.isSegmentLive(reasoningOnly[0], in: reasoningOnly, runActive: true))

        // Once body text arrives after reasoning (even if the run is still active or reasoning state lagged),
        // the thinking process must stop spinning immediately.
        let withTrailingText = ChatExecutionProcessPolicy.segments([runningReasoning, bodyText])
        XCTAssertEqual(withTrailingText.count, 2)
        XCTAssertFalse(ChatExecutionProcessPolicy.isSegmentLive(withTrailingText[0], in: withTrailingText, runActive: true))

        // Once reasoning itself is completed, it must not spin even if no text segment exists yet.
        let completedOnly = ChatExecutionProcessPolicy.segments([completedReasoning])
        XCTAssertFalse(ChatExecutionProcessPolicy.isSegmentLive(completedOnly[0], in: completedOnly, runActive: true))
    }

    func testMobileWebSearchAndWebFetchCatalogSSRFGuardAndParsers() throws {
        // 1. Catalog exposes web_search, web_fetch, list_experts, and delegate_expert under deviceLocal mode.
        let plan = try AgentCoreToolCatalog.resolvePlan(for: .deviceLocal, isForeground: true)
        let enabledNames = Set(plan.enabledTools.map(\.toolId))
        XCTAssertTrue(enabledNames.contains("web_search"), "web_search must be enabled in deviceLocal mode")
        XCTAssertTrue(enabledNames.contains("web_fetch"), "web_fetch must be enabled in deviceLocal mode")
        XCTAssertTrue(enabledNames.contains("list_experts"), "list_experts must be enabled in deviceLocal mode")
        XCTAssertTrue(enabledNames.contains("delegate_expert"), "delegate_expert must be enabled in deviceLocal mode")

        // Editable expert draft round-trips systemPrompt, allowedTools, and subagentCallable.
        var draft = AppleExpertConfigurationDraft()
        draft.systemPrompt = "Always cite sources."
        draft.toggleTool("web_search")
        draft.toggleTool("web_fetch")
        draft.subagentCallable = true
        let encoded = try draft.applying(to: .object([:]))
        let decoded = try AppleExpertConfigurationDraft(defaults: encoded)
        XCTAssertEqual(decoded.systemPrompt, "Always cite sources.")
        XCTAssertEqual(decoded.allowedTools, ["web_search", "web_fetch"])
        XCTAssertTrue(decoded.subagentCallable)

        // 2. SSRF guard blocks local, private, link-local, CGNAT, and non-HTTP URLs.
        let blocked = [
            "http://localhost/admin",
            "http://127.0.0.1:8080/secret",
            "http://10.0.0.1/internal",
            "http://192.168.1.1/router",
            "http://172.16.0.5/cluster",
            "http://169.254.169.254/latest/meta-data",
            "http://100.64.0.1/cgnat",
            "http://[::1]/loopback",
            "http://[fc00::1]/ula",
            "http://[fe80::1]/linklocal",
            "http://printer.local/",
            "file:///etc/passwd",
        ]
        for raw in blocked {
            XCTAssertThrowsError(try IOSMobileWebGuard.validatePublicURL(raw), "Expected SSRF block for \(raw)")
        }
        XCTAssertEqual(try IOSMobileWebGuard.validatePublicURL("https://example.com/news").host, "example.com")

        // 3. DuckDuckGo HTML & Bing RSS parsers extract clean titles, unwrapped URLs, and snippets.
        let ddgHTML = """
        <a href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fswift.org%2Fblog%2F" class="result__a">Swift &amp; News</a>
        <a class="result__snippet">Official Swift updates.</a>
        """
        let ddgHits = IOSMobileWebGuard.parseDuckDuckGoHTML(ddgHTML, limit: 5)
        XCTAssertEqual(ddgHits.count, 1)
        XCTAssertEqual(ddgHits[0].title, "Swift & News")
        XCTAssertEqual(ddgHits[0].url, "https://swift.org/blog/")
        XCTAssertEqual(ddgHits[0].snippet, "Official Swift updates.")

        let bingXML = """
        <rss><channel><item><title>Nola Release</title><link>https://example.org/nola</link><description>Fast local AI.</description></item></channel></rss>
        """
        let bingHits = IOSMobileWebGuard.parseBingRSS(bingXML, limit: 5)
        XCTAssertEqual(bingHits.count, 1)
        XCTAssertEqual(bingHits[0].url, "https://example.org/nola")

        // 4. HTML extractor strips script/style and bounds output length.
        let page = IOSMobileWebGuard.extractReadableText(
            fromHTML: "<html><head><title>Hello &amp; World</title><style>.x{color:red}</style></head><body><script>evil()</script><p>Main content here.</p></body></html>",
            maxChars: 500
        )
        XCTAssertEqual(page.title, "Hello & World")
        XCTAssertEqual(page.text, "Main content here.")
        XCTAssertFalse(page.truncated)
    }

    func testStreamingDeltaCoalescingAndMarkdownBlockCache() async throws {
        // 1. Coalescer flushes first token immediately, batches burst tokens, preserves order & channel switches.
        let upstream = AsyncThrowingStream<AgentModelEvent, Error> { continuation in
            continuation.yield(.reasoningDelta("Step "))
            continuation.yield(.reasoningDelta("1: "))
            continuation.yield(.reasoningDelta("think"))
            continuation.yield(.textDelta("Hello"))
            continuation.yield(.textDelta(" "))
            continuation.yield(.textDelta("world"))
            continuation.yield(.textDelta("!"))
            continuation.yield(.completed(AgentModelCompletion(
                content: "Hello world!",
                reasoning: "Step 1: think",
                toolCalls: [],
                finishReason: "stop"
            )))
            continuation.finish()
        }
        let coalesced = coalesceStreamingAgentModelEvents(upstream, windowNanoseconds: 65_000_000)
        var reasoning = ""
        var text = ""
        var deltaEvents = 0
        var sawCompleted = false
        for try await event in coalesced {
            switch event {
            case .reasoningDelta(let d):
                reasoning += d
                deltaEvents += 1
            case .textDelta(let d):
                text += d
                deltaEvents += 1
            case .completed:
                sawCompleted = true
            case .toolCallDelta:
                break
            }
        }
        XCTAssertEqual(reasoning, "Step 1: think")
        XCTAssertEqual(text, "Hello world!")
        XCTAssertTrue(sawCompleted)
        XCTAssertLessThan(deltaEvents, 7, "Burst deltas should coalesce into fewer FFI commits")

        // 2. ChatMarkdownBlockCache caches parsed blocks cleanly.
        ChatMarkdownBlockCache.shared.removeAll()
        let sample = "# Title\n\nParagraph with **bold** text."
        let first = ChatMarkdownBlockCache.shared.cachedBlockIDs(for: sample)
        let second = ChatMarkdownBlockCache.shared.cachedBlockIDs(for: sample)
        XCTAssertEqual(first, second)
        XCTAssertFalse(first.isEmpty)
    }

    func testScheduledActionsClockTimeParsing() {
        var utcCalendar = Calendar(identifier: .gregorian)
        utcCalendar.timeZone = TimeZone(secondsFromGMT: 0)!

        var gmtPlus8Calendar = Calendar(identifier: .gregorian)
        gmtPlus8Calendar.timeZone = TimeZone(secondsFromGMT: 8 * 3600)!

        // Plain HH:mm and HH:mm:ss must parse left-to-right (never reading seconds as HH:mm).
        XCTAssertEqual(ScheduledActionsView.clockTime(from: "08:15", calendar: gmtPlus8Calendar)?.0, 8)
        XCTAssertEqual(ScheduledActionsView.clockTime(from: "08:15", calendar: gmtPlus8Calendar)?.1, 15)
        XCTAssertEqual(ScheduledActionsView.clockTime(from: "08:15:00", calendar: gmtPlus8Calendar)?.0, 8)
        XCTAssertEqual(ScheduledActionsView.clockTime(from: "08:15:00", calendar: gmtPlus8Calendar)?.1, 15)
        XCTAssertEqual(ScheduledActionsView.clockTime(from: "08:15:45", calendar: gmtPlus8Calendar)?.0, 8)
        XCTAssertEqual(ScheduledActionsView.clockTime(from: "08:15:45", calendar: gmtPlus8Calendar)?.1, 15)

        // ISO-8601 timestamps with timezone offsets must NOT match the "+08:00" offset as 08:00.
        let isoOffset = ScheduledActionsView.clockTime(from: "2026-01-10T08:15:00+08:00", calendar: gmtPlus8Calendar)
        XCTAssertEqual(isoOffset?.0, 8)
        XCTAssertEqual(isoOffset?.1, 15)

        let isoOffsetInUTC = ScheduledActionsView.clockTime(from: "2026-01-10T08:15:00+08:00", calendar: utcCalendar)
        XCTAssertEqual(isoOffsetInUTC?.0, 0)
        XCTAssertEqual(isoOffsetInUTC?.1, 15)

        // Fractional seconds ISO-8601.
        let isoFractional = ScheduledActionsView.clockTime(from: "2026-01-10T21:45:30.250+08:00", calendar: gmtPlus8Calendar)
        XCTAssertEqual(isoFractional?.0, 21)
        XCTAssertEqual(isoFractional?.1, 45)

        // Timezone-less ISO-8601 extracts HH:mm after 'T'.
        let isoNoTZ = ScheduledActionsView.clockTime(from: "2026-01-10T07:05:59", calendar: utcCalendar)
        XCTAssertEqual(isoNoTZ?.0, 7)
        XCTAssertEqual(isoNoTZ?.1, 5)

        // Date-only or out-of-range times must return nil.
        XCTAssertNil(ScheduledActionsView.clockTime(from: "2026-01-10", calendar: utcCalendar))
        XCTAssertNil(ScheduledActionsView.clockTime(from: "25:10", calendar: utcCalendar))
        XCTAssertNil(ScheduledActionsView.clockTime(from: "08:60", calendar: utcCalendar))
    }

    @MainActor
    func testHostPermissionSessionQueuesConcurrentRequestWhileSubmitting() async throws {
        let session = IOSHostPermissionSession()
        let conversationID = UUID()
        let requestA = HostAgentPermissionRequest(
            id: "req-a",
            allowConversation: true,
            supportsIntervention: false,
            toolName: "shell",
            argsPreview: "ls",
            match: "ls",
            reason: "Subagent A"
        )
        let requestB = HostAgentPermissionRequest(
            id: "req-b",
            allowConversation: true,
            toolName: "read_file",
            argsPreview: "README.md",
            match: "README.md",
            reason: "Subagent B"
        )

        var wire: [String: Any] = ["id": "host-request", "host_id": "host", "allow_conversation": true,
                                   "args": ["path": "unreviewed"]]
        let incomplete = try XCTUnwrap(WebAgentProvider.permissionRequest(from: wire))
        XCTAssertFalse(incomplete.canApprove)
        XCTAssertTrue(incomplete.argsPreview.isEmpty)
        wire["host_id"] = nil
        XCTAssertFalse(try XCTUnwrap(WebAgentProvider.permissionRequest(from: wire)).canApprove)
        wire["safe_review_text"] = String(repeating: "字", count: 11_000)
        XCTAssertFalse(try XCTUnwrap(WebAgentProvider.permissionRequest(from: wire)).canApprove)
        wire["safe_review_text"] = "Read the project summary"
        XCTAssertTrue(try XCTUnwrap(WebAgentProvider.permissionRequest(from: wire)).canApprove)
        XCTAssertFalse(requestA.allowsIntervention)
        XCTAssertTrue(requestB.allowsIntervention)
        var latestState: IOSHostPermissionSession.State?
        session.onStateChange = { state in
            latestState = state
        }

        var sendACompleted = false
        var sendACancelled = false
        var submittedA: HostAgentPermissionDecision?
        var submittedB: HostAgentPermissionDecision?
        var releaseSendA: CheckedContinuation<Void, Never>?
        var sendAEntered = false

        _ = session.start(
            requestA,
            conversationID: conversationID,
            isCurrent: { true },
            send: { _ in
                sendAEntered = true
                await withTaskCancellationHandler {
                    await withCheckedContinuation { continuation in
                        releaseSendA = continuation
                    }
                } onCancel: {
                    Task { @MainActor in
                        sendACancelled = true
                        releaseSendA?.resume()
                        releaseSendA = nil
                    }
                }
                try Task.checkCancellation()
                sendACompleted = true
            },
            onSubmitted: { decision in submittedA = decision },
            onSubmissionFailure: { _, error in
                XCTFail("Unexpected failure for request A: \(error)")
            }
        )

        // Yield so request A enters waitForDecision and publishes.
        await Task.yield()
        XCTAssertEqual(latestState?.request?.id, "req-a")
        XCTAssertEqual(latestState?.pendingCount, 1)

        session.resolve(requestID: "req-a", decision: .returnToComposer)
        session.resolve(requestID: "req-a", decision: .provideInstruction("Wait"))
        await Task.yield()
        XCTAssertFalse(sendAEntered)
        XCTAssertEqual(latestState?.request?.id, "req-a")

        // User approves A; send(A) is now in-flight (isActiveSubmitting == true).
        session.resolve(requestID: "req-a", decision: .allowOnce)
        for _ in 0..<20 where !sendAEntered {
            await Task.yield()
        }
        XCTAssertTrue(sendAEntered)
        XCTAssertEqual(latestState?.isSubmitting, true)

        // While A's HTTP approval is still in-flight, distinct request B arrives.
        _ = session.start(
            requestB,
            conversationID: conversationID,
            isCurrent: { true },
            send: { _ in },
            onSubmitted: { decision in submittedB = decision },
            onSubmissionFailure: { _, error in
                XCTFail("Unexpected failure for request B: \(error)")
            }
        )
        await Task.yield()

        // A must NOT be cancelled, and B must be queued behind A.
        XCTAssertFalse(sendACancelled, "Incoming distinct request B must not cancel in-flight approval A")
        XCTAssertEqual(latestState?.request?.id, "req-a")
        XCTAssertEqual(latestState?.isSubmitting, true)
        XCTAssertEqual(latestState?.pendingCount, 2)

        // Now complete A's HTTP call; B should promote automatically.
        releaseSendA?.resume()
        releaseSendA = nil
        for _ in 0..<40 where latestState?.request?.id != "req-b" {
            await Task.yield()
        }

        XCTAssertTrue(sendACompleted)
        XCTAssertEqual(submittedA, .allowOnce)
        XCTAssertEqual(latestState?.request?.id, "req-b")
        XCTAssertEqual(latestState?.isSubmitting, false)
        XCTAssertEqual(latestState?.pendingCount, 1)

        // Approve B and confirm it settles cleanly.
        session.resolve(requestID: "req-b", decision: .deny)
        for _ in 0..<40 where submittedB == nil {
            await Task.yield()
        }
        XCTAssertEqual(submittedB, .deny)
        XCTAssertNil(latestState?.request)
        XCTAssertEqual(latestState?.pendingCount, 0)
    }

    func testDraftMentionReconciliationPreservesMentionsAcrossCJKAndAutocorrect() {
        let alice = AppleMainExpertSelectionEntry(agentID: "expert-alice", agentRevision: 1)
        let bob = AppleMainExpertSelectionEntry(agentID: "expert-bob", agentRevision: 2)

        // 1. CJK IME commit after a mention preserves the mention.
        let initialText = "@Alice "
        let initialMentions = [AppleDraftMention(location: 0, label: "@Alice", expert: alice)]
        let afterCJK = IOSDraftMentionReconciler.reconcile(
            mentions: initialMentions,
            oldText: initialText,
            newText: "@Alice 你好世界"
        )
        XCTAssertEqual(afterCJK.count, 1)
        XCTAssertEqual(afterCJK[0].location, 0)
        XCTAssertEqual(afterCJK[0].expert.agentID, "expert-alice")

        for (old, new) in [("😃 @Alice", "😄 @Alice"), ("𠀀 @Alice", "𡀀 @Alice"), ("é @Alice", "e\u{301} @Alice")] {
            guard let edit = IOSDraftMentionReconciler.utf16Edit(from: old, to: new) else {
                return XCTFail("Missing UTF-16 edit")
            }
            let applied = (old as NSString).replacingCharacters(in: edit.range, with: edit.replacement)
            XCTAssertEqual(Array(applied.utf16), Array(new.utf16))
        }

        // 2. CJK insertion BEFORE a mention re-anchors its UTF-16 offset.
        let beforeInsertText = "请 @Alice 看看"
        let beforeInsertMentions = [AppleDraftMention(location: 2, label: "@Alice", expert: alice)]
        let afterPrefixCJK = IOSDraftMentionReconciler.reconcile(
            mentions: beforeInsertMentions,
            oldText: beforeInsertText,
            newText: "请帮忙 @Alice 看看"
        )
        XCTAssertEqual(afterPrefixCJK.count, 1)
        XCTAssertEqual(afterPrefixCJK[0].location, 4)
        XCTAssertNotNil(AppleDraftMention.segments(afterPrefixCJK, in: "请帮忙 @Alice 看看"))

        // 3. iOS autocorrect ("teh" -> "the") before and after a mention preserves it.
        let typoText = "teh @Alice teh"
        let typoMentions = [AppleDraftMention(location: 4, label: "@Alice", expert: alice)]
        let afterAutocorrect1 = IOSDraftMentionReconciler.reconcile(
            mentions: typoMentions,
            oldText: typoText,
            newText: "the @Alice teh"
        )
        XCTAssertEqual(afterAutocorrect1.count, 1)
        XCTAssertEqual(afterAutocorrect1[0].location, 4)

        let afterAutocorrect2 = IOSDraftMentionReconciler.reconcile(
            mentions: afterAutocorrect1,
            oldText: "the @Alice teh",
            newText: "the @Alice the"
        )
        XCTAssertEqual(afterAutocorrect2.count, 1)
        XCTAssertEqual(afterAutocorrect2[0].location, 4)

        // 4. Editing inside one mention drops only that mention while re-anchoring another untouched mention.
        let twoMentionText = "@Alice and @Bob"
        let twoMentions = [
            AppleDraftMention(location: 0, label: "@Alice", expert: alice),
            AppleDraftMention(location: 11, label: "@Bob", expert: bob),
        ]
        let editedFirst = IOSDraftMentionReconciler.reconcile(
            mentions: twoMentions,
            oldText: twoMentionText,
            newText: "@Ali and @Bob"
        )
        XCTAssertEqual(editedFirst.count, 1)
        XCTAssertEqual(editedFirst[0].expert.agentID, "expert-bob")
        XCTAssertEqual(editedFirst[0].location, 9)
        XCTAssertNotNil(AppleDraftMention.segments(editedFirst, in: "@Ali and @Bob"))

        // 5. Clearing all text clears all mentions.
        let cleared = IOSDraftMentionReconciler.reconcile(
            mentions: twoMentions,
            oldText: twoMentionText,
            newText: ""
        )
        XCTAssertTrue(cleared.isEmpty)
    }

    func testInlineMathParserRejectsCurrencyAndParsesValidLatex() {
        // 1. Plain currency prose with two `$` signs must stay plain text.
        let currencyCases = [
            "The hotel costs $250 and the flight is $180.",
            "Price range: $250-$180 per night.",
            "Compare $50 (was $80) before tax.",
            "Between $10 and $20, or $30/$40.",
            "Total $250.50 plus $19.50 shipping equals $270.00.",
            "Budget is 250$–180$ in local currency.",
            "Only one $100 sign here.",
            "Spaces around $ x + y $ are not valid Pandoc inline math.",
            "Inline code `$x + y$` must not become math.",
            "Escaped \\$5 and \\$10 must stay plain text."
        ]
        for sample in currencyCases {
            let tokens = ChatMarkdownInlineMathParser.parse(sample)
            XCTAssertTrue(
                tokens.allSatisfy(\.isPlainText),
                "Expected currency/plain prose to remain plain text, got \(tokens) for: \(sample)"
            )
            XCTAssertEqual(tokens, [.text(sample)])
        }

        // 2. Mixed currency + valid inline math parses ONLY the valid math expression.
        let mixed = "Costs $250, save $180, so $x = 250 - 180$."
        let mixedTokens = ChatMarkdownInlineMathParser.parse(mixed)
        let mixedMath = mixedTokens.compactMap { token -> String? in
            if case .math(let eq) = token { return eq }
            return nil
        }
        XCTAssertEqual(mixedMath, ["x = 250 - 180"])
        let mixedReconstructed = mixedTokens.map { token -> String in
            switch token {
            case .text(let s): return s
            case .math(let m): return "$\(m)$"
            }
        }.joined()
        XCTAssertEqual(mixedReconstructed, mixed)

        // 3. Valid `$ ... $` and `\( ... \)` math parses cleanly.
        let validLatex = "When $a < b$, compute \\(a^2 + b^2 = c^2\\) for $n=1$."
        let validMath = ChatMarkdownInlineMathParser.parse(validLatex).compactMap { token -> String? in
            if case .math(let eq) = token { return eq }
            return nil
        }
        XCTAssertEqual(validMath, ["a < b", "a^2 + b^2 = c^2", "n=1"])
    }

    @MainActor
    func testInlineMathCJKTokenSplittingAndBoundedFlowLayoutWidth() {
        let sample = "质能方程（经典）：$E = mc^2$，表示质量与能量的等价关系。"
        let tokens = ChatMarkdownInlineMathParser.parse(sample)

        // Confirm math is extracted cleanly.
        let mathTokens = tokens.compactMap { token -> String? in
            if case .math(let eq) = token { return eq }
            return nil
        }
        XCTAssertEqual(mathTokens, ["E = mc^2"])

        // Confirm CJK prose is split into multiple wrap-friendly tokens with punctuation attached.
        let textTokens = tokens.compactMap { token -> String? in
            if case .text(let value) = token { return value }
            return nil
        }
        XCTAssertGreaterThan(textTokens.count, 8)
        XCTAssertTrue(textTokens.contains("（经"), "Opening CJK punctuation should attach to following char: \(textTokens)")
        XCTAssertTrue(textTokens.contains("典）："), "Closing CJK punctuation should attach to preceding char: \(textTokens)")
        XCTAssertTrue(textTokens.contains("系。"), "Trailing period should attach to preceding char: \(textTokens)")
        XCTAssertEqual(
            tokens.map { token -> String in
                switch token {
                case .text(let s): return s
                case .math(let m): return "$\(m)$"
                }
            }.joined(),
            sample
        )

        // Confirm ChatInlineFlowLayout wraps long unbroken tokens within maxWidth without horizontal overflow.
        let maxWidth: CGFloat = 240
        let longUnbrokenToken = String(repeating: "超长中文文本测试", count: 8)
        let flowView = ChatInlineFlowLayout(horizontalSpacing: 0, verticalSpacing: 3) {
            Text(longUnbrokenToken).font(.body)
            Text("E = mc^2").font(.body)
            Text("这是一段紧跟在公式后面的很长的中文解释内容，必须在窄屏上自动换行而不能横向裁切。").font(.body)
        }
        .frame(width: maxWidth, alignment: .leading)

        let host = UIHostingController(rootView: flowView)
        let fitted = host.sizeThatFits(in: CGSize(width: maxWidth, height: .greatestFiniteMagnitude))
        XCTAssertLessThanOrEqual(fitted.width, maxWidth + 0.5)
        XCTAssertGreaterThan(fitted.height, 60, "Long CJK + math content should wrap onto multiple lines")
    }

    @MainActor
    func testChatManagerCachesHostPinnedSHA256WithoutStoreReads() throws {
        let root = try makeTempDirectory("host-pin-cache")
        let database = root.appendingPathComponent("pin-cache.db")
        let runtime = try IOSApplicationRuntime(databaseURL: database)
        let container = ServiceContainer(applicationRuntime: runtime)
        let manager = try XCTUnwrap(container.chatManager)

        let testOrigin = "https://host-\(UUID().uuidString.lowercased()).invalid"
        let webModelA = ModelInfo(
            id: "\(ModelSelectionManager.webBackendIdPrefix)host-a",
            name: "Mac Host A",
            source: "web",
            isLocal: false,
            baseURL: testOrigin,
            apiKey: "tok-a",
            tlsCertificateSHA256: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        )
        let webModelB = ModelInfo(
            id: "\(ModelSelectionManager.webBackendIdPrefix)host-b",
            name: "Mac Host B",
            source: "web",
            isLocal: false,
            baseURL: "https://mac-b.local:8443",
            apiKey: "tok-b",
            tlsCertificateSHA256: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
        )
        let cloudModel = ModelInfo(
            id: "cloud-model",
            name: "Cloud Model",
            source: "openai",
            isLocal: false,
            baseURL: "https://api.example.invalid/v1",
            apiKey: "sk-test",
            tlsCertificateSHA256: "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
        )

        let testURL = try XCTUnwrap(URL(string: testOrigin))
        XCTAssertNil(webModelA.resolvedAPIKey, "A copied profile token cannot substitute for a paired credential")
        container.apiKey = "previous-provider-test-key"
        manager.selectModel(webModelA, persistAsDefault: false)
        XCTAssertTrue(container.apiKey.isEmpty, "Switching from a provider to an unpaired host clears the prior provider key")
        XCTAssertTrue(ModelSelectionManager.installEphemeralWebHostCredential(
            token: "paired-test-token", identity: "test-host-identity-001", for: testURL))
        defer { ModelSelectionManager.forgetWebHostIdentity(for: testURL) }
        XCTAssertEqual(webModelA.pairedHostConnection?.token, "paired-test-token")
        XCTAssertNil(webModelB.pairedHostConnection)
        XCTAssertNil(cloudModel.pairedHostConnection)

        ModelSelectionManager.installKeychainBackingForTesting(.init(
            save: { _, _, _ in false }, read: { _, _ in nil }, delete: { _, _ in false }))
        let forgotWithLockedKeychain = ModelSelectionManager.forgetWebHostIdentity(for: testURL)
        ModelSelectionManager.resetKeychainBackingForTesting()
        XCTAssertFalse(forgotWithLockedKeychain)
        XCTAssertNotNil(ModelSelectionManager.pairedWebHostIdentity(for: testURL),
                        "Keep the paired identity available for a retry after token removal fails")

        // Non-web models never expose a pinned host SHA-256.
        XCTAssertNil(ChatManager.hostPinnedSHA256(for: cloudModel))
        XCTAssertEqual(ChatManager.hostPinnedSHA256(for: webModelA), webModelA.tlsCertificateSHA256)

        let convA = UUID()
        let convB = UUID()
        let convCloud = UUID()

        manager.updateCachedHostPinnedSHA256(for: convA, model: webModelA)
        manager.updateCachedHostPinnedSHA256(for: convB, model: webModelB)
        manager.updateCachedHostPinnedSHA256(for: convCloud, model: cloudModel)

        // Detach the conversationStore to prove cachedHostPinnedSHA256 does zero SQLite/FFI reads.
        container.conversationStore = nil

        XCTAssertEqual(manager.cachedHostPinnedSHA256(for: convA), webModelA.tlsCertificateSHA256)
        XCTAssertEqual(manager.cachedHostPinnedSHA256(for: convB), webModelB.tlsCertificateSHA256)
        XCTAssertNil(manager.cachedHostPinnedSHA256(for: convCloud))

        // Selecting a new model on the active conversation updates the cache immediately.
        manager.selectModel(webModelB, persistAsDefault: false)
        XCTAssertEqual(manager.cachedHostPinnedSHA256(for: nil), webModelB.tlsCertificateSHA256)
    }

    func testTimelineAppendedUserMessagePolicyAndDraftRepositoryRemoveAll() throws {
        let convA = UUID()
        let convB = UUID()
        let u1 = ChatMessage(role: .user, content: "First")
        let a1 = ChatMessage(role: .assistant, content: "Reply 1")
        let u2 = ChatMessage(role: .user, content: "Second")
        let a2 = ChatMessage(role: .assistant, content: "")

        // Sending a new user turn (user + placeholder assistant appended together) returns true.
        XCTAssertTrue(
            ChatTimelineMessageMotionPolicy.containsAppendedUserMessage(
                previousConversationID: convA,
                conversationID: convA,
                previous: [u1.id, a1.id],
                current: [u1, a1, u2, a2]
            )
        )

        // Switching conversations does not treat hydrated history as an appended user message.
        XCTAssertFalse(
            ChatTimelineMessageMotionPolicy.containsAppendedUserMessage(
                previousConversationID: convA,
                conversationID: convB,
                previous: [u1.id, a1.id],
                current: [u1, a1, u2, a2]
            )
        )

        // Prepending older history pages does not trigger scroll-to-latest.
        let older = ChatMessage(role: .user, content: "Older")
        XCTAssertFalse(
            ChatTimelineMessageMotionPolicy.containsAppendedUserMessage(
                previousConversationID: convA,
                conversationID: convA,
                previous: [u1.id, a1.id],
                current: [older, u1, a1]
            )
        )

        // Appending only an assistant message respects user's scrolled-up reading position.
        XCTAssertFalse(
            ChatTimelineMessageMotionPolicy.containsAppendedUserMessage(
                previousConversationID: convA,
                conversationID: convA,
                previous: [u1.id],
                current: [u1, a1]
            )
        )

        // FileConversationDraftRepository.removeAll() clears both conversation and unsent drafts.
        let root = try makeTempDirectory("drafts-clear-all")
        let repo = FileConversationDraftRepository(root: root.appendingPathComponent("drafts", isDirectory: true))
        let ownerConv = ConversationComposerDraftStore.Owner.conversation(convA)
        let pendingID = try repo.pendingOwner()
        let ownerUnsent = ConversationComposerDraftStore.Owner.unsent(pendingID)
        try repo.save(.init(text: "Unsent conversation draft"), owner: ownerConv)
        try repo.save(.init(text: "Unsent fresh draft"), owner: ownerUnsent)
        // Wait for async disk saves to flush through serial disk queue before checking.
        XCTAssertEqual(try repo.textPreview(ownerConv), "Unsent conversation draft")
        XCTAssertEqual(try repo.textPreview(ownerUnsent), "Unsent fresh draft")

        let attachment = ChatAttachmentDraft(name: "notes.txt", typeLabel: "text", sizeBytes: 3, extractedContent: "abc")
        let attached = ConversationComposerDraftStore.Draft(text: "ready", attachments: [attachment])
        try repo.save(attached, owner: ownerConv)
        let ticket = try repo.stageSubmission(owner: ownerConv, conversationID: convA, userMessageID: UUID(),
            configurationRevision: nil, draft: attached)
        XCTAssertEqual(try repo.pendingSubmissions(), [ticket])
        let paths = root.appendingPathComponent("drafts/conversation-\(convA.uuidString)")
        XCTAssertTrue(try FileManager.default.contentsOfDirectory(atPath: paths.path).contains { $0.hasPrefix(attachment.id.uuidString) })
        try repo.commitSubmission(ticket)
        try repo.commitSubmission(ticket)
        XCTAssertTrue(try repo.pendingSubmissions().isEmpty)
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: paths.path), ["manifest.json"])
        XCTAssertTrue(try FileManager.default.contentsOfDirectory(atPath: root.appendingPathComponent("drafts/submissions").path).isEmpty)
        // An interrupted mirror keeps its text on disk. Reopening with a working
        // Core retries the dirty revision against the original conversation.
        let runtime = try IOSApplicationRuntime(databaseURL: root.appendingPathComponent("mirror.db"))
        try runtime.createConversation(id: convA.uuidString, title: "", settingsJSON: nil, createdAtMs: 1, updatedAtMs: 1)
        let mirrorRoot = root.appendingPathComponent("mirror-drafts")
        let unavailable = FileConversationDraftRepository(root: mirrorRoot, runtime: { throw IOSApplicationRuntimeError.applicationUnavailable })
        try unavailable.save(.init(text: "recover on reopen"), owner: ownerConv)
        XCTAssertEqual(try unavailable.textPreview(ownerConv), "recover on reopen")
        XCTAssertTrue(try runtime.conversationRuntimeSnapshot(conversationID: convA.uuidString).control.draftText.isEmpty)
        let reopened = FileConversationDraftRepository(root: mirrorRoot, runtime: { runtime })
        XCTAssertEqual(try reopened.load(ownerConv)?.text, "recover on reopen")
        XCTAssertEqual(try runtime.conversationRuntimeSnapshot(conversationID: convA.uuidString).control.draftText, "recover on reopen")
        try repo.removeAll()
        XCTAssertNil(try repo.textPreview(ownerConv))
        XCTAssertNil(try repo.textPreview(ownerUnsent))
    }

    func testIOSApplicationCommandEffectReadOnlyAllowlistCoversCanonicalQueries() {
        let requiredReadOnlyCommands = [
            "chatgpt_plan_status",
            "execution_backends_list",
            "execution_backends_usage",
            "conversation_runtime_snapshot",
            "conversation_control_get",
        ]
        for command in requiredReadOnlyCommands {
            XCTAssertTrue(
                IOSApplicationRuntime.isReadOnlyCommand(type: command, arguments: [:]),
                "IOSApplicationRuntime.isReadOnlyCommand must allow '\(command)'"
            )
        }
        XCTAssertFalse(
            IOSApplicationRuntime.isReadOnlyCommand(type: "conversation_control_patch", arguments: [:]),
            "Mutating command 'conversation_control_patch' must NOT be classified as read-only"
        )
        XCTAssertFalse(
            IOSApplicationRuntime.isReadOnlyCommand(type: "unknown_mutation_command", arguments: [:]),
            "Unknown commands must default to non-read-only"
        )
    }

    func testChatExecutionProcessPolicyLiveHandoffAndHeadingContracts() throws {
        func decodePart(_ json: String) throws -> IOSConversationProjectionV1.Part {
            try JSONDecoder().decode(IOSConversationProjectionV1.Part.self, from: Data(json.utf8))
        }

        let completedReasoning = try decodePart("""
        {"kind":"reasoning","part_id":"p1:reasoning","revision":2,"state":"completed","title":"Thinking","summary":"Checked tool inputs"}
        """)
        let completedTool = try decodePart("""
        {"kind":"tool","part_id":"p1:tool","revision":2,"tool_call_id":"tc1","capability_id":"web_search","execution_source":{"kind":"model"},"state":"completed","title":"Web Search","origin":{"kind":"builtin"},"input":{},"artifacts":[],"affected_resources":[]}
        """)
        let textPart = try decodePart("""
        {"kind":"text","part_id":"p1:text","revision":3,"markdown":"Final answer","is_final":false}
        """)

        let activeHandoffSegments = ChatExecutionProcessPolicy.segments([completedReasoning, completedTool])
        XCTAssertEqual(activeHandoffSegments.count, 1)
        XCTAssertTrue(
            ChatExecutionProcessPolicy.isSegmentLive(activeHandoffSegments[0], in: activeHandoffSegments, runActive: true),
            "Process segment with [completedReasoning, completedTool] must stay live while runActive == true"
        )
        XCTAssertFalse(
            ChatExecutionProcessPolicy.isSegmentLive(activeHandoffSegments[0], in: activeHandoffSegments, runActive: false),
            "Process segment must stop being live once runActive == false"
        )

        let followedByTextSegments = ChatExecutionProcessPolicy.segments([completedReasoning, completedTool, textPart])
        XCTAssertEqual(followedByTextSegments.count, 2)
        XCTAssertFalse(
            ChatExecutionProcessPolicy.isSegmentLive(followedByTextSegments[0], in: followedByTextSegments, runActive: true),
            "Process segment must stop being live once body text follows"
        )

        let heading = ChatExecutionProcessPolicy.heading(
            live: true,
            currentTitle: nil,
            containsTools: true,
            hasReasoning: true
        )
        XCTAssertEqual(
            heading,
            L10n.chatThinkingShort,
            "Live heading with reasoning and tools (no active title) must return L10n.chatThinkingShort"
        )
        XCTAssertNotEqual(heading, "Execution process")
        XCTAssertNotEqual(heading, "执行过程")
    }

    func testModelInfoIsChatGPTPlanClassification() {
        let chatGPTPlanByID = ModelInfo(
            id: "chatgpt-plan:a1b2c3d4e5f6/gpt-5.4",
            name: "GPT-5.4",
            source: "ChatGPT",
            isLocal: false
        )
        XCTAssertTrue(chatGPTPlanByID.isChatGPTPlan)

        let chatGPTPlanByBaseURL = ModelInfo(
            id: "gpt-5.4",
            name: "GPT-5.4",
            source: "ChatGPT",
            isLocal: false,
            baseURL: "chatgpt-plan:a1b2c3d4e5f6"
        )
        XCTAssertTrue(chatGPTPlanByBaseURL.isChatGPTPlan)

        let normalCloudAPI = ModelInfo(
            id: "openai:gpt-5.4",
            name: "GPT-5.4",
            source: "OpenAI",
            isLocal: false,
            baseURL: "https://api.openai.com/v1"
        )
        XCTAssertFalse(normalCloudAPI.isChatGPTPlan)

        let localModel = ModelInfo(
            id: "qwen3.5-0.8b",
            name: "Qwen 3.5 0.8B",
            source: "Local",
            isLocal: true
        )
        XCTAssertFalse(localModel.isChatGPTPlan)
    }

    func testIOSAll9LocalesContainNonEmptyChatGPTModelStrings() throws {
        let repoRoot = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
        let requiredLocales = ["zh-Hans", "zh-Hant", "en", "ja", "ko", "de", "es", "fr", "ru"]
        let requiredKeys = [
            "model.chatgpt.title",
            "model.chatgpt.subtitle",
            "model.chatgpt.sign_in_button",
            "model.chatgpt.pending",
            "model.chatgpt.reopen",
            "model.chatgpt.refresh",
            "model.chatgpt.sign_out",
        ]

        for locale in requiredLocales {
            let stringsURL = repoRoot
                .appendingPathComponent("apps/ios/\(locale).lproj/Localizable.strings")
            let rawDict = NSDictionary(contentsOf: stringsURL) as? [String: String]
            let translations = try XCTUnwrap(
                rawDict,
                "Failed to parse apps/ios/\(locale).lproj/Localizable.strings as property list dictionary"
            )
            for key in requiredKeys {
                let value = try XCTUnwrap(
                    translations[key],
                    "Missing key '\(key)' in apps/ios/\(locale).lproj/Localizable.strings"
                )
                XCTAssertFalse(
                    value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                    "Empty translation for '\(key)' in apps/ios/\(locale).lproj/Localizable.strings"
                )
            }
        }
    }

    func testIOSPermissionReasonLocalizerTranslatesCanonicalReasonsToZhHansWithoutLeakingEnglish() throws {
        let zhHansPath = try XCTUnwrap(
            Bundle.main.path(forResource: "zh-Hans", ofType: "lproj"),
            "zh-Hans.lproj must be bundled in Nola.app"
        )
        let zhHansBundle = try XCTUnwrap(Bundle(path: zhHansPath))

        let cases: [(raw: String, fallbackTool: String, expectedFragment: String)] = [
            ("computer control requires approval", "computer", "桌面控制"),
            ("workspace_auto profile requires approval for desktop control via computer", "computer", "桌面控制"),
            ("workspace_auto profile requires approval for delete_file", "delete_file", "删除文件"),
            ("cautious profile requires approval to overwrite existing file via write_file", "write_file", "覆盖现有文件"),
            ("cautious profile requires approval for bash", "bash", "谨慎模式"),
            ("approval required for edit_file", "edit_file", "谨慎模式"),
            ("workspace_auto profile requires approval for write_file outside workspace", "write_file", "工作区之外"),
            ("workspace_auto profile requires approval for mutating mcp tool github.create_issue", "github.create_issue", "MCP"),
            ("workspace_auto profile requires approval for network tool web_fetch", "web_fetch", "访问网络"),
            ("workspace_auto profile requires approval for destructive git action 'git reset --hard'", "bash", "破坏性 Git"),
            ("workspace_auto profile requires approval for pty_exec", "pty_exec", "谨慎模式"),
            ("dangerous shell command (rm -rf /) requires approval", "bash", "高风险终端命令"),
            ("modifying protected workspace metadata '.git/config' requires approval", "edit_file", "受保护的工作区元数据"),
        ]

        for entry in cases {
            let localized = IOSPermissionReasonLocalizer.localized(
                entry.raw,
                fallbackTool: entry.fallbackTool,
                bundle: zhHansBundle
            )
            XCTAssertTrue(
                localized.contains(entry.expectedFragment),
                "Expected '\(entry.expectedFragment)' in localized zh-Hans reason '\(localized)' for raw '\(entry.raw)'"
            )
            XCTAssertFalse(
                localized.lowercased().contains("cautious profile"),
                "Raw English 'cautious profile' leaked into zh-Hans output: '\(localized)'"
            )
            XCTAssertFalse(
                localized.lowercased().contains("workspace_auto profile"),
                "Raw English 'workspace_auto profile' leaked into zh-Hans output: '\(localized)'"
            )
            XCTAssertFalse(
                localized.lowercased().contains("requires approval"),
                "Raw English 'requires approval' leaked into zh-Hans output: '\(localized)'"
            )
        }
    }

    func testIOSAll9LocalesContainPermissionsAndDataAndPolicyReasonStrings() throws {
        let repoRoot = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
        let requiredLocales = ["zh-Hans", "zh-Hant", "en", "ja", "ko", "de", "es", "fr", "ru"]
        let requiredKeys = [
            "chat.permission.high_risk",
            "chat.permission.copy",
            "chat.permission.copied",
            "policy.reason.cautious_overwrite",
            "policy.reason.cautious_tool",
            "policy.reason.computer_control",
            "policy.reason.dangerous_shell",
            "policy.reason.delete_file",
            "policy.reason.destructive_git",
            "policy.reason.mutating_mcp",
            "policy.reason.network_tool",
            "policy.reason.outside_workspace",
            "policy.reason.protected_metadata",
            "settings.navigation.permissionsAndData",
            "settings.permissions.tab.data_boundary",
            "settings.permissions.tab.tool_permissions",
            "settings.permissions.tab.saved_rules",
            "settings.permissions.tier.local_trusted",
            "settings.permissions.tier.controlled_cloud",
            "settings.permissions.tier.strict_isolated",
            "settings.permissions.pii.auto",
            "settings.permissions.pii.always",
            "settings.permissions.pii.never",
            "settings.permissions.profile.cautious",
            "settings.permissions.profile.workspace_auto",
            "settings.permissions.profile.allow_all",
            "settings.permissions.decision.allow",
            "settings.permissions.decision.ask",
            "settings.permissions.decision.deny",
            "settings.permissions.domain.files",
            "settings.permissions.domain.shell",
            "settings.permissions.domain.network",
            "settings.permissions.domain.mcp",
            "settings.permissions.domain.browser_desktop",
            "settings.permissions.domain.external_agents",
            "settings.permissions.section.trust_tiers",
            "settings.permissions.section.privacy_memory",
            "settings.permissions.section.data_sources",
            "settings.permissions.section.default_profile",
            "settings.permissions.section.domain_matrix",
            "settings.permissions.section.saved_rules",
            "settings.permissions.section.bash_prefixes",
            "settings.permissions.revoke",
            "settings.permissions.clear_all",
            "settings.permissions.add",
            "settings.permissions.remove",
        ]

        for locale in requiredLocales {
            let stringsURL = repoRoot
                .appendingPathComponent("apps/ios/\(locale).lproj/Localizable.strings")
            let rawDict = NSDictionary(contentsOf: stringsURL) as? [String: String]
            let translations = try XCTUnwrap(
                rawDict,
                "Failed to parse apps/ios/\(locale).lproj/Localizable.strings as property list dictionary"
            )
            for key in requiredKeys {
                let value = try XCTUnwrap(
                    translations[key],
                    "Missing key '\(key)' in apps/ios/\(locale).lproj/Localizable.strings"
                )
                XCTAssertFalse(
                    value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                    "Empty translation for '\(key)' in apps/ios/\(locale).lproj/Localizable.strings"
                )
            }
            if locale == "zh-Hans" {
                XCTAssertEqual(translations["chat.permission.high_risk"], "高风险")
                XCTAssertEqual(translations["settings.navigation.permissionsAndData"], "权限与数据")
            }
        }
    }

    func testIOSSecurityPolicyStateDecodesCanonicalSnapshot() throws {
        let json: [String: Any] = [
            "schema_version": 1,
            "data_boundary": [
                "pii_redaction_mode": "always",
                "auto_recall_memory_default": false,
                "retrieval_default": ["mode": "off"],
                "connection_trust_tiers": [
                    "external:codex": "strict_isolated",
                    "local:mlx": "local_trusted",
                ],
                "connections": [
                    [
                        "id": "external:codex",
                        "display_name": "Codex",
                        "endpoint": "",
                        "is_local_or_lan": false,
                        "trust_tier": "strict_isolated",
                        "pii_redacted": true,
                    ],
                ],
                "data_sources": [
                    [
                        "id": "ds-notes",
                        "name": "Notes",
                        "kind": "local_file",
                        "privacy": "allow-cloud-context",
                        "default_enabled": true,
                    ],
                ],
            ],
            "tool_policy": [
                "default_permission_profile": "cautious",
                "enable_local_dev_tools": false,
                "domain_policies": [
                    "files": "ask",
                    "shell": "deny",
                    "network": "allow",
                    "mcp": "ask",
                    "browser_desktop": "deny",
                    "external_agents": "ask",
                ],
            ],
            "saved_rules": [
                "permission_rules": [
                    [
                        "id": "rule:abc123",
                        "action": "allow",
                        "tool_pattern": "bash",
                        "resource_pattern": "git status*",
                        "enabled": true,
                        "source": "user",
                    ],
                ],
                "bash_prefixes": ["git status", "cargo test"],
            ],
        ]
        let data = try JSONSerialization.data(withJSONObject: json)
        let state = try XCTUnwrap(IOSSecurityPolicyState.decode(from: data))
        XCTAssertFalse(state.usingLocalFallback)
        XCTAssertEqual(state.piiRedactionMode, .always)
        XCTAssertFalse(state.memoryAutoRecall)
        XCTAssertFalse(state.retrievalEnabled)
        XCTAssertEqual(state.defaultPermissionProfile, .cautious)
        XCTAssertFalse(state.localDevToolsEnabled)
        XCTAssertEqual(state.domainDecisions[.shell], .deny)
        XCTAssertEqual(state.domainDecisions[.network], .allow)
        XCTAssertEqual(state.domainDecisions[.browserDesktop], .deny)
        XCTAssertEqual(state.connectionTrustTiers.first?.trustTier, .strictIsolated)
        XCTAssertEqual(state.dataSourceDisclosures.first?.allowCloudContext, true)
        XCTAssertEqual(state.savedRules.count, 1)
        XCTAssertEqual(state.savedRules.first?.id, "rule:abc123")
        XCTAssertEqual(state.bashPrefixes, ["git status", "cargo test"])
    }

    // MARK: - Wave 2 Desktop-Parity UX Contracts

    func testIOSExecutionStageClassificationAndZhHansLocalization() throws {
        // Concrete tool names / capability IDs only — never user prompt text.
        XCTAssertEqual(IOSExecutionStage.classify(toolName: "read_file"), .reading)
        XCTAssertEqual(IOSExecutionStage.classify(toolName: "list_dir"), .reading)
        XCTAssertEqual(IOSExecutionStage.classify(toolName: "host.ripgrep"), .searching)
        XCTAssertEqual(IOSExecutionStage.classify(toolName: "glob"), .searching)
        XCTAssertEqual(IOSExecutionStage.classify(toolName: "grep_search"), .searching)
        XCTAssertEqual(IOSExecutionStage.classify(toolName: "git_status"), .git)
        XCTAssertEqual(IOSExecutionStage.classify(toolName: "git_diff"), .git)
        XCTAssertEqual(IOSExecutionStage.classify(toolName: "edit_file"), .editing)
        XCTAssertEqual(IOSExecutionStage.classify(toolName: "write_file"), .editing)
        XCTAssertEqual(IOSExecutionStage.classify(toolName: "apply_patch"), .editing)
        XCTAssertEqual(IOSExecutionStage.classify(toolName: "bash"), .command)
        XCTAssertEqual(IOSExecutionStage.classify(toolName: "run_command"), .command)
        XCTAssertEqual(IOSExecutionStage.classify(toolName: "web_search"), .web)
        XCTAssertEqual(IOSExecutionStage.classify(toolName: "web_fetch"), .web)
        XCTAssertEqual(IOSExecutionStage.classify(toolName: "browser_navigate"), .web)
        XCTAssertEqual(IOSExecutionStage.classify(toolName: "memory_search"), .memory)
        XCTAssertEqual(IOSExecutionStage.classify(toolName: "recall_memory"), .memory)
        XCTAssertEqual(IOSExecutionStage.classify(toolName: "invoke_subagent"), .delegating)
        XCTAssertEqual(IOSExecutionStage.classify(toolName: "delegate_task"), .delegating)
        XCTAssertEqual(IOSExecutionStage.classify(toolName: "context.compacted"), .compacting)
        XCTAssertEqual(IOSExecutionStage.classify(toolName: "compact"), .compacting)
        XCTAssertEqual(IOSExecutionStage.classify(toolName: "compact_context"), .compacting)
        XCTAssertEqual(IOSExecutionStage.classify(toolName: "plan_update"), .analyzing)
        XCTAssertEqual(IOSExecutionStage.classify(toolName: "analyze_code"), .analyzing)
        XCTAssertEqual(IOSExecutionStage.classify(toolName: "unknown_custom_mcp_tool"), .working)

        // Verify real zh-Hans localized output from apps/ios/zh-Hans.lproj
        let repoRoot = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
        let zhHansBundleURL = repoRoot.appendingPathComponent("apps/ios/zh-Hans.lproj")
        let zhHansBundle = try XCTUnwrap(Bundle(url: zhHansBundleURL))

        XCTAssertEqual(IOSExecutionStage.reading.activeNarrative(bundle: zhHansBundle), "正在读取文件…")
        XCTAssertEqual(IOSExecutionStage.searching.activeNarrative(bundle: zhHansBundle), "正在搜索代码…")
        XCTAssertEqual(IOSExecutionStage.git.activeNarrative(bundle: zhHansBundle), "正在检查 Git 状态…")
        XCTAssertEqual(IOSExecutionStage.editing.activeNarrative(bundle: zhHansBundle), "正在修改文件…")
        XCTAssertEqual(IOSExecutionStage.command.activeNarrative(bundle: zhHansBundle), "正在运行命令验证…")
        XCTAssertEqual(IOSExecutionStage.compacting.activeNarrative(bundle: zhHansBundle), "正在压缩上下文…")
        XCTAssertEqual(IOSExecutionStage.analyzing.activeNarrative(bundle: zhHansBundle), "正在分析结果并规划下一步…")
        XCTAssertEqual(IOSExecutionStage.reading.groupHeader(bundle: zhHansBundle), "读取文件")
        XCTAssertEqual(IOSExecutionStage.searching.groupHeader(bundle: zhHansBundle), "搜索代码")
        XCTAssertEqual(IOSExecutionStage.compacting.groupHeader(bundle: zhHansBundle), "上下文压缩")
        XCTAssertEqual(IOSExecutionStage.stepCountLabel(16, bundle: zhHansBundle), "16 步")

        // Completed summary with 2 concrete stages
        let completedStages: [IOSExecutionStage] = Array(repeating: .reading, count: 12) + Array(repeating: .editing, count: 4)
        XCTAssertEqual(
            IOSExecutionStage.collapsedNarrative(
                stages: completedStages,
                activeStage: nil,
                isLive: false,
                hasReasoning: true,
                bundle: zhHansBundle
            ),
            "读取 12 处 · 修改 4 处"
        )

        // Completed summary with >3 stages MUST always preserve .compacting
        let stagesWithCompaction: [IOSExecutionStage] = [.reading, .searching, .editing, .command, .compacting]
        let compactionSummary = IOSExecutionStage.collapsedNarrative(
            stages: stagesWithCompaction,
            activeStage: nil,
            isLive: false,
            hasReasoning: true,
            bundle: zhHansBundle
        )
        XCTAssertTrue(compactionSummary.contains("压缩 1 次"), "Expected .compacting to be preserved in completed summary, got: \(compactionSummary)")

        // Live active tool stage
        XCTAssertEqual(
            IOSExecutionStage.collapsedNarrative(
                stages: [.reading, .command],
                activeStage: .command,
                isLive: true,
                hasReasoning: true,
                bundle: zhHansBundle
            ),
            "正在运行命令验证…"
        )

        // Inter-tool gap (no active tool, completed tools > 0): stay anchored on most recent concrete tool stage
        XCTAssertEqual(
            IOSExecutionStage.collapsedNarrative(
                stages: [.reading, .editing],
                activeStage: nil,
                isLive: true,
                hasReasoning: true,
                hasStartedText: false,
                bundle: zhHansBundle
            ),
            "正在修改文件…"
        )

        // Once text starts streaming after tools, transition to "Drafting reply…"
        XCTAssertEqual(
            IOSExecutionStage.collapsedNarrative(
                stages: [.reading, .editing],
                activeStage: nil,
                isLive: true,
                hasReasoning: true,
                hasStartedText: true,
                bundle: zhHansBundle
            ),
            "正在撰写回复…"
        )
    }

    func testIOSContextRingModelAndCacheHitRateTiers() {
        var detailed = ConversationContextUsage(
            estimatedTokenLimit: 256_000,
            totalTokens: 43_000,
            percentage: 17,
            activeMessageTokens: 25_000,
            sessionMemoryTokens: 3_000,
            longTermMemoryTokens: 2_000,
            userPreferencesTokens: 2_000,
            mcpServersTokens: 4_000,
            uploadedSkillsTokens: 2_000,
            uploadedDocumentsTokens: 3_000,
            supplementalTokens: 2_000,
            activeMessageCount: 12,
            archivedMessageCount: 0,
            sessionMemory: "",
            longTermMemory: "",
            userPreferences: "",
            mcpServers: [],
            uploadedSkills: [],
            uploadedDocuments: [],
            lastCompactedAt: nil,
            suggestionDetails: [],
            suggestions: [],
            coreAction: "none",
            coreArchiveMessageIDs: []
        )
        detailed.hasCommittedTokenTotals = true
        detailed.cacheHitRateBps = 7200
        detailed.cachedInputTokens = 30_960

        let ring = IOSContextRingModel.build(from: detailed)
        XCTAssertEqual(ring.percentage, 17)
        XCTAssertEqual(IOSContextRingModel.compactTokens(ring.totalTokens), "43k")
        XCTAssertEqual(IOSContextRingModel.compactTokens(ring.tokenLimit), "256k")
        XCTAssertEqual(ring.segments.map(\.tokens).reduce(0, +), 43_000)

        let highCache = IOSPromptCacheRatePresentation.build(from: detailed)
        XCTAssertEqual(highCache.tier, .high)
        XCTAssertEqual(highCache.formattedRate, "72%")

        detailed.cacheHitRateBps = 4000
        XCTAssertEqual(IOSPromptCacheRatePresentation.build(from: detailed).tier, .medium)

        detailed.cacheHitRateBps = 1200
        XCTAssertEqual(IOSPromptCacheRatePresentation.build(from: detailed).tier, .low)

        // Fallback breakdown when hasEstimatedBreakdown is false
        var fallback = ConversationContextUsage.withoutBreakdown().replacingTokenTotals(
            usedTokens: 20_000,
            limitTokens: 100_000,
            hasCommittedTokenTotals: true
        )
        let fallbackRing = IOSContextRingModel.build(from: fallback)
        XCTAssertEqual(fallbackRing.segments.map(\.tokens).reduce(0, +), 20_000)
        XCTAssertTrue(fallbackRing.segments.allSatisfy { $0.tokens > 0 })

        fallback.cacheHitRateBps = nil
        fallback.cachedInputTokens = nil
        let emptyCache = IOSPromptCacheRatePresentation.build(from: fallback)
        XCTAssertEqual(emptyCache.tier, .empty)
        XCTAssertEqual(emptyCache.formattedRate, "—")

        // Unreported cache usage (reported_requests == 0) must keep hitRate == nil, NOT 0.0%
        var unreported = detailed
        unreported.cacheHitRateBps = 0
        unreported.cachedInputTokens = 0
        unreported.cacheReportedRequests = 0
        unreported.cacheUnreportedRequests = 2
        let unreportedCache = IOSPromptCacheRatePresentation.build(from: unreported)
        XCTAssertNil(unreportedCache.hitRatePercent)
        XCTAssertEqual(unreportedCache.tier, .empty)
        XCTAssertEqual(unreportedCache.formattedRate, "—")

        // read == 0 && input == 0 must also keep hitRate == nil
        var zeroTotals = ConversationContextUsage.withoutBreakdown()
        zeroTotals.cacheHitRateBps = 0
        zeroTotals.cachedInputTokens = 0
        zeroTotals.cacheInputTokens = 0
        let zeroCache = IOSPromptCacheRatePresentation.build(from: zeroTotals)
        XCTAssertNil(zeroCache.hitRatePercent)
        XCTAssertEqual(zeroCache.tier, .empty)
        XCTAssertEqual(zeroCache.formattedRate, "—")

        // Fallback Double(read) / Double(input) when cacheHitRateBps is nil and input > 0
        var ratioFallback = detailed
        ratioFallback.cacheHitRateBps = nil
        ratioFallback.cacheInputTokens = 20_000
        ratioFallback.cachedInputTokens = 15_000
        ratioFallback.cacheReportedRequests = 1
        let computedCache = IOSPromptCacheRatePresentation.build(from: ratioFallback)
        XCTAssertEqual(computedCache.tier, .high)
        XCTAssertEqual(computedCache.formattedRate, "75%")
    }

    func testIOSWave2NineLocaleKeyCoverage() throws {
        let repoRoot = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
        let requiredLocales = ["en", "zh-Hans", "zh-Hant", "ja", "ko", "de", "es", "fr", "ru"]
        let requiredKeys = [
            "chat.context.ring.segment.system",
            "chat.context.ring.segment.tools",
            "chat.context.ring.segment.memory",
            "chat.context.ring.segment.history",
            "chat.context.cache.card_title",
            "chat.context.cache.hit_ratio_format",
            "chat.context.cache.no_data",
            "chat.execution.steps_count",
            "chat.execution.stage.analyzing.completed",
            "chat.execution.stage.reading.active",
            "chat.execution.stage.searching.active",
            "chat.execution.stage.editing.active",
            "chat.execution.stage.git.active",
            "chat.execution.stage.command.active",
            "chat.execution.stage.web.active",
            "chat.execution.stage.memory.active",
            "chat.execution.stage.delegating.active",
            "chat.execution.stage.compacting.active",
            "chat.execution.stage.analyzing.active",
            "chat.execution.stage.working.active",
            "chat.execution.stage.drafting.active",
            "chat.execution.stage.reading.group",
            "chat.execution.stage.searching.group",
            "chat.execution.stage.editing.group",
            "chat.execution.stage.git.group",
            "chat.execution.stage.command.group",
            "chat.execution.stage.web.group",
            "chat.execution.stage.memory.group",
            "chat.execution.stage.delegating.group",
            "chat.execution.stage.compacting.group",
            "chat.execution.stage.analyzing.group",
            "chat.execution.stage.working.group",
            "chat.execution.stage.reading.completed_count",
            "chat.execution.stage.searching.completed_count",
            "chat.execution.stage.editing.completed_count",
            "chat.execution.stage.git.completed_count",
            "chat.execution.stage.command.completed_count",
            "chat.execution.stage.web.completed_count",
            "chat.execution.stage.memory.completed_count",
            "chat.execution.stage.delegating.completed_count",
            "chat.execution.stage.compacting.completed_count",
            "chat.execution.stage.analyzing.completed_count",
            "chat.execution.stage.working.completed_count",
            "chat.more_settings.permissions_and_data.hint",
            "chat.more_settings.global.header",
            "chat.more_settings.global.footer",
        ]

        for locale in requiredLocales {
            let stringsURL = repoRoot.appendingPathComponent("apps/ios/\(locale).lproj/Localizable.strings")
            let translations = try XCTUnwrap(
                NSDictionary(contentsOf: stringsURL) as? [String: String],
                "Failed to parse apps/ios/\(locale).lproj/Localizable.strings"
            )
            for key in requiredKeys {
                let value = try XCTUnwrap(
                    translations[key],
                    "Missing Wave 2 key '\(key)' in apps/ios/\(locale).lproj/Localizable.strings"
                )
                XCTAssertFalse(
                    value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                    "Empty Wave 2 translation for '\(key)' in apps/ios/\(locale).lproj/Localizable.strings"
                )
            }
            if locale == "zh-Hans" {
                XCTAssertEqual(translations["chat.context.cache.card_title"], "提示词缓存命中率")
                XCTAssertEqual(translations["chat.execution.stage.reading.active"], "正在读取文件…")
                XCTAssertEqual(translations["chat.execution.stage.searching.active"], "正在搜索代码…")
                XCTAssertEqual(translations["chat.execution.stage.compacting.active"], "正在压缩上下文…")
                XCTAssertEqual(translations["chat.execution.stage.drafting.active"], "正在撰写回复…")
            }
        }
    }
}
