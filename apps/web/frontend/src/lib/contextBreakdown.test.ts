import { after, test } from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'vite';
import {
    buildDonutModel,
    classifyCacheHitRate,
    formatCompactTokens,
    resolveCacheHitRate,
    resolveContextBreakdown,
} from './contextBreakdown.ts';

const server = await createServer({ server: { middlewareMode: true, ws: false }, appType: 'custom' });
after(async () => { await server.close(); });

const {
    emptyV2TokenUsage,
    mergeV2TokenUsage,
    parseRuntimeSnapshot,
    parseV2ContextBreakdown,
} = await server.ssrLoadModule('/src/lib/v2Chat.ts');

test('parseV2ContextBreakdown parses snake_case and camelCase payloads and rejects invalid windows', () => {
    assert.equal(parseV2ContextBreakdown(null), null);
    assert.equal(parseV2ContextBreakdown({ context_window_tokens: 0 }), null);

    const parsed = parseV2ContextBreakdown({
        system_tokens: 2000,
        tools_tokens: 4500,
        memory_tokens: 1500,
        history_tokens: 35000,
        output_reserved_tokens: 8000,
        remaining_tokens: 205000,
        context_window_tokens: 256000,
    });
    assert.ok(parsed);
    assert.equal(parsed.system_tokens, 2000);
    assert.equal(parsed.tools_tokens, 4500);
    assert.equal(parsed.memory_tokens, 1500);
    assert.equal(parsed.history_tokens, 35000);
    assert.equal(parsed.context_window_tokens, 256000);
    assert.equal(parsed.remaining_tokens, 205000);

    const camel = parseV2ContextBreakdown({
        systemTokens: 1000,
        toolsTokens: 2000,
        memoryTokens: 500,
        historyTokens: 6500,
        outputReservedTokens: 0,
        contextWindowTokens: 128000,
    });
    assert.ok(camel);
    assert.equal(camel.remaining_tokens, 118000);
});

test('resolveContextBreakdown prefers backend breakdown and falls back cleanly to estimates', () => {
    const backend = {
        system_tokens: 3000,
        tools_tokens: 6000,
        memory_tokens: 1000,
        history_tokens: 33000,
        output_reserved_tokens: 4000,
        remaining_tokens: 209000,
        context_window_tokens: 256000,
    };
    const direct = resolveContextBreakdown(backend, emptyV2TokenUsage(), []);
    assert.equal(direct.estimated, false);
    assert.equal(direct.context_window_tokens, 256000);
    assert.equal(direct.history_tokens, 33000);

    const fallback = resolveContextBreakdown(
        null,
        {
            input_tokens: 42000,
            output_tokens: 3000,
            cache_read_tokens: 30000,
            cache_write_tokens: 0,
            cache_hit_rate: 71.4,
        },
        [{ id: 'm1', role: 'user', content: 'Hello Nola' }],
    );
    assert.equal(fallback.estimated, true);
    assert.equal(fallback.context_window_tokens, 128000);
    assert.equal(
        fallback.system_tokens + fallback.tools_tokens + fallback.memory_tokens + fallback.history_tokens,
        42000,
    );
    assert.equal(fallback.remaining_tokens, 128000 - 42000);
});

test('buildDonutModel computes accurate segment proportions, offsets, and compact labels', () => {
    const model = buildDonutModel(
        {
            system_tokens: 10000,
            tools_tokens: 20000,
            memory_tokens: 10000,
            history_tokens: 60000,
            output_reserved_tokens: 0,
            remaining_tokens: 100000,
            context_window_tokens: 200000,
        },
        40,
    );
    assert.equal(model.usedTokens, 100000);
    assert.equal(model.usedPercent, 50);
    const totalDash = model.segments.reduce((sum, s) => sum + s.dashLength, 0);
    assert.ok(Math.abs(totalDash - model.circumference) < 0.001);
    assert.equal(model.segments[0].dashOffset, 0);
    assert.ok(model.segments[1].dashOffset < 0);

    assert.equal(formatCompactTokens(850), '850');
    assert.equal(formatCompactTokens(43200), '43.2k');
    assert.equal(formatCompactTokens(256000), '256k');
    assert.equal(formatCompactTokens(1_250_000), '1.3M');

    assert.equal(classifyCacheHitRate(72, 10000), 'high');
    assert.equal(classifyCacheHitRate(40, 10000), 'medium');
    assert.equal(classifyCacheHitRate(10, 10000), 'low');
    assert.equal(classifyCacheHitRate(80, 0), 'low');
});

test('parseRuntimeSnapshot decodes additive context_breakdown, cache_hit_rate, and live_turn stage metadata', () => {
    const snap = parseRuntimeSnapshot('conv-1', {
        schema_version: 1,
        conversation_id: 'conv-1',
        phase: 'running',
        context_breakdown: {
            system_tokens: 1200,
            tools_tokens: 3400,
            memory_tokens: 600,
            history_tokens: 14800,
            output_reserved_tokens: 4000,
            remaining_tokens: 104000,
            context_window_tokens: 128000,
        },
        conversation_cache_usage: {
            input_tokens: 20000,
            output_tokens: 1500,
            cache_read_tokens: 15000,
            cache_write_tokens: 1000,
            cache_hit_rate: 75,
        },
        live_turn: {
            run_id: 'run-1',
            model: 'gpt-5',
            text: '',
            reasoning: '',
            tool_calls: [],
            ui_surfaces: [],
            expert_replies: [],
            stage: 'exploring',
            step_count: 5,
            stage_timeline: [{ stage: 'exploring', started_at_ms: 1000, step_count: 5 }],
            started_at_ms: 1000,
            updated_at_ms: 4000,
        },
    });
    assert.equal(snap.context_breakdown?.context_window_tokens, 128000);
    assert.equal(snap.cache_hit_rate, 75);
    assert.equal(snap.conversation_cache_usage?.cache_read_tokens, 15000);
    assert.equal(snap.live_turn?.stage, 'exploring');
    assert.equal(snap.live_turn?.step_count, 5);
    assert.equal(snap.live_turn?.stage_timeline?.length, 1);
});

test('resolveCacheHitRate distinguishes unreported cache usage (null) from genuine 0% and computes ratio fallback', () => {
    // Empty / unreported usage resolves to null (not 0.0%)
    assert.equal(resolveCacheHitRate(emptyV2TokenUsage()), null);
    assert.equal(
        resolveCacheHitRate({
            input_tokens: 1000,
            output_tokens: 200,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cache_hit_rate: 0,
            usage_reported: false,
        }),
        null,
    );
    assert.equal(classifyCacheHitRate(null, 0), 'none');

    // Genuine reported usage with 0 cache reads resolves to 0 (not null)
    assert.equal(
        resolveCacheHitRate({
            input_tokens: 5000,
            output_tokens: 300,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cache_hit_rate: 0,
            usage_reported: true,
        }),
        0,
    );

    // Absent/zero cache_hit_rate falls back to cache_read_tokens / input_tokens * 100
    assert.equal(
        resolveCacheHitRate({
            input_tokens: 20000,
            output_tokens: 500,
            cache_read_tokens: 15000,
            cache_write_tokens: 0,
            cache_hit_rate: 0,
            usage_reported: true,
        }),
        75,
    );

    // mergeV2TokenUsage updates cache_hit_rate immediately on turn_completed
    const merged = mergeV2TokenUsage(emptyV2TokenUsage(), {
        input_tokens: 10000,
        output_tokens: 400,
        cache_read_tokens: 6000,
        cache_write_tokens: 500,
        cache_hit_rate: 0,
    });
    assert.equal(merged.usage_reported, true);
    assert.equal(merged.cache_hit_rate, 60);

    // parseRuntimeSnapshot resolves unreported cache usage to null (not 0)
    const unreportedSnap = parseRuntimeSnapshot('conv-unreported', {
        schema_version: 1,
        conversation_id: 'conv-unreported',
        phase: 'idle',
        conversation_cache_usage: {
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            usage_reported: false,
        },
        cache_hit_rate: 0,
    });
    assert.equal(unreportedSnap.cache_hit_rate, null);
    assert.equal(unreportedSnap.conversation_cache_usage, null);

    // parseRuntimeSnapshot computes fallback ratio when cache_hit_rate is absent
    const fallbackSnap = parseRuntimeSnapshot('conv-fallback', {
        schema_version: 1,
        conversation_id: 'conv-fallback',
        phase: 'idle',
        conversation_cache_usage: {
            input_tokens: 10000,
            output_tokens: 500,
            cache_read_tokens: 4000,
            cache_write_tokens: 0,
        },
    });
    assert.equal(fallbackSnap.cache_hit_rate, 40);
});
