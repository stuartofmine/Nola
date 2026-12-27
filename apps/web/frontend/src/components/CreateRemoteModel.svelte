<script lang="ts">
    import { onDestroy, tick } from 'svelte';
    import { api } from '../lib/api';
    import PrototypeIcon from './PrototypeIcon.svelte';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    import { workspaceDialog, workspaceUnloadScope } from '../lib/workspacePageLocation';
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    import { locale, t } from '../lib/i18n';
    import { importExecutionCapabilities, type RemoteProfile } from '../lib/modelProfiles';
    import { providerPresetsFromCore, validEndpointURL, type ModelProviderPreset } from '../lib/modelEndpoints';
    import { isValidCredentialToken } from '../lib/endpointCredentials';
    import { newSourceId } from '../lib/dataSources';
    import type { ConfirmationHandle } from '../lib/confirmation';

    const ownDialog = workspaceDialog();
    const acceptsWorkspaceUnload = workspaceUnloadScope();
    const uses = ['chat', 'retrieval', 'issue_repair', 'sensitive_data'];
    const executionFlags = [
        ['toolCalls', 'remote.execution.tool_calls'],
        ['imageInput', 'remote.execution.image_input'],
        ['reasoning', 'remote.execution.reasoning'],
        ['samplingParameters', 'remote.execution.sampling'],
    ] as const;
    let providerPresets = $state<ModelProviderPreset[]>([]);
    let presetLoadFailed = $state(false);
    let presetRequest: AbortController | undefined;
    let discoveryRequest: AbortController | undefined;

    async function loadPresets() {
        if (providerPresets.length || presetRequest) return;
        presetLoadFailed = false;
        const request = presetRequest = new AbortController();
        try {
            const catalog = await api<{ presets: ModelProviderPreset[] }>('/api/model-profiles/presets', { signal: request.signal });
            if (!request.signal.aborted) providerPresets = providerPresetsFromCore(catalog);
        } catch {
            if (!request.signal.aborted) presetLoadFailed = true;
        } finally {
            if (request === presetRequest) presetRequest = undefined;
        }
    }

    const keyFieldId = $props.id();
    let keyCleared = $state(false);

    let { profiles, stageOnly, onCreate }: { profiles: RemoteProfile[]; stageOnly: boolean; onCreate: (profile: RemoteProfile, apiKey?: string) => Promise<string | null> } = $props();
    let dialog: HTMLDialogElement;
    let confirmation: ConfirmationHandle;
    let endpointId = $state(''), endpointName = $state(''), baseURL = $state(''), apiKey = $state('');
    let showApiKey = $state(false), wireProtocol = $state('chat_completions'), modelName = $state(''), displayName = $state('');
    let priority = $state(50), temperature = $state<number | null>(null), topP = $state<number | null>(null), topK = $state<number | null>(null);
    let capabilities = $state<string[]>(['chat']);
    let executionCapabilities = $state(importExecutionCapabilities());
    let reasoningTouched = $state(false);
    let modelFromList = false;
    let discovering = $state(false), discoverError = $state(''), discoverSearch = $state('');
    type CatalogEntry = { model_id: string; display_name?: string; context_window?: number; execution_capabilities?: Record<string, unknown> };
    let discoveredCatalog = $state<CatalogEntry[]>([]);
    let advancedOpen = $state(false), opened = $state(false), baseline = $state(''), saving = $state(false), submitError = $state('');

    function inferReasoningFromModelId(id: string): boolean {
        const lower = id.trim().toLowerCase();
        const base = lower.split('/').pop() ?? lower;
        if (['o1', 'o3', 'o4'].includes(base)) return true;
        return ['o1-', 'o3-', 'o4-', 'gpt-5', 'gpt-6', 'qwq', 'qwen3', 'qwen-3', 'claude-3-7', 'claude-3.7', 'claude-4', 'claude-opus-4', 'claude-sonnet-4', 'gemini-2.5', 'gemini-3', 'gemini-4', 'glm-4.5', 'glm-4.6', 'glm-4.7', 'glm-5', 'minimax-m2', 'grok-3-mini', 'grok-4', 'gpt-oss', 'doubao-seed', 'magistral'].some(p => base.startsWith(p))
            || ['deepseek-r1', 'deepseek-reasoner', 'deepseek-v3.2', 'kimi-k2.5', 'kimi-k2-thinking', 'thinking', '-r1'].some(s => base.includes(s));
    }

    function invalidateDiscovery() {
        discoveryRequest?.abort();
        discoveryRequest = undefined;
        discovering = false;
        discoverError = '';
        discoverSearch = '';
        discoveredCatalog = [];
    }

    function cancelRequests() {
        presetRequest?.abort();
        presetRequest = undefined;
        invalidateDiscovery();
    }
    onDestroy(cancelRequests);

    async function fetchDiscoveredModels() {
        if (discovering || needsKey || apiKeyInvalid || !validEndpointURL(baseURL)) return;
        const request = discoveryRequest = new AbortController();
        discovering = true;
        discoverError = '';
        try {
            const data = await api<{ catalog?: CatalogEntry[]; models?: string[] }>('/api/model-endpoints/discover', {
                method: 'POST', signal: request.signal,
                body: JSON.stringify({
                    base_url: baseURL.trim(),
                    wire_protocol: wireProtocol,
                    api_key: apiKey.trim(),
                    endpoint_id: endpointId || undefined,
                }),
            });
            if (request.signal.aborted) return;
            const rows = data.catalog ?? data.models?.map(model_id => ({ model_id }));
            if (!Array.isArray(rows) || !rows.every(row => typeof row?.model_id === 'string' && row.model_id.trim())) {
                throw new Error('Invalid model catalog');
            }
            const existing = new Set(profiles.filter(p => p.endpoint.id === endpointId).map(p => p.modelName.toLowerCase()));
            discoveredCatalog = [...new Map(rows.map(row => [row.model_id, row])).values()]
                .filter(row => !existing.has(row.model_id.toLowerCase()));
            discoverSearch = '';
            if (discoveredCatalog.length) keyCleared = false;
            if (!discoveredCatalog.length) discoverError = t($locale, rows.length ? 'remote.discovery_empty' : 'remote.no_results_manual');
            else if (discoveredCatalog.length === 1 && !modelName.trim()) selectDiscoveredModel(discoveredCatalog[0]);
        } catch {
            if (!request.signal.aborted) discoverError = t($locale, 'remote.refresh_failed');
        } finally {
            if (discoveryRequest === request) {
                discovering = false;
                await tick();
                if (discoveryRequest === request) {
                    dialog.querySelector('[data-discovery-result]')?.scrollIntoView({ block: 'nearest' });
                    discoveryRequest = undefined;
                }
            }
        }
    }

    function selectDiscoveredModel(entry: CatalogEntry) {
        modelName = entry.model_id;
        modelFromList = true;
        const caps = entry.execution_capabilities;
        if (caps && typeof caps === 'object') {
            executionCapabilities = {
                toolCalls: typeof caps.tool_calls === 'boolean' ? caps.tool_calls : executionCapabilities.toolCalls,
                imageInput: typeof caps.image_input === 'boolean' ? caps.image_input : executionCapabilities.imageInput,
                reasoning: typeof caps.reasoning === 'boolean' ? caps.reasoning : executionCapabilities.reasoning,
                samplingParameters: typeof caps.sampling_parameters === 'boolean' ? caps.sampling_parameters : executionCapabilities.samplingParameters,
            };
            reasoningTouched = true;
        } else if (!reasoningTouched) {
            executionCapabilities = { ...executionCapabilities, reasoning: inferReasoningFromModelId(entry.model_id) };
        }
    }

    const filteredDiscovered = $derived.by(() => {
        const q = discoverSearch.trim().toLowerCase();
        if (!q) return discoveredCatalog.slice(0, 60);
        return discoveredCatalog.filter(m => m.model_id.toLowerCase().includes(q) || (m.display_name ?? '').toLowerCase().includes(q)).slice(0, 60);
    });

    const suggestedEndpointName = $derived(validEndpointURL(baseURL) ? new URL(baseURL.trim()).host : '');
    const draftSnapshot = () => JSON.stringify([endpointId, endpointName, baseURL, apiKey, wireProtocol, modelName, displayName, priority, temperature, topP, topK, capabilities, executionCapabilities]);
    const dirty = $derived(opened && draftSnapshot() !== baseline);
    const activePreset = $derived(providerPresets.find(p => p.id !== 'custom' && p.endpoint === baseURL.trim() && p.wire === wireProtocol));
    const needsKey = $derived(!endpointId && !!activePreset?.requires_api_key && !apiKey.trim());
    const activePresetHint = $derived(activePreset?.default_model ?? '');
    const activeSuggestedModels = $derived(activePreset?.suggested_models ?? []);

    function resetRoute() {
        if (modelFromList) {
            modelName = '';
            modelFromList = false;
            executionCapabilities = importExecutionCapabilities();
            reasoningTouched = false;
        }
        invalidateDiscovery();
        submitError = '';
    }

    function changeAddress(value: string) {
        if (baseURL.trim() !== value.trim()) {
            if (activePreset?.title === endpointName) endpointName = '';
            resetRoute();
            showApiKey = false;
            if (apiKey) {
                apiKey = '';
                keyCleared = true;
            }
        }
        baseURL = value;
    }

    function applyPreset(id: string) {
        const preset = providerPresets.find(p => p.id === id);
        if (!preset || activePreset?.id === id) return;
        const usesDefaultName = !endpointName.trim() || activePreset?.title === endpointName;
        if (wireProtocol !== preset.wire && baseURL.trim() === preset.endpoint) resetRoute();
        changeAddress(preset.endpoint);
        if (usesDefaultName) endpointName = id === 'custom' ? '' : preset.title;
        wireProtocol = preset.wire;
    }

    const priorityInvalid = $derived(!Number.isSafeInteger(priority) || priority < 0 || priority > 100);
    const duplicateModel = $derived(Boolean(modelName.trim()) && profiles.some(p => p.endpoint.id === endpointId && p.modelName.toLowerCase() === modelName.trim().toLowerCase()));
    const apiKeyInvalid = $derived(!endpointId && Boolean(apiKey.trim()) && !isValidCredentialToken(apiKey));
    const validationErrorKey = $derived.by(() => {
        if (!endpointId && !validEndpointURL(baseURL)) return 'remote.validation_url';
        if (apiKeyInvalid) return 'credential.invalidToken';
        if (!modelName.trim()) return 'remote.validation_model_id';
        if (duplicateModel) return 'remote.validation_duplicate_model';
        if (!capabilities.some(v => v !== 'sensitive_data')) return 'remote.validation_capabilities';
        if (priorityInvalid) return 'remote.validation_priority';
        return null;
    });
    const valid = $derived(!needsKey && validationErrorKey === null);
    const visibleError = $derived(validationErrorKey === 'remote.validation_url' && !baseURL.trim() ||
        validationErrorKey === 'remote.validation_model_id' && !modelName.trim() ? null : validationErrorKey);

    $effect(() => { if (opened && priorityInvalid) advancedOpen = true; });

    export function open(endpoint?: RemoteProfile['endpoint'], initialModelName = '', initialEndpointName = '') {
        endpointId = endpoint?.id ?? ''; endpointName = endpoint?.name ?? initialEndpointName;
        baseURL = endpoint?.baseURL ?? ''; apiKey = ''; showApiKey = false;
        wireProtocol = endpoint?.wireProtocol ?? 'chat_completions';
        modelName = initialModelName; modelFromList = false; displayName = ''; priority = 50;
        temperature = null; topP = null; topK = null; capabilities = ['chat'];
        executionCapabilities = importExecutionCapabilities();
        reasoningTouched = false;
        cancelRequests();
        void loadPresets();
        advancedOpen = false; keyCleared = false; submitError = ''; baseline = draftSnapshot(); opened = true;
        void tick().then(() => {
            if (!opened || !dialog?.isConnected || dialog.open) return;
            dialog.showModal();
            dialog.querySelector<HTMLElement>(endpointId ? 'input[data-model-id]' : '[data-provider-select]')?.focus({ preventScroll: true });
        });
    }

    async function close(event?: Event) {
        event?.preventDefault();
        if (saving) return;
        if (dirty && !await confirmation.ask({
            title: t($locale, 'remote.discard_title'), description: t($locale, 'remote.discard_body'),
            confirmLabel: t($locale, 'models.discard'), cancelLabel: t($locale, 'models.continueEditing'), destructive: true,
        })) return;
        cancelRequests();
        apiKey = ''; dialog.close(); opened = false;
    }

    async function save(event: SubmitEvent) {
        event.preventDefault();
        if (saving) return;
        submitError = '';
        if (!valid) { if (priorityInvalid) advancedOpen = true; return; }
        const existingEndpoint = profiles.find(p => p.endpoint.id === endpointId)?.endpoint;
        const endpoint = existingEndpoint ? { ...existingEndpoint } : {
            id: newSourceId(), name: endpointName.trim() || suggestedEndpointName, baseURL: baseURL.trim(), wireProtocol,
            enabled: true, order: new Set(profiles.map(p => p.endpoint.id)).size,
        };
        const resolvedCaps = reasoningTouched
            ? { ...executionCapabilities }
            : { ...executionCapabilities, reasoning: inferReasoningFromModelId(modelName) };
        const profile: RemoteProfile = {
            id: newSourceId(), provider: 'openai-compatible', displayName: displayName.trim() || modelName.trim(),
            modelName: modelName.trim(), revision: 0, enabled: true, selected: false, priority, endpoint,
            order: profiles.filter(p => p.endpoint.id === endpoint.id).length,
            capabilities: [...capabilities], executionCapabilities: resolvedCaps, reasoning: null,
            parameters: { temperature, topP, topK, maxOutputTokens: 16384, presencePenalty: 0, frequencyPenalty: 0, seed: null, stopSequences: '' },
        };
        saving = true;
        discoveryRequest?.abort();
        try {
            const failure = await onCreate(profile, (!endpointId ? apiKey.trim() : '') || undefined);
            if (failure) { submitError = failure; return; }
            cancelRequests();
            apiKey = ''; dialog.close(); opened = false;
        } catch {
            submitError = t($locale, 'remote.create_error');
        } finally { saving = false; }
    }

    function setSampling(setter: (v: number | null) => void, event: Event & { currentTarget: HTMLInputElement }) {
        const raw = event.currentTarget.value;
        setter(raw === '' ? null : event.currentTarget.valueAsNumber);
        if (raw !== '' && !executionCapabilities.samplingParameters) executionCapabilities.samplingParameters = true;
    }
</script>

{#snippet samplingInput(labelKey: string, val: number | null, setter: (v: number | null) => void, min: number, max: number, step: string)}
    <label>{t($locale, labelKey)}<input type="number" value={val == null ? '' : val} placeholder={t($locale, 'models.samplingDefaultPlaceholder')} oninput={e => setSampling(setter, e)} {min} {max} {step} /></label>
{/snippet}

<svelte:window onbeforeunload={event => { if (acceptsWorkspaceUnload(event) && dirty) { event.preventDefault(); event.returnValue = ''; } }} />
<ConfirmationDialog bind:this={confirmation} />
<dialog data-testid="model-create" use:ownDialog use:dialogBackdropDismiss={() => void close()} bind:this={dialog} oncancel={close} aria-label={t($locale, endpointId ? 'remote.add_model' : 'remote.add_endpoint_model')}>
    <form onsubmit={save} aria-busy={saving}>
        <header><h2>{t($locale, endpointId ? 'remote.add_model' : 'remote.add_endpoint_model')}</h2><button type="button" class="close" disabled={saving} aria-label={t($locale, 'shell.cancel')} onclick={() => close()}><PrototypeIcon name="close" /></button></header>
        <div class="fields" inert={saving}>
            {#if !endpointId}
                {#if presetLoadFailed}
                    <div class="preset-error" role="status">
                        <span>{t($locale, 'remote.presets_unavailable')}</span>
                        <button type="button" onclick={() => void loadPresets()}>{t($locale, 'shell.retry')}</button>
                    </div>
                {:else}
                    <label class="step-group-label">1. {t($locale, 'remote.presets')}
                        <select data-provider-select disabled={!providerPresets.length}
                            value={activePreset?.id ?? 'custom'} onchange={event => applyPreset(event.currentTarget.value)}>
                            {#if !providerPresets.length}
                                <option value="custom">{t($locale, 'chatPage.loading')}</option>
                            {/if}
                            {#each providerPresets as preset (preset.id)}
                                <option value={preset.id}>{preset.id === 'custom' ? t($locale, 'remote.preset.custom') : preset.title}</option>
                            {/each}
                        </select>
                    </label>
                {/if}
                <div class="step-group-label">2. {t($locale, 'remote.endpoint_setup')}</div>
                <div class="endpoint-fields">
                    <label>{t($locale, 'remote.endpoint_name')}<input data-endpoint-name bind:value={endpointName} maxlength="512" placeholder={suggestedEndpointName || t($locale, 'remote.provider_name_hint')} /></label>
                    <label>{t($locale, 'remote.base_url')}<input type="url" value={baseURL} oninput={event => changeAddress(event.currentTarget.value)} placeholder="https://api.example.com/v1" autocapitalize="none" spellcheck="false" required /></label>
                    <div class="secret-field">
                        <label for={keyFieldId}>{t($locale, activePreset?.requires_api_key ? 'remote.api_key' : 'remote.api_key_optional')}</label>
                        <div class="secret-input-row">
                            <input id={keyFieldId} type={showApiKey ? 'text' : 'password'} bind:value={apiKey}
                                oninput={() => { keyCleared = false; invalidateDiscovery(); }} autocomplete="new-password" autocapitalize="none" spellcheck="false"
                                aria-describedby={keyFieldId + '-info'} placeholder={activePreset?.id === 'ollama' ? t($locale, 'remote.ollama_optional') : ''} />
                            <button type="button" class="toggle-secret-btn" aria-controls={keyFieldId}
                                onclick={() => (showApiKey = !showApiKey)}>{t($locale, showApiKey ? 'shell.login.hide' : 'shell.login.show')}</button>
                        </div>
                        <p id={keyFieldId + '-info'} role="status" class:key-notice={keyCleared} class:key-guide={needsKey && !keyCleared}>
                            {t($locale, keyCleared ? 'remote.key_cleared' : needsKey ? 'remote.key_needed' : 'remote.api_key_placeholder')}
                        </p>
                    </div>
                </div>
                <div class="step-group-label">3. {t($locale, 'remote.choose_model')}</div>
            {:else}
                <p class="muted">{endpointName} · {baseURL}</p>
            {/if}
            {#if activeSuggestedModels.length > 0 && !discoveredCatalog.length}
                <div class="suggested-models" role="group" aria-label={t($locale, 'remote.quick_models')}>
                    <span class="presets-label">{t($locale, 'remote.quick_models')}</span>
                    {#each activeSuggestedModels as m (m)}
                        <button type="button" class="preset-chip" aria-pressed={modelName.trim() === m} onclick={() => selectDiscoveredModel({ model_id: m })}>{m}</button>
                    {/each}
                </div>
            {/if}
            <label>{t($locale, 'remote.model_id')}
                <div class="secret-input-row model-id-row">
                    <input data-model-id bind:value={modelName} oninput={() => (modelFromList = false)} autocapitalize="none" spellcheck="false" maxlength="512" placeholder={activePresetHint || t($locale, 'remote.model_id_hint')} required />
                    {#if validEndpointURL(baseURL)}
                        <button type="button" class="toggle-secret-btn" data-model-discover disabled={discovering || saving || needsKey || apiKeyInvalid} onclick={() => void fetchDiscoveredModels()}>
                            {discovering ? t($locale, 'chatPage.loading') : t($locale, 'remote.refresh_models')}
                        </button>
                    {/if}
                </div>
            </label>
            {#if discoverError}
                <p class="validation-hint" data-discovery-result role="alert">{discoverError}</p>
            {:else if discoveredCatalog.length > 0}
                <div class="discovered-box" data-discovery-result>
                    <strong role="status">{t($locale, 'remote.discovery_count', { count: discoveredCatalog.length })}</strong>
                    {#if discoveredCatalog.length > 8}
                        <input type="search" bind:value={discoverSearch} placeholder={t($locale, 'models.searchPlaceholder')} aria-label={t($locale, 'models.searchPlaceholder')} />
                    {/if}
                    <div class="suggested-models" role="group" aria-label={t($locale, 'remote.choose_model')}>
                        {#each filteredDiscovered as item (item.model_id)}
                            <button type="button" class="preset-chip" aria-pressed={modelName.trim() === item.model_id} onclick={() => selectDiscoveredModel(item)}>
                                {item.model_id}{#if item.context_window} · {Math.round(item.context_window / 1000)}k{/if}
                            </button>
                        {:else}
                            <span role="status">{t($locale, 'remote.no_matches')}</span>
                        {/each}
                    </div>
                </div>
            {/if}
            <details class="disclosure" bind:open={advancedOpen}>
                <summary>{t($locale, 'remote.advanced')}</summary>
                <div class="advanced-fields">
                    <label>{t($locale, 'remote.display_name')}<input bind:value={displayName} maxlength="512" placeholder={modelName} /></label>
                    <div class="uses"><span>{t($locale, 'remote.capabilities_hint')}</span>{#each uses as use}<label><input type="checkbox" value={use} bind:group={capabilities} />{t($locale, `remote.capability.${use}`)}</label>{/each}</div>
                    <div class="uses"><span>{t($locale, 'remote.execution_capabilities_hint')}</span>
                        {#each executionFlags as [key, labelKey]}
                            <label><input type="checkbox" bind:checked={executionCapabilities[key]} onchange={() => { if (key === 'reasoning') reasoningTouched = true; }} />{t($locale, labelKey)}</label>
                        {/each}
                    </div>
                    <p class="muted">{t($locale, 'remote.execution_confirm_add')}</p>
                    {#if !endpointId}
                        <label>{t($locale, 'remote.protocol')}<select value={wireProtocol} onchange={e => { resetRoute(); wireProtocol = e.currentTarget.value; }}><option value="chat_completions">Chat Completions</option><option value="responses">Responses</option><option value="anthropic">Anthropic Messages</option><option value="gemini">Google Gemini</option></select></label>
                    {/if}
                    {@render samplingInput('models.temperature', temperature, v => (temperature = v), 0, 2, 'any')}
                    {@render samplingInput('modelDisplay.topP', topP, v => (topP = v), 0, 1, 'any')}
                    {@render samplingInput('modelDisplay.topK', topK, v => (topK = v), 1, 1000, '1')}
                    <label>{t($locale, 'remote.priority')}<input type="number" bind:value={priority} min="0" max="100" step="1" required /></label>
                    {#if wireProtocol === 'chat_completions'}
                        <label>{t($locale, 'remote.execution.output_field')}
                            <select bind:value={executionCapabilities.chatOutputTokenField}>
                                <option value="auto">{t($locale, 'remote.execution.output_auto')}</option>
                                <option value="max_tokens">max_tokens</option>
                                <option value="max_completion_tokens">max_completion_tokens</option>
                            </select>
                        </label>
                    {/if}
                </div>
            </details>
        </div>
        {#if submitError}<p class="validation-hint" role="alert">{submitError}</p>
        {:else if visibleError && opened}<p class="validation-hint" role="status">{t($locale, visibleError)}</p>{/if}
        <div class="actions"><button type="button" disabled={saving} onclick={() => close()}>{t($locale, 'shell.cancel')}</button><button class="primary" disabled={saving || !valid}>{t($locale, saving ? 'models.saving' : stageOnly ? 'remote.stage_changes' : 'remote.add_model')}</button></div>
    </form>
</dialog>
<style>
    dialog { overflow: hidden; border-radius: var(--panel-radius); padding: 0; }
    dialog form { display: flex; flex-direction: column; gap: 0; max-height: calc(100dvh - 36px); }
    header, .actions, form > .validation-hint { flex: none; padding-inline: 20px; }
    header {
        display: flex; align-items: center; justify-content: space-between; gap: 12px;
        padding-block: 7px; border-bottom: 1px solid var(--row-divider);
    }
    header h2 { margin: 0; font-size: 1rem; line-height: 1.4; }
    .close { display: grid; place-items: center; width: 44px; min-height: 44px; padding: 0; margin-inline-end: -8px; border-color: transparent; background: transparent; box-shadow: none; }
    .close:hover:not(:disabled) { border-color: transparent; background: var(--row-hover); }
    .actions { padding-block: 12px; border-top: 1px solid var(--row-divider); }
    .actions button { min-height: 34px; }
    .fields {
        flex: 1 1 auto; min-height: 0; overflow: auto; display: grid;
        grid-template-columns: minmax(0, 1fr); grid-auto-rows: max-content;
        gap: 12px; padding: 16px 20px; scroll-padding-block: 16px; overscroll-behavior: contain;
    }
    .endpoint-fields {
        display: grid; grid-template-columns: minmax(0, 1fr); gap: 12px;
        padding: 14px; border-radius: var(--panel-radius); background: var(--group-bg);
    }
    .fields label { gap: 6px; font-size: var(--text-panel); }
    .fields :is(input:not([type="checkbox"]), select) { min-height: 38px; border-radius: var(--field-radius); }
    .fields details > summary { min-height: 44px; background: var(--group-bg); border-radius: var(--field-radius); }
    .fields details > summary:hover { background: var(--row-hover); }
    .secret-input-row { display: flex; align-items: center; gap: 8px }
    .secret-input-row input { flex: 1; min-width: 0 }
    .toggle-secret-btn { flex: none; white-space: nowrap }
    .validation-hint { margin: 0; color: var(--warning); font-size: 12.5px; overflow-wrap: anywhere }
    .secret-field { display: grid; gap: 6px; min-width: 0 }
    .secret-field p { margin: 0; color: var(--muted); font-size: 12px; line-height: 1.45 }
    .secret-field p.key-notice { color: var(--warning) }
    .secret-field p.key-guide, .secret-field p.key-notice { font-size: .875rem }
    .secret-field p.key-guide { color: var(--content) }
    .preset-error { display: flex; align-items: center; gap: 8px; font-size: .875rem }
    .preset-error button { flex: none }
    .fields .step-group-label { font-size: var(--text-section); font-weight: 600; color: var(--content); margin-top: 4px; }
    .fields .step-group-label select { min-height: 42px; font-size: var(--text-panel); font-weight: 500; }
    @media (min-width: 520px) {
        .fields label.step-group-label {
            grid-template-columns: minmax(0, 1fr) minmax(0, 54%); align-items: center;
            background: var(--group-bg); border-radius: var(--field-radius); padding-inline: 14px 6px;
        }
        .fields .step-group-label select {
            border-color: transparent; background-color: transparent; box-shadow: none;
            text-align: end; text-align-last: end; text-overflow: ellipsis;
        }
        .fields .step-group-label select:not(:disabled):hover { background-color: var(--row-hover); }
        .fields .step-group-label select:focus-visible { background-color: var(--input-bg); border-color: var(--input-focus-border); }
    }
    .suggested-models { display: flex; flex-wrap: wrap; gap: 6px; align-items: center }
    .discovered-box { display: grid; grid-template-columns: minmax(0, 1fr); scroll-margin-block: 5px; gap: 8px; padding: 10px; border-radius: 10px; border: 1px solid var(--hairline); background: var(--panel); max-height: 220px; overflow: auto }
    .presets-label { flex-basis: 100%; font-size: .875rem; font-weight: 600; color: var(--content) }
    .preset-chip { min-height: 34px; padding: 4px 10px; font-size: 12.5px; border-radius: 999px; background: var(--choice-bg); border-color: var(--choice-border); overflow-wrap: anywhere; max-width: 100% }
    .preset-chip[aria-pressed='true'] { background: var(--primary-bg); border-color: var(--primary-border); color: var(--on-primary-btn,var(--on-primary)); font-weight: 600 }
    .preset-chip[aria-pressed='true']:hover:not(:disabled),.preset-chip[aria-pressed='true']:active:not(:disabled) { background: var(--primary-hover-bg); border-color: var(--primary-hover-border); color: var(--on-primary-btn,var(--on-primary)) }
    .advanced-fields { display: grid; gap: 12px; padding-top: 10px }
    .uses { display: flex; flex-wrap: wrap; gap: 8px 12px; font-size: var(--text-panel); }
    .uses span { flex-basis: 100%; color: var(--content); }
    .uses label { display: flex; align-items: center; gap: 5px }
    .uses input { width: auto }
    .muted { color: var(--muted); overflow-wrap: anywhere }
    @media (pointer: coarse), (max-width: 760px) {
        .fields :is(input:not([type="checkbox"]), select), .fields .step-group-label select, .actions button, .preset-chip { min-height: 44px; }
    }
    @media (max-width: 600px) {
        header, .actions, .fields, form > .validation-hint { padding-inline: 16px; }
        .endpoint-fields { padding: 12px; }
        .model-id-row { flex-direction: column; align-items: stretch }
        .model-id-row input { flex: none; width: 100% }
        .model-id-row button { white-space: normal; min-height: 42px }
        .actions { flex-wrap: wrap }
        .actions button { flex: 1 1 auto; white-space: normal }
    }
</style>
