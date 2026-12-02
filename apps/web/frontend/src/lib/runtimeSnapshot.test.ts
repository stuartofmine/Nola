// SPDX-License-Identifier: Apache-2.0
import { test, after } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createServer } from 'vite';

const server = await createServer({ server: { middlewareMode: true, ws: false }, appType: 'custom' });
after(async () => { await server.close(); });

const {
    extractPendingInteractionsFromSnapshot,
    normalizeSubagentTaskStatus,
    parseRuntimeSnapshot,
    parseSubagentTask,
    stopV2ConversationTask,
} = await server.ssrLoadModule('/src/lib/v2Chat.ts');
const { ApiError } = await server.ssrLoadModule('/src/lib/api.ts');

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
    assert.deepEqual(extracted.questions, [
        { requestId: 'q-1', question: 'Choose target', options: ['macOS', 'Web'] },
    ]);
    assert.deepEqual(snap.background_tasks, []);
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
    const originalFetch = globalThis.fetch;
    const originalDocument = (globalThis as Record<string, unknown>).document;
    (globalThis as Record<string, unknown>).document = { cookie: 'nola_csrf=test-csrf-token' };
    globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url;
        calls.push({ url, method: init?.method });
        return new Response(JSON.stringify({ error: 'task_not_found' }), {
            status: 404,
            headers: { 'content-type': 'application/json' },
        });
    }) as typeof fetch;

    try {
        await assert.rejects(
            () => stopV2ConversationTask('conv-main', 'bg-task-1'),
            (err: unknown) => err instanceof ApiError && (err as { status?: number }).status === 404,
        );
        assert.equal(calls.length, 1);
        assert.ok(calls[0].url.includes('/tasks/bg-task-1/stop'));
        assert.equal(
            calls.some(c => c.url.includes('/cancel')),
            false,
            'must never call /cancel on main conversation when stopping a background task fails with 404',
        );
    } finally {
        globalThis.fetch = originalFetch;
        if (originalDocument === undefined) {
            delete (globalThis as Record<string, unknown>).document;
        } else {
            (globalThis as Record<string, unknown>).document = originalDocument;
        }
    }
});

test('multi-harness UI contracts in ConversationInspector, Chat, and HarnessPlugins', () => {
    const inspector = readFileSync(new URL('../components/ConversationInspector.svelte', import.meta.url), 'utf8');
    assert.ok(inspector.includes("displayedTasks.filter(t => (t.kind ?? '').toLowerCase() !== 'todo')"));
    assert.ok(inspector.includes('let stoppingTaskIds = $state<Set<string>>(new Set())'));
    assert.ok(!inspector.includes('stoppingTaskId ='));
    assert.ok(inspector.includes('isStoppableTask(focusedTask)'));
    assert.ok(inspector.includes('isStoppableTask(child)'));
    assert.ok(inspector.includes('item.activeTool'));
    assert.ok(inspector.includes('item.branch'));
    assert.ok(inspector.includes('item.steps'));

    const chat = readFileSync(new URL('../pages/Chat.svelte', import.meta.url), 'utf8');
    assert.ok(chat.includes('runtimeSnapshot?.background_tasks'));
    assert.ok(chat.includes('data-testid="bg-tasks-pill"'));
    assert.ok(chat.includes("inspectorInitialTab = 'tasks'"));

    const harness = readFileSync(new URL('../components/HarnessPlugins.svelte', import.meta.url), 'utf8');
    assert.ok(harness.includes('type Profile = {runtime:string;'));
    assert.ok(harness.includes('JSON.stringify([profile.runtime, profile.profile, plugin.source])'));
    assert.ok(harness.includes('return `${profile.runtime}::${profile.profile}`;'));
    assert.ok(harness.includes('const RUNTIME_LABELS: Record<string, string>'));
});
