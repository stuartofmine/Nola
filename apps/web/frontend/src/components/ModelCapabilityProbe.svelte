<script lang="ts">
    import { protocolTitle } from '../lib/modelEndpoints';
    import { workspacePageApi } from '../lib/workspacePageLocation';
    const api = workspacePageApi(unscopedApi);
    import { onDestroy } from 'svelte';
    import { api as unscopedApi } from '../lib/api';
    import { locale, t } from '../lib/i18n';
    import { randomId } from '../lib/randomId';
    import { modelProbeConfirmation, type ConnectionSnapshot, type CatalogModel, type ExecutionCapabilities } from '../lib/modelConnections';
    let { snapshot, model, accountRevision, refresh }: {snapshot: ConnectionSnapshot; model: CatalogModel; accountRevision: number | null; refresh: () => Promise<void>} = $props();
    let confirmed = $state(false), pending = $state(false), message = $state('');
    let disposed = false;
    const assessment = $derived(snapshot.document.capability_assessments?.find(item => item.model_id === model.model_id && item.protocol === model.protocol));
    const credentialBinding = $derived(snapshot.probe_credential_bindings?.[model.protocol]);
    const verified = $derived(assessment?.evidence?.text_generation === true &&
        assessment.evidence.account_revision === accountRevision && assessment.evidence.credential_binding === credentialBinding);
    const defaults: ExecutionCapabilities = {toolCalls:true,imageInput:true,imageGeneration:false,videoGeneration:false,reasoning:false,samplingParameters:false,samplingRequiresNoReasoning:false,chatOutputTokenField:'auto'};
    let override = $state({...defaults});
    $effect(() => {
        const saved = assessment?.user_override as (ExecutionCapabilities & { image_generation?: boolean; video_generation?: boolean }) | null | undefined;
        override = {
            ...defaults,
            ...saved,
            imageGeneration: saved?.imageGeneration ?? saved?.image_generation ?? defaults.imageGeneration,
            videoGeneration: saved?.videoGeneration ?? saved?.video_generation ?? defaults.videoGeneration,
        };
    });
    $effect(() => {
        if ((!override.reasoning || !override.samplingParameters) && override.samplingRequiresNoReasoning) {
            override.samplingRequiresNoReasoning = false;
        }
    });
    $effect(() => { confirmed = false; snapshot.revision; accountRevision; credentialBinding; });
    async function probe() {
        if (!confirmed || pending || !credentialBinding) return;
        pending = true; message = '';
        const requestId = randomId();
        try {
            const result = await api<{ ok: boolean }>('/api/model-connections/probe', {method:'POST', body:JSON.stringify(
                modelProbeConfirmation(snapshot, model, accountRevision, requestId, confirmed))});
            if (disposed) return;
            if (result?.ok !== true) message = t($locale, 'connections.probeUnconfirmed');
        } catch {
            if (!disposed) message = t($locale, 'connections.probeUnconfirmed');
        } finally {
            if (!disposed) {
                pending = false; confirmed = false; await refresh();
            }
        }
    }
    async function saveOverride(clear: boolean) {
        if (pending) return;
        pending = true;
        const normalizedOverride: ExecutionCapabilities = {
            ...override,
            samplingRequiresNoReasoning: override.reasoning && override.samplingParameters ? override.samplingRequiresNoReasoning : false,
        };
        try {
            await api('/api/model-connections', {method:'POST', body:JSON.stringify({
                type:'set_connection_capability_override', connection_id:snapshot.document.connection.id,
                expected_revision:snapshot.revision, model_id:model.model_id, protocol:model.protocol,
                capabilities:clear ? null : normalizedOverride, updated_at_ms:Date.now()})});
            if (disposed) return;
            message = clear ? t($locale, 'connections.overrideCleared') : t($locale, 'connections.overrideSaved');
            await refresh();
        } catch { if (!disposed) message = t($locale, 'connections.overrideFailed'); }
        finally { if (!disposed) pending = false; }
    }
    onDestroy(() => { disposed = true; });
</script>

<details class="capability">
    <summary class="disclosure-toggle">{t($locale, 'connections.probeTitle')}</summary>
    <p role="status">{message || t($locale, verified ? 'connections.probeVerified' : 'connections.probeUnknown')}</p>
    <p>{snapshot.document.connection.display_name} · {model.display_name} · {protocolTitle(model.protocol)}</p>
    <p>{t($locale, 'connections.probeCost')}</p>
    <label><input type="checkbox" disabled={!credentialBinding || !snapshot.document.connection.enabled || pending} bind:checked={confirmed} /> {t($locale, 'connections.probeConsent')}</label>
    <button type="button" disabled={!confirmed || pending || !credentialBinding || !snapshot.document.connection.enabled} onclick={() => void probe()}>{t($locale, 'connections.probeSend')}</button>
    <details>
        <summary class="disclosure-toggle">{t($locale, 'connections.overrideTitle')}{#if assessment?.user_override} · {t($locale, 'connections.enabled')}{/if}</summary>
        <p>{t($locale, 'connections.overrideHint')}</p>
        <fieldset disabled={pending}>
            <div class="switch-rows">
                <label><input type="checkbox" role="switch" bind:checked={override.toolCalls} />{t($locale, 'remote.execution.tool_calls')}</label>
                <label><input type="checkbox" role="switch" bind:checked={override.imageInput} />{t($locale, 'remote.execution.image_input')}</label>
                <label><input type="checkbox" role="switch" bind:checked={override.imageGeneration} />{t($locale, 'remote.execution.image_generation')}</label>
                <label><input type="checkbox" role="switch" bind:checked={override.videoGeneration} />{t($locale, 'remote.execution.video_generation')}</label>
                <label><input type="checkbox" role="switch" bind:checked={override.reasoning} />{t($locale, 'remote.execution.reasoning')}</label>
                <label><input type="checkbox" role="switch" bind:checked={override.samplingParameters} />{t($locale, 'remote.execution.sampling')}</label>
                <label><input type="checkbox" role="switch" bind:checked={override.samplingRequiresNoReasoning} disabled={!override.reasoning || !override.samplingParameters} />{t($locale, 'remote.execution.sampling_none_only')}</label>
            </div>
            {#if model.protocol === 'chat_completions'}
            <label class="output-field">{t($locale, 'remote.execution.output_field')}
                <select bind:value={override.chatOutputTokenField}>
                    <option value="auto">{t($locale, 'remote.execution.output_auto')}</option>
                    <option value="max_tokens">max_tokens</option>
                    <option value="max_completion_tokens">max_completion_tokens</option>
                </select>
            </label>
            {/if}
        </fieldset>
        <button type="button" disabled={pending} onclick={() => void saveOverride(false)}>{t($locale, 'models.save')}</button>
        <button type="button" disabled={pending || !assessment?.user_override} onclick={() => void saveOverride(true)}>{t($locale, 'connections.overrideClear')}</button>
    </details>
</details>
<style>
    .capability {
        font-size: var(--text-panel); margin: 0; padding: 6px 14px; border-radius: var(--panel-radius);
        background: var(--group-bg); overflow-wrap: anywhere;
    }
    fieldset { border: 0; padding: 0; margin: 0; min-width: 0; }
    p { margin: .5rem 0; font-size: .875rem; }
    .capability > details { border-top: 1px solid var(--row-divider); }
    summary { width: 100%; min-height: 44px; cursor: pointer; font-weight: 550; line-height: 1.4; }
    p + label { display: flex; gap: .55rem; align-items: baseline; }
    p + label input { width: 1rem; height: 1rem; min-height: 0; accent-color: var(--accent); }
    .output-field { display: grid; margin-block: .5rem; }
    .output-field select { min-width: 0; width: 100%; }
    button { margin: .35rem 0 .75rem; }
    p[role="status"] { color: var(--content); }
</style>
