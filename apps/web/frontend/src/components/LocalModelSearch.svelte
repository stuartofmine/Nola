<script module lang="ts">
    import type { LocalHardware, ModelCandidate } from '../lib/modelAcquisition';
    type Suggestions = { hardware: LocalHardware; candidates: ModelCandidate[]; recommendationSource: string; reason?: string };
    const cached = new Map<string, { received: number; value: Suggestions }>();
    let cachedHardware: LocalHardware | undefined;
</script>

<script lang="ts">
    import { onDestroy, onMount, tick, untrack, type Snippet } from 'svelte';
    import { api as unscopedApi, errorMessage } from '../lib/api';
    import { workspacePageApi } from '../lib/workspacePageLocation';
    import { latestRequest } from '../lib/latestRequest';
    import { t, locale } from '../lib/i18n';
    import RefreshButton from './RefreshButton.svelte';
    import SearchField from './SearchField.svelte';
    import {
        downloadActive, engineName, sourceName, modelByteSize, modelMemorySize,
        targetContextTokens, contextLimitation, repositoryUrl, unslothQuantization,
        parseDirectModelInput, cleanModelName, formatUnifiedGb, modelFitLevel,
        type LocalEngine, type ModelDownload, type ModelPlan, type ModelSource
    } from '../lib/modelAcquisition';

    type InstalledModelRef = {
        id: string;
        name?: string;
        displayName?: string;
        repository?: string;
        runtime?: string;
        installed: boolean;
        running: boolean;
        selected: boolean;
    };

    let {
        engine = $bindable(),
        source = $bindable(),
        downloads = [],
        installedModels = [],
        onJob,
        onCancelDownload,
        onUseModel,
        nativeRuntime = '',
        engineControls,
    }: {
        engine: LocalEngine;
        source: ModelSource;
        downloads?: ModelDownload[];
        installedModels?: InstalledModelRef[];
        onJob: (next: ModelDownload, request?: { engine: LocalEngine; source: ModelSource; repository: string; plan: ModelPlan }) => void;
        onCancelDownload?: (downloadId: string) => Promise<void> | void;
        onUseModel?: (modelId: string) => Promise<void> | void;
        nativeRuntime?: string;
        engineControls?: Snippet;
    } = $props();

    const api = workspacePageApi(unscopedApi);
    const reads = latestRequest<Suggestions>();
    let hardware = $state<LocalHardware | undefined>(cachedHardware);
    let hardwareError = $state('');
    let noMatchReason = $state('');
    let recommendationSource = $state('');
    const hardwareRequest = latestRequest<{hardware:LocalHardware}>();
    async function loadHardware() {
        hardwareError = '';
        try {
            const result = await hardwareRequest.run(signal => api('/api/local-models/hardware', {signal}));
            if (result) { hardware = result.hardware; cachedHardware = result.hardware; }
        } catch (error) { if (alive) hardwareError = errorMessage(error); }
    }
    onMount(() => { void loadHardware(); });

    let query = $state('');
    let results = $state<ModelCandidate[]>();
    let looking = $state(false);
    let startingKeys = $state<Record<string, boolean>>({});
    let cancellingIds = $state<Record<string, boolean>>({});
    let searchError = $state('');
    let actionError = $state('');
    let alive = true;
    let searchVersion = 0;
    let pending: ReturnType<typeof setTimeout> | undefined;
    let previousSelection = '';
    const hardwareReady = $derived(hardware !== undefined);

    const hostSummaryText = $derived.by(() => {
        if (!hardware) return '';
        const parts: string[] = [];
        if (hardware.memoryBytes != null) {
            parts.push(t($locale, 'local.hostSummary', { memory: formatUnifiedGb(hardware.memoryBytes, $locale) }));
        }
        if (nativeRuntime) {
            parts.push(nativeRuntime);
        } else if (hardware.gpu) {
            parts.push(hardware.gpu);
        } else if (hardware.cpu) {
            parts.push(hardware.cpu);
        }
        return parts.join(' · ');
    });

    $effect(() => {
        const key = engine + '/' + source;
        if (hardwareReady) untrack(() => {
            if (previousSelection && previousSelection !== key) clearSearch();
            previousSelection = key;
            recommendWhenEmpty();
        });
    });
    onDestroy(() => { alive = false; clearTimeout(pending); reads.cancel(); hardwareRequest.cancel(); });

    function candidateKey(candidate: ModelCandidate): string {
        return candidate.id || `${candidate.repository}:${candidate.quantization ?? candidate.variant ?? ''}`;
    }

    function activeDownloadFor(candidate: ModelCandidate): ModelDownload | undefined {
        const repoLower = candidate.repository.toLowerCase();
        return downloads.find(
            dl =>
                downloadActive(dl) &&
                dl.repository?.toLowerCase() === repoLower &&
                (!dl.engine || dl.engine === engine),
        );
    }

    function installedModelFor(candidate: ModelCandidate): InstalledModelRef | undefined {
        const repoLower = candidate.repository.toLowerCase();
        return installedModels.find(
            m =>
                m.installed &&
                (m.repository?.toLowerCase() === repoLower ||
                    m.name?.toLowerCase() === repoLower ||
                    m.id.toLowerCase() === repoLower),
        );
    }

    function downloadPhaseLabel(status: ModelDownload['status']): string {
        switch (status) {
            case 'queued':
                return t($locale, 'local.queued');
            case 'verifying':
                return t($locale, 'local.verifying');
            case 'cancelling':
                return t($locale, 'local.cancelling');
            default:
                return t($locale, 'local.downloading');
        }
    }

    function downloadPercentFor(dl: ModelDownload): number {
        const total = dl.totalBytes ?? 0;
        if (total > 0) return Math.min(100, Math.round((dl.downloadedBytes / total) * 100));
        if (typeof dl.percent === 'number' && Number.isFinite(dl.percent) && dl.percent > 0) {
            return Math.min(100, Math.round(dl.percent));
        }
        return 0;
    }

    function clearSearch() {
        clearTimeout(pending);
        ++searchVersion;
        reads.cancel();
        results = undefined;
        looking = false;
        searchError = '';
    }

    function recommendWhenEmpty() {
        if (!query.trim() && hardwareReady && !looking) {
            clearTimeout(pending);
            pending = setTimeout(() => { void lookup(true); }, 150);
        }
    }

    function editQuery(raw: string) {
        const parsed = parseDirectModelInput(raw);
        if (parsed?.source && parsed.source !== source) {
            source = parsed.source;
            query = parsed.repository;
            clearSearch();
            void tick().then(() => { if (alive) void lookup(false); });
            return;
        }
        query = raw;
        clearSearch();
        recommendWhenEmpty();
    }

    function show(value: Suggestions) {
        results = value.candidates;
        hardware = value.hardware;
        cachedHardware = value.hardware;
        recommendationSource = value.recommendationSource;
        noMatchReason = value.reason || '';
    }

    function search(event: SubmitEvent) {
        event.preventDefault();
        const parsed = parseDirectModelInput(query);
        if (parsed) {
            if (parsed.source && parsed.source !== source) source = parsed.source;
            query = parsed.repository;
        }
        if (!looking) void lookup(false);
    }

    async function lookup(automatic: boolean) {
        clearTimeout(pending);
        const parsed = parseDirectModelInput(query);
        const normalizedQuery = parsed ? parsed.repository : query.trim();
        const selection = { engine, source, query: normalizedQuery };
        const key = engine + '/' + source;
        const previous = cached.get(key);
        if (automatic && previous && Date.now() - previous.received < 5 * 60_000) {
            show(previous.value);
            return;
        }
        const version = ++searchVersion;
        looking = true; searchError = ''; results = undefined;
        try {
            const endpoint = selection.query ? '/api/local-models/search' : '/api/local-models/recommend';
            const value = await reads.run(signal => api(endpoint, {
                method: 'POST', body: JSON.stringify(selection), signal,
            }));
            if (value) {
                if (!selection.query) cached.set(key, {received: Date.now(), value});
                show(value);
            }
        } catch (error) {
            if (alive) searchError = errorMessage(error);
        } finally {
            if (alive && searchVersion === version) looking = false;
        }
    }

    async function startDownload(candidate: ModelCandidate) {
        const key = candidateKey(candidate);
        if (startingKeys[key]) return;
        startingKeys = { ...startingKeys, [key]: true };
        actionError = '';
        const requestPayload = { engine, source, repository: candidate.repository, plan: candidate.plan };
        try {
            const result = await api<{ job: ModelDownload }>('/api/local-models/install-plan', {
                method: 'POST',
                body: JSON.stringify(requestPayload),
            });
            if (alive && result?.job) {
                onJob(result.job, requestPayload);
            }
        } catch (error) {
            if (alive) actionError = errorMessage(error);
        } finally {
            if (alive) {
                const next = { ...startingKeys };
                delete next[key];
                startingKeys = next;
            }
        }
    }

    async function cancelCandidateDownload(dl: ModelDownload) {
        const id = dl.id || dl.downloadId || '';
        if (!id || cancellingIds[id]) return;
        cancellingIds = { ...cancellingIds, [id]: true };
        actionError = '';
        try {
            if (onCancelDownload) {
                await onCancelDownload(id);
            } else {
                const result = await api<{ job: ModelDownload }>('/api/local-models/cancel', {
                    method: 'POST',
                    body: JSON.stringify({ id }),
                });
                if (alive && result?.job) onJob(result.job);
            }
        } catch (error) {
            if (alive) actionError = errorMessage(error);
        } finally {
            if (alive) {
                const next = { ...cancellingIds };
                delete next[id];
                cancellingIds = next;
            }
        }
    }

    function formatContextShort(tokens: number) {
        return tokens >= 1024 && tokens % 1024 === 0 ? `${tokens / 1024}K` : tokens.toLocaleString($locale);
    }
</script>

<section class="acquisition" aria-label={t($locale, 'local.find')}>
    <form class="search-bar" onsubmit={search}>
        <SearchField id="local-model-query" bind:value={() => query, editQuery} maxlength={256} label={t($locale, 'local.modelName')}
            title={t($locale, 'local.searchPlaceholder')} placeholder={t($locale, 'local.searchCompact')} />
        {#if query.trim()}
            <button class="primary search-btn" disabled={looking}>{t($locale, looking ? 'local.searching' : 'local.search')}</button>
        {:else}
            <RefreshButton loading={looking} label={t($locale, results ? 'local.refreshRecommendations' : 'local.recommend')} refresh={() => void lookup(false)} />
        {/if}
    </form>

    <div class="info-bar">
        <div class="host-summary">
            {#if hardware}
                <details class="technical hardware" aria-label={t($locale, 'local.hardware')}>
                    <summary>{hostSummaryText || t($locale, 'local.hardware')}</summary>
                    <dl>
                        {#if hardware.cpu || hardware.cores}<div><dt>CPU</dt><dd>{[hardware.cpu, hardware.cores ? t($locale, 'local.cores', {count: hardware.cores}) : ''].filter(Boolean).join(' · ')}</dd></div>{/if}
                        {#if hardware.gpu}<div><dt>GPU</dt><dd>{hardware.gpu}</dd></div>{/if}
                        {#if hardware.memoryBytes != null}<div><dt>{t($locale, hardware.unifiedMemory ? 'local.unifiedMemory' : 'local.memory')}</dt><dd>{modelMemorySize(hardware.memoryBytes, $locale)}</dd></div>{/if}
                        {#if !hardware.unifiedMemory && hardware.gpuMemoryBytes != null}<div><dt>{t($locale, 'local.graphicsMemory')}</dt><dd>{modelMemorySize(hardware.gpuMemoryBytes, $locale)}</dd></div>{/if}
                        {#if hardware.freeDiskBytes != null}<div><dt>{t($locale, 'local.diskFree')}</dt><dd>{modelByteSize(hardware.freeDiskBytes, $locale)}</dd></div>{/if}
                    </dl>
                    {#if !hardware.cpu && !hardware.cores && !hardware.gpu && hardware.memoryBytes == null && hardware.gpuMemoryBytes == null && hardware.freeDiskBytes == null}<small>{t($locale, 'local.unavailable')}</small>{/if}
                </details>
            {:else if hardwareError}
                <span class="error" role="alert">{hardwareError} <button type="button" class="inline-retry" onclick={loadHardware}>{t($locale, 'models.retry')}</button></span>
            {:else}
                <span class="muted" role="status">{t($locale, 'models.loading')}</span>
            {/if}
        </div>
        <div class="source-controls">
            <div class="source-toggle" role="group" aria-label={t($locale, 'local.source')}>
                <button type="button" aria-pressed={source === 'modelscope'} onclick={() => { source = 'modelscope'; }}>ModelScope</button>
                <button type="button" aria-pressed={source === 'huggingface'} onclick={() => { source = 'huggingface'; }}>Hugging Face</button>
            </div>
            <label class="engine-select">
                <span class="sr-only">{t($locale, 'local.engine')}</span>
                <select bind:value={engine} aria-label={t($locale, 'local.engine')}>
                    <option value="llama.cpp">llama.cpp</option>
                    <option value="vllm">vLLM</option>
                </select>
            </label>
        </div>
    </div>

    {@render engineControls?.()}

    {#if searchError}<p class="error" role="alert">{searchError}</p>{/if}
    {#if actionError}<p class="error" role="alert">{actionError}</p>{/if}

    {#if results}
        {#if results.length}
            <p class="context-target">{t($locale, 'local.contextTarget', {tokens: targetContextTokens.toLocaleString($locale)})}</p>
            <ul class="candidate-list">
                {#each results as candidate (candidateKey(candidate))}
                    {@const key = candidateKey(candidate)}
                    {@const limitation = contextLimitation(candidate)}
                    {@const edition = unslothQuantization(candidate)}
                    {@const fit = modelFitLevel(candidate, hardware)}
                    {@const activeDl = activeDownloadFor(candidate)}
                    {@const installed = installedModelFor(candidate)}
                    <li class="candidate-card">
                        <div class="candidate-main">
                            <div class="candidate-title-row">
                                <strong>{cleanModelName(candidate.repository)}</strong>
                                <span class="fit-badge" data-fit={fit}>{t($locale, fit === 'best' ? 'local.fitBest' : fit === 'light' ? 'local.fitLight' : 'local.fitLarge')}</span>
                                <span class="size-pill tabular">{formatUnifiedGb(candidate.downloadBytes, $locale)}</span>
                            </div>
                            <a class="repository" href={repositoryUrl(source, candidate.repository)} target="_blank" rel="noopener noreferrer">{candidate.repository}</a>
                            <p class="candidate-meta muted tabular">
                                <span>{t($locale, 'local.runtime')} · {formatUnifiedGb(candidate.estimatedMemoryBytes, $locale)}</span>
                                <span>{t($locale, 'local.plannedContext')} · {formatContextShort(candidate.contextTokens)}</span>
                            </p>
                            {#if activeDl}
                                {@const pct = downloadPercentFor(activeDl)}
                                {@const metricParts = [
                                    (activeDl.totalBytes ?? 0) > 0
                                        ? `${formatUnifiedGb(activeDl.downloadedBytes, $locale)} / ${formatUnifiedGb(activeDl.totalBytes ?? 0, $locale)}`
                                        : activeDl.downloadedBytes > 0
                                            ? formatUnifiedGb(activeDl.downloadedBytes, $locale)
                                            : '',
                                    activeDl.speedBytesPerSec && activeDl.speedBytesPerSec > 1024
                                        ? `${modelByteSize(activeDl.speedBytesPerSec, $locale)}/s`
                                        : '',
                                ].filter(Boolean)}
                                <div class="candidate-progress" aria-live="polite">
                                    <div class="candidate-progress-meta tabular">
                                        <span>{downloadPhaseLabel(activeDl.status)}{#if (activeDl.totalBytes ?? 0) > 0 || pct > 0} · {pct}%{/if}</span>
                                        {#if metricParts.length}
                                            <span class="muted">{metricParts.join(' · ')}</span>
                                        {/if}
                                    </div>
                                    <progress aria-label={t($locale, 'models.downloadProgress')} max={activeDl.totalBytes || 1} value={(activeDl.totalBytes ?? 0) > 0 ? activeDl.downloadedBytes : undefined}></progress>
                                </div>
                            {/if}
                            <details class="technical">
                                <summary>{t($locale, 'local.technicalDetails')}</summary>
                                <div class="tech-body">
                                    {#if candidate.variant}<small class="muted">{edition === 'dynamic' ? 'Unsloth Dynamic · ' : edition === 'quantized' ? t($locale, 'local.unslothQuant') + ' · ' : ''}{candidate.variant}</small>{/if}
                                    <dl>
                                        {#if candidate.plan.device === 'cpu' || candidate.plan.device === 'gpu' || candidate.plan.device === 'unified'}
                                            <div><dt>{t($locale, 'local.compute')}</dt><dd>{candidate.plan.device === 'unified' ? t($locale, 'local.unifiedMemory') : candidate.plan.device.toUpperCase()}</dd></div>
                                        {/if}
                                        <div><dt>{t($locale, 'local.download_size')}</dt><dd>{modelByteSize(candidate.downloadBytes, $locale)}</dd></div>
                                        <div><dt>{t($locale, 'local.runtime')}</dt><dd>{modelMemorySize(candidate.estimatedMemoryBytes, $locale)}</dd></div>
                                        <div><dt>{t($locale, 'local.plannedContext')}</dt><dd>{candidate.contextTokens.toLocaleString($locale)}</dd></div>
                                    </dl>
                                    {#if limitation}<small class="muted">{t($locale, limitation, { tokens: candidate.nativeContextTokens?.toLocaleString($locale) || '' })}</small>{/if}
                                </div>
                            </details>
                        </div>
                        <div class="candidate-action">
                            {#if activeDl}
                                {@const dlId = activeDl.id || activeDl.downloadId || ''}
                                <button
                                    type="button"
                                    class="download-btn"
                                    disabled={activeDl.status === 'cancelling' || Boolean(cancellingIds[dlId])}
                                    onclick={() => void cancelCandidateDownload(activeDl)}
                                >
                                    {t($locale, 'models.cancel')}
                                </button>
                            {:else if installed}
                                <span class="installed-pill">{t($locale, installed.running ? 'models.running' : 'models.installed')}</span>
                                {#if onUseModel && !(installed.running && installed.selected)}
                                    <button
                                        type="button"
                                        class="primary download-btn"
                                        onclick={() => void onUseModel(installed.id)}
                                    >
                                        {t($locale, 'local.use')}
                                    </button>
                                {/if}
                            {:else}
                                <button
                                    type="button"
                                    class="primary download-btn"
                                    disabled={Boolean(startingKeys[key])}
                                    aria-label={t($locale, 'local.confirmDownload') + ' · ' + candidate.repository}
                                    onclick={() => void startDownload(candidate)}
                                >
                                    {t($locale, 'local.download')}
                                </button>
                            {/if}
                        </div>
                    </li>
                {/each}
            </ul>
        {:else}<p class="muted" role="status">{noMatchReason || t($locale, 'local.noMatches', { engine: engineName(engine) })}</p>{/if}
        {#if recommendationSource === 'modelfit' || recommendationSource === 'mixed'}
            <p class="attribution"><a href="https://modelfit.io/data/" rel="noopener noreferrer" target="_blank">ModelFit</a> · <a href="https://creativecommons.org/licenses/by/4.0/" rel="noopener noreferrer" target="_blank">CC BY 4.0</a>{#if recommendationSource === 'mixed'} · <a href={source === 'modelscope' ? 'https://modelscope.cn/models' : 'https://huggingface.co/models'} rel="noopener noreferrer" target="_blank">{sourceName(source)}</a>{/if}</p>
        {:else if recommendationSource === 'hub'}
            <p class="attribution">{t($locale, 'local.catalogFallback', { source: sourceName(source) })}</p>
        {/if}
    {:else if looking}
        <p class="muted" role="status">{t($locale, 'local.searching')}</p>
    {/if}
</section>

<style>
    .sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
    .tabular { font-variant-numeric: tabular-nums; }
    .acquisition { display: grid; gap: 14px; padding-block: 8px 20px; }
    .search-bar { display: flex; gap: 8px; align-items: center; }
    .search-bar > :global(.search-field) { flex: 1; min-width: 0; }
    .search-btn { flex: none; padding-inline: 18px; }
    .info-bar { display: flex; align-items: center; justify-content: space-between; gap: 10px 16px; flex-wrap: wrap; font-size: .8125rem; }
    .host-summary { min-width: 0; overflow-wrap: anywhere; }
    .inline-retry { min-height: 28px; padding: 2px 10px; border-radius: 999px; font-size: .75rem; margin-inline-start: 6px; }
    .source-controls { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
    .source-toggle { display: inline-flex; padding: 3px; border: 1px solid var(--glass-track-border); border-radius: 999px; background: var(--glass-track-bg); gap: 2px; }
    .source-toggle button { min-height: 30px; min-width: 0; padding: 4px 12px; font-size: .8125rem; border: 1px solid transparent; border-radius: 999px; background: transparent; color: var(--muted); box-shadow: none; }
    .source-toggle button:not([aria-pressed='true']):hover:not(:disabled) { background: var(--composer-pill-hover-bg); border-color: transparent; color: var(--content); }
    .source-toggle button[aria-pressed='true'] { background: var(--glass-pill-bg); border-color: var(--glass-pill-border); color: var(--content); font-weight: 600; }
    .engine-select { display: inline-flex; margin: 0; }
    .engine-select select { min-height: 34px; padding: 4px 28px 4px 10px; font-size: .8125rem; width: auto; }
    .candidate-list { list-style: none; padding: 0; margin: 0; display: grid; gap: 12px; }
    .candidate-card {
        display: flex; align-items: flex-start; justify-content: space-between; gap: 16px;
        padding: 16px; border-radius: var(--panel-radius); background: var(--group-bg);
    }
    .candidate-main { display: grid; gap: 6px; min-width: 0; flex: 1; }
    .candidate-title-row { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
    .candidate-title-row strong { font-size: .9375rem; }
    .fit-badge { font-size: .75rem; font-weight: 550; padding: 2px 10px; border: 1px solid var(--glass-rim); border-radius: 999px; background: var(--accent-subtle); color: var(--content); }
    .fit-badge[data-fit='large'] { background: var(--panel); color: var(--muted); }
    .size-pill { font-size: .8125rem; color: var(--muted); }
    .candidate-meta { display: flex; flex-wrap: wrap; gap: 4px 14px; margin: 0; font-size: .8125rem; }
    .candidate-progress { display: grid; gap: 5px; margin-top: 4px; }
    .candidate-progress-meta { display: flex; align-items: center; justify-content: space-between; gap: 8px; flex-wrap: wrap; font-size: .75rem; }
    .candidate-progress progress { width: 100%; height: 5px; }
    .candidate-action { display: flex; align-items: center; gap: 8px; flex: none; align-self: center; }
    .installed-pill { font-size: .75rem; padding: 3px 10px; border-radius: 999px; border: 1px solid var(--border); background: var(--panel); color: var(--muted); white-space: nowrap; }
    .download-btn { flex: none; align-self: center; }
    .technical { margin-top: 2px; }
    .technical > summary { font-size: .875rem; color: var(--content); padding: 4px 0; min-height: 44px; width: 100%; cursor: pointer; list-style: none; display: flex; align-items: center; gap: 6px; }
    .technical > summary::-webkit-details-marker { display: none; }
    .technical > summary::before { content: ''; width: 12px; height: 12px; flex: none; background: currentColor; opacity: .7; -webkit-mask: url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24' fill='none' stroke='black' stroke-width='2.2' stroke-linecap='round' stroke-linejoin='round'%3E%3Cpath d='m9 6 6 6-6 6'/%3E%3C/svg%3E") center / contain no-repeat; mask: url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24' fill='none' stroke='black' stroke-width='2.2' stroke-linecap='round' stroke-linejoin='round'%3E%3Cpath d='m9 6 6 6-6 6'/%3E%3C/svg%3E") center / contain no-repeat; transition: transform var(--motion-fast) ease; }
    .technical[open] > summary::before { transform: rotate(90deg); }
    .tech-body { display: grid; gap: 6px; padding: 8px 0 2px; font-size: .8125rem; }
    .context-target { margin: 0; font-size: .8125rem; color: var(--muted); }
    .hardware dl { padding-block: 6px; }
    .repository { font-size: .8125rem; color: var(--muted); width: fit-content; text-decoration: none; overflow-wrap: anywhere; }
    .repository:hover, .repository:focus-visible { text-decoration: underline; }
    dl { display: flex; flex-wrap: wrap; gap: 8px 20px; margin: 0; }
    dl div { display: grid; gap: 2px; }
    dt { color: var(--muted); font-size: .75rem; }
    dd { margin: 0; font-size: .8125rem; }
    .attribution { margin: 4px 0 0; font-size: .75rem; color: var(--muted); }
    .attribution a { color: inherit; text-decoration: underline; }
    @media (pointer: coarse), (max-width: 760px) {
        .search-btn, .source-toggle button, .engine-select select { min-height: 44px; }
    }
    @media (max-width: 760px) {
        .candidate-card { flex-direction: column; }
        .download-btn { align-self: stretch; }
    }
</style>
