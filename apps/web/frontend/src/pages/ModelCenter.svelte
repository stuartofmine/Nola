<script module lang="ts">
    import type { EngineSetupState, LocalEngine, ModelDownload } from '../lib/modelAcquisition';
    import type { V2ExecutionBackendUsageItem, V2ModelChoice } from '../lib/v2Chat';

    type Parameters = { contextTokens: number; compactThresholdTokens?: number | null; temperature: number; topP: number; topK: number; minP: number; batchSize: number; threads: number; gpuLayers: number | null; flashAttention: boolean };
    type Model = { id: string; repository?: string; runtime?: string; format?: string; minimumContextWindowTokens?: number; nativeContextTokens?: number; binaryAvailable?: boolean; installHint?: string; name?: string; displayName?: string; subtitle?: string; description?: string; tier?: string; quantization?: string; downloadBytes?: number; estimatedRuntimeBytes?: number; recommendedMemoryBytes?: number; contextWindowTokens?: number; runningContextTokens?: number | null; restartRequired?: boolean; installed: boolean; running: boolean; selected: boolean; deviceCompatible: boolean; configurationRevision: number; parameters: Parameters; download?: ModelDownload };
    type Catalog = { acquisition?: ModelDownload | null; downloads?: ModelDownload[]; engineSetup?: EngineSetupState | null; runtimes?: { id: LocalEngine; binaryAvailable: boolean; installHint?: string }[]; binaryAvailable: boolean; installHint?: string; physicalMemoryBytes?: number; recommendedModelId?: string; diskUsageBytes?: number; configurationError?: string; models: Model[] };
</script>

<script lang="ts">
    import { onCoreChange } from '../lib/changes';
    import { slideTabs } from '../lib/slideTabs';
    import PrototypeIcon from '../components/PrototypeIcon.svelte';
    import { untrack, setContext } from 'svelte';
    import { innerWidth } from 'svelte/reactivity/window';
    setContext('nola.modelCenterToolbar', true);
    import { workspaceBeforeUnload, workspaceDialog, workspaceElements, workspacePageApi, workspacePageLocation } from '../lib/workspacePageLocation';
    const api = workspacePageApi(unscopedApi);
    const pageElements = workspaceElements();
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    const ownDialog = workspaceDialog();
    const pageLocation = workspacePageLocation();
    const hostedInWorkspace = Boolean(pageLocation.key);
    const mobileSection = $derived(!hostedInWorkspace && (innerWidth.current ?? window.innerWidth) <= 760);
    $effect(() => {
        if (!pageLocation.active()) return;
        untrack(() => {
            void loadModelChoices();
            resume();
        });
        return () => choicesReads.cancel();
    });
    import { onMount, tick } from 'svelte';
    import { locale, localizedReasoningEffort, t } from '../lib/i18n';
    import { api as unscopedApi, errorMessage } from '../lib/api';
    import { pushToast } from '../lib/toast';
    import { ModelValidationError, modelValidationText, type ModelValidationIssue } from '../lib/modelValidation';
    import ApiModels from './ApiModels.svelte';
    import InlineError from '../components/InlineError.svelte';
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
    const externalReads = latestRequest<V2ExecutionBackendUsageItem[]>();
    let externalAgentUsage = $state<V2ExecutionBackendUsageItem[]>();
    let externalReadFailed = $state(false);
    let externalAgentUsageLoading = $state(false);
    let externalAgentError = $state('');
    let copiedInstallId = $state<string | null>(null);
    let expandedExternalAgentIds = $state<Record<string, boolean>>({});
    let externalAgentDefaults = $state<Record<string, ExternalAgentDefault>>(readWebPreferences().externalAgentDefaults ?? {});
    let externalModelSearch = $state<Record<string, string>>({});
    function updateExternalAgentDefault(agentId: string, patch: Partial<ExternalAgentDefault>) {
        const current = externalAgentDefaults[agentId] ?? {};
        const nextEntry: ExternalAgentDefault = { ...current, ...patch };
        if (patch.modelId && !patch.enabledModelIds) {
            const existing = nextEntry.enabledModelIds ?? [];
            if (!existing.includes(patch.modelId)) nextEntry.enabledModelIds = [...existing, patch.modelId];
        }
        const next: Record<string, ExternalAgentDefault> = {
            ...externalAgentDefaults,
            [agentId]: nextEntry,
        };
        externalAgentDefaults = next;
        writeWebPreferences({ externalAgentDefaults: next });
    }

    function toggleExternalAgentModel(agentId: string, modelId: string, fallbackActiveId?: string) {
        const current = externalAgentDefaults[agentId] ?? {};
        let enabled = [...(current.enabledModelIds ?? [])];
        if (enabled.length === 0 && fallbackActiveId && fallbackActiveId !== modelId) {
            enabled.push(fallbackActiveId);
        }
        const idx = enabled.indexOf(modelId);
        if (idx >= 0) {
            enabled.splice(idx, 1);
            const nextModelId = current.modelId === modelId ? enabled[0] : current.modelId;
            updateExternalAgentDefault(agentId, { enabledModelIds: enabled, modelId: nextModelId });
        } else {
            enabled.push(modelId);
            updateExternalAgentDefault(agentId, { enabledModelIds: enabled, modelId });
        }
    }
    const toggleExternalAgentModels = (agentId: string) => {
        expandedExternalAgentIds = { ...expandedExternalAgentIds, [agentId]: !expandedExternalAgentIds[agentId] };
    };
    type CliFields = { customBinaryPath: string; extraArgs: string; envText: string };
    type CliDraft = CliFields & {
        baseline: CliFields; secretKeys: string[]; saving?: boolean; saved?: boolean; error?: string; invalidLine?: number;
    };
    type CliResponse = { ok: boolean; profile: {
        id: string; custom_binary_path: string | null; extra_args: string[];
        env_vars: Record<string, string>; secret_env_keys: string[];
    }};
    let expandedProfileAgentIds = $state<Record<string, boolean>>({});
    let agentProfileDrafts = $state<Record<string, CliDraft>>({});
    let profileReads = $state<Record<string, 'loading' | 'failed' | undefined>>({});

    const cliRoute = (id: string) => `/api/execution-backends/${encodeURIComponent(id)}/profile`;
    const profileDirty = (p: CliDraft) => p.customBinaryPath !== p.baseline.customBinaryPath ||
        p.extraArgs !== p.baseline.extraArgs || p.envText !== p.baseline.envText;

    function cliDraft(agentId: string, { ok, profile: p }: CliResponse): CliDraft {
        const strings = (input: unknown) => Array.isArray(input) && input.every(value => typeof value === 'string');
        if (ok !== true || p?.id !== agentId || !(p.custom_binary_path == null || typeof p.custom_binary_path === 'string')
            || !strings(p.extra_args) || !strings(p.secret_env_keys) || !p.env_vars || typeof p.env_vars !== 'object'
            || Array.isArray(p.env_vars) || !Object.values(p.env_vars).every(value => typeof value === 'string')) {
            throw new Error('invalid_profile');
        }
        const baseline = {
            customBinaryPath: p.custom_binary_path ?? '',
            extraArgs: p.extra_args.join('\n'),
            envText: Object.entries(p.env_vars).map(([key, value]) => `${key}=${value}`).join('\n'),
        };
        return { ...baseline, baseline, secretKeys: p.secret_env_keys };
    }

    async function loadExternalAgentProfile(agentId: string) {
        const pending = agentProfileDrafts[agentId];
        if (profileReads[agentId] === 'loading' || (pending && (pending.saving || profileDirty(pending)))) return;
        profileReads[agentId] = 'loading';
        try {
            const response = await api<CliResponse>(cliRoute(agentId), { cache: 'no-store' });
            if (disposed) return;
            agentProfileDrafts[agentId] = cliDraft(agentId, response);
            profileReads[agentId] = undefined;
        } catch {
            if (!disposed) profileReads[agentId] = 'failed';
        }
    }
    function toggleExternalAgentProfile(agentId: string) {
        expandedProfileAgentIds[agentId] = !expandedProfileAgentIds[agentId];
        if (expandedProfileAgentIds[agentId]) void loadExternalAgentProfile(agentId);
    }
    async function saveExternalAgentProfile(agentId: string) {
        const draft = agentProfileDrafts[agentId];
        if (!draft || draft.saving || profileReads[agentId] || !profileDirty(draft)) return;
        // The host replaces each supplied field. Leave unrelated settings untouched,
        // including arguments or environment variables edited on another client.
        const patch: Record<string, unknown> = {};
        const baseline = draft.baseline;
        if (draft.customBinaryPath !== baseline.customBinaryPath) patch.custom_binary_path = draft.customBinaryPath.trim();
        if (draft.extraArgs !== baseline.extraArgs) patch.extra_args = draft.extraArgs.split(/\r?\n/).map(arg => arg.trim()).filter(Boolean);
        if (draft.envText !== baseline.envText) {
            const entries: Record<string, string> = Object.create(null);
            for (const [index, raw] of draft.envText.split('\n').entries()) {
                const line = raw.trim();
                if (!line || line.startsWith('#')) continue;
                const eq = line.indexOf('=');
                const key = line.slice(0, eq).trim();
                if (eq <= 0 || !key || key.includes('\0') || key in entries) {
                    draft.invalidLine = index + 1;
                    draft.error = 'models.cliInvalidEnv';
                    return;
                }
                entries[key] = line.slice(eq + 1).trim();
            }
            patch.env_vars = entries;
        }
        draft.saving = true;
        draft.error = undefined;
        try {
            const response = await api<CliResponse>(cliRoute(agentId), { method: 'PATCH', body: JSON.stringify(patch) });
            if (!disposed) agentProfileDrafts[agentId] = { ...cliDraft(agentId, response), saved: true };
        } catch {
            if (!disposed) draft.error = 'models.cliSaveFailed';
        } finally {
            draft.saving = false;
        }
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
    const choicesReads = latestRequest<V2ModelChoice[]>();
    let modelChoices = $state<V2ModelChoice[]>([]);
    let defaultModelSaving = $state(false);
    let defaultModelError = $state('');
    const activeDefaultModel = $derived(modelChoices.find(m => m.selected));
    async function loadModelChoices() {
        try {
            const next = await choicesReads.run(listV2ModelChoices);
            if (next && !disposed) modelChoices = next;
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
        if (disposed || externalAgentUsageLoading || document.hidden || !pageLocation.active() || tab !== 'external') return;
        externalAgentUsageLoading = true;
        externalAgentError = '';
        try {
            const next = await externalReads.run(signal => getV2ExecutionBackendsUsage(force, signal));
            if (!next) return; // A cancelled read no longer owns the indicator.
            externalAgentUsage = next;
            externalReadFailed = false;
        } catch {
            externalReadFailed = true;
        }
        externalAgentUsageLoading = false;
    }

    function cancelExternalRead() {
        externalReads.cancel();
        externalAgentUsageLoading = false;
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
        else if (pageLocation.active()) {
            // Loading/error changes must never schedule another usage probe.
            untrack(() => { void loadExternalAgentUsage(); });
            return cancelExternalRead;
        }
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
    let apiPage = $state<ApiModels>();
    const hasEndpoints = $derived(apiPage?.hasEndpoints() === true);
    const canTestModel = $derived(tab === 'local' ? modelChoices.some(choice => choice.source === 'local') : tab === 'api' && hasEndpoints);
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
    // A refresh nobody asked for keeps the message about the user's last action.
    let readFailed = false;
    async function refresh(quiet = false) {
        if (disposed || !pageLocation.active()) return;
        clearTimeout(timer);
        try {
            const result = await catalogReads.run(signal => api<Catalog>('/api/local-models', { signal }));
            if (disposed || !result) return;
            recordDownloadSpeeds(result.downloads ?? (result.acquisition ? [result.acquisition] : []));
            catalog = result;
            if (!quiet || readFailed) error = '';
            readFailed = false;
            if (tab === 'local' && linkedModelId) {
                const linked = result.models.find(model => model.id === linkedModelId && model.installed);
                if (linked) {
                    linkedModelId = '';
                    configure(linked);
                }
            }
            if (pageLocation.active() && !document.hidden && tab === 'local' && hasActiveDownload(result)) timer = setTimeout(() => void refresh(true), 1000);
            return result;
        } catch (cause) {
            if (!disposed) {
                readFailed = true;
                error = errorMessage(cause);
                if (pageLocation.active() && !document.hidden && tab === 'local' && hasActiveDownload(catalog)) timer = setTimeout(() => void refresh(true), 3000);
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
        if (document.hidden) {
            clearTimeout(timer);
            if (!busy) catalogReads.cancel();
            cancelExternalRead();
        } else if (tab === 'external') {
            void loadExternalAgentUsage();
        } else resume();
    }
    let desktopRuntime = $state('');
    onCoreChange(['models'], () => Promise.all([loadModelChoices(), tab === 'local' ? refresh(true) : undefined]), () => !!busy || defaultModelSaving);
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
        const desktop = (window as Window & { NolaDesktop?: { nativeRuntime?: () => Promise<{ backend: string; architecture: string }> } }).NolaDesktop;
        desktop?.nativeRuntime?.().then(runtime => {
            if (!disposed && (runtime.backend || runtime.architecture))
                desktopRuntime = friendlyRuntimeLabel(runtime.backend || '', runtime.architecture || '', $locale);
        }).catch(() => {});
        const onModelsUpdated = () => {
            if (pageLocation.active()) void loadModelChoices();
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
            disposed = true; clearTimeout(timer); catalogReads.cancel();
            choicesReads.cancel();
            cancelExternalRead();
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
    const beforeUnload = workspaceBeforeUnload(() => dirty || Object.values(agentProfileDrafts).some(profileDirty));
</script>

<svelte:window onbeforeunload={beforeUnload} onfocus={resume} />
<svelte:document onvisibilitychange={visibilityChanged} />
<ConfirmationDialog bind:this={confirmation} />
<svelte:head>{#if pageLocation.active()}<title>{t($locale, mobileSection ? 'shell.mobileProviders' : 'shell.nav.models')} — Nola</title>{/if}</svelte:head>
{#if !hostedInWorkspace && !mobileSection}
<header class="page-header models-header">
    <div>
        <h1>{t($locale, 'shell.nav.models')}</h1>
        <p class="muted">{t($locale, 'models.subtitle')}</p>
    </div>
    {#if canTestModel}
        <div class="models-header-actions">
            <a class="button" href={tab === 'local' ? '/model-test?target=local' : '/model-test'}>{t($locale, 'modelTest.title')}…</a>
        </div>
    {/if}
</header>
{/if}
<div class="content models-content" class:hosted-in-workspace={hostedInWorkspace} class:mobile-section={mobileSection}>
    {#if defaultModelError}<div class="notice error" role="alert">{defaultModelError}</div>{/if}
    <div class="models-toolbar">
        <div class="tabs" use:slideTabs={mobileSection ? false : tab} role="tablist" aria-label={t($locale, 'models.type')} class:connection-subnav={mobileSection}
            style:--active-section={modelTabs.indexOf(tab)} style:--section-count={modelTabs.length}>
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
            {#if (hostedInWorkspace || mobileSection) && canTestModel}
                <a class="button" href={tab === 'local' ? '/model-test?target=local' : '/model-test'}>{t($locale, 'modelTest.title')}…</a>
            {/if}
            {#if tab === 'api' && hasEndpoints}
                <button type="button" class="primary" data-testid="model-new-endpoint" onclick={() => { requestedEndpointName = '__new__'; }}>{t($locale, 'remote.add_endpoint_model')}</button>
            {:else if tab === 'external' && !externalReadFailed}
                <button type="button" class="secondary" disabled={externalAgentUsageLoading} onclick={() => void loadExternalAgentUsage(true)}>
                    {t($locale, 'models.reload')}
                </button>
            {/if}
        </div>
    </div>
    <div id="panel-local" role="tabpanel" aria-labelledby="tab-local" hidden={tab !== 'local'}>
        {#if error}<div class="notice error" role="alert">{error}{catalog ? t($locale, 'models.stale') : ''} <button type="button" onclick={() => void refresh()} disabled={!!busy}>{t($locale, 'models.retry')}</button></div>{/if}
        {#if actionError}<div class="notice error" role="alert"><strong>{actionError.name}</strong> {actionError.message}</div>{/if}
        {#if !catalog}{#if !error}<p class="initial-load-status" role="status">{t($locale, 'models.loading')}</p>{/if}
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
                                    {@const metricParts = [
                                        (dl.totalBytes ?? 0) > 0
                                            ? `${formatUnifiedGb(dl.downloadedBytes, $locale)} / ${formatUnifiedGb(dl.totalBytes ?? 0, $locale)}`
                                            : dl.downloadedBytes > 0
                                                ? formatUnifiedGb(dl.downloadedBytes, $locale)
                                                : '',
                                        speed > 1024 ? `${modelByteSize(speed, $locale)}/s` : '',
                                        eta || '',
                                    ].filter(Boolean)}
                                    <div class="download-task-metrics tabular">
                                        <span role="status">
                                            {downloadPhaseText(dl.status)}{#if (dl.totalBytes ?? 0) > 0 || pct > 0} · {pct}%{/if}
                                        </span>
                                        {#if metricParts.length}
                                            <span class="muted">{metricParts.join(' · ')}</span>
                                        {/if}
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
                                    {#if model.running && model.restartRequired}<p class="restart-hint" role="status">{t($locale, 'local.restartForContext', { size: formatContext(model.runningContextTokens ?? undefined) })}</p>{/if}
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
    <div id="panel-api" class="models-api-panel" role="tabpanel" aria-labelledby="tab-api" hidden={tab !== 'api'}>
        {#if apiPageOpened}
            <ApiModels bind:this={apiPage} bind:requestedEndpointName openProfileId={tab === 'api' ? linkedModelId : ''} />
        {/if}
    </div>
    <div id="panel-external" role="tabpanel" aria-labelledby="tab-external" hidden={tab !== 'external'}>
        {#if externalAgentError}<div class="notice error" role="alert">{externalAgentError}</div>{/if}
        {#if externalReadFailed}
            <InlineError formattedError={t($locale, externalAgentUsage?.length ? 'models.externalStale' : 'models.externalReadFailed')}
                canRetry reload onretry={() => void loadExternalAgentUsage(true)} busy={externalAgentUsageLoading} />
        {/if}
        {#if !externalReadFailed && !externalAgentUsage}
            <div class="card empty initial-load-status" role="status" aria-live="polite">
                <span class="muted">{t($locale, 'rooms.loading')}</span>
            </div>
        {:else if externalAgentUsage?.length}
        <section class="external-agents-grid" aria-label={t($locale, 'chatInspector.attributionExternalAgent')}>
            {#each externalAgentUsage as item, idx (item.id)}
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
                    {@const profileOpen = !!expandedProfileAgentIds[item.id]}
                    {@const profileDraft = agentProfileDrafts[item.id]}
                    {@const profileRead = profileReads[item.id]}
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
                                    aria-label={t($locale, copiedInstallId === item.id ? 'shell.login.copied' : 'shell.markdown.copy')}
                                    title={t($locale, copiedInstallId === item.id ? 'shell.login.copied' : 'shell.markdown.copy')}
                                    onclick={() => void copyInstallCommand(item.id, primaryInstall.command)}
                                >
                                    {#if copiedInstallId === item.id}
                                        <PrototypeIcon name="check" size={14} />
                                    {:else}
                                        <PrototypeIcon name="copy" size={14} />
                                    {/if}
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
                                                    onclick={() => updateExternalAgentDefault(item.id, { reasoningEffort: level })}
                                                >{localizedReasoningEffort($locale, level)}</button>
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
                                        <span class="toggle-chevron" data-open={isExpanded || undefined} aria-hidden="true"><PrototypeIcon name="chevron" size={14} /></span>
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
                                                {@const enabledIds = externalAgentDefaults[item.id]?.enabledModelIds ?? []}
                                                {@const isModelSelected = enabledIds.length > 0 ? enabledIds.includes(modelItem.id) : (activeModelId ? modelItem.id === activeModelId : Boolean(modelItem.is_default))}
                                                <li data-default={isModelSelected || undefined}>
                                                    <button
                                                        type="button"
                                                        class="external-model-btn"
                                                        aria-pressed={isModelSelected}
                                                        data-selected={isModelSelected || undefined}
                                                        onclick={() => toggleExternalAgentModel(item.id, modelItem.id, activeModelId || item.default_model_id || undefined)}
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
                                                            <span class="model-efforts-summary">{modelItem.reasoning_efforts.map(level => localizedReasoningEffort($locale, level)).join(' · ')}</span>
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
                        <div class="external-profile-bar">
                            <button type="button" class="models-toggle-btn" aria-expanded={profileOpen}
                                aria-label={`${item.display_name || item.id} · ${t($locale, 'models.cliTitle')}`}
                                onclick={() => toggleExternalAgentProfile(item.id)}>
                                <span>{t($locale, 'models.cliTitle')}</span>
                                <span class="toggle-chevron" data-open={profileOpen || undefined} aria-hidden="true"><PrototypeIcon name="chevron" size={14} /></span>
                            </button>
                        </div>
                        {#if profileOpen}
                            <div class="external-profile-editor" aria-busy={profileRead === 'loading' || !!profileDraft?.saving}>
                                {#if profileRead === 'loading'}
                                    <p role="status">{t($locale, 'capability.loading')}</p>
                                {:else if profileRead === 'failed'}
                                    <p class="error" role="alert">{t($locale, 'settings.readFailed')}</p>
                                    <button type="button" onclick={() => void loadExternalAgentProfile(item.id)}>{t($locale, 'models.retry')}</button>
                                {:else if profileDraft}
                                    <fieldset disabled={profileDraft.saving} oninput={() => {
                                        profileDraft.saved = false;
                                        profileDraft.error = undefined;
                                        profileDraft.invalidLine = undefined;
                                    }}>
                                        <label>
                                            <span>{t($locale, 'models.cliPath')}</span>
                                            <input name="customBinaryPath" bind:value={profileDraft.customBinaryPath}
                                                placeholder={t($locale, 'models.cliAutoPath')} spellcheck="false" autocomplete="off" autocapitalize="off" />
                                        </label>
                                        <label>
                                            <span>{t($locale, 'capability.launchArgs')}</span>
                                            <textarea name="extraArgs" rows="2" bind:value={profileDraft.extraArgs}
                                                placeholder={'--profile\nProject QA'} spellcheck="false" autocapitalize="off"></textarea>
                                        </label>
                                        <label>
                                            <span>{t($locale, 'models.cliEnv')}</span>
                                            <textarea name="envText" rows="3" bind:value={profileDraft.envText} aria-invalid={!!profileDraft.invalidLine}
                                                placeholder="KEY=VALUE" spellcheck="false" autocomplete="off" autocapitalize="off"></textarea>
                                        </label>
                                    </fieldset>
                                    {#if profileDraft.secretKeys.length > 0}
                                        <div class="quota-buckets">
                                            {#each profileDraft.secretKeys as sk (sk)}
                                                <span class="bucket-pill">{sk} •••</span>
                                            {/each}
                                        </div>
                                    {/if}
                                    {#if profileDraft.error}
                                        <p class="error" role="alert">{t($locale, profileDraft.error, {line: profileDraft.invalidLine ?? 0})}</p>
                                    {/if}
                                    <div class="external-profile-actions">
                                        <button type="button" class="primary" disabled={profileDraft.saving || !profileDirty(profileDraft)}
                                            onclick={() => void saveExternalAgentProfile(item.id)}>
                                            {t($locale, profileDraft.saving ? 'models.saving' : 'models.save')}
                                        </button>
                                        {#if profileDraft.saved}<span role="status">{t($locale, 'models.routingSaved')}</span>{/if}
                                    </div>
                                {/if}
                            </div>
                        {/if}
                    </article>
                {/each}
        </section>
        {:else if !externalReadFailed}
            <p class="card empty" role="status">{t($locale, 'models.externalEmpty')}</p>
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
    .models-content {
        max-width: 1180px; padding: 0 24px 40px; gap: 20px;
        grid-template-columns: minmax(0, 1fr);
    }
    .models-content.hosted-in-workspace { padding-top: 12px; }
    .models-toolbar {
        display: flex; justify-content: space-between; align-items: center; flex-wrap: wrap;
        gap: 10px 16px; padding-bottom: 12px; border-bottom: 1px solid var(--row-divider);
    }
    .models-toolbar-actions, .models-header-actions { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; min-width: 0; max-width: 100%; }
    .models-toolbar > .tabs { min-width: 0; }
    .models-toolbar-actions :is(button, a.button), .models-header-actions :is(button, a.button) { min-height: 32px; font-size: var(--text-detail); }
    .models-api-panel { width: min(100%, 940px); margin-inline: auto; }
    .installed-section { display: grid; gap: 12px; margin-bottom: 20px; }
    .active-downloads-strip { display: grid; gap: 10px; margin-bottom: 18px; }
    .downloads-list, .models { display: grid; gap: 10px; }
    .models { gap: 12px; }
    .download-task-card { display: grid; gap: 8px; padding: 14px 16px; border-radius: var(--panel-radius); background: var(--group-bg); }
    .download-task-head, .download-task-metrics { display: flex; align-items: center; justify-content: space-between; gap: 12px; flex-wrap: wrap; }
    .download-task-metrics { font-size: .8125rem; }
    .download-task-title { display: flex; align-items: baseline; gap: 8px; flex-wrap: wrap; min-width: 0; }
    .download-task-title strong { font-size: .9375rem; }
    .download-task-actions { display: flex; align-items: center; gap: 8px; }
    .download-task-card progress { width: 100%; height: 6px; }
    .section-heading { display: flex; align-items: baseline; justify-content: space-between; gap: 12px; font-variant-numeric: tabular-nums; }
    .section-heading h2 { font-size: var(--text-section); font-weight: 600; color: var(--content); margin: 0; }
    .model-title { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
    .model-title h3 { font-size: .9375rem; font-weight: 600; margin: 0; }
    .status-pill { font-size: .75rem; padding: 2px 10px; border: 1px solid var(--glass-rim); border-radius: 999px; background: var(--glass-track-bg); color: var(--muted); box-shadow: inset 0 1px 0 var(--glass-specular-top); }
    .status-pill[data-running] { background: var(--attr-external-bg); border-color: var(--attr-external-border); color: var(--attr-external-accent); font-weight: 600; }
    .tabular { font-variant-numeric: tabular-nums; }
    .model-row {
        display: grid; grid-template-columns: minmax(0, 1fr) auto; gap: 6px 20px; min-width: 0;
        padding: 16px; border-radius: var(--panel-radius); background: var(--group-bg);
    }
    .model-info { display: grid; gap: 6px; min-width: 0; overflow-wrap: anywhere; }
    .model-row > .actions { align-self: center; align-items: center; max-width: 320px; }
    .model-details { display: flex; flex-wrap: wrap; gap: 4px 16px; margin: 0; font-size: .8125rem; }
    .restart-hint { margin: 6px 0 0; font-size: .8125rem; color: var(--warning); }
    .storage-card { display: flex; flex-wrap: wrap; justify-content: space-between; align-items: baseline; margin-top: 12px; background: transparent; border: 0; border-radius: 0; padding: 16px 0; gap: 8px; }
    .storage-card h2 { font-size: .875rem; }
    .storage-card p { overflow-wrap: anywhere; }
    .check { width: auto; }
    dialog { max-width: 720px; }
    dialog form > div:first-child h2 { overflow-wrap: anywhere; }
    dialog .actions { border-top: 1px solid var(--border); padding-top: 20px; }
    .default-model-picker {
        max-width: 100%; min-width: 0; display: inline-flex; align-items: center;
        gap: 4px; min-height: 34px; font-size: var(--text-panel);
    }
    .default-model-picker span { flex: none; max-width: 55%; color: var(--content); overflow-wrap: anywhere; }
    .default-model-picker select {
        width: auto; max-width: 236px; min-width: 0; min-height: 34px; padding: 4px 28px 4px 8px;
        text-overflow: ellipsis; border-color: transparent; box-shadow: none; background-color: transparent; font-weight: 550;
    }
    .default-model-picker select:not(:disabled):hover { background-color: var(--row-hover); }
    .default-model-picker select:focus-visible { border-color: var(--input-focus-border); background-color: var(--input-bg); }
    :global([role="alert"]) + .external-agents-grid { margin-block-start: 12px; }
    .external-agents-grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(min(340px, 100%), 1fr)); gap: 16px; align-items: start; }
    .external-agent-card {
        --agent-tone: #0d9488;
        display: flex; flex-direction: column; gap: 14px; min-width: 0; max-width: 100%;
        overflow: hidden; padding: 16px; border-radius: var(--panel-radius); background: var(--group-bg);
        animation: agentCardEnter var(--motion-base) ease-out both; animation-delay: min(120ms, calc(var(--stagger, 0) * 20ms));
    }
    .external-agent-card[data-agent='codex'] { --agent-tone: #0d9488; }
    .external-agent-card[data-agent='claude_code'] { --agent-tone: #c96442; }
    .external-agent-card[data-agent='antigravity'] { --agent-tone: #4f46e5; }
    .external-agent-card[data-agent='opencode'] { --agent-tone: #6366f1; }
    .external-agent-card[data-agent='dsh'] { --agent-tone: #4d6bfe; }
    .external-agent-card[data-agent='cursor_agent'] { --agent-tone: #0284c7; }
    .external-agent-card[data-agent='kimi_code'] { --agent-tone: #0891b2; }
    .external-agent-card[data-agent='qwen_code'] { --agent-tone: #7c3aed; }
    .external-agent-card[data-agent='copilot_cli'] { --agent-tone: #2563eb; }
    .external-agent-card[data-agent='goose'] { --agent-tone: #d97706; }
    .external-agent-card-head { display: flex; align-items: center; gap: 12px; min-width: 0; max-width: 100%; }
    .agent-monogram { width: 40px; height: 40px; border-radius: 12px; display: grid; place-items: center; font-weight: 700; font-size: 1rem; flex: none; background: color-mix(in srgb, var(--agent-tone, #0d9488) 14%, transparent); color: var(--agent-tone, #0d9488); border: 1px solid color-mix(in srgb, var(--agent-tone, #0d9488) 22%, transparent); transition: transform 220ms cubic-bezier(0.22, 1, 0.36, 1); }
    .external-agent-identity { display: grid; gap: 3px; min-width: 0; flex: 1; }
    .external-agent-title-row { display: flex; align-items: baseline; flex-wrap: wrap; gap: 3px 6px; min-width: 0; }
    .external-agent-identity strong { font-size: .96875rem; letter-spacing: -.01em; overflow-wrap: anywhere; min-width: 0; }
    .external-agent-identity .version-pill { max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: .72rem; font-family: var(--font-mono, ui-monospace, monospace); font-variant-numeric: tabular-nums; color: var(--muted); padding: 1px 7px; border-radius: 999px; background: color-mix(in srgb, var(--border) 45%, transparent); }
    .external-agent-identity > span { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .external-agent-identity > span { font-size: .8125rem; }
    .agent-status-pill { display: inline-flex; align-items: center; gap: 6px; flex: none; max-width: 45%; white-space: normal; overflow-wrap: anywhere; }
    .live-dot { width: 6px; height: 6px; border-radius: 999px; background: currentColor; animation: livePulse 2.4s ease-in-out infinite; }
    .external-quota-block { display: grid; gap: 7px; }
    .external-quota-header { display: flex; align-items: center; justify-content: space-between; gap: 8px; flex-wrap: wrap; }
    .quota-percent { font-size: .8125rem; font-weight: 600; color: var(--content); }
    .quota-buckets { display: flex; flex-wrap: wrap; gap: 4px; }
    .bucket-pill { font-size: .7rem; padding: 1px 7px; border-radius: 999px; color: var(--muted); background: color-mix(in srgb, var(--border) 38%, transparent); }
    .external-agent-usage-bar { height: 7px; border-radius: 999px; background: color-mix(in srgb, var(--border) 65%, transparent); overflow: hidden; }
    .external-agent-usage-bar > span { display: block; height: 100%; border-radius: 999px; background: linear-gradient(90deg, var(--quota-fill, var(--agent-tone, #0d9488)), color-mix(in srgb, var(--quota-fill, var(--agent-tone, #0d9488)) 76%, white)); transition: width 680ms cubic-bezier(0.22, 1, 0.36, 1); }
    .external-agent-install {
        display: flex; align-items: center; gap: 8px; min-width: 0; padding: 6px 8px 6px 12px;
        border-radius: var(--field-radius); background: var(--input-bg);
    }
    .external-agent-install code {
        flex: 1; min-width: 0; white-space: pre-wrap; overflow-wrap: anywhere;
        font-size: var(--text-detail); color: var(--content); user-select: text;
    }
    .copy-pill { flex: none; display: inline-grid; place-items: center; width: 28px; height: 28px; min-width: 28px; min-height: 28px; padding: 0; border-radius: 8px; transition: background-color 180ms ease, color 180ms ease, transform 140ms ease; }
    .copy-pill[data-copied] { background: color-mix(in srgb, var(--attr-external-accent, var(--success)) 15%, transparent); color: var(--attr-external-accent, var(--success)); border-color: color-mix(in srgb, var(--attr-external-accent, var(--success)) 35%, transparent); }
    .external-agent-footer { margin-top: auto; display: flex; flex-direction: column; align-items: flex-start; gap: 8px; padding-top: 10px; border-top: 1px solid color-mix(in srgb, var(--border) 55%, transparent); }
    .external-agent-meta-pills { display: flex; flex-direction: column; align-items: flex-start; gap: 6px; width: 100%; min-width: 0; }
    .external-agent-meta-pills .meta-pill { max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: .75rem; color: var(--muted); padding: 2px 9px; border-radius: 999px; border: 1px solid var(--glass-rim); background: color-mix(in srgb, var(--border) 25%, transparent); }
    .external-agent-meta-pills .primary-meta { color: var(--content); font-weight: 500; background: var(--row-selected); border-color: transparent; }
    .effort-strip { display: inline-flex; flex-wrap: wrap; align-items: center; gap: 2px; max-width: 100%; padding: 2px; border-radius: 8px; background: color-mix(in srgb, var(--border) 32%, transparent); }
    .effort-chip {
        border: 0; border-radius: 6px; background: transparent; box-shadow: none; min-height: 28px; padding: 3px 8px;
        font-size: var(--text-detail); color: var(--muted); cursor: pointer;
        transition: background-color var(--motion-fast) ease, color var(--motion-fast) ease;
    }
    .effort-chip:hover:not([data-active]) { background: var(--row-hover); color: var(--content); }
    .effort-chip[data-active] { background: var(--glass-pill-bg); color: var(--content); font-weight: 600; box-shadow: var(--glass-pill-shadow); }
    .models-toggle-btn { display: inline-flex; align-items: center; gap: 5px; padding: 4px 10px; min-height: 32px; font-size: var(--text-detail); color: var(--content); background: transparent; border: 1px solid transparent; border-radius: 8px; cursor: pointer; transition: background-color 180ms ease, color 180ms ease; }
    .models-toggle-btn:hover { background: color-mix(in srgb, var(--border) 40%, transparent); border-color: transparent; color: var(--content); }
    .toggle-chevron { display: inline-flex; transition: transform 240ms cubic-bezier(0.22, 1, 0.36, 1); }
    .toggle-chevron[data-open] { transform: rotate(90deg); }
    .external-models-drawer { display: grid; grid-template-rows: 0fr; opacity: 0; transition: grid-template-rows 280ms cubic-bezier(0.22, 1, 0.36, 1), opacity 220ms ease; }
    .external-models-drawer:not([data-open]) { margin-top: -14px; }
    .external-models-drawer[data-open] { grid-template-rows: 1fr; opacity: 1; }
    .external-models-drawer-inner { overflow: hidden; }
    .external-models-search { padding: 8px 0 2px; }
    .external-models-search-input { width: 100%; min-height: 32px; padding: 4px 10px; font-size: .78rem; border-radius: 10px; border: 1px solid var(--border); background: var(--input-bg, var(--canvas)); color: var(--content); box-sizing: border-box; }
    .external-models-list { list-style: none; margin: 0; padding: 6px 0 0; display: grid; gap: 6px; max-height: 230px; overflow-y: auto; }
    .external-models-list li { display: grid; border-radius: 10px; background: color-mix(in srgb, var(--border) 22%, transparent); border: 1px solid transparent; transition: border-color 150ms ease, background-color 150ms ease; }
    .external-models-list li:hover { background: color-mix(in srgb, var(--border) 36%, transparent); }
    .external-models-list li[data-default] { border-color: transparent; background: var(--row-selected); }
    .external-model-btn { display: grid; gap: 2px; width: 100%; padding: 7px 10px; border: 0; border-radius: inherit; background: transparent; box-shadow: none; color: inherit; text-align: start; cursor: pointer; }
    .external-model-main { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
    .external-model-title { display: inline-flex; align-items: center; gap: 6px; min-width: 0; }
    .external-model-check { color: var(--agent-tone, #0d9488); font-size: .78rem; font-weight: 700; flex: none; }
    .external-model-main strong { font-size: .8125rem; font-weight: 500; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .external-model-btn[data-selected] .external-model-main strong { font-weight: 600; color: var(--content); }
    .ctx-pill { font-size: .7rem; font-family: var(--font-mono, ui-monospace, monospace); color: var(--muted); flex: none; }
    .model-efforts-summary { font-size: .72rem; color: var(--muted); }
    .external-models-count { margin: 6px 2px 0; font-size: .72rem; }
    .external-profile-bar { border-top: 1px solid var(--row-divider); padding-top: 4px; }
    .external-profile-bar button { width: 100%; justify-content: space-between; font-size: 14px; min-height: 36px; }
    .external-profile-editor, .external-profile-editor fieldset { display: grid; min-width: 0; gap: 12px; padding: 0; border: 0; margin: 0; }
    .external-profile-editor p { margin: 0; line-height: 1.5; font-size: 14px; }
    .external-profile-editor label { display: grid; gap: 6px; font-size: 14px; font-weight: 500; color: var(--content); }
    .external-profile-editor input, .external-profile-editor textarea {
        width: 100%; min-width: 0; font: 13px/1.5 var(--font-code, monospace); min-height: 38px;
        background: var(--input-bg); border-radius: var(--field-radius); resize: vertical;
    }
    /* Keep one argument / variable per visual line while editing. */
    .external-profile-editor textarea { white-space: pre; overflow-wrap: normal; overflow-x: auto; }
    .external-profile-editor input::placeholder {
        font-family: var(--font-interface);
        font-size: var(--text-panel);
        color: var(--muted);
        opacity: 1;
    }
    .external-profile-actions { display: flex; flex-wrap: wrap; align-items: center; gap: 10px; }
    .external-profile-actions [role=status] { color: var(--success); font-weight: 500; }
    @media (max-width: 760px), (pointer: coarse) {
        .external-profile-bar button, .external-profile-editor button, .external-profile-editor input { min-height: 44px; }
        .external-profile-editor input, .external-profile-editor textarea { font-size: 16px; }
        .external-profile-editor { scroll-margin-block-end: var(--mobile-navigation-clearance, 8px); }
    }
    :global(:root[data-appearance='dark']) .external-agent-card, :global(:root[data-appearance='dark']) .external-agent-card[data-agent='codex'] { --agent-tone: #2dd4bf; }
    :global(:root[data-appearance='dark']) .external-agent-card[data-agent='claude_code'] { --agent-tone: #e88b68; }
    :global(:root[data-appearance='dark']) .external-agent-card[data-agent='antigravity'] { --agent-tone: #818cf8; }
    :global(:root[data-appearance='dark']) .external-agent-card[data-agent='opencode'] { --agent-tone: #a5b4fc; }
    :global(:root[data-appearance='dark']) .external-agent-card[data-agent='dsh'] { --agent-tone: #7c94ff; }
    :global(:root[data-appearance='dark']) .external-agent-card[data-agent='cursor_agent'] { --agent-tone: #38bdf8; }
    :global(:root[data-appearance='dark']) .external-agent-card[data-agent='kimi_code'] { --agent-tone: #22d3ee; }
    :global(:root[data-appearance='dark']) .external-agent-card[data-agent='qwen_code'] { --agent-tone: #c084fc; }
    :global(:root[data-appearance='dark']) .external-agent-card[data-agent='copilot_cli'] { --agent-tone: #60a5fa; }
    :global(:root[data-appearance='dark']) .external-agent-card[data-agent='goose'] { --agent-tone: #fbbf24; }
    @media (prefers-color-scheme: dark) {
        :global(:root:not([data-appearance='light'])) .external-agent-card, :global(:root:not([data-appearance='light'])) .external-agent-card[data-agent='codex'] { --agent-tone: #2dd4bf; }
        :global(:root:not([data-appearance='light'])) .external-agent-card[data-agent='claude_code'] { --agent-tone: #e88b68; }
        :global(:root:not([data-appearance='light'])) .external-agent-card[data-agent='antigravity'] { --agent-tone: #818cf8; }
        :global(:root:not([data-appearance='light'])) .external-agent-card[data-agent='opencode'] { --agent-tone: #a5b4fc; }
        :global(:root:not([data-appearance='light'])) .external-agent-card[data-agent='dsh'] { --agent-tone: #7c94ff; }
        :global(:root:not([data-appearance='light'])) .external-agent-card[data-agent='cursor_agent'] { --agent-tone: #38bdf8; }
        :global(:root:not([data-appearance='light'])) .external-agent-card[data-agent='kimi_code'] { --agent-tone: #22d3ee; }
        :global(:root:not([data-appearance='light'])) .external-agent-card[data-agent='qwen_code'] { --agent-tone: #c084fc; }
        :global(:root:not([data-appearance='light'])) .external-agent-card[data-agent='copilot_cli'] { --agent-tone: #60a5fa; }
        :global(:root:not([data-appearance='light'])) .external-agent-card[data-agent='goose'] { --agent-tone: #fbbf24; }
    }
    @keyframes agentCardEnter { from { opacity: 0; transform: translateY(8px); } to { opacity: 1; transform: translateY(0); } }
    @keyframes livePulse { 0%, 100% { opacity: 1; transform: scale(1); } 50% { opacity: 0.45; transform: scale(0.82); } }
    @media (max-width: 900px) { .model-row { grid-template-columns: minmax(0, 1fr); } .model-row > .actions { justify-content: flex-start; max-width: none; margin-top: 4px; } }
    @media (max-width: 760px) { .models-header { padding: 14px 18px 18px; gap: 12px; } .models-header h1 { font-size: 1.5rem; } .models-content { padding: 0 18px 32px; } .models-header-actions { width: 100%; } .models-toolbar-actions { width: 100%; } .default-model-picker { flex: 1 1 200px; padding-inline: 0; } .models-toolbar-actions:has(> :nth-child(3)) .default-model-picker { flex-basis: 100%; } .models-toolbar-actions:has(> :nth-child(3)) :is(button, a.button) { flex: 1 1 auto; justify-content: center; } .default-model-picker select { flex: 1; max-width: none; min-height: 44px; } .model-row { padding: 14px; } dialog { padding: 20px 16px; } }
    @media (pointer: coarse), (max-width: 760px) { .default-model-picker select, .models-toggle-btn, .models-toolbar-actions :is(button, a.button), .models-header-actions a.button, .effort-chip, .external-model-btn { min-height: 44px; } .copy-pill { width: 44px; height: 44px; min-width: 44px; min-height: 44px; } }
    .models-content.mobile-section {
        padding-inline: var(--mobile-gutter, 16px); gap: 16px;
    }
    .mobile-section .models-toolbar { padding-bottom: 0; border-bottom: 0; }
    .mobile-section .models-toolbar-actions:empty { display: none; }
    .mobile-section .models-toolbar > .tabs {
        width: 100%; gap: 0; border-radius: 0; border: none; border-bottom: 1px solid var(--hairline);
        padding: 0; background: transparent; box-shadow: none;
    }
    .mobile-section .models-toolbar > .tabs button {
        min-width: 0; min-height: 44px; padding: 6px 3px;
        font-size: .875rem; font-weight: 550; white-space: normal; overflow-wrap: anywhere; text-wrap: balance;
        background: transparent; border: 0; border-radius: 8px; color: var(--content-muted); box-shadow: none;
    }
    .mobile-section .models-toolbar > .tabs button[aria-selected='true'] { color: var(--content); }
    .mobile-section > [role='tabpanel']:not([hidden]) { animation: connectionPaneIn var(--motion-base) ease-out; }
</style>
