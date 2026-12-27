// SPDX-License-Identifier: Apache-2.0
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
    @AppStorage(AppleExpertAppearance.storageKey) private var appearanceData = Data()
    @State private var agents: [IOSPersistentAgent]
    @State private var editing: IOSPersistentAgent?
    @State private var isShowingEditor = false
    @State private var searchQuery = ""
    @State private var agentName = ""
    @State private var agentDescription = ""
    @State private var draftBubbleColor: AppleExpertBubbleColor = .blue
    @State private var initialBubbleColor: AppleExpertBubbleColor = .blue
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
    @FocusState private var focusedField: EditorField?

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
                    AppleExpertDirectorySearchBar(
                        query: $searchQuery,
                        placeholder: NSLocalizedString("experts.search.placeholder", value: "Search experts or role templates", comment: "Search experts placeholder"),
                        clearLabel: String(localized: "chat.history.search.clear"),
                        searchIdentifier: "experts.search", clearIdentifier: "experts.search.clear"
                    )
                }

                if !filteredRoles.isEmpty { starterRolesShelf }
                myExpertsSection
            }
            .padding(.horizontal, 16).padding(.vertical, 12)
        }
        .background(DesignTokens.backgroundColor.ignoresSafeArea())
        .scrollDismissesKeyboard(.immediately)
        .navigationTitle("experts.manage")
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
        .sheet(isPresented: $isShowingEditor, onDismiss: { editorError = nil }) { expertEditorSheet }
        .task { await reloadEditorDataAsync() }
    }

    private var starterRolesShelf: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text(NSLocalizedString("experts.starter_roles.title", value: "Quick Create · Featured Roles", comment: "Starter role templates section")).font(.footnote.weight(.semibold)).foregroundStyle(.secondary)
                Spacer()
                Text(NSLocalizedString("experts.starter_roles.hint", value: "Tap to use", comment: "One tap hint")).font(.caption2).foregroundStyle(.tertiary)
            }
            .padding(.horizontal, 2)

            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 10) {
                    ForEach(Array(filteredRoles.enumerated()), id: \.element.id) { index, role in
                        let roleName = role.localizedName(locale: locale)
                        let tint = AppleExpertBubbleColor.allCases[index % AppleExpertBubbleColor.allCases.count]
                        Button { openEditor(fromRole: role, suggestedColor: tint) } label: {
                            VStack(alignment: .leading, spacing: 8) {
                                HStack(spacing: 8) {
                                    Text(String(roleName.prefix(1)))
                                        .font(.subheadline.weight(.semibold)).foregroundStyle(.primary)
                                        .frame(width: 30, height: 30)
                                        .background(tint.fill(colorScheme), in: RoundedRectangle(cornerRadius: 9, style: .continuous))
                                        .overlay(RoundedRectangle(cornerRadius: 9, style: .continuous).stroke(DesignTokens.borderColor, lineWidth: 0.75))
                                    Text(roleName).font(.subheadline.weight(.semibold)).foregroundStyle(.primary).lineLimit(1)
                                    Spacer(minLength: 0)
                                    Image(systemName: "plus.circle.fill").font(.subheadline).foregroundStyle(DesignTokens.actionColor.opacity(0.85))
                                }
                                Text(role.localizedDescription(locale: locale)).font(.caption).foregroundStyle(.secondary).lineSpacing(2.5).lineLimit(2).multilineTextAlignment(.leading)
                                Spacer(minLength: 0)
                                if !role.toolPack.tools.isEmpty {
                                    Text(String(format: NSLocalizedString("experts.role.tools_count", value: "%d specialized tools", comment: "Role tool count"), role.toolPack.tools.count))
                                        .font(.caption2.weight(.medium)).foregroundStyle(.secondary)
                                        .padding(.horizontal, 8).padding(.vertical, 3)
                                        .background(DesignTokens.rowFillColor, in: Capsule())
                                }
                            }
                            .padding(14).frame(width: 196, height: 118, alignment: .topLeading)
                            .background(DesignTokens.surfaceColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
                        }
                        .buttonStyle(.plain)
                        .accessibilityIdentifier("experts.starter." + role.id)
                    }
                }
                .padding(.vertical, 2)
            }
        }
    }

    private var myExpertsSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("chat.experts.title").font(.footnote.weight(.semibold)).foregroundStyle(.secondary)
                Spacer()
                if !agents.isEmpty { badgePill("\(filteredAgents.count)") }
            }
            .padding(.horizontal, 2)

            if filteredAgents.isEmpty {
                VStack(spacing: 14) {
                    Image(systemName: trimmedSearch.isEmpty ? "person.2.badge.plus" : "magnifyingglass")
                        .font(.system(size: 30, weight: .light)).foregroundStyle(.secondary).padding(.top, 8)
                    Text(trimmedSearch.isEmpty
                         ? NSLocalizedString("experts.empty.title", value: "No custom experts yet", comment: "No experts yet title")
                         : NSLocalizedString("experts.empty.search", value: "No matching experts", comment: "No matching experts"))
                        .font(.headline).foregroundStyle(.primary)
                    Text(trimmedSearch.isEmpty
                         ? NSLocalizedString("experts.empty.subtitle", value: "Tap a role card above to create one quickly, or customize a model, prompt, and bubble color from scratch.", comment: "No experts subtitle")
                         : NSLocalizedString("experts.empty.search_hint", value: "Try a different keyword, or create a new expert.", comment: "No matching experts subtitle"))
                        .font(.footnote).foregroundStyle(.secondary).multilineTextAlignment(.center).padding(.horizontal, 12)
                    if trimmedSearch.isEmpty {
                        Button { openEditor(for: nil) } label: {
                            Label(String(localized: "room.create_agent"), systemImage: "plus")
                                .font(.subheadline.weight(.semibold)).frame(maxWidth: .infinity, minHeight: 44)
                        }
                        .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: DesignTokens.radius_md)).padding(.top, 4)
                    }
                }
                .padding(20).frame(maxWidth: .infinity)
                .background(DesignTokens.surfaceColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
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
        let bubble = AppleExpertAppearance.selected(appearanceData, agentID: agent.id)
        let draft = try? AppleExpertConfigurationDraft(defaults: agent.defaults)
        let roleName = draft.flatMap { cfg in roles.first { $0.id.caseInsensitiveCompare(cfg.templateID) == .orderedSame }?.localizedName(locale: locale) }
        let modelName = draft.flatMap { cfg -> String? in
            guard !cfg.modelID.isEmpty else { return nil }
            return models.first { IOSConversationGenerationOverride.modelKey(for: $0) == cfg.modelID }?.name
        }
        return Button { openEditor(for: agent) } label: {
            HStack(alignment: .center, spacing: 12) {
                Text(String(agent.name.trimmingCharacters(in: .whitespacesAndNewlines).prefix(1)).uppercased())
                    .font(.headline.weight(.semibold)).foregroundStyle(.primary).frame(width: 42, height: 42)
                    .background(bubble.fill(colorScheme), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).stroke(DesignTokens.borderColor, lineWidth: 0.75))

                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 6) {
                        Text(agent.name).font(.body.weight(.semibold)).foregroundStyle(.primary).lineLimit(1)
                        if agent.availability != "active" { badgePill(String(localized: "experts.archive")) }
                    }
                    if !agent.description.isEmpty {
                        Text(agent.description).font(.caption).foregroundStyle(.secondary).lineSpacing(2.5).lineLimit(2)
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
                Image(systemName: "chevron.right").font(.caption.weight(.semibold)).foregroundStyle(.tertiary)
            }
            .padding(.vertical, 8).frame(maxWidth: .infinity, minHeight: 60, alignment: .leading)
            .overlay(alignment: .bottom) { VStack { Divider() }.padding(.leading, 54) }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("experts.edit." + agent.id)
    }

    private var expertEditorSheet: some View {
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
                        TextField("room.agent_name", text: $agentName).focused($focusedField, equals: .name)
                            .submitLabel(.done).onSubmit { focusedField = nil }.accessibilityIdentifier("experts.name")
                        TextField("room.agent_description", text: $agentDescription, axis: .vertical)
                            .lineLimit(2...4).focused($focusedField, equals: .description).accessibilityIdentifier("experts.description")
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
                                Image(systemName: "chevron.right").font(.caption2.weight(.semibold)).foregroundStyle(.tertiary)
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
            .navigationTitle(String(localized: editing == nil ? "room.create_agent" : "experts.edit.title"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(L10n.cancel) { requestEditorAction(.close) }.disabled(isSaving).accessibilityIdentifier("experts.editor.cancel")
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("common.save") { saveAgentAsync() }
                        .disabled(isSaving || !editorIsDirty || agentName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                        .accessibilityIdentifier("experts.save")
                }
                if focusedField != nil {
                    ToolbarItem(placement: .keyboard) {
                        Button(L10n.done) { focusedField = nil }.accessibilityIdentifier("experts.keyboard.done")
                    }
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

    private func openEditor(fromRole role: AppleExpertRoleTemplate, suggestedColor: AppleExpertBubbleColor) {
        perform {
            editorError = nil
            try installEditor(nil)
            AppleExpertDraftHelpers.applyRole(role, locale: locale, configuration: &configuration, name: &agentName, description: &agentDescription, forceMetadata: true)
            configuration.subagentCallable = true
            draftBubbleColor = suggestedColor; initialBubbleColor = suggestedColor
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
        focusedField = nil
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
        let color = agent.map { AppleExpertAppearance.selected(appearanceData, agentID: $0.id) } ?? .blue
        draftBubbleColor = color; initialBubbleColor = color
        refreshReasoningEfforts()
    }

    private func perform(_ action: () throws -> Void) {
        do { try action(); error = nil } catch { self.error = error.localizedDescription }
    }

    private func saveAgentAsync() {
        guard !isSaving else { return }
        focusedField = nil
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
            let service = self.service, editingSnapshot = self.editing, targetID = editingSnapshot?.id ?? UUID().uuidString.lowercased()
            isSaving = true
            Task { @MainActor in
                defer { isSaving = false }
                do {
                    let updated: [IOSPersistentAgent] = try await Task.detached(priority: .userInitiated) {
                        if let editingSnapshot {
                            return try service.updateAgent(editingSnapshot, name: trimmedName, description: trimmedDescription, availability: editingSnapshot.availability, directory: service.directory(), defaults: nextDefaults).agents
                        }
                        return try service.createAgent(id: targetID, name: trimmedName, description: trimmedDescription, defaults: nextDefaults, directory: service.directory()).agents
                    }.value
                    agents = updated; IOSAgentRoomsCache.agents = updated
                    let savedAgent = updated.first { $0.id == targetID }
                    if let savedAgent, let nextAppearance = AppleExpertAppearance.saving(draftBubbleColor, agentID: savedAgent.id, in: appearanceData) {
                        appearanceData = nextAppearance
                    }
                    try installEditor(savedAgent)
                    editorError = nil; isShowingEditor = false
                } catch { self.editorError = error.localizedDescription }
            }
        } catch { self.editorError = error.localizedDescription }
    }
}

typealias IOSBadgeFlowLayout = AppleBadgeFlowLayout
typealias IOSExpertTimelineOrder = AppleExpertTimelineOrder

private struct IOSRoomUserScrollObserver: ViewModifier {
    let began: () -> Void
    let ended: () -> Void

    @ViewBuilder func body(content: Content) -> some View {
        if #available(iOS 18.0, *) {
            content.onScrollPhaseChange { _, phase in
                switch phase {
                case .tracking, .interacting: began()
                case .idle: ended()
                default: break
                }
            }
        } else {
            content.simultaneousGesture(DragGesture(minimumDistance: 4).onChanged { _ in began() }.onEnded { _ in ended() })
        }
    }
}

private struct IOSRoomGeometryPreference: PreferenceKey {
    static var defaultValue: [String: CGFloat] { [:] }
    static func reduce(value: inout [String: CGFloat], nextValue: () -> [String: CGFloat]) {
        value.merge(nextValue(), uniquingKeysWith: { _, new in new })
    }
}

struct IOSAgentRoomAvatar: View {
    let participant: IOSRoomParticipant
    @ScaledMetric(relativeTo: .caption) private var diameter: CGFloat = 32
    var body: some View {
        Text(String(participant.displayName.prefix(1))).font(.caption.weight(.medium)).foregroundStyle(.primary)
            .frame(width: diameter, height: diameter).background(Color.primary.opacity(0.06), in: Circle()).accessibilityHidden(true)
    }
}

struct IOSAgentRoomTimeline: View {
    @EnvironmentObject private var container: ServiceContainer
    @ObservedObject var workspace: IOSAgentRoomWorkspace
    var ordinaryMessages: [ChatMessage] = []
    var ordinaryMessageTimes: [UUID: Int64] = [:]
    var ordinaryConversationID: UUID?
    var showsOwnerControls = true
    var allowsLiveExecution = true
    var peerInputAuthors: [String: IOSExpertPeerInputAuthor] = [:]
    var peerExchanges: [AppleExpertPeerView] = []
    var loadOlderHistory: (@MainActor () async throws -> Void)? = nil
    @State private var isLoadingOlderHistory = false
    var association: IOSConversationRoomAssociation?
    var submissions: [IOSRoomSubmission] = []
    var pending: [IOSRoomSubmissionWorkspace.Pending] = []
    var onRetry: (IOSRoomSubmissionWorkspace.Pending) -> Void = { _ in }
    var onCancelPending: (String) -> Void = { _ in }
    @ObservedObject private var expertColors = IOSExpertColorPreferences.shared
    @ScaledMetric(relativeTo: .caption) private var expertIdentityWidth: CGFloat = 38
    @ScaledMetric(relativeTo: .caption) private var compactExpertIdentityWidth: CGFloat = 34
    @State private var timelineWidth: CGFloat = 390
    @Environment(\.colorScheme) private var colorScheme
    @State private var followsBottom = true
    @State private var userScrolling = false
    @State private var distanceFromBottom: CGFloat = 0
    @State private var error: String?

    private var compactExpertLayout: Bool { timelineWidth < 359 }
    private var identityWidth: CGFloat { compactExpertLayout ? compactExpertIdentityWidth : expertIdentityWidth }
    private var identityGap: CGFloat { compactExpertLayout ? 8 : 10 }
    private var timelineInset: CGFloat { compactExpertLayout ? 16 : 20 }
    private var expertGroupIsBusy: Bool { workspace.hasActiveRuns || submissions.contains { ["accepted", "selected", "executing"].contains($0.state) } }

    private struct TimelineItem: Identifiable {
        let id: String; let atMs: Int64; let row: IOSAgentRoomWorkspace.Row?; let receiptID: String?; var ordinary: ChatMessage? = nil
    }

    private var timeline: [TimelineItem] {
        let representedUsers = Set(submissions.compactMap { receipt -> String? in
            guard let context = receipt.contextConversationID, let execution = receipt.executionID else { return nil }
            return context + "/" + execution
        })
        let rows = workspace.rows.filter { row in
            if let association {
                guard row.message.role != .user else { return false }
                let matchesSubmission = submissions.contains {
                    IOSAgentRoomService.sender(for: $0, association: association)?.id == row.participant.id
                        && $0.executionID.map { $0 + ":assistant" } == row.projected.messageID
                }
                let matchesExchange = peerExchanges.contains {
                    $0.target.context_conversation_id == row.participant.contextConversationID
                        && row.projected.messageID == $0.exchangeID + ":assistant"
                }
                return matchesSubmission || matchesExchange
            }
            return row.message.role != .user || !representedUsers.contains(row.id)
        }.map { TimelineItem(id: $0.id, atMs: $0.projected.createdAtMs, row: $0, receiptID: nil) }
        let receipts = IOSRoomSubmissionWorkspace.timeline(
            receipts: submissions.filter { $0.input.parentMessageID == nil },
            pending: pending.filter { $0.input.parentMessageID == nil }
        ).map { TimelineItem(id: "submission/" + $0.id, atMs: $0.input.atMs, row: nil, receiptID: $0.id) }
        let ordinary = ordinaryMessages.map { TimelineItem(id: "ordinary/" + $0.id.uuidString, atMs: ordinaryMessageTimes[$0.id] ?? 0, row: nil, receiptID: nil, ordinary: $0) }
        if association != nil {
            return IOSExpertTimelineOrder.attach(
                ordinary: ordinary, replies: rows,
                ordinaryID: { $0.ordinary.map { $0.metadata["nola.canonicalMessageID"] ?? $0.id.uuidString } },
                parentID: { child in
                    guard let row = child.row else { return nil }
                    if let matched = submissions.first(where: { $0.contextConversationID == row.participant.contextConversationID && $0.executionID.map { $0 + ":assistant" } == row.projected.messageID })?.input.parentMessageID {
                        return matched
                    }
                    if let exchange = peerExchanges.first(where: { $0.target.context_conversation_id == row.participant.contextConversationID && row.projected.messageID == $0.exchangeID + ":assistant" }) {
                        return exchange.inReplyTo ?? submissions.first { $0.executionID == exchange.sourceRunID }?.input.parentMessageID ?? (exchange.sourceRunID + ":assistant")
                    }
                    return nil
                }
            ) + receipts
        }
        var result = rows
        for receipt in receipts {
            result.insert(receipt, at: result.firstIndex { $0.atMs > receipt.atMs } ?? result.endIndex)
        }
        return result
    }

    @MainActor private func resend(_ input: AppleMessageEditSubmission) async throws {
        let source = UUID(uuidString: input.sourceConversationID)
        let target = try await container.chatManager.sendEditedMessage(input)
        if container.chatManager.currentConversationId == source, target != source {
            NotificationCenter.default.post(name: .nolaOpenChatTab, object: target)
        }
    }

    private func startsSenderGroup(_ item: TimelineItem) -> Bool {
        guard let index = timeline.firstIndex(where: { $0.id == item.id }), index > 0,
              let previous = timeline[index - 1].row, let row = item.row else { return true }
        return previous.participant.id != row.participant.id || previous.message.role != row.message.role
    }

    var body: some View {
        VStack(spacing: 0) {
            ForEach(workspace.room?.room.participants ?? []) { participant in
                if let owner = UUID(uuidString: participant.contextConversationID), owner != ordinaryConversationID {
                    IOSPendingEditAction(owner: owner, ownerIsRunning: expertGroupIsBusy)
                }
            }
            if showsOwnerControls {
                ScrollView(.horizontal) {
                    HStack(spacing: 12) {
                        ForEach(workspace.room?.room.participants ?? []) { participant in
                            if let owner = UUID(uuidString: participant.contextConversationID),
                               let execution = container.chatManager.executionForConversation(owner) {
                                IOSAgentRoomMemberStatus(participant: participant, execution: execution, isHorizontalStrip: true)
                            }
                        }
                    }.padding(.horizontal, 16)
                }.fixedSize(horizontal: false, vertical: true)
            }
            if let error { Text(error).font(.caption).foregroundStyle(.red) }
            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 10) {
                        if workspace.hasOlderMessages {
                            Button("room.older_messages") {
                                let anchor = workspace.rows.first?.id
                                followsBottom = false
                                guard !isLoadingOlderHistory else { return }
                                isLoadingOlderHistory = true
                                Task { @MainActor in
                                    defer { isLoadingOlderHistory = false }
                                    do {
                                        if let loadOlderHistory { try await loadOlderHistory() } else { try workspace.loadOlder(container: container) }
                                        error = nil
                                        if let anchor { proxy.scrollTo(anchor, anchor: .top) }
                                    } catch { self.error = error.localizedDescription }
                                }
                            }.frame(minHeight: 44).disabled(isLoadingOlderHistory)
                        }
                        ForEach(timeline) { timelineItemView($0) }
                        Color.clear.frame(height: 1).id("room-bottom")
                    }
                    .padding(.horizontal, timelineInset).padding(.vertical, 12).frame(maxWidth: 720).frame(maxWidth: .infinity)
                    .background(GeometryReader { Color.clear.preference(key: IOSRoomGeometryPreference.self, value: ["bottom": $0.frame(in: .named("room-viewport")).maxY]) })
                }
                .accessibilityIdentifier("chat.expert.timeline")
                .coordinateSpace(name: "room-viewport")
                .clipped()
                .scrollDismissesKeyboard(.interactively)
                .background(GeometryReader { Color.clear.preference(key: IOSRoomGeometryPreference.self, value: ["height": $0.size.height, "width": $0.size.width]) })
                .onPreferenceChange(IOSRoomGeometryPreference.self) { geometry in
                    if let width = geometry["width"], width > 0, abs(timelineWidth - width) >= 1 {
                        DispatchQueue.main.async { timelineWidth = width }
                    }
                    guard let bottom = geometry["bottom"], let height = geometry["height"], height > 0 else { return }
                    let distance = max(0, bottom - height)
                    guard abs(distanceFromBottom - distance) >= 1 else { return }
                    DispatchQueue.main.async {
                        guard abs(distanceFromBottom - distance) >= 1 else { return }
                        distanceFromBottom = distance
                        if !userScrolling && distance <= 60 { followsBottom = true }
                    }
                }
                .modifier(IOSRoomUserScrollObserver(began: { userScrolling = true; followsBottom = false }, ended: { userScrolling = false; if distanceFromBottom <= 60 { followsBottom = true } }))
                .onAppear { proxy.scrollTo("room-bottom", anchor: .bottom) }
                .onChange(of: workspace.rows.map { "\($0.id):\($0.projected.revision):\($0.message.canonicalJournalCursor?.sequence ?? "")" }) { _, _ in
                    if followsBottom && !userScrolling { proxy.scrollTo("room-bottom", anchor: .bottom) }
                }
                .onChange(of: ordinaryMessages.map { $0.content + $0.thinking }) { _, _ in
                    if followsBottom && !userScrolling { proxy.scrollTo("room-bottom", anchor: .bottom) }
                }
                .onChange(of: submissions.map(\.id) + pending.map(\.id)) { _, _ in
                    if followsBottom && !userScrolling { proxy.scrollTo("room-bottom", anchor: .bottom) }
                }
                .overlay(alignment: .bottomTrailing) {
                    let showsJumpToLatest = !followsBottom && distanceFromBottom > 180
                    Group {
                        if showsJumpToLatest {
                            Button {
                                NolaHaptics.selection(); userScrolling = false; followsBottom = true
                                withAnimation(DesignTokens.responsiveAnimation) { proxy.scrollTo("room-bottom", anchor: .bottom) }
                            } label: {
                                Image(systemName: "chevron.down").font(.system(size: 14, weight: .semibold)).foregroundStyle(DesignTokens.contentColor)
                                    .frame(width: 44, height: 44).background(DesignTokens.elevatedColor, in: Circle())
                                    .overlay(Circle().strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75))
                            }
                            .buttonStyle(NolaPressableButtonStyle()).clipShape(Circle()).padding(12)
                            .accessibilityLabel(Text("room.latest")).accessibilityIdentifier("chat.scroll.latest")
                            .transition(.opacity.combined(with: .move(edge: .bottom)))
                        }
                    }
                    .animation(DesignTokens.responsiveAnimation, value: showsJumpToLatest)
                }
            }
        }
    }

    @ViewBuilder
    private func timelineItemView(_ item: TimelineItem) -> some View {
        if let ordinary = item.ordinary {
            if let id = ordinaryConversationID, let execution = container.chatManager.executionForConversation(id) {
                IOSOrdinaryExpertTimelineMessage(conversationID: id, message: ordinary, execution: execution, isLatestAssistant: ordinaryMessages.last?.id == ordinary.id, expertOwnerIsRunning: expertGroupIsBusy, onEditAndResend: resend)
            } else {
                ChatBubble(conversationID: ordinaryConversationID, message: ordinary, isLatestAssistant: false, isStreaming: ordinary.isCanonicalLive, isRetrieving: false, pendingHostPermissionRequest: nil, onHostPermissionDecision: { _, _ in }, ownerIsRunning: ordinary.isCanonicalLive || expertGroupIsBusy, onEditAndResend: resend)
            }
        } else if let row = item.row {
            if row.message.role == .user, let author = peerInputAuthors[row.projected.messageID] {
                IOSExpertPeerInputMessage(message: row.message, messageID: row.projected.messageID, author: author)
            } else {
                HStack(alignment: .top, spacing: identityGap) {
                    if row.message.role != .user {
                        AppleExpertIdentityColumn(name: row.participant.displayName, avatarSize: 30, columnWidth: identityWidth, showsSender: startsSenderGroup(item), nameIdentifier: "room.expert.name." + row.projected.messageID)
                    }
                    VStack(alignment: .leading, spacing: 4) {
                        if row.message.role == .user && startsSenderGroup(item) {
                            Text(String(format: String(localized: "room.sent_to"), row.participant.displayName))
                                .font(.caption).foregroundStyle(.secondary).frame(maxWidth: .infinity, alignment: .trailing)
                        }
                        let fill = expertColors.color(for: row.participant.agentID).fill(colorScheme)
                        if allowsLiveExecution, let owner = UUID(uuidString: row.participant.contextConversationID),
                           let execution = container.chatManager.executionForConversation(owner) {
                            IOSAgentRoomLiveMessage(
                                row: row, execution: execution, bubbleFill: fill,
                                isLatestAssistant: workspace.rows.last(where: { $0.participant.id == row.participant.id && $0.message.role == .assistant })?.id == row.id
                            )
                        } else {
                            let isRunning = row.projected.state == .running || row.projected.state == .pending
                            ChatBubble(conversationID: UUID(uuidString: row.participant.contextConversationID), message: row.message, isLatestAssistant: false, isStreaming: isRunning, isRetrieving: false, pendingHostPermissionRequest: nil, onHostPermissionDecision: { _, _ in }, assistantBubbleFill: fill, ownerIsRunning: isRunning, surfaceInteractionsEnabled: false)
                        }
                    }
                    .accessibilityElement(children: .contain)
                    .accessibilityIdentifier((row.message.role == .user ? "room.expert.user." : "room.expert.reply.") + row.projected.messageID)
                    .environment(\.iosExpertReplyAvailableWidth, max(24, min(720, timelineWidth) - timelineInset * 2 - identityWidth - identityGap))
                    .environment(\.iosCompactExpertReply, compactExpertLayout)
                }
            }
        } else if let id = item.receiptID {
            IOSRoomSubmissionRows(room: workspace.room, submissions: submissions.filter { $0.id == id }, pending: pending.filter { $0.id == id }, onRetry: onRetry, onCancelPending: onCancelPending)
        }
    }
}

private struct IOSAgentRoomMemberStatus: View {
    let participant: IOSRoomParticipant
    @ObservedObject var execution: ChatManager
    var showsIdentity = true
    var isHorizontalStrip = false
    @State private var expandedError = false
    @State private var permissionHeight: CGFloat? = nil

    private var permission: HostAgentPermissionRequest? {
        execution.pendingHostPermissionRequest ?? execution.localAgentPermissionRequest.map {
            HostAgentPermissionRequest(id: $0.presentationID, allowConversation: $0.allowConversation, toolName: $0.toolName, argsPreview: $0.scope ?? "", match: $0.scope ?? "*", reason: $0.presentationRationale, message: $0.presentationRationale, permissionInstructions: $0.permissionInstructions, suggestedPrefix: $0.suggestedPrefix)
        }
    }

    private var failure: String? {
        if let failure = execution.submissionFailure { return failure }
        if case .error(let message) = execution.processingState { return message }
        return execution.remoteRunObservationError
    }

    private var needsAttention: Bool {
        execution.processingState.blocksInput || failure != nil || execution.remoteRunNeedsResume
            || execution.pendingHostPermissionRequest != nil || execution.localAgentPermissionRequest != nil
            || execution.unknownEffectRecovery != nil || execution.unknownEffectRecoveryError != nil
            || execution.unknownEffectRecoveryChecking || execution.unknownEffectPendingConversationID != nil
    }

    var body: some View {
        if needsAttention {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    if showsIdentity {
                        IOSAgentRoomAvatar(participant: participant)
                        Text(participant.displayName).font(.caption.weight(.semibold))
                        if failure == nil { Text(execution.getStateDescription()).font(.caption).foregroundStyle(.secondary) }
                    }
                }
                if let failure {
                    DisclosureGroup(isExpanded: $expandedError) {
                        Text(failure).font(.caption).textSelection(.enabled).fixedSize(horizontal: false, vertical: true).frame(maxWidth: 260, alignment: .leading)
                    } label: {
                        Label(L10n.chatErrorUnknown, systemImage: "exclamationmark.triangle").font(.caption).foregroundStyle(.red)
                    }
                    .disclosureGroupStyle(NolaRowDisclosureStyle()).frame(minHeight: 44)
                    .accessibilityIdentifier("room.submission.error.\(participant.id)")
                }
                if execution.processingState.blocksInput {
                    Button("room.stop", role: .destructive) { execution.cancelCurrentGeneration() }.frame(minHeight: 44)
                }
                if let permission {
                    let card = HostPermissionDecisionCard(request: permission, onPermissionDecision: execution.permissionDecisionHandler(localRequest: execution.localAgentPermissionRequest, hostRequest: execution.pendingHostPermissionRequest))
                        .accessibilityElement(children: .contain)
                        .environment(\.submittingHostPermissionRequestID, execution.submittingHostPermissionRequestID)
                        .accessibilityIdentifier("room.permission." + participant.id)
                    if isHorizontalStrip {
                        ScrollView(.vertical) {
                            card.fixedSize(horizontal: false, vertical: true)
                                .onGeometryChange(for: CGFloat.self) { ceil($0.size.height) } action: { permissionHeight = $0 }
                        }
                        .scrollBounceBehavior(.basedOnSize).frame(maxWidth: 344).frame(maxHeight: min(permissionHeight ?? 420, 420))
                    } else {
                        card.frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
                if execution.remoteRunNeedsResume {
                    Button("room.resume") { execution.resumeObservedRemoteRun() }.frame(minHeight: 44)
                } else if execution.remoteRunObservationError != nil {
                    Button("room.resume") { execution.retryRemoteRunObservation() }.frame(minHeight: 44)
                }
                UnknownEffectRecoverySurface(manager: execution)
            }
            .padding(.vertical, 6)
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("room.member.activity.\(participant.id)")
        }
    }
}

private struct IOSAgentRoomLiveMessage: View {
    let row: IOSAgentRoomWorkspace.Row
    @ObservedObject var execution: ChatManager
    let bubbleFill: Color
    let isLatestAssistant: Bool

    var body: some View {
        ChatBubble(
            conversationID: UUID(uuidString: row.participant.contextConversationID), message: row.message,
            isLatestAssistant: isLatestAssistant, isStreaming: row.projected.state == .running || row.projected.state == .pending,
            isRetrieving: false, pendingHostPermissionRequest: nil,
            onHostPermissionDecision: execution.permissionDecisionHandler(localRequest: execution.localAgentPermissionRequest, hostRequest: execution.pendingHostPermissionRequest),
            assistantBubbleFill: bubbleFill, ownerIsRunning: execution.processingState.blocksInput, surfaceInteractionsEnabled: false
        )
        if isLatestAssistant {
            IOSAgentRoomMemberStatus(participant: row.participant, execution: execution, showsIdentity: false)
        }
    }
}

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
                    if let error { Text(error).foregroundStyle(.red).accessibilityAddTraits(.isStaticText) }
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
            .navigationTitle("experts.manage").navigationBarTitleDisplayMode(.inline)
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

struct IOSUnifiedExpertConversation: View {
    @EnvironmentObject private var container: ServiceContainer
    @ObservedObject var workspace: IOSAgentRoomWorkspace
    @ObservedObject var submission: IOSRoomSubmissionWorkspace
    let ordinaryMessages: [ChatMessage]
    let ordinaryMessageTimes: [UUID: Int64]
    let conversationID: UUID?

    private var receiptReadIdentity: [String] {
        [conversationID?.uuidString ?? "", submission.conversationAssociation?.roomID ?? ""] +
            ordinaryMessages.filter { $0.role == .user }.map { ($0.metadata["nola.canonicalMessageID"] ?? "") + ":" + ($0.metadata["nola.canonicalMessageRevision"] ?? "") }
    }

    var body: some View {
        let roomExchanges = workspace.room.flatMap { submission.peerExchanges[$0.room.id] } ?? []
        let peerAuthors: [String: IOSExpertPeerInputAuthor] = {
            guard let parent = conversationID?.uuidString, let room = workspace.room?.room else { return [:] }
            var merged: [String: IOSExpertPeerInputAuthor] = [:]
            for participant in room.participants {
                if let mapped = try? IOSExpertPeerInputAuthor.map(roomExchanges, ownerID: participant.contextConversationID, parentID: parent, roomID: room.id) {
                    merged.merge(mapped) { current, _ in current }
                }
            }
            return merged
        }()
        VStack(spacing: 0) {
            IOSAgentRoomTimeline(
                workspace: workspace, ordinaryMessages: ordinaryMessages, ordinaryMessageTimes: ordinaryMessageTimes,
                ordinaryConversationID: conversationID, showsOwnerControls: false,
                peerInputAuthors: peerAuthors, peerExchanges: roomExchanges, association: submission.conversationAssociation,
                submissions: workspace.room.flatMap { submission.submissions[$0.room.id] } ?? [],
                pending: workspace.room.flatMap { submission.pending[$0.room.id] } ?? [],
                onRetry: submission.retry, onCancelPending: submission.cancelPending
            )
            if let association = submission.conversationAssociation {
                ForEach(submission.pending[association.roomID] ?? []) { item in
                    if let failure = item.failure {
                        Text(failure).foregroundStyle(.red)
                        Button(NSLocalizedString("room.retry_expert_reply", value: "Retry expert reply", comment: "Retry failed expert reply")) { submission.retry(item) }.frame(minHeight: 44)
                    }
                }
            }
            ForEach(submission.recoverableExpertManifests.keys.sorted(), id: \.self) { messageID in
                if let manifest = submission.recoverableExpertManifests[messageID], manifest.input.conversation_id == conversationID?.uuidString {
                    AppleResumableExpertMessageCard(
                        previewText: manifest.input.text, errorMessage: submission.errors[manifest.input.room_id],
                        isResuming: submission.resumingExpertMessages.contains(messageID), resumeIdentifier: nil,
                        onResume: { Task { await submission.resumeCompleteExpertMessage(messageID) } }
                    ).frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal)
                }
            }
            if let error = submission.expertResumeError { Text(error).font(.caption).foregroundStyle(.red).padding(.horizontal) }
            ForEach(workspace.room?.room.participants ?? []) { participant in
                if !workspace.rows.contains(where: { $0.participant.id == participant.id && $0.message.role == .assistant }),
                   let id = UUID(uuidString: participant.contextConversationID),
                   let execution = container.chatManager.executionForConversation(id) {
                    IOSAgentRoomMemberStatus(participant: participant, execution: execution)
                }
            }
        }
        .task(id: receiptReadIdentity) {
            guard let conversationID else { return }
            await submission.refreshVisibleExpertReceipts(
                conversationID: conversationID.uuidString,
                messageIDs: ordinaryMessages.filter { $0.role == .user }.compactMap { $0.metadata["nola.canonicalMessageID"] }
            )
        }
    }
}

private struct IOSOrdinaryExpertTimelineMessage: View {
    let conversationID: UUID
    let message: ChatMessage
    @ObservedObject var execution: ChatManager
    let isLatestAssistant: Bool
    let expertOwnerIsRunning: Bool
    let onEditAndResend: (AppleMessageEditSubmission) async throws -> Void

    var body: some View {
        ChatBubble(
            conversationID: conversationID, message: message,
            isLatestAssistant: isLatestAssistant && message.role == .assistant,
            isStreaming: message.isCanonicalLive, isRetrieving: execution.retrievalInProgress,
            pendingHostPermissionRequest: nil,
            onHostPermissionDecision: execution.permissionDecisionHandler(localRequest: execution.localAgentPermissionRequest, hostRequest: execution.pendingHostPermissionRequest),
            ownerIsRunning: execution.processingState.blocksInput || expertOwnerIsRunning,
            onEditAndResend: onEditAndResend
        )
    }
}
