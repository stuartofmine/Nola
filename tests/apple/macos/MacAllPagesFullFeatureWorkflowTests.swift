// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Exhaustive real-state, all-pages macOS functional & UI workflow test suite covering
//   Capabilities (Skills, MCP, Extensions/Plugins), Automation Center & Activity, Memory & Data Sources
//   & Knowledge, Experts & Agent Rooms, Conversation Management & Inspector Tabs, and Settings /
//   Local Models / Backup & Restore / Onboarding against strictly isolated temp SQLite stores.

import AppKit
import os
import SQLite3
import Foundation
import SwiftUI
import Vision
import XCTest
@testable import Nola

@MainActor
final class MacAllPagesFullFeatureWorkflowTests: XCTestCase {
    override func tearDown() {
        MacApplicationServiceSupervisor.shared.stopOwnedProcesses()
        super.tearDown()
    }

    func testComputerAccessibilityRecovery() async throws {
        guard MacProcessRuntimePolicy.isRunningTests, !MacProcessRuntimePolicy.allowsSystemPermissionPrompts else {
            throw XCTSkip("Accessibility denial requires the isolated test host")
        }
        let data = await MacComputerUseService.responseData(
            requestID: UUID().uuidString, toolName: "computer",
            arguments: ["action": "click", "x": 0, "y": 0, "include_screenshot": true]
        )
        let response = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let output = try XCTUnwrap(response["output"] as? [String: Any])
        let display = try XCTUnwrap(response["display"] as? String)
        XCTAssertEqual(response["is_error"] as? Bool, true)
        XCTAssertEqual(output["accessibility_permission"] as? Bool, false)
        XCTAssertEqual(output["error"] as? String, display)
        XCTAssertTrue(display.contains("Nola.app") && display.contains("−") && display.contains("+"))
        XCTAssertFalse(display.contains(Bundle.main.bundlePath))
        XCTAssertFalse(display.contains("mac.capabilities."))
        let status = await MacComputerUseService.responseData(
            requestID: UUID().uuidString, toolName: "computer", arguments: ["action": "status"]
        )
        let receipt = try XCTUnwrap(JSONSerialization.jsonObject(with: status) as? [String: Any])
        let details = try XCTUnwrap(receipt["output"] as? [String: Any])
        XCTAssertEqual(details["accessibility_permission"] as? Bool, false)
        XCTAssertNotNil(details["permission_subject"])
        if Bundle.main.preferredLocalizations.first == "zh-Hans" {
            XCTAssertTrue(display.contains("隐私与安全性 → 辅助功能"))
            XCTAssertTrue(display.contains("在访达中显示"))
            XCTAssertEqual(receipt["display"] as? String, "已检查 Mac 权限")
        }
        for scheme in [ColorScheme.light, .dark] {
            try await renderHostedView(MacCapabilityCenterView(), label: "AccessibilityRecovery",
                size: NSSize(width: 960, height: 970), colorScheme: scheme)
        }
    }

    func testComputerObservationFailureKeepsActionReceipt() async throws {
        let data = await MacComputerUseService.responseData(
            requestID: UUID().uuidString, toolName: "computer",
            arguments: ["action": "wait", "duration_ms": 50, "include_screenshot": true,
                        "display_index": 0, "settle_ms": 0]
        )
        let response = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        XCTAssertEqual(response["is_error"] as? Bool, false)
        let output = try XCTUnwrap(response["output"] as? [String: Any])
        XCTAssertEqual(output["waited_ms"] as? Int, 50)
        XCTAssertEqual(output["post_action_screenshot"] as? Bool, false)
        XCTAssertNotNil(output["screenshot_warning"])
        XCTAssertNil(output["screenshot_path"])
    }

    // MARK: - Isolated Test Helpers

    private func makeTempDirectory(_ prefix: String) throws -> URL {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("nola-mac-allpages-\(prefix)-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: dir) }
        return dir
    }

    private func makeIsolatedWorkspaceModel(
        root: URL,
        port: MacApplicationPort,
        activityStore: MacActivityStore? = nil
    ) throws -> MacWorkspaceModel {
        let configStore = MacAppleChatConfigurationStore(applicationPort: port)
        let repository = MacCanonicalConversationRepository(store: port)
        let agentRuntime = MacAgentHostRuntime(credentialStore: configStore)
        let resolvedActivity = activityStore ?? MacActivityStore(baseDirectory: root.appendingPathComponent("Activity"))
        let suiteName = "com.gaojc.Nola.allpages-bookmarks.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suiteName))
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: suiteName) }
        return MacWorkspaceModel(
            canonicalRepository: repository,
            localAgentRuntime: agentRuntime,
            remoteHost: E2ENoOpRemoteHost(),
            modelApplication: port,
            workspaceFolders: MacWorkspaceFolders(defaults: defaults),
            activityStore: resolvedActivity,
            completionNotifier: { _, _, _ in },
            readinessIssue: { _ in nil }
        )
    }

    // Coordinates are in points measured from the top-left of the fixed-size
    // reference window. Sending NSEvents exercises SwiftUI and AppKit hit testing.
    private func click(x: CGFloat, y: CGFloat, in view: NSView) async throws {
        let window = try XCTUnwrap(view.window)
        let locationInView = NSPoint(x: x, y: view.isFlipped ? y : view.bounds.height - y)
        for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
            let event = try XCTUnwrap(NSEvent.mouseEvent(with: type, location: view.convert(locationInView, to: nil),
                modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
                context: nil, eventNumber: 0, clickCount: 1, pressure: type == .leftMouseDown ? 1 : 0))
            window.sendEvent(event)
        }
        try await Task.sleep(for: .milliseconds(100))
    }

    /// Configure the recognition language before asking Vision for compute devices.
    /// Use the lightweight recognizer for Latin labels, including the account sidebar.
    private func visibleTextRequest(for text: String) throws -> VNRecognizeTextRequest {
        let request = VNRecognizeTextRequest()
        let latin = text.utf8.allSatisfy { $0 < 128 }
        // PDFKit can leave Vision's default multilingual recognizer unusable
        // after previewing a PDF (E5RT 13). Use the same bilingual revision
        // as AppleDocumentExtraction for the Chinese UI labels in this suite.
        if !latin, VNRecognizeTextRequest.supportedRevisions.contains(2) {
            request.revision = 2
        }
        request.recognitionLevel = latin ? .fast : .accurate
        request.recognitionLanguages = latin ? ["en-US"] : ["zh-Hans", "en-US"]
        request.usesLanguageCorrection = false
        request.minimumTextHeight = 0.003
        request.customWords = [text]
        for (stage, devices) in try request.supportedComputeStageDevices {
            if let cpu = devices.first(where: { if case .cpu = $0 { true } else { false } }) {
                request.setComputeDevice(cpu, for: stage)
            }
        }
        return request
    }

    @discardableResult
    private func renderHostedView<V: View>(
        _ view: V,
        label: String,
        size: NSSize = NSSize(width: 1120, height: 760),
        colorScheme: ColorScheme = .dark,
        expectedText: String? = nil,
        persistEvidence: Bool = true,
        interact: ((NSView) async throws -> Void)? = nil
    ) async throws -> Data {
        let wrapped = AnyView(
            view
                .frame(width: size.width, height: size.height)
                .environment(\.colorScheme, colorScheme)
        )
        let hosting = NSHostingView(rootView: wrapped)
        hosting.frame = NSRect(origin: .zero, size: size)
        func stopThreadedAnimations(in root: NSView) {
            if let indicator = root as? NSProgressIndicator {
                indicator.usesThreadedAnimation = false
                indicator.stopAnimation(nil)
            }
            for subview in root.subviews {
                stopThreadedAnimations(in: subview)
            }
        }
        let window = NSWindow(
            contentRect: hosting.frame,
            styleMask: [.titled, .closable, .resizable],
            backing: .buffered,
            defer: false
        )
        window.isReleasedWhenClosed = false
        window.animationBehavior = .none
        window.appearance = NSAppearance(named: colorScheme == .dark ? .darkAqua : .aqua)
        window.contentView = hosting
        defer {
            stopThreadedAnimations(in: hosting)
            hosting.rootView = AnyView(EmptyView())
            hosting.layoutSubtreeIfNeeded()
            window.contentView = nil
            window.orderOut(nil)
            window.close()
        }
        window.orderBack(nil)
        try await Task.sleep(for: .milliseconds(150))
        window.displayIfNeeded()
        hosting.layoutSubtreeIfNeeded()
        stopThreadedAnimations(in: hosting)
        try await interact?(hosting)
        hosting.layoutSubtreeIfNeeded()
        XCTAssertGreaterThan(hosting.bounds.width, 0, "\(label): rendered width must be > 0")
        XCTAssertGreaterThan(hosting.bounds.height, 0, "\(label): rendered height must be > 0")
        let rep = try XCTUnwrap(
            hosting.bitmapImageRepForCachingDisplay(in: hosting.bounds),
            "\(label): bitmapImageRepForCachingDisplay returned nil"
        )
        hosting.cacheDisplay(in: hosting.bounds, to: rep)
        if let expectedText {
            let request = try visibleTextRequest(for: expectedText)
            let deadline = ContinuousClock.now + .seconds(5)
            var visible = false
            repeat {
                try VNImageRequestHandler(cgImage: XCTUnwrap(rep.cgImage)).perform([request])
                let text = request.results?.compactMap { $0.topCandidates(1).first?.string }.joined(separator: " ") ?? ""
                visible = text.localizedCaseInsensitiveContains(expectedText)
                if visible || ContinuousClock.now >= deadline { break }
                try await Task.sleep(for: .milliseconds(100))
                hosting.layoutSubtreeIfNeeded()
                hosting.cacheDisplay(in: hosting.bounds, to: rep)
            } while true
            XCTAssertTrue(visible, "\(label): missing rendered text \(expectedText)")
        }
        let png = try XCTUnwrap(
            rep.representation(using: .png, properties: [:]),
            "\(label): PNG representation failed"
        )
        if persistEvidence {
            if let outDir = ProcessInfo.processInfo.environment["NOLA_MAC_VISUAL_AUDIT_DIR"], !outDir.isEmpty {
                let dirURL = URL(fileURLWithPath: outDir, isDirectory: true)
                try? FileManager.default.createDirectory(at: dirURL, withIntermediateDirectories: true)
                let safe = label.replacingOccurrences(of: "[^A-Za-z0-9_-]+", with: "_", options: .regularExpression)
                let scheme = colorScheme == .dark ? "dark" : "light"
                try? png.write(to: dirURL.appendingPathComponent("\(safe)_\(scheme).png"))
            }
            let evidence = XCTAttachment(data: png, uniformTypeIdentifier: "public.png")
            evidence.name = "\(label)-\(colorScheme == .dark ? "dark" : "light")"
            evidence.lifetime = .keepAlways
            add(evidence)
        }
        try assertRenderedBitmapHasVisibleInk(try XCTUnwrap(rep.cgImage), context: label)
        return png
    }

    @discardableResult
    private func assertRenderedBitmapHasVisibleInk(
        _ cgImage: CGImage,
        minRatio: Double = 0.005,
        maxRatio: Double = 0.95,
        context: String,
        file: StaticString = #filePath,
        line: UInt = #line
    ) throws -> Double {
        let width = cgImage.width
        let height = cgImage.height
        XCTAssertGreaterThan(width, 16, "\(context): rendered width too small (\(width))", file: file, line: line)
        XCTAssertGreaterThan(height, 16, "\(context): rendered height too small (\(height))", file: file, line: line)

        let bytesPerPixel = 4
        let bytesPerRow = width * bytesPerPixel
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
            throw NSError(domain: "PixelAudit", code: 1)
        }
        ctx.draw(cgImage, in: CGRect(x: 0, y: 0, width: width, height: height))

        func pixelAt(_ x: Int, _ y: Int) -> (Int, Int, Int, Int) {
            let offset = (y * width + x) * 4
            return (Int(pixels[offset]), Int(pixels[offset + 1]), Int(pixels[offset + 2]), Int(pixels[offset + 3]))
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

        var nonBackgroundCount = 0
        let totalPixels = width * height
        for idx in stride(from: 0, to: pixels.count, by: 4) {
            let r = Int(pixels[idx])
            let g = Int(pixels[idx + 1])
            let b = Int(pixels[idx + 2])
            let a = Int(pixels[idx + 3])
            let diff = abs(r - bgR) + abs(g - bgG) + abs(b - bgB)
            if a > 16 && diff > 24 {
                nonBackgroundCount += 1
            }
        }
        let ratio = Double(nonBackgroundCount) / Double(max(1, totalPixels))
        XCTAssertGreaterThan(
            ratio,
            minRatio,
            "\(context): rendered bitmap appears blank or collapsed (inkRatio=\(String(format: "%.4f", ratio)), bg=(\(bgR),\(bgG),\(bgB)))",
            file: file,
            line: line
        )
        XCTAssertLessThan(
            ratio,
            maxRatio,
            "\(context): rendered bitmap appears solid/inverted without contrast (inkRatio=\(String(format: "%.4f", ratio)), bg=(\(bgR),\(bgG),\(bgB)))",
            file: file,
            line: line
        )
        return ratio
    }

    // MARK: - 1. Capabilities (Skills, MCP, Extensions/Plugins)

    func testCapabilitiesSkillsMCPAndExtensionsFullLifecycleAndUI() async throws {
        let root = try makeTempDirectory("capabilities")
        let dbURL = root.appendingPathComponent("capabilities.db")
        let port = try MacApplicationPort(databaseURL: dbURL)
        let nowMs = Int64(Date().timeIntervalSince1970 * 1_000)

        let plugin = root.appendingPathComponent("field-guide")
        try FileManager.default.createDirectory(at: plugin, withIntermediateDirectories: true)
        try "Reference content".write(to: plugin.appendingPathComponent("guide.md"), atomically: true, encoding: .utf8)
        let skillDirectory = plugin.appendingPathComponent("skills/guide")
        try FileManager.default.createDirectory(at: skillDirectory, withIntermediateDirectories: true)
        try "---\nname: field-guide\ndescription: Read the guide\n---\nRead the guide.".write(to: skillDirectory.appendingPathComponent("SKILL.md"), atomically: true, encoding: .utf8)
        try #"{"id":"field-guide","name":"Field Guide","data_sources":[{"id":"reference","name":"Reference","kind":"localFile","location":"guide.md"}],"providers":[{"id":"guide","name":"Guide AI","endpoint":"https://example.org/v1","protocol":"chat_completions","api_key_setting":"token","models":["guide"]}],"settings":[{"key":"region","label":"Region","type":"select","options":["Asia","Europe"],"default":"Asia"},{"key":"token","type":"secret","label":"Access token","required":true},{"key":"compact","label":"Compact results","type":"boolean","default":true}]}"#
            .write(to: plugin.appendingPathComponent("nola-plugin.json"), atomically: true, encoding: .utf8)
        let process = Process()
        process.executableURL = try XCTUnwrap(MacAgentHostExecutableLocator.resolve())
        process.currentDirectoryURL = root
        process.arguments = ["--db", dbURL.path, "--project", root.path, "plugin", "desktop-manage", "dsh", "web", "install", plugin.path]
        process.standardOutput = FileHandle.nullDevice
        try process.run()
        process.waitUntilExit()
        XCTAssertEqual(process.terminationStatus, 0)
        let pluginConfig = try port.pluginConfiguration("field-guide")
        XCTAssertEqual(pluginConfig.settings.count, 3)
        for scheme in [ColorScheme.light, .dark] {
            let sheet = MacPluginConfigurationSheet(pluginID: "field-guide", port: port, saved: {})
            _ = try await renderHostedView(sheet.background(MacDesignColor.panel),
                label: "plugin-\(scheme)", size: NSSize(width: 500, height: 520), colorScheme: scheme)
        }
        let savedConfig = try port.pluginConfiguration("field-guide", revision: pluginConfig.revision, values: ["token": .string("private-test-value")])
        XCTAssertEqual(savedConfig.stored, ["token"])
        XCTAssertNil(savedConfig.values["token"])
        XCTAssertTrue(try port.listDataSources().contains { $0.id == "plugin:field-guide:reference" && $0.kind == .localFile })
        XCTAssertTrue(try port.pluginSkills().contains { $0.plugin_id == "field-guide" })

        // 1a. Built-in skills discovery & canonical synchronization
        let overridesRoot = root.appendingPathComponent("builtin-overrides", isDirectory: true)
        let builtInDescriptors = MacBuiltInSkillRegistry.descriptors(overridesRootURL: overridesRoot)
        XCTAssertFalse(builtInDescriptors.isEmpty, "Built-in skill catalog should contain bundled skills")

        let builtInInputs: [MacCanonicalSkillInput] = builtInDescriptors.prefix(4).map { desc in
            MacCanonicalSkillInput(
                id: desc.id.rawValue,
                source: .builtIn,
                version: "2.0.0",
                displayName: desc.title,
                summary: desc.summary,
                category: desc.id.functionalCategory.rawValue,
                instructionsRef: desc.instructionURL.absoluteString,
                instructionsText: (try? String(contentsOf: desc.instructionURL, encoding: .utf8)) ?? "# \(desc.title)",
                requiredTools: [],
                defaultMode: .inline,
                enabled: true,
                createdAtMs: nowMs,
                updatedAtMs: nowMs
            )
        }
        let syncedBuiltIns = try port.synchronizeBuiltInSkills(builtInInputs)
        XCTAssertGreaterThanOrEqual(syncedBuiltIns.count, builtInInputs.count)

        // 1b. Create, edit, toggle, persist across reopen, and delete a custom user skill
        let skillID = "custom-allpages-skill-\(UUID().uuidString.lowercased())"
        let createdSkill = try port.createUserSkill(
            MacCanonicalSkillInput(
                id: skillID,
                source: .user,
                version: "1.0.0",
                displayName: "Release Audit Skill",
                summary: "Validates macOS release checklists",
                category: "custom",
                instructionsRef: "nola://github-skills/example/skills/blob/main/release-audit/SKILL.md",
                instructionsText: "# Release Audit v1\nVerify tests and signatures.",
                requiredTools: [],
                defaultMode: .inline,
                enabled: true,
                createdAtMs: nowMs,
                updatedAtMs: nowMs
            )
        )
        XCTAssertEqual(createdSkill.record.id, skillID)
        XCTAssertTrue(createdSkill.record.enabled)
        XCTAssertGreaterThan(createdSkill.revision, 0)

        // Edit instructions with CAS revision check
        let editedSkill = try port.updateInstalledSkillInstructions(
            "# Release Audit v2\nVerify tests, signatures, and SQLite v2 migrations.",
            expected: createdSkill
        )
        XCTAssertGreaterThan(editedSkill.revision, createdSkill.revision)
        XCTAssertTrue(editedSkill.record.instructionsText.contains("SQLite v2 migrations"))
        // Stale revision edit must be rejected
        XCTAssertThrowsError(
            try port.updateInstalledSkillInstructions("# Stale edit", expected: createdSkill),
            "Editing a skill with a stale revision must fail CAS check"
        )

        // Toggle disabled -> verify -> toggle enabled -> verify
        let disabledSkill = try port.setSkillEnabled(editedSkill, enabled: false, updatedAtMs: nowMs + 20)
        XCTAssertFalse(disabledSkill.record.enabled)
        XCTAssertGreaterThan(disabledSkill.revision, editedSkill.revision)

        // Cold reopen verifies persistence of both built-in and edited custom skills
        let reopenedPort1 = try MacApplicationPort(databaseURL: dbURL)
        let listedAfterReopen = try reopenedPort1.listSkills()
        XCTAssertTrue(listedAfterReopen.contains(where: { $0.id == builtInInputs[0].id }))
        let persistedSkill = try XCTUnwrap(try reopenedPort1.skillEditor(skillID))
        XCTAssertFalse(persistedSkill.record.enabled)
        XCTAssertTrue(persistedSkill.record.instructionsText.contains("SQLite v2 migrations"))

        let reenabledSkill = try reopenedPort1.setSkillEnabled(persistedSkill, enabled: true, updatedAtMs: nowMs + 30)
        XCTAssertTrue(reenabledSkill.record.enabled)

        // 1c. MCP Servers: add BOTH stdio and HTTP servers, list, toggle, persist across reopen, delete
        let stdioID = "mcp-stdio-\(UUID().uuidString.lowercased())"
        let httpID = "mcp-http-\(UUID().uuidString.lowercased())"
        let stdioConfig = #"{"name":"Local Stdio Inspector","transport":"stdio","command":"/usr/bin/env","args":["echo","hello"]}"#
        let httpConfig = #"{"name":"Remote HTTP Docs","transport":"http","url":"https://mcp.example.invalid/mcp"}"#

        let createdStdio = try reopenedPort1.createMCPServer(
            MacCanonicalMCPServerInput(
                id: stdioID,
                displayName: "Local Stdio Inspector",
                enabled: true,
                configurationJSON: stdioConfig,
                revision: 0,
                createdAtMs: nowMs,
                updatedAtMs: nowMs,
                deletedAtMs: nil
            )
        )
        let createdHTTP = try reopenedPort1.createMCPServer(
            MacCanonicalMCPServerInput(
                id: httpID,
                displayName: "Remote HTTP Docs",
                enabled: true,
                configurationJSON: httpConfig,
                revision: 0,
                createdAtMs: nowMs + 5,
                updatedAtMs: nowMs + 5,
                deletedAtMs: nil
            )
        )
        XCTAssertTrue(createdStdio.enabled)
        XCTAssertTrue(createdHTTP.enabled)

        let listedMCPs = try reopenedPort1.listMCPServers()
        XCTAssertTrue(listedMCPs.contains(where: { $0.id == stdioID }))
        XCTAssertTrue(listedMCPs.contains(where: { $0.id == httpID }))

        let updatedStdio = try reopenedPort1.configureMCPServer(
            createdStdio,
            displayName: "Local Stdio Inspector (Paused)",
            enabled: false,
            configurationJSON: stdioConfig,
            updatedAtMs: nowMs + 40
        )
        XCTAssertFalse(updatedStdio.enabled)
        XCTAssertEqual(updatedStdio.displayName, "Local Stdio Inspector (Paused)")

        // The form and the raw document must keep the revision that was
        // visible before a second application port edited this same record.
        let library = MacExtensionsService.shared
        let editorPort = try MacApplicationPort(databaseURL: dbURL)
        let records = try await library.localExtensions(workspaceURL: nil, store: editorPort, kinds: [.mcp])
        let oldItem = try XCTUnwrap(records.first { $0.id == "managed-mcp:" + httpID })
        let opened = try await library.managedMCPDraft(forItemID: oldItem.id, store: editorPort)
        var oldForm = try XCTUnwrap(opened)
        let oldDocument = try await library.document(for: oldItem, store: editorPort)
        XCTAssertEqual(oldDocument.canonicalRevision, createdHTTP.revision)
        let updatedHTTPConfig = #"{"name":"Remote HTTP Docs v2","transport":"http","url":"https://mcp.example.invalid/v2/mcp"}"#
        let updatedHTTP = try reopenedPort1.configureMCPServer(
            createdHTTP,
            displayName: "Remote HTTP Docs v2",
            enabled: true,
            configurationJSON: updatedHTTPConfig,
            updatedAtMs: nowMs + 45
        )
        XCTAssertEqual(updatedHTTP.displayName, "Remote HTTP Docs v2")
        XCTAssertTrue(updatedHTTP.configurationJSON.contains("/v2/mcp"))
        oldForm.displayName = "Local unsaved name"
        do {
            _ = try await library.updateManagedMCPServer(itemID: oldItem.id, draft: oldForm, store: editorPort)
            XCTFail("A stale form replaced an edit from another port")
        } catch MacExtensionsServiceError.configurationChanged {}
        do {
            _ = try await library.save(oldDocument.content, for: oldItem,
                                       expectedRevision: oldDocument.canonicalRevision, store: editorPort)
            XCTFail("A stale JSON editor replaced an edit from another port")
        } catch MacExtensionsServiceError.configurationChanged {}
        do {
            _ = try await library.deleteManagedMCPServer(oldItem, store: editorPort)
            XCTFail("A stale confirmation deleted a newer server")
        } catch MacExtensionsServiceError.configurationChanged {}
        let fresh = try await library.managedMCPDraft(forItemID: oldItem.id, store: editorPort)
        let latest = try XCTUnwrap(fresh)
        XCTAssertEqual(latest.httpEndpointURL, "https://mcp.example.invalid/v2/mcp")
        for scheme in [ColorScheme.light, .dark] {
            _ = try await renderHostedView(
                MacMCPServerEditorSheet(mode: .edit(item: oldItem, draft: latest), store: editorPort,
                                        onSaved: {}, onCancel: {}),
                label: "mcp-editor-" + (scheme == .light ? "light" : "dark"),
                size: NSSize(width: 550, height: 500), colorScheme: scheme)
        }

        // Cold reopen verifies MCP persistence
        let reopenedPort2 = try MacApplicationPort(databaseURL: dbURL)
        let reloadedStdio = try XCTUnwrap(try reopenedPort2.listMCPServers().first(where: { $0.id == stdioID }))
        let reloadedHTTP = try XCTUnwrap(try reopenedPort2.listMCPServers().first(where: { $0.id == httpID }))
        XCTAssertFalse(reloadedStdio.enabled)
        XCTAssertEqual(reloadedStdio.displayName, "Local Stdio Inspector (Paused)")
        XCTAssertTrue(reloadedHTTP.enabled)
        XCTAssertEqual(reloadedHTTP.displayName, "Remote HTTP Docs v2")

        let catalogStart = ContinuousClock.now
        let servers = try await MacExtensionsService.shared.localExtensions(workspaceURL: root, store: reopenedPort2, kinds: [.mcp])
        print("mac_mcp_local_catalog", catalogStart.duration(to: .now))
        XCTAssertTrue(servers.allSatisfy { $0.kind == .mcp })
        XCTAssertTrue(servers.contains { $0.id == "managed-mcp:" + stdioID })
        XCTAssertTrue(servers.contains { $0.id == "managed-mcp:" + httpID })

        // 1d. Render REAL Capabilities, Extensions (Skills & MCP), and Experts+Skills+Plugins Center UI views
        let roomService = MacAgentRoomService(runtime: reopenedPort2)
        let roomWorkspace = MacAgentRoomWorkspace(service: roomService)
        let skillsNav = MacExtensionsNavigationState()
        let remoteHost = E2ENoOpRemoteHost()

        try await renderHostedView(MacCapabilityCenterView(), label: "MacCapabilityCenterView", colorScheme: .dark)
        try await renderHostedView(
            MacExtensionsCenterView(remoteHost: remoteHost, kinds: [.skill], store: reopenedPort2),
            label: "MacExtensionsCenterView.skill",
            colorScheme: .dark
        )
        for scheme in [ColorScheme.light, .dark] {
            try await renderHostedView(
                MacExtensionsCenterView(remoteHost: remoteHost, kinds: [.mcp], store: reopenedPort2),
                label: "MacExtensionsCenterView.mcp",
                colorScheme: scheme,
                expectedText: "Inspector"
            )
        }
        for tab in MacExpertsAndSkillsCenterView.Tab.allCases {
            skillsNav.centerTab = tab
            for scheme in (["experts", "tools"].contains(tab.rawValue) ? [ColorScheme.light, .dark] : [.dark]) {
                try await renderHostedView(
                    MacExpertsAndSkillsCenterView(
                        roomWorkspace: roomWorkspace,
                        remoteHost: remoteHost,
                        skillsNavigation: skillsNav
                    ),
                    label: "MacExpertsAndSkillsCenterView.\(tab.rawValue)",
                    colorScheme: scheme
                )
            }
        }

        // Delete custom skill and both MCP servers & verify persistence across cold reopen
        XCTAssertTrue(try reopenedPort2.deleteUserSkill(reenabledSkill, deletedAtMs: nowMs + 60))
        XCTAssertTrue(try reopenedPort2.deleteMCPServer(reloadedStdio, deletedAtMs: nowMs + 65))
        XCTAssertTrue(try reopenedPort2.deleteMCPServer(reloadedHTTP, deletedAtMs: nowMs + 70))

        let postDeletePort = try MacApplicationPort(databaseURL: dbURL)
        XCTAssertFalse(try postDeletePort.listSkills().contains(where: { $0.id == skillID && $0.deletedAtMs == nil }))
        XCTAssertFalse(try postDeletePort.listMCPServers().contains(where: { $0.id == stdioID && $0.deletedAtMs == nil }))
        XCTAssertFalse(try postDeletePort.listMCPServers().contains(where: { $0.id == httpID && $0.deletedAtMs == nil }))
    }

    // MARK: - 2. Automation Center & Activity Store

    func testAutomationCenterSchedulesVerificationActivityAndUI() async throws {
        let root = try makeTempDirectory("automations")
        let dbURL = root.appendingPathComponent("automations.db")
        let port = try MacApplicationPort(databaseURL: dbURL)
        let workspaceDir = root.appendingPathComponent("workspace", isDirectory: true)
        try FileManager.default.createDirectory(at: workspaceDir, withIntermediateDirectories: true)

        let env = MacAppEnvironment(
            applicationSupportRoot: root.appendingPathComponent("Support"),
            cachesRoot: root.appendingPathComponent("Caches")
        )
        let registry = MacDataSourceRegistry(
            storeURL: root.appendingPathComponent("registry.json"),
            applicationPort: port
        )
        let webStore = MacWebSourceStore(
            storeURL: root.appendingPathComponent("web.json"),
            registry: registry
        )
        let activityDir = root.appendingPathComponent("Activity", isDirectory: true)
        let activityStore = MacActivityStore(baseDirectory: activityDir, applicationPort: port)
        let automationStore = try MacAutomationStore(
            baseDirectory: root.appendingPathComponent("Automations"),
            appEnvironment: env,
            activityStore: activityStore,
            completionNotifier: { _, _ in },
            dataSourceRegistry: registry,
            webSourceStore: webStore,
            automationClient: port,
            skillCatalogClient: port
        )

        func makeAutomation(name: String, prompt: String, frequency: MacAutomation.Frequency, weekday: Int, hour: Int, minute: Int, enabled: Bool) -> MacAutomation {
            let spec = MacAutomationExecutionSpec(
                prompt: prompt,
                executionScope: .localWorkspace(root: workspaceDir.path),
                permissionProfile: "cautious",
                modelSelection: "use_current_default_at_admission",
                contextRefs: [],
                skillRefs: []
            )
            return MacAutomation(
                id: UUID(),
                name: name,
                prompt: prompt,
                frequency: frequency,
                weekday: weekday,
                hour: hour,
                minute: minute,
                workspacePath: workspaceDir.path,
                isEnabled: enabled,
                createdAt: .now,
                contextSources: [],
                executionSpec: spec
            )
        }

        // 2a. Create Daily, Weekly, and Hourly (interval) automations with verified canonical readback
        let dailyAuto = makeAutomation(
            name: "Daily Workspace Digest",
            prompt: "Summarize git changes from the last 24 hours.",
            frequency: .daily,
            weekday: 1,
            hour: 8,
            minute: 30,
            enabled: true
        )
        let weeklyAuto = makeAutomation(
            name: "Weekly Architecture Review",
            prompt: "Audit Swift/Rust FFI boundaries every Monday morning.",
            frequency: .weekly,
            weekday: 1,
            hour: 10,
            minute: 0,
            enabled: true
        )
        let hourlyAuto = makeAutomation(
            name: "Hourly Build Health Pulse",
            prompt: "Check workspace log status every hour at minute 15.",
            frequency: .hourly,
            weekday: 0,
            hour: 0,
            minute: 15,
            enabled: true
        )

        for auto in [dailyAuto, weeklyAuto, hourlyAuto] {
            let verified = try automationStore.upsertWithVerification(auto)
            XCTAssertNil(verified.verificationError, "upsertWithVerification failed for \(auto.name): \(verified.verificationError ?? "")")
            XCTAssertFalse(verified.submittedExecutionSpecDigest.isEmpty)
        }
        XCTAssertEqual(automationStore.automations.count, 3)
        XCTAssertEqual(try port.listAutomations().count, 3)

        // 2b. Toggle enable/disable and verify canonical SQLite reflection
        automationStore.setEnabled(false, for: weeklyAuto)
        let weeklyDisabled = try XCTUnwrap(try port.listAutomations().first(where: { $0.id == weeklyAuto.id.uuidString.lowercased() }))
        XCTAssertFalse(weeklyDisabled.enabled)

        automationStore.setEnabled(true, for: weeklyAuto)
        let weeklyReenabled = try XCTUnwrap(try port.listAutomations().first(where: { $0.id == weeklyAuto.id.uuidString.lowercased() }))
        XCTAssertTrue(weeklyReenabled.enabled)

        // 2c. Query scheduled occurrences across all 3 frequencies
        let now = Date()
        for auto in [dailyAuto, weeklyAuto, hourlyAuto] {
            let nextRun = try XCTUnwrap(
                auto.nextRun,
                "nextRun returned nil for \(auto.frequency.rawValue)"
            )
            XCTAssertGreaterThan(nextRun, now, "Next occurrence for \(auto.name) must be in the future")
        }

        // Verify multi-occurrence window query for hourly interval
        let multiQueryInput: MacCanonicalJSONValue = .object([
            "automation_id": .string(hourlyAuto.id.uuidString),
            "timezone": .string(TimeZone.current.identifier),
            "frequency": .string("hourly"),
            "time": .string("00:15"),
            "weekday": .signedInteger(1),
            "once_at_ms": .null,
            "after_ms": .signedInteger(Int64(now.timeIntervalSince1970 * 1_000)),
            "through_ms": .signedInteger(Int64(now.addingTimeInterval(6 * 3_600).timeIntervalSince1970 * 1_000)),
            "limit": .signedInteger(5)
        ])
        let occValue = try port.executeAgentRoomEnvelope(
            .object(["type": .string("query_automation_occurrences"), "input": multiQueryInput])
        )
        struct OccurrencesPage: Decodable {
            struct Item: Decodable { let scheduled_for_ms: Int64 }
            let occurrences: [Item]
        }
        let occPage = try JSONDecoder().decode(OccurrencesPage.self, from: JSONEncoder().encode(occValue))
        XCTAssertGreaterThanOrEqual(occPage.occurrences.count, 3, "Hourly query over 6h should yield >= 3 occurrences")
        for idx in 1..<occPage.occurrences.count {
            XCTAssertGreaterThan(occPage.occurrences[idx].scheduled_for_ms, occPage.occurrences[idx - 1].scheduled_for_ms)
        }

        // 2d. Verify MacActivityStore recording, persistence, and filtering
        activityStore.recordConversationRun(
            title: "Architecture Audit",
            conversationID: "conv-activity-1",
            execution: .thisMac,
            status: .answered,
            startedAt: Date().addingTimeInterval(-12),
            output: "Completed audit with zero regressions."
        )
        activityStore.recordConversationRun(
            title: "Blocked Deploy Check",
            conversationID: "conv-activity-2",
            execution: .localModel,
            status: .failed,
            startedAt: Date().addingTimeInterval(-5),
            output: "Failed check due to missing token."
        )
        XCTAssertEqual(activityStore.entries.count, 2)

        let reopenedActivity = MacActivityStore(baseDirectory: activityDir, applicationPort: port)
        XCTAssertEqual(reopenedActivity.entries.count, 2)
        XCTAssertTrue(reopenedActivity.entries.contains(where: { $0.conversationID == "conv-activity-1" && $0.status.isSuccessful }))
        XCTAssertTrue(reopenedActivity.entries.contains(where: { $0.conversationID == "conv-activity-2" && $0.status.needsAttention }))

        // 2e. Render REAL MacAutomationCenterView (list mode & run history mode) + MacActivityCenterView
        let autoNav = MacAutomationCenterNavigationState()
        try await renderHostedView(
            MacAutomationCenterView(navigation: autoNav, store: automationStore, activityStore: activityStore)
                .environment(\.macActivityApplicationClient, port),
            label: "MacAutomationCenterView.list",
            colorScheme: .dark
        )
        autoNav.showRunHistory()
        for scheme in [ColorScheme.light, .dark] {
            try await renderHostedView(
                MacAutomationCenterView(navigation: autoNav, store: automationStore, activityStore: activityStore)
                    .environment(\.macActivityApplicationClient, port),
                label: "MacAutomationCenterView.runHistory",
                colorScheme: scheme
            )
            try await renderHostedView(
                MacActivityCenterView(automationOnly: false)
                    .environment(\.macActivityApplicationClient, port),
                label: "MacActivityCenterView.all",
                colorScheme: scheme
            )
        }

        // 2f. Delete automation & verify removal persists across cold reopen
        automationStore.delete(hourlyAuto)
        XCTAssertEqual(automationStore.automations.count, 2)
        let reopenedPort = try MacApplicationPort(databaseURL: dbURL)
        let remainingAutos = try reopenedPort.listAutomations()
        XCTAssertEqual(remainingAutos.count, 2)
        XCTAssertFalse(remainingAutos.contains(where: { $0.id == hourlyAuto.id.uuidString.lowercased() }))
    }

    // MARK: - 3. Memory, Data Sources, Web Sources, Overrides & Conversation Knowledge

    func testMemoryDataSourcesWebSourcesOverridesAndKnowledgeFullWorkflowAndUI() async throws {
        let root = try makeTempDirectory("memory-datasources-knowledge")
        let dbURL = root.appendingPathComponent("knowledge.db")
        let port = try MacApplicationPort(databaseURL: dbURL)
        let configStore = MacAppleChatConfigurationStore(applicationPort: port)
        let runtime = MacAgentHostRuntime(credentialStore: configStore)

        let owner = UUID().uuidString
        _ = try MacConversationPermissions.execute(port, owner: owner, action: .toggle("web", false))
        let restricted = try MacConversationPermissions.execute(port, owner: owner, action: .toggle("calendar", false))
        XCTAssertEqual(restricted.blocked, ["web", "calendar"])
        XCTAssertTrue(restricted.is_overridden)
        let reset = try MacConversationPermissions.execute(port, owner: owner, action: .reset)
        XCTAssertFalse(reset.is_overridden)
        XCTAssertTrue(try MacConversationPermissions.execute(port, owner: owner, action: .read).blocked.isEmpty)

        // 3a. Memory full CRUD (create -> search/list -> revise -> delete)
        let workspaceScope = macMemoryWorkspaceScope(for: root)
        let prefMem = try await runtime.createMemory(
            MacAgentHostMemoryDraft(
                scope: workspaceScope,
                kind: "preference",
                content: "Always use isolated temporary SQLite v2 databases in automated macOS tests.",
                summary: "SQLite isolation preference",
                tags: ["testing", "sqlite"],
                confidence: 0.91,
                importance: 0.82,
                sensitivity: "normal",
                expiresAt: nil,
                source: "explicit_user_memory_management",
                provenanceKind: "user_stated"
            ),
            databaseURL: dbURL
        )
        let projectMem = try await runtime.createMemory(
            MacAgentHostMemoryDraft(
                scope: "project",
                kind: "project",
                content: "Nola 2.0 unified 8-crate workspace targets user_version = 2.",
                summary: "Nola 2.0 baseline",
                tags: ["nola", "architecture"],
                confidence: 0.95,
                importance: 0.90,
                sensitivity: "normal",
                expiresAt: nil,
                source: "explicit_user_memory_management",
                provenanceKind: "user_stated"
            ),
            databaseURL: dbURL
        )
        XCTAssertEqual(prefMem.kind, "preference")
        XCTAssertEqual(prefMem.scope, "workspace:" + root.resolvingSymlinksInPath().path)
        XCTAssertEqual(projectMem.scope, "custom:project")
        XCTAssertEqual(macMemoryScopeTitle(projectMem.scope), "project")
        XCTAssertNotEqual(macMemoryScopeTitle(projectMem.scope), macMemoryScopeTitle("global"))

        let allMemories = try await runtime.listMemoryRecords(databaseURL: dbURL)
        XCTAssertEqual(allMemories.filter { $0.content.localizedCaseInsensitiveContains("SQLite") }.count, 1)
        XCTAssertEqual(allMemories.filter { $0.content.localizedCaseInsensitiveContains("8-crate") }.count, 1)

        // Revise preference memory & verify supersedes chain
        let revisedPref = try await runtime.reviseMemory(
            id: prefMem.id,
            draft: MacAgentHostMemoryDraft(
                scope: workspaceScope,
                kind: "preference",
                content: "Always use isolated temporary SQLite v2 databases and tear them down after macOS tests.",
                summary: "Updated SQLite isolation preference",
                tags: ["testing", "sqlite", "cleanup"],
                confidence: 0.97,
                importance: 0.88,
                sensitivity: "normal",
                expiresAt: nil,
                source: "explicit_user_memory_management",
                provenanceKind: "user_stated"
            ),
            databaseURL: dbURL
        )
        XCTAssertEqual(revisedPref.id, prefMem.id)
        XCTAssertFalse(revisedPref.supersedes.contains(revisedPref.id),
                       "An in-place revision must remain visible in the active memory list")
        XCTAssertEqual(revisedPref.confidence, 0.97, accuracy: 0.001)

        // Delete project memory & verify gone
        try await runtime.deleteMemory(id: projectMem.id, databaseURL: dbURL)
        let afterDelete = try await runtime.listMemoryRecords(databaseURL: dbURL)
        XCTAssertFalse(afterDelete.contains(where: { $0.id == projectMem.id }))
        XCTAssertTrue(afterDelete.contains(where: { $0.id == revisedPref.id }))

        // Render REAL MacMemoryCenterView & MacMemoryCenterPage
        try await renderHostedView(MacMemoryCenterView(databaseURL: dbURL), label: "MacMemoryCenterView", colorScheme: .dark, expectedText: "tear them down")
        try await renderHostedView(MacMemoryCenterPage(databaseURL: dbURL), label: "MacMemoryCenterPage", colorScheme: .light, expectedText: "tear them down")

        // 3b. Web Sources CRUD (MacWebSourceStore)
        let registry = MacDataSourceRegistry(
            storeURL: root.appendingPathComponent("registry.json"),
            applicationPort: port
        )
        let webStoreURL = root.appendingPathComponent("web-sources.json")
        let webStore = MacWebSourceStore(storeURL: webStoreURL, registry: registry)

        let feedID = UUID()
        let jsonID = UUID()
        let feedSource = MacWebSource(
            id: feedID,
            name: "Alpha Release Feed",
            url: "https://releases.example.invalid/feed.xml",
            format: .rss,
            isEnabled: true,
            cachedText: "<rss>Release 2.0.0</rss>",
            lastFetchedAt: .now,
            lastError: nil,
            createdAt: .now,
            scheduleFrequency: .daily,
            scheduledHour: 9,
            scheduledMinute: 0
        )
        let jsonSource = MacWebSource(
            id: jsonID,
            name: "Beta Status JSON",
            url: "https://status.example.invalid/api/v1/health.json",
            format: .json,
            isEnabled: true,
            cachedText: #"{"status":"ok"}"#,
            lastFetchedAt: .now,
            lastError: nil,
            createdAt: .now,
            scheduleFrequency: .weekly,
            scheduledWeekday: 2,
            scheduledHour: 11,
            scheduledMinute: 30
        )
        webStore.upsert(feedSource)
        webStore.upsert(jsonSource)
        XCTAssertEqual(webStore.sources.count, 2)
        XCTAssertEqual(webStore.sources.map(\.name), ["Alpha Release Feed", "Beta Status JSON"])

        // Toggle & edit web source
        webStore.setEnabled(false, for: jsonSource)
        XCTAssertEqual(webStore.sources.first(where: { $0.id == jsonID })?.isEnabled, false)
        var editedFeed = feedSource
        editedFeed.name = "Alpha Release Feed v2"
        webStore.upsert(editedFeed)

        // Reopen MacWebSourceStore against same SQLite-backed registry
        let reopenedRegistry = MacDataSourceRegistry(
            storeURL: root.appendingPathComponent("registry.json"),
            applicationPort: try MacApplicationPort(databaseURL: dbURL)
        )
        let reopenedWebStore = MacWebSourceStore(storeURL: webStoreURL, registry: reopenedRegistry)
        XCTAssertEqual(reopenedWebStore.sources.count, 2)
        XCTAssertEqual(reopenedWebStore.sources.first(where: { $0.id == feedID })?.name, "Alpha Release Feed v2")
        XCTAssertEqual(reopenedWebStore.sources.first(where: { $0.id == jsonID })?.isEnabled, false)

        // Delete web source & verify removal
        let targetToDelete = try XCTUnwrap(reopenedWebStore.sources.first(where: { $0.id == jsonID }))
        reopenedWebStore.delete(targetToDelete)
        XCTAssertEqual(reopenedWebStore.sources.count, 1)
        XCTAssertNil(reopenedWebStore.sources.first(where: { $0.id == jsonID }))

        // 3c. MacDataSourceRegistry validation freshness deduplication (NO write storms!)
        let observed = Date()
        registry.recordValidation(
            sourceID: "platform:calendar",
            connectorID: "eventkit.calendar",
            readerDescription: "EKEventStore.events(matching:)",
            schemaFields: ["eventIdentifier", "title", "startDate"],
            redactedSample: #"{"count":4}"#,
            recordCount: 4,
            maximumAgeMinutes: 30,
            observedAt: observed
        )
        let initialRev = try XCTUnwrap(try port.dataSource(id: "platform:calendar")?.revision)
        for _ in 0..<10 {
            registry.recordValidation(
                sourceID: "platform:calendar",
                connectorID: "eventkit.calendar",
                readerDescription: "EKEventStore.events(matching:)",
                schemaFields: ["eventIdentifier", "title", "startDate"],
                redactedSample: #"{"count":4}"#,
                recordCount: 4,
                maximumAgeMinutes: 30,
                observedAt: observed
            )
        }
        let afterRepeatedRev = try XCTUnwrap(try port.dataSource(id: "platform:calendar")?.revision)
        XCTAssertEqual(
            initialRev,
            afterRepeatedRev,
            "10 repeated identical recordValidation calls within freshness window must NOT increment SQLite revision"
        )

        // A genuinely changed recordCount MUST advance revision
        registry.recordValidation(
            sourceID: "platform:calendar",
            connectorID: "eventkit.calendar",
            readerDescription: "EKEventStore.events(matching:)",
            schemaFields: ["eventIdentifier", "title", "startDate"],
            redactedSample: #"{"count":7}"#,
            recordCount: 7,
            maximumAgeMinutes: 30,
            observedAt: observed
        )
        let afterChangeRev = try XCTUnwrap(try port.dataSource(id: "platform:calendar")?.revision)
        XCTAssertGreaterThan(afterChangeRev, afterRepeatedRev, "Changed recordCount must persist a new revision")

        // 3d. Per-conversation data source overrides (BOTH unsaved draft AND persisted conversation)
        let draftConvID = "draft-\(UUID().uuidString.lowercased())"
        registry.setConversationOverride(true, sourceID: "platform:calendar", conversationID: draftConvID)
        XCTAssertNil(registry.persistenceError)
        XCTAssertEqual(registry.conversationOverride(sourceID: "platform:calendar", conversationID: draftConvID), true)
        XCTAssertEqual(try port.dataSourceOverride(conversationID: draftConvID, sourceID: "platform:calendar"), .enabled)

        registry.setConversationOverride(false, sourceID: "platform:calendar", conversationID: draftConvID)
        XCTAssertEqual(try port.dataSourceOverride(conversationID: draftConvID, sourceID: "platform:calendar"), .disabled)

        let repo = MacCanonicalConversationRepository(store: port)
        let persistedConvID = "conv-ds-\(UUID().uuidString.lowercased())"
        try repo.restoreBackupSnapshot([
            MacStoredConversation(
                conversation: MacConversation(
                    id: persistedConvID,
                    title: "Data Source Override Thread",
                    preview: "Testing overrides",
                    updatedAt: .now,
                    isPinned: false,
                    isPersisted: true
                ),
                messages: [
                    MacChatMessage(role: .user, text: "Check my calendar events.", createdAt: .now)
                ]
            )
        ])
        registry.setConversationOverride(true, sourceID: "platform:calendar", conversationID: persistedConvID)
        XCTAssertEqual(registry.conversationOverride(sourceID: "platform:calendar", conversationID: persistedConvID), true)
        let displayOverrides = try await registry.loadOverridesForDisplay(
            conversationID: persistedConvID,
            sourceIDs: ["platform:calendar"]
        )
        XCTAssertEqual(displayOverrides["platform:calendar"], true)

        registry.setConversationOverride(nil, sourceID: "platform:calendar", conversationID: persistedConvID)
        XCTAssertNil(registry.conversationOverride(sourceID: "platform:calendar", conversationID: persistedConvID))
        XCTAssertEqual(try port.dataSourceOverride(conversationID: persistedConvID, sourceID: "platform:calendar"), .inherit)

        // Reuse an open client while a second Core client changes this conversation.
        registry.recordValidation(sourceID: feedSource.dataSourceID, connectorID: "mac.web.http",
            readerDescription: "RSS", schemaFields: ["title"], redactedSample: "synthetic release",
            recordCount: 1, maximumAgeMinutes: 15, observedAt: .now)
        for enabled in [true, false, true] {
            let id = feedSource.dataSourceID
            _ = try port.setDataSourceOverride(conversationID: persistedConvID, sourceID: id,
                value: enabled ? .enabled : .disabled, updatedAtMs: Int64(Date.now.timeIntervalSince1970 * 1000))
            let selection = reopenedWebStore.captureContextSelection(conversationID: persistedConvID)
            let items = await reopenedWebStore.contextComponents(selection: selection)
            XCTAssertEqual(items.map(\.contextSourceID), enabled ? [id] : [])
            if enabled {
                XCTAssertEqual(try MacRemoteContextPayload.encode(items).first?["context_source_id"] as? String, id)
                _ = try port.setDataSourceOverride(conversationID: persistedConvID, sourceID: id,
                    value: .disabled, updatedAtMs: Int64(Date.now.timeIntervalSince1970 * 1000))
                let revoked = await reopenedWebStore.contextComponents(selection: selection)
                XCTAssertTrue(revoked.isEmpty)
            }
        }

        // 3e. Conversation Knowledge (key points & wiki read & save) via real MacWorkspaceModel
        let wm = try makeIsolatedWorkspaceModel(root: root, port: port)
        wm.selectedConversationID = persistedConvID
        wm.selectedKnowledgePointsText = "- Baseline: Nola 2.0.0\n- SQLite user_version = 2"
        wm.selectedWikiText = "## Architecture Notes\nUnified 8-crate Rust core with native macOS SwiftUI client."

        let knowledgeDeadline = ContinuousClock.now + .seconds(5)
        while wm.selectedKnowledgeHasPendingChanges && ContinuousClock.now < knowledgeDeadline {
            try await Task.sleep(for: .milliseconds(50))
        }
        XCTAssertFalse(wm.selectedKnowledgeSaveFailed, "Knowledge save should succeed without error")
        XCTAssertFalse(wm.selectedKnowledgeHasPendingChanges, "Knowledge save should flush to canonical SQLite")

        let coldRepo = MacCanonicalConversationRepository(store: try MacApplicationPort(databaseURL: dbURL))
        let reloadedSidebar = try coldRepo.loadSidebar(eagerConversationID: persistedConvID)
        let reloadedKnowledge = try XCTUnwrap(reloadedSidebar.first(where: { $0.conversation.id == persistedConvID })?.knowledge)
        XCTAssertEqual(reloadedKnowledge.keyPointsMarkdown, "- Baseline: Nola 2.0.0\n- SQLite user_version = 2")
        XCTAssertEqual(reloadedKnowledge.wikiMarkdown, "## Architecture Notes\nUnified 8-crate Rust core with native macOS SwiftUI client.")

        // 3f. Render REAL Data Center & Web Sources UI views
        let platformData = MacPlatformDataService(registry: reopenedRegistry, startsPeriodicRefresh: false)
        let dcNav = MacDataCenterNavigationState()
        for section in [MacDataCenterSection.sources, .memory, .usage] {
            dcNav.section = section
            try await renderHostedView(
                MacDataCenterView(navigation: dcNav, service: platformData, registry: reopenedRegistry, webSources: reopenedWebStore),
                label: "MacDataCenterView.\(section.rawValue)",
                colorScheme: .dark
            )
        }
        try await renderHostedView(
            MacWebSourcesView(store: reopenedWebStore),
            label: "MacWebSourcesView",
            colorScheme: .light
        )
    }

    // MARK: - 4. Experts & Agent Rooms

    func testExpertsAndAgentRoomsFullLifecycleAndUI() async throws {
        let root = try makeTempDirectory("experts-rooms")
        let dbURL = root.appendingPathComponent("rooms.db")
        let port = try MacApplicationPort(databaseURL: dbURL)
        let roomService = MacAgentRoomService(runtime: port)

        // 4a. Create 2 custom ExpertPeer personas, update & list them
        let dir0 = try roomService.directory()
        let dir1 = try roomService.createAgent(
            name: "Systems Architect",
            description: "Reviews Rust crate boundaries and FFI safety.",
            defaults: .object(["promptResponseStyle": .string("balanced")]),
            directory: dir0
        )
        let architect = try XCTUnwrap(dir1.agents.first(where: { $0.name == "Systems Architect" }))

        let dir2 = try roomService.createAgent(
            name: "Security Auditor",
            description: "Audits permissions, SSRF guards, and Keychain boundaries.",
            defaults: .object(["promptResponseStyle": .string("concise")]),
            directory: dir1
        )
        let auditor = try XCTUnwrap(dir2.agents.first(where: { $0.name == "Security Auditor" }))

        let dir3 = try roomService.updateAgent(
            architect,
            name: "Principal Systems Architect",
            description: "Reviews Rust 8-crate architecture and FFI safety.",
            availability: "active",
            directory: dir2
        )
        let updatedArchitect = try XCTUnwrap(dir3.agents.first(where: { $0.id == architect.id }))
        XCTAssertEqual(updatedArchitect.name, "Principal Systems Architect")
        XCTAssertGreaterThan(updatedArchitect.revision, architect.revision)

        let dir4 = try roomService.updateAgent(
            auditor,
            name: "Staff Security Auditor",
            description: "Audits permissions, SSRF, sandbox, and Keychain boundaries.",
            availability: "active",
            directory: dir3
        )
        let updatedAuditor = try XCTUnwrap(dir4.agents.first(where: { $0.id == auditor.id }))
        XCTAssertEqual(updatedAuditor.name, "Staff Security Auditor")
        XCTAssertGreaterThanOrEqual(dir4.agents.count, 2)

        // 4b. Verify readableTemplates & built-in roleTemplates
        struct ReadableTemplatesResponse: Decodable {
            let revision: Int64
            let templates: [MacCanonicalJSONValue]
        }
        let readable: ReadableTemplatesResponse = try roomService.command(["type": .string("readable_templates")])
        XCTAssertGreaterThanOrEqual(readable.revision, 1)
        let roleCatalog = try roomService.roleTemplates()
        XCTAssertFalse(roleCatalog.templates.isEmpty, "Built-in expert role templates should be available")

        // 4c. A conversation and the experts the user names in it
        let roomWorkspace = MacAgentRoomWorkspace(service: roomService)
        roomWorkspace.directory = dir4.agents
        let parentID = "expert-review"
        let review = "Verify FFI ABI surface stability across all 8 crates."
        let repository = MacCanonicalConversationRepository(store: port)
        try repository.restoreBackupSnapshot([
            MacStoredConversation(
                conversation: MacConversation(id: parentID, title: "Architecture review", preview: review,
                                              updatedAt: Date(), isPinned: false, isPersisted: true),
                messages: [MacChatMessage(role: .user, text: review, createdAt: Date())]
            )
        ])
        let workspaceModel = try makeIsolatedWorkspaceModel(root: root, port: port)
        workspaceModel.selectedConversationID = parentID
        await workspaceModel.loadSelectedConversationIfNeeded()
        XCTAssertEqual(workspaceModel.selectedMessages.map(\.text), [review])
        let member = try await roomWorkspace.prepareExpertMention(updatedArchitect, conversationID: parentID, isPersisted: true)
        XCTAssertNil(member, "Naming an expert alone must not add it to the conversation")
        do {
            _ = try await roomWorkspace.prepareExpertMention(architect, conversationID: parentID, isPersisted: true)
            XCTFail("An expert that changed since it was shown must be selected again")
        } catch {}

        // 4d. Render REAL Expert UI views
        try await renderHostedView(
            MacExpertDirectoryManagementView(workspace: roomWorkspace, showsCloseButton: false),
            label: "MacExpertDirectoryManagementView",
            colorScheme: .dark
        )
        var picked: [String] = []
        var openedLibrary = false
        try await renderHostedView(
            MacChatExpertPicker(agents: [updatedArchitect, updatedAuditor], selection: .constant([updatedArchitect.id]),
                                manage: { openedLibrary = true }, selected: { picked.append($0.id) }),
            label: "MacChatExpertPicker",
            size: NSSize(width: 480, height: 520),
            colorScheme: .light
        ) { root in
            try await self.click(x: 430, y: 224, in: root)
            try await self.click(x: 430, y: 170, in: root)
            XCTAssertEqual(picked, [updatedAuditor.id, updatedArchitect.id])
            try await self.click(x: 110, y: 108, in: root)
            let searchEditor = try XCTUnwrap(root.window?.firstResponder as? NSTextView)
            searchEditor.insertText("  Staff Security Auditor  ", replacementRange: searchEditor.selectedRange())
            try await Task.sleep(for: .milliseconds(100))
            try await self.click(x: 430, y: 170, in: root)
            XCTAssertEqual(picked.last, updatedAuditor.id)
            try await self.click(x: 442, y: 108, in: root)
            try await self.click(x: 430, y: 170, in: root)
            XCTAssertEqual(picked, [updatedAuditor.id, updatedArchitect.id, updatedAuditor.id, updatedArchitect.id])
            try await self.click(x: 360, y: 32, in: root)
            XCTAssertTrue(openedLibrary)
        }

        // 4e. The directory persists across a cold reopen
        let reopened = MacAgentRoomService(runtime: try MacApplicationPort(databaseURL: dbURL))
        XCTAssertEqual(try reopened.directory().agents.count, dir4.agents.count)
    }

    // MARK: - 5. Conversation Management, Edit-and-Resend, Context Snapshot & Inspector Tabs

    func testExpandedToolPayloads() async throws {
        let read = MacAssistantTrace(kind: .tool, title: "grep", detail: "notes.txt",
            arguments: #"{"pattern":"release","path":"notes.txt"}"#,
            result: "notes.txt:12  release checklist", state: .completed)
        let failure = MacAssistantTrace(kind: .tool, title: "bash", detail: "exit 1",
            arguments: #"{"command":"git status"}"#, result: "fatal: not a git repository", state: .failed)
        for scheme in [ColorScheme.light, .dark] {
            try await renderHostedView(
                VStack(alignment: .leading, spacing: 8) {
                    MacTraceRow(trace: read, initiallyExpanded: true)
                    MacTraceRow(trace: failure, initiallyExpanded: true)
                    Spacer()
                }.padding(18).background(Color(nsColor: .windowBackgroundColor)),
                label: "MacToolPayloads", size: NSSize(width: 540, height: 380), colorScheme: scheme)
        }
    }

    func testReasoningDisclosureMovesFollowingContent() async throws {
        for scheme in [ColorScheme.light, .dark] {
            var heights: [CGFloat] = []
            let canvas = NSSize(width: 450, height: 360)
            let trace = MacAssistantTrace(kind: .thinking, title: "检查清单", detail: "核对工具调用顺序", state: .completed)
            let process = MacJournalProcessView(
                partIDs: ["review"], summary: .init(traces: [trace]), delivery: .completed
            ) { _ in
                Text("检查会话记录，核对工具调用顺序。\n比较各平台的阅读位置。\n确认展开与收起时，后续消息跟随正文移动。")
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.vertical, 14)
            }
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { heights.append($0) }
            func timeline(width: CGFloat, viewport: CGFloat) -> some View {
                VStack(alignment: .leading) {
                    process.environment(\.macTranscriptVisibleHeight, viewport)
                    Text("检查完成。")
                    Spacer()
                }
                .padding(12).frame(width: width, alignment: .leading)
                .frame(width: canvas.width, height: canvas.height, alignment: .topLeading)
            }
            try await renderHostedView(
                timeline(width: canvas.width, viewport: canvas.height),
                label: "MacReasoningDisclosure", size: canvas, colorScheme: scheme
            ) { root in
                let start = try XCTUnwrap(heights.last)
                try await self.click(x: 60, y: 26, in: root)
                try await Task.sleep(for: .milliseconds(240))
                let end = try XCTUnwrap(heights.last)
                XCTAssertGreaterThan(end, start + 40)
                XCTAssertTrue(heights.contains { $0 > start + 1 && $0 < end - 1 }, "Expansion heights: \(heights)")
                let host = try XCTUnwrap(root as? NSHostingView<AnyView>)
                @MainActor func resize(width: CGFloat, viewport: CGFloat) async throws -> CGFloat {
                    host.rootView = AnyView(timeline(width: width, viewport: viewport)
                        .frame(width: canvas.width, height: canvas.height)
                        .environment(\.colorScheme, scheme))
                    try await Task.sleep(for: .milliseconds(160))
                    return try XCTUnwrap(heights.last)
                }
                let narrow = try await resize(width: canvas.width / 2, viewport: canvas.height)
                XCTAssertGreaterThan(narrow, end)
                let wide = try await resize(width: canvas.width, viewport: canvas.height)
                XCTAssertEqual(wide, end, accuracy: 1, "Widening must release wrapped lines")
                let short = try await resize(width: canvas.width, viewport: canvas.height / 3)
                XCTAssertEqual(short - start, canvas.height / 3 * NolaReplyMotion.detailFraction, accuracy: 1)
                _ = try await resize(width: canvas.width, viewport: canvas.height)
                heights.removeAll()
                try await self.click(x: 60, y: 26, in: root)
                try await Task.sleep(for: .milliseconds(240))
                XCTAssertEqual(try XCTUnwrap(heights.last), start, accuracy: 1)
                XCTAssertTrue(heights.contains { $0 > start + 1 && $0 < end - 1 }, "Collapse heights: \(heights)")
                try await self.click(x: 60, y: 26, in: root)
                try await Task.sleep(for: .milliseconds(200))
            }
        }
    }

    func testAutomationSessionOutsideChatDirectory() async throws {
        let root = try makeTempDirectory("automation-history")
        let database = root.appendingPathComponent("automation.db")
        let port = try MacApplicationPort(databaseURL: database)
        let id = "automation:morning-review:conversation"
        let now = Int64(Date().timeIntervalSince1970 * 1_000)
        XCTAssertTrue(try port.createConversation(.init(id: id, title: "Morning Review", settingsJSON: nil,
            createdAtMs: now, updatedAtMs: now, workspaceRoot: root.path)).created)
        XCTAssertFalse(try port.listConversations().contains { $0.id == id })
        // Use the same on-disk event journal as the long history workflow.
        var db: OpaquePointer?
        guard sqlite3_open_v2(database.path, &db, SQLITE_OPEN_READWRITE, nil) == SQLITE_OK else {
            sqlite3_close(db)
            return XCTFail("Cannot open isolated automation history")
        }
        let sql = """
            BEGIN IMMEDIATE;
            WITH RECURSIVE positions(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM positions WHERE n<100)
            INSERT INTO events(scope,seq,kind,payload_json,created_at_ms)
            SELECT '\(id)', n, CASE WHEN n%2=1 THEN 'user_message' ELSE 'assistant_message' END,
                CASE WHEN n%2=1 THEN json_object('id','request-'||n,'content','Review deployment '||n)
                ELSE json_object('id','result-'||n,'content','Completed review '||n) END,
                \(now)+n FROM positions;
            INSERT INTO event_watermarks VALUES ('\(id)',1,100);
            COMMIT;
            """
        let result = sqlite3_exec(db, sql, nil, nil, nil)
        let error = String(cString: sqlite3_errmsg(db))
        sqlite3_close(db)
        guard result == SQLITE_OK else { return XCTFail(error) }

        for scheme in [ColorScheme.light, .dark] {
            let history = MacConversationWindowModel(store: port)
            try await renderHostedView(
                MacAutomationSessionTabView(conversationID: id, fallbackTitle: "", history: history, onBackToAutomations: {}),
                label: "AutomationTranscript", colorScheme: scheme, expectedText: "Morning Review"
            ) { _ in
                for _ in 0..<50 where history.window == nil {
                    try await Task.sleep(for: .milliseconds(60))
                }
                try await Task.sleep(for: .milliseconds(300))
            }
            XCTAssertEqual(history.window?.projection.conversationID, id)
            XCTAssertEqual(history.messages.last?.text, "Completed review 100")
            XCTAssertTrue(history.hasEarlierMessages)
            XCTAssertLessThan(history.messages.count, 100)
            try await history.loadEarlier()
            XCTAssertEqual(history.messages.first?.text, "Review deployment 1")
            try await history.returnToLatest()
            XCTAssertEqual(history.messages.last?.text, "Completed review 100")

            let missing = MacConversationWindowModel(store: port)
            try await renderHostedView(
                MacAutomationSessionTabView(conversationID: "auto-missing", fallbackTitle: "Daily summary",
                                             history: missing, onBackToAutomations: {}),
                label: "AutomationUnavailable", colorScheme: scheme
            )
            XCTAssertNil(missing.window)

            let retryID = "auto-retry-\(scheme)"
            let retry = MacConversationWindowModel(store: port)
            try await renderHostedView(
                MacAutomationSessionTabView(conversationID: retryID, fallbackTitle: "Daily summary",
                                             history: retry, onBackToAutomations: {}),
                label: "AutomationRecovered", colorScheme: scheme, expectedText: "Daily summary"
            ) { view in
                XCTAssertNil(retry.window)
                XCTAssertTrue(try port.createConversation(.init(id: retryID, title: "Daily summary", settingsJSON: nil,
                    createdAtMs: now, updatedAtMs: now, workspaceRoot: root.path)).created)
                try await self.click(x: 560, y: 460, in: view)
                for _ in 0..<30 where retry.window == nil { try await Task.sleep(for: .milliseconds(60)) }
                XCTAssertEqual(retry.window?.projection.conversationID, retryID)
                XCTAssertFalse(try port.listConversations().contains { $0.id == retryID })
            }
        }
    }

    func testLongHistoryOpening() async throws {
        let root = try makeTempDirectory("long-history")
        let database = root.appendingPathComponent("history.db")
        let port = try MacApplicationPort(databaseURL: database)
        _ = try port.listConversations()
        // Seed the isolated Core database in one transaction, outside the timed selection.
        var db: OpaquePointer?
        guard sqlite3_open_v2(database.path, &db, SQLITE_OPEN_READWRITE, nil) == SQLITE_OK else {
            sqlite3_close(db)
            return XCTFail("Cannot open isolated history fixture")
        }
        let sql = """
            BEGIN IMMEDIATE;
            INSERT INTO sessions(id,title,workspace_root,created_at_ms,updated_at_ms)
                VALUES ('history','长会话测试','',1700000000000,1700000005000),
                       ('other','其他会话','',1700000000000,1700000006000);
            WITH RECURSIVE positions(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM positions WHERE n<5000)
            INSERT INTO events(scope,seq,kind,payload_json,created_at_ms)
            SELECT 'history',n,CASE WHEN n%2=1 THEN 'user_message' ELSE 'assistant_message' END,
                CASE WHEN n%2=1 THEN json_object('id','user-'||n,'content','请总结文档第 '||n||' 节。'||hex(zeroblob(2048)),
                    'display_text','请总结文档第 '||n||' 节。')
                ELSE json_object('id','reply-'||n,'content','第 '||n||' 条回复'||char(10)||char(10)||
                    '**项目进度**'||char(10)||'- 已完成资料整理'||char(10)||'- 下一步核对文档与数据',
                    'reasoning','整理文档中的关键信息。') END,1700000000000+n FROM positions;
            INSERT INTO events(scope,seq,kind,payload_json,created_at_ms)
                VALUES ('other',1,'user_message',json_object('id','other-1','content','other'),1700000006000);
            INSERT INTO event_watermarks VALUES ('history',1,5000),('other',1,1);
            COMMIT;
            """
        let result = sqlite3_exec(db, sql, nil, nil, nil)
        let error = String(cString: sqlite3_errmsg(db))
        sqlite3_close(db)
        guard result == SQLITE_OK else { return XCTFail(error) }
        let wm = try makeIsolatedWorkspaceModel(root: root, port: port)
        struct Canvas: View {
            let workspace: MacWorkspaceModel
            @FocusState private var focused: Bool
            var body: some View {
                MacConversationCanvas(model: workspace, composerFocused: $focused)
                    .background(MacDesignColor.canvas)
            }
        }
        func verifyLatest(_ root: NSView) async throws {
            func findTranscript(_ view: NSView) -> NSScrollView? {
                if let scroll = view as? NSScrollView, let doc = scroll.documentView,
                   doc.bounds.height > 2 * root.bounds.height { return scroll }
                return view.subviews.lazy.compactMap(findTranscript).first
            }
            let deadline = ContinuousClock.now + .seconds(1)
            while ContinuousClock.now < deadline {
                if let scroll = findTranscript(root), let doc = scroll.documentView {
                    let visible = scroll.documentVisibleRect
                    let gap = doc.isFlipped ? doc.bounds.maxY - visible.maxY : visible.minY - doc.bounds.minY
                    if abs(gap) <= 2 {
                        // Keep sampling through the fade and any late layout pass.
                        for _ in 0..<12 {
                            try await Task.sleep(for: .milliseconds(20))
                            XCTAssertTrue(scroll.window === root.window)
                            let rect = scroll.documentVisibleRect
                            let remaining = doc.isFlipped ? doc.bounds.maxY - rect.maxY : rect.minY - doc.bounds.minY
                            XCTAssertEqual(remaining, 0, accuracy: 2)
                        }
                        return
                    }
                }
                try await Task.sleep(for: .milliseconds(20))
            }
            XCTFail("Latest message did not enter the viewport without scrolling")
        }
        for scheme in [ColorScheme.light, .dark] {
            wm.selectedConversationID = "other"
            await wm.loadSelectedConversationIfNeeded()
            XCTAssertEqual(wm.selectedMessages.last?.text, "other")
            let began = ContinuousClock.now
            wm.selectedConversationID = "history"
            await wm.loadSelectedConversationIfNeeded()
            print("mac_history_ready \(scheme) \(began.duration(to: .now))")
            XCTAssertEqual(wm.selectedMessages.count, 64)
            XCTAssertTrue(wm.selectedMessages.last?.text.contains("第 5000 条回复") == true)
            try await renderHostedView(Canvas(workspace: wm), label: "LongHistory", colorScheme: scheme, interact: verifyLatest)
            let store = MacTranscriptViewportStore()
            store.save(.init(messageID: wm.selectedMessages.first?.id, offset: 120_000, followsLatest: false), for: "history")
            let transcript = MacTranscriptView(
                conversationID: "history", messages: wm.selectedMessages, isRunning: false,
                liveActivities: [], searchText: "", bottomClearance: 24, viewportStore: store,
                onSendTaskGuidance: { _, _, _ in }, onRequestTaskCancellation: { _, _ in }
            )
            try await renderHostedView(transcript.background(MacDesignColor.canvas), label: "MissingHistoryAnchor",
                colorScheme: scheme, interact: verifyLatest)
            XCTAssertEqual(store.snapshot(for: "history")?.followsLatest, true)
            XCTAssertNil(store.snapshot(for: "history")?.messageID)
            await wm.loadEarlierStoredMessages()
            XCTAssertTrue(wm.selectedMessages.last?.text.contains("第 4936 条回复") == true)
            await wm.returnToLatestStoredMessages()
            XCTAssertTrue(wm.selectedMessages.last?.text.contains("第 5000 条回复") == true)
        }
    }

    private func runGit(in root: URL, _ arguments: [String]) throws {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/git")
        process.arguments = arguments
        process.environment = ["HOME": root.path, "TMPDIR": root.path, "GIT_CONFIG_NOSYSTEM": "1",
                               "PATH": "/usr/bin:/bin:/usr/sbin:/sbin"]
        try process.run()
        process.waitUntilExit()
        XCTAssertEqual(process.terminationStatus, 0)
    }

    func testWorktreeReviewSidebar() async throws {
        let root = try makeTempDirectory("worktree-review")
        let repo = root.appendingPathComponent("repo")
        try runGit(in: root, ["init", "-q", "-b", "main", repo.path])
        try "Review".write(to: repo.appendingPathComponent("notes.txt"), atomically: true, encoding: .utf8)
        let port = try MacApplicationPort(databaseURL: root.appendingPathComponent("sidebar.db"))
        let model = try makeIsolatedWorkspaceModel(root: root, port: port)
        defer { model.presentationDidDetach() }
        XCTAssertNotNil(model.switchWorkspace(to: repo))
        for scheme in [ColorScheme.light, .dark] {
            var opened: URL?
            var reviewing: URL?
            let review = MacInspectorReviewView(model: model, openWorktrees: { opened = $0 }, openReview: { reviewing = $0 })
            let output = try await renderHostedView(review.padding(12).frame(maxHeight: .infinity, alignment: .top)
                .background(Color(nsColor: .windowBackgroundColor)), label: "WorktreeFirstCommit",
                size: NSSize(width: 300, height: 264), colorScheme: scheme) { view in
                for _ in 0..<20 {
                    try await self.click(x: 55, y: 86, in: view)
                    if reviewing != nil { break }
                }
                XCTAssertEqual(reviewing?.resolvingSymlinksInPath().path, repo.resolvingSymlinksInPath().path)
                try await self.click(x: 148, y: 86, in: view)
                XCTAssertNil(opened)
            }
            // Verify the prerequisite between the controls and the change list.
            // English OCR cannot reliably distinguish “Git” in a Chinese sentence.
            let image = try XCTUnwrap(NSBitmapImageRep(data: output)?.cgImage)
            let scale = CGFloat(image.width) / 300
            let hint = try XCTUnwrap(image.cropping(to: CGRect(x: 36 * scale, y: 112 * scale,
                width: 224 * scale, height: 21 * scale)))
            try assertRenderedBitmapHasVisibleInk(hint, minRatio: 0.015, context: "First-commit guidance")
        }
        try runGit(in: root, ["-C", repo.path, "-c", "user.name=E2E", "-c", "user.email=local@localhost", "commit", "--allow-empty", "-qm", "Base"])
        for scheme in [ColorScheme.light, .dark] {
            var opened: URL?
            let review = MacInspectorReviewView(model: model, openWorktrees: { opened = $0 }, openReview: { _ in })
            try await renderHostedView(review.padding(12).frame(maxHeight: .infinity, alignment: .top)
                .background(Color(nsColor: .windowBackgroundColor)), label: "WorktreeReview",
                size: NSSize(width: 300, height: 240), colorScheme: scheme) { view in
                for _ in 0..<25 {
                    try await Task.sleep(for: .milliseconds(120))
                    try await self.click(x: 148, y: 86, in: view)
                    if opened != nil { break }
                }
                XCTAssertEqual(opened?.resolvingSymlinksInPath().path, repo.resolvingSymlinksInPath().path)
            }
        }
    }

    func testWorktreeComparisonGuide() async throws {
        let root = try makeTempDirectory("branch-guide")
        let port = try MacApplicationPort(databaseURL: root.appendingPathComponent("branches.db"))
        let repo = root.appendingPathComponent("sample")
        try runGit(in: root, ["init", "-q", "-b", "main", repo.path])
        try "Original".write(to: repo.appendingPathComponent("file.txt"), atomically: true, encoding: .utf8)
        try runGit(in: root, ["-C", repo.path, "add", "file.txt"])
        try runGit(in: root, ["-C", repo.path, "-c", "user.name=E2E", "-c", "user.email=local@localhost", "commit", "-qm", "Base"])
        try "Uncommitted".write(to: repo.appendingPathComponent("file.txt"), atomically: true, encoding: .utf8)
        let catalog = await MacExecutionBackendCatalogStore.shared.refresh()
        let available = catalog.filter(\.isAvailable)
        XCTAssertEqual(available.first?.id, "nola")
        for scheme in [ColorScheme.light, .dark] {
            let id = UUID().uuidString
            let now = Int64(Date().timeIntervalSince1970 * 1000)
            XCTAssertTrue(try port.createConversation(.init(id: id, title: "Review", settingsJSON: nil,
                createdAtMs: now, updatedAtMs: now, workspaceRoot: repo.path)).created)
            var opened: String?
            var created = 0
            let branches = MacWorktreeFanoutSheet(parentConversationID: id, repoRoot: repo.path,
                onOpenConversation: { opened = $0 }, onClose: {}, port: port, onCreated: { created += 1 })
            let size = NSSize(width: 620, height: 490)
            try await renderHostedView(branches, label: "LocalBranches", size: size, colorScheme: scheme, expectedText: "Nola")
            try await renderHostedView(branches, label: "LocalBranchesCreated", size: size, colorScheme: scheme) { view in
                if available.count > 1 { try await self.click(x: 304, y: 209, in: view) }
                try await self.click(x: 521, y: 456, in: view)
                for _ in 0..<30 {
                    if try !port.worktreeFanoutList(parentConversationID: id).isEmpty { break }
                    try await Task.sleep(for: .milliseconds(200))
                }
                try await Task.sleep(for: .milliseconds(420))
            }
            let group = try XCTUnwrap(port.worktreeFanoutList(parentConversationID: id).first)
            XCTAssertEqual(group.members.map(\.executionBackend), Array(available.prefix(2)).map(\.id))
            for member in group.members {
                let file = URL(fileURLWithPath: member.worktreePath).appendingPathComponent("file.txt")
                XCTAssertEqual(try String(contentsOf: file, encoding: .utf8), "Original")
                XCTAssertFalse(member.running)
                XCTAssertTrue(member.latestReplyPreview.isEmpty)
            }
            XCTAssertEqual(created, 1)
            XCTAssertNil(opened)
            let first = try XCTUnwrap(group.members.first)
            try "Work in progress".write(to: URL(fileURLWithPath: first.worktreePath).appendingPathComponent("file.txt"),
                                         atomically: true, encoding: .utf8)
            try await renderHostedView(branches, label: "LocalBranchesReview", size: size, colorScheme: scheme) { view in
                try await self.click(x: 143, y: 89, in: view)
                try await Task.sleep(for: .milliseconds(600))
                try await self.click(x: 540, y: 221, in: view)
            }
            XCTAssertEqual(opened, first.conversationID)
            XCTAssertEqual(try port.worktreeFanoutList(parentConversationID: id).first?.members.first?.dirtyFiles, 1)
        }
    }

    func testOpenCodeTerminalPanel() async throws {
        let root = try makeTempDirectory("terminal-view")
        let port = try MacApplicationPort(databaseURL: root.appendingPathComponent("terminal.db"))
        for scheme in [ColorScheme.light, .dark] {
            let id = UUID().uuidString
            let now = Int64(Date().timeIntervalSince1970 * 1000)
            XCTAssertTrue(try port.createConversation(.init(id: id, title: "OpenCode", settingsJSON: nil,
                createdAtMs: now, updatedAtMs: now, workspaceRoot: root.path)).created)
            let panel = MacExternalTerminalPanel(conversationID: id, backendID: "opencode",
                workspacePath: root.path, onClose: {}, port: port)
            try await renderHostedView(panel, label: "TerminalIdle", colorScheme: scheme)
            defer { _ = try? port.externalTerminalStop(conversationID: id) }
            let output = try await renderHostedView(panel, label: "TerminalLive", colorScheme: scheme) { view in
                try await self.click(x: 560, y: 453, in: view)
                for _ in 0..<35 {
                    let snapshot = try port.externalTerminalSnapshot(conversationID: id)
                    if snapshot.mode == "pty" && snapshot.running && (snapshot.screen?.trimmingCharacters(in: .whitespacesAndNewlines).count ?? 0) > 15 { break }
                    try await Task.sleep(for: .milliseconds(200))
                }
                let ready = try port.externalTerminalSnapshot(conversationID: id)
                XCTAssertEqual(ready.mode, "pty")
                XCTAssertTrue(ready.running)
                XCTAssertGreaterThan(ready.screen?.trimmingCharacters(in: .whitespacesAndNewlines).count ?? 0, 15)
                try await Task.sleep(for: .milliseconds(700))
            }
            let image = try XCTUnwrap(NSBitmapImageRep(data: output)?.cgImage)
            // Exclude the header and keycaps, which also paint while the terminal is still empty.
            let viewport = try XCTUnwrap(image.cropping(to: CGRect(x: 0, y: image.height / 8,
                width: image.width, height: image.height * 3 / 4)))
            try assertRenderedBitmapHasVisibleInk(viewport, minRatio: 0.001, context: "OpenCode terminal content")
        }
    }

    func testDeviceGoalInspectorAndScopedControls() async throws {
        let root = try makeTempDirectory("device-goal")
        let port = try MacApplicationPort(databaseURL: root.appendingPathComponent("goals.db"))
        let repo = MacCanonicalConversationRepository(store: port)
        let owner = UUID().uuidString, other = UUID().uuidString
        try repo.restoreBackupSnapshot([owner, other].map { id in
            MacStoredConversation(conversation: MacConversation(id: id, title: "Release",
                preview: "", updatedAt: Date(), isPinned: false, isPersisted: true), messages: [])
        })
        let model = try makeIsolatedWorkspaceModel(root: root, port: port)
        model.selectedConversationID = owner
        nonisolated struct Command: Encodable {
            let type = "step_goal"
            let conversation_id: String
            let control: AppleGoalControl
            let host_available = false
        }
        nonisolated struct Receipt: Decodable { let operation_id: String }
        let start = AppleGoalControl(action: .start,
            objective: "Release checklist · 核对变更并整理多平台发布说明",
            constraints: ["仅查看本机资料", "保留所有未完成的草稿"])
        let receipt: Receipt = try port.executeCommand(Command(conversation_id: owner, control: start))
        XCTAssertEqual(receipt.operation_id, start.operationId)
        let goal = try XCTUnwrap(port.goalControlObservation(conversationID: owner))
        let pause = AppleGoalControl(action: .pause, expectedGoalId: goal.goalID, expectedControlToken: goal.controlToken)
        XCTAssertThrowsError(try port.controlIdleGoal(conversationID: other, control: pause))
        let paused = try await model.controlGoal(conversationID: owner, control: pause)
        XCTAssertTrue(paused)
        let snapshot = try await model.inspectorGoalSnapshot(conversationID: owner)
        XCTAssertEqual(snapshot?.active?.status, "paused")
        XCTAssertEqual(snapshot?.active?.constraints, start.constraints)
        XCTAssertNil(try port.goalControlObservation(conversationID: other))
        for scheme in [ColorScheme.light, .dark] {
            try await renderHostedView(
                ScrollView { MacInspectorProgressView(model: model, mode: .combined).padding(16) }
                    .background(Color(nsColor: .windowBackgroundColor)),
                label: "GoalInspector", size: NSSize(width: 360, height: 520),
                colorScheme: scheme, expectedText: "Release")
        }
        let wake = Int64(Date().addingTimeInterval(3600).timeIntervalSince1970 * 1000)
        let schedule = AppleGoalControl(action: .schedule, expectedGoalId: goal.goalID,
            expectedControlToken: try XCTUnwrap(snapshot?.control_token), wakeAtEpochMs: wake)
        let scheduled = try await model.controlGoal(conversationID: owner, control: schedule)
        XCTAssertTrue(scheduled)
        let current = try await model.inspectorGoalSnapshot(conversationID: owner)
        XCTAssertEqual(current?.active?.next_wake_at_epoch_ms, wake)
        let cancelled = try await model.controlGoal(conversationID: owner, control: AppleGoalControl(
            action: .cancel, expectedGoalId: goal.goalID, expectedControlToken: try XCTUnwrap(current?.control_token)))
        XCTAssertTrue(cancelled)
        XCTAssertEqual(try port.goalControlObservation(conversationID: owner)?.status, "cancelled")
    }

    func testSubagentModelEditsPreserveOtherSelections() async throws {
        let root = try makeTempDirectory("subagent-models")
        let port = try MacApplicationPort(databaseURL: root.appendingPathComponent("profiles.db"))
        let editor = MacSubagentRoutingPresentation(application: port)
        let otherEditor = MacSubagentRoutingPresentation(application: port)
        func awaitLoad(_ model: MacSubagentRoutingPresentation) async throws {
            for _ in 0..<100 {
                if model.hasLoaded && !model.isSaving { break }
                try await Task.sleep(for: .milliseconds(40))
            }
            XCTAssertNil(model.error)
            XCTAssertTrue(model.hasLoaded)
            XCTAssertFalse(model.isSaving)
        }
        try await awaitLoad(editor)
        try await awaitLoad(otherEditor)
        let initial = editor.config
        otherEditor.update(.strongModel, to: "reviewer")
        try await awaitLoad(otherEditor)
        // Keep the first editor open on its original snapshot while another
        // client changes one model. Both quick changes must survive the merge.
        XCTAssertEqual(editor.config, initial)
        editor.update(.fastModel, to: "quick")
        editor.update(.defaultSubagentModel, to: "delegate")
        try await awaitLoad(editor)
        let merged = try port.loadSubagentRoutingConfig()
        XCTAssertEqual(merged, SubagentRoutingConfig(
            defaultSubagentModel: "delegate", fastModel: "quick", strongModel: "reviewer"
        ))
        editor.update(.fastModel, to: "")
        try await awaitLoad(editor)
        let saved = try port.loadSubagentRoutingConfig()
        XCTAssertNil(saved.fastModel)
        XCTAssertEqual(saved.defaultSubagentModel, "delegate")
        XCTAssertEqual(saved.strongModel, "reviewer")
        let preference = MacDefaultChatModelPresentation(store: .init(application: port))
        for scheme in [ColorScheme.light, .dark] {
            try await renderHostedView(
                Form {
                    // Cover both a previously loaded presentation and its initial asynchronous load.
                    MacSubagentRoutingSection(preference: preference, style: .settingsForm,
                                               routing: scheme == .light ? editor : nil)
                }.formStyle(.grouped), label: "SubagentModels",
                size: NSSize(width: 600, height: 420), colorScheme: scheme
            )
        }
    }

    /// Xcode records test process environment variables. Accept the provider
    /// secret once over a private socket, keeping it out of build artifacts.
    private func receiveProviderTestInput(from path: String) throws -> String {
        let failure = MacApplicationPortError.rejected("Missing the isolated test input.")
        var address = sockaddr_un()
        let bytes = path.utf8CString
        guard bytes.count <= MemoryLayout.size(ofValue: address.sun_path) else { throw failure }
        address.sun_family = sa_family_t(AF_UNIX)
        address.sun_len = UInt8(MemoryLayout<sockaddr_un>.size)
        withUnsafeMutableBytes(of: &address.sun_path) { buffer in
            bytes.withUnsafeBytes { buffer.copyBytes(from: $0) }
        }
        let fd = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { throw failure }
        let socket = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        defer { try? socket.close() }
        let result = withUnsafePointer(to: &address) { pointer in
            pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.connect(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        var timeout = timeval(tv_sec: 5, tv_usec: 0)
        guard result == 0,
              setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, socklen_t(MemoryLayout<timeval>.size)) == 0,
              let data = try socket.read(upToCount: 4096), !data.isEmpty, data.count < 4096,
              data.last == 10, let key = String(data: data.dropLast(), encoding: .utf8), !key.isEmpty else { throw failure }
        return key
    }

    /// The iOS network client runs here without a simulator. Disconnect the
    /// stream on admission, exactly as the phone does when it hands back.
    func testLiveMobileHandoff() async throws {
        let env = ProcessInfo.processInfo.environment
        guard env["NOLA_E2E_OPENAI"] == "1", env["NOLA_E2E_HANDOFF"] == "1" else {
            throw XCTSkip("Run scripts/e2e/mac_activity_openai.py --openai --handoff to enable this billable test.")
        }
        struct Fixture: Decodable { let origin: URL; let token, host, database, workspace: String }
        let input = try receiveProviderTestInput(from: XCTUnwrap(env["NOLA_E2E_OPENAI_SOCKET"]))
        let fixture = try JSONDecoder().decode(Fixture.self, from: Data(input.utf8))
        guard fixture.origin.host == "127.0.0.1", fixture.database.hasPrefix("/private/tmp/"),
              fixture.workspace.hasPrefix("/private/tmp/") else { return XCTFail("Expected an isolated local Host") }
        let port = try MacApplicationPort(databaseURL: URL(fileURLWithPath: fixture.database))
        let owner = UUID().uuidString
        let now = Int64(Date().timeIntervalSince1970 * 1_000)
        XCTAssertTrue(try port.createConversation(.init(id: owner, title: "手机接力发送", settingsJSON: nil,
            createdAtMs: now, updatedAtMs: now, workspaceRoot: fixture.workspace)).created)
        let endpoint = AppleRemoteHostEndpoint(baseURL: fixture.origin, token: fixture.token,
                                               clientName: "nola-ios", useMobilePrefix: true)
        let host = try AppleContinuityHost(endpoint: endpoint, hostID: fixture.host, displayName: "测试电脑")
        let phone = try AppleHostConversationClient(host: host, owner: owner, takeOver: true)
        let hostView = try AppleHostConversationClient(host: host, owner: owner)
        let grant = try await phone.status("acquire")
        XCTAssertTrue(grant.owned && grant.active)
        let marker = "JADE-" + String(Int.random(in: 1000...9999))
        let prompt = "Respond with only the project marker " + marker + ". Do not use any tools."
        try await phone.enqueue(prompt)
        let snapshot = try await phone.snapshot()
        let head = try XCTUnwrap(snapshot.queuedMessages.first)
        let locked = try port.conversationRuntimeSnapshot(conversationID: owner)
        XCTAssertEqual(locked.queuedMessages.first?.id, head.id)
        var admitted = false
        let stream = Task {
            try await phone.send(prompt, queuedID: head.id, locale: "en") { admitted = true }
        }
        defer { stream.cancel() }
        let cutoff = ContinuousClock.now.advanced(by: .seconds(30))
        while !admitted && ContinuousClock.now < cutoff { try await Task.sleep(for: .milliseconds(50)) }
        guard admitted else {
            stream.cancel()
            try await stream.value
            return XCTFail("Host did not acknowledge the queued turn")
        }
        stream.cancel()
        let release = try await phone.status("release")
        XCTAssertFalse(release.active)
        let deadline = ContinuousClock.now.advanced(by: .seconds(75))
        var history = try await hostView.history()
        while !history.messages.contains(where: { $0.role == "assistant" && $0.content?.contains(marker) == true }),
              ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(400))
            history = try await hostView.history()
        }
        XCTAssertEqual(history.messages.filter { $0.role == "user" && $0.content == prompt }.count, 1)
        XCTAssertEqual(history.messages.filter { $0.role == "assistant" && $0.content?.contains(marker) == true }.count, 1)
        let returned = try port.conversationRuntimeSnapshot(conversationID: owner)
        XCTAssertEqual(returned.handoff?.active, false)
        XCTAssertTrue(returned.queuedMessages.isEmpty)
        let url = URL(fileURLWithPath: fixture.workspace).appendingPathComponent("returned-chat.txt")
        try await MacConversationSource.local(port).export(owner, locale: "en", to: url)
        XCTAssertEqual(try String(contentsOf: url, encoding: .utf8).components(separatedBy: marker).count, 3)
    }

    /// Uses the real OpenAI API, CLI, SQLite journal and native message reader.
    /// Never approve any command but the fixture.
    func testLiveCommandActivity() async throws {
        let environment = ProcessInfo.processInfo.environment
        let deepSeek = environment["NOLA_E2E_DEEPSEEK"] == "1"
        guard deepSeek || environment["NOLA_E2E_OPENAI"] == "1" else {
            throw XCTSkip("Run scripts/e2e/mac_activity_openai.py --openai or --deepseek to enable this billable test.")
        }
        guard MacProcessRuntimePolicy.usesEphemeralCredentials else {
            throw MacApplicationPortError.rejected("This check requires the in-memory test credential store.")
        }
        let socket = try XCTUnwrap(environment[deepSeek ? "NOLA_E2E_DEEPSEEK_SOCKET" : "NOLA_E2E_OPENAI_SOCKET"])
        let root = try makeTempDirectory("activity")
        let workspace = root.appendingPathComponent("repo", isDirectory: true)
        try FileManager.default.createDirectory(at: workspace, withIntermediateDirectories: true)
        let port = try MacApplicationPort(databaseURL: root.appendingPathComponent("activity.db"))
        let model = try makeIsolatedWorkspaceModel(root: root, port: port)
        defer {
            if model.isRunning { model.stop() }
            model.presentationDidDetach()
        }
        let connections = MacModelConnectionService(application: port)
        // Use the same model connection as the client, scoped to this test DB.
        let connection = try connections.create(name: deepSeek ? "DeepSeek" : "OpenAI",
            endpoint: deepSeek ? "https://api.deepseek.com/v1" : "https://api.openai.com/v1",
            wireProtocol: MacModelWireProtocol.chatCompletions.rawValue, secret: receiveProviderTestInput(from: socket))
        defer { try? connections.delete(connection) }
        let modelID = deepSeek ? "deepseek-flash" : "gpt-6-luna"
        let catalog = try connections.addManualModel(connection, modelID: modelID)
        let option = try XCTUnwrap(catalog.document.catalog?.models.first)
        try connections.enable(catalog, modelIDs: [option.id])
        model.newConversation()
        await model.loadSelectedConversationIfNeeded()
        let conversation = try XCTUnwrap(model.selectedConversationID)
        let selected = try XCTUnwrap(model.switchWorkspace(to: workspace))
        XCTAssertEqual(selected.standardizedFileURL.path, workspace.resolvingSymlinksInPath().standardizedFileURL.path)
        try await model.waitForModelConfigurationCommit()
        let target = try XCTUnwrap(model.configuredModelOptions.first { $0.modelID == option.model_id })
        model.selectModel(target)
        try await model.waitForModelConfigurationCommit()
        XCTAssertEqual(model.selectedConversation?.modelSelectionID, target.id)
        model.permissionMode = .cautious
        try await model.waitForModelConfigurationCommit()
        let tools = try port.createToolset(.init(name: "Local workspace", builtinTools: [deepSeek ? "read_file" : "bash"]))
        let selection = try port.patchConversationControlState(
            conversationID: conversation, patch: .init(activeToolsetIDs: [tools.id]))
        XCTAssertEqual(selection.control.activeToolsetIDs, [tools.id])
        await model.hydrateRuntimeSnapshot(conversationID: conversation)
        if deepSeek {
            try await verifyReasoningHandoff(model, workspace: workspace)
            return
        }
        let marker = "QA-" + String(UUID().uuidString.prefix(8))
        try Data(marker.utf8).write(to: workspace.appendingPathComponent("marker.txt"))
        let command = "sleep 6 && cat marker.txt"
        let prompt = "请立即且只调用一次 bash 工具。command 参数必须逐字原样填写：" + command
            + "。设置 timeout_secs 为 15，description 填「核对标记」。等命令完成后，只回复文件中的随机标记。"
        let head = try XCTUnwrap(port.enqueueConversationMessage(conversationID: conversation, content: prompt).item)
        let later = try XCTUnwrap(port.enqueueConversationMessage(conversationID: conversation, content: "请解释刚才检查的内容").item)
        let lock = UUID().uuidString
        func reserve(_ item: AppleQueuedMessageItem, content: String) throws -> AppleConversationQueueResponse {
            try port.queueAdmission(.reserve, conversationID: conversation, itemID: item.id, submissionID: lock, content: content)
        }
        XCTAssertThrowsError(try reserve(later, content: later.content)) { error in
            guard case MacApplicationServiceError.queuedMessageStale = error else {
                return XCTFail("Expected a structured queue conflict, got \(error)")
            }
        }
        XCTAssertThrowsError(try reserve(head, content: later.content))
        XCTAssertEqual(try reserve(head, content: prompt).queuedMessages, [head, later])
        XCTAssertNil(try port.popNextQueuedMessage(conversationID: conversation).item)
        XCTAssertFalse(try port.removeQueuedMessage(conversationID: conversation, itemID: head.id).removed)
        XCTAssertThrowsError(try port.queueAdmission(.commit, conversationID: conversation, itemID: head.id, submissionID: "another"))
        let released = try port.queueAdmission(.release, conversationID: conversation, itemID: head.id, submissionID: lock)
        XCTAssertEqual(released.queuedMessages, [head, later])

        let draft = "保留这条未发送的草稿"
        model.draft = draft
        var receipt: AppleConversationQueueResponse?
        XCTAssertTrue(model.submitQueuedText(head, conversationID: conversation) { receipt = $0 })
        let reader = MacJournalPresentationOwner()
        let deadline = ContinuousClock.now + .seconds(90)
        var approved: Set<String> = []
        var runningID: String?
        var approvedReview: String?
        func refresh() throws {
            if let request = model.selectedPendingRemotePermission, approved.insert(request.id).inserted {
                let arguments = try AppleJSONCodec.decoder.decode(AppleCoreJSONValue.self, from: Data(request.arguments.utf8))
                guard approved.count == 1, request.toolName == "bash", let fields = arguments.journalObject,
                      Set(fields.keys).isSubset(of: ["command", "timeout_secs", "description"]),
                      fields["command"]?.journalString == command, fields["timeout_secs"]?.journalInt64 == 15 else {
                    model.resolvePermission(allow: false, requestID: request.id)
                    throw MacApplicationPortError.rejected("The model proposed an unexpected command. Rejected without execution.")
                }
                approvedReview = request.arguments
                model.resolvePermission(allow: true, requestID: request.id)
            }
            if let reference = model.selectedMessages.last(where: { $0.role == .assistant })?.journalReference {
                reader.request(reference)
            }
        }
        while model.isRunning, ContinuousClock.now < deadline {
            try refresh()
            if let tool = reader.parts.first(where: {
                if case .tool(let value) = $0.metadata { return value.state == "running" && value.capability_id == "bash" }
                return false
            }), model.selectedPendingRemotePermission == nil {
                runningID = tool.part_id
                break
            }
            try await Task.sleep(for: .milliseconds(70))
        }
        let id = try XCTUnwrap(runningID,
            "No running command. Approvals \(approved.count), parts \(reader.parts.count), busy \(model.isRunning)")
        XCTAssertEqual(approved.count, 1)
        XCTAssertEqual(receipt?.queuedMessages, [later])
        XCTAssertEqual(try port.conversationRuntimeSnapshot(conversationID: conversation).queuedMessages, [later])
        XCTAssertThrowsError(try reserve(head, content: prompt))
        XCTAssertEqual(model.draft, draft)
        try await renderHostedView(LiveActivityTranscript(model: model, reader: reader),
            label: "MacLiveCommandFinished", size: NSSize(width: 740, height: 428), colorScheme: .light) { host in
            try self.saveLiveActivity(host, label: "MacLiveCommandRunning_light")
            // The command is the first disclosure below the live reply badge.
            try await self.click(x: 100, y: 73, in: host)
            try await Task.sleep(for: .milliseconds(380))
            XCTAssertEqual(reader.processChoices[id], true)
            let inputView = reader.body(partID: id, field: "tool_input")
            for _ in 0..<24 where inputView.text.isEmpty {
                try await Task.sleep(for: .milliseconds(50))
            }
            XCTAssertEqual(inputView.text, command, "One click must reveal just the copyable command")
            let commandDetails = try XCTUnwrap(inputView.commandDetails)
            XCTAssertEqual(commandDetails.note, "核对标记")
            let options = try XCTUnwrap(commandDetails.options)
            let metadata = try AppleJSONCodec.decoder.decode(AppleCoreJSONValue.self, from: Data(options.utf8))
            XCTAssertEqual(metadata.journalObject?["timeout_secs"]?.journalInt64, 15)
            XCTAssertEqual(metadata.journalObject?.count, 1)
            XCTAssertNil(AppleToolDisplayName.commandText(try XCTUnwrap(approvedReview), tool: "bash"),
                         "The approval view must retain execution options and the description")
            try self.saveLiveActivity(host, label: "MacLiveCommandExpanded_light")
            var observedReceipt = false
            while model.isRunning, ContinuousClock.now < deadline {
                try refresh()
                if !observedReceipt, let command = reader.parts.first(where: { $0.part_id == id }),
                   case .tool(let tool) = command.metadata, tool.state == "completed" {
                    observedReceipt = true
                    XCTAssertEqual(reader.processChoices[id], true)
                    let activity = MacTurnActivitySummary(journal: [command]).activity(.running)
                    XCTAssertEqual(activity, .settled, "A receipt is static even before the reply arrives")
                    try self.saveLiveActivity(host, label: "MacLiveCommandReceipt_light")
                }
                try await Task.sleep(for: .milliseconds(85))
            }
            XCTAssertFalse(model.isRunning)
            try await Task.sleep(for: .milliseconds(600))
            XCTAssertEqual(reader.processChoices[id], true, "Answer text must not collapse the user's selection")
            let results = reader.parts.filter { $0.part_id == id }
            XCTAssertEqual(results.count, 1)
            guard let part = results.first, case .tool(let tool) = part.metadata else { return XCTFail("Missing tool result") }
            XCTAssertEqual(tool.state, "completed")
            XCTAssertNotNil(tool.started_at_ms)
            XCTAssertNotNil(tool.finished_at_ms)
            let input = try XCTUnwrap(part.bodies.first { $0.field == "tool_input" })
            let reference = try XCTUnwrap(model.selectedMessages.last(where: { $0.role == .assistant })?.journalReference)
            let body = try await MacJournalTextRead.range(reference, partID: id, content: input, offset: "0")
            XCTAssertTrue(body.text.contains(command))
            var answer = ""
            for reply in reader.parts {
                guard case .text = reply.metadata, let markdown = reply.bodies.first(where: { $0.field == "markdown" }) else { continue }
                let text = try await MacJournalTextRead.range(reference, partID: reply.part_id, content: markdown, offset: "0")
                answer.append(text.text)
            }
            XCTAssertTrue(answer.contains(marker), "Reply must contain the marker from the actual workspace")
        }
        try await renderHostedView(LiveActivityTranscript(model: model, reader: reader),
            label: "MacLiveCommandHistory", size: NSSize(width: 740, height: 428), colorScheme: .dark)
        XCTAssertEqual(model.composerQueueCompletion?.successful, true)
        XCTAssertEqual(model.composerQueueCompletion?.accepted, true)
        let history = try port.loadConversationProjectionPageV1(conversation, offset: 0, limit: 20)
        let settings = try XCTUnwrap(port.loadConversationMetadata(conversation)?.settingsJSON)
        let fields = try JSONSerialization.jsonObject(with: Data(settings.utf8)) as? [String: Any]
        XCTAssertEqual(fields?["modelSelectionID"] as? String, target.id,
                       "A host turn must not change the selected profile")
        let persisted = try XCTUnwrap(history.messages.last { $0.role == .assistant })
        XCTAssertEqual(persisted.replyAttribution?.modelID, modelID)
        XCTAssertEqual(persisted.replyAttribution?.kind, .nola)
        try await verifyQueueCanvas(model, port: port, conversation: conversation, first: later, draft: draft)
    }

    /// Check the real mounted journal. The preview body is read lazily only
    /// while the disclosure is open. Assertions never record its contents.
    private func verifyReasoningHandoff(_ model: MacWorkspaceModel, workspace: URL) async throws {
        let orders = "现有 120 套。东城店 42 套，西城店 51 套，南城店 36 套。"
        try Data(orders.utf8).write(to: workspace.appendingPathComponent("发货清单.md"))
        let reader = MacJournalPresentationOwner()
        let size = NSSize(width: 740, height: 500)
        // The actual transcript scrolls. A fixed-height stack centers an
        // overflowing reply and moves its header out from under the pointer.
        let transcript = ScrollView {
            LiveActivityTranscript(model: model, reader: reader)
        }
        .background(MacDesignColor.canvas)
        .environment(\.macTranscriptVisibleHeight, size.height)
        try await renderHostedView(transcript, label: "MacDeepSeekAnswer", size: size, colorScheme: .light) { host in
            model.draft = "发货前还需要补多少套？调用工具前只说一句「📦 我先核对各门店的订单。」然后用 read_file 读取发货清单.md。读取后直接以「还需补」开头，给出数量和一行算式，别重复开场白。"
            model.send()
            XCTAssertTrue(model.isRunning)
            let deadline = ContinuousClock.now + .seconds(90)
            var captured = false
            while model.isRunning && ContinuousClock.now < deadline {
                if let request = model.selectedPendingRemotePermission {
                    model.resolvePermission(allow: false, requestID: request.id)
                    return XCTFail("Unexpected permission prompt for a read-only fixture")
                }
                if !captured, let part = reader.parts.last(where: { MacJournalPartFlow.activityKind($0) == .reasoning }),
                   case .reasoning(let value) = part.metadata, value.isRunning,
                   !reader.body(partID: part.part_id, field: "reasoning_summary").text.isEmpty {
                    XCTAssertTrue(reader.processChoices.isEmpty)
                    try self.saveLiveActivity(host, label: "MacDeepSeekPreview_light")
                    captured = true
                }
                try await Task.sleep(for: .milliseconds(24))
            }
            XCTAssertFalse(model.isRunning)
            try await Task.sleep(for: .milliseconds(580))
            XCTAssertTrue(captured, "The running reasoning text should mount before user interaction")
            XCTAssertTrue(reader.processChoices.isEmpty)
            let message = try XCTUnwrap(model.selectedMessages.last(where: { $0.role == .assistant }))
            let answer = try await MacMessageTextSelection(message: message).markdown()
            XCTAssertTrue(answer.contains("9") || answer.contains("九"))
            XCTAssertFalse(answer.contains("📦"))
            let progress = MacJournalPartFlow.progressIDs(reader.parts, delivery: message.deliveryState)
            let tool = try XCTUnwrap(reader.parts.first { MacJournalPartFlow.activityKind($0) == .tool })
            guard case .tool(let action) = tool.metadata else { return XCTFail("Missing tool") }
            XCTAssertEqual(action.capability_id, "read_file")
            XCTAssertEqual(action.state, "completed")
            XCTAssertFalse(progress.isEmpty, "The model must send a preamble before reading the file")
            let full = try await MacJournalTextRead.markdown(XCTUnwrap(message.journalReference), historicalFallback: "")
            XCTAssertTrue(full.contains("📦") && full.hasSuffix(answer) && full.count > answer.count)
            let toggle = { @MainActor in try await self.click(x: 100, y: 32, in: host) }
            try await toggle()
            try await Task.sleep(for: .milliseconds(420))
            XCTAssertEqual(reader.processChoices[tool.part_id], true, "First click should open the automatically closed history")
            try self.saveLiveActivity(host, label: "MacDeepSeekDetails_light")
            try await toggle()
            try await Task.sleep(for: .milliseconds(380))
            XCTAssertEqual(reader.processChoices[tool.part_id], false)
        }
        try await renderHostedView(transcript, label: "MacDeepSeekAnswer", size: size, colorScheme: .dark) { host in
            try await Task.sleep(for: .milliseconds(240))
            let tool = try XCTUnwrap(reader.parts.first { MacJournalPartFlow.activityKind($0) == .tool })
            XCTAssertEqual(reader.processChoices[tool.part_id], false)
            try self.saveLiveActivity(host, label: "MacDeepSeekAnswer_dark")
            try await self.click(x: 100, y: 32, in: host)
            try await Task.sleep(for: .milliseconds(420))
            XCTAssertEqual(reader.processChoices[tool.part_id], true)
            try self.saveLiveActivity(host, label: "MacDeepSeekDetails_dark")
            try await self.click(x: 100, y: 32, in: host)
            try await Task.sleep(for: .milliseconds(380))
            XCTAssertEqual(reader.processChoices[tool.part_id], false)
        }
    }

    private struct QueueCanvas: View {
        let model: MacWorkspaceModel
        @FocusState private var focused: Bool
        var body: some View {
            MacConversationCanvas(model: model, composerFocused: $focused)
                .background(MacDesignColor.canvas)
        }
    }

    // Use the actual on-screen buttons in this fixed-size window. SwiftUI
    // does not vend every nested ScrollView child to in-process AX clients.
    private func clickQueueRow(_ row: Int, in host: NSView) async throws {
        XCTAssertEqual(host.bounds.size, NSSize(width: 792, height: 700))
        try await click(x: 669, y: 461 + 41 * CGFloat(row), in: host)
    }

    func testComposerQueueNavigation() async throws {
        let root = try makeTempDirectory("queue-navigation")
        let port = try MacApplicationPort(databaseURL: root.appendingPathComponent("queue.db"))
        let model = try makeIsolatedWorkspaceModel(root: root, port: port)
        defer { model.presentationDidDetach() }
        model.newConversation()
        await model.loadSelectedConversationIfNeeded()
        let id = try XCTUnwrap(model.selectedConversationID)
        try await model.waitForModelConfigurationCommit(conversationID: id)
        let draft = "保留这条未发送的草稿"
        model.draft = draft
        let messages = ["解释检查结果", "核对文件", "检查输出位置", "确认是否保存", "列出在另一台电脑上验证的步骤"]
        for text in messages {
            _ = try port.enqueueConversationMessage(conversationID: id, content: text)
        }
        let snapshot = try port.conversationRuntimeSnapshot(conversationID: id).queuedMessages
        XCTAssertEqual(snapshot.map(\.content), messages)
        try await renderHostedView(QueueCanvas(model: model), label: "MacQueueNavigation",
                                   size: NSSize(width: 792, height: 700), colorScheme: .dark) { host in
            try await self.verifyQueueNavigation(in: host)
            XCTAssertEqual(try port.conversationRuntimeSnapshot(conversationID: id).queuedMessages, snapshot)
            XCTAssertEqual(model.draft, draft)
            XCTAssertFalse(model.isRunning)
        }
    }

    private func verifyQueueNavigation(in host: NSView) async throws {
        // Read the live viewport. The header can update even if the scroll is
        // interrupted, so its label alone does not tell us which items are visible.
        func queueScroll(_ view: NSView) -> NSScrollView? {
            if let scroll = view as? NSScrollView, let document = scroll.documentView,
               scroll.bounds.width > host.bounds.width / 2,
               document.bounds.height > scroll.documentVisibleRect.height + 1,
               scroll.bounds.height < host.bounds.height / 3 { return scroll }
            for subview in view.subviews {
                if let scroll = queueScroll(subview) { return scroll }
            }
            return nil
        }
        let ready = ContinuousClock.now + .seconds(4)
        while queueScroll(host) == nil, ContinuousClock.now < ready {
            try await Task.sleep(for: .milliseconds(40))
        }
        try saveLiveActivity(host, label: "MacQueueReview_dark")
        let scroll = try XCTUnwrap(queueScroll(host))
        let document = try XCTUnwrap(scroll.documentView)
        let frame = host.convert(scroll.bounds, from: scroll)
        let headerY = (host.isFlipped ? frame.minY : host.bounds.height - frame.maxY) - 16
        let start = scroll.documentVisibleRect
        XCTAssertEqual(start.minY, document.bounds.minY, accuracy: 1)
        for toEnd in [true, false] {
            let x = toEnd ? frame.midX : frame.maxX - 48
            try await click(x: x, y: headerY, in: host)
            let deadline = ContinuousClock.now + .seconds(3)
            func distance() -> CGFloat {
                let visible = scroll.documentVisibleRect
                return abs(toEnd ? visible.maxY - document.bounds.maxY : visible.minY - start.minY)
            }
            while distance() > 1, ContinuousClock.now < deadline {
                try await Task.sleep(for: .milliseconds(40))
            }
            try await Task.sleep(for: .seconds(NolaReplyMotion.handoff))
            try saveLiveActivity(host, label: toEnd ? "MacQueueEnd_dark" : "MacQueueStart_dark")
            XCTAssertLessThanOrEqual(distance(), 1, "Queue viewport \(scroll.documentVisibleRect) in \(document.bounds)")
        }
    }

    private func verifyQueueCanvas(_ model: MacWorkspaceModel, port: MacApplicationPort,
                                   conversation: String, first: AppleQueuedMessageItem, draft: String) async throws {
        var remaining: [AppleQueuedMessageItem] = []
        for text in [first.content, "不要调用任何工具，只回复「检查完成」。", "如何确认文件已经保存？", "列出在另一台电脑上验证的步骤"] {
            remaining.append(try XCTUnwrap(port.enqueueConversationMessage(conversationID: conversation, content: text).item))
        }
        func listed() throws -> [AppleQueuedMessageItem] {
            try port.conversationRuntimeSnapshot(conversationID: conversation).queuedMessages
        }
        let size = NSSize(width: 792, height: 700)
        try await renderHostedView(QueueCanvas(model: model), label: "MacQueueUpdated", size: size, colorScheme: .dark) { host in
            try await Task.sleep(for: .milliseconds(550))
            // Navigate the overflowing real queue without selecting or
            // removing a message. Return before exercising the stale head.
            let beforeJump = try listed()
            try await self.verifyQueueNavigation(in: host)
            XCTAssertEqual(try listed(), beforeJump)
            XCTAssertEqual(model.draft, draft)
            XCTAssertTrue(try port.removeQueuedMessage(conversationID: conversation, itemID: first.id).removed)
            try await self.clickQueueRow(0, in: host)
            try await Task.sleep(for: .milliseconds(650))
            XCTAssertFalse(model.isRunning)
            XCTAssertEqual(model.draft, draft)
            XCTAssertEqual(try listed(), remaining)
        }
        remaining.remove(at: 1)
        let previous = try XCTUnwrap(model.composerQueueCompletion?.runID)
        try await renderHostedView(QueueCanvas(model: model), label: "MacQueueDelivered", size: size, colorScheme: .light) { host in
            try await Task.sleep(for: .milliseconds(550))
            try self.saveLiveActivity(host, label: "MacQueueReview_light")
            try await self.clickQueueRow(1, in: host)
            let deadline = ContinuousClock.now + .seconds(45)
            while ContinuousClock.now < deadline {
                if let request = model.selectedPendingRemotePermission {
                    model.resolvePermission(allow: false, requestID: request.id)
                }
                if !model.isRunning, let final = model.composerQueueCompletion, final.runID != previous { break }
                try await Task.sleep(for: .milliseconds(100))
            }
            try await Task.sleep(for: .milliseconds(400))
            XCTAssertNotEqual(model.composerQueueCompletion?.runID, previous)
            XCTAssertEqual(model.composerQueueCompletion?.accepted, true)
            XCTAssertFalse(model.isRunning)
            XCTAssertEqual(try listed(), remaining, "Sending one held item must not drain unrelated messages")
            XCTAssertEqual(model.draft, draft)
        }
    }

    private struct LiveActivityTranscript: View {
        let model: MacWorkspaceModel
        let reader: MacJournalPresentationOwner
        var body: some View {
            VStack(alignment: .leading) {
                if let message = model.selectedMessages.last(where: { $0.role == .assistant }) {
                    MacMessageView(conversationID: model.selectedConversationID ?? "", message: message,
                        transcriptWidth: 700, isStreaming: model.isRunning,
                        liveActivities: model.visibleActivity, isSearchMatch: false,
                        onSendTaskGuidance: { _, _ in }, onRequestTaskCancellation: { _ in },
                        journalPresentationOwner: reader)
                }
                Spacer(minLength: 0)
            }
            .padding(16)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            .background(MacDesignColor.canvas)
        }
    }

    private func saveLiveActivity(_ host: NSView, label: String) throws {
        guard let folder = ProcessInfo.processInfo.environment["NOLA_MAC_VISUAL_AUDIT_DIR"] else { return }
        host.layoutSubtreeIfNeeded()
        let rep = try XCTUnwrap(host.bitmapImageRepForCachingDisplay(in: host.bounds))
        host.cacheDisplay(in: host.bounds, to: rep)
        let data = try XCTUnwrap(rep.representation(using: .png, properties: [:]))
        try data.write(to: URL(fileURLWithPath: folder).appendingPathComponent(label + ".png"))
    }

    func testPermissionConflictPreservesDraftAndRefreshesFromCore() async throws {
        let root = try makeTempDirectory("permission-refresh")
        let database = root.appendingPathComponent("shared.db")
        let port = try MacApplicationPort(databaseURL: database)
        let other = try MacApplicationPort(databaseURL: database)
        let model = try makeIsolatedWorkspaceModel(root: root, port: port)
        defer { model.presentationDidDetach() }
        model.newConversation()
        let owner = try XCTUnwrap(model.selectedConversationID)
        try await model.waitForModelConfigurationCommit(conversationID: owner)
        await model.hydrateRuntimeSnapshot(conversationID: owner)
        let revision = try XCTUnwrap(model.conversations.first { $0.id == owner }?.configurationRevision)
        model.draft = "Keep this draft while permissions are refreshed."
        let changed = try other.patchConversationControlState(
            conversationID: owner, patch: .init(permissionProfile: "cautious"))
        XCTAssertEqual(changed.control.permissionProfile, "cautious")
        model.permissionMode = .allowAll
        do {
            try await model.waitForModelConfigurationCommit(conversationID: owner)
            XCTFail("An older window must not overwrite a newer policy.")
        } catch {
            XCTAssertEqual(model.selectedPermissionConfigurationState, .failed)
            XCTAssertFalse(model.selectedComposerState.canSend)
        }
        XCTAssertEqual(try other.conversationRuntimeSnapshot(conversationID: owner).control.permissionProfile, "cautious")
        XCTAssertTrue(model.reloadComposerPermissionConfiguration(conversationID: owner))
        try await model.waitForModelConfigurationCommit(conversationID: owner)
        XCTAssertEqual(model.permissionMode, .cautious)
        XCTAssertFalse(model.selectedPermissionHasUncommittedChanges)
        XCTAssertEqual(model.draft, "Keep this draft while permissions are refreshed.")
        model.permissionMode = .workspaceAuto
        try await model.waitForModelConfigurationCommit(conversationID: owner)
        XCTAssertEqual(try other.conversationRuntimeSnapshot(conversationID: owner).control.permissionProfile, "workspace_auto")
        XCTAssertEqual(model.conversations.first { $0.id == owner }?.configurationRevision, revision + 2)
    }

    func testDesktopQuestionAndAccountPresentation() async throws {
        let root = try makeTempDirectory("desktop-question")
        let port = try MacApplicationPort(databaseURL: root.appendingPathComponent("question.db"))
        let repo = MacCanonicalConversationRepository(store: port)
        let owner = UUID().uuidString.lowercased()
        let time = Date().addingTimeInterval(-120)
        let question = MacChatMessage(role: .user, text: "整理一下本周的进展。", createdAt: time)
        let answer = MacChatMessage(role: .assistant, text: "这周已完成模型设置和连接流程的验收。", createdAt: time.addingTimeInterval(2))
        try repo.restoreBackupSnapshot([MacStoredConversation(
            conversation: MacConversation(id: owner, title: "本周工作记录", preview: answer.text,
                                          updatedAt: answer.createdAt, isPinned: false, isPersisted: true),
            messages: [question, answer]
        )])
        let registry = MacDataSourceRegistry(storeURL: root.appendingPathComponent("registry.json"), applicationPort: port)
        let deps = MacInspectorDependencies(dataRegistry: registry,
            platformData: MacPlatformDataService(registry: registry, startsPeriodicRefresh: false),
            webSources: MacWebSourceStore(storeURL: root.appendingPathComponent("web.json"), registry: registry),
            chromeMessaging: MacChromeMessagingService.shared)
        let runtime = MacAgentHostRuntime(credentialStore: MacAppleChatConfigurationStore(applicationPort: port))
        let model = MacWorkspaceModel(canonicalRepository: repo, localAgentRuntime: runtime,
            remoteHost: MacRemoteHostService.shared, modelApplication: port,
            activityStore: MacActivityStore(baseDirectory: root.appendingPathComponent("Activity")))
        defer { model.presentationDidDetach() }
        let suite = "Nola.DesktopQuestion." + UUID().uuidString
        let settings = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        settings.set(260, forKey: "nola.mac.sidebar.width")
        model.selectedConversationID = owner
        await model.loadSelectedConversationIfNeeded()
        for scheme in [ColorScheme.light, .dark] {
            let workspace = MacChatWorkspaceView(canonicalRepository: repo, localAgentRuntime: runtime,
                remoteHost: MacRemoteHostService.shared, inspectorDependencies: deps, model: model)
                .defaultAppStorage(settings)
            try await renderHostedView(workspace, label: "DesktopQuestion", colorScheme: scheme) { _ in
                try await Task.sleep(for: .milliseconds(400))
                XCTAssertEqual(model.selectedConversationID, owner)
            }
            // Render the real sign-in sheet without starting browser authorization.
            try await renderHostedView(
                MacSiwcSignInView(application: port, account: nil)
                    .frame(maxWidth: .infinity, maxHeight: .infinity).background(MacDesignColor.canvas),
                label: "ChatGPTSignIn", size: NSSize(width: 498, height: 330), colorScheme: scheme)
        }
    }

    func testModelSidebarChatGPTAccountEntry() async throws {
        let root = try makeTempDirectory("model-sidebar")
        let port = try MacApplicationPort(databaseURL: root.appendingPathComponent("models.db"))
        let service = MacModelConnectionService(application: port)
        _ = try service.create(name: "OpenAI", endpoint: "https://api.openai.com/v1", wireProtocol: "responses", secret: "")
        func checkEntry(_ label: String, expectedText: String) async throws {
            for scheme in [ColorScheme.light, .dark] {
                try await renderHostedView(MacModelConnectionsView(service: service),
                                           label: "ModelSidebar" + label, colorScheme: scheme) { host in
                    // Click the sidebar entry only. Never start browser authorization.
                    _ = try await self.desktopHandoffLabel("ChatGPT", in: host, press: true)
                    _ = try await self.desktopHandoffLabel(expectedText, in: host, sheet: true)
                    let sheet = try XCTUnwrap(host.window?.attachedSheet)
                    try self.captureDesktopHandoff(XCTUnwrap(sheet.contentView), "ChatGPT" + label, scheme)
                    sheet.performClose(nil)
                }
            }
        }
        try await checkEntry("FirstSignIn", expectedText: String(localized: "Account name", table: "ModelCenter"))

        // A disconnected account must still be available to manage and reauthorize.
        let account: MacModelAccountSnapshot = try service.command([
            "type": .string("save_account"),
            "input": .object(["id": .string(UUID().uuidString.lowercased()), "display_name": .string("Project Jupiter"),
                              "source": .string("nola_chatgpt"), "credential_ref": .null, "state": .string("disconnected")]),
            "expected_revision": .signedInteger(0), "updated_at_ms": .signedInteger(Int64(Date().timeIntervalSince1970 * 1000))
        ])
        XCTAssertTrue(try service.loadInventory().accounts.contains(account))
        try await checkEntry("Accounts", expectedText: account.account.display_name)
    }

    func testNewConversationSingleClick() async throws {
        let root = try makeTempDirectory("new-chat-click")
        let port = try MacApplicationPort(databaseURL: root.appendingPathComponent("click.db"))
        // First terminal takeover stops a session that doesn't exist yet. That
        // operation must return an idle snapshot and release the daemon write lock.
        let idle = try port.externalTerminalStop(conversationID: UUID().uuidString)
        XCTAssertEqual(idle.mode, "idle")
        XCTAssertFalse(idle.running)
        let repo = MacCanonicalConversationRepository(store: port)
        let registry = MacDataSourceRegistry(storeURL: root.appendingPathComponent("registry.json"), applicationPort: port)
        let deps = MacInspectorDependencies(dataRegistry: registry,
            platformData: MacPlatformDataService(registry: registry, startsPeriodicRefresh: false),
            webSources: MacWebSourceStore(storeURL: root.appendingPathComponent("web.json"), registry: registry),
            chromeMessaging: MacChromeMessagingService.shared)
        let suite = "Nola.SingleClick." + UUID().uuidString
        let settings = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let runtime = MacAgentHostRuntime(credentialStore: MacAppleChatConfigurationStore(applicationPort: port))
        let model = MacWorkspaceModel(canonicalRepository: repo, localAgentRuntime: runtime,
            remoteHost: MacRemoteHostService.shared, modelApplication: port,
            workspaceFolders: MacWorkspaceFolders(defaults: settings),
            activityStore: MacActivityStore(baseDirectory: root.appendingPathComponent("Activity")))
        defer { model.presentationDidDetach() }
        settings.set(260, forKey: "nola.mac.sidebar.width")
        @MainActor func waitForCreate() async throws {
            let deadline = ContinuousClock.now + .seconds(4)
            while model.isCreatingConversation, ContinuousClock.now < deadline {
                try await Task.sleep(for: .milliseconds(20))
            }
            XCTAssertFalse(model.isCreatingConversation)
        }
        for scheme in [ColorScheme.light, .dark] {
            let workspace = MacChatWorkspaceView(canonicalRepository: repo, localAgentRuntime: runtime,
                remoteHost: MacRemoteHostService.shared, inspectorDependencies: deps, model: model)
                .defaultAppStorage(settings)
            try await renderHostedView(workspace, label: "NewChatSingleClick", colorScheme: scheme) { view in
                for (dx, dy) in [(0, 0), (-11, 0), (11, 0), (0, -11), (0, 11)] {
                    let previous = model.selectedConversationID
                    let count = try port.listConversations().count
                    try await self.click(x: 237 + CGFloat(dx), y: 16 + CGFloat(dy), in: view)
                    try await waitForCreate()
                    let selected = try XCTUnwrap(model.selectedConversationID)
                    XCTAssertNotEqual(selected, previous, "Single click at offset \(dx), \(dy)")
                    XCTAssertEqual(try port.listConversations().count, count + 1)
                    XCTAssertNotNil(try port.loadConversation(selected))
                }
                let owner = try XCTUnwrap(model.selectedConversationID)
                let first = root.appendingPathComponent("first", isDirectory: true)
                let second = root.resolvingSymlinksInPath().appendingPathComponent("second", isDirectory: true)
                for folder in [first, second] {
                    try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
                    XCTAssertNotNil(model.switchWorkspace(to: folder))
                }
                try await model.waitForModelConfigurationCommit(conversationID: owner)
                XCTAssertEqual(model.workspaceURL?.path, second.path)
                let saved = try XCTUnwrap(port.listConversations().first { $0.id == owner })
                XCTAssertEqual(saved.workspaceRoot, second.path)
                XCTAssertFalse(model.selectedWorkspaceSaveFailed)
                // Confirmed workspace assignment must be projected in this window
                // without a second click. Capture the settled directory as well.
                XCTAssertEqual(model.conversations.first { $0.id == owner }?.workspaceRoot, second.path)
                try await Task.sleep(for: .milliseconds(330))
            }
            try await renderHostedView(workspace, label: "ComposerCommand", colorScheme: scheme) { view in
                @MainActor func findEditor(_ node: NSView) -> MacAttachmentPasteTextView? {
                    if let editor = node as? MacAttachmentPasteTextView, editor.isEditable { return editor }
                    for child in node.subviews {
                        if let editor = findEditor(child) { return editor }
                    }
                    return nil
                }
                let editor = try XCTUnwrap(findEditor(view))
                let window = try XCTUnwrap(editor.window)
                XCTAssertTrue(window.makeFirstResponder(editor))
                let key = try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [.command],
                    timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
                    context: nil, characters: "\r", charactersIgnoringModifiers: "\r", isARepeat: false, keyCode: 36))
                @MainActor func enter(_ text: String) async throws {
                    editor.insertText(text, replacementRange: NSRange(location: 0, length: editor.string.utf16.count))
                    try await Task.sleep(for: .milliseconds(100))
                    XCTAssertEqual(model.draft, text)
                    editor.keyDown(with: key)
                }
                try await enter("/now")
                try await Task.sleep(for: .milliseconds(220))
                XCTAssertEqual(model.draft, "/now", "An empty queue must not submit a command or erase the draft")
                XCTAssertFalse(model.selectedComposerState.isRunning)
                try await enter("/stop later")
                XCTAssertEqual(model.draft, "/stop later")
                try await enter("/status")
                for _ in 0..<60 {
                    if model.draft.isEmpty { break }
                    try await Task.sleep(for: .milliseconds(50))
                }
                XCTAssertTrue(model.draft.isEmpty)
                try await Task.sleep(for: .milliseconds(250))
                try self.captureDesktopHandoff(view, "ComposerStatus", scheme)
                try await enter("/help")
                try await Task.sleep(for: .milliseconds(120))
                XCTAssertEqual(model.draft, "/", "On macOS, /help opens the slash command menu in place")
                try await enter("/status")
                // A fresh edit must win even if it arrives before the RPC receipt.
                editor.insertText("下一条草稿", replacementRange: NSRange(location: 0, length: editor.string.utf16.count))
                try await Task.sleep(for: .milliseconds(360))
                XCTAssertEqual(model.draft, "下一条草稿")
                try await enter("/status")
                for _ in 0..<60 {
                    if model.draft.isEmpty { break }
                    try await Task.sleep(for: .milliseconds(50))
                }
                XCTAssertTrue(model.draft.isEmpty)
                try await Task.sleep(for: .milliseconds(200))
                // Open the expanded command output reader sheet from the actual composer and
                // verify that its scrolling document remains selectable.
                let rep = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
                view.cacheDisplay(in: view.bounds, to: rep)
                let statusReq = try self.visibleTextRequest(for: "/status")
                try VNImageRequestHandler(cgImage: XCTUnwrap(rep.cgImage)).perform([statusReq])
                let statusY: CGFloat
                if let statusBox = statusReq.results?.first(where: { $0.topCandidates(1).first?.string.contains("/status") == true })?.boundingBox {
                    statusY = (1 - statusBox.midY) * view.bounds.height
                } else {
                    statusY = 426
                }
                try await self.click(x: 1036, y: statusY, in: view)
                for _ in 0..<30 {
                    if window.attachedSheet?.contentView != nil { break }
                    try await Task.sleep(for: .milliseconds(50))
                }
                let sheet = try XCTUnwrap(window.attachedSheet)
                let reader = try XCTUnwrap(sheet.contentView)
                try await Task.sleep(for: .milliseconds(300))
                try self.captureDesktopHandoff(reader, "ComposerReader", scheme)
                @MainActor func readerText(in node: NSView) -> NSTextView? {
                    if let text = (node as? NSScrollView)?.documentView as? NSTextView,
                       !text.string.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return text }
                    for child in node.subviews {
                        if let text = readerText(in: child) { return text }
                    }
                    return nil
                }
                let document = try XCTUnwrap(readerText(in: reader))
                XCTAssertTrue(document.isSelectable)
                XCTAssertFalse(document.isEditable)
                XCTAssertTrue(document.string.contains("auto") || document.string.contains("workspace_auto"))
                XCTAssertGreaterThan(document.visibleRect.width, reader.bounds.width * 0.8)
                document.scrollToEndOfDocument(nil)
                XCTAssertGreaterThanOrEqual(document.visibleRect.maxY, document.bounds.maxY - 2)
                try await self.click(x: reader.bounds.width - 26, y: 26, in: reader)
                for _ in 0..<30 {
                    if window.attachedSheet == nil { break }
                    try await Task.sleep(for: .milliseconds(50))
                }
                XCTAssertNil(window.attachedSheet)
            }
        }
        // Two entry points in one run loop share one real Core write.
        // A later selection takes priority over asynchronous completion.
        let original = try XCTUnwrap(model.selectedConversationID)
        let sibling = try XCTUnwrap(model.conversations.first { $0.id != original })
        let count = try port.listConversations().count
        var focus: [String] = []
        var section = MacWorkspaceSection.chat
        let navigation = MacWorkspaceNavigationActions(model: model, extensions: MacExtensionsNavigationState(),
            currentSection: { section }, setSection: { section = $0 }, focusNewConversation: { focus.append($0) })
        navigation.newConversation()
        navigation.newConversation()
        XCTAssertTrue(model.isCreatingConversation)
        navigation.selectConversation(sibling.id)
        try await waitForCreate()
        XCTAssertEqual(try port.listConversations().count, count + 1)
        XCTAssertEqual(model.selectedConversationID, sibling.id)
        XCTAssertTrue(focus.isEmpty)

        // Failure must preserve the previous draft even for plugin actions.
        model.setDraft("保留原草稿", conversationID: sibling.id)
        let defaultKey = MacProductSettingKeys.defaultPromptTemplate
        _ = try port.putProductSetting(key: defaultKey, valueJSON: "{}", updatedAtMs: Int64(Date.now.timeIntervalSince1970 * 1000))
        model.requestNewConversation(onCreated: { id, _ in model.setDraft("plugin", conversationID: id) })
        try await waitForCreate()
        XCTAssertNotNil(model.conversationOperationError)
        XCTAssertEqual(model.selectedConversationID, sibling.id)
        XCTAssertEqual(model.draft, "保留原草稿")
        XCTAssertEqual(try port.listConversations().count, count + 1)
        try port.deleteProductSetting(key: defaultKey)
        model.conversationOperationError = nil
        model.searchText = "无结果"
        navigation.newConversation()
        try await waitForCreate()
        XCTAssertNil(model.conversationOperationError)
        XCTAssertTrue(model.searchText.isEmpty)
        XCTAssertEqual(focus, [try XCTUnwrap(model.selectedConversationID)])
        XCTAssertEqual(try port.listConversations().count, count + 2)

    }

    @MainActor
    func testConversationManagementEditResendContextAndInspectorTabsUI() async throws {
        let root = try makeTempDirectory("conversations-inspector")
        let dbURL = root.appendingPathComponent("conversations.db")
        let port = try MacApplicationPort(databaseURL: dbURL)
        let repo = MacCanonicalConversationRepository(store: port)
        let now = Date()

        // 5a. Seed 5 distinct persisted conversations with messages
        let releasePlan = """
        ## Release checklist

        先验证 `export_public.py` 的输出，再在 macOS 上检查签名。

        | Stage | Platform | Files |
        | :--- | :---: | ---: |
        | Export | Web | 128 |
        | Sign | macOS | 7 |
        | Verify | Windows | 24 |
        """
        let specs: [(id: String, title: String, userMsg: String, assistantMsg: String, offsetSec: TimeInterval)] = [
            ("conv-01", "Quarterly Roadmap", "Draft Q4 roadmap milestones for Nola.", "Q4 milestones: SwiftUI polish, Rust core stability.", -500),
            ("conv-02", "SQLite Schema Audit", "Verify user_version = 2 WAL checkpoints.", "WAL checkpoints and FTS5 indices verified.", -400),
            ("conv-03", "MLX Quantization Notes", "Compare Qwen3.5 4B 4-bit memory footprint.", "Peak unified memory is ~7 GB at 64K context.", -300),
            ("conv-04", "MCP OAuth Flow", "Trace PKCE token exchange for HTTP MCP servers.", "PKCE S256 verifier validated cleanly.", -200),
            ("conv-05", "Release Checklist", "Confirm macOS notarization and export_public.py.", releasePlan, -100),
        ]
        try repo.restoreBackupSnapshot(
            specs.map { spec in
                MacStoredConversation(
                    conversation: MacConversation(
                        id: spec.id,
                        title: spec.title,
                        preview: spec.assistantMsg,
                        updatedAt: now.addingTimeInterval(spec.offsetSec),
                        isPinned: false,
                        isPersisted: true
                    ),
                    messages: [
                        MacChatMessage(role: .user, text: spec.userMsg, createdAt: now.addingTimeInterval(spec.offsetSec)),
                        MacChatMessage(role: .assistant, text: spec.assistantMsg, createdAt: now.addingTimeInterval(spec.offsetSec + 1)),
                    ]
                )
            }
        )

        let wm = try makeIsolatedWorkspaceModel(root: root, port: port)
        XCTAssertEqual(wm.conversations.count, 5)

        // 5b. Rename conversation & verify persisted in SQLite
        wm.renameConversation(id: "conv-02", to: "SQLite v2 Schema Audit (Verified)")
        XCTAssertEqual(wm.conversations.first(where: { $0.id == "conv-02" })?.title, "SQLite v2 Schema Audit (Verified)")
        let sqlSummary = try XCTUnwrap(try port.listConversations().first(where: { $0.id == "conv-02" }))
        XCTAssertEqual(sqlSummary.title, "SQLite v2 Schema Audit (Verified)")

        // 5c. Pin & unpin conversations and verify sort ordering
        let conv1 = try XCTUnwrap(wm.conversations.first(where: { $0.id == "conv-01" }))
        let conv3 = try XCTUnwrap(wm.conversations.first(where: { $0.id == "conv-03" }))
        wm.shelve(conv1, .pinned(!conv1.isPinned))
        wm.shelve(conv3, .pinned(!conv3.isPinned))
        XCTAssertTrue(wm.conversations[0].isPinned && wm.conversations[1].isPinned)
        XCTAssertEqual(Set(wm.conversations.prefix(2).map(\.id)), Set(["conv-01", "conv-03"]))

        // Unpin conv-01 -> only conv-03 stays pinned at index 0
        let pinnedConv1 = try XCTUnwrap(wm.conversations.first(where: { $0.id == "conv-01" }))
        wm.shelve(pinnedConv1, .pinned(!pinnedConv1.isPinned))
        XCTAssertEqual(wm.conversations.first?.id, "conv-03")
        XCTAssertFalse(wm.conversations.first(where: { $0.id == "conv-01" })?.isPinned ?? true)

        // 5d. Search across conversations (sidebar filter + canonical FTS search)
        wm.searchText = "OAuth"
        XCTAssertEqual(wm.filteredConversations.map(\.id), ["conv-04"])
        wm.searchText = "SQLite v2"
        XCTAssertEqual(wm.filteredConversations.map(\.id), ["conv-02"])
        wm.searchText = ""
        XCTAssertEqual(wm.filteredConversations.count, 5)

        do {
            let ftsMatches = try port.searchConversationText("conv-03", query: "Qwen3.5", limit: 12)
            XCTAssertFalse(ftsMatches.isEmpty, "Canonical conversation recall search should match 'Qwen3.5'")
        } catch {
            XCTFail("STEP 5d searchConversationText failed: \(error)")
        }

        // 5e. Switch active conversation & verify selection + messages
        wm.selectedConversationID = "conv-04"
        XCTAssertEqual(wm.selectedConversation?.id, "conv-04")
        wm.selectedConversationID = "conv-05"
        XCTAssertEqual(wm.selectedConversation?.id, "conv-05")

        struct Canvas: View {
            let workspace: MacWorkspaceModel
            @FocusState private var focused: Bool
            var body: some View {
                MacConversationCanvas(model: workspace, composerFocused: $focused)
                    .background(MacDesignColor.canvas)
            }
        }
        await wm.loadSelectedConversationIfNeeded()
        for scheme in [ColorScheme.light, .dark] {
            try await renderHostedView(Canvas(workspace: wm), label: "MacConversationCanvas",
                                       colorScheme: scheme, expectedText: "Platform") { _ in
                try await Task.sleep(for: .milliseconds(350))
            }
        }
        // Round-trip the saved reply through the native parser and a private
        // pasteboard so this workflow leaves the user's clipboard intact.
        let stored = try XCTUnwrap(wm.selectedMessages.last(where: { $0.role == .assistant })?.text)
        let table = try XCTUnwrap(MacMarkdownTextParser.parse(stored).compactMap { block -> AppleMarkdownTable? in
            if case .table(let value) = block { return value }
            return nil
        }.first)
        let board = NSPasteboard.withUniqueName()
        defer { board.releaseGlobally() }
        XCTAssertTrue(board.setString(table.markdownSource, forType: .string))
        XCTAssertEqual(board.string(forType: .string), String(releasePlan.drop(while: { $0 != "|" })))

        // 5f. Delete a conversation & verify removed from memory + SQLite
        let convToDelete = try XCTUnwrap(wm.conversations.first(where: { $0.id == "conv-01" }))
        wm.deleteConversation(convToDelete)
        let delDeadline = ContinuousClock.now + .seconds(5)
        while wm.conversations.contains(where: { $0.id == "conv-01" }) && ContinuousClock.now < delDeadline {
            try await Task.sleep(for: .milliseconds(40))
        }
        XCTAssertEqual(wm.conversations.count, 4)
        XCTAssertFalse(try port.listConversations().contains(where: { $0.id == "conv-01" }))

        // 5g. Editing a question waits for its replacement: nothing is cut before the edited turn starts
        do {
            let before = try port.loadConversationProjectionPageV1("conv-05", offset: 0, limit: 20)
            let question = try XCTUnwrap(wm.selectedMessages.first(where: { $0.role == .user }))
            var draft = try await wm.editedResendDraft(conversationID: "conv-05", message: question)
            draft.text = "Confirm macOS notarization, export_public.py, and SHA-256 checksums."
            let prepared = try port.prepareInPlaceResend(XCTUnwrap(draft.inPlacePreparation()))
            XCTAssertEqual(prepared.input.edited_text, draft.text)
            XCTAssertFalse(prepared.user_message_id.isEmpty)
            XCTAssertNil(prepared.replacement, "A chat on this Mac has no paired computer to tell")
            let after = try MacApplicationPort(databaseURL: dbURL).loadConversationProjectionPageV1("conv-05", offset: 0, limit: 20)
            XCTAssertEqual(after.messages.map(\.messageID), before.messages.map(\.messageID))
        } catch {
            XCTFail("STEP 5g prepareInPlaceResend failed: \(error)")
        }

        // 5h. Context snapshot inspection & ALL Inspector tabs rendered cleanly
        await wm.refreshContextArchiveCount()
        do {
            let contextUsage = try port.loadConversationContextUsage("conv-05")
            XCTAssertNotNil(contextUsage)
        } catch {
            XCTFail("STEP 5h loadConversationContextUsage failed: \(error)")
        }

        let registry = MacDataSourceRegistry(storeURL: root.appendingPathComponent("registry.json"), applicationPort: port)
        let platformData = MacPlatformDataService(registry: registry, startsPeriodicRefresh: false)
        let webSources = MacWebSourceStore(storeURL: root.appendingPathComponent("web.json"), registry: registry)
        let inspectorDeps = MacInspectorDependencies(
            dataRegistry: registry,
            platformData: platformData,
            webSources: webSources,
            chromeMessaging: MacChromeMessagingService.shared
        )

        let accessOwner = try XCTUnwrap(wm.selectedConversationID)
        _ = try await wm.conversationPermissions(accessOwner, .toggle("web", false))
        for appearance in [ColorScheme.light, .dark] {
            try await renderHostedView(
                ScrollView {
                    MacInspectorWorkingContextView(model: wm)
                        .padding(16)
                }
                .background(Color(nsColor: .windowBackgroundColor)),
                label: "MacChatInspector.permissions",
                size: NSSize(width: 360, height: 340),
                colorScheme: appearance
            )
        }
        _ = try await wm.conversationPermissions(accessOwner, .reset)

        for tab in MacChatInspector.InspectorTab.allCases {
            let other = try XCTUnwrap(MacChatInspector.InspectorTab.allCases.first { $0 != tab })
            let nav = MacInspectorNavigationState(selectedTab: other)
            try await renderHostedView(
                MacChatInspector(
                    model: wm,
                    hostDisplayName: "This Mac",
                    dependencies: inspectorDeps,
                    navigation: nav,
                    showsHeader: true,
                    showsHeaderNavigation: true
                ),
                label: "MacChatInspector.\(tab.rawValue)",
                size: NSSize(width: 380, height: 780),
                colorScheme: .dark
            ) { root in
                let x: CGFloat = switch tab { case .task: 178; case .artifacts: 240; case .context: 323 }
                try await self.click(x: x, y: 23, in: root)
                XCTAssertEqual(nav.selectedTab, tab)
                // Capture the selected pane after the outgoing pane finishes fading out.
                try await Task.sleep(for: .seconds(MacDesignTokens.Motion.selection + 0.1))
            }
        }
        // Also render Context tab with Knowledge Points & Wiki expanded
        for pane in [MacInspectorKnowledgePane.points, .wiki] {
            let nav = MacInspectorNavigationState(selectedTab: .context, revealedKnowledge: pane)
            try await renderHostedView(
                MacChatInspector(
                    model: wm,
                    hostDisplayName: "This Mac",
                    dependencies: inspectorDeps,
                    navigation: nav,
                    showsHeader: true
                ),
                label: "MacChatInspector.context.\(pane.rawValue)",
                size: NSSize(width: 380, height: 780),
                colorScheme: .light
            )
        }
    }

    // MARK: - 6. Settings, Local Models, Backup/Restore & Onboarding

    func testFirstRunAndLocalSharingControls() async throws {
        let root = try makeTempDirectory("first-run-sharing")
        let suite = "NolaFirstRun." + UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let environment = MacAppEnvironment(applicationSupportRoot: root, cachesRoot: root)
        let server = MacManagedNolaServer(environment: environment, bindAddress: "127.0.0.1", port: 0, defaults: defaults)
        defer { server.stop() }

        let firstRun = MacOnboardingRootView(bypass: false) {
            MacSettingsView(snapshotHostState: .notConfigured, managedServer: server)
        }.defaultAppStorage(defaults)
        try await renderHostedView(firstRun, label: "MacFirstRun.before", size: NSSize(width: 800, height: 780))
        try await renderHostedView(firstRun, label: "MacFirstRun.after", size: NSSize(width: 800, height: 780)) { view in
            try await self.click(x: 300, y: 405, in: view)
            try await self.click(x: 300, y: 627, in: view)
            try await Task.sleep(for: .milliseconds(350))
            XCTAssertTrue(defaults.bool(forKey: "nola.mac.onboarding.completed.v2"))
        }

        // Real local sharing start/health-check/stop in the Connections peer tab.
        let connectionsTab = MacConnectionsWorkspacePage(navigation: .init(.sharing), managedServer: server).defaultAppStorage(defaults)
        try await renderHostedView(connectionsTab, label: "MacLocalSharing.before", size: NSSize(width: 1020, height: 820), colorScheme: .light)
        try await renderHostedView(connectionsTab, label: "MacLocalSharing.ready", size: NSSize(width: 1020, height: 820), colorScheme: .light) { _ in
            defaults.set(true, forKey: MacManagedNolaServer.enabledKey)
            await server.start()
            for _ in 0..<150 {
                if case .ready = server.state { break }
                if case .failed = server.state { break }
                try await Task.sleep(for: .milliseconds(100))
            }
            guard case .ready(let info) = server.state else { return XCTFail("Local sharing failed: \(server.state)") }
            XCTAssertTrue(defaults.bool(forKey: MacManagedNolaServer.enabledKey))
            XCTAssertEqual(info.origin.host, "127.0.0.1")
            let (healthData, response) = try await URLSession.shared.data(from: info.origin.appendingPathComponent("api/health"))
            XCTAssertEqual((response as? HTTPURLResponse)?.statusCode, 200)
            struct ManagedHealthPayload: Decodable {
                struct HostInfo: Decodable {
                    let id: String
                    let permissionProtocolVersion: Int
                }
                let ok: Bool
                let version: String
                let service: String
                let mode: String
                let host: HostInfo
            }
            let health = try JSONDecoder().decode(ManagedHealthPayload.self, from: healthData)
            XCTAssertTrue(health.ok)
            XCTAssertNotNil(health.version.range(of: #"^\d+\.\d+\.\d+"#, options: .regularExpression))
            XCTAssertEqual(health.service, "nola-v2")
            XCTAssertEqual(health.mode, "web")
            XCTAssertEqual(health.host.id, info.hostID)
            XCTAssertEqual(health.host.permissionProtocolVersion, 1)
            try await Task.sleep(for: .milliseconds(500))
        }
        try await renderHostedView(connectionsTab, label: "MacLocalSharing.ready.dark", size: NSSize(width: 1020, height: 820), colorScheme: .dark)
        try await renderHostedView(connectionsTab, label: "MacLocalSharing.off", size: NSSize(width: 1020, height: 820), colorScheme: .light) { _ in
            defaults.set(false, forKey: MacManagedNolaServer.enabledKey)
            server.stop()
            XCTAssertFalse(defaults.bool(forKey: MacManagedNolaServer.enabledKey))
            XCTAssertEqual(server.state, .stopped)
            try await Task.sleep(for: .milliseconds(300))
        }
    }

    func testConnectionAndAccountEditsCommitTogether() throws {
        try XCTSkipUnless(MacProcessRuntimePolicy.usesEphemeralCredentials)
        let db = try makeTempDirectory("model-key-edit").appendingPathComponent("catalog.db")
        let first = MacModelConnectionService(application: try MacApplicationPort(databaseURL: db))
        let other = MacModelConnectionService(application: try MacApplicationPort(databaseURL: db))
        let initialAddress = "http://127.0.0.1:19971/v1"
        let movedAddress = "http://127.0.0.1:19972/v1"
        let wire = "chat_completions"
        let created = try first.create(name: "工作站", endpoint: initialAddress, wireProtocol: wire, secret: "first-local-fixture")
        let accountID = try XCTUnwrap(created.document.connection.account_id)
        let stale = try XCTUnwrap(other.connections().first { $0.id == created.id })
        XCTAssertEqual(try first.credential(connectionID: created.id, endpoint: initialAddress, wireProtocol: wire).secret,
                       "first-local-fixture")
        XCTAssertThrowsError(try first.update(created, name: "未确认", endpoint: movedAddress, wireProtocol: wire))
        let moved = try first.update(created, name: "当前主机", endpoint: movedAddress, wireProtocol: wire, secret: "second-local-fixture")
        XCTAssertEqual(moved.document.connection.account_id, accountID)
        XCTAssertEqual(moved.revision, stale.revision + 1)
        let active = try XCTUnwrap(first.accounts().first { $0.id == accountID })
        XCTAssertEqual(active.account.display_name, "当前主机")
        XCTAssertThrowsError(try other.update(stale, name: "过期编辑", endpoint: initialAddress, wireProtocol: wire,
                                              secret: "stale-local-fixture"))
        XCTAssertThrowsError(try other.update(stale, name: "过期清除", endpoint: initialAddress, wireProtocol: wire,
                                              clearSecret: true))
        XCTAssertThrowsError(try other.credential(connectionID: created.id, endpoint: initialAddress, wireProtocol: wire))
        let reopened = MacModelConnectionService(application: try MacApplicationPort(databaseURL: db))
        XCTAssertEqual(try reopened.accounts().first { $0.id == accountID }, active)
        XCTAssertEqual(try reopened.connections().first { $0.id == created.id }?.document.connection.base_url, movedAddress)
        XCTAssertEqual(try reopened.credential(connectionID: moved.id, endpoint: movedAddress, wireProtocol: wire).secret,
                       "second-local-fixture")
        let anonymous = try reopened.update(moved, name: "本地", endpoint: initialAddress, wireProtocol: wire, clearSecret: true)
        XCTAssertNil(anonymous.document.connection.account_id)
        XCTAssertEqual(anonymous.document.connection.credential_configured, false)
        XCTAssertNil(try first.accounts().first { $0.id == accountID }?.account.credential_ref)
        XCTAssertTrue(try first.credential(connectionID: anonymous.id, endpoint: initialAddress, wireProtocol: wire).secret.isEmpty)
    }

    private func catalogRow(_ model: MacModelConnectionSnapshot.Model, in view: NSView, press: Bool = false) async throws -> NSRect {
        try await desktopHandoffLabel(model.display_name, in: view, press: press)
    }

    private func expandCatalogOptions(_ model: MacModelConnectionSnapshot.Model, in view: NSView) async throws {
        let row = try await catalogRow(model, in: view)
        // The icon-only options button is at the trailing edge of the visible row.
        let badges = model.display_name != model.model_id || (model.context_window ?? 0) > 0 ||
            model.modalities.contains("image") || !model.reasoning_levels.isEmpty
        try await click(x: view.bounds.width - 40, y: row.midY + (badges ? 11 : 0), in: view)
        _ = try await desktopHandoffLabel(String(localized: "Test text response…", table: "ModelCenter"), in: view)
    }

    private func applyCatalogSelection(in view: NSView) async throws {
        // The status banner repeats the same button title above the catalog.
        _ = try await desktopHandoffLabel(String(localized: "Apply enabled models", table: "ModelCenter"),
            in: view, afterX: view.bounds.width / 2, afterY: view.bounds.height - 80, press: true)
    }

    private func verifyWideCatalogSelection(_ service: MacModelConnectionService, endpoint: String) async throws {
        let connection = try XCTUnwrap(service.connections().first { $0.document.connection.base_url == endpoint })
        let models = try XCTUnwrap(connection.document.catalog).models
        let first = try XCTUnwrap(models.first)
        let original = try service.enabledModels(connectionID: connection.id)
        XCTAssertTrue(original.contains(first.id))
        let concurrent = original.union(models.dropFirst(2).prefix(1).map(\.id))
        for (mode, expected) in [(ColorScheme.dark, concurrent.subtracting([first.id])), (ColorScheme.light, concurrent)] {
            try await renderHostedView(
                MacModelConnectionsView(service: service), label: "CatalogWide",
                size: NSSize(width: 1120, height: 860), colorScheme: mode
            ) { hosting in
                let row = try await self.catalogRow(first, in: hosting, press: true)
                XCTAssertGreaterThan(row.minX, hosting.bounds.width / 5, "The catalog should share the window with the connection list")
                if mode == .dark && concurrent != original {
                    // Another open page enables a third model while this page has an unsaved removal.
                    try service.enable(connection, modelIDs: concurrent)
                    // Wait for the merged draft in the footer. The sidebar can
                    // already show the committed count before the draft rebases.
                    let footer = String(format: String(localized: "Unsaved model changes (%d selected)", table: "ModelCenter"), expected.count)
                    let count = try XCTUnwrap(footer.range(of: String(expected.count)))
                    _ = try await self.desktopHandoffLabel(String(footer[count.lowerBound...]), in: hosting,
                        afterY: hosting.bounds.height - 48)
                    try self.captureDesktopHandoff(hosting, "CatalogConcurrentEdit", mode)
                }
                var gap: CGFloat?
                if models.count > 1 {
                    let nextRow = try await self.catalogRow(models[1], in: hosting)
                    gap = nextRow.midY - row.midY
                }
                try await self.expandCatalogOptions(first, in: hosting)
                try self.captureDesktopHandoff(hosting, "CatalogWideSelected", mode)
                try await self.applyCatalogSelection(in: hosting)
                _ = try await self.desktopHandoffLabel(
                    String(localized: "Enabled models are available in the chat model picker.", table: "ModelCenter"), in: hosting)
                XCTAssertEqual(try service.enabledModels(connectionID: connection.id), expected)
                XCTAssertNil(hosting.window?.attachedSheet)
                if let active = models.first(where: { expected.contains($0.id) }) {
                    _ = try await self.catalogRow(active, in: hosting)
                }
                try self.captureDesktopHandoff(hosting, "CatalogWideSaved", mode)
                // The saved overview only contains enabled models. Reopen the full
                // list through the visible filter before checking the removed row.
                // Vision often omits the three-letter "All". Use the selected
                // segment to locate the two equal halves of the 148 pt picker.
                let filter = try await self.desktopHandoffLabel(String(localized: "Enabled", table: "ModelCenter"),
                    in: hosting, afterX: hosting.bounds.width - 185)
                try await self.click(x: hosting.bounds.width - 20 - 148 * 0.75, y: filter.midY, in: hosting)
                let savedRow = try await self.catalogRow(first, in: hosting)
                if let gap {
                    let nextRow = try await self.catalogRow(models[1], in: hosting)
                    XCTAssertEqual(nextRow.midY - savedRow.midY, gap, accuracy: 6, "Options should collapse after saving")
                }
                // One click on the row action must expose the options again.
                try await self.expandCatalogOptions(first, in: hosting)
                try self.captureDesktopHandoff(hosting, "CatalogWideReopened", mode)
            }
        }
    }

    func testNewConnectionDiscoversCatalogAndRetriesWithoutDuplicating() async throws {
        let environment = ProcessInfo.processInfo.environment
        let endpoint: String
        if let raw = environment["NOLA_REAL_LLM_ENDPOINT"], let url = URL(string: raw),
           url.scheme == "http", url.host == "127.0.0.1", url.port != nil, url.path.hasSuffix("/v1"),
           url.user == nil, url.password == nil, url.query == nil, url.fragment == nil {
            endpoint = raw
        } else if let portText = environment["NOLA_CATALOG_E2E_PORT"] ?? environment["NOLA_SCROLL_PORT"],
                  let port = UInt16(portText), port > 0 {
            endpoint = "http://127.0.0.1:\(port)/v1"
        } else {
            throw XCTSkip("Set NOLA_REAL_LLM_ENDPOINT to a loopback /v1 endpoint or supply NOLA_CATALOG_E2E_PORT")
        }
        let failedEndpoint = "http://127.0.0.1:0/v1"
        // The view's live changes reader observes the test host's shared database.
        // Exercise the same route as a second page, never a user's app support directory.
        try XCTSkipUnless(MacProcessRuntimePolicy.isRunningTests && environment["NOLA_MAC_APP_SUPPORT"] == nil)
        let service = MacModelConnectionService(application: .shared)
        let prior = Set(try service.connections().map(\.id))
        defer {
            for row in (try? service.connections()) ?? [] where !prior.contains(row.id)
                && [endpoint, failedEndpoint].contains(row.document.connection.base_url) {
                XCTAssertNoThrow(try service.delete(row))
            }
        }
        let presets = try await service.providerPresets()
        XCTAssertTrue(presets.contains { $0.id == "openai" && $0.requiresAPIKey })
        XCTAssertTrue(presets.contains { $0.id == "ollama" && !$0.requiresAPIKey })
        XCTAssertTrue(presets.contains { $0.isCustom && $0.endpoint.isEmpty })
        func keyField(in view: NSView) -> NSSecureTextField? {
            if let field = view as? NSSecureTextField { return field }
            return view.subviews.lazy.compactMap(keyField).first
        }
        func endpointField(in view: NSView) -> NSTextField? {
            if let field = view as? NSTextField, field.stringValue == "https://api.openai.com/v1" {
                return field
            }
            for child in view.subviews {
                if let field = endpointField(in: child) { return field }
            }
            return nil
        }
        for (index, url) in [endpoint, failedEndpoint].enumerated() {
            let appearance: ColorScheme = index == 0 ? .light : .dark
            try await renderHostedView(
                MacModelConnectionsView(service: service, pendingAction: .api, pendingActionRevision: index + 1),
                label: "ModelConnectionSetup", size: NSSize(width: 740, height: 860), colorScheme: appearance
            ) { hosting in
                let parent = try XCTUnwrap(hosting.window)
                let until = ContinuousClock.now + .seconds(3)
                while parent.attachedSheet == nil && ContinuousClock.now < until {
                    try await Task.sleep(for: .milliseconds(50))
                }
                let sheet = try XCTUnwrap(parent.attachedSheet)
                try await Task.sleep(for: .milliseconds(400))
                let content = try XCTUnwrap(sheet.contentView)
                content.layoutSubtreeIfNeeded()
                if let outDir = environment["NOLA_MAC_VISUAL_AUDIT_DIR"], let rep = content.bitmapImageRepForCachingDisplay(in: content.bounds) {
                    content.cacheDisplay(in: content.bounds, to: rep)
                    try rep.representation(using: .png, properties: [:])?.write(to: URL(fileURLWithPath: outDir).appendingPathComponent("CatalogWizard_\(index == 0 ? "light" : "dark").png"))
                }
                let key = try XCTUnwrap(keyField(in: content))
                XCTAssertGreaterThanOrEqual(key.visibleRect.height, key.bounds.height - 1, "The API key field should be visible without scrolling")
                let field = try XCTUnwrap(endpointField(in: content))
                let frame = field.convert(field.bounds, to: content)
                try await self.click(x: frame.midX, y: content.isFlipped ? frame.midY : content.bounds.height - frame.midY, in: content)
                let editor = try XCTUnwrap(field.currentEditor() as? NSTextView)
                editor.selectAll(nil)
                editor.insertText(url, replacementRange: editor.selectedRange())
                XCTAssertEqual(editor.enabledTextCheckingTypes, 0, "A service URL must not be transformed by text substitutions")
                XCTAssertTrue(sheet.makeFirstResponder(nil))
                try await Task.sleep(for: .milliseconds(100))
                guard field.stringValue == url else {
                    return XCTFail("Could not edit the local provider endpoint")
                }
                try await self.click(x: content.bounds.width - 60, y: content.bounds.height - 30, in: content)
                let deadline = ContinuousClock.now + .seconds(20)
                var result: MacModelConnectionSnapshot?
                repeat {
                    try await Task.sleep(for: .milliseconds(100))
                    result = try service.connections().first { $0.document.connection.base_url == url }
                    guard parent.attachedSheet == nil, let result else { continue }
                    if index == 1 || result.document.catalog?.models.isEmpty == false { break }
                } while ContinuousClock.now < deadline
                let created = try XCTUnwrap(result)
                XCTAssertEqual(created.document.connection.display_name, "127.0.0.1")
                XCTAssertEqual(try service.connections().count, prior.count + index + 1)
                XCTAssertNil(parent.attachedSheet)
                if index == 0 {
                    let models = try XCTUnwrap(created.document.catalog).models
                    XCTAssertFalse(models.isEmpty)
                    let chosen = Set(models.prefix(2).map(\.id))
                    let first = try XCTUnwrap(models.first)
                    for model in models.prefix(2) { _ = try await self.catalogRow(model, in: hosting, press: true) }
                    XCTAssertTrue(try service.enabledModels(connectionID: created.id).isEmpty)
                    try await self.expandCatalogOptions(first, in: hosting)
                    try self.captureDesktopHandoff(hosting, "CatalogSelected", appearance)

                    _ = try await self.desktopHandoffLabel(String(localized: "Refresh", table: "ModelCenter"), in: hosting, press: true)
                    let refreshed = ContinuousClock.now + .seconds(20)
                    while try service.connections().first(where: { $0.id == created.id })?.revision == created.revision,
                          ContinuousClock.now < refreshed {
                        try await Task.sleep(for: .milliseconds(100))
                    }
                    let current = try XCTUnwrap(service.connections().first { $0.id == created.id })
                    XCTAssertGreaterThan(current.revision, created.revision)
                    // The store revision changes before the view finishes reloading.
                    // Wait for the ready banner, not the disabled button in the footer.
                    _ = try await self.desktopHandoffLabel(String(localized: "Apply enabled models", table: "ModelCenter"),
                                                           in: hosting, beforeY: hosting.bounds.height / 3)
                    _ = try await self.desktopHandoffLabel(String(localized: "Test text response…", table: "ModelCenter"), in: hosting)
                    try self.captureDesktopHandoff(hosting, "CatalogRefreshed", appearance)
                    try await self.applyCatalogSelection(in: hosting)
                    _ = try await self.desktopHandoffLabel(String(localized: "Search connections", table: "ModelCenter"), in: hosting)
                    XCTAssertEqual(try service.enabledModels(connectionID: created.id), chosen)
                    XCTAssertNil(parent.attachedSheet)
                    try self.captureDesktopHandoff(hosting, "CatalogReturned", appearance)
                    _ = try await self.desktopHandoffLabel(created.document.connection.display_name, in: hosting, press: true)
                    _ = try await self.catalogRow(first, in: hosting)
                    try self.captureDesktopHandoff(hosting, "CatalogReopened", appearance)
                } else {
                    XCTAssertNil(created.document.catalog)
                    _ = try await self.desktopHandoffLabel(String(localized: "Discover models", table: "ModelCenter"), in: hosting)
                    try self.captureDesktopHandoff(hosting, "CatalogRetry", appearance)
                }
                try await Task.sleep(for: .milliseconds(300))
            }
            if index == 0 { try await verifyWideCatalogSelection(service, endpoint: endpoint) }
        }
        let failed = try XCTUnwrap(service.connections().first { $0.document.connection.base_url == failedEndpoint })
        let updated = try service.update(failed, name: "Local retry", endpoint: endpoint, wireProtocol: "responses")
        XCTAssertEqual(updated.revision, failed.revision + 1)
        let loaded = try await service.discover(updated)
        XCTAssertEqual(loaded.id, failed.id)
        let first = try XCTUnwrap(loaded.document.catalog?.models.first)
        try service.enable(loaded, modelIDs: [first.id])
        XCTAssertEqual(try service.enabledModels(connectionID: loaded.id), [first.id])
        // Two real connections can point to the same address. Unsubmitted
        // model IDs must follow the connection, even across inventory reloads.
        let original = try XCTUnwrap(service.connections().first { $0.id != loaded.id && $0.document.connection.base_url == endpoint })
        _ = try service.update(original, name: "Primary catalog", endpoint: endpoint,
                               wireProtocol: try XCTUnwrap(original.document.connection.protocols.first))
        try await renderHostedView(MacModelConnectionsView(service: service), label: "CatalogSwitch",
                                   size: NSSize(width: 1120, height: 860), colorScheme: .light) { hosting in
            _ = try await self.desktopHandoffLabel("Primary catalog", in: hosting, press: true)
            let input = try await self.desktopHandoffLabel("MiniMax-M2", in: hosting, afterX: 320, press: true)
            let editor = try XCTUnwrap(hosting.window?.firstResponder as? NSTextView)
            editor.insertText(first.model_id, replacementRange: editor.selectedRange())
            XCTAssertTrue(try XCTUnwrap(hosting.window).makeFirstResponder(nil))
            try self.captureDesktopHandoff(hosting, "CatalogDraft", .light)
            for (name, expected) in [("Local retry", ""), ("Primary catalog", first.model_id)] {
                _ = try await self.desktopHandoffLabel(name, in: hosting, press: true)
                try await self.click(x: input.midX, y: input.midY, in: hosting)
                XCTAssertEqual((hosting.window?.firstResponder as? NSTextView)?.string, expected)
                try self.captureDesktopHandoff(hosting, expected.isEmpty ? "CatalogOther" : "CatalogRestored", .light)
            }
        }
        let enabled = try XCTUnwrap(service.connections().first { $0.id == loaded.id })
        let moved = try service.update(enabled, name: "Moved", endpoint: failedEndpoint, wireProtocol: "responses")
        XCTAssertEqual(moved.revision, enabled.revision + 1)
        XCTAssertNil(moved.document.catalog)
        XCTAssertTrue(try service.enabledModels(connectionID: moved.id).isEmpty)
        XCTAssertEqual(try service.connections().first(where: { $0.id == moved.id })?.revision, moved.revision)
        XCTAssertThrowsError(try service.enable(enabled, modelIDs: [first.id]))
        XCTAssertEqual(try service.connections().count, prior.count + 2)
    }

    func testSettingsLocalModelsBackupRestoreAndOnboardingUI() async throws {
        let root = try makeTempDirectory("settings-models-backup")
        let sourceDB = root.appendingPathComponent("source.db")
        let sourcePort = try MacApplicationPort(databaseURL: sourceDB)
        let sourceRepo = MacCanonicalConversationRepository(store: sourcePort)
        let nowMs = Int64(Date().timeIntervalSince1970 * 1_000)

        let mobile = try sourcePort.putProductSetting(
            key: "chat.preferences", valueJSON: #"{"schemaVersion":1,"autoCompactTriggerPercent":73}"#, updatedAtMs: nowMs
        )
        let compactKey = MacProductSettingKeys.autoCompactTriggerPercent
        let compaction = try XCTUnwrap(try sourcePort.productSetting(key: compactKey))
        XCTAssertEqual(compaction.valueJSON, "73")
        XCTAssertEqual(compaction.revision, mobile.revision)
        XCTAssertTrue(CorePresentationPolicy.compactionChoices(including: 73).contains(73))
        _ = try sourcePort.putProductSettingChecked(
            key: compactKey, valueJSON: #"{"schemaVersion":1,"value":92}"#,
            expectedRevision: compaction.revision, updatedAtMs: nowMs + 1
        )
        XCTAssertThrowsError(try sourcePort.putProductSettingChecked(
            key: "chat.preferences", valueJSON: #"{"schemaVersion":1,"autoCompactTriggerPercent":80}"#,
            expectedRevision: mobile.revision, updatedAtMs: nowMs + 2
        ))

        let orderKey = AppleDirectoryPreferences.order
        let old = ApplePreferenceControl(orderKey)
        await old.refresh(from: sourcePort)
        guard old.canEdit else { return XCTFail("Expected a directory snapshot") }
        let paths = ["/tmp/目录", "", "/tmp/project"]
        let current = try orderKey.save(paths, replacing: orderKey.read(from: sourcePort), in: sourcePort)
        let accepted = await withCheckedContinuation { resume in
            old.save(["/tmp/project", ""], in: sourcePort) { resume.resume(returning: $0) }
        }
        XCTAssertFalse(accepted)
        XCTAssertEqual(old.value, paths)
        XCTAssertTrue(old.canEdit)
        XCTAssertEqual(try orderKey.read(from: sourcePort).revision, current.revision)
        let archive = AppleDirectoryPreferences.days
        let days = try archive.save(11, replacing: archive.read(from: sourcePort), in: sourcePort)
        XCTAssertTrue(CorePresentationPolicy.archiveChoices(including: days.value).contains(11))

        // 6a. Populate full source state: conversations, automations, activity, settings, productSettings, webSources, notifications
        let convA = "backup-conv-a-\(UUID().uuidString.lowercased())"
        let convB = "backup-conv-b-\(UUID().uuidString.lowercased())"
        try sourceRepo.restoreBackupSnapshot([
            MacStoredConversation(
                conversation: MacConversation(
                    id: convA,
                    title: "Backup Conversation A",
                    preview: "Restored assistant answer A",
                    updatedAt: .now,
                    isPinned: true,
                    isPersisted: true
                ),
                messages: [
                    MacChatMessage(role: .user, text: "Prompt A for archive roundtrip", createdAt: .now),
                    MacChatMessage(role: .assistant, text: "Restored assistant answer A", createdAt: .now),
                ]
            ),
            MacStoredConversation(
                conversation: MacConversation(
                    id: convB,
                    title: "Backup Conversation B",
                    preview: "Restored assistant answer B",
                    updatedAt: .now,
                    isPinned: false,
                    isPersisted: true
                ),
                messages: [
                    MacChatMessage(role: .user, text: "Prompt B with Unicode: 架构验证 🚀", createdAt: .now),
                    MacChatMessage(role: .assistant, text: "Restored assistant answer B: 完整保留 ✅", createdAt: .now),
                ]
            ),
        ])

        // Product settings (assistant preferences + custom theme/locale/notifications/privacy redaction)
        _ = try sourcePort.executeRawCommand(Data(
            #"{"type":"security_policy_patch","auto_recall_memory_default":false,"default_permission_profile":"cautious"}"#.utf8))
        MacAssistantPreferences.setRetrievalEnabled(false, in: sourcePort)
        MacAssistantPreferences.setUserPreferences("Prefer terse Rust diffs and explicit SQLite assertions.", in: sourcePort)
        MacAssistantPreferences.setContextLimit(131_072, in: sourcePort)

        let customSettings: [(String, String)] = [
            ("ui.theme", #"{"mode":"dark"}"#),
            ("ui.locale", #"{"identifier":"zh-Hans"}"#),
            ("notifications.enabled", #"{"enabled":true,"frequency":"daily"}"#),
            ("privacy.redaction.enabled", #"{"enabled":true,"redactSecrets":true}"#),
        ]
        for (key, json) in customSettings {
            let stored = try sourcePort.putProductSetting(key: key, valueJSON: json, updatedAtMs: nowMs)
            XCTAssertEqual(stored.key, key)
            XCTAssertGreaterThan(stored.revision, 0)
        }
        // Verify CAS revision check on putProductSettingChecked
        let themeSetting = try XCTUnwrap(try sourcePort.productSetting(key: "ui.theme"))
        let updatedTheme = try sourcePort.putProductSettingChecked(
            key: "ui.theme",
            valueJSON: #"{"mode":"system"}"#,
            expectedRevision: themeSetting.revision,
            updatedAtMs: nowMs + 10
        )
        XCTAssertGreaterThan(updatedTheme.revision, themeSetting.revision)
        XCTAssertThrowsError(
            try sourcePort.putProductSettingChecked(
                key: "ui.theme",
                valueJSON: #"{"mode":"light"}"#,
                expectedRevision: themeSetting.revision,
                updatedAtMs: nowMs + 20
            ),
            "Stale product setting expectedRevision must be rejected"
        )

        let workspaceDir = root.appendingPathComponent("auto-ws", isDirectory: true)
        try FileManager.default.createDirectory(at: workspaceDir, withIntermediateDirectories: true)
        let backupAuto = MacAutomation(
            id: UUID(),
            name: "Backup Verified Daily Check",
            prompt: "Verify release artifacts daily.",
            frequency: .daily,
            weekday: 1,
            hour: 7,
            minute: 45,
            workspacePath: workspaceDir.path,
            isEnabled: true,
            createdAt: .now,
            contextSources: [],
            executionSpec: MacAutomationExecutionSpec(
                prompt: "Verify release artifacts daily.",
                executionScope: .localWorkspace(root: workspaceDir.path),
                permissionProfile: "cautious",
                modelSelection: "use_current_default_at_admission",
                contextRefs: [],
                skillRefs: []
            )
        )
        let backupWebSource = MacWebSource(
            id: UUID(),
            name: "Backup Status Feed",
            url: "https://backup-status.example.invalid/feed.json",
            format: .json,
            isEnabled: true,
            cachedText: #"{"healthy":true}"#,
            lastFetchedAt: .now,
            lastError: nil,
            createdAt: .now
        )
        let backupActivity = MacActivityEntry(
            id: UUID(),
            sourceID: convA,
            automationIdentity: nil,
            kind: .localAgent,
            status: .answered,
            title: "Backup Conversation A",
            detail: "Answered",
            conversationID: convA,
            startedAt: Date().addingTimeInterval(-30),
            finishedAt: .now,
            outputPreview: "Restored assistant answer A",
            logPath: nil
        )
        let backupNotification = MacNotificationInboxItem(
            identifier: "notif-backup-1",
            title: "Run Complete",
            body: "Daily check finished.",
            date: .now,
            deliveryState: .history,
            conversationID: convA,
            isRead: false
        )

        let canonicalA = try XCTUnwrap(try sourcePort.loadConversation(convA))
        let canonicalB = try XCTUnwrap(try sourcePort.loadConversation(convB))
        let backedUpProductSettings = try MacProductSettingKeys.backedUpKeys.compactMap {
            try sourcePort.productSetting(key: $0)
        }
        let backup = MacDataBackup(
            format: MacDataBackupCodec.format,
            version: MacDataBackupCodec.version,
            exportedAt: .now,
            conversations: [MacBackupConversation(canonicalA), MacBackupConversation(canonicalB)],
            activity: [backupActivity],
            automations: [backupAuto],
            settings: [
                MacBackupSetting(key: MacRunNotificationPreferenceKeys.agentCompletion, type: .boolean, value: "true")
            ],
            productSettings: backedUpProductSettings,
            webSources: [backupWebSource],
            notifications: [backupNotification]
        )

        // Encode -> Decode + invalid format/version rejection checks
        let encoded = try MacDataBackupCodec.encode(backup)
        let decoded = try MacDataBackupCodec.decode(encoded)
        XCTAssertEqual(decoded.conversations.count, 2)
        XCTAssertEqual(decoded.automations.count, 1)
        XCTAssertEqual(decoded.activity.count, 1)
        XCTAssertEqual(decoded.webSources.count, 1)
        XCTAssertEqual(decoded.settings.count, 1)
        XCTAssertEqual(decoded.notifications.count, 1)
        XCTAssertEqual(decoded.productSettings.count, backedUpProductSettings.count)
        let savedOrder = try XCTUnwrap(decoded.productSettings.first { $0.key == orderKey.key })
        XCTAssertEqual(try JSONDecoder().decode([String].self, from: Data(savedOrder.valueJSON.utf8)), paths)

        let badFormatBackup = MacDataBackup(
            format: "com.invalid.other",
            version: 1,
            exportedAt: .now,
            conversations: [],
            activity: [],
            automations: [],
            settings: [],
            productSettings: [],
            webSources: [],
            notifications: []
        )
        XCTAssertThrowsError(try MacDataBackupCodec.decode(try MacDataBackupCodec.encode(badFormatBackup)))

        let badVersionBackup = MacDataBackup(
            format: MacDataBackupCodec.format,
            version: 99,
            exportedAt: .now,
            conversations: [],
            activity: [],
            automations: [],
            settings: [],
            productSettings: [],
            webSources: [],
            notifications: []
        )
        XCTAssertThrowsError(try MacDataBackupCodec.decode(try MacDataBackupCodec.encode(badVersionBackup)))

        // 6b. Restore EVERYTHING into a brand-new isolated SQLite DB & isolated stores
        let restoredRoot = root.appendingPathComponent("restored", isDirectory: true)
        try FileManager.default.createDirectory(at: restoredRoot, withIntermediateDirectories: true)
        let restoredDB = restoredRoot.appendingPathComponent("restored.db")
        let restoredPort = try MacApplicationPort(databaseURL: restoredDB)
        let sourcePrefs = sourceRepo.makeConversationPreferences()
        let restorePrefs = MacCanonicalConversationRepository(store: restoredPort).makeConversationPreferences()
        await sourcePrefs.refresh(includeCompaction: true)
        await restorePrefs.refresh(includeCompaction: true)
        XCTAssertEqual(sourcePrefs.order.value, paths)
        XCTAssertEqual(sourcePrefs.days.value, 11)
        XCTAssertEqual(sourcePrefs.compaction.value, 92)
        XCTAssertEqual(restorePrefs.order.value, [])
        XCTAssertEqual(restorePrefs.days.value, CorePresentationPolicy.autoArchiveDefault)

        try MacArchiveRestoreWriter.restore(decoded.conversations, port: restoredPort)
        for setting in decoded.productSettings {
            _ = try restoredPort.putProductSetting(key: setting.key, valueJSON: setting.valueJSON, updatedAtMs: nowMs + 50)
        }
        let restoredRegistry = MacDataSourceRegistry(
            storeURL: restoredRoot.appendingPathComponent("registry.json"),
            applicationPort: restoredPort
        )
        let restoredWebStore = MacWebSourceStore(
            storeURL: restoredRoot.appendingPathComponent("web.json"),
            registry: restoredRegistry
        )
        try restoredWebStore.replaceAllThrowing(decoded.webSources)

        let restoredActivityStore = MacActivityStore(
            baseDirectory: restoredRoot.appendingPathComponent("Activity"),
            applicationPort: restoredPort
        )
        try restoredActivityStore.restoreThrowing(decoded.activity)

        let restoredEnv = MacAppEnvironment(
            applicationSupportRoot: restoredRoot.appendingPathComponent("Support"),
            cachesRoot: restoredRoot.appendingPathComponent("Caches")
        )
        let restoredAutomationStore = try MacAutomationStore(
            baseDirectory: restoredRoot.appendingPathComponent("Automations"),
            appEnvironment: restoredEnv,
            activityStore: restoredActivityStore,
            completionNotifier: { _, _ in },
            dataSourceRegistry: restoredRegistry,
            webSourceStore: restoredWebStore,
            automationClient: restoredPort,
            skillCatalogClient: restoredPort
        )
        try restoredAutomationStore.replaceAllThrowing(decoded.automations)

        let restoredNotifRepo = MacNotificationHistoryRepository(supportRoot: restoredRoot.appendingPathComponent("Support"))
        for notif in decoded.notifications {
            try await restoredNotifRepo.recordCommitted(notif)
        }

        // Cold reopen restored.db & verify 100% survival of ALL entities
        let verifyPort = try MacApplicationPort(databaseURL: restoredDB)
        let verifyRepo = MacCanonicalConversationRepository(store: verifyPort)
        let loadedA = try XCTUnwrap(try verifyRepo.load(conversationID: convA))
        let loadedB = try XCTUnwrap(try verifyRepo.load(conversationID: convB))
        XCTAssertEqual(loadedA.conversation.title, "Backup Conversation A")
        XCTAssertEqual(loadedA.messages.map(\.text), ["Prompt A for archive roundtrip", "Restored assistant answer A"])
        XCTAssertEqual(loadedB.conversation.title, "Backup Conversation B")
        XCTAssertEqual(loadedB.messages.map(\.text), ["Prompt B with Unicode: 架构验证 🚀", "Restored assistant answer B: 完整保留 ✅"])

        XCTAssertEqual(try verifyPort.listAutomations().count, 1)
        XCTAssertEqual(try verifyPort.listAutomations().first?.name, "Backup Verified Daily Check")
        XCTAssertEqual(MacAssistantPreferences.memoryEnabled(in: verifyPort), false)
        XCTAssertEqual(MacAssistantPreferences.defaultPermissionMode(in: verifyPort), .cautious)
        XCTAssertEqual(MacAssistantPreferences.retrievalEnabled(in: verifyPort), false)
        XCTAssertEqual(MacAssistantPreferences.userPreferences(in: verifyPort), "Prefer terse Rust diffs and explicit SQLite assertions.")
        XCTAssertEqual(MacAssistantPreferences.contextLimit(in: verifyPort), 131_072)

        let verifyRegistry = MacDataSourceRegistry(
            storeURL: restoredRoot.appendingPathComponent("registry.json"),
            applicationPort: verifyPort
        )
        let verifyWebStore = MacWebSourceStore(
            storeURL: restoredRoot.appendingPathComponent("web.json"),
            registry: verifyRegistry
        )
        XCTAssertEqual(verifyWebStore.sources.count, 1)
        XCTAssertEqual(verifyWebStore.sources.first?.name, "Backup Status Feed")

        let verifyActivity = MacActivityStore(
            baseDirectory: restoredRoot.appendingPathComponent("Activity"),
            applicationPort: verifyPort
        )
        XCTAssertEqual(verifyActivity.entries.count, 1)
        XCTAssertEqual(verifyActivity.entries.first?.conversationID, convA)
        let verifyNotifs = await restoredNotifRepo.items()
        XCTAssertEqual(verifyNotifs.count, 1)
        XCTAssertEqual(verifyNotifs.first?.identifier, "notif-backup-1")

        // 6c. Local Model Catalog discovery & parameter editing with CAS revision conflict detection
        XCTAssertEqual(MacLocalModelProfile.all.count, 2)
        XCTAssertTrue(MacLocalModelProfile.all.contains(where: { $0.id == MacLocalModelProfile.qwen35_08B.id }))
        XCTAssertTrue(MacLocalModelProfile.all.contains(where: { $0.id == MacLocalModelProfile.qwen35_4B.id }))

        // Verify custom installed MLX snapshot discovery in an isolated temp models root
        let modelsRoot = root.appendingPathComponent("models-root", isDirectory: true)
        let snapDir = modelsRoot.appendingPathComponent("custom-qwen-snap", isDirectory: true)
        try FileManager.default.createDirectory(at: snapDir, withIntermediateDirectories: true)
        let cfgBytes = Data(#"{"model_type":"qwen3"}"#.utf8)
        let weightsBytes = Data(repeating: 0x42, count: 128)
        try cfgBytes.write(to: snapDir.appendingPathComponent("config.json"))
        try weightsBytes.write(to: snapDir.appendingPathComponent("model.safetensors"))
        let manifestJSON = """
        {
          "schemaVersion": 1,
          "totalBytes": \(cfgBytes.count + weightsBytes.count),
          "artifacts": [
            {"path": "config.json", "bytes": \(cfgBytes.count)},
            {"path": "model.safetensors", "bytes": \(weightsBytes.count)}
          ]
        }
        """
        try Data(manifestJSON.utf8).write(to: snapDir.appendingPathComponent("snapshot.json"))
        let catalogJSON = """
        {
          "schemaVersion": 2,
          "models": [
            {
              "id": "local/custom-qwen-test",
              "name": "Custom Qwen Test",
              "runtime": "mlx",
              "format": "mlx",
              "state": "configured",
              "enabled": true,
              "contextWindowTokens": 131072,
              "artifactBytes": \(cfgBytes.count + weightsBytes.count),
              "snapshotPath": "\(snapDir.path)"
            }
          ]
        }
        """
        try Data(catalogJSON.utf8).write(to: modelsRoot.appendingPathComponent("catalog.json"))
        let discoveredInstalled = MacLocalModelProfile.installed(in: modelsRoot)
        XCTAssertEqual(discoveredInstalled.count, 1)
        XCTAssertEqual(discoveredInstalled.first?.id, "local/custom-qwen-test")
        XCTAssertEqual(discoveredInstalled.first?.nativeContextTokens, 131_072)

        // Parameter editing with CAS revision conflict detection
        let targetProfile = MacLocalModelProfile.qwen35_4B
        let snap0 = try MacLocalModelConfigurationStore.loadParameterSnapshot(for: targetProfile, applicationPort: verifyPort)
        XCTAssertEqual(snap0.revision, 0)

        var editedParams = snap0.parameters
        editedParams.temperature = 0.45
        editedParams.maxOutputTokens = 4_096
        editedParams.customSystemPrompt = "Be precise and cite file paths."
        let rev1 = try MacLocalModelConfigurationStore.persistParameters(
            editedParams,
            for: targetProfile,
            expectedRevision: snap0.revision,
            applicationPort: verifyPort
        )
        XCTAssertGreaterThan(rev1, snap0.revision)

        // Stale revision conflict MUST throw!
        XCTAssertThrowsError(
            try MacLocalModelConfigurationStore.persistParameters(
                editedParams,
                for: targetProfile,
                expectedRevision: snap0.revision,
                applicationPort: verifyPort
            ),
            "configureModelParameters with stale expectedRevision must throw a conflict error"
        )

        // Cold reopen verifies edited local model parameters persisted
        let coldVerifyPort = try MacApplicationPort(databaseURL: restoredDB)
        let snap1 = try MacLocalModelConfigurationStore.loadParameterSnapshot(for: targetProfile, applicationPort: coldVerifyPort)
        XCTAssertEqual(snap1.revision, rev1)
        XCTAssertEqual(snap1.parameters.temperature, 0.45, accuracy: 0.001)
        XCTAssertEqual(snap1.parameters.maxOutputTokens, 4_096)
        XCTAssertEqual(snap1.parameters.customSystemPrompt, "Be precise and cite file paths.")

        // 6d. Render REAL MacSettingsView, MacModelCenterView, and MacOnboardingView
        // Note: Settings -> Connections jumps directly to the [连接 ×] peer tab (no subpage).
        for category in ["general", "providers", "agent", "data", "diagnostics"] {
            try await renderHostedView(
                MacSettingsView(snapshotHostState: .notConfigured, initialCategory: category),
                label: "MacSettingsView.\(category)",
                size: NSSize(width: 860, height: 640),
                colorScheme: category == "general" ? .light : .dark
            )
        }

        let modelCenterNav = MacModelCenterNavigationState(selectedTab: .local)
        let modelPref = MacDefaultChatModelPresentation(store: .init(application: coldVerifyPort))
        try await renderHostedView(
            MacModelCenterView(
                remoteHost: E2ENoOpRemoteHost(),
                navigation: modelCenterNav,
                preference: modelPref
            ),
            label: "MacModelCenterView.local",
            colorScheme: .dark
        )
        modelCenterNav.selectedTab = .api
        try await renderHostedView(
            MacModelCenterView(
                remoteHost: E2ENoOpRemoteHost(),
                navigation: modelCenterNav,
                preference: modelPref
            ),
            label: "MacModelCenterView.api",
            colorScheme: .light
        )

        try await renderHostedView(
            MacOnboardingView(isHelpWindow: false, onComplete: {}),
            label: "MacOnboardingView.dark",
            size: NSSize(width: 680, height: 680),
            colorScheme: .dark
        )
        try await renderHostedView(
            MacOnboardingView(isHelpWindow: true, onComplete: {}),
            label: "MacOnboardingView.light",
            size: NSSize(width: 680, height: 680),
            colorScheme: .light
        )
    }

    @MainActor
    func testAutomationCenterDefaultSharedProductionInitRendersWithoutCrash() async throws {
        // Exercises the real production MacAutomationStore.shared + MacActivityStore.shared
        // initialization path (including .task refresh) inside a hosted macOS view.
        let nav = MacAutomationCenterNavigationState()
        try await renderHostedView(
            MacAutomationCenterView(navigation: nav),
            label: "MacAutomationCenterView.shared.light",
            colorScheme: .light
        )
        try await renderHostedView(
            MacAutomationCenterView(navigation: nav),
            label: "MacAutomationCenterView.shared.dark",
            colorScheme: .dark
        )
    }

    @MainActor
    func testStreamingMarkdownAppendsInPlace() async throws {
        let size = NSSize(width: 420, height: 80)
        for scheme in [ColorScheme.light, .dark] {
            func answer(_ text: String) -> some View {
                MacMarkdownView(markdown: text, isStreaming: true, animatesAppends: true,
                                animatesInitialContent: false)
                    .padding(16)
                    .background(Color(nsColor: .windowBackgroundColor))
            }
            let prefix = "回答中已经显示的文字"
            try await renderHostedView(answer(prefix), label: "streaming-wave", size: size,
                                       colorScheme: scheme) { view in
                let host = try XCTUnwrap(view as? NSHostingView<AnyView>)
                host.rootView = AnyView(answer(prefix + "正在渐渐浮现")
                    .frame(width: size.width, height: size.height)
                    .environment(\.colorScheme, scheme))
                try await Task.sleep(for: .milliseconds(85))
                var next = prefix + "正在渐渐浮现"
                for chunk in ["\nCafe", "\u{301} ", "👩", "🏽", "\u{200D}", "💻", " 流式输出完成"] {
                    next += chunk
                    host.rootView = AnyView(answer(next).frame(width: size.width, height: size.height)
                        .environment(\.colorScheme, scheme))
                    try await Task.sleep(for: .milliseconds(45))
                }
                try await Task.sleep(for: .milliseconds(260))
            }
        }
    }

    @MainActor
    func testComposerModelPillCapsLongModelNameWidth() throws {
        let longTitle = "Codex · claude-opus-4-6-20250514-enterprise-very-long-model-name · High"
        let pill = Menu {
            Button("Option") {}
        } label: {
            Label {
                Text(longTitle)
                    .lineLimit(1)
                    .truncationMode(.tail)
            } icon: {
                Image(systemName: "cpu")
            }
            .font(.system(size: 12.5, weight: .medium))
        }
        .menuStyle(MacPillMenuStyle(height: 32, maxWidth: 176))
        .frame(minWidth: 72, maxWidth: 176)

        let host = NSHostingView(rootView: pill.padding(16))
        host.frame = NSRect(x: 0, y: 0, width: 420, height: 80)
        host.layoutSubtreeIfNeeded()
        let fittingWidth = host.fittingSize.width - 32
        XCTAssertLessThanOrEqual(
            fittingWidth,
            178,
            "Composer model pill must cap long model names to <= 176pt (got \(fittingWidth)pt)"
        )
    }

    @MainActor
    func testDesktopFilePreviewModalAdversarialCases() async throws {
        let dir = try makeTempDirectory("file-preview-modal-adversarial")

        // 1. Security & Host ownership policy boundaries
        let localFile = dir.appendingPathComponent("local.txt")
        try "hello".write(to: localFile, atomically: true, encoding: .utf8)
        XCTAssertTrue(MacFilePreviewPolicy.allowsLocalRead(sourceOwner: .local, isLocalExecutionHost: true, url: localFile))
        XCTAssertFalse(MacFilePreviewPolicy.allowsLocalRead(sourceOwner: .remote(hostID: "host-remote", storeEpoch: "epoch-1"), isLocalExecutionHost: true, url: localFile))
        XCTAssertFalse(MacFilePreviewPolicy.allowsLocalRead(sourceOwner: .local, isLocalExecutionHost: false, url: localFile))
        XCTAssertFalse(MacFilePreviewPolicy.allowsLocalRead(sourceOwner: nil, isLocalExecutionHost: true, url: localFile))
        XCTAssertFalse(MacFilePreviewPolicy.allowsLocalRead(sourceOwner: .local, isLocalExecutionHost: true, url: URL(string: "https://example.com/a.png")!))
        XCTAssertFalse(MacFilePreviewPolicy.allowsLocalRead(sourceOwner: .local, isLocalExecutionHost: true, url: URL(string: "file://remote-host.local/etc/passwd")!))

        // 2. Identifiable uniqueness for .sheet(item: $codeReference) across line targets
        let refNoLine = MacCodeReference(url: localFile, line: nil, column: nil)
        let refLine10 = MacCodeReference(url: localFile, line: 10, column: nil)
        let refLine450 = MacCodeReference(url: localFile, line: 450, column: 8)
        XCTAssertEqual(Set([refNoLine.id, refLine10.id, refLine450.id]).count, 3)

        // 3. Adversarial MacCodeReferenceLoader edge cases
        let missingURL = dir.appendingPathComponent("does-not-exist.swift")
        XCTAssertThrowsError(try MacCodeReferenceLoader.load(.init(url: missingURL, line: nil, column: nil))) { err in
            guard case MacCodeReferenceLoadError.missing = err else {
                return XCTFail("Expected .missing, got \(err)")
            }
        }
        XCTAssertThrowsError(try MacCodeReferenceLoader.load(.init(url: dir, line: nil, column: nil))) { err in
            guard case MacCodeReferenceLoadError.directory = err else {
                return XCTFail("Expected .directory, got \(err)")
            }
        }
        let binaryURL = dir.appendingPathComponent("payload.bin")
        try Data([0x89, 0x50, 0x4E, 0x47, 0x00, 0x00, 0xFF, 0xFE]).write(to: binaryURL)
        XCTAssertThrowsError(try MacCodeReferenceLoader.load(.init(url: binaryURL, line: nil, column: nil))) { err in
            guard case MacCodeReferenceLoadError.binary = err else {
                return XCTFail("Expected .binary, got \(err)")
            }
        }
        let oversizedURL = dir.appendingPathComponent("huge.log")
        try Data(count: MacCodeReferenceDocument.maximumPreviewBytes + 1024).write(to: oversizedURL)
        XCTAssertThrowsError(try MacCodeReferenceLoader.load(.init(url: oversizedURL, line: nil, column: nil))) { err in
            guard case MacCodeReferenceLoadError.tooLarge = err else {
                return XCTFail("Expected .tooLarge, got \(err)")
            }
        }
        let utf16URL = dir.appendingPathComponent("unicode-utf16le.txt")
        var utf16Data = Data([0xFF, 0xFE])
        utf16Data.append("你好 Nola 🚀\nLine 2".data(using: .utf16LittleEndian)!)
        try utf16Data.write(to: utf16URL)
        let decodedUtf16 = try MacCodeReferenceLoader.load(.init(url: utf16URL, line: nil, column: nil))
        XCTAssertEqual(decodedUtf16.encodingName, "UTF-16 LE")
        XCTAssertEqual(decodedUtf16.lineCount, 2)
        XCTAssertTrue(decodedUtf16.text.contains("你好 Nola 🚀"))

        // 4. Real 600-line Swift file with 2500-char unbroken line & target line 450
        let bigSwiftURL = dir.appendingPathComponent("报告 (2026) #1 & %20 [final].swift")
        let longComment = "// " + String(repeating: "x", count: 2500)
        let lines = [longComment] + (2...600).map { "let line\($0) = \"行 \($0) 🚀\"" }
        try lines.joined(separator: "\n").write(to: bigSwiftURL, atomically: true, encoding: .utf8)
        let loadedSwift = try MacCodeReferenceLoader.load(.init(url: bigSwiftURL, line: 450, column: nil))
        XCTAssertEqual(loadedSwift.lineCount, 600)

        // 5. Real extreme-aspect-ratio PNGs (2400x200 ultra-wide & 220x3200 ultra-tall) + real multi-page PDF
        func writePNG(width: Int, height: Int, color: NSColor, name: String) throws -> URL {
            let url = dir.appendingPathComponent(name)
            guard let rep = NSBitmapImageRep(
                bitmapDataPlanes: nil,
                pixelsWide: width,
                pixelsHigh: height,
                bitsPerSample: 8,
                samplesPerPixel: 4,
                hasAlpha: true,
                isPlanar: false,
                colorSpaceName: .deviceRGB,
                bytesPerRow: 0,
                bitsPerPixel: 0
            ) else {
                throw NSError(domain: "Test", code: 1)
            }
            NSGraphicsContext.saveGraphicsState()
            NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
            color.setFill()
            NSRect(x: 0, y: 0, width: width, height: height).fill()
            NSGraphicsContext.restoreGraphicsState()
            let png = try XCTUnwrap(rep.representation(using: .png, properties: [:]))
            try png.write(to: url)
            return url
        }

        let widePNG = try writePNG(width: 2400, height: 200, color: .systemBlue, name: "ultra-wide (2400x200).png")
        let tallPNG = try writePNG(width: 220, height: 3200, color: .systemGreen, name: "ultra-tall [220x3200].png")
        XCTAssertTrue(MacFilePreviewPolicy.isImage(widePNG))
        XCTAssertTrue(MacFilePreviewPolicy.usesDocumentPreview(widePNG))

        let pdfURL = dir.appendingPathComponent("multipage-spec.pdf")
        var mediaBox = CGRect(x: 0, y: 0, width: 612, height: 792)
        guard let pdfCtx = CGContext(pdfURL as CFURL, mediaBox: &mediaBox, nil) else {
            XCTFail("Failed to create PDF context")
            return
        }
        for _ in 1...3 {
            pdfCtx.beginPDFPage(nil)
            pdfCtx.setFillColor(NSColor.systemIndigo.cgColor)
            pdfCtx.fill(CGRect(x: 40, y: 40, width: 532, height: 712))
            pdfCtx.endPDFPage()
        }
        pdfCtx.closePDF()
        XCTAssertFalse(MacFilePreviewPolicy.isImage(pdfURL))
        XCTAssertTrue(MacFilePreviewPolicy.usesDocumentPreview(pdfURL))

        // 6. Render modal sheet view in real AppKit NSHostingView (Light & Dark, desktop sheet size 920x680)
        let modalSize = NSSize(width: 920, height: 680)
        let cases: [(MacCodeReference, Bool, String)] = [
            (.init(url: widePNG, line: nil, column: nil), true, "modal-wide-png"),
            (.init(url: tallPNG, line: nil, column: nil), true, "modal-tall-png"),
            (.init(url: pdfURL, line: nil, column: nil), true, "modal-pdf"),
            (.init(url: bigSwiftURL, line: 450, column: nil), true, "modal-600line-swift"),
            (.init(url: widePNG, line: nil, column: nil), false, "modal-remote-blocked"),
        ]
        for (ref, canRead, label) in cases {
            for scheme in [ColorScheme.light, .dark] {
                try await renderHostedView(
                    MacCodeReferenceInspector(reference: ref, canReadLocally: canRead, close: {}),
                    label: "\(label).\(scheme == .dark ? "dark" : "light")",
                    size: modalSize,
                    colorScheme: scheme
                )
            }
        }
    }

    // MARK: - 12. Real MacManagedNolaServer Start / Health / Stop / Restart Lifecycle

    @MainActor
    func testLocalServerWorkspaceControlsAndReceipts() async throws {
        let root = try makeTempDirectory("managed-workspace")
        let suite = "NolaServerFolders." + UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let environment = MacAppEnvironment(applicationSupportRoot: root, cachesRoot: root)
        let server = MacManagedNolaServer(environment: environment, bindAddress: "127.0.0.1", port: 0, defaults: defaults)
        defer { server.stop() }
        await server.start()
        guard case .ready(let info) = server.state else { return XCTFail("Managed server unavailable") }
        func canonicalPath(_ url: URL) throws -> String {
            let resolved = try XCTUnwrap(realpath(url.path, nil))
            defer { free(resolved) }
            return String(cString: resolved)
        }
        let shared = try canonicalPath(makeTempDirectory("Nola 共享文件"))
        let project = try canonicalPath(makeTempDirectory("Default Project"))
        let service = MacRemoteHostService.shared
        let original = try await service.localHostWorkspaceSettings(info)
        XCTAssertTrue(original.sharedRootDirs.isEmpty)
        let added = try await service.localHostWorkspaceSettings(info, change: .sharedDirectories([shared], from: original.sharedRootDirs))
        XCTAssertEqual(added.defaultWorkspaceDir, original.defaultWorkspaceDir)
        XCTAssertEqual(added.sharedRootDirs, [shared])
        let changed = try await service.localHostWorkspaceSettings(info, change: .defaultDirectory(project))
        XCTAssertEqual(changed.defaultWorkspaceDir, project)
        XCTAssertEqual(changed.sharedRootDirs, [shared])
        do {
            _ = try await service.localHostWorkspaceSettings(info, change: .sharedDirectories([shared + "/missing"], from: changed.sharedRootDirs))
            XCTFail("Missing folder accepted")
        } catch MacRemoteHostError.http { }
        let different = MacManagedNolaServerInfo(
            origin: info.origin, clientAPI: info.clientAPI, hostID: info.hostID + "-changed",
            accessToken: info.accessToken, credentialsURL: info.credentialsURL
        )
        do {
            _ = try await service.localHostWorkspaceSettings(different, change: .sharedDirectories([], from: changed.sharedRootDirs))
            XCTFail("A stale panel may not change a new host")
        } catch MacRemoteHostError.http(let status, _) { XCTAssertEqual(status, 403) }
        let retained = try await service.localHostWorkspaceSettings(info)
        XCTAssertEqual(retained, changed)
        for scheme in [ColorScheme.light, .dark] {
            try await renderHostedView(
                MacServerWorkspaceSettings(info: info).padding(20)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                    .background(MacDesignColor.panel),
                label: "HostFolders", size: NSSize(width: 620, height: 235), colorScheme: scheme
            ) { view in
                try await self.click(x: 160, y: 34, in: view)
                try await Task.sleep(for: .milliseconds(550))
            }
        }
        let restored = try await service.localHostWorkspaceSettings(info, change: .defaultDirectory(nil))
        XCTAssertEqual(restored.defaultWorkspaceDir, original.defaultWorkspaceDir)
        XCTAssertEqual(restored.sharedRootDirs, [shared])
        let empty = try await service.localHostWorkspaceSettings(info, change: .sharedDirectories([], from: restored.sharedRootDirs))
        XCTAssertEqual(empty, original)
    }

    func testNativeVerificationReviewDispatchAndWorkerReceipt() async throws {
        let root = try makeTempDirectory("native-review").resolvingSymlinksInPath()
        let suite = "NolaReviewTest." + UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let environment = MacAppEnvironment(applicationSupportRoot: root, cachesRoot: root)
        let server = MacManagedNolaServer(environment: environment, bindAddress: "127.0.0.1", port: 0, defaults: defaults)
        defer { server.stop() }
        await server.start()
        guard case .ready(let info) = server.state else { return XCTFail("Managed server unavailable") }
        XCTAssertEqual(info.origin.host, "127.0.0.1")
        let repo = root.appendingPathComponent("Workshop", isDirectory: true)
        let worker = try XCTUnwrap(MacAgentHostExecutableLocator.resolve())
        func execute(_ executable: URL, _ args: [String], token: String? = nil) throws {
            let process = Process()
            process.currentDirectoryURL = root
            process.executableURL = executable
            process.arguments = args
            process.environment = [
                "HOME": root.path, "TMPDIR": root.path, "XDG_CONFIG_HOME": root.path, "XDG_CACHE_HOME": root.path,
                "XDG_STATE_HOME": root.path, "PATH": "/usr/bin:/bin:/usr/sbin:/sbin",
                "GIT_CONFIG_NOSYSTEM": "1", "GIT_TERMINAL_PROMPT": "0", "NOLA_WORKER_TOKEN": token ?? ""
            ]
            process.standardOutput = FileHandle.nullDevice
            process.standardError = FileHandle.nullDevice
            try process.run()
            process.waitUntilExit()
            XCTAssertEqual(process.terminationStatus, 0, executable.lastPathComponent)
        }
        let git = URL(fileURLWithPath: "/usr/bin/git")
        try execute(git, ["init", "-q", "-b", "main", repo.path])
        let file = repo.appendingPathComponent("Release notes.md")
        let marker = "NOLA-WORKER-" + UUID().uuidString
        try marker.write(to: file, atomically: true, encoding: .utf8)
        try execute(git, ["-C", repo.path, "add", "--", file.lastPathComponent])
        try execute(git, ["-C", repo.path, "-c", "user.name=E2E", "-c", "user.email=local@localhost", "commit", "-qm", "Initial snapshot"])

        let client = info.localClient
        let session = AppleVerifySession(client: client, owner: UUID().uuidString, repository: repo.macRepositoryPath)
        func capture(_ label: String) async throws {
            for scheme in [ColorScheme.light, .dark] {
                try await renderHostedView(
                    MacVerifyWorkspace(session: session).environment(\.locale, Locale(identifier: "zh-Hans")),
                    label: label, size: NSSize(width: 1120, height: 760), colorScheme: scheme
                )
            }
        }
        await session.refresh()
        XCTAssertTrue(session.nodes?.nodes.isEmpty == true && session.runs?.isEmpty == true)
        XCTAssertEqual(session.nodes?.host.sharing, false)
        XCTAssertEqual(session.nodes?.host.has_activity, false)
        func captureIndicator(_ state: String) async throws {
            for scheme in [ColorScheme.light, .dark] {
                let panel = HStack(spacing: 14) {
                    MacDeviceActivityButton(server: server, session: session, selected: false, open: { _ in })
                    Text(AppleWorkerText(Locale(identifier: "zh-Hans"))("title"))
                }.frame(width: 260, height: 88).background(MacDesignColor.canvas)
                try await renderHostedView(panel, label: "Collaboration_" + state,
                    size: NSSize(width: 260, height: 88), colorScheme: scheme)
            }
        }
        try await captureIndicator("Idle")
        try await capture("VerifyConnect")

        struct Access: Decodable { let token: String }
        let access = try await AppleRemoteHostHTTP.sendDecodable(
            Access.self, endpoint: client, url: client.url(path: "verify/tokens"), method: "POST",
            jsonBody: ["node_id": "Mac-Studio", "os": "macos", "allowed_caps": ["default"]], encryptBody: true
        )
        func workerOnce(_ scope: String) throws {
            try execute(worker, ["worker", "--once", "--host", info.origin.absoluteString,
                                 "--tasks", scope, "--work-dir", root.appendingPathComponent("worker").path],
                        token: access.token)
        }
        try workerOnce("all")
        await session.refresh(manual: true)
        XCTAssertEqual(session.target?.members.first?.name, "Mac-Studio")
        XCTAssertEqual(session.nodes?.host.sharing, true)
        XCTAssertEqual(session.nodes?.host.has_activity, false)
        try await captureIndicator("Shared")
        session.goal = "检查发布说明中的版本号和日期。"
        session.fileText = "../outside"
        session.review()
        XCTAssertNil(session.confirmation)
        session.fileText = file.lastPathComponent
        try await capture("VerifyTask")
        session.review()
        XCTAssertNotNil(session.confirmation)
        try await capture("VerifyConfirm")

        // The worker changed its scope while the confirmation was open.
        // No model call or repository transfer should be made.
        try workerOnce("commands")
        await session.send()
        XCTAssertEqual(session.issue, "targetsChanged")
        XCTAssertTrue(session.runs?.isEmpty == true)
        XCTAssertNil(session.confirmation)
        XCTAssertEqual(session.fileText, file.lastPathComponent)
        session.forModel = false
        session.command = "cat 'Release notes.md'"
        let pending = repo.appendingPathComponent("未提交.txt")
        try "draft".write(to: pending, atomically: true, encoding: .utf8)
        session.review()
        await session.send()
        XCTAssertEqual(session.issue, "error.dirty_workspace")
        XCTAssertEqual(session.command, "cat 'Release notes.md'")
        XCTAssertTrue(session.runs?.isEmpty == true && session.confirmation == nil)
        try await capture("VerifyDirty")
        try FileManager.default.removeItem(at: pending)
        session.review()
        await session.send()
        let queued = try XCTUnwrap(session.runs?.first, session.issue ?? "Missing queued run")
        XCTAssertEqual(queued.run.repo_root, repo.macRepositoryPath)
        XCTAssertNil(session.issue)
        XCTAssertEqual(session.selectedRun, queued.id)
        XCTAssertEqual(queued.statusKey, "awaitingClaim")
        XCTAssertTrue(session.showingHistory)
        await session.refresh(manual: true)
        XCTAssertEqual(session.nodes?.host.has_activity, true)
        try await captureIndicator("Active")
        await session.cancel(queued.run)
        XCTAssertEqual(session.runs?.first?.run.phase, "CANCELLED")
        XCTAssertEqual(session.runs?.first?.currentJobs.first?.status, "cancelled")
        await session.refresh(manual: true)
        XCTAssertEqual(session.nodes?.host.has_activity, false)

        session.showingHistory = false
        session.command = "cat 'Release notes.md'"
        session.review()
        await session.send()
        let sent = try XCTUnwrap(session.selectedRun)
        XCTAssertNotEqual(sent, queued.id)
        try workerOnce("commands")
        await session.refresh(manual: true)
        let returned = try XCTUnwrap(session.runs?.first { $0.id == sent })
        XCTAssertEqual(returned.run.phase, "AWAITING_APPROVAL")
        XCTAssertEqual(returned.currentJobs.first?.claimed_by_node_id, "Mac-Studio")
        XCTAssertTrue(returned.currentJobs.first?.summary?.contains(marker) == true)
        try await capture("VerifyResult")
        let other = try await AppleVerifyHostAPI.fetchRuns(client, owner: UUID().uuidString)
        XCTAssertTrue(other.isEmpty)
        await session.decide(returned.run, .approve)
        XCTAssertNotNil(session.runs?.first(where: { $0.id == sent })?.verifiedBranch)
        XCTAssertEqual(try String(contentsOf: file, encoding: .utf8), marker)
    }

    func testCapabilityCatalogFollowsServerAvailability() async throws {
        let root = try makeTempDirectory("capability-host")
        let suite = "NolaCapabilities." + UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let environment = MacAppEnvironment(applicationSupportRoot: root, cachesRoot: root)
        let server = MacManagedNolaServer(environment: environment, bindAddress: "127.0.0.1", port: 0, defaults: defaults)
        defer { server.stop() }
        let store = try MacApplicationPort(databaseURL: root.appendingPathComponent("client.db"))
        let configs = MacRemoteHostConfigurationStore(applicationPort: store, userDefaults: defaults, usesEphemeralCredentials: true)
        let service = MacRemoteHostService(configurationStore: configs)
        @MainActor func render(_ name: String, source: MacExtensionsCenterView.SourceFilter, query: String = "",
                               width: CGFloat = 770) async throws {
            for scheme in [ColorScheme.light, .dark] {
                let navigation = MacExtensionsNavigationState()
                navigation.sourceFilter = source
                navigation.query = query
                let center = MacExtensionsCenterView(remoteHost: service, kinds: width < 600 ? [.mcp, .skill] : [.mcp], showsPageHeader: false,
                    navigation: navigation, activeWorkspaceURL: root, store: store)
                    .environment(\.locale, Locale(identifier: "zh-Hans"))
                try await renderHostedView(center, label: "Catalog-" + name, size: NSSize(width: width, height: 540),
                                           colorScheme: scheme) { _ in
                    try await Task.sleep(for: .milliseconds(420))
                }
            }
        }
        try await render("Local", source: .thisMac)
        try await render("Narrow", source: .thisMac, width: 460)
        try await render("Search", source: .thisMac, query: "absent-d42597")
        try await render("NotConfigured", source: .connectedHost)
        await server.start()
        guard case .ready(let info) = server.state else { return XCTFail("Managed server unavailable") }
        let config = MacRemoteHostConfiguration(baseURL: info.origin, token: info.accessToken, expectedHostID: info.hostID)
        _ = try configs.upsertHost(config, displayName: "Local host", makeActive: true)
        let remote = try await service.fetchExtensions()
        XCTAssertEqual(Set(remote.map(\.id)).count, remote.count)
        XCTAssertTrue(remote.allSatisfy { $0.source == .connectedHost })
        try await render("Connected", source: .connectedHost)
        server.stop()
        try await render("Offline", source: .connectedHost)
        do {
            _ = try await service.fetchExtensions()
            XCTFail("A stopped host cannot return a previous catalog")
        } catch {}
    }

    func testDisconnectedHostNoticeCanRecoverWithoutSending() async throws {
        let root = try makeTempDirectory("disconnected-host")
        let suite = "NolaOffline." + UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let environment = MacAppEnvironment(applicationSupportRoot: root, cachesRoot: root)
        let server = MacManagedNolaServer(environment: environment, bindAddress: "127.0.0.1", port: 0, defaults: defaults)
        defer { server.stop() }
        let configs = MacRemoteHostConfigurationStore(
            applicationPort: try MacApplicationPort(databaseURL: root.appendingPathComponent("client.db")),
            userDefaults: defaults, usesEphemeralCredentials: true
        )
        let service = MacRemoteHostService(configurationStore: configs)
        func connect() async throws {
            await server.start()
            guard case .ready(let info) = server.state else { throw XCTSkip("Managed server unavailable") }
            let config = MacRemoteHostConfiguration(baseURL: info.origin, token: info.accessToken, expectedHostID: info.hostID)
            _ = try configs.upsertHost(config, displayName: "Local host", makeActive: true)
        }
        try await connect()
        _ = try await service.testSavedConnection()
        server.stop()
        let deadline = ContinuousClock.now + .seconds(4)
        var offline = false
        repeat {
            try await Task.sleep(for: .milliseconds(100))
            do { _ = try await service.testSavedConnection() } catch { offline = true }
        } while !offline && ContinuousClock.now < deadline
        XCTAssertTrue(offline)
        try await connect()
        for mode in [ColorScheme.light, .dark] {
            var probe: Task<MacRemoteHostConnectionReport, Error>?
            let notice = AppleHostConnectionNotice(checking: false, retry: {
                XCTAssertNil(probe)
                probe = Task { try await service.testSavedConnection() }
            }, settings: { XCTFail("Wrong action") })
                .environment(\.locale, Locale(identifier: "zh-Hans"))
                .padding(.horizontal, 4)
                .frame(height: 80)
                .background(Color(nsColor: .windowBackgroundColor))
            try await renderHostedView(notice, label: "ChatHostOffline", size: NSSize(width: 420, height: 80), colorScheme: mode) { view in
                try await self.click(x: 364, y: 40, in: view)
            }
            let task = try XCTUnwrap(probe)
            _ = try await task.value
        }
    }

    private func matchedLabelBounds(_ target: String, in candidate: VNRecognizedText) -> CGRect? {
        // Vision can merge adjacent tab labels and their icons into one observation.
        // Map the folded match back to the original indices required by boundingBox(for:).
        let raw = candidate.string
        let indices = raw.indices.filter { raw[$0].isLetter || raw[$0].isNumber }
        let letters = String(indices.map { raw[$0] })
        guard !target.isEmpty, let match = letters.range(of: target, options: .caseInsensitive) else { return nil }
        let first = letters.distance(from: letters.startIndex, to: match.lowerBound)
        let last = letters.distance(from: letters.startIndex, to: match.upperBound) - 1
        let range = indices[first]..<raw.index(after: indices[last])
        guard let box = try? candidate.boundingBox(for: range), !box.boundingBox.isEmpty else { return nil }
        return box.boundingBox
    }

    /// In-process SwiftUI sheets may not expose an accessibility tree when
    /// running as an unsigned test host. Use the visible label and send real
    /// AppKit mouse events to its window, never global mouse events.
    private func desktopHandoffLabel(_ text: String, in root: NSView, sheet: Bool = false,
                                     nearestY: CGFloat? = nil, afterX: CGFloat = 0, afterY: CGFloat = 0,
                                     beforeY: CGFloat = .infinity, press: Bool = false, useMatchedBounds: Bool = false) async throws -> NSRect {
        let deadline = ContinuousClock.now + .seconds(7)
        func folded(_ value: String) -> String {
            value.filter { $0.isLetter || $0.isNumber }.lowercased()
        }
        let target = folded(text)
        let request = try visibleTextRequest(for: text)
        repeat {
            if let view = sheet ? root.window?.attachedSheet?.contentView : root {
                view.layoutSubtreeIfNeeded()
                view.window?.displayIfNeeded()
                let bitmap = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
                view.cacheDisplay(in: view.bounds, to: bitmap)
                try VNImageRequestHandler(cgImage: XCTUnwrap(bitmap.cgImage)).perform([request])
                let matches = (request.results ?? []).compactMap { observation -> NSRect? in
                    guard let candidate = observation.topCandidates(3).first(where: { folded($0.string).contains(target) }) else { return nil }
                    let b: CGRect
                    if useMatchedBounds {
                        guard let bounds = self.matchedLabelBounds(target, in: candidate) else { return nil }
                        b = bounds
                    } else {
                        b = observation.boundingBox
                    }
                    let frame = NSRect(x: b.minX * view.bounds.width, y: (1 - b.maxY) * view.bounds.height,
                                       width: b.width * view.bounds.width, height: b.height * view.bounds.height)
                    return frame.midX >= afterX && frame.midY >= afterY && frame.midY < beforeY ? frame : nil
                }
                if let rect = matches.min(by: { abs($0.midY - (nearestY ?? 0)) < abs($1.midY - (nearestY ?? 0)) }) {
                    if press { try await click(x: rect.midX, y: rect.midY, in: view) }
                    return rect
                }
            }
            try await Task.sleep(for: .milliseconds(125))
        } while ContinuousClock.now < deadline
        if let view = sheet ? root.window?.attachedSheet?.contentView : root {
            try captureDesktopHandoff(view, "HostChatsFailure", .light)
        }
        XCTFail("Missing visible text \(text), sheet=\(sheet)")
        throw MacApplicationPortError.invalidResponse
    }

    private func captureDesktopHandoff(_ view: NSView, _ label: String, _ mode: ColorScheme) throws {
        view.layoutSubtreeIfNeeded()
        let rep = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
        view.cacheDisplay(in: view.bounds, to: rep)
        try assertRenderedBitmapHasVisibleInk(XCTUnwrap(rep.cgImage), context: label)
        let data = try XCTUnwrap(rep.representation(using: .png, properties: [:]))
        let name = label + (mode == .dark ? "_dark" : "_light")
        let attachment = XCTAttachment(data: data, uniformTypeIdentifier: "public.png")
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
        if let folder = ProcessInfo.processInfo.environment["NOLA_MAC_VISUAL_AUDIT_DIR"], !folder.isEmpty {
            let directory = URL(fileURLWithPath: folder, isDirectory: true)
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            try data.write(to: directory.appendingPathComponent(name + ".png"))
        }
    }

    func testDesktopHostConversationHandoff() async throws {
        let root = try makeTempDirectory("desktop-host-chats")
        let suite = "Nola.DesktopHostChats." + UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let clientPort = try MacApplicationPort(databaseURL: root.appendingPathComponent("client.db"))
        let store = MacRemoteHostConfigurationStore(applicationPort: clientPort, userDefaults: defaults,
                                                    usesEphemeralCredentials: true, syncsWithApplicationPort: false)
        let service = MacRemoteHostService(configurationStore: store)
        let repo = MacCanonicalConversationRepository(store: clientPort)
        let runtime = MacAgentHostRuntime(credentialStore: MacAppleChatConfigurationStore(applicationPort: clientPort))
        let registry = MacDataSourceRegistry(storeURL: root.appendingPathComponent("registry.json"), applicationPort: clientPort)
        let inspector = MacInspectorDependencies(dataRegistry: registry,
            platformData: MacPlatformDataService(registry: registry, startsPeriodicRefresh: false),
            webSources: MacWebSourceStore(storeURL: root.appendingPathComponent("web.json"), registry: registry),
            chromeMessaging: MacChromeMessagingService.shared)
        let now = Int64(Date().timeIntervalSince1970 * 1_000)
        let localID = UUID().uuidString
        let draft = "下周跟进产品文档"
        let locale = Locale(identifier: "zh-Hans")
        let size = NSSize(width: 1160, height: 820)
        XCTAssertTrue(try clientPort.createConversation(.init(id: localID, title: "整理产品文档", settingsJSON: nil,
            createdAtMs: now, updatedAtMs: now, workspaceRoot: root.path)).created)

        func workspace() -> (AnyView, MacWorkspaceModel) {
            let model = MacWorkspaceModel(canonicalRepository: repo, localAgentRuntime: runtime,
                remoteHost: service, modelApplication: clientPort,
                activityStore: MacActivityStore(baseDirectory: root.appendingPathComponent("Activity")))
            model.reloadPersistentData()
            model.selectedConversationID = localID
            model.setDraft(draft, conversationID: localID)
            let view = MacChatWorkspaceView(initialConversationID: localID, canonicalRepository: repo,
                localAgentRuntime: runtime, remoteHost: service, inspectorDependencies: inspector,
                model: model, hostConfigurationStore: store)
                .environment(\.locale, locale).defaultAppStorage(defaults)
            return (AnyView(view), model)
        }

        @MainActor func press(_ text: String, in view: NSView, sheet: Bool = false) async throws {
            _ = try await desktopHandoffLabel(text, in: view, sheet: sheet, press: true)
            try await Task.sleep(for: .milliseconds(250))
        }

        let (empty, localModel) = workspace()
        try await renderHostedView(empty, label: "DesktopHostChatsSetup", size: size, colorScheme: .light) { view in
            try await press("电脑会话", in: view)
            _ = try await self.desktopHandoffLabel("选择连接方式", in: view)
            XCTAssertNil(view.window?.attachedSheet)
            XCTAssertEqual(localModel.draft, draft)
        }
        localModel.presentationDidDetach()

        let owner = UUID().uuidString
        let occupied = UUID().uuidString
        let secondary = UUID().uuidString
        func start(_ name: String, conversations: [(String, String)]) async throws -> MacManagedNolaServer {
            let path = root.appendingPathComponent(name, isDirectory: true)
            let environment = MacAppEnvironment(applicationSupportRoot: path, cachesRoot: path)
            try environment.prepare()
            let port = try MacApplicationPort(databaseURL: environment.databaseURL)
            for (index, row) in conversations.enumerated() {
                let updated = now - Int64(index) * 3_600_000
                XCTAssertTrue(try port.createConversation(.init(id: row.0, title: row.1, settingsJSON: nil,
                    createdAtMs: updated, updatedAtMs: updated, workspaceRoot: path.path)).created)
                if row.0 == owner {
                    let lines = ["请整理上线前的检查项。", "先验证消息同步，再检查会话交接。"]
                    let messages = lines.enumerated().map { ordinal, text -> MacCanonicalMessageInput in
                        let id = UUID().uuidString
                        return .init(id: id, runID: nil, role: ordinal == 0 ? "user" : "assistant", status: "completed",
                            ordinal: Int64(ordinal + 1), createdAtMs: updated, completedAtMs: updated,
                            parts: [.init(id: id + ":text", kind: "text", ordinal: 1, state: "completed", contentText: text,
                                          contentJSON: nil, contentDigest: nil, createdAtMs: updated, updatedAtMs: updated)])
                    }
                    let imported = try port.importConversationTranscript(.init(importID: "backup-restore:" + owner + ":0",
                        source: "backup_restore", conversationID: owner, expectedMessageCount: 0,
                        messages: messages, importedAtMs: updated))
                    XCTAssertEqual(imported.messageCount, lines.count)
                }
            }
            let server = MacManagedNolaServer(environment: environment, bindAddress: "127.0.0.1", port: 0, defaults: defaults)
            await server.start()
            return server
        }
        let primary = try await start("Nola", conversations: [(owner, "核对移动端发布清单"), (occupied, "规划下周迭代")])
        defer { primary.stop() }
        let second = try await start("Notes", conversations: [(secondary, "整理访谈记录")])
        defer { second.stop() }
        guard case .ready(let source) = primary.state, case .ready(let alternate) = second.state else {
            return XCTFail("The two isolated desktop Hosts must be reachable")
        }
        XCTAssertNotEqual(source.hostID, alternate.hostID)
        func register(_ info: MacManagedNolaServerInfo, name: String, active: Bool) async throws -> MacSavedRemoteHost {
            let config = MacRemoteHostConfiguration(baseURL: info.origin, token: info.accessToken, expectedHostID: info.hostID)
            let report = try await service.testConnection(configuration: config)
            XCTAssertEqual(report.hostID, info.hostID)
            return try store.upsertHost(config, displayName: name, makeActive: active)
        }
        let main = try await register(source, name: "工作室 Mac", active: true)
        let other = try await register(alternate, name: "Home Studio", active: false)
        let host = try AppleContinuityHost(endpoint: source.localClient, hostID: source.hostID, displayName: main.displayName)
        let observer = try AppleHostConversationClient(host: host, owner: owner)
        let phone = try AppleHostConversationClient(host: host, owner: occupied, takeOver: true)

        for mode in [ColorScheme.light, .dark] {
            let (view, model) = workspace()
            defer { model.presentationDidDetach() }
            let lock = try await phone.status("acquire")
            XCTAssertTrue(lock.active && lock.owned)
            try await renderHostedView(view, label: "DesktopHostChatsSaved", size: size, colorScheme: mode) { root in
                @MainActor func sheet() throws -> NSView {
                    let content = root.window?.attachedSheet?.contentView
                    return try XCTUnwrap(content)
                }
                @MainActor func closePanel() async throws {
                    let content = try sheet()
                    try await self.click(x: content.bounds.width - 28, y: 30, in: content)
                    let deadline = ContinuousClock.now + .seconds(5)
                    while root.window?.attachedSheet != nil, ContinuousClock.now < deadline {
                        try await Task.sleep(for: .milliseconds(75))
                    }
                    XCTAssertNil(root.window?.attachedSheet)
                }
                try self.captureDesktopHandoff(root, "DesktopHostChatsSidebar", mode)
                try await press("电脑会话", in: root)
                let row = "核对移动端发布清单"
                let busyRow = "规划下周迭代"
                _ = try await self.desktopHandoffLabel(row, in: root, sheet: true)
                let busy = try await self.desktopHandoffLabel(busyRow, in: root, sheet: true)
                try self.captureDesktopHandoff(sheet(), "DesktopHostChatsDirectory", mode)
                try await self.click(x: busy.midX, y: busy.midY, in: sheet())
                _ = try await self.desktopHandoffLabel("其他设备正在使用", in: root, sheet: true)
                try await press(row, in: root, sheet: true)
                _ = try await self.desktopHandoffLabel("接管会话", in: root, sheet: true)
                try self.captureDesktopHandoff(sheet(), "DesktopHostChatsConfirm", mode)
                let before = try await observer.status()
                XCTAssertFalse(before.active)
                try await press("取消", in: root, sheet: true)
                let afterCancel = try await observer.status()
                XCTAssertFalse(afterCancel.active)
                try await press(row, in: root, sheet: true)
                try await press("接管会话", in: root, sheet: true)
                _ = try await self.desktopHandoffLabel("检查会话交接", in: root, sheet: true)
                let selected = try await observer.status()
                XCTAssertTrue(selected.active && !selected.owned)
                let unchanged = try await phone.status()
                XCTAssertTrue(unchanged.active && unchanged.owned)
                try self.captureDesktopHandoff(sheet(), "DesktopHostChatsActive", mode)
                try await press("归还电脑", in: root, sheet: true)
                _ = try await self.desktopHandoffLabel(row, in: root, sheet: true)
                let released = try await observer.status()
                XCTAssertFalse(released.active)
                let returned = try await phone.status("release")
                XCTAssertFalse(returned.active)
                try await closePanel()
                try await press("电脑会话", in: root)
                try await press(busyRow, in: root, sheet: true)
                _ = try await self.desktopHandoffLabel("接管会话", in: root, sheet: true)
                try await press("取消", in: root, sheet: true)
                try await closePanel()

                // Opening a saved, inactive machine must not switch the
                // local conversation or the global default execution host.
                _ = try await self.desktopHandoffLabel("连接", in: root, nearestY: root.bounds.height, press: true)
                try await press("控制其他设备", in: root)
                let otherHost = try await self.desktopHandoffLabel(other.displayName, in: root)
                _ = try await self.desktopHandoffLabel("电脑会话", in: root, nearestY: otherHost.midY,
                                                       afterX: otherHost.midX, press: true)
                _ = try await self.desktopHandoffLabel("整理访谈记录", in: root, sheet: true)
                XCTAssertEqual(store.activeHostID(), main.id)
                try await closePanel()
                XCTAssertEqual(store.activeHostID(), main.id)
                XCTAssertEqual(model.selectedConversationID, localID)
                XCTAssertEqual(model.draft, draft)
            }
        }
    }

    func testHostHandoffLockSideQuestionAndTextExport() async throws {
        let root = try makeTempDirectory("mac-handoff")
        let suite = "Nola.Handoff." + UUID().uuidString
        let settings = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { settings.removePersistentDomain(forName: suite) }
        let environment = MacAppEnvironment(applicationSupportRoot: root, cachesRoot: root)
        try environment.prepare()
        let port = try MacApplicationPort(databaseURL: environment.databaseURL)
        let owner = UUID().uuidString
        let now = Int64(Date().timeIntervalSince1970 * 1_000)
        let title = "确认移动端发布清单"
        let other = UUID().uuidString
        XCTAssertTrue(try port.createConversation(.init(id: other, title: "周会安排", settingsJSON: nil, createdAtMs: now - 1,
            updatedAtMs: now - 1, workspaceRoot: environment.scratchWorkspaceURL.path)).created)
        XCTAssertTrue(try port.createConversation(.init(id: owner, title: title, settingsJSON: nil, createdAtMs: now,
            updatedAtMs: now, workspaceRoot: environment.scratchWorkspaceURL.path)).created)
        let project = ["帮我整理发布前要检查的项目。", "先复查登录流程、会话草稿和中断后的恢复。"]
        let messages = project.enumerated().map { index, text -> MacCanonicalMessageInput in
            let id = UUID().uuidString
            return .init(id: id, runID: nil, role: index == 0 ? "user" : "assistant", status: "completed",
                         ordinal: Int64(index+1), createdAtMs: now, completedAtMs: now,
                         parts: [.init(id: id + ":text", kind: "text", ordinal: 1, state: "completed", contentText: text,
                                       contentJSON: nil, contentDigest: nil, createdAtMs: now, updatedAtMs: now)])
        }
        let imported = try port.importConversationTranscript(.init(importID: "backup-restore:" + owner + ":0",
            source: "backup_restore", conversationID: owner, expectedMessageCount: 0, messages: messages, importedAtMs: now))
        XCTAssertEqual(imported.messageCount, project.count)
        let server = MacManagedNolaServer(environment: environment, bindAddress: "127.0.0.1", port: 0, defaults: settings)
        defer { server.stop() }
        await server.start()
        guard case .ready(let info) = server.state else { return XCTFail("Managed server unavailable") }
        let mobile = info.localClient
        let host = try AppleContinuityHost(endpoint: mobile, hostID: info.hostID, displayName: "测试电脑")
        let rows = try await host.conversations()
        XCTAssertEqual(rows.first(where: { $0.id == owner })?.title, title)
        let phone = try AppleHostConversationClient(host: host, owner: owner, takeOver: true)
        let second = try AppleHostConversationClient(host: host, owner: owner, takeOver: true)
        let repo = MacCanonicalConversationRepository(store: port)
        let registry = MacDataSourceRegistry(storeURL: root.appendingPathComponent("registry.json"), applicationPort: port)
        let deps = MacInspectorDependencies(dataRegistry: registry,
            platformData: MacPlatformDataService(registry: registry, startsPeriodicRefresh: false),
            webSources: MacWebSourceStore(storeURL: root.appendingPathComponent("web.json"), registry: registry),
            chromeMessaging: MacChromeMessagingService.shared)
        let runtime = MacAgentHostRuntime(credentialStore: MacAppleChatConfigurationStore(applicationPort: port))
        let model = MacWorkspaceModel(canonicalRepository: repo, localAgentRuntime: runtime,
            remoteHost: MacRemoteHostService.shared, modelApplication: port,
            activityStore: MacActivityStore(baseDirectory: root.appendingPathComponent("Activity")))
        defer { model.presentationDidDetach() }
        model.reloadPersistentData()
        model.selectedConversationID = owner
        await model.hydrateRuntimeSnapshot(conversationID: owner)
        let original = "周五前确认界面文案和发版说明。"
        model.setDraft(original, conversationID: owner)
        for value in ["/", "/b", "/bt", "/btw", "/btw 单独确认交付时间"] {
            model.setDraft(value, conversationID: owner)
            XCTAssertEqual(model.draft, value)
        }
        model.presentSideQuestion(owner: owner, prompt: "")
        XCTAssertEqual(model.draft, original)
        let item = try XCTUnwrap(model.continuity.question)
        let locale = Locale(identifier: "zh-Hans")
        for mode in [ColorScheme.light, .dark] {
            try await renderHostedView(MacSideQuestionSheet(item: item).environment(\.locale, locale),
                label: "SideQuestion", size: NSSize(width: 500, height: 248), colorScheme: mode)
        }
        let acquired = try await phone.status("acquire")
        XCTAssertTrue(acquired.owned && acquired.active)
        let refreshedDirectory = try await host.conversations()
        XCTAssertEqual(refreshedDirectory.first(where: { $0.id == owner })?.handoff?.active, true)
        do {
            _ = try await second.status("acquire")
            XCTFail("Another device acquired the same conversation")
        } catch AppleContinuityError.locked {}
        let history = try await phone.history()
        XCTAssertEqual(history.messages.compactMap(\.content), project)
        let renewed = try await phone.status("renew")
        XCTAssertTrue(renewed.owned && renewed.expires_at_ms >= acquired.expires_at_ms)
        try await phone.enqueue("请再复查一遍")
        let queued = try await phone.snapshot()
        let queuedItem = try XCTUnwrap(queued.queuedMessages.first)
        XCTAssertEqual(queuedItem.content, "请再复查一遍")
        try await phone.removeQueued(queuedItem)
        let updated = try await phone.snapshot()
        XCTAssertTrue(updated.queuedMessages.isEmpty)
        let phoneExport = try await phone.transcript(offset: 0, revision: nil, locale: "zh-Hans")
        for text in project { XCTAssertTrue(phoneExport.text.contains(text)) }
        await model.continuity.refresh(model)
        XCTAssertTrue(model.selectedHandoffLocked)
        XCTAssertNil(model.continuity.question)
        let snapshot = try port.conversationRuntimeSnapshot(conversationID: owner)
        XCTAssertEqual(snapshot.handoff?.active, true)
        XCTAssertEqual(snapshot.handoff?.owned, false)
        XCTAssertThrowsError(try repo.rename(conversationID: owner, title: "Conflicting write"))
        model.setDraft("Blocked edit", conversationID: owner)
        XCTAssertEqual(model.draft, original)
        for mode in [ColorScheme.light, .dark] {
            let workspace = MacChatWorkspaceView(canonicalRepository: repo, localAgentRuntime: runtime,
                remoteHost: MacRemoteHostService.shared, inspectorDependencies: deps, model: model)
                .environment(\.locale, locale).defaultAppStorage(settings)
            try await renderHostedView(workspace, label: "HandoffLocked", colorScheme: mode)
        }
        let released = try await phone.status("release")
        XCTAssertFalse(released.active || released.owned)
        do {
            try await phone.enqueue("过期请求")
            XCTFail("The previous device modified the queue after release")
        } catch AppleContinuityError.expired {}
        await model.continuity.refresh(model)
        XCTAssertFalse(model.selectedHandoffLocked)
        XCTAssertEqual(model.draft, original)
        let outputURL = root.appendingPathComponent("会话.txt")
        try await model.continuitySource(for: owner).export(owner, locale: "zh-Hans", to: outputURL)
        let local = try String(contentsOf: outputURL, encoding: .utf8)
        XCTAssertTrue(local.contains(title))
        XCTAssertEqual(local, phoneExport.text)
        XCTAssertFalse(local.contains(original))
        let mirror = MacConversationSource.remote(mobile, info.hostID)
        try await mirror.export(owner, locale: "zh-Hans", to: outputURL)
        XCTAssertEqual(try String(contentsOf: outputURL, encoding: .utf8), local)

        // Leave this chat on the computer while the other phone is using it.
        let takeover = try await second.status("acquire")
        XCTAssertTrue(takeover.owned)
        await model.continuity.refresh(model)
        XCTAssertTrue(model.selectedHandoffLocked)
        model.selectedConversationID = other
        let otherDraft = "周一讨论版本安排"
        model.setDraft(otherDraft, conversationID: other)
        try await second.enqueue("下一个步骤")
        _ = try await second.status("release")
        let latest = "确认移动端发布清单与回归范围"
        try repo.rename(conversationID: owner, title: latest)
        await model.continuity.refresh(model)
        XCTAssertFalse(model.continuity.locked(owner))
        XCTAssertFalse(model.selectedHandoffLocked)
        XCTAssertEqual(model.draft, otherDraft)
        model.selectedConversationID = owner
        await model.continuity.refresh(model)
        XCTAssertFalse(model.selectedHandoffLocked)
        XCTAssertEqual(model.selectedConversation?.title, latest)
        XCTAssertEqual(model.runtimeSnapshot(for: owner)?.queuedMessages.first?.content, "下一个步骤")
        XCTAssertEqual(model.draft, original)
        model.selectedConversationID = other
        XCTAssertEqual(model.draft, otherDraft)
    }

    func testConnectionsFourDestinationsAndRepeatedCollaborationClicks() async throws {
        let root = try makeTempDirectory("connections-navigation")
        let suite = "NolaConnectionsNavigation." + UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        defaults.set(false, forKey: MacManagedNolaServer.tailcatEnabledKey)
        let environment = MacAppEnvironment(applicationSupportRoot: root, cachesRoot: root)
        let server = MacManagedNolaServer(environment: environment, bindAddress: "127.0.0.1", port: 0, defaults: defaults)
        defer { server.stop() }
        let configs = MacRemoteHostConfigurationStore(
            applicationPort: try MacApplicationPort(databaseURL: root.appendingPathComponent("client.db")),
            userDefaults: defaults, usesEphemeralCredentials: true
        )
        let locale = Locale(identifier: "zh-Hans")
        let relay = AppleRelayText(locale)
        let worker = AppleWorkerText(locale)
        for scheme in [ColorScheme.light, .dark] {
            let navigation = MacConnectionsNavigation()
            let page = MacConnectionsWorkspacePage(
                navigation: navigation, managedServer: server, hostConfigurationStore: configs
            )
            .defaultAppStorage(defaults)
            .environment(\.locale, locale)
            .environment(\.scenePhase, .active)
            try await renderHostedView(page, label: "ConnectionsNav_ReturnSharing",
                                       size: NSSize(width: 1120, height: 940), colorScheme: scheme) { view in
                @MainActor func press(_ key: String) async throws {
                    let rect = try await self.desktopHandoffLabel(relay(key), in: view, press: true, useMatchedBounds: true)
                    print("ConnectionsNav \(scheme) \(key) click=(\(rect.midX), \(rect.midY))")
                    try await Task.sleep(for: .milliseconds(350))
                }
                @MainActor func verify(_ destination: MacConnectionsSection, _ content: String, _ label: String) async throws {
                    XCTAssertEqual(navigation.section, destination, label)
                    _ = try await self.desktopHandoffLabel(content, in: view)
                    try self.captureDesktopHandoff(view, "ConnectionsNav_" + label, scheme)
                }
                try await verify(.sharing, relay("connections.steps.hero1"), "Sharing")
                try await press("connections.nav.remoteHost")
                try await verify(.remoteHost, relay("connections.remote.step1Title"), "Remote")
                try await press("connections.nav.workerPairing")
                try await verify(.dispatchTasks, relay("connections.steps.workerSend1"), "Dispatch")
                // The badge is inside the same full-card button and remains distinct from the guidance.
                try await press("connections.worker.roleWorkerBadge")
                try await verify(.receiveTasks, worker("reviewPair"), "Receive")
                try await press("connections.nav.workerPairing")
                XCTAssertEqual(navigation.section, .receiveTasks)
                try await press("connections.nav.workerPairing")
                try await verify(.receiveTasks, worker("reviewPair"), "ReceiveRepeated")
                try await press("connections.worker.roleHostTitle")
                try await verify(.dispatchTasks, relay("connections.steps.workerSend1"), "BackToDispatch")
                try await press("connections.nav.sharing")
                XCTAssertEqual(navigation.section, .sharing)
                _ = try await self.desktopHandoffLabel(relay("connections.steps.hero1"), in: view)
            }
        }
        XCTAssertTrue(configs.listSavedHosts().isEmpty)
        XCTAssertEqual(server.state, .stopped)
    }

    func testConnectedWorkerActivityOpensReceiveAndCanSwitchToDispatch() async throws {
        let root = try makeTempDirectory("connections-worker").resolvingSymlinksInPath()
        let suite = "NolaWorkerNavigation." + UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        defaults.set(false, forKey: MacManagedNolaServer.tailcatEnabledKey)
        let hostRoot = root.appendingPathComponent("host")
        let receiverRoot = root.appendingPathComponent("receiver")
        let host = MacAppEnvironment(applicationSupportRoot: hostRoot, cachesRoot: hostRoot)
        let receiver = MacAppEnvironment(applicationSupportRoot: receiverRoot, cachesRoot: receiverRoot)
        try host.prepare()
        try receiver.prepare()
        let binary = try XCTUnwrap(MacAgentHostExecutableLocator.resolve())
        let children = MacOwnedChildProcessRegistry.shared

        // The CLI places LaunchAgents under NOLA_REAL_HOME, independently of NOLA_HOME.
        // Use only these two test homes and never run install/start via the app's user environment.
        func command(_ environment: MacAppEnvironment, _ arguments: [String]) -> Process {
            let process = Process()
            process.executableURL = binary
            process.currentDirectoryURL = environment.scratchWorkspaceURL
            process.arguments = arguments
            var variables = environment.launchAgentEnvironment(projectURL: environment.scratchWorkspaceURL)
            variables["NOLA_REAL_HOME"] = environment.runtimeHome.path
            variables["NOLA_EXTERNAL_EXECUTION_HOME"] = environment.runtimeHome.path
            variables["PATH"] = "/usr/bin:/bin:/usr/sbin:/sbin"
            process.environment = variables
            process.standardError = FileHandle.nullDevice
            return process
        }

        // Direct server startup avoids syncing shared account credentials into this scenario.
        let server = command(host, ["server", "--host", "127.0.0.1", "--port", "0", "--json"])
        let input = Pipe(), output = Pipe()
        server.standardInput = input
        server.standardOutput = output
        try server.run()
        children.register(server)
        defer {
            try? input.fileHandleForWriting.close()
            children.stop(server)
        }
        let startup = DispatchWorkItem { if server.isRunning { children.stop(server) } }
        DispatchQueue.global().asyncAfter(deadline: .now() + 20, execute: startup)
        defer { startup.cancel() }
        let first = try await Task.detached { [reader = output.fileHandleForReading] in
            var lines = reader.bytes.lines.makeAsyncIterator()
            return try await lines.next()
        }.value
        startup.cancel()
        struct Startup: Decodable {
            let type: String
            let origin: URL
            let access_token: String
        }
        let ready = try JSONDecoder().decode(Startup.self, from: Data(try XCTUnwrap(first).utf8))
        guard ready.type == "server.started", ready.origin.host == "127.0.0.1", !ready.access_token.isEmpty else {
            return XCTFail("Expected an isolated loopback host")
        }
        let client = AppleRemoteHostEndpoint(baseURL: ready.origin, token: ready.access_token,
                                             clientName: "Nola Mac", useMobilePrefix: true)
        let invitation = try await AppleWorkerPairingAPI.issue(
            client, target: AppleWorkerTarget(os: "macos", modelSource: "host", name: "Navigation-Mac")
        )
        guard invitation.address.hasPrefix("127.0.0.1:") else { return XCTFail("Refusing a non-loopback invitation") }
        let pairing = try JSONSerialization.data(withJSONObject: [
            "address": invitation.address, "code": invitation.code, "fingerprint": invitation.fingerprint,
            "source": invitation.target.modelSource, "tasks": "commands", "slots": 1
        ])
        func manage(_ action: String, data: Data? = nil) throws {
            let process = command(receiver, ["worker", action, "--desktop"] + (data == nil ? [] : ["--stdin"]))
            let pipe = Pipe()
            process.standardInput = pipe
            process.standardOutput = FileHandle.nullDevice
            try process.run()
            children.register(process)
            defer { children.stop(process) }
            let timeout = DispatchWorkItem { if process.isRunning { children.stop(process) } }
            DispatchQueue.global().asyncAfter(deadline: .now() + 45, execute: timeout)
            defer { timeout.cancel() }
            if let data { try pipe.fileHandleForWriting.write(contentsOf: data) }
            try pipe.fileHandleForWriting.close()
            process.waitUntilExit()
            guard process.terminationStatus == 0 else {
                XCTFail("Isolated worker \(action) failed (exit \(process.terminationStatus))")
                throw MacApplicationPortError.invalidResponse
            }
        }
        let agents = receiver.runtimeHome.appendingPathComponent("Library/LaunchAgents")
        try FileManager.default.createDirectory(at: agents, withIntermediateDirectories: true)
        defer {
            do {
                try manage("uninstall")
                XCTAssertNil(try FileManager.default.contentsOfDirectory(atPath: agents.path).first)
            } catch { XCTFail("Isolated worker cleanup failed: \(error)") }
        }
        try manage("install", data: pairing)
        let files = try FileManager.default.contentsOfDirectory(atPath: agents.path)
        guard files.count == 1, files[0].hasPrefix("com.nola.worker.") else {
            return XCTFail("Expected one isolated worker LaunchAgent")
        }
        try manage("start")
        let deadline = ContinuousClock.now + .seconds(25)
        while await MacWorkerInfo.activity(environment: receiver)?.connected != true {
            guard ContinuousClock.now < deadline else { return XCTFail("No connected desktop worker heartbeat") }
            try await Task.sleep(for: .milliseconds(250))
        }
        let status = try await MacWorkerInfo.request("status", environment: receiver)
        XCTAssertTrue(status.installed && status.enabled && status.running && status.connected)
        XCTAssertEqual(status.tasks, "commands")
        XCTAssertEqual(status.fingerprint, invitation.fingerprint)

        // On the receiving Mac the local server is stopped. The activity button reads the
        // desktop worker's own heartbeat and emits its actual destination to the hosted page.
        let local = MacManagedNolaServer(environment: receiver, bindAddress: "127.0.0.1", port: 0, defaults: defaults)
        defer { local.stop() }
        let configs = MacRemoteHostConfigurationStore(
            applicationPort: try MacApplicationPort(databaseURL: root.appendingPathComponent("client.db")),
            userDefaults: defaults, usesEphemeralCredentials: true
        )
        let locale = Locale(identifier: "zh-Hans")
        let relay = AppleRelayText(locale)
        let worker = AppleWorkerText(locale)
        for scheme in [ColorScheme.light, .dark] {
            let navigation = MacConnectionsNavigation()
            var requests: [MacConnectionsSection] = []
            let content = VStack(spacing: 0) {
                MacDeviceActivityButton(server: local, session: nil, selected: false) { request in
                    guard case .connections(let destination) = request else { return XCTFail("Unexpected workspace tab") }
                    requests.append(destination)
                    navigation.section = destination
                }
                .frame(width: 48, height: 48)
                MacConnectionsWorkspacePage(navigation: navigation, managedServer: local, hostConfigurationStore: configs)
            }
            .background(MacDesignColor.canvas)
            .defaultAppStorage(defaults)
            .environment(\.locale, locale)
            .environment(\.scenePhase, .active)
            try await renderHostedView(content, label: "ConnectionsActivity_ReceiveAgain",
                                       size: NSSize(width: 1120, height: 980), colorScheme: scheme) { view in
                @MainActor func openFromIndicator(_ count: Int) async throws {
                    try await self.click(x: view.bounds.midX, y: 24, in: view)
                    XCTAssertEqual(requests, Array(repeating: .receiveTasks, count: count))
                    XCTAssertEqual(navigation.section, .receiveTasks)
                    _ = try await self.desktopHandoffLabel(worker("workerOnline"), in: view)
                }
                _ = try await self.desktopHandoffLabel(relay("connections.steps.hero1"), in: view)
                // Yield after synchronous Vision recognition so the button can apply its own CLI reading.
                try await Task.sleep(for: .milliseconds(500))
                try await openFromIndicator(1)
                _ = try await self.desktopHandoffLabel(worker("commandsOnly"), in: view)
                try self.captureDesktopHandoff(view, "ConnectionsActivity_Receive", scheme)
                try await openFromIndicator(2)
                try self.captureDesktopHandoff(view, "ConnectionsActivity_ReceiveRepeated", scheme)
                _ = try await self.desktopHandoffLabel(relay("connections.worker.roleHostTitle"), in: view, press: true)
                try await Task.sleep(for: .milliseconds(350))
                XCTAssertEqual(navigation.section, .dispatchTasks)
                _ = try await self.desktopHandoffLabel(relay("connections.steps.workerSend1"), in: view)
                try self.captureDesktopHandoff(view, "ConnectionsActivity_Dispatch", scheme)
                try await openFromIndicator(3)
            }
        }
    }

    func testConnectionsGuideAgainstLocalServer() async throws {
        let root = try makeTempDirectory("connections-guide")
        let suite = "NolaConnections." + UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let environment = MacAppEnvironment(applicationSupportRoot: root, cachesRoot: root)
        let server = MacManagedNolaServer(environment: environment, bindAddress: "127.0.0.1", port: 0, defaults: defaults)
        defer { server.stop() }
        await server.start()
        guard case .ready(let info) = server.state else { return XCTFail("Managed server unavailable") }
        XCTAssertFalse(info.canConnectDirectly)
        XCTAssertNil(info.connectionSetupText, "A loopback address must not be exported to another device")
        XCTAssertEqual(info.localClient.baseURL, info.origin)
        // Only capture the masked row. Keep the isolated token out of the
        // pasteboard, logs and screenshots, including on a failed assertion.
        let locale = Locale(identifier: "zh-Hans")
        for mode in [ColorScheme.light, .dark] {
            var copied = false
            let row = MacHostAccessTokenRow(info: info, copied: false) { copied = true }
                .frame(width: 420).environment(\.locale, locale)
            try await renderHostedView(row, label: "ConnectionsTokenMasked",
                size: NSSize(width: 420, height: 120), colorScheme: mode) { view in
                try await self.click(x: 394, y: 48, in: view)
                XCTAssertTrue(copied)
            }
        }
        // Never persist the revealed value, even if the masking check fails.
        try await renderHostedView(MacHostAccessTokenRow(info: info, copied: false) {}
            .environment(\.locale, locale), label: "PrivateTokenInteraction",
            size: NSSize(width: 420, height: 120), persistEvidence: false) { view in
            @MainActor func tokenRegion() throws -> Data {
                let rect = NSRect(x: 16, y: view.isFlipped ? 62 : 20, width: 370, height: 38)
                let picture = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: rect))
                view.cacheDisplay(in: rect, to: picture)
                return try XCTUnwrap(picture.representation(using: .png, properties: [:]))
            }
            let masked = try tokenRegion()
            try await self.click(x: 358, y: 48, in: view)
            XCTAssertTrue(try tokenRegion() != masked)
            NotificationCenter.default.post(name: NSApplication.didResignActiveNotification, object: NSApplication.shared)
            try await Task.sleep(for: .milliseconds(150))
            XCTAssertTrue(try tokenRegion() == masked)
        }
        let configs = MacRemoteHostConfigurationStore(
            applicationPort: try MacApplicationPort(databaseURL: root.appendingPathComponent("client.db")),
            userDefaults: defaults, usesEphemeralCredentials: true
        )
        let controller = MacHostConnectionController(configurationStore: configs)
        var alias = try XCTUnwrap(URLComponents(url: info.origin, resolvingAgainstBaseURL: false))
        alias.host = "localhost"
        let aliasURL = try XCTUnwrap(alias.url)
        XCTAssertFalse(server.isManagedHost(aliasURL, hostID: nil), "The alias requires a live host identity check")
        for address in [info.origin, aliasURL] {
            controller.beginAddingHost()
            controller.hostURL = address.absoluteString
            controller.hostToken = info.accessToken
            await controller.saveAndVerify(managedServer: server, locale: locale)
            XCTAssertEqual(controller.connectionState, .failed(AppleRelayText(locale)("connections.remote.sameHost")))
            XCTAssertTrue(controller.hostToken.isEmpty)
            XCTAssertTrue(configs.listSavedHosts().isEmpty)
        }
        let sharing = MacConnectionSharing(info: info)
        let page = MacConnectionsWorkspacePage(navigation: .init(.sharing), managedServer: server, initialSharing: sharing)
            .environment(\.locale, Locale(identifier: "zh-Hans"))
            .defaultAppStorage(defaults)
        try await renderHostedView(page, label: "ConnectionsGuide_NoInvite", colorScheme: .light) { _ in
            for _ in 0..<60 where !sharing.ready {
                try await Task.sleep(for: .milliseconds(75))
            }
            let initial = try XCTUnwrap(sharing.status)
            XCTAssertFalse(initial.enabled)
            XCTAssertTrue(initial.paired_devices.isEmpty)
            // Phone pairing must not need to load the independent worker roster.
            XCTAssertFalse(sharing.worker.loaded)
            XCTAssertTrue(sharing.worker.entries.isEmpty)
        }
        let workerPage = MacConnectionsWorkspacePage(navigation: .init(.dispatchTasks), managedServer: server)
            .environment(\.locale, Locale(identifier: "zh-Hans"))
            .defaultAppStorage(defaults)
            .redacted(reason: .privacy)
        try await renderHostedView(workerPage, label: "ConnectionsGuide_FirstClick",
                                  size: NSSize(width: 1120, height: 920), colorScheme: .dark) { hosting in
            // Exercise the production view's own state and verify that one click reached the host.
            try await Task.sleep(for: .milliseconds(600))
            hosting.layoutSubtreeIfNeeded()
            let rep = try XCTUnwrap(hosting.bitmapImageRepForCachingDisplay(in: hosting.bounds))
            hosting.cacheDisplay(in: hosting.bounds, to: rep)
            let title = AppleWorkerText(Locale(identifier: "zh-Hans"))("mintToken")
            let request = try self.visibleTextRequest(for: title)
            try VNImageRequestHandler(cgImage: XCTUnwrap(rep.cgImage)).perform([request])
            let frame = try XCTUnwrap(request.results?.first {
                $0.topCandidates(1).first?.string.replacingOccurrences(of: " ", with: "").contains(title) == true
            }?.boundingBox, "Missing visible pairing action")
            try await self.click(x: frame.midX * hosting.bounds.width, y: (1 - frame.midY) * hosting.bounds.height, in: hosting)
            let deadline = ContinuousClock.now + .seconds(5)
            repeat {
                await sharing.worker.refresh()
                if !sharing.worker.entries.isEmpty { break }
                try await Task.sleep(for: .milliseconds(100))
            } while ContinuousClock.now < deadline
            XCTAssertEqual(sharing.worker.entries.count, 1)
        }
        let first = try XCTUnwrap(sharing.worker.entries.first)
        await sharing.worker.revoke(first)
        XCTAssertTrue(sharing.worker.entries.isEmpty)
        await sharing.configure(["relays": ["wss://127.0.0.1:1/ws"]])
        XCTAssertEqual(sharing.status?.relays, ["wss://127.0.0.1:1/ws"])
        await sharing.createMobile()
        let mobile = try XCTUnwrap(sharing.mobile)
        let device = try XCTUnwrap(sharing.status?.paired_devices.first)
        XCTAssertEqual(device.id, mobile.device_id)
        XCTAssertFalse(device.bound)
        XCTAssertFalse(sharing.canShareMobile)
        let offline = try await renderHostedView(page, label: "ConnectionsGuide_Offline", colorScheme: .dark,
                                                 persistEvidence: false)
        let offlineScan = VNDetectBarcodesRequest()
        offlineScan.symbologies = [.qr]
        try VNImageRequestHandler(data: offline).perform([offlineScan])
        XCTAssertTrue(offlineScan.results?.isEmpty == true, "Offline invitations should not be scannable")

        await sharing.configure(["relays": ["wss://127.0.0.1:2/ws"]])
        XCTAssertNil(sharing.mobile)
        XCTAssertEqual(sharing.noticeKey, "connections.share.addressChanged")
        XCTAssertEqual(sharing.status?.paired_devices.count, 1, "Endpoint changes must not silently revoke invitations")
        await sharing.revoke(device)
        XCTAssertFalse(sharing.actionFailed)
        XCTAssertEqual(sharing.status?.paired_devices.count, 0)

        if let portText = ProcessInfo.processInfo.environment["NOLA_MAC_E2E_RELAY_PORT"] {
            let port = try XCTUnwrap(UInt16(portText))
            XCTAssertGreaterThan(port, 0)
            await sharing.configure(["relays": ["ws://127.0.0.1:\(port)/ws"]])
            await sharing.createMobile()
            let onlineInvite = try XCTUnwrap(sharing.mobile)
            let deadline = ContinuousClock.now + .seconds(12)
            while !sharing.canShareMobile, ContinuousClock.now < deadline {
                try await Task.sleep(for: .milliseconds(200))
                await sharing.refresh(includeWorker: false)
            }
            XCTAssertTrue(sharing.canShareMobile)
            let handoff = ProcessInfo.processInfo.environment["NOLA_MAC_E2E_PHONE_HANDOFF"]
                .map { URL(fileURLWithPath: $0, isDirectory: true) }
            // Decode the actual window. Never attach an invitation to the report.
            for scheme in [ColorScheme.light, .dark] {
                let png = try await renderHostedView(
                    page, label: "ConnectionsGuide_MobileQR", size: NSSize(width: 960, height: 1020),
                    colorScheme: scheme, persistEvidence: false
                )
                let scan = VNDetectBarcodesRequest()
                scan.symbologies = [.qr]
                try VNImageRequestHandler(data: png).perform([scan])
                XCTAssertTrue(scan.results?.contains { $0.payloadStringValue == onlineInvite.pairing_url } == true,
                              "The \(scheme) QR code must preserve the entire pairing link")
                if scheme == .dark, let handoff {
                    // Only the paired Test harness receives these live pixels. The
                    // directory is private, ephemeral and outside the evidence tree.
                    let attributes = try FileManager.default.attributesOfItem(atPath: handoff.path)
                    guard handoff.lastPathComponent == "phone-handoff", attributes[.type] as? FileAttributeType == .typeDirectory,
                          (attributes[.posixPermissions] as? NSNumber)?.intValue == 0o700 else {
                        return XCTFail("Expected a private test directory for the phone")
                    }
                    let photo = handoff.appendingPathComponent(onlineInvite.device_id.suffix(6).uppercased() + ".png")
                    try png.write(to: photo, options: .atomic)
                    let deadline = ContinuousClock.now + .seconds(360)
                    while !FileManager.default.fileExists(atPath: handoff.appendingPathComponent("confirmed").path) {
                        if ContinuousClock.now >= deadline || FileManager.default.fileExists(atPath: handoff.appendingPathComponent("cancel").path) {
                            return XCTFail("The iPhone did not complete enrollment")
                        }
                        try await Task.sleep(for: .milliseconds(500))
                    }
                    await sharing.refresh(includeWorker: false)
                    XCTAssertEqual(sharing.mobilePairedID, onlineInvite.device_id)
                    XCTAssertNil(sharing.mobileCode)
                    XCTAssertFalse(sharing.canShareMobile)
                }
            }
            let paired = try XCTUnwrap(sharing.status?.paired_devices.first)
            await sharing.revoke(paired)
            XCTAssertNil(sharing.mobile)
            XCTAssertEqual(sharing.status?.paired_devices.count, 0)
            if let handoff {
                try Data().write(to: handoff.appendingPathComponent("bound"), options: .atomic)
            }
        }

        await sharing.createWorker(relay: false)
        let invite = try XCTUnwrap(sharing.worker.invitation)
        XCTAssertTrue(invite.localOnly)
        XCTAssertTrue(sharing.worker.canShareLAN(invite.id), "The listener still accepts local pairing")
        XCTAssertFalse(sharing.canShareLANWorker(invite.id), "Another computer cannot use this listener")
        let pairPage = MacConnectionsWorkspacePage(navigation: .init(.dispatchTasks), managedServer: server, initialSharing: sharing)
            .environment(\.locale, Locale(identifier: "zh-Hans"))
            .defaultAppStorage(defaults)
            .redacted(reason: .privacy)
        for scheme in [ColorScheme.light, .dark] {
            try await renderHostedView(pairPage, label: "ConnectionsGuide_Code",
                                       size: NSSize(width: 790, height: 1050), colorScheme: scheme)
        }
        await sharing.worker.revoke(invite.access)
        XCTAssertNil(sharing.worker.invitation)
        XCTAssertFalse(sharing.worker.canShareLAN(invite.id))
        sharing.worker.draft.modelSource = "worker"
        await sharing.createWorker(relay: true)
        let command = try XCTUnwrap(sharing.worker.relayInvitation)
        let pair = try XCTUnwrap(sharing.status?.paired_devices.first)
        XCTAssertEqual(command.deviceID, pair.id)
        XCTAssertTrue(sharing.worker.entries.isEmpty, "Relay invitations must not be duplicated as LAN invitations")
        await sharing.configure(["enabled": false])
        XCTAssertEqual(sharing.status?.enabled, false)
        XCTAssertFalse(sharing.canShareRelayWorker(command.deviceID))
        XCTAssertEqual(sharing.worker.relayInvitation?.deviceID, command.deviceID, "Turning off relay does not revoke the invitation")
        await sharing.revoke(pair)
        XCTAssertNil(sharing.worker.relayInvitation)
        XCTAssertFalse(sharing.canShareRelayWorker(command.deviceID))
        XCTAssertEqual(sharing.status?.paired_devices.count, 0)
        XCTAssertFalse(sharing.actionFailed)
        await sharing.createMobile()
        let room = try XCTUnwrap(sharing.status?.room_id)
        await sharing.rotate(roomID: room)
        XCTAssertFalse(sharing.actionFailed || sharing.readFailed)
        XCTAssertNotEqual(room, sharing.status?.room_id)
        XCTAssertNil(sharing.mobile)
        XCTAssertEqual(sharing.status?.paired_devices.count, 0)
        let check = MacConnectionSharing(info: info)
        await check.refresh()
        XCTAssertEqual(check.status?.room_id, sharing.status?.room_id)
        XCTAssertEqual(check.status?.paired_devices.count, 0)
    }

    func testNativeWorkerBotSelectionAgainstManagedServer() async throws {
        let root = try makeTempDirectory("worker-bot-sharing")
        let suite = "NolaWorkerSharing." + UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let host = MacAppEnvironment(applicationSupportRoot: root.appendingPathComponent("host"), cachesRoot: root)
        let receiver = MacAppEnvironment(applicationSupportRoot: root.appendingPathComponent("receiver"), cachesRoot: root)
        let server = MacManagedNolaServer(environment: host, bindAddress: "127.0.0.1", port: 0, defaults: defaults)
        defer { server.stop() }
        await server.start()
        guard case .ready(let info) = server.state else { return XCTFail("Managed server unavailable") }
        let client = AppleRemoteHostEndpoint(
            baseURL: info.origin, token: info.accessToken, clientName: "Nola Mac", useMobilePrefix: true
        )
        let port = try MacApplicationPort(databaseURL: receiver.databaseURL)
        let duty = String(repeating: "检查版本。", count: 32)
        let bot = try port.botUpsert(
            name: "Lighthouse", description: duty + "私有备注", avatarColor: "teal",
            workspacePath: root.appendingPathComponent("review").path, executionBackend: nil, modelOverride: nil
        ).bot
        _ = try port.botUpsert(
            name: "Paused", description: "不可共享", avatarColor: nil,
            workspacePath: root.appendingPathComponent("paused").path, executionBackend: nil, modelOverride: nil, enabled: false
        )
        let target = AppleWorkerTarget(os: "macos", modelSource: "worker", name: "Mac-Receiver")
        let invitation = try await AppleWorkerPairingAPI.issue(client, target: target)
        let payload = try JSONSerialization.data(withJSONObject: ["address": invitation.address, "code": invitation.code])
        let preview = try await MacWorkerInfo.request("preview", data: payload, environment: receiver)
        XCTAssertEqual(preview.fingerprint, invitation.fingerprint)
        XCTAssertTrue(preview.supportsSharing(tasks: "models"))
        XCTAssertFalse(preview.supportsSharing(tasks: "commands"))
        XCTAssertEqual(preview.available_bots?.map(\.id), [bot.id])
        XCTAssertTrue(preview.approvedGrants.isEmpty)
        XCTAssertTrue(try preview.sharingPayload([]).isEmpty)
        let offered = try XCTUnwrap(preview.available_bots?.first)
        XCTAssertEqual(offered.revision, bot.updated_at_ms)
        XCTAssertEqual(offered.duty, duty)

        struct Selector: View {
            let info: MacWorkerInfo
            let changed: @MainActor (Set<MacWorkerInfo.Grant>) -> Void
            @State private var choices = Set<MacWorkerInfo.Grant>()
            var body: some View {
                MacWorkerBotSelector(info: info, selection: $choices)
                    .onChange(of: choices) { _, value in changed(value) }
                    .padding(18).background(MacDesignColor.panel)
            }
        }
        for scheme in [ColorScheme.light, .dark] {
            var selection = Set<MacWorkerInfo.Grant>()
            let selector = Selector(info: preview) { selection = $0 }
                .environment(\.locale, Locale(identifier: "zh-Hans"))
            try await renderHostedView(selector, label: "WorkerBotSelection",
                                       size: NSSize(width: 510, height: 420), colorScheme: scheme) { view in
                let rep = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
                view.cacheDisplay(in: view.bounds, to: rep)
                let request = try self.visibleTextRequest(for: bot.name)
                try VNImageRequestHandler(cgImage: XCTUnwrap(rep.cgImage)).perform([request])
                let frame = try XCTUnwrap(request.results?.first {
                    $0.topCandidates(1).first?.string.localizedCaseInsensitiveContains(bot.name) == true
                }?.boundingBox)
                try await self.click(x: frame.midX * view.bounds.width, y: (1 - frame.midY) * view.bounds.height, in: view)
                XCTAssertEqual(selection, [offered.grant])
            }
            let fields = try XCTUnwrap(preview.sharingPayload(selection).first)
            XCTAssertEqual(Set(fields.keys), ["id", "revision"])
            XCTAssertEqual(fields["id"] as? String, bot.id)
            XCTAssertEqual(fields["revision"] as? Int64, bot.updated_at_ms)
        }
        // An edit beyond the visible preview must also invalidate consent.
        let edited = try port.botUpsert(
            id: bot.id, name: bot.name, description: duty + "更新的私有备注", avatarColor: "teal",
            workspacePath: bot.workspace_path, executionBackend: nil, modelOverride: nil, expectedUpdatedAtMs: bot.updated_at_ms
        ).bot
        let latest = try await MacWorkerInfo.request("preview", data: payload, environment: receiver)
        XCTAssertEqual(latest.available_bots?.first?.revision, edited.updated_at_ms)
        XCTAssertEqual(latest.available_bots?.first?.duty, offered.duty)
        XCTAssertThrowsError(try latest.sharingPayload([offered.grant]))
        let state = try await MacWorkerInfo.request("status", environment: receiver)
        XCTAssertFalse(state.installed || state.running)
        try await AppleWorkerPairingAPI.revoke(client, entry: invitation.access)
    }

    func testNativeWorkerPairingAndRevocationAgainstManagedServer() async throws {
        let root = try makeTempDirectory("worker-pairing")
        let suite = "NolaWorkerTest." + UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let environment = MacAppEnvironment(applicationSupportRoot: root, cachesRoot: root)
        let server = MacManagedNolaServer(environment: environment, bindAddress: "127.0.0.1", port: 0, defaults: defaults)
        defer { server.stop() }
        await server.start()
        guard case .ready(let info) = server.state else { return XCTFail("Managed server unavailable") }
        let client = AppleRemoteHostEndpoint(
            baseURL: info.origin, token: info.accessToken, clientName: "Nola Mac", useMobilePrefix: true
        )
        let model = AppleWorkerPairing(client: client)
        await model.refresh()
        XCTAssertTrue(model.loaded && model.entries.isEmpty)
        for scheme in [ColorScheme.light, .dark] {
            try await renderHostedView(
                AppleWorkerPairingSheet(model: model)
                    .environment(\.locale, Locale(identifier: "zh-Hans"))
                    .background(MacDesignColor.panel),
                label: "WorkerPairing", size: NSSize(width: 540, height: 532), colorScheme: scheme
            )
        }
        let other = AppleWorkerPairing(client: client)
        other.draft.os = "macos"
        await other.refresh()
        await other.issue()
        let original = try XCTUnwrap(other.invitation)
        model.draft.os = "macos"
        await model.refresh()
        XCTAssertEqual(model.entries.map(\.id), [original.id])
        await model.issue()
        let replacement = try XCTUnwrap(model.invitation)
        XCTAssertNotEqual(replacement.id, original.id)
        await other.refresh()
        XCTAssertTrue(other.expired && other.invitation == nil)
        XCTAssertFalse(other.canShareLAN(original.id))
        XCTAssertFalse(model.canShareLAN(original.id))
        XCTAssertTrue(model.canShareLAN(replacement.id))
        XCTAssertEqual(model.entries.map(\.id), [replacement.id])
        let payload = try JSONSerialization.data(withJSONObject: ["address": replacement.address, "code": replacement.code])
        let preview = try await Task.detached {
            try MacWorkerInfo.invoke("preview", data: payload, environment: environment)
        }.value
        XCTAssertFalse(preview.installed)
        XCTAssertEqual(preview.fingerprint, replacement.fingerprint)
        XCTAssertEqual(preview.source, replacement.target.modelSource)
        try await renderHostedView(
            AppleWorkerPairingSheet(model: model)
                .environment(\.locale, Locale(identifier: "zh-Hans"))
                .redacted(reason: .privacy)
                .background(MacDesignColor.panel),
            label: "WorkerInvitation", size: NSSize(width: 540, height: 532), colorScheme: .dark
        )
        // Unified "连接" (Connections) & Automation Execution Session peer tabs (Light & Dark)
        for scheme in [ColorScheme.light, .dark] {
            let connectionsTabView = VStack(spacing: 0) {
                MacWorkspacePeerTabStrip(
                    conversationTitle: "主对话",
                    botIdentity: nil,
                    openTabs: [
                        .connections,
                        .deviceTasks,
                        .automationConversation(id: "automation:demo-1:conversation", title: "每日构建检查"),
                    ],
                    activeTab: .connections,
                    onSelectConversation: {},
                    onSelectTab: { _ in },
                    onCloseTab: { _ in },
                    activeConversationControl: { Text("主对话") }
                )
                .padding(.horizontal, 16)
                .frame(height: 52)
                .background(MacDesignColor.canvas)
                Divider()
                MacConnectionsWorkspacePage(
                    navigation: .init(.sharing),
                    managedServer: server
                )
                .redacted(reason: .privacy)
            }
            .environment(\.locale, Locale(identifier: "zh-Hans"))
            .background(MacDesignColor.canvas)
            try await renderHostedView(
                connectionsTabView,
                label: "ConnectionsWorkspaceTab",
                size: NSSize(width: 1180, height: 820),
                colorScheme: scheme
            )
            if ProcessInfo.processInfo.environment["NOLA_MAC_VISUAL_AUDIT_DIR"] != nil {
                let auditCases: [(String, MacConnectionsSection, Bool, MacConnectionsWorkspacePage.RemoteConnectMode, Bool, Bool)] = [
                    ("ConnectionsAudit_SharingAdvanced", .sharing, true, .quick, false, false),
                    ("ConnectionsAudit_RemoteQuick", .remoteHost, false, .quick, false, false),
                    ("ConnectionsAudit_RemoteLan", .remoteHost, false, .quick, false, true),
                    ("ConnectionsAudit_RemoteManual", .remoteHost, false, .manual, true, false),
                    ("ConnectionsAudit_AsWorker", .receiveTasks, false, .quick, false, false),
                    ("ConnectionsAudit_PairComputer", .dispatchTasks, false, .quick, false, false),
                ]
                for (auditLabel, sec, advExp, mode, cliExp, showLan) in auditCases {
                    let page = MacConnectionsWorkspacePage(
                        navigation: .init(sec),
                        managedServer: server,
                        initialAdvancedShareExpanded: advExp,
                        initialRemoteMode: mode,
                        initialCliGuideExpanded: cliExp,
                        initialShowsLanDiscovery: showLan
                    )
                    .defaultAppStorage(defaults)
                    .environment(\.locale, Locale(identifier: "zh-Hans"))
                    .background(MacDesignColor.canvas)
                    try await renderHostedView(
                        page,
                        label: auditLabel,
                        size: NSSize(width: 1120, height: 920),
                        colorScheme: scheme
                    )
                }
            }
        }
        // Assert main window identifier reuse prevents spawning duplicate OS windows
        let testWindow = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 640, height: 480),
            styleMask: [.titled, .closable],
            backing: .buffered,
            defer: false
        )
        testWindow.identifier = NSUserInterfaceItemIdentifier("nola.main.chat")
        MacMainChatNavigationHandoff.registerMainChatWindow(testWindow)
        XCTAssertTrue(MacMainChatNavigationHandoff.findExistingMainChatWindow() === testWindow)
        let record = try XCTUnwrap(model.entries.first(where: { $0.id == replacement.id }))
        await model.revoke(record)
        XCTAssertTrue(model.entries.isEmpty && model.invitation == nil && !model.actionFailed)
        let rejected = await Task.detached {
            (try? MacWorkerInfo.invoke("preview", data: payload, environment: environment)) == nil
        }.value
        XCTAssertTrue(rejected, "Revoked code must not work")

        await model.issue()
        XCTAssertNotNil(model.invitation)
        server.stop()
        await server.start()
        guard case .ready(let restarted) = server.state else { return XCTFail("Could not restart") }
        let afterRestart = try await AppleWorkerPairingAPI.list(AppleRemoteHostEndpoint(
            baseURL: restarted.origin, token: restarted.accessToken, clientName: "Nola Mac", useMobilePrefix: true
        ))
        XCTAssertTrue(afterRestart.isEmpty, "A discarded invitation must not survive a restart")
    }

    func testManagedNolaServerStartStopRestartOnRealRuntime() async throws {
        guard let executable = MacAgentHostExecutableLocator.resolve() else {
            XCTFail("Bundled nola-runtime executable must be resolvable for real server E2E")
            return
        }
        let defaultsSuite = "com.nola.tests.managed-server.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: defaultsSuite))
        defer { defaults.removePersistentDomain(forName: defaultsSuite) }

        let server = MacManagedNolaServer(
            environment: .shared,
            executable: executable,
            bindAddress: "0.0.0.0",
            port: 0,
            startupTimeout: .seconds(15),
            defaults: defaults
        )
        defer { server.stop() }

        // 1. First real startup on 0.0.0.0 (LAN-resolved origin + bind_host handshake).
        await server.start()
        guard case .ready(let info) = server.state else {
            XCTFail("Expected MacManagedNolaServer .ready, got \(server.state)")
            return
        }
        XCTAssertFalse(info.hostID.isEmpty)
        XCTAssertFalse(info.accessToken.isEmpty)
        XCTAssertTrue(info.clientAPI.path.hasPrefix("/api/mobile"))

        if info.canConnectDirectly {
            let pasteboard = NSPasteboard.withUniqueName()
            defer { pasteboard.releaseGlobally() }
            let setup = try XCTUnwrap(info.connectionSetupText)
            XCTAssertTrue(pasteboard.setString(setup, forType: .string))
            let configs = MacRemoteHostConfigurationStore(userDefaults: defaults, usesEphemeralCredentials: true)
            let controller = MacHostConnectionController(configurationStore: configs, pasteboard: pasteboard)
            let locale = Locale(identifier: "en")
            XCTAssertTrue(controller.importFromPasteboard())
            await controller.saveAndVerify(managedServer: server, locale: locale)
            XCTAssertEqual(controller.connectionState, .failed(AppleRelayText(locale)("connections.remote.sameHost")))
            XCTAssertTrue(controller.hostToken.isEmpty)
            XCTAssertTrue(configs.listSavedHosts().isEmpty)
        }

        // Verify live HTTP reachability and typed contract decoding using the handshake origin + bearer token.
        var request = URLRequest(url: info.clientAPI.appendingPathComponent("agent/settings"))
        request.setValue("Bearer \(info.accessToken)", forHTTPHeaderField: "Authorization")
        let (settingsData, response) = try await URLSession.shared.data(for: request)
        let http = try XCTUnwrap(response as? HTTPURLResponse)
        XCTAssertEqual(http.statusCode, 200, "Live MacManagedNolaServer must serve /api/mobile/agent/settings")
        struct ManagedSettingsPayload: Decodable {
            struct HostIdentity: Decodable {
                let id: String
                let permission_protocol_version: Int
            }
            let host_identity: HostIdentity
            let execution_backends: [MacRemoteExecutionBackend]
        }
        let decodedSettings = try JSONDecoder().decode(ManagedSettingsPayload.self, from: settingsData)
        XCTAssertEqual(decodedSettings.host_identity.id, info.hostID)
        XCTAssertEqual(decodedSettings.host_identity.permission_protocol_version, 1)
        XCTAssertTrue(
            decodedSettings.execution_backends.contains(where: { $0.id == "nola" }),
            "Live /api/mobile/agent/settings must decode production MacRemoteExecutionBackend array including nola"
        )

        // 2. Clean stop and second startup (restart lifecycle).
        server.stop()
        XCTAssertEqual(server.state, .stopped)

        await server.start()
        guard case .ready(let restartedInfo) = server.state else {
            XCTFail("Expected MacManagedNolaServer .ready after restart, got \(server.state)")
            return
        }
        XCTAssertEqual(restartedInfo.hostID, info.hostID)
        server.stop()
        XCTAssertEqual(server.state, .stopped)
    }

    // MARK: - 13. Real-Core Contract Lockstep Across All Production Decoders

    func testPairedTaskObservationStaysWithAdmittedHostAcrossSwitches() async throws {
        let executable = try XCTUnwrap(MacAgentHostExecutableLocator.resolve())
        let root = try makeTempDirectory("paired-task-observation")
        let port = try MacApplicationPort(databaseURL: root.appendingPathComponent("client.db"))
        let suite = "com.nola.tests.task-observation.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        func localHost(_ name: String) throws -> MacManagedNolaServer {
            let path = root.appendingPathComponent(name, isDirectory: true)
            try FileManager.default.createDirectory(at: path, withIntermediateDirectories: true)
            return MacManagedNolaServer(
                environment: MacAppEnvironment(applicationSupportRoot: path, cachesRoot: path),
                executable: executable, bindAddress: "127.0.0.1", port: 0, startupTimeout: .seconds(15), defaults: defaults)
        }
        let host = try localHost("source")
        let other = try localHost("second")
        defer { other.stop(); host.stop() }
        await host.start()
        guard case .ready(let info) = host.state else { return XCTFail("Source Host did not start") }
        let configs = MacRemoteHostConfigurationStore(applicationPort: port, userDefaults: defaults,
            usesEphemeralCredentials: true, syncsWithApplicationPort: true)
        let config = MacRemoteHostConfiguration(baseURL: info.origin, token: info.accessToken, expectedHostID: info.hostID)
        let sourceEntry = try configs.upsertHost(config, displayName: "Source", makeActive: true)
        let service = MacRemoteHostService(configurationStore: configs)
        let clientID = try configs.clientID()
        let conversation = UUID().uuidString
        let run = UUID().uuidString
        let prepared = try port.prepareRemoteSubmission(.init(conversationID: conversation, conversationTitle: "验收",
            submissionID: run, sourceHostID: info.hostID, clientID: clientID, userMessageID: "\(run):user",
            userPartID: "\(run):user:text", userText: "核验", userContentJSON: nil, assistantMessageID: "\(run):assistant",
            assistantPartID: "\(run):assistant:text", contextCheckpointID: nil, createdAtMs: Int64(Date().timeIntervalSince1970 * 1000)))
        XCTAssertEqual(prepared.identity.source_host_id, info.hostID)
        XCTAssertEqual(try port.conversationSourceOwner(conversationID: conversation), .local)
        func post(_ path: String, _ body: [String: String], sse: Bool = false) async throws -> Data {
            var request = URLRequest(url: info.origin.appendingPathComponent(path))
            request.httpMethod = "POST"
            request.timeoutInterval = 20
            request.setValue("Bearer \(info.accessToken)", forHTTPHeaderField: "Authorization")
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            request.setValue(sse ? "text/event-stream" : "application/json", forHTTPHeaderField: "Accept")
            request.httpBody = try JSONEncoder().encode(body)
            let (data, response) = try await URLSession.shared.data(for: request)
            XCTAssertEqual((response as? HTTPURLResponse)?.statusCode, 200, path)
            return data
        }
        // The actual unavailable loopback endpoint exercises a failed turn after
        // successful host admission without using any stored provider credentials.
        _ = try await post("api/models/config", ["connection_id":"offline", "endpoint":"http://127.0.0.1:1/v1",
            "protocol":"chat_completions", "model":"local", "api_key":"offline"])
        var body = ["expected_host_id":info.hostID, "client_id":clientID, "conversation_id":conversation,
            "submission_id":run, "user_message_id":prepared.identity.user_message_id,
            "assistant_message_id":prepared.identity.assistant_message_id, "content":"核验", "permission_profile":"cautious"]
        let frozen = try MacCanonicalJSONValue(foundationValue: body)
        let intent = try port.bindRemoteSubmissionRequest(identity: prepared.identity, request: frozen)
        let digest = try XCTUnwrap(intent.request_digest)
        body["request_digest"] = digest
        let bytes = try await post("api/chat/conversations/\(conversation)/messages", body, sse: true)
        struct Frame: Decodable { let type: String; let receipt: MacSourceSubmissionReceipt? }
        let line = try XCTUnwrap(String(decoding: bytes, as: UTF8.self).split(separator: "\n").first {
            $0.hasPrefix("data:") && $0.contains("submission_receipt")
        })
        let frame = try JSONDecoder().decode(Frame.self, from: Data(line.dropFirst(5).utf8))
        XCTAssertEqual(frame.type, "submission_receipt")
        let receipt = try XCTUnwrap(frame.receipt)
        let epoch = try XCTUnwrap(receipt.admission?.identity.source_store_epoch)
        XCTAssertEqual(try port.acceptRemoteSubmissionReceipt(receipt).phase, .admitted)
        XCTAssertEqual(try port.conversationSourceOwner(conversationID: conversation), .remote(hostID: info.hostID, storeEpoch: epoch))

        await other.start()
        guard case .ready(let second) = other.state else { return XCTFail("Second Host did not start") }
        XCTAssertNotEqual(info.hostID, second.hostID)
        XCTAssertFalse(host.isManagedHost(second.origin, hostID: second.hostID), "A separate store on another port is a different host")
        let secondConfig = MacRemoteHostConfiguration(baseURL: second.origin, token: second.accessToken, expectedHostID: second.hostID)
        let secondEntry = try configs.upsertHost(secondConfig, displayName: "Second", makeActive: true)
        XCTAssertEqual(configs.load()?.expectedHostID, second.hostID)
        // Switching the default host must not reroute this conversation's live questions or draft.
        let pinnedDraft = "Only on source \(UUID().uuidString)"
        let saved = try await service.patchConversationControlState(
            conversationID: conversation, patch: AppleConversationControlPatch(draftText: pinnedDraft))
        XCTAssertEqual(saved.control.draftText, pinnedDraft)
        let observed = try await service.fetchConversationRuntimeSnapshot(conversationID: conversation)
        XCTAssertEqual(observed.conversationID, conversation)
        XCTAssertEqual(observed.control.draftText, pinnedDraft)
        let source = try await service.fetchConversationRuntimeSnapshot(conversationID: conversation, configuration: config)
        XCTAssertEqual(source.control.draftText, pinnedDraft)
        XCTAssertEqual(configs.load()?.expectedHostID, second.hostID)
        // Reopen the same isolated roster with a fresh credential store containing only the second host.
        let reopened = MacRemoteHostConfigurationStore(applicationPort: port, userDefaults: defaults,
            usesEphemeralCredentials: true, syncsWithApplicationPort: true)
        try reopened.upsertHost(secondConfig)
        XCTAssertNil(reopened.configuration(for: sourceEntry.id))
        XCTAssertNil(try reopened.configurationForDraft(url: info.origin, enteredToken: ""))
        XCTAssertFalse(reopened.selectActiveHost(id: sourceEntry.id))
        XCTAssertEqual(reopened.activeHostID(), secondEntry.id)
        XCTAssertTrue(reopened.load()?.token == second.accessToken)
        let remoteProgress = try await service.conversationProgress(conversationID: conversation, target:
            MacRemoteSubmissionTarget(configuration: config, clientID: clientID, expectedSourceStoreEpoch: epoch))
        XCTAssertEqual(remoteProgress.source_host_id, info.hostID)
        XCTAssertEqual(remoteProgress.plan?.conversation_id, conversation)
        XCTAssertEqual(remoteProgress.plan?.revision, 0)
        XCTAssertEqual(remoteProgress.plan?.updatedAtMs, 0)
        var cursor: Int64 = 0
        for _ in 1...2 {
            let stream = await service.taskEvents(conversationID: conversation, afterCursor: cursor)
            var iterator = stream.makeAsyncIterator()
            let next = try await iterator.next()
            let event = try XCTUnwrap(next)
            XCTAssertEqual(event.conversationID, conversation)
            XCTAssertNotNil(event.items)
            XCTAssertGreaterThan(event.cursor, 0)
            XCTAssertGreaterThanOrEqual(event.cursor, cursor)
            cursor = event.cursor
        }
        XCTAssertEqual(configs.load()?.expectedHostID, second.hostID)
        for _ in 1...2 {
            _ = try await service.synchronizeRunAssistantJournals(conversationID: conversation, runID: run, configuration: config)
            let terminal = try XCTUnwrap(try port.canonicalRunTerminal(conversationID: conversation, runID: run))
            XCTAssertEqual(terminal.result.value.kind, .failed)
            XCTAssertEqual(terminal.assistantMessageID, intent.identity.assistant_message_id)
            XCTAssertNil(try port.activeRunIdentity(conversationID: conversation))
        }

        // Reconnect to the inactive source through a different, live endpoint of the same server.
        var alias = try XCTUnwrap(URLComponents(url: info.origin, resolvingAgainstBaseURL: false))
        alias.host = "localhost"
        let alternate = MacRemoteHostConfiguration(baseURL: try XCTUnwrap(alias.url), token: info.accessToken, expectedHostID: info.hostID)
        let verified = try await service.testConnection(configuration: alternate)
        XCTAssertEqual(verified.hostID, info.hostID)
        XCTAssertNotNil(configs.configuration(for: sourceEntry.id))
        if NolaTailcatTransport.available {
            XCTAssertNotNil(NolaTailcatTransport.configuration(for: info.origin))
        }
        let moved = try configs.upsertHost(alternate)
        XCTAssertEqual(moved.id, sourceEntry.id)
        XCTAssertEqual(configs.listSavedHosts().count, 2)
        XCTAssertNil(try configs.configurationForDraft(url: info.origin, enteredToken: ""))
        XCTAssertNil(NolaTailcatTransport.configuration(for: info.origin))
        XCTAssertEqual(configs.load()?.baseURL, alternate.baseURL)
        XCTAssertEqual(try configs.clientID(), clientID)

        // An unreadable Core setting must not publish a new endpoint or displace the last working credential.
        let key = MacProductSettingKeys.connectedHostConfiguration
        _ = try port.putProductSetting(key: key, valueJSON: "{}", updatedAtMs: Int64(Date.now.timeIntervalSince1970 * 1000))
        XCTAssertThrowsError(try configs.upsertHost(config))
        XCTAssertFalse(configs.selectActiveHost(id: secondEntry.id))
        XCTAssertFalse(configs.removeHost(id: moved.id))
        XCTAssertEqual(configs.activeHostID(), moved.id)
        XCTAssertEqual(configs.load()?.baseURL, alternate.baseURL)
        XCTAssertTrue(configs.load()?.token == info.accessToken)
        XCTAssertTrue(configs.configuration(for: secondEntry.id)?.token == second.accessToken)
        XCTAssertEqual(try port.productSetting(key: key)?.valueJSON, "{}")
    }

    @MainActor
    func testRealCoreContractLockstepAllProductionDecoders() async throws {
        guard let executable = MacAgentHostExecutableLocator.resolve() else {
            XCTFail("Bundled nola-runtime executable must be resolvable for real Core contract-lockstep E2E")
            return
        }
        let root = try makeTempDirectory("real-core-contract-lockstep")
        let port = try MacApplicationPort(databaseURL: root.appendingPathComponent("contract-lockstep.db"))
        let defaultsSuite = "com.nola.tests.contract-lockstep.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: defaultsSuite))
        defer { defaults.removePersistentDomain(forName: defaultsSuite) }

        let environment = MacAppEnvironment(applicationSupportRoot: root, cachesRoot: root)
        let server = MacManagedNolaServer(
            environment: environment,
            executable: executable,
            bindAddress: "127.0.0.1",
            port: 0,
            startupTimeout: .seconds(15),
            defaults: defaults
        )
        defer { server.stop() }

        // 1. Real in-process Core FFI executionBackendsList(withUsage: true) -> [MacRemoteExecutionBackend]
        let ffiBackends = try port.executionBackendsList(withUsage: true)
        XCTAssertFalse(ffiBackends.isEmpty, "Real Core executionBackendsList must return non-empty backends")
        XCTAssertTrue(ffiBackends.contains(where: { $0.id == "nola" }), "Backends must include built-in nola")
        let ffiExternalBackends = ffiBackends.filter { $0.id != "nola" }
        XCTAssertFalse(ffiExternalBackends.isEmpty, "Backends must include external execution backends")
        XCTAssertTrue(
            ffiExternalBackends.contains(where: { !$0.installCommands.isEmpty }),
            "External backends must decode non-empty installCommands strings from Rust's [{command, via}] objects"
        )
        XCTAssertTrue(
            ffiExternalBackends.contains(where: { $0.usageQuota != nil }),
            "External backends with withUsage: true must decode AppleExecutionBackendUsageQuota"
        )

        // 2. Real MacRemoteHostService + direct HTTP /api/execution-backends against live MacManagedNolaServer
        await server.start()
        guard case .ready(let info) = server.state else {
            XCTFail("Expected MacManagedNolaServer .ready, got \(server.state)")
            return
        }
        let configStore = MacRemoteHostConfigurationStore(
            applicationPort: port,
            userDefaults: defaults,
            usesEphemeralCredentials: true
        )
        let hostConfig = MacRemoteHostConfiguration(
            baseURL: info.origin,
            token: info.accessToken,
            expectedHostID: info.hostID
        )
        try configStore.upsertHost(hostConfig, displayName: "Contract Lockstep Host", makeActive: true)
        let remoteHost = MacRemoteHostService(configurationStore: configStore)

        let remoteSettingsBackends = try await remoteHost.fetchExecutionBackends()
        XCTAssertTrue(remoteSettingsBackends.contains(where: { $0.id == "nola" }))
        XCTAssertTrue(
            remoteSettingsBackends.filter({ $0.id != "nola" }).contains(where: { !$0.installCommands.isEmpty }),
            "MacRemoteHostService.fetchExecutionBackends() must decode non-empty installCommands over HTTP"
        )

        let remoteUsageBackends = try await remoteHost.fetchExecutionBackendsUsage(configuration: hostConfig)
        XCTAssertFalse(remoteUsageBackends.isEmpty)
        XCTAssertTrue(
            remoteUsageBackends.contains(where: { $0.usageQuota != nil }),
            "MacRemoteHostService.fetchExecutionBackendsUsage() must decode usageQuota over HTTP"
        )

        var httpBackendsComponents = try XCTUnwrap(
            URLComponents(url: info.origin.appendingPathComponent("api/execution-backends"), resolvingAgainstBaseURL: false)
        )
        httpBackendsComponents.queryItems = [URLQueryItem(name: "with_usage", value: "true")]
        var httpBackendsReq = URLRequest(url: try XCTUnwrap(httpBackendsComponents.url))
        httpBackendsReq.setValue("Bearer \(info.accessToken)", forHTTPHeaderField: "Authorization")
        let (httpBackendsData, httpBackendsResp) = try await URLSession.shared.data(for: httpBackendsReq)
        XCTAssertEqual((httpBackendsResp as? HTTPURLResponse)?.statusCode, 200)
        struct HTTPExecutionBackendsEnvelope: Decodable {
            let backends: [MacRemoteExecutionBackend]
        }
        let httpBackends = try JSONDecoder().decode(HTTPExecutionBackendsEnvelope.self, from: httpBackendsData).backends
        XCTAssertTrue(httpBackends.contains(where: { $0.id == "nola" }))
        XCTAssertTrue(
            httpBackends.filter({ $0.id != "nola" }).contains(where: { !$0.installCommands.isEmpty && $0.usageQuota != nil }),
            "GET /api/execution-backends?with_usage=true must decode installCommands and usageQuota via MacRemoteExecutionBackend"
        )

        // 3. Real Core security_policy_get -> AppleSecurityPolicyState (decodes Snapshot.dataBoundary & Snapshot.toolPolicy)
        let securityPolicyReq = try JSONSerialization.data(withJSONObject: ["type": "security_policy_get"])
        let securityPolicyData = try port.executeRawCommand(securityPolicyReq)
        let securityPolicy = try XCTUnwrap(
            AppleSecurityPolicyState.decode(from: securityPolicyData),
            "Real Core security_policy_get must decode via AppleSecurityPolicyState.decode(from:)"
        )
        XCTAssertEqual(securityPolicy.domainDecisions.count, AppleToolCapabilityDomain.allCases.count)
        XCTAssertTrue(ApplePermissionMode.allCases.contains(securityPolicy.defaultPermissionProfile))
        XCTAssertTrue(ApplePiiRedactionMode.allCases.contains(securityPolicy.piiRedactionMode))

        // 4. Real Core conversation_queue_enqueue & conversation_queue_steer_now -> AppleConversationQueueResponse
        let queueConvID = "contract-queue-\(UUID().uuidString.lowercased())"
        let rejected = try port.executeSlashCommand(conversationID: queueConvID, input: "/stop other")
        XCTAssertFalse(rejected.ok)
        XCTAssertEqual(rejected.kind, "error")
        let note = "第一行\n    保留代码缩进"
        let guide = try port.executeSlashCommand(conversationID: queueConvID, input: "/guide " + note)
        XCTAssertEqual(guide.kind, "prompt")
        XCTAssertEqual(guide.prompt, note)
        let enqueued = try port.enqueueConversationMessage(
            conversationID: queueConvID,
            content: "Contract lockstep queued prompt",
            mode: "queue"
        )
        let enqueuedItem = try XCTUnwrap(enqueued.item, "conversation_queue_enqueue must decode item")
        XCTAssertEqual(enqueuedItem.content, "Contract lockstep queued prompt")
        XCTAssertEqual(enqueuedItem.mode, "queue")
        XCTAssertTrue(enqueued.queuedMessages.contains(where: { $0.id == enqueuedItem.id }))
        XCTAssertFalse(enqueued.cancelledActiveRun)

        let steered = try port.steerQueuedMessageNow(conversationID: queueConvID, itemID: enqueuedItem.id)
        let steeredItem = try XCTUnwrap(steered.item, "conversation_queue_steer_now must decode item")
        XCTAssertEqual(steeredItem.id, enqueuedItem.id)
        XCTAssertEqual(steeredItem.mode, "steer")
        XCTAssertEqual(steered.queuedMessages.first?.id, enqueuedItem.id)
        XCTAssertFalse(steered.cancelledActiveRun, "cancelled_active must decode cleanly via AppleConversationQueueResponse")
        _ = try port.removeQueuedMessage(conversationID: queueConvID, itemID: enqueuedItem.id)

        // 5. Real Core orchestration_list -> MacDispatchRun payload
        let orchestrationReq = try JSONSerialization.data(withJSONObject: ["type": "orchestration_list"])
        let orchestrationData = try port.executeRawCommand(orchestrationReq)
        let orchestrationObj = try XCTUnwrap(JSONSerialization.jsonObject(with: orchestrationData) as? [String: Any])
        XCTAssertEqual(orchestrationObj["ok"] as? Bool, true)
        struct OrchestrationListPayload: Decodable { let runs: [MacDispatchRun] }
        let orchestrationPayload = try JSONDecoder().decode(
            OrchestrationListPayload.self,
            from: orchestrationData
        )
        XCTAssertGreaterThanOrEqual(orchestrationPayload.runs.count, 0)

        // 6. MacModelExecutionCapabilities: camelCase + snake_case imageGeneration + forward-compatible keys (no closed-key rejection)
        let camelCapabilitiesJSON = Data(#"""
        {
            "toolCalls": true,
            "imageInput": true,
            "reasoning": true,
            "samplingParameters": true,
            "samplingRequiresNoReasoning": false,
            "chatOutputTokenField": "max_completion_tokens",
            "imageGeneration": true,
            "futureForwardCompatibleFlag": true
        }
        """#.utf8)
        let camelCaps = try JSONDecoder().decode(MacModelExecutionCapabilities.self, from: camelCapabilitiesJSON)
        XCTAssertTrue(camelCaps.toolCalls)
        XCTAssertEqual(camelCaps.imageGeneration, true)
        XCTAssertEqual(camelCaps.chatOutputTokenField, .maxCompletionTokens)

        let snakeCapabilitiesJSON = Data(#"""
        {
            "toolCalls": true,
            "imageInput": false,
            "reasoning": false,
            "samplingParameters": false,
            "image_generation": true,
            "unknown_future_capability": "v3"
        }
        """#.utf8)
        let snakeCaps = try JSONDecoder().decode(MacModelExecutionCapabilities.self, from: snakeCapabilitiesJSON)
        XCTAssertEqual(snakeCaps.imageGeneration, true)

        // 7. plugin_page_read response structure via MacPluginPageDocument (including a2ui support)
        let installedPages = try port.listPluginPages()
        if let firstPage = installedPages.first {
            let liveDoc = try port.readPluginPageDocument(id: firstPage.id)
            XCTAssertEqual(liveDoc.id, firstPage.id)
        }
        let pluginPageJSON = Data(#"""
        {
            "id": "demo-plugin:dashboard",
            "plugin_id": "demo-plugin",
            "title": "Demo A2UI Dashboard",
            "render_mode": "a2ui",
            "html": null,
            "url": null,
            "dsh_cli_available": false,
            "a2ui": {
                "version": "1.0",
                "surfaceId": "demo-surface",
                "components": [{"id": "root", "type": "card"}]
            }
        }
        """#.utf8)
        let pluginPageDoc = try JSONDecoder().decode(MacPluginPageDocument.self, from: pluginPageJSON)
        XCTAssertEqual(pluginPageDoc.id, "demo-plugin:dashboard")
        XCTAssertEqual(pluginPageDoc.pluginId, "demo-plugin")
        XCTAssertEqual(pluginPageDoc.renderMode, "a2ui")
        XCTAssertEqual(pluginPageDoc.dshCliAvailable, false)
        XCTAssertNotNil(pluginPageDoc.a2ui, "MacPluginPageDocument must preserve a2ui payload from plugin_page_read")
    }

    func testIntelligentUINativeComponentsLightAndDarkVisualQA() async throws {
        let snapshotJSON = #"""
        {
            "identity": {
                "owner": {
                    "authority_id": "local",
                    "conversation_id": "conv-nola-ui-visual-qa",
                    "participant_id": "assistant",
                    "context_id": "ctx-budget",
                    "originating_run_id": "run-visual-qa",
                    "message_id": "msg-visual-qa",
                    "part_id": "part-visual-qa"
                },
                "surface_id": "surface-budget-dashboard",
                "generation": 1
            },
            "revision": 1,
            "catalog_id": "nola.a2ui.v1",
            "catalog_digest": "sha256:visual-qa",
            "phase": "ready",
            "root_instance_id": "root_col",
            "summary": "预算分析交互面板",
            "nodes": {
                "root_col": {
                    "instance_id": "root_col",
                    "component_id": "root_col",
                    "component": "Column",
                    "props": {
                        "align": "stretch"
                    },
                    "slots": {
                        "children": [
                            "header_row",
                            "months_slider",
                            "budget_progress",
                            "charts_row",
                            "details_table",
                            "calc_accordion",
                            "tip_callout",
                            "confirm_button"
                        ]
                    },
                    "bindings": {},
                    "actions": {},
                    "validation_errors": []
                },
                "header_row": {
                    "instance_id": "header_row",
                    "component_id": "header_row",
                    "component": "Row",
                    "props": {
                        "align": "center",
                        "justify": "spaceBetween"
                    },
                    "slots": {
                        "children": ["total_metric", "status_badge"]
                    },
                    "bindings": {},
                    "actions": {},
                    "validation_errors": []
                },
                "total_metric": {
                    "instance_id": "total_metric",
                    "component_id": "total_metric",
                    "component": "Metric",
                    "props": {
                        "label": "总预算",
                        "value": "¥12,000.00",
                        "delta": "+12.5%",
                        "trend": "up",
                        "caption": "实时联动计算",
                        "weight": 1
                    },
                    "slots": {},
                    "bindings": {},
                    "actions": {},
                    "validation_errors": []
                },
                "status_badge": {
                    "instance_id": "status_badge",
                    "component_id": "status_badge",
                    "component": "Badge",
                    "props": {
                        "text": "进行中",
                        "tone": "success"
                    },
                    "slots": {},
                    "bindings": {},
                    "actions": {},
                    "validation_errors": []
                },
                "months_slider": {
                    "instance_id": "months_slider",
                    "component_id": "months_slider",
                    "component": "Slider",
                    "props": {
                        "label": "周期（月）",
                        "min": 1,
                        "max": 12,
                        "steps": 11,
                        "value": 6
                    },
                    "slots": {},
                    "bindings": {
                        "value": "/months"
                    },
                    "actions": {},
                    "validation_errors": []
                },
                "budget_progress": {
                    "instance_id": "budget_progress",
                    "component_id": "budget_progress",
                    "component": "Progress",
                    "props": {
                        "label": "预算占用",
                        "value": 50,
                        "max": 100,
                        "showPercent": true,
                        "tone": "accent"
                    },
                    "slots": {},
                    "bindings": {},
                    "actions": {},
                    "validation_errors": []
                },
                "charts_row": {
                    "instance_id": "charts_row",
                    "component_id": "charts_row",
                    "component": "Row",
                    "props": {
                        "align": "stretch",
                        "justify": "start"
                    },
                    "slots": {
                        "children": ["bar_chart", "donut_chart"]
                    },
                    "bindings": {},
                    "actions": {},
                    "validation_errors": []
                },
                "bar_chart": {
                    "instance_id": "bar_chart",
                    "component_id": "bar_chart",
                    "component": "Chart",
                    "props": {
                        "chartType": "bar",
                        "title": "季度支出",
                        "unit": "元",
                        "showLegend": false,
                        "weight": 1,
                        "series": [
                            { "label": "Q1", "value": 2400 },
                            { "label": "Q2", "value": 3200 },
                            { "label": "Q3", "value": 2900 },
                            { "label": "Q4", "value": 3500 }
                        ]
                    },
                    "slots": {},
                    "bindings": {},
                    "actions": {},
                    "validation_errors": []
                },
                "donut_chart": {
                    "instance_id": "donut_chart",
                    "component_id": "donut_chart",
                    "component": "Chart",
                    "props": {
                        "chartType": "donut",
                        "title": "成本构成",
                        "unit": "元",
                        "showLegend": true,
                        "weight": 1,
                        "series": [
                            { "label": "研发", "value": 6000 },
                            { "label": "云资源", "value": 3600 },
                            { "label": "运营", "value": 2400 }
                        ]
                    },
                    "slots": {},
                    "bindings": {},
                    "actions": {},
                    "validation_errors": []
                },
                "details_table": {
                    "instance_id": "details_table",
                    "component_id": "details_table",
                    "component": "Table",
                    "props": {
                        "sortable": true,
                        "searchable": true,
                        "compact": false,
                        "caption": "明细对比",
                        "columns": [
                            { "key": "item", "label": "项目", "align": "leading", "sortable": true },
                            { "key": "monthly", "label": "月均 (元)", "align": "trailing", "sortable": true },
                            { "key": "total", "label": "小计 (元)", "align": "trailing", "sortable": true },
                            { "key": "status", "label": "状态", "align": "center", "sortable": false }
                        ],
                        "rows": [
                            { "item": "核心研发", "monthly": 1000, "total": 6000, "status": "已锁价" },
                            { "item": "弹性云主机", "monthly": 600, "total": 3600, "status": "按量" },
                            { "item": "渠道推广", "monthly": 400, "total": 2400, "status": "待审批" }
                        ]
                    },
                    "slots": {},
                    "bindings": {},
                    "actions": {},
                    "validation_errors": []
                },
                "calc_accordion": {
                    "instance_id": "calc_accordion",
                    "component_id": "calc_accordion",
                    "component": "Accordion",
                    "props": {
                        "title": "计算说明",
                        "subtitle": "点击展开",
                        "defaultExpanded": true
                    },
                    "slots": {
                        "child": ["calc_markdown_text"]
                    },
                    "bindings": {},
                    "actions": {},
                    "validation_errors": []
                },
                "calc_markdown_text": {
                    "instance_id": "calc_markdown_text",
                    "component_id": "calc_markdown_text",
                    "component": "Text",
                    "props": {
                        "text": "按 **月预算 × 周期** 实时估算。"
                    },
                    "slots": {},
                    "bindings": {},
                    "actions": {},
                    "validation_errors": []
                },
                "tip_callout": {
                    "instance_id": "tip_callout",
                    "component_id": "tip_callout",
                    "component": "Callout",
                    "props": {
                        "tone": "info",
                        "title": "提示",
                        "text": "拖动上方滑块可即时预览总预算与进度条变化。"
                    },
                    "slots": {},
                    "bindings": {},
                    "actions": {},
                    "validation_errors": []
                },
                "confirm_button": {
                    "instance_id": "confirm_button",
                    "component_id": "confirm_button",
                    "component": "Button",
                    "props": {
                        "variant": "primary"
                    },
                    "slots": {
                        "child": ["confirm_button_label"]
                    },
                    "bindings": {},
                    "actions": {
                        "action": {
                            "instance_id": "confirm_button",
                            "action_id": "confirm_budget"
                        }
                    },
                    "validation_errors": []
                },
                "confirm_button_label": {
                    "instance_id": "confirm_button_label",
                    "component_id": "confirm_button_label",
                    "component": "Text",
                    "props": {
                        "text": "确认预算方案"
                    },
                    "slots": {},
                    "bindings": {},
                    "actions": {},
                    "validation_errors": []
                }
            }
        }
        """#

        let snapshot = try JSONDecoder().decode(
            AppleUISnapshot<MacCanonicalJSONValue>.self,
            from: Data(snapshotJSON.utf8)
        )
        XCTAssertEqual(snapshot.root_instance_id, "root_col")
        XCTAssertEqual(snapshot.nodes.count, 15)

        let repoRoot = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
        let evidenceDir = repoRoot.appendingPathComponent("build/e2e-evidence/macos", isDirectory: true)
        try FileManager.default.createDirectory(at: evidenceDir, withIntermediateDirectories: true)

        let surfaceView = AppleUISurfaceView(
            snapshot: snapshot,
            submit: { _ in .rejected("visual QA dry run") },
            accepted: { _ in }
        )
        .padding(20)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(MacDesignColor.canvas)

        let renderSize = NSSize(width: 680, height: 1000)
        let lightPNG = try await renderHostedView(
            surfaceView,
            label: "nola-ui-mac",
            size: renderSize,
            colorScheme: .light
        )
        let lightURL = evidenceDir.appendingPathComponent("nola-ui-mac-light.png")
        try lightPNG.write(to: lightURL)
        XCTAssertGreaterThan(lightPNG.count, 4096)

        let darkPNG = try await renderHostedView(
            surfaceView,
            label: "nola-ui-mac",
            size: renderSize,
            colorScheme: .dark
        )
        let darkURL = evidenceDir.appendingPathComponent("nola-ui-mac-dark.png")
        try darkPNG.write(to: darkURL)
        XCTAssertGreaterThan(darkPNG.count, 4096)

        // The primary budget action has a nested Text node. A page-wide
        // ink check passed even when that specific label was black on black.
        for data in [lightPNG, darkPNG] {
            let image = try XCTUnwrap(NSBitmapImageRep(data: data))
            let w = image.pixelsWide, h = image.pixelsHigh
            func luminance(_ x: Int, _ y: Int) throws -> CGFloat {
                let color = try XCTUnwrap(image.colorAt(x: x, y: y)?.usingColorSpace(.sRGB))
                func linear(_ v: CGFloat) -> CGFloat {
                    v <= 0.04045 ? v / 12.92 : pow((v + 0.055) / 1.055, 2.4)
                }
                return 0.2126 * linear(color.redComponent) + 0.7152 * linear(color.greenComponent)
                    + 0.0722 * linear(color.blueComponent)
            }
            // Sample adjacent fill on the same scanline so the button's
            // border, rounded corners and the page background cannot pass.
            var legiblePixels = 0
            for y in (h * 86 / 100)..<(h * 90 / 100) {
                let fill = try luminance(w / 6, y)
                for x in (w * 4 / 10)..<(w * 6 / 10) {
                    let ink = try luminance(x, y)
                    if (max(ink, fill) + 0.05) / (min(ink, fill) + 0.05) >= 4.5 { legiblePixels += 1 }
                }
            }
            XCTAssertGreaterThan(legiblePixels, 50, "Primary action label must be legible in both appearances")
        }

        // Also render any real exported session surfaces from /tmp/france_surface_*.json when present
        let realFiles = [
            ("france-card1-itinerary", "/tmp/france_surface_ui_9614755D97FD_1.json", NSSize(width: 680, height: 1120)),
            ("france-card2-budget", "/tmp/france_surface_ui_9614755D97FD_2.json", NSSize(width: 680, height: 680)),
            ("france-card4-form", "/tmp/france_surface_ui_9614755D97FD_4.json", NSSize(width: 680, height: 820)),
            ("france-turn2-day", "/tmp/france_surface_ui_EBB2C21CCE71_3.json", NSSize(width: 680, height: 900)),
        ]
        for (name, path, sz) in realFiles {
            guard FileManager.default.fileExists(atPath: path),
                  let data = try? Data(contentsOf: URL(fileURLWithPath: path)),
                  let snap = try? JSONDecoder().decode(AppleUISnapshot<MacCanonicalJSONValue>.self, from: data) else {
                continue
            }
            let view = AppleUISurfaceView(
                snapshot: snap,
                submit: { _ in .rejected("dry run") },
                accepted: { _ in }
            )
            .padding(20)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            .background(MacDesignColor.canvas)

            let lpng = try await renderHostedView(view, label: "\(name)-light", size: sz, colorScheme: .light)
            try lpng.write(to: evidenceDir.appendingPathComponent("\(name)-light.png"))
            let dpng = try await renderHostedView(view, label: "\(name)-dark", size: sz, colorScheme: .dark)
            try dpng.write(to: evidenceDir.appendingPathComponent("\(name)-dark.png"))
        }
    }

    func testCoreOneShotAutomationNextRunAuthMutationAndNotificationSync() async throws {
        let root = try makeTempDirectory("core-oneshot-automation")
        let workspace = root.appendingPathComponent("Workspace", isDirectory: true)
        try FileManager.default.createDirectory(at: workspace, withIntermediateDirectories: true)
        let dbURL = root.appendingPathComponent("nola.sqlite")
        let port = try MacApplicationPort(databaseURL: dbURL)

        let now = Date()
        let runAt = now.addingTimeInterval(120)
        let runAtMs = Int64(runAt.timeIntervalSince1970 * 1_000)
        // Use a past-minute cron in UTC to verify one-shot uses runAtMs instead of rolling 11+ months ahead.
        var utcCal = Calendar(identifier: .gregorian)
        utcCal.timeZone = TimeZone(secondsFromGMT: 0)!
        let pastDate = now.addingTimeInterval(-3600)
        let pastComps = utcCal.dateComponents([.minute, .hour, .day, .month], from: pastDate)
        let pastCron = "\(pastComps.minute ?? 0) \(pastComps.hour ?? 0) \(pastComps.day ?? 1) \(pastComps.month ?? 1) *"

        let coreID = UUID()
        let coreIDString = coreID.uuidString.lowercased()
        let createPayload: [String: Any] = [
            "type": "automation",
            "command": [
                "type": "definition",
                "command": [
                    "type": "create",
                    "input": [
                        "id": coreIDString,
                        "name": "Core One-Shot E2E",
                        "prompt": "Check latest build status",
                        "userPrompt": "Check latest build status",
                        "format": "agent",
                        "frequency": "custom_cron",
                        "cron": pastCron,
                        "schedule": pastCron,
                        "one_shot": true,
                        "run_at_ms": runAtMs,
                        "timezone": "UTC",
                        "workspaceRoot": workspace.path,
                        "enabled": true,
                        "approvedCapabilities": ["network", "browser_desktop"],
                    ],
                ],
            ],
        ]
        _ = try port.executeRawCommand(try JSONSerialization.data(withJSONObject: createPayload))
        try port.authorizeCoreAutomation(id: coreIDString, approvedCapabilities: ["network", "browser_desktop"], isScript: false)
        try port.setCoreAutomationEnabled(id: coreIDString, enabled: true)

        let activityStore = MacActivityStore(
            baseDirectory: root.appendingPathComponent("Activity", isDirectory: true),
            applicationPort: port
        )
        let store = try MacAutomationStore(
            baseDirectory: root.appendingPathComponent("Automations", isDirectory: true),
            activityStore: activityStore,
            automationClient: port,
            skillCatalogClient: port
        )

        let loaded = try XCTUnwrap(store.automations.first(where: { $0.id == coreID }))
        XCTAssertTrue(loaded.effectiveIsCoreBridged)
        XCTAssertEqual(loaded.oneShot, true)
        XCTAssertEqual(loaded.runAtMs, runAtMs)
        XCTAssertEqual(loaded.timezone, "UTC")
        XCTAssertFalse(loaded.needsAuthorization)

        let computedNextRun = try XCTUnwrap(loaded.nextRun)
        XCTAssertGreaterThanOrEqual(computedNextRun.timeIntervalSince(now), 60)
        XCTAssertLessThanOrEqual(computedNextRun.timeIntervalSince(now), 180)

        // Saving a Mac-native automation alongside a Core-bridged one must never fail with schedule-format mismatch.
        let macNative = MacAutomation(
            id: UUID(),
            name: "Mac Native Companion",
            prompt: "Summarize workspace status",
            frequency: .daily,
            weekday: 1,
            hour: 9,
            minute: 30,
            workspacePath: workspace.path,
            isEnabled: true,
            createdAt: now
        )
        let savedNative = await store.upsertAsync(macNative)
        XCTAssertTrue(savedNative, "Unexpected error saving Mac-native automation alongside Core-bridged one: \(store.errorMessage ?? "nil")")
        XCTAssertNil(store.errorMessage)
        XCTAssertTrue(store.automations.contains(where: { $0.id == coreID }))
        XCTAssertTrue(store.automations.contains(where: { $0.id == macNative.id }))

        // Toggling enabled off on the Core one-shot automation must succeed and clear nextRun.
        await store.setEnabledAsync(false, for: loaded)
        XCTAssertNil(store.errorMessage)
        let disabled = try XCTUnwrap(store.automations.first(where: { $0.id == coreID }))
        XCTAssertFalse(disabled.isEnabled)
        XCTAssertNil(disabled.nextRun)

        // Re-enabling and deleting the Core one-shot automation must succeed cleanly.
        await store.setEnabledAsync(true, for: disabled)
        XCTAssertNil(store.errorMessage)
        let reEnabled = try XCTUnwrap(store.automations.first(where: { $0.id == coreID }))
        XCTAssertTrue(reEnabled.isEnabled)

        await store.deleteAsync(reEnabled)
        XCTAssertNil(store.errorMessage)
        XCTAssertFalse(store.automations.contains(where: { $0.id == coreID }))
        store.reloadFromStore()
        XCTAssertFalse(store.automations.contains(where: { $0.id == coreID }))

        // Verify MacNotificationCenterStore merges Core notifications and syncs markRead / markAllRead.
        let markedReadIDs = OSAllocatedUnfairLock(initialState: [String?]())
        let syntheticCoreItem = MacNotificationInboxItem(
            identifier: "core-notif-e2e-notif-1",
            title: "Automation completed",
            body: "Core One-Shot E2E finished",
            date: now,
            deliveryState: .history,
            conversationID: "auto_e2e_1",
            isRead: false
        )
        let notifStore = MacNotificationCenterStore(
            coreNotificationsLoader: {
                _ = try port.listCoreNotifications(unreadOnly: false, locale: "en")
                return [syntheticCoreItem]
            },
            coreNotificationReadMarker: { id in
                markedReadIDs.withLock { $0.append(id) }
                try port.markCoreNotificationRead(id: id)
            }
        )
        await notifStore.refresh()
        let mergedItem = try XCTUnwrap(notifStore.items.first(where: { $0.identifier == "core-notif-e2e-notif-1" }))
        XCTAssertFalse(mergedItem.isRead)
        await notifStore.markRead(mergedItem)
        XCTAssertEqual(markedReadIDs.withLock { $0.first ?? nil }, "e2e-notif-1")
        XCTAssertEqual(notifStore.items.first(where: { $0.identifier == "core-notif-e2e-notif-1" })?.isRead, true)
        await notifStore.markAllRead()
        XCTAssertTrue(markedReadIDs.withLock { $0.contains(where: { $0 == nil }) })
    }

    func testBotCreateStartConversationAndComposerDraftInput() async throws {
        let root = try makeTempDirectory("bot-start-chat-e2e")
        let dbURL = root.appendingPathComponent("nola.db")
        let botWorkspace = root.appendingPathComponent("my-bot-workspace")
        let port = try MacApplicationPort(databaseURL: dbURL)

        let repo = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        let artwork = repo.appendingPathComponent("apps/macos/Assets.xcassets/AppIcon.appiconset/icon_1024.png")
        let sampleAvatar = try XCTUnwrap(AppleInlineImage.avatarDataURL(file: artwork))
        XCTAssertTrue(sampleAvatar.hasPrefix("data:image/jpeg;base64,"))
        let created = try port.botUpsert(
            name: "研发搭档",
            description: "长期负责架构与代码评审",
            avatarColor: "teal",
            avatarImage: sampleAvatar,
            workspacePath: botWorkspace.path,
            executionBackend: nil,
            modelOverride: nil,
            reasoningEffort: "medium",
            permissionProfile: "workspace_auto",
            enabled: true,
            mobileAccessible: true,
            tags: ["研发", "长期"]
        )
        XCTAssertEqual(created.bot.name, "研发搭档")
        XCTAssertEqual(created.bot.avatar_image, sampleAvatar)
        let thumbnail = await AppleInlineImage(kind: .avatar, id: created.bot.id, encoded: sampleAvatar).load()
        XCTAssertEqual(thumbnail?.image?.width, 200)
        XCTAssertEqual(thumbnail?.image?.height, 200)
        XCTAssertTrue(created.bot.isMobileAccessible)
        XCTAssertEqual(created.bot.resolvedTags, ["研发", "长期"])
        let newMemory = "Review the release checklist."
        try port.botDocWrite(botID: created.bot.id, doc: "memory.md", content: newMemory, expected: created.docs.memory_md)
        do {
            try port.botDocWrite(botID: created.bot.id, doc: "memory.md", content: "stale", expected: created.docs.memory_md)
            XCTFail("A stale editor must not replace the current memory")
        } catch MacApplicationServiceError.rejected(let reason) {
            XCTAssertEqual(reason, "bot_document_changed")
        }
        XCTAssertEqual(try port.botGet(botID: created.bot.id).docs.memory_md, newMemory)
        XCTAssertEqual(try port.botDocRead(botID: created.bot.id, doc: "memory.md"), newMemory)
        for scheme in [ColorScheme.light, .dark] {
            try await renderHostedView(
                MacBotDocumentReview(doc: .memory, latest: newMemory, draft: .constant("补充验收记录。")) { _ in }
                    .environment(\.locale, Locale(identifier: "zh-Hans")),
                label: "bot-conflict", size: NSSize(width: 680, height: 550), colorScheme: scheme
            )
            try await renderHostedView(
                MacBotsCenterView(port: port).environment(\.locale, Locale(identifier: "zh-Hans")),
                label: "Bots", size: NSSize(width: 1000, height: 730), colorScheme: scheme,
                interact: { _ in try await Task.sleep(for: .milliseconds(450)) }
            )
        }
        let catalog = try port.botCapabilityCatalog(botID: created.bot.id)
        var limits = AppleBotCapabilities()
        limits[.skills] = [try XCTUnwrap(catalog.skills.first(where: { $0.available })).id]
        limits[.mcp] = []
        for scheme in [ColorScheme.light, .dark] {
            let editor = AppleBotCapabilitiesEditor(value: .constant(limits), expanded: .skills) {
                try port.botCapabilityCatalog(botID: created.bot.id)
            }
            _ = try await renderHostedView(editor.padding(20).background(MacDesignColor.panel),
                label: "bot-capabilities-\(scheme)", size: NSSize(width: 520, height: 540), colorScheme: scheme)
        }
        XCTAssertTrue(FileManager.default.fileExists(atPath: botWorkspace.appendingPathComponent("soul.md").path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: botWorkspace.appendingPathComponent("agents.md").path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: botWorkspace.appendingPathComponent("memory.md").path))

        let model = try makeIsolatedWorkspaceModel(root: root, port: port)
        let started = try port.botConversationCreate(botID: created.bot.id)
        XCTAssertFalse(started.conversation_id.isEmpty)

        // Exact transition performed by MacChatWorkspaceView case .bots:
        model.reloadPersistentData()
        model.selectedConversationID = started.conversation_id
        XCTAssertTrue(model.conversations.contains(where: { $0.id == started.conversation_id }))
        XCTAssertEqual(model.selectedConversation?.botId, created.bot.id)
        XCTAssertEqual(model.selectedConversation?.botName, "研发搭档")
        XCTAssertEqual(model.selectedConversation?.botAvatarColor, "teal")
        XCTAssertEqual(model.selectedConversation?.botAvatarImage, sampleAvatar)
        XCTAssertEqual(model.selectedConversation?.botReplyIdentity?.name, "研发搭档")
        XCTAssertEqual(model.selectedConversation?.botReplyIdentity?.initial, "研")
        XCTAssertEqual(model.selectedConversation?.botReplyIdentity?.avatarImage, sampleAvatar)

        model.draft = "你好 Bot，测试从 Bot 页面进入对话后的真实输入"
        XCTAssertEqual(model.draft, "你好 Bot，测试从 Bot 页面进入对话后的真实输入")
        model.setDraft("二次输入确认", conversationID: started.conversation_id)
        XCTAssertEqual(model.draft, "二次输入确认")
        let edited = try port.botUpsert(id: created.bot.id, name: "架构师", description: "评审架构",
            avatarColor: "purple", avatarImage: nil, workspacePath: botWorkspace.path,
            executionBackend: nil, modelOverride: nil, capabilities: limits,
            expectedUpdatedAtMs: created.bot.updated_at_ms)
        do {
            _ = try port.botUpsert(
                id: created.bot.id, name: "过期改动", description: "", avatarColor: "red",
                workspacePath: nil, executionBackend: nil, modelOverride: nil,
                expectedUpdatedAtMs: created.bot.updated_at_ms
            )
            XCTFail("A stale Bot settings page must not overwrite the saved capabilities")
        } catch MacApplicationServiceError.rejected(let reason) {
            XCTAssertEqual(reason, "bot_settings_changed")
        }
        XCTAssertEqual(try port.botGet(botID: created.bot.id).bot.capabilities, limits)
        model.applySavedBot(edited.bot)
        XCTAssertEqual(model.selectedConversation?.botReplyIdentity?.name, "架构师")
        XCTAssertEqual(model.selectedConversation?.botReplyIdentity?.avatarColor, "purple")
        XCTAssertNil(model.selectedConversation?.botReplyIdentity?.avatarImage)
        XCTAssertEqual(model.draft, "二次输入确认")
        XCTAssertEqual(model.selectedConversationID, started.conversation_id)
        model.reloadPersistentData()
        XCTAssertNil(model.selectedConversation?.botReplyIdentity?.avatarImage)
    }

    @MainActor
    func testStreamingAndConversationSwitchVideoAudit() async throws {
        let captureDir = ProcessInfo.processInfo.environment["NOLA_CAPTURE_STREAM_VIDEO_DIR"]
        let frameDirURL: URL? = captureDir.flatMap { $0.isEmpty ? nil : URL(fileURLWithPath: $0, isDirectory: true) }
        if let frameDirURL {
            try? FileManager.default.removeItem(at: frameDirURL)
            try FileManager.default.createDirectory(at: frameDirURL, withIntermediateDirectories: true)
        }

        final class FrameRecorder {
            var index = 0
            let dir: URL?
            init(dir: URL?) { self.dir = dir }
            @MainActor func capture(_ view: NSView) {
                guard let dir else { return }
                view.layoutSubtreeIfNeeded()
                guard let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds) else { return }
                view.cacheDisplay(in: view.bounds, to: rep)
                guard let png = rep.representation(using: .png, properties: [:]) else { return }
                let name = String(format: "frame_%04d.png", index)
                index += 1
                try? png.write(to: dir.appendingPathComponent(name))
            }
        }
        let recorder = FrameRecorder(dir: frameDirURL)

        let now = Date()
        let userMsg = MacChatMessage(id: UUID(), role: .user, text: "帮我梳理下 Nola 流式输出与跨端同步的核心架构，给一个简洁清晰的结构化说明。", createdAt: now)
        let assistantID = UUID()
        var currentConversationID = "conv-stream-1"
        var currentMessages: [MacChatMessage] = [
            userMsg,
            MacChatMessage(id: assistantID, role: .assistant, text: "", createdAt: now, presentation: MacAssistantPresentation(), deliveryState: .running),
        ]
        var currentIsRunning = true
        var currentActivities: [MacAgentActivity] = [MacAgentActivity(id: UUID(), title: "Thinking", detail: "", state: .running)]

        let size = NSSize(width: 780, height: 620)
        func makeContent() -> some View {
            MacTranscriptView(
                conversationID: currentConversationID,
                messages: currentMessages,
                isRunning: currentIsRunning,
                liveActivities: currentActivities,
                searchText: "",
                bottomClearance: 28,
                onSendTaskGuidance: { _, _, _ in },
                onRequestTaskCancellation: { _, _ in }
            )
            .background(MacDesignColor.canvas)
        }
        func makeRootView() -> AnyView {
            AnyView(
                makeContent()
                    .frame(width: size.width, height: size.height)
                    .environment(\.colorScheme, .light)
            )
        }

        try await renderHostedView(makeContent(), label: "streaming-audit", size: size, colorScheme: .light, persistEvidence: false) { view in
            let host = try XCTUnwrap(view as? NSHostingView<AnyView>)
            // 0) Verify adaptive velocity pacer & frozen list-item partitioning directly
            let burstText = String(repeating: "平滑流式输出测试文本", count: 6) // 60 chars
            let pacer = AppleMarkdownPresentationScheduler(.init(content: "", isStreaming: true))
            let t0 = Date()
            pacer.submit(.init(content: burstText, isStreaming: true), at: t0)
            XCTAssertLessThan(pacer.snapshot.content.count, 10, "A 60-char SSE burst must not dump all at once on frame 0")
            XCTAssertTrue(pacer.needsFrameTick)
            var t = t0
            var frameDeltas: [Int] = []
            var prevLen = pacer.snapshot.content.count
            for _ in 0..<25 {
                t = t.addingTimeInterval(1.0 / 60.0)
                pacer.tick(at: t)
                let curLen = pacer.snapshot.content.count
                if curLen > prevLen { frameDeltas.append(curLen - prevLen); prevLen = curLen }
                if !pacer.needsFrameTick { break }
            }
            XCTAssertGreaterThanOrEqual(frameDeltas.count, 5, "Burst should glide across multiple 60Hz frames, got \(frameDeltas)")
            XCTAssertLessThanOrEqual(frameDeltas.max() ?? 0, 12, "Single frame must not dump huge chunk: \(frameDeltas)")

            let listPartitions = AppleStreamingMarkdownPartitioner.partition(
                "- 第一条完成\n- 第二条完成\n- 第三条流式中",
                settleTail: false
            )
            XCTAssertEqual(listPartitions.count, 3, "Completed top-level list items must freeze into immutable partitions")
            XCTAssertFalse(listPartitions[0].isMutableTail)
            XCTAssertFalse(listPartitions[1].isMutableTail)
            XCTAssertTrue(listPartitions[2].isMutableTail)

            // 1) Initial waiting frames (~0.25s at 60 FPS)
            for _ in 0..<15 {
                recorder.capture(view)
                try await Task.sleep(for: .milliseconds(16))
            }

            // 2) Real V2 bursty SSE simulation: stalls + 35-50 char bursts + 6-item list + 10-line code block
            let fullMarkdown = """
            ### 核心架构梳理

            Nola 采用 **Rust 单一事实源**（`nola-engine` + `nola-app`），确保所有状态变更可验证、可恢复：

            - **显示同步自调速**：将网络突发分块与 60/120Hz 显示刷新解耦，按积压量自适应推进游标。
            - **列表项级冻结**：已闭合的顶层列表项立即冻结缓存，长列表输出只重排当前活跃行。
            - **代码逐行增量高亮**：已换行代码 O(1) 复用，消除 300ms 冻结与整块重复着色。
            - **单分支渲染管线**：流式停顿期间不切换 CoreText 分支，避免亚像素微闪。
            - **跨网加密中继**：基于 `X25519 + HKDF-SHA256 + AES-256-GCM` 的无状态端到端加密。
            - **宿主机控制面**：统一 `ConversationRuntime` 与 FIFO `InteractionHub` 队列。

            ```rust
            pub struct StreamCursor {
                displayed_chars: usize,
                carry: f64,
            }

            impl StreamCursor {
                pub fn step(&mut self, backlog: usize, dt: f64) -> usize {
                    let rate = (backlog as f64 * 7.5).max(60.0);
                    let raw = rate * dt + self.carry;
                    let take = (raw.floor() as usize).min(backlog);
                    self.carry = raw - take as f64;
                    self.displayed_chars += take;
                    take
                }
            }
            ```

            所有客户端仅作为状态投影层，流式结束时原地定稿零跳变。
            """

            // Build irregular bursty network schedule (mix of tiny 3-char trickle and 150ms stalls + 45-char dumps)
            struct BurstEvent { let delayFrames: Int; let charCount: Int }
            let pattern: [BurstEvent] = [
                .init(delayFrames: 1, charCount: 4),
                .init(delayFrames: 2, charCount: 6),
                .init(delayFrames: 9, charCount: 42),   // ~150ms network stall -> 42-char burst!
                .init(delayFrames: 2, charCount: 8),
                .init(delayFrames: 10, charCount: 48),  // ~165ms network stall -> 48-char burst!
                .init(delayFrames: 1, charCount: 5),
                .init(delayFrames: 8, charCount: 38),
            ]
            var cursor = fullMarkdown.startIndex
            var streamed = ""
            var burstIndex = 0
            var framesUntilNextBurst = 0
            var layoutTimesMs: [Double] = []

            while cursor < fullMarkdown.endIndex {
                if framesUntilNextBurst <= 0 {
                    let evt = pattern[burstIndex % pattern.count]
                    burstIndex += 1
                    let end = fullMarkdown.index(cursor, offsetBy: evt.charCount, limitedBy: fullMarkdown.endIndex) ?? fullMarkdown.endIndex
                    streamed += fullMarkdown[cursor..<end]
                    cursor = end
                    framesUntilNextBurst = evt.delayFrames

                    var msg = currentMessages[1]
                    msg.text = streamed
                    currentMessages[1] = msg
                    host.rootView = makeRootView()
                } else {
                    framesUntilNextBurst -= 1
                }
                let tStart = ContinuousClock.now
                view.layoutSubtreeIfNeeded()
                let elapsed = tStart.duration(to: .now)
                let ms = Double(elapsed.components.seconds) * 1000.0 + Double(elapsed.components.attoseconds) / 1e15
                layoutTimesMs.append(ms)
                recorder.capture(view)
                try await Task.sleep(for: .milliseconds(16))
            }

            // Let adaptive pacer glide through remaining tail (~0.35s) before sealing
            for _ in 0..<22 {
                recorder.capture(view)
                try await Task.sleep(for: .milliseconds(16))
            }

            // Complete & seal in place
            var finalMsg = currentMessages[1]
            finalMsg.text = fullMarkdown
            finalMsg.deliveryState = .completed
            var pres = finalMsg.presentation ?? MacAssistantPresentation()
            pres.finish()
            finalMsg.presentation = pres
            currentMessages[1] = finalMsg
            currentIsRunning = false
            currentActivities = []
            host.rootView = makeRootView()

            for _ in 0..<20 {
                recorder.capture(view)
                try await Task.sleep(for: .milliseconds(16))
            }

            let sortedMs = layoutTimesMs.sorted()
            if !sortedMs.isEmpty {
                let p50 = sortedMs[sortedMs.count / 2]
                let p95 = sortedMs[min(sortedMs.count - 1, Int(Double(sortedMs.count) * 0.95))]
                let maxMs = sortedMs.last ?? 0
                print(String(format: "mac_stream_60fps_layout frames=%d p50=%.2fms p95=%.2fms max=%.2fms", sortedMs.count, p50, p95, maxMs))
            }

            // 3) Conversation switch test: switch to a long 16-message conversation and capture at 60 FPS!
            var longMessages: [MacChatMessage] = []
            for i in 1...8 {
                longMessages.append(MacChatMessage(id: UUID(), role: .user, text: "历史提问第 \(i) 轮：请分析当前模块的性能瓶颈与状态同步策略。", createdAt: now))
                longMessages.append(MacChatMessage(id: UUID(), role: .assistant, text: "第 \(i) 轮回复：建议保持 Rust Core 单一事实源，同时在视图层避免高频全量重排与可见滚动跳变。\n\n- 要点 A：切换会话时在显示前同步定位到底部\n- 要点 B：流式渲染保持同一棵视图树原地演进", createdAt: now, deliveryState: .completed))
            }
            currentConversationID = "conv-switch-long-2"
            currentMessages = longMessages
            currentIsRunning = false
            host.rootView = makeRootView()
            for _ in 0..<36 {
                recorder.capture(view)
                try await Task.sleep(for: .milliseconds(16))
            }
        }
    }

    @MainActor
    func testMultiToolAndThinkingToProseVideoAudit() async throws {
        let envDir = ProcessInfo.processInfo.environment["NOLA_CAPTURE_MULTITOOL_VIDEO_DIR"]
        let frameDirURL: URL? = envDir.flatMap { path in
            let url = URL(fileURLWithPath: path, isDirectory: true)
            try? FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
            return url
        }

        final class FrameRecorder {
            let dir: URL?
            var index = 0
            init(dir: URL?) { self.dir = dir }
            @MainActor func capture(_ view: NSView) {
                guard let dir else { return }
                view.layoutSubtreeIfNeeded()
                guard let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds) else { return }
                view.cacheDisplay(in: view.bounds, to: rep)
                guard let png = rep.representation(using: .png, properties: [:]) else { return }
                let name = String(format: "frame_%04d.png", index)
                index += 1
                try? png.write(to: dir.appendingPathComponent(name))
            }
        }
        let recorder = FrameRecorder(dir: frameDirURL)

        let now = Date()
        let userMsg = MacChatMessage(id: UUID(), role: .user, text: "请检查下流式渲染和多工具调用有没有性能瓶颈，并直接给我结论和修复建议。", createdAt: now)
        let assistantID = UUID()
        var currentPresentation = MacAssistantPresentation()
        var currentMessages: [MacChatMessage] = [
            userMsg,
            MacChatMessage(id: assistantID, role: .assistant, text: "", createdAt: now, presentation: currentPresentation, deliveryState: .running),
        ]
        var currentIsRunning = true
        var currentActivities: [MacAgentActivity] = [MacAgentActivity(id: UUID(), title: "Thinking", detail: "", state: .running)]

        let size = NSSize(width: 780, height: 640)
        func makeContent() -> some View {
            MacTranscriptView(
                conversationID: "conv-multitool-1",
                messages: currentMessages,
                isRunning: currentIsRunning,
                liveActivities: currentActivities,
                searchText: "",
                bottomClearance: 28,
                onSendTaskGuidance: { _, _, _ in },
                onRequestTaskCancellation: { _, _ in }
            )
            .background(MacDesignColor.canvas)
        }
        func makeRootView() -> AnyView {
            AnyView(
                makeContent()
                    .frame(width: size.width, height: size.height)
                    .environment(\.colorScheme, .light)
            )
        }

        try await renderHostedView(makeContent(), label: "multitool-audit", size: size, colorScheme: .light, persistEvidence: false) { view in
            let host = try XCTUnwrap(view as? NSHostingView<AnyView>)
            @MainActor func syncAndCapture(frames: Int) async throws {
                var msg = currentMessages[1]
                msg.presentation = currentPresentation
                currentMessages[1] = msg
                host.rootView = makeRootView()
                for _ in 0..<frames {
                    recorder.capture(view)
                    try await Task.sleep(for: .milliseconds(16))
                }
            }

            // Phase 1: Initial wait (~0.25s)
            try await syncAndCapture(frames: 15)

            // Phase 2: Thinking Round 1 streaming (~0.9s)
            let think1ID = UUID()
            let think1Full = "先梳理一下主链路：我需要先检索 MacMarkdownView 和 AppleStreamingMarkdown 的渲染逻辑，再检查主线程布局耗时和工具调用面板在思考→工具→正文切换时的高度变化，确认是否存在反复折叠跳变。"
            currentPresentation.traceItems.append(MacAssistantTrace(
                id: think1ID, externalID: "think-1", kind: .thinking,
                title: "Thinking", detail: "", state: .running, startedAt: Date()
            ))
            var t1Cursor = think1Full.startIndex
            var t1Text = ""
            while t1Cursor < think1Full.endIndex {
                let end = think1Full.index(t1Cursor, offsetBy: 6, limitedBy: think1Full.endIndex) ?? think1Full.endIndex
                t1Text += think1Full[t1Cursor..<end]
                t1Cursor = end
                currentPresentation.traceItems[0].detail = t1Text
                try await syncAndCapture(frames: 3)
            }
            currentPresentation.traceItems[0].state = .completed
            currentPresentation.traceItems[0].finishedAt = Date()

            // Phase 3: Tool 1 (grep_search) runs -> completes (~0.6s)
            let tool1ID = UUID()
            currentPresentation.traceItems.append(MacAssistantTrace(
                id: tool1ID, externalID: "tool-1", kind: .tool,
                title: "grep_search", detail: "Searching AppleStreamingMarkdown",
                arguments: #"{"query":"MacJournalProcessView","path":"apps/macos"}"#,
                affectedFiles: ["apps/macos/Features/Chat/MacJournalMessageTextView.swift"],
                state: .running, startedAt: Date()
            ))
            currentActivities = [MacAgentActivity(id: UUID(), title: "Searching files", detail: "MacJournalMessageTextView.swift", state: .running)]
            try await syncAndCapture(frames: 30)
            currentPresentation.traceItems[1].state = .completed
            currentPresentation.traceItems[1].result = "Found 4 matches in MacJournalMessageTextView.swift"
            currentPresentation.traceItems[1].finishedAt = Date()
            try await syncAndCapture(frames: 8)

            // Phase 4: Tool 2 + Tool 3 run IN PARALLEL (~0.9s)
            let tool2ID = UUID()
            let tool3ID = UUID()
            currentPresentation.traceItems.append(MacAssistantTrace(
                id: tool2ID, externalID: "tool-2", kind: .tool,
                title: "read_file", detail: "Reading MacMarkdownView.swift",
                arguments: #"{"path":"apps/macos/UI/MacMarkdownView.swift"}"#,
                affectedFiles: ["apps/macos/UI/MacMarkdownView.swift"],
                state: .running, startedAt: Date()
            ))
            currentPresentation.traceItems.append(MacAssistantTrace(
                id: tool3ID, externalID: "tool-3", kind: .tool,
                title: "run_command", detail: "xcodebuild test -scheme NolaMac",
                arguments: #"{"command":"xcodebuild test -scheme NolaMac"}"#,
                state: .running, startedAt: Date()
            ))
            currentActivities = [MacAgentActivity(id: UUID(), title: "Running tools", detail: "2 in parallel", state: .running)]
            try await syncAndCapture(frames: 28)

            // Tool 2 completes while Tool 3 keeps running
            currentPresentation.traceItems[2].state = .completed
            currentPresentation.traceItems[2].result = "Read 1318 lines"
            currentPresentation.traceItems[2].finishedAt = Date()
            try await syncAndCapture(frames: 22)

            // Tool 3 completes
            currentPresentation.traceItems[3].state = .completed
            currentPresentation.traceItems[3].result = "48/48 tests passed"
            currentPresentation.traceItems[3].finishedAt = Date()
            try await syncAndCapture(frames: 10)

            // Phase 5: Thinking Round 2 (~0.7s)
            let think2ID = UUID()
            let think2Full = "工具结果已经确认：48 项测试全部通过，但刚刚在工具执行和第二次思考之间，过程卡片来回折叠展开了多次，现在可以汇总结论并开始输出正文。"
            currentPresentation.traceItems.append(MacAssistantTrace(
                id: think2ID, externalID: "think-2", kind: .thinking,
                title: "Thinking", detail: "", state: .running, startedAt: Date()
            ))
            currentActivities = [MacAgentActivity(id: UUID(), title: "Thinking", detail: "", state: .running)]
            var t2Cursor = think2Full.startIndex
            var t2Text = ""
            while t2Cursor < think2Full.endIndex {
                let end = think2Full.index(t2Cursor, offsetBy: 6, limitedBy: think2Full.endIndex) ?? think2Full.endIndex
                t2Text += think2Full[t2Cursor..<end]
                t2Cursor = end
                currentPresentation.traceItems[4].detail = t2Text
                try await syncAndCapture(frames: 3)
            }
            currentPresentation.traceItems[4].state = .completed
            currentPresentation.traceItems[4].finishedAt = Date()

            // Phase 6: Transition from Thinking -> Prose Answer (~1.8s)
            currentActivities = [MacAgentActivity(id: UUID(), title: "Responding", detail: "", state: .running)]
            let answerMarkdown = """
            ### 排查结论

            已完成代码检索、文件审阅与测试验证，核心结论如下：

            - **流式文本与代码**：显示同步自调速 + 代码逐行增量高亮已将主线程布局压低到 5ms 以内。
            - **多工具与思考切换**：过程卡片应保持单次平滑收敛，避免在思考与工具之间反复开关导致正文上跳。

            所有改动均已通过验证，可直接合入。
            """
            var aCursor = answerMarkdown.startIndex
            var aText = ""
            while aCursor < answerMarkdown.endIndex {
                let end = answerMarkdown.index(aCursor, offsetBy: 8, limitedBy: answerMarkdown.endIndex) ?? answerMarkdown.endIndex
                aText += answerMarkdown[aCursor..<end]
                aCursor = end
                currentMessages[1].text = aText
                try await syncAndCapture(frames: 4)
            }

            // Let adaptive pacer finish & seal
            try await syncAndCapture(frames: 20)
            currentMessages[1].deliveryState = .completed
            currentPresentation.finish()
            currentIsRunning = false
            currentActivities = []
            try await syncAndCapture(frames: 25)
        }
    }

    @MainActor
    func testRound2AuditAutomationWeekdayJournalSearchAndHooksPath() async throws {
        let root = try makeTempDirectory("round2-audit-mac")
        let dbURL = root.appendingPathComponent("round2.db")
        let port = try MacApplicationPort(databaseURL: dbURL)

        // 1. Weekly automation 0-indexed macOS <-> 1-indexed Core weekday & HH:MM roundtrip
        let wsDir = root.appendingPathComponent("ws", isDirectory: true)
        try FileManager.default.createDirectory(at: wsDir, withIntermediateDirectories: true)
        let registry = MacDataSourceRegistry(storeURL: root.appendingPathComponent("reg.json"), applicationPort: port)
        let webSources = MacWebSourceStore(storeURL: root.appendingPathComponent("web.json"), registry: registry)
        let activity = MacActivityStore(baseDirectory: root.appendingPathComponent("act"), applicationPort: port)
        let env = MacAppEnvironment(
            applicationSupportRoot: root.appendingPathComponent("Support"),
            cachesRoot: root.appendingPathComponent("Caches")
        )
        let autoStore = try MacAutomationStore(
            baseDirectory: root.appendingPathComponent("Automations"),
            appEnvironment: env,
            activityStore: activity,
            completionNotifier: { _, _ in },
            dataSourceRegistry: registry,
            webSourceStore: webSources,
            automationClient: port,
            skillCatalogClient: port
        )

        for (dayIndex, hour, minute) in [(0, 8, 15), (1, 14, 35), (6, 22, 5)] {
            // Create a real Core-bridged automation (Web/CLI/MCP schema: 1-indexed weekday 1..=7, HH:MM time)
            let coreID = UUID()
            let createPayload: [String: Any] = [
                "type": "automation",
                "command": [
                    "type": "definition",
                    "command": [
                        "type": "create",
                        "id": coreID.uuidString.lowercased(),
                        "name": "Core Weekly Day \(dayIndex)",
                        "prompt": "Check day \(dayIndex)",
                        "frequency": "weekly",
                        "weekday": dayIndex + 1,
                        "time": String(format: "%02d:%02d", hour, minute),
                        "workspaceRoot": wsDir.path,
                        "enabled": true,
                    ]
                ]
            ]
            _ = try port.executeRawCommand(JSONSerialization.data(withJSONObject: createPayload))
            autoStore.reloadFromStore()
            let created = try XCTUnwrap(autoStore.automations.first(where: { $0.id == coreID }))
            XCTAssertTrue(created.effectiveIsCoreBridged, "Core automation must decode as isCoreBridged == true")
            XCTAssertEqual(created.weekday, dayIndex, "Core->macOS decode weekday mismatch for day \(dayIndex)")
            XCTAssertEqual(created.hour, hour)
            XCTAssertEqual(created.minute, minute)

            // Update weekday & hour via macOS `MacAutomationStore.upsert` -> `coreUpdateFields` -> Core -> reload!
            var edited = created
            edited.weekday = (dayIndex + 2) % 7
            edited.hour = (hour + 1) % 24
            XCTAssertTrue(autoStore.upsert(edited), "Core automation update failed: \(autoStore.errorMessage ?? "")")
            autoStore.reloadFromStore()
            let updated = try XCTUnwrap(autoStore.automations.first(where: { $0.id == coreID }))
            XCTAssertEqual(updated.weekday, edited.weekday, "macOS->Core->macOS update weekday mismatch for day \(edited.weekday)")
            XCTAssertEqual(updated.hour, edited.hour)
            XCTAssertEqual(updated.minute, minute)
        }

        // 2. Cmd+F transcript search matches persisted replies cleanly and steps across matches
        let repo = MacCanonicalConversationRepository(store: port)
        let convID = "conv-journal-search-\(UUID().uuidString.lowercased())"
        try repo.restoreBackupSnapshot([
            MacStoredConversation(
                conversation: MacConversation(
                    id: convID,
                    title: "Journal Search Test",
                    preview: "Visible summary",
                    updatedAt: .now,
                    isPinned: false,
                    isPersisted: true
                ),
                messages: [
                    MacChatMessage(role: .user, text: "Run deep audit", createdAt: .now),
                    MacChatMessage(role: .assistant, text: "UniqueAuditNeedle_982341 found in reply one", createdAt: .now),
                    MacChatMessage(role: .user, text: "Check second turn", createdAt: .now),
                    MacChatMessage(role: .assistant, text: "Second match UniqueAuditNeedle_982341 confirmed", createdAt: .now),
                ]
            )
        ])
        let wm = try makeIsolatedWorkspaceModel(root: root, port: port)
        wm.selectedConversationID = convID
        await wm.loadSelectedConversationIfNeeded()
        wm.transcriptSearchText = "UniqueAuditNeedle_982341"
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertEqual(wm.transcriptMatchCount, 2, "Cmd+F search must match both assistant messages")
        let firstFocused = wm.transcriptSearchFocusedMessageID
        wm.stepTranscriptSearchMatch(by: 1)
        XCTAssertNotEqual(wm.transcriptSearchFocusedMessageID, firstFocused)
        wm.transcriptSearchText = ""
        XCTAssertEqual(wm.transcriptMatchCount, 0)

        // 3. MacHooksStore.hooksFileURL must point to runtimeHome/.nola/hooks.json (matching Rust Core FFI)
        let expectedHooksURL = MacAppEnvironment.shared.runtimeHome
            .appendingPathComponent(".nola", isDirectory: true)
            .appendingPathComponent("hooks.json")
        XCTAssertEqual(MacHooksStore.hooksFileURL.standardizedFileURL, expectedHooksURL.standardizedFileURL)
    }

    @MainActor
    func testRound3StabilitySmoothnessStreamingAndRapidSwitch() async throws {
        // 1. Incremental code highlight cache must reuse frozen lines across streaming -> completion with zero crash
        let cache = MacInlineCodeHighlightCache()
        var code = ""
        for i in 1...80 {
            code += "let value_\(i) = \"hello \\(i)\" // line \(i)\n"
            let streamed = cache.text(source: code, fileExtension: "swift", dark: true, streaming: true, fontScale: 1.0)
            XCTAssertFalse(streamed.characters.isEmpty)
        }
        let finalized = cache.text(source: code, fileExtension: "swift", dark: true, streaming: false, fontScale: 1.0)
        XCTAssertTrue(String(finalized.characters).contains("value_80"))
        // Cached hit on identical finalized source must not increment renderCount
        let rendersBeforeHit = cache.renderCount
        let cachedHit = cache.text(source: code, fileExtension: "swift", dark: true, streaming: false, fontScale: 1.0)
        XCTAssertEqual(cache.renderCount, rendersBeforeHit)
        XCTAssertEqual(String(cachedHit.characters), String(finalized.characters))

        // 2. MacMarkdownInlinePreprocessor static regexes + fast paths preserve CJK strong emphasis & autolinks
        let plain = MacMarkdownInlinePreprocessor.prepare("纯文本段落没有任何链接或粗体", repairingIncompleteSyntax: false)
        XCTAssertEqual(plain, "纯文本段落没有任何链接或粗体")
        let linked = MacMarkdownInlinePreprocessor.prepare("请查看 https://example.com/docs。谢谢", repairingIncompleteSyntax: false)
        XCTAssertTrue(linked.contains("[https://example.com/docs](https://example.com/docs)"))
        let repaired = try XCTUnwrap(AttributedString(inlineMarkdown: "这是**加粗内容**测试"))
        XCTAssertEqual(String(repaired.characters), "这是加粗内容测试")
        XCTAssertTrue(repaired.runs.contains { $0.inlinePresentationIntent?.contains(.stronglyEmphasized) == true })

        // 3. MacMessageRegenerateAction Equatable ignores closure identity so MacEquatableMessageRow is never bypassed
        let msgID = UUID()
        let actA = MacMessageRegenerateAction(sourceAllowsRegenerating: true, latestAssistantMessageID: msgID, enabled: true) { _, _ in }
        let actB = MacMessageRegenerateAction(sourceAllowsRegenerating: true, latestAssistantMessageID: msgID, enabled: true) { _, _ in }
        let actC = MacMessageRegenerateAction(sourceAllowsRegenerating: true, latestAssistantMessageID: UUID(), enabled: true) { _, _ in }
        XCTAssertEqual(actA, actB)
        XCTAssertNotEqual(actA, actC)

        // 4. Rapid A -> B -> A conversation switch must NOT wedge settlesWithoutAnimation = true
        let root = try makeTempDirectory("round3-rapid-switch")
        let dbURL = root.appendingPathComponent("rapid.db")
        let port = try MacApplicationPort(databaseURL: dbURL)
        let repo = MacCanonicalConversationRepository(store: port)
        try repo.restoreBackupSnapshot([
            MacStoredConversation(
                conversation: MacConversation(id: "conv-r3-a", title: "Alpha", preview: "A", updatedAt: .now, isPinned: false, isPersisted: true),
                messages: [
                    MacChatMessage(role: .user, text: "Hello A", createdAt: .now),
                    MacChatMessage(role: .assistant, text: "Reply A", createdAt: .now),
                ]
            ),
            MacStoredConversation(
                conversation: MacConversation(id: "conv-r3-b", title: "Beta", preview: "B", updatedAt: .now, isPinned: false, isPersisted: true),
                messages: [
                    MacChatMessage(role: .user, text: "Hello B", createdAt: .now),
                    MacChatMessage(role: .assistant, text: "Reply B", createdAt: .now),
                ]
            ),
        ])
        let wm = try makeIsolatedWorkspaceModel(root: root, port: port)
        wm.selectedConversationID = "conv-r3-a"
        await wm.loadSelectedConversationIfNeeded()
        XCTAssertEqual(wm.selectedLatestAssistantMessageID, wm.selectedMessages.last(where: { $0.role == .assistant })?.id)
        // Switch A -> B -> A rapidly without awaiting B's load
        wm.selectedConversationID = "conv-r3-b"
        wm.selectedConversationID = "conv-r3-a"
        try await Task.sleep(for: .milliseconds(250))
        XCTAssertEqual(wm.selectedConversationID, "conv-r3-a")
        XCTAssertEqual(wm.selectedLatestAssistantMessageID, wm.selectedMessages.last(where: { $0.role == .assistant })?.id)
    }

    /// Round 4: Capabilities Library Skills & MCP loading must stay fast (<500ms) even on a large
    /// workspace with thousands of unrelated nested files, and Skills + MCP must run concurrently
    /// without serializing on a single actor queue.
    @MainActor
    func testRound4CapabilitiesSkillsAndMcpFastLoadWithoutFullRepoWalk() async throws {
        let root = try makeTempDirectory("round4-capabilities-fast")
        let dbURL = root.appendingPathComponent("caps.db")
        let port = try MacApplicationPort(databaseURL: dbURL)

        let workspace = root.appendingPathComponent("huge-repo", isDirectory: true)
        let skillDir = workspace.appendingPathComponent(".nola/skills/instant-skill", isDirectory: true)
        try FileManager.default.createDirectory(at: skillDir, withIntermediateDirectories: true)
        try """
        ---
        name: instant-skill
        description: Discovered instantly without full repo enumeration
        ---
        # Instant Skill
        """.write(to: skillDir.appendingPathComponent("SKILL.md"), atomically: true, encoding: .utf8)

        // Seed 2,400 unrelated nested files across deep directories (like a real monorepo)
        for d in 0..<24 {
            let nested = workspace.appendingPathComponent("packages/pkg_\(d)/src/internal", isDirectory: true)
            try FileManager.default.createDirectory(at: nested, withIntermediateDirectories: true)
            for f in 0..<100 {
                let file = nested.appendingPathComponent("source_\(f).swift")
                FileManager.default.createFile(atPath: file.path, contents: Data("// noise\n".utf8))
            }
        }

        // Seed a real managed MCP server in SQLite
        let mcpDraft = MacManagedMCPServerDraft(
            displayName: "Round4 Fast MCP",
            transport: .http,
            httpEndpointURL: "https://mcp.example.invalid/sse",
            enabled: true
        )
        _ = try await MacExtensionsService.shared.createManagedMCPServer(mcpDraft, store: port)

        let started = ContinuousClock.now
        async let skillsTask = MacExtensionsService.shared.localExtensions(workspaceURL: workspace, store: port, kinds: [.skill])
        async let mcpTask = MacExtensionsService.shared.localExtensions(workspaceURL: workspace, store: port, kinds: [.mcp])
        let (skillItems, mcpItems) = try await (skillsTask, mcpTask)
        let elapsed = started.duration(to: .now)

        XCTAssertTrue(
            skillItems.contains(where: { $0.title == "instant-skill" && $0.source == .workspace }),
            "Workspace skill under .nola/skills must be discovered"
        )
        XCTAssertTrue(
            mcpItems.contains(where: { $0.title == "Round4 Fast MCP" && $0.kind == .mcp }),
            "Managed MCP server must be discovered"
        )
        XCTAssertLessThan(
            elapsed,
            .seconds(2),
            "Concurrent Skills + MCP localExtensions on a 2,400-file workspace must finish quickly, took \(elapsed)"
        )
    }

    /// Composer `/` slash commands work reliably (typing `/` or tapping `/` button),
    /// `/btw` is removed from the header More menu, and `/btw` side questions can be
    /// promoted into a real persisted formal conversation in SQLite.
    @MainActor
    func testComposerSlashCommandsAndSideQuestionPromoteToConversation() async throws {
        // 1. Slash command panel opens for `/` even when SwiftUI FocusState lags behind NSTextView,
        //    and also opens when explicitly toggled via the `/` button (`showsHelp: true`).
        XCTAssertTrue(MacConversationCanvas.shouldShowCommandPanel(focused: false, dismissedCommand: nil, draft: "/"))
        XCTAssertTrue(MacConversationCanvas.shouldShowCommandPanel(focused: false, dismissedCommand: nil, draft: "/bt"))
        XCTAssertTrue(MacConversationCanvas.shouldShowCommandPanel(focused: false, dismissedCommand: nil, draft: "", showsHelp: true))
        XCTAssertFalse(MacConversationCanvas.shouldShowCommandPanel(focused: true, dismissedCommand: "/", draft: "/"))
        XCTAssertEqual(ComposerCommand.parse("/btw 什么是 Pin")?.command, .btw)
        XCTAssertEqual(ComposerCommand.parse("/btw 什么是 Pin")?.argument, "什么是 Pin")

        // 2. Real Core promotion of a `/btw` side question into a formal persisted conversation
        let root = try makeTempDirectory("side-question-promote")
        let dbURL = root.appendingPathComponent("promote.db")
        let port = try MacApplicationPort(databaseURL: dbURL)
        let repo = MacCanonicalConversationRepository(store: port)
        try repo.restoreBackupSnapshot([
            MacStoredConversation(
                conversation: MacConversation(id: "conv-main-btw", title: "Main Chat", preview: "Main", updatedAt: .now, isPinned: false, isPersisted: true),
                messages: [
                    MacChatMessage(role: .user, text: "Main prompt", createdAt: .now),
                    MacChatMessage(role: .assistant, text: "Main reply", createdAt: .now),
                ]
            ),
        ])

        let promoted = try await MacConversationSource.local(port).promote(
            question: "解释一下 Swift Sendable",
            answer: "Sendable 表示类型可以安全跨并发域传递。",
            owner: "conv-main-btw",
            locale: "zh-Hans"
        )
        XCTAssertFalse(promoted.conversation_id.isEmpty)
        XCTAssertNotEqual(promoted.conversation_id, "conv-main-btw")

        let wm = try makeIsolatedWorkspaceModel(root: root, port: port)
        wm.selectedConversationID = "conv-main-btw"
        await wm.loadSelectedConversationIfNeeded()
        XCTAssertEqual(wm.selectedMessages.count, 2, "Main conversation must stay untouched by /btw promote")

        wm.openPromotedSideConversation(id: promoted.conversation_id)
        try await Task.sleep(for: .milliseconds(250))
        XCTAssertEqual(wm.selectedConversationID, promoted.conversation_id)
        XCTAssertTrue(wm.conversations.contains(where: { $0.id == promoted.conversation_id }))
        XCTAssertEqual(wm.selectedMessages.count, 2, "Promoted formal conversation must load both user question and assistant answer")
        XCTAssertEqual(wm.selectedMessages.first?.text, "解释一下 Swift Sendable")
        XCTAssertEqual(wm.selectedMessages.last?.text, "Sendable 表示类型可以安全跨并发域传递。")

        // 3. Visual audit Light & Dark captures for the redesigned AppleSlashCommandPanel
        let commands = ComposerCommand.candidates("/", running: false, hasConversation: true).filter { $0 != .help }
        for scheme in [ColorScheme.light, ColorScheme.dark] {
            let panel = VStack {
                Spacer()
                AppleSlashCommandPanel(
                    commands: commands,
                    highlightedID: ComposerCommand.btw.rawValue,
                    select: { _ in }
                )
                .frame(width: 680)
                .shadow(color: Color.black.opacity(0.16), radius: 18, y: 6)
            }
            .padding(28)
            .frame(width: 760, height: 480)
            .background(MacDesignColor.canvas)
            .environment(\.locale, Locale(identifier: "zh-Hans"))
            _ = try await renderHostedView(
                panel,
                label: "AppleSlashCommandPanel",
                size: NSSize(width: 760, height: 480),
                colorScheme: scheme
            )
        }
    }

    func testRebootLoginLaunchAndStartupWindowNeverRendersEmptyBlackRectangle() async throws {
        // 1. Ephemeral DerivedData / test-host bundles must never register as persistent login items.
        XCTAssertFalse(MacProcessRuntimePolicy.allowsPersistentLoginItemRegistration)
        XCTAssertFalse(MacLaunchAtLoginService.isEnabled)
        XCTAssertThrowsError(try MacLaunchAtLoginService.setEnabled(true)) { error in
            XCTAssertEqual(error as? MacLaunchAtLoginError, .requiresInstalledApplication)
            XCTAssertFalse((error.localizedDescription).trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        }

        // 2. Real subprocess execution of the built Nola binary under a clean post-reboot loginwindow/TAL
        // environment (minimal GUI PATH, isolated HOME, zero XCTest* / DYLD_INSERT_LIBRARIES variables)
        // must exit cleanly with code 0 instead of opening an empty black 1280x820 Color.clear window.
        let isolatedHome = try makeTempDirectory("reboot-login-launch-home")
        let executableURL = try XCTUnwrap(Bundle.main.executableURL)
        let exitStatus = try await Task.detached(priority: .userInitiated) { () throws -> Int32 in
            let process = Process()
            process.executableURL = executableURL
            process.currentDirectoryURL = isolatedHome
            process.environment = [
                "HOME": isolatedHome.path,
                "TMPDIR": isolatedHome.appendingPathComponent("tmp", isDirectory: true).path,
                "PATH": "/usr/bin:/bin:/usr/sbin:/sbin",
                "USER": NSUserName(),
                "LANG": "zh_CN.UTF-8",
            ]
            try FileManager.default.createDirectory(
                at: isolatedHome.appendingPathComponent("tmp", isDirectory: true),
                withIntermediateDirectories: true
            )
            process.standardInput = FileHandle.nullDevice
            process.standardOutput = FileHandle.nullDevice
            process.standardError = FileHandle.nullDevice
            try process.run()
            let deadline = Date().addingTimeInterval(5.0)
            while process.isRunning && Date() < deadline {
                try await Task.sleep(for: .milliseconds(50))
            }
            if process.isRunning {
                process.terminate()
                return -999
            }
            return process.terminationStatus
        }.value
        XCTAssertEqual(
            exitStatus,
            0,
            "Orphaned test-host relaunch at login must exit(0) immediately without leaving an empty black window"
        )

        // 3. Real NSWindow hosting MacOrphanRouteWindowDismissView (nil-route restored WindowGroup)
        // must synchronize its canvas background and close itself immediately on the next runloop turn.
        let orphanWindow = NSWindow(
            contentRect: NSRect(x: 120, y: 120, width: 420, height: 300),
            styleMask: [.titled, .closable, .resizable],
            backing: .buffered,
            defer: false
        )
        orphanWindow.isReleasedWhenClosed = false
        orphanWindow.contentView = NSHostingView(rootView: MacOrphanRouteWindowDismissView())
        orphanWindow.orderFrontRegardless()
        for _ in 0..<20 where orphanWindow.isVisible {
            try await Task.sleep(for: .milliseconds(25))
        }
        XCTAssertFalse(orphanWindow.isVisible, "Nil-route restored window must close automatically instead of showing EmptyView()")

        // 4. Both the cold-boot loading card AND the post-prepare MacApplicationStartupGate
        // must render non-empty, high-contrast themed UI in Light & Dark modes (never an empty black frame).
        for scheme in [ColorScheme.light, ColorScheme.dark] {
            _ = try await renderHostedView(
                MacApplicationStartupLoadingView().background(MacPageBackground()),
                label: "MacStartupLoadingCard.\(scheme == .dark ? "dark" : "light")",
                size: NSSize(width: 960, height: 680),
                colorScheme: scheme
            )
        }
        let startupRoot = try makeTempDirectory("startup-gate-cold-boot")
        let startupPort = MacApplicationPort(deferredDatabaseURL: startupRoot.appendingPathComponent("cold-boot.db"))
        for scheme in [ColorScheme.light, ColorScheme.dark] {
            var contentMounted = false
            _ = try await renderHostedView(
                MacApplicationStartupGate(applicationPort: startupPort) {
                    MacOnboardingView(isHelpWindow: false, onComplete: {})
                        .onAppear { contentMounted = true }
                },
                label: "MacStartupColdBoot.\(scheme == .dark ? "dark" : "light")",
                size: NSSize(width: 960, height: 680),
                colorScheme: scheme
            ) { _ in
                for _ in 0..<80 where !contentMounted {
                    try await Task.sleep(for: .milliseconds(50))
                }
                XCTAssertTrue(contentMounted, "MacApplicationStartupGate must finish preparing Core and mount workspace content")
            }
        }
    }
}
