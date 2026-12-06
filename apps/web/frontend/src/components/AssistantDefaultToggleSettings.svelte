<script lang="ts">
    import { onMount } from 'svelte';
    import { api as unscopedApi } from '../lib/api';
    import { workspaceBeforeUnload, workspacePageApi } from '../lib/workspacePageLocation';
    import { locale, t } from '../lib/i18n';
    import {
        confirmAssistantDefaultToggle,
        parseAssistantDefaultToggle,
        type AssistantDefaultToggle,
    } from '../lib/assistantDefaultToggle';
    import ConfirmationDialog from './ConfirmationDialog.svelte';

    let {
        endpoint,
        titleId,
        titleKey,
        scopeKeys,
        enabledKey,
        deniedKey = '',
        requireHostAllowed = false,
    }: {
        endpoint: string;
        titleId: string;
        titleKey: string;
        scopeKeys: readonly string[];
        enabledKey: string;
        deniedKey?: string;
        requireHostAllowed?: boolean;
    } = $props();

    const api = workspacePageApi(unscopedApi);
    let confirmation: ConfirmationDialog;
    let snapshot = $state<AssistantDefaultToggle>();
    let draft = $state(false), loading = $state(false), saving = $state(false), uncertain = $state(false);
    let error = $state('');
    let disposed = false;
    const controller = new AbortController();
    const beforeUnload = workspaceBeforeUnload(() => saving || uncertain);

    async function reload() {
        if (loading || saving) return;
        loading = true;
        if (uncertain && !await confirmation.ask({
            title: t($locale, 'agentAccess.reloadTitle'),
            description: t($locale, 'agentAccess.reloadBody'),
            confirmLabel: t($locale, 'agentAccess.reloadConfirm'),
            destructive: true,
        })) {
            loading = false;
            return;
        }
        if (disposed) return;
        error = '';
        try {
            const next = parseAssistantDefaultToggle(
                await api(endpoint, { signal: controller.signal }),
                { requireHostAllowed },
            );
            if (!disposed) { snapshot = next; draft = next.enabled; uncertain = false; }
        } catch {
            if (!disposed) error = 'agentAccess.loadFailed';
        } finally {
            if (!disposed) loading = false;
        }
    }

    async function change(event: Event) {
        if (!snapshot || loading || saving || uncertain) return;
        const enabled = (event.currentTarget as HTMLInputElement).checked;
        if (requireHostAllowed && enabled && !snapshot.hostAllowed) return;
        draft = enabled; saving = true; error = '';
        try {
            const next = confirmAssistantDefaultToggle(
                await api(endpoint, { method: 'PUT', body: JSON.stringify({ enabled }) }),
                enabled,
                { requireHostAllowed },
            );
            if (!disposed) { snapshot = next; draft = next.enabled; }
        } catch {
            if (!disposed) { uncertain = true; error = 'agentAccess.saveFailed'; }
        } finally {
            if (!disposed) saving = false;
        }
    }

    onMount(() => { void reload(); return () => { disposed = true; controller.abort(); }; });
</script>
<svelte:window onbeforeunload={beforeUnload} />
<ConfirmationDialog bind:this={confirmation} />
<section class="card" aria-labelledby={titleId} aria-busy={loading || saving}>
    <header><h2 id={titleId}>{t($locale, titleKey)}</h2><button type="button" disabled={loading || saving} onclick={reload}>{t($locale, 'agentAccess.reload')}</button></header>
    {#each scopeKeys as key}<p class="muted">{t($locale, key)}</p>{/each}
    {#if loading}<p role="status">{t($locale, 'chatPage.loading')}</p>{/if}
    {#if error}<p role="alert" class="error">{t($locale, error)}</p>{/if}
    {#if snapshot}
        <label><input type="checkbox" role="switch" checked={draft} onchange={change} disabled={loading || saving || uncertain || (requireHostAllowed && !snapshot.hostAllowed && !draft)} />{t($locale, enabledKey)}</label>
        {#if requireHostAllowed && deniedKey && !snapshot.hostAllowed}<p role="status">{t($locale, deniedKey)}</p>{/if}
        {#if saving}<p role="status">{t($locale, 'agentAccess.saving')}</p>{/if}
    {/if}
</section>
<style>
    section{display:grid;gap:14px}header{display:flex;align-items:center;justify-content:space-between;gap:12px;flex-wrap:wrap}h2,p{margin:0}label{display:flex;align-items:center;gap:8px}input{width:auto;flex-shrink:0}
</style>
