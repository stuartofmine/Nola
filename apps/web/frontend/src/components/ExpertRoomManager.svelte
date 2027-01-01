<script module lang="ts">
    import type { V2ExecutionBackendOption, V2Expert, V2ModelChoice, V2RoleTemplate } from '../lib/v2Chat';
    type ToolsetOption = { id: string; name: string; enabled: boolean; builtin_preset: boolean; read_only_only: boolean };
</script>

<script lang="ts">
    import { onCoreChange } from '../lib/changes';
    import { onDestroy, onMount, type Snippet } from 'svelte';
    import { api, ApiError, errorMessage } from '../lib/api';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    import { locale, localizedReasoningEffort, localizedToolName, t } from '../lib/i18n';
    import { identityAccent } from '../lib/identityColors';
    import IdentityColorPicker from './IdentityColorPicker.svelte';
    import { randomId } from '../lib/randomId';
    import { deleteV2Expert, expertDisplay, fetchV2AgentRoomsDirectory, listV2ModelChoices, upsertV2Expert, type V2AgentRoom } from '../lib/v2Chat';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    import SearchField from './SearchField.svelte';
    import PrototypeIcon from './PrototypeIcon.svelte';
    import PageAction from './PageAction.svelte';

    let { open = false, standalone = false, conversationId: _conversationId = null, attachedRoomId: _attachedRoomId = null, onclose, onupdated, onattachRoom: _onattachRoom, place }: {
        /** The page draws the action beside its title or tabs instead. */
        place?: (actions: Snippet) => void;
        open?: boolean; standalone?: boolean; conversationId?: string | null; attachedRoomId?: string | null; onclose?: () => void; onupdated?: (experts: V2Expert[], rooms: V2AgentRoom[]) => void; onattachRoom?: (room: V2AgentRoom | null) => void;
    } = $props();

    const STANDARD_TOOL_SUITE = ['web_search', 'web_fetch', 'read_file', 'edit_file', 'write_file', 'grep', 'codebase_search', 'git', 'bash', 'memory_search', 'skill_load'];
    type ExpertForm = { effort: string; setIds: string[]; name: string; color: string; role: string; description: string; model: string; executionBackend: string; workspaceMode: '' | 'inherit' | 'worktree'; verifyCmd: string; prompt: string; tools: string[]; subagentCallable: boolean };
    const defaultForm = (): ExpertForm => ({ effort: '', setIds: [], name: '', color: 'blue', role: 'specialist', description: '', model: '', executionBackend: '', workspaceMode: '', verifyCmd: '', prompt: '', tools: [], subagentCallable: true });

    let dialog = $state<HTMLDialogElement>(), confirmation = $state<ConfirmationHandle>();
    let experts = $state<V2Expert[]>([]);
    let roleTemplates = $state<V2RoleTemplate[]>([]);
    let executionBackends = $state<V2ExecutionBackendOption[]>([]);
    let models = $state<V2ModelChoice[]>([]);
    let setOptions = $state<ToolsetOption[]>([]);
    let directoryRequest: AbortController | undefined;
    let filterInput = $state<HTMLInputElement>();
    let loaded = $state(false), loading = $state(false), saving = $state(false), expertSaveError = $state(''), error = $state(''), notice = $state(''), searchQuery = $state('');
    let editingExpertId = $state<string | null>(null), editingExpert = $state<V2Expert>(), editorOpen = $state(false), form = $state<ExpertForm>(defaultForm()), disposed = false;

    const effortOptions = $derived((form.model ? models.find(m => m.id === form.model) : models.find(m => m.selected))?.efforts ?? []);
    const formatExecutionBackend = (backend?: string) => !backend ? '' : (executionBackends.find(b => b.id === backend)?.displayName ?? backend);
    const expertAdvancedSummary = $derived.by(() => {
        const parts: string[] = [];
        if (form.executionBackend && form.executionBackend !== 'nola') parts.push(formatExecutionBackend(form.executionBackend));
        else if (form.model) parts.push(models.find(m => m.id === form.model)?.displayName ?? form.model);
        if (form.effort) parts.push(localizedReasoningEffort($locale, form.effort));
        if (form.workspaceMode === 'worktree') parts.push(t($locale, 'rooms.workspaceModeWorktree'));
        if (form.setIds.length) parts.push(t($locale, 'customTools.sets') + ' × ' + form.setIds.length);
        if (form.tools.length) parts.push(t($locale, 'rooms.toolSuiteCount', { count: form.tools.length }));
        return parts.join(' · ');
    });
    const expertFormSnapshot = () => JSON.stringify([editingExpertId, form]);
    let formBaseline = $state(expertFormSnapshot());
    const formDirty = $derived(expertFormSnapshot() !== formBaseline);
    const toggleListItem = (list: string[], id: string) => list.includes(id) ? list.filter(x => x !== id) : [...list, id];
    const availableToolOptions = $derived.by(() => {
        const set = new Set<string>(STANDARD_TOOL_SUITE);
        for (const tId of form.tools) if (tId) set.add(tId);
        for (const tpl of roleTemplates) for (const tId of tpl.suggestedTools ?? []) if (tId) set.add(tId);
        return Array.from(set);
    });
    const filteredExperts = $derived.by(() => {
        const q = searchQuery.trim().toLowerCase();
        return !q ? experts : experts.filter(exp => {
            const display = expertDisplay(exp, $locale);
            return [exp.name, exp.description, exp.role, display.name, display.description].some(v => v?.toLowerCase().includes(q));
        });
    });

    async function confirmDiscardForm(): Promise<boolean> {
        return !formDirty || !confirmation || confirmation.ask({ title: t($locale, 'rooms.discardFormTitle'), description: t($locale, 'rooms.discardFormBody'), confirmLabel: t($locale, 'rooms.discardFormConfirm'), destructive: true });
    }
    async function requestClose() { if (!saving && await confirmDiscardForm()) { resetExpertForm(); onclose?.(); } }
    function cancelDirectoryRead() {
        directoryRequest?.abort();
        directoryRequest = undefined;
        loading = false;
    }
    // A refresh nobody asked for keeps the message about the user's last action.
    let readFailed = false;
    async function loadDirectory(quiet = false) {
        cancelDirectoryRead();
        directoryRequest = new AbortController();
        const { signal } = directoryRequest;
        loading = true;
        if (!quiet || readFailed) error = '';
        readFailed = false;
        try {
            const [directory, modelList, catalog] = await Promise.allSettled([
                fetchV2AgentRoomsDirectory(signal).then(dir => {
                    if (signal.aborted) return;
                    experts = dir.experts;
                    roleTemplates = dir.roleTemplates;
                    executionBackends = dir.executionBackends ?? [];
                    loaded = true;
                    onupdated?.(dir.experts, dir.rooms);
                }),
                listV2ModelChoices(signal),
                api<{ toolsets: ToolsetOption[] }>('/api/toolsets', { signal }),
            ]);
            if (signal.aborted) return;
            const failed = [directory, modelList, catalog].find(r => r.status === 'rejected');
            if (failed?.status === 'rejected') { readFailed = true; error = errorMessage(failed.reason); }
            if (catalog.status === 'fulfilled') setOptions = catalog.value.toolsets.filter(s => s.enabled);
            if (modelList.status === 'fulfilled') models = modelList.value;
        } finally {
            if (!signal.aborted) {
                loading = false;
                directoryRequest = undefined;
            }
        }
    }
    onCoreChange(['agents', 'models', 'capabilities'], () => loadDirectory(true), () => loading || saving || editorOpen);
    async function cancelEdit() { if (await confirmDiscardForm()) resetExpertForm(); }
    function resetExpertForm() { editorOpen = false; expertSaveError = ''; editingExpertId = null; editingExpert = undefined; form = defaultForm(); formBaseline = expertFormSnapshot(); }
    async function editExpert(exp: V2Expert) {
        if (editingExpertId !== exp.id && !(await confirmDiscardForm())) return;
        expertSaveError = ''; editorOpen = true; editingExpertId = exp.id; editingExpert = exp;
        form = {
            setIds: Array.isArray(exp.defaults?.toolsetIds) ? exp.defaults.toolsetIds.map(String) : [],
            effort: typeof exp.defaults?.expertReasoningEffort === 'string' ? exp.defaults.expertReasoningEffort : '',
            name: exp.name, color: exp.color ?? 'blue', role: exp.role || 'specialist', description: exp.description || '', model: exp.modelOverride || '',
            executionBackend: exp.executionBackend || '', workspaceMode: exp.defaultWorkspaceMode || '', verifyCmd: exp.defaultVerifyCmd || '',
            prompt: exp.systemPrompt || '', tools: [...(exp.allowedTools ?? [])], subagentCallable: exp.subagentCallable !== false,
        };
        formBaseline = expertFormSnapshot();
    }
    function roleText(tpl: V2RoleTemplate, field: 'name' | 'desc') {
        const key = 'customTools.role_' + tpl.id + '_' + field, translated = t($locale, key);
        return translated && translated !== key ? translated : (field === 'name' ? tpl.name : tpl.description ?? '');
    }
    async function applyStarterTemplate(templateId: string) {
        if (!(await confirmDiscardForm())) return;
        resetExpertForm(); editorOpen = true;
        const tpl = roleTemplates.find(i => i.id === templateId);
        if (!tpl) return;
        form.name = roleText(tpl, 'name');
        if (tpl.color) form.color = tpl.color;
        if (tpl.role) form.role = tpl.role;
        if (tpl.description) form.description = roleText(tpl, 'desc');
        if (tpl.systemPrompt) form.prompt = tpl.systemPrompt;
        if (tpl.suggestedTools?.length) form.tools = [...tpl.suggestedTools];
    }
    async function saveExpert() {
        if (!form.name.trim() || saving || !formDirty) return;
        cancelDirectoryRead();
        saving = true; expertSaveError = error = notice = '';
        try {
            const defaults = { ...editingExpert?.defaults };
            if (form.effort) defaults.expertReasoningEffort = form.effort; else delete defaults.expertReasoningEffort;
            defaults.toolsetIds = form.setIds;
            const cleanBackend = form.executionBackend.trim();
            if (cleanBackend && cleanBackend !== 'nola') {
                defaults.expertExecutor = { ...(typeof defaults.expertExecutor === 'object' && defaults.expertExecutor ? defaults.expertExecutor : {}), backend: cleanBackend };
            } else {
                delete defaults.expertExecutor;
            }
            if (form.prompt !== (editingExpert?.systemPrompt || '')) delete defaults.selectedPromptTemplateID;
            const dir = await upsertV2Expert({
                id: editingExpertId ?? randomId(), defaults, expectedRevision: editingExpert ? editingExpert.revision ?? 1 : 0,
                name: form.name, role: form.role, description: form.description, systemPrompt: form.prompt,
                modelOverride: cleanBackend && cleanBackend !== 'nola' ? null : (form.model.trim() || null),
                executionBackend: cleanBackend || null,
                defaultWorkspaceMode: form.workspaceMode || null, defaultVerifyCmd: form.verifyCmd.trim() || null,
                allowedTools: form.tools, subagentCallable: form.subagentCallable, color: form.color,
            });
            if (disposed) return;
            experts = dir.experts; onupdated?.(dir.experts, dir.rooms);
            searchQuery = '';
            notice = t($locale, 'chatKnowledge.saved'); resetExpertForm();
        } catch (cause) {
            if (!disposed && cause instanceof ApiError && cause.code === 'revision_conflict') { await loadDirectory(); expertSaveError = t($locale, 'rooms.editConflict'); }
            else if (!disposed) expertSaveError = errorMessage(cause);
        } finally { if (!disposed) saving = false; }
    }
    async function removeExpert(exp: V2Expert) {
        if (saving || !confirmation) return;
        if (!await confirmation.ask({ title: t($locale, 'chatInspector.deleteExpert'), description: t($locale, 'chatInspector.deleteExpertConfirm', { name: exp.name }), confirmLabel: t($locale, 'chatInspector.deleteExpert'), destructive: true }) || disposed || saving) return;
        cancelDirectoryRead();
        saving = true; error = notice = '';
        try {
            const dir = await deleteV2Expert(exp.id);
            if (disposed) return;
            experts = dir.experts;
            if (editingExpertId === exp.id) resetExpertForm();
            onupdated?.(dir.experts, dir.rooms);
        } catch (cause) { if (!disposed) error = errorMessage(cause); }
        finally { if (!disposed) saving = false; }
    }
    $effect(() => { if (!standalone) { if (open && dialog && !dialog.open) { dialog.showModal(); void loadDirectory(); } else if (!open && dialog?.open) { cancelDirectoryRead(); dialog.close(); } } });
    onMount(() => { place?.(createAction); if (standalone) void loadDirectory(); });
    onDestroy(() => { disposed = true; cancelDirectoryRead(); if (dialog?.open) dialog.close(); });
</script>

{#snippet createAction()}
    {#if !editorOpen}<PageAction primary label={t($locale, 'customTools.newExpert')} onclick={() => { resetExpertForm(); editorOpen = true; }} />{/if}
{/snippet}
{#snippet managerContent()}
    {#if standalone && editorOpen}<button type="button" class="mobile-back mgr-back" disabled={saving} onclick={cancelEdit}><PrototypeIcon name="back" size={18} />{t($locale, 'rooms.experts')}</button>{/if}
    <header class="mgr-header">
        <div class="mgr-title-group">
            <div>
                <!-- The tab already names the list. A dialog and the editor need their own title. -->
                <div class="mgr-title-line" class:sr-only={standalone && !editorOpen}>
                    <h2>{t($locale, !editorOpen ? 'rooms.manageExperts' : editingExpertId ? 'customTools.edit' : 'customTools.newExpert')}</h2>
                </div>
                {#if !editorOpen}
                    <p class="mgr-subtitle">
                        {t($locale, 'rooms.expertIntro')}
                    </p>
                {/if}
            </div>
        </div>
        <div class="mgr-header-actions">
            {#if !place}{@render createAction()}{/if}
            {#if !standalone && onclose}<button type="button" class="icon-close-btn" aria-label={t($locale, 'rooms.close')} onclick={() => void requestClose()}><PrototypeIcon name="close" size={16} /></button>{/if}
        </div>
    </header>
    {#if notice}<p class="mgr-notice" role="status">{notice}</p>{/if}
    {#if error}
        <div class="mgr-error" role="alert"><p>{error}</p>
            {#if !editorOpen}<button type="button" class="compact-btn" onclick={() => void loadDirectory()} disabled={loading || saving}>{t($locale, 'rooms.refresh')}</button>{/if}
        </div>
    {/if}
    <div class="mgr-grid" class:editing={editorOpen}>
        {#if !editorOpen}
        <section class="mgr-list-col" aria-busy={loading}>
            {#if roleTemplates.length}
                <details class="expert-templates" open={experts.length === 0}>
                    <summary>
                        <span>{t($locale, 'customTools.templates')}</span>
                        <span class="mgr-count-badge">{roleTemplates.length}</span>
                        <span class="expand-icon" aria-hidden="true"><PrototypeIcon name="chevron" size={16} /></span>
                    </summary>
                    <div class="starter-rail" aria-label={t($locale, 'rooms.experts')}>
                        {#each roleTemplates as tpl (tpl.id)}
                            <button type="button" class="starter-card" style:--expert-accent={identityAccent(tpl.color)} onclick={() => void applyStarterTemplate(tpl.id)}>
                                <span class="starter-avatar tinted" aria-hidden="true">{roleText(tpl, 'name').slice(0, 1).toUpperCase()}</span>
                                <span class="starter-copy">
                                    <strong>{roleText(tpl, 'name')}</strong>
                                    {#if tpl.description}<small>{roleText(tpl, 'desc')}</small>{/if}
                                </span>
                            </button>
                        {/each}
                    </div>
                </details>
            {/if}
            {#if loaded && experts.length > 0}
                <div class="section-head-row">
                    <h3 class="section-label">{t($locale, 'customTools.mine')} <span class="mgr-count-badge">{filteredExperts.length}</span></h3>
                    <div class="mgr-search-box"><SearchField class="mgr-search" label={t($locale, 'rooms.searchPlaceholder')} bind:input={filterInput} bind:value={searchQuery} /></div>
                </div>
            {/if}
            {#if !loaded}
                {#if loading}<p class="mgr-muted" role="status">{t($locale, 'rooms.loading')}</p>{/if}
            {:else if experts.length === 0}
                <p class="mgr-muted">{t($locale, 'rooms.noExperts')}</p>
            {:else if !filteredExperts.length}
                <div class="mgr-empty-card">
                    <p role="status">{t($locale, 'capability.noMatches')}</p>
                    <button type="button" class="compact-btn" onclick={() => { searchQuery = ''; filterInput?.focus(); }}>
                        {t($locale, 'data_sources.hub.clear_search')}
                    </button>
                </div>
            {:else}
                <ul class="entity-list">
                    {#each filteredExperts as exp (exp.id)}
                        {@const display = expertDisplay(exp, $locale)}
                        {@const secondary = display.name !== exp.name ? '@' + exp.name : exp.role === 'specialist' ? '' : exp.role}
                        {@const modelName = models.find(m => m.id === exp.modelOverride)?.displayName ?? exp.modelOverride}
                        {@const metadata = [secondary, modelName].filter(Boolean)}
                        <li class="entity-card" class:selected={editingExpertId === exp.id} style:--expert-accent={identityAccent(exp.color)}>
                            <div class="entity-head">
                                <span class="starter-avatar tinted lg" aria-hidden="true">{(Array.from(display.name.trim())[0] || 'E').toUpperCase()}</span>
                                <div class="entity-copy">
                                    <strong>{display.name === exp.name ? '@' + exp.name : display.name}</strong>
                                    {#if metadata.length}<small class="mgr-muted">{metadata.join(' · ')}</small>{/if}
                                </div>
                            </div>
                            {#if exp.modelMissing}<p class="model-missing" role="status">{t($locale, 'botEditor.modelUnavailable')}</p>{/if}
                            {#if display.description}<p class="entity-desc">{display.description}</p>{/if}
                            <div class="member-chips">
                                {#if exp.enabled === false}<span class="member-chip">{t($locale, 'rooms.inactive')}</span>{:else if exp.subagentCallable !== false}<span class="attached-pill">{t($locale, 'rooms.subagentBadge')}</span>{/if}
                                {#if exp.executionBackend && exp.executionBackend !== 'nola'}<span class="attached-pill">{formatExecutionBackend(exp.executionBackend)}</span>{/if}
                                {#if exp.defaultWorkspaceMode === 'worktree'}<span class="member-chip">{t($locale, 'rooms.workspaceModeWorktree')}</span>{/if}
                                {#if exp.allowedTools?.length}
                                    <span class="member-chip" title={exp.allowedTools.map(id => localizedToolName($locale, id)).join(' · ')}>
                                        {t($locale, 'rooms.toolsIncluded', { count: exp.allowedTools.length })}
                                    </span>
                                {/if}
                            </div>
                            <div class="entity-actions">
                                {#if exp.enabled !== false && standalone}
                                    <PageAction icon="chat" href={`/chat?expert=${encodeURIComponent(exp.id)}`} label={t($locale, 'botEditor.startChat')} />
                                {/if}
                                <PageAction icon="edit" label={t($locale, 'chatInspector.edit')} onclick={() => void editExpert(exp)} />
                            </div>
                        </li>
                    {/each}
                </ul>
            {/if}
        </section>
        {:else}
        <form class="mgr-form-col" style:--expert-accent={identityAccent(form.color)} onsubmit={e => { e.preventDefault(); void saveExpert(); }}>
            <div class="form-preview-banner">
                <span class="starter-avatar tinted lg" aria-hidden="true">{(form.name.trim() || 'E').slice(0, 1).toUpperCase()}</span>
                <div class="form-preview-copy">
                    <div class="form-preview-title">
                        <strong>@{form.name.trim() || t($locale, editingExpertId ? 'customTools.edit' : 'customTools.newExpert')}</strong>
                        {#if form.executionBackend && form.executionBackend !== 'nola'}
                            <span class="attached-pill">{formatExecutionBackend(form.executionBackend)}</span>
                        {/if}
                    </div>
                    <small class="mgr-muted">{form.description.trim() || t($locale, 'customTools.responsibility')}</small>
                </div>
                <IdentityColorPicker bind:value={form.color} disabled={saving} />
            </div>
            <label class="field"><span>{t($locale, 'customTools.name')}</span><input type="text" bind:value={form.name} required maxlength="80" disabled={saving} /></label>
            <label class="field"><span>{t($locale, 'customTools.responsibility')}</span><input type="text" bind:value={form.description} maxlength="240" disabled={saving} /></label>
            <label class="field"><span>{t($locale, 'rooms.rolePrompt')}</span><textarea rows="5" bind:value={form.prompt} disabled={saving}></textarea></label>
            <details class="advanced">
                <summary class="disclosure-toggle">
                    <span>{t($locale, 'customTools.advanced')}</span>
                    {#if expertAdvancedSummary}<small class="advanced-meta">{expertAdvancedSummary}</small>{/if}
                </summary>
                <div class="advanced-body">
                    <label class="field"><span>{t($locale, 'rooms.expertRoleKey')}</span><input type="text" bind:value={form.role} maxlength="64" placeholder="specialist" disabled={saving} /></label>
                    <label class="field"><span>{t($locale, 'rooms.executionBackend')}</span><select bind:value={form.executionBackend} disabled={saving}><option value="">{t($locale, 'rooms.executionBackendNola')}</option>{#each executionBackends.filter(b => b.id !== 'nola') as backend (backend.id)}<option value={backend.id}>{backend.displayName}</option>{/each}</select></label>
                    {#if !form.executionBackend || form.executionBackend === 'nola'}
                        <label class="field"><span>{t($locale, 'rooms.model')}</span><select bind:value={form.model} disabled={saving} onchange={() => (form.effort = '')}>{#if form.model && !models.some(m => m.id === form.model)}<option value={form.model}>{form.model}</option>{/if}<option value="">{t($locale, 'rooms.useConversationModel')}</option>{#each models as m (m.id)}<option value={m.id}>{m.displayName}</option>{/each}</select>{#if editingExpert?.modelMissing && form.model === editingExpert.modelOverride}<small class="model-missing" role="status">{t($locale, 'botEditor.modelUnavailable')}</small>{/if}</label>
                        {#if effortOptions.length || form.effort || editingExpert?.defaults?.expertReasoningEffort}
                            <label class="field"><span>{t($locale, 'chatSession.reasoning')}</span><select bind:value={form.effort} disabled={saving}><option value="">{t($locale, 'chatSession.inherit')}</option>{#each [...new Set([...effortOptions, ...(form.effort ? [form.effort] : [])])] as effort (effort)}<option value={effort}>{localizedReasoningEffort($locale, effort)}</option>{/each}</select></label>
                        {/if}
                    {/if}
                    <label class="field"><span>{t($locale, 'rooms.workspaceMode')}</span><select bind:value={form.workspaceMode} disabled={saving}><option value="">{t($locale, 'rooms.workspaceModeInherit')}</option><option value="worktree">{t($locale, 'rooms.workspaceModeWorktree')}</option></select></label>
                    <label class="field"><span>{t($locale, 'rooms.verifyCmd')}</span><input type="text" bind:value={form.verifyCmd} placeholder={t($locale, 'rooms.verifyCmdPlaceholder')} maxlength="240" disabled={saving} /></label>
                    <div class="field">
                        <span>{t($locale, 'customTools.sets')}</span>
                        <div class="tool-suite-grid">
                            {#each [...new Set([...setOptions.map(s => s.id), ...form.setIds])] as id (id)}
                                {@const option = setOptions.find(s => s.id === id)}
                                <button type="button" class="tool-chip" class:selected={form.setIds.includes(id)} aria-pressed={form.setIds.includes(id)} disabled={saving} onclick={() => (form.setIds = toggleListItem(form.setIds, id))}>
                                    {option ? (option.builtin_preset ? t($locale, 'customTools.' + id + '_name') : option.name) : t($locale, 'customTools.unavailable')}{#if option?.read_only_only}{' · '}{t($locale, 'customTools.readOnly')}{/if}
                                </button>
                            {/each}
                        </div>
                        <small class="mgr-muted">{t($locale, form.setIds.length ? 'customTools.strict' : 'customTools.inherit')}</small>
                    </div>
                    <div class="field">
                        <div class="tool-suite-head"><span>{form.tools.length ? t($locale, 'rooms.toolSuiteCount', { count: form.tools.length }) : t($locale, 'rooms.toolSuiteDefaults')}</span>{#if form.tools.length}<button type="button" class="link-btn" onclick={() => (form.tools = [])} disabled={saving}>{t($locale, 'rooms.resetToAll')}</button>{/if}</div>
                        <div class="tool-suite-grid">
                            {#each availableToolOptions as toolId (toolId)}
                                {@const active = form.tools.includes(toolId)}
                                <button type="button" class="tool-chip" class:selected={active} aria-pressed={active} title={toolId} disabled={saving} onclick={() => (form.tools = toggleListItem(form.tools, toolId))}>
                                    {#if active}<PrototypeIcon name="check" size={12} />{/if}{localizedToolName($locale, toolId)}
                                </button>
                            {/each}
                        </div>
                    </div>
                    <label class="subagent-toggle"><input type="checkbox" role="switch" bind:checked={form.subagentCallable} disabled={saving} /><span>{t($locale, 'rooms.subagentCallable')}</span></label>
                </div>
            </details>
            {#if editingExpert}
                {@const original = editingExpert}
                <button type="button" class="compact-btn danger delete-expert" disabled={saving} onclick={() => void removeExpert(original)}>
                    {t($locale, 'chatInspector.deleteExpert')}
                </button>
            {/if}
            {#if expertSaveError}<p class="mgr-error" role="alert">{expertSaveError}</p>{/if}
            <div class="form-actions">
                {#if formDirty && !saving}
                    <span class="dirty-indicator"><span class="dirty-dot" aria-hidden="true"></span>{t($locale, 'rooms.expertUnsaved')}</span>
                {/if}
                <button type="button" class="compact-btn" onclick={cancelEdit} disabled={saving}>{t($locale, 'shell.cancel')}</button>
                <button type="submit" class="primary compact-btn" disabled={saving || !formDirty || !form.name.trim()}>{saving ? t($locale, 'rooms.saving') : t($locale, 'rooms.saveAgent')}</button>
            </div>
        </form>
        {/if}
    </div>
{/snippet}

<ConfirmationDialog bind:this={confirmation} />
{#if standalone}
    <div class="mgr-standalone" class:showing-detail={editorOpen}>{@render managerContent()}</div>
{:else}
    <dialog bind:this={dialog} use:dialogBackdropDismiss={() => { if (!saving) void requestClose(); }} class="expert-room-dialog" aria-label={t($locale, 'rooms.manageExperts')} oncancel={e => { e.preventDefault(); if (!saving) void requestClose(); }}>{@render managerContent()}</dialog>
{/if}

<style>
    .expert-room-dialog { box-sizing: border-box; width: min(860px, calc(100vw - 32px)); max-height: min(86dvh, 780px); padding: 20px; border: 1px solid var(--glass-rim); border-radius: var(--radius-card); background: var(--dialog-bg, var(--surface)); color: var(--content); box-shadow: var(--dialog-shadow); overflow: hidden; }
    .expert-room-dialog[open] { display: flex; flex-direction: column; gap: 12px; }
    .expert-room-dialog::backdrop { background: var(--dialog-scrim); backdrop-filter: blur(6px); -webkit-backdrop-filter: blur(6px); }
    .mgr-standalone { box-sizing: border-box; width: 100%; min-width: 0; container-type: inline-size; display: flex; flex-direction: column; gap: 14px; }
    .mgr-header { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 10px; padding-bottom: 4px; }
    .mgr-title-group { display: flex; flex-wrap: wrap; align-items: center; gap: 12px; } .mgr-title-line { display: flex; align-items: center; gap: 8px; } .mgr-title-group h2 { margin: 0; font-size: 1rem; }
    .mgr-subtitle { margin: 5px 0 0; font-size: var(--text-panel); color: var(--muted); line-height: 1.55; text-wrap: pretty; }
    .expert-templates { border-radius: var(--panel-radius); background: var(--surface); }
    .expert-templates summary {
        width: 100%; cursor: pointer; display: flex; align-items: center; gap: 8px;
        min-height: var(--control-hit-size); padding: 12px 14px; list-style: none;
        font-size: var(--text-panel); color: var(--content); font-weight: 600;
    }
    .expert-templates summary::-webkit-details-marker { display: none; }
    .expert-templates .expand-icon { display: inline-flex; margin-inline-start: auto; transition: transform var(--motion-fast) ease; }
    .expert-templates[open] .expand-icon { transform: rotate(var(--arrow-open)); }
    .expert-templates .starter-rail { margin-inline: 12px; }
    .section-label { display: flex; align-items: center; gap: 8px; }
    .mgr-empty-card p { margin: 0; font-size: var(--text-panel); }
    .mgr-list-col .entity-desc { font-size: var(--text-panel); color: var(--content); text-wrap: pretty; }
    .mgr-standalone .mgr-title-line.sr-only + .mgr-subtitle { margin-top: 0; }
    .mgr-standalone .mgr-title-group h2 { font-size: var(--text-title); line-height: 1.25; letter-spacing: -0.02em; }
    .mgr-count-badge { padding: 2px 10px; border: 1px solid var(--glass-rim); border-radius: 999px; background: var(--canvas); color: var(--muted); font-size: var(--text-caption); font-weight: 500; font-variant-numeric: tabular-nums; }
    .mgr-header-actions { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; }
    .icon-close-btn { display: grid; place-items: center; width: 34px; height: 34px; padding: 0; border: 1px solid transparent; border-radius: 999px; background: transparent; color: var(--muted); cursor: pointer; }
    .icon-close-btn:hover:not(:disabled) { background: var(--composer-pill-hover-bg); border-color: transparent; color: var(--content); }
    .mgr-grid { display: grid; grid-template-columns: minmax(0, 1fr); gap: 16px; min-height: 0; overflow: auto; }
    .mgr-grid.editing { width: 100%; max-width: 720px; margin-inline: auto; }
    .mgr-standalone .mgr-grid { overflow: visible; }
    .mgr-standalone:has(.editing) > .mgr-header { width: 100%; max-width: 720px; margin-inline: auto; }
    .mgr-standalone .mgr-header-actions:empty { display: none; }
    .mgr-form-col .delete-expert { align-self: flex-start; border-color: transparent; background: transparent; }
    .mgr-form-col .delete-expert:hover { background: var(--danger-bg); }
    .mgr-form-col :is(input, textarea, select, button, summary) { scroll-margin-block-end: calc(5rem + var(--mobile-navigation-clearance, 0px)); }
    .mgr-list-col, .mgr-form-col { display: flex; flex-direction: column; gap: 10px; min-width: 0; }
    .mgr-form-col { gap: 16px; padding: 16px; border-radius: 18px; background: var(--surface); }
    .mgr-form-col .form-actions { justify-content: flex-end; position: sticky; bottom: 0; background: var(--surface); padding-block: 10px; }
    .field { display: flex; flex-direction: column; gap: 6px; font-size: var(--text-panel); } .field span { font-weight: 550; color: var(--content); }
    .field :is(input, select, textarea) { width: 100%; min-width: 0; padding: 8px 12px; border: 1px solid var(--input-border); border-radius: var(--field-radius); background-color: var(--input-bg); color: var(--content); font-size: var(--text-panel); }
    .field select { padding-inline-end: 32px; }
    .entity-list { list-style: none; margin: 0; padding: 0; display: grid; grid-template-columns: repeat(auto-fill, minmax(min(100%, 300px), 1fr)); gap: 12px; }
    .entity-card {
        min-width: 0;
        display: flex;
        flex-direction: column;
        gap: 10px;
        padding: 16px;
        border-radius: var(--panel-radius);
        background: var(--surface);
        overflow-wrap: anywhere;
    }
    .entity-card.selected { box-shadow: inset 0 0 0 1px var(--content); }
    .entity-head { display: flex; align-items: center; gap: 10px; }
    .entity-copy { display: flex; flex-direction: column; gap: 2px; min-width: 0; } .entity-desc, .mgr-muted { margin: 0; font-size: var(--text-detail); color: var(--muted); line-height: 1.55; }
    .entity-actions { margin-top: auto; padding-top: 10px; border-top: 1px solid var(--row-divider); }
    .entity-actions, .form-actions, .tool-suite-grid { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; } .member-chips { display: flex; flex-wrap: wrap; gap: 5px; }
    .section-head-row { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 10px; }
    .mgr-search-box { flex: 1 1 12rem; min-width: 0; max-width: 22rem; }
    .mgr-empty-card { display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 10px; padding: 36px 18px; border-radius: var(--panel-radius); background: var(--surface); text-align: center; }
    .form-preview-banner { display: flex; align-items: center; gap: 12px; padding: 12px 14px; border: 1px solid color-mix(in srgb, var(--expert-accent) 28%, var(--glass-rim)); border-radius: 14px; background: color-mix(in srgb, var(--expert-accent) 7%, var(--canvas)); }
    .mgr-back { display: none; }
    .form-preview-copy { display: flex; flex-direction: column; gap: 2px; min-width: 0; flex: 1; }
    .form-preview-title { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; font-size: var(--text-panel); }
    .dirty-indicator { display: inline-flex; align-items: center; gap: 5px; margin-inline-end: auto; font-size: var(--text-caption); color: var(--muted); }
    .dirty-dot { width: 6px; height: 6px; border-radius: 999px; background: var(--warning); }
    .member-chip, .attached-pill { padding: 2px 8px; border-radius: 999px; font-size: var(--text-micro); font-variant-numeric: tabular-nums; } .member-chip { border: 1px solid var(--chip-accent, var(--border)); }
    .attached-pill { background: var(--accent-subtle); color: var(--content); font-weight: 600; }
    .compact-btn { min-height: 32px; min-width: 0; padding: 4px 12px; font-size: var(--text-button); border-radius: var(--button-radius); }
    div.mgr-error { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 8px 14px; }
    .mgr-error > p { margin: 0; min-width: 0; overflow-wrap: anywhere; }
    .mgr-notice, .mgr-error { margin: 0; padding: 10px 12px; border-radius: 14px; font-size: var(--text-caption); }
    .mgr-notice { border: 1px solid var(--glass-rim); background: var(--canvas); } .mgr-error { border: 1px solid var(--danger-border); background: var(--danger-bg); color: var(--danger); }
    .starter-rail { max-width: 100%; scroll-snap-type: x proximity; display: flex; flex-shrink: 0; gap: 8px; overflow-x: auto; padding-bottom: 4px; margin-bottom: 10px; }
    .starter-card { flex: 0 0 min(210px, 84%); scroll-snap-align: start; display: flex; align-items: flex-start; gap: 10px; text-align: start; padding: 12px 14px; border-radius: var(--panel-radius); border: 0; background: var(--group-bg); box-shadow: none; color: var(--content); }
    .starter-card:hover:not(:disabled) { background: color-mix(in srgb, var(--content) 5%, var(--group-bg)); }
    .starter-avatar { width: 28px; height: 28px; flex-shrink: 0; border-radius: 10px; display: inline-flex; align-items: center; justify-content: center; font-size: var(--text-caption); font-weight: 650; background: var(--accent-subtle); color: var(--content); }
    .starter-avatar.lg { width: 36px; height: 36px; border-radius: 11px; font-size: var(--text-panel); }
    .starter-avatar.tinted { background: color-mix(in srgb, var(--expert-accent) 14%, transparent); color: var(--expert-accent); border: 1px solid color-mix(in srgb, var(--expert-accent) 28%, transparent); }
    .starter-copy { display: flex; flex-direction: column; gap: 2px; min-width: 0; } .starter-copy strong { font-size: var(--text-caption); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
    .starter-copy small { font-size: var(--text-panel); color: var(--content); font-weight: 400; line-height: 1.5; text-wrap: pretty; overflow-wrap: anywhere; }
    .tool-suite-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; font-variant-numeric: tabular-nums; } .link-btn { background: none; border: none; padding: 0; font-size: var(--text-micro); color: var(--accent); cursor: pointer; }
    .tool-chip { display: inline-flex; align-items: center; gap: 5px; padding: 5px 12px; border-radius: 999px; border: 1px solid var(--choice-border); background: var(--choice-bg); color: var(--content); font-size: var(--text-caption); cursor: pointer; }
    .tool-chip:hover:not(:disabled) { background: var(--choice-hover-bg); border-color: var(--choice-hover-border); }
    .tool-chip.selected { background: var(--primary-bg); border-color: var(--primary-border); color: var(--on-primary-btn, var(--on-primary)); font-weight: 600; }
    .tool-chip.selected:hover:not(:disabled), .tool-chip.selected:active:not(:disabled) { background: var(--primary-hover-bg); border-color: var(--primary-hover-border); color: var(--on-primary-btn, var(--on-primary)); }
    .subagent-toggle { display: flex; flex-direction: row-reverse; align-items: center; justify-content: space-between; gap: 12px; padding-inline: 0; font-size: var(--text-panel); color: var(--content); min-height: var(--control-hit-size); cursor: pointer; }
    .section-label { margin: 8px 0; font-size: var(--text-panel); font-weight: 600; color: var(--content); }
    .advanced { border: 0; border-radius: var(--field-radius); background: var(--glass-track-bg); }
    .advanced summary { display: flex; width: 100%; min-height: 44px; align-items: center; justify-content: space-between; gap: 10px; cursor: pointer; font-size: var(--text-panel); font-weight: 600; padding: 10px 14px; user-select: none; overflow-wrap: anywhere; }
    .advanced-meta { font-size: var(--text-caption); font-weight: 450; color: var(--muted); }
    .advanced-body { display: flex; flex-direction: column; gap: 12px; padding: 4px 14px 14px; }
    .mgr-standalone .starter-rail { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 218px), 1fr)); gap: 10px; overflow: visible; }
    .mgr-standalone .starter-card { min-width: 0; } .mgr-standalone .starter-copy strong { font-size: var(--text-panel); white-space: normal; overflow-wrap: anywhere; } .mgr-standalone .starter-copy small { font-size: var(--text-panel); line-height: 1.5; }
    @container (max-width: 680px) { .mgr-grid { grid-template-columns: minmax(0, 1fr); overflow: visible; } .field { font-size: var(--text-panel); } }
    @media (min-width: 761px) { .starter-rail { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(195px, 100%), 1fr)); overflow: visible; } .starter-card { min-width: 0; } }
    @media (pointer: coarse), (max-width: 760px) { .compact-btn, .tool-chip { min-height: 44px; } .icon-close-btn { width: 44px; height: 44px; } }
    /* A phone shows the whole list, so an expert takes one short card. */
    @media (max-width: 760px) {
        .entity-card { display: grid; grid-template-columns: minmax(0, 1fr) auto; gap: 8px 4px; padding-block: 12px; padding-inline: 14px 8px; }
        .entity-card > :not(.entity-head, .entity-actions) { grid-column: 1 / -1; padding-inline-end: 6px; }
        .member-chips:empty { display: none; }
        .entity-actions { grid-area: 1 / 2; flex-wrap: nowrap; gap: 0; margin: 0; padding: 0; border: 0; }
        .entity-actions > :global(.page-action) { border-color: transparent; background: transparent; box-shadow: none; }
    }
    @media (max-width: 760px) {
        .mgr-back { display: inline-flex; align-self: flex-start; }
        .form-preview-banner { flex-wrap: wrap; }
        .form-preview-banner > :global(.identity-colors) { flex: 1 0 100%; max-width: none; }
    }
    @media (max-width: 760px) { .mgr-standalone .mgr-subtitle { font-size: var(--text-button); } .mgr-header { border-bottom: none; padding-bottom: 2px; } .mgr-form-col { padding: 14px; } .field :is(input, textarea, select) { font-size: max(16px, 1rem); min-width: 0; } .mgr-standalone .form-actions { bottom: var(--mobile-navigation-clearance, env(safe-area-inset-bottom, 0px)); } }
</style>
