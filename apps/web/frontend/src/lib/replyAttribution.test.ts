import test from 'node:test';
import assert from 'node:assert/strict';
import {
    formatBackendDisplayName,
    parseReplyAttribution,
    resolveReplyAttribution,
} from './replyAttribution.ts';

test('formatBackendDisplayName maps known external backends and preserves custom names', () => {
    assert.equal(formatBackendDisplayName('codex'), 'Codex');
    assert.equal(formatBackendDisplayName('CODEX'), 'Codex');
    assert.equal(formatBackendDisplayName('antigravity'), 'Antigravity');
    assert.equal(formatBackendDisplayName('claude_code'), 'Claude Code');
    assert.equal(formatBackendDisplayName('claude-code'), 'Claude Code');
    assert.equal(formatBackendDisplayName('opencode'), 'OpenCode');
    assert.equal(formatBackendDisplayName('custom_runner', 'My Custom Runner'), 'My Custom Runner');
    assert.equal(formatBackendDisplayName('custom_runner'), 'custom_runner');
    assert.equal(formatBackendDisplayName(''), null);
});

test('resolveReplyAttribution reads canonical snake_case and camelCase reply_attribution across all 4 kinds', () => {
    const nola = resolveReplyAttribution({
        reply_attribution: {
            kind: 'nola',
            model_id: 'gpt-5',
        },
    });
    assert.deepEqual(nola, {
        kind: 'nola',
        expert_id: null,
        expert_name: null,
        backend_id: null,
        backend_name: null,
        model_id: 'gpt-5',
    });

    const expert = resolveReplyAttribution({
        reply_attribution: {
            kind: 'expert',
            expert_id: 'exp-1',
            expert_name: 'Architect',
            model_id: 'claude-sonnet-4-6',
        },
    });
    assert.deepEqual(expert, {
        kind: 'expert',
        expert_id: 'exp-1',
        expert_name: 'Architect',
        backend_id: null,
        backend_name: null,
        model_id: 'claude-sonnet-4-6',
    });

    const external = resolveReplyAttribution({
        replyAttribution: {
            kind: 'external_agent',
            backend_id: 'claude_code',
            model_id: 'claude-opus-4-6',
        },
    });
    assert.deepEqual(external, {
        kind: 'external_agent',
        expert_id: null,
        expert_name: null,
        backend_id: 'claude_code',
        backend_name: 'Claude Code',
        model_id: 'claude-opus-4-6',
    });

    const hybrid = resolveReplyAttribution({
        reply_attribution: {
            kind: 'expert_via_external',
            expert_id: 'exp-2',
            expert_name: 'Reviewer',
            backend_id: 'codex',
            backend_name: 'codex',
            model_id: 'o3',
        },
    });
    assert.deepEqual(hybrid, {
        kind: 'expert_via_external',
        expert_id: 'exp-2',
        expert_name: 'Reviewer',
        backend_id: 'codex',
        backend_name: 'Codex',
        model_id: 'o3',
    });
});

test('resolveReplyAttribution derives legacy attribution cleanly when reply_attribution is absent', () => {
    assert.deepEqual(
        resolveReplyAttribution({
            expertId: 'exp-1',
            expertName: 'Security Auditor',
            executionBackend: 'antigravity',
            modelId: 'gemini-2.5-pro',
        }),
        {
            kind: 'expert_via_external',
            expert_id: 'exp-1',
            expert_name: 'Security Auditor',
            backend_id: 'antigravity',
            backend_name: 'Antigravity',
            model_id: 'gemini-2.5-pro',
        },
    );

    assert.deepEqual(
        resolveReplyAttribution({
            expert_name: 'Planner',
            executionBackend: 'nola',
        }),
        {
            kind: 'expert',
            expert_id: null,
            expert_name: 'Planner',
            backend_id: null,
            backend_name: null,
            model_id: null,
        },
    );

    assert.deepEqual(
        resolveReplyAttribution({
            execution_backend: 'opencode',
            model_id: 'qwen-3-coder',
        }),
        {
            kind: 'external_agent',
            expert_id: null,
            expert_name: null,
            backend_id: 'opencode',
            backend_name: 'OpenCode',
            model_id: 'qwen-3-coder',
        },
    );

    assert.deepEqual(
        resolveReplyAttribution({
            executionBackend: 'nola',
        }),
        {
            kind: 'nola',
            expert_id: null,
            expert_name: null,
            backend_id: null,
            backend_name: null,
            model_id: null,
        },
    );

    assert.equal(resolveReplyAttribution({ executionBackend: 'nola-v2' }).kind, 'nola');
    assert.equal(resolveReplyAttribution({}).kind, 'nola');
    assert.equal(resolveReplyAttribution(null).kind, 'nola');
});

test('parseReplyAttribution ignores invalid kinds and normalizes camelCase fields', () => {
    assert.equal(parseReplyAttribution({ kind: 'unknown_kind' }), undefined);
    assert.equal(parseReplyAttribution(null), undefined);
    assert.deepEqual(
        parseReplyAttribution({
            kind: 'expert_via_external',
            expertId: ' exp-9 ',
            expertName: ' Rust Lead ',
            backendId: ' codex ',
            modelId: ' gpt-5 ',
        }),
        {
            kind: 'expert_via_external',
            expert_id: 'exp-9',
            expert_name: 'Rust Lead',
            backend_id: 'codex',
            backend_name: 'Codex',
            model_id: 'gpt-5',
        },
    );
});
