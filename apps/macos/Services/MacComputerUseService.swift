// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Executes macOS Accessibility and pointer operations inside the signed Nola app process.
// - Security: The Agent Host supplies validated tool arguments; this service never launches helper processes.

import AppKit
import ApplicationServices
import CoreGraphics
import Foundation
import ScreenCaptureKit
import Vision

@MainActor
enum MacComputerUseService {
    static let accessibilityDescendantAttributeNames = [
        kAXFocusedWindowAttribute,
        kAXWindowsAttribute,
        kAXChildrenAttribute,
        kAXVisibleChildrenAttribute,
        kAXContentsAttribute,
        kAXRowsAttribute,
        kAXColumnsAttribute,
        kAXFocusedUIElementAttribute,
    ]

    static func responseData(
        requestID: String,
        toolName: String,
        arguments: [String: Any]
    ) async -> Data {
        let result = await execute(toolName: toolName, arguments: arguments)
        let response: [String: Any] = [
            "type": "device_tool_result",
            "request_id": requestID,
            "output": result.output,
            "display": result.display,
            "is_error": result.isError,
        ]
        return (try? JSONSerialization.data(withJSONObject: response, options: [.sortedKeys]))
            ?? Data("{\"type\":\"device_tool_result\",\"is_error\":true}".utf8)
    }

    private struct Result {
        let output: Any
        let display: String
        let isError: Bool

        static func ok(_ output: Any, _ display: String) -> Result {
            Result(output: output, display: display, isError: false)
        }

        static func failure(_ message: String) -> Result {
            Result(output: ["error": message], display: message, isError: true)
        }
    }

    private struct Node {
        let element: AXUIElement
        let depth: Int
        let payload: [String: Any]
    }

    private static func execute(toolName: String, arguments: [String: Any]) async -> Result {
        if toolName == "computer" {
            return await executeUnifiedComputer(arguments)
        }
        switch toolName {
        case "computer_status":
            return status()
        case "computer_list_displays":
            return listDisplays()
        case "computer_screenshot":
            return await screenshot(arguments)
        case "computer_get_clipboard":
            return getClipboard()
        case "computer_set_clipboard":
            return setClipboard(arguments)
        case "computer_type_text":
            return await typeText(arguments)
        case "computer_press_key":
            return pressKey(arguments)
        case "computer_hotkey":
            return hotkey(arguments)
        case "computer_key_down":
            return keyTransition(arguments, down: true)
        case "computer_key_up":
            return keyTransition(arguments, down: false)
        case "computer_copy_selection":
            return await copySelection(arguments)
        case "computer_get_position":
            let point = CGEvent(source: nil)?.location ?? .zero
            return .ok(["x": point.x, "y": point.y], String(localized: "Pointer position read"))
        case "computer_move_mouse":
            return move(arguments)
        case "computer_mouse_down":
            return mouseButton(arguments, down: true)
        case "computer_mouse_up":
            return mouseButton(arguments, down: false)
        case "computer_click", "computer_press_at":
            return click(arguments)
        case "computer_drag":
            return drag(arguments)
        case "computer_scroll":
            return scroll(arguments)
        default:
            return executeAccessibility(toolName: toolName, arguments: arguments)
        }
    }

    private static func status() -> Result {
        let screen = NSScreen.main?.frame ?? .zero
        let accessibility = MacSystemPermissionProbe.accessibilitySnapshot()
        let screenRecording = MacSystemPermissionProbe.screenRecordingSnapshot()
        let targetApplication = MacAccessibilityApplicationResolver.defaultTargetApplication()
        return .ok([
            "available": true,
            "executor": "nola_mac_app",
            "accessibility_permission": accessibility.isAuthorized,
            "accessibility_system_trusted": accessibility.systemTrusted,
            "accessibility_event_posting_authorized": accessibility.eventPostingAuthorized,
            "accessibility_system_wide_readable": accessibility.systemWideReadable,
            "accessibility_focused_element_readable": accessibility.focusedElementReadable,
            "accessibility_tree_readable": accessibility.treeReadable,
            "accessibility_runtime_observed": accessibility.runtimeObserved,
            "screen_recording_permission": screenRecording.isAuthorized,
            "screen_recording_system_preflight": screenRecording.systemPreflight,
            "screen_recording_runtime_observed": screenRecording.runtimeCaptureSucceeded,
            "permission_subject": MacSystemPermissionProbe.permissionSubject(),
            "permission_state_is_live": true,
            "default_target_application": targetApplication?.localizedName ?? "",
            "default_target_bundle_id": targetApplication?.bundleIdentifier ?? "",
            "screen": ["x": screen.minX, "y": screen.minY, "width": screen.width, "height": screen.height],
        ], "Mac computer status")
    }

    private static func listDisplays() -> Result {
        let screenRecording = MacSystemPermissionProbe.screenRecordingSnapshot()
        let displays = NSScreen.screens.enumerated().map { index, screen in
            let id = (screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber)?.uint32Value ?? 0
            let bounds = CGDisplayBounds(id)
            return [
                "index": index + 1,
                "display_id": Int(id),
                "x": bounds.minX,
                "y": bounds.minY,
                "width": bounds.width,
                "height": bounds.height,
                "main": id == CGMainDisplayID(),
            ] as [String: Any]
        }
        return .ok([
            "displays": displays,
            "count": displays.count,
            "screen_recording_permission": screenRecording.isAuthorized,
            "screen_recording_system_preflight": screenRecording.systemPreflight,
            "screen_recording_runtime_observed": screenRecording.runtimeCaptureSucceeded,
            "permission_subject": MacSystemPermissionProbe.permissionSubject(),
        ], "Mac displays listed")
    }

    private static func screenshot(_ arguments: [String: Any]) async -> Result {
        if MacProcessRuntimePolicy.isRunningTests,
           !MacProcessRuntimePolicy.allowsSystemPermissionPrompts {
            return .failure(
                "Screen capture is disabled in the default XCTest runtime. "
                    + "Set NOLA_REQUIRE_MAC_SYSTEM_PERMISSIONS=1 for an explicit system-permission integration run."
            )
        }
        do {
            let shareable = try await SCShareableContent.excludingDesktopWindows(
                false,
                onScreenWindowsOnly: true
            )
            guard arguments["display_id"] == nil || arguments["display_index"] == nil else {
                return .failure(String(localized: "No capturable Mac display is available."))
            }
            let requestedID: CGDirectDisplayID?
            if let raw = arguments["display_id"] {
                requestedID = number(raw).flatMap { CGDirectDisplayID(exactly: $0) }
            } else if let raw = arguments["display_index"] {
                let screens = NSScreen.screens
                guard let index = number(raw).flatMap({ Int(exactly: $0) }),
                      index > 0, index <= screens.count else {
                    return .failure(String(localized: "No capturable Mac display is available."))
                }
                let device = screens[index - 1].deviceDescription
                requestedID = (device[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber)?.uint32Value
            } else {
                requestedID = CGMainDisplayID()
            }
            guard let display = shareable.displays.first(where: { $0.displayID == requestedID }) else {
                return .failure(String(localized: "No capturable Mac display is available."))
            }

            let displayBounds = CGDisplayBounds(display.displayID)
            var sourceRect = displayBounds
            if ["x", "y", "width", "height"].contains(where: { arguments[$0] != nil }) {
                guard let x = number(arguments["x"]), x.isFinite,
                      let y = number(arguments["y"]), y.isFinite,
                      let width = number(arguments["width"]), width.isFinite, width > 0,
                      let height = number(arguments["height"]), height.isFinite, height > 0 else {
                    return .failure(String(localized: "The requested screenshot crop does not intersect the selected display."))
                }
                let requested = CGRect(x: x, y: y, width: width, height: height)
                sourceRect = displayBounds.intersection(requested)
                guard !sourceRect.isNull, !sourceRect.isEmpty else {
                    return .failure(String(localized: "The requested screenshot crop does not intersect the selected display."))
                }
            }

            let filter = SCContentFilter(display: display, excludingWindows: [])
            let configuration = SCStreamConfiguration()
            let scaleX = CGFloat(display.width) / max(displayBounds.width, 1)
            let scaleY = CGFloat(display.height) / max(displayBounds.height, 1)
            configuration.sourceRect = CGRect(
                x: sourceRect.minX - displayBounds.minX,
                y: sourceRect.minY - displayBounds.minY,
                width: sourceRect.width,
                height: sourceRect.height
            )
            configuration.width = max(Int(sourceRect.width * scaleX), 1)
            configuration.height = max(Int(sourceRect.height * scaleY), 1)
            configuration.showsCursor = bool(arguments["include_cursor"] ?? arguments["cursor"], default: true)

            let image = try await SCScreenshotManager.captureImage(
                contentFilter: filter,
                configuration: configuration
            )
            let path = string(arguments["path"])
                ?? FileManager.default.temporaryDirectory
                    .appendingPathComponent("nola-screenshot-\(UUID().uuidString).png").path
            let destination = URL(fileURLWithPath: path).standardizedFileURL
            try FileManager.default.createDirectory(
                at: destination.deletingLastPathComponent(),
                withIntermediateDirectories: true
            )
            guard let data = NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:]) else {
                return .failure(String(localized: "Nola captured the display but could not encode the PNG image."))
            }
            try data.write(to: destination, options: .atomic)
            MacRuntimePermissionEvidence.recordScreenCaptureSuccess()
            return .ok([
                "path": destination.path,
                "display_id": Int(display.displayID),
                "width": image.width,
                "height": image.height,
                "logical_width": sourceRect.width,
                "logical_height": sourceRect.height,
                "origin_x": sourceRect.minX,
                "origin_y": sourceRect.minY,
                "screen_recording_permission": true,
                "permission_subject": MacSystemPermissionProbe.permissionSubject(),
            ], "Mac screenshot captured")
        } catch {
            let permission = CGPreflightScreenCaptureAccess()
            return .failure(
                permission
                    ? "Nola could not capture the Mac display: \(error.localizedDescription)"
                    : "Screen Recording permission is not active for the current Nola app. Grant Nola access in System Settings; if it was just granted, quit and reopen Nola once."
            )
        }
    }

    private static func executeAccessibility(
        toolName: String,
        arguments: [String: Any]
    ) -> Result {
        let permission = MacSystemPermissionProbe.accessibilitySnapshot()
        guard let root = applicationRoot(arguments) else {
            if !permission.isAuthorized {
                _ = MacSystemPermissionProbe.accessibility(prompt: true)
                return accessibilityPermissionFailure()
            }
            return .failure(String(localized: "No accessible application is focused or matched the requested app."))
        }
        let targetProbe = MacSystemPermissionProbe.accessibilityElementProbe(root)
        if targetProbe.isReadable {
            MacRuntimePermissionEvidence.recordAccessibilitySuccess()
        }
        switch permission.targetState(isReadable: targetProbe.isReadable) {
        case .readable:
            break
        case .permissionRequired:
            _ = MacSystemPermissionProbe.accessibility(prompt: true)
            return accessibilityPermissionFailure()
        case .targetUnavailable:
            return .failure(
                "Accessibility is authorized for Nola, but \(requestedApplicationName(arguments)) "
                    + "did not expose a readable accessibility tree. Bring the target app to the front, "
                    + "open a normal app window, and retry."
            )
        }
        let maxNodes = integer(arguments["max_nodes"], default: 500, range: 1...2_000)
        let maxDepth = integer(arguments["max_depth"], default: 8, range: 1...20)
        let nodes = snapshot(root: root, maxNodes: maxNodes, maxDepth: maxDepth)
        let applicationName = requestedApplicationName(arguments)
        let hasReadableDescendants = nodes.contains { $0.depth > 0 }

        switch toolName {
        case "computer_accessibility_snapshot", "computer_observe":
            guard hasReadableDescendants else {
                return .failure(
                    "Accessibility is authorized, but \(applicationName) exposed no readable windows or child elements. Bring the target app to the front and retry."
                )
            }
            return .ok([
                "node_count": nodes.count,
                "nodes": nodes.map(\.payload),
                "accessibility_permission": true,
                "accessibility_tree_readable": true,
                "application": applicationName,
            ], "Accessibility snapshot")
        case "computer_read_text":
            let text = nodes.compactMap { nodeText($0.payload) }.filter { !$0.isEmpty }
            return .ok(
                ["text": text.joined(separator: "\n"), "node_count": nodes.count],
                String(localized: "Accessible text read")
            )
        case "computer_find_text":
            let matches = matchingNodes(nodes, arguments: arguments)
            return .ok(
                ["found": !matches.isEmpty, "match_count": matches.count, "matches": matches.map(\.payload)],
                String(localized: "Accessible text searched")
            )
        case "computer_assert_text", "computer_assert_element":
            let matches = matchingNodes(nodes, arguments: arguments)
            let expected = bool(arguments["exists"], default: true)
            let passed = (!matches.isEmpty) == expected
            return passed
                ? .ok(
                    ["matched": true, "match_count": matches.count],
                    String(localized: "Accessibility assertion passed")
                )
                : .failure(String(localized: "The requested accessibility condition was not met."))
        case "computer_element_at":
            guard let x = number(arguments["x"]), let y = number(arguments["y"]) else {
                return .failure(String(localized: "x and y are required."))
            }
            var element: AXUIElement?
            let status = AXUIElementCopyElementAtPosition(root, Float(x), Float(y), &element)
            guard status == .success, let element else {
                return .failure(String(localized: "No accessible element exists at the requested position."))
            }
            return .ok(
                elementPayload(element, index: 1, depth: 0),
                String(localized: "Accessibility element found")
            )
        case "computer_click_text", "computer_click_element", "computer_press_element", "computer_select_text":
            return perform(arguments, nodes: nodes, action: kAXPressAction as String)
        case "computer_focus_element":
            guard let node = selectedNode(nodes, arguments: arguments) else {
                return .failure(String(localized: "No accessibility element matched the request."))
            }
            let status = AXUIElementSetAttributeValue(node.element, kAXFocusedAttribute as CFString, kCFBooleanTrue)
            return status == .success
                ? .ok(node.payload, String(localized: "Accessibility element focused"))
                : .failure(
                    String(
                        format: String(localized: "The matched element cannot receive focus (AX error %lld)."),
                        Int64(status.rawValue)
                    )
                )
        case "computer_type_element", "computer_set_element_value":
            guard let node = selectedNode(nodes, arguments: arguments),
                  let text = string(arguments["text"] ?? arguments["value"]) else {
                return .failure(String(localized: "A matching element and text/value are required."))
            }
            let status = AXUIElementSetAttributeValue(node.element, kAXValueAttribute as CFString, text as CFTypeRef)
            return status == .success
                ? .ok(node.payload, String(localized: "Accessibility value updated"))
                : .failure(
                    String(
                        format: String(localized: "The matched element does not accept a value (AX error %lld)."),
                        Int64(status.rawValue)
                    )
                )
        case "computer_perform_element_action":
            let action = string(arguments["action"]) ?? (kAXPressAction as String)
            return perform(arguments, nodes: nodes, action: action)
        case "computer_move_to_element":
            guard let node = selectedNode(nodes, arguments: arguments),
                  let frame = frame(node.element) else {
                return .failure(String(localized: "No matching accessibility element with a visible frame was found."))
            }
            return postMove(CGPoint(x: frame.midX, y: frame.midY))
        default:
            return .failure(String.localizedStringWithFormat(
                String(localized: "The Nola Mac accessibility bridge does not support %@."),
                toolName
            ))
        }
    }

    private static func accessibilityPermissionFailure() -> Result {
        let subject = MacSystemPermissionProbe.permissionSubject()
        let bundleID = subject["bundle_id"] ?? "unknown"
        let executable = subject["executable"] ?? "unknown"
        let signingIdentifier = subject["signing_identifier"] ?? "unknown"
        let teamIdentifier = subject["team_identifier"] ?? "none"
        let stableIdentity = subject["stable_signing_identity"] == "true"
        let identityGuidance = stableIdentity
            ? "Grant that exact app access in System Settings, then return to Nola and retry."
            : "This build has an unstable ad-hoc signing identity, so an enabled older Nola entry does not authorize the current binary. Run a normally signed Nola build, remove the stale Accessibility entry, and grant the current app again."
        return .failure(
            "Accessibility is not active for the current Nola process "
                + "(bundle: \(bundleID), signing identifier: \(signingIdentifier), "
                + "team: \(teamIdentifier), executable: \(executable)). "
                + identityGuidance
        )
    }

    private static func perform(
        _ arguments: [String: Any],
        nodes: [Node],
        action: String
    ) -> Result {
        guard let node = selectedNode(nodes, arguments: arguments) else {
            return .failure(String(localized: "No accessibility element matched the request."))
        }
        let status = AXUIElementPerformAction(node.element, action as CFString)
        return status == .success
            ? .ok(node.payload, String(localized: "Accessibility action completed"))
            : .failure(
                String(
                    format: String(localized: "The accessibility action failed with AX error %lld."),
                    Int64(status.rawValue)
                )
            )
    }

    private static func applicationRoot(_ arguments: [String: Any]) -> AXUIElement? {
        if let requested = string(arguments["app"]),
           let app = MacAccessibilityApplicationResolver.matchingApplication(requested) {
            return AXUIElementCreateApplication(app.processIdentifier)
        }
        guard let app = MacAccessibilityApplicationResolver.defaultTargetApplication() else { return nil }
        return AXUIElementCreateApplication(app.processIdentifier)
    }

    private static func snapshot(root: AXUIElement, maxNodes: Int, maxDepth: Int) -> [Node] {
        var queue: [(AXUIElement, Int)] = [(root, 0)]
        var result: [Node] = []
        var visited: Set<CFHashCode> = []
        while !queue.isEmpty, result.count < maxNodes {
            let (element, depth) = queue.removeFirst()
            guard visited.insert(CFHash(element)).inserted else { continue }
            result.append(Node(
                element: element,
                depth: depth,
                payload: elementPayload(element, index: result.count + 1, depth: depth)
            ))
            guard depth < maxDepth else { continue }
            let remaining = max(0, maxNodes - result.count)
            queue.append(contentsOf: descendantElements(element).prefix(remaining).map { ($0, depth + 1) })
        }
        return result
    }

    private static func descendantElements(_ element: AXUIElement) -> [AXUIElement] {
        var descendants: [AXUIElement] = []
        for attributeName in accessibilityDescendantAttributeNames {
            guard let value = attribute(element, attributeName as CFString) else { continue }
            if CFGetTypeID(value) == AXUIElementGetTypeID() {
                descendants.append(unsafeBitCast(value, to: AXUIElement.self))
                continue
            }
            if let elements = value as? [AXUIElement] {
                descendants.append(contentsOf: elements)
            }
        }
        return descendants
    }

    private static func requestedApplicationName(_ arguments: [String: Any]) -> String {
        if let requested = string(arguments["app"]), !requested.isEmpty {
            return requested
        }
        return MacAccessibilityApplicationResolver.defaultTargetApplication()?.localizedName
            ?? String(localized: "the frontmost application")
    }

    private static func matchingNodes(_ nodes: [Node], arguments: [String: Any]) -> [Node] {
        let query = string(arguments["text"])
            ?? string(arguments["title"])
            ?? string(arguments["label"])
            ?? string(arguments["name"])
            ?? string(arguments["identifier"])
            ?? ""
        let role = string(arguments["role"])?.lowercased()
        let exact = string(arguments["match_mode"]) == "exact"
        return nodes.filter { node in
            if let role,
               (node.payload["role"] as? String)?.lowercased() != role {
                return false
            }
            guard !query.isEmpty else { return true }
            let candidate = nodeText(node.payload).lowercased()
            return exact ? candidate == query.lowercased() : candidate.contains(query.lowercased())
        }
    }

    private static func selectedNode(_ nodes: [Node], arguments: [String: Any]) -> Node? {
        let matches = matchingNodes(nodes, arguments: arguments)
        let occurrence = integer(arguments["occurrence"], default: 1, range: 1...100)
        return matches.dropFirst(occurrence - 1).first
    }

    private static func elementPayload(_ element: AXUIElement, index: Int, depth: Int) -> [String: Any] {
        var payload: [String: Any] = ["index": index, "depth": depth]
        for (key, axKey) in [
            ("role", kAXRoleAttribute), ("subrole", kAXSubroleAttribute),
            ("title", kAXTitleAttribute), ("label", kAXDescriptionAttribute),
            ("value", kAXValueAttribute), ("identifier", kAXIdentifierAttribute),
            ("help", kAXHelpAttribute),
        ] {
            if let value = attribute(element, axKey as CFString),
               let string = scalarString(value), !string.isEmpty {
                payload[key] = string
            }
        }
        if let enabled = attribute(element, kAXEnabledAttribute as CFString) as? Bool { payload["enabled"] = enabled }
        if let focused = attribute(element, kAXFocusedAttribute as CFString) as? Bool { payload["focused"] = focused }
        if let frame = frame(element) {
            payload["frame"] = ["x": frame.minX, "y": frame.minY, "width": frame.width, "height": frame.height]
        }
        return payload
    }

    private static func nodeText(_ payload: [String: Any]) -> String {
        ["title", "label", "value", "identifier", "help"]
            .compactMap { payload[$0] as? String }
            .filter { !$0.isEmpty }
            .joined(separator: " | ")
    }

    private static func attribute(_ element: AXUIElement, _ name: CFString) -> CFTypeRef? {
        var value: CFTypeRef?
        guard AXUIElementCopyAttributeValue(element, name, &value) == .success else { return nil }
        return value
    }

    private static func scalarString(_ value: CFTypeRef) -> String? {
        if let value = value as? String { return value }
        if let value = value as? NSNumber { return value.stringValue }
        return nil
    }

    private static func frame(_ element: AXUIElement) -> CGRect? {
        guard let positionValue = attribute(element, kAXPositionAttribute as CFString),
              let sizeValue = attribute(element, kAXSizeAttribute as CFString),
              CFGetTypeID(positionValue) == AXValueGetTypeID(),
              CFGetTypeID(sizeValue) == AXValueGetTypeID() else { return nil }
        var point = CGPoint.zero
        var size = CGSize.zero
        guard AXValueGetValue(positionValue as! AXValue, .cgPoint, &point),
              AXValueGetValue(sizeValue as! AXValue, .cgSize, &size) else { return nil }
        return CGRect(origin: point, size: size)
    }

    private static func move(_ arguments: [String: Any]) -> Result {
        if let failure = accessibilityInputFailure() { return failure }
        guard let x = number(arguments["x"]), let y = number(arguments["y"]) else {
            return .failure(String(localized: "x and y are required."))
        }
        return postMove(CGPoint(x: x, y: y))
    }

    private static func postMove(_ point: CGPoint) -> Result {
        guard let event = CGEvent(mouseEventSource: nil, mouseType: .mouseMoved, mouseCursorPosition: point, mouseButton: .left) else {
            return .failure(String(localized: "Unable to create a pointer event."))
        }
        event.post(tap: .cghidEventTap)
        return .ok(["x": point.x, "y": point.y], String(localized: "Pointer moved"))
    }

    private static func mouseEventTypes(for button: CGMouseButton) -> (down: CGEventType, dragged: CGEventType, up: CGEventType) {
        switch button {
        case .right:
            return (.rightMouseDown, .rightMouseDragged, .rightMouseUp)
        case .center:
            return (.otherMouseDown, .otherMouseDragged, .otherMouseUp)
        default:
            return (.leftMouseDown, .leftMouseDragged, .leftMouseUp)
        }
    }

    private static func mouseButton(_ arguments: [String: Any], down: Bool) -> Result {
        if let failure = accessibilityInputFailure() { return failure }
        let point = CGPoint(
            x: number(arguments["x"]) ?? CGEvent(source: nil)?.location.x ?? 0,
            y: number(arguments["y"]) ?? CGEvent(source: nil)?.location.y ?? 0
        )
        let button = mouseButton(arguments)
        let types = mouseEventTypes(for: button)
        let type = down ? types.down : types.up
        let flags = MacKeyboardEventMapper.flags(for: stringArray(arguments["modifiers"]) ?? [])
        guard let event = CGEvent(mouseEventSource: nil, mouseType: type, mouseCursorPosition: point, mouseButton: button) else {
            return .failure(String(localized: "Unable to create a pointer event."))
        }
        if !flags.isEmpty {
            event.flags = flags
        }
        event.post(tap: .cghidEventTap)
        return .ok(
            ["x": point.x, "y": point.y],
            down ? String(localized: "Pointer pressed") : String(localized: "Pointer released")
        )
    }

    private static func click(_ arguments: [String: Any]) -> Result {
        if let failure = accessibilityInputFailure() { return failure }
        let point = CGPoint(
            x: number(arguments["x"]) ?? CGEvent(source: nil)?.location.x ?? 0,
            y: number(arguments["y"]) ?? CGEvent(source: nil)?.location.y ?? 0
        )
        let button = mouseButton(arguments)
        let types = mouseEventTypes(for: button)
        let clicks = integer(arguments["clicks"], default: 1, range: 1...5)
        let flags = MacKeyboardEventMapper.flags(for: stringArray(arguments["modifiers"]) ?? [])
        for clickState in 1...clicks {
            guard let downEvent = CGEvent(mouseEventSource: nil, mouseType: types.down, mouseCursorPosition: point, mouseButton: button),
                  let upEvent = CGEvent(mouseEventSource: nil, mouseType: types.up, mouseCursorPosition: point, mouseButton: button) else {
                return .failure(String(localized: "Unable to create a pointer event."))
            }
            if !flags.isEmpty {
                downEvent.flags = flags
                upEvent.flags = flags
            }
            downEvent.setIntegerValueField(.mouseEventClickState, value: Int64(clickState))
            upEvent.setIntegerValueField(.mouseEventClickState, value: Int64(clickState))
            downEvent.post(tap: .cghidEventTap)
            upEvent.post(tap: .cghidEventTap)
        }
        return .ok(
            ["x": point.x, "y": point.y, "clicks": clicks],
            String(localized: "Pointer clicked")
        )
    }

    private static func drag(_ arguments: [String: Any]) -> Result {
        if let failure = accessibilityInputFailure() { return failure }
        guard let fromX = number(arguments["from_x"] ?? arguments["start_x"] ?? arguments["x"]),
              let fromY = number(arguments["from_y"] ?? arguments["start_y"] ?? arguments["y"]),
              let toX = number(arguments["to_x"] ?? arguments["end_x"]),
              let toY = number(arguments["to_y"] ?? arguments["end_y"]) else {
            return .failure(String(localized: "from_x, from_y, to_x, and to_y are required."))
        }
        let button = mouseButton(arguments)
        let types = mouseEventTypes(for: button)
        let start = CGPoint(x: fromX, y: fromY)
        let end = CGPoint(x: toX, y: toY)
        CGEvent(mouseEventSource: nil, mouseType: types.down, mouseCursorPosition: start, mouseButton: button)?.post(tap: .cghidEventTap)
        CGEvent(mouseEventSource: nil, mouseType: types.dragged, mouseCursorPosition: end, mouseButton: button)?.post(tap: .cghidEventTap)
        CGEvent(mouseEventSource: nil, mouseType: types.up, mouseCursorPosition: end, mouseButton: button)?.post(tap: .cghidEventTap)
        return .ok(
            ["from": [fromX, fromY], "to": [toX, toY]],
            String(localized: "Pointer dragged")
        )
    }

    private static func scroll(_ arguments: [String: Any]) -> Result {
        if let failure = accessibilityInputFailure() { return failure }
        if let x = number(arguments["x"]), let y = number(arguments["y"]) {
            let moved = postMove(CGPoint(x: x, y: y))
            if moved.isError { return moved }
        }
        let vertical = Int32(number(arguments["delta_y"] ?? arguments["amount"]) ?? 0)
        let horizontal = Int32(number(arguments["delta_x"]) ?? 0)
        guard let event = CGEvent(scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 2, wheel1: vertical, wheel2: horizontal, wheel3: 0) else {
            return .failure(String(localized: "Unable to create a scroll event."))
        }
        event.post(tap: .cghidEventTap)
        return .ok(["delta_x": horizontal, "delta_y": vertical], String(localized: "Scrolled"))
    }

    private static func mouseButton(_ arguments: [String: Any]) -> CGMouseButton {
        switch string(arguments["button"])?.lowercased() {
        case "right": return .right
        case "center", "middle": return .center
        default: return .left
        }
    }

    private static func getClipboard() -> Result {
        .ok(
            ["text": NSPasteboard.general.string(forType: .string) ?? ""],
            String(localized: "Clipboard read")
        )
    }

    private static func setClipboard(_ arguments: [String: Any]) -> Result {
        let value = string(arguments["text"]) ?? ""
        let pasteboard = NSPasteboard.general
        pasteboard.clearContents()
        guard pasteboard.setString(value, forType: .string) else {
            return .failure(String(localized: "Nola could not update the clipboard."))
        }
        return .ok(["character_count": value.count], String(localized: "Clipboard updated"))
    }

    private static func typeText(_ arguments: [String: Any]) async -> Result {
        if let failure = accessibilityInputFailure(prompt: true) { return failure }
        let value = stringPreservingWhitespace(arguments["text"]) ?? ""
        if bool(arguments["clear"], default: false) {
            let selection = postKeyChord(keys: ["command", "a"])
            guard !selection.isError else { return selection }
        }
        guard !value.isEmpty else {
            return .ok(["character_count": 0], String(localized: "Typed empty text"))
        }

        let pasteboard = NSPasteboard.general
        let previousItems = pasteboard.pasteboardItems?.compactMap { item -> NSPasteboardItem? in
            let copy = NSPasteboardItem()
            for type in item.types {
                if let data = item.data(forType: type) { copy.setData(data, forType: type) }
            }
            return copy
        }
        pasteboard.clearContents()
        guard pasteboard.setString(value, forType: .string) else {
            return .failure(String(localized: "Nola could not stage text on the clipboard for typing."))
        }
        let pasted = postKeyChord(keys: ["command", "v"])
        if !pasted.isError {
            try? await Task.sleep(for: .milliseconds(180))
        }
        if let previousItems {
            pasteboard.clearContents()
            pasteboard.writeObjects(previousItems)
        }
        guard !pasted.isError else { return pasted }
        if bool(arguments["press_enter"], default: false) {
            let entered = postKeyChord(keys: ["enter"])
            guard !entered.isError else { return entered }
        }
        let waitAfter = integer(arguments["wait_after_ms"], default: 250, range: 0...5_000)
        if waitAfter > 0 { try? await Task.sleep(for: .milliseconds(waitAfter)) }
        MacRuntimePermissionEvidence.recordAccessibilitySuccess()
        return .ok(
            ["character_count": value.count],
            String.localizedStringWithFormat(
                String(localized: "Typed %lld characters"),
                Int64(value.count)
            )
        )
    }

    private static func pressKey(_ arguments: [String: Any]) -> Result {
        guard let key = string(arguments["key"] ?? arguments["name"]), !key.isEmpty else {
            return .failure(String(localized: "A key is required."))
        }
        return postKeyChord(keys: [key])
    }

    private static func hotkey(_ arguments: [String: Any]) -> Result {
        guard let keys = stringArray(arguments["keys"]), !keys.isEmpty else {
            return .failure(String(localized: "A non-empty keys array is required."))
        }
        return postKeyChord(keys: keys)
    }

    private static func keyTransition(_ arguments: [String: Any], down: Bool) -> Result {
        if let failure = accessibilityInputFailure(prompt: true) { return failure }
        guard let key = string(arguments["key"] ?? arguments["name"]),
              let keyCode = MacKeyboardEventMapper.keyCode(for: key) else {
            return .failure(String(localized: "The requested key is not supported."))
        }
        guard let event = CGEvent(keyboardEventSource: nil, virtualKey: keyCode, keyDown: down) else {
            return .failure(String(localized: "Nola could not create the keyboard event."))
        }
        event.post(tap: .cghidEventTap)
        MacRuntimePermissionEvidence.recordAccessibilitySuccess()
        return .ok(
            ["key": key, "down": down],
            down ? String(localized: "Key pressed") : String(localized: "Key released")
        )
    }

    private static func copySelection(_ arguments: [String: Any]) async -> Result {
        if let failure = accessibilityInputFailure(prompt: true) { return failure }
        let pasteboard = NSPasteboard.general
        let previous = pasteboard.string(forType: .string)
        let copied = postKeyChord(keys: ["command", "c"])
        guard !copied.isError else { return copied }
        let waitAfter = integer(arguments["wait_after_ms"], default: 250, range: 0...5_000)
        if waitAfter > 0 { try? await Task.sleep(for: .milliseconds(waitAfter)) }
        let value = pasteboard.string(forType: .string) ?? ""
        if bool(arguments["restore_clipboard"], default: true), let previous {
            pasteboard.clearContents()
            pasteboard.setString(previous, forType: .string)
        }
        let maxCharacters = integer(arguments["max_chars"], default: 4_000, range: 1...50_000)
        let clipped = String(value.prefix(maxCharacters))
        MacRuntimePermissionEvidence.recordAccessibilitySuccess()
        return .ok([
            "text": clipped,
            "character_count": value.count,
            "truncated": clipped.count < value.count,
        ], "Copied selected text")
    }

    private static func postKeyChord(keys: [String]) -> Result {
        if let failure = accessibilityInputFailure(prompt: true) { return failure }
        guard let primary = keys.last,
              let keyCode = MacKeyboardEventMapper.keyCode(for: primary) else {
            return .failure(String(localized: "The requested key chord is not supported."))
        }
        let flags = MacKeyboardEventMapper.flags(for: Array(keys.dropLast()))
        guard let down = CGEvent(keyboardEventSource: nil, virtualKey: keyCode, keyDown: true),
              let up = CGEvent(keyboardEventSource: nil, virtualKey: keyCode, keyDown: false) else {
            return .failure(String(localized: "Nola could not create the keyboard shortcut."))
        }
        down.flags = flags
        up.flags = flags
        down.post(tap: .cghidEventTap)
        up.post(tap: .cghidEventTap)
        MacRuntimePermissionEvidence.recordAccessibilitySuccess()
        return .ok(["keys": keys], String(localized: "Keyboard shortcut sent"))
    }

    private static func accessibilityInputFailure(prompt: Bool = false) -> Result? {
        guard !MacSystemPermissionProbe.accessibilitySnapshot(prompt: prompt).isAuthorized else { return nil }
        return accessibilityPermissionFailure()
    }

    private static func string(_ value: Any?) -> String? {
        (value as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private static func stringPreservingWhitespace(_ value: Any?) -> String? {
        value as? String
    }

    private static func stringArray(_ value: Any?) -> [String]? {
        (value as? [Any])?.compactMap { string($0) }
    }

    private static func number(_ value: Any?) -> Double? {
        if let value = value as? NSNumber { return value.doubleValue }
        if let value = value as? String { return Double(value) }
        return nil
    }

    private static func bool(_ value: Any?, default defaultValue: Bool) -> Bool {
        (value as? NSNumber)?.boolValue ?? defaultValue
    }

    private static func integer(_ value: Any?, default defaultValue: Int, range: ClosedRange<Int>) -> Int {
        min(max((value as? NSNumber)?.intValue ?? defaultValue, range.lowerBound), range.upperBound)
    }

    // MARK: - Unified `computer` Action Dispatcher (in-process inside signed Nola.app)

    private static func executeUnifiedComputer(_ rawArguments: [String: Any]) async -> Result {
        var merged = rawArguments
        if let nested = rawArguments["params"] as? [String: Any] {
            for (k, v) in nested where merged[k] == nil { merged[k] = v }
        }
        if let nested = rawArguments["args"] as? [String: Any] {
            for (k, v) in nested where merged[k] == nil { merged[k] = v }
        }
        let rawAction = (string(merged["action"]) ?? "status").lowercased()
        let action = rawAction.hasPrefix("computer_")
            ? String(rawAction.dropFirst("computer_".count))
            : rawAction
        let includeScreenshot = bool(merged["include_screenshot"] ?? merged["screenshot"], default: false)

        let primary: Result
        switch action {
        case "status":
            primary = status()
        case "list_displays":
            primary = listDisplays()
        case "screenshot":
            return await screenshot(merged)
        case "zoom":
            let region = merged["region"] as? [String: Any] ?? merged
            let keys = ["x", "y", "width", "height"]
            guard keys.allSatisfy({ region[$0] != nil }) else {
                return .failure(String(localized: "The requested screenshot crop does not intersect the selected display."))
            }
            for key in keys { merged[key] = region[key] }
            return await screenshot(merged)
        case "open_item":
            primary = await openItem(merged)
        case "activate_app":
            primary = await activateApp(merged)
        case "click", "press_at":
            primary = click(merged)
        case "double_click":
            var args = merged
            args["clicks"] = 2
            primary = click(args)
        case "right_click":
            var args = merged
            args["button"] = "right"
            primary = click(args)
        case "move_mouse":
            primary = move(merged)
        case "mouse_down":
            primary = mouseButton(merged, down: true)
        case "mouse_up":
            primary = mouseButton(merged, down: false)
        case "drag":
            primary = drag(merged)
        case "scroll":
            primary = scroll(merged)
        case "get_position":
            let point = CGEvent(source: nil)?.location ?? .zero
            primary = .ok(["x": point.x, "y": point.y], "Pointer position read")
        case "type_text":
            primary = await typeText(merged)
        case "press_key":
            primary = pressKey(merged)
        case "hotkey":
            primary = hotkey(merged)
        case "key_down":
            primary = keyTransition(merged, down: true)
        case "key_up":
            primary = keyTransition(merged, down: false)
        case "copy_selection":
            primary = await copySelection(merged)
        case "get_clipboard":
            primary = getClipboard()
        case "set_clipboard":
            primary = setClipboard(merged)
        case "wait", "sleep":
            let ms = integer(merged["ms"] ?? merged["duration_ms"], default: 500, range: 50...15_000)
            try? await Task.sleep(for: .milliseconds(ms))
            primary = .ok(["waited_ms": ms], "Waited \(ms)ms")
        case "find_text":
            let axResult = executeAccessibility(toolName: "computer_find_text", arguments: merged)
            if !axResult.isError,
               let dict = axResult.output as? [String: Any],
               (dict["found"] as? Bool) == true {
                primary = axResult
            } else {
                primary = await visionFindText(merged, clickMatch: false)
            }
        case "click_text":
            let axResult = executeAccessibility(toolName: "computer_click_text", arguments: merged)
            if !axResult.isError {
                primary = axResult
            } else {
                primary = await visionFindText(merged, clickMatch: true)
            }
        default:
            primary = executeAccessibility(toolName: "computer_\(action)", arguments: merged)
        }

        guard includeScreenshot, !primary.isError else {
            return primary
        }
        let delay = integer(merged["settle_ms"], default: 250, range: 0...3000)
        do {
            try await Task.sleep(for: .milliseconds(delay))
        } catch {
            return primary
        }
        let shot = await screenshot(merged.filter { ["display_id", "display_index"].contains($0.key) })
        var combined = (primary.output as? [String: Any]) ?? ["result": primary.output]
        if !shot.isError, let shotDict = shot.output as? [String: Any], let path = shotDict["path"] {
            combined["screenshot_path"] = path
            if combined["path"] == nil { combined["path"] = path }
            combined["post_action_screenshot"] = true
            for key in ["width", "height", "logical_width", "logical_height", "origin_x", "origin_y", "display_id"] {
                if let val = shotDict[key] { combined[key] = val }
            }
        } else {
            combined["post_action_screenshot"] = false
            combined["screenshot_warning"] = shot.display
        }
        return .ok(combined, primary.display)
    }

    private static func openItem(_ arguments: [String: Any]) async -> Result {
        guard let target = string(arguments["target"] ?? arguments["path"] ?? arguments["url"]) else {
            return .failure("open_item requires 'target'")
        }
        if target.hasPrefix("/") || target.hasPrefix("~") {
            let expanded = (target as NSString).expandingTildeInPath
            let url = URL(fileURLWithPath: expanded)
            guard FileManager.default.fileExists(atPath: url.path) else {
                return .failure("Target path does not exist: \(expanded)")
            }
            if url.pathExtension.lowercased() == "app" {
                let config = NSWorkspace.OpenConfiguration()
                config.activates = true
                do {
                    _ = try await NSWorkspace.shared.openApplication(at: url, configuration: config)
                    return .ok(["target": url.path, "opened": true, "executor": "nola_mac_app"], "Computer action 'open_item' completed")
                } catch {
                    return .failure("Failed to open app \(url.path): \(error.localizedDescription)")
                }
            }
            let opened = NSWorkspace.shared.open(url)
            return opened
                ? .ok(["target": url.path, "opened": true, "executor": "nola_mac_app"], "Computer action 'open_item' completed")
                : .failure("Failed to open \(url.path)")
        }
        guard let url = URL(string: target),
              let scheme = url.scheme?.lowercased(),
              ["http", "https", "file", "x-apple.systempreferences"].contains(scheme) else {
            return .failure("target URL scheme must be http, https, file, or x-apple.systempreferences")
        }
        let opened = NSWorkspace.shared.open(url)
        return opened
            ? .ok(["target": target, "opened": true, "executor": "nola_mac_app"], "Computer action 'open_item' completed")
            : .failure("Failed to open URL: \(target)")
    }

    private static func resolveApplicationURL(named rawQuery: String) -> URL? {
        let query = rawQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        let lower = query.lowercased()
        let fm = FileManager.default
        let searchRoots = [
            URL(fileURLWithPath: "/Applications", isDirectory: true),
            URL(fileURLWithPath: "/System/Applications", isDirectory: true),
            URL(fileURLWithPath: "/System/Applications/Utilities", isDirectory: true),
            fm.homeDirectoryForCurrentUser.appendingPathComponent("Applications", isDirectory: true),
        ]
        var partialMatch: URL?
        for root in searchRoots {
            guard let items = try? fm.contentsOfDirectory(
                at: root,
                includingPropertiesForKeys: [.localizedNameKey],
                options: [.skipsHiddenFiles]
            ) else { continue }
            for url in items where url.pathExtension.lowercased() == "app" {
                let fileStem = url.deletingPathExtension().lastPathComponent
                let displayName = fm.displayName(atPath: url.path)
                    .replacingOccurrences(of: ".app", with: "", options: [.caseInsensitive, .anchored, .backwards])
                let bundle = Bundle(url: url)
                let bundleID = bundle?.bundleIdentifier ?? ""
                let localizedDisplay = (bundle?.localizedInfoDictionary?["CFBundleDisplayName"] as? String)
                    ?? (bundle?.localizedInfoDictionary?["CFBundleName"] as? String)
                    ?? ""
                let candidates = [fileStem, displayName, localizedDisplay, bundleID]
                    .map { $0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }
                    .filter { !$0.isEmpty }
                if candidates.contains(lower) {
                    return url
                }
                if partialMatch == nil, candidates.contains(where: { $0.contains(lower) || lower.contains($0) }) {
                    partialMatch = url
                }
            }
        }
        return partialMatch
    }

    private static func activateApp(_ arguments: [String: Any]) async -> Result {
        guard let rawApp = string(arguments["app"] ?? arguments["target"] ?? arguments["name"]) else {
            return .failure("activate_app requires 'app'")
        }
        let lower = rawApp.lowercased()
        if let running = NSWorkspace.shared.runningApplications.first(where: { app in
            let loc = app.localizedName?.lowercased() ?? ""
            let bid = app.bundleIdentifier?.lowercased() ?? ""
            let stem = app.bundleURL?.deletingPathExtension().lastPathComponent.lowercased() ?? ""
            return loc == lower || bid == lower || stem == lower || loc.contains(lower) || stem.contains(lower)
        }) {
            let activated = running.activate(options: [.activateAllWindows])
            return .ok([
                "app": running.localizedName ?? rawApp,
                "bundle_id": running.bundleIdentifier ?? "",
                "activated": activated,
                "executor": "nola_mac_app",
            ], "Activated \(running.localizedName ?? rawApp)")
        }
        if let appURL = resolveApplicationURL(named: rawApp) {
            let config = NSWorkspace.OpenConfiguration()
            config.activates = true
            do {
                let launched = try await NSWorkspace.shared.openApplication(at: appURL, configuration: config)
                return .ok([
                    "app": launched.localizedName ?? appURL.deletingPathExtension().lastPathComponent,
                    "path": appURL.path,
                    "bundle_id": launched.bundleIdentifier ?? "",
                    "activated": true,
                    "executor": "nola_mac_app",
                ], "Activated \(launched.localizedName ?? rawApp)")
            } catch {
                return .failure("Failed to launch \(appURL.path): \(error.localizedDescription)")
            }
        }
        return .failure("Application not found: \(rawApp)")
    }

    private static func visionFindText(_ arguments: [String: Any], clickMatch: Bool) async -> Result {
        guard let query = string(arguments["text"] ?? arguments["query"]) else {
            return .failure("text is required")
        }
        let shot = await screenshot([:])
        if shot.isError { return shot }
        guard let shotDict = shot.output as? [String: Any],
              let path = shotDict["path"] as? String,
              let logicalW = (shotDict["logical_width"] as? NSNumber)?.doubleValue,
              let logicalH = (shotDict["logical_height"] as? NSNumber)?.doubleValue,
              let originX = (shotDict["origin_x"] as? NSNumber)?.doubleValue,
              let originY = (shotDict["origin_y"] as? NSNumber)?.doubleValue,
              let cgSource = CGImageSourceCreateWithURL(URL(fileURLWithPath: path) as CFURL, nil),
              let cgImage = CGImageSourceCreateImageAtIndex(cgSource, 0, nil) else {
            return .failure("Failed to load captured screenshot for Vision OCR")
        }

        let request = VNRecognizeTextRequest()
        request.recognitionLevel = .accurate
        request.usesLanguageCorrection = false
        request.recognitionLanguages = ["zh-Hans", "zh-Hant", "en-US"]
        let handler = VNImageRequestHandler(cgImage: cgImage, options: [:])
        do {
            try handler.perform([request])
        } catch {
            return .failure("Vision OCR failed: \(error.localizedDescription)")
        }

        let needle = query.lowercased()
        let observations = request.results ?? []
        var matches: [[String: Any]] = []
        for obs in observations {
            guard let text = obs.topCandidates(1).first?.string else { continue }
            if text.lowercased().contains(needle) {
                let box = obs.boundingBox
                // Vision boundingBox origin is bottom-left normalized [0,1]; convert to top-left logical points
                let cx = originX + Double(box.midX) * logicalW
                let cy = originY + Double(1.0 - box.midY) * logicalH
                matches.append([
                    "text": text,
                    "x": Int(cx.rounded()),
                    "y": Int(cy.rounded()),
                    "confidence": Double(obs.confidence),
                    "source": "vision_ocr",
                ])
            }
        }
        guard let first = matches.first,
              let x = first["x"] as? Int,
              let y = first["y"] as? Int else {
            return .failure("Text '\(query)' not found on screen via Accessibility or Vision OCR")
        }
        if clickMatch {
            var clickArgs = arguments
            clickArgs["x"] = x
            clickArgs["y"] = y
            let clickRes = click(clickArgs)
            if clickRes.isError { return clickRes }
            return .ok([
                "clicked": true,
                "text": first["text"] ?? query,
                "x": x,
                "y": y,
                "source": "vision_ocr",
                "executor": "nola_mac_app",
            ], "Clicked '\(query)' via Vision OCR at (\(x), \(y))")
        }
        return .ok([
            "found": true,
            "match_count": matches.count,
            "matches": matches,
            "source": "vision_ocr",
            "executor": "nola_mac_app",
        ], "Found '\(query)' via Vision OCR")
    }
}

enum MacKeyboardEventMapper {
    static func keyCode(for rawKey: String) -> CGKeyCode? {
        let key = rawKey.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return keyCodes[key]
    }

    static func flags(for modifiers: [String]) -> CGEventFlags {
        modifiers.reduce(into: CGEventFlags()) { result, modifier in
            switch modifier.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
            case "command", "cmd", "meta": result.insert(.maskCommand)
            case "shift": result.insert(.maskShift)
            case "option", "alt": result.insert(.maskAlternate)
            case "control", "ctrl": result.insert(.maskControl)
            default: break
            }
        }
    }

    private static let keyCodes: [String: CGKeyCode] = [
        "a": 0, "s": 1, "d": 2, "f": 3, "h": 4, "g": 5, "z": 6, "x": 7,
        "c": 8, "v": 9, "b": 11, "q": 12, "w": 13, "e": 14, "r": 15,
        "y": 16, "t": 17, "1": 18, "2": 19, "3": 20, "4": 21, "6": 22,
        "5": 23, "=": 24, "9": 25, "7": 26, "-": 27, "8": 28, "0": 29,
        "]": 30, "o": 31, "u": 32, "[": 33, "i": 34, "p": 35,
        "enter": 36, "return": 36, "l": 37, "j": 38, "'": 39, "k": 40,
        ";": 41, "\\": 42, ",": 43, "/": 44, "n": 45, "m": 46, ".": 47,
        "tab": 48, "space": 49, "backspace": 51, "delete": 51, "escape": 53,
        "esc": 53, "command": 55, "cmd": 55, "shift": 56, "option": 58,
        "alt": 58, "control": 59, "ctrl": 59, "f1": 122, "f2": 120,
        "f3": 99, "f4": 118, "f5": 96, "f6": 97, "f7": 98, "f8": 100,
        "f9": 101, "f10": 109, "f11": 103, "f12": 111, "home": 115,
        "end": 119, "pageup": 116, "page_up": 116, "pagedown": 121,
        "page_down": 121, "left": 123, "left_arrow": 123, "right": 124,
        "right_arrow": 124, "down": 125, "down_arrow": 125, "up": 126,
        "up_arrow": 126,
    ]
}
