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
import type { V2ExpertReply, V2TurnObservation } from './v2Chat.ts';
import type { UiSnapshot } from './generativeUi.ts';

const server = await createServer({ server: { middlewareMode: true, ws: false }, appType: 'custom' });
after(async () => { await server.close(); });

const {
    dispatchV2StreamFrame,
    parseV2ToolCalls,
    sleepWithAbort,
    streamV2ChatMessage,
    streamV2ConversationObserve,
} = (await server.ssrLoadModule('/src/lib/v2Chat.ts')) as typeof import('./v2Chat.ts');
const { api, ApiError, extractErrorText } = (await server.ssrLoadModule('/src/lib/api.ts')) as typeof import('./api.ts');
const { isInlineReferenceLink } = (await server.ssrLoadModule('/src/lib/markdown.ts')) as typeof import('./markdown.ts');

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

    // Case 1: navigator.clipboard is undefined (HTTP LAN)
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

    // Case 2: navigator.clipboard.writeText throws, execCommand succeeds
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

    // 1. Clicking inside the dialog's 24-32px inner padding (target === dialog, coords inside rect) must NOT dismiss.
    assert.equal(isPointOutsideRect(112, 92, rect), false);
    guard.onPointerDown({ target: dialog, clientX: 112, clientY: 92, button: 0 }, rect);
    assert.equal(guard.onClick({ target: dialog, clientX: 112, clientY: 92, button: 0 }, rect), false);

    // 2. Dragging text selection from child inside dialog and releasing outside on backdrop must NOT dismiss.
    guard.onPointerDown({ target: child, clientX: 250, clientY: 200, button: 0 }, rect);
    assert.equal(guard.onClick({ target: dialog, clientX: 20, clientY: 20, button: 0 }, rect), false);

    // 3. Starting inside inner padding and dragging outward onto backdrop must NOT dismiss.
    guard.onPointerDown({ target: dialog, clientX: 495, clientY: 200, button: 0 }, rect);
    assert.equal(guard.onClick({ target: dialog, clientX: 540, clientY: 200, button: 0 }, rect), false);

    // 4. Starting on backdrop and dragging into dialog must NOT dismiss.
    guard.onPointerDown({ target: dialog, clientX: 20, clientY: 20, button: 0 }, rect);
    assert.equal(guard.onClick({ target: dialog, clientX: 120, clientY: 120, button: 0 }, rect), false);

    // 5. Right-click on backdrop must NOT dismiss.
    guard.onPointerDown({ target: dialog, clientX: 20, clientY: 20, button: 2 }, rect);
    assert.equal(guard.onClick({ target: dialog, clientX: 20, clientY: 20, button: 2 }, rect), false);

    // 6. Genuine primary click directly on backdrop outside border box DOES dismiss.
    assert.equal(isPointOutsideRect(20, 20, rect), true);
    guard.onPointerDown({ target: dialog, clientX: 20, clientY: 20, button: 0 }, rect);
    assert.equal(guard.onClick({ target: dialog, clientX: 20, clientY: 20, button: 0 }, rect), true);

    // 7. Subsequent stray click without pointerdown does NOT double-dismiss.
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

    // Click inside padding -> ignored
    emit('pointerdown', { target: fakeDialog, clientX: 110, clientY: 110, button: 0 });
    emit('click', { target: fakeDialog, clientX: 110, clientY: 110, button: 0 });
    assert.deepEqual([...calls], []);

    // Click on backdrop -> fires first handler
    emit('pointerdown', { target: fakeDialog, clientX: 10, clientY: 10, button: 0 });
    emit('click', { target: fakeDialog, clientX: 10, clientY: 10, button: 0 });
    assert.deepEqual([...calls], ['first']);

    // Update handler and trigger backdrop click again
    action.update(() => {
        calls.push('second');
    });
    emit('pointerdown', { target: fakeDialog, clientX: 450, clientY: 10, button: 0 });
    emit('click', { target: fakeDialog, clientX: 450, clientY: 10, button: 0 });
    assert.deepEqual([...calls], ['first', 'second']);

    // Pointer cancel clears pending dismiss
    emit('pointerdown', { target: fakeDialog, clientX: 10, clientY: 10, button: 0 });
    emit('pointercancel', {});
    emit('click', { target: fakeDialog, clientX: 10, clientY: 10, button: 0 });
    assert.deepEqual([...calls], ['first', 'second']);

    // Destroy unsubscribes all listeners
    action.destroy();
    for (const set of listeners.values()) {
        assert.equal(set.size, 0);
    }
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

    // Run multiple sequential sleeps and verify every added listener is removed
    for (let i = 0; i < 5; i++) {
        await sleepWithAbort(1, signal);
    }
    assert.equal(added, 5);
    assert.equal(removed, 5);

    // Abort mid-sleep rejects with AbortError
    const pending = sleepWithAbort(5000, signal);
    controller.abort();
    await assert.rejects(pending, (err: unknown) => err instanceof DOMException && err.name === 'AbortError');

    // Already-aborted signal rejects immediately without adding new listeners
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

    await stubGlobals(
        {
            document: { cookie: '' },
            fetch: async () =>
                new Response(JSON.stringify({ error: { message: 'Conversation busy', code: 'conversation_busy' } }), {
                    status: 409,
                    headers: { 'content-type': 'application/json' },
                }),
        },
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
