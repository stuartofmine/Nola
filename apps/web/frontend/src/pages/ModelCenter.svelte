<script lang="ts">
    import { untrack, setContext } from 'svelte';
    setContext('nola.modelCenterToolbar', true);
    import { workspaceBeforeUnload, workspaceDialog, workspaceElements, workspacePageApi, workspacePageLocation } from '../lib/workspacePageLocation';
    const api = workspacePageApi(unscopedApi);
    const pageElements = workspaceElements();
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    const ownDialog = workspaceDialog();
    const pageLocation = workspacePageLocation();
    const hostedInWorkspace = Boolean(pageLocation.key);
    $effect(() => { if (pageLocation.active()) untrack(() => { void resume(); }); });
    import { onMount, tick } from 'svelte';
    import { locale, t } from '../lib/i18n';
    import { api as unscopedApi, errorMessage } from '../lib/api';
    import { ModelValidationError, modelValidationText, type ModelValidationIssue } from '../lib/modelValidation';
    import ApiModels from './ApiModels.svelte';
    import ConfirmationDialog from '../components/ConfirmationDialog.svelte';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import { latestRequest } from '../lib/latestRequest';
    import LocalEngineSetup from '../components/LocalEngineSetup.svelte';
    import LocalModelSearch from '../components/LocalModelSearch.svelte';
    import {
        downloadActive, downloadSucceeded, engineName, sourceName, modelByteSize, modelMemorySize,
        defaultModelSource, friendlyRuntimeLabel, formatUnifiedGb, cleanModelName, formatEta,
        minLocalContextTokens,
        type EngineSetupState, type EngineStatus, type LocalEngine, type ModelCandidate,
        type ModelDownload, type ModelPlan, type ModelSource
    } from '../lib/modelAcquisition';
    import { localModelEditorSnapshot } from '../lib/localModelEditor';
    import { copyTextToClipboard } from '../lib/clipboard';
    import { getV2ExecutionBackendsUsage, listV2ModelChoices, type V2ExecutionBackendUsageItem, type V2ModelChoice } from '../lib/v2Chat';
    let confirmation: ConfirmationHandle;
    let externalAgentUsage = $state<V2ExecutionBackendUsageItem[]>([]);
    let externalAgentUsageLoading = $state(false);
    let externalAgentError = $state('');
    let copiedInstallId = $state<string | null>(null);
    let expandedExternalAgentIds = $state<Record<string, boolean>>({});
    function toggleExternalAgentModels(agentId: string) {
        expandedExternalAgentIds = {
            ...expandedExternalAgentIds,
            [agentId]: !expandedExternalAgentIds[agentId],
        };
    }
    function quotaFillTone(remaining: number): string | undefined {
        if (remaining <= 15) return 'var(--danger)';
        if (remaining <= 35) return 'var(--warning)';
        return undefined;
    }
    function formatContextK(tokens?: number | null): string {
        if (!tokens || tokens <= 0) return '';
        if (tokens >= 1_000_000) return `${(tokens / 1_000_000).toFixed(tokens % 1_000_000 === 0 ? 0 : 1)}M`;
        return `${Math.round(tokens / 1000)}k`;
    }
    function externalAgentSummary(item: { available?: boolean; usage_quota?: { summary?: string | null } | null }): string {
        const raw = item.usage_quota?.summary?.trim();
        if (!raw) return item.available ? t($locale, 'chatInspector.localCli') : '—';
        if (raw.toLowerCase() === 'local cli') return t($locale, 'chatInspector.localCli');
        return raw;
    }
    async function copyInstallCommand(agentId: string, command: string) {
        externalAgentError = '';
        if (await copyTextToClipboard(command)) {
            copiedInstallId = agentId;
            setTimeout(() => { if (copiedInstallId === agentId) copiedInstallId = null; }, 1600);
        } else if (!disposed) {
            externalAgentError = t($locale, 'diagnostics.copyFailed');
        }
    }
    let modelChoices = $state<V2ModelChoice[]>([]);
    let defaultModelSaving = $state(false);
    let defaultModelError = $state('');
    const activeDefaultModel = $derived(modelChoices.find(m => m.selected));
    async function loadModelChoices() {
        try {
            modelChoices = await listV2ModelChoices();
        } catch { /* Non-fatal when offline. */ }
    }
    async function selectDefaultChatModel(modelId: string, selectEl?: HTMLSelectElement) {
        if (!modelId || defaultModelSaving) return;
        const choice = modelChoices.find(m => m.id === modelId);
        if (!choice) return;
        defaultModelSaving = true;
        defaultModelError = '';
        try {
            if (choice.source === 'local') {
                let localRunning = catalog?.models.find(m => m.id === choice.id)?.running ?? false;
                if (!catalog) {
                    try {
                        const fresh = await api<{ models?: Array<{ id: string; running?: boolean }> }>('/api/local-models');
                        localRunning = fresh.models?.find(m => m.id === choice.id)?.running ?? false;
                    } catch {
                        // Fall through to start if status cannot be determined.
                    }
                }
                if (!localRunning) {
                    await api(`/api/local-models/${encodeURIComponent(choice.id)}/start`, {
                        method: 'POST',
                        body: JSON.stringify({ stopOthers: true }),
                    });
                }
                await api(`/api/local-models/${encodeURIComponent(choice.id)}/select`, {
                    method: 'POST',
                    body: JSON.stringify({ waitReady: true }),
                });
                window.dispatchEvent(new CustomEvent('nola:local-model-changed'));
            } else {
                await api('/api/models/config', {
                    method: 'POST',
                    body: JSON.stringify({
                        connection_id: choice.endpointId || 'default',
                        model: choice.modelName || choice.id,
                    }),
                });
            }
            await loadModelChoices();
            if (tab === 'local') void refresh();
            window.dispatchEvent(new CustomEvent('nola:models-updated'));
        } catch (cause) {
            if (selectEl) selectEl.value = activeDefaultModel?.id ?? '';
            if (!disposed) {
                defaultModelError = errorMessage(cause) || t($locale, 'models.reloadFailed');
            }
        } finally {
            defaultModelSaving = false;
        }
    }
    async function loadExternalAgentUsage(force = false) {
        if (externalAgentUsageLoading) return;
        externalAgentUsageLoading = true;
        externalAgentError = '';
        try {
            externalAgentUsage = await getV2ExecutionBackendsUsage(force);
        } catch (cause) {
            if (!disposed) {
                externalAgentError = errorMessage(cause) || t($locale, 'models.reloadFailed');
            }
        } finally {
            externalAgentUsageLoading = false;
        }
    }

    type Parameters = { contextTokens: number; compactThresholdTokens?: number | null; temperature: number; topP: number; topK: number; minP: number; batchSize: number; threads: number; gpuLayers: number | null; flashAttention: boolean };
    type Model = { id: string; repository?: string; runtime?: string; format?: string; minimumContextWindowTokens?: number; nativeContextTokens?: number; binaryAvailable?: boolean; installHint?: string; name?: string; displayName?: string; subtitle?: string; description?: string; tier?: string; quantization?: string; downloadBytes?: number; estimatedRuntimeBytes?: number; recommendedMemoryBytes?: number; contextWindowTokens?: number; installed: boolean; running: boolean; selected: boolean; deviceCompatible: boolean; configurationRevision: number; parameters: Parameters; download?: ModelDownload };
    type Catalog = { acquisition?: ModelDownload | null; downloads?: ModelDownload[]; engineSetup?: EngineSetupState | null; runtimes?: { id: LocalEngine; binaryAvailable: boolean; installHint?: string }[]; binaryAvailable: boolean; installHint?: string; physicalMemoryBytes?: number; recommendedModelId?: string; diskUsageBytes?: number; configurationError?: string; models: Model[] };
    const initialParameters = untrack(() => pageLocation.read().searchParams);
    let tab = $state<'local' | 'api' | 'external'>(
        initialParameters.get('tab') === 'local' || (!initialParameters.has('tab') && initialParameters.has('configure'))
            ? 'local'
            : initialParameters.get('tab') === 'external'
              ? 'external'
              : 'api',
    );
    let localPageOpened = $state(false);
    let apiPageOpened = $state(false);
    $effect(() => {
        if (tab === 'local') localPageOpened = true;
        else if (tab === 'api') apiPageOpened = true;
        else if (tab === 'external' && !externalAgentUsage.length) void loadExternalAgentUsage(false);
    });
    let engine = $state<LocalEngine>('llama.cpp');
    let source = $state<ModelSource>(defaultModelSource());
    let preferencesReady = $state(false);
    $effect(() => {
        if (preferencesReady) {
            try { localStorage.setItem('nola.localModel.engine', engine); localStorage.setItem('nola.localModel.source', source); }
            catch { /* Storage is optional in private browser contexts. */ }
        }
    });
    let linkedModelId = $state(initialParameters.get('configure') || '');
    let requestedEndpointName = $state('');
    let catalog = $state<Catalog>();
    let error = $state('');
    let actionError = $state<{name: string; message: string}>();
    let editorError = $state<string | ModelValidationIssue>('');
    let busy = $state('');
    let editing = $state<Model>();
    let draft = $state<Parameters>();
    let dialog: HTMLDialogElement;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let disposed = false;
    const catalogReads = latestRequest<Catalog>();
    const dirty = $derived(!!editing && JSON.stringify(draft) !== JSON.stringify(editing.parameters));
    function isModelDownloadActive(status?: string) {
        return status === 'queued' || status === 'downloading' || status === 'verifying' || status === 'cancelling';
    }
    const allDownloads = $derived.by<ModelDownload[]>(() => {
        const list = catalog?.downloads;
        if (Array.isArray(list) && list.length > 0) return list;
        if (catalog?.acquisition) return [catalog.acquisition];
        return [];
    });
    const visibleDownloads = $derived(
        allDownloads.filter(dl => !downloadSucceeded(dl)),
    );
    const savedDownloadPlans = new Map<string, { engine: LocalEngine; source: ModelSource; repository: string; plan: ModelPlan }>();
    const downloadSpeedSamples = new Map<string, { bytes: number; time: number; speed: number }>();
    let downloadActionBusy = $state<Record<string, boolean>>({});
    let downloadActionError = $state('');

    function downloadTaskKey(dl: ModelDownload): string {
        return dl.id || dl.downloadId || `${dl.engine}:${dl.repository}`;
    }

    function downloadPhaseText(status: ModelDownload['status']): string {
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

    function downloadPercent(dl: ModelDownload): number {
        const total = dl.totalBytes ?? 0;
        if (total > 0) return Math.min(100, Math.round((dl.downloadedBytes / total) * 100));
        if (typeof dl.percent === 'number' && Number.isFinite(dl.percent) && dl.percent > 0) {
            return Math.min(100, Math.round(dl.percent));
        }
        return 0;
    }

    function downloadSpeed(dl: ModelDownload): number {
        if (typeof dl.speedBytesPerSec === 'number' && dl.speedBytesPerSec > 0) {
            return dl.speedBytesPerSec;
        }
        const key = downloadTaskKey(dl);
        return downloadSpeedSamples.get(key)?.speed ?? 0;
    }

    function downloadEtaText(dl: ModelDownload): string {
        const total = dl.totalBytes ?? 0;
        const speed = downloadSpeed(dl);
        if (!downloadActive(dl) || total <= 0 || speed <= 1024) return '';
        const remaining = (total - dl.downloadedBytes) / speed;
        return formatEta(remaining, $locale);
    }

    function recordDownloadSpeeds(list: ModelDownload[]) {
        const now = Date.now();
        const activeKeys = new Set<string>();
        for (const dl of list) {
            if (!downloadActive(dl)) continue;
            const key = downloadTaskKey(dl);
            activeKeys.add(key);
            const prev = downloadSpeedSamples.get(key);
            if (!prev) {
                downloadSpeedSamples.set(key, { bytes: dl.downloadedBytes, time: now, speed: dl.speedBytesPerSec ?? 0 });
            } else if (now - prev.time >= 500 && dl.downloadedBytes >= prev.bytes) {
                const deltaSec = (now - prev.time) / 1000;
                const instant = deltaSec > 0 ? (dl.downloadedBytes - prev.bytes) / deltaSec : 0;
                const blended = prev.speed > 0 ? prev.speed * 0.65 + instant * 0.35 : instant;
                downloadSpeedSamples.set(key, { bytes: dl.downloadedBytes, time: now, speed: blended });
            }
        }
        for (const key of downloadSpeedSamples.keys()) {
            if (!activeKeys.has(key)) downloadSpeedSamples.delete(key);
        }
    }

    const visibleModels = $derived(
        (catalog?.models.filter(model => model.installed || isModelDownloadActive(model.download?.status)) ?? [])
            .sort((a, b) => Number(b.running) - Number(a.running) || Number(b.selected) - Number(a.selected))
    );
    function runtimeAvailable(id: LocalEngine) {
        return catalog?.runtimes?.find(item => item.id === id)?.binaryAvailable
            ?? (id === 'llama.cpp' && catalog?.binaryAvailable);
    }
    async function showEngineSetup(id: LocalEngine) {
        engine = id;
        await tick();
        engineSetup?.reveal();
    }
    function hasActiveDownload(value?: Catalog) {
        return (
            Boolean(value?.downloads?.some(dl => downloadActive(dl))) ||
            downloadActive(value?.acquisition) ||
            Boolean(value?.models.some(model => isModelDownloadActive(model.download?.status)))
        );
    }
    let engineSetup = $state<{reveal(): void}>();
    let readiness = $state<Partial<Record<LocalEngine, boolean>>>({});
    const alternative = $derived((['llama.cpp','vllm'] as LocalEngine[]).find(id => id !== engine &&
        (readiness[id] ?? catalog?.runtimes?.find(item => item.id === id)?.binaryAvailable)));
    function updateEngine(status: EngineStatus) {
        readiness = {...readiness, [status.engine]:status.ready};
    }
    const runningModel = $derived(visibleModels.find(model => model.running));
    function formatBytes(value?: number) {
        if (value == null || !Number.isFinite(value) || value < 0) return t($locale, 'local.unavailable');
        return modelByteSize(value, $locale);
    }
    function formatContext(value?: number) {
        if (!value || !Number.isFinite(value)) return t($locale, 'local.unavailable');
        return value >= 1024 && value % 1024 === 0 ? `${value / 1024}K` : new Intl.NumberFormat($locale).format(value);
    }
    const numericFields: { key: Exclude<keyof Parameters, 'flashAttention' | 'compactThresholdTokens'>; label: string; min: number; max: number; step: number }[] = [
        { key: 'contextTokens', label: 'models.context', min: minLocalContextTokens, max: 4000000, step: 1 },
        { key: 'temperature', label: 'models.temperature', min: 0, max: 2, step: 0.05 },
        { key: 'topP', label: 'modelDisplay.topP', min: 0, max: 1, step: 0.01 },
        { key: 'topK', label: 'modelDisplay.topK', min: 1, max: 200, step: 1 },
        { key: 'minP', label: 'modelDisplay.minP', min: 0, max: 1, step: 0.01 },
        { key: 'batchSize', label: 'models.batch', min: 32, max: 4096, step: 32 },
        { key: 'threads', label: 'models.threads', min: 0, max: 256, step: 1 },
        { key: 'gpuLayers', label: 'models.gpu', min: 0, max: 999, step: 1 },
    ];
    async function refresh() {
        if (disposed || !pageLocation.active()) return;
        clearTimeout(timer);
        try {
            const result = await catalogReads.run(signal => api<Catalog>('/api/local-models', { signal }));
            if (disposed || !result) return;
            catalog = result;
            recordDownloadSpeeds(result.downloads ?? (result.acquisition ? [result.acquisition] : []));
            error = '';
            if (tab === 'local' && linkedModelId) {
                const linked = result.models.find(model => model.id === linkedModelId && model.installed);
                if (linked) {
                    linkedModelId = '';
                    configure(linked);
                }
            }
            if (pageLocation.active() && !document.hidden && tab === 'local' && hasActiveDownload(result)) timer = setTimeout(refresh, 1000);
            return result;
        } catch (cause) {
            if (!disposed) {
                error = errorMessage(cause);
                if (pageLocation.active() && !document.hidden && tab === 'local' && hasActiveDownload(catalog)) timer = setTimeout(refresh, 3000);
            }
        }
    }
    function trackDownload(next: ModelDownload, request?: { engine: LocalEngine; source: ModelSource; repository: string; plan: ModelPlan }) {
        if (request) {
            savedDownloadPlans.set(request.repository.toLowerCase(), request);
            if (next.id) savedDownloadPlans.set(next.id, request);
            if (next.downloadId) savedDownloadPlans.set(next.downloadId, request);
        }
        if (catalog) {
            const currentList = catalog.downloads ? [...catalog.downloads] : [];
            const nextKey = downloadTaskKey(next);
            const idx = currentList.findIndex(item => downloadTaskKey(item) === nextKey);
            if (idx >= 0) currentList[idx] = next;
            else currentList.unshift(next);
            catalog = { ...catalog, acquisition: next, downloads: currentList };
        }
        void refresh();
    }

    async function cancelDownload(downloadId: string) {
        if (!downloadId || downloadActionBusy[downloadId]) return;
        downloadActionBusy = { ...downloadActionBusy, [downloadId]: true };
        downloadActionError = '';
        try {
            const res = await api<{ job?: ModelDownload }>('/api/local-models/cancel', {
                method: 'POST',
                body: JSON.stringify({ id: downloadId }),
            });
            if (!disposed && res?.job) trackDownload(res.job);
            else if (!disposed) void refresh();
        } catch (cause) {
            if (!disposed) downloadActionError = errorMessage(cause);
        } finally {
            if (!disposed) {
                const next = { ...downloadActionBusy };
                delete next[downloadId];
                downloadActionBusy = next;
            }
        }
    }

    async function retryFailedDownload(dl: ModelDownload) {
        const key = downloadTaskKey(dl);
        if (downloadActionBusy[key]) return;
        downloadActionBusy = { ...downloadActionBusy, [key]: true };
        downloadActionError = '';
        try {
            let planReq =
                savedDownloadPlans.get(dl.id) ??
                (dl.downloadId ? savedDownloadPlans.get(dl.downloadId) : undefined) ??
                savedDownloadPlans.get(dl.repository.toLowerCase()) ??
                (dl.plan ? { engine: dl.engine, source: dl.source, repository: dl.repository, plan: dl.plan } : undefined);

            if (!planReq) {
                const searchRes = await api<{ candidates?: ModelCandidate[] }>('/api/local-models/search', {
                    method: 'POST',
                    body: JSON.stringify({
                        engine: dl.engine || engine,
                        source: dl.source || source,
                        query: dl.repository,
                    }),
                });
                const candidates = searchRes?.candidates ?? [];
                const matched =
                    candidates.find(c => c.repository.toLowerCase() === dl.repository.toLowerCase()) ?? candidates[0];
                if (!matched?.plan) {
                    throw new Error(t($locale, 'local.noMatches', { engine: engineName(dl.engine || engine) }));
                }
                planReq = {
                    engine: dl.engine || engine,
                    source: dl.source || source,
                    repository: matched.repository,
                    plan: matched.plan,
                };
            }

            const result = await api<{ job: ModelDownload }>('/api/local-models/install-plan', {
                method: 'POST',
                body: JSON.stringify(planReq),
            });
            if (!disposed && result?.job) {
                trackDownload(result.job, planReq);
            }
        } catch (cause) {
            if (!disposed) downloadActionError = errorMessage(cause);
        } finally {
            if (!disposed) {
                const next = { ...downloadActionBusy };
                delete next[key];
                downloadActionBusy = next;
            }
        }
    }

    async function useModelById(modelId: string) {
        const targetModel = catalog?.models.find(m => m.id === modelId);
        if (targetModel) await switchAndUse(targetModel);
    }
    function resume() { if (!disposed && pageLocation.active() && !document.hidden && tab === 'local' && !busy) void refresh(); }
    function selectTab(value: 'local' | 'api' | 'external') {
        if (value === tab) return;
        linkedModelId = '';
        tab = value;
        if (value !== 'api') requestedEndpointName = '';
        const url = pageLocation.read();
        url.searchParams.set('tab', value);
        url.searchParams.delete('configure');
        pageLocation.replace(url);
        clearTimeout(timer);
        if (tab !== 'local' && !busy) catalogReads.cancel();
        else resume();
    }
    function visibilityChanged() {
        if (document.hidden) { clearTimeout(timer); if (!busy) catalogReads.cancel(); }
        else resume();
    }
    let desktopRuntime = $state('');
    onMount(() => {
        try {
            if (localStorage.getItem('nola.localModel.engine') === 'vllm') engine = 'vllm';
            const savedSource = localStorage.getItem('nola.localModel.source');
            if (savedSource === 'modelscope' || savedSource === 'huggingface') source = savedSource;
            else source = defaultModelSource($locale);
        } catch {
            source = defaultModelSource($locale);
        }
        preferencesReady = true;
        void loadExternalAgentUsage();
        const desktop = (window as Window & { NolaDesktop?: { nativeRuntime?: () => Promise<{ backend: string; architecture: string }> } }).NolaDesktop;
        desktop?.nativeRuntime?.().then(runtime => {
            if (!disposed && (runtime.backend || runtime.architecture))
                desktopRuntime = friendlyRuntimeLabel(runtime.backend || '', runtime.architecture || '', $locale);
        }).catch(() => {});
        void loadModelChoices();
        const onModelsUpdated = () => { void loadModelChoices(); };
        window.addEventListener('nola:models-updated', onModelsUpdated);
        return () => {
            window.removeEventListener('nola:models-updated', onModelsUpdated);
            disposed = true; clearTimeout(timer); catalogReads.cancel();
        };
    });
    async function changeModel(model: Model, change: () => Promise<void>) {
        if (busy || disposed) return;
        busy = model.id;
        actionError = undefined;
        catalogReads.cancel();
        clearTimeout(timer);
        try {
            await change();
        } catch (cause) {
            const message = errorMessage(cause);
            if (!disposed) actionError = { name: model.displayName || model.name || model.id, message: ['local_model_not_ready', 'local_model_not_running', 'local_model_stopped'].includes(message) ? t($locale, 'models.runtimeNotReady') : message };
        } finally {
            // Refresh both process state and the saved model selection.
            if (!disposed) {
                await refresh();
                window.dispatchEvent(new CustomEvent('nola:local-model-changed'));
                window.dispatchEvent(new CustomEvent('nola:models-updated'));
                busy = '';
            }
        }
    }
    function switchAndUse(model: Model) {
        return changeModel(model, async () => {
            if (!model.running) await api(`/api/local-models/${encodeURIComponent(model.id)}/start`, { method: 'POST', body: JSON.stringify({ stopOthers: true }) });
            if (!disposed) await api(`/api/local-models/${encodeURIComponent(model.id)}/select`, { method: 'POST', body: JSON.stringify({ waitReady: true }) });
        });
    }
    async function action(model: Model, name: string) {
        if (busy) return;
        if (name === 'installation') {
            const displayName = model.displayName || model.name || model.id;
            const confirmed = await confirmation.ask({
                title: t($locale, 'models.deleteTitle'),
                description: t($locale, model.running ? 'local.deleteRunningBody' : 'models.deleteBody', { name: displayName }),
                confirmLabel: t($locale, 'models.deleteConfirm'),
                destructive: true,
            });
            if (!confirmed) return;
            await changeModel(model, async () => {
                if (model.running) {
                    await api(`/api/local-models/${encodeURIComponent(model.id)}/stop`, { method: 'POST' });
                }
                if (!disposed) {
                    await api(`/api/local-models/${encodeURIComponent(model.id)}/installation`, { method: 'DELETE' });
                }
            });
            return;
        }
        await changeModel(model, async () => {
            await api(`/api/local-models/${encodeURIComponent(model.id)}/${name}`, { method: 'POST' });
        });
    }
    async function configure(model: Model) {
        engine = model.runtime === 'vllm' ? 'vllm' : 'llama.cpp';
        editing = model; draft = { ...model.parameters }; editorError = '';
        // Let the form mount before native dialog focus chooses its first field.
        await tick();
        if (!disposed && editing === model && !dialog.open) dialog.showModal();
    }
    async function reloadEditor() {
        if (busy || !editing) return;
        if (dirty && !await confirmation.ask({ title: t($locale, 'models.reloadTitle'), description: t($locale, 'models.reloadBody'), confirmLabel: t($locale, 'models.reloadConfirm'), cancelLabel: t($locale, 'models.continueEditing'), destructive: true })) return;
        if (disposed || !editing) return;
        const id = editing.id;
        busy = id; editorError = '';
        try {
            const snapshot = await refresh();
            if (disposed) return;
            if (!snapshot) { editorError = error || t($locale, 'models.reloadFailed'); return; }
            const current = localModelEditorSnapshot(snapshot.models, id);
            editing = current.model;
            draft = current.parameters;
        } catch (cause) { if (!disposed) editorError = cause instanceof ModelValidationError ? cause.issue : errorMessage(cause); }
        finally { if (!disposed) busy = ''; }
    }
    async function closeEditor(event?: Event) {
        event?.preventDefault();
        if (busy) return;
        if (dirty && !await confirmation.ask({ title: t($locale, 'models.discardTitle'), description: t($locale, 'models.discardBody'), confirmLabel: t($locale, 'models.discard'), cancelLabel: t($locale, 'models.continueEditing'), destructive: true })) return;
        if (disposed) return;
        dialog.close(); editing = undefined; draft = undefined;
    }
    async function save(event: SubmitEvent) {
        event.preventDefault();
        if (busy || !editing || !draft || !Number.isSafeInteger(editing.configurationRevision)) return;
        busy = editing.id; editorError = '';
        catalogReads.cancel(); clearTimeout(timer);
        try {
            await api(`/api/local-models/${encodeURIComponent(editing.id)}/configuration`, {
                method: 'POST', body: JSON.stringify({ expectedRevision: editing.configurationRevision, parameters: draft }),
            });
            if (disposed) return;
            dialog.close(); editing = undefined; draft = undefined; await refresh();
            window.dispatchEvent(new CustomEvent('nola:models-updated'));
        } catch (cause) { if (!disposed) editorError = cause instanceof ModelValidationError ? cause.issue : errorMessage(cause); }
        finally { if (!disposed) busy = ''; }
    }
    const modelTabs = ['local', 'api', 'external'] as const;
    function tabKey(event: KeyboardEvent) {
        if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return;
        event.preventDefault();
        const index = modelTabs.indexOf(tab);
        const next = event.key === 'Home' ? 0
            : event.key === 'End' ? modelTabs.length - 1
            : event.key === 'ArrowRight' ? (index + 1) % modelTabs.length
            : (index + modelTabs.length - 1) % modelTabs.length;
        selectTab(modelTabs[next]);
        pageElements.element(`tab-${modelTabs[next]}`)?.focus();
    }
    const beforeUnload = workspaceBeforeUnload(() => Boolean(editing && JSON.stringify(draft) !== JSON.stringify(editing.parameters)));
</script>

<svelte:window onbeforeunload={beforeUnload} onfocus={resume} />
<svelte:document onvisibilitychange={visibilityChanged} />
<ConfirmationDialog bind:this={confirmation} />
<svelte:head>{#if pageLocation.active()}<title>{t($locale, 'models.title')} — Nola</title>{/if}</svelte:head>
{#if !hostedInWorkspace}
<header class="page-header models-header">
    <div>
        <h1>{t($locale, 'models.title')}</h1>
        <p class="muted">{t($locale, 'models.subtitle')}</p>
    </div>
    <div class="models-header-actions">
        <a class="button" href={tab === 'local' ? '/model-test?target=local' : '/model-test'}>{t($locale, 'modelTest.title')}…</a>
    </div>
</header>
{/if}
<div class="content models-content" class:hosted-in-workspace={hostedInWorkspace}>
    {#if defaultModelError}<div class="notice error" role="alert">{defaultModelError}</div>{/if}
    <div class="models-toolbar">
        <div class="tabs" role="tablist" aria-label={t($locale, 'models.type')}>
            {#each modelTabs as value}
                <button
                    type="button"
                    id="tab-{value}"
                    role="tab"
                    aria-controls="panel-{value}"
                    aria-selected={tab === value}
                    tabindex={tab === value ? 0 : -1}
                    onclick={() => selectTab(value as 'local' | 'api' | 'external')}
                    onkeydown={tabKey}
                >
                    {t($locale, value === 'local' ? 'models.local' : value === 'external' ? 'chatInspector.attributionExternalAgent' : 'models.api')}
                </button>
            {/each}
        </div>
        <div class="models-toolbar-actions">
            {#if modelChoices.length}
                <label class="default-model-picker">
                    <span class="muted">{t($locale, 'settings.providers.selected')}</span>
                    <select
                        value={activeDefaultModel?.id ?? ''}
                        disabled={defaultModelSaving}
                        onchange={e => void selectDefaultChatModel(e.currentTarget.value, e.currentTarget)}
                    >
                        {#each modelChoices as choice (choice.id)}
                            <option value={choice.id}>{choice.displayName}</option>
                        {/each}
                    </select>
                </label>
            {/if}
            {#if hostedInWorkspace}
                <a class="button" href={tab === 'local' ? '/model-test?target=local' : '/model-test'}>{t($locale, 'modelTest.title')}…</a>
            {/if}
            {#if tab === 'api'}
                <button type="button" class="primary" onclick={() => { requestedEndpointName = '__new__'; }}>{t($locale, 'remote.add_endpoint_model')}</button>
            {:else if tab === 'external'}
                <button type="button" class="secondary" disabled={externalAgentUsageLoading} onclick={() => void loadExternalAgentUsage(true)}>
                    {t($locale, 'models.reload')}
                </button>
            {/if}
        </div>
    </div>
    <div id="panel-local" role="tabpanel" aria-labelledby="tab-local" hidden={tab !== 'local'}>
        {#if error}<div class="notice error" role="alert">{error}{catalog ? t($locale, 'models.stale') : ''} <button type="button" onclick={refresh} disabled={!!busy}>{t($locale, 'models.retry')}</button></div>{/if}
        {#if actionError}<div class="notice error" role="alert"><strong>{actionError.name}</strong> {actionError.message}</div>{/if}
        {#if !catalog}{#if !error}<p role="status">{t($locale, 'models.loading')}</p>{/if}
        {:else}
            {#if catalog.configurationError}<p class="notice error" role="alert">{t($locale, 'local.configuration_error', { detail: catalog.configurationError })}</p>{/if}
            {#if downloadActionError}<div class="notice error" role="alert">{downloadActionError}</div>{/if}
            {#if visibleDownloads.length}
                <section class="active-downloads-strip" aria-label={t($locale, 'local.activeDownloads')} aria-live="polite" data-testid="active-downloads-strip">
                    <div class="section-heading">
                        <h2>{t($locale, 'local.activeDownloads')} ({visibleDownloads.length})</h2>
                    </div>
                    <div class="downloads-list">
                        {#each visibleDownloads as dl (downloadTaskKey(dl))}
                            {@const key = downloadTaskKey(dl)}
                            {@const active = downloadActive(dl)}
                            {@const pct = downloadPercent(dl)}
                            {@const speed = downloadSpeed(dl)}
                            {@const eta = downloadEtaText(dl)}
                            {@const dlId = dl.id || dl.downloadId || ''}
                            <article class="download-task-card" data-status={dl.status}>
                                <div class="download-task-head">
                                    <div class="download-task-title">
                                        <strong>{cleanModelName(dl.repository || dl.name)}</strong>
                                        <span class="muted">{sourceName(dl.source)} · {engineName(dl.engine)}</span>
                                    </div>
                                    <div class="download-task-actions">
                                        {#if active}
                                            <button
                                                type="button"
                                                disabled={dl.status === 'cancelling' || Boolean(downloadActionBusy[dlId])}
                                                onclick={() => void cancelDownload(dlId)}
                                            >
                                                {t($locale, 'models.cancel')}
                                            </button>
                                        {:else if dl.status === 'failed' || dl.status === 'cancelled'}
                                            <button
                                                type="button"
                                                class="primary"
                                                disabled={Boolean(downloadActionBusy[key])}
                                                onclick={() => void retryFailedDownload(dl)}
                                            >
                                                {t($locale, 'local.retryDownload')}
                                            </button>
                                        {/if}
                                    </div>
                                </div>
                                {#if active}
                                    <div class="download-task-metrics tabular">
                                        <span role="status">
                                            {downloadPhaseText(dl.status)}{#if (dl.totalBytes ?? 0) > 0 || pct > 0} · {pct}%{/if}
                                        </span>
                                        <span class="muted">
                                            {#if (dl.totalBytes ?? 0) > 0}
                                                {formatUnifiedGb(dl.downloadedBytes, $locale)} / {formatUnifiedGb(dl.totalBytes ?? 0, $locale)}
                                            {/if}
                                            {#if speed > 1024}{' · '}{modelByteSize(speed, $locale)}/s{/if}
                                            {#if eta}{' · '}{eta}{/if}
                                        </span>
                                    </div>
                                    <progress aria-label={t($locale, 'models.downloadProgress')} max={dl.totalBytes || 1} value={(dl.totalBytes ?? 0) > 0 ? dl.downloadedBytes : undefined}></progress>
                                {:else if dl.status === 'failed' || dl.status === 'cancelled'}
                                    <p class="error" role="status">{dl.error || t($locale, 'local.cancelled')}</p>
                                {/if}
                            </article>
                        {/each}
                    </div>
                </section>
            {/if}
            {#if visibleModels.length}
                <section class="installed-section" aria-label={t($locale, 'local.myModels')}>
                    <div class="section-heading">
                        <h2>{t($locale, 'local.myModels')}</h2>
                        {#if catalog.diskUsageBytes != null}<span class="muted">{formatBytes(catalog.diskUsageBytes)}</span>{/if}
                    </div>
                    <div class="models">
                        {#each visibleModels as model (model.id)}
                            {@const modelEngine = (model.runtime === 'vllm' ? 'vllm' : 'llama.cpp') as LocalEngine}
                            {@const modelTitle = model.displayName || cleanModelName(model.name || model.id)}
                            {@const canRun = model.running || (readiness[modelEngine] ?? model.binaryAvailable ?? runtimeAvailable(modelEngine))}
                            <article class="model-row" aria-busy={busy === model.id}>
                                <div class="model-info">
                                    <div class="row between">
                                        <div class="model-title">
                                            <h3>{modelTitle}</h3>
                                            <span class="status-pill" data-running={model.running || undefined}>{t($locale, model.running ? 'models.running' : model.download?.status === 'queued' ? 'local.queued' : model.download?.status === 'verifying' ? 'local.verifying' : model.download?.status === 'cancelling' ? 'local.cancelling' : model.download?.status === 'downloading' ? 'local.downloading' : model.selected ? 'models.selected' : model.installed ? 'models.installed' : 'models.notDownloaded')}</span>
                                        </div>
                                        <span class="muted tabular">{model.downloadBytes != null ? formatUnifiedGb(model.downloadBytes, $locale) : ''}</span>
                                    </div>
                                    {#if model.name && model.name !== modelTitle}<small class="muted">{model.name}</small>{/if}
                                    {#if model.description || model.subtitle}<p class="muted">{model.description || model.subtitle}</p>{/if}
                                    <p class="model-details muted tabular">
                                        {#if model.quantization || model.format}<span>{model.quantization || model.format}</span>{/if}
                                        <span>{t($locale, 'local.context')} · {formatContext(model.parameters?.contextTokens ?? model.contextWindowTokens)}</span>
                                        {#if model.estimatedRuntimeBytes}<span>{t($locale, 'local.runtime')} · {formatUnifiedGb(model.estimatedRuntimeBytes, $locale)}</span>{/if}
                                        <span>{engineName(modelEngine)}</span>
                                    </p>
                                    {#if isModelDownloadActive(model.download?.status)}
                                        <progress aria-label={t($locale, 'models.downloadProgress')} value={(model.download?.totalBytes ?? 0) > 0 ? model.download?.downloadedBytes : undefined} max={model.download?.totalBytes || undefined}></progress>
                                    {/if}
                                    {#if model.download?.error}<p class="error">{model.download.error}</p>{/if}
                                </div>
                                <div class="actions">
                                    {#if model.installed}
                                        {#if model.running}
                                            {#if !model.selected}
                                                <button type="button" class="primary" onclick={() => switchAndUse(model)} disabled={!!busy}>{t($locale, 'models.select')}</button>
                                            {/if}
                                            <button type="button" class={model.selected ? 'primary' : ''} onclick={() => action(model, 'stop')} disabled={!!busy}>{t($locale, 'models.stop')}</button>
                                        {:else if canRun}
                                            <button type="button" class="primary" onclick={() => switchAndUse(model)} disabled={!!busy}>{t($locale, 'local.switchAndUse')}</button>
                                        {:else}
                                            <button type="button" onclick={() => showEngineSetup(modelEngine)}>{t($locale, 'local.setup.openSetup')}</button>
                                        {/if}
                                        <a class="button" href={`/model-test?target=local&model=${encodeURIComponent(model.id)}`}>{t($locale, 'modelTest.title')}</a>
                                        <button type="button" onclick={() => configure(model)} disabled={!!busy}>{t($locale, 'models.configure')}</button>
                                        <button type="button" class="danger" onclick={() => action(model, 'installation')} disabled={!!busy}>{t($locale, 'models.delete')}</button>
                                    {/if}
                                </div>
                            </article>
                        {/each}
                    </div>
                </section>
            {/if}
            {#if localPageOpened}<LocalModelSearch
                bind:engine
                bind:source
                downloads={allDownloads}
                installedModels={catalog.models}
                onJob={trackDownload}
                onCancelDownload={cancelDownload}
                onUseModel={useModelById}
                nativeRuntime={desktopRuntime}
            >
                {#snippet engineControls()}
                    <LocalEngineSetup
                        bind:this={engineSetup}
                        bind:engine
                        {alternative}
                        runningName={runningModel?.displayName || runningModel?.name || runningModel?.id}
                        nativeRuntime={desktopRuntime}
                        initialEngineSetup={catalog?.engineSetup ?? null}
                        onStatus={updateEngine}
                        openConnections={() => { selectTab('api'); requestedEndpointName = 'vLLM'; }}
                    />
                {/snippet}
            </LocalModelSearch>{/if}
            {#if !visibleModels.length && catalog.diskUsageBytes}
                <section class="card storage-card"><h2>{t($locale, 'local.storage')}</h2><p class="muted">{formatBytes(catalog.diskUsageBytes)}</p></section>
            {/if}
        {/if}
    </div>
    <div id="panel-api" role="tabpanel" aria-labelledby="tab-api" hidden={tab !== 'api'}>
        {#if apiPageOpened}
            <ApiModels bind:requestedEndpointName openProfileId={tab === 'api' ? linkedModelId : ''} />
        {/if}
    </div>
    <div id="panel-external" role="tabpanel" aria-labelledby="tab-external" hidden={tab !== 'external'}>
        {#if externalAgentError}<div class="notice error" role="alert">{externalAgentError}</div>{/if}
        <section class="external-agents-grid" aria-label={t($locale, 'chatInspector.attributionExternalAgent')}>
            {#each (externalAgentUsage.length > 0 ? externalAgentUsage : [
                { id: 'codex', display_name: 'Codex', available: false, models: [], usage_quota: null },
                { id: 'claude_code', display_name: 'Claude Code', available: false, models: [], usage_quota: null },
                { id: 'antigravity', display_name: 'Antigravity', available: false, models: [], usage_quota: null },
                { id: 'opencode', display_name: 'OpenCode', available: false, models: [], usage_quota: null },
            ]) as item, idx (item.id)}
                    {@const activeModel = item.models?.find(m => m.id === item.default_model_id) ?? item.models?.find(m => m.is_default)}
                    {@const efforts = activeModel?.reasoning_efforts ?? item.models?.[0]?.reasoning_efforts ?? []}
                    {@const activeEffort = item.default_reasoning_effort || activeModel?.default_reasoning_effort || ''}
                    {@const isExpanded = !!expandedExternalAgentIds[item.id]}
                    <article
                        class="external-agent-card"
                        data-agent={item.id}
                        data-available={item.available || undefined}
                        style:--stagger={idx}
                    >
                        <div class="external-agent-card-head">
                            <span class="agent-monogram" aria-hidden="true">{(item.display_name || item.id).slice(0, 1).toUpperCase()}</span>
                            <div class="external-agent-identity">
                                <div class="external-agent-title-row">
                                    <strong>{item.display_name}</strong>
                                    {#if item.version}
                                        <span class="version-pill">v{item.version}</span>
                                    {/if}
                                </div>
                                <span class="muted">{externalAgentSummary(item)}</span>
                            </div>
                            <span class="status-pill agent-status-pill" data-running={item.available || undefined}>
                                {#if item.available}<span class="live-dot" aria-hidden="true"></span>{/if}
                                {t($locale, item.available ? 'rooms.roomActive' : 'rooms.inactive')}
                            </span>
                        </div>

                        {#if typeof item.usage_quota?.remaining_percent === 'number'}
                            {@const rem = Math.max(0, Math.min(100, item.usage_quota.remaining_percent))}
                            <div class="external-quota-block">
                                <div class="external-quota-header">
                                    <span class="quota-percent tabular">{rem}%</span>
                                    {#if item.usage_quota.buckets?.length}
                                        <div class="quota-buckets">
                                            {#each item.usage_quota.buckets.slice(0, 4) as bucket (bucket.id)}
                                                <span class="bucket-pill tabular">{bucket.window} · {bucket.remaining_percent}%</span>
                                            {/each}
                                        </div>
                                    {/if}
                                </div>
                                <div class="external-agent-usage-bar" role="progressbar" aria-valuenow={rem} aria-valuemin="0" aria-valuemax="100">
                                    <span
                                        style:width={`${rem}%`}
                                        style:--quota-fill={quotaFillTone(rem)}
                                    ></span>
                                </div>
                            </div>
                        {:else if !item.available && item.install_commands?.length}
                            {@const primaryInstall = item.install_commands[0]}
                            <div class="external-agent-install">
                                <code>{primaryInstall.command}</code>
                                <button
                                    type="button"
                                    class="secondary copy-pill"
                                    data-copied={copiedInstallId === item.id || undefined}
                                    onclick={() => void copyInstallCommand(item.id, primaryInstall.command)}
                                >
                                    {t($locale, copiedInstallId === item.id ? 'shell.login.copied' : 'shell.markdown.copy')}
                                </button>
                            </div>
                        {/if}

                        {#if item.available && (activeModel || item.default_model_id || efforts.length > 0 || (item.models && item.models.length > 0))}
                            <div class="external-agent-footer">
                                <div class="external-agent-meta-pills">
                                    {#if activeModel?.display_name || item.default_model_id}
                                        <span class="meta-pill primary-meta">{activeModel?.display_name || item.default_model_id}</span>
                                    {/if}
                                    {#if efforts.length > 0}
                                        <div class="effort-strip" aria-label={t($locale, 'remote.execution.reasoning')}>
                                            {#each efforts as level (level)}
                                                <span
                                                    class="effort-chip"
                                                    data-active={activeEffort && level.toLowerCase() === activeEffort.toLowerCase() ? true : undefined}
                                                >{level}</span>
                                            {/each}
                                        </div>
                                    {/if}
                                </div>
                                {#if item.models && item.models.length > 0}
                                    <button
                                        type="button"
                                        class="models-toggle-btn"
                                        aria-expanded={isExpanded}
                                        onclick={() => toggleExternalAgentModels(item.id)}
                                    >
                                        <span>{t($locale, 'models.title')} · {item.models.length}</span>
                                        <span class="toggle-chevron" data-open={isExpanded || undefined} aria-hidden="true">›</span>
                                    </button>
                                {/if}
                            </div>

                            {#if item.models && item.models.length > 0}
                                <div class="external-models-drawer" data-open={isExpanded || undefined}>
                                    <div class="external-models-drawer-inner">
                                        <ul class="external-models-list">
                                            {#each item.models as modelItem (modelItem.id)}
                                                <li data-default={modelItem.is_default || modelItem.id === item.default_model_id || undefined}>
                                                    <div class="external-model-main">
                                                        <strong>{modelItem.display_name}</strong>
                                                        {#if formatContextK(modelItem.context_window)}
                                                            <span class="ctx-pill tabular">{formatContextK(modelItem.context_window)}</span>
                                                        {/if}
                                                    </div>
                                                    {#if modelItem.reasoning_efforts?.length}
                                                        <span class="model-efforts-summary">{modelItem.reasoning_efforts.join(' · ')}</span>
                                                    {/if}
                                                </li>
                                            {/each}
                                        </ul>
                                    </div>
                                </div>
                            {/if}
                        {/if}
                    </article>
                {/each}
        </section>
    </div>
</div>
<dialog use:ownDialog use:dialogBackdropDismiss={() => { if (!busy) void closeEditor(); }} bind:this={dialog} oncancel={closeEditor} aria-label={t($locale, 'models.configureTitle', { name: editing?.displayName || editing?.name || editing?.id || '' })}>
    {#if draft && editing}
        <form onsubmit={save} aria-busy={!!busy}>
            <div><h2>{editing.displayName || editing.name || editing.id}</h2><p class="muted">{t($locale, 'models.nextStart')}</p></div>
            {#if editorError}<div class="notice error" role="alert">{modelValidationText($locale, editorError)} <button type="button" onclick={reloadEditor} disabled={!!busy}>{t($locale, 'models.reload')}</button></div>{/if}
            <div class="fields">
                {#each numericFields.filter(field => field.key === 'contextTokens') as field}
                    <label>{t($locale, field.label)}<input type="number" bind:value={draft[field.key]} min={editing.minimumContextWindowTokens ?? field.min} max={editing.nativeContextTokens || editing.contextWindowTokens || field.max} step={field.step} disabled={!!busy} required /></label>
                {/each}
                <label>{t($locale, 'models.compactThreshold')}<input type="number" value={draft.compactThresholdTokens == null ? '' : Number(draft.compactThresholdTokens)} placeholder={t($locale, 'models.compactThresholdPlaceholder')} oninput={event => { if (draft) draft.compactThresholdTokens = event.currentTarget.value === '' ? null : event.currentTarget.valueAsNumber; }} min="1024" max={editing.nativeContextTokens || editing.contextWindowTokens || 4000000} step="1" disabled={!!busy} /></label>
            </div>
            <details class="disclosure">
                <summary>{t($locale, 'models.advanced')}</summary>
                <div class="fields" style="padding-top: 10px;">
                    {#each numericFields.filter(field => field.key !== 'contextTokens' && (editing?.runtime !== 'vllm' || !['batchSize', 'gpuLayers', 'threads'].includes(field.key))) as field}
                        <label>{t($locale, field.label)}<input type="number" bind:value={draft[field.key]} min={field.min} max={field.max} step={field.step < 1 ? 'any' : field.step} placeholder={field.key === 'gpuLayers' ? t($locale, 'models.samplingDefaultPlaceholder') : undefined} disabled={!!busy} required={field.key !== 'gpuLayers'} /></label>
                    {/each}
                </div>
                {#if editing.runtime !== 'vllm'}<label class="row" style="margin-top: 10px;"><input class="check" type="checkbox" role="switch" bind:checked={draft.flashAttention} disabled={!!busy} />{t($locale, 'modelDisplay.flashAttention')}</label>{/if}
            </details>
            <div class="actions"><button type="button" onclick={() => closeEditor()} disabled={!!busy}>{t($locale, 'models.cancel')}</button><button class="primary" disabled={!!busy || !dirty}>{t($locale, busy ? 'models.saving' : 'models.save')}</button></div>
        </form>
    {/if}
</dialog>
<style>
    .models-header { max-width: 1180px; margin-inline: auto; border-bottom: 0; padding: 24px 24px 16px; align-items: start; }
    .models-header h1 { font-size: 1.75rem; letter-spacing: -.025em; }
    .models-header p { margin-top: 8px; }
    .models-content { max-width: 1180px; padding: 0 24px 40px; gap: 20px; }
    .models-content.hosted-in-workspace { padding-top: 20px; }
    .models-toolbar { display: flex; justify-content: space-between; align-items: center; flex-wrap: wrap; gap: 12px; }
    .models-toolbar-actions { display: flex; align-items: center; flex-wrap: wrap; gap: 10px; min-width: 0; }
    .tabs button { padding-inline: 16px; }
    #panel-api :global(.profile-settings) { margin-block: 0 20px; }
    #panel-api :global(.empty-catalog-card) {
        background: var(--surface);
        border: 1px solid var(--hairline);
        border-radius: var(--radius-card);
        padding: 36px 24px;
        text-align: center;
    }
    #panel-api :global(.empty-catalog) {
        max-width: 52ch;
        margin: 0 auto;
        font-size: 0.9375rem;
        color: var(--muted);
    }
    .installed-section { display: grid; gap: 12px; margin-bottom: 20px; padding-bottom: 16px; border-bottom: 1px solid var(--border); }
    .active-downloads-strip { display: grid; gap: 10px; margin-bottom: 18px; }
    .downloads-list { display: grid; gap: 10px; }
    .download-task-card { display: grid; gap: 8px; padding: 14px 18px; border: 1px solid var(--glass-rim); border-radius: var(--radius-card); background: var(--surface); }
    .download-task-head { display: flex; align-items: center; justify-content: space-between; gap: 12px; flex-wrap: wrap; }
    .download-task-title { display: flex; align-items: baseline; gap: 8px; flex-wrap: wrap; min-width: 0; }
    .download-task-title strong { font-size: .9375rem; }
    .download-task-actions { display: flex; align-items: center; gap: 8px; }
    .download-task-metrics { display: flex; align-items: center; justify-content: space-between; gap: 12px; flex-wrap: wrap; font-size: .8125rem; }
    .download-task-card progress { width: 100%; height: 6px; }
    .section-heading { display: flex; align-items: baseline; justify-content: space-between; gap: 12px; }
    .section-heading h2 { font-size: 1rem; font-weight: 600; margin: 0; }
    .model-title { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
    .model-title h3 { font-size: .9375rem; font-weight: 600; margin: 0; }
    .status-pill {
        font-size: .75rem;
        padding: 2px 10px;
        border: 1px solid var(--glass-rim);
        border-radius: 999px;
        background: var(--glass-track-bg);
        color: var(--muted);
        box-shadow: inset 0 1px 0 var(--glass-specular-top);
    }
    .status-pill[data-running] {
        background: var(--attr-external-bg);
        border-color: var(--attr-external-border);
        color: var(--attr-external-accent);
        font-weight: 600;
    }
    .tabular { font-variant-numeric: tabular-nums; }
    .models { display: grid; gap: 12px; }
    .model-row {
        display: grid;
        grid-template-columns: minmax(0, 1fr) auto;
        column-gap: 20px;
        row-gap: 6px;
        padding: 16px 20px;
        border: 1px solid var(--glass-rim);
        border-top-color: var(--glass-border-top);
        border-bottom-color: var(--glass-border-bottom);
        border-radius: var(--radius-card);
        background: var(--surface);
        box-shadow: var(--glass-inset-highlight);
        min-width: 0;
        transition: border-color var(--motion-base) var(--motion-spring), box-shadow var(--motion-base) var(--motion-spring);
    }
    .model-info { display: grid; gap: 6px; min-width: 0; overflow-wrap: anywhere; }
    .model-row > .actions { align-self: center; align-items: center; max-width: 320px; }
    .model-row .actions button:not(.primary) { border-color: transparent; background: transparent; }
    .storage-card { background: transparent; border: 0; border-radius: 0; padding: 16px 0; gap: 8px; }
    .model-details { display: flex; flex-wrap: wrap; gap: 4px 16px; margin: 0; font-size: .8125rem; }
    .storage-card { display: flex; flex-wrap: wrap; justify-content: space-between; align-items: baseline; margin-top: 12px; }
    .storage-card h2 { font-size: .875rem; }
    .storage-card p { overflow-wrap: anywhere; }
    .check { width: auto; }
    dialog { max-width: 720px; padding: 32px; }
    dialog form > div:first-child h2 { font-size: 1.5rem; overflow-wrap: anywhere; }
    dialog .actions { border-top: 1px solid var(--border); padding-top: 20px; }
    .models-header-actions { min-width: 0; max-width: 100%; display: flex; flex-wrap: wrap; align-items: center; gap: 10px; }
    .default-model-picker { max-width: 100%; min-width: 0; display: inline-flex; align-items: center; gap: 8px; padding: 4px 12px; border: 1px solid var(--glass-rim); border-radius: 999px; background: var(--surface); font-size: .8125rem; white-space: nowrap; }
    .default-model-picker span { flex: none; max-width: 55%; white-space: normal; overflow-wrap: anywhere; }
    .models-toolbar-actions .default-model-picker select { width: auto; text-overflow: ellipsis; }
    .models-toolbar-actions { max-width: 100%; }
    .models-toolbar > .tabs { min-width: 0; }
    .default-model-picker select { min-width: 0; border: 0; background: transparent; padding: 2px 4px; min-height: 28px; font-weight: 500; max-width: 220px; }
    .external-agents-grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(min(340px, 100%), 1fr)); gap: 16px; align-items: start; }
    .external-agent-card {
        --agent-tone: #0d9488;
        display: grid;
        gap: 14px;
        min-width: 0;
        max-width: 100%;
        overflow: hidden;
        box-sizing: border-box;
        padding: 18px 20px;
        border: 1px solid var(--glass-rim);
        border-top-color: var(--glass-border-top);
        border-radius: var(--radius-card);
        background:
            radial-gradient(120% 80% at 0% 0%, color-mix(in srgb, var(--agent-tone, #0d9488) 7%, transparent), transparent 58%),
            var(--surface);
        box-shadow: var(--glass-inset-highlight);
        animation: agentCardEnter 340ms cubic-bezier(0.22, 1, 0.36, 1) both;
        animation-delay: calc(var(--stagger, 0) * 45ms);
        transition:
            transform 220ms cubic-bezier(0.22, 1, 0.36, 1),
            border-color 220ms ease,
            box-shadow 220ms ease;
    }
    .external-agent-card[data-agent='codex'] { --agent-tone: #0d9488; }
    .external-agent-card[data-agent='claude_code'] { --agent-tone: #c96442; }
    .external-agent-card[data-agent='antigravity'] { --agent-tone: #4f46e5; }
    .external-agent-card[data-agent='opencode'] { --agent-tone: #6366f1; }
    :global(:root[data-appearance='dark']) .external-agent-card,
    :global(:root[data-appearance='dark']) .external-agent-card[data-agent='codex'] { --agent-tone: #2dd4bf; }
    :global(:root[data-appearance='dark']) .external-agent-card[data-agent='claude_code'] { --agent-tone: #e88b68; }
    :global(:root[data-appearance='dark']) .external-agent-card[data-agent='antigravity'] { --agent-tone: #818cf8; }
    :global(:root[data-appearance='dark']) .external-agent-card[data-agent='opencode'] { --agent-tone: #a5b4fc; }
    @media (prefers-color-scheme: dark) {
        :global(:root:not([data-appearance='light'])) .external-agent-card,
        :global(:root:not([data-appearance='light'])) .external-agent-card[data-agent='codex'] { --agent-tone: #2dd4bf; }
        :global(:root:not([data-appearance='light'])) .external-agent-card[data-agent='claude_code'] { --agent-tone: #e88b68; }
        :global(:root:not([data-appearance='light'])) .external-agent-card[data-agent='antigravity'] { --agent-tone: #818cf8; }
        :global(:root:not([data-appearance='light'])) .external-agent-card[data-agent='opencode'] { --agent-tone: #a5b4fc; }
    }
    .external-agent-card:hover {
        transform: translateY(-2px);
        border-color: color-mix(in srgb, var(--agent-tone, #0d9488) 32%, var(--glass-rim));
        box-shadow: var(--glass-inset-highlight), 0 10px 26px -16px color-mix(in srgb, var(--agent-tone, #0d9488) 38%, transparent);
    }
    .external-agent-card-head { display: flex; align-items: center; gap: 12px; min-width: 0; max-width: 100%; }
    .agent-monogram {
        width: 40px;
        height: 40px;
        border-radius: 12px;
        display: grid;
        place-items: center;
        font-weight: 700;
        font-size: 1rem;
        background: color-mix(in srgb, var(--agent-tone, #0d9488) 14%, transparent);
        color: var(--agent-tone, #0d9488);
        border: 1px solid color-mix(in srgb, var(--agent-tone, #0d9488) 22%, transparent);
        flex: none;
        transition: transform 220ms cubic-bezier(0.22, 1, 0.36, 1);
    }
    .external-agent-card:hover .agent-monogram { transform: scale(1.04); }
    .external-agent-identity { display: grid; gap: 3px; min-width: 0; flex: 1; }
    .external-agent-title-row { display: inline-flex; align-items: center; gap: 6px; min-width: 0; }
    .external-agent-identity strong { font-size: .96875rem; letter-spacing: -.01em; }
    .external-agent-identity .version-pill {
        font-size: .72rem;
        font-family: var(--font-mono, ui-monospace, monospace);
        color: var(--muted);
        padding: 1px 7px;
        border-radius: 999px;
        background: color-mix(in srgb, var(--border) 45%, transparent);
    }
    .external-agent-identity > span { font-size: .8125rem; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .agent-status-pill { display: inline-flex; align-items: center; gap: 6px; flex: none; }
    .live-dot {
        width: 6px;
        height: 6px;
        border-radius: 999px;
        background: currentColor;
        animation: livePulse 2.4s ease-in-out infinite;
    }
    .external-quota-block { display: grid; gap: 7px; }
    .external-quota-header { display: flex; align-items: center; justify-content: space-between; gap: 8px; flex-wrap: wrap; }
    .quota-percent { font-size: .8125rem; font-weight: 600; color: var(--content); }
    .quota-buckets { display: flex; flex-wrap: wrap; gap: 4px; }
    .bucket-pill {
        font-size: .7rem;
        padding: 1px 7px;
        border-radius: 999px;
        color: var(--muted);
        background: color-mix(in srgb, var(--border) 38%, transparent);
    }
    .external-agent-usage-bar {
        height: 7px;
        border-radius: 999px;
        background: color-mix(in srgb, var(--border) 65%, transparent);
        overflow: hidden;
    }
    .external-agent-usage-bar > span {
        display: block;
        height: 100%;
        border-radius: 999px;
        background: linear-gradient(
            90deg,
            var(--quota-fill, var(--agent-tone, #0d9488)),
            color-mix(in srgb, var(--quota-fill, var(--agent-tone, #0d9488)) 76%, white)
        );
        transition: width 680ms cubic-bezier(0.22, 1, 0.36, 1);
    }
    .external-agent-install {
        display: flex;
        align-items: center;
        gap: 8px;
        min-width: 0;
        max-width: 100%;
        overflow: hidden;
        box-sizing: border-box;
        padding: 7px 10px;
        border-radius: 10px;
        border: 1px dashed var(--border);
        background: color-mix(in srgb, var(--border) 28%, transparent);
    }
    .external-agent-install code {
        flex: 1;
        min-width: 0;
        max-width: 100%;
        font-size: .75rem;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }
    .copy-pill {
        flex: none;
        min-height: 26px;
        padding: 2px 10px;
        font-size: .75rem;
        transition: background-color 180ms ease, color 180ms ease, transform 140ms ease;
    }
    .copy-pill[data-copied] {
        background: color-mix(in srgb, var(--attr-external-accent, var(--success)) 15%, transparent);
        color: var(--attr-external-accent, var(--success));
        border-color: color-mix(in srgb, var(--attr-external-accent, var(--success)) 35%, transparent);
    }
    .external-agent-footer {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 10px;
        flex-wrap: wrap;
        padding-top: 8px;
        border-top: 1px solid color-mix(in srgb, var(--border) 55%, transparent);
    }
    .external-agent-meta-pills { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; min-width: 0; }
    .external-agent-meta-pills .meta-pill {
        font-size: .75rem;
        color: var(--muted);
        padding: 2px 9px;
        border-radius: 999px;
        border: 1px solid var(--glass-rim);
        background: color-mix(in srgb, var(--border) 25%, transparent);
    }
    .external-agent-meta-pills .primary-meta {
        color: var(--content);
        font-weight: 500;
        border-color: color-mix(in srgb, var(--agent-tone, #0d9488) 28%, var(--glass-rim));
        background: color-mix(in srgb, var(--agent-tone, #0d9488) 8%, transparent);
    }
    .effort-strip {
        display: inline-flex;
        align-items: center;
        gap: 2px;
        padding: 2px;
        border-radius: 999px;
        background: color-mix(in srgb, var(--border) 32%, transparent);
    }
    .effort-chip {
        font-size: .6875rem;
        padding: 1px 6px;
        border-radius: 999px;
        color: var(--muted);
        transition: background-color 180ms ease, color 180ms ease;
    }
    .effort-chip[data-active] {
        background: var(--surface);
        color: var(--agent-tone, #0d9488);
        font-weight: 600;
        box-shadow: 0 1px 2px rgba(0, 0, 0, 0.08);
    }
    .models-toggle-btn {
        display: inline-flex;
        align-items: center;
        gap: 5px;
        padding: 3px 10px;
        min-height: 26px;
        font-size: .75rem;
        color: var(--muted);
        background: transparent;
        border: 1px solid transparent;
        border-radius: 999px;
        cursor: pointer;
        transition: background-color 180ms ease, color 180ms ease;
    }
    .models-toggle-btn:hover {
        background: color-mix(in srgb, var(--border) 40%, transparent);
        color: var(--content);
    }
    .toggle-chevron {
        display: inline-block;
        font-size: .95rem;
        line-height: 1;
        transition: transform 240ms cubic-bezier(0.22, 1, 0.36, 1);
    }
    .toggle-chevron[data-open] { transform: rotate(90deg); }
    .external-models-drawer {
        display: grid;
        grid-template-rows: 0fr;
        opacity: 0;
        transition:
            grid-template-rows 280ms cubic-bezier(0.22, 1, 0.36, 1),
            opacity 220ms ease;
    }
    .external-models-drawer[data-open] {
        grid-template-rows: 1fr;
        opacity: 1;
    }
    .external-models-drawer-inner { overflow: hidden; }
    .external-models-list {
        list-style: none;
        margin: 0;
        padding: 6px 0 0;
        display: grid;
        gap: 6px;
        max-height: 230px;
        overflow-y: auto;
    }
    .external-models-list li {
        display: grid;
        gap: 2px;
        padding: 7px 10px;
        border-radius: 10px;
        background: color-mix(in srgb, var(--border) 22%, transparent);
        border: 1px solid transparent;
    }
    .external-models-list li[data-default] {
        border-color: color-mix(in srgb, var(--agent-tone, #0d9488) 32%, transparent);
        background: color-mix(in srgb, var(--agent-tone, #0d9488) 7%, transparent);
    }
    .external-model-main { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
    .external-model-main strong { font-size: .8125rem; font-weight: 500; }
    .ctx-pill {
        font-size: .7rem;
        font-family: var(--font-mono, ui-monospace, monospace);
        color: var(--muted);
    }
    .model-efforts-summary { font-size: .72rem; color: var(--muted); }
    @keyframes agentCardEnter {
        from { opacity: 0; transform: translateY(8px); }
        to { opacity: 1; transform: translateY(0); }
    }
    @keyframes livePulse {
        0%, 100% { opacity: 1; transform: scale(1); }
        50% { opacity: 0.45; transform: scale(0.82); }
    }
    @media (max-width: 900px) {
        .model-row { grid-template-columns: minmax(0, 1fr); }
        .model-row > .actions { justify-content: flex-start; max-width: none; margin-top: 4px; }
    }
    @media (max-width: 760px) {
        .models-header { padding: 14px 18px 18px; gap: 12px; }
        .models-header h1 { font-size: 1.5rem; }
        .models-content { padding: 0 18px 32px; }
        .models-header-actions { width: 100%; }
        .default-model-picker { flex: 1 1 246px; padding-inline: 10px; }
        .default-model-picker select { flex: 1; min-height: 36px; }
        .tabs button { padding-inline: 10px; }
        .model-row { padding-block: 20px; }
        dialog { padding: 20px 16px; }
    }
</style>
