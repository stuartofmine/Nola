// SPDX-License-Identifier: AGPL-3.0-only
import Foundation
import SwiftUI

nonisolated enum AppleToolDisplayName {
    private struct Catalog: Decodable {
        let aliases: [String: String]
        let labels: [String: [String: String]]
    }

    private static let catalog: Catalog? = {
        guard let url = Bundle.main.url(forResource: "tool-names", withExtension: "json"),
              let data = try? Data(contentsOf: url) else { return nil }
        return try? JSONDecoder().decode(Catalog.self, from: data)
    }()

    static func isCommand(_ capabilityID: String, executionStage: String? = nil) -> Bool {
        // Core can refine a shell call to Git, tests, a build or a device
        // inspection. A refined stage never relaxes the command preview rules.
        switch executionStage {
        case "command", "testing", "building", "inspecting_device": return true
        default: break
        }
        switch CorePresentationPolicy.toolStage(capabilityID) {
        case "command", "testing", "building", "inspectingDevice", "inspecting_device": return true
        default: return false
        }
    }

    struct CommandDetails: Sendable {
        let text: String
        let note: String?
        let options: String?
    }

    /// Split only after disclosure. A shell command, a model's explanation
    /// and extra execution options have different copy and display semantics.
    static func commandDetails(_ input: AppleCoreJSONValue) -> CommandDetails? {
        guard var fields = input.journalObject else { return nil }
        if fields.count == 2, fields["protocol_version"]?.journalInt64 == 1,
           let wrapped = fields["value"]?.journalObject {
            fields = wrapped
        }
        // Ambiguous invocations must remain visible in their entirety.
        guard (fields["command"] == nil) != (fields["cmd"] == nil),
              let command = fields.removeValue(forKey: fields["command"] == nil ? "cmd" : "command")?.journalString,
              !command.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        var note: String?
        if let description = fields["description"]?.journalString, description.utf8.count <= 1024 {
            note = description
            fields.removeValue(forKey: "description")
        }
        var options: String?
        if !fields.isEmpty {
            let encoder = JSONEncoder()
            encoder.outputFormatting = [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]
            guard let data = try? encoder.encode(fields) else { return nil }
            options = String(decoding: data, as: UTF8.self)
        }
        return CommandDetails(text: command, note: note, options: options)
    }

    /// Parse only the payload the host supplied for review. Never supplement it
    /// from the tool record, which can have different disclosure rules.
    static func reviewedCommand(_ raw: String, tool: String) -> CommandDetails? {
        guard raw.utf8.count <= 32_768, isCommand(tool) else { return nil }
        let prefix = tool + " "
        let json = raw.hasPrefix(prefix) ? raw.dropFirst(prefix.count) : raw[...]
        guard let input = try? AppleJSONCodec.decoder.decode(AppleCoreJSONValue.self, from: Data(json.utf8)) else { return nil }
        return commandDetails(input)
    }

    static func commandText(_ raw: String, tool: String) -> String? {
        guard let details = reviewedCommand(raw, tool: tool), details.note == nil, details.options == nil else { return nil }
        return details.text
    }

    /// Collapsed rows can be visible to others. Use only known executable
    /// names, never paths, arguments, descriptions, results or arbitrary text.
    static func commandPreview(capabilityID: String, arguments: String?, executionStage: String? = nil) -> String? {
        guard let arguments, arguments.utf8.count <= 16_384, isCommand(capabilityID, executionStage: executionStage),
              let input = try? AppleJSONCodec.decoder.decode(AppleCoreJSONValue.self, from: Data(arguments.utf8))
        else { return nil }
        return commandPreview(capabilityID: capabilityID, input: input, executionStage: executionStage)
    }

    static func commandPreview(capabilityID: String, input: AppleCoreJSONValue, executionStage: String? = nil) -> String? {
        guard isCommand(capabilityID, executionStage: executionStage), var fields = input.journalObject,
              fields["sensitive"]?.journalBool != true else { return nil }
        if let version = fields["protocol_version"] {
            guard version.journalInt64 == 1, let value = fields["value"]?.journalObject else { return nil }
            fields = value
        }
        guard fields["sensitive"]?.journalBool != true, let command = (fields["command"] ?? fields["cmd"])?.journalString,
              command.utf8.count <= 8_192 else { return nil }
        let words = command.split(maxSplits: 1, whereSeparator: \.isWhitespace)
        guard let executable = words.first?.split(whereSeparator: { $0 == "/" || $0 == "\\" }).last,
              executable.utf8.allSatisfy({ $0 < 128 }) else { return nil }
        var program = executable.lowercased()
        if program.hasSuffix(".exe") { program.removeLast(4) }
        guard CorePresentationPolicy.commandPreviewPrograms.contains(program) else { return nil }
        return words.count > 1 ? program + " …" : program
    }

    static func localized(_ id: String, title: String? = nil, language: String? = nil) -> String? {
        let key = id.trimmingCharacters(in: .whitespacesAndNewlines).lowercased().replacingOccurrences(of: "-", with: "_")
        guard let catalog else { return nil }
        let canonical = catalog.aliases[key] ?? key
        guard let labels = catalog.labels[canonical] else { return nil }
        if let title = title?.trimmingCharacters(in: .whitespacesAndNewlines), !title.isEmpty, title != "Tool" {
            let titleKey = title.lowercased().replacingOccurrences(of: "-", with: "_").replacingOccurrences(of: " ", with: "_")
            guard (catalog.aliases[titleKey] ?? titleKey) == canonical || labels.values.contains(title) else { return nil }
        }
        let preferred = language ?? Bundle.main.preferredLocalizations.first ?? "en"
        if let label = labels[preferred] { return label }
        // A regional locale or Base may not be a key in the shared tool catalog.
        let supported = ["en"] + labels.keys.filter { $0 != "en" }.sorted()
        let match = Bundle.preferredLocalizations(from: supported, forPreferences: language.map { [$0] } ?? Locale.preferredLanguages)
        return labels[match.first ?? "en"]
    }

    /// Localizes structured English action prefixes produced by Rust Core's
    /// `format_tool_activity_title` (e.g. "Read foo.swift", "Open NeteaseMusic.app")
    /// into the active UI locale while preserving the concrete target.
    static func localizedActionTitle(_ rawTitle: String, capabilityID: String) -> String {
        if let exactCatalog = localized(capabilityID, title: rawTitle) {
            return exactCatalog
        }
        let trimmed = rawTitle.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return trimmed }

        let exactMap: [(String, String)] = [
            ("Capture screen", "tool.action.capture_screen"),
            ("Scroll screen", "tool.action.scroll_screen"),
            ("List workspace", "tool.action.list_workspace"),
            ("Wait background jobs", "tool.action.wait_jobs"),
            ("Wait background job", "tool.action.wait_jobs"),
            ("Check background job", "tool.action.check_job"),
            ("Stop background job", "tool.action.stop_job"),
            ("Send input to job", "tool.action.send_input"),
        ]
        for (en, key) in exactMap where trimmed == en {
            let val = NSLocalizedString(key, comment: "")
            return val != key ? val : trimmed
        }

        let prefixMap: [(String, String)] = [
            ("Find tools: ", "tool.action.find_tools"),
            ("Read ", "tool.action.read"),
            ("Write ", "tool.action.write"),
            ("Edit ", "tool.action.edit"),
            ("Delete ", "tool.action.delete"),
            ("Run ", "tool.action.run"),
            ("Open ", "tool.action.open"),
            ("Click ", "tool.action.click"),
            ("Find ", "tool.action.find"),
            ("Type ", "tool.action.type"),
            ("Press ", "tool.action.press"),
            ("Search ", "tool.action.search"),
            ("Fetch ", "tool.action.fetch"),
            ("Grep ", "tool.action.search"),
            ("Glob ", "tool.action.find"),
            ("List ", "tool.action.list"),
        ]
        for (prefix, key) in prefixMap where trimmed.hasPrefix(prefix) {
            let rest = String(trimmed.dropFirst(prefix.count))
            let verb = NSLocalizedString(key, comment: "")
            guard verb != key else { return trimmed }
            let sep = prefix.hasSuffix(": ") ? ": " : " "
            return "\(verb)\(sep)\(rest)"
        }
        return trimmed
    }
}

/// A call owns its visible payload. Keep large inputs out of the result's reading path.
struct AppleToolPayload<Output: View, Input: View>: View {
    let outputTitle: String
    let inputTitle: String
    let hasOutput: Bool
    let hasInput: Bool
    var outputCopyText: String? = nil
    var inputCopyText: String? = nil
    var onExpandOutput: (() -> Void)? = nil
    var onExpandInput: (() -> Void)? = nil
    var outputExpandIdentifier: String? = nil
    var inputExpandIdentifier: String? = nil
    @ViewBuilder var output: () -> Output
    @ViewBuilder var input: () -> Input
    @State private var selectedInput = false
    @State private var copied = false
    @Environment(\.colorScheme) private var scheme

    private var showingInput: Bool { hasInput && (selectedInput || !hasOutput) }
    private var activeCopyText: String? {
        let candidate = showingInput ? inputCopyText : outputCopyText
        guard let candidate, !candidate.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        return candidate
    }
    private var activeExpandAction: (() -> Void)? { showingInput ? onExpandInput : onExpandOutput }
    private var activeExpandIdentifier: String? { showingInput ? inputExpandIdentifier : outputExpandIdentifier }

    var body: some View {
        if hasInput || hasOutput {
            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: 12) {
                    if hasInput && hasOutput {
                        HStack(spacing: 18) {
                            selector(outputTitle, input: false)
                            selector(inputTitle, input: true)
                        }
                    } else {
                        Text(verbatim: hasOutput ? outputTitle : inputTitle)
                            .font(.subheadline.weight(.medium)).foregroundStyle(.primary)
                            .padding(.vertical, 8)
                    }
                    Spacer(minLength: 8)
                    if activeCopyText != nil || activeExpandAction != nil {
                        HStack(spacing: 4) {
                            if let text = activeCopyText {
                                let copyLabel = copied
                                    ? NSLocalizedString("common.copied", value: "Copied", comment: "Copied")
                                    : NSLocalizedString("common.copy", value: "Copy", comment: "Copy")
                                Button {
                                    copyToClipboard(text)
                                    copied = true
                                } label: {
                                    Image(systemName: copied ? "checkmark" : "doc.on.doc")
                                        .font(.system(size: 11, weight: .semibold))
                                        .foregroundStyle(copied ? Color("NolaSuccess") : Color.secondary)
                                        #if os(iOS)
                                        .frame(width: 36, height: 36)
                                        #else
                                        .frame(width: 24, height: 24)
                                        #endif
                                        .contentShape(Rectangle())
                                }
                                .buttonStyle(.plain)
                                .accessibilityLabel(copyLabel)
                                #if os(macOS)
                                .help(copyLabel)
                                #endif
                            }
                            if let expand = activeExpandAction {
                                let expandLabel = NSLocalizedString("chat.tool_reader.open", value: "Expand", comment: "Open text reader")
                                Button(action: expand) {
                                    Image(systemName: "arrow.up.left.and.arrow.down.right")
                                        .font(.system(size: 11, weight: .semibold))
                                        .foregroundStyle(.secondary)
                                        #if os(iOS)
                                        .frame(width: 36, height: 36)
                                        #else
                                        .frame(width: 24, height: 24)
                                        #endif
                                        .contentShape(Rectangle())
                                }
                                .buttonStyle(.plain)
                                .accessibilityLabel(expandLabel)
                                .accessibilityIdentifier(activeExpandIdentifier ?? "")
                                #if os(macOS)
                                .help(expandLabel)
                                #endif
                            }
                        }
                    }
                }
                Divider()
                VStack(alignment: .leading, spacing: 8) {
                    if showingInput { input() } else { output() }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.vertical, 8)
            }
            .padding(.horizontal, 12)
            .background(Color.primary.opacity(scheme == .dark ? 0.065 : 0.035),
                        in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            // Only a mounted, open payload has a reader. Keep the input they
            // saw while the command was running when its result arrives.
            .onChange(of: hasOutput, initial: true) { _, available in
                if !available && hasInput { selectedInput = true }
            }
            .onChange(of: showingInput) { _, _ in copied = false }
            .task(id: copied) {
                guard copied else { return }
                do { try await Task.sleep(for: .milliseconds(1500)) }
                catch { return }
                copied = false
            }
        }
    }

    private func copyToClipboard(_ text: String) {
        #if os(macOS)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
        #elseif os(iOS)
        UIPasteboard.general.string = text
        #endif
    }

    private func selector(_ title: String, input: Bool) -> some View {
        let selected = selectedInput == input
        let ink = scheme == .dark ? Color.white : Color.black
        return Button { selectedInput = input } label: {
            Text(verbatim: title)
                .font(.subheadline.weight(selected ? .semibold : .regular))
                .foregroundStyle(ink.opacity(selected ? 0.94 : 0.62))
                #if os(iOS)
                .frame(minHeight: 44)
                #else
                .frame(minHeight: 30)
                #endif
                .contentShape(Rectangle())
                .overlay(alignment: .bottom) {
                    if selected { Capsule().fill(ink.opacity(0.82)).frame(height: 2) }
                }
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier(input ? "chat.tool.payload.input" : "chat.tool.payload.output")
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}
