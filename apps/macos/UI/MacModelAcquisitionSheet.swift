// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

struct MacModelAcquisitionSheet: View {
    @ObservedObject var acquisition: MacLocalModelAcquisition
    @Binding var source: String
    @AppStorage("nola.local-model.engine") private var engine = MacLocalInferenceEngine.defaultForMac
    @State private var suppressAutomaticSearch = false
    @State private var cancelTargetDownloadID: String?
    @FocusState private var nameFocused: Bool
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(alignment: .firstTextBaseline) {
                Text(String(localized: "Download a model", table: "ModelCenter"))
                    .font(.title2.bold())
                Spacer()
                Button {
                    Task {
                        await acquisition.loadHardware(force: true)
                        acquisition.checkEngine(engine, force: true)
                        acquisition.recommend(engine: engine, source: source, name: acquisition.query, force: true)
                    }
                } label: {
                    Label(String(localized: "Refresh", table: "ModelCenter"), systemImage: "arrow.clockwise")
                        .font(.caption.weight(.medium))
                }
                .buttonStyle(.borderless)
                .disabled(acquisition.busy)
                .help(String(localized: "Refresh recommendations and hardware status", table: "ModelCenter"))
                .accessibilityIdentifier("local-acquire-refresh")
            }

            // Unified Search + Direct URL / owner/repo bar
            HStack(spacing: 8) {
                Image(systemName: "magnifyingglass")
                    .foregroundStyle(.secondary)
                TextField(
                    String(localized: "Model name", table: "ModelCenter"),
                    text: $acquisition.query,
                    prompt: Text(String(localized: "local.acquire.search_prompt"))
                )
                .textFieldStyle(.plain)
                .focused($nameFocused)
                .accessibilityLabel(String(localized: "Model name", table: "ModelCenter"))
                .accessibilityIdentifier("local-acquire-name")
                .onSubmit { recommend() }
                if !acquisition.query.isEmpty {
                    Button {
                        acquisition.query = ""
                    } label: {
                        Image(systemName: "xmark.circle.fill")
                            .foregroundStyle(.tertiary)
                    }
                    .buttonStyle(.plain)
                    .help(String(localized: "Clear", table: "ModelCenter"))
                }
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .background(MacDesignColor.panel, in: Capsule(style: .continuous))
            .overlay {
                Capsule(style: .continuous)
                    .strokeBorder(nameFocused ? MacDesignColor.brand : MacDesignColor.glassRim, lineWidth: nameFocused ? 1.5 : 1)
            }

            compactEnvironmentBar

            if !acquisition.activeDownloadList.isEmpty {
                activeDownloadsStrip
            }

            MacLocalEngineSetupView(acquisition: acquisition, engine: engine, modelDownloaded: false) {
                acquisition.query = ""
                engine = .mlx
            }

            switch acquisition.phase {
            case .idle, .installed:
                EmptyView()
            case .searching:
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    Text(String(localized: "Finding compatible models…", table: "ModelCenter"))
                        .foregroundStyle(.secondary)
                }
                .padding(.vertical, 6)
            case .choosing:
                if acquisition.candidates.isEmpty {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(String(localized: "No compatible model found", table: "ModelCenter"))
                            .font(.callout.weight(.medium))
                        if let reason = acquisition.reason {
                            Text(verbatim: reason).font(.callout).foregroundStyle(.secondary)
                        }
                    }
                    .padding(.vertical, 6)
                } else {
                    Divider()
                    if let origin = acquisition.recommendationSource, ["modelfit", "hub", "mixed"].contains(origin) {
                        HStack(spacing: 8) {
                            if origin != "hub" {
                                Link("ModelFit · CC BY 4.0", destination: URL(string: "https://modelfit.io/data/")!)
                            }
                            if origin != "modelfit" {
                                Text(verbatim: String(localized: "Recommended from", table: "ModelCenter") + " " +
                                    (source == "modelscope" ? "ModelScope" : "Hugging Face"))
                                    .foregroundStyle(.secondary)
                            }
                        }
                        .font(.caption)
                    }
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: 10) {
                            ForEach(Array(acquisition.candidates.enumerated()), id: \.element.stableRowID) { index, candidate in
                                candidateRow(candidate, index: index)
                            }
                        }
                        .padding(.vertical, 2)
                    }
                    .frame(minHeight: 160, maxHeight: min(360, max(180, CGFloat(acquisition.candidates.count) * 140)))
                }
            case .failed(let detail):
                failureCard(detail: detail)
            }

            HStack {
                if acquisition.busy {
                    Button(String(localized: "Cancel", table: "ModelCenter")) {
                        suppressAutomaticSearch = true
                        acquisition.reset()
                    }
                }
                Spacer()
                Button(String(localized: "Close", table: "ModelCenter")) { dismiss() }
                    .keyboardShortcut(.cancelAction)
                if !acquisition.busy && (acquisition.phase != .choosing || acquisition.candidates.isEmpty) {
                    Button(String(localized: "Find recommendations", table: "ModelCenter"), action: recommend)
                        .buttonStyle(.nolaProminent)
                        .keyboardShortcut(.defaultAction)
                        .accessibilityIdentifier("local-acquire-submit")
                }
            }
        }
        .padding(24)
        .frame(minWidth: 580, idealWidth: 660)
        .alert(
            String(localized: "Cancel Model Download?", table: "ModelCenter"),
            isPresented: Binding(
                get: { cancelTargetDownloadID != nil },
                set: { if !$0 { cancelTargetDownloadID = nil } }
            )
        ) {
            Button(String(localized: "Keep Downloading", table: "ModelCenter"), role: .cancel) {
                cancelTargetDownloadID = nil
            }
            Button(String(localized: "Cancel Download", table: "ModelCenter"), role: .destructive) {
                if let id = cancelTargetDownloadID {
                    acquisition.cancelDownload(id: id)
                }
                cancelTargetDownloadID = nil
            }
        } message: {
            Text(String(localized: "Partial download progress will be discarded.", table: "ModelCenter"))
        }
        .onAppear { nameFocused = true }
        .task {
            acquisition.updateInputs(engine: engine, source: source)
            await acquisition.loadHardware()
            if !Task.isCancelled && !suppressAutomaticSearch {
                acquisition.recommendOnOpen(engine: engine, source: source)
            }
        }
        .onChange(of: acquisition.query) { _, newValue in
            let parsed = MacLocalModelAcquisition.parseDirectInput(newValue)
            if let detectedSource = parsed.source {
                if source != detectedSource {
                    source = detectedSource
                }
                if parsed.query != newValue {
                    acquisition.query = parsed.query
                    return
                }
            }
            inputsChanged()
        }
        .onChange(of: engine) { inputsChanged() }
        .onChange(of: source) { inputsChanged() }
    }

    private var activeDownloadsStrip: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                Image(systemName: "arrow.down.circle.fill")
                    .font(.caption)
                    .foregroundStyle(MacDesignColor.brand)
                Text(String(format: String(localized: "local.acquire.active_downloads_count"), acquisition.inFlightDownloadCount))
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
                Spacer()
            }
            ForEach(acquisition.activeDownloadList) { task in
                activeDownloadStripRow(task)
            }
        }
        .padding(12)
        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
                .strokeBorder(MacDesignColor.glassRim, lineWidth: 1)
        }
        .accessibilityIdentifier("local-acquire-active-downloads")
    }

    @ViewBuilder
    private func activeDownloadStripRow(_ task: MacLocalModelAcquisition.DownloadTaskState) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 8) {
                Text(verbatim: task.candidate.displayTitle)
                    .font(.caption.weight(.semibold))
                    .lineLimit(1)
                downloadStatusLabel(task.status)
                Spacer()
                switch task.status {
                case .queued, .downloading, .verifying:
                    if task.totalBytes > 0 {
                        Text("\(Int((task.fraction * 100).rounded()))%")
                            .font(.caption.weight(.semibold).monospacedDigit())
                            .foregroundStyle(MacDesignColor.brand)
                    }
                    Button(String(localized: "Cancel", table: "ModelCenter"), role: .destructive) {
                        cancelTargetDownloadID = task.id
                    }
                    .buttonStyle(.borderless)
                    .controlSize(.mini)
                case .failed:
                    Button(String(localized: "Retry", table: "ModelCenter")) {
                        acquisition.retryDownload(id: task.id)
                    }
                    .buttonStyle(.borderless)
                    .controlSize(.mini)
                    Button {
                        acquisition.dismissDownload(id: task.id)
                    } label: {
                        Image(systemName: "xmark")
                    }
                    .buttonStyle(.borderless)
                    .controlSize(.mini)
                case .completed:
                    Image(systemName: "checkmark.circle.fill")
                        .foregroundStyle(MacDesignColor.success)
                        .font(.caption)
                    Button {
                        acquisition.dismissDownload(id: task.id)
                    } label: {
                        Image(systemName: "xmark")
                    }
                    .buttonStyle(.borderless)
                    .controlSize(.mini)
                }
            }
            if task.status.isActive {
                if task.totalBytes > 0 {
                    ProgressView(value: task.fraction)
                        .controlSize(.small)
                    downloadMetricsRow(task)
                } else {
                    ProgressView().controlSize(.mini)
                }
            } else if case .failed(let detail) = task.status {
                Text(verbatim: detail)
                    .font(.caption2)
                    .foregroundStyle(MacDesignColor.danger)
                    .lineLimit(2)
            }
        }
    }

    private func downloadMetricsRow(_ task: MacLocalModelAcquisition.DownloadTaskState) -> some View {
        HStack(spacing: 6) {
            Text(verbatim: "\(MacLocalModelAcquisition.formatGigabytes(task.receivedBytes)) / \(MacLocalModelAcquisition.formatGigabytes(task.totalBytes))")
            if task.speedBytesPerSecond > 0 {
                Text("·")
                Text(verbatim: "\(MacLocalModelAcquisition.formatGigabytes(Int64(task.speedBytesPerSecond)))/s")
            }
            if let eta = MacLocalModelAcquisition.formatETA(task.estimatedRemainingSeconds) {
                Text("·")
                Text(String(localized: "local.acquire.remaining") + " " + eta)
            }
            Spacer()
        }
        .font(.caption2.monospacedDigit())
        .foregroundStyle(.secondary)
    }

    @ViewBuilder
    private func downloadStatusLabel(_ status: MacLocalModelAcquisition.DownloadTaskState.Status) -> some View {
        switch status {
        case .queued:
            Text(String(localized: "local.acquire.status.queued"))
                .font(.caption2)
                .foregroundStyle(.secondary)
        case .downloading:
            EmptyView()
        case .verifying:
            Text(String(localized: "local.acquire.status.verifying"))
                .font(.caption2.weight(.medium))
                .foregroundStyle(MacDesignColor.brand)
        case .failed:
            Text(String(localized: "Download failed", table: "ModelCenter"))
                .font(.caption2.weight(.medium))
                .foregroundStyle(MacDesignColor.danger)
        case .completed:
            Text(String(localized: "local.acquire.status.installed"))
                .font(.caption2.weight(.medium))
                .foregroundStyle(MacDesignColor.success)
        }
    }

    private var compactEnvironmentBar: some View {
        VStack(alignment: .leading, spacing: 8) {
            hardwarePill
            HStack(spacing: 8) {
                HStack(spacing: 0) {
                    MacSegmentedTabBar(
                        options: ["modelscope", "huggingface"],
                        selection: $source
                    ) { value in
                        value == "modelscope" ? "ModelScope" : "Hugging Face"
                    }
                }
                .accessibilityElement(children: .contain)
                .accessibilityIdentifier("local-acquire-source")

                HStack(spacing: 0) {
                    MacSegmentedTabBar(
                        options: Array(MacLocalInferenceEngine.allCases),
                        selection: $engine
                    ) { value in
                        value.title
                    }
                }
                .accessibilityElement(children: .contain)
                .accessibilityIdentifier("local-acquire-engine")
            }
        }
    }

    private var hardwarePill: some View {
        HStack(spacing: 6) {
            Image(systemName: "desktopcomputer")
                .font(.caption)
                .foregroundStyle(.secondary)
            if let hw = acquisition.hardware {
                Text(verbatim: compactHardwareText(hw))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            } else if let message = acquisition.hardwareError {
                Text(verbatim: message)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            } else {
                ProgressView().controlSize(.mini)
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 5)
        .background(MacDesignColor.subtleFill, in: Capsule())
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("local-acquire-hardware")
    }

    private func compactHardwareText(_ hw: MacModelAcquisitionEvent.Hardware) -> String {
        var parts: [String] = []
        if let cpu = hw.cpu, !cpu.isEmpty {
            parts.append(cpu)
        }
        if let memory = hw.memoryBytes {
            let format = hw.unifiedMemory
                ? String(localized: "%@ unified memory", table: "ModelCenter")
                : String(localized: "%@ RAM", table: "ModelCenter")
            parts.append(String(format: format, MacLocalModelAcquisition.formatGigabytes(memory)))
        }
        if let disk = hw.freeDiskBytes {
            parts.append(String(format: String(localized: "%@ disk space available", table: "ModelCenter"), MacLocalModelAcquisition.formatGigabytes(disk)))
        }
        return parts.isEmpty ? String(localized: "This Mac", table: "ModelCenter") : parts.joined(separator: " · ")
    }

    private func candidateRow(_ candidate: MacModelAcquisitionEvent.Candidate, index: Int) -> some View {
        let fit = candidate.fitBadge(deviceMemoryBytes: acquisition.hardware?.memoryBytes)
        let download = acquisition.downloadState(for: candidate)
        return VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 12) {
                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 6) {
                        Text(verbatim: candidate.displayTitle)
                            .font(.headline)
                            .lineLimit(1)
                        Text(fit.label)
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(fit.isComfortable ? MacDesignColor.success : MacDesignColor.warning)
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(
                                (fit.isComfortable ? MacDesignColor.success : MacDesignColor.warning).opacity(0.12),
                                in: Capsule()
                            )
                    }
                    HStack(spacing: 10) {
                        Label(MacLocalModelAcquisition.formatGigabytes(candidate.downloadBytes), systemImage: "arrow.down.circle")
                        Text("·")
                        Text(String(localized: "local.acquire.estimated_memory") + " " + MacLocalModelAcquisition.formatGigabytes(candidate.estimatedMemoryBytes))
                    }
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(.secondary)
                }
                Spacer(minLength: 8)
                candidateActionControl(candidate: candidate, download: download, index: index)
            }

            if let download {
                if download.status.isActive {
                    VStack(alignment: .leading, spacing: 4) {
                        HStack {
                            downloadStatusLabel(download.status)
                            Spacer()
                            if download.totalBytes > 0 {
                                Text("\(Int((download.fraction * 100).rounded()))%")
                                    .font(.caption.weight(.semibold).monospacedDigit())
                                    .foregroundStyle(MacDesignColor.brand)
                            }
                        }
                        if download.totalBytes > 0 {
                            ProgressView(value: download.fraction)
                            downloadMetricsRow(download)
                        } else {
                            ProgressView().controlSize(.small)
                        }
                    }
                } else if case .failed(let detail) = download.status {
                    Text(verbatim: detail)
                        .font(.caption)
                        .foregroundStyle(MacDesignColor.danger)
                        .textSelection(.enabled)
                }
            }

            DisclosureGroup(String(localized: "local.acquire.technical_details")) {
                VStack(alignment: .leading, spacing: 4) {
                    Text(verbatim: candidate.repository)
                        .font(.caption.monospaced())
                        .foregroundStyle(.secondary)
                        .textSelection(.enabled)
                    if let variant = candidate.variant {
                        Text(verbatim: variant)
                            .font(.caption.monospaced())
                            .foregroundStyle(.secondary)
                            .textSelection(.enabled)
                    }
                    Text(verbatim: [engine.title, source == "modelscope" ? "ModelScope" : "Hugging Face", deviceLabel(candidate.device)]
                        .compactMap { $0 }.joined(separator: " · "))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    Text(verbatim: candidate.contextDescription)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .accessibilityIdentifier("local-acquire-context-\(index)")
                }
                .padding(.top, 4)
            }
            .font(.caption)
            .foregroundStyle(.secondary)
            .disclosureGroupStyle(MacRowDisclosureStyle(isPlain: true))
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(MacDesignColor.panel, in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
                .strokeBorder(MacDesignColor.glassRim, lineWidth: 1)
        }
    }

    @ViewBuilder
    private func candidateActionControl(
        candidate: MacModelAcquisitionEvent.Candidate,
        download: MacLocalModelAcquisition.DownloadTaskState?,
        index: Int
    ) -> some View {
        if let download {
            switch download.status {
            case .queued, .downloading, .verifying:
                Button(String(localized: "Cancel", table: "ModelCenter"), role: .destructive) {
                    cancelTargetDownloadID = download.id
                }
                .controlSize(.small)
                .accessibilityIdentifier("local-acquire-cancel-\(index)")
            case .failed:
                Button {
                    acquisition.retryDownload(id: download.id)
                } label: {
                    Label(String(localized: "Retry", table: "ModelCenter"), systemImage: "arrow.clockwise")
                }
                .buttonStyle(.nolaProminent)
                .controlSize(.small)
                .accessibilityIdentifier("local-acquire-retry-\(index)")
            case .completed:
                Label(String(localized: "local.acquire.status.installed"), systemImage: "checkmark.circle.fill")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(MacDesignColor.success)
            }
        } else {
            Button(String(localized: "Confirm download", table: "ModelCenter")) {
                acquisition.confirm(candidate, engine: engine, source: source)
            }
            .buttonStyle(.nolaProminent)
            .controlSize(.small)
            .accessibilityIdentifier("local-acquire-confirm-\(index)")
        }
    }

    private func failureCard(detail: String) -> some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: "exclamationmark.triangle.fill")
                .foregroundStyle(MacDesignColor.danger)
            VStack(alignment: .leading, spacing: 4) {
                Text(verbatim: detail)
                    .font(.callout)
                    .foregroundStyle(MacDesignColor.danger)
                    .textSelection(.enabled)
                    .accessibilityIdentifier("local-acquire-error")
            }
            Spacer(minLength: 8)
            Button {
                recommend()
            } label: {
                Label(String(localized: "Retry", table: "ModelCenter"), systemImage: "arrow.clockwise")
            }
            .buttonStyle(.nolaProminent)
            .controlSize(.small)
            .accessibilityIdentifier("local-acquire-retry")
        }
        .padding(16)
        .background(MacDesignColor.danger.opacity(0.08), in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
                .strokeBorder(MacDesignColor.glassRim, lineWidth: 1)
        }
    }

    private func deviceLabel(_ raw: String?) -> String? {
        switch raw {
        case "unified": return String(localized: "Unified memory", table: "ModelCenter")
        case "gpu": return "GPU"
        case "cpu": return "CPU"
        default: return nil
        }
    }

    private func recommend() {
        suppressAutomaticSearch = true
        acquisition.recommend(engine: engine, source: source, name: acquisition.query)
    }

    private func inputsChanged() {
        suppressAutomaticSearch = !acquisition.query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        acquisition.updateInputs(engine: engine, source: source)
        if !suppressAutomaticSearch {
            acquisition.recommendOnOpen(engine: engine, source: source)
        }
    }
}
