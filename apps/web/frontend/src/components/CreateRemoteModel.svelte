<script lang="ts">
    import { tick } from 'svelte';
    import PrototypeIcon from './PrototypeIcon.svelte';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    import { workspaceDialog, workspaceUnloadScope } from '../lib/workspacePageLocation';
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    import { locale, t } from '../lib/i18n';
    import { importExecutionCapabilities, type RemoteProfile } from '../lib/modelProfiles';
    import { validEndpointURL } from '../lib/modelEndpoints';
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
    const providerPresets = [
        { id: 'openai', label: 'OpenAI', name: 'OpenAI', baseURL: 'https://api.openai.com/v1', wireProtocol: 'responses', modelHint: 'gpt-5.4', suggestedModels: ['gpt-5.4', 'gpt-5.4-mini', 'o3'] },
        { id: 'anthropic', label: 'Anthropic', name: 'Anthropic', baseURL: 'https://api.anthropic.com/v1', wireProtocol: 'anthropic', modelHint: 'claude-sonnet-4-5', suggestedModels: ['claude-sonnet-4-5', 'claude-opus-4-1', 'claude-haiku-3-5'] },
        { id: 'gemini', label: 'Google Gemini', name: 'Google Gemini', baseURL: 'https://generativelanguage.googleapis.com/v1beta', wireProtocol: 'gemini', modelHint: 'gemini-2.5-pro', suggestedModels: ['gemini-2.5-pro', 'gemini-2.5-flash'] },
        { id: 'deepseek', label: 'DeepSeek', name: 'DeepSeek', baseURL: 'https://api.deepseek.com/v1', wireProtocol: 'chat_completions', modelHint: 'deepseek-chat', suggestedModels: ['deepseek-chat', 'deepseek-reasoner'] },
        { id: 'openrouter', label: 'OpenRouter', name: 'OpenRouter', baseURL: 'https://openrouter.ai/api/v1', wireProtocol: 'chat_completions', modelHint: 'openai/gpt-5.4', suggestedModels: ['openai/gpt-5.4', 'anthropic/claude-sonnet-4.5', 'google/gemini-2.5-pro'] },
        { id: 'ollama', label: 'Ollama', name: 'Ollama', baseURL: 'http://127.0.0.1:11434/v1', wireProtocol: 'chat_completions', modelHint: 'llama3.2', suggestedModels: ['llama3.2', 'qwen2.5-coder:14b', 'deepseek-r1:14b'] },
        { id: 'custom', label: '', name: '', baseURL: '', wireProtocol: 'chat_completions', modelHint: '', suggestedModels: [] },
    ] as const;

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
    let advancedOpen = $state(false), opened = $state(false), baseline = $state(''), saving = $state(false), submitError = $state('');

    const suggestedEndpointName = $derived(validEndpointURL(baseURL) ? new URL(baseURL.trim()).host : '');
    const draftSnapshot = () => JSON.stringify([endpointId, endpointName, baseURL, apiKey, wireProtocol, modelName, displayName, priority, temperature, topP, topK, capabilities, executionCapabilities]);
    const dirty = $derived(opened && draftSnapshot() !== baseline);
    const activePreset = $derived(providerPresets.find(p => p.id !== 'custom' && p.baseURL === baseURL.trim() && p.wireProtocol === wireProtocol)?.id ?? 'custom');
    const activePresetObj = $derived(providerPresets.find(p => p.id === activePreset));
    const activePresetHint = $derived(activePresetObj?.modelHint || '');
    const activeSuggestedModels = $derived(activePresetObj?.suggestedModels ?? []);

    function changeAddress(value: string) {
        if (baseURL.trim() !== value.trim()) {
            showApiKey = false;
            if (apiKey) {
                apiKey = '';
                keyCleared = true;
            }
        }
        baseURL = value;
        submitError = '';
    }

    function applyPreset(preset: typeof providerPresets[number]) {
        if (activePreset === preset.id && preset.id !== 'custom') return;
        if (activeSuggestedModels.some(id => id === modelName.trim())) modelName = '';
        changeAddress(preset.baseURL);
        endpointName = preset.name;
        wireProtocol = preset.wireProtocol;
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
    const valid = $derived(validationErrorKey === null);
    const visibleError = $derived(validationErrorKey === 'remote.validation_url' && !baseURL.trim() ||
        validationErrorKey === 'remote.validation_model_id' && !modelName.trim() ? null : validationErrorKey);

    $effect(() => { if (opened && priorityInvalid) advancedOpen = true; });

    export function open(endpoint?: RemoteProfile['endpoint'], initialModelName = '', initialEndpointName = '') {
        endpointId = endpoint?.id ?? ''; endpointName = endpoint?.name ?? initialEndpointName;
        baseURL = endpoint?.baseURL ?? ''; apiKey = ''; showApiKey = false;
        wireProtocol = endpoint?.wireProtocol ?? 'chat_completions';
        modelName = initialModelName; displayName = ''; priority = 50;
        temperature = null; topP = null; topK = null; capabilities = ['chat'];
        executionCapabilities = importExecutionCapabilities();
        advancedOpen = false; keyCleared = false; submitError = ''; baseline = draftSnapshot(); opened = true;
        void tick().then(() => {
            if (!opened || !dialog?.isConnected || dialog.open) return;
            dialog.showModal();
            dialog.querySelector<HTMLInputElement>(endpointId ? 'input[data-model-id]' : 'input[type=url]')?.focus({ preventScroll: true });
        });
    }

    async function close(event?: Event) {
        event?.preventDefault();
        if (saving) return;
        if (dirty && !await confirmation.ask({
            title: t($locale, 'remote.discard_title'), description: t($locale, 'remote.discard_body'),
            confirmLabel: t($locale, 'models.discard'), cancelLabel: t($locale, 'models.continueEditing'), destructive: true,
        })) return;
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
        const profile: RemoteProfile = {
            id: newSourceId(), provider: 'openai-compatible', displayName: displayName.trim() || modelName.trim(),
            modelName: modelName.trim(), revision: 0, enabled: true, selected: false, priority, endpoint,
            order: profiles.filter(p => p.endpoint.id === endpoint.id).length,
            capabilities: [...capabilities], executionCapabilities: { ...executionCapabilities }, reasoning: null,
            parameters: { temperature, topP, topK, maxOutputTokens: 16384, presencePenalty: 0, frequencyPenalty: 0, seed: null, stopSequences: '' },
        };
        saving = true;
        try {
            const failure = await onCreate(profile, (!endpointId ? apiKey.trim() : '') || undefined);
            if (failure) { submitError = failure; return; }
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
                <div class="presets" role="group" aria-label={t($locale, 'remote.presets')}>
                    <span class="presets-label">1. {t($locale, 'remote.presets')}</span>
                    {#each providerPresets as preset (preset.id)}
                        <button type="button" data-provider={preset.id} class="preset-chip" aria-pressed={activePreset === preset.id} onclick={() => applyPreset(preset)}>{preset.label || t($locale, 'remote.preset.custom')}</button>
                    {/each}
                </div>
                <div class="step-group-label">2. {t($locale, 'remote.endpoint_setup')}</div>
                <label>{t($locale, 'remote.endpoint_name')}<input bind:value={endpointName} maxlength="512" placeholder={suggestedEndpointName || t($locale, 'remote.provider_name_hint')} /></label>
                <label>{t($locale, 'remote.base_url')}<input type="url" value={baseURL} oninput={event => changeAddress(event.currentTarget.value)} placeholder="https://api.example.com/v1" autocapitalize="none" spellcheck="false" required /></label>
                <div class="secret-field">
                    <label for={keyFieldId}>{t($locale, 'remote.api_key_optional')}</label>
                    <div class="secret-input-row">
                        <input id={keyFieldId} type={showApiKey ? 'text' : 'password'} bind:value={apiKey}
                            oninput={() => (keyCleared = false)} autocomplete="new-password" autocapitalize="none" spellcheck="false"
                            aria-describedby={keyFieldId + '-info'} placeholder={activePreset === 'ollama' ? t($locale, 'remote.ollama_optional') : ''} />
                        <button type="button" class="toggle-secret-btn" aria-controls={keyFieldId}
                            onclick={() => (showApiKey = !showApiKey)}>{t($locale, showApiKey ? 'shell.login.hide' : 'shell.login.show')}</button>
                    </div>
                    <p id={keyFieldId + '-info'} role="status" class:key-notice={keyCleared}>
                        {t($locale, keyCleared ? 'remote.key_cleared' : 'remote.api_key_placeholder')}
                    </p>
                </div>
                <div class="step-group-label">3. {t($locale, 'remote.choose_model')}</div>
            {:else}
                <p class="muted">{endpointName} · {baseURL}</p>
            {/if}
            {#if activeSuggestedModels.length > 0}
                <div class="suggested-models" role="group" aria-label={t($locale, 'remote.quick_models')}>
                    <span class="presets-label">{t($locale, 'remote.quick_models')}</span>
                    {#each activeSuggestedModels as m (m)}
                        <button type="button" class="preset-chip" aria-pressed={modelName.trim() === m} onclick={() => (modelName = m)}>{m}</button>
                    {/each}
                </div>
            {/if}
            <label>{t($locale, 'remote.model_id')}<input data-model-id bind:value={modelName} autocapitalize="none" spellcheck="false" maxlength="512" placeholder={activePresetHint || t($locale, 'remote.model_id_hint')} required /></label>
            <details class="disclosure" bind:open={advancedOpen}>
                <summary>{t($locale, 'remote.advanced')}</summary>
                <div class="advanced-fields">
                    <label>{t($locale, 'remote.display_name')}<input bind:value={displayName} maxlength="512" placeholder={modelName} /></label>
                    <div class="uses"><span>{t($locale, 'remote.capabilities_hint')}</span>{#each uses as use}<label><input type="checkbox" value={use} bind:group={capabilities} />{t($locale, `remote.capability.${use}`)}</label>{/each}</div>
                    <div class="uses"><span>{t($locale, 'remote.execution_capabilities_hint')}</span>
                        {#each executionFlags as [key, labelKey]}
                            <label><input type="checkbox" bind:checked={executionCapabilities[key]} />{t($locale, labelKey)}</label>
                        {/each}
                    </div>
                    <p class="muted">{t($locale, 'remote.execution_confirm_add')}</p>
                    {#if !endpointId}
                        <label>{t($locale, 'remote.protocol')}<select bind:value={wireProtocol}><option value="chat_completions">Chat Completions</option><option value="responses">Responses</option><option value="anthropic">Anthropic Messages</option><option value="gemini">Google Gemini</option></select></label>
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
    dialog { overflow: hidden }
    dialog form { display: flex; flex-direction: column; gap: 16px; max-height: calc(100dvh - 96px) }
    header { display: flex; justify-content: space-between; align-items: center; gap: 16px }
    header h2 { margin: 0 }
    .close { display: grid; place-items: center; width: 44px; min-height: 44px; padding: 0; border-color: transparent; background: transparent }
    .close:hover:not(:disabled) { border-color: transparent }
    header,.actions,form>.validation-hint { flex: none }
    .fields { flex: 1; min-height: 0; overflow: auto; display: grid; grid-template-columns: minmax(0,1fr); gap: 12px; padding: 4px; margin: -4px; min-inline-size: 0; overscroll-behavior: contain }
    .secret-input-row { display: flex; align-items: center; gap: 8px }
    .secret-input-row input { flex: 1; min-width: 0 }
    .toggle-secret-btn { flex: none; white-space: nowrap }
    .validation-hint { margin: 0; color: var(--warning); font-size: 12.5px; overflow-wrap: anywhere }
    .secret-field { display: grid; gap: 6px; min-width: 0 }
    .secret-field p { margin: 0; color: var(--muted); font-size: 12px; line-height: 1.45 }
    .secret-field p.key-notice { color: var(--warning) }
    .step-group-label { font-size: 12px; font-weight: 600; color: var(--muted); margin-top: 4px }
    .suggested-models, .presets { display: flex; flex-wrap: wrap; gap: 6px; align-items: center }
    .presets-label { flex-basis: 100%; font-size: 12px; font-weight: 600; color: var(--muted) }
    .preset-chip { min-height: 34px; padding: 4px 10px; font-size: 12.5px; border-radius: 999px; background: var(--choice-bg); border-color: var(--choice-border); overflow-wrap: anywhere; max-width: 100% }
    .preset-chip[aria-pressed='true'] { background: var(--primary-bg); border-color: var(--primary-border); color: var(--on-primary-btn,var(--on-primary)); font-weight: 600 }
    .preset-chip[aria-pressed='true']:hover:not(:disabled),.preset-chip[aria-pressed='true']:active:not(:disabled) { background: var(--primary-hover-bg); border-color: var(--primary-hover-border); color: var(--on-primary-btn,var(--on-primary)) }
    .advanced-fields { display: grid; gap: 12px; padding-top: 10px }
    .uses { display: flex; flex-wrap: wrap; gap: 8px 12px; font-size: 12px }
    .uses span { flex-basis: 100%; color: var(--muted) }
    .uses label { display: flex; align-items: center; gap: 5px }
    .uses input { width: auto }
    .muted { color: var(--muted); overflow-wrap: anywhere }
    @media (max-width: 600px) {
        .preset-chip { min-height: 40px }
        .actions { flex-wrap: wrap }
        .actions button { flex: 1 1 auto; white-space: normal }
    }
</style>
