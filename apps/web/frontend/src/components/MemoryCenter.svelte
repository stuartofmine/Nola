<script lang="ts">
    import { onMount, tick, type Snippet } from 'svelte';
    import { api as unscopedApi } from '../lib/api';
    import { locale, t } from '../lib/i18n';
    import { memoryKinds, memoryView, memoryDeleteUrl, memoryDeletionConfirmed, type MemoryRecord, type CoreProfileItem } from '../lib/memoryCenter';
    import { workspacePageApi, workspacePageLocation, workspaceUnloadScope } from '../lib/workspacePageLocation';
    import PageAction from './PageAction.svelte';
    import RefreshButton from './RefreshButton.svelte';
    import InformationEmpty from './InformationEmpty.svelte';
    import { conceptIcons } from '../lib/conceptIcons';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    import ActionMenu from './ActionMenu.svelte';
    import { menuOpener } from '../lib/dismissibleDisclosure';
    import SearchField from './SearchField.svelte';
    import MemoryEditor from './MemoryEditor.svelte';
    const pageLocation = workspacePageLocation(), api = workspacePageApi(unscopedApi), acceptsWorkspaceUnload = workspaceUnloadScope();
    const pageSize = 50;
    let confirmation: ConfirmationDialog;
    let createButton = $state<HTMLElement>(), editorOpener: HTMLElement | undefined;
    let editing = $state(false), editRecord = $state<MemoryRecord>();
    let removing = $state(false), deletionFailed = $state(false), promoting = $state(false), promotionFailed = $state(false);
    let { records, coreProfileItems, loading, loaded, readFailed, load, ondeleted, showHeading, place }: {
        records: MemoryRecord[]; coreProfileItems: CoreProfileItem[]; loading: boolean; loaded: boolean; readFailed: boolean;
        showHeading: boolean;
        /** The page draws these beside its title or tabs. */
        place: (actions: Snippet) => void;
        load: () => Promise<void>; ondeleted: (id: string) => void;
    } = $props();
    let query = $state(''), selectedKind = $state(''), shown = $state(pageSize);
    let consolidating = $state(false), consolidateNotice = $state(''), consolidateFailed = $state(false);
    let disposed = false;
    const actionLocked = $derived(loading || consolidating || removing || promoting || editing);
    const percent = $derived(new Intl.NumberFormat($locale, { style: 'percent', maximumFractionDigits: 0 }));
    /** Nothing is kept yet. The page then shows how to start, and Core says when that changes. */
    const unused = $derived(loaded && !records.length && !coreProfileItems.length && !readFailed);
    const visible = $derived(memoryView(records, query, $locale).filter(r => !selectedKind || r.kind === selectedKind));
    function edit(record: MemoryRecord | undefined, opener: HTMLElement) {
        if (actionLocked) return;
        editRecord = record ? $state.snapshot(record) : undefined; editorOpener = opener; editing = true;
    }
    async function closeEditor() {
        editing = false; await tick();
        if (!disposed && pageLocation.active()) (editorOpener?.isConnected ? editorOpener : createButton)?.focus();
    }
    async function runConsolidate() {
        if (actionLocked) return;
        consolidating = true; consolidateFailed = false; consolidateNotice = '';
        try {
            const res = await api<{ mergedDuplicates?: number; backfilledEmbeddings?: number; promotedCoreProfile?: number }>('/api/memory/consolidate', { method: 'POST', body: '{}' });
            if (!disposed) {
                consolidateNotice = t($locale, 'memoryCenter.consolidateDone', { merged: String(res?.mergedDuplicates ?? 0), embedded: String(res?.backfilledEmbeddings ?? 0), promoted: String(res?.promotedCoreProfile ?? 0) });
                await load();
            }
        } catch { if (!disposed) consolidateFailed = true; }
        finally { if (!disposed) consolidating = false; }
    }
    async function promote(record: MemoryRecord) {
        if (actionLocked || record.scope === 'global') return;
        promoting = true; promotionFailed = false;
        try {
            await api('/api/memory', { method: 'POST', body: JSON.stringify({ operation: 'promote', id: record.id, expected_updated_at: record.updated_at }) });
            if (!disposed) await load();
        } catch { if (!disposed) promotionFailed = true; }
        finally { if (!disposed) promoting = false; }
    }
    async function remove(target: MemoryRecord, opener: HTMLElement) {
        const id = target.id;
        if (actionLocked || !records.some(r => r.id === id)) return;
        removing = true; deletionFailed = false;
        try {
            const approved = await confirmation.ask({ title: t($locale, 'memoryCenter.delete'), description: t($locale, 'memoryCenter.deleteBody'), confirmLabel: t($locale, 'memoryCenter.delete'), destructive: true });
            if (!approved || disposed) return;
            try {
                const receipt = await api(memoryDeleteUrl(target), { method: 'DELETE' });
                if (disposed) return;
                if (!memoryDeletionConfirmed(receipt, id)) throw new Error('Unconfirmed deletion');
                ondeleted(id);
            } catch { if (!disposed) deletionFailed = true; }
            if (!disposed) await load();
        } finally {
            if (!disposed) {
                removing = false; await tick();
                if (pageLocation.active()) (opener.isConnected ? opener : createButton)?.focus();
            }
        }
    }
    onMount(() => { place(actions); void load(); return () => { disposed = true; }; });
    const formatMemoryScope = (scope: string) => {
        if (['global', 'workspace', 'conversation', 'turn'].includes(scope)) return t($locale, `memoryCenter.scope.${scope}`);
        for (const prefix of ['workspace', 'conversation', 'turn'] as const) {
            if (scope.startsWith(`${prefix}:`)) {
                const suffix = scope.slice(prefix.length + 1).trim();
                const base = t($locale, `memoryCenter.scope.${prefix}`);
                return suffix ? `${base} · ${suffix}` : base;
            }
        }
        return scope;
    };
    const formatMemorySource = (source: string) => {
        const s = source.trim().toLowerCase();
        if (s === 'explicit_user_memory_management' || s === 'manual' || s === 'user') return t($locale, 'memoryCenter.sourceManual');
        if (s === 'auto_extracted' || s === 'extracted' || s === 'automatic') return t($locale, 'memoryCenter.sourceAuto');
        return source;
    };
    // How sure Nola is only means something for what it worked out by itself.
    const facts = (record: MemoryRecord) => {
        const typed = formatMemorySource(record.source) === t($locale, 'memoryCenter.sourceManual');
        return [
            memoryKinds.includes(record.kind) ? t($locale, `memoryCenter.kind.${record.kind}`) : record.kind,
            ...(record.scope === 'global' ? [] : [formatMemoryScope(record.scope)]),
            ...(record.summary && record.summary !== record.content ? [record.summary] : []),
            ...record.tags,
            formatMemorySource(record.source),
            ...(typed ? [] : [`${t($locale, 'memoryCenter.confidence')} ${percent.format(record.confidence)}`]),
            new Intl.DateTimeFormat($locale, { dateStyle: 'medium' }).format(new Date(record.updated_at)),
        ].join(' · ');
    };
</script>
<svelte:window onbeforeunload={event => { if (acceptsWorkspaceUnload(event) && (removing || promoting)) { event.preventDefault(); event.returnValue = ''; } }} />
<ConfirmationDialog bind:this={confirmation} />
{#if editing}<MemoryEditor record={editRecord} onclose={closeEditor} onrefresh={load} />{/if}
{#snippet refreshAction()}<RefreshButton disabled={removing || promoting || consolidating} {loading} refresh={load} />{/snippet}
{#snippet actions()}
    {#if records.length || consolidating}
        <PageAction icon="sparkle" label={t($locale, consolidating ? 'memoryCenter.consolidating' : 'memoryCenter.consolidate')} disabled={actionLocked || !loaded} onclick={() => void runConsolidate()} />
    {/if}
    {#if !unused}{@render create()}{/if}
{/snippet}
{#snippet create()}
    <PageAction primary labelled={unused} label={t($locale, 'memoryCenter.create')} data-testid="memory-create" disabled={actionLocked || !loaded}
        bind:element={createButton} onclick={() => { if (createButton) edit(undefined, createButton); }} />
{/snippet}
<section class="memory-center card" aria-busy={loading || promoting}>
    {#if !unused && (showHeading || !records.length)}
        <header class="memory-header">
            {#if showHeading}
                <div class="memory-heading"><h2>{t($locale, 'memoryCenter.title')}</h2><p>{t($locale, 'memoryCenter.hint')}</p></div>
            {/if}
            {#if !records.length}{@render refreshAction()}{/if}
        </header>
    {/if}
    {#if consolidateNotice}<p role="status" class="consolidate-notice">{consolidateNotice}</p>{/if}
    {#if loaded && coreProfileItems.length}
        <section class="core-profile-card">
            <div class="row between"><strong>{t($locale, 'memoryCenter.coreProfileTitle')}</strong><span class="muted">{coreProfileItems.length}</span></div>
            <p class="core-profile-hint">{t($locale, 'memoryCenter.coreProfileHint')}</p>
            <ul class="core-profile-list">{#each coreProfileItems.slice(0, 8) as item (item.id)}<li><strong>{item.title}</strong>: {item.content}</li>{/each}</ul>
        </section>
    {/if}
    {#if records.length}
        <div class="memory-filters">
            <SearchField label={t($locale, 'memoryCenter.search')} bind:value={query} oninput={() => (shown = pageSize)} />
            <select aria-label={t($locale, 'memoryCenter.kind')} bind:value={selectedKind} onchange={() => (shown = pageSize)}>
                <option value="">{t($locale, 'memoryCenter.allKinds')}</option>
                {#each memoryKinds as kind}{#if kind === selectedKind || records.some(r => r.kind === kind)}<option value={kind}>{t($locale, `memoryCenter.kind.${kind}`)}</option>{/if}{/each}
            </select>
            {@render refreshAction()}
        </div>
    {/if}
    {#if loading && !loaded}<p role="status">{t($locale, 'memoryCenter.loading')}</p>{/if}
    {#if readFailed || consolidateFailed}<p role="alert" class="error">{t($locale, 'memoryCenter.failed')}{#if loaded}{' '}{t($locale, 'data_sources.stale')}{/if}</p>{/if}
    {#if deletionFailed}<p role="alert" class="error">{t($locale, 'memoryCenter.deleteFailed')}</p>{/if}
    {#if promotionFailed}<p role="alert" class="error">{t($locale, 'memoryCenter.promoteFailed')}</p>{/if}
    {#if loaded}
        {#each visible.slice(0, shown) as record (record.id)}
            <article>
                <div class="memory-row">
                    <p class="memory-content">{record.content}</p>
                    <ActionMenu label={t($locale, 'chatInspector.moreActions')}>
                        {#if record.scope !== 'global'}<button type="button" disabled={actionLocked} onclick={() => void promote(record)}>{t($locale, 'memoryCenter.promote')}</button>{/if}
                        <button type="button" disabled={actionLocked} onclick={event => edit(record, menuOpener(event.currentTarget))}>{t($locale, 'memoryCenter.revise')}</button>
                        <button type="button" class="danger" disabled={actionLocked} onclick={event => remove(record, menuOpener(event.currentTarget))}>{t($locale, 'memoryCenter.delete')}</button>
                    </ActionMenu>
                </div>
                <p class="muted memory-facts">{facts(record)}</p>
            </article>
        {:else}
            {#if (query.trim() || selectedKind) && records.length > 0}
                <div class="empty-search"><p role="status">{t($locale, 'memoryCenter.empty')}</p><button type="button" onclick={() => { query = ''; selectedKind = ''; }}>{t($locale, 'memoryCenter.clearSearch')}</button></div>
            {:else if !readFailed && !coreProfileItems.length}
                <InformationEmpty page icon={conceptIcons.memory} title={t($locale, 'memoryCenter.noMemories')} detail={showHeading ? t($locale, 'memoryCenter.hint') : undefined}>{@render create()}</InformationEmpty>
            {/if}
        {/each}
        {#if visible.length > shown}<button type="button" onclick={() => (shown += pageSize)}>{t($locale, 'activity.loadMore')} ({shown} / {visible.length})</button>{/if}
    {/if}
</section>
<style>
    .memory-center { border-color: transparent; background: var(--group-bg); box-shadow: none; }
    .memory-header { display: flex; flex-wrap: wrap; align-items: flex-start; justify-content: space-between; gap: 12px 16px; }
    .memory-heading { display: grid; gap: 4px; flex: 1 1 240px; min-width: 0; } .memory-heading h2 { margin: 0; font-size: 1.0625rem; }
    .memory-heading p { font-size: .9375rem; line-height: 1.5; text-wrap: pretty; }
    section, article { display: grid; min-width: 0; }
    section { gap: 12px; }
    article { gap: 2px; }
    .memory-row { display: flex; align-items: flex-start; justify-content: space-between; gap: 12px; }
    .memory-row .memory-content { flex: 1; min-width: 0; padding-top: 4px; }
    .memory-facts { font-size: var(--text-detail); }
    .memory-header > :global(.refresh-button) { margin-inline-start: auto; }
    .memory-filters { display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, min(40%, 180px)) auto; align-items: center; gap: 12px; }
    @media (max-width: 560px) { .memory-center .memory-filters { grid-template-columns: minmax(0, 1fr) auto; gap: 10px 4px; } .memory-filters > :global(.search-field) { grid-column: 1 / -1; } }
    select { width: 100%; min-width: 0; box-sizing: border-box; } section { overflow-wrap: anywhere; }
    article { border-top: 1px solid var(--row-divider); padding-top: 10px; overflow-wrap: anywhere; }
    .memory-content { white-space: pre-wrap; user-select: text; line-height: 1.6; max-width: 65ch; } p { margin: 0; }
    .empty-search { display: flex; flex-wrap: wrap; align-items: center; gap: 10px; }
    .consolidate-notice { padding: 10px 12px; border-radius: 10px; background: var(--panel); border: 1px solid var(--hairline); font-size: var(--text-detail); }
    .core-profile-card { display: grid; gap: 8px; padding: 14px 16px; border-radius: var(--field-radius); background: var(--glass-track-bg); }
    .core-profile-hint { font-size: var(--text-panel); color: var(--content); }
    .core-profile-list { margin: 0; padding-inline-start: 18px; display: grid; gap: 6px; font-size: var(--text-panel); line-height: 1.55; }
</style>
