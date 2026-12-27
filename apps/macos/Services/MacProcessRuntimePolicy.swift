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

    static var isRunningTests: Bool {
        let environment = ProcessInfo.processInfo.environment
        return isTestHostBundle(Bundle.main.bundleIdentifier)
            || environment[explicitTestModeKey] == "1"
            || environment["XCTestConfigurationFilePath"] != nil
            || environment["XCTestBundlePath"] != nil
            || NSClassFromString("XCTestCase") != nil
    }

    static func isTestHostBundle(_ identifier: String?) -> Bool {
        identifier == "com.gaojc.Nola.mac.tests-host" || identifier == "com.gaojc.Nola.mac.tests-host.helper"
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
    /// products, while launchd keeps retrying the registered bundle forever.
    /// Installed applications keep the persistent scheduler; ephemeral build
    /// products use the app's in-process refresh path instead.
    static var allowsPersistentBackgroundSchedulerRegistration: Bool {
        allowsStartupIntegrations && isStableInstalledApplication(Bundle.main.bundleURL)
    }

    static func isStableInstalledApplication(_ bundleURL: URL) -> Bool {
        let components = bundleURL.standardizedFileURL.pathComponents
        guard !components.contains("DerivedData") else { return false }
        guard !components.contains("Build") || !components.contains("Products") else { return false }
        return bundleURL.pathExtension.caseInsensitiveCompare("app") == .orderedSame
    }
}
