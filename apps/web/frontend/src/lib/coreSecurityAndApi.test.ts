// SPDX-License-Identifier: Apache-2.0
import { test, after } from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'vite';
import { locale } from './i18n.ts';
import type { Locale } from './i18n.ts';
import { safeExternalHttpUrl } from './safeUrl.ts';
import {
    agentAccessSnapshot,
    agentAccessReceipt,
    agentAccessDraft,
    agentAccessDirty,
    agentAccessPatch,
    knownPermissionProfile,
    requiresAllowAllConfirmation,
    permissionProfiles,
} from './agentAccessSettings.ts';
import {
    credentialSnapshot,
    credentialRequest,
    credentialPath,
    isValidCredentialToken,
} from './endpointCredentials.ts';
import {
    StreamingMarkdownCache,
    highlightCode,
    isInlineReferenceLink,
    markdownHref,
    parseMarkdown,
    renderMathExpression,
} from './markdown.ts';
import {
    canSelectProfile,
    executionParameterValidationError,
    groupedProfiles,
    metadataChanges,
    metadataDraft,
    parameterChanges,
    reasoningChanges,
    reasoningDraft,
    reasoningExecutionValidationError,
    reasoningOptions,
    reasoningValidationError,
} from './modelProfiles.ts';
import type { ModelExecutionCapabilities, ReasoningConfiguration, RemoteProfile } from './modelProfiles.ts';
import {
    endpointDirty,
    endpointRequest,
    endpointSnapshot,
    endpointValidationError,
} from './modelEndpoints.ts';
import {
    automationApprovalRequest,
    automationCanEdit,
    automationCanRun,
    automationCapabilities,
    automationCreateRequest,
    automationEditDraft,
    automationEditRequest,
    automationExecutionSpec,
    automationHistoryLink,
    automationRunConversationLink,
    automationRunIntent,
    automationRunResponse,
    automationScript,
    automationWeekday,
    isAbsoluteWorkspaceRoot,
    newAutomationDraft,
    parseAutomations,
    parseAutomationSkills,
    parseStoredAutomationRunIntent,
    sameAutomationRevision,
} from './automations.ts';
import type { Automation } from './automations.ts';

const server = await createServer({ server: { middlewareMode: true, ws: false }, appType: 'custom' });
after(async () => { await server.close(); });

const { default: Markdown } = await server.ssrLoadModule('/src/components/Markdown.svelte');
const { render } = await server.ssrLoadModule('svelte/server');
const { locale: ssrLocale } = await server.ssrLoadModule('/src/lib/i18n.ts');
const {
    api,
    ApiError,
    csrfToken,
    extractErrorText,
    formatUserError,
    parseCanonicalError,
} = (await server.ssrLoadModule('/src/lib/api.ts')) as typeof import('./api.ts');
const {
    dispatchV2StreamFrame,
    parseRuntimeSnapshot,
    streamV2ChatMessage,
} = (await server.ssrLoadModule('/src/lib/v2Chat.ts')) as typeof import('./v2Chat.ts');

const renderMarkdownHtml = (source: string, language: Locale = 'zh-Hans') => {
    ssrLocale.set(language);
    return render(Markdown, { props: { source } }).body.replace(/<!--.*?-->/gs, '');
};

async function withMockGlobals(
    fetchImpl: typeof fetch,
    run: () => Promise<void>,
): Promise<void> {
    const originalFetch = globalThis.fetch;
    const originalDocument = (globalThis as Record<string, unknown>).document;
    (globalThis as Record<string, unknown>).document = { cookie: 'nola_web_csrf=test-token' };
    globalThis.fetch = fetchImpl;
    try {
        await run();
    } finally {
        globalThis.fetch = originalFetch;
        if (originalDocument === undefined) {
            delete (globalThis as Record<string, unknown>).document;
        } else {
            (globalThis as Record<string, unknown>).document = originalDocument;
        }
    }
}

test('CSRF extraction uses the exact cookie, never the session credential', () => {
    assert.equal(csrfToken('nola_web_session=secret; nola_web_csrf=csrf-value'), 'csrf-value');
    assert.equal(csrfToken('other_nola_web_csrf=wrong'), undefined);
});

test('API client enforces same-origin paths before reading credentials', async () => {
    await assert.rejects(api('https://example.invalid/api/models'), /Invalid API path/);
    await assert.rejects(api('/api/\\example.invalid'), /Invalid API path/);
});

test('API mutations send same-origin credentials and CSRF while reads omit CSRF', async (t) => {
    Object.defineProperty(globalThis, 'document', {
        configurable: true,
        value: { cookie: 'nola_web_session=private; nola_web_csrf=csrf' },
    });
    t.after(() => { Reflect.deleteProperty(globalThis, 'document'); });
    const requests: RequestInit[] = [];
    t.mock.method(globalThis, 'fetch', async (_path: string, options: RequestInit) => {
        requests.push(options);
        return new Response(JSON.stringify({ ok: true }), { headers: { 'Content-Type': 'application/json' } });
    });
    await api('/api/agent/settings', { method: 'POST', body: '{}' });
    await api('/api/local-models');
    assert.equal(requests[0].credentials, 'same-origin');
    assert.equal(new Headers(requests[0].headers).get('X-Nola-CSRF'), 'csrf');
    assert.equal(new Headers(requests[0].headers).get('Content-Type'), 'application/json');
    assert.equal(new Headers(requests[1].headers).get('X-Nola-CSRF'), null);
});

test('API client propagates Accept-Language, Content-Type rules, and ApiError codes', async (t) => {
    Object.defineProperty(globalThis, 'document', { configurable: true, value: { cookie: '' } });
    t.after(() => { Reflect.deleteProperty(globalThis, 'document'); ssrLocale.set('en'); locale.set('en'); });

    const seen: Array<{ lang: string | null; ct: string | null }> = [];
    let fail = false;
    t.mock.method(globalThis, 'fetch', async (_path: string, options: RequestInit) => {
        if (fail) {
            return new Response(JSON.stringify({ error: 'changed', errorCode: 'automation_revision_conflict' }), { status: 409 });
        }
        const headers = new Headers(options.headers);
        seen.push({ lang: headers.get('Accept-Language'), ct: headers.get('Content-Type') });
        return new Response('{}');
    });

    ssrLocale.set('ja');
    const form = new FormData();
    form.set('file', 'content');
    await api('/api/upload', { method: 'POST', body: form });
    ssrLocale.set('de');
    await api('/api/text', { method: 'POST', body: 'hello', headers: { 'Content-Type': 'text/plain' } });
    await api('/api/json', { method: 'POST', body: '{}' });

    assert.deepEqual(seen, [
        { lang: 'ja', ct: null },
        { lang: 'de', ct: 'text/plain' },
        { lang: 'de', ct: 'application/json' },
    ]);

    fail = true;
    await assert.rejects(api('/api/scheduled-actions/1/run-now', { method: 'POST', body: '{}' }), (err: unknown) => {
        assert.ok(err instanceof ApiError);
        assert.equal(err.status, 409);
        assert.equal(err.code, 'automation_revision_conflict');
        return true;
    });
});

test('safeExternalHttpUrl allows only clean http/https URLs and rejects XSS schemes', () => {
    assert.equal(safeExternalHttpUrl('https://example.com/docs?q=1#top'), 'https://example.com/docs?q=1#top');
    assert.equal(safeExternalHttpUrl('  http://127.0.0.1:8080/preview  '), 'http://127.0.0.1:8080/preview');

    for (const unsafe of [
        '',
        '   ',
        null,
        undefined,
        123,
        'javascript:alert(1)',
        'JAVASCRIPT:alert(1)',
        '  javascript:window.__TAURI_INTERNALS__.invoke("open_logs_folder")',
        'data:text/html,<script>alert(1)</script>',
        'vbscript:msgbox(1)',
        'file:///etc/passwd',
        '/api/private',
        '//evil.example/path',
        'https://user:pass@example.com/secret',
        'https://user@example.com/secret',
        'https://example.com/\nnewline',
        'https://example.com/\x00null',
    ]) {
        assert.equal(safeExternalHttpUrl(unsafe), null, `expected null for ${String(unsafe)}`);
    }
});

test('XSS and link safety: dangerous HTML, links, code, and math are escaped or rejected', () => {
    for (const unsafeUrl of [
        'javascript:alert(1)',
        'data:text/html,evil',
        'file:///tmp/main.pdf',
        '/api/private',
        '//evil.test',
        'https://user:secret@example.com',
        'java&#10;script:alert(1)',
        'https://example.com/\npath',
    ]) {
        assert.equal(markdownHref(unsafeUrl), undefined, unsafeUrl);
    }
    assert.equal(markdownHref('https://example.com/?a=1&amp;b=2'), 'https://example.com/?a=1&b=2');

    const rendered = renderMarkdownHtml(
        '<script>alert(1)</script>\n\n[bad](javascript:alert%281%29) [encoded](javascript&#58;alert%281%29) '
        + '![unsafe](javascript:alert%281%29) ![private](/api/private/secret.png) '
        + '![track](https://example.com/pixel) ![local](/api/chat/conversations/c1/resources/r1)\n\n'
        + '<iframe src="https://example.com"></iframe>\n\n'
        + '| Col | Val |\n| --- | --- |\n| `k` | 1 |',
    );
    assert.ok(!/<script|<iframe|href="javascript:|src="javascript:|\/api\/private/i.test(rendered));
    assert.ok(rendered.includes('&lt;script>'));
    assert.ok(rendered.includes('src="/api/chat/conversations/c1/resources/r1"'));
    assert.ok(rendered.includes('rel="noopener noreferrer"'));
    assert.match(rendered, /<table\b/);

    const payload = '<img src=x onerror="alert(1)"> & \'<script>evil()</script>\'';
    for (const lang of ['rust', 'ts', 'python', 'json', 'bash', 'html', 'diff', '']) {
        const out = highlightCode(payload, lang);
        assert.ok(!out.includes('<img') && !out.includes('<script'), `unescaped HTML in ${lang}`);
    }

    const mathXss = renderMathExpression('\\frac{<script>alert(1)</script>}{<img src=x onerror=evil()>}^{"a&b"}');
    assert.ok(!mathXss.includes('<script>') && !mathXss.includes('<img'));
    assert.ok(mathXss.includes('&lt;script&gt;') && mathXss.includes('&amp;'));

    const streamingCache = new StreamingMarkdownCache();
    const sample = '# Title\n\nParagraph **bold** and $E = mc^2$.\n\n```ts\nconst x = 1;\n```';
    for (let i = 1; i <= sample.length; i += 7) {
        assert.deepEqual(streamingCache.update(sample.slice(0, i)).blocks, parseMarkdown(sample.slice(0, i)));
    }
    assert.deepEqual(streamingCache.update(sample).blocks, parseMarkdown(sample));
});

test('StreamingMarkdownCache exposes split stableBlocks/tailBlocks without rebuilding stable array per token (#79)', () => {
    const cache = new StreamingMarkdownCache();
    const base = '# Heading\n\nFirst paragraph.\n\nSecond paragraph.\n\nThird paragraph.\n\nFourth paragraph ';
    const snap1 = cache.update(base);
    assert.ok(snap1.stableBlocks.length >= 2);
    assert.equal(snap1.stableBlocks.length, snap1.stableBlockCount);
    assert.ok(snap1.tailBlocks.length >= 1);
    assert.deepEqual([...snap1.stableBlocks, ...snap1.tailBlocks], snap1.blocks);

    // Appending tokens within the same tail paragraph keeps the exact same stableBlocks reference
    const snap2 = cache.update(base + 'growing');
    assert.strictEqual(snap2.stableBlocks, snap1.stableBlocks);
    assert.equal(snap2.stableTextLength, snap1.stableTextLength);
    assert.ok(snap2.tailText.endsWith('growing'));
    assert.deepEqual([...snap2.stableBlocks, ...snap2.tailBlocks], parseMarkdown(base + 'growing'));
    assert.ok(snap2.text.endsWith('growing'));

    // Stable monotonic block IDs survive prefix freeze without shifting tail block identities
    const tailIdsBeforeFreeze = snap2.tailBlocks.map(b => snap2.blockIdOf(b));
    assert.ok(tailIdsBeforeFreeze.every(id => typeof id === 'string' && id.length > 0));
    const snap3 = cache.update(base + 'growing.\n\nFifth paragraph.\n\nSixth paragraph.');
    assert.ok(snap3.stableBlocks.length > snap2.stableBlocks.length);
    // Earlier tail block that froze into stableBlocks keeps the exact same block ID
    assert.equal(snap3.blockIdOf(snap3.stableBlocks[snap2.stableBlocks.length]), tailIdsBeforeFreeze[0]);
    // Remaining tail blocks keep distinct monotonic IDs that do not collide with frozen blocks
    const allIds = snap3.blocks.map(b => snap3.blockIdOf(b));
    assert.equal(new Set(allIds).size, allIds.length);
});

test('mathInlineExtension bails out early when no closing $ exists before newline (#79)', () => {
    // Unclosed $ on a long line and many single-$ lines should parse in linear time without O(K^2) stalls
    const lines = Array.from({ length: 400 }, (_, i) => `Price item ${i}: $100 and more text without closing dollar`).join('\n');
    const unclosedLongLine = '$' + 'a'.repeat(4000) + ' and no closing dollar on this line\nThen valid $x^2 + y^2$ math.';
    const start = performance.now();
    const parsedLines = parseMarkdown(lines);
    const parsedMixed = parseMarkdown(unclosedLongLine);
    const elapsedMs = performance.now() - start;

    assert.ok(parsedLines.length > 0);
    assert.ok(parsedMixed.length > 0);
    // Ensure valid inline math on the following line still parses properly
    const mixedParagraph = parsedMixed[0];
    assert.equal(mixedParagraph.kind, 'paragraph');
    const hasMathNode = mixedParagraph.children.some(
        node => node.kind === 'math' && node.text === 'x^2 + y^2',
    );
    assert.equal(hasMathNode, true);
    assert.ok(elapsedMs < 1500, `Expected fast linear parse, took ${elapsedMs.toFixed(1)}ms`);
});

test('isInlineReferenceLink matches only compact citation links, not regular web links', () => {
    assert.equal(isInlineReferenceLink('https://example.com', [{ kind: 'text', text: '[1]' }]), true);
    assert.equal(isInlineReferenceLink('https://example.com', [{ kind: 'text', text: '12' }]), true);
    assert.equal(isInlineReferenceLink('https://example.com', [{ kind: 'text', text: '[source]' }]), true);
    assert.equal(isInlineReferenceLink('https://example.com', [{ kind: 'text', text: '[ref 2]' }]), true);

    assert.equal(isInlineReferenceLink('https://example.com', [{ kind: 'text', text: 'Example Documentation' }]), false);
    assert.equal(isInlineReferenceLink('https://example.com/guide', [{ kind: 'text', text: 'https://example.com/guide' }]), false);
    assert.equal(isInlineReferenceLink('https://example.com', [{ kind: 'text', text: 'Read more' }]), false);
    assert.equal(isInlineReferenceLink('/local/path', [{ kind: 'text', text: '[1]' }]), false);
});

test('parseCanonicalError decodes Rust error_detail envelopes, structured error objects, and direct payloads', () => {
    const detail = {
        schema_version: 1,
        code: 'rate_limited',
        category: 'rate_limit',
        retryable: true,
        recovery_action: 'wait_and_retry',
        user_message: 'Too many requests. Please wait a moment and try again.',
        debug_detail: 'upstream 429 from openai',
        retry_after_ms: 3500,
        http_status: 429,
        request_id: 'req-abc-123',
        metadata: { provider: 'openai' },
    };

    const fromEnvelope = parseCanonicalError({
        error: '{"raw_code":429}',
        error_detail: detail,
    });
    assert.deepEqual(fromEnvelope, detail);

    const fromStructuredError = parseCanonicalError(
        {
            error: {
                schema_version: 1,
                code: 'model_not_configured',
                category: 'validation',
                retryable: false,
                recovery_action: 'configure_model',
                user_message: 'Please configure a model before starting a chat.',
            },
        },
        400,
    );
    assert.deepEqual(fromStructuredError, {
        schema_version: 1,
        code: 'model_not_configured',
        category: 'validation',
        retryable: false,
        recovery_action: 'configure_model',
        user_message: 'Please configure a model before starting a chat.',
        http_status: 400,
    });

    assert.equal(parseCanonicalError({ error: { code: 'conversation_busy', message: 'Busy' } }), undefined);
    assert.equal(parseCanonicalError({ category: 'invalid_cat', code: 'x', user_message: 'y' }), undefined);
    assert.equal(parseCanonicalError(null), undefined);
    assert.equal(parseCanonicalError('plain text'), undefined);
});

test('ApiError preserves canonical payload and prefers user_message over raw JSON or HTTP 500', async () => {
    const payload = {
        error: '{"internal":"db_lock_timeout","trace":"sqlite3"}',
        error_detail: {
            schema_version: 1,
            code: 'storage_error',
            category: 'storage',
            retryable: false,
            recovery_action: 'retry',
            user_message: 'Storage is temporarily busy. Please try again.',
            debug_detail: 'SQLITE_BUSY',
            http_status: 500,
        },
    };

    assert.equal(extractErrorText(payload, 'HTTP 500'), 'Storage is temporarily busy. Please try again.');

    await withMockGlobals(
        (async () =>
            new Response(JSON.stringify(payload), {
                status: 500,
                headers: { 'content-type': 'application/json' },
            })) as typeof fetch,
        async () => {
            await assert.rejects(
                () => api('/api/chat/conversations'),
                (err: unknown) => {
                    assert.ok(err instanceof ApiError);
                    assert.equal(err.status, 500);
                    assert.equal(err.code, 'storage_error');
                    assert.equal(err.message, 'Storage is temporarily busy. Please try again.');
                    assert.equal(err.canonical?.category, 'storage');
                    assert.equal(err.canonical?.recovery_action, 'retry');
                    assert.equal(err.canonical?.debug_detail, 'SQLITE_BUSY');
                    return true;
                },
            );

            await assert.rejects(
                () => streamV2ChatMessage('conv-1', 'hello', {}),
                (err: unknown) => {
                    assert.ok(err instanceof ApiError);
                    assert.equal(err.message, 'Storage is temporarily busy. Please try again.');
                    assert.equal(err.canonical?.code, 'storage_error');
                    return true;
                },
            );
        },
    );
});

test('formatUserError extracts canonical user_message and never leaks raw JSON or stack traces', () => {
    const canonicalErr = new ApiError(
        409,
        '{"raw":"conflict"}',
        'conversation_busy',
        {
            schema_version: 1,
            code: 'conversation_busy',
            category: 'conflict',
            retryable: false,
            recovery_action: 'cancel_active_turn',
            user_message: 'A response is already in progress for this conversation.',
            http_status: 409,
        },
    );
    assert.equal(formatUserError(canonicalErr), 'A response is already in progress for this conversation.');
    assert.equal(
        formatUserError({
            error_detail: {
                schema_version: 1,
                code: 'network_timeout',
                category: 'network',
                retryable: true,
                recovery_action: 'check_network',
                user_message: 'The connection timed out.',
            },
        }),
        'The connection timed out.',
    );

    assert.equal(formatUserError('{"code":500,"trace":"internal"}', 'Something went wrong'), 'Something went wrong');
    assert.equal(formatUserError({ opaque: 123, nested: true }, 'Something went wrong'), 'Something went wrong');

    const stackErr = new Error('Connection reset\n    at fetch (http://localhost/app.js:12:4)\n    at main (app.js:40:2)');
    assert.equal(formatUserError(stackErr, 'Fallback'), 'Connection reset');
});

test('extractErrorText, api(), and dispatchV2StreamFrame never produce [object Object] for object errors', async () => {
    assert.equal(extractErrorText({ message: 'Rate limited', code: 'rate_limit' }, 'fallback'), 'Rate limited');
    assert.equal(extractErrorText({ error: { message: 'Nested failure' } }, 'fallback'), 'Nested failure');
    assert.equal(extractErrorText({ reason: 'quota' }, 'fallback'), '{"reason":"quota"}');
    assert.equal(extractErrorText({}, 'HTTP 500'), 'HTTP 500');

    const seenErrors: string[] = [];
    dispatchV2StreamFrame(
        `data: ${JSON.stringify({ type: 'error', error: { message: 'Provider overloaded' } })}`,
        { onError: msg => seenErrors.push(msg) },
        false,
    );
    assert.deepEqual(seenErrors, ['Provider overloaded']);

    await withMockGlobals(
        (async () =>
            new Response(JSON.stringify({ error: { message: 'Conversation busy', code: 'conversation_busy' } }), {
                status: 409,
                headers: { 'content-type': 'application/json' },
            })) as typeof fetch,
        async () => {
            await assert.rejects(
                () => api('/api/chat/conversations/c1/messages', { method: 'POST', body: '{}' }),
                (err: unknown) =>
                    err instanceof ApiError &&
                    err.status === 409 &&
                    err.message === 'Conversation busy' &&
                    err.code === 'conversation_busy',
            );
        },
    );
});

test('parseRuntimeSnapshot decodes last_error_detail and defaults cleanly to null when absent', () => {
    const withoutError = parseRuntimeSnapshot('conv-clean', {
        schema_version: 1,
        conversation_id: 'conv-clean',
        revision: 1,
        phase: 'idle',
        pending_interactions: [],
        control: {
            draft_text: '',
            draft_attachments: [],
            permission_profile: 'cautious',
            plan_mode: false,
            projection_cursor: 0,
            updated_at_ms: 1700000000000,
        },
        updated_at_ms: 1700000000000,
    });
    assert.equal(withoutError.last_error, null);
    assert.equal(withoutError.last_error_detail, null);

    const withError = parseRuntimeSnapshot('conv-failed', {
        schema_version: 1,
        conversation_id: 'conv-failed',
        revision: 2,
        phase: 'failed',
        pending_interactions: [],
        last_error: 'Rate limited',
        last_error_detail: {
            schema_version: 1,
            code: 'rate_limited',
            category: 'rate_limit',
            retryable: true,
            recovery_action: 'wait_and_retry',
            user_message: 'Provider rate limit exceeded. Please wait before retrying.',
            retry_after_ms: 2000,
            http_status: 429,
        },
        control: {
            draft_text: '',
            draft_attachments: [],
            permission_profile: 'cautious',
            plan_mode: false,
            projection_cursor: 0,
            updated_at_ms: 1700000001000,
        },
        updated_at_ms: 1700000001000,
    });
    assert.equal(withError.phase, 'failed');
    assert.equal(withError.last_error_detail?.code, 'rate_limited');
    assert.equal(withError.last_error_detail?.category, 'rate_limit');
    assert.equal(withError.last_error_detail?.recovery_action, 'wait_and_retry');
    assert.equal(
        withError.last_error_detail?.user_message,
        'Provider rate limit exceeded. Please wait before retrying.',
    );
    assert.equal(withError.last_error_detail?.retry_after_ms, 2000);
});

test('dispatchV2StreamFrame prefers canonical error_detail.user_message on SSE error frames', () => {
    const errors: string[] = [];
    dispatchV2StreamFrame(
        `data: ${JSON.stringify({
            type: 'error',
            error: '{"raw_upstream":"502 Bad Gateway"}',
            error_detail: {
                schema_version: 1,
                code: 'upstream_error',
                category: 'upstream',
                retryable: true,
                recovery_action: 'retry',
                user_message: 'The model provider returned an error. Please retry.',
            },
        })}`,
        { onError: msg => errors.push(msg) },
        false,
    );
    dispatchV2StreamFrame(
        `data: ${JSON.stringify({
            type: 'error',
            message: 'Fallback SSE message',
        })}`,
        { onError: msg => errors.push(msg) },
        false,
    );
    assert.deepEqual(errors, [
        'The model provider returned an error. Please retry.',
        'Fallback SSE message',
    ]);
});

test('endpoint credentials validate bounded ASCII tokens, strip secrets, and stay prototype-safe', () => {
    const status = () => ({
        endpointID: 'provider/中文',
        baseURL: 'https://example.com/v1',
        wireProtocol: 'responses',
        expectedRevisions: { model: 3 },
        credentialRevision: 2,
        hasCredential: true,
    });

    for (const token of ['', '   ', 'a b', 'a\nb', 'a\0b', '密钥', 'a'.repeat(8193)]) {
        assert.equal(isValidCredentialToken(token), false);
        assert.throws(() => credentialRequest(status(), 'replace', token), /credential.invalidToken/);
    }
    assert.equal(isValidCredentialToken('sk-fixture_123.+/=:'), true);
    assert.equal(credentialRequest(status(), 'replace', '  key-fixture  ').secret, 'key-fixture');

    const source = { ...status(), secret: 'must-not-retain', unrelated: { secret: 'hidden' } };
    const snapshot = credentialSnapshot(source, source.endpointID);
    source.expectedRevisions.model = 99;
    assert.equal(snapshot.expectedRevisions.model, 3);
    assert.equal('secret' in snapshot, false);
    assert.equal(credentialPath(snapshot.endpointID), '/api/model-endpoints/provider%2F%E4%B8%AD%E6%96%87/credential');

    const cleared = credentialRequest(snapshot, 'clear');
    assert.equal('secret' in cleared, false);
    assert.throws(() => credentialRequest(snapshot, 'clear', 'new-key'));
    assert.throws(() => credentialSnapshot(status(), 'other'));

    const protoSource = { ...status(), expectedRevisions: JSON.parse('{"__proto__":4,"constructor":5}') };
    const protoPayload = credentialRequest(protoSource, 'clear');
    assert.deepEqual(Object.keys(protoPayload.expectedRevisions), ['__proto__', 'constructor']);
    assert.equal(protoPayload.expectedRevisions.__proto__, 4);
});

test('agent access settings enforce canonical fields, sparse patches, and allow_all confirmation', () => {
    const response = () => ({
        permission_profile: 'cautious',
        custom_system_prompt: ' original\n',
        enable_local_dev_tools: false,
        allowed_dirs: ['/tmp/work'],
        bash_prefixes: ['git status'],
        temperature: 0.3,
        skills: [{ name: 'private' }],
        mcp_servers: [],
    });

    const source = response();
    const snapshot = agentAccessSnapshot(source);
    source.allowed_dirs.push('/new');
    assert.deepEqual(snapshot.allowed_dirs, ['/tmp/work']);
    assert.equal('temperature' in snapshot, false);
    assert.equal('skills' in snapshot, false);

    const { bash_prefixes, ...legacy } = response();
    assert.throws(() => agentAccessSnapshot({ ...legacy, bash_allowed_prefixes: bash_prefixes }));
    assert.throws(() => agentAccessSnapshot({ ...legacy, allowed_bash_prefixes: bash_prefixes }));

    const draft = agentAccessDraft(snapshot);
    assert.equal(agentAccessDirty(snapshot, draft), false);
    assert.deepEqual(agentAccessPatch(snapshot, draft), {});

    draft.customSystemPrompt = ' new instructions\n';
    draft.allowedDirs = '/tmp/new\n\n /tmp/second ';
    draft.bashPrefixes = '';
    draft.enableLocalDevTools = true;
    const patch = agentAccessPatch(snapshot, draft);
    assert.deepEqual(patch, {
        custom_system_prompt: ' new instructions\n',
        allowed_dirs: ['/tmp/new', '/tmp/second'],
        shared_root_dirs: ['/tmp/new', '/tmp/second'],
        bash_prefixes: [],
        enable_local_dev_tools: true,
    });

    const receipt = agentAccessReceipt({ ...snapshot, ...patch }, patch);
    assert.deepEqual(receipt, { ...snapshot, ...patch });
    assert.throws(() => agentAccessReceipt({ ...snapshot, ...patch, enable_local_dev_tools: false }, patch));

    // v2 shared_root_dirs + default_workspace_dir + scratch sandbox receipt handling
    const v2Snap = agentAccessSnapshot({
        ...response(),
        shared_root_dirs: ['/Users/demo/Projects'],
        default_workspace_dir: '/Users/demo/Projects/app',
        is_scratch_workspace: false,
    });
    assert.deepEqual(v2Snap.shared_root_dirs, ['/Users/demo/Projects']);
    assert.equal(v2Snap.default_workspace_dir, '/Users/demo/Projects/app');
    const v2Draft = agentAccessDraft(v2Snap);
    assert.equal(v2Draft.defaultWorkspaceDir, '/Users/demo/Projects/app');
    v2Draft.defaultWorkspaceDir = '';
    const clearPatch = agentAccessPatch(v2Snap, v2Draft);
    assert.deepEqual(clearPatch, { default_workspace_dir: '' });
    const scratchReceipt = agentAccessReceipt(
        { ...v2Snap, default_workspace_dir: '/tmp/nola-sandbox', is_scratch_workspace: true },
        clearPatch,
    );
    assert.equal(scratchReceipt.is_scratch_workspace, true);

    for (const unknown of ['', 'moderate', 'ALLOW_ALL', 'future_mode']) {
        const unknownSnap = agentAccessSnapshot({ ...response(), permission_profile: unknown });
        assert.equal(knownPermissionProfile(unknown), false);
        assert.throws(() => agentAccessPatch(unknownSnap, agentAccessDraft(unknownSnap)), /agentAccess.unknownProfile/);
    }

    assert.deepEqual([...permissionProfiles], ['workspace_auto', 'cautious', 'allow_all']);
    assert.equal(knownPermissionProfile('workspace_auto'), true);
    for (const profile of permissionProfiles) {
        const nextDraft = { ...agentAccessDraft(snapshot), permissionProfile: profile };
        assert.equal(requiresAllowAllConfirmation(snapshot, nextDraft), profile === 'allow_all');
    }
    const alreadyAllowed = { ...snapshot, permission_profile: 'allow_all' };
    assert.equal(requiresAllowAllConfirmation(alreadyAllowed, agentAccessDraft(alreadyAllowed)), false);

    for (const invalid of [null, {}, { ...response(), allowed_dirs: [1] }, { ...response(), enable_local_dev_tools: 'false' }]) {
        assert.throws(() => agentAccessSnapshot(invalid), /agentAccess.invalidSnapshot/);
    }
});

test('model profile reasoning validation handles effort, budget, unsupported control, and protocol constraints', () => {
    const baseProfile = { enabled: true, capabilities: ['chat'], endpoint: { enabled: true } } as RemoteProfile;
    assert.equal(canSelectProfile(baseProfile), true);
    assert.equal(canSelectProfile({ ...baseProfile, enabled: false }), false);
    assert.equal(canSelectProfile({ ...baseProfile, capabilities: ['retrieval'] }), false);
    assert.equal(canSelectProfile({ ...baseProfile, endpoint: { ...baseProfile.endpoint, enabled: false } }), false);

    const budgetDraft = reasoningDraft({ control: 'budget', budgets: [1024, 2048, 4096], efforts: [], defaultPreference: 'detailed' });
    assert.equal(reasoningValidationError(budgetDraft, 'anthropic', 8192), null);
    assert.deepEqual(reasoningOptions(budgetDraft, 'anthropic', 8192), ['concise', 'balanced', 'detailed']);
    assert.ok(reasoningValidationError(budgetDraft, 'anthropic', 4096));
    assert.ok(reasoningValidationError(budgetDraft, 'responses', 8192));

    const effortDraft = reasoningDraft({ control: 'effort', efforts: ['none', 'low', 'high'], budgets: [], defaultPreference: 'high' });
    for (const protocol of ['responses', 'siwc_responses', 'chat_completions', 'anthropic', 'gemini']) {
        assert.equal(reasoningValidationError(effortDraft, protocol, 16384), null);
        assert.deepEqual(reasoningOptions(effortDraft, protocol), ['none', 'low', 'high']);
    }
    assert.ok(reasoningValidationError(effortDraft, 'unknown', 16384));
    assert.ok(reasoningValidationError({ ...effortDraft, efforts: [] }, 'responses', 16384));

    const noReasoningExec: ModelExecutionCapabilities = {
        toolCalls: true,
        imageInput: false,
        reasoning: false,
        samplingParameters: true,
    };
    const unsupportedReasoning = { control: 'unsupported' } as unknown as ReasoningConfiguration;
    assert.equal(reasoningExecutionValidationError(unsupportedReasoning, noReasoningExec), null);
    assert.equal(reasoningExecutionValidationError({ control: 'automatic' }, noReasoningExec), null);
    assert.equal(reasoningExecutionValidationError(effortDraft, noReasoningExec)?.code, 'modelValidation.executionReasoning');
    assert.equal(reasoningExecutionValidationError(unsupportedReasoning, null)?.code, 'modelValidation.executionDeclaration');
    assert.equal(reasoningDraft(unsupportedReasoning).control, 'automatic');

    const profile: RemoteProfile = {
        id: 'siwc-1',
        displayName: 'SIWC',
        modelName: 'gpt-5',
        revision: 1,
        enabled: true,
        selected: true,
        priority: 50,
        order: 0,
        capabilities: ['chat'],
        endpoint: { id: 'siwc', name: 'ChatGPT', baseURL: 'https://api.openai.com/v1', wireProtocol: 'siwc_responses', enabled: true, order: 0 },
        parameters: { temperature: 0.7, topP: 0.9 },
        reasoning: effortDraft,
        executionCapabilities: { toolCalls: true, imageInput: true, reasoning: true, samplingParameters: true, samplingRequiresNoReasoning: true },
    };
    assert.equal(executionParameterValidationError(profile), null);
    assert.equal(executionParameterValidationError({ ...profile, parameters: { ...profile.parameters, seed: 42 } })?.code, 'modelValidation.protocolParameters');
    assert.equal(executionParameterValidationError({ ...profile, executionCapabilities: null })?.code, 'modelValidation.executionDeclaration');

    const metaDraft = metadataDraft(profile);
    metaDraft.displayName = 'Renamed';
    metaDraft.priority = 0;
    assert.deepEqual(metadataChanges(profile, metaDraft), { displayName: 'Renamed', priority: 0 });
    assert.deepEqual(reasoningChanges(effortDraft, reasoningDraft(effortDraft)), {});
    assert.deepEqual(parameterChanges({ temperature: 0.7, seed: 123 }, { temperature: 0, seed: null }), { temperature: 0, seed: null });

    const modelAt = (id: string, endpoint: string, endpointOrder: number, order: number) => ({ id, order, endpoint: { id: endpoint, order: endpointOrder } } as RemoteProfile);
    const groups = groupedProfiles([modelAt('b', 'first', 0, 2), modelAt('c', 'last', 1, 0), modelAt('a', 'first', 0, 1)]);
    assert.deepEqual(groups.map(group => group.models.map(item => item.id)), [['a', 'b'], ['c']]);
});

test('model endpoints snapshot member revisions, reject unsafe URLs, and stay prototype-safe', () => {
    const model = (id: string, endpoint = 'provider/中文'): RemoteProfile => ({
        id,
        revision: 4,
        modelName: id,
        displayName: id,
        enabled: true,
        selected: false,
        priority: 50,
        order: 0,
        endpoint: { id: endpoint, name: '提供商', baseURL: 'https://example.com/v1', wireProtocol: 'responses', enabled: true, order: 0 },
        capabilities: ['chat'],
        parameters: { maxOutputTokens: 16384 },
        reasoning: { control: 'effort', efforts: ['low', 'high'], budgets: [] },
    });

    const snapshot = endpointSnapshot([model('a'), model('b'), model('foreign', 'other')], 'provider/中文');
    const draft = { ...snapshot.draft, name: ' 新名称 ', enabled: false };
    assert.equal(endpointDirty(snapshot, draft), true);
    assert.deepEqual(endpointRequest(snapshot, draft), {
        expectedRevisions: { a: 4, b: 4 },
        name: '新名称',
        baseURL: 'https://example.com/v1',
        wireProtocol: 'responses',
        enabled: false,
    });

    for (const baseURL of ['file:///tmp/test', 'javascript:alert(1)', 'https://user:secret@example.com', 'https://example.com/#frag', 'invalid']) {
        assert.ok(endpointValidationError(snapshot, { ...snapshot.draft, baseURL }), baseURL);
    }
    assert.ok(endpointValidationError(snapshot, { ...snapshot.draft, wireProtocol: 'unknown' }));
    assert.throws(() => endpointSnapshot([model('a')], 'missing'));

    const protoSnap = endpointSnapshot([model('__proto__'), model('constructor')], 'provider/中文');
    const protoPayload = JSON.parse(JSON.stringify(endpointRequest(protoSnap, protoSnap.draft)));
    assert.equal(protoPayload.expectedRevisions.__proto__, 4);
    assert.equal(protoPayload.expectedRevisions.constructor, 4);
});

test('automations enforce canonical format, explicit authority, revision binding, and fail-closed states', () => {
    const action: Automation = {
        id: 'a /?#',
        name: '私有任务',
        url: '/tmp/task',
        format: 'script',
        userPrompt: JSON.stringify({ kind: 'script_automation', runtime: 'bash', script: 'echo one\necho two', cwd: '/tmp/task' }),
        revision: 4,
        frequency: 'daily',
        weekday: null,
        time: '09:00',
        timezone: 'local',
        enabled: false,
        updatedAt: 'now',
        scriptApproved: false,
        scriptCwd: '/tmp/task',
        latestResult: null,
    };

    const agentDraft = { ...newAutomationDraft(), name: 'Review', prompt: 'Review the workspace', workspaceRoot: '/tmp', permissionProfile: 'workspace_auto' };
    const agentBody = automationCreateRequest(agentDraft);
    assert.equal(agentBody.format, 'agent');
    assert.equal(agentBody.script, undefined);
    assert.equal(automationCanRun({ ...action, format: 'agent', enabled: true }), true);
    assert.deepEqual(
        automationExecutionSpec({ ...action, executionSpec: agentBody.executionSpec }),
        { prompt: 'Review the workspace', root: '/tmp', permission: 'workspace_auto' },
    );

    const scriptDraft = { ...newAutomationDraft(), workspaceRoot: '/tmp/task', permissionProfile: 'cautious', prompt: 'Inspect', name: ' task ', format: 'script', script: 'echo hi', cwd: '/tmp', frequency: 'weekly', weekday: 7 };
    const created = automationCreateRequest(scriptDraft);
    assert.equal(created.name, 'task');
    assert.equal(created.approved, undefined);

    const owned = { ...action, executionSpec: created.executionSpec };
    const editDraft = automationEditDraft(owned);
    assert.equal(editDraft.script, automationScript(action)!.script);
    assert.equal(automationCanEdit(owned), true);
    assert.equal(automationCanEdit({ ...owned, revision: undefined }), false);
    const editReq = automationEditRequest(owned, { ...editDraft, time: '10:30' });
    assert.equal(editReq.expectedRevision, 4);
    assert.equal((editReq.definition as Record<string, unknown>).time, '10:30');

    for (const root of ['/tmp/work', 'C:\\workspace\\project', '\\\\server\\share\\dir']) {
        assert.equal(isAbsoluteWorkspaceRoot(root), true);
    }
    for (const bad of ['', 'relative/path', 'C:relative\\path']) {
        assert.equal(isAbsoluteWorkspaceRoot(bad), false);
    }

    assert.equal(automationWeekday(1, 'en'), 'Sunday');
    assert.equal(automationWeekday(2, 'zh-Hans'), '星期一');
    assert.deepEqual(automationCapabilities(null), { manualRun: false, scheduledDispatch: false, promptAutomations: false });
    assert.equal(automationApprovalRequest(action).expectedRevision, 4);
    assert.equal(sameAutomationRevision(action, { ...action }), true);
    assert.equal(sameAutomationRevision(action, { ...action, revision: 5 }), false);

    assert.equal(automationCanRun(action), false);
    assert.equal(automationCanRun({ ...action, scriptApproved: true }), true);
    assert.equal(automationHistoryLink(action), '/results?sourceId=a%20%2F%3F%23');
    assert.throws(() => parseAutomations({ actions: [action, action] }));

    const skill = { id: 'review', name: 'Review', description: 'Inspect', base_directory: '/private' };
    assert.deepEqual(parseAutomationSkills({ skills: [skill] }), [{ id: 'review', name: 'Review', description: 'Inspect' }]);

    const intent = automationRunIntent(action);
    assert.deepEqual(parseStoredAutomationRunIntent(JSON.stringify(intent), action), { previous: intent, clear: false });
    assert.deepEqual(parseStoredAutomationRunIntent(JSON.stringify(intent), { ...action, revision: 5 }), { clear: true });
    assert.deepEqual(parseStoredAutomationRunIntent('{not-json', action), { clear: true });

    const binding = { occurrence_id: 'occurrence', definition_revision: 4, conversation_id: 'chat /', run_id: 'run ?' };
    assert.equal(automationRunConversationLink({ occurrenceId: 'occurrence', execution: { binding } }, 4), '/chat?conversation=chat%20%2F&run=run%20%3F');
    const receipt = { binding, terminal: { result: { value: { kind: 'answered' } } } };
    assert.deepEqual(automationRunResponse({ occurrenceId: 'occurrence', execution: {}, receipt }, 4), {
        terminal: true,
        message: 'automation.outcome.answered',
    });
});
