// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

/// A temporary choice in this picker never changes the model's execution host.
/// Discard stale reads when the user selects a different saved computer.
@MainActor @Observable
private final class MacHostChatDirectoryModel {
    let store: MacRemoteHostConfigurationStore
    private(set) var choices: [MacSavedRemoteHost] = []
    private(set) var selectedID: String?
    private(set) var host: AppleContinuityHost?
    private(set) var directory = AppleHostChatDirectory()
    private(set) var problem: String?
    private(set) var loading = true
    var query = ""
    var selection: AppleHostConversation?
    private var binding = UUID()
    private var request = UUID()
    private var promotion: MacConversationContinuity.PromotedHostChat?

    init(store: MacRemoteHostConfigurationStore, initialHostID: String?, promotion: MacConversationContinuity.PromotedHostChat?) {
        self.store = store
        selectedID = initialHostID
        self.promotion = promotion
    }

    var current: MacSavedRemoteHost? { choices.first { $0.id == selectedID } }

    func name(for host: MacSavedRemoteHost) -> String {
        guard choices.contains(where: {
            $0.id != host.id && $0.displayName.localizedCaseInsensitiveCompare(host.displayName) == .orderedSame
        }) else { return host.displayName }
        if let url = URL(string: host.baseURLString), let address = url.host,
           !AppleHostConnectionSetup.isRelayLogicalOrigin(url) {
            return host.displayName + " · " + address + (url.port.map { ":\($0)" } ?? "")
        }
        return host.displayName + " · " + String((host.hostID ?? host.id).suffix(8))
    }

    func reloadConnections(revalidate: Bool = false) async {
        let generation = binding
        let store = store
        let (saved, active) = await Task.detached(priority: .userInitiated) {
            (store.listSavedHosts().filter(\.hasConversationIdentity), store.activeHostID())
        }.value
        guard binding == generation, !Task.isCancelled else { return }
        let previous = current
        choices = saved
        let id: String?
        if let promotion {
            id = saved.first { $0.hostID == promotion.hostID && $0.baseURLString == promotion.endpoint.baseURL.absoluteString }?.id
        } else {
            id = selectedID ?? saved.first(where: { $0.id == active })?.id ?? saved.first?.id
        }
        guard let id, let target = saved.first(where: { $0.id == id }) else {
            promotion = nil
            if invalidateSelection() { return }
            reset()
            selectedID = nil
            problem = saved.isEmpty ? "connectHost" : "hostChanged"
            loading = false
            return
        }
        if revalidate, let previous, let host, previous.id == target.id,
           previous.baseURLString == target.baseURLString, previous.tlsCertificateSHA256 == target.tlsCertificateSHA256,
           previous.hostID == target.hostID {
            let config = await Task.detached(priority: .utility) { store.configuration(for: id) }.value
            guard generation == binding, !Task.isCancelled else { return }
            if config?.token == host.endpoint.token, config?.expectedHostID == host.hostID,
               config?.baseURL == host.endpoint.baseURL { return }
        }
        if invalidateSelection() { return }
        await choose(target)
    }

    /// A revoked pairing must not silently dismiss a sheet containing an
    /// unsent draft or replace its endpoint with a newly paired computer.
    private func invalidateSelection() -> Bool {
        guard selection != nil else { return false }
        binding = UUID()
        request = UUID()
        loading = false
        problem = "hostChanged"
        return true
    }

    private func reset() {
        binding = UUID()
        request = UUID()
        host = nil
        selection = nil
        query = ""
        directory = AppleHostChatDirectory()
        problem = nil
    }

    func choose(_ saved: MacSavedRemoteHost) async {
        reset()
        selectedID = saved.id
        loading = true
        let generation = binding
        let store = store
        let config = await Task.detached(priority: .userInitiated) { store.configuration(for: saved.id) }.value
        guard generation == binding, !Task.isCancelled else { return }
        guard let config, let identity = config.expectedHostID, identity == saved.hostID else {
            problem = "connectHost"
            loading = false
            return
        }
        if let promotion, promotion.hostID != identity || promotion.endpoint.baseURL != config.baseURL
            || promotion.endpoint.token != config.token {
            self.promotion = nil
            problem = "hostChanged"
            loading = false
            return
        }
        let ep = AppleRemoteHostEndpoint(baseURL: config.baseURL, token: config.token,
                                         clientName: "nola-macos", useMobilePrefix: true)
        do {
            host = try AppleContinuityHost(endpoint: ep, hostID: identity, displayName: name(for: saved)) { [weak self] in
                self?.binding == generation
            }
            await refresh()
        } catch {
            problem = "connectHost"
            loading = false
        }
    }

    func refresh(earlier: Bool = false, automatic: Bool = false) async {
        guard let host, problem != "hostChanged" else {
            await reloadConnections()
            return
        }
        let attempt = UUID()
        request = attempt
        if !automatic { loading = true }
        defer { if request == attempt { loading = false } }
        do {
            let result = try await directory.loading(host, earlier: earlier, automatic: automatic)
            guard request == attempt, !Task.isCancelled else { return }
            directory = result
            problem = nil
            if let promotion {
                self.promotion = nil
                // Only an authenticated directory row can lead to confirmation.
                // Do not manufacture a row or silently acquire a lease.
                selection = result.rows.first { AppleRemoteHostAPI.sameOwner($0.id, promotion.conversationID) }
                if selection == nil { problem = "loadFailed" }
            }
        } catch {
            guard request == attempt, !Task.isCancelled else { return }
            let code = AppleContinuityError.failure(error, fallback: "loadFailed")
            problem = code == "connectHost" ? "hostChanged" : code
            if problem == "hostChanged" { directory = AppleHostChatDirectory() }
        }
    }
}

struct MacHostChatsPanel: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.locale) private var locale
    @State private var model: MacHostChatDirectoryModel
    private let onConnect: () -> Void

    init(store: MacRemoteHostConfigurationStore = .shared, initialHostID: String? = nil,
         promotion: MacConversationContinuity.PromotedHostChat? = nil, onConnect: @escaping () -> Void) {
        _model = State(initialValue: MacHostChatDirectoryModel(store: store, initialHostID: initialHostID, promotion: promotion))
        self.onConnect = onConnect
    }

    private var copy: AppleContinuityText { .init(locale) }

    var body: some View {
        VStack(spacing: 0) {
            if let row = model.selection, let host = model.host {
                MacHandedOffConversation(host: host, storeEpoch: model.directory.storeEpoch, row: row) {
                    model.selection = nil
                    Task { await model.refresh() }
                }.id(row.id)
            } else {
                picker
                    .task {
                        while !Task.isCancelled {
                            do { try await Task.sleep(for: .seconds(8)) } catch { return }
                            guard !model.loading, model.problem == nil, model.directory.rows.count <= AppleHostChatDirectory.pageSize,
                                  model.directory.rows.contains(where: { $0.handoff?.active == true }) else { continue }
                            await model.refresh(automatic: true)
                        }
                    }
            }
        }
        .frame(minWidth: 500, idealWidth: 660, maxWidth: .infinity,
               minHeight: 420, idealHeight: 568, maxHeight: .infinity)
        .background(MacDesignColor.canvas)
        .task { await model.reloadConnections() }
        .onReceive(NotificationCenter.default.publisher(for: .nolaMacConfigurationDidChange)) { _ in
            Task { await model.reloadConnections(revalidate: true) }
        }
    }

    private var picker: some View {
        @Bindable var model = model
        return VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 13) {
                HStack(spacing: 12) {
                    Text(verbatim: copy("hostTitle")).font(.title2.bold())
                    Spacer()
                    if !model.choices.isEmpty { hostPicker }
                    Button { dismiss() } label: {
                        Image(systemName: "xmark.circle.fill").font(.title3).foregroundStyle(.secondary)
                    }
                    .buttonStyle(.plain).keyboardShortcut(.cancelAction)
                    .accessibilityLabel(copy("close")).accessibilityIdentifier("chat.handoff.close")
                }
                if !model.choices.isEmpty {
                    Text(verbatim: copy("desktopHint")).fixedSize(horizontal: false, vertical: true)
                    HStack {
                        HStack(spacing: 8) {
                            Image(systemName: "magnifyingglass").foregroundStyle(.secondary)
                            TextField(copy("hostSearch"), text: $model.query)
                                .textFieldStyle(.plain).accessibilityIdentifier("chat.handoff.search")
                            if !model.query.isEmpty {
                                Button { model.query = "" } label: {
                                    Image(systemName: "xmark.circle.fill").foregroundStyle(.secondary)
                                }.buttonStyle(.plain).accessibilityLabel("Clear")
                            }
                        }
                        .padding(.horizontal, 10).padding(.vertical, 8)
                        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 9))
                        Button { Task { await model.refresh() } } label: {
                            if model.loading {
                                ProgressView().controlSize(.small)
                            } else {
                                Image(systemName: "arrow.clockwise")
                            }
                        }
                        .controlSize(.large).disabled(model.loading)
                        .help("Refresh").accessibilityLabel("Refresh").accessibilityIdentifier("chat.handoff.refresh")
                    }
                }
            }
            .padding(20)
            Divider()
            results
        }
    }

    private var hostPicker: some View {
        Menu {
            ForEach(model.choices) { host in
                Button {
                    if model.selectedID != host.id { Task { await model.choose(host) } }
                } label: {
                    Label(model.name(for: host), systemImage: model.selectedID == host.id ? "checkmark" : "desktopcomputer")
                }
            }
            Divider()
            Button(copy("connectAction")) { connect() }
        } label: {
            Label(model.current.map { model.name(for: $0) } ?? copy("switchHost"), systemImage: "desktopcomputer")
                .lineLimit(1).truncationMode(.middle)
        }
        .fixedSize(horizontal: false, vertical: true)
        .accessibilityIdentifier("chat.handoff.host")
    }

    @ViewBuilder private var results: some View {
        if model.loading && model.directory.rows.isEmpty {
            ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if let problem = model.problem, model.directory.rows.isEmpty {
            VStack(spacing: 16) {
                Image(systemName: "desktopcomputer").font(.largeTitle).foregroundStyle(.secondary)
                Text(verbatim: copy(problem)).font(.headline).multilineTextAlignment(.center)
                HStack {
                    if problem != "connectHost" {
                        Button(copy("retry")) { Task { await model.refresh() } }
                    }
                    Button(copy("connectAction")) { connect() }
                        .buttonStyle(.nolaProminent).accessibilityIdentifier("chat.handoff.connect")
                }
            }.padding(24).frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            let rows = model.directory.matching(model.query)
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 4) {
                    if let reason = model.problem {
                        HStack {
                            Label(copy(reason), systemImage: "exclamationmark.circle")
                            Spacer()
                            Button(copy("retry")) { Task { await model.refresh() } }
                        }.padding(10)
                    }
                    if rows.isEmpty {
                        VStack(spacing: 12) {
                            Image(systemName: model.query.isEmpty ? "bubble.left.and.bubble.right" : "magnifyingglass")
                                .font(.title).foregroundStyle(.secondary)
                            if model.query.isEmpty { Text(verbatim: copy("hostEmpty")) }
                            else { Text("No matching conversations") }
                        }.frame(maxWidth: .infinity).padding(.vertical, 40)
                    }
                    ForEach(rows) { row in
                        MacHostChatRow(row: row, showID: row.displayTitle.map(model.directory.repeatedTitles.contains) ?? true) {
                            model.selection = row
                        }
                    }
                    if model.directory.nextOffset != nil {
                        Button(copy("loadEarlier")) { Task { await model.refresh(earlier: true) } }
                            .disabled(model.loading).frame(maxWidth: .infinity).padding()
                    }
                }
                .padding(12)
            }
            .id(model.selectedID)
        }
    }

    private func connect() {
        dismiss()
        onConnect()
    }
}

private struct MacHostChatRow: View {
    let row: AppleHostConversation
    let showID: Bool
    let select: () -> Void
    @Environment(\.locale) private var locale
    @State private var hovering = false

    var body: some View {
        let locked = row.handoff?.active == true
        let copy = AppleContinuityText(locale)
        let availability = locked ? copy("locked") : copy("available")
        let label = HStack(spacing: 14) {
            Image(systemName: locked ? "lock.fill" : row.isPinned == true ? "pin.fill"
                   : row.isArchived == true ? "archivebox" : "bubble.left")
                .font(.title3).foregroundStyle(.secondary).frame(width: 24)
            VStack(alignment: .leading, spacing: 5) {
                Text(verbatim: row.displayTitle ?? copy("untitled"))
                    .font(.body.weight(.semibold)).lineLimit(2).foregroundStyle(.primary)
                HStack(spacing: 7) {
                    if let date = row.changedAt {
                        Text(date, format: .dateTime.month().day().hour().minute()).layoutPriority(1)
                    }
                    if !row.summary.isEmpty { Text(verbatim: row.summary).lineLimit(1) }
                    if showID { Text(verbatim: "#" + row.id.suffix(8)).monospaced().lineLimit(1).layoutPriority(1) }
                }.font(.callout).foregroundStyle(.secondary)
            }
            Spacer(minLength: 0)
            HStack(spacing: 6) {
                Text(verbatim: availability)
                if !locked { Image(systemName: "chevron.forward").font(.callout.weight(.semibold)) }
            }
            .foregroundStyle(locked ? Color.secondary : Color.primary)
            .font(.callout.weight(.medium)).fixedSize(horizontal: true, vertical: false)
        }
        .padding(12).frame(maxWidth: .infinity, alignment: .leading)
        .background(hovering && !locked ? MacDesignColor.subtleFill : .clear, in: RoundedRectangle(cornerRadius: 10))
        .contentShape(Rectangle())
        Group {
            if locked {
                label.accessibilityElement(children: .combine)
            } else {
                Button(action: select) { label }
                    .buttonStyle(.plain)
                    .onHover { hovering = $0 }
            }
        }
        .accessibilityIdentifier("chat.handoff.select." + row.id)
    }
}
