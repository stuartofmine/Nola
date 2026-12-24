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
    private func launchDirectoryHost() throws -> XCUIApplication {
        let env = ProcessInfo.processInfo.environment
        guard let port = env["NOLA_UI_TEST_HOST_PORT"].flatMap(UInt16.init),
              let token = env["NOLA_UI_TEST_HOST_TOKEN"],
              let identity = env["NOLA_UI_TEST_HOST_ID"] else {
            throw XCTSkip("Requires an isolated live Host")
        }
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-ui-testing", "-ui-testing-real-chat-host", "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN"]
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
        address.typeText("http://127.0.0.1:5001")
        XCTAssertTrue(error.waitForNonExistence(timeout: 3))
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
        app.segmentedControls.buttons["知识"].tap()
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
        app.segmentedControls.buttons["知识"].tap()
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
                let hostURL = app.textFields["model.web_host.url_field"]
                XCTAssertTrue(hostURL.waitForExistence(timeout: 4))
                saveEvidenceScreenshot("ios-xcuitest-host.png")
                let verify = app.buttons["model.web_host.connect"]
                for _ in 0..<3 where !verify.isHittable { app.swipeUp() }
                verify.tap()
                let error = app.descendants(matching: .any)["model.web_host.validation_error"].firstMatch
                XCTAssertTrue(error.waitForExistence(timeout: 4), "An empty host address must produce an actionable form error")
                hostURL.tap()
                let testPort = ProcessInfo.processInfo.environment["NOLA_UI_TEST_HOST_PORT"].flatMap(UInt16.init)
                let address = "http://127.0.0.1:\(testPort ?? 5001)"
                hostURL.typeText(address)
                XCTAssertFalse(error.exists, "Correcting the address clears the stale error")
                app.buttons["model.setup.close"].tap()
                XCTAssertTrue(app.alerts.firstMatch.waitForExistence(timeout: 3))
                app.alerts.firstMatch.buttons["model.setup.keep_editing"].firstMatch.tap()
                XCTAssertEqual(hostURL.value as? String, address)
                if testPort != nil {
                    let token = try XCTUnwrap(ProcessInfo.processInfo.environment["NOLA_UI_TEST_HOST_TOKEN"])
                    let tokenField = app.secureTextFields["model.web_host.token_field"]
                    tokenField.tap()
                    tokenField.typeText(token + "\n")
                    let verified = app.descendants(matching: .any)["model.web_host.verified"].firstMatch
                    XCTAssertTrue(verified.waitForExistence(timeout: 25),
                                  "The local Rust Host must complete authenticated pairing. \(error.exists ? error.label : "")")
                    saveEvidenceScreenshot("ios-connected-test-host.png")
                    let forget = app.buttons["model.web_host.forget_pairing"]
                    for _ in 0..<4 where !forget.isHittable { app.swipeUp() }
                    forget.tap()
                    let confirm = app.alerts.firstMatch.buttons["chat.host_pairing.forget.confirm.action"].firstMatch
                    confirm.tap()
                    XCTAssertFalse(verified.exists)
                }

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
        XCTAssertTrue(app.staticTexts["무엇부터 시작할까요?"].waitForExistence(timeout: 5))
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

    func testPairedHostReplySurvivesReopeningConversation() throws {
        let env = ProcessInfo.processInfo.environment
        guard let port = env["NOLA_UI_TEST_HOST_PORT"].flatMap(UInt16.init),
              let token = env["NOLA_UI_TEST_HOST_TOKEN"], let identity = env["NOLA_UI_TEST_HOST_ID"] else {
            throw XCTSkip("Requires an isolated loopback Host with the test upstream")
        }
        continueAfterFailure = false
        let app = XCUIApplication()
        defer { app.terminate() }
        app.launchArguments = ["-ui-testing", "-ui-testing-real-chat-host", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launchEnvironment = ["NOLA_UI_TEST_RUN_ID": UUID().uuidString,
            "NOLA_REAL_WEB_AGENT_HOST_URL": "http://127.0.0.1:\(port)",
            "NOLA_REAL_WEB_AGENT_HOST_TOKEN": token, "NOLA_REAL_WEB_AGENT_HOST_ID": identity]
        app.launch()
        app.buttons["chat.conversations.new"].tap()
        let composer = app.textViews["chat.composer.input"]
        XCTAssertTrue(composer.waitForExistence(timeout: 8))
        composer.tap()
        let expertPrompt = env["NOLA_UI_TEST_EXPERT_PROMPT"]
        let expected = try expertPrompt.map { _ in try XCTUnwrap(env["NOLA_UI_TEST_EXPERT_RESULT"]) } ?? "PAIRED_OK"
        let prompt = expertPrompt ?? "Tell me a fact about the Moon."
        composer.typeText(prompt)
        app.buttons["chat.composer.send"].tap()
        let reply = app.otherElements.matching(identifier: "chat.assistant.bubble").descendants(matching: .staticText)
            .matching(NSPredicate(format: "label CONTAINS %@", expected)).firstMatch
        guard reply.waitForExistence(timeout: expertPrompt == nil ? 20 : 150) else {
            saveEvidenceScreenshot("ios-host-reply-failure.png")
            XCTFail(app.debugDescription); return
        }
        let stop = app.buttons.matching(identifier: "chat.composer.send").matching(NSPredicate(format: "label == %@", "Stop generation")).firstMatch
        XCTAssertEqual(XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: NSPredicate(format: "exists == false"), object: stop)], timeout: 12), .completed)
        app.buttons["chat.navigation.back"].tap()
        let row = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'chat.conversation.'")).firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 5))
        row.tap()
        guard reply.waitForExistence(timeout: 8) else {
            saveEvidenceScreenshot("ios-host-reopen-failure.png")
            XCTFail(app.debugDescription)
            return
        }
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "label == %@", prompt)).firstMatch.exists)
        if let product = env["NOLA_UI_TEST_EXPERT_PRODUCT"], let value = Int(product) {
            let grouped = value.formatted(.number.locale(Locale(identifier: "en_US")))
            let answer = app.otherElements.matching(identifier: "chat.assistant.bubble").descendants(matching: .staticText)
            XCTAssertTrue(answer.matching(NSPredicate(format: "label CONTAINS %@ OR label CONTAINS %@", product, grouped)).firstMatch.exists)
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
            app.buttons["Close"].tap()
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
            let bubbles = app.otherElements.matching(identifier: "chat.assistant.bubble").descendants(matching: .staticText)
            let recovered = bubbles.matching(NSPredicate(format: "label CONTAINS %@", recoveryMarker)).firstMatch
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
            let final = bubbles.matching(NSPredicate(format: "label CONTAINS %@ AND label CONTAINS %@ AND label CONTAINS %@", "FINAL", expected, recoveryMarker)).firstMatch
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
        let imageReply = app.otherElements.matching(identifier: "chat.assistant.bubble").descendants(matching: .staticText)
            .matching(NSPredicate(format: "label CONTAINS %@", "ATTACHED_OK")).firstMatch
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
        app.launchArguments += [
            "-hasCompletedOnboarding", "YES",
            "-onboarding.guide.version", "3",
        ]
        app.launch()
        RunLoop.current.run(until: Date().addingTimeInterval(1.5))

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
            if segment == "automation" { saveShot("automation_filter") }
        }
        app.buttons["activity.plans"].tap()
        let back = app.navigationBars.buttons.firstMatch
        XCTAssertTrue(back.waitForExistence(timeout: 5))
        RunLoop.current.run(until: Date().addingTimeInterval(0.6))
        saveShot("plans")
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
    }
}
