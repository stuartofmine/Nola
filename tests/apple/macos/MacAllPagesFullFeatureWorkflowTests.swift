// SPDX-License-Identifier: Apache-2.0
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
        let bookmarkStore = MacSecurityScopedBookmarkStore(defaults: defaults)
        return MacWorkspaceModel(
            canonicalRepository: repository,
            localAgentRuntime: agentRuntime,
            remoteHost: E2ENoOpRemoteHost(),
            modelApplication: port,
            bookmarkStore: bookmarkStore,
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

    @discardableResult
    private func renderHostedView<V: View>(
        _ view: V,
        label: String,
        size: NSSize = NSSize(width: 1120, height: 760),
        colorScheme: ColorScheme = .dark,
        expectedText: String? = nil,
        interact: ((NSView) async throws -> Void)? = nil
    ) async throws -> Data {
        let wrapped = AnyView(
            view
                .frame(width: size.width, height: size.height)
                .environment(\.colorScheme, colorScheme)
        )
        let hosting = NSHostingView(rootView: wrapped)
        hosting.frame = NSRect(origin: .zero, size: size)
        let window = NSWindow(
            contentRect: hosting.frame,
            styleMask: [.titled, .closable, .resizable],
            backing: .buffered,
            defer: false
        )
        window.isReleasedWhenClosed = false
        window.appearance = NSAppearance(named: colorScheme == .dark ? .darkAqua : .aqua)
        window.contentView = hosting
        window.orderBack(nil)
        try await Task.sleep(for: .milliseconds(150))
        window.displayIfNeeded()
        hosting.layoutSubtreeIfNeeded()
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
            let request = VNRecognizeTextRequest()
            request.recognitionLevel = .fast
            request.minimumTextHeight = 0.003
            for (stage, devices) in try request.supportedComputeStageDevices {
                if let cpu = devices.first(where: { if case .cpu = $0 { return true }; return false }) {
                    request.setComputeDevice(cpu, for: stage)
                }
            }
            request.recognitionLanguages = ["en-US"]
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
        try assertRenderedBitmapHasVisibleInk(try XCTUnwrap(rep.cgImage), context: label)
        window.contentView = nil
        window.close()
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
            authorizationResolver: { _ in true },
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
        try await renderHostedView(
            MacAutomationCenterView(navigation: autoNav, store: automationStore, activityStore: activityStore)
                .environment(\.macActivityApplicationClient, port),
            label: "MacAutomationCenterView.runHistory",
            colorScheme: .light
        )
        try await renderHostedView(
            MacActivityCenterView(automationOnly: false)
                .environment(\.macActivityApplicationClient, port),
            label: "MacActivityCenterView.all",
            colorScheme: .dark
        )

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
        let readable: ReadableTemplatesResponse = try port.executeExpertHost(.readableTemplates(authority: .local()))
        XCTAssertGreaterThanOrEqual(readable.revision, 1)
        let roleCatalog = try roomService.roleTemplates()
        XCTAssertFalse(roleCatalog.templates.isEmpty, "Built-in expert role templates should be available")

        // 4c. Create an AgentRoom, add/remove participants, post messages, load transcript
        let room0 = try roomService.create(title: "Nola 2.0 Release Room")
        XCTAssertEqual(room0.room.title, "Nola 2.0 Release Room")

        let room1 = try roomService.join(agent: updatedArchitect, room: room0)
        let room2 = try roomService.join(agent: updatedAuditor, room: room1)
        let activeParticipants = room2.room.participants.filter(\.active)
        XCTAssertEqual(activeParticipants.count, 2)
        let architectPart = try XCTUnwrap(activeParticipants.first(where: { $0.agentID == updatedArchitect.id }))
        let auditorPart = try XCTUnwrap(activeParticipants.first(where: { $0.agentID == updatedAuditor.id }))

        // Post messages directed to participants & read back transcript
        let nowMs = Int64(Date().timeIntervalSince1970 * 1_000)
        let sub1 = try roomService.submit(
            MacRoomSubmissionInput(
                roomID: room2.room.id,
                submissionID: "sub-arch-\(UUID().uuidString.lowercased())",
                expectedRoomRevision: room2.revision,
                text: "Verify FFI ABI surface stability across all 8 crates.",
                participantID: architectPart.id,
                atMs: nowMs
            )
        )
        let sub2 = try roomService.submit(
            MacRoomSubmissionInput(
                roomID: room2.room.id,
                submissionID: "sub-sec-\(UUID().uuidString.lowercased())",
                expectedRoomRevision: room2.revision,
                text: "Audit MCP OAuth PKCE flow and SSRF blocklist.",
                participantID: auditorPart.id,
                atMs: nowMs + 10
            )
        )
        XCTAssertEqual(sub1.state, "selected")
        XCTAssertEqual(sub1.selectedParticipantID, architectPart.id)
        XCTAssertEqual(sub2.state, "selected")
        XCTAssertEqual(sub2.selectedParticipantID, auditorPart.id)

        let transcript = try roomService.submissions(roomID: room2.room.id)
        XCTAssertEqual(transcript.count, 2)
        XCTAssertTrue(transcript.contains(where: { $0.id == sub1.id && $0.input.text.contains("FFI ABI") }))
        XCTAssertTrue(transcript.contains(where: { $0.id == sub2.id && $0.input.text.contains("OAuth PKCE") }))
        let loadedSingle = try XCTUnwrap(try roomService.submission(roomID: room2.room.id, submissionID: sub1.id))
        XCTAssertEqual(loadedSingle.input.text, sub1.input.text)

        // Remove (deactivate) one participant
        let room3 = try roomService.deactivate(participantID: auditorPart.id, room: room2)
        let remainingActive = room3.room.participants.filter(\.active)
        XCTAssertEqual(remainingActive.count, 1)
        XCTAssertEqual(remainingActive.first?.id, architectPart.id)

        // 4d. Render REAL Expert & Room UI views
        let roomWorkspace = MacAgentRoomWorkspace(service: roomService)
        roomWorkspace.directory = dir4.agents
        roomWorkspace.rooms = [room3]
        let parentID = "expert-review"
        let review = sub1.input.text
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
        try await renderHostedView(
            MacUnifiedExpertTranscript(model: workspaceModel, workspace: roomWorkspace, width: 760),
            label: "MacUnifiedExpertTranscript",
            colorScheme: .dark
        )

        // 4e. Delete the room & verify removal persists across cold reopen
        let deleteResult = try port.executeAgentRoomEnvelope(
            .object([
                "type": .string("agent_room"),
                "command": .object([
                    "type": .string("delete_room"),
                    "room_id": .string(room3.room.id)
                ])
            ])
        )
        if case .object(let fields) = deleteResult {
            XCTAssertEqual(fields["deleted"], .bool(true))
        } else {
            XCTFail("Expected JSON object from delete_room, got \(deleteResult)")
        }

        let reopenedRooms = MacAgentRoomService(runtime: try MacApplicationPort(databaseURL: dbURL))
        XCTAssertFalse(try reopenedRooms.list().contains(where: { $0.room.id == room3.room.id }))
        XCTAssertEqual(try reopenedRooms.directory().agents.count, dir4.agents.count)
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
            let process = MacJournalProcessView(
                partIDs: ["review"], delivery: nil, requiresAttention: false,
                toolCount: 0, attentionState: nil, reasoningOnly: true, hasLiveReasoning: false
            ) {
                Text("检查会话记录，核对工具调用顺序。\n比较各平台的阅读位置。\n确认展开与收起时，后续消息跟随正文移动。")
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.vertical, 14)
            }
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { heights.append($0) }
            try await renderHostedView(
                VStack(alignment: .leading) {
                    process
                    Text("检查完成。")
                    Spacer()
                }.padding(12).frame(width: 450, height: 260, alignment: .topLeading),
                label: "MacReasoningDisclosure", size: NSSize(width: 450, height: 260), colorScheme: scheme
            ) { root in
                let start = try XCTUnwrap(heights.last)
                try await self.click(x: 60, y: 26, in: root)
                try await Task.sleep(for: .milliseconds(240))
                let end = try XCTUnwrap(heights.last)
                XCTAssertGreaterThan(end, start + 40)
                if !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion {
                    XCTAssertTrue(heights.contains { $0 > start + 1 && $0 < end - 1 }, "Expansion heights: \(heights)")
                }
                heights.removeAll()
                try await self.click(x: 60, y: 26, in: root)
                try await Task.sleep(for: .milliseconds(240))
                XCTAssertEqual(try XCTUnwrap(heights.last), start, accuracy: 1)
                if !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion {
                    XCTAssertTrue(heights.contains { $0 > start + 1 && $0 < end - 1 }, "Collapse heights: \(heights)")
                }
                try await self.click(x: 60, y: 26, in: root)
                try await Task.sleep(for: .milliseconds(200))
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

    func testWorktreeReviewSidebar() async throws {
        let root = try makeTempDirectory("worktree-review")
        let repo = root.appendingPathComponent("repo")
        let git = Process()
        git.executableURL = URL(fileURLWithPath: "/usr/bin/git")
        git.arguments = ["init", "-q", "-b", "main", repo.path]
        try git.run()
        git.waitUntilExit()
        XCTAssertEqual(git.terminationStatus, 0)
        try "Review".write(to: repo.appendingPathComponent("notes.txt"), atomically: true, encoding: .utf8)
        let port = try MacApplicationPort(databaseURL: root.appendingPathComponent("sidebar.db"))
        let model = try makeIsolatedWorkspaceModel(root: root, port: port)
        defer { model.presentationDidDetach() }
        model.workspaceURL = repo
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
            let branches = MacWorktreeFanoutSheet(parentConversationID: id, repoRoot: root.path,
                onOpenConversation: { _ in }, onClose: {}, port: port)
            try await renderHostedView(branches, label: "LocalBranches", size: NSSize(width: 620, height: 540), colorScheme: scheme)
            try await renderHostedView(panel, label: "TerminalIdle", colorScheme: scheme)
            defer { _ = try? port.externalTerminalStop(conversationID: id) }
            try await renderHostedView(panel, label: "TerminalLive", colorScheme: scheme) { view in
                try await self.click(x: 560, y: 453, in: view)
                for _ in 0..<35 {
                    let snapshot = try port.externalTerminalSnapshot(conversationID: id)
                    if snapshot.mode == "pty" && snapshot.running && snapshot.screen?.isEmpty == false { break }
                    try await Task.sleep(for: .milliseconds(200))
                }
                let ready = try port.externalTerminalSnapshot(conversationID: id)
                XCTAssertEqual(ready.mode, "pty")
                XCTAssertTrue(ready.running)
                try await Task.sleep(for: .milliseconds(700))
            }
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
        let runtime = MacAgentHostRuntime(credentialStore: MacAppleChatConfigurationStore(applicationPort: port))
        let model = MacWorkspaceModel(canonicalRepository: repo, localAgentRuntime: runtime,
            remoteHost: MacRemoteHostService.shared, modelApplication: port,
            activityStore: MacActivityStore(baseDirectory: root.appendingPathComponent("Activity")))
        defer { model.presentationDidDetach() }
        let suite = "Nola.SingleClick." + UUID().uuidString
        let settings = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { UserDefaults.standard.removePersistentDomain(forName: suite) }
        settings.set(260, forKey: "nola.mac.sidebar.width")
        for scheme in [ColorScheme.light, .dark] {
            let workspace = MacChatWorkspaceView(canonicalRepository: repo, localAgentRuntime: runtime,
                remoteHost: MacRemoteHostService.shared, inspectorDependencies: deps, model: model)
                .defaultAppStorage(settings)
            try await renderHostedView(workspace, label: "NewChatSingleClick", colorScheme: scheme) { view in
                for (dx, dy) in [(0, 0), (-11, 0), (11, 0), (0, -11), (0, 11)] {
                    let previous = model.selectedConversationID
                    let count = try port.listConversations().count
                    try await self.click(x: 237 + CGFloat(dx), y: 16 + CGFloat(dy), in: view)
                    let selected = try XCTUnwrap(model.selectedConversationID)
                    XCTAssertNotEqual(selected, previous, "Single click at offset \(dx), \(dy)")
                    XCTAssertEqual(try port.listConversations().count, count + 1)
                    XCTAssertNotNil(try port.loadConversation(selected))
                }
                let owner = try XCTUnwrap(model.selectedConversationID)
                let first = root.appendingPathComponent("first", isDirectory: true)
                let second = root.appendingPathComponent("second", isDirectory: true)
                for folder in [first, second] {
                    try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
                    model.syncConversationWorkspaceRoot(folder.path, conversationID: owner, persistToCore: true)
                }
                try await model.waitForModelConfigurationCommit(conversationID: owner)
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
                try await enter("/stop later")
                XCTAssertEqual(model.draft, "/stop later")
                try await enter("/help")
                // A fresh edit must win even if it arrives before the RPC receipt.
                editor.insertText("下一条草稿", replacementRange: NSRange(location: 0, length: editor.string.utf16.count))
                try await Task.sleep(for: .milliseconds(360))
                XCTAssertEqual(model.draft, "下一条草稿")
                try await enter("/help")
                for _ in 0..<60 {
                    if model.draft.isEmpty { break }
                    try await Task.sleep(for: .milliseconds(50))
                }
                XCTAssertTrue(model.draft.isEmpty)
                try await Task.sleep(for: .milliseconds(200))
            }
        }
    }

    @MainActor
    func testConversationManagementEditResendContextAndInspectorTabsUI() async throws {
        let root = try makeTempDirectory("conversations-inspector")
        let dbURL = root.appendingPathComponent("conversations.db")
        let port = try MacApplicationPort(databaseURL: dbURL)
        let repo = MacCanonicalConversationRepository(store: port)
        let now = Date()

        // 5a. Seed 5 distinct persisted conversations with messages
        let specs: [(id: String, title: String, userMsg: String, assistantMsg: String, offsetSec: TimeInterval)] = [
            ("conv-01", "Quarterly Roadmap", "Draft Q4 roadmap milestones for Nola.", "Q4 milestones: SwiftUI polish, Rust core stability.", -500),
            ("conv-02", "SQLite Schema Audit", "Verify user_version = 2 WAL checkpoints.", "WAL checkpoints and FTS5 indices verified.", -400),
            ("conv-03", "MLX Quantization Notes", "Compare Qwen3.5 4B 4-bit memory footprint.", "Peak unified memory is ~7 GB at 64K context.", -300),
            ("conv-04", "MCP OAuth Flow", "Trace PKCE token exchange for HTTP MCP servers.", "PKCE S256 verifier validated cleanly.", -200),
            ("conv-05", "Release Checklist", "Confirm macOS notarization and export_public.py.", "All public export checks passed.", -100),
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
        wm.togglePinned(conv1)
        wm.togglePinned(conv3)
        XCTAssertTrue(wm.conversations[0].isPinned && wm.conversations[1].isPinned)
        XCTAssertEqual(Set(wm.conversations.prefix(2).map(\.id)), Set(["conv-01", "conv-03"]))

        // Unpin conv-01 -> only conv-03 stays pinned at index 0
        let pinnedConv1 = try XCTUnwrap(wm.conversations.first(where: { $0.id == "conv-01" }))
        wm.togglePinned(pinnedConv1)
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
            try await renderHostedView(Canvas(workspace: wm), label: "MacConversationCanvas", colorScheme: scheme)
        }

        // 5f. Delete a conversation & verify removed from memory + SQLite
        let convToDelete = try XCTUnwrap(wm.conversations.first(where: { $0.id == "conv-01" }))
        wm.deleteConversation(convToDelete)
        let delDeadline = ContinuousClock.now + .seconds(5)
        while wm.conversations.contains(where: { $0.id == "conv-01" }) && ContinuousClock.now < delDeadline {
            try await Task.sleep(for: .milliseconds(40))
        }
        XCTAssertEqual(wm.conversations.count, 4)
        XCTAssertFalse(try port.listConversations().contains(where: { $0.id == "conv-01" }))

        // 5g. Edit-and-Resend preparation & readback (survives cold reopen)
        let nowMs = Int64(Date().timeIntervalSince1970 * 1_000)
        let opID = "edit-resend-\(UUID().uuidString.lowercased())"
        let branchConvID = "conv-branch-\(UUID().uuidString.lowercased())"
        do {
            let prepared = try port.prepareEditedResend(
                ApplePrepareEditedResend(
                    operation_id: opID,
                    source_conversation_id: "conv-05",
                    source_message_id: "msg-orig-1",
                    expected_source_revision: 1,
                    expected_source_message_revision: 1,
                    edited_text: "Confirm macOS notarization, export_public.py, and SHA-256 checksums.",
                    target_conversation_id: branchConvID,
                    title: "Release Checklist (Edited Branch)",
                    created_at_ms: nowMs
                )
            )
            XCTAssertEqual(prepared.run_id, opID)
            XCTAssertEqual(prepared.input.target_conversation_id, branchConvID)
            XCTAssertFalse(prepared.user_message_id.isEmpty)
            XCTAssertFalse(prepared.assistant_message_id.isEmpty)

            let reopenedPort = try MacApplicationPort(databaseURL: dbURL)
            let loadedPrepared = try XCTUnwrap(try reopenedPort.loadPreparedEditedResend(branchConvID))
            XCTAssertEqual(loadedPrepared.run_id, opID)
            XCTAssertEqual(loadedPrepared.input.edited_text, "Confirm macOS notarization, export_public.py, and SHA-256 checksums.")
        } catch {
            XCTFail("STEP 5g prepareEditedResend failed: \(error)")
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
            MacSettingsView(snapshotHostState: .notConfigured, initialCategory: "connections", managedServer: server)
        }.defaultAppStorage(defaults)
        try await renderHostedView(firstRun, label: "MacFirstRun.before", size: NSSize(width: 800, height: 780))
        try await renderHostedView(firstRun, label: "MacFirstRun.after", size: NSSize(width: 800, height: 780)) { view in
            try await self.click(x: 300, y: 405, in: view)
            try await self.click(x: 300, y: 627, in: view)
            try await Task.sleep(for: .milliseconds(350))
            XCTAssertTrue(defaults.bool(forKey: "nola.mac.onboarding.completed.v2"))
        }
        try await renderHostedView(firstRun, label: "MacLocalSharing.before", size: NSSize(width: 940, height: 920))
        try await renderHostedView(firstRun, label: "MacLocalSharing.ready", size: NSSize(width: 940, height: 920)) { view in
            try await self.click(x: 560, y: 132, in: view)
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
            XCTAssertEqual(health.version, "2.0.0")
            XCTAssertEqual(health.service, "nola-v2")
            XCTAssertEqual(health.mode, "web")
            XCTAssertEqual(health.host.id, info.hostID)
            XCTAssertEqual(health.host.permissionProtocolVersion, 1)
            // Capture the settled sharing panel, after the startup indicator fades.
            try await Task.sleep(for: .milliseconds(500))
        }
        try await renderHostedView(firstRun, label: "MacLocalSharing.off", size: NSSize(width: 940, height: 920)) { view in
            try await self.click(x: 560, y: 132, in: view)
            XCTAssertFalse(defaults.bool(forKey: MacManagedNolaServer.enabledKey))
            XCTAssertEqual(server.state, .stopped)
            try await Task.sleep(for: .milliseconds(500))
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

    func testNewConnectionDiscoversCatalogAndRetriesWithoutDuplicating() async throws {
        let environment = ProcessInfo.processInfo.environment
        guard let portText = environment["NOLA_CATALOG_E2E_PORT"] ?? environment["NOLA_SCROLL_PORT"],
              let port = UInt16(portText), port > 0 else {
            throw XCTSkip("Run with a local model server on NOLA_CATALOG_E2E_PORT")
        }
        let endpoint = "http://127.0.0.1:\(port)/v1"
        let failedEndpoint = "http://127.0.0.1:0/v1"
        let root = try makeTempDirectory("model-discovery")
        let storage = try MacApplicationPort(databaseURL: root.appendingPathComponent("catalog.db"))
        let service = MacModelConnectionService(application: storage)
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
                label: "ModelConnectionSetup", colorScheme: appearance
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
                let field = try XCTUnwrap(endpointField(in: content))
                let frame = field.convert(field.bounds, to: content)
                try await self.click(x: frame.midX, y: content.isFlipped ? frame.midY : content.bounds.height - frame.midY, in: content)
                let editor = try XCTUnwrap(field.currentEditor() as? NSTextView)
                editor.selectAll(nil)
                editor.insertText(url, replacementRange: editor.selectedRange())
                XCTAssertTrue(sheet.makeFirstResponder(nil))
                try await Task.sleep(for: .milliseconds(100))
                guard field.stringValue == url else {
                    return XCTFail("Could not edit the local provider endpoint")
                }
                try await self.click(x: content.bounds.width - 60, y: content.bounds.height - 30, in: content)
                let deadline = ContinuousClock.now + .seconds(8)
                var result: MacModelConnectionSnapshot?
                repeat {
                    try await Task.sleep(for: .milliseconds(100))
                    result = try service.connections().first { $0.document.connection.base_url == url }
                    if index == 0 && result?.document.catalog?.models.isEmpty == false { break }
                    if index == 1 && result != nil && parent.attachedSheet == nil { break }
                } while ContinuousClock.now < deadline
                let created = try XCTUnwrap(result)
                XCTAssertEqual(try service.connections().count, index + 1)
                if index == 0 {
                    XCTAssertFalse(try XCTUnwrap(created.document.catalog).models.isEmpty)
                } else {
                    XCTAssertNil(created.document.catalog)
                }
                try await Task.sleep(for: .milliseconds(300))
            }
        }
        let failed = try XCTUnwrap(service.connections().first { $0.document.connection.base_url == failedEndpoint })
        let updated = try service.update(failed, name: "Local retry", endpoint: endpoint, wireProtocol: "responses")
        XCTAssertEqual(updated.revision, failed.revision + 1)
        let loaded = try await service.discover(updated)
        XCTAssertEqual(loaded.id, failed.id)
        let first = try XCTUnwrap(loaded.document.catalog?.models.first)
        try service.enable(loaded, modelIDs: [first.id])
        XCTAssertEqual(try service.enabledModels(connectionID: loaded.id), [first.id])
        let enabled = try XCTUnwrap(service.connections().first { $0.id == loaded.id })
        let moved = try service.update(enabled, name: "Moved", endpoint: failedEndpoint, wireProtocol: "responses")
        XCTAssertEqual(moved.revision, enabled.revision + 1)
        XCTAssertNil(moved.document.catalog)
        XCTAssertTrue(try service.enabledModels(connectionID: moved.id).isEmpty)
        XCTAssertEqual(try service.connections().first(where: { $0.id == moved.id })?.revision, moved.revision)
        XCTAssertThrowsError(try service.enable(enabled, modelIDs: [first.id]))
        XCTAssertEqual(try service.connections().count, 2)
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
        MacAssistantPreferences.setMemoryEnabled(true, in: sourcePort)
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
            authorizationResolver: { _ in true },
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
        XCTAssertEqual(MacAssistantPreferences.memoryEnabled(in: verifyPort), true)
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
        for category in ["general", "providers", "agent", "connections", "data", "diagnostics"] {
            try await renderHostedView(
                MacSettingsView(snapshotHostState: .notConfigured, initialCategory: category),
                label: "MacSettingsView.\(category)",
                size: NSSize(width: 860, height: 640),
                colorScheme: category == "general" ? .light : .dark
            )
        }

        try await renderHostedView(
            MacSettingsView(snapshotHostState: .notConfigured, initialCategory: "connections"),
            label: "MacSettingsView.connections",
            size: NSSize(width: 860, height: 640),
            colorScheme: .light
        )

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

    // MARK: - 11. Permission Grant Upsert / Decode / Revoke Lifecycle (C ABI Envelope Regression)

    func testPermissionGrantUpsertDecodeAndRevokeLifecycle() throws {
        let root = try makeTempDirectory("permission-grant-e2e")
        let dbURL = root.appendingPathComponent("permission-grant.db")
        let port = try MacApplicationPort(databaseURL: dbURL)
        let nowMs = Int64(Date().timeIntervalSince1970 * 1_000)
        let conversationID = "conv-perm-\(UUID().uuidString.lowercased())"
        let grantID = "grant-\(UUID().uuidString.lowercased())"

        // Upsert must decode Rust Core's {"grant": ...} envelope cleanly without NSCocoaErrorDomain 4865.
        let created = try port.upsertPermissionGrant(
            MacCanonicalPermissionGrantInput(
                id: grantID,
                target: .conversation(id: conversationID),
                capabilityPattern: "shell.exec",
                resourcePattern: "/tmp/*",
                decision: .allow,
                createdAtMs: nowMs,
                updatedAtMs: nowMs
            )
        )
        XCTAssertEqual(created.id, grantID)
        XCTAssertEqual(created.target, .conversation(id: conversationID))
        XCTAssertEqual(created.capabilityPattern, "shell.exec")
        XCTAssertEqual(created.resourcePattern, "/tmp/*")
        XCTAssertEqual(created.decision, .allow)
        XCTAssertNil(created.revokedAtMs)

        let effective = try port.effectivePermissionRules(
            conversationID: conversationID,
            hostID: nil
        )
        XCTAssertTrue(
            effective.rules.contains(where: { $0.capabilityPattern == "shell.exec" && $0.resourcePattern == "/tmp/*" && $0.decision == "allow" }),
            "Upserted conversation grant must appear in effectivePermissionRules"
        )

        let revoked = try port.revokePermissionGrant(grantID, revokedAtMs: nowMs + 1_000)
        XCTAssertTrue(revoked, "revokePermissionGrant must return true for existing grant")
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
        let added = try await service.localHostWorkspaceSettings(info, change: .sharedDirectories([shared]))
        XCTAssertEqual(added.defaultWorkspaceDir, original.defaultWorkspaceDir)
        XCTAssertEqual(added.sharedRootDirs, [shared])
        let changed = try await service.localHostWorkspaceSettings(info, change: .defaultDirectory(project))
        XCTAssertEqual(changed.defaultWorkspaceDir, project)
        XCTAssertEqual(changed.sharedRootDirs, [shared])
        do {
            _ = try await service.localHostWorkspaceSettings(info, change: .sharedDirectories([shared + "/missing"]))
            XCTFail("Missing folder accepted")
        } catch MacRemoteHostError.http { }
        let different = MacManagedNolaServerInfo(
            origin: info.origin, clientAPI: info.clientAPI, hostID: info.hostID + "-changed",
            accessToken: info.accessToken, credentialsURL: info.credentialsURL
        )
        do {
            _ = try await service.localHostWorkspaceSettings(different, change: .sharedDirectories([]))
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
        let empty = try await service.localHostWorkspaceSettings(info, change: .sharedDirectories([]))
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
                    label: label, size: NSSize(width: 608, height: 630), colorScheme: scheme
                )
            }
        }
        await session.refresh()
        XCTAssertTrue(session.nodes?.nodes.isEmpty == true && session.runs?.isEmpty == true)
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
        await session.cancel(queued.run)
        XCTAssertEqual(session.runs?.first?.run.phase, "CANCELLED")
        XCTAssertEqual(session.runs?.first?.currentJobs.first?.status, "cancelled")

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
        let configs = MacRemoteHostConfigurationStore(applicationPort: port, userDefaults: defaults, usesEphemeralCredentials: true)
        let config = MacRemoteHostConfiguration(baseURL: info.origin, token: info.accessToken, expectedHostID: info.hostID)
        try configs.upsertHost(config, displayName: "Source", makeActive: true)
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
        XCTAssertEqual(try port.remoteSubmissionRequest(identity: intent.identity, digest: digest), frozen)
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
        try configs.upsertHost(.init(baseURL: second.origin, token: second.accessToken, expectedHostID: second.hostID),
            displayName: "Second", makeActive: true)
        XCTAssertEqual(configs.load()?.expectedHostID, second.hostID)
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
        XCTAssertFalse(securityPolicy.usingLocalFallback)
        XCTAssertEqual(securityPolicy.domainDecisions.count, AppleToolCapabilityDomain.allCases.count)
        XCTAssertTrue(AppleUnifiedPermissionProfile.allCases.contains(securityPolicy.defaultPermissionProfile))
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

        // 5. Real Core orchestration_list -> MacWorkspaceReviewView.MacOrchestrationListPayload
        let orchestrationReq = try JSONSerialization.data(withJSONObject: ["type": "orchestration_list"])
        let orchestrationData = try port.executeRawCommand(orchestrationReq)
        let orchestrationObj = try XCTUnwrap(JSONSerialization.jsonObject(with: orchestrationData) as? [String: Any])
        XCTAssertEqual(orchestrationObj["ok"] as? Bool, true)
        let orchestrationPayload = try JSONDecoder().decode(
            MacWorkspaceReviewView.MacOrchestrationListPayload.self,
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
            authorizationResolver: { _ in true },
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
}
