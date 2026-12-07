// SPDX-License-Identifier: Apache-2.0
import { test, after } from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'vite';
import { copyTextToClipboard } from './clipboard.ts';
import {
    createDialogBackdropGuard,
    dialogBackdropDismiss,
    isPointOutsideRect,
    type DialogRect,
} from './dialogBackdrop.ts';
import { isImeComposingKeyEvent } from './ime.ts';
import {
    attachmentItemKey,
    dequeueByRequestId,
    enqueueByRequestId,
} from './interactionQueue.ts';
import { composerHeightFor } from './composerSize.ts';
import { inspectorUsesOverlay, trapFocusTarget } from './workspaceLayout.ts';
import { sourceKinds, sourcePayload } from './dataSources.ts';
import { builtin, restoredSkill } from './capabilities.ts';
import type { V2ExpertReply, V2Message, V2TurnObservation } from './v2Chat.ts';
import type { UiSnapshot } from './generativeUi.ts';

const server = await createServer({ server: { middlewareMode: true, ws: false }, appType: 'custom' });
after(async () => { await server.close(); });

const {
    attachV2ConversationToRoom,
    deduplicateSeededDelta,
    dispatchV2StreamFrame,
    extractPendingInteractionsFromSnapshot,
    formatPermissionSummary,
    messageRenderKey,
    normalizeSubagentTaskStatus,
    normalizeV2PermissionProfile,
    parseRuntimeSnapshot,
    parseSubagentTask,
    parseV2ToolCalls,
    reconcileCanonicalMessages,
    sleepWithAbort,
    stopV2ConversationTask,
    streamV2ChatMessage,
    streamV2ConversationObserve,
    updateV2AgentRoom,
} = (await server.ssrLoadModule('/src/lib/v2Chat.ts')) as typeof import('./v2Chat.ts');
const { ApiError } = (await server.ssrLoadModule('/src/lib/api.ts')) as typeof import('./api.ts');
const { localizedToolName } = (await server.ssrLoadModule('/src/lib/i18n.ts')) as typeof import('./i18n.ts');
const {
    bytesToBase64,
    formatDisplayError,
    formatPermissionReason,
    formatToolArguments,
    formatToolInlinePreview,
    isEmptyAssistantMessage,
    isLikelyTextAttachment,
    markRunningToolCallsFailed,
    mergeCanonicalWithPartialAssistant,
    shortenDisplayPath,
    shouldShowMessageBody,
} = (await server.ssrLoadModule('/src/lib/chatHelpers.ts')) as typeof import('./chatHelpers.ts');
const { default: InspectorBrowserPdfPanel } = await server.ssrLoadModule('/src/components/InspectorBrowserPdfPanel.svelte');
const { default: InspectorArtifactsPanel } = await server.ssrLoadModule('/src/components/InspectorArtifactsPanel.svelte');
const { render } = await server.ssrLoadModule('svelte/server');

function stubGlobals(overrides: Record<string, unknown>, run: () => Promise<void> | void): Promise<void> {
    const saved = new Map<string, PropertyDescriptor | undefined>();
    for (const [key, value] of Object.entries(overrides)) {
        saved.set(key, Object.getOwnPropertyDescriptor(globalThis, key));
        Object.defineProperty(globalThis, key, {
            value,
            configurable: true,
            writable: true,
        });
    }
    return Promise.resolve()
        .then(run)
        .finally(() => {
            for (const [key, desc] of saved.entries()) {
                if (desc) Object.defineProperty(globalThis, key, desc);
                else delete (globalThis as Record<string, unknown>)[key];
            }
        });
}

// ---------------------------------------------------------------------------
// Runtime Snapshot, Subagent Tasks & Rooms
// ---------------------------------------------------------------------------

test('ConversationRuntimeSnapshot adapter hydrates control state and preserves FIFO pending approvals and questions', () => {
    const snap = parseRuntimeSnapshot('conv-1', {
        schema_version: 1,
        conversation_id: 'conv-1',
        revision: 7,
        phase: 'waiting_interaction',
        active_run_id: 'run-42',
        pending_interactions: [
            {
                kind: 'approval',
                request_id: 'zzz-first',
                conversation_id: 'conv-1',
                tool_name: 'bash',
                reason: 'Run tests',
                suggested_prefix: 'cargo test',
                arguments: { command: 'cargo test' },
            },
            {
                kind: 'user_question',
                request_id: 'q-1',
                conversation_id: 'conv-1',
                question: 'Choose target',
                options: ['macOS', 'Web'],
            },
            {
                kind: 'approval',
                request_id: 'aaa-second',
                conversation_id: 'conv-1',
                tool_name: 'write_file',
                reason: 'Update README',
                arguments: { path: 'README.md' },
            },
        ],
        control: {
            draft_text: 'Saved draft from Rust',
            draft_attachments: [],
            permission_profile: 'allow_all',
            plan_mode: true,
            projection_cursor: 18,
            model_override: 'gpt-5',
            reasoning_effort: 'high',
            updated_at_ms: 1700000000000,
        },
        updated_at_ms: 1700000000000,
    });

    assert.equal(snap.phase, 'waiting_interaction');
    assert.equal(snap.revision, 7);
    assert.equal(snap.control.draft_text, 'Saved draft from Rust');
    assert.equal(snap.control.permission_profile, 'allow_all');
    assert.equal(snap.control.plan_mode, true);
    assert.equal(snap.control.projection_cursor, 18);

    const extracted = extractPendingInteractionsFromSnapshot(snap);
    assert.deepEqual(
        extracted.permissions.map((p: { requestId: string }) => p.requestId),
        ['zzz-first', 'aaa-second'],
    );
    assert.equal(extracted.permissions[0]?.suggestedPrefix, 'cargo test');
    assert.equal(extracted.permissions[1]?.suggestedPrefix, undefined);
    assert.deepEqual(extracted.questions, [
        { requestId: 'q-1', question: 'Choose target', options: ['macOS', 'Web'] },
    ]);
    assert.deepEqual(snap.background_tasks, []);

    assert.equal(normalizeV2PermissionProfile('workspace_auto'), 'workspace_auto');
    assert.equal(normalizeV2PermissionProfile('cautious'), 'cautious');
    assert.equal(normalizeV2PermissionProfile('allow_all'), 'allow_all');
    assert.equal(normalizeV2PermissionProfile(undefined), 'workspace_auto');

    let streamPrompt: { requestId: string; suggestedPrefix?: string | null } | undefined;
    dispatchV2StreamFrame(
        `data: ${JSON.stringify({
            type: 'permission_requested',
            request_id: 'perm-stream-1',
            tool: 'bash',
            reason: 'Run git status',
            suggested_prefix: 'git status',
            allow_session_grant: true,
            arguments: { command: 'git status -s' },
        })}`,
        { onPermissionRequested: prompt => { streamPrompt = prompt; } },
    );
    assert.equal(streamPrompt?.requestId, 'perm-stream-1');
    assert.equal(streamPrompt?.suggestedPrefix, 'git status');
});

test('ConversationRuntimeSnapshot parses background_tasks with schema_version = 1 compatibility', () => {
    const snap = parseRuntimeSnapshot('conv-bg', {
        schema_version: 1,
        conversation_id: 'conv-bg',
        revision: 3,
        phase: 'idle',
        pending_interactions: [],
        background_tasks: [
            {
                id: 'task_123',
                title: 'Implement auth fixes',
                role: 'coder',
                status: 'in_progress',
                kind: 'subagent',
                summary: 'Editing oauth.rs',
                active_tool: 'edit_file',
                steps: 4,
                parent_task_id: 'task_root',
                child_session_id: 'conv_child_1',
                worktree_path: '/tmp/wt-auth',
                branch: 'feat/auth',
                updated_at_ms: 1700000123000,
            },
            {
                id: 'task_456',
                title: 'Interrupted harness',
                role: 'tester',
                status: 'interrupted',
                kind: 'subagent',
                steps: 2,
                updated_at_ms: 1700000124000,
            },
        ],
        control: {
            draft_text: '',
            draft_attachments: [],
            permission_profile: 'cautious',
            plan_mode: false,
            projection_cursor: 0,
            updated_at_ms: 1700000124000,
        },
        updated_at_ms: 1700000124000,
    });

    assert.equal(snap.schema_version, 1);
    assert.equal(snap.background_tasks.length, 2);
    assert.deepEqual(snap.background_tasks[0], {
        id: 'task_123',
        title: 'Implement auth fixes',
        role: 'coder',
        status: 'running',
        kind: 'subagent',
        summary: 'Editing oauth.rs',
        active_tool: 'edit_file',
        steps: 4,
        parent_task_id: 'task_root',
        child_session_id: 'conv_child_1',
        worktree_path: '/tmp/wt-auth',
        branch: 'feat/auth',
        updated_at_ms: 1700000123000,
    });
    assert.equal(snap.background_tasks[1].status, 'failed');
});

test('ConversationRuntimeSnapshot preserves live_turn.reply_attribution', () => {
    const snap = parseRuntimeSnapshot('conv-attr', {
        schema_version: 1,
        conversation_id: 'conv-attr',
        revision: 4,
        phase: 'running',
        live_turn: {
            run_id: 'run-attr',
            model: 'gpt-5',
            text: 'Streaming...',
            reasoning: '',
            tool_calls: [],
            ui_surfaces: [],
            expert_replies: [],
            reply_attribution: {
                kind: 'expert_via_external',
                expert_id: 'exp-9',
                expert_name: 'Rust Lead',
                backend_id: 'codex',
                model_id: 'gpt-5',
            },
            started_at_ms: 100,
            updated_at_ms: 200,
        },
        pending_interactions: [],
        updated_at_ms: 200,
    });
    assert.deepEqual(snap.live_turn?.reply_attribution, {
        kind: 'expert_via_external',
        expert_id: 'exp-9',
        expert_name: 'Rust Lead',
        backend_id: 'codex',
        backend_name: 'Codex',
        model_id: 'gpt-5',
    });
});

test('parseSubagentTask maps interrupted/stopped/executing statuses and preserves harness metadata', () => {
    assert.equal(normalizeSubagentTaskStatus('interrupted'), 'failed');
    assert.equal(normalizeSubagentTaskStatus('stopped'), 'cancelled');
    assert.equal(normalizeSubagentTaskStatus('in_progress'), 'running');
    assert.equal(normalizeSubagentTaskStatus('executing'), 'running');

    const interrupted = parseSubagentTask({
        id: 'bg-1',
        title: 'Run cargo test',
        status: 'interrupted',
        kind: 'subagent',
        role: 'verifier',
        parent_task_id: 'parent-0',
        child_session_id: 'sess-9',
        worktree_path: '/repo/.worktrees/bg-1',
        branch: 'fix/harness-ui',
        active_tool: 'bash',
        steps: 7,
        updated_at_ms: 1700000555000,
    });

    assert.ok(interrupted);
    assert.equal(interrupted.status, 'failed');
    assert.equal(interrupted.kind, 'subagent');
    assert.equal(interrupted.agent, 'verifier');
    assert.equal(interrupted.parentId, 'parent-0');
    assert.equal(interrupted.childSessionId, 'sess-9');
    assert.equal(interrupted.worktreePath, '/repo/.worktrees/bg-1');
    assert.equal(interrupted.branch, 'fix/harness-ui');
    assert.equal(interrupted.activeTool, 'bash');
    assert.equal(interrupted.steps, 7);
    assert.equal(interrupted.updatedAtMs, 1700000555000);

    const todo = parseSubagentTask({
        id: 'todo-1',
        title: 'Write docs',
        status: 'executing',
        kind: 'todo',
    });
    assert.ok(todo);
    assert.equal(todo.status, 'running');
    assert.equal(todo.kind, 'todo');
});

test('stopV2ConversationTask throws ApiError on 404 and NEVER falls back to cancelV2Turn', async () => {
    const calls: Array<{ url: string; method?: string }> = [];
    await stubGlobals(
        {
            document: { cookie: 'nola_csrf=test-csrf-token' },
            fetch: async (input: RequestInfo | URL, init?: RequestInit) => {
                const url = typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url;
                calls.push({ url, method: init?.method });
                return new Response(JSON.stringify({ error: 'task_not_found' }), {
                    status: 404,
                    headers: { 'content-type': 'application/json' },
                });
            },
        },
        async () => {
            await assert.rejects(
                () => stopV2ConversationTask('conv-main', 'bg-task-1'),
                (err: unknown) => err instanceof ApiError && err.status === 404,
            );
            assert.equal(calls.length, 1);
            assert.ok(calls[0].url.includes('/tasks/bg-task-1/stop'));
            assert.equal(
                calls.some(c => c.url.includes('/cancel')),
                false,
                'must never call /cancel on main conversation when stopping a background task fails with 404',
            );
        },
    );
});

test('v2 room update, attach, and detach use POST /api/agent-rooms update_room and surface failures', async () => {
    const calls: Array<{ method: string; url: string; body?: string }> = [];
    let failDetach = false;
    await stubGlobals(
        {
            window: { location: { origin: 'http://127.0.0.1:4096' } },
            document: { cookie: '' },
            fetch: async (input: RequestInfo | URL, init?: RequestInit) => {
                const url = typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url;
                const method = (init?.method ?? 'GET').toUpperCase();
                calls.push({ method, url, body: typeof init?.body === 'string' ? init.body : undefined });
                if (failDetach) {
                    return new Response(JSON.stringify({ ok: false, error: 'detach failed' }), {
                        status: 500,
                        headers: { 'content-type': 'application/json' },
                    });
                }
                return new Response(
                    JSON.stringify({ ok: true, result: { ok: true, room: { id: 'room-7', name: 'Core', session_id: 'conv-1' } }, rooms: [], experts: [] }),
                    { status: 200, headers: { 'content-type': 'application/json' } },
                );
            },
        },
        async () => {
            await updateV2AgentRoom('room-42', { name: 'Design Squad', participantExpertIds: ['exp-1'] });
            assert.equal(calls.some(c => c.method === 'PUT'), false, 'must never issue PUT /api/agent-rooms/<id>');
            const updatePayload = JSON.parse(calls[0].body ?? '{}');
            assert.equal(updatePayload.command?.type, 'update_room');
            assert.equal(updatePayload.command?.input?.id, 'room-42');
            assert.equal(updatePayload.command?.input?.name, 'Design Squad');
            assert.deepEqual(updatePayload.command?.input?.participant_expert_ids, ['exp-1']);

            calls.length = 0;
            const attached = await attachV2ConversationToRoom('conv-1', 'room-7');
            assert.equal(attached?.id, 'room-7');
            assert.equal(calls[0].method, 'POST');
            assert.deepEqual(JSON.parse(calls[0].body ?? '{}'), {
                command: {
                    type: 'update_room',
                    input: { id: 'room-7', room_id: 'room-7', session_id: 'conv-1', conversation_id: 'conv-1' },
                },
            });

            calls.length = 0;
            const detached = await attachV2ConversationToRoom('conv-1', null, undefined, 'room-7');
            assert.equal(detached, null);
            assert.deepEqual(JSON.parse(calls[0].body ?? '{}'), {
                command: { type: 'update_room', input: { id: 'room-7', detach: true, session_id: null } },
            });

            failDetach = true;
            await assert.rejects(
                () => attachV2ConversationToRoom('conv-1', null, undefined, 'room-7'),
                /detach failed/,
            );
        },
    );
});

// ---------------------------------------------------------------------------
// Message Reconciliation, Streaming & Tool Traces
// ---------------------------------------------------------------------------

test('reconcileCanonicalMessages carries forward renderKey across optimistic -> canonical handoff and migrates reasoningOpenByMessage', () => {
    const previous: V2Message[] = [
        { id: 'u-1000', renderKey: 'u-1000', role: 'user', content: 'Hello' },
        {
            id: 'a-1000',
            renderKey: 'a-1000',
            role: 'assistant',
            content: 'Hi there!',
            reasoning: 'Step 1: greet the user.',
        },
    ];
    const incoming: V2Message[] = [
        { id: 'canon-u-1', seq: 1, role: 'user', content: 'Hello' },
        { id: 'canon-a-1', seq: 2, role: 'assistant', content: 'Hi there!' },
    ];
    const reasoningOpen = { 'a-1000': true };

    const { messages, reasoningOpenByMessage } = reconcileCanonicalMessages(
        previous,
        incoming,
        reasoningOpen,
    );

    assert.equal(messages.length, 2);
    assert.equal(messages[0].id, 'canon-u-1');
    assert.equal(messageRenderKey(messages[0]), 'u-1000');
    assert.equal(messages[1].id, 'canon-a-1');
    assert.equal(messageRenderKey(messages[1]), 'a-1000');
    assert.equal(messages[1].reasoning, 'Step 1: greet the user.');
    assert.deepEqual(reasoningOpenByMessage, { 'canon-a-1': true });
});

test('reconcileCanonicalMessages preserves earlier carried renderKeys on subsequent turns', () => {
    const turn1 = reconcileCanonicalMessages(
        [
            { id: 'u-1000', renderKey: 'u-1000', role: 'user', content: 'First' },
            { id: 'a-1000', renderKey: 'a-1000', role: 'assistant', content: 'Reply 1', reasoning: 'R1' },
        ],
        [
            { id: 'canon-1', seq: 1, role: 'user', content: 'First' },
            { id: 'canon-2', seq: 2, role: 'assistant', content: 'Reply 1', reasoning: 'R1' },
        ],
        { 'a-1000': false },
    );

    const turn2Previous: V2Message[] = [
        ...turn1.messages,
        { id: 'u-2000', renderKey: 'u-2000', role: 'user', content: 'Second' },
        { id: 'a-2000', renderKey: 'a-2000', role: 'assistant', content: 'Reply 2', reasoning: 'R2' },
    ];
    const turn2Incoming: V2Message[] = [
        { id: 'canon-1', seq: 1, role: 'user', content: 'First' },
        { id: 'canon-2', seq: 2, role: 'assistant', content: 'Reply 1', reasoning: 'R1' },
        { id: 'canon-3', seq: 3, role: 'user', content: 'Second' },
        { id: 'canon-4', seq: 4, role: 'assistant', content: 'Reply 2', reasoning: 'R2' },
    ];

    const turn2 = reconcileCanonicalMessages(
        turn2Previous,
        turn2Incoming,
        { ...turn1.reasoningOpenByMessage, 'a-2000': true },
    );

    assert.deepEqual(
        turn2.messages.map((m: V2Message) => [m.id, messageRenderKey(m)]),
        [
            ['canon-1', 'u-1000'],
            ['canon-2', 'a-1000'],
            ['canon-3', 'u-2000'],
            ['canon-4', 'a-2000'],
        ],
    );
    assert.deepEqual(turn2.reasoningOpenByMessage, {
        'canon-2': false,
        'canon-4': true,
    });
});

test('reconcileCanonicalMessages handles live-* and obs-* tail assistant handoff', () => {
    for (const tempId of ['live-run-42', 'obs-1700000000']) {
        const previous: V2Message[] = [
            { id: 'canon-u-1', seq: 1, role: 'user', content: 'Run task' },
            { id: tempId, renderKey: tempId, role: 'assistant', content: 'Done', reasoning: 'Thought' },
        ];
        const incoming: V2Message[] = [
            { id: 'canon-u-1', seq: 1, role: 'user', content: 'Run task' },
            { id: 'canon-a-2', seq: 2, role: 'assistant', content: 'Done', reasoning: '' },
        ];

        const { messages, reasoningOpenByMessage } = reconcileCanonicalMessages(
            previous,
            incoming,
            { [tempId]: true },
        );

        assert.equal(messageRenderKey(messages[0]), 'canon-u-1');
        assert.equal(messageRenderKey(messages[1]), tempId);
        assert.equal(messages[1].reasoning, 'Thought');
        assert.deepEqual(reasoningOpenByMessage, { 'canon-a-2': true });
    }
});

test('tool trace replay preserves order, arguments and terminal states without inventing success', () => {
    const calls = parseV2ToolCalls([
        { call_id: 'a', name: 'bash', status: 'running', arguments: { command: 'false' } },
        { call_id: 'b', name: 'bash', status: 'running' },
        { callId: 'b', name: 'bash', ok: true, summary: 'exited 0' },
        { callId: 'a', name: 'bash', is_error: true, summary: 'exited 1' },
        { call_id: 'a', name: 'bash', status: 'running' },
        { call_id: 'c', name: 'read_file' },
    ], 'fixture');
    assert.deepEqual(calls.map(call => [call.callId, call.status]), [['a', 'failed'], ['b', 'completed'], ['c', 'unknown']]);
    assert.deepEqual(calls[0].arguments, { command: 'false' });
    assert.equal(calls[0].summary, 'exited 1');
});

test('dispatchV2StreamFrame handles ui_surface, expert_reply, room_reply, compacted, and snapshot in observe mode', () => {
    const surfaces: UiSnapshot[] = [];
    const replies: V2ExpertReply[] = [];
    const compacted: string[] = [];
    const snapshots: V2TurnObservation[] = [];

    const callbacks = {
        onSnapshot: (obs: V2TurnObservation) => snapshots.push(obs),
        onUiSurface: (snap: UiSnapshot) => surfaces.push(snap),
        onExpertReply: (reply: V2ExpertReply) => replies.push(reply),
        onCompacted: (summary: string) => compacted.push(summary),
    };

    dispatchV2StreamFrame(
        `data: ${JSON.stringify({ type: 'snapshot', active: true, text: 'partial' })}`,
        callbacks,
        true,
    );
    dispatchV2StreamFrame(
        `data: ${JSON.stringify({
            type: 'ui_surface',
            snapshot: {
                identity: { surface_id: 'surf-1', generation: 2 },
                components: [],
                data_model: {},
            },
        })}`,
        callbacks,
        true,
    );
    dispatchV2StreamFrame(
        `data: ${JSON.stringify({
            type: 'expert_reply',
            expert_id: 'exp-1',
            expert_name: 'Architect',
            content: 'Use an isolated helper.',
        })}`,
        callbacks,
        true,
    );
    dispatchV2StreamFrame(
        `data: ${JSON.stringify({
            type: 'room_reply',
            reply: {
                expertId: 'exp-2',
                expertName: 'Reviewer',
                content: 'Looks solid.',
            },
        })}`,
        callbacks,
        true,
    );
    dispatchV2StreamFrame(
        `data: ${JSON.stringify({ type: 'compacted', summary: 'Compacted 12 messages.' })}`,
        callbacks,
        true,
    );

    assert.equal(snapshots.length, 1);
    assert.equal(snapshots[0].active, true);
    assert.equal(snapshots[0].text, 'partial');
    assert.equal(surfaces.length, 1);
    assert.equal(surfaces[0].identity.surface_id, 'surf-1');
    assert.equal(replies.length, 2);
    assert.equal(replies[0].expertName, 'Architect');
    assert.equal(replies[1].expertName, 'Reviewer');
    assert.deepEqual(compacted, ['Compacted 12 messages.']);
});

test('dispatchV2StreamFrame dispatches stream_reset to onStreamReset', () => {
    let resetCount = 0;
    dispatchV2StreamFrame(
        `data: ${JSON.stringify({ type: 'stream_reset' })}`,
        { onStreamReset: () => { resetCount += 1; } },
        false,
    );
    assert.equal(resetCount, 1);
});

test('sleepWithAbort removes abort listeners on completion and rejects cleanly when aborted', async () => {
    const controller = new AbortController();
    const signal = controller.signal;
    let added = 0;
    let removed = 0;
    const origAdd = signal.addEventListener.bind(signal);
    const origRemove = signal.removeEventListener.bind(signal);
    signal.addEventListener = ((...args: Parameters<AbortSignal['addEventListener']>) => {
        if (args[0] === 'abort') added++;
        return origAdd(...args);
    }) as AbortSignal['addEventListener'];
    signal.removeEventListener = ((...args: Parameters<AbortSignal['removeEventListener']>) => {
        if (args[0] === 'abort') removed++;
        return origRemove(...args);
    }) as AbortSignal['removeEventListener'];

    for (let i = 0; i < 5; i++) {
        await sleepWithAbort(1, signal);
    }
    assert.equal(added, 5);
    assert.equal(removed, 5);

    const pending = sleepWithAbort(5000, signal);
    controller.abort();
    await assert.rejects(pending, (err: unknown) => err instanceof DOMException && err.name === 'AbortError');

    const beforeAlreadyAborted = added;
    await assert.rejects(
        sleepWithAbort(10, signal),
        (err: unknown) => err instanceof DOMException && err.name === 'AbortError',
    );
    assert.equal(added, beforeAlreadyAborted);
});

test('streamV2ConversationObserve delivers ui_surface, expert_reply, and compacted SSE frames', async () => {
    const encoder = new TextEncoder();
    const ssePayload = [
        `data: ${JSON.stringify({ type: 'ui_surface', snapshot: { identity: { surface_id: 'obs-surf', generation: 1 }, components: [], data_model: {} } })}\n\n`,
        `data: ${JSON.stringify({ type: 'expert_reply', expert_name: 'Planner', content: 'Step 1 ready.' })}\n\n`,
        `data: ${JSON.stringify({ type: 'compacted', summary: 'Context compacted.' })}\n\n`,
        `data: ${JSON.stringify({ type: 'turn_completed', final_text: 'Done', stop_reason: 'max_steps' })}\n\n`,
    ].join('');

    const stream = new ReadableStream<Uint8Array>({
        start(controller) {
            controller.enqueue(encoder.encode(ssePayload));
            controller.close();
        },
    });

    const surfaces: UiSnapshot[] = [];
    const replies: V2ExpertReply[] = [];
    const compacted: string[] = [];
    let completedText: string | undefined;

    await stubGlobals(
        {
            window: { location: { origin: 'http://127.0.0.1:4173' } },
            document: { cookie: '' },
            fetch: async () =>
                new Response(stream, {
                    status: 200,
                    headers: { 'content-type': 'text/event-stream' },
                }),
        },
        async () => {
            await streamV2ConversationObserve('conv-observe-1', {
                onUiSurface: snap => surfaces.push(snap),
                onExpertReply: reply => replies.push(reply),
                onCompacted: summary => compacted.push(summary),
                onTurnCompleted: (text, _usage, outcome) => {
                    assert.equal(outcome?.status, 'incomplete');
                    assert.equal(outcome?.stopReason, 'max_steps');
                    completedText = text;
                },
            });
        },
    );

    assert.equal(surfaces.length, 1);
    assert.equal(surfaces[0].identity.surface_id, 'obs-surf');
    assert.equal(replies.length, 1);
    assert.equal(replies[0].expertName, 'Planner');
    assert.deepEqual(compacted, ['Context compacted.']);
    assert.equal(completedText, 'Done');
});

test('streamV2ChatMessage reports sawTerminalEvent false on silent EOF and true on turn_completed/error', async () => {
    const encoder = new TextEncoder();
    const makeStream = (payload: string, keepOpen = false) =>
        new ReadableStream<Uint8Array>({
            start(controller) {
                controller.enqueue(encoder.encode(payload));
                if (!keepOpen) controller.close();
            },
        });

    let deltas = '';
    await stubGlobals(
        {
            document: { cookie: '' },
            fetch: async () =>
                new Response(makeStream(`data: ${JSON.stringify({ type: 'text_delta', delta: 'partial' })}\n\n`), {
                    status: 200,
                    headers: { 'content-type': 'text/event-stream' },
                }),
        },
        async () => {
            const res = await streamV2ChatMessage('conv-eof', 'hi', {
                onTextDelta: d => {
                    deltas += d;
                },
            });
            assert.equal(deltas, 'partial');
            assert.equal(res.sawTerminalEvent, false);
        },
    );

    await stubGlobals(
        {
            document: { cookie: '' },
            fetch: async () =>
                new Response(
                    makeStream(
                        `data: ${JSON.stringify({ type: 'text_delta', delta: 'done' })}\n\n` +
                            `data: ${JSON.stringify({ type: 'turn_completed', final_text: 'done' })}\n\ndata: [DONE]\n\n`,
                        true,
                    ),
                    {
                        status: 200,
                        headers: { 'content-type': 'text/event-stream' },
                    },
                ),
        },
        async () => {
            const res = await streamV2ChatMessage('conv-ok', 'hi', {});
            assert.equal(res.sawTerminalEvent, true);
        },
    );
});

// ---------------------------------------------------------------------------
// Chat Helpers, IME, Interaction Queue & Inspector Rendering
// ---------------------------------------------------------------------------

test('shortenDisplayPath condenses nested and temp paths cleanly', () => {
    assert.equal(shortenDisplayPath(''), '');
    assert.equal(shortenDisplayPath('/a/b/c/src/main.rs'), 'src/main.rs');
    assert.equal(shortenDisplayPath('/var/folders/ab/cd/T/job123/foo/bar.txt'), 'foo/bar.txt');
    assert.equal(shortenDisplayPath('"notes.md"'), 'notes.md');
});

test('formatDisplayError unwraps provider JSON status envelopes cleanly', () => {
    assert.equal(formatDisplayError(''), '');
    assert.equal(
        formatDisplayError('llm error: provider returned status 429: {"error":{"message":"Rate limit reached"}}'),
        'HTTP 429 · Rate limit reached',
    );
    assert.equal(
        formatDisplayError('Request failed 502: {"detail":"Bad gateway upstream"}'),
        'HTTP 502 · Bad gateway upstream',
    );
    assert.equal(formatDisplayError('Simple error message'), 'Simple error message');
});

test('formatToolInlinePreview and formatToolArguments handle paths, commands, and errors', () => {
    assert.equal(
        formatToolInlinePreview({ callId: '1', name: 'read_file', status: 'completed', arguments: { path: '/a/b/App.svelte' } }, ''),
        'App.svelte',
    );
    assert.equal(
        formatToolInlinePreview({ callId: '2', name: 'bash', status: 'failed', arguments: { command: 'ls' } }, 'shell exited with status 127: command not found'),
        'exit 127 · command not found',
    );
    assert.equal(formatToolArguments(undefined), '');
    assert.equal(formatToolArguments({}), '');
    assert.equal(formatToolArguments([]), '');
    assert.equal(formatToolArguments({ path: 'a.ts' }), '{\n  "path": "a.ts"\n}');
});

test('formatPermissionReason localizes known cautious-profile reasons', () => {
    const overwrite = formatPermissionReason(
        { requestId: 'r1', tool: 'write_file', arguments: {}, reason: 'cautious profile requires approval to overwrite existing file via write_file' },
        'en',
    );
    assert.ok(overwrite.includes(localizedToolName('en', 'write_file')));
    const overwriteZh = formatPermissionReason(
        { requestId: 'r1b', tool: 'write_file', arguments: {}, reason: 'cautious profile requires approval to overwrite existing file via write_file' },
        'zh-Hans',
    );
    assert.ok(overwriteZh.includes(localizedToolName('zh-Hans', 'write_file')));
    assert.ok(!overwriteZh.includes('write_file'));
    const fallback = formatPermissionReason(
        { requestId: 'r2', tool: 'bash', arguments: {}, reason: 'Custom policy reason' },
        'en',
    );
    assert.equal(fallback, 'Custom policy reason');
});

test('message helpers handle running tool calls, partial merges, empty assistant messages, and expert reply dedup', () => {
    const msgWithRunning: V2Message = {
        id: 'm1',
        role: 'assistant',
        content: 'partial',
        toolCalls: [
            { callId: 'c1', name: 'read_file', status: 'completed' },
            { callId: 'c2', name: 'bash', status: 'running' },
        ],
    };
    const finalized = markRunningToolCallsFailed(msgWithRunning);
    assert.equal(finalized.toolCalls![0].status, 'completed');
    assert.equal(finalized.toolCalls![1].status, 'failed');

    const merged = mergeCanonicalWithPartialAssistant(
        [{ id: 'u1', role: 'user', content: 'hi' }],
        1,
        msgWithRunning,
        true,
    );
    assert.equal(merged.length, 2);
    assert.equal(merged[1].streaming, false);
    assert.equal(merged[1].toolCalls![1].status, 'failed');

    assert.equal(isEmptyAssistantMessage({ id: 'a1', role: 'assistant', content: '   ' }), true);
    assert.equal(isEmptyAssistantMessage({ id: 'a2', role: 'assistant', content: 'ok' }), false);
    assert.equal(
        shouldShowMessageBody({
            id: 'a3',
            role: 'assistant',
            content: 'Expert answer',
            expertReplies: [{ expertName: 'Architect', content: 'Expert answer' }],
        }),
        false,
    );
    assert.equal(
        shouldShowMessageBody({
            id: 'a4',
            role: 'assistant',
            content: 'Combined synthesis',
            expertReplies: [{ expertName: 'Architect', content: 'Expert answer' }],
        }),
        true,
    );
    assert.equal(
        shouldShowMessageBody({
            id: 'a5',
            role: 'assistant',
            content: '### @Architect\n\nDesign looks solid.\n\n### @Reviewer\n\nAdd edge-case tests.',
            expertReplies: [
                { expertName: 'Architect', content: 'Design looks solid.' },
                { expertName: 'Reviewer', content: 'Add edge-case tests.' },
            ],
        }),
        false,
    );
    assert.equal(
        shouldShowMessageBody({
            id: 'a6',
            role: 'assistant',
            content: '### @Architect\n\nDesign looks solid.\n\nExtra host summary.',
            expertReplies: [
                { expertName: 'Architect', content: 'Design looks solid.' },
            ],
        }),
        true,
    );
});

test('attachment helpers detect text files and encode base64 accurately', () => {
    assert.equal(bytesToBase64(new Uint8Array([72, 101, 108, 108, 111])), 'SGVsbG8=');
    assert.equal(isLikelyTextAttachment({ name: 'notes.md', type: '' } as File), true);
    assert.equal(isLikelyTextAttachment({ name: 'data.json', type: 'application/json' } as File), true);
    assert.equal(isLikelyTextAttachment({ name: 'archive.bin', type: 'application/pdf' } as File), false);
});

test('isImeComposingKeyEvent guards isComposing, keyCode 229, Process, and immediate post-compositionend Enter', () => {
    assert.equal(isImeComposingKeyEvent({ isComposing: true, keyCode: 13, key: 'Enter' }), true);
    assert.equal(isImeComposingKeyEvent({ isComposing: false, keyCode: 229, key: 'Enter' }), true);
    assert.equal(isImeComposingKeyEvent({ isComposing: false, keyCode: 13, key: 'Process' }), true);

    assert.equal(isImeComposingKeyEvent({ isComposing: false, keyCode: 13, key: 'Enter' }, 1000, 1020), true);
    assert.equal(isImeComposingKeyEvent({ isComposing: false, keyCode: 13, key: 'Enter' }, 1000, 1060), false);
    assert.equal(isImeComposingKeyEvent({ isComposing: false, keyCode: 13, key: 'Enter' }, 0, 1060), false);
    assert.equal(isImeComposingKeyEvent({ isComposing: false, keyCode: 65, key: 'a' }, 1000, 1010), false);
});

test('interaction FIFO queue deduplicates by requestId and dequeues strictly by requestId', () => {
    type Item = { requestId: string; label: string };
    let queue: Item[] = [];

    queue = enqueueByRequestId(queue, { requestId: 'req-1', label: 'first' });
    queue = enqueueByRequestId(queue, { requestId: 'req-2', label: 'second' });
    queue = enqueueByRequestId(queue, { requestId: 'req-1', label: 'first-updated' });
    assert.deepEqual(queue, [
        { requestId: 'req-1', label: 'first-updated' },
        { requestId: 'req-2', label: 'second' },
    ]);

    queue = dequeueByRequestId(queue, 'req-999');
    assert.equal(queue.length, 2);

    queue = dequeueByRequestId(queue, 'req-1');
    assert.deepEqual(queue, [{ requestId: 'req-2', label: 'second' }]);

    queue = dequeueByRequestId(queue, 'req-2');
    assert.deepEqual(queue, []);
});

test('attachmentItemKey differentiates duplicate filenames in the same and different messages', () => {
    const k1 = attachmentItemKey('msg-1', 0, 'image.png');
    const k2 = attachmentItemKey('msg-1', 1, 'image.png');
    const k3 = attachmentItemKey('msg-2', 0, 'image.png');
    assert.equal(k1, 'msg-1:0:image.png');
    assert.equal(k2, 'msg-1:1:image.png');
    assert.equal(k3, 'msg-2:0:image.png');
    assert.equal(new Set([k1, k2, k3]).size, 3);
});

test('InspectorBrowserPdfPanel handles duplicate attachment names and blocks javascript: URLs', () => {
    const messages: V2Message[] = [
        {
            id: 'm1',
            role: 'user',
            content: 'check docs',
            createdAtMs: 1,
            attachments: [
                { name: 'report.pdf', mimeType: 'application/pdf', text: 'first pdf excerpt' },
                { name: 'report.pdf', mimeType: 'application/pdf', text: 'second pdf excerpt' },
            ],
        },
        {
            id: 'm2',
            role: 'assistant',
            content: 'browsed',
            createdAtMs: 2,
            toolCalls: [
                {
                    callId: 'tc-xss',
                    name: 'browser_navigate',
                    status: 'completed',
                    arguments: { url: 'javascript:alert(1)' },
                },
                {
                    callId: 'tc-data',
                    name: 'web_fetch',
                    status: 'completed',
                    arguments: { url: 'data:text/html,<script>evil()</script>' },
                },
                {
                    callId: 'tc-safe',
                    name: 'browser_navigate',
                    status: 'completed',
                    arguments: { url: 'https://example.com/guide' },
                },
            ],
        },
    ];

    const html = ['documents', 'browser'].map(section => render(InspectorBrowserPdfPanel, {
        props: { conversationId: 'conv-1', messages, section },
    }).body).join('');

    assert.ok(html.includes('first pdf excerpt'));
    assert.ok(html.includes('second pdf excerpt'));
    assert.ok(!html.includes('javascript:alert(1)'));
    assert.ok(!html.includes('data:text/html'));
    assert.ok(html.includes('href="https://example.com/guide"'));
    assert.ok(!html.includes('allow-same-origin'));
});

test('InspectorArtifactsPanel renders duplicate attachment filenames without collapsing or crashing', () => {
    const messages: V2Message[] = [
        {
            id: 'm1',
            role: 'user',
            content: 'two images',
            createdAtMs: 1,
            attachments: [
                { name: 'image.png', mimeType: 'image/png', dataUrl: 'data:image/png;base64,AAA' },
                { name: 'image.png', mimeType: 'image/png', dataUrl: 'data:image/png;base64,BBB' },
            ],
        },
        {
            id: 'm2',
            role: 'user',
            content: 'third image',
            createdAtMs: 2,
            attachments: [
                { name: 'image.png', mimeType: 'image/png', dataUrl: 'data:image/png;base64,CCC' },
            ],
        },
    ];

    const html = render(InspectorArtifactsPanel, {
        props: { conversationId: 'conv-1', messages },
    }).body;

    assert.ok(html.includes('data:image/png;base64,AAA'));
    assert.ok(html.includes('data:image/png;base64,BBB'));
    assert.ok(html.includes('data:image/png;base64,CCC'));
});

// ---------------------------------------------------------------------------
// Clipboard, Dialog Backdrop, Layout & Workspace Helpers
// ---------------------------------------------------------------------------

test('copyTextToClipboard uses navigator.clipboard.writeText when available', async () => {
    const written: string[] = [];
    await stubGlobals(
        {
            navigator: {
                clipboard: {
                    writeText: async (text: string) => {
                        written.push(text);
                    },
                },
            },
        },
        async () => {
            const ok = await copyTextToClipboard('hello secure');
            assert.equal(ok, true);
            assert.deepEqual(written, ['hello secure']);
        },
    );
});

test('copyTextToClipboard falls back to textarea + execCommand on HTTP LAN and cleans up', async () => {
    const appended: Array<{ host: string; value: string; removed: boolean; selected: boolean; focused: boolean }> = [];
    const commands: string[] = [];
    let modalQueried = false;

    const fakeModal = {
        appendChild(node: Record<string, unknown>) {
            appended.push({
                host: 'dialog:modal',
                value: String(node.value ?? ''),
                removed: false,
                selected: false,
                focused: false,
            });
            node._entry = appended[appended.length - 1];
        },
    };
    const fakeBody = {
        appendChild(node: Record<string, unknown>) {
            appended.push({
                host: 'body',
                value: String(node.value ?? ''),
                removed: false,
                selected: false,
                focused: false,
            });
            node._entry = appended[appended.length - 1];
        },
    };
    const fakeDocument = {
        body: fakeBody,
        activeElement: null,
        querySelector(selector: string) {
            if (selector === 'dialog:modal') {
                modalQueried = true;
                return fakeModal;
            }
            return null;
        },
        createElement(tag: string) {
            assert.equal(tag, 'textarea');
            const el: Record<string, unknown> = {
                value: '',
                tabIndex: 0,
                style: {} as Record<string, string>,
                setAttribute() {},
                focus() {
                    if (el._entry) (el._entry as { focused: boolean }).focused = true;
                },
                select() {
                    if (el._entry) (el._entry as { selected: boolean }).selected = true;
                },
                setSelectionRange() {},
                remove() {
                    if (el._entry) (el._entry as { removed: boolean }).removed = true;
                },
            };
            return el;
        },
        execCommand(cmd: string) {
            commands.push(cmd);
            return cmd === 'copy';
        },
    };

    await stubGlobals({ navigator: {}, document: fakeDocument }, async () => {
        const ok = await copyTextToClipboard('lan-token-123');
        assert.equal(ok, true);
        assert.equal(modalQueried, true);
        assert.deepEqual(commands, ['copy']);
        assert.equal(appended.length, 1);
        assert.equal(appended[0].host, 'dialog:modal');
        assert.equal(appended[0].value, 'lan-token-123');
        assert.equal(appended[0].focused, true);
        assert.equal(appended[0].selected, true);
        assert.equal(appended[0].removed, true);
    });

    await stubGlobals(
        {
            navigator: {
                clipboard: {
                    writeText: async () => {
                        throw new Error('NotAllowedError');
                    },
                },
            },
            document: fakeDocument,
        },
        async () => {
            const ok = await copyTextToClipboard('fallback-after-reject');
            assert.equal(ok, true);
            assert.equal(appended.length, 2);
            assert.equal(appended[1].value, 'fallback-after-reject');
            assert.equal(appended[1].removed, true);
        },
    );
});

test('copyTextToClipboard returns false when both Clipboard API and execCommand fail', async () => {
    await stubGlobals(
        {
            navigator: {},
            document: {
                body: { appendChild() {} },
                activeElement: null,
                querySelector: () => null,
                createElement: () => ({
                    value: '',
                    tabIndex: 0,
                    style: {},
                    setAttribute() {},
                    focus() {},
                    select() {},
                    setSelectionRange() {},
                    remove() {},
                }),
                execCommand: () => false,
            },
        },
        async () => {
            const ok = await copyTextToClipboard('cannot-copy');
            assert.equal(ok, false);
        },
    );

    await stubGlobals({ navigator: {}, document: undefined }, async () => {
        const ok = await copyTextToClipboard('no-dom');
        assert.equal(ok, false);
    });
});

test('dialog backdrop guard ignores inner padding clicks and outward text-selection drags', () => {
    const dialog = { id: 'modal' };
    const child = { id: 'input' };
    const rect: DialogRect = { left: 100, right: 500, top: 80, bottom: 480 };
    const guard = createDialogBackdropGuard(dialog);

    assert.equal(isPointOutsideRect(112, 92, rect), false);
    guard.onPointerDown({ target: dialog, clientX: 112, clientY: 92, button: 0 }, rect);
    assert.equal(guard.onClick({ target: dialog, clientX: 112, clientY: 92, button: 0 }, rect), false);

    guard.onPointerDown({ target: child, clientX: 250, clientY: 200, button: 0 }, rect);
    assert.equal(guard.onClick({ target: dialog, clientX: 20, clientY: 20, button: 0 }, rect), false);

    guard.onPointerDown({ target: dialog, clientX: 495, clientY: 200, button: 0 }, rect);
    assert.equal(guard.onClick({ target: dialog, clientX: 540, clientY: 200, button: 0 }, rect), false);

    guard.onPointerDown({ target: dialog, clientX: 20, clientY: 20, button: 0 }, rect);
    assert.equal(guard.onClick({ target: dialog, clientX: 120, clientY: 120, button: 0 }, rect), false);

    guard.onPointerDown({ target: dialog, clientX: 20, clientY: 20, button: 2 }, rect);
    assert.equal(guard.onClick({ target: dialog, clientX: 20, clientY: 20, button: 2 }, rect), false);

    assert.equal(isPointOutsideRect(20, 20, rect), true);
    guard.onPointerDown({ target: dialog, clientX: 20, clientY: 20, button: 0 }, rect);
    assert.equal(guard.onClick({ target: dialog, clientX: 20, clientY: 20, button: 0 }, rect), true);

    assert.equal(guard.onClick({ target: dialog, clientX: 20, clientY: 20, button: 0 }, rect), false);
});

test('dialogBackdropDismiss action wires listeners, updates handler, and removes listeners on destroy', () => {
    const listeners = new Map<string, Set<(event: unknown) => void>>();
    const rect: DialogRect = { left: 100, right: 400, top: 100, bottom: 400 };
    const fakeDialog = {
        getBoundingClientRect: () => rect,
        addEventListener(type: string, fn: (event: unknown) => void) {
            if (!listeners.has(type)) listeners.set(type, new Set());
            listeners.get(type)!.add(fn);
        },
        removeEventListener(type: string, fn: (event: unknown) => void) {
            listeners.get(type)?.delete(fn);
        },
    };
    const emit = (type: string, event: unknown) => {
        for (const fn of listeners.get(type) ?? []) fn(event);
    };

    const calls: string[] = [];
    const action = dialogBackdropDismiss(fakeDialog as unknown as HTMLDialogElement, () => {
        calls.push('first');
    });

    emit('pointerdown', { target: fakeDialog, clientX: 110, clientY: 110, button: 0 });
    emit('click', { target: fakeDialog, clientX: 110, clientY: 110, button: 0 });
    assert.deepEqual([...calls], []);

    emit('pointerdown', { target: fakeDialog, clientX: 10, clientY: 10, button: 0 });
    emit('click', { target: fakeDialog, clientX: 10, clientY: 10, button: 0 });
    assert.deepEqual([...calls], ['first']);

    action.update(() => {
        calls.push('second');
    });
    emit('pointerdown', { target: fakeDialog, clientX: 450, clientY: 10, button: 0 });
    emit('click', { target: fakeDialog, clientX: 450, clientY: 10, button: 0 });
    assert.deepEqual([...calls], ['first', 'second']);

    emit('pointerdown', { target: fakeDialog, clientX: 10, clientY: 10, button: 0 });
    emit('pointercancel', {});
    emit('click', { target: fakeDialog, clientX: 10, clientY: 10, button: 0 });
    assert.deepEqual([...calls], ['first', 'second']);

    action.destroy();
    for (const set of listeners.values()) {
        assert.equal(set.size, 0);
    }
});

test('composer height is clamped', () => {
    assert.equal(composerHeightFor(10), 44);
    assert.equal(composerHeightFor(100), 100);
    assert.equal(composerHeightFor(900), 220);
    assert.equal(composerHeightFor(NaN), 44);
});

test('inspector overlays up to 1080px', () => {
    assert.equal(inspectorUsesOverlay(761), true);
    assert.equal(inspectorUsesOverlay(1080), true);
    assert.equal(inspectorUsesOverlay(1081), false);
});

test('trapFocusTarget wraps focus', () => {
    const l = ['a', 'b', 'c'];
    assert.equal(trapFocusTarget(l, 'c', false), 'a');
    assert.equal(trapFocusTarget(l, 'a', true), 'c');
    assert.equal(trapFocusTarget(l, 'b', false), null);
    assert.equal(trapFocusTarget(l, null, false), 'a');
    assert.equal(trapFocusTarget([], null, false), null);
});

test('dataSources supports localFolder and directory kinds', () => {
    assert.ok(sourceKinds.includes('localFolder'));
    assert.ok(sourceKinds.includes('directory'));
    const folder = sourcePayload({
        name: 'Team Docs',
        kind: 'localFolder',
        location: '~/Documents/team',
        accessPolicy: 'conversationOptIn',
        maximumAgeMinutes: '60',
    });
    assert.equal(folder.kind, 'localFolder');
    const dir = sourcePayload({
        name: 'Agent Dir',
        kind: 'directory',
        location: '/tmp/project',
        accessPolicy: 'defaultEnabled',
        maximumAgeMinutes: '30',
    });
    assert.equal(dir.kind, 'directory');
});

test('capabilities builtin and restoredSkill recognize isBuiltIn and built-in', () => {
    assert.equal(builtin({ isBuiltIn: true }), true);
    assert.equal(builtin({ source: 'built-in' }), true);
    const restoredByFlag = restoredSkill({ isBuiltIn: true, content: 'edited', default_content: 'original' });
    assert.equal(restoredByFlag.content, 'original');
    const restoredBySource = restoredSkill({ source: 'built-in', content: 'edited', default_content: 'default' });
    assert.equal(restoredBySource.content, 'default');
});

test('formatPermissionSummary safely renders undefined and non-JSON-serializable argument values (#70)', () => {
    const summary = formatPermissionSummary({
        requestId: 'req-undef-1',
        tool: 'custom_tool',
        arguments: {
            missing: undefined,
            fn: () => 'noop',
            count: 42,
        } as Record<string, unknown>,
    });
    assert.equal(summary.headline, 'custom_tool');
    assert.equal(summary.target, 'missing: undefined · fn: undefined · count: 42');
});

test('deduplicateSeededDelta avoids duplicating replayed live_turn text and reasoning (#65)', () => {
    // 1. Multi-chunk prefix replay followed by fresh suffix
    let seeded = 'Hello world';
    let acc = seeded;
    for (const chunk of ['Hello', ' world', '!']) {
        const res = deduplicateSeededDelta(seeded, chunk);
        seeded = res.remainingSeeded;
        acc += res.append;
    }
    assert.equal(acc, 'Hello world!');
    assert.equal(seeded, '');

    // 2. Single-chunk superset replay
    const superset = deduplicateSeededDelta('Thinking step 1', 'Thinking step 1 -> step 2');
    assert.equal(superset.append, ' -> step 2');
    assert.equal(superset.remainingSeeded, '');

    // 3. Partial suffix/prefix overlap
    const overlap = deduplicateSeededDelta('Hello wor', 'world!');
    assert.equal(overlap.append, 'ld!');
    assert.equal(overlap.remainingSeeded, '');

    // 4. Fresh non-overlapping delta does not drop short coincidental chars
    const fresh = deduplicateSeededDelta('Hello ', ' next');
    assert.equal(fresh.append, ' next');
    assert.equal(fresh.remainingSeeded, '');

    // 5. Empty seeded passes through untouched
    const passthrough = deduplicateSeededDelta('', 'delta');
    assert.equal(passthrough.append, 'delta');
    assert.equal(passthrough.remainingSeeded, '');
});
