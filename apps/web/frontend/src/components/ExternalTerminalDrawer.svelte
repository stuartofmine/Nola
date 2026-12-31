<script lang="ts">
    import { locale, t } from '../lib/i18n';
    import { onMount, tick } from 'svelte';
    import PrototypeIcon from './PrototypeIcon.svelte';
    import { pollWhileVisible, type VisiblePoll } from '../lib/visiblePoll';
    import { api, formatUserError } from '../lib/api';
    import { copyTextToClipboard } from '../lib/clipboard';
    import { isImeComposingKeyEvent } from '../lib/ime';

    interface ExternalTerminalSnapshot {
        conversation_id: string;
        backend?: string;
        workspace?: string;
        command_preview?: string;
        external_session_id?: string | null;
        mode: string;
        running: boolean;
        exit_code?: number | null;
        screen?: string;
        raw_output?: string;
        pty_session_id?: string | null;
        cols?: number;
        rows?: number;
        seq: number;
    }

    interface Props {
        conversationId: string;
        backend: string;
        workspace?: string;
        onclose: () => void;
    }

    let { conversationId, backend, workspace = '', onclose }: Props = $props();
    let snapshot = $state<ExternalTerminalSnapshot | null>(null);
    let commandInput = $state('');
    let poll: VisiblePoll | undefined;
    let resizeAck: Pick<ExternalTerminalSnapshot, 'pty_session_id' | 'seq' | 'cols' | 'rows'> | undefined;
    let busy = $state(false);
    let starting = $state(false);
    let error = $state('');
    let copied = $state(false);
    let screenEl = $state<HTMLPreElement | null>(null);
    let inputEl = $state<HTMLInputElement | null>(null);
    let compositionEndMs = 0;
    let composing = false;
    let feedbackTimer: ReturnType<typeof setTimeout> | undefined;
    let connectionLost = $state(false);
    let disposed = false;

    const endpoint = $derived('/api/chat/conversations/' + encodeURIComponent(conversationId) + '/external-terminal');
    const isPty = $derived(snapshot?.mode === 'pty' && snapshot.running);
    const terminalId = $derived(isPty ? snapshot?.pty_session_id : null);
    const displayText = $derived(snapshot?.screen || (isPty ? '' : snapshot?.raw_output ?? ''));
    const hasOutput = $derived(displayText.length > 0);
    const statusLabel = $derived(
        isPty
            ? t($locale, 'verifyRuntime.live')
            : snapshot?.running
              ? t($locale, 'verifyRuntime.stream')
              : snapshot?.exit_code !== undefined && snapshot?.exit_code !== null
                ? t($locale, 'verifyRuntime.exit') + ' ' + snapshot.exit_code
                : t($locale, 'verifyRuntime.idle')
    );

    async function apply(next: ExternalTerminalSnapshot) {
        if (next.conversation_id.toLowerCase() !== conversationId.toLowerCase()) return;
        connectionLost = false;
        if (next.backend && next.backend !== backend) {
            snapshot = null;
            return;
        }
        if (next.pty_session_id && next.pty_session_id === snapshot?.pty_session_id && next.seq < snapshot.seq) return;
        if (next.seq === snapshot?.seq && next.mode === snapshot.mode && next.pty_session_id === snapshot.pty_session_id) return;
        const follow = !screenEl || isPty || screenEl.scrollHeight - screenEl.scrollTop - screenEl.clientHeight < 36;
        const wasPty = isPty;
        snapshot = next;
        await tick();
        if (screenEl && !isPty && follow) screenEl.scrollTop = screenEl.scrollHeight;
        if (screenEl && isPty && !wasPty) screenEl.scrollTo(0, 0);
    }

    async function runAction(path: 'input' | 'takeover' | 'stop', body: Record<string, unknown> = {}) {
        if (busy || !conversationId || disposed) return;
        poll?.cancel();
        resizeAck = undefined;
        busy = true;
        error = '';
        try {
            if (path === 'takeover') {
                starting = true;
                await tick();
                if (disposed) return;
                body = { ...body, ...terminalSize(screenEl) };
            }
            const result = await api<ExternalTerminalSnapshot>(endpoint + '/' + path, {
                method: 'POST', body: JSON.stringify(body),
            });
            if (disposed) return;
            if (path === 'input' && body.input === commandInput + '\r') commandInput = '';
            starting = false;
            await apply(result);
            if (isPty) inputEl?.focus({ preventScroll: true });
        } catch (err) {
            if (!disposed) error = formatUserError(err, t($locale, 'verifyRuntime.terminalError'));
        } finally {
            starting = false;
            busy = false;
            // Pick up the CLI's first frame without waiting for an idle timer.
            if (!disposed) poll?.schedule(isPty ? 120 : 900);
        }
    }

    // Use the same content box at takeover and after a resize. The host owns the VT100 grid.
    let metrics: CanvasRenderingContext2D | null = null;
    function terminalSize(element: HTMLPreElement | null) {
        if (!element || !element.clientWidth || !element.clientHeight) return;
        metrics ??= document.createElement('canvas').getContext('2d');
        if (!metrics) return;
        const style = getComputedStyle(element);
        metrics.font = style.fontWeight + ' ' + style.fontSize + ' ' + style.fontFamily;
        const cell = metrics.measureText('M').width;
        const line = parseFloat(style.lineHeight);
        const width = element.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
        const height = element.clientHeight - parseFloat(style.paddingTop) - parseFloat(style.paddingBottom);
        if (!(cell > 0 && line > 0 && width > 0 && height > 0)) return;
        element.style.setProperty('--cell-em', String(cell / parseFloat(style.fontSize)));
        return {
            cols: Math.max(40, Math.min(300, Math.floor(width / cell))),
            rows: Math.max(12, Math.min(120, Math.floor(height / line))),
        };
    }

    $effect(() => {
        const element = screenEl;
        const id = terminalId;
        if (!element || !id) return;
        let active = true;
        let resizing = false;
        let pending = false;
        let nextResize = 0;
        let timer: ReturnType<typeof setTimeout> | undefined;

        // Send the first change immediately. During a drag only the latest size is needed.
        function schedule() {
            if (!active || document.hidden) return;
            pending = true;
            if (!resizing && timer === undefined) {
                timer = setTimeout(resize, Math.max(0, nextResize - performance.now()));
            }
        }

        async function resize() {
            timer = undefined;
            pending = false;
            if (!active || document.hidden || id !== terminalId) return;
            const size = terminalSize(element);
            const current = resizeAck?.pty_session_id === id ? resizeAck : snapshot;
            if (!size || (size.cols === current?.cols && size.rows === current.rows)) return;
            resizing = true;
            poll?.cancel();
            nextResize = performance.now() + 80;
            try {
                const result = await api<ExternalTerminalSnapshot>(endpoint + '/resize', {
                    method: 'POST', body: JSON.stringify(size),
                });
                // A resize acknowledgement can contain the previous frame cut to the new grid.
                // Keep the complete frame until the CLI has had a chance to handle SIGWINCH.
                if (active && id === terminalId && !busy) {
                    const { pty_session_id, seq, cols, rows } = result;
                    if (result.running && pty_session_id === id) resizeAck = { pty_session_id, seq, cols, rows };
                    else await apply(result);
                }
            } catch (err) {
                if (active && id === terminalId) error = formatUserError(err, t($locale, 'verifyRuntime.terminalError'));
            } finally {
                resizing = false;
                if (!disposed && !busy) poll?.schedule(65);
                if (pending) schedule();
            }
        }
        const observer = new ResizeObserver(schedule);
        observer.observe(element);
        document.addEventListener('visibilitychange', schedule);
        document.fonts.addEventListener('loadingdone', schedule);
        return () => {
            active = false;
            clearTimeout(timer);
            observer.disconnect();
            document.removeEventListener('visibilitychange', schedule);
            document.fonts.removeEventListener('loadingdone', schedule);
        };
    });

    function sendLine() {
        if (!isPty || isImeComposingKeyEvent({ isComposing: composing, keyCode: 13, key: 'Enter' }, compositionEndMs)) return;
        void runAction('input', { input: commandInput + '\r' });
    }

    async function copyOutput() {
        if (!displayText) return;
        const success = await copyTextToClipboard(displayText);
        if (disposed) return;
        if (success) {
            copied = true;
            clearTimeout(feedbackTimer);
            feedbackTimer = setTimeout(() => { copied = false; }, 1400);
        } else {
            error = t($locale, 'chatPage.copyFailed');
        }
    }

    onMount(() => {
        poll = pollWhileVisible({
            read: signal => !conversationId || busy ? Promise.resolve(null)
                : api<ExternalTerminalSnapshot>(endpoint, {cache: 'no-store', signal}),
            update(next) {
                if (!next || busy) return;
                const ack = resizeAck;
                resizeAck = undefined;
                if (ack && ack.pty_session_id === next.pty_session_id && ack.seq === next.seq && next.running) {
                    // A program that doesn't redraw on resize must still be shown after one retry.
                    poll?.schedule(110);
                    return;
                }
                void apply(next);
            },
            failed() { connectionLost = true; },
            interval: () => connectionLost ? 5000 : isPty ? 450 : snapshot?.running ? 900 : 2600,
            topics: [], // Terminal output is not announced.
        });
        return () => {
            disposed = true;
            poll?.stop();
            clearTimeout(feedbackTimer);
        };
    });
</script>

<div class="ext-terminal" data-testid="external-terminal-drawer">
    <div class="ext-terminal-header">
        <span class="ext-terminal-title">
            <span class="dot" class:live={isPty} class:running={!isPty && snapshot?.running} class:failed={!snapshot?.running && snapshot?.exit_code !== null && snapshot?.exit_code !== undefined && snapshot.exit_code !== 0}></span>
            <span class="backend-name">{backend}</span>
            <span class="status-pill" class:live={isPty}>{starting ? t($locale, 'settings.loading') : statusLabel}</span>
        </span>
        {#if snapshot?.external_session_id}
            <code class="ext-sid">{snapshot.external_session_id.slice(0, 10)}</code>
        {/if}
        <div class="ext-terminal-actions">
            {#if hasOutput || isPty || starting}
                <button type="button" class="subtle-btn" disabled={!hasOutput} onclick={copyOutput} title={t($locale,'verifyRuntime.copyTerminal')}>
                    {copied ? t($locale, 'verifyRuntime.copied') : t($locale, 'verifyRuntime.copyTerminal')}
                </button>
            {/if}
            {#if isPty || starting}
                <button type="button" class="danger-btn" disabled={busy} onclick={() => runAction('stop')}>{t($locale,'verifyRuntime.stopTerminal')}</button>
            {:else if hasOutput}
                <button type="button" class="primary-btn" disabled={busy} onclick={() => runAction('takeover', { backend, workspace })}>
                    {t($locale,'verifyRuntime.startTerminal')}
                </button>
            {/if}
            <button type="button" class="icon-close" onclick={onclose} aria-label={t($locale,'verifyRuntime.closeTerminal')}><PrototypeIcon name="close" size={15} /></button>
        </div>
    </div>
    {#if connectionLost}
        <div class="ext-terminal-error" role="status">{t($locale, 'verifyRuntime.terminalError')}</div>
    {/if}
    {#if error}
        <div class="ext-terminal-error" role="alert">
            <span>{error}</span>
            <button type="button" onclick={() => { error = ''; }} aria-label={t($locale,'shell.dismiss')}><PrototypeIcon name="close" size={15} /></button>
        </div>
    {/if}
    {#if hasOutput || isPty || starting}
        <pre class="ext-terminal-screen" class:interactive={isPty || starting} bind:this={screenEl}
            aria-busy={starting} data-cols={snapshot?.cols} data-rows={snapshot?.rows}
            style:--cols={snapshot?.cols} style:--rows={snapshot?.rows}><span>{displayText}</span></pre>
    {:else}
        <div class="ext-terminal-empty">
            <div class="empty-icon" aria-hidden="true"><PrototypeIcon name="execution" size={36} /></div>
            <h4>{t($locale,'verifyRuntime.terminal')}</h4>
            <p>{t($locale,'verifyRuntime.terminalHelp')}</p>
            <button type="button" class="primary-btn" disabled={busy} onclick={() => runAction('takeover', { backend, workspace })}>
                <PrototypeIcon name="execution" size={17} />
                {t($locale,'verifyRuntime.startTerminal')}
            </button>
        </div>
    {/if}
    {#if isPty || starting}
        <form class="ext-terminal-input" onsubmit={e => { e.preventDefault(); sendLine(); }}>
            <button type="button" class="keycap" disabled={busy} title={t($locale,'verifyRuntime.enter')} onclick={() => runAction('input', { input: '\r' })}>↵</button>
            {#each [['↑', '\u001b[A'], ['↓', '\u001b[B'], ['Esc', '\u001b'], ['⇥', '\t']] as [label, key] (label)}
                <button type="button" class="keycap" disabled={busy} onclick={() => runAction('input', { input: key })}>{label}</button>
            {/each}
            <button type="button" class="keycap" disabled={busy} title={t($locale,'verifyRuntime.interrupt')} onclick={() => runAction('input', { input: '\u0003' })}>⌃C</button>
            <input
                bind:this={inputEl}
                disabled={starting}
                type="text"
                bind:value={commandInput}
                placeholder={t($locale,'verifyRuntime.terminalInput')}
                autocomplete="off"
                autocapitalize="off"
                spellcheck="false"
                aria-label={t($locale, 'verifyRuntime.terminalInput')}
                oncompositionstart={() => { composing = true; }}
                oncompositionend={() => { composing = false; compositionEndMs = Date.now(); }}
                onkeydown={e => {
                    if (composing || isImeComposingKeyEvent(e, compositionEndMs)) {
                        if (e.key === 'Enter') e.preventDefault();
                        return;
                    }
                    const key = e.key === 'Escape' ? '\u001b'
                        : !commandInput && e.key === 'ArrowUp' ? '\u001b[A'
                        : !commandInput && e.key === 'ArrowDown' ? '\u001b[B' : '';
                    if (key) {
                        e.preventDefault();
                        e.stopPropagation();
                        void runAction('input', { input: key });
                    }
                }}
            />
            <button type="submit" class="primary-btn" disabled={busy}>{t($locale,'verifyRuntime.sendInput')}</button>
        </form>
    {/if}
</div>

<style>
    .ext-terminal { display: flex; flex-direction: column; flex: 1; min-height: min(320px, 42vh); min-width: 0; container-type: inline-size; background: #0e1117; color: #e6edf3; border-radius: var(--panel-radius); overflow: hidden; border: 1px solid var(--border); box-shadow: var(--surface-shadow); }
    .ext-terminal-header { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; padding: 9px 14px; background: var(--surface-elevated); border-bottom: 1px solid var(--hairline); font-size: .8125rem; color: var(--content); }
    .ext-terminal-title { display: inline-flex; align-items: center; gap: 7px; font-family: var(--font-mono, monospace); font-weight: 600; color: var(--content); }
    .dot { width: 8px; height: 8px; border-radius: 999px; background: var(--muted); }
    .dot.live { background: var(--success); box-shadow: 0 0 0 3px color-mix(in srgb, var(--success) 18%, transparent); }
    .dot.running { background: var(--info); }
    .dot.failed { background: var(--danger, #ef4444); }
    .status-pill { font-size: var(--text-micro); font-weight: 550; padding: 2px 8px; border-radius: 999px; background: var(--accent-subtle); color: var(--muted); }
    .status-pill.live { background: color-mix(in srgb, var(--success) 8%, transparent); color: var(--success); }
    .ext-sid { font-size: var(--text-micro); padding: 2px 7px; border-radius: 999px; background: var(--accent-subtle); color: var(--muted); }
    .ext-terminal-actions { margin-inline-start: auto; display: flex; flex-wrap: wrap; justify-content: flex-end; align-items: center; gap: 6px; }
    .subtle-btn, .keycap, .icon-close { padding: 4px 10px; font-size: .8125rem; border-radius: 7px; border: 1px solid var(--border); background: var(--surface); color: var(--content); cursor: pointer; transition: background-color 120ms ease, border-color 120ms ease; }
    .subtle-btn:hover, .keycap:hover, .icon-close:hover { background: var(--composer-pill-hover-bg); }
    .keycap { font-family: var(--font-mono, monospace); font-weight: 600; padding: 4px 8px; min-width: 28px; }
    .primary-btn { padding: 5px 12px; font-size: .8125rem; font-weight: 550; border-radius: 7px; border: 1px solid var(--primary-border); background: var(--primary-bg); color: var(--on-primary-btn); cursor: pointer; }
    .danger-btn { padding: 5px 12px; font-size: .8125rem; font-weight: 550; border-radius: 7px; border: 1px solid var(--danger-border); background: var(--danger-bg); color: var(--danger-button-text, var(--danger)); cursor: pointer; }
    .icon-close { padding: 4px 8px; border-color: transparent; background: transparent; color: var(--muted); }
    .ext-terminal-error { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding: 7px 14px; font-size: .875rem; overflow-wrap: anywhere; background: #30261A; color: #FFCE82; border-bottom: 1px solid #584222; }
    .ext-terminal-error button { background: transparent; border: 0; color: inherit; cursor: pointer; }
    .ext-terminal-screen { flex: 1; color-scheme: dark; margin: 0; padding: 14px; overflow: auto; font-family: var(--font-mono, monospace); font-size: var(--text-caption); line-height: 1.5; white-space: pre-wrap; word-break: break-word; }
    .ext-terminal-empty { flex: 1; display: flex; flex-direction: column; align-items: center; gap: 10px; padding: 28px; min-height: 0; overflow: auto; justify-content: safe center; text-align: center; }
    .ext-terminal-empty .empty-icon { display: inline-flex; color: rgb(255 255 255 / .55); }
    .ext-terminal-empty h4 { margin: 0; font-size: 1rem; font-weight: 600; color: #F5F5F7; }
    .ext-terminal-empty p { margin: 0; max-width: 46ch; font-size: .9375rem; line-height: 1.55; color: #D1D1D6; text-wrap: pretty; }
    .ext-terminal-empty .primary-btn {
        display: inline-flex;
        align-items: center;
        justify-content: center;
        gap: 8px;
        margin-top: 4px;
        padding: 7px 16px;
        min-height: max(36px, var(--control-hit-size));
        font-size: .875rem;
        color: #18181B;
        border: 1px solid transparent;
        border-radius: 999px;
        background: #F5F5F7;
    }
    .ext-terminal-empty .primary-btn:hover:not(:disabled) { background: white; }
    .ext-terminal-empty .primary-btn:active:not(:disabled) { background: #D1D1D6; }
    @media (forced-colors: active) {
        .ext-terminal-empty .primary-btn { border-color: ButtonText; }
    }
    .ext-terminal-input { display: flex; align-items: center; gap: 6px; padding: 9px 12px; background: var(--surface-elevated); border-top: 1px solid var(--hairline); }
    .ext-terminal-input input { flex: 1; min-width: 0; padding: 6px 10px; border-radius: 7px; border: 1px solid var(--border); background: var(--surface); color: var(--content); font-family: var(--font-mono, monospace); font-size: var(--text-caption); }
    .ext-terminal-screen { min-height: 0; min-width: 0; overscroll-behavior: contain; }
    .ext-terminal-screen.interactive { container-type: size; white-space: pre; word-break: normal; font-variant-ligatures: none; }
    /* Fit the previous VT frame while the host and CLI redraw for a narrower viewport. */
    .ext-terminal-screen.interactive > span {
        display: block;
        font-size: min(1em, calc(100cqw / var(--cols, 120) / var(--cell-em, .61)), calc(100cqh / var(--rows, 32) / 1.5));
        line-height: 1.5;
    }
    @container (max-width: 330px) {
        .ext-terminal-screen { padding-inline: 6px; font-size: var(--text-micro); }
    }
    .ext-terminal button:disabled { cursor: wait; opacity: 0.6; }
    @container (max-width: 580px) {
        .ext-sid { display: none; }
        .ext-terminal-input { flex-wrap: wrap; }
        .ext-terminal-input input { flex: 1 1 60%; order: 1; }
        .ext-terminal-input button[type="submit"] { order: 2; }
        .ext-terminal-input .keycap { flex: 1 0 13%; min-height: var(--control-hit-size); }
        .ext-terminal-empty { padding: 14px; }
    }
</style>
