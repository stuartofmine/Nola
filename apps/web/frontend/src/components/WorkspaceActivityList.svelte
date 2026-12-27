<script module lang="ts">
    import type { ActivityCursor, ActivityEntry } from '../lib/activity';

    interface ActivityCacheEntry { entries: ActivityEntry[]; cursor: ActivityCursor | null; attentionCount?: number; }

    const activityCache = new Map<string, ActivityCacheEntry>();
    function setActivityCache(key: string, value: ActivityCacheEntry) {
        activityCache.delete(key);
        activityCache.set(key, value);
        if (activityCache.size > 5) {
            const oldest = activityCache.keys().next().value;
            if (oldest !== undefined) activityCache.delete(oldest);
        }
    }
</script>

<script lang="ts">
    import { onDestroy, onMount, untrack, tick } from 'svelte';
    import { mobileWorkspaceFilters } from '../lib/mobileWorkspace';
    import { displayConversationTitle } from '../lib/chatConversations';
    import { api } from '../lib/api';
    import { locale, t } from '../lib/i18n';
    import { executionConversationRoute, resultStatus } from '../lib/results';
    import { activityQueryKey, sameActivityOwner } from '../lib/activityRequest';
    import { activityErrorKey } from '../lib/activityErrors';
    import {
        activityExecutionTarget, activityPath, activitySourcePath, activitySummaryText,
        type ActivityPage, type ActivityDetail, type ActivityOwner,
    } from '../lib/activity';
    import { workspaceDialog, workspacePageLocation } from '../lib/workspacePageLocation';
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    import Markdown from './Markdown.svelte';
    import PrototypeIcon from './PrototypeIcon.svelte';

    const ownDialog = workspaceDialog();
    const TABS = [['all', 'activity.all'], ['attention', 'activity.tab.attention'], ['background', 'activity.tab.background']] as const;

    let { onopen, full = false, requestedOwner }: { onopen: (path: string) => void; full?: boolean; requestedOwner?: ActivityOwner } = $props();
    const filters = mobileWorkspaceFilters(untrack(() => full) && !workspacePageLocation().key);
    let error = $state(''), loading = $state(false), visibleRefresh = $state(false), query = $state(filters?.activityQuery ?? '');
    let activeTab = $state<'all' | 'attention' | 'background'>(filters?.activityTab ?? 'all');
    onDestroy(() => {
        if (filters) { filters.activityTab = activeTab; filters.activityQuery = query; }
    });
    const source = $derived(activeTab === 'background' ? 'background' : '');
    const needsResponse = $derived(activeTab === 'attention');
    const queryKey = () => JSON.stringify([$locale, activityQueryKey(source, needsResponse, query)]);
    const initialKey = untrack(() => queryKey());
    const initialCached = activityCache.get(initialKey);
    let entries = $state<ActivityEntry[]>(initialCached?.entries ?? []), cursor = $state<ActivityCursor | null>(initialCached?.cursor ?? null);
    let hasCached = $state(Boolean(initialCached)), attentionCount = $state(initialCached?.attentionCount ?? 0);
    let detail = $state<ActivityDetail | null>(null), detailError = $state(''), detailLoading = $state(false), retryMore = $state(false);
    let searchInput: HTMLInputElement;
    let selected = $state<ActivityOwner | null>(null), dialog = $state<HTMLDialogElement>();
    const filtered = $derived(Boolean(activeTab !== 'all' || query.trim()));
    const attentionEntries = $derived(entries.filter(e => e.section === 'attention'));
    const runningEntries = $derived(entries.filter(e => e.section === 'running'));
    const outcomeEntries = $derived(entries.filter(e => e.section === 'outcome'));
    let controller: AbortController | undefined, detailController: AbortController | undefined;
    let disposed = false, prevQuery = '', effectInitialized = false;
    let showLoader = $state(false);
    let pendingRefresh: ReturnType<typeof setTimeout> | undefined;
    let snapshotQuery: string | undefined = initialCached ? initialKey : undefined;
    let requestedQuery: string | undefined, lastRequestedOwner: ActivityOwner | undefined;
    const time = (ms: number) => new Date(ms).toLocaleString($locale, { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' });
    function relativeTime(ms: number): string {
        if (!Number.isFinite(ms) || ms <= 0) return '';
        const diffSec = Math.round((ms - Date.now()) / 1000);
        const absSec = Math.abs(diffSec);
        try {
            const rtf = new Intl.RelativeTimeFormat($locale, { numeric: 'auto', style: 'narrow' });
            if (absSec < 60) return rtf.format(0, 'minute');
            if (absSec < 3600) return rtf.format(Math.round(diffSec / 60), 'minute');
            if (absSec < 86400) return rtf.format(Math.round(diffSec / 3600), 'hour');
            if (absSec < 86400 * 7) return rtf.format(Math.round(diffSec / 86400), 'day');
        } catch { /* fallback below */ }
        return time(ms);
    }
    function briefingTagKey(entry: ActivityEntry): string {
        if (entry.source === 'automation') return 'activity.briefings.tag.digest';
        if (entry.source === 'goal' || entry.source === 'agent') return 'activity.briefings.tag.report';
        return 'activity.briefings.tag.focus';
    }
    function openAutomations(event: MouseEvent) {
        if (event.button !== 0 || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
        event.preventDefault();
        onopen('/automations');
    }
    const clearFilters = () => {
        const wasSearching = Boolean(query.trim());
        activeTab = 'all';
        query = '';
        if (wasSearching) searchInput?.focus({ preventScroll: true });
    };

    async function load(more = false, explicit = false) {
        const key = queryKey();
        if (more && (snapshotQuery !== key || loading)) return;
        clearTimeout(pendingRefresh);
        requestedQuery = key;
        controller?.abort(); const request = new AbortController(); controller = request;
        loading = true; visibleRefresh = explicit || !hasCached; error = '';
        if (snapshotQuery !== key) cursor = null;
        try {
            const response = await api<ActivityPage>('/api/activity', {
                method: 'POST', signal: request.signal,
                body: JSON.stringify({ locale: $locale, source: source || null, needs_response: needsResponse, query: query.trim(), cursor: more ? cursor : null, limit: 40 }),
            });
            if (!disposed && !request.signal.aborted && queryKey() === key) {
                const nextEntries = more ? Array.from(new Map([...entries, ...response.entries].map(e => [e.run_id, e])).values()) : response.entries;
                entries = nextEntries;
                const nextAttentionCount = (activeTab === 'all' || activeTab === 'attention') && !query.trim()
                    ? nextEntries.filter(e => e.section === 'attention').length : undefined;
                if (nextAttentionCount !== undefined) attentionCount = nextAttentionCount;
                cursor = response.next_cursor; snapshotQuery = key; hasCached = true;
                setActivityCache(key, { entries: nextEntries, cursor: response.next_cursor, attentionCount: nextAttentionCount });
            }
        } catch (cause) { if (!disposed && !request.signal.aborted && queryKey() === key) { error = activityErrorKey(cause); retryMore = more; if (snapshotQuery !== key) entries = []; } }
        finally { if (!disposed && !request.signal.aborted && requestedQuery === key) { loading = false; visibleRefresh = false; } }
    }

    $effect(() => {
        if (!loading || entries.length || hasCached) { showLoader = false; return; }
        const timer = setTimeout(() => { showLoader = true; }, 150);
        return () => clearTimeout(timer);
    });

    $effect.pre(() => {
        const key = queryKey();
        const currentQuery = query;
        const shouldDebounce = untrack(() => currentQuery !== prevQuery);
        let isFilterChange = false;
        untrack(() => {
            isFilterChange = effectInitialized; effectInitialized = true; prevQuery = currentQuery;
            const cached = activityCache.get(key);
            if (cached) {
                entries = cached.entries; cursor = cached.cursor;
                if (cached.attentionCount !== undefined) attentionCount = cached.attentionCount;
                snapshotQuery = key; hasCached = true;
            } else {
                hasCached = false;
                if (snapshotQuery !== key) {
                    entries = [];
                    cursor = null;
                    snapshotQuery = undefined;
                }
            }
            error = ''; loading = true; visibleRefresh = isFilterChange || !hasCached;
        });
        if (shouldDebounce) pendingRefresh = setTimeout(() => { void untrack(() => load(false, isFilterChange)); }, 200);
        else void untrack(() => load(false, isFilterChange));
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
            const value = await api<ActivityDetail | null>('/api/activity/detail', { method: 'POST', signal: request.signal, body: JSON.stringify({ ...owner, locale: $locale }) });
            if (!disposed && !request.signal.aborted) {
                if (value && !sameActivityOwner(owner, value.entry)) throw new Error('Activity owner mismatch');
                detail = value; if (!value) detailError = 'activity.runUnavailable';
            }
        } catch (cause) { if (!disposed && !request.signal.aborted) detailError = activityErrorKey(cause); }
        finally { if (!disposed && !request.signal.aborted) detailLoading = false; }
    }

    const close = () => { detailController?.abort(); dialog?.close(); detail = null; selected = null; detailLoading = false; };
    function openSource() {
        const target = detail?.source_conversation_id ? activitySourcePath(detail) : null;
        if (!target) return;
        close(); onopen(target);
    }
    function quickOpen(entry: ActivityEntry, event: MouseEvent) {
        event.stopPropagation();
        if (entry.conversation_id) {
            const target = executionConversationRoute(entry.conversation_id) + '?' +
                new URLSearchParams({ conversation: entry.conversation_id });
            onopen(target);
        } else {
            void showDetail(entry);
        }
    }

    $effect(() => {
        const owner = requestedOwner;
        if (!owner) { lastRequestedOwner = undefined; return; }
        if (lastRequestedOwner && sameActivityOwner(lastRequestedOwner, owner)) return;
        lastRequestedOwner = owner;
        untrack(() => { void showDetail(owner); });
    });
    onMount(() => () => { disposed = true; clearTimeout(pendingRefresh); controller?.abort(); detailController?.abort(); });
</script>

<div class="activity-list" class:full class:is-refreshing={visibleRefresh && loading && entries.length > 0} aria-busy={loading}>
    <div class="act-toolbar">
        <div class="act-tabs" role="tablist" aria-label={t($locale, 'activity.source')}>
            {#each TABS as [tabId, labelKey] (tabId)}
                <button type="button" role="tab" aria-selected={activeTab === tabId} class:selected={activeTab === tabId} onclick={() => { activeTab = tabId; }}>
                    {t($locale, labelKey)}{#if tabId === 'attention' && attentionCount > 0}<span class="act-badge">{attentionCount}</span>{/if}
                </button>
            {/each}
        </div>
        <div class="act-search-wrap">
            <span class="act-search-icon"><PrototypeIcon name="search" size={16} /></span>
            <input type="search" class="act-search" bind:this={searchInput} bind:value={query} maxlength="512" aria-label={t($locale, 'activity.search')} placeholder={t($locale, 'activity.canonicalSearch')} />
            <button type="button" class="act-refresh" onclick={() => load(false, true)} disabled={loading}
                aria-label={t($locale, 'activity.refresh')} title={t($locale, 'activity.refresh')}>
                <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                    <path d="M20 10a8.2 8.2 0 1 0-.5 5M20 4v6h-6"/>
                </svg>
            </button>
        </div>
    </div>
    {#if showLoader && loading && entries.length === 0 && !hasCached}<p class="muted" role="status">{t($locale, 'shell.pageLoading')}</p>{/if}
    {#if error}<div class="act-glass-card is-failed" role="alert"><p class="error">{t($locale, error)}</p><button type="button" onclick={() => load(retryMore)}>{t($locale, 'activity.retry')}</button></div>{/if}

    {#snippet sectionGroup(titleKey: string, dotClass: string, list: ActivityEntry[])}
        {#if list.length > 0}
            <section class="act-section">
                <div class="act-section-bar">
                    <h2 class="act-section-head"><span class="act-dot {dotClass}"></span>{t($locale, titleKey)}</h2>
                    <span class="act-section-count">{t($locale, 'activity.count_items', { count: list.length })}</span>
                </div>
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
                                    {#if targetBadge}<span class="act-target-badge" title={targetBadge}>{targetBadge}</span>{/if}
                                    <span class="act-card-time">{relativeTime(entry.created_at_ms)}</span>
                                </div>
                                {#if summary}<p class="act-card-summary">{summary}</p>{/if}
                                {#if sec === 'running'}<div class="act-progress"><div class="act-progress-bar"></div></div>{/if}
                            </button>
                            <div class="act-card-actions">
                                <button type="button" class="act-pill-btn" class:is-primary={sec === 'attention'} onclick={e => quickOpen(entry, e)}>
                                    {t($locale, sec === 'attention' && entry.conversation_id ? 'activity.openSource' : sec === 'running' ? 'activity.action.viewProgress' : 'activity.action.open')}
                                </button>
                            </div>
                        </article>
                    {/each}
                </div>
            </section>
        {/if}
    {/snippet}

    {@render sectionGroup('activity.section.attention', 'is-warn', attentionEntries)}
    {@render sectionGroup('activity.section.running', 'is-running', runningEntries)}
    {#if outcomeEntries.length > 0}
        <section class="act-section act-briefings-section">
            <div class="act-section-bar">
                <h2 class="act-section-head">{t($locale, 'activity.section.briefings')}</h2>
                <a class="act-manage-rules" href="/automations" onclick={openAutomations}>
                    {t($locale, 'activity.briefings.manageRules')}<span class="act-chevron" aria-hidden="true">›</span>
                </a>
            </div>
            <div class="act-glass-card act-briefing-list">
                {#each outcomeEntries as entry (entry.run_id)}
                    {@const isFailed = entry.status === 'failed' || entry.status === 'error'}
                    {@const summary = activitySummaryText(entry)}
                    <button type="button" class="act-briefing-row" class:is-failed={isFailed} onclick={() => showDetail(entry)}>
                        <span class="act-briefing-tag" class:is-failed={isFailed}>{t($locale, briefingTagKey(entry))}</span>
                        <span class="act-briefing-body">
                            <span class="act-briefing-top">
                                <strong class="act-briefing-title">{entry.title ? displayConversationTitle(entry.title, t($locale, 'shell.conversations.new')) : t($locale, 'chatConversations.untitled')}</strong>
                                <span class="act-briefing-time">{relativeTime(entry.created_at_ms)}</span>
                                <span class="act-chevron" aria-hidden="true">›</span>
                            </span>
                            {#if summary}<span class="act-briefing-summary">{summary}</span>{/if}
                        </span>
                    </button>
                {/each}
            </div>
        </section>
    {/if}

    {#if hasCached && !error && !entries.length}
        {@const searching = Boolean(query.trim())}
        {@const titleKey = searching ? 'activity.no_matches'
            : activeTab === 'attention' ? 'activity.emptyResponse'
            : activeTab === 'background' ? 'activity.guide.background' : 'chatInspector.noActivity'}
        <div class="act-glass-card act-empty">
            {#if full}
                <span class="act-empty-icon"><PrototypeIcon name={searching ? 'search' : 'clock'} size={26} /></span>
            {/if}
            <div class="act-empty-message" role="status">
                <strong>{t($locale, titleKey)}</strong>
                {#if full && !filtered}<p>{t($locale, 'activity.guide.detail')}</p>{/if}
            </div>
            <div class="act-empty-actions">
                {#if full && !searching && activeTab !== 'attention'}
                    <a class="act-pill-btn is-primary" href="/automations" onclick={openAutomations}>
                        <PrototypeIcon name="calendar" size={15} />
                        {t($locale, 'activity.guide.automations')}
                    </a>
                {/if}
                {#if filtered}
                    <button type="button" class="act-pill-btn" onclick={clearFilters}>{t($locale, 'activity.clear_filters')}</button>
                {/if}
            </div>
        </div>
    {/if}
    {#if cursor && !error}<button type="button" class="act-pill-btn" disabled={loading} onclick={() => load(true)}>{t($locale, 'activity.loadMore')}</button>{/if}
    {#if !full}<button type="button" class="act-pill-btn" onclick={() => onopen('/activity')}>{t($locale, 'chatInspector.list.activity')}</button>{/if}
</div>
{#if full}<dialog bind:this={dialog} use:ownDialog use:dialogBackdropDismiss={close} oncancel={e => { e.preventDefault(); close(); }} onclose={() => { detailController?.abort(); selected = null; }} aria-label={t($locale, 'activity.detail')}>
    <div class="detail">
        <div class="detail-heading"><h2>{detail?.entry.title ? displayConversationTitle(detail.entry.title, t($locale, 'shell.conversations.new')) : t($locale, 'activity.detail')}</h2><button type="button" class="detail-close-btn" aria-label={t($locale, 'activity.close')} title={t($locale, 'activity.close')} onclick={close}><svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" aria-hidden="true"><path d="M4 4l8 8M12 4l-8 8"/></svg></button></div>
        {#if detailLoading}<p role="status">{t($locale, 'activity.loading_detail')}</p>{/if}
        {#if detailError}<p role="alert" class="error">{t($locale, detailError)}</p>{#if selected}<button type="button" onclick={() => { if (selected) void showDetail(selected); }}>{t($locale, 'activity.retry')}</button>{/if}{/if}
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
    .activity-list { display: grid; gap: 14px; grid-template-columns: minmax(0, 1fr); }
    .activity-list.is-refreshing .act-glass-card { opacity: 0.65; transition: opacity var(--motion-fast) ease; }
    .full { width: 100%; }
    .act-toolbar { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 12px; }
    .act-tabs { display: flex; flex-wrap: wrap; align-items: center; gap: 2px; padding: 3px; border-radius: 999px; background: var(--glass-track-bg); border: 1px solid var(--glass-track-border); }
    .act-tabs button { display: inline-flex; align-items: center; gap: 6px; min-height: var(--control-hit-size); padding: 0 12px; border: 1px solid transparent; border-radius: 999px; background: transparent; color: var(--muted); font-size: 13px; font-weight: 500; box-shadow: none; }
    .act-tabs button:not(.selected):hover:not(:disabled) { background: var(--composer-pill-hover-bg); border-color: transparent; color: var(--content); }
    .act-tabs button.selected { background: var(--glass-pill-bg); border-color: var(--glass-pill-border); box-shadow: var(--glass-pill-shadow); color: var(--content); font-weight: 600; }
    .act-badge { display: inline-flex; align-items: center; justify-content: center; min-width: 18px; height: 18px; padding: 0 5px; border-radius: 999px; font-size: 11px; font-weight: 600; color: var(--warning); background: color-mix(in srgb, var(--warning) 18%, transparent); }
    .act-search-wrap { display: flex; position: relative; align-items: center; gap: 8px; flex: 1; min-width: min(240px, 100%); }
    .full .act-search-wrap { flex-basis: 100%; }
    .act-search-icon { display: inline-flex; position: absolute; inset-inline-start: 13px; color: var(--muted); pointer-events: none; }
    .act-search, .act-refresh { min-height: max(38px, var(--control-hit-size)); border-radius: 999px; border: 1px solid var(--input-border); background: var(--input-bg); color: var(--content); }
    .act-search { min-width: 0; flex: 1; padding: 6px 14px; padding-inline-start: 36px; }
    .act-search:focus-visible { border-color: var(--input-focus-border); box-shadow: 0 0 0 3px var(--focus-ring); outline: none; }
    .act-refresh { flex: none; width: max(38px, var(--control-hit-size)); display: grid; place-items: center; padding: 0; box-shadow: none; }
    .act-section { display: grid; gap: 10px; }
    .act-section-bar { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding-inline: 2px; }
    .act-section-head { display: flex; align-items: center; gap: 8px; margin: 0; font-size: 13px; font-weight: 600; color: var(--muted); }
    .act-section-count { font-size: 12px; color: var(--muted); font-variant-numeric: tabular-nums; }
    .act-manage-rules { display: inline-flex; align-items: center; gap: 3px; font-size: 13px; font-weight: 500; color: var(--muted); white-space: nowrap; }
    .act-manage-rules:hover { color: var(--content); }
    .act-chevron { color: var(--muted); font-size: 15px; line-height: 1; flex: none; opacity: 0.75; }
    .act-dot { width: 8px; height: 8px; border-radius: 50%; flex: none; display: inline-block; }
    .act-dot.is-warn { background: var(--warning); }
    .act-dot.is-danger { background: var(--danger); }
    .act-dot.is-running { background: var(--success); box-shadow: 0 0 0 3px color-mix(in srgb, var(--success) 24%, transparent); }
    .act-dot.is-info { background: var(--info, var(--accent)); box-shadow: 0 0 0 3px color-mix(in srgb, var(--info, var(--accent)) 22%, transparent); }
    .act-dot.is-success { background: var(--success); }
    .act-briefing-row { position: relative; display: flex; align-items: flex-start; gap: 10px; width: 100%; padding: 13px 16px; border: 0; border-radius: 0; background: transparent; color: var(--content); text-align: start; box-shadow: none; min-width: 0; }
    .act-briefing-row + .act-briefing-row::before { content: ''; position: absolute; inset: 0 16px auto 16px; height: 1px; background: var(--row-divider); }
    .act-briefing-row:hover:not(:disabled) { background: var(--row-hover); border-color: transparent; }
    .act-briefing-tag { flex: none; margin-top: 2px; padding: 2px 7px; border-radius: 6px; font-size: 11px; font-weight: 600; background: color-mix(in srgb, var(--content) 7%, transparent); color: var(--muted); white-space: nowrap; }
    .act-briefing-tag.is-failed { background: color-mix(in srgb, var(--danger) 14%, transparent); color: var(--danger); }
    .act-briefing-body { flex: 1; min-width: 0; display: grid; gap: 3px; }
    .act-briefing-top { display: flex; align-items: baseline; gap: 8px; min-width: 0; }
    .act-briefing-title { flex: 1; min-width: 0; font-size: 14.5px; font-weight: 600; line-height: 1.35; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
    .act-briefing-time { flex: none; font-size: 12px; color: var(--muted); white-space: nowrap; font-variant-numeric: tabular-nums; }
    .act-briefing-summary { font-size: 13px; line-height: 1.45; color: var(--muted); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
    .act-cards { display: grid; gap: 8px; }
    .act-glass-card { display: flex; align-items: center; justify-content: space-between; gap: 14px; padding: 14px 16px; min-width: 0; border-radius: var(--panel-radius); background: var(--surface); border: 1px solid var(--row-divider); transition: background-color var(--motion-fast) ease; }
    .act-glass-card.act-briefing-list { display: flex; flex-direction: column; align-items: stretch; justify-content: flex-start; padding: 0; gap: 0; overflow: hidden; }
    .act-glass-card:not(.act-empty,.act-briefing-list):hover { background: var(--surface-elevated); }
    .act-glass-card.is-attention { border-color: color-mix(in srgb, var(--warning) 40%, var(--glass-rim)); }
    .act-glass-card.is-failed { border-color: color-mix(in srgb, var(--danger) 40%, var(--glass-rim)); }
    .act-card-main { flex: 1; min-width: 0; display: grid; gap: 6px; text-align: start; border: 0; border-radius: 12px; background: transparent; padding: 0; box-shadow: none; }
    .act-card-main:hover:not(:disabled), .act-card-main:active:not(:disabled) { background: transparent; border-color: transparent; }
    .act-card-top { display: flex; align-items: baseline; gap: 8px; min-width: 0; }
    .act-card-title { flex: 1; min-width: 0; font-size: 15px; font-weight: 600; line-height: 1.4; overflow-wrap: anywhere; display: -webkit-box; line-clamp: 2; -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; }
    .act-card-time { font-size: 12px; color: var(--muted); white-space: nowrap; font-variant-numeric: tabular-nums; }
    .act-target-badge { display: inline-flex; align-items: center; max-width: 220px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; padding: 2px 8px; border-radius: 999px; font-size: 11px; font-weight: 500; font-family: var(--font-mono, ui-monospace, SFMono-Regular, Menlo, monospace); background: var(--surface-subtle); color: var(--muted); border: 1px solid var(--border); }
    .act-card-summary { margin: 0; padding-inline-start: 16px; font-size: 13.5px; line-height: 1.55; color: var(--muted); display: -webkit-box; line-clamp: 2; -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; }
    .act-progress { margin-inline-start: 16px; height: 4px; border-radius: 999px; background: var(--border); overflow: hidden; }
    .act-progress-bar { width: 45%; height: 100%; border-radius: 999px; background: var(--success); animation: act-indeterminate 1.4s ease-in-out infinite; }
    @keyframes act-indeterminate { 0% { transform: translateX(-100%); } 100% { transform: translateX(260%); } }
    .act-card-actions { flex: none; display: flex; align-items: center; gap: 8px; }
    .act-pill-btn { min-height: 34px; padding: 0 13px; border-radius: 999px; font-size: 13px; font-weight: 550; white-space: nowrap; }
    .act-pill-btn.is-primary { background: var(--primary-bg); border-color: var(--primary-border); color: var(--on-primary-btn, var(--on-primary)); }
    button.act-pill-btn.is-primary:hover:not(:disabled), button.act-pill-btn.is-primary:active:not(:disabled) { background: var(--primary-hover-bg); border-color: var(--primary-hover-border); color: var(--on-primary-btn, var(--on-primary)); }
    .act-empty-message { display: grid; gap: 6px; font-size: 15px; line-height: 1.5; color: var(--content); }
    .act-empty-message p { margin: 0; max-width: 48ch; font-size: 14px; text-wrap: pretty; }
    .act-empty-actions { display: flex; flex-wrap: wrap; justify-content: center; gap: 8px; }
    .act-empty-actions:empty { display: none; }
    .act-empty-actions .act-pill-btn { display: inline-flex; align-items: center; justify-content: center; white-space: normal; overflow-wrap: anywhere; padding-block: 6px; text-decoration: none; }
    .act-empty-icon { display: inline-flex; color: var(--muted); }
    .full .act-empty { padding: 32px 20px; gap: 12px; border-color: var(--row-divider); background: var(--input-bg); }
    .act-empty-actions a.act-pill-btn { gap: 6px; border: 1px solid transparent; background: var(--row-selected); color: var(--content); font-weight: 600; }
    .act-empty-actions a.act-pill-btn:hover { border-color: var(--control-hover-border); background: var(--control-hover-bg); color: var(--content); }
    .act-empty { background: transparent; border-color: transparent; box-shadow: none; flex-direction: column; align-items: center; justify-content: center; padding: 32px 20px; text-align: center; }
    .execution-facts, .detail { display: grid; gap: 16px; }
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
    .detail-heading { display: flex; align-items: start; justify-content: space-between; gap: 12px; }
    .detail-heading h2 { min-width: 0; margin: 0; overflow-wrap: anywhere; }
    .detail-heading > button { flex: none; white-space: nowrap; }
    .detail-close-btn { display: inline-grid; place-items: center; width: 32px; height: 32px; min-width: 32px; min-height: 32px; padding: 0; border-radius: 999px; border: 1px solid var(--control-border); background: transparent; color: var(--muted); cursor: pointer; transition: background-color var(--motion-fast) ease, color var(--motion-fast) ease; }
    .detail-close-btn:hover { background: var(--composer-pill-hover-bg); color: var(--content); }
    .explanation { white-space: pre-wrap; overflow-wrap: anywhere; }
    dialog { width: min(760px, calc(100vw - 24px)); }
    @media (pointer: coarse), (max-width: 760px) { .act-pill-btn, .act-refresh { min-height: 44px; } .detail-close-btn { width: 44px; height: 44px; min-width: 44px; min-height: 44px; } }
    @media (max-width: 760px) {
        .act-tabs { flex-wrap: nowrap; align-items: stretch; max-width: 100%; border-radius: 22px; }
        .act-tabs button {
            min-width: 44px;
            padding: 4px 8px;
            justify-content: center;
            text-wrap: balance;
            hyphens: auto;
            outline-offset: -2px;
            border-radius: 18px;
        }
    }
    @media (max-width: 700px) {
        .act-glass-card:not(.act-empty) { flex-direction: column; align-items: stretch; }
        .act-card-actions { justify-content: flex-end; flex-wrap: wrap; }
        .act-card-top { display: grid; grid-template-columns: auto minmax(0, 1fr); gap: 4px 8px; }
        .act-target-badge, .act-card-time { grid-column: 2; justify-self: start; }
        .act-card-title { font-size: 14px; }
        .act-card-summary { font-size: 13px; }
    }
</style>
