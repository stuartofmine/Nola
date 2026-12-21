// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Manages the native desktop model library and local inference engines.

import AppKit
import Combine
import SwiftUI

@MainActor
final class MacLocalModelEditingState: ObservableObject {
    @Published var searchText = ""
    @Published var inspectedModelID: String?
    @Published var showsCompactDetail = false
    @Published var libraryScrollID: String?
}

enum MacLocalModelDeletionPolicy {
    static func shouldStopRuntime(
        deletingModelID: String,
        runningModelID: String?,
        status: MacLocalModelRuntimeStatus
    ) -> Bool {
        if runningModelID == deletingModelID { return true }
        return status.modelID == deletingModelID && (status.isStarting || status.phase == .ready)
    }
}

struct MacLocalModelManagerView: View {
    @StateObject private var downloader: ModelDownloader
    @StateObject private var preference: MacDefaultChatModelPresentation
    @StateObject private var editing: MacLocalModelEditingState
    @State private var deletionTarget: ModelDownloader.ModelType?
    @State private var errorMessage: String?
    @Environment(\.openWindow) private var openWindow
    @State private var openingChatID: String?
    @State private var selectedModelID: String
    @State private var startingModel: ModelDownloader.ModelType?
    @State private var runtimeRefreshID = UUID()
    @State private var installedProfiles: [MacLocalModelProfile] = []
    @State private var removingID: String?
    @State private var dynamicDeletionTarget: MacLocalModelProfile?
    private var searchText: String { editing.searchText }
    private var inspectedModelID: String? {
        get { editing.inspectedModelID }
        nonmutating set { editing.inspectedModelID = newValue }
    }
    private var showsCompactDetail: Bool {
        get { editing.showsCompactDetail }
        nonmutating set { editing.showsCompactDetail = newValue }
    }
    @ObservedObject private var acquisition: MacLocalModelAcquisition
    @AppStorage("nola.local-model.download-source") private var hubSource = MacLocalModelAcquisition.defaultDownloadSource
    @AppStorage("nola.local-model.engine") private var hubEngine = MacLocalInferenceEngine.defaultForMac
    @State private var showsAcquisition = false
    @State private var showsDownloadSettings = false
    @State private var showsCancelDownloadConfirmation = false
    @State private var parameterRoute: MacModelParametersRoute?
    let navigationAction: (() -> Void)?
    let showsHeader: Bool
    let openConversation: ((String) -> Void)?

    init(navigationAction: (() -> Void)? = nil, showsHeader: Bool = true,
         downloader: ModelDownloader? = nil,
         preference: MacDefaultChatModelPresentation? = nil,
         editingState: MacLocalModelEditingState? = nil,
         acquisition: MacLocalModelAcquisition? = nil, openConversation: ((String) -> Void)? = nil) {
        self.navigationAction = navigationAction
        self.showsHeader = showsHeader
        _downloader = StateObject(wrappedValue: downloader ?? ModelDownloader(logger: Logger.shared))
        _preference = StateObject(wrappedValue: preference ?? MacDefaultChatModelPresentation())
        self.acquisition = acquisition ?? .shared
        self.openConversation = openConversation
        _editing = StateObject(wrappedValue: editingState ?? MacLocalModelEditingState())
        _selectedModelID = State(initialValue: MacLocalModelConfigurationStore.shared.selectedModelID)
    }

    var body: some View {
        // The runtime is not ObservableObject. Read the notification revision so
        // SwiftUI invalidates status rows without replacing their view identity.
        let _ = runtimeRefreshID
        VStack(spacing: 0) {
            if showsHeader {
                MacPageHeader(
                    LocalizedStringKey(String(localized: "Local Models", table: "ModelCenter")),
                    symbol: "cpu.fill",
                    navigationAction: navigationAction,
                    navigationKind: .back,
                    navigationLabel: LocalizedStringKey(String(localized: "Model Center", table: "ModelCenter"))
                ) {
                    Text(String(localized: "Choose, configure, and start local models independently.", table: "ModelCenter"))
                } actions: {
                    refreshButton
                }
            }
            GeometryReader { geometry in
                if geometry.size.width >= 760 {
                    HStack(spacing: 0) {
                        modelLibrary.frame(width: min(320, geometry.size.width * 0.36))
                        Divider()
                        modelDetail
                    }
                } else if showsCompactDetail {
                    VStack(spacing: 0) {
                        HStack {
                            Button {
                                showsCompactDetail = false
                            } label: {
                                Label(String(localized: "Local Models", table: "ModelCenter"), systemImage: "chevron.left")
                                    .foregroundStyle(Color("NolaTextPrimary"))
                            }
                            .buttonStyle(.plain)
                            .accessibilityIdentifier("local-model-back")
                            Spacer()
                        }
                        .padding()
                        modelDetail
                    }
                } else {
                    modelLibrary
                }
            }
        }
        .onReceive(NotificationCenter.default.publisher(for: .nolaMacLocalModelRuntimeDidChange)) { _ in
            runtimeRefreshID = UUID()
            if showsHeader { preference.scheduleReload() }
        }
        .onReceive(NotificationCenter.default.publisher(for: .macDefaultChatModelDidChange)) { _ in
            if showsHeader { preference.scheduleReload() }
        }
        .sheet(isPresented: $showsAcquisition) {
            MacModelAcquisitionSheet(acquisition: acquisition, source: $hubSource)
        }
        .onChange(of: acquisition.lastInstalledModelID) { _, id in
            guard let id else { return }
            Task { installedProfiles = await MacLocalModelProfile.loadInstalledAsync() }
            inspectedModelID = id
            showsCompactDetail = true
            editing.searchText = ""
            if !acquisition.hasActiveDownloads {
                showsAcquisition = false
            }
            runtimeRefreshID = UUID()
            preference.scheduleReload()
        }
        .onAppear {
            downloader.preferredSource = hubSource == "modelscope" ? .modelscope : .huggingface
            Task { installedProfiles = await MacLocalModelProfile.loadInstalledAsync() }
        }
        .onChange(of: hubSource) { _, value in downloader.preferredSource = value == "modelscope" ? .modelscope : .huggingface }
        .onChange(of: downloader.downloadedModels) { _, _ in preference.scheduleReload() }
        .sheet(isPresented: Binding(
            get: { parameterRoute != nil },
            set: { if !$0 { parameterRoute = nil } }
        )) {
            if let parameterRoute {
                MacModelParametersView(route: parameterRoute)
                    .frame(minWidth: 540, idealWidth: 720, minHeight: 560, idealHeight: 720)
                    .interactiveDismissDisabled()
            }
        }
        .background(MacPageBackground())
        .confirmationDialog(String(localized: "Delete Local Model?", table: "ModelCenter"), isPresented: Binding(
            get: { deletionTarget != nil },
            set: { if !$0 { deletionTarget = nil } }
        ), titleVisibility: .visible) {
            Button(String(localized: "Cancel", table: "ModelCenter"), role: .cancel) { deletionTarget = nil }
            Button(String(localized: "Delete", table: "ModelCenter"), role: .destructive) {
                guard let model = deletionTarget, removingID == nil else { return }
                deletionTarget = nil
                removingID = model.rawValue
                Task {
                    defer {
                        removingID = nil
                        MacLocalModelConfigurationStore.shared.invalidateReadinessCache()
                        preference.scheduleReload()
                    }
                    let mlx = MacMLXOpenAIService.shared
                    if MacLocalModelDeletionPolicy.shouldStopRuntime(
                        deletingModelID: model.rawValue,
                        runningModelID: mlx.runningModelID,
                        status: mlx.status
                    ) {
                        await Task.detached(priority: .userInitiated) {
                            MacMLXOpenAIService.shared.stop()
                        }.value
                    }
                    do {
                        try await downloader.deleteModelAsync(model)
                        if selectedModelID == model.rawValue {
                            let fallback = MacLocalModelProfile.recommended
                            try MacLocalModelConfigurationStore.shared.select(fallback)
                            selectedModelID = fallback.id
                        }
                        if inspectedModelID == model.rawValue {
                            inspectedModelID = nil
                        }
                    } catch {
                        errorMessage = error.localizedDescription
                    }
                }
            }
        } message: {
            Text(String(localized: "The downloaded model files will be removed from this Mac.", table: "ModelCenter"))
        }
        .confirmationDialog(String(localized: "Delete Local Model?", table: "ModelCenter"), isPresented: Binding(
            get: { dynamicDeletionTarget != nil },
            set: { if !$0 { dynamicDeletionTarget = nil } }
        ), titleVisibility: .visible) {
            Button(String(localized: "Cancel", table: "ModelCenter"), role: .cancel) { dynamicDeletionTarget = nil }
            Button(String(localized: "Delete", table: "ModelCenter"), role: .destructive) {
                guard let profile = dynamicDeletionTarget else { return }
                dynamicDeletionTarget = nil
                removingID = profile.id
                Task {
                    defer {
                        removingID = nil
                        Task { installedProfiles = await MacLocalModelProfile.loadInstalledAsync() }
                        MacLocalModelConfigurationStore.shared.invalidateReadinessCache()
                        preference.scheduleReload()
                    }
                    do {
                        let mlx = MacMLXOpenAIService.shared
                        if mlx.isRunning(profile) || MacLocalModelDeletionPolicy.shouldStopRuntime(
                            deletingModelID: profile.id,
                            runningModelID: mlx.runningModelID,
                            status: mlx.status
                        ) {
                            await Task.detached(priority: .userInitiated) {
                                MacMLXOpenAIService.shared.stop()
                            }.value
                        }
                        try await MacModelAcquisitionClient().remove(profile.id)
                        let application = preference.store.application
                        let deletedAtMs = Int64(Date().timeIntervalSince1970 * 1000)
                        _ = try await Task.detached(priority: .userInitiated) {
                            try application.deleteModelProfile(profile.id, deletedAtMs: deletedAtMs)
                        }.value
                        if selectedModelID == profile.id {
                            let fallback = MacLocalModelProfile.recommended
                            try MacLocalModelConfigurationStore.shared.select(fallback)
                            selectedModelID = fallback.id
                        }
                        inspectedModelID = nil
                    } catch { errorMessage = error.localizedDescription }
                }
            }
        } message: {
            Text(String(localized: "The downloaded model files will be removed from this Mac.", table: "ModelCenter"))
        }
        .alert(
            String(localized: "Cancel Model Download?", table: "ModelCenter"),
            isPresented: $showsCancelDownloadConfirmation
        ) {
            Button(String(localized: "Keep Downloading", table: "ModelCenter"), role: .cancel) {}
            Button(String(localized: "Cancel Download", table: "ModelCenter"), role: .destructive) {
                downloader.cancelDownload()
            }
        } message: {
            Text(String(localized: "Partial download progress will be discarded.", table: "ModelCenter"))
        }
    }

    private var visibleBuiltInModels: [ModelDownloader.ModelType] {
        ModelDownloader.ModelType.allCases.filter {
            searchText.isEmpty || $0.displayName.localizedCaseInsensitiveContains(searchText)
                || $0.rawValue.localizedCaseInsensitiveContains(searchText)
        }
    }

    private var visibleInstalledModels: [MacLocalModelProfile] {
        installedProfiles.filter {
            searchText.isEmpty || $0.displayName.localizedCaseInsensitiveContains(searchText)
                || $0.id.localizedCaseInsensitiveContains(searchText)
        }
    }

    private var modelLibrary: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Image(systemName: "magnifyingglass").foregroundStyle(.secondary)
                TextField(String(localized: "Search models", table: "ModelCenter"), text: $editing.searchText)
                    .textFieldStyle(.plain)
                    .accessibilityIdentifier("local-model-search")
                if !showsHeader { refreshButton }
            }
            .padding(14)
            Divider()
            Button { showsAcquisition = true } label: {
                Label(String(localized: "Download a model", table: "ModelCenter"), systemImage: "arrow.down.circle")
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .buttonStyle(.borderless)
            .accessibilityIdentifier("local-acquire-open")
            .padding(.horizontal, 14).padding(.vertical, 8)
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 6) {
                    let downloadedBuiltIns = visibleBuiltInModels.filter { downloader.isModelDownloaded($0) }
                    let availableBuiltIns = visibleBuiltInModels.filter { !downloader.isModelDownloaded($0) }
                    if !downloadedBuiltIns.isEmpty || !visibleInstalledModels.isEmpty {
                        Text(String(localized: "local.models.section.my_models"))
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 6)
                            .padding(.top, 2)
                        ForEach(visibleInstalledModels) { profile in
                            localModelRow(id: profile.id, name: profile.displayName, downloaded: true)
                                .id(profile.id)
                        }
                        ForEach(downloadedBuiltIns, id: \.rawValue) { model in
                            localModelRow(id: model.rawValue, name: model.displayName, downloaded: true)
                                .id(model.rawValue)
                        }
                    }
                    if !availableBuiltIns.isEmpty {
                        Text(String(localized: "local.models.section.recommended_presets"))
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 6)
                            .padding(.top, downloadedBuiltIns.isEmpty && visibleInstalledModels.isEmpty ? 2 : 8)
                        ForEach(availableBuiltIns, id: \.rawValue) { model in
                            localModelRow(id: model.rawValue, name: model.displayName, downloaded: false)
                                .id(model.rawValue)
                        }
                    }
                    if visibleBuiltInModels.isEmpty && visibleInstalledModels.isEmpty {
                        Text(String(localized: "No matching models", table: "ModelCenter"))
                            .foregroundStyle(.secondary)
                            .padding()
                    }
                }
                .scrollTargetLayout()
                .padding(10)
            }
            .scrollPosition(id: $editing.libraryScrollID)
            Divider()
            Button {
                showsDownloadSettings.toggle()
            } label: {
                Label(String(localized: "Download and storage settings", table: "ModelCenter"), systemImage: "gearshape")
                    .foregroundStyle(Color("NolaTextPrimary"))
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .buttonStyle(.plain)
            .padding(14)
            .popover(isPresented: $showsDownloadSettings) {
                VStack(spacing: 12) {
                    sourceCard
                    storageCard
                }
                .padding(16)
                .frame(width: 370)
            }
        }
    }

    private var detailModelID: String { inspectedModelID ?? selectedModelID }

    private func localModelRow(id: String, name: String, downloaded: Bool) -> some View {
        let profile = (MacLocalModelProfile.all + installedProfiles).first { $0.id == id }
        let running = profile.map(MacMLXOpenAIService.shared.isRunning) ?? false
        let loading = MacMLXOpenAIService.shared.status.modelID == id
            && MacMLXOpenAIService.shared.status.isStarting
        let downloading = downloader.activeModel?.rawValue == id && downloader.isDownloading
        let status = localModelStatus(id: id, downloaded: downloaded, running: running, loading: loading)
        return Button {
            inspectedModelID = id
            showsCompactDetail = true
        } label: {
            HStack(alignment: .top, spacing: 10) {
                Image(systemName: running ? "play.circle.fill" : downloaded ? "internaldrive" : "arrow.down.circle")
                    .foregroundStyle(running ? MacDesignColor.success : Color.secondary)
                    .frame(width: 20)
                    .padding(.top, 2)
                VStack(alignment: .leading, spacing: 5) {
                    Text(name).font(.body.weight(.medium)).lineLimit(2)
                    Text(status).font(.caption).foregroundStyle(.secondary)
                    if selectedModelID == id && downloaded {
                        MacStatusBadge(
                            title: String(localized: "Runtime target", table: "ModelCenter"),
                            tint: MacDesignColor.brand,
                            symbol: "checkmark"
                        )
                    }
                    if preference.isDefault(id) {
                        Label(String(localized: "Default for chat", table: "ModelCenter"), systemImage: "checkmark.circle.fill")
                            .font(.caption).foregroundStyle(MacDesignColor.brand)
                    }
                }
                Spacer(minLength: 0)
                if loading || downloading { ProgressView().controlSize(.small) }
            }
            .padding(14)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(detailModelID == id ? MacDesignColor.selected : Color.clear,
                        in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous))
            .overlay {
                if detailModelID == id {
                    RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
                        .strokeBorder(MacDesignColor.glassRim, lineWidth: 1)
                }
            }
            .contentShape(RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous))
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(detailModelID == id ? [.isSelected] : [])
        .accessibilityIdentifier("local-model-library-" + id)
    }

    private func localModelStatus(id: String, downloaded: Bool, running: Bool, loading: Bool) -> String {
        if running { return String(localized: "Running", table: "ModelCenter") }
        if loading { return String(localized: "Starting", table: "ModelCenter") }
        if downloader.activeModel?.rawValue == id {
            switch downloader.state {
            case .downloading: return String(localized: "Downloading model", table: "ModelCenter")
            case .paused: return String(localized: "Download paused", table: "ModelCenter")
            case .failed: return String(localized: "Download failed", table: "ModelCenter")
            case .notDownloaded, .downloaded: break
            }
        }
        return downloaded
            ? String(localized: "Downloaded · not running", table: "ModelCenter")
            : String(localized: "Available to download", table: "ModelCenter")
    }

    private var modelDetail: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                ForEach(acquisition.activeDownloadList) { task in
                    if task.status.isActive {
                        persistentAcquisitionProgressCard(task: task)
                    } else if case .failed(let detail) = task.status {
                        persistentAcquisitionFailureCard(task: task, detail: detail)
                    }
                }
                MacDefaultChatModelButton(preference: preference, profileID: detailModelID)
                if let running = runningModelProfile, running.id != detailModelID {
                    HStack {
                        Label(running.displayName, systemImage: "play.circle.fill")
                            .foregroundStyle(MacDesignColor.success)
                        Spacer()
                        Button(String(localized: "Stop running model", table: "ModelCenter"), action: stopLocalModel)
                    }
                    .padding(12).macPanel()
                }
                if let model = ModelDownloader.ModelType.allCases.first(where: { $0.rawValue == detailModelID }) {
                    modelCard(model)
                    if model.rawValue == MacLocalModelProfile.recommended.id {
                        Label(String(localized: "Recommended for this Mac", table: "ModelCenter"), systemImage: "sparkles")
                            .font(.callout).foregroundStyle(.secondary)
                    }
                } else if let profile = installedProfiles.first(where: { $0.id == detailModelID }) {
                    installedModelCard(profile).disabled(removingID == profile.id)
                } else {
                    Text(String(localized: "Select a model to view its details", table: "ModelCenter"))
                        .foregroundStyle(.secondary)
                }
                if case .failed(let detail) = downloader.state {
                    downloadFailureCard(detail: detail)
                }
                if downloader.isDownloading || downloader.activeModel != nil
                    || MacMLXOpenAIService.shared.status.phase != .idle || errorMessage != nil {
                    statusCard
                }
            }
            .frame(maxWidth: 760, alignment: .leading)
            .padding(24)
            .frame(maxWidth: .infinity, alignment: .topLeading)
            .id(detailModelID)
        }
    }

    private func persistentAcquisitionProgressCard(task: MacLocalModelAcquisition.DownloadTaskState) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 10) {
                Image(systemName: "arrow.down.circle.fill")
                    .foregroundStyle(MacDesignColor.brand)
                Text(verbatim: task.candidate.displayTitle)
                    .font(.callout.weight(.semibold))
                    .lineLimit(1)
                if task.status == .verifying {
                    Text(String(localized: "local.acquire.status.verifying"))
                        .font(.caption.weight(.medium))
                        .foregroundStyle(MacDesignColor.brand)
                }
                Spacer()
                if task.totalBytes > 0 {
                    Text("\(Int((task.fraction * 100).rounded()))%")
                        .font(.callout.weight(.semibold).monospacedDigit())
                        .foregroundStyle(MacDesignColor.brand)
                }
                Button(String(localized: "Cancel", table: "ModelCenter"), role: .destructive) {
                    acquisition.cancelDownload(id: task.id)
                }
                .controlSize(.small)
            }
            if task.totalBytes > 0 {
                ProgressView(value: task.fraction)
                HStack(spacing: 8) {
                    Text(verbatim: "\(bytes(task.receivedBytes)) / \(bytes(task.totalBytes))")
                    if task.speedBytesPerSecond > 0 {
                        Text("·")
                        Text(verbatim: "\(bytes(Int64(task.speedBytesPerSecond)))/s")
                    }
                    if let eta = MacLocalModelAcquisition.formatETA(task.estimatedRemainingSeconds) {
                        Text("·")
                        Text(String(localized: "local.acquire.remaining") + " " + eta)
                    }
                    Spacer()
                }
                .font(.caption.monospacedDigit())
                .foregroundStyle(.secondary)
            } else {
                ProgressView().controlSize(.small)
            }
        }
        .padding(14)
        .macPanel()
    }

    private func persistentAcquisitionFailureCard(
        task: MacLocalModelAcquisition.DownloadTaskState,
        detail: String
    ) -> some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: "exclamationmark.triangle.fill")
                .font(.system(size: 16, weight: .semibold))
                .foregroundStyle(MacDesignColor.danger)
            VStack(alignment: .leading, spacing: 4) {
                Text(verbatim: "\(task.candidate.displayTitle) · \(String(localized: "Download failed", table: "ModelCenter"))")
                    .font(.system(size: 12.5, weight: .semibold))
                Text(verbatim: detail)
                    .font(.caption)
                    .foregroundStyle(MacDesignColor.danger)
                    .textSelection(.enabled)
            }
            Spacer(minLength: 8)
            Button {
                acquisition.retryDownload(id: task.id)
            } label: {
                Label(String(localized: "Retry", table: "ModelCenter"), systemImage: "arrow.clockwise")
            }
            .buttonStyle(.nolaProminent)
            .controlSize(.small)
            Button(String(localized: "Dismiss", table: "ModelCenter")) {
                acquisition.dismissDownload(id: task.id)
            }
            .controlSize(.small)
        }
        .padding(14)
        .macPanel()
    }

    private var refreshButton: some View {
        Button {
            Task { installedProfiles = await MacLocalModelProfile.loadInstalledAsync() }
            downloader.refreshDownloadedModelsAsync()
        } label: {
            Image(systemName: "arrow.clockwise")
        }
        .macToolbarIcon()
        .help(String(localized: "Refresh", table: "ModelCenter"))
        .accessibilityLabel(String(localized: "Refresh", table: "ModelCenter"))
        .accessibilityIdentifier("local-model-refresh")
        .disabled(downloader.isDownloading)
    }

    private var statusCard: some View {
        let runtime = MacMLXOpenAIService.shared.status
        return HStack(spacing: 12) {
            ZStack {
                Image(systemName: runtime.isStarting ? "cpu" : statusSymbol)
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(runtime.isStarting ? MacDesignColor.brand : statusTint)
                if runtime.isStarting {
                    ProgressView().controlSize(.small)
                        .frame(width: 36, height: 36)
                }
            }
            .frame(width: 36, height: 36)
            .background((runtime.isStarting ? MacDesignColor.brand : statusTint).opacity(0.10), in: Circle())
            VStack(alignment: .leading, spacing: 5) {
                Text(runtimeStatusTitle(runtime))
                    .font(.system(size: 12.5, weight: .semibold))
                if runtime.isStarting {
                    Text(runtimeStatusDetail(runtime))
                        .font(.system(size: 10.5))
                        .foregroundStyle(.secondary)
                        .contentTransition(.numericText())
                    TimelineView(.periodic(from: .now, by: 1)) { context in
                        Text(runtimeElapsedText(runtime, now: context.date))
                            .font(.system(size: 10, design: .monospaced))
                            .foregroundStyle(.secondary)
                    }
                } else if runtime.phase == .failed, let detail = runtime.errorDescription {
                    Text(detail)
                        .font(.system(size: 10.5))
                        .foregroundStyle(MacDesignColor.warning)
                        .textSelection(.enabled)
                }
                if case .downloading(let progress) = downloader.state {
                    ProgressView(value: progress)
                    HStack {
                        Text("\(Int(progress * 100))%")
                        Spacer()
                        Text("\(bytes(downloader.downloadedBytes)) / \(bytes(downloader.totalBytes))")
                        if downloader.downloadSpeed > 0 {
                            Text("· \(bytes(Int64(downloader.downloadSpeed)))/s")
                        }
                    }
                    .font(.system(size: 10).monospacedDigit())
                    .foregroundStyle(.secondary)
                }
                if let errorMessage {
                    Text(errorMessage)
                        .font(.system(size: 10.5))
                        .foregroundStyle(MacDesignColor.warning)
                        .textSelection(.enabled)
                }
            }
            Spacer()
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 6) { downloadControls }
                VStack(alignment: .trailing, spacing: 6) { downloadControls }
            }
        }
        .padding(15)
        .macPanel()
    }

    private var sourceCard: some View {
        ViewThatFits(in: .horizontal) {
            HStack {
                Label(String(localized: "Download Source", table: "ModelCenter"), systemImage: "network")
                    .font(.system(size: 12, weight: .medium))
                Spacer()
                downloadSourcePicker
                    .frame(width: 250)
            }
            VStack(alignment: .leading, spacing: 9) {
                Label(String(localized: "Download Source", table: "ModelCenter"), systemImage: "network")
                    .font(.system(size: 12, weight: .medium))
                downloadSourcePicker
                    .frame(maxWidth: .infinity)
            }
        }
        .padding(14)
        .macPanel()
    }

    private func downloadFailureCard(detail: String) -> some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: "exclamationmark.triangle.fill")
                .font(.system(size: 16, weight: .semibold))
                .foregroundStyle(MacDesignColor.warning)
                .frame(width: 36, height: 36)
                .background(MacDesignColor.warning.opacity(0.12), in: Circle())
            VStack(alignment: .leading, spacing: 5) {
                Text(String(localized: "Download failed", table: "ModelCenter"))
                    .font(.system(size: 12.5, weight: .semibold))
                if let model = downloader.activeModel {
                    Text(model.displayName)
                        .font(.system(size: 10.5, weight: .medium))
                        .foregroundStyle(.secondary)
                }
                Text(detail)
                    .font(.system(size: 10.5))
                    .foregroundStyle(MacDesignColor.warning)
                    .textSelection(.enabled)
            }
            Spacer(minLength: 12)
            if let model = downloader.activeModel {
                Button {
                    download(model)
                } label: {
                    Label(String(localized: "Retry", table: "ModelCenter"), systemImage: "arrow.clockwise")
                }
                .buttonStyle(.nolaProminent)
            }
        }
        .padding(15)
        .macPanel()
    }

    private func modelCard(_ model: ModelDownloader.ModelType) -> some View {
        let downloaded = downloader.isModelDownloaded(model)
        let profile = MacLocalModelProfile.all.first(where: { $0.id == model.rawValue })
        let running = profile.map(MacMLXOpenAIService.shared.isRunning) ?? false
        return VStack(alignment: .leading, spacing: 11) {
            HStack(alignment: .top, spacing: 13) {
                Image(systemName: downloaded ? "checkmark.circle.fill" : "arrow.down.circle")
                    .font(.system(size: 18, weight: .medium))
                    .foregroundStyle(downloaded ? MacDesignColor.success : MacDesignColor.brand)
                    .frame(width: 20, height: 20)
                VStack(alignment: .leading, spacing: 5) {
                    Text(model.displayName)
                        .font(.system(size: 14, weight: .semibold))
                        .fixedSize(horizontal: false, vertical: true)
                    HStack(spacing: 6) {
                        Text("MLX")
                            .font(.system(size: 9, weight: .bold))
                            .padding(.horizontal, 7)
                            .padding(.vertical, 3)
                            .background(Color.primary.opacity(0.055), in: Capsule())
                        if downloaded && selectedModelID == model.rawValue {
                            MacStatusBadge(
                                title: String(localized: "Runtime target", table: "ModelCenter"),
                                tint: MacDesignColor.success,
                                symbol: "checkmark"
                            )
                        }
                        if running {
                            MacStatusBadge(
                                title: String(localized: "Running", table: "ModelCenter"),
                                tint: MacDesignColor.brand,
                                symbol: "play.fill"
                            )
                        }
                    }
                    Text(model.description)
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 7) {
                            Label("256K", systemImage: "doc.text")
                            Text("·")
                            Text(String(localized: "Runtime", table: "ModelCenter") + " ~" + bytes(model.estimatedRuntimeBytesAt64K))
                            Text("·")
                            Text(String(localized: "Recommended memory", table: "ModelCenter") + " " + bytes(Int64(model.recommendedUnifiedMemoryBytes)))
                        }
                        VStack(alignment: .leading, spacing: 3) {
                            Label("256K", systemImage: "doc.text")
                            Text(String(localized: "Runtime", table: "ModelCenter") + " ~" + bytes(model.estimatedRuntimeBytesAt64K))
                            Text(String(localized: "Recommended memory", table: "ModelCenter") + " " + bytes(Int64(model.recommendedUnifiedMemoryBytes)))
                        }
                    }
                    .font(.system(size: 10, weight: .medium))
                    .foregroundStyle(model.isRecommendedForCurrentDevice ? Color.secondary : MacDesignColor.warning)
                    Text(String(localized: "Estimated download", table: "ModelCenter") + " · \(bytes(model.estimatedSize))")
                        .font(.system(size: 10, design: .monospaced))
                        .foregroundStyle(.secondary)
                }
                Spacer(minLength: 0)
            }

            if downloaded {
                MacLocalEngineSetupView(acquisition: acquisition, engine: .mlx, modelDownloaded: true)
            }
            Divider().opacity(0.45)

            ViewThatFits(in: .horizontal) {
                HStack(spacing: 9) { modelActions(model, downloaded: downloaded, running: running) }
                VStack(alignment: .leading, spacing: 9) { modelActions(model, downloaded: downloaded, running: running) }
            }
            .controlSize(.regular)
        }
        .padding(.vertical, 12)
        .frame(maxWidth: .infinity, alignment: .topLeading)
        .overlay(alignment: .bottom) {
            Rectangle().fill(MacDesignColor.borderSubtle).frame(height: 0.5)
        }
    }

    private func installedModelCard(_ profile: MacLocalModelProfile) -> some View {
        let running = MacMLXOpenAIService.shared.isRunning(profile)
        let starting = MacMLXOpenAIService.shared.status.isStarting
            && MacMLXOpenAIService.shared.status.modelID == profile.id
        let selected = selectedModelID == profile.id
        return VStack(alignment: .leading, spacing: 11) {
            HStack(alignment: .top, spacing: 13) {
                Image(systemName: "checkmark.seal.fill")
                    .font(.system(size: 18, weight: .medium))
                    .foregroundStyle(MacDesignColor.success)
                    .frame(width: 20, height: 20)
                VStack(alignment: .leading, spacing: 5) {
                    Text(profile.displayName)
                        .font(.system(size: 14, weight: .semibold))
                        .fixedSize(horizontal: false, vertical: true)
                    HStack(spacing: 6) {
                        Text(verbatim: profile.engine?.title ?? profile.runtime).font(.system(size: 9, weight: .bold)).padding(.horizontal, 7).padding(.vertical, 3)
                            .background(Color.primary.opacity(0.055), in: Capsule())
                        if selected {
                            MacStatusBadge(
                                title: String(localized: "Runtime target", table: "ModelCenter"),
                                tint: MacDesignColor.success,
                                symbol: "checkmark"
                            )
                        }
                        if running {
                            MacStatusBadge(
                                title: String(localized: "Running", table: "ModelCenter"),
                                tint: MacDesignColor.brand,
                                symbol: "play.fill"
                            )
                        }
                        if starting {
                            HStack(spacing: 4) {
                                ProgressView().controlSize(.mini)
                                Text(String(localized: "Starting", table: "ModelCenter").uppercased())
                            }
                            .font(.system(size: 9, weight: .bold))
                            .foregroundStyle(MacDesignColor.brand)
                        }
                    }
                    if let repository = profile.repository {
                        Text(verbatim: repository).font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
                    }
                    Text(verbatim: [String(localized: "Context window", table: "ModelCenter") + " " + profile.contextTokens.formatted(),
                                    profile.downloadText, profile.format.uppercased()].joined(separator: " · "))
                        .font(.caption).foregroundStyle(.secondary)
                }
                Spacer(minLength: 0)
            }
            if let engine = profile.engine {
                MacLocalEngineSetupView(acquisition: acquisition, engine: engine, modelDownloaded: true) {
                    hubEngine = .mlx
                    acquisition.query = ""
                    showsAcquisition = true
                }
            }
            Divider().opacity(0.45)
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 9) { installedModelActions(profile, selected: selected, running: running, starting: starting) }
                VStack(alignment: .leading, spacing: 9) { installedModelActions(profile, selected: selected, running: running, starting: starting) }
            }
        }
        .padding(.vertical, 12)
        .frame(maxWidth: .infinity, alignment: .topLeading)
        .overlay(alignment: .bottom) {
            Rectangle().fill(MacDesignColor.borderSubtle).frame(height: 0.5)
        }
    }

    @ViewBuilder
    private func installedModelActions(
        _ profile: MacLocalModelProfile,
        selected: Bool,
        running: Bool,
        starting: Bool
    ) -> some View {
                if running {
                    Button(action: stopLocalModel) {
                        Label(String(localized: "local.models.action.stop"), systemImage: "stop.fill")
                    }
                    .buttonStyle(MacActionButtonStyle())
                } else {
                    Button { switchAndStart(profile) } label: {
                        if starting {
                            HStack(spacing: 6) {
                                ProgressView().controlSize(.small)
                                Text(String(localized: "Starting", table: "ModelCenter") + "…")
                            }
                        } else {
                            Label(String(localized: "local.models.action.switch_and_use"), systemImage: "play.fill")
                        }
                    }
                    .buttonStyle(.nolaProminent)
                    .disabled(!engineReady(for: profile) || MacMLXOpenAIService.shared.status.isStarting)
                }
                chatButton(profile, running: running)
                Button {
                    parameterRoute = MacModelParametersRoute(modelName: profile.id, isLocal: true, displayName: profile.displayName)
                } label: {
                    Label(String(localized: "Parameters…", table: "ModelCenter"), systemImage: "slider.horizontal.3")
                }
                Menu {
                    Button(String(localized: "Reveal", table: "ModelCenter")) { if let directory = profile.installedDirectory { NSWorkspace.shared.activateFileViewerSelecting([directory]) } }
                    Divider()
                    Button(String(localized: "Delete", table: "ModelCenter"), role: .destructive) { dynamicDeletionTarget = profile }
                        .disabled(running || starting)
                } label: { Label(String(localized: "More"), systemImage: "ellipsis") }
                .menuStyle(.borderlessButton)
    }

    @ViewBuilder
    private func modelActions(_ model: ModelDownloader.ModelType, downloaded: Bool, running: Bool) -> some View {
        if downloaded {
            if running {
                Button(action: stopLocalModel) {
                    Label(String(localized: "local.models.action.stop"), systemImage: "stop.fill")
                }
                .buttonStyle(MacActionButtonStyle())
            } else {
                Button {
                    switchAndStart(model)
                } label: {
                    HStack(spacing: 6) {
                        if startingModel == model {
                            ProgressView().controlSize(.small)
                        }
                        Label(String(localized: "local.models.action.switch_and_use"), systemImage: "play.fill")
                    }
                }
                .buttonStyle(.nolaProminent)
                .disabled(startingModel != nil || MacMLXOpenAIService.shared.status.isStarting)
            }
            if let profile = MacLocalModelProfile.all.first(where: { $0.id == model.rawValue }) {
                chatButton(profile, running: running)
            }
            Button {
                parameterRoute = MacModelParametersRoute(
                    modelName: model.mlxModelName ?? model.rawValue,
                    isLocal: true,
                    displayName: model.displayName
                )
            } label: {
                Label(String(localized: "Parameters…", table: "ModelCenter"), systemImage: "slider.horizontal.3")
            }
            Menu {
                Button(String(localized: "Reveal", table: "ModelCenter")) {
                    NSWorkspace.shared.activateFileViewerSelecting([downloader.getModelPath(for: model)])
                }
                Divider()
                Button(String(localized: "Delete", table: "ModelCenter"), role: .destructive) {
                    deletionTarget = model
                }
                .disabled(running || (MacMLXOpenAIService.shared.status.isStarting
                    && MacMLXOpenAIService.shared.status.modelID == model.rawValue))
            } label: {
                Label(String(localized: "More"), systemImage: "ellipsis")
            }
            .menuStyle(.borderlessButton)
        } else {
            Button {
                download(model)
            } label: {
                Label(String(localized: "Download a model", table: "ModelCenter"), systemImage: "arrow.down")
            }
                .buttonStyle(.nolaProminent)
                .accessibilityIdentifier("local-acquire-preset-" + model.rawValue)
                .disabled(downloader.isDownloading)
        }
    }

    private var runningModel: ModelDownloader.ModelType? {
        ModelDownloader.ModelType.allCases.first { model in
            guard let profile = MacLocalModelProfile.all.first(where: { $0.id == model.rawValue }) else { return false }
            return MacMLXOpenAIService.shared.isRunning(profile)
        }
    }

    private var runningModelProfile: MacLocalModelProfile? {
        (MacLocalModelProfile.all + installedProfiles).first(where: MacMLXOpenAIService.shared.isRunning)
    }

    private var storageCard: some View {
        HStack {
            Label(String(localized: "Local model storage", table: "ModelCenter"), systemImage: "internaldrive")
                .font(.system(size: 11.5, weight: .medium))
            Spacer()
            Text(bytes(downloader.diskUsage))
                .font(.system(size: 11, design: .monospaced))
                .foregroundStyle(.secondary)
        }
        .padding(14)
        .macPanel()
    }

    private var statusTitle: String {
        switch downloader.state {
        case .notDownloaded: return String(localized: "No local model downloaded", table: "ModelCenter")
        case .downloading: return String(localized: "Downloading model", table: "ModelCenter")
        case .downloaded: return String(localized: "Downloaded · not running", table: "ModelCenter")
        case .failed: return String(localized: "Download failed", table: "ModelCenter")
        case .paused: return String(localized: "Download paused", table: "ModelCenter")
        }
    }

    private func runtimeStatusTitle(_ runtime: MacLocalModelRuntimeStatus) -> String {
        switch runtime.phase {
        case .startingService, .loadingWeights:
            return String(localized: "Starting", table: "ModelCenter") + " " + (runtime.displayName ?? "")
        case .ready:
            return (runtime.displayName ?? String(localized: "Local model ready", table: "ModelCenter"))
                + " · " + String(localized: "Running", table: "ModelCenter")
        case .failed:
            return String(localized: "Local model failed to start", table: "ModelCenter")
        case .idle:
            return statusTitle
        }
    }

    private func runtimeStatusDetail(_ runtime: MacLocalModelRuntimeStatus) -> String {
        runtime.phase == .loadingWeights
            ? String(localized: "Loading model weights", table: "ModelCenter")
            : String(localized: "Starting local model service", table: "ModelCenter")
    }

    private func runtimeElapsedText(_ runtime: MacLocalModelRuntimeStatus, now: Date) -> String {
        let seconds = max(0, Int(now.timeIntervalSince(runtime.startedAt ?? now)))
        return String(format: "%02d:%02d", seconds / 60, seconds % 60)
    }

    @ViewBuilder
    private var downloadControls: some View {
        if case .downloading = downloader.state {
            Button(action: downloader.pauseDownload) {
                Label(String(localized: "Pause", table: "ModelCenter"), systemImage: "pause.fill")
            }
            Button(role: .destructive) {
                showsCancelDownloadConfirmation = true
            } label: {
                Label(String(localized: "Cancel", table: "ModelCenter"), systemImage: "xmark")
            }
        } else if case .paused = downloader.state {
            Button(action: downloader.resumeDownload) {
                Label(String(localized: "Resume", table: "ModelCenter"), systemImage: "play.fill")
            }
                .buttonStyle(.nolaProminent)
            Button(role: .destructive) {
                showsCancelDownloadConfirmation = true
            } label: {
                Label(String(localized: "Cancel", table: "ModelCenter"), systemImage: "xmark")
            }
        }
    }

    private var downloadSourcePicker: some View {
        MacSegmentedTabBar(
            options: ["huggingface", "modelscope"],
            selection: $hubSource
        ) { value in
            value == "huggingface" ? "Hugging Face" : "ModelScope"
        }
        .disabled(downloader.isDownloading)
    }

    private var statusSymbol: String {
        switch downloader.state {
        case .notDownloaded: return "arrow.down.circle"
        case .downloading: return "arrow.down.circle.fill"
        case .downloaded: return "checkmark.circle.fill"
        case .failed: return "exclamationmark.triangle.fill"
        case .paused: return "pause.circle.fill"
        }
    }

    private var statusTint: Color {
        switch downloader.state {
        case .notDownloaded: return .secondary
        case .downloading: return MacDesignColor.brand
        case .downloaded: return MacDesignColor.success
        case .failed, .paused: return MacDesignColor.warning
        }
    }

    private func download(_ model: ModelDownloader.ModelType) {
        errorMessage = nil
        if !acquisition.downloading {
            let repository = hubSource == "modelscope"
                ? URL(string: model.modelscopeURL)?.pathComponents.suffix(2).joined(separator: "/") ?? model.huggingfaceRepo
                : model.huggingfaceRepo
            if let installed = installedProfiles.first(where: { $0.engine == .mlx && $0.repository == repository }) {
                inspectedModelID = installed.id
                showsCompactDetail = true
                return
            }
            hubEngine = .mlx
            acquisition.query = repository
            acquisition.updateInputs(engine: .mlx, source: hubSource)
        }
        showsAcquisition = true
    }

    private func startLocalModel(_ model: ModelDownloader.ModelType) {
        guard let profile = MacLocalModelProfile.all.first(where: { $0.id == model.rawValue }) else { return }
        errorMessage = nil
        startingModel = model
        Task {
            do {
                _ = try await MacMLXOpenAIService.shared.start(profile)
            } catch {
                errorMessage = error.localizedDescription
            }
            await MainActor.run {
                startingModel = nil
                runtimeRefreshID = UUID()
                NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
            }
        }
    }

    private func engineReady(for profile: MacLocalModelProfile) -> Bool {
        profile.engine.flatMap { acquisition.engines[$0]?.ready } ?? false
    }

    private func chatButton(_ profile: MacLocalModelProfile, running: Bool) -> some View {
        Button {
            openLocalChat(profile)
        } label: {
            Label(String(localized: "Chat with this model", table: "ModelCenter"), systemImage: "bubble.left")
        }
        .buttonStyle(.nolaProminent)
        .disabled(openingChatID != nil || !engineReady(for: profile) || (runningModelProfile != nil && !running)
            || MacMLXOpenAIService.shared.status.isStarting)
        .accessibilityIdentifier("local-model-chat-" + profile.id)
    }

    private func openLocalChat(_ profile: MacLocalModelProfile) {
        guard openingChatID == nil, engineReady(for: profile) else { return }
        openingChatID = profile.id
        errorMessage = nil
        Task {
            defer { openingChatID = nil }
            do {
                let application = preference.store.application
                _ = try await MacMLXOpenAIService.shared.start(profile, applicationPort: application)
                let conversation = try MacCanonicalConversationRepository(store: application).createEmptyConversation(localModel: profile)
                if let openConversation { openConversation(conversation.id) } else { openWindow(value: conversation.id) }
            } catch {
                errorMessage = error.localizedDescription
            }
        }
    }

    private func switchAndStart(_ model: ModelDownloader.ModelType) {
        guard let profile = MacLocalModelProfile.all.first(where: { $0.id == model.rawValue }) else { return }
        if runningModelProfile != nil && runningModelProfile?.id != profile.id {
            MacMLXOpenAIService.shared.stop()
        }
        do {
            try MacLocalModelConfigurationStore.shared.select(model)
            selectedModelID = model.rawValue
        } catch {
            errorMessage = error.localizedDescription
            return
        }
        startLocalModel(model)
    }

    private func switchAndStart(_ profile: MacLocalModelProfile) {
        if runningModelProfile != nil && runningModelProfile?.id != profile.id {
            MacMLXOpenAIService.shared.stop()
        }
        do {
            try MacLocalModelConfigurationStore.shared.select(profile)
            selectedModelID = profile.id
        } catch {
            errorMessage = error.localizedDescription
            return
        }
        startLocalProfile(profile)
    }

    private func startLocalProfile(_ profile: MacLocalModelProfile) {
        errorMessage = nil
        runtimeRefreshID = UUID()
        Task {
            do { _ = try await MacMLXOpenAIService.shared.start(profile) }
            catch { errorMessage = error.localizedDescription }
            await MainActor.run {
                runtimeRefreshID = UUID()
                NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
            }
        }
    }

    private func stopLocalModel() {
        MacMLXOpenAIService.shared.stop()
        runtimeRefreshID = UUID()
        NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
    }

    private func bytes(_ value: Int64) -> String {
        MacLocalModelAcquisition.formatGigabytes(value)
    }
}
