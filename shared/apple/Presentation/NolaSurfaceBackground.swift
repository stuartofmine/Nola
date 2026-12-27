// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

/// Opaque semantic surfaces. Ordinary content has no bevel or elevation;
/// floating surfaces can explicitly opt into one restrained shadow.
struct NolaSurfaceBackground: View {
    var fill: Color
    var border: Color
    var cornerRadius: CGFloat
    var raised = false
    @Environment(\.colorSchemeContrast) private var contrast

    private var shape: RoundedRectangle {
        RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
    }

    private var surface: some View {
        shape.fill(fill)
            .overlay {
                shape.strokeBorder(contrast == .increased ? Color.primary.opacity(0.5) : border,
                                   lineWidth: contrast == .increased ? 1.25 : 0.75)
            }
    }

    var body: some View {
        Group {
            if raised {
                surface.shadow(color: .black.opacity(0.06), radius: 8, x: 0, y: 2)
            } else {
                surface
            }
        }.accessibilityHidden(true)
    }
}

/// One backdrop per floating control. Keep text, icons and the editor outside
/// the material so neither shadow nor vibrancy affects the foreground.
struct AppleGlassSurface<S: InsettableShape>: ViewModifier {
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    let shape: S
    let strong: Bool
    let showShadow: Bool
    let borderColor: Color?
    let borderWidth: CGFloat
    let interactive: Bool
    let opaqueFill: Color

    @ViewBuilder
    private var backdrop: some View {
        if reduceTransparency {
            shape.fill(opaqueFill)
        } else {
            #if compiler(>=6.2)
            if #available(iOS 26.0, macOS 26.0, *) {
                Color.clear.glassEffect(interactive ? .regular.interactive() : .regular, in: shape)
            } else {
                material
            }
            #else
            material
            #endif
        }
    }

    private var material: some View {
        shape.fill(strong ? Material.regular : Material.thin)
            .shadow(color: .black.opacity(showShadow ? (scheme == .dark ? 0.18 : 0.07) : 0),
                    radius: 9, y: 3)
    }

    func body(content: Content) -> some View {
        let highContrast = contrast == .increased
        let rim = Color.primary.opacity(highContrast ? 0.45 : (scheme == .dark ? 0.14 : 0.10))
        content
            .background { backdrop.allowsHitTesting(false) }
            .overlay {
                shape.strokeBorder(borderColor ?? rim,
                    lineWidth: highContrast ? max(1.25, borderWidth) : (borderColor == nil ? 0.5 : borderWidth))
                    .allowsHitTesting(false)
            }
    }
}
