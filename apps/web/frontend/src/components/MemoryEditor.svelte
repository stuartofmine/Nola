<script lang="ts">
    import { memoryKinds } from '../lib/memoryCenter';
    import { workspacePageApi } from '../lib/workspacePageLocation';
    const api = workspacePageApi(unscopedApi);
    import { workspaceDialog } from '../lib/workspacePageLocation';
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    const ownDialog = workspaceDialog();
    import { workspaceUnloadScope } from '../lib/workspacePageLocation';
    const acceptsWorkspaceUnload = workspaceUnloadScope();
    import {onMount, tick, untrack} from 'svelte';
    import {api as unscopedApi, ApiError, errorMessage} from '../lib/api';
    import {locale, t} from '../lib/i18n';
    import {memoryDraft, memoryWriteReceipt} from '../lib/memoryCenter';
    import type {MemoryRecord} from '../lib/memoryCenter';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    let {record, onclose, onrefresh}: {record?: MemoryRecord; onclose: () => void; onrefresh: () => Promise<void>} = $props();
    let draft = $state(untrack(() => memoryDraft(record))), tags = $state(untrack(() => record?.tags.join(', ') ?? ''));
    const baseline = untrack(() => JSON.stringify({draft: memoryDraft(record), tags: record?.tags.join(', ') ?? ''}));
    let saving = $state(false), conflict = $state(false), saveError = $state('');
    let dialog: HTMLDialogElement, confirmation: ConfirmationDialog;
    let disposed = false;
    const dirty = $derived(JSON.stringify({draft, tags}) !== baseline);
    onMount(() => {dialog.showModal(); return () => {disposed = true;};});
    async function close(event?: Event) {
        event?.preventDefault(); if (saving) return;
        if ((dirty || saveError || conflict) && !await confirmation.ask({title: t($locale, 'memoryCenter.discard'), description: t($locale, 'memoryCenter.discardBody'), confirmLabel: t($locale, 'data_sources.discard.confirm'), destructive: true})) return;
        if (!disposed) {dialog.close(); onclose();}
    }
    async function save() {
        if (saving || conflict || !draft.content.trim()) return;
        const payload = {...draft, tags: tags.split(',').map(tag => tag.trim()).filter(Boolean)};
        saving = true;
        saveError = '';
        try {
            const response = await api('/api/memory', {method: 'POST', body: JSON.stringify(record ? {operation: 'revise', id: record.id, expected_updated_at: record.updated_at, draft: payload} : {operation: 'create', draft: payload})});
            if (disposed) return;
            memoryWriteReceipt(response, payload, record?.id);
            await onrefresh();
            if (!disposed) {dialog.close(); onclose();}
        } catch (cause) {
            if (!disposed) {
                conflict = cause instanceof ApiError && cause.status === 409;
                if (!conflict) saveError = errorMessage(cause);
                try { await onrefresh(); } catch { /* Keep editor open with error for retry. */ }
                await tick();
            }
        } finally {if (!disposed) saving = false;}
    }
</script>
<svelte:window onbeforeunload={event => { if (!acceptsWorkspaceUnload(event)) return;if (dirty || saving || saveError || conflict) {event.preventDefault(); event.returnValue = '';}}} />
<ConfirmationDialog bind:this={confirmation} />
<dialog use:ownDialog use:dialogBackdropDismiss={() => { if (!saving) void close(); }} bind:this={dialog} oncancel={close} aria-labelledby="memory-editor-title">
    <form onsubmit={event => {event.preventDefault(); void save();}} aria-busy={saving}>
        <h2 id="memory-editor-title">{t($locale, record ? 'memoryCenter.revise' : 'memoryCenter.create')}</h2>
        {#if conflict}
            <p role="alert" class="error">{t($locale, 'memoryCenter.conflict')}</p>
        {:else if saveError}
            <p role="alert" class="error">{t($locale, 'memoryCenter.uncertain')} ({saveError})</p>
        {/if}
        <fieldset disabled={saving}>
            <label>{t($locale, 'memoryCenter.content')}<textarea bind:value={draft.content} rows="6" required maxlength="100000"></textarea></label>
            <label>{t($locale, 'memoryCenter.summary')}<textarea bind:value={draft.summary} rows="2"></textarea></label>
            <div class="classification">
                <label>{t($locale, 'memoryCenter.scope')}<select bind:value={draft.scope}>{#if !['global', 'workspace', 'conversation', 'turn'].includes(draft.scope)}<option value={draft.scope}>{draft.scope}</option>{/if}{#each ['global', 'workspace', 'conversation', 'turn'] as value}<option {value}>{t($locale, `memoryCenter.scope.${value}`)}</option>{/each}</select></label>
                <label>{t($locale, 'memoryCenter.kind')}<select bind:value={draft.kind}>{#each memoryKinds as value}<option {value}>{t($locale, `memoryCenter.kind.${value}`)}</option>{/each}</select></label>
            </div>
            <label>{t($locale, 'memoryCenter.tags')}<input bind:value={tags} /></label>
            {#if record && record.source && record.source !== 'user' && record.source !== 'manual'}
                {@const srcKey = record.source.trim().toLowerCase()}
                <p class="source-note muted">{t($locale, 'memoryCenter.source')}: {srcKey === 'explicit_user_memory_management' ? t($locale, 'memoryCenter.sourceManual') : (srcKey === 'auto_extracted' || srcKey === 'extracted' || srcKey === 'automatic') ? t($locale, 'memoryCenter.sourceAuto') : record.source}</p>
            {/if}
        </fieldset>
        <div class="actions"><button type="button" disabled={saving} onclick={() => close()}>{t($locale, 'shell.cancel')}</button><button type="submit" class="primary" disabled={saving || conflict || !draft.content.trim()}>{t($locale, saving ? 'models.saving' : saveError ? 'shell.retry' : 'memoryCenter.save')}</button></div>
    </form>
</dialog>
<style>
    dialog { max-width: 640px; padding: 0; overflow: hidden; }
    form { display: flex; flex-direction: column; gap: 12px; max-height: calc(100dvh - 34px); padding: clamp(14px, 3vw, 22px); }
    h2 { margin: 0; }
    fieldset, label, .classification { display: grid; gap: 12px; min-width: 0; }
    fieldset { min-height: 0; margin: 0 -4px; padding: 4px; border: 0; overflow-y: auto; overscroll-behavior: contain; }
    label { gap: 6px; }
    .classification { grid-template-columns: repeat(auto-fit, minmax(min(132px, 100%), 1fr)); align-items: end; }
    textarea, input, select { width: 100%; min-width: 0; box-sizing: border-box; }
    textarea { padding: 10px 12px; border: 1px solid var(--input-border); border-radius: var(--radius-control); background: var(--input-bg); color: inherit; font: inherit; resize: vertical; }
    .actions { flex: none; display: flex; flex-wrap: wrap; gap: 8px; justify-content: flex-end; }
    button { min-height: 44px; }
    [role="alert"] { margin: 0; max-height: 22dvh; overflow-y: auto; color: var(--danger); overflow-wrap: anywhere; }
    @media (max-height: 650px) { textarea[rows="6"] { height: 6rem; } }
</style>
