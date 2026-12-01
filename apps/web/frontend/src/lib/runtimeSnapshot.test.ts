// SPDX-License-Identifier: Apache-2.0
import { test, after } from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'vite';

const server = await createServer({ server: { middlewareMode: true, ws: false }, appType: 'custom' });
after(async () => { await server.close(); });

const {
    extractPendingInteractionsFromSnapshot,
    parseRuntimeSnapshot,
} = await server.ssrLoadModule('/src/lib/v2Chat.ts');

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
});
