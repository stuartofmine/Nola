// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Implements DesignSystem logic in the iOS UI layer.
// - Interfaces:
//   - DesignTokens
//   - NolaPage
//   - NolaPageHeader
//   - NolaCard
//   - NolaDivider
//   - NolaBadge
//   - NolaIconBadge
//   - NolaInlineEmptyState
//   - NolaTactilePressStyle
// - APIs:
//   - none
//
import SwiftUI
import UIKit

// MARK: - Nola Design System

struct DesignTokens {
    // Shared semantic colors for reading, navigation and interactive controls.
    private static func mobileColor(_ light: UInt32, _ dark: UInt32) -> Color {
        Color(uiColor: UIColor { traits in
            let rgb = traits.userInterfaceStyle == .dark ? dark : light
            return UIColor(red: CGFloat((rgb >> 16) & 255) / 255,
                           green: CGFloat((rgb >> 8) & 255) / 255,
                           blue: CGFloat(rgb & 255) / 255, alpha: 1)
        })
    }
    static let primaryColor = mobileColor(0x111113, 0xF5F5F7)
    static let actionColor = mobileColor(0x18181B, 0xF5F5F7)
    static let contentColor = primaryColor
    static let secondaryContentColor = mobileColor(0x4A4A54, 0xB4B4BE)
    static let onActionColor = mobileColor(0xFFFFFF, 0x000000)
    static let onAccentColor = onActionColor
    static let accentSubtleColor = mobileColor(0xEAE8E3, 0x2A2A2F)
    static let activePillColor = mobileColor(0xEAE8E3, 0x2A2A2F)
    static let chatBackgroundColor = mobileColor(0xF7F6F3, 0x09090B)
    static let successColor = Color("NolaSuccess")
    static let warningColor = Color("NolaWarning")
    static let dangerColor = Color("NolaDanger")
    static let infoColor = mobileColor(0x2563EB, 0x6CA8FF)

    // Both Apple clients align fallback surfaces with canonical Liquid Obsidian & Porcelain tokens.
    static let backgroundColor = mobileColor(0xF7F6F3, 0x09090B)
    static let chromeColor = mobileColor(0xF7F6F3, 0x09090B)
    static let surfaceColor = mobileColor(0xFFFFFF, 0x18181B)
    static let cardBackgroundColor = surfaceColor
    static let elevatedColor = mobileColor(0xFFFFFF, 0x222226)
    static let rowFillColor = mobileColor(0xF1EFEA, 0x1E1E22)
    static let choiceFillColor = mobileColor(0xF2F2F7, 0x242426)
    static let choiceSelectedFillColor = mobileColor(0x18181B, 0x2C2C2E)
    static let choiceSelectedForegroundColor = mobileColor(0xFFFFFF, 0xF5F5F7)
    static let choiceSelectedBorderColor = Color(uiColor: UIColor { traits in
        traits.userInterfaceStyle == .dark ? UIColor.white.withAlphaComponent(0.18) : .clear
    })
    static let userBubbleColor = mobileColor(0x18181B, 0x2C2C2E)
    static let userBubbleForegroundColor = mobileColor(0xFFFFFF, 0xF5F5F7)
    static let userBubbleBorderColor = mobileColor(0x18181B, 0x3A3A3D)
    static let secondaryBackgroundColor = rowFillColor
    static let mutedFillColor = secondaryBackgroundColor
    static let switchTintColor = successColor
    static let borderColor = mobileColor(0xE5E5EA, 0x262629)
    static let strongBorderColor = Color("NolaControlOutline")
    static let separatorColor = mobileColor(0xE5E5EA, 0x262629)

    static func hairlineBorderColor(for colorScheme: ColorScheme) -> Color {
        colorScheme == .dark ? Color.white.opacity(0.11) : Color.black.opacity(0.075)
    }

    static func glassRimColor(for colorScheme: ColorScheme) -> Color {
        colorScheme == .dark ? Color.white.opacity(0.16) : Color.black.opacity(0.09)
    }

    static func glassTintColor(for colorScheme: ColorScheme, strong: Bool = false) -> Color {
        if colorScheme == .dark {
            return Color(red: 28 / 255, green: 28 / 255, blue: 30 / 255).opacity(strong ? 0.72 : 0.56)
        }
        return Color.white.opacity(strong ? 0.76 : 0.62)
    }

    static func dashedBorderColor(for colorScheme: ColorScheme) -> Color {
        colorScheme == .dark ? Color.white.opacity(0.17) : Color.black.opacity(0.16)
    }

    static func floatingShadowColor(for colorScheme: ColorScheme) -> Color {
        Color.black.opacity(colorScheme == .dark ? 0.52 : 0.08)
    }

    static func focusBorderColor(for colorScheme: ColorScheme) -> Color {
        colorScheme == .dark ? Color.white.opacity(0.26) : Color.black.opacity(0.22)
    }

    static func choiceSelectedBorderColor(for colorScheme: ColorScheme) -> Color {
        colorScheme == .dark ? Color.white.opacity(0.24) : Color(red: 24 / 255, green: 24 / 255, blue: 27 / 255)
    }

    static let overlayStrongOpacity = 0.18
    static let overlayMediumOpacity = 0.12
    static let overlaySoftOpacity = 0.07

    static let spacing_xs: CGFloat = 4
    static let spacing_sm: CGFloat = 8
    static let spacing_md: CGFloat = 12
    static let spacing_lg: CGFloat = 16
    static let spacing_xl: CGFloat = 24

    static let radius_sm: CGFloat = 8
    static let radius_md: CGFloat = 12
    static let radius_lg: CGFloat = 16
    static let radius_xl: CGFloat = 18
    static let radius_card: CGFloat = 20
    static let radius_message: CGFloat = 22
    static let radius_floating: CGFloat = 26
    static let radius_pill: CGFloat = 999

    static let rowHeightCompact: CGFloat = 44
    static let rowHeightStandard: CGFloat = 56
    static let iconBadgeSizeSmall: CGFloat = 28
    static let iconBadgeSize: CGFloat = 32
    static let iconBadgeSizeLarge: CGFloat = 40
    static let pageMaxWidth: CGFloat = 840
    static let pageBottomInset: CGFloat = 56

    static let motionFast = 0.10
    static let motionBase = 0.18
    static let motionSlow = 0.22
    static let streamRevealDuration = 0.12
    static let maximumVisualBacklog = 0.32
    static let followIntervalNanoseconds: UInt64 = 16_000_000
    static let followPasses = 12
    static let reducedMotionFollowIntervalNanoseconds: UInt64 = 16_000_000
    static let reducedMotionFollowPasses = 2

    static var disclosureAnimation: Animation {
        .timingCurve(0.20, 0.74, 0.24, 1.00, duration: motionBase)
    }

    static var streamRevealAnimation: Animation {
        .timingCurve(0.16, 0.76, 0.22, 1.00, duration: streamRevealDuration)
    }

    static var responsiveAnimation: Animation {
        .snappy(duration: motionBase, extraBounce: 0)
    }

    static var revealAnimation: Animation {
        .smooth(duration: motionSlow)
    }
}

extension View {
    /// Content stays on its reading axis; reduced motion removes the fade.
    @ViewBuilder
    func nolaDisclosureTransition(reduceMotion: Bool) -> some View {
        if reduceMotion {
            transition(.identity)
        } else {
            transition(.opacity)
        }
    }
}

/// A platform-native disclosure with one motion contract across management
/// pages. Keeping expansion in our design system avoids relying on the
/// OS-version-specific animation used by `DisclosureGroup`.
struct NolaDisclosure<Label: View, Content: View>: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Binding private var isExpanded: Bool
    private let label: Label
    private let content: Content

    init(
        isExpanded: Binding<Bool>,
        @ViewBuilder content: () -> Content,
        @ViewBuilder label: () -> Label
    ) {
        _isExpanded = isExpanded
        self.label = label()
        self.content = content()
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button {
                withAnimation(reduceMotion ? nil : DesignTokens.disclosureAnimation) {
                    isExpanded.toggle()
                }
            } label: {
                HStack(spacing: DesignTokens.spacing_sm) {
                    label
                    Spacer(minLength: DesignTokens.spacing_sm)
                    Image(systemName: "chevron.down")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.secondary)
                        .rotationEffect(.degrees(isExpanded ? 180 : 0))
                }
                .frame(minHeight: 44)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityValue(
                isExpanded ? Text("Expanded") : Text("Collapsed")
            )

            if isExpanded {
                content
                    .nolaDisclosureTransition(reduceMotion: reduceMotion)
            }
        }
    }
}

@MainActor
enum NolaHaptics {
    private static let selectionGenerator = UISelectionFeedbackGenerator()
    private static let actionGenerator = UIImpactFeedbackGenerator(style: .light)
    private static let notificationGenerator = UINotificationFeedbackGenerator()

    static func selection() {
        selectionGenerator.selectionChanged()
        selectionGenerator.prepare()
    }

    static func primaryAction() {
        actionGenerator.impactOccurred(intensity: 0.72)
        actionGenerator.prepare()
    }

    static func success() {
        notificationGenerator.notificationOccurred(.success)
        notificationGenerator.prepare()
    }

    static func warning() {
        notificationGenerator.notificationOccurred(.warning)
        notificationGenerator.prepare()
    }
}

struct NolaPrimaryButtonStyle: ButtonStyle {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.colorScheme) private var colorScheme
    var cornerRadius: CGFloat = DesignTokens.radius_md

    private var fillColor: Color {
        if !isEnabled {
            return colorScheme == .dark ? Color.white.opacity(0.08) : DesignTokens.rowFillColor
        }
        if colorScheme == .dark {
            return Color(red: 44 / 255, green: 44 / 255, blue: 46 / 255)
        }
        return DesignTokens.actionColor
    }

    private var foregroundColor: Color {
        if !isEnabled {
            return colorScheme == .dark ? Color.white.opacity(0.36) : DesignTokens.secondaryContentColor
        }
        return colorScheme == .dark
            ? Color(red: 245 / 255, green: 245 / 255, blue: 247 / 255)
            : DesignTokens.onActionColor
    }

    private var borderColor: Color {
        if colorScheme == .dark {
            return isEnabled ? Color.white.opacity(0.18) : Color.white.opacity(0.06)
        }
        return Color.clear
    }

    func makeBody(configuration: Configuration) -> some View {
        let shape = RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
        configuration.label
            .foregroundStyle(foregroundColor)
            .frame(minWidth: 44, minHeight: 44)
            .background(fillColor, in: shape)
            .overlay(
                shape.strokeBorder(borderColor, lineWidth: 1)
            )
            .contentShape(shape)
            .scaleEffect(configuration.isPressed && !reduceMotion ? 0.98 : 1)
            .opacity(configuration.isPressed ? 0.84 : 1)
            .animation(
                reduceMotion ? nil : .easeOut(duration: DesignTokens.motionFast),
                value: configuration.isPressed
            )
    }
}

struct NolaSecondaryButtonStyle: ButtonStyle {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.colorScheme) private var colorScheme
    var cornerRadius: CGFloat = DesignTokens.radius_md
    var horizontalPadding: CGFloat = 14

    func makeBody(configuration: Configuration) -> some View {
        let shape = RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
        let isDestructive = configuration.role == .destructive
        configuration.label
            .foregroundStyle(
                isEnabled
                    ? (isDestructive ? DesignTokens.dangerColor : DesignTokens.contentColor)
                    : DesignTokens.secondaryContentColor.opacity(0.6)
            )
            .padding(.horizontal, horizontalPadding)
            .frame(minWidth: 44, minHeight: 44)
            .background(
                configuration.isPressed
                    ? (colorScheme == .dark ? Color.white.opacity(0.10) : DesignTokens.rowFillColor)
                    : DesignTokens.choiceFillColor,
                in: shape
            )
            .overlay(
                shape.strokeBorder(
                    isDestructive ? DesignTokens.dangerColor.opacity(0.32) : DesignTokens.borderColor,
                    lineWidth: 1
                )
            )
            .contentShape(shape)
            .scaleEffect(configuration.isPressed && !reduceMotion ? 0.98 : 1)
            .opacity(isEnabled ? (configuration.isPressed ? 0.88 : 1) : 0.5)
            .animation(
                reduceMotion ? nil : .easeOut(duration: DesignTokens.motionFast),
                value: configuration.isPressed
            )
    }
}

struct NolaPressableButtonStyle: ButtonStyle {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .frame(minWidth: 44, minHeight: 44)
            .contentShape(Rectangle())
            .background(configuration.isPressed ? DesignTokens.rowFillColor : Color.clear, in: RoundedRectangle(cornerRadius: DesignTokens.radius_sm, style: .continuous))
            .animation(
                reduceMotion ? nil : .easeOut(duration: DesignTokens.motionFast),
                value: configuration.isPressed
            )
    }
}

struct NolaTactilePressStyle: ButtonStyle {
    enum Preset {
        case control
        case card

        var pressedScale: CGFloat {
            switch self {
            case .control: return 0.94
            case .card: return 0.98
            }
        }

        var pressedOpacity: Double {
            switch self {
            case .control: return 0.86
            case .card: return 0.92
            }
        }
    }

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let preset: Preset

    init(preset: Preset = .control) {
        self.preset = preset
    }

    func makeBody(configuration: Configuration) -> some View {
        let isPressed = configuration.isPressed
        configuration.label
            .scaleEffect(isPressed && !reduceMotion ? preset.pressedScale : 1)
            .opacity(isPressed ? preset.pressedOpacity : 1)
            .animation(
                reduceMotion ? nil : .spring(response: 0.22, dampingFraction: 0.72),
                value: isPressed
            )
    }
}

extension ButtonStyle where Self == NolaTactilePressStyle {
    static var nolaTactileControl: NolaTactilePressStyle {
        NolaTactilePressStyle(preset: .control)
    }

    static var nolaTactileCard: NolaTactilePressStyle {
        NolaTactilePressStyle(preset: .card)
    }
}

struct NolaPageBackground: View {
    var body: some View {
        DesignTokens.backgroundColor
            .ignoresSafeArea()
            .accessibilityHidden(true)
    }
}

struct NolaPage<Content: View>: View {
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    let content: Content

    init(@ViewBuilder content: () -> Content) {
        self.content = content()
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: DesignTokens.spacing_xl) {
                content
            }
            .frame(maxWidth: DesignTokens.pageMaxWidth, alignment: .leading)
            .frame(maxWidth: .infinity, alignment: .center)
            .padding(.horizontal, horizontalSizeClass == .regular ? DesignTokens.spacing_xl : DesignTokens.spacing_lg)
            .padding(.top, DesignTokens.spacing_lg)
            .padding(.bottom, DesignTokens.pageBottomInset)
        }
        .scrollContentBackground(.hidden)
        .clipped()
        .background(NolaPageBackground())
    }
}

struct NolaPageHeader: View {
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    let icon: String?
    let title: String
    let subtitle: String?
    var tint: Color = DesignTokens.primaryColor
    var trailing: AnyView?

    init<Trailing: View>(
        icon: String? = nil,
        title: String,
        subtitle: String? = nil,
        tint: Color = DesignTokens.primaryColor,
        @ViewBuilder trailing: () -> Trailing
    ) {
        self.icon = icon
        self.title = title
        self.subtitle = subtitle
        self.tint = tint
        self.trailing = AnyView(trailing())
    }

    init(icon: String? = nil, title: String, subtitle: String? = nil, tint: Color = DesignTokens.primaryColor) {
        self.icon = icon
        self.title = title
        self.subtitle = subtitle
        self.tint = tint
        self.trailing = nil
    }

    var body: some View {
        if dynamicTypeSize.isAccessibilitySize {
            VStack(alignment: .leading, spacing: DesignTokens.spacing_md) {
                heading
                if let trailing { trailing }
            }
        } else if let trailing {
            ViewThatFits(in: .horizontal) {
                HStack(alignment: .center, spacing: DesignTokens.spacing_md) {
                    heading
                    Spacer(minLength: 0)
                    trailing.fixedSize()
                }
                VStack(alignment: .leading, spacing: DesignTokens.spacing_md) {
                    heading
                    trailing
                }
            }
        } else {
            heading
        }
    }

    private var heading: some View {
        let layout = dynamicTypeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: DesignTokens.spacing_md))
            : AnyLayout(HStackLayout(alignment: .center, spacing: DesignTokens.spacing_md))
        return layout {
            if let icon, !icon.isEmpty {
                ZStack {
                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                        .fill(tint.opacity(0.09))
                        .frame(width: 40, height: 40)
                    Image(systemName: icon)
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundColor(tint)
                }
            }

            VStack(alignment: .leading, spacing: 3) {
                Text(title)
                    .font(.system(.title2, design: .default, weight: .semibold))
                    .foregroundColor(DesignTokens.contentColor)
                    .fixedSize(horizontal: false, vertical: true)
                if let subtitle, !subtitle.isEmpty {
                    Text(subtitle)
                        .font(.subheadline)
                        .foregroundColor(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }

            if !dynamicTypeSize.isAccessibilitySize { Spacer(minLength: DesignTokens.spacing_sm) }

        }
    }
}

struct NolaCard<Content: View>: View {
    @Environment(\.colorScheme) private var colorScheme
    let content: Content

    init(@ViewBuilder content: () -> Content) {
        self.content = content()
    }

    private var strokeColor: Color {
        DesignTokens.hairlineBorderColor(for: colorScheme)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: DesignTokens.spacing_md) {
            content
        }
        .padding(DesignTokens.spacing_lg)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(NolaSurfaceBackground(fill: DesignTokens.surfaceColor, border: strokeColor,
                                          cornerRadius: DesignTokens.radius_card))
        .shadow(
            color: colorScheme == .dark ? Color.clear : Color.black.opacity(0.035),
            radius: 10,
            x: 0,
            y: 3
        )
    }
}

struct NolaPressableStyle: ButtonStyle {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .frame(minWidth: 44, minHeight: 44)
            .contentShape(Rectangle())
            .background(configuration.isPressed ? DesignTokens.rowFillColor : Color.clear, in: RoundedRectangle(cornerRadius: DesignTokens.radius_sm, style: .continuous))
            .animation(reduceMotion ? nil : DesignTokens.responsiveAnimation, value: configuration.isPressed)
    }
}

struct NolaDivider: View {
    @Environment(\.colorScheme) private var colorScheme
    var leading: CGFloat = 0
    var trailing: CGFloat = 0

    var body: some View {
        Rectangle()
            .fill(colorScheme == .dark ? Color.white.opacity(0.08) : DesignTokens.separatorColor)
            .frame(height: 1)
            .padding(.leading, leading)
            .padding(.trailing, trailing)
    }
}

struct NolaBadge: View {
    let text: String
    let icon: String?
    let tint: Color

    init(_ text: String, icon: String? = nil, tint: Color = DesignTokens.primaryColor) {
        self.text = text
        self.icon = icon
        self.tint = tint
    }

    var body: some View {
        HStack(spacing: 5) {
            if let icon {
                Image(systemName: icon)
                    .font(.caption2.weight(.bold))
            }
            Text(text)
                .font(.caption.weight(.semibold))
                .lineLimit(1)
        }
        .foregroundColor(tint)
        .padding(.horizontal, 9)
        .padding(.vertical, 5)
        .background(tint.opacity(DesignTokens.overlayMediumOpacity))
        .clipShape(Capsule())
    }
}

struct NolaIconBadge: View {
    let icon: String
    var tint: Color = DesignTokens.primaryColor
    var size: CGFloat = DesignTokens.iconBadgeSize

    var body: some View {
        Image(systemName: icon)
            .font(.system(size: max(12, size * 0.45), weight: .semibold))
            .foregroundColor(tint)
            .frame(width: size, height: size)
            .background(
                Circle()
                    .fill(tint.opacity(DesignTokens.overlayMediumOpacity))
            )
    }
}

struct NolaInlineEmptyState: View {
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @Environment(\.colorScheme) private var colorScheme
    let icon: String
    let title: String
    let message: String?
    var tint: Color = DesignTokens.primaryColor
    var actionTitle: String?
    var action: (() -> Void)?

    init(
        icon: String,
        title: String,
        message: String? = nil,
        tint: Color = DesignTokens.primaryColor,
        actionTitle: String? = nil,
        action: (() -> Void)? = nil
    ) {
        self.icon = icon
        self.title = title
        self.message = message
        self.tint = tint
        self.actionTitle = actionTitle
        self.action = action
    }

    var body: some View {
        let layout = dynamicTypeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: DesignTokens.spacing_md))
            : AnyLayout(HStackLayout(alignment: .top, spacing: DesignTokens.spacing_md))
        return layout {
            NolaIconBadge(icon: icon, tint: tint, size: DesignTokens.iconBadgeSizeLarge)

            VStack(alignment: .leading, spacing: 5) {
                Text(title)
                    .font(.subheadline.weight(.semibold))
                    .foregroundColor(.primary)
                    .fixedSize(horizontal: false, vertical: true)
                if let message, !message.isEmpty {
                    Text(message)
                        .font(.subheadline)
                        .foregroundColor(.secondary)
                        .multilineTextAlignment(.leading)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if let actionTitle, let action {
                    Button(action: action) {
                        Text(actionTitle)
                            .font(.subheadline.weight(.semibold))
                            .frame(minHeight: DesignTokens.rowHeightCompact)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(NolaSecondaryButtonStyle(cornerRadius: DesignTokens.radius_sm))
                    .padding(.top, 2)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(DesignTokens.spacing_md)
        .frame(maxWidth: .infinity, minHeight: DesignTokens.rowHeightStandard, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: DesignTokens.radius_lg, style: .continuous)
                .fill(DesignTokens.rowFillColor)
        )
        .overlay(
            RoundedRectangle(cornerRadius: DesignTokens.radius_lg, style: .continuous)
                .stroke(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 1)
        )
    }
}

struct NolaStatCard: View {
    let title: String
    let value: String
    let icon: String
    let tint: Color
    var subtitle: String?

    var body: some View {
        NolaCard {
            HStack(alignment: .top) {
                VStack(alignment: .leading, spacing: 6) {
                    Text(title)
                        .font(.caption.weight(.semibold))
                        .foregroundColor(.secondary)
                    Text(value)
                        .font(.title2.weight(.bold))
                    if let subtitle {
                        Text(subtitle)
                            .font(.caption)
                            .foregroundColor(.secondary)
                    }
                }
                Spacer()
                Image(systemName: icon)
                    .font(.system(size: 18, weight: .semibold))
                    .foregroundColor(tint)
                    .frame(width: 38, height: 38)
                    .background(tint.opacity(DesignTokens.overlayMediumOpacity))
                    .clipShape(RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous))
            }
        }
    }
}

struct NolaEmptyState: View {
    let icon: String
    let title: String
    let message: String
    var actionTitle: String?
    var action: (() -> Void)?

    var body: some View {
        NolaCard {
            VStack(alignment: .leading, spacing: DesignTokens.spacing_md) {
                Image(systemName: icon)
                    .font(.system(size: 24, weight: .semibold))
                    .foregroundColor(DesignTokens.primaryColor)
                    .frame(width: 52, height: 52)
                    .background(DesignTokens.primaryColor.opacity(DesignTokens.overlayMediumOpacity))
                    .clipShape(RoundedRectangle(cornerRadius: DesignTokens.radius_xl, style: .continuous))
                Text(title)
                    .font(.headline)
                Text(message)
                    .font(.subheadline)
                    .foregroundColor(.secondary)
                    .multilineTextAlignment(.leading)
                if let actionTitle, let action {
                    Button(action: action) {
                        Text(actionTitle)
                            .font(.subheadline.weight(.semibold))
                            .padding(.horizontal, DesignTokens.spacing_lg)
                    }
                    .buttonStyle(NolaPrimaryButtonStyle())
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

struct NolaSectionTitle: View {
    let icon: String?
    let title: String

    init(icon: String? = nil, title: String) {
        self.icon = icon
        self.title = title
    }

    var body: some View {
        HStack(spacing: 8) {
            if let icon, !icon.isEmpty {
                Image(systemName: icon)
                    .font(.caption.weight(.bold))
                    .foregroundColor(DesignTokens.primaryColor)
                    .frame(width: 14)
            }
            Text(title.uppercased())
                .font(.caption.weight(.bold))
                .foregroundColor(.secondary)
                .tracking(0.8)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// Minimum interaction bounds live inside the button label, not outside its action.
struct NolaActionButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.colorScheme) private var colorScheme

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .frame(minWidth: 44, minHeight: 44)
            .contentShape(Rectangle())
            .background(NolaSurfaceBackground(fill: configuration.isPressed ? DesignTokens.rowFillColor : DesignTokens.surfaceColor,
                                              border: DesignTokens.hairlineBorderColor(for: colorScheme),
                                              cornerRadius: DesignTokens.radius_sm, raised: false))
            .opacity(isEnabled ? (configuration.isPressed ? 0.78 : 1) : 0.45)
    }
}

struct NolaSwitchToggleStyle: ToggleStyle {
    func makeBody(configuration: Configuration) -> some View {
        Toggle(isOn: configuration.$isOn) {
            configuration.label
        }
        .toggleStyle(.switch)
        .tint(DesignTokens.switchTintColor)
    }
}

/// The title, chevron and trailing whitespace are one accessible disclosure action.
struct NolaRowDisclosureStyle: DisclosureGroupStyle {
    var isPlain: Bool = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func makeBody(configuration: Configuration) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            let toggleButton = Button {
                withAnimation(reduceMotion ? nil : DesignTokens.disclosureAnimation) {
                    configuration.isExpanded.toggle()
                }
            } label: {
                HStack(spacing: 8) {
                    configuration.label
                    Spacer(minLength: 8)
                    Image(systemName: "chevron.down")
                        .font(.caption.weight(.semibold))
                        .rotationEffect(.degrees(configuration.isExpanded ? 180 : 0))
                        .accessibilityHidden(true)
                }
                .padding(.horizontal, DesignTokens.spacing_sm)
                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                .contentShape(Rectangle())
            }
            .accessibilityValue(configuration.isExpanded ? String(localized: "Expanded") : String(localized: "Collapsed"))
            if isPlain {
                toggleButton.buttonStyle(.plain)
            } else {
                toggleButton.buttonStyle(NolaActionButtonStyle())
            }
            if configuration.isExpanded {
                configuration.content.nolaDisclosureTransition(reduceMotion: reduceMotion)
            }
        }
    }
}

private struct NolaGlassSurfaceModifier<S: InsettableShape>: ViewModifier {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    let shape: S
    let strong: Bool
    let showShadow: Bool
    let borderColor: Color?
    let borderWidth: CGFloat
    let interactive: Bool

    @ViewBuilder
    func body(content: Content) -> some View {
        if reduceTransparency {
            content
                .background(shape.fill(DesignTokens.surfaceColor))
                .overlay {
                    shape.strokeBorder(
                        borderColor ?? DesignTokens.glassRimColor(for: colorScheme),
                        lineWidth: borderWidth
                    )
                    .allowsHitTesting(false)
                }
        } else {
            #if compiler(>=6.2)
            if #available(iOS 26.0, *) {
                content
                    .glassEffect(
                        interactive ? .regular.interactive() : .regular,
                        in: shape
                    )
                    .overlay {
                        if let borderColor {
                            shape.strokeBorder(borderColor, lineWidth: borderWidth)
                                .allowsHitTesting(false)
                        }
                    }
            } else {
                legacyGlassBody(content)
            }
            #else
            legacyGlassBody(content)
            #endif
        }
    }

    private func legacyGlassBody(_ content: Content) -> some View {
        let rimGradient = LinearGradient(
            colors: colorScheme == .dark
                ? [Color.white.opacity(0.11), Color.white.opacity(0.11)]
                : [Color.white.opacity(0.88), Color.black.opacity(0.08)],
            startPoint: .top,
            endPoint: .bottom
        )
        return content
            .background {
                ZStack {
                    shape.fill(.ultraThinMaterial)
                    shape.fill(
                        colorScheme == .dark
                            ? Color(white: 0.14).opacity(strong ? 0.44 : 0.30)
                            : Color.white.opacity(strong ? 0.56 : 0.40)
                    )
                }
            }
            .overlay {
                ZStack {
                    shape.strokeBorder(rimGradient, lineWidth: borderWidth)
                    if let borderColor {
                        shape.strokeBorder(borderColor, lineWidth: borderWidth)
                    }
                }
                .allowsHitTesting(false)
            }
            .shadow(
                color: showShadow ? DesignTokens.floatingShadowColor(for: colorScheme) : .clear,
                radius: showShadow ? (colorScheme == .dark ? 18 : 14) : 0,
                x: 0,
                y: showShadow ? (colorScheme == .dark ? 8 : 6) : 0
            )
    }
}

extension View {
    func glassSurface<S: InsettableShape>(
        in shape: S,
        strong: Bool = false,
        showShadow: Bool = true,
        borderColor: Color? = nil,
        borderWidth: CGFloat = 1,
        interactive: Bool = true
    ) -> some View {
        modifier(
            NolaGlassSurfaceModifier(
                shape: shape,
                strong: strong,
                showShadow: showShadow,
                borderColor: borderColor,
                borderWidth: borderWidth,
                interactive: interactive
            )
        )
    }

    func nolaGroupedSurface() -> some View {
        scrollContentBackground(.hidden)
            .background(DesignTokens.backgroundColor.ignoresSafeArea())
            .presentationBackground(DesignTokens.backgroundColor)
    }

    /// Replaces UIKit `.roundedBorder` UITextField chrome that renders pure black in Dark mode.
    func nolaInputFieldSurface() -> some View {
        textFieldStyle(.plain)
            .padding(.horizontal, DesignTokens.spacing_md)
            .frame(minHeight: 44)
            .background(
                NolaSurfaceBackground(
                    fill: DesignTokens.surfaceColor,
                    border: DesignTokens.borderColor,
                    cornerRadius: 10,
                    raised: false
                )
            )
    }
}
