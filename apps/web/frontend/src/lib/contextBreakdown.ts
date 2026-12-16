import type { V2ContextBreakdown } from './v2Chat';

export type ContextSegmentKey = 'system' | 'tools' | 'memory' | 'history' | 'reserved' | 'remaining';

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
    tools: 'var(--ctx-tools, #F97316)',
    memory: 'var(--ctx-memory, #14B8A6)',
    history: 'var(--ctx-history, #06B6D4)',
    reserved: 'var(--ctx-reserved, #94A3B8)',
    remaining: 'var(--ctx-remaining, var(--border))',
};

function clampNonNegativeInt(value: number): number {
    if (!Number.isFinite(value) || value <= 0) return 0;
    return Math.round(value);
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
    const reserved = clampNonNegativeInt(breakdown.output_reserved_tokens);
    const remaining = clampNonNegativeInt(breakdown.remaining_tokens);
    const denominator = Math.max(windowTokens, usedTokens + reserved + remaining);
    const usedPercent = Math.min(100, Math.max(0, (usedTokens / windowTokens) * 100));
    const circumference = 2 * Math.PI * radius;

    const rawParts: Array<{ key: ContextSegmentKey; tokens: number }> = [
        { key: 'system', tokens: system },
        { key: 'tools', tokens: tools },
        { key: 'memory', tokens: memory },
        { key: 'history', tokens: history },
        { key: 'reserved', tokens: reserved },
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
        breakdown,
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
        return `${val >= 10 || Number.isInteger(val) ? Math.round(val) : Number(val.toFixed(2))}M`;
    }
    if (n >= 1_000) {
        const val = n / 1_000;
        if (val >= 100) return `${Math.round(val)}k`;
        const rounded = Math.round(val * 10) / 10;
        return `${Number.isInteger(rounded) ? rounded : rounded.toFixed(1)}k`;
    }
    return `${n}`;
}

export function classifyCacheHitRate(rate: number | null, inputTokens: number): CacheHitTier {
    if (rate === null) return 'none';
    if (!Number.isFinite(rate) || inputTokens <= 0) return 'low';
    if (rate >= 60) return 'high';
    if (rate >= 25) return 'medium';
    return 'low';
}
