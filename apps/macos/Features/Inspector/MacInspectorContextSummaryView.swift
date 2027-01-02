// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Presents context-window structure ring chart and prompt-cache hit rate metrics for one conversation.

import AppKit
import Observation
import SwiftUI

struct MacInspectorContextSummaryView: View {
    @Bindable var model: MacWorkspaceModel

    private var cacheHitRateColor: Color {
        guard let rate = model.cacheHitRateValue else {
            return Color.secondary.opacity(0.55)
        }
        if rate >= 0.70 {
            return MacDesignColor.success
        }
        if rate >= 0.30 {
            return MacDesignColor.warning
        }
        return Color.secondary.opacity(0.75)
    }

    private var cacheHitRateText: String {
        guard let rate = model.cacheHitRateValue else { return "--" }
        return rate.formatted(.percent.precision(.fractionLength(1)))
    }

    private var cacheTokensSubtext: String? {
        guard let read = model.cacheReadTokensSummary,
              let input = model.cacheInputTokensSummary,
              input > 0 else {
            return nil
        }
        return String(
            format: String(
                localized: "inspector.context.cache_hit_input",
                defaultValue: "Hit %@ / Input %@"
            ),
            ApplePromptUsage.tokens(Int(clamping: read), of: model.contextPromptLimit),
            ApplePromptUsage.tokens(Int(clamping: input), of: model.contextPromptLimit)
        )
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Image(systemName: "gauge.with.dots.needle.50percent")
                    .font(.system(size: MacDesignTokens.Typography.inspectorBody, weight: .semibold))
                    .foregroundStyle(.secondary)
                Text(String(localized: "inspector.context_usage", table: "ConversationInspector"))
                    .font(.system(size: MacDesignTokens.Typography.inspectorBody, weight: .semibold))
                Spacer(minLength: 4)
            }
            if model.contextUsageIsAvailable {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(model.contextUsageIsEstimated
                        ? String(localized: "Estimated next request", table: "Permissions")
                        : String(localized: "Measured request context", table: "Permissions"))
                        .foregroundStyle(.secondary)
                    Spacer(minLength: 4)
                    Text(verbatim: model.promptUsage.ratio)
                        .monospacedDigit().fixedSize()
                        .accessibilityIdentifier("mac-inspector-context-tokens")
                }
                .font(.subheadline)
                ApplePromptUsageChart(usage: model.promptUsage, breakdown: model.contextStructureBreakdown)
            } else {
                Text(String(localized: "Context not measured")).font(.subheadline).foregroundStyle(.secondary)
            }

            cacheHitRateCard

            HStack(spacing: 6) {
                if MacExecutionBackendPolicy.requiresNolaModel(model.executionBackend.id) {
                    Text(String(localized: "Window"))
                    Spacer(minLength: 8)
                    Text(
                        model.contextUsageIsAvailable
                            ? model.contextWindowTokens.formatted()
                            : "?"
                    )
                        .fontDesign(.monospaced)
                } else {
                    Text(model.executionBackend.displayName)
                        .lineLimit(1)
                    Text("·")
                    Text(String(localized: "Execution Engine"))
                    Spacer(minLength: 8)
                }
            }
            .font(.system(size: MacDesignTokens.Typography.inspectorCaption, weight: .medium))
            .foregroundStyle(.secondary)

            if model.selectedConversationID != nil,
               MacExecutionBackendPolicy.requiresNolaModel(model.executionBackend.id),
               model.executionHost == .local {
                HStack(spacing: 8) {
                    Button {
                        Task { _ = await model.compactSelectedConversation() }
                    } label: {
                        Label(String(localized: "Compact Context", table: "Chat"), systemImage: "arrow.down.right.and.arrow.up.left")
                            .font(.system(size: 11.5, weight: .medium))
                    }
                    .buttonStyle(MacActionButtonStyle())
                    .controlSize(.small)
                    .disabled(model.isSelectedConversationVisiblyRunning || model.selectedMessages.isEmpty)
                    .accessibilityIdentifier("mac-inspector-compact-context")
                    Spacer(minLength: 0)
                }
                .padding(.top, 2)
            }

            if let usage = model.promptCacheUsage, usage.unreported_requests > 0 {
                Text(String(localized: "Based on reported requests; some requests did not report cache usage.", table: "Chat"))
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(.vertical, 3)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(String(localized: "Context"))
        .accessibilityValue(model.contextUsageText)
        .accessibilityIdentifier("mac-inspector-context-summary")
    }

    private var cacheHitRateCard: some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(spacing: 7) {
                Circle()
                    .fill(cacheHitRateColor)
                    .frame(width: 7, height: 7)
                Text(String(localized: "inspector.context.cache_hit_rate", defaultValue: "Cache Hit Rate"))
                    .font(.system(size: 11.5, weight: .medium))
                    .foregroundStyle(.secondary)
                Spacer(minLength: 6)
                Text(cacheHitRateText)
                    .font(.system(size: 12, weight: .semibold, design: .monospaced))
                    .monospacedDigit()
                    .foregroundStyle(model.cacheHitRateValue == nil ? .secondary : .primary)
                    .contentTransition(.numericText())
            }
            if let subtext = cacheTokensSubtext {
                Text(subtext)
                    .font(.system(size: 10.5, weight: .regular, design: .monospaced))
                    .monospacedDigit()
                    .foregroundStyle(.tertiary)
                    .padding(.leading, 14)
            } else if model.cacheHitRateValue == nil {
                Text(String(localized: "inspector.context.cache_no_data", defaultValue: "No cache data yet"))
                    .font(.system(size: 10.5))
                    .foregroundStyle(.tertiary)
                    .padding(.leading, 14)
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 7)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.primary.opacity(0.045), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .strokeBorder(Color.primary.opacity(0.07), lineWidth: 0.5)
        }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("mac-inspector-cache-hit-rate")
    }
}
