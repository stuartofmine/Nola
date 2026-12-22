// SPDX-License-Identifier: Apache-2.0
import Foundation
import Darwin
import CoreLocation
import EventKit
import UIKit

nonisolated public struct IOSAgentHostCallResult: Sendable {
    public let callId: String
    public let output: AgentCoreJSONValue
    public let isError: Bool
    public let artifacts: [AgentCoreJSONValue]

    public init(callId: String, output: AgentCoreJSONValue, isError: Bool, artifacts: [AgentCoreJSONValue] = []) {
        self.callId = callId; self.output = output; self.isError = isError; self.artifacts = artifacts
    }
}

nonisolated private struct IOSAgentHostCall: Sendable {
    let callId: String
    let toolName: String
    let capability: AgentCoreCapability
    let arguments: AgentCoreJSONValue
    let grant: AgentCoreJSONValue?
    let sessionId: String?
    let executionPermit: IOSRunExecutionPermit?
}

nonisolated public struct IOSAgentSkillSnapshot: Sendable {
    public let id: String
    public let name: String
    public let summary: String
    public let instructions: String
    public let version: String?
    public let requiredTools: [String]
    public let validationSteps: [String]
    public let packageReference: String?

    public init(
        id: String, name: String, summary: String, instructions: String,
        version: String?, requiredTools: [String], validationSteps: [String], packageReference: String? = nil
    ) {
        self.id = id; self.name = name; self.summary = summary; self.instructions = instructions
        self.version = version; self.requiredTools = requiredTools
        self.validationSteps = validationSteps; self.packageReference = packageReference
    }
}

public actor IOSAgentHostExecutor {
    private static let maxFileBytes = 1_000_000
    private static let maxNetworkBytes = 2_000_000
    private static let mobileUserAgent = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1"

    private let packageRuntime: IOSApplicationRuntime?
    private var activePackageSkills: [String: Set<String>] = [:]
    private let session: URLSession
    private let eventStore = EKEventStore()
    private var activeAgentSessions: Set<String> = []
    private var agentSessionWaiters: [String: [CheckedContinuation<Void, Never>]] = [:]
    private var skillSnapshotsBySession: [String: [IOSAgentSkillSnapshot]] = [:]

    public init(session: URLSession = .shared) {
        self.session = session
        self.packageRuntime = nil
    }

    init(applicationRuntime: IOSApplicationRuntime, session: URLSession = .shared) {
        self.session = session
        self.packageRuntime = applicationRuntime
    }

    private func githubRuntime() throws -> IOSApplicationRuntime {
        try packageRuntime ?? IOSApplicationRuntime.requireShared()
    }

    public func acquireAgentSession(sessionId: String) async {
        if activeAgentSessions.insert(sessionId).inserted { return }
        await withCheckedContinuation { agentSessionWaiters[sessionId, default: []].append($0) }
    }

    public func releaseAgentSession(sessionId: String) {
        activePackageSkills.removeValue(forKey: sessionId)
        guard var waiters = agentSessionWaiters[sessionId], !waiters.isEmpty else {
            activeAgentSessions.remove(sessionId)
            agentSessionWaiters.removeValue(forKey: sessionId)
            skillSnapshotsBySession.removeValue(forKey: sessionId)
            return
        }
        let next = waiters.removeFirst()
        if waiters.isEmpty { agentSessionWaiters.removeValue(forKey: sessionId) } else { agentSessionWaiters[sessionId] = waiters }
        next.resume()
    }

    public func installSkillSnapshot(_ skills: [IOSAgentSkillSnapshot], sessionId: String) {
        activePackageSkills.removeValue(forKey: sessionId)
        skillSnapshotsBySession[sessionId] = skills
    }

    private func executeCoreWebTool(_ tool: String, arguments: AgentCoreJSONValue) -> AgentCoreJSONValue? {
        guard let argsData = try? AppleJSONCodec.encoder.encode(arguments),
              let argsObj = try? JSONSerialization.jsonObject(with: argsData) as? [String: Any],
              let coreRes = appleCoreExecuteWebTool(tool: tool, arguments: argsObj),
              coreRes.ok,
              let payloadData = try? JSONSerialization.data(withJSONObject: coreRes.payload),
              let decoded = try? AppleJSONCodec.decoder.decode(AgentCoreJSONValue.self, from: payloadData) else {
            return nil
        }
        return decoded
    }

    private func execute(_ request: IOSAgentHostCall) async -> IOSAgentHostCallResult {
        do {
            try request.executionPermit?.checkAdmission()
            let toolName = request.toolName
            if let owner = request.sessionId {
                let runtime = try githubRuntime()
                if try IOSConversationAccess.policy(owner, runtime: runtime).blockedTools.contains(toolName) {
                    throw HostExecutorError.conversationAccessDenied
                }
            }
            guard !toolName.hasPrefix("host.") && !toolName.hasPrefix("host_") else {
                throw HostExecutorError.unsupported("host")
            }
            let output: AgentCoreJSONValue
            switch request.capability {
            case .none, .skillContext:
                switch toolName {
                case "skill_invoke": output = try await invokeSkill(request)
                case "device_skill_read_resource": output = try await readSkillResource(request)
                case "memory_search": output = try searchMemory(request)
                case "list_experts": output = try listCallableExperts()
                default: throw HostExecutorError.unsupported(toolName)
                }
            case .filesRead: output = try readScopedFile(request)
            case .filesWrite: output = try writeScopedFile(request)
            case .network:
                switch toolName {
                case "web_search":
                    if let core = try executeCoreWebTool("web_search", arguments: request.arguments) { output = core } else { output = try await webSearch(request) }
                case "web_fetch":
                    if let core = try executeCoreWebTool("web_fetch", arguments: request.arguments) { output = core } else { output = try await fetchNetworkResource(request) }
                case "device_github_skill_find":
                    guard let query = request.arguments.objectFields?["query"]?.stringScalar else { throw HostExecutorError.missingArgument("query") }
                    output = try await IOSGitHubSkillPackages.request(["operation": "find", "query": query], runtime: githubRuntime())
                case "device_github_skill_install":
                    guard let url = request.arguments.objectFields?["url"]?.stringScalar else { throw HostExecutorError.missingArgument("url") }
                    let runtime = try githubRuntime()
                    let package = try await IOSGitHubSkillPackages.request(["operation": "prepare", "url": url], runtime: runtime)
                    output = try await IOSGitHubSkillPackages.shared.register(package, runtime: runtime, permit: request.executionPermit)
                default:
                    output = try await fetchNetworkResource(request)
                }
            case .clipboard: output = try await accessClipboard(request)
            case .location: output = try await currentLocation(executionPermit: request.executionPermit)
            case .calendar: output = try accessCalendar(request)
            default: throw HostExecutorError.unsupported(request.capability.rawValue)
            }
            return IOSAgentHostCallResult(callId: request.callId, output: output, isError: false, artifacts: iosAgentFileArtifacts(output: output, capability: request.capability))
        } catch {
            return IOSAgentHostCallResult(
                callId: request.callId,
                output: .object(["error": .string(error.localizedDescription), "capability": .string(request.capability.rawValue), "tool_name": .string(request.toolName)]),
                isError: true
            )
        }
    }

    public func executeBridge(
        callId: String, toolName: String, capability: AgentCoreCapability, arguments: AgentCoreJSONValue,
        grant: AgentCoreJSONValue?, sessionId: String? = nil, executionPermit: IOSRunExecutionPermit? = nil
    ) async -> IOSAgentHostCallResult {
        guard Self.installedToolCapabilities[toolName] == capability else {
            return IOSAgentHostCallResult(callId: callId, output: .object(["error": .string("Tool is not present in the installed iOS handler manifest.")]), isError: true)
        }
        return await execute(IOSAgentHostCall(callId: callId, toolName: toolName, capability: capability, arguments: arguments, grant: grant, sessionId: sessionId, executionPermit: executionPermit))
    }

    private func invokeSkill(_ request: IOSAgentHostCall) async throws -> AgentCoreJSONValue {
        guard let sessionId = request.sessionId, let object = request.arguments.objectFields,
              let requestedName = object["skill"]?.stringScalar?.trimmingCharacters(in: .whitespacesAndNewlines),
              !requestedName.isEmpty else { throw HostExecutorError.missingArgument("skill") }
        let matches = (skillSnapshotsBySession[sessionId] ?? []).filter { $0.name.trimmingCharacters(in: .whitespacesAndNewlines) == requestedName }
        guard matches.count == 1, let skill = matches.first else {
            throw HostExecutorError.unsupported(matches.isEmpty ? "unknown or disabled Skill" : "ambiguous Skill name")
        }
        guard Data(skill.instructions.utf8).count <= (skill.packageReference == nil ? 256 * 1_024 : 800_000) else {
            throw HostExecutorError.outputTooLarge
        }
        let activation = object["activation"]?.stringScalar == "session" ? "session" : "turn"
        let declaredVersion = skill.version?.trimmingCharacters(in: .whitespacesAndNewlines)
        let version = declaredVersion?.isEmpty == false ? declaredVersion! : "local"
        var payload: [String: AgentCoreJSONValue] = [
            "type": .string("invoked_skill"), "skill_id": .string(skill.id),
            "name": .string(skill.name), "display_name": .string(skill.name),
            "summary": .string(skill.summary), "version": .string(version),
            "instructions_ref": .string("nola-skill://\(skill.id)/\(version)"),
            "base_directory": .string("ios://skills/\(skill.id)"),
            "activation": .string(activation), "mode": .string("inline"),
            "budget": .object(["max_model_turns": .number(8), "max_tool_calls": .number(32), "max_elapsed_millis": .number(300_000)]),
            "arguments": object["args"] ?? .object([:]),
            "instructions": .string(skill.instructions),
            "required_tools": .array(skill.requiredTools.map { .object(["provider": .string("builtin"), "tool_name": .string($0)]) }),
            "validation_steps": .array(skill.validationSteps.map(AgentCoreJSONValue.string))
        ]
        if let reference = skill.packageReference {
            let runtime = try githubRuntime()
            try checkPackageSkill(skill, reference: reference, runtime: runtime)
            _ = try await IOSGitHubSkillPackages.request(["operation": "resolve", "instructions_ref": reference], runtime: runtime)
            try checkPackageSkill(skill, reference: reference, runtime: runtime)
            try request.executionPermit?.checkAdmission()
            activePackageSkills[sessionId, default: []].insert(skill.id)
            payload["instructions_ref"] = .string(reference)
            payload["_nola_execution_context"] = .object([
                "resource_reader": .string("device_skill_read_resource"), "skill": .string(skill.name),
                "path_base": .string("Pass paths relative to this Skill directory, including shared files referenced by its manifest.")
            ])
        }
        return .object(payload)
    }

    private func checkPackageSkill(_ skill: IOSAgentSkillSnapshot, reference: String, runtime: IOSApplicationRuntime) throws {
        guard let record = try runtime.skillEditor(id: skill.id.lowercased())?.record,
              record.enabled, record.deletedAtMs == nil, record.instructionsRef == reference, record.version == skill.version else {
            throw HostExecutorError.unsupported("Skill is disabled or has changed")
        }
    }

    private func readSkillResource(_ request: IOSAgentHostCall) async throws -> AgentCoreJSONValue {
        guard let session = request.sessionId, let args = request.arguments.objectFields,
              let name = args["skill"]?.stringScalar, let path = args["path"]?.stringScalar,
              let skill = skillSnapshotsBySession[session]?.first(where: { $0.name == name }),
              let reference = skill.packageReference, activePackageSkills[session]?.contains(skill.id) == true else {
            throw HostExecutorError.unsupported("Invoke the enabled Skill before reading its resources")
        }
        let runtime = try githubRuntime()
        try checkPackageSkill(skill, reference: reference, runtime: runtime)
        let result = try await IOSGitHubSkillPackages.request(["operation": "read", "instructions_ref": reference, "path": path], runtime: runtime)
        try request.executionPermit?.checkAdmission()
        try checkPackageSkill(skill, reference: reference, runtime: runtime)
        guard activePackageSkills[session]?.contains(skill.id) == true else { throw CancellationError() }
        return result
    }

    private func searchMemory(_ request: IOSAgentHostCall) throws -> AgentCoreJSONValue {
        guard let object = request.arguments.objectFields,
              let query = object["query"]?.stringScalar?.trimmingCharacters(in: .whitespacesAndNewlines),
              !query.isEmpty else { throw HostExecutorError.missingArgument("query") }
        guard Set(object.keys).isSubset(of: ["query", "limit"]) else { throw HostExecutorError.invalidMemoryArguments }
        let requestedLimit: Int
        if case .number(let value)? = object["limit"] { requestedLimit = Int(value) } else { requestedLimit = 8 }
        let limit = max(1, min(requestedLimit, 20))
        let candidates = try githubRuntime().recallProfileMemories(query: query, limit: 50)
        let records = try candidates.map { try AppleJSONCodec.decoder.decode(CoreMemoryRecord.self, from: AppleJSONCodec.encoder.encode($0.record)) }
        guard let plan = PersonalIntelligenceCore.selectMemories(
            CoreMemorySelectionInput(
                policy: CoreMemoryPolicy(longTermEnabled: true, automaticExtractionEnabled: true, searchLimit: limit, minimumConfidence: 0.5, maximumAgeDays: 365),
                records: Array(records), mode: .onDemand, allowedNamespaces: [], includeSessionRetention: false, now: AppleJSONCodec.iso8601String()
            )
        ) else { throw HostExecutorError.memoryUnavailable }
        let matches = plan.selected.map { selected in
            AgentCoreJSONValue.object([
                "memory_id": .string(selected.record.id), "content": .string(selected.record.content),
                "kind": .string(selected.record.kind.rawValue), "source": .string(selected.record.provenance.source),
                "requires_current_state_verification": .bool(selected.requiresCurrentStateVerification)
            ])
        }
        return .object(["type": .string("memory_search_result"), "query": .string(query), "matches": .array(matches), "plan_digest": .string(plan.planDigest)])
    }

    private func readScopedFile(_ request: IOSAgentHostCall) throws -> AgentCoreJSONValue {
        try withScopedURL(request) { url in
            if let size = try url.resourceValues(forKeys: [.fileSizeKey]).fileSize, size > Self.maxFileBytes { throw HostExecutorError.outputTooLarge }
            let data = try Data(contentsOf: url)
            guard data.count <= Self.maxFileBytes else { throw HostExecutorError.outputTooLarge }
            return .object(["uri": .string(url.absoluteString), "content": .string(String(decoding: data, as: UTF8.self)), "bytes": .number(Double(data.count))])
        }
    }

    private func writeScopedFile(_ request: IOSAgentHostCall) throws -> AgentCoreJSONValue {
        guard let content = request.arguments.objectFields?["content"]?.stringScalar ?? request.arguments.objectFields?["text"]?.stringScalar else {
            throw HostExecutorError.missingArgument("content")
        }
        let data = Data(content.utf8)
        guard data.count <= Self.maxFileBytes else { throw HostExecutorError.outputTooLarge }
        return try withScopedURL(request) { url in
            try data.write(to: url, options: .atomic)
            return .object(["uri": .string(url.absoluteString), "bytes_written": .number(Double(data.count))])
        }
    }

    private func listCallableExperts() throws -> AgentCoreJSONValue {
        let agents = try IOSAgentRoomService(runtime: githubRuntime()).directory().agents
        let callable: [AgentCoreJSONValue] = agents.compactMap { agent in
            guard agent.availability == "active" else { return nil }
            let draft = try? AppleExpertConfigurationDraft(defaults: agent.defaults)
            guard draft?.subagentCallable ?? true else { return nil }
            return .object([
                "id": .string(agent.id), "name": .string(agent.name), "description": .string(agent.description),
                "has_system_prompt": .bool(!(draft?.systemPrompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true)),
                "allowed_tools": .array((draft?.allowedTools ?? []).map(AgentCoreJSONValue.string)),
                "subagent_callable": .bool(true)
            ])
        }
        return .object(["count": .number(Double(callable.count)), "experts": .array(callable)])
    }

    private func webSearch(_ request: IOSAgentHostCall) async throws -> AgentCoreJSONValue {
        guard let rawQuery = request.arguments.objectFields?["query"]?.stringScalar?.trimmingCharacters(in: .whitespacesAndNewlines),
              !rawQuery.isEmpty else { throw HostExecutorError.missingArgument("query") }
        let maxResults: Int
        if case .number(let n)? = request.arguments.objectFields?["max_results"] { maxResults = max(1, min(10, Int(n))) } else { maxResults = 6 }

        func searchURL(_ endpoint: String, extra: [URLQueryItem] = []) -> URL? {
            var parts = URLComponents(string: endpoint)
            parts?.queryItems = extra + [URLQueryItem(name: "q", value: rawQuery)]
            if let query = parts?.percentEncodedQuery { parts?.percentEncodedQuery = query.replacingOccurrences(of: "+", with: "%2B") }
            return parts?.url
        }

        var confirmedEmpty = false
        var hits: [(title: String, url: String, snippet: String)] = []
        var provider = "duckduckgo_html"

        if let ddgURL = searchURL("https://html.duckduckgo.com/html/") {
            var urlReq = URLRequest(url: ddgURL)
            urlReq.timeoutInterval = 12
            urlReq.setValue(Self.mobileUserAgent, forHTTPHeaderField: "User-Agent")
            urlReq.setValue("text/html,application/xhtml+xml;q=0.9,*/*;q=0.1", forHTTPHeaderField: "Accept")
            if let (data, response) = try? await session.data(for: urlReq),
               let http = response as? HTTPURLResponse, (200..<400).contains(http.statusCode), data.count <= Self.maxNetworkBytes {
                let html = String(decoding: data, as: UTF8.self)
                hits = IOSMobileWebGuard.parseDuckDuckGoHTML(html, limit: maxResults)
                confirmedEmpty = html.contains("no-results__message")
            }
        }

        if hits.isEmpty, let bingURL = searchURL("https://www.bing.com/search", extra: [.init(name: "format", value: "rss")]) {
            provider = "bing_rss"
            var urlReq = URLRequest(url: bingURL)
            urlReq.timeoutInterval = 12
            urlReq.setValue("application/rss+xml, application/xml, text/xml;q=0.9, */*;q=0.1", forHTTPHeaderField: "Accept")
            if let (data, response) = try? await session.data(for: urlReq),
               let http = response as? HTTPURLResponse, (200..<400).contains(http.statusCode), data.count <= Self.maxNetworkBytes {
                let xml = String(decoding: data, as: UTF8.self)
                hits = IOSMobileWebGuard.parseBingRSS(xml, limit: maxResults)
                if xml.contains("<channel>") && xml.contains("</rss>") && !xml.contains("<item>") { confirmedEmpty = true }
            }
        }

        try Task.checkCancellation()
        guard !hits.isEmpty || confirmedEmpty else { throw HostExecutorError.searchUnavailable }
        let items: [AgentCoreJSONValue] = hits.map { .object(["title": .string($0.title), "url": .string($0.url), "snippet": .string($0.snippet)]) }
        return .object(["query": .string(rawQuery), "provider": .string(provider), "count": .number(Double(items.count)), "results": .array(items)])
    }

    private func fetchNetworkResource(_ request: IOSAgentHostCall) async throws -> AgentCoreJSONValue {
        guard let raw = request.arguments.objectFields?["url"]?.stringScalar else { throw HostExecutorError.missingArgument("HTTP(S) url") }
        let url = try IOSMobileWebGuard.validatePublicURL(raw)
        let maxChars: Int
        if case .number(let n)? = request.arguments.objectFields?["max_chars"] { maxChars = max(500, min(40_000, Int(n))) } else { maxChars = 12_000 }
        var urlRequest = URLRequest(url: url)
        urlRequest.timeoutInterval = 15
        urlRequest.setValue(Self.mobileUserAgent, forHTTPHeaderField: "User-Agent")
        urlRequest.setValue("text/html, application/json, text/plain;q=0.9, */*;q=0.1", forHTTPHeaderField: "Accept")
        let redirectGuard = PublicURLRedirectGuardDelegate()
        let (data, response) = try await session.data(for: urlRequest, delegate: redirectGuard)
        if let redirectError = redirectGuard.blockedError { throw redirectError }
        if let finalURL = response.url { _ = try IOSMobileWebGuard.validatePublicURL(finalURL.absoluteString) }
        guard data.count <= Self.maxNetworkBytes else { throw HostExecutorError.outputTooLarge }
        let http = response as? HTTPURLResponse
        let contentType = http?.value(forHTTPHeaderField: "Content-Type") ?? ""
        let rawBody = String(decoding: data, as: UTF8.self)
        let prefixLower = rawBody.prefix(512).lowercased()
        let isHTML = contentType.lowercased().contains("html") || prefixLower.contains("<html") || prefixLower.contains("<!doctype html")
        let title: String, body: String, truncated: Bool
        if isHTML {
            let extracted = IOSMobileWebGuard.extractReadableText(fromHTML: rawBody, maxChars: maxChars)
            (title, body, truncated) = (extracted.title, extracted.text, extracted.truncated)
        } else {
            title = ""
            truncated = rawBody.count > maxChars
            body = truncated ? String(rawBody.prefix(maxChars)) : rawBody
        }
        return .object([
            "url": .string((response.url ?? url).absoluteString), "status": .number(Double(http?.statusCode ?? 0)),
            "content_type": .string(contentType), "title": .string(title), "body": .string(body), "truncated": .bool(truncated)
        ])
    }

    private func accessClipboard(_ request: IOSAgentHostCall) async throws -> AgentCoreJSONValue {
        let writeText = request.arguments.objectFields?["content"]?.stringScalar ?? request.arguments.objectFields?["text"]?.stringScalar
        return try await MainActor.run {
            try request.executionPermit?.checkAdmission()
            if let writeText {
                UIPasteboard.general.string = writeText
                return .object(["written": .bool(true)])
            }
            return .object(["content": .string(UIPasteboard.general.string ?? "")])
        }
    }

    private func currentLocation(executionPermit: IOSRunExecutionPermit?) async throws -> AgentCoreJSONValue {
        let location = try await requestAgentLocation(executionPermit: executionPermit)
        return .object([
            "latitude": .number(location.coordinate.latitude), "longitude": .number(location.coordinate.longitude),
            "horizontal_accuracy_m": .number(location.horizontalAccuracy),
            "timestamp_iso": .string(AppleJSONCodec.iso8601String(from: location.timestamp))
        ])
    }

    private func accessCalendar(_ request: IOSAgentHostCall) throws -> AgentCoreJSONValue {
        if request.toolName == "device_create_calendar_event" { return try createCalendarEvent(request) }
        guard EKEventStore.authorizationStatus(for: .event) == .fullAccess else {
            throw DataSourceError.permissionDenied(source: NSLocalizedString("autogen.DataSourceTypes.2ecbc116", comment: "Calendar"))
        }
        let now = Date()
        let start = try optionalDate(request, key: "start_iso") ?? now
        let end = try optionalDate(request, key: "end_iso") ?? start.addingTimeInterval(86_400)
        guard end > start, end.timeIntervalSince(start) <= 31 * 86_400 else { throw HostExecutorError.invalidTimeRange }
        let events = eventStore.events(matching: eventStore.predicateForEvents(withStart: start, end: end, calendars: nil)).prefix(200).map { item in
            AgentCoreJSONValue.object([
                "id": .string(item.calendarItemIdentifier), "title": .string(item.title ?? ""),
                "start_iso": .string(AppleJSONCodec.iso8601String(from: item.startDate)),
                "end_iso": .string(AppleJSONCodec.iso8601String(from: item.endDate)),
                "all_day": .bool(item.isAllDay), "calendar": .string(item.calendar.title)
            ])
        }
        return .object(["events": .array(Array(events)), "truncated": .bool(events.count == 200)])
    }

    private func createCalendarEvent(_ request: IOSAgentHostCall) throws -> AgentCoreJSONValue {
        guard let title = request.arguments.objectFields?["title"]?.stringScalar?.trimmingCharacters(in: .whitespacesAndNewlines),
              !title.isEmpty else { throw HostExecutorError.missingArgument("title") }
        guard let start = try optionalDate(request, key: "start_iso"),
              let end = try optionalDate(request, key: "end_iso"),
              end > start, end.timeIntervalSince(start) <= 31 * 86_400 else { throw HostExecutorError.invalidTimeRange }
        guard let calendar = eventStore.defaultCalendarForNewEvents else { throw HostExecutorError.calendarUnavailable }
        let item = EKEvent(eventStore: eventStore)
        item.calendar = calendar; item.title = title; item.startDate = start; item.endDate = end
        item.notes = request.arguments.objectFields?["notes"]?.stringScalar
        try eventStore.save(item, span: .thisEvent, commit: true)
        return .object(["created": .bool(true), "id": .string(item.calendarItemIdentifier), "calendar": .string(calendar.title)])
    }

    private func optionalDate(_ request: IOSAgentHostCall, key: String) throws -> Date? {
        guard let raw = request.arguments.objectFields?[key]?.stringScalar else { return nil }
        guard let date = AppleJSONCodec.parseISO8601Date(raw) else { throw HostExecutorError.invalidDate(key) }
        return date
    }

    private func withScopedURL<T>(_ request: IOSAgentHostCall, operation: (URL) throws -> T) throws -> T {
        guard let grant = request.grant?.objectFields else { throw HostExecutorError.missingGrant }
        let resolvedURL: URL?
        if let encoded = grant["bookmark"]?.stringScalar, let data = Data(base64Encoded: encoded) {
            var stale = false
            resolvedURL = try? URL(resolvingBookmarkData: data, options: [], relativeTo: nil, bookmarkDataIsStale: &stale)
        } else if let raw = grant["uri"]?.stringScalar {
            resolvedURL = URL(string: raw)
        } else {
            resolvedURL = nil
        }
        guard let url = resolvedURL, url.isFileURL else { throw HostExecutorError.invalidGrant }
        let accessing = url.startAccessingSecurityScopedResource()
        defer { if accessing { url.stopAccessingSecurityScopedResource() } }
        guard accessing || url.path.hasPrefix(NSHomeDirectory()) else { throw HostExecutorError.invalidGrant }
        return try operation(url)
    }
}

nonisolated func iosAgentFileArtifacts(output: AgentCoreJSONValue, capability: AgentCoreCapability) -> [AgentCoreJSONValue] {
    guard capability == .filesRead || capability == .filesWrite,
          let rawURI = output.objectFields?["uri"]?.stringScalar,
          let url = URL(string: rawURI), url.scheme != nil else { return [] }
    let name = url.lastPathComponent.isEmpty ? "File" : url.lastPathComponent
    return [.object(["uri": .string(rawURI), "name": .string(name), "mime_type": .null, "operation": .string(capability == .filesWrite ? "create" : "read")])]
}

nonisolated private enum HostExecutorError: LocalizedError {
    case missingGrant, conversationAccessDenied, searchUnavailable, invalidGrant, outputTooLarge, invalidTimeRange, invalidMemoryArguments, memoryUnavailable, calendarUnavailable
    case missingArgument(String), unsupported(String), invalidDate(String)

    var errorDescription: String? {
        switch self {
        case .conversationAccessDenied: return String(localized: "chat.access.denied")
        case .searchUnavailable: return String(localized: "chat.access.search_error")
        case .missingGrant: return "The host call has no scoped resource grant"
        case .invalidGrant: return "The scoped resource grant is invalid"
        case .missingArgument(let name): return "The host call requires \(name)"
        case .outputTooLarge: return "Host output exceeds the mobile size limit"
        case .unsupported(let capability): return "Capability \(capability) has no iOS host executor"
        case .invalidDate(let key): return "The host call requires a valid ISO 8601 \(key)"
        case .invalidTimeRange: return "The calendar time range must be positive and no longer than 31 days"
        case .invalidMemoryArguments: return "Personal memory search accepts only query and limit. Local conversation/workspace scopes are unavailable in this tool."
        case .memoryUnavailable: return "The memory engine is unavailable. Rebuild or update Nola before retrying."
        case .calendarUnavailable: return "No writable default calendar is available"
        }
    }
}

nonisolated private final class PublicURLRedirectGuardDelegate: NSObject, URLSessionTaskDelegate, @unchecked Sendable {
    private let lock = NSLock()
    private var _blockedError: Error?
    var blockedError: Error? { lock.withLock { _blockedError } }

    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) {
        guard let targetURL = request.url else {
            lock.withLock { _blockedError = IOSMobileWebGuard.ValidationError.invalidURL }
            completionHandler(nil)
            return
        }
        do {
            _ = try IOSMobileWebGuard.validatePublicURL(targetURL.absoluteString)
            completionHandler(request)
        } catch {
            lock.withLock { _blockedError = error }
            completionHandler(nil)
        }
    }
}

@MainActor
private final class AgentExecutorLocationRequester: NSObject, CLLocationManagerDelegate {
    private static let timeoutNanoseconds: UInt64 = 15_000_000_000
    private let manager = CLLocationManager()
    private var continuation: CheckedContinuation<CLLocation, Error>?
    private var timeoutTask: Task<Void, Never>?

    override init() {
        super.init()
        manager.delegate = self
        manager.desiredAccuracy = kCLLocationAccuracyHundredMeters
    }

    private func finish(with result: Result<CLLocation, Error>) {
        timeoutTask?.cancel(); timeoutTask = nil
        guard let continuation else { return }
        self.continuation = nil
        manager.stopUpdatingLocation()
        continuation.resume(with: result)
    }

    func request() async throws -> CLLocation {
        guard CLLocationManager.locationServicesEnabled(),
              manager.authorizationStatus == .authorizedAlways || manager.authorizationStatus == .authorizedWhenInUse else {
            throw HostExecutorError.unsupported("location permission")
        }
        try Task.checkCancellation()
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                if Task.isCancelled { continuation.resume(throwing: CancellationError()); return }
                self.continuation = continuation
                self.timeoutTask = Task { @MainActor [weak self] in
                    try? await Task.sleep(nanoseconds: Self.timeoutNanoseconds)
                    if !Task.isCancelled { self?.finish(with: .failure(URLError(.timedOut))) }
                }
                manager.requestLocation()
            }
        } onCancel: {
            Task { @MainActor [weak self] in self?.finish(with: .failure(CancellationError())) }
        }
    }

    func locationManager(_ manager: CLLocationManager, didUpdateLocations locations: [CLLocation]) {
        if let location = locations.last { finish(with: .success(location)) }
    }

    func locationManager(_ manager: CLLocationManager, didFailWithError error: Error) {
        finish(with: .failure(error))
    }
}

@MainActor
private func requestAgentLocation(executionPermit: IOSRunExecutionPermit?) async throws -> CLLocation {
    try executionPermit?.checkAdmission()
    return try await AgentExecutorLocationRequester().request()
}

nonisolated public enum IOSMobileWebGuard {
    public enum ValidationError: LocalizedError, Equatable {
        case invalidURL, unsupportedScheme, blockedHost(String)

        public var errorDescription: String? {
            switch self {
            case .invalidURL: return "A valid public HTTP(S) URL is required"
            case .unsupportedScheme: return "Only http and https URLs are allowed"
            case .blockedHost(let host): return "Access to private or local host '\(host)' is blocked"
            }
        }
    }

    private static let scriptStyleRegex = try! NSRegularExpression(pattern: #"(?is)<(script|style|noscript|svg)\b[^>]*>.*?</\1>"#)
    private static let titleRegex = try! NSRegularExpression(pattern: #"(?is)<title\b[^>]*>(.*?)</title>"#)
    private static let htmlTagRegex = try! NSRegularExpression(pattern: #"(?is)<[^>]+>"#)
    private static let whitespaceRegex = try! NSRegularExpression(pattern: #"[ \t\r\f\v]+"#)
    private static let multiNewlineRegex = try! NSRegularExpression(pattern: #"\n{3,}"#)
    private static let ddgAnchorRegex = try! NSRegularExpression(pattern: #"(?is)<a\b(?=[^>]*\bclass="[^"]*\bresult__a\b[^"]*")[^>]*\bhref="([^"]+)"[^>]*>(.*?)</a>"#)
    private static let ddgSnippetRegex = try! NSRegularExpression(pattern: #"(?is)class="[^"]*result__snippet[^"]*"[^>]*>(.*?)</(?:a|div|span)>"#)
    private static let rssItemRegex = try! NSRegularExpression(pattern: #"(?is)<item\b[^>]*>(.*?)</item>"#)
    private static let rssLinkRegex = try! NSRegularExpression(pattern: #"(?is)<link\b[^>]*>(.*?)</link>"#)
    private static let rssDescRegex = try! NSRegularExpression(pattern: #"(?is)<description\b[^>]*>(.*?)</description>"#)

    public static func validatePublicURL(_ raw: String) throws -> URL {
        guard let url = URL(string: raw.trimmingCharacters(in: .whitespacesAndNewlines)) else { throw ValidationError.invalidURL }
        guard let scheme = url.scheme?.lowercased(), scheme == "http" || scheme == "https" else { throw ValidationError.unsupportedScheme }
        guard let rawHost = url.host?.trimmingCharacters(in: .whitespacesAndNewlines), !rawHost.isEmpty else { throw ValidationError.invalidURL }
        let host = rawHost.lowercased().trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
        if isBlockedHostName(host) || isPrivateIPLiteral(host) { throw ValidationError.blockedHost(host) }
        return url
    }

    private static func isBlockedHostName(_ host: String) -> Bool {
        host == "localhost" || host == "localhost.localdomain" || host == "metadata.google.internal"
            || host.hasSuffix(".localhost") || host.hasSuffix(".local") || host.hasSuffix(".internal") || host.hasSuffix(".home.arpa")
    }

    private static func isPrivateIPLiteral(_ host: String) -> Bool {
        var ipv4 = in_addr()
        if inet_pton(AF_INET, host, &ipv4) == 1 { return isPrivateIPv4(UInt32(bigEndian: ipv4.s_addr)) }
        var ipv6 = in6_addr()
        if inet_pton(AF_INET6, host, &ipv6) == 1 {
            let bytes = withUnsafeBytes(of: &ipv6) { Array($0) }
            guard bytes.count == 16 else { return true }
            let isAllZero = bytes.allSatisfy { $0 == 0 }
            let isLoopback = bytes[0..<15].allSatisfy { $0 == 0 } && bytes[15] == 1
            if isAllZero || isLoopback || (bytes[0] & 0xfe) == 0xfc || (bytes[0] == 0xfe && (bytes[1] & 0xc0) == 0x80) || bytes[0] == 0xff { return true }
            if bytes[0..<10].allSatisfy({ $0 == 0 }) && bytes[10] == 0xff && bytes[11] == 0xff {
                return isPrivateIPv4((UInt32(bytes[12]) << 24) | (UInt32(bytes[13]) << 16) | (UInt32(bytes[14]) << 8) | UInt32(bytes[15]))
            }
        }
        return false
    }

    private static func isPrivateIPv4(_ ip: UInt32) -> Bool {
        let a = (ip >> 24) & 0xff, b = (ip >> 16) & 0xff
        return a == 0 || a == 10 || a == 127 || (a == 100 && (64...127).contains(b)) || (a == 169 && b == 254)
            || (a == 172 && (16...31).contains(b)) || (a == 192 && b == 168) || a >= 224
    }

    public static func extractReadableText(fromHTML html: String, maxChars: Int) -> (title: String, text: String, truncated: Bool) {
        let title = firstCapture(in: html, regex: titleRegex).map { decodeHTMLEntities(stripTags($0)).trimmingCharacters(in: .whitespacesAndNewlines) } ?? ""
        let noScripts = scriptStyleRegex.stringByReplacingMatches(in: html, range: NSRange(html.startIndex..<html.endIndex, in: html), withTemplate: "\n")
        let noTitle = titleRegex.stringByReplacingMatches(in: noScripts, range: NSRange(noScripts.startIndex..<noScripts.endIndex, in: noScripts), withTemplate: "\n")
        let normalized = normalizeWhitespace(decodeHTMLEntities(stripTags(noTitle)))
        return normalized.count > maxChars ? (title, String(normalized.prefix(maxChars)), true) : (title, normalized, false)
    }

    public static func parseDuckDuckGoHTML(_ html: String, limit: Int) -> [(title: String, url: String, snippet: String)] {
        let range = NSRange(html.startIndex..<html.endIndex, in: html)
        let anchors = ddgAnchorRegex.matches(in: html, range: range), snippets = ddgSnippetRegex.matches(in: html, range: range)
        var results: [(title: String, url: String, snippet: String)] = []
        for (idx, match) in anchors.enumerated() {
            guard results.count < limit, match.numberOfRanges > 2,
                  let hrefRange = Range(match.range(at: 1), in: html), let titleRange = Range(match.range(at: 2), in: html) else { continue }
            let resolvedURL = unwrapDuckDuckGoURL(decodeHTMLEntities(String(html[hrefRange])))
            guard (try? validatePublicURL(resolvedURL)) != nil else { continue }
            let title = normalizeWhitespace(decodeHTMLEntities(stripTags(String(html[titleRange]))))
            guard !title.isEmpty else { continue }
            let snippet = (idx < snippets.count && snippets[idx].numberOfRanges > 1)
                ? Range(snippets[idx].range(at: 1), in: html).map { normalizeWhitespace(decodeHTMLEntities(stripTags(String(html[$0])))) } ?? ""
                : ""
            results.append((title: title, url: resolvedURL, snippet: snippet))
        }
        return results
    }

    public static func parseBingRSS(_ xml: String, limit: Int) -> [(title: String, url: String, snippet: String)] {
        let items = rssItemRegex.matches(in: xml, range: NSRange(xml.startIndex..<xml.endIndex, in: xml))
        var results: [(title: String, url: String, snippet: String)] = []
        for match in items {
            guard results.count < limit, match.numberOfRanges > 1, let bodyRange = Range(match.range(at: 1), in: xml) else { continue }
            let block = String(xml[bodyRange])
            let title = firstCapture(in: block, regex: titleRegex).map { normalizeWhitespace(decodeHTMLEntities(stripTags($0))) } ?? ""
            let link = firstCapture(in: block, regex: rssLinkRegex).map { decodeHTMLEntities($0).trimmingCharacters(in: .whitespacesAndNewlines) } ?? ""
            let desc = firstCapture(in: block, regex: rssDescRegex).map { normalizeWhitespace(decodeHTMLEntities(stripTags($0))) } ?? ""
            guard !title.isEmpty, (try? validatePublicURL(link)) != nil else { continue }
            results.append((title: title, url: link, snippet: desc))
        }
        return results
    }

    private static func unwrapDuckDuckGoURL(_ raw: String) -> String {
        let normalized = raw.hasPrefix("//") ? "https:\(raw)" : raw
        if let uddg = URLComponents(string: normalized)?.queryItems?.first(where: { $0.name == "uddg" })?.value, !uddg.isEmpty { return uddg }
        return normalized
    }

    private static func firstCapture(in text: String, regex: NSRegularExpression) -> String? {
        guard let match = regex.firstMatch(in: text, range: NSRange(text.startIndex..<text.endIndex, in: text)),
              match.numberOfRanges > 1, let r = Range(match.range(at: 1), in: text) else { return nil }
        return String(text[r])
    }

    private static func stripTags(_ html: String) -> String {
        htmlTagRegex.stringByReplacingMatches(in: html, range: NSRange(html.startIndex..<html.endIndex, in: html), withTemplate: " ")
    }

    private static func decodeHTMLEntities(_ text: String) -> String {
        text.replacingOccurrences(of: "&amp;", with: "&").replacingOccurrences(of: "&lt;", with: "<")
            .replacingOccurrences(of: "&gt;", with: ">").replacingOccurrences(of: "&quot;", with: "\"")
            .replacingOccurrences(of: "&#39;", with: "'").replacingOccurrences(of: "&apos;", with: "'")
            .replacingOccurrences(of: "&nbsp;", with: " ").replacingOccurrences(of: "<![CDATA[", with: "").replacingOccurrences(of: "]]>", with: "")
    }

    private static func normalizeWhitespace(_ text: String) -> String {
        let compact = whitespaceRegex.stringByReplacingMatches(in: text, range: NSRange(text.startIndex..<text.endIndex, in: text), withTemplate: " ")
        let lines = compact.components(separatedBy: .newlines).map { $0.trimmingCharacters(in: .whitespaces) }.joined(separator: "\n")
        return multiNewlineRegex.stringByReplacingMatches(in: lines, range: NSRange(lines.startIndex..<lines.endIndex, in: lines), withTemplate: "\n\n").trimmingCharacters(in: .whitespacesAndNewlines)
    }
}
