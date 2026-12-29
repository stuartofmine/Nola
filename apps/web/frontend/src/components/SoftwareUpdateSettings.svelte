<script module lang="ts">
    interface Snapshot {
        status: string; current_version: string; current_build: number; channel: string; target: string;
        release: { release_id: string; version: string; build: number; notes: string;
            artifact: {kind: 'installer'|'archive'|'store';url: string;filename?: string;size?: number;sha256?: string} } | null;
    }

    let cachedSnapshot: Snapshot | undefined;
</script>

<script lang="ts">
    import { onMount, onDestroy } from 'svelte';
    import { api as baseApi, errorMessage } from '../lib/api';
    import { workspacePageApi } from '../lib/workspacePageLocation';
    import { onCoreChange } from '../lib/changes';
    const api = workspacePageApi(baseApi);
    import { locale, t } from '../lib/i18n';
    import Markdown from './Markdown.svelte';
    let snapshot = $state<Snapshot | undefined>(cachedSnapshot);
    let busy = $state(false), manualCheck = $state(false), failure = $state(''), downloaded = $state(false);
    let generation = 0, disposed = false;
    let controller: AbortController | undefined;
    onDestroy(() => { disposed = true; generation++; controller?.abort(); });
    async function check(network: boolean) {
        if (busy || disposed) return;
        const owner = ++generation;
        controller?.abort();
        busy = true; manualCheck = network; failure = ''; downloaded = false; controller = new AbortController();
        try {
            const value = await api<Snapshot>(network ? '/api/software-update/check' : '/api/software-update',
                network ? {method:'POST',body:'{}',signal:controller.signal} : {signal:controller.signal});
            if (owner === generation && !disposed) {
                snapshot = value;
                cachedSnapshot = value;
            }
        } catch (error) { if (owner === generation && !disposed) { failure = errorMessage(error); } }
        finally { if (owner === generation && !disposed) { busy = false; manualCheck = false; } }
    }
    function storeURL(value: string): string | undefined {
        try { const url = new URL(value); return url.protocol === 'https:' && ['apps.apple.com','testflight.apple.com','play.google.com'].includes(url.hostname) ? url.href : undefined; }
        catch { return undefined; }
    }
    function formatSizeMB(bytes?: number): string {
        if (!bytes || !Number.isFinite(bytes) || bytes <= 0) return '';
        return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
    }
    onMount(() => { void check(false); });
    onCoreChange(['updates'], () => check(false), () => busy);
</script>
<section class="card" aria-busy={busy}>
    <h2>{t($locale,'softwareUpdate.title')}</h2>
    <p class="muted">{t($locale,'softwareUpdate.hostHint')}</p>
    {#if snapshot}
        <p>Nola {snapshot.current_version} ({snapshot.current_build}) · {snapshot.channel}</p>
        <p role="status">{t($locale,`softwareUpdate.status.${snapshot.status === 'downgrade_rejected' ? 'ahead' : snapshot.status}`)}</p>
        {#if snapshot.release}
            {@const sizeLabel = formatSizeMB(snapshot.release.artifact.size)}
            <div class="release-heading"><strong>{snapshot.release.version} ({snapshot.release.build})</strong>{#if sizeLabel}<span class="muted">{sizeLabel}</span>{/if}</div>
            {#if snapshot.release.notes}<div class="notes"><Markdown source={snapshot.release.notes} /></div>{/if}
            {#if snapshot.release.artifact.kind === 'store'}
                {#if storeURL(snapshot.release.artifact.url)}<a class="button" href={storeURL(snapshot.release.artifact.url)} target="_blank" rel="noopener noreferrer">{t($locale,'softwareUpdate.store')}</a>{/if}
            {:else}<a class="button" href={`/api/software-update/package?release_id=${encodeURIComponent(snapshot.release.release_id)}`} download={snapshot.release.artifact.filename || ''} rel="noopener noreferrer" onclick={() => { downloaded = true; }}>{t($locale, downloaded ? 'softwareUpdate.downloadAgain' : 'softwareUpdate.download')}</a>{/if}
        {/if}
    {/if}
    {#if busy && (!snapshot || manualCheck)}<p role="status">{t($locale,'softwareUpdate.working')}</p>{/if}
    {#if failure}<p role="alert" class="error">{t($locale,'softwareUpdate.failed')}</p><p class="detail">{failure}</p>{/if}
    {#if downloaded}<p role="status">{t($locale,'softwareUpdate.downloadRequested')}</p>{/if}
    <div class="actions"><button type="button" disabled={busy} onclick={() => check(true)}>{t($locale,'softwareUpdate.check')}</button></div>
    <p class="muted">{t($locale,'softwareUpdate.dataHint')}</p>
</section>
<style>.release-heading{display:flex;align-items:baseline;gap:10px;flex-wrap:wrap}.notes{overflow-wrap:anywhere}.detail{overflow-wrap:anywhere}</style>
