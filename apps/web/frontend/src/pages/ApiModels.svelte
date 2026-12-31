<script lang="ts">
    import { onCoreChange } from '../lib/changes';
    import type { RemoteProfile } from '../lib/modelProfiles';
    import InlineError from '../components/InlineError.svelte';
    import { workspacePageApi } from '../lib/workspacePageLocation';
    const api = workspacePageApi(unscopedApi);
    import { onMount } from 'svelte';
    import { api as unscopedApi } from '../lib/api';
    import RemoteProfiles from './RemoteProfiles.svelte';
    import ModelConnections from '../components/ModelConnections.svelte';
    import SourceAccounts from '../components/SourceAccounts.svelte';
    import { loadModelCatalog } from '../lib/modelCatalog';
    import { locale, t } from '../lib/i18n';

    let { openProfileId = '', requestedEndpointName = $bindable('') }: { openProfileId?: string; requestedEndpointName?: string } = $props();
    let catalog = $state<RemoteProfiles>();
    let profiles = $state<RemoteProfile[]>([]);
    let error = $state(false);
    let loading = $state(false);
    let loaded = $state(false);
    let loadController: AbortController | undefined;

    export function hasEndpoints() {
        return loaded && profiles.length > 0;
    }

    export function defaultSelectionBlocked() {
        return !catalog || catalog.defaultSelectionBlocked();
    }

    export async function selectDefault(id: string) {
        const target = profiles.find(model => model.id === id);
        if (!target || !catalog) throw new Error(t($locale, 'remote.catalog_conflict'));
        await catalog.setModelAsDefault(target);
    }

    async function load() {
        loadController?.abort();
        const controller = new AbortController();
        loadController = controller;
        loading = true;
        try {
            const snapshot = await loadModelCatalog(<T,>(path: string) => api<T>(path, { signal: controller.signal }));
            if (controller.signal.aborted) return;
            profiles = snapshot.profiles;
            loaded = true;
            error = false;
        } catch {
            if (!controller.signal.aborted) error = true;
        } finally {
            if (loadController === controller) loading = false;
        }
    }

    onCoreChange(['models'], load);
    onMount(() => { void load(); return () => loadController?.abort(); });

    function applySelectionSnapshot(snapshot: RemoteProfile[]) {
        loadController?.abort();
        loading = false;
        profiles = snapshot;
        loaded = true;
        error = false;
    }
</script>

<section class="profile-settings" class:setup-group={!profiles.length} aria-label={t($locale, 'models.api')}>
    <SourceAccounts
        selectedModelId={profiles.find(p => p.selected)?.id ?? ''}
        onChanged={() => { void load(); window.dispatchEvent(new CustomEvent('nola:models-updated')); }}
    />
    {#if error}
        <InlineError formattedError={t($locale, 'connections.catalogLoadFailed')} canRetry reload onretry={load} busy={loading} />
    {/if}
    {#if loading && !loaded && !error}<p class="catalog-pending" role="status">{t($locale, 'remote.loading')}</p>{/if}
    {#if loaded}<RemoteProfiles bind:this={catalog} {profiles} {openProfileId} bind:requestedEndpointName reload={load} onSelectionSaved={applySelectionSnapshot} />{/if}
</section>
<ModelConnections />
<style>
    .profile-settings { container: catalog / inline-size; min-width: 0; margin-bottom: 24px; }
    .setup-group { background: var(--group-bg); border-radius: var(--panel-radius); }
    .profile-settings:not(.setup-group) :global(.account-entry) { margin-bottom: 20px; }
    .profile-settings :global(.account-entry) {
        border-radius: var(--panel-radius); background: var(--group-bg); min-width: 0;
    }
    .profile-settings :global(.provider-row) {
        display: flex; align-items: center; justify-content: space-between; gap: 12px;
        width: 100%; padding: 16px; border: 0; box-shadow: none;
        border-radius: var(--panel-radius); background: transparent; color: var(--content);
        min-height: 44px; outline-offset: -2px; white-space: normal;
        transition: background-color var(--motion-fast) ease;
    }
    .profile-settings :global(.provider-row:is(summary,button):hover:not(:disabled)) { background: var(--row-hover); }
    .profile-settings :global(.provider-row:is(summary,button):active:not(:disabled)) { background: var(--row-selected); }
    .setup-group :global(.catalog-pending) { margin: 0; padding: 12px 16px; }
</style>
