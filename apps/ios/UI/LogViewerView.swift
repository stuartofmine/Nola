// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Implements LogViewerView logic in the iOS UI layer.
// - Interfaces:
//   - LogViewerView
//   - LogFileStore
// - APIs:
//   - none
//
//
//  LogViewerView.swift
//  Nola
//

import SwiftUI

struct LogViewerView: View {
    @State private var logText: String = ""
    @State private var fileSizeBytes: Int64 = 0
    @State private var isLoading: Bool = true
    @State private var hasLoaded: Bool = false
    @State private var sharedLog: SharedLog?
    @State private var shareError = false
    @State private var effectiveLevel = Logger.diagnostics.effectiveLevel()

    private struct SharedLog: Identifiable {
        let url: URL
        var id: URL { url }
    }
    @State private var confirmsClear = false
    @State private var searchText = ""

    private var displayedLogText: String {
        let query = searchText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !query.isEmpty else { return logText }
        return logText
            .split(whereSeparator: \Character.isNewline)
            .filter { $0.localizedCaseInsensitiveContains(query) }
            .joined(separator: "\n")
    }

    var body: some View {
        VStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 6) {
                Picker(selection: Binding(get: { effectiveLevel }, set: { level in
                    Logger.diagnostics.select(level)
                    effectiveLevel = Logger.diagnostics.effectiveLevel()
                })) {
                    Text("settings.logs.level.error").tag(Logger.Level.error)
                    Text("settings.logs.level.warn").tag(Logger.Level.warn)
                    Text("settings.logs.level.info").tag(Logger.Level.info)
                    Text("settings.logs.level.debug").tag(Logger.Level.debug)
                } label: {
                    Text("settings.logs.level")
                }
                Text("settings.logs.level.scope")
                    .font(.caption).foregroundStyle(.secondary)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding()
            Divider()
            if !hasLoaded && isLoading {
                ProgressView()
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if logText.isEmpty {
                VStack(spacing: 10) {
                    Image(systemName: "doc.text.magnifyingglass")
                        .font(.system(size: 34))
                        .foregroundColor(.secondary)
                    Text(L10n.settingsLogsEmptyTitle)
                        .font(.headline)
                    Text(L10n.settingsLogsEmptyDescription)
                        .font(.caption)
                        .foregroundColor(.secondary)
                        .multilineTextAlignment(.center)
                        .padding(.horizontal)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .padding(24)
            } else if displayedLogText.isEmpty {
                ContentUnavailableView.search(text: searchText)
            } else {
                ScrollView {
                    Text(displayedLogText)
                        .font(.caption)
                        .monospaced()
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding()
                }
            }
        }
        .background(DesignTokens.backgroundColor.ignoresSafeArea())
        .navigationTitle(L10n.settingsLogsTitle)
        .searchable(
            text: $searchText,
            prompt: Text(NSLocalizedString("settings.logs.search", value: "Search logs", comment: "Search log entries"))
        )
        .toolbar {
            ToolbarItemGroup(placement: .navigationBarTrailing) {
                Button {
                    sharePreview()
                } label: {
                    Image(systemName: "square.and.arrow.up")
                }
                .disabled(displayedLogText.isEmpty)
                .accessibilityLabel(NSLocalizedString("settings.logs.share", value: "Share logs", comment: "Share logs action"))

                Button(role: .destructive) {
                    confirmsClear = true
                } label: {
                    Image(systemName: "trash")
                }
                .disabled(logText.isEmpty)
                .accessibilityLabel(NSLocalizedString("settings.logs.clear", value: "Clear logs", comment: "Clear logs action"))
            }
        }
        .safeAreaInset(edge: .bottom) {
            HStack {
                Text("settings.logs.footer.size_format".localized(DisplayFormatters.byteSize(fileSizeBytes)))
                    .font(.caption)
                    .foregroundColor(.secondary)
                Spacer()
                Button {
                    Task { await reload() }
                } label: {
                    HStack(spacing: 7) {
                        if isLoading {
                            ProgressView()
                                .controlSize(.small)
                        } else {
                            Image(systemName: "arrow.clockwise")
                        }
                        Text(L10n.settingsLogsReload)
                            .font(.callout.weight(.medium))
                    }
                    .frame(minHeight: 44)
                }
                .disabled(isLoading)
            }
            .padding(.horizontal)
            .padding(.vertical, 8)
            .background(.ultraThinMaterial)
        }
        .task {
            await reload()
        }
        .task {
            while !Task.isCancelled {
                effectiveLevel = Logger.diagnostics.effectiveLevel()
                do { try await Task.sleep(for: .seconds(1)) } catch { break }
            }
        }
        .sheet(item: $sharedLog) { snapshot in
            ShareSheet(items: [snapshot.url]) { _, error in
                if error != nil { shareError = true }
            }
            .onDisappear { try? FileManager.default.removeItem(at: snapshot.url.deletingLastPathComponent()) }
        }
        .alert(Text("settings.logs.share_failed"), isPresented: $shareError) {
            Button(L10n.cancel, role: .cancel) {}
        }
        .confirmationDialog(
            NSLocalizedString("settings.logs.clear.confirm.title", value: "Clear all logs?", comment: "Clear logs confirmation title"),
            isPresented: $confirmsClear,
            titleVisibility: .visible
        ) {
            Button(NSLocalizedString("settings.logs.clear", value: "Clear logs", comment: "Clear logs action"), role: .destructive) {
                Task {
                    await LogFileStore.shared.clear()
                    searchText = ""
                    await reload()
                }
            }
            Button(L10n.cancel, role: .cancel) { }
        } message: {
            Text(NSLocalizedString("settings.logs.clear.confirm.message", value: "This permanently removes the local diagnostic log file.", comment: "Clear logs confirmation message"))
        }
    }

    private func reload() async {
        await MainActor.run { isLoading = true }
        let text = await LogFileStore.shared.readLastLines(maxLines: 100, maxBytes: 250_000)
        let size = await LogFileStore.shared.currentFileSizeBytes()
        await MainActor.run {
            logText = text
            fileSizeBytes = size
            isLoading = false
            hasLoaded = true
        }
    }

    private func sharePreview() {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent("NolaLogs-\(UUID())")
        do {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
            let url = directory.appendingPathComponent("Nola-Diagnostics.txt")
            try displayedLogText.write(to: url, atomically: true, encoding: .utf8)
            sharedLog = SharedLog(url: url)
        } catch {
            try? FileManager.default.removeItem(at: directory)
            shareError = true
        }
    }
}

#Preview {
    NavigationStack {
        LogViewerView()
    }
}
