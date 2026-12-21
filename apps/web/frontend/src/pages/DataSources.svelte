<script module lang="ts">
    import type { DataSource, SourceUsage } from '../lib/dataSources';

    let cachedSources: DataSource[] = [];
    let cachedSourcesLoaded = false;
    let cachedUsage: SourceUsage[] = [];
    let cachedUsageLoaded = false;
</script>

<script lang="ts">
    import { workspaceBeforeUnload, workspaceDialog, workspacePageApi, workspacePageLocation } from '../lib/workspacePageLocation';
    const api = workspacePageApi(unscopedApi);
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    const ownDialog = workspaceDialog();
    const pageLocation = workspacePageLocation();
    const hostedInWorkspace = Boolean(pageLocation.key);
    import { onMount, tick } from 'svelte';
    import { api as unscopedApi, ApiError, errorMessage } from '../lib/api';
    import { sourceKindLabel } from '../lib/sourceKindLabel';
    import { locale, t } from '../lib/i18n';
    import { latestRequest } from '../lib/latestRequest';
    import { resultTime } from '../lib/results';
    import { conversationHref } from '../lib/conversations';
    import { DataSourceError, newSourceId, parseSources, parseUsage, sourceDraft, sourcePayload, sourceReceipt, deletionReceipt, sourceState, disclosureKey, replaceSource, sourcePolicies, sourceKinds, imapProviderPresets, mobileInformationTabs } from '../lib/dataSources';
    import RefreshButton from '../components/RefreshButton.svelte';
    import PrototypeIcon from '../components/PrototypeIcon.svelte';
    import ConfirmationDialog from '../components/ConfirmationDialog.svelte';
    import MemoryCenter from '../components/MemoryCenter.svelte';
    import InformationKnowledge from '../components/InformationKnowledge.svelte';
    let viewportWidth = $state(window.innerWidth);
    let confirmation: ConfirmationDialog;
    let dialog: HTMLDialogElement;
    let sources = $state<DataSource[]>(cachedSources);
    let usage = $state<SourceUsage[]>(cachedUsage);
    type InformationTab = 'overview' | 'knowledge' | 'sources' | 'memory' | 'usage';
    const desktopTabs: InformationTab[] = ['knowledge', 'sources', 'memory', 'usage'];
    const tabs = $derived<readonly InformationTab[]>(viewportWidth <= 760 ? mobileInformationTabs : desktopTabs);
    function tabAt(url: URL, width: number): InformationTab {
        const requested = url.searchParams.get('tab');
        const compact = width <= 760;
        const available: readonly InformationTab[] = compact ? mobileInformationTabs : desktopTabs;
        if (requested === 'activity' || requested === 'usage') return 'usage';
        return available.find(item => item === requested) ?? (compact ? 'overview' : 'sources');
    }
    const initialTab = tabAt(pageLocation.read(), window.innerWidth);
    let memoryVisited = $state(initialTab === 'memory');
    let tab = $state<InformationTab>(initialTab);
    let knowledgeVisited = $state(initialTab === 'knowledge');
    function selectTab(next: InformationTab, updateLocation = true) {
        if (next !== tab && !editorId) {
            notice = '';
            formError = undefined;
        }
        tab = next;
        readSection(next);
        if (next === 'memory') memoryVisited = true;
        if (next === 'knowledge') knowledgeVisited = true;
        if (updateLocation && pageLocation.active()) {
            const target = pageLocation.read();
            if (next === 'overview') target.searchParams.delete('tab'); else target.searchParams.set('tab', next);
            pageLocation.replace(target);
        }
    }
    function resizeSections() {
        const width = window.innerWidth;
        const crossed = (width <= 760) !== (viewportWidth <= 760);
        viewportWidth = width;
        if (crossed) selectTab(tabAt(pageLocation.read(), width), false);
    }
    const tabLabel = (item: InformationTab) => item === 'knowledge' ? 'chatKnowledge.knowledgePoints'
        : item === 'memory' && viewportWidth <= 760 ? 'memoryCenter.title' : `data_sources.tab.${item}`;
    const tabHint = (item: InformationTab) => item === 'overview' ? 'shell.informationOverviewHint'
        : item === 'usage' ? 'data_sources.section.usage_hint' : `shell.informationRow.${item}.hint`;
    const informationIcons: Partial<Record<InformationTab, string>> = {
        knowledge: 'M6 3h8l4 4v14H6z M14 3v5h4 M9 12h6 M9 16h6',
        sources: 'M3 6h7l2 2h9v12H3z',
        memory: 'M8 7a4 4 0 1 0 8 0a4 4 0 1 0-8 0 M4 22v-4a8 8 0 0 1 16 0v4',
        usage: 'M21 12a9 9 0 1 1-18 0a9 9 0 1 1 18 0 M12 6v6l4 2',
    };
    const overviewLabel = (item: InformationTab) => ['knowledge', 'sources'].includes(item) ? `shell.informationRow.${item}.title` : tabLabel(item);
    let heading = $state<HTMLHeadingElement>();
    let directory = $state<HTMLElement>();
    function focusSection(previous: InformationTab) {
        void tick().then(() => {
            if (disposed || !pageLocation.active() || viewportWidth > 760) return;
            const target = tab === 'overview'
                ? directory?.querySelector<HTMLAnchorElement>(`a[href$="tab=${previous}"]`)
                : heading;
            target?.focus({preventScroll: true});
        });
    }
    function restoreSection() {
        if (pageLocation.key || location.pathname !== '/data-sources') return;
        viewportWidth = window.innerWidth;
        const next = tabAt(pageLocation.read(), viewportWidth);
        if (next === tab) return;
        const previous = tab;
        if (previous !== 'overview' && next === 'overview') {
            const modal = document.activeElement?.closest<HTMLDialogElement>('dialog:modal')
                ?? document.querySelector<HTMLDialogElement>('dialog:modal');
            if (modal) {
                // Complete the editor's own cancel/discard flow before leaving its page.
                history.forward();
                if (typeof modal.requestClose === 'function') modal.requestClose();
                else if (modal.dispatchEvent(new Event('cancel', {cancelable: true}))) modal.close();
                return;
            }
        }
        selectTab(next, false);
        focusSection(previous);
    }
    function showDirectory() {
        if (!pageLocation.key && history.state?.nolaInformationSection) {
            history.back();
            return;
        }
        const previous = tab;
        selectTab('overview');
        focusSection(previous);
    }
    function openInformation(event: MouseEvent, item: InformationTab) {
        if (event.button !== 0 || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
        event.preventDefault();
        if (!pageLocation.key) history.pushState({...history.state, nolaInformationSection: true}, '', (event.currentTarget as HTMLAnchorElement).href);
        selectTab(item);
        focusSection('overview');
        if (!pageLocation.key) window.scrollTo(0, 0);
    }
    function tabKey(event: KeyboardEvent, index: number) {
        if (event.altKey || event.ctrlKey || event.metaKey) return;
        const next = event.key === 'ArrowRight' ? (index + 1) % tabs.length : event.key === 'ArrowLeft' ? (index + tabs.length - 1) % tabs.length
            : event.key === 'Home' ? 0 : event.key === 'End' ? tabs.length - 1 : null;
        if (next === null) return;
        event.preventDefault(); selectTab(tabs[next]);
        (event.currentTarget as HTMLElement).parentElement?.querySelectorAll<HTMLButtonElement>('[role="tab"]')[next]?.focus();
    }
    let sourcesLoaded = $state(cachedSourcesLoaded), usageLoaded = $state(cachedUsageLoaded);
    let sourcesLoading = $state(false), usageLoading = $state(false);
    let sourcesError = $state<unknown>(), usageError = $state<unknown>(), formError = $state<unknown>();
    let notice = $state('');
    let operation = $state('');
    let confirming = $state(false);
    let editorId = $state('');
    let existing = $state<DataSource>();
    let draft = $state(sourceDraft());
    let baseline = $state('');
    let disposed = false, editorVersion = 0, sourcesVersion = 0, usageVersion = 0;
    const sourceRead = latestRequest<DataSource[]>(), usageRead = latestRequest<SourceUsage[]>();
    const busy = $derived(!!operation || confirming);
    const dirty = $derived(!!editorId && JSON.stringify(draft) !== baseline);
    const policyKeys: Record<string, string> = { defaultEnabled: 'default', conversationOptIn: 'opt_in', askWhenRelevant: 'ask', blocked: 'blocked' };
    function message(error: unknown) { return error instanceof DataSourceError ? t($locale, error.key) : errorMessage(error); }
    function policyKey(policy: string, hint = false) { return `data_sources.policy.${policyKeys[policy]}${hint ? '_hint' : ''}`; }
    function locationPlaceholder(kind: string) {
        if (kind === 'http') return 'https://example.com/data.json';
        if (kind === 'rss') return 'https://example.com/feed.xml';
        if (kind === 'sqlite') return '~/data/app.sqlite';
        if (kind === 'git') return '~/projects/my-repo';
        if (kind === 'imap') return 'imap.gmail.com:993';
        if (kind === 'localFolder' || kind === 'directory') return '~/Documents/notes';
        return '~/Documents/notes.json';
    }
    function locationHintKey(kind: string) {
        if (kind === 'http') return 'data_sources.form.http_hint';
        if (kind === 'rss') return 'data_sources.form.rss_hint';
        if (kind === 'sqlite') return 'data_sources.form.sqlite_hint';
        if (kind === 'git') return 'data_sources.form.git_hint';
        if (kind === 'imap') return 'data_sources.form.imap_hint';
        return 'data_sources.form.local_hint';
    }
    function applyImapPreset(preset: typeof imapProviderPresets[number]) {
        if (!draft.name.trim()) draft.name = preset.label;
        draft.location = preset.host;
        draft.imapMailbox = preset.mailbox;
    }
    async function loadSources() {
        if (disposed) return;
        const version = ++sourcesVersion; sourcesLoading = true;
        try {
            const value = await sourceRead.run(async signal => parseSources(await api('/api/data-sources', { signal })));
            if (value && !disposed) { sources = value; sourcesLoaded = true; sourcesError = undefined; cachedSources = value; cachedSourcesLoaded = true; }
        } catch (cause) { if (!disposed && version === sourcesVersion) sourcesError = cause; }
        finally { if (!disposed && version === sourcesVersion) sourcesLoading = false; }
    }
    async function loadUsage() {
        if (disposed) return;
        const version = ++usageVersion; usageLoading = true;
        try {
            const value = await usageRead.run(async signal => parseUsage(await api('/api/data-sources/usage', { signal })));
            if (value && !disposed) { usage = value; usageLoaded = true; usageError = undefined; cachedUsage = value; cachedUsageLoaded = true; }
        } catch (cause) { if (!disposed && version === usageVersion) usageError = cause; }
        finally { if (!disposed && version === usageVersion) usageLoading = false; }
    }
    function cancelReads() { sourceRead.cancel(); usageRead.cancel(); ++sourcesVersion; ++usageVersion; sourcesLoading = false; usageLoading = false; }
    function readSection(section: InformationTab) {
        if (busy) return;
        if (section === 'sources' && !sourcesLoaded && !sourcesLoading) void loadSources();
        if (section === 'usage' && !usageLoaded && !usageLoading) void loadUsage();
    }
    onMount(() => {
        if (tab === 'sources') void loadSources();
        else if (tab === 'usage') void loadUsage();
        return () => { disposed = true; ++editorVersion; cancelReads(); };
    });
    let editorOpener: HTMLElement | undefined;
    async function edit(source?: DataSource) {
        if (busy || editorId) return;
        editorOpener = document.activeElement instanceof HTMLElement ? document.activeElement : undefined;
        ++editorVersion; existing = source ? structuredClone($state.snapshot(source)) : undefined;
        // The host accepts draft.id. Keep it across failed creates to avoid duplicate sources.
        try { editorId = source?.id ?? newSourceId(); }
        catch (cause) { formError = cause; notice = 'data_sources.error.mutation'; return; }
        draft = sourceDraft(source); baseline = JSON.stringify(draft);
        formError = undefined; notice = ''; await tick(); if (!disposed) dialog.showModal();
    }
    function closeNow() {
        dialog.close(); editorId = ''; existing = undefined; formError = undefined; ++editorVersion;
        const opener = editorOpener;
        editorOpener = undefined;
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
            try { payload = { ...payload, ...sourcePayload(draft), id }; } catch (cause) { formError = cause; return; }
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
            if (kind === 'delete') {
                deletionReceipt(response, id); sources = sources.filter(item => item.id !== id);
                notice = 'data_sources.success.deleted';
            } else if (kind === 'index') {
                notice = 'data_sources.success.indexed';
            } else {
                const saved = sourceReceipt(response, id);
                sources = replaceSource(sources, saved);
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
            if (cause instanceof ApiError && cause.status === 409) {
                formError = new DataSourceError('data_sources.error.conflict');
                if (!editorId) notice = 'data_sources.error.conflict';
            } else {
                formError = cause;
                notice = 'data_sources.error.mutation';
            }
        } finally {
            if (!disposed) {
                // Failure may have persisted a draft before validation. Never reset the editor.
                operation = 'refresh';
                await Promise.all([loadSources(), usageLoaded || tab === 'usage' ? loadUsage() : undefined]);
                operation = '';
                readSection(tab);
            }
        }
    }
    const beforeUnload = workspaceBeforeUnload(() => Boolean(dirty || operation));
</script>

<svelte:window onresize={resizeSections} onbeforeunload={beforeUnload} onpopstate={restoreSection} />
<svelte:head>{#if pageLocation.active()}<title>{t($locale, 'data_sources.header.title')} — Nola</title>{/if}</svelte:head>
<ConfirmationDialog bind:this={confirmation} />
{#snippet usageItems(records: SourceUsage[])}
    {#each records as record, index (`${record.id}:${index}`)}
        <article class="source"><div class="row between"><strong>{record.sourceTitle || record.sourceId}</strong><span>{t($locale, disclosureKey(record))}</span></div><p>{record.purpose}</p><p class="muted">{t($locale, 'data_sources.usage.consumer')}: {record.consumer} · {resultTime(record.usedAt, $locale)}</p>{#if record.conversationId}<a class="button" href={conversationHref(record.conversationId)}>{t($locale, 'data_sources.usage.conversation')}</a>{/if}</article>
    {:else}<p class="muted">{t($locale, 'data_sources.usage.empty')}</p>{/each}
{/snippet}
{#if viewportWidth <= 760 && tab !== 'overview'}<div class="information-back"><button type="button" onclick={showDirectory}><PrototypeIcon name="back" size={18} />{t($locale, 'shell.information')}</button></div>{/if}
{#if !hostedInWorkspace || viewportWidth <= 760}
<header class="page-header" class:mobile-overview={viewportWidth <= 760 && tab === 'overview'}><div><h1 tabindex="-1" bind:this={heading} id={viewportWidth <= 760 ? `data-tab-${tab}` : undefined}>{t($locale, tab !== 'overview' ? tabLabel(tab) : 'shell.information')}</h1><p class="muted">{t($locale, tabHint(tab))}</p></div><div class="actions page-actions">{#if tab === 'sources'}<button type="button" class="primary" disabled={busy || !sourcesLoaded} onclick={() => edit()}>{t($locale, 'data_sources.action.add')}</button>{/if}</div></header>
{/if}
<div class="content management-content" class:mobile-overview={viewportWidth <= 760 && tab === 'overview'} class:hosted-in-workspace={hostedInWorkspace && viewportWidth > 760}>
    {#if viewportWidth <= 760 && tab === 'overview'}
        <nav bind:this={directory} class="information-navigation" aria-label={t($locale, 'shell.information')}>
            {#each tabs as item (item)}
                <a href={`/data-sources?tab=${item}`} onclick={event => openInformation(event, item)}>
                    <svg aria-hidden="true" viewBox="0 0 24 24"><path d={informationIcons[item]} /></svg>
                    <span class="information-copy">
                        <strong>{t($locale, overviewLabel(item))}</strong>
                        <small>{t($locale, tabHint(item))}</small>
                    </span>
                    <span aria-hidden="true">›</span>
                </a>
            {/each}
        </nav>
    {/if}
    {#if viewportWidth > 760}
    <div class="data-toolbar">
        <div class="data-tabs" role="tablist" aria-label={t($locale, 'data_sources.header.title')}>
            {#each tabs as item, index}<button type="button" role="tab" id={`data-tab-${item}`} aria-controls={`data-panel-${item}`} aria-selected={tab === item} tabindex={tab === item ? 0 : -1} onclick={() => selectTab(item)} onkeydown={event => tabKey(event, index)}>{t($locale, tabLabel(item))}</button>{/each}
        </div>
        {#if hostedInWorkspace && tab === 'sources'}
            <div class="actions page-actions">
                <button type="button" class="primary" disabled={busy || !sourcesLoaded} onclick={() => edit()}>{t($locale, 'data_sources.action.add')}</button>
            </div>
        {/if}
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
                        <div class="source-copy">
                            <h2>{source.name}</h2>
                            <p class="muted location">{source.location}</p>
                        </div>
                        <span class="source-state">{t($locale, `data_sources.state.${sourceState(source)}`)}</span>
                    </div>
                    <p>{Object.hasOwn(policyKeys, source.accessPolicy) ? t($locale, policyKey(source.accessPolicy)) : source.accessPolicy} · {sourceKindLabel(source.kind, $locale)}</p>
                    {#if source.validationContract}<p class="muted">{source.validationContract.recordCount} {t($locale, 'data_sources.contract.records')} · {resultTime(source.validationContract.validatedAt, $locale)}</p>{/if}
                    <div class="actions"><button type="button" disabled={busy} onclick={() => edit(source)}>{t($locale, 'data_sources.action.edit')}</button><button type="button" disabled={busy} onclick={() => mutate('test', source)}>{t($locale, 'data_sources.action.test')}</button><button type="button" disabled={busy} onclick={() => mutate('index', source)}>{t($locale, 'data_sources.action.index')}</button></div>
                </article>
            {:else}
                <div class="source-empty">
                    <span aria-hidden="true"><PrototypeIcon name="folder" size={21} /></span>
                    <h2>{t($locale, 'data_sources.empty.title')}</h2>
                    <p class="muted">{t($locale, 'data_sources.empty.body')}</p>
                </div>
            {/each}
        {/if}
    </div>
    <div class="data-panel" id="data-panel-memory" role={viewportWidth <= 760 ? 'region' : 'tabpanel'} aria-labelledby="data-tab-memory" hidden={tab !== 'memory'}>{#if memoryVisited}<MemoryCenter />{/if}</div>
    <div class="card data-panel" id="data-panel-usage" role={viewportWidth <= 760 ? "region" : "tabpanel"} aria-labelledby={viewportWidth <= 760 ? "data-usage-heading" : "data-tab-usage"} hidden={tab !== 'usage'} aria-busy={usageLoading}>
        <div class="row between"><h2 id="data-usage-heading">{t($locale, 'data_sources.section.usage')}</h2><RefreshButton disabled={busy} loading={usageLoading} refresh={loadUsage} /></div>
        <p class="muted">{t($locale, 'data_sources.section.usage_hint')}</p>
        {#if usageError}<div class="error" role="alert">{t($locale, 'data_sources.usage.load_failed')}: {message(usageError)}{#if usageLoaded}<p>{t($locale, 'data_sources.stale')}</p>{/if}</div>{/if}
        {#if usageLoading && !usageLoaded}<p role="status">{t($locale, 'activity.refreshing')}</p>{/if}
        {#if usageLoaded}{@render usageItems(usage)}{/if}
    </div>
</div>
<dialog use:ownDialog use:dialogBackdropDismiss={() => { if (!busy) void close(); }} bind:this={dialog} oncancel={close} aria-labelledby="source-editor-title">
    {#if editorId}<form onsubmit={event => { event.preventDefault(); void mutate('save'); }} aria-busy={!!operation}>
        <h2 id="source-editor-title">{t($locale, existing ? 'data_sources.modal.edit_title' : 'data_sources.modal.add_title')}</h2>
        <div class="source-fields">
            {#if formError}<div class="error" role="alert">{#if notice}{t($locale, notice)} {/if}{message(formError)}</div>{/if}
            {#if operation}<p role="status">{t($locale, operation === 'refresh' ? 'activity.refreshing' : operation === 'delete' ? 'data_sources.busy.delete' : 'data_sources.status.testing')}</p>{/if}
            <fieldset disabled={busy}>
                <label>{t($locale, 'data_sources.form.name')}<input bind:value={draft.name} required autocomplete="off" /></label>
                <div class="fields"><label>{t($locale, 'data_sources.form.kind')}<select bind:value={draft.kind}>{#if !sourceKinds.includes(draft.kind as typeof sourceKinds[number])}<option value={draft.kind} disabled>{draft.kind}</option>{/if}<option value="localFile">{t($locale, 'data_sources.kind.local')}</option><option value="localFolder">{t($locale, 'data_sources.kind.folder')}</option>{#if draft.kind === 'directory'}<option value="directory">{t($locale, 'data_sources.kind.folder')}</option>{/if}<option value="http">HTTP / HTTPS</option><option value="rss">{t($locale, 'data_sources.kind.rss')}</option><option value="sqlite">{t($locale, 'data_sources.kind.sqlite')}</option><option value="git">{t($locale, 'data_sources.kind.git')}</option><option value="imap">{t($locale, 'data_sources.kind.imap')}</option></select></label><label>{t($locale, 'data_sources.form.freshness')}<input type="text" inputmode="numeric" bind:value={draft.maximumAgeMinutes} required /></label></div>
                {#if draft.kind === 'imap'}
                    <div class="imap-presets">
                        <span class="imap-presets-label">{t($locale, 'data_sources.form.imap_presets')}</span>
                        <div class="imap-preset-pills">
                            {#each imapProviderPresets as preset}
                                <button type="button" class="imap-preset-pill" class:active={draft.location.trim().toLowerCase() === preset.host} onclick={() => applyImapPreset(preset)}>{preset.label}</button>
                            {/each}
                        </div>
                    </div>
                {/if}
                <label>{t($locale, 'data_sources.form.location')}<input bind:value={draft.location} required autocomplete="off" spellcheck="false" placeholder={locationPlaceholder(draft.kind)} /></label>
                {#if draft.kind === 'imap'}
                    <div class="fields">
                        <label>{t($locale, 'data_sources.form.imap_username')}<input type="email" bind:value={draft.imapUsername} required autocomplete="off" placeholder="you@gmail.com" /></label>
                        <label>{t($locale, 'data_sources.form.imap_mailbox')}<input bind:value={draft.imapMailbox} autocomplete="off" placeholder="INBOX" /></label>
                    </div>
                    <label>{t($locale, 'data_sources.form.imap_password')}<input type="password" bind:value={draft.imapPassword} autocomplete="new-password" placeholder={existing?.metadata?.hasSecret ? t($locale, 'data_sources.form.imap_password_saved') : 'xxxx xxxx xxxx xxxx'} required={!existing?.metadata?.hasSecret} /></label>
                    <div class="imap-security-note" role="note">
                        <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z" /><path d="m9 12 2 2 4-4" /></svg>
                        <p>{t($locale, 'data_sources.form.imap_hint')}</p>
                    </div>
                {:else}
                    <p class="muted">{t($locale, locationHintKey(draft.kind))}</p>
                {/if}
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
    .page-actions button { border-radius: 8px; min-height: 32px; padding: 0 13px; font-size: 13px; }
    .data-tabs button:hover:not(:disabled) { background: var(--composer-pill-hover-bg); border-color: transparent; color: var(--content); }
    .data-tabs button[aria-selected='true'] { background: var(--glass-pill-bg); border-color: var(--glass-pill-border); box-shadow: var(--glass-pill-shadow); color: var(--content); font-weight: 600; }
    .data-panel { display: grid; gap: 16px; min-width: 0; } .data-panel[hidden] { display: none; }
    .data-panel.card { border-radius: 14px; border-color: var(--hairline); padding: 20px 22px; }
    :global(:root[data-appearance='dark']) .data-panel.card { box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.055); }
    @media (prefers-color-scheme: dark) {
        :global(:root:not([data-appearance='light'])) .data-panel.card { box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.055); }
    }
    .source { border-top: 1px solid var(--border); padding-top: 16px; display: grid; gap: 8px; overflow-wrap: anywhere; }
    .location, dd { overflow-wrap: anywhere; } form, fieldset { display: grid; gap: 16px; } fieldset { border: 0; padding: 0; margin: 0; min-width: 0; }
    dl { display: grid; grid-template-columns: auto minmax(0, 1fr); gap: 8px 16px; } dt { color: var(--muted); } dd { margin: 0; }
    dialog { max-width: 720px; padding: 0; overflow: hidden; }
    dialog form {
        --inset: clamp(16px, 4vw, 24px);
        max-height: calc(100dvh - 36px);
        grid-template-rows: auto minmax(0, 1fr) auto;
        grid-template-columns: minmax(0, 1fr);
        gap: 0;
    }
    dialog form > h2 { padding: 16px var(--inset); border-bottom: 1px solid var(--hairline); margin: 0; }
    .source-fields {
        display: grid;
        grid-template-columns: minmax(0, 1fr);
        gap: 16px;
        overflow: auto;
        overscroll-behavior: contain;
        padding: 18px var(--inset);
        overflow-wrap: anywhere;
    }
    dialog form > .actions { padding: 12px var(--inset); border-top: 1px solid var(--hairline); }
    dialog form > .actions .danger { margin-inline-end: auto; }
    p { margin: 0; } .source h2 { font-size: 16px; }
    .hosted-in-workspace { padding-top: 16px; gap: 16px; }
    .source-empty { display: grid; justify-items: center; gap: 10px; padding: clamp(40px, 8vh, 80px) 20px; text-align: center; }
    .source-empty h2 { font-size: 15px; font-weight: 600; color: var(--content); margin: 2px 0 0; }
    .source-empty .muted { max-width: 460px; margin: 0; font-size: 13px; line-height: 1.65; text-wrap: balance; }
    .source-empty > span { display: grid; place-items: center; color: var(--muted); width: 48px; height: 48px; background: color-mix(in srgb, var(--content) 5%, var(--surface)); border: 1px solid var(--hairline); border-radius: 14px; box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.06); }
    .sources-panel { gap: 10px; }
    .sources-panel > .muted { margin: 0; font-size: 13px; }
    .data-panel.card > .row.between h2 { font-size: 14.5px; font-weight: 600; letter-spacing: -0.01em; }
    .data-panel.card > .row.between :global(button) {
        min-height: 30px;
        padding: 4px 12px;
        font-size: 12.5px;
        font-weight: 500;
        border-radius: 8px;
        border: 1px solid transparent;
        background: transparent;
        color: var(--muted);
        transition: background-color var(--motion-fast) ease, color var(--motion-fast) ease;
    }
    @media (hover: hover) {
        .data-panel.card > .row.between :global(button:hover:not(:disabled)) {
            background: var(--btn-ghost-hover-fill);
            border-color: transparent;
            color: var(--content);
        }
    }
    .data-toolbar { padding-bottom: 12px; border-bottom: 1px solid var(--hairline); display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap; gap: 12px; min-width: 0; }
    .imap-presets { display: grid; gap: 8px; }
    .imap-presets-label { font-size: 12.5px; color: var(--muted); font-weight: 500; }
    .imap-preset-pills { display: flex; flex-wrap: wrap; gap: 8px; }
    .imap-preset-pill { min-height: 32px; padding: 4px 12px; border-radius: 999px; border: 1px solid var(--hairline); background: var(--surface); color: var(--content); font-size: 13px; font-weight: 500; transition: background-color var(--motion-fast) ease, border-color var(--motion-fast) ease; }
    .imap-preset-pill:hover:not(:disabled) { background: var(--composer-pill-hover-bg); border-color: var(--glass-rim); }
    .imap-preset-pill.active { background: var(--accent-subtle); border-color: var(--accent); color: var(--accent); font-weight: 600; }
    .imap-security-note { display: flex; align-items: flex-start; gap: 10px; padding: 12px 14px; border-radius: 12px; border: 1px solid var(--hairline); background: var(--panel); color: var(--muted); font-size: 13px; line-height: 1.5; }
    .imap-security-note svg { flex: none; margin-top: 2px; color: var(--success); }
    .information-back { padding: 4px 16px 0; }
    .information-back button { display: flex; gap: 8px; align-items: center; min-height: 44px; padding: 4px; background: transparent; border: 0; }
    .information-navigation { display: grid; grid-template-columns: minmax(0, 1fr); background: var(--surface); border: 1px solid var(--hairline); border-radius: 18px; overflow: hidden; }
    .information-navigation a { position: relative; white-space: normal; height: auto; display: flex; align-items: center; gap: 14px; padding: 14px; min-height: 74px; outline-offset: -3px; }
    .information-navigation a + a::before { content: ''; position: absolute; inset: 0 0 auto 48px; height: 1px; background: var(--border); }
    .information-navigation a:hover { background: var(--accent-subtle); }
    .information-navigation svg { flex: none; width: 20px; height: 20px; fill: none; stroke: currentColor; stroke-width: 1.6; stroke-linejoin: round; stroke-linecap: round; }
    .information-copy { flex: 1; min-width: 0; display: grid; gap: 3px; overflow-wrap: anywhere; }
    .information-copy strong { font-size: 16px; line-height: 22px; font-weight: 600; }
    .information-copy small { font-size: 14px; line-height: 1.45; color: var(--muted); }
    @media (max-width: 760px) {
        .data-tabs { flex-wrap: nowrap; overflow-x: auto; scrollbar-width: none; max-width: 100%; -webkit-overflow-scrolling: touch; }
        .data-tabs::-webkit-scrollbar { display: none; }
        .data-tabs button { flex: 0 0 auto; white-space: nowrap; }
        .page-header.mobile-overview { padding: 4px 20px 22px; }
        .page-header.mobile-overview h1 { font-size: 28px; line-height: 36px; font-weight: 650; }
        .page-header.mobile-overview p { font-size: 15px; line-height: 24px; margin-top: 6px; }
        .content.mobile-overview { padding: 0 20px 28px; gap: 24px; }
    }
    @media (max-width: 480px) {
        dialog dl { grid-template-columns: minmax(0, 1fr); gap: 4px 0; }
        dialog dl dd + dt { margin-top: 8px; }
    }
    @media (pointer: coarse), (max-width: 760px) {
        .imap-preset-pill { min-height: 44px; }
    }
    .source-heading {
        display: flex;
        gap: 10px;
        align-items: center;
        flex-wrap: wrap;
    }
    .source-copy { flex: 1 1 180px; min-width: 0; }
    .source-copy h2 { font-size: 14px; }
    .source-copy .location { font-size: 12px; overflow-wrap: anywhere; }
    .source-icon {
        width: 34px;
        height: 34px;
        border-radius: 10px;
        background: var(--surface-subtle);
        display: grid;
        place-items: center;
        color: var(--muted);
    }
    .source-state { font-size: 12px; font-weight: 550; color: var(--muted); }
    .sources-panel .source { padding-block: 16px 6px; gap: 6px; }
    .sources-panel .source > p { font-size: 13px; }
    @media(min-width: 761px) {
        .sources-panel .source > p { margin-inline-start: 44px; }
        .source-heading { align-items: flex-start; }
    }
    .sources-panel .source .actions { gap: 6px; }
    .sources-panel .source .actions button { font-size: 13px; border-radius: 8px; }
</style>
