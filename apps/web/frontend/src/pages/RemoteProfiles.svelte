<script lang="ts">
    import PluginOrigin from '../components/PluginOrigin.svelte';
    import { untrack, tick, getContext } from 'svelte';
    import { api as unscopedApi, ApiError, errorMessage } from '../lib/api';
    import { anchoredPopover } from '../lib/anchoredPopover';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    import { dismissibleDisclosure } from '../lib/dismissibleDisclosure';
    import { credentialPath, credentialRequest, credentialSnapshot, type EndpointCredential } from '../lib/endpointCredentials';
    import { locale, t } from '../lib/i18n';
    import { endpointAddress, endpointLabel, protocolTitle, type EndpointDraft } from '../lib/modelEndpoints';
    import { importExecutionCapabilities, executionParameterValidationError, groupedProfiles, parameterChanges, reasoningDraft, reasoningChanges, metadataDraft, metadataChanges, reasoningOptions, reasoningValidationError, reasoningExecutionValidationError, type RemoteProfile } from '../lib/modelProfiles';
    import { ModelValidationError, modelValidationText, type ModelValidationIssue } from '../lib/modelValidation';
    import { catalogDraftDirty, catalogDraftValidationError, catalogReplacement, copyRemoteCatalog, discoveredModelsForEndpoint, endpointDiscoveryMatchesSaved, primaryChatModelId, stageCatalogDelete, stageCatalogMove, stageEndpoint, stageModel, type DiscoveredModelCatalog } from '../lib/remoteCatalogDraft';
    import { workspaceBeforeUnload, workspaceDialog, workspacePageApi } from '../lib/workspacePageLocation';
    import ConfirmationDialog from '../components/ConfirmationDialog.svelte';
    import CreateRemoteModel from '../components/CreateRemoteModel.svelte';
    import EndpointCredentialEditor from '../components/EndpointCredentialEditor.svelte';
    import ModelEndpointEditor from '../components/ModelEndpointEditor.svelte';

    type PendingCredential = { baseURL: string; wireProtocol: string; secret: string };
    const api = workspacePageApi(unscopedApi), ownDialog = workspaceDialog();
    const hostedInToolbar = getContext<boolean>('nola.modelCenterToolbar') === true;
    const capabilities = ['chat', 'retrieval', 'issue_repair', 'sensitive_data'];
    const protocolEfforts = ['none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max'];
    const primaryFields: { key: string; label: string; min: number; max: number; step: number; optional?: boolean; placeholder?: string }[] = [
        { key: 'maxOutputTokens', label: 'remote.output', min: 64, max: 1000000, step: 1 },
        { key: 'maxContextLength', label: 'models.context', min: 512, max: 4000000, step: 1, optional: true, placeholder: 'models.contextAutoPlaceholder' },
        { key: 'compactThresholdTokens', label: 'models.compactThreshold', min: 1024, max: 4000000, step: 1, optional: true, placeholder: 'models.compactThresholdPlaceholder' },
    ];
    const samplingFields = [
        { key: 'temperature', label: 'models.temperature', min: 0, max: 2, step: 0.05 },
        { key: 'topP', label: 'modelDisplay.topP', min: 0, max: 1, step: 0.01 },
        { key: 'topK', label: 'modelDisplay.topK', min: 1, max: 1000, step: 1 },
    ];
    const penaltyFields = [
        { key: 'presencePenalty', label: 'remote.presence', min: -2, max: 2, step: 0.1 },
        { key: 'frequencyPenalty', label: 'remote.frequency', min: -2, max: 2, step: 0.1 },
    ];

    let { profiles, openProfileId = '', requestedEndpointName = $bindable(''), reload, onSelectionSaved }: { profiles: RemoteProfile[]; openProfileId?: string; requestedEndpointName?: string; reload: () => Promise<void>; onSelectionSaved: (profiles: RemoteProfile[]) => void } = $props();
    let confirmation: ConfirmationHandle, endpointEditor: ModelEndpointEditor, credentialEditor: EndpointCredentialEditor, dialog: HTMLDialogElement;
    let creation = $state<CreateRemoteModel>(), editing = $state<RemoteProfile>(), draft = $state<RemoteProfile['parameters']>({}), thinking = $state(reasoningDraft(null));
    let metadata = $state<ReturnType<typeof metadataDraft>>({ displayName: '', enabled: true, priority: 50, capabilities: [], executionCapabilities: importExecutionCapabilities(), executionCapabilitiesConfirmed: false });
    let openedProfileId = '', error = $state(''), selectionError = $state<string | ModelValidationIssue>(''), selectionNotice = $state(''), catalogWarning = $state('');
    let busy = $state(false), discoveringEndpoint = $state(''), catalogWidth = $state(0), focusedEndpoint = $state(''), endpointQuery = $state(''), discoveryNotice = $state(''), discoveryError = $state('');
    let discoveredModels = $state<Record<string, DiscoveredModelCatalog>>({}), credentialGenerations = $state<Record<string, number>>({}), pendingCredentials = $state<Record<string, PendingCredential>>({}), expandedEndpoints = $state<Record<string, boolean>>({});
    let savedCatalog = $state<RemoteProfile[]>(untrack(() => copyRemoteCatalog(profiles))), draftCatalog = $state<RemoteProfile[]>(untrack(() => copyRemoteCatalog(profiles)));

    $effect(() => {
        const name = requestedEndpointName, editor = creation;
        if (editor && name) { requestedEndpointName = ''; untrack(() => name === '__new__' ? editor.open() : editor.open(undefined, '', name)); }
    });
    const catalogDirty = $derived(catalogDraftDirty(savedCatalog, draftCatalog));
    const catalogError = $derived(catalogDirty ? catalogDraftValidationError(draftCatalog) : null);
    const pendingReview = $derived(catalogError?.cause?.code === 'modelValidation.executionDeclaration'
        ? draftCatalog.find(model => model.executionCapabilities == null) : undefined);
    $effect(() => { const incoming = profiles; if (!catalogDirty) { savedCatalog = copyRemoteCatalog(incoming); draftCatalog = copyRemoteCatalog(incoming); } });

    const splitCatalog = $derived(catalogWidth >= 800);
    const groups = $derived(groupedProfiles(draftCatalog).map(group => ({
        ...group, address: endpointAddress(group.endpoint.baseURL), label: endpointLabel(group.endpoint.name),
    })));
    const filteredGroups = $derived.by(() => {
        const q = endpointQuery.trim().toLowerCase();
        return !q ? groups : groups.filter(g => (g.label || '').toLowerCase().includes(q) || g.address.toLowerCase().includes(q) || g.models.some(m => (m.displayName || m.modelName || '').toLowerCase().includes(q)));
    });
    const primaryModelId = $derived(primaryChatModelId(draftCatalog));
    const selectedGroup = $derived(filteredGroups.find(g => g.endpoint.id === focusedEndpoint) ?? filteredGroups.find(g => g.models.some(m => m.id === primaryModelId)) ?? filteredGroups[0]);
    const editableGroups = $derived(groups.filter(g => g.models.some(m => m.provider === 'openai-compatible')));
    const thinkingOptions = $derived(reasoningOptions(thinking, editing?.endpoint.wireProtocol ?? '', Number(draft.maxOutputTokens ?? 16384)));
    const displayedEfforts = $derived([...new Set([...protocolEfforts, ...thinking.efforts])]);
    const declarationError = $derived<ModelValidationIssue | null>(metadata.executionCapabilitiesConfirmed ? null : { code: 'modelValidation.executionDeclaration' });
    const thinkingError = $derived(reasoningExecutionValidationError(thinking, metadata.executionCapabilities) ?? reasoningValidationError(thinking, editing?.endpoint.wireProtocol ?? '', Number(draft.maxOutputTokens ?? 16384)));
    const parameterError = $derived(editing ? executionParameterValidationError({ ...editing, parameters: { ...editing.parameters, ...draft }, executionCapabilities: metadata.executionCapabilities, reasoning: thinking }) : null);
    const legacyThinkingDefault = $derived(editing?.endpoint.wireProtocol === 'chat_completions' && thinking.control === 'effort' && ['concise', 'balanced', 'detailed'].includes(thinking.defaultPreference ?? ''));
    const invalidThinkingDefault = $derived(!legacyThinkingDefault && thinking.defaultPreference != null && thinking.defaultPreference !== 'automatic' && !thinkingOptions.includes(thinking.defaultPreference));
    const dirty = $derived(!!editing && (Object.keys(metadataChanges(editing, metadata)).length > 0 || Object.keys(parameterChanges(editing.parameters, draft)).length > 0 || Object.keys(reasoningChanges(editing.reasoning, thinking)).length > 0));

    const capabilityTitle = (v: string) => v === 'image_generation' ? t($locale, 'remote.execution.image_generation') : capabilities.includes(v) ? t($locale, `remote.capability.${v}`) : v;
    const thinkingTitle = (v: string) => ['concise', 'balanced', 'detailed', 'automatic'].includes(v) ? t($locale, `remote.thinking.${v}`) : protocolEfforts.includes(v) ? t($locale, `modelDisplay.effort.${v}`) : v;
    function modelCapabilitySummary(model: RemoteProfile): string[] {
        const exec = model.executionCapabilities as (RemoteProfile['executionCapabilities'] & { image_generation?: boolean }) | null | undefined;
        const labels = (model.capabilities || []).map(capabilityTitle);
        if (Boolean(exec?.imageGeneration || exec?.image_generation || model.capabilities?.includes('image_generation')) && !(model.capabilities || []).includes('image_generation')) labels.push(t($locale, 'remote.execution.image_generation'));
        return labels;
    }
    async function edit(model: RemoteProfile) {
        editing = model; metadata = metadataDraft(model); draft = { ...model.parameters }; thinking = reasoningDraft(model.reasoning); error = '';
        await tick();
        if (editing !== model || !dialog?.isConnected || dialog.open) return;
        dialog.showModal();
        if (declarationError) {
            const target = dialog.querySelector<HTMLElement>('.execution-capabilities input');
            target?.focus({ preventScroll: true });
            target?.closest('.execution-capabilities')?.scrollIntoView({ block: 'center' });
        }
    }
    $effect(() => {
        if (!openProfileId || openProfileId === openedProfileId || !dialog) return;
        const model = draftCatalog.find(p => p.id === openProfileId);
        if (model) { focusedEndpoint = model.endpoint.id; openedProfileId = openProfileId; void edit(model); }
    });
    async function discover(group: ReturnType<typeof groupedProfiles>[number]) {
        if (busy || discoveringEndpoint || !endpointDiscoveryMatchesSaved(savedCatalog, draftCatalog, group.endpoint.id)) return;
        discoveringEndpoint = group.endpoint.id;
        const gen = credentialGenerations[group.endpoint.id] ?? 0;
        discoveryNotice = discoveryError = '';
        try {
            const result = await api<{ models: string[] }>(`/api/model-endpoints/${encodeURIComponent(group.endpoint.id)}/discover`, { method: 'POST' });
            if ((credentialGenerations[group.endpoint.id] ?? 0) !== gen || !endpointDiscoveryMatchesSaved(savedCatalog, draftCatalog, group.endpoint.id)) return;
            const existing = new Set(group.models.map(m => m.modelName)), models = [...new Set(result.models.map(n => n.trim()).filter(Boolean))];
            discoveredModels = { ...discoveredModels, [group.endpoint.id]: { baseURL: group.endpoint.baseURL, wireProtocol: group.endpoint.wireProtocol, models } };
            const available = models.filter(n => !existing.has(n));
            discoveryNotice = t($locale, available.length ? 'remote.discovery_count' : 'remote.discovery_empty', { count: available.length });
        } catch (cause) { if ((credentialGenerations[group.endpoint.id] ?? 0) === gen) discoveryError = errorMessage(cause); }
        finally { discoveringEndpoint = ''; }
    }
    function editEndpoint(endpointId: string) {
        const saved = savedCatalog.find(p => p.endpoint.id === endpointId);
        try { endpointEditor.open(draftCatalog, endpointId, saved?.endpoint.baseURL); }
        catch (cause) { selectionError = cause instanceof ModelValidationError ? cause.issue : errorMessage(cause); }
    }
    function stageEndpointChanges(id: string, changes: EndpointDraft) {
        selectionNotice = '';
        draftCatalog = stageEndpoint(draftCatalog, id, changes);
        const key = pendingCredentials[id];
        if (key && (key.baseURL !== changes.baseURL || key.wireProtocol !== changes.wireProtocol)) {
            delete pendingCredentials[id];
            catalogWarning = 'remote.key_cleared';
        }
    }
    function setEndpointEnabled(endpointId: string, enabled: boolean) { selectionNotice = ''; draftCatalog = stageEndpoint(draftCatalog, endpointId, { enabled }); }
    function setModelEnabled(model: RemoteProfile, enabled: boolean) { selectionNotice = ''; draftCatalog = stageModel(draftCatalog, model.id, { enabled }); }
    function setModelAsDefault(target: RemoteProfile) {
        selectionNotice = '';
        const otherMax = draftCatalog.filter(m => m.id !== target.id && m.enabled && m.endpoint.enabled && m.capabilities.includes('chat')).reduce((max, m) => Math.max(max, m.priority), -1);
        if (otherMax < 0) return;
        if (otherMax >= 100) draftCatalog = draftCatalog.map(m => m.id === target.id ? { ...m, priority: 100 } : (m.priority >= 100 && m.enabled && m.endpoint.enabled && m.capabilities.includes('chat')) ? { ...m, priority: 99 } : m);
        else draftCatalog = stageModel(draftCatalog, target.id, { priority: Math.min(100, Math.max(target.priority, otherMax + 1)) });
    }
    async function mutateCatalog(action: 'move_endpoint' | 'move_model' | 'delete_endpoint' | 'delete_model', targetId: string, name: string, direction?: -1 | 1) {
        if (busy) return;
        if (action.startsWith('delete')) {
            const ep = action === 'delete_endpoint';
            if (!await confirmation.ask({ title: t($locale, ep ? 'remote.delete_endpoint' : 'remote.delete_model'), description: t($locale, ep ? 'remote.delete_endpoint_body' : 'remote.delete_model_body', { name }), confirmLabel: t($locale, ep ? 'remote.delete_endpoint' : 'remote.delete_model'), destructive: true })) return;
        }
        selectionError = selectionNotice = catalogWarning = '';
        draftCatalog = action.startsWith('delete') ? stageCatalogDelete(draftCatalog, action === 'delete_endpoint' ? 'endpoint' : 'model', targetId) : stageCatalogMove(draftCatalog, action === 'move_endpoint' ? 'endpoint' : 'model', targetId, direction!);
        if (action.startsWith('delete')) {
            for (const id of Object.keys(pendingCredentials)) {
                if (!draftCatalog.some(p => p.endpoint.id === id)) delete pendingCredentials[id];
            }
        }
    }
    async function close(event?: Event, refresh = false) {
        event?.preventDefault(); if (busy) return;
        if (dirty && !await confirmation.ask({ title: t($locale, 'remote.discard_title'), description: t($locale, 'remote.discard_body'), confirmLabel: t($locale, 'models.discard'), cancelLabel: t($locale, 'models.continueEditing'), destructive: true })) return;
        dialog.close(); editing = undefined;
        if (refresh) await reload();
    }
    async function save(event: SubmitEvent) {
        event.preventDefault(); if (busy || !editing || declarationError || thinkingError || parameterError) return;
        busy = true; error = '';
        draftCatalog = stageModel(draftCatalog, editing.id, { ...metadataChanges(editing, metadata), parameters: { ...editing.parameters, ...parameterChanges(editing.parameters, draft) }, reasoning: Object.keys(reasoningChanges(editing.reasoning, thinking)).length ? reasoningDraft(thinking) : editing.reasoning });
        selectionNotice = ''; dialog.close(); editing = undefined; busy = false;
    }
    function discardCatalog() { savedCatalog = copyRemoteCatalog(profiles); draftCatalog = copyRemoteCatalog(profiles); pendingCredentials = {}; selectionError = ''; }
    const confirmDiscardCatalogDraft = () => !catalogDirty || confirmation.ask({ title: t($locale, 'remote.discard_title'), description: t($locale, 'remote.discard_body'), confirmLabel: t($locale, 'models.discard'), destructive: true });
    async function confirmDiscardCatalog() { if (!busy && await confirmDiscardCatalogDraft()) discardCatalog(); }
    function closeMenu(target: EventTarget | null) {
        const details = target instanceof Element ? target.closest('details') : null;
        if (details) { details.open = false; details.querySelector('summary')?.focus({ preventScroll: true }); }
    }
    async function reloadCatalog() { if (await confirmDiscardCatalogDraft()) { discardCatalog(); await reload(); } }
    async function saveCatalog(candidate = draftCatalog, stagedKeys = { ...pendingCredentials }): Promise<string | null> {
        if (busy) return t($locale, 'models.saving');
        if (dirty) return t($locale, 'remote.unsaved_changes');
        if (!catalogDraftDirty(savedCatalog, candidate)) return null;
        const validation = catalogDraftValidationError(candidate);
        if (validation) return modelValidationText($locale, validation);
        busy = true; selectionError = catalogWarning = selectionNotice = '';
        try {
            const result = await api<{ profiles: RemoteProfile[]; credentialCleanupPending?: boolean }>('/api/model-profiles/catalog/replace', { method: 'POST', body: JSON.stringify(catalogReplacement(savedCatalog, candidate)) });
            savedCatalog = copyRemoteCatalog(result.profiles); draftCatalog = copyRemoteCatalog(result.profiles); pendingCredentials = {};
            let credSaveFailed = false;
            for (const [epId, key] of Object.entries(stagedKeys)) {
                const saved = result.profiles.filter(p => p.endpoint.id === epId);
                if (!saved.length) continue;
                try {
                    const current = credentialSnapshot(await api<EndpointCredential>(credentialPath(epId), { cache: 'no-store' }), epId);
                    // Catalog and secret writes have separate revisions. Do not adopt
                    // an address, key, or model edited in between by another client.
                    if (current.baseURL !== key.baseURL || current.wireProtocol !== key.wireProtocol ||
                        current.hasCredential || Object.keys(current.expectedRevisions).length !== saved.length ||
                        saved.some(p => current.expectedRevisions[p.id] !== p.revision)) {
                        credSaveFailed = true;
                        continue;
                    }
                    await api<EndpointCredential>(credentialPath(epId), {
                        method: 'POST', body: JSON.stringify(credentialRequest(current, 'replace', key.secret)),
                    });
                    credentialGenerations = { ...credentialGenerations, [epId]: (credentialGenerations[epId] ?? 0) + 1 };
                } catch { credSaveFailed = true; }
            }
            onSelectionSaved(result.profiles);
            window.dispatchEvent(new CustomEvent('nola:models-updated'));
            if (credSaveFailed) catalogWarning = 'remote.credential_save_failed';
            else if (result.credentialCleanupPending) catalogWarning = 'remote.credential_cleanup_pending';
            else selectionNotice = t($locale, 'remote.saved');
            return null;
        } catch (cause) {
            if (cause instanceof ApiError && cause.code === 'invalid_credential_binding') {
                return t($locale, 'remote.endpoint_key_hint');
            }
            return cause instanceof ApiError && cause.status === 409 ? t($locale, 'remote.catalog_conflict') : modelValidationText($locale, errorMessage(cause));
        } finally { busy = false; }
    }
    async function createModel(profile: RemoteProfile, apiKey?: string): Promise<string | null> {
        const next = [...draftCatalog, profile];
        focusedEndpoint = profile.endpoint.id; expandedEndpoints = { ...expandedEndpoints, [profile.endpoint.id]: true };
        const { id, baseURL, wireProtocol } = profile.endpoint;
        const key = apiKey ? { baseURL, wireProtocol, secret: apiKey } : undefined;
        if (!catalogDirty) return saveCatalog(next, key ? { [id]: key } : {});
        selectionNotice = ''; draftCatalog = next;
        if (key) pendingCredentials[id] = key;
        return null;
    }
    async function submitCatalog() { const failure = await saveCatalog(); if (failure) selectionError = failure; }
    const beforeUnload = workspaceBeforeUnload(() => dirty || catalogDirty);
</script>

<svelte:window onbeforeunload={beforeUnload} />
<ConfirmationDialog bind:this={confirmation} />
<ModelEndpointEditor bind:this={endpointEditor} onStage={stageEndpointChanges} />
<EndpointCredentialEditor bind:this={credentialEditor} onBusyChange={v => (busy = v)} onChanged={endpointID => { credentialGenerations = { ...credentialGenerations, [endpointID]: (credentialGenerations[endpointID] ?? 0) + 1 }; const next = { ...discoveredModels }; delete next[endpointID]; discoveredModels = next; }} />
<CreateRemoteModel bind:this={creation} profiles={draftCatalog} stageOnly={catalogDirty} onCreate={createModel} />
{#if selectionError}<div class="notice error" role="alert">{modelValidationText($locale, selectionError)} <button type="button" disabled={busy} onclick={reloadCatalog}>{t($locale, 'models.reload')}</button></div>{/if}
{#if catalogError && !pendingReview}<div class="notice error" role="alert">{modelValidationText($locale, catalogError)}</div>{/if}
{#if selectionNotice}<p role="status">{selectionNotice}</p>{/if}
{#if catalogWarning}<p class="notice error" role="alert">{t($locale, catalogWarning)}</p>{/if}
{#if discoveryError}<div class="notice error" role="alert">{t($locale, 'remote.refresh_failed')}<details><summary class="disclosure-toggle">{t($locale, 'a2ui.details')}</summary>{discoveryError}</details></div>{/if}
{#if discoveryNotice}<p role="status">{discoveryNotice}</p>{/if}
{#if !hostedInToolbar && draftCatalog.length}<div class="catalog-actions"><button type="button" class:primary={!catalogDirty} disabled={busy} onclick={() => creation?.open()}>{t($locale, 'remote.add_endpoint_model')}</button></div>{/if}
{#if !draftCatalog.length && !profiles.some(p => p.connectionId)}
<div class="empty-catalog-card">
    <div class="empty-catalog-icon" aria-hidden="true"><svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9" /><path d="M3.6 9h16.8M3.6 15h16.8" /><path d="M12 3a13.5 13.5 0 0 0 0 18M12 3a13.5 13.5 0 0 1 0 18" /></svg></div>
    <div class="empty-catalog-body">
        <h3 class="empty-catalog-title">{t($locale, 'remote.empty_catalog_title')}</h3>
        <p class="empty-catalog">{t($locale, 'remote.empty_catalog')}</p>
        <div class="empty-catalog-actions">
            <button type="button" class="primary" data-testid="model-new-endpoint" disabled={busy} onclick={() => creation?.open()}><svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 5v14M5 12h14" /></svg><span>{t($locale, 'remote.add_endpoint_model')}</span></button>
        </div>
    </div>
</div>
{/if}
<div class="catalog-layout" class:split={splitCatalog && draftCatalog.length > 0} bind:clientWidth={catalogWidth}>
    {#if draftCatalog.length}
        <div class="endpoint-rail">
            <input type="search" class="endpoint-search" bind:value={endpointQuery} placeholder={t($locale, 'connections.search')} aria-label={t($locale, 'connections.search')} />
            {#if splitCatalog}
                {#each filteredGroups as group (group.endpoint.id)}
                    <button type="button" class="endpoint-choice" aria-pressed={selectedGroup === group} onclick={() => (focusedEndpoint = group.endpoint.id)}>
                        <span class="endpoint-monogram" aria-hidden="true">{(group.label || group.address || 'A').slice(0, 1).toUpperCase()}</span>
                        <span class="endpoint-summary-copy"><strong>{group.label || group.address}</strong><small>{protocolTitle(group.endpoint.wireProtocol)} · {group.models.filter(m => m.enabled).length}/{group.models.length}</small></span>
                    </button>
                {/each}
            {/if}
        </div>
    {/if}
    <div class="groups">
    {#if draftCatalog.length}{#if filteredGroups.length}<p class="routing-policy">{t($locale, 'remote.routing_policy')}</p>{:else}<p role="status" class="muted">{t($locale, 'connections.noMatches')}</p>{/if}{/if}
    {#each splitCatalog && selectedGroup ? [selectedGroup] : filteredGroups as group (group.endpoint.id)}
        {@const credentialsBlocked = catalogDirty || !savedCatalog.some(m => m.endpoint.id === group.endpoint.id)}
        {@const enabledCount = group.models.filter(m => m.enabled).length}
        {@const hasEditable = group.models.some(m => m.provider === 'openai-compatible')}
        <details class="endpoint-card mac-endpoint-card" open={expandedEndpoints[group.endpoint.id] ?? (splitCatalog || filteredGroups.length === 1)} ontoggle={e => { expandedEndpoints = { ...expandedEndpoints, [group.endpoint.id]: e.currentTarget.open }; }}>
            <summary class="endpoint-summary mac-endpoint-summary">
                <span class="endpoint-monogram" aria-hidden="true">{(group.label || group.address || 'A').slice(0, 1).toUpperCase()}</span>
                <span class="endpoint-summary-copy"><strong>{group.label || t($locale, 'credential.endpoint')}</strong>{#if group.address}<small dir="ltr" class="muted">{group.address}</small>{/if}</span>
                <span class="endpoint-summary-meta"><span class="endpoint-pill">{protocolTitle(group.endpoint.wireProtocol)}</span><span class="endpoint-pill" class:active={group.endpoint.enabled && enabledCount > 0}>{enabledCount}/{group.models.length}</span></span>
            </summary>
            <header class="row between endpoint-head">
                <PluginOrigin id={group.endpoint.id}/>
                {#if hasEditable}<label class="inline-toggle"><input type="checkbox" role="switch" checked={group.endpoint.enabled} disabled={busy} aria-label={t($locale, 'remote.enable_endpoint')} onchange={e => setEndpointEnabled(group.endpoint.id, e.currentTarget.checked)} />{t($locale, 'remote.enable_endpoint')}</label>{/if}
                <div class="actions wide-actions">
                    <button type="button" class="endpoint-credentials" aria-label={t($locale, 'remote.credentials')}
                        disabled={busy || credentialsBlocked} title={credentialsBlocked ? t($locale, 'remote.credentials_save_first') : undefined}
                        onclick={() => credentialEditor.open(group.endpoint.id, group.endpoint.name || '')}>
                        {t($locale, 'remote.credentials')}
                    </button>
                    <button type="button" class="endpoint-edit" data-testid="model-edit-address" aria-label={t($locale, 'remote.edit_endpoint')}
                        disabled={busy || !group.endpoint.id} onclick={() => editEndpoint(group.endpoint.id)}>
                        <span class="edit-full">{t($locale, 'remote.edit_endpoint')}</span>
                        <span class="edit-short">{t($locale, 'remote.edit_short')}</span>
                    </button>
                </div>
                <details class="compact-actions" class:sortable={hasEditable} use:dismissibleDisclosure>
                    <summary>{t($locale, 'remote.more_actions')}</summary>
                    <div class="compact-menu" popover="manual" use:anchoredPopover>
                        <button class="compact-only" type="button" aria-label={t($locale, 'remote.credentials')}
                            disabled={busy || credentialsBlocked} title={credentialsBlocked ? t($locale, 'remote.credentials_save_first') : undefined}
                            onclick={e => { closeMenu(e.currentTarget); credentialEditor.open(group.endpoint.id, group.endpoint.name || ''); }}>
                            {t($locale, 'remote.credentials')}
                        </button>
                        {#if hasEditable}
                            {@const position = editableGroups.findIndex(i => i.endpoint.id === group.endpoint.id)}
                            <button type="button" aria-label={t($locale, 'remote.move_up')} disabled={busy || position <= 0} onclick={e => { closeMenu(e.currentTarget); void mutateCatalog('move_endpoint', group.endpoint.id, group.endpoint.name, -1); }}>{t($locale, 'remote.move_up')}</button>
                            <button type="button" aria-label={t($locale, 'remote.move_down')} disabled={busy || position >= editableGroups.length - 1} onclick={e => { closeMenu(e.currentTarget); void mutateCatalog('move_endpoint', group.endpoint.id, group.endpoint.name, 1); }}>{t($locale, 'remote.move_down')}</button>
                            <button type="button" class="danger" aria-label={t($locale, 'remote.delete_endpoint')} disabled={busy} onclick={e => { closeMenu(e.currentTarget); void mutateCatalog('delete_endpoint', group.endpoint.id, group.endpoint.name); }}>{t($locale, 'remote.delete_endpoint')}</button>
                        {/if}
                    </div>
                </details>
            </header>
            {#if credentialsBlocked}<p class="muted credentials-hint">{t($locale, 'remote.credentials_save_first')}</p>{/if}
            <div class="model-toolbar row between"><h3>{t($locale, 'remote.models')} <span class="muted">{group.models.length}</span></h3>
                {#if group.endpoint.baseURL && group.endpoint.id}
                    {@const discovered = discoveredModelsForEndpoint(discoveredModels[group.endpoint.id], group.endpoint)}
                    {@const savedNames = new Set(group.models.map(m => m.modelName))}
                    <div class="actions">
                        {#if endpointDiscoveryMatchesSaved(savedCatalog, draftCatalog, group.endpoint.id) && discovered.length}
                            <details class="discovered" use:dismissibleDisclosure><summary class="disclosure-toggle">{t($locale, 'remote.models')} ({discovered.length})</summary><div class="discovered-list" popover="manual" use:anchoredPopover>{#each discovered as name (name)}<button type="button" aria-label={name} disabled={busy || !hasEditable || savedNames.has(name)} onclick={e => { closeMenu(e.currentTarget); creation?.open(group.endpoint, name); }}>{savedNames.has(name) ? '✓ ' : ''}{name}</button>{/each}</div></details>
                        {/if}
                        <button type="button" aria-label={discoveringEndpoint === group.endpoint.id ? t($locale, 'remote.discovering') : t($locale, 'remote.refresh_models')} disabled={busy || !!discoveringEndpoint || !endpointDiscoveryMatchesSaved(savedCatalog, draftCatalog, group.endpoint.id)} onclick={() => discover(group)}>{discoveringEndpoint === group.endpoint.id ? t($locale, 'remote.discovering') : t($locale, 'remote.refresh_models')}</button>
                        {#if hasEditable}<button type="button" aria-label={t($locale, 'remote.add_model')} disabled={busy} onclick={() => creation?.open(group.endpoint)}>{t($locale, 'remote.add_model')}</button>{/if}
                    </div>
                {/if}
            </div>
            {#each group.models as model (model.id)}
                {@const canTest = !catalogDirty && model.enabled && model.endpoint.enabled && model.capabilities.includes('chat') && savedCatalog.some(s => s.id === model.id && s.enabled && s.endpoint.enabled)}
                {@const modelLabel = model.displayName || model.modelName}
                <article class="model">
                    <div class="row between">
                        <div class="identity"><h2>{modelLabel}</h2>{#if model.displayName && model.displayName !== model.modelName}<p class="muted">{model.modelName}</p>{/if}</div>
                        <div class="actions wide-actions">
                            {#if model.provider === 'openai-compatible' && model.enabled && group.endpoint.enabled && model.capabilities.includes('chat')}
                                {#if primaryModelId === model.id}<span class="default-badge">{t($locale, 'remote.default_active')}</span>{:else}<button type="button" class="use-default-btn" disabled={busy} onclick={() => setModelAsDefault(model)}>{t($locale, 'remote.set_default')}</button>{/if}
                            {/if}
                            {#if canTest}<a class="button" href={'/model-test?profile=' + encodeURIComponent(model.id)}>{t($locale, 'modelTest.title')}</a>{/if}
                            <button type="button" aria-label={`${t($locale, 'models.configure')}: ${modelLabel}`} onclick={() => edit(model)} disabled={busy}>{t($locale, 'models.configure')}…</button>
                        </div>
                        <details class="compact-actions" class:sortable={model.provider === 'openai-compatible'} use:dismissibleDisclosure><summary>{t($locale, 'remote.more_actions')}</summary><div class="compact-menu" popover="manual" use:anchoredPopover>
                            {#if canTest}<a class="button compact-only" href={'/model-test?profile=' + encodeURIComponent(model.id)} onclick={e => closeMenu(e.currentTarget)}>{t($locale, 'modelTest.title')}</a>{/if}
                            {#if model.provider === 'openai-compatible' && model.enabled && group.endpoint.enabled && model.capabilities.includes('chat') && primaryModelId !== model.id}<button class="compact-only" type="button" onclick={e => { closeMenu(e.currentTarget); setModelAsDefault(model); }} disabled={busy}>{t($locale, 'remote.set_default')}</button>{/if}
                            <button class="compact-only" type="button" aria-label={`${t($locale, 'models.configure')}: ${modelLabel}`} onclick={e => { closeMenu(e.currentTarget); void edit(model); }} disabled={busy}>{t($locale, 'models.configure')}…</button>
                            {#if model.provider === 'openai-compatible'}
                                {@const members = group.models.filter(v => v.provider === 'openai-compatible')}
                                {@const position = members.findIndex(v => v.id === model.id)}
                                <button type="button" aria-label={t($locale, 'remote.move_up')} disabled={busy || position <= 0} onclick={e => { closeMenu(e.currentTarget); void mutateCatalog('move_model', model.id, modelLabel, -1); }}>{t($locale, 'remote.move_up')}</button>
                                <button type="button" aria-label={t($locale, 'remote.move_down')} disabled={busy || position >= members.length - 1} onclick={e => { closeMenu(e.currentTarget); void mutateCatalog('move_model', model.id, modelLabel, 1); }}>{t($locale, 'remote.move_down')}</button>
                                <button type="button" class="danger" aria-label={t($locale, 'remote.delete_model')} disabled={busy || members.length <= 1} onclick={e => { closeMenu(e.currentTarget); void mutateCatalog('delete_model', model.id, modelLabel); }}>{t($locale, 'remote.delete_model')}</button>
                            {/if}
                        </div></details>
                    </div>
                    {#if model.provider === 'openai-compatible'}<label class="inline-toggle"><input type="checkbox" role="switch" checked={model.enabled} disabled={busy} aria-label={`${t($locale, 'remote.enable_model')}: ${modelLabel}`} onchange={e => setModelEnabled(model, e.currentTarget.checked)} />{t($locale, 'remote.enable_model')}</label>{/if}
                    <p class="muted">{t($locale, 'remote.priority')} {model.priority}{primaryModelId === model.id ? ` · ${t($locale, 'remote.default_model')}` : ''}</p>
                    <p class="muted">{modelCapabilitySummary(model).join(' · ')}</p>
                    {#if model.executionCapabilities == null}<p class="capability-notice">{t($locale, 'remote.execution_confirm_required')} <button type="button" aria-label={`${t($locale, 'models.configure')}: ${modelLabel}`} onclick={() => edit(model)} disabled={busy}>{t($locale, 'models.configure')}…</button></p>
                    {:else if !model.executionCapabilities.toolCalls}<p class="muted">{t($locale, 'remote.execution_text_only')}</p>{/if}
                    {#if model.reasoning?.control === 'effort'}<p class="muted">{t($locale, 'remote.effort_summary', { values: model.reasoning.efforts?.join(' / ') ?? '' })}</p>{/if}
                    {#if model.reasoning?.control === 'budget'}<p class="muted">{t($locale, 'remote.budget_summary', { values: model.reasoning.budgets?.join(' / ') ?? '' })}</p>{/if}
                </article>
            {/each}
        </details>
    {/each}
    </div>
</div>
{#if catalogDirty}
    <div class="sticky-save-bar" role="region" aria-label={t($locale, 'remote.unsaved_changes')}>
        {#if pendingReview}
            <span class="sticky-save-label" role="status">{pendingReview.displayName || pendingReview.modelName}</span>
        {:else}
            <span class="sticky-save-label" role="status">{t($locale, 'remote.unsaved_changes')}</span>
        {/if}
        <div class="sticky-save-actions">
            <button type="button" class="danger" disabled={busy} onclick={confirmDiscardCatalog}>{t($locale, 'models.discard')}</button>
            {#if pendingReview}
                {@const target = pendingReview}
                <button type="button" class="primary" data-testid="model-review-capabilities" disabled={busy}
                    onclick={() => edit(target)}>{t($locale, 'remote.execution_confirm_required')}</button>
            {:else}
                <button type="button" class="primary" disabled={busy || !!catalogError} onclick={submitCatalog}>
                    {t($locale, busy ? 'models.saving' : 'models.save')}
                </button>
            {/if}
        </div>
    </div>
{/if}
<dialog data-testid="model-preferences" use:ownDialog use:dialogBackdropDismiss={() => { if (!busy) void close(); }} bind:this={dialog} oncancel={close} aria-label={t($locale, 'remote.configure_title', { name: editing?.displayName || editing?.modelName || '' })}>
    {#if editing}<form onsubmit={save} aria-busy={busy}>
        <h2>{editing.displayName || editing.modelName}</h2>
        <div class="preference-body">
            <p class="muted">{t($locale, 'remote.defaults_hint')}</p>
            {#if error}<div role="alert" class="error"><p>{error}</p><button type="button" disabled={busy} onclick={() => close(undefined, true)}>{t($locale, 'remote.discard_refresh')}</button></div>{/if}
            <fieldset disabled={busy}>
                <legend>{t($locale, 'remote.model')}</legend>
                <div class="fields"><label>{t($locale, 'remote.display_name')}<input bind:value={metadata.displayName} maxlength="512" required /></label></div>
                <div class="efforts"><label><input type="checkbox" role="switch" bind:checked={metadata.enabled} />{t($locale, 'remote.enable_model')}</label></div>
                <p class="muted">{t($locale, 'remote.capabilities_hint')}</p>
                <div class="efforts">{#each capabilities as capability}<label><input type="checkbox" value={capability} bind:group={metadata.capabilities} />{capabilityTitle(capability)}</label>{/each}</div>
                <p class="muted">{t($locale, 'remote.execution_capabilities_hint')}</p>
                <div class="efforts execution-capabilities">
                    <label><input type="checkbox" bind:checked={metadata.executionCapabilities.toolCalls} onchange={() => { metadata.executionCapabilitiesConfirmed = true; }} />{t($locale, 'remote.execution.tool_calls')}</label>
                    <label><input type="checkbox" bind:checked={metadata.executionCapabilities.imageInput} onchange={() => { metadata.executionCapabilitiesConfirmed = true; }} />{t($locale, 'remote.execution.image_input')}</label>
                    <label><input type="checkbox" bind:checked={metadata.executionCapabilities.imageGeneration} onchange={() => { metadata.executionCapabilitiesConfirmed = true; }} />{t($locale, 'remote.execution.image_generation')}</label>
                    <label><input type="checkbox" bind:checked={metadata.executionCapabilities.reasoning} onchange={() => { metadata.executionCapabilitiesConfirmed = true; if (!metadata.executionCapabilities.reasoning) metadata.executionCapabilities.samplingRequiresNoReasoning = false; }} />{t($locale, 'remote.execution.reasoning')}</label>
                    <label><input type="checkbox" bind:checked={metadata.executionCapabilities.samplingParameters} onchange={() => { metadata.executionCapabilitiesConfirmed = true; if (!metadata.executionCapabilities.samplingParameters) { metadata.executionCapabilities.samplingRequiresNoReasoning = false; draft.temperature = draft.topP = draft.topK = null; } }} />{t($locale, 'remote.execution.sampling')}</label>
                    <label><input type="checkbox" bind:checked={metadata.executionCapabilities.samplingRequiresNoReasoning} onchange={() => { metadata.executionCapabilitiesConfirmed = true; }} disabled={!metadata.executionCapabilities.samplingParameters || !metadata.executionCapabilities.reasoning} />{t($locale, 'remote.execution.sampling_none_only')}</label>
                </div>
                {#if declarationError}
                    <p class="capability-notice" role="status">{modelValidationText($locale, declarationError)}</p>
                {:else}
                    <p class="muted">{t($locale, 'remote.execution_unchecked_hint')}</p>
                {/if}
            </fieldset>
            <div class="fields">{#each primaryFields as field}<label>{t($locale, field.label)}<input type="number" value={field.optional ? (draft[field.key] == null ? '' : Number(draft[field.key])) : Number(draft[field.key] ?? 0)} placeholder={field.placeholder ? t($locale, field.placeholder) : undefined} oninput={e => (draft[field.key] = field.optional && e.currentTarget.value === '' ? null : e.currentTarget.valueAsNumber)} min={field.min} max={field.max} step={field.step === 1 ? 1 : 'any'} disabled={busy} required={!field.optional} /></label>{/each}</div>
            <details class="disclosure">
                <summary>{t($locale, 'remote.advanced')}</summary>
                <div class="fields advanced-fields">
                    {#each samplingFields as field}<label>{t($locale, field.label)}<input type="number" value={draft[field.key] == null ? '' : Number(draft[field.key])} placeholder={t($locale, 'models.samplingDefaultPlaceholder')} oninput={e => { const raw = e.currentTarget.value; draft[field.key] = raw === '' ? null : e.currentTarget.valueAsNumber; if (raw !== '' && !metadata.executionCapabilities.samplingParameters) metadata.executionCapabilities.samplingParameters = true; }} min={field.min} max={field.max} step={field.step === 1 ? 1 : 'any'} disabled={busy} /></label>{/each}
                    <label>{t($locale, 'remote.priority')}<input type="number" bind:value={metadata.priority} min="0" max="100" step="1" disabled={busy} required /></label>
                    {#if editing.endpoint.wireProtocol === 'chat_completions'}<label>{t($locale, 'remote.execution.output_field')}<select bind:value={metadata.executionCapabilities.chatOutputTokenField} disabled={busy}><option value="auto">{t($locale, 'remote.execution.output_auto')}</option><option value="max_tokens">max_tokens</option><option value="max_completion_tokens">max_completion_tokens</option></select></label>{/if}
                    {#each penaltyFields as field}<label>{t($locale, field.label)}<input type="number" value={Number(draft[field.key] ?? 0)} oninput={e => (draft[field.key] = e.currentTarget.valueAsNumber)} min={field.min} max={field.max} step={field.step === 1 ? 1 : 'any'} disabled={busy} required /></label>{/each}
                    <label>{t($locale, 'remote.seed')}<input type="number" value={draft.seed == null ? '' : Number(draft.seed)} oninput={e => (draft.seed = e.currentTarget.value === '' ? null : e.currentTarget.valueAsNumber)} step="1" disabled={busy} /></label>
                    <label>{t($locale, 'remote.stop_sequences')}<textarea value={String(draft.stopSequences || '')} oninput={e => (draft.stopSequences = e.currentTarget.value)} disabled={busy}></textarea></label>
                </div>
            </details>
            <fieldset disabled={busy}>
                <legend>{t($locale, 'remote.thinking.title')}</legend>
                <p class="muted">{t($locale, 'remote.thinking.hint')}</p>
                <label>{t($locale, 'remote.thinking.control')}<select bind:value={thinking.control} onchange={() => { thinking.defaultPreference = null; }}><option value="automatic">{t($locale, 'remote.thinking.automatic')}</option><option value="effort">{t($locale, 'remote.thinking.effort')}</option>{#if editing.endpoint.wireProtocol === 'anthropic'}<option value="budget">{t($locale, 'remote.thinking.budget')}</option>{/if}</select></label>
                {#if thinking.control === 'effort'}
                    <div class="efforts">{#each displayedEfforts as effort}<label><input type="checkbox" value={effort} bind:group={thinking.efforts} />{protocolEfforts.includes(effort) ? thinkingTitle(effort) : t($locale, 'remote.thinking.check', { value: effort })}</label>{/each}</div>
                    {#if !['responses', 'siwc_responses'].includes(editing.endpoint.wireProtocol)}<p class="muted">{t($locale, 'remote.thinking.tiers_hint')}</p>{/if}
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
        <div class="actions">
            <button type="button" onclick={() => close()} disabled={busy}>{t($locale, 'shell.cancel')}</button>
            {#if declarationError}
                <button class="primary" type="button" data-testid="model-confirm-capabilities"
                    disabled={busy || !!thinkingError || !!parameterError}
                    onclick={event => {
                        const form = event.currentTarget.form;
                        if (!form?.reportValidity()) return;
                        metadata.executionCapabilitiesConfirmed = true;
                        form.requestSubmit();
                    }}>{t($locale, 'remote.execution_confirm_settings')}</button>
            {:else}
                <button class="primary" disabled={busy || !dirty || !!thinkingError || !!parameterError}>
                    {t($locale, busy ? 'models.saving' : 'remote.apply_changes')}
                </button>
            {/if}
        </div>
    </form>{/if}
</dialog>
<style>
    .endpoint-summary { display: flex; align-items: center; justify-content: space-between; gap: 12px; list-style: none; }
    .endpoint-summary::-webkit-details-marker, .compact-actions summary::-webkit-details-marker, .discovered summary::-webkit-details-marker { display: none; }
    .endpoint-summary::after { content: ''; width: 12px; height: 12px; flex: none; background: currentColor; opacity: .65; -webkit-mask: url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24' fill='none' stroke='black' stroke-width='2.2' stroke-linecap='round' stroke-linejoin='round'%3E%3Cpath d='m6 9 6 6 6-6'/%3E%3C/svg%3E") center / contain no-repeat; mask: url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24' fill='none' stroke='black' stroke-width='2.2' stroke-linecap='round' stroke-linejoin='round'%3E%3Cpath d='m6 9 6 6 6-6'/%3E%3C/svg%3E") center / contain no-repeat; transition: transform var(--motion-fast) ease; }
    .endpoint-card[open] > .endpoint-summary::after { transform: rotate(180deg); } .endpoint-card[open] > summary { margin-bottom: 6px; }
    .catalog-actions { display: flex; flex-wrap: wrap; gap: 8px; justify-content: flex-end; margin: 16px 0; }
    .catalog-actions button, .sticky-save-actions button, .model-toolbar .actions button, .model .wide-actions :is(button, a.button), .endpoint-head .wide-actions button { border-radius: 8px; }
    .sticky-save-bar { position: sticky; bottom: max(12px, env(safe-area-inset-bottom, 0px)); z-index: 20; display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 12px; margin-top: 20px; padding: 12px 18px; border-radius: 14px; border: 1px solid color-mix(in srgb, var(--warning) 42%, var(--glass-rim)); background: var(--dialog-bg, var(--surface)); box-shadow: var(--dialog-shadow); }
    .sticky-save-label { overflow-wrap: anywhere; font-size: 0.9rem; font-weight: 550; color: var(--content); } .sticky-save-actions { display: flex; flex-wrap: wrap; justify-content: flex-end; align-items: center; gap: 8px; margin-inline-start: auto; }
    .default-badge { display: inline-flex; align-items: center; padding: 3px 10px; border-radius: 999px; background: color-mix(in srgb, var(--success) 14%, transparent); border: 1px solid color-mix(in srgb, var(--success) 32%, transparent); color: var(--success); font-size: 12px; font-weight: 600; white-space: nowrap; }
    .model .wide-actions .use-default-btn { border: 1px solid var(--border); border-radius: 8px; padding: 4px 12px; font-size: 12.5px; }
    .empty-catalog-card {
        display: flex; align-items: flex-start; gap: 14px; text-align: start;
        background: var(--surface); border: 1px solid var(--hairline); border-radius: var(--panel-radius);
        padding: 22px 24px;
    }
    .empty-catalog-icon {
        display: grid; place-items: center; flex: none; width: 42px; height: 42px;
        border-radius: var(--field-radius); background: var(--row-selected); color: var(--content);
    }
    .empty-catalog-body { display: grid; gap: 5px; min-width: 0; flex: 1; }
    .empty-catalog-title { margin: 0; font-size: 1rem; font-weight: 600; color: var(--content); line-height: 1.4; }
    .empty-catalog { margin: 0; font-size: var(--text-panel); color: var(--content); line-height: 1.5; max-width: 65ch; }
    .empty-catalog-actions { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; margin-top: 10px; }
    .empty-catalog-actions button {
        display: inline-flex; align-items: center; justify-content: center; gap: 6px; min-height: 36px;
        padding: 6px 14px; font-size: var(--text-panel);
    }
    @container catalog (max-width: 480px) {
        .empty-catalog-card { flex-direction: column; gap: 12px; padding: 16px; }
        .empty-catalog-body { width: 100%; }
        .empty-catalog-actions button { width: 100%; min-height: 44px; }
    }
    @media (pointer: coarse) { .empty-catalog-actions button { min-height: 44px; } }
    .routing-policy { padding: 12px 0; color: var(--muted); line-height: 1.6; }
    .endpoint-card { min-width: 0; }
    .endpoint-summary strong { min-width: 0; overflow-wrap: anywhere; font-size: 1rem; } .endpoint-summary > span { flex-shrink: 0; font-size: .8125rem; }
    .endpoint-card, .model { container-type: inline-size; } .model { border-top: 1px solid var(--hairline); padding: 16px 0 6px; }
    .model .wide-actions button, .endpoint-head .wide-actions button { background: transparent; border-color: transparent; }
    .model .wide-actions button:not(.use-default-btn):hover:not(:disabled), .endpoint-head .wide-actions button:hover:not(:disabled) { border-color: transparent; }
    .endpoint-head { padding-bottom: 12px; } .model-toolbar { border-top: 1px solid var(--hairline); padding-block: 12px; }
    .model > .muted { font-size: 13px; margin: 4px 0; } .model > .inline-toggle { margin-block: 8px 2px; }
    .model-toolbar h3 { font-size: 1rem; margin: 0; white-space: nowrap; } .model-toolbar .actions { justify-content: flex-start; }
    .inline-toggle { display: inline-flex; align-items: center; gap: 8px; white-space: nowrap; font-size: .9rem; } .inline-toggle input { width: auto; margin: 0; }
    .capability-notice { color: var(--warning); font-size: .9rem; } .credentials-hint { margin: 8px 0 12px; font-size: .8125rem; }
    .advanced-fields { padding-top: 12px; } .identity { min-width: 0; flex: 1 1 190px; overflow-wrap: anywhere; } .model .actions { flex: 0 1 auto; }
    .compact-actions { display: none; position: relative; flex: none; } .compact-actions.sortable { display: block; }
    .compact-actions summary, .discovered summary { cursor: pointer; border: 1px solid var(--glass-rim); border-radius: 8px; padding: 6px 12px; white-space: nowrap; list-style: none; }
    .compact-menu[popover], .discovered-list[popover] { position: fixed; margin: 0; right: auto; min-width: 0; box-sizing: border-box; }
    .compact-menu, .discovered-list { position: absolute; z-index: 3; right: 0; top: calc(100% + 4px); max-height: 260px; min-width: 220px; max-width: min(440px, 90vw); overflow: auto; background: var(--dialog-bg, var(--surface)); border: 1px solid var(--glass-rim); border-radius: 16px; box-shadow: var(--dialog-shadow); padding: 6px; display: grid; gap: 2px; }
    .compact-actions[open] > .compact-menu, .discovered[open] > .discovered-list { animation: menu-enter var(--motion-base) ease-out; }
    @keyframes menu-enter { from { opacity: 0; transform: translateY(-3px); } to { opacity: 1; transform: translateY(0); } }
    .compact-menu button, .discovered-list button { text-align: start; overflow-wrap: anywhere; } .discovered { position: relative; }
    .wide-actions { margin-inline-start: auto; align-items: center; }
    @container (width > 650px) { .compact-menu .compact-only { display: none; } }
    .edit-short { display: none; }
    @container (max-width: 650px) {
        .model .wide-actions, .endpoint-credentials, .edit-full { display: none; }
        .edit-short { display: inline; }
        .compact-actions { display: block; }
        .endpoint-head { column-gap: 6px; }
        .endpoint-head .wide-actions .endpoint-edit, .compact-actions summary {
            min-height: 44px; padding: 6px 12px; font-size: .9375rem;
            display: inline-flex; align-items: center; justify-content: center;
            color: var(--content); background: var(--control-bg); box-shadow: none;
            border: 1px solid var(--control-border); border-radius: 12px;
        }
        .endpoint-head .wide-actions .endpoint-edit:active, .compact-actions summary:active { background: var(--row-selected); }
    }
    textarea { font: inherit; color: inherit; background: var(--input-bg); border: 1px solid var(--input-border); border-radius: var(--radius-control); padding: 10px 12px; resize: vertical; }
    dialog { max-width: 760px; overflow: hidden; padding: 24px 28px 18px; }
    dialog form { display: flex; flex-direction: column; gap: 12px; max-height: calc(100dvh - 80px); }
    dialog form > h2 { flex: none; font-size: 1.25rem; overflow-wrap: anywhere; margin: 0; max-height: 16dvh; overflow: auto; }
    .preference-body {
        flex: 1 1 auto; display: grid; grid-template-columns: minmax(0, 1fr); gap: 16px;
        min-height: 0; padding: 4px 14px 4px 4px; margin: -4px -12px -4px -4px; overflow: auto; overscroll-behavior: contain;
    }
    .preference-body p { margin: 0; }
    dialog form > .actions {
        border-top: 1px solid var(--border); padding-top: 12px; flex-wrap: wrap; flex: none;
    }
    .sticky-save-actions button, dialog form > .actions button { white-space: normal; overflow-wrap: anywhere; }
    fieldset { border: 0; border-top: 1px solid var(--border); border-radius: 0; padding: 20px 0 0; display: grid; gap: 16px; min-width: 0; }
    legend { padding: 0 12px 0 0; font-weight: 600; font-size: 1rem; }
    .efforts { display: flex; flex-wrap: wrap; gap: 12px; } .efforts label { display: flex; align-items: center; gap: 6px; } .efforts input { width: auto; }
    .execution-capabilities { display: grid; gap: 0; } .execution-capabilities label { justify-content: space-between; flex-direction: row-reverse; min-height: 48px; padding: 12px 0; border-bottom: 1px solid var(--border); }
    .catalog-layout { display: grid; grid-template-columns: minmax(0, 1fr); align-items: start; gap: 14px; }
    .catalog-layout.split { grid-template-columns: clamp(196px, 22%, 248px) minmax(0, 1fr); gap: 24px; }
    .endpoint-rail { display: grid; gap: 6px; min-width: 0; grid-template-columns: minmax(0, 1fr); } .split .endpoint-rail { padding-right: 14px; border-right: 1px solid var(--hairline); }
    .endpoint-search { width: 100%; border-radius: var(--field-radius); padding: 8px 12px; margin-bottom: 4px; }
    .endpoint-choice {
        display: flex; gap: 10px; align-items: center; text-align: start; padding: 10px; min-height: 44px;
        background: transparent; box-shadow: none; border: 0; border-radius: var(--field-radius);
    }
    .endpoint-choice:not([aria-pressed=true]):hover:not(:disabled) { background: var(--row-hover); }
    .endpoint-choice[aria-pressed=true] { background: var(--row-selected); color: var(--content); }
    .endpoint-choice .endpoint-monogram { width: 28px; height: 28px; border-radius: 50%; } .endpoint-choice .endpoint-summary-copy strong { font-size: 13px; overflow-wrap: anywhere; } .endpoint-choice small { color: var(--muted); }
    .groups { display: grid; min-width: 0; gap: 12px; } .groups .routing-policy { margin: 0; font-size: 13px; line-height: 1.5; }
    .mac-endpoint-card { border: 0; border-radius: var(--panel-radius); background: var(--group-bg); box-shadow: none; padding: 2px 16px; }
    .mac-endpoint-card[open] { padding-bottom: 16px; } .mac-endpoint-summary { display: flex; align-items: center; gap: 14px; padding: 12px 0; min-height: 60px; }
    .endpoint-monogram {
        width: 36px; height: 36px; border-radius: var(--field-radius); display: grid; place-items: center;
        font-weight: 600; font-size: var(--text-panel); background: var(--row-selected); color: var(--content); flex: none;
    }
    .endpoint-summary-copy { display: grid; gap: 2px; min-width: 0; flex: 1; } .endpoint-summary-copy strong { font-size: .9375rem; } .endpoint-summary-copy small { font-size: .75rem; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    @media (max-width: 760px) {
        .endpoint-card[open] .endpoint-summary-copy small {
            white-space: normal; overflow-wrap: anywhere; text-overflow: clip;
            line-height: 1.45; font-size: var(--text-panel); color: var(--content);
        }
    }
    .endpoint-summary-meta { display: inline-flex; align-items: center; gap: 6px; flex: none; }
    .endpoint-pill { padding: 2px 9px; border-radius: 999px; border: 1px solid var(--glass-rim); background: var(--canvas); color: var(--muted); font-size: 11.5px; font-weight: 500; white-space: nowrap; }
    .endpoint-pill.active { border-color: transparent; background: var(--row-selected); color: var(--content); font-weight: 600; }
    @media (max-width: 760px) { dialog { padding: 20px 16px; } .endpoint-summary { align-items: start; } .mac-endpoint-card { padding-inline: 12px; } .mac-endpoint-summary { gap: 8px; align-items: center; } .endpoint-summary-meta { flex-direction: column; align-items: flex-end; gap: 3px; } .endpoint-pill { padding-inline: 6px; } .endpoint-summary-copy strong { overflow-wrap: anywhere; } }
</style>
