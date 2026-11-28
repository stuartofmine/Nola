// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Presents and resolves one explicit macOS host-tool permission request.

import SwiftUI

struct MacHostPermissionCard: View {
    let request: MacRemotePermissionRequest
    let allowOnce: () -> Void
    let allowConversation: () -> Void
    let deny: () -> Void
    let isResolving: Bool
    let provideInstruction: @MainActor (String) async throws -> Void
    var availableHeight: CGFloat? = nil
    @State private var actionHeight: CGFloat = 72
    @State private var showsDetails = false
    @State private var showsInstruction = false
    @State private var instructionComposer = MacPermissionInstructionComposer()
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var requestedFolder: URL? {
        MacWorkspacePermissionPromptPolicy.requestedFolderURL(
            toolName: request.toolName, arguments: request.arguments, isAuthorized: { _ in false }
        )
    }


    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if let availableHeight {
                ScrollView {
                    requestContent
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .frame(maxHeight: max(32, availableHeight - actionHeight - 44))
                .scrollBounceBehavior(.basedOnSize)
                .accessibilityIdentifier("chat.permission.details-scroll")
            } else {
                requestContent
            }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) { permissionActions }
                LazyVGrid(columns: [GridItem(.flexible()), GridItem(.flexible())], spacing: 8) { permissionActions }
            }
            .frame(maxWidth: .infinity, alignment: .trailing)
            .controlSize(.large)
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { actionHeight = $0 }
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("chat.permission.actions")
            .disabled(isResolving || instructionComposer.isSending)
        }
        .padding(MacDesignTokens.Spacing.lg)
        .background(MacDesignColor.panel, in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.panel, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: MacDesignTokens.Radius.panel, style: .continuous)
                .stroke(MacDesignColor.controlOutline, lineWidth: 1)
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(
            String(
                format: String(localized: "Permission required for %@"),
                displayName
            )
        )
    }

    private var displayName: String {
        MacToolPresentationPolicy.displayTitle(for: request.toolName, arguments: request.arguments,
            mcpDescriptorData: request.mcpDescriptorData)
    }

    private var attributionLabel: String? {
        if let subagent = request.subagentName?.trimmingCharacters(in: .whitespacesAndNewlines), !subagent.isEmpty {
            return subagent
        }
        if let taskID = request.taskID?.trimmingCharacters(in: .whitespacesAndNewlines), !taskID.isEmpty {
            return String(format: String(localized: "Task %@", table: "Chat"), String(taskID.prefix(12)))
        }
        return nil
    }

    private var requestContent: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .center, spacing: 10) {
                Image(systemName: "hand.raised.fill")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(.orange)
                    .frame(width: 26, height: 26)
                    .background(MacDesignColor.warning.opacity(0.12), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
                    .accessibilityHidden(true)
                HStack(spacing: 8) {
                    Text(displayName)
                    .font(.system(size: 14, weight: .semibold))
                    .lineLimit(2)

                    Text(request.hostID == "local"
                         ? String(localized: "This Mac") : String(localized: "Nola Server"))
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(.secondary)
                        .padding(.horizontal, 7)
                        .padding(.vertical, 2)
                        .background(MacDesignColor.subtleFill, in: Capsule())

                    if let attributionLabel {
                        Label(attributionLabel, systemImage: "arrow.triangle.branch")
                            .font(.system(size: 11, weight: .medium))
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(MacDesignColor.subtleFill, in: Capsule())
                            .accessibilityIdentifier("chat.permission.attribution")
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 8)
                if !request.arguments.isEmpty {
                    Button {
                        withAnimation(reduceMotion ? nil : MacDesignTokens.Motion.disclosureAnimation) {
                            showsDetails.toggle()
                        }
                    } label: {
                        Label(
                            String(localized: "Details"),
                            systemImage: showsDetails ? "chevron.up" : "chevron.down"
                        )
                        .font(.system(size: 12, weight: .medium))
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(MacActionButtonStyle())
                }
            }

            if let folder = requestedFolder {
                Label(folder.path, systemImage: "folder")
                    .font(.system(size: 12, design: .monospaced))
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("chat.permission.folder.path")
                Text(String(localized: "Authorize this exact folder. This does not approve file modifications."))
                    .font(.caption).foregroundStyle(.secondary)
            }
            if !request.reason.isEmpty {
                Text(request.reason).font(.system(size: 13)).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if !request.permissionInstructions.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    Text(String(localized: "Guidance recorded. Explicit approval is still required.", table: "Chat"))
                        .font(.caption).foregroundStyle(.secondary)
                    ForEach(Array(request.permissionInstructions.enumerated()), id: \.offset) { _, record in
                        Text(record.instruction).font(.caption).textSelection(.enabled)
                    }
                }
            }
            if showsDetails, !request.arguments.isEmpty {
                Text(MacPermissionArgumentPresentation.readable(request.arguments))
                    .font(.system(size: 12, design: .monospaced))
                    .foregroundStyle(.primary)
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(10)
                    .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .overlay {
                        RoundedRectangle(cornerRadius: 8, style: .continuous)
                            .strokeBorder(MacDesignColor.borderSubtle, lineWidth: 0.75)
                    }
                    .macDisclosureTransition(reduceMotion: reduceMotion)
            }

            DisclosureGroup(isExpanded: $showsInstruction) {
                VStack(alignment: .leading, spacing: 6) {
                    Text(String(localized: "Guidance does not approve this operation or change its arguments.", table: "Chat"))
                        .font(.caption).foregroundStyle(.secondary)
                    TextField(String(localized: "Add guidance", table: "Chat"), text: $instructionComposer.text, axis: .vertical)
                        .lineLimit(2...5)
                        .textFieldStyle(.roundedBorder)
                        .accessibilityIdentifier("chat.permission.guidance.input")
                        .disabled(instructionComposer.isSending || isResolving)
                    if let error = instructionComposer.error ?? instructionComposer.validationError(request: request) {
                        Text(error).font(.caption).foregroundStyle(.red)
                    }
                    Button(String(localized: "Send guidance", table: "Chat")) {
                        Task { await instructionComposer.submit(request: request, send: provideInstruction) }
                    }
                    .accessibilityIdentifier("chat.permission.guidance.send")
                    .disabled(isResolving || !instructionComposer.canSubmit(request: request))
                }
                .padding(.top, 6)
            } label: {
                Label(String(localized: "Add guidance", table: "Chat"), systemImage: "text.bubble")
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(.secondary)
            }
            .disclosureGroupStyle(MacRowDisclosureStyle(toggleIdentifier: "chat.permission.guidance.open", isPlain: true))
        }
    }

    @ViewBuilder
    private var permissionActions: some View {
        if isResolving {
            ProgressView()
                .controlSize(.small)
                .accessibilityIdentifier("chat.permission.resolving")
        }
        Button(String(localized: "Deny"), role: .destructive, action: deny)
            .buttonStyle(.bordered)
            .accessibilityIdentifier("chat.permission.deny")
        if requestedFolder == nil {
            if request.allowConversation {
                Button(String(localized: "Remember", table: "Chat"), action: allowConversation)
                    .buttonStyle(.bordered)
                    .help(String(localized: "Remembering this approval applies only to the requested operation and resource in this conversation.", table: "Chat"))
            }
            Button(String(localized: "Allow Once"), action: allowOnce)
                .accessibilityIdentifier("chat.permission.allow-once")
                .buttonStyle(.nolaProminent)
        } else if request.allowConversation {
            Button(String(localized: "Allow for Conversation"), action: allowConversation)
                .buttonStyle(.nolaProminent)
        } else {
            Button(String(localized: "Allow Once"), action: allowOnce)
                .accessibilityIdentifier("chat.permission.allow-once")
                .buttonStyle(.nolaProminent)
        }
    }
}

nonisolated enum MacPermissionArgumentPresentation {
    /// Display the actual invocation, never an inferred authorization target.
    /// Unknown tool schemas remain fully inspectable without keyword routing.
    static func readable(_ arguments: String) -> String {
        guard let data = arguments.data(using: .utf8),
              let object = try? JSONSerialization.jsonObject(with: data),
              let formatted = try? JSONSerialization.data(withJSONObject: object,
                  options: [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]),
              let text = String(data: formatted, encoding: .utf8) else { return arguments }
        return text
    }
}
