import type { V2ContextBreakdown, V2Message, V2TokenUsage } from './v2Chat';

export type ContextSegmentKey = 'system' | 'tools' | 'memory' | 'history' | 'remaining';

export interface ContextDonutSegment {
    key: ContextSegmentKey;
    tokens: number;
    percent: number;
    dashLength: number;
    dashOffset: number;
    color: string;
}

export interface ContextDonutModel {
    breakdown: V2ContextBreakdown;
    usedTokens: number;
    windowTokens: number;
    usedPercent: number;
    circumference: number;
    segments: ContextDonutSegment[];
}

export type CacheHitTier = 'high' | 'medium' | 'low' | 'none';

export const CONTEXT_SEGMENT_COLORS: Record<ContextSegmentKey, string> = {
    system: 'var(--ctx-system, #6366F1)',
    tools: 'var(--ctx-tools, #0EA5E9)',
    memory: 'var(--ctx-memory, #A855F7)',
    history: 'var(--ctx-history, #10B981)',
    remaining: 'var(--ctx-remaining, var(--border))',
};

function clampNonNegativeInt(value: number): number {
    if (!Number.isFinite(value) || value <= 0) return 0;
    return Math.round(value);
}

function inferContextWindow(inputTokens: number, defaultWindow: number): number {
    const base = Math.max(4096, Math.round(defaultWindow));
    if (inputTokens <= base) return base;
    if (inputTokens <= 256_000) return 256_000;
    if (inputTokens <= 512_000) return 512_000;
    if (inputTokens <= 1_000_000) return 1_000_000;
    return Math.ceil(inputTokens / 100_000) * 100_000;
}

function estimateMessageTokens(messages: readonly V2Message[]): {
    historyTokens: number;
    toolTokens: number;
    hasTools: boolean;
} {
    let historyChars = 0;
    let toolChars = 0;
    let toolCount = 0;
    for (const msg of messages) {
        if (msg.content) historyChars += msg.content.length;
        if (msg.reasoning) historyChars += msg.reasoning.length;
        if (msg.toolCalls?.length) {
            toolCount += msg.toolCalls.length;
            for (const tc of msg.toolCalls) {
                toolChars += tc.name.length + 24;
                if (tc.summary) toolChars += Math.min(tc.summary.length, 2000);
                if (tc.arguments !== undefined) {
                    try {
                        const serialized =
                            typeof tc.arguments === 'string'
                                ? tc.arguments
                                : JSON.stringify(tc.arguments);
                        toolChars += Math.min(serialized.length, 2000);
                    } catch {
                        toolChars += 64;
                    }
                }
            }
        }
    }
    const historyTokens = Math.ceil(historyChars / 3.5);
    const toolTokens = Math.ceil(toolChars / 3.5) + (toolCount > 0 ? 1800 : 0);
    return { historyTokens, toolTokens, hasTools: toolCount > 0 };
}

export function resolveContextBreakdown(
    backendBreakdown: V2ContextBreakdown | null | undefined,
    usage: V2TokenUsage,
    messages: readonly V2Message[],
    defaultContextWindow = 128_000,
): V2ContextBreakdown {
    if (backendBreakdown && backendBreakdown.context_window_tokens > 0) {
        const windowTokens = clampNonNegativeInt(backendBreakdown.context_window_tokens);
        const system = clampNonNegativeInt(backendBreakdown.system_tokens);
        const tools = clampNonNegativeInt(backendBreakdown.tools_tokens);
        const memory = clampNonNegativeInt(backendBreakdown.memory_tokens);
        const history = clampNonNegativeInt(backendBreakdown.history_tokens);
        const outputReserved = clampNonNegativeInt(backendBreakdown.output_reserved_tokens);
        const used = system + tools + memory + history + outputReserved;
        const remaining =
            backendBreakdown.remaining_tokens >= 0
                ? clampNonNegativeInt(backendBreakdown.remaining_tokens)
                : Math.max(0, windowTokens - used);
        return {
            system_tokens: system,
            tools_tokens: tools,
            memory_tokens: memory,
            history_tokens: history,
            output_reserved_tokens: outputReserved,
            remaining_tokens: remaining,
            context_window_tokens: windowTokens,
            estimated: Boolean(backendBreakdown.estimated),
        };
    }

    const inputTokens = clampNonNegativeInt(usage.input_tokens);
    const est = estimateMessageTokens(messages);
    const rawEstimatedTotal =
        messages.length > 0
            ? 1200 + (est.hasTools ? est.toolTokens : 800) + 400 + est.historyTokens
            : 0;
    const totalUsed = inputTokens > 0 ? inputTokens : rawEstimatedTotal;
    const contextWindow = inferContextWindow(totalUsed, defaultContextWindow);

    if (totalUsed === 0) {
        return {
            system_tokens: 0,
            tools_tokens: 0,
            memory_tokens: 0,
            history_tokens: 0,
            output_reserved_tokens: 0,
            remaining_tokens: contextWindow,
            context_window_tokens: contextWindow,
            estimated: true,
        };
    }

    const baseSystem = Math.min(Math.round(totalUsed * 0.25), 1400);
    const baseTools = Math.min(
        Math.round(totalUsed * 0.35),
        est.hasTools ? Math.max(1800, est.toolTokens) : 900,
    );
    const baseMemory = Math.min(Math.round(totalUsed * 0.12), 600);
    const history = Math.max(0, totalUsed - baseSystem - baseTools - baseMemory);
    const outputReserved = Math.min(8192, Math.round(contextWindow * 0.05));
    const remaining = Math.max(0, contextWindow - totalUsed);

    return {
        system_tokens: baseSystem,
        tools_tokens: baseTools,
        memory_tokens: baseMemory,
        history_tokens: history,
        output_reserved_tokens: outputReserved,
        remaining_tokens: remaining,
        context_window_tokens: contextWindow,
        estimated: true,
    };
}

export function buildDonutModel(
    breakdown: V2ContextBreakdown,
    radius = 40,
): ContextDonutModel {
    const windowTokens = Math.max(1, clampNonNegativeInt(breakdown.context_window_tokens));
    const system = clampNonNegativeInt(breakdown.system_tokens);
    const tools = clampNonNegativeInt(breakdown.tools_tokens);
    const memory = clampNonNegativeInt(breakdown.memory_tokens);
    const history = clampNonNegativeInt(breakdown.history_tokens);
    const usedTokens = system + tools + memory + history;
    const remaining = Math.max(0, windowTokens - usedTokens);
    const denominator = Math.max(windowTokens, usedTokens);
    const usedPercent = Math.min(100, Math.max(0, (usedTokens / windowTokens) * 100));
    const circumference = 2 * Math.PI * radius;

    const rawParts: Array<{ key: ContextSegmentKey; tokens: number }> = [
        { key: 'system', tokens: system },
        { key: 'tools', tokens: tools },
        { key: 'memory', tokens: memory },
        { key: 'history', tokens: history },
        { key: 'remaining', tokens: remaining },
    ];

    const segments: ContextDonutSegment[] = [];
    let accumulatedLength = 0;
    for (const part of rawParts) {
        if (part.tokens <= 0) continue;
        const ratio = part.tokens / denominator;
        const dashLength = ratio * circumference;
        segments.push({
            key: part.key,
            tokens: part.tokens,
            percent: ratio * 100,
            dashLength,
            dashOffset: accumulatedLength === 0 ? 0 : -accumulatedLength,
            color: CONTEXT_SEGMENT_COLORS[part.key],
        });
        accumulatedLength += dashLength;
    }

    return {
        breakdown: {
            ...breakdown,
            remaining_tokens: remaining,
            context_window_tokens: windowTokens,
        },
        usedTokens,
        windowTokens,
        usedPercent,
        circumference,
        segments,
    };
}

export function formatCompactTokens(tokens: number): string {
    const n = clampNonNegativeInt(tokens);
    if (n >= 1_000_000) {
        const val = n / 1_000_000;
        return `${val >= 10 || Number.isInteger(val) ? Math.round(val) : val.toFixed(1)}M`;
    }
    if (n >= 1_000) {
        const val = n / 1_000;
        if (val >= 100) return `${Math.round(val)}k`;
        const rounded = Math.round(val * 10) / 10;
        return `${Number.isInteger(rounded) ? rounded : rounded.toFixed(1)}k`;
    }
    return `${n}`;
}

/**
 * Resolves the effective cache hit rate percentage (0..100), or `null` when
 * cache/usage data has not been reported yet (`usage_reported === false && cache_read_tokens === 0`
 * or zero input/cache tokens). Never fabricates `0.0%` for unreported usage.
 */
export function resolveCacheHitRate(
    usage: V2TokenUsage | null | undefined,
    explicitRate?: number | null,
): number | null {
    const input = usage ? clampNonNegativeInt(usage.input_tokens) : 0;
    const cacheRead = usage ? clampNonNegativeInt(usage.cache_read_tokens) : 0;
    if (usage?.usage_reported === false && cacheRead <= 0) {
        return null;
    }
    if (
        typeof explicitRate === 'number' &&
        Number.isFinite(explicitRate) &&
        (input > 0 || cacheRead > 0 || explicitRate > 0)
    ) {
        return Math.max(0, Math.min(100, explicitRate));
    }
    if (!usage || (input <= 0 && cacheRead <= 0)) {
        return null;
    }
    if (
        typeof usage.cache_hit_rate === 'number' &&
        Number.isFinite(usage.cache_hit_rate) &&
        usage.cache_hit_rate > 0
    ) {
        return Math.max(0, Math.min(100, usage.cache_hit_rate));
    }
    if (input > 0) {
        return Math.max(0, Math.min(100, (cacheRead / input) * 100));
    }
    return null;
}

export function classifyCacheHitRate(rate: number | null, inputTokens: number): CacheHitTier {
    if (rate === null) return 'none';
    if (!Number.isFinite(rate) || inputTokens <= 0) return 'low';
    if (rate >= 60) return 'high';
    if (rate >= 25) return 'medium';
    return 'low';
}
