// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

@MainActor
private enum IOSAgentRoomsCache {
    static var agents: [IOSPersistentAgent] = []
    static var models: [ModelInfo] = []
    static var roleCatalog: AppleExpertRoleTemplateCatalog?
}

struct IOSAgentRoomsView: View {
    var embeddedInNavigationStack: Bool = false
    @EnvironmentObject private var container: ServiceContainer
    @Environment(\.dismiss) private var dismiss
    @Environment(\.locale) private var locale
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @State private var agents: [IOSPersistentAgent]
    @State private var editing: IOSPersistentAgent?
    @State private var isShowingEditor = false
    @State private var searchQuery = ""
    @State private var agentName = ""
    @State private var agentDescription = ""
    @State private var draftBubbleColor: AppleIdentityColor = .blue
    @State private var initialBubbleColor: AppleIdentityColor = .blue
    @State private var error: String?
    @State private var editorError: String?
    @State private var models: [ModelInfo]
    @State private var roleCatalog: AppleExpertRoleTemplateCatalog?
    @State private var reasoningEfforts: [String] = []
    @State private var showingTemplateLibrary = false
    @State private var configuration = AppleExpertConfigurationDraft()
    @State private var removedModelOverrides: Set<String> = []
    private enum PendingEditorAction { case edit(IOSPersistentAgent?), archive, close }
    @State private var pendingEditorAction: PendingEditorAction?
    @State private var showDiscardConfirmation = false
    @State private var showArchiveConfirmation = false
    @State private var isSaving = false
    private enum EditorField { case name, description }
    // The presenting list and the editor are in different focus scopes.
    private struct EditorFocus<Content: View>: View {
        @FocusState private var field: EditorField?
        let content: (FocusState<EditorField?>.Binding) -> Content

        var body: some View {
            content($field)
                .nolaKeyboardDismiss(visible: field != nil, id: "experts.keyboard.done") { field = nil }
        }
    }

    init(embeddedInNavigationStack: Bool = false) {
        self.embeddedInNavigationStack = embeddedInNavigationStack
        _agents = State(initialValue: IOSAgentRoomsCache.agents)
        _models = State(initialValue: IOSAgentRoomsCache.models)
        _roleCatalog = State(initialValue: IOSAgentRoomsCache.roleCatalog)
    }

    private var roles: [AppleExpertRoleTemplate] { roleCatalog?.templates ?? [] }
    private var supportsExpertReasoning: Bool { roleCatalog?.features.reasoningEffort == true && roleCatalog?.features.explicitGenerationReasoning == true }
    private var service: IOSAgentRoomService { IOSAgentRoomService(runtime: container.applicationRuntime) }
    private var trimmedSearch: String { searchQuery.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var filteredAgents: [IOSPersistentAgent] { AppleExpertDirectoryFilter.filterAgents(agents, query: searchQuery) }
    private var filteredRoles: [AppleExpertRoleTemplate] { AppleExpertDirectoryFilter.filterRoles(roles, query: searchQuery, locale: locale) }
    private var selectedRole: AppleExpertRoleTemplate? { roles.first { $0.id.caseInsensitiveCompare(configuration.templateID) == .orderedSame } }

    private var editorIsDirty: Bool {
        AppleExpertDraftHelpers.isEditorDirty(
            name: agentName, description: agentDescription, configuration: configuration,
            bubbleColor: draftBubbleColor, savedBubbleColor: initialBubbleColor,
            original: editing, hasRemovedModelOverrides: !removedModelOverrides.isEmpty
        )
    }

    var body: some View {
        Group {
            if embeddedInNavigationStack { roomsDirectoryContent } else { NavigationStack { roomsDirectoryContent } }
        }
    }

    private var roomsDirectoryContent: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                if let error {
                    let shape = RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                    HStack(spacing: 8) {
                        Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(DesignTokens.dangerColor)
                        Text(error).font(.footnote).foregroundStyle(DesignTokens.dangerColor)
                        Spacer(minLength: 4)
                        Button { self.error = nil } label: {
                            Image(systemName: "xmark").font(.caption.weight(.semibold)).foregroundStyle(DesignTokens.dangerColor)
                        }
                        .buttonStyle(.plain).accessibilityLabel(L10n.close)
                    }
                    .padding(14).frame(maxWidth: .infinity, alignment: .leading)
                    .background(DesignTokens.surfaceColor, in: shape)
                    .overlay(shape.strokeBorder(DesignTokens.dangerColor.opacity(0.28), lineWidth: 1))
                }

                if !agents.isEmpty || !roles.isEmpty {
                    IOSHubSearchField(
                        searchText: $searchQuery,
                        prompt: String(localized: "experts.search.placeholder"),
                        identifier: "experts.search"
                    )
                }

                if !filteredRoles.isEmpty { starterRolesShelf }
                if !filteredAgents.isEmpty || filteredRoles.isEmpty || trimmedSearch.isEmpty { myExpertsSection }
            }
            .padding(.horizontal, 16).padding(.vertical, 12)
        }
        .background(DesignTokens.backgroundColor.ignoresSafeArea())
        .scrollDismissesKeyboard(.immediately)
        .navigationTitle("chat.experts.title")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Button { openEditor(for: nil) } label: { Image(systemName: "plus").font(.body.weight(.semibold)) }
                    .accessibilityLabel(Text("room.create_agent")).accessibilityIdentifier("experts.create")
            }
            if !embeddedInNavigationStack {
                ToolbarItem(placement: .cancellationAction) {
                    Button("room.done") { dismiss() }.accessibilityIdentifier("experts.management.done")
                }
            }
        }
        .sheet(isPresented: $isShowingEditor, onDismiss: { editorError = nil; Task { await reloadEditorDataAsync() } }) {
            EditorFocus(content: expertEditorSheet)
        }
        .task { await reloadEditorDataAsync() }
        .onCoreChange([.agents, .models]) { Task { await reloadEditorDataAsync() } }
    }

    private var starterRolesShelf: some View {
        let fraction: CGFloat = dynamicTypeSize.isAccessibilitySize ? 0.94 : (horizontalSizeClass == .regular ? 0.46 : 0.78)
        return VStack(alignment: .leading, spacing: 10) {
            Text("experts.starter_roles.title")
                .font(.headline).foregroundStyle(DesignTokens.contentColor)
                .accessibilityAddTraits(.isHeader)

            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 10) {
                    ForEach(filteredRoles) { role in
                        let roleName = role.localizedName(locale: locale)
                        Button { openEditor(fromRole: role) } label: {
                            VStack(alignment: .leading, spacing: 8) {
                                HStack(spacing: 8) {
                                    AppleExpertAvatar(name: roleName, size: 30, tint: role.identityColor)
                                    Text(roleName).font(.subheadline.weight(.semibold)).foregroundStyle(DesignTokens.contentColor)
                                        .multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
                                    Spacer(minLength: 0)
                                    Image(systemName: "plus.circle.fill").font(.subheadline).foregroundStyle(DesignTokens.actionColor.opacity(0.85))
                                }
                                Text(role.localizedDescription(locale: locale))
                                    .font(.subheadline).foregroundStyle(DesignTokens.secondaryContentColor)
                                    .multilineTextAlignment(.leading)
                                    .lineLimit(dynamicTypeSize.isAccessibilitySize ? nil : 3)
                                    .fixedSize(horizontal: false, vertical: true)
                                Spacer(minLength: 0)
                                if !role.toolPack.tools.isEmpty {
                                    Text(String(format: NSLocalizedString("experts.role.tools_count", value: "%d specialized tools", comment: "Role tool count"), role.toolPack.tools.count))
                                        .font(.caption2.weight(.medium)).foregroundStyle(.secondary)
                                        .padding(.horizontal, 8).padding(.vertical, 3)
                                        .background(DesignTokens.rowFillColor, in: Capsule())
                                }
                            }
                            .padding(DesignTokens.spacing_lg)
                            .frame(maxHeight: .infinity, alignment: .topLeading)
                            .containerRelativeFrame(.horizontal, alignment: .leading) { width, _ in width * fraction }
                            .contentShape(Rectangle())
                            .background(DesignTokens.surfaceColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
                        }
                        .buttonStyle(.nolaTactileCard)
                        .accessibilityIdentifier("experts.starter." + role.id)
                    }
                }
                .fixedSize(horizontal: false, vertical: true)
                .scrollTargetLayout()
                .padding(.vertical, 2)
            }
            .scrollTargetBehavior(.viewAligned)
        }
    }

    private var myExpertsSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("chat.experts.title").font(.headline).foregroundStyle(DesignTokens.contentColor).accessibilityAddTraits(.isHeader)
                Spacer()
                if !agents.isEmpty { badgePill("\(filteredAgents.count)") }
            }
            .padding(.horizontal, 2)

            if filteredAgents.isEmpty {
                if trimmedSearch.isEmpty {
                    NolaEmptyPage(icon: "person.2.badge.plus", title: "experts.empty.title", message: "experts.empty.subtitle") {
                        Button { openEditor(for: nil) } label: { Label(String(localized: "room.create_agent"), systemImage: "plus") }
                    }
                } else if filteredRoles.isEmpty {
                    NolaEmptyPage(icon: "magnifyingglass", title: "experts.empty.search") {
                        Button("chat.history.search.clear") { searchQuery = "" }
                    }
                }
            } else {
                LazyVStack(spacing: 10) {
                    ForEach(filteredAgents) { expertDirectoryCard($0) }
                }
            }
        }
    }

    private func badgePill(_ text: String, foreground: Color = .secondary, fill: Color = DesignTokens.rowFillColor, weight: Font.Weight = .medium) -> some View {
        Text(text).font(.caption2.weight(weight)).foregroundStyle(foreground).lineLimit(1)
            .padding(.horizontal, 7).padding(.vertical, 2).background(fill, in: Capsule())
    }

    private func expertDirectoryCard(_ agent: IOSPersistentAgent) -> some View {
        let draft = try? AppleExpertConfigurationDraft(defaults: agent.defaults)
        let roleName = draft.flatMap { cfg in roles.first { $0.id.caseInsensitiveCompare(cfg.templateID) == .orderedSame }?.localizedName(locale: locale) }
        let modelName = draft.flatMap { cfg -> String? in
            guard !cfg.modelID.isEmpty else { return nil }
            return models.first { IOSConversationGenerationOverride.modelKey(for: $0) == cfg.modelID }?.name
        }
        return Button { openEditor(for: agent) } label: {
            HStack(alignment: .center, spacing: 12) {
                AppleExpertAvatar(name: agent.displayName, size: 42, tint: agent.identityColor)

                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 6) {
                        Text(agent.displayName).font(.body.weight(.semibold)).foregroundStyle(.primary).lineLimit(1)
                        if agent.availability != "active" { badgePill(String(localized: "experts.archive")) }
                    }
                    if !agent.description.isEmpty {
                        Text(agent.displayDescription).font(.subheadline).foregroundStyle(DesignTokens.secondaryContentColor)
                            .lineLimit(dynamicTypeSize.isAccessibilitySize ? nil : 2)
                    }
                    if roleName != nil || modelName != nil || (draft?.allowedTools.isEmpty == false) || (draft?.subagentCallable ?? true) {
                        IOSBadgeFlowLayout(spacing: 6) {
                            if draft?.subagentCallable ?? true, agent.availability == "active" {
                                badgePill(NSLocalizedString("chat.permission.subagent", value: "Subagent", comment: "Subagent badge"), foreground: DesignTokens.actionColor, fill: DesignTokens.accentSubtleColor, weight: .semibold)
                            }
                            if let roleName { badgePill(roleName, foreground: DesignTokens.contentColor) }
                            if let toolCount = draft?.allowedTools.count, toolCount > 0 {
                                badgePill(String(format: NSLocalizedString("experts.tools.selected_short", value: "%d tools", comment: "Selected tools short count"), toolCount))
                            }
                            if let modelName { badgePill(modelName, weight: .regular) }
                        }
                        .padding(.top, 2)
                    }
                }
                Spacer(minLength: 4)
                Image(systemName: "chevron.forward").font(.caption.weight(.semibold)).foregroundStyle(.tertiary)
            }
            .padding(.vertical, 8).frame(maxWidth: .infinity, minHeight: 60, alignment: .leading)
            .overlay(alignment: .bottom) { VStack { Divider() }.padding(.leading, 54) }
            .contentShape(Rectangle())
        }
        .buttonStyle(.nolaTactileCard)
        .accessibilityIdentifier("experts.edit." + agent.id)
    }

    private func expertEditorSheet(_ focus: FocusState<EditorField?>.Binding) -> some View {
        NavigationStack {
            List {
                Group {
                    Section {
                        AppleExpertLiveIdentityBanner(
                            name: agentName, descriptionText: agentDescription,
                            fallbackTitle: NSLocalizedString("experts.preview.untitled", value: "New Expert", comment: "Untitled expert preview"),
                            fallbackDescription: selectedRole?.localizedDescription(locale: locale)
                                ?? NSLocalizedString("experts.preview.placeholder_desc", value: "Replies in chats and group threads with a dedicated identity bubble", comment: "Preview description"),
                            bubbleColor: $draftBubbleColor, showsColorPicker: true,
                            colorPickerTitle: NSLocalizedString("experts.bubble_color.title", value: "Bubble Tint", comment: "Bubble tint color picker")
                        ).padding(.vertical, 4)
                    }
                    Section(NSLocalizedString("experts.section.identity", value: "Identity & Role", comment: "Identity section")) {
                        TextField("room.agent_name", text: $agentName).focused(focus, equals: .name)
                            .submitLabel(.done).onSubmit { focus.wrappedValue = nil }.accessibilityIdentifier("experts.name")
                        TextField("room.agent_description", text: $agentDescription, axis: .vertical)
                            .lineLimit(2...4).focused(focus, equals: .description).accessibilityIdentifier("experts.description")
                    }
                    Section(NSLocalizedString("experts.section.model", value: "Model & Reasoning", comment: "Model and reasoning section")) {
                        DisclosureGroup("tools.ui.advanced") {
                            AppleExpertModelPicker(
                                selectedModelID: $configuration.modelID,
                                options: models.map { .init(id: IOSConversationGenerationOverride.modelKey(for: $0), displayName: $0.name) },
                                title: "room.model", defaultLabel: "experts.conversationModel",
                                unavailableLabel: { _ in String(localized: "experts.savedModelUnavailable") },
                                accessibilityIdentifier: "experts.model"
                            )
                            if let editing, configuration.hasSelectedModelOverride(in: editing.defaults), !removedModelOverrides.contains(configuration.modelID) {
                                Button("experts.useModelDefaults") { removedModelOverrides.insert(configuration.modelID) }
                                    .accessibilityIdentifier("experts.model.restoreDefaults")
                            }
                            AppleExpertReasoningPicker(
                                reasoningEffort: $configuration.reasoningEffort, efforts: reasoningEfforts,
                                supportsExpertReasoning: supportsExpertReasoning, title: ReasoningEffortPresentation.title,
                                automaticLabel: String(localized: "experts.reasoning.inherit"),
                                effortLabel: { ReasoningEffortPresentation.label($0) },
                                unavailableLabel: { String(format: NSLocalizedString("experts.reasoning.unavailable", value: "Unavailable · %@", comment: "Unavailable saved expert reasoning"), ReasoningEffortPresentation.label($0)) },
                                emptyCaption: String(localized: configuration.reasoningEffort == "automatic" ? "experts.reasoning.unknown" : "experts.reasoning.selectSupported"),
                                unsupportedCaption: String(localized: "experts.configuration.unsupported"),
                                accessibilityIdentifier: "experts.reasoning"
                            )
                        }
                        .disclosureGroupStyle(NolaRowDisclosureStyle(isPlain: true))
                    }
                    Section(NSLocalizedString("experts.section.role", value: "Template & System Prompt", comment: "Role and prompt section")) {
                        if !roles.isEmpty { quickRoleChipsRow }
                        AppleExpertEditablePromptEditor(
                            prompt: $configuration.systemPrompt,
                            title: NSLocalizedString("experts.prompt.title", value: "System Prompt (Editable)", comment: "Editable system prompt title"),
                            placeholder: NSLocalizedString("experts.prompt.placeholder", value: "Enter the expert's persona, guidelines, and output requirements, or tap a role chip above to prefill and customize…", comment: "Editable prompt placeholder"),
                            resetLabel: NSLocalizedString("experts.prompt.reset_template", value: "Reset to Template", comment: "Reset prompt to template"),
                            rolePrompt: selectedRole?.prompt, accessibilityIdentifier: "experts.prompt"
                        ).padding(.vertical, 4)
                        Button { showingTemplateLibrary = true } label: {
                            HStack {
                                Label(String(localized: "experts.manageTemplates"), systemImage: "doc.text")
                                    .foregroundStyle(DesignTokens.contentColor)
                                Spacer()
                                Image(systemName: "chevron.forward").font(.caption2.weight(.semibold)).foregroundStyle(.tertiary)
                            }.frame(minHeight: 44).contentShape(Rectangle())
                        }
                        .buttonStyle(.plain).accessibilityIdentifier("experts.templates.manage")
                    }
                    Section(NSLocalizedString("experts.section.tools", value: "Tool Suite & Subagent", comment: "Tools and subagent section")) {
                        AppleExpertToolsets(selection: $configuration.toolsetIDs) { try IOSApplicationRuntime.requireShared().listToolsets() }
                        DisclosureGroup("tools.ui.advanced") {
                            AppleExpertToolSuitePicker(
                                allowedTools: $configuration.allowedTools, roleTools: selectedRole?.toolPack.tools ?? [],
                                allDefaultSummary: NSLocalizedString("experts.tools.all_default", value: "Current: All default tools", comment: "All default tools"),
                                selectedSummary: { String(format: NSLocalizedString("experts.tools.selected_count", value: "%d tools selected", comment: "Selected tools count"), $0) },
                                resetAllLabel: NSLocalizedString("experts.tools.use_all", value: "Reset to all defaults", comment: "Reset to all default tools"),
                                loadRoleToolsLabel: NSLocalizedString("experts.tools.apply_role", value: "Load template tools", comment: "Load template tools"),
                                hintText: NSLocalizedString("experts.tools.hint", value: "When none are selected, all available tools are inherited automatically; when selected, only the chosen tool suite is enabled when invoked as a Subagent.", comment: "Tool suite hint"),
                                displayTitle: { $0.displayName() }, identifierPrefix: "experts.tool."
                            ).padding(.vertical, 4)
                        }
                        .disclosureGroupStyle(NolaRowDisclosureStyle(isPlain: true))
                        AppleExpertSubagentToggle(
                            isOn: $configuration.subagentCallable,
                            title: NSLocalizedString("experts.subagent.toggle", value: "Allow direct calls as Subagent", comment: "Callable as subagent toggle"),
                            caption: NSLocalizedString("experts.subagent.caption", value: "The main assistant can delegate complex tasks directly to this expert, inheriting its prompt and tool suite.", comment: "Callable as subagent caption"),
                            accessibilityIdentifier: "experts.subagent.callable"
                        )
                    }
                    if editing != nil { Section { archiveButton } }
                }
                .listRowBackground(DesignTokens.surfaceColor)
                .listRowSeparatorTint(DesignTokens.borderColor)
            }
            .nolaGroupedSurface()
            .disabled(isSaving)
            .scrollDismissesKeyboard(.immediately)
            .onChange(of: showDiscardConfirmation || showArchiveConfirmation) { _, showing in
                if showing { focus.wrappedValue = nil }
            }
            .navigationTitle(String(localized: editing == nil ? "room.create_agent" : "experts.edit.title"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button { requestEditorAction(.close) } label: {
                        Label(L10n.cancel, systemImage: "xmark").labelStyle(.iconOnly)
                    }
                    .disabled(isSaving).accessibilityIdentifier("experts.editor.cancel")
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button {
                        focus.wrappedValue = nil
                        saveAgentAsync()
                    } label: {
                        Label("common.save", systemImage: "checkmark").labelStyle(.iconOnly)
                    }
                    .disabled(isSaving || !editorIsDirty || agentName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    .accessibilityIdentifier("experts.save")
                }
            }
            .onChange(of: configuration.modelID) { _, _ in refreshReasoningEfforts() }
            .interactiveDismissDisabled(editorIsDirty || isSaving)
            .alert(Text("experts.manage"), isPresented: Binding(get: { editorError != nil }, set: { if !$0 { editorError = nil } })) {
                Button("common.ok") { editorError = nil }
            } message: {
                Text(editorError ?? "").accessibilityIdentifier("experts.editor.error")
            }
            .alert(NSLocalizedString("common.discard_changes", value: "Discard Changes?", comment: "Discard expert edit"), isPresented: $showDiscardConfirmation) {
                Button(NSLocalizedString("common.discard", value: "Discard", comment: "Discard expert edit"), role: .destructive) {
                    if let action = pendingEditorAction { performEditorAction(action) }
                    pendingEditorAction = nil
                }.accessibilityIdentifier("experts.discard")
                Button(L10n.cancel, role: .cancel) { pendingEditorAction = nil }.accessibilityIdentifier("experts.keepEditing")
            }
        }
    }

    private var quickRoleChipsRow: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(roles, id: \.id) { (role: AppleExpertRoleTemplate) in
                    let isSelected = configuration.templateID.caseInsensitiveCompare(role.id) == .orderedSame
                    Button {
                        configuration.templateID = role.id
                        if let matched = selectedRole {
                            AppleExpertDraftHelpers.applyRole(matched, locale: locale, configuration: &configuration, name: &agentName, description: &agentDescription)
                        }
                    } label: {
                        Text(role.localizedName(locale: locale))
                            .font(.caption.weight(isSelected ? .semibold : .medium))
                            .foregroundStyle(isSelected ? DesignTokens.choiceSelectedForegroundColor : DesignTokens.contentColor)
                            .padding(.horizontal, 12).padding(.vertical, 8)
                            .background(isSelected ? DesignTokens.choiceSelectedFillColor : DesignTokens.choiceFillColor, in: Capsule())
                            .overlay(Capsule().stroke(isSelected ? DesignTokens.choiceSelectedBorderColor(for: colorScheme) : DesignTokens.borderColor, lineWidth: 1))
                    }
                    .buttonStyle(.nolaTactileControl)
                }
            }
            .padding(.vertical, 4)
        }
    }

    private func openEditor(for agent: IOSPersistentAgent?) {
        perform { editorError = nil; try installEditor(agent); isShowingEditor = true }
    }

    private func openEditor(fromRole role: AppleExpertRoleTemplate) {
        perform {
            editorError = nil
            try installEditor(nil)
            AppleExpertDraftHelpers.applyRole(role, locale: locale, configuration: &configuration, name: &agentName, description: &agentDescription, forceMetadata: true)
            configuration.subagentCallable = true
            draftBubbleColor = role.identityColor; initialBubbleColor = role.identityColor
            isShowingEditor = true
        }
    }

    @ViewBuilder private var archiveButton: some View {
        if let editing {
            let active = editing.availability == "active"
            Button(role: active ? .destructive : nil) {
                if active { showArchiveConfirmation = true } else { requestEditorAction(.archive) }
            } label: {
                HStack {
                    Label(active ? String(localized: "experts.archive") : String(localized: "experts.restore"), systemImage: active ? "archivebox" : "arrow.uturn.backward")
                    Spacer()
                }
                .frame(minHeight: 44).contentShape(Rectangle())
            }
            .disabled(isSaving)
            .accessibilityIdentifier("experts.archive")
            .confirmationDialog(String(localized: "experts.archive"), isPresented: $showArchiveConfirmation, titleVisibility: .visible) {
                Button(String(localized: "experts.archive"), role: .destructive) { requestEditorAction(.archive) }
                Button(L10n.cancel, role: .cancel) {}
            }
        }
    }

    @MainActor
    private func reloadEditorDataAsync() async {
        error = nil
        let service = self.service, runtime = container.applicationRuntime
        do {
            let loaded = try await Task.detached(priority: .userInitiated) {
                let directory = try service.directory().agents
                let available = try ModelSelectionManager.availableModels(using: runtime).filter { !$0.isWebBackend }
                let catalog: AppleExpertRoleTemplateCatalog?
                let catalogError: String?
                do { catalog = try service.roleTemplates(); catalogError = nil }
                catch { catalog = nil; catalogError = String(localized: "experts.configuration.unsupported") }
                return (directory, available, catalog, catalogError)
            }.value
            guard !Task.isCancelled else { return }
            agents = loaded.0; models = loaded.1; roleCatalog = loaded.2
            IOSAgentRoomsCache.agents = loaded.0; IOSAgentRoomsCache.models = loaded.1; IOSAgentRoomsCache.roleCatalog = loaded.2
            if let catalogError = loaded.3 { self.error = catalogError }
            refreshReasoningEfforts()
        } catch {
            if !Task.isCancelled { self.error = error.localizedDescription }
        }
    }

    private func refreshReasoningEfforts() {
        guard supportsExpertReasoning else { reasoningEfforts = []; return }
        let targetModelID = configuration.modelID, runtime = container.applicationRuntime, availableModels = models, store = ModelParametersStore.shared
        Task { @MainActor in
            let efforts: [String] = await Task.detached(priority: .userInitiated) {
                let selected = targetModelID.isEmpty
                    ? (try? ModelSelectionManager.lastSelectedModel(using: runtime))
                    : availableModels.first { IOSConversationGenerationOverride.modelKey(for: $0) == targetModelID }
                guard let model = selected, !model.isWebBackend,
                      let snapshot = try? store.parameterSnapshot(for: model.id),
                      let values = try? store.reasoningEfforts(for: snapshot) else { return [] }
                return values.filter { $0 != "automatic" }
            }.value
            if configuration.modelID == targetModelID { reasoningEfforts = efforts }
        }
    }

    private func requestEditorAction(_ action: PendingEditorAction) {
        if editorIsDirty { pendingEditorAction = action; showDiscardConfirmation = true } else { performEditorAction(action) }
    }

    private func performEditorAction(_ action: PendingEditorAction) {
        switch action {
        case .edit(let agent): perform { try installEditor(agent) }
        case .close: editorError = nil; isShowingEditor = false
        case .archive:
            guard let editing, !isSaving else { return }
            let service = self.service, nextAvailability = editing.availability == "active" ? "archived" : "active"
            isSaving = true
            Task { @MainActor in
                defer { isSaving = false }
                do {
                    let updated = try await Task.detached(priority: .userInitiated) {
                        try service.updateAgent(editing, name: editing.name, description: editing.description, availability: nextAvailability, directory: service.directory()).agents
                    }.value
                    agents = updated; IOSAgentRoomsCache.agents = updated
                    try installEditor(updated.first { $0.id == editing.id })
                    editorError = nil
                } catch { self.editorError = error.localizedDescription }
            }
        }
    }

    private func installEditor(_ agent: IOSPersistentAgent?) throws {
        let next = try agent.map { try AppleExpertConfigurationDraft(defaults: $0.defaults) } ?? AppleExpertConfigurationDraft()
        editing = agent; configuration = next; removedModelOverrides = []
        agentName = agent?.name ?? ""; agentDescription = agent?.description ?? ""
        let color = agent?.identityColor ?? .blue
        draftBubbleColor = color; initialBubbleColor = color
        refreshReasoningEfforts()
    }

    private func perform(_ action: () throws -> Void) {
        do { try action(); error = nil } catch { self.error = error.localizedDescription }
    }

    private func saveAgentAsync() {
        guard !isSaving else { return }
        do {
            let nextDefaults = try AppleExpertEditorValidator.validateAndApply(
                configuration: configuration, originalDefaults: editing?.defaults ?? .object([:]),
                availableModelIDs: Set(models.map { IOSConversationGenerationOverride.modelKey(for: $0) }),
                supportsExpertReasoning: supportsExpertReasoning, supportedReasoningEfforts: { reasoningEfforts },
                isReadableTemplate: { templateID in
                    if selectedRole != nil { return true }
                    guard let id = UUID(uuidString: templateID), let promptService = container.promptTemplates else { return false }
                    _ = try promptService.requireReadableTemplate(id: id)
                    return true
                },
                removingModelOverrides: removedModelOverrides,
                unavailableModelMessage: String(localized: "room.select_model"),
                unavailableTemplateMessage: String(localized: "experts.templateUnavailable"),
                unsupportedReasoningMessage: String(localized: "experts.configuration.unsupported"),
                unavailableReasoningMessage: String(localized: "experts.reasoning.selectSupported")
            )
            let trimmedName = agentName.trimmingCharacters(in: .whitespacesAndNewlines)
            let trimmedDescription = agentDescription.trimmingCharacters(in: .whitespacesAndNewlines)
            let service = self.service, editingSnapshot = self.editing, targetID = editingSnapshot?.id ?? UUID().uuidString.lowercased(), color = draftBubbleColor
            isSaving = true
            Task { @MainActor in
                defer { isSaving = false }
                do {
                    let updated: [IOSPersistentAgent] = try await Task.detached(priority: .userInitiated) {
                        if let editingSnapshot {
                            return try service.updateAgent(editingSnapshot, name: trimmedName, description: trimmedDescription, color: color, availability: editingSnapshot.availability, directory: service.directory(), defaults: nextDefaults).agents
                        }
                        return try service.createAgent(id: targetID, name: trimmedName, description: trimmedDescription, color: color, defaults: nextDefaults, directory: service.directory()).agents
                    }.value
                    agents = updated; IOSAgentRoomsCache.agents = updated
                    let savedAgent = updated.first { $0.id == targetID }
                    try installEditor(savedAgent)
                    editorError = nil; isShowingEditor = false
                } catch { self.editorError = error.localizedDescription }
            }
        } catch { self.editorError = error.localizedDescription }
    }
}

typealias IOSBadgeFlowLayout = AppleBadgeFlowLayout

struct IOSHostExpertEditor: View {
    let source: ChatManager.ExpertRoomSource
    @EnvironmentObject private var container: ServiceContainer
    @Environment(\.dismiss) private var dismiss
    @Environment(\.locale) private var locale
    @State private var directory: IOSAgentDirectory?
    @State private var catalog: [AppleExpertExecutorOption] = []
    @State private var roles: [AppleExpertRoleTemplate] = []
    @State private var selectedID = ""
    @State private var createID = UUID().uuidString.lowercased()
    @State private var name = ""
    @State private var responsibilities = ""
    @State private var draft = AppleExpertConfigurationDraft()
    @State private var original: IOSPersistentAgent?
    @State private var busy = false
    @State private var error: String?

    private var dirty: Bool {
        guard directory != nil, let saved = try? AppleExpertConfigurationDraft(defaults: original?.defaults ?? .object([:])) else { return false }
        return draft != saved || name != (original?.name ?? "") || responsibilities != (original?.description ?? "")
    }

    var body: some View {
        NavigationStack {
            Form {
                Group {
                    if let error { Text(error).foregroundStyle(DesignTokens.dangerColor).accessibilityAddTraits(.isStaticText) }
                    if let directory {
                        Picker("chat.experts.title", selection: Binding(get: { selectedID }, set: { id in
                            do { try select(directory.agents.first { $0.id == id }) } catch { self.error = error.localizedDescription }
                        })) {
                            Text("room.create_agent").tag("")
                            ForEach(directory.agents) { Text($0.name).tag($0.id) }
                        }.disabled(dirty)
                        TextField("room.agent_name", text: $name)
                        TextField("room.agent_description", text: $responsibilities, axis: .vertical)
                        Picker("experts.template", selection: $draft.templateID) {
                            Text("experts.conversationTemplate").tag("")
                            ForEach(roles) { Text($0.localizedName(locale: locale)).tag($0.id) }
                            if !draft.templateID.isEmpty, !roles.contains(where: { $0.id == draft.templateID }) {
                                Text(verbatim: draft.templateID).tag(draft.templateID).disabled(true)
                            }
                        }
                        AppleExpertExecutorControls(selected: $draft.executor, catalog: catalog, executorLabel: "chat.execution_unit.choose", modelLabel: "room.model", defaultLabel: "model.parameters.reasoning_tier.automatic")
                        Button("experts.save") { Task { await save(using: directory) } }
                            .disabled(!dirty || name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                            .accessibilityIdentifier("experts.save")
                        if dirty { Button(L10n.cancel) { try? select(directory.agents.first { $0.id == selectedID }) } }
                    } else if error != nil {
                        Button("scheduled_actions.run_detail.section.retry") { Task { await load() } }
                    } else { ProgressView() }
                }
                .listRowBackground(DesignTokens.cardBackgroundColor).listRowSeparatorTint(DesignTokens.borderColor)
            }
            .nolaGroupedSurface().disabled(busy)
            .navigationTitle("chat.experts.title").navigationBarTitleDisplayMode(.inline)
            .interactiveDismissDisabled(busy || dirty)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button(L10n.cancel) { dismiss() }.disabled(busy) }
                ToolbarItem(placement: .confirmationAction) { Button("room.done") { dismiss() }.disabled(busy || dirty) }
            }
        }.task { await load() }
    }

    private func select(_ agent: IOSPersistentAgent?) throws {
        let next = try AppleExpertConfigurationDraft(defaults: agent?.defaults ?? .object([:]))
        if original?.id != agent?.id || agent == nil { createID = UUID().uuidString.lowercased() }
        original = agent; selectedID = agent?.id ?? ""; name = agent?.name ?? ""; responsibilities = agent?.description ?? ""; draft = next
    }

    private func read<T: Decodable>(_ command: [String: AgentCoreJSONValue]) async throws -> T {
        try checkSource()
        let response = try await source.provider.expertRooms(command: .object(command), expectedEpoch: source.epoch)
        try checkSource()
        return try AppleJSONCodec.decoder.decode(T.self, from: AppleJSONCodec.encoder.encode(response.result))
    }

    private func checkSource() throws {
        guard !Task.isCancelled, source.epoch != nil, source.owner == container.chatManager.currentConversationId,
              try container.chatManager.matchesExpertRoomSource(source) else { throw IOSApplicationRuntimeError.invalidResponse }
    }

    private func load() async {
        guard !busy else { return }
        busy = true; defer { busy = false }
        do {
            let definitions: IOSAgentDirectory = try await read(["type": .string("directory")])
            let templates: AppleExpertRoleTemplateCatalog = try await read(["type": .string("role_templates")])
            let settings = try await source.provider.hostAgentSettings()
            try checkSource()
            catalog = settings.execution_backends.filter { templates.features.externalExpertExecutors && $0.id != "nola" }.map { option in
                .init(id: option.id, name: option.display_name, available: option.availability == "available",
                      models: (option.models ?? []).map { .init(id: $0.id, display_name: $0.display_name, provider_id: $0.provider_id) })
            }
            roles = templates.templates; directory = definitions; error = nil
        } catch { self.error = error.localizedDescription }
    }

    private func save(using snapshot: IOSAgentDirectory) async {
        guard !busy else { return }
        busy = true; defer { busy = false }
        do {
            let id = original?.id ?? createID, trimmedName = name.trimmingCharacters(in: .whitespacesAndNewlines)
            let defaults = try draft.applying(to: original?.defaults ?? .object([:]))
            let input: [String: AgentCoreJSONValue] = [
                "id": .string(id), "name": .string(trimmedName), "description": .string(responsibilities), "defaults": defaults,
                "availability": .string(original?.availability ?? "active"),
                "expected_agent_revision": original.map { .signedInteger($0.revision) } ?? .null,
                "expected_directory_revision": snapshot.revision.map { .signedInteger($0) } ?? .null,
                "updated_at_ms": .signedInteger(Int64(Date().timeIntervalSince1970 * 1000))
            ]
            let updated: IOSAgentDirectory
            do { updated = try await read(["type": .string("configure_agent"), "input": .object(input)]) }
            catch {
                let failure = error
                let latest: IOSAgentDirectory = try await read(["type": .string("directory")])
                directory = latest
                guard let saved = latest.agents.first(where: { $0.id == id }), saved.revision > (original?.revision ?? 0),
                      saved.name == trimmedName, saved.description == responsibilities,
                      saved.defaults == defaults, saved.availability == (original?.availability ?? "active") else { throw failure }
                updated = latest
            }
            guard let saved = updated.agents.first(where: { $0.id == id }) else { throw IOSApplicationRuntimeError.invalidResponse }
            directory = updated; try select(saved); error = nil
        } catch { self.error = error.localizedDescription }
    }
}
