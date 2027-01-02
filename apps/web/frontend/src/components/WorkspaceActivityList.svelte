<script module lang="ts">
    import type { ActivityCursor, ActivityEntry } from '../lib/activity';
    import RefreshButton from './RefreshButton.svelte';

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
    import { onCoreChange } from '../lib/changes';
    import { onDestroy, onMount, untrack, tick } from 'svelte';
    import { mobileWorkspaceFilters } from '../lib/mobileWorkspace';
    import { displayConversationTitle } from '../lib/chatConversations';
    import { api } from '../lib/api';
    import { locale, t } from '../lib/i18n';
    import { slideTabs } from '../lib/slideTabs';
    import { executionConversationRoute } from '../lib/results';
    import { activityQueryKey, sameActivityOwner } from '../lib/activityRequest';
    import { activityErrorKey } from '../lib/activityErrors';
    import {
        activityExecutionTarget, activitySourcePath, activitySummaryText,
        type ActivityPage, type ActivityDetail, type ActivityOwner,
    } from '../lib/activity';
    import { runWentWrong } from '../lib/automations';
    import { markCoreNotificationsRead, unreadNotificationCount } from '../lib/notifications';
    import { workspaceDialog, workspacePageLocation } from '../lib/workspacePageLocation';
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    import Markdown from './Markdown.svelte';
    import SearchField from './SearchField.svelte';
    import PrototypeIcon from './PrototypeIcon.svelte';
    import { conceptIcons } from '../lib/conceptIcons';
    import InformationEmpty from './InformationEmpty.svelte';
    import PageAction from './PageAction.svelte';
    import { relativeTime } from '../lib/relativeTime';

    const ownDialog = workspaceDialog();
    const TABS = [['all', 'activity.all'], ['attention', 'activity.tab.attention'], ['background', 'activity.tab.background']] as const;

    let { onopen, onclear, task, requestedOwner }: {
        onopen: (path: string) => void;
        /** Back to everything. */
        onclear: () => void;
        /** Show the runs of this automation only. */
        task?: { id: string; name: string };
        requestedOwner?: ActivityOwner;
    } = $props();
    const filters = mobileWorkspaceFilters(untrack(() => !task) && !workspacePageLocation().key);
    let error = $state(''), loading = $state(false), visibleRefresh = $state(false), query = $state(filters?.activityQuery ?? '');
    let activeTab = $state<'all' | 'attention' | 'background'>(filters?.activityTab ?? 'all');
    onDestroy(() => {
        if (filters) { filters.activityTab = activeTab; filters.activityQuery = query; }
    });
    const source = $derived(activeTab === 'background' ? 'background' : '');
    const needsResponse = $derived(activeTab === 'attention');
    const queryKey = () => JSON.stringify([$locale, activityQueryKey(source, needsResponse, query, task?.id)]);
    const initialKey = untrack(() => queryKey());
    const initialCached = activityCache.get(initialKey);
    let entries = $state<ActivityEntry[]>(initialCached?.entries ?? []), cursor = $state<ActivityCursor | null>(initialCached?.cursor ?? null);
    let hasCached = $state(Boolean(initialCached)), attentionCount = $state(initialCached?.attentionCount ?? 0);
    let detail = $state<ActivityDetail | null>(null), detailError = $state(''), detailLoading = $state(false), retryMore = $state(false);
    let searchInput = $state<HTMLInputElement>();
    let selected = $state<ActivityOwner | null>(null), dialog = $state<HTMLDialogElement>();
    const filtered = $derived(Boolean(task || activeTab !== 'all' || query.trim()));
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
    function openAutomations(event: MouseEvent) {
        if (event.button !== 0 || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
        event.preventDefault();
        onopen('/automations');
    }
    const clearFilters = () => {
        const wasSearching = Boolean(query.trim());
        activeTab = 'all';
        query = '';
        if (task) onclear();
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
                body: JSON.stringify({ locale: $locale, automation_id: task?.id ?? null, source: source || null, needs_response: needsResponse, query: query.trim(), cursor: more ? cursor : null, limit: 40 }),
            });
            if (!disposed && !request.signal.aborted && queryKey() === key) {
                const nextEntries = more ? Array.from(new Map([...entries, ...response.entries].map(e => [e.run_id, e])).values()) : response.entries;
                entries = nextEntries;
                const nextAttentionCount = !task && (activeTab === 'all' || activeTab === 'attention') && !query.trim()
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

    async function markRead(which: { id?: string; all?: boolean }) {
        try { await markCoreNotificationsRead(which); await load(); }
        catch (cause) { if (!disposed) error = activityErrorKey(cause); }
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
            const target = (entry.opens === 'review' ? '/workspace-review' : executionConversationRoute(entry.conversation_id)) + '?' +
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
    onCoreChange(['activity', 'automations', 'goals', 'notifications'], () => { if (entries.length <= 40) return load(); }, () => loading || !!selected);
    onMount(() => () => { disposed = true; clearTimeout(pendingRefresh); controller?.abort(); detailController?.abort(); });
</script>

<div class="activity-list" class:is-refreshing={visibleRefresh && loading && entries.length > 0} aria-busy={loading}>
    <div class="act-toolbar">
        {#if task}
            <button type="button" class="act-task" aria-label={`${t($locale, 'activity.clear_filters')}: ${task.name}`} title={t($locale, 'activity.clear_filters')} onclick={clearFilters}>
                <PrototypeIcon name={conceptIcons.automations} size={14} /><span dir="auto">{task.name}</span><PrototypeIcon name="close" size={12} />
            </button>
        {:else}
        <div class="tabs act-tabs fill-phone" use:slideTabs={activeTab} role="tablist" aria-label={t($locale, 'activity.source')}>
            {#each TABS as [tabId, labelKey] (tabId)}
                <button type="button" role="tab" aria-selected={activeTab === tabId} class:selected={activeTab === tabId}
                    tabindex={activeTab === tabId ? 0 : -1} onclick={() => { activeTab = tabId; }}>
                    {t($locale, labelKey)}{#if tabId === 'attention' && attentionCount > 0}<span class="act-badge">{attentionCount}</span>{/if}
                </button>
            {/each}
        </div>
        {/if}
        <div class="act-search-wrap">
            <SearchField class="act-search" bind:input={searchInput} bind:value={query} maxlength={512} title={t($locale, 'activity.canonicalSearch')} label={t($locale, 'activity.canonicalSearch')} placeholder={t($locale, 'activity.search')} />
            <RefreshButton {loading} label={t($locale, 'activity.refresh')} refresh={() => { void load(false, true); }} />
            {#if !task && $unreadNotificationCount > 0}<button type="button" class="act-read-all" onclick={() => markRead({ all: true })}>{t($locale, 'notice.readAll')}</button>{/if}
        </div>
    </div>
    {#if showLoader && loading && entries.length === 0 && !hasCached}<p class="muted" role="status">{t($locale, 'shell.pageLoading')}</p>{/if}
    {#if error}<div class="act-glass-card is-failed" role="alert"><p class="error">{t($locale, error)}</p><button type="button" onclick={() => load(retryMore)}>{t($locale, 'activity.retry')}</button></div>{/if}

    {#snippet sectionGroup(titleKey: string, list: ActivityEntry[])}
        {#if list.length > 0}
            <section class="act-section">
                <h2 class="act-section-head">{t($locale, titleKey)}</h2>
                <div class="act-rows">
                    {#each list as entry (entry.run_id)}
                        {@const isFailed = runWentWrong(entry.status)}
                        {@const summary = activitySummaryText(entry)}
                        {@const target = activityExecutionTarget(entry)}
                        {@const said = isFailed || entry.status === 'skipped' || entry.status === 'cancelled' || task && entry.section === 'outcome'}
                        {@const read = entry.actions?.find(action => action.id === 'mark_read')}
                        <article class="act-row" class:unread={!!entry.notification_id}>
                            <button type="button" class="act-card-main" onclick={() => showDetail(entry)}>
                                <span class="act-dot" data-section={isFailed ? 'failed' : entry.section} aria-hidden="true"></span>
                                <strong class="act-card-title">{entry.title ? displayConversationTitle(entry.title, t($locale, 'shell.conversations.new')) : t($locale, 'chatConversations.untitled')}</strong>
                                {#if summary}<span class="act-card-summary">{summary}</span>{/if}
                                <span class="act-card-meta">{#if said}<span class:is-failed={isFailed}>{entry.status_text}</span>{' · '}{/if}{#if target}<span title={target}>{target}</span>{' · '}{/if}{#if (entry.count ?? 1) > 1}{`×${entry.count} · `}{/if}<time>{relativeTime(entry.created_at_ms, $locale)}</time></span>
                                {#if entry.section === 'running'}<span class="act-progress"><span class="act-progress-bar"></span></span>{/if}
                            </button>
                            {#if read}<button type="button" class="act-read" aria-label={`${read.label}: ${entry.title}`} title={read.label} onclick={() => markRead({ id: entry.notification_id })}><PrototypeIcon name="check" size={16} /></button>{/if}
                            <button type="button" class="act-pill-btn" title={entry.conversation_id ? t($locale, 'activity.openSource') : undefined} onclick={e => quickOpen(entry, e)}>
                                {t($locale, entry.opens === 'review' && entry.conversation_id ? 'chatInspector.review' : 'activity.action.open')}
                            </button>
                        </article>
                    {/each}
                </div>
            </section>
        {/if}
    {/snippet}

    {@render sectionGroup('activity.section.attention', attentionEntries)}
    {@render sectionGroup('activity.section.running', runningEntries)}
    {@render sectionGroup('activity.section.outcomes', outcomeEntries)}

    {#if hasCached && !error && !entries.length}
        {@const searching = Boolean(query.trim())}
        {@const titleKey = searching ? 'activity.no_matches'
            : task ? 'activity.guide.background'
            : activeTab === 'attention' ? 'activity.emptyResponse'
            : activeTab === 'background' ? 'activity.guide.background' : 'chatInspector.noActivity'}
        <section class="act-empty" aria-label={t($locale, 'shell.mobileActivity')}>
            <InformationEmpty icon={searching ? 'search' : conceptIcons.activity} title={t($locale, titleKey)} detail={filtered ? undefined : t($locale, 'activity.guide.detail')}>
                {#if !searching && !task && activeTab !== 'attention'}
                    <PageAction primary labelled icon={conceptIcons.automations} href="/automations" onclick={openAutomations} label={t($locale, 'activity.guide.automations')} />
                {/if}
                {#if filtered}<button type="button" onclick={clearFilters}>{t($locale, 'activity.clear_filters')}</button>{/if}
            </InformationEmpty>
        </section>
    {/if}
    {#if cursor && !error}<button type="button" class="act-pill-btn" disabled={loading} onclick={() => load(true)}>{t($locale, 'activity.loadMore')}</button>{/if}
</div>
<dialog bind:this={dialog} use:ownDialog use:dialogBackdropDismiss={close} oncancel={e => { e.preventDefault(); close(); }} onclose={() => { detailController?.abort(); selected = null; }} aria-label={t($locale, 'activity.detail')}>
    <div class="detail">
        <div class="detail-heading"><h2>{detail?.entry.title ? displayConversationTitle(detail.entry.title, t($locale, 'shell.conversations.new')) : t($locale, 'activity.detail')}</h2><button type="button" class="detail-close-btn" aria-label={t($locale, 'activity.close')} title={t($locale, 'activity.close')} onclick={close}><PrototypeIcon name="close" size={14} /></button></div>
        {#if detailLoading}<p role="status">{t($locale, 'activity.loading_detail')}</p>{/if}
        {#if detailError}<p role="alert" class="error">{t($locale, detailError)}</p>{#if selected}<button type="button" onclick={() => { if (selected) void showDetail(selected); }}>{t($locale, 'activity.retry')}</button>{/if}{/if}
        {#if detail}
            {@const detailTargetBadge = activityExecutionTarget(detail.entry)}
            <div class="detail-meta">
                <span class="status-pill" data-status={detail.entry.status}>{detail.entry.status_text}</span>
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
</dialog>

<style>
    .activity-list { display: grid; gap: 14px; grid-template-columns: minmax(0, 1fr); }
    .activity-list.is-refreshing .act-glass-card { opacity: 0.65; transition: opacity var(--motion-fast) ease; }
    .act-task { display: inline-flex; align-items: center; gap: 7px; min-width: 0; max-width: 100%; min-height: 34px; padding: 0 11px; border-radius: 999px; font-size: var(--text-button); font-weight: 550; }
    .act-task > span { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .act-toolbar { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 20px 12px; }
    .act-badge { display: inline-flex; align-items: center; justify-content: center; min-width: 18px; height: 18px; padding: 0 5px; border-radius: 999px; font-size: var(--text-micro); font-weight: 600; color: var(--warning); background: color-mix(in srgb, var(--warning) 18%, transparent); }
    .act-search-wrap { display: flex; position: relative; align-items: center; gap: 8px; flex: 1; min-width: min(240px, 100%); }
    .act-tabs + .act-search-wrap { flex-basis: 100%; }
    .act-section { display: grid; gap: 10px; }
    .act-section-head { margin: 0; padding-inline: 2px; font-size: var(--text-detail); font-weight: 600; color: var(--muted); }
    .act-dot { width: 8px; height: 8px; border-radius: 50%; flex: none; display: inline-block; }
    .act-dot[data-section="outcome"] { background: color-mix(in srgb, var(--content) 20%, transparent); }
    .unread .act-dot { background: var(--info); }
    .act-dot[data-section="attention"] { background: var(--warning); }
    .act-dot[data-section="running"] { background: var(--success); box-shadow: 0 0 0 3px color-mix(in srgb, var(--success) 24%, transparent); }
    .act-dot[data-section="failed"] { background: color-mix(in srgb, var(--danger) 55%, transparent); }
    .unread .act-dot[data-section="failed"] { background: var(--danger); }
    .act-read { flex: none; display: inline-grid; place-items: center; width: 34px; height: 34px; min-height: 34px; margin-inline-end: -8px; padding: 0; border-radius: 999px; border-color: transparent; background: transparent; box-shadow: none; color: var(--muted); }
    .act-read-all { flex: none; min-height: 34px; padding: 0 10px; border-color: transparent; background: transparent; box-shadow: none; color: var(--muted); font-size: var(--text-detail); font-weight: 500; white-space: nowrap; }
    @media (hover: hover) { :is(.act-read, .act-read-all):hover { background: var(--row-hover); border-color: transparent; color: var(--content); } }
    .act-rows { overflow: hidden; border-radius: var(--panel-radius); background: var(--surface); }
    .act-row { display: flex; align-items: center; gap: 14px; padding-inline-end: 16px; }
    .act-row + .act-row { border-top: 1px solid var(--row-divider); }
    .act-glass-card { display: flex; align-items: center; justify-content: space-between; gap: 14px; padding: 14px 16px; min-width: 0; border-radius: var(--panel-radius); background: var(--surface); border: 1px solid var(--row-divider); transition: background-color var(--motion-fast) ease; }
    .act-glass-card.is-failed { border-color: color-mix(in srgb, var(--danger) 40%, var(--glass-rim)); }
    .act-card-main {
        flex: 1; min-width: 0; display: grid; grid-template-columns: 8px minmax(0, 1fr); gap: 3px 10px; padding-block: 13px; padding-inline: 16px 0;
        border: 0; border-radius: 0; background: transparent; box-shadow: none; color: var(--content); text-align: start;
    }
    .act-card-main:is(:hover, :active):not(:disabled) { background: transparent; border-color: transparent; }
    @media (hover: hover) { .act-row:has(> .act-card-main:hover) { background: var(--row-hover); } }
    .act-card-main > :not(.act-dot) { grid-column: 2; }
    .act-card-main > .act-dot { grid-row: 1; margin-top: 6px; }
    .act-card-title { grid-row: 1; font-size: var(--text-section); font-weight: 600; line-height: 1.4; overflow-wrap: anywhere; display: -webkit-box; line-clamp: 2; -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; }
    .act-card-summary { font-size: var(--text-detail); font-weight: 400; line-height: 1.5; color: var(--muted); display: -webkit-box; line-clamp: 2; -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; overflow-wrap: anywhere; }
    .act-card-meta { font-size: var(--text-caption); font-weight: 400; line-height: 1.5; color: var(--muted); font-variant-numeric: tabular-nums; overflow-wrap: anywhere; }
    .act-card-meta .is-failed { color: var(--danger); font-weight: 550; }
    .act-target-badge { padding: 2px 8px; border-radius: 999px; background: var(--panel); color: var(--muted); font-size: var(--text-caption); overflow-wrap: anywhere; }
    .act-progress { display: block; margin-top: 4px; height: 4px; border-radius: 999px; background: var(--border); overflow: hidden; }
    .act-progress-bar { display: block; width: 45%; height: 100%; border-radius: 999px; background: var(--success); animation: act-indeterminate 1.4s ease-in-out infinite; }
    @keyframes act-indeterminate { 0% { transform: translateX(-100%); } 100% { transform: translateX(260%); } }
    .act-pill-btn { min-height: 34px; padding: 0 13px; border-radius: var(--button-radius); font-size: var(--text-button); font-weight: 550; white-space: nowrap; }
    .act-pill-btn.is-primary { background: var(--primary-bg); border-color: var(--primary-border); color: var(--on-primary-btn, var(--on-primary)); }
    button.act-pill-btn.is-primary:hover:not(:disabled), button.act-pill-btn.is-primary:active:not(:disabled) { background: var(--primary-hover-bg); border-color: var(--primary-hover-border); color: var(--on-primary-btn, var(--on-primary)); }
    .execution-facts, .detail { display: grid; gap: 16px; }
    .execution-facts dt { color: var(--muted); font-size: var(--text-caption); margin-bottom: 6px; }
    .execution-facts dd { margin: 0; overflow-wrap: anywhere; }
    .detail-meta { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; }
    .status-pill { display: inline-flex; align-items: center; padding: 2px 8px; border-radius: 999px; font-size: var(--text-caption); font-weight: 500; background: var(--panel); color: var(--muted); white-space: nowrap; }
    .status-pill[data-status="completed"] { color: var(--success); background: color-mix(in srgb, var(--success) 12%, transparent); }
    .status-pill:is([data-status="failed"], [data-status="blocked"], [data-status="incomplete"]) { color: var(--danger); background: color-mix(in srgb, var(--danger) 12%, transparent); }
    .status-pill[data-status="running"] { color: var(--accent); background: var(--accent-subtle); }
    .attention-pill { color: var(--warning); background: color-mix(in srgb, var(--warning) 14%, transparent); font-weight: 600; }
    .execution-details { display: grid; gap: 12px; padding-top: 10px; }
    .scope { color: var(--muted); font-size: var(--text-detail); margin: 0; }
    .detail-heading { display: flex; align-items: start; justify-content: space-between; gap: 12px; }
    .detail-heading h2 { min-width: 0; margin: 0; overflow-wrap: anywhere; }
    .detail-heading > button { flex: none; white-space: nowrap; }
    .detail-close-btn { display: inline-grid; place-items: center; width: 32px; height: 32px; min-width: 32px; min-height: 32px; padding: 0; border-radius: 999px; border: 1px solid var(--control-border); background: transparent; color: var(--muted); cursor: pointer; transition: background-color var(--motion-fast) ease, color var(--motion-fast) ease; }
    .detail-close-btn:hover { background: var(--composer-pill-hover-bg); color: var(--content); }
    .explanation { white-space: pre-wrap; overflow-wrap: anywhere; }
    dialog { width: min(760px, calc(100vw - 24px)); }
    @media (max-width: 760px) { .act-toolbar { row-gap: 12px; } }
    @media (pointer: coarse), (max-width: 760px) { .act-pill-btn, .act-read-all { min-height: 44px; } .act-read { width: 44px; height: 44px; } .detail-close-btn { width: 44px; height: 44px; min-width: 44px; min-height: 44px; } }
</style>
