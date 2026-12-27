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
        let savedSecret = existingSource.flatMap { KeychainService.read(service: URLDataSource.imapService, account: $0.imapAccount) }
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

    var body: some View {
        NavigationStack {
            Form {
                Group {
                    if let error = errorMessage {
                        Section {
                            Text(error).foregroundColor(DesignTokens.dangerColor).font(.callout).accessibilityIdentifier("data.center.editor.error")
                        }
                    }
                    Section(header: Text(NSLocalizedString("url_sources.form.section_source", value: "Source", comment: "Source section title"))) {
                        TextField(L10n.commonName, text: $name).focused($focusedField, equals: .name).accessibilityIdentifier("data.center.editor.name")
                        TextField(selectedKind.locationPlaceholder, text: $url)
                            .focused($focusedField, equals: .url).textInputAutocapitalization(.never).autocorrectionDisabled()
                            .keyboardType((selectedKind.isLocalPathKind || selectedKind == .imap) ? .default : .URL)
                            .accessibilityIdentifier("data.center.editor.url")
                        Picker(NSLocalizedString("url_sources.form.source_kind", value: "Source type", comment: "Source kind picker title"), selection: $selectedKind) {
                            ForEach(selectableKinds, id: \.self) { kind in Text(kind.displayName).tag(kind) }
                        }
                        .pickerStyle(.menu)

                        if selectedKind == .imap {
                            imapProviderPresetBar
                            imapCredentialFields
                            imapSecurityShieldBanner
                        } else {
                            Text(selectedKind.exampleText).font(.caption2).foregroundColor(.secondary)
                            if selectedKind.isLocalPathKind {
                                Button { localImporterKind = selectedKind; showLocalImporter = true } label: {
                                    Label(
                                        selectedKind.usesLocalFolderImporter
                                            ? NSLocalizedString("url_sources.form.pick_folder", value: "Select local folder", comment: "Pick local folder")
                                            : NSLocalizedString("url_sources.form.pick_file", value: "Select local file", comment: "Pick local file"),
                                        systemImage: selectedKind.iconSystemName
                                    )
                                }
                                Text(NSLocalizedString("url_sources.form.local_file_note", value: "Files and folders are read only on this device for chat context or local scheduled actions.", comment: "Local file/folder note"))
                                    .font(.caption2).foregroundColor(.secondary)
                            }
                            VStack(alignment: .leading, spacing: 8) {
                                Picker(L10n.urlSourcesDataTypeTitle, selection: $selectedFormat) {
                                    Text(L10n.urlSourcesFormatAutoDetect).tag(nil as URLDataFormat?)
                                    Text(L10n.urlSourcesFormatHTML).tag(URLDataFormat.html as URLDataFormat?)
                                    Text(L10n.urlSourcesFormatRSS).tag(URLDataFormat.rss as URLDataFormat?)
                                    Text(L10n.urlSourcesFormatJSON).tag(URLDataFormat.json as URLDataFormat?)
                                    Text(L10n.urlSourcesFormatiCalendar).tag(URLDataFormat.icalendar as URLDataFormat?)
                                }
                                .pickerStyle(.menu)
                                if let fmt = selectedFormat {
                                    Text(L10n.format("urlsources.data_type.will_use_format", fmt.rawValue.uppercased())).font(.caption2).foregroundColor(.blue)
                                } else if let fmt = detectedFormat {
                                    HStack {
                                        Image(systemName: "checkmark.circle.fill").foregroundColor(.green).font(.caption2)
                                        Text(String(format: L10n.urlSourcesDetectedFormat, fmt.rawValue.uppercased())).font(.caption2).foregroundColor(.secondary)
                                    }
                                } else {
                                    Text(L10n.urlSourcesDataTypeWillDetect).font(.caption2).foregroundColor(.secondary)
                                }
                            }
                        }
                    }

                    Section {
                        Picker(NSLocalizedString("data_source.policy.title", value: "Default access", comment: "Data source policy picker title"), selection: $accessPolicy) {
                            ForEach(URLDataSourceAccessPolicy.allCases) { policy in Text(policy.displayName).tag(policy) }
                        }
                        .pickerStyle(.menu).accessibilityIdentifier("data.center.editor.policy")
                        Text(NSLocalizedString("data_source.policy.note", value: "Choose whether this source is used automatically, enabled per conversation, requested only when relevant, or blocked.", comment: "Data source policy explanation"))
                            .font(.caption2).foregroundColor(.secondary)
                    } header: {
                        Text(NSLocalizedString("data_source.policy.section", value: "Context access", comment: "Data source policy section title"))
                    }

                    if selectedKind != .imap {
                        Section(header: Text(L10n.urlSourcesValidationSectionTitle)) {
                            Button(action: validate) {
                                HStack {
                                    if isValidating { ProgressView(); Text(L10n.urlSourcesValidating) }
                                    else { Image(systemName: "checkmark.shield"); Text(NSLocalizedString("editor.validate", tableName: "CanonicalDataSourceEditor", value: "Validate source", comment: "Validate file or network source")) }
                                }
                            }
                            .disabled(url.isEmpty || isValidating).accessibilityIdentifier("data.center.editor.validate")

                            if let result = validationResult {
                                switch result {
                                case .success(let count, _):
                                    VStack(alignment: .leading, spacing: 6) {
                                        Label(String(format: L10n.urlSourcesValidateSuccess, count), systemImage: "checkmark.circle.fill").foregroundColor(DesignTokens.successColor).font(.subheadline)
                                        Text(L10n.urlSourcesValidationReadyNote).font(.caption).foregroundColor(.secondary)
                                    }
                                case .failure(let message):
                                    VStack(alignment: .leading, spacing: 6) {
                                        Label(message, systemImage: "xmark.circle.fill").foregroundColor(DesignTokens.dangerColor).font(.subheadline)
                                        Text(L10n.urlSourcesValidationFailureNote).font(.caption).foregroundColor(.secondary)
                                    }
                                }
                            }
                            if let contract = displayedContract {
                                VStack(alignment: .leading, spacing: 8) {
                                    Label(NSLocalizedString("data_source.contract.title", value: "Verified read contract", comment: "Data source contract title"), systemImage: "checkmark.seal.fill")
                                        .font(.subheadline.weight(.semibold)).foregroundColor(DesignTokens.successColor)
                                    Text(contract.readerDescription).font(.caption.monospaced()).foregroundColor(.secondary).textSelection(.enabled)
                                    Text(contract.schemaFields.joined(separator: " · ")).font(.caption2).foregroundColor(.secondary).lineLimit(3)
                                    Text(contract.redactedSample).font(.caption2).foregroundColor(.secondary)
                                    Text(String(format: NSLocalizedString("data_source.contract.summary", value: "Records %d · Refresh after %d min", comment: "Data source contract summary"), contract.recordCount, contract.maximumAgeMinutes))
                                        .font(.caption2).foregroundColor(.secondary)
                                }
                                .padding(.vertical, 4).accessibilityIdentifier("data.center.editor.contract")
                            }
                        }
                    }

                    if selectedKind == .folder && displayedContract?.validationState == .verifiedEmpty {
                        Text("sources.folder.empty").foregroundStyle(.secondary)
                    }
                    if !previewEvents.isEmpty || !sourceDescriptionText.isEmpty {
                        Section(header: Text(NSLocalizedString("url_sources.preview.title", value: "Verified preview", comment: "Validated data source preview title"))) {
                            if !sourceDescriptionText.isEmpty { Text(sourceDescriptionText).font(.caption).foregroundColor(.secondary) }
                            ForEach(previewEvents.prefix(5), id: \.id) { ev in
                                VStack(alignment: .leading, spacing: 4) {
                                    Text(ev.title).font(.subheadline)
                                    if let notes = ev.notes { Text(notes).font(.caption2).foregroundColor(.secondary).lineLimit(2) }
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
                if newValue != pickedLocalURL?.absoluteString { pickedLocalURL = nil; pickedSecurityBookmarkData = nil }
                guard !isValidating, newValue != existingSource?.url else { return }
                validationResult = nil; previewEvents = []
            }
            .onChange(of: selectedFormat) { _, _ in
                guard !isValidating else { return }
                validationResult = nil; previewEvents = []
            }
            .onChange(of: selectedKind) { _, newKind in
                imapAppPassword = ""
                guard !isValidating else { return }
                if newKind == .rss, selectedFormat == nil { selectedFormat = .rss }
                validationResult = nil; previewEvents = []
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
                .font(.caption.weight(.semibold)).foregroundColor(.secondary)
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
                                Text(preset.label).font(.caption.weight(.semibold))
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
        let shape = RoundedRectangle(cornerRadius: 10, style: .continuous)
        return HStack(alignment: .top, spacing: 10) {
            Image(systemName: "checkmark.shield.fill").font(.system(size: 18, weight: .semibold)).foregroundColor(DesignTokens.successColor).padding(.top, 1)
            VStack(alignment: .leading, spacing: 4) {
                Text(NSLocalizedString("editor.imap.security_title", tableName: "CanonicalDataSourceEditor", value: "Read-only & Vault-protected", comment: "IMAP security banner title"))
                    .font(.caption.weight(.semibold)).foregroundColor(colorScheme == .dark ? Color.white : Color.black.opacity(0.9))
                Text(NSLocalizedString("editor.imap.security_body", tableName: "CanonicalDataSourceEditor", value: "Connects via read-only IMAP. App passwords are stored in the encrypted local Vault, and OTP verification codes or password-reset links are automatically redacted before reaching AI.", comment: "IMAP security banner body"))
                    .font(.caption2).foregroundColor(.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(10).frame(maxWidth: .infinity, alignment: .leading)
        .background(DesignTokens.successColor.opacity(colorScheme == .dark ? 0.14 : 0.08), in: shape)
        .overlay { shape.strokeBorder(DesignTokens.successColor.opacity(colorScheme == .dark ? 0.30 : 0.22), lineWidth: 1) }
        .padding(.vertical, 4).accessibilityIdentifier("data.center.editor.imap.security_banner")
    }

    private func onSaveTapped() {
        guard let fetcher = container.urlFetcher else { return }
        let trimmedName = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedURL = url.trimmingCharacters(in: .whitespacesAndNewlines)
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
        if let bookmark = makeSecurityScopedBookmarkIfNeeded() { source.securityBookmarkData = bookmark }
        if selectedKind == .imap {
            source.imapUsername = imapUsername.trimmingCharacters(in: .whitespacesAndNewlines)
            let mailbox = imapMailbox.trimmingCharacters(in: .whitespacesAndNewlines)
            source.imapMailbox = mailbox.isEmpty ? "INBOX" : mailbox
        }
        guard !isSaving else { return }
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
        if case .success(_, let contract) = validationResult { return contract }
        return existingSource?.url == url ? existingSource?.validationContract : nil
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
        if isEditMode, existingSource?.url == url { return true }
        return validationResult?.isSuccess == true
    }

    private func validate() {
        isValidating = true; validationResult = nil; errorMessage = nil
        validationTask?.cancel()
        validationTask = Task {
            do {
                guard let fetcher = container.urlFetcher else {
                    await MainActor.run {
                        errorMessage = NSLocalizedString("data_sources.inline.unavailable.message", value: "The data source service cannot load its configuration right now.", comment: "Data source service unavailable")
                        isValidating = false
                    }
                    return
                }
                let bookmarkData = makeSecurityScopedBookmarkIfNeeded()
                let (fmt, preview, desc) = try await fetcher.detectFormatAndPreview(urlString: url, preferredFormat: selectedFormat, securityBookmarkData: bookmarkData)
                guard !Task.isCancelled else { return }
                await MainActor.run {
                    detectedFormat = fmt
                    if selectedKind == .website { selectedKind = URLDataSource.inferKind(format: fmt, url: url) }
                    previewEvents = preview; sourceDescriptionText = desc ?? ""
                }
                var source = URLDataSource(id: sourceID, url: url, format: fmt, kind: selectedKind, name: name)
                source.accessPolicy = accessPolicy; source.securityBookmarkData = bookmarkData
                let result = await fetcher.validateSource(source)
                guard !Task.isCancelled else { return }
                await MainActor.run { validationResult = result; validationRevision += 1; isValidating = false }
            } catch {
                guard !Task.isCancelled else { return }
                await MainActor.run { errorMessage = error.localizedDescription; isValidating = false }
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
        if let pickedLocalURL, pickedLocalURL.absoluteString == url {
            return pickedSecurityBookmarkData ?? Self.bookmarkData(for: pickedLocalURL)
        }
        if existingSource?.url == url, let existingBookmark = existingSource?.securityBookmarkData { return existingBookmark }
        guard let localURL = URL(string: url), localURL.isFileURL else { return nil }
        return Self.bookmarkData(for: localURL)
    }
}
