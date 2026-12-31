// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Provides shared, restrained chrome for top-level macOS feature pages.

import AppKit
import SwiftUI

/// A Settings scene may retain its hosting view after its native window closes.
struct MacWindowCloseObserver: NSViewRepresentable {
    let onClose: () -> Void

    func makeNSView(context: Context) -> ObserverView { ObserverView() }
    func updateNSView(_ view: ObserverView, context: Context) { view.onClose = onClose }

    final class ObserverView: NSView {
        var onClose: (() -> Void)?

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            let center = NotificationCenter.default
            center.removeObserver(self, name: NSWindow.willCloseNotification, object: nil)
            if let window {
                center.addObserver(self, selector: #selector(windowClosing(_:)), name: NSWindow.willCloseNotification, object: window)
            }
        }

        @objc private func windowClosing(_ notification: Notification) { onClose?() }
    }
}

/// Protects a standalone editor's native close button and Command-W as well as
/// its in-content Cancel action. Forward every unrelated delegate method to
/// SwiftUI's delegate rather than taking over window lifecycle ownership.
struct MacEditorWindowCloseGuard: NSViewRepresentable {
    let shouldPreventClose: () -> Bool
    let onCloseAttempt: () -> Void
    var onCloseAttemptWithWindow: ((NSWindow) -> Void)? = nil

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeNSView(context: Context) -> WindowProbe {
        let probe = WindowProbe()
        probe.onWindowChanged = { [weak coordinator = context.coordinator] window in
            coordinator?.attach(to: window)
        }
        return probe
    }

    func updateNSView(_ view: WindowProbe, context: Context) {
        context.coordinator.shouldPreventClose = shouldPreventClose
        context.coordinator.onCloseAttempt = onCloseAttempt
        context.coordinator.onCloseAttemptWithWindow = onCloseAttemptWithWindow
        context.coordinator.attach(to: view.window)
    }

    static func dismantleNSView(_ view: WindowProbe, coordinator: Coordinator) {
        view.onWindowChanged = nil
        coordinator.detach()
    }

    final class WindowProbe: NSView {
        var onWindowChanged: ((NSWindow?) -> Void)?
        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            onWindowChanged?(window)
        }
    }

    @MainActor
    final class Coordinator: NSObject, NSWindowDelegate {
        var shouldPreventClose: () -> Bool = { false }
        var onCloseAttempt: () -> Void = {}
        var onCloseAttemptWithWindow: ((NSWindow) -> Void)?
        private weak var window: NSWindow?
        private weak var forwardedDelegate: (any NSWindowDelegate)?
        private var previousEditedState = false

        func attach(to window: NSWindow?) {
            guard let window else { detach(); return }
            if self.window !== window {
                detach()
                self.window = window
                previousEditedState = window.isDocumentEdited
            }
            if window.delegate !== self {
                forwardedDelegate = window.delegate
                window.delegate = self
            }
            window.isDocumentEdited = shouldPreventClose()
        }

        func detach() {
            if let window, window.delegate === self {
                window.delegate = forwardedDelegate
                window.isDocumentEdited = previousEditedState
            }
            window = nil
            forwardedDelegate = nil
        }

        func windowShouldClose(_ sender: NSWindow) -> Bool {
            if shouldPreventClose() {
                if let onCloseAttemptWithWindow { onCloseAttemptWithWindow(sender) }
                else { onCloseAttempt() }
                return false
            }
            return forwardedDelegate?.windowShouldClose?(sender) ?? true
        }

        nonisolated override func responds(to selector: Selector!) -> Bool {
            if super.responds(to: selector) { return true }
            return MainActor.assumeIsolated { forwardedDelegate?.responds(to: selector) ?? false }
        }

        nonisolated override func forwardingTarget(for selector: Selector!) -> Any? {
            // This Objective-C hook runs synchronously. Check main-actor
            // isolation while taking a strong local reference; return Void
            // from assumeIsolated, not a non-Sendable delegate across actors.
            var target: AnyObject?
            MainActor.assumeIsolated { target = forwardedDelegate }
            return target
        }
    }
}

enum MacDesignTokens {
    enum Palette {
        enum Light {
            static let canvas: UInt32 = 0xF6F6F8
            static let surface: UInt32 = 0xFFFFFF
            static let surfaceSubtle: UInt32 = 0xEFEFF2
            static let surfaceElevated: UInt32 = 0xFFFFFF
            static let userBubble: UInt32 = 0xE8E8ED
            static let userBubbleBorder: UInt32 = 0xE5E5EA
            static let userBubbleInk: UInt32 = 0x18181B
            static let userBubbleMention: UInt32 = 0x1D4ED8
            static let ink: UInt32 = 0x111113
            static let inkSecondary: UInt32 = 0x45454E
            static let inkMuted: UInt32 = 0x565660
            static let border: UInt32 = 0xE5E5EA
            static let outline: UInt32 = 0x71717A
            static let accent: UInt32 = 0x18181B
            static let onAccent: UInt32 = 0xFFFFFF
            static let accentSubtle: UInt32 = 0xE8E8ED
            static let success: UInt32 = 0x166E43
            static let warning: UInt32 = 0x94540A
            static let danger: UInt32 = 0xB82525
            static let info: UInt32 = 0x2563EB
        }
        enum Dark {
            static let canvas: UInt32 = 0x000000
            static let surface: UInt32 = 0x1C1C1E
            static let surfaceSubtle: UInt32 = 0x1A1A1E
            static let surfaceElevated: UInt32 = 0x26262A
            static let userBubble: UInt32 = 0x2C2C2E
            static let userBubbleBorder: UInt32 = 0x3E3E44
            static let userBubbleInk: UInt32 = 0xF5F5F7
            static let userBubbleMention: UInt32 = 0x94C4FF
            static let ink: UInt32 = 0xF5F5F7
            static let inkSecondary: UInt32 = 0xB8B8C2
            static let inkMuted: UInt32 = 0xA8A8B4
            static let border: UInt32 = 0x323238
            static let outline: UInt32 = 0x71717A
            static let accent: UInt32 = 0xF5F5F7
            static let onAccent: UInt32 = 0x000000
            static let accentSubtle: UInt32 = 0x2A2A2D
            static let success: UInt32 = 0x58C98A
            static let warning: UInt32 = 0xE6B25E
            static let danger: UInt32 = 0xEB7A7A
            static let info: UInt32 = 0x6CA8FF
        }
        static func fallbackNSColor(light: UInt32, dark: UInt32, lightAlpha: CGFloat = 1.0, darkAlpha: CGFloat = 1.0) -> NSColor {
            NSColor(name: nil) { appearance in
                let match = appearance.bestMatch(from: [.darkAqua, .vibrantDark, .aqua, .vibrantLight])
                let isDark = (match == .darkAqua || match == .vibrantDark)
                let rgb = isDark ? dark : light
                return NSColor(srgbRed: CGFloat((rgb >> 16) & 0xFF) / 255.0, green: CGFloat((rgb >> 8) & 0xFF) / 255.0,
                               blue: CGFloat(rgb & 0xFF) / 255.0, alpha: isDark ? darkAlpha : lightAlpha)
            }
        }
        static func fallbackColor(light: UInt32, dark: UInt32, lightAlpha: CGFloat = 1.0, darkAlpha: CGFloat = 1.0) -> Color {
            Color(nsColor: fallbackNSColor(light: light, dark: dark, lightAlpha: lightAlpha, darkAlpha: darkAlpha))
        }
    }
    enum Typography {
        static let micro: CGFloat = 11, caption: CGFloat = 12, toolCall: CGFloat = 13, panelTitle: CGFloat = 14, proseBody: CGFloat = 15.5, sectionHeading: CGFloat = 20, pageTitle: CGFloat = 28
        static let inspectorBody: CGFloat = 13.5, inspectorDetail: CGFloat = 12.5, inspectorCaption: CGFloat = 11.5
    }
    enum Spacing { static let xxs: CGFloat = 4, xs: CGFloat = 6, sm: CGFloat = 8, md: CGFloat = 12, lg: CGFloat = 16, xl: CGFloat = 20, xxl: CGFloat = 24, xxxl: CGFloat = 32 }
    enum Radius { static let control: CGFloat = 10, field: CGFloat = 12, panel: CGFloat = 16, card: CGFloat = 20, message: CGFloat = 22, floating: CGFloat = 26, pill: CGFloat = 999 }
    enum Control {
        static let iconButton: CGFloat = 36, compactRow: CGFloat = 36, featureIcon: CGFloat = 40, pageHeader: CGFloat = 56
        static let textInsets = EdgeInsets(top: 6, leading: 10, bottom: 6, trailing: 10)
    }
    enum Layout {
        static let sidebarWidth: CGFloat = 260, inspectorWidth: CGFloat = 380, contentWidth: CGFloat = 1180, pageGutter: CGFloat = 28
        static let chatTranscriptMaxWidth: CGFloat = 960, chatProseMaxWidth: CGFloat = 688, chatTranscriptHorizontalPadding: CGFloat = 28, titlebarClearance: CGFloat = 30
    }
    enum Motion {
        static let hover = 0.10, selection = 0.16, disclosure = 0.18, structural = 0.22, contentReveal = 0.12, maximumVisualBacklog = 0.32, statusPulse = 1.60
        static var responsive: Animation { .timingCurve(0.20, 0.72, 0.24, 1.00, duration: selection) }
        static var structure: Animation { .timingCurve(0.18, 0.80, 0.22, 1.00, duration: structural) }
        static var reveal: Animation { .timingCurve(0.16, 0.76, 0.22, 1.00, duration: contentReveal) }
        static var disclosureAnimation: Animation { .timingCurve(0.20, 0.74, 0.24, 1.00, duration: disclosure) }
        static var pageChange: Animation { .timingCurve(0.20, 0.76, 0.24, 1.00, duration: disclosure) }
    }
}

extension View { func macDisclosureTransition() -> some View { transition(.opacity) } }

enum MacChatBubbleLayout {
    static func transcriptWidth(availableWidth: CGFloat) -> CGFloat {
        let safeWidth = max(0, availableWidth - (MacDesignTokens.Layout.chatTranscriptHorizontalPadding * 2))
        return safeWidth > 0 ? min(safeWidth, MacDesignTokens.Layout.chatTranscriptMaxWidth) : 0
    }
    static func userBubbleWidth(transcriptWidth: CGFloat) -> CGFloat {
        let ratio: CGFloat = transcriptWidth < 720 ? 0.88 : (transcriptWidth < 1_400 ? 0.76 : 0.68)
        return min(max(0, transcriptWidth), min(760, max(260, transcriptWidth * ratio)))
    }
}

enum MacDesignColor {
    private typealias P = MacDesignTokens.Palette
    static let onAccent = Color("NolaOnAccent"), primaryAction = Color("AccentColor"), onPrimaryAction = Color("NolaOnAccent")
    static let surfaceRaised = Color("NolaSurfaceRaised"), controlOutline = Color("NolaControlOutline"), brand = Color("AccentColor"), canvas = Color("NolaCanvas")
    static let chrome = P.fallbackColor(light: P.Light.canvas, dark: P.Dark.canvas)
    static let sidebar = P.fallbackColor(light: P.Light.canvas, dark: P.Dark.canvas)
    static let inspector = P.fallbackColor(light: P.Light.surfaceSubtle, dark: P.Dark.surfaceSubtle)
    static let subtleFill = P.fallbackColor(light: P.Light.surfaceSubtle, dark: P.Dark.surfaceSubtle)
    static let glassSurface = P.fallbackColor(light: 0xFFFFFF, dark: 0x1C1C1E, lightAlpha: 0.80, darkAlpha: 0.78)
    static let glassSurfaceStrong = P.fallbackColor(light: 0xFFFFFF, dark: 0x18181A, lightAlpha: 0.90, darkAlpha: 0.88)
    static let glassRim = P.fallbackColor(light: 0x000000, dark: 0xFFFFFF, lightAlpha: 0.10, darkAlpha: 0.18)
    static let hairline = P.fallbackColor(light: 0x000000, dark: 0xFFFFFF, lightAlpha: 0.08, darkAlpha: 0.12)
    static let sidebarGlass = P.fallbackColor(light: P.Light.canvas, dark: P.Dark.canvas).opacity(0.84)
    static let inspectorGlass = P.fallbackColor(light: P.Light.surfaceSubtle, dark: P.Dark.surfaceSubtle).opacity(0.84)
    static let userBubble = P.fallbackColor(light: P.Light.userBubble, dark: P.Dark.userBubble)
    static let userBubbleBorder = P.fallbackColor(light: P.Light.userBubbleBorder, dark: P.Dark.userBubbleBorder)
    static let userBubbleInk = P.fallbackColor(light: P.Light.userBubbleInk, dark: P.Dark.userBubbleInk)
    static let userBubbleMention = P.fallbackColor(light: P.Light.userBubbleMention, dark: P.Dark.userBubbleMention)
    static let inkMuted = P.fallbackColor(light: P.Light.inkMuted, dark: P.Dark.inkMuted)
    static let panel = Color("NolaSurface"), hover = Color("NolaControlHover"), pressed = Color("NolaControlPressed")
    static let selected = Color("NolaAccentSubtle"), borderSubtle = Color("NolaDivider")
    static let success = Color("NolaSuccess"), warning = Color("NolaWarning"), danger = Color("NolaDanger")
    static let info = P.fallbackColor(light: P.Light.info, dark: P.Dark.info)
    static let switchTrackOn = P.fallbackColor(light: 0x166E43, dark: 0x58C98A)
    static let switchTrackOnHover = P.fallbackColor(light: 0x125A36, dark: 0x49B67A)
    static let switchTrackOff = P.fallbackColor(light: 0xE4E4E9, dark: 0x2E2E35)
    static let switchTrackOffHover = P.fallbackColor(light: 0xD4D4DC, dark: 0x3A3A43)
    static let switchBorderOff = P.fallbackColor(light: 0xC4C4CC, dark: 0x484852)
}

private struct MacGlobalWorkspaceChromeKey: EnvironmentKey {
    static let defaultValue = false
}
extension EnvironmentValues {
    var macUsesGlobalWorkspaceChrome: Bool {
        get { self[MacGlobalWorkspaceChromeKey.self] }
        set { self[MacGlobalWorkspaceChromeKey.self] = newValue }
    }
}

enum MacPageNavigationKind {
    case sidebar, back

    var symbol: String { self == .back ? "chevron.backward" : "sidebar.leading" }
}

struct MacPageHeader<Subtitle: View, Actions: View>: View {
    let title: LocalizedStringKey
    let symbol: String
    let navigationAction: (() -> Void)?
    let navigationKind: MacPageNavigationKind
    let navigationLabel: LocalizedStringKey
    @Environment(\.macUsesGlobalWorkspaceChrome) private var usesGlobalWorkspaceChrome
    @ViewBuilder let subtitle: () -> Subtitle
    @ViewBuilder let actions: () -> Actions

    init(
        _ title: LocalizedStringKey,
        symbol: String,
        navigationAction: (() -> Void)? = nil,
        navigationKind: MacPageNavigationKind = .sidebar,
        navigationLabel: LocalizedStringKey = "Toggle Sidebar",
        @ViewBuilder subtitle: @escaping () -> Subtitle,
        @ViewBuilder actions: @escaping () -> Actions
    ) {
        self.title = title
        self.symbol = symbol
        self.navigationAction = navigationAction
        self.navigationKind = navigationKind
        self.navigationLabel = navigationLabel
        self.subtitle = subtitle
        self.actions = actions
    }

    var body: some View {
        Group {
            if usesGlobalWorkspaceChrome {
                HStack(alignment: .top, spacing: 16) {
                    if navigationKind == .back { navigationButton }
                    VStack(alignment: .leading, spacing: 6) {
                        Text(title).font(.system(size: 20, weight: .semibold))
                        subtitle().font(.callout).foregroundStyle(.secondary)
                    }.frame(maxWidth: .infinity, alignment: .leading)
                    actionGroup
                }
                .padding(.horizontal, MacDesignTokens.Layout.pageGutter)
                .padding(.top, 24).padding(.bottom, 12)
            } else {
                ViewThatFits(in: .horizontal) {
                    wideHeader
                    compactHeader
                }
                .padding(.horizontal, MacDesignTokens.Layout.pageGutter)
                .padding(.vertical, MacDesignTokens.Spacing.sm)
                .frame(minHeight: MacDesignTokens.Control.pageHeader)
                .background(MacDesignColor.chrome)
                .overlay(alignment: .bottom) {
                    Rectangle()
                        .fill(MacDesignColor.borderSubtle)
                        .frame(height: 1)
                }
            }
        }
    }

    private var wideHeader: some View {
        HStack(spacing: MacDesignTokens.Spacing.sm) {
            navigationButton
            pageSymbol

            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .font(.system(size: 15, weight: .semibold))
                    .lineLimit(1)
                subtitle()
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .layoutPriority(1)

            Spacer(minLength: 20)

            actionGroup
        }
    }

    private var compactHeader: some View {
        HStack(spacing: MacDesignTokens.Spacing.sm) {
            navigationButton
            pageSymbol
            Text(title)
                .font(.system(size: 15, weight: .semibold))
                .lineLimit(1)
                .layoutPriority(1)
            Spacer(minLength: MacDesignTokens.Spacing.sm)
            actionGroup
                .labelStyle(.iconOnly)
        }
    }

    @ViewBuilder
    private var navigationButton: some View {
        if let navigationAction {
            Button(action: navigationAction) {
                Image(systemName: navigationKind.symbol)
                    .font(.system(size: 12, weight: .semibold))
                    .frame(
                        width: MacDesignTokens.Control.iconButton,
                        height: MacDesignTokens.Control.iconButton
                    )
            }
            .macToolbarIcon()
            .help(navigationLabel)
            .accessibilityLabel(navigationLabel)
            .accessibilityIdentifier(navigationKind == .back ? "page.navigation.back" : "page.navigation.sidebar")
        }
    }

    private var pageSymbol: some View {
        Image(systemName: symbol)
            .font(.system(size: 14, weight: .medium, design: .rounded))
            .foregroundStyle(MacDesignColor.brand.opacity(0.88))
            .frame(width: 22, height: 22)
            .accessibilityHidden(true)
    }

    private var actionGroup: some View {
        HStack(spacing: MacDesignTokens.Spacing.sm) {
            actions()
        }
        .controlSize(.small)
        .fixedSize(horizontal: true, vertical: false)
    }
}

struct MacPageBackground: View {
    var body: some View { MacDesignColor.canvas.ignoresSafeArea() }
}

private struct MacPanelModifier: ViewModifier {
    let cornerRadius: CGFloat
    @Environment(\.colorSchemeContrast) private var contrast
    func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
        content.background(MacDesignColor.panel, in: shape)
            .overlay { shape.strokeBorder(contrast == .increased ? Color.primary.opacity(0.5) : MacDesignColor.glassRim, lineWidth: contrast == .increased ? 1.25 : 1) }
    }
}

private struct MacToolbarPressButtonStyle: ButtonStyle {
    var isActive = false
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.frame(minWidth: MacDesignTokens.Control.iconButton, minHeight: MacDesignTokens.Control.iconButton)
            .contentShape(Capsule(style: .continuous))
            .background(configuration.isPressed && !isActive ? MacDesignColor.pressed : Color.clear, in: Capsule(style: .continuous))
            .animation(MacDesignTokens.Motion.responsive, value: configuration.isPressed)
    }
}

private struct MacToolbarIconModifier: ViewModifier {
    let isActive: Bool; var fixedWidth = true
    @State private var isHovered = false
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.colorScheme) private var colorScheme
    func body(content: Content) -> some View {
        content.buttonStyle(MacToolbarPressButtonStyle(isActive: isActive))
            .frame(width: fixedWidth ? MacDesignTokens.Control.iconButton : nil, height: MacDesignTokens.Control.iconButton)
            .foregroundStyle(isActive || isHovered ? Color.primary : Color.secondary)
            .macGlassSurface(in: Capsule(style: .continuous), strong: isActive || isHovered, showShadow: false, borderColor: isActive ? MacDesignColor.glassRim : nil, interactive: true)
            .contentShape(Capsule(style: .continuous)).opacity(isEnabled ? 1 : 0.45)
            .onHover { hovering in withAnimation(.easeOut(duration: MacDesignTokens.Motion.hover)) { isHovered = isEnabled && hovering } }
            .onChange(of: isEnabled) { _, enabled in if !enabled { isHovered = false } }
            .animation(MacDesignTokens.Motion.responsive, value: isActive)
    }
}

private struct MacPlainTitlebarIconModifier: ViewModifier {
    var isActive = false
    @Environment(\.isEnabled) private var isEnabled
    @State private var isHovered = false
    func body(content: Content) -> some View {
        content.buttonStyle(.plain).frame(width: 28, height: 28)
            .foregroundStyle(isActive || isHovered ? Color.primary : Color.secondary)
            .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill(isActive || isHovered ? MacDesignColor.hover : .clear))
            .contentShape(RoundedRectangle(cornerRadius: 6, style: .continuous)).opacity(isEnabled ? 1 : 0.45)
            .macButtonPointer()
            .onHover { isHovered = isEnabled && $0 }
            .onChange(of: isEnabled) { _, enabled in if !enabled { isHovered = false } }
    }
}

// Scope this to the control so adjacent editors retain their insertion cursor.
private struct MacButtonPointerModifier: ViewModifier {
    @Environment(\.isEnabled) private var isEnabled

    func body(content: Content) -> some View {
        content.textSelection(.disabled)
            .pointerStyle(isEnabled ? .link : nil)
    }
}

extension View {
    func macButtonPointer() -> some View { modifier(MacButtonPointerModifier()) }
    func macGlassSurface<S: InsettableShape>(in shape: S, strong: Bool = false, showShadow: Bool = true, borderColor: Color? = nil, borderWidth: CGFloat = 1, interactive: Bool = false) -> some View {
        modifier(AppleGlassSurface(shape: shape, strong: strong, showShadow: showShadow, borderColor: borderColor, borderWidth: borderWidth, interactive: interactive, opaqueFill: strong ? MacDesignColor.surfaceRaised : MacDesignColor.panel))
    }
    func macSelectionHighlight(isSelected: Bool, useCapsule: Bool = false) -> some View { modifier(MacSelectionHighlightModifier(isSelected: isSelected, useCapsule: useCapsule)) }
    func macPanel(cornerRadius: CGFloat = MacDesignTokens.Radius.card) -> some View { modifier(MacPanelModifier(cornerRadius: cornerRadius)) }
    func macToolbarIcon(isActive: Bool = false, fixedWidth: Bool = true) -> some View { modifier(MacToolbarIconModifier(isActive: isActive, fixedWidth: fixedWidth)) }
    func macPlainTitlebarIcon(isActive: Bool = false) -> some View { modifier(MacPlainTitlebarIconModifier(isActive: isActive)) }
    func macSelectableListRow(isSelected: Bool) -> some View { modifier(MacSelectableListRowModifier(isSelected: isSelected)) }
    func macComposerPill(isActive: Bool = false, tint: Color = MacDesignColor.brand) -> some View { modifier(MacComposerPillModifier(isActive: isActive, tint: tint)) }
}

private struct MacSelectionHighlightModifier: ViewModifier {
    let isSelected: Bool; var useCapsule = false
    @Environment(\.colorSchemeContrast) private var contrast
    func body(content: Content) -> some View {
        let fillColor: Color = isSelected ? (contrast == .increased ? Color.primary.opacity(0.14) : MacDesignColor.selected) : .clear
        content.background {
            if useCapsule {
                Capsule(style: .continuous).fill(fillColor).overlay { if isSelected { Capsule(style: .continuous).strokeBorder(MacDesignColor.glassRim, lineWidth: 0.75) } }
            } else {
                RoundedRectangle(cornerRadius: MacDesignTokens.Radius.control, style: .continuous).fill(fillColor)
            }
        }.accessibilityAddTraits(isSelected ? .isSelected : []).animation(MacDesignTokens.Motion.responsive, value: isSelected)
    }
}

private struct MacSelectableListRowModifier: ViewModifier {
    let isSelected: Bool
    func body(content: Content) -> some View {
        content.frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, MacDesignTokens.Spacing.sm)
            .macSelectionHighlight(isSelected: isSelected).contentShape(Rectangle())
            .listRowInsets(EdgeInsets(top: 2, leading: 4, bottom: 2, trailing: 4)).listRowBackground(Color.clear)
            .animation(MacDesignTokens.Motion.responsive, value: isSelected)
    }
}

struct MacPillMenuStyle: MenuStyle {
    var height: CGFloat = 28; var maxWidth: CGFloat? = nil; var isActive = false; var tint: Color = MacDesignColor.brand
    func makeBody(configuration: Configuration) -> some View {
        let content = Menu(configuration).menuStyle(.borderlessButton).menuIndicator(.hidden).lineLimit(1).truncationMode(.tail).fixedSize(horizontal: true, vertical: false)
        Group {
            if let maxWidth { content.frame(maxWidth: max(maxWidth - 28, 40), alignment: .leading).clipped() } else { content }
        }
        .padding(.leading, 8).padding(.trailing, 20).frame(minHeight: height)
        .overlay(alignment: .trailing) {
            Image(systemName: "chevron.down").font(.system(size: 8.5, weight: .semibold)).foregroundStyle(.secondary).padding(.trailing, 8).allowsHitTesting(false).accessibilityHidden(true)
        }
        .macComposerPill(isActive: isActive, tint: tint).overlay { MacMenuHitExpandOverlay() }
    }
}

struct MacToolbarMenuStyle: MenuStyle {
    var size: CGFloat = MacDesignTokens.Control.iconButton; var cornerRadius: CGFloat = MacDesignTokens.Radius.control
    func makeBody(configuration: Configuration) -> some View { MacToolbarMenuBody(configuration: configuration, size: size, cornerRadius: cornerRadius) }
}

private struct MacToolbarMenuBody: View {
    let configuration: MenuStyleConfiguration; let size, cornerRadius: CGFloat
    @State private var isHovered = false
    @Environment(\.isEnabled) private var isEnabled
    var body: some View {
        let shape = RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
        Menu(configuration).menuStyle(.borderlessButton).menuIndicator(.hidden).labelStyle(.iconOnly)
            .frame(width: size, height: size).foregroundStyle(Color.secondary)
            .background(isEnabled && isHovered ? MacDesignColor.hover : Color.clear, in: shape)
            .contentShape(shape).opacity(isEnabled ? 1 : 0.45)
            .onHover { isHovered = isEnabled && $0 }.onChange(of: isEnabled) { _, enabled in if !enabled { isHovered = false } }
            .animation(.easeOut(duration: MacDesignTokens.Motion.hover), value: isHovered).overlay { MacMenuHitExpandOverlay() }
    }
}

struct MacInlineIconButtonStyle: ButtonStyle {
    var size: CGFloat = 24; var cornerRadius: CGFloat = 6
    func makeBody(configuration: Configuration) -> some View {
        MacInlineIconButtonBody(label: configuration.label, isPressed: configuration.isPressed, size: size, cornerRadius: cornerRadius)
    }
}

private struct MacInlineIconButtonBody<Label: View>: View {
    let label: Label; let isPressed: Bool; let size, cornerRadius: CGFloat
    @State private var isHovered = false
    @Environment(\.isEnabled) private var isEnabled
    var body: some View {
        let shape = RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
        label.frame(width: size, height: size).contentShape(shape)
            .foregroundStyle(isEnabled && (isHovered || isPressed) ? Color.primary : Color.secondary)
            .background(!isEnabled ? Color.clear : isPressed ? MacDesignColor.pressed : isHovered ? MacDesignColor.hover : Color.clear, in: shape)
            .macButtonPointer()
            // Queue reservation and acceptance can change isEnabled in one
            // frame. Only pointer events should mutate the hover state.
            .onHover { isHovered = $0 }
            .opacity(isEnabled ? 1 : 0.45)
            .animation(.easeOut(duration: MacDesignTokens.Motion.hover), value: isHovered)
            .animation(.easeOut(duration: MacDesignTokens.Motion.hover), value: isPressed)
    }
}

private struct MacMenuHitExpandOverlay: NSViewRepresentable {
    func makeNSView(context: Context) -> HitExpandNSView { HitExpandNSView(frame: .zero) }
    func updateNSView(_ nsView: HitExpandNSView, context: Context) {}
    final class HitExpandNSView: NSView {
        override func isAccessibilityElement() -> Bool { false }
        override func hitTest(_ point: NSPoint) -> NSView? {
            guard !isHiddenOrHasHiddenAncestor, bounds.contains(convert(point, from: superview)), let control = findWrappedControl(), control.isEnabled else { return nil }
            return control.convert(control.bounds, to: nil).contains(superview?.convert(point, to: nil) ?? .zero) ? nil : self
        }
        override func mouseDown(with event: NSEvent) {
            guard let control = findWrappedControl(), control.isEnabled else { super.mouseDown(with: event); return }
            control.performClick(nil)
        }
        private func findWrappedControl() -> NSControl? {
            let targetRect = convert(bounds, to: nil); var container: NSView? = superview
            for _ in 0..<4 {
                guard let current = container else { break }
                if let match = findControl(in: current, withinWindowRect: targetRect) { return match }
                container = current.superview
            }
            return nil
        }
        private func findControl(in view: NSView, withinWindowRect targetRect: NSRect) -> NSControl? {
            for subview in view.subviews where subview !== self && !subview.isHidden {
                if let control = subview as? NSControl, control is NSPopUpButton || control is NSButton {
                    let controlRect = control.convert(control.bounds, to: nil)
                    if targetRect.insetBy(dx: -3, dy: -3).contains(NSPoint(x: controlRect.midX, y: controlRect.midY)), targetRect.intersects(controlRect) { return control }
                }
                if let nested = findControl(in: subview, withinWindowRect: targetRect) { return nested }
            }
            return nil
        }
    }
}

private struct MacComposerPillModifier: ViewModifier {
    var isActive = false; var tint: Color = MacDesignColor.brand
    @State private var isHovered = false
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.colorSchemeContrast) private var contrast
    private var fillColor: Color {
        if isActive { return (colorScheme == .dark ? Color.white : tint).opacity(isEnabled && isHovered ? 0.14 : 0.10) }
        return isEnabled && isHovered ? (colorScheme == .dark ? Color.white.opacity(0.08) : MacDesignColor.hover) : .clear
    }
    private var borderColor: Color {
        if contrast == .increased { return Color.primary.opacity(0.35) }
        return isActive ? (colorScheme == .dark ? Color.white.opacity(0.16) : tint.opacity(0.28)) : .clear
    }
    func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: 8, style: .continuous)
        content.background(fillColor, in: shape)
            .overlay { shape.strokeBorder(borderColor, lineWidth: contrast == .increased ? 1 : 0.75) }
            .contentShape(shape).onHover { isHovered = isEnabled && $0 }
            .onChange(of: isEnabled) { _, enabled in if !enabled { isHovered = false } }
            .animation(.easeOut(duration: MacDesignTokens.Motion.hover), value: isHovered)
    }
}

struct MacSectionLabel: View {
    let title: LocalizedStringKey
    init(_ title: LocalizedStringKey) { self.title = title }
    var body: some View { Text(title).font(.caption.weight(.semibold)).foregroundStyle(.secondary).padding(.horizontal, 2).accessibilityAddTraits(.isHeader) }
}

struct MacPageMetric: Identifiable {
    let id: String; let title: LocalizedStringKey; let value, symbol: String; let tint: Color
    init(id: String, _ title: LocalizedStringKey, value: String, symbol: String, tint: Color) {
        self.id = id; self.title = title; self.value = value; self.symbol = symbol; self.tint = tint
    }
}

struct MacPageMetricsBar: View {
    let metrics: [MacPageMetric]; var isWorking: Bool? = nil
    var body: some View {
        ViewThatFits(in: .horizontal) { wideMetrics; compactMetrics }
            .padding(.trailing, isWorking == nil ? 0 : 24)
            .overlay(alignment: .trailing) { if isWorking == true { ProgressView().controlSize(.small).accessibilityLabel(String(localized: "Working")) } }
            .padding(.horizontal, MacDesignTokens.Spacing.md).frame(minHeight: 46).macPanel()
    }
    private var wideMetrics: some View {
        HStack(spacing: 0) {
            ForEach(Array(metrics.enumerated()), id: \.element.id) { index, metric in
                if index > 0 { Divider().frame(height: 24).padding(.horizontal, MacDesignTokens.Spacing.md) }
                metricView(metric).frame(minWidth: 108, maxWidth: .infinity, alignment: .leading)
            }
        }
    }
    private var compactMetrics: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: MacDesignTokens.Spacing.xl) {
                ForEach(metrics) { metricView($0).frame(minWidth: 112, alignment: .leading) }
            }.padding(.vertical, MacDesignTokens.Spacing.xs)
        }
    }
    private func metricView(_ metric: MacPageMetric) -> some View {
        HStack(spacing: MacDesignTokens.Spacing.sm) {
            Image(systemName: metric.symbol).font(.system(size: 11, weight: .semibold)).foregroundStyle(metric.tint)
                .frame(width: 20, height: 20).background(metric.tint.opacity(0.09), in: RoundedRectangle(cornerRadius: 5)).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                Text(metric.value).font(.system(size: 13, weight: .semibold)).monospacedDigit()
                    .contentTransition(.numericText()).animation(.easeOut(duration: MacDesignTokens.Motion.selection), value: metric.value)
                Text(metric.title).font(.system(size: 11, weight: .medium)).foregroundStyle(.secondary).lineLimit(1)
            }
        }.accessibilityElement(children: .combine).accessibilityIdentifier("page.metric." + metric.id)
    }
}

struct MacDesktopSplitView<Sidebar: View, Detail: View>: View {
    var sidebarMinWidth: CGFloat = 220, sidebarIdealWidth: CGFloat = MacDesignTokens.Layout.sidebarWidth, sidebarMaxWidth: CGFloat = 320
    @ViewBuilder let sidebar: () -> Sidebar; @ViewBuilder let detail: () -> Detail
    var body: some View {
        GeometryReader { proxy in
            if proxy.size.width >= 760 {
                HSplitView {
                    sidebar().frame(minWidth: sidebarMinWidth, idealWidth: sidebarIdealWidth, maxWidth: sidebarMaxWidth, maxHeight: .infinity).background(MacDesignColor.sidebar)
                    detail().frame(minWidth: 0, maxWidth: .infinity, maxHeight: .infinity).background(MacPageBackground())
                }
            } else {
                VStack(spacing: 0) {
                    sidebar().frame(maxWidth: .infinity, minHeight: 150, idealHeight: 190, maxHeight: 220).background(MacDesignColor.sidebar)
                    Divider()
                    detail().frame(maxWidth: .infinity, maxHeight: .infinity).background(MacPageBackground())
                }
            }
        }
    }
}

struct MacIconTile: View {
    let symbol: String; let tint: Color; var size = MacDesignTokens.Control.featureIcon
    var body: some View {
        Image(systemName: symbol).font(.system(size: 15, weight: .medium)).foregroundStyle(tint).frame(width: size, height: size)
            .background(tint.opacity(0.085), in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.field, style: .continuous)).accessibilityHidden(true)
    }
}

struct MacStatusBadge: View {
    let title: String; let tint: Color; var symbol: String? = nil
    var body: some View {
        HStack(spacing: MacDesignTokens.Spacing.xs) {
            if let symbol { Image(systemName: symbol).font(.system(size: 9.5, weight: .semibold)).accessibilityHidden(true) }
            else { Circle().fill(tint).frame(width: 6, height: 6).accessibilityHidden(true) }
            Text(title).lineLimit(1).truncationMode(.middle)
        }
        .font(.caption.weight(.semibold)).foregroundStyle(tint).padding(.horizontal, MacDesignTokens.Spacing.sm).frame(height: 24)
        .background(tint.opacity(0.085), in: Capsule(style: .continuous)).accessibilityElement(children: .combine).accessibilityLabel(title)
    }
}

struct MacInlineNotice: View {
    enum Kind {
        case success, information, warning, failure
        var tint: Color { switch self { case .success: MacDesignColor.success; case .information: MacDesignColor.brand; case .warning: MacDesignColor.warning; case .failure: MacDesignColor.danger } }
        var symbol: String { switch self { case .success: "checkmark.circle.fill"; case .information: "info.circle.fill"; case .warning: "exclamationmark.triangle.fill"; case .failure: "xmark.octagon.fill" } }
    }
    var title: String? = nil; let message: String; let kind: Kind
    var actionTitle: String? = nil; var action: (() -> Void)? = nil; var dismiss: (() -> Void)? = nil
    @State private var copiedFailure = false

    var body: some View {
        HStack(alignment: .center, spacing: MacDesignTokens.Spacing.sm) {
            Image(systemName: kind.symbol).font(.system(size: 12.5, weight: .semibold)).foregroundStyle(kind.tint)
                .frame(width: 26, height: 26).background(kind.tint.opacity(0.12), in: RoundedRectangle(cornerRadius: 7, style: .continuous)).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: title == nil ? 0 : 2) {
                if let title { Text(title).font(.system(size: 12.5, weight: .semibold)).foregroundStyle(.primary) }
                Text(message).font(.system(size: 12.5, weight: title == nil ? .medium : .regular))
                    .foregroundStyle(title == nil ? .primary : .secondary).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: MacDesignTokens.Spacing.md)
            if kind == .failure {
                Button {
                    let pb = NSPasteboard.general; pb.clearContents()
                    pb.setString(title.map { "\($0): \(message)" } ?? message, forType: .string); copiedFailure = true
                    Task { @MainActor in try? await Task.sleep(for: .seconds(1.5)); copiedFailure = false }
                } label: { Image(systemName: copiedFailure ? "checkmark" : "doc.on.doc").font(.system(size: 11, weight: .medium)) }
                .macToolbarIcon().help(String(localized: "Copy")).accessibilityLabel(String(localized: "Copy"))
            }
            if let actionTitle, let action { Button(actionTitle, action: action).controlSize(.small) }
            if let dismiss {
                Button(action: dismiss) { Image(systemName: "xmark").font(.system(size: 9.5, weight: .semibold)) }
                    .macToolbarIcon().help(String(localized: "Dismiss")).accessibilityLabel(String(localized: "Dismiss"))
            }
        }
        .padding(.leading, MacDesignTokens.Spacing.md).padding(.trailing, dismiss == nil ? MacDesignTokens.Spacing.md : MacDesignTokens.Spacing.xs)
        .padding(.vertical, 10).frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
        .background(MacDesignColor.panel, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay { RoundedRectangle(cornerRadius: 12, style: .continuous).stroke((kind == .failure || kind == .warning) ? kind.tint.opacity(0.28) : MacDesignColor.borderSubtle, lineWidth: 1) }
        .shadow(color: Color.black.opacity(0.05), radius: 10, y: 3).macDisclosureTransition().accessibilityElement(children: .contain)
    }
}

struct MacEmptyState<Actions: View>: View {
    let title, description: Text; let symbol: String; @ViewBuilder let actions: () -> Actions
    init(_ title: LocalizedStringKey, description: LocalizedStringKey, symbol: String, @ViewBuilder actions: @escaping () -> Actions) {
        self.title = Text(title); self.description = Text(description); self.symbol = symbol; self.actions = actions
    }
    init(_ title: LocalizedStringKey, verbatimDescription: String, symbol: String, @ViewBuilder actions: @escaping () -> Actions) {
        self.title = Text(title); self.description = Text(verbatim: verbatimDescription); self.symbol = symbol; self.actions = actions
    }
    var body: some View {
        VStack(spacing: MacDesignTokens.Spacing.lg) {
            Image(systemName: symbol).font(.system(size: 21, weight: .medium)).foregroundStyle(MacDesignColor.brand.opacity(0.88)).frame(width: 48, height: 48)
                .background(MacDesignColor.brand.opacity(0.085), in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.panel, style: .continuous)).accessibilityHidden(true)
            VStack(spacing: MacDesignTokens.Spacing.xs) {
                title.font(.title3.weight(.semibold)).multilineTextAlignment(.center)
                    .accessibilityAddTraits(.isHeader).frame(maxWidth: 420)
                description.font(.body).lineSpacing(3).foregroundStyle(.primary)
                    .multilineTextAlignment(.center).fixedSize(horizontal: false, vertical: true).frame(maxWidth: 420)
            }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: MacDesignTokens.Spacing.sm) { actions() }
                VStack(spacing: MacDesignTokens.Spacing.sm) { actions() }
            }.buttonStyle(MacActionButtonStyle()).controlSize(.regular)
        }.padding(MacDesignTokens.Spacing.xxxl).frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

struct MacLoadingState: View {
    let title: String; init(_ title: String) { self.title = title }
    var body: some View {
        VStack(spacing: MacDesignTokens.Spacing.md) {
            ProgressView().controlSize(.small)
            Text(title).font(.system(size: 11.5, weight: .medium)).foregroundStyle(.secondary).multilineTextAlignment(.center)
        }.padding(MacDesignTokens.Spacing.xxl).frame(maxWidth: .infinity, maxHeight: .infinity).accessibilityElement(children: .combine).accessibilityLabel(title)
    }
}

struct MacActionButtonStyle: ButtonStyle {
    var isSelected = false; var contentInsets = MacDesignTokens.Control.textInsets
    func makeBody(configuration: Configuration) -> some View {
        MacActionButtonBody(label: configuration.label, isPressed: configuration.isPressed, isSelected: isSelected,
                            isDestructive: configuration.role == .destructive, contentInsets: contentInsets)
    }
}

private struct MacActionButtonBody<Label: View>: View {
    let label: Label; let isPressed, isSelected: Bool; var isDestructive = false; let contentInsets: EdgeInsets
    @State private var isHovered = false; @Environment(\.isEnabled) private var isEnabled; @Environment(\.colorScheme) private var colorScheme
    private var palette: AppleButtonPalette { AppleButtonTokens.palette(for: colorScheme) }
    private var variant: AppleButtonVariantTokens { isDestructive ? palette.destructive : palette.secondary }
    private var fillColor: Color { !isEnabled ? variant.disabledFill : isSelected ? palette.choice.selectedFill : isPressed ? variant.pressedFill : isHovered ? variant.hoverFill : variant.fill }
    private var borderColor: Color { !isEnabled ? variant.disabledBorder : isSelected ? palette.choice.selectedBorder : isHovered ? variant.hoverBorder : variant.border }
    var body: some View {
        label.padding(contentInsets).frame(minWidth: MacDesignTokens.Control.iconButton, minHeight: MacDesignTokens.Control.iconButton).contentShape(Rectangle())
            .background(RoundedRectangle(cornerRadius: MacDesignTokens.Radius.control, style: .continuous).fill(fillColor)
                .overlay(RoundedRectangle(cornerRadius: MacDesignTokens.Radius.control, style: .continuous).strokeBorder(borderColor, lineWidth: colorScheme == .dark ? 0.75 : 1)))
            .foregroundStyle(isEnabled ? variant.foreground : variant.disabledForeground)
            .macButtonPointer()
            .onHover { isHovered = isEnabled && $0 }.onChange(of: isEnabled) { _, enabled in if !enabled { isHovered = false } }
            .animation(.easeOut(duration: MacDesignTokens.Motion.hover), value: isHovered).animation(.easeOut(duration: MacDesignTokens.Motion.hover), value: isPressed)
    }
}

struct NolaProminentButtonStyle: ButtonStyle {
    var isDestructive = false
    func makeBody(configuration: Configuration) -> some View {
        NolaProminentButtonBody(label: configuration.label, isPressed: configuration.isPressed, isDestructive: isDestructive || configuration.role == .destructive)
    }
}
extension ButtonStyle where Self == NolaProminentButtonStyle {
    static var nolaProminent: NolaProminentButtonStyle { NolaProminentButtonStyle() }
    static var nolaDestructiveProminent: NolaProminentButtonStyle { NolaProminentButtonStyle(isDestructive: true) }
}

private struct NolaProminentButtonBody<Label: View>: View {
    let label: Label; let isPressed, isDestructive: Bool
    @State private var isHovered = false; @Environment(\.isEnabled) private var isEnabled
    @Environment(\.colorScheme) private var colorScheme; @Environment(\.controlSize) private var controlSize
    private var metrics: (insets: EdgeInsets, minHeight: CGFloat, radius: CGFloat) {
        switch controlSize {
        case .mini: (EdgeInsets(top: 2, leading: 6, bottom: 2, trailing: 6), 18, 6)
        case .small: (EdgeInsets(top: 4, leading: 10, bottom: 4, trailing: 10), 24, 7)
        case .large: (EdgeInsets(top: 8, leading: 16, bottom: 8, trailing: 16), 34, MacDesignTokens.Radius.control)
        default: (EdgeInsets(top: 6, leading: 12, bottom: 6, trailing: 12), 28, 8)
        }
    }
    private var variant: AppleButtonVariantTokens { let p = AppleButtonTokens.palette(for: colorScheme); return isDestructive ? p.destructiveProminent : p.primary }
    private var fillColor: Color { !isEnabled ? variant.disabledFill : isPressed ? variant.pressedFill : isHovered ? variant.hoverFill : variant.fill }
    private var borderColor: Color { !isEnabled ? variant.disabledBorder : isHovered ? variant.hoverBorder : variant.border }
    var body: some View {
        let m = metrics, shape = RoundedRectangle(cornerRadius: m.radius, style: .continuous)
        label.fontWeight(.medium).foregroundStyle(isEnabled ? variant.foreground : variant.disabledForeground)
            .padding(m.insets).frame(minHeight: m.minHeight)
            .background(shape.fill(fillColor).overlay(shape.strokeBorder(borderColor, lineWidth: 0.75)))
            .contentShape(shape).onHover { isHovered = isEnabled && $0 }.onChange(of: isEnabled) { _, enabled in if !enabled { isHovered = false } }
            .opacity(isEnabled || (colorScheme == .dark && !isDestructive) ? 1 : 0.45)
            .animation(.easeOut(duration: MacDesignTokens.Motion.hover), value: isHovered).animation(.easeOut(duration: MacDesignTokens.Motion.hover), value: isPressed)
    }
}

/// Translucent obsidian-glass segmented tab bar with a sliding spring pill indicator.
struct MacSegmentedTabBar<Option: Hashable>: View {
    let options: [Option]
    @Binding var selection: Option
    let title: (Option) -> String
    @Environment(\.colorScheme) private var colorScheme
    @Namespace private var indicatorNamespace
    @State private var hoveredOption: Option?

    private var pillFill: Color {
        colorScheme == .dark ? Color.white.opacity(0.14) : Color.white
    }

    private var hoverFill: Color {
        colorScheme == .dark ? Color.white.opacity(0.06) : Color.black.opacity(0.04)
    }

    private var trackFill: Color {
        colorScheme == .dark ? Color.white.opacity(0.045) : MacDesignColor.subtleFill
    }

    private var trackBackground: some View {
        let shape = Capsule(style: .continuous)
        return shape
            .fill(trackFill)
            .overlay(shape.strokeBorder(MacDesignColor.glassRim, lineWidth: 1))
    }

    @ViewBuilder
    private func segmentButton(for option: Option) -> some View {
        let isSelected = selection == option
        let isHovered = hoveredOption == option && !isSelected
        let pillShape = Capsule(style: .continuous)
        Button {
            withAnimation(.spring(response: 0.28, dampingFraction: 0.84)) {
                selection = option
            }
        } label: {
            Text(title(option))
                .font(.system(size: 13, weight: isSelected ? .semibold : .medium))
                .monospacedDigit()
                .lineLimit(1)
                .fixedSize(horizontal: true, vertical: false)
                .foregroundStyle(
                    colorScheme == .dark
                        ? (isSelected ? Color.white : Color.white.opacity(isHovered ? 0.84 : 0.62))
                        : (isSelected ? Color.black.opacity(0.88) : Color.black.opacity(isHovered ? 0.78 : 0.55))
                )
                .padding(.horizontal, 14)
                .padding(.vertical, 6)
                .background {
                    if isSelected {
                        pillShape
                            .fill(pillFill)
                            .overlay(pillShape.strokeBorder(MacDesignColor.glassRim, lineWidth: 1))
                            .shadow(color: Color.black.opacity(colorScheme == .dark ? 0.22 : 0.06), radius: 3, y: 1)
                            .matchedGeometryEffect(id: "segmentIndicator", in: indicatorNamespace)
                    } else if isHovered {
                        pillShape.fill(hoverFill)
                    }
                }
                .contentShape(pillShape)
        }
        .buttonStyle(.plain)
        .onHover { hovering in
            withAnimation(.easeOut(duration: 0.14)) {
                hoveredOption = hovering ? option : (hoveredOption == option ? nil : hoveredOption)
            }
        }
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }

    var body: some View {
        HStack(spacing: 2) {
            ForEach(options, id: \.self) { option in
                segmentButton(for: option)
            }
        }
        .padding(4)
        .background(trackBackground)
        .padding(.horizontal, 1)
        .fixedSize(horizontal: true, vertical: false)
    }
}

struct MacHorizontalBarButtonStyle: ButtonStyle {
    var isSubtle = true, isExpanded = false
    func makeBody(configuration: Configuration) -> some View {
        MacHorizontalBarButtonBody(label: configuration.label, isPressed: configuration.isPressed, isSubtle: isSubtle, isExpanded: isExpanded)
    }
}

private struct MacHorizontalBarButtonBody<Label: View>: View {
    let label: Label; let isPressed, isSubtle, isExpanded: Bool
    @State private var isHovered = false; @Environment(\.isEnabled) private var isEnabled; @Environment(\.colorSchemeContrast) private var contrast
    private var fillColor: Color {
        if !isEnabled { return isSubtle ? MacDesignColor.subtleFill.opacity(0.45) : MacDesignColor.panel }
        if isPressed { return MacDesignColor.pressed }
        if isHovered { return MacDesignColor.hover }
        if isExpanded { return isSubtle ? MacDesignColor.subtleFill.opacity(0.95) : MacDesignColor.panel }
        return isSubtle ? MacDesignColor.subtleFill.opacity(0.72) : MacDesignColor.panel
    }
    private var borderColor: Color {
        contrast == .increased ? Color.primary.opacity(0.45) : ((isEnabled && isHovered) ? MacDesignColor.controlOutline.opacity(0.65) : MacDesignColor.borderSubtle)
    }
    var body: some View {
        label.padding(.horizontal, 12).padding(.vertical, 7).frame(maxWidth: .infinity, minHeight: 36, alignment: .leading).contentShape(Rectangle())
            .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(fillColor)
                .overlay { RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(borderColor, lineWidth: contrast == .increased ? 1.2 : 0.75) })
            .foregroundStyle(isEnabled ? Color.primary : Color.secondary)
            .macButtonPointer()
            .onHover { isHovered = isEnabled && $0 }.onChange(of: isEnabled) { _, enabled in if !enabled { isHovered = false } }
            .opacity(isEnabled ? 1 : 0.45).animation(.easeOut(duration: MacDesignTokens.Motion.hover), value: isHovered).animation(.easeOut(duration: MacDesignTokens.Motion.hover), value: isPressed)
    }
}

private struct MacPlainDisclosureButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View { MacPlainDisclosureButtonBody(label: configuration.label, isPressed: configuration.isPressed) }
}

private struct MacPlainDisclosureButtonBody<Label: View>: View {
    let label: Label; let isPressed: Bool; @State private var isHovered = false; @Environment(\.isEnabled) private var isEnabled
    var body: some View {
        label.padding(.horizontal, MacRowDisclosureStyle.plainInset).padding(.vertical, 4).frame(maxWidth: .infinity, minHeight: 28, alignment: .leading).contentShape(Rectangle())
            .background(!isEnabled ? Color.clear : isPressed ? MacDesignColor.pressed : isHovered ? MacDesignColor.hover : Color.clear, in: RoundedRectangle(cornerRadius: 6, style: .continuous))
            .foregroundStyle(isEnabled ? Color.primary : Color.secondary)
            .macButtonPointer()
            .onHover { isHovered = isEnabled && $0 }.onChange(of: isEnabled) { _, enabled in if !enabled { isHovered = false } }
            .opacity(isEnabled ? 1 : 0.45).animation(.easeOut(duration: MacDesignTokens.Motion.hover), value: isHovered).animation(.easeOut(duration: MacDesignTokens.Motion.hover), value: isPressed)
    }
}

struct MacRowDisclosureStyle: DisclosureGroupStyle {
    static let plainInset: CGFloat = 6
    var toggleIdentifier = ""
    var isPlain = false
    var isTool = false
    var showsHeader = true
    func makeBody(configuration: Configuration) -> some View {
        VStack(alignment: .leading, spacing: isTool ? 0 : 6) {
            if showsHeader {
                disclosureButton(configuration: configuration).accessibilityIdentifier(toggleIdentifier)
                    .accessibilityValue(configuration.isExpanded ? Text("Expanded", tableName: "Chat") : Text("Collapsed", tableName: "Chat"))
            }
            if isTool { ReasoningReveal(expanded: configuration.isExpanded) { configuration.content } }
            else if configuration.isExpanded { configuration.content.macDisclosureTransition() }
        }
    }
    @ViewBuilder private func disclosureButton(configuration: Configuration) -> some View {
        let button = Button {
            withAnimation(isTool ? ReasoningMotion.reveal : MacDesignTokens.Motion.disclosureAnimation) { configuration.isExpanded.toggle() }
        } label: {
            HStack(spacing: 8) {
                configuration.label; Spacer(minLength: 8)
                Image(systemName: "chevron.down").font(.system(size: 10.5, weight: .semibold)).foregroundStyle(.secondary)
                    .rotationEffect(.degrees(configuration.isExpanded ? 180 : 0)).accessibilityHidden(true)
            }.frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
        }
        if isPlain { button.buttonStyle(MacPlainDisclosureButtonStyle()) }
        else { button.buttonStyle(MacHorizontalBarButtonStyle(isSubtle: true, isExpanded: configuration.isExpanded)) }
    }
}

struct MacDropdownOption: Identifiable {
    let id, title: String; let isSelected: Bool; var isAvailable = true; let action: @MainActor () -> Void
}

struct MacSelectionDropdownBar<Selection: Hashable>: View {
    var symbol: String? = nil; let title: String; var identifier = ""; @Binding var selection: Selection
    let options: [(value: Selection, title: String, isEnabled: Bool)]
    init(symbol: String? = nil, title: String, identifier: String = "", selection: Binding<Selection>, options: [(value: Selection, title: String)]) {
        self.symbol = symbol; self.title = title; self.identifier = identifier; self._selection = selection; self.options = options.map { ($0.value, $0.title, true) }
    }
    init(symbol: String? = nil, title: String, identifier: String = "", selection: Binding<Selection>, optionsWithAvailability: [(value: Selection, title: String, isEnabled: Bool)]) {
        self.symbol = symbol; self.title = title; self.identifier = identifier; self._selection = selection; self.options = optionsWithAvailability
    }
    var body: some View {
        MacHorizontalDropdownBar(symbol: symbol, title: title, selectionTitle: options.first(where: { $0.value == selection })?.title ?? "", identifier: identifier,
            options: options.enumerated().map { index, item in
                MacDropdownOption(id: "\(index)-\(item.title)", title: item.title, isSelected: item.value == selection, isAvailable: item.isEnabled) {
                    guard item.isEnabled else { return }; selection = item.value
                }
            })
    }
}

struct MacHorizontalDropdownBar: View {
    var symbol: String? = nil; let title, selectionTitle: String; var identifier = ""; let options: [MacDropdownOption]
    @State private var isHovered = false; @State private var isPressed = false
    @Environment(\.isEnabled) private var isEnabled; @Environment(\.colorScheme) private var colorScheme; @Environment(\.colorSchemeContrast) private var contrast
    private var fillColor: Color { !isEnabled ? MacDesignColor.subtleFill.opacity(0.45) : isPressed ? MacDesignColor.pressed : isHovered ? MacDesignColor.hover : MacDesignColor.subtleFill.opacity(0.72) }
    private var borderColor: Color { contrast == .increased ? Color.primary.opacity(0.45) : ((isEnabled && isHovered) ? MacDesignColor.controlOutline.opacity(0.65) : MacDesignColor.borderSubtle) }
    var body: some View {
        ZStack {
            HStack(spacing: 9) {
                if let symbol {
                    Image(systemName: symbol).font(.system(size: MacDesignTokens.Typography.inspectorDetail, weight: .semibold)).foregroundStyle(.secondary)
                        .frame(width: 24, height: 24).background(Color.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                }
                Text(title).font(.system(size: 13, weight: .medium)).foregroundStyle(isEnabled ? Color.primary : Color.secondary).lineLimit(1)
                Spacer(minLength: 8)
                Text(selectionTitle).font(.system(size: 12.5)).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                Image(systemName: "chevron.down").font(.system(size: 10.5, weight: .semibold)).foregroundStyle(.secondary)
            }
            .padding(.horizontal, 12).padding(.vertical, 7).frame(maxWidth: .infinity, minHeight: 36, alignment: .leading)
            .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(fillColor)
                .overlay { RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(borderColor, lineWidth: contrast == .increased ? 1.2 : 0.75) })
            .opacity(isEnabled ? 1 : 0.45).accessibilityHidden(true)

            MacPopUpButtonOverlay(title: title, selectionTitle: selectionTitle, identifier: identifier, options: options, isEnabled: isEnabled, colorScheme: colorScheme,
                                  onHoverChange: { isHovered = isEnabled && $0 }, onMenuVisibilityChange: { isPressed = isEnabled && $0 })
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .frame(maxWidth: .infinity, minHeight: 36, alignment: .leading)
        .onChange(of: isEnabled) { _, enabled in if !enabled { isHovered = false; isPressed = false } }
        .animation(.easeOut(duration: MacDesignTokens.Motion.hover), value: isHovered).animation(.easeOut(duration: MacDesignTokens.Motion.hover), value: isPressed)
    }
}

private final class SilentPopUpButtonCell: NSPopUpButtonCell {
    override func draw(withFrame cellFrame: NSRect, in controlView: NSView) {}
    override func drawInterior(withFrame cellFrame: NSRect, in controlView: NSView) {}
    override func drawBezel(withFrame frame: NSRect, in controlView: NSView) {}
    override func drawFocusRingMask(withFrame cellFrame: NSRect, in controlView: NSView) {}
}

private final class SilentPopUpButton: NSPopUpButton {
    var onHoverChange: ((Bool) -> Void)?; var onMenuVisibilityChange: ((Bool) -> Void)?; private var trackingAreaRef: NSTrackingArea?
    override class var cellClass: AnyClass? { get { SilentPopUpButtonCell.self } set {} }
    override var intrinsicContentSize: NSSize { NSSize(width: NSView.noIntrinsicMetric, height: 36) }
    override func updateTrackingAreas() {
        super.updateTrackingAreas(); if let trackingAreaRef { removeTrackingArea(trackingAreaRef) }
        let area = NSTrackingArea(rect: bounds, options: [.mouseEnteredAndExited, .activeAlways, .inVisibleRect], owner: self, userInfo: nil)
        addTrackingArea(area); trackingAreaRef = area
    }
    override func mouseEntered(with event: NSEvent) { onHoverChange?(true); super.mouseEntered(with: event) }
    override func mouseExited(with event: NSEvent) { onHoverChange?(false); super.mouseExited(with: event) }
    override func willOpenMenu(_ menu: NSMenu, with event: NSEvent) { menu.minimumWidth = max(160, bounds.width); onMenuVisibilityChange?(true); super.willOpenMenu(menu, with: event) }
    override func didCloseMenu(_ menu: NSMenu, with event: NSEvent?) { onMenuVisibilityChange?(false); super.didCloseMenu(menu, with: event) }
}

private struct MacPopUpButtonOverlay: NSViewRepresentable {
    let title, selectionTitle, identifier: String; let options: [MacDropdownOption]; let isEnabled: Bool; let colorScheme: ColorScheme
    let onHoverChange: (Bool) -> Void; let onMenuVisibilityChange: (Bool) -> Void
    func makeCoordinator() -> Coordinator { Coordinator() }
    func makeNSView(context: Context) -> SilentPopUpButton {
        let button = SilentPopUpButton(frame: .zero, pullsDown: false)
        button.cell = SilentPopUpButtonCell(textCell: "", pullsDown: false)
        button.pullsDown = false; button.isBordered = false; button.bezelStyle = .regularSquare; button.autoenablesItems = false; button.preferredEdge = .maxY
        return button
    }
    func updateNSView(_ button: SilentPopUpButton, context: Context) {
        context.coordinator.options = options; button.onHoverChange = onHoverChange; button.onMenuVisibilityChange = onMenuVisibilityChange
        button.isEnabled = isEnabled; button.appearance = NSAppearance(named: colorScheme == .dark ? .darkAqua : .aqua)
        button.setAccessibilityLabel(title); button.setAccessibilityValue(selectionTitle); button.setAccessibilityIdentifier(identifier)
        guard let menu = button.menu else { return }
        menu.autoenablesItems = false; menu.minimumWidth = max(160, button.bounds.width); menu.removeAllItems()
        var selectedIndex: Int?
        for (index, option) in options.enumerated() {
            let item = NSMenuItem(title: option.title, action: #selector(Coordinator.selectOption(_:)), keyEquivalent: "")
            item.target = context.coordinator; item.tag = index; item.isEnabled = option.isAvailable; item.state = option.isSelected ? .on : .off
            menu.addItem(item)
            if option.isSelected && selectedIndex == nil { selectedIndex = index }
        }
        if let selectedIndex { button.selectItem(at: selectedIndex) } else { button.select(nil) }
    }
    @MainActor final class Coordinator: NSObject {
        var options: [MacDropdownOption] = []
        @objc func selectOption(_ sender: NSMenuItem) {
            guard options.indices.contains(sender.tag), options[sender.tag].isAvailable else { return }
            options[sender.tag].action()
        }
    }
}

struct MacSwitchToggleStyle: ToggleStyle {
    var showsLabel = true
    func makeBody(configuration: Configuration) -> some View { MacSwitchToggleBody(configuration: configuration, showsLabel: showsLabel) }
}
extension ToggleStyle where Self == MacSwitchToggleStyle {
    static var macSwitch: MacSwitchToggleStyle { MacSwitchToggleStyle(showsLabel: true) }
    static var macSwitchControl: MacSwitchToggleStyle { MacSwitchToggleStyle(showsLabel: false) }
}

private struct MacSwitchPressButtonStyle: ButtonStyle {
    let showsLabel, isOn: Bool; @Binding var isHovered: Bool
    @Environment(\.isEnabled) private var isEnabled; @Environment(\.colorScheme) private var colorScheme; @Environment(\.colorSchemeContrast) private var contrast
    func makeBody(configuration: Configuration) -> some View {
        Group {
            if showsLabel {
                HStack(alignment: .center, spacing: 12) { configuration.label.frame(maxWidth: .infinity, alignment: .leading); switchTrack(isPressed: configuration.isPressed) }
            } else { switchTrack(isPressed: configuration.isPressed).fixedSize() }
        }
        .contentShape(Rectangle()).onHover { isHovered = isEnabled && $0 }.onChange(of: isEnabled) { _, enabled in if !enabled { isHovered = false } }
        .opacity(isEnabled ? 1 : 0.52).animation(MacDesignTokens.Motion.responsive, value: isOn)
        .animation(.easeOut(duration: MacDesignTokens.Motion.hover), value: configuration.isPressed).animation(.easeOut(duration: MacDesignTokens.Motion.hover), value: isHovered)
    }
    private func switchTrack(isPressed: Bool) -> some View {
        let trackFill: Color = isOn
            ? ((isEnabled && isHovered) ? MacDesignColor.switchTrackOnHover : MacDesignColor.switchTrackOn)
            : ((isEnabled && isHovered) ? MacDesignColor.switchTrackOffHover : MacDesignColor.switchTrackOff)
        let offStrokeColor: Color = contrast == .increased ? Color.primary.opacity(0.65) : MacDesignColor.switchBorderOff
        return ZStack(alignment: isOn ? .trailing : .leading) {
            Capsule(style: .circular).fill(trackFill)
            if !isOn || contrast == .increased {
                Capsule(style: .circular).strokeBorder(isOn ? Color.primary.opacity(0.45) : offStrokeColor, lineWidth: contrast == .increased ? 1.2 : 0.8)
            }
            Capsule(style: .circular).fill(Color.white).frame(width: (isEnabled && isPressed) ? 18 : 16, height: 16)
                .shadow(color: .black.opacity(colorScheme == .dark ? 0.34 : 0.16), radius: 1.5, y: 0.6).padding(2)
        }.frame(width: 36, height: 20)
    }
}

private struct MacSwitchToggleBody: View {
    let configuration: ToggleStyleConfiguration; let showsLabel: Bool; @State private var isHovered = false; @Environment(\.isEnabled) private var isEnabled
    var body: some View {
        Button { withAnimation(MacDesignTokens.Motion.responsive) { configuration.isOn.toggle() } } label: { configuration.label }
            .buttonStyle(MacSwitchPressButtonStyle(showsLabel: showsLabel, isOn: configuration.isOn, isHovered: $isHovered))
            .disabled(!isEnabled).accessibilityValue(Text(configuration.isOn ? String(localized: "Enabled") : String(localized: "Disabled")))
    }
}
