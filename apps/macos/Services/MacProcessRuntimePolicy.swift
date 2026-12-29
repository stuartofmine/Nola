// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

nonisolated enum MacProcessRuntimePolicy {
    static let backgroundSchedulerKey = "nola.mac.backgroundScheduler.afterQuit"
    static let backgroundSchedulerDefault = true
    static let schedulerWakeNotification = "com.gaojc.Nola.background-scheduler.wake"

    static var backgroundSchedulerEnabled: Bool {
        UserDefaults.standard.object(forKey: backgroundSchedulerKey) as? Bool ?? backgroundSchedulerDefault
    }

    static func backgroundSchedulerEnabled(forApplication identifier: String) -> Bool {
        let domain = identifier as CFString
        CFPreferencesAppSynchronize(domain)
        return CFPreferencesCopyAppValue(backgroundSchedulerKey as CFString, domain) as? Bool
            ?? backgroundSchedulerDefault
    }

    private static let explicitTestModeKey = "NOLA_TEST_MODE"
    private static let systemPermissionTestKey = "NOLA_REQUIRE_MAC_SYSTEM_PERMISSIONS"
    private static let realKeychainTestKey = "NOLA_USE_REAL_KEYCHAIN_IN_TESTS"

    static var isActivelyExecutingXCTest: Bool {
        let environment = ProcessInfo.processInfo.environment
        return environment[explicitTestModeKey] == "1"
            || environment["XCTestConfigurationFilePath"] != nil
            || environment["XCTestBundlePath"] != nil
            || environment["XCTestSessionIdentifier"] != nil
            || environment["XCInjectBundle"] != nil
            || (environment["DYLD_INSERT_LIBRARIES"]?.contains("XCTest") == true)
            || NSClassFromString("XCTestCase") != nil
    }

    static var isRunningTests: Bool {
        isTestHostBundle(Bundle.main.bundleIdentifier) || isActivelyExecutingXCTest
    }

    /// True when macOS `loginwindow` TAL ("Reopen windows when logging back in"),
    /// LaunchServices, or a stale Login Item accidentally relaunches Xcode's ephemeral
    /// `-configuration Test` host (`com.gaojc.Nola.mac.tests-host`) outside `xctest`.
    static var isOrphanedTestHostLaunch: Bool {
        isOrphanedTestHostLaunch(
            bundleIdentifier: Bundle.main.bundleIdentifier,
            environment: ProcessInfo.processInfo.environment,
            hasLoadedXCTestRuntime: NSClassFromString("XCTestCase") != nil
        )
    }

    static func isOrphanedTestHostLaunch(
        bundleIdentifier: String?,
        environment: [String: String],
        hasLoadedXCTestRuntime: Bool
    ) -> Bool {
        guard isTestHostBundle(bundleIdentifier) else { return false }
        if hasLoadedXCTestRuntime { return false }
        if environment[explicitTestModeKey] == "1"
            || environment["XCTestConfigurationFilePath"] != nil
            || environment["XCTestBundlePath"] != nil
            || environment["XCTestSessionIdentifier"] != nil
            || environment["XCInjectBundle"] != nil
            || (environment["DYLD_INSERT_LIBRARIES"]?.contains("XCTest") == true)
            || environment["NOLA_CAPTURE_UI"] != nil
            || environment["NOLA_MAC_RUNTIME_ACCEPTANCE"] != nil
        {
            return false
        }
        return true
    }

    static func isTestHostBundle(_ identifier: String?) -> Bool {
        guard let lower = identifier?.lowercased() else { return false }
        return lower == "com.gaojc.nola.mac.tests-host" || lower == "com.gaojc.nola.mac.tests-host.helper"
    }

    static var allowsSystemPermissionPrompts: Bool {
        !isRunningTests
            || ProcessInfo.processInfo.environment[systemPermissionTestKey] == "1"
    }

    static var usesEphemeralCredentials: Bool {
        isRunningTests
            && ProcessInfo.processInfo.environment[realKeychainTestKey] != "1"
    }

    static var allowsStartupIntegrations: Bool {
        !isRunningTests
    }

    /// A login item must only point at an application bundle whose location is
    /// expected to survive restarts. Xcode regularly deletes DerivedData build
    /// products, while launchd / loginwindow keeps retrying the registered bundle.
    static var allowsPersistentLoginItemRegistration: Bool {
        allowsStartupIntegrations && isStableInstalledApplication(Bundle.main.bundleURL)
    }

    static var allowsPersistentBackgroundSchedulerRegistration: Bool {
        allowsPersistentLoginItemRegistration
    }

    static func isStableInstalledApplication(_ bundleURL: URL) -> Bool {
        let components = bundleURL.standardizedFileURL.pathComponents
        guard !components.contains("DerivedData") else { return false }
        guard !components.contains("Build") || !components.contains("Products") else { return false }
        return bundleURL.pathExtension.caseInsensitiveCompare("app") == .orderedSame
    }
}
