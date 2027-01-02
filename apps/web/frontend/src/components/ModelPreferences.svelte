<script lang="ts">
    import { tick } from 'svelte';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    import { locale, localizedReasoningEffort, t } from '../lib/i18n';
    import { executionParameterValidationError, importExecutionCapabilities, parameterChanges, reasoningDraft, reasoningChanges, metadataDraft, metadataChanges, reasoningOptions, reasoningValidationError, reasoningExecutionValidationError, type RemoteProfile } from '../lib/modelProfiles';
    import { modelValidationText } from '../lib/modelValidation';
    import { workspaceBeforeUnload, workspaceDialog } from '../lib/workspacePageLocation';
    import ConfirmationDialog from './ConfirmationDialog.svelte';

    /** The name, abilities and default values of one model. `changes` has only what the person changed. */
    let { onSave }: { onSave: (model: RemoteProfile, changes: Partial<RemoteProfile>) => Promise<string | null> } = $props();
    const ownDialog = workspaceDialog();
    const protocolEfforts = ['none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max'];
    // An empty field leaves the choice to Nola or the provider.
    type NumberField = { key: string; label: string; min?: number; max?: number; step?: number; placeholder?: string };
    const primaryFields: NumberField[] = [
        { key: 'maxOutputTokens', label: 'remote.output', min: 64, max: 1000000, step: 1, placeholder: 'remote.execution.output_auto' },
        { key: 'maxContextLength', label: 'models.context', min: 512, max: 4000000, step: 1, placeholder: 'models.contextAutoPlaceholder' },
        { key: 'compactThresholdTokens', label: 'models.compactThreshold', min: 1024, max: 4000000, step: 1, placeholder: 'models.compactThresholdPlaceholder' },
    ];
    const samplingFields: NumberField[] = [
        { key: 'temperature', label: 'models.temperature', min: 0, max: 2 },
        { key: 'topP', label: 'modelDisplay.topP', min: 0, max: 1 },
        { key: 'topK', label: 'modelDisplay.topK', min: 1, max: 1000, step: 1 },
    ];
    const extraSamplingFields: NumberField[] = [
        { key: 'presencePenalty', label: 'remote.presence', min: -2, max: 2 },
        { key: 'frequencyPenalty', label: 'remote.frequency', min: -2, max: 2 },
        { key: 'seed', label: 'remote.seed', step: 1 },
    ];
    const extraSamplingProtocols = ['chat_completions', 'gemini'];

    let confirmation: ConfirmationHandle, dialog: HTMLDialogElement;
    let editing = $state<RemoteProfile>(), draft = $state<RemoteProfile['parameters']>({}), thinking = $state(reasoningDraft(null));
    let metadata = $state<ReturnType<typeof metadataDraft>>({ displayName: '', priority: 50, capabilities: [], executionCapabilities: importExecutionCapabilities() });
    let error = $state(''), busy = $state(false);
    const protocol = $derived(editing?.endpoint.wireProtocol ?? '');
    const thinkingOptions = $derived(reasoningOptions(thinking, editing?.endpoint.wireProtocol ?? '', Number(draft.maxOutputTokens ?? 16384)));
    const displayedEfforts = $derived([...new Set([...protocolEfforts, ...thinking.efforts])]);
    const thinkingError = $derived(reasoningExecutionValidationError(thinking, metadata.executionCapabilities) ?? reasoningValidationError(thinking, editing?.endpoint.wireProtocol ?? '', Number(draft.maxOutputTokens ?? 16384)));
    const parameterError = $derived(editing ? executionParameterValidationError({ ...editing, parameters: { ...editing.parameters, ...draft }, executionCapabilities: metadata.executionCapabilities, reasoning: thinking }) : null);
    const legacyThinkingDefault = $derived(editing?.endpoint.wireProtocol === 'chat_completions' && thinking.control === 'effort' && ['concise', 'balanced', 'detailed'].includes(thinking.defaultPreference ?? ''));
    const invalidThinkingDefault = $derived(!legacyThinkingDefault && thinking.defaultPreference != null && thinking.defaultPreference !== 'automatic' && !thinkingOptions.includes(thinking.defaultPreference));
    const dirty = $derived(!!editing && (Object.keys(metadataChanges(editing, metadata)).length > 0 || Object.keys(parameterChanges(editing.parameters, draft)).length > 0 || Object.keys(reasoningChanges(editing.reasoning, thinking)).length > 0));

    const thinkingTitle = (v: string) => ['concise', 'balanced', 'detailed', 'automatic'].includes(v) ? t($locale, `remote.thinking.${v}`) : localizedReasoningEffort($locale, v);

    export async function open(model: RemoteProfile) {
        editing = model; metadata = metadataDraft(model); draft = { ...model.parameters }; thinking = reasoningDraft(model.reasoning); error = '';
        await tick();
        if (editing === model && dialog?.isConnected && !dialog.open) dialog.showModal();
    }
    async function close(event?: Event) {
        event?.preventDefault(); if (busy) return;
        if (dirty && !await confirmation.ask({ title: t($locale, 'remote.discard_title'), description: t($locale, 'remote.discard_body'), confirmLabel: t($locale, 'models.discard'), cancelLabel: t($locale, 'models.continueEditing'), destructive: true })) return;
        dialog.close(); editing = undefined;
    }
    async function save(event: SubmitEvent) {
        event.preventDefault(); if (busy || !editing || thinkingError || parameterError) return;
        busy = true; error = '';
        const changes = { ...metadataChanges(editing, metadata),
            parameters: parameterChanges(editing.parameters, draft), ...reasoningChanges(editing.reasoning, reasoningDraft(thinking)) };
        error = await onSave(editing, changes) ?? '';
        busy = false;
        if (!error) { dialog.close(); editing = undefined; }
    }
    const beforeUnload = workspaceBeforeUnload(() => dirty);
</script>

<svelte:window onbeforeunload={beforeUnload} />
<ConfirmationDialog bind:this={confirmation} />
{#snippet numberField(field: NumberField, sampling = false)}
    <label>{t($locale, field.label)}<input type="number" min={field.min} max={field.max} step={field.step ?? 'any'} disabled={busy}
        value={draft[field.key] == null || (field.min === -2 && draft[field.key] === 0) ? '' : Number(draft[field.key])}
        placeholder={t($locale, field.placeholder ?? 'models.samplingDefaultPlaceholder')}
        oninput={e => {
            const empty = e.currentTarget.value === '';
            draft[field.key] = empty ? null : e.currentTarget.valueAsNumber;
            if (sampling && !empty) metadata.executionCapabilities.samplingParameters = true;
        }} /></label>
{/snippet}
<dialog class="form-dialog" data-testid="model-preferences" use:ownDialog use:dialogBackdropDismiss={() => void close()} bind:this={dialog} oncancel={close} aria-label={t($locale, 'remote.configure_title', { name: editing?.displayName || editing?.modelName || '' })}>
    {#if editing}<form onsubmit={save} aria-busy={busy}>
        <!-- The title takes the first focus. Otherwise the scrolling form gets it, with a ring around it. -->
        <h2 class="dialog-head" tabindex="-1">{editing.displayName || editing.modelName}</h2>
        <div class="preference-body dialog-body">
            <p class="muted">{t($locale, 'remote.defaults_hint')}</p>
            <fieldset disabled={busy}>
                <legend>{t($locale, 'remote.model')}</legend>
                <div class="fields"><label>{t($locale, 'remote.display_name')}<input bind:value={metadata.displayName} maxlength="512" required /></label></div>
                <div class="switch-rows">
                    <label><input type="checkbox" role="switch" value="chat" bind:group={metadata.capabilities} />{t($locale, 'remote.use_for_chat')}</label>
                </div>
            </fieldset>
            <fieldset disabled={busy}>
                <legend>{t($locale, 'remote.execution_capabilities_hint')}</legend>
                <div class="switch-rows execution-capabilities">
                    <label><input type="checkbox" role="switch" bind:checked={metadata.executionCapabilities.toolCalls} />{t($locale, 'remote.execution.tool_calls')}</label>
                    <label><input type="checkbox" role="switch" bind:checked={metadata.executionCapabilities.imageInput} />{t($locale, 'remote.execution.image_input')}</label>
                    <label><input type="checkbox" role="switch" bind:checked={metadata.executionCapabilities.imageGeneration} />{t($locale, 'remote.execution.image_generation')}</label>
                    <label><input type="checkbox" role="switch" bind:checked={metadata.executionCapabilities.videoGeneration} />{t($locale, 'remote.execution.video_generation')}</label>
                    <label><input type="checkbox" role="switch" bind:checked={metadata.executionCapabilities.reasoning} onchange={event => { if (!event.currentTarget.checked) metadata.executionCapabilities.samplingRequiresNoReasoning = false; }} />{t($locale, 'remote.execution.reasoning')}</label>
                    <label><input type="checkbox" role="switch" bind:checked={metadata.executionCapabilities.samplingParameters} onchange={event => { if (!event.currentTarget.checked) { metadata.executionCapabilities.samplingRequiresNoReasoning = false; for (const field of [...samplingFields, ...extraSamplingFields]) draft[field.key] = null; } }} />{t($locale, 'remote.execution.sampling')}</label>
                    <label><input type="checkbox" role="switch" bind:checked={metadata.executionCapabilities.samplingRequiresNoReasoning} disabled={!metadata.executionCapabilities.samplingParameters || !metadata.executionCapabilities.reasoning} />{t($locale, 'remote.execution.sampling_none_only')}</label>
                </div>
                <p class="muted">{t($locale, 'remote.execution_unchecked_hint')}</p>
            </fieldset>
            <div class="fields">{#each primaryFields as field}{@render numberField(field)}{/each}</div>
            <details class="disclosure">
                <summary>{t($locale, 'remote.advanced')}</summary>
                <div class="fields advanced-fields">
                    {#each samplingFields as field}{@render numberField(field, true)}{/each}
                    <label>{t($locale, 'remote.priority')}<input type="number" bind:value={metadata.priority} min="0" max="100" step="1" disabled={busy} required /></label>
                    {#if editing.endpoint.wireProtocol === 'chat_completions'}<label>{t($locale, 'remote.execution.output_field')}<select bind:value={metadata.executionCapabilities.chatOutputTokenField} disabled={busy}><option value="auto">{t($locale, 'remote.execution.output_auto')}</option><option value="max_tokens">max_tokens</option><option value="max_completion_tokens">max_completion_tokens</option></select></label>{/if}
                    <!-- A value that the protocol cannot take stays visible, so it can be removed. -->
                    {#each extraSamplingFields as field}{#if extraSamplingProtocols.includes(protocol) || draft[field.key]}{@render numberField(field, true)}{/if}{/each}
                    {#if !['responses', 'siwc_responses'].includes(protocol) || draft.stopSequences}<label>{t($locale, 'remote.stop_sequences')}<textarea value={String(draft.stopSequences || '')} oninput={e => (draft.stopSequences = e.currentTarget.value)} disabled={busy}></textarea></label>{/if}
                </div>
            </details>
            <fieldset disabled={busy}>
                <legend>{t($locale, 'remote.thinking.title')}</legend>
                <p class="muted">{t($locale, 'remote.thinking.hint')}</p>
                <label>{t($locale, 'remote.thinking.control')}<select bind:value={thinking.control} onchange={() => { thinking.defaultPreference = null; }}><option value="automatic">{t($locale, 'remote.thinking.automatic')}</option><option value="effort">{t($locale, 'remote.thinking.effort')}</option>{#if editing.endpoint.wireProtocol === 'anthropic'}<option value="budget">{t($locale, 'remote.thinking.budget')}</option>{/if}</select></label>
                {#if thinking.control === 'effort'}
                    <div class="efforts">{#each displayedEfforts as effort}<label><input type="checkbox" value={effort} bind:group={thinking.efforts} />{protocolEfforts.includes(effort) ? thinkingTitle(effort) : t($locale, 'remote.thinking.check', { value: effort })}</label>{/each}</div>
                    {#if legacyThinkingDefault}<p class="muted">{t($locale, 'remote.thinking.tiers_hint')}</p>{/if}
                {:else if thinking.control === 'budget'}
                    <div class="fields">{#each ['concise', 'balanced', 'detailed'] as title, index}<label>{thinkingTitle(title)}<input type="number" bind:value={thinking.budgets[index]} min="1024" max={Number(draft.maxOutputTokens ?? 16384) - 1} step="1" required /></label>{/each}</div>
                    <p class="muted">{t($locale, 'remote.thinking.budgets_hint')}</p>
                {/if}
                {#if thinkingOptions.length > 0 || invalidThinkingDefault}
                    <label>{t($locale, 'remote.thinking.default')}<select value={thinking.defaultPreference ?? 'automatic'} onchange={e => { thinking.defaultPreference = e.currentTarget.value; }}><option value="automatic">{t($locale, 'remote.thinking.automatic')}</option>{#if legacyThinkingDefault}<option value={thinking.defaultPreference ?? ''}>{thinkingTitle(thinking.defaultPreference ?? '')}</option>{/if}{#if invalidThinkingDefault}<option value={thinking.defaultPreference ?? ''} disabled>{t($locale, 'remote.thinking.unsupported', { value: thinking.defaultPreference ?? '' })}</option>{/if}{#each thinkingOptions as option}<option value={option}>{thinkingTitle(option)}</option>{/each}</select></label>
                {/if}
                {#if thinkingError}<p role="alert" class="error">{modelValidationText($locale, thinkingError)}</p>{/if}
            </fieldset>
            {#if parameterError}<p role="alert" class="error">{modelValidationText($locale, parameterError)}</p>{/if}
        </div>
        <div class="dialog-foot">
        {#if error}<p class="error" role="alert">{error}</p>{/if}
        <div class="actions">
            <button type="button" onclick={() => close()} disabled={busy}>{t($locale, 'shell.cancel')}</button>
            <button class="primary" disabled={busy || !dirty || !!thinkingError || !!parameterError}>{t($locale, busy ? 'models.saving' : 'models.save')}</button>
        </div></div>
    </form>{/if}
</dialog>
<style>
    textarea { font: inherit; color: inherit; background: var(--input-bg); border: 1px solid var(--input-border); border-radius: var(--radius-control); padding: 10px 12px; resize: vertical; }
    form > h2:focus { outline: none; box-shadow: none; }
    .preference-body p { margin: 0; }
    .dialog-foot button { white-space: normal; overflow-wrap: anywhere; }
    fieldset { border: 0; border-top: 1px solid var(--border); border-radius: 0; padding: 20px 0 0; display: grid; gap: 16px; min-width: 0; }
    legend { padding-block: 0; padding-inline: 0 12px; font-weight: 600; font-size: 1rem; }
    .advanced-fields { padding-top: 12px; }
    .efforts { display: flex; flex-wrap: wrap; gap: 12px; } .efforts label { display: flex; align-items: center; gap: 6px; } .efforts input { width: auto; }
</style>
