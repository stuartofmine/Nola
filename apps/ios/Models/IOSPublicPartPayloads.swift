// SPDX-License-Identifier: AGPL-3.0-only
// Typed, read-only public Part aliases backed by shared AppleConversationProjectionV1.
import Foundation

extension ChatSourceLocation: AppleSourceLocationFields {}

extension IOSConversationProjectionV1 {
    typealias TextReview = AgentCoreTextReview
    typealias TextPart = AppleConversationProjectionV1.TextPart<AgentCoreTextReview>
    typealias ReasoningPart = AppleConversationProjectionV1.ReasoningPart
    typealias FullOutput = AppleConversationProjectionV1.FullOutput
    typealias ToolExecutionSource = AppleConversationProjectionV1.ToolExecutionSource
    typealias CodeCellIdentity = AppleConversationProjectionV1.CodeCellIdentity
    typealias ToolPart = AppleConversationProjectionV1.ToolPart<AgentCoreCapabilityOrigin, AgentCoreToolPermission, AgentCorePartArtifact>
    typealias SourcePart = AppleConversationProjectionV1.SourcePart<AgentCoreSourceEvidence>
    typealias CitationPart = AppleConversationProjectionV1.CitationPart<ChatSourceLocation>
    typealias AttachmentPart = AppleConversationProjectionV1.AttachmentPart
}
