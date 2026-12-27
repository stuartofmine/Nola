// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Implements DataSourcePermissionManager logic in the iOS service layer.
// - Interfaces:
//   - DataSourcePermissionManager
//   - AuthorizationStatus
//   - PermissionError
// - APIs:
//   - none
//
//
//  DataSourcePermissionManager.swift
//  Nola
//
//

import Foundation
import os
import Contacts
import EventKit
import HealthKit

public final class DataSourcePermissionManager {
    public static let shared = DataSourcePermissionManager()
    
    private let logger = Logger()
    
    private init() {}
    
    
    public func checkContactsPermission() -> AuthorizationStatus {
        let status = CNContactStore.authorizationStatus(for: .contacts)
        return AuthorizationStatus(from: status)
    }
    
    // EventKit can keep reporting notDetermined after an explicit refusal
    // until relaunch. Never infer a grant or persist this across launches.
    private let refused = OSAllocatedUnfairLock<Set<DataSourceType>>(initialState: [])

    private func eventPermission(_ entity: EKEntityType, source: DataSourceType) -> AuthorizationStatus {
        let status = AuthorizationStatus(from: EKEventStore.authorizationStatus(for: entity))
        let determined = status != .notDetermined
        return refused.withLock { denied in
            if determined { denied.remove(source) }
            return denied.contains(source) ? .denied : status
        }
    }

    public func checkCalendarPermission() -> AuthorizationStatus {
        eventPermission(.event, source: .calendars)
    }

    public func checkRemindersPermission() -> AuthorizationStatus {
        eventPermission(.reminder, source: .reminders)
    }

    public func checkHealthPermission() -> AuthorizationStatus {
        guard HKHealthStore.isHealthDataAvailable() else {
            return .unavailable
        }

        // `authorizationStatus(for:)` reports write permission and is invalid
        // for this read-only data source. Track completion of the HealthKit
        // authorization flow; individual metric reads remain authoritative.
        return .notDetermined
    }
    
    public func checkAllPermissions() -> [DataSourceType: AuthorizationStatus] {
        return [
            .contacts: checkContactsPermission(),
            .calendars: checkCalendarPermission(),
            .reminders: checkRemindersPermission(),
            .health: checkHealthPermission(),
            .url: .authorized
        ]
    }
    
    
    /// Background refreshes only check permission. The permission broker and
    /// the explicit source controls are the only callers that can prompt.
    func requestReadPermission(for type: DataSourceType) async throws -> Bool {
        if type == .health { return try await requestHealthPermission() }
        let current = getPermissionStatus(for: type)
        guard current == .notDetermined else { return current.isAuthorized }
        do {
            switch type {
            case .contacts: _ = try await CNContactStore().requestAccess(for: .contacts)
            case .calendars, .reminders:
                let store = EKEventStore()
                let granted = type == .calendars
                    ? try await store.requestFullAccessToEvents()
                    : try await store.requestFullAccessToReminders()
                if !granted { refused.withLock { _ = $0.insert(type) } }
            case .health, .url: return false
            }
        } catch {
            // Contacts can throw on a normal denial. Recheck before treating it as an error.
            if getPermissionStatus(for: type) == .notDetermined { throw error }
        }
        let status = getPermissionStatus(for: type)
        logger.log(.info, "PermissionManager", "Read permission resolved",
                   metadata: ["source": type.rawValue, "granted": String(status.isAuthorized)])
        return status.isAuthorized
    }

    public func requestHealthPermission(types: Set<HKObjectType>? = nil) async throws -> Bool {
        guard HKHealthStore.isHealthDataAvailable() else {
            logger.log(.warn, "PermissionManager", "HealthKit not available")
            throw PermissionError.healthKitUnavailable
        }
        let readTypes = types ?? HealthDataSource.makeDefaultReadTypes()
        let healthSource = HealthDataSource()
        
        logger.log(.info, "PermissionManager", "Requesting health permission", metadata: ["typeCount": String(readTypes.count)])

        do {
            let granted = try await healthSource.requestAuthorization(read: readTypes)
            logger.log(.info, "PermissionManager", "Health permission result", metadata: [
                "authorized": granted ? "true" : "false"
            ])
            return granted
        } catch {
            logger.log(.error, "PermissionManager", "Health permission error", metadata: ["error": error.localizedDescription])
            throw error
        }
    }
    
    public func getPermissionStatus(for type: DataSourceType) -> AuthorizationStatus {
        switch type {
        case .contacts: return checkContactsPermission()
        case .calendars: return checkCalendarPermission()
        case .reminders: return checkRemindersPermission()
        case .health: return checkHealthPermission()
        case .url: return .authorized
        }
    }
}

@MainActor
extension ServiceContainer {
    func sourceReadPermission(_ type: DataSourceType) async -> AuthorizationStatus {
        guard type == .health, healthDataSourceEnabled else {
            return DataSourcePermissionManager.shared.getPermissionStatus(for: type)
        }
        let source = healthDataSource ?? HealthDataSource()
        switch await source.currentReadAuthorizationState() {
        case .authorized: return .authorized
        case .denied: return .denied
        case .notDetermined: return .notDetermined
        case .unavailable: return .unavailable
        }
    }

    func requestSourceReadAccess(_ type: DataSourceType) async throws -> Bool {
        if type == .health { return await requestHealthAuthorization() }
        return try await DataSourcePermissionManager.shared.requestReadPermission(for: type)
    }
}

// MARK: - Supporting Types

public enum AuthorizationStatus {
    case notDetermined
    case authorized
    case insufficient
    case denied
    case restricted
    case unavailable
    
    init(from status: CNAuthorizationStatus) {
        switch status {
        case .notDetermined: self = .notDetermined
        case .authorized: self = .authorized
        case .limited: self = .insufficient
        case .denied: self = .denied
        case .restricted: self = .restricted
        @unknown default: self = .notDetermined
        }
    }
    
    init(from status: EKAuthorizationStatus) {
        switch status {
        case .notDetermined: self = .notDetermined
        case .fullAccess: self = .authorized
        case .denied: self = .denied
        case .restricted: self = .restricted
        case .writeOnly: self = .insufficient
        @unknown default: self = .notDetermined
        }
    }
    
    init(from status: HKAuthorizationStatus) {
        switch status {
        case .notDetermined: self = .notDetermined
        case .sharingAuthorized: self = .authorized
        case .sharingDenied: self = .denied
        @unknown default: self = .notDetermined
        }
    }
    
    public var displayText: String {
        switch self {
        case .notDetermined: return NSLocalizedString("permission.status.not_requested", value: "Not requested", comment: "Permission status")
        case .authorized: return NSLocalizedString("autogen.DataSourcePermissionManager.284cc0ba", comment: "AUTOGEN")
        case .insufficient: return NSLocalizedString("autogen.DataSourcePermissionManager.28183c49", comment: "AUTOGEN")
        case .denied: return NSLocalizedString("autogen.DataSourcePermissionManager.4c7c52c7", comment: "AUTOGEN")
        case .restricted: return NSLocalizedString("autogen.DataSourcePermissionManager.93633305", comment: "AUTOGEN")
        case .unavailable: return NSLocalizedString("autogen.DataSourcePermissionManager.beff4a1c", comment: "AUTOGEN")
        }
    }
    
    public var color: String {
        switch self {
        case .notDetermined: return "gray"
        case .authorized: return "green"
        case .insufficient: return "orange"
        case .denied: return "red"
        case .restricted: return "orange"
        case .unavailable: return "gray"
        }
    }
    
    public var isAuthorized: Bool {
        return self == .authorized
    }
}

public enum PermissionError: Error, LocalizedError {
    case healthKitUnavailable
    case permissionDenied(source: String)
    case requestFailed(source: String, reason: String)
    
    public var errorDescription: String? {
        switch self {
        case .healthKitUnavailable:
            return NSLocalizedString("autogen.DataSourcePermissionManager.30b06e2f", comment: "AUTOGEN")
        case .permissionDenied(let source):
            return String(
                format: NSLocalizedString("permission.error.denied", value: "%@ permission was denied", comment: "Data source permission denied"),
                source
            )
        case .requestFailed(let source, let reason):
            return String(
                format: NSLocalizedString("permission.error.request_failed", value: "%@ permission request failed: %@", comment: "Data source permission request failed"),
                source,
                reason
            )
        }
    }
}
