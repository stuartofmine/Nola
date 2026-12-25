<script lang="ts">
    import { locale, t } from '../lib/i18n';
    import { onMount, tick } from 'svelte';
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
    let busy = $state(false);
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
        busy = true;
        error = '';
        try {
            const result = await api<ExternalTerminalSnapshot>(endpoint + '/' + path, {
                method: 'POST', body: JSON.stringify(body),
            });
            if (disposed) return;
            if (path === 'input' && body.input === commandInput + '\r') commandInput = '';
            await apply(result);
            if (isPty) inputEl?.focus({ preventScroll: true });
        } catch (err) {
            if (!disposed) error = formatUserError(err, t($locale, 'verifyRuntime.terminalError'));
        } finally {
            busy = false;
            // Pick up the CLI's first frame without waiting for an idle timer.
            if (!disposed) poll?.schedule(isPty ? 120 : 900);
        }
    }

    // VT100 columns must match the visible monospace grid. Resizing is
    // independent of input, and never cancels an in-flight command.
    $effect(() => {
        const element = screenEl;
        const id = snapshot?.pty_session_id;
        if (!isPty || !element || !id) return;
        let timer: ReturnType<typeof setTimeout> | undefined;
        let active = true;
        const observer = new ResizeObserver(([entry]) => {
            clearTimeout(timer);
            timer = setTimeout(async () => {
                if (!active || document.hidden || id !== snapshot?.pty_session_id) return;
                const style = getComputedStyle(element);
                const ctx = document.createElement('canvas').getContext('2d');
                if (!ctx) return;
                ctx.font = style.fontSize + ' ' + style.fontFamily;
                const cols = Math.max(40, Math.min(300, Math.floor(entry.contentRect.width / ctx.measureText('M').width)));
                const rows = Math.max(12, Math.min(120, Math.floor(entry.contentRect.height / parseFloat(style.lineHeight))));
                if (!Number.isFinite(rows) || (cols === snapshot?.cols && rows === snapshot.rows)) return;
                try {
                    await api(endpoint + '/resize', { method: 'POST', body: JSON.stringify({ cols, rows }) });
                    if (active && !busy) void poll?.refresh(true);
                } catch (err) {
                    if (active) error = formatUserError(err, t($locale, 'verifyRuntime.terminalError'));
                }
            }, 140);
        });
        observer.observe(element);
        return () => {
            active = false;
            clearTimeout(timer);
            observer.disconnect();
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
            update(next) { if (next && !busy) void apply(next); },
            failed() { connectionLost = true; },
            interval: () => connectionLost ? 5000 : isPty ? 450 : snapshot?.running ? 900 : 2600,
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
            <span class="status-pill" class:live={isPty}>{statusLabel}</span>
        </span>
        {#if snapshot?.external_session_id}
            <code class="ext-sid">{snapshot.external_session_id.slice(0, 10)}</code>
        {/if}
        <div class="ext-terminal-actions">
            {#if hasOutput}
                <button type="button" class="subtle-btn" onclick={copyOutput} title={t($locale,'verifyRuntime.copyTerminal')}>
                    {copied ? t($locale, 'verifyRuntime.copied') : t($locale, 'verifyRuntime.copyTerminal')}
                </button>
            {/if}
            {#if isPty}
                <button type="button" class="danger-btn" disabled={busy} onclick={() => runAction('stop')}>{t($locale,'verifyRuntime.stopTerminal')}</button>
            {:else if hasOutput}
                <button type="button" class="primary-btn" disabled={busy} onclick={() => runAction('takeover', { backend, workspace })}>
                    {t($locale,'verifyRuntime.startTerminal')}
                </button>
            {/if}
            <button type="button" class="icon-close" onclick={onclose} aria-label={t($locale,'verifyRuntime.closeTerminal')}>✕</button>
        </div>
    </div>
    {#if connectionLost}
        <div class="ext-terminal-error" role="status">{t($locale, 'verifyRuntime.terminalError')}</div>
    {/if}
    {#if error}
        <div class="ext-terminal-error" role="alert">
            <span>{error}</span>
            <button type="button" onclick={() => { error = ''; }} aria-label={t($locale,'shell.dismiss')}>✕</button>
        </div>
    {/if}
    {#if hasOutput || isPty}
        <pre class="ext-terminal-screen" class:interactive={isPty} bind:this={screenEl}>{displayText}</pre>
    {:else}
        <div class="ext-terminal-empty">
            <div class="empty-icon" aria-hidden="true">&gt;_</div>
            <h4>{t($locale,'verifyRuntime.terminal')}</h4>
            <p>{t($locale,'verifyRuntime.terminalHelp')}</p>
            <button type="button" class="primary-btn" disabled={busy} onclick={() => runAction('takeover', { backend, workspace })}>
                {t($locale,'verifyRuntime.startTerminal')}
            </button>
        </div>
    {/if}
    {#if isPty}
        <form class="ext-terminal-input" onsubmit={e => { e.preventDefault(); sendLine(); }}>
            <button type="button" class="keycap" disabled={busy} title={t($locale,'verifyRuntime.enter')} onclick={() => runAction('input', { input: '\r' })}>↵</button>
            {#each [['↑', '\u001b[A'], ['↓', '\u001b[B'], ['Esc', '\u001b'], ['⇥', '\t']] as [label, key] (label)}
                <button type="button" class="keycap" disabled={busy} onclick={() => runAction('input', { input: key })}>{label}</button>
            {/each}
            <button type="button" class="keycap" disabled={busy} title={t($locale,'verifyRuntime.interrupt')} onclick={() => runAction('input', { input: '\u0003' })}>⌃C</button>
            <input
                bind:this={inputEl}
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
    .ext-terminal { display: flex; flex-direction: column; flex: 1; min-height: min(320px, 42vh); min-width: 0; container-type: inline-size; background: #0e1117; color: #e6edf3; border-radius: 14px; overflow: hidden; border: 1px solid var(--border); box-shadow: var(--shadow-float, 0 8px 24px rgba(0, 0, 0, 0.16)); }
    .ext-terminal-header { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; padding: 9px 14px; background: var(--surface-elevated, #161b22); border-bottom: 1px solid var(--hairline); font-size: 12px; }
    .ext-terminal-title { display: inline-flex; align-items: center; gap: 7px; font-family: var(--font-mono, monospace); font-weight: 600; color: var(--content); }
    .dot { width: 8px; height: 8px; border-radius: 999px; background: var(--muted); }
    .dot.live { background: #22c55e; box-shadow: 0 0 0 3px rgba(34, 197, 94, 0.18); }
    .dot.running { background: var(--brand, #3b82f6); }
    .dot.failed { background: var(--danger, #ef4444); }
    .status-pill { font-size: 10.5px; font-weight: 550; padding: 2px 8px; border-radius: 999px; background: var(--accent-subtle); color: var(--muted); }
    .status-pill.live { background: rgba(34, 197, 94, 0.15); color: #22c55e; }
    .ext-sid { font-size: 10.5px; padding: 2px 7px; border-radius: 999px; background: var(--accent-subtle); color: var(--muted); }
    .ext-terminal-actions { margin-left: auto; display: flex; align-items: center; gap: 6px; }
    .subtle-btn, .keycap, .icon-close { padding: 4px 10px; font-size: 11.5px; border-radius: 7px; border: 1px solid var(--border); background: var(--surface); color: var(--content); cursor: pointer; transition: background-color 120ms ease, border-color 120ms ease; }
    .subtle-btn:hover, .keycap:hover, .icon-close:hover { background: var(--composer-pill-hover-bg); }
    .keycap { font-family: var(--font-mono, monospace); font-weight: 600; padding: 4px 8px; min-width: 28px; }
    .primary-btn { padding: 5px 12px; font-size: 11.5px; font-weight: 550; border-radius: 7px; border: 1px solid var(--primary-border, transparent); background: var(--primary-bg, #2563eb); color: var(--on-primary-btn, #fff); cursor: pointer; }
    .danger-btn { padding: 5px 12px; font-size: 11.5px; font-weight: 550; border-radius: 7px; border: 1px solid rgba(239, 68, 68, 0.35); background: rgba(239, 68, 68, 0.12); color: #ef4444; cursor: pointer; }
    .icon-close { padding: 4px 8px; border-color: transparent; background: transparent; color: var(--muted); }
    .ext-terminal-error { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding: 7px 14px; font-size: 12px; background: rgba(245, 158, 11, 0.14); color: #f59e0b; border-bottom: 1px solid rgba(245, 158, 11, 0.25); }
    .ext-terminal-error button { background: transparent; border: 0; color: inherit; cursor: pointer; }
    .ext-terminal-screen { flex: 1; margin: 0; padding: 14px; overflow: auto; font-family: var(--font-mono, monospace); font-size: 12px; line-height: 1.5; white-space: pre-wrap; word-break: break-word; }
    .ext-terminal-empty { flex: 1; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 10px; padding: 28px; text-align: center; }
    .ext-terminal-empty .empty-icon { font-family: var(--font-mono, monospace); font-size: 26px; font-weight: 300; color: rgba(255, 255, 255, 0.35); }
    .ext-terminal-empty h4 { margin: 0; font-size: 14px; font-weight: 600; color: rgba(255, 255, 255, 0.88); }
    .ext-terminal-empty p { margin: 0; max-width: 360px; font-size: 12px; line-height: 1.5; color: rgba(255, 255, 255, 0.55); }
    .ext-terminal-input { display: flex; align-items: center; gap: 6px; padding: 9px 12px; background: var(--surface-elevated, #161b22); border-top: 1px solid var(--hairline); }
    .ext-terminal-input input { flex: 1; min-width: 0; padding: 6px 10px; border-radius: 7px; border: 1px solid var(--border); background: var(--surface); color: var(--content); font-family: var(--font-mono, monospace); font-size: 12px; }
    .ext-terminal-screen { min-height: 0; min-width: 0; overscroll-behavior: contain; }
    .ext-terminal-screen.interactive { white-space: pre; word-break: normal; }
    .ext-terminal button:disabled { cursor: wait; opacity: 0.6; }
    @container (max-width: 580px) {
        .ext-sid { display: none; }
        .ext-terminal-input { flex-wrap: wrap; }
        .ext-terminal-input input { flex: 1 1 60%; order: 1; }
        .ext-terminal-input button[type="submit"] { order: 2; }
        .ext-terminal-input .keycap { flex: 1 0 13%; min-height: 32px; }
        .ext-terminal-empty { padding: 14px; }
    }
</style>
