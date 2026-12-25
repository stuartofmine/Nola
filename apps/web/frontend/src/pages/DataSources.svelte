<script module lang="ts">
    import type { DataSource, SourceUsage } from '../lib/dataSources';
    import type { MemoryRecord } from '../lib/memoryCenter';
    import type { ChatConversation } from '../lib/chatConversations';
    let cachedSources: DataSource[] = [], cachedSourcesLoaded = false, cachedUsage: SourceUsage[] = [], cachedUsageLoaded = false;
    let cachedMemories: MemoryRecord[] = [], cachedMemoriesLoaded = false, cachedConversations: ChatConversation[] = [], cachedConversationsLoaded = false;
</script>

<script lang="ts">
    import PluginOrigin from '../components/PluginOrigin.svelte';
    import { onMount, tick } from 'svelte';
    import { api as unscopedApi, ApiError, errorMessage } from '../lib/api';
    import { conversationHref } from '../lib/conversations';
    import { listV2Conversations } from '../lib/v2Chat';
    import { memoryRecords, memoryView } from '../lib/memoryCenter';
    import { DataSourceError, newSourceId, parseSources, parseUsage, sourceDraft, sourcePayload, sourceReceipt, deletionReceipt, sourceState, disclosureKey, replaceSource, sourcePolicies, sourceKinds, imapProviderPresets, mobileInformationTabs } from '../lib/dataSources';
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    import { locale, t } from '../lib/i18n';
    import { latestRequest } from '../lib/latestRequest';
    import { resultTime } from '../lib/results';
    import { sourceKindLabel } from '../lib/sourceKindLabel';
    import { workspaceBeforeUnload, workspaceDialog, workspacePageApi, workspacePageLocation } from '../lib/workspacePageLocation';
    import ConfirmationDialog from '../components/ConfirmationDialog.svelte';
    import InformationKnowledge from '../components/InformationKnowledge.svelte';
    import MemoryCenter from '../components/MemoryCenter.svelte';
    import MemoryEditor from '../components/MemoryEditor.svelte';
    import PrototypeIcon from '../components/PrototypeIcon.svelte';
    import RefreshButton from '../components/RefreshButton.svelte';

    const api = workspacePageApi(unscopedApi), ownDialog = workspaceDialog(), pageLocation = workspacePageLocation();
    const hostedInWorkspace = Boolean(pageLocation.key);
    type InformationTab = 'overview' | 'knowledge' | 'sources' | 'memory' | 'usage';
    const desktopTabs: InformationTab[] = ['knowledge', 'sources', 'memory', 'usage'];
    const policyKeys: Record<string, string> = { defaultEnabled: 'default', conversationOptIn: 'opt_in', askWhenRelevant: 'ask', blocked: 'blocked' };
    const locationPlaceholders: Record<string, string> = { http: 'https://example.com/data.json', rss: 'https://example.com/feed.xml', sqlite: '~/data/app.sqlite', git: '~/projects/my-repo', imap: 'imap.gmail.com:993', localFolder: '~/Documents/notes', directory: '~/Documents/notes' };
    const locationHintKeys: Record<string, string> = { http: 'data_sources.form.http_hint', rss: 'data_sources.form.rss_hint', sqlite: 'data_sources.form.sqlite_hint', git: 'data_sources.form.git_hint', imap: 'data_sources.form.imap_hint' };

    let viewportWidth = $state(window.innerWidth);
    let confirmation: ConfirmationDialog, dialog: HTMLDialogElement;
    let sources = $state<DataSource[]>(cachedSources), usage = $state<SourceUsage[]>(cachedUsage);
    let memories = $state<MemoryRecord[]>(cachedMemories), conversations = $state<ChatConversation[]>(cachedConversations);
    let memoriesLoaded = $state(cachedMemoriesLoaded), conversationsLoaded = $state(cachedConversationsLoaded);
    let memoriesLoading = $state(false), conversationsLoading = $state(false);
    let hubQuery = $state(''), quickAddOpen = $state(false), addingMemory = $state(false);
    let quickAddWrap = $state<HTMLDivElement>();
    const tabs = $derived<readonly InformationTab[]>(viewportWidth <= 760 ? mobileInformationTabs : desktopTabs);
    const connectedCount = $derived(1 + sources.filter(item => { const state = sourceState(item); return state === 'verified' || state === 'empty'; }).length);
    const trimmedHubQuery = $derived(hubQuery.trim());
    const normalizedHubQuery = $derived(trimmedHubQuery.toLocaleLowerCase($locale));
    const filteredHubSources = $derived(normalizedHubQuery ? sources.filter(item =>
        [item.name, item.location, item.kind, sourceKindLabel(item.kind, $locale)].some(v => v.toLocaleLowerCase($locale).includes(normalizedHubQuery))
    ) : []);
    const filteredHubMemories = $derived(normalizedHubQuery ? memoryView(memories, trimmedHubQuery, $locale) : []);
    const filteredHubConversations = $derived(normalizedHubQuery ? conversations.filter(item =>
        (item.title || '').toLocaleLowerCase($locale).includes(normalizedHubQuery)
    ) : []);
    type HubHighlight = { tagKey: string; title: string; timestampMs: number; tab: InformationTab };
    const latestHighlight = $derived.by<HubHighlight | null>(() => {
        let best: HubHighlight | null = null;
        const consider = (candidate: HubHighlight) => {
            if (!candidate.title.trim()) return;
            if (!best || candidate.timestampMs > best.timestampMs) best = candidate;
        };
        for (const item of memories) {
            const ts = Date.parse(item.updated_at || item.created_at);
            consider({ tagKey: 'data_sources.hub.tag.memory', title: (item.summary || item.content).trim(), timestampMs: Number.isFinite(ts) ? ts : 0, tab: 'memory' });
        }
        for (const item of usage) {
            const ts = Date.parse(item.usedAt);
            consider({ tagKey: 'data_sources.hub.tag.data', title: (item.sourceTitle || item.purpose || item.sourceId).trim(), timestampMs: Number.isFinite(ts) ? ts : 0, tab: 'usage' });
        }
        for (const item of conversations) {
            const ts = Date.parse(item.updatedAt || item.createdAt);
            const title = (item.title || '').trim();
            if (title) consider({ tagKey: 'data_sources.hub.tag.knowledge', title, timestampMs: Number.isFinite(ts) ? ts : 0, tab: 'knowledge' });
        }
        return best;
    });
    function compactRelativeTime(tsMs: number): string {
        if (!Number.isFinite(tsMs) || tsMs <= 0) return '';
        const diffSec = Math.round((tsMs - Date.now()) / 1000);
        const absSec = Math.abs(diffSec);
        try {
            const rtf = new Intl.RelativeTimeFormat($locale, { numeric: 'auto', style: 'narrow' });
            if (absSec < 60) return rtf.format(0, 'minute');
            if (absSec < 3600) return rtf.format(Math.round(diffSec / 60), 'minute');
            if (absSec < 86400) return rtf.format(Math.round(diffSec / 3600), 'hour');
            if (absSec < 86400 * 7) return rtf.format(Math.round(diffSec / 86400), 'day');
        } catch { /* fallback below */ }
        return new Date(tsMs).toLocaleDateString($locale, { month: 'short', day: 'numeric' });
    }
    function sourceDotKind(source: DataSource): 'ok' | 'warn' | 'idle' {
        const state = sourceState(source);
        if (state === 'failed') return 'warn';
        if (state === 'verified' || state === 'empty') return 'ok';
        return 'idle';
    }
    function sourceStatusHint(source: DataSource): string {
        const state = sourceState(source);
        if (state === 'failed') return t($locale, 'data_sources.hub.needs_attention');
        if (state === 'verified') {
            const validated = source.validationContract?.validatedAt ? Date.parse(source.validationContract.validatedAt) : NaN;
            return Number.isFinite(validated) ? compactRelativeTime(validated) : t($locale, 'data_sources.hub.synced');
        }
        if (state === 'empty') return t($locale, 'data_sources.hub.synced');
        return t($locale, `data_sources.state.${state}`);
    }
    function tabAt(url: URL, width: number): InformationTab {
        const requested = url.searchParams.get('tab'), compact = width <= 760;
        if (requested === 'activity' || requested === 'usage') return 'usage';
        return (compact ? mobileInformationTabs : desktopTabs).find(item => item === requested) ?? (compact ? 'overview' : 'sources');
    }
    const initialTab = tabAt(pageLocation.read(), window.innerWidth);
    let tab = $state<InformationTab>(initialTab), memoryVisited = $state(initialTab === 'memory'), knowledgeVisited = $state(initialTab === 'knowledge');
    let heading = $state<HTMLHeadingElement>(), directory = $state<HTMLElement>();
    let sourcesLoaded = $state(cachedSourcesLoaded), usageLoaded = $state(cachedUsageLoaded), sourcesLoading = $state(false), usageLoading = $state(false);
    let sourcesError = $state<unknown>(), usageError = $state<unknown>(), formError = $state<unknown>();
    let notice = $state(''), operation = $state(''), confirming = $state(false), editorId = $state('');
    let existing = $state<DataSource>(), draft = $state(sourceDraft()), baseline = $state('');
    let disposed = false, editorVersion = 0, sourcesVersion = 0, usageVersion = 0, editorOpener: HTMLElement | undefined;
    const sourceRead = latestRequest<DataSource[]>(), usageRead = latestRequest<SourceUsage[]>();
    const memoryRead = latestRequest<MemoryRecord[]>(), conversationRead = latestRequest<ChatConversation[]>();
    const busy = $derived(!!operation || confirming);
    const dirty = $derived(!!editorId && JSON.stringify(draft) !== baseline);

    const message = (error: unknown) => error instanceof DataSourceError ? t($locale, error.key) : errorMessage(error);
    const policyKey = (policy: string, hint = false) => `data_sources.policy.${policyKeys[policy]}${hint ? '_hint' : ''}`;
    const tabLabel = (item: InformationTab) => item === 'knowledge' ? 'chatKnowledge.knowledgePoints' : item === 'memory' && viewportWidth <= 760 ? 'memoryCenter.title' : `data_sources.tab.${item}`;
    const tabHint = (item: InformationTab) => item === 'overview' ? 'shell.informationOverviewHint' : item === 'usage' ? 'data_sources.section.usage_hint' : `shell.informationRow.${item}.hint`;

    function selectTab(next: InformationTab, updateLocation = true) {
        if (next !== tab && !editorId) { notice = ''; formError = undefined; }
        tab = next; readSection(next);
        if (next === 'memory') memoryVisited = true;
        if (next === 'knowledge') knowledgeVisited = true;
        if (updateLocation && pageLocation.active()) {
            const target = pageLocation.read();
            if (next === 'overview') target.searchParams.delete('tab'); else target.searchParams.set('tab', next);
            pageLocation.replace(target);
        }
    }
    function resizeSections() {
        const width = window.innerWidth, crossed = (width <= 760) !== (viewportWidth <= 760);
        viewportWidth = width;
        if (crossed) selectTab(tabAt(pageLocation.read(), width), false);
    }
    function focusSection(previous: InformationTab) {
        void tick().then(() => {
            if (!disposed && pageLocation.active() && viewportWidth <= 760)
                (tab === 'overview' ? directory?.querySelector<HTMLAnchorElement>(`a[href$="tab=${previous}"]`) : heading)?.focus({ preventScroll: true });
        });
    }
    function restoreSection() {
        if (pageLocation.key || location.pathname !== '/data-sources') return;
        viewportWidth = window.innerWidth;
        const next = tabAt(pageLocation.read(), viewportWidth);
        if (next === tab) return;
        const previous = tab;
        if (previous !== 'overview' && next === 'overview') {
            const modal = document.activeElement?.closest<HTMLDialogElement>('dialog:modal') ?? document.querySelector<HTMLDialogElement>('dialog:modal');
            if (modal) {
                history.forward();
                if (typeof modal.requestClose === 'function') modal.requestClose();
                else if (modal.dispatchEvent(new Event('cancel', { cancelable: true }))) modal.close();
                return;
            }
        }
        selectTab(next, false); focusSection(previous);
    }
    function showDirectory() {
        if (!pageLocation.key && history.state?.nolaInformationSection) { history.back(); return; }
        const previous = tab; selectTab('overview'); focusSection(previous);
    }
    function openInformation(event: MouseEvent, item: InformationTab) {
        if (event.button !== 0 || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
        event.preventDefault();
        if (!pageLocation.key) history.pushState({ ...history.state, nolaInformationSection: true }, '', (event.currentTarget as HTMLAnchorElement).href);
        selectTab(item); focusSection('overview');
        if (!pageLocation.key) window.scrollTo(0, 0);
    }
    function tabKey(event: KeyboardEvent, index: number) {
        if (event.altKey || event.ctrlKey || event.metaKey) return;
        const next = event.key === 'ArrowRight' ? (index + 1) % tabs.length : event.key === 'ArrowLeft' ? (index + tabs.length - 1) % tabs.length : event.key === 'Home' ? 0 : event.key === 'End' ? tabs.length - 1 : null;
        if (next === null) return;
        event.preventDefault(); selectTab(tabs[next]);
        (event.currentTarget as HTMLElement).parentElement?.querySelectorAll<HTMLButtonElement>('[role="tab"]')[next]?.focus();
    }
    function applyImapPreset(preset: typeof imapProviderPresets[number]) {
        if (!draft.name.trim()) draft.name = preset.label;
        draft.location = preset.host; draft.imapMailbox = preset.mailbox;
    }
    async function loadSources() {
        if (disposed) return;
        const version = ++sourcesVersion; sourcesLoading = true;
        try {
            const value = await sourceRead.run(async signal => parseSources(await api('/api/data-sources', { signal })));
            if (value && !disposed) { sources = cachedSources = value; sourcesLoaded = cachedSourcesLoaded = true; sourcesError = undefined; }
        } catch (cause) { if (!disposed && version === sourcesVersion) sourcesError = cause; }
        finally { if (!disposed && version === sourcesVersion) sourcesLoading = false; }
    }
    async function loadUsage() {
        if (disposed) return;
        const version = ++usageVersion; usageLoading = true;
        try {
            const value = await usageRead.run(async signal => parseUsage(await api('/api/data-sources/usage', { signal })));
            if (value && !disposed) { usage = cachedUsage = value; usageLoaded = cachedUsageLoaded = true; usageError = undefined; }
        } catch (cause) { if (!disposed && version === usageVersion) usageError = cause; }
        finally { if (!disposed && version === usageVersion) usageLoading = false; }
    }
    async function loadMemories() {
        if (disposed || memoriesLoading) return;
        memoriesLoading = true;
        try {
            const value = await memoryRead.run(async signal => memoryRecords(await api('/api/memory', { signal })));
            if (value && !disposed) { memories = cachedMemories = value; memoriesLoaded = cachedMemoriesLoaded = true; }
        } catch { /* keep cached state on overview */ }
        finally { if (!disposed) memoriesLoading = false; }
    }
    async function loadConversations() {
        if (disposed || conversationsLoading) return;
        conversationsLoading = true;
        try {
            const value = await conversationRead.run(async signal => listV2Conversations(signal));
            if (value && !disposed) { conversations = cachedConversations = value; conversationsLoaded = cachedConversationsLoaded = true; }
        } catch { /* keep cached state on overview */ }
        finally { if (!disposed) conversationsLoading = false; }
    }
    function cancelReads() { sourceRead.cancel(); usageRead.cancel(); memoryRead.cancel(); conversationRead.cancel(); ++sourcesVersion; ++usageVersion; sourcesLoading = usageLoading = memoriesLoading = conversationsLoading = false; }
    function readSection(section: InformationTab) {
        if (busy) return;
        if (section === 'overview') {
            if (!sourcesLoaded && !sourcesLoading) void loadSources();
            if (!usageLoaded && !usageLoading) void loadUsage();
            if (!memoriesLoaded && !memoriesLoading) void loadMemories();
            if (!conversationsLoaded && !conversationsLoading) void loadConversations();
            return;
        }
        if (section === 'sources' && !sourcesLoaded && !sourcesLoading) void loadSources();
        if (section === 'usage' && !usageLoaded && !usageLoading) void loadUsage();
    }
    function handleWindowPointerDown(event: PointerEvent) {
        if (quickAddOpen && quickAddWrap && !quickAddWrap.contains(event.target as Node)) quickAddOpen = false;
    }
    function handleWindowKeyDown(event: KeyboardEvent) {
        if (quickAddOpen && event.key === 'Escape') quickAddOpen = false;
    }
    onMount(() => {
        if (tab === 'overview' && viewportWidth <= 760) readSection('overview');
        else if (tab === 'sources') void loadSources();
        else if (tab === 'usage') void loadUsage();
        return () => { disposed = true; ++editorVersion; cancelReads(); };
    });
    async function edit(source?: DataSource) {
        if (busy || editorId) return;
        editorOpener = document.activeElement instanceof HTMLElement ? document.activeElement : undefined;
        ++editorVersion; existing = source ? structuredClone($state.snapshot(source)) : undefined;
        try { editorId = source?.id ?? newSourceId(); } catch (cause) { formError = cause; notice = 'data_sources.error.mutation'; return; }
        draft = sourceDraft(source); baseline = JSON.stringify(draft); formError = undefined; notice = '';
        await tick(); if (!disposed) dialog.showModal();
    }
    function closeNow() {
        dialog.close(); editorId = ''; existing = undefined; formError = undefined; ++editorVersion;
        const opener = editorOpener; editorOpener = undefined;
        void tick().then(() => { if (!disposed && pageLocation.active() && opener?.isConnected) opener.focus(); });
    }
    async function close(event?: Event) {
        event?.preventDefault(); if (busy) return;
        const version = editorVersion;
        if (dirty) {
            confirming = true;
            const approved = await confirmation.ask({ title: t($locale, 'data_sources.discard.title'), description: t($locale, 'data_sources.discard.body'), confirmLabel: t($locale, 'data_sources.discard.confirm'), destructive: true });
            confirming = false;
            if (!approved || disposed || version !== editorVersion) return;
        }
        closeNow();
    }
    async function mutate(kind: 'save' | 'test' | 'index' | 'delete', source?: DataSource) {
        if (busy || disposed) return;
        const id = kind === 'test' || kind === 'index' ? source?.id : editorId;
        if (!id) return;
        const revision = (source ?? existing)?.revision;
        let payload: Record<string, unknown> | undefined = revision ? { expected_revision: revision } : undefined;
        if (kind === 'save') { try { payload = { ...payload, ...sourcePayload(draft), id }; } catch (cause) { formError = cause; return; } }
        if (kind === 'delete') {
            const version = editorVersion; confirming = true;
            const approved = await confirmation.ask({ title: t($locale, 'data_sources.delete.title'), description: t($locale, 'data_sources.delete.body'), confirmLabel: t($locale, 'data_sources.action.delete'), destructive: true });
            confirming = false;
            if (!approved || disposed || version !== editorVersion || editorId !== id) return;
        }
        cancelReads(); operation = kind; formError = undefined; notice = '';
        try {
            const path = `/api/data-sources/${encodeURIComponent(id)}`;
            const suffix = kind === 'delete' ? `?expected_revision=${revision}` : kind === 'test' ? '/test' : kind === 'index' ? '/index' : '';
            const response = await api(kind === 'save' && !existing ? '/api/data-sources' : path + suffix, {
                method: kind === 'delete' ? 'DELETE' : kind === 'save' && existing ? 'PATCH' : 'POST',
                ...(payload && kind !== 'delete' ? { body: JSON.stringify(payload) } : {}),
            });
            if (disposed) return;
            if (kind === 'delete') { deletionReceipt(response, id); sources = sources.filter(i => i.id !== id); notice = 'data_sources.success.deleted'; }
            else if (kind === 'index') { notice = 'data_sources.success.indexed'; }
            else {
                const saved = sourceReceipt(response, id); sources = replaceSource(sources, saved);
                if (saved.lastError || saved.validationContract?.validationState === 'failed') {
                    if (kind === 'save') existing = saved;
                    formError = new DataSourceError('data_sources.error.validationSaved');
                    if (kind === 'test') notice = 'data_sources.state.failed';
                    return;
                }
                notice = kind === 'test' ? 'data_sources.success.tested' : 'data_sources.success.saved';
            }
            if (kind === 'save' || kind === 'delete') closeNow();
        } catch (cause) {
            if (disposed) return;
            if (cause instanceof ApiError && cause.status === 409) { formError = new DataSourceError('data_sources.error.conflict'); if (!editorId) notice = 'data_sources.error.conflict'; }
            else { formError = cause; notice = 'data_sources.error.mutation'; }
        } finally {
            if (!disposed) { operation = 'refresh'; await Promise.all([loadSources(), usageLoaded || tab === 'usage' ? loadUsage() : undefined]); operation = ''; readSection(tab); }
        }
    }
    const beforeUnload = workspaceBeforeUnload(() => Boolean(dirty || operation));
</script>

<svelte:window onresize={resizeSections} onbeforeunload={beforeUnload} onpopstate={restoreSection} onpointerdown={handleWindowPointerDown} onkeydown={handleWindowKeyDown} />
<svelte:head>{#if pageLocation.active()}<title>{t($locale, 'data_sources.header.title')} — Nola</title>{/if}</svelte:head>
<ConfirmationDialog bind:this={confirmation} />
{#if addingMemory}<MemoryEditor onclose={() => { addingMemory = false; }} onrefresh={loadMemories} />{/if}
{#snippet usageItems(records: SourceUsage[])}
    {#each records as record, index (`${record.id}:${index}`)}
        <article class="source"><div class="row between"><strong>{record.sourceTitle || record.sourceId}</strong><span>{t($locale, disclosureKey(record))}</span></div><p>{record.purpose}</p><p class="muted">{t($locale, 'data_sources.usage.consumer')}: {record.consumer} · {resultTime(record.usedAt, $locale)}</p>{#if record.conversationId}<a class="button" href={conversationHref(record.conversationId)}>{t($locale, 'data_sources.usage.conversation')}</a>{/if}</article>
    {:else}<p class="muted">{t($locale, 'data_sources.usage.empty')}</p>{/each}
{/snippet}
{#if viewportWidth <= 760 && tab !== 'overview'}<div class="information-back"><button type="button" onclick={showDirectory}><PrototypeIcon name="back" size={18} />{t($locale, 'shell.information')}</button></div>{/if}
{#if !hostedInWorkspace || viewportWidth <= 760}
<header class="page-header" class:mobile-overview={viewportWidth <= 760 && tab === 'overview'}>
    <div>
        <h1 tabindex="-1" bind:this={heading} id={viewportWidth <= 760 ? `data-tab-${tab}` : undefined}>{t($locale, tab !== 'overview' ? tabLabel(tab) : 'shell.information')}</h1>
        {#if !(viewportWidth <= 760 && tab === 'overview')}<p class="muted">{t($locale, tabHint(tab))}</p>{/if}
    </div>
    <div class="actions page-actions">
        {#if tab === 'sources'}
            <button type="button" class="primary" disabled={busy || !sourcesLoaded} onclick={() => edit()}>{t($locale, 'data_sources.action.add')}</button>
        {:else if viewportWidth <= 760 && tab === 'overview'}
            <div class="hub-quick-add" bind:this={quickAddWrap}>
                <button type="button" class="hub-circle-btn" aria-label={t($locale, 'data_sources.hub.quick_add')} aria-expanded={quickAddOpen} aria-haspopup="menu" onclick={() => { quickAddOpen = !quickAddOpen; }}>
                    <PrototypeIcon name="plus" size={18} />
                </button>
                {#if quickAddOpen}
                    <div class="hub-quick-menu" role="menu">
                        <button type="button" role="menuitem" onclick={() => { quickAddOpen = false; addingMemory = true; }}>
                            <PrototypeIcon name="person" size={16} />
                            <span>{t($locale, 'data_sources.hub.add_memory')}</span>
                        </button>
                        <button type="button" role="menuitem" disabled={busy} onclick={() => { quickAddOpen = false; void edit(); }}>
                            <PrototypeIcon name="folder" size={16} />
                            <span>{t($locale, 'data_sources.action.add')}</span>
                        </button>
                    </div>
                {/if}
            </div>
        {/if}
    </div>
</header>
{/if}
<div class="content management-content" class:mobile-overview={viewportWidth <= 760 && tab === 'overview'} class:hosted-in-workspace={hostedInWorkspace && viewportWidth > 760}>
    {#if viewportWidth <= 760 && tab === 'overview'}
        <div class="hub-search-pill">
            <span class="hub-search-icon" aria-hidden="true"><PrototypeIcon name="search" size={16} /></span>
            <input type="search" bind:value={hubQuery} maxlength="256" aria-label={t($locale, 'data_sources.hub.search_placeholder')} placeholder={t($locale, 'data_sources.hub.search_placeholder')} />
            {#if trimmedHubQuery}
                <button type="button" class="hub-search-clear" aria-label={t($locale, 'data_sources.hub.clear_search')} onclick={() => { hubQuery = ''; }}>
                    <PrototypeIcon name="close" size={14} />
                </button>
            {/if}
        </div>
        <nav bind:this={directory} class="information-navigation info-hub-nav" aria-label={t($locale, 'shell.information')}>
            {#if trimmedHubQuery}
                <div class="hub-search-results">
                    {#if filteredHubSources.length > 0}
                        <section class="hub-glass-card hub-result-group">
                            <h2 class="hub-group-label">{t($locale, 'data_sources.hub.sources_title')}</h2>
                            <div class="hub-source-list">
                                {#each filteredHubSources as source (source.id)}
                                    {@const dot = sourceDotKind(source)}
                                    <a class="hub-source-row" href="/data-sources?tab=sources" onclick={e => openInformation(e, 'sources')}>
                                        <span class="hub-dot" class:is-ok={dot === 'ok'} class:is-warn={dot === 'warn'} aria-hidden="true"></span>
                                        <span class="hub-row-name">{source.name}</span>
                                        <span class="hub-row-meta" class:is-warn={dot === 'warn'}>{sourceStatusHint(source)}</span>
                                        <span class="hub-chevron" aria-hidden="true">›</span>
                                    </a>
                                {/each}
                            </div>
                        </section>
                    {/if}
                    {#if filteredHubMemories.length > 0}
                        <section class="hub-glass-card hub-result-group">
                            <h2 class="hub-group-label">{t($locale, 'memoryCenter.title')}</h2>
                            <div class="hub-source-list">
                                {#each filteredHubMemories.slice(0, 6) as item (item.id)}
                                    <a class="hub-source-row" href="/data-sources?tab=memory" onclick={e => openInformation(e, 'memory')}>
                                        <span class="hub-tag">{t($locale, 'data_sources.hub.tag.memory')}</span>
                                        <span class="hub-row-name">{item.summary || item.content}</span>
                                        <span class="hub-chevron" aria-hidden="true">›</span>
                                    </a>
                                {/each}
                            </div>
                        </section>
                    {/if}
                    {#if filteredHubConversations.length > 0}
                        <section class="hub-glass-card hub-result-group">
                            <h2 class="hub-group-label">{t($locale, 'chatKnowledge.knowledgePoints')}</h2>
                            <div class="hub-source-list">
                                {#each filteredHubConversations.slice(0, 6) as conv (conv.conversationId)}
                                    <a class="hub-source-row" href="/data-sources?tab=knowledge" onclick={e => openInformation(e, 'knowledge')}>
                                        <span class="hub-tag">{t($locale, 'data_sources.hub.tag.knowledge')}</span>
                                        <span class="hub-row-name">{conv.title || t($locale, 'chatConversations.untitled')}</span>
                                        <span class="hub-chevron" aria-hidden="true">›</span>
                                    </a>
                                {/each}
                            </div>
                        </section>
                    {/if}
                    {#if filteredHubSources.length === 0 && filteredHubMemories.length === 0 && filteredHubConversations.length === 0}
                        <div class="hub-glass-card hub-search-empty" role="status">
                            <p class="muted">{t($locale, 'activity.no_matches')}</p>
                        </div>
                    {/if}
                </div>
            {:else}
                <section class="hub-glass-card hub-hero-card">
                    <a class="hub-hero-head" href="/data-sources?tab=sources" onclick={e => openInformation(e, 'sources')}>
                        <span class="hub-hero-title">
                            <PrototypeIcon name="host" size={16} />
                            <strong>{t($locale, 'data_sources.hub.sources_title')}</strong>
                        </span>
                        <span class="hub-hero-count">{t($locale, 'data_sources.hub.connected_count', { count: connectedCount })}<span class="hub-chevron" aria-hidden="true">›</span></span>
                    </a>
                    <a class="hub-host-inset" href="/data-sources?tab=sources" onclick={e => openInformation(e, 'sources')}>
                        <span class="hub-host-icon" aria-hidden="true"><PrototypeIcon name="host" size={18} /></span>
                        <span class="hub-host-copy">
                            <span class="hub-host-name">
                                <strong>{t($locale, 'data_sources.hub.local_host')}</strong>
                                <span class="hub-dot is-ok" aria-hidden="true"></span>
                            </span>
                            <small>{t($locale, 'data_sources.hub.host_online')}</small>
                        </span>
                        <span class="hub-chevron" aria-hidden="true">›</span>
                    </a>
                    {#if sources.length > 0}
                        <div class="hub-source-list">
                            {#each sources.slice(0, 6) as source (source.id)}
                                {@const dot = sourceDotKind(source)}
                                <a class="hub-source-row" href="/data-sources?tab=sources" onclick={e => openInformation(e, 'sources')}>
                                    <span class="hub-dot" class:is-ok={dot === 'ok'} class:is-warn={dot === 'warn'} aria-hidden="true"></span>
                                    <span class="hub-row-name">{source.name}</span>
                                    <span class="hub-row-meta" class:is-warn={dot === 'warn'}>{sourceStatusHint(source)}</span>
                                    <span class="hub-chevron" aria-hidden="true">›</span>
                                </a>
                            {/each}
                        </div>
                    {:else if sourcesLoaded}
                        <a class="hub-source-row hub-source-empty-row" href="/data-sources?tab=sources" onclick={e => openInformation(e, 'sources')}>
                            <span class="hub-row-name muted">{t($locale, 'data_sources.empty.title')}</span>
                            <span class="hub-chevron" aria-hidden="true">›</span>
                        </a>
                    {/if}
                </section>

                <div class="hub-counters">
                    <a class="hub-glass-card hub-counter-card" href="/data-sources?tab=memory" onclick={e => openInformation(e, 'memory')}>
                        <span class="hub-counter-head">
                            <PrototypeIcon name="person" size={16} />
                            <span>{t($locale, 'memoryCenter.title')}</span>
                        </span>
                        <span class="hub-counter-foot">
                            <strong class="hub-counter-num">{memoriesLoaded ? memories.length : '—'}</strong>
                            <span class="hub-chevron" aria-hidden="true">›</span>
                        </span>
                    </a>
                    <a class="hub-glass-card hub-counter-card" href="/data-sources?tab=knowledge" onclick={e => openInformation(e, 'knowledge')}>
                        <span class="hub-counter-head">
                            <PrototypeIcon name="file" size={16} />
                            <span>{t($locale, 'chatKnowledge.knowledgePoints')}</span>
                        </span>
                        <span class="hub-counter-foot">
                            <strong class="hub-counter-num">{conversationsLoaded ? conversations.length : '—'}</strong>
                            <span class="hub-chevron" aria-hidden="true">›</span>
                        </span>
                    </a>
                </div>

                {#if latestHighlight}
                    <section class="hub-recent-section">
                        <div class="hub-recent-head">
                            <h2>{t($locale, 'data_sources.hub.recent_title')}</h2>
                            <a class="hub-recent-all" href="/data-sources?tab=usage" onclick={e => openInformation(e, 'usage')}>{t($locale, 'data_sources.hub.all')}<span class="hub-chevron" aria-hidden="true">›</span></a>
                        </div>
                        <a class="hub-glass-card hub-recent-row" href={`/data-sources?tab=${latestHighlight.tab}`} onclick={e => openInformation(e, latestHighlight.tab)}>
                            <span class="hub-tag">{t($locale, latestHighlight.tagKey)}</span>
                            <span class="hub-recent-title">{latestHighlight.title}</span>
                            {#if latestHighlight.timestampMs > 0}<span class="hub-recent-time">{compactRelativeTime(latestHighlight.timestampMs)}</span>{/if}
                            <span class="hub-chevron" aria-hidden="true">›</span>
                        </a>
                    </section>
                {/if}
            {/if}
        </nav>
    {/if}
    {#if viewportWidth > 760}
    <div class="data-toolbar">
        <div class="data-tabs" role="tablist" aria-label={t($locale, 'data_sources.header.title')}>
            {#each tabs as item, index}<button type="button" role="tab" id={`data-tab-${item}`} aria-controls={`data-panel-${item}`} aria-selected={tab === item} tabindex={tab === item ? 0 : -1} onclick={() => selectTab(item)} onkeydown={e => tabKey(e, index)}>{t($locale, tabLabel(item))}</button>{/each}
        </div>
        {#if hostedInWorkspace && tab === 'sources'}<div class="actions page-actions"><button type="button" class="primary" disabled={busy || !sourcesLoaded} onclick={() => edit()}>{t($locale, 'data_sources.action.add')}</button></div>{/if}
    </div>
    {/if}
    <div class="data-panel" id="data-panel-knowledge" role={viewportWidth <= 760 ? 'region' : 'tabpanel'} aria-labelledby="data-tab-knowledge" hidden={tab !== 'knowledge'}>{#if knowledgeVisited}<InformationKnowledge />{/if}</div>
    <div class="card data-panel sources-panel" id="data-panel-sources" role={viewportWidth <= 760 ? 'region' : 'tabpanel'} aria-labelledby="data-tab-sources" hidden={tab !== 'sources'} aria-busy={sourcesLoading || !!operation}>
        {#if notice && !editorId}<p role="status" class:error={!!formError}>{t($locale, notice)} {#if formError && message(formError) !== t($locale, notice)}{message(formError)}{/if}</p>{/if}
        <div class="row between"><h2>{t($locale, 'data_sources.section.sources')}</h2><RefreshButton disabled={busy} loading={sourcesLoading} refresh={loadSources} /></div>
        <p class="muted">{t($locale, 'data_sources.refresh_hint')}</p>
        {#if sourcesError}<div role="alert" class="error">{t($locale, 'data_sources.error.load')}{message(sourcesError)}{#if sourcesLoaded}<p>{t($locale, 'data_sources.stale')}</p>{/if}</div>{/if}
        {#if sourcesLoading && !sourcesLoaded}<p role="status">{t($locale, 'data_sources.status.loading')}</p>{/if}
        {#if operation === 'test'}<p role="status">{t($locale, 'data_sources.status.testing')}</p>{/if}
        {#if operation === 'index'}<p role="status">{t($locale, 'data_sources.status.indexing')}</p>{/if}
        {#if sourcesLoaded}
            {#each sources as source (source.id)}
                <article class="source">
                    <div class="source-heading">
                        <span class="source-icon"><PrototypeIcon name={source.kind === 'localFile' ? 'file' : 'folder'} size={18} /></span>
                        <div class="source-copy"><h2>{source.name}</h2><PluginOrigin id={source.id}/><p class="muted location">{source.location}</p></div>
                        <span class="source-state">{t($locale, `data_sources.state.${sourceState(source)}`)}</span>
                    </div>
                    <p>{Object.hasOwn(policyKeys, source.accessPolicy) ? t($locale, policyKey(source.accessPolicy)) : source.accessPolicy} · {sourceKindLabel(source.kind, $locale)}</p>
                    {#if source.validationContract}<p class="muted">{source.validationContract.recordCount} {t($locale, 'data_sources.contract.records')} · {resultTime(source.validationContract.validatedAt, $locale)}</p>{/if}
                    <div class="actions"><button type="button" disabled={busy} onclick={() => edit(source)}>{t($locale, 'data_sources.action.edit')}</button><button type="button" disabled={busy} onclick={() => mutate('test', source)}>{t($locale, 'data_sources.action.test')}</button><button type="button" disabled={busy} onclick={() => mutate('index', source)}>{t($locale, 'data_sources.action.index')}</button></div>
                </article>
            {:else}
                <div class="source-empty"><span class="nola-empty-icon" aria-hidden="true"><PrototypeIcon name="folder" size={21} /></span><h2>{t($locale, 'data_sources.empty.title')}</h2><p class="muted">{t($locale, 'data_sources.empty.body')}</p></div>
            {/each}
        {/if}
    </div>
    <div class="data-panel" id="data-panel-memory" role={viewportWidth <= 760 ? 'region' : 'tabpanel'} aria-labelledby="data-tab-memory" hidden={tab !== 'memory'}>{#if memoryVisited}<MemoryCenter />{/if}</div>
    <div class="card data-panel" id="data-panel-usage" role={viewportWidth <= 760 ? 'region' : 'tabpanel'} aria-labelledby={viewportWidth <= 760 ? 'data-usage-heading' : 'data-tab-usage'} hidden={tab !== 'usage'} aria-busy={usageLoading}>
        <div class="row between"><h2 id="data-usage-heading">{t($locale, 'data_sources.section.usage')}</h2><RefreshButton disabled={busy} loading={usageLoading} refresh={loadUsage} /></div>
        <p class="muted">{t($locale, 'data_sources.section.usage_hint')}</p>
        {#if usageError}<div class="error" role="alert">{t($locale, 'data_sources.usage.load_failed')}: {message(usageError)}{#if usageLoaded}<p>{t($locale, 'data_sources.stale')}</p>{/if}</div>{/if}
        {#if usageLoading && !usageLoaded}<p role="status">{t($locale, 'activity.refreshing')}</p>{/if}
        {#if usageLoaded}{@render usageItems(usage)}{/if}
    </div>
</div>
<dialog use:ownDialog use:dialogBackdropDismiss={() => { if (!busy) void close(); }} bind:this={dialog} oncancel={close} aria-labelledby="source-editor-title">
    {#if editorId}<form onsubmit={e => { e.preventDefault(); void mutate('save'); }} aria-busy={!!operation}>
        <h2 id="source-editor-title">{t($locale, existing ? 'data_sources.modal.edit_title' : 'data_sources.modal.add_title')}</h2>
        <div class="source-fields">
            {#if formError}<div class="error" role="alert">{#if notice}{t($locale, notice)} {/if}{message(formError)}</div>{/if}
            {#if operation}<p role="status">{t($locale, operation === 'refresh' ? 'activity.refreshing' : operation === 'delete' ? 'data_sources.busy.delete' : 'data_sources.status.testing')}</p>{/if}
            <fieldset disabled={busy}>
                <label>{t($locale, 'data_sources.form.name')}<input bind:value={draft.name} required autocomplete="off" /></label>
                <div class="fields"><label>{t($locale, 'data_sources.form.kind')}<select bind:value={draft.kind}>{#if !sourceKinds.includes(draft.kind as typeof sourceKinds[number])}<option value={draft.kind} disabled>{draft.kind}</option>{/if}<option value="localFile">{t($locale, 'data_sources.kind.local')}</option><option value="localFolder">{t($locale, 'data_sources.kind.folder')}</option>{#if draft.kind === 'directory'}<option value="directory">{t($locale, 'data_sources.kind.folder')}</option>{/if}<option value="http">HTTP / HTTPS</option><option value="rss">{t($locale, 'data_sources.kind.rss')}</option><option value="sqlite">{t($locale, 'data_sources.kind.sqlite')}</option><option value="git">{t($locale, 'data_sources.kind.git')}</option><option value="imap">{t($locale, 'data_sources.kind.imap')}</option></select></label><label>{t($locale, 'data_sources.form.freshness')}<input type="text" inputmode="numeric" bind:value={draft.maximumAgeMinutes} required /></label></div>
                {#if draft.kind === 'imap'}
                    <div class="imap-presets"><span class="imap-presets-label">{t($locale, 'data_sources.form.imap_presets')}</span><div class="imap-preset-pills">{#each imapProviderPresets as preset}<button type="button" class="imap-preset-pill" class:active={draft.location.trim().toLowerCase() === preset.host} onclick={() => applyImapPreset(preset)}>{preset.label}</button>{/each}</div></div>
                {/if}
                <label>{t($locale, 'data_sources.form.location')}<input bind:value={draft.location} required autocomplete="off" spellcheck="false" placeholder={locationPlaceholders[draft.kind] ?? '~/Documents/notes.json'} /></label>
                {#if draft.kind === 'imap'}
                    <div class="fields"><label>{t($locale, 'data_sources.form.imap_username')}<input type="email" bind:value={draft.imapUsername} required autocomplete="off" placeholder="you@gmail.com" /></label><label>{t($locale, 'data_sources.form.imap_mailbox')}<input bind:value={draft.imapMailbox} autocomplete="off" placeholder="INBOX" /></label></div>
                    <label>{t($locale, 'data_sources.form.imap_password')}<input type="password" bind:value={draft.imapPassword} autocomplete="new-password" placeholder={existing?.metadata?.hasSecret ? t($locale, 'data_sources.form.imap_password_saved') : 'xxxx xxxx xxxx xxxx'} required={!existing?.metadata?.hasSecret} /></label>
                    <div class="imap-security-note" role="note"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z" /><path d="m9 12 2 2 4-4" /></svg><p>{t($locale, 'data_sources.form.imap_hint')}</p></div>
                {:else}<p class="muted">{t($locale, locationHintKeys[draft.kind] ?? 'data_sources.form.local_hint')}</p>{/if}
                <label>{t($locale, 'data_sources.form.policy')}<select bind:value={draft.accessPolicy}>{#if !Object.hasOwn(policyKeys, draft.accessPolicy)}<option value={draft.accessPolicy} disabled>{draft.accessPolicy}</option>{/if}{#each sourcePolicies as policy}<option value={policy}>{t($locale, policyKey(policy))}</option>{/each}</select></label>
                {#if Object.hasOwn(policyKeys, draft.accessPolicy)}<p class="muted">{t($locale, policyKey(draft.accessPolicy, true))}</p>{/if}
            </fieldset>
            {#if existing?.validationContract}
                <section class="card"><h3>{t($locale, 'data_sources.contract.saved')}</h3><p>{t($locale, `data_sources.state.${sourceState(existing)}`)}</p><p>{existing.validationContract.redactedSample}</p><dl><dt>{t($locale, 'data_sources.contract.reader')}</dt><dd>{existing.validationContract.readerDescription}</dd><dt>{t($locale, 'data_sources.contract.fields')}</dt><dd>{existing.validationContract.schemaFields.join(', ') || '—'}</dd><dt>{t($locale, 'data_sources.contract.validated_at')}</dt><dd>{resultTime(existing.validationContract.validatedAt, $locale)}</dd></dl>{#if existing.lastError || existing.validationContract.errorMessage}<p class="error">{existing.lastError || existing.validationContract.errorMessage}</p>{/if}</section>
            {/if}
        </div>
        <div class="actions">{#if existing}<button type="button" class="danger" disabled={busy} onclick={() => mutate('delete')}>{t($locale, 'data_sources.action.delete')}</button>{/if}<button type="button" disabled={busy} onclick={() => close()}>{t($locale, 'shell.cancel')}</button><button class="primary" disabled={busy}>{t($locale, 'data_sources.action.test_save')}</button></div>
    </form>{/if}
</dialog>
<style>
    .data-tabs { display: flex; flex-wrap: wrap; gap: 2px; padding: 3px; justify-self: start; background: var(--glass-track-bg); border: 1px solid var(--glass-track-border); border-radius: 10px; }
    .data-tabs button { flex: 0 1 auto; min-height: 30px; border: 1px solid transparent; border-radius: 8px; padding-inline: 14px; background: transparent; color: var(--muted); font-size: 13px; font-weight: 500; transition: background-color var(--motion-fast) ease, border-color var(--motion-base) ease, color var(--motion-fast) ease, box-shadow var(--motion-base) ease; }
    .data-tabs button:hover:not(:disabled) { background: var(--composer-pill-hover-bg); border-color: transparent; color: var(--content); }
    .data-tabs button[aria-selected='true'] { background: var(--glass-pill-bg); border-color: var(--glass-pill-border); box-shadow: var(--glass-pill-shadow); color: var(--content); font-weight: 600; }
    .page-actions button { border-radius: 8px; min-height: 32px; padding: 0 13px; font-size: 13px; }
    .data-panel { display: grid; gap: 16px; min-width: 0; } .data-panel[hidden] { display: none; }
    .data-panel.card { border-radius: 14px; border-color: var(--hairline); padding: 20px 22px; box-shadow: var(--dark-card-rim); }
    .source { border-top: 1px solid var(--hairline); padding-top: 16px; display: grid; gap: 8px; overflow-wrap: anywhere; }
    .source:first-of-type { border-top: 0; padding-top: 6px; }
    .source .muted { font-variant-numeric: tabular-nums; }
    .location, dd { overflow-wrap: anywhere; } form, fieldset { display: grid; gap: 16px; } fieldset { border: 0; padding: 0; margin: 0; min-width: 0; }
    dl { display: grid; grid-template-columns: auto minmax(0, 1fr); gap: 8px 16px; } dt { color: var(--muted); } dd { margin: 0; }
    dialog { max-width: 720px; padding: 0; overflow: hidden; }
    dialog form { --inset: clamp(16px, 4vw, 24px); max-height: calc(100dvh - 36px); grid-template-rows: auto minmax(0, 1fr) auto; grid-template-columns: minmax(0, 1fr); gap: 0; }
    dialog form > h2 { padding: 16px var(--inset); border-bottom: 1px solid var(--hairline); margin: 0; }
    .source-fields { display: grid; grid-template-columns: minmax(0, 1fr); gap: 16px; overflow: auto; overscroll-behavior: contain; padding: 18px var(--inset); overflow-wrap: anywhere; }
    dialog form > .actions { padding: 12px var(--inset); border-top: 1px solid var(--hairline); } dialog form > .actions .danger { margin-inline-end: auto; }
    p { margin: 0; } .source h2 { font-size: 16px; } .hosted-in-workspace { padding-top: 16px; gap: 16px; }
    .source-empty { display: grid; justify-items: center; gap: 10px; padding: clamp(40px, 8vh, 80px) 20px; text-align: center; }
    .source-empty h2 { font-size: 15px; font-weight: 600; color: var(--content); margin: 2px 0 0; }
    .source-empty .muted { max-width: 460px; margin: 0; font-size: 13px; line-height: 1.65; text-wrap: balance; }
    .sources-panel { gap: 10px; } .sources-panel > .muted { margin: 0; font-size: 13px; }
    .data-panel.card > .row.between h2 { font-size: 14.5px; font-weight: 600; letter-spacing: -0.01em; }
    .data-panel.card > .row.between :global(button) { min-height: 30px; padding: 4px 12px; font-size: 12.5px; font-weight: 500; border-radius: 8px; border: 1px solid transparent; background: transparent; color: var(--muted); transition: background-color var(--motion-fast) ease, color var(--motion-fast) ease; }
    @media (hover: hover) { .data-panel.card > .row.between :global(button:hover:not(:disabled)) { background: var(--btn-ghost-hover-fill); border-color: transparent; color: var(--content); } }
    .data-toolbar { padding-bottom: 4px; display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap; gap: 12px; min-width: 0; }
    .imap-presets { display: grid; gap: 8px; } .imap-presets-label { font-size: 12.5px; color: var(--muted); font-weight: 500; }
    .imap-preset-pills { display: flex; flex-wrap: wrap; gap: 8px; }
    .imap-preset-pill { min-height: 32px; padding: 4px 12px; border-radius: 999px; border: 1px solid var(--hairline); background: var(--surface); color: var(--content); font-size: 13px; font-weight: 500; transition: background-color var(--motion-fast) ease, border-color var(--motion-fast) ease; }
    .imap-preset-pill:hover:not(:disabled) { background: var(--composer-pill-hover-bg); border-color: var(--glass-rim); }
    .imap-preset-pill.active { background: var(--accent-subtle); border-color: var(--accent); color: var(--accent); font-weight: 600; }
    .imap-security-note { display: flex; align-items: flex-start; gap: 10px; padding: 12px 14px; border-radius: 12px; border: 1px solid var(--hairline); background: var(--panel); color: var(--muted); font-size: 13px; line-height: 1.5; }
    .imap-security-note svg { flex: none; margin-top: 2px; color: var(--success); }
    .information-back { padding: 4px 16px 0; } .information-back button { display: flex; gap: 8px; align-items: center; min-height: 44px; padding: 4px; background: transparent; border: 0; }
    .info-hub-nav { display: grid; grid-template-columns: minmax(0, 1fr); gap: 14px; background: transparent; border: 0; border-radius: 0; overflow: visible; }
    .hub-quick-add { position: relative; }
    .hub-circle-btn { width: 40px; height: 40px; min-width: 40px; min-height: 40px; padding: 0; border-radius: 999px; display: inline-flex; align-items: center; justify-content: center; background: rgba(255, 255, 255, 0.88); border: 1px solid rgba(24, 24, 27, 0.09); color: #18181B; box-shadow: 0 1px 3px rgba(0, 0, 0, 0.05); }
    .hub-quick-menu { position: absolute; inset-inline-end: 0; top: calc(100% + 8px); z-index: 40; min-width: 184px; padding: 6px; border-radius: 14px; display: grid; gap: 2px; background: rgba(255, 255, 255, 0.96); backdrop-filter: blur(20px); -webkit-backdrop-filter: blur(20px); border: 1px solid rgba(24, 24, 27, 0.10); box-shadow: 0 10px 30px -8px rgba(0, 0, 0, 0.18); }
    .hub-quick-menu button { display: flex; align-items: center; gap: 10px; width: 100%; min-height: 40px; padding: 8px 12px; border: 0; border-radius: 10px; background: transparent; color: #18181B; font-size: 14px; font-weight: 500; text-align: start; box-shadow: none; }
    .hub-quick-menu button:active:not(:disabled) { background: rgba(24, 24, 27, 0.06); }
    .hub-search-pill { display: flex; align-items: center; gap: 8px; height: 42px; padding: 0 14px; border-radius: 999px; background: rgba(255, 255, 255, 0.86); border: 1px solid rgba(24, 24, 27, 0.08); box-shadow: 0 1px 3px rgba(0, 0, 0, 0.03); }
    .hub-search-icon { display: inline-flex; color: #71717A; flex: none; }
    .hub-search-pill input { flex: 1; min-width: 0; border: 0; background: transparent; padding: 0; height: 100%; font-size: 14px; color: #18181B; box-shadow: none; }
    .hub-search-pill input:focus { outline: none; box-shadow: none; }
    .hub-search-pill input::placeholder { color: #71717A; }
    .hub-search-clear { width: 26px; height: 26px; min-width: 26px; min-height: 26px; padding: 0; border: 0; border-radius: 999px; background: rgba(24, 24, 27, 0.07); color: #52525B; display: inline-flex; align-items: center; justify-content: center; flex: none; }
    .hub-glass-card { background: rgba(255, 255, 255, 0.88); border: 1px solid rgba(24, 24, 27, 0.08); border-radius: 20px; box-shadow: 0 1px 4px rgba(0, 0, 0, 0.04), inset 0 1px 0 rgba(255, 255, 255, 0.9); min-width: 0; overflow: hidden; }
    .hub-hero-card { padding: 14px; display: grid; gap: 10px; }
    .hub-hero-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding: 2px 2px 4px; color: #18181B; min-width: 0; overflow: hidden; }
    .hub-hero-title { display: inline-flex; align-items: center; gap: 8px; min-width: 0; color: #18181B; }
    .hub-hero-title strong { font-size: 15px; font-weight: 600; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
    .hub-hero-title :global(.prototype-icon) { color: #52525B; }
    .hub-hero-count { display: inline-flex; align-items: center; gap: 4px; font-size: 13px; color: #71717A; white-space: nowrap; flex: none; font-variant-numeric: tabular-nums; }
    .hub-host-inset { display: flex; align-items: center; gap: 12px; padding: 12px 14px; border-radius: 14px; background: rgba(24, 24, 27, 0.035); border: 1px solid rgba(24, 24, 27, 0.06); color: #18181B; min-width: 0; overflow: hidden; transition: transform 140ms var(--motion-spring); }
    .hub-host-inset:active { transform: scale(0.985); }
    .hub-host-icon { color: #52525B; display: inline-flex; flex: none; }
    .hub-host-copy { flex: 1; min-width: 0; display: grid; gap: 2px; }
    .hub-host-name { display: inline-flex; align-items: center; gap: 6px; min-width: 0; }
    .hub-host-name strong { font-size: 14.5px; font-weight: 600; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
    .hub-host-copy small { font-size: 12.5px; color: #71717A; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
    .hub-source-list { display: grid; border-radius: 14px; background: rgba(24, 24, 27, 0.025); border: 1px solid rgba(24, 24, 27, 0.055); overflow: hidden; }
    .hub-source-row { position: relative; display: flex; align-items: center; gap: 10px; min-height: 44px; padding: 0 12px; color: #18181B; min-width: 0; overflow: hidden; }
    .hub-source-row + .hub-source-row::before { content: ''; position: absolute; inset: 0 12px auto 12px; height: 1px; background: rgba(24, 24, 27, 0.06); }
    .hub-source-empty-row { border-radius: 14px; background: rgba(24, 24, 27, 0.025); border: 1px solid rgba(24, 24, 27, 0.055); }
    .hub-dot { width: 7px; height: 7px; border-radius: 50%; flex: none; background: #A1A1AA; }
    .hub-dot.is-ok { background: #16A34A; }
    .hub-dot.is-warn { background: #D97706; }
    .hub-row-name { flex: 1; min-width: 0; font-size: 14px; font-weight: 500; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
    .hub-row-meta { flex: none; font-size: 12.5px; color: #71717A; white-space: nowrap; font-variant-numeric: tabular-nums; }
    .hub-row-meta.is-warn { color: #B45309; font-weight: 550; }
    .hub-chevron { flex: none; color: #A1A1AA; font-size: 16px; line-height: 1; }
    .hub-counters { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 12px; }
    .hub-counter-card { display: grid; gap: 14px; padding: 14px 16px; color: #18181B; transition: transform 140ms var(--motion-spring); }
    .hub-counter-card:active { transform: scale(0.985); }
    .hub-counter-head { display: flex; align-items: center; gap: 7px; min-width: 0; color: #52525B; font-size: 13.5px; font-weight: 550; }
    .hub-counter-head span { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; color: #18181B; }
    .hub-counter-foot { display: flex; align-items: baseline; justify-content: space-between; gap: 8px; }
    .hub-counter-num { font-size: 28px; line-height: 1.1; font-weight: 650; letter-spacing: -0.02em; font-variant-numeric: tabular-nums; color: #18181B; }
    .hub-recent-section { display: grid; gap: 8px; }
    .hub-recent-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding: 0 2px; }
    .hub-recent-head h2 { font-size: 13px; font-weight: 600; color: #71717A; margin: 0; }
    .hub-recent-all { display: inline-flex; align-items: center; gap: 3px; font-size: 13px; color: #71717A; white-space: nowrap; }
    .hub-recent-row { display: flex; align-items: center; gap: 10px; min-height: 46px; padding: 0 14px; border-radius: 16px; color: #18181B; transition: transform 140ms var(--motion-spring); }
    .hub-recent-row:active { transform: scale(0.985); }
    .hub-tag { flex: none; padding: 2px 7px; border-radius: 6px; font-size: 11px; font-weight: 600; background: rgba(24, 24, 27, 0.065); color: #52525B; white-space: nowrap; }
    .hub-recent-title { flex: 1; min-width: 0; font-size: 14px; font-weight: 500; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
    .hub-recent-time { flex: none; font-size: 12px; color: #71717A; white-space: nowrap; font-variant-numeric: tabular-nums; }
    .hub-search-results { display: grid; gap: 12px; }
    .hub-result-group { padding: 12px; display: grid; gap: 8px; }
    .hub-group-label { font-size: 12.5px; font-weight: 600; color: #71717A; padding: 0 4px; margin: 0; }
    .hub-search-empty { padding: 28px 16px; text-align: center; }
    :global(:root[data-appearance='dark']) .hub-circle-btn,
    :global(:root[data-appearance='dark']) .hub-search-pill { background: linear-gradient(180deg, rgba(255, 255, 255, 0.06) 0%, rgba(255, 255, 255, 0.025) 100%); border-color: rgba(255, 255, 255, 0.10); color: #F4F4F5; box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.08); }
    :global(:root[data-appearance='dark']) .hub-quick-menu { background: rgba(20, 20, 23, 0.96); border-color: rgba(255, 255, 255, 0.11); box-shadow: 0 14px 36px -8px rgba(0, 0, 0, 0.65); }
    :global(:root[data-appearance='dark']) .hub-quick-menu button { color: #F4F4F5; }
    :global(:root[data-appearance='dark']) .hub-quick-menu button:active:not(:disabled) { background: rgba(255, 255, 255, 0.08); }
    :global(:root[data-appearance='dark']) .hub-search-pill input { color: #F4F4F5; }
    :global(:root[data-appearance='dark']) .hub-search-pill input::placeholder,
    :global(:root[data-appearance='dark']) .hub-search-icon { color: #A1A1AA; }
    :global(:root[data-appearance='dark']) .hub-search-clear { background: rgba(255, 255, 255, 0.10); color: #D4D4D8; }
    :global(:root[data-appearance='dark']) .hub-glass-card { background: linear-gradient(180deg, rgba(255, 255, 255, 0.052) 0%, rgba(255, 255, 255, 0.022) 100%); border-color: rgba(255, 255, 255, 0.09); box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.08); }
    :global(:root[data-appearance='dark']) .hub-hero-head,
    :global(:root[data-appearance='dark']) .hub-hero-title,
    :global(:root[data-appearance='dark']) .hub-host-inset,
    :global(:root[data-appearance='dark']) .hub-source-row,
    :global(:root[data-appearance='dark']) .hub-counter-card,
    :global(:root[data-appearance='dark']) .hub-counter-head span,
    :global(:root[data-appearance='dark']) .hub-counter-num,
    :global(:root[data-appearance='dark']) .hub-recent-row { color: #F4F4F5; }
    :global(:root[data-appearance='dark']) .hub-hero-title :global(.prototype-icon),
    :global(:root[data-appearance='dark']) .hub-host-icon,
    :global(:root[data-appearance='dark']) .hub-counter-head { color: #A1A1AA; }
    :global(:root[data-appearance='dark']) .hub-hero-count,
    :global(:root[data-appearance='dark']) .hub-host-copy small,
    :global(:root[data-appearance='dark']) .hub-row-meta,
    :global(:root[data-appearance='dark']) .hub-recent-head h2,
    :global(:root[data-appearance='dark']) .hub-recent-all,
    :global(:root[data-appearance='dark']) .hub-recent-time,
    :global(:root[data-appearance='dark']) .hub-group-label { color: #A1A1AA; }
    :global(:root[data-appearance='dark']) .hub-chevron { color: #71717A; }
    :global(:root[data-appearance='dark']) .hub-host-inset { background: rgba(255, 255, 255, 0.04); border-color: rgba(255, 255, 255, 0.07); }
    :global(:root[data-appearance='dark']) .hub-source-list,
    :global(:root[data-appearance='dark']) .hub-source-empty-row { background: rgba(255, 255, 255, 0.028); border-color: rgba(255, 255, 255, 0.065); }
    :global(:root[data-appearance='dark']) .hub-source-row + .hub-source-row::before { background: rgba(255, 255, 255, 0.06); }
    :global(:root[data-appearance='dark']) .hub-dot.is-ok { background: #30D158; }
    :global(:root[data-appearance='dark']) .hub-dot.is-warn { background: #F59E0B; }
    :global(:root[data-appearance='dark']) .hub-row-meta.is-warn { color: #FBBF24; }
    :global(:root[data-appearance='dark']) .hub-tag { background: rgba(255, 255, 255, 0.08); color: #D4D4D8; }
    @media (prefers-color-scheme: dark) {
        :global(:root:not([data-appearance='light'])) .hub-circle-btn,
        :global(:root:not([data-appearance='light'])) .hub-search-pill { background: linear-gradient(180deg, rgba(255, 255, 255, 0.06) 0%, rgba(255, 255, 255, 0.025) 100%); border-color: rgba(255, 255, 255, 0.10); color: #F4F4F5; box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.08); }
        :global(:root:not([data-appearance='light'])) .hub-quick-menu { background: rgba(20, 20, 23, 0.96); border-color: rgba(255, 255, 255, 0.11); box-shadow: 0 14px 36px -8px rgba(0, 0, 0, 0.65); }
        :global(:root:not([data-appearance='light'])) .hub-quick-menu button { color: #F4F4F5; }
        :global(:root:not([data-appearance='light'])) .hub-quick-menu button:active:not(:disabled) { background: rgba(255, 255, 255, 0.08); }
        :global(:root:not([data-appearance='light'])) .hub-search-pill input { color: #F4F4F5; }
        :global(:root:not([data-appearance='light'])) .hub-search-pill input::placeholder,
        :global(:root:not([data-appearance='light'])) .hub-search-icon { color: #A1A1AA; }
        :global(:root:not([data-appearance='light'])) .hub-search-clear { background: rgba(255, 255, 255, 0.10); color: #D4D4D8; }
        :global(:root:not([data-appearance='light'])) .hub-glass-card { background: linear-gradient(180deg, rgba(255, 255, 255, 0.052) 0%, rgba(255, 255, 255, 0.022) 100%); border-color: rgba(255, 255, 255, 0.09); box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.08); }
        :global(:root:not([data-appearance='light'])) .hub-hero-head,
        :global(:root:not([data-appearance='light'])) .hub-hero-title,
        :global(:root:not([data-appearance='light'])) .hub-host-inset,
        :global(:root:not([data-appearance='light'])) .hub-source-row,
        :global(:root:not([data-appearance='light'])) .hub-counter-card,
        :global(:root:not([data-appearance='light'])) .hub-counter-head span,
        :global(:root:not([data-appearance='light'])) .hub-counter-num,
        :global(:root:not([data-appearance='light'])) .hub-recent-row { color: #F4F4F5; }
        :global(:root:not([data-appearance='light'])) .hub-hero-title :global(.prototype-icon),
        :global(:root:not([data-appearance='light'])) .hub-host-icon,
        :global(:root:not([data-appearance='light'])) .hub-counter-head { color: #A1A1AA; }
        :global(:root:not([data-appearance='light'])) .hub-hero-count,
        :global(:root:not([data-appearance='light'])) .hub-host-copy small,
        :global(:root:not([data-appearance='light'])) .hub-row-meta,
        :global(:root:not([data-appearance='light'])) .hub-recent-head h2,
        :global(:root:not([data-appearance='light'])) .hub-recent-all,
        :global(:root:not([data-appearance='light'])) .hub-recent-time,
        :global(:root:not([data-appearance='light'])) .hub-group-label { color: #A1A1AA; }
        :global(:root:not([data-appearance='light'])) .hub-chevron { color: #71717A; }
        :global(:root:not([data-appearance='light'])) .hub-host-inset { background: rgba(255, 255, 255, 0.04); border-color: rgba(255, 255, 255, 0.07); }
        :global(:root:not([data-appearance='light'])) .hub-source-list,
        :global(:root:not([data-appearance='light'])) .hub-source-empty-row { background: rgba(255, 255, 255, 0.028); border-color: rgba(255, 255, 255, 0.065); }
        :global(:root:not([data-appearance='light'])) .hub-source-row + .hub-source-row::before { background: rgba(255, 255, 255, 0.06); }
        :global(:root:not([data-appearance='light'])) .hub-dot.is-ok { background: #30D158; }
        :global(:root:not([data-appearance='light'])) .hub-dot.is-warn { background: #F59E0B; }
        :global(:root:not([data-appearance='light'])) .hub-row-meta.is-warn { color: #FBBF24; }
        :global(:root:not([data-appearance='light'])) .hub-tag { background: rgba(255, 255, 255, 0.08); color: #D4D4D8; }
    }
    .source-heading { display: flex; gap: 10px; align-items: center; flex-wrap: wrap; }
    .source-copy { flex: 1 1 180px; min-width: 0; } .source-copy h2 { font-size: 14px; } .source-copy .location { font-size: 12px; overflow-wrap: anywhere; }
    .source-icon { width: 34px; height: 34px; border-radius: 10px; background: var(--surface-subtle); display: grid; place-items: center; color: var(--muted); }
    .source-state { font-size: 12px; font-weight: 550; color: var(--muted); }
    .sources-panel .source { padding-block: 16px 6px; gap: 6px; } .sources-panel .source > p { font-size: 13px; }
    .sources-panel .source .actions { gap: 6px; } .sources-panel .source .actions button { font-size: 13px; border-radius: 8px; }
    @media (min-width: 761px) { .sources-panel .source > p { margin-inline-start: 44px; } .source-heading { align-items: flex-start; } }
    @media (max-width: 760px) {
        .data-tabs { flex-wrap: nowrap; overflow-x: auto; scrollbar-width: none; max-width: 100%; -webkit-overflow-scrolling: touch; }
        .data-tabs::-webkit-scrollbar { display: none; } .data-tabs button { flex: 0 0 auto; white-space: nowrap; }
        .page-header.mobile-overview { padding: 6px 20px 14px; flex-wrap: nowrap; } .page-header.mobile-overview h1 { font-size: 28px; line-height: 36px; font-weight: 650; }
        .page-header.mobile-overview p { font-size: 15px; line-height: 24px; margin-top: 6px; } .content.mobile-overview { padding: 0 16px 28px; gap: 14px; }
    }
    @media (max-width: 480px) { dialog dl { grid-template-columns: minmax(0, 1fr); gap: 4px 0; } dialog dl dd + dt { margin-top: 8px; } }
    @media (pointer: coarse), (max-width: 760px) { .imap-preset-pill { min-height: 44px; } }
</style>
