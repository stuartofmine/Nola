// SPDX-License-Identifier: AGPL-3.0-only

import SwiftUI

struct OnboardingView: View {
    let choose: (IOSModelSetupSection) -> Void
    let skip: () -> Void

    var body: some View {
        GeometryReader { viewport in
            ScrollView {
                VStack(spacing: 28) {
                    VStack(spacing: 12) {
                        Text(verbatim: "n")
                            .font(.system(.largeTitle, design: .serif, weight: .semibold))
                            .italic()
                            .foregroundStyle(DesignTokens.backgroundColor)
                            .padding(.horizontal, 20).padding(.vertical, 10)
                            .background(DesignTokens.contentColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_card))
                            .accessibilityHidden(true)
                        Text(verbatim: "Nola")
                            .font(.system(.largeTitle, design: .serif, weight: .semibold))
                            .foregroundStyle(DesignTokens.contentColor)
                            .accessibilityAddTraits(.isHeader)
                        Text(verbatim: String(format: String(localized: "onboarding.first_chat.body"), String(localized: "navigation.connections")))
                            .font(.body).foregroundStyle(DesignTokens.secondaryContentColor)
                            .multilineTextAlignment(.center)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    VStack(spacing: 0) {
                        ForEach(IOSModelSetupSection.displayOrder, id: \.self) { section in
                            if section != IOSModelSetupSection.displayOrder.first {
                                Divider().padding(.leading, DesignTokens.spacing_lg)
                            }
                            destination(section)
                        }
                    }
                    .background(DesignTokens.surfaceColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_card))
                }
                .padding(DesignTokens.spacing_xl)
                .frame(maxWidth: DesignTokens.pageMaxWidth)
                .frame(maxWidth: .infinity, minHeight: viewport.size.height)
            }
        }
        .safeAreaInset(edge: .bottom) {
            Button(action: skip) {
                Text("onboarding.guide.action.later")
                    .font(.body.weight(.medium)).foregroundStyle(DesignTokens.contentColor)
                    .frame(maxWidth: .infinity, minHeight: 48).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .padding(.vertical, DesignTokens.spacing_sm)
            .background(DesignTokens.backgroundColor)
            .accessibilityIdentifier("onboarding.skip")
        }
        .background(DesignTokens.backgroundColor.ignoresSafeArea())
    }

    private func destination(_ section: IOSModelSetupSection) -> some View {
        let symbol: String, identifier: String, detail: LocalizedStringKey
        switch section {
        case .host:
            (symbol, identifier, detail) = ("desktopcomputer", "onboarding.computer", "onboarding.capability.host.detail")
        case .service:
            (symbol, identifier, detail) = ("cloud", "onboarding.chooseModel", "onboarding.capability.cloud.detail")
        case .local:
            (symbol, identifier, detail) = ("cpu", "onboarding.local", "onboarding.capability.local.detail")
        }
        return Button {
            NolaHaptics.selection()
            choose(section)
        } label: {
            HStack(spacing: 12) {
                Image(systemName: symbol).font(.title3)
                    .foregroundStyle(DesignTokens.contentColor)
                    .frame(width: 36, height: 36)
                    .background(DesignTokens.rowFillColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_control))
                VStack(alignment: .leading, spacing: 4) {
                    Text(verbatim: section == .host ? String(localized: "chat.setup.host") : section.title)
                        .font(.body.weight(.semibold)).foregroundStyle(DesignTokens.contentColor)
                    Text(detail).font(.subheadline).foregroundStyle(DesignTokens.secondaryContentColor)
                }
                .multilineTextAlignment(.leading)
                .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 0)
                Image(systemName: "chevron.forward").font(.footnote.weight(.semibold))
                    .foregroundStyle(DesignTokens.secondaryContentColor)
            }
            .padding(DesignTokens.spacing_lg)
            .frame(maxWidth: .infinity).contentShape(Rectangle())
        }
        .buttonStyle(NolaTactilePressStyle(preset: .card))
        .accessibilityIdentifier(identifier)
    }
}
