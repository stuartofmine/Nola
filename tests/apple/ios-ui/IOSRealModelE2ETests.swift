// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Live iOS Simulator XCUITest driving unsupported-DB diagnostics and real model chat + all 4 root tabs with PNG evidence.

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
        let configuredEndpoint = env["NOLA_REAL_LLM_ENDPOINT"].flatMap { $0.isEmpty ? nil : $0 }
        let envKey = env["NOLA_REAL_LLM_API_KEY"] ?? env["NOLA_PRIMARY_API_KEY"]
        // Endpoint, credentials and protocol must come from the same configuration.
        let fixtureURL = URL(fileURLWithPath: "/tmp/nola-real-llm-e2e.json")
        let fixture = configuredEndpoint == nil && envKey == nil ? (try? Data(contentsOf: fixtureURL))
            .flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: String] }
            : nil

        let endpoint = configuredEndpoint ?? fixture?["endpoint"] ?? "https://api.openai.com/v1"
        let apiKey = envKey ?? (fixture?["endpoint"] == endpoint ? fixture?["apiKey"] : nil) ?? ""
        let loopback = URL(string: endpoint)?.host == "127.0.0.1"
        guard !apiKey.isEmpty || loopback else {
            throw XCTSkip("Configure a real model credential or an authenticated loopback relay")
        }
        let model = (env["NOLA_REAL_LLM_MODEL"].flatMap { $0.isEmpty ? nil : $0 })
            ?? fixture?["model"]
            ?? "gpt-6-luna"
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

    private func applyVisualAppearance(to app: XCUIApplication) {
        if let appearance = ProcessInfo.processInfo.environment["NOLA_IOS_VISUAL_APPEARANCE"],
           ["light", "dark"].contains(appearance) {
            app.launchArguments += ["-nola.appearance", appearance]
        }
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
    private func openHistory(in app: XCUIApplication, root: URL, seed: (String) -> String) throws -> String {
        let database = root.appendingPathComponent("history.db")
        app.launchArguments = ["-ui-testing", "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN"]
        if let appearance = ProcessInfo.processInfo.environment["NOLA_IOS_VISUAL_APPEARANCE"], ["light", "dark"].contains(appearance) {
            app.launchArguments += ["-nola.appearance", appearance]
        }
        app.launchEnvironment["NOLA_UI_TEST_RUN_ID"] = root.lastPathComponent
        app.launchEnvironment["NOLA_REAL_IOS_UI_DATABASE_PATH"] = database.path
        app.launch()
        tapRootTab("chat", in: app)
        XCTAssertTrue(app.buttons["chat.conversations.new"].waitForExistence(timeout: 12))
        app.terminate()

        // Let the actual client initialize its v2 database before seeding the isolated log.
        let id = UUID().uuidString.lowercased()
        var db: OpaquePointer?
        XCTAssertEqual(sqlite3_open_v2(database.path, &db, SQLITE_OPEN_READWRITE, nil), SQLITE_OK)
        let sql = seed(id)
        let result = sqlite3_exec(db, sql, nil, nil, nil)
        let detail = String(cString: sqlite3_errmsg(db))
        sqlite3_close(db)
        XCTAssertEqual(result, SQLITE_OK, detail)

        app.launch()
        tapRootTab("chat", in: app)
        return id
    }

    @MainActor
    func testConversationTableReadingAndCopy() throws {
        #if targetEnvironment(simulator)
        continueAfterFailure = false
        let app = XCUIApplication()
        let root = URL(fileURLWithPath: "/tmp").appendingPathComponent("ios-table-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer {
            app.terminate()
            try? FileManager.default.removeItem(at: root)
        }
        let divider = "| :--- | :---: | ---: |"
        let id = try openHistory(in: app, root: root) { id in
            """
            BEGIN IMMEDIATE;
            INSERT INTO sessions(id,title,workspace_root,created_at_ms,updated_at_ms)
                VALUES ('\(id)','城市漫步','',1700000000000,1700000000002);
            INSERT INTO events(scope,seq,kind,payload_json,created_at_ms) VALUES
                ('\(id)',1,'user_message',json_object('id','walk','content','周末想徒步，帮我比较一下路线。'),1700000000001),
                ('\(id)',2,'assistant_message',json_object('id','route','content',
                    '## 城市漫步'||char(10)||char(10)||
                    '推荐 Riverside 的 `路线A1`。'||char(10)||char(10)||
                    '| 地点 | 公里 | 分钟 |'||char(10)||'\(divider)'||char(10)||
                    '| 河滨公园 | 2.5 | 30 |'||char(10)||
                    '| 博物馆 | 1.8 | 8 |'||char(10)||
                    '| 中心广场 | 3.2 | 105 |'),1700000000002);
            INSERT INTO event_watermarks VALUES ('\(id)',1,2);
            COMMIT;
            """
        }
        let row = app.buttons["chat.conversation.\(id)"]
        XCTAssertTrue(row.waitForExistence(timeout: 12))
        row.tap()
        let expand = app.buttons["chat.markdown.table.expand"]
        XCTAssertTrue(expand.wait(for: \.isHittable, toEqual: true, timeout: 10),
                      app.buttons.allElementsBoundByIndex.map(\.identifier).joined(separator: ", "))
        let number = app.descendants(matching: .any).matching(NSPredicate(format: "label == %@ OR value == %@", "105", "105")).firstMatch
        XCTAssertTrue(number.waitForExistence(timeout: 4))
        XCTAssertTrue(app.frame.contains(number.frame), "Three short columns must fit without horizontal scrolling")
        saveEvidenceScreenshot("ios-table-inline.png")
        expand.tap()
        let close = app.buttons["chat.markdown.table.close"]
        XCTAssertTrue(close.wait(for: \.isHittable, toEqual: true, timeout: 6))
        saveEvidenceScreenshot("ios-table-expanded.png")
        let copy = try XCTUnwrap(app.buttons.matching(identifier: "chat.markdown.table.copy").allElementsBoundByIndex.last(where: { $0.isHittable }))
        copy.tap()
        close.tap()
        XCTAssertTrue(expand.wait(for: \.isHittable, toEqual: true, timeout: 6))
        // Paste back into the actual composer. A direct read from the test
        // runner crosses the system pasteboard privacy boundary.
        let composer = app.textViews["chat.composer.input"]
        composer.tap()
        composer.press(forDuration: 1)
        let paste = NSPredicate(format: "label IN %@", ["粘贴", "Paste"])
        let menu = app.menuItems.matching(paste).firstMatch
        if menu.waitForExistence(timeout: 3) {
            menu.tap()
        } else {
            app.buttons.matching(paste).firstMatch.tap()
        }
        let table = try XCTUnwrap(composer.value as? String)
        XCTAssertEqual(table.split(separator: "\n").dropFirst().first.map(String.init), divider)
        XCTAssertTrue(table.hasSuffix("| 中心广场 | 3.2 | 105 |"))
        XCTAssertEqual(app.otherElements.matching(identifier: "chat.assistant.bubble").count, 1)
        saveEvidenceScreenshot("ios-table-pasted.png")
        #else
        throw XCTSkip("Requires an isolated simulator database")
        #endif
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
        let id = try openHistory(in: app, root: root) { id in
            """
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
        }
        for pass in 1...2 {
            let row = app.buttons["chat.conversation.\(id)"]
            XCTAssertTrue(row.waitForExistence(timeout: 12))
            saveEvidenceScreenshot("history-\(pass)-directory.png")
            let started = ProcessInfo.processInfo.systemUptime
            row.tap()
            let answer = app.otherElements["chat.assistant.bubble"].firstMatch
            XCTAssertTrue(answer.exists || answer.waitForExistence(timeout: 15))
            print("5000 rows, pass \(pass), tap through accessibility detection: \(ProcessInfo.processInfo.systemUptime - started)s")
            let question = app.descendants(matching: .any)
                .matching(NSPredicate(format: "label CONTAINS %@", "请总结文档第 4999 节。")).firstMatch
            // Save the viewport before asserting, so a wrong first page can
            // be inspected even when the preceding question is offscreen.
            let latest = app.descendants(matching: .any)
                .matching(NSPredicate(format: "label CONTAINS %@", "第 5000 条回复")).firstMatch
            let visible = latest.wait(for: \.isHittable, toEqual: true, timeout: 3)
            saveEvidenceScreenshot("history-\(pass)-opened.png")
            XCTAssertTrue(visible, "Latest answer should appear without a swipe")
            XCTAssertTrue(question.isHittable, "The final question should share the opening viewport")
            if UIDevice.current.userInterfaceIdiom == .phone {
                let connections = rootTabButton("connections", in: app)
                XCTAssertFalse(connections.exists && connections.isHittable, "The tab bar must leave the chat viewport")
            }
            if pass == 1 {
                // The editor only needs the selected row and the Core revision.
                // Dismissing it and visiting context must leave the history intact.
                let edits = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH %@", "chat.message.edit."))
                let edit = try XCTUnwrap(edits.allElementsBoundByIndex.last(where: { $0.isHittable }))
                edit.tap()
                let editor = app.textViews["chat.message.editor"]
                XCTAssertTrue(editor.waitForExistence(timeout: 8))
                XCTAssertTrue((editor.value as? String)?.contains("4999") == true)
                saveEvidenceScreenshot("history-editor.png")
                app.buttons["chat.message.editor.cancel"].tap()
                XCTAssertTrue(editor.waitForNonExistence(timeout: 5))
                app.buttons["chat.topbar.more"].tap()
                let settings = app.buttons["chat.conversation.settings"]
                XCTAssertTrue(settings.waitForExistence(timeout: 5))
                settings.tap()
                let context = app.buttons["chat.more_settings.context"]
                XCTAssertTrue(context.waitForExistence(timeout: 8))
                saveEvidenceScreenshot("history-settings.png")
                context.tap()
                let save = app.buttons["chat.context.save"]
                XCTAssertTrue(save.waitForExistence(timeout: 8))
                XCTAssertFalse(save.isEnabled)
                let historyTokens = app.descendants(matching: .any)["chat.context.tokens.history"]
                XCTAssertTrue(historyTokens.waitForExistence(timeout: 10))
                let historyValue = try XCTUnwrap(historyTokens.value as? String)
                XCTAssertFalse(historyValue.isEmpty)
                XCTAssertNotEqual(historyValue, "0", "The Core estimate must include the imported messages")
                saveEvidenceScreenshot("history-context.png")
                for (pane, title) in [("knowledge", "知识"), ("tools", "工具"), ("overview", "概览")] {
                    let tab = app.buttons["chat-context-pane-" + pane]
                    XCTAssertTrue(tab.waitForExistence(timeout: 5))
                    XCTAssertEqual(tab.label, title)
                    tab.tap()
                    XCTAssertTrue(tab.wait(for: \.isSelected, toEqual: true, timeout: 5))
                    if pane != "overview" { saveEvidenceScreenshot("history-context-" + pane + ".png") }
                    if pane == "knowledge" {
                        let field = app.textFields["chat.context.search.query"]
                        let empty = app.staticTexts["chat.context.search.empty"]
                        XCTAssertTrue(field.waitForExistence(timeout: 4))
                        XCTAssertFalse(empty.exists)
                        field.tap()
                        field.typeText("unmatched9471\n")
                        XCTAssertTrue(empty.waitForExistence(timeout: 8))
                        field.tap()
                        field.typeText("x")
                        XCTAssertTrue(empty.waitForNonExistence(timeout: 4))
                    } else if pane == "tools" {
                        let manage = app.descendants(matching: .any)["chat.context.mcp.manage"].firstMatch
                        XCTAssertTrue(manage.wait(for: \.isHittable, toEqual: true, timeout: 5))
                        manage.tap()
                        let mcp = app.buttons["intelligence.capabilities.kind.mcp"]
                        XCTAssertTrue(mcp.wait(for: \.isSelected, toEqual: true, timeout: 8))
                        XCTAssertTrue(app.buttons["intelligence.capabilities.add"].waitForExistence(timeout: 6))
                        saveEvidenceScreenshot("history-context-mcp.png")
                        app.navigationBars.buttons.element(boundBy: 0).tap()
                        XCTAssertTrue(manage.waitForExistence(timeout: 5))
                        XCTAssertFalse(save.isEnabled)
                    }
                }
                XCTAssertFalse(save.isEnabled)
                // An unchanged, embedded context uses the native back button.
                let back = app.navigationBars.buttons.allElementsBoundByIndex.first {
                    $0.isHittable && $0.isEnabled && $0.identifier != "chat.context.save"
                }
                try XCTUnwrap(back).tap()
                let close = app.buttons["chat-settings-close"]
                XCTAssertTrue(close.waitForExistence(timeout: 5))
                close.tap()
                XCTAssertTrue(latest.wait(for: \.isHittable, toEqual: true, timeout: 5))
            } else {
                let earlier = app.buttons["chat.history.loadEarlier"]
                let viewport = app.scrollViews["chat.timeline.viewport"]
                // Reaching the beginning loads the next page when scrolling
                // becomes idle. Tapping the old header during that transition
                // races the prepend and can scroll away from the reading anchor.
                func pageBoundary(_ ordinal: Int, captureReadingPosition: Bool = false) -> CGRect {
                    let row = app.descendants(matching: .any).matching(
                        NSPredicate(format: "label CONTAINS %@", "请总结文档第 \(ordinal) 节。")
                    ).firstMatch
                    let start = viewport.coordinate(withNormalizedOffset: CGVector(dx: 0.28, dy: 0.14))
                    let end = viewport.coordinate(withNormalizedOffset: CGVector(dx: 0.28, dy: 0.91))
                    for swipe in 0..<40 {
                        if row.exists && row.isHittable { break }
                        start.press(forDuration: 0.05, thenDragTo: end,
                                    withVelocity: XCUIGestureVelocity(rawValue: 2400), thenHoldForDuration: 0)
                        if swipe == 0 && captureReadingPosition {
                            saveEvidenceScreenshot("history-before-paging.png")
                        }
                    }
                    XCTAssertTrue(earlier.wait(for: \.isHittable, toEqual: false, timeout: 5))
                    XCTAssertTrue(row.wait(for: \.isHittable, toEqual: true, timeout: 5),
                                  "Loading history moved row \(ordinal) off screen")
                    XCTAssertTrue(viewport.frame.intersects(row.frame))
                    return row.frame
                }
                let first = pageBoundary(4921, captureReadingPosition: true)
                saveEvidenceScreenshot("history-anchor.png")
                let second = pageBoundary(4841)
                XCTAssertEqual(first.minY, second.minY, accuracy: first.height / 2,
                               "The two page boundaries should keep the same reading position")
                saveEvidenceScreenshot("history-after-paging.png")
            }
            if pass == 1, UIDevice.current.userInterfaceIdiom == .phone {
                let edge = app.coordinate(withNormalizedOffset: CGVector(dx: 0.005, dy: 0.5))
                edge.press(forDuration: 0.05, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: 0.86, dy: 0.5)))
            } else {
                app.buttons["chat.navigation.back"].tap()
            }
            XCTAssertTrue(row.wait(for: \.isHittable, toEqual: true, timeout: 8))
            if UIDevice.current.userInterfaceIdiom == .phone {
                XCTAssertTrue(rootTabButton("connections", in: app).isHittable, "Returning must restore tab navigation")
            }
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
    private func launchDirectoryHost(chinese: Bool = true, includeSecondComputer: Bool = false) throws -> XCUIApplication {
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
        applyVisualAppearance(to: app)
        app.launchEnvironment["NOLA_UI_TEST_RUN_ID"] = UUID().uuidString
        app.launchEnvironment["NOLA_REAL_WEB_AGENT_HOST_URL"] = "http://127.0.0.1:\(port)"
        app.launchEnvironment["NOLA_REAL_WEB_AGENT_HOST_TOKEN"] = token
        app.launchEnvironment["NOLA_REAL_WEB_AGENT_HOST_ID"] = identity
        if includeSecondComputer {
            for name in ["NOLA_UI_TEST_OTHER_HOST_PORT", "NOLA_UI_TEST_OTHER_HOST_ID", "NOLA_UI_TEST_OTHER_HOST_TOKEN"] {
                app.launchEnvironment[name] = env[name]
            }
        }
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
    func testWelcomeConnectionChoices() throws {
        #if targetEnvironment(simulator)
        continueAfterFailure = false
        let app = XCUIApplication()
        defer { app.terminate() }
        app.launchArguments = ["-ui-testing", "-ui-testing-onboarding", "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN"]
        applyVisualAppearance(to: app)
        app.launchEnvironment["NOLA_UI_TEST_RUN_ID"] = "welcome-\(UUID().uuidString)"
        app.launch()
        let skip = app.buttons["onboarding.skip"]
        XCTAssertTrue(skip.waitForExistence(timeout: 15))
        let choices = [("computer", 2), ("chooseModel", 0), ("local", 1)]
        for (choice, _) in choices {
            let row = app.buttons["onboarding." + choice]
            XCTAssertTrue(row.isHittable)
            XCTAssertGreaterThanOrEqual(row.frame.height, 44)
        }
        saveEvidenceScreenshot("ios-welcome.png")
        for (choice, section) in choices {
            app.buttons["onboarding." + choice].tap()
            let destination = app.buttons["model.setup.source.\(section)"]
            XCTAssertTrue(destination.waitForExistence(timeout: 10))
            XCTAssertTrue(destination.wait(for: \.isSelected, toEqual: true, timeout: 5))
            let close = app.buttons["model.setup.close"]
            close.tap()
            XCTAssertTrue(close.waitForNonExistence(timeout: 5))
            XCTAssertTrue(skip.waitForExistence(timeout: 5))
        }
        skip.tap()
        XCTAssertTrue(app.buttons["chat.conversations.new"].waitForExistence(timeout: 10))
        #endif
    }

    @MainActor
    func testCompactNavigationAndLibrary() throws {
        #if targetEnvironment(simulator)
        continueAfterFailure = false
        let app = XCUIApplication()
        defer { app.terminate() }
        app.launchArguments = ["-ui-testing", "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN"]
        applyVisualAppearance(to: app)
        app.launchEnvironment["NOLA_UI_TEST_RUN_ID"] = UUID().uuidString
        app.launch()
        for (tab, entry) in [("chat", "chat.conversations.new"), ("connections", "model.setup.source.2"),
                             ("activity", "activity.plans"),
                             ("information", "information.knowledge"), ("settings", "settings.category.general")] {
            tapRootTab(tab, in: app)
            XCTAssertTrue(app.buttons[entry].waitForExistence(timeout: 10))
            if tab == "activity" || tab == "information" {
                for (segment, label) in [("activity", "活动"), ("information", "资料")] {
                    let item = app.buttons["workspace." + segment]
                    XCTAssertTrue(item.isHittable)
                    XCTAssertEqual(item.label, label)
                    let textWidth = (label as NSString).size(withAttributes: [.font: UIFont.preferredFont(forTextStyle: .subheadline)]).width
                    XCTAssertGreaterThanOrEqual(item.frame.width, textWidth + 2 * 10)
                    // AX can report a 44 pt frame a single floating-point step below 44.
                    XCTAssertGreaterThanOrEqual(item.frame.height.nextUp, 44)
                }
            }
            if tab == "information" {
                for key in ["knowledge", "memory", "sources"] {
                    let row = app.buttons["information." + key]
                    XCTAssertTrue(row.isHittable)
                    XCTAssertGreaterThanOrEqual(row.frame.height, 44)
                }
                XCTAssertFalse(app.buttons["information.hero.attention"].exists)
            }
            saveEvidenceScreenshot("page-" + tab + ".png")
            if tab == "connections" {
                XCTAssertTrue(app.buttons[entry].isSelected)
                XCTAssertTrue(app.buttons["model.web_host.scan"].waitForExistence(timeout: 6))
                app.buttons["model.setup.source.0"].tap()
                XCTAssertTrue(app.buttons["models.chatgpt.sign_in"].waitForExistence(timeout: 6))
                XCTAssertFalse(app.textFields["model.setup.endpoint"].exists)
                saveEvidenceScreenshot("page-models.png")
                openAPIProviderEditor(in: app)
            }
        }
        XCTAssertFalse(app.buttons["settings.models"].exists)
        tapRootTab("workspace", in: app)
        XCTAssertTrue(app.buttons["information.knowledge"].waitForExistence(timeout: 6))
        // Keep the search and activity filter independently while switching
        // between two pages sharing the same workspace tab.
        let search = app.textFields["information.search"]
        search.tap()
        search.typeText("71244")
        tapRootTab("activity", in: app)
        let attention = app.buttons["activity.source.attention"]
        XCTAssertTrue(attention.waitForExistence(timeout: 6))
        XCTAssertGreaterThanOrEqual(attention.frame.height, 44)
        attention.tap()
        tapRootTab("information", in: app)
        XCTAssertTrue(search.waitForExistence(timeout: 6))
        XCTAssertEqual(search.value as? String, "71244")
        app.buttons["information.search.clear"].tap()
        tapRootTab("activity", in: app)
        XCTAssertTrue(attention.waitForExistence(timeout: 6) && attention.isSelected)
        tapRootTab("connections", in: app)
        XCTAssertTrue(app.textFields["model.setup.endpoint"].waitForExistence(timeout: 6))
        tapRootTab("information", in: app)
        let computerShortcut = app.buttons["information.host"]
        XCTAssertTrue(computerShortcut.waitForExistence(timeout: 6))
        computerShortcut.tap()
        XCTAssertTrue(app.buttons["model.web_host.scan"].waitForExistence(timeout: 6))
        XCTAssertTrue(app.buttons["model.setup.source.2"].isSelected)
        tapRootTab("settings", in: app)
        for (key, page, searchID) in [("settings.category.agents", "experts", "experts.search"),
                                      ("settings.category.agent", "skills", "intelligence.capabilities.search")] {
            let row = app.buttons[key]
            XCTAssertTrue(row.waitForExistence(timeout: 6))
            row.tap()
            let back = app.navigationBars.buttons.firstMatch
            XCTAssertTrue(back.waitForExistence(timeout: 6))
            let field = app.textFields[searchID]
            XCTAssertTrue(field.waitForExistence(timeout: 6))
            XCTAssertTrue(field.isHittable)
            saveEvidenceScreenshot("page-" + page + ".png")
            field.tap()
            field.typeText("71244")
            let clear = app.buttons[searchID + ".clear"]
            XCTAssertTrue(clear.waitForExistence(timeout: 6))
            XCTAssertEqual(field.value as? String, "71244")
            clear.tap()
            XCTAssertTrue(clear.waitForNonExistence(timeout: 6))
            back.tap()
        }
        #endif
    }

    @MainActor
    func testLibraryNavigationWithLongLabels() throws {
        #if targetEnvironment(simulator)
        continueAfterFailure = false
        let app = XCUIApplication()
        defer { app.terminate() }
        app.launchArguments = ["-ui-testing", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        applyVisualAppearance(to: app)
        app.launchEnvironment["NOLA_UI_TEST_RUN_ID"] = "ios-labels-" + UUID().uuidString
        app.launch()
        tapRootTab("information", in: app)
        let memory = app.buttons["information.memory"]
        let knowledge = app.buttons["information.knowledge"]
        let font = UIFont.preferredFont(forTextStyle: .subheadline)
        for (button, title) in [(memory, "Long-term memory"), (knowledge, "Knowledge points")] {
            XCTAssertTrue(button.waitForExistence(timeout: 8))
            XCTAssertTrue(button.isHittable)
            XCTAssertTrue(button.label.contains(title))
            let labelWidth = (title as NSString).size(withAttributes: [.font: font]).width
            // Allow space for the symbol and horizontal insets as well as the localized title.
            XCTAssertGreaterThanOrEqual(button.frame.width, labelWidth + font.pointSize + 32)
        }
        XCTAssertFalse(memory.frame.intersects(knowledge.frame))
        saveEvidenceScreenshot("ios-library-labels.png")
        memory.tap()
        XCTAssertTrue(app.descendants(matching: .any)["screen.intelligence"].firstMatch.waitForExistence(timeout: 8))
        #else
        throw XCTSkip("Requires a disposable simulator workspace")
        #endif
    }

    @MainActor
    func testChatGPTBrowserReopensWhilePending() throws {
        #if targetEnvironment(simulator)
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-ui-testing", "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN"]
        app.launchEnvironment["NOLA_UI_TEST_RUN_ID"] = "chatgpt-loopback-" + UUID().uuidString
        applyVisualAppearance(to: app)
        app.launch()
        defer { app.terminate() }
        tapRootTab("connections", in: app)
        let providers = app.buttons["model.setup.source.0"]
        XCTAssertTrue(providers.waitForExistence(timeout: 10))
        providers.tap()
        let signIn = app.buttons["models.chatgpt.sign_in"]
        XCTAssertTrue(signIn.waitForExistence(timeout: 10))
        signIn.tap()
        // Close the system browser without entering any credentials. The first
        // Core status refresh must not remove the ability to reopen this attempt.
        let reopen = app.buttons["models.chatgpt.reopen"]
        let cancel = app.buttons["models.chatgpt.cancel"]
        for pass in 0..<2 {
            let done = app.buttons.matching(NSPredicate(format: "label IN %@", ["完成", "关闭", "Done", "Close"])).firstMatch
            XCTAssertTrue(done.waitForExistence(timeout: 12))
            done.tap()
            XCTAssertTrue(reopen.waitForExistence(timeout: 6))
            Thread.sleep(forTimeInterval: 1.5)
            XCTAssertTrue(reopen.isHittable && cancel.isHittable)
            XCTAssertGreaterThanOrEqual(cancel.frame.height.nextUp, 44)
            XCTAssertGreaterThanOrEqual(reopen.frame.height.nextUp, 44)
            XCTAssertFalse(app.textFields["model.setup.endpoint"].exists)
            if pass == 0 {
                saveEvidenceScreenshot("ios-chatgpt-pending.png")
                reopen.tap()
            }
        }
        cancel.tap()
        XCTAssertTrue(signIn.waitForExistence(timeout: 6))
        XCTAssertFalse(reopen.exists)
        XCTAssertFalse(app.staticTexts["authorization_cancelled"].exists)
        #else
        throw XCTSkip("Requires an isolated simulator")
        #endif
    }

    private func openAPIProviderEditor(in app: XCUIApplication) {
        let add = app.buttons["model.connection.add"]
        XCTAssertTrue(add.waitForExistence(timeout: 8))
        XCTAssertTrue(add.isHittable)
        XCTAssertGreaterThanOrEqual(add.frame.height.nextUp, 44)
        XCTAssertFalse(app.textFields["model.setup.endpoint"].exists)
        // Tapping away from the chevron must also open the form.
        add.coordinate(withNormalizedOffset: CGVector(dx: 0.2, dy: 0.5)).tap()
        XCTAssertTrue(app.textFields["model.setup.endpoint"].waitForExistence(timeout: 6))
    }

    @MainActor
    func testProviderDraftAndOfflineEdit() throws {
        try exerciseProviderEditor(german: false)
    }

    @MainActor
    func testGermanProviderDraftAndOfflineEdit() throws {
        try exerciseProviderEditor(german: true)
    }

    @MainActor
    private func exerciseProviderEditor(german: Bool) throws {
        #if targetEnvironment(simulator)
        continueAfterFailure = false
        let app = XCUIApplication()
        defer { app.terminate() }
        let endpoint = "https://example.invalid/v1"
        let connectionName = "Studio"
        let modelID = "studio-offline"
        let evidence = german ? "ios-de-provider-" : "ios-provider-"
        app.launchArguments = ["-ui-testing", "-AppleLanguages", german ? "(de)" : "(zh-Hans)",
                               "-AppleLocale", german ? "de_DE" : "zh_CN"]
        applyVisualAppearance(to: app)
        app.launchEnvironment["NOLA_UI_TEST_RUN_ID"] = evidence + UUID().uuidString
        func openProviders(captureLanding: Bool = false) {
            app.launch()
            tapRootTab("connections", in: app)
            let providers = app.buttons["model.setup.source.0"]
            XCTAssertTrue(providers.waitForExistence(timeout: 8))
            if captureLanding {
                XCTAssertTrue(app.buttons["model.web_host.scan"].waitForExistence(timeout: 6))
                let pasteTitle = app.staticTexts["model.web_host.paste_title"]
                let paste = app.descendants(matching: .any)["model.web_host.paste_setup"]
                XCTAssertTrue(pasteTitle.waitForExistence(timeout: 6))
                let initialTitle = pasteTitle.frame
                XCTAssertTrue(paste.waitForExistence(timeout: 6))
                XCTAssertEqual(pasteTitle.frame.height, initialTitle.height, accuracy: 1)
                XCTAssertGreaterThan(paste.frame.minX, pasteTitle.frame.maxX)
                XCTAssertLessThanOrEqual(paste.frame.maxX, app.frame.maxX)
                saveEvidenceScreenshot(evidence + "landing.png")
            }
            providers.tap()
        }

        // No catalog discovery, inference, credentials or paired Host. Both
        // launches use the same freshly allocated Core store in the simulator.
        openProviders(captureLanding: german)
        let rows = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH %@", "model.connection.edit."))
        let add = app.buttons["model.connection.add"]
        XCTAssertTrue(app.buttons["models.chatgpt.sign_in"].waitForExistence(timeout: 8))
        saveEvidenceScreenshot(evidence + "choices.png")
        openAPIProviderEditor(in: app)
        XCTAssertEqual(rows.count, 0)
        let name = app.textFields["model.setup.name"]
        let address = app.textFields["model.setup.endpoint"]
        let model = app.textFields["model.setup.modelID"]
        name.tap()
        name.typeText(connectionName)
        add.tap()
        XCTAssertTrue(address.waitForNonExistence(timeout: 5))
        openAPIProviderEditor(in: app)
        XCTAssertEqual(name.value as? String, connectionName)
        address.tap()
        address.typeText(endpoint)
        // A full-screen swipe can start on the software keyboard. Drag the visible form instead.
        for _ in 0..<4 where !model.isHittable {
            let start = app.coordinate(withNormalizedOffset: CGVector(dx: 0.85, dy: 0.51))
            let end = app.coordinate(withNormalizedOffset: CGVector(dx: 0.85, dy: 0.24))
            start.press(forDuration: 0.05, thenDragTo: end)
        }
        XCTAssertTrue(model.isHittable)
        model.tap()
        model.typeText(modelID + "\n")
        tapRootTab("workspace", in: app)
        XCTAssertTrue(app.buttons["workspace.activity"].waitForExistence(timeout: 6))
        if german {
            XCTAssertTrue(app.buttons["workspace.information"].isHittable)
            saveEvidenceScreenshot(evidence + "workbench.png")
        }
        tapRootTab("connections", in: app)
        XCTAssertTrue(model.waitForExistence(timeout: 6))
        XCTAssertEqual(name.value as? String, connectionName)
        XCTAssertEqual(address.value as? String, endpoint)
        XCTAssertEqual(model.value as? String, modelID)
        let save = app.buttons["model.setup.save"]
        for _ in 0..<4 where !save.isHittable { app.swipeUp() }
        XCTAssertTrue(save.isHittable && save.isEnabled)
        XCTAssertEqual(save.label, german ? "Speichern und verwenden" : "保存并使用")
        saveEvidenceScreenshot(evidence + "draft.png")
        save.tap()
        let row = rows.firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 12))
        XCTAssertEqual(rows.count, 1)
        XCTAssertTrue(row.label.contains(connectionName))
        let identity = row.identifier
        for _ in 0..<4 where !row.isHittable { app.swipeDown() }
        XCTAssertTrue(row.isHittable)
        row.tap()
        let editName = app.textFields["model.connection.name"]
        let editAddress = app.textFields["model.connection.endpoint"]
        let update = app.buttons["model.connection.save"]
        XCTAssertTrue(editName.waitForExistence(timeout: 6))
        XCTAssertEqual(editName.value as? String, connectionName)
        XCTAssertEqual(editAddress.value as? String, endpoint)
        XCTAssertTrue(app.secureTextFields["model.connection.key"].exists)
        XCTAssertFalse(update.isEnabled)
        func typeAtEnd(_ field: XCUIElement, _ suffix: String) {
            // A tap on the center of a URL can put the insertion point within it.
            field.coordinate(withNormalizedOffset: CGVector(dx: 0.94, dy: 0.5)).tap()
            field.typeText(suffix)
        }
        typeAtEnd(editName, "2")
        typeAtEnd(editAddress, "?")
        update.tap()
        XCTAssertTrue(app.staticTexts["model.connection.error"].waitForExistence(timeout: 6))
        XCTAssertEqual(editName.value as? String, connectionName + "2")
        XCTAssertEqual(editAddress.value as? String, endpoint + "?")
        typeAtEnd(editAddress, XCUIKeyboardKey.delete.rawValue + "/edited\n")
        XCTAssertEqual(editAddress.value as? String, endpoint + "/edited")
        update.tap()
        XCTAssertTrue(editAddress.waitForNonExistence(timeout: 8))
        app.terminate()

        openProviders()
        XCTAssertTrue(row.waitForExistence(timeout: 10))
        XCTAssertEqual(rows.count, 1)
        XCTAssertEqual(row.identifier, identity)
        XCTAssertTrue(row.label.contains(connectionName + "2"))
        XCTAssertTrue(add.waitForExistence(timeout: 6))
        XCTAssertFalse(address.exists)
        saveEvidenceScreenshot(evidence + "saved.png")
        add.tap()
        XCTAssertTrue(address.waitForExistence(timeout: 6))
        XCTAssertEqual(rows.count, 1)
        add.tap()
        XCTAssertTrue(address.waitForNonExistence(timeout: 6))
        row.tap()
        XCTAssertTrue(editAddress.waitForExistence(timeout: 6))
        XCTAssertEqual(editName.value as? String, connectionName + "2")
        XCTAssertEqual(editAddress.value as? String, endpoint + "/edited")
        saveEvidenceScreenshot(evidence + "edit.png")
        let remove = app.buttons["model.connection.remove"].firstMatch
        remove.tap()
        let keep = app.alerts.firstMatch.buttons["model.connection.remove.cancel"].firstMatch
        XCTAssertTrue(keep.waitForExistence(timeout: 5))
        keep.tap()
        XCTAssertTrue(editAddress.waitForExistence(timeout: 6))
        remove.tap()
        let confirm = app.alerts.firstMatch.buttons["model.connection.remove.confirm"].firstMatch
        XCTAssertTrue(confirm.waitForExistence(timeout: 5))
        confirm.tap()
        XCTAssertTrue(editAddress.waitForNonExistence(timeout: 8))
        XCTAssertTrue(row.waitForNonExistence(timeout: 8))
        // The same catalog refresh validates the saved default via Core.
        // A dangling selected profile must not be mistaken for an empty list.
        XCTAssertFalse(app.staticTexts["model.connection.readError"].exists)
        XCTAssertTrue(add.isHittable)
        XCTAssertFalse(app.textFields["model.setup.endpoint"].exists)
        tapRootTab("chat", in: app)
        app.buttons["chat.conversations.new"].firstMatch.tap()
        XCTAssertTrue(app.buttons["chat.configureModel"].firstMatch.waitForExistence(timeout: 8))
        #else
        throw XCTSkip("Requires an isolated iOS simulator")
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
        let address = app.textFields["model.web_host.url_field"].firstMatch
        if !address.waitForExistence(timeout: 5) {
            let manual = app.buttons["model.web_host.manual"].firstMatch
            if manual.waitForExistence(timeout: 4) {
                for _ in 0..<3 where !manual.isHittable { app.swipeUp() }
                manual.tap()
            }
        }
        for _ in 0..<3 where !address.isHittable { app.swipeUp() }
        XCTAssertTrue(address.waitForExistence(timeout: 5))
        XCTAssertTrue(app.secureTextFields["model.web_host.token_field"].firstMatch.waitForExistence(timeout: 5))
    }

    private func openAdditionalPairingMethods(in app: XCUIApplication) {
        let add = app.buttons["model.host.add_host"].firstMatch
        let scan = app.buttons["model.web_host.scan"].firstMatch
        let photo = app.buttons["model.web_host.photo"].firstMatch
        XCTAssertTrue(add.waitForExistence(timeout: 6))
        XCTAssertFalse(scan.exists || photo.exists || app.staticTexts["model.web_host.first_steps"].exists)
        for _ in 0..<4 where !add.isHittable { app.swipeDown() }
        XCTAssertTrue(add.isHittable)
        add.tap()
        XCTAssertTrue(scan.waitForExistence(timeout: 6) && scan.isHittable && photo.isHittable)
        let back = app.buttons["model.host.add_close"].firstMatch
        XCTAssertTrue(back.isHittable)
        XCTAssertEqual(back.label, "返回已配对的电脑")
        // Peer-level LAN direct card is expanded immediately without an extra click.
        let address = app.textFields["model.web_host.url_field"].firstMatch
        for _ in 0..<3 where !address.isHittable { app.swipeUp() }
        XCTAssertTrue(address.waitForExistence(timeout: 5) && address.isHittable)
    }

    @MainActor
    private func isolatedConversation(port targetPort: UInt16, token access: String, path suffix: String,
                                      body: [String: Any]? = nil, status: Int = 200,
                                      handoffKey: String? = nil) async throws -> [String: Any] {
        let base = "http://127.0.0.1:\(targetPort)/api/chat/conversations"
        var request = URLRequest(url: try XCTUnwrap(URL(string: base + suffix)), timeoutInterval: 15)
        request.setValue("Bearer " + access, forHTTPHeaderField: "Authorization")
        if let handoffKey { request.setValue(handoffKey, forHTTPHeaderField: "X-Nola-Handoff-Key") }
        if let body {
            request.httpMethod = "POST"
            request.httpBody = try JSONSerialization.data(withJSONObject: body)
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        }
        let (data, response) = try await URLSession.shared.data(for: request)
        XCTAssertEqual((response as? HTTPURLResponse)?.statusCode, status)
        return try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
    }

    @MainActor
    func testHostValidationStaysAboveKeyboard() async throws {
        #if targetEnvironment(simulator)
        continueAfterFailure = false
        let app = XCUIApplication()
        defer { app.terminate() }
        app.launchArguments = ["-ui-testing", "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN"]
        applyVisualAppearance(to: app)
        app.launchEnvironment["NOLA_UI_TEST_RUN_ID"] = "ios-host-validation-\(UUID().uuidString)"
        app.launch()
        tapRootTab("connections", in: app)
        XCTAssertTrue(app.buttons["model.setup.source.2"].waitForExistence(timeout: 6))
        guard try verifyManualHostEntry(in: app) else { return }
        let env = ProcessInfo.processInfo.environment
        if env["NOLA_UI_TEST_HANDOFF"] == "1",
           let port = env["NOLA_UI_TEST_HOST_PORT"].flatMap(UInt16.init), let token = env["NOLA_UI_TEST_HOST_TOKEN"] {
            let created = try await isolatedConversation(port: port, token: token, path: "",
                body: ["title": "Pair-" + UUID().uuidString.prefix(8), "permissionProfile": "cautious"])
            let owner = try XCTUnwrap((created["conversationId"] ?? created["id"]) as? String)
            let directory = app.buttons["model.host.active.conversations"].firstMatch
            XCTAssertTrue(directory.isHittable, "The verified computer must offer handoff without scrolling or reopening")
            directory.tap()
            let row = app.buttons["chat.handoff.select." + owner]
            XCTAssertTrue(row.waitForExistence(timeout: 12))
            saveEvidenceScreenshot("ios-connected-directory.png")
            XCTAssertTrue(row.wait(for: \.isHittable, toEqual: true, timeout: 4))
            row.tap()
            let confirm = app.buttons["chat.handoff.confirm"]
            XCTAssertTrue(confirm.waitForExistence(timeout: 6))
            confirm.tap()
            let input = app.descendants(matching: .any)["chat.handoff.input"].firstMatch
            XCTAssertTrue(input.waitForExistence(timeout: 16))
            let acquired = try await isolatedConversation(port: port, token: token, path: "/\(owner)/handoff")
            XCTAssertEqual(acquired["active"] as? Bool, true)
            app.buttons["chat.handoff.release"].tap()
            let release = app.alerts.firstMatch.buttons["chat.handoff.return"].firstMatch
            XCTAssertTrue(release.waitForExistence(timeout: 5))
            release.tap()
            XCTAssertTrue(row.waitForExistence(timeout: 12))
            let returned = try await isolatedConversation(port: port, token: token, path: "/\(owner)/handoff")
            XCTAssertEqual(returned["active"] as? Bool, false)
            app.buttons["chat.handoff.close"].tap()
            XCTAssertTrue(directory.waitForExistence(timeout: 8))
        }
        openAdditionalPairingMethods(in: app)
        XCTAssertFalse(app.buttons["model.web_host.forget_pairing"].firstMatch.exists)
        XCTAssertFalse(app.buttons["model.host.active.conversations"].firstMatch.exists)
        saveEvidenceScreenshot("ios-connected-add-computer.png")
        app.buttons["model.host.add_close"].firstMatch.tap()
        XCTAssertTrue(app.buttons["model.web_host.scan"].firstMatch.waitForNonExistence(timeout: 5))
        let active = app.buttons["model.host.active.conversations"].firstMatch
        XCTAssertTrue(active.waitForExistence(timeout: 6) && active.wait(for: \.isHittable, toEqual: true, timeout: 6))
        forgetTestHost(in: app)
        #endif
    }

    private func verifyManualHostEntry(in app: XCUIApplication) throws -> Bool {
        let entry = app.buttons.matching(NSPredicate(format: "identifier IN %@",
            ["model.web_host.scan", "model.host.add_host"])).firstMatch
        XCTAssertTrue(entry.waitForExistence(timeout: 8))
        let add = app.buttons["model.host.add_host"].firstMatch
        if add.exists {
            // Existing pairings can survive a previous interrupted test. Add
            // the isolated host without editing or removing a saved address.
            openAdditionalPairingMethods(in: app)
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
        app.buttons["model.setup.source.0"].tap()
        let keep = app.alerts.firstMatch.buttons["model.setup.keep_editing"].firstMatch
        XCTAssertTrue(keep.waitForExistence(timeout: 4))
        keep.tap()
        XCTAssertEqual(address.value as? String, endpoint)
        guard testPort != nil else { return false }
        let token = try XCTUnwrap(ProcessInfo.processInfo.environment["NOLA_UI_TEST_HOST_TOKEN"])
        let tokenField = app.secureTextFields["model.web_host.token_field"].firstMatch
        for _ in 0..<3 where !tokenField.isHittable { app.swipeUp() }
        XCTAssertTrue(tokenField.isHittable)
        tokenField.tap()
        tokenField.typeText(token + "\n")
        // The verified card and its action should be visible immediately.
        let verified = app.descendants(matching: .any)["model.web_host.verified"].firstMatch
        XCTAssertTrue(verified.waitForExistence(timeout: 20),
                      "The local Rust host must verify the entered address. \(error.exists ? error.label : "")")
        XCTAssertTrue(app.frame.contains(verified.frame))
        let directory = app.buttons["model.host.active.conversations"].firstMatch
        XCTAssertTrue(directory.waitForExistence(timeout: 8))
        let ready = directory.wait(for: \.isHittable, toEqual: true, timeout: 4)
        saveEvidenceScreenshot("ios-connected-test-host.png")
        XCTAssertTrue(ready, "The handoff row must be tappable after verification. \(directory.frame), viewport \(app.frame)")
        return true
    }

    private func forgetTestHost(in app: XCUIApplication) {
        let verified = app.descendants(matching: .any)["model.web_host.verified"].firstMatch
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
            tapRootTab("connections", in: app)
            XCTAssertTrue(app.buttons["model.setup.source.2"].waitForExistence(timeout: 6))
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
            // Peer-level LAN direct fields are visible by default alongside relay QR pairing.
            XCTAssertTrue(address.waitForExistence(timeout: 5))
            XCTAssertTrue(connect.waitForExistence(timeout: 5))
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
            openAdditionalPairingMethods(in: app)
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
                                      ("添加模型", app.buttons["model.connection.add"])] {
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
        let search = app.textFields["chat.conversations.search"]
        search.tap()
        search.typeText("not-in-any-draft")
        let reset = app.buttons["chat.conversations.reset"]
        XCTAssertTrue(reset.waitForExistence(timeout: 6) && reset.isHittable)
        saveEvidenceScreenshot("ios-draft-no-match.png")
        reset.tap()
        XCTAssertTrue(rows.firstMatch.waitForExistence(timeout: 6))
        XCTAssertEqual(rows.count, 1)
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

    @MainActor
    func testWorkspaceAfterProcessRelaunch() throws {
        #if targetEnvironment(simulator)
        continueAfterFailure = false
        let app = XCUIApplication()
        let files = FileManager.default
        let run = "ios-workspace-" + UUID().uuidString
        let root = URL(fileURLWithPath: "/tmp").appendingPathComponent(run)
        let containers = root.appendingPathComponent("Containers/Data/Application")
        let old = containers.appendingPathComponent(UUID().uuidString)
        let new = containers.appendingPathComponent(UUID().uuidString)
        let support = "Library/Application Support/Nola"
        try files.createDirectory(at: old.appendingPathComponent(support), withIntermediateDirectories: true)
        defer {
            app.terminate()
            try? files.removeItem(at: root)
        }
        app.launchArguments = ["-ui-testing", "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN"]
        applyVisualAppearance(to: app)
        app.launchEnvironment["NOLA_UI_TEST_RUN_ID"] = run
        func launch(_ container: URL) {
            app.launchEnvironment["NOLA_REAL_IOS_UI_DATABASE_PATH"] =
                container.appendingPathComponent(support).appendingPathComponent("nola-product.db").path
            app.launch()
            tapRootTab("chat", in: app)
        }
        launch(old)
        let add = app.buttons["chat.conversations.new"]
        XCTAssertTrue(add.waitForExistence(timeout: 12))
        add.tap()
        let input = app.textViews["chat.composer.input"]
        XCTAssertTrue(input.waitForExistence(timeout: 8))
        input.tap()
        input.typeText("/status")
        app.buttons["chat.navigation.back"].tap()
        let rows = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'chat.conversation.'"))
        let saved = rows.matching(NSPredicate(format: "label CONTAINS %@", "草稿")).firstMatch
        XCTAssertTrue(saved.waitForExistence(timeout: 8))
        let id = saved.identifier
        app.terminate()

        // First prove a normal relaunch preserves the conversation, then
        // move its container while the application process is stopped.
        launch(old)
        let row = app.buttons[id]
        XCTAssertTrue(row.waitForExistence(timeout: 10))
        app.terminate()
        try files.moveItem(at: old, to: new)
        launch(new)
        XCTAssertTrue(row.waitForExistence(timeout: 10))
        row.tap()
        XCTAssertTrue(input.waitForExistence(timeout: 8))
        let restored = XCTNSPredicateExpectation(predicate: NSPredicate(format: "value == %@", "/status"), object: input)
        XCTAssertEqual(XCTWaiter.wait(for: [restored], timeout: 6), .completed)
        let send = app.buttons["chat.composer.send"]
        XCTAssertTrue(send.wait(for: \.isEnabled, toEqual: true, timeout: 6))
        send.tap()
        let current = app.descendants(matching: .any)
            .matching(NSPredicate(format: "label CONTAINS %@", new.lastPathComponent)).firstMatch
        XCTAssertTrue(current.waitForExistence(timeout: 8), "The reopened conversation must resolve the new working folder")
        let owner = String(id.dropFirst("chat.conversation.".count))
        XCTAssertTrue(current.label.localizedCaseInsensitiveContains(owner))
        XCTAssertFalse(current.label.localizedCaseInsensitiveContains(old.lastPathComponent))
        XCTAssertFalse(app.buttons["chat.configureModel"].exists)
        let expand = app.buttons["chat.command.expand"]
        XCTAssertTrue(expand.isHittable)
        XCTAssertGreaterThanOrEqual(expand.frame.height.nextUp, 44)
        XCTAssertTrue(app.buttons["chat.command.copy"].isHittable)
        saveEvidenceScreenshot("ios-workspace-reopened.png")
        expand.tap()
        let close = app.navigationBars.buttons["关闭"].firstMatch
        XCTAssertTrue(close.waitForExistence(timeout: 5))
        XCTAssertTrue(current.waitForExistence(timeout: 5))
        saveEvidenceScreenshot("ios-workspace-reader.png")
        close.tap()
        let dismiss = app.buttons["chat.command.close"]
        XCTAssertTrue(dismiss.waitForExistence(timeout: 5))
        dismiss.tap()
        XCTAssertTrue(app.buttons["chat.configureModel"].waitForExistence(timeout: 5))
        XCTAssertFalse(current.exists)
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

    func testBotIdentitySurvivesEditingAndRelaunch() throws {
        let app = XCUIApplication()
        defer { app.terminate() }
        app.launchArguments = ["-ui-testing"]
        applyVisualAppearance(to: app)
        app.launchEnvironment["NOLA_UI_TEST_RUN_ID"] = "ios-bot-identity-\(UUID().uuidString)"
        func control(_ id: String) throws -> XCUIElement {
            let element = app.descendants(matching: .any)[id].firstMatch
            return try XCTUnwrap(element.waitForExistence(timeout: 10) ? element : nil, "Missing " + id)
        }
        func openBots() throws {
            app.launch()
            tapRootTab("settings", in: app)
            try control("settings.category.bots").tap()
        }
        let name = "Research"
        let role = "Review progress\nFlag risks"
        let tags = "Work, Weekly"
        try openBots()
        try control("settings.bots.add").tap()
        for (key, value) in [("name", name), ("role", role), ("tags", tags)] {
            let field = try control("settings.bots.editor." + key)
            field.tap()
            field.typeText(value)
        }
        let save = app.buttons["settings.bots.editor.save"].firstMatch
        XCTAssertTrue(save.waitForExistence(timeout: 5) && save.isEnabled)
        save.tap()
        _ = try control("settings.bots.edit")
        app.terminate()
        try openBots()
        let edit = try control("settings.bots.edit")
        XCTAssertEqual(edit.value as? String, name)
        saveEvidenceScreenshot("ios-bot-list.png")
        edit.tap()
        XCTAssertEqual(try control("settings.bots.editor.name").value as? String, name)
        XCTAssertEqual(try control("settings.bots.editor.role").value as? String, role)
        XCTAssertEqual(try control("settings.bots.editor.tags").value as? String, tags)
        XCTAssertTrue(save.waitForExistence(timeout: 5))
        XCTAssertFalse(save.isEnabled)
        saveEvidenceScreenshot("ios-bot-reopened.png")
        try control("settings.bots.editor.cancel").tap()
        XCTAssertTrue(try control("settings.bots.edit").isHittable)
    }

    func testSettingsAndLibraryDestinations() throws {
        #if targetEnvironment(simulator)
        continueAfterFailure = false
        let app = XCUIApplication()
        defer { app.terminate() }
        app.launchArguments = ["-ui-testing", "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN"]
        applyVisualAppearance(to: app)
        app.launchEnvironment["NOLA_UI_TEST_RUN_ID"] = "ios-settings-\(UUID().uuidString)"
        app.launch()

        func visible(_ id: String) -> XCUIElement {
            let view = app.descendants(matching: .any)[id].firstMatch
            XCTAssertTrue(view.waitForExistence(timeout: 10), id)
            return view
        }
        func opened(_ category: String, _ id: String) {
            visible("settings.category." + category).tap()
            _ = visible(id)
            saveEvidenceScreenshot("ios-settings-" + category + ".png")
        }
        func back() {
            let button = app.navigationBars.buttons.firstMatch
            XCTAssertTrue(button.waitForExistence(timeout: 5) && button.isHittable)
            button.tap()
        }
        func checkTab(_ id: String, page: String) {
            let tab = visible(id)
            XCTAssertTrue(tab.isHittable, id)
            tab.tap()
            XCTAssertTrue(tab.wait(for: \.isSelected, toEqual: true, timeout: 4), id)
            saveEvidenceScreenshot("ios-" + page + ".png")
        }

        tapRootTab("settings", in: app)
        opened("general", "settings.general.language")
        app.swipeUp()
        saveEvidenceScreenshot("ios-settings-general-lower.png")
        back()
        opened("bots", "settings.bots.add")
        visible("settings.bots.add").tap()
        _ = visible("settings.bots.editor.name")
        saveEvidenceScreenshot("ios-bot-create.png")
        app.swipeUp()
        saveEvidenceScreenshot("ios-bot-behavior.png")
        visible("settings.bots.editor.cancel").tap()
        back()
        opened("agent", "intelligence.capabilities.kind.skills")
        app.swipeUp()
        saveEvidenceScreenshot("ios-capabilities-scrolled.png")
        for kind in ["mcp", "tools", "plugins", "skills"] {
            checkTab("intelligence.capabilities.kind." + kind, page: "capabilities-" + kind)
        }
        back()
        opened("permissionsAndData", "settings.permissions.tab.dataBoundary")
        for tab in ["toolPermissions", "savedRules", "dataBoundary"] {
            checkTab("settings.permissions.tab." + tab, page: "permissions-" + tab)
        }
        back()
        opened("about", "settings.diagnostics.logs")
        back()
        tapRootTab("information", in: app)
        visible("information.memory").tap()
        _ = visible("screen.intelligence")
        saveEvidenceScreenshot("ios-library-memory.png")
        back()
        visible("information.sources").tap()
        _ = visible("data.center.source.contacts")
        saveEvidenceScreenshot("ios-library-sources.png")
        back()
        _ = visible("information.memory")
        #else
        throw XCTSkip("Requires a disposable simulator workspace")
        #endif
    }

    func testCapabilityLibraryEditsAndSearch() throws {
        #if targetEnvironment(simulator)
        continueAfterFailure = false
        let app = XCUIApplication()
        defer { app.terminate() }
        app.launchArguments = ["-ui-testing", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        app.launchEnvironment["NOLA_UI_TEST_RUN_ID"] = "ios-library-\(UUID().uuidString)"
        applyVisualAppearance(to: app)
        let prefix = "intelligence.capabilities."
        let name = "release-check-245"
        func control(_ id: String) -> XCUIElement {
            let element = app.descendants(matching: .any)[prefix + id].firstMatch
            XCTAssertTrue(element.waitForExistence(timeout: 8), id)
            return element
        }
        func open() {
            app.launch()
            tapRootTab("settings", in: app)
            let entry = app.buttons["settings.category.agent"]
            XCTAssertTrue(entry.waitForExistence(timeout: 10))
            entry.tap()
            _ = control("search")
        }
        func search(_ query: String) {
            let field = control("search")
            field.tap()
            field.typeText(query + "\n")
        }
        open()
        search("missing-42ab")
        let clear = control("resetSearch")
        saveEvidenceScreenshot("ios-skills-no-match.png")
        clear.tap()
        XCTAssertTrue(clear.waitForNonExistence(timeout: 6))
        control("add").tap()
        let create = control("createSkill")
        saveEvidenceScreenshot("ios-skills-actions.png")
        create.tap()
        let title = control("editor.name")
        title.tap()
        title.typeText(name)
        let detail = control("editor.description")
        detail.tap()
        detail.typeText("Review the release notes")
        let save = app.buttons[prefix + "editor.save"].firstMatch
        XCTAssertTrue(save.waitForExistence(timeout: 6))
        XCTAssertFalse(save.isEnabled, "A title alone isn't an executable skill")
        let instructions = control("editor.instructions")
        instructions.tap()
        instructions.typeText("Read the release notes and summarize visible changes.")
        saveEvidenceScreenshot("ios-skills-editor.png")
        XCTAssertTrue(save.isEnabled)
        save.tap()
        XCTAssertTrue(save.waitForNonExistence(timeout: 10))
        app.terminate()
        open()
        search("check-245")
        let edited = app.buttons.matching(NSPredicate(format: "identifier ENDSWITH '.edit' AND label ==[c] %@", name)).firstMatch
        XCTAssertTrue(edited.waitForExistence(timeout: 8))
        let original = edited.identifier
        saveEvidenceScreenshot("ios-skills-filtered.png")
        edited.tap()
        XCTAssertEqual((control("editor.name").value as? String)?.lowercased(), name)
        control("editor.cancel").tap()
        XCTAssertTrue(app.buttons[original].waitForExistence(timeout: 5))
        control("kind.mcp").tap()
        let addServer = control("add")
        XCTAssertFalse(app.textFields[prefix + "search"].exists)
        addServer.tap()
        let serverName = control("editor.name")
        serverName.tap()
        serverName.typeText("Release checks")
        let url = control("editor.endpoint")
        url.tap()
        url.typeText("missing-scheme")
        _ = control("editor.invalidEndpoint")
        saveEvidenceScreenshot("ios-mcp-invalid.png")
        XCTAssertTrue(save.waitForExistence(timeout: 5))
        XCTAssertFalse(save.isEnabled)
        control("editor.cancel").tap()
        let discard = app.alerts.buttons["Discard"]
        XCTAssertTrue(discard.waitForExistence(timeout: 6))
        discard.tap()
        XCTAssertTrue(url.waitForNonExistence(timeout: 6))
        XCTAssertTrue(addServer.isHittable)
        #else
        throw XCTSkip("Requires a disposable simulator workspace")
        #endif
    }

    func testWikiOnlyChatAppearsInLibraryAfterRelaunch() throws {
        #if targetEnvironment(simulator)
        continueAfterFailure = false
        let app = XCUIApplication()
        defer { app.terminate() }
        app.launchArguments = ["-ui-testing", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        applyVisualAppearance(to: app)
        app.launchEnvironment["NOLA_UI_TEST_RUN_ID"] = "ios-wiki-\(UUID().uuidString)"
        app.launch()
        tapRootTab("chat", in: app)
        let newChat = app.buttons["chat.conversations.new"]
        XCTAssertTrue(newChat.waitForExistence(timeout: 10))
        newChat.tap()
        let input = app.textViews["chat.composer.input"]
        XCTAssertTrue(input.waitForExistence(timeout: 8))
        input.tap()
        input.typeText("First launch checklist")
        app.buttons["chat.topbar.more"].tap()
        app.buttons["chat.conversation.details"].tap()
        app.buttons["chat.work_tools.context"].tap()
        let save = app.buttons["chat.context.save"]
        XCTAssertTrue(save.waitForExistence(timeout: 5))
        XCTAssertFalse(save.isEnabled)
        app.buttons["chat-context-pane-knowledge"].tap()
        let wiki = app.textViews["chat-context-wiki"]
        for _ in 0..<5 where !wiki.isHittable { app.swipeUp() }
        XCTAssertTrue(wiki.isHittable)
        wiki.tap()
        let marker = "Release code LIME-4241"
        wiki.typeText(marker)
        XCTAssertTrue(save.isEnabled)
        save.tap()
        XCTAssertTrue(save.waitForNonExistence(timeout: 8))
        app.terminate()
        app.launch()
        tapRootTab("information", in: app)
        let knowledge = app.buttons["information.knowledge"]
        XCTAssertTrue(knowledge.waitForExistence(timeout: 8))
        knowledge.tap()
        let row = app.buttons.matching(NSPredicate(format: "label CONTAINS %@", marker)).firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 8))
        saveEvidenceScreenshot("ios-knowledge-wiki.png")
        row.tap()
        let source = app.buttons["knowledge.open"].firstMatch
        XCTAssertTrue(source.waitForExistence(timeout: 6))
        saveEvidenceScreenshot("ios-knowledge-expanded.png")
        source.tap()
        XCTAssertTrue(input.waitForExistence(timeout: 8))
        XCTAssertEqual(input.value as? String, "First launch checklist")
        #else
        throw XCTSkip("Requires a disposable simulator conversation")
        #endif
    }

    func testDeterministicFullAppLaunchClickThroughAndChatComposerTyping() throws {
        #if targetEnvironment(simulator)
        continueAfterFailure = false
        let runID = "ios-full-ui-click-\(UUID().uuidString)"
        let app = XCUIApplication()
        defer { app.terminate() }
        app.launchArguments = ["-ui-testing", "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN"]
        applyVisualAppearance(to: app)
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
            let knowledge = app.buttons["chat-context-pane-knowledge"]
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

        tapRootTab("connections", in: app)
        app.buttons["model.setup.source.0"].tap()

        openAPIProviderEditor(in: app)
        let endpointField = app.textFields["model.setup.endpoint"]
        XCTAssertTrue(endpointField.waitForExistence(timeout: 8), "Models screen must render endpoint input")
        saveEvidenceScreenshot("ios-xcuitest-models.png")

        for sourceIdx in [1, 2, 0] {
            let sourceTab = app.buttons["model.setup.source.\(sourceIdx)"]
            XCTAssertTrue(sourceTab.waitForExistence(timeout: 4) && sourceTab.isHittable)
            sourceTab.tap()
            if sourceIdx == 0 {
                let discard = app.alerts.firstMatch.buttons["model.setup.discard"].firstMatch
                if discard.waitForExistence(timeout: 2) { discard.tap() }
            }
            XCTAssertTrue(sourceTab.isSelected, "Tapping a source must select it")
            if sourceIdx == 1 {
                XCTAssertTrue(app.textFields["model.local.search"].waitForExistence(timeout: 5))
                XCTAssertTrue(endpointField.waitForNonExistence(timeout: 5))
                saveEvidenceScreenshot("ios-xcuitest-local-models.png")
            }
            if sourceIdx == 2 {
                XCTAssertTrue(app.buttons["model.host.lan.discover"].waitForExistence(timeout: 5))
                XCTAssertTrue(app.textFields["model.local.search"].waitForNonExistence(timeout: 5))
                saveEvidenceScreenshot("ios-xcuitest-host.png")
                if try verifyManualHostEntry(in: app) { forgetTestHost(in: app) }
            }
        }
        app.terminate()
        app.launchArguments = ["-ui-testing", "-AppleLanguages", "(ko)", "-AppleLocale", "ko_KR"]
        applyVisualAppearance(to: app)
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
        let theme = ProcessInfo.processInfo.environment["NOLA_IOS_VISUAL_APPEARANCE"] == "dark" ? "dark" : "light"
        saveEvidenceScreenshot("ios-contacts-detail-\(theme).png")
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
        let extraPort = env["NOLA_UI_TEST_OTHER_HOST_PORT"].flatMap(UInt16.init)
        let extraToken = env["NOLA_UI_TEST_OTHER_HOST_TOKEN"]
        let extraID = env["NOLA_UI_TEST_OTHER_HOST_ID"]
        let hasSecond = env.keys.contains { $0.hasPrefix("NOLA_UI_TEST_OTHER_HOST_") }
        if hasSecond {
            guard let extraPort, extraPort > 0, extraPort != port,
                  let extraID, !extraID.isEmpty, extraID != env["NOLA_UI_TEST_HOST_ID"],
                  extraToken?.isEmpty == false else {
                XCTFail("Provide two distinct isolated Hosts with complete credentials")
                return
            }
        }
        func host(_ suffix: String, _ body: [String: Any]? = nil, status: Int = 200,
                  handoffKey: String? = nil, second: Bool = false) async throws -> [String: Any] {
            let targetPort = try XCTUnwrap(second ? extraPort : port)
            let access = try XCTUnwrap(second ? extraToken : token)
            return try await isolatedConversation(port: targetPort, token: access, path: suffix, body: body,
                                                  status: status, handoffKey: handoffKey)
        }
        let restored = env["NOLA_UI_TEST_HISTORY_ID"]
        let tag = env["NOLA_UI_TEST_HISTORY_TITLE"] ?? ("Handoff-" + String(UUID().uuidString.prefix(8)))
        let other = try await host("", ["title": "规划下周迭代", "permissionProfile": "cautious"])
        let otherID = try XCTUnwrap((other["conversationId"] ?? other["id"]) as? String)
        let owner: String
        if let restored {
            owner = restored
        } else {
            let created = try await host("", ["title": tag, "permissionProfile": "cautious"])
            owner = try XCTUnwrap((created["conversationId"] ?? created["id"]) as? String)
        }
        XCTAssertNotNil(UUID(uuidString: owner))
        let app = try launchDirectoryHost(chinese: env["NOLA_UI_TEST_HOST_LANGUAGE"] != "en", includeSecondComputer: hasSecond)
        defer { app.terminate() }
        let pick = app.buttons["chat.conversations.host"]
        XCTAssertTrue(pick.waitForExistence(timeout: 10))
        XCTAssertTrue(pick.isHittable)
        let create = app.buttons["chat.conversations.new"].firstMatch
        XCTAssertTrue(create.isHittable)
        XCTAssertEqual(pick.frame.midY, create.frame.midY, accuracy: 2)
        XCTAssertGreaterThanOrEqual(pick.frame.width, 44)
        XCTAssertLessThanOrEqual(pick.frame.maxX, create.frame.minX + 1)
        saveEvidenceScreenshot("ios-handoff-entry.png")
        let otherKey = UUID().uuidString
        let held = try await host("/\(otherID)/handoff", ["action": "acquire"], handoffKey: otherKey)
        XCTAssertEqual(held["owned"] as? Bool, true)
        pick.tap()
        let row = app.buttons["chat.handoff.select." + owner]
        XCTAssertTrue(row.waitForExistence(timeout: 15), app.debugDescription)
        let unavailable = app.buttons["chat.handoff.select." + otherID]
        XCTAssertTrue(unavailable.waitForExistence(timeout: 5))
        XCTAssertFalse(unavailable.isEnabled)
        saveEvidenceScreenshot("ios-handoff-host.png")
        let search = app.textFields["chat.handoff.search"].firstMatch
        XCTAssertTrue(search.waitForExistence(timeout: 5))
        search.tap()
        search.typeText(restored == nil ? "handoff" : "nola")
        XCTAssertTrue(unavailable.waitForNonExistence(timeout: 5))
        XCTAssertTrue(row.isEnabled)
        saveEvidenceScreenshot("ios-handoff-search.png")
        row.tap()
        let confirm = app.buttons["chat.handoff.confirm"]
        XCTAssertTrue(confirm.waitForExistence(timeout: 8), app.debugDescription)
        let confirmedID = app.descendants(matching: .any)
            .matching(NSPredicate(format: "label == %@", owner)).firstMatch
        XCTAssertTrue(confirmedID.waitForExistence(timeout: 5))
        XCTAssertTrue(confirmedID.isHittable)
        saveEvidenceScreenshot("ios-handoff-confirm.png")
        let before = try await host("/\(owner)/handoff")
        XCTAssertEqual(before["active"] as? Bool, false)
        app.buttons["chat.handoff.cancel"].tap()
        XCTAssertTrue(row.waitForExistence(timeout: 8))
        let otherRelease = try await host("/\(otherID)/handoff", ["action": "release"], handoffKey: otherKey)
        XCTAssertEqual(otherRelease["active"] as? Bool, false)
        row.tap()
        XCTAssertTrue(confirm.waitForExistence(timeout: 8))
        confirm.tap()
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
        if restored != nil {
            let marker = try XCTUnwrap(env["NOLA_UI_TEST_HISTORY_MARKER"])
            let prior = app.descendants(matching: .any)
                .matching(NSPredicate(format: "label CONTAINS %@ OR value CONTAINS %@", marker, marker)).firstMatch
            XCTAssertTrue(prior.waitForExistence(timeout: 8) && app.frame.intersects(prior.frame),
                          "The previous message must be visible after takeover")
        }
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
            let queued = ["Check the charts", "Check the title"]
            var queuedIDs: [String] = []
            for (index, message) in queued.enumerated() {
                field.tap()
                field.typeText(message)
                XCTAssertTrue(send.wait(for: \.isEnabled, toEqual: true, timeout: 5))
                send.tap()
                let until = ContinuousClock.now + .seconds(10)
                var items: [[String: Any]] = []
                repeat {
                    let snapshot = try await host("/\(owner)/runtime-snapshot")
                    items = try XCTUnwrap(snapshot["queued_messages"] as? [[String: Any]])
                    if items.count > index { break }
                    try await Task.sleep(for: .milliseconds(150))
                } while ContinuousClock.now < until
                XCTAssertEqual(items.compactMap { $0["content"] as? String }, Array(queued.prefix(index + 1)))
                queuedIDs.append(try XCTUnwrap(items.last?["id"] as? String))
            }
            let jump = app.buttons["chat.queue.jump"]
            XCTAssertTrue(jump.wait(for: \.isHittable, toEqual: true, timeout: 4))
            jump.tap()
            for id in queuedIDs.reversed() {
                let remove = app.buttons["chat.queue.remove." + id]
                XCTAssertTrue(remove.wait(for: \.isHittable, toEqual: true, timeout: 4))
                if id == queuedIDs.last { saveEvidenceScreenshot("ios-handoff-queue.png") }
                remove.tap()
                XCTAssertTrue(remove.waitForNonExistence(timeout: 6))
            }
            XCTAssertTrue(option.isHittable)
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
        // UIKit may expose native actions by their spoken title only.
        let side = app.buttons.matching(NSPredicate(format: "identifier == %@ OR label == %@",
            "chat.side.open", env["NOLA_UI_TEST_HOST_LANGUAGE"] == "en" ? "Side question" : "临时提问")).firstMatch
        XCTAssertTrue(side.waitForExistence(timeout: 5))
        XCTAssertTrue(app.keyboards.firstMatch.waitForNonExistence(timeout: 5))
        XCTAssertTrue(element("chat.id.copy").exists || app.buttons["复制会话 ID"].exists || app.buttons["Copy conversation ID"].exists)
        saveEvidenceScreenshot("ios-handoff-actions.png")
        side.tap()
        let question = element("chat.side.question")
        XCTAssertTrue(question.waitForExistence(timeout: 10))
        let submit = app.buttons["chat.side.submit"]
        XCTAssertTrue(submit.waitForExistence(timeout: 5))
        XCTAssertFalse(submit.isEnabled)
        question.tap()
        question.typeText("SIDE-ONLY")
        XCTAssertTrue(submit.wait(for: \.isEnabled, toEqual: true, timeout: 5))
        saveEvidenceScreenshot("ios-handoff-side.png")
        XCTAssertTrue(submit.isHittable)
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
        let expectedUsers = (restored == nil ? 0 : 1) + (withModel ? 1 : 0)
        XCTAssertEqual(rows.filter { $0["role"] as? String == "user" }.count, expectedUsers)
        let runtime = try await host("/\(owner)/runtime-snapshot")
        XCTAssertTrue((runtime["queued_messages"] as? [[String: Any]] ?? []).isEmpty)
        if env["NOLA_UI_TEST_HANDOFF_RENEW"] == "1" {
            try await Task.sleep(for: .seconds(22))
            let renewed = try await host("/\(owner)/handoff")
            XCTAssertGreaterThan(try XCTUnwrap(renewed["expires_at_ms"] as? Int64),
                                 try XCTUnwrap(lease["expires_at_ms"] as? Int64))
        }
        app.buttons["chat.handoff.release"].tap()
        let discard = app.alerts.firstMatch.buttons["chat.handoff.discard"].firstMatch
        XCTAssertTrue(discard.waitForExistence(timeout: 5), app.debugDescription)
        saveEvidenceScreenshot("ios-handoff-release.png")
        app.alerts.firstMatch.buttons["chat.handoff.keep"].firstMatch.tap()
        XCTAssertTrue(field.waitForExistence(timeout: 8))
        XCTAssertEqual(field.value as? String, draft)
        let retained = try await host("/\(owner)/handoff")
        XCTAssertEqual(retained["active"] as? Bool, true)
        app.buttons["chat.handoff.release"].tap()
        XCTAssertTrue(discard.waitForExistence(timeout: 5))
        discard.tap()
        XCTAssertTrue(row.waitForExistence(timeout: 12), app.debugDescription)
        let released = try await host("/\(owner)/handoff")
        XCTAssertEqual(released["active"] as? Bool, false)
        let accepted = try await host("/\(owner)/queue", ["mode": "queue", "content": "after return"])
        XCTAssertEqual((accepted["item"] as? [String: Any])?["content"] as? String, "after return")
        XCTAssertTrue(field.waitForNonExistence(timeout: 5))
        XCTAssertTrue(row.wait(for: \.isHittable, toEqual: true, timeout: 6))
        let close = app.buttons["chat.handoff.close"].firstMatch
        XCTAssertTrue(close.waitForExistence(timeout: 6) && close.isHittable)
        XCTAssertTrue(search.waitForExistence(timeout: 6) && search.isHittable)
        XCTAssertEqual(search.value as? String, restored == nil ? "handoff" : "nola")
        saveEvidenceScreenshot("ios-handoff-returned.png")
        if let extraID, let extraPort {
            let otherHostChat = try await host("", ["title": tag, "permissionProfile": "cautious"], second: true)
            let remoteID = try XCTUnwrap((otherHostChat["conversationId"] ?? otherHostChat["id"]) as? String)
            let otherRow = app.buttons["chat.handoff.select." + remoteID]
            let chooser = app.buttons["chat.handoff.switch"].firstMatch
            let remote = app.buttons["chat.handoff.computer." + extraID]
            chooser.tap()
            XCTAssertTrue(remote.waitForExistence(timeout: 6))
            XCTAssertTrue(remote.label.contains(String(extraPort)), "Same-name computers must show a disambiguating address")
            saveEvidenceScreenshot("ios-handoff-computers.png")
            app.buttons["chat.handoff.computer.cancel"].tap()
            XCTAssertTrue(row.waitForExistence(timeout: 6))
            chooser.tap()
            XCTAssertTrue(remote.waitForExistence(timeout: 6))
            remote.tap()
            XCTAssertTrue(otherRow.waitForExistence(timeout: 12), app.debugDescription)
            XCTAssertFalse(row.exists)
            saveEvidenceScreenshot("ios-handoff-second-host.png")
            otherRow.tap()
            XCTAssertTrue(confirm.waitForExistence(timeout: 6))
            app.buttons["chat.handoff.cancel"].tap()
            XCTAssertTrue(otherRow.waitForExistence(timeout: 6))
            let beforeAcquisition = try await host("/\(remoteID)/handoff", second: true)
            XCTAssertEqual(beforeAcquisition["active"] as? Bool, false)
            otherRow.tap()
            XCTAssertTrue(confirm.waitForExistence(timeout: 6))
            confirm.tap()
            XCTAssertTrue(field.waitForExistence(timeout: 15))
            let acquired = try await host("/\(remoteID)/handoff", second: true)
            let original = try await host("/\(owner)/handoff")
            XCTAssertEqual(acquired["active"] as? Bool, true)
            XCTAssertEqual(original["active"] as? Bool, false)
            app.buttons["chat.handoff.release"].tap()
            let returnButton = app.alerts.firstMatch.buttons["chat.handoff.return"].firstMatch
            XCTAssertTrue(returnButton.waitForExistence(timeout: 5))
            returnButton.tap()
            XCTAssertTrue(otherRow.waitForExistence(timeout: 12))
            let returned = try await host("/\(remoteID)/handoff", second: true)
            XCTAssertEqual(returned["active"] as? Bool, false)
        }
        app.buttons["chat.handoff.close"].tap()
        tapRootTab("connections", in: app)
        let throughComputer = app.buttons["model.host.active.conversations"].firstMatch
        XCTAssertTrue(throughComputer.waitForExistence(timeout: 10), app.debugDescription)
        XCTAssertTrue(throughComputer.isHittable)
        XCTAssertTrue(app.buttons["model.host.active.switch_workspace"].firstMatch.isHittable)
        XCTAssertTrue(app.buttons["model.host.active.view_models"].firstMatch.isHittable)
        saveEvidenceScreenshot("ios-handoff-connections.png")
        throughComputer.tap()
        XCTAssertTrue(row.waitForExistence(timeout: 10))
        XCTAssertTrue(row.isEnabled)
        XCTAssertTrue(unavailable.waitForExistence(timeout: 5))
        XCTAssertTrue(unavailable.isEnabled, "The released conversation must be available from Connections")
        app.buttons["chat.handoff.close"].tap()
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
        let planned = scenario == "stop"
            ? [first, second, "稍后检查第三项。", "确认最后一项。"]
            : [first, second]
        for text in planned { enqueue(text) }
        let before = try await host("/\(owner)/runtime-snapshot")
        let items = try XCTUnwrap(before["queued_messages"] as? [[String: Any]])
        XCTAssertEqual(items.compactMap { $0["content"] as? String }, planned)
        let ids = items.compactMap { $0["id"] as? String }
        guard Set(ids).count == planned.count else { return XCTFail("Each queued message must have a stable ID") }
        XCTAssertTrue(question.exists)
        let firstNow = app.buttons["chat.queue.steer." + ids[0]]
        let secondNow = app.buttons["chat.queue.steer." + ids[1]]
        XCTAssertTrue(secondNow.waitForExistence(timeout: 5))
        XCTAssertTrue(secondNow.label.contains(chinese ? "中断并发送" : "Stop and send"))
        let sentMessages = app.textViews.matching(NSPredicate(format: "value == %@ OR value == %@", first, second))
        XCTAssertEqual(sentMessages.count, 0)
        saveEvidenceScreenshot("ios-queue-\(scenario)-question.png")
        XCTAssertTrue(app.buttons["chat.v2.question.skip"].isHittable, "The question controls must remain reachable while messages are queued")
        if scenario == "stop" {
            let jump = app.buttons["chat.queue.jump"]
            let last = app.buttons["chat.queue.steer." + ids[3]]
            XCTAssertTrue(jump.wait(for: \.isHittable, toEqual: true, timeout: 5))
            XCTAssertFalse(last.isHittable)
            jump.tap()
            XCTAssertTrue(last.wait(for: \.isHittable, toEqual: true, timeout: 5))
            saveEvidenceScreenshot("ios-queue-stop-last.png")
            jump.tap()
            XCTAssertTrue(firstNow.wait(for: \.isHittable, toEqual: true, timeout: 5))
        }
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
        XCTAssertTrue(app.buttons["chat.v2.question.skip"].isHittable)
        XCTAssertTrue(app.buttons["chat.v2.question.option.0"].isHittable)
        XCTAssertTrue(question.isHittable, "The draft keyboard must leave the custom answer reachable")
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
            let preview = app.buttons["chat.queue.preview"]
            XCTAssertTrue(preview.isHittable)
            XCTAssertTrue(preview.label.contains("BLUE"))
            preview.tap()
            XCTAssertTrue(firstNow.wait(for: \.isHittable, toEqual: true, timeout: 4))
            XCTAssertEqual(composer.value as? String, "/now")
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
        case "stop": XCTAssertEqual(remaining, planned)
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
        let actionable = allow.wait(for: \.isHittable, toEqual: true, timeout: 4)
        saveEvidenceScreenshot("ios-command-permission.png")
        XCTAssertTrue(actionable, "Arriving review should reveal the actions when following the latest message")
        let review = app.buttons["chat.permission.sticky_banner.review"]
        XCTAssertFalse(review.exists, "Do not duplicate visible permission actions")
        XCTAssertFalse(app.buttons["chat.scroll.latest"].exists)
        let viewport = app.scrollViews["chat.timeline.viewport"].firstMatch
        if viewport.exists && viewport.frame.height < app.frame.height * 0.8 {
            viewport.swipeDown()
            if review.waitForExistence(timeout: 2) {
                review.tap()
                XCTAssertTrue(allow.wait(for: \.isHittable, toEqual: true, timeout: 3))
                XCTAssertTrue(review.waitForNonExistence(timeout: 3))
            }
        }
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
            "chat.execution.process.toggle", "sleep", chinese ? "运行中" : "Running"
        )).firstMatch
        XCTAssertTrue(running.waitForExistence(timeout: 8), app.debugDescription)
        XCTAssertFalse(running.label.contains("marker.txt"))
        XCTAssertFalse(running.label.contains(chinese ? "1 个运行中" : "1 running"))
        XCTAssertFalse(toolPayload("arguments", in: app).exists, "A tool alone must not auto-open its payload.")
        saveEvidenceScreenshot("ios-command-running.png")
        if env["NOLA_UI_TEST_CANCEL_COMMAND"] == "1" {
            let stop = app.buttons.matching(NSPredicate(format: "identifier == %@ AND label == %@",
                "chat.composer.send", chinese ? "中止生成" : "Stop generation")).firstMatch
            guard stop.exists else { XCTFail("The command finished before cancellation."); return }
            stop.tap()
            let cancelled = app.buttons.matching(NSPredicate(format: "identifier == %@ AND label CONTAINS %@",
                "chat.execution.process.toggle", chinese ? "已取消" : "Cancelled")).firstMatch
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

    /// Opt in only for a real Host model which streams public reasoning.
    /// Exercise the already-running turn without making another model request.
    private func inspectLiveReasoning(in app: XCUIApplication, choice: String) {
        let activity = app.buttons["chat.execution.process.toggle"]
        let summary = app.descendants(matching: .any).matching(identifier: "chat.assistant.thinking").firstMatch
        // A fast reasoning segment can open and close between XCTest's
        // default polling intervals. Capture it before reading other controls.
        let deadline = ContinuousClock.now + .seconds(60)
        while !summary.exists && ContinuousClock.now < deadline { Thread.sleep(forTimeInterval: 0.06) }
        guard ContinuousClock.now < deadline else {
            XCTFail("No public reasoning was visible while streaming.")
            return
        }
        saveEvidenceScreenshot("ios-reasoning-streaming.png")
        XCTAssertEqual(app.buttons.matching(identifier: "chat.execution.process.toggle").count, 1)
        XCTAssertFalse(toolPayload("arguments", in: app).exists)
        if choice == "auto" { return }
        activity.tap()
        XCTAssertTrue(summary.waitForNonExistence(timeout: 4))
        if choice == "open" {
            activity.tap()
            XCTAssertTrue(summary.waitForExistence(timeout: 4))
        }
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
        let reasoningChoice = env["NOLA_UI_TEST_REASONING"]
        if let reasoningChoice {
            XCTAssertTrue(["auto", "open", "close"].contains(reasoningChoice))
            inspectLiveReasoning(in: app, choice: reasoningChoice)
        }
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
        if let reasoningChoice {
            let summary = app.descendants(matching: .any).matching(identifier: "chat.assistant.thinking").firstMatch
            if reasoningChoice == "open" {
                XCTAssertTrue(summary.exists, "An explicitly opened process should remain visible through completion.")
            } else {
                XCTAssertTrue(summary.waitForNonExistence(timeout: 4))
            }
            saveEvidenceScreenshot("ios-reasoning-answered.png")
        }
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
        if reasoningChoice != nil {
            let summary = app.descendants(matching: .any).matching(identifier: "chat.assistant.thinking").firstMatch
            let activity = app.buttons["chat.execution.process.toggle"]
            XCTAssertTrue(activity.waitForExistence(timeout: 5))
            XCTAssertFalse(summary.exists, "Reopened history starts collapsed.")
            activity.tap()
            XCTAssertTrue(summary.waitForExistence(timeout: 4), "Public reasoning must remain available in history.")
            saveEvidenceScreenshot("ios-reasoning-history.png")
            activity.tap()
            XCTAssertTrue(summary.waitForNonExistence(timeout: 4))
        }
        if let progress = env["NOLA_UI_TEST_PROGRESS_TEXT"] {
            let note = app.staticTexts.matching(NSPredicate(format: "identifier == %@ AND label CONTAINS %@",
                "chat.execution.progress", progress)).firstMatch
            XCTAssertFalse(answerContaining(progress).exists)
            XCTAssertFalse(note.exists)
            let activity = app.buttons["chat.execution.process.toggle"]
            activity.tap()
            XCTAssertTrue(note.waitForExistence(timeout: 5))
            saveEvidenceScreenshot("ios-progress-history.png")
            activity.tap()
            XCTAssertTrue(note.waitForNonExistence(timeout: 4))
            let rawButton = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'chat.message.raw.'")).firstMatch
            XCTAssertTrue(rawButton.waitForExistence(timeout: 4))
            rawButton.tap()
            let markdown = app.descendants(matching: .any).matching(identifier: "chat.message.raw.text").firstMatch
            XCTAssertTrue(markdown.waitForExistence(timeout: 5))
            let shown = markdown.label + (markdown.value as? String ?? "")
            XCTAssertTrue(shown.contains(expected))
            XCTAssertFalse(shown.contains(progress))
            app.buttons["chat.message.raw.close"].tap()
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

        // 1. Open Connections → Providers and configure the real model.
        tapRootTab("connections", in: app)
        app.buttons["model.setup.source.0"].tap()

        openAPIProviderEditor(in: app)
        let endpointField = app.textFields["model.setup.endpoint"]
        XCTAssertTrue(endpointField.waitForExistence(timeout: 8))
        endpointField.tap()
        endpointField.typeText(config.endpoint)

        let keyField = app.secureTextFields["model.setup.key"]
        if !config.apiKey.isEmpty && keyField.waitForExistence(timeout: 3) {
            pasteSecret(config.apiKey, into: keyField, in: app)
        }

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
        let modelField = app.textFields["model.setup.modelID"]
        XCTAssertTrue(modelField.waitForExistence(timeout: 5))
        if ProcessInfo.processInfo.environment["NOLA_REAL_LLM_DISCOVER"] == "1" {
            let discover = app.buttons["model.setup.discover"]
            for _ in 0..<5 where !discover.isHittable { app.swipeDown() }
            XCTAssertTrue(discover.isHittable)
            discover.tap()
            let search = app.searchFields.firstMatch
            let option = app.buttons["model.catalog.option.\(config.model)"]
            for attempt in 0..<2 {
                if attempt == 1 {
                    // Closing and rebuilding the form must retain the discovered entry,
                    // without requesting the catalog a second time.
                    let toggle = app.buttons["model.connection.add"]
                    for _ in 0..<5 where !toggle.isHittable { app.swipeDown() }
                    XCTAssertTrue(toggle.isHittable)
                    toggle.tap()
                    XCTAssertTrue(endpointField.waitForNonExistence(timeout: 5))
                    openAPIProviderEditor(in: app)
                    let available = app.buttons["model.setup.discovered"]
                    XCTAssertTrue(available.waitForExistence(timeout: 5))
                    for _ in 0..<5 where !available.isHittable { app.swipeUp() }
                    XCTAssertEqual(modelField.value as? String, config.model)
                    saveEvidenceScreenshot("ios-catalog-draft-restored.png")
                    available.tap()
                }
                XCTAssertTrue(search.waitForExistence(timeout: 20), "The catalog should open on discovery and on demand")
                search.tap()
                search.typeText(config.model)
                XCTAssertTrue(option.waitForExistence(timeout: 5))
                XCTAssertEqual(option.isSelected, attempt == 1)
                saveEvidenceScreenshot("ios-catalog-\(attempt).png")
                option.tap()
                XCTAssertTrue(search.waitForNonExistence(timeout: 5), "Selecting a model must return to the editor")
                XCTAssertEqual(modelField.value as? String, config.model)
            }
            saveEvidenceScreenshot("ios-catalog-return.png")
        } else {
            modelField.tap()
            modelField.typeText(config.model + "\n")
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
        XCTAssertTrue(endpointField.waitForNonExistence(timeout: 5), "Save and use must close the endpoint editor")
        saveEvidenceScreenshot("ios-01-models.png")

        if let alternate = ProcessInfo.processInfo.environment["NOLA_REAL_LLM_ALTERNATE_MODEL"],
           !alternate.isEmpty, alternate != config.model {
            // Configure a second catalog entry on this endpoint, then use the original
            // before sending any messages. Both success paths should end the edit.
            func reveal(_ button: XCUIElement) {
                for _ in 0..<4 where !button.exists || !button.isHittable { app.swipeUp() }
                XCTAssertTrue(button.exists && button.isHittable)
            }
            let rows = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'model.row.'"))
            let original = rows.firstMatch
            reveal(original)
            let id = String(original.identifier.dropFirst("model.row.".count))
            original.tap()
            let actions = app.buttons["model.actions." + id]
            reveal(actions)
            actions.tap()
            let refresh = app.buttons["model.refresh." + id]
            XCTAssertTrue(refresh.waitForExistence(timeout: 5))
            refresh.tap()
            let choose = app.buttons["model.protocol.discovered"]
            XCTAssertTrue(choose.waitForExistence(timeout: 25))
            choose.tap()
            let search = app.searchFields.firstMatch
            XCTAssertTrue(search.waitForExistence(timeout: 5))
            search.tap()
            search.typeText(alternate)
            let option = app.buttons["model.catalog.option." + alternate]
            XCTAssertTrue(option.waitForExistence(timeout: 5))
            option.tap()
            XCTAssertTrue(search.waitForNonExistence(timeout: 5))
            let apply = app.buttons["model.protocol.save"]
            XCTAssertTrue(apply.isEnabled)
            saveEvidenceScreenshot("ios-catalog-existing.png")
            apply.tap()
            XCTAssertTrue(apply.waitForNonExistence(timeout: 12))
            XCTAssertTrue(actions.waitForNonExistence(timeout: 5))
            XCTAssertEqual(rows.count, 2)
            let originalRow = app.buttons["model.row." + id]
            reveal(originalRow)
            originalRow.tap()
            let use = app.buttons["model.use." + id]
            reveal(use)
            use.tap()
            XCTAssertTrue(actions.waitForNonExistence(timeout: 5))
            saveEvidenceScreenshot("ios-catalog-used.png")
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
        let modelNotice = app.descendants(matching: .any)["chat.model.configuration.notice"].firstMatch
        XCTAssertFalse(modelNotice.exists, "Completing a native turn must keep the selected model available")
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
        XCTAssertFalse(modelNotice.exists, "Reopening the conversation must preserve its model selection")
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
        // The first visible question owns the automatic title. Its replacement
        // must be visible after relaunch, without leaking the superseded text.
        XCTAssertTrue(conversationTitle.label.contains("OK_IOS_EDITED_ROOT"), conversationTitle.label)
        XCTAssertFalse(conversationTitle.label.contains("1+1"), conversationTitle.label)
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
            "chat": ["Chat", "对话", "Chatten"],
            "connections": ["Connections", "连接", "연결", "Verbindungen"],
            "workspace": ["Workspace", "工作台", "워크스페이스", "Arbeitsraum"],
            "settings": ["Settings", "设置", "설정", "Einstellungen"],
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
        if tab == "activity" || tab == "information" {
            let section = app.buttons["workspace." + tab].firstMatch
            if !section.exists || !section.isHittable { tapRootTab("workspace", in: app, timeout: timeout) }
            XCTAssertTrue(section.waitForExistence(timeout: timeout))
            if !section.isSelected { section.tap() }
            return
        }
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
    func testSourceValidationFollowsEditedAddressAndFormat() throws {
        #if targetEnvironment(simulator)
        guard let address = ProcessInfo.processInfo.environment["NOLA_REAL_LLM_SAMPLE_SOURCE"],
              let url = URL(string: address), url.host == "127.0.0.1", url.pathExtension == "json"
        else { throw XCTSkip("Supply a loopback HTTP URL serving a Nola JSON events file") }
        continueAfterFailure = false
        let app = XCUIApplication()
        defer { app.terminate() }
        app.launchEnvironment["NOLA_UI_TEST_RUN_ID"] = "source-editor-\(UUID().uuidString)"
        app.launchArguments = [
            "-ui-testing", "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN",
            "-hasCompletedOnboarding", "YES", "-onboarding.guide.version", "3",
        ]
        app.launch()
        tapRootTab("activity", in: app)
        let plans = app.buttons["activity.empty.automations"]
        XCTAssertTrue(plans.waitForExistence(timeout: 10))
        plans.tap()
        let add = app.buttons["scheduled.create"]
        XCTAssertTrue(add.waitForExistence(timeout: 5))
        add.tap()

        let name = app.textFields["data.center.editor.name"]
        let addressField = app.textFields["data.center.editor.url"]
        let verify = app.buttons["data.center.editor.validate"]
        let save = app.buttons["data.center.editor.save"]
        XCTAssertTrue(name.waitForExistence(timeout: 5))
        XCTAssertFalse(save.isEnabled)
        saveEvidenceScreenshot("ios-source-empty.png")
        name.tap()
        name.typeText("Studio notes")
        addressField.tap()
        addressField.typeText(address + "\n")
        XCTAssertTrue(verify.wait(for: \.isHittable, toEqual: true, timeout: 5))
        verify.tap()
        XCTAssertTrue(save.wait(for: \.isEnabled, toEqual: true, timeout: 12))
        saveEvidenceScreenshot("ios-source-verified.png")
        let policy = app.buttons["data.center.editor.policy"]
        policy.tap()
        app.buttons["相关时询问"].firstMatch.tap()
        XCTAssertTrue(save.isEnabled)
        XCTAssertTrue(app.staticTexts["data.center.editor.policy.summary"].label.contains("先询问"))

        // An explicit reader choice invalidates the automatic result, even
        // when the address and the detected format remain the same.
        app.buttons["data.center.editor.format"].tap()
        app.buttons["JSON"].firstMatch.tap()
        XCTAssertTrue(save.wait(for: \.isEnabled, toEqual: false, timeout: 5))
        XCTAssertFalse(app.staticTexts["data.center.editor.verified"].exists)
        saveEvidenceScreenshot("ios-source-recheck.png")
        verify.tap()
        XCTAssertTrue(save.wait(for: \.isEnabled, toEqual: true, timeout: 12))
        let details = app.buttons["data.center.editor.contract"]
        if !details.isHittable { app.swipeUp() }
        details.tap()
        saveEvidenceScreenshot("ios-source-contract.png")

        if !addressField.isHittable { app.swipeDown() }
        addressField.tap()
        addressField.typeText("x\n")
        XCTAssertFalse(save.isEnabled)
        XCTAssertFalse(details.exists)
        XCTAssertTrue(verify.wait(for: \.isHittable, toEqual: true, timeout: 5))
        verify.tap()
        let failure = app.descendants(matching: .any)["data.center.editor.validation.error"].firstMatch
        XCTAssertTrue(failure.waitForExistence(timeout: 10))
        saveEvidenceScreenshot("ios-source-error.png")
        XCTAssertTrue(failure.label.contains("404") && failure.label.contains("完整地址"), failure.label)
        XCTAssertFalse(save.isEnabled)
        #else
        throw XCTSkip("Uses an isolated Simulator app container")
        #endif
    }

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
        openAPIProviderEditor(in: app)
        let provider = app.buttons["model.setup.provider"].firstMatch
        guard provider.waitForExistence(timeout: 6), provider.wait(for: \.isEnabled, toEqual: true, timeout: 6) else {
            saveShot("model_setup_failed")
            return XCTFail("Core provider list did not load")
        }
        let key = app.secureTextFields["model.setup.key"].firstMatch
        if !key.isHittable { app.swipeUp() }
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
            saveShot("model_advanced_failed")
            return XCTFail("Advanced connection settings must be reachable")
        }
        details.tap()
        checkMenuField(app.buttons["model.setup.protocol"].firstMatch, "protocol_choices")
    }
}
