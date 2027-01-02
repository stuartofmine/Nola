// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Implements ChatTopBar logic in the iOS UI layer.
// - Interfaces:
//   - ChatTopBar
// - APIs:
//   - none
//
import SwiftUI

struct ChatModelMenuCatalog {
    let models: [ModelInfo]
    let details: [String: String]
    /// The names of models that are turned off. A chat that used one still says which.
    let offNames: [String: String]

    init(profiles: [IOSCanonicalModelProfile]) {
        // Nobody can chat with a model that makes pictures or videos.
        models = profiles.filter { $0.onlyMedia != true }.compactMap(ModelSelectionManager.modelInfo(from:))
        offNames = Dictionary(profiles.filter { !$0.enabled }.map { ($0.id, $0.displayName) }, uniquingKeysWith: { first, _ in first })
        let groups = Dictionary(grouping: models.filter { !$0.isLocal && !$0.isWebBackend }) {
            $0.name.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        }
        let duplicates = groups.values.filter { $0.count > 1 }
        guard !duplicates.isEmpty else { details = [:]; return }

        // Core's endpoint name is the user-facing connection label. Never show
        // a profile ID or the path, query or credentials from a service URL.
        struct Endpoint: Decodable { let endpointName, connectionID: String? }
        let decoder = JSONDecoder()
        let sources = Dictionary(profiles.map { ($0.id, $0.sourceJSON) }, uniquingKeysWith: { first, _ in first })
        var labels: [String: String] = [:]
        for group in duplicates {
            let byLabel = Dictionary(grouping: group) { model -> String in
                let endpoint = sources[model.id].flatMap { try? decoder.decode(Endpoint.self, from: Data($0.utf8)) }
                let name = endpoint?.endpointName?.trimmingCharacters(in: .whitespacesAndNewlines)
                // Setup can use the full endpoint as a default display name.
                if let name, !name.isEmpty, name != endpoint?.connectionID, name != model.baseURL,
                   !name.contains("://"), !name.contains("?"), !name.contains("/") {
                    return name
                }
                if let url = (model.baseURL ?? name).flatMap(URL.init(string:)), let host = url.host {
                    return host + (url.port.map { ":\($0)" } ?? "")
                }
                return NSLocalizedString("chat.model.group.cloud", value: "Cloud", comment: "Cloud model group")
            }
            for (label, matches) in byLabel {
                for (index, model) in matches.sorted(by: { $0.id < $1.id }).enumerated() {
                    labels[model.id] = matches.count == 1 ? label : "#\(index + 1) · \(label)"
                }
            }
        }
        details = labels
    }
}

struct ChatSidebarGlyph: View {
    var body: some View {
        Image("nola-sidebar").renderingMode(.template).resizable().scaledToFit()
            .frame(width: 18, height: 18)
        .accessibilityHidden(true)
    }
}

/// The header and recovery actions offer the same accounts, in the same order.
struct ChatModelChoices: View {
    let selectedModel: ModelInfo?
    let modelCatalog: ChatModelMenuCatalog
    let hybridDeviceToolsEnabled: Bool
    let onConfigure: () -> Void
    let onSelectModel: (ModelInfo) -> Void

    var hasModels: Bool { !modelCatalog.models.isEmpty }

    var body: some View {
        if hasModels {
            let models = modelCatalog.models
            modelMenuSection(String(localized: "chat.model.group.device"), models: models.filter(\.isLocal))
            modelMenuSection(String(localized: "chat.model.group.host"), models: models.filter(\.isWebBackend))
            modelMenuSection(String(localized: "chat.model.group.cloud"), models: models.filter { !$0.isLocal && !$0.isWebBackend })
            Divider()
            Button(action: onConfigure) { Label("chat.model.manage", systemImage: "slider.horizontal.3") }
        } else {
            Button(action: onConfigure) { Label("model.setup.title", systemImage: "plus.circle") }
        }
    }

    @ViewBuilder
    func picker<Content: View>(@ViewBuilder label: () -> Content) -> some View {
        if hasModels {
            Menu { self } label: { label() }
        } else {
            Button(action: onConfigure, label: label)
        }
    }

    private func modelIcon(for model: ModelInfo) -> String {
        if model.isLocal { return "iphone" }
        if model.isWebBackend { return hybridDeviceToolsEnabled ? "arrow.triangle.2.circlepath" : "desktopcomputer" }
        return "cloud"
    }

    @ViewBuilder
    private func modelMenuSection(_ title: String, models: [ModelInfo]) -> some View {
        if !models.isEmpty {
            Section(title) {
                ForEach(models) { model in
                    Button {
                        onSelectModel(model)
                    } label: {
                        let title = modelCatalog.details[model.id].map { "\(model.name) · \($0)" } ?? model.name
                        Label(title, systemImage: isSelected(model) ? "checkmark.circle.fill" : modelIcon(for: model))
                    }
                    .disabled(!isConfigured(model))
                }
            }
        }
    }

    private func isConfigured(_ model: ModelInfo) -> Bool {
        guard model.isWebBackend else { return true }
        return model.baseURL?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false
            && model.resolvedAPIKey?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false
    }

    private func isSelected(_ model: ModelInfo) -> Bool {
        selectedModel?.id == model.id && selectedModel?.isLocal == model.isLocal
    }
}

/// The Bots in the menu of the header. A Bot has its own memory, so a chat with messages keeps its partner.
struct ChatBotChoices: View {
    let directory: IOSBotDirectory
    let current: AppleBotReplyIdentity?
    let onHost: Bool
    let hasMessages: Bool
    let onSelect: (IOSBotRecord?, Bool) -> Void

    var body: some View {
        let text = AppleModelChoiceText(.current), bots = AppleBotText(.current)
        section(directory.hostBots.isEmpty ? "Bot" : bots("device"), directory.localBots, fromHost: false)
        section([bots("host"), directory.hostName].compactMap { $0 }.joined(separator: " · "), directory.hostBots, fromHost: true)
        if current != nil, !onHost, !hasMessages {
            Button { onSelect(nil, false) } label: { Label(text("withoutBot"), systemImage: "arrow.uturn.backward") }
                .accessibilityIdentifier("chat.bot.none")
        }
    }

    @ViewBuilder
    private func section(_ title: String, _ bots: [IOSBotRecord], fromHost: Bool) -> some View {
        if !bots.isEmpty {
            // A Bot of the computer always starts a conversation of its own there.
            Section(hasMessages || fromHost ? title + " · " + AppleModelChoiceText(.current)("newChat") : title) {
                ForEach(bots) { bot in
                    Button { onSelect(bot, fromHost) } label: {
                        if current?.id == bot.id, onHost == fromHost { Label(bot.name, systemImage: "checkmark.circle.fill") }
                        else { Label(bot.name, image: NolaConcept.bots.asset) }
                    }
                    .disabled(directory.startingBot != nil)
                    .accessibilityIdentifier("chat.bot." + bot.id)
                }
            }
        }
    }
}

struct ChatTopBarIconCircle<Content: View>: View {
    let icon: Content

    init(@ViewBuilder icon: () -> Content) {
        self.icon = icon()
    }

    var body: some View {
        ZStack {
            icon
                .foregroundStyle(DesignTokens.contentColor)
        }
        .frame(width: 40, height: 40)
        .hubGlass(in: Circle(), showShadow: false)
        .frame(width: 44, height: 44)
        .contentShape(Circle())
    }
}

struct ChatTopBarScrim: View {
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let canvas = colorScheme == .dark ? Color.black : DesignTokens.backgroundColor
        LinearGradient(
            stops: [
                .init(color: canvas.opacity(0.95), location: 0),
                .init(color: canvas.opacity(0.72), location: 0.62),
                .init(color: canvas.opacity(0), location: 1)
            ],
            startPoint: .top,
            endPoint: .bottom
        )
        .ignoresSafeArea(edges: .top)
        .allowsHitTesting(false)
    }
}

/// Shared floating glass top bar chrome for a handed-off computer conversation,
/// reusing the exact scrim, circular glass buttons, and center capsule grammar of `ChatTopBar`.
struct ChatTopBarHandoffHeader<CenterMenu: View, TrailingMenu: View>: View {
    let hostName: String
    let statusDotColor: Color
    let backLabel: String
    let backIdentifier: String
    let backDisabled: Bool
    let showsTrailingMenu: Bool
    var releaseLabel: String? = nil
    var releaseIdentifier: String = "chat.handoff.release"
    var releaseDisabled: Bool = false
    var onRelease: (() -> Void)? = nil
    let onBack: () -> Void
    @ViewBuilder let centerMenu: () -> CenterMenu
    @ViewBuilder let trailingMenu: () -> TrailingMenu

    var body: some View {
        HStack(spacing: 8) {
            Button(action: onBack) {
                ChatTopBarIconCircle {
                    Image("nola-back").renderingMode(.template).resizable().scaledToFit()
                        .frame(width: 17, height: 17)
                }
            }
            .buttonStyle(.nolaTactileControl)
            .disabled(backDisabled)
            .accessibilityLabel(Text(backLabel))
            .accessibilityIdentifier(backIdentifier)

            Spacer(minLength: 4)

            Menu {
                centerMenu()
            } label: {
                HStack(spacing: 6) {
                    Circle()
                        .fill(statusDotColor)
                        .frame(width: 7, height: 7)
                        .accessibilityHidden(true)
                    Image(systemName: "desktopcomputer")
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(statusDotColor)
                        .accessibilityHidden(true)
                    Text(verbatim: hostName)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(DesignTokens.contentColor)
                        .lineLimit(1)
                        .truncationMode(.tail)
                        .frame(maxWidth: 180, alignment: .leading)
                    Image("nola-chevron-down").renderingMode(.template).resizable().scaledToFit()
                        .frame(width: 9, height: 9)
                        .foregroundStyle(.secondary)
                }
                .padding(.horizontal, 12)
                .frame(minHeight: 38, alignment: .leading)
                .glassSurface(in: Capsule(style: .continuous))
                .frame(minHeight: 44, alignment: .leading)
                .contentShape(Capsule(style: .continuous))
            }
            .menuStyle(.button)
            .buttonStyle(.nolaTactileControl)
            .accessibilityIdentifier("chat.handoff.active")

            Spacer(minLength: 4)

            if let releaseLabel, let onRelease {
                Button(action: onRelease) {
                    Text(verbatim: releaseLabel)
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(DesignTokens.contentColor)
                        .lineLimit(1)
                        .padding(.horizontal, 12)
                        .frame(minHeight: 36)
                        .glassSurface(in: Capsule(style: .continuous))
                        .frame(minHeight: 44)
                        .contentShape(Capsule(style: .continuous))
                }
                .buttonStyle(.nolaTactileControl)
                .disabled(releaseDisabled)
                .accessibilityIdentifier(releaseIdentifier)
            }

            if showsTrailingMenu {
                Menu {
                    trailingMenu()
                } label: {
                    ChatTopBarIconCircle {
                        Image(systemName: "ellipsis")
                            .font(.system(size: 16, weight: .medium))
                    }
                }
                .buttonStyle(.nolaTactileControl)
                .accessibilityLabel(Text(String(localized: "common.more", defaultValue: "More")))
                .accessibilityIdentifier("chat.handoff.more")
            } else if releaseLabel == nil {
                Color.clear.frame(width: 44, height: 44).accessibilityHidden(true)
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.horizontal, 16)
        .padding(.top, 6)
        .padding(.bottom, 10)
        .background(ChatTopBarScrim())
    }
}

struct ChatTopBar: View {
    enum Presentation: Equatable { case full, model, actions }
    var presentation: Presentation = .full
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(\.colorScheme) private var colorScheme
    let showsHistoryToggle: Bool
    var showsConversationTitle: Bool = true
    let roomTitle: String?
    let onShowRooms: () -> Void
    let conversationSubtitle: String
    let modelConnectionLabel: String
    var stoppedModelName: String? = nil
    let modelSourceLabel: String
    let modelTint: Color
    var hostConnectionPhase: ChatHostConnectionPhase = .notApplicable
    let modelChoices: ChatModelChoices
    private var selectedModel: ModelInfo? { modelChoices.selectedModel }
    let executionBackends: [WebAgentProvider.HostAgentSettings.ExecutionBackend]
    let selectedExecutionBackendID: String
    let executionBackendSelectionEnabled: Bool
    let onToggleHistory: () -> Void
    let onShowAccess: () -> Void
    let onShowConversationSettings: () -> Void
    let onSelectExecutionBackend: (String) -> Void
    var onShowProgress: () -> Void = {}
    var onShowResources: () -> Void = {}
    var onShowWorkTools: () -> Void = {}
    var onBack: (() -> Void)? = nil
    var onSearch: (() -> Void)? = nil
    var conversationActions: IOSConversationActions?
    var reasoningEfforts: [String] = []
    var reasoningPreference: String = "automatic"
    var reasoningSelectionEnabled = true
    var onSelectReasoning: (String) -> Void = { _ in }
    var onShowHostModels: (() -> Void)? = nil
    var verifyHostEndpoint: IOSVerifyHostEndpoint? = nil
    var verifyReplyRunning = false
    var verifyConversationID: String? = nil
    var onChooseHostProject: (() -> Void)? = nil
    var botIdentity: AppleBotReplyIdentity? = nil
    var botChoices: ChatBotChoices? = nil
    var onOpenBotSettings: (() -> Void)? = nil

    private var actionForeground: Color {
        DesignTokens.contentColor
    }

    @ViewBuilder private var collaborationIndicator: some View {
        if hostConnectionPhase == .connected, let verifyHostEndpoint {
            IOSVerifyNodesStatusIndicator(endpoint: verifyHostEndpoint,
                                          conversationID: verifyConversationID,
                                          replyRunning: verifyReplyRunning,
                                          onChooseProject: onChooseHostProject)
        }
    }

    @ViewBuilder var body: some View {
        switch presentation {
        case .model:
            HStack(spacing: 6) {
                if let bot = botIdentity {
                    botHeaderButton(bot)
                } else {
                    modelPicker
                }
                collaborationIndicator
            }
        case .actions:
            HStack(spacing: 4) {
                collaborationIndicator
                Button(action: onShowResources) {
                    NolaConcept.artifacts.image
                        .foregroundStyle(actionForeground)
                        .frame(width: 20, height: 20).frame(width: 44, height: 44)
                }
                .accessibilityLabel(Text(String(localized: "inspector.resources", table: "ConversationInspector")))
                .help(String(localized: "inspector.resources", table: "ConversationInspector"))
                .accessibilityIdentifier("chat.inspector.resources")
                Button(action: onShowRooms) {
                    NolaConcept.experts.image
                        .foregroundStyle(actionForeground)
                        .frame(width: 20, height: 20).frame(width: 44, height: 44)
                }
                .accessibilityLabel(Text(String(localized: "chat.experts.title")))
                .help(String(localized: "chat.experts.title"))
                .accessibilityIdentifier("chat.experts.open")
                actionsMenu
            }.buttonStyle(.plain)
        case .full: fullBar
        }
    }

    @ViewBuilder
    private func botHeaderButton(_ bot: AppleBotReplyIdentity) -> some View {
        let subtitle = modelConnectionLabel.trimmingCharacters(in: .whitespacesAndNewlines)
        let isHost = selectedModel?.isWebBackend == true
        Menu {
            botChoices
            if isHost {
                if let onShowHostModels {
                    Button(action: onShowHostModels) { Label(String(localized: "chat.host_workspace.models_section"), systemImage: "desktopcomputer") }
                }
            } else {
                Text(verbatim: AppleModelChoiceText(.current)("botModel", ["name": bot.name]))
                modelChoices
            }
            if let onOpenBotSettings {
                Button(action: onOpenBotSettings) { Label(AppleBotText(.current)("settings"), systemImage: "person.crop.circle") }
                    .accessibilityIdentifier("chat.bot.settings")
            }
        } label: {
            HStack(spacing: 8) {
                AppleBotAvatarBadge(bot: bot, size: 26)
                VStack(alignment: .leading, spacing: 1) {
                    Text(verbatim: bot.name)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(DesignTokens.contentColor)
                        .lineLimit(1)
                    if !subtitle.isEmpty {
                        HStack(spacing: 4) {
                            Circle()
                                .fill(statusDotColor)
                                .frame(width: 6, height: 6)
                                .accessibilityHidden(true)
                            if isHost {
                                Image(systemName: "desktopcomputer")
                                    .font(.system(size: 10, weight: .semibold))
                                    .foregroundStyle(DesignTokens.secondaryContentColor)
                                    .accessibilityHidden(true)
                            }
                            Text(verbatim: subtitle)
                                .font(.caption2.weight(.medium))
                                .foregroundStyle(DesignTokens.secondaryContentColor)
                                .lineLimit(1)
                                .truncationMode(.tail)
                        }
                    }
                }
                Image("nola-chevron-down").renderingMode(.template).resizable().scaledToFit()
                    .frame(width: 9, height: 9)
                    .foregroundStyle(.secondary)
            }
            .padding(.leading, 7)
            .padding(.trailing, 12)
            .padding(.vertical, 3)
            .frame(minHeight: 38)
            .hubGlass(in: Capsule(style: .continuous), showShadow: false)
            .contentShape(Capsule(style: .continuous))
        }
        .menuStyle(.button)
        .buttonStyle(.nolaTactileControl)
        .accessibilityIdentifier("chat.bot.header")
    }

    @ViewBuilder
    private func topBarIconCircle<Content: View>(@ViewBuilder _ icon: () -> Content) -> some View {
        ChatTopBarIconCircle(icon: icon)
    }

    private var topBarScrim: some View {
        ChatTopBarScrim()
    }

    private var fullBar: some View {
        HStack(spacing: 10) {
            if let onBack {
                Button(action: onBack) {
                    topBarIconCircle {
                        Image("nola-back").renderingMode(.template).resizable().scaledToFit()
                            .frame(width: 17, height: 17)
                    }
                }
                .buttonStyle(.nolaTactileControl)
                .accessibilityLabel(Text(L10n.chatTitle))
                .accessibilityIdentifier("chat.navigation.back")
            } else if showsHistoryToggle {
                sidebarToggleButton
            } else {
                Color.clear
                    .frame(width: 44, height: 44)
                    .accessibilityHidden(true)
            }

            Spacer(minLength: 4)

            if let roomTitle {
                Button(action: onShowRooms) {
                    HStack(spacing: 6) {
                        Circle()
                            .fill(DesignTokens.successColor)
                            .frame(width: 7, height: 7)
                            .accessibilityHidden(true)
                        Text(roomTitle)
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(DesignTokens.contentColor)
                            .lineLimit(1)
                        Text("room.members")
                            .font(.caption)
                            .foregroundStyle(DesignTokens.secondaryContentColor)
                            .lineLimit(1)
                        Image(systemName: "chevron.forward")
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(.secondary)
                            .accessibilityHidden(true)
                    }
                    .padding(.horizontal, 14)
                    .frame(minHeight: 40)
                    .glassSurface(in: Capsule(style: .continuous))
                    .contentShape(Capsule(style: .continuous))
                }
                .buttonStyle(.nolaTactileControl)
                .accessibilityIdentifier("chat.room.members")
            } else if let bot = botIdentity {
                botHeaderButton(bot)
            } else {
                HStack(spacing: 6) {
                    modelPicker
                        .layoutPriority(1)
                    if !reasoningEfforts.isEmpty {
                        ReasoningEffortMenu(
                            efforts: reasoningEfforts,
                            preference: reasoningPreference,
                            disabled: !reasoningSelectionEnabled,
                            select: onSelectReasoning
                        )
                    }
                }
            }

            Spacer(minLength: 4)

            if roomTitle == nil {
                HStack(spacing: 6) {
                    collaborationIndicator
                    actionsMenu
                }
            } else {
                Button(action: onShowAccess) {
                    topBarIconCircle {
                        Image(systemName: "hand.raised")
                            .font(.system(size: 15, weight: .medium))
                    }
                }
                .buttonStyle(.nolaTactileControl)
                .accessibilityLabel(String(localized: "chat.access.title"))
                .accessibilityIdentifier("chat.access.open")
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.horizontal, 16)
        .padding(.top, 6)
        .padding(.bottom, 10)
        .background(topBarScrim)
    }

    private var statusDotColor: Color {
        guard let selectedModel else { return DesignTokens.warningColor }
        if selectedModel.isWebBackend {
            switch hostConnectionPhase {
            case .connected: return DesignTokens.successColor
            case .checking, .unconfigured: return DesignTokens.warningColor
            case .unavailable: return DesignTokens.dangerColor
            case .notApplicable: return modelTint
            }
        }
        return DesignTokens.successColor
    }

    // The same model picker is used in the phone navigation bar and wider layouts.
    var modelPicker: some View {
            Menu {
                if selectedModel?.isWebBackend == true, let onShowHostModels {
                    Button(action: onShowHostModels) {
                        Label(String(localized: "chat.host_workspace.models_section"), systemImage: "desktopcomputer")
                    }
                    .accessibilityIdentifier("chat.host_model.pill")
                    Divider()
                }
                if presentation == .model {
                    if !reasoningEfforts.isEmpty {
                        ReasoningEffortMenu(efforts: reasoningEfforts, preference: reasoningPreference,
                            disabled: !reasoningSelectionEnabled, compact: true, select: onSelectReasoning)
                        Divider()
                    }
                }
                botChoices
                modelChoices
            } label: {
                HStack(spacing: 6) {
                    if presentation == .model || selectedModel != nil {
                        Circle()
                            .fill(statusDotColor)
                            .frame(width: 7, height: 7)
                            .accessibilityHidden(true)
                    }
                    if selectedModel?.isWebBackend == true {
                        Image(systemName: "desktopcomputer")
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(statusDotColor)
                            .accessibilityLabel(NSLocalizedString("chat.model.group.host", value: "Host", comment: "Host model group"))
                    }
                    VStack(alignment: .leading, spacing: 1) {
                        if showsConversationTitle {
                            HStack(spacing: 4) {
                                Text(conversationSubtitle)
                                    .font(.subheadline.weight(.semibold))
                                    .foregroundColor(.primary)
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                                Image(systemName: "chevron.forward")
                                    .font(.caption2.weight(.semibold))
                                    .foregroundStyle(.secondary)
                                    .accessibilityHidden(true)
                            }
                        }
                        HStack(spacing: 5) {
                            Text(currentModelShortLabel)
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(selectedModel == nil ? modelTint : DesignTokens.contentColor)
                                .lineLimit(selectedModel == nil || dynamicTypeSize.isAccessibilitySize ? 2 : 1)
                                .multilineTextAlignment(.leading)
                                .truncationMode(.tail)
                                .frame(maxWidth: presentation == .model ? nil : 250, alignment: .leading)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        .accessibilityElement(children: .combine)
                        if let currentModelDetail {
                            Text(verbatim: currentModelDetail)
                                .font(.caption2).foregroundStyle(.secondary)
                                .lineLimit(1).truncationMode(.middle)
                                .frame(maxWidth: presentation == .model ? nil : 250, alignment: .leading)
                        }
                    }
                    Image("nola-chevron-down").renderingMode(.template).resizable().scaledToFit()
                        .frame(width: 9, height: 9)
                        .foregroundStyle(.secondary)
                }
                .padding(.horizontal, presentation == .model ? 6 : 14)
                .padding(.vertical, 0)
                .frame(minHeight: 38, alignment: .leading)
                .background {
                    if presentation == .full {
                        Color.clear
                            .glassSurface(in: Capsule(style: .continuous))
                    }
                }
                .frame(minHeight: 44, alignment: .leading)
                .contentShape(Capsule(style: .continuous))
            }
            .menuStyle(.button)
            .buttonStyle(.nolaTactileControl)
            .hoverEffect(.highlight)
            .accessibilityIdentifier("chat.topbar.modelPicker")
            .accessibilityLabel(
                String(
                    format: NSLocalizedString("chat.topbar.accessibility.summary", value: "%@, %@", comment: "Top bar summary accessibility label"),
                    conversationSubtitle,
                    [modelConnectionLabel, currentModelDetail].compactMap { $0 }.joined(separator: ", ")
                )
            )
            .animation(.snappy(duration: 0.24), value: currentModelShortLabel)
    }

    var actionsMenu: some View {
        Menu {
            if let onSearch {
                Button(String(localized: "chat.search.title"), systemImage: "magnifyingglass", action: onSearch)
                    .accessibilityIdentifier("chat.topbar.search")
            }
            if let conversationActions { IOSConversationActionButtons(actions: conversationActions) }
            Button(String(localized: "chat.access.title"), systemImage: "hand.raised", action: onShowAccess)
                .accessibilityIdentifier("chat.access.open")
            Divider()
            Button(String(localized: "work.tools.title"), systemImage: "square.grid.2x2", action: onShowWorkTools)
                .accessibilityIdentifier("chat.work_tools.open")
            Button(String(localized: "inspector.progress", table: "ConversationInspector"), systemImage: "checklist", action: onShowProgress)
                .accessibilityIdentifier("chat.inspector.progress")
            if presentation != .actions {
                Button(String(localized: "chat.experts.title"), systemImage: "person.2", action: onShowRooms)
                    .accessibilityIdentifier("chat.experts.open")
                Button(String(localized: "inspector.resources", table: "ConversationInspector"), systemImage: "folder", action: onShowResources)
                    .accessibilityIdentifier("chat.inspector.resources")
            }
            if !reasoningEfforts.isEmpty {
                Divider()
                Menu {
                    Button {
                        onSelectReasoning("automatic")
                    } label: {
                        Label(
                            ReasoningEffortPresentation.label("automatic"),
                            systemImage: reasoningPreference == "automatic" ? "checkmark.circle.fill" : "sparkles"
                        )
                    }
                    ForEach(reasoningEfforts, id: \.self) { effort in
                        Button {
                            onSelectReasoning(effort)
                        } label: {
                            Label(
                                ReasoningEffortPresentation.label(effort),
                                systemImage: reasoningPreference == effort ? "checkmark.circle.fill" : "brain"
                            )
                        }
                    }
                } label: {
                    Label(ReasoningEffortPresentation.title, systemImage: "brain")
                }
                .disabled(!reasoningSelectionEnabled)
            }
            if !executionBackends.isEmpty {
                Divider()
                executionBackendMenu()
            }
            Divider()
            Button(NSLocalizedString("chat.more_settings.title", value: "Conversation Settings", comment: "Conversation settings"),
                   systemImage: "slider.horizontal.3", action: onShowConversationSettings)
                .accessibilityIdentifier("chat.conversation.settings")
        } label: {
            topBarIconCircle {
                Image("nola-more").renderingMode(.template).resizable().scaledToFit()
                    .frame(width: 18, height: 18)
            }
        }
        .accessibilityLabel(Text(NSLocalizedString("chat.more_settings.title", value: "Conversation Settings", comment: "Conversation actions")))
        .accessibilityIdentifier("chat.topbar.more")
        .help(String(localized: "chat.more_settings.title"))
    }

    // The settings sheet builds this menu without mounting the top bar.
    // Resolve appearance in the label that SwiftUI actually presents.
    private struct ExecutionBackendRowLabel: View {
        @Environment(\.colorScheme) private var colorScheme
        let name: String

        var body: some View {
            HStack {
                Text("chat.execution_unit.choose")
                Spacer(minLength: 8)
                Label(name, systemImage: "terminal")
            }
            .foregroundStyle(DesignTokens.contentColor)
            .frame(maxWidth: .infinity, minHeight: 44)
            .contentShape(Rectangle())
        }
    }

    func executionBackendMenu(fillsRow: Bool = false) -> some View {
        Menu {
            if selectedExecutionBackend?.capabilities.supports_permission_bridge == false {
                Text(String(localized: "execution.scope.noApprovalBridge"))
            }
            ForEach(executionBackends) { backend in
                Button {
                    onSelectExecutionBackend(backend.id)
                } label: {
                    Label(
                        executionBackendMenuTitle(backend),
                        systemImage: backend.id == selectedExecutionBackendID ? "checkmark.circle.fill" : "terminal"
                    )
                }
                .disabled(backend.availabilityState != .available)
                .accessibilityIdentifier("chat.executionBackend.\(backend.id)")
            }
        } label: {
            if fillsRow {
                ExecutionBackendRowLabel(name: selectedExecutionBackend?.display_name ?? "Nola")
            } else {
                Label(selectedExecutionBackend?.display_name ?? "Nola", systemImage: "terminal")
                    .foregroundStyle(actionForeground)
            }
        }
        .buttonStyle(.plain)
        .disabled(!executionBackendSelectionEnabled)
        .opacity(executionBackendSelectionEnabled ? 1 : 0.72)
        .accessibilityIdentifier("chat.executionBackendPicker")
        .accessibilityLabel(NSLocalizedString("chat.execution_unit.choose", value: "Choose execution unit", comment: "Execution backend picker")
            + " · " + (selectedExecutionBackend.map(executionBackendMenuTitle) ?? "Nola"))
        .accessibilityHint(executionBackendSelectionEnabled ? "" : modelConnectionLabel)
        .accessibilityValue(
            selectedExecutionBackend.map(executionBackendMenuTitle) ?? "Nola"
        )
    }

    private var executionBackendTint: Color {
        selectedExecutionBackend?.availabilityState == .available ? DesignTokens.actionColor : DesignTokens.warningColor
    }

    private var selectedExecutionBackend: WebAgentProvider.HostAgentSettings.ExecutionBackend? {
        executionBackends.first(where: { $0.id == selectedExecutionBackendID })
            ?? executionBackends.first(where: { $0.id == "nola" })
            ?? executionBackends.first
    }

    private func executionBackendMenuTitle(
        _ backend: WebAgentProvider.HostAgentSettings.ExecutionBackend
    ) -> String {
        if backend.availability == "available" {
            guard let version = backend.version?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !version.isEmpty else { return backend.display_name }
            return "\(backend.display_name) · \(version)"
        }
        let statusKey: String
        let fallback: String
        switch backend.availabilityState {
        case .notInstalled:
            statusKey = "chat.execution_unit.not_installed"
            fallback = "Not installed"
        case .signInRequired:
            statusKey = "chat.execution_unit.sign_in_required"
            fallback = "Sign in required"
        case .incompatible:
            statusKey = "chat.execution_unit.incompatible"
            fallback = "Incompatible version"
        case .unreachable, .unavailable:
            statusKey = "chat.execution_unit.unavailable"
            fallback = "Unavailable"
        case .available:
            return backend.display_name
        }
        return "\(backend.display_name) · \(NSLocalizedString(statusKey, value: fallback, comment: "Execution backend availability"))"
    }

    private var currentModelShortLabel: String {
        if selectedModel != nil { return modelConnectionLabel }
        if let stoppedModelName { return stoppedModelName + " · " + AppleModelChoiceText(.current)("modelOff") }
        return NSLocalizedString("model.not_selected", value: "No model selected", comment: "No selected model")
    }

    private var currentModelDetail: String? {
        selectedModel.flatMap { modelChoices.modelCatalog.details[$0.id] }
    }

    private var sidebarToggleButton: some View {
        Button(action: onToggleHistory) {
            topBarIconCircle {
                ChatSidebarGlyph()
            }
        }
        .buttonStyle(.nolaTactileControl)
        .hoverEffect(.highlight)
        .help(String(localized: "chat.history.short"))
        .accessibilityLabel(
            NSLocalizedString("chat.history.short", value: "History", comment: "Short history button")
        )
    }

}
