<script lang="ts">
    import type { DataSource, SourceUsage } from '../lib/dataSources';
    import type { CoreProfileItem, MemoryRecord } from '../lib/memoryCenter';
    import type { ConversationKnowledge } from '../lib/chatKnowledge';
    import PluginOrigin from '../components/PluginOrigin.svelte';
    import { onDestroy, onMount, tick } from 'svelte';
    import MobileSections from '../components/MobileSections.svelte';
    import { mobileWorkspaceFilters } from '../lib/mobileWorkspace';
    import { api as unscopedApi, ApiError, errorMessage } from '../lib/api';
    import { conversationHref } from '../lib/conversations';
    import { listV2ConversationKnowledge } from '../lib/v2Chat';
    import { searchKnowledge } from '../lib/chatKnowledge';
    import { memoryRecords, memoryView } from '../lib/memoryCenter';
    import { DataSourceError, newSourceId, parseSources, parseUsage, sourceDraft, sourcePayload, sourceReceipt, deletionReceipt, sourceState, disclosureKey, replaceSource, sourcePolicies, sourceKinds, imapProviderPresets, mobileInformationTabs } from '../lib/dataSources';
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    import { locale, t } from '../lib/i18n';
    import { slideTabs } from '../lib/slideTabs';
    import { latestRequest } from '../lib/latestRequest';
    import { resultTime } from '../lib/results';
    import { sourceKindLabel } from '../lib/sourceKindLabel';
    import { workspaceBeforeUnload, workspaceDialog, workspacePageApi, workspacePageLocation } from '../lib/workspacePageLocation';
    import ConfirmationDialog from '../components/ConfirmationDialog.svelte';
    import InformationEmpty from '../components/InformationEmpty.svelte';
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
    const locationPlaceholders: Record<string, string> = { http: 'https://example.com/data.json', rss: 'https://example.com/feed.xml', sqlite: 'data/app.sqlite', git: 'projects/my-repo', imap: 'imap.gmail.com:993', localFile: 'notes.json', localFolder: 'notes', directory: 'notes' };
    const locationHintKeys: Record<string, string> = { http: 'data_sources.form.http_hint', rss: 'data_sources.form.rss_hint', sqlite: 'data_sources.form.sqlite_hint', git: 'data_sources.form.git_hint', imap: 'data_sources.form.imap_hint' };

    let viewportWidth = $state(window.innerWidth);
    let confirmation: ConfirmationDialog, dialog: HTMLDialogElement;
    let sources = $state<DataSource[]>([]), usage = $state<SourceUsage[]>([]);
    let memories = $state.raw<MemoryRecord[]>([]), conversations = $state.raw<ConversationKnowledge[]>([]);
    let profile = $state.raw<CoreProfileItem[]>([]), memoriesFailed = $state(false), memoriesVersion = 0;
    let memoriesLoaded = $state(false), conversationsLoaded = $state(false), conversationsFailed = $state(false);
    let memoriesLoading = $state(false), conversationsLoading = $state(false);
    const filters = mobileWorkspaceFilters(!hostedInWorkspace);
    let hubQuery = $state(filters?.libraryQuery ?? ''), quickAddOpen = $state(false), addingMemory = $state(false);
    onDestroy(() => { if (filters) filters.libraryQuery = hubQuery; });
    let quickAddWrap = $state<HTMLDivElement>();
    const tabs = $derived<readonly InformationTab[]>(viewportWidth <= 760 ? mobileInformationTabs : desktopTabs);
    const connectedCount = $derived(sources.filter(item => { const state = sourceState(item); return state === 'verified' || state === 'empty'; }).length);
    const trimmedHubQuery = $derived(hubQuery.trim());
    const normalizedHubQuery = $derived(trimmedHubQuery.toLocaleLowerCase($locale));
    const filteredHubSources = $derived(normalizedHubQuery ? sources.filter(item =>
        [item.name, item.location, item.kind, sourceKindLabel(item.kind, $locale)].some(v => v.toLocaleLowerCase($locale).includes(normalizedHubQuery))
    ) : []);
    const filteredHubMemories = $derived(normalizedHubQuery ? memoryView(memories, trimmedHubQuery, $locale) : []);
    const filteredHubConversations = $derived(trimmedHubQuery ? searchKnowledge(conversations, trimmedHubQuery, $locale) : []);
    type HubHighlight = { tagKey: string; title: string; timestampMs: number; tab: InformationTab; conversationId?: string };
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
            const ts = Date.parse(item.updatedAt);
            const title = (item.title || '').trim();
            if (title) consider({ tagKey: 'data_sources.hub.tag.knowledge', title, timestampMs: Number.isFinite(ts) ? ts : 0, tab: 'knowledge', conversationId: item.conversationId });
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
    let requestedKnowledge = $state(pageLocation.read().searchParams.get('knowledge') ?? '');
    let tab = $state<InformationTab>(initialTab), memoryVisited = $state(initialTab === 'memory'), knowledgeVisited = $state(initialTab === 'knowledge');
    let heading = $state<HTMLHeadingElement>(), directory = $state<HTMLElement>();
    let sourcesLoaded = $state(false), usageLoaded = $state(false), sourcesLoading = $state(false), usageLoading = $state(false);
    let sourcesError = $state<unknown>(), usageError = $state<unknown>(), formError = $state<unknown>();
    let notice = $state(''), operation = $state(''), confirming = $state(false), editorId = $state('');
    let existing = $state<DataSource>(), draft = $state(sourceDraft()), baseline = $state('');
    let freshnessInput = $state<HTMLInputElement>();
    const invalidFreshness = $derived(formError instanceof DataSourceError && formError.key === 'data_sources.error.invalid_freshness');
    const localPath = $derived(['localFile', 'localFolder', 'directory', 'sqlite', 'git'].includes(draft.kind));
    let disposed = false, editorVersion = 0, sourcesVersion = 0, usageVersion = 0, editorOpener: HTMLElement | undefined;
    const sourceRead = latestRequest<DataSource[]>(), usageRead = latestRequest<SourceUsage[]>();
    const memoryRead = latestRequest<{ records: MemoryRecord[]; profile?: CoreProfileItem[] }>(), conversationRead = latestRequest<ConversationKnowledge[]>();
    const busy = $derived(!!operation || confirming);
    const dirty = $derived(!!editorId && JSON.stringify(draft) !== baseline);

    const message = (error: unknown) => error instanceof DataSourceError ? t($locale, error.key) : errorMessage(error);
    const failedSections = $derived([
        sourcesError && 'data_sources.hub.sources_title',
        memoriesFailed && 'memoryCenter.title',
        conversationsFailed && 'chatKnowledge.knowledgePoints',
        usageError && 'data_sources.tab.usage',
    ].filter((key): key is string => typeof key === 'string'));
    const retrying = $derived(Boolean((sourcesError && sourcesLoading) || (memoriesFailed && memoriesLoading)
        || (conversationsFailed && conversationsLoading) || (usageError && usageLoading)));
    function retryLibrary() {
        if (retrying || busy) return;
        if (sourcesError) void loadSources();
        if (memoriesFailed) void loadMemories();
        if (conversationsFailed) void loadConversations();
        if (usageError) void loadUsage();
    }
    const policyKey = (policy: string, hint = false) => `data_sources.policy.${policyKeys[policy]}${hint ? '_hint' : ''}`;
    function tabLabel(item: InformationTab) {
        if (item === 'knowledge') return 'chatKnowledge.knowledgePoints';
        if (item === 'sources') return 'data_sources.hub.sources_title';
        if (item === 'memory' && viewportWidth <= 760) return 'memoryCenter.title';
        return `data_sources.tab.${item}`;
    }
    const tabHint = (item: InformationTab) => {
        if (item === 'overview') return 'shell.informationOverviewHint';
        if (item === 'memory') return 'memoryCenter.hint';
        if (item === 'usage') return 'data_sources.section.usage_hint';
        return `shell.informationRow.${item}.hint`;
    };
    const hasPageHeader = $derived(!hostedInWorkspace || viewportWidth <= 760);

    function selectTab(next: InformationTab, updateLocation = true, knowledgeId = '') {
        if (next !== tab && !editorId) { notice = ''; formError = undefined; }
        tab = next; readSection(next);
        if (next === 'memory') memoryVisited = true;
        if (next === 'knowledge') {
            knowledgeVisited = true;
            requestedKnowledge = updateLocation ? knowledgeId : pageLocation.read().searchParams.get('knowledge') ?? '';
        }
        if (updateLocation && pageLocation.active()) {
            const target = pageLocation.read();
            if (next === 'overview') target.searchParams.delete('tab'); else target.searchParams.set('tab', next);
            if (next === 'knowledge' && knowledgeId) target.searchParams.set('knowledge', knowledgeId);
            else target.searchParams.delete('knowledge');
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
    function sectionHref(item: InformationTab, id?: string) {
        const params = new URLSearchParams({tab: item});
        if (item === 'knowledge' && id) params.set('knowledge', id);
        return '/data-sources?' + params;
    }
    function openInformation(event: MouseEvent, item: InformationTab, knowledgeId?: string) {
        if (event.button !== 0 || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
        event.preventDefault();
        if (!pageLocation.key) history.pushState({ ...history.state, nolaInformationSection: true }, '', (event.currentTarget as HTMLAnchorElement).href);
        selectTab(item, true, knowledgeId); focusSection('overview');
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
            if (value && !disposed) { sources = value; sourcesLoaded = true; sourcesError = undefined; }
        } catch (cause) { if (!disposed && version === sourcesVersion) sourcesError = cause; }
        finally { if (!disposed && version === sourcesVersion) sourcesLoading = false; }
    }
    async function loadUsage() {
        if (disposed) return;
        const version = ++usageVersion; usageLoading = true;
        try {
            const value = await usageRead.run(async signal => parseUsage(await api('/api/data-sources/usage', { signal })));
            if (value && !disposed) { usage = value; usageLoaded = true; usageError = undefined; }
        } catch (cause) { if (!disposed && version === usageVersion) usageError = cause; }
        finally { if (!disposed && version === usageVersion) usageLoading = false; }
    }
    async function loadMemories() {
        if (disposed) return;
        const version = ++memoriesVersion, includeProfile = memoryVisited;
        memoriesLoading = true;
        try {
            const value = await memoryRead.run(async signal => {
                const [response, core] = await Promise.all([
                    api('/api/memory', { signal }),
                    includeProfile ? api<{ items?: CoreProfileItem[] }>('/api/memory/core-profile', { signal }).catch(() => undefined) : undefined,
                ]);
                return { records: memoryRecords(response), profile: Array.isArray(core?.items) ? core.items : undefined };
            });
            if (value && !disposed) {
                memories = value.records;
                if (value.profile) profile = value.profile;
                memoriesLoaded = true;
                memoriesFailed = includeProfile && !value.profile;
            }
        } catch { if (!disposed && version === memoriesVersion) memoriesFailed = true; }
        finally { if (!disposed && version === memoriesVersion) memoriesLoading = false; }
    }
    async function loadConversations() {
        if (disposed || conversationsLoading) return;
        conversationsLoading = true;
        try {
            const value = await conversationRead.run(listV2ConversationKnowledge);
            if (value && !disposed) { conversations = value; conversationsLoaded = true; conversationsFailed = false; }
        } catch { if (!disposed) conversationsFailed = true; }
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
        if (section === 'knowledge' && (!conversationsLoaded || conversationsFailed)) void loadConversations();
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
        else if (tab === 'knowledge') void loadConversations();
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
        draft = sourceDraft(); baseline = '';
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
        if (kind === 'save') {
            try { payload = { ...payload, ...sourcePayload(draft), id }; }
            catch (cause) {
                notice = ''; formError = cause;
                if (invalidFreshness) { freshnessInput?.focus(); freshnessInput?.select(); }
                return;
            }
        }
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
                    if (kind === 'save') {
                        // A failed probe can still commit a new revision. Reset from the host receipt, omitting secrets.
                        existing = saved;
                        // Keep the relative path the user can correct, not a clipped absolute directory.
                        draft = { ...sourceDraft(saved), location: localPath ? draft.location.trim() : saved.location };
                        baseline = JSON.stringify(draft);
                    }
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
<svelte:head>{#if pageLocation.active()}<title>{t($locale, viewportWidth <= 760 && tab === 'overview' ? 'shell.mobileInformation' : 'data_sources.header.title')} — Nola</title>{/if}</svelte:head>
<ConfirmationDialog bind:this={confirmation} />
{#if addingMemory}<MemoryEditor onclose={() => { addingMemory = false; }} onrefresh={loadMemories} />{/if}
{#snippet usageItems(records: SourceUsage[])}
    {#each records as record, index (`${record.id}:${index}`)}
        <article class="source"><div class="row between"><strong>{record.sourceTitle || record.sourceId}</strong><span>{t($locale, disclosureKey(record))}</span></div><p>{record.purpose}</p><p class="muted">{t($locale, 'data_sources.usage.consumer')}: {record.consumer} · {resultTime(record.usedAt, $locale)}</p>{#if record.conversationId}<a class="button" href={conversationHref(record.conversationId)}>{t($locale, 'data_sources.usage.conversation')}</a>{/if}</article>
    {:else}
        {#if !usageError}
        <InformationEmpty icon="clock" detail={t($locale, 'data_sources.usage.empty')} />{/if}
    {/each}
{/snippet}
{#if viewportWidth <= 760 && tab !== 'overview'}<div class="information-back"><button type="button" onclick={showDirectory}><PrototypeIcon name="back" size={18} />{t($locale, 'shell.mobileInformation')}</button></div>{/if}
{#if hasPageHeader}
<header class="page-header" class:mobile-root-heading={viewportWidth <= 760 && tab === 'overview'}>
    <div>
        <h1 tabindex="-1" bind:this={heading} id={viewportWidth <= 760 ? `data-tab-${tab}` : undefined}>{t($locale, tab !== 'overview' ? tabLabel(tab) : viewportWidth <= 760 ? 'shell.mobileWorkspace' : 'shell.information')}</h1>
        {#if tab !== 'knowledge' && !(viewportWidth <= 760 && tab === 'overview')}<p class="muted">{t($locale, tabHint(tab))}</p>{/if}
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
{#if viewportWidth <= 760 && tab === 'overview' && !hostedInWorkspace}<MobileSections page="library" />{/if}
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
        {#if failedSections.length}
            <div role="alert" class="hub-failure">
                <span>{t($locale, 'data_sources.hub.load_failed', {
                    sections: new Intl.ListFormat($locale).format(failedSections.map(key => t($locale, key))),
                })}</span>
                <button type="button" class="secondary" disabled={busy || retrying} onclick={retryLibrary}>{t($locale, 'shell.retry')}</button>
            </div>
        {/if}
        {#if notice && !editorId}<p role="status" class:error={!!formError}>{t($locale, notice)} {#if formError && message(formError) !== t($locale, notice)}{message(formError)}{/if}</p>{/if}
        <nav bind:this={directory} class="information-navigation info-hub-nav" aria-label={t($locale, 'shell.mobileInformation')}>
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
                                    <a class="hub-source-row" href={sectionHref('knowledge', conv.conversationId)} onclick={e => openInformation(e, 'knowledge', conv.conversationId)}>
                                        <span class="hub-tag">{t($locale, 'data_sources.hub.tag.knowledge')}</span>
                                        <span class="hub-row-name">{conv.title || t($locale, 'chatConversations.untitled')}</span>
                                        <span class="hub-chevron" aria-hidden="true">›</span>
                                    </a>
                                {/each}
                            </div>
                        </section>
                    {/if}
                    {#if sourcesLoaded && memoriesLoaded && conversationsLoaded && !sourcesError && !memoriesFailed && !conversationsFailed && filteredHubSources.length === 0 && filteredHubMemories.length === 0 && filteredHubConversations.length === 0}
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
                        <span class="hub-hero-count">
                            {#if sourcesLoaded && !sourcesError && sources.length}
                                {t($locale, 'data_sources.hub.connected_count', { count: connectedCount })}
                            {/if}
                            <span class="hub-chevron" aria-hidden="true">›</span>
                        </span>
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
                    {:else if sourcesLoaded && !sourcesError}
                        <button class="hub-source-row hub-source-add" type="button" disabled={busy} onclick={() => void edit()}>
                            <PrototypeIcon name="plus" size={16} />
                            <span>{t($locale, 'data_sources.action.add')}</span>
                        </button>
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
                        <a class="hub-glass-card hub-recent-row" href={sectionHref(latestHighlight.tab, latestHighlight.conversationId)} onclick={e => openInformation(e, latestHighlight.tab, latestHighlight.conversationId)}>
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
        <div class="data-tabs" use:slideTabs={tab} role="tablist" aria-label={t($locale, 'data_sources.header.title')}>
            {#each tabs as item, index}<button type="button" role="tab" id={`data-tab-${item}`} aria-controls={`data-panel-${item}`} aria-selected={tab === item} tabindex={tab === item ? 0 : -1} onclick={() => selectTab(item)} onkeydown={e => tabKey(e, index)}>{t($locale, tabLabel(item))}</button>{/each}
        </div>
        {#if hostedInWorkspace && tab === 'sources'}<div class="actions page-actions"><button type="button" class="primary" disabled={busy || !sourcesLoaded} onclick={() => edit()}>{t($locale, 'data_sources.action.add')}</button></div>{/if}
    </div>
    {/if}
    <div class="data-panel" id="data-panel-knowledge" role={viewportWidth <= 760 ? 'region' : 'tabpanel'} aria-labelledby={viewportWidth > 760 ? 'data-tab-knowledge' : undefined} hidden={tab !== 'knowledge'}>
        {#if knowledgeVisited}
            {#key requestedKnowledge}
                <InformationKnowledge entries={conversations} requested={requestedKnowledge}
                    loaded={conversationsLoaded} loading={conversationsLoading} failed={conversationsFailed} refresh={loadConversations} />
            {/key}
        {/if}
    </div>
    <div class="card data-panel sources-panel" id="data-panel-sources" role={viewportWidth <= 760 ? 'region' : 'tabpanel'} aria-labelledby="data-tab-sources" hidden={tab !== 'sources'} aria-busy={sourcesLoading || !!operation}>
        {#if notice && !editorId}<p role="status" class:error={!!formError}>{t($locale, notice)} {#if formError && message(formError) !== t($locale, notice)}{message(formError)}{/if}</p>{/if}
        <div class="row between"><h2>{t($locale, 'data_sources.section.sources')}</h2><RefreshButton disabled={busy} loading={sourcesLoading} refresh={loadSources} /></div>
        {#if sources.length}<p class="muted">{t($locale, 'data_sources.refresh_hint')}</p>{/if}
        {#if sourcesError}<div role="alert" class="error">{t($locale, 'data_sources.error.load')}{message(sourcesError)}{#if sourcesLoaded}<p>{t($locale, 'data_sources.stale')}</p>{/if}</div>{/if}
        {#if sourcesLoading && !sourcesLoaded}<p class="initial-load-status" role="status">{t($locale, 'data_sources.status.loading')}</p>{/if}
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
                {#if !sourcesError}<InformationEmpty icon="folder" title={t($locale, 'data_sources.empty.title')} detail={t($locale, 'data_sources.empty.body')} />{/if}
            {/each}
        {/if}
    </div>
    <div class="data-panel" id="data-panel-memory" role={viewportWidth <= 760 ? 'region' : 'tabpanel'} aria-labelledby="data-tab-memory" hidden={tab !== 'memory'}>
        {#if memoryVisited}
            <MemoryCenter showHeading={!hasPageHeader} records={memories} coreProfileItems={profile} loading={memoriesLoading} loaded={memoriesLoaded}
                readFailed={memoriesFailed} load={loadMemories} ondeleted={id => { memories = memories.filter(m => m.id !== id); }} />
        {/if}
    </div>
    <div class="card data-panel" id="data-panel-usage" role={viewportWidth <= 760 ? 'region' : 'tabpanel'} aria-labelledby={viewportWidth <= 760 ? 'data-usage-heading' : 'data-tab-usage'} hidden={tab !== 'usage'} aria-busy={usageLoading}>
        <div class="row between"><h2 id="data-usage-heading">{t($locale, 'data_sources.section.usage')}</h2><RefreshButton disabled={busy} loading={usageLoading} refresh={loadUsage} /></div>
        {#if !hasPageHeader}<p class="muted">{t($locale, 'data_sources.section.usage_hint')}</p>{/if}
        {#if usageError}<div class="error" role="alert">{t($locale, 'data_sources.usage.load_failed')}: {message(usageError)}{#if usageLoaded}<p>{t($locale, 'data_sources.stale')}</p>{/if}</div>{/if}
        {#if usageLoading && !usageLoaded}<p class="initial-load-status" role="status">{t($locale, 'activity.refreshing')}</p>{/if}
        {#if usageLoaded}{@render usageItems(usage)}{/if}
    </div>
</div>
<dialog use:ownDialog use:dialogBackdropDismiss={() => { if (!busy) void close(); }} bind:this={dialog} oncancel={close} aria-labelledby="source-editor-title">
    {#if editorId}<form onsubmit={e => { e.preventDefault(); void mutate('save'); }} aria-busy={!!operation}>
        <h2 id="source-editor-title">{t($locale, existing ? 'data_sources.modal.edit_title' : 'data_sources.modal.add_title')}</h2>
        <div class="source-fields">
            <fieldset disabled={busy}>
                <label>{t($locale, 'data_sources.form.name')}<input bind:value={draft.name} required autocomplete="off" /></label>
                <div class="fields"><label>{t($locale, 'data_sources.form.kind')}<select bind:value={draft.kind}>{#if !sourceKinds.includes(draft.kind as typeof sourceKinds[number])}<option value={draft.kind} disabled>{draft.kind}</option>{/if}<option value="localFile">{t($locale, 'data_sources.kind.local')}</option><option value="localFolder">{t($locale, 'data_sources.kind.folder')}</option>{#if draft.kind === 'directory'}<option value="directory">{t($locale, 'data_sources.kind.folder')}</option>{/if}<option value="http">HTTP / HTTPS</option><option value="rss">{t($locale, 'data_sources.kind.rss')}</option><option value="sqlite">{t($locale, 'data_sources.kind.sqlite')}</option><option value="git">{t($locale, 'data_sources.kind.git')}</option><option value="imap">{t($locale, 'data_sources.kind.imap')}</option></select></label><label>{t($locale, 'data_sources.form.freshness')}<input type="text" inputmode="numeric"
                    bind:this={freshnessInput} bind:value={draft.maximumAgeMinutes} required
                    aria-invalid={invalidFreshness} aria-describedby={invalidFreshness ? 'source-form-error' : undefined}
                    oninput={() => { if (invalidFreshness) formError = undefined; }} /></label></div>
                {#if draft.kind === 'imap'}
                    <div class="imap-presets"><span class="imap-presets-label">{t($locale, 'data_sources.form.imap_presets')}</span><div class="imap-preset-pills">{#each imapProviderPresets as preset}<button type="button" class="imap-preset-pill" class:active={draft.location.trim().toLowerCase() === preset.host} onclick={() => applyImapPreset(preset)}>{preset.label}</button>{/each}</div></div>
                {/if}
                <label>{t($locale, 'data_sources.form.location')}<input bind:value={draft.location} required autocomplete="off" spellcheck="false" placeholder={locationPlaceholders[draft.kind] ?? ''} /></label>
                {#if draft.kind === 'imap'}
                    <div class="fields"><label>{t($locale, 'data_sources.form.imap_username')}<input type="email" bind:value={draft.imapUsername} required autocomplete="off" placeholder="you@gmail.com" /></label><label>{t($locale, 'data_sources.form.imap_mailbox')}<input bind:value={draft.imapMailbox} autocomplete="off" placeholder="INBOX" /></label></div>
                    <label>{t($locale, 'data_sources.form.imap_password')}<input type="password" bind:value={draft.imapPassword} autocomplete="new-password" placeholder={existing?.metadata?.hasSecret ? t($locale, 'data_sources.form.imap_password_saved') : 'xxxx xxxx xxxx xxxx'} required={!existing?.metadata?.hasSecret} /></label>
                    <div class="imap-security-note" role="note"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z" /><path d="m9 12 2 2 4-4" /></svg><p>{t($locale, 'data_sources.form.imap_hint')}</p></div>
                {:else}
                    <p class="source-guidance">
                        {#if localPath}{t($locale, 'data_sources.form.local_hint')}{/if}
                        {#if locationHintKeys[draft.kind]}{t($locale, locationHintKeys[draft.kind])}{/if}
                    </p>
                {/if}
                <label>{t($locale, 'data_sources.form.policy')}<select bind:value={draft.accessPolicy}>{#if !Object.hasOwn(policyKeys, draft.accessPolicy)}<option value={draft.accessPolicy} disabled>{draft.accessPolicy}</option>{/if}{#each sourcePolicies as policy}<option value={policy}>{t($locale, policyKey(policy))}</option>{/each}</select></label>
                {#if Object.hasOwn(policyKeys, draft.accessPolicy)}<p class="source-guidance">{t($locale, policyKey(draft.accessPolicy, true))}</p>{/if}
            </fieldset>
            {#if existing?.validationContract}
                <section class="card"><h3>{t($locale, 'data_sources.contract.saved')}</h3><p>{t($locale, `data_sources.state.${sourceState(existing)}`)}</p><p>{existing.validationContract.redactedSample}</p><dl><dt>{t($locale, 'data_sources.contract.reader')}</dt><dd>{existing.validationContract.readerDescription}</dd><dt>{t($locale, 'data_sources.contract.fields')}</dt><dd>{existing.validationContract.schemaFields.join(', ') || '—'}</dd><dt>{t($locale, 'data_sources.contract.validated_at')}</dt><dd>{resultTime(existing.validationContract.validatedAt, $locale)}</dd></dl>{#if existing.lastError || existing.validationContract.errorMessage}<p class="error">{existing.lastError || existing.validationContract.errorMessage}</p>{/if}</section>
            {/if}
        </div>
        <div class="source-footer">
            {#if formError}
                <div class="error" id="source-form-error" role="alert">{#if notice}{t($locale, notice)} {/if}{message(formError)}</div>
            {:else if operation}
                <p role="status">{t($locale, operation === 'refresh' ? 'activity.refreshing' : operation === 'delete' ? 'data_sources.busy.delete' : 'data_sources.status.testing')}</p>
            {/if}
            <div class="actions">
                {#if existing}<button type="button" class="danger" disabled={busy} onclick={() => mutate('delete')}>{t($locale, 'data_sources.action.delete')}</button>{/if}
                <button type="button" disabled={busy} onclick={() => close()}>{t($locale, existing && !dirty ? 'shell.dismiss' : 'shell.cancel')}</button>
                <button class="primary" disabled={busy}>{t($locale, 'data_sources.action.test_save')}</button>
            </div>
        </div>
    </form>{/if}
</dialog>
<style>
    /* Navigation focuses the section title for screen readers. Only the
       controls on either side of it are interactive. */
    .page-header h1[tabindex="-1"]:focus { outline: none; box-shadow: none; }
    .data-tabs { display: flex; flex-wrap: wrap; gap: 2px; padding: 3px; justify-self: start; background: var(--glass-track-bg); border: 1px solid var(--glass-track-border); border-radius: 10px; }
    .data-tabs button { flex: 0 1 auto; min-height: 30px; border: 1px solid transparent; border-radius: 8px; padding-inline: 14px; background: transparent; color: var(--muted); font-size: 13px; font-weight: 500; transition: background-color var(--motion-fast) ease, border-color var(--motion-base) ease, color var(--motion-fast) ease, box-shadow var(--motion-base) ease; }
    .data-tabs button:hover:not(:disabled) { background: var(--composer-pill-hover-bg); border-color: transparent; color: var(--content); }
    .data-tabs button[aria-selected='true'] { background: var(--glass-pill-bg); border-color: var(--glass-pill-border); box-shadow: var(--glass-pill-shadow); color: var(--content); font-weight: 600; }
    .page-actions button { border-radius: 8px; min-height: 32px; padding: 0 13px; font-size: 13px; }
    .data-panel { display: grid; gap: 16px; min-width: 0; } .data-panel[hidden] { display: none; }
    .data-panel.card { border-radius: var(--panel-radius); border: 0; padding: clamp(14px, 2vw, 22px); background: var(--surface); box-shadow: none; }
    .source { border-top: 1px solid var(--row-divider); padding-top: 16px; display: grid; gap: 8px; overflow-wrap: anywhere; }
    .source:first-of-type { border-top: 0; padding-top: 6px; }
    .source .muted { font-variant-numeric: tabular-nums; }
    .location, dd { overflow-wrap: anywhere; } form, fieldset { display: grid; gap: 16px; } fieldset { border: 0; padding: 0; margin: 0; min-width: 0; }
    dl { display: grid; grid-template-columns: auto minmax(0, 1fr); gap: 8px 16px; } dt { color: var(--muted); } dd { margin: 0; }
    dialog { max-width: 720px; padding: 0; overflow: hidden; }
    dialog form { --inset: clamp(16px, 4vw, 24px); max-height: calc(100dvh - 36px); grid-template-rows: auto minmax(0, 1fr) auto; grid-template-columns: minmax(0, 1fr); gap: 0; }
    dialog form > h2 { padding: 16px var(--inset); border-bottom: 1px solid var(--hairline); margin: 0; }
    .source-fields { display: grid; grid-template-columns: minmax(0, 1fr); gap: 16px; overflow: auto; overscroll-behavior: contain; padding: 18px var(--inset); overflow-wrap: anywhere; }
    .source-guidance { color: var(--content); font-size: 14px; line-height: 1.5; }
    .source-footer { display: grid; gap: 10px; padding: 12px var(--inset); border-top: 1px solid var(--row-divider); }
    .source-footer .danger { margin-inline-end: auto; }
    .source-footer > :is([role="alert"], [role="status"]) { max-height: 20dvh; overflow: auto; overflow-wrap: anywhere; font-size: 14px; line-height: 1.45; }
    p { margin: 0; } .source h2 { font-size: 16px; } .hosted-in-workspace { padding-top: 16px; gap: 16px; }
    .sources-panel { gap: 10px; } .sources-panel > .muted { margin: 0; font-size: 13px; }
    .data-panel.card > .row.between h2 { font-size: 14.5px; font-weight: 600; letter-spacing: -0.01em; }
    .data-panel.card > .row.between :global(button) { min-height: 30px; padding: 4px 12px; font-size: 12.5px; font-weight: 500; border-radius: 8px; border: 1px solid transparent; background: transparent; color: var(--muted); transition: background-color var(--motion-fast) ease, color var(--motion-fast) ease; }
    @media (hover: hover) { .data-panel.card > .row.between :global(button:hover:not(:disabled)) { background: var(--btn-ghost-hover-fill); border-color: transparent; color: var(--content); } }
    .data-toolbar { padding-bottom: 4px; display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap; gap: 12px; min-width: 0; }
    .imap-presets { display: grid; gap: 8px; } .imap-presets-label { font-size: 14px; color: var(--content); font-weight: 500; }
    .imap-preset-pills { display: flex; flex-wrap: wrap; gap: 8px; }
    .imap-preset-pill { min-height: 32px; padding: 4px 12px; border-radius: 999px; border: 1px solid var(--hairline); background: var(--surface); color: var(--content); font-size: 13px; font-weight: 500; transition: background-color var(--motion-fast) ease, border-color var(--motion-fast) ease; }
    .imap-preset-pill:hover:not(:disabled) { background: var(--composer-pill-hover-bg); border-color: var(--glass-rim); }
    .imap-preset-pill.active { background: var(--accent-subtle); border-color: var(--accent); color: var(--accent); font-weight: 600; }
    .imap-security-note { display: flex; align-items: flex-start; gap: 10px; padding: 12px 14px; border-radius: var(--field-radius); background: var(--glass-track-bg); color: var(--content); font-size: 14px; line-height: 1.5; }
    .imap-security-note svg { flex: none; margin-top: 2px; color: var(--success); }
    .information-back { padding: 4px 16px 0; } .information-back button { display: flex; gap: 8px; align-items: center; min-height: 44px; padding: 4px; background: transparent; border: 0; }
    .info-hub-nav { display: grid; grid-template-columns: minmax(0, 1fr); gap: 14px; background: transparent; border: 0; border-radius: 0; overflow: visible; }
    .hub-quick-add { position: relative; }
    .page-actions .hub-circle-btn {
        display: inline-grid;
        place-items: center;
        width: 44px;
        min-height: 44px;
        padding: 0;
        border-radius: 50%;
    }
    .hub-quick-menu {
        position: absolute;
        inset-inline-end: 0;
        top: calc(100% + 8px);
        z-index: 40;
        width: max-content;
        min-width: 184px;
        max-width: calc(100vw - 40px);
        padding: 6px;
        border-radius: var(--panel-radius);
        background: var(--surface-elevated);
        border: 1px solid var(--row-divider);
        box-shadow: var(--shadow-float);
    }
    .hub-quick-menu button {
        display: flex;
        align-items: center;
        gap: 10px;
        width: 100%;
        min-height: 44px;
        padding: 8px 12px;
        border: 0;
        border-radius: var(--field-radius);
        background: transparent;
        font-size: 14px;
        text-align: start;
        overflow-wrap: anywhere;
        box-shadow: none;
    }
    .hub-search-pill {
        display: flex;
        align-items: center;
        gap: 8px;
        min-height: 44px;
        padding-inline: 14px 4px;
        border-radius: var(--field-radius);
        background: var(--group-bg);
    }
    .hub-search-pill:focus-within { outline: 2px solid var(--info); outline-offset: 1px; }
    .hub-search-icon { display: inline-flex; color: var(--muted); flex: none; }
    .hub-search-pill input {
        flex: 1;
        min-width: 0;
        min-height: 44px;
        padding: 0;
        border: 0;
        background: transparent;
        color: var(--content);
        font-size: 16px;
    }
    .hub-search-pill input:focus { outline: none; box-shadow: none; }
    .hub-search-pill input::-webkit-search-cancel-button { display: none; }
    .hub-search-clear {
        display: inline-grid;
        place-items: center;
        flex: none;
        width: 44px;
        min-height: 44px;
        padding: 0;
        border: 0;
        border-radius: 50%;
        background: transparent;
        color: var(--muted);
        box-shadow: none;
    }
    .hub-glass-card { background: var(--surface); border-radius: var(--panel-radius); min-width: 0; }
    .hub-hero-card, .hub-result-group { display: grid; grid-template-columns: minmax(0, 1fr); padding: 4px 16px; }
    .hub-hero-head, .hub-recent-head, .hub-counter-foot {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 8px;
        min-width: 0;
    }
    .hub-hero-head { min-height: 44px; padding-block: 6px; flex-wrap: wrap; }
    .hub-hero-title, .hub-counter-head { display: flex; align-items: center; gap: 8px; min-width: 0; }
    .hub-hero-title strong { font-size: 15px; font-weight: 600; text-wrap: balance; overflow-wrap: anywhere; }
    .hub-hero-count, .hub-recent-all { display: inline-flex; align-items: center; gap: 4px; font-size: 13px; color: var(--muted); }
    .hub-hero-count { font-variant-numeric: tabular-nums; margin-inline-start: auto; }
    .hub-hero-title :global(.prototype-icon), .hub-counter-head { color: var(--muted); }
    .hub-source-row, .hub-recent-row { display: flex; align-items: center; gap: 10px; min-width: 0; min-height: 48px; }
    .hub-source-row { border-top: 1px solid var(--row-divider); }
    .hub-source-row { padding-block: 8px; }
    .hub-source-list { min-width: 0; }
    .hub-source-add {
        width: 100%; justify-content: flex-start; padding-inline: 0; text-align: start; color: var(--content);
        font-size: var(--text-body); font-weight: 500; white-space: normal; overflow-wrap: anywhere;
        border: 0; border-top: 1px solid var(--row-divider); border-radius: 0; background: transparent;
    }
    .hub-failure { display: flex; gap: 12px; flex-wrap: wrap; align-items: center; padding: 12px 16px;
        border-radius: var(--panel-radius); background: var(--surface); }
    .hub-failure span { flex: 1 1 12em; overflow-wrap: anywhere; }
    .hub-failure button { margin-inline-start: auto; }
    .hub-dot { width: 7px; height: 7px; border-radius: 50%; flex: none; background: var(--muted); }
    .hub-dot.is-ok { background: var(--success); }
    .hub-dot.is-warn { background: var(--warning); }
    .hub-row-name, .hub-recent-title { flex: 1; min-width: 0; font-size: 14px; font-weight: 500; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
    .hub-row-meta, .hub-recent-time { max-width: 42%; font-size: 13px; color: var(--muted); text-align: end; font-variant-numeric: tabular-nums; overflow-wrap: anywhere; }
    .hub-row-meta.is-warn { color: var(--warning); font-weight: 550; }
    .hub-chevron { flex: none; color: var(--muted); font-size: 16px; line-height: 1; }
    .hub-counters { display: flex; flex-wrap: wrap; gap: 12px; }
    .hub-counter-card {
        display: grid;
        grid-template-columns: minmax(0, 1fr);
        align-content: space-between;
        flex: 1 1 max-content;
        gap: 14px;
        padding: 14px 16px;
    }
    .hub-counter-head { font-size: 14px; font-weight: 550; }
    .hub-counter-head span { min-width: 0; color: var(--content); overflow-wrap: anywhere; text-wrap: balance; }
    .hub-counter-num { font-size: 28px; line-height: 1.1; font-weight: 650; letter-spacing: -0.02em; font-variant-numeric: tabular-nums; }
    .hub-recent-section { display: grid; gap: 4px; }
    .hub-recent-head h2, .hub-group-label { font-size: 14px; font-weight: 600; color: var(--content); margin: 0; }
    .hub-recent-all { min-height: 44px; }
    .hub-recent-row { padding: 8px 14px; }
    .hub-tag { max-width: 35%; padding: 2px 7px; border-radius: 6px; font-size: 12px; font-weight: 550; background: var(--choice-bg); overflow-wrap: anywhere; }
    .hub-search-results { display: grid; gap: 12px; }
    .hub-group-label { padding-block: 10px; }
    .hub-search-empty { padding: 28px 16px; text-align: center; }
    .info-hub-nav a:active { background: var(--row-selected); }
    @media (hover: hover) {
        .info-hub-nav a:hover, .hub-quick-menu button:hover:not(:disabled) { background: var(--row-hover); }
    }
    .source-heading { display: flex; gap: 10px; align-items: center; flex-wrap: wrap; }
    .source-copy { flex: 1 1 180px; min-width: 0; } .source-copy h2 { font-size: 15px; margin: 0; } .source-copy .location { font-size: 12px; overflow-wrap: anywhere; }
    .source-icon { width: 34px; height: 34px; border-radius: 10px; background: var(--surface-subtle); display: grid; place-items: center; color: var(--muted); }
    .source-state { font-size: 12px; font-weight: 550; color: var(--muted); }
    .sources-panel .source { padding-block: 16px 6px; gap: 8px; } .sources-panel .source > p { font-size: 13px; }
    .sources-panel .source .actions { gap: 6px; margin-top: 4px; flex-wrap: wrap; justify-content: flex-start; } .sources-panel .source .actions button { font-size: 13px; border-radius: 8px; }
    @media (min-width: 761px) { .sources-panel .source > p { margin-inline-start: 44px; } .source-heading { align-items: flex-start; } .sources-panel .source .actions { margin-inline-start: 44px; } }
    @media (max-width: 760px) {
        .data-tabs { flex-wrap: nowrap; overflow-x: auto; scrollbar-width: none; max-width: 100%; -webkit-overflow-scrolling: touch; }
        .data-tabs::-webkit-scrollbar { display: none; } .data-tabs button { flex: 0 0 auto; white-space: nowrap; }
        .content.mobile-overview { padding: 0 var(--mobile-gutter, 16px) 28px; gap: 14px; }
    }
    @media (max-width: 480px) { dialog dl { grid-template-columns: minmax(0, 1fr); gap: 4px 0; } dialog dl dd + dt { margin-top: 8px; } }
    @media (pointer: coarse), (max-width: 760px) { .imap-preset-pill, .page-actions button, .data-panel.card > .row.between :global(button) { min-height: 44px; } }
</style>
