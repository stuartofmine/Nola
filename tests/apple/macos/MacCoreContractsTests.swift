// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: High-signal macOS NolaCore FFI & MacApplicationPort contract tests against isolated temp SQLite stores.

import AppKit
import AVFoundation
import Foundation
import Quartz
import SQLite3
import SwiftUI
import XCTest
@testable import Nola

@MainActor
final class MacCoreContractsTests: XCTestCase {
    override func tearDown() {
        MacApplicationServiceSupervisor.shared.stopOwnedProcesses()
        super.tearDown()
    }

    private func makeTempDirectory(_ prefix: String) throws -> URL {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("nola-mac-contracts-\(prefix)-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: dir) }
        return dir
    }

    // MARK: - 1. Unsupported v1 / corrupt store rejection without destroying user data

    func testUnsupportedV1AndCorruptStoreRejectedWithoutDestroyingData() throws {
        let root = try makeTempDirectory("unsupported-store")

        // 1a. Legacy v1 SQLite store (user_version = 1) must be rejected and left untouched.
        let v1DB = root.appendingPathComponent("legacy-v1.db")
        var conn: OpaquePointer?
        XCTAssertEqual(sqlite3_open(v1DB.path, &conn), SQLITE_OK)
        XCTAssertEqual(
            sqlite3_exec(conn, "CREATE TABLE preserved (val TEXT); INSERT INTO preserved VALUES ('keep-v1'); PRAGMA user_version = 1;", nil, nil, nil),
            SQLITE_OK
        )
        sqlite3_close(conn)

        XCTAssertThrowsError(try MacApplicationPort(databaseURL: v1DB))

        // Verify original v1 data is intact and was neither deleted nor silently rewritten.
        var roConn: OpaquePointer?
        XCTAssertEqual(sqlite3_open_v2(v1DB.path, &roConn, SQLITE_OPEN_READONLY, nil), SQLITE_OK)
        defer { sqlite3_close(roConn) }
        var stmt: OpaquePointer?
        XCTAssertEqual(sqlite3_prepare_v2(roConn, "SELECT val FROM preserved;", -1, &stmt, nil), SQLITE_OK)
        defer { sqlite3_finalize(stmt) }
        XCTAssertEqual(sqlite3_step(stmt), SQLITE_ROW)
        XCTAssertEqual(sqlite3_column_text(stmt, 0).map { String(cString: $0) }, "keep-v1")

        // 1b. Future / unknown schema version (user_version = 999) must be rejected.
        let futureDB = root.appendingPathComponent("future-v999.db")
        var futureConn: OpaquePointer?
        XCTAssertEqual(sqlite3_open(futureDB.path, &futureConn), SQLITE_OK)
        XCTAssertEqual(
            sqlite3_exec(futureConn, "CREATE TABLE future_data (val TEXT); INSERT INTO future_data VALUES ('keep-future'); PRAGMA user_version = 999;", nil, nil, nil),
            SQLITE_OK
        )
        sqlite3_close(futureConn)
        XCTAssertThrowsError(try MacApplicationPort(databaseURL: futureDB))
        XCTAssertTrue(FileManager.default.fileExists(atPath: futureDB.path))

        // 1c. Corrupt non-SQLite file must be rejected without deleting or overwriting raw bytes.
        let corruptDB = root.appendingPathComponent("corrupt.db")
        let sentinelBytes = Data("not-a-valid-sqlite-header-keep-intact".utf8)
        try sentinelBytes.write(to: corruptDB, options: .atomic)
        XCTAssertThrowsError(try MacApplicationPort(databaseURL: corruptDB))
        XCTAssertEqual(try Data(contentsOf: corruptDB), sentinelBytes)
    }

    // MARK: - 2. Canonical conversation lifecycle, projection window, and archive backup/restore roundtrip

    func testCanonicalConversationLifecycleProjectionAndArchiveRestoreRoundtrip() async throws {
        let root = try makeTempDirectory("conversation-archive")
        let sourceDB = root.appendingPathComponent("source.db")
        let sourcePort = try MacApplicationPort(databaseURL: sourceDB)
        let sourceRepo = MacCanonicalConversationRepository(store: sourcePort)

        let conversationID = "conv-contract-\(UUID().uuidString.lowercased())"
        let userText = "Summarize quarterly goals for Nola 2.0."
        let assistantText = "Quarterly goals:\n1. Ship unified 8-crate core.\n2. Keep SQLite v2 data safe."

        try sourceRepo.restoreBackupSnapshot([
            MacStoredConversation(
                conversation: MacConversation(
                    id: conversationID,
                    title: "Initial Draft Title",
                    preview: "",
                    updatedAt: .now,
                    isPinned: false,
                    isPersisted: true
                ),
                messages: [
                    MacChatMessage(role: .user, text: userText, createdAt: .now),
                    MacChatMessage(role: .assistant, text: assistantText, createdAt: .now)
                ]
            )
        ])

        // Rename via canonical port and verify projection window reflects messages & new title.
        try sourcePort.renameConversation(
            conversationID,
            title: "Renamed Canonical Title",
            updatedAtMs: Int64(Date().timeIntervalSince1970 * 1_000) + 10
        )
        let metadata = try XCTUnwrap(sourcePort.loadConversationMetadata(conversationID))
        XCTAssertGreaterThan(metadata.revision, 0)
        let summary = try XCTUnwrap(try sourcePort.listConversations().first(where: { $0.id == conversationID }))
        XCTAssertEqual(summary.title, "Renamed Canonical Title")

        let window = try sourcePort.loadConversationWindow(conversationID)
        XCTAssertEqual(window.projection.title, "Renamed Canonical Title")
        let projectedMessages = try MacCanonicalConversationRepository.projectMessages(window)
        XCTAssertEqual(projectedMessages.count, 2)
        XCTAssertEqual(projectedMessages[0].role, .user)
        XCTAssertEqual(projectedMessages[0].text, userText)
        XCTAssertEqual(projectedMessages[1].role, .assistant)
        XCTAssertEqual(projectedMessages[1].text, assistantText)

        // Export canonical conversation into a MacDataBackup JSON archive and restore into a brand-new isolated SQLite DB.
        let exportedCanonical = try XCTUnwrap(try sourcePort.loadConversation(conversationID))
        XCTAssertEqual(exportedCanonical.messages.count, 2)
        let backup = MacDataBackup(
            format: MacDataBackupCodec.format,
            version: MacDataBackupCodec.version,
            exportedAt: .now,
            conversations: [MacBackupConversation(exportedCanonical)],
            activity: [],
            automations: [],
            settings: [],
            productSettings: [],
            webSources: [],
            notifications: []
        )
        let encodedBackup = try MacDataBackupCodec.encode(backup)
        let decodedBackup = try MacDataBackupCodec.decode(encodedBackup)
        XCTAssertEqual(decodedBackup.conversations.count, 1)
        XCTAssertEqual(decodedBackup.conversations[0].canonical.messages.count, 2)

        let restoredDB = root.appendingPathComponent("restored.db")
        let restoredPort = try MacApplicationPort(databaseURL: restoredDB)
        try MacArchiveRestoreWriter.restore(decodedBackup.conversations, port: restoredPort)

        let restoredRepo = MacCanonicalConversationRepository(store: restoredPort)
        let restoredLoaded = try XCTUnwrap(try restoredRepo.load(conversationID: conversationID))
        XCTAssertEqual(restoredLoaded.conversation.title, "Renamed Canonical Title")
        XCTAssertEqual(restoredLoaded.messages.count, 2)
        XCTAssertEqual(restoredLoaded.messages[0].text, userText)
        XCTAssertEqual(restoredLoaded.messages[1].text, assistantText)
    }

    // MARK: - 3. Model profile revision tracking, room/expert CRUD, and automation CRUD

    func testModelProfileRevisionRoomExpertAndAutomationCRUD() throws {
        let root = try makeTempDirectory("domain-crud")
        let database = root.appendingPathComponent("domain.db")
        let port = try MacApplicationPort(databaseURL: database)
        let nowMs = Int64(Date().timeIntervalSince1970 * 1_000)

        // 3a. Model profile persistence & CAS revision tracking
        let profileID = "contract-model-\(UUID().uuidString.lowercased())"
        let initialProfile = MacCanonicalModelProfile(
            id: profileID,
            displayName: "Contract Model",
            provider: "openai",
            modelName: "qwen3.8-flash-next-iq3_s",
            runtime: "remote",
            sourceJSON: #"{"baseURL":"https://models.example.invalid/v1","wireProtocol":"chat_completions"}"#,
            parametersJSON: #"{"temperature":0.2}"#,
            selected: true,
            enabled: true,
            revision: 0,
            createdAtMs: nowMs,
            updatedAtMs: nowMs,
            deletedAtMs: nil
        )
        try port.upsertModelProfile(initialProfile)
        let storedProfile = try XCTUnwrap(try port.modelProfile(profileID))
        XCTAssertEqual(storedProfile.modelName, "qwen3.8-flash-next-iq3_s")
        XCTAssertGreaterThan(storedProfile.revision, 0)

        let updatedProfile = MacCanonicalModelProfile(
            id: storedProfile.id,
            displayName: storedProfile.displayName,
            provider: storedProfile.provider,
            modelName: storedProfile.modelName,
            runtime: storedProfile.runtime,
            sourceJSON: storedProfile.sourceJSON,
            parametersJSON: #"{"temperature":0.6,"maxOutputTokens":2048}"#,
            selected: storedProfile.selected,
            enabled: storedProfile.enabled,
            revision: storedProfile.revision,
            createdAtMs: storedProfile.createdAtMs,
            updatedAtMs: nowMs + 100,
            deletedAtMs: nil
        )
        let nextRevision = try port.configureModelParameters(updatedProfile, expectedRevision: UInt64(storedProfile.revision))
        XCTAssertGreaterThan(nextRevision, UInt64(storedProfile.revision))
        // Stale revision must be rejected.
        XCTAssertThrowsError(try port.configureModelParameters(updatedProfile, expectedRevision: UInt64(storedProfile.revision)))

        // 3b. Room & Expert CRUD
        let roomService = MacAgentRoomService(runtime: port)
        let initialDirectory = try roomService.directory()
        let createdDirectory = try roomService.createAgent(
            name: "Architecture Reviewer",
            description: "Audits Swift & Rust boundaries",
            defaults: .object([:]),
            directory: initialDirectory
        )
        let agent = try XCTUnwrap(createdDirectory.agents.first(where: { $0.name == "Architecture Reviewer" }))
        let updatedDirectory = try roomService.updateAgent(
            agent,
            name: "Senior Architecture Reviewer",
            description: "Audits Swift & Rust FFI contracts",
            availability: "active",
            directory: createdDirectory
        )
        let updatedAgent = try XCTUnwrap(updatedDirectory.agents.first(where: { $0.id == agent.id }))
        XCTAssertEqual(updatedAgent.name, "Senior Architecture Reviewer")

        let room = try roomService.create(title: "Design Review Room")
        let joinedRoom = try roomService.join(agent: updatedAgent, room: room)
        let participant = try XCTUnwrap(joinedRoom.room.participants.first(where: { $0.agentID == updatedAgent.id && $0.active }))
        let deactivatedRoom = try roomService.deactivate(participantID: participant.id, room: joinedRoom)
        XCTAssertFalse(deactivatedRoom.room.participants.contains(where: { $0.id == participant.id && $0.active }))

        // 3c. Automation CRUD with verified canonical readback
        let supportDir = root.appendingPathComponent("Automations")
        let environment = MacAppEnvironment(
            applicationSupportRoot: root.appendingPathComponent("Support"),
            cachesRoot: root.appendingPathComponent("Caches")
        )
        let registry = MacDataSourceRegistry(storeURL: root.appendingPathComponent("registry.json"))
        let webStore = MacWebSourceStore(storeURL: root.appendingPathComponent("web.json"), registry: registry)
        let automationStore = try MacAutomationStore(
            baseDirectory: supportDir,
            launchAgentDirectory: root.appendingPathComponent("LaunchAgents"),
            synchronizeSystemJobs: false,
            appEnvironment: environment,
            authorizationResolver: { _ in true },
            activityStore: MacActivityStore(baseDirectory: root.appendingPathComponent("Activity")),
            completionNotifier: { _, _ in },
            dataSourceRegistry: registry,
            webSourceStore: webStore,
            automationClient: port,
            skillCatalogClient: port
        )
        let spec = MacAutomationExecutionSpec(
            prompt: "Summarize workspace status daily.",
            executionScope: .localWorkspace(root: root.path),
            permissionProfile: "cautious",
            modelSelection: "use_current_default_at_admission",
            contextRefs: [],
            skillRefs: []
        )
        let automation = MacAutomation(
            id: UUID(),
            name: "Daily Status Digest",
            prompt: spec.prompt,
            frequency: .daily,
            weekday: 1,
            hour: 9,
            minute: 30,
            workspacePath: root.path,
            isEnabled: false,
            createdAt: .now,
            contextSources: [],
            executionSpec: spec
        )
        let verified = try automationStore.upsertWithVerification(automation)
        XCTAssertNil(verified.verificationError)
        XCTAssertEqual(try port.listAutomations().count, 1)

        // Cold reopen confirms model profile, expert/room, and automation all persisted to SQLite v2.
        let reopenedPort = try MacApplicationPort(databaseURL: database)
        let reopenedProfile = try XCTUnwrap(try reopenedPort.modelProfile(profileID))
        XCTAssertEqual(UInt64(reopenedProfile.revision), nextRevision)
        XCTAssertTrue(reopenedProfile.parametersJSON.contains("2048"))
        XCTAssertTrue(try reopenedPort.deleteModelProfile(profileID, deletedAtMs: nowMs + 200))
        XCTAssertNil(try reopenedPort.modelProfile(profileID))

        let reopenedRooms = MacAgentRoomService(runtime: reopenedPort)
        XCTAssertTrue(try reopenedRooms.directory().agents.contains(where: { $0.id == updatedAgent.id }))
        XCTAssertEqual(try reopenedRooms.load(id: room.room.id)?.room.title, "Design Review Room")

        XCTAssertEqual(try reopenedPort.listAutomations().first?.name, "Daily Status Digest")
        automationStore.delete(automation)
        XCTAssertTrue(try reopenedPort.listAutomations().isEmpty)
    }

    // MARK: - 4. Daemon UDS latency budget, discovery URL rules, and model connection lifecycle

    func testDaemonUDSLatencyAndModelConnectionLifecycle() throws {
        let root = try makeTempDirectory("uds-latency-and-connections")
        let database = root.appendingPathComponent("connections.db")
        let port = try MacApplicationPort(databaseURL: database)

        // 4a. Shared Anthropic discovery path normalization (root URL vs /v1 vs OpenAI)
        let anthropicRootRequest = try AppleModelCatalogDiscovery.request(
            endpoint: "https://api.anthropic.com",
            wireProtocol: "anthropic",
            secret: "sk-ant-test"
        )
        XCTAssertEqual(anthropicRootRequest.url?.absoluteString, "https://api.anthropic.com/v1/models")
        XCTAssertEqual(anthropicRootRequest.value(forHTTPHeaderField: "anthropic-version"), "2023-06-01")
        XCTAssertEqual(anthropicRootRequest.value(forHTTPHeaderField: "x-api-key"), "sk-ant-test")

        let anthropicV1Request = try AppleModelCatalogDiscovery.request(
            endpoint: "https://api.anthropic.com/v1",
            wireProtocol: "anthropic",
            secret: "sk-ant-test"
        )
        XCTAssertEqual(anthropicV1Request.url?.absoluteString, "https://api.anthropic.com/v1/models")

        let anthropicSubpathRequest = try AppleModelCatalogDiscovery.request(
            endpoint: "https://gateway.example.invalid/anthropic",
            wireProtocol: "anthropic",
            secret: "sk-ant-test"
        )
        XCTAssertEqual(anthropicSubpathRequest.url?.absoluteString, "https://gateway.example.invalid/anthropic/v1/models")

        let openaiRequest = try AppleModelCatalogDiscovery.request(
            endpoint: "https://api.openai.com/v1",
            wireProtocol: "chat_completions",
            secret: "sk-openai-test"
        )
        XCTAssertEqual(openaiRequest.url?.absoluteString, "https://api.openai.com/v1/models")
        XCTAssertEqual(openaiRequest.value(forHTTPHeaderField: "Authorization"), "Bearer sk-openai-test")

        // 4b. UDS latency budget: 30 sequential daemon IPC calls must stay well under 1.5s
        // (catches any regression of a 50ms accept sleep loop).
        _ = try port.listModelProfiles()
        let start = ContinuousClock.now
        for i in 0..<30 {
            if i.isMultiple(of: 2) {
                _ = try port.listModelProfiles()
            } else {
                _ = try port.listConversations()
            }
        }
        let elapsed = ContinuousClock.now - start
        XCTAssertLessThan(
            elapsed,
            .milliseconds(1_500),
            "30 sequential daemon UDS IPC requests took \(elapsed), exceeding 1.5s latency budget"
        )

        // 4c. MacModelConnectionService lifecycle: create -> refresh catalog -> configure enabled -> capability override -> disconnect/reconnect
        let service = MacModelConnectionService(application: port)
        let created = try service.create(
            name: "Contract Gateway",
            endpoint: "https://models.example.invalid/v1",
            wireProtocol: "chat_completions",
            secret: "sk-contract-lifecycle-key"
        )
        XCTAssertTrue(created.document.connection.enabled)
        XCTAssertEqual(created.document.connection.display_name, "Contract Gateway")

        let alphaModel = AppleModelCatalogDiscovery.Model(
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
        let betaModel = AppleModelCatalogDiscovery.Model(
            id: "contract-beta",
            displayName: "Contract Beta",
            modalities: ["text"]
        )
        let catalogEntries: [MacCanonicalJSONValue] = try [alphaModel, betaModel].map {
            try JSONDecoder().decode(MacCanonicalJSONValue.self, from: $0.catalogData(wireProtocol: "chat_completions"))
        }
        let nowMs = Int64(Date().timeIntervalSince1970 * 1_000)
        let refreshed: MacModelConnectionSnapshot = try service.command([
            "type": .string("refresh_connection_catalog"),
            "connection_id": .string(created.id),
            "expected_revision": .signedInteger(created.revision),
            "models": .array(catalogEntries),
            "observed_at_ms": .signedInteger(nowMs),
        ])
        XCTAssertGreaterThan(refreshed.revision, created.revision)
        XCTAssertEqual(refreshed.document.catalog?.models.count, 2)

        // Before any model is enabled (zero canonical `model` records, discovered catalog exists),
        // listModelProfiles(), MacChatModelCatalog.load, and service.loadInventory() must all succeed
        // without DecodingError.keyNotFound ("未能读取数据，因为数据丢失。").
        XCTAssertTrue(try port.listModelProfiles().isEmpty)
        let catalogBeforeEnable = try MacChatModelCatalog.load(application: port)
        XCTAssertFalse(catalogBeforeEnable.entries.contains(where: { $0.option.modelID == "contract-alpha" }))
        let inventoryBeforeEnable = try service.loadInventory()
        XCTAssertEqual(inventoryBeforeEnable.connections.count, 1)
        XCTAssertEqual(inventoryBeforeEnable.connections[0].document.catalog?.models.count, 2)
        XCTAssertTrue(inventoryBeforeEnable.enabledByConnection[created.id]?.isEmpty ?? false)

        let enabledKey = "chat_completions:contract-alpha"
        try service.enable(refreshed, modelIDs: [enabledKey])
        let enabledKeys = try service.enabledModels(connectionID: created.id)
        XCTAssertEqual(enabledKeys, [enabledKey])

        let catalog = try MacChatModelCatalog.load(application: port)
        XCTAssertTrue(catalog.entries.contains(where: {
            $0.option.source == .configured && $0.option.modelID == "contract-alpha"
        }))

        let afterEnable = try XCTUnwrap(try service.connections().first(where: { $0.id == created.id }))
        let targetCatalogModel = try XCTUnwrap(afterEnable.document.catalog?.models.first(where: { $0.model_id == "contract-alpha" }))
        let overrideCaps: MacCanonicalJSONValue = .object([
            "toolCalls": .bool(true),
            "imageInput": .bool(false),
            "reasoning": .bool(true),
            "samplingParameters": .bool(false),
        ])
        let overridden = try service.setCapabilityOverride(
            afterEnable,
            model: targetCatalogModel,
            capabilities: overrideCaps
        )
        XCTAssertGreaterThan(overridden.revision, afterEnable.revision)
        XCTAssertTrue(
            overridden.document.capability_assessments?.contains(where: {
                $0.model_id == "contract-alpha" && $0.user_override != nil
            }) == true,
            "Capability override should be persisted in capability_assessments"
        )

        let disconnected = try service.disconnect(overridden)
        XCTAssertFalse(disconnected.document.connection.enabled)
        XCTAssertEqual(
            disconnected.document.catalog?.models.count,
            2,
            "Disconnecting a connection must preserve its discovered catalog"
        )

        let reconnected = try service.reconnect(disconnected)
        XCTAssertTrue(reconnected.document.connection.enabled)
        XCTAssertEqual(
            reconnected.document.catalog?.models.count,
            2,
            "Reconnecting a connection must preserve its discovered catalog"
        )

        // 4d. Update connection (rename preserves catalog; route change rebinds Keychain secret & resets catalog)
        let renamed = try service.update(
            reconnected,
            name: "Contract Gateway Renamed",
            endpoint: "https://models.example.invalid/v1",
            wireProtocol: "chat_completions"
        )
        XCTAssertEqual(renamed.document.connection.display_name, "Contract Gateway Renamed")
        XCTAssertEqual(renamed.document.catalog?.models.count, 2, "Renaming should preserve discovered catalog")

        let rerouted = try service.update(
            renamed,
            name: "Contract Gateway v2",
            endpoint: "http://192.168.31.18:8081/v1",
            wireProtocol: "responses"
        )
        XCTAssertEqual(rerouted.document.connection.base_url, "http://192.168.31.18:8081/v1")
        XCTAssertEqual(rerouted.document.connection.protocols, ["responses"])
        XCTAssertNil(rerouted.document.catalog, "Changing endpoint/protocol should clear stale catalog")
        let reboundCred = try service.credential(
            connectionID: rerouted.id,
            endpoint: "http://192.168.31.18:8081/v1",
            wireProtocol: "responses"
        )
        XCTAssertEqual(reboundCred.secret, "sk-contract-lifecycle-key", "Keychain secret must be re-bound on endpoint/protocol update")

        // 4e. Delete connection removes connection, linked profiles, and orphan account
        try service.delete(rerouted, deleteAccount: true)
        XCTAssertFalse(
            try service.connections().contains(where: { $0.id == rerouted.id }),
            "Deleted connection must not remain in list_connections"
        )
        let catalogAfterDelete = try MacChatModelCatalog.load(application: port)
        XCTAssertFalse(
            catalogAfterDelete.entries.contains(where: { $0.option.modelID == "contract-alpha" }),
            "Models from deleted connection must be removed from chat catalog"
        )

        // 4f. Verify Nola.app Info.plist permits user-configured HTTP LAN endpoints (ATS)
        let ats = Bundle.main.object(forInfoDictionaryKey: "NSAppTransportSecurity") as? [String: Any]
        XCTAssertEqual(
            ats?["NSAllowsArbitraryLoads"] as? Bool,
            true,
            "Nola.app Info.plist must allow HTTP model endpoints via NSAppTransportSecurity"
        )

        // 4g. Verify AppleModelCatalogDiscovery parses architecture.input_modalities & max_model_len + HTTP errors
        let lanJSON = """
        {"data":[{"id":"qwen3.8-flash-next-iq3_s","max_model_len":262144,"architecture":{"input_modalities":["text","image"]},"supported_parameters":["tools","temperature"]}]}
        """.data(using: .utf8)!
        let okResponse = HTTPURLResponse(url: URL(string: "http://192.168.31.18:8081/v1/models")!, statusCode: 200, httpVersion: nil, headerFields: nil)!
        let parsedLAN = try AppleModelCatalogDiscovery.parse(data: lanJSON, response: okResponse)
        XCTAssertEqual(parsedLAN.count, 1)
        XCTAssertEqual(parsedLAN[0].contextWindow, 262_144)
        XCTAssertEqual(parsedLAN[0].modalities, ["text", "image"])
        XCTAssertEqual(parsedLAN[0].toolCalls, true)

        let unauthResponse = HTTPURLResponse(url: URL(string: "http://192.168.31.18:8081/v1/models")!, statusCode: 401, httpVersion: nil, headerFields: nil)!
        XCTAssertThrowsError(try AppleModelCatalogDiscovery.parse(data: Data(#"{"error":{"message":"Invalid key"}}"#.utf8), response: unauthResponse)) { err in
            XCTAssertTrue(err.localizedDescription.contains("401"), "Expected HTTP 401 in error: \(err.localizedDescription)")
        }

        // 4h. Verify MacDataSourceRegistry.recordValidation skips redundant writes on repeated startup refreshes
        let dsRegistry = MacDataSourceRegistry(storeURL: root.appendingPathComponent("ds-idempotency.json"), applicationPort: port)
        dsRegistry.recordValidation(
            sourceID: "platform:reminders",
            connectorID: "eventkit.reminders",
            readerDescription: "EKEventStore.fetchReminders(incomplete)",
            schemaFields: ["identifier", "title"],
            redactedSample: "{}",
            recordCount: 3,
            maximumAgeMinutes: 15,
            observedAt: .now
        )
        let revAfterFirst = try XCTUnwrap(try port.dataSource(id: "platform:reminders")?.revision)
        for _ in 0..<5 {
            dsRegistry.recordValidation(
                sourceID: "platform:reminders",
                connectorID: "eventkit.reminders",
                readerDescription: "EKEventStore.fetchReminders(incomplete)",
                schemaFields: ["identifier", "title"],
                redactedSample: "{}",
                recordCount: 3,
                maximumAgeMinutes: 15,
                observedAt: .now
            )
        }
        let revAfterRepeat = try XCTUnwrap(try port.dataSource(id: "platform:reminders")?.revision)
        XCTAssertEqual(revAfterFirst, revAfterRepeat, "Repeated unchanged recordValidation calls must not spam SQLite revisions")
    }

    // MARK: - 5. End-to-end subsystem buttons & main-thread IPC contracts

    func testRealEndToEndSubsystemButtonsAndMainThreadContracts() async throws {
        let root = try makeTempDirectory("subsystems-e2e")
        let database = root.appendingPathComponent("subsystems.db")
        let port = try MacApplicationPort(databaseURL: database)
        let nowMs = Int64(Date().timeIntervalSince1970 * 1_000)

        // 5a. Memory Center (MacAgentHostMemoryService / nola memory): create with metadata, revise, verify supersedes & metadata
        let runtime = MacAgentHostRuntime(
            credentialStore: MacAppleChatConfigurationStore(applicationPort: port)
        )
        let initialMemory = try await runtime.createMemory(
            MacAgentHostMemoryDraft(
                scope: "global",
                kind: "preference",
                content: "Prefer concise Swift concurrency audits with concrete line numbers.",
                summary: "Audit style preference",
                tags: ["swift", "review"],
                confidence: 0.87,
                importance: 0.78,
                sensitivity: "normal",
                expiresAt: nil,
                source: "explicit_user_memory_management",
                provenanceKind: "user_stated"
            ),
            databaseURL: database
        )
        XCTAssertEqual(initialMemory.scope, "global")
        XCTAssertEqual(initialMemory.kind, "preference")
        XCTAssertEqual(initialMemory.confidence, 0.87, accuracy: 0.001)
        XCTAssertEqual(initialMemory.provenance.source ?? initialMemory.source, "explicit_user_memory_management")

        let revisedMemory = try await runtime.reviseMemory(
            id: initialMemory.id,
            draft: MacAgentHostMemoryDraft(
                scope: "global",
                kind: "preference",
                content: "Prefer concise Swift & Rust concurrency audits with exact diagnostics.",
                summary: "Updated audit style preference",
                tags: ["swift", "rust", "review"],
                confidence: 0.94,
                importance: 0.85,
                sensitivity: "normal",
                expiresAt: nil,
                source: "explicit_user_memory_management",
                provenanceKind: "user_stated"
            ),
            databaseURL: database
        )
        XCTAssertEqual(revisedMemory.id, initialMemory.id)
        XCTAssertFalse(revisedMemory.supersedes.contains(initialMemory.id))
        XCTAssertEqual(revisedMemory.confidence, 0.94, accuracy: 0.001)
        XCTAssertEqual(revisedMemory.provenance.source ?? revisedMemory.source, "explicit_user_memory_management")

        let listedMemories = try await runtime.listMemoryRecords(databaseURL: database)
        let persistedMemory = try XCTUnwrap(listedMemories.first(where: { $0.id == revisedMemory.id }))
        XCTAssertEqual(persistedMemory.content, "Prefer concise Swift & Rust concurrency audits with exact diagnostics.")
        XCTAssertEqual(persistedMemory.supersedes, revisedMemory.supersedes)
        XCTAssertEqual(persistedMemory.confidence, 0.94, accuracy: 0.001)
        XCTAssertEqual(persistedMemory.provenance.source ?? persistedMemory.source, "explicit_user_memory_management")
        try await runtime.deleteMemory(id: revisedMemory.id, databaseURL: database)
        let afterDeleteMemories = try await runtime.listMemoryRecords(databaseURL: database)
        XCTAssertFalse(afterDeleteMemories.contains(where: { $0.id == revisedMemory.id }))

        // 5b. Automation Next Run + Run History + Activity Center (including waiting conversations)
        let repo = MacCanonicalConversationRepository(store: port)
        let doneConversationID = "conv-done-\(UUID().uuidString.lowercased())"
        let waitingConversationID = "conv-waiting-\(UUID().uuidString.lowercased())"
        try repo.restoreBackupSnapshot([
            MacStoredConversation(
                conversation: MacConversation(
                    id: doneConversationID,
                    title: "Completed Audit Thread",
                    preview: "All checks green.",
                    updatedAt: .now,
                    isPinned: false,
                    isPersisted: true
                ),
                messages: [
                    MacChatMessage(role: .user, text: "Check subsystem contracts.", createdAt: .now),
                    MacChatMessage(role: .assistant, text: "All checks green.", createdAt: .now),
                ]
            ),
            MacStoredConversation(
                conversation: MacConversation(
                    id: waitingConversationID,
                    title: "Waiting Approval Thread",
                    preview: "Waiting on user confirmation.",
                    updatedAt: .now,
                    isPinned: false,
                    isPersisted: true
                ),
                messages: [
                    MacChatMessage(role: .user, text: "Deploy release notes.", createdAt: .now),
                ]
            ),
        ])
        // Mark waitingConversationID as having an open wait in SQLite KV so we verify needs_response: false does not hide it.
        var kvConn: OpaquePointer?
        XCTAssertEqual(sqlite3_open(database.path, &kvConn), SQLITE_OK)
        let waitKey = "open_waits:\(waitingConversationID)"
        let insertSQL = "INSERT OR REPLACE INTO kv (key, value_json, updated_at_ms) VALUES ('\(waitKey)', '[{\"wait_id\":\"w-contract-1\"}]', \(nowMs));"
        XCTAssertEqual(sqlite3_exec(kvConn, insertSQL, nil, nil, nil), SQLITE_OK)
        sqlite3_close(kvConn)

        let appEnv = MacAppEnvironment(
            applicationSupportRoot: root.appendingPathComponent("Support"),
            cachesRoot: root.appendingPathComponent("Caches")
        )
        let registry = MacDataSourceRegistry(storeURL: root.appendingPathComponent("registry.json"), applicationPort: port)
        let webStore = MacWebSourceStore(storeURL: root.appendingPathComponent("web.json"), registry: registry)
        let activityStore = MacActivityStore(baseDirectory: root.appendingPathComponent("Activity"))
        let automationStore = try MacAutomationStore(
            baseDirectory: root.appendingPathComponent("Automations"),
            launchAgentDirectory: root.appendingPathComponent("LaunchAgents"),
            synchronizeSystemJobs: false,
            appEnvironment: appEnv,
            authorizationResolver: { _ in true },
            activityStore: activityStore,
            completionNotifier: { _, _ in },
            dataSourceRegistry: registry,
            webSourceStore: webStore,
            automationClient: port,
            skillCatalogClient: port
        )
        let autoWorkspace = root.appendingPathComponent("auto-workspace", isDirectory: true)
        try FileManager.default.createDirectory(at: autoWorkspace, withIntermediateDirectories: true)
        let autoSpec = MacAutomationExecutionSpec(
            prompt: "Run daily workspace health check.",
            executionScope: .localWorkspace(root: autoWorkspace.path),
            permissionProfile: "cautious",
            modelSelection: "use_current_default_at_admission",
            contextRefs: [],
            skillRefs: []
        )
        let automation = MacAutomation(
            id: UUID(),
            name: "Nightly Contract Check",
            prompt: autoSpec.prompt,
            frequency: .daily,
            weekday: 1,
            hour: 9,
            minute: 15,
            workspacePath: autoWorkspace.path,
            isEnabled: true,
            createdAt: .now,
            contextSources: [],
            executionSpec: autoSpec
        )
        let verifiedAuto = try automationStore.upsertWithVerification(automation)
        XCTAssertNil(verifiedAuto.verificationError)

        // Real query_automation_occurrences -> future Date
        let computedNextRun = try XCTUnwrap(
            automation.computeNextRun(using: port),
            "computeNextRun(using:) should resolve a future occurrence via query_automation_occurrences"
        )
        XCTAssertGreaterThan(computedNextRun, Date(), "computeNextRun should return a future Date")

        let nextRunDeadline = ContinuousClock.now + .seconds(5)
        while automationStore.nextRun(for: automation) == nil && ContinuousClock.now < nextRunDeadline {
            try await Task.sleep(for: .milliseconds(50))
        }
        let cachedNextRun = try XCTUnwrap(automationStore.nextRun(for: automation))
        XCTAssertGreaterThan(cachedNextRun, Date())

        // Trigger runNowAsync and wait for completion (bounded; fails fast when no model is configured in isolated DB)
        await automationStore.runNowAsync(automation)
        let runDeadline = ContinuousClock.now + .seconds(10)
        while automationStore.runningAutomationIDs.contains(automation.id) && ContinuousClock.now < runDeadline {
            try await Task.sleep(for: .milliseconds(50))
        }
        XCTAssertFalse(automationStore.runningAutomationIDs.contains(automation.id))

        let persistedRuns = try port.listAutomationRuns(automationID: automation.id.uuidString.lowercased())
        XCTAssertFalse(persistedRuns.isEmpty, "runNowAsync should persist an automation run in SQLite")

        let automationActivity = try port.listActivity(
            AppleActivityQuery(source: "automation", needs_response: false, query: "", cursor: nil, limit: 50)
        )
        XCTAssertTrue(
            automationActivity.entries.contains(where: { $0.source == "automation" }),
            "list_activity(source: \"automation\") should include the triggered automation run"
        )

        let allActivity = try port.listActivity(
            AppleActivityQuery(source: nil, needs_response: false, query: "", cursor: nil, limit: 50)
        )
        XCTAssertFalse(
            allActivity.entries.contains(where: { $0.conversation_id == doneConversationID }),
            "default list_activity should exclude ordinary idle conversations"
        )
        XCTAssertTrue(
            allActivity.entries.contains(where: { $0.conversation_id == waitingConversationID && $0.needs_response }),
            "list_activity(needs_response: false) must NOT hide waiting conversations"
        )
        let explicitConversations = try port.listActivity(
            AppleActivityQuery(source: "conversation", needs_response: false, query: "", cursor: nil, limit: 50)
        )
        XCTAssertTrue(
            explicitConversations.entries.contains(where: { $0.conversation_id == doneConversationID }),
            "list_activity(source: \"conversation\") preserves 2.0.0 compatibility for explicit conversation queries"
        )
        let waitingOnlyActivity = try port.listActivity(
            AppleActivityQuery(source: nil, needs_response: true, query: "", cursor: nil, limit: 50)
        )
        XCTAssertTrue(
            waitingOnlyActivity.entries.contains(where: { $0.conversation_id == waitingConversationID }),
            "list_activity(needs_response: true) should return waiting conversations"
        )

        // 5c. Extensions (Skills & MCP) CRUD with cold-reopen readback verification
        let skillID = "custom-skill-\(UUID().uuidString.lowercased())"
        let createdSkill = try port.createUserSkill(
            MacCanonicalSkillInput(
                id: skillID,
                source: .user,
                version: "1.0.0",
                displayName: "Contract Audit Skill",
                summary: "Checks API invariants",
                category: "custom",
                instructionsRef: "inline://contract-audit",
                instructionsText: "# Contract Audit\nAlways verify revisions.",
                requiredTools: [],
                defaultMode: .inline,
                enabled: true,
                createdAtMs: nowMs,
                updatedAtMs: nowMs
            )
        )
        XCTAssertTrue(createdSkill.record.enabled)
        let toggledSkill = try port.setSkillEnabled(createdSkill, enabled: false, updatedAtMs: nowMs + 10)
        XCTAssertFalse(toggledSkill.record.enabled)

        let mcpID = "custom-mcp-\(UUID().uuidString.lowercased())"
        let createdMCP = try port.createMCPServer(
            MacCanonicalMCPServerInput(
                id: mcpID,
                displayName: "Contract MCP Server",
                enabled: true,
                configurationJSON: #"{"command":"/usr/bin/true","name":"Contract MCP Server"}"#,
                revision: 0,
                createdAtMs: nowMs,
                updatedAtMs: nowMs,
                deletedAtMs: nil
            )
        )
        XCTAssertTrue(createdMCP.enabled)
        let toggledMCP = try port.configureMCPServer(
            createdMCP,
            displayName: "Contract MCP Server Updated",
            enabled: false,
            configurationJSON: #"{"command":"/usr/bin/true","name":"Contract MCP Server Updated"}"#,
            updatedAtMs: nowMs + 20
        )
        XCTAssertFalse(toggledMCP.enabled)
        XCTAssertEqual(toggledMCP.displayName, "Contract MCP Server Updated")

        // Verify persisted toggle state across a fresh MacApplicationPort reopen
        let reopenedExtPort = try MacApplicationPort(databaseURL: database)
        let reloadedSkillEditor = try XCTUnwrap(try reopenedExtPort.skillEditor(skillID))
        XCTAssertFalse(reloadedSkillEditor.record.enabled)
        let reloadedMCP = try XCTUnwrap(try reopenedExtPort.listMCPServers().first(where: { $0.id == mcpID }))
        XCTAssertFalse(reloadedMCP.enabled)
        XCTAssertEqual(reloadedMCP.displayName, "Contract MCP Server Updated")

        // Delete both and verify readback after reload
        XCTAssertTrue(try reopenedExtPort.deleteUserSkill(reloadedSkillEditor, deletedAtMs: nowMs + 30))
        XCTAssertTrue(try reopenedExtPort.deleteMCPServer(reloadedMCP, deletedAtMs: nowMs + 40))

        let postDeletePort = try MacApplicationPort(databaseURL: database)
        XCTAssertFalse(
            try postDeletePort.listSkills().contains(where: { $0.id == skillID && $0.deletedAtMs == nil }),
            "Deleted user skill must not remain active after reload"
        )
        XCTAssertFalse(
            try postDeletePort.listMCPServers().contains(where: { $0.id == mcpID && $0.deletedAtMs == nil }),
            "Deleted MCP server must not remain active after reload"
        )

        // 5d. Draft Data Source Override on an unsaved draft conversation UUID (no not_found)
        let unsavedDraftConversationID = "draft-\(UUID().uuidString.lowercased())"
        let draftSourceID = MacDataSourceRegistry.platformSourceID("calendar")
        _ = registry.ensureOwnedResource(draftSourceID)
        XCTAssertNotNil(try port.dataSource(id: draftSourceID))
        XCTAssertThrowsError(try port.setDataSourceOverride(conversationID: unsavedDraftConversationID,
            sourceID: "missing-calendar", value: .enabled, updatedAtMs: nowMs + 49))
        XCTAssertTrue(
            try port.setDataSourceOverride(
                conversationID: unsavedDraftConversationID,
                sourceID: draftSourceID,
                value: .enabled,
                updatedAtMs: nowMs + 50
            ),
            "set_conversation_override must succeed on an unsaved draft conversation UUID"
        )
        XCTAssertEqual(
            try port.dataSourceOverride(conversationID: unsavedDraftConversationID, sourceID: draftSourceID),
            .enabled
        )

        // 5e. Edit-and-Resend + Expert Templates (host_expert_template_operation readable_templates)
        let resendOpID = "resend-op-\(UUID().uuidString.lowercased())"
        let targetConversationID = "conv-branch-\(UUID().uuidString.lowercased())"
        let preparedResend = try port.prepareEditedResend(
            ApplePrepareEditedResend(
                operation_id: resendOpID,
                source_conversation_id: doneConversationID,
                source_message_id: "msg-src-1",
                expected_source_revision: 1,
                expected_source_message_revision: 1,
                edited_text: "Updated prompt after edit-and-resend",
                target_conversation_id: targetConversationID,
                title: "Edited Branch Conversation",
                created_at_ms: nowMs + 60
            )
        )
        XCTAssertEqual(preparedResend.run_id, resendOpID)
        XCTAssertEqual(preparedResend.input.target_conversation_id, targetConversationID)
        XCTAssertFalse(preparedResend.user_message_id.isEmpty)
        XCTAssertFalse(preparedResend.assistant_message_id.isEmpty)

        let loadedResend = try XCTUnwrap(
            try port.loadPreparedEditedResend(targetConversationID),
            "load_prepared_edited_resend should read back prepared edited resend"
        )
        XCTAssertEqual(loadedResend.run_id, resendOpID)
        XCTAssertEqual(loadedResend.input.edited_text, "Updated prompt after edit-and-resend")

        struct ReadableTemplatesPayload: Decodable {
            let revision: Int64
            let templates: [MacCanonicalJSONValue]
        }
        let readableTemplates: ReadableTemplatesPayload = try port.executeExpertHost(
            .readableTemplates(authority: .local())
        )
        XCTAssertGreaterThanOrEqual(readableTemplates.revision, 1)
        XCTAssertNotNil(readableTemplates.templates)

        // 5f. Main-thread IPC guard: scheduleReload() & loadInventory() complete asynchronously without blocking
        let presentation = MacDefaultChatModelPresentation(store: .init(application: port))
        let scheduleStart = ContinuousClock.now
        presentation.scheduleReload()
        let scheduleSyncElapsed = ContinuousClock.now - scheduleStart
        XCTAssertLessThan(
            scheduleSyncElapsed,
            .milliseconds(200),
            "scheduleReload() must return immediately on MainActor without synchronous IPC blocking"
        )
        let reloadDeadline = ContinuousClock.now + .seconds(5)
        while presentation.snapshot == nil && presentation.error == nil && ContinuousClock.now < reloadDeadline {
            try await Task.sleep(for: .milliseconds(30))
        }
        XCTAssertNotNil(presentation.snapshot, "scheduleReload() should complete asynchronously with a valid snapshot")
        XCTAssertNil(presentation.error, "scheduleReload() should not surface an error: \(presentation.error ?? "")")

        let connectionService = MacModelConnectionService(application: port)
        let inventory = try await Task.detached(priority: .userInitiated) {
            try connectionService.loadInventory()
        }.value
        XCTAssertEqual(inventory.connections.count, inventory.enabledByConnection.count)
    }

    // MARK: - 6. Strictly two permission modes & /props + OpenRouter reasoning effort discovery

    func testTwoPermissionModesAndPropsReasoningDiscovery() throws {
        // 6a. Strictly two permission modes: cautious and allow_all (no accept_edits).
        XCTAssertEqual(MacPermissionMode.allCases, [.cautious, .allowAll])
        XCTAssertEqual(try MacPermissionMode.configured(nil), .cautious)
        XCTAssertEqual(try MacPermissionMode.configured("cautious"), .cautious)
        XCTAssertEqual(try MacPermissionMode.configured("allow_all"), .allowAll)
        XCTAssertThrowsError(try MacPermissionMode.configured("accept_edits"))

        // 6b. /props URL construction strips /v1 and /models.
        let propsReq = try XCTUnwrap(
            AppleModelCatalogDiscovery.propsRequest(
                endpoint: "http://192.168.31.18:8081/v1",
                secret: "test-key"
            )
        )
        XCTAssertEqual(propsReq.url?.absoluteString, "http://192.168.31.18:8081/props")
        XCTAssertEqual(propsReq.value(forHTTPHeaderField: "Authorization"), "Bearer test-key")

        // 6c. /props enrichment populates reasoning_levels, vision, toolCalls, n_ctx, n_predict.
        let modelsURL = URL(string: "http://192.168.31.18:8081/v1/models")!
        let modelsResp = HTTPURLResponse(url: modelsURL, statusCode: 200, httpVersion: nil, headerFields: nil)!
        let modelsJSON = Data("""
        {
          "object": "list",
          "data": [
            {
              "id": "qwen3.8-flash-next-iq3_s",
              "max_model_len": 262144,
              "architecture": { "input_modalities": ["text", "image"] }
            }
          ]
        }
        """.utf8)
        let parsed = try AppleModelCatalogDiscovery.parse(data: modelsJSON, response: modelsResp)
        XCTAssertEqual(parsed.count, 1)
        XCTAssertTrue(parsed[0].reasoningLevels.isEmpty)

        let propsURL = URL(string: "http://192.168.31.18:8081/props")!
        let propsResp = HTTPURLResponse(url: propsURL, statusCode: 200, httpVersion: nil, headerFields: nil)!
        let propsJSON = Data("""
        {
          "model_alias": "qwen3.8-flash-next-iq3_s",
          "default_generation_settings": { "n_ctx": 262144, "params": { "n_predict": 16384 } },
          "chat_template_caps": {
            "supports_tools": true,
            "supports_tool_calls": true,
            "supports_preserve_reasoning": true
          },
          "modalities": { "vision": true }
        }
        """.utf8)
        let enriched = AppleModelCatalogDiscovery.enrichWithProps(models: parsed, data: propsJSON, response: propsResp)
        XCTAssertEqual(enriched.count, 1)
        XCTAssertEqual(enriched[0].reasoningSupported, true)
        XCTAssertEqual(enriched[0].reasoningLevels, ["none", "low", "medium", "high"])
        XCTAssertEqual(enriched[0].toolCalls, true)
        XCTAssertEqual(enriched[0].outputLimit, 16384)
        XCTAssertEqual(enriched[0].contextWindow, 262144)
        XCTAssertTrue(enriched[0].modalities.contains("image"))

        // 6d. OpenRouter supported_parameters reasoning inference.
        let orURL = URL(string: "https://openrouter.ai/api/v1/models")!
        let orResp = HTTPURLResponse(url: orURL, statusCode: 200, httpVersion: nil, headerFields: nil)!
        let orJSON = Data("""
        {
          "data": [
            {
              "id": "deepseek/deepseek-r1",
              "name": "DeepSeek R1",
              "context_length": 131072,
              "supported_parameters": ["tools", "reasoning", "temperature"]
            }
          ]
        }
        """.utf8)
        let orParsed = try AppleModelCatalogDiscovery.parse(data: orJSON, response: orResp)
        XCTAssertEqual(orParsed.count, 1)
        XCTAssertEqual(orParsed[0].reasoningSupported, true)
        XCTAssertEqual(orParsed[0].reasoningLevels, ["none", "low", "medium", "high"])
        XCTAssertEqual(orParsed[0].toolCalls, true)
        XCTAssertEqual(orParsed[0].samplingParameters, true)

        // 6e. Core refresh_connection_catalog MUST re-sync ALREADY-ENABLED model profiles
        // so clicking "Discover" immediately unlocks reasoning effort in the composer!
        let root = try makeTempDirectory("reasoning-profile-sync")
        let port = try MacApplicationPort(databaseURL: root.appendingPathComponent("reasoning.db"))
        let connService = MacModelConnectionService(application: port)
        let created = try connService.create(
            name: "Props Test Server",
            endpoint: "http://192.168.31.18:8081/v1",
            wireProtocol: "chat_completions",
            secret: ""
        )
        // Step 1: initial catalog without /props (no reasoning) -> enable model
        let initialEntries: [MacCanonicalJSONValue] = try parsed.map {
            try JSONDecoder().decode(MacCanonicalJSONValue.self, from: $0.catalogData(wireProtocol: "chat_completions"))
        }
        let initialCatalog: MacModelConnectionSnapshot = try connService.command([
            "type": .string("refresh_connection_catalog"),
            "connection_id": .string(created.id),
            "expected_revision": .signedInteger(created.revision),
            "models": .array(initialEntries),
            "observed_at_ms": .signedInteger(Int64(Date().timeIntervalSince1970 * 1_000)),
        ])
        let modelKey = try XCTUnwrap(initialCatalog.document.catalog?.models.first?.id)
        try connService.enable(initialCatalog, modelIDs: [modelKey])

        let configStore = MacAppleChatConfigurationStore(applicationPort: port)
        let optionBefore = try XCTUnwrap(
            configStore.configuredModels().first(where: { $0.modelName == "qwen3.8-flash-next-iq3_s" })
        )
        let configBefore = try XCTUnwrap(configStore.load(model: optionBefore.profileID))
        XCTAssertTrue(configBefore.reasoning?.options.isEmpty ?? true)

        // Step 2: re-discover WITH /props enriched models -> profile must re-sync WITHOUT re-toggling!
        let enrichedEntries: [MacCanonicalJSONValue] = try enriched.map {
            try JSONDecoder().decode(MacCanonicalJSONValue.self, from: $0.catalogData(wireProtocol: "chat_completions"))
        }
        let _: MacModelConnectionSnapshot = try connService.command([
            "type": .string("refresh_connection_catalog"),
            "connection_id": .string(created.id),
            "expected_revision": .signedInteger(initialCatalog.revision),
            "models": .array(enrichedEntries),
            "observed_at_ms": .signedInteger(Int64(Date().timeIntervalSince1970 * 1_000) + 10),
        ])

        let optionAfter = try XCTUnwrap(
            configStore.configuredModels().first(where: { $0.modelName == "qwen3.8-flash-next-iq3_s" })
        )
        let loadedConfig = try XCTUnwrap(configStore.load(model: optionAfter.profileID))
        XCTAssertEqual(loadedConfig.reasoning?.control, .effort)
        XCTAssertEqual(loadedConfig.reasoning?.options, ["none", "low", "medium", "high"])
    }

    // MARK: - 7. Math display block promotion and exact typographic baseline alignment

    func testMathBlockParsingAndTypographicBaselineMetrics() throws {
        let md = """
        核心恒等式如下：

        $$S_s = \\lambda S_t + UV^\\top,\\quad \\lambda = D_s/D_t$$

        其中残差宽度为 $p = n_s + n_t$。
        """
        let blocks = MacMarkdownTextParser.parse(md)
        XCTAssertTrue(
            blocks.contains(where: {
                if case .mathBlock(let latex) = $0 {
                    return latex.contains("S_s = \\lambda S_t")
                }
                return false
            }),
            "Standalone $$...$$ equations must be promoted to dedicated .mathBlock blocks: \(blocks)"
        )

        let simple = try XCTUnwrap(MacInlineMarkdownCache.renderMath(latex: "r", display: false))
        let fraction = try XCTUnwrap(MacInlineMarkdownCache.renderMath(latex: "\\frac{D_s}{D_t}", display: false))
        let displayEq = try XCTUnwrap(MacInlineMarkdownCache.renderMath(latex: "S_s = \\lambda S_t + UV^\\top", display: true))
        XCTAssertGreaterThan(
            abs(fraction.baselineOffset),
            abs(simple.baselineOffset) + 2.0,
            "Fractions with deeper descent must get a deeper negative baselineOffset than simple symbols (simple=\(simple.baselineOffset), fraction=\(fraction.baselineOffset))"
        )
        XCTAssertGreaterThan(displayEq.image.size.width, 40)
        XCTAssertGreaterThan(displayEq.image.size.height, 14)
    }

    // MARK: - 8. Quick Look preview lifecycle safety (never assert on dismantle or window close)

    func testQuickLookPreviewLifecycleDoesNotAssertOnDismantleOrWindowClose() throws {
        let root = try makeTempDirectory("quicklook-lifecycle")
        let imageA = root.appendingPathComponent("preview-a.png")
        let imageB = root.appendingPathComponent("preview-b.png")
        let rep = try XCTUnwrap(
            NSBitmapImageRep(
                bitmapDataPlanes: nil,
                pixelsWide: 32,
                pixelsHigh: 32,
                bitsPerSample: 8,
                samplesPerPixel: 4,
                hasAlpha: true,
                isPlanar: false,
                colorSpaceName: .deviceRGB,
                bytesPerRow: 0,
                bitsPerPixel: 0
            )
        )
        let pngData = try XCTUnwrap(rep.representation(using: .png, properties: [:]))
        try pngData.write(to: imageA)
        try pngData.write(to: imageB)

        // 8a. Dismantling a QLPreviewView before it is ever attached to a window
        // (and dismantling it repeatedly) must never trigger QuickLook's
        // `QLPreviewActivatedInternalState` assertion.
        let unattachedView = MacNativeDocumentPreview.makePreview(for: imageA)
        let qlUnattached = try XCTUnwrap(unattachedView as? QLPreviewView)
        XCTAssertFalse(qlUnattached.shouldCloseWithWindow)
        let coordinatorA = MacNativeDocumentPreview.Coordinator()
        MacNativeDocumentPreview.dismantleNSView(qlUnattached, coordinator: coordinatorA)
        MacNativeDocumentPreview.dismantleNSView(qlUnattached, coordinator: coordinatorA)

        // 8b. Closing the hosting window before dismantleNSView runs must not
        // auto-deactivate the QLPreviewView behind SwiftUI's back.
        let windowView = MacNativeDocumentPreview.makePreview(for: imageA)
        let qlWindow = try XCTUnwrap(windowView as? QLPreviewView)
        XCTAssertFalse(qlWindow.shouldCloseWithWindow)
        let coordinatorB = MacNativeDocumentPreview.Coordinator()
        let directWindow = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 320, height: 240),
            styleMask: [.titled, .closable],
            backing: .buffered,
            defer: false
        )
        directWindow.isReleasedWhenClosed = false
        directWindow.contentView = qlWindow
        directWindow.orderBack(nil)
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.1))
        directWindow.close()
        MacNativeDocumentPreview.dismantleNSView(qlWindow, coordinator: coordinatorB)

        // 8c. Right-sidebar inspector preview (`MacCodeReferenceInspector`) mounts & switches
        // image files cleanly without spawning any popup window or asserting on dismantle.
        let windowCountBefore = NSApp.windows.count
        var closedInspector = false
        let inspectorHost = NSHostingView(
            rootView: MacCodeReferenceInspector(
                reference: MacCodeReference(url: imageA, line: nil, column: nil),
                canReadLocally: true,
                close: { closedInspector = true }
            )
        )
        let inspectorWindow = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 380, height: 520),
            styleMask: [.titled, .closable],
            backing: .buffered,
            defer: false
        )
        inspectorWindow.isReleasedWhenClosed = false
        inspectorWindow.contentView = inspectorHost
        inspectorWindow.orderBack(nil)
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.15))
        inspectorHost.rootView = MacCodeReferenceInspector(
            reference: MacCodeReference(url: imageB, line: nil, column: nil),
            canReadLocally: true,
            close: { closedInspector = true }
        )
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.15))
        inspectorWindow.contentView = nil
        inspectorWindow.close()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.1))
        XCTAssertFalse(closedInspector)
        XCTAssertLessThanOrEqual(NSApp.windows.count, windowCountBefore + 1)

        // 8d. Full SwiftUI NSHostingView + MacQuickLookController open -> reopen -> close lifecycle.
        MacQuickLookController.shared.preview([imageA, imageB], startingAt: 0)
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.15))
        MacQuickLookController.shared.preview([imageB], startingAt: 0)
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.15))
        for win in NSApp.windows where win.title == imageB.lastPathComponent {
            win.close()
        }
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.1))
    }

    // MARK: - 9. Wave 1 macOS P0 regressions

    private actor MockV2UserInputRuntime: MacLocalAgentRuntime {
        var receivedAnswers: [(conversationID: String, requestID: String, answer: String?)] = []
        var nextError: Error?

        func setNextError(_ error: Error?) {
            nextError = error
        }

        func run(_ request: MacLocalAgentRunRequest) -> AsyncThrowingStream<MacLocalAgentEvent, Error> {
            AsyncThrowingStream { $0.finish() }
        }

        func cancel(conversationID: String) {}

        func resolvePermission(
            conversationID: String,
            request: MacRemotePermissionRequest,
            allow: Bool,
            scope: MacPermissionGrantScope
        ) throws {}

        func respondUserInput(
            conversationID: String,
            requestID: String,
            answer: String?
        ) throws {
            if let error = nextError {
                nextError = nil
                throw error
            }
            receivedAnswers.append((conversationID, requestID, answer))
        }

        func listSessions() async throws -> [MacLocalAgentSessionSummary] { [] }
        func deleteSession(id: String) async throws {}
    }

    func testV2MultiQuestionUserInputSerializationAndErrorRecording() async throws {
        // 9a. Single question preserves clean plain value (option label or freeform text).
        let singleQuestion = MacRemoteUserInputRequest(
            id: "req-single",
            conversationID: "conv-1",
            runID: "run-1",
            sessionID: "conv-1",
            revision: 1,
            schemaDigest: "",
            state: "open",
            questions: [
                MacRemoteUserInputQuestion(
                    id: "q1",
                    prompt: "Choose target environment",
                    options: [
                        MacRemoteUserInputOption(id: "opt-0", label: "Staging", detail: ""),
                        MacRemoteUserInputOption(id: "opt-1", label: "Production", detail: "")
                    ],
                    allowsFreeform: true,
                    required: true,
                    maxTextCharacters: 500
                )
            ]
        )
        XCTAssertEqual(
            MacWorkspaceModel.serializeV2UserInputAnswers(
                request: singleQuestion,
                answers: [MacUserInputAnswer(questionID: "q1", optionID: "opt-1", text: nil)],
                decline: false
            ),
            "Production"
        )
        XCTAssertEqual(
            MacWorkspaceModel.serializeV2UserInputAnswers(
                request: singleQuestion,
                answers: [MacUserInputAnswer(questionID: "q1", optionID: nil, text: "Custom env")],
                decline: false
            ),
            "Custom env"
        )
        XCTAssertNil(
            MacWorkspaceModel.serializeV2UserInputAnswers(
                request: singleQuestion,
                answers: [MacUserInputAnswer(questionID: "q1", optionID: "opt-0", text: nil)],
                decline: true
            )
        )

        // 9b. Multi-question serializes ALL answers 1..N and resolves overlapping option IDs per question.
        let multiQuestion = MacRemoteUserInputRequest(
            id: "req-multi",
            conversationID: "conv-a",
            runID: "run-a",
            sessionID: "conv-a",
            revision: 1,
            schemaDigest: "",
            state: "open",
            questions: [
                MacRemoteUserInputQuestion(
                    id: "q1",
                    prompt: "Deployment target",
                    options: [MacRemoteUserInputOption(id: "opt-0", label: "Staging", detail: "")],
                    allowsFreeform: false,
                    required: true,
                    maxTextCharacters: 200
                ),
                MacRemoteUserInputQuestion(
                    id: "q2",
                    prompt: "Rollback strategy",
                    options: [MacRemoteUserInputOption(id: "opt-0", label: "Automatic", detail: "")],
                    allowsFreeform: false,
                    required: true,
                    maxTextCharacters: 200
                ),
                MacRemoteUserInputQuestion(
                    id: "q3",
                    prompt: "Release notes",
                    options: [],
                    allowsFreeform: true,
                    required: false,
                    maxTextCharacters: 500
                )
            ]
        )
        let serialized = MacWorkspaceModel.serializeV2UserInputAnswers(
            request: multiQuestion,
            answers: [
                MacUserInputAnswer(questionID: "q3", optionID: nil, text: "Hotfix for login"),
                MacUserInputAnswer(questionID: "q1", optionID: "opt-0", text: nil),
                MacUserInputAnswer(questionID: "q2", optionID: "opt-0", text: nil)
            ],
            decline: false
        )
        XCTAssertEqual(
            serialized,
            "Deployment target: Staging\nRollback strategy: Automatic\nRelease notes: Hotfix for login"
        )

        // 9c. Submission failure records into per-conversation userInputWaitErrors even when another conversation is selected,
        // and subsequent retry sends all serialized answers and clears the error.
        let root = try makeTempDirectory("v2-user-input")
        let port = try MacApplicationPort(databaseURL: root.appendingPathComponent("nola.db"))
        let repository = MacCanonicalConversationRepository(store: port)
        let runtime = MockV2UserInputRuntime()
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "nola-mac-test-\(UUID().uuidString)"))
        let wm = MacWorkspaceModel(
            canonicalRepository: repository,
            localAgentRuntime: runtime,
            remoteHost: E2ENoOpRemoteHost(),
            modelApplication: port,
            bookmarkStore: MacSecurityScopedBookmarkStore(defaults: defaults),
            activityStore: MacActivityStore(baseDirectory: root.appendingPathComponent("Activity")),
            completionNotifier: { _, _, _ in },
            readinessIssue: { _ in nil }
        )
        wm.newConversation()
        let convA = try XCTUnwrap(wm.selectedConversationID)
        wm.newConversation()
        let convB = try XCTUnwrap(wm.selectedConversationID)
        XCTAssertNotEqual(convA, convB)

        let requestForA = MacRemoteUserInputRequest(
            id: "req-multi-a",
            conversationID: convA,
            runID: convA,
            sessionID: convA,
            revision: 1,
            schemaDigest: "",
            state: "open",
            questions: multiQuestion.questions
        )
        wm.registerV2UserInputRequestForTesting(requestForA, usesLocalRuntime: true)

        // Keep convB selected while convA submission fails.
        await runtime.setNextError(NSError(
            domain: "NolaTest",
            code: 42,
            userInfo: [NSLocalizedDescriptionKey: "Transport disconnected"]
        ))
        let multiAnswers = [
            MacUserInputAnswer(questionID: "q1", optionID: "opt-0", text: nil),
            MacUserInputAnswer(questionID: "q2", optionID: "opt-0", text: nil),
            MacUserInputAnswer(questionID: "q3", optionID: nil, text: "Ship it")
        ]
        wm.resolveUserInput(request: requestForA, answers: multiAnswers)
        let deadline = Date().addingTimeInterval(2.0)
        while wm.userInputWaitErrors[convA] == nil && Date() < deadline {
            try await Task.sleep(for: .milliseconds(15))
        }
        XCTAssertEqual(wm.userInputWaitErrors[convA], "Transport disconnected")
        XCTAssertNil(wm.selectedUserInputSubmissionError, "convB is selected so convA error must stay scoped to convA")

        // Switching to convA surfaces the recorded error and retry succeeds with all 3 answers.
        wm.selectedConversationID = convA
        XCTAssertEqual(wm.selectedUserInputSubmissionError, "Transport disconnected")
        wm.resolveUserInput(request: requestForA, answers: multiAnswers)
        let retryDeadline = Date().addingTimeInterval(2.0)
        while (await runtime.receivedAnswers.isEmpty) && Date() < retryDeadline {
            try await Task.sleep(for: .milliseconds(15))
        }
        let delivered = await runtime.receivedAnswers
        XCTAssertEqual(delivered.count, 1)
        XCTAssertEqual(delivered.first?.conversationID, convA)
        XCTAssertEqual(
            delivered.first?.answer,
            "Deployment target: Staging\nRollback strategy: Automatic\nRelease notes: Ship it"
        )
        XCTAssertNil(wm.userInputWaitErrors[convA])
    }

    func testCrossConversationPermissionQueueAndDeletionCleanup() async throws {
        let root = try makeTempDirectory("permission-queue")
        let port = try MacApplicationPort(databaseURL: root.appendingPathComponent("nola.db"))
        let repository = MacCanonicalConversationRepository(store: port)
        let runtime = MockV2UserInputRuntime()
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "nola-mac-test-\(UUID().uuidString)"))
        let wm = MacWorkspaceModel(
            canonicalRepository: repository,
            localAgentRuntime: runtime,
            remoteHost: E2ENoOpRemoteHost(),
            modelApplication: port,
            bookmarkStore: MacSecurityScopedBookmarkStore(defaults: defaults),
            activityStore: MacActivityStore(baseDirectory: root.appendingPathComponent("Activity")),
            completionNotifier: { _, _, _ in },
            readinessIssue: { _ in nil }
        )
        wm.newConversation()
        let convA = try XCTUnwrap(wm.selectedConversation)
        wm.newConversation()
        let convB = try XCTUnwrap(wm.selectedConversation)

        func makePermission(id: String, conversationID: String, v2: Bool = false) -> MacRemotePermissionRequest {
            MacRemotePermissionRequest(
                id: id,
                allowConversation: true,
                protocolVersion: 1,
                nonce: v2 ? "v2-\(id)" : "nonce-\(id)",
                hostID: "host-1",
                clientID: "client-1",
                sessionID: conversationID,
                toolName: "bash",
                arguments: #"{"command":"ls"}"#,
                reason: "Run command",
                message: "Allow ls?",
                expiresAt: Int64(Date().timeIntervalSince1970) + 600
            )
        }

        let onceOnly = makePermission(id: "v2-request", conversationID: convA.id, v2: true)
        XCTAssertFalse(onceOnly.allowsIntervention)
        XCTAssertThrowsError(try onceOnly.instructionDecision("Wait for confirmation."))

        // Conversation A receives a permission while A is selected.
        wm.selectedConversationID = convA.id
        let permA = makePermission(id: "perm-a", conversationID: convA.id)
        wm.enqueuePermissionForTesting(permA, conversationID: convA.id, usesLocalRuntime: false)
        XCTAssertEqual(wm.selectedPendingRemotePermission?.id, "perm-a")

        // Switch to B and enqueue B's permission: B must surface immediately instead of deadlocking behind A.
        wm.selectedConversationID = convB.id
        XCTAssertNil(wm.selectedPendingRemotePermission)
        let permB = makePermission(id: "perm-b", conversationID: convB.id)
        wm.enqueuePermissionForTesting(permB, conversationID: convB.id, usesLocalRuntime: false)
        XCTAssertEqual(wm.selectedPendingRemotePermission?.id, "perm-b")

        // Switching back to A resurfaces A's parked permission; switching to B resurfaces B's.
        wm.selectedConversationID = convA.id
        XCTAssertEqual(wm.selectedPendingRemotePermission?.id, "perm-a")
        wm.selectedConversationID = convB.id
        XCTAssertEqual(wm.selectedPendingRemotePermission?.id, "perm-b")

        // Deleting convA (while A is active) prunes A's pending permission and promotes B's permission cleanly.
        wm.selectedConversationID = convA.id
        XCTAssertEqual(wm.selectedPendingRemotePermission?.id, "perm-a")
        wm.commitConversationDeletionForTesting(convA)
        XCTAssertEqual(wm.selectedConversationID, convB.id)
        XCTAssertEqual(wm.selectedPendingRemotePermission?.id, "perm-b")
        XCTAssertEqual(wm.pendingRemotePermission?.id, "perm-b")
    }

    func testVoiceInputRejectsUnusableAudioFormatWithoutCrash() {
        var zeroASBD = AudioStreamBasicDescription(
            mSampleRate: 0,
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsFloat,
            mBytesPerPacket: 4,
            mFramesPerPacket: 1,
            mBytesPerFrame: 4,
            mChannelsPerFrame: 0,
            mBitsPerChannel: 32,
            mReserved: 0
        )
        if let zeroFormat = AVAudioFormat(streamDescription: &zeroASBD) {
            XCTAssertFalse(MacVoiceInputService.isUsableInputFormat(zeroFormat))
        }
        let validFormat = AVAudioFormat(standardFormatWithSampleRate: 48_000, channels: 1)
        XCTAssertNotNil(validFormat)
        if let validFormat {
            XCTAssertTrue(MacVoiceInputService.isUsableInputFormat(validFormat))
        }
        XCTAssertFalse((MacVoiceInputError.microphoneUnavailable.errorDescription ?? "").isEmpty)
    }

    func testRunCaptureDoesNotBlockAgentHostRuntimeActor() async throws {
        let root = try makeTempDirectory("nonblocking-capture")
        let runtime = MacAgentHostRuntime()
        let slowTask = Task {
            try await runtime.runCaptureWithExecutableForTesting(
                executableURL: URL(fileURLWithPath: "/bin/sh"),
                currentDirectoryURL: root,
                arguments: ["-c", "sleep 0.35; cat"],
                input: Data("hello-capture".utf8)
            )
        }
        // Give the slow capture task a brief moment to launch its subprocess.
        try await Task.sleep(for: .milliseconds(40))
        let probeStart = ContinuousClock.now
        let canResume = await runtime.canResume(
            conversationID: "probe-conv",
            expectedRunID: "probe-run",
            assistantMessageID: "probe-msg"
        )
        let probeElapsed = probeStart.duration(to: .now)
        XCTAssertFalse(canResume)
        // If runCapture blocked the actor with waitUntilExit(), this probe would take >= 250ms.
        XCTAssertLessThan(probeElapsed, .milliseconds(150))

        let output = try await slowTask.value
        XCTAssertEqual(String(decoding: output, as: UTF8.self), "hello-capture")

        let registry = MacOwnedChildProcessRegistry()
        for index in 0..<2 {
            let child = Process()
            child.executableURL = URL(fileURLWithPath: "/bin/sh")
            child.arguments = ["-c", "trap '' TERM; printf R; exec /bin/sleep 30"]
            let ready = Pipe()
            child.standardOutput = ready
            try child.run()
            XCTAssertEqual(try ready.fileHandleForReading.read(upToCount: 1), Data("R".utf8))
            registry.register(child)
            if index == 0 { registry.stopAll(gracePeriod: 0) }
            XCTAssertFalse(child.isRunning, "Quit must reap existing and late-registering children")
        }

        let suite = "nola.server-failure-" + UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        defaults.set(true, forKey: MacManagedNolaServer.enabledKey)
        let server = MacManagedNolaServer(executable: root.appendingPathComponent("missing"), defaults: defaults)
        await server.start()
        guard case .failed = server.state else { return XCTFail("Server startup should report failure") }
        XCTAssertFalse(defaults.bool(forKey: MacManagedNolaServer.enabledKey))
    }

    func testComposerSlashCommandPopupAndStopButtonPolicy() {
        // Unknown slash commands must NOT open an empty popup panel.
        XCTAssertFalse(MacConversationCanvas.shouldShowCommandPanel(
            focused: true, dismissedCommand: nil, draft: "/nonexistent"
        ))
        XCTAssertFalse(MacConversationCanvas.shouldShowCommandPanel(
            focused: true, dismissedCommand: nil, draft: "// comment"
        ))
        XCTAssertTrue(MacConversationCanvas.shouldShowCommandPanel(
            focused: true, dismissedCommand: nil, draft: "/"
        ))
        XCTAssertTrue(MacConversationCanvas.shouldShowCommandPanel(
            focused: true, dismissedCommand: nil, draft: "/mo"
        ))
        XCTAssertFalse(MacConversationCanvas.shouldShowCommandPanel(
            focused: true, dismissedCommand: "/mo", draft: "/mo"
        ))

        // While running, `//...` and filesystem paths keep Stop active; real slash commands switch to Send.
        XCTAssertTrue(MacComposerView.shouldShowStopAction(isVisiblyRunning: true, draft: "// comment"))
        XCTAssertTrue(MacComposerView.shouldShowStopAction(isVisiblyRunning: true, draft: "/Users/me/file.swift"))
        XCTAssertFalse(MacComposerView.shouldShowStopAction(isVisiblyRunning: true, draft: "/search foo"))
        XCTAssertFalse(MacComposerView.shouldShowStopAction(isVisiblyRunning: true, draft: "/stop"))
        XCTAssertFalse(MacComposerView.isPrimaryButtonDisabled(
            draft: "/model",
            isVisiblyRunning: false,
            isPrimaryActionDisabled: true,
            isModelConfigured: false
        ))
        XCTAssertTrue(MacComposerView.isPrimaryButtonDisabled(
            draft: "// comment",
            isVisiblyRunning: false,
            isPrimaryActionDisabled: false,
            isModelConfigured: false
        ))
    }

    // MARK: - Wave 2 macOS P1 Bug Fix Contract Tests (#8–#20)

    @MainActor
    func testTerminalRevealPreservesQueuedMarkdownInThreeFrames() throws {
        let session = MacAssistantPresentationSession(identitySeed: "long-answer")
        let body = (1...180).map { "第 \($0) 段。Here is the next sentence.\n\n" }.joined()
        _ = session.accept(authoritative: body)
        session.flushPending()
        let oldLease = session.beginReveal()
        XCTAssertNotNil(session.nextFrame(lease: oldLease))
        let lease = session.beginReveal()
        XCTAssertNil(session.nextFrame(lease: oldLease))
        XCTAssertGreaterThan(session.pendingSegmentCount, 3)
        let batch = session.terminalBatchSize
        var frames = 0
        while session.nextFrame(lease: lease, segmentLimit: batch) != nil { frames += 1 }
        XCTAssertLessThanOrEqual(frames, 3)
        XCTAssertEqual(session.visibleText, body)
        XCTAssertTrue(try XCTUnwrap(session.finishFrame(lease: lease)).isComplete)
    }

    func testScrollControllerRespectsScrollbarThumbDragAndPageUpDuringStreaming() {
        final class FlippedDocumentView: NSView {
            override var isFlipped: Bool { true }
        }

        let scrollView = NSScrollView(frame: NSRect(x: 0, y: 0, width: 400, height: 200))
        let document = FlippedDocumentView(frame: NSRect(x: 0, y: 0, width: 400, height: 1000))
        let messageID = UUID()
        let messageMarker = NSView(frame: NSRect(x: 0, y: 300, width: 400, height: 100))
        let latestAnchor = NSView(frame: NSRect(x: 0, y: 980, width: 400, height: 20))
        document.addSubview(messageMarker)
        document.addSubview(latestAnchor)
        scrollView.documentView = document

        let controller = MacTranscriptScrollController()
        let viewportStore = MacTranscriptViewportStore()
        controller.reset(conversationID: "conv-scroll", viewportStore: viewportStore)
        controller.attach(scrollView)
        controller.register(messageID: messageID, view: messageMarker)
        controller.registerLatestAnchor(latestAnchor)

        // Programmatic reconcile to latest must NOT flip intent to .reading.
        controller.reconcileLayout()
        controller.viewportChanged()
        XCTAssertEqual(controller.intent, .latest)
        XCTAssertTrue(controller.followsLatest)
        XCTAssertEqual(scrollView.contentView.bounds.origin.y, 800, accuracy: 1)

        // Simulate scrollbar thumb drag / track click / PageUp (no live-scroll notification).
        scrollView.contentView.scroll(to: NSPoint(x: 0, y: 320))
        scrollView.reflectScrolledClipView(scrollView.contentView)
        controller.viewportChanged()
        XCTAssertEqual(controller.intent, .reading)
        XCTAssertFalse(controller.followsLatest)

        // Streaming appends content at the bottom: reconcileLayout must stay anchored near 320,
        // NOT yank the user back to the bottom (1100).
        document.frame.size.height = 1300
        latestAnchor.frame.origin.y = 1280
        controller.reconcileLayout()
        XCTAssertEqual(controller.intent, .reading)
        XCTAssertEqual(scrollView.contentView.bounds.origin.y, 320, accuracy: 1)

        // Dragging scrollbar back down to the bottom resumes auto-follow (.latest).
        scrollView.contentView.scroll(to: NSPoint(x: 0, y: 1100))
        scrollView.reflectScrolledClipView(scrollView.contentView)
        controller.viewportChanged()
        XCTAssertEqual(controller.intent, .latest)
        XCTAssertTrue(controller.followsLatest)
    }

    func testReasoningDeltaBatchingThrottlesAfterFirstToken() async throws {
        let root = try makeTempDirectory("reasoning-throttle")
        let port = try MacApplicationPort(databaseURL: root.appendingPathComponent("nola.db"))
        let repository = MacCanonicalConversationRepository(store: port)
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "nola-mac-test-\(UUID().uuidString)"))
        let wm = MacWorkspaceModel(
            canonicalRepository: repository,
            localAgentRuntime: MockV2UserInputRuntime(),
            remoteHost: E2ENoOpRemoteHost(),
            modelApplication: port,
            bookmarkStore: MacSecurityScopedBookmarkStore(defaults: defaults),
            activityStore: MacActivityStore(baseDirectory: root.appendingPathComponent("Activity")),
            completionNotifier: { _, _, _ in },
            readinessIssue: { _ in nil }
        )
        wm.newConversation()
        let convID = try XCTUnwrap(wm.selectedConversationID)
        let assistantID = UUID()
        let generationID = wm.activeGenerationIDForTesting
        var response = ""
        var assembler = MacSemanticStreamAssembler(identitySeed: assistantID.uuidString)
        var succeeded = true

        func sendV2(_ v2: MacV2StreamEvent) async {
            let event = MacLocalAgentEvent(
                kind: .status,
                text: "",
                title: nil,
                detail: nil,
                isError: false,
                v2Event: v2
            )
            await wm.consumeTracedAgentEvent(
                event,
                prompt: "think",
                conversationID: convID,
                modelID: "test-model",
                assistantMessageID: assistantID,
                generationID: generationID,
                permissionUsesLocalRuntime: true,
                permissionAttachmentURLs: [],
                response: &response,
                assembler: &assembler,
                succeeded: &succeeded
            )
        }

        await sendV2(.sessionStarted(sessionID: convID, model: "test-model"))
        // First reasoning token flushes immediately for zero first-token latency.
        await sendV2(.reasoningDelta("Step 1. "))
        XCTAssertEqual(wm.pendingV2ReasoningDeltaForTesting, "")
        XCTAssertFalse(wm.hasPendingV2DeltaFlushForTesting)

        // Subsequent rapid reasoning tokens must coalesce behind the 28ms flush timer.
        await sendV2(.reasoningDelta("Step 2. "))
        await sendV2(.reasoningDelta("Step 3."))
        XCTAssertEqual(wm.pendingV2ReasoningDeltaForTesting, "Step 2. Step 3.")
        XCTAssertTrue(wm.hasPendingV2DeltaFlushForTesting)

        // After the 28ms window elapses, buffered reasoning deltas flush cleanly.
        try await Task.sleep(for: .milliseconds(60))
        XCTAssertEqual(wm.pendingV2ReasoningDeltaForTesting, "")
        XCTAssertFalse(wm.hasPendingV2DeltaFlushForTesting)
    }

    func testFailedPermissionModeChangeRollsBackOptimisticState() async throws {
        let root = try makeTempDirectory("perm-rollback")
        let port = try MacApplicationPort(databaseURL: root.appendingPathComponent("nola.db"))
        let repository = MacCanonicalConversationRepository(store: port)
        let convID = "conv-perm-\(UUID().uuidString.lowercased())"
        try repository.restoreBackupSnapshot([
            MacStoredConversation(
                conversation: MacConversation(
                    id: convID, title: "Perm", preview: "", updatedAt: .now,
                    isPinned: false, isPersisted: true
                ),
                messages: [MacChatMessage(role: .user, text: "hi", createdAt: .now)]
            )
        ])
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "nola-mac-test-\(UUID().uuidString)"))
        let wm = MacWorkspaceModel(
            canonicalRepository: repository,
            localAgentRuntime: MockV2UserInputRuntime(),
            remoteHost: E2ENoOpRemoteHost(),
            modelApplication: port,
            bookmarkStore: MacSecurityScopedBookmarkStore(defaults: defaults),
            activityStore: MacActivityStore(baseDirectory: root.appendingPathComponent("Activity")),
            completionNotifier: { _, _, _ in },
            readinessIssue: { _ in nil }
        )
        for _ in 0..<50 where !wm.conversations.contains(where: { $0.id == convID }) {
            try await Task.sleep(nanoseconds: 50_000_000)
        }
        try XCTSkipUnless(wm.conversations.contains(where: { $0.id == convID }), "persisted conversation did not load")
        wm.selectedConversationID = convID
        await wm.loadSelectedConversationIfNeeded()
        XCTAssertEqual(wm.permissionMode, .cautious)

        // Remove the conversation underneath the model so the permission owner lookup fails.
        _ = try port.deleteConversation(convID)

        wm.permissionMode = .allowAll
        // The rejected commit must roll back instead of leaving .allowAll displayed.
        for _ in 0..<80 where wm.permissionMode != .cautious {
            try await Task.sleep(nanoseconds: 50_000_000)
        }
        XCTAssertEqual(wm.permissionMode, .cautious)
        XCTAssertFalse(wm.selectedPermissionHasUncommittedChanges)
    }

    func testSwitchingConversationsRestoresWorkspaceConcurrentlyAndUsesCache() async throws {
        final class DelayedBookmarkIO: MacWorkspaceBookmarkIO, @unchecked Sendable {
            private nonisolated let lock = NSLock()
            private nonisolated(unsafe) var map: [Data: URL] = [:]

            func chooseFolder(suggested: URL?) async -> URL? { nil }

            func bookmark(_ url: URL) throws -> Data {
                let data = Data(url.path.utf8)
                lock.lock()
                map[data] = url
                lock.unlock()
                return data
            }

            nonisolated func resolve(_ data: Data) throws -> (url: URL, stale: Bool) {
                Thread.sleep(forTimeInterval: 0.05)
                lock.lock()
                let resolved = map[data] ?? URL(fileURLWithPath: String(decoding: data, as: UTF8.self))
                lock.unlock()
                return (resolved, false)
            }

            func start(_ url: URL) -> Bool { true }
            func stop(_ url: URL) {}
        }

        let root = try makeTempDirectory("workspace-restore")
        let workspaceB = root.appendingPathComponent("project-b", isDirectory: true)
        try FileManager.default.createDirectory(at: workspaceB, withIntermediateDirectories: true)

        let port = try MacApplicationPort(databaseURL: root.appendingPathComponent("nola.db"))
        let repository = MacCanonicalConversationRepository(store: port)
        let suiteName = "nola-mac-ws-test-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suiteName))
        addTeardownBlock { defaults.removePersistentDomain(forName: suiteName) }

        // Save bookmark for convB using a fresh store so the active dictionary starts empty
        // in the workspace model's bookmarkStore (simulating cold bookmark restoration).
        let io = DelayedBookmarkIO()
        let seedStore = MacSecurityScopedBookmarkStore(defaults: defaults, io: io)
        let convA = try repository.createEmptyConversation()
        let convB = try repository.createEmptyConversation()
        XCTAssertNotNil(seedStore.selectWorkspace(workspaceB, conversationID: convB.id))

        let liveStore = MacSecurityScopedBookmarkStore(defaults: defaults, io: io)
        XCTAssertNil(liveStore.cachedWorkspaceURL(conversationID: convB.id))

        let wm = MacWorkspaceModel(
            canonicalRepository: repository,
            localAgentRuntime: MockV2UserInputRuntime(),
            remoteHost: E2ENoOpRemoteHost(),
            modelApplication: port,
            bookmarkStore: liveStore,
            activityStore: MacActivityStore(baseDirectory: root.appendingPathComponent("Activity")),
            completionNotifier: { _, _, _ in },
            readinessIssue: { _ in nil }
        )

        wm.selectedConversationID = convA.id
        XCTAssertNil(wm.workspaceURL)

        // Switching to convB launches bookmark restoration concurrently.
        wm.selectedConversationID = convB.id
        let deadline = Date().addingTimeInterval(2.0)
        while wm.workspaceURL == nil && Date() < deadline {
            try await Task.sleep(for: .milliseconds(15))
        }
        XCTAssertEqual(wm.workspaceURL?.standardizedFileURL, workspaceB.standardizedFileURL)

        // Switching away and back to convB restores synchronously from cache without nil flicker.
        wm.selectedConversationID = convA.id
        XCTAssertNil(wm.workspaceURL)
        wm.selectedConversationID = convB.id
        XCTAssertEqual(wm.workspaceURL?.standardizedFileURL, workspaceB.standardizedFileURL)
    }

    func testTypingDraftInUnpersistedConversationDoesNotPersistEmptyConversation() throws {
        let root = try makeTempDirectory("draft-unpersisted")
        let port = try MacApplicationPort(databaseURL: root.appendingPathComponent("nola.db"))
        let repository = MacCanonicalConversationRepository(store: port)
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "nola-mac-test-\(UUID().uuidString)"))
        let wm = MacWorkspaceModel(
            canonicalRepository: repository,
            localAgentRuntime: MockV2UserInputRuntime(),
            remoteHost: E2ENoOpRemoteHost(),
            modelApplication: port,
            bookmarkStore: MacSecurityScopedBookmarkStore(defaults: defaults),
            activityStore: MacActivityStore(baseDirectory: root.appendingPathComponent("Activity")),
            completionNotifier: { _, _, _ in },
            readinessIssue: { _ in nil }
        )

        let initialID = try XCTUnwrap(wm.selectedConversationID)
        XCTAssertEqual(wm.selectedConversation?.isPersisted, false)
        XCTAssertTrue(try port.listConversations().isEmpty)

        // Typing a draft into an unpersisted conversation must stay in memory
        // without blocking @MainActor IPC or creating empty DB rows.
        wm.setDraft("Hello draft", conversationID: initialID)
        XCTAssertEqual(wm.draft, "Hello draft")
        XCTAssertEqual(wm.selectedConversation?.isPersisted, false)
        XCTAssertFalse(wm.selectedDraftPersistenceFailed)
        XCTAssertTrue(try port.listConversations().isEmpty)
    }

    func testHostTaskListSubscriptionPreservesDisplayOnlyRowsAndDeletion() throws {
        let rows = [["id": "worker", "kind": "subagent", "title": "Review", "status": "completed"],
                    ["id": "step", "kind": "todo", "title": "Verify", "status": "pending"]]
        var frame: [String: Any] = ["type": "task_projection", "conversationId": "parent", "cursor": 4,
                                     "taskProjection": ["session_id": "parent", "tasks": rows]]
        func decode() throws -> MacRemoteTaskProjectionEvent? {
            try MacRemoteTaskProjectionEvent.decode(frame, expectedConversationID: "parent")
        }
        let oldHost = try XCTUnwrap(decode())
        XCTAssertNil(oldHost.projection)
        XCTAssertEqual(oldHost.items?.map(\.id), ["worker", "step"])
        frame["taskProjection"] = ["session_id": "parent", "format": "task_list_v1", "tasks": rows]
        XCTAssertEqual(try decode()?.items, oldHost.items)
        frame["conversationId"] = "foreign"
        XCTAssertThrowsError(try decode())
        frame["conversationId"] = "parent"
        frame["type"] = "conversation_removed"
        XCTAssertThrowsError(try decode()) { error in
            guard case MacRemoteHostError.http(404, _) = error else { return XCTFail("Unexpected error: \(error)") }
        }
    }

    func testHostURLEditPreservesUserEnteredTokenAndClearsHostPin() {
        var hostURL = "https://studio-mac.local:5000"
        var hostToken = "secret-user-token-123"
        var hostExpectedID = "host-pin-abc"
        var importedHostOrigin: URL? = URL(string: "https://studio-mac.local:5000")

        let changed = MacHostURLDraftEdit.apply(
            newURL: "https://studio-mac.local:5001",
            hostURL: &hostURL,
            hostToken: &hostToken,
            hostExpectedID: &hostExpectedID,
            importedHostOrigin: &importedHostOrigin
        )
        XCTAssertTrue(changed)
        XCTAssertEqual(hostURL, "https://studio-mac.local:5001")
        XCTAssertTrue(hostToken.isEmpty, "Imported tokens must remain bound to the imported origin")
        XCTAssertEqual(hostExpectedID, "")
        XCTAssertNil(importedHostOrigin)

        hostToken = "manually-entered-test-token"
        XCTAssertTrue(MacHostURLDraftEdit.apply(
            newURL: "https://studio-mac.local:5002", hostURL: &hostURL,
            hostToken: &hostToken, hostExpectedID: &hostExpectedID, importedHostOrigin: &importedHostOrigin
        ))
        XCTAssertEqual(hostToken, "manually-entered-test-token")
        // No-op edit returns false.
        XCTAssertFalse(MacHostURLDraftEdit.apply(
            newURL: "https://studio-mac.local:5002",
            hostURL: &hostURL,
            hostToken: &hostToken,
            hostExpectedID: &hostExpectedID,
            importedHostOrigin: &importedHostOrigin
        ))
    }

    func testExtensionsUnifiedLeaveHandlerGuardsExpertsMCPAndSkills() {
        let rootNav = MacExtensionsNavigationState()
        let skillsTabNav = MacExtensionsNavigationState()
        let mcpTabNav = MacExtensionsNavigationState()

        var expertsDirty = false
        var pendingExpertAction: (() -> Void)?
        var pendingMCPAction: (() -> Void)?
        var pendingSkillsAction: (() -> Void)?

        mcpTabNav.leaveHandler = { action in pendingMCPAction = action }
        skillsTabNav.leaveHandler = { action in pendingSkillsAction = action }

        rootNav.leaveHandler = { action in
            MacExtensionsNavigationState.routeTabLeave(
                activeTab: rootNav.centerTab,
                skillsNavigation: skillsTabNav,
                mcpNavigation: mcpTabNav,
                expertsHasUnsavedChanges: expertsDirty,
                onConfirmExpertsLeave: { pendingExpertAction = $0 },
                action: action
            )
        }

        // 1. Experts tab dirty blocks leaving until confirmed.
        rootNav.centerTab = .experts
        expertsDirty = true
        var leftExperts = false
        rootNav.requestLeave { leftExperts = true }
        XCTAssertFalse(leftExperts)
        XCTAssertNotNil(pendingExpertAction)
        pendingExpertAction?()
        XCTAssertTrue(leftExperts)

        // 2. MCP tab delegates leave check to mcpTabNav.
        rootNav.centerTab = .mcp
        var leftMCP = false
        rootNav.requestLeave { leftMCP = true }
        XCTAssertFalse(leftMCP)
        XCTAssertNotNil(pendingMCPAction)
        pendingMCPAction?()
        XCTAssertTrue(leftMCP)

        // 3. Skills tab delegates leave check to skillsTabNav.
        rootNav.centerTab = .skills
        var leftSkills = false
        rootNav.requestLeave { leftSkills = true }
        XCTAssertFalse(leftSkills)
        XCTAssertNotNil(pendingSkillsAction)
        pendingSkillsAction?()
        XCTAssertTrue(leftSkills)

        // 4. Plugins tab leaves immediately.
        rootNav.centerTab = .plugins
        var leftPlugins = false
        rootNav.requestLeave { leftPlugins = true }
        XCTAssertTrue(leftPlugins)
    }

    func testModelTestCancellationCoordinatorCancelsActiveConversation() async {
        actor CancelledRecorder {
            var ids: [String] = []
            func record(_ id: String) { ids.append(id) }
        }
        let recorder = CancelledRecorder()
        let coordinator = MacModelTestRunCancellationCoordinator { conversationID in
            await recorder.record(conversationID)
        }

        coordinator.register(conversationID: "model-test-1")
        XCTAssertEqual(coordinator.activeConversationID, "model-test-1")
        let cancelTask = coordinator.cancelActive()
        XCTAssertNil(coordinator.activeConversationID)
        await cancelTask?.value
        let recordedAfterFirstCancel = await recorder.ids
        XCTAssertEqual(recordedAfterFirstCancel, ["model-test-1"])

        // Second cancel is a no-op.
        XCTAssertNil(coordinator.cancelActive())

        // Completed run does not cancel on subsequent stop.
        coordinator.register(conversationID: "model-test-2")
        coordinator.finish(conversationID: "model-test-2")
        XCTAssertNil(coordinator.cancelActive())
        let recordedAfterFinish = await recorder.ids
        XCTAssertEqual(recordedAfterFinish, ["model-test-1"])
    }

    func testLocalModelDeletionPolicyStopsRunningOrStartingRuntime() {
        let readyStatus = MacLocalModelRuntimeStatus(
            phase: .ready,
            modelID: "mlx-model-a",
            displayName: "Model A",
            errorDescription: nil,
            startedAt: .now,
            phaseStartedAt: .now
        )
        let startingStatus = MacLocalModelRuntimeStatus(
            phase: .loadingWeights,
            modelID: "mlx-model-a",
            displayName: "Model A",
            errorDescription: nil,
            startedAt: .now,
            phaseStartedAt: .now
        )
        XCTAssertTrue(MacLocalModelDeletionPolicy.shouldStopRuntime(
            deletingModelID: "mlx-model-a",
            runningModelID: "mlx-model-a",
            status: .idle
        ))
        XCTAssertTrue(MacLocalModelDeletionPolicy.shouldStopRuntime(
            deletingModelID: "mlx-model-a",
            runningModelID: nil,
            status: startingStatus
        ))
        XCTAssertTrue(MacLocalModelDeletionPolicy.shouldStopRuntime(
            deletingModelID: "mlx-model-a",
            runningModelID: nil,
            status: readyStatus
        ))
        XCTAssertFalse(MacLocalModelDeletionPolicy.shouldStopRuntime(
            deletingModelID: "mlx-model-b",
            runningModelID: "mlx-model-a",
            status: readyStatus
        ))
    }

    func testAutomationSaveSubmissionGatePreventsDoubleSubmit() async {
        let gate = MacAutomationSaveSubmissionGate()
        var invocations = 0
        var continuation: CheckedContinuation<Bool, Never>?

        let firstTask = Task { @MainActor in
            await gate.run {
                invocations += 1
                return await withCheckedContinuation { cont in
                    continuation = cont
                }
            }
        }
        await Task.yield()
        XCTAssertTrue(gate.isSaving)

        // Second concurrent submit must be dropped immediately.
        let secondResult = await gate.run {
            invocations += 1
            return true
        }
        XCTAssertFalse(secondResult)
        XCTAssertEqual(invocations, 1)

        // Complete first save with failure -> gate resets so user can retry.
        continuation?.resume(returning: false)
        let firstResult = await firstTask.value
        XCTAssertFalse(firstResult)
        XCTAssertFalse(gate.isSaving)

        let retryResult = await gate.run {
            invocations += 1
            return true
        }
        XCTAssertTrue(retryResult)
        XCTAssertEqual(invocations, 2)
        XCTAssertFalse(gate.isSaving)
    }

    func testWorkspaceSnapshotTokenRejectsStaleWorktreeAndCancelledLoads() {
        let token = MacWorkspaceSnapshotToken(generation: 3, path: "/tmp/repo-main")
        XCTAssertTrue(token.isCurrent(generation: 3, activePath: "/tmp/repo-main", isCancelled: false))
        XCTAssertFalse(token.isCurrent(generation: 4, activePath: "/tmp/repo-main", isCancelled: false))
        XCTAssertFalse(token.isCurrent(generation: 3, activePath: "/tmp/repo-worktree-2", isCancelled: false))
        XCTAssertFalse(token.isCurrent(generation: 3, activePath: "/tmp/repo-main", isCancelled: true))
    }

    func testAttachmentPipelineDrainsLargeStderrWithoutDeadlockAndExtractsHTMLAndRTFOffMainActor() async throws {
        // 1. Subprocess producing 128 KB (> 64 KB macOS pipe buffer) on stderr must NOT deadlock.
        let procStart = ContinuousClock.now
        let procResult = try await MacAttachmentPipeline.runSubprocess(
            "/bin/sh",
            arguments: ["-c", "head -c 131072 /dev/zero | tr '\\0' 'E' >&2; exit 1"],
            maxStderrBytes: 4_096
        )
        let procElapsed = procStart.duration(to: .now)
        XCTAssertEqual(procResult.status, 1)
        XCTAssertEqual(procResult.stderr.utf8.count, 4_096)
        XCTAssertLessThan(procElapsed, .seconds(5))

        // 2. HTML extraction runs completely off @MainActor and strips script/style while decoding entities.
        let root = try makeTempDirectory("attachments")
        let htmlURL = root.appendingPathComponent("sample.html")
        try """
        <html><head><style>body{color:red;}</style><script>alert('x')</script></head>
        <body><h1>Title</h1><p>Hello &amp; &#x4E16;&#30028;</p></body></html>
        """.write(to: htmlURL, atomically: true, encoding: .utf8)

        let htmlExtraction = try await Task.detached {
            try await MacAttachmentPipeline.shared.extract(htmlURL)
        }.value
        XCTAssertTrue(htmlExtraction.text.contains("Title"))
        XCTAssertTrue(htmlExtraction.text.contains("Hello & 世界"))
        XCTAssertFalse(htmlExtraction.text.contains("alert"))
        XCTAssertFalse(htmlExtraction.text.contains("color:red"))

        // 3. RTF extraction runs out-of-process off @MainActor.
        let rtfURL = root.appendingPathComponent("sample.rtf")
        let rtfContent = #"{\rtf1\ansi\deff0 {\fonttbl {\f0 Helvetica;}} Hello RTF attachment!}"#
        try rtfContent.write(to: rtfURL, atomically: true, encoding: .utf8)

        let rtfExtraction = try await Task.detached {
            try await MacAttachmentPipeline.shared.extract(rtfURL)
        }.value
        XCTAssertTrue(rtfExtraction.text.contains("Hello RTF attachment!"))
    }

    func testPromptLibraryAndLocalActivitySummariesRenderInlineSearchTextFields() throws {
        // These views live in a custom split view (no NavigationStack), where `.searchable`
        // never renders. Assert the contract at source level: an inline search TextField
        // exists and `.searchable` is gone.
        let repoRoot = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        for (file, identifier) in [
            ("apps/macos/UI/MacPromptLibraryView.swift", "Search templates"),
            ("apps/macos/UI/MacActivityCenterView.swift", "activity.localSummaries.search"),
        ] {
            let url = repoRoot.appendingPathComponent(file)
            let source = try XCTUnwrap(try? String(contentsOf: url, encoding: .utf8), "cannot read \(file)")
            XCTAssertTrue(source.contains(identifier), "\(file) must keep its inline search field")
            XCTAssertFalse(source.contains(".searchable("), "\(file) must not rely on .searchable")
        }
    }

    // MARK: - Wave 3 macOS P2 fixes (#21–#29)

    private func macSource(_ file: String) throws -> String {
        let repoRoot = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        let url = repoRoot.appendingPathComponent("apps/macos").appendingPathComponent(file)
        return try XCTUnwrap(try? String(contentsOf: url, encoding: .utf8), "cannot read \(file)")
    }

    func testFindInConversationShortcutAndSidebarDeleteGuard() throws {
        let app = try macSource("App/NolaMacApp.swift")
        XCTAssertTrue(app.contains("findInConversation"))
        XCTAssertTrue(app.contains(".keyboardShortcut(\"f\", modifiers: .command)"))
        let sidebar = try macSource("Features/Sidebar/MacConversationSidebarView.swift")
        XCTAssertTrue(sidebar.contains("model.activeConversationID == conversation.id"))
    }

    func testMCPInspectorOffersShowAll() throws {
        let source = try macSource("UI/MacExtensionsCenterView.swift")
        XCTAssertTrue(source.contains("Show all ("))
        XCTAssertTrue(source.contains("expandedMCPSections"))
    }

    func testLinkifierIsSyntaxOnlyAndHighlightCacheThrottlesStreaming() throws {
        // No filesystem probing from the render path; extensionless absolute path is not linkified.
        let missing = "`/nola-nonexistent-dir/no_extension_file`"
        XCTAssertEqual(MacMarkdownFileLinkifier.linkify(missing), missing)
        XCTAssertNotEqual(MacMarkdownFileLinkifier.linkify("`/nola/x/y.swift`"), "`/nola/x/y.swift`")
        let source = try macSource("UI/MacMarkdownView.swift")
        XCTAssertFalse(source.contains("fileExists(atPath: reference.url.path)"))
        XCTAssertFalse(source.contains("try? NSRegularExpression(pattern: pattern)"))

        let cache = MacInlineCodeHighlightCache()
        let t0 = Date()
        _ = cache.text(source: "let a", fileExtension: "swift", dark: false, streaming: true, now: t0)
        _ = cache.text(source: "let ab", fileExtension: "swift", dark: false, streaming: true, now: t0.addingTimeInterval(0.01))
        XCTAssertEqual(cache.renderCount, 1, "streaming updates inside the interval must not re-highlight")
        _ = cache.text(source: "let ab", fileExtension: "swift", dark: false, streaming: false, now: t0.addingTimeInterval(0.02))
        XCTAssertEqual(cache.renderCount, 2, "the final pass must always highlight")
    }

    func testMermaidFallsBackToCodeWhenMeasuredEmpty() {
        XCTAssertTrue(MacMermaidBlockView.shouldFallBackToCode(source: "graph", measuredSource: "graph", diagramBounds: .zero))
        XCTAssertFalse(MacMermaidBlockView.shouldFallBackToCode(source: "graph", measuredSource: nil, diagramBounds: .zero))
        XCTAssertFalse(MacMermaidBlockView.shouldFallBackToCode(source: "graph2", measuredSource: "graph", diagramBounds: .zero))
        XCTAssertFalse(MacMermaidBlockView.shouldFallBackToCode(
            source: "g", measuredSource: "g", diagramBounds: CGRect(x: 0, y: 0, width: 10, height: 10)))
    }

    func testExpertEditorBubbleColorAndEnabledContracts() throws {
        let source = try macSource("Features/Chat/MacAgentRoomsView.swift")
        XCTAssertTrue(source.contains("draftBubbleColor != savedBubbleColor"))
        XCTAssertTrue(source.contains("A new expert honors the Enabled toggle"))
    }

    func testErrorScopingAndOffMainWork() throws {
        let workspace = try macSource("Features/Chat/MacAgentRoomWorkspace.swift")
        XCTAssertTrue(workspace.contains("func admissionError(for conversationID: String?)"))
        XCTAssertTrue(workspace.contains("func dismissAdmissionError()"))
        let chat = try macSource("UI/MacChatWorkspaceView.swift")
        XCTAssertTrue(chat.contains("roomWorkspace.dismissAdmissionError()"))
        let model = try macSource("Features/Chat/MacWorkspaceModel.swift")
        XCTAssertTrue(model.contains("goalControlError = nil\n            v2CompactionSummary = nil"))
        let app = try macSource("App/NolaMacApp.swift")
        XCTAssertTrue(app.contains("Task.detached(priority: .userInitiated) { () -> Result<String, Error> in"))
        XCTAssertFalse(app.contains("preference.reload()"))
        let connections = try macSource("UI/MacModelConnectionsView.swift")
        XCTAssertTrue(connections.contains(".disabled(isEditorBusy)"))
        XCTAssertTrue(connections.contains("if busy { ProgressView()"))
    }
}
