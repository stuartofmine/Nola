// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

@MainActor @Observable
private final class AppleToolSubmission {
    private(set) var isSaving = false
    var failure: String?

    func run(_ dismiss: DismissAction, save: @escaping @MainActor () async throws -> Void) {
        guard !isSaving else { return }
        isSaving = true; failure = nil
        Task {
            defer { isSaving = false }
            do { try await save(); dismiss() }
            catch {
                #if os(macOS)
                failure = String(localized: "error.storage.save_failed") + "\n" + error.localizedDescription
                #else
                failure = String(format: String(localized: "error.storage.save_failed"), error.localizedDescription)
                #endif
            }
        }
    }

    @ViewBuilder var status: some View {
        if isSaving { ProgressView().controlSize(.small) }
        else if let failure {
            ScrollView {
                Text(verbatim: failure).font(.caption).foregroundStyle(Color("NolaDanger")).textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }.frame(height: 48).padding(.horizontal)
        }
    }
}

private struct ToolEditor<Fields: View>: View {
    let title, action: String; let size: CGSize; let submission: AppleToolSubmission
    let canSubmit: Bool; let submit: () -> Void
    @ViewBuilder let fields: () -> Fields
    @Environment(\.dismiss) private var dismiss

    private var cancel: some View { Button(toolsText("tools.action.cancel", "Cancel")) { dismiss() } }
    private var confirm: some View { Button(action, action: submit).disabled(!canSubmit) }

    var body: some View {
        Group {
            #if os(macOS)
            VStack(spacing: 0) {
                HStack { Text(title).font(.headline); Spacer(); cancel.buttonStyle(MacActionButtonStyle()).keyboardShortcut(.cancelAction) }.padding(16)
                Divider()
                Form { fields() }.formStyle(.grouped).toggleStyle(.macSwitch)
                Divider()
                submission.status
                HStack { Spacer(); confirm.buttonStyle(.nolaProminent) }.padding(16)
            }.frame(width: size.width, height: size.height)
            #else
            NavigationStack {
                VStack(spacing: 0) {
                    Form { fields() }
                    submission.status.padding(.vertical, 6)
                }
                .background(Color(uiColor: .systemGroupedBackground))
                .navigationTitle(title).navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) { cancel }
                    ToolbarItem(placement: .confirmationAction) { confirm }
                }
            }
            #endif
        }.disabled(submission.isSaving).interactiveDismissDisabled(submission.isSaving)
    }
}

private extension View {
    @ViewBuilder func toolLiteralInput() -> some View {
        #if os(iOS)
        autocorrectionDisabled().textInputAutocapitalization(.never)
        #else
        self
        #endif
    }
}

struct AppleCreateToolsetSheet: View {
    let original: AppleToolsetDef?
    let directory: AppleToolsetsListResponse?
    let customTools: [AppleCustomToolDef]
    let onCreate: @MainActor (AppleToolsetDef) async throws -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var submission = AppleToolSubmission()
    @State private var name = ""
    @State private var description = ""
    @State private var activationMode: AppleToolsetActivationMode = .onDemand
    @State private var readOnlyOnly = false
    @State private var builtins = Set<String>()
    @State private var servers = Set<String>()
    @State private var excludedToolsCSV = ""
    @State private var selectedCustomToolIDs: Set<String> = []

    var body: some View {
        let editing = original?.id.isEmpty == false
        ToolEditor(
            title: editing ? String(localized: "tools.ui.edit") : toolsText("tools.sheet.new_toolset.title", "New Toolset"),
            action: editing ? toolsText("common.save", "Save") : toolsText("tools.action.create", "Create"),
            size: CGSize(width: 500, height: 520), submission: submission,
            canSubmit: !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, submit: submit
        ) {
            Section(toolsText("tools.section.general", "General")) {
                TextField(toolsText("tools.field.name", "Name"), text: $name)
                TextField(toolsText("tools.field.description", "Description"), text: $description)
                Picker(toolsText("tools.field.activation_mode", "Activation Mode"), selection: $activationMode) {
                    Text(toolsText("tools.activation.on_demand", "On Demand")).tag(AppleToolsetActivationMode.onDemand)
                    Text(toolsText("tools.activation.always_active", "Always Active")).tag(AppleToolsetActivationMode.alwaysActive)
                }
                Toggle(toolsText("tools.field.read_only_only", "Read-Only Tools Only"), isOn: $readOnlyOnly)
            }
            Section(toolsText("tools.section.toolsets", "Toolsets")) {
                AppleToolsetMembers(directory: directory, builtins: $builtins, servers: $servers)
                TextField(toolsText("tools.field.excluded_tools", "Excluded Tools (comma-separated)"), text: $excludedToolsCSV).toolLiteralInput()
            }
            if !customTools.isEmpty {
                Section(toolsText("tools.section.custom_tools", "Custom Tools")) {
                    ForEach(customTools) { tool in
                        Toggle(tool.displayName.isEmpty ? tool.name : tool.displayName, isOn: Binding(
                            get: { selectedCustomToolIDs.contains(tool.id) },
                            set: { if $0 { selectedCustomToolIDs.insert(tool.id) } else { selectedCustomToolIDs.remove(tool.id) } }
                        ))
                    }
                }
            }
        }.task {
            guard let original else { return }
            name = original.name; description = original.description; activationMode = original.activationMode
            readOnlyOnly = original.readOnlyOnly; builtins = Set(original.builtinTools); servers = Set(original.mcpServers)
            excludedToolsCSV = original.excludedTools.joined(separator: ", "); selectedCustomToolIDs = Set(original.customToolIds)
        }
    }

    private func submit() {
        let trimmedName = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedName.isEmpty else { return }
        var toolset = AppleToolsetDef(
            name: trimmedName, description: description.trimmingCharacters(in: .whitespacesAndNewlines),
            builtinTools: builtins.sorted(), mcpServers: servers.sorted(),
            customToolIds: Array(selectedCustomToolIDs).sorted(),
            excludedTools: AppleCustomToolsHelpers.parseCSVList(excludedToolsCSV),
            activationMode: activationMode, readOnlyOnly: readOnlyOnly
        )
        if let original {
            toolset.id = original.id; toolset.icon = original.icon
            toolset.enabled = original.enabled; toolset.createdAtMs = original.createdAtMs
        }
        submission.run(dismiss) { [toolset] in try await onCreate(toolset) }
    }
}

struct AppleImportToolsetSheet: View {
    let onImport: @MainActor (AppleToolsetExportBundle) async throws -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var submission = AppleToolSubmission()
    @State private var rawJSON = ""

    var body: some View {
        ToolEditor(
            title: toolsText("tools.sheet.import_toolset.title", "Import Toolset JSON"),
            action: toolsText("tools.action.import", "Import"),
            size: CGSize(width: 520, height: 420), submission: submission,
            canSubmit: !rawJSON.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, submit: submit
        ) {
            Section(toolsText("tools.sheet.import_toolset.hint", "Paste an exported Nola toolset JSON bundle below.")) {
                TextEditor(text: $rawJSON).font(.caption.monospaced()).toolLiteralInput().frame(minHeight: 220)
            }
        }
    }

    private func submit() {
        do {
            let bundle = try AppleJSONCodec.decoder.decode(AppleToolsetExportBundle.self, from: Data(rawJSON.utf8))
            submission.run(dismiss) { try await onImport(bundle) }
        } catch {
            submission.failure = toolsText("tools.error.invalid_json", "Invalid JSON input.") + "\n" + error.localizedDescription
        }
    }
}

struct AppleCreateCustomToolSheet: View {
    let original: AppleCustomToolDef?
    let onCreate: @MainActor (AppleCustomToolDef, String?) async throws -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var submission = AppleToolSubmission()
    @State private var name: String
    @State private var displayName: String
    @State private var description: String
    @State private var readOnly: Bool
    @State private var domain: String
    @State private var parametersSchemaJSON: String
    @State private var driverKind: AppleCustomToolDriverKind
    @State private var httpMethod: String
    @State private var httpURLTemplate: String
    @State private var httpBodyTemplate: String
    @State private var httpAuthHeader: String
    @State private var httpAuthPrefix: String
    @State private var vaultSecret = ""
    @State private var shellCommandTemplate: String
    @State private var quickJsScript: String
    @State private var sqliteDbPath: String
    @State private var sqliteQueryTemplate: String
    @State private var sqliteParamOrderCSV: String
    @State private var sqliteMaxRows: Int
    @State private var timeoutSecs: Int

    init(original: AppleCustomToolDef? = nil, onCreate: @MainActor @escaping (AppleCustomToolDef, String?) async throws -> Void) {
        self.original = original
        self.onCreate = onCreate
        _name = State(initialValue: original?.name ?? "")
        _displayName = State(initialValue: original?.displayName ?? "")
        _description = State(initialValue: original?.description ?? "")
        _readOnly = State(initialValue: original?.readOnly ?? true)
        _domain = State(initialValue: original?.domain ?? "external")
        let defaultSchema = "{\n  \"type\": \"object\",\n  \"properties\": {},\n  \"required\": []\n}"
        let encodedSchema: String = {
            guard let schema = original?.parametersSchema,
                  let data = try? JSONEncoder().encode(schema),
                  let obj = try? JSONSerialization.jsonObject(with: data),
                  let pretty = try? JSONSerialization.data(withJSONObject: obj, options: [.prettyPrinted, .sortedKeys]),
                  let str = String(data: pretty, encoding: .utf8) else { return defaultSchema }
            return str
        }()
        _parametersSchemaJSON = State(initialValue: encodedSchema)
        var dKind: AppleCustomToolDriverKind = .http
        var hMethod = "GET", hURL = "https://", hBody = "", hAuth = "", hPrefix = "Bearer "
        var sCmd = "", js = "return { ok: true, input: ARGS };"
        var sqPath = "", sqQuery = "SELECT 1", sqParams = "", sqMax = 100
        var tSecs = 30
        if let driver = original?.driver {
            switch driver {
            case .http(let method, let urlTemplate, _, let bodyTemplate, let authHeader, let authPrefix, let timeout):
                dKind = .http; hMethod = method; hURL = urlTemplate; hBody = bodyTemplate ?? ""
                hAuth = authHeader ?? ""; hPrefix = authPrefix; tSecs = Int(timeout)
            case .shell(let commandTemplate, let timeout, _):
                dKind = .shell; sCmd = commandTemplate; tSecs = Int(timeout)
            case .quickJs(let script, let timeout):
                dKind = .quickJs; js = script; tSecs = Int(timeout)
            case .sqlite(let dbPath, let queryTemplate, let paramOrder, let maxRows):
                dKind = .sqlite; sqPath = dbPath; sqQuery = queryTemplate
                sqParams = paramOrder.joined(separator: ", "); sqMax = maxRows
            }
        }
        _driverKind = State(initialValue: dKind)
        _httpMethod = State(initialValue: hMethod)
        _httpURLTemplate = State(initialValue: hURL)
        _httpBodyTemplate = State(initialValue: hBody)
        _httpAuthHeader = State(initialValue: hAuth)
        _httpAuthPrefix = State(initialValue: hPrefix)
        _shellCommandTemplate = State(initialValue: sCmd)
        _quickJsScript = State(initialValue: js)
        _sqliteDbPath = State(initialValue: sqPath)
        _sqliteQueryTemplate = State(initialValue: sqQuery)
        _sqliteParamOrderCSV = State(initialValue: sqParams)
        _sqliteMaxRows = State(initialValue: sqMax)
        _timeoutSecs = State(initialValue: tSecs)
    }

    private let httpMethods = ["GET", "POST", "PUT", "PATCH", "DELETE"]
    private let domains = ["external", "network", "process", "data", "filesystem", "system"]

    var body: some View {
        ToolEditor(
            title: original == nil ? toolsText("tools.sheet.new_tool.title", "New Custom Tool") : toolsText("tools.sheet.edit_tool.title", "Edit Custom Tool"),
            action: original == nil ? toolsText("tools.action.create", "Create") : toolsText("tools.action.save", "Save"),
            size: CGSize(width: 560, height: 640), submission: submission,
            canSubmit: !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, submit: submit
        ) {
            Section(toolsText("tools.section.general", "General")) {
                TextField(toolsText("tools.field.identifier", "Identifier (e.g. fetch_weather)"), text: $name).toolLiteralInput()
                TextField(toolsText("tools.field.display_name", "Display Name"), text: $displayName)
                TextField(toolsText("tools.field.description", "Description"), text: $description)
                Picker(toolsText("tools.field.domain", "Domain"), selection: $domain) { ForEach(domains, id: \.self) { Text($0).tag($0) } }
                Toggle(toolsText("tools.badge.read_only", "Read-Only"), isOn: $readOnly)
            }
            Section(toolsText("tools.section.driver", "Execution Driver")) {
                Picker(toolsText("tools.field.driver", "Driver"), selection: $driverKind) {
                    ForEach(AppleCustomToolDriverKind.allCases) { Text($0.badgeLabel).tag($0) }
                }.pickerStyle(.segmented)
                switch driverKind {
                case .http:
                    Picker(toolsText("tools.field.http_method", "HTTP Method"), selection: $httpMethod) { ForEach(httpMethods, id: \.self) { Text($0).tag($0) } }
                    TextField(toolsText("tools.field.url_template", "URL Template"), text: $httpURLTemplate).toolLiteralInput()
                    TextField(toolsText("tools.field.body_template", "Body Template (optional)"), text: $httpBodyTemplate).toolLiteralInput()
                    TextField(toolsText("tools.field.auth_header", "Auth Header (optional)"), text: $httpAuthHeader).toolLiteralInput()
                    TextField(toolsText("tools.field.auth_prefix", "Auth Prefix"), text: $httpAuthPrefix).toolLiteralInput()
                    SecureField(toolsText("tools.field.vault_secret", "Vault Secret (optional)"), text: $vaultSecret)
                    timeoutStepper(max: 300)
                case .shell:
                    TextField(toolsText("tools.field.command_template", "Command Template"), text: $shellCommandTemplate).toolLiteralInput()
                    timeoutStepper(max: 300)
                case .quickJs:
                    #if os(macOS)
                    Text(toolsText("tools.field.js_script", "JavaScript Script")).font(.caption).foregroundStyle(.secondary)
                    #endif
                    TextEditor(text: $quickJsScript).toolLiteralInput().font(.caption.monospaced()).frame(minHeight: 100)
                    timeoutStepper(max: 120)
                case .sqlite:
                    TextField(toolsText("tools.field.db_path", "SQLite Database Path"), text: $sqliteDbPath).toolLiteralInput()
                    TextField(toolsText("tools.field.query_template", "Read-Only SQL Query"), text: $sqliteQueryTemplate).toolLiteralInput()
                    TextField(toolsText("tools.field.param_order", "Parameter Order (comma-separated)"), text: $sqliteParamOrderCSV).toolLiteralInput()
                    Stepper(value: $sqliteMaxRows, in: 1...1000, step: 10) {
                        Text(String(format: toolsText("tools.field.max_rows", "Max Rows: %d"), sqliteMaxRows))
                    }
                }
            }
            Section(toolsText("tools.field.parameters_schema", "Parameters JSON Schema")) {
                TextEditor(text: $parametersSchemaJSON).toolLiteralInput().font(.caption.monospaced()).frame(minHeight: 90)
            }
        }.onChange(of: driverKind) { _, kind in if kind == .quickJs { timeoutSecs = min(timeoutSecs, 120) } }
    }

    private func timeoutStepper(max: Int) -> some View {
        Stepper(value: $timeoutSecs, in: 1...max) { Text(String(format: toolsText("tools.field.timeout_secs", "Timeout: %d s"), timeoutSecs)) }
    }

    private func submit() {
        let trimmedName = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedName.isEmpty else { return }
        let schema: AppleCustomToolJSONValue
        do { schema = try AppleCustomToolJSONValue.parse(parametersSchemaJSON) }
        catch { submission.failure = toolsText("tools.error.invalid_json", "Invalid JSON input."); return }
        let driver: AppleCustomToolDriver
        switch driverKind {
        case .http:
            let body = httpBodyTemplate.trimmingCharacters(in: .whitespacesAndNewlines)
            let auth = httpAuthHeader.trimmingCharacters(in: .whitespacesAndNewlines)
            let existingHeaders: [String: String] = {
                if case .http(_, _, let hdrs, _, _, _, _)? = original?.driver { return hdrs }
                return [:]
            }()
            driver = .http(method: httpMethod, urlTemplate: httpURLTemplate.trimmingCharacters(in: .whitespacesAndNewlines),
                           headers: existingHeaders, bodyTemplate: body.isEmpty ? nil : body, authHeader: auth.isEmpty ? nil : auth,
                           authPrefix: httpAuthPrefix, timeoutSecs: UInt64(timeoutSecs))
        case .shell:
            let existingExpected: UInt64? = {
                if case .shell(_, _, let expected)? = original?.driver { return expected }
                return nil
            }()
            driver = .shell(commandTemplate: shellCommandTemplate.trimmingCharacters(in: .whitespacesAndNewlines),
                            timeoutSecs: UInt64(timeoutSecs), expectedDurationSecs: existingExpected)
        case .quickJs:
            driver = .quickJs(script: quickJsScript, timeoutSecs: UInt64(timeoutSecs))
        case .sqlite:
            driver = .sqlite(dbPath: sqliteDbPath.trimmingCharacters(in: .whitespacesAndNewlines),
                             queryTemplate: sqliteQueryTemplate.trimmingCharacters(in: .whitespacesAndNewlines),
                             paramOrder: AppleCustomToolsHelpers.parseCSVList(sqliteParamOrderCSV), maxRows: sqliteMaxRows)
        }
        let tool = AppleCustomToolDef(
            id: original?.id ?? "",
            name: trimmedName, displayName: displayName.trimmingCharacters(in: .whitespacesAndNewlines),
            description: description.trimmingCharacters(in: .whitespacesAndNewlines),
            parametersSchema: schema, driver: driver, readOnly: readOnly, domain: domain,
            enabled: original?.enabled ?? true
        )
        let secret = driverKind == .http ? vaultSecret.trimmingCharacters(in: .whitespacesAndNewlines) : ""
        submission.run(dismiss) { try await onCreate(tool, secret.isEmpty ? nil : secret) }
    }
}

// MARK: - Dry-Run Test Sheet

struct AppleTestCustomToolSheet: View {
    let tool: AppleCustomToolDef
    @Environment(\.dismiss) private var dismiss
    @State private var argumentsJSON = "{}"
    @State private var isRunning = false
    @State private var result: AppleCustomToolTestResponse?
    @State private var errorMessage: String?

    var body: some View {
        let titleText = tool.displayName.isEmpty ? tool.name : tool.displayName
        #if os(macOS)
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Text(toolsText("tools.sheet.test.title", "Dry-Run Test")).font(.headline)
                    Text("\(titleText) (\(tool.name))").font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
                Button(toolsText("tools.action.close", "Close")) { dismiss() }.buttonStyle(MacActionButtonStyle()).keyboardShortcut(.cancelAction)
            }
            Text(toolsText("tools.field.test_arguments", "Arguments (JSON Object)")).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
            TextEditor(text: $argumentsJSON).font(.system(size: 12, design: .monospaced)).frame(height: 110)
                .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).stroke(MacDesignColor.borderSubtle, lineWidth: 1))
            HStack {
                Button { Task { await runTest() } } label: {
                    if isRunning { ProgressView().controlSize(.small) }
                    else { Label(toolsText("tools.action.run_test", "Run Test"), systemImage: "play.fill") }
                }.buttonStyle(.nolaProminent).disabled(isRunning)
                Spacer()
            }
            if let errorMessage { Text(errorMessage).font(.callout).foregroundStyle(Color("NolaDanger")).textSelection(.enabled) }
            if let result {
                HStack(spacing: 8) {
                    Image(systemName: result.ok ? "checkmark.circle.fill" : "xmark.octagon.fill").foregroundStyle(result.ok ? Color("NolaSuccess") : Color("NolaDanger"))
                    Text(result.ok ? toolsText("tools.test.passed", "Succeeded") : toolsText("tools.test.failed", "Failed")).font(.subheadline.weight(.semibold))
                    if !result.display.isEmpty { Text("· \(result.display)").font(.caption).foregroundStyle(.secondary).lineLimit(1) }
                }
                ScrollView {
                    Text(result.formattedOutput).font(.system(size: 12, design: .monospaced))
                        .frame(maxWidth: .infinity, alignment: .leading).textSelection(.enabled).padding(10)
                }.frame(minHeight: 160)
                    .background(NolaSurfaceBackground(fill: MacDesignColor.subtleFill, border: MacDesignColor.borderSubtle, cornerRadius: 8))
            }
            Spacer(minLength: 0)
        }.padding(18).frame(width: 540, height: 500)
        #else
        NavigationStack {
            Form {
                Section(toolsText("tools.field.test_arguments", "Arguments (JSON Object)")) {
                    TextEditor(text: $argumentsJSON).font(.caption.monospaced()).frame(minHeight: 110)
                }
                Section {
                    Button { Task { await runTest() } } label: {
                        if isRunning { ProgressView() } else { Label(toolsText("tools.action.run_test", "Run Test"), systemImage: "play.fill") }
                    }.disabled(isRunning)
                }
                if let errorMessage { Section { Text(errorMessage).font(.footnote).foregroundStyle(Color("NolaDanger")) } }
                if let result {
                    Section(result.ok ? toolsText("tools.test.passed", "Succeeded") : toolsText("tools.test.failed", "Failed")) {
                        if !result.display.isEmpty { Text(result.display).font(.footnote).foregroundStyle(.secondary) }
                        Text(result.formattedOutput).font(.caption.monospaced()).textSelection(.enabled)
                    }
                }
            }
            .navigationTitle(titleText).navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button(toolsText("tools.action.close", "Close")) { dismiss() } } }
        }
        #endif
    }

    @MainActor private func runTest() async {
        guard !isRunning else { return }
        result = nil; isRunning = true; errorMessage = nil; defer { isRunning = false }
        let parsed: AppleCustomToolJSONValue
        do { parsed = try AppleCustomToolJSONValue.parse(argumentsJSON) }
        catch { errorMessage = toolsText("tools.error.invalid_json", "Invalid JSON input."); return }
        let toolID = tool.id
        do {
            result = try await Task.detached(priority: .userInitiated) {
                try AppleToolRuntime.toolRuntime().testCustomTool(id: toolID, arguments: parsed)
            }.value
        } catch { errorMessage = error.localizedDescription }
    }
}
