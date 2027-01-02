// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI
import UIKit

/// A canonical Part anchor shared by ordinary and expert messages. The owning
/// manager resolves the real source Host; this view never borrows a parent owner.
struct IOSCanonicalMessageSurface: View {
    @EnvironmentObject private var container: ServiceContainer
    @Environment(\.iosChatImageRemoteHostContext) private var hostContext
    @Environment(\.iosHostScreenshotPinnedSHA256) private var boundPinnedSHA256
    let conversationID: UUID?
    let messageID: String
    let part: IOSConversationProjectionV1.Part
    var allowsInteraction = true
    var readOnlyHistoryOwner: String?
    private var manager: ChatManager? { container.chatManager }
    private var reference: AppleUISurfaceReference? {
        switch part {
        case .uiSurface(let value): value.surface
        case .historical(_, _, let value): value.uiSurfaceReference
        default: nil
        }
    }
    private func accepts(_ identity: AppleUISurfaceIdentity) -> Bool {
        identity == reference?.identity && identity.owner.conversation_id == (readOnlyHistoryOwner ?? conversationID?.uuidString)
            && identity.owner.message_id == messageID
    }
    @MainActor private func pendingUI(_ identity: AppleUISurfaceIdentity) throws -> AppleUISubmission<AgentCoreJSONValue>? {
        guard accepts(identity), let manager else { throw IOSApplicationRuntimeError.invalidResponse }
        return try manager.pendingUIInteraction(identity: identity)
    }

    @MainActor private func previewUI(_ input: AppleUIPreviewInput<AgentCoreJSONValue>) async throws -> AppleUIPreviewResult<AgentCoreJSONValue> {
        guard accepts(input.identity), let manager else { throw IOSApplicationRuntimeError.invalidResponse }
        return try await manager.previewUISurface(input)
    }

    @MainActor private func readUIChanges(_ identity: AppleUISurfaceIdentity, _ revision: UInt64?) async throws -> AppleUISurfaceUpdate<AgentCoreJSONValue> {
        guard accepts(identity), let manager else { throw IOSApplicationRuntimeError.invalidResponse }
        return try await manager.readUISurfaceChanges(identity: identity, baseRevision: revision)
    }

    @MainActor private func readUIRevision(_ reference: AppleUISurfaceReference) async throws -> AppleUISnapshot<AgentCoreJSONValue>? {
        guard accepts(reference.identity) else { throw IOSApplicationRuntimeError.invalidResponse }
        if readOnlyHistoryOwner != nil {
            let runtime = container.applicationRuntime
            return try await Task.detached {
                try runtime.readUISurfaceRevision(identity: reference.identity, revision: reference.revision)
            }.value
        }
        guard let manager else { throw IOSApplicationRuntimeError.invalidResponse }
        return try await manager.readUISurfaceRevision(reference)
    }

    @MainActor private func submitUI(_ input: AppleUISubmission<AgentCoreJSONValue>) async -> AppleUISubmissionOutcome<AgentCoreJSONValue> {
        guard accepts(input.interaction.identity), let manager else {
            return .rejected(NSLocalizedString("a2ui.surface.source_changed", value: "Conversation source changed. Return to the original conversation.", comment: "UI surface source changed"))
        }
        return await manager.submitUIInteraction(input)
    }


    /// The same way to a picture as in the text of a reply, and the same full-screen view.
    private var pictures: AppleUIPictures {
        let host = hostContext, pin = host?.pinnedCertificateSHA256 ?? boundPinnedSHA256, conversation = host?.conversationID ?? conversationID?.uuidString
        return AppleUIPictures(load: { address in
            let image = try await ChatImageResource(uri: address, conversationID: conversation, artifactID: nil, baseURL: host?.baseURL, pin: pin, explicitToken: host?.token).load()
            guard let picture = image.cgImage else { throw URLError(.cannotDecodeContentData) }
            return picture
        }, viewer: { picture, title in AnyView(ChatImageLightboxSheet(image: UIImage(cgImage: picture), title: title)) })
    }

    private func belongs(_ reference: AppleUISurfaceReference) -> Bool {
        reference.identity.owner.conversation_id == (readOnlyHistoryOwner ?? conversationID?.uuidString)
            && reference.identity.owner.message_id == messageID
    }
    var body: some View {
        Group {
            switch part {
            case .uiSurface(let value):
                if belongs(value.surface), !allowsInteraction {
                    AppleUIReadOnlyReferencedSurfaceView<AgentCoreJSONValue>(reference: value.surface, summary: value.summary,
                        notice: readOnlyHistoryOwner == nil ? String(localized: "chat.expert.ui.read_only") : String(localized: "a2ui.history.readOnly"), readRevision: readUIRevision)
                        .id(value.surface.identity)
                } else if belongs(value.surface) {
                    AppleUIReferencedSurfaceView<AgentCoreJSONValue>(reference: value.surface, summary: value.summary,
                        readChanges: readUIChanges, preview: previewUI, readRevision: readUIRevision,
                        pendingSubmission: pendingUI, submit: submitUI)
                        .id(value.surface.identity)
                }
            case .historical(_, _, let history):
                if let reference = history.uiSurfaceReference, belongs(reference) {
                    AppleUIHistoryView<AgentCoreJSONValue>(reference: reference, load: readUIRevision)
                }
            default: EmptyView()
            }
        }
        .environment(\.appleUIPictures, pictures)
    }
}
