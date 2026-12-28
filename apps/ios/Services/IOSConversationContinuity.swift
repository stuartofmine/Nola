// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

extension AppleContinuityHost {
    #if DEBUG && targetEnvironment(simulator)
    // Real paired Hosts supplied by the isolated simulator run. Their names
    // and addresses never enter the installation's persistent computer list.
    @MainActor static var temporaryDirectoryProfiles: [IOSPairedHostProfile]?
    #endif

    @MainActor static func directoryProfiles() -> [IOSPairedHostProfile] {
        #if DEBUG && targetEnvironment(simulator)
        if let temporaryDirectoryProfiles { return temporaryDirectoryProfiles }
        #endif
        return IOSPairedHostRoster.loadProfiles()
    }

    @MainActor private static func credentials(for profile: IOSPairedHostProfile) -> WebAgentProvider.ActivePairedHostCredentials? {
        guard !profile.hostID.isEmpty, let url = profile.baseURL,
              let token = IOSPairedHostRoster.token(for: profile), !token.isEmpty,
              profile.hostID == ModelSelectionManager.pairedWebHostIdentity(for: url) else { return nil }
        return .init(baseURL: url, token: token, pinnedCertificateSHA256: profile.tlsCertificateSHA256,
                     displayName: profile.computerName)
    }

    @MainActor private static func directoryCredentials(for profile: IOSPairedHostProfile) -> WebAgentProvider.ActivePairedHostCredentials? {
        guard let saved = directoryProfiles().first(where: { $0.id == profile.id }),
              saved.hostID == profile.hostID, let expected = profile.baseURL, let current = saved.baseURL,
              AppleHostConnectionSetup.sameEndpoint(current, expected),
              saved.tlsCertificateSHA256 == profile.tlsCertificateSHA256 else { return nil }
        return credentials(for: saved)
    }

    /// Selecting a computer for the directory does not change the app's
    /// default Host. Recheck the exact saved pairing on every lease operation.
    @MainActor static func directoryHost(_ profile: IOSPairedHostProfile) throws -> Self {
        guard let selected = directoryCredentials(for: profile) else { throw AppleContinuityError.unpaired }
        let endpoint = try WebAgentProvider.makeEndpoint(baseURL: selected.baseURL, token: selected.token,
            pinnedCertificateSHA256: selected.pinnedCertificateSHA256)
        return try Self(endpoint: endpoint, hostID: profile.hostID, displayName: selected.displayName) {
            Self.directoryCredentials(for: profile)?.token == endpoint.token
        }
    }

    @MainActor private static func selection() -> WebAgentProvider.ActivePairedHostCredentials? {
        // Never silently switch to a different stored Host if the selected
        // one is missing its credential. Older setups may only have a model.
        let activeID = IOSPairedHostRoster.activeHostID()
        guard let selected = IOSPairedHostRoster.activeProfile() else {
            guard activeID == nil, let model = ModelSelectionManager.getAvailableModels().first(where: \.isWebBackend),
                  let connection = model.pairedHostConnection else { return nil }
            return .init(baseURL: connection.baseURL, token: connection.token,
                         pinnedCertificateSHA256: model.tlsCertificateSHA256, displayName: model.name)
        }
        guard activeID == nil || activeID == selected.id else { return nil }
        return credentials(for: selected)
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
        case .host(let client):
            value = try await IOSHostReadGate.read(from: client.host.endpoint.baseURL) {
                try await client.status()
            }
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

    func promote(question: String, answer: String, locale: String) async throws -> ApplePromotedSideConversation {
        let value: ApplePromotedSideConversation
        switch self {
        case .local(let runtime, let id):
            value = try await runtime.executeMutationAsync(AppleContinuityCommand(
                type: "conversation_side_question_promote", conversation_id: id,
                locale: locale, question: question, answer: answer
            ))
        case .host(let client):
            value = try await client.promoteSideQuestion(question: question, answer: answer, locale: locale)
        }
        guard !value.conversation_id.isEmpty else { throw AppleContinuityError.invalid }
        return value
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
