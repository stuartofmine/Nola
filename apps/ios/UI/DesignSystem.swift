// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI
import UIKit

// MARK: - Nola Design System

struct DesignTokens {
    private static func mobileColor(_ light: UInt32, _ dark: UInt32) -> Color {
        Color(uiColor: UIColor { traits in
            let rgb = traits.userInterfaceStyle == .dark ? dark : light
            return UIColor(red: CGFloat((rgb >> 16) & 255) / 255, green: CGFloat((rgb >> 8) & 255) / 255, blue: CGFloat(rgb & 255) / 255, alpha: 1)
        })
    }

    static let primaryColor = mobileColor(0x111113, 0xF5F5F7)
    static let actionColor = mobileColor(0x18181B, 0xF5F5F7)
    static let contentColor = primaryColor
    static let secondaryContentColor = mobileColor(0x45454E, 0xB8B8C2)
    static let mutedContentColor = mobileColor(0x565660, 0xA8A8B4)
    static let onActionColor = mobileColor(0xFFFFFF, 0x000000)
    static let onAccentColor = onActionColor
    static let accentSubtleColor = mobileColor(0xE8E8ED, 0x2A2A2D)
    static let activePillColor = mobileColor(0xE8E8ED, 0x2A2A2D)
    static let chatBackgroundColor = mobileColor(0xF6F6F8, 0x000000)
    static let successColor = Color("NolaSuccess")
    static let warningColor = Color("NolaWarning")
    static let dangerColor = Color("NolaDanger")
    static let infoColor = mobileColor(0x2563EB, 0x6CA8FF)

    static let backgroundColor = mobileColor(0xF6F6F8, 0x000000)
    static let chromeColor = mobileColor(0xF6F6F8, 0x000000)
    static let surfaceColor = mobileColor(0xFFFFFF, 0x1C1C1E)
    static let cardBackgroundColor = surfaceColor
    static let elevatedColor = mobileColor(0xFFFFFF, 0x26262A)
    static let rowFillColor = mobileColor(0xEFEFF2, 0x1A1A1E)
    static let choiceFillColor = mobileColor(0xEFEFF2, 0x26262A)
    static let choiceSelectedFillColor = mobileColor(0x18181B, 0xF5F5F7)
    static let choiceSelectedForegroundColor = mobileColor(0xFFFFFF, 0x000000)
    static let choiceSelectedBorderColor = Color(uiColor: UIColor { $0.userInterfaceStyle == .dark ? UIColor.white.withAlphaComponent(0.24) : .clear })
    static let userBubbleColor = mobileColor(0xE8E8ED, 0x2C2C2E)
    static let userBubbleForegroundColor = mobileColor(0x18181B, 0xF5F5F7)
    static let userBubbleBorderColor = mobileColor(0xE5E5EA, 0x3E3E44)
    static let userBubbleMentionColor = mobileColor(0x1D4ED8, 0x94C4FF)
    static let secondaryBackgroundColor = rowFillColor
    static let mutedFillColor = secondaryBackgroundColor
    static let switchTintColor = successColor
    static let borderColor = mobileColor(0xE5E5EA, 0x323238)
    static let strongBorderColor = Color("NolaControlOutline")
    static let separatorColor = mobileColor(0xE5E5EA, 0x323238)

    static func hairlineBorderColor(for colorScheme: ColorScheme) -> Color { colorScheme == .dark ? Color(red: 148/255, green: 179/255, blue: 255/255).opacity(0.14) : Color.black.opacity(0.075) }
    static func glassRimColor(for colorScheme: ColorScheme) -> Color { colorScheme == .dark ? Color(red: 148/255, green: 179/255, blue: 255/255).opacity(0.24) : Color.black.opacity(0.09) }
    static func glassTintColor(for colorScheme: ColorScheme, strong: Bool = false) -> Color {
        colorScheme == .dark
            ? Color(red: 16 / 255, green: 22 / 255, blue: 36 / 255).opacity(strong ? 0.80 : 0.64)
            : Color.white.opacity(strong ? 0.78 : 0.64)
    }
    static func dashedBorderColor(for colorScheme: ColorScheme) -> Color { colorScheme == .dark ? Color.white.opacity(0.17) : Color.black.opacity(0.16) }
    static func floatingShadowColor(for colorScheme: ColorScheme) -> Color { Color.black.opacity(colorScheme == .dark ? 0.52 : 0.08) }
    static func focusBorderColor(for colorScheme: ColorScheme) -> Color { colorScheme == .dark ? Color.white.opacity(0.26) : Color.black.opacity(0.22) }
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

    static let radius_xs: CGFloat = 6
    static let radius_sm: CGFloat = 8
    static let radius_control: CGFloat = 10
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

    static var disclosureAnimation: Animation { .timingCurve(0.20, 0.74, 0.24, 1.00, duration: motionBase) }
    static var streamRevealAnimation: Animation { .timingCurve(0.16, 0.76, 0.22, 1.00, duration: streamRevealDuration) }
    static var responsiveAnimation: Animation { .snappy(duration: motionBase, extraBounce: 0) }
    static var revealAnimation: Animation { .smooth(duration: motionSlow) }
}

extension Text {
    /// Keep setup instructions legible on both grouped and plain input surfaces.
    static func nolaFieldPrompt(_ text: String) -> Text {
        Text(verbatim: text).foregroundStyle(DesignTokens.mutedContentColor)
    }
}

extension View {
    func nolaDisclosureTransition() -> some View { transition(.opacity) }

    /// A minimum hit target, never a fixed label size. The row can grow with
    /// Dynamic Type while non-interactive text keeps its natural line box.
    func nolaTouchTarget() -> some View {
        frame(minWidth: DesignTokens.rowHeightCompact, minHeight: DesignTokens.rowHeightCompact)
            .contentShape(Rectangle())
    }
}

struct NolaDisclosure<Label: View, Content: View>: View {
    @Binding private var isExpanded: Bool
    private let label: Label
    private let content: Content

    init(isExpanded: Binding<Bool>, @ViewBuilder content: () -> Content, @ViewBuilder label: () -> Label) {
        _isExpanded = isExpanded
        self.label = label()
        self.content = content()
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button {
                withAnimation(DesignTokens.disclosureAnimation) { isExpanded.toggle() }
            } label: {
                HStack(spacing: DesignTokens.spacing_sm) {
                    label.foregroundStyle(DesignTokens.contentColor)
                    Spacer(minLength: DesignTokens.spacing_sm)
                    Image(systemName: "chevron.down")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.secondary)
                        .rotationEffect(.degrees(isExpanded ? 180 : 0))
                }
                .nolaTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityValue(isExpanded ? Text("Expanded") : Text("Collapsed"))

            if isExpanded { content.nolaDisclosureTransition() }
        }
    }
}

/// Equal-width segments for a page, or a content-sized group in a toolbar.
/// The selection follows the label's measured frame, including wrapped titles.
struct NolaSlidingTabs<Item: Hashable>: View {
    let items: [Item]
    let selected: Item
    var compact = false
    var labelFont: Font = .subheadline
    let title: (Item) -> String
    let identifier: (Item) -> String
    let select: (Item) -> Void
    @Namespace private var highlight
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let inset = DesignTokens.spacing_xs
        HStack(spacing: 0) {
            ForEach(items, id: \.self) { item in
                let active = item == selected
                Button {
                    guard !active else { return }
                    select(item)
                } label: {
                    Text(verbatim: title(item))
                        .font(labelFont.weight(.semibold))
                        .allowsTightening(true)
                        .foregroundStyle(active ? DesignTokens.contentColor : DesignTokens.secondaryContentColor)
                        .multilineTextAlignment(.center)
                        .lineLimit(compact ? 1 : nil)
                        .minimumScaleFactor(compact ? 0.85 : 1)
                        .padding(.horizontal, compact ? DesignTokens.spacing_md : DesignTokens.spacing_xs)
                        .padding(.vertical, compact ? DesignTokens.spacing_xs : DesignTokens.spacing_sm)
                        // A navigation bar probes the minimum width before the
                        // ideal width. Preserve both characters in short labels.
                        .fixedSize(horizontal: compact, vertical: true)
                        .frame(minWidth: DesignTokens.rowHeightCompact, maxWidth: compact ? nil : .infinity,
                               minHeight: DesignTokens.rowHeightCompact - (compact ? inset * 2 : 0),
                               maxHeight: compact ? nil : .infinity)
                        .background {
                            if active {
                                Capsule()
                                    .fill(colorScheme == .dark ? DesignTokens.elevatedColor : DesignTokens.surfaceColor)
                                    .overlay { Capsule().strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.5) }
                                    .matchedGeometryEffect(id: "selection", in: highlight)
                            }
                        }
                        .padding(.vertical, inset)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier(identifier(item))
                .accessibilityAddTraits(active ? .isSelected : [])
            }
        }
        .fixedSize(horizontal: compact, vertical: true)
        .padding(.horizontal, inset)
        .background(DesignTokens.rowFillColor, in: Capsule())
        .animation(DesignTokens.revealAnimation, value: selected)
    }
}

@MainActor
enum NolaHaptics {
    private static let selectionGenerator = UISelectionFeedbackGenerator()
    private static let actionGenerator = UIImpactFeedbackGenerator(style: .light)
    private static let notificationGenerator = UINotificationFeedbackGenerator()

    static func selection() { selectionGenerator.selectionChanged(); selectionGenerator.prepare() }
    static func send() { actionGenerator.impactOccurred(intensity: 0.48); actionGenerator.prepare() }
    static func primaryAction() { actionGenerator.impactOccurred(intensity: 0.72); actionGenerator.prepare() }
    static func success() { notificationGenerator.notificationOccurred(.success); notificationGenerator.prepare() }
    static func warning() { notificationGenerator.notificationOccurred(.warning); notificationGenerator.prepare() }
}

private func styledNolaButton(
    _ configuration: ButtonStyleConfiguration,
    colorScheme: ColorScheme,
    isEnabled: Bool,
    isPrimary: Bool,
    cornerRadius: CGFloat,
    horizontalPadding: CGFloat = 0
) -> some View {
    let shape = RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
    let palette = AppleButtonTokens.palette(for: colorScheme)
    let variant = configuration.role == .destructive ? palette.destructive : (isPrimary ? palette.primary : palette.secondary)
    let fill = !isEnabled ? variant.disabledFill : (configuration.isPressed ? variant.pressedFill : variant.fill)
    return configuration.label
        .foregroundStyle(isEnabled ? variant.foreground : variant.disabledForeground)
        .padding(.horizontal, horizontalPadding)
        .frame(minWidth: 44, minHeight: 44)
        .background(fill, in: shape)
        .overlay(shape.strokeBorder(isEnabled ? variant.border : variant.disabledBorder, lineWidth: 1))
        .contentShape(shape)
        .scaleEffect(configuration.isPressed ? 0.98 : 1)
        .animation(.easeOut(duration: DesignTokens.motionFast), value: configuration.isPressed)
}

struct NolaPrimaryButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.colorScheme) private var colorScheme
    var cornerRadius: CGFloat = DesignTokens.radius_md
    var horizontalPadding: CGFloat = 0

    func makeBody(configuration: Configuration) -> some View {
        styledNolaButton(configuration, colorScheme: colorScheme, isEnabled: isEnabled, isPrimary: true, cornerRadius: cornerRadius, horizontalPadding: horizontalPadding)
    }
}

struct NolaSecondaryButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.colorScheme) private var colorScheme
    var cornerRadius: CGFloat = DesignTokens.radius_md
    var horizontalPadding: CGFloat = 14

    func makeBody(configuration: Configuration) -> some View {
        styledNolaButton(configuration, colorScheme: colorScheme, isEnabled: isEnabled, isPrimary: false, cornerRadius: cornerRadius, horizontalPadding: horizontalPadding)
    }
}

struct NolaKeyboardDismissButton: View {
    let action: () -> Void

    var body: some View {
        Button(action: action) { Image(systemName: "keyboard.chevron.compact.down") }
            .buttonStyle(NolaSecondaryButtonStyle(horizontalPadding: 10))
            .accessibilityLabel(L10n.done)
    }
}

/// Keep keyboard actions in the form's safe area. The iOS 26 keyboard toolbar
/// can measure its accessory bar before the new field has a valid width.
extension View {
    func nolaKeyboardDismiss(visible: Bool, id: String, action: @escaping () -> Void) -> some View {
        safeAreaInset(edge: .bottom, alignment: .trailing, spacing: 0) {
            if visible {
                NolaKeyboardDismissButton(action: action)
                    .accessibilityIdentifier(id)
                    .padding(.trailing, 16).padding(.vertical, 4)
            }
        }
    }
}

struct NolaPressableButtonStyle: ButtonStyle {
    @Environment(\.colorScheme) private var colorScheme

    func makeBody(configuration: Configuration) -> some View {
        let ghost = AppleButtonTokens.palette(for: colorScheme).ghost
        configuration.label
            .frame(minWidth: 44, minHeight: 44)
            .contentShape(Rectangle())
            .background(configuration.isPressed ? ghost.pressedFill : ghost.fill, in: RoundedRectangle(cornerRadius: DesignTokens.radius_sm, style: .continuous))
            .animation(.easeOut(duration: DesignTokens.motionFast), value: configuration.isPressed)
    }
}

struct NolaTactilePressStyle: ButtonStyle {
    enum Preset {
        case control, card
        var pressedScale: CGFloat { self == .control ? 0.94 : 0.98 }
        var pressedOpacity: Double { self == .control ? 0.86 : 0.92 }
    }

    let preset: Preset
    init(preset: Preset = .control) { self.preset = preset }

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .scaleEffect(configuration.isPressed ? preset.pressedScale : 1)
            .opacity(configuration.isPressed ? preset.pressedOpacity : 1)
            .animation(.spring(response: 0.22, dampingFraction: 0.72), value: configuration.isPressed)
    }
}

extension ButtonStyle where Self == NolaTactilePressStyle {
    static var nolaTactileControl: NolaTactilePressStyle { NolaTactilePressStyle(preset: .control) }
    static var nolaTactileCard: NolaTactilePressStyle { NolaTactilePressStyle(preset: .card) }
}

struct NolaPageBackground: View {
    var body: some View { DesignTokens.backgroundColor.ignoresSafeArea().accessibilityHidden(true) }
}

struct NolaPage<Content: View>: View {
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    let content: Content
    init(@ViewBuilder content: () -> Content) { self.content = content() }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: DesignTokens.spacing_xl) { content }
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

    init<Trailing: View>(icon: String? = nil, title: String, subtitle: String? = nil, tint: Color = DesignTokens.primaryColor, @ViewBuilder trailing: () -> Trailing) {
        self.icon = icon; self.title = title; self.subtitle = subtitle; self.tint = tint; self.trailing = AnyView(trailing())
    }

    init(icon: String? = nil, title: String, subtitle: String? = nil, tint: Color = DesignTokens.primaryColor) {
        self.icon = icon; self.title = title; self.subtitle = subtitle; self.tint = tint; self.trailing = nil
    }

    var body: some View {
        if dynamicTypeSize.isAccessibilitySize {
            VStack(alignment: .leading, spacing: DesignTokens.spacing_md) { heading; if let trailing { trailing } }
        } else if let trailing {
            ViewThatFits(in: .horizontal) {
                HStack(alignment: .center, spacing: DesignTokens.spacing_md) { heading; Spacer(minLength: 0); trailing.fixedSize() }
                VStack(alignment: .leading, spacing: DesignTokens.spacing_md) { heading; trailing }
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
                    Image(systemName: icon)
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(DesignTokens.contentColor)
                }
                .frame(width: 38, height: 38)
                .hubGlass(in: RoundedRectangle(cornerRadius: 12, style: .continuous), showShadow: false)
            }
            VStack(alignment: .leading, spacing: 3) {
                Text(title)
                    .font(.system(.title2, design: .default, weight: .semibold))
                    .foregroundStyle(DesignTokens.contentColor)
                    .fixedSize(horizontal: false, vertical: true)
                if let subtitle, !subtitle.isEmpty {
                    Text(subtitle)
                        .font(.subheadline)
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            if !dynamicTypeSize.isAccessibilitySize { Spacer(minLength: DesignTokens.spacing_sm) }
        }
    }
}

struct NolaCard<Content: View>: View {
    let content: Content
    init(@ViewBuilder content: () -> Content) { self.content = content() }

    var body: some View {
        VStack(alignment: .leading, spacing: DesignTokens.spacing_md) { content }
            .padding(DesignTokens.spacing_lg)
            .frame(maxWidth: .infinity, alignment: .leading)
            .hubGlass(in: RoundedRectangle(cornerRadius: 18, style: .continuous), showShadow: true)
    }
}

struct NolaPressableStyle: ButtonStyle {
    @Environment(\.colorScheme) private var colorScheme

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .frame(minWidth: 44, minHeight: 44)
            .contentShape(Rectangle())
            .background(
                configuration.isPressed ? (colorScheme == .dark ? Color.white.opacity(0.09) : DesignTokens.rowFillColor) : Color.clear,
                in: RoundedRectangle(cornerRadius: DesignTokens.radius_sm, style: .continuous)
            )
            .animation(DesignTokens.responsiveAnimation, value: configuration.isPressed)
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
        self.text = text; self.icon = icon; self.tint = tint
    }

    var body: some View {
        HStack(spacing: 5) {
            if let icon { Image(systemName: icon).font(.caption2.weight(.bold)) }
            Text(text).font(.caption.weight(.semibold)).lineLimit(1)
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
            .background(Circle().fill(tint.opacity(DesignTokens.overlayMediumOpacity)))
    }
}

/// A choice has the same reading order on the first chat and in Connections.
/// The surrounding Button or disclosure owns the interaction and its full hit area.
struct NolaSetupLabel<Accessory: View>: View {
    @Environment(\.dynamicTypeSize) private var typeSize
    @ScaledMetric(relativeTo: .body) private var iconSize = DesignTokens.iconBadgeSizeLarge
    let icon: String
    let title: String
    let detail: String?
    @ViewBuilder var accessory: () -> Accessory

    var body: some View {
        HStack(spacing: DesignTokens.spacing_md) {
            if !typeSize.isAccessibilitySize {
                Image(systemName: icon)
                    .font(.body.weight(.medium))
                    .frame(width: iconSize, height: iconSize)
                    .background(DesignTokens.choiceFillColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_md))
                    .accessibilityHidden(true)
            }
            VStack(alignment: .leading, spacing: DesignTokens.spacing_xs) {
                Text(verbatim: title).font(.body.weight(.semibold))
                if let detail, !detail.isEmpty {
                    Text(verbatim: detail)
                        .font(.subheadline)
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                }
            }
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
            accessory()
                .font(.footnote.weight(.semibold))
                .foregroundStyle(DesignTokens.secondaryContentColor)
        }
        .foregroundStyle(DesignTokens.contentColor)
        .multilineTextAlignment(.leading)
        .frame(maxWidth: .infinity, minHeight: DesignTokens.rowHeightCompact, alignment: .leading)
        .contentShape(Rectangle())
    }
}

/// A whole, empty page can have one primary action and an optional way back.
/// Embedded lists use NolaInlineEmptyState instead.
struct NolaEmptyPage<Actions: View>: View {
    let icon: String
    let title: LocalizedStringKey
    var message: LocalizedStringKey?
    @ViewBuilder var actions: () -> Actions

    var body: some View {
        VStack(spacing: DesignTokens.spacing_lg) {
            Image(systemName: icon)
                .font(.title.weight(.medium))
                .foregroundStyle(DesignTokens.secondaryContentColor)
                .accessibilityHidden(true)
            VStack(spacing: DesignTokens.spacing_sm) {
                Text(title).font(.title3.weight(.semibold))
                    .foregroundStyle(DesignTokens.contentColor)
                    .accessibilityAddTraits(.isHeader)
                if let message {
                    Text(message).font(.subheadline)
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                }
            }
            .fixedSize(horizontal: false, vertical: true)
            VStack(spacing: DesignTokens.spacing_xs) { actions() }
                .font(.subheadline.weight(.semibold))
                .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: DesignTokens.radius_pill, horizontalPadding: DesignTokens.spacing_xl))
        }
        .multilineTextAlignment(.center)
        .padding(.horizontal, DesignTokens.spacing_xl)
        .padding(.vertical, DesignTokens.spacing_xl * 2)
        .frame(maxWidth: .infinity)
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

    init(icon: String, title: String, message: String? = nil, tint: Color = DesignTokens.primaryColor, actionTitle: String? = nil, action: (() -> Void)? = nil) {
        self.icon = icon; self.title = title; self.message = message; self.tint = tint; self.actionTitle = actionTitle; self.action = action
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: DesignTokens.radius_lg, style: .continuous)
        let layout = dynamicTypeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: DesignTokens.spacing_md))
            : AnyLayout(HStackLayout(alignment: .top, spacing: DesignTokens.spacing_md))
        return layout {
            NolaIconBadge(icon: icon, tint: tint, size: DesignTokens.iconBadgeSizeLarge)
            VStack(alignment: .leading, spacing: 5) {
                Text(title).font(.subheadline.weight(.semibold)).foregroundColor(.primary).fixedSize(horizontal: false, vertical: true)
                if let message, !message.isEmpty {
                    Text(message).font(.subheadline).foregroundColor(.secondary).multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
                }
                if let actionTitle, let action {
                    Button(action: action) {
                        Text(actionTitle).font(.subheadline.weight(.semibold)).frame(minHeight: DesignTokens.rowHeightCompact).contentShape(Rectangle())
                    }
                    .buttonStyle(NolaSecondaryButtonStyle(cornerRadius: DesignTokens.radius_sm))
                    .padding(.top, 2)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(DesignTokens.spacing_md)
        .frame(maxWidth: .infinity, minHeight: DesignTokens.rowHeightStandard, alignment: .leading)
        .background(shape.fill(DesignTokens.rowFillColor))
        .overlay(shape.stroke(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 1))
    }
}

struct NolaSectionTitle: View {
    let icon: String?
    let title: String
    init(icon: String? = nil, title: String) { self.icon = icon; self.title = title }

    var body: some View {
        HStack(spacing: 8) {
            if let icon, !icon.isEmpty {
                Image(systemName: icon).font(.caption.weight(.bold)).foregroundColor(DesignTokens.primaryColor).frame(width: 14)
            }
            Text(title.uppercased()).font(.caption.weight(.bold)).foregroundColor(.secondary).tracking(0.8)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

struct NolaActionButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.colorScheme) private var colorScheme

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .frame(minWidth: 44, minHeight: 44)
            .contentShape(Rectangle())
            .background(NolaSurfaceBackground(
                fill: configuration.isPressed ? (colorScheme == .dark ? Color.white.opacity(0.09) : DesignTokens.rowFillColor) : DesignTokens.surfaceColor,
                border: DesignTokens.hairlineBorderColor(for: colorScheme),
                cornerRadius: DesignTokens.radius_sm,
                raised: false
            ))
            .opacity(isEnabled ? (configuration.isPressed ? 0.78 : 1) : 0.45)
    }
}

struct NolaFullRowToggleStyle: ToggleStyle {
    func makeBody(configuration: Configuration) -> some View {
        Button { configuration.isOn.toggle() } label: {
            HStack {
                configuration.label.foregroundStyle(.primary); Spacer()
                Toggle("", isOn: .constant(configuration.isOn)).labelsHidden().toggleStyle(.switch)
                    .tint(DesignTokens.switchTintColor).allowsHitTesting(false).accessibilityHidden(true)
            }.frame(minHeight: 44).contentShape(Rectangle())
        }.buttonStyle(.plain)
        .accessibilityRepresentation { Toggle(isOn: configuration.$isOn) { configuration.label }.toggleStyle(.switch) }
    }
}

struct NolaSwitchToggleStyle: ToggleStyle {
    func makeBody(configuration: Configuration) -> some View {
        Toggle(isOn: configuration.$isOn) { configuration.label }
            .toggleStyle(.switch)
            .tint(DesignTokens.switchTintColor)
    }
}

/// The field's entire surface is the menu label, including the space after the value.
/// Adding a frame to a menu-style Picker leaves that space outside its hit target.
struct NolaMenuField<Value: Hashable>: View {
    struct Choice: Identifiable {
        let id: Value
        let title: String
    }

    let title: String
    @Binding var selection: Value
    let choices: [Choice]
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.isEnabled) private var isEnabled

    var body: some View {
        let current = choices.first { $0.id == selection }?.title ?? String(describing: selection)
        let shape = RoundedRectangle(cornerRadius: 10, style: .continuous)
        Menu {
            Picker(title, selection: $selection) {
                ForEach(choices) { choice in
                    Text(verbatim: choice.title).tag(choice.id)
                }
            }
            .pickerStyle(.inline)
        } label: {
            HStack(spacing: 8) {
                Text(verbatim: current)
                    .multilineTextAlignment(.leading)
                    .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 4)
                Image(systemName: "chevron.up.chevron.down")
                    .font(.caption.weight(.semibold))
                    .accessibilityHidden(true)
            }
            .foregroundStyle(DesignTokens.contentColor)
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .frame(maxWidth: .infinity, minHeight: 48, alignment: .leading)
            .background(DesignTokens.choiceFillColor, in: shape)
            .overlay(shape.strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.5))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .opacity(isEnabled ? 1 : 0.55)
        .accessibilityLabel(Text(verbatim: title))
        .accessibilityValue(Text(verbatim: current))
    }
}

struct NolaRowDisclosureStyle: DisclosureGroupStyle {
    var isReasoning = false
    var isPlain: Bool = false
    var toggleIdentifier: String? = nil
    var showsToggle = true
    var showsChevron = true
    var horizontalInset: CGFloat = DesignTokens.spacing_sm

    @ViewBuilder
    private func identified<Content: View>(_ button: Content) -> some View {
        if let toggleIdentifier {
            button.accessibilityIdentifier(toggleIdentifier)
        } else {
            button
        }
    }

    func makeBody(configuration: Configuration) -> some View {
        VStack(alignment: .leading, spacing: isReasoning ? 0 : 4) {
            let toggleButton = Button {
                if isReasoning { configuration.isExpanded.toggle() }
                else { withAnimation(DesignTokens.disclosureAnimation) { configuration.isExpanded.toggle() } }
            } label: {
                HStack(spacing: 8) {
                    configuration.label.foregroundStyle(DesignTokens.contentColor)
                    if showsChevron {
                        Spacer(minLength: 8)
                        Image(systemName: "chevron.down")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(DesignTokens.secondaryContentColor)
                            .rotationEffect(.degrees(configuration.isExpanded ? 180 : 0))
                            .animation(isReasoning ? ReasoningMotion.reveal : DesignTokens.disclosureAnimation, value: configuration.isExpanded)
                            .accessibilityHidden(true)
                    }
                }
                .padding(.horizontal, horizontalInset)
                .frame(maxWidth: .infinity, alignment: .leading)
                .nolaTouchTarget()
            }
            .accessibilityValue(configuration.isExpanded ? String(localized: "Expanded") : String(localized: "Collapsed"))

            if showsToggle {
                if isPlain || isReasoning { identified(toggleButton).buttonStyle(.plain) }
                else { identified(toggleButton).buttonStyle(NolaActionButtonStyle()) }
            }

            if isReasoning {
                ReasoningReveal(expanded: !showsToggle || configuration.isExpanded) { configuration.content.padding(.top, 4) }
            } else if !showsToggle || configuration.isExpanded {
                configuration.content.nolaDisclosureTransition()
            }
        }
    }
}

extension View {
    func glassSurface<S: InsettableShape>(
        in shape: S, strong: Bool = false, showShadow: Bool = true,
        borderColor: Color? = nil, borderWidth: CGFloat = 1, interactive: Bool = true
    ) -> some View {
        modifier(AppleGlassSurface(shape: shape, strong: strong, showShadow: showShadow, borderColor: borderColor, borderWidth: borderWidth, interactive: interactive, opaqueFill: DesignTokens.surfaceColor))
    }

    func nolaGroupedSurface() -> some View {
        scrollContentBackground(.hidden)
            .background(DesignTokens.backgroundColor.ignoresSafeArea())
            .presentationBackground(DesignTokens.backgroundColor)
    }

    func nolaInputFieldSurface() -> some View {
        textFieldStyle(.plain)
            .padding(.horizontal, DesignTokens.spacing_md)
            .frame(minHeight: 44)
            .background(NolaSurfaceBackground(fill: DesignTokens.surfaceColor, border: DesignTokens.borderColor, cornerRadius: 10, raised: false))
    }
}
