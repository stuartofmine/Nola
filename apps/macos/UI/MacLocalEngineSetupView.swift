// SPDX-License-Identifier: AGPL-3.0-only
import AppKit
import SwiftUI

struct MacLocalEngineSetupView: View {
    @ObservedObject var acquisition: MacLocalModelAcquisition
    let engine: MacLocalInferenceEngine
    let modelDownloaded: Bool
    var useMLX: (() -> Void)?
    @State private var selectedVariant = ""
    @State private var showsRemoveRuntimeConfirmation = false

    var body: some View {
        VStack(alignment: .leading, spacing: 7) {
            switch acquisition.engines[engine] {
            case nil, .checking:
                HStack {
                    ProgressView().controlSize(.small)
                    Text(String(localized: "Checking engine…", table: "ModelCenter"))
                }
            case .installing(let progress):
                installingContent(progress)
            case .removing:
                HStack {
                    ProgressView().controlSize(.small)
                    Text(String(format: String(localized: "Removing %@ runtime…", table: "ModelCenter"), engine.title))
                }
            case .detected(let status):
                statusContent(status)
            case .failed(let status, let message):
                HStack(alignment: .top, spacing: 8) {
                    Image(systemName: "exclamationmark.triangle.fill")
                        .foregroundStyle(MacDesignColor.danger)
                        .padding(.top, 2)
                    Text(verbatim: message)
                        .foregroundStyle(MacDesignColor.danger)
                        .textSelection(.enabled)
                        .accessibilityIdentifier("local-engine-error")
                }
                if let status { statusContent(status) } else { refresh }
            }
        }
        .font(.callout)
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            MacDesignColor.panel,
            in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
        )
        .overlay {
            RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
                .strokeBorder(MacDesignColor.glassRim, lineWidth: 1)
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("local-engine-status")
        .onChange(of: engine, initial: true) { _, value in
            selectedVariant = ""
            acquisition.checkEngine(value)
        }
        .onChange(of: currentDetectedStatus, initial: true) { oldStatus, newStatus in
            syncSelectedVariant(from: newStatus, previousInstalled: oldStatus?.installedVariant)
        }
        .alert(
            String(format: String(localized: "local.engine.remove_confirm.title"), engine.title),
            isPresented: $showsRemoveRuntimeConfirmation
        ) {
            Button(String(localized: "Cancel", table: "ModelCenter"), role: .cancel) {}
            Button(String(localized: "Remove", table: "ModelCenter"), role: .destructive) {
                acquisition.removeEngineRuntime(engine)
            }
        } message: {
            Text(String(format: String(localized: "local.engine.remove_confirm.message"), engine.title))
        }
    }

    @ViewBuilder
    private func installingContent(_ progress: MacLocalModelAcquisition.EngineInstallProgress) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                if progress.fraction == nil {
                    ProgressView().controlSize(.small)
                }
                Text(installPhaseLabel(progress.phase))
                    .font(.callout.weight(.medium))
                Spacer()
                if let fraction = progress.fraction {
                    Text("\(Int((fraction * 100).rounded()))%")
                        .font(.callout.weight(.semibold).monospacedDigit())
                        .foregroundStyle(MacDesignColor.brand)
                }
                Button(String(localized: "Cancel", table: "ModelCenter"), role: .destructive) {
                    acquisition.cancelEngineSetup(engine)
                }
                .controlSize(.small)
                .accessibilityIdentifier("local-engine-install-cancel")
            }
            if let fraction = progress.fraction {
                ProgressView(value: fraction)
            } else {
                ProgressView()
                    .progressViewStyle(.linear)
            }
            if let done = progress.downloadedBytes, let total = progress.totalBytes, total > 0 {
                HStack(spacing: 8) {
                    Text(verbatim: "\(MacLocalModelAcquisition.formatGigabytes(done)) / \(MacLocalModelAcquisition.formatGigabytes(total))")
                    if let speed = progress.speedBytesPerSec, speed > 0 {
                        Text("·")
                        Text(verbatim: MacLocalModelAcquisition.formatSpeed(speed))
                        if total > done, let eta = MacLocalModelAcquisition.formatETA(Double(total - done) / speed) {
                            Text("·")
                            Text(String(localized: "local.acquire.remaining") + " " + eta)
                        }
                    }
                    Spacer()
                }
                .font(.caption.monospacedDigit())
                .foregroundStyle(.secondary)
            }
        }
    }

    private func installPhaseLabel(_ rawPhase: String?) -> String {
        switch rawPhase?.lowercased() {
        case "verifying":
            return String(format: String(localized: "local.engine.phase.verifying"), engine.title)
        case "extracting", "unpacking":
            return String(format: String(localized: "local.engine.phase.extracting"), engine.title)
        case "installing":
            return String(format: String(localized: "local.engine.phase.installing"), engine.title)
        default:
            return String(format: String(localized: "Downloading %@ runtime…", table: "ModelCenter"), engine.title)
        }
    }

    private var currentDetectedStatus: MacModelAcquisitionEvent.EngineStatus? {
        switch acquisition.engines[engine] {
        case .detected(let status): return status
        case .failed(let status, _): return status
        default: return nil
        }
    }

    private func syncSelectedVariant(from status: MacModelAcquisitionEvent.EngineStatus?, previousInstalled: String?) {
        guard let variants = status?.availableVariants, !variants.isEmpty else { return }
        let preferred = status?.installedVariant ?? status?.recommendedVariant ?? variants[0].id
        if selectedVariant.isEmpty
            || !variants.contains(where: { $0.id == selectedVariant })
            || status?.installedVariant != previousInstalled {
            selectedVariant = preferred
        }
    }

    @ViewBuilder private func statusContent(_ status: MacModelAcquisitionEvent.EngineStatus) -> some View {
        HStack(spacing: 8) {
            Label(status.ready
                ? String(format: String(localized: "%@ is ready", table: "ModelCenter"), engine.title)
                : String(format: String(localized: "%@ is not ready", table: "ModelCenter"), engine.title),
                  systemImage: status.ready ? "checkmark.circle" : "exclamationmark.circle")
            if status.ready, let pill = activeVariantPillText(status) {
                Text(verbatim: pill)
                    .font(.system(size: 10, weight: .medium, design: .monospaced))
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 7)
                    .padding(.vertical, 2.5)
                    .background(Color.primary.opacity(0.06), in: Capsule())
                    .accessibilityIdentifier("local-engine-active-variant")
            }
            Spacer()
            refresh
        }
        if engine == .llamaCpp, let variants = status.availableVariants, !variants.isEmpty {
            if !status.ready {
                Text(detail(status.reason)).foregroundStyle(.secondary)
            }
            llamaCppVariantControls(status: status, variants: variants)
            if !status.ready {
                secondaryFallbackActions(status)
            }
        } else if !status.ready {
            Text(detail(status.reason)).foregroundStyle(.secondary)
            HStack(spacing: 12) {
                if status.canInstall {
                    Button(String(format: String(localized: "Install %@", table: "ModelCenter"), engine.title)) {
                        acquisition.setupEngine(engine)
                    }
                    .disabled(acquisition.engineOperations.contains(engine))
                    .accessibilityIdentifier("local-engine-install")
                }
                secondaryFallbackActions(status)
            }
        }
    }

    @ViewBuilder
    private func llamaCppVariantControls(
        status: MacModelAcquisitionEvent.EngineStatus,
        variants: [MacModelAcquisitionEvent.EngineVariant]
    ) -> some View {
        let effectiveSelection = variants.contains(where: { $0.id == selectedVariant })
            ? selectedVariant
            : (status.installedVariant ?? status.recommendedVariant ?? variants[0].id)
        let isSwitching = status.ready && status.installedVariant != nil && effectiveSelection != status.installedVariant
        let showPrimaryAction = !status.ready || isSwitching || status.installedVariant == nil
        let isBusy = acquisition.engineOperations.contains(engine)

        HStack(spacing: 10) {
            Picker(String(localized: "Runtime variant", table: "ModelCenter"), selection: Binding(
                get: { effectiveSelection },
                set: { selectedVariant = $0 }
            )) {
                ForEach(variants) { variant in
                    Text(variantLabel(variant, recommendedID: status.recommendedVariant))
                        .tag(variant.id)
                }
            }
            .labelsHidden()
            .pickerStyle(.menu)
            .disabled(isBusy)
            .accessibilityIdentifier("local-engine-variant-picker")

            if showPrimaryAction {
                Button(isSwitching
                    ? String(localized: "Switch", table: "ModelCenter")
                    : String(localized: "Download & Install", table: "ModelCenter")) {
                    acquisition.setupEngine(engine, variant: effectiveSelection)
                }
                .disabled(isBusy || effectiveSelection.isEmpty)
                .accessibilityIdentifier("local-engine-install")
            }

            if status.managed == true {
                Button(String(localized: "Remove", table: "ModelCenter"), role: .destructive) {
                    showsRemoveRuntimeConfirmation = true
                }
                .disabled(isBusy)
                .accessibilityIdentifier("local-engine-remove")
            }
        }
    }

    @ViewBuilder
    private func secondaryFallbackActions(_ status: MacModelAcquisitionEvent.EngineStatus) -> some View {
        HStack(spacing: 12) {
            if let raw = status.guideUrl, let url = URL(string: raw), url.scheme == "https", url.host != nil {
                Link(String(localized: "Installation guide", table: "ModelCenter"), destination: url)
            }
            #if arch(arm64)
            if engine != .mlx, !status.canInstall, let useMLX {
                Button(String(localized: "Use built-in MLX", table: "ModelCenter"), action: useMLX)
                    .accessibilityIdentifier("local-engine-use-mlx")
            }
            #endif
        }
    }

    private func activeVariantPillText(_ status: MacModelAcquisitionEvent.EngineStatus) -> String? {
        let variantPart = status.installedVariant?.trimmingCharacters(in: .whitespacesAndNewlines)
        let releasePart = status.releaseTag?.trimmingCharacters(in: .whitespacesAndNewlines)
        let parts = [variantPart, releasePart].compactMap { value in
            value.flatMap { $0.isEmpty ? nil : $0 }
        }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }

    private func variantLabel(_ variant: MacModelAcquisitionEvent.EngineVariant, recommendedID: String?) -> String {
        let isRecommended = variant.recommended == true || variant.id == recommendedID
        if isRecommended {
            return "\(variant.label) (\(String(localized: "Recommended", table: "ModelCenter")))"
        }
        return variant.label
    }

    private var refresh: some View {
        Button { acquisition.checkEngine(engine, force: true) } label: {
            Image(systemName: "arrow.clockwise")
                .frame(width: 22, height: 22)
                .accessibilityLabel(String(localized: "Check engine again", table: "ModelCenter"))
        }
        .buttonStyle(.borderless)
        .disabled(acquisition.engineOperations.contains(engine))
        .help(String(localized: "Check engine again", table: "ModelCenter"))
        .accessibilityIdentifier("local-engine-refresh")
    }

    private func detail(_ reason: String) -> String {
        let instruction = switch reason {
        case "installable":
            engine == .llamaCpp
                ? String(localized: "Download a prebuilt runtime to enable local inference.", table: "ModelCenter")
                : String(localized: "Homebrew can install this engine.", table: "ModelCenter")
        case "homebrew_missing": String(localized: "Homebrew is unavailable on this Mac.", table: "ModelCenter")
        case "unsupported": String(localized: "This engine does not support this Mac.", table: "ModelCenter")
        case "invalid_override": String(format: String(localized: "Check the executable configured by %@.", table: "ModelCenter"),
            engine == .llamaCpp ? "NOLA_LLAMA_SERVER" : "NOLA_VLLM_BIN")
        default: String(localized: "Follow the installation guide for this engine.", table: "ModelCenter")
        }
        let availability = modelDownloaded
            ? String(localized: "The model is downloaded. Chat requires a working engine.", table: "ModelCenter")
            : String(localized: "You can download models now and chat after setup.", table: "ModelCenter")
        return instruction + " " + availability
    }
}
