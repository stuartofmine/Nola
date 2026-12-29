// SPDX-License-Identifier: AGPL-3.0-only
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

@MainActor
private enum LogViewerCache {
    static var lastLogText: String?
}

struct LogViewerView: View {
    @State private var logText: String
    @State private var readError: String?
    @State private var writeError: String?
    @State private var actionError: String?
    @State private var isLoading: Bool
    @State private var hasLoaded: Bool
    @State private var sharedLog: SharedLog?
    @State private var shareError = false
    @State private var effectiveLevel = Logger.diagnostics.effectiveLevel()

    init() {
        let cached = LogViewerCache.lastLogText
        _logText = State(initialValue: cached ?? "")
        _hasLoaded = State(initialValue: cached != nil)
        _isLoading = State(initialValue: cached == nil)
    }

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
                    Logger.shared.log(.info, "Diagnostics", "Log level switched to \(level.description)", metadata: ["level": level.description])
                    Task { await reload(showSpinner: false) }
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
            if let writeError { Text(writeError).font(.caption).foregroundStyle(DesignTokens.dangerColor) }
            if let actionError { Text(actionError).font(.caption).foregroundStyle(DesignTokens.dangerColor) }
            if let readError {
                ContentUnavailableView { Label(readError, systemImage: "exclamationmark.triangle") }
            } else if !hasLoaded && isLoading {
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
                Menu {
                    Button("logs.results") { Task { await share(displayedLogText) } }
                        .disabled(displayedLogText.isEmpty)
                    Button("logs.all") { Task { await exportAll() } }
                } label: {
                    Image(systemName: "square.and.arrow.up")
                }
                .disabled(isLoading)
                .accessibilityLabel(NSLocalizedString("settings.logs.share", value: "Share logs", comment: "Share logs action"))

                Button(role: .destructive) {
                    confirmsClear = true
                } label: {
                    Image(systemName: "trash")
                }
                .disabled(isLoading)
                .accessibilityLabel(NSLocalizedString("settings.logs.clear", value: "Clear logs", comment: "Clear logs action"))
            }
        }
        .safeAreaInset(edge: .bottom) {
            HStack {
                Text("logs.range".localized(
                    String(displayedLogText.split(whereSeparator: \Character.isNewline).count),
                    String(logText.split(whereSeparator: \Character.isNewline).count), "1000", "500 000"))
                    .font(.caption)
                    .foregroundColor(.secondary)
                Spacer()
                Button {
                    Task { await reload(showSpinner: true) }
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
            await reload(showSpinner: !hasLoaded)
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
                    isLoading = true
                    actionError = nil
                    do { try await LogFileStore.shared.clear() }
                    catch { actionError = String(localized: "logs.clearFailed") + " " + LogFileStore.reason(error) }
                    searchText = ""
                    await reload(showSpinner: true)
                }
            }
            Button(L10n.cancel, role: .cancel) { }
        } message: {
            Text("logs.confirm")
        }
    }

    private func reload(showSpinner: Bool = false) async {
        if showSpinner { isLoading = true }
        let store = LogFileStore.shared
        do {
            let snapshot = try await Task.detached(priority: .utility) {
                try store.snapshot(at: store.logFileURL(), maxLines: 1000, maxBytes: 500_000)
            }.value
            let formatted = snapshot.text.split(whereSeparator: \Character.isNewline).map { line in
                guard line.first == "[", let end = line.firstIndex(of: "]") else { return String(line) }
                return "[" + DiagnosticText.local(String(line.dropFirst()[..<end])) + String(line[end...])
            }.joined(separator: "\n")
            logText = formatted
            LogViewerCache.lastLogText = formatted
            readError = nil
            writeError = snapshot.writeError
        } catch {
            logText = ""
            readError = LogFileStore.reason(error)
            writeError = store.writeError
        }
        isLoading = false
        hasLoaded = true
    }

    private func exportAll() async {
        isLoading = true
        defer { isLoading = false }
        actionError = nil
        do {
            let text = try await Task.detached(priority: .utility) {
                let store = LogFileStore.shared
                return try store.export(at: store.logFileURL())
            }.value
            guard !text.isEmpty else { actionError = L10n.settingsLogsEmptyTitle; return }
            await share(text)
        } catch { actionError = LogFileStore.reason(error) }
    }

    private func share(_ text: String) async {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent("NolaLogs-\(UUID())")
        do {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
            let url = directory.appendingPathComponent("Nola-Diagnostics.txt")
            // Both the visible snapshot and archive export are already sanitized by the store.
            try await Task.detached(priority: .utility) {
                try text.write(to: url, atomically: true, encoding: .utf8)
            }.value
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
