// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Live iOS Simulator XCUITest driving unsupported-DB diagnostics and real LAN model chat + all 4 root tabs with PNG evidence.

import SQLite3
import UIKit
import XCTest

final class IOSRealModelE2ETests: XCTestCase {
    private struct RealLLMConfig {
        let endpoint: String
        let model: String
        let apiKey: String
        let wire: String
        let verifySearchAccess: Bool
        let sampleSourceURL: String?
        let syntheticHealthAverage: Int?
    }

    private func loadRealLLMConfig() throws -> RealLLMConfig {
        let env = ProcessInfo.processInfo.environment
        let fixtureURL = URL(fileURLWithPath: "/tmp/nola-real-llm-e2e.json")
        let fixture = (try? Data(contentsOf: fixtureURL))
            .flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: String] }

        let envKey = env["NOLA_REAL_LLM_API_KEY"] ?? env["NOLA_PRIMARY_API_KEY"]
        let apiKey = (envKey?.isEmpty == false ? envKey : nil) ?? fixture?["apiKey"] ?? ""
        let endpoint = (env["NOLA_REAL_LLM_ENDPOINT"].flatMap { $0.isEmpty ? nil : $0 })
            ?? fixture?["endpoint"]
            ?? "http://192.168.31.18:8081/v1"
        let loopback = URL(string: endpoint)?.host == "127.0.0.1"
        guard !apiKey.isEmpty || loopback else {
            throw XCTSkip("Configure a real model credential or an authenticated loopback relay")
        }
        let model = (env["NOLA_REAL_LLM_MODEL"].flatMap { $0.isEmpty ? nil : $0 })
            ?? fixture?["model"]
            ?? "qwen3.8-flash-next-iq3_s"
        let syntheticHealthAverage = (env["NOLA_REAL_LLM_SYNTHETIC_HEALTH_AVERAGE"] ?? fixture?["syntheticHealthAverage"]).flatMap(Int.init)
        if syntheticHealthAverage != nil {
            #if targetEnvironment(simulator)
            guard env["SIMULATOR_DEVICE_NAME"]?.hasPrefix("Nola-Synthetic-Health-") == true else {
                throw XCTSkip("Synthetic Health E2E requires a dedicated Nola-Synthetic-Health- simulator")
            }
            #else
            throw XCTSkip("Synthetic Health E2E only runs in a disposable simulator")
            #endif
        }
        return RealLLMConfig(endpoint: endpoint, model: model, apiKey: apiKey,
            wire: env["NOLA_REAL_LLM_PROTOCOL"] ?? fixture?["protocol"] ?? "chat_completions",
            verifySearchAccess: syntheticHealthAverage != nil || env["NOLA_REAL_LLM_VERIFY_ACCESS"] == "1" || fixture?["verifyAccess"] == "1",
            sampleSourceURL: env["NOLA_REAL_LLM_SAMPLE_SOURCE"] ?? fixture?["sampleSource"],
            syntheticHealthAverage: syntheticHealthAverage)
    }

    private func evidenceDirectory() -> URL {
        let base = ProcessInfo.processInfo.environment["NOLA_E2E_EVIDENCE_DIR"]
            .flatMap { $0.isEmpty ? nil : $0 }
            ?? "/tmp/nola-real-e2e-evidence"
        let dir = URL(fileURLWithPath: base, isDirectory: true).appendingPathComponent("ios", isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }

    private func saveEvidenceScreenshot(_ filename: String) {
        let screenshot = XCUIScreen.main.screenshot()
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = filename
        attachment.lifetime = .keepAlways
        add(attachment)
        let target = evidenceDirectory().appendingPathComponent(filename)
        try? screenshot.pngRepresentation.write(to: target, options: .atomic)
    }

    @MainActor
    func testOpenFiveThousandMessages() throws {
        #if targetEnvironment(simulator)
        continueAfterFailure = false
        let app = XCUIApplication()
        let runID = "ios-long-history-\(UUID().uuidString)"
        let root = URL(fileURLWithPath: "/tmp").appendingPathComponent(runID)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer {
            app.terminate()
            try? FileManager.default.removeItem(at: root)
        }
        let database = root.appendingPathComponent("history.db")
        app.launchArguments = ["-ui-testing", "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN"]
        app.launchEnvironment["NOLA_UI_TEST_RUN_ID"] = runID
        app.launchEnvironment["NOLA_REAL_IOS_UI_DATABASE_PATH"] = database.path
        app.launch()
        tapRootTab("chat", in: app)
        XCTAssertTrue(app.buttons["chat.conversations.new"].waitForExistence(timeout: 12))
        app.terminate()

        // Let the actual client initialize its v2 database before seeding the isolated log.
        let id = UUID().uuidString.lowercased()
        var db: OpaquePointer?
        XCTAssertEqual(sqlite3_open_v2(database.path, &db, SQLITE_OPEN_READWRITE, nil), SQLITE_OK)
        let sql = """
            BEGIN IMMEDIATE;
            INSERT INTO sessions(id,title,workspace_root,created_at_ms,updated_at_ms)
                VALUES ('\(id)','长会话测试 · 5000 条消息','',1700000000000,1700000005000);
            WITH RECURSIVE positions(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM positions WHERE n<5000)
            INSERT INTO events(scope,seq,kind,payload_json,created_at_ms)
            SELECT '\(id)',n,CASE WHEN n%2=1 THEN 'user_message' ELSE 'assistant_message' END,
                CASE WHEN n%2=1 THEN json_object('id','user-'||n,'content','请总结文档第 '||n||' 节。'||hex(zeroblob(2048)),
                    'display_text','请总结文档第 '||n||' 节。')
                ELSE json_object('id','reply-'||n,'content','第 '||n||' 条回复'||char(10)||char(10)||
                    '**项目进度**'||char(10)||'- 已完成资料整理'||char(10)||'- 下一步核对文档与数据',
                    'reasoning','整理文档中的关键信息。') END,1700000000000+n FROM positions;
            INSERT INTO event_watermarks VALUES ('\(id)',1,5000);
            COMMIT;
            """
        let result = sqlite3_exec(db, sql, nil, nil, nil)
        let detail = String(cString: sqlite3_errmsg(db))
        sqlite3_close(db)
        XCTAssertEqual(result, SQLITE_OK, detail)

        app.launch()
        tapRootTab("chat", in: app)
        for pass in 1...2 {
            let row = app.buttons["chat.conversation.\(id)"]
            XCTAssertTrue(row.waitForExistence(timeout: 12))
            saveEvidenceScreenshot("history-\(pass)-directory.png")
            let started = ProcessInfo.processInfo.systemUptime
            row.tap()
            let answer = app.otherElements["chat.assistant.bubble"].firstMatch
            XCTAssertTrue(answer.exists || answer.waitForExistence(timeout: 15))
            print("5000 rows, pass \(pass), tap through accessibility detection: \(ProcessInfo.processInfo.systemUptime - started)s")
            XCTAssertTrue(app.descendants(matching: .any)
                .matching(NSPredicate(format: "label CONTAINS %@", "4999")).firstMatch.isHittable)
            // The preceding question alone can be visible while the last reply is offscreen.
            let latest = app.descendants(matching: .any)
                .matching(NSPredicate(format: "label CONTAINS %@", "第 5000 条回复")).firstMatch
            let visible = latest.wait(for: \.isHittable, toEqual: true, timeout: 3)
            saveEvidenceScreenshot("history-\(pass)-opened.png")
            XCTAssertTrue(visible, "Latest answer should appear without a swipe")
            if pass == 2 {
                let earlier = app.buttons["chat.history.loadEarlier"]
                let viewport = app.scrollViews["chat.timeline.viewport"]
                func scrollToEarlier() {
                    let start = viewport.coordinate(withNormalizedOffset: CGVector(dx: 0.28, dy: 0.14))
                    let end = viewport.coordinate(withNormalizedOffset: CGVector(dx: 0.28, dy: 0.91))
                    for _ in 0..<40 {
                        if earlier.exists && earlier.isHittable { break }
                        start.press(forDuration: 0.05, thenDragTo: end, withVelocity: XCUIGestureVelocity(rawValue: 2400), thenHoldForDuration: 0)
                    }
                }
                scrollToEarlier()
                let found = earlier.waitForExistence(timeout: 4)
                saveEvidenceScreenshot("history-before-paging.png")
                XCTAssertTrue(found && earlier.isHittable)
                earlier.tap()
                let anchor = app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", "4921")).firstMatch
                let anchored = anchor.wait(for: \.isHittable, toEqual: true, timeout: 5)
                saveEvidenceScreenshot("history-anchor.png")
                XCTAssertTrue(anchored)
                scrollToEarlier()
                XCTAssertTrue(app.descendants(matching: .any)
                    .matching(NSPredicate(format: "label CONTAINS %@", "4841")).firstMatch.waitForExistence(timeout: 5))
                saveEvidenceScreenshot("history-after-paging.png")
            }
            app.buttons["chat.navigation.back"].tap()
        }
        #else
        throw XCTSkip("Requires an isolated simulator database")
        #endif
    }

    // MARK: - Test 1: Unsupported / legacy store shows diagnostics without destroying data

    func testUnsupportedStoreShowsDiagnostics() throws {
        #if targetEnvironment(simulator)
        continueAfterFailure = false
        let root = URL(fileURLWithPath: "/tmp/nola-ios-startup-ui-" + UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        let database = root.appendingPathComponent("fixture.db")

        var connection: OpaquePointer?
        XCTAssertEqual(sqlite3_open(database.path, &connection), SQLITE_OK)
        XCTAssertEqual(
            sqlite3_exec(connection, "CREATE TABLE preserved (value TEXT); INSERT INTO preserved VALUES ('original'); PRAGMA user_version=1;", nil, nil, nil),
            SQLITE_OK
        )
        sqlite3_close(connection)

        let app = XCUIApplication()
        defer {
            app.terminate()
            try? FileManager.default.removeItem(at: root)
        }
        app.launchArguments = ["-ui-testing", "-AppleLanguages", "(en)", "-nola.appearance", "dark"]
        app.launchEnvironment["NOLA_UI_TEST_RUN_ID"] = root.lastPathComponent
        app.launchEnvironment["NOLA_REAL_IOS_UI_DATABASE_PATH"] = database.path
        app.launch()

        let retry = app.buttons["startup.retry"]
        XCTAssertTrue(retry.waitForExistence(timeout: 12), "Startup recovery screen must appear for unsupported DB")
        let diagnostic = app.staticTexts["startup.diagnostic"]
        if !diagnostic.exists, app.buttons["Technical details"].exists {
            app.buttons["Technical details"].tap()
        }
        XCTAssertTrue(diagnostic.waitForExistence(timeout: 5), "Technical details must reveal startup diagnostic")
        saveEvidenceScreenshot("ios-00-unsupported-db.png")

        retry.tap()
        XCTAssertTrue(retry.waitForExistence(timeout: 5))

        // Confirm original SQLite data was preserved untouched.
        var roConn: OpaquePointer?
        XCTAssertEqual(sqlite3_open_v2(database.path, &roConn, SQLITE_OPEN_READONLY, nil), SQLITE_OK)
        defer { sqlite3_close(roConn) }
        var statement: OpaquePointer?
        XCTAssertEqual(sqlite3_prepare_v2(roConn, "SELECT value FROM preserved", -1, &statement, nil), SQLITE_OK)
        defer { sqlite3_finalize(statement) }
        XCTAssertEqual(sqlite3_step(statement), SQLITE_ROW)
        XCTAssertEqual(sqlite3_column_text(statement, 0).map { String(cString: $0) }, "original")
        #else
        throw XCTSkip("Requires a disposable simulator database")
        #endif
    }

    #if targetEnvironment(simulator)
    @MainActor
    private func launchDirectoryHost(chinese: Bool = true) throws -> XCUIApplication {
        let env = ProcessInfo.processInfo.environment
        guard let port = env["NOLA_UI_TEST_HOST_PORT"].flatMap(UInt16.init),
              let token = env["NOLA_UI_TEST_HOST_TOKEN"],
              let identity = env["NOLA_UI_TEST_HOST_ID"] else {
            throw XCTSkip("Requires an isolated live Host")
        }
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-ui-testing", "-ui-testing-real-chat-host", "-AppleLanguages",
                               chinese ? "(zh-Hans)" : "(en)", "-AppleLocale", chinese ? "zh_CN" : "en_US"]
        if let appearance = env["NOLA_IOS_VISUAL_APPEARANCE"], ["light", "dark"].contains(appearance) {
            app.launchArguments += ["-nola.appearance", appearance]
        }
        app.launchEnvironment["NOLA_UI_TEST_RUN_ID"] = UUID().uuidString
        app.launchEnvironment["NOLA_REAL_WEB_AGENT_HOST_URL"] = "http://127.0.0.1:\(port)"
        app.launchEnvironment["NOLA_REAL_WEB_AGENT_HOST_TOKEN"] = token
        app.launchEnvironment["NOLA_REAL_WEB_AGENT_HOST_ID"] = identity
        app.launch()
        tapRootTab("chat", in: app)
        return app
    }
    #endif

    @MainActor
    func testLiveHostWelcomeSuggestionsFillDraft() throws {
        #if targetEnvironment(simulator)
        let app = try launchDirectoryHost()
        defer { app.terminate() }
        let create = app.buttons["chat.conversations.new"]
        XCTAssertTrue(create.waitForExistence(timeout: 12))
        create.tap()
        let welcome = app.staticTexts["我们从哪里开始？"]
        XCTAssertTrue(welcome.waitForExistence(timeout: 10))
        let plan = app.buttons.matching(NSPredicate(format: "label CONTAINS %@", "规划并执行")).firstMatch
        XCTAssertTrue(plan.waitForExistence(timeout: 15))
        XCTAssertTrue(plan.isHittable)
        XCTAssertGreaterThanOrEqual(plan.frame.height, 44)
        saveEvidenceScreenshot("ios-welcome.png")
        plan.tap()
        let input = app.textViews["chat.composer.input"]
        XCTAssertTrue(input.waitForExistence(timeout: 5))
        XCTAssertTrue((input.value as? String)?.contains("规划今天") == true)
        #endif
    }

    @MainActor
    func testLiveConversationDirectoryAndFilters() throws {
        #if targetEnvironment(simulator)
        let app = try launchDirectoryHost()
        defer { app.terminate() }
        let create = app.buttons["chat.conversations.new"]
        let rows = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'chat.conversation.'"))
        for (index, title) in ["规划并执行", "梳理近期动态", "处理文档内容"].enumerated() {
            XCTAssertTrue(create.waitForExistence(timeout: 10))
            create.tap()
            let suggestion = app.buttons.matching(NSPredicate(format: "label CONTAINS %@", title)).firstMatch
            XCTAssertTrue(suggestion.waitForExistence(timeout: 15))
            suggestion.tap()
            if index < 2 {
                app.buttons["chat.composer.send"].tap()
                XCTAssertTrue(app.otherElements["chat.assistant.bubble"].firstMatch.waitForExistence(timeout: 20))
            }
            app.buttons["chat.navigation.back"].tap()
            XCTAssertTrue(rows.element(boundBy: index).waitForExistence(timeout: 10))
        }
        let filter = app.buttons["chat.conversations.filter"]
        XCTAssertTrue(filter.waitForExistence(timeout: 5))
        XCTAssertTrue(rows.matching(NSPredicate(format: "label CONTAINS %@", "草稿")).firstMatch.waitForExistence(timeout: 8))
        rows.element(boundBy: 2).press(forDuration: 1)
        let pin = app.buttons["置顶"]
        XCTAssertTrue(pin.waitForExistence(timeout: 5))
        pin.tap()
        XCTAssertTrue(app.staticTexts["最近对话"].waitForExistence(timeout: 5))
        saveEvidenceScreenshot("ios-directory.png")
        filter.tap()
        app.buttons.matching(NSPredicate(format: "label CONTAINS %@", "等待你回应")).firstMatch.tap()
        let reset = app.buttons["chat.conversations.filter.clear"]
        XCTAssertTrue(reset.waitForExistence(timeout: 5))
        reset.tap()
        XCTAssertTrue(rows.element(boundBy: 2).waitForExistence(timeout: 5))
        #endif
    }

    @MainActor
    func testCompactNavigationAndLibrary() throws {
        #if targetEnvironment(simulator)
        continueAfterFailure = false
        let app = XCUIApplication()
        defer { app.terminate() }
        app.launchArguments = ["-ui-testing", "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN"]
        app.launchEnvironment["NOLA_UI_TEST_RUN_ID"] = UUID().uuidString
        app.launch()
        for (tab, entry) in [("chat", "chat.conversations.new"), ("activity", "activity.plans"),
                             ("information", "information.knowledge"), ("settings", "settings.category.general")] {
            tapRootTab(tab, in: app)
            XCTAssertTrue(app.buttons[entry].waitForExistence(timeout: 10))
            if tab == "information" {
                for key in ["knowledge", "memory", "sources"] {
                    let row = app.buttons["information." + key]
                    XCTAssertTrue(row.isHittable)
                    XCTAssertGreaterThanOrEqual(row.frame.height, 44)
                }
                XCTAssertFalse(app.buttons["information.hero.attention"].exists)
            }
            saveEvidenceScreenshot("page-" + tab + ".png")
        }
        for (key, page) in [("settings.category.agents", "experts"), ("settings.category.agent", "skills"),
                            ("settings.models", "models")] {
            let row = app.buttons[key]
            XCTAssertTrue(row.waitForExistence(timeout: 6))
            row.tap()
            let back = app.navigationBars.buttons.firstMatch
            XCTAssertTrue(back.waitForExistence(timeout: 6))
            saveEvidenceScreenshot("page-" + page + ".png")
            back.tap()
        }
        #endif
    }

    func testKoreanContactsAccessDetails() throws {
        #if targetEnvironment(simulator)
        continueAfterFailure = false
        let app = XCUIApplication()
        defer { app.terminate() }
        app.launchArguments = ["-ui-testing", "-AppleLanguages", "(ko)", "-AppleLocale", "ko_KR"]
        app.launchEnvironment["NOLA_UI_TEST_RUN_ID"] = "ios-contact-access-\(UUID().uuidString)"
        app.launch()
        tapRootTab("information", in: app)
        app.buttons["information.sources"].tap()
        let contacts = app.buttons["data.center.source.contacts"]
        XCTAssertTrue(contacts.waitForExistence(timeout: 8))
        contacts.tap()
        XCTAssertTrue(app.descendants(matching: .any)["data.source.detail.contacts"].firstMatch.waitForExistence(timeout: 5))
        saveEvidenceScreenshot("ios-contact-access-ko.png")
        if app.staticTexts["접근 권한 필요"].exists {
            XCTAssertTrue(app.buttons["접근 허용"].exists || app.buttons["설정 열기"].exists)
        }
        XCTAssertFalse(app.buttons["Allow access"].exists)
        XCTAssertFalse(app.staticTexts["Not requested"].exists)
        #endif
    }

    private func openManualHostForm(in app: XCUIApplication) {
        let manual = app.buttons["model.web_host.manual"].firstMatch
        XCTAssertTrue(manual.waitForExistence(timeout: 8))
        let address = app.textFields["model.web_host.url_field"].firstMatch
        XCTAssertFalse(address.exists)
        for _ in 0..<3 where !manual.isHittable { app.swipeUp() }
        manual.tap()
        XCTAssertTrue(address.waitForExistence(timeout: 5))
        XCTAssertTrue(app.secureTextFields["model.web_host.token_field"].firstMatch.waitForExistence(timeout: 5))
    }

    func testHostValidationStaysAboveKeyboard() throws {
        #if targetEnvironment(simulator)
        continueAfterFailure = false
        let app = XCUIApplication()
        defer { app.terminate() }
        app.launchArguments = ["-ui-testing", "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN"]
        app.launchEnvironment["NOLA_UI_TEST_RUN_ID"] = "ios-host-validation-\(UUID().uuidString)"
        app.launch()
        tapRootTab("settings", in: app)
        app.buttons["settings.models"].tap()
        app.buttons["model.setup.source.2"].tap()
        try verifyManualHostEntry(in: app)
        #endif
    }

    private func verifyManualHostEntry(in app: XCUIApplication) throws {
        XCTAssertTrue(app.buttons["model.web_host.scan"].firstMatch.waitForExistence(timeout: 8))
        let add = app.buttons["model.host.add_host"].firstMatch
        if add.exists {
            // Existing pairings can survive a previous interrupted test. Add
            // the isolated host without editing or removing a saved address.
            add.tap()
            let field = app.textFields["model.web_host.url_field"].firstMatch
            XCTAssertTrue(field.waitForExistence(timeout: 5) && field.isHittable)
        } else {
            openManualHostForm(in: app)
        }
        let connect = app.buttons["model.web_host.connect"]
        for _ in 0..<3 where !connect.isHittable { app.swipeUp() }
        connect.tap()
        let error = app.descendants(matching: .any)["model.web_host.validation_error"].firstMatch
        XCTAssertTrue(error.waitForExistence(timeout: 5))
        XCTAssertTrue(error.label.contains("HTTP"))
        let keyboard = app.keyboards.firstMatch
        if keyboard.waitForExistence(timeout: 2) {
            XCTAssertLessThanOrEqual(error.frame.maxY, keyboard.frame.minY)
        }
        saveEvidenceScreenshot("ios-host-validation.png")
        let address = app.textFields["model.web_host.url_field"]
        address.tap()
        let testPort = ProcessInfo.processInfo.environment["NOLA_UI_TEST_HOST_PORT"].flatMap(UInt16.init)
        let endpoint = "http://127.0.0.1:\(testPort ?? 5001)"
        address.typeText(endpoint)
        XCTAssertTrue(error.waitForNonExistence(timeout: 3))
        XCTAssertEqual(address.value as? String, endpoint)
        app.buttons["model.setup.close"].tap()
        let keep = app.alerts.firstMatch.buttons["model.setup.keep_editing"].firstMatch
        XCTAssertTrue(keep.waitForExistence(timeout: 4))
        keep.tap()
        XCTAssertEqual(address.value as? String, endpoint)
        guard testPort != nil else { return }
        let token = try XCTUnwrap(ProcessInfo.processInfo.environment["NOLA_UI_TEST_HOST_TOKEN"])
        let tokenField = app.secureTextFields["model.web_host.token_field"].firstMatch
        for _ in 0..<3 where !tokenField.isHittable { app.swipeUp() }
        XCTAssertTrue(tokenField.isHittable)
        tokenField.tap()
        tokenField.typeText(token + "\n")
        // Adding the computer card above the form must leave confirmation
        // visible without requiring the user to scroll back to it.
        let verified = app.descendants(matching: .any)["model.web_host.verified"].firstMatch
        XCTAssertTrue(verified.waitForExistence(timeout: 20),
                      "The local Rust host must verify the entered address. \(error.exists ? error.label : "")")
        XCTAssertTrue(app.frame.contains(verified.frame))
        saveEvidenceScreenshot("ios-connected-test-host.png")
        let forget = app.buttons["model.web_host.forget_pairing"].firstMatch
        for _ in 0..<4 where !forget.isHittable { app.swipeUp() }
        XCTAssertTrue(forget.isHittable)
        forget.tap()
        let confirm = app.alerts.firstMatch.buttons["chat.host_pairing.forget.confirm.action"].firstMatch
        XCTAssertTrue(confirm.waitForExistence(timeout: 5))
        confirm.tap()
        XCTAssertTrue(verified.waitForNonExistence(timeout: 5))
        XCTAssertTrue(forget.waitForNonExistence(timeout: 5))
    }

    /// Requires a disposable simulator with a fresh QR from a running, isolated
    /// Nola host imported via "simctl addmedia". To check role rejection, import
    /// a real worker QR last and set NOLA_REAL_WORKER_QR=1. No invitation is
    /// passed on the command line or through the pasteboard.
    @MainActor
    func testMobilePairingFromPhotoAndReconnect() throws {
        #if targetEnvironment(simulator)
        let env = ProcessInfo.processInfo.environment
        guard env["NOLA_REAL_MOBILE_QR"] == "1",
              env["SIMULATOR_DEVICE_NAME"]?.hasPrefix("Nola QR Disposable") == true else {
            throw XCTSkip("Requires a disposable pairing simulator and a live Nola mobile invitation")
        }
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-ui-testing", "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN"]
        // A desktop pins this installation on first use. Reuse the same
        // isolated Core vault when repeating the test in another appearance.
        let installation = env["NOLA_REAL_MOBILE_RUN_UUID"].flatMap(UUID.init(uuidString:)) ?? UUID()
        app.launchEnvironment["NOLA_UI_TEST_RUN_ID"] = "ios-mobile-qr-" + installation.uuidString
        defer { app.terminate() }
        func openComputerSettings() {
            tapRootTab("settings", in: app)
            app.buttons["settings.models"].tap()
            app.buttons["model.setup.source.2"].tap()
        }
        let scan = app.buttons["model.web_host.scan"].firstMatch
        let photo = app.buttons["model.web_host.photo"].firstMatch
        let review = app.descendants(matching: .any)["model.web_host.scan_result"].firstMatch
        let address = app.textFields["model.web_host.url_field"].firstMatch
        let connect = app.buttons["model.web_host.connect"].firstMatch
        let verified = app.descendants(matching: .any)["model.web_host.verified"].firstMatch
        let transport = app.descendants(matching: .any)["model.host.transport_badge"].firstMatch
        let forget = app.buttons["model.web_host.forget_pairing"].firstMatch
        let withWorker = env["NOLA_REAL_WORKER_QR"] == "1"
        let withExpired = env["NOLA_REAL_EXPIRED_QR"] == "1"
        func checkPairingChoices() {
            XCTAssertTrue(scan.waitForExistence(timeout: 8) && scan.isHittable && photo.isHittable)
            let guide = app.staticTexts["model.web_host.first_steps"].firstMatch
            XCTAssertTrue(guide.waitForExistence(timeout: 6))
            XCTAssertTrue(guide.label.contains("控制本机") && guide.label.contains("二维码"))
            XCTAssertTrue(app.buttons["model.web_host.manual"].firstMatch.waitForExistence(timeout: 5))
            XCTAssertFalse(address.exists)
            XCTAssertFalse(connect.exists)
        }
        func verifyConnection() {
            let failure = app.descendants(matching: .any)["model.web_host.validation_error"].firstMatch
            connect.tap()
            let deadline = Date().addingTimeInterval(95)
            var swipes = 0
            while !failure.exists && !verified.exists && Date() < deadline {
                if !review.exists && !app.buttons["model.web_host.cancel_verification"].exists {
                    guard swipes < 3 else { break }
                    app.swipeUp()
                    swipes += 1
                }
                RunLoop.current.run(until: Date().addingTimeInterval(0.4))
            }
            if failure.exists { saveEvidenceScreenshot("ios-mobile-qr-verification-error.png") }
            XCTAssertFalse(failure.exists)
            XCTAssertTrue(verified.exists)
            XCTAssertFalse(address.exists)
            XCTAssertTrue(transport.waitForExistence(timeout: 8) && transport.label.contains("加密中继"))
        }
        func choosePhoto(index: Int, expectedError: String? = nil) {
            XCTAssertTrue(photo.waitForExistence(timeout: 8) && photo.isHittable)
            photo.tap()
            // PHPicker is a system view. Never save a screenshot of the picker.
            let tile = app.scrollViews.images.matching(identifier: "PXGGridLayout-Info").element(boundBy: index)
            // The system Photos picker may need a cold launch on a fresh simulator.
            XCTAssertTrue(tile.waitForExistence(timeout: 35))
            let frame = tile.frame
            XCTAssertTrue(frame.width > 0 && frame.height > 0)
            app.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: frame.midX, dy: frame.midY)).tap()
            if let expectedError {
                let error = app.descendants(matching: .any).matching(
                    NSPredicate(format: "identifier == %@ AND label CONTAINS %@", "model.web_host.scan_error", expectedError)
                ).firstMatch
                XCTAssertTrue(error.waitForExistence(timeout: 12))
                XCTAssertFalse(review.exists)
                checkPairingChoices()
                return
            }
            XCTAssertTrue(review.waitForExistence(timeout: 12))
            XCTAssertFalse(address.exists)
            XCTAssertTrue(connect.isHittable)
            let number = app.descendants(matching: .any)["model.web_host.invitation_id"].firstMatch
            XCTAssertTrue(number.waitForExistence(timeout: 4))
            if let expected = env["NOLA_REAL_MOBILE_SHORT_ID"], expected.count == 6 {
                XCTAssertTrue(number.label.contains(expected) || (number.value as? String)?.contains(expected) == true)
            }
        }

        app.launch()
        tapRootTab("chat", in: app)
        app.buttons["chat.conversations.new"].firstMatch.tap()
        let fromChat = app.buttons["chat.connectHost"].firstMatch
        XCTAssertTrue(fromChat.waitForExistence(timeout: 8) && fromChat.isHittable)
        fromChat.tap()
        checkPairingChoices()
        app.buttons["model.setup.close"].tap()
        app.buttons["chat.navigation.back"].firstMatch.tap()
        openComputerSettings()
        checkPairingChoices()
        saveEvidenceScreenshot("ios-mobile-qr-start.png")
        scan.tap()
        XCTAssertTrue(app.descendants(matching: .any)["model.web_host.scan_error"].firstMatch.waitForExistence(timeout: 6))
        XCTAssertTrue(photo.isHittable)
        if withWorker { choosePhoto(index: 0, expectedError: "协作电脑") }
        if withExpired { choosePhoto(index: 2, expectedError: "邀请已过期") }
        choosePhoto(index: withWorker ? 1 : 0)
        saveEvidenceScreenshot("ios-mobile-qr-review.png")
        app.buttons["model.web_host.clear_link"].tap()
        checkPairingChoices()
        XCTAssertFalse(app.buttons["model.web_host.forget_pairing"].exists)
        choosePhoto(index: withWorker ? 1 : 0)
        verifyConnection()
        if !verified.isHittable { app.swipeUp() }
        saveEvidenceScreenshot("ios-mobile-qr-verified.png")

        app.terminate()
        app.launch()
        openComputerSettings()
        for _ in 0..<3 where !connect.isHittable { app.swipeUp() }
        XCTAssertTrue(forget.waitForExistence(timeout: 8))
        XCTAssertFalse(address.exists)
        verifyConnection()
        saveEvidenceScreenshot("ios-mobile-qr-reconnected.png")
        if let port = env["NOLA_SWITCH_PORT"].flatMap(UInt16.init) {
            // The runner observes the real relay socket before and after
            // switching. The app must stay alive for both measurements.
            func waitForSockets(_ stage: String) {
                let file = evidenceDirectory().appendingPathComponent(stage + ".checked")
                let deadline = Date().addingTimeInterval(20)
                while !FileManager.default.fileExists(atPath: file.path) && Date() < deadline {
                    RunLoop.current.run(until: Date().addingTimeInterval(0.25))
                }
                XCTAssertTrue(FileManager.default.fileExists(atPath: file.path), "Unexpected connection count for \(stage)")
            }
            waitForSockets("reconnected")
            let add = app.buttons["model.host.add_host"].firstMatch
            for _ in 0..<4 where !add.isHittable { app.swipeDown() }
            XCTAssertTrue(add.isHittable)
            add.tap()
            XCTAssertTrue(address.waitForExistence(timeout: 5) && address.isHittable)
            let origin = "http://127.0.0.1:\(port)"
            address.typeText(origin)
            XCTAssertEqual(address.value as? String, origin)
            let secret = app.secureTextFields["model.web_host.token_field"].firstMatch
            for _ in 0..<3 where !secret.isHittable { app.swipeUp() }
            secret.tap()
            secret.typeText(try XCTUnwrap(env["NOLA_SWITCH_TOKEN"]) + "\n")
            XCTAssertTrue(verified.waitForExistence(timeout: 30))
            XCTAssertTrue(transport.exists && transport.label.contains("局域网"))
            saveEvidenceScreenshot("ios-mobile-qr-direct.png")
            waitForSockets("direct")
            app.terminate()
            app.launch()
            openComputerSettings()
            XCTAssertTrue(add.waitForExistence(timeout: 8))
            for _ in 0..<4 where !forget.isHittable { app.swipeUp() }
            XCTAssertTrue(transport.waitForExistence(timeout: 8) && transport.label.contains("局域网"))
            XCTAssertTrue(forget.isHittable)
        }
        if env["NOLA_REAL_FORGET_IN_CHAT"] == "1" {
            app.terminate()
            app.launch()
            tapRootTab("chat", in: app)
            let newChat = app.buttons["chat.conversations.new"].firstMatch
            XCTAssertTrue(newChat.waitForExistence(timeout: 10))
            newChat.tap()
            let more = app.buttons["chat.topbar.more"].firstMatch
            XCTAssertTrue(more.waitForExistence(timeout: 10))
            more.tap()
            let settings = app.buttons["chat.conversation.settings"].firstMatch
            XCTAssertTrue(settings.waitForExistence(timeout: 8))
            settings.tap()
            let chatForget = app.buttons["chat.host_pairing.forget"].firstMatch
            let summary = app.descendants(matching: .any)["chat.host.connection.summary"].firstMatch
            for _ in 0..<3 where !chatForget.waitForExistence(timeout: 3) || !chatForget.isHittable { app.swipeUp() }
            XCTAssertTrue(chatForget.isHittable)
            XCTAssertTrue(summary.exists && summary.label.contains("加密中继") && summary.label.contains("已验证"))
            XCTAssertTrue(app.switches["chat.host.device_tools"].firstMatch.exists)
            saveEvidenceScreenshot("ios-mobile-qr-chat.png")
            chatForget.tap()
            let confirm = app.buttons["chat.host_pairing.forget.confirm.action"].firstMatch
            XCTAssertTrue(confirm.waitForExistence(timeout: 5))
            confirm.tap()
            XCTAssertTrue(chatForget.waitForNonExistence(timeout: 8))
            XCTAssertTrue(summary.exists && summary.label.contains("未验证"))
            XCTAssertFalse(summary.label.contains("relay-") || summary.label.contains(".localhost"))
            XCTAssertFalse(app.switches["chat.host.device_tools"].firstMatch.exists)
            if !summary.isHittable || summary.frame.minY < 125 { app.swipeDown() }
            saveEvidenceScreenshot("ios-mobile-qr-forgotten.png")
            app.terminate()
            app.launch()
            openComputerSettings()
        } else {
            if !forget.isHittable { app.swipeUp() }
            forget.tap()
            app.alerts.buttons["chat.host_pairing.forget.confirm.action"].firstMatch.tap()
        }
        XCTAssertTrue(forget.waitForNonExistence(timeout: 6))
        if env["NOLA_SWITCH_PORT"] != nil {
            app.terminate()
            app.launch()
            openComputerSettings()
            // Deleting the direct entry must leave no secondary relay profile.
            XCTAssertTrue(scan.waitForExistence(timeout: 8))
            XCTAssertFalse(app.buttons["model.host.add_host"].firstMatch.exists)
            XCTAssertFalse(forget.exists)
        }
        checkPairingChoices()
        openManualHostForm(in: app)
        #endif
    }

    @MainActor
    func testFirstChatGuideRetainsOnlyRealDrafts() throws {
        #if targetEnvironment(simulator)
        continueAfterFailure = false
        let app = XCUIApplication()
        defer { app.terminate() }
        app.launchArguments = ["-ui-testing", "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN"]
        if let appearance = ProcessInfo.processInfo.environment["NOLA_IOS_VISUAL_APPEARANCE"], ["light", "dark"].contains(appearance) {
            app.launchArguments += ["-nola.appearance", appearance]
        }
        app.launchEnvironment["NOLA_UI_TEST_RUN_ID"] = "first-draft-" + UUID().uuidString
        app.launch()
        tapRootTab("chat", in: app)
        let add = app.buttons["chat.conversations.new"]
        let back = app.buttons["chat.navigation.back"]
        let rows = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'chat.conversation.'"))
        let input = app.textViews["chat.composer.input"]
        for _ in 0..<2 {
            XCTAssertTrue(add.waitForExistence(timeout: 10))
            add.tap()
            XCTAssertTrue(input.waitForExistence(timeout: 8))
            back.tap()
            XCTAssertTrue(app.staticTexts["还没有对话"].waitForExistence(timeout: 8))
            XCTAssertEqual(rows.count, 0)
        }
        add.tap()
        XCTAssertTrue(input.waitForExistence(timeout: 8))
        selectCautiousPermissions(in: app, title: "谨慎")
        let text = "Keep this draft 218"
        input.tap()
        input.typeText(text)
        app.buttons["chat.composer.send"].tap()
        let alert = app.alerts.firstMatch
        XCTAssertTrue(alert.waitForExistence(timeout: 6))
        XCTAssertTrue(alert.buttons["添加模型"].exists)
        XCTAssertTrue(alert.buttons["连接电脑上的 Nola"].exists)
        saveEvidenceScreenshot("ios-first-draft-choices.png")
        alert.buttons["取消"].tap()
        XCTAssertEqual(input.value as? String, text)
        for (action, destination) in [("连接电脑上的 Nola", app.buttons["model.web_host.scan"]),
                                      ("添加模型", app.textFields["model.setup.endpoint"])] {
            app.buttons["chat.composer.send"].tap()
            XCTAssertTrue(alert.buttons[action].waitForExistence(timeout: 5))
            alert.buttons[action].tap()
            XCTAssertTrue(destination.waitForExistence(timeout: 6))
            app.buttons["model.setup.close"].tap()
            XCTAssertTrue(input.waitForExistence(timeout: 5))
            XCTAssertEqual(input.value as? String, text)
        }
        back.tap()
        XCTAssertTrue(rows.firstMatch.waitForExistence(timeout: 8))
        XCTAssertEqual(rows.count, 1)
        XCTAssertTrue(rows.matching(NSPredicate(format: "label CONTAINS %@", "草稿")).firstMatch.waitForExistence(timeout: 8))
        saveEvidenceScreenshot("ios-first-draft-saved.png")
        rows.firstMatch.tap()
        XCTAssertTrue(input.waitForExistence(timeout: 8))
        XCTAssertEqual(input.value as? String, text)
        XCTAssertTrue(permissionButton(in: app, title: "谨慎").waitForExistence(timeout: 5))
        saveEvidenceScreenshot("ios-first-draft-permissions.png")
        back.tap()
        XCTAssertTrue(add.waitForExistence(timeout: 5))
        add.tap()
        XCTAssertTrue(permissionButton(in: app, title: "工作区自主").waitForExistence(timeout: 5))
        #endif
    }

    func testConversationAccessReopensWithSavedSelection() throws {
        #if targetEnvironment(simulator)
        continueAfterFailure = false
        let app = XCUIApplication()
        defer { app.terminate() }
        app.launchArguments = ["-ui-testing", "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN"]
        app.launchEnvironment["NOLA_UI_TEST_RUN_ID"] = "ios-access-\(UUID().uuidString)"
        app.launch()
        tapRootTab("chat", in: app)
        let newChat = app.buttons["chat.conversations.new"]
        XCTAssertTrue(newChat.waitForExistence(timeout: 12))
        newChat.tap()
        openConversationAccess(in: app)
        let web = app.switches["chat.access.web"]
        XCTAssertTrue(web.waitForExistence(timeout: 5))
        XCTAssertTrue(app.navigationBars["访问权限"].exists)
        XCTAssertEqual(web.value as? String, "1")
        web.tap()
        XCTAssertEqual(web.value as? String, "0")
        app.navigationBars.buttons.firstMatch.tap()
        XCTAssertTrue(web.waitForNonExistence(timeout: 5))
        openConversationAccess(in: app)
        XCTAssertTrue(web.waitForExistence(timeout: 5))
        XCTAssertEqual(web.value as? String, "0")
        saveEvidenceScreenshot("ios-access-reopened.png")
        web.tap()
        XCTAssertEqual(web.value as? String, "1")
        #endif
    }

    // MARK: - Test 1b: Deterministic Full-App Launch, Real Click-Through & ChatView Composer Typing (Zero LAN Dependency)

    func testComposerMountsAndReopensExpertMentions() throws {
        continueAfterFailure = false
        let app = XCUIApplication()
        defer { app.terminate() }
        app.launchArguments = ["-ui-testing", "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN"]
        app.launchEnvironment["NOLA_UI_TEST_RUN_ID"] = "ios-mentions-\(UUID().uuidString)"
        app.launch()
        tapRootTab("chat", in: app)
        let newChat = app.buttons["chat.conversations.new"]
        XCTAssertTrue(newChat.waitForExistence(timeout: 12))
        newChat.tap()

        let editor = app.textViews["chat.composer.input"]
        XCTAssertTrue(editor.waitForExistence(timeout: 10))
        editor.tap()
        let empty = app.staticTexts["没有匹配的专家"].firstMatch
        for round in 1...2 {
            editor.typeText("@nolaMissingExpert\(round)")
            XCTAssertTrue(empty.waitForExistence(timeout: 6))
            saveEvidenceScreenshot("ios-composer-mentions-\(round).png")
            editor.typeText(" ")
            XCTAssertTrue(empty.waitForNonExistence(timeout: 4))
            XCTAssertTrue(editor.isHittable)
        }
    }

    func testDeterministicFullAppLaunchClickThroughAndChatComposerTyping() throws {
        #if targetEnvironment(simulator)
        continueAfterFailure = false
        let runID = "ios-full-ui-click-\(UUID().uuidString)"
        let app = XCUIApplication()
        defer { app.terminate() }
        app.launchArguments = ["-ui-testing", "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN"]
        app.launchEnvironment["NOLA_UI_TEST_RUN_ID"] = runID
        app.launch()

        // 1. Chat tab -> open a fresh full ChatView -> tap composer & type real CJK+EN text (guards EXC_BAD_ACCESS stack overflow!)
        tapRootTab("chat", in: app)
        let newChat = app.buttons["chat.conversations.new"]
        XCTAssertTrue(newChat.waitForExistence(timeout: 12), "Chat conversation list must show New Conversation button")
        newChat.tap()

        let input = app.textViews["chat.composer.input"]
        XCTAssertTrue(input.waitForExistence(timeout: 10), "Full ChatView composer input must mount cleanly without crashing")
        let timeline = app.scrollViews["chat.timeline.viewport"].firstMatch
        func assertComposerAdjoinsTimeline(file: StaticString = #filePath, line: UInt = #line) {
            XCTAssertTrue(timeline.exists, file: file, line: line)
            XCTAssertLessThan(input.frame.minY - timeline.frame.maxY, 48,
                              "An empty status panel must not reserve space above the composer", file: file, line: line)
        }
        assertComposerAdjoinsTimeline()
        input.tap()
        input.typeText("Hello Nola UI check 123")

        let sendButton = app.buttons["chat.composer.send"]
        XCTAssertTrue(sendButton.waitForExistence(timeout: 5), "Chat composer Send button must exist")
        XCTAssertTrue(sendButton.isEnabled, "Send button must activate after typing into composer")
        assertComposerAdjoinsTimeline()
        saveEvidenceScreenshot("ios-xcuitest-chat.png")
        app.buttons["chat.topbar.more"].tap()
        app.buttons["chat.conversation.details"].tap()
        for destination in ["progress", "goals", "resources", "context", "experts", "execution"] {
            XCTAssertTrue(app.buttons["chat.work_tools." + destination].waitForExistence(timeout: 4))
        }
        saveEvidenceScreenshot("ios-xcuitest-current-work.png")
        app.buttons["chat.work_tools.context"].tap()
        let saveContext = app.buttons["chat.context.save"]
        XCTAssertTrue(saveContext.waitForExistence(timeout: 5))
        XCTAssertFalse(saveContext.isEnabled, "Opening context without edits must not write conversation data")
        func openKnowledgePane() {
            let panes = app.segmentedControls["chat-context-pane-picker"].firstMatch
            XCTAssertTrue(panes.waitForExistence(timeout: 5))
            let knowledge = panes.buttons.matching(NSPredicate(format: "identifier == %@ OR label == %@", "chat-context-pane-knowledge", "知识")).firstMatch
            XCTAssertTrue(knowledge.waitForExistence(timeout: 5))
            knowledge.tap()
        }
        openKnowledgePane()
        let memoryField = app.textViews["chat-context-knowledge"]
        for _ in 0..<4 where !memoryField.isHittable { app.swipeUp() }
        XCTAssertTrue(memoryField.isHittable)
        memoryField.tap()
        memoryField.typeText("temporary note")
        XCTAssertTrue(saveContext.isEnabled)
        let leaveContext = app.buttons["chat.context.cancel"]
        leaveContext.tap()
        XCTAssertTrue(app.alerts.firstMatch.waitForExistence(timeout: 3))
        saveEvidenceScreenshot("ios-context-unsaved-return.png")
        app.alerts.firstMatch.buttons["chat.context.keep_editing"].firstMatch.tap()
        XCTAssertTrue((memoryField.value as? String)?.contains("temporary note") == true)
        leaveContext.tap()
        app.alerts.firstMatch.buttons["chat.context.discard"].firstMatch.tap()
        XCTAssertTrue(app.buttons["chat.work_tools.resources"].waitForExistence(timeout: 5))
        app.buttons["chat.work_tools.context"].tap()
        XCTAssertTrue(saveContext.waitForExistence(timeout: 5))
        XCTAssertFalse(saveContext.isEnabled)
        openKnowledgePane()
        for _ in 0..<4 where !memoryField.isHittable { app.swipeUp() }
        XCTAssertFalse((memoryField.value as? String)?.contains("temporary note") == true)
        app.navigationBars.buttons.firstMatch.tap()
        app.buttons["chat.work_tools.close"].tap()
        openConversationAccess(in: app)
        let web = app.switches["chat.access.web"]
        XCTAssertTrue(web.waitForExistence(timeout: 5))
        XCTAssertEqual(web.value as? String, "1")
        web.tap()
        let off = NSPredicate(format: "value == %@", "0")
        XCTAssertEqual(XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: off, object: web)], timeout: 4), .completed)
        saveEvidenceScreenshot("ios-xcuitest-access-zh.png")
        let health = app.switches["chat.access.source.system:health"]
        for _ in 0..<4 where !health.isHittable { app.swipeUp() }
        XCTAssertTrue(health.isHittable)
        XCTAssertEqual(health.value as? String, "0")
        health.tap()
        grantHealthStepsIfPresented(in: app)
        let settings = app.buttons["chat.access.open_system_settings"]
        if health.value as? String != "1", !settings.exists { app.swipeUp() }
        let resolved = NSPredicate { _, _ in health.value as? String == "1" || settings.exists }
        XCTAssertEqual(XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: resolved, object: app)], timeout: 8), .completed, app.debugDescription)
        saveEvidenceScreenshot("ios-conversation-health-selection.png")
        if health.value as? String == "1" {
            health.tap()
            XCTAssertEqual(health.value as? String, "0")
        }
        app.navigationBars.buttons.firstMatch.tap()
        XCTAssertTrue((input.value as? String)?.contains("Hello Nola UI check 123") == true)

        // Tap Attach button to verify menu opens cleanly, then dismiss and go back to list
        let attachButton = app.buttons["chat.composer.attach"]
        XCTAssertTrue(attachButton.waitForExistence(timeout: 3) && attachButton.isHittable)
        attachButton.tap()
        let fileChoice = app.buttons["chat.composer.attach.files"]
        let photoChoice = app.buttons["chat.composer.attach.photos"]
        XCTAssertTrue(fileChoice.waitForExistence(timeout: 4))
        XCTAssertTrue(photoChoice.isHittable)
        saveEvidenceScreenshot("ios-attachment-menu.png")
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.25)).tap()
        XCTAssertTrue(fileChoice.waitForNonExistence(timeout: 4))
        XCTAssertEqual(input.value as? String, "Hello Nola UI check 123")

        let back = app.buttons["chat.navigation.back"]
        if back.waitForExistence(timeout: 4) && back.isHittable {
            back.tap()
        } else if app.navigationBars.buttons.element(boundBy: 0).exists {
            app.navigationBars.buttons.element(boundBy: 0).tap()
        }
        XCTAssertTrue(newChat.waitForExistence(timeout: 8), "Returning from ChatView must land back on conversation list")

        saveEvidenceScreenshot("ios-xcuitest-conversations.png")

        // 2. Activity tab
        tapRootTab("activity", in: app)
        XCTAssertTrue(app.buttons["activity.plans"].waitForExistence(timeout: 10), "Activity tab must render plans entry")
        saveEvidenceScreenshot("ios-xcuitest-activity.png")

        app.buttons["activity.plans"].tap()
        let schedule = app.navigationBars["自动化与计划"]
        XCTAssertTrue(schedule.waitForExistence(timeout: 5))
        saveEvidenceScreenshot("ios-schedule-destination.png")
        schedule.buttons.firstMatch.tap()
        XCTAssertTrue(app.buttons["activity.plans"].waitForExistence(timeout: 5))

        // 3. Library / Information tab
        tapRootTab("information", in: app)
        XCTAssertTrue(app.buttons["information.knowledge"].waitForExistence(timeout: 10), "Information/Library tab must render knowledge entry")
        saveEvidenceScreenshot("ios-xcuitest-library.png")

        app.buttons["information.knowledge"].tap()
        let knowledge = app.descendants(matching: .any)["information.knowledge.list"].firstMatch
        XCTAssertTrue(knowledge.waitForExistence(timeout: 5))
        saveEvidenceScreenshot("ios-knowledge-destination.png")
        app.navigationBars.buttons.firstMatch.tap()
        XCTAssertTrue(app.buttons["information.knowledge"].waitForExistence(timeout: 5))

        // 4. Settings tab -> Models -> switch across all 3 source tabs
        tapRootTab("settings", in: app)
        XCTAssertTrue(app.buttons["settings.category.general"].waitForExistence(timeout: 10), "Settings tab must render General category")
        saveEvidenceScreenshot("ios-xcuitest-settings.png")

        app.buttons["settings.category.agents"].tap()
        let createExpert = app.buttons["experts.create"]
        XCTAssertTrue(createExpert.waitForExistence(timeout: 6))
        createExpert.tap()
        let expertName = app.textFields["experts.name"]
        let saveExpert = app.buttons["experts.save"]
        XCTAssertTrue(expertName.waitForExistence(timeout: 5))
        XCTAssertTrue(saveExpert.isHittable)
        XCTAssertFalse(saveExpert.isEnabled)
        expertName.tap()
        expertName.typeText("QA Navigator")
        XCTAssertTrue(saveExpert.isHittable && saveExpert.isEnabled)
        saveEvidenceScreenshot("ios-expert-create.png")
        saveExpert.tap()
        XCTAssertTrue(expertName.waitForNonExistence(timeout: 6))
        let searchExperts = app.textFields["experts.search"]
        searchExperts.tap()
        searchExperts.typeText("QA Navigator")
        let savedRow = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH %@", "experts.edit.")).firstMatch
        XCTAssertTrue(savedRow.waitForExistence(timeout: 5))
        savedRow.tap()
        XCTAssertTrue(expertName.waitForExistence(timeout: 5))
        XCTAssertEqual(expertName.value as? String, "QA Navigator")
        XCTAssertFalse(saveExpert.isEnabled)
        app.buttons["experts.editor.cancel"].tap()
        app.buttons["experts.search.clear"].tap()
        XCTAssertFalse(app.buttons["experts.search.clear"].exists)
        app.navigationBars.buttons.firstMatch.tap()

        let modelsButton = app.buttons["settings.models"]
        for _ in 0..<4 where !modelsButton.isHittable { app.swipeUp() }
        XCTAssertTrue(modelsButton.waitForExistence(timeout: 8), "Settings must expose Models entry")
        modelsButton.tap()

        let endpointField = app.textFields["model.setup.endpoint"]
        XCTAssertTrue(endpointField.waitForExistence(timeout: 8), "Models screen must render endpoint input")
        saveEvidenceScreenshot("ios-xcuitest-models.png")

        for sourceIdx in [1, 2, 0] {
            let sourceTab = app.buttons["model.setup.source.\(sourceIdx)"]
            XCTAssertTrue(sourceTab.waitForExistence(timeout: 4) && sourceTab.isHittable)
            sourceTab.tap()
            XCTAssertTrue(sourceTab.isSelected, "Tapping a source must select it")
            if sourceIdx == 1 { saveEvidenceScreenshot("ios-xcuitest-local-models.png") }
            if sourceIdx == 2 {
                XCTAssertTrue(app.buttons["model.web_host.scan"].waitForExistence(timeout: 5))
                saveEvidenceScreenshot("ios-xcuitest-host.png")
                try verifyManualHostEntry(in: app)
            }
        }
        app.terminate()
        app.launchArguments = ["-ui-testing", "-AppleLanguages", "(ko)", "-AppleLocale", "ko_KR", "-nola.appearance", "light"]
        app.launch()
        tapRootTab("settings", in: app)
        app.buttons["settings.category.agents"].tap()
        XCTAssertTrue(searchExperts.waitForExistence(timeout: 5))
        XCTAssertTrue(app.navigationBars["전문가 관리"].exists)
        XCTAssertEqual(searchExperts.placeholderValue, "전문가 또는 역할 템플릿 검색")
        searchExperts.tap()
        searchExperts.typeText("QA Navigator")
        XCTAssertTrue(savedRow.waitForExistence(timeout: 5))
        saveEvidenceScreenshot("ios-expert-restored-ko.png")
        app.navigationBars.buttons.firstMatch.tap()
        tapRootTab("information", in: app)
        app.buttons["information.sources"].tap()
        let contacts = app.buttons["data.center.source.contacts"]
        XCTAssertTrue(contacts.waitForExistence(timeout: 8))
        contacts.tap()
        XCTAssertTrue(app.descendants(matching: .any)["data.source.detail.contacts"].firstMatch.waitForExistence(timeout: 5))
        saveEvidenceScreenshot("ios-contacts-detail-light.png")
        app.navigationBars.buttons.firstMatch.tap()
        app.navigationBars.buttons.firstMatch.tap()
        tapRootTab("chat", in: app)
        newChat.tap()
        // The last computer was forgotten. A new chat must offer a choice of
        // execution location, including after a locale change and cold launch.
        let connectHost = app.buttons["chat.connectHost"].firstMatch
        XCTAssertTrue(connectHost.waitForExistence(timeout: 8))
        XCTAssertTrue(app.staticTexts["어떤 방식으로 대화할까요?"].exists)
        XCTAssertTrue(connectHost.isHittable && connectHost.label.contains("컴퓨터의 Nola에 연결"))
        XCTAssertTrue(app.buttons["chat.configureModel"].firstMatch.label.contains("모델 추가"))
        saveEvidenceScreenshot("ios-host-setup-restored-ko.png")
        openConversationAccess(in: app)
        XCTAssertTrue(web.waitForExistence(timeout: 5))
        XCTAssertTrue(web.label.contains("웹 검색 및 탐색"), "Access choices must use the currently selected language")
        saveEvidenceScreenshot("ios-access-ko.png")
        app.navigationBars.buttons.firstMatch.tap()
        attachButton.tap()
        XCTAssertTrue(fileChoice.waitForExistence(timeout: 4))
        XCTAssertEqual(fileChoice.label, "파일 첨부")
        XCTAssertEqual(photoChoice.label, "사진")
        saveEvidenceScreenshot("ios-attachment-menu-ko.png")
        XCTAssertTrue(app.state == .runningForeground, "App must remain running smoothly in foreground after full click-through")
        #else
        throw XCTSkip("Requires iOS Simulator")
        #endif
    }

    // MARK: - Test 2: Real LAN model setup, real chat reply, and all 4 tabs + subpages

    private func permissionButton(in app: XCUIApplication, title: String) -> XCUIElement {
        app.buttons.matching(NSPredicate(format: "identifier == %@ AND label CONTAINS %@", "chat.controls.permission", title)).firstMatch
    }

    private func selectCautiousPermissions(in app: XCUIApplication, title: String) {
        let menu = app.buttons["chat.controls.permission"]
        XCTAssertTrue(menu.waitForExistence(timeout: 6))
        menu.tap()
        let cautious = app.buttons[title].firstMatch
        XCTAssertTrue(cautious.waitForExistence(timeout: 6))
        cautious.tap()
        XCTAssertTrue(permissionButton(in: app, title: title).waitForExistence(timeout: 6))
    }

    private func toolRows(in app: XCUIApplication) -> XCUIElementQuery {
        app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'chat.assistant.tool.toggle.'"))
    }

    private func toolPayload(_ part: String, in app: XCUIApplication) -> XCUIElement {
        app.descendants(matching: .any).matching(NSPredicate(
            format: "identifier BEGINSWITH %@", "chat.assistant.tool.\(part)."
        )).firstMatch
    }

    @MainActor
    func testLiveHostConversationHandoff() async throws {
        #if targetEnvironment(simulator)
        let env = ProcessInfo.processInfo.environment
        guard env["NOLA_UI_TEST_HANDOFF"] == "1",
              let port = env["NOLA_UI_TEST_HOST_PORT"].flatMap(UInt16.init),
              let token = env["NOLA_UI_TEST_HOST_TOKEN"], !token.isEmpty else {
            throw XCTSkip("Requires a dedicated disposable Host")
        }
        func host(_ suffix: String, _ body: [String: Any]? = nil, status: Int = 200) async throws -> [String: Any] {
            let base = "http://127.0.0.1:\(port)/api/chat/conversations"
            var request = URLRequest(url: try XCTUnwrap(URL(string: base + suffix)), timeoutInterval: 15)
            request.setValue("Bearer " + token, forHTTPHeaderField: "Authorization")
            if let body {
                request.httpMethod = "POST"
                request.httpBody = try JSONSerialization.data(withJSONObject: body)
                request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            }
            let (data, response) = try await URLSession.shared.data(for: request)
            XCTAssertEqual((response as? HTTPURLResponse)?.statusCode, status)
            return try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        }
        let tag = "Handoff-" + String(UUID().uuidString.prefix(8))
        let created = try await host("", ["title": tag, "permissionProfile": "cautious"])
        let owner = try XCTUnwrap((created["conversationId"] ?? created["id"]) as? String)
        XCTAssertNotNil(UUID(uuidString: owner))
        let app = try launchDirectoryHost(chinese: env["NOLA_UI_TEST_HOST_LANGUAGE"] != "en")
        defer { app.terminate() }
        let pick = app.buttons["chat.conversations.host"]
        XCTAssertTrue(pick.waitForExistence(timeout: 10))
        pick.tap()
        let row = app.buttons["chat.handoff.select." + owner]
        XCTAssertTrue(row.waitForExistence(timeout: 15), app.debugDescription)
        saveEvidenceScreenshot("ios-handoff-host.png")
        row.tap()
        func element(_ identifier: String) -> XCUIElement {
            app.descendants(matching: .any).matching(identifier: identifier).firstMatch
        }
        let field = element("chat.handoff.input")
        XCTAssertTrue(field.waitForExistence(timeout: 18), app.debugDescription)
        let lease = try await host("/\(owner)/handoff")
        XCTAssertEqual(lease["active"] as? Bool, true)
        XCTAssertEqual(lease["owned"] as? Bool, false)
        let blocked = try await host("/\(owner)/queue", ["mode": "queue", "content": "blocked"], status: 409)
        XCTAssertEqual(blocked["error"] as? String, "conversation_locked")
        saveEvidenceScreenshot("ios-handoff-active.png")

        // The default path is model-free. Only the dedicated OpenAI Host run
        // may issue a paid question or a continuation on an existing session.
        let withModel = env["NOLA_UI_TEST_HANDOFF_MODEL"] == "openai"
        let send = app.buttons["chat.handoff.send"]
        let option = app.buttons["chat.handoff.option.0"]
        if withModel {
            field.tap()
            field.typeText("请立即且只调用一次 request_user_input 工具，问题为“报告使用哪种格式？”，选项为“Markdown”和“纯文本”。必须通过工具等待我的选择。收到答案后仅复述答案。")
            send.tap()
            XCTAssertTrue(option.waitForExistence(timeout: 60), app.debugDescription)
            field.tap()
            field.typeText("/btw 请仅回答 SIDE-ONLY")
            send.tap()
            XCTAssertTrue(element("chat.side.answer").waitForExistence(timeout: 90), app.debugDescription)
            saveEvidenceScreenshot("ios-handoff-btw.png")
            app.buttons["chat.side.close"].tap()
            XCTAssertTrue(field.waitForExistence(timeout: 8))
            XCTAssertTrue(option.waitForExistence(timeout: 10))
        }
        let draft = "HOST-DRAFT"
        field.tap()
        field.typeText(draft)
        app.buttons["chat.handoff.more"].tap()
        app.buttons["chat.side.open"].tap()
        let question = element("chat.side.question")
        XCTAssertTrue(question.waitForExistence(timeout: 10))
        question.tap()
        question.typeText("SIDE-ONLY")
        saveEvidenceScreenshot("ios-handoff-side.png")
        app.buttons["chat.side.close"].tap()
        XCTAssertTrue(field.waitForExistence(timeout: 8))
        XCTAssertEqual(field.value as? String, draft)
        if withModel {
            XCTAssertTrue(option.waitForExistence(timeout: 10), "The side question interrupted the pending interaction")
            option.tap()
            XCTAssertTrue(option.waitForNonExistence(timeout: 20))
            XCTAssertTrue(app.buttons["chat.handoff.stop"].waitForNonExistence(timeout: 60))
        }
        let history = try await host("/\(owner)/messages?window_only=true")
        let rows = try XCTUnwrap(history["messages"] as? [[String: Any]])
        XCTAssertFalse(rows.contains { ($0["content"] as? String)?.contains("SIDE-ONLY") == true })
        XCTAssertEqual(rows.filter { $0["role"] as? String == "user" }.count, withModel ? 1 : 0)
        let runtime = try await host("/\(owner)/runtime-snapshot")
        XCTAssertTrue((runtime["queued_messages"] as? [[String: Any]] ?? []).isEmpty)
        if env["NOLA_UI_TEST_HANDOFF_RENEW"] == "1" {
            try await Task.sleep(for: .seconds(22))
            let renewed = try await host("/\(owner)/handoff")
            XCTAssertGreaterThan(try XCTUnwrap(renewed["expires_at_ms"] as? Int64),
                                 try XCTUnwrap(lease["expires_at_ms"] as? Int64))
        }
        app.buttons["chat.handoff.release"].tap()
        let discard = app.alerts.buttons["chat.handoff.discard"]
        XCTAssertTrue(discard.waitForExistence(timeout: 5), app.debugDescription)
        discard.tap()
        XCTAssertTrue(row.waitForExistence(timeout: 12), app.debugDescription)
        let released = try await host("/\(owner)/handoff")
        XCTAssertEqual(released["active"] as? Bool, false)
        let accepted = try await host("/\(owner)/queue", ["mode": "queue", "content": "after return"])
        XCTAssertEqual((accepted["item"] as? [String: Any])?["content"] as? String, "after return")
        saveEvidenceScreenshot("ios-handoff-returned.png")
        #else
        throw XCTSkip("Requires an isolated simulator database")
        #endif
    }

    @MainActor
    func testLiveHostQueueAdmission() async throws {
        #if targetEnvironment(simulator)
        let env = ProcessInfo.processInfo.environment
        guard let scenario = env["NOLA_UI_TEST_QUEUE_SCENARIO"], ["stop", "steer", "answer", "stale", "now"].contains(scenario),
              let port = env["NOLA_UI_TEST_HOST_PORT"].flatMap(UInt16.init), let token = env["NOLA_UI_TEST_HOST_TOKEN"] else {
            throw XCTSkip("Requires a fresh, isolated loopback Host with a tool-capable model")
        }
        let chinese = env["NOLA_UI_TEST_HOST_LANGUAGE"] != "en"
        let app = try launchDirectoryHost(chinese: chinese)
        defer { app.terminate() }
        func host(_ suffix: String, method: String = "GET", text: String? = nil) async throws -> [String: Any] {
            let url = try XCTUnwrap(URL(string: "http://127.0.0.1:\(port)/api/chat/conversations" + suffix))
            var request = URLRequest(url: url, timeoutInterval: 10)
            request.setValue("Bearer " + token, forHTTPHeaderField: "Authorization")
            request.httpMethod = method
            if let text {
                request.httpBody = try JSONSerialization.data(withJSONObject: ["content": text])
                request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            }
            let (data, response) = try await URLSession.shared.data(for: request)
            XCTAssertEqual((response as? HTTPURLResponse)?.statusCode, 200)
            return try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        }
        app.buttons["chat.conversations.new"].tap()
        let composer = app.textViews["chat.composer.input"]
        XCTAssertTrue(composer.waitForExistence(timeout: 8))
        selectCautiousPermissions(in: app, title: chinese ? "谨慎" : "Cautious")
        composer.tap()
        composer.typeText("请立即且只调用一次 request_user_input 工具，问题为“报告使用哪种格式？”，选项为“Markdown”和“纯文本”。必须通过工具等待我的选择。收到答案后仅复述答案。")
        let send = app.buttons["chat.composer.send"]
        send.tap()
        let question = app.textFields["chat.v2.question.input"]
        XCTAssertTrue(question.waitForExistence(timeout: 60), app.debugDescription)
        let directory = try await host("?header_only=true")
        let entries = try XCTUnwrap(directory["conversations"] as? [[String: Any]])
        XCTAssertEqual(entries.count, 1, "This test only operates on its own disposable conversation")
        let owner = try XCTUnwrap(entries.first?["id"] as? String)
        XCTAssertNotNil(UUID(uuidString: owner))
        let queue = app.buttons["chat.composer.queue"]
        if scenario == "now" {
            composer.tap()
            composer.typeText("/now")
            send.tap()
            XCTAssertTrue(app.staticTexts["chat.command.error"].waitForExistence(timeout: 5))
            XCTAssertTrue(question.exists, "An empty queue must not interrupt a pending reply")
            XCTAssertEqual(composer.value as? String, "/now")
            composer.tap()
            composer.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: 4))
        }
        func enqueue(_ text: String) {
            composer.tap()
            composer.typeText(text)
            XCTAssertTrue(queue.waitForExistence(timeout: 5))
            XCTAssertTrue(queue.isEnabled)
            queue.tap()
            XCTAssertTrue(queue.waitForNonExistence(timeout: 10), app.debugDescription)
        }
        let first = "只回复 BLUE，不要调用工具。"
        let second = "只回复 GOLD，不要调用工具。"
        try Task.checkCancellation()
        enqueue(first)
        enqueue(second)
        let before = try await host("/\(owner)/runtime-snapshot")
        let items = try XCTUnwrap(before["queued_messages"] as? [[String: Any]])
        XCTAssertEqual(items.compactMap { $0["content"] as? String }, [first, second])
        let ids = items.compactMap { $0["id"] as? String }
        guard ids.count == 2 else { return XCTFail("Both queued messages must have stable IDs") }
        XCTAssertTrue(question.exists)
        let firstNow = app.buttons["chat.queue.steer." + ids[0]]
        let secondNow = app.buttons["chat.queue.steer." + ids[1]]
        XCTAssertTrue(secondNow.waitForExistence(timeout: 5))
        XCTAssertTrue(secondNow.label.contains(chinese ? "中断并发送" : "Stop and send"))
        let sentMessages = app.textViews.matching(NSPredicate(format: "value == %@ OR value == %@", first, second))
        XCTAssertEqual(sentMessages.count, 0)
        XCTAssertTrue(app.buttons["chat.v2.question.skip"].isHittable, "The question controls must remain reachable while messages are queued")
        func reopen() {
            app.buttons["chat.navigation.back"].tap()
            let row = app.buttons["chat.conversation." + owner.lowercased()]
            XCTAssertTrue(row.waitForExistence(timeout: 8))
            row.tap()
            XCTAssertTrue(secondNow.waitForExistence(timeout: 10))
        }
        let draft = scenario == "now" ? "/now" : "SAVED-DRAFT"
        composer.tap()
        composer.typeText(draft)
        saveEvidenceScreenshot("ios-queue-\(scenario)-running.png")
        let idle = app.buttons.matching(NSPredicate(
            format: "identifier BEGINSWITH 'chat.queue.steer.' AND label CONTAINS %@", chinese ? "立即发送" : "Send now"
        )).firstMatch
        let retry = app.buttons["chat.queue.retry"]
        switch scenario {
        case "stop":
            send.tap()
            XCTAssertTrue(question.waitForNonExistence(timeout: 10))
            XCTAssertTrue(idle.waitForExistence(timeout: 15), app.debugDescription)
            reopen()
            XCTAssertTrue(firstNow.exists)
            XCTAssertTrue(idle.exists)
            XCTAssertEqual(sentMessages.count, 0)
        case "steer":
            secondNow.tap()
            XCTAssertTrue(question.waitForNonExistence(timeout: 15), app.debugDescription)
            XCTAssertTrue(secondNow.waitForNonExistence(timeout: 20), app.debugDescription)
        case "now":
            send.tap()
            XCTAssertTrue(question.waitForNonExistence(timeout: 15), app.debugDescription)
            XCTAssertTrue(firstNow.waitForNonExistence(timeout: 20), app.debugDescription)
        default:
            // Change the queue on the real Host while the iOS view is open.
            if scenario == "stale" {
                let removal = try await host("/\(owner)/queue/\(ids[0])", method: "DELETE")
                XCTAssertEqual(removal["removed"] as? Bool, true)
            } else {
                _ = try await host("/\(owner)/queue", method: "POST", text: "Another device")
            }
            app.buttons["chat.v2.question.option.0"].tap()
            XCTAssertTrue(question.waitForNonExistence(timeout: 15))
            if scenario == "stale" {
                XCTAssertTrue(retry.waitForExistence(timeout: 30), app.debugDescription)
                XCTAssertTrue(firstNow.waitForNonExistence(timeout: 8))
                XCTAssertTrue(secondNow.exists)
                XCTAssertEqual(sentMessages.count, 0, "A rejected queue item cannot appear as sent")
                saveEvidenceScreenshot("ios-queue-stale-warning.png")
                retry.tap()
                XCTAssertTrue(retry.waitForNonExistence(timeout: 10))
                reopen()
                XCTAssertFalse(firstNow.exists)
                XCTAssertEqual(sentMessages.count, 0, "Reopening must not resurrect a rejected submission")
            }
        }
        if scenario == "steer" || scenario == "answer" || scenario == "now" {
            // Check the submitted messages themselves. A real model may repeat
            // an earlier answer even though the next turn was admitted correctly.
            let expected = scenario == "steer" ? [second, first] : [first, second]
            let lastUser = app.textViews.matching(NSPredicate(format: "value == %@", expected[1])).firstMatch
            guard lastUser.waitForExistence(timeout: 40) else { return XCTFail("The second turn was not admitted") }
            let committed = app.textViews.matching(NSPredicate(format: "identifier BEGINSWITH 'chat.assistant.markdown.committed.'"))
            let deadline = ContinuousClock.now.advanced(by: .seconds(30))
            var finished = false
            repeat {
                if let reply = committed.allElementsBoundByIndex.last, reply.frame.minY > lastUser.frame.maxY,
                   let text = reply.value as? String, !text.isEmpty {
                    finished = true
                    break
                }
                try await Task.sleep(for: .milliseconds(200))
            } while ContinuousClock.now < deadline
            XCTAssertTrue(finished, "Expected a committed reply after the second queued turn")
            XCTAssertEqual(sentMessages.allElementsBoundByIndex.compactMap { $0.value as? String }, expected)
            XCTAssertTrue(firstNow.waitForNonExistence(timeout: 10))
            XCTAssertFalse(secondNow.exists)
        }
        let after = try await host("/\(owner)/runtime-snapshot")
        XCTAssertNil(after["active_run_id"] as? String)
        let remaining = (after["queued_messages"] as? [[String: Any]] ?? []).compactMap { $0["content"] as? String }
        switch scenario {
        case "stop": XCTAssertEqual(remaining, [first, second])
        case "stale": XCTAssertEqual(remaining, [second])
        case "answer": XCTAssertEqual(remaining, ["Another device"])
        default: XCTAssertEqual(remaining, [])
        }
        if scenario == "now" { XCTAssertFalse((composer.value as? String ?? "").contains(draft)) }
        else { XCTAssertEqual(composer.value as? String, draft) }
        XCTAssertFalse(retry.exists)
        saveEvidenceScreenshot("ios-queue-\(scenario)-finished.png")
        #else
        throw XCTSkip("Requires a disposable simulator database")
        #endif
    }

    @MainActor
    func testLiveHostCommandActivity() throws {
        #if targetEnvironment(simulator)
        let env = ProcessInfo.processInfo.environment
        guard let marker = env["NOLA_UI_TEST_COMMAND_MARKER"], !marker.isEmpty else {
            throw XCTSkip("Requires an isolated host with a fresh marker.txt and a tool-capable model")
        }
        let chinese = env["NOLA_UI_TEST_HOST_LANGUAGE"] != "en"
        let app = try launchDirectoryHost(chinese: chinese)
        defer { app.terminate() }
        app.buttons["chat.conversations.new"].tap()
        let composer = app.textViews["chat.composer.input"]
        XCTAssertTrue(composer.waitForExistence(timeout: 8))
        selectCautiousPermissions(in: app, title: chinese ? "谨慎" : "Cautious")
        let command = "sleep 9 && cat marker.txt"
        composer.tap()
        composer.typeText("请立即且只调用一次 bash 工具。command 参数必须逐字原样填写：\(command)。必须通过工具获得 marker.txt 里的随机标记，等命令完成后，只回复工具返回的标记。")
        app.buttons["chat.composer.send"].tap()
        let allow = app.buttons["chat.permission.allow_once"]
        guard allow.waitForExistence(timeout: 60) else {
            saveEvidenceScreenshot("ios-command-request-missing.png")
            XCTFail("The Host did not ask for permission under Cautious.")
            return
        }
        saveEvidenceScreenshot("ios-command-permission.png")
        XCTAssertFalse(app.buttons["chat.scroll.latest"].exists)
        let reviewed = app.otherElements["chat.permission.tool.bash"].staticTexts.matching(NSPredicate(
            format: "label == %@", command
        )).firstMatch
        guard reviewed.exists else {
            XCTFail("Did not approve a different or incomplete command. " + app.debugDescription)
            return
        }
        allow.tap()
        let activity = app.buttons["chat.execution.process.toggle"]
        let running = app.buttons.matching(NSPredicate(
            format: "identifier == %@ AND label CONTAINS %@ AND label CONTAINS %@",
            "chat.execution.process.toggle", "sleep", chinese ? "运行中" : "running"
        )).firstMatch
        XCTAssertTrue(running.waitForExistence(timeout: 8), app.debugDescription)
        XCTAssertFalse(running.label.contains("marker.txt"))
        saveEvidenceScreenshot("ios-command-running.png")
        if env["NOLA_UI_TEST_CANCEL_COMMAND"] == "1" {
            let stop = app.buttons.matching(NSPredicate(format: "identifier == %@ AND label == %@",
                "chat.composer.send", chinese ? "中止生成" : "Stop generation")).firstMatch
            guard stop.exists else { XCTFail("The command finished before cancellation."); return }
            stop.tap()
            let cancelled = app.buttons.matching(NSPredicate(format: "identifier == %@ AND label CONTAINS %@",
                "chat.execution.process.toggle", chinese ? "已取消" : "cancelled")).firstMatch
            guard cancelled.waitForExistence(timeout: 20) else {
                saveEvidenceScreenshot("ios-command-cancel-failure.png")
                XCTFail(app.debugDescription)
                return
            }
            saveEvidenceScreenshot("ios-command-cancelled.png")
            app.buttons["chat.navigation.back"].tap()
            let row = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'chat.conversation.'")).firstMatch
            XCTAssertTrue(row.waitForExistence(timeout: 8))
            row.tap()
            XCTAssertTrue(cancelled.waitForExistence(timeout: 10), app.debugDescription)
            XCTAssertFalse(running.exists)
            XCTAssertFalse(allow.exists)
            saveEvidenceScreenshot("ios-command-cancelled-history.png")
            return
        }
        activity.tap()
        let input = toolPayload("arguments", in: app)
        XCTAssertTrue(input.waitForExistence(timeout: 4), app.debugDescription)
        XCTAssertTrue(input.staticTexts.matching(NSPredicate(format: "label == %@", command)).firstMatch.exists,
                      "Command input must be selectable without its JSON wrapper")
        XCTAssertEqual(toolRows(in: app).count, 0)
        saveEvidenceScreenshot("ios-command-expanded.png")
        let reply = app.otherElements.matching(identifier: "chat.assistant.answer").descendants(matching: .any)
            .matching(NSPredicate(format: "label CONTAINS %@ OR value CONTAINS %@", marker, marker)).firstMatch
        XCTAssertTrue(reply.waitForExistence(timeout: 90), app.debugDescription)
        saveEvidenceScreenshot("ios-command-finished.png")
        XCTAssertEqual(app.buttons.matching(identifier: "chat.execution.process.toggle").count, 1)
        XCTAssertEqual(toolRows(in: app).count, 0)
        XCTAssertFalse(running.exists)
        XCTAssertFalse(allow.exists)
        let output = app.buttons["chat.tool.payload.output"]
        XCTAssertTrue(output.waitForExistence(timeout: 5))
        XCTAssertTrue(input.exists, "A new result must not replace the input being read")
        output.tap()
        XCTAssertTrue(toolPayload("result", in: app).waitForExistence(timeout: 5))
        saveEvidenceScreenshot("ios-command-result.png")
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(
            format: "label BEGINSWITH %@", chinese ? "退出码 0 · " : "Exit code 0 · "
        )).firstMatch.waitForExistence(timeout: 5), app.debugDescription)
        XCTAssertFalse(activity.label.contains("marker.txt"))
        #else
        throw XCTSkip("Requires a disposable simulator database")
        #endif
    }

    private func answerLiveQuestionAfterSwitchingConversations(
        in app: XCUIApplication, answer: String, secondAnswer: String?, chinese: Bool
    ) {
        let field = app.textFields["chat.v2.question.input"]
        let submit = app.buttons["chat.v2.question.submit"]
        let waitingStatus = chinese ? "等待输入" : "Waiting for input"
        let activity = app.buttons.matching(NSPredicate(format: "identifier == %@ AND label CONTAINS %@",
            "chat.execution.process.toggle", waitingStatus)).firstMatch
        guard field.waitForExistence(timeout: 60) else {
            saveEvidenceScreenshot("ios-question-missing.png")
            XCTFail("No question was received from the live Host.")
            return
        }
        XCTAssertFalse(submit.isEnabled)
        saveEvidenceScreenshot("ios-question-ready.png")
        XCTAssertTrue(activity.waitForExistence(timeout: 8), app.debugDescription)
        XCTAssertEqual(app.buttons.matching(identifier: "chat.execution.process.toggle").count, 1)
        field.tap()
        field.typeText(answer)
        XCTAssertTrue(submit.isEnabled)
        saveEvidenceScreenshot("ios-question-editing.png")
        let back = app.buttons["chat.navigation.back"]
        back.tap()
        let row = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'chat.conversation.'")).firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 8))
        let original = app.buttons[row.identifier]
        let waiting = app.buttons.matching(NSPredicate(
            format: "identifier == %@ AND label CONTAINS %@", row.identifier, waitingStatus
        )).firstMatch
        XCTAssertTrue(waiting.waitForExistence(timeout: 8))
        app.buttons["chat.conversations.filter"].tap()
        app.buttons.matching(NSPredicate(format: "label CONTAINS %@", chinese ? "等待你回应" : "Needs your response")).firstMatch.tap()
        let reset = app.buttons["chat.conversations.filter.clear"]
        XCTAssertTrue(reset.waitForExistence(timeout: 5))
        XCTAssertTrue(waiting.waitForExistence(timeout: 5))
        saveEvidenceScreenshot("ios-question-directory.png")
        reset.tap()
        app.buttons["chat.conversations.new"].tap()
        let composer = app.textViews["chat.composer.input"]
        XCTAssertTrue(composer.waitForExistence(timeout: 8))
        XCTAssertFalse(field.exists)
        XCTAssertNotEqual(composer.value as? String, answer)
        back.tap()
        XCTAssertTrue(original.waitForExistence(timeout: 8))
        original.tap()
        guard field.waitForExistence(timeout: 10) else {
            saveEvidenceScreenshot("ios-question-reopen-failure.png")
            XCTFail("The pending question disappeared on return to its conversation.")
            return
        }
        saveEvidenceScreenshot("ios-question-restored.png")
        XCTAssertEqual(field.value as? String, answer)
        XCTAssertTrue(submit.isEnabled)
        XCTAssertTrue(activity.waitForExistence(timeout: 8), app.debugDescription)
        activity.tap()
        XCTAssertTrue(toolPayload("arguments", in: app).waitForExistence(timeout: 6), app.debugDescription)
        let firstInput = toolPayload("arguments", in: app).identifier
        XCTAssertEqual(toolRows(in: app).count, 0)
        saveEvidenceScreenshot("ios-question-activity.png")
        submit.tap()
        if let secondAnswer {
            // Fast hosts can replace the first card without ever leaving an
            // empty frame. Identify the new question by its own option.
            let secondOption = app.buttons.matching(NSPredicate(
                format: "identifier BEGINSWITH 'chat.v2.question.option.' AND label == %@", secondAnswer
            )).firstMatch
            XCTAssertTrue(secondOption.waitForExistence(timeout: 40), app.debugDescription)
            XCTAssertTrue(field.exists)
            XCTAssertNotEqual(field.value as? String, answer)
            XCTAssertFalse(submit.isEnabled)
            XCTAssertTrue(activity.exists)
            XCTAssertEqual(toolRows(in: app).count, 2)
            XCTAssertTrue(app.descendants(matching: .any)[firstInput].exists)
            saveEvidenceScreenshot("ios-question-second.png")
            field.tap()
            field.typeText(secondAnswer)
            submit.tap()
        }
        XCTAssertTrue(field.waitForNonExistence(timeout: 15), app.debugDescription)
    }

    func testPairedHostReplySurvivesReopeningConversation() throws {
        let env = ProcessInfo.processInfo.environment
        guard let port = env["NOLA_UI_TEST_HOST_PORT"].flatMap(UInt16.init),
              let token = env["NOLA_UI_TEST_HOST_TOKEN"], let identity = env["NOLA_UI_TEST_HOST_ID"] else {
            throw XCTSkip("Requires an isolated loopback Host with the test upstream")
        }
        continueAfterFailure = false
        let app = XCUIApplication()
        defer { app.terminate() }
        let chinese = env["NOLA_UI_TEST_HOST_LANGUAGE"] == "zh-Hans"
        let cautious = chinese ? "谨慎" : "Cautious"
        app.launchArguments = ["-ui-testing", "-ui-testing-real-chat-host", "-AppleLanguages",
                               chinese ? "(zh-Hans)" : "(en)", "-AppleLocale", chinese ? "zh_CN" : "en_US"]
        if let appearance = env["NOLA_IOS_VISUAL_APPEARANCE"], ["light", "dark"].contains(appearance) {
            app.launchArguments += ["-nola.appearance", appearance]
        }
        app.launchEnvironment = ["NOLA_UI_TEST_RUN_ID": UUID().uuidString,
            "NOLA_REAL_WEB_AGENT_HOST_URL": "http://127.0.0.1:\(port)",
            "NOLA_REAL_WEB_AGENT_HOST_TOKEN": token, "NOLA_REAL_WEB_AGENT_HOST_ID": identity]
        app.launch()
        app.buttons["chat.conversations.new"].tap()
        let composer = app.textViews["chat.composer.input"]
        XCTAssertTrue(composer.waitForExistence(timeout: 8))
        if env["NOLA_UI_TEST_QUESTION_ANSWER"] != nil {
            selectCautiousPermissions(in: app, title: cautious)
        }
        composer.tap()
        let expertPrompt = env["NOLA_UI_TEST_EXPERT_PROMPT"]
        let expected = try expertPrompt.map { _ in try XCTUnwrap(env["NOLA_UI_TEST_EXPERT_RESULT"]) } ?? "PAIRED_OK"
        let prompt = expertPrompt ?? "Tell me a fact about the Moon."
        composer.typeText(prompt)
        app.buttons["chat.composer.send"].tap()
        let secondAnswer = env["NOLA_UI_TEST_SECOND_ANSWER"]
        if let answer = env["NOLA_UI_TEST_QUESTION_ANSWER"] {
            answerLiveQuestionAfterSwitchingConversations(in: app, answer: answer, secondAnswer: secondAnswer, chinese: chinese)
        }
        // Selectable Markdown is a TextView. Scope assertions to the answer so
        // neither the user's prompt nor a tool option can satisfy the check.
        let answers = app.otherElements.matching(identifier: "chat.assistant.answer").descendants(matching: .any)
        func answerContaining(_ text: String) -> XCUIElement {
            answers.matching(NSPredicate(format: "label CONTAINS %@ OR value CONTAINS %@", text, text)).firstMatch
        }
        // A surface-only answer may have no visible Markdown at all.
        let surfaceAction = env["NOLA_UI_TEST_SURFACE_ACTION"].map { actionTitle in
            app.buttons.matching(NSPredicate(
                format: "identifier BEGINSWITH 'a2ui.action.' AND label CONTAINS %@", actionTitle
            )).firstMatch
        }
        let reply = surfaceAction ?? answerContaining(expected)
        guard reply.waitForExistence(timeout: expertPrompt == nil ? 20 : 150) else {
            saveEvidenceScreenshot("ios-host-reply-failure.png")
            XCTFail(app.debugDescription); return
        }
        let stop = app.buttons.matching(identifier: "chat.composer.send").matching(NSPredicate(format: "label == %@", chinese ? "中止生成" : "Stop generation")).firstMatch
        XCTAssertEqual(XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: NSPredicate(format: "exists == false"), object: stop)], timeout: 12), .completed)
        if let action = surfaceAction {
            XCTAssertTrue(action.isHittable)
            saveEvidenceScreenshot("ios-host-surface.png")
        }
        if env["NOLA_UI_TEST_QUESTION_ANSWER"] != nil {
            // The same activity must remain open after the first answer text
            // and after the host seals the turn. A fresh visit can start closed.
            saveEvidenceScreenshot("ios-question-activity-answered.png")
            XCTAssertEqual(app.buttons.matching(identifier: "chat.execution.process.toggle").count, 1)
            XCTAssertTrue(toolPayload("arguments", in: app).waitForExistence(timeout: 5), app.debugDescription)
            XCTAssertEqual(toolRows(in: app).count, secondAnswer == nil ? 0 : 2)
        }
        app.buttons["chat.navigation.back"].tap()
        let row = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'chat.conversation.'")).firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 5))
        row.tap()
        guard reply.waitForExistence(timeout: 8) else {
            saveEvidenceScreenshot("ios-host-reopen-failure.png")
            XCTFail(app.debugDescription)
            return
        }
        if surfaceAction != nil {
            // UIKit normalizes whitespace in the accessibility label of a
            // multi-line text view. Verify every word in the original order.
            func words(_ text: String) -> [Substring] { text.split(whereSeparator: \.isWhitespace) }
            XCTAssertTrue(app.textViews.allElementsBoundByIndex.contains {
                words($0.label) == words(prompt) || words($0.value as? String ?? "") == words(prompt)
            }, app.debugDescription)
        } else {
            XCTAssertTrue(app.descendants(matching: .any).matching(NSPredicate(format: "label == %@", prompt)).firstMatch.exists)
        }
        if env["NOLA_UI_TEST_QUESTION_ANSWER"] != nil {
            XCTAssertTrue(permissionButton(in: app, title: cautious).waitForExistence(timeout: 5))
            let activity = app.buttons["chat.execution.process.toggle"]
            XCTAssertTrue(activity.waitForExistence(timeout: 5))
            let output = toolPayload("result", in: app)
            if !output.exists && !toolPayload("arguments", in: app).exists { activity.tap() }
            if secondAnswer != nil, !output.exists && !toolPayload("arguments", in: app).exists {
                let first = toolRows(in: app).firstMatch
                XCTAssertTrue(first.waitForExistence(timeout: 5))
                first.tap()
            }
            if !output.exists, app.buttons["chat.tool.payload.output"].exists {
                app.buttons["chat.tool.payload.output"].tap()
            }
            XCTAssertTrue(output.waitForExistence(timeout: 5), app.debugDescription)
            XCTAssertEqual(toolRows(in: app).count, secondAnswer == nil ? 0 : 2)
            saveEvidenceScreenshot("ios-question-tool-details.png")
            activity.tap()
            XCTAssertTrue(output.waitForNonExistence(timeout: 5))
        }
        if let product = env["NOLA_UI_TEST_EXPERT_PRODUCT"], let value = Int(product) {
            let grouped = value.formatted(.number.locale(Locale(identifier: "en_US")))
            XCTAssertTrue(answerContaining(product).exists || answerContaining(grouped).exists)
        }
        for identifier in ["chat.host_workspace.pill", "chat.host_model.pill"] {
            let button = app.buttons[identifier]
            if identifier == "chat.host_model.pill", !button.exists {
                app.buttons["chat.topbar.modelPicker"].tap()
            }
            XCTAssertTrue(button.isHittable)
            XCTAssertTrue(app.frame.contains(button.frame))
            XCTAssertGreaterThanOrEqual(button.frame.height, 44)
            button.tap()
            let tabID = identifier == "chat.host_workspace.pill" ? "workspace" : "models"
            let tab = app.buttons["chat.host_sheet.tab." + tabID]
            XCTAssertTrue(tab.waitForExistence(timeout: 5))
            XCTAssertTrue(tab.isSelected)
            app.buttons[chinese ? "关闭" : "Close"].tap()
        }
        saveEvidenceScreenshot("ios-host-sealed-reply.png")
        if let recoveryMarker = env["NOLA_UI_TEST_RECOVERY_RESULT"] {
            composer.tap()
            composer.typeText("Have LedgerReader open retired.txt first. If that fails, use the exact IOS receipt from the previous turn as a filename with .txt appended. Return the new receipt from that file.")
            app.buttons["chat.composer.send"].tap()
            XCTAssertTrue(stop.waitForExistence(timeout: 8))
            app.buttons["chat.navigation.back"].tap()
            XCTAssertTrue(row.waitForExistence(timeout: 5))
            row.tap()
            let recovered = answerContaining(recoveryMarker)
            guard recovered.waitForExistence(timeout: 150) else {
                saveEvidenceScreenshot("ios-host-recovery-failure.png")
                XCTFail(app.debugDescription)
                return
            }
            XCTAssertEqual(XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: NSPredicate(format: "exists == false"), object: stop)], timeout: 30), .completed)
            saveEvidenceScreenshot("ios-host-recovered.png")
            composer.tap()
            composer.typeText("Without invoking another expert, reply on one line starting with FINAL and include the first file receipt, the recovery receipt and the numerical product you already verified.")
            app.buttons["chat.composer.send"].tap()
            let final = answers.matching(NSPredicate(format: "label CONTAINS %@ AND label CONTAINS %@ AND label CONTAINS %@", "FINAL", expected, recoveryMarker)).firstMatch
            guard final.waitForExistence(timeout: 90) else {
                saveEvidenceScreenshot("ios-host-final-failure.png")
                XCTFail(app.debugDescription)
                return
            }
            saveEvidenceScreenshot("ios-host-final.png")
        }
        if expertPrompt != nil { return }
        let png = UIGraphicsImageRenderer(size: CGSize(width: 12, height: 12)).pngData { context in
            UIColor.green.setFill()
            context.fill(CGRect(x: 0, y: 0, width: 12, height: 12))
        }
        UIPasteboard.general.setItems([["public.png": png]],
            options: [.localOnly: true, .expirationDate: Date().addingTimeInterval(60)])
        composer.tap()
        composer.typeKey("v", modifierFlags: .command)
        composer.typeText("Describe this image.")
        app.buttons["chat.composer.send"].tap()
        let imageReply = answerContaining("ATTACHED_OK")
        guard imageReply.waitForExistence(timeout: 20) else {
            saveEvidenceScreenshot("ios-host-image-failure.png")
            XCTFail(app.debugDescription); return
        }
        XCTAssertEqual(XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: NSPredicate(format: "exists == false"), object: stop)], timeout: 12), .completed)
        saveEvidenceScreenshot("ios-host-sealed-attachment.png")

    }

    func testRealModelSetupChatAndAllTabs() throws {
        let config = try loadRealLLMConfig()
        continueAfterFailure = false

        let app = XCUIApplication()
        let runID = "ios-real-e2e-\(UUID().uuidString)"
        let root = URL(fileURLWithPath: "/tmp").appendingPathComponent(runID, isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        let database = root.appendingPathComponent("workflow.db")
        defer {
            app.terminate()
            try? FileManager.default.removeItem(at: root)
        }
        app.launchArguments = ["-ui-testing", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launchEnvironment["NOLA_UI_TEST_RUN_ID"] = runID
        app.launchEnvironment["NOLA_REAL_IOS_UI_DATABASE_PATH"] = database.path
        app.launch()

        // 1. Open Settings -> Models and configure the real model
        tapRootTab("settings", in: app)
        let modelsButton = app.buttons["settings.models"]
        XCTAssertTrue(modelsButton.waitForExistence(timeout: 10))
        for _ in 0..<4 where !modelsButton.isHittable { app.swipeUp() }
        modelsButton.tap()

        let endpointField = app.textFields["model.setup.endpoint"]
        XCTAssertTrue(endpointField.waitForExistence(timeout: 8))
        endpointField.tap()
        endpointField.typeText(config.endpoint)

        let keyField = app.secureTextFields["model.setup.key"]
        if !config.apiKey.isEmpty && keyField.waitForExistence(timeout: 3) {
            pasteSecret(config.apiKey, into: keyField, in: app)
        }

        let modelField = app.textFields["model.setup.modelID"]
        XCTAssertTrue(modelField.waitForExistence(timeout: 5))
        modelField.tap()
        modelField.typeText(config.model + "\n")

        if config.wire == "responses" {
            let advanced = app.buttons["Advanced settings"].firstMatch
            for _ in 0..<5 where !advanced.isHittable { app.swipeUp() }
            XCTAssertTrue(advanced.isHittable)
            advanced.tap()
            let picker = app.buttons["model.setup.protocol"]
            for _ in 0..<5 where !picker.isHittable { app.swipeUp() }
            XCTAssertTrue(picker.isHittable)
            picker.tap()
            app.buttons["Responses"].firstMatch.tap()
        }
        let saveButton = app.buttons["model.setup.save"]
        for _ in 0..<5 where !saveButton.isHittable { app.swipeUp() }
        XCTAssertTrue(saveButton.isEnabled, "Model setup Save button must be enabled")
        saveButton.tap()
        let saved = app.staticTexts["Saved and set as default · not tested"]
        if !saved.waitForExistence(timeout: 12) {
            saveEvidenceScreenshot("ios-model-save-failure.png")
            let error = app.staticTexts["model.setup.error"]
            XCTFail(error.exists ? error.label : "Configured real model did not confirm save")
            return
        }
        saveEvidenceScreenshot("ios-01-models.png")

        if app.navigationBars.buttons.element(boundBy: 0).exists {
            app.navigationBars.buttons.element(boundBy: 0).tap()
        }

        if let sourceURL = config.sampleSourceURL {
            tapRootTab("information", in: app)
            app.buttons["information.sources"].tap()
            let add = app.buttons["Add source"].firstMatch
            for _ in 0..<9 where !add.isHittable { app.swipeUp() }
            XCTAssertTrue(add.isHittable)
            add.tap()
            let name = app.textFields["data.center.editor.name"]
            name.tap()
            name.typeText("Sample bulletin")
            let url = app.textFields["data.center.editor.url"]
            url.tap()
            url.typeText(sourceURL)
            let validate = app.buttons["data.center.editor.validate"]
            for _ in 0..<6 where !validate.isHittable { app.swipeUp() }
            validate.tap()
            let save = app.buttons["data.center.editor.save"]
            let ready = XCTNSPredicateExpectation(predicate: NSPredicate(format: "enabled == true"), object: save)
            XCTAssertEqual(XCTWaiter.wait(for: [ready], timeout: 20), .completed)
            save.tap()
        }

        // 2. Navigate to Chat, create new conversation, send real prompt, wait up to 90s for real reply
        tapRootTab("chat", in: app)
        let newChat = app.buttons["chat.conversations.new"]
        XCTAssertTrue(newChat.waitForExistence(timeout: 10))
        newChat.tap()

        func assistantText(containing marker: String) -> XCUIElement {
            app.otherElements.matching(identifier: "chat.assistant.bubble")
                .descendants(matching: .any)
                .matching(NSPredicate(format: "label CONTAINS %@ OR value CONTAINS %@", marker, marker)).firstMatch
        }

        if config.verifySearchAccess {
            let web = app.switches["chat.access.web"]
            let close = app.buttons["Close"]
            let input = app.textViews["chat.composer.input"]
            let send = app.buttons["chat.composer.send"]
            func ask(_ prompt: String, marker: String) {
                input.tap()
                input.typeText(prompt)
                send.tap()
                let answer = assistantText(containing: marker)
                XCTAssertTrue(answer.waitForExistence(timeout: 100))
                XCTAssertTrue(app.buttons.matching(identifier: "chat.composer.send").matching(NSPredicate(format: "label == %@", "Send")).firstMatch.waitForExistence(timeout: 20))
            }
            if let expected = config.syntheticHealthAverage {
                // This opt-in fixture is provided only for a fresh simulator seeded with synthetic steps.
                ask("Reply only HEALTH_BASELINE_OK.", marker: "HEALTH_BASELINE_OK")
                openConversationAccess(in: app)
                let health = app.switches["chat.access.source.system:health"]
                for _ in 0..<4 where !health.isHittable { app.swipeUp() }
                XCTAssertEqual(health.value as? String, "0")
                health.tap()
                grantHealthStepsIfPresented(in: app)
                let enabled = XCTNSPredicateExpectation(predicate: NSPredicate(format: "value == %@", "1"), object: health)
                XCTAssertEqual(XCTWaiter.wait(for: [enabled], timeout: 15), .completed)
                saveEvidenceScreenshot("ios-synthetic-health-enabled.png")
                close.tap()
                ask("Read the connected Health source. Report my seven-day daily average steps as digits without separators.", marker: String(expected))
                saveEvidenceScreenshot("ios-synthetic-health-model-average.png")
                openConversationAccess(in: app)
                for _ in 0..<4 where !health.isHittable { app.swipeUp() }
                health.tap()
                XCTAssertEqual(health.value as? String, "0")
                close.tap()
                ask("Check only the current attached data sources. If Health is no longer included, reply HEALTH_REVOKED_OK even if earlier messages contain a previous reading.", marker: "HEALTH_REVOKED_OK")
                saveEvidenceScreenshot("ios-synthetic-health-revoked.png")
                return
            }
            input.tap()
            input.typeText("Access audit. ")
            openConversationAccess(in: app)
            XCTAssertTrue(web.waitForExistence(timeout: 8))
            XCTAssertEqual(web.value as? String, "1")
            let sample = app.switches.matching(NSPredicate(format: "label == %@", "Sample bulletin")).firstMatch
            if config.sampleSourceURL != nil {
                for _ in 0..<4 where !sample.isHittable { app.swipeUp() }
                XCTAssertEqual(sample.value as? String, "0")
                sample.tap()
                XCTAssertEqual(sample.value as? String, "1")
            }
            saveEvidenceScreenshot("ios-access-default.png")
            close.tap()
            XCTAssertTrue((input.value as? String)?.contains("Access audit.") == true)
            ask("Who won the 2024 CCF International AIOps Challenge? Please check online and include the source. End with WEB_LOOKUP_OK.", marker: "WEB_LOOKUP_OK")
            func completedWebCallCount() throws -> Int {
                var connection: OpaquePointer?
                guard sqlite3_open_v2(database.path, &connection, SQLITE_OPEN_READONLY, nil) == SQLITE_OK else {
                    sqlite3_close(connection)
                    throw NSError(domain: "NolaUITests.WebToolEvidence", code: 1)
                }
                defer { sqlite3_close(connection) }
                var statement: OpaquePointer?
                let query = """
                    SELECT count(*) FROM module_records WHERE kind = 'assistant_journal_part'
                    AND json_extract(json, '$.metadata.kind') = 'tool'
                    AND json_extract(json, '$.metadata.data.capability_id') IN ('web_search', 'web_fetch')
                    AND json_extract(json, '$.metadata.data.state') = 'completed'
                    """
                guard sqlite3_prepare_v2(connection, query, -1, &statement, nil) == SQLITE_OK else {
                    throw NSError(domain: "NolaUITests.WebToolEvidence", code: 2)
                }
                defer { sqlite3_finalize(statement) }
                guard sqlite3_step(statement) == SQLITE_ROW else {
                    throw NSError(domain: "NolaUITests.WebToolEvidence", code: 3)
                }
                return Int(sqlite3_column_int64(statement, 0))
            }
            let completedWhileAllowed = try completedWebCallCount()
            XCTAssertGreaterThan(completedWhileAllowed, 0, "A reply marker alone cannot prove that online lookup ran")
            saveEvidenceScreenshot("ios-access-web-reply.png")
            openConversationAccess(in: app)
            if config.sampleSourceURL != nil {
                for _ in 0..<4 where !sample.isHittable { app.swipeUp() }
                sample.tap()
                XCTAssertEqual(sample.value as? String, "0")
                for _ in 0..<4 where !web.isHittable { app.swipeDown() }
            }
            web.tap()
            XCTAssertEqual(web.value as? String, "0")
            saveEvidenceScreenshot("ios-access-web-off.png")
            close.tap()
            ask("Can you check online again? If this conversation does not allow browsing now, reply only WEB_UNAVAILABLE_OK.", marker: "WEB_UNAVAILABLE_OK")
            XCTAssertEqual(try completedWebCallCount(), completedWhileAllowed, "Disabling Web must take effect on the next turn")
            saveEvidenceScreenshot("ios-access-blocked-reply.png")
            app.buttons["chat.navigation.back"].tap()
            newChat.tap()
            openConversationAccess(in: app)
            XCTAssertTrue(web.waitForExistence(timeout: 8))
            XCTAssertEqual(web.value as? String, "1")
            saveEvidenceScreenshot("ios-access-second-chat.png")
            return
        }

        let conversationTitle = app.buttons["chat.topbar.modelPicker"]

        let input = app.textViews["chat.composer.input"]
        XCTAssertTrue(input.waitForExistence(timeout: 10))
        input.tap()
        input.typeText("回答 1+1，然后逐行列出 1 到 24 的平方，每项单独一段。最后另起一段写 OK_IOS_REAL_MODEL。不要调用工具。")

        let sendButton = app.buttons["chat.composer.send"]
        XCTAssertTrue(sendButton.waitForExistence(timeout: 5))
        sendButton.tap()

        func waitForIdle(file: StaticString = #filePath, line: UInt = #line) {
            let ready = XCTNSPredicateExpectation(
                predicate: NSPredicate(format: "exists == true AND label != %@", "Stop generation"), object: sendButton
            )
            XCTAssertEqual(XCTWaiter.wait(for: [ready], timeout: 30), .completed, file: file, line: line)
        }
        XCTAssertTrue(assistantText(containing: "OK_IOS_REAL_MODEL").waitForExistence(timeout: 90))
        waitForIdle()
        let timeline = app.scrollViews["chat.timeline.viewport"].firstMatch
        XCTAssertLessThan(input.frame.minY - timeline.frame.maxY, 48)
        let latest = app.buttons["chat.scroll.latest"]
        timeline.swipeDown()
        XCTAssertTrue(latest.waitForExistence(timeout: 5))
        XCTAssertLessThan(abs(input.frame.minY - latest.frame.maxY), 60)
        saveEvidenceScreenshot("ios-chat-reading-history.png")
        latest.tap()
        XCTAssertTrue(latest.waitForNonExistence(timeout: 5))
        saveEvidenceScreenshot("ios-02-chat-real-reply.png")
        let editButtons = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH %@", "chat.message.edit."))
        let originalHeader = conversationTitle.label
        XCTAssertTrue(originalHeader.contains("1+1"), "A new conversation must be named from the first message")
        let originalEditID = editButtons.firstMatch.identifier
        XCTAssertFalse(originalEditID.isEmpty)
        let back = app.buttons["chat.navigation.back"]
        let conversationRows = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH %@", "chat.conversation."))

        // Stop an actual streaming reply, then submit again on the same conversation.
        input.tap()
        input.typeText("Write a long story with 80 paragraphs. Start with IOS_STOP_TEST.")
        sendButton.tap()
        let stop = app.buttons.matching(identifier: "chat.composer.send")
            .matching(NSPredicate(format: "label == %@", "Stop generation")).firstMatch
        XCTAssertTrue(stop.waitForExistence(timeout: 15))
        XCTAssertTrue(assistantText(containing: "IOS_STOP_TEST").waitForExistence(timeout: 60))
        app.terminate()
        app.launch()
        if !back.exists {
            tapRootTab("chat", in: app)
            conversationRows.firstMatch.tap()
        }
        XCTAssertEqual(conversationTitle.label, originalHeader)
        var sentAfterRecovery = false
        if stop.exists {
            stop.tap()
        } else {
            input.tap()
            input.typeText("Reply only OK_IOS_AFTER_STOP.")
            sendButton.tap()
            let alert = app.alerts["Previous task still active"]
            if alert.waitForExistence(timeout: 5) {
                saveEvidenceScreenshot("ios-recovery-draft.png")
                alert.buttons["Stop generation"].tap()
                XCTAssertEqual(input.value as? String, "Reply only OK_IOS_AFTER_STOP.")
            } else {
                // Core can finalize the interrupted run before the conversation reopens.
                XCTAssertTrue(assistantText(containing: "OK_IOS_AFTER_STOP").waitForExistence(timeout: 60))
                waitForIdle()
                sentAfterRecovery = true
            }
        }
        back.tap()
        let originalRow = conversationRows.firstMatch
        XCTAssertTrue(originalRow.waitForExistence(timeout: 10))
        let conversationID = originalRow.identifier
        tapRootTab("activity", in: app)
        XCTAssertTrue(app.buttons["activity.plans"].waitForExistence(timeout: 8))
        tapRootTab("chat", in: app)
        app.buttons[conversationID].tap()
        waitForIdle()
        saveEvidenceScreenshot("ios-stop-reopen.png")
        if !sentAfterRecovery {
            input.tap()
            if input.value as? String != "Reply only OK_IOS_AFTER_STOP." { input.typeText("Reply only OK_IOS_AFTER_STOP.") }
            sendButton.tap()
        }
        XCTAssertTrue(assistantText(containing: "OK_IOS_AFTER_STOP").waitForExistence(timeout: 60))
        waitForIdle()
        XCTAssertTrue(assistantText(containing: "IOS_STOP_TEST").exists, "Stopping a recovered turn must preserve its streamed reply")
        saveEvidenceScreenshot("ios-chat-after-stop.png")

        // Editing the first user message must remove both later turns and preserve the conversation.
        let originalEdit = app.buttons[originalEditID]
        for _ in 0..<6 {
            let visibleTop = max(back.frame.maxY, timeline.frame.minY) + 12
            if originalEdit.exists && originalEdit.isHittable &&
                originalEdit.frame.minY > visibleTop && originalEdit.frame.maxY < input.frame.minY { break }
            let from = timeline.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.2))
            let to = timeline.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.85))
            from.press(forDuration: 0.1, thenDragTo: to, withVelocity: .slow, thenHoldForDuration: 0.3)
        }
        XCTAssertTrue(originalEdit.isHittable)
        XCTAssertTrue(originalEdit.isEnabled)
        saveEvidenceScreenshot("ios-edit-target.png")
        originalEdit.tap()
        let editor = app.textViews["chat.message.editor"]
        XCTAssertTrue(editor.waitForExistence(timeout: 8))
        let originalText = editor.coordinate(withNormalizedOffset: CGVector(dx: 0.18, dy: 0.12))
        originalText.tap()
        originalText.press(forDuration: 1.0)
        saveEvidenceScreenshot("ios-edit-touch-menu.png")
        func selectionAction(_ title: String) -> XCUIElement {
            let menu = app.menuItems[title].firstMatch
            return menu.exists ? menu : app.buttons[title].firstMatch
        }
        let selectAll = selectionAction("Select All")
        if !selectAll.exists, selectionAction("Select").exists { selectionAction("Select").tap() }
        if !selectAll.exists, selectionAction("Show more items").exists { selectionAction("Show more items").tap() }
        XCTAssertTrue(selectionAction("Select All").waitForExistence(timeout: 5))
        saveEvidenceScreenshot("ios-edit-original-open.png")
        selectionAction("Select All").tap()
        app.typeText("Reply only OK_IOS_EDITED_ROOT.")
        XCTAssertEqual((editor.value as? String)?.lowercased(), "reply only ok_ios_edited_root.")
        let saveEdit = app.buttons["chat.message.editor.save"]
        XCTAssertTrue(saveEdit.isEnabled)
        saveEdit.tap()
        XCTAssertTrue(assistantText(containing: "OK_IOS_EDITED_ROOT").waitForExistence(timeout: 90))
        waitForIdle()
        saveEvidenceScreenshot("ios-edited-root.png")

        app.terminate()
        app.launch()
        if back.exists { back.tap() }
        tapRootTab("chat", in: app)
        let row = app.buttons[conversationID]
        XCTAssertTrue(row.waitForExistence(timeout: 10))
        row.tap()
        XCTAssertTrue(assistantText(containing: "OK_IOS_EDITED_ROOT").waitForExistence(timeout: 15))
        XCTAssertFalse(assistantText(containing: "OK_IOS_REAL_MODEL").exists)
        XCTAssertFalse(assistantText(containing: "OK_IOS_AFTER_STOP").exists)
        XCTAssertEqual(editButtons.count, 1)
        XCTAssertEqual(conversationTitle.label, originalHeader, "Editing the first turn must preserve the existing conversation title")
        saveEvidenceScreenshot("ios-edited-root-relaunched.png")

        // Return to conversation list before traversing tabs
        if back.exists {
            back.tap()
        } else {
            app.navigationBars.buttons.element(boundBy: 0).tap()
        }
        XCTAssertTrue(newChat.waitForExistence(timeout: 8))

        // 3. Activity tab
        tapRootTab("activity", in: app)
        XCTAssertTrue(app.buttons["activity.plans"].waitForExistence(timeout: 8))
        saveEvidenceScreenshot("ios-03-activity.png")

        // 4. Library / Information tab + Memory subpage check
        tapRootTab("information", in: app)
        let knowledge = app.buttons["information.knowledge"]
        XCTAssertTrue(knowledge.waitForExistence(timeout: 8))
        saveEvidenceScreenshot("ios-04-library.png")
        let memoryEntry = app.buttons["information.memory"]
        if memoryEntry.exists && memoryEntry.isHittable {
            memoryEntry.tap()
            RunLoop.current.run(until: Date().addingTimeInterval(0.6))
            if app.navigationBars.buttons.element(boundBy: 0).exists {
                app.navigationBars.buttons.element(boundBy: 0).tap()
            }
        }

        // 5. Settings tab + Capabilities (Skills) & Experts subpages
        tapRootTab("settings", in: app)
        XCTAssertTrue(app.buttons["settings.category.general"].waitForExistence(timeout: 8))
        saveEvidenceScreenshot("ios-05-settings.png")

        for subpageID in ["settings.category.agent", "settings.category.agents"] {
            let row = app.buttons[subpageID]
            if row.exists && row.isHittable {
                row.tap()
                RunLoop.current.run(until: Date().addingTimeInterval(0.6))
                if app.navigationBars.buttons.element(boundBy: 0).exists {
                    app.navigationBars.buttons.element(boundBy: 0).tap()
                }
            }
        }
    }

    // MARK: - Navigation & secret-safe paste helpers

    private func rootTabButton(_ tab: String, in app: XCUIApplication) -> XCUIElement {
        let compact = app.buttons["main.tab.\(tab)"].firstMatch
        if compact.exists { return compact }
        let byID = app.buttons.matching(identifier: "tab.\(tab)").firstMatch
        if byID.exists { return byID }
        let titles: [String: [String]] = [
            "chat": ["Chat", "对话"],
            "activity": ["Activity", "活动", "动态"],
            "information": ["Library", "Information", "资料", "资料库", "信息"],
            "settings": ["Settings", "设置"],
        ]
        for title in titles[tab] ?? [] {
            let tabBarButton = app.tabBars.buttons[title].firstMatch
            if tabBarButton.exists { return tabBarButton }
        }
        return compact
    }

    private func grantHealthStepsIfPresented(in app: XCUIApplication) {
        let allow = app.buttons["UIA.Health.Allow.Button"].firstMatch
        let steps = app.switches.matching(NSPredicate(format: "label IN %@", ["Steps", "步数", "步數"])).firstMatch
        guard steps.waitForExistence(timeout: 6) || allow.exists else { return }
        if steps.exists, steps.value as? String == "0" { steps.tap() }
        saveEvidenceScreenshot("ios-conversation-health-system-permission.png")
        for _ in 0..<6 {
            if allow.exists && allow.isHittable { break }
            app.swipeUp()
        }
        XCTAssertTrue(allow.isHittable)
        allow.tap()
        let recent = app.staticTexts.matching(NSPredicate(format: "label CONTAINS[c] %@ OR label CONTAINS %@ OR label CONTAINS %@", "30 days", "过去30天", "過去30天")).firstMatch
        if !recent.waitForExistence(timeout: 2), allow.exists, allow.isHittable { allow.tap() }
        if recent.waitForExistence(timeout: 3) {
            recent.tap()
            saveEvidenceScreenshot("ios-health-permission-confirmation.png")
            app.buttons.matching(NSPredicate(format: "label IN %@", ["Allow", "允许", "允許"])).firstMatch.tap()
        }
    }

    private func openConversationAccess(in app: XCUIApplication, file: StaticString = #filePath, line: UInt = #line) {
        let more = app.buttons["chat.topbar.more"]
        XCTAssertTrue(more.waitForExistence(timeout: 5), file: file, line: line)
        more.tap()
        let access = app.buttons["chat.access.open"]
        XCTAssertTrue(access.waitForExistence(timeout: 5), file: file, line: line)
        access.tap()
    }

    private func tapRootTab(_ tab: String, in app: XCUIApplication, timeout: TimeInterval = 10) {
        let deadline = Date().addingTimeInterval(timeout)
        repeat {
            let button = rootTabButton(tab, in: app)
            if button.exists && button.isHittable {
                button.tap()
                return
            }
            RunLoop.current.run(until: Date().addingTimeInterval(0.15))
        } while Date() < deadline
        let fallback = rootTabButton(tab, in: app)
        XCTAssertTrue(fallback.exists, "Missing root tab \(tab)")
        fallback.tap()
    }

    /// Pastes credentials via UIPasteboard so XCTest never logs the secret as a typeText argument.
    private func pasteSecret(_ secret: String, into field: XCUIElement, in app: XCUIApplication) {
        UIPasteboard.general.string = secret
        defer { UIPasteboard.general.items = [] }
        field.tap()
        field.press(forDuration: 1.0)
        let pasteItem = app.menuItems["Paste"].firstMatch
        let pasteButton = app.buttons["Paste"].firstMatch
        if pasteItem.waitForExistence(timeout: 3) {
            pasteItem.tap()
        } else if pasteButton.waitForExistence(timeout: 3) {
            pasteButton.tap()
        }
        let allowPaste = app.buttons["Allow Paste"]
        if allowPaste.waitForExistence(timeout: 1) {
            allowPaste.tap()
        }
    }

    /// Real-app visual walkthrough across all iOS root tabs + Chat composer geometry assertion.
    @MainActor
    func testAllPagesVisualWalkthroughAndComposerGeometry() throws {
        let env = ProcessInfo.processInfo.environment
        let outDir = env["NOLA_IOS_VISUAL_AUDIT_DIR"] ?? ""
        let mode = env["NOLA_IOS_VISUAL_APPEARANCE"] ?? "light"

        func saveShot(_ name: String) {
            guard !outDir.isEmpty else { return }
            let dirURL = URL(fileURLWithPath: outDir, isDirectory: true)
            try? FileManager.default.createDirectory(at: dirURL, withIntermediateDirectories: true)
            let data = XCUIScreen.main.screenshot().pngRepresentation
            try? data.write(to: dirURL.appendingPathComponent("ios_\(name)_\(mode).png"), options: .atomic)
        }

        let app = XCUIApplication()
        app.launchEnvironment["NOLA_UI_TEST_RUN_ID"] = "first-chat-" + UUID().uuidString
        app.launchArguments += [
            "-ui-testing",
            "-hasCompletedOnboarding", "YES",
            "-onboarding.guide.version", "3",
        ]
        app.launch()
        RunLoop.current.run(until: Date().addingTimeInterval(1.5))

        // Tap the padded trailing side. A regular element tap can silently hit only the text.
        func checkMenuField(_ element: XCUIElement, _ shot: String) {
            guard element.waitForExistence(timeout: 5) else {
                XCTFail("Missing menu field for \(shot)")
                return
            }
            if !element.isHittable || element.frame.midY > app.frame.height * 0.89 { app.swipeUp() }
            XCTAssertTrue(element.wait(for: \.isHittable, toEqual: true, timeout: 4))
            XCTAssertTrue(element.wait(for: \.isEnabled, toEqual: true, timeout: 4))
            XCTAssertGreaterThanOrEqual(element.frame.height, 44)
            XCTAssertGreaterThan(element.frame.width, app.frame.width * 0.65)
            guard let current = element.value as? String, !current.isEmpty else {
                return XCTFail("The \(shot) field must announce its selected value")
            }
            // iOS exposes inline picker options as buttons inside a collection view.
            let option = app.buttons.matching(NSPredicate(format: "label == %@", current)).firstMatch
            XCTAssertFalse(option.exists)
            element.coordinate(withNormalizedOffset: CGVector(dx: 0.86, dy: 0.5)).tap()
            guard option.waitForExistence(timeout: 4), option.isHittable else {
                saveShot(shot + "_failed")
                return XCTFail("Tapping the trailing area must expose the selected \(shot) option")
            }
            saveShot(shot)
            option.tap()
            XCTAssertTrue(option.waitForNonExistence(timeout: 3))
            XCTAssertEqual(element.value as? String, current)
        }

        // 1. Conversations list
        saveShot("conversations")

        // 2. Activity tab
        tapRootTab("activity", in: app, timeout: 8)
        RunLoop.current.run(until: Date().addingTimeInterval(0.8))
        saveShot("activity")
        for segment in ["running", "automation", "all"] {
            let tab = app.buttons["activity.source." + segment]
            XCTAssertTrue(tab.waitForExistence(timeout: 5))
            tab.tap()
            XCTAssertTrue(tab.wait(for: \.isSelected, toEqual: true, timeout: 5))
            if segment == "automation" {
                XCTAssertTrue(app.buttons["activity.empty.automations"].waitForExistence(timeout: 5))
                saveShot("automation_filter")
                app.buttons["activity.resetFilters"].tap()
                XCTAssertTrue(app.buttons["activity.source.all"].wait(for: \.isSelected, toEqual: true, timeout: 5))
            }
        }
        let viewAutomations = app.buttons["activity.empty.automations"]
        XCTAssertTrue(viewAutomations.waitForExistence(timeout: 5))
        viewAutomations.tap()
        let back = app.navigationBars.buttons.firstMatch
        XCTAssertTrue(back.waitForExistence(timeout: 5))
        RunLoop.current.run(until: Date().addingTimeInterval(0.6))
        saveShot("plans")
        let startAutomation = app.buttons["scheduled.create"]
        XCTAssertTrue(startAutomation.waitForExistence(timeout: 5))
        startAutomation.tap()
        XCTAssertTrue(app.textFields["data.center.editor.url"].waitForExistence(timeout: 5))
        saveShot("plans-first-source")
        app.buttons["data.center.editor.cancel"].tap()
        XCTAssertTrue(startAutomation.waitForExistence(timeout: 5))
        back.tap()
        XCTAssertTrue(app.buttons["activity.plans"].waitForExistence(timeout: 5))

        // 3. Library / Information tab
        tapRootTab("information", in: app, timeout: 8)
        RunLoop.current.run(until: Date().addingTimeInterval(0.8))
        saveShot("library")

        // 4. Settings tab
        tapRootTab("settings", in: app, timeout: 8)
        RunLoop.current.run(until: Date().addingTimeInterval(0.8))
        saveShot("settings")
        let general = app.buttons["settings.category.general"]
        XCTAssertTrue(general.waitForExistence(timeout: 5))
        general.tap()
        checkMenuField(app.buttons["settings.conversations.autoArchive"].firstMatch, "archive_choices")
        // Newer runtimes expose a SwiftUI disclosure as a disclosure triangle.
        let routing = app.descendants(matching: .any)["ios-subagent-routing-disclosure"].firstMatch
        if !routing.waitForExistence(timeout: 3) || !routing.isHittable { app.swipeUp() }
        guard routing.waitForExistence(timeout: 5), routing.isHittable else {
            XCTFail("The subagent model disclosure must be reachable in General settings")
            return
        }
        XCTAssertGreaterThanOrEqual(routing.frame.height, 44)
        XCTAssertGreaterThan(routing.frame.width, app.frame.width * 0.65)
        routing.coordinate(withNormalizedOffset: CGVector(dx: 0.77, dy: 0.5)).tap()
        let advanced = app.descendants(matching: .any)["ios-subagent-routing-strong-picker"].firstMatch
        XCTAssertTrue(advanced.waitForExistence(timeout: 5))
        if !advanced.isHittable { app.swipeUp() }
        XCTAssertTrue(advanced.wait(for: \.isHittable, toEqual: true, timeout: 5))
        XCTAssertTrue(advanced.isEnabled)
        saveShot("subagent_models")
        checkMenuField(advanced, "subagent_choices")
        back.tap()

        // 5. Return to Chat tab and enter real Chat screen via New Conversation button
        tapRootTab("chat", in: app, timeout: 8)
        RunLoop.current.run(until: Date().addingTimeInterval(0.6))
        let newChatCandidates: [XCUIElement] = [
            app.buttons["chat.conversations.new"].firstMatch,
            app.buttons["新建对话"].firstMatch,
            app.buttons["New Conversation"].firstMatch,
            app.buttons["New Chat"].firstMatch,
            app.navigationBars.buttons.element(boundBy: max(0, app.navigationBars.buttons.count - 1)),
        ]
        var enteredChat = false
        for btn in newChatCandidates where btn.exists && btn.isHittable {
            btn.tap()
            enteredChat = true
            break
        }
        XCTAssertTrue(enteredChat, "Could not find New Conversation button on iOS Conversations screen")

        let composerInput = app.textViews.firstMatch
        XCTAssertTrue(composerInput.waitForExistence(timeout: 8), "iOS Chat composer UITextView must exist")
        RunLoop.current.run(until: Date().addingTimeInterval(0.8))

        // Verify real rendered composer width >= 75% of screen width (catches squeezed mobile input bar)
        let screenWidth = app.windows.firstMatch.frame.width
        let inputWidth = composerInput.frame.width
        let ratio = screenWidth > 0 ? inputWidth / screenWidth : 0
        XCTAssertGreaterThanOrEqual(
            ratio,
            0.75,
            "iOS mobile chat composer width too narrow: \(Int(inputWidth))/\(Int(screenWidth))pt (\(Int(ratio * 100))% < 75%)"
        )

        saveShot("chat")
        let connect = app.buttons["chat.connectHost"].firstMatch
        XCTAssertTrue(connect.waitForExistence(timeout: 6) && connect.isHittable)
        XCTAssertTrue(app.buttons["chat.configureModel"].firstMatch.isHittable)
        connect.tap()
        let scan = app.buttons["model.web_host.scan"].firstMatch
        let photo = app.buttons["model.web_host.photo"].firstMatch
        let guide = app.staticTexts["model.web_host.first_steps"].firstMatch
        guard scan.waitForExistence(timeout: 6), scan.isHittable, photo.isHittable, guide.isHittable else {
            saveShot("connect_destination")
            return XCTFail("Connect from chat must explain the desktop step and offer both QR actions")
        }
        saveShot("connect_host")
        openManualHostForm(in: app)
        saveShot("connect_manual")

        let apiTab = app.buttons["model.setup.source.0"]
        guard apiTab.waitForExistence(timeout: 4) else { return XCTFail("Missing API setup tab") }
        apiTab.tap()
        let provider = app.buttons["model.setup.provider"].firstMatch
        guard provider.waitForExistence(timeout: 6), provider.wait(for: \.isEnabled, toEqual: true, timeout: 6) else {
            saveShot("model_setup_failed")
            return XCTFail("Core provider list did not load")
        }
        let key = app.secureTextFields["model.setup.key"].firstMatch
        XCTAssertTrue(key.waitForExistence(timeout: 5) && key.isHittable)
        saveShot("model_setup")
        provider.tap()
        let preset = app.buttons["model.setup.preset.openai"].firstMatch
        guard preset.waitForExistence(timeout: 5) else {
            saveShot("model_provider_choices")
            return XCTFail("The provider selector must expose the Core's OpenAI preset")
        }
        preset.tap()
        let endpoint = app.textFields["model.setup.endpoint"].firstMatch
        XCTAssertEqual(endpoint.value as? String, "https://api.openai.com/v1")
        saveShot("model_provider_key")
        let details = app.descendants(matching: .any)["model.setup.advanced"].firstMatch
        if !details.waitForExistence(timeout: 2) || !details.isHittable { app.swipeUp() }
        guard details.waitForExistence(timeout: 5), details.isHittable else {
            return XCTFail("Advanced connection settings must be reachable")
        }
        details.tap()
        checkMenuField(app.buttons["model.setup.protocol"].firstMatch, "protocol_choices")
    }
}
