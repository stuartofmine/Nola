<script lang="ts">
    import { onDestroy, tick } from 'svelte';
    import { api } from '../lib/api';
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
    let busy = $state(false);
    let error = $state('');
    let copied = $state(false);
    let screenEl = $state<HTMLPreElement | null>(null);
    let inputEl = $state<HTMLInputElement | null>(null);
    let compositionEndMs = 0;
    let timer: ReturnType<typeof setInterval> | null = null;

    const isPty = $derived(snapshot?.mode === 'pty' && snapshot?.running === true);
    const hasOutput = $derived(Boolean(snapshot?.screen?.trim() || snapshot?.raw_output?.trim()));
    const displayText = $derived((snapshot?.screen && snapshot.screen.trim()) || snapshot?.raw_output || '');
    const statusLabel = $derived(
        isPty
            ? 'PTY · Live'
            : snapshot?.running
              ? 'Stream · Running'
              : snapshot?.exit_code !== undefined && snapshot?.exit_code !== null
                ? `Exit ${snapshot.exit_code}`
                : 'Idle'
    );

    async function refresh() {
        if (!conversationId) return;
        try {
            const prevSeq = snapshot?.seq ?? -1;
            const next = await api<ExternalTerminalSnapshot>(
                `/api/chat/conversations/${encodeURIComponent(conversationId)}/external-terminal`
            );
            snapshot = next;
            if (next.seq !== prevSeq) {
                await tick();
                if (screenEl) screenEl.scrollTop = screenEl.scrollHeight;
            }
        } catch {
            // Keep last snapshot on transient poll errors.
        }
    }

    async function runAction(path: string, body: Record<string, unknown> = {}) {
        if (busy || !conversationId) return;
        busy = true;
        error = '';
        try {
            snapshot = await api<ExternalTerminalSnapshot>(
                `/api/chat/conversations/${encodeURIComponent(conversationId)}/external-terminal/${path}`,
                { method: 'POST', body: JSON.stringify(body) }
            );
            await tick();
            if (screenEl) screenEl.scrollTop = screenEl.scrollHeight;
            if (path === 'takeover') inputEl?.focus();
        } catch (err) {
            error = err instanceof Error ? err.message : String(err);
        } finally {
            busy = false;
        }
    }

    function sendLine() {
        const payload = commandInput + '\r';
        commandInput = '';
        void runAction('input', { input: payload });
    }

    async function copyOutput() {
        if (!displayText) return;
        try {
            await navigator.clipboard.writeText(displayText);
            copied = true;
            setTimeout(() => { copied = false; }, 1400);
        } catch {
            // Clipboard unavailable
        }
    }

    $effect(() => {
        conversationId;
        void refresh();
        if (timer) clearInterval(timer);
        timer = setInterval(() => void refresh(), isPty ? 450 : 900);
        return () => {
            if (timer) clearInterval(timer);
            timer = null;
        };
    });

    onDestroy(() => {
        if (timer) clearInterval(timer);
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
            <code class="ext-sid">session:{snapshot.external_session_id.slice(0, 10)}</code>
        {/if}
        <div class="ext-terminal-actions">
            {#if hasOutput}
                <button type="button" class="subtle-btn" onclick={copyOutput} title="Copy output">
                    {copied ? '✓ Copied' : 'Copy'}
                </button>
            {/if}
            {#if isPty}
                <button type="button" class="danger-btn" disabled={busy} onclick={() => runAction('stop')}>Stop PTY</button>
            {:else}
                <button type="button" class="primary-btn" disabled={busy} onclick={() => runAction('takeover', { backend, workspace })}>
                    Takeover PTY
                </button>
            {/if}
            <button type="button" class="icon-close" onclick={onclose} aria-label="Close">✕</button>
        </div>
    </div>
    {#if error}
        <div class="ext-terminal-error" role="alert">
            <span>{error}</span>
            <button type="button" onclick={() => { error = ''; }} aria-label="Dismiss">✕</button>
        </div>
    {/if}
    {#if hasOutput || isPty}
        <pre class="ext-terminal-screen" bind:this={screenEl}>{displayText}</pre>
    {:else}
        <div class="ext-terminal-empty">
            <div class="empty-icon" aria-hidden="true">&gt;_</div>
            <h4>External CLI Terminal</h4>
            <p>Raw stdout/stderr streams here in real time. Take over with an interactive PTY anytime to answer prompts, log in, or debug stalls.</p>
            <button type="button" class="primary-btn" disabled={busy} onclick={() => runAction('takeover', { backend, workspace })}>
                Takeover PTY
            </button>
        </div>
    {/if}
    {#if isPty}
        <form class="ext-terminal-input" onsubmit={e => { e.preventDefault(); sendLine(); }}>
            <button type="button" class="keycap" disabled={busy} title="Enter" onclick={() => runAction('input', { input: '\r' })}>↵</button>
            <button type="button" class="keycap" disabled={busy} title="Confirm y" onclick={() => runAction('input', { input: 'y\r' })}>y</button>
            <button type="button" class="keycap" disabled={busy} title="Decline n" onclick={() => runAction('input', { input: 'n\r' })}>n</button>
            <button type="button" class="keycap" disabled={busy} title="Interrupt" onclick={() => runAction('input', { input: '\u0003' })}>⌃C</button>
            <input
                bind:this={inputEl}
                type="text"
                bind:value={commandInput}
                placeholder="Type command or response and press Enter…"
                oncompositionend={() => { compositionEndMs = Date.now(); }}
                onkeydown={e => {
                    if (e.key === 'Enter' && isImeComposingKeyEvent(e, compositionEndMs)) {
                        e.preventDefault();
                    }
                }}
            />
            <button type="submit" class="primary-btn" disabled={busy}>Send</button>
        </form>
    {/if}
</div>

<style>
    .ext-terminal { display: flex; flex-direction: column; flex: 1; min-height: 320px; background: #0e1117; color: #e6edf3; border-radius: 14px; overflow: hidden; border: 1px solid var(--border); box-shadow: var(--shadow-float, 0 8px 24px rgba(0, 0, 0, 0.16)); }
    .ext-terminal-header { display: flex; align-items: center; gap: 8px; padding: 9px 14px; background: var(--surface-elevated, #161b22); border-bottom: 1px solid var(--hairline); font-size: 12px; }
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
</style>
