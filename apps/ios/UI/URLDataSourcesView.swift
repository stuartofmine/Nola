// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI
import UIKit
import UniformTypeIdentifiers

struct AddURLDataSourceSheet: View {
    private struct IMAPProviderPreset: Identifiable {
        let id, label, host, mailbox: String
        static let all: [IMAPProviderPreset] = [
            .init(id: "gmail", label: "Gmail", host: "imap.gmail.com:993", mailbox: "INBOX"),
            .init(id: "outlook", label: "Outlook", host: "outlook.office365.com:993", mailbox: "INBOX"),
            .init(id: "icloud", label: "iCloud", host: "imap.mail.me.com:993", mailbox: "INBOX"),
            .init(id: "qq", label: "QQ", host: "imap.qq.com:993", mailbox: "INBOX"),
            .init(id: "163", label: "163", host: "imap.163.com:993", mailbox: "INBOX")
        ]
    }

    @EnvironmentObject var container: ServiceContainer
    @Environment(\.dismiss) var dismiss
    @Environment(\.colorScheme) private var colorScheme
    var existingSource: URLDataSource?
    var onSaved: ((URLDataSource) -> Void)? = nil

    private enum EditorField { case name, url, imapUsername, imapMailbox, imapPassword }
    @FocusState private var focusedField: EditorField?
    @State private var name: String
    @State private var url: String
    @State private var imapUsername: String
    @State private var imapMailbox: String
    @State private var imapAppPassword = ""
    @State private var hasSavedImapPassword: Bool
    @State private var selectedFormat: URLDataFormat? = nil
    @State private var selectedKind: DataSourceKind
    @State private var detectedFormat: URLDataFormat?
    @State private var showLocalImporter = false
    @State private var localImporterKind: DataSourceKind = .file
    @State private var pickedLocalURL: URL? = nil
    @State private var pickedSecurityBookmarkData: Data? = nil
    @State private var isValidating = false
    @State private var validationTask: Task<Void, Never>?
    @State private var isSaving = false
    private struct ReadSettings: Equatable {
        let address: String
        let kind: DataSourceKind
        let format: URLDataFormat?
    }
    @State private var validatedSettings: ReadSettings?
    @State private var validationResult: ValidationResult?
    @State private var errorMessage: String?
    @State private var previewEvents: [RawEvent] = []
    @State private var sourceDescriptionText: String
    @State private var sourceID: UUID
    @State private var accessPolicy: URLDataSourceAccessPolicy
    @State private var initialEditorSnapshot = ""
    @State private var validationRevision = 0
    @State private var showsDiscardConfirmation = false

    init(existingSource: URLDataSource? = nil, onSaved: ((URLDataSource) -> Void)? = nil) {
        self.existingSource = existingSource
        self.onSaved = onSaved
        let mailbox = (existingSource?.imapMailbox ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let savedSecret = existingSource.flatMap {
            $0.kind == .imap ? KeychainService.read(service: URLDataSource.imapService, account: $0.imapAccount) : nil
        }
        _name = State(initialValue: existingSource?.name ?? "")
        _url = State(initialValue: existingSource?.url ?? "")
        _imapUsername = State(initialValue: existingSource?.imapUsername ?? "")
        _imapMailbox = State(initialValue: mailbox.isEmpty ? "INBOX" : mailbox)
        _hasSavedImapPassword = State(initialValue: savedSecret?.isEmpty == false)
        _detectedFormat = State(initialValue: existingSource?.format)
        _selectedKind = State(initialValue: existingSource?.kind ?? .website)
        _sourceDescriptionText = State(initialValue: existingSource?.sourceDescription ?? "")
        _sourceID = State(initialValue: existingSource?.id ?? UUID())
        _accessPolicy = State(initialValue: existingSource?.accessPolicy ?? .conversationOptIn)
    }

    private var isEditMode: Bool { existingSource != nil }
    private var trimmedURL: String { url.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var readSettings: ReadSettings { ReadSettings(address: trimmedURL, kind: selectedKind, format: selectedFormat) }
    private var matchesSavedSettings: Bool {
        guard let existingSource else { return false }
        return existingSource.url == trimmedURL && existingSource.kind == selectedKind &&
            (selectedFormat == nil || selectedFormat == existingSource.format)
    }

    private var navTitle: String {
        NSLocalizedString(isEditMode ? "editor.edit" : "editor.add", tableName: "CanonicalDataSourceEditor", value: isEditMode ? "Edit data source" : "Add data source", comment: "Data source editor title")
    }
    private var actionButtonLabel: String { isEditMode ? L10n.urlSourcesSaveLabel : L10n.urlSourcesAddLabel }

    private var selectableKinds: [DataSourceKind] {
        var kinds: [DataSourceKind] = [.website, .webSearch, .api, .rss]
        if selectedKind == .feed { kinds.append(.feed) }
        kinds.append(contentsOf: [.calendarFeed, .file, .folder, .sqlite, .git, .imap, .custom])
        return kinds
    }

    @ViewBuilder
    private var sourceFields: some View {
        Section {
            Picker(NSLocalizedString("url_sources.form.source_kind", comment: "Source type"), selection: $selectedKind) {
                ForEach(selectableKinds, id: \.self) { kind in Text(kind.displayName).tag(kind) }
            }
            .pickerStyle(.menu)
            .accessibilityIdentifier("data.center.editor.kind")

            if selectedKind == .imap { imapProviderPresetBar }

            VStack(alignment: .leading, spacing: 6) {
                Text(L10n.commonName).font(.subheadline.weight(.medium))
                TextField(L10n.commonName, text: $name, prompt: Text("sources.editor.name_hint"))
                    .focused($focusedField, equals: .name)
                    .submitLabel(.next)
                    .onSubmit { focusedField = .url }
                    .accessibilityIdentifier("data.center.editor.name")
            }

            if selectedKind.isLocalPathKind {
                Button { localImporterKind = selectedKind; showLocalImporter = true } label: {
                    Label(
                        selectedKind.usesLocalFolderImporter
                            ? NSLocalizedString("url_sources.form.pick_folder", comment: "Choose folder")
                            : NSLocalizedString("url_sources.form.pick_file", comment: "Choose file"),
                        systemImage: selectedKind.iconSystemName
                    )
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .contentShape(Rectangle())
                }
            }
            VStack(alignment: .leading, spacing: 6) {
                Text("sources.editor.address").font(.subheadline.weight(.medium))
                TextField("sources.editor.address", text: $url, prompt: Text(verbatim: locationExample))
                    .focused($focusedField, equals: .url)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .keyboardType((selectedKind.isLocalPathKind || selectedKind == .imap) ? .default : .URL)
                    .submitLabel(.done)
                    .onSubmit { focusedField = nil }
                    .accessibilityIdentifier("data.center.editor.url")
            }

            if selectedKind == .imap {
                imapCredentialFields
                imapSecurityShieldBanner
            } else if selectedKind.isLocalPathKind {
                Text("url_sources.form.local_file_note").font(.subheadline).fixedSize(horizontal: false, vertical: true)
            } else {
                VStack(alignment: .leading, spacing: 6) {
                    Picker(L10n.urlSourcesDataTypeTitle, selection: $selectedFormat) {
                        Text(L10n.urlSourcesFormatAutoDetect).tag(nil as URLDataFormat?)
                        Text(L10n.urlSourcesFormatHTML).tag(URLDataFormat.html as URLDataFormat?)
                        Text(L10n.urlSourcesFormatRSS).tag(URLDataFormat.rss as URLDataFormat?)
                        Text(L10n.urlSourcesFormatJSON).tag(URLDataFormat.json as URLDataFormat?)
                        Text(L10n.urlSourcesFormatiCalendar).tag(URLDataFormat.icalendar as URLDataFormat?)
                    }
                    .pickerStyle(.menu)
                    .accessibilityIdentifier("data.center.editor.format")
                    if selectedFormat == nil, let fmt = detectedFormat {
                        Label(String(format: L10n.urlSourcesDetectedFormat, fmt.rawValue.uppercased()),
                              systemImage: "checkmark.circle")
                            .font(.subheadline)
                    }
                }
            }
        }
    }

    private var locationExample: String {
        if selectedKind == .website { return "https://example.com" }
        if selectedKind.isLocalPathKind { return "file:///…" }
        return selectedKind.locationPlaceholder
    }

    private var accessFields: some View {
        Section {
            VStack(alignment: .leading, spacing: 8) {
                Picker(NSLocalizedString("data_source.policy.title", comment: "Default access"), selection: $accessPolicy) {
                    ForEach(URLDataSourceAccessPolicy.allCases) { policy in Text(policy.displayName).tag(policy) }
                }
                .pickerStyle(.menu)
                .accessibilityIdentifier("data.center.editor.policy")
                Text(accessPolicy.summaryText)
                    .font(.subheadline)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("data.center.editor.policy.summary")
            }
        }
    }

    private var validationFields: some View {
        Section {
            Button(action: validate) {
                HStack(spacing: 10) {
                    if isValidating { ProgressView(); Text(L10n.urlSourcesValidating) }
                    else {
                        Image(systemName: "checkmark.shield")
                        Text(NSLocalizedString("editor.validate", tableName: "CanonicalDataSourceEditor", value: "Validate source", comment: "Validate file or network source"))
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
            }
            .disabled(trimmedURL.isEmpty || isValidating)
            .accessibilityIdentifier("data.center.editor.validate")

            if let result = validationResult {
                switch result {
                case .success(let count, _):
                    Label(String(format: L10n.urlSourcesValidateSuccess, count), systemImage: "checkmark.circle.fill")
                        .foregroundStyle(DesignTokens.successColor)
                        .font(.subheadline.weight(.medium))
                        .accessibilityIdentifier("data.center.editor.verified")
                case .failure(let message):
                    Label {
                        Text(verbatim: message).foregroundStyle(.primary)
                    } icon: {
                        Image(systemName: "exclamationmark.circle.fill").foregroundStyle(DesignTokens.dangerColor)
                    }
                    .font(.subheadline)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel(Text(verbatim: message))
                    .accessibilityIdentifier("data.center.editor.validation.error")
                }
            }
            if let contract = displayedContract {
                DisclosureGroup {
                    VStack(alignment: .leading, spacing: 8) {
                        Text(contract.readerDescription).font(.subheadline.monospaced()).textSelection(.enabled)
                        Text(contract.schemaFields.joined(separator: " · "))
                        Text(contract.redactedSample)
                        Text(String(format: NSLocalizedString("data_source.contract.summary", comment: "Record count and freshness"), contract.recordCount, contract.maximumAgeMinutes))
                            .foregroundStyle(.secondary)
                            .monospacedDigit()
                    }
                    .font(.subheadline)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.vertical, 4)
                } label: {
                    Text("sources.editor.contract_details").font(.subheadline.weight(.medium))
                }
                .disclosureGroupStyle(NolaRowDisclosureStyle(toggleIdentifier: "data.center.editor.contract"))
            }
        } footer: {
            if !canAdd && !isValidating && validationResult?.isSuccess != false {
                let hint = selectedKind.isLocalPathKind && trimmedURL.isEmpty
                    ? Text("sources.editor.file_hint")
                    : Text("sources.editor.verify_first")
                hint
                    .font(.subheadline)
                    .foregroundStyle(.primary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    var body: some View {
        NavigationStack {
            Form {
                Group {
                    if let error = errorMessage {
                        Section {
                            Text(error).foregroundColor(DesignTokens.dangerColor).font(.callout).accessibilityIdentifier("data.center.editor.error")
                        }
                    }
                    sourceFields
                    accessFields
                    if selectedKind != .imap { validationFields }

                    if selectedKind == .folder && displayedContract?.validationState == .verifiedEmpty {
                        Text("sources.folder.empty").foregroundStyle(.secondary)
                    }
                    if displayedContract != nil && (!previewEvents.isEmpty || !sourceDescriptionText.isEmpty) {
                        Section(header: Text(NSLocalizedString("url_sources.preview.title", value: "Verified preview", comment: "Validated data source preview title"))) {
                            if !sourceDescriptionText.isEmpty { Text(sourceDescriptionText).font(.subheadline) }
                            ForEach(Array(previewEvents.prefix(5).enumerated()), id: \.offset) { _, ev in
                                VStack(alignment: .leading, spacing: 4) {
                                    Text(ev.title).font(.subheadline)
                                    if let notes = ev.notes { Text(notes).font(.subheadline).foregroundStyle(.secondary).lineLimit(2) }
                                }
                            }
                        }
                    }
                }
                .listRowBackground(DesignTokens.cardBackgroundColor)
                .listRowSeparatorTint(DesignTokens.borderColor)
            }
            .nolaGroupedSurface()
            .navigationTitle(navTitle)
            .disabled(isSaving || isValidating)
            .accessibilityIdentifier("data.center.editor")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(L10n.cancel, action: requestDismiss).accessibilityIdentifier("data.center.editor.cancel").disabled(isSaving)
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(action: onSaveTapped) {
                        if isSaving { ProgressView().accessibilityLabel(actionButtonLabel) } else { Text(actionButtonLabel) }
                    }
                    .disabled(!canAdd || isSaving || isValidating).accessibilityIdentifier("data.center.editor.save")
                }
            }
            .onAppear { if initialEditorSnapshot.isEmpty { initialEditorSnapshot = editorSnapshot } }
            .onChange(of: imapUsername) { _, _ in imapAppPassword = "" }
            .onChange(of: url) { _, newValue in
                imapAppPassword = ""
                if newValue.trimmingCharacters(in: .whitespacesAndNewlines) != pickedLocalURL?.absoluteString {
                    pickedLocalURL = nil
                    pickedSecurityBookmarkData = nil
                }
            }
            .onChange(of: selectedKind) { oldKind, newKind in
                imapAppPassword = ""
                guard !isValidating, validatedSettings != readSettings else { return }
                if oldKind.isLocalPathKind || oldKind == .rss || newKind.isLocalPathKind { selectedFormat = nil }
                if newKind == .rss, selectedFormat == nil { selectedFormat = .rss }
            }
            .onChange(of: readSettings) { _, current in
                // Import starts a read in the same update. Detection may also
                // refine a website into a feed or an API after that read.
                guard !isValidating, validatedSettings != current else { return }
                validatedSettings = nil
                validationResult = nil
                previewEvents = []
                detectedFormat = matchesSavedSettings ? existingSource?.format : nil
                sourceDescriptionText = matchesSavedSettings ? existingSource?.sourceDescription ?? "" : ""
                errorMessage = nil
            }
            .interactiveDismissDisabled(isDirty || isValidating || isSaving)
            .onDisappear { validationTask?.cancel() }
            .alert(NSLocalizedString("url_sources.discard.title", value: "Discard changes?", comment: "Discard data source changes title"), isPresented: $showsDiscardConfirmation) {
                Button(String(localized: "model.setup.keep_editing"), role: .cancel) {}
                Button(NSLocalizedString("url_sources.discard.confirm", value: "Discard", comment: "Discard data source changes"), role: .destructive) { dismiss() }
            } message: {
                Text(NSLocalizedString("url_sources.discard.message", value: "Unsaved changes to this data source will be lost.", comment: "Discard data source changes message"))
            }
        }
        .fileImporter(isPresented: $showLocalImporter, allowedContentTypes: localImporterKind.usesLocalFolderImporter ? [.folder] : [.item], allowsMultipleSelection: false) {
            importLocalSource($0, kind: localImporterKind)
        }
    }

    private var imapProviderPresetBar: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(NSLocalizedString("editor.imap.presets", tableName: "CanonicalDataSourceEditor", value: "Quick presets", comment: "IMAP quick provider presets label"))
                .font(.subheadline.weight(.medium)).foregroundStyle(.primary)
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(IMAPProviderPreset.all) { preset in
                        let isSelected = url.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == preset.host.lowercased()
                        Button {
                            if name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { name = preset.label }
                            url = preset.host; imapMailbox = preset.mailbox
                        } label: {
                            HStack(spacing: 5) {
                                Image(systemName: "envelope.fill").font(.caption2.weight(.semibold))
                                Text(preset.label).font(.subheadline.weight(.medium))
                            }
                            .foregroundColor(isSelected ? DesignTokens.choiceSelectedForegroundColor : DesignTokens.contentColor)
                            .padding(.horizontal, 12).padding(.vertical, 7)
                            .background(isSelected ? DesignTokens.choiceSelectedFillColor : DesignTokens.choiceFillColor, in: Capsule())
                            .overlay { Capsule().strokeBorder(isSelected ? DesignTokens.choiceSelectedBorderColor(for: colorScheme) : DesignTokens.borderColor, lineWidth: 1) }
                        }
                        .buttonStyle(.plain)
                        .accessibilityIdentifier("data.center.editor.imap.preset.\(preset.id)")
                    }
                }
                .padding(.vertical, 2)
            }
        }
        .padding(.vertical, 4)
    }

    @ViewBuilder
    private var imapCredentialFields: some View {
        TextField(
            NSLocalizedString("editor.imap.username", tableName: "CanonicalDataSourceEditor", value: "Email address", comment: "IMAP email address field"),
            text: $imapUsername,
            prompt: Text(NSLocalizedString("editor.imap.username_placeholder", tableName: "CanonicalDataSourceEditor", value: "you@gmail.com", comment: "IMAP email address placeholder"))
        )
        .focused($focusedField, equals: .imapUsername).keyboardType(.emailAddress).textContentType(.emailAddress)
        .textInputAutocapitalization(.never).autocorrectionDisabled().accessibilityIdentifier("data.center.editor.imap.username")

        TextField(
            NSLocalizedString("editor.imap.mailbox", tableName: "CanonicalDataSourceEditor", value: "Mailbox / Label", comment: "IMAP mailbox or label field"),
            text: $imapMailbox, prompt: Text(verbatim: "INBOX")
        )
        .focused($focusedField, equals: .imapMailbox).textInputAutocapitalization(.never).autocorrectionDisabled()
        .accessibilityIdentifier("data.center.editor.imap.mailbox")

        SecureField(
            canReuseImapPassword
                ? NSLocalizedString("editor.imap.password_saved", tableName: "CanonicalDataSourceEditor", value: "Saved in encrypted Vault (leave blank to keep)", comment: "IMAP saved password placeholder")
                : NSLocalizedString("editor.imap.password", tableName: "CanonicalDataSourceEditor", value: "App password (stored in Vault)", comment: "IMAP app password field"),
            text: $imapAppPassword
        )
        .focused($focusedField, equals: .imapPassword).textContentType(.password)
        .textInputAutocapitalization(.never).autocorrectionDisabled().accessibilityIdentifier("data.center.editor.imap.password")
    }

    private var imapSecurityShieldBanner: some View {
        let shape = RoundedRectangle(cornerRadius: DesignTokens.radius_control, style: .continuous)
        return HStack(alignment: .top, spacing: 10) {
            Image(systemName: "checkmark.shield.fill").font(.system(size: 18, weight: .semibold)).foregroundColor(DesignTokens.successColor).padding(.top, 1)
            VStack(alignment: .leading, spacing: 4) {
                Text(NSLocalizedString("editor.imap.security_title", tableName: "CanonicalDataSourceEditor", value: "Read-only & Vault-protected", comment: "IMAP security banner title"))
                    .font(.subheadline.weight(.semibold)).foregroundStyle(.primary)
                Text(NSLocalizedString("editor.imap.security_body", tableName: "CanonicalDataSourceEditor", value: "Connects via read-only IMAP. App passwords are stored in the encrypted local Vault, and OTP verification codes or password-reset links are automatically redacted before reaching AI.", comment: "IMAP security banner body"))
                    .font(.subheadline).foregroundStyle(.primary).fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(10).frame(maxWidth: .infinity, alignment: .leading)
        .background(DesignTokens.successColor.opacity(colorScheme == .dark ? 0.14 : 0.08), in: shape)
        .overlay { shape.strokeBorder(DesignTokens.successColor.opacity(colorScheme == .dark ? 0.30 : 0.22), lineWidth: 1) }
        .padding(.vertical, 4).accessibilityIdentifier("data.center.editor.imap.security_banner")
    }

    private func onSaveTapped() {
        guard canAdd, !isValidating, !isSaving else { return }
        guard let fetcher = container.urlFetcher else {
            errorMessage = NSLocalizedString("data_sources.inline.unavailable.message", comment: "Data source service unavailable")
            return
        }
        let trimmedName = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let fmt = selectedKind == .imap ? .dataSource : (selectedFormat ?? detectedFormat ?? existingSource?.format ?? .html)
        var source: URLDataSource
        if var existing = existingSource {
            existing.name = trimmedName; existing.url = trimmedURL; existing.format = fmt; existing.kind = selectedKind
            source = existing
        } else {
            let limit = ClientConfig.shared.effectiveURLLimit()
            guard fetcher.sources.count < limit else {
                errorMessage = L10n.urlSourcesMaxLimitReached.localized("\(limit)")
                return
            }
            source = URLDataSource(id: sourceID, url: trimmedURL, format: fmt, kind: selectedKind, name: trimmedName)
        }
        source.sourceDescription = sourceDescriptionText.isEmpty ? nil : sourceDescriptionText
        source.accessPolicy = accessPolicy
        source.validationContract = displayedContract
        source.securityBookmarkData = makeSecurityScopedBookmarkIfNeeded()
        if selectedKind == .imap {
            source.imapUsername = imapUsername.trimmingCharacters(in: .whitespacesAndNewlines)
            let mailbox = imapMailbox.trimmingCharacters(in: .whitespacesAndNewlines)
            source.imapMailbox = mailbox.isEmpty ? "INBOX" : mailbox
        }
        isSaving = true; errorMessage = nil
        let password = imapAppPassword.trimmingCharacters(in: .whitespacesAndNewlines)
        Task { @MainActor in
            defer { isSaving = false }
            do {
                let committed = try await fetcher.saveSource(source, imapPassword: password)
                container.scheduler.scheduleNextRefresh()
                onSaved?(committed)
                dismiss()
            } catch { errorMessage = error.localizedDescription }
        }
    }

    private var editorSnapshot: String {
        [
            name.trimmingCharacters(in: .whitespacesAndNewlines), url.trimmingCharacters(in: .whitespacesAndNewlines),
            imapUsername.trimmingCharacters(in: .whitespacesAndNewlines), imapMailbox.trimmingCharacters(in: .whitespacesAndNewlines),
            imapAppPassword.isEmpty ? "0" : "1", selectedFormat?.rawValue ?? "auto",
            String(describing: selectedKind), String(describing: accessPolicy), String(validationRevision)
        ].joined(separator: "\u{1F}")
    }

    private var isDirty: Bool { !initialEditorSnapshot.isEmpty && editorSnapshot != initialEditorSnapshot }

    private func requestDismiss() {
        focusedField = nil; validationTask?.cancel(); isValidating = false
        if isDirty { showsDiscardConfirmation = true } else { dismiss() }
    }

    private var displayedContract: URLDataSourceValidationContract? {
        guard !isValidating else { return nil }
        if case .success(_, let contract) = validationResult, validatedSettings == readSettings { return contract }
        return validationResult == nil && matchesSavedSettings ? existingSource?.validationContract : nil
    }

    private var canReuseImapPassword: Bool {
        hasSavedImapPassword && existingSource?.matchesIMAPLogin(server: url, username: imapUsername) == true
    }

    private var canAdd: Bool {
        guard !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              !url.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return false }
        if selectedKind == .imap {
            guard !imapUsername.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return false }
            return !imapAppPassword.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || canReuseImapPassword
        }
        if validationResult == nil { return matchesSavedSettings }
        return validatedSettings == readSettings && validationResult?.isSuccess == true
    }

    private func validate() {
        guard !isSaving, !trimmedURL.isEmpty else { return }
        guard let fetcher = container.urlFetcher else {
            errorMessage = NSLocalizedString("data_sources.inline.unavailable.message", comment: "Data source service unavailable")
            return
        }
        focusedField = nil
        validationTask?.cancel()
        isValidating = true
        validationResult = nil
        validatedSettings = nil
        errorMessage = nil
        previewEvents = []
        let settings = readSettings
        var draft = URLDataSource(id: sourceID, url: trimmedURL, format: selectedFormat ?? .html, kind: selectedKind, name: name)
        draft.accessPolicy = accessPolicy
        draft.securityBookmarkData = makeSecurityScopedBookmarkIfNeeded()
        validationTask = Task { @MainActor in
            defer { if !Task.isCancelled { isValidating = false } }
            do {
                let reading = try await fetcher.validateDraft(draft, preferredFormat: settings.format)
                guard !Task.isCancelled, settings == readSettings else { return }
                selectedKind = reading.kind
                detectedFormat = reading.format
                validatedSettings = ReadSettings(address: settings.address, kind: reading.kind, format: settings.format)
                previewEvents = reading.preview
                sourceDescriptionText = reading.description ?? ""
                validationResult = reading.result
                validationRevision += 1
            } catch {
                guard !Task.isCancelled, settings == readSettings else { return }
                detectedFormat = nil
                validationResult = .failure(message: error.localizedDescription)
            }
        }
    }

    private func importLocalSource(_ result: Result<[URL], Error>, kind: DataSourceKind) {
        do {
            guard let selectedURL = try result.get().first else { return }
            pickedLocalURL = selectedURL
            pickedSecurityBookmarkData = Self.bookmarkData(for: selectedURL)
            selectedKind = kind; selectedFormat = .html; detectedFormat = .html; url = selectedURL.absoluteString
            if name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                name = selectedURL.lastPathComponent.isEmpty ? kind.displayName : selectedURL.lastPathComponent
            }
            sourceDescriptionText = kind == .folder
                ? String(format: NSLocalizedString("url_sources.local_source.folder_desc", value: "Local folder: %@", comment: "Local folder source description"), selectedURL.lastPathComponent)
                : String(format: NSLocalizedString("url_sources.local_source.file_desc", value: "Local file: %@", comment: "Local file source description"), selectedURL.lastPathComponent)
            validate()
        } catch {
            if !IOSContextFileImportPolicy.isCancellation(error) { errorMessage = error.localizedDescription }
        }
    }

    private static func bookmarkData(for url: URL) -> Data? {
        let didAccess = url.startAccessingSecurityScopedResource()
        defer { if didAccess { url.stopAccessingSecurityScopedResource() } }
        return try? url.bookmarkData(options: [], includingResourceValuesForKeys: nil, relativeTo: nil)
    }

    private func makeSecurityScopedBookmarkIfNeeded() -> Data? {
        guard selectedKind.isLocalPathKind else { return nil }
        if let pickedLocalURL, pickedLocalURL.absoluteString == trimmedURL {
            return pickedSecurityBookmarkData ?? Self.bookmarkData(for: pickedLocalURL)
        }
        if existingSource?.url == trimmedURL, let existingBookmark = existingSource?.securityBookmarkData { return existingBookmark }
        guard let localURL = URL(string: trimmedURL), localURL.isFileURL else { return nil }
        return Self.bookmarkData(for: localURL)
    }
}
