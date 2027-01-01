// SPDX-License-Identifier: AGPL-3.0-only
// Real-scenario, zero-mock iOS Simulator E2E tests against a LIVE `nola web` Host + REAL complex
// binary fixtures (real macOS-generated `image/heic` photo, strict vision API rejecting HEIC,
// real cautious-mode tool approval emitting `permission_resolved`, real `runtime-state` sync,
// real AES-GCM encrypted mobile transport, and local `IOSCoreAgentTurnRunner` real media delivery).

import Foundation
import Combine
import Contacts
import EventKit
import UniformTypeIdentifiers
import Vision
import SwiftUI
import SQLite3
import XCTest
@testable import Nola

final class IOSRealHostComplexScenarioTests: XCTestCase {
    private struct BootstrapEnv: Decodable {
        let host_url: String
        let token: String
        let fixture_dir: String
        let workspace_dir: String
        let model_url: String
        let model_id: String
        var device_fixture_id: String? = nil
    }

    private func loadBootstrapEnv() -> BootstrapEnv? {
        let env = ProcessInfo.processInfo.environment
        if let host = env["NOLA_REAL_E2E_HOST_URL"], !host.isEmpty,
           let token = env["NOLA_REAL_E2E_TOKEN"], !token.isEmpty,
           let fixtures = env["NOLA_REAL_E2E_FIXTURE_DIR"], !fixtures.isEmpty {
            return BootstrapEnv(
                host_url: host,
                token: token,
                fixture_dir: fixtures,
                workspace_dir: env["NOLA_REAL_E2E_WORKSPACE_DIR"] ?? "",
                model_url: env["NOLA_REAL_E2E_MODEL_URL"] ?? "",
                model_id: env["NOLA_REAL_E2E_MODEL_ID"] ?? "e2e-vision-pro",
                device_fixture_id: env["NOLA_DATA_TOOLS_SIMULATOR"]
            )
        }
        return nil
    }

    private func buildEncryptedMobileRequest(
        baseURL: URL,
        path: String,
        method: String = "POST",
        body: [String: Any]? = nil,
        token: String,
        acceptSSE: Bool = false
    ) throws -> URLRequest {
        var req = URLRequest(url: WebAgentProvider.mobileURL(baseURL: baseURL, path: path))
        req.httpMethod = method
        req.setValue("ios", forHTTPHeaderField: "X-Nola-Client")
        if acceptSSE {
            req.setValue("text/event-stream", forHTTPHeaderField: "Accept")
        }
        if let body {
            let encrypted = try WebAgentProvider.encryptMobileJSON(body, token: token)
            req.httpBody = try JSONSerialization.data(withJSONObject: encrypted)
            req.setValue("application/json", forHTTPHeaderField: "Content-Type")
            req.setValue("aes-gcm-v1", forHTTPHeaderField: "X-Nola-Mobile-Crypto")
        }
        WebAgentProvider.applyMobileAuth(to: &req, token: token)
        return req
    }

    private func decryptSSEObjectIfNeeded(_ raw: [String: Any], token: String) -> [String: Any] {
        if raw["ciphertext"] != nil,
           let decrypted = try? WebAgentProvider.decryptMobileJSON(raw, token: token) {
            return decrypted
        }
        return raw
    }

    @MainActor
    private func installQueryFixture(runtime: IOSApplicationRuntime, owner: UUID) throws -> URLDataSource {
        var source = URLDataSource(url: "https://example.invalid/nola-fixture", format: .json, name: "FixtureFeed")
        var contract = URLDataSourceValidationContract(sourceID: source.id, connectorID: "ios.url-session",
            connectorVersion: 1, readerDescription: "ios.url-session -> json -> RawEvent",
            schemaFields: ["title", "notes"], redactedSample: "<redacted>", recordCount: 20, maximumAgeMinutes: 60,
            validationState: .verified, validatedAt: Date(), observedAt: Date())
        contract.configureReadRecipe(method: .httpGet, operationID: "ios.url-session.get", configurationKeys: ["url", "maximumBytes"])
        source.validationContract = contract
        let saved = try runtime.saveDataSource(XCTUnwrap(source.canonicalSubmission))
        let now = Int64(Date().timeIntervalSince1970 * 1_000)
        try runtime.setDataSourceOverride(conversationID: owner.uuidString, sourceID: saved.id, value: .enabled, updatedAtMs: now)
        let pending = try runtime.requestDataSourceRefresh(id: saved.id, expectedRevision: saved.revision,
            reason: "source_refresh", requestedAtMs: now)
        let version = UUID().uuidString
        let dir = runtime.dataSourceContentDirectory
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let url = dir.appendingPathComponent(version + ".json")
        // Exceed Core's ordinary 24 KiB spill threshold without using private device data.
        let records = (0..<20).map { i in
            RawEvent(id: "item-\(i)", source: .url, title: "NolaFixture",
                     date: nil, notes: "FixturePayload-\(i) " + String(repeating: "é", count: 700))
        }
        let content = try JSONEncoder().encode(records)
        try content.write(to: url)
        _ = try runtime.recordDataSourceRead(id: saved.id, readToken: XCTUnwrap(pending.readState.readToken),
            result: .succeeded(contentReference: .init(uri: url.absoluteString, mimeType: "application/json",
                byteCount: UInt64(content.count), contentVersion: version), observedAtMs: now, schemaVersion: 1, recordCount: UInt64(records.count)),
            recordedAtMs: now)
        return source
    }

    @concurrent
    private static func installDeviceFixtures(id: String) async throws {
        #if targetEnvironment(simulator)
        let env = ProcessInfo.processInfo.environment
        guard env["SIMULATOR_DEVICE_NAME"] == "Nola-Data-Tools-E2E",
              env["SIMULATOR_UDID"] == id else {
            throw XCTSkip("Requires a dedicated data tool simulator")
        }
        let contacts = CNContactStore()
        let person = CNMutableContact()
        person.givenName = "NolaFixture"
        person.emailAddresses = [CNLabeledValue(label: CNLabelHome, value: "fixture@example.invalid" as NSString)]
        let save = CNSaveRequest()
        save.add(person, toContainerWithIdentifier: nil)
        try contacts.execute(save)
        let events = EKEventStore()
        let event = EKEvent(eventStore: events)
        event.calendar = try XCTUnwrap(events.defaultCalendarForNewEvents)
        event.title = "NolaFixtureCalendar"
        event.startDate = Date().addingTimeInterval(600)
        event.endDate = event.startDate.addingTimeInterval(600)
        try events.save(event, span: .thisEvent)
        let reminder = EKReminder(eventStore: events)
        reminder.calendar = try XCTUnwrap(events.defaultCalendarForNewReminders())
        reminder.title = "NolaFixtureReminder"
        try events.save(reminder, commit: true)
        #else
        throw XCTSkip("Simulator only")
        #endif
    }

    @MainActor
    func testCompactionPreferenceSurvivesReopenAndDesktopUpdates() throws {
        #if targetEnvironment(simulator)
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let url = dir.appendingPathComponent("chat-settings.db")
        let app = try IOSApplicationRuntime(databaseURL: url)
        let desktopKey = "assistant.auto_compact_trigger_percent"
        _ = try app.putProductSetting(key: desktopKey, valueJSON: #"{"schemaVersion":1,"value":73}"#, updatedAtMs: 100)
        var preferences = try IOSChatPreferences.load(store: app)
        XCTAssertEqual(preferences.autoCompactTriggerPercent, 73)
        XCTAssertTrue(CorePresentationPolicy.compactionChoices(including: 73).contains(73))
        preferences.autoCompactTriggerPercent = 92
        try preferences.save(store: app)
        let other = try IOSApplicationRuntime(databaseURL: url)
        XCTAssertEqual(try IOSChatPreferences.load(store: other).autoCompactTriggerPercent, 92)
        XCTAssertEqual(try other.productSetting(key: desktopKey)?.valueJSON, "92")

        let archive = AppleDirectoryPreferences.days
        let empty = try archive.read(from: app)
        XCTAssertNil(empty.revision)
        let custom = try archive.save(11, replacing: empty, in: app)
        XCTAssertEqual(try archive.read(from: other).value, 11)
        XCTAssertTrue(CorePresentationPolicy.archiveChoices(including: custom.value).contains(11))
        let fresh = try archive.save(0, replacing: custom, in: other)
        XCTAssertThrowsError(try archive.save(7, replacing: custom, in: app))
        XCTAssertEqual(try archive.read(from: app).revision, fresh.revision)
        XCTAssertEqual(try archive.read(from: app).value, 0)
        #else
        throw XCTSkip("Requires a disposable simulator")
        #endif
    }

    @MainActor
    func testManualConnectionReopensWithOneAccountAndCoreProfiles() throws {
        #if targetEnvironment(simulator)
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let url = dir.appendingPathComponent("manual-models.db")
        let runtime = try IOSApplicationRuntime(databaseURL: url)
        let service = IOSModelConnectionService(application: runtime)
        let name = "设备内测试 \(UUID().uuidString)"
        let address = "http://127.0.0.1:19975/v1"
        let wire = "chat_completions"
        let first = try service.create(name: name, endpoint: address, wireProtocol: wire,
                                       secret: "ios-isolated-first", modelID: "project-a")
        var refs = Set<String>()
        defer { for ref in refs { service.credentials.delete(ref) } }
        let firstRef = try service.credential(connectionID: first.id, endpoint: address, wireProtocol: wire).reference
        refs.insert(firstRef)
        let next = try service.create(name: name, endpoint: address, wireProtocol: wire,
                                      secret: "ios-isolated-second", modelID: "project-b")
        let current = try service.credential(connectionID: next.id, endpoint: address, wireProtocol: wire)
        refs.insert(current.reference)
        XCTAssertEqual(first.id, next.id)
        XCTAssertEqual(first.document.connection.account_id, next.document.connection.account_id)
        XCTAssertNotEqual(firstRef, current.reference)
        XCTAssertNil(service.credentials.read(firstRef))
        XCTAssertEqual(current.secret, "ios-isolated-second")
        let reopened = IOSModelConnectionService(application: try IOSApplicationRuntime(databaseURL: url))
        XCTAssertEqual(try reopened.accounts().map(\.id), [try XCTUnwrap(first.document.connection.account_id)])
        XCTAssertEqual(try reopened.enabledModels(connectionID: first.id), [wire + ":project-a", wire + ":project-b"])
        let profiles = try reopened.application.listModelProfiles().filter { $0.enabled && $0.deletedAtMs == nil }
        XCTAssertEqual(profiles.count, 2)
        for profile in profiles {
            let source = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(profile.sourceJSON.utf8)) as? [String: Any])
            XCTAssertEqual(source["credentialAccount"] as? String, current.reference)
            XCTAssertEqual(source["connectionID"] as? String, first.id)
            XCTAssertFalse(profile.sourceJSON.contains("ios-isolated"))
            let model = try XCTUnwrap(ModelSelectionManager.modelInfo(from: profile))
            let resolved = try ModelSelectionManager.resolvedCloudProfileForRun(model, using: reopened.application)
            XCTAssertNil(resolved.chatGPTPlan)
            XCTAssertTrue(resolved.model.apiKey == current.secret)
        }
        service.credentials.delete(current.reference)
        let model = try XCTUnwrap(profiles.first.flatMap(ModelSelectionManager.modelInfo(from:)))
        XCTAssertThrowsError(try ModelSelectionManager.resolvedCloudProfileForRun(model, using: reopened.application)) {
            XCTAssertTrue($0 is IOSCloudRunCredentialResolutionError)
        }
        #else
        throw XCTSkip("Simulator only")
        #endif
    }

    @MainActor
    func testDeviceGoalInspectorUsesEmbeddedControls() async throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let runtime = try IOSApplicationRuntime(databaseURL: dir.appendingPathComponent("goals.db"))
        let now = Int64(Date().timeIntervalSince1970 * 1000)
        let owner = UUID().uuidString
        try runtime.createConversation(id: owner, title: "核对发布计划", settingsJSON: "{}", createdAtMs: now, updatedAtMs: now)
        let container = ServiceContainer(applicationRuntime: runtime)
        let manager = try XCTUnwrap(container.chatManager)
        let start = AppleGoalControl(action: .start,
            objective: "Release checklist · 核对变更并整理多平台发布说明", constraints: ["仅查看本机资料", "保留所有未完成的草稿"])
        let payload = try AppleJSONCodec.decoder.decode(AgentCoreJSONValue.self, from: AppleJSONCodec.encoder.encode(start))
        let receipt: AgentCoreJSONValue = try await runtime.executeMutationAsync(
            AgentCoreJSONValue.object(["type": .string("step_goal"), "conversation_id": .string(owner),
                "host_available": .bool(false), "control": payload]))
        XCTAssertEqual(receipt.objectFields?.string("operation_id"), start.operationId)
        let initial = try await manager.loadConversationProgress(conversationID: owner)
        let projection = try XCTUnwrap(initial.facts?.goal_projection)
        let goal = try XCTUnwrap(projection.active)
        let paused = try await manager.controlConversationGoal(conversationID: owner,
            control: .init(action: .pause, expectedGoalId: goal.id, expectedControlToken: projection.control_token))
        XCTAssertTrue(paused)
        let ownerID = try XCTUnwrap(UUID(uuidString: owner))
        manager.currentConversationId = ownerID
        let progress = try await manager.loadConversationProgress(conversationID: owner)
        XCTAssertEqual(progress.facts?.goal_projection?.active?.status, "paused")
        XCTAssertEqual(progress.facts?.goal_projection?.active?.constraints, start.constraints)
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        for scheme in [ColorScheme.light, .dark] {
            let window = UIWindow(windowScene: scene)
            defer { window.isHidden = true }
            let page = IOSConversationInspector(pane: .goals, conversationID: owner, displayCache: .init(),
                loadProgress: { try await manager.loadConversationProgress(conversationID: $0) },
                submitGoalControl: { try await manager.controlConversationGoal(conversationID: $0, control: $1) },
                controlDispatch: { try await manager.controlDispatch(conversationID: $0, action: $1, id: $2, prompt: $3) },
                documents: [], processingState: .idle)
                .environmentObject(container).environment(\.locale, Locale(identifier: "zh-Hans"))
                .environment(\.colorScheme, scheme)
            window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
            window.rootViewController = UIHostingController(rootView: page)
            window.isHidden = false
            let deadline = ContinuousClock.now.advanced(by: .seconds(7))
            var appeared = false
            repeat {
                try await Task.sleep(for: .milliseconds(240))
                let image = UIGraphicsImageRenderer(bounds: window.bounds).image { _ in
                    window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
                }
                if let out = ProcessInfo.processInfo.environment["NOLA_MOBILE_VISUAL_AUDIT_DIR"] {
                    try XCTUnwrap(image.pngData()).write(to: URL(filePath: out).appendingPathComponent("ios_goal-inspector_\(scheme).png"), options: .atomic)
                }
                let words = try await Self.displayedText(XCTUnwrap(image.cgImage))
                if words.contains("release") { appeared = true; break }
            } while ContinuousClock.now < deadline
            XCTAssertTrue(appeared)
        }
        let wake = now + 3_600_000
        let scheduled = try await manager.controlConversationGoal(conversationID: owner, control: .init(action: .schedule,
            expectedGoalId: goal.id, expectedControlToken: progress.facts?.goal_projection?.control_token, wakeAtEpochMs: wake))
        XCTAssertTrue(scheduled)
        let next = try await manager.loadConversationProgress(conversationID: owner)
        XCTAssertEqual(next.facts?.goal_projection?.active?.next_wake_at_epoch_ms, wake)
        let execution = try XCTUnwrap(manager.selectedExecution)
        let firstTimer = try XCTUnwrap(execution.localGoalDriverID)
        manager.currentConversationId = nil
        XCTAssertNil(execution.localGoalDriver)
        manager.currentConversationId = ownerID
        let restoredTimer = try XCTUnwrap(execution.localGoalDriverID)
        XCTAssertNotEqual(firstTimer, restoredTimer)
        try await Task.sleep(for: .milliseconds(120))
        XCTAssertEqual(execution.localGoalDriverID, restoredTimer)
        await manager.finishBackgroundGraceTeardown()
        XCTAssertNil(execution.localGoalDriver)
        let retained = try await manager.loadConversationProgress(conversationID: owner)
        XCTAssertEqual(retained.facts?.goal_projection?.active?.next_wake_at_epoch_ms, wake)
        let cancelled = try await manager.controlConversationGoal(conversationID: owner, control: .init(action: .cancel,
            expectedGoalId: goal.id, expectedControlToken: next.facts?.goal_projection?.control_token))
        XCTAssertTrue(cancelled)
        let last = try await manager.loadConversationProgress(conversationID: owner)
        XCTAssertEqual(last.facts?.goal_projection?.active?.status, "cancelled")
    }

    @MainActor
    func testLargeHostTaskStreamAndReconnect() async throws {
        guard let cfg = loadBootstrapEnv(), let base = URL(string: cfg.host_url), base.host == "127.0.0.1" else {
            throw XCTSkip("Requires the isolated mobile E2E Host")
        }
        let ownerFile = URL(filePath: cfg.fixture_dir).appendingPathComponent("task-owner.txt")
        let owner = try String(contentsOf: ownerFile, encoding: .utf8)
        let fixture = URL(filePath: cfg.fixture_dir)
        let hostID = try String(contentsOf: fixture.appendingPathComponent("task-host.txt"), encoding: .utf8)
        let epoch = try String(contentsOf: fixture.appendingPathComponent("task-epoch.txt"), encoding: .utf8)
        let provider = WebAgentProvider(config: .init(baseURL: base, token: cfg.token, expectedHostId: hostID))
        let snapshot = try await provider.conversationProgress(conversationID: owner, expectedSourceStoreEpoch: epoch)
        XCTAssertEqual(snapshot.plan?.conversation_id, owner)
        XCTAssertEqual(snapshot.plan?.todos.count, 96)
        XCTAssertEqual(snapshot.facts?.conversation_id, owner)
        var rejected = provider.taskProjectionEvents(conversationId: owner, afterCursor: 0, expectedSourceStoreEpoch: "other-store").makeAsyncIterator()
        do {
            _ = try await rejected.next()
            XCTFail("A different store must not stream task events")
        } catch IOSRunObservationTransportError.http(let status) {
            XCTAssertEqual(status, 409)
        }
        var cursor: UInt64 = 0
        for attempt in 1...2 {
            let started = ProcessInfo.processInfo.systemUptime
            let stream = provider.taskProjectionEvents(conversationId: owner, afterCursor: cursor, expectedSourceStoreEpoch: epoch)
            var iterator = stream.makeAsyncIterator()
            let event = try await iterator.next()
            let received = try XCTUnwrap(event)
            let elapsed = Int((ProcessInfo.processInfo.systemUptime - started) * 1000)
            let rows = try XCTUnwrap(received.items)
            XCTAssertEqual(received.conversationId, owner)
            XCTAssertGreaterThanOrEqual(received.cursor, cursor)
            XCTAssertEqual(rows.count, 96)
            XCTAssertEqual(rows.first?.title, "任务 0 " + String(repeating: "复核图像和工具回执🌍", count: 24))
            XCTAssertEqual(rows.last?.id, "mobile-95")
            XCTAssertEqual(rows.last?.status, "in_progress")
            cursor = received.cursor
            print("NOLA_HOST_TASK_STREAM attempt=\(attempt) count=\(rows.count) elapsed_ms=\(elapsed)")
        }
    }

    func testPreviewReadsOnlyBoundHostAndConversation() async throws {
        guard let cfg = loadBootstrapEnv(), let base = URL(string: cfg.host_url), base.host == "127.0.0.1" else {
            throw XCTSkip("Requires the isolated mobile E2E host")
        }
        let owner = "mobile-scope-a"
        let path = "/api/chat/conversations/\(owner)/resources/mobile-photo"
        func request(_ url: String, token: String?, owner: String = "mobile-scope-a", baseURL: URL? = nil) -> ChatImageResource {
            ChatImageResource(uri: url, conversationID: owner, artifactID: nil, baseURL: baseURL ?? base, pin: nil, explicitToken: token)
        }
        let resource = request(path, token: cfg.token)
        let first = try await resource.load()
        XCTAssertEqual(first.size, CGSize(width: 320, height: 240))
        let absolute = try await request(cfg.host_url + path, token: cfg.token).load()
        XCTAssertEqual(absolute.size, first.size)
        let fixture = URL(filePath: cfg.fixture_dir).appendingPathComponent("source_photo.png").absoluteString
        let local = try await ChatImageResource(uri: fixture, conversationID: owner, artifactID: nil,
                                                baseURL: nil, pin: nil, explicitToken: nil).load()
        XCTAssertEqual(local.size, first.size)
        let alternate = try XCTUnwrap(URL(string: cfg.host_url.replacingOccurrences(of: "127.0.0.1", with: "localhost")))
        let failures: [(String, ChatImageResource)] = [
            ("replaced credential", request(path, token: "invalid-e2e-token")),
            ("unpaired host", request(path, token: nil)),
            ("other conversation", request(path, token: cfg.token, owner: "mobile-scope-b")),
            ("other origin", request(cfg.host_url + path, token: cfg.token, baseURL: alternate)),
            ("local file in host mode", request(fixture, token: cfg.token)),
        ]
        for (caseName, invalid) in failures {
            do {
                _ = try await invalid.load()
                XCTFail("Preview must not use the previous image for \(caseName)")
            } catch is CancellationError { throw CancellationError() }
            catch {}
        }
        let restored = try await resource.load()
        XCTAssertEqual(restored.size, first.size)
    }

    @MainActor
    func testPhoneCanManageWorkerPairingOnConnectedHost() async throws {
        guard let cfg = loadBootstrapEnv(), let base = URL(string: cfg.host_url), base.host == "127.0.0.1" else {
            throw XCTSkip("Requires the isolated mobile E2E host")
        }
        let client = try WebAgentProvider.makeEndpoint(baseURL: base, token: cfg.token, registerPairedTailcat: false)
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
            .first { $0.activationState == .foregroundActive })
        for scheme in [ColorScheme.light, .dark] {
            let model = AppleWorkerPairing(client: client)
            await model.refresh()
            XCTAssertTrue(model.loaded && !model.readFailed)
            let known = Set(model.entries.map(\.id))
            model.draft.os = scheme == .light ? "windows" : "macos"
            model.draft.modelSource = scheme == .light ? "host" : "worker"
            if scheme == .dark {
                await model.issue()
                XCTAssertNotNil(model.invitation)
            }
            let window = UIWindow(windowScene: scene)
            window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
            let content = AppleWorkerPairingSheet(model: model)
                .environment(\.locale, Locale(identifier: "zh-Hans"))
                .environment(\.scenePhase, .active)
                .redacted(reason: .privacy)
            let controller = UIHostingController(rootView: content)
            window.rootViewController = controller
            window.isHidden = false
            defer { window.isHidden = true }
            try await Task.sleep(for: .milliseconds(400))
            let image = UIGraphicsImageRenderer(bounds: window.bounds).image { _ in
                window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
            }
            let shot = XCTAttachment(image: image)
            shot.name = "worker-pairing-\(scheme)"
            shot.lifetime = .keepAlways
            add(shot)
            if let out = ProcessInfo.processInfo.environment["NOLA_MOBILE_VISUAL_AUDIT_DIR"] {
                let png = try XCTUnwrap(image.pngData())
                try png.write(to: URL(filePath: out).appendingPathComponent("ios_worker-pairing_\(scheme).png"), options: .atomic)
            }
            if scheme == .light { await model.issue() }
            let invite = try XCTUnwrap(model.invitation)
            let record = try XCTUnwrap(model.entries.first { $0.id == invite.id })
            XCTAssertEqual(record.os, model.draft.os)
            XCTAssertEqual(record.source, model.draft.modelSource)
            await model.revoke(record)
            XCTAssertTrue(model.invitation == nil && !model.actionFailed)
            let current = try await AppleWorkerPairingAPI.list(client)
            XCTAssertEqual(Set(current.map(\.id)), known)
        }
    }

    @MainActor
    func testPhoneReviewsProjectChangeBeforeSendingRealCommand() async throws {
        guard let cfg = loadBootstrapEnv(), let base = URL(string: cfg.host_url), base.host == "127.0.0.1" else {
            throw XCTSkip("Requires the isolated mobile E2E host")
        }
        let owner = try String(contentsOf: URL(filePath: cfg.fixture_dir).appendingPathComponent("worker-owner.txt"), encoding: .utf8)
        let client = try WebAgentProvider.makeEndpoint(baseURL: base, token: cfg.token, registerPairedTailcat: false)
        let session = AppleVerifySession(client: client, owner: owner)
        let settings = try await WebAgentProvider.fetchHostAgentSettings(baseURL: base, token: cfg.token)
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
            .first { $0.activationState == .foregroundActive })
        func capture(_ name: String) async throws {
            guard let out = ProcessInfo.processInfo.environment["NOLA_MOBILE_VISUAL_AUDIT_DIR"] else { return }
            for scheme in [ColorScheme.light, .dark] {
                let window = UIWindow(windowScene: scene)
                window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
                let content = Group {
                    if name == "overview" {
                        IOSHostWorkspacePickerSheet(
                            hostDisplayName: settings.host_identity?.effectiveDisplayName ?? base.host ?? "",
                            baseURL: base, token: cfg.token, pinnedCertificateSHA256: nil,
                            conversationId: "", currentWorkspaceRoot: settings.effectiveWorkspaceRoot,
                            isScratchWorkspace: settings.is_scratch_workspace ?? false,
                            hostModels: settings.model_profiles.filter(\.enabled),
                            defaultModelProfileID: settings.defaultModelProfileID, defaultModelID: settings.defaultModelID
                        )
                    } else if name == "workspace" {
                        IOSHostWorkspacePickerSheet(
                            hostDisplayName: settings.host_identity?.effectiveDisplayName ?? base.host ?? "",
                            baseURL: base, token: cfg.token, pinnedCertificateSHA256: nil,
                            conversationId: owner, currentWorkspaceRoot: session.repository, isScratchWorkspace: false,
                            hostModels: settings.model_profiles.filter(\.enabled),
                            defaultModelProfileID: settings.defaultModelProfileID, defaultModelID: settings.defaultModelID,
                            onWorkspaceUpdated: { _, _ in Task { await session.refresh(manual: true) } }
                        )
                    } else {
                        IOSWorkerTaskEditor(session: session) {}
                    }
                }
                    .environment(\.locale, Locale(identifier: "zh-Hans"))
                    .environment(\.scenePhase, .active)
                window.rootViewController = UIHostingController(rootView: content)
                window.isHidden = false
                defer { window.isHidden = true }
                try await Task.sleep(for: .milliseconds(400))
                let image = UIGraphicsImageRenderer(bounds: window.bounds).image { _ in
                    window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
                }
                let png = try XCTUnwrap(image.pngData())
                try png.write(to: URL(filePath: out).appendingPathComponent("ios_worker-\(name)_\(scheme).png"), options: .atomic)
            }
        }
        await session.refresh(manual: true)
        let root = session.repository
        XCTAssertTrue(root.hasSuffix("/workspace/checks"), session.issue ?? "Missing project")
        XCTAssertNotEqual(root, settings.effectiveWorkspaceRoot)
        try await capture("workspace")
        try await capture("overview")
        let boundRoot = try await AppleRemoteHostAPI.conversationWorkspace(client, owner: owner)
        XCTAssertEqual(boundRoot, root)
        let specialOwner = "mobile +协作?region=a#1"
        let prior = try await AppleRemoteHostAPI.conversationWorkspace(client, owner: specialOwner)
        let changed = try await WebAgentProvider.updateConversationWorkspace(
            baseURL: base, token: cfg.token, conversationId: specialOwner, workspaceRoot: root)
        XCTAssertEqual(changed.workspaceRoot, root)
        let selected = try await AppleRemoteHostAPI.conversationWorkspace(client, owner: specialOwner)
        XCTAssertEqual(selected, root)
        // This disposable Bot starts in the Host's private Bot storage.
        // A user-supplied path into that storage must remain blocked.
        XCTAssertFalse(prior.isEmpty)
        do {
            _ = try await WebAgentProvider.updateConversationWorkspace(
                baseURL: base, token: cfg.token, conversationId: specialOwner, workspaceRoot: prior)
            XCTFail("Host accepted a private Bot directory as an external workspace")
        } catch is CancellationError { throw CancellationError() }
        catch {}
        let stillSelected = try await AppleRemoteHostAPI.conversationWorkspace(client, owner: specialOwner)
        XCTAssertEqual(stillSelected, root)
        XCTAssertFalse(session.forModel)
        XCTAssertEqual(session.target?.members.first?.name, "mobile-worker")
        let baseline = try XCTUnwrap(session.runs)
        session.command = "cat sample.txt"
        try await capture("task")
        session.review()
        XCTAssertNotNil(session.confirmation)
        try await capture("confirm")
        _ = try await AppleRemoteHostAPI.updateConversationWorkspace(
            endpoint: client, conversationID: owner, workspaceRoot: cfg.workspace_dir)
        await session.send()
        XCTAssertEqual(session.issue, "projectChanged")
        XCTAssertNil(session.confirmation)
        XCTAssertEqual(session.command, "cat sample.txt")
        XCTAssertEqual(session.runs, baseline)
        _ = try await AppleRemoteHostAPI.updateConversationWorkspace(
            endpoint: client, conversationID: owner, workspaceRoot: root)
        await session.refresh(manual: true)
        XCTAssertEqual(session.repository, root)
        session.review()
        await session.send()
        let id = try XCTUnwrap(session.selectedRun, session.issue ?? "No run")
        XCTAssertTrue(session.showingHistory)
        XCTAssertTrue(session.command.isEmpty)
        let deadline = Date().addingTimeInterval(30)
        while session.runs?.first(where: { $0.id == id })?.run.phase == "VERIFYING" && Date() < deadline {
            try await Task.sleep(for: .milliseconds(400))
            await session.refresh()
        }
        let result = try XCTUnwrap(session.runs?.first { $0.id == id })
        XCTAssertEqual(result.run.phase, "AWAITING_APPROVAL")
        XCTAssertEqual(result.run.repo_root, root)
        XCTAssertEqual(result.currentJobs.first?.claimed_by_node_id, "mobile-worker")
        XCTAssertTrue(result.currentJobs.first?.summary?.contains("Nola mobile checks") == true)
        let unrelated = try await AppleVerifyHostAPI.fetchRuns(client, owner: "mobile-scope-b")
        XCTAssertFalse(unrelated.contains { $0.id == id })
        await session.decide(result.run, .approve)
        XCTAssertNotNil(session.runs?.first { $0.id == id }?.verifiedBranch)
    }

    @MainActor
    func testAssignedBotOnPairedDevice() async throws {
        guard let cfg = loadBootstrapEnv(), let base = URL(string: cfg.host_url), base.host == "127.0.0.1",
              let runID = ProcessInfo.processInfo.environment["NOLA_E2E_ASSIGNED_RUN"] else {
            throw XCTSkip("Requires real_bot_delegation_e2e.py --ios-simulator")
        }
        let client = try WebAgentProvider.makeEndpoint(baseURL: base, token: cfg.token, registerPairedTailcat: false)
        let owner = "external_mcp_bridge"
        let runs = try await AppleVerifyHostAPI.fetchRuns(client, owner: owner)
        let entry = try XCTUnwrap(runs.first { $0.id == runID })
        XCTAssertNil(entry.run.snapshotID)
        XCTAssertFalse(entry.run.requiresApproval)
        let job = try XCTUnwrap(entry.currentJobs.first)
        XCTAssertEqual(job.assignment?.kind, "node_bot")
        XCTAssertEqual(job.assignment?.targetNodeID, "review-device")
        XCTAssertNil(job.claimed_by_node_id)
        XCTAssertEqual(entry.statusKey, "awaitingClaim")
        XCTAssertFalse(entry.showsJobStatus)
        let labels = AppleWorkerText(Locale(identifier: "zh-Hans"))
        XCTAssertEqual(job.heading(labels), "Analyst")
        XCTAssertTrue(job.assignmentDetail(labels)?.contains("review-device") == true)
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
            .first { $0.activationState == .foregroundActive })
        for scheme in [ColorScheme.light, .dark] {
            let window = UIWindow(windowScene: scene)
            window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
            func panel(_ expanded: Bool) -> some View {
                IOSVerifyPanel(client: client, owner: owner, showingSheet: .constant(expanded))
                    .environment(\.locale, Locale(identifier: "zh-Hans"))
                    .environment(\.scenePhase, .active)
            }
            let controller = UIHostingController(rootView: panel(false))
            window.rootViewController = controller
            window.isHidden = false
            defer { window.isHidden = true }
            try await Task.sleep(for: .milliseconds(150))
            controller.rootView = panel(true)
            let deadline = Date().addingTimeInterval(8)
            while controller.presentedViewController?.viewIfLoaded?.window == nil && Date() < deadline {
                try await Task.sleep(for: .milliseconds(60))
            }
            let shown = try XCTUnwrap(controller.presentedViewController)
            try await Task.sleep(for: .milliseconds(850))
            let image = UIGraphicsImageRenderer(bounds: window.bounds).image { _ in
                window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
            }
            let shot = XCTAttachment(image: image)
            shot.name = "assigned-bot-\(scheme)"
            shot.lifetime = .keepAlways
            add(shot)
            if let out = ProcessInfo.processInfo.environment["NOLA_MOBILE_VISUAL_AUDIT_DIR"] {
                let png = try XCTUnwrap(image.pngData())
                try png.write(to: URL(filePath: out).appendingPathComponent("ios_assigned-bot_\(scheme).png"), options: .atomic)
            }
            shown.dismiss(animated: false)
        }
    }

    @MainActor
    func testPairedHostNodeSheetLightAndDark() async throws {
        guard let cfg = loadBootstrapEnv(), let base = URL(string: cfg.host_url), base.host == "127.0.0.1" else {
            throw XCTSkip("Requires the isolated mobile E2E host")
        }
        let client = try WebAgentProvider.makeEndpoint(baseURL: base, token: cfg.token, registerPairedTailcat: false)
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first { $0.activationState == .foregroundActive })
        func panel(_ expanded: Bool) -> some View {
            // A standalone UIKit test window does not inherit the app's SwiftUI scene environment.
            IOSVerifyPanel(client: client, owner: "mobile-scope-a", showingSheet: .constant(expanded))
                .environment(\.scenePhase, scene.activationState == .foregroundActive ? .active : .inactive)
        }
        let runs = try await AppleVerifyHostAPI.fetchRuns(client, owner: "mobile-scope-a")
        let snapshot = String(try XCTUnwrap(runs.first?.run.snapshot_oid).prefix(12))
        XCTAssertEqual(snapshot.count, 12)
        let host = try await AppleVerifyHostAPI.fetchNodes(client).host
        for scheme in [ColorScheme.light, .dark] {
            let window = UIWindow(windowScene: scene)
            window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
            let controller = UIHostingController(rootView: panel(false))
            window.rootViewController = controller
            window.isHidden = false
            defer { window.isHidden = true }
            try await Task.sleep(for: .milliseconds(150))
            controller.rootView = panel(true)
            let deadline = Date().addingTimeInterval(8)
            while controller.presentedViewController?.viewIfLoaded?.window == nil && Date() < deadline {
                try await Task.sleep(for: .milliseconds(60))
            }
            let shown = try XCTUnwrap(controller.presentedViewController)
            try await Task.sleep(for: .milliseconds(650))
            var image = UIImage()
            var displayed = false
            var words = ""
            repeat {
                image = UIGraphicsImageRenderer(bounds: window.bounds).image { _ in
                    window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
                }
                words = try await Self.displayedText(try XCTUnwrap(image.cgImage))
                // Vision occasionally interprets the leading lowercase f as a plus.
                // Require eight consecutive characters from the real 12-digit label.
                displayed = words.contains(host.os.lowercased()) && (0...4).contains { offset in
                    words.contains(snapshot.dropFirst(offset).prefix(8))
                }
                if displayed { break }
                try await Task.sleep(for: .milliseconds(180))
            } while Date() < deadline
            let shot = XCTAttachment(image: image)
            shot.name = "host-checks-\(scheme)"
            shot.lifetime = .keepAlways
            add(shot)
            if let out = ProcessInfo.processInfo.environment["NOLA_MOBILE_VISUAL_AUDIT_DIR"] {
                let png = try XCTUnwrap(image.pngData())
                try png.write(to: URL(filePath: out).appendingPathComponent("ios_host-checks_\(scheme).png"), options: .atomic)
            }
            XCTAssertTrue(displayed, "Missing Host \(host.os) or snapshot \(snapshot) in rendered sheet (\(words.prefix(350)))")
            shown.dismiss(animated: false)
        }
    }

    // The SwiftUI content of a standalone UIKit window may not publish a
    // UIAccessibility container. Verify the actual rendered text in that case.
    nonisolated private static func displayedText(_ image: CGImage) async throws -> String {
        let request = VNRecognizeTextRequest()
        request.recognitionLevel = .accurate
        request.recognitionLanguages = ["zh-Hans", "en-US"]
        request.usesLanguageCorrection = false
        try VNImageRequestHandler(cgImage: image).perform([request])
        return (request.results ?? []).flatMap { $0.topCandidates(3) }
            .map { $0.string.lowercased().filter { !$0.isWhitespace } }.joined(separator: " ")
    }

    @MainActor
    func testPairedWorkerStatusScopedChecksAndBotConversation() async throws {
        guard let cfg = loadBootstrapEnv(), let baseURL = URL(string: cfg.host_url), baseURL.host == "127.0.0.1" else {
            throw XCTSkip("Requires the isolated mobile E2E host")
        }
        let endpoint = try WebAgentProvider.makeEndpoint(baseURL: baseURL, token: cfg.token, registerPairedTailcat: false)
        let nodes = try await AppleVerifyHostAPI.fetchNodes(endpoint)
        XCTAssertTrue(nodes.ok)
        XCTAssertEqual(nodes.host.total_nodes, nodes.nodes.count)
        let runs = try await AppleVerifyHostAPI.fetchRuns(endpoint, owner: "mobile-scope-a")
        XCTAssertEqual(runs.count, 1)
        XCTAssertEqual(runs.first?.run.conversation_id, "mobile-scope-a")
        let other = try await AppleVerifyHostAPI.fetchRuns(endpoint, owner: "mobile-scope-b")
        XCTAssertEqual(other.count, 1)
        XCTAssertNotEqual(runs.first?.run.run_id, other.first?.run.run_id)
        let empty = try await AppleVerifyHostAPI.fetchRuns(endpoint, owner: "no checks & conversation_id=mobile-scope-b")
        XCTAssertTrue(empty.isEmpty)

        let (healthData, _) = try await URLSession.shared.data(from: baseURL.appendingPathComponent("api/health"))
        let health = try XCTUnwrap(JSONSerialization.jsonObject(with: healthData) as? [String: Any])
        let hostID = try XCTUnwrap((health["host"] as? [String: Any])?["id"] as? String)
        let settings = try await WebAgentProvider.fetchHostAgentSettings(
            baseURL: baseURL, token: cfg.token, modelsOnly: true, expectedHostID: hostID
        )
        XCTAssertEqual(settings.host_identity?.id, hostID)
        XCTAssertEqual(settings.host_identity?.permission_protocol_version, WebAgentProvider.hostPermissionProtocolVersion)
        let bots = try await IOSRemoteBotAPI.list(endpoint)
        XCTAssertFalse(bots.contains { $0.name == "Desktop Only" })
        let bot = try XCTUnwrap(bots.first { $0.name == "Mobile Partner" })
        let id = UUID()
        let binding = try await IOSRemoteBotAPI.create(endpoint, botID: bot.id, id: id)
        XCTAssertEqual(binding.conversationID, id)
        XCTAssertEqual(binding.permission, .cautious)
        do {
            _ = try await IOSRemoteBotAPI.create(endpoint, botID: bot.id, id: id)
            XCTFail("Repeated creation must not replace an existing conversation")
        } catch AppleRemoteHostClientError.http { }

        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let runtime = try IOSApplicationRuntime(databaseURL: dir.appendingPathComponent("bot.db"))
        let store = try LocalConversationStore(applicationRuntime: runtime)
        let model = ModelInfo(id: "web-backend:local-host", name: "Web Host", source: "web", isLocal: false, baseURL: cfg.host_url)
        try store.attachHostBot(binding, model: model, parameters: .webAlignedCloudDefaults)
        let invalidID = UUID().uuidString
        XCTAssertThrowsError(try runtime.createConversation(id: invalidID, title: "Invalid setup",
            settingsJSON: "[]", createdAtMs: 1, updatedAtMs: 1))
        XCTAssertNil(try runtime.loadConversationHeader(id: invalidID))
        let loaded = try XCTUnwrap(store.getConversation(conversationId: id))
        XCTAssertEqual(loaded.botIdentity, binding.identity)
        XCTAssertEqual(loaded.permissionMode, .cautious)
        XCTAssertEqual(loaded.selectedModelInfo?.baseURL, cfg.host_url)
        XCTAssertTrue(loaded.selectedModelInfo?.isWebBackend == true)
        XCTAssertThrowsError(try store.attachHostBot(binding, model: model, parameters: .webAlignedCloudDefaults))
        try store.attachHostBot(binding, model: model, parameters: .webAlignedCloudDefaults, recovering: true)
        let unrelated = ModelInfo(id: model.id, name: model.name, source: model.source, isLocal: false,
                                  baseURL: cfg.host_url, tlsCertificateSHA256: String(repeating: "a", count: 64))
        XCTAssertThrowsError(try store.attachHostBot(binding, model: unrelated, parameters: .webAlignedCloudDefaults,
                                                     recovering: true))
        XCTAssertEqual(try store.getAllConversations().count, 1)
    }

    @MainActor
    func testPagedConversationAndArchivedSearchAfterReopening() async throws {
        #if targetEnvironment(simulator)
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let url = directory.appendingPathComponent("archived-search.db")
        let id: UUID
        let marker = "FOLDED-QA-245"
        let family = "👩🏽‍💻"
        let archived = String(repeating: family, count: 210) + marker
        do {
            let runtime = try IOSApplicationRuntime(databaseURL: url)
            let store = try LocalConversationStore(applicationRuntime: runtime)
            id = try store.createConversation(title: "归档检索", language: "zh-Hans").id
            let rows = (0..<265).map { index -> ConversationMessage in
                let text: String
                switch index {
                case 0: text = "SNAP-104"
                case 1: text = archived
                case 264: text = "Active \(marker)"
                default: text = "第 \(index) 条消息"
                }
                return ConversationMessage(
                    conversationId: id, role: index.isMultiple(of: 2) ? .user : .assistant,
                    text: text,
                    createdAt: Date(timeIntervalSince1970: 1_700_000_000 + Double(index))
                )
            }
            try store.importMessages(conversationId: id, messages: rows, source: .externalArchive)
            let history = try store.getMessages(conversationId: id, limit: 0)
            XCTAssertEqual(history.map(\.text), rows.map(\.text))
            let source = try store.prepareContextCompaction(conversationId: id)
            let input = AgentCoreContextPrepareInput(
                messages: history.map {
                    AgentCoreContextPrepareMessage(id: $0.canonicalMessageID, role: $0.role.rawValue, content: $0.text)
                },
                platform: .ios, budget: .init(contextWindowTokens: 32_768), mode: .forceSummary
            )
            let plan = try store.prepareContextMaintenance(source: source, input: input)
            let archive = try XCTUnwrap(plan.output.archiveRequest)
            XCTAssertTrue(archive.messageIds.contains(history[1].canonicalMessageID))
            XCTAssertFalse(archive.messageIds.contains(history[264].canonicalMessageID))
            try store.commitContextMaintenance(plan: plan, validatedSource: store.prepareContextCompaction(conversationId: id),
                                               currentInput: input, summary: "保留会话摘要 ATLAS-607")
        }
        let runtime = try IOSApplicationRuntime(databaseURL: url)
        let store = try LocalConversationStore(applicationRuntime: runtime)
        let manager = DefaultContextManager(store: store, profileStore: CanonicalChatMemoryProfileStore(applicationRuntime: runtime))
        let active = try await runtime.hasActiveConversationRun(id: id)
        XCTAssertFalse(active)
        let tail = try store.getMessages(conversationId: id, limit: 130)
        XCTAssertEqual(tail.count, 130)
        XCTAssertEqual(tail.first?.text, "第 135 条消息")
        XCTAssertEqual(tail.last?.text, "Active \(marker)")
        let matches = try await manager.searchRawMemory(for: id, query: marker.lowercased())
        XCTAssertEqual(matches.map(\.source), [.archivedMessage])
        let preview = try XCTUnwrap(matches.first?.preview)
        XCTAssertTrue(preview.hasPrefix("…" + family))
        XCTAssertTrue(preview.hasSuffix(marker))
        let snapshot = try await manager.searchRawMemory(for: id, query: "SNAP-104")
        let summary = try await manager.searchRawMemory(for: id, query: "ATLAS-607")
        let missing = try await manager.searchRawMemory(for: id, query: "UNMATCHED-245")
        XCTAssertTrue(snapshot.contains { $0.source == .compactSnapshot })
        XCTAssertTrue(summary.contains { $0.source == .sessionMemory })
        XCTAssertTrue(missing.isEmpty)
        #else
        throw XCTSkip("Uses an isolated simulator database")
        #endif
    }

    @MainActor
    func testLocalConversationExportsCompleteUTF8Transcript() async throws {
        #if targetEnvironment(simulator)
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let runtime = try IOSApplicationRuntime(databaseURL: dir.appendingPathComponent("transcript.db"))
        let store = try LocalConversationStore(applicationRuntime: runtime)
        let id = try store.createConversation(title: "真实导出", language: "zh-Hans").id
        let longText = String(repeating: "接力 💬 café\n", count: 5_000) + "结尾标记"
        let reply = "已核对完整会话。"
        try store.importMessages(conversationId: id, messages: [
            ConversationMessage(conversationId: id, role: .user, text: longText),
            ConversationMessage(conversationId: id, role: .assistant, text: reply)
        ], source: .externalArchive)
        let source = IOSConversationSource.local(runtime, id.uuidString)
        let state = try await source.status()
        XCTAssertFalse(state.active)
        XCTAssertFalse(state.owned)
        let export = try await source.transcript(locale: "zh-Hans")
        XCTAssertGreaterThan(export.count, 65_536)
        let file = dir.appendingPathComponent("会话.txt")
        try export.write(to: file, options: .atomic)
        let text = try String(contentsOf: file, encoding: .utf8)
        XCTAssertTrue(text.contains(id.uuidString))
        XCTAssertTrue(text.contains(longText))
        XCTAssertTrue(text.contains(reply))
        XCTAssertEqual(text.components(separatedBy: "结尾标记").count, 2)
        XCTAssertEqual(try store.getMessages(conversationId: id, limit: 10).count, 2)
        #else
        throw XCTSkip("Requires an isolated simulator database")
        #endif
    }

    /// Queue plain text, then bind an expert to the same visible text before
    /// consuming Core's receipt. The new draft must survive a switch and reopen.
    @MainActor
    func testQueuedDraftReceiptPreservesNewExpertWithSameText() async throws {
        #if targetEnvironment(simulator)
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let runtime = try IOSApplicationRuntime(databaseURL: dir.appendingPathComponent("draft.db"))
        let store = try LocalConversationStore(applicationRuntime: runtime)
        let owner = try store.createConversation(title: "排队草稿", language: "zh-Hans").id
        let service = IOSAgentRoomService(runtime: runtime)
        let directory = try service.createAgent(name: "审核", description: "核对报告", defaults: .object([:]),
                                                directory: service.directory())
        let agent = try XCTUnwrap(directory.agents.first { $0.name == "审核" })
        let expert = AppleMainExpertSelectionEntry(agentID: agent.id, agentRevision: agent.revision)
        let prefix = "@\(agent.name) "
        let text = prefix + "请核对报告。"
        var drafts = ConversationComposerDraftStore(repository: FileConversationDraftRepository.scoped(to: runtime))
        drafts.select(owner)
        drafts.current.text = text
        let ticket = drafts.textSubmissionTicket()
        let queue = AppleConversationQueue.local(runtime)
        async let receipt = queue.apply(.enqueue(text), to: owner.uuidString)

        var draft = drafts.current
        let insertion = AppleDraftMention.insertion(text: draft.text, range: NSRange(location: 0, length: prefix.utf16.count),
            name: agent.name, expert: expert, mentions: draft.mentions, sourceID: nil, epoch: nil)
        XCTAssertEqual(insertion.text, text)
        draft.text = insertion.text
        draft.mentions = insertion.mentions
        drafts.current = draft
        drafts.select(nil)
        let result = try await receipt
        let item = try XCTUnwrap(result.item)
        XCTAssertEqual(item.content, text)
        XCTAssertEqual(result.queuedMessages, [item])
        XCTAssertFalse(drafts.acknowledgeSubmittedText(ticket))
        drafts.select(owner)
        XCTAssertEqual(drafts.current.mentions, insertion.mentions)
        try drafts.validateForSubmission()
        var reopened = ConversationComposerDraftStore(repository: FileConversationDraftRepository.scoped(to: runtime))
        reopened.select(owner)
        XCTAssertNil(reopened.persistenceError)
        XCTAssertEqual(reopened.current.text, text)
        XCTAssertEqual(try AppleDraftMention.selected(reopened.current.mentions, sourceID: nil, epoch: nil), [expert])
        let snapshot = try runtime.conversationRuntimeSnapshot(conversationID: owner.uuidString)
        XCTAssertEqual(snapshot.control.draftText, text)
        XCTAssertEqual(snapshot.queuedMessages, [item])

        // A side question typed over an existing draft is editor-only. No
        // keystroke may overwrite the persistent draft or its Core mirror.
        let side = "/btw 这条问题不能出现在原会话中"
        for index in side.indices {
            var editor = reopened.current
            editor.text = String(side[...index])
            editor.mentions = []
            reopened.current = editor
        }
        try reopened.validateForSubmission()
        let persisted = try XCTUnwrap(FileConversationDraftRepository.scoped(to: runtime).load(.conversation(owner)))
        XCTAssertEqual(persisted.text, text)
        XCTAssertEqual(persisted.mentions, insertion.mentions)
        let unchanged = try runtime.conversationRuntimeSnapshot(conversationID: owner.uuidString)
        XCTAssertEqual(unchanged.control.draftText, text)
        XCTAssertEqual(unchanged.queuedMessages, [item])
        var restored = ConversationComposerDraftStore(repository: FileConversationDraftRepository.scoped(to: runtime))
        restored.select(owner)
        XCTAssertEqual(restored.current.text, text)
        XCTAssertEqual(restored.current.mentions, insertion.mentions)
        try restored.validateForSubmission()
        #else
        throw XCTSkip("Requires an isolated simulator database")
        #endif
    }

    /// A real embedded turn blocks on request_user_input. Close it from the
    /// main actor while the Rust receiver is waiting, then reuse the session.
    @MainActor
    func testEmbeddedTurnCloseDuringPollAndResume() async throws {
        #if targetEnvironment(simulator)
        let env = ProcessInfo.processInfo.environment
        guard let endpoint = env["NOLA_IOS_PUMP_MODEL_ENDPOINT"], URL(string: endpoint)?.host == "127.0.0.1",
              let model = env["NOLA_IOS_PUMP_MODEL_ID"], !model.isEmpty else {
            throw XCTSkip("Requires an isolated loopback model supporting tools")
        }
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let runtime = try IOSApplicationRuntime(databaseURL: dir.appendingPathComponent("turn.db"))
        let store = try LocalConversationStore(applicationRuntime: runtime)
        let owner = try store.createConversation(title: "取消并继续", language: "zh-Hans").id.uuidString
        func start(_ prompt: String, queuedID: String? = nil) throws -> AppleCoreAgentTurnPump {
            let turn = IOSCanonicalAgentTurnIdentity(userMessageID: UUID())
            var request: [String: Any] = [
                "conversation_id": owner, "run_id": turn.submissionID, "user_message_id": turn.userMessageID,
                "assistant_message_id": turn.assistantMessageID, "prompt": prompt, "resume": true, "stream": true,
                "publish_live_journal": true, "persist_user_message": true, "permission_profile": "cautious",
                "mobile_safe_builtins": true, "route": ["protocol": "openai_chat", "endpoint": endpoint,
                    "model": model, "context_window": 16_384, "max_output_tokens": 512, "api_key": "isolated-e2e"]
            ]
            if let queuedID { request["queued_message_id"] = queuedID }
            return try XCTUnwrap(runtime.withIntelligenceHandle { AppleCoreAgentTurnPump(application: $0, request: request) })
        }
        func next(_ pump: AppleCoreAgentTurnPump, kind: String, field: String) async throws -> String {
            let event = await Task.detached { () -> (String, String?) in
                let deadline = ContinuousClock.now.advanced(by: .seconds(75))
                while ContinuousClock.now < deadline {
                    guard let row = pump.poll(), let name = row["kind"] as? String else { continue }
                    if name == kind {
                        if field == "canonical_error" { return (name, (row[field] as? [String: Any])?["code"] as? String) }
                        return (name, row[field] as? String)
                    }
                    if ["eof", "turn_failed", "turn_completed", "approval_request", "user_question"].contains(name) {
                        return (name, nil)
                    }
                }
                return ("timeout", nil)
            }.value
            return try XCTUnwrap(event.1, "Expected \(kind), received \(event.0)")
        }
        let first = try start("请立即且只调用一次 request_user_input 工具，问题为“报告使用哪种格式？”，选项为“Markdown”和“纯文本”。必须通过工具等待我的选择。收到答案后仅复述答案。")
        defer { first.close() }
        let requestID = try await next(first, kind: "user_question", field: "request_id")
        let marker = "OK-\(Int.random(in: 1000...9999))"
        let prompt = "上一个请求已经取消。请只回复 \(marker)，不要调用工具。"
        let queued = try XCTUnwrap(runtime.enqueueConversationMessage(conversationID: owner, content: prompt, mode: "queue").item)
        XCTAssertThrowsError(try runtime.steerQueuedMessageNow(conversationID: owner, itemID: queued.id, expectedRunID: "")) { error in
            XCTAssertTrue(error is IOSStaleQueuedMessage, "The app must identify and refresh a stale queue")
        }
        let polling = expectation(description: "An active Core receiver is waiting for events")
        let pending = Task.detached {
            polling.fulfill()
            let kind = first.poll(waitMs: 8_000)?["kind"] as? String
            return (kind, ContinuousClock.now)
        }
        await fulfillment(of: [polling], timeout: 5)
        try await Task.sleep(for: .milliseconds(150))
        let started = ContinuousClock.now
        first.close()
        first.cancel()
        first.close()
        XCTAssertLessThan(started.duration(to: .now), .milliseconds(500))
        let (event, receivedAt) = await pending.value
        XCTAssertGreaterThanOrEqual(receivedAt, started)
        XCTAssertNotNil(event)
        XCTAssertNotEqual(event, "idle")
        XCTAssertLessThan(started.duration(to: .now), .seconds(5))
        XCTAssertFalse(first.respond(["request_id": requestID, "answer": "Markdown"]))
        XCTAssertEqual(first.poll()?["kind"] as? String, "eof")
        let deadline = ContinuousClock.now.advanced(by: .seconds(5))
        while try runtime.conversationRuntimeSnapshot(conversationID: owner).activeRunID != nil, ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(50))
        }
        let settled = try runtime.conversationRuntimeSnapshot(conversationID: owner)
        XCTAssertNil(settled.activeRunID)
        XCTAssertTrue(settled.pendingInteractions.isEmpty)
        XCTAssertEqual(settled.queuedMessages, [queued])
        let history = try runtime.loadConversationProjectionV1(id: owner)
        XCTAssertTrue(history.messages.flatMap(\.parts).contains {
            if case .tool(let tool) = $0 { return tool.capabilityID == "request_user_input" && tool.state == .cancelled }
            return false
        })
        let stale = try start(prompt + "?", queuedID: queued.id)
        defer { stale.close() }
        let code = try await next(stale, kind: "turn_failed", field: "canonical_error")
        XCTAssertEqual(code, "queued_message_stale")
        XCTAssertEqual(try runtime.conversationRuntimeSnapshot(conversationID: owner).queuedMessages, [queued])
        let second = try start(prompt, queuedID: queued.id)
        defer { second.close() }
        let reply = try await next(second, kind: "turn_completed", field: "final_text")
        XCTAssertTrue(reply.contains(marker))
        XCTAssertTrue(try runtime.conversationRuntimeSnapshot(conversationID: owner).queuedMessages.isEmpty)
        XCTAssertFalse(try runtime.removeQueuedMessage(conversationID: owner, itemID: queued.id).removed)
        #else
        throw XCTSkip("Requires an isolated simulator database")
        #endif
    }

    @MainActor
    func testDirectModelDataSourceToolsAndScope() async throws {
        guard let cfg = loadBootstrapEnv(), URL(string: cfg.model_url)?.host == "127.0.0.1" else {
            throw XCTSkip("Requires the isolated mobile E2E model endpoint")
        }
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let runtime = try IOSApplicationRuntime(databaseURL: dir.appendingPathComponent("health.db"))
        let store = try LocalConversationStore(applicationRuntime: runtime)
        let owner = try store.createConversation(title: "健康数据", language: "zh-Hans").id
        let other = try store.createConversation(title: "独立会话", language: "zh-Hans").id
        let source = DataSourceType.health.conversationSourceKey
        let manager = DefaultContextManager(store: store, profileStore: CanonicalChatMemoryProfileStore(applicationRuntime: runtime))
        manager.dataSources = [HealthDataSource()]
        let tool = IOSHealthTool(enabled: { true }) { metric, start, _ in
            let today = Calendar.current.isDateInToday(start)
            switch metric {
            case .steps: return .init(value: today ? 6543 : 3210, unit: "steps")
            case .sleep: return today ? nil : .init(value: 7.25, unit: "h")
            default: throw HealthDashboardError.unavailable
            }
        }
        func prepare(_ id: UUID) async throws -> [AgentCoreContextComponent] {
            try await manager.prepareOutboundPayload(for: id, maxTokens: 32768,
                additionalComponents: [], tools: []).contextComponents
        }
        func deliver(_ components: [AgentCoreContextComponent], prompt: String, dataTools: IOSDataSourceTools? = nil) async throws -> String {
            let turn = IOSCanonicalAgentTurnIdentity(userMessageID: UUID())
            let result = try await IOSCoreAgentTurnRunner.run(runtime: runtime, conversationID: owner.uuidString,
                runID: turn.submissionID, userMessageID: turn.userMessageID, assistantMessageID: turn.assistantMessageID,
                prompt: prompt, systemPrompt: "Test conversation",
                systemBlocks: IOSCoreAgentTurnRunner.buildSystemBlocks(from: components),
                route: ["protocol": "openai_chat", "endpoint": cfg.model_url, "api_key": "isolated-e2e",
                    "model": cfg.model_id, "context_window": 32768, "max_output_tokens": 512],
                deviceTools: IOSCoreAgentTurnRunner.buildDeviceToolSchemas(), healthTool: tool, dataTools: dataTools, permissionProfile: "cautious", localModelClient: nil,
                hostExecutor: IOSAgentHostExecutor(applicationRuntime: runtime), onPumpCreated: { _ in },
                callbacks: .init(onUserMessageCommitted: {}, onTextDelta: { _ in }, onReasoningDelta: { _ in },
                    onStreamReset: {}, onModelRetry: { _ in }, onToolStarted: { _, _, _ in }, onToolFinished: { _, _, _, _ in },
                    onJournalCommitted: {}, onApprovalRequest: { _, _ in .deny }, onUserQuestion: { _, _, _ in nil }))
            return result.finalText
        }

        try store.setSourceSelection(owner: owner, source: source, allowed: true)
        let components = try await prepare(owner)
        XCTAssertFalse(components.contains { $0.contextSystemSource == source })
        XCTAssertNil(try tool.schema(owner: other.uuidString, runtime: runtime))
        let idle = try await deliver(components, prompt: "[E2E_HEALTH_IDLE]")
        XCTAssertEqual(idle, "HEALTH_idle")
        let received = try await deliver(components, prompt: "[E2E_HEALTH_READ]")
        XCTAssertEqual(received, "HEALTH_sample")
        let month = await tool.respond(owner: owner.uuidString, runtime: runtime, arguments: [
            "metrics": ["steps", "sleep"], "start_date": "2024-03-01", "end_date": "2024-03-31"
        ])
        let rows = (month["output"] as? [String: Any])?["days"] as? [[String: Any]]
        XCTAssertEqual(rows?.count, 31)
        XCTAssertEqual(rows?.first?["date"] as? String, "2024-03-01")
        XCTAssertEqual(rows?.last?["date"] as? String, "2024-03-31")
        let expanded = await tool.respond(owner: owner.uuidString, runtime: runtime, arguments: [
            "metrics": ["weight", "body_fat", "blood_oxygen", "hrv", "systolic_pressure", "diastolic_pressure", "steps"],
            "start_date": "today", "end_date": "today"
        ])
        let expandedOutput = try XCTUnwrap(expanded["output"] as? [String: Any])
        XCTAssertEqual((expandedOutput["failed_metrics"] as? [String])?.count, 6)
        let invalid = await tool.respond(owner: owner.uuidString, runtime: runtime, arguments: [
            "metrics": ["steps"], "start_date": "-31d", "end_date": "today"
        ])
        XCTAssertEqual(invalid["is_error"] as? Bool, true)
        let revokingTool = IOSHealthTool(enabled: { true }) { _, _, _ in
            try await MainActor.run { try store.setSourceSelection(owner: owner, source: source, allowed: false) }
            return .init(value: 6543, unit: "steps")
        }
        let revoked = await revokingTool.respond(owner: owner.uuidString, runtime: runtime, arguments: [
            "metrics": ["steps"], "start_date": "today", "end_date": "today"
        ])
        XCTAssertNil(revoked["output"])
        XCTAssertEqual(revoked["is_error"] as? Bool, true)
        let disabled = try await prepare(owner)
        let absent = try await deliver(disabled, prompt: "[E2E_HEALTH_DISABLED]")
        XCTAssertEqual(absent, "HEALTH_absent")

        let feed = try installQueryFixture(runtime: runtime, owner: owner)
        let fetcher = URLFetcherService(logger: Logger(), applicationRuntime: runtime)
        manager.urlFetcher = fetcher
        let tools = IOSDataSourceTools(fetcher: fetcher, model: cfg.model_id)
        XCTAssertTrue(try tools.schemas(owner: other.uuidString, runtime: runtime).isEmpty)
        let active = try await prepare(owner)
        XCTAssertFalse(active.contains { $0.contextSourceID != nil })
        let response = try await deliver(active, prompt: "[E2E_CUSTOM_READ]", dataTools: tools)
        XCTAssertEqual(response, "SOURCE_ok")
        let lastPage = await tools.respond(.custom, owner: owner.uuidString, runtime: runtime, arguments: [
            "source_id": feed.id.uuidString, "offset": 18, "limit": 2
        ])
        let output = try XCTUnwrap(lastPage["output"] as? [String: Any])
        XCTAssertEqual((output["items"] as? [[String: String]])?.count, 2)
        XCTAssertNil(output["next_offset"])
        let search = await tools.respond(.custom, owner: owner.uuidString, runtime: runtime, arguments: [
            "source_id": feed.id.uuidString, "query": "FixturePayload-19"
        ])
        let filtered = try XCTUnwrap(search["output"] as? [String: Any])
        XCTAssertEqual((filtered["items"] as? [[String: String]])?.count, 1)
        try store.setSourceSelection(owner: owner, source: feed.id.uuidString, allowed: false)
        let denied = await tools.respond(.custom, owner: owner.uuidString, runtime: runtime, arguments: ["source_id": feed.id.uuidString])
        XCTAssertNil(denied["output"])
        let off = try await deliver(disabled, prompt: "[E2E_SOURCE_OFF]", dataTools: tools)
        XCTAssertEqual(off, "SOURCE_off")

        if let id = cfg.device_fixture_id {
            try await Self.installDeviceFixtures(id: id)
            for type in [DataSourceType.contacts, .calendars, .reminders] {
                try store.setSourceSelection(owner: owner, source: type.conversationSourceKey, allowed: true)
            }
            let scoped = try await prepare(owner)
            XCTAssertFalse(scoped.contains { $0.contextSystemSource != nil })
            let device = try await deliver(scoped, prompt: "[E2E_DEVICE_READ]", dataTools: tools)
            XCTAssertEqual(device, "SOURCE_device")
            let blocked = await tools.respond(.contacts, owner: other.uuidString, runtime: runtime, arguments: [:])
            XCTAssertNil(blocked["output"])
            _ = try IOSConversationAccess.policy(owner.uuidString, runtime: runtime, change: (.calendar, false))
            XCTAssertEqual(try tools.schemas(owner: owner.uuidString, runtime: runtime).compactMap { $0["name"] as? String },
                           ["device_search_contacts"])
            _ = try IOSConversationAccess.policy(owner.uuidString, runtime: runtime, change: (.calendar, true))
            for type in [DataSourceType.contacts, .calendars, .reminders] {
                try store.setSourceSelection(owner: owner, source: type.conversationSourceKey, allowed: false)
            }
            let after = try await deliver(disabled, prompt: "[E2E_SOURCE_OFF]", dataTools: tools)
            XCTAssertEqual(after, "SOURCE_off")
        }
    }

    @MainActor
    func testBotDeviceSourceSelection() async throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let runtime = try IOSApplicationRuntime(databaseURL: dir.appendingPathComponent("bot.db"))
        let contact = DataSourceType.contacts.conversationSourceKey
        var limits = AppleBotCapabilities()
        limits[.mcp] = []
        limits[.data_sources] = [contact]
        nonisolated struct Save: Encodable, Sendable {
            let type = "bot_upsert"
            let name = "Research"
            let capabilities: AppleBotCapabilities
        }
        nonisolated struct Saved: Decodable, Sendable {
            nonisolated struct Bot: Decodable, Sendable { let id: String; let capabilities: AppleBotCapabilities }
            let bot: Bot
        }
        let saved: Saved = try await runtime.executeMutationAsync(Save(capabilities: limits))
        XCTAssertEqual(saved.bot.capabilities, limits)
        let catalog = try await AppleBotCapabilityCatalog.deviceCatalog(runtime: runtime, botID: saved.bot.id)
        XCTAssertEqual(catalog.data_sources.first { $0.id == contact }?.name, DataSourceType.contacts.displayName)
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        let container = ServiceContainer(applicationRuntime: runtime)
        let document = IOSBotReadDocument(bot_id: saved.bot.id, doc: "memory.md")
        let opening: IOSBotDocumentContent = try await runtime.executeQueryAsync(document)
        let write = IOSBotDocWriteCommand(bot_id: saved.bot.id, doc: document.doc,
                                          content: "Updated by a conversation.", expected_content: opening.content)
        let _: IOSBotAck = try await runtime.executeMutationAsync(write)
        do {
            let _: IOSBotAck = try await runtime.executeMutationAsync(IOSBotDocWriteCommand(
                bot_id: saved.bot.id, doc: document.doc, content: "Outdated", expected_content: opening.content
            ))
            XCTFail("A stale editor replaced newer memory")
        } catch IOSApplicationRuntimeError.rejected(let message) {
            XCTAssertEqual(message, "bot_document_changed")
        }
        let retained: IOSBotDocumentContent = try await runtime.executeQueryAsync(document)
        XCTAssertEqual(retained.content, write.content)
        for scheme in [ColorScheme.light, .dark] {
            let window = UIWindow(windowScene: scene)
            defer { window.isHidden = true }
            let editor = IOSBotSettingsEditorSheet(botID: saved.bot.id)
                .environmentObject(container)
                .environment(\.locale, Locale(identifier: "zh-Hans"))
                .environment(\.colorScheme, scheme)
            window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
            window.rootViewController = UIHostingController(rootView: editor)
            window.isHidden = false
            let started = ContinuousClock.now
            let deadline = started.advanced(by: .seconds(6))
            var ready = false
            repeat {
                try await Task.sleep(for: .milliseconds(160))
                let image = UIGraphicsImageRenderer(bounds: window.bounds).image { _ in
                    window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
                }
                let words = try await Self.displayedText(XCTUnwrap(image.cgImage))
                guard words.contains("research") else { continue }
                ready = true
                if let out = ProcessInfo.processInfo.environment["NOLA_MOBILE_VISUAL_AUDIT_DIR"] {
                    try XCTUnwrap(image.pngData()).write(to: URL(filePath: out).appendingPathComponent("ios_bot-editor_\(scheme).png"), options: .atomic)
                }
                break
            } while ContinuousClock.now < deadline
            XCTAssertTrue(ready, "Bot name missing from rendered editor")
        }
        for scheme in [ColorScheme.light, .dark] {
            let window = UIWindow(windowScene: scene)
            defer { window.isHidden = true }
            let page = Form {
                Section {
                    AppleBotCapabilitiesEditor(value: .constant(limits), expanded: .data_sources) {
                        try await AppleBotCapabilityCatalog.deviceCatalog(runtime: runtime, botID: saved.bot.id)
                    }
                }
            }.environment(\.colorScheme, scheme)
            window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
            window.rootViewController = UIHostingController(rootView: page)
            window.isHidden = false
            try await Task.sleep(for: .milliseconds(550))
            let image = UIGraphicsImageRenderer(bounds: window.bounds).image { _ in
                window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
            }
            let shot = XCTAttachment(image: image)
            shot.name = "bot-sources-\(scheme)"
            shot.lifetime = .keepAlways
            add(shot)
        }
    }

    @MainActor
    func testExpandedToolPayloads() async throws {
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        let events: [HostAgentToolEvent] = [
            .init(id: "search", name: "grep", argsPreview: #"{"pattern":"release","path":"notes.txt"}"#,
                  status: .succeeded, display: "notes.txt", text: "notes.txt:12  release checklist"),
            .init(id: "command", name: "bash", argsPreview: #"{"command":"git status"}"#,
                  status: .failed, display: "exit 1", text: "fatal: not a git repository"),
            .init(id: "sensitive", name: "web_fetch", status: .succeeded, display: "private", text: "private", sensitive: true)
        ]
        for scheme in [ColorScheme.light, .dark] {
            let content = ScrollView {
                VStack(alignment: .leading, spacing: 8) {
                    ForEach(events) { event in
                        HostToolEventCard(event: event, activity: nil, readingExpansion: .constant(true))
                    }
                }.padding()
            }.environment(\.colorScheme, scheme)
            let window = UIWindow(windowScene: scene)
            window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
            window.rootViewController = UIHostingController(rootView: content)
            window.isHidden = false
            defer { window.isHidden = true }
            try await Task.sleep(for: .milliseconds(400))
            let image = UIGraphicsImageRenderer(bounds: window.bounds).image { _ in
                window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
            }
            let shot = XCTAttachment(image: image)
            shot.name = "tool-detail-\(scheme)"
            shot.lifetime = .keepAlways
            add(shot)
        }
    }

    @MainActor
    func testRefusedHostCoalescesReadsAndManualRetryReconnects() async throws {
        guard let cfg = loadBootstrapEnv(),
              let port = ProcessInfo.processInfo.environment["NOLA_REAL_E2E_RECONNECT_PORT"].flatMap(UInt16.init),
              let base = URL(string: "http://127.0.0.1:\(port)") else {
            throw XCTSkip("Requires an isolated real Host started after the first refused connection")
        }
        actor Attempts {
            var count = 0
            func record() { count += 1 }
        }
        let attempts = Attempts()
        let probe = base.appendingPathComponent("api/health")
        // A closed loopback port refuses the real URLSession connection.
        // Count physical reads across concurrent callers, not UI error events.
        let failures = await withTaskGroup(of: Bool.self) { group in
            for _ in 0..<29 {
                group.addTask {
                    do {
                        try await IOSHostReadGate.read(from: base) {
                            await attempts.record()
                            _ = try await URLSession.shared.data(from: probe)
                        }
                        return false
                    } catch {
                        return IOSHostReadGate.offlineCode(error) == .cannotConnectToHost
                    }
                }
            }
            var count = 0
            for await refused in group where refused { count += 1 }
            return count
        }
        XCTAssertEqual(failures, 29)
        let physical = await attempts.count
        XCTAssertEqual(physical, 1)

        let fixtures = URL(filePath: cfg.fixture_dir)
        try Data().write(to: fixtures.appendingPathComponent("reconnect-start"))
        let ready = fixtures.appendingPathComponent("reconnect-ready").path
        for _ in 0..<150 where !FileManager.default.fileExists(atPath: ready) {
            try await Task.sleep(for: .milliseconds(100))
        }
        guard FileManager.default.fileExists(atPath: ready) else { return XCTFail("The real Host did not start") }
        let provider = WebAgentProvider(config: .init(baseURL: base, token: cfg.token))
        let automatic = await WebAgentProvider.probeHostLatency(baseURL: base, token: cfg.token)
        XCTAssertFalse(automatic.isReachable, "A background probe bypassed the backoff")
        let owner = UUID().uuidString
        let host = try AppleContinuityHost(endpoint: WebAgentProvider.makeEndpoint(baseURL: base, token: cfg.token),
                                           hostID: "reconnect-test", displayName: "Test")
        let source = IOSConversationSource.host(try AppleHostConversationClient(host: host, owner: owner))
        let pins = WebAgentProvider(config: .init(baseURL: base, token: cfg.token, expectedHostId: host.hostID))
        do {
            _ = try await source.status()
            XCTFail("Handoff status bypassed backoff")
        } catch { XCTAssertEqual(IOSHostReadGate.offlineCode(error), .cannotConnectToHost) }
        do {
            _ = try await pins.conversationPins([owner])
            XCTFail("Directory pins bypassed backoff")
        } catch { XCTAssertEqual(IOSHostReadGate.offlineCode(error), .cannotConnectToHost) }
        for modelsOnly in [false, true] {
            do {
                if modelsOnly {
                    _ = try await WebAgentProvider.fetchHostAgentSettings(baseURL: base, token: cfg.token, modelsOnly: true)
                } else {
                    _ = try await provider.hostAgentSettings()
                }
                XCTFail("A background settings read bypassed the refusal on the same origin")
            } catch NolaError.llm(.network(let cause)) {
                XCTAssertEqual((cause as NSError).code, URLError.cannotConnectToHost.rawValue)
            }
        }
        let settings = try await WebAgentProvider.fetchHostAgentSettings(
            baseURL: base, token: cfg.token, modelsOnly: true, retry: true
        )
        let identity = try XCTUnwrap(settings.host_identity?.id)
        XCTAssertFalse(identity.isEmpty)
        let live = try await provider.hostAgentSettings(retry: true)
        XCTAssertEqual(live.host_identity?.id, identity)
        let recovered = await WebAgentProvider.probeHostLatency(baseURL: base, token: cfg.token)
        XCTAssertTrue(recovered.isReachable)
        let denied = await WebAgentProvider.probeHostLatency(baseURL: base, token: UUID().uuidString)
        XCTAssertFalse(denied.isReachable, "Authenticated responses must not be shared")
        let accepted = await WebAgentProvider.probeHostLatency(baseURL: base, token: cfg.token)
        XCTAssertTrue(accepted.isReachable, "A rejected credential must not mark the Host offline")
        print("NOLA_HOST_RECONNECT callers=\(failures) physical=\(physical) recovered=\(recovered.isReachable)")
    }

    @MainActor
    func testConversationWorkspaceFollowsAppContainerAfterRelaunch() async throws {
        let files = FileManager.default
        let temp = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? files.removeItem(at: temp) }
        let containers = temp.appendingPathComponent("Containers/Data/Application")
        let old = containers.appendingPathComponent(UUID().uuidString)
        let new = containers.appendingPathComponent(UUID().uuidString)
        func root(_ container: URL) -> URL {
            container.appendingPathComponent("Library/Application Support/Nola")
        }
        func open(_ container: URL) throws -> IOSApplicationRuntime {
            try IOSApplicationRuntime(databaseURL: root(container).appendingPathComponent("nola-product.db"))
        }
        let project = root(old).appendingPathComponent("Project")
        try files.createDirectory(at: project, withIntermediateDirectories: true)
        let chat = UUID().uuidString, explicit = UUID().uuidString
        let botChat = UUID().uuidString, unbound = UUID().uuidString, inherited = UUID().uuidString
        func review(_ runtime: IOSApplicationRuntime, _ id: String) throws -> String {
            let result = try runtime.executeAgentCommand(.object([
                "type": .string("workspace_review"), "conversation_id": .string(id)
            ]))
            return try XCTUnwrap(result.objectFields?["workspace_root"]?.stringScalar)
        }
        func createHistory() throws -> (id: String, folder: String) {
            let runtime = try open(old)
            try runtime.createConversation(id: chat, title: "History", settingsJSON: "{}",
                                           createdAtMs: 1_000, updatedAtMs: 1_000)
            _ = try runtime.executeAgentCommand(.object([
                "type": .string("create_conversation"),
                "input": .object(["id": .string(inherited), "title": .string("Inherited"),
                                  "workspace_root": .string("")])
            ]))
            _ = try runtime.executeAgentCommand(.object([
                "type": .string("create_conversation"),
                "input": .object(["id": .string(explicit), "title": .string("Project"),
                                  "workspace_root": .string(project.path)])
            ]))
            let bot = try runtime.executeAgentCommand(.object([
                "type": .string("bot_upsert"), "name": .string("Research")
            ]))
            let id = try XCTUnwrap(bot.objectFields?["bot"]?.objectFields?["id"]?.stringScalar)
            _ = try runtime.executeAgentCommand(.object([
                "type": .string("bot_conversation_create"), "bot_id": .string(id),
                "conversation_id": .string(botChat)
            ]))
            let workspace = try review(runtime, botChat)
            _ = try runtime.executeAgentCommand(.object([
                "type": .string("bot_doc_write"), "bot_id": .string(id),
                "doc": .string("memory.md"), "content": .string("Remember across launches")
            ]))
            // The same path alone does not confer a binding to this Bot.
            _ = try runtime.executeAgentCommand(.object([
                "type": .string("create_conversation"),
                "input": .object(["id": .string(unbound), "title": .string("Unbound"),
                                  "workspace_root": .string(workspace)])
            ]))
            return (id, URL(fileURLWithPath: workspace).lastPathComponent)
        }
        let bot = try createHistory()
        // A normal cold start keeps the original directory.
        XCTAssertEqual(try review(open(old), chat), root(old).resolvingSymlinksInPath().path)
        XCTAssertEqual(try review(open(old), explicit), project.resolvingSymlinksInPath().path)
        // Move the real store and all its siblings under a new data-container UUID.
        try files.moveItem(at: old, to: new)
        let reopened = try open(new)
        XCTAssertEqual(try review(reopened, chat), root(new).resolvingSymlinksInPath().path)
        XCTAssertEqual(try review(reopened, inherited), root(new).resolvingSymlinksInPath().path)
        _ = try reopened.executeAgentCommand(.object([
            "type": .string("read_conversation_tool_sources"), "conversation_id": .string(chat)
        ]))
        // Explicit project roots do not silently move to another folder, even
        // when an identically named folder exists in the new container.
        XCTAssertTrue(files.fileExists(atPath: root(new).appendingPathComponent("Project").path))
        XCTAssertThrowsError(try review(reopened, explicit)) { error in
            XCTAssertTrue(String(describing: error).contains("workspace_unavailable"), "\(error)")
            XCTAssertEqual(error.localizedDescription, String(localized: "runtime.error.workspace_unavailable"))
        }
        let moved = root(new).appendingPathComponent("bots").appendingPathComponent(bot.folder)
        XCTAssertEqual(try review(reopened, botChat), moved.resolvingSymlinksInPath().path)
        XCTAssertThrowsError(try review(reopened, unbound))
        let doc = try reopened.executeAgentCommand(.object([
            "type": .string("bot_doc_read"), "bot_id": .string(bot.id), "doc": .string("memory.md")
        ]))
        XCTAssertEqual(doc.objectFields?["content"]?.stringScalar, "Remember across launches")
        _ = try reopened.executeAgentCommand(.object([
            "type": .string("bot_doc_write"), "bot_id": .string(bot.id), "doc": .string("memory.md"),
            "expected_content": .string("Remember across launches"), "content": .string("After relaunch")
        ]))
        // The Bot now records the new location, while the original session still holds the old path.
        XCTAssertEqual(try review(reopened, botChat), moved.resolvingSymlinksInPath().path)
        XCTAssertThrowsError(try review(reopened, unbound))
        let stored = root(new).appendingPathComponent("preserved")
        try files.moveItem(at: moved, to: stored)
        XCTAssertThrowsError(try review(reopened, botChat))
        try files.createSymbolicLink(at: moved, withDestinationURL: root(new).appendingPathComponent("Project"))
        XCTAssertThrowsError(try review(reopened, botChat))
        try files.removeItem(at: moved)
        try files.moveItem(at: stored, to: moved)
        XCTAssertEqual(try review(reopened, botChat), moved.resolvingSymlinksInPath().path)
        let rows = try IOSWorkspaceReadFacts.conversationDirectory(runtime: reopened)
        XCTAssertEqual(Set(rows.map(\.canonicalID)), [chat, inherited, explicit, botChat, unbound])

        // Reach the real embedded send boundary on an offline device. Stop
        // after Core commits the input, without a provider or an API key.
        for id in [explicit, unbound, chat, inherited, botChat] {
            let turn = IOSCanonicalAgentTurnIdentity(userMessageID: UUID())
            let input: [String: Any] = [
                "conversation_id": id, "run_id": turn.submissionID, "user_message_id": turn.userMessageID,
                "assistant_message_id": turn.assistantMessageID, "prompt": "Reopen", "resume": true,
                "publish_live_journal": true, "persist_user_message": true, "permission_profile": "cautious",
                "mobile_safe_builtins": true, "network_allowed": false,
                "route": ["protocol": "openai_responses", "endpoint": "http://127.0.0.1:1/v1",
                          "model": "gpt-4.1-mini", "context_window": 16_384, "max_output_tokens": 512]
            ]
            let pump = try XCTUnwrap(reopened.withStreamHandle { AppleCoreAgentTurnPump(application: $0, request: input) })
            let result = await Task.detached(priority: .utility) { () -> String in
                defer { pump.close() }
                let deadline = ContinuousClock.now.advanced(by: .seconds(10))
                while ContinuousClock.now < deadline {
                    guard let row = pump.poll(), let name = row["kind"] as? String else { continue }
                    switch name {
                    case "user_message_committed": return row["message_id"] as? String ?? name
                    case "turn_failed", "eof", "turn_completed": return row["error"] as? String ?? name
                    default: continue
                    }
                }
                return "timeout"
            }.value
            let history = try XCTUnwrap(reopened.loadConversation(id: id))
            let sent = history.messages.filter { $0.role == "user" }.map(\.id)
            if id == explicit || id == unbound {
                XCTAssertEqual(result, "workspace_unavailable")
                XCTAssertTrue(sent.isEmpty)
            } else {
                XCTAssertEqual(result, turn.userMessageID)
                XCTAssertEqual(sent, [turn.userMessageID])
            }
        }
    }

    @MainActor
    func testChatGPTAccountSelectionReopensWithoutAnAPIKey() async throws {
        #if targetEnvironment(simulator)
        guard let cfg = loadBootstrapEnv() else { throw XCTSkip("Requires the isolated mobile vault fixture") }
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: dir) }
        let fixture = URL(filePath: cfg.fixture_dir).appendingPathComponent("chatgpt-expired")
        for file in ["vault.chatgpt-plan.json", "vault.chatgpt-plan.json.key"] {
            try FileManager.default.copyItem(at: fixture.appendingPathComponent(file), to: dir.appendingPathComponent(file))
        }
        let database = dir.appendingPathComponent("account.db")
        let runtime = try IOSApplicationRuntime(databaseURL: database)
        let status = try runtime.chatgptPlanStatus()
        XCTAssertEqual(status.state, "connected")
        let model = try XCTUnwrap(status.models?.first?.modelInfo)
        let params = ModelParameters.defaults(isLocal: false)
        try ModelSelectionManager.commitSelectedModel(model, using: runtime)
        let originalRevision = try XCTUnwrap(runtime.modelProfile(id: model.id)?.revision)
        try ModelSelectionManager.commitSelectedModel(model, using: runtime)
        XCTAssertEqual(try runtime.modelProfile(id: model.id)?.revision, originalRevision)
        let store = try LocalConversationStore(applicationRuntime: runtime)
        let conversation = try store.createConfiguredConversation(title: "Account", language: nil, model: model,
                                                                  parameters: params, permission: nil)
        let reopened = try IOSApplicationRuntime(databaseURL: database)
        let app = ServiceContainer(applicationRuntime: reopened)
        let manager = try XCTUnwrap(app.chatManager)
        manager.currentConversationId = conversation.id
        let saved = try XCTUnwrap(manager.getCurrentModel())
        XCTAssertEqual(saved.id, model.id)
        XCTAssertNil(saved.apiKey)
        XCTAssertNil(saved.cloudCredential)
        XCTAssertNil(manager.modelFallbackNotice)
        XCTAssertTrue((app.llmClient as? ModelService)?.currentProvider() is OpenAIProvider)
        let prepared = try IOSPreparedRunModel.prepare(model: saved, parameters: params, using: reopened)
        let payload = IOSCoreAgentTurnRunner.buildRoutePayload(preparedModel: prepared, enableThinking: true)
        XCTAssertNil(payload["api_key"])
        XCTAssertEqual(payload["model"] as? String, model.id)
        XCTAssertEqual(payload["endpoint"] as? String, model.baseURL)
        XCTAssertEqual(payload["protocol"] as? String, "openai_responses")
        XCTAssertEqual(prepared.cloudProfile?.chatGPTPlan?.account, model.baseURL)
        XCTAssertTrue(prepared.supportsToolCalls)

        // The catalog is intact but the credential expired and has no refresh
        // token. Admission must stop in Core before contacting a provider.
        do {
            _ = try await prepared.client.chat(message: "E2E", systemPrompt: nil, enableThinking: false, timeout: 10)
            XCTFail("A stale account must not be used")
        } catch { XCTAssertEqual(error as? IOSChatGPTPlanError, .expired, "\(error)") }
        do {
            _ = try await manager.processMessage("E2E")
            XCTFail("The agent must require sign-in for this expired account")
        } catch { XCTAssertEqual(error as? IOSChatGPTPlanError, .expired, "\(error)") }
        XCTAssertFalse(manager.processingState.blocksInput)
        XCTAssertEqual(try reopened.chatgptPlanAction("disconnect").state, "signed_out")
        XCTAssertThrowsError(try ModelSelectionManager.commitSelectedModel(saved, using: reopened)) {
            XCTAssertEqual($0 as? IOSChatGPTPlanError, .unavailable)
        }
        manager.currentConversationId = nil
        manager.currentConversationId = conversation.id
        XCTAssertEqual(manager.modelFallbackNotice, IOSChatGPTPlanError.unavailable.localizedDescription)
        XCTAssertFalse((manager.selectedExecution?.effectiveLLMClient as? ModelService)?.currentProvider() is OpenAIProvider)
        manager.selectModel(saved, persistAsDefault: false)
        XCTAssertEqual(manager.modelFallbackNotice, IOSChatGPTPlanError.unavailable.localizedDescription)
        XCTAssertFalse((app.llmClient as? ModelService)?.currentProvider() is OpenAIProvider)
        XCTAssertThrowsError(try ModelSelectionManager.resolvedCloudProfileForRun(saved, using: reopened)) {
            XCTAssertEqual($0 as? IOSChatGPTPlanError, .unavailable, "\($0)")
        }
        XCTAssertNotNil(try store.getConversation(conversationId: conversation.id))
        #else
        throw XCTSkip("Simulator only")
        #endif
    }

    @MainActor
    func testChatGPTLoopbackSignInLifecycle() async throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let runtime = try IOSApplicationRuntime(databaseURL: dir.appendingPathComponent("login.db"))
        let start = try runtime.chatgptPlanAction("start")
        let first = try XCTUnwrap(start.attemptId)
        let page = try XCTUnwrap(start.authorizationPage)
        let pending = try runtime.chatgptPlanStatus()
        XCTAssertNil(pending.authorizationUrl)
        XCTAssertTrue(pending.preservingAuthorization(from: start).authorizationPage?.url == page.url)
        let cancelled = try runtime.chatgptPlanAction("cancel", attemptId: first)
        XCTAssertNil(cancelled.failureMessage)
        XCTAssertNil(cancelled.preservingAuthorization(from: start).authorizationPage)
        // Immediately restarting must still use a registered redirect.
        let next = try runtime.chatgptPlanAction("start")
        let nextPage = try XCTUnwrap(next.authorizationPage)
        XCTAssertNotEqual(first, nextPage.id)
        let stale = try runtime.chatgptPlanAction("cancel", attemptId: first)
        XCTAssertEqual(stale.state, "pending")
        XCTAssertNil(stale.preservingAuthorization(from: start).authorizationPage)
        let fields = try XCTUnwrap(URLComponents(url: nextPage.url, resolvingAgainstBaseURL: false)?.queryItems)
        let redirect = try XCTUnwrap(fields.first { $0.name == "redirect_uri" }?.value)
        let state = try XCTUnwrap(fields.first { $0.name == "state" }?.value)
        let destination = try XCTUnwrap(URLComponents(string: redirect))
        XCTAssertEqual(destination.scheme, "http")
        XCTAssertEqual(destination.host, "localhost")
        XCTAssertTrue([1455, 1457].contains(destination.port ?? 0))
        XCTAssertEqual(destination.path, "/auth/callback")
        XCTAssertEqual(fields.first { $0.name == "code_challenge_method" }?.value, "S256")
        // Exercise the real Core HTTP listener, without obtaining or logging
        // credentials. A mismatched callback cannot end a live sign-in.
        for match in [false, true] {
            var callback = destination
            callback.queryItems = [URLQueryItem(name: "error", value: "access_denied"),
                                   URLQueryItem(name: "state", value: match ? state : "stale")]
            let url = try XCTUnwrap(callback.url)
            let (data, response) = try await URLSession.shared.data(from: url)
            XCTAssertEqual((response as? HTTPURLResponse)?.statusCode, match ? 200 : 400)
            XCTAssertEqual((response as? HTTPURLResponse)?.value(forHTTPHeaderField: "Connection"), "close")
            XCTAssertFalse(String(decoding: data, as: UTF8.self).contains(state))
            if !match { XCTAssertEqual(try runtime.chatgptPlanStatus().state, "pending") }
        }
        var result = try runtime.chatgptPlanStatus()
        for _ in 0..<30 where result.state == "pending" {
            try await Task.sleep(for: .milliseconds(100))
            result = try runtime.chatgptPlanStatus()
        }
        XCTAssertEqual(result.state, "signed_out")
        XCTAssertEqual(result.error, "authorization_declined")
        XCTAssertNil(result.preservingAuthorization(from: next).authorizationPage)
        XCTAssertNotNil(result.failureMessage)
        XCTAssertNotEqual(result.failureMessage, result.error)
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        for scheme in [ColorScheme.light, .dark] {
            let window = UIWindow(windowScene: scene)
            window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
            let root = IOSChatGPTAccountCard(runtime: runtime, selectedModelID: nil, onSelectModel: { _ in })
                .padding().environment(\.colorScheme, scheme)
            window.rootViewController = UIHostingController(rootView: root)
            window.isHidden = false
            defer { window.isHidden = true }
            try await Task.sleep(for: .milliseconds(600))
            let image = UIGraphicsImageRenderer(bounds: window.bounds).image { _ in
                window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
            }
            let shot = XCTAttachment(image: image)
            shot.name = "chatgpt-declined-\(scheme)"
            shot.lifetime = .keepAlways
            add(shot)
        }
    }

    @MainActor
    func testDirectoryKeepsDisconnectedHostHistoryVisible() async throws {
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let runtime = try IOSApplicationRuntime(databaseURL: dir.appendingPathComponent("directory.db"))
        let local = UUID().uuidString, second = UUID().uuidString, remote = UUID().uuidString
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
        try runtime.createConversation(id: local, title: "本机对话", settingsJSON: "{}",
            createdAtMs: nowMs - 2000, updatedAtMs: nowMs - 2000)
        try runtime.createConversation(id: second, title: "本机笔记", settingsJSON: "{}",
            createdAtMs: nowMs - 1500, updatedAtMs: nowMs - 1500)
        try runtime.createConversation(id: remote, title: "离线主机对话",
            settingsJSON: #"{"executionHostBinding":{"baseURL":"http://127.0.0.1:1"}}"#,
            createdAtMs: nowMs - 1000, updatedAtMs: nowMs - 1000)
        let container = ServiceContainer(applicationRuntime: runtime)
        func list(in view: UIView) -> UICollectionView? {
            if let collection = view as? UICollectionView { return collection }
            for child in view.subviews {
                if let found = list(in: child) { return found }
            }
            return nil
        }
        for scheme in [ColorScheme.light, .dark] {
            let window = UIWindow(windowScene: scene)
            window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
            let root = NavigationStack {
                ChatConversationsList(search: .constant(""), onSelect: { _ in })
            }.environmentObject(container).environment(\.colorScheme, scheme)
            window.rootViewController = UIHostingController(rootView: root)
            window.isHidden = false
            defer { window.isHidden = true }
            try await Task.sleep(for: .milliseconds(700))
            let collection = try XCTUnwrap(list(in: window))
            // The three conversations share a section. Toolbar and search
            // placement must not affect whether the offline history is visible.
            func visibleConversations() -> Int {
                Dictionary(grouping: collection.indexPathsForVisibleItems, by: \.section)
                    .values.map(\.count).max() ?? 0
            }
            for _ in 0..<30 where visibleConversations() < 3 {
                try await Task.sleep(for: .milliseconds(100))
            }
            XCTAssertEqual(visibleConversations(), 3)
            let image = UIGraphicsImageRenderer(bounds: window.bounds).image { _ in
                window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
            }
            let shot = XCTAttachment(image: image)
            shot.name = "offline-directory-\(scheme)"
            shot.lifetime = .keepAlways
            add(shot)
        }
        let rows = try IOSWorkspaceReadFacts.conversationDirectory(runtime: runtime)
        XCTAssertEqual(Set(rows.map(\.canonicalID)), [local, second, remote])
        XCTAssertEqual(rows.first { $0.canonicalID == remote }?.hostBaseURL, "http://127.0.0.1:1")
    }

    @MainActor
    func testAutomationHistoryOpensWithoutChangingChat() async throws {
        struct TabsHost: View {
            @State private var tab = NolaTab.chat.rawValue
            @State private var workspacePage = IOSWorkspacePage.activity
            var body: some View { IOSMainTabs(selectedTabRawValue: $tab, workspacePage: $workspacePage) }
        }

        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let dbURL = dir.appendingPathComponent("run-history.db")
        let runtime = try IOSApplicationRuntime(databaseURL: dbURL)
        let now = Int64(Date().timeIntervalSince1970 * 1000)
        let owner = UUID()
        let runs = ["automation:review:conversation", "auto-web-review"]
        for id in runs + [owner.uuidString] {
            try runtime.createConversation(id: id, title: "Morning Review", settingsJSON: "{}",
                createdAtMs: now, updatedAtMs: now)
        }
        var db: OpaquePointer?
        guard sqlite3_open_v2(dbURL.path, &db, SQLITE_OPEN_READWRITE, nil) == SQLITE_OK else {
            sqlite3_close(db)
            return XCTFail("Cannot open isolated run history")
        }
        let sql = """
            BEGIN IMMEDIATE;
            INSERT INTO events(scope,seq,kind,payload_json,created_at_ms)
            SELECT id,1,'user_message',json_object('id','request','content','Review release notes'),\(now)
                FROM sessions WHERE id IN ('automation:review:conversation','auto-web-review');
            INSERT INTO events(scope,seq,kind,payload_json,created_at_ms)
            SELECT id,2,'assistant_message',json_object('id','reply','content','Report completed'),\(now)+1
                FROM sessions WHERE id IN ('automation:review:conversation','auto-web-review');
            INSERT INTO event_watermarks SELECT id,1,2 FROM sessions WHERE id IN ('automation:review:conversation','auto-web-review');
            COMMIT;
            """
        let result = sqlite3_exec(db, sql, nil, nil, nil)
        let error = String(cString: sqlite3_errmsg(db))
        sqlite3_close(db)
        guard result == SQLITE_OK else { return XCTFail(error) }
        let container = ServiceContainer(applicationRuntime: runtime)
        container.chatManager.currentConversationId = owner
        let rows = try IOSWorkspaceReadFacts.conversationDirectory(runtime: runtime)
        XCTAssertEqual(rows.map(\.canonicalID), [owner.uuidString])
        for (scheme, id) in zip([ColorScheme.light, .dark], runs) {
            let window = UIWindow(windowScene: scene)
            window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
            window.rootViewController = UIHostingController(rootView: TabsHost()
                .environmentObject(container).environment(\.colorScheme, scheme))
            window.isHidden = false
            defer { window.isHidden = true }
            try await Task.sleep(for: .milliseconds(400))
            NotificationCenter.default.post(name: .nolaOpenChatTab, object: id)
            try await Task.sleep(for: .milliseconds(700))
            var visible = false
            for _ in 0..<6 {
                let image = UIGraphicsImageRenderer(bounds: window.bounds).image { _ in
                    window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
                }
                let text = try await Self.displayedText(XCTUnwrap(image.cgImage))
                if text.contains("reportcompleted") {
                    visible = true
                    let shot = XCTAttachment(image: image)
                    shot.name = "automation-history-\(scheme)"
                    shot.lifetime = .keepAlways
                    add(shot)
                    break
                }
                try await Task.sleep(for: .milliseconds(300))
            }
            XCTAssertTrue(visible, "Expected to see the run result in the read-only history")
            XCTAssertEqual(container.chatManager.currentConversationId, owner)
        }
    }

    @MainActor private var timelineModelChoices: ChatModelChoices {
        ChatModelChoices(selectedModel: nil, modelCatalog: .init(profiles: []),
                         hybridDeviceToolsEnabled: false, onConfigure: {}, onSelectModel: { _ in })
    }

    @MainActor
    func testTimelineFirstPaintWithoutGesture() async throws {
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let runtime = try IOSApplicationRuntime(databaseURL: dir.appendingPathComponent("entry.db"))
        let container = ServiceContainer(applicationRuntime: runtime)
        let conversation = UUID()
        let history = (0..<80).map { index in
            ChatMessage(role: index.isMultiple(of: 2) ? .user : .assistant,
                content: index == 79 ? "最新一条回复" : String(repeating: "第 \(index) 条消息，正文内容。", count: index % 7 == 1 ? 120 : 1))
        }
        func findScroll(_ view: UIView) -> UIScrollView? {
            if let scroll = view as? UIScrollView { return scroll }
            return view.subviews.lazy.compactMap(findScroll).first
        }
        for scheme in [ColorScheme.light, .dark] {
            let cases: [(String, UUID?)] = [("latest", nil), ("restored", history[70].id), ("missing", UUID())]
            for (scenario, target) in cases {
                let positions = ChatReadingPositions()
                if let target {
                    positions.conversations[conversation] = .init(visibleID: target, followsLatest: false)
                }
                let window = UIWindow(windowScene: scene)
                window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
                window.backgroundColor = .systemBackground
                let page = ChatMessageTimeline(conversationID: conversation, slots: history.map(ChatMessageSlot.init),
                    activeAssistantMessageID: nil,
                    modelChoices: timelineModelChoices, modelNotice: nil,
                    hybridDeviceToolsEnabled: false, hostConnectionPhase: .notApplicable,
                    pendingHostPermissionRequest: nil, onLoadCompactionSource: { _ in .exhausted },
                    onSuggestion: { _ in }, onPrimaryAction: {}, onHostPermissionDecision: { _, _ in },
                    readingPositions: positions, hasEarlierHistory: true, onLoadEarlier: {
                        XCTFail("Opening a timeline must not request an offscreen page of history")
                        return false
                    })
                    .environmentObject(container).environment(\.colorScheme, scheme)
                window.rootViewController = UIHostingController(rootView: page)
                window.isHidden = false
                defer { window.isHidden = true }
                try await Task.sleep(for: .milliseconds(550))
                let scroll = try XCTUnwrap(findScroll(window))
                let gap = scroll.contentSize.height + scroll.adjustedContentInset.bottom - scroll.bounds.height - scroll.contentOffset.y
                let image = UIGraphicsImageRenderer(bounds: window.bounds).image { _ in
                    window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
                }
                let shot = XCTAttachment(image: image)
                shot.name = "entry-\(scheme)-\(scenario)"
                shot.lifetime = .keepAlways
                add(shot)
                // A lazy stack can report a valid offset while painting no rows.
                let cg = try XCTUnwrap(image.cgImage)
                let body = try XCTUnwrap(cg.cropping(to: CGRect(x: 0, y: cg.height / 8,
                    width: cg.width, height: cg.height * 3 / 4)))
                var pixels = [UInt8](repeating: 0, count: 128 * 256)
                try pixels.withUnsafeMutableBytes { bytes in
                    let context = try XCTUnwrap(CGContext(data: bytes.baseAddress, width: 128,
                        height: 256, bitsPerComponent: 8, bytesPerRow: 128,
                        space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.none.rawValue))
                    context.draw(body, in: CGRect(x: 0, y: 0, width: 128, height: 256))
                }
                XCTAssertGreaterThan(pixels.filter { scheme == .dark ? $0 > 40 : $0 < 215 }.count, 100)
                if target == history[70].id {
                    XCTAssertGreaterThan(scroll.contentOffset.y, 0)
                    XCTAssertGreaterThan(gap, scroll.bounds.height)
                } else {
                    XCTAssertEqual(gap, 0, accuracy: 2)
                }
            }
        }
    }

    @MainActor
    func testStreamingTimelineHorizontalPosition() async throws {
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let runtime = try IOSApplicationRuntime(databaseURL: dir.appendingPathComponent("timeline.db"))
        let container = ServiceContainer(applicationRuntime: runtime)
        let conversation = UUID(), reply = UUID()
        let history = (0..<20).map { ChatMessage(role: .user, content: "上一条消息 \($0)") }
        func scrollViews(in view: UIView) -> [UIScrollView] {
            let nested = view.subviews.flatMap { scrollViews(in: $0) }
            guard let scroll = view as? UIScrollView else { return nested }
            return [scroll] + nested
        }
        for scheme in [ColorScheme.light, .dark] {
            let window = UIWindow(windowScene: scene)
            window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
            window.backgroundColor = .systemBackground
            var answer = "回复位置检测"
            var focused = false
            func timeline() -> some View {
                VStack(spacing: 0) {
                    ChatMessageTimeline(conversationID: conversation,
                        slots: (history + [ChatMessage(id: reply, role: .assistant, content: answer)]).map(ChatMessageSlot.init),
                        activeAssistantMessageID: reply,
                        modelChoices: timelineModelChoices, modelNotice: nil,
                        hybridDeviceToolsEnabled: false, hostConnectionPhase: .notApplicable,
                        pendingHostPermissionRequest: nil, onLoadCompactionSource: { _ in .exhausted },
                        onSuggestion: { _ in }, onPrimaryAction: {}, onHostPermissionDecision: { _, _ in })
                    ChatComposer(inputText: .constant(""), attachments: [], attachmentMessage: nil,
                        isImportingAttachments: false, isEditable: true, isGenerating: true,
                        focus: .constant(focused), onBeginAttachFiles: { { _ in } }, onRemoveAttachment: { _ in },
                        onSend: {}, onStop: {}, accessControl: Text("Nola"))
                }
                .environmentObject(container).environment(\.colorScheme, scheme)
            }
            let controller = UIHostingController(rootView: timeline())
            window.rootViewController = controller
            window.makeKeyAndVisible()
            defer { window.isHidden = true }
            try await Task.sleep(for: .milliseconds(550))
            let scroll = try XCTUnwrap(scrollViews(in: window).first { !($0 is UITextView) })
            let chunks = Array(repeating: "这是流式回复，", count: 10) + [
                "\n\n**重点**和正文", "\n\n```swift\n", String(repeating: "let answer = 42; ", count: 10),
                "\n```\n\n", "|标题|内容|备注|状态|\n|---|---|---|---|\n", "|数据|内容|链接|完成|\n",
                "|正在更新的较长字段名称及其内容|数字|说明|已完成|\n",
                "\n这是一段很长的文字", String(repeating: "Nola", count: 60)]
            var tableWidths: [CGFloat] = []
            var columnOrigins: [CGFloat] = []
            for (i, chunk) in chunks.enumerated() {
                if i == 1 { focused = true }
                if i == 7 { focused = false }
                answer += chunk
                controller.rootView = timeline()
                for _ in 0..<3 {
                    try await Task.sleep(for: .milliseconds(20))
                    XCTAssertEqual(scroll.convert(CGPoint.zero, to: window).x, 0, accuracy: 0.5)
                    XCTAssertLessThanOrEqual(scroll.contentSize.width - scroll.bounds.width, 0.5)
                }
                if i == 15 || i == 16 {
                    // The table follows the code block. Adding a long row must not move existing columns.
                    // Wait for Core's reveal pacer to catch up to the table row while verifying zero horizontal drift.
                    let expectedCell = i == 15 ? "完成" : "已完成"
                    let deadline = ContinuousClock.now.advanced(by: .seconds(3))
                    var matchedStatus: UITextView?
                    var views: [UIScrollView] = []
                    while ContinuousClock.now < deadline {
                        views = scrollViews(in: scroll)
                        XCTAssertEqual(scroll.convert(CGPoint.zero, to: window).x, 0, accuracy: 0.5)
                        XCTAssertLessThanOrEqual(scroll.contentSize.width - scroll.bounds.width, 0.5)
                        if let cell = views.compactMap({ $0 as? UITextView }).first(where: { $0.attributedText?.string == expectedCell }) {
                            matchedStatus = cell
                            break
                        }
                        try await Task.sleep(for: .milliseconds(30))
                    }
                    let status = try XCTUnwrap(
                        views.compactMap { $0 as? UITextView }.first { $0.attributedText?.string == "完成" },
                        "Expected table cell '完成' after waiting for '\(expectedCell)'"
                    )
                    XCTAssertNotNil(matchedStatus, "Expected table cell '\(expectedCell)' to reveal during streaming")
                    let table = try XCTUnwrap(views.last {
                        $0 !== scroll && $0 !== status && status.isDescendant(of: $0)
                    })
                    tableWidths.append(table.contentSize.width)
                    columnOrigins.append(status.convert(status.bounds, to: window).minX)
                }
                if [1, 9, 12, 15, 16, 18].contains(i) {
                    let image = UIGraphicsImageRenderer(bounds: window.bounds).image { _ in
                        window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
                    }
                    let shot = XCTAttachment(image: image)
                    shot.name = "timeline-\(scheme)-\(i)"
                    shot.lifetime = .keepAlways
                    add(shot)
                }
            }
            XCTAssertEqual(tableWidths.first, tableWidths.last)
            XCTAssertEqual(columnOrigins.first, columnOrigins.last)
        }
    }

    @MainActor
    func testStreamingAnswerKeepsVisiblePrefix() async throws {
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        for scheme in [ColorScheme.light, .dark] {
            let window = UIWindow(windowScene: scene)
            window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
            window.backgroundColor = .systemBackground
            var answer = "回答中已经显示的文字"
            func row(_ generation: Int, streaming: Bool = true) -> some View {
                ChatSmoothStreamingMarkdownView(content: answer, isStreaming: streaming)
                    .textSelection(.enabled)
                    .id(generation)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                    .padding(20)
                    .environment(\.colorScheme, scheme)
            }
            let controller = UIHostingController(rootView: row(0))
            window.rootViewController = controller
            window.isHidden = false
            defer { window.isHidden = true }
            func frame() -> UIImage {
                UIGraphicsImageRenderer(bounds: window.bounds).image { _ in
                    window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
                }
            }
            // Sample the original line only, excluding the moving activity dots.
            func ink(_ image: UIImage, x: CGFloat = 20, width: CGFloat = 145) throws -> Int {
                let rect = CGRect(x: x, y: window.safeAreaInsets.top + 20, width: width, height: 21)
                let crop = try XCTUnwrap(image.cgImage?.cropping(to: rect.applying(
                    .init(scaleX: image.scale, y: image.scale))))
                var pixels = [UInt8](repeating: 0, count: crop.width * crop.height)
                try pixels.withUnsafeMutableBytes { bytes in
                    let context = try XCTUnwrap(CGContext(data: bytes.baseAddress, width: crop.width,
                        height: crop.height, bitsPerComponent: 8, bytesPerRow: crop.width,
                        space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.none.rawValue))
                    context.draw(crop, in: CGRect(x: 0, y: 0, width: crop.width, height: crop.height))
                }
                return pixels.reduce(0) { $0 + (scheme == .dark ? Int($1) : 255 - Int($1)) }
            }
            try await Task.sleep(for: .milliseconds(450))
            let baseline = try ink(frame())
            XCTAssertGreaterThan(baseline, 10000)
            answer += "正在渐渐浮现"
            controller.rootView = row(0)
            // With Core's unified 60 chars/s reveal pacer, 6 characters arrive over ~100ms
            // and fade in across ~180ms; sample at 110ms so the tail is mid-wave.
            try await Task.sleep(for: .milliseconds(110))
            let wave = frame()
            try await Task.sleep(for: .milliseconds(320))
            let settled = frame()
            for (name, image) in [("wave", wave), ("settled", settled)] {
                let shot = XCTAttachment(image: image)
                shot.name = "streaming-\(scheme)-\(name)"
                shot.lifetime = .keepAlways
                add(shot)
                XCTAssertGreaterThan(try ink(image), baseline * 9 / 10)
            }
            let tail = try ink(wave, x: 244, width: 48)
            let finalTail = try ink(settled, x: 244, width: 48)
            XCTAssertGreaterThan(tail, finalTail / 10)
            XCTAssertLessThan(tail, finalTail * 9 / 10)
            let chunks = ["。", "\n\n", "**第二段**", "继续", "输出。", "\n\n- 第一项", "\n- 第二项", "。",
                          "\n\nCafe", "\u{301} ", "👩", "🏽", "\u{200D}", "💻", " 流式输出完成"]
            for (index, chunk) in chunks.enumerated() {
                answer += chunk
                // A lazy timeline row can remount while returning to the live answer.
                controller.rootView = row(index < 4 ? 0 : 1, streaming: index != chunks.count - 1)
                try await Task.sleep(for: .milliseconds(55))
                let image = frame()
                if index == 4 || index == chunks.count - 1 {
                    let shot = XCTAttachment(image: image)
                    shot.name = "streaming-\(scheme)-\(index)"
                    shot.lifetime = .keepAlways
                    add(shot)
                }
                XCTAssertGreaterThan(try ink(image), baseline * 9 / 10, "Frame \(index), \(scheme)")
            }
            func text(in view: UIView) -> String {
                if let native = view as? UITextView { return native.text ?? "" }
                return view.subviews.map { text(in: $0) }.joined()
            }
            try await Task.sleep(for: .milliseconds(280))
            let visible = text(in: window)
            XCTAssertTrue(visible.contains("Cafe\u{301} 👩🏽‍💻 流式输出完成"), "Missing joined characters in \(visible)")
            XCTAssertEqual(visible.components(separatedBy: "流式输出完成").count, 2)

        }
    }

    @MainActor
    func testReasoningDisclosureGeometry() async throws {
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        let part = IOSConversationProjectionV1.Part.reasoning(.init(
            partID: "review", revision: 1, state: .completed, title: "思考过程",
            summary: "检查会话记录，核对工具调用顺序。\n比较各平台的阅读位置。\n确认展开与收起时，后续消息跟随正文移动。"
        ))
        for scheme in [ColorScheme.light, .dark] {
            var heights: [CGFloat] = []
            func timeline(open: Bool) -> some View {
                VStack(alignment: .leading) {
                    ChatCanonicalExecutionProcess(parts: [part], events: [], activities: [], isLive: false,
                        expanded: .constant(open), toolExpanded: { _ in .constant(false) },
                        technicalExpanded: { _ in .constant(false) }, reader: { _ in .constant(nil) })
                        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { heights.append($0) }
                    Text("检查完成。")
                    Spacer()
                }.padding().environment(\.colorScheme, scheme)
            }
            let window = UIWindow(windowScene: scene)
            let controller = UIHostingController(rootView: timeline(open: false))
            window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
            window.rootViewController = controller
            window.isHidden = false
            defer { window.isHidden = true }
            try await Task.sleep(for: .milliseconds(350))
            let closed = try XCTUnwrap(heights.last)
            controller.rootView = timeline(open: true)
            try await Task.sleep(for: .milliseconds(450))
            let opened = try XCTUnwrap(heights.last)
            XCTAssertGreaterThan(opened, closed + 30)
            let image = UIGraphicsImageRenderer(bounds: window.bounds).image { _ in
                window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
            }
            let shot = XCTAttachment(image: image)
            shot.name = "reasoning-\(scheme)"
            shot.lifetime = .keepAlways
            add(shot)
            XCTAssertTrue(heights.contains { $0 > closed + 1 && $0 < opened - 1 }, "Expansion: \(heights)")
            heights.removeAll()
            controller.rootView = timeline(open: false)
            try await Task.sleep(for: .milliseconds(400))
            XCTAssertEqual(try XCTUnwrap(heights.last), closed, accuracy: 1)
            XCTAssertTrue(heights.contains { $0 > closed + 1 && $0 < opened - 1 }, "Collapse: \(heights)")
        }
    }

    @MainActor
    func testDirectApprovalScope() async throws {
        guard let cfg = loadBootstrapEnv(), URL(string: cfg.model_url)?.host == "127.0.0.1" else {
            throw XCTSkip("Requires the isolated mobile E2E model endpoint")
        }
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let runtime = try IOSApplicationRuntime(databaseURL: dir.appendingPathComponent("approval.db"))
        let store = try LocalConversationStore(applicationRuntime: runtime)
        let owner = try store.createConversation(title: "工具审批", language: "zh-Hans").id
        var copy = try XCTUnwrap(runtime.listToolsets().first { $0.id == "preset_readonly_code_audit" })
        copy.description = copy.localizedDescription
        copy.id = ""
        copy.builtinPreset = false
        copy.name = "本地审计"
        var saved = try runtime.createToolset(copy)
        saved.name = "代码检查"
        _ = try runtime.updateToolset(id: saved.id, toolset: saved)
        let id = owner.uuidString

        // Interrupt a draft save before delivery. A second real conversation
        // must still accept writes without replaying or dropping the first.
        let other = try store.createConversation(title: "独立草稿", language: "zh-Hans").id.uuidString
        let journal = ApplePendingCommandJournal(databaseURL: runtime.databaseURL,
                                                 validateOwners: IOSPendingCommandOwner.validateJournalOwners)
        let requestID = UUID().uuidString.lowercased()
        let arguments: [String: Any] = ["conversation_id": id, "patch": ["draft_text": "原草稿"]]
        let intent: [String: Any] = [
            "request_id": requestID, "client_id": "ios-application",
            "protocol_version": IOSApplicationRuntime.expectedServiceProtocol,
            "command": ["type": "conversation_control_patch", "arguments": arguments]
        ]
        func retainDraft() throws {
            let tx = try journal.beginTransaction()
            defer { tx.close() }
            XCTAssertTrue(try tx.load().isEmpty)
            try tx.save([requestID: intent])
        }
        try retainDraft()
        let independent = try runtime.patchConversationControlState(conversationID: other, patch: .init(draftText: "独立内容"))
        XCTAssertEqual(independent.control.draftText, "独立内容")
        var pendingMessage: String?
        XCTAssertThrowsError(try runtime.patchConversationControlState(conversationID: id, patch: .init(draftText: "后续编辑"))) {
            guard case IOSApplicationRuntimeError.outcomePending(let blocker) = $0 else { return XCTFail(String(describing: $0)) }
            XCTAssertEqual(blocker, requestID)
            pendingMessage = $0.localizedDescription
        }
        let message = try XCTUnwrap(pendingMessage)
        XCTAssertFalse(message.contains(requestID))
        let pendingKey = "The result is still unconfirmed. Refresh before trying again."
        for language in ["zh-Hans", "zh-Hant", "en", "ja", "ko", "de", "es", "fr", "ru", "pt-BR", "ar", "it", "hi", "id"] {
            let path = try XCTUnwrap(Bundle.main.path(forResource: language, ofType: "lproj"))
            let localized = try XCTUnwrap(Bundle(path: path))
            let text = localized.localizedString(forKey: pendingKey, value: "__missing__", table: nil)
            XCTAssertNotEqual(text, "__missing__", language)
            if language != "en" { XCTAssertNotEqual(text, pendingKey, language) }
        }
        if Bundle.main.preferredLocalizations.first?.hasPrefix("zh-Hans") == true {
            XCTAssertEqual(message, "结果尚未确认。请先刷新，再重试。")
        }
        var presentation = ChatErrorPresentation()
        presentation.observe(.error(message), conversationID: owner)
        let occurrence = try XCTUnwrap(presentation.occurrenceID)
        presentation.observe(.error(message), conversationID: owner)
        XCTAssertFalse(presentation.dismiss(occurrenceID: occurrence, conversationID: UUID(uuidString: other)))
        XCTAssertTrue(presentation.dismiss(occurrenceID: occurrence, conversationID: owner))
        XCTAssertNil(presentation.message)
        do {
            let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
            for scheme in [ColorScheme.light, .dark] {
                let window = UIWindow(windowScene: scene)
                defer { window.isHidden = true }
                window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
                let banner = ChatSubmissionErrorBanner(message: message, onDismissPermissionError: {})
                    .environment(\.colorScheme, scheme)
                window.rootViewController = UIHostingController(rootView: banner)
                window.isHidden = false
                try await Task.sleep(for: .milliseconds(200))
                let bounds = CGRect(x: 0, y: window.bounds.midY - 78, width: window.bounds.width, height: 156)
                let image = UIGraphicsImageRenderer(bounds: bounds).image { _ in
                    window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
                }
                let screenshot = XCTAttachment(image: image)
                screenshot.name = "pending-\(scheme)"
                screenshot.lifetime = .keepAlways
                add(screenshot)
            }
        }
        XCTAssertEqual(try runtime.conversationRuntimeSnapshot(conversationID: id).control.draftText, "")
        _ = try runtime.recoverPendingCommands()
        XCTAssertEqual(try runtime.conversationRuntimeSnapshot(conversationID: id).control.draftText, "原草稿")
        // A later write makes the text differ. Only the original durable
        // receipt can confirm the interrupted write.
        _ = try runtime.patchConversationControlState(conversationID: id, patch: .init(draftText: "另一次编辑"))
        try retainDraft()
        _ = try runtime.patchConversationControlState(conversationID: id, patch: .init(draftText: ""))
        XCTAssertEqual(try runtime.conversationRuntimeSnapshot(conversationID: id).control.draftText, "")
        // A real rejection with canonical error_detail must release its journal entry.
        XCTAssertThrowsError(try runtime.patchConversationControlState(conversationID: id, patch: .init(activeToolsetIDs: ["missing-toolset"]))) {
            guard case IOSApplicationRuntimeError.rejected = $0 else { return XCTFail(String(describing: $0)) }
        }
        _ = try runtime.patchConversationControlState(conversationID: id, patch: .init(activeToolsetIDs: [saved.id]))
        let reopened = try IOSApplicationRuntime(databaseURL: runtime.databaseURL)
        XCTAssertEqual(try reopened.conversationRuntimeSnapshot(conversationID: id).control.activeToolsetIDs, [saved.id])
        XCTAssertEqual(try reopened.listToolsets().first { $0.id == saved.id }?.name, saved.name)
        _ = try runtime.patchConversationControlState(conversationID: id, patch: .init(activeToolsetIDs: []))
        let previous = IOSApplicationRuntime.shared
        IOSApplicationRuntime.installShared(runtime)
        defer { IOSApplicationRuntime.installShared(previous) }
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        for scheme in [ColorScheme.light, .dark] {
            let window = UIWindow(windowScene: scene)
            let content = ScrollView { AppleCustomToolsAndToolsetsView().padding() }
                .environment(\.colorScheme, scheme)
            window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
            window.rootViewController = UIHostingController(rootView: content)
            window.isHidden = false
            defer { window.isHidden = true }
            try await Task.sleep(nanoseconds: 1_600_000_000)
            let image = UIGraphicsImageRenderer(bounds: window.bounds).image { _ in
                window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
            }
            let screenshot = XCTAttachment(image: image)
            screenshot.name = "toolsets-\(scheme)"
            screenshot.lifetime = .keepAlways
            add(screenshot)
        }
        let file = dir.appendingPathComponent("review.txt")
        for choice in [AgentCorePermissionDecision.deny, .allowConversation, nil] {
            try Data("old".utf8).write(to: file)
            let turn = IOSCanonicalAgentTurnIdentity(userMessageID: UUID())
            var reviewed = false
            _ = try await IOSCoreAgentTurnRunner.run(runtime: runtime, conversationID: owner.uuidString,
                runID: turn.submissionID, userMessageID: turn.userMessageID, assistantMessageID: turn.assistantMessageID,
                prompt: "[E2E_DIRECT_APPROVAL]", systemPrompt: "Test conversation", systemBlocks: [],
                route: ["protocol": "openai_chat", "endpoint": cfg.model_url, "api_key": "isolated-e2e",
                    "model": cfg.model_id, "context_window": 32768, "max_output_tokens": 512],
                deviceTools: IOSCoreAgentTurnRunner.buildDeviceToolSchemas(), permissionProfile: "cautious", localModelClient: nil,
                hostExecutor: IOSAgentHostExecutor(applicationRuntime: runtime), onPumpCreated: { _ in },
                callbacks: .init(onUserMessageCommitted: {}, onTextDelta: { _ in }, onReasoningDelta: { _ in },
                    onStreamReset: {}, onModelRetry: { _ in }, onToolStarted: { _, _, _ in }, onToolFinished: { _, _, _, _ in },
                    onJournalCommitted: {}, onApprovalRequest: { request, expiry in
                        XCTAssertFalse(reviewed)
                        reviewed = true
                        XCTAssertEqual(request.toolName, "write_file")
                        XCTAssertTrue(request.allowConversation)
                        XCTAssertGreaterThan(expiry, Int64(Date().timeIntervalSince1970 * 1000))
                        XCTAssertTrue(request.permissionCard.argsPreview.contains("review.txt"))
                        XCTAssertEqual(request.permissionCard.match, "review.txt")
                        if choice == .deny {
                            for scheme in [ColorScheme.light, .dark] {
                                let card = HostPermissionDecisionCard(request: request.permissionCard) { _, _ in }
                                    .padding().frame(width: 390).background(Color(uiColor: .systemBackground))
                                    .environment(\.colorScheme, scheme)
                                let renderer = ImageRenderer(content: card)
                                guard let image = renderer.uiImage else { XCTFail("Missing approval card"); return .deny }
                                let screenshot = XCTAttachment(image: image)
                                screenshot.name = "approval-\(scheme)"
                                screenshot.lifetime = .keepAlways
                                self.add(screenshot)
                            }
                        }
                        return choice ?? .deny
                    }, onUserQuestion: { _, _, _ in nil }))
            XCTAssertEqual(reviewed, choice != nil)
            XCTAssertEqual(try String(contentsOf: file, encoding: .utf8), choice == .deny ? "old" : "new")
        }
    }

    @MainActor
    func testRealHEICTranscodingStrictVisionLiveHostApprovalAndControlState() async throws {
        guard let cfg = loadBootstrapEnv(), let baseURL = URL(string: cfg.host_url) else {
            throw XCTSkip("Run via scripts/run_mobile_real_scenario_e2e.py --platform ios to attach live nola web Host")
        }

        // 1. Load REAL macOS-generated HEIC photo and verify ChatAttachmentPipeline transcodes it to JPEG!
        let heicURL = URL(fileURLWithPath: cfg.fixture_dir).appendingPathComponent("iphone_photo.heic")
        let heicData = try Data(contentsOf: heicURL)
        XCTAssertGreaterThan(heicData.count, 256, "Real HEIC photo must be non-empty")
        XCTAssertLessThan(heicData.count, 4 * 1024 * 1024, "Test specifically exercises <= 4MB HEIC transcoding")

        let normalized = try ChatAttachmentPipeline.normalizedImagePayload(data: heicData, contentType: .heic)
        XCTAssertEqual(normalized.mimeType, "image/jpeg", "iPhone HEIC photo must be transcoded to image/jpeg even when <= 4MB")
        XCTAssertTrue(
            normalized.data.starts(with: [0xFF, 0xD8, 0xFF]),
            "Transcoded output must have valid JPEG magic bytes"
        )

        // 2. Connect real WebAgentProvider to LIVE `nola web` Host (zero mocks, real AES-GCM + mobile token!)
        let providerConfig = WebAgentProvider.Config(baseURL: baseURL, token: cfg.token, model: cfg.model_id)
        let provider = WebAgentProvider(config: providerConfig)

        let createReq = try buildEncryptedMobileRequest(
            baseURL: baseURL,
            path: "chat/conversations",
            method: "POST",
            body: ["title": "iOS Real Scenario E2E"],
            token: cfg.token
        )
        let (createData, createResp) = try await URLSession.shared.data(for: createReq)
        XCTAssertEqual((createResp as? HTTPURLResponse)?.statusCode, 200)
        let rawCreated = try XCTUnwrap(JSONSerialization.jsonObject(with: createData) as? [String: Any])
        let createdObj = decryptSSEObjectIfNeeded(rawCreated, token: cfg.token)
        let remoteConvID = try XCTUnwrap((createdObj["conversationId"] as? String) ?? (createdObj["id"] as? String))
        XCTAssertFalse(remoteConvID.isEmpty)
        let (healthData, _) = try await URLSession.shared.data(from: baseURL.appendingPathComponent("api/health"))
        let health = try XCTUnwrap(JSONSerialization.jsonObject(with: healthData) as? [String: Any])
        let hostID = try XCTUnwrap((health["host"] as? [String: Any])?["id"] as? String)
        let pinClient = WebAgentProvider(config: .init(baseURL: baseURL, token: cfg.token, expectedHostId: hostID))
        let initialPins = try await pinClient.conversationPins([remoteConvID])
        let initial = try XCTUnwrap(initialPins[remoteConvID])
        XCTAssertFalse(initial.isPinned)
        try await pinClient.setConversationShelf(remoteConvID, .pinned(true), expectedRevision: initial.configurationRevision)
        let pinnedRows = try await pinClient.conversationPins([remoteConvID])
        let pinned = try XCTUnwrap(pinnedRows[remoteConvID])
        XCTAssertTrue(pinned.isPinned)
        try await pinClient.setConversationShelf(remoteConvID, .pinned(false), expectedRevision: pinned.configurationRevision)
        let finalPins = try await pinClient.conversationPins([remoteConvID])
        XCTAssertEqual(finalPins[remoteConvID]?.isPinned, false)

        // 3. Patch control state (`cautious`, `reasoning_effort = high`, `model_override`) & verify snapshot
        let patched = try await provider.patchConversationControlState(
            conversationID: remoteConvID,
            patch: AppleConversationControlPatch(
                permissionProfile: "cautious",
                planMode: false,
                modelOverride: cfg.model_id,
                reasoningEffort: "high"
            )
        )
        XCTAssertEqual(patched.control.permissionProfile, "cautious")
        XCTAssertEqual(patched.control.reasoningEffort, "high")

        let snapshot = try await provider.fetchConversationRuntimeSnapshot(conversationID: remoteConvID)
        XCTAssertEqual(snapshot.control.permissionProfile, "cautious")
        XCTAssertEqual(snapshot.control.reasoningEffort, "high")

        let queue = AppleConversationQueue.remote(try WebAgentProvider.makeEndpoint(baseURL: baseURL, token: cfg.token))
        let rejected = try await queue.executeCommand("/stop other", conversationID: remoteConvID)
        XCTAssertFalse(rejected.ok)
        XCTAssertEqual(rejected.kind, "error")
        let checked = try await queue.executeCommand("/thinking", conversationID: remoteConvID)
        XCTAssertTrue(checked.ok)
        XCTAssertTrue(checked.output?.contains("high") == true)
        let prompt = "保留段落\n    和缩进"
        let guide = try await queue.executeCommand("/guide " + prompt, conversationID: remoteConvID)
        XCTAssertEqual(guide.prompt, prompt)
        let priority = try await queue.apply(.enqueueNow(prompt), to: remoteConvID)
        XCTAssertEqual(priority.queuedMessages.first?.mode, "steer")
        let priorityRemoval = try await queue.apply(.remove(try XCTUnwrap(priority.item?.id)), to: remoteConvID)
        XCTAssertTrue(priorityRemoval.removed)
        let queued = try await queue.apply(.enqueue("保留队列内容"), to: remoteConvID)
        let item = try XCTUnwrap(queued.item)
        let reloadedQueue = try await queue.load(remoteConvID)
        XCTAssertEqual(reloadedQueue.first?.id, item.id)
        let steered = try await queue.apply(.steer(item.id), to: remoteConvID)
        XCTAssertEqual(steered.queuedMessages.first?.mode, "steer")
        let removed = try await queue.apply(.remove(item.id), to: remoteConvID)
        XCTAssertTrue(removed.removed)
        XCTAssertTrue(removed.queuedMessages.isEmpty)

        // 4. Turn 1: Send transcoded real HEIC->JPEG attachment over AES-GCM to live Host -> strict vision model server
        // (If HEIC had not been transcoded, the strict model server rejects with HTTP 400!)
        let jpegB64 = normalized.data.base64EncodedString()
        let turn1Req = try buildEncryptedMobileRequest(
            baseURL: baseURL,
            path: "chat/conversations/\(remoteConvID)/messages",
            method: "POST",
            body: [
                "content": "[E2E_VISION] 请检查我上传的 iPhone 照片",
                "expert_dispatch": "main_agent",
                "attachments": [[
                    "name": "iphone_photo.jpg",
                    "mime_type": normalized.mimeType,
                    "data_base64": jpegB64,
                    "kind": "image"
                ]]
            ],
            token: cfg.token,
            acceptSSE: true
        )
        let (turn1Bytes, turn1Resp) = try await URLSession.shared.bytes(for: turn1Req)
        XCTAssertEqual((turn1Resp as? HTTPURLResponse)?.statusCode, 200)
        var turn1Text = ""
        var turn1Errors: [String] = []
        var sawTurn1Completed = false
        for try await line in turn1Bytes.lines {
            guard line.hasPrefix("data: ") else { continue }
            let payload = String(line.dropFirst(6)).trimmingCharacters(in: .whitespacesAndNewlines)
            guard !payload.isEmpty, payload != "[DONE]",
                  let data = payload.data(using: .utf8),
                  let rawObj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { continue }
            let obj = decryptSSEObjectIfNeeded(rawObj, token: cfg.token)
            if let ev = WebAgentProvider.parseSSEObject(obj) {
                switch ev {
                case .v2TextDelta(let delta): turn1Text += delta
                case .v2TurnCompleted(_, _, let cancelled, let incomplete): sawTurn1Completed = !cancelled && !incomplete
                case .error(let msg): turn1Errors.append(msg)
                default: break
                }
            }
        }
        XCTAssertTrue(turn1Errors.isEmpty, "Real Turn 1 SSE must have zero protocol violation errors, got: \(turn1Errors)")
        XCTAssertTrue(sawTurn1Completed, "Real Turn 1 must emit v2TurnCompleted")
        XCTAssertTrue(turn1Text.contains("VISION_JPEG_VERIFIED:1"), "Strict vision server must verify real JPEG bytes, got: \(turn1Text)")

        // 5. Turn 2: Real cautious-mode bash tool approval -> live Host emits `permission_requested` ->
        // iOS calls `provider.v2RespondPermission` -> live Host emits `permission_resolved` + tool result!
        let turn2Req = try buildEncryptedMobileRequest(
            baseURL: baseURL,
            path: "chat/conversations/\(remoteConvID)/messages",
            method: "POST",
            body: [
                "content": "[E2E_TOOL_APPROVAL] 请覆盖 e2e_target.txt",
                "expert_dispatch": "main_agent",
                "permissionProfile": "cautious"
            ],
            token: cfg.token,
            acceptSSE: true
        )
        let (turn2Bytes, turn2Resp) = try await URLSession.shared.bytes(for: turn2Req)
        XCTAssertEqual((turn2Resp as? HTTPURLResponse)?.statusCode, 200)
        var turn2Text = ""
        var turn2Errors: [String] = []
        var approvedRequest = false
        var sawTurn2Completed = false
        for try await line in turn2Bytes.lines {
            guard line.hasPrefix("data: ") else { continue }
            let payload = String(line.dropFirst(6)).trimmingCharacters(in: .whitespacesAndNewlines)
            guard !payload.isEmpty, payload != "[DONE]",
                  let data = payload.data(using: .utf8),
                  let rawObj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { continue }
            let obj = decryptSSEObjectIfNeeded(rawObj, token: cfg.token)
            if let ev = WebAgentProvider.parseSSEObject(obj) {
                switch ev {
                case .v2PermissionRequested(let requestID, _, _, _, _, _, _):
                    approvedRequest = true
                    try await provider.v2RespondPermission(
                        conversationID: remoteConvID,
                        requestID: requestID,
                        allow: true,
                        scope: "once"
                    )
                case .permissionRequest(let req, _):
                    approvedRequest = true
                    try await provider.v2RespondPermission(
                        conversationID: remoteConvID,
                        requestID: req.id,
                        allow: true,
                        scope: "once"
                    )
                case .v2TextDelta(let delta): turn2Text += delta
                case .v2TurnCompleted(_, _, let cancelled, let incomplete): sawTurn2Completed = !cancelled && !incomplete
                case .error(let msg): turn2Errors.append(msg)
                default: break
                }
            }
        }
        XCTAssertTrue(approvedRequest, "Turn 2 under cautious mode must trigger real permission_requested")
        XCTAssertTrue(turn2Errors.isEmpty, "Real approval flow (including permission_resolved) must produce ZERO errors, got: \(turn2Errors)")
        XCTAssertTrue(sawTurn2Completed, "Turn 2 must complete cleanly after approval")
        XCTAssertTrue(turn2Text.contains("TOOL_APPROVAL_FLOW_VERIFIED"), "Turn 2 must complete tool execution, got: \(turn2Text)")

        // 6. The ordered Core upload must preserve the transcoded JPEG.
        let photo = ModelInput.Attachment(name: "iphone_photo.jpg", mimeType: normalized.mimeType, base64Data: jpegB64)
        XCTAssertEqual(photo.corePayload["mimeType"], "image/jpeg")
        XCTAssertEqual(photo.corePayload["dataBase64"], jpegB64)

        // 7. Turn 3: Real mid-stream cancellation preserves partial text and unblocks Host cleanly
        let turn3Req = try buildEncryptedMobileRequest(
            baseURL: baseURL,
            path: "chat/conversations/\(remoteConvID)/messages",
            method: "POST",
            body: [
                "content": "[E2E_SLOW_STREAM] iOS 慢速流式取消测试",
                "expert_dispatch": "main_agent"
            ],
            token: cfg.token,
            acceptSSE: true
        )
        let (turn3Bytes, turn3Resp) = try await URLSession.shared.bytes(for: turn3Req)
        XCTAssertEqual((turn3Resp as? HTTPURLResponse)?.statusCode, 200)
        var partialText = ""
        var cancelSent = false
        for try await line in turn3Bytes.lines {
            guard line.hasPrefix("data: ") else { continue }
            let payload = String(line.dropFirst(6)).trimmingCharacters(in: .whitespacesAndNewlines)
            guard !payload.isEmpty, payload != "[DONE]",
                  let data = payload.data(using: .utf8),
                  let rawObj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { continue }
            let obj = decryptSSEObjectIfNeeded(rawObj, token: cfg.token)
            if case .v2TextDelta(let delta) = WebAgentProvider.parseSSEObject(obj) {
                partialText += delta
                if partialText.contains("SLOW_TEXT_PARTIAL_START") && !cancelSent {
                    cancelSent = true
                    let cancelReq = try buildEncryptedMobileRequest(
                        baseURL: baseURL,
                        path: "chat/conversations/\(remoteConvID)/cancel",
                        method: "POST",
                        body: [:],
                        token: cfg.token
                    )
                    let (_, cancelResp) = try await URLSession.shared.data(for: cancelReq)
                    XCTAssertTrue((200..<300).contains((cancelResp as? HTTPURLResponse)?.statusCode ?? 0))
                }
            }
        }
        XCTAssertTrue(partialText.contains("SLOW_TEXT_PARTIAL_START"), "Slow stream must receive partial text before cancel")
        XCTAssertTrue(cancelSent, "Cancel request must have been sent to live Host")

        // Clean up remote conversation on live Host
        let delReq = try buildEncryptedMobileRequest(
            baseURL: baseURL,
            path: "chat/conversations/\(remoteConvID)",
            method: "DELETE",
            body: nil,
            token: cfg.token
        )
        let (_, delResp) = try await URLSession.shared.data(for: delReq)
        XCTAssertTrue((200..<300).contains((delResp as? HTTPURLResponse)?.statusCode ?? 0))
    }

    @MainActor
    func testAllPagesMemoryDataSourcesSecurityPolicyCapabilitiesAndActivityEndToEnd() async throws {
        guard let cfg = loadBootstrapEnv(), let baseURL = URL(string: cfg.host_url) else {
            throw XCTSkip("Run via scripts/run_mobile_real_scenario_e2e.py --platform ios to attach live nola web Host")
        }

        // Helper to execute encrypted mobile JSON requests and decrypt response object
        func mobileJSON(
            path: String,
            method: String = "GET",
            body: [String: Any]? = nil
        ) async throws -> (Int, [String: Any]) {
            let req = try buildEncryptedMobileRequest(
                baseURL: baseURL,
                path: path,
                method: method,
                body: body,
                token: cfg.token
            )
            let (data, resp) = try await URLSession.shared.data(for: req)
            let status = (resp as? HTTPURLResponse)?.statusCode ?? 0
            let raw = (try? JSONSerialization.jsonObject(with: data) as? [String: Any]) ?? [:]
            return (status, decryptSSEObjectIfNeeded(raw, token: cfg.token))
        }

        // 1. Information / Memory & Data Sources on live Host (real create -> list -> delete)
        let memSentinel = "iOS-Real-E2E-Memory-\(UUID().uuidString.prefix(8))"
        let (createMemStatus, createdMem) = try await mobileJSON(
            path: "memory",
            method: "POST",
            body: [
                "title": "iOS E2E Memory",
                "content": memSentinel,
                "scope": "global",
                "kind": "preference"
            ]
        )
        XCTAssertEqual(createMemStatus, 200, "POST /api/memory must succeed")
        let memID = (createdMem["item"] as? [String: Any])?["id"] as? String
            ?? (createdMem["record"] as? [String: Any])?["id"] as? String
            ?? ""
        XCTAssertFalse(memID.isEmpty, "Created memory must return an id: \(createdMem)")

        let (listMemStatus, listedMem) = try await mobileJSON(path: "memory")
        XCTAssertEqual(listMemStatus, 200, "GET /api/memory must succeed")
        let memItems = (listedMem["items"] as? [[String: Any]]) ?? []
        XCTAssertTrue(
            memItems.contains { ($0["content"] as? String)?.contains(memSentinel) == true },
            "GET /api/memory must contain newly created memory"
        )

        let (delMemStatus, _) = try await mobileJSON(path: "memory/\(memID)", method: "DELETE")
        XCTAssertTrue((200..<300).contains(delMemStatus), "DELETE /api/memory/{id} must succeed")

        let (dsStatus, dsObj) = try await mobileJSON(path: "data-sources")
        XCTAssertEqual(dsStatus, 200, "GET /api/data-sources must succeed")
        XCTAssertNotNil(dsObj["data_sources"] ?? dsObj["items"], "GET /api/data-sources must return data_sources/items")

        // 2. Local SQLite v2 IOSApplicationRuntime parity (listMemories + security_policy_get / patch / revoke_rule)
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("nola-ios-e2e-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let localRuntime = try IOSApplicationRuntime(databaseURL: tempDir.appendingPathComponent("nola-e2e.db"))
        let localID = UUID().uuidString
        try localRuntime.createConversation(id: localID, title: "本机对话", settingsJSON: "{}",
            createdAtMs: 1000, updatedAtMs: 1000)
        let localRow = try XCTUnwrap(IOSWorkspaceReadFacts.conversationDirectory(runtime: localRuntime)
            .first { $0.canonicalID == localID })
        XCTAssertFalse(localRow.shelf.isPinned)
        let receipt = try localRuntime.patchConversationConfiguration(id: localID,
            expectedRevision: XCTUnwrap(localRow.configurationRevision), patchJSON: #"{"isPinned":true}"#, updatedAtMs: 2000)
        try receipt.requireCommitted()
        let refreshed = try IOSWorkspaceReadFacts.conversationDirectory(runtime: localRuntime)
        XCTAssertEqual(refreshed.first { $0.canonicalID == localID }?.shelf.isPinned, true)
        let initialMemories = try localRuntime.listMemories(limit: 100)
        XCTAssertNotNil(initialMemories)

        func runLocalAgentCommand(_ payload: [String: Any]) throws -> Data {
            let rawData = try JSONSerialization.data(withJSONObject: payload)
            let cmd = try JSONDecoder().decode(AgentCoreJSONValue.self, from: rawData)
            let res = try localRuntime.executeAgentCommand(cmd)
            return try JSONEncoder().encode(res)
        }

        let getPolicyData = try runLocalAgentCommand(["type": "security_policy_get"])
        let initialPolicy = try XCTUnwrap(AppleSecurityPolicyState.decode(from: getPolicyData))
        let targetMode = initialPolicy.piiRedactionMode == .always ? "auto" : "always"

        let patchPolicyData = try runLocalAgentCommand([
            "type": "security_policy_patch",
            "pii_redaction_mode": targetMode,
            "data_boundary": ["auto_recall_memory_default": false]
        ])
        let patchedPolicy = try XCTUnwrap(AppleSecurityPolicyState.decode(from: patchPolicyData))
        XCTAssertEqual(patchedPolicy.piiRedactionMode.rawValue, targetMode)

        let revokeData = try runLocalAgentCommand(["type": "security_policy_revoke_rule"])
        XCTAssertNotNil(AppleSecurityPolicyState.decode(from: revokeData))

        // 3. Settings & Permissions & Data on live Host (GET / PATCH /api/mobile/security/policy roundtrip)
        let (secGetStatus, secGetObj) = try await mobileJSON(path: "security/policy")
        XCTAssertEqual(secGetStatus, 200, "GET /api/mobile/security/policy must succeed")
        let secGetData = try JSONSerialization.data(withJSONObject: secGetObj)
        let hostSecurityPolicy = try XCTUnwrap(
            AppleSecurityPolicyState.decode(from: secGetData),
            "GET /api/mobile/security/policy must decode via AppleSecurityPolicyState.decode(from:)"
        )
        XCTAssertEqual(hostSecurityPolicy.domainDecisions.count, AppleToolCapabilityDomain.allCases.count)

        let (secPatchStatus, secPatchedObj) = try await mobileJSON(
            path: "security/policy",
            method: "PATCH",
            body: ["data_boundary": ["pii_redaction_mode": "always"]]
        )
        XCTAssertEqual(secPatchStatus, 200, "PATCH /api/mobile/security/policy must succeed")
        let secPatchedData = try JSONSerialization.data(withJSONObject: secPatchedObj)
        let patchedHostPolicy = try XCTUnwrap(
            AppleSecurityPolicyState.decode(from: secPatchedData),
            "PATCH /api/mobile/security/policy must decode via AppleSecurityPolicyState.decode(from:)"
        )
        XCTAssertEqual(patchedHostPolicy.piiRedactionMode, .always)

        // Restore default pii_redaction_mode
        let (secRestoreStatus, _) = try await mobileJSON(
            path: "security/policy",
            method: "PATCH",
            body: ["data_boundary": ["pii_redaction_mode": "auto"]]
        )
        XCTAssertEqual(secRestoreStatus, 200)

        // 4. Live Host /api/mobile/agent/settings -> production WebAgentProvider.HostAgentSettings
        let (settingsStatus, settingsObj) = try await mobileJSON(path: "agent/settings")
        XCTAssertEqual(settingsStatus, 200, "GET /api/mobile/agent/settings must succeed")
        let settingsData = try JSONSerialization.data(withJSONObject: settingsObj)
        let hostSettings = try JSONDecoder().decode(WebAgentProvider.HostAgentSettings.self, from: settingsData)
        XCTAssertFalse(hostSettings.execution_backends.isEmpty, "HostAgentSettings.execution_backends must be non-empty")
        XCTAssertTrue(hostSettings.execution_backends.contains(where: { $0.id == "nola" }))
        let hostExternalBackends = hostSettings.execution_backends.filter { $0.id != "nola" }
        XCTAssertFalse(hostExternalBackends.isEmpty, "HostAgentSettings.execution_backends must include external backends")
        XCTAssertTrue(
            hostExternalBackends.contains(where: { !($0.installCommands ?? []).isEmpty }),
            "HostAgentSettings.execution_backends must decode installCommands from Rust [{command, via}] objects"
        )
        if let rawMCPServers = settingsObj["mcp_servers"] as? [[String: Any]], !rawMCPServers.isEmpty {
            XCTAssertEqual(
                hostSettings.mcp_servers.count,
                rawMCPServers.count,
                "All seeded mcp_servers (including stdio servers with null endpoint) must decode into HostMCPServer"
            )
            for server in hostSettings.mcp_servers {
                XCTAssertFalse(server.serverID.isEmpty)
            }
        }
        if let rawMessaging = settingsObj["messaging"] as? [String: Any],
           let rawChannels = rawMessaging["channels"] as? [[String: Any]], !rawChannels.isEmpty {
            let decodedChannels = try XCTUnwrap(hostSettings.messaging?.channels)
            XCTAssertEqual(
                decodedChannels.count,
                rawChannels.count,
                "All seeded messaging.channels must decode with connection_id"
            )
            for channel in decodedChannels {
                XCTAssertFalse(channel.connection_id.isEmpty)
                XCTAssertEqual(channel.id, channel.connection_id)
            }
        }
        // Also verify stdio MCP (endpoint == null) and messaging channel (connection_id) decode cleanly in HostAgentSettings.
        var augmentedSettingsObj = settingsObj
        var augmentedMCP = (settingsObj["mcp_servers"] as? [[String: Any]]) ?? []
        augmentedMCP.append([
            "server_id": "e2e-stdio-mcp",
            "name": "E2E Stdio MCP",
            "endpoint": NSNull(),
            "enabled": true,
            "tools": ["ping"]
        ])
        augmentedSettingsObj["mcp_servers"] = augmentedMCP
        var augmentedMessaging = (settingsObj["messaging"] as? [String: Any]) ?? ["worker": ["enabled": false]]
        var augmentedChannels = (augmentedMessaging["channels"] as? [[String: Any]]) ?? []
        augmentedChannels.append([
            "connection_id": "e2e-channel-conn-1",
            "kind": "telegram",
            "display_name": "E2E Channel",
            "enabled": true,
            "state": "connected"
        ])
        augmentedMessaging["channels"] = augmentedChannels
        augmentedSettingsObj["messaging"] = augmentedMessaging
        let augmentedSettingsData = try JSONSerialization.data(withJSONObject: augmentedSettingsObj)
        let augmentedSettings = try JSONDecoder().decode(WebAgentProvider.HostAgentSettings.self, from: augmentedSettingsData)
        let stdioMCP = try XCTUnwrap(augmentedSettings.mcp_servers.first(where: { $0.serverID == "e2e-stdio-mcp" }))
        XCTAssertTrue(stdioMCP.endpoint.isEmpty, "Stdio MCP server with null endpoint must decode cleanly")
        let decodedChannel = try XCTUnwrap(augmentedSettings.messaging?.channels.first(where: { $0.connection_id == "e2e-channel-conn-1" }))
        XCTAssertEqual(decodedChannel.id, "e2e-channel-conn-1")
        XCTAssertEqual(decodedChannel.kind, "telegram")

        // 5. Live Host /api/mobile/execution-backends/usage -> AppleExecutionBackendUsageQuota
        let (usageStatus, usageObj) = try await mobileJSON(path: "execution-backends/usage")
        XCTAssertEqual(usageStatus, 200, "GET /api/mobile/execution-backends/usage must succeed")
        let usageData = try JSONSerialization.data(withJSONObject: usageObj)
        struct MobileExecutionBackendsUsageEnvelope: Decodable {
            struct BackendEntry: Decodable {
                let id: String
                let usage_quota: AppleExecutionBackendUsageQuota?
            }
            let backends: [BackendEntry]
        }
        let decodedUsage = try JSONDecoder().decode(MobileExecutionBackendsUsageEnvelope.self, from: usageData)
        XCTAssertFalse(decodedUsage.backends.isEmpty, "GET /api/mobile/execution-backends/usage must return non-empty backends")
        XCTAssertTrue(
            decodedUsage.backends.contains(where: { $0.usage_quota != nil }),
            "GET /api/mobile/execution-backends/usage must decode usage_quota via AppleExecutionBackendUsageQuota"
        )

        // 6. Activity & Capabilities on live Host (/api/goals, /api/automations, /api/skills, /api/agent-rooms)
        for endpoint in [
            "goals",
            "automations",
            "skills",
            "agent-rooms"
        ] {
            let (status, payload) = try await mobileJSON(path: endpoint)
            XCTAssertEqual(status, 200, "GET /api/\(endpoint) must return 200 on live Host, got \(status): \(payload)")
            XCTAssertFalse(payload.isEmpty, "GET /api/\(endpoint) must return a non-empty JSON payload")
        }
    }

    @MainActor
    func testWebHostProfileDisconnectAndReconnectResurrectsTombstone() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("nola-ios-tombstone-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        let store = try IOSApplicationRuntime(databaseURL: dir.appendingPathComponent("nola-v2.db"))
        let hostModel = ModelInfo(
            id: "web-backend:local-host",
            name: "Mac Host",
            source: "web",
            isLocal: false,
            baseURL: "http://192.168.1.10:5001",
            apiKey: "test-token-1"
        )

        // 1. Initial connect -> revision 1; second update -> revision 2.
        try ModelSelectionManager.commitSelectedModel(hostModel, using: store)
        let first = try XCTUnwrap(store.modelProfile(id: hostModel.id))
        XCTAssertEqual(first.revision, 1)

        try ModelSelectionManager.commitSelectedModel(hostModel, using: store)
        let second = try XCTUnwrap(store.modelProfile(id: hostModel.id))
        XCTAssertEqual(second.revision, 2)

        // 2. Disconnect / delete -> soft-deleted tombstone at revision 3; get returns nil.
        XCTAssertTrue(try store.deleteModelProfile(id: hostModel.id))
        XCTAssertNil(try store.modelProfile(id: hostModel.id))

        // 3. Reconnect -> commitSelectedModel sees nil -> passes expectedRevision 0 -> must resurrect cleanly!
        let reconnectedModel = ModelInfo(
            id: "web-backend:local-host",
            name: "Mac Host",
            source: "web",
            isLocal: false,
            baseURL: "http://192.168.1.20:5001",
            apiKey: "test-token-2"
        )
        try ModelSelectionManager.commitSelectedModel(reconnectedModel, using: store)
        let resurrected = try XCTUnwrap(store.modelProfile(id: hostModel.id))
        XCTAssertEqual(resurrected.revision, 4)
        XCTAssertNil(resurrected.deletedAtMs)
        XCTAssertTrue(resurrected.enabled)
    }

    @MainActor
    func testScrollOvershootClampOfflineContinuityGateAndConcurrentStorage() async throws {
        // 1. Real UIWindow + UIScrollView + ChatScrollViewOvershootClamp:
        //    Simulate LazyVStack offscreen height reconciliation on entering a >12-message Bot conversation
        //    where initial estimated contentSize (4200pt) shrinks to actual height (1800pt) while contentOffset.y
        //    was positioned at 3400pt (which previously stranded the viewport 1600+ pt in black void).
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
        let hostVC = UIViewController()
        let scrollView = UIScrollView(frame: window.bounds)
        let contentView = UIView(frame: CGRect(x: 0, y: 0, width: 390, height: 4200))
        let clampProbe = ChatScrollViewOvershootClamp.ClampProbeView(frame: .zero)
        contentView.addSubview(clampProbe)
        scrollView.addSubview(contentView)
        hostVC.view.addSubview(scrollView)
        window.rootViewController = hostVC
        window.makeKeyAndVisible()
        window.layoutIfNeeded()
        clampProbe.attachIfNeeded()

        scrollView.contentSize = CGSize(width: 390, height: 4200)
        scrollView.setContentOffset(CGPoint(x: 0, y: 3356), animated: false)
        // Collapse contentSize to 1800pt without user dragging (mirrors LazyVStack actual height pass).
        scrollView.contentSize = CGSize(width: 390, height: 1800)
        try await Task.sleep(for: .milliseconds(60))
        let expectedMaxOffsetY = max(
            -scrollView.adjustedContentInset.top,
            scrollView.contentSize.height + scrollView.adjustedContentInset.bottom - scrollView.bounds.height
        )
        XCTAssertLessThanOrEqual(
            abs(scrollView.contentOffset.y - expectedMaxOffsetY),
            1.5,
            "Overshoot clamp must snap stranded contentOffset.y back to maxOffsetY (\(expectedMaxOffsetY)), got \(scrollView.contentOffset.y)"
        )
        window.isHidden = true

        // 2. Real closed kernel TCP port + subsequent listening socket on the exact same port:
        //    Verify that after 1 initial ECONNREFUSED (-1004 [1:61]), ALL shared continuity & bot surfaces
        //    (`AppleConversationQueue.remote.load`, `IOSRemoteBotAPI.list`, `AppleContinuityHost.conversations`)
        //    short-circuit via the unified 30s `AppleHostReadGate` with ZERO new TCP SYN attempts, and manual
        //    `retry: true` immediately breaks through.
        func makeLoopbackAddr(_ port: UInt16) -> sockaddr_in {
            var addr = sockaddr_in()
            addr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
            addr.sin_family = sa_family_t(AF_INET)
            addr.sin_port = port.bigEndian
            addr.sin_addr = in_addr(s_addr: inet_addr("127.0.0.1"))
            return addr
        }
        let reserveFD = Darwin.socket(AF_INET, SOCK_STREAM, 0)
        XCTAssertGreaterThanOrEqual(reserveFD, 0)
        var zeroAddr = makeLoopbackAddr(0)
        let bindRes = withUnsafePointer(to: &zeroAddr) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.bind(reserveFD, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) }
        }
        XCTAssertEqual(bindRes, 0)
        var boundAddr = sockaddr_in()
        var addrLen = socklen_t(MemoryLayout<sockaddr_in>.size)
        _ = withUnsafeMutablePointer(to: &boundAddr) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.getsockname(reserveFD, $0, &addrLen) }
        }
        let testPort = UInt16(bigEndian: boundAddr.sin_port)
        Darwin.close(reserveFD) // Port is now closed -> real kernel ECONNREFUSED (-1004 [1:61])

        let deadURL = try XCTUnwrap(URL(string: "http://127.0.0.1:\(testPort)"))
        let initialProbe = await WebAgentProvider.probeHostLatency(baseURL: deadURL, token: "e2e-dead-host-token")
        XCTAssertFalse(initialProbe.isReachable)

        // Bind a real non-blocking listening socket on `testPort` to detect ANY leaked TCP connection!
        let listenFD = Darwin.socket(AF_INET, SOCK_STREAM, 0)
        XCTAssertGreaterThanOrEqual(listenFD, 0)
        defer { Darwin.close(listenFD) }
        var reuse: Int32 = 1
        _ = Darwin.setsockopt(listenFD, SOL_SOCKET, SO_REUSEADDR, &reuse, socklen_t(MemoryLayout<Int32>.size))
        let flags = Darwin.fcntl(listenFD, F_GETFL, 0)
        _ = Darwin.fcntl(listenFD, F_SETFL, flags | O_NONBLOCK)
        var listenAddr = makeLoopbackAddr(testPort)
        let rebindRes = withUnsafePointer(to: &listenAddr) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.bind(listenFD, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) }
        }
        if rebindRes == 0 && Darwin.listen(listenFD, 16) == 0 {
            let endpoint = try WebAgentProvider.makeEndpoint(baseURL: deadURL, token: "e2e-dead-host-token")
            let continuityHost = try AppleContinuityHost(endpoint: endpoint, hostID: "dead-host-id", displayName: "Dead Mac")

            do {
                _ = try await AppleConversationQueue.remote(endpoint).load(UUID().uuidString)
                XCTFail("AppleConversationQueue.remote.load bypassed AppleHostReadGate")
            } catch {
                XCTAssertEqual(IOSHostReadGate.offlineCode(error), .cannotConnectToHost)
            }
            do {
                _ = try await IOSHostReadGate.read(from: deadURL, retry: false) {
                    try await IOSRemoteBotAPI.list(endpoint)
                }
                XCTFail("IOSRemoteBotAPI.list bypassed AppleHostReadGate")
            } catch {
                XCTAssertEqual(IOSHostReadGate.offlineCode(error), .cannotConnectToHost)
            }
            do {
                _ = try await IOSHostReadGate.read(from: deadURL, retry: false) {
                    try await continuityHost.conversations()
                }
                XCTFail("Continuity directory load bypassed AppleHostReadGate")
            } catch {
                XCTAssertEqual(IOSHostReadGate.offlineCode(error), .cannotConnectToHost)
            }

            let leakedFD = Darwin.accept(listenFD, nil, nil)
            if leakedFD >= 0 { Darwin.close(leakedFD) }
            XCTAssertLessThan(leakedFD, 0, "Zero physical TCP connections may hit an origin during its 30s offline circuit-breaker window")

            // Manual `retry: true` must immediately break through and connect to `listenFD`!
            let retryTask = Task {
                try? await IOSHostReadGate.read(from: deadURL, retry: true) {
                    var req = URLRequest(url: deadURL.appendingPathComponent("api/health"))
                    req.timeoutInterval = 1.0
                    _ = try await URLSession.shared.data(for: req)
                }
            }
            var acceptedRetryFD: Int32 = -1
            for _ in 0..<40 {
                acceptedRetryFD = Darwin.accept(listenFD, nil, nil)
                if acceptedRetryFD >= 0 {
                    Darwin.close(acceptedRetryFD)
                    break
                }
                try await Task.sleep(for: .milliseconds(25))
            }
            retryTask.cancel()
            XCTAssertGreaterThanOrEqual(acceptedRetryFD, 0, "Manual retry: true must immediately initiate a fresh TCP probe")
        }

        // 3. Swift Concurrency cooperative pool execution of lock-backed local stores (zero unsafeForcedSync):
        let tempDir = FileManager.default.temporaryDirectory.appendingPathComponent("nola-concurrency-lock-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }
        let draftRepo = FileConversationDraftRepository(root: tempDir.appendingPathComponent("drafts", isDirectory: true))
        let unified = try FileBasedUnifiedStorage(storageFileName: "e2e_unified_\(UUID().uuidString).json")
        try await withThrowingTaskGroup(of: Void.self) { group in
            for idx in 0..<8 {
                group.addTask {
                    _ = try await Task.detached(priority: .utility) {
                        let owner = try draftRepo.pendingOwner()
                        _ = try draftRepo.load(.unsent(owner))
                        let ev = ProcessedEvent(
                            id: "ev-\(idx)",
                            source: .reminder,
                            sourceType: .manual,
                            sourceId: "src-\(idx)",
                            title: "Concurrent \(idx)",
                            date: nil,
                            start: nil,
                            due: nil,
                            priority: Double(idx),
                            tags: nil,
                            dedupeKey: "dedupe-\(idx)",
                            provenance: nil,
                            metadata: [:],
                            notes: nil,
                            hash: idx
                        )
                        try unified.saveProcessedEvent(ev)
                        return try unified.fetchProcessedEvents(limit: 4).count
                    }.value
                }
            }
            try await group.waitForAll()
        }
        XCTAssertEqual(try unified.fetchProcessedEvents(limit: nil).count, 8)
    }

    @MainActor
    func testPostStreamCompletionPreservesUITextViewsAndMaintains120HzScrollBudget() async throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("nola-post-stream-smooth-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        let runtime = try IOSApplicationRuntime(databaseURL: dir.appendingPathComponent("stream-settle.db"))
        let container = ServiceContainer(applicationRuntime: runtime)
        let convID = UUID()
        let msgID = UUID()
        let canonicalMsgID = "run-120hz:assistant"
        let fullMarkdown = """
        ### 流式输出结束平滑度审计报告

        在流式回复从实时 `fallbackText` 提交到持久化 `canonicalParts` 的瞬间，所有已挂载的段落、列表、代码块和表格应当原位封口（In-Place Seal），**严禁销毁并重建任何 `UITextView` 实例**：

        1. 第一段长文本用于验证多行混排、**加粗强调**、`inline_code` 与中文标点折行在结束帧保持零重排与 `O(1)` 尺寸缓存命中。
        2. 第二段继续扩展散文内容，模拟手机端一屏半以上的真实长回复，在手指立刻上下滑动时维持 120Hz（`< 8.33ms`）帧预算。

        ```swift
        func verifyZeroTeardown(before: Set<ObjectIdentifier>, after: Set<ObjectIdentifier>) -> Bool {
            return !before.isEmpty && before == after
        }
        ```

        | 阶段 | 期望视图重建数 | 期望尺寸缓存 |
        | :--- | :---: | ---: |
        | 流式收尾切换帧 | 0 | 100% 命中 |
        | 收尾后连续滑动 | 0 | < 4.0 ms |

        最后一段收尾文本：流式阶段曾处于 `.appendOnly` 的尾段在切换为 `.settling` 后，必须立刻恢复 `isSelectable = true` 并写入 `SelectableMessageTextCache`！
        """

        @MainActor final class BubbleStateModel: ObservableObject {
            @Published var message: ChatMessage
            @Published var isStreaming: Bool
            init(message: ChatMessage, isStreaming: Bool) {
                self.message = message
                self.isStreaming = isStreaming
            }
        }

        struct HostedBubbleHarness: View {
            @ObservedObject var state: BubbleStateModel
            let convID: UUID
            var body: some View {
                ScrollView {
                    ChatBubble(
                        conversationID: convID,
                        message: state.message,
                        isLatestAssistant: true,
                        isStreaming: state.isStreaming,
                        ownerIsRunning: state.isStreaming
                    )
                    .padding(.horizontal, 16)
                }
            }
        }

        func collectTextViews(in root: UIView) -> [UITextView] {
            var result: [UITextView] = []
            if let tv = root as? UITextView { result.append(tv) }
            for sub in root.subviews { result.append(contentsOf: collectTextViews(in: sub)) }
            return result
        }

        let liveDraft = ChatMessage(
            id: msgID,
            role: .assistant,
            content: fullMarkdown,
            includeInContext: true,
            canonicalParts: [],
            metadata: ["nola.canonicalMessageID": canonicalMsgID]
        )
        let model = BubbleStateModel(message: liveDraft, isStreaming: true)
        let hosting = UIHostingController(rootView: HostedBubbleHarness(state: model, convID: convID).environmentObject(container))
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
        window.rootViewController = hosting
        window.makeKeyAndVisible()
        hosting.view.frame = window.bounds
        hosting.view.setNeedsLayout()
        hosting.view.layoutIfNeeded()
        // Allow AppleMarkdownPresentationScheduler to drain initial live snapshot
        for _ in 0..<8 {
            try await Task.sleep(for: .milliseconds(35))
            model.message = ChatMessage(
                id: msgID,
                role: .assistant,
                content: fullMarkdown,
                includeInContext: true,
                canonicalParts: [],
                metadata: ["nola.canonicalMessageID": canonicalMsgID]
            )
            hosting.view.layoutIfNeeded()
        }

        let liveTextViews = collectTextViews(in: window)
        XCTAssertGreaterThanOrEqual(liveTextViews.count, 4, "Expected multiple mounted UITextViews across prose, list, code, and table")
        let liveIDs = Set(liveTextViews.map(ObjectIdentifier.init))

        // Transition from live streaming `fallbackText` -> committed `canonicalParts` (`isStreaming = false`),
        // mirroring the exact end-of-stream commit!
        let committedPart = IOSConversationProjectionV1.Part.text(
            .init(partID: "\(canonicalMsgID):text", revision: 1, markdown: fullMarkdown, isFinal: true, review: nil)
        )
        let transitionStart = ContinuousClock.now
        model.isStreaming = false
        model.message = ChatMessage(
            id: msgID,
            role: .assistant,
            content: fullMarkdown,
            includeInContext: true,
            canonicalParts: [committedPart],
            metadata: [
                "nola.canonicalMessageID": canonicalMsgID,
                ChatConversationSurfaceMeta.stateKey: IOSConversationProjectionV1.MessageState.completed.rawValue
            ]
        )
        hosting.view.setNeedsLayout()
        hosting.view.layoutIfNeeded()
        try await Task.sleep(for: .milliseconds(20))
        hosting.view.layoutIfNeeded()
        let transitionMs = Double(transitionStart.duration(to: .now).components.attoseconds) / 1e15

        let settledTextViews = collectTextViews(in: window)
        let settledIDs = Set(settledTextViews.map(ObjectIdentifier.init))
        XCTAssertEqual(
            liveIDs,
            settledIDs,
            "Zero UITextView instances may be torn down or recreated when streaming commits into canonicalParts"
        )
        XCTAssertTrue(
            settledTextViews.allSatisfy(\.isSelectable),
            "Every settled UITextView (including the former streaming tail block) must restore isSelectable == true"
        )

        // Immediately simulate 30 post-stream scroll frames and verify 120Hz (< 8.33ms, target p95 < 4.0ms) layout budget!
        let scrollView = try XCTUnwrap(window.subviews.first.flatMap { root -> UIScrollView? in
            @MainActor func findScroll(_ v: UIView) -> UIScrollView? {
                if let sv = v as? UIScrollView, !(sv is UITextView) { return sv }
                for s in v.subviews { if let found = findScroll(s) { return found } }
                return nil
            }
            return findScroll(root)
        })
        let maxOffset = max(0, scrollView.contentSize.height - scrollView.bounds.height)
        var frameDurationsMs: [Double] = []
        for frame in 0..<30 {
            let progress = CGFloat(frame) / 29.0
            let y = maxOffset * (1.0 - progress)
            let t0 = ContinuousClock.now
            scrollView.setContentOffset(CGPoint(x: 0, y: y), animated: false)
            hosting.view.setNeedsLayout()
            hosting.view.layoutIfNeeded()
            let dt = t0.duration(to: .now)
            let ms = Double(dt.components.seconds) * 1000.0 + Double(dt.components.attoseconds) / 1e15
            frameDurationsMs.append(ms)
        }
        let sortedMs = frameDurationsMs.sorted()
        let p95Ms = sortedMs[min(sortedMs.count - 1, Int(Double(sortedMs.count) * 0.95))]
        print("NOLA_POST_STREAM_SCROLL textViews=\(settledTextViews.count) transitionMs=\(String(format: "%.2f", transitionMs)) p95ScrollLayoutMs=\(String(format: "%.3f", p95Ms))")
        XCTAssertLessThan(p95Ms, 6.0, "Post-stream scroll layout p95 must stay well inside 120Hz budget, got \(p95Ms)ms")
        window.isHidden = true

        // Verify 40-turn hydrated journal preservation prevents 40x redundant cursor re-hydration after turn end:
        var existingMessages: [ChatMessage] = []
        var refreshedWindowMessages: [ChatMessage] = []
        var windowHeads: [IOSAssistantJournalCursor] = []
        for i in 0..<40 {
            let id = UUID()
            let cID = "run-\(i):assistant"
            let identity = IOSAssistantJournalIdentity(
                source_store_epoch: "epoch-1",
                conversation_id: convID.uuidString,
                run_id: "run-\(i)",
                assistant_message_id: cID
            )
            let oldSeq = String(10 + i)
            let newSeq = i == 39 ? String(11 + i) : oldSeq
            let appliedCursor = IOSAssistantJournalCursor(
                identity: identity,
                sequence: oldSeq,
                record_digest: String(repeating: "a", count: 64)
            )
            let headCursor = IOSAssistantJournalCursor(
                identity: identity,
                sequence: newSeq,
                record_digest: String(repeating: i == 39 ? "b" : "a", count: 64)
            )
            existingMessages.append(ChatMessage(
                id: id, role: .assistant, content: "Hydrated \(i)", includeInContext: true,
                canonicalParts: [committedPart], canonicalJournalCursor: appliedCursor,
                metadata: ["nola.canonicalMessageID": cID]
            ))
            // Raw window projection lacks `canonicalJournalCursor`:
            refreshedWindowMessages.append(ChatMessage(
                id: id, role: .assistant, content: "Summary \(i)", includeInContext: true,
                canonicalParts: [], canonicalJournalCursor: nil,
                metadata: ["nola.canonicalMessageID": cID]
            ))
            windowHeads.append(headCursor)
        }
        let preserved = ChatMessageDraftReducer.preservingHydratedJournals(in: refreshedWindowMessages, existing: existingMessages)
        XCTAssertEqual(preserved.compactMap(\.canonicalJournalCursor).count, 40, "All 40 hydrated journal cursors must survive projection window refresh")
        let unapplied = ChatMessageDraftReducer.unappliedJournalHeads(windowHeads, in: preserved)
        XCTAssertEqual(unapplied.count, 1, "Only the 1 newly advanced cursor (not all 40 historical cursors) may be queued for journal read")
        XCTAssertEqual(unapplied.first?.identity.assistant_message_id, "run-39:assistant")
    }

    @MainActor
    func testUnifiedChatViewHandoffLightAndDark() async throws {
        guard let cfg = loadBootstrapEnv(), let base = URL(string: cfg.host_url), base.host == "127.0.0.1" else {
            throw XCTSkip("Requires the isolated mobile E2E Host")
        }
        let fixture = URL(filePath: cfg.fixture_dir)
        let hostID = try String(contentsOf: fixture.appendingPathComponent("task-host.txt"), encoding: .utf8)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let preferredOwner = try String(contentsOf: fixture.appendingPathComponent("task-owner.txt"), encoding: .utf8)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let endpoint = try WebAgentProvider.makeEndpoint(baseURL: base, token: cfg.token, registerPairedTailcat: false)
        let hostName = "Studio Mac"
        let host = try AppleContinuityHost(endpoint: endpoint, hostID: hostID, displayName: hostName)
        let page = try await host.conversationPage(offset: 0)
        let row = try XCTUnwrap(
            page.rows.first(where: { $0.id == preferredOwner })
                ?? page.rows.first(where: { $0.handoff?.active != true && UUID(uuidString: $0.id) != nil })
                ?? page.rows.first,
            "Expected a valid host conversation on isolated E2E Host"
        )
        let target = IOSHostHandoffTarget(host: host, hostName: hostName, storeEpoch: page.storeEpoch, row: row)

        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let runtime = try IOSApplicationRuntime(databaseURL: dir.appendingPathComponent("handoff-isolated.db"))
        let container = ServiceContainer(applicationRuntime: runtime)
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
            .first { $0.activationState == .foregroundActive })

        func handoffActive() async throws -> Bool {
            let statusClient = try AppleHostConversationClient(host: host, owner: row.id, storeEpoch: page.storeEpoch)
            return try await statusClient.status().active
        }

        // Verify the test row ID is valid for AppleHostConversationClient before mounting.
        let initiallyActive = try await handoffActive()
        XCTAssertFalse(initiallyActive, "Selected host conversation \(row.id) should start without an active lease")

        for scheme in [ColorScheme.light, .dark] {
            let window = UIWindow(windowScene: scene)
            window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
            let root = NavigationStack {
                ChatView(handoffTarget: target, autoAcquire: true) {}
                    .environment(\.chatReadingPositions, ChatReadingPositions())
            }
            .environmentObject(container)
            .environment(\.scenePhase, .active)
            .environment(\.locale, Locale(identifier: "zh-Hans"))
            .environment(\.colorScheme, scheme)
            let controller = UIHostingController(rootView: root)
            window.rootViewController = controller
            window.isHidden = false

            let deadline = ContinuousClock.now.advanced(by: .seconds(12))
            var acquired = false
            while ContinuousClock.now < deadline {
                if try await handoffActive() {
                    acquired = true
                    break
                }
                try await Task.sleep(for: .milliseconds(150))
            }
            if !acquired {
                let failImg = UIGraphicsImageRenderer(bounds: window.bounds).image { _ in
                    window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
                }
                let failWords = (try? await Self.displayedText(XCTUnwrap(failImg.cgImage))) ?? ""
                XCTFail("Unified ChatView(handoffTarget:) failed to acquire lease for row=\(row.id) (\(scheme)); visible=\(failWords.prefix(300))")
            }

            var rendered = false
            var words = ""
            var image = UIImage()
            let renderDeadline = ContinuousClock.now.advanced(by: .seconds(8))
            while ContinuousClock.now < renderDeadline {
                try await Task.sleep(for: .milliseconds(200))
                image = UIGraphicsImageRenderer(bounds: window.bounds).image { _ in
                    window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
                }
                words = try await Self.displayedText(XCTUnwrap(image.cgImage))
                if words.contains("studiomac") {
                    rendered = true
                    break
                }
            }
            XCTAssertTrue(rendered, "Unified ChatView handoff topbar/composer must render host name (\(scheme)): \(words.prefix(300))")
            let shot = XCTAttachment(image: image)
            shot.name = "handoff-unified-\(scheme)"
            shot.lifetime = .keepAlways
            add(shot)
            if let out = ProcessInfo.processInfo.environment["NOLA_MOBILE_VISUAL_AUDIT_DIR"] {
                try XCTUnwrap(image.pngData()).write(
                    to: URL(filePath: out).appendingPathComponent("ios_handoff-unified_\(scheme).png"),
                    options: .atomic
                )
            }

            // Security invariant: host-owned conversation must never materialize in local ConversationStore.
            let localRows = try IOSWorkspaceReadFacts.conversationDirectory(runtime: runtime)
            XCTAssertTrue(localRows.isEmpty, "Handed-off host conversation must never be written into local ConversationStore")

            // Dismantle view so onDisappear releases the lease cleanly before the next iteration.
            window.rootViewController = UIViewController()
            window.isHidden = true
            let releaseDeadline = ContinuousClock.now.advanced(by: .seconds(8))
            var released = false
            while ContinuousClock.now < releaseDeadline {
                if !(try await handoffActive()) {
                    released = true
                    break
                }
                try await Task.sleep(for: .milliseconds(150))
            }
            XCTAssertTrue(released, "Dismantling unified ChatView(handoffTarget:) must release host handoff lease (\(scheme))")
        }
    }
}
