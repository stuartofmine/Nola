// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

struct MacConversationInspectorButtons: View {
    let selection: MacChatInspector.InspectorTab
    let isVisible: Bool
    var showsLabels: Bool = true
    let select: (MacChatInspector.InspectorTab) -> Void
    @Environment(\.colorScheme) private var colorScheme

    private var trackFill: Color {
        MacDesignColor.glassSurface
    }

    private var trackBorder: Color {
        MacDesignColor.glassRim
    }

    private var activeFill: Color {
        colorScheme == .dark ? MacDesignColor.selected : Color.white
    }

    private var activeBorder: Color {
        MacDesignColor.glassRim
    }

    @State private var hoveredGroup: MacChatInspector.InspectorArea?
    @Namespace private var activePillNamespace

    @ViewBuilder
    private func tabButton(for group: MacChatInspector.InspectorArea) -> some View {
        let active = isVisible && selection.area == group
        let hovered = !active && hoveredGroup == group
        let pillShape = Capsule(style: .continuous)
        Button {
            withAnimation(.spring(response: 0.28, dampingFraction: 0.84)) {
                select(selection.area == group ? selection : group.sections[0])
            }
        } label: {
            HStack(spacing: 5) {
                Image(systemName: group.symbol)
                    .font(.system(size: 12, weight: active ? .semibold : .medium))
                if showsLabels {
                    Text(group.title)
                        .font(.system(size: 12, weight: active ? .semibold : .medium))
                        .lineLimit(1)
                }
            }
            .foregroundStyle(
                colorScheme == .dark
                    ? (active || hovered ? Color.white : Color.white.opacity(0.62))
                    : (active || hovered ? Color.black.opacity(0.88) : Color.black.opacity(0.55))
            )
            .padding(.horizontal, showsLabels ? 11 : 0)
            .frame(minWidth: showsLabels ? nil : 30, minHeight: 30)
            .background {
                if active {
                    pillShape
                        .fill(activeFill)
                        .overlay(pillShape.strokeBorder(activeBorder, lineWidth: 0.75))
                        .matchedGeometryEffect(id: "inspector-active-pill", in: activePillNamespace)
                } else if hovered {
                    pillShape
                        .fill(MacDesignColor.hover)
                }
            }
            .contentShape(pillShape)
        }
        .buttonStyle(.plain)
        .onHover { isHovering in
            hoveredGroup = isHovering ? group : (hoveredGroup == group ? nil : hoveredGroup)
        }
        .help(group.title)
        .accessibilityLabel(group.title)
        .accessibilityAddTraits(active ? .isSelected : [])
        .accessibilityIdentifier("mac-inspector-group-\(group.id)")
    }

    var body: some View {
        let trackShape = Capsule(style: .continuous)
        HStack(spacing: 2) {
            ForEach(MacChatInspector.InspectorArea.allCases) { group in
                tabButton(for: group)
            }
        }
        .padding(4)
        .background(
            trackShape
                .fill(trackFill)
                .overlay(trackShape.strokeBorder(trackBorder, lineWidth: 1))
        )
        .padding(.horizontal, 2)
        .fixedSize(horizontal: true, vertical: true)
        .animation(.spring(response: 0.28, dampingFraction: 0.84), value: isVisible ? selection.area : nil)
    }
}
