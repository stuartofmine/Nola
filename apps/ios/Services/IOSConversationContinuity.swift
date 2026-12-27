// SPDX-License-Identifier: Apache-2.0
import Foundation

extension AppleContinuityHost {
    @MainActor private static func selection() -> WebAgentProvider.ActivePairedHostCredentials? {
        // Never silently switch to a different stored Host if the selected
        // one is missing its credential. Older setups may only have a model.
        let activeID = IOSPairedHostRoster.activeHostID()
        guard let selected = IOSPairedHostRoster.activeProfile() else {
            guard activeID == nil else { return nil }
            return WebAgentProvider.activePairedHostCredentials()
        }
        guard activeID == nil || activeID == selected.id,
              let url = selected.baseURL, let token = IOSPairedHostRoster.token(for: selected), !token.isEmpty,
              selected.hostID == ModelSelectionManager.pairedWebHostIdentity(for: url) else { return nil }
        return .init(baseURL: url, token: token, pinnedCertificateSHA256: selected.tlsCertificateSHA256,
                     displayName: selected.displayName)
    }

    @MainActor static func active() throws -> Self {
        guard let selected = selection(),
              let identity = ModelSelectionManager.pairedWebHostIdentity(for: selected.baseURL),
              !identity.isEmpty else { throw AppleContinuityError.unpaired }
        return try .init(url: selected.baseURL, token: selected.token, id: identity,
                         pin: selected.pinnedCertificateSHA256, name: selected.displayName)
    }

    @MainActor init(url: URL, token: String, id: String, pin: String?, name: String) throws {
        guard !token.isEmpty, !id.isEmpty else { throw AppleContinuityError.unpaired }
        let endpoint = try WebAgentProvider.makeEndpoint(baseURL: url, token: token, pinnedCertificateSHA256: pin)
        try self.init(endpoint: endpoint, hostID: id, displayName: name) {
            guard let profile = Self.selection() else { return false }
            return profile.baseURL == endpoint.baseURL && profile.token == endpoint.token
                && profile.pinnedCertificateSHA256 == pin
                && ModelSelectionManager.pairedWebHostIdentity(for: profile.baseURL) == id
        }
    }
}

nonisolated enum IOSConversationSource: Sendable {
    case local(IOSApplicationRuntime, String)
    case host(AppleHostConversationClient)

    var id: String {
        switch self { case .local(_, let id): return id; case .host(let client): return client.owner }
    }

    func status() async throws -> AppleConversationHandoff {
        let value: AppleConversationHandoff
        switch self {
        case .local(let runtime, let id):
            value = try await runtime.executeQueryAsync(AppleContinuityCommand(type: "conversation_handoff_status", conversation_id: id))
        case .host(let client): value = try await client.status()
        }
        guard AppleRemoteHostAPI.sameOwner(value.conversation_id, id) else { throw AppleContinuityError.invalid }
        return value
    }

    func ask(_ text: String, locale: String) async throws -> String {
        let value: AppleSideAnswer
        switch self {
        case .local(let runtime, let id):
            value = try await runtime.executeMutationAsync(AppleContinuityCommand(type: "conversation_side_question", conversation_id: id,
                                                                     locale: locale, question: text))
        case .host(let client):
            value = try await client.question(text, locale: locale)
        }
        guard AppleRemoteHostAPI.sameOwner(value.conversation_id, id), !value.answer.isEmpty else { throw AppleContinuityError.invalid }
        return value.answer
    }

    func transcript(locale: String) async throws -> Data {
        var bytes = Data(), revision: UInt64?
        var offset: Int64 = 0
        repeat {
            try Task.checkCancellation()
            let page: AppleTranscriptPage
            switch self {
            case .local(let runtime, let id):
                page = try await runtime.executeQueryAsync(AppleContinuityCommand(type: "conversation_transcript", conversation_id: id,
                    locale: locale, offset: offset, limit: 65_536, revision: revision))
            case .host(let client):
                page = try await client.transcript(offset: offset, revision: revision, locale: locale)
            }
            try page.validate(owner: id, offset: offset, expectedRevision: revision)
            bytes.append(contentsOf: page.text.utf8)
            if !page.has_more { return bytes }
            revision = page.revision
            offset = page.next_offset
        } while true
    }
}
