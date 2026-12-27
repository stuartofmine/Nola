<script module lang="ts">
    import type { RemoteProfile } from '../lib/modelProfiles';

    let cachedProfiles: RemoteProfile[] = [];
    let cachedLoaded = false;
</script>

<script lang="ts">
    import { workspacePageApi } from '../lib/workspacePageLocation';
    const api = workspacePageApi(unscopedApi);
    import { onMount } from 'svelte';
    import { api as unscopedApi } from '../lib/api';
    import RemoteProfiles from './RemoteProfiles.svelte';
    import ModelConnections from '../components/ModelConnections.svelte';
    import { loadModelCatalog } from '../lib/modelCatalog';
    import { locale, t } from '../lib/i18n';

    let { openProfileId = '', requestedEndpointName = $bindable('') }: { openProfileId?: string; requestedEndpointName?: string } = $props();
    let profiles = $state<RemoteProfile[]>(cachedProfiles);
    let error = $state(false);
    let loading = $state(false);
    let loaded = $state(cachedLoaded);
    let loadController: AbortController | undefined;

    export function hasEndpoints() {
        return loaded && profiles.length > 0;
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
            cachedProfiles = profiles;
            cachedLoaded = true;
            error = false;
        } catch {
            if (!controller.signal.aborted) error = true;
        } finally {
            if (loadController === controller) loading = false;
        }
    }

    onMount(() => { void load(); return () => loadController?.abort(); });

    function applySelectionSnapshot(snapshot: RemoteProfile[]) {
        loadController?.abort();
        loading = false;
        profiles = snapshot;
        loaded = true;
        cachedProfiles = profiles;
        cachedLoaded = true;
        error = false;
    }
</script>

{#if loaded || loading || error}
<section class="profile-settings" aria-label={t($locale, 'models.api')}>
    {#if error}<p class="notice error" role="alert">{t($locale, 'connections.catalogLoadFailed')} <button type="button" onclick={load} disabled={loading}>{t($locale, 'models.reload')}</button></p>{/if}
    {#if loading && !loaded && !error}<p role="status">{t($locale, 'remote.loading')}</p>{/if}
    {#if loaded}<RemoteProfiles {profiles} {openProfileId} bind:requestedEndpointName reload={load} onSelectionSaved={applySelectionSnapshot} />{/if}
</section>
{/if}
<ModelConnections onChanged={load} />
<style>
    .profile-settings { container: catalog / inline-size; min-width: 0; margin-bottom: 24px; }
</style>
