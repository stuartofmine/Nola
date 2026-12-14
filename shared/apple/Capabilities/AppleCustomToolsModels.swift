// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Shared Swift models and Core command envelopes for Nola Custom Tools & Toolsets
//   matching `crates/nola-modules/src/custom_tools.rs` and `crates/nola-app/src/daemon.rs`.

import Foundation

nonisolated enum AppleCustomToolJSONValue: Codable, Equatable, Sendable {
    case null
    case bool(Bool)
    case int(Int64)
    case double(Double)
    case string(String)
    case array([AppleCustomToolJSONValue])
    case object([String: AppleCustomToolJSONValue])

    static var emptyObject: AppleCustomToolJSONValue { .object([:]) }

    static var defaultParametersSchema: AppleCustomToolJSONValue {
        .object([
            "type": .string("object"),
            "properties": .object([:]),
            "required": .array([]),
        ])
    }

    init(from decoder: Decoder) throws {
        let container = try decoder.singleValueContainer()
        if container.decodeNil() {
            self = .null
        } else if let b = try? container.decode(Bool.self) {
            self = .bool(b)
        } else if let i = try? container.decode(Int64.self) {
            self = .int(i)
        } else if let d = try? container.decode(Double.self) {
            self = .double(d)
        } else if let s = try? container.decode(String.self) {
            self = .string(s)
        } else if let a = try? container.decode([AppleCustomToolJSONValue].self) {
            self = .array(a)
        } else if let o = try? container.decode([String: AppleCustomToolJSONValue].self) {
            self = .object(o)
        } else {
            throw DecodingError.dataCorruptedError(
                in: container,
                debugDescription: "Unsupported JSON value"
            )
        }
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.singleValueContainer()
        switch self {
        case .null:
            try container.encodeNil()
        case .bool(let b):
            try container.encode(b)
        case .int(let i):
            try container.encode(i)
        case .double(let d):
            try container.encode(d)
        case .string(let s):
            try container.encode(s)
        case .array(let a):
            try container.encode(a)
        case .object(let o):
            try container.encode(o)
        }
    }

    static func parse(_ rawJSON: String) throws -> AppleCustomToolJSONValue {
        let trimmed = rawJSON.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, let data = trimmed.data(using: .utf8) else {
            return .emptyObject
        }
        return try JSONDecoder().decode(AppleCustomToolJSONValue.self, from: data)
    }

    func prettyPrinted() -> String {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        guard let data = try? encoder.encode(self),
              let text = String(data: data, encoding: .utf8) else {
            return "{}"
        }
        return text
    }
}

nonisolated enum AppleCustomToolDriverKind: String, CaseIterable, Identifiable, Codable, Equatable, Sendable {
    case http = "http"
    case shell = "shell"
    case quickJs = "quick_js"
    case sqlite = "sqlite"

    var id: String { rawValue }

    var badgeLabel: String {
        switch self {
        case .http: return "HTTP"
        case .shell: return "Shell"
        case .quickJs: return "QuickJS"
        case .sqlite: return "SQLite"
        }
    }

    var systemImage: String {
        switch self {
        case .http: return "network"
        case .shell: return "terminal"
        case .quickJs: return "curlybraces"
        case .sqlite: return "cylinder.split.1x2"
        }
    }
}

nonisolated enum AppleCustomToolDriver: Codable, Equatable, Sendable {
    case http(
        method: String,
        urlTemplate: String,
        headers: [String: String],
        bodyTemplate: String?,
        authHeader: String?,
        authPrefix: String,
        timeoutSecs: UInt64
    )
    case shell(
        commandTemplate: String,
        timeoutSecs: UInt64,
        expectedDurationSecs: UInt64?
    )
    case quickJs(
        script: String,
        timeoutSecs: UInt64
    )
    case sqlite(
        dbPath: String,
        queryTemplate: String,
        paramOrder: [String],
        maxRows: Int
    )

    var kind: AppleCustomToolDriverKind {
        switch self {
        case .http: return .http
        case .shell: return .shell
        case .quickJs: return .quickJs
        case .sqlite: return .sqlite
        }
    }

    var summaryLine: String {
        switch self {
        case .http(let method, let urlTemplate, _, _, _, _, _):
            return "\(method.uppercased()) \(urlTemplate)"
        case .shell(let commandTemplate, _, _):
            return commandTemplate
        case .quickJs(let script, _):
            let firstLine = script
                .split(whereSeparator: \.isNewline)
                .map { $0.trimmingCharacters(in: .whitespaces) }
                .first { !$0.isEmpty } ?? ""
            return firstLine
        case .sqlite(let dbPath, let queryTemplate, _, _):
            let compactQuery = queryTemplate
                .split(whereSeparator: \.isNewline)
                .map { $0.trimmingCharacters(in: .whitespaces) }
                .joined(separator: " ")
            return dbPath.isEmpty ? compactQuery : "\(dbPath) · \(compactQuery)"
        }
    }

    private enum CodingKeys: String, CodingKey {
        case kind
        case method
        case urlTemplate = "url_template"
        case headers
        case bodyTemplate = "body_template"
        case authHeader = "auth_header"
        case authPrefix = "auth_prefix"
        case timeoutSecs = "timeout_secs"
        case commandTemplate = "command_template"
        case expectedDurationSecs = "expected_duration_secs"
        case script
        case dbPath = "db_path"
        case queryTemplate = "query_template"
        case paramOrder = "param_order"
        case maxRows = "max_rows"
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let kind = try c.decode(AppleCustomToolDriverKind.self, forKey: .kind)
        switch kind {
        case .http:
            self = .http(
                method: try c.decodeIfPresent(String.self, forKey: .method) ?? "GET",
                urlTemplate: try c.decodeIfPresent(String.self, forKey: .urlTemplate) ?? "",
                headers: try c.decodeIfPresent([String: String].self, forKey: .headers) ?? [:],
                bodyTemplate: try c.decodeIfPresent(String.self, forKey: .bodyTemplate),
                authHeader: try c.decodeIfPresent(String.self, forKey: .authHeader),
                authPrefix: try c.decodeIfPresent(String.self, forKey: .authPrefix) ?? "Bearer ",
                timeoutSecs: try c.decodeIfPresent(UInt64.self, forKey: .timeoutSecs) ?? 30
            )
        case .shell:
            self = .shell(
                commandTemplate: try c.decodeIfPresent(String.self, forKey: .commandTemplate) ?? "",
                timeoutSecs: try c.decodeIfPresent(UInt64.self, forKey: .timeoutSecs) ?? 30,
                expectedDurationSecs: try c.decodeIfPresent(UInt64.self, forKey: .expectedDurationSecs)
            )
        case .quickJs:
            self = .quickJs(
                script: try c.decodeIfPresent(String.self, forKey: .script) ?? "",
                timeoutSecs: try c.decodeIfPresent(UInt64.self, forKey: .timeoutSecs) ?? 30
            )
        case .sqlite:
            self = .sqlite(
                dbPath: try c.decodeIfPresent(String.self, forKey: .dbPath) ?? "",
                queryTemplate: try c.decodeIfPresent(String.self, forKey: .queryTemplate) ?? "",
                paramOrder: try c.decodeIfPresent([String].self, forKey: .paramOrder) ?? [],
                maxRows: try c.decodeIfPresent(Int.self, forKey: .maxRows) ?? 100
            )
        }
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .http(let method, let urlTemplate, let headers, let bodyTemplate, let authHeader, let authPrefix, let timeoutSecs):
            try c.encode(AppleCustomToolDriverKind.http, forKey: .kind)
            try c.encode(method, forKey: .method)
            try c.encode(urlTemplate, forKey: .urlTemplate)
            try c.encode(headers, forKey: .headers)
            try c.encodeIfPresent(bodyTemplate, forKey: .bodyTemplate)
            try c.encodeIfPresent(authHeader, forKey: .authHeader)
            try c.encode(authPrefix, forKey: .authPrefix)
            try c.encode(timeoutSecs, forKey: .timeoutSecs)
        case .shell(let commandTemplate, let timeoutSecs, let expectedDurationSecs):
            try c.encode(AppleCustomToolDriverKind.shell, forKey: .kind)
            try c.encode(commandTemplate, forKey: .commandTemplate)
            try c.encode(timeoutSecs, forKey: .timeoutSecs)
            try c.encodeIfPresent(expectedDurationSecs, forKey: .expectedDurationSecs)
        case .quickJs(let script, let timeoutSecs):
            try c.encode(AppleCustomToolDriverKind.quickJs, forKey: .kind)
            try c.encode(script, forKey: .script)
            try c.encode(timeoutSecs, forKey: .timeoutSecs)
        case .sqlite(let dbPath, let queryTemplate, let paramOrder, let maxRows):
            try c.encode(AppleCustomToolDriverKind.sqlite, forKey: .kind)
            try c.encode(dbPath, forKey: .dbPath)
            try c.encode(queryTemplate, forKey: .queryTemplate)
            try c.encode(paramOrder, forKey: .paramOrder)
            try c.encode(maxRows, forKey: .maxRows)
        }
    }
}

nonisolated struct AppleCustomToolDef: Codable, Identifiable, Equatable, Sendable {
    var id: String
    var name: String
    var displayName: String
    var description: String
    var parametersSchema: AppleCustomToolJSONValue
    var driver: AppleCustomToolDriver
    var readOnly: Bool
    var domain: String
    var enabled: Bool
    var hasSecret: Bool
    var tags: [String]
    var createdAtMs: Int64
    var updatedAtMs: Int64

    enum CodingKeys: String, CodingKey {
        case id
        case name
        case displayName = "display_name"
        case description
        case parametersSchema = "parameters_schema"
        case driver
        case readOnly = "read_only"
        case domain
        case enabled
        case hasSecret = "has_secret"
        case tags
        case createdAtMs = "created_at_ms"
        case updatedAtMs = "updated_at_ms"
    }

    init(
        id: String = "",
        name: String,
        displayName: String = "",
        description: String = "",
        parametersSchema: AppleCustomToolJSONValue = .defaultParametersSchema,
        driver: AppleCustomToolDriver,
        readOnly: Bool = true,
        domain: String = "external",
        enabled: Bool = true,
        hasSecret: Bool = false,
        tags: [String] = [],
        createdAtMs: Int64 = 0,
        updatedAtMs: Int64 = 0
    ) {
        self.id = id
        self.name = name
        self.displayName = displayName
        self.description = description
        self.parametersSchema = parametersSchema
        self.driver = driver
        self.readOnly = readOnly
        self.domain = domain
        self.enabled = enabled
        self.hasSecret = hasSecret
        self.tags = tags
        self.createdAtMs = createdAtMs
        self.updatedAtMs = updatedAtMs
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.id = try c.decodeIfPresent(String.self, forKey: .id) ?? ""
        self.name = try c.decode(String.self, forKey: .name)
        self.displayName = try c.decodeIfPresent(String.self, forKey: .displayName) ?? ""
        self.description = try c.decodeIfPresent(String.self, forKey: .description) ?? ""
        self.parametersSchema = try c.decodeIfPresent(AppleCustomToolJSONValue.self, forKey: .parametersSchema)
            ?? .defaultParametersSchema
        self.driver = try c.decode(AppleCustomToolDriver.self, forKey: .driver)
        self.readOnly = try c.decodeIfPresent(Bool.self, forKey: .readOnly) ?? true
        self.domain = try c.decodeIfPresent(String.self, forKey: .domain) ?? "external"
        self.enabled = try c.decodeIfPresent(Bool.self, forKey: .enabled) ?? true
        self.hasSecret = try c.decodeIfPresent(Bool.self, forKey: .hasSecret) ?? false
        self.tags = try c.decodeIfPresent([String].self, forKey: .tags) ?? []
        self.createdAtMs = try c.decodeIfPresent(Int64.self, forKey: .createdAtMs) ?? 0
        self.updatedAtMs = try c.decodeIfPresent(Int64.self, forKey: .updatedAtMs) ?? 0
    }
}

nonisolated enum AppleToolsetActivationMode: String, CaseIterable, Identifiable, Codable, Equatable, Sendable {
    case alwaysActive = "always_active"
    case onDemand = "on_demand"

    var id: String { rawValue }
}

nonisolated struct AppleToolsetDef: Codable, Identifiable, Equatable, Sendable {
    var id: String
    var name: String
    var description: String
    var icon: String
    var builtinPreset: Bool
    var builtinTools: [String]
    var mcpServers: [String]
    var customToolIds: [String]
    var excludedTools: [String]
    var activationMode: AppleToolsetActivationMode
    var readOnlyOnly: Bool
    var enabled: Bool
    var createdAtMs: Int64
    var updatedAtMs: Int64

    var localizedName: String {
        guard builtinPreset else { return name }
        let key = "custom_tools.preset.\(id).name"
        let translated = NSLocalizedString(key, comment: "")
        return translated != key ? translated : name
    }

    var localizedDescription: String {
        guard builtinPreset else { return description }
        let key = "custom_tools.preset.\(id).desc"
        let translated = NSLocalizedString(key, comment: "")
        return translated != key ? translated : description
    }

    enum CodingKeys: String, CodingKey {
        case id
        case name
        case description
        case icon
        case builtinPreset = "builtin_preset"
        case builtinTools = "builtin_tools"
        case mcpServers = "mcp_servers"
        case customToolIds = "custom_tool_ids"
        case excludedTools = "excluded_tools"
        case activationMode = "activation_mode"
        case readOnlyOnly = "read_only_only"
        case enabled
        case createdAtMs = "created_at_ms"
        case updatedAtMs = "updated_at_ms"
    }

    init(
        id: String = "",
        name: String,
        description: String = "",
        icon: String = "wrench",
        builtinPreset: Bool = false,
        builtinTools: [String] = [],
        mcpServers: [String] = [],
        customToolIds: [String] = [],
        excludedTools: [String] = [],
        activationMode: AppleToolsetActivationMode = .onDemand,
        readOnlyOnly: Bool = false,
        enabled: Bool = true,
        createdAtMs: Int64 = 0,
        updatedAtMs: Int64 = 0
    ) {
        self.id = id
        self.name = name
        self.description = description
        self.icon = icon
        self.builtinPreset = builtinPreset
        self.builtinTools = builtinTools
        self.mcpServers = mcpServers
        self.customToolIds = customToolIds
        self.excludedTools = excludedTools
        self.activationMode = activationMode
        self.readOnlyOnly = readOnlyOnly
        self.enabled = enabled
        self.createdAtMs = createdAtMs
        self.updatedAtMs = updatedAtMs
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.id = try c.decodeIfPresent(String.self, forKey: .id) ?? ""
        self.name = try c.decode(String.self, forKey: .name)
        self.description = try c.decodeIfPresent(String.self, forKey: .description) ?? ""
        self.icon = try c.decodeIfPresent(String.self, forKey: .icon) ?? "wrench"
        self.builtinPreset = try c.decodeIfPresent(Bool.self, forKey: .builtinPreset) ?? false
        self.builtinTools = try c.decodeIfPresent([String].self, forKey: .builtinTools) ?? []
        self.mcpServers = try c.decodeIfPresent([String].self, forKey: .mcpServers) ?? []
        self.customToolIds = try c.decodeIfPresent([String].self, forKey: .customToolIds) ?? []
        self.excludedTools = try c.decodeIfPresent([String].self, forKey: .excludedTools) ?? []
        self.activationMode = try c.decodeIfPresent(AppleToolsetActivationMode.self, forKey: .activationMode) ?? .onDemand
        self.readOnlyOnly = try c.decodeIfPresent(Bool.self, forKey: .readOnlyOnly) ?? false
        self.enabled = try c.decodeIfPresent(Bool.self, forKey: .enabled) ?? true
        self.createdAtMs = try c.decodeIfPresent(Int64.self, forKey: .createdAtMs) ?? 0
        self.updatedAtMs = try c.decodeIfPresent(Int64.self, forKey: .updatedAtMs) ?? 0
    }
}

nonisolated struct AppleToolsetExportBundle: Codable, Equatable, Sendable {
    var schemaVersion: UInt32
    var exportedAtMs: Int64
    var toolset: AppleToolsetDef
    var customTools: [AppleCustomToolDef]
    var requiresSecrets: [String]

    enum CodingKeys: String, CodingKey {
        case schemaVersion = "schema_version"
        case exportedAtMs = "exported_at_ms"
        case toolset
        case customTools = "custom_tools"
        case requiresSecrets = "requires_secrets"
    }

    init(
        schemaVersion: UInt32 = 1,
        exportedAtMs: Int64 = 0,
        toolset: AppleToolsetDef,
        customTools: [AppleCustomToolDef] = [],
        requiresSecrets: [String] = []
    ) {
        self.schemaVersion = schemaVersion
        self.exportedAtMs = exportedAtMs
        self.toolset = toolset
        self.customTools = customTools
        self.requiresSecrets = requiresSecrets
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.schemaVersion = try c.decodeIfPresent(UInt32.self, forKey: .schemaVersion) ?? 1
        self.exportedAtMs = try c.decodeIfPresent(Int64.self, forKey: .exportedAtMs) ?? 0
        self.toolset = try c.decode(AppleToolsetDef.self, forKey: .toolset)
        self.customTools = try c.decodeIfPresent([AppleCustomToolDef].self, forKey: .customTools) ?? []
        self.requiresSecrets = try c.decodeIfPresent([String].self, forKey: .requiresSecrets) ?? []
    }

    func prettyPrintedJSON() throws -> String {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        let data = try encoder.encode(self)
        return String(decoding: data, as: UTF8.self)
    }
}

// MARK: - Core Command & Response Envelopes

nonisolated struct AppleCustomToolsListResponse: Decodable, Sendable {
    let ok: Bool?
    let tools: [AppleCustomToolDef]
}

nonisolated struct AppleCustomToolSingleResponse: Decodable, Sendable {
    let ok: Bool?
    let tool: AppleCustomToolDef
}

nonisolated struct AppleCustomToolDeleteResponse: Decodable, Sendable {
    let ok: Bool?
    let deleted: Bool
    let id: String
}

nonisolated struct AppleCustomToolTestResponse: Decodable, Equatable, Sendable {
    let ok: Bool
    let isError: Bool?
    let display: String
    let output: AppleCustomToolJSONValue?

    var formattedOutput: String {
        if let output {
            let pretty = output.prettyPrinted()
            if !pretty.isEmpty { return pretty }
        }
        return display
    }
}

nonisolated struct AppleToolsetsListResponse: Decodable, Sendable {
    let ok: Bool?
    let toolsets: [AppleToolsetDef]
    let builtin_tools: [String]?
    let mcp_servers: [String]?
}

nonisolated struct AppleToolsetSingleResponse: Decodable, Sendable {
    let ok: Bool?
    let toolset: AppleToolsetDef
}

nonisolated struct AppleToolsetDeleteResponse: Decodable, Sendable {
    let ok: Bool?
    let deleted: Bool
    let id: String
}

nonisolated struct AppleToolsetExportResponse: Decodable, Sendable {
    let ok: Bool?
    let bundle: AppleToolsetExportBundle
}

nonisolated enum AppleCustomToolsCommands {
    struct ListCustomTools: Encodable, Sendable {
        let type = "custom_tools_list"
    }

    struct CreateCustomTool: Encodable, Sendable {
        let type = "custom_tool_create"
        let tool: AppleCustomToolDef
        let secret: String?
    }

    struct UpdateCustomTool: Encodable, Sendable {
        let type = "custom_tool_update"
        let id: String
        let tool: AppleCustomToolDef
        let secret: String?
    }

    struct DeleteCustomTool: Encodable, Sendable {
        let type = "custom_tool_delete"
        let id: String
    }

    struct TestCustomTool: Encodable, Sendable {
        let type = "custom_tool_test"
        let id: String
        let arguments: AppleCustomToolJSONValue
    }

    struct ListToolsets: Encodable, Sendable {
        let type = "toolsets_list"
    }

    struct CreateToolset: Encodable, Sendable {
        let type = "toolset_create"
        let toolset: AppleToolsetDef
    }

    struct UpdateToolset: Encodable, Sendable {
        let type = "toolset_update"
        let id: String
        let toolset: AppleToolsetDef
    }

    struct DeleteToolset: Encodable, Sendable {
        let type = "toolset_delete"
        let id: String
    }

    struct ExportToolset: Encodable, Sendable {
        let type = "toolset_export"
        let id: String
    }

    struct ImportToolset: Encodable, Sendable {
        let type = "toolset_import"
        let bundle: AppleToolsetExportBundle
    }
}

nonisolated enum AppleCustomToolsHelpers {
    static func parseCSVList(_ raw: String) -> [String] {
        raw.split { $0 == "," || $0 == "\n" || $0 == ";" }
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
    }
}

import SwiftUI

struct AppleToolsetMembers: View {
    let directory: AppleToolsetsListResponse?
    @Binding var builtins: Set<String>
    @Binding var servers: Set<String>
    @State private var search = ""

    var body: some View {
        DisclosureGroup {
            TextField("tools.ui.search", text: $search)
            choices(directory?.builtin_tools, $builtins, isBuiltin: true)
        } label: {
            Text(String(format: String(localized: "tools.count.builtin"), builtins.count))
        }
        if !servers.isEmpty || directory?.mcp_servers?.isEmpty == false {
            DisclosureGroup {
                choices(directory?.mcp_servers, $servers)
            } label: {
                Text(String(format: String(localized: "tools.count.mcp"), servers.count))
            }
        }
    }

    private func choices(_ values: [String]?, _ selection: Binding<Set<String>>, isBuiltin: Bool = false) -> some View {
        let ids = Set(values ?? []).union(selection.wrappedValue).sorted()
        let matches = ids.filter { id in
            !isBuiltin || search.isEmpty || id.localizedCaseInsensitiveContains(search)
                || AppleToolDisplayName.localized(id)?.localizedCaseInsensitiveContains(search) == true
        }
        return ScrollView {
            LazyVStack(alignment: .leading) {
                ForEach(matches, id: \.self) { id in
                    Toggle(isBuiltin ? AppleToolDisplayName.localized(id) ?? id : id, isOn: Binding(get: { selection.wrappedValue.contains(id) }, set: { enabled in
                        if enabled { selection.wrappedValue.insert(id) } else { selection.wrappedValue.remove(id) }
                    }))
                }
            }
        }.frame(height: min(210, CGFloat(matches.count) * 44))
    }
}

struct AppleExpertToolsets: View {
    @Binding var selection: [String]
    let load: @Sendable () throws -> [AppleToolsetDef]
    @State private var options: [AppleToolsetDef] = []
    @State private var failure: String?

    var body: some View {
        DisclosureGroup {
            ForEach(options) { item in
                Toggle(toolsetTitle(item), isOn: Binding(get: { selection.contains(item.id) }, set: { enabled in
                    selection.removeAll { $0 == item.id }
                    if enabled { selection.append(item.id) }
                }))
            }
            ForEach(selection.filter { id in !options.contains { $0.id == id } }, id: \.self) { id in
                Button { selection.removeAll { $0 == id } } label: {
                    Label(String(localized: "tools.ui.unavailable") + " · " + id, systemImage: "minus.circle")
                }
            }
            if let failure { Text(failure).foregroundStyle(.red) }
            Text("tools.ui.strict").font(.caption).foregroundStyle(.secondary)
        } label: {
            Text(String(localized: "tools.ui.sets") + " · " + String(selection.count))
        }.task {
            do {
                let fetch = load
                options = try await Task.detached { try fetch().filter(\.enabled) }.value
            } catch { failure = error.localizedDescription }
        }
    }
}

private func toolsetTitle(_ item: AppleToolsetDef) -> String {
    item.localizedName + (item.readOnlyOnly ? " · " + String(localized: "tools.badge.read_only") : "")
}

// Keep the task and error presentation on the persistent trigger, not in
// the transient submenu, which disappears as soon as a choice is made.
struct AppleConversationAccessMenu<Modes: View, Trigger: View>: View {
    #if os(macOS)
    let toolsetRuntime: MacApplicationPort
    #endif
    let owner: String
    let showsToolsets: Bool
    let toolsetsEnabled: Bool
    let ensureOwner: () -> String?
    @ViewBuilder let modes: () -> Modes
    @ViewBuilder let trigger: (String?, Int) -> Trigger
    @State private var loadedOwner: String?
    @State private var options: [AppleToolsetDef] = []
    @State private var selection: [String] = []
    @State private var failure: String?
    @State private var refresh = false
    @State private var pending: Task<Void, Never>?
    private var busy: Bool { pending != nil }

    private var activeNames: [String] {
        guard showsToolsets else { return [] }
        guard loadedOwner == owner else { return failure == nil ? [] : [String(localized: "tools.ui.unavailable")] }
        if selection.isEmpty { return [String(localized: "tools.ui.default_set")] }
        return selection.map { id in
            options.first { $0.id == id }?.localizedName ?? String(localized: "tools.ui.unavailable")
        }
    }

    var body: some View {
        let names = activeNames
        let summary = names.joined(separator: " · ")
        Menu {
            modes()
            if showsToolsets {
                Divider()
                Menu {
                    Button { save([]) } label: {
                        Label("tools.ui.inherit", systemImage: selection.isEmpty ? "checkmark.circle.fill" : "circle")
                    }
                    Divider()
                    ForEach(options) { item in
                        let active = selection.contains(item.id)
                        Button {
                            save(active ? selection.filter { $0 != item.id } : selection + [item.id])
                        } label: {
                            Label(toolsetTitle(item), systemImage: active ? "checkmark.circle.fill" : "circle")
                        }
                    }
                    Text("tools.ui.strict")
                    Button("tools.action.refresh") { refresh.toggle() }
                } label: {
                    Label("tools.ui.sets", systemImage: "wrench.and.screwdriver")
                }
                .disabled(busy || !toolsetsEnabled || (loadedOwner != owner && failure == nil))
                .accessibilityIdentifier("chat.controls.toolsets")
            }
        } label: {
            trigger(names.first, max(0, names.count - 1))
        }
        .accessibilityValue(summary)
        .alert("tools.ui.unavailable", isPresented: Binding(get: { failure != nil }, set: { if !$0 { failure = nil } })) {
        } message: { Text(failure ?? "") }
        .task(id: owner + String(refresh) + String(showsToolsets) + String(toolsetsEnabled)) {
            // Reconcile changes made outside the picker once a turn finishes.
            guard showsToolsets, toolsetsEnabled || loadedOwner != owner else { return }
            // Reread after the initial draft becomes a real conversation.
            if let pending { await pending.value }
            guard !Task.isCancelled else { return }
            do {
                let id = owner
                let result = try await Task.detached {
                    #if os(macOS)
                    let runtime = toolsetRuntime
                    #else
                    let runtime = try IOSApplicationRuntime.requireShared()
                    #endif
                    let items = try runtime.listToolsets().filter(\.enabled)
                    let ids = id.isEmpty ? [] : try runtime.conversationRuntimeSnapshot(conversationID: id).control.activeToolsetIDs
                    return (items, ids)
                }.value
                guard !Task.isCancelled, !busy else { return }
                (options, selection) = result
                loadedOwner = id
            } catch { if !Task.isCancelled { failure = error.localizedDescription } }
        }
    }

    private func save(_ ids: [String]) {
        guard let id = owner.isEmpty ? ensureOwner() : owner else {
            failure = String(localized: "tools.ui.unavailable")
            return
        }
        pending = Task {
            defer { pending = nil }
            do {
                selection = try await Task.detached {
                    #if os(macOS)
                    let runtime = toolsetRuntime
                    #else
                    let runtime = try IOSApplicationRuntime.requireShared()
                    #endif
                    return try runtime.patchConversationControlState(conversationID: id, patch: .init(activeToolsetIDs: ids)).control.activeToolsetIDs
                }.value
            } catch { failure = error.localizedDescription }
        }
    }
}
