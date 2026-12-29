// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Reports system capability readiness for the full local CLI toolset.

import AppKit
import ApplicationServices
import CoreGraphics
import Foundation
import Observation
import Security

nonisolated struct MacCodeSigningIdentitySnapshot: Sendable, Equatable {
    let bundleIdentifier: String
    let signingIdentifier, teamIdentifier, designatedRequirement: String?

    var isStable: Bool {
        signingIdentifier == bundleIdentifier && !(teamIdentifier?.isEmpty ?? true) && !(designatedRequirement?.hasPrefix("cdhash ") ?? false)
    }
}

enum MacCodeSigningIdentityProbe {
    nonisolated static func current() -> MacCodeSigningIdentitySnapshot {
        let bundleID = Bundle.main.bundleIdentifier ?? "unknown"
        var code: SecCode?
        var staticCode: SecStaticCode?
        guard SecCodeCopySelf(SecCSFlags(), &code) == errSecSuccess, let code,
              SecCodeCopyStaticCode(code, SecCSFlags(), &staticCode) == errSecSuccess, let staticCode else {
            return MacCodeSigningIdentitySnapshot(bundleIdentifier: bundleID, signingIdentifier: nil, teamIdentifier: nil, designatedRequirement: nil)
        }
        var signingInfo: CFDictionary?
        _ = SecCodeCopySigningInformation(staticCode, SecCSFlags(rawValue: kSecCSSigningInformation), &signingInfo)
        let info = signingInfo as? [String: Any]
        var req: SecRequirement?, reqText: CFString?
        if SecCodeCopyDesignatedRequirement(staticCode, SecCSFlags(), &req) == errSecSuccess, let req {
            _ = SecRequirementCopyString(req, SecCSFlags(), &reqText)
        }
        return MacCodeSigningIdentitySnapshot(
            bundleIdentifier: bundleID,
            signingIdentifier: info?[kSecCodeInfoIdentifier as String] as? String,
            teamIdentifier: info?[kSecCodeInfoTeamIdentifier as String] as? String,
            designatedRequirement: reqText as String?
        )
    }
}

nonisolated struct MacAccessibilityPermissionSnapshot: Sendable, Equatable {
    let systemTrusted, eventPostingAuthorized, systemWideReadable, focusedElementReadable, treeReadable, runtimeObserved: Bool

    init(systemTrusted: Bool, eventPostingAuthorized: Bool = false, systemWideReadable: Bool,
         focusedElementReadable: Bool = false, treeReadable: Bool, runtimeObserved: Bool = false) {
        self.systemTrusted = systemTrusted; self.eventPostingAuthorized = eventPostingAuthorized
        self.systemWideReadable = systemWideReadable; self.focusedElementReadable = focusedElementReadable
        self.treeReadable = treeReadable; self.runtimeObserved = runtimeObserved
    }

    var isAuthorized: Bool {
        systemTrusted || eventPostingAuthorized || systemWideReadable || focusedElementReadable || treeReadable || runtimeObserved
    }

    func targetState(isReadable: Bool) -> MacAccessibilityTargetState {
        isReadable ? .readable : (isAuthorized ? .targetUnavailable : .permissionRequired)
    }
}

nonisolated struct MacScreenRecordingPermissionSnapshot: Sendable, Equatable {
    let systemPreflight, runtimeCaptureSucceeded: Bool
    var isAuthorized: Bool { systemPreflight || runtimeCaptureSucceeded }
}

enum MacAccessibilityTargetState: Sendable, Equatable { case readable, permissionRequired, targetUnavailable }

nonisolated struct MacAccessibilityElementProbe: Sendable, Equatable {
    let result: AXError
    let attributeCount: Int
    let valueProbeSucceeded: Bool
    var isReadable: Bool {
        MacSystemPermissionProbe.elementProbeIsEffective(attributeNamesResult: result, attributeCount: attributeCount, valueProbeSucceeded: valueProbeSucceeded)
    }
}

nonisolated enum MacAccessibilityApplicationResolver {
    static func matchingApplication(_ requested: String) -> NSRunningApplication? {
        let normalized = requested.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !normalized.isEmpty else { return nil }
        return NSWorkspace.shared.runningApplications.compactMap { app -> (NSRunningApplication, Int)? in
            applicationMatchScore(requested: normalized, localizedName: app.localizedName, bundleIdentifier: app.bundleIdentifier,
                                  isRegularApplication: app.activationPolicy == .regular, isNola: isNolaProcess(app)).map { (app, $0) }
        }.max { $0.1 < $1.1 }?.0
    }

    static func applicationMatchScore(requested: String, localizedName: String?, bundleIdentifier: String?, isRegularApplication: Bool, isNola: Bool) -> Int? {
        guard isRegularApplication, !isNola else { return nil }
        let normalized = requested.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !normalized.isEmpty else { return nil }
        let name = localizedName?.lowercased() ?? "", bundleID = bundleIdentifier?.lowercased() ?? ""
        if bundleID == normalized { return 400 }
        if name == normalized { return 300 }
        if bundleID.hasSuffix(".\(normalized)") { return 200 }
        return name.contains(normalized) ? 100 : nil
    }

    static func defaultTargetApplication() -> NSRunningApplication? {
        let currentPID = ProcessInfo.processInfo.processIdentifier
        let eligiblePIDs = Set(NSWorkspace.shared.runningApplications.compactMap {
            $0.processIdentifier != currentPID && $0.activationPolicy == .regular && !isNolaProcess($0) ? $0.processIdentifier : nil
        })
        return selectTargetPID(frontmostPID: NSWorkspace.shared.frontmostApplication?.processIdentifier, currentPID: currentPID,
                               orderedWindowOwnerPIDs: orderedWindowOwnerPIDs(), eligiblePIDs: eligiblePIDs)
            .flatMap(NSRunningApplication.init(processIdentifier:))
    }

    static func externalProbeApplications() -> [NSRunningApplication] {
        var apps: [NSRunningApplication] = []
        if let target = defaultTargetApplication() { apps.append(target) }
        apps.append(contentsOf: NSRunningApplication.runningApplications(withBundleIdentifier: "com.apple.finder"))
        apps.append(contentsOf: NSWorkspace.shared.runningApplications.filter { $0.activationPolicy == .regular && !isNolaProcess($0) })
        var seen: Set<pid_t> = []
        return apps.filter { seen.insert($0.processIdentifier).inserted }
    }

    static func selectTargetPID(frontmostPID: pid_t?, currentPID: pid_t, orderedWindowOwnerPIDs: [pid_t], eligiblePIDs: Set<pid_t>) -> pid_t? {
        if let frontmostPID, frontmostPID != currentPID, eligiblePIDs.contains(frontmostPID) { return frontmostPID }
        return orderedWindowOwnerPIDs.first { $0 != currentPID && eligiblePIDs.contains($0) }
    }

    private static func orderedWindowOwnerPIDs() -> [pid_t] {
        guard let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] else { return [] }
        return windows.compactMap { w in
            guard (w[kCGWindowLayer as String] as? NSNumber)?.intValue == 0,
                  ((w[kCGWindowAlpha as String] as? NSNumber)?.doubleValue ?? 1) > 0 else { return nil }
            return (w[kCGWindowOwnerPID as String] as? NSNumber).map { pid_t($0.int32Value) }
        }
    }

    private static func isNolaProcess(_ app: NSRunningApplication) -> Bool {
        let bundleID = app.bundleIdentifier?.lowercased() ?? ""
        return bundleID == Bundle.main.bundleIdentifier?.lowercased()
            || bundleID.hasPrefix("com.gaojc.nola")
            || app.executableURL?.lastPathComponent.lowercased() == "nola"
    }
}

enum MacRuntimePermissionEvidence {
    private nonisolated static let lock = NSLock()
    private nonisolated(unsafe) static var accessibilitySucceeded = false
    private nonisolated(unsafe) static var screenCaptureSucceeded = false

    nonisolated static func recordAccessibilitySuccess() { lock.lock(); defer { lock.unlock() }; accessibilitySucceeded = true }
    nonisolated static func recordScreenCaptureSuccess() { lock.lock(); defer { lock.unlock() }; screenCaptureSucceeded = true }
    nonisolated static var hasAccessibilityEvidence: Bool { lock.lock(); defer { lock.unlock() }; return accessibilitySucceeded }
    nonisolated static var hasScreenCaptureEvidence: Bool { lock.lock(); defer { lock.unlock() }; return screenCaptureSucceeded }
}

enum MacSystemPermissionProbe {
    nonisolated static func accessibility(prompt: Bool = false) -> Bool { accessibilitySnapshot(prompt: prompt).isAuthorized }

    nonisolated static func accessibilitySnapshot(prompt: Bool = false) -> MacAccessibilityPermissionSnapshot {
        if MacProcessRuntimePolicy.isRunningTests, !MacProcessRuntimePolicy.allowsSystemPermissionPrompts {
            return MacAccessibilityPermissionSnapshot(systemTrusted: false, systemWideReadable: false, treeReadable: false)
        }
        let shouldPrompt = prompt && MacProcessRuntimePolicy.allowsSystemPermissionPrompts
        let trusted = shouldPrompt
            ? AXIsProcessTrustedWithOptions([kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: true] as CFDictionary)
            : AXIsProcessTrusted()
        var eventPostingAuthorized = CGPreflightPostEventAccess()
        if shouldPrompt, !trusted, !eventPostingAuthorized { eventPostingAuthorized = CGRequestPostEventAccess() }
        if trusted || eventPostingAuthorized {
            MacRuntimePermissionEvidence.recordAccessibilitySuccess()
            return MacAccessibilityPermissionSnapshot(systemTrusted: trusted, eventPostingAuthorized: eventPostingAuthorized,
                                                      systemWideReadable: false, treeReadable: false, runtimeObserved: true)
        }
        let systemWide = AXUIElementCreateSystemWide()
        let currentPID = ProcessInfo.processInfo.processIdentifier
        var focusedAppVal: CFTypeRef?
        let focusedAppResult = AXUIElementCopyAttributeValue(systemWide, kAXFocusedApplicationAttribute as CFString, &focusedAppVal)
        var focusedAppPID: pid_t = 0
        let focusedPIDResult: AXError = if let focusedAppVal, CFGetTypeID(focusedAppVal) == AXUIElementGetTypeID() {
            AXUIElementGetPid(unsafeBitCast(focusedAppVal, to: AXUIElement.self), &focusedAppPID)
        } else { .noValue }
        let systemWideReadable = systemWideProbeIsEffective(
            focusedApplicationResult: focusedAppResult, focusedPIDResult: focusedPIDResult,
            focusedApplicationPID: focusedAppPID, currentPID: currentPID, probeTargetsExternalApplication: focusedAppPID != currentPID
        )
        var focusedElVal: CFTypeRef?, focusedElPID: pid_t = 0, focusedElProbeOK = false
        if AXUIElementCopyAttributeValue(systemWide, kAXFocusedUIElementAttribute as CFString, &focusedElVal) == .success,
           let focusedElVal, CFGetTypeID(focusedElVal) == AXUIElementGetTypeID() {
            let el = unsafeBitCast(focusedElVal, to: AXUIElement.self)
            if AXUIElementGetPid(el, &focusedElPID) == .success, focusedElPID > 0, focusedElPID != currentPID {
                focusedElProbeOK = accessibilityElementProbe(el).isReadable
            }
        }
        var externalResult: AXError = .noValue, externalTreeOK = false
        let externalApps = MacAccessibilityApplicationResolver.externalProbeApplications()
        for app in externalApps {
            let probe = accessibilityElementProbe(AXUIElementCreateApplication(app.processIdentifier))
            externalResult = probe.result
            if probe.isReadable { externalTreeOK = true; break }
        }
        let treeReadable = accessibilityIsEffective(
            systemTrusted: false, focusedApplicationResult: externalResult,
            hasFocusedApplication: !externalApps.isEmpty, focusedTreeProbeSucceeded: externalTreeOK, probeTargetsExternalApplication: true
        )
        if trusted || systemWideReadable || focusedElProbeOK || treeReadable { MacRuntimePermissionEvidence.recordAccessibilitySuccess() }
        return MacAccessibilityPermissionSnapshot(
            systemTrusted: trusted, eventPostingAuthorized: eventPostingAuthorized, systemWideReadable: systemWideReadable,
            focusedElementReadable: focusedElProbeOK, treeReadable: treeReadable, runtimeObserved: MacRuntimePermissionEvidence.hasAccessibilityEvidence
        )
    }

    nonisolated static func screenRecordingSnapshot() -> MacScreenRecordingPermissionSnapshot {
        if MacProcessRuntimePolicy.isRunningTests, !MacProcessRuntimePolicy.allowsSystemPermissionPrompts {
            return MacScreenRecordingPermissionSnapshot(systemPreflight: false, runtimeCaptureSucceeded: false)
        }
        return MacScreenRecordingPermissionSnapshot(systemPreflight: CGPreflightScreenCaptureAccess(),
                                                    runtimeCaptureSucceeded: MacRuntimePermissionEvidence.hasScreenCaptureEvidence)
    }

    nonisolated static func accessibilityElementProbe(_ element: AXUIElement) -> MacAccessibilityElementProbe {
        var names: CFArray?
        let namesResult = AXUIElementCopyAttributeNames(element, &names)
        let attrCount = names.map(CFArrayGetCount) ?? 0
        var valueOK = false, firstResult: AXError?
        for attr in [kAXRoleAttribute, kAXFocusedWindowAttribute, kAXWindowsAttribute, kAXChildrenAttribute] {
            var value: CFTypeRef?
            let res = AXUIElementCopyAttributeValue(element, attr as CFString, &value)
            if firstResult == nil, res != .attributeUnsupported { firstResult = res }
            if res == .success, value != nil { valueOK = true; break }
        }
        return MacAccessibilityElementProbe(result: namesResult == .success ? namesResult : (firstResult ?? namesResult),
                                            attributeCount: attrCount, valueProbeSucceeded: valueOK)
    }

    nonisolated static func elementProbeIsEffective(attributeNamesResult: AXError, attributeCount: Int, valueProbeSucceeded: Bool) -> Bool {
        (attributeNamesResult == .success && attributeCount > 0) || valueProbeSucceeded
    }

    nonisolated static func systemWideProbeIsEffective(focusedApplicationResult: AXError, focusedPIDResult: AXError,
                                           focusedApplicationPID: pid_t, currentPID: pid_t, probeTargetsExternalApplication: Bool) -> Bool {
        focusedApplicationResult == .success && focusedPIDResult == .success
            && focusedApplicationPID > 0 && focusedApplicationPID != currentPID && probeTargetsExternalApplication
    }

    nonisolated static func accessibilityIsEffective(systemTrusted: Bool, focusedApplicationResult: AXError, hasFocusedApplication: Bool,
                                         focusedTreeProbeSucceeded: Bool = true, probeTargetsExternalApplication: Bool = true) -> Bool {
        systemTrusted || (probeTargetsExternalApplication && focusedApplicationResult == .success && hasFocusedApplication && focusedTreeProbeSucceeded)
    }

    static func permissionSubject() -> [String: String] {
        let bundleExec = Bundle.main.object(forInfoDictionaryKey: "CFBundleExecutable") as? String
        let execURL = Bundle.main.executableURL
        let signing = MacCodeSigningIdentityProbe.current()
        return [
            "bundle_id": Bundle.main.bundleIdentifier ?? "unknown", "bundle_path": Bundle.main.bundleURL.path,
            "executable": execURL?.path ?? ProcessInfo.processInfo.processName, "process_name": ProcessInfo.processInfo.processName,
            "is_main_app_process": String(execURL?.lastPathComponent == bundleExec),
            "signing_identifier": signing.signingIdentifier ?? "unknown", "team_identifier": signing.teamIdentifier ?? "none",
            "designated_requirement": signing.designatedRequirement ?? "none", "stable_signing_identity": String(signing.isStable),
        ]
    }
}

enum MacAccessibilityGuidance {
    static var enable: String { String(localized: "mac.capabilities.accessibility.enable") }
    static var reconnect: String { String(localized: "mac.capabilities.accessibility.reconnect") }
    static var failure: String {
        let route = [String(localized: "Workspace"), String(localized: "System Access"),
                     String(localized: "mac.capabilities.item.accessibility.title"), String(localized: "Reveal in Finder")].joined(separator: " → ")
        return [enable, reconnect, route].joined(separator: "\n")
    }
    static func unavailableTarget(_ name: String) -> String {
        String.localizedStringWithFormat(String(localized: "mac.capabilities.accessibility.target_unavailable"), name)
    }
}

enum MacCapabilityState: String, Sendable, Equatable {
    case ready, permissionRequired, optional

    var title: String {
        switch self {
        case .ready: NSLocalizedString("mac.capabilities.available", value: "Available", comment: "Available capability state")
        case .permissionRequired: NSLocalizedString("mac.capabilities.permission_required", value: "Permission Required", comment: "Permission required capability state")
        case .optional: NSLocalizedString("mac.capabilities.optional", value: "Optional", comment: "Optional capability state")
        }
    }
}

struct MacCapabilitySnapshot: Identifiable, Sendable, Equatable {
    enum Kind: String, Sendable, Equatable {
        case files, shell, git, network, browser, accessibility, screenRecording, automation, fullDiskAccess
    }
    let kind: Kind
    let title, detail, symbol: String
    let state: MacCapabilityState
    var id: String { kind.rawValue }
    var hasUserAction: Bool { state == .permissionRequired || (state == .optional && (kind == .automation || kind == .fullDiskAccess)) }
}

@MainActor
@Observable
final class MacCapabilityService {
    var capabilities: [MacCapabilitySnapshot] = []
    @ObservationIgnored private var refreshTask: Task<Void, Never>?
    @ObservationIgnored private var permissionProbeTask: Task<Void, Never>?

    init() {}

    func refreshAfterAppActivation() { scheduleDelayedRefreshes([250, 1_000]) }

    func refresh() {
        permissionProbeTask?.cancel()
        if MacProcessRuntimePolicy.isRunningTests, !MacProcessRuntimePolicy.allowsSystemPermissionPrompts {
            applyRefresh(accessibilityReady: false, screenReady: false, hasStableSigningIdentity: false); return
        }
        permissionProbeTask = Task { @MainActor [weak self] in
            let result = await Task.detached(priority: .utility) {
                (
                    accessibilityReady: MacSystemPermissionProbe.accessibility(),
                    screenReady: MacSystemPermissionProbe.screenRecordingSnapshot().isAuthorized,
                    hasStableSigningIdentity: MacCodeSigningIdentityProbe.current().isStable
                )
            }.value
            guard !Task.isCancelled, let self else { return }
            self.applyRefresh(accessibilityReady: result.accessibilityReady, screenReady: result.screenReady, hasStableSigningIdentity: result.hasStableSigningIdentity)
        }
    }

    private func applyRefresh(accessibilityReady: Bool, screenReady: Bool, hasStableSigningIdentity: Bool) {
        let axDetail = accessibilityReady
            ? text("mac.capabilities.item.accessibility.detail", "Required for keyboard, pointer, menu, window, and accessibility-element actions")
            : MacAccessibilityGuidance.enable + (hasStableSigningIdentity ? "" : "\n" + String(localized: "mac.capabilities.item.accessibility.unstable_detail"))
        let updated: [MacCapabilitySnapshot] = [
            .init(kind: .accessibility, title: text("mac.capabilities.item.accessibility.title", "Accessibility"), detail: axDetail, symbol: "accessibility", state: accessibilityReady ? .ready : .permissionRequired),
            .init(kind: .screenRecording, title: text("mac.capabilities.item.screen_recording.title", "Screen Recording"), detail: text("mac.capabilities.item.screen_recording.detail", "Required for screenshots and visual computer-use observation"), symbol: "rectangle.inset.filled.and.person.filled", state: screenReady ? .ready : .permissionRequired),
            .init(kind: .files, title: text("mac.capabilities.item.files.title", "Files and Workspaces"), detail: text("mac.capabilities.item.files.detail", "Availability is resolved per workspace and approved run"), symbol: "folder", state: .optional),
            .init(kind: .shell, title: text("mac.capabilities.item.shell.title", "Shell and Processes"), detail: text("mac.capabilities.item.shell.detail", "Availability is resolved by the shared agent policy for each run"), symbol: "terminal", state: .optional),
            .init(kind: .git, title: text("mac.capabilities.item.git.title", "Git and Repositories"), detail: text("mac.capabilities.item.git.detail", "Availability follows the selected workspace and agent policy"), symbol: "point.3.connected.trianglepath.dotted", state: .optional),
            .init(kind: .network, title: text("mac.capabilities.item.network.title", "Network"), detail: text("mac.capabilities.item.network.detail", "Availability follows network state and the shared agent policy"), symbol: "network", state: .optional),
            .init(kind: .browser, title: text("mac.capabilities.item.browser.title", "Chrome Browser Control"), detail: text("mac.capabilities.item.browser.detail", "Available through the installed Nola Chrome extension and agent approval"), symbol: "puzzlepiece.extension", state: .optional),
            .init(kind: .automation, title: text("mac.capabilities.item.automation.title", "App Automation"), detail: text("mac.capabilities.item.automation.detail", "macOS asks separately when Nola controls another application"), symbol: "app.badge.checkmark", state: .optional),
            .init(kind: .fullDiskAccess, title: text("mac.capabilities.item.full_disk_access.title", "Full Disk Access"), detail: text("mac.capabilities.item.full_disk_access.detail", "Optional for workflows outside user-selected workspaces"), symbol: "internaldrive", state: .optional),
        ]
        if capabilities != updated { capabilities = updated }
    }

    private func text(_ key: String, _ fallback: String) -> String { NSLocalizedString(key, value: fallback, comment: "Mac capability") }

    func request(_ kind: MacCapabilitySnapshot.Kind) {
        switch kind {
        case .accessibility:
            if MacProcessRuntimePolicy.allowsSystemPermissionPrompts, !MacSystemPermissionProbe.accessibility(prompt: true) { openPrivacyPane("Accessibility") }
        case .screenRecording:
            if MacProcessRuntimePolicy.allowsSystemPermissionPrompts, !CGRequestScreenCaptureAccess() { openPrivacyPane("ScreenCapture") }
        case .automation: openPrivacyPane("Automation")
        case .fullDiskAccess: openPrivacyPane("AllFiles")
        default: break
        }
        scheduleDelayedRefreshes([300, 1_000, 2_500, 5_000])
    }

    private func scheduleDelayedRefreshes(_ delaysMs: [Int]) {
        refresh()
        refreshTask?.cancel()
        refreshTask = Task { @MainActor [weak self] in
            for delay in delaysMs {
                try? await Task.sleep(for: .milliseconds(delay))
                guard !Task.isCancelled, let self else { return }
                self.refresh()
            }
        }
    }

    private func openPrivacyPane(_ anchor: String) {
        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_\(anchor)") { NSWorkspace.shared.open(url) }
    }
}
