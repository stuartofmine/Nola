import { test, after } from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'vite';
import { safeExternalHttpUrl } from './safeUrl.ts';
import { isImeComposingKeyEvent } from './ime.ts';
import {
    attachmentItemKey,
    dequeueByRequestId,
    enqueueByRequestId,
} from './interactionQueue.ts';
import type { V2Message } from './v2Chat.ts';

const server = await createServer({ server: { middlewareMode: true, ws: false }, appType: 'custom' });
after(async () => { await server.close(); });

const { default: InspectorBrowserPdfPanel } = await server.ssrLoadModule('/src/components/InspectorBrowserPdfPanel.svelte');
const { default: InspectorArtifactsPanel } = await server.ssrLoadModule('/src/components/InspectorArtifactsPanel.svelte');
const { render } = await server.ssrLoadModule('svelte/server');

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

test('isImeComposingKeyEvent guards isComposing, keyCode 229, Process, and immediate post-compositionend Enter', () => {
    assert.equal(isImeComposingKeyEvent({ isComposing: true, keyCode: 13, key: 'Enter' }), true);
    assert.equal(isImeComposingKeyEvent({ isComposing: false, keyCode: 229, key: 'Enter' }), true);
    assert.equal(isImeComposingKeyEvent({ isComposing: false, keyCode: 13, key: 'Process' }), true);

    // Immediate Safari post-compositionend Enter (< 50ms)
    assert.equal(isImeComposingKeyEvent({ isComposing: false, keyCode: 13, key: 'Enter' }, 1000, 1020), true);
    // Intentional Enter after composition settled (>= 50ms)
    assert.equal(isImeComposingKeyEvent({ isComposing: false, keyCode: 13, key: 'Enter' }, 1000, 1060), false);
    // Normal non-IME Enter
    assert.equal(isImeComposingKeyEvent({ isComposing: false, keyCode: 13, key: 'Enter' }, 0, 1060), false);
    // Non-Enter key right after compositionend is not blocked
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

    // Dequeue unknown requestId leaves queue intact
    queue = dequeueByRequestId(queue, 'req-999');
    assert.equal(queue.length, 2);

    // Dequeue head advances strictly to next item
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

    const html = render(InspectorBrowserPdfPanel, {
        props: { conversationId: 'conv-1', messages },
    }).body;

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
