<script lang="ts">
    import { onDestroy } from 'svelte';
    import { errorMessage } from '../lib/api';
    import { locale, t } from '../lib/i18n';
    import { localizedKindLabel, localizedRoleLabel } from '../lib/inspectorLabels';
    import { searchV2ConversationRecall, searchV2Documents, type V2DocumentSearchHit, type V2RecallHit } from '../lib/v2Chat';
    import ChatTextReaderDialog, { type TextReaderSnapshot } from './ChatTextReaderDialog.svelte';

    let { conversationId, onjump }: { conversationId: string; onjump?: () => void } = $props();

    let recallQuery = $state(''), recallHits = $state<V2RecallHit[]>([]), recallLoading = $state(false), recallSearched = $state(false), recallError = $state('');
    let docsQuery = $state(''), docHits = $state<V2DocumentSearchHit[]>([]), docsLoading = $state(false), docsSearched = $state(false), docsError = $state('');
    let readerSnapshot = $state<TextReaderSnapshot | null>(null);
    let disposed = false, recallToken = 0, docsToken = 0;
    let recallController: AbortController | null = null, docsController: AbortController | null = null;

    $effect(() => {
        conversationId;
        recallController?.abort(); recallController = null; recallToken++;
        recallLoading = false; recallHits = []; recallSearched = false; recallError = '';
    });

    onDestroy(() => { disposed = true; recallController?.abort(); docsController?.abort(); });

    async function runRecallSearch() {
        const q = recallQuery.trim();
        if (!q || !conversationId) return;
        recallController?.abort();
        recallController = new AbortController();
        const { signal } = recallController;
        const id = conversationId, token = ++recallToken;
        recallLoading = true; recallError = ''; recallSearched = false;
        try {
            const results = await searchV2ConversationRecall(id, q, signal);
            if (!disposed && !signal.aborted && conversationId === id && recallToken === token) { recallHits = results; recallSearched = true; }
        } catch (cause) {
            if (!disposed && !signal.aborted && conversationId === id && recallToken === token) recallError = errorMessage(cause);
        } finally {
            if (!disposed && recallToken === token) recallLoading = false;
        }
    }

    async function runDocsSearch() {
        const q = docsQuery.trim();
        if (!q) return;
        docsController?.abort();
        docsController = new AbortController();
        const { signal } = docsController;
        const token = ++docsToken;
        docsLoading = true; docsError = ''; docsSearched = false;
        try {
            const results = await searchV2Documents(q, signal);
            if (!disposed && !signal.aborted && docsToken === token) { docHits = results; docsSearched = true; }
        } catch (cause) {
            if (!disposed && !signal.aborted && docsToken === token) docsError = errorMessage(cause);
        } finally {
            if (!disposed && docsToken === token) docsLoading = false;
        }
    }

    function jumpToMessage(messageId: string) {
        if (typeof document === 'undefined' || !messageId) return;
        const escaped = typeof CSS !== 'undefined' && typeof CSS.escape === 'function' ? CSS.escape(messageId) : messageId.replace(/"/g, '\\"');
        const target = document.querySelector<HTMLElement>(`[data-message-id="${escaped}"]`) ?? document.getElementById(`message-${messageId}`);
        if (!target) return;
        target.scrollIntoView({ behavior: 'smooth', block: 'center' });
        target.animate?.([{ boxShadow: '0 0 0 3px var(--info)' }, { boxShadow: '0 0 0 0 transparent' }], { duration: 1500, easing: 'ease-out' });
        onjump?.();
    }
</script>

{#snippet searchStatus(loading: boolean, error: string, searched: boolean, count: number)}
    {#if loading}<p class="search-muted" role="status">{t($locale, 'chatKnowledge.searching')}</p>{/if}
    {#if error}<p class="search-error" role="alert">{error}</p>{/if}
    {#if searched && !count}<p class="search-muted" role="status">{t($locale, 'chatKnowledge.noMatches')}</p>{/if}
{/snippet}

<div class="recall-panel">
    <section class="search-section" aria-label={t($locale, 'chatKnowledge.recall')}>
        <h3>{t($locale, 'chatKnowledge.recall')}</h3>
        <p class="search-muted">{t($locale, 'chatKnowledge.recallHint')}</p>
        <form class="search-form" onsubmit={e => { e.preventDefault(); void runRecallSearch(); }}>
            <input type="search" bind:value={recallQuery} placeholder={t($locale, 'chatKnowledge.search')} aria-label={t($locale, 'chatKnowledge.search')} maxlength="500" />
            <button type="submit" class="primary search-btn" disabled={recallLoading || !recallQuery.trim()}>{t($locale, 'chatKnowledge.search')}</button>
        </form>
        {@render searchStatus(recallLoading, recallError, recallSearched, recallHits.length)}
        {#if recallHits.length}
            <ol class="hit-list">
                {#each recallHits as hit (hit.messageId + ':' + (hit.ordinal ?? 0))}
                    <li>
                        <button type="button" class="hit-card" onclick={() => jumpToMessage(hit.messageId)}>
                            <small>#{hit.ordinal ?? '—'} · {localizedRoleLabel($locale, hit.role)}{hit.timestamp ? ` · ${hit.timestamp}` : ''}</small>
                            <span class="hit-snippet">{hit.snippet}</span>
                        </button>
                    </li>
                {/each}
            </ol>
        {/if}
    </section>

    <section class="search-section" aria-label={t($locale, 'chatInspector.docsSearch')}>
        <h3>{t($locale, 'chatInspector.docsSearch')}</h3>
        <form class="search-form" onsubmit={e => { e.preventDefault(); void runDocsSearch(); }}>
            <input type="search" bind:value={docsQuery} placeholder={t($locale, 'chatInspector.docsSearchPlaceholder')} aria-label={t($locale, 'chatInspector.docsSearchPlaceholder')} maxlength="500" />
            <button type="submit" class="primary search-btn" disabled={docsLoading || !docsQuery.trim()}>{t($locale, 'chatKnowledge.search')}</button>
        </form>
        {@render searchStatus(docsLoading, docsError, docsSearched, docHits.length)}
        {#if docHits.length}
            <ul class="hit-list">
                {#each docHits as hit (hit.kind + ':' + hit.id)}
                    <li class="doc-hit-card">
                        <div class="doc-hit-head">
                            <strong>{hit.title}</strong>
                            <span class="doc-badge">{localizedKindLabel($locale, hit.kind)}</span>
                        </div>
                        {#if hit.path && hit.path !== hit.title}<code class="doc-path">{hit.path}</code>{/if}
                        {#if hit.snippet}
                            <p class="hit-snippet">{hit.snippet.slice(0, 260)}</p>
                            {#if hit.snippet.length > 200}
                                <button type="button" class="reader-btn" onclick={() => (readerSnapshot = { title: hit.title, subtitle: hit.path || localizedKindLabel($locale, hit.kind), text: hit.snippet ?? '' })}>
                                    {t($locale, 'chatPage.openTextReader')}
                                </button>
                            {/if}
                        {/if}
                    </li>
                {/each}
            </ul>
        {/if}
    </section>
</div>

{#if readerSnapshot}
    <ChatTextReaderDialog snapshot={readerSnapshot} onclose={() => (readerSnapshot = null)} />
{/if}

<style>
    .recall-panel, .search-section, .search-form, .hit-list, .hit-card, .doc-hit-card { display: flex; flex-direction: column; }
    .recall-panel { gap: 16px; }
    .search-section, .hit-list { gap: 8px; }
    .search-form, .doc-hit-card { gap: 6px; }
    h3 { margin: 0; font-size: var(--text-caption); font-weight: 600; text-transform: uppercase; letter-spacing: 0.03em; color: var(--muted); }
    .search-form input { width: 100%; padding: 8px 12px; border: 1px solid var(--input-border); border-radius: var(--radius-control); background: var(--input-bg); color: var(--content); font-size: var(--text-caption); }
    .search-btn { min-height: 30px; padding: 4px 14px; font-size: var(--text-caption); border-radius: 999px; align-self: flex-start; }
    .hit-list { list-style: none; margin: 0; padding: 0; }
    .hit-card, .doc-hit-card { padding: 12px 14px; border: 1px solid var(--glass-rim); border-radius: 16px; background: var(--surface); font-size: var(--text-caption); }
    .hit-card { gap: 4px; width: 100%; color: var(--content); text-align: start; cursor: pointer; }
    .hit-card:hover { border-color: var(--primary); }
    .hit-card small { font-size: var(--text-micro); color: var(--muted); }
    .doc-hit-head { display: flex; align-items: center; justify-content: space-between; gap: 6px; }
    .doc-hit-head strong { min-width: 0; overflow-wrap: anywhere; }
    .doc-badge { flex: none; padding: 2px 8px; border-radius: 999px; border: 1px solid var(--glass-rim); font-size: var(--text-micro); color: var(--muted); }
    .doc-path { font-size: var(--text-micro); color: var(--muted); overflow-wrap: anywhere; }
    .hit-snippet { margin: 0; font-size: var(--text-caption); white-space: pre-wrap; overflow-wrap: anywhere; }
    .reader-btn { align-self: flex-start; min-height: 28px; padding: 3px 12px; font-size: var(--text-micro); border-radius: 999px; }
    .search-muted { margin: 0; font-size: var(--text-caption); color: var(--muted); }
    .search-error { margin: 0; padding: 10px 12px; border-radius: 14px; border: 1px solid var(--danger-border); background: var(--danger-bg); color: var(--danger); font-size: var(--text-caption); }
    @media (pointer: coarse), (max-width: 760px) { .search-btn, .reader-btn { min-height: 44px; } }
</style>
