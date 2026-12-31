// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

/// The queue order and IDs come from the runtime. Measure the visible rows
/// in their own coordinate space so scrolling never resizes the composer.
struct AppleMessageQueueTray<Row: View>: View {
    let items: [AppleQueuedMessageItem]
    let visibleRows: Int
    let spacing: CGFloat
    @ViewBuilder let row: (Int, AppleQueuedMessageItem) -> Row

    @Namespace private var stack
    @State private var measuredHeight: CGFloat?
    @State private var atEnd = false

    private var overflow: Bool { items.count > visibleRows }

    var body: some View {
        if overflow {
            ScrollViewReader { reader in
                VStack(alignment: .leading, spacing: 6) {
                    Button {
                        guard let item = atEnd ? items.first : items.last else { return }
                        withAnimation(jumpAnimation) {
                            reader.scrollTo(item.id, anchor: atEnd ? .top : .bottom)
                        }
                    } label: {
                        header
                            #if os(iOS)
                            .frame(minHeight: 44)
                            #else
                            .padding(.vertical, 4)
                            #endif
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("chat.queue.jump")
                    reason

                    ScrollView {
                        rows.onGeometryChange(for: Bool.self) { proxy in
                            guard let viewport = proxy.bounds(of: .scrollView) else { return false }
                            return proxy.size.height > viewport.height + 1 && viewport.maxY >= proxy.size.height - 1
                        } action: { atEnd = $0 }
                    }
                    .scrollBounceBehavior(.basedOnSize)
                    .scrollIndicatorsFlash(trigger: items.count)
                    .frame(maxHeight: measuredHeight)
                    .onDisappear { atEnd = false }
                }
            }
        } else {
            VStack(alignment: .leading, spacing: 6) {
                header
                reason
                rows
            }
        }
    }

    private var jumpAnimation: Animation? {
        #if os(macOS)
        // An animated nested AppKit scroll can update its target while
        // leaving the visible document at the old offset.
        nil
        #else
        .easeOut(duration: NolaReplyMotion.handoff)
        #endif
    }

    private var header: some View {
        HStack(spacing: 6) {
            Image(systemName: "clock").accessibilityHidden(true)
            Text(verbatim: AppleQueueCopy.queuedHeader(count: items.count)).monospacedDigit()
            Spacer(minLength: 0)
            if overflow {
                Text(verbatim: AppleQueueCopy.queueJump(toStart: atEnd))
                Image(systemName: "chevron.down")
                    .rotationEffect(.degrees(atEnd ? 180 : 0))
                    .animation(.easeOut(duration: NolaReplyMotion.handoff), value: atEnd)
                    .accessibilityHidden(true)
            }
        }
        #if os(macOS)
        .font(.system(size: 12, weight: .semibold))
        #else
        .font(.caption.weight(.semibold))
        #endif
        .foregroundStyle(.primary)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder private var reason: some View {
        if let words = items.first?.error?.userMessage, !words.isEmpty {
            Text(verbatim: words)
                #if os(macOS)
                .font(.system(size: 12))
                .foregroundStyle(Color(nsColor: .systemRed))
                #else
                .font(.footnote)
                .foregroundStyle(DesignTokens.dangerColor)
                #endif
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityIdentifier("chat.queue.reason")
        }
    }

    private var rows: some View {
        let space = stack
        let last = min(visibleRows, items.count) - 1
        return VStack(spacing: spacing) {
            ForEach(Array(items.enumerated()), id: \.element.id) { index, item in
                row(index, item)
                    .id(item.id)
                    .onGeometryChange(for: CGFloat?.self) { proxy in
                        index == last ? ceil(proxy.frame(in: .named(space)).maxY) : nil
                    } action: { height in
                        if let height, height > 0 { measuredHeight = height }
                    }
            }
        }
        .coordinateSpace(name: space)
    }
}

/// An interaction gets only the space its contents need, up to the actual
/// space offered by its parent after the keyboard and composer are placed.
struct AppleInteractionScroll<Content: View>: View {
    @ViewBuilder let content: () -> Content
    @State private var contentHeight: CGFloat?

    var body: some View {
        ScrollView {
            content()
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                .onGeometryChange(for: CGFloat.self) { ceil($0.size.height) } action: { contentHeight = $0 }
        }
        .scrollBounceBehavior(.basedOnSize)
        .frame(maxHeight: contentHeight)
        #if os(iOS)
        .scrollDismissesKeyboard(.interactively)
        #endif
    }
}

struct AppleHandoffQueue<Actions: AppleHandoffActions>: View {
    let session: AppleHostHandoffSession<Actions>
    let editing: Bool
    @Environment(\.locale) private var locale

    var body: some View {
        if let items = session.snapshot?.queuedMessages, !items.isEmpty {
            let rows = session.pending == nil ? (editing ? 2 : 3) : 1
            AppleMessageQueueTray(items: items, visibleRows: rows, spacing: 4) { index, item in
                HStack(spacing: 8) {
                    Text(verbatim: "\(index + 1)").font(.footnote.monospacedDigit()).foregroundStyle(.secondary)
                    Text(verbatim: item.content).font(.subheadline).lineLimit(1)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    // Handoff supports submitting the FIFO head only. A later
                    // item may be removed by its Core ID but cannot jump ahead.
                    if index == 0 && !session.busy {
                        Button { session.send(locale: locale, queued: item) } label: {
                            Text(verbatim: AppleQueueCopy.steerNow)
                                .font(.subheadline.weight(.medium))
                                #if os(iOS)
                                .frame(minHeight: 44)
                                #endif
                        }
                        .accessibilityIdentifier("chat.queue.steer.\(item.id)")
                        .disabled(session.draftInFlight)
                    }
                    Button {
                        session.mutate { try await $0.removeQueued(item) }
                    } label: {
                        Image(systemName: "xmark")
                            .foregroundStyle(.primary)
                            #if os(iOS)
                            .frame(width: 44, height: 44)
                            #endif
                            .contentShape(Rectangle())
                    }
                    .accessibilityIdentifier("chat.queue.remove.\(item.id)")
                    .accessibilityLabel(AppleQueueCopy.queueRemove)
                    .help(AppleQueueCopy.queueRemove)
                }
            }
            .disabled(session.changing || session.warning == "uncertain")
        }
    }
}
