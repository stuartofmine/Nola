<script lang="ts">
    import { workspacePageApi } from '../lib/workspacePageLocation';
    const api = workspacePageApi(unscopedApi);
    import { onMount } from 'svelte';
    import { api as unscopedApi } from '../lib/api';
    import { copyTextToClipboard } from '../lib/clipboard';
    import { locale, t } from '../lib/i18n';
    import { hostDiagnostics, hostDiagnosticReport, type HostDiagnostics } from '../lib/hostDiagnostics';
    import { resultTime } from '../lib/results';
    import RefreshButton from './RefreshButton.svelte';
    let snapshot = $state<HostDiagnostics>();
    let loading = $state(false), failed = $state(false), logsError = $state(false);
    let copyNotice = $state('');
    let checkedAt = $state('');
    let latency = $state(0);
    let canOpenLogs = $state(false);
    let controller: AbortController | undefined;
    let disposed = false;
    type DesktopLogsBridge = { openLogsFolder?: () => Promise<unknown> };
    async function openLogs() {
        const bridge = (window as Window & { NolaDesktop?: DesktopLogsBridge }).NolaDesktop;
        if (!bridge?.openLogsFolder) return;
        logsError = false;
        try {
            await bridge.openLogsFolder();
        } catch {
            if (!disposed) logsError = true;
        }
    }
    async function refresh() {
        if (loading) return;
        loading = true; failed = false; copyNotice = ''; logsError = false;
        const request = new AbortController(); controller = request;
        const started = performance.now();
        try {
            const next = hostDiagnostics(await api('/api/health', { signal: request.signal }));
            if (!disposed) {
                snapshot = next;
                latency = Math.max(1, Math.round(performance.now() - started));
                checkedAt = new Date().toISOString();
            }
        } catch { if (!disposed) failed = true; }
        finally { if (!disposed) loading = false; }
    }
    async function copy() {
        if (!snapshot || failed || loading) return;
        const captured = snapshot;
        const ok = await copyTextToClipboard(hostDiagnosticReport(captured));
        if (!disposed && snapshot === captured && !failed && !loading) {
            copyNotice = ok ? 'shell.login.copied' : 'diagnostics.copyFailed';
        }
    }
    onMount(() => {
        canOpenLogs = typeof (window as Window & { NolaDesktop?: DesktopLogsBridge }).NolaDesktop?.openLogsFolder === 'function';
        void refresh();
        return () => { disposed = true; controller?.abort(); };
    });
</script>
<section class="card preferences-card" aria-busy={loading}>
    <div class="card-head">
        {#if failed}
            <p role="alert" class="error">{t($locale, snapshot ? 'diagnostics.stale' : 'diagnostics.failed')}</p>
        {:else}
            <p role="status" class="diag-heading">
                {#if loading || !snapshot}{t($locale, 'diagnostics.checking')}
                {:else}<span class="dot" aria-hidden="true"></span>{t($locale, 'diagnostics.reachable')}{/if}
            </p>
        {/if}
        <RefreshButton {loading} {refresh} />
    </div>
    <p>{t($locale, 'diagnostics.scope')}</p>
    {#if snapshot}
        <dl class="fact-list">
            {#if snapshot.version}<dt>{t($locale, 'diagnostics.version')}</dt><dd>{snapshot.version}</dd>{/if}
            <dt>{t($locale, 'diagnostics.latency')}</dt><dd>{latency.toLocaleString($locale)} ms</dd>
            <dt>{t($locale, 'settings.host')}</dt><dd><code>{snapshot.hostId}</code></dd>
        </dl>
        <p class="muted">{t($locale, 'activity.updated', { time: resultTime(checkedAt, $locale) })}</p>
        <div class="actions">
            <button type="button" disabled={loading || failed} onclick={copy}>{t($locale, 'diagnostics.copy')}</button>
            {#if canOpenLogs}<button type="button" onclick={openLogs}>{t($locale, 'diagnostics.openLogs')}</button>{/if}
        </div>
    {:else if canOpenLogs}
        <div class="actions"><button type="button" onclick={openLogs}>{t($locale, 'diagnostics.openLogs')}</button></div>
    {/if}
    {#if copyNotice}<p role="status">{t($locale, copyNotice)}</p>{/if}
    {#if logsError}<p role="alert" class="error">{t($locale, 'diagnostics.openLogsFailed')}</p>{/if}
</section>
<style>
    .diag-heading { display: flex; align-items: center; gap: 8px; font-weight: 600; }
    .dot { width: .55em; height: .55em; border-radius: 50%; background: var(--success); flex-shrink: 0; }
    .fact-list + .muted { margin-block: 0 10px; font-variant-numeric: tabular-nums; }
</style>
