<script lang="ts">
    import PluginOrigin from '../components/PluginOrigin.svelte';
    import { untrack, getContext } from 'svelte';
    import { api as unscopedApi, ApiError, errorMessage } from '../lib/api';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import ActionMenu from '../components/ActionMenu.svelte';
    import { locale, t } from '../lib/i18n';
    import { endpointAddress, endpointLabel, type EndpointDraft } from '../lib/modelEndpoints';
    import { groupedProfiles, type RemoteProfile } from '../lib/modelProfiles';
    import { modelValidationText } from '../lib/modelValidation';
    import { ModelSwitches } from '../lib/modelSwitches.svelte';
    import { catalogDraftValidationError, catalogReplacement, copyRemoteCatalog, primaryChatModelId, stageCatalogDelete, stageCatalogOrder, stageEndpoint, stageModel, type EndpointKey } from '../lib/remoteCatalogDraft';
    import { pushToast } from '../lib/toast';
    import type { ConnectionInventory } from '../lib/modelConnections';
    import { workspacePageApi } from '../lib/workspacePageLocation';
    import ModelSetupLabel from '../components/ModelSetupLabel.svelte';
    import SearchField from '../components/SearchField.svelte';
    import PrototypeIcon from '../components/PrototypeIcon.svelte';
    import ConfirmationDialog from '../components/ConfirmationDialog.svelte';
    import CreateRemoteModel from '../components/CreateRemoteModel.svelte';
    import ModelEndpointEditor from '../components/ModelEndpointEditor.svelte';
    import ModelPreferences from '../components/ModelPreferences.svelte';
    import ModelRow from '../components/ModelRow.svelte';

    type Group = ReturnType<typeof groupedProfiles>[number] & { address: string; label: string; managed: boolean };
    type Saved = { profiles: RemoteProfile[]; credentialCleanupPending?: boolean };
    /** A short list needs no search field of its own. */
    const LONG_LIST = 8, PAGE = 60;

    let { profiles, openProfileId = '', requestedEndpointName = $bindable(''), reload, onSaved }: {
        profiles: RemoteProfile[]; openProfileId?: string; requestedEndpointName?: string;
        reload: () => Promise<void>; onSaved: (profiles: RemoteProfile[]) => void;
    } = $props();
    const api = workspacePageApi(unscopedApi);
    const hostedInToolbar = getContext<boolean>('nola.modelCenterToolbar') === true;
    let confirmation: ConfirmationHandle, endpointEditor: ModelEndpointEditor, preferences: ModelPreferences;
    let creation = $state<CreateRemoteModel>();
    let busy = $state(false), refreshing = $state(''), catalogWidth = $state(0), focused = $state(''), query = $state('');
    /** What went wrong, beside the connection that it belongs to. */
    let problems = $state<Record<string, string>>({});
    let expanded = $state<Record<string, boolean>>({}), filters = $state<Record<string, string>>({}), limits = $state<Record<string, number>>({});

    const split = $derived(catalogWidth >= 800);
    const groups = $derived<Group[]>(groupedProfiles(profiles.filter(model => model.provider === 'openai-compatible')).map(group => ({
        ...group, address: endpointAddress(group.endpoint.baseURL), label: endpointLabel(group.endpoint.name) || endpointAddress(group.endpoint.baseURL),
        managed: group.models.some(model => model.connectionId),
    })));
    const title = (model: RemoteProfile) => model.displayName || model.modelName;
    const switches = new ModelSwitches({ api, locale: () => $locale, saved: rows => onSaved(rows),
        problem: (id, cause) => { if (cause) problems[id] = failure(cause); else delete problems[id]; } });
    const { isOn } = switches, isConnected = (group: Group) => switches.isConnected(group.endpoint);
    const setDefault = (group: Group, model: RemoteProfile) => switches.press(group.endpoint.id, [model], true, model.modelName);
    const hit = (text: string, needle: string) => text.toLowerCase().includes(needle);
    const visibleGroups = $derived.by(() => {
        const needle = query.trim().toLowerCase();
        return !needle ? groups : groups.filter(group => hit(group.label, needle) || hit(group.address, needle) || group.models.some(model => hit(title(model), needle) || hit(model.modelName, needle)));
    });
    const primaryModelId = $derived(primaryChatModelId(profiles));
    const selected = $derived(visibleGroups.find(group => group.endpoint.id === focused)
        ?? visibleGroups.find(group => group.models.some(model => model.id === primaryModelId)) ?? visibleGroups[0]);

    // In a long list the models in use stand first. They keep their place while the switches are
    // pressed, so nothing jumps away under the pointer.
    let leading = $state.raw<Record<string, string[]>>({});
    $effect(() => {
        const open = (split ? [selected] : visibleGroups).filter(group => group && group.models.length > LONG_LIST && !untrack(() => leading)[group.endpoint.id]);
        if (open.length) leading = { ...untrack(() => leading), ...Object.fromEntries(open.map(group => [group.endpoint.id, group.models.filter(model => model.enabled).map(model => model.id)])) };
    });
    function shownModels(group: Group) {
        const needle = (filters[group.endpoint.id] ?? '').trim().toLowerCase(), first = new Set(group.models.length > LONG_LIST ? leading[group.endpoint.id] : []);
        const rows = needle ? group.models.filter(model => hit(title(model), needle) || hit(model.modelName, needle)) : group.models;
        return [...rows.filter(model => first.has(model.id)), ...rows.filter(model => !first.has(model.id))];
    }

    $effect(() => {
        const name = requestedEndpointName, editor = creation;
        if (editor && name) { requestedEndpointName = ''; untrack(() => name === '__new__' ? editor.open() : editor.open(undefined, '', name)); }
    });
    let openedProfileId = '';
    $effect(() => {
        if (!openProfileId || openProfileId === openedProfileId || !preferences) return;
        const model = profiles.find(item => item.id === openProfileId);
        if (model) { focused = model.endpoint.id; openedProfileId = openProfileId; if (!model.connectionId) void preferences.open(model); }
    });

    const failure = (cause: unknown) => cause instanceof ApiError && cause.status === 409 ? t($locale, 'remote.catalog_conflict')
        : cause instanceof ApiError && cause.code === 'invalid_credential_binding' ? t($locale, 'remote.endpoint_key_hint')
        : modelValidationText($locale, errorMessage(cause));
    function publish(next: RemoteProfile[]) {
        onSaved(next);
        window.dispatchEvent(new CustomEvent('nola:models-updated'));
    }

    /** Save one change of the manual connections. After a change elsewhere it is applied to the newer list. */
    async function editCatalog(change: (rows: RemoteProfile[]) => RemoteProfile[] | null, touched = '', key?: EndpointKey): Promise<string | null> {
        busy = true;
        try {
            await switches.settled;
            let current = profiles;
            for (let attempt = 0; ; attempt++) {
                const rows = copyRemoteCatalog(current), next = change(rows);
                if (!next) return t($locale, 'remote.catalog_conflict');
                const invalid = touched && catalogDraftValidationError(next.filter(model => model.endpoint.id === touched));
                if (invalid) return modelValidationText($locale, invalid);
                try {
                    const result = await api<Saved>('/api/model-profiles/catalog/replace', { method: 'POST', body: JSON.stringify(catalogReplacement(rows, next, key)) });
                    publish(result.profiles);
                    if (result.credentialCleanupPending) pushToast(t($locale, 'remote.credential_cleanup_pending'), 'error', 8000);
                    return null;
                } catch (cause) {
                    if (attempt || !(cause instanceof ApiError) || cause.status !== 409) throw cause;
                    current = (await api<Saved>('/api/model-profiles', { cache: 'no-store' })).profiles;
                }
            }
        } catch (cause) { return failure(cause); }
        finally { busy = false; }
    }
    /** A connection with its own record. The native clients send the same commands. */
    async function editConnection(id: string, command: (saved: ConnectionInventory['connections'][number]) => Record<string, unknown>): Promise<string | null> {
        busy = true;
        try {
            await switches.settled;
            const saved = (await api<ConnectionInventory>('/api/model-connections', { cache: 'no-store' })).connections.find(item => item.document.connection.id === id);
            if (!saved) return t($locale, 'remote.catalog_conflict');
            await api('/api/model-connections', { method: 'POST', body: JSON.stringify({ expected_revision: saved.revision, ...command(saved) }) });
            await reload();
            window.dispatchEvent(new CustomEvent('nola:models-updated'));
            return null;
        } catch (cause) { return failure(cause); }
        finally { busy = false; }
    }
    function saveEndpoint(id: string, draft: EndpointDraft, key: Omit<EndpointKey, 'id'>) {
        if (!groups.find(group => group.endpoint.id === id)?.managed) {
            return editCatalog(rows => rows.some(model => model.endpoint.id === id) ? stageEndpoint(rows, id, draft) : null, id, { id, ...key });
        }
        return editConnection(id, saved => ({
            type: 'save_connection', ...(key.apiKey ? { api_key: key.apiKey } : {}), ...(key.clearApiKey ? { clear_api_key: true } : {}),
            connection: { ...saved.document.connection, display_name: draft.name, base_url: draft.baseURL, protocols: [draft.wireProtocol] },
        }));
    }
    function savePreferences(model: RemoteProfile, changes: Partial<RemoteProfile>) {
        return editCatalog(rows => {
            const fresh = rows.find(row => row.id === model.id);
            return fresh ? stageModel(rows, model.id, { ...changes, parameters: { ...fresh.parameters, ...changes.parameters } }) : null;
        }, model.endpoint.id);
    }
    async function createModel(profile: RemoteProfile, apiKey?: string, searched = false): Promise<string | null> {
        const id = profile.endpoint.id, known = groups.find(group => group.endpoint.id === id);
        const error = known?.managed
            ? await switches.press(id, [profile], true) ? null : problems[id]
            : await editCatalog(rows => [...rows, profile], id, apiKey ? { id, apiKey } : undefined);
        if (error) return error;
        focused = id; expanded = { ...expanded, [id]: true };
        if (searched) void refresh(id, true);
        return null;
    }
    async function report(id: string, work: Promise<string | null>) {
        delete problems[id];
        const error = await work;
        if (error) problems[id] = error;
    }
    async function remove(group: Group, model?: RemoteProfile) {
        const name = model ? title(model) : group.label, heading = t($locale, model ? 'remote.delete_model' : 'remote.delete_endpoint');
        if (!await confirmation.ask({ title: heading, description: t($locale, model ? 'remote.delete_model_body' : 'remote.delete_endpoint_body', { name }), confirmLabel: heading, destructive: true })) return;
        const id = group.endpoint.id;
        void report(id, group.managed ? editConnection(id, () => ({ type: 'delete_connection', connection_id: id }))
            : editCatalog(rows => model ? stageCatalogDelete(rows, 'model', model.id) : stageCatalogDelete(rows, 'endpoint', id)));
    }
    function move(kind: 'endpoint' | 'model', id: string, shown: string[], item: string, step: -1 | 1) {
        const at = shown.indexOf(item), order = [...shown];
        [order[at], order[at + step]] = [order[at + step], order[at]];
        if (kind === 'model' && leading[id]) leading = { ...leading, [id]: order.filter(row => leading[id].includes(row)) };
        void report(id, editCatalog(rows => stageCatalogOrder(rows, kind, order)));
    }
    /** Ask the provider for its models. New ones join the list and stay off until they are wanted. */
    async function refresh(id: string, quiet = false) {
        if (refreshing) return;
        refreshing = id; delete problems[id];
        try {
            const { added = 0 } = await api<{ added?: number }>(`/api/model-endpoints/${encodeURIComponent(id)}/discover`, { method: 'POST', body: '{}' });
            await reload();
            const { [id]: _, ...rest } = leading; leading = rest;
            if (added || !quiet) pushToast(added ? t($locale, 'modelChoice.foundModels', { count: added }) : t($locale, 'modelChoice.noNewModels'), 'success', 4000, 'models');
        } catch { if (!quiet) problems[id] = t($locale, 'remote.refresh_failed'); }
        finally { refreshing = ''; }
    }
</script>

<ConfirmationDialog bind:this={confirmation} />
<ModelEndpointEditor bind:this={endpointEditor} onSave={saveEndpoint} />
<ModelPreferences bind:this={preferences} onSave={savePreferences} />
<CreateRemoteModel bind:this={creation} {profiles} onCreate={createModel} />
{#if !hostedInToolbar && groups.length}<div class="catalog-actions"><button type="button" class="primary" disabled={busy} onclick={() => creation?.open()}>{t($locale, 'remote.add_endpoint_model')}</button></div>{/if}
{#if !groups.length}
    <button type="button" class="provider-row" data-testid="model-new-endpoint" disabled={busy} onclick={() => creation?.open()}>
        <ModelSetupLabel icon="models" title={t($locale, 'remote.empty_catalog_title')} detail={t($locale, 'remote.empty_catalog')} />
        <PrototypeIcon name="chevron" size={16} />
    </button>
{/if}

{#snippet monogram(group: Group)}<span class="endpoint-monogram" aria-hidden="true">{(group.label || 'A').slice(0, 1).toUpperCase()}</span>{/snippet}
{#snippet count(group: Group)}{isConnected(group) ? t($locale, 'modelChoice.enabledCount', { enabled: group.models.filter(isOn).length, total: group.models.length }) : t($locale, 'remote.disabled')}{/snippet}

<div class="catalog-layout" class:split={split && groups.length > 0} bind:clientWidth={catalogWidth}>
    {#if split ? groups.length > 1 : groups.length > 4}
        <div class="endpoint-rail">
            {#if groups.length > 4 || query}<SearchField bind:value={query} label={t($locale, 'connections.search')} />{/if}
            {#if split}
                {#each visibleGroups as group (group.endpoint.id)}
                    <button type="button" class="endpoint-choice" class:off={!isConnected(group)} aria-pressed={selected === group} onclick={() => (focused = group.endpoint.id)}>
                        {@render monogram(group)}
                        <span class="endpoint-summary-copy"><strong>{group.label}</strong><small>{@render count(group)}</small></span>
                    </button>
                {/each}
            {/if}
        </div>
    {/if}
    <div class="groups">
    {#if groups.length && !visibleGroups.length}<p role="status" class="muted">{t($locale, 'connections.noMatches')}</p>{/if}
    {#each split && selected ? [selected] : visibleGroups as group (group.endpoint.id)}
        {@const id = group.endpoint.id}
        {@const on = isConnected(group)}
        {@const shown = shownModels(group)}
        {@const limit = limits[id] ?? PAGE}
        {@const manual = groups.filter(item => !item.managed).map(item => item.endpoint.id)}
        <svelte:element this={split ? 'section' : 'details'} class="endpoint-card" aria-label={split ? group.label : undefined}
            {...split ? {} : { open: expanded[id] ?? visibleGroups.length === 1, ontoggle: (event: Event & { currentTarget: HTMLDetailsElement }) => { expanded = { ...expanded, [id]: event.currentTarget.open }; } }}>
            <svelte:element this={split ? 'header' : 'summary'} class="endpoint-summary" class:off={!on}>
                {@render monogram(group)}
                <span class="endpoint-summary-copy"><strong>{group.label || t($locale, 'credential.endpoint')}</strong>{#if group.address}<small dir="ltr" class="muted">{group.address}</small>{/if}</span>
                {#if !split}<span class="endpoint-count muted">{@render count(group)}</span>{/if}
            </svelte:element>
            <div class="endpoint-head">
                <PluginOrigin {id}/>
                <label class="connection-switch"><span>{t($locale, 'modelChoice.useConnection')}</span><input type="checkbox" role="switch" checked={on} aria-label={`${t($locale, 'modelChoice.useConnection')}: ${group.label}`} onchange={event => switches.press(id, null, event.currentTarget.checked)} /></label>
                <button type="button" class="endpoint-edit" data-testid="model-edit-address" aria-label={`${t($locale, 'remote.edit_endpoint')}: ${group.label}`} disabled={busy} onclick={() => endpointEditor.open(profiles, id)}>{t($locale, 'remote.edit_short')}</button>
                <ActionMenu label={`${t($locale, 'remote.more_actions')}: ${group.label}`}>
                    {#if group.models.length > 1}
                        <button type="button" disabled={!on || group.models.every(isOn)} onclick={() => switches.press(id, group.models.filter(model => !isOn(model)), true)}>{t($locale, 'modelChoice.enableAll')}</button>
                        <button type="button" disabled={!on || !group.models.some(isOn)} onclick={() => switches.press(id, group.models.filter(isOn), false)}>{t($locale, 'modelChoice.disableAll')}</button>
                    {/if}
                    {#if !group.managed && manual.length > 1}
                        <button type="button" disabled={busy || manual[0] === id} onclick={() => move('endpoint', id, manual, id, -1)}>{t($locale, 'remote.move_up')}</button>
                        <button type="button" disabled={busy || manual.at(-1) === id} onclick={() => move('endpoint', id, manual, id, 1)}>{t($locale, 'remote.move_down')}</button>
                    {/if}
                    <button type="button" class="danger" disabled={busy} onclick={() => remove(group)}>{t($locale, 'remote.delete_endpoint')}</button>
                </ActionMenu>
            </div>
            {#if problems[id]}<p class="notice error" role="alert">{problems[id]}</p>{/if}
            {#if !on}<p class="connection-note" role="status">{t($locale, 'modelChoice.connectionOff')}</p>{/if}
            <div class="model-toolbar">
                <h3>{t($locale, 'remote.models')} {#if split}<small class="muted">{@render count(group)}</small>{/if}</h3>
                {#if group.models.length > LONG_LIST}<div class="model-filter"><SearchField bind:value={() => filters[id] ?? '', text => { filters[id] = text; }} label={t($locale, 'remote.find_model')} /></div>{/if}
                <div class="actions">
                    <button type="button" disabled={busy || !!refreshing || !on} onclick={() => refresh(id)}>{t($locale, refreshing === id ? 'remote.discovering' : 'remote.refresh_models')}</button>
                    <button type="button" aria-label={t($locale, 'remote.add_model')} disabled={busy} onclick={() => creation?.open(group.endpoint)}>{t($locale, 'remote.add_model')}</button>
                </div>
            </div>
            <div class="models" class:off={!on}>
            {#each shown.slice(0, limit) as model (model.id)}
                {@const order = shown.map(row => row.id)}
                {@const at = order.indexOf(model.id)}
                <ModelRow {model} {busy} on={isOn(model)} connected={on} isDefault={primaryModelId === model.id}
                    onToggle={value => switches.press(id, [model], value)} onDefault={() => setDefault(group, model)} onOpen={model.connectionId ? undefined : () => preferences.open(model)}>
                    {#if !model.connectionId}
                        <button type="button" disabled={busy} onclick={() => preferences.open(model)}>{t($locale, 'models.configure')}…</button>
                        {#if !filters[id] && order.length > 1}
                            <button type="button" disabled={busy || at <= 0} onclick={() => move('model', id, order, model.id, -1)}>{t($locale, 'remote.move_up')}</button>
                            <button type="button" disabled={busy || at >= order.length - 1} onclick={() => move('model', id, order, model.id, 1)}>{t($locale, 'remote.move_down')}</button>
                        {/if}
                        {#if group.models.length > 1}<button type="button" class="danger" disabled={busy} onclick={() => remove(group, model)}>{t($locale, 'remote.delete_model')}</button>{/if}
                    {/if}
                </ModelRow>
            {:else}<p class="muted" role="status">{t($locale, 'remote.no_matches')}</p>{/each}
            {#if shown.length > limit}<button type="button" class="show-more" onclick={() => (limits[id] = limit + PAGE * 4)}>{t($locale, 'remote.show_more', { count: shown.length - limit })}</button>{/if}
            </div>
        </svelte:element>
    {/each}
    </div>
</div>

<style>
    .catalog-actions { display: flex; justify-content: flex-end; margin: 16px 0; }
    .catalog-layout { display: grid; grid-template-columns: minmax(0, 1fr); align-items: start; gap: 12px; }
    .catalog-layout.split:has(> .endpoint-rail) { grid-template-columns: clamp(196px, 22%, 248px) minmax(0, 1fr); gap: 20px; }
    .endpoint-rail { display: grid; grid-template-columns: minmax(0, 1fr); gap: 4px; min-width: 0; }
    .split > .endpoint-rail { position: sticky; top: 12px; } .endpoint-rail > :global(.search-field) { margin-bottom: 6px; }
    .endpoint-choice {
        display: flex; gap: 10px; align-items: center; text-align: start; padding: 9px 10px; min-height: 52px;
        background: transparent; box-shadow: none; border: 0; border-radius: var(--field-radius);
    }
    .endpoint-choice:not([aria-pressed=true]):hover { background: var(--row-hover); }
    .endpoint-choice[aria-pressed=true] { background: var(--row-selected); color: var(--content); }
    .endpoint-choice .endpoint-monogram { width: 30px; height: 30px; border-radius: 50%; }
    .endpoint-choice:is([aria-pressed=true], :hover) .endpoint-monogram { background: var(--group-bg); }
    .endpoint-monogram {
        width: 36px; height: 36px; border-radius: var(--field-radius); display: grid; place-items: center; flex: none;
        font-weight: 600; font-size: var(--text-panel); background: var(--row-selected); color: var(--content);
    }
    .off > .endpoint-monogram { opacity: .5; }
    .endpoint-summary-copy { display: grid; gap: 1px; min-width: 0; flex: 1; }
    .endpoint-summary-copy strong { overflow-wrap: anywhere; font-size: .9375rem; } .endpoint-choice strong { font-size: var(--text-detail); }
    .endpoint-summary-copy small { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: .75rem; color: var(--muted); font-weight: 400; }

    .groups { display: grid; grid-template-columns: minmax(0, 1fr); gap: 12px; min-width: 0; }
    .endpoint-card { container-type: inline-size; min-width: 0; padding: 4px 16px; border-radius: var(--panel-radius); background: var(--group-bg); }
    .endpoint-card:is(section, [open]) { padding-bottom: 8px; }
    .endpoint-summary { display: flex; align-items: center; gap: 12px; min-height: 60px; padding: 10px 0; list-style: none; }
    summary.endpoint-summary { cursor: pointer; } .endpoint-summary::-webkit-details-marker { display: none; }
    summary.endpoint-summary::after {
        content: ''; width: 12px; height: 12px; flex: none; background: currentColor; opacity: .55; transition: transform var(--motion-fast) ease;
        mask: url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24' fill='none' stroke='black' stroke-width='2.2' stroke-linecap='round' stroke-linejoin='round'%3E%3Cpath d='m6 9 6 6 6-6'/%3E%3C/svg%3E") center / contain no-repeat;
    }
    .endpoint-card[open] > .endpoint-summary::after { transform: rotate(180deg); }
    .endpoint-count { flex: none; font-size: var(--text-detail); }
    .endpoint-head { display: flex; align-items: center; gap: 10px; }
    /* On a wide page the name of the connection and its controls are one line. */
    section.endpoint-card { display: grid; grid-template-columns: minmax(0, 1fr) auto; column-gap: 12px; } section.endpoint-card > :global(*) { grid-column: 1 / -1; }
    section.endpoint-card > .endpoint-summary { grid-column: 1; grid-row: 1; } section.endpoint-card > .endpoint-head { grid-column: 2; grid-row: 1; }
    .connection-switch { display: flex; flex-direction: row; align-items: center; gap: 10px; min-height: var(--control-hit-size); padding: 0; font-size: var(--text-detail); }
    .connection-switch input { width: auto; margin: 0; }
    section .connection-switch { order: 1; } section .endpoint-head > :global(.action-menu) { order: 2; } section .connection-switch > span { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
    details .endpoint-head { padding-bottom: 8px; } details .connection-switch { flex: 1; font-size: var(--text-panel); }
    .endpoint-edit, .model-toolbar .actions button { min-height: max(30px, var(--control-hit-size)); padding: 3px 12px; border-radius: var(--button-radius); font-size: var(--text-button); }
    .connection-note { margin: 0 0 10px; padding: 10px 12px; border-radius: var(--field-radius); background: var(--row-selected); color: var(--content); font-size: var(--text-detail); line-height: 1.5; }
    .endpoint-card > .notice { margin: 0 0 10px; }

    .model-toolbar { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 12px; padding-block: 10px; border-top: 1px solid var(--hairline); }
    .model-toolbar h3 { flex: 1 1 auto; margin: 0; font-size: var(--text-panel); font-weight: 600; white-space: nowrap; } .model-toolbar h3 small { margin-inline-start: 6px; font-size: var(--text-detail); font-weight: 400; }
    .model-toolbar .actions { display: flex; flex-wrap: wrap; gap: 8px; } .model-filter { flex: 0 1 220px; min-width: 150px; --search-height: 32px; }
    .models.off { opacity: .5; }
    .show-more { width: 100%; margin-top: 4px; border-color: transparent; background: transparent; box-shadow: none; color: var(--muted); }
    @media (hover: hover) { .show-more:hover { background: var(--row-hover); } }
    @container (max-width: 650px) { .model-filter { order: 1; flex: 1 1 100%; } .model-toolbar { padding-block: 8px; } }
    @media (max-width: 760px) {
        .endpoint-card[open] .endpoint-summary-copy small { white-space: normal; overflow-wrap: anywhere; line-height: 1.45; font-size: var(--text-panel); color: var(--content); }
    }
</style>
