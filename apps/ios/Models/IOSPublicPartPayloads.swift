// SPDX-License-Identifier: AGPL-3.0-only
// Typed, read-only public Part aliases backed by shared AppleConversationProjectionV1.
import Foundation

extension IOSConversationProjectionV1 {
    typealias TextReview = AgentCoreTextReview
    typealias TextPart = AppleConversationProjectionV1.TextPart<AgentCoreTextReview>
    typealias ReasoningPart = AppleConversationProjectionV1.ReasoningPart
    typealias ToolPart = AppleConversationProjectionV1.ToolPart<AgentCoreCapabilityOrigin, AgentCoreToolPermission, AgentCorePartArtifact>
    typealias AttachmentPart = AppleConversationProjectionV1.AttachmentPart
}
