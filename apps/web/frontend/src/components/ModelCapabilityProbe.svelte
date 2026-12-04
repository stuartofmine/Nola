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
    let request = $state<{request_id: string; connection_id: string; expected_revision: number} | null>(null);
    let disposed = false;
    const assessment = $derived(snapshot.document.capability_assessments?.find(item => item.model_id === model.model_id && item.protocol === model.protocol));
    const credentialBinding = $derived(snapshot.probe_credential_bindings?.[model.protocol]);
    let override = $state<ExecutionCapabilities>({toolCalls:false,imageInput:false,reasoning:false,samplingParameters:false,samplingRequiresNoReasoning:false,chatOutputTokenField:'auto'});
    $effect(() => { override = {...(assessment?.user_override ?? {toolCalls:false,imageInput:false,reasoning:false,samplingParameters:false,samplingRequiresNoReasoning:false,chatOutputTokenField:'auto'})}; });
    $effect(() => {
        if ((!override.reasoning || !override.samplingParameters) && override.samplingRequiresNoReasoning) {
            override.samplingRequiresNoReasoning = false;
        }
    });
    $effect(() => { confirmed = false; snapshot.revision; accountRevision; credentialBinding; });
    async function probe() {
        if (!confirmed || pending || !credentialBinding) return;
        pending = true; message = '';
        const active = {request_id:randomId(), connection_id:snapshot.document.connection.id, expected_revision:snapshot.revision};
        request = active;
        try {
            const result = await api<{ ok?: boolean; error?: string; message?: string }>('/api/model-connections/probe', {method:'POST', body:JSON.stringify(
                modelProbeConfirmation(snapshot, model, accountRevision, active.request_id, confirmed))});
            if (disposed) return;
            if (result?.ok === false) {
                message = result.error || result.message || t($locale, 'connections.probeUnconfirmed');
            } else {
                message = t($locale, 'connections.probeVerified');
            }
        } catch {
            if (!disposed) message = t($locale, 'connections.probeUnconfirmed');
        } finally {
            if (!disposed) {
                request = null; pending = false; confirmed = false; await refresh();
            }
        }
    }
    async function cancel(teardown = false) {
        const active = request;
        if (!active) return;
        const result = teardown
            ? await unscopedApi<{cancelled:boolean}>('/api/model-connections/discover/cancel', {method:'POST', body:JSON.stringify(active), signal: AbortSignal.timeout(15_000)})
            : await api<{cancelled:boolean}>('/api/model-connections/discover/cancel', {method:'POST', body:JSON.stringify(active)});
        if (teardown || disposed) return;
        message = result.cancelled
            ? t($locale, 'connections.probeCancelled')
            : t($locale, 'connections.probeFinished');
        if (!result.cancelled) await refresh();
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
    onDestroy(() => { disposed = true; if (request) void cancel(true).catch(() => {}); });
</script>

<details class="capability">
    <summary>{t($locale, 'connections.probeTitle')}</summary>
    <p>{t($locale, assessment?.evidence?.text_generation && assessment.evidence.account_revision === accountRevision && assessment.evidence.credential_binding === credentialBinding ? 'connections.probeVerified' : 'connections.probeUnknown')}</p>
    <p>{snapshot.document.connection.display_name} · {model.display_name} · {protocolTitle(model.protocol)}</p>
    <p>{t($locale, 'connections.probeCost')}</p>
    <label><input type="checkbox" bind:checked={confirmed} disabled={pending} /> {t($locale, 'connections.probeConsent')}</label>
    <button type="button" disabled={!confirmed || pending || !credentialBinding || !snapshot.document.connection.enabled} onclick={() => void probe()}>{t($locale, 'connections.probeSend')}</button>
    {#if request}<button type="button" onclick={() => void cancel().catch(() => { message = t($locale, 'connections.probeCancelFailed'); })}>{t($locale, 'rooms.cancel')}</button>{/if}
    <details>
        <summary>{t($locale, 'connections.overrideTitle')} · {t($locale, assessment?.user_override ? 'connections.enabled' : 'connections.disabled')}</summary>
        <p>{t($locale, 'connections.overrideHint')}</p>
        <fieldset disabled={pending}>
            <label><input type="checkbox" bind:checked={override.toolCalls} /> {t($locale, 'remote.execution.tool_calls')}</label>
            <label><input type="checkbox" bind:checked={override.imageInput} /> {t($locale, 'remote.execution.image_input')}</label>
            <label><input type="checkbox" bind:checked={override.reasoning} /> {t($locale, 'chatSession.reasoning')}</label>
            <label><input type="checkbox" bind:checked={override.samplingParameters} /> {t($locale, 'connections.sampling')}</label>
            <label><input type="checkbox" bind:checked={override.samplingRequiresNoReasoning} disabled={!override.reasoning || !override.samplingParameters} /> {t($locale, 'connections.samplingNoReasoning')}</label>
            <label>{t($locale, 'connections.outputField')}
                <select bind:value={override.chatOutputTokenField}>
                    <option value="auto">{t($locale, 'chatSession.automatic')}</option>
                    <option value="max_tokens">max_tokens</option>
                    <option value="max_completion_tokens">max_completion_tokens</option>
                </select>
            </label>
        </fieldset>
        <button type="button" disabled={pending} onclick={() => void saveOverride(false)}>{t($locale, 'chatSession.save')}</button>
        <button type="button" disabled={pending || !assessment?.user_override} onclick={() => void saveOverride(true)}>{t($locale, 'connections.overrideClear')}</button>
    </details>
    {#if message}<p role="status">{message}</p>{/if}
</details>
<style>
    .capability { margin: .5rem 0 1rem; padding: 16px; border: 1px solid var(--glass-rim); border-radius: var(--radius-card); background: var(--surface); overflow-wrap: anywhere; }
    fieldset { border: 0; padding: 0; margin: 0; min-width: 0; }
    p { margin: .5rem 0; font-size: .875rem; }
    label { display: block; margin: .5rem 0; }
    button { margin: .25rem; }
</style>
