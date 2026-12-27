<script lang="ts">
    import { onMount, tick, untrack } from 'svelte';
    import { api, conversationActionError } from '../../lib/api';
    import { conversationUrl } from '../../lib/chatConversations';
    import { dialogBackdropDismiss } from '../../lib/dialogBackdrop';
    import { isImeComposingKeyEvent } from '../../lib/ime';
    import { locale, t } from '../../lib/i18n';
    import { relayTransportRevision } from '../../lib/relayTransport';
    import PrototypeIcon from '../PrototypeIcon.svelte';

    let { id, question, onclose }: { id: string; question: string; onclose: () => void } = $props();
    let dialog: HTMLDialogElement;
    let input = $state<HTMLTextAreaElement>();
    let text = $state(untrack(() => question));
    let answer = $state(''), problem = $state(''), busy = $state(false);
    let compositionEnd = 0;
    const controller = new AbortController();

    async function ask() {
        const prompt = text.trim();
        if (!prompt || busy || controller.signal.aborted) return;
        const transport = relayTransportRevision();
        busy = true;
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
            controller.abort();
            dialog.close();
            if (opener instanceof HTMLElement && opener.isConnected && !opener.closest('[inert]')) opener.focus({ preventScroll: true });
        };
    });
</script>

<dialog bind:this={dialog} class="side-question" data-testid="side-question" aria-labelledby="side-question-title"
    use:dialogBackdropDismiss={onclose} oncancel={event => { event.preventDefault(); onclose(); }}>
    <header>
        <h2 id="side-question-title">{t($locale, 'chatConversations.sideTitle')}</h2>
        <code>/btw</code>
        <button type="button" class="close" aria-label={t($locale, 'chatInspector.close')} onclick={onclose}><PrototypeIcon name="close" size={17} /></button>
    </header>
    <p class="explain" id="side-question-hint">{t($locale, 'chatConversations.sideHint')}</p>
    {#if busy || answer}
        <p class="question" dir="auto">{text.trim()}</p>
    {:else}
        <form onsubmit={event => { event.preventDefault(); void ask(); }}>
            <textarea bind:this={input} bind:value={text} rows="3" aria-label={t($locale, 'chatConversations.sideTitle')}
                aria-describedby="side-question-hint" placeholder={t($locale, 'chatConversations.sidePlaceholder')}
                oncompositionend={() => { compositionEnd = Date.now(); }}
                onkeydown={event => {
                    if (event.key !== 'Enter' || event.shiftKey || isImeComposingKeyEvent(event, compositionEnd)) return;
                    event.preventDefault();
                    void ask();
                }}></textarea>
            {#if problem}<p role="alert">{problem}</p>{/if}
            <button type="submit" class="primary" disabled={!text.trim()}>{t($locale, problem ? 'chatOverview.retry' : 'chatConversations.ask')}</button>
        </form>
    {/if}
    <div role="status" aria-live="polite">
        {#if busy}<p class="loading">{t($locale, 'chatPage.loading')}</p>
        {:else if answer}<p class="answer" dir="auto">{answer}</p>{/if}
    </div>
</dialog>

<style>
    dialog { width: min(520px, calc(100vw - 28px)); max-height: 82dvh; padding: 18px 20px 20px; color: var(--content); background: var(--dialog-bg, var(--panel)); border: 1px solid var(--row-divider); border-radius: 18px; box-shadow: var(--shadow-float); overflow-y: auto; }
    header { display: flex; align-items: center; gap: 10px; }
    h2 { margin: 0; font-size: 17px; font-weight: 620; }
    code { padding: 3px 6px; background: var(--control-bg); border-radius: 6px; font-size: 13px; }
    p { margin: 10px 0 0; line-height: 1.55; overflow-wrap: anywhere; font-size: 15px; white-space: pre-wrap; }
    .explain { margin-top: 4px; font-size: 14px; }
    .question { margin-top: 17px; padding: 9px 12px; background: var(--control-bg); border-radius: 12px; }
    .answer { margin: 14px 2px 0; }
    form { display: grid; gap: 12px; margin-top: 14px; }
    textarea { width: 100%; resize: vertical; min-height: 88px; max-height: 35dvh; font: inherit; font-size: 16px; color: var(--content); background: var(--input-bg); border-radius: var(--field-radius); padding: 10px 12px; }
    button { justify-self: end; min-height: 40px; }
    button.close { margin-inline-start: auto; width: 40px; display: grid; place-items: center; background: transparent; color: inherit; padding: 0; border: none; box-shadow: none; }
    button.close:hover { background: var(--row-hover); }
    [role='alert'] { margin: 0; color: var(--danger); }
    dialog[open], .answer { animation: appear 160ms ease-out; }
    @keyframes appear { from { opacity: 0; transform: translateY(5px); } }
</style>
