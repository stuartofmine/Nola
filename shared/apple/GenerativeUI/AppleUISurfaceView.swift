// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI
import Combine
#if os(iOS)
import UIKit
#elseif os(macOS)
import AppKit
#endif

@MainActor private func appleUIHasPresentedSheet() -> Bool {
    #if os(iOS)
    return UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.filter { $0.activationState == .foregroundActive }.flatMap(\.windows).contains { $0.rootViewController?.presentedViewController != nil }
    #elseif os(macOS)
    return NSApp.modalWindow != nil || NSApp.windows.contains { $0.attachedSheet != nil || $0.sheetParent != nil }
    #else
    return false
    #endif
}

@MainActor private func appleUIHasMarkedText() -> Bool {
    #if os(iOS)
    func marked(_ view: UIView) -> Bool {
        if view.isFirstResponder, let input = view as? UITextInput { return input.markedTextRange != nil }
        return view.subviews.contains(where: marked)
    }
    return UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.filter { $0.activationState == .foregroundActive }.flatMap(\.windows).contains(where: marked)
    #elseif os(macOS)
    return NSApp.windows.contains { ($0.firstResponder as? NSTextView)?.hasMarkedText() == true }
    #else
    return false
    #endif
}

@MainActor private final class AppleUICompositionMonitor: ObservableObject {
    static let shared = AppleUICompositionMonitor()
    @Published private(set) var generation: UInt64 = 0
    private(set) var isComposing = false
    private var readers = 0; private var observers: [AnyCancellable] = []; private var activeCompositionTimer: AnyCancellable?
    #if os(iOS)
    private weak var activeTextInput: (UIView & UITextInput)?
    #endif

    func acquire() { let wasIdle = readers == 0; readers += 1; installObserversIfNeeded(); if wasIdle { refresh() } }
    func release() {
        readers = max(0, readers - 1)
        if readers == 0 {
            observers.removeAll(); activeCompositionTimer = nil
            #if os(iOS)
            activeTextInput = nil
            #endif
        }
    }

    private func installObserversIfNeeded() {
        guard observers.isEmpty else { return }
        let c = NotificationCenter.default
        #if os(iOS)
        for n in [UITextField.textDidBeginEditingNotification, UITextField.textDidChangeNotification, UITextView.textDidBeginEditingNotification, UITextView.textDidChangeNotification] {
            observers.append(c.publisher(for: n).sink { [weak self] n in MainActor.assumeIsolated { self?.handleTextEditingNotification(n) } })
        }
        for n in [UITextField.textDidEndEditingNotification, UITextView.textDidEndEditingNotification] {
            observers.append(c.publisher(for: n).sink { [weak self] n in MainActor.assumeIsolated { self?.handleTextDidEndEditing(n) } })
        }
        observers.append(c.publisher(for: UITextInputMode.currentInputModeDidChangeNotification).sink { [weak self] _ in MainActor.assumeIsolated { self?.refreshActiveInput() } })
        #elseif os(macOS)
        for n in [NSText.didBeginEditingNotification, NSText.didChangeNotification, NSText.didEndEditingNotification, NSTextView.didChangeSelectionNotification] {
            observers.append(c.publisher(for: n).sink { [weak self] _ in MainActor.assumeIsolated { self?.refresh() } })
        }
        #endif
    }

    #if os(iOS)
    private func handleTextEditingNotification(_ n: Notification) {
        if let input = n.object as? (UIView & UITextInput) { activeTextInput = input; updateComposing(input.isFirstResponder && input.markedTextRange != nil) }
        else { refreshActiveInput() }
    }
    private func handleTextDidEndEditing(_ n: Notification) {
        if let ended = n.object as? UIView, activeTextInput === ended { activeTextInput = nil }
        updateComposing(activeTextInput.map { $0.isFirstResponder && $0.markedTextRange != nil } ?? false)
    }
    private func refreshActiveInput() {
        if let input = activeTextInput, input.isFirstResponder { updateComposing(input.markedTextRange != nil) }
        else { activeTextInput = nil; updateComposing(false) }
    }
    #endif

    private func refresh() {
        #if os(iOS)
        if let input = activeTextInput { if input.isFirstResponder { updateComposing(input.markedTextRange != nil); return }; activeTextInput = nil }
        #endif
        updateComposing(appleUIHasMarkedText())
    }

    private func updateComposing(_ current: Bool) {
        if current {
            if readers > 0, activeCompositionTimer == nil {
                activeCompositionTimer = Timer.publish(every: 0.12, on: .main, in: .common).autoconnect().sink { [weak self] _ in
                    MainActor.assumeIsolated {
                        #if os(iOS)
                        self?.refreshActiveInput()
                        #else
                        self?.refresh()
                        #endif
                    }
                }
            }
        } else { activeCompositionTimer = nil }
        guard current != isComposing else { return }
        isComposing = current; generation &+= 1
    }
}

nonisolated enum AppleUISubmissionOutcome<JSON: JournalJSONValue>: Sendable {
    case committed(AppleUIInteractionReceipt<JSON>), rejected(String), unknown(String)
}

@MainActor private final class AppleUIEditingRegistry {
    static let shared = AppleUIEditingRegistry(); static let maxEntries = 64
    private struct Entry { let state: AnyObject; let hasActiveEdits: @MainActor () -> Bool }
    private var entries: [AppleUISurfaceIdentity: Entry] = [:]; private var accessOrder: [AppleUISurfaceIdentity] = []

    func state<JSON: JournalJSONValue>(for identity: AppleUISurfaceIdentity) -> AppleUIEditingState<JSON> {
        if let state = entries[identity]?.state as? AppleUIEditingState<JSON> { touch(identity); return state }
        let state = AppleUIEditingState<JSON>()
        entries[identity] = Entry(state: state) { [weak state] in state.map { !$0.drafts.isEmpty || $0.pending || $0.unresolved != nil } ?? false }
        touch(identity); evictIfNeeded(excluding: identity); return state
    }
    func remove(for identity: AppleUISurfaceIdentity) { entries.removeValue(forKey: identity); accessOrder.removeAll { $0 == identity } }
    func removeIfIdle(for identity: AppleUISurfaceIdentity) { if let entry = entries[identity], !entry.hasActiveEdits() { remove(for: identity) } }
    private func touch(_ identity: AppleUISurfaceIdentity) { accessOrder.removeAll { $0 == identity }; accessOrder.append(identity) }
    private func evictIfNeeded(excluding protected: AppleUISurfaceIdentity) {
        guard entries.count > Self.maxEntries else { return }
        for c in accessOrder where entries.count > Self.maxEntries {
            guard c != protected, let entry = entries[c], !entry.hasActiveEdits() else { continue }
            remove(for: c)
        }
        while entries.count > Self.maxEntries, let oldest = accessOrder.first(where: { $0 != protected }) { remove(for: oldest) }
    }
}

@MainActor final class AppleUIEditingState<JSON: JournalJSONValue>: ObservableObject {
    @Published var drafts: [String: JSON] = [:]; @Published var draftRevision: UInt64?; @Published var draftGeneration: UInt64 = 0
    @Published var preview: AppleUIPreviewResult<JSON>?; @Published var pending = false
    @Published var unresolved: AppleUISubmission<JSON>?; @Published var failure: String?; @Published var receipt: AppleUIInteractionReceipt<JSON>?

    static func key(_ node: String, _ binding: String) -> String { "\(node.utf8.count):\(node)\(binding)" }

    func revalidate(against snapshot: AppleUISnapshot<JSON>) {
        guard !pending, unresolved == nil, snapshot.phase == .ready else { return }
        preview = nil
        let available = Set(snapshot.nodes.values.flatMap { n in n.bindings.keys.map { Self.key(n.instance_id, $0) } })
        guard Set(drafts.keys).isSubset(of: available) else {
            failure = String(localized: "a2ui.fieldsRemoved", defaultValue: "Some fields are no longer available. Your edits are preserved."); return
        }
        draftRevision = snapshot.revision; failure = nil; draftGeneration &+= 1
    }
}

@MainActor private final class AppleUIModalCoordinator {
    static let shared = AppleUIModalCoordinator(); var owner: UUID?
    func claim(_ id: UUID) -> Bool { guard !appleUIHasPresentedSheet(), owner == nil || owner == id else { return false }; owner = id; return true }
    func release(_ id: UUID) { if owner == id { owner = nil } }
}

/// Mount with `.id(snapshot.identity)`; never use revision as the view identity.
struct AppleUISurfaceView<JSON: JournalJSONValue>: View {
    let snapshot: AppleUISnapshot<JSON>; let isStreaming: Bool
    let preview: ((AppleUIPreviewInput<JSON>) async throws -> AppleUIPreviewResult<JSON>)?
    let submit: (AppleUISubmission<JSON>) async -> AppleUISubmissionOutcome<JSON>
    let accepted: (AppleUIInteractionReceipt<JSON>) -> Void
    let pendingSubmission: () throws -> AppleUISubmission<JSON>?
    @StateObject private var editing: AppleUIEditingState<JSON>
    @State private var presentationID = UUID()
    @ObservedObject private var composition = AppleUICompositionMonitor.shared
    @State private var focusedTextFieldIDs: Set<String> = []; @State private var wasSurfaceComposing = false
    @State private var surfaceCompositionGeneration: UInt64 = 0; @State private var modal: ModalIdentity?
    @Environment(\.appleStreamingRevealMode) private var streamingRevealMode

    init(snapshot: AppleUISnapshot<JSON>, isStreaming: Bool = false,
         preview: ((AppleUIPreviewInput<JSON>) async throws -> AppleUIPreviewResult<JSON>)? = nil,
         submit: @escaping (AppleUISubmission<JSON>) async -> AppleUISubmissionOutcome<JSON>,
         pendingSubmission: @escaping () throws -> AppleUISubmission<JSON>? = { nil },
         accepted: @escaping (AppleUIInteractionReceipt<JSON>) -> Void) {
        self.snapshot = snapshot; self.isStreaming = isStreaming; self.preview = preview
        self.submit = submit; self.accepted = accepted; self.pendingSubmission = pendingSubmission
        _editing = StateObject(wrappedValue: snapshot.phase == .readOnly || snapshot.phase == .deleted
            ? AppleUIEditingState<JSON>() : AppleUIEditingRegistry.shared.state(for: snapshot.identity))
    }

    private struct ModalIdentity: Identifiable { let id: String }
    private struct PreviewKey: Hashable {
        let identity: AppleUISurfaceIdentity; let revision, generation, compositionGeneration: UInt64
        let phase: String; let pending: Bool; let unresolvedID: String?
    }
    private var isStreamingActive: Bool { isStreaming || streamingRevealMode == .appendOnly || streamingRevealMode == .newBlock }
    private var disabled: Bool { editing.pending || editing.unresolved != nil || snapshot.phase != .ready }
    private var isSurfaceTextFocused: Bool { !focusedTextFieldIDs.isEmpty }
    private var surfaceIsComposing: Bool { isSurfaceTextFocused && composition.isComposing }
    private var previewKey: PreviewKey { .init(identity: snapshot.identity, revision: snapshot.revision, generation: editing.draftGeneration, compositionGeneration: surfaceCompositionGeneration, phase: snapshot.phase.rawValue, pending: editing.pending, unresolvedID: editing.unresolved?.submission_id) }
    private var previewReady: Bool {
        guard snapshot.phase == .ready, let value = editing.preview else { return false }
        return value.matches(identity: snapshot.identity, revision: snapshot.revision, generation: editing.draftGeneration) && value.snapshot.catalog_id == snapshot.catalog_id && value.snapshot.catalog_digest == snapshot.catalog_digest
    }
    private var displaySnapshot: AppleUISnapshot<JSON> { previewReady ? editing.preview!.snapshot : snapshot }
    private var actionsDisabled: Bool { surfaceIsComposing || (preview != nil && !editing.drafts.isEmpty && !previewReady) }
    private var draftEdits: [AppleUIEdit<JSON>] {
        snapshot.nodes.values.flatMap { n in n.bindings.keys.compactMap { b in editing.drafts[key(n.instance_id, b)].map { .set(instanceID: n.instance_id, binding: b, value: $0) } } }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if snapshot.phase == .pending {
                HStack(spacing: 8) { ProgressView().controlSize(.small); Text(String(localized: "a2ui.pending", defaultValue: "Preparing interface…")) }
            } else if snapshot.phase == .deleted { Text(String(localized: "a2ui.deleted", defaultValue: "This interface was removed.")) }
            else if let root = displaySnapshot.root_instance_id { node(root).disabled(disabled) }
            else if !displaySnapshot.summary.isEmpty { Text(displaySnapshot.summary) }
            if editing.pending { ProgressView().controlSize(.small) }
            if let failure = editing.failure { Label(failure, systemImage: "exclamationmark.circle").foregroundStyle(Color("NolaDanger")) }
            if snapshot.phase == .ready && !editing.pending && editing.unresolved == nil && !editing.drafts.isEmpty && (editing.failure != nil || editing.draftRevision != snapshot.revision) {
                Button(String(localized: "a2ui.revalidate", defaultValue: "Validate again")) { editing.revalidate(against: snapshot) }.buttonStyle(AppleSurfaceSecondaryButtonStyle()).disabled(surfaceIsComposing)
                Button(String(localized: "a2ui.discardEdits", defaultValue: "Discard edits and use current values")) {
                    editing.drafts = [:]; editing.draftRevision = nil; editing.draftGeneration &+= 1; editing.preview = nil; editing.failure = nil
                }.buttonStyle(AppleSurfaceSecondaryButtonStyle())
            }
            if snapshot.phase == .ready || snapshot.phase == .pending, let unresolved = editing.unresolved {
                Button(String(localized: "a2ui.checkSubmission", defaultValue: "Check submission result")) { Task { await deliver(unresolved) } }.buttonStyle(AppleSurfaceSecondaryButtonStyle()).disabled(editing.pending)
            }
        }
        .accessibilityElement(children: .contain).accessibilityIdentifier(snapshot.identity.accessibilityIdentifier)
        .onReceive(editing.$receipt) { if let r = $0, r.snapshot.identity == snapshot.identity, r.snapshot.revision > snapshot.revision { accepted(r) } }
        .onAppear { composition.acquire() }
        .onChange(of: composition.generation) { _, _ in
            guard isSurfaceTextFocused || wasSurfaceComposing else { return }
            wasSurfaceComposing = isSurfaceTextFocused && composition.isComposing; surfaceCompositionGeneration &+= 1
            guard !editing.drafts.isEmpty, !editing.pending else { return }
            editing.preview = nil; editing.draftGeneration &+= 1
        }
        .task(id: previewKey) {
            let captured = previewKey
            guard snapshot.phase == .ready, !editing.drafts.isEmpty, editing.unresolved == nil, !editing.pending else { return }
            do {
                try await Task.sleep(for: .milliseconds(60))
                while isSurfaceTextFocused && appleUIHasMarkedText() { try await Task.sleep(for: .milliseconds(80)) }
                try Task.checkCancellation()
                guard let preview else { editing.failure = nil; return }
                guard editing.draftRevision == snapshot.revision else { editing.failure = String(localized: "a2ui.previewUnavailable", defaultValue: "Reload this form before editing."); return }
                let result = try await preview(.init(identity: captured.identity, expected_surface_revision: captured.revision, edits: draftEdits, draft_generation: captured.generation))
                try Task.checkCancellation(); guard captured == previewKey else { return }
                guard !(isSurfaceTextFocused && appleUIHasMarkedText()) else { editing.preview = nil; editing.draftGeneration &+= 1; return }
                guard result.matches(identity: captured.identity, revision: captured.revision, generation: captured.generation),
                      result.snapshot.catalog_id == snapshot.catalog_id, result.snapshot.catalog_digest == snapshot.catalog_digest else {
                    editing.preview = nil; editing.failure = String(localized: "a2ui.previewMismatch", defaultValue: "Review your edits and retry validation."); return
                }
                editing.preview = result; editing.failure = nil
            } catch is CancellationError { }
            catch { guard captured == previewKey else { return }; editing.preview = nil; editing.failure = error.localizedDescription }
        }
        .onDisappear {
            modal = nil; focusedTextFieldIDs.removeAll(); wasSurfaceComposing = false
            AppleUIModalCoordinator.shared.release(presentationID); composition.release()
            if snapshot.phase == .readOnly || snapshot.phase == .deleted { AppleUIEditingRegistry.shared.remove(for: snapshot.identity) }
            else { AppleUIEditingRegistry.shared.removeIfIdle(for: snapshot.identity) }
        }
        .sheet(item: $modal, onDismiss: { AppleUIModalCoordinator.shared.release(presentationID) }) { selection in
            VStack(alignment: .leading, spacing: 16) {
                HStack {
                    Spacer()
                    let closeLabel = String(localized: "common.close", defaultValue: "Close")
                    Button { modal = nil } label: {
                        Image(systemName: "xmark")
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(.secondary)
                            .frame(width: 28, height: 28)
                            .background(Color.primary.opacity(0.06), in: Circle())
                            .contentShape(Circle())
                    }
                    .buttonStyle(.plain)
                    .keyboardShortcut(.cancelAction)
                    .accessibilityLabel(closeLabel)
                    #if os(macOS)
                    .help(closeLabel)
                    #endif
                }
                ScrollView {
                    VStack(alignment: .leading, spacing: 12) {
                        ForEach(displaySnapshot.nodes[selection.id]?.slots["content"] ?? [], id: \.self) { node($0).disabled(disabled) }
                    }.frame(maxWidth: .infinity, alignment: .leading)
                }
            }.padding(20)
            #if os(macOS)
            .frame(minWidth: 420, idealWidth: 520, maxWidth: 680, minHeight: 320, idealHeight: 440, maxHeight: 620).background(MacDesignColor.canvas)
            #endif
        }
    }

    private func node(_ id: String) -> some View {
        AppleUINodeView(id: id, snapshot: displaySnapshot,
            value: { n, b, committed in snapshot.phase == .ready ? editing.drafts[key(n, b)] ?? committed : committed },
            edit: { n, b, value in
                guard !disabled, snapshot.nodes[n]?.bindings[b] != nil else { return }
                editing.draftRevision = editing.draftRevision ?? snapshot.revision
                editing.drafts[key(n, b)] = value; editing.draftGeneration &+= 1; editing.preview = nil
            }, dispatch: { action in
                guard !disabled, !actionsDisabled else { return }
                guard !(isSurfaceTextFocused && appleUIHasMarkedText()) else { editing.failure = String(localized: "a2ui.finishComposition", defaultValue: "Finish composing your text before submitting."); return }
                let available = Set(snapshot.nodes.values.flatMap { n in n.bindings.keys.map { key(n.instance_id, $0) } })
                guard Set(editing.drafts.keys).isSubset(of: available) else { editing.failure = String(localized: "a2ui.fieldsRemoved", defaultValue: "Review the changed fields before submitting."); return }
                let sub = AppleUISubmission(interaction: AppleUIInteraction(identity: snapshot.identity, expected_surface_revision: editing.draftRevision ?? snapshot.revision, edits: draftEdits, action: action),
                                            submission_id: UUID().uuidString, submitted_at_ms: Int64(Date().timeIntervalSince1970 * 1000))
                Task { await deliver(sub) }
            }, present: { id in if modal == nil, AppleUIModalCoordinator.shared.claim(presentationID) { modal = ModalIdentity(id: id) } },
            actionsDisabled: actionsDisabled, isStreaming: isStreamingActive, onTextFocusChanged: { nodeID, focused in
                if focused { focusedTextFieldIDs.insert(nodeID); if composition.isComposing { wasSurfaceComposing = true } }
                else { focusedTextFieldIDs.remove(nodeID); if focusedTextFieldIDs.isEmpty { wasSurfaceComposing = false } }
            })
    }

    private func key(_ node: String, _ binding: String) -> String { AppleUIEditingState<JSON>.key(node, binding) }

    @MainActor private func deliver(_ submission: AppleUISubmission<JSON>) async {
        guard !editing.pending, submission.interaction.identity == snapshot.identity else { return }
        editing.pending = true; editing.failure = nil; editing.unresolved = submission; defer { editing.pending = false }
        let outcome = await submit(submission)
        guard submission.interaction.identity == snapshot.identity else { return }
        switch outcome {
        case let .committed(receipt):
            guard receipt.snapshot.identity == snapshot.identity else {
                editing.unresolved = submission; editing.failure = String(localized: "a2ui.receiptMismatch", defaultValue: "The result belongs to another form. Check again."); return
            }
            editing.drafts = [:]; editing.draftRevision = nil; editing.draftGeneration &+= 1; editing.preview = nil; editing.unresolved = nil; editing.receipt = receipt; accepted(receipt)
        case let .rejected(msg): editing.unresolved = nil; editing.preview = nil; editing.failure = msg
        case let .unknown(msg): editing.unresolved = (try? pendingSubmission()) ?? submission; editing.failure = msg
        }
    }
}

struct AppleUIHistoryView<JSON: JournalJSONValue>: View {
    let reference: AppleUISurfaceReference; let load: (AppleUISurfaceReference) async throws -> AppleUISnapshot<JSON>?
    @State private var expanded = false; @State private var snapshot: AppleUISnapshot<JSON>?; @State private var failure: String?; @State private var loading = false

    var body: some View {
        DisclosureGroup(String(localized: "a2ui.history.version", defaultValue: "View content"), isExpanded: $expanded) {
            if loading { ProgressView() }
            if let failure { Text(failure).foregroundStyle(.secondary) }
            if let snapshot {
                AppleUISurfaceView(snapshot: snapshot, submit: { _ in .rejected(String(localized: "a2ui.history.readOnly", defaultValue: "Historical forms are read-only.")) }, accepted: { _ in })
            }
        }
        .disclosureGroupStyle(AppleFullRowDisclosureStyle())
        .task(id: expanded ? reference : nil) {
            guard expanded else { return }
            loading = true; failure = nil; defer { loading = false }
            do {
                let result = try await load(reference); try Task.checkCancellation()
                guard let result else { failure = String(localized: "a2ui.history.unavailable", defaultValue: "This version is unavailable."); return }
                guard result.identity == reference.identity, result.revision == reference.revision,
                      result.phase == .readOnly || result.phase == .deleted, result.nodes.values.allSatisfy({ $0.actions.isEmpty && $0.bindings.isEmpty }) else {
                    failure = String(localized: "a2ui.history.mismatch", defaultValue: "Historical form version mismatch."); return
                }
                snapshot = result
            } catch is CancellationError { } catch { failure = error.localizedDescription }
        }.id(reference)
    }
}

struct AppleUIReferencedSurfaceView<JSON: JournalJSONValue>: View {
    let reference: AppleUISurfaceReference; let summary: String
    let readChanges: (AppleUISurfaceIdentity, UInt64?) async throws -> AppleUISurfaceUpdate<JSON>
    let preview: (AppleUIPreviewInput<JSON>) async throws -> AppleUIPreviewResult<JSON>
    let readRevision: (AppleUISurfaceReference) async throws -> AppleUISnapshot<JSON>?
    let pendingSubmission: (AppleUISurfaceIdentity) throws -> AppleUISubmission<JSON>?
    let submit: (AppleUISubmission<JSON>) async -> AppleUISubmissionOutcome<JSON>
    @State private var snapshot: AppleUISnapshot<JSON>?; @State private var failure: String?; @State private var retry = 0
    @State private var intentReady = false; @State private var pending: AppleUISubmission<JSON>?; @State private var reconciling = false
    private struct ReadKey: Hashable { let reference: AppleUISurfaceReference; let retry: Int }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if let snapshot {
                AppleUISurfaceView(snapshot: snapshot, preview: preview, submit: submit, pendingSubmission: { try pendingSubmission(reference.identity) }) { receipt in
                    guard receipt.snapshot.identity == reference.identity, receipt.snapshot.revision >= (self.snapshot?.revision ?? 0) else { return }
                    self.snapshot = receipt.snapshot
                }.id(snapshot.identity).disabled(!intentReady)
            } else { Text(summary).foregroundStyle(.secondary) }
            if snapshot?.phase != .ready && snapshot?.phase != .pending, let pending, intentReady {
                Button(String(localized: "a2ui.checkSubmission", defaultValue: "Check submission result")) {
                    guard !reconciling else { return }
                    reconciling = true
                    Task {
                        defer { reconciling = false }
                        let state: AppleUIEditingState<JSON> = AppleUIEditingRegistry.shared.state(for: reference.identity)
                        switch await submit(pending) {
                        case .committed(let receipt):
                            if receipt.snapshot.identity == reference.identity {
                                snapshot = receipt.snapshot; self.pending = nil; state.unresolved = nil
                                state.drafts = [:]; state.draftRevision = nil; state.preview = nil; state.failure = nil; failure = nil
                            } else { failure = String(localized: "a2ui.receiptMismatch", defaultValue: "The result belongs to another form. Check again.") }
                        case .rejected(let msg): self.pending = nil; state.unresolved = nil; state.failure = msg; failure = msg
                        case .unknown(let msg): failure = msg
                        }
                    }
                }.buttonStyle(AppleSurfaceSecondaryButtonStyle()).disabled(reconciling)
            }
            if let failure {
                Text(failure).font(.caption).foregroundStyle(Color("NolaDanger"))
                Button(String(localized: "a2ui.reloadForm", defaultValue: "Reload form")) { retry &+= 1 }.buttonStyle(AppleSurfaceSecondaryButtonStyle())
            }
            if snapshot == nil { AppleUIHistoryView(reference: reference, load: readRevision) }
        }
        .task(id: ReadKey(reference: reference, retry: retry)) {
            intentReady = false
            do {
                let state: AppleUIEditingState<JSON> = AppleUIEditingRegistry.shared.state(for: reference.identity)
                pending = try pendingSubmission(reference.identity)
                if let pending {
                    state.unresolved = pending; state.draftRevision = pending.interaction.expected_surface_revision
                    for case let .set(id, b, v) in pending.interaction.edits { state.drafts[AppleUIEditingState<JSON>.key(id, b)] = v }
                    state.failure = String(localized: "a2ui.submission.pending", defaultValue: "The previous submission is unconfirmed. Check the original result.")
                } else if state.unresolved != nil { state.unresolved = nil; state.failure = nil }
                intentReady = true; let base = snapshot
                let update = try await readChanges(reference.identity, base?.revision); try Task.checkCancellation()
                guard snapshot?.revision == base?.revision else { return }
                do { snapshot = try update.applying(to: base, identity: reference.identity) }
                catch {
                    let complete = try await readChanges(reference.identity, nil); try Task.checkCancellation()
                    guard snapshot?.revision == base?.revision else { return }
                    let replacement = try complete.applying(to: nil, identity: reference.identity)
                    guard replacement == nil || (replacement?.revision ?? 0) >= (base?.revision ?? 0) else { throw error }
                    snapshot = replacement
                }
                failure = nil
            } catch is CancellationError { } catch { failure = error.localizedDescription }
        }
    }
}

private struct AppleSurfaceSecondaryButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled; @Environment(\.colorScheme) private var colorScheme
    func makeBody(configuration: Configuration) -> some View {
        let shape = RoundedRectangle(cornerRadius: 10, style: .continuous)
        let fill: Color = colorScheme == .dark ? Color.white.opacity(configuration.isPressed ? 0.14 : 0.06) : Color.black.opacity(configuration.isPressed ? 0.08 : 0.04)
        let border: Color = colorScheme == .dark ? Color.white.opacity(0.12) : Color.black.opacity(0.10)
        configuration.label.font(.subheadline.weight(.medium)).foregroundStyle(isEnabled ? Color.primary : Color.secondary)
            .padding(.horizontal, 12).padding(.vertical, 7).background(fill, in: shape).overlay(shape.strokeBorder(border, lineWidth: 1))
            .contentShape(shape).opacity(isEnabled ? (configuration.isPressed ? 0.86 : 1) : 0.48)
    }
}
