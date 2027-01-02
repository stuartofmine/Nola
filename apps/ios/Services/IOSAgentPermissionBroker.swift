// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Maps shared agent capabilities to iOS authorization mechanisms.
// - Security: System prompts run only after explicit user approval.

import CoreLocation
import Foundation

nonisolated public struct IOSChildPermissionOwner: Sendable, Equatable, Hashable {
    public let taskID: String
    public let parentConversationID: String
    public let childConversationID: String
    public let runID: String
    public let coreSessionID: String
}

nonisolated public struct IOSAgentPermissionRequest: Sendable, Equatable {
    public let childOwner: IOSChildPermissionOwner?
    public var presentationID: String {
        guard let owner = childOwner else { return requestId }
        return ([owner.taskID, owner.parentConversationID, owner.childConversationID, owner.runID, owner.coreSessionID, requestId]
            .map { "\($0.utf8.count):\($0)" }).joined()
    }
    public let allowConversation: Bool
    public let requestId: String
    public let callId: String
    public let toolId: String
    public let capability: AgentCoreCapability
    public let rationale: String
    public let originKind: String?
    let targetPreview: String?
    public let suggestedPrefix: String?
    public let scope: String?
    public let permissionInstructions: [AgentPermissionInstruction]

    public var toolName: String { toolId }
    public var presentationRationale: String {
        guard let owner = childOwner else { return rationale }
        return String(
            format: NSLocalizedString(
                "agent.permission.child_task_rationale",
                value: "Subtask %@ requests approval\n%@",
                comment: "Child task permission approval rationale"
            ),
            owner.taskID,
            rationale
        )
    }

    /// A computer asks for something this phone lends to its chat. The person said yes already.
    init(_ request: HostDeviceToolRequest, capability: AgentCoreCapability) {
        self.init(coreRequestID: request.id, callID: request.id, capabilityID: request.toolName, capability: capability, allowConversation: false,
                  rationale: request.toolName, scope: request.argsPreview, instructions: [], childOwner: nil)
    }
    /// Constructed only after Core verifies the exact started permission effect.
    init(coreRequestID: String, callID: String, capabilityID: String, capability: AgentCoreCapability = .none, allowConversation: Bool,
         rationale: String, scope: String?, originKind: String? = nil, targetPreview: String? = nil,
         suggestedPrefix: String? = nil, instructions: [AgentPermissionInstruction], childOwner: IOSChildPermissionOwner?) {
        self.childOwner = childOwner
        self.targetPreview = targetPreview
        self.suggestedPrefix = suggestedPrefix
        requestId = coreRequestID; callId = callID; toolId = capabilityID
        self.allowConversation = allowConversation
        self.capability = capability
        self.rationale = rationale; self.scope = scope; self.originKind = originKind; permissionInstructions = instructions
    }

}

nonisolated public enum IOSAgentScopedResourceAccess: Sendable, Equatable {
    case read
    case readWrite
}

nonisolated public enum IOSAgentPermissionOutcome: Sendable, Equatable {
    case decision(requestId: String, decision: AgentCorePermissionDecision)
    case scopedResourceGranted(requestId: String, grant: AgentCoreJSONValue)
    case requiresScopedResource(requestId: String, access: IOSAgentScopedResourceAccess, suggestedScope: String?)
}

@MainActor
public final class IOSAgentPermissionBroker {
    private let dataSourcePermissions: DataSourcePermissionManager
    private let locationRequester = AgentLocationPermissionRequester()

    public convenience init() {
        self.init(dataSourcePermissions: .shared)
    }

    public init(dataSourcePermissions: DataSourcePermissionManager) {
        self.dataSourcePermissions = dataSourcePermissions
    }

    /// After the person agreed: the question of iOS itself, or the file to work on.
    public func resolve(_ request: IOSAgentPermissionRequest) async -> IOSAgentPermissionOutcome {
        switch request.capability {
        case .filesRead:
            return .requiresScopedResource(requestId: request.requestId, access: .read, suggestedScope: request.scope)
        case .filesWrite:
            return .requiresScopedResource(requestId: request.requestId, access: .readWrite, suggestedScope: request.scope)
        default:
            return .decision(requestId: request.requestId, decision: await systemAllows(request.capability) ? .allowOnce : .deny)
        }
    }

    /// iOS asks once for the place and the calendar. Later its answer stands.
    func systemAllows(_ capability: AgentCoreCapability) async -> Bool {
        switch capability {
        case .location: await locationRequester.requestWhenInUse()
        case .calendar: (try? await dataSourcePermissions.requestReadPermission(for: .calendars)) == true
        default: true
        }
    }

    public func scopedResourceWasSelected(
        for request: IOSAgentPermissionRequest,
        url: URL?
    ) -> IOSAgentPermissionOutcome {
        guard let url, url.startAccessingSecurityScopedResource() else {
            return .decision(requestId: request.requestId, decision: .deny)
        }
        defer { url.stopAccessingSecurityScopedResource() }
        let bookmark = try? url.bookmarkData(
            options: .minimalBookmark,
            includingResourceValuesForKeys: nil,
            relativeTo: nil
        )
        let grant: AgentCoreJSONValue = .object([
            "uri": .string(url.absoluteString),
            "bookmark": bookmark.map { .string($0.base64EncodedString()) } ?? .null,
            "access": .string(request.capability == .filesWrite ? "read_write" : "read")
        ])
        return .scopedResourceGranted(requestId: request.requestId, grant: grant)
    }

}

@MainActor
private final class AgentLocationPermissionRequester: NSObject, CLLocationManagerDelegate {
    private let manager = CLLocationManager()
    private var continuations: [CheckedContinuation<Bool, Never>] = []

    override init() {
        super.init()
        manager.delegate = self
    }

    func requestWhenInUse() async -> Bool {
        switch manager.authorizationStatus {
        case .authorizedAlways, .authorizedWhenInUse:
            return true
        case .denied, .restricted:
            return false
        case .notDetermined:
            return await withCheckedContinuation { continuation in
                let shouldRequest = self.continuations.isEmpty
                self.continuations.append(continuation)
                if shouldRequest {
                    manager.requestWhenInUseAuthorization()
                }
            }
        @unknown default:
            return false
        }
    }

    func locationManagerDidChangeAuthorization(_ manager: CLLocationManager) {
        guard manager.authorizationStatus != .notDetermined,
              !continuations.isEmpty else {
            return
        }
        let granted = manager.authorizationStatus == .authorizedAlways
            || manager.authorizationStatus == .authorizedWhenInUse
        let pending = continuations
        continuations.removeAll()
        for continuation in pending {
            continuation.resume(returning: granted)
        }
    }
}
