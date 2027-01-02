// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

/// One press of a switch, as Core takes it. Without models the whole connection is meant.
nonisolated struct AppleModelSwitch: Codable, Equatable, Sendable {
    let connection_id: String
    var model_ids: [String]? = nil
    let enabled: Bool
    var default_model_id: String? = nil
    var default_pinned: Bool? = nil

    /// Core says what a person should hear about, and with which command the press is taken back.
    struct Answer: Decodable, Sendable {
        struct Notice: Decodable, Sendable { let text: String; let name: String?; let count: Int? }
        let notice: Notice?
        let undo: AppleModelSwitch?
    }
}

/// The switches of models and connections. A press counts at once; Core keeps every other value
/// and picks the next default model, and a notice offers to take the change back.
@MainActor @Observable
final class AppleModelSwitches {
    struct Notice: Identifiable {
        let id = UUID()
        let text: String
        let undo: @MainActor () -> Void
    }

    private(set) var notice: Notice?
    /// What a switch shows from the press until Core has answered.
    private var wanted: [String: Bool] = [:]
    // One after another: the last press of a switch must be the one that stays.
    @ObservationIgnored private var queue: Task<Void, Never>?

    private static func key(_ connection: String, _ model: String?) -> String { model.map { connection + "\n" + $0 } ?? connection }

    func shows(_ connection: String, model: String? = nil, saved: Bool) -> Bool { wanted[Self.key(connection, model)] ?? saved }

    func press(_ change: AppleModelSwitch, using service: AppleModelConnectionService, locale: Locale = .current,
               saved: @escaping @MainActor (AppleModelSwitch) -> Void, failed: @escaping @MainActor (Error) -> Void) {
        let keys = change.model_ids?.map { Self.key(change.connection_id, $0) } ?? [change.connection_id]
        for key in keys { wanted[key] = change.enabled }
        dismiss()
        let before = queue
        queue = Task { [weak self] in
            await before?.value
            do {
                let answer = try await Task.detached(priority: .userInitiated) { try service.switchModels(change) }.value
                saved(change)
                if let self, let said = answer.notice, let undo = answer.undo {
                    self.show(.init(text: AppleModelChoiceText(locale)(said.text, ["name": said.name ?? "", "count": String(said.count ?? 0)])) { [weak self] in
                        self?.press(undo, using: service, locale: locale, saved: saved, failed: failed)
                    })
                }
            } catch { failed(error) }
            guard let self else { return }
            for key in keys where self.wanted[key] == change.enabled { self.wanted[key] = nil }
        }
    }

    func dismiss() { notice = nil }

    private func show(_ next: Notice) {
        notice = next
        AccessibilityNotification.Announcement(next.text).post()
        Task { [weak self] in
            try? await Task.sleep(for: .seconds(8))
            if self?.notice?.id == next.id { self?.dismiss() }
        }
    }
}

private struct AppleModelSwitchNotice: ViewModifier {
    let switches: AppleModelSwitches
    @Environment(\.locale) private var locale
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    #if os(macOS)
    private let target: CGFloat = 28
    #else
    private let target: CGFloat = 44
    #endif

    func body(content: Content) -> some View {
        content
            .overlay(alignment: .bottom) {
                if let notice = switches.notice {
                    HStack(spacing: 10) {
                        Text(verbatim: notice.text).font(.callout).fixedSize(horizontal: false, vertical: true)
                        Button(action: notice.undo) {
                            Text(verbatim: AppleModelChoiceText(locale)("undo")).font(.callout.weight(.semibold)).foregroundStyle(Color.accentColor)
                                .padding(.horizontal, 6).frame(minHeight: target).contentShape(Rectangle())
                        }
                        .buttonStyle(.plain).accessibilityIdentifier("model-switch-undo")
                        Button { switches.dismiss() } label: {
                            Image(systemName: "xmark").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                                .frame(width: target, height: target).contentShape(Rectangle())
                        }
                        .buttonStyle(.plain).accessibilityLabel(Text(verbatim: AppleModelChoiceText(locale)("close")))
                    }
                    .padding(.leading, 16).padding(.trailing, 6).padding(.vertical, 6)
                    .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                    .overlay { RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(Color.primary.opacity(0.10), lineWidth: 0.75) }
                    .shadow(color: .black.opacity(0.16), radius: 18, y: 8)
                    .frame(maxWidth: 520).padding(16)
                    .id(notice.id)
                    .transition(reduceMotion ? .opacity : .move(edge: .bottom).combined(with: .opacity))
                }
            }
            .animation(reduceMotion ? .easeOut(duration: 0.12) : .spring(response: 0.30, dampingFraction: 0.86), value: switches.notice?.id)
    }
}

extension View {
    func modelSwitchNotice(_ switches: AppleModelSwitches) -> some View { modifier(AppleModelSwitchNotice(switches: switches)) }
}
