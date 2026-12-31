// SPDX-License-Identifier: AGPL-3.0-only
import CryptoKit
import Darwin
import Foundation

/// Only a canonical user part can identify an original. Never follow its URI as a URL.
nonisolated struct AppleConversationResource: Sendable {
    typealias Part = AppleConversationProjectionV1.AttachmentPart

    struct Query: Encodable, Sendable {
        let type = "read_conversation_resource_chunk"
        let conversation_id, resource_id: String
        let offset_bytes: Int
        let limit_bytes = 768 * 1024
    }

    struct Chunk: Decodable, Sendable {
        let conversation_id, resource_id, filename, mime_type, sha256: String
        let total_bytes, offset_bytes, next_offset_bytes: Int
        let data_base64: String
        let end_of_content: Bool
    }

    let url: URL
    let digest: String
    let size: Int64
    let root: URL

    func contents() throws -> Data {
        try AppleValidatedAttachmentFile.inspect(url).stagedData(in: root, expectedSize: size, digest: digest)
    }

    private static func sameOwner(_ a: String, _ b: String) -> Bool {
        a == b || (UUID(uuidString: a).map { $0 == UUID(uuidString: b) } ?? false)
    }

    static func isOriginal(_ part: Part) -> Bool {
        part.attachmentID.hasPrefix("doc-") || part.uri.hasPrefix("/api/chat/conversations/")
    }

    private static func validName(_ name: String) -> Bool {
        !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && name != "." && name != ".."
            && !name.contains("/") && !name.contains("\\") && !name.contains(":")
            && name.rangeOfCharacter(from: .controlCharacters) == nil
    }

    /// The first read authorizes even a cache hit. The file is immutable within an
    /// owner and content digest. Neither filename nor the selected model is an owner.
    @concurrent static func resolve(_ part: Part, conversationID: String, databaseURL: URL,
        source: AppleConversationSourceOwner, endpoint: AppleRemoteHostEndpoint?,
        local: @Sendable (Query) async throws -> Chunk
    ) async throws -> Self {
        let path = part.uri.components(separatedBy: "/")
        guard path.count == 7, path[0...3] == ["", "api", "chat", "conversations"],
              path[5] == "resources", path[6] == part.attachmentID,
              part.attachmentID.hasPrefix("doc-"), UUID(uuidString: String(part.attachmentID.dropFirst(4))) != nil,
              let owner = path[4].removingPercentEncoding, sameOwner(owner, conversationID),
              !owner.isEmpty, owner != ".", owner != "..", !owner.contains("/"), !owner.contains("\\"),
              validName(part.name) else { throw AppleAttachmentPipelineError.unavailable }
        let scope: [String]
        switch source {
        case .local where endpoint == nil: scope = ["local"]
        case .remote(let host, let epoch) where endpoint != nil && !host.isEmpty && !epoch.isEmpty:
            scope = ["remote", host, epoch]
        default: throw AppleAttachmentPipelineError.unavailable
        }
        let fm = FileManager.default
        #if os(macOS)
        let root = MacAppEnvironment.shared.supportRoot.appendingPathComponent("Attachments/Staged/ConversationResources", isDirectory: true)
        #else
        let root = try fm.url(for: .cachesDirectory, in: .userDomainMask, appropriateFor: nil, create: true)
            .appendingPathComponent("ConversationResources", isDirectory: true)
        #endif
        var result: Self?
        var temporary: URL?
        var file: FileHandle?
        defer {
            try? file?.close()
            if let temporary { try? fm.removeItem(at: temporary) }
        }
        var hash = SHA256()
        var offset = 0
        while true {
            try Task.checkCancellation()
            let query = Query(conversation_id: owner, resource_id: part.attachmentID, offset_bytes: offset)
            let page: Chunk
            if case .remote(let host, let epoch) = source, let endpoint {
                page = try await query.fetch(endpoint, host: host, epoch: epoch)
            } else {
                page = try await local(query)
            }
            try Task.checkCancellation()
            guard sameOwner(page.conversation_id, owner), page.resource_id == part.attachmentID,
                  page.filename == part.name, validName(page.filename),
                  part.mimeType == nil || page.mime_type == part.mimeType,
                  page.offset_bytes == offset, page.next_offset_bytes > offset,
                  page.next_offset_bytes <= page.total_bytes, page.next_offset_bytes - offset <= query.limit_bytes,
                  page.end_of_content == (page.next_offset_bytes == page.total_bytes),
                  page.sha256.utf8.count == 64, page.sha256.utf8.allSatisfy({ (48...57).contains($0) || (97...102).contains($0) }),
                  page.data_base64.utf8.count == (page.next_offset_bytes - offset + 2) / 3 * 4,
                  let bytes = Data(base64Encoded: page.data_base64), bytes.count == page.next_offset_bytes - offset
            else { throw AppleAttachmentPipelineError.unavailable }
            guard page.total_bytes <= AppleAttachmentLimits.maxFileBytes else {
                throw AppleAttachmentPipelineError.tooLarge(Int64(page.total_bytes))
            }
            if result == nil {
                let key = scope + [databaseURL.standardizedFileURL.path, owner, part.attachmentID, page.sha256]
                let directory = root.appendingPathComponent(AppleValidatedAttachmentFile.digest(try JSONEncoder().encode(key)), isDirectory: true)
                try fm.createDirectory(at: directory, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
                guard directory.resolvingSymlinksInPath().path == root.resolvingSymlinksInPath().appendingPathComponent(directory.lastPathComponent).path else {
                    throw AppleAttachmentPipelineError.unavailable
                }
                let item = Self(url: directory.appendingPathComponent(page.filename), digest: page.sha256, size: Int64(page.total_bytes), root: root)
                if fm.fileExists(atPath: item.url.path), (try? item.contents()) != nil { return item }
                let staging = directory.appendingPathComponent("." + UUID().uuidString + ".part")
                let fd = open(staging.path, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0o600)
                guard fd >= 0 else { throw AppleAttachmentPipelineError.unavailable }
                temporary = staging
                file = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
                result = item
            }
            guard let result, let file, let staging = temporary,
                  result.digest == page.sha256, result.size == page.total_bytes else { throw AppleAttachmentPipelineError.unavailable }
            try file.write(contentsOf: bytes)
            hash.update(data: bytes)
            offset = page.next_offset_bytes
            if page.end_of_content {
                try file.close()
                try Task.checkCancellation()
                guard hash.finalize().map({ String(format: "%02x", $0) }).joined() == result.digest,
                      rename(staging.path, result.url.path) == 0 else { throw AppleAttachmentPipelineError.unavailable }
                temporary = nil
                ChatAttachmentStorage.pruneCache(rootDirectory: root)
                return result
            }
        }
    }
}

private extension AppleConversationResource.Query {
    func fetch(_ endpoint: AppleRemoteHostEndpoint, host: String, epoch: String) async throws -> AppleConversationResource.Chunk {
        guard !endpoint.token.isEmpty, MobileHostTransportPolicy.allows(endpoint.baseURL) else {
            throw AppleAttachmentPipelineError.unavailable
        }
        let url = endpoint.url(path: "chat/conversations/\(conversation_id)/resources/\(resource_id)/chunk", useMobilePrefix: false)
        let request = try AppleRemoteHostHTTP.makeRequest(url: url, method: "POST", token: endpoint.token,
            clientName: endpoint.clientName, jsonBody: ["offset_bytes": offset_bytes, "limit_bytes": limit_bytes,
                "expected_host_id": host, "expected_source_store_epoch": epoch], encryptBody: true)
        let (data, response) = try await AppleBoundedHTTP.read(request, session: endpoint.session, limit: 2 * 1024 * 1024)
        guard response.statusCode == 200, response.url == url,
              let envelope = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              envelope["type"] as? String == "encrypted" else { throw AppleAttachmentPipelineError.unavailable }
        let object = try AppleMobileBridgeCrypto.decryptJSON(envelope, token: endpoint.token)
        return try AppleJSONCodec.decoder.decode(AppleConversationResource.Chunk.self, from: JSONSerialization.data(withJSONObject: object))
    }
}
