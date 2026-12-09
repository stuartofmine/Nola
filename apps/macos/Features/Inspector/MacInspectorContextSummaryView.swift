// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Presents context-window structure ring chart and prompt-cache hit rate metrics for one conversation.

import AppKit
import Observation
import SwiftUI

struct MacInspectorContextSummaryView: View {
    @Bindable var model: MacWorkspaceModel
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private struct RingSegment: Identifiable {
        let id: String
        let label: String
        let tokens: Int
        let color: Color
        let startFraction: Double
        let endFraction: Double
    }

    private var breakdown: MacWorkspaceModel.MacInspectorContextBreakdown {
        model.contextStructureBreakdown
    }

    private var ringSegments: [RingSegment] {
        let window = Double(max(breakdown.contextWindowTokens, 1))
        let raw: [(id: String, label: String, tokens: Int, color: Color)] = [
            (
                "system",
                String(localized: "inspector.context.category.system", defaultValue: "System"),
                breakdown.systemTokens,
                Color.indigo
            ),
            (
                "tools",
                String(localized: "inspector.context.category.tools", defaultValue: "Tools"),
                breakdown.toolsTokens,
                Color.orange
            ),
            (
                "memory",
                String(localized: "inspector.context.category.memory", defaultValue: "Memory"),
                breakdown.memoryTokens,
                Color.teal
            ),
            (
                "history",
                String(localized: "inspector.context.category.history", defaultValue: "History"),
                breakdown.historyTokens,
                Color.cyan
            ),
        ]

        var cursor = 0.0
        var segments: [RingSegment] = []
        for item in raw {
            let fraction = min(max(0, Double(item.tokens) / window), max(0, 1.0 - cursor))
            let start = cursor
            let end = min(1.0, cursor + fraction)
            cursor = end
            segments.append(
                RingSegment(
                    id: item.id,
                    label: item.label,
                    tokens: item.tokens,
                    color: item.color,
                    startFraction: start,
                    endFraction: end
                )
            )
        }
        return segments
    }

    private var usagePercentText: String {
        guard model.contextUsageIsAvailable else { return "--" }
        let percent = Int((model.contextUsageFraction * 100.0).rounded())
        return "\(min(100, max(0, percent)))%"
    }

    private var compactTokenRatioText: String {
        guard model.contextUsageIsAvailable else { return "-- / --" }
        let prefix = model.contextUsageIsEstimated ? "~" : ""
        return "\(prefix)\(model.formattedCompactTokens(model.contextUsed)) / \(model.formattedCompactTokens(model.contextWindowTokens))"
    }

    private var cacheHitRateColor: Color {
        guard let rate = model.cacheHitRateValue else {
            return Color.secondary.opacity(0.55)
        }
        if rate >= 0.70 {
            return Color.green
        }
        if rate >= 0.30 {
            return Color.orange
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
            model.formattedCompactTokens(Int(clamping: read)),
            model.formattedCompactTokens(Int(clamping: input))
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
                Spacer()
                if model.contextUsageIsAvailable {
                    Text(model.contextUsageIsEstimated
                        ? String(localized: "Estimated next request", table: "Permissions")
                        : String(localized: "Measured request context", table: "Permissions"))
                        .font(.system(size: 10, weight: .medium))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
            }

            HStack(alignment: .center, spacing: 14) {
                contextRingChart
                    .frame(width: 96, height: 96)

                LazyVGrid(
                    columns: [
                        GridItem(.flexible(), spacing: 8, alignment: .leading),
                        GridItem(.flexible(), spacing: 8, alignment: .leading),
                    ],
                    alignment: .leading,
                    spacing: 8
                ) {
                    ForEach(ringSegments) { segment in
                        VStack(alignment: .leading, spacing: 2) {
                            HStack(spacing: 5) {
                                Circle()
                                    .fill(segment.color)
                                    .frame(width: 7, height: 7)
                                Text(segment.label)
                                    .font(.system(size: 10.5, weight: .medium))
                                    .foregroundStyle(.secondary)
                                    .lineLimit(1)
                            }
                            Text(model.contextUsageIsAvailable ? model.formattedCompactTokens(segment.tokens) : "--")
                                .font(.system(size: 11.5, weight: .semibold, design: .monospaced))
                                .monospacedDigit()
                                .foregroundStyle(.primary)
                                .padding(.leading, 12)
                                .contentTransition(reduceMotion ? .identity : .numericText())
                        }
                    }
                }
            }
            .padding(.vertical, 2)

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

            if model.promptCacheUsage != nil || model.contextMeasurement != nil || model.promptCacheStatusText != nil {
                DisclosureGroup {
                    VStack(alignment: .leading, spacing: 8) {
                        if let usage = model.promptCacheUsage {
                            if let read = usage.read_tokens, let input = usage.input_tokens {
                                Text("\(read.formatted()) / \(input.formatted()) tokens")
                                    .font(.system(size: MacDesignTokens.Typography.inspectorCaption))
                                    .monospacedDigit()
                                    .foregroundStyle(.tertiary)
                            }
                            if usage.unreported_requests > 0 {
                                Text(String(localized: "Based on reported requests; some requests did not report cache usage.", table: "Chat"))
                                    .font(.caption2)
                                    .foregroundStyle(.secondary)
                            }
                        }
                        if let measurement = model.contextMeasurement {
                            Text("\(String(localized: "Request", table: "Permissions")): \(measurement.requestID)")
                                .font(.caption.monospaced())
                                .foregroundStyle(.secondary)
                                .textSelection(.enabled)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        if let cacheStatus = model.promptCacheStatusText {
                            Divider().opacity(0.45)
                            HStack(spacing: 7) {
                                Image(systemName: "bolt.horizontal.circle")
                                    .foregroundStyle(MacDesignColor.brand)
                                Text(String(localized: "Prompt cache", table: "Chat"))
                                Spacer(minLength: 8)
                                Text(cacheStatus)
                                    .foregroundStyle(.secondary)
                            }
                            .font(.system(size: MacDesignTokens.Typography.inspectorCaption, weight: .medium))

                            if let measurement = model.promptCacheMeasurement {
                                Text("\(String(localized: "Request", table: "Permissions")): \(measurement.requestID)")
                                    .font(.caption.monospaced())
                                    .foregroundStyle(.secondary)
                                    .textSelection(.enabled)
                                    .fixedSize(horizontal: false, vertical: true)
                                if let attempt = measurement.attemptID {
                                    Text("\(String(localized: "Attempt", table: "Permissions")): \(attempt)")
                                        .font(.caption.monospaced())
                                        .foregroundStyle(.secondary)
                                        .textSelection(.enabled)
                                        .fixedSize(horizontal: false, vertical: true)
                                }
                            }

                            if model.promptCacheReadTokens != nil || model.promptCacheWriteTokens != nil {
                                HStack(spacing: 12) {
                                    if let readTokens = model.promptCacheReadTokens {
                                        Label(readTokens.formatted(), systemImage: "arrow.down")
                                            .accessibilityLabel(String(localized: "Cache read", table: "Chat"))
                                    }
                                    if let writeTokens = model.promptCacheWriteTokens {
                                        Label(writeTokens.formatted(), systemImage: "arrow.up")
                                            .accessibilityLabel(String(localized: "Cache write", table: "Chat"))
                                    }
                                    Spacer()
                                }
                                .font(.system(size: MacDesignTokens.Typography.inspectorCaption, weight: .medium, design: .monospaced))
                                .foregroundStyle(.tertiary)
                            }

                            if !model.promptCacheFragmentChanges.isEmpty {
                                VStack(alignment: .leading, spacing: 5) {
                                    ForEach(
                                        Array(model.promptCacheFragmentChanges.prefix(4).enumerated()),
                                        id: \.offset
                                    ) { _, change in
                                        HStack(spacing: 8) {
                                            Text(change.fragmentId)
                                                .lineLimit(1)
                                                .truncationMode(.middle)
                                            Spacer(minLength: 8)
                                            Text(promptCacheChangeLabel(change.kind))
                                                .foregroundStyle(.secondary)
                                        }
                                    }
                                    if model.promptCacheFragmentChanges.count > 4 {
                                        Text(
                                            String(
                                                format: String(localized: "%lld more changes", table: "Chat"),
                                                Int64(model.promptCacheFragmentChanges.count - 4)
                                            )
                                        )
                                        .foregroundStyle(.tertiary)
                                    }
                                }
                                .font(.system(size: MacDesignTokens.Typography.inspectorCaption, weight: .medium, design: .monospaced))
                            }
                        }
                    }
                    .padding(.top, 6)
                } label: {
                    Label(String(localized: "Diagnostics"), systemImage: "stethoscope")
                        .font(.system(size: 12.5, weight: .medium))
                }
                .disclosureGroupStyle(MacRowDisclosureStyle(toggleIdentifier: "mac-inspector-context-details"))
            }
        }
        .padding(.vertical, 3)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(String(localized: "Context"))
        .accessibilityValue(model.contextUsageText)
        .accessibilityIdentifier("mac-inspector-context-summary")
    }

    private var contextRingChart: some View {
        let strokeWidth: CGFloat = 10.5
        let nonZeroCount = ringSegments.filter { $0.endFraction > $0.startFraction }.count
        let segmentGap = nonZeroCount > 1 ? 0.008 : 0.0

        return ZStack {
            Circle()
                .stroke(
                    Color.primary.opacity(0.08),
                    style: StrokeStyle(lineWidth: strokeWidth, lineCap: .round)
                )

            if model.contextUsageIsAvailable {
                ForEach(ringSegments) { segment in
                    let span = segment.endFraction - segment.startFraction
                    if span > 0.0005 {
                        let inset = span > segmentGap * 2.2 ? segmentGap / 2.0 : 0.0
                        let from = segment.startFraction + inset
                        let to = max(from + 0.002, segment.endFraction - inset)
                        Circle()
                            .trim(from: from, to: to)
                            .stroke(
                                segment.color,
                                style: StrokeStyle(
                                    lineWidth: strokeWidth,
                                    lineCap: span >= 0.03 ? .round : .butt
                                )
                            )
                            .rotationEffect(.degrees(-90))
                    }
                }
            }

            VStack(spacing: 1) {
                Text(usagePercentText)
                    .font(.system(size: 17, weight: .bold, design: .rounded))
                    .monospacedDigit()
                    .foregroundStyle(.primary)
                    .contentTransition(reduceMotion ? .identity : .numericText())
                Text(compactTokenRatioText)
                    .font(.system(size: 9.5, weight: .medium, design: .monospaced))
                    .monospacedDigit()
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .minimumScaleFactor(0.8)
            }
            .padding(.horizontal, 12)
        }
        .padding(strokeWidth / 2)
        .animation(reduceMotion ? nil : .easeInOut(duration: 0.25), value: breakdown)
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
                    .contentTransition(reduceMotion ? .identity : .numericText())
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

    private func promptCacheChangeLabel(_ kind: String) -> String {
        switch kind {
        case "added": return String(localized: "Added", table: "Chat")
        case "removed": return String(localized: "Removed", table: "Chat")
        default: return String(localized: "Changed", table: "Chat")
        }
    }
}
