<script module lang="ts">
    import type { EngineSetupState, LocalEngine, ModelDownload } from '../lib/modelAcquisition';
    import type { V2ExecutionBackendUsageItem, V2ModelChoice } from '../lib/v2Chat';

    type Parameters = { contextTokens: number; compactThresholdTokens?: number | null; temperature: number; topP: number; topK: number; minP: number; batchSize: number; threads: number; gpuLayers: number | null; flashAttention: boolean };
    type Model = { id: string; repository?: string; runtime?: string; format?: string; minimumContextWindowTokens?: number; nativeContextTokens?: number; binaryAvailable?: boolean; installHint?: string; name?: string; displayName?: string; subtitle?: string; description?: string; tier?: string; quantization?: string; downloadBytes?: number; estimatedRuntimeBytes?: number; recommendedMemoryBytes?: number; contextWindowTokens?: number; installed: boolean; running: boolean; selected: boolean; deviceCompatible: boolean; configurationRevision: number; parameters: Parameters; download?: ModelDownload };
    type Catalog = { acquisition?: ModelDownload | null; downloads?: ModelDownload[]; engineSetup?: EngineSetupState | null; runtimes?: { id: LocalEngine; binaryAvailable: boolean; installHint?: string }[]; binaryAvailable: boolean; installHint?: string; physicalMemoryBytes?: number; recommendedModelId?: string; diskUsageBytes?: number; configurationError?: string; models: Model[] };
    type SubagentRoutingConfig = { default_subagent_model: string; fast_model: string; strong_model: string };
    type RoutingModelOption = { value: string; label: string; isLocal?: boolean };

    let cachedCatalog: Catalog | undefined;
    let cachedExternalAgentUsage: V2ExecutionBackendUsageItem[] = [];
    let cachedModelChoices: V2ModelChoice[] = [];
    let cachedRoutingConfig: SubagentRoutingConfig = { default_subagent_model: '', fast_model: '', strong_model: '' };
    let cachedRoutingOptions: RoutingModelOption[] = [];
</script>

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
    import { api as unscopedApi, errorMessage, type LlmModelConfig, type ModelsConfigResponse } from '../lib/api';
    import { pushToast } from '../lib/toast';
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
        type EngineStatus, type ModelCandidate,
        type ModelPlan, type ModelSource
    } from '../lib/modelAcquisition';
    import { localModelEditorSnapshot } from '../lib/localModelEditor';
    import { copyTextToClipboard } from '../lib/clipboard';
    import { getV2ExecutionBackendsUsage, listV2ModelChoices } from '../lib/v2Chat';
    import { readWebPreferences, writeWebPreferences, type ExternalAgentDefault } from '../lib/webPreferences';
    const MAX_VISIBLE_EXTERNAL_MODELS = 60;
    let confirmation: ConfirmationHandle;
    let externalAgentUsage = $state<V2ExecutionBackendUsageItem[]>(cachedExternalAgentUsage);
    let externalAgentUsageLoading = $state(false);
    let externalAgentError = $state('');
    let copiedInstallId = $state<string | null>(null);
    let expandedExternalAgentIds = $state<Record<string, boolean>>({});
    let externalAgentDefaults = $state<Record<string, ExternalAgentDefault>>(readWebPreferences().externalAgentDefaults ?? {});
    let externalModelSearch = $state<Record<string, string>>({});
    function toggleExternalAgentModels(agentId: string) {
        expandedExternalAgentIds = {
            ...expandedExternalAgentIds,
            [agentId]: !expandedExternalAgentIds[agentId],
        };
    }
    function selectExternalAgentEffort(agentId: string, level: string) {
        const current = externalAgentDefaults[agentId] ?? {};
        const next: Record<string, ExternalAgentDefault> = {
            ...externalAgentDefaults,
            [agentId]: { ...current, reasoningEffort: level },
        };
        externalAgentDefaults = next;
        writeWebPreferences({ externalAgentDefaults: next });
    }
    function selectExternalAgentModel(agentId: string, modelId: string) {
        const current = externalAgentDefaults[agentId] ?? {};
        const next: Record<string, ExternalAgentDefault> = {
            ...externalAgentDefaults,
            [agentId]: { ...current, modelId },
        };
        externalAgentDefaults = next;
        writeWebPreferences({ externalAgentDefaults: next });
    }
    function filterExternalModels<T extends { id: string; display_name: string }>(models: T[], query: string): T[] {
        const q = query.trim().toLowerCase();
        if (!q) return models;
        return models.filter(m => m.id.toLowerCase().includes(q) || m.display_name.toLowerCase().includes(q));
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
    function shortBucketGroupPrefix(group?: string | null): string {
        const raw = (group ?? '').trim();
        if (!raw) return '';
        const lower = raw.toLowerCase();
        if (lower.includes('gemini')) return 'Gemini';
        if (lower.includes('claude')) return 'Claude';
        if (lower.includes('gpt') || lower.includes('openai')) return 'GPT';
        const firstWord = raw.split(/\s+/)[0] ?? raw;
        return firstWord.length > 14 ? firstWord.slice(0, 14) : firstWord;
    }
    function formatQuotaBucketLabel(
        bucket: { group?: string | null; window: string; remaining_percent: number },
        hasMultipleGroups: boolean,
    ): string {
        const prefix = hasMultipleGroups ? shortBucketGroupPrefix(bucket.group) : '';
        if (prefix) return `${prefix} · ${bucket.window} ${bucket.remaining_percent}%`;
        return `${bucket.window} · ${bucket.remaining_percent}%`;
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
    let modelChoices = $state<V2ModelChoice[]>(cachedModelChoices);
    let defaultModelSaving = $state(false);
    let defaultModelError = $state('');
    const activeDefaultModel = $derived(modelChoices.find(m => m.selected));
    let routingConfig = $state<SubagentRoutingConfig>({ ...cachedRoutingConfig });
    let routingOptions = $state<RoutingModelOption[]>(cachedRoutingOptions);
    let routingSaving = $state(false);
    let routingError = $state('');
    let routingSaved = $state(false);
    let routingSavedTimer: ReturnType<typeof setTimeout> | undefined;
    let routingSectionOpen = $state(
        Boolean(cachedRoutingConfig.default_subagent_model || cachedRoutingConfig.fast_model || cachedRoutingConfig.strong_model),
    );
    let routingSectionToggledByUser = false;
    const configuredRoutingCount = $derived(
        Number(Boolean(routingConfig.default_subagent_model))
        + Number(Boolean(routingConfig.fast_model))
        + Number(Boolean(routingConfig.strong_model)),
    );
    function extractRoutingConfig(llm: LlmModelConfig | null | undefined): SubagentRoutingConfig {
        return {
            default_subagent_model: String(llm?.default_subagent_model ?? llm?.defaultSubagentModel ?? '').trim(),
            fast_model: String(llm?.fast_model ?? llm?.fastModel ?? '').trim(),
            strong_model: String(llm?.strong_model ?? llm?.strongModel ?? '').trim(),
        };
    }
    function buildRoutingModelOptions(
        profiles: unknown[] | undefined,
        localModels: Array<{ id?: string; displayName?: string; name?: string; running?: boolean }> | undefined,
    ): RoutingModelOption[] {
        const options: RoutingModelOption[] = [];
        const seen = new Set<string>();
        const pushOption = (value: string, label: string, isLocal = false) => {
            if (!value || seen.has(value)) return;
            seen.add(value);
            options.push({ value, label, ...(isLocal ? { isLocal: true } : {}) });
        };
        for (const raw of profiles ?? []) {
            if (!raw || typeof raw !== 'object') continue;
            const p = raw as {
                id?: string;
                connectionId?: string | null;
                displayName?: string;
                display_name?: string;
                modelName?: string;
                model_name?: string;
                enabled?: boolean;
                capabilities?: string[];
                endpoint?: { id?: string; name?: string; enabled?: boolean };
            };
            if (p.enabled === false || p.endpoint?.enabled === false) continue;
            if (Array.isArray(p.capabilities) && p.capabilities.length > 0 && !p.capabilities.includes('chat')) continue;
            const epId = String(p.endpoint?.id || p.connectionId || '').trim();
            const modelName = String(p.modelName || p.model_name || '').trim();
            const rawId = String(p.id || '').trim();
            const value = epId && rawId.startsWith(`${epId}:`) ? rawId : (epId && modelName ? `${epId}:${modelName}` : rawId);
            if (!value) continue;
            const displayName = String(p.displayName || p.display_name || modelName || value).trim();
            const epLabel = String(p.endpoint?.name || epId || '').trim();
            const label = epLabel && !displayName.includes(epLabel) ? `${displayName} · ${epLabel}` : displayName;
            pushOption(value, label);
        }
        for (const m of localModels ?? []) {
            if (!m.id || m.running !== true) continue;
            const value = m.id.startsWith('local:') ? m.id : `local:${m.id}`;
            const title = m.displayName || cleanModelName(m.name || m.id);
            pushOption(value, title, true);
        }
        return options;
    }
    async function loadSubagentRoutingConfig() {
        const [profilesRes, localRes] = await Promise.allSettled([
            api<ModelsConfigResponse>('/api/model-profiles'),
            api<{ models?: Array<{ id?: string; displayName?: string; name?: string; running?: boolean }> }>('/api/local-models'),
        ]);
        if (disposed) return;
        const profilesPayload = profilesRes.status === 'fulfilled' ? profilesRes.value : undefined;
        const localModels = localRes.status === 'fulfilled' ? localRes.value.models : catalog?.models;
        const nextOptions = buildRoutingModelOptions(profilesPayload?.profiles, localModels);
        routingOptions = nextOptions;
        cachedRoutingOptions = nextOptions;
        if (profilesPayload?.llm) {
            const nextConfig = extractRoutingConfig(profilesPayload.llm);
            routingConfig = nextConfig;
            cachedRoutingConfig = { ...nextConfig };
            if (!routingSectionToggledByUser && (nextConfig.default_subagent_model || nextConfig.fast_model || nextConfig.strong_model)) {
                routingSectionOpen = true;
            }
        }
    }
    async function updateRoutingSlot(field: keyof SubagentRoutingConfig, value: string) {
        if (routingSaving) return;
        const previous: SubagentRoutingConfig = { ...routingConfig };
        const next: SubagentRoutingConfig = { ...routingConfig, [field]: value.trim() };
        routingConfig = next;
        routingSaving = true;
        routingError = '';
        routingSaved = false;
        clearTimeout(routingSavedTimer);
        try {
            const res = await api<ModelsConfigResponse>('/api/models/config', {
                method: 'POST',
                body: JSON.stringify({
                    default_subagent_model: next.default_subagent_model || null,
                    fast_model: next.fast_model || null,
                    strong_model: next.strong_model || null,
                }),
            });
            if (disposed) return;
            const confirmed = res?.llm ? extractRoutingConfig(res.llm) : next;
            routingConfig = confirmed;
            cachedRoutingConfig = { ...confirmed };
            routingSaved = true;
            routingSavedTimer = setTimeout(() => {
                if (!disposed) routingSaved = false;
            }, 2200);
        } catch (cause) {
            if (!disposed) {
                routingConfig = previous;
                const msg = errorMessage(cause) || t($locale, 'models.routingSaveFailed');
                routingError = msg;
                pushToast(msg, 'error');
            }
        } finally {
            if (!disposed) routingSaving = false;
        }
    }
    function routingOptionsWithFallback(currentValue: string): RoutingModelOption[] {
        if (!currentValue || routingOptions.some(opt => opt.value === currentValue)) {
            return routingOptions;
        }
        return [{ value: currentValue, label: currentValue }, ...routingOptions];
    }
    async function loadModelChoices() {
        try {
            const next = await listV2ModelChoices();
            if (!disposed) {
                modelChoices = next;
                cachedModelChoices = next;
            }
        } catch { /* Non-fatal when offline. */ }
    }
    async function startAndSelectLocalModel(id: string, isRunning: boolean) {
        const base = `/api/local-models/${encodeURIComponent(id)}`;
        if (!isRunning) await api(`${base}/start`, { method: 'POST', body: JSON.stringify({ stopOthers: true }) });
        if (!disposed) await api(`${base}/select`, { method: 'POST', body: JSON.stringify({ waitReady: true }) });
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
                    } catch { /* Fall through to start if status cannot be determined. */ }
                }
                await startAndSelectLocalModel(choice.id, localRunning);
                window.dispatchEvent(new CustomEvent('nola:local-model-changed'));
            } else {
                await api('/api/models/config', {
                    method: 'POST',
                    body: JSON.stringify({ connection_id: choice.endpointId || 'default', model: choice.modelName || choice.id }),
                });
            }
            await loadModelChoices();
            if (tab === 'local') void refresh();
            window.dispatchEvent(new CustomEvent('nola:models-updated'));
        } catch (cause) {
            if (selectEl) selectEl.value = activeDefaultModel?.id ?? '';
            if (!disposed) defaultModelError = errorMessage(cause) || t($locale, 'models.reloadFailed');
        } finally {
            defaultModelSaving = false;
        }
    }
    async function loadExternalAgentUsage(force = false) {
        if (externalAgentUsageLoading) return;
        externalAgentUsageLoading = true;
        externalAgentError = '';
        try {
            const next = await getV2ExecutionBackendsUsage(force);
            if (!disposed) {
                externalAgentUsage = next;
                cachedExternalAgentUsage = next;
            }
        } catch (cause) {
            if (!disposed) {
                externalAgentError = errorMessage(cause) || t($locale, 'models.reloadFailed');
            }
        } finally {
            externalAgentUsageLoading = false;
        }
    }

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
    let catalog = $state<Catalog | undefined>(cachedCatalog);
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

    const DOWNLOAD_PHASE_KEYS: Partial<Record<ModelDownload['status'], string>> = {
        queued: 'local.queued', verifying: 'local.verifying', cancelling: 'local.cancelling',
    };
    const downloadPhaseText = (status: ModelDownload['status']) =>
        t($locale, DOWNLOAD_PHASE_KEYS[status] ?? 'local.downloading');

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
            recordDownloadSpeeds(result.downloads ?? (result.acquisition ? [result.acquisition] : []));
            catalog = result;
            cachedCatalog = result;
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

    async function withDownloadAction(key: string, fn: () => Promise<void>) {
        if (!key || downloadActionBusy[key]) return;
        downloadActionBusy = { ...downloadActionBusy, [key]: true };
        downloadActionError = '';
        try {
            await fn();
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

    function cancelDownload(downloadId: string) {
        return withDownloadAction(downloadId, async () => {
            const res = await api<{ job?: ModelDownload }>('/api/local-models/cancel', {
                method: 'POST',
                body: JSON.stringify({ id: downloadId }),
            });
            if (!disposed && res?.job) trackDownload(res.job);
            else if (!disposed) void refresh();
        });
    }

    function retryFailedDownload(dl: ModelDownload) {
        return withDownloadAction(downloadTaskKey(dl), async () => {
            let planReq =
                savedDownloadPlans.get(dl.id) ??
                (dl.downloadId ? savedDownloadPlans.get(dl.downloadId) : undefined) ??
                savedDownloadPlans.get(dl.repository.toLowerCase()) ??
                (dl.plan ? { engine: dl.engine, source: dl.source, repository: dl.repository, plan: dl.plan } : undefined);
            if (!planReq) {
                const dlEngine = dl.engine || engine;
                const dlSource = dl.source || source;
                const searchRes = await api<{ candidates?: ModelCandidate[] }>('/api/local-models/search', {
                    method: 'POST',
                    body: JSON.stringify({ engine: dlEngine, source: dlSource, query: dl.repository }),
                });
                const candidates = searchRes?.candidates ?? [];
                const matched = candidates.find(c => c.repository.toLowerCase() === dl.repository.toLowerCase()) ?? candidates[0];
                if (!matched?.plan) throw new Error(t($locale, 'local.noMatches', { engine: engineName(dlEngine) }));
                planReq = { engine: dlEngine, source: dlSource, repository: matched.repository, plan: matched.plan };
            }
            const result = await api<{ job: ModelDownload }>('/api/local-models/install-plan', {
                method: 'POST',
                body: JSON.stringify(planReq),
            });
            if (!disposed && result?.job) trackDownload(result.job, planReq);
        });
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
        void loadSubagentRoutingConfig();
        const onModelsUpdated = () => {
            void loadModelChoices();
            void loadSubagentRoutingConfig();
        };
        const onPrefsChanged = () => {
            externalAgentDefaults = readWebPreferences().externalAgentDefaults ?? {};
        };
        window.addEventListener('nola:models-updated', onModelsUpdated);
        window.addEventListener('nola:local-model-changed', onModelsUpdated);
        window.addEventListener('nola:preferences-changed', onPrefsChanged);
        return () => {
            window.removeEventListener('nola:models-updated', onModelsUpdated);
            window.removeEventListener('nola:local-model-changed', onModelsUpdated);
            window.removeEventListener('nola:preferences-changed', onPrefsChanged);
            disposed = true; clearTimeout(timer); clearTimeout(routingSavedTimer); catalogReads.cancel();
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
        return changeModel(model, () => startAndSelectLocalModel(model.id, model.running));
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
    {#if tab !== 'external'}
    <details
        class="card subagent-routing-card"
        open={routingSectionOpen}
        ontoggle={e => {
            const nextOpen = e.currentTarget.open;
            if (nextOpen !== routingSectionOpen) {
                routingSectionOpen = nextOpen;
                routingSectionToggledByUser = true;
            }
        }}
    >
        <summary class="subagent-routing-summary">
            <span class="subagent-routing-heading">
                <strong>{t($locale, 'models.subagentRoutingTitle')}</strong>
                {#if configuredRoutingCount > 0}
                    <span class="routing-count-pill tabular">{t($locale, 'models.routingConfiguredCount', { count: configuredRoutingCount })}</span>
                {/if}
            </span>
            <span class="subagent-routing-status">
                {#if routingSaving}
                    <span class="muted" role="status">{t($locale, 'models.saving')}</span>
                {:else if routingSaved}
                    <span class="routing-saved-pill" role="status">{t($locale, 'models.routingSaved')}</span>
                {/if}
                <span class="routing-chevron" aria-hidden="true">›</span>
            </span>
        </summary>
        <div class="subagent-routing-body">
            <p class="muted subagent-routing-subtitle">{t($locale, 'models.subagentRoutingSubtitle')}</p>
            {#if routingError}
                <div class="notice error" role="alert">{routingError}</div>
            {/if}
            <div class="subagent-routing-grid">
                <label class="routing-field">
                    <span class="routing-field-label">{t($locale, 'models.defaultSubagentModel')}</span>
                    <select
                        value={routingConfig.default_subagent_model}
                        disabled={routingSaving}
                        onchange={e => void updateRoutingSlot('default_subagent_model', e.currentTarget.value)}
                    >
                        <option value="">{t($locale, 'models.routingInheritAuto')}</option>
                        {#each routingOptionsWithFallback(routingConfig.default_subagent_model) as opt (opt.value)}
                            <option value={opt.value}>{opt.isLocal ? `${opt.label} · ${t($locale, 'models.local')}` : opt.label}</option>
                        {/each}
                    </select>
                    <small class="muted">{t($locale, 'models.defaultSubagentModelHint')}</small>
                </label>
                <label class="routing-field">
                    <span class="routing-field-label">{t($locale, 'models.fastModel')}</span>
                    <select
                        value={routingConfig.fast_model}
                        disabled={routingSaving}
                        onchange={e => void updateRoutingSlot('fast_model', e.currentTarget.value)}
                    >
                        <option value="">{t($locale, 'models.routingInheritAuto')}</option>
                        {#each routingOptionsWithFallback(routingConfig.fast_model) as opt (opt.value)}
                            <option value={opt.value}>{opt.isLocal ? `${opt.label} · ${t($locale, 'models.local')}` : opt.label}</option>
                        {/each}
                    </select>
                    <small class="muted">{t($locale, 'models.fastModelHint')}</small>
                </label>
                <label class="routing-field">
                    <span class="routing-field-label">{t($locale, 'models.strongModel')}</span>
                    <select
                        value={routingConfig.strong_model}
                        disabled={routingSaving}
                        onchange={e => void updateRoutingSlot('strong_model', e.currentTarget.value)}
                    >
                        <option value="">{t($locale, 'models.routingInheritAuto')}</option>
                        {#each routingOptionsWithFallback(routingConfig.strong_model) as opt (opt.value)}
                            <option value={opt.value}>{opt.isLocal ? `${opt.label} · ${t($locale, 'models.local')}` : opt.label}</option>
                        {/each}
                    </select>
                    <small class="muted">{t($locale, 'models.strongModelHint')}</small>
                </label>
            </div>
        </div>
    </details>
    {/if}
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
        {#if externalAgentUsageLoading && externalAgentUsage.length === 0}
            <div class="card empty" role="status" aria-live="polite">
                <span class="muted">{t($locale, 'models.loading')}</span>
            </div>
        {:else}
        <section class="external-agents-grid" aria-label={t($locale, 'chatInspector.attributionExternalAgent')}>
            {#each (externalAgentUsage.length > 0 ? externalAgentUsage : [
                { id: 'codex', display_name: 'Codex', available: false, models: [], usage_quota: null },
                { id: 'claude_code', display_name: 'Claude Code', available: false, models: [], usage_quota: null },
                { id: 'antigravity', display_name: 'Antigravity', available: false, models: [], usage_quota: null },
                { id: 'opencode', display_name: 'OpenCode', available: false, models: [], usage_quota: null },
            ]) as item, idx (item.id)}
                    {@const savedDefault = externalAgentDefaults[item.id]}
                    {@const activeModelId = savedDefault?.modelId || item.default_model_id || ''}
                    {@const activeModel = item.models?.find(m => m.id === activeModelId) ?? item.models?.find(m => m.is_default)}
                    {@const efforts = activeModel?.reasoning_efforts ?? item.models?.[0]?.reasoning_efforts ?? []}
                    {@const activeEffort = savedDefault?.reasoningEffort || item.default_reasoning_effort || activeModel?.default_reasoning_effort || ''}
                    {@const isExpanded = !!expandedExternalAgentIds[item.id]}
                    {@const allItemModels = item.models ?? []}
                    {@const modelQuery = externalModelSearch[item.id] ?? ''}
                    {@const filteredModels = allItemModels.length > 8 ? filterExternalModels(allItemModels, modelQuery) : allItemModels}
                    {@const visibleExternalModels = filteredModels.slice(0, MAX_VISIBLE_EXTERNAL_MODELS)}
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
                                        {@const visibleBuckets = item.usage_quota.buckets.slice(0, 4)}
                                        {@const hasMultipleGroups = new Set(visibleBuckets.map(b => (b.group ?? '').trim()).filter(Boolean)).size > 1}
                                        <div class="quota-buckets">
                                            {#each visibleBuckets as bucket (bucket.id)}
                                                <span class="bucket-pill tabular">{formatQuotaBucketLabel(bucket, hasMultipleGroups)}</span>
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
                                    {#if activeModel?.display_name || activeModelId}
                                        <span class="meta-pill primary-meta">{activeModel?.display_name || activeModelId}</span>
                                    {/if}
                                    {#if efforts.length > 0}
                                        <div class="effort-strip" role="group" aria-label={t($locale, 'remote.execution.reasoning')}>
                                            {#each efforts as level (level)}
                                                {@const isEffortActive = Boolean(activeEffort && level.toLowerCase() === activeEffort.toLowerCase())}
                                                <button
                                                    type="button"
                                                    class="effort-chip"
                                                    aria-pressed={isEffortActive}
                                                    data-active={isEffortActive || undefined}
                                                    onclick={() => selectExternalAgentEffort(item.id, level)}
                                                >{level}</button>
                                            {/each}
                                        </div>
                                    {/if}
                                </div>
                                {#if allItemModels.length > 0}
                                    <button
                                        type="button"
                                        class="models-toggle-btn"
                                        aria-expanded={isExpanded}
                                        onclick={() => toggleExternalAgentModels(item.id)}
                                    >
                                        <span>{t($locale, 'models.title')} · {allItemModels.length}</span>
                                        <span class="toggle-chevron" data-open={isExpanded || undefined} aria-hidden="true">›</span>
                                    </button>
                                {/if}
                            </div>

                            {#if allItemModels.length > 0}
                                <div class="external-models-drawer" data-open={isExpanded || undefined}>
                                    <div class="external-models-drawer-inner">
                                        {#if allItemModels.length > 8}
                                            <div class="external-models-search">
                                                <input
                                                    type="search"
                                                    class="external-models-search-input"
                                                    value={modelQuery}
                                                    oninput={e => { externalModelSearch = { ...externalModelSearch, [item.id]: e.currentTarget.value }; }}
                                                    placeholder={t($locale, 'models.searchPlaceholder')}
                                                    aria-label={t($locale, 'models.searchPlaceholder')}
                                                />
                                            </div>
                                        {/if}
                                        <ul class="external-models-list">
                                            {#each visibleExternalModels as modelItem (modelItem.id)}
                                                {@const isModelSelected = activeModelId ? modelItem.id === activeModelId : Boolean(modelItem.is_default)}
                                                <li data-default={isModelSelected || undefined}>
                                                    <button
                                                        type="button"
                                                        class="external-model-btn"
                                                        aria-pressed={isModelSelected}
                                                        data-selected={isModelSelected || undefined}
                                                        onclick={() => selectExternalAgentModel(item.id, modelItem.id)}
                                                    >
                                                        <div class="external-model-main">
                                                            <span class="external-model-title">
                                                                {#if isModelSelected}<span class="external-model-check" aria-hidden="true">✓</span>{/if}
                                                                <strong>{modelItem.display_name}</strong>
                                                            </span>
                                                            {#if formatContextK(modelItem.context_window)}
                                                                <span class="ctx-pill tabular">{formatContextK(modelItem.context_window)}</span>
                                                            {/if}
                                                        </div>
                                                        {#if modelItem.reasoning_efforts?.length}
                                                            <span class="model-efforts-summary">{modelItem.reasoning_efforts.join(' · ')}</span>
                                                        {/if}
                                                    </button>
                                                </li>
                                            {/each}
                                        </ul>
                                        {#if filteredModels.length > MAX_VISIBLE_EXTERNAL_MODELS}
                                            <p class="external-models-count muted tabular">
                                                {t($locale, 'models.searchShowing', { shown: visibleExternalModels.length, total: filteredModels.length })}
                                            </p>
                                        {/if}
                                    </div>
                                </div>
                            {/if}
                        {/if}
                    </article>
                {/each}
        </section>
        {/if}
    </div>
</div>
<dialog use:ownDialog use:dialogBackdropDismiss={() => { if (!busy) void closeEditor(); }} bind:this={dialog} oncancel={closeEditor} aria-label={t($locale, 'models.configureTitle', { name: editing?.displayName || editing?.name || editing?.id || '' })}>
    {#if draft && editing}
        <form onsubmit={save} aria-busy={!!busy}>
            <div><h2>{editing.displayName || editing.name || editing.id}</h2><p class="muted">{t($locale, 'models.nextStart')}</p></div>
            {#if editorError}<div class="notice error" role="alert">{modelValidationText($locale, editorError)} <button type="button" onclick={reloadEditor} disabled={!!busy}>{t($locale, 'models.reload')}</button></div>{/if}
            <div class="fields">
                {#each numericFields.filter(field => field.key === 'contextTokens') as field}
                    {@const maxCtx = editing.nativeContextTokens || editing.contextWindowTokens || field.max}
                    {@const minCtx = Math.min(editing.minimumContextWindowTokens ?? field.min, maxCtx)}
                    <label>{t($locale, field.label)}<input type="number" bind:value={draft[field.key]} min={minCtx} max={maxCtx} step={field.step} disabled={!!busy} required /></label>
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
    .models-toolbar-actions,
    .models-header-actions { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; min-width: 0; max-width: 100%; }
    .models-toolbar > .tabs { border-radius: 10px; padding: 3px; gap: 2px; }
    .models-toolbar > .tabs button { border-radius: 8px; min-height: 30px; padding-inline: 14px; font-size: 13px; }
    .models-toolbar-actions :is(button, a.button),
    .models-header-actions :is(button, a.button) { border-radius: 8px; min-height: 32px; padding: 0 13px; font-size: 13px; }
    #panel-api :global(.profile-settings) { margin-block: 0 20px; }
    #panel-api :global(.empty-catalog-card) {
        background: var(--surface);
        border: 1px solid var(--hairline);
        border-radius: 14px;
        padding: 20px 22px;
        text-align: start;
        display: flex;
        align-items: flex-start;
        gap: 16px;
    }
    :global(:root[data-appearance='dark']) #panel-api :global(.empty-catalog-card) {
        box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.055);
    }
    @media (prefers-color-scheme: dark) {
        :global(:root:not([data-appearance='light'])) #panel-api :global(.empty-catalog-card) {
            box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.055);
        }
    }
    #panel-api :global(.empty-catalog) {
        max-width: 58ch;
        margin: 0;
        font-size: 13px;
        line-height: 1.55;
        color: var(--muted);
        text-align: start;
    }
    #panel-api :global(.integrations) {
        border-top: 1px solid var(--hairline);
        padding-top: 18px;
        display: grid;
        gap: 10px;
    }
    #panel-api :global(.integrations > h3) {
        font-size: 13px;
        font-weight: 600;
        letter-spacing: 0.01em;
        color: var(--muted);
        margin: 0 0 4px;
    }
    #panel-api :global(.integrations details) {
        border: 1px solid var(--hairline);
        border-radius: 14px;
        background: var(--surface);
        padding: 2px 16px;
        transition: background-color var(--motion-fast) ease, border-color var(--motion-fast) ease;
    }
    :global(:root[data-appearance='dark']) #panel-api :global(.integrations details) {
        box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.05);
    }
    @media (prefers-color-scheme: dark) {
        :global(:root:not([data-appearance='light'])) #panel-api :global(.integrations details) {
            box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.05);
        }
    }
    @media (hover: hover) {
        #panel-api :global(.integrations details:not([open]):hover) {
            background: var(--surface-elevated);
            border-color: color-mix(in srgb, var(--content) 16%, transparent);
        }
        #panel-api :global(.integrations details:not([open]):hover > summary::after) {
            transform: translateX(2px);
            color: var(--content);
        }
    }
    #panel-api :global(.integrations details > summary) {
        padding: 12px 0;
        min-height: 44px;
        font-size: 0.9rem;
        font-weight: 550;
        color: var(--content);
    }
    #panel-api :global(.integrations details > summary::after) {
        transition: transform 180ms var(--motion-spring), color var(--motion-fast) ease;
    }
    #panel-api :global(.integrations details[open] > summary::after) {
        transform: rotate(90deg);
    }
    .installed-section { display: grid; gap: 12px; margin-bottom: 20px; padding-bottom: 16px; border-bottom: 1px solid var(--border); }
    .active-downloads-strip { display: grid; gap: 10px; margin-bottom: 18px; }
    .downloads-list { display: grid; gap: 10px; }
    .download-task-card { display: grid; gap: 8px; padding: 14px 18px; border: 1px solid var(--glass-rim); border-radius: var(--radius-card); background: var(--surface); }
    .download-task-head,
    .download-task-metrics { display: flex; align-items: center; justify-content: space-between; gap: 12px; flex-wrap: wrap; }
    .download-task-metrics { font-size: .8125rem; }
    .download-task-title { display: flex; align-items: baseline; gap: 8px; flex-wrap: wrap; min-width: 0; }
    .download-task-title strong { font-size: .9375rem; }
    .download-task-actions { display: flex; align-items: center; gap: 8px; }
    .download-task-card progress { width: 100%; height: 6px; }
    .section-heading { display: flex; align-items: baseline; justify-content: space-between; gap: 12px; }
    .section-heading h2 { font-size: 13px; font-weight: 600; letter-spacing: 0.01em; color: var(--muted); margin: 0; }
    .model-title { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
    .model-title h3 { font-size: .9375rem; font-weight: 600; margin: 0; }
    .status-pill { font-size: .75rem; padding: 2px 10px; border: 1px solid var(--glass-rim); border-radius: 999px; background: var(--glass-track-bg); color: var(--muted); box-shadow: inset 0 1px 0 var(--glass-specular-top); }
    .status-pill[data-running] { background: var(--attr-external-bg); border-color: var(--attr-external-border); color: var(--attr-external-accent); font-weight: 600; }
    .tabular { font-variant-numeric: tabular-nums; }
    .models { display: grid; gap: 12px; }
    .model-row {
        display: grid; grid-template-columns: minmax(0, 1fr) auto; column-gap: 20px; row-gap: 6px; padding: 16px 20px;
        border: 1px solid var(--glass-rim); border-top-color: var(--glass-border-top); border-bottom-color: var(--glass-border-bottom);
        border-radius: var(--radius-card); background: var(--surface); box-shadow: var(--glass-inset-highlight); min-width: 0;
        transition: border-color var(--motion-base) var(--motion-spring), box-shadow var(--motion-base) var(--motion-spring);
    }
    .model-info { display: grid; gap: 6px; min-width: 0; overflow-wrap: anywhere; }
    .model-row > .actions { align-self: center; align-items: center; max-width: 320px; }
    .model-row .actions :is(button, a.button),
    .download-task-actions button { border-radius: 8px; }
    .model-row .actions button:not(.primary):not(.danger) {
        border: 1px solid var(--border);
        background: var(--control-bg);
        border-radius: 8px;
    }
    .model-row .actions button:not(.primary):not(.danger):hover:not(:disabled) {
        background: var(--control-hover-bg);
    }
    .model-details { display: flex; flex-wrap: wrap; gap: 4px 16px; margin: 0; font-size: .8125rem; }
    .storage-card { display: flex; flex-wrap: wrap; justify-content: space-between; align-items: baseline; margin-top: 12px; background: transparent; border: 0; border-radius: 0; padding: 16px 0; gap: 8px; }
    .storage-card h2 { font-size: .875rem; }
    .storage-card p { overflow-wrap: anywhere; }
    .check { width: auto; }
    dialog { max-width: 720px; padding: 32px; }
    dialog form > div:first-child h2 { font-size: 1.5rem; overflow-wrap: anywhere; }
    dialog .actions { border-top: 1px solid var(--border); padding-top: 20px; }
    .default-model-picker { max-width: 100%; min-width: 0; display: inline-flex; align-items: center; gap: 8px; padding: 2px 10px; min-height: 32px; border: 1px solid var(--glass-rim); border-radius: 8px; background: var(--surface); font-size: .8125rem; white-space: nowrap; }
    .default-model-picker span { flex: none; max-width: 55%; white-space: normal; overflow-wrap: anywhere; }
    .models-toolbar > .tabs { min-width: 0; }
    .default-model-picker select { width: auto; text-overflow: ellipsis; min-width: 0; border: 0; background-color: transparent; padding: 2px 4px; padding-inline-end: 24px; min-height: 28px; font-weight: 500; max-width: 220px; }
    .subagent-routing-card {
        background: var(--surface);
        border: 1px solid var(--hairline);
        border-radius: 14px;
        padding: 10px 16px;
        gap: 0;
        transition: background-color var(--motion-fast) ease, border-color var(--motion-fast) ease;
    }
    :global(:root[data-appearance='dark']) .subagent-routing-card {
        box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.05);
    }
    @media (prefers-color-scheme: dark) {
        :global(:root:not([data-appearance='light'])) .subagent-routing-card {
            box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.05);
        }
    }
    @media (hover: hover) {
        .subagent-routing-card:not([open]):hover {
            background: var(--surface-elevated);
            border-color: color-mix(in srgb, var(--content) 16%, transparent);
        }
        .subagent-routing-card:not([open]):hover .routing-chevron {
            transform: translateX(2px);
            color: var(--content);
        }
    }
    .subagent-routing-summary {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 12px;
        list-style: none;
        padding-block: 4px;
        min-height: 32px;
        color: var(--content);
        user-select: none;
    }
    .subagent-routing-summary::-webkit-details-marker { display: none; }
    .subagent-routing-heading {
        display: inline-flex;
        align-items: center;
        flex-wrap: wrap;
        gap: 8px;
        min-width: 0;
    }
    .subagent-routing-heading strong {
        font-size: .9rem;
        font-weight: 550;
        color: var(--content);
    }
    .routing-count-pill {
        font-size: .75rem;
        font-weight: 500;
        padding: 1px 9px;
        border-radius: 999px;
        background: var(--accent-subtle);
        border: 1px solid var(--hairline);
        color: var(--muted);
    }
    .subagent-routing-status {
        display: inline-flex;
        align-items: center;
        gap: 8px;
        flex: none;
        font-size: .8125rem;
    }
    .routing-saved-pill {
        font-size: .75rem;
        font-weight: 500;
        color: var(--success);
    }
    .routing-chevron {
        display: inline-block;
        font-size: 1rem;
        line-height: 1;
        color: var(--muted);
        transition: transform 180ms var(--motion-spring), color var(--motion-fast) ease;
    }
    .subagent-routing-card[open] .routing-chevron { transform: rotate(90deg); }
    .subagent-routing-body {
        display: grid;
        gap: 14px;
        padding-top: 12px;
        margin-top: 10px;
        border-top: 1px solid var(--border);
    }
    .subagent-routing-subtitle {
        margin: 0;
        font-size: .84375rem;
        line-height: 1.45;
    }
    .subagent-routing-grid {
        display: grid;
        grid-template-columns: repeat(3, minmax(0, 1fr));
        gap: 14px;
    }
    .routing-field {
        display: grid;
        align-content: start;
        gap: 6px;
        min-width: 0;
    }
    .routing-field-label {
        font-size: .84375rem;
        font-weight: 500;
        color: var(--content);
    }
    .routing-field select {
        width: 100%;
        min-width: 0;
        background-color: var(--input-bg);
        border: 1px solid var(--border);
        color: var(--content);
    }
    .routing-field small {
        font-size: .78125rem;
        line-height: 1.4;
    }
    .external-agents-grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(min(340px, 100%), 1fr)); gap: 16px; align-items: stretch; }
    .external-agent-card {
        --agent-tone: #0d9488;
        display: flex; flex-direction: column; gap: 14px; min-width: 0; max-width: 100%; overflow: hidden; box-sizing: border-box;
        padding: 18px 20px; border: 1px solid var(--glass-rim); border-top-color: var(--glass-border-top); border-radius: var(--radius-card);
        background: radial-gradient(120% 80% at 0% 0%, color-mix(in srgb, var(--agent-tone, #0d9488) 7%, transparent), transparent 58%), var(--surface);
        box-shadow: var(--glass-inset-highlight);
        animation: agentCardEnter 340ms cubic-bezier(0.22, 1, 0.36, 1) both; animation-delay: calc(var(--stagger, 0) * 45ms);
        transition: transform 220ms cubic-bezier(0.22, 1, 0.36, 1), border-color 220ms ease, box-shadow 220ms ease;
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
        width: 40px; height: 40px; border-radius: 12px; display: grid; place-items: center; font-weight: 700; font-size: 1rem; flex: none;
        background: color-mix(in srgb, var(--agent-tone, #0d9488) 14%, transparent); color: var(--agent-tone, #0d9488);
        border: 1px solid color-mix(in srgb, var(--agent-tone, #0d9488) 22%, transparent);
        transition: transform 220ms cubic-bezier(0.22, 1, 0.36, 1);
    }
    .external-agent-card:hover .agent-monogram { transform: scale(1.04); }
    .external-agent-identity { display: grid; gap: 3px; min-width: 0; flex: 1; }
    .external-agent-title-row { display: flex; align-items: baseline; flex-wrap: nowrap; gap: 6px; min-width: 0; }
    .external-agent-identity strong { font-size: .96875rem; letter-spacing: -.01em; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; min-width: 0; }
    .external-agent-identity .version-pill { flex: none; white-space: nowrap; font-size: .72rem; font-family: var(--font-mono, ui-monospace, monospace); color: var(--muted); padding: 1px 7px; border-radius: 999px; background: color-mix(in srgb, var(--border) 45%, transparent); }
    .external-agent-identity > span,
    .external-agent-install code { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .external-agent-identity > span { font-size: .8125rem; }
    .agent-status-pill { display: inline-flex; align-items: center; gap: 6px; flex: none; }
    .live-dot { width: 6px; height: 6px; border-radius: 999px; background: currentColor; animation: livePulse 2.4s ease-in-out infinite; }
    .external-quota-block { display: grid; gap: 7px; }
    .external-quota-header { display: flex; align-items: center; justify-content: space-between; gap: 8px; flex-wrap: wrap; }
    .quota-percent { font-size: .8125rem; font-weight: 600; color: var(--content); }
    .quota-buckets { display: flex; flex-wrap: wrap; gap: 4px; }
    .bucket-pill { font-size: .7rem; padding: 1px 7px; border-radius: 999px; color: var(--muted); background: color-mix(in srgb, var(--border) 38%, transparent); }
    .external-agent-usage-bar { height: 7px; border-radius: 999px; background: color-mix(in srgb, var(--border) 65%, transparent); overflow: hidden; }
    .external-agent-usage-bar > span {
        display: block; height: 100%; border-radius: 999px;
        background: linear-gradient(90deg, var(--quota-fill, var(--agent-tone, #0d9488)), color-mix(in srgb, var(--quota-fill, var(--agent-tone, #0d9488)) 76%, white));
        transition: width 680ms cubic-bezier(0.22, 1, 0.36, 1);
    }
    .external-agent-install {
        display: flex; align-items: center; gap: 8px; min-width: 0; max-width: 100%; overflow: hidden; box-sizing: border-box;
        padding: 7px 10px; border-radius: 10px; border: 1px dashed var(--border); background: color-mix(in srgb, var(--border) 28%, transparent);
    }
    .external-agent-install code { flex: 1; min-width: 0; max-width: 100%; font-size: .75rem; }
    .copy-pill { flex: none; min-height: 26px; padding: 2px 10px; border-radius: 8px; font-size: .75rem; transition: background-color 180ms ease, color 180ms ease, transform 140ms ease; }
    .copy-pill[data-copied] {
        background: color-mix(in srgb, var(--attr-external-accent, var(--success)) 15%, transparent);
        color: var(--attr-external-accent, var(--success));
        border-color: color-mix(in srgb, var(--attr-external-accent, var(--success)) 35%, transparent);
    }
    .external-agent-footer {
        margin-top: auto;
        display: flex; flex-direction: column; align-items: flex-start; gap: 8px;
        padding-top: 10px; border-top: 1px solid color-mix(in srgb, var(--border) 55%, transparent);
    }
    .external-agent-meta-pills { display: flex; flex-direction: column; align-items: flex-start; gap: 6px; width: 100%; min-width: 0; }
    .external-agent-meta-pills .meta-pill { max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: .75rem; color: var(--muted); padding: 2px 9px; border-radius: 999px; border: 1px solid var(--glass-rim); background: color-mix(in srgb, var(--border) 25%, transparent); }
    .external-agent-meta-pills .primary-meta { color: var(--content); font-weight: 500; border-color: color-mix(in srgb, var(--agent-tone, #0d9488) 28%, var(--glass-rim)); background: color-mix(in srgb, var(--agent-tone, #0d9488) 8%, transparent); }
    .effort-strip { display: inline-flex; flex-wrap: wrap; align-items: center; gap: 2px; max-width: 100%; padding: 2px; border-radius: 8px; background: color-mix(in srgb, var(--border) 32%, transparent); }
    .effort-chip { border: 0; background: transparent; box-shadow: none; min-height: 22px; font-size: .6875rem; padding: 1px 7px; border-radius: 6px; color: var(--muted); cursor: pointer; transition: background-color 180ms ease, color 180ms ease; }
    .effort-chip:hover:not([data-active]) { background: color-mix(in srgb, var(--border) 45%, transparent); color: var(--content); }
    .effort-chip[data-active] { background: var(--surface-elevated); color: var(--agent-tone, #0d9488); font-weight: 600; box-shadow: 0 1px 2px rgba(0, 0, 0, 0.08); }
    .models-toggle-btn {
        display: inline-flex; align-items: center; gap: 5px; padding: 3px 10px; min-height: 26px; font-size: .75rem;
        color: var(--muted); background: transparent; border: 1px solid transparent; border-radius: 8px; cursor: pointer;
        transition: background-color 180ms ease, color 180ms ease;
    }
    .models-toggle-btn:hover { background: color-mix(in srgb, var(--border) 40%, transparent); border-color: transparent; color: var(--content); }
    .toggle-chevron { display: inline-block; font-size: .95rem; line-height: 1; transition: transform 240ms cubic-bezier(0.22, 1, 0.36, 1); }
    .toggle-chevron[data-open] { transform: rotate(90deg); }
    .external-models-drawer { display: grid; grid-template-rows: 0fr; opacity: 0; transition: grid-template-rows 280ms cubic-bezier(0.22, 1, 0.36, 1), opacity 220ms ease; }
    .external-models-drawer[data-open] { grid-template-rows: 1fr; opacity: 1; }
    .external-models-drawer-inner { overflow: hidden; }
    .external-models-search { padding: 8px 0 2px; }
    .external-models-search-input { width: 100%; min-height: 32px; padding: 4px 10px; font-size: .78rem; border-radius: 10px; border: 1px solid var(--border); background: var(--input-bg, var(--canvas)); color: var(--content); box-sizing: border-box; }
    .external-models-list { list-style: none; margin: 0; padding: 6px 0 0; display: grid; gap: 6px; max-height: 230px; overflow-y: auto; }
    .external-models-list li { display: grid; border-radius: 10px; background: color-mix(in srgb, var(--border) 22%, transparent); border: 1px solid transparent; transition: border-color 150ms ease, background-color 150ms ease; }
    .external-models-list li:hover { background: color-mix(in srgb, var(--border) 36%, transparent); }
    .external-models-list li[data-default] { border-color: color-mix(in srgb, var(--agent-tone, #0d9488) 38%, transparent); background: color-mix(in srgb, var(--agent-tone, #0d9488) 9%, transparent); }
    .external-model-btn { display: grid; gap: 2px; width: 100%; padding: 7px 10px; border: 0; border-radius: inherit; background: transparent; box-shadow: none; color: inherit; text-align: start; cursor: pointer; }
    .external-model-main { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
    .external-model-title { display: inline-flex; align-items: center; gap: 6px; min-width: 0; }
    .external-model-check { color: var(--agent-tone, #0d9488); font-size: .78rem; font-weight: 700; flex: none; }
    .external-model-main strong { font-size: .8125rem; font-weight: 500; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .external-model-btn[data-selected] .external-model-main strong { font-weight: 600; color: var(--content); }
    .ctx-pill { font-size: .7rem; font-family: var(--font-mono, ui-monospace, monospace); color: var(--muted); flex: none; }
    .model-efforts-summary { font-size: .72rem; color: var(--muted); }
    .external-models-count { margin: 6px 2px 0; font-size: .72rem; }
    @keyframes agentCardEnter { from { opacity: 0; transform: translateY(8px); } to { opacity: 1; transform: translateY(0); } }
    @keyframes livePulse { 0%, 100% { opacity: 1; transform: scale(1); } 50% { opacity: 0.45; transform: scale(0.82); } }
    @media (max-width: 900px) {
        .subagent-routing-grid { grid-template-columns: minmax(0, 1fr); }
        .model-row { grid-template-columns: minmax(0, 1fr); }
        .model-row > .actions { justify-content: flex-start; max-width: none; margin-top: 4px; }
    }
    @media (max-width: 760px) {
        .models-header { padding: 14px 18px 18px; gap: 12px; }
        .models-header h1 { font-size: 1.5rem; }
        .models-content { padding: 0 18px 32px; }
        .models-header-actions { width: 100%; }
        .default-model-picker { flex: 1 1 246px; padding-inline: 10px; }
        .default-model-picker select { flex: 1; max-width: none; min-height: 44px; }
        .tabs button { padding-inline: 10px; }
        .model-row { padding-block: 20px; }
        dialog { padding: 20px 16px; }
    }
    @media (pointer: coarse), (max-width: 760px) {
        .default-model-picker select,
        .copy-pill,
        .models-toggle-btn { min-height: 44px; }
    }
</style>
