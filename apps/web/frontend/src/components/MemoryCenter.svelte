<script module lang="ts">
    import type { MemoryRecord } from '../lib/memoryCenter';
    type CoreProfileItem = { id: string; title: string; content: string; kind?: string };
    let cachedRecords: MemoryRecord[] = [], cachedCoreProfileItems: CoreProfileItem[] = [], cachedLoaded = false;
</script>

<script lang="ts">
    import { onMount, tick } from 'svelte';
    import { api as unscopedApi } from '../lib/api';
    import { locale, t } from '../lib/i18n';
    import { memoryKinds, memoryRecords, memoryView, memoryDeleteUrl, memoryDeletionConfirmed } from '../lib/memoryCenter';
    import { workspacePageApi, workspacePageLocation, workspaceUnloadScope } from '../lib/workspacePageLocation';
    import RefreshButton from './RefreshButton.svelte';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    import MemoryEditor from './MemoryEditor.svelte';
    const pageLocation = workspacePageLocation(), api = workspacePageApi(unscopedApi), acceptsWorkspaceUnload = workspaceUnloadScope();
    const pageSize = 50;
    let confirmation: ConfirmationDialog;
    let refreshButton = $state<HTMLButtonElement>(), editorOpener: HTMLButtonElement | undefined;
    let editing = $state(false), editRecord = $state<MemoryRecord>();
    let removing = $state(false), deletionFailed = $state(false), promoting = $state(false), promotionFailed = $state(false);
    let records = $state.raw<MemoryRecord[]>(cachedRecords), coreProfileItems = $state<CoreProfileItem[]>(cachedCoreProfileItems);
    let query = $state(''), selectedKind = $state(''), shown = $state(pageSize);
    let consolidating = $state(false), consolidateNotice = $state(''), loading = $state(false), failed = $state(false), loaded = $state(cachedLoaded);
    let disposed = false, controller: AbortController | undefined;
    const actionLocked = $derived((loading && !loaded) || removing || promoting || editing);
    const percent = $derived(new Intl.NumberFormat($locale, { style: 'percent', maximumFractionDigits: 0 }));
    const visible = $derived(memoryView(records, query, $locale).filter(r => !selectedKind || r.kind === selectedKind));
    function edit(record: MemoryRecord | undefined, opener: HTMLButtonElement) {
        if (actionLocked) return;
        editRecord = record ? $state.snapshot(record) : undefined; editorOpener = opener; editing = true;
    }
    async function closeEditor() {
        editing = false; await tick();
        if (!disposed && pageLocation.active()) (editorOpener?.isConnected ? editorOpener : refreshButton)?.focus();
    }
    async function load() {
        if (loading || disposed) return;
        loading = true; controller = new AbortController();
        try {
            const [memResp, profileResp] = await Promise.all([
                api('/api/memory', { signal: controller.signal }),
                api<{ items?: CoreProfileItem[] }>('/api/memory/core-profile', { signal: controller.signal }).catch(() => ({ items: [] })),
            ]);
            const next = memoryRecords(memResp);
            if (!disposed) {
                records = cachedRecords = next;
                coreProfileItems = cachedCoreProfileItems = Array.isArray(profileResp?.items) ? profileResp.items : [];
                loaded = cachedLoaded = true; failed = false;
            }
        } catch { if (!disposed) failed = true; }
        finally { if (!disposed) loading = false; }
    }
    async function runConsolidate() {
        if (consolidating || actionLocked) return;
        consolidating = true; consolidateNotice = '';
        try {
            const res = await api<{ mergedDuplicates?: number; backfilledEmbeddings?: number; promotedCoreProfile?: number }>('/api/memory/consolidate', { method: 'POST', body: '{}' });
            if (!disposed) {
                consolidateNotice = t($locale, 'memoryCenter.consolidateDone', { merged: String(res?.mergedDuplicates ?? 0), embedded: String(res?.backfilledEmbeddings ?? 0), promoted: String(res?.promotedCoreProfile ?? 0) });
                await load();
            }
        } catch { if (!disposed) failed = true; }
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
    async function remove(target: MemoryRecord, opener: HTMLButtonElement) {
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
                records = cachedRecords = records.filter(r => r.id !== id);
            } catch { if (!disposed) deletionFailed = true; }
            if (!disposed) await load();
        } finally {
            if (!disposed) {
                removing = false; await tick();
                if (pageLocation.active()) (opener.isConnected ? opener : refreshButton)?.focus();
            }
        }
    }
    onMount(() => { void load(); return () => { disposed = true; controller?.abort(); }; });
</script>
<svelte:window onbeforeunload={event => { if (acceptsWorkspaceUnload(event) && (removing || promoting)) { event.preventDefault(); event.returnValue = ''; } }} />
<ConfirmationDialog bind:this={confirmation} />
{#if editing}<MemoryEditor record={editRecord} onclose={closeEditor} onrefresh={load} />{/if}
<section class="memory-center card" aria-busy={loading || promoting}>
    <header class="memory-header">
        <div class="memory-heading"><h2>{t($locale, 'memoryCenter.title')}</h2><p class="muted">{t($locale, 'memoryCenter.hint')}</p></div>
        <div class="memory-actions">
            <button type="button" disabled={actionLocked || consolidating || !loaded} onclick={() => void runConsolidate()}>{t($locale, consolidating ? 'memoryCenter.consolidating' : 'memoryCenter.consolidate')}</button>
            <button type="button" class="primary" disabled={actionLocked || consolidating || !loaded} onclick={event => edit(undefined, event.currentTarget)}>{t($locale, 'memoryCenter.create')}</button>
            <RefreshButton bind:element={refreshButton} disabled={removing || promoting || consolidating} {loading} refresh={load} />
        </div>
    </header>
    {#if consolidateNotice}<p role="status" class="consolidate-notice">{consolidateNotice}</p>{/if}
    {#if loaded}
        <section class="core-profile-card">
            <div class="row between"><strong>{t($locale, 'memoryCenter.coreProfileTitle')}</strong><span class="muted">{coreProfileItems.length}</span></div>
            <p class="muted core-profile-hint">{t($locale, 'memoryCenter.coreProfileHint')}</p>
            {#if coreProfileItems.length > 0}
                <ul class="core-profile-list">{#each coreProfileItems.slice(0, 8) as item (item.id)}<li><strong>{item.title}</strong>: {item.content}</li>{/each}</ul>
            {:else}
                <p class="muted core-profile-hint">{t($locale, 'memoryCenter.coreProfileEmpty')}</p>
            {/if}
        </section>
    {/if}
    <div class="memory-filters">
        <label>{t($locale, 'memoryCenter.search')}<input type="search" bind:value={query} oninput={() => (shown = pageSize)} /></label>
        <label>{t($locale, 'memoryCenter.kind')}<select bind:value={selectedKind} onchange={() => (shown = pageSize)}>
            <option value="">{t($locale, 'memoryCenter.allKinds')}</option>
            {#each memoryKinds as kind}{#if kind === selectedKind || records.some(r => r.kind === kind)}<option value={kind}>{t($locale, `memoryCenter.kind.${kind}`)}</option>{/if}{/each}
        </select></label>
    </div>
    {#if loading && !loaded}<p role="status">{t($locale, 'memoryCenter.loading')}</p>{/if}
    {#if failed}<p role="alert" class="error">{t($locale, 'memoryCenter.failed')}{#if loaded} {t($locale, 'data_sources.stale')}{/if}</p>{/if}
    {#if deletionFailed}<p role="alert" class="error">{t($locale, 'memoryCenter.deleteFailed')}</p>{/if}
    {#if promotionFailed}<p role="alert" class="error">{t($locale, 'memoryCenter.promoteFailed')}</p>{/if}
    {#if loaded}
        {#each visible.slice(0, shown) as record (record.id)}
            <article>
                <div class="row between"><strong>{['global', 'workspace', 'conversation', 'turn'].includes(record.scope) ? t($locale, `memoryCenter.scope.${record.scope}`) : record.scope} · {memoryKinds.includes(record.kind) ? t($locale, `memoryCenter.kind.${record.kind}`) : record.kind}</strong></div>
                <p class="memory-content">{record.content}</p>
                {#if record.summary}<p>{record.summary}</p>{/if}
                <p class="muted">{t($locale, 'memoryCenter.source')}: {record.source} · {t($locale, 'memoryCenter.confidence')}: {percent.format(record.confidence)}</p>
                {#if record.tags.length}<p class="muted">{record.tags.join(' · ')}</p>{/if}
                <div class="actions">
                    {#if record.scope !== 'global'}<button type="button" disabled={actionLocked} onclick={() => void promote(record)}>{t($locale, 'memoryCenter.promote')}</button>{/if}
                    <button type="button" disabled={actionLocked} onclick={event => edit(record, event.currentTarget)}>{t($locale, 'memoryCenter.revise')}</button>
                    <button type="button" class="danger" disabled={actionLocked} onclick={event => remove(record, event.currentTarget)}>{t($locale, 'memoryCenter.delete')}</button>
                </div>
            </article>
        {:else}
            {#if (query.trim() || selectedKind) && records.length > 0}
                <div class="empty-search"><p role="status">{t($locale, 'memoryCenter.empty')}</p><button type="button" onclick={() => { query = ''; selectedKind = ''; }}>{t($locale, 'memoryCenter.clearSearch')}</button></div>
            {:else}
                <p role="status" class="muted">{t($locale, 'memoryCenter.noMemories')}</p>
            {/if}
        {/each}
        {#if visible.length > shown}<button type="button" onclick={() => (shown += pageSize)}>{t($locale, 'activity.loadMore')} ({shown} / {visible.length})</button>{/if}
    {/if}
</section>
<style>
    .memory-header { display: flex; flex-wrap: wrap; align-items: flex-start; justify-content: space-between; gap: 12px 16px; }
    .memory-heading { display: grid; gap: 4px; flex: 1 1 240px; min-width: 0; } .memory-heading h2 { margin: 0; font-size: 1.0625rem; }
    .memory-actions { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; min-width: 0; max-width: 100%; }
    .memory-actions :global(button) { max-width: 100%; white-space: normal; overflow-wrap: anywhere; }
    section, article, label { display: grid; gap: 12px; min-width: 0; }
    .memory-filters { display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, min(40%, 180px)); gap: 12px; }
    @media (max-width: 560px) { .memory-center .memory-filters { grid-template-columns: minmax(0, 1fr); } .memory-actions :global(button) { flex: 1 1 auto; } }
    input, select { width: 100%; min-width: 0; box-sizing: border-box; } section { overflow-wrap: anywhere; }
    article { border-top: 1px solid var(--border); padding-top: 16px; overflow-wrap: anywhere; }
    .memory-content { white-space: pre-wrap; user-select: text; } p { margin: 0; }
    .empty-search { display: flex; flex-wrap: wrap; align-items: center; gap: 10px; }
    .consolidate-notice { padding: 10px 12px; border-radius: 10px; background: var(--panel); border: 1px solid var(--hairline); font-size: 13px; }
    .core-profile-card { display: grid; gap: 8px; padding: 14px 16px; border-radius: 14px; background: var(--panel); border: 1px solid var(--hairline); }
    .core-profile-hint { font-size: 12.5px; }
    .core-profile-list { margin: 0; padding-left: 18px; display: grid; gap: 4px; font-size: 13px; line-height: 1.5; }
</style>
