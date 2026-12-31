import Foundation

/// Immutable user intent captured on the sending actor before preparation
/// yields.
struct MacRunSubmissionSnapshot {
    let conversation: MacConversation
    let submissionID: String
    let canonicalAssistantMessageID: String
    let userMessage: MacChatMessage
    let assistantMessage: MacChatMessage
    let prompt: String
    let draft: String
    let attachments: [MacAttachment]
    let preparedAttachments: [MacPreparedAttachment]
    let contextComponents: [MacCoreContextComponent]
    let platformSelection: MacPlatformContextSelection
    let webSelection: MacWebSourceContextSelection?
    /// Nil means the chat's own private folder.
    let workspaceURL: URL?
    let remoteTarget: MacRemoteSubmissionTarget?
    var queuedUserCommandID: String? = nil
    var queuedMessageID: String? = nil
    let canonicalUserMessageID: String
    let replacement: AppleResendReplacement?
    var ownsComposerDraft = true
    var mentions: [AppleDraftMention] = []
}
