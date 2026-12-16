<script lang="ts">
    import { workspacePageApi } from '../lib/workspacePageLocation';
    const api = workspacePageApi(unscopedApi);
    import { workspaceDialog } from '../lib/workspacePageLocation';
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    const ownDialog = workspaceDialog();
    import { workspacePageLocation } from '../lib/workspacePageLocation';
    const pageLocation = workspacePageLocation();
    $effect(() => { if (pageLocation.active()) untrack(() => { void load(); }); });
    import { onMount, tick, untrack } from 'svelte';
    import { locale, t } from '../lib/i18n';
    import { api as unscopedApi } from '../lib/api';
    import { activityErrorKey } from '../lib/activityErrors';
    import { activeResult, successfulResult, attentionResult, filterResults, resultLink, resultTime, resultStatus, resultFormat, sourceResults, executionConversationLink } from '../lib/results';
    import type { ResultSummary, ResultDetail } from '../lib/results';
    import { stripMarkdownPreview } from '../lib/markdown';
    import Markdown from '../components/Markdown.svelte';
    let results = $state<ResultSummary[]>([]);
    let loaded = $state(false);
    let loading = $state(false);
    let error = $state('');
    let query = $state('');
    let filter = $state('all');
    let selected = $state('');
    let detail = $state<ResultDetail>();
    const permissionError = $derived(detail?.failureCode === 'approval_required' ? t($locale, 'automation.permissionRequired') : '');
    const summary = $derived(permissionError || detail?.llmSummaryText?.trim() || '');
    const preview = $derived(permissionError || detail?.previewText?.trim() || '');
    function resultPreview(result: ResultSummary): string {
        if (result.failureCode === 'approval_required') return t($locale, 'automation.permissionRequired');
        return result.sourceFormat === 'script' ? result.previewText : stripMarkdownPreview(result.previewText);
    }
    const separatePreview = $derived(!!preview && !!summary && !summary.startsWith(preview));
    const conclusion = $derived(separatePreview ? preview : summary || preview);
    const failure = $derived(permissionError || detail?.failureReason?.trim() || '');
    let detailError = $state('');
    let detailLoading = $state(false);
    let dialog: HTMLDialogElement;
    let controller: AbortController | undefined;
    let detailController: AbortController | undefined;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let inFlightLoad: Promise<void> | null = null;
    let disposed = false;
    const sourceId = $derived(pageLocation.read().searchParams.get('sourceId'));
    const scopedResults = $derived(sourceResults(results, sourceId));
    const active = $derived(scopedResults.filter(activeResult));
    const history = $derived(filterResults(scopedResults.filter(result => !activeResult(result)), query, filter, $locale));
    const successCount = $derived(scopedResults.filter(successfulResult).length);
    const attentionCount = $derived(scopedResults.filter(attentionResult).length);
    function load(): Promise<void> {
        if (inFlightLoad) return inFlightLoad;
        if (loading || disposed || document.hidden || !pageLocation.active()) return Promise.resolve();
        clearTimeout(timer); loading = true; controller = new AbortController();
        let run: Promise<void> | null = null;
        run = (async () => {
            try {
                const response = await api<{ results: ResultSummary[] }>('/api/results', { signal: controller!.signal });
                if (disposed) return;
                results = response.results; loaded = true; error = '';
            } catch (cause) { if (!disposed) error = activityErrorKey(cause); }
            finally {
                if (inFlightLoad === run) inFlightLoad = null;
                loading = false;
                if (!disposed && pageLocation.active() && !document.hidden && results.some(activeResult)) timer = setTimeout(load, 2500);
            }
        })();
        inFlightLoad = run;
        return run;
    }
    function visibility() { clearTimeout(timer); if (!document.hidden) void load(); }
    onMount(() => {
        const initialResult = pageLocation.read().searchParams.get('resultId');
        void load().then(() => { if (initialResult && !disposed && pageLocation.active()
            && results.some(result => result.resultId === initialResult && (sourceId === null || result.sourceId === sourceId))) void showDetail(initialResult); });
        document.addEventListener('visibilitychange', visibility);
        return () => { disposed = true; clearTimeout(timer); controller?.abort(); detailController?.abort(); document.removeEventListener('visibilitychange', visibility); };
    });
    let detailOpener: HTMLElement | undefined;
    async function showDetail(id: string) {
        detailController?.abort(); const request = new AbortController(); detailController = request;
        if (!dialog.open) detailOpener = document.activeElement instanceof HTMLElement ? document.activeElement : undefined;
        selected = id; detail = undefined; detailError = ''; detailLoading = true;
        if (!dialog.open) dialog.showModal();
        try {
            const response = await api<ResultDetail>(`/api/results/${encodeURIComponent(id)}`, { signal: request.signal });
            if (!request.signal.aborted && !disposed) detail = response;
        } catch (cause) { if (!request.signal.aborted && !disposed) detailError = activityErrorKey(cause); }
        finally { if (detailController === request) detailLoading = false; }
    }
    function close(event?: Event) {
        event?.preventDefault(); detailController?.abort(); dialog.close(); selected = ''; detail = undefined; detailLoading = false;
        const opener = detailOpener;
        detailOpener = undefined;
        void tick().then(() => { if (!disposed && pageLocation.active() && opener?.isConnected) opener.focus(); });
    }
</script>

<svelte:window onfocus={() => void load()} />
<svelte:head>{#if pageLocation.active()}<title>{t($locale, 'activity.results')} — Nola</title>{/if}</svelte:head>
<header class="page-header"><div><h1>{t($locale, 'activity.results')}</h1><p class="muted">{t($locale, 'activity.results_hint')}</p></div><button type="button" onclick={load} disabled={loading}>{loading ? t($locale, 'activity.refreshing') : t($locale, 'activity.refresh')}</button></header>
<div class="content">
    <div class="activity-link">{#if results.length >= 100}<span>{t($locale, 'activity.legacyResultScope')}</span>{/if}<a href="/activity">{t($locale, 'chatInspector.list.activity')}</a></div>
    {#if sourceId !== null}<div class="card row between"><p>{t($locale, 'activity.sourceScope', { source: scopedResults[0]?.sourceName || sourceId })}</p><a class="button" href="/results">{t($locale, 'activity.allSources')}</a></div>{/if}
    {#if error}<div class="notice error" role="alert">{t($locale, error)} <button type="button" onclick={load} disabled={loading}>{t($locale, 'activity.retry')}</button></div>{/if}
    {#if !loaded && loading}<p role="status">{t($locale, 'activity.loading_results')}</p>{/if}
    {#if loaded}
        <p class="muted">{t($locale, 'activity.result_counts', { total: scopedResults.length, success: successCount, attention: attentionCount })}</p>
        {#if active.length}<section class="result-section"><h2>{t($locale, 'activity.active')} · {active.length}</h2>{#each active as result (result.resultId)}
            <button type="button" class="card result" onclick={() => showDetail(result.resultId)}><span class="row between"><strong>{result.sourceName || result.sourceId}</strong><span>{resultStatus(result.status, $locale)}</span></span><span class="muted">{resultPreview(result) || t($locale, 'activity.waiting')}</span></button>
        {/each}</section>{/if}
        <section class="result-section" aria-busy={loading}>
            <h2>{t($locale, 'activity.history')}</h2>
            <div class="fields"><label>{t($locale, 'activity.search')}<input type="search" bind:value={query} placeholder={t($locale, 'activity.search_hint')} /></label><label>{t($locale, 'activity.status')}<select bind:value={filter}><option value="all">{t($locale, 'activity.all')}</option><option value="success">{t($locale, 'activity.status.success')}</option><option value="attention">{t($locale, 'activity.attention')}</option></select></label></div>
            {#each history as result (result.resultId)}
                <button type="button" class="card result" onclick={() => showDetail(result.resultId)}>
                    <span class="row between"><strong>{result.sourceName || result.sourceId}</strong><span class:error={attentionResult(result)}>{resultStatus(result.status, $locale)}</span></span>
                    {#if result.previewText}<span class="preview muted">{resultPreview(result)}</span>{/if}
                    <small>{resultFormat(result.sourceFormat, $locale)} · {t($locale, 'activity.scheduled', { time: resultTime(result.scheduledAt, $locale) })} · {t($locale, 'activity.recorded', { time: resultTime(result.createdAt, $locale) })}{result.expired ? ` · ${t($locale, 'activity.expired')}` : ''}</small>
                </button>
            {:else}<div class="card results-empty"><h2>{scopedResults.length ? t($locale, 'activity.no_matches') : t($locale, 'activity.no_results')}</h2><p class="muted">{active.length ? t($locale, 'activity.after_complete') : t($locale, 'activity.manage_hint')}</p>
                {#if query || filter !== 'all'}<button type="button" onclick={() => { query = ''; filter = 'all'; }}>{t($locale, 'activity.clear_filters')}</button>{:else}<a class="button" href="/scheduled-actions">{t($locale, 'activity.manage')}</a>{/if}
            </div>{/each}
        </section>
    {/if}
</div>
{#snippet resultContent(text: string)}
    {#if detail?.sourceFormat === 'script'}<pre>{text}</pre>{:else}<Markdown source={text} />{/if}
{/snippet}

<dialog use:ownDialog use:dialogBackdropDismiss={() => close()} bind:this={dialog} oncancel={close} aria-labelledby="result-detail-title">
    <div class="result-section" aria-busy={detailLoading}>
        <header class="detail-heading"><h2 id="result-detail-title">{detail?.sourceName || t($locale, 'activity.detail')}</h2><button type="button" onclick={() => close()} aria-label={t($locale, 'activity.close_detail')}>{t($locale, 'activity.close')}</button></header>
        {#if detailLoading}<p role="status">{t($locale, 'activity.loading_detail')}</p>{/if}
        {#if detailError}<p class="error" role="alert">{t($locale, detailError)} <button type="button" onclick={() => showDetail(selected)}>{t($locale, 'activity.retry')}</button></p>{/if}
        {#if detail}
            {#if failure}<section><h2 class="error">{t($locale, 'activity.failure')}</h2>{@render resultContent(failure)}</section>{/if}
            {#if conclusion && conclusion !== failure}
                <section><h2>{t($locale, 'activity.conclusion')}</h2>{@render resultContent(conclusion)}</section>
            {/if}
            {#if separatePreview && summary !== failure}<section><h2>{t($locale, 'activity.summary')}</h2>{@render resultContent(summary)}</section>{/if}
            <dl>
                <dt>{t($locale, 'activity.status')}</dt><dd>{resultStatus(detail.status, $locale)}{detail.expired ? ` · ${t($locale, 'activity.expired')}` : ''}</dd>
                {#if detail.sourceFormat}<dt>{t($locale, 'activity.task_type')}</dt><dd>{resultFormat(detail.sourceFormat, $locale)}</dd>{/if}
                {#if detail.sourceUrl}<dt>{t($locale, 'activity.location')}</dt><dd>{#if resultLink(detail.sourceUrl)}<a href={resultLink(detail.sourceUrl)} target="_blank" rel="noopener noreferrer">{detail.sourceUrl}</a>{:else}{detail.sourceUrl}{/if}</dd>{/if}
                {#if detail.scheduledAt}<dt>{t($locale, 'activity.scheduled_time')}</dt><dd>{resultTime(detail.scheduledAt, $locale)}</dd>{/if}
                {#if detail.fetchedAt}<dt>{t($locale, 'activity.completed_time')}</dt><dd>{resultTime(detail.fetchedAt, $locale)}</dd>{/if}
                {#if detail.ackCount > 0}<dt>{t($locale, 'activity.ack_count')}</dt><dd>{detail.ackCount}</dd>{/if}
            </dl>
            {#if executionConversationLink(detail.conversationId, detail.runId)}<a class="button open-conversation" href={executionConversationLink(detail.conversationId, detail.runId)}>{t($locale, 'modelTest.openConversation')}</a>{/if}
            <details class="muted" ontoggle={(event) => {
                const disclosure = event.currentTarget;
                if (disclosure.open) disclosure.scrollIntoView({ block: 'nearest' });
            }}><summary>{t($locale, 'activity.result_id')}</summary><code>{detail.resultId}</code></details>
            {#if detail.htmlSnapshot}
                <section class="card"><h2>{String(detail.htmlSnapshot.title || t($locale, 'activity.snapshot'))}</h2><p class="prose">{String(detail.htmlSnapshot.summary || '')}</p><small>HTTP {String(detail.htmlSnapshot.statusCode ?? '—')} · {String(detail.htmlSnapshot.contentType || '')}</small>
                    {#if resultLink(detail.htmlSnapshot.url)}<a href={resultLink(detail.htmlSnapshot.url)} target="_blank" rel="noopener noreferrer">{t($locale, 'activity.view_source')}</a>{/if}
                </section>
            {/if}
            {#each detail.events || [] as event}
                {#if event.kind === 'script_run'}<section><h2>{t($locale, 'activity.logs')}</h2><dl><dt>{t($locale, 'activity.cwd')}</dt><dd>{String(event.cwd || '—')}</dd><dt>{t($locale, 'activity.exit_code')}</dt><dd>{String(event.exitCode ?? '—')}</dd></dl>
                    {#if event.stdout}<details><summary>{t($locale, 'activity.stdout')}</summary><pre>{String(event.stdout)}</pre></details>{/if}
                    {#if event.stderr}<details><summary>{t($locale, 'activity.stderr')}</summary><pre class="error">{String(event.stderr)}</pre></details>{/if}
                </section>
                {:else}<article><strong>{String(event.title || t($locale, 'activity.event'))}</strong>{#if event.due}<p>{String(event.due)}</p>{/if}{#if resultLink(event.url)}<p><a href={resultLink(event.url)} target="_blank" rel="noopener noreferrer">{t($locale, 'activity.view_source')}</a></p>{/if}</article>{/if}
            {/each}
        {/if}
    </div>
</dialog>
<style>
    .results-empty { justify-items: center; text-align: center; padding-block: clamp(28px, 7vh, 64px); gap: 10px; }
    .results-empty p { font-size: 13px; margin: 0; }
    .results-empty :is(a, button) { margin-top: 4px; }
    .activity-link { display: flex; flex-wrap: wrap; align-items: baseline; justify-content: flex-end; gap: 12px; color: var(--muted); }
    .detail-heading { position: sticky; top: 0; z-index: 1; display: flex; justify-content: space-between; align-items: flex-start; gap: 12px; background: var(--dialog-bg, var(--surface)); padding-block: 16px 8px; }
    .detail-heading h2 { margin: 0; align-self: center; overflow-wrap: anywhere; }
    .detail-heading button { flex-shrink: 0; min-height: 44px; }
    .open-conversation { justify-self: start; }
    dialog { padding-block-start: 0; }
    dialog .result-section { min-width: 0; overflow-wrap: anywhere; }
    dialog summary { padding-block: 10px; }
    .result-section { display: grid; gap: 16px; } .result { width: 100%; text-align: start; overflow-wrap: anywhere; }
    .preview { display: -webkit-box; -webkit-line-clamp: 3; line-clamp: 3; -webkit-box-orient: vertical; overflow: hidden; }
    .prose, pre { white-space: pre-wrap; overflow-wrap: anywhere; } pre { max-height: 400px; overflow: auto; padding: 14px; background: var(--panel); border: 1px solid var(--glass-rim); border-radius: 14px; }
    dl { display: grid; grid-template-columns: auto minmax(0, 1fr); gap: 8px 16px; margin: 0; } dt { color: var(--muted); } dd { margin: 0; overflow-wrap: anywhere; }
    dialog { max-width: 760px; } dialog a:not(.button) { color: var(--accent); text-decoration: underline; text-underline-offset: 3px; } summary { cursor: pointer; }
</style>
