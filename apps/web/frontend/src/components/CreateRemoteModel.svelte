<script lang="ts">
    import PrototypeIcon from './PrototypeIcon.svelte';
    import { workspaceDialog } from '../lib/workspacePageLocation';
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    const ownDialog = workspaceDialog();
    import { workspaceUnloadScope } from '../lib/workspacePageLocation';
    const acceptsWorkspaceUnload = workspaceUnloadScope();
    import { tick } from 'svelte';
    import { locale, t } from '../lib/i18n';
    import { importExecutionCapabilities, type RemoteProfile } from '../lib/modelProfiles';
    import { validEndpointURL } from '../lib/modelEndpoints';
    import { isValidCredentialToken } from '../lib/endpointCredentials';
    import { newSourceId } from '../lib/dataSources';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    import type { ConfirmationHandle } from '../lib/confirmation';

    let { profiles, stageOnly, onCreate }: { profiles: RemoteProfile[]; stageOnly: boolean; onCreate: (profile: RemoteProfile, apiKey?: string) => Promise<string | null> } = $props();
    let dialog: HTMLDialogElement;
    let confirmation: ConfirmationHandle;
    let endpointId = $state('');
    let endpointName = $state('');
    let baseURL = $state('');
    let apiKey = $state('');
    let showApiKey = $state(false);
    let wireProtocol = $state('chat_completions');
    let modelName = $state('');
    let displayName = $state('');
    let priority = $state(50);
    let temperature = $state<number | null>(null);
    let topP = $state<number | null>(null);
    let topK = $state<number | null>(null);
    let capabilities = $state<string[]>(['chat']);
    let executionCapabilities = $state(importExecutionCapabilities());
    let advancedOpen = $state(false);
    let opened = $state(false);
    let baseline = $state('');
    let saving = $state(false);
    let submitError = $state('');
    const suggestedEndpointName = $derived.by(() => {
        if (!validEndpointURL(baseURL)) return '';
        return new URL(baseURL.trim()).host;
    });
    function draftSnapshot() {
        return JSON.stringify([endpointId, endpointName, baseURL, apiKey, wireProtocol, modelName, displayName, priority, temperature, topP, topK, capabilities, executionCapabilities]);
    }
    const dirty = $derived(opened && draftSnapshot() !== baseline);
    const uses = ['chat', 'retrieval', 'issue_repair', 'sensitive_data'];
    const providerPresets = [
        { id: 'openai', label: 'OpenAI', name: 'OpenAI', baseURL: 'https://api.openai.com/v1', wireProtocol: 'responses', modelHint: 'gpt-5.4' },
        { id: 'anthropic', label: 'Anthropic', name: 'Anthropic', baseURL: 'https://api.anthropic.com/v1', wireProtocol: 'anthropic', modelHint: 'claude-sonnet-4-5' },
        { id: 'gemini', label: 'Google Gemini', name: 'Google Gemini', baseURL: 'https://generativelanguage.googleapis.com/v1beta', wireProtocol: 'gemini', modelHint: 'gemini-2.5-pro' },
        { id: 'deepseek', label: 'DeepSeek', name: 'DeepSeek', baseURL: 'https://api.deepseek.com/v1', wireProtocol: 'chat_completions', modelHint: 'deepseek-chat' },
        { id: 'openrouter', label: 'OpenRouter', name: 'OpenRouter', baseURL: 'https://openrouter.ai/api/v1', wireProtocol: 'chat_completions', modelHint: 'openai/gpt-5.4' },
        { id: 'ollama', label: 'Ollama', name: 'Ollama', baseURL: 'http://127.0.0.1:11434/v1', wireProtocol: 'chat_completions', modelHint: 'llama3.2' },
        { id: 'custom', label: '', name: '', baseURL: '', wireProtocol: 'chat_completions', modelHint: '' },
    ] as const;
    const activePreset = $derived(providerPresets.find(preset => preset.id !== 'custom' && preset.baseURL === baseURL.trim() && preset.wireProtocol === wireProtocol)?.id ?? 'custom');
    function applyPreset(preset: typeof providerPresets[number]) {
        submitError = '';
        if (activePreset !== preset.id) {
            apiKey = '';
            showApiKey = false;
        }
        if (preset.id === 'custom') {
            endpointName = '';
            baseURL = '';
            wireProtocol = 'chat_completions';
            return;
        }
        endpointName = preset.name;
        baseURL = preset.baseURL;
        wireProtocol = preset.wireProtocol;
    }
    const priorityInvalid = $derived(!Number.isSafeInteger(priority) || priority < 0 || priority > 100);
    const duplicateModel = $derived(
        Boolean(modelName.trim()) &&
            profiles.some(profile => profile.endpoint.id === endpointId && profile.modelName.toLowerCase() === modelName.trim().toLowerCase()),
    );
    const apiKeyInvalid = $derived(!endpointId && Boolean(apiKey.trim()) && !isValidCredentialToken(apiKey));
    const validationErrorKey = $derived.by(() => {
        if (!endpointId && !validEndpointURL(baseURL)) return 'remote.validation_url';
        if (apiKeyInvalid) return 'credential.invalidToken';
        if (!modelName.trim()) return 'remote.validation_model_id';
        if (duplicateModel) return 'remote.validation_duplicate_model';
        if (!capabilities.some(value => value !== 'sensitive_data')) return 'remote.validation_capabilities';
        if (priorityInvalid) return 'remote.validation_priority';
        return null;
    });
    const valid = $derived(validationErrorKey === null);

    $effect(() => {
        if (opened && priorityInvalid) {
            advancedOpen = true;
        }
    });

    export function open(endpoint?: RemoteProfile['endpoint'], initialModelName = '', initialEndpointName = '') {
        endpointId = endpoint?.id ?? '';
        endpointName = endpoint?.name ?? initialEndpointName;
        baseURL = endpoint?.baseURL ?? '';
        apiKey = '';
        showApiKey = false;
        wireProtocol = endpoint?.wireProtocol ?? 'chat_completions';
        modelName = initialModelName; displayName = ''; priority = 50; temperature = null; topP = null; topK = null; capabilities = ['chat'];
        executionCapabilities = importExecutionCapabilities();
        advancedOpen = false;
        submitError = '';
        baseline = draftSnapshot();
        opened = true;
        void tick().then(() => {
            if (!opened || !dialog?.isConnected || dialog.open) return;
            dialog.showModal();
            dialog.querySelector<HTMLInputElement>(endpointId ? 'input[data-model-id]' : 'input[type=url]')?.focus({preventScroll: true});
        });
    }
    async function close(event?: Event) {
        event?.preventDefault();
        if (saving) return;
        if (dirty
            && !await confirmation.ask({ title: t($locale, 'remote.discard_title'), description: t($locale, 'remote.discard_body'),
                confirmLabel: t($locale, 'models.discard'), cancelLabel: t($locale, 'models.continueEditing'), destructive: true })) return;
        apiKey = '';
        dialog.close(); opened = false;
    }
    async function save(event: SubmitEvent) {
        event.preventDefault();
        if (saving) return;
        submitError = '';
        if (!valid) {
            if (priorityInvalid) advancedOpen = true;
            return;
        }
        const existingEndpoint = profiles.find(profile => profile.endpoint.id === endpointId)?.endpoint;
        const endpoint = existingEndpoint ? { ...existingEndpoint } : {
            id: newSourceId(), name: endpointName.trim() || suggestedEndpointName, baseURL: baseURL.trim(), wireProtocol,
            enabled: true, order: new Set(profiles.map(profile => profile.endpoint.id)).size,
        };
        const trimmedKey = !endpointId ? apiKey.trim() : '';
        const profile: RemoteProfile = { id: newSourceId(), provider: 'openai-compatible', displayName: displayName.trim() || modelName.trim(),
            modelName: modelName.trim(), revision: 0, enabled: true, selected: false, priority, endpoint,
            order: profiles.filter(profile => profile.endpoint.id === endpoint.id).length,
            capabilities: [...capabilities], executionCapabilities: { ...executionCapabilities }, reasoning: null,
            parameters: { temperature, topP, topK, maxOutputTokens: 16384,
                presencePenalty: 0, frequencyPenalty: 0, seed: null, stopSequences: '' } };
        saving = true;
        try {
            const failure = await onCreate(profile, trimmedKey || undefined);
            if (failure) { submitError = failure; return; }
            apiKey = '';
            dialog.close(); opened = false;
        } finally { saving = false; }
    }
</script>

<svelte:window onbeforeunload={event => { if (!acceptsWorkspaceUnload(event)) return; if (dirty) { event.preventDefault(); event.returnValue = ''; } }} />
<ConfirmationDialog bind:this={confirmation} />
<dialog use:ownDialog use:dialogBackdropDismiss={() => { void close(); }} bind:this={dialog} oncancel={close} aria-label={t($locale, endpointId ? 'remote.add_model' : 'remote.add_endpoint_model')}>
    <form onsubmit={save} aria-busy={saving}>
        <header><h2>{t($locale, endpointId ? 'remote.add_model' : 'remote.add_endpoint_model')}</h2><button type="button" class="close" disabled={saving} aria-label={t($locale, 'shell.cancel')} onclick={() => close()}><PrototypeIcon name="close" /></button></header>
        <div class="fields" inert={saving}>
            {#if !endpointId}
                <div class="presets" role="group" aria-label={t($locale, 'remote.presets')}>
                    <span class="presets-label">{t($locale, 'remote.presets')}</span>
                    {#each providerPresets as preset (preset.id)}
                        <button type="button" class="preset-chip" aria-pressed={activePreset === preset.id} onclick={() => applyPreset(preset)}>{preset.label || t($locale, 'remote.preset.custom')}</button>
                    {/each}
                </div>
                <label>{t($locale, 'remote.base_url')}<input type="url" bind:value={baseURL} placeholder="https://api.example.com/v1" required /></label>
                <label>{t($locale, 'remote.model_id')}<input data-model-id bind:value={modelName} autocapitalize="none" spellcheck="false" maxlength="512" placeholder={providerPresets.find(p => p.id === activePreset)?.modelHint || ''} required /></label>
                <label>
                    {t($locale, 'remote.api_key_optional')}
                    <div class="secret-input-row">
                        <input
                            type={showApiKey ? 'text' : 'password'}
                            bind:value={apiKey}
                            autocomplete="new-password"
                            autocapitalize="none"
                            spellcheck="false"
                            placeholder={t($locale, 'remote.api_key_placeholder')}
                        />
                        <button type="button" class="toggle-secret-btn" onclick={() => (showApiKey = !showApiKey)}>
                            {t($locale, showApiKey ? 'shell.login.hide' : 'shell.login.show')}
                        </button>
                    </div>
                </label>
            {:else}<p class="muted">{endpointName} · {baseURL}</p>
            <label>{t($locale, 'remote.model_id')}<input data-model-id bind:value={modelName} autocapitalize="none" spellcheck="false" maxlength="512" placeholder={providerPresets.find(p => p.id === activePreset)?.modelHint || ''} required /></label>
            {/if}
            <details class="disclosure" bind:open={advancedOpen}>
                <summary>{t($locale, 'remote.advanced')}</summary>
                <div class="advanced-fields">
                    <label>{t($locale, 'remote.display_name')}<input bind:value={displayName} maxlength="512" placeholder={modelName} /></label>
                    <div class="uses"><span>{t($locale, 'remote.capabilities_hint')}</span>{#each uses as use}<label><input type="checkbox" value={use} bind:group={capabilities} />{t($locale, `remote.capability.${use}`)}</label>{/each}</div>
                    <div class="uses"><span>{t($locale, 'remote.execution_capabilities_hint')}</span>
                        <label><input type="checkbox" bind:checked={executionCapabilities.toolCalls} />{t($locale, 'remote.execution.tool_calls')}</label>
                        <label><input type="checkbox" bind:checked={executionCapabilities.imageInput} />{t($locale, 'remote.execution.image_input')}</label>
                        <label><input type="checkbox" bind:checked={executionCapabilities.reasoning} />{t($locale, 'remote.execution.reasoning')}</label>
                        <label><input type="checkbox" bind:checked={executionCapabilities.samplingParameters} />{t($locale, 'remote.execution.sampling')}</label>
                    </div>
                    <p class="muted">{t($locale, 'remote.execution_confirm_add')}</p>
                    {#if !endpointId}
                        <label>{t($locale, 'remote.endpoint_name')}<input bind:value={endpointName} maxlength="512" placeholder={suggestedEndpointName} /></label>
                        <label>{t($locale, 'remote.protocol')}<select bind:value={wireProtocol}><option value="chat_completions">Chat Completions</option><option value="responses">Responses</option><option value="anthropic">Anthropic Messages</option><option value="gemini">Google Gemini</option></select></label>
                    {/if}
                    <label>{t($locale, 'models.temperature')}<input type="number" value={temperature == null ? '' : temperature} placeholder={t($locale, 'models.samplingDefaultPlaceholder')} oninput={event => { const raw = event.currentTarget.value; temperature = raw === '' ? null : event.currentTarget.valueAsNumber; if (raw !== '' && !executionCapabilities.samplingParameters) executionCapabilities.samplingParameters = true; }} min="0" max="2" step="any" /></label>
                    <label>{t($locale, 'modelDisplay.topP')}<input type="number" value={topP == null ? '' : topP} placeholder={t($locale, 'models.samplingDefaultPlaceholder')} oninput={event => { const raw = event.currentTarget.value; topP = raw === '' ? null : event.currentTarget.valueAsNumber; if (raw !== '' && !executionCapabilities.samplingParameters) executionCapabilities.samplingParameters = true; }} min="0" max="1" step="any" /></label>
                    <label>{t($locale, 'modelDisplay.topK')}<input type="number" value={topK == null ? '' : topK} placeholder={t($locale, 'models.samplingDefaultPlaceholder')} oninput={event => { const raw = event.currentTarget.value; topK = raw === '' ? null : event.currentTarget.valueAsNumber; if (raw !== '' && !executionCapabilities.samplingParameters) executionCapabilities.samplingParameters = true; }} min="1" max="1000" step="1" /></label>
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
        {:else if validationErrorKey && opened}<p class="validation-hint" role="status">{t($locale, validationErrorKey)}</p>{/if}
        <div class="actions"><button type="button" disabled={saving} onclick={() => close()}>{t($locale, 'shell.cancel')}</button><button class="primary" disabled={saving || !valid}>{t($locale, saving ? 'models.saving' : stageOnly ? 'remote.stage_changes' : 'remote.add_model')}</button></div>
    </form>
</dialog>
<style>dialog{overflow:hidden}dialog form{display:flex;flex-direction:column;gap:16px;max-height:calc(100dvh - 96px)}header{display:flex;justify-content:space-between;align-items:center;gap:16px}header h2{margin:0}.close{display:grid;place-items:center;width:44px;min-height:44px;padding:0;border-color:transparent;background:transparent}.close:hover:not(:disabled){border-color:transparent}header,.actions,form>.validation-hint{flex:none}.fields{flex:1;min-height:0;overflow:auto;display:grid;grid-template-columns:minmax(0,1fr);gap:12px;border:0;padding:2px;margin:0;min-inline-size:0}.secret-input-row{display:flex;align-items:center;gap:8px}.secret-input-row input{flex:1;min-width:0}.toggle-secret-btn{flex:none;white-space:nowrap}.validation-hint{margin:0;color:var(--warning);font-size:12.5px;overflow-wrap:anywhere}.presets{display:flex;flex-wrap:wrap;gap:6px;align-items:center}.presets-label{flex-basis:100%;font-size:12px;color:var(--muted)}.preset-chip{min-height:34px;padding:4px 10px;font-size:12.5px;border-radius:999px;background:var(--choice-bg);border-color:var(--choice-border)}.preset-chip[aria-pressed='true']{background:var(--primary-bg);border-color:var(--primary-border);color:var(--on-primary-btn,var(--on-primary));font-weight:600}.preset-chip[aria-pressed='true']:hover:not(:disabled),.preset-chip[aria-pressed='true']:active:not(:disabled){background:var(--primary-hover-bg);border-color:var(--primary-hover-border);color:var(--on-primary-btn,var(--on-primary))}.advanced-fields{display:grid;gap:12px;padding-top:10px}.uses{display:flex;flex-wrap:wrap;gap:8px 12px;font-size:12px}.uses span{flex-basis:100%;color:var(--muted)}.uses label{display:flex;align-items:center;gap:5px}.uses input{width:auto}.muted{color:var(--muted);overflow-wrap:anywhere}</style>
