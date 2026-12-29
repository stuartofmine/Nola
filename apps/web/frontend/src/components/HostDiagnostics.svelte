<script lang="ts">
    import { workspacePageApi } from '../lib/workspacePageLocation';
    const api = workspacePageApi(unscopedApi);
    import { onMount } from 'svelte';
    import { api as unscopedApi } from '../lib/api';
    import { copyTextToClipboard } from '../lib/clipboard';
    import { locale, t } from '../lib/i18n';
    import { hostDiagnostics, hostDiagnosticReport, type HostDiagnostics } from '../lib/hostDiagnostics';
    import { resultTime } from '../lib/results';
    let snapshot = $state<HostDiagnostics>();
    let loading = $state(false), failed = $state(false), logsError = $state(false);
    let copyNotice = $state('');
    let checkedAt = $state('');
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
        try {
            const next = hostDiagnostics(await api('/api/health', { signal: request.signal }));
            if (!disposed) {
                snapshot = next;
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
<section class="card" aria-busy={loading}>
    <header>
        {#if failed}
            <p role="alert" class="error">{t($locale, snapshot ? 'diagnostics.stale' : 'diagnostics.failed')}</p>
        {:else}
            <p role="status" class="diag-heading">
                {#if loading || !snapshot}{t($locale, 'diagnostics.checking')}
                {:else}<span class="dot" aria-hidden="true"></span>{t($locale, 'diagnostics.reachable')}{/if}
            </p>
        {/if}
        <button type="button" disabled={loading} onclick={refresh}>{t($locale, 'models.reload')}</button>
    </header>
    <p>{t($locale, 'diagnostics.scope')}</p>
    {#if snapshot}
        <dl>
            <dt>{t($locale, 'diagnostics.service')}</dt><dd>{snapshot.service}</dd>
            <dt>{t($locale, 'diagnostics.mode')}</dt><dd>{snapshot.mode}</dd>
            <dt>{t($locale, 'settings.host')}</dt><dd>{snapshot.hostId}</dd>
            <dt>{t($locale, 'diagnostics.protocol')}</dt><dd>{snapshot.permissionProtocolVersion}</dd>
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
    header, .actions { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
    header p { flex: 1 1 8rem; }
    .diag-heading { display: flex; align-items: center; gap: 8px; font-weight: 600; }
    .dot { width: .55em; height: .55em; border-radius: 50%; background: var(--success); flex-shrink: 0; }
    p, dl { margin: 0; text-wrap: pretty; }
    .muted { font-size: var(--text-panel); font-variant-numeric: tabular-nums; }
    dl { display: grid; grid-template-columns: minmax(0, 2fr) minmax(0, 3fr); }
    dt, dd { padding-block: 10px; border-block-end: 1px solid var(--row-divider); overflow-wrap: anywhere; }
    dt { color: var(--muted); padding-inline-end: 12px; }
    dd { margin: 0; font-variant-numeric: tabular-nums; user-select: text; }
    @media (max-width: 520px) { dl { grid-template-columns: minmax(0, 1fr); } dt { padding-block-end: 0; border-block-end: 0; font-size: var(--text-detail); } dd { padding-block-start: 2px; } }
</style>
