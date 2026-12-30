// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Provides reusable in-progress status views for macOS chat presentation.

import SwiftUI

/// Reply actions remain unboxed; foreground and press feedback retain their
/// affordance without adding a panel beneath the answer.
struct MacMessageActionButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        MacMessageActionButtonBody(label: configuration.label, isPressed: configuration.isPressed)
    }
}

private struct MacMessageActionButtonBody<Label: View>: View {
    let label: Label
    let isPressed: Bool
    @State private var isHovering = false
    @Environment(\.isEnabled) private var isEnabled

    var body: some View {
        label
            .frame(minWidth: 32, minHeight: 32)
            .contentShape(Rectangle())
            .foregroundStyle(isEnabled && (isHovering || isPressed) ? Color.primary : MacDesignColor.inkMuted)
            .macButtonPointer()
            .opacity(!isEnabled ? 0.45 : isPressed ? 0.65 : 1)
            .onHover { isHovering = isEnabled && $0 }
            .onChange(of: isEnabled) { _, enabled in if !enabled { isHovering = false } }
            .animation(.easeOut(duration: 0.10), value: isHovering)
            .animation(.easeOut(duration: 0.10), value: isPressed)
    }
}

struct MacPressFeedbackButtonStyle: ButtonStyle {
    var contentInsets = MacDesignTokens.Control.textInsets

    func makeBody(configuration: Configuration) -> some View {
        MacPressFeedbackButtonBody(label: configuration.label, isPressed: configuration.isPressed, contentInsets: contentInsets)
    }
}

private struct MacPressFeedbackButtonBody<Label: View>: View {
    let label: Label
    let isPressed: Bool
    let contentInsets: EdgeInsets
    @State private var isHovering = false
    @Environment(\.isEnabled) private var isEnabled

    var body: some View {
        label
            .foregroundStyle(isEnabled ? Color.primary : Color.secondary)
            .padding(contentInsets)
            .frame(minWidth: MacDesignTokens.Control.iconButton, minHeight: MacDesignTokens.Control.iconButton)
            .contentShape(Rectangle())
            .background(isEnabled && isPressed ? MacDesignColor.pressed : isEnabled && isHovering ? MacDesignColor.hover : Color.clear,
                in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.control, style: .continuous))
            .opacity(isEnabled ? (isPressed ? 0.82 : 1) : 0.45)
            .onHover { isHovering = isEnabled && $0 }
            .onChange(of: isEnabled) { _, enabled in if !enabled { isHovering = false } }
            .animation(
                .timingCurve(0.2, 0.8, 0.2, 1, duration: 0.12),
                value: isPressed
            )
            .animation(.easeOut(duration: MacDesignTokens.Motion.hover), value: isHovering)
            .contentShape(Rectangle())
    }
}

/// LLM processing activity is shown directly above the LLM bubble on the
/// assistant header row (`MacAssistantHeaderActivityBadge`). Keep this
/// modifier as a zero-shift layout passthrough while waiting for the first
/// token so no duplicate dot appears inside the prose area.
struct MacReplyLeadIn: ViewModifier {
    let waiting: Bool
    @Environment(\.macActivityWait) private var wait

    func body(content: Content) -> some View {
        let _ = (waiting, wait)
        content
    }
}

/// Compact, fixed-height LLM activity indicator positioned directly above
/// the assistant reply bubble (on the signature / attribution header row).
/// Fades cleanly in/out without shifting reply prose vertically.
struct MacAssistantHeaderActivityBadge: View {
    let activities: [MacAgentActivity]
    let hasResponseText: Bool
    var compactDotOnly = false
    var showsAnimatedStatusLight = true
    @Environment(\.macModelRetry) private var retry

    private var statusTitle: String {
        if let retry { return retry }
        if hasResponseText {
            return String(localized: "Responding", table: "Chat")
        }
        if let active = activities.last(where: { $0.state == .running }) ?? activities.last {
            let trimmed = active.title.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty { return trimmed }
        }
        return String(localized: "Thinking")
    }

    var body: some View {
        Group {
            // A dot is enough while the reply speaks for itself, not while it waits.
            if compactDotOnly && retry == nil {
                Group {
                    if showsAnimatedStatusLight {
                        MacBreathingStatusLight(diameter: 12, dotScale: 1.45)
                            .frame(width: 12, height: 12)
                    } else {
                        ProgressView()
                            .controlSize(.mini)
                            .frame(width: 12, height: 12)
                    }
                }
                .padding(.horizontal, 2)
                .frame(height: 20)
            } else {
                HStack(spacing: 5) {
                    if showsAnimatedStatusLight {
                        MacBreathingStatusLight(diameter: 12, dotScale: 1.35)
                            .frame(width: 12, height: 12)
                    } else {
                        ProgressView()
                            .controlSize(.mini)
                            .frame(width: 12, height: 12)
                    }
                    MacFlowingStatusText(text: Text(verbatim: statusTitle), isRunning: true)
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.tail)
                }
                .padding(.horizontal, 8)
                .padding(.vertical, 2)
                .frame(height: 20)
                .background(Color.accentColor.opacity(0.08), in: Capsule())
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel(statusTitle)
        .accessibilityIdentifier("chat.assistant.processing")
        .transition(.opacity)
    }
}

struct MacFlowingStatusText: View {
    let text: Text
    var isRunning = true

    @ViewBuilder var body: some View {
        if isRunning {
            AppleReplyActivityText(text: text, active: true)
        } else {
            text
        }
    }
}

struct MacBreathingStatusLight: View {
    let diameter: CGFloat
    var dotScale: CGFloat = 1

    @Environment(\.scenePhase) private var scenePhase
    @State private var isVisible = false

    init(diameter: CGFloat = 28, dotScale: CGFloat = 1) {
        self.diameter = diameter
        self.dotScale = dotScale
    }

    var body: some View {
        // A status light must not become the most animated object in a reading
        // surface. Keep geometry fixed and invalidate only this small subtree.
        let animates = macContinuousStatusAnimationEnabled(
            isActive: scenePhase == .active,
            isVisible: isVisible
        )
        TimelineView(.animation(minimumInterval: 1.0 / 20, paused: !animates)) { context in
            let phase = !animates ? 1.0 : (sin(context.date.timeIntervalSinceReferenceDate * .pi / 1.2) + 1) / 2
            Circle()
                .fill(Color.accentColor)
                .opacity(0.65 + 0.35 * phase)
                .frame(width: diameter * 0.32 * dotScale, height: diameter * 0.32 * dotScale)
        }
        .frame(width: diameter, height: diameter)
        .onAppear { isVisible = true }
        .onDisappear { isVisible = false }
        .accessibilityHidden(true)
    }
}

struct MacAssistantPendingProcessView: View {
    let activities: [MacAgentActivity]
    let showsAnimatedStatusLight: Bool

    var body: some View {
        HStack(spacing: 9) {
            if showsAnimatedStatusLight {
                MacBreathingStatusLight(diameter: 16)
                    .frame(width: 16, height: 16)
            } else {
                ProgressView()
                    .controlSize(.small)
                    .frame(width: 16, height: 16)
            }

            if let activity = activities.last {
                VStack(alignment: .leading, spacing: 2) {
                    MacFlowingStatusText(text: Text(activity.title), isRunning: activity.state == .running)
                        .font(.system(size: 15, weight: .semibold))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                    if !activity.detail.isEmpty,
                       activity.detail != activity.title {
                        Text(activity.detail)
                            .font(.system(size: 13))
                            .foregroundStyle(.secondary)
                            .lineLimit(2)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
            }
        }
        .padding(.vertical, 6)
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityLabel(String(localized: "Nola is processing"))
    }
}
