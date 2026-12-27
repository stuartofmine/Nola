// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

/// Presentation scope only. Every operation still forwards the complete Core
/// identity to its original Host; this value grants no tools or UI authority.
nonisolated struct MacMessageSurfaceScope: Hashable {
    let conversationID: String
    let messageID: String
    let runID: String?
    func contains(_ identity: AppleUISurfaceIdentity) -> Bool {
        identity.owner.conversation_id == conversationID && identity.owner.message_id == messageID
            && (runID == nil || identity.owner.originating_run_id == runID)
    }
}

extension MacUISurfaceContext {
    func scoped(to scope: MacMessageSurfaceScope, isCurrent: @escaping () -> Bool) -> Self {
        func validate(_ identity: AppleUISurfaceIdentity) throws {
            guard isCurrent(), scope.contains(identity) else { throw MacApplicationPortError.invalidResponse }
        }
        return .init(readChanges: { identity, revision in
            try validate(identity)
            let value = try await self.readChanges(identity, revision)
            try validate(identity)
            return value
        }, preview: { input in
            try validate(input.identity)
            let value = try await self.preview(input)
            try validate(input.identity)
            return value
        }, readRevision: { reference in
            try validate(reference.identity)
            let value = try await self.readRevision(reference)
            try validate(reference.identity)
            return value
        }, pendingSubmission: { identity in
            try validate(identity)
            return try self.pendingSubmission(identity)
        }, submit: { input in
            guard self.permitsFollowupActions else {
                return .rejected(String(localized: "Expert form follow-up is not available yet."))
            }
            do { try validate(input.interaction.identity) }
            catch { return .rejected(error.localizedDescription) }
            // Once dispatched, preserve the real receipt/unknown outcome even
            // if the reader navigates away. The original Host settles it.
            return await self.submit(input)
        }, permitsFollowupActions: permitsFollowupActions, readLocalSource: {
            guard isCurrent() else { throw MacApplicationPortError.invalidResponse }
            return try self.readLocalSource()
        })
    }
}

@MainActor
private final class MacMessageSurfaceContextBox {
    var scope: MacMessageSurfaceScope?
    var context: MacUISurfaceContext?
    var isCurrent: (() -> Bool)?
    var isMounted = false
    private var cachedScoped: MacUISurfaceContext?

    func update(
        scope: MacMessageSurfaceScope,
        context: MacUISurfaceContext,
        isCurrent: @escaping () -> Bool,
        isMounted: Bool
    ) {
        self.scope = scope
        self.context = context
        self.isCurrent = isCurrent
        self.isMounted = isMounted
    }

    func stableScopedContext() -> MacUISurfaceContext? {
        guard let scope, let context else { return nil }
        if let cached = cachedScoped,
           cached.scope == scope,
           cached.permitsFollowupActions == context.permitsFollowupActions {
            return cached
        }
        let box = self
        func validate(_ identity: AppleUISurfaceIdentity) throws {
            guard box.isMounted,
                  box.isCurrent?() == true,
                  box.scope?.contains(identity) == true else {
                throw MacApplicationPortError.invalidResponse
            }
        }
        let scoped = MacUISurfaceContext(
            readChanges: { identity, revision in
                try validate(identity)
                guard let current = box.context else { throw MacApplicationPortError.invalidResponse }
                let value = try await current.readChanges(identity, revision)
                try validate(identity)
                return value
            },
            preview: { input in
                try validate(input.identity)
                guard let current = box.context else { throw MacApplicationPortError.invalidResponse }
                let value = try await current.preview(input)
                try validate(input.identity)
                return value
            },
            readRevision: { reference in
                try validate(reference.identity)
                guard let current = box.context else { throw MacApplicationPortError.invalidResponse }
                let value = try await current.readRevision(reference)
                try validate(reference.identity)
                return value
            },
            pendingSubmission: { identity in
                try validate(identity)
                guard let current = box.context else { throw MacApplicationPortError.invalidResponse }
                return try current.pendingSubmission(identity)
            },
            submit: { input in
                guard let current = box.context, current.permitsFollowupActions else {
                    return .rejected(String(localized: "Expert form follow-up is not available yet."))
                }
                do { try validate(input.interaction.identity) }
                catch { return .rejected(error.localizedDescription) }
                // Once dispatched, preserve the real receipt/unknown outcome even
                // if the reader navigates away. The original Host settles it.
                return await current.submit(input)
            },
            permitsFollowupActions: context.permitsFollowupActions,
            readLocalSource: {
                guard box.isMounted, box.isCurrent?() == true, let current = box.context else {
                    throw MacApplicationPortError.invalidResponse
                }
                return try current.readLocalSource()
            },
            identityToken: ObjectIdentifier(box),
            scope: scope
        )
        cachedScoped = scoped
        return scoped
    }
}

/// One ordinary/expert wrapper binds journal, fallback and historical cards to
/// the same message owner, Host callbacks and native layout.
struct MacMessageSurfaceContent<Content: View>: View {
    let scope: MacMessageSurfaceScope
    let context: MacUISurfaceContext
    let isCurrent: () -> Bool
    @ViewBuilder var content: () -> Content
    @State private var isMounted = false
    @State private var box = MacMessageSurfaceContextBox()
    var body: some View {
        let _ = box.update(scope: scope, context: context, isCurrent: isCurrent, isMounted: isMounted)
        let activeContext = isMounted && isCurrent() ? box.stableScopedContext() : nil
        VStack(alignment: .leading, spacing: 12) {
            content().environment(\.uiSurfaceContext, activeContext)
        }
        .onAppear {
            isMounted = true
            box.isMounted = true
        }
        .onDisappear {
            isMounted = false
            box.isMounted = false
        }
    }
}


/// Both journal and canonical readers mount the same source-bound Surface.
struct MacMessageReferencedSurface: View {
    let reference: AppleUISurfaceReference
    let summary: String
    @Environment(\.uiSurfaceContext) private var context
    var body: some View {
        if let context {
            if context.permitsFollowupActions {
                AppleUIReferencedSurfaceView<MacCanonicalJSONValue>(reference: reference, summary: summary,
                    readChanges: context.readChanges, preview: context.preview, readRevision: context.readRevision,
                    pendingSubmission: context.pendingSubmission, submit: context.submit).id(reference.identity)
            } else {
                AppleUIReadOnlyReferencedSurfaceView<MacCanonicalJSONValue>(reference: reference, summary: summary,
                    notice: String(localized: "Expert form follow-up is not available yet."), readRevision: context.readRevision)
                    .id(reference.identity)
            }
        }
    }
}
