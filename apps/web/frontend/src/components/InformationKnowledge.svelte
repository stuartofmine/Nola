<script lang="ts">
    import { untrack } from 'svelte';
    import { SvelteSet } from 'svelte/reactivity';
    import { slide } from 'svelte/transition';
    import { locale, t } from '../lib/i18n';
    import { searchKnowledge, type ConversationKnowledge } from '../lib/chatKnowledge';
    import { displayConversationTitle } from '../lib/chatConversations';
    import { conversationHref } from '../lib/conversations';
    import RefreshButton from './RefreshButton.svelte';
    import Markdown from './Markdown.svelte';
    import InformationEmpty from './InformationEmpty.svelte';
    import PrototypeIcon from './PrototypeIcon.svelte';

    let { entries, requested, loading, loaded, failed, refresh }: {
        entries: ConversationKnowledge[];
        requested: string;
        loading: boolean;
        loaded: boolean;
        failed: boolean;
        refresh: () => void;
    } = $props();

    // A result tapped in the library opens in place, even on a cold deep link.
    const expanded = new SvelteSet<string>(untrack(() => requested ? [requested] : []));
    let query = $state('');
    const visible = $derived.by(() => {
        const matches = searchKnowledge(entries, query, $locale);
        const first = requested && matches.find(entry => entry.conversationId === requested);
        return first ? [first, ...matches.filter(entry => entry !== first)] : matches;
    });
    const date = $derived(new Intl.DateTimeFormat($locale, {month: 'short', day: 'numeric'}));
    function preview({ document }: ConversationKnowledge) {
        const source = document.knowledgePoints.trim() || document.wiki.trim();
        return source.slice(0, 240).replace(/\s+/g, ' ');
    }
</script>

<section class="knowledge-overview card" aria-busy={loading}>
    <div class="knowledge-controls">
        {#if entries.length}
            <label>
                <span aria-hidden="true"><PrototypeIcon name="search" size={16} /></span>
                <input type="search" bind:value={query} maxlength="256" aria-label={t($locale, 'shell.informationKnowledgeSearch')}
                    placeholder={t($locale, 'shell.informationKnowledgeSearch')} />
            </label>
        {/if}
        <RefreshButton {loading} {refresh} />
    </div>
    {#if failed}
        <div class="error" role="alert">{t($locale, 'shell.pageLoadFailed')}
            <button type="button" onclick={refresh}>{t($locale, 'shell.retry')}</button>
        </div>
    {:else if !loaded}
        <p role="status">{t($locale, 'chatKnowledge.loading')}</p>
    {:else if !entries.length}
        <InformationEmpty icon="file" title={t($locale, 'shell.informationKnowledgeEmpty')} detail={t($locale, 'shell.informationKnowledgeGuide')} />
    {:else if !visible.length}
        <InformationEmpty icon="search" title={t($locale, 'shell.informationKnowledgeNoMatches')} />
        <button type="button" class="reset" onclick={() => { query = ''; }}>{t($locale, 'data_sources.hub.clear_search')}</button>
    {/if}
    {#each visible as entry (entry.conversationId)}
        {@const id = entry.conversationId}
        {@const open = expanded.has(id)}
        <article>
            <button type="button" class="knowledge-header" aria-expanded={open}
                onclick={() => { if (open) expanded.delete(id); else expanded.add(id); }}>
                <span class="summary">
                    <strong>{displayConversationTitle(entry.title, t($locale, 'chatConversations.untitled'))}</strong>
                    {#if !open}<span class="preview">{preview(entry)}</span>{/if}
                </span>
                {#if Number.isFinite(Date.parse(entry.updatedAt))}
                    <time datetime={entry.updatedAt}>{date.format(Date.parse(entry.updatedAt))}</time>
                {/if}
                <span class="chevron" aria-hidden="true"><PrototypeIcon name="chevron" size={14} /></span>
            </button>
            {#if open}
                <div class="knowledge-prose" transition:slide={{duration: 180}}>
                    {#if entry.document.knowledgePoints.trim()}<Markdown source={entry.document.knowledgePoints} />{/if}
                    {#if entry.document.wiki.trim()}
                        <h3>{t($locale, 'chatKnowledge.wiki')}</h3>
                        <Markdown source={entry.document.wiki} />
                    {/if}
                    <a class="button" href={conversationHref(id)}>{t($locale, 'chatConversations.open')}</a>
                </div>
            {/if}
        </article>
    {/each}
</section>

<style>
    .knowledge-overview { min-width: 0; }
    .knowledge-controls { display: flex; align-items: center; justify-content: flex-end; gap: 12px; }
    .knowledge-controls label { position: relative; display: flex; align-items: center; flex: 1; min-width: 0; color: var(--muted); }
    .knowledge-controls label span { position: absolute; inset-inline-start: 12px; pointer-events: none; display: inline-flex; }
    .knowledge-controls input { width: 100%; min-width: 0; padding-inline-start: 36px; font-size: 1rem; }
    article { min-width: 0; overflow-wrap: anywhere; }
    article + article { border-top: 1px solid var(--border); }
    .knowledge-header {
        display: flex; gap: 12px; align-items: center; text-align: start; white-space: normal;
        border: 0; background: none; box-shadow: none; cursor: pointer; border-radius: 10px;
        padding: 14px 6px; width: 100%; min-height: 44px; color: var(--content);
    }
    @media (hover: hover) { .knowledge-header:hover { background: var(--composer-pill-hover-bg); } }
    .summary { flex: 1; min-width: 0; display: grid; gap: 4px; }
    strong, .preview { display: -webkit-box; line-clamp: 2; -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; }
    strong { font-size: 1rem; font-weight: 600; line-height: 1.4; }
    .preview { font-size: .9375rem; font-weight: 400; line-height: 1.55; color: var(--content); }
    time { color: var(--muted); font-size: .8125rem; font-weight: 400; font-variant-numeric: tabular-nums; white-space: nowrap; }
    .chevron { display: inline-flex; transition: transform 160ms ease; }
    [aria-expanded="true"] .chevron { transform: rotate(90deg); }
    .knowledge-prose { display: grid; gap: 12px; min-width: 0; grid-template-columns: minmax(0, 1fr); padding: 0 6px 12px; }
    h3 { font-size: 1rem; margin: 0; }
    .button { justify-self: start; min-height: 44px; }
    .reset { display: block; margin-inline: auto; min-height: 44px; }
</style>
