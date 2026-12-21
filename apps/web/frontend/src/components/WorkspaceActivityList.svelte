<script module lang="ts">
    import type { ActivityCursor, ActivityEntry } from '../lib/activity';

    interface ActivityCacheEntry {
        entries: ActivityEntry[];
        cursor: ActivityCursor | null;
        attentionCount?: number;
    }

    const activityCache = new Map<string, ActivityCacheEntry>();
    const MAX_ACTIVITY_CACHE = 5;

    function setActivityCache(key: string, value: ActivityCacheEntry) {
        activityCache.delete(key);
        activityCache.set(key, value);
        if (activityCache.size > MAX_ACTIVITY_CACHE) {
            const oldest = activityCache.keys().next().value;
            if (oldest !== undefined) activityCache.delete(oldest);
        }
    }
</script>

<script lang="ts">
    import { onMount, untrack, tick } from 'svelte';
    import { displayConversationTitle } from '../lib/chatConversations';
    import { api } from '../lib/api';
    import { locale, t } from '../lib/i18n';
    import { resultStatus } from '../lib/results';
    import { activityQueryKey, sameActivityOwner } from '../lib/activityRequest';
    import { activityErrorKey } from '../lib/activityErrors';
    import {
        activityExecutionTarget,
        activityPath,
        activitySourcePath,
        activitySummaryText,
        type ActivityPage,
        type ActivityDetail,
        type ActivityOwner
    } from '../lib/activity';
    import { workspaceDialog } from '../lib/workspacePageLocation';
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    import Markdown from './Markdown.svelte';
    const ownDialog = workspaceDialog();
    let {onopen, full = false, requestedOwner}: {onopen: (path: string) => void; full?: boolean; requestedOwner?: ActivityOwner} = $props();
    let error = $state(''), loading = $state(false), visibleRefresh = $state(false), query = $state('');
    let activeTab = $state<'all' | 'attention' | 'background'>('all');
    const source = $derived(activeTab === 'background' ? 'background' : '');
    const needsResponse = $derived(activeTab === 'attention');
    const queryKey = () => JSON.stringify([$locale, activityQueryKey(source, needsResponse, query)]);
    const initialKey = untrack(() => queryKey());
    const initialCached = activityCache.get(initialKey);
    let entries = $state<ActivityEntry[]>(initialCached?.entries ?? []), cursor = $state<ActivityCursor | null>(initialCached?.cursor ?? null);
    let hasCached = $state(Boolean(initialCached));
    let detail = $state<ActivityDetail | null>(null), detailError = $state(''), detailLoading = $state(false);
    let retryMore = $state(false);
    let searchInput: HTMLInputElement;
    const filtered = $derived(Boolean(activeTab !== 'all' || query.trim()));
    const attentionEntries = $derived(entries.filter(e => e.section === 'attention'));
    const runningEntries = $derived(entries.filter(e => e.section === 'running'));
    const outcomeEntries = $derived(entries.filter(e => e.section === 'outcome'));
    let attentionCount = $state(initialCached?.attentionCount ?? 0);
    function clearFilters() {
        activeTab = 'all'; query = '';
        searchInput?.focus();
    }
    let selected = $state<ActivityOwner | null>(null);
    let dialog = $state<HTMLDialogElement>();
    let controller: AbortController | undefined, detailController: AbortController | undefined;
    let disposed = false;
    let pendingRefresh: ReturnType<typeof setTimeout> | undefined;
    let snapshotQuery: string | undefined = initialCached ? initialKey : undefined;
    let requestedQuery: string | undefined;
    let prevQuery = '';
    let effectInitialized = false;
    const time = (ms: number) => new Date(ms).toLocaleString($locale, { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' });
    async function load(more = false, explicit = false) {
        const key = queryKey();
        if (more && (snapshotQuery !== key || loading)) return;
        clearTimeout(pendingRefresh);
        requestedQuery = key;
        controller?.abort(); const request = new AbortController(); controller = request;
        loading = true;
        visibleRefresh = explicit || !hasCached;
        error = '';
        if (snapshotQuery !== key) { cursor = null; }
        try {
            const response = await api<ActivityPage>('/api/activity', {method: 'POST', signal: request.signal,
                body: JSON.stringify({locale: $locale, source: source || null, needs_response: needsResponse, query: query.trim(), cursor: more ? cursor : null, limit: 40})});
            if (!disposed && !request.signal.aborted && queryKey() === key) {
                const nextEntries = more ? Array.from(new Map([...entries, ...response.entries].map(entry => [entry.run_id, entry])).values()) : response.entries;
                entries = nextEntries;
                const nextAttentionCount = (activeTab === 'all' || activeTab === 'attention') && !query.trim()
                    ? nextEntries.filter(e => e.section === 'attention').length
                    : undefined;
                if (nextAttentionCount !== undefined) {
                    attentionCount = nextAttentionCount;
                }
                cursor = response.next_cursor; snapshotQuery = key; hasCached = true;
                setActivityCache(key, { entries: nextEntries, cursor: response.next_cursor, attentionCount: nextAttentionCount });
            }
        } catch (cause) { if (!disposed && !request.signal.aborted && queryKey() === key) { error = activityErrorKey(cause); retryMore = more; if (snapshotQuery !== key) entries = []; } }
        finally { if (!disposed && !request.signal.aborted && requestedQuery === key) { loading = false; visibleRefresh = false; } }
    }
    $effect(() => {
        const key = queryKey();
        const currentQuery = query;
        const shouldDebounce = untrack(() => currentQuery !== prevQuery);
        let isFilterChange = false;
        untrack(() => {
            isFilterChange = effectInitialized;
            effectInitialized = true;
            prevQuery = currentQuery;
            const cached = activityCache.get(key);
            if (cached) {
                entries = cached.entries;
                cursor = cached.cursor;
                if (cached.attentionCount !== undefined) attentionCount = cached.attentionCount;
                snapshotQuery = key;
                hasCached = true;
            } else {
                hasCached = false;
                if (snapshotQuery !== key) { cursor = null; }
            }
            error = ''; loading = true; visibleRefresh = isFilterChange || !hasCached;
        });
        if (shouldDebounce) {
            pendingRefresh = setTimeout(() => { void untrack(() => load(false, isFilterChange)); }, 200);
        } else {
            void untrack(() => load(false, isFilterChange));
        }
        return () => { clearTimeout(pendingRefresh); controller?.abort(); };
    });
    async function showDetail(owner: ActivityOwner) {
        if (!full) { onopen(activityPath(owner)); return; }
        detailController?.abort(); const request = new AbortController(); detailController = request;
        selected = owner; detail = null; detailError = ''; detailLoading = true;
        await tick();
        if (disposed || request.signal.aborted) return;
        if (dialog && !dialog.open) dialog.showModal();
        try {
            const value = await api<ActivityDetail | null>('/api/activity/detail', {method: 'POST', signal: request.signal, body: JSON.stringify({...owner, locale: $locale})});
            if (!disposed && !request.signal.aborted) {
                if (value && !sameActivityOwner(owner, value.entry)) throw new Error('Activity owner mismatch');
                detail = value; if (!value) detailError = 'activity.runUnavailable';
            }
        } catch (cause) { if (!disposed && !request.signal.aborted) detailError = activityErrorKey(cause); }
        finally { if (!disposed && !request.signal.aborted) detailLoading = false; }
    }
    function close() { detailController?.abort(); dialog?.close(); detail = null; selected = null; detailLoading = false; }
    function openSource() {
        if (!detail?.source_conversation_id) return;
        const target = activitySourcePath(detail);
        if (!target) return;
        close(); onopen(target);
    }
    function quickOpen(entry: ActivityEntry, event: MouseEvent) {
        event.stopPropagation();
        if (entry.conversation_id) {
            onopen(`/chat?${new URLSearchParams({ conversation: entry.conversation_id })}`);
        } else {
            void showDetail(entry);
        }
    }
    let lastRequestedOwner: ActivityOwner | undefined;
    $effect(() => {
        const owner = requestedOwner;
        if (!owner) {
            lastRequestedOwner = undefined;
            return;
        }
        if (lastRequestedOwner && sameActivityOwner(lastRequestedOwner, owner)) return;
        lastRequestedOwner = owner;
        untrack(() => { void showDetail(owner); });
    });
    onMount(() => {
        return () => { disposed = true; clearTimeout(pendingRefresh); controller?.abort(); detailController?.abort(); };
    });
</script>
<div class="activity-list" class:full class:is-refreshing={visibleRefresh && loading && entries.length > 0} aria-busy={loading}>
    <div class="act-toolbar">
        <div class="act-tabs" role="tablist" aria-label={t($locale, 'activity.source')}>
            <button type="button" role="tab" aria-selected={activeTab === 'all'} class:selected={activeTab === 'all'} onclick={() => { activeTab = 'all'; }}>{t($locale, 'activity.all')}</button>
            <button type="button" role="tab" aria-selected={activeTab === 'attention'} class:selected={activeTab === 'attention'} onclick={() => { activeTab = 'attention'; }}>
                {t($locale, 'activity.tab.attention')}
                {#if attentionCount > 0}<span class="act-badge">{attentionCount}</span>{/if}
            </button>
            <button type="button" role="tab" aria-selected={activeTab === 'background'} class:selected={activeTab === 'background'} onclick={() => { activeTab = 'background'; }}>{t($locale, 'activity.tab.background')}</button>
        </div>
        <div class="act-search-wrap">
            <input type="search" class="act-search" bind:this={searchInput} bind:value={query} maxlength="512" aria-label={t($locale, 'activity.search')} placeholder={t($locale, 'activity.canonicalSearch')} />
            <button type="button" class="act-refresh" onclick={() => load(false, true)} disabled={loading}>{t($locale, 'activity.refresh')}</button>
        </div>
    </div>
    {#if loading && entries.length === 0 && !hasCached}<p class="muted" role="status">{t($locale, 'shell.pageLoading')}</p>{/if}
    {#if error}<div class="act-glass-card is-failed" role="alert"><p class="error">{t($locale, error)}</p><button type="button" onclick={() => load(retryMore)}>{t($locale, 'activity.retry')}</button></div>{/if}

    {#snippet sectionGroup(titleKey: string, dotClass: string, list: ActivityEntry[])}
        {#if list.length > 0}
            <section class="act-section">
                <h2 class="act-section-head"><span class="act-dot {dotClass}"></span>{t($locale, titleKey)}</h2>
                <div class="act-cards">
                    {#each list as entry (entry.run_id)}
                        {@const sec = entry.section}
                        {@const isFailed = entry.status === 'failed' || entry.status === 'error'}
                        {@const summary = activitySummaryText(entry)}
                        {@const targetBadge = activityExecutionTarget(entry)}
                        <article class="act-glass-card" class:is-attention={sec === 'attention' && !isFailed} class:is-failed={isFailed}>
                            <button type="button" class="act-card-main" onclick={() => showDetail(entry)}>
                                <div class="act-card-top">
                                    <span class="act-dot {isFailed ? 'is-danger' : dotClass}"></span>
                                    <strong class="act-card-title">{entry.title ? displayConversationTitle(entry.title, t($locale, 'shell.conversations.new')) : t($locale, 'chatConversations.untitled')}</strong>
                                    {#if targetBadge}
                                        <span class="act-target-badge" title={targetBadge}>{targetBadge}</span>
                                    {/if}
                                    <span class="act-card-time">{time(entry.created_at_ms)}</span>
                                </div>
                                {#if summary}
                                    <p class="act-card-summary">{summary}</p>
                                {/if}
                                {#if sec === 'running'}
                                    <div class="act-progress"><div class="act-progress-bar"></div></div>
                                {/if}
                            </button>
                            <div class="act-card-actions">
                                <button
                                    type="button"
                                    class="act-pill-btn"
                                    class:is-primary={sec === 'attention'}
                                    onclick={(e) => quickOpen(entry, e)}
                                >
                                    {#if sec === 'attention' && entry.conversation_id}
                                        {t($locale, 'activity.openSource')}
                                    {:else if sec === 'running'}
                                        {t($locale, 'activity.action.viewProgress')}
                                    {:else}
                                        {t($locale, 'activity.action.open')}
                                    {/if}
                                </button>
                            </div>
                        </article>
                    {/each}
                </div>
            </section>
        {/if}
    {/snippet}

    {@render sectionGroup('activity.section.attention', 'is-warn', attentionEntries)}
    {@render sectionGroup('activity.section.running', 'is-info', runningEntries)}
    {@render sectionGroup('activity.section.outcomes', 'is-success', outcomeEntries)}

    {#if !loading && !error && !entries.length}
        <div class="act-glass-card act-empty" role="status">
            <p class="muted">{t($locale, filtered ? 'activity.no_matches' : 'chatInspector.noActivity')}</p>
            {#if filtered}<button type="button" class="act-pill-btn" onclick={clearFilters}>{t($locale, 'activity.clear_filters')}</button>{/if}
        </div>
    {/if}
    {#if cursor && !error}<button type="button" class="act-pill-btn" disabled={loading} onclick={() => load(true)}>{t($locale, 'activity.loadMore')}</button>{/if}
    {#if !full}<button type="button" class="act-pill-btn" onclick={() => onopen('/activity')}>{t($locale, 'chatInspector.list.activity')}</button>{/if}
</div>
{#if full}<dialog bind:this={dialog} use:ownDialog use:dialogBackdropDismiss={() => close()} oncancel={event => {event.preventDefault(); close();}} onclose={() => { detailController?.abort(); selected = null; }} aria-label={t($locale, 'activity.detail')}>
    <div class="detail">
        <div class="detail-heading"><h2>{detail?.entry.title ? displayConversationTitle(detail?.entry.title, t($locale, 'shell.conversations.new')) : t($locale, 'activity.detail')}</h2><button type="button" onclick={close}>{t($locale, 'activity.close')}</button></div>
        {#if detailLoading}<p role="status">{t($locale, 'activity.loading_detail')}</p>{/if}
        {#if detailError}<p role="alert" class="error">{t($locale, detailError)}</p>{#if selected}<button type="button" onclick={() => {if (selected) void showDetail(selected);}}>{t($locale, 'activity.retry')}</button>{/if}{/if}
        {#if detail}
            {@const detailTargetBadge = activityExecutionTarget(detail.entry)}
            <div class="detail-meta">
                <span class="status-pill" data-status={detail.entry.status}>{resultStatus(detail.entry.status, $locale)}</span>
                {#if detail.entry.needs_response}<span class="status-pill attention-pill" role="status">{t($locale, 'chatInspector.needsResponse')}</span>{/if}
                {#if detailTargetBadge}<span class="act-target-badge" title={detailTargetBadge}>{detailTargetBadge}</span>{/if}
                <span class="muted">{time(detail.entry.created_at_ms)}</span>
            </div>
            {#if detail.result_text}<Markdown source={detail.result_text} />{/if}
            {#if detail.result_has_more}<p class="muted">{t($locale, 'activity.moreInSource')}</p>{/if}
            {#if detail.explanation}<p class="explanation">{detail.explanation}</p>{/if}
            <details class="disclosure">
                <summary>{t($locale, 'activity.execution')}</summary>
                <div class="execution-details">
                    <p class="scope">{t($locale, 'activity.executionBoundary')}</p>
                    <dl class="execution-facts">
                        <div><dt>{t($locale, 'activity.executionHost')}</dt><dd title={detail.execution_host_id || undefined}>{detail.execution_host_id ? t($locale, 'chatOverview.localHost') : t($locale, 'activity.hostUnknown')}</dd></div>
                        <div><dt>{t($locale, 'activity.contextScope')}</dt><dd>{t($locale, detail.context_scope === 'task' ? 'activity.context.task' : detail.context_scope === 'conversation' ? 'activity.context.conversation' : 'activity.context.unavailable')}</dd></div>
                    </dl>
                </div>
            </details>
            {#if detail.source_conversation_id}<button type="button" class="act-pill-btn is-primary" onclick={openSource}>{t($locale, 'activity.openSource')}</button>{:else}<p>{t($locale, 'activity.sourceUnavailable')}</p>{/if}
        {/if}
    </div>
</dialog>{/if}
<style>
    .activity-list { display: grid; gap: 18px; min-width: 0; }
    .activity-list.is-refreshing .act-glass-card { opacity: 0.65; transition: opacity var(--motion-fast) ease; }
    .full { width: 100%; }
    .act-toolbar { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 12px; }
    .act-tabs { display: flex; flex-wrap: wrap; align-items: center; gap: 4px; padding: 4px; border-radius: 999px; background: var(--glass-track-bg); border: 1px solid var(--glass-track-border); }
    .act-tabs button { display: inline-flex; align-items: center; gap: 6px; min-height: var(--control-hit-size); padding: 0 12px; border: 1px solid transparent; border-radius: 999px; background: transparent; color: var(--muted); font-size: 13px; font-weight: 500; box-shadow: none; }
    .act-tabs button:not(.selected):hover:not(:disabled) { background: var(--composer-pill-hover-bg); border-color: transparent; color: var(--content); }
    .act-tabs button.selected { background: var(--glass-pill-bg); border-color: var(--glass-pill-border); box-shadow: var(--glass-pill-shadow); color: var(--content); font-weight: 600; }
    .act-badge { display: inline-flex; align-items: center; justify-content: center; min-width: 18px; height: 18px; padding: 0 5px; border-radius: 999px; font-size: 11px; font-weight: 600; color: var(--warning); background: color-mix(in srgb, var(--warning) 18%, transparent); }
    .act-search-wrap { display: flex; align-items: center; gap: 8px; flex: 1; min-width: min(240px, 100%); justify-content: flex-end; }
    .act-search { min-width: 0; flex: 1; max-width: 280px; min-height: 38px; padding: 0 14px; border-radius: 999px; border: 1px solid var(--glass-rim); background: var(--glass-bg); color: var(--content); backdrop-filter: blur(20px) saturate(180%); -webkit-backdrop-filter: blur(20px) saturate(180%); }
    .act-refresh { min-height: 38px; padding: 0 14px; border-radius: 999px; border: 1px solid var(--glass-rim); background: var(--glass-bg); backdrop-filter: blur(20px) saturate(180%); -webkit-backdrop-filter: blur(20px) saturate(180%); white-space: nowrap; }
    .act-section { display: grid; gap: 10px; }
    .act-section-head { display: flex; align-items: center; gap: 8px; margin: 0; font-size: 13px; font-weight: 600; color: var(--muted); }
    .act-dot { width: 8px; height: 8px; border-radius: 50%; flex: none; display: inline-block; }
    .act-dot.is-warn { background: var(--warning); }
    .act-dot.is-danger { background: var(--danger); }
    .act-dot.is-info { background: var(--info, var(--accent)); box-shadow: 0 0 0 3px color-mix(in srgb, var(--info, var(--accent)) 22%, transparent); }
    .act-dot.is-success { background: var(--success); }
    .act-cards { display: grid; gap: 8px; }
    .act-glass-card { display: flex; align-items: center; justify-content: space-between; gap: 14px; padding: 14px 16px; border-radius: 16px; background: var(--surface); box-shadow: var(--surface-shadow); border: 1px solid var(--hairline); transition: border-color var(--motion-fast) ease; }
    .act-glass-card:not(.act-empty):hover { border-color: color-mix(in srgb, var(--content) 20%, transparent); }
    .act-glass-card.is-attention { border-color: color-mix(in srgb, var(--warning) 40%, var(--glass-rim)); }
    .act-glass-card.is-failed { border-color: color-mix(in srgb, var(--danger) 40%, var(--glass-rim)); }
    .act-card-main { flex: 1; min-width: 0; display: grid; gap: 6px; text-align: start; border: 0; border-radius: 12px; background: transparent; padding: 0; box-shadow: none; }
    .act-card-main:hover:not(:disabled),
    .act-card-main:active:not(:disabled) { background: transparent; border-color: transparent; }
    .act-card-top { display: flex; align-items: baseline; gap: 8px; min-width: 0; }
    .act-card-title { flex: 1; min-width: 0; font-size: 15px; font-weight: 600; line-height: 1.4; overflow-wrap: anywhere; display: -webkit-box; line-clamp: 2; -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; }
    .act-card-time { font-size: 12px; color: var(--muted); white-space: nowrap; font-variant-numeric: tabular-nums; }
    .act-target-badge {
        display: inline-flex; align-items: center; max-width: 220px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap;
        padding: 2px 8px; border-radius: 999px; font-size: 11px; font-weight: 500;
        font-family: var(--font-mono, ui-monospace, SFMono-Regular, Menlo, monospace);
        background: var(--surface-subtle); color: var(--muted); border: 1px solid var(--border);
    }
    .act-card-summary { margin: 0; padding-inline-start: 16px; font-size: 13.5px; line-height: 1.55; color: var(--muted); display: -webkit-box; line-clamp: 2; -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; }
    .act-progress { margin-inline-start: 16px; height: 4px; border-radius: 999px; background: var(--border); overflow: hidden; }
    .act-progress-bar { width: 45%; height: 100%; border-radius: 999px; background: var(--info, var(--accent)); animation: act-indeterminate 1.4s ease-in-out infinite; }
    @keyframes act-indeterminate { 0% { transform: translateX(-100%); } 100% { transform: translateX(260%); } }
    .act-card-actions { flex: none; display: flex; align-items: center; gap: 8px; }
    .act-pill-btn { min-height: 34px; padding: 0 13px; border-radius: 999px; font-size: 13px; font-weight: 550; white-space: nowrap; }
    .act-pill-btn.is-primary { background: var(--primary-bg); border-color: var(--primary-border); color: var(--on-primary-btn, var(--on-primary)); }
    .act-pill-btn.is-primary:hover:not(:disabled), .act-pill-btn.is-primary:active:not(:disabled) { background: var(--primary-hover-bg); border-color: var(--primary-hover-border); color: var(--on-primary-btn, var(--on-primary)); }
    .act-empty { background: transparent; border-color: transparent; box-shadow: none; flex-direction: column; align-items: center; justify-content: center; padding: 32px 20px; text-align: center; }
    .execution-facts { display: grid; gap: 16px; }
    .execution-facts dt { color: var(--muted); font-size: 12px; margin-bottom: 6px; }
    .execution-facts dd { margin: 0; overflow-wrap: anywhere; }
    .detail-meta { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; }
    .status-pill { display: inline-flex; align-items: center; padding: 2px 8px; border-radius: 999px; font-size: 11.5px; font-weight: 500; background: var(--panel); color: var(--muted); white-space: nowrap; }
    .status-pill[data-status="completed"], .status-pill[data-status="answered"], .status-pill[data-status="succeeded"] { color: var(--success); background: color-mix(in srgb, var(--success) 12%, transparent); }
    .status-pill[data-status="failed"], .status-pill[data-status="error"] { color: var(--danger); background: color-mix(in srgb, var(--danger) 12%, transparent); }
    .status-pill[data-status="running"], .status-pill[data-status="pending"] { color: var(--accent); background: var(--accent-subtle); }
    .attention-pill { color: var(--warning); background: color-mix(in srgb, var(--warning) 14%, transparent); font-weight: 600; }
    .execution-details { display: grid; gap: 12px; padding-top: 10px; }
    .scope { color: var(--muted); font-size: 13px; margin: 0; }
    .detail { display: grid; gap: 16px; }
    .detail-heading { display: flex; align-items: start; justify-content: space-between; gap: 12px; }
    .detail-heading h2 { min-width: 0; margin: 0; overflow-wrap: anywhere; }
    .detail-heading > button { flex: none; white-space: nowrap; }
    .explanation { white-space: pre-wrap; overflow-wrap: anywhere; }
    dialog { width: min(760px, calc(100vw - 24px)); }
    @media (pointer: coarse), (max-width: 760px) {
        .act-pill-btn,
        .act-refresh { min-height: 44px; }
    }
    @media (max-width: 760px) {
        .act-tabs { flex-wrap: nowrap; overflow-x: auto; scrollbar-width: none; max-width: 100%; -webkit-overflow-scrolling: touch; }
        .act-tabs::-webkit-scrollbar { display: none; }
        .act-tabs button { flex: 0 0 auto; white-space: nowrap; }
    }
    @media (max-width: 700px) {
        .act-glass-card { flex-direction: column; align-items: stretch; }
        .act-card-actions { justify-content: flex-end; flex-wrap: wrap; }
        .act-card-top { display: grid; grid-template-columns: auto minmax(0, 1fr); gap: 4px 8px; }
        .act-target-badge,
        .act-card-time { grid-column: 2; justify-self: start; }
        .act-card-title { font-size: 14px; }
        .act-card-summary { font-size: 13px; }
        .act-search { max-width: none; }
    }
</style>
