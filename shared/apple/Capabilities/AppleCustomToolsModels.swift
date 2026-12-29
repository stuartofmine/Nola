// SPDX-License-Identifier: AGPL-3.0-only
// Shared Swift models and Core command envelopes for Nola Custom Tools & Toolsets.

import Foundation
import SwiftUI

typealias AppleCustomToolJSONValue = AppleCoreJSONValue

private nonisolated let appleCustomToolPrettyEncoder: JSONEncoder = {
    let e = JSONEncoder(); e.outputFormatting = [.prettyPrinted, .sortedKeys]; return e
}()

nonisolated extension AppleCoreJSONValue {
    static var emptyObject: AppleCustomToolJSONValue { .object([:]) }
    static var defaultParametersSchema: AppleCustomToolJSONValue { .object(["type": .string("object"), "properties": .object([:]), "required": .array([])]) }

    static func parse(_ rawJSON: String) throws -> AppleCustomToolJSONValue {
        let trimmed = rawJSON.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, let data = trimmed.data(using: .utf8) else { return .emptyObject }
        return try AppleJSONCodec.decoder.decode(AppleCustomToolJSONValue.self, from: data)
    }

    func prettyPrinted() -> String {
        (try? appleCustomToolPrettyEncoder.encode(self)).flatMap { String(data: $0, encoding: .utf8) } ?? "{}"
    }
}

nonisolated enum AppleCustomToolDriverKind: String, CaseIterable, Identifiable, Codable, Equatable, Sendable {
    case http = "http", shell = "shell", quickJs = "quick_js", sqlite = "sqlite"
    init(from decoder: Decoder) throws { self = Self(rawValue: try decoder.singleValueContainer().decode(String.self)) ?? .http }
    var id: String { rawValue }
    var badgeLabel: String { switch self { case .http: return "HTTP"; case .shell: return "Shell"; case .quickJs: return "QuickJS"; case .sqlite: return "SQLite" } }
    var systemImage: String { switch self { case .http: return "network"; case .shell: return "terminal"; case .quickJs: return "curlybraces"; case .sqlite: return "cylinder.split.1x2" } }
}

nonisolated enum AppleCustomToolDriver: Codable, Equatable, Sendable {
    case http(method: String, urlTemplate: String, headers: [String: String], bodyTemplate: String?, authHeader: String?, authPrefix: String, timeoutSecs: UInt64)
    case shell(commandTemplate: String, timeoutSecs: UInt64, expectedDurationSecs: UInt64?)
    case quickJs(script: String, timeoutSecs: UInt64)
    case sqlite(dbPath: String, queryTemplate: String, paramOrder: [String], maxRows: Int)

    var kind: AppleCustomToolDriverKind { switch self { case .http: return .http; case .shell: return .shell; case .quickJs: return .quickJs; case .sqlite: return .sqlite } }

    var summaryLine: String {
        switch self {
        case .http(let m, let url, _, _, _, _, _): return "\(m.uppercased()) \(url)"
        case .shell(let cmd, _, _): return cmd
        case .quickJs(let script, _): return script.split(whereSeparator: \.isNewline).map { $0.trimmingCharacters(in: .whitespaces) }.first { !$0.isEmpty } ?? ""
        case .sqlite(let db, let q, _, _):
            let compact = q.split(whereSeparator: \.isNewline).map { $0.trimmingCharacters(in: .whitespaces) }.joined(separator: " ")
            return db.isEmpty ? compact : "\(db) · \(compact)"
        }
    }

    private enum CodingKeys: String, CodingKey {
        case kind, method, headers, script, urlTemplate = "url_template", bodyTemplate = "body_template", authHeader = "auth_header"
        case authPrefix = "auth_prefix", timeoutSecs = "timeout_secs", commandTemplate = "command_template"
        case expectedDurationSecs = "expected_duration_secs", dbPath = "db_path", queryTemplate = "query_template", paramOrder = "param_order", maxRows = "max_rows"
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        switch try c.decode(AppleCustomToolDriverKind.self, forKey: .kind) {
        case .http:
            self = .http(method: try c.decodeIfPresent(String.self, forKey: .method) ?? "GET", urlTemplate: try c.decodeIfPresent(String.self, forKey: .urlTemplate) ?? "",
                         headers: try c.decodeIfPresent([String: String].self, forKey: .headers) ?? [:], bodyTemplate: try c.decodeIfPresent(String.self, forKey: .bodyTemplate),
                         authHeader: try c.decodeIfPresent(String.self, forKey: .authHeader), authPrefix: try c.decodeIfPresent(String.self, forKey: .authPrefix) ?? "Bearer ",
                         timeoutSecs: try c.decodeIfPresent(UInt64.self, forKey: .timeoutSecs) ?? 30)
        case .shell:
            self = .shell(commandTemplate: try c.decodeIfPresent(String.self, forKey: .commandTemplate) ?? "", timeoutSecs: try c.decodeIfPresent(UInt64.self, forKey: .timeoutSecs) ?? 30,
                          expectedDurationSecs: try c.decodeIfPresent(UInt64.self, forKey: .expectedDurationSecs))
        case .quickJs:
            self = .quickJs(script: try c.decodeIfPresent(String.self, forKey: .script) ?? "", timeoutSecs: try c.decodeIfPresent(UInt64.self, forKey: .timeoutSecs) ?? 30)
        case .sqlite:
            self = .sqlite(dbPath: try c.decodeIfPresent(String.self, forKey: .dbPath) ?? "", queryTemplate: try c.decodeIfPresent(String.self, forKey: .queryTemplate) ?? "",
                           paramOrder: try c.decodeIfPresent([String].self, forKey: .paramOrder) ?? [], maxRows: try c.decodeIfPresent(Int.self, forKey: .maxRows) ?? 100)
        }
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self); try c.encode(kind, forKey: .kind)
        switch self {
        case .http(let m, let url, let h, let body, let authH, let authP, let t):
            try c.encode(m, forKey: .method); try c.encode(url, forKey: .urlTemplate); try c.encode(h, forKey: .headers)
            try c.encodeIfPresent(body, forKey: .bodyTemplate); try c.encodeIfPresent(authH, forKey: .authHeader); try c.encode(authP, forKey: .authPrefix); try c.encode(t, forKey: .timeoutSecs)
        case .shell(let cmd, let t, let exp):
            try c.encode(cmd, forKey: .commandTemplate); try c.encode(t, forKey: .timeoutSecs); try c.encodeIfPresent(exp, forKey: .expectedDurationSecs)
        case .quickJs(let script, let t): try c.encode(script, forKey: .script); try c.encode(t, forKey: .timeoutSecs)
        case .sqlite(let db, let q, let params, let rows):
            try c.encode(db, forKey: .dbPath); try c.encode(q, forKey: .queryTemplate); try c.encode(params, forKey: .paramOrder); try c.encode(rows, forKey: .maxRows)
        }
    }
}

nonisolated struct AppleCustomToolDef: Codable, Identifiable, Equatable, Sendable {
    var id, name, displayName, description: String; var parametersSchema: AppleCustomToolJSONValue; var driver: AppleCustomToolDriver
    var readOnly: Bool; var domain: String; var enabled, hasSecret: Bool; var tags: [String]; var createdAtMs, updatedAtMs: Int64

    enum CodingKeys: String, CodingKey {
        case id, name, description, driver, domain, enabled, tags, displayName = "display_name", parametersSchema = "parameters_schema"
        case readOnly = "read_only", hasSecret = "has_secret", createdAtMs = "created_at_ms", updatedAtMs = "updated_at_ms"
    }

    init(id: String = "", name: String, displayName: String = "", description: String = "", parametersSchema: AppleCustomToolJSONValue = .defaultParametersSchema,
         driver: AppleCustomToolDriver, readOnly: Bool = true, domain: String = "external", enabled: Bool = true, hasSecret: Bool = false,
         tags: [String] = [], createdAtMs: Int64 = 0, updatedAtMs: Int64 = 0) {
        self.id = id; self.name = name; self.displayName = displayName; self.description = description; self.parametersSchema = parametersSchema
        self.driver = driver; self.readOnly = readOnly; self.domain = domain; self.enabled = enabled; self.hasSecret = hasSecret
        self.tags = tags; self.createdAtMs = createdAtMs; self.updatedAtMs = updatedAtMs
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decodeIfPresent(String.self, forKey: .id) ?? ""; name = try c.decode(String.self, forKey: .name)
        displayName = try c.decodeIfPresent(String.self, forKey: .displayName) ?? ""; description = try c.decodeIfPresent(String.self, forKey: .description) ?? ""
        parametersSchema = try c.decodeIfPresent(AppleCustomToolJSONValue.self, forKey: .parametersSchema) ?? .defaultParametersSchema
        driver = try c.decode(AppleCustomToolDriver.self, forKey: .driver); readOnly = try c.decodeIfPresent(Bool.self, forKey: .readOnly) ?? true
        domain = try c.decodeIfPresent(String.self, forKey: .domain) ?? "external"; enabled = try c.decodeIfPresent(Bool.self, forKey: .enabled) ?? true
        hasSecret = try c.decodeIfPresent(Bool.self, forKey: .hasSecret) ?? false; tags = try c.decodeIfPresent([String].self, forKey: .tags) ?? []
        createdAtMs = try c.decodeIfPresent(Int64.self, forKey: .createdAtMs) ?? 0; updatedAtMs = try c.decodeIfPresent(Int64.self, forKey: .updatedAtMs) ?? 0
    }
}

nonisolated enum AppleToolsetActivationMode: String, CaseIterable, Identifiable, Codable, Equatable, Sendable {
    case alwaysActive = "always_active", onDemand = "on_demand"
    init(from decoder: Decoder) throws { self = Self(rawValue: try decoder.singleValueContainer().decode(String.self)) ?? .onDemand }
    var id: String { rawValue }
}

nonisolated struct AppleToolsetDef: Codable, Identifiable, Equatable, Sendable {
    var id, name, description, icon: String; var builtinPreset: Bool; var builtinTools, mcpServers, customToolIds, excludedTools: [String]
    var activationMode: AppleToolsetActivationMode; var readOnlyOnly, enabled: Bool; var createdAtMs, updatedAtMs: Int64

    private func localizedPresetField(_ suffix: String, fallback: String) -> String {
        guard builtinPreset else { return fallback }
        let key = "custom_tools.preset.\(id).\(suffix)"; let t = NSLocalizedString(key, comment: ""); return t != key ? t : fallback
    }
    var localizedName: String { localizedPresetField("name", fallback: name) }
    var localizedDescription: String { localizedPresetField("desc", fallback: description) }

    enum CodingKeys: String, CodingKey {
        case id, name, description, icon, enabled, builtinPreset = "builtin_preset", builtinTools = "builtin_tools", mcpServers = "mcp_servers"
        case customToolIds = "custom_tool_ids", excludedTools = "excluded_tools", activationMode = "activation_mode"
        case readOnlyOnly = "read_only_only", createdAtMs = "created_at_ms", updatedAtMs = "updated_at_ms"
    }

    init(id: String = "", name: String, description: String = "", icon: String = "wrench", builtinPreset: Bool = false, builtinTools: [String] = [],
         mcpServers: [String] = [], customToolIds: [String] = [], excludedTools: [String] = [], activationMode: AppleToolsetActivationMode = .onDemand,
         readOnlyOnly: Bool = false, enabled: Bool = true, createdAtMs: Int64 = 0, updatedAtMs: Int64 = 0) {
        self.id = id; self.name = name; self.description = description; self.icon = icon; self.builtinPreset = builtinPreset
        self.builtinTools = builtinTools; self.mcpServers = mcpServers; self.customToolIds = customToolIds; self.excludedTools = excludedTools
        self.activationMode = activationMode; self.readOnlyOnly = readOnlyOnly; self.enabled = enabled; self.createdAtMs = createdAtMs; self.updatedAtMs = updatedAtMs
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decodeIfPresent(String.self, forKey: .id) ?? ""; name = try c.decode(String.self, forKey: .name)
        description = try c.decodeIfPresent(String.self, forKey: .description) ?? ""; icon = try c.decodeIfPresent(String.self, forKey: .icon) ?? "wrench"
        builtinPreset = try c.decodeIfPresent(Bool.self, forKey: .builtinPreset) ?? false
        builtinTools = try c.decodeIfPresent([String].self, forKey: .builtinTools) ?? []; mcpServers = try c.decodeIfPresent([String].self, forKey: .mcpServers) ?? []
        customToolIds = try c.decodeIfPresent([String].self, forKey: .customToolIds) ?? []; excludedTools = try c.decodeIfPresent([String].self, forKey: .excludedTools) ?? []
        activationMode = try c.decodeIfPresent(AppleToolsetActivationMode.self, forKey: .activationMode) ?? .onDemand
        readOnlyOnly = try c.decodeIfPresent(Bool.self, forKey: .readOnlyOnly) ?? false; enabled = try c.decodeIfPresent(Bool.self, forKey: .enabled) ?? true
        createdAtMs = try c.decodeIfPresent(Int64.self, forKey: .createdAtMs) ?? 0; updatedAtMs = try c.decodeIfPresent(Int64.self, forKey: .updatedAtMs) ?? 0
    }
}

nonisolated struct AppleToolsetExportBundle: Codable, Equatable, Sendable {
    var schemaVersion: UInt32; var exportedAtMs: Int64; var toolset: AppleToolsetDef
    var customTools: [AppleCustomToolDef]; var requiresSecrets: [String]
    enum CodingKeys: String, CodingKey { case toolset, schemaVersion = "schema_version", exportedAtMs = "exported_at_ms", customTools = "custom_tools", requiresSecrets = "requires_secrets" }

    init(schemaVersion: UInt32 = 1, exportedAtMs: Int64 = 0, toolset: AppleToolsetDef, customTools: [AppleCustomToolDef] = [], requiresSecrets: [String] = []) {
        self.schemaVersion = schemaVersion; self.exportedAtMs = exportedAtMs; self.toolset = toolset; self.customTools = customTools; self.requiresSecrets = requiresSecrets
    }
    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        schemaVersion = try c.decodeIfPresent(UInt32.self, forKey: .schemaVersion) ?? 1; exportedAtMs = try c.decodeIfPresent(Int64.self, forKey: .exportedAtMs) ?? 0
        toolset = try c.decode(AppleToolsetDef.self, forKey: .toolset)
        customTools = try c.decodeIfPresent([AppleCustomToolDef].self, forKey: .customTools) ?? []
        requiresSecrets = try c.decodeIfPresent([String].self, forKey: .requiresSecrets) ?? []
    }
    func prettyPrintedJSON() throws -> String { String(decoding: try appleCustomToolPrettyEncoder.encode(self), as: UTF8.self) }
}

nonisolated struct AppleCustomToolsListResponse: Decodable, Sendable { let ok: Bool?; let tools: [AppleCustomToolDef] }
nonisolated struct AppleCustomToolSingleResponse: Decodable, Sendable { let ok: Bool?; let tool: AppleCustomToolDef }
nonisolated struct AppleCustomToolDeleteResponse: Decodable, Sendable { let ok: Bool?; let deleted: Bool; let id: String }
nonisolated struct AppleToolsetsListResponse: Decodable, Sendable { let ok: Bool?; let toolsets: [AppleToolsetDef]; let builtin_tools, mcp_servers: [String]? }
nonisolated struct AppleToolsetSingleResponse: Decodable, Sendable { let ok: Bool?; let toolset: AppleToolsetDef }
nonisolated struct AppleToolsetDeleteResponse: Decodable, Sendable { let ok: Bool?; let deleted: Bool; let id: String }
nonisolated struct AppleToolsetExportResponse: Decodable, Sendable { let ok: Bool?; let bundle: AppleToolsetExportBundle }
nonisolated struct AppleCustomToolTestResponse: Decodable, Equatable, Sendable {
    let ok: Bool; let isError: Bool?; let display: String; let output: AppleCustomToolJSONValue?
    var formattedOutput: String { if let p = output?.prettyPrinted(), !p.isEmpty { return p }; return display }
}

nonisolated enum AppleCustomToolsCommands {
    struct ListCustomTools: Encodable, Sendable { let type = "custom_tools_list" }
    struct CreateCustomTool: Encodable, Sendable { let type = "custom_tool_create"; let tool: AppleCustomToolDef; let secret: String? }
    struct UpdateCustomTool: Encodable, Sendable { let type = "custom_tool_update"; let id: String; let tool: AppleCustomToolDef; let secret: String? }
    struct DeleteCustomTool: Encodable, Sendable { let type = "custom_tool_delete"; let id: String }
    struct TestCustomTool: Encodable, Sendable { let type = "custom_tool_test"; let id: String; let arguments: AppleCustomToolJSONValue }
    struct ListToolsets: Encodable, Sendable { let type = "toolsets_list" }
    struct CreateToolset: Encodable, Sendable { let type = "toolset_create"; let toolset: AppleToolsetDef }
    struct UpdateToolset: Encodable, Sendable { let type = "toolset_update"; let id: String; let toolset: AppleToolsetDef }
    struct DeleteToolset: Encodable, Sendable { let type = "toolset_delete"; let id: String }
    struct ExportToolset: Encodable, Sendable { let type = "toolset_export"; let id: String }
    struct ImportToolset: Encodable, Sendable { let type = "toolset_import"; let bundle: AppleToolsetExportBundle }
}

nonisolated enum AppleCustomToolsHelpers {
    static func parseCSVList(_ raw: String) -> [String] {
        raw.split { $0 == "," || $0 == "\n" || $0 == ";" }.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
    }
}

struct AppleToolsetMembers: View {
    let directory: AppleToolsetsListResponse?; @Binding var builtins: Set<String>; @Binding var servers: Set<String>; @State private var search = ""
    var body: some View {
        DisclosureGroup { TextField("tools.ui.search", text: $search); choices(directory?.builtin_tools, $builtins, isBuiltin: true) } label: {
            Text(String(format: String(localized: "tools.count.builtin"), builtins.count))
        }
        .disclosureGroupStyle(AppleFullRowDisclosureStyle())
        if !servers.isEmpty || directory?.mcp_servers?.isEmpty == false {
            DisclosureGroup { choices(directory?.mcp_servers, $servers) } label: { Text(String(format: String(localized: "tools.count.mcp"), servers.count)) }
                .disclosureGroupStyle(AppleFullRowDisclosureStyle())
        }
    }
    private func choices(_ values: [String]?, _ selection: Binding<Set<String>>, isBuiltin: Bool = false) -> some View {
        let matches = Set(values ?? []).union(selection.wrappedValue).sorted().filter {
            !isBuiltin || search.isEmpty || $0.localizedCaseInsensitiveContains(search) || AppleToolDisplayName.localized($0)?.localizedCaseInsensitiveContains(search) == true
        }
        return ScrollView {
            LazyVStack(alignment: .leading) {
                ForEach(matches, id: \.self) { id in
                    Toggle(isBuiltin ? AppleToolDisplayName.localized(id) ?? id : id, isOn: Binding(
                        get: { selection.wrappedValue.contains(id) }, set: { if $0 { selection.wrappedValue.insert(id) } else { selection.wrappedValue.remove(id) } }
                    ))
                }
            }
        }.frame(height: min(210, CGFloat(matches.count) * 44))
    }
}

struct AppleExpertToolsets: View {
    @Binding var selection: [String]; let load: @Sendable () throws -> [AppleToolsetDef]
    @State private var options: [AppleToolsetDef] = []; @State private var failure: String?
    var body: some View {
        DisclosureGroup {
            ForEach(options) { item in
                Toggle(toolsetTitle(item), isOn: Binding(get: { selection.contains(item.id) }, set: { selection.removeAll { $0 == item.id }; if $0 { selection.append(item.id) } }))
            }
            ForEach(selection.filter { id in !options.contains { $0.id == id } }, id: \.self) { id in
                Button { selection.removeAll { $0 == id } } label: { Label(String(localized: "tools.ui.unavailable") + " · " + id, systemImage: "minus.circle") }
            }
            if let failure { Text(failure).foregroundStyle(Color("NolaDanger")) }
            Text("tools.ui.strict").font(.caption).foregroundStyle(.secondary)
        } label: { Text(String(localized: "tools.ui.sets") + " · " + String(selection.count)) }
        .disclosureGroupStyle(AppleFullRowDisclosureStyle())
        .task { do { let fetch = load; options = try await Task.detached { try fetch().filter(\.enabled) }.value } catch { failure = error.localizedDescription } }
    }
}

private func toolsetTitle(_ item: AppleToolsetDef) -> String { item.localizedName + (item.readOnlyOnly ? " · " + String(localized: "tools.badge.read_only") : "") }

struct AppleConversationAccessMenu<Modes: View, Trigger: View>: View {
    #if os(macOS)
    let toolsetRuntime: MacApplicationPort
    #endif
    let owner: String; let showsToolsets, toolsetsEnabled: Bool; let ensureOwner: () -> String?
    @ViewBuilder let modes: () -> Modes; @ViewBuilder let trigger: (String?, Int) -> Trigger
    @State private var loadedOwner: String?; @State private var options: [AppleToolsetDef] = []; @State private var selection: [String] = []
    @State private var failure: String?; @State private var refresh = false; @State private var pending: Task<Void, Never>?
    private var busy: Bool { pending != nil }

    private var activeNames: [String] {
        guard showsToolsets else { return [] }
        guard loadedOwner == owner else { return failure == nil ? [] : [String(localized: "tools.ui.unavailable")] }
        if selection.isEmpty { return [String(localized: "tools.ui.default_set")] }
        return selection.map { id in options.first { $0.id == id }?.localizedName ?? String(localized: "tools.ui.unavailable") }
    }

    var body: some View {
        let names = activeNames
        Menu {
            modes()
            if showsToolsets {
                Divider()
                Menu {
                    Button { save([]) } label: { Label("tools.ui.inherit", systemImage: selection.isEmpty ? "checkmark.circle.fill" : "circle") }
                    Divider()
                    ForEach(options) { item in
                        let active = selection.contains(item.id)
                        Button { save(active ? selection.filter { $0 != item.id } : selection + [item.id]) } label: {
                            Label(toolsetTitle(item), systemImage: active ? "checkmark.circle.fill" : "circle")
                        }
                    }
                    Text("tools.ui.strict"); Button("tools.action.refresh") { refresh.toggle() }
                } label: { Label("tools.ui.sets", systemImage: "wrench.and.screwdriver") }
                .disabled(busy || !toolsetsEnabled || (loadedOwner != owner && failure == nil)).accessibilityIdentifier("chat.controls.toolsets")
            }
        } label: { trigger(names.first, max(0, names.count - 1)) }
        .accessibilityValue(names.joined(separator: " · "))
        .alert("tools.ui.unavailable", isPresented: Binding(get: { failure != nil }, set: { if !$0 { failure = nil } })) {} message: { Text(failure ?? "") }
        .task(id: owner + String(refresh) + String(showsToolsets) + String(toolsetsEnabled)) {
            guard showsToolsets, toolsetsEnabled || loadedOwner != owner else { return }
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
                    return (items, id.isEmpty ? [] : try runtime.conversationRuntimeSnapshot(conversationID: id).control.activeToolsetIDs)
                }.value
                guard !Task.isCancelled, !busy else { return }
                (options, selection) = result; loadedOwner = id
            } catch { if !Task.isCancelled { failure = error.localizedDescription } }
        }
    }

    private func save(_ ids: [String]) {
        guard let id = owner.isEmpty ? ensureOwner() : owner else { failure = String(localized: "tools.ui.unavailable"); return }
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
