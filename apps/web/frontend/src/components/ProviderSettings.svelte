<script module lang="ts">
    import type { ProviderSummary } from '../lib/providerSummary';
    let cachedSummary: ProviderSummary | undefined;
</script>

<script lang="ts">
    import { workspacePageApi } from '../lib/workspacePageLocation';
    const api = workspacePageApi(unscopedApi);
    import { onMount } from 'svelte';
    import { api as unscopedApi } from '../lib/api';
    import { onCoreChange } from '../lib/changes';
    import { locale, t } from '../lib/i18n';
    import { providerSummary } from '../lib/providerSummary';
    import RefreshButton from './RefreshButton.svelte';
    let summary = $state<ProviderSummary | undefined>(cachedSummary);
    let loading = $state(false), failed = $state(false);
    let disposed = false;
    const controller = new AbortController();
    async function refresh() {
        if (loading) return;
        loading = true; failed = false;
        try {
            const next = providerSummary(await api('/api/model-profiles', { signal: controller.signal }));
            if (!disposed) {
                cachedSummary = next;
                summary = next;
            }
        } catch { if (!disposed) failed = true; }
        finally { if (!disposed) loading = false; }
    }
    onCoreChange(['models'], refresh, () => loading);
    onMount(() => { void refresh(); return () => { disposed = true; controller.abort(); }; });
</script>
<section class="card preferences-card" aria-busy={loading}>
    <div class="card-head"><p class="muted">{t($locale, 'settings.providers.detail')}</p><RefreshButton {loading} {refresh} /></div>
    {#if loading && !summary}<p role="status">{t($locale, 'settings.providers.loading')}</p>{/if}
    {#if failed}<p role="alert" class="error">{t($locale, 'settings.providers.failed')}</p>{/if}
    {#if summary}
        <dl class="fact-list">
            <dt>{t($locale, 'settings.providers.endpoints')}</dt><dd>{summary.endpoints}</dd>
            <dt>{t($locale, 'settings.providers.models')}</dt><dd>{summary.models}</dd>
            <dt>{t($locale, 'settings.providers.selected')}</dt><dd>{#if summary.selected}<a href={`/models?tab=api&configure=${encodeURIComponent(summary.selected.id)}`}>{summary.selected.name}</a>{:else}{t($locale, 'settings.providers.none')}{/if}</dd>
        </dl>
    {/if}
    <div class="actions"><a class="button" href="/models?tab=api">{t($locale, 'settings.providers.manage')}</a></div>
</section>
