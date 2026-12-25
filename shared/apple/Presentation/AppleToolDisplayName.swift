// SPDX-License-Identifier: Apache-2.0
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
                            .font(.caption.weight(.medium)).foregroundStyle(.secondary)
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
                                    DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) { copied = false }
                                } label: {
                                    Image(systemName: copied ? "checkmark" : "doc.on.doc")
                                        .font(.system(size: 11, weight: .semibold))
                                        .foregroundStyle(copied ? Color.green : Color.secondary)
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
                .font(.caption.weight(selected ? .semibold : .regular))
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
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}
