import { after, test } from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'vite';
import {
    classifyToolStage,
    computeExecutionElapsedMs,
    formatElapsedDuration,
    groupToolCallsByStage,
    normalizeBackendStage,
    resolveActiveStage,
    resolveAnchorToolCall,
    summarizeStageCounts,
} from './executionStages.ts';
import type { V2ToolCall } from './v2Chat.ts';

const server = await createServer({ server: { middlewareMode: true, ws: false }, appType: 'custom' });
after(async () => { await server.close(); });

const { parseV2ToolCalls } = await server.ssrLoadModule('/src/lib/v2Chat.ts');

test('classifyToolStage maps canonical tool names deterministically across all concrete stages', () => {
    assert.equal(classifyToolStage('read_file'), 'reading');
    assert.equal(classifyToolStage('view'), 'reading');
    assert.equal(classifyToolStage('inspect_file'), 'reading');
    assert.equal(classifyToolStage('lsp_references'), 'reading');
    assert.equal(classifyToolStage('mcp:server:read_file'), 'reading');

    assert.equal(classifyToolStage('grep'), 'searching');
    assert.equal(classifyToolStage('grep_search'), 'searching');
    assert.equal(classifyToolStage('glob'), 'searching');
    assert.equal(classifyToolStage('list_dir'), 'searching');
    assert.equal(classifyToolStage('find_by_name'), 'searching');
    assert.equal(classifyToolStage('search'), 'searching');

    assert.equal(classifyToolStage('edit_file'), 'editing');
    assert.equal(classifyToolStage('write_file'), 'editing');
    assert.equal(classifyToolStage('apply_patch'), 'editing');
    assert.equal(classifyToolStage('delete_file'), 'editing');

    assert.equal(classifyToolStage('git'), 'git');
    assert.equal(classifyToolStage('git_diff'), 'git');
    assert.equal(classifyToolStage('diff'), 'git');
    assert.equal(classifyToolStage('status'), 'git');
    assert.equal(classifyToolStage('commit'), 'git');

    assert.equal(classifyToolStage('run_command'), 'command');
    assert.equal(classifyToolStage('bash'), 'command');
    assert.equal(classifyToolStage('pty_exec'), 'command');
    assert.equal(classifyToolStage('shell'), 'command');
    assert.equal(classifyToolStage('test'), 'command');
    assert.equal(classifyToolStage('build'), 'command');

    assert.equal(classifyToolStage('web_search'), 'web');
    assert.equal(classifyToolStage('browser_navigate'), 'web');
    assert.equal(classifyToolStage('memory_search'), 'memory');
    assert.equal(classifyToolStage('spawn_agent'), 'delegating');
    assert.equal(classifyToolStage('delegate_expert'), 'delegating');

    assert.equal(classifyToolStage('context.compacted'), 'compacting');
    assert.equal(classifyToolStage('compact'), 'compacting');
    assert.equal(classifyToolStage('compact_context'), 'compacting');

    assert.equal(classifyToolStage('unknown_custom_tool'), 'working');
});

test('groupToolCallsByStage, summarizeStageCounts (preserving compacting), and inter-tool anchoring', () => {
    const calls: V2ToolCall[] = [
        { callId: '1', name: 'read_file', status: 'completed', startedAtMs: 1000, finishedAtMs: 1200 },
        { callId: '2', name: 'grep_search', status: 'completed', startedAtMs: 1200, finishedAtMs: 1500 },
        { callId: '3', name: 'edit_file', status: 'completed', startedAtMs: 1600, finishedAtMs: 2100 },
        { callId: '4', name: 'bash', status: 'failed', startedAtMs: 2200, finishedAtMs: 5000 },
        { callId: '5', name: 'context.compacted', status: 'completed', summary: 'Compacted 12 messages', startedAtMs: 5050, finishedAtMs: 5050 },
        { callId: '6', name: 'read_file', status: 'running', startedAtMs: 5100 },
    ];

    const groups = groupToolCallsByStage(calls);
    assert.equal(groups.length, 6);
    assert.equal(groups[0].stage, 'reading');
    assert.equal(groups[1].stage, 'searching');
    assert.equal(groups[2].stage, 'editing');
    assert.equal(groups[3].stage, 'command');
    assert.equal(groups[3].failedCount, 1);
    assert.equal(groups[4].stage, 'compacting');
    assert.equal(groups[5].stage, 'reading');
    assert.equal(groups[5].runningCount, 1);

    // summarizeStageCounts always preserves 'compacting' even when capped to 3 clauses
    const summary = summarizeStageCounts(calls, 3);
    assert.equal(summary.length, 3);
    assert.ok(
        summary.some(item => item.stage === 'compacting' && item.count === 1),
        'expected compacting to be preserved in summarizeStageCounts',
    );
    assert.deepEqual(summary, [
        { stage: 'reading', count: 2 },
        { stage: 'searching', count: 1 },
        { stage: 'compacting', count: 1 },
    ]);

    // Running tool takes precedence
    assert.equal(resolveActiveStage(calls, 'analyzing', false), 'reading');
    assert.equal(resolveAnchorToolCall(calls)?.callId, '6');

    // Inter-tool gap (no running tools, toolCalls.length > 0): anchors on most recent concrete tool stage, NOT 'analyzing'
    const completedCalls = calls.slice(0, 3); // ends with edit_file
    assert.equal(resolveActiveStage(completedCalls, 'analyzing', false), 'editing');
    assert.equal(resolveAnchorToolCall(completedCalls)?.callId, '3');

    // Once reply content starts streaming during inter-tool gap: transitions to 'draftingReply'
    assert.equal(resolveActiveStage(completedCalls, 'analyzing', true), 'draftingReply');

    // Before any tool calls: falls back to explicit backend stage or 'working'
    assert.equal(resolveActiveStage([], 'planning', false), 'analyzing');
    assert.equal(resolveActiveStage([], null, false), 'working');
    assert.equal(resolveActiveStage([], null, true), 'draftingReply');

    assert.equal(normalizeBackendStage('running_command'), 'command');
    assert.equal(normalizeBackendStage('compacting'), 'compacting');
    assert.equal(normalizeBackendStage('git'), 'git');
});

test('formatElapsedDuration, computeExecutionElapsedMs, and parseV2ToolCalls timestamps', () => {
    assert.equal(formatElapsedDuration(0), '');
    assert.equal(formatElapsedDuration(42000), '42s');
    assert.equal(formatElapsedDuration(78000), '1m 18s');
    assert.equal(formatElapsedDuration(3660000), '1h 1m');

    const parsed = parseV2ToolCalls(
        [
            {
                call_id: 'c1',
                name: 'read_file',
                status: 'completed',
                started_at_ms: 10_000,
                finished_at_ms: 14_000,
            },
            {
                call_id: 'c2',
                name: 'edit_file',
                status: 'completed',
                started_at_ms: 15_000,
                finished_at_ms: 28_000,
            },
        ],
        'p',
    );
    assert.equal(parsed[0].startedAtMs, 10_000);
    assert.equal(parsed[0].finishedAtMs, 14_000);
    assert.equal(computeExecutionElapsedMs(parsed, null, null, 30_000, false), 18_000);
    assert.equal(computeExecutionElapsedMs(parsed, 10_000, null, 35_000, true), 25_000);
});
