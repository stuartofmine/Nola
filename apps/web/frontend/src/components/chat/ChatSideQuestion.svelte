<script lang="ts">
    import { onMount, tick, untrack } from 'svelte';
    import { fade, slide } from 'svelte/transition';
    import { api, conversationActionError } from '../../lib/api';
    import { conversationUrl } from '../../lib/chatConversations';
    import { copyTextToClipboard } from '../../lib/clipboard';
    import { dialogBackdropDismiss } from '../../lib/dialogBackdrop';
    import { isImeComposingKeyEvent } from '../../lib/ime';
    import { locale, t } from '../../lib/i18n';
    import { pushToast } from '../../lib/toast';
    import { relayTransportRevision } from '../../lib/relayTransport';
    import Markdown from '../Markdown.svelte';
    import PrototypeIcon from '../PrototypeIcon.svelte';

    let { id, question, onclose, onpromote }: { id: string; question: string; onclose: () => void; onpromote?: (conversationId: string, title?: string) => void } = $props();
    let dialog: HTMLDialogElement;
    let input = $state<HTMLTextAreaElement>();
    let text = $state(untrack(() => question));
    let answer = $state(''), problem = $state(''), busy = $state(false), promoting = $state(false), copied = $state(false);
    let compositionEnd = 0;
    let copyTimer: ReturnType<typeof setTimeout> | undefined;
    const controller = new AbortController();

    async function copyAnswer() {
        const replyText = answer.trim();
        if (!replyText) return;
        const ok = await copyTextToClipboard(replyText);
        if (!ok) {
            pushToast(t($locale, 'chatPage.copyFailed'), 'error');
            return;
        }
        copied = true;
        clearTimeout(copyTimer);
        copyTimer = setTimeout(() => { copied = false; }, 1600);
    }

    async function promote() {
        const prompt = text.trim(), replyText = answer.trim();
        if (!prompt || !replyText || busy || promoting || controller.signal.aborted) return;
        const transport = relayTransportRevision();
        promoting = true;
        problem = '';
        try {
            const promoted = await api<{ conversation_id: string; title?: string }>(conversationUrl(id) + '/side-question/promote', {
                method: 'POST', signal: controller.signal, body: JSON.stringify({ question: prompt, answer: replyText, locale: $locale }),
            });
            if (controller.signal.aborted || transport !== relayTransportRevision()) return;
            if (!promoted?.conversation_id) {
                problem = t($locale, 'chatConversations.promoteFailed');
                return;
            }
            onclose();
            onpromote?.(promoted.conversation_id, promoted.title);
        } catch (cause) {
            if (controller.signal.aborted) return;
            problem = conversationActionError(cause, t($locale, 'chatConversations.promoteFailed'));
        } finally {
            promoting = false;
        }
    }

    async function ask() {
        const prompt = text.trim();
        if (!prompt || busy || promoting || controller.signal.aborted) return;
        const transport = relayTransportRevision();
        busy = true;
        copied = false;
        problem = '';
        try {
            const reply = await api<{ conversation_id: string; answer: string }>(conversationUrl(id) + '/side-question', {
                method: 'POST', signal: controller.signal, body: JSON.stringify({ question: prompt, locale: $locale }),
            });
            if (controller.signal.aborted || transport !== relayTransportRevision()) return;
            if (reply.conversation_id !== id || typeof reply.answer !== 'string' || !reply.answer.trim()) {
                problem = t($locale, 'chatConversations.invalidResponse');
            } else answer = reply.answer;
        } catch (cause) {
            if (controller.signal.aborted) return;
            problem = conversationActionError(cause, t($locale, 'chatConversations.sideError'));
        } finally {
            busy = false;
            if (problem && !controller.signal.aborted) await tick().then(() => input?.focus());
        }
    }

    onMount(() => {
        const opener = document.activeElement;
        dialog.showModal();
        if (text.trim()) void ask();
        else input?.focus();
        return () => {
            clearTimeout(copyTimer);
            controller.abort();
            dialog.close();
            if (opener instanceof HTMLElement && opener.isConnected && !opener.closest('[inert]')) opener.focus({ preventScroll: true });
        };
    });
</script>

<dialog bind:this={dialog} class="side-question" data-testid="side-question" aria-labelledby="side-question-title"
    use:dialogBackdropDismiss={onclose} oncancel={event => { event.preventDefault(); onclose(); }}>
    <header class="sq-header">
        <span class="sq-icon-badge" aria-hidden="true">
            <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
                <path d="M5 18l-2 3V7a4 4 0 0 1 4-4h10a4 4 0 0 1 4 4v7a4 4 0 0 1-4 4H5Z" />
                <path d="M10 8a2 2 0 1 1 3 1.8c-.7.4-1 1-1 1.7M12 14h.01" />
            </svg>
        </span>
        <div class="sq-title-group">
            <div class="sq-title-row">
                <h2 id="side-question-title">{t($locale, 'chatConversations.sideTitle')}</h2>
                <code class="sq-cmd-pill">/btw</code>
            </div>
            <p class="explain" id="side-question-hint">{t($locale, 'chatConversations.sideHint')}</p>
        </div>
        <button type="button" class="close" aria-label={t($locale, 'chatInspector.close')} onclick={onclose}><PrototypeIcon name="close" size={16} /></button>
    </header>

    <form class="sq-composer" onsubmit={event => { event.preventDefault(); void ask(); }}>
        <textarea bind:this={input} bind:value={text} rows="3" disabled={busy || promoting}
            aria-label={t($locale, 'chatConversations.sideTitle')}
            aria-describedby="side-question-hint" placeholder={t($locale, 'chatConversations.sidePlaceholder')}
            oncompositionend={() => { compositionEnd = Date.now(); }}
            onkeydown={event => {
                if (event.key !== 'Enter' || event.shiftKey || isImeComposingKeyEvent(event, compositionEnd)) return;
                event.preventDefault();
                void ask();
            }}></textarea>
        <div class="sq-composer-bar">
            <span class="sq-kbd-hint">{t($locale, 'chatConversations.sideSubmitHint')}</span>
            <button type="submit" class="primary sq-ask-btn" disabled={busy || promoting || !text.trim()}>
                <span>{t($locale, problem ? 'chatOverview.retry' : 'chatConversations.ask')}</span>
                <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 19V5M5 12l7-7 7 7" /></svg>
            </button>
        </div>
    </form>

    {#if problem}
        <div class="sq-error" role="alert" transition:slide={{ duration: 180 }}>
            <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="10"/><line x1="12" y1="8" x2="12" y2="12"/><line x1="12" y1="16" x2="12.01" y2="16"/></svg>
            <span>{problem}</span>
        </div>
    {/if}

    <div role="status" aria-live="polite">
        {#if busy || answer}
            <section class="sq-answer-card" transition:slide={{ duration: 220 }}>
                <div class="sq-answer-head">
                    <span class="sq-nola-badge" aria-hidden="true">n</span>
                    <span class="sq-nola-name">Nola</span>
                    {#if answer && !busy}
                        <button type="button" class="sq-copy-btn" class:copied data-testid="side-question-copy" transition:fade={{ duration: 140 }} onclick={() => void copyAnswer()}>
                            <PrototypeIcon name="copy" size={13} />
                            <span>{t($locale, copied ? 'chatConversations.copied' : 'chatConversations.copyAnswer')}</span>
                        </button>
                    {/if}
                </div>
                <div class="sq-answer-body" dir="auto">
                    {#if busy}
                        <div class="sq-thinking" transition:fade={{ duration: 140 }}>
                            <p class="loading">{t($locale, 'chatPage.loading')}</p>
                            <div class="sq-shimmer-lines" aria-hidden="true">
                                <span class="sq-shimmer-bar" style="width: 92%"></span>
                                <span class="sq-shimmer-bar" style="width: 78%"></span>
                                <span class="sq-shimmer-bar" style="width: 54%"></span>
                            </div>
                        </div>
                    {:else}
                        <div class="answer" in:fade={{ duration: 180 }}>
                            <Markdown source={answer} prose={true} />
                        </div>
                    {/if}
                </div>
            </section>
        {/if}
    </div>

    <footer class="sq-footer">
        <span class="sq-privacy-note">{t($locale, answer ? 'chatConversations.sideNotSaved' : 'chatConversations.sidePromoteHint')}</span>
        {#if answer && !busy && onpromote}
            <button type="button" class="primary sq-promote-btn" data-testid="side-question-promote" disabled={promoting} transition:fade={{ duration: 160 }} onclick={() => void promote()}>
                <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/><polyline points="15 3 21 3 21 9"/><line x1="10" y1="14" x2="21" y2="3"/></svg>
                <span>{t($locale, promoting ? 'chatConversations.promoting' : 'chatConversations.promoteToConversation')}</span>
            </button>
        {/if}
    </footer>
</dialog>

<style>
    dialog {
        width: min(560px, calc(100vw - 28px));
        max-height: 84dvh;
        padding: 20px 22px 18px;
        color: var(--content);
        background: var(--dialog-bg, var(--surface));
        border: 1px solid var(--border);
        border-radius: 20px;
        box-shadow: var(--shadow-float);
        overflow-y: auto;
    }
    .sq-header { display: flex; align-items: flex-start; gap: 12px; }
    .sq-icon-badge {
        width: 36px; height: 36px; border-radius: 10px; flex: none;
        display: grid; place-items: center;
        color: var(--accent, var(--content));
        background: color-mix(in srgb, var(--accent, var(--content)) 12%, transparent);
    }
    .sq-title-group { min-width: 0; flex: 1; }
    .sq-title-row { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
    h2 { margin: 0; font-size: 16.5px; font-weight: 640; line-height: 1.3; }
    .sq-cmd-pill {
        padding: 2px 8px; border-radius: 999px;
        background: var(--surface-subtle, var(--control-bg));
        border: 1px solid var(--hairline);
        font-family: var(--font-code); font-size: 11.5px; font-weight: 550; color: var(--muted);
    }
    .explain { margin: 4px 0 0; font-size: 13px; line-height: 1.5; color: var(--muted); }
    button.close {
        margin-inline-start: auto; flex: none;
        width: 32px; height: 32px; min-width: 32px; min-height: 32px;
        display: grid; place-items: center; padding: 0;
        border-radius: 50%; border: 1px solid var(--hairline);
        background: transparent; color: var(--muted); box-shadow: none;
    }
    button.close:hover { background: var(--row-hover); color: var(--content); border-color: var(--border); }

    .sq-composer {
        margin-top: 16px; padding: 12px 12px 10px;
        background: var(--input-bg, var(--canvas));
        border: 1px solid var(--border);
        border-radius: 14px;
        display: flex; flex-direction: column; gap: 8px;
        transition: border-color 140ms ease, box-shadow 140ms ease;
    }
    .sq-composer:focus-within {
        border-color: color-mix(in srgb, var(--accent, var(--content)) 55%, var(--border));
        box-shadow: 0 0 0 3px color-mix(in srgb, var(--accent, var(--content)) 12%, transparent);
    }
    textarea {
        width: 100%; resize: none; min-height: 68px; max-height: 28dvh;
        border: 0; outline: none; background: transparent; box-shadow: none;
        font: inherit; font-size: 14.5px; line-height: 1.55; color: var(--content);
        padding: 2px;
    }
    textarea:focus { outline: none; box-shadow: none; }
    .sq-composer-bar { display: flex; align-items: center; justify-content: space-between; gap: 10px; }
    .sq-kbd-hint { font-size: 11.5px; color: var(--muted); }
    .sq-ask-btn {
        display: inline-flex; align-items: center; gap: 6px;
        min-height: 32px; padding: 0 12px; border-radius: 999px;
        font-size: 13px; font-weight: 600;
    }

    .sq-error {
        margin-top: 12px; padding: 10px 12px; border-radius: 11px;
        display: flex; align-items: flex-start; gap: 8px;
        font-size: 13px; line-height: 1.45; color: var(--danger);
        background: color-mix(in srgb, var(--danger) 10%, transparent);
        border: 1px solid color-mix(in srgb, var(--danger) 28%, transparent);
    }
    .sq-error svg { flex: none; margin-top: 2px; }

    .sq-answer-card {
        margin-top: 14px; border-radius: 14px;
        background: var(--panel, var(--surface-subtle));
        border: 1px solid var(--border);
        overflow: hidden;
    }
    .sq-answer-head {
        display: flex; align-items: center; gap: 8px;
        padding: 9px 14px;
        border-bottom: 1px solid var(--hairline);
    }
    .sq-nola-badge {
        width: 20px; height: 20px; border-radius: 50%; flex: none;
        display: grid; place-items: center;
        background: var(--content); color: var(--canvas);
        font-size: 11px; font-weight: 700;
    }
    .sq-nola-name { font-size: 12.5px; font-weight: 600; color: var(--content); }
    .sq-copy-btn {
        margin-inline-start: auto;
        display: inline-flex; align-items: center; gap: 5px;
        min-height: 28px; padding: 0 10px; border-radius: 999px;
        border: 1px solid var(--hairline); background: transparent;
        color: var(--muted); font-size: 12px; font-weight: 500; box-shadow: none;
    }
    .sq-copy-btn:hover { background: var(--row-hover); color: var(--content); border-color: var(--border); }
    .sq-copy-btn.copied { color: var(--success); border-color: color-mix(in srgb, var(--success) 38%, transparent); }
    .sq-answer-body {
        padding: 12px 14px 14px;
        max-height: min(320px, 38dvh);
        overflow-y: auto;
        font-size: 14.5px; line-height: 1.6;
    }
    .loading { margin: 0 0 10px; color: var(--muted); font-size: 13px; }
    .sq-shimmer-lines { display: flex; flex-direction: column; gap: 9px; }
    .sq-shimmer-bar {
        display: block; height: 11px; border-radius: 6px;
        background: linear-gradient(90deg, var(--surface-subtle, var(--control-bg)) 25%, color-mix(in srgb, var(--content) 10%, transparent) 50%, var(--surface-subtle, var(--control-bg)) 75%);
        background-size: 200% 100%;
        animation: sqShimmer 1.35s ease-in-out infinite;
    }
    @keyframes sqShimmer { 0% { background-position: 200% 0; } 100% { background-position: -200% 0; } }

    .sq-footer {
        margin-top: 14px;
        display: flex; align-items: center; justify-content: space-between; gap: 12px; flex-wrap: wrap;
    }
    .sq-privacy-note { font-size: 12px; color: var(--muted); line-height: 1.45; }
    .sq-promote-btn {
        margin-inline-start: auto;
        display: inline-flex; align-items: center; gap: 7px;
        min-height: 36px; padding: 0 14px; border-radius: 999px;
        font-size: 13px; font-weight: 600;
        transition: transform 140ms ease, filter 140ms ease;
    }
    .sq-promote-btn:hover:not(:disabled) { transform: translateY(-1px); }
    .sq-promote-btn:active:not(:disabled) { transform: scale(0.97); }
    dialog[open] { animation: sqDialogIn 200ms cubic-bezier(0.22, 1, 0.36, 1); }
    @keyframes sqDialogIn { from { opacity: 0; transform: translateY(10px) scale(0.98); } to { opacity: 1; transform: translateY(0) scale(1); } }
    @media (prefers-reduced-motion: reduce) {
        .sq-shimmer-bar, dialog[open] { animation: none; }
    }
</style>
