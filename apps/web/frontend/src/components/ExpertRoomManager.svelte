<script module lang="ts">
    import type { V2ExecutionBackendOption, V2Expert, V2ModelChoice, V2RoleTemplate } from '../lib/v2Chat';
    type ToolsetOption = { id: string; name: string; enabled: boolean; builtin_preset: boolean; read_only_only: boolean };
    let cachedExperts: V2Expert[] = [], cachedRoleTemplates: V2RoleTemplate[] = [], cachedExecutionBackends: V2ExecutionBackendOption[] = [], cachedModels: V2ModelChoice[] = [], cachedSetOptions: ToolsetOption[] = [], cachedDirectoryLoaded = false;
</script>

<script lang="ts">
    import { onDestroy, onMount } from 'svelte';
    import { api, ApiError, errorMessage } from '../lib/api';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    import { locale, localizedToolName, t } from '../lib/i18n';
    import { expertAccentPalette, expertBubbleColor } from '../lib/expertBubbleColors';
    import { randomId } from '../lib/randomId';
    import { deleteV2Expert, fetchV2AgentRoomsDirectory, listV2ModelChoices, upsertV2Expert, type V2AgentRoom } from '../lib/v2Chat';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    import PrototypeIcon from './PrototypeIcon.svelte';

    let { open = false, standalone = false, conversationId: _conversationId = null, attachedRoomId: _attachedRoomId = null, onclose, onupdated, onattachRoom: _onattachRoom }: {
        open?: boolean; standalone?: boolean; conversationId?: string | null; attachedRoomId?: string | null; onclose?: () => void; onupdated?: (experts: V2Expert[], rooms: V2AgentRoom[]) => void; onattachRoom?: (room: V2AgentRoom | null) => void;
    } = $props();

    const STANDARD_TOOL_SUITE = ['web_search', 'web_fetch', 'read_file', 'edit_file', 'write_file', 'grep', 'codebase_search', 'git', 'bash', 'memory_search', 'skill_load'];
    type ExpertForm = { effort: string; setIds: string[]; name: string; role: string; description: string; model: string; executionBackend: string; workspaceMode: '' | 'inherit' | 'worktree'; verifyCmd: string; prompt: string; tools: string[]; subagentCallable: boolean };
    const defaultForm = (): ExpertForm => ({ effort: '', setIds: [], name: '', role: 'specialist', description: '', model: '', executionBackend: '', workspaceMode: '', verifyCmd: '', prompt: '', tools: [], subagentCallable: true });

    let dialog = $state<HTMLDialogElement>(), confirmation = $state<ConfirmationHandle>();
    let experts = $state<V2Expert[]>(cachedExperts), roleTemplates = $state<V2RoleTemplate[]>(cachedRoleTemplates), executionBackends = $state<V2ExecutionBackendOption[]>(cachedExecutionBackends), models = $state<V2ModelChoice[]>(cachedModels), setOptions = $state<ToolsetOption[]>(cachedSetOptions);
    let loaded = $state(cachedDirectoryLoaded), loading = $state(false), saving = $state(false), expertSaveError = $state(''), error = $state(''), notice = $state(''), searchQuery = $state('');
    let editingExpertId = $state<string | null>(null), editingExpert = $state<V2Expert>(), editorOpen = $state(false), form = $state<ExpertForm>(defaultForm()), disposed = false;

    const effortOptions = $derived((form.model ? models.find(m => m.id === form.model) : models.find(m => m.selected))?.efforts ?? []);
    const formatExecutionBackend = (backend?: string) => !backend ? '' : (executionBackends.find(b => b.id === backend)?.displayName ?? backend);
    const accentFor = (seed: string, explicitColor?: string) => expertAccentPalette[expertBubbleColor('local', seed || 'expert', explicitColor)];
    const expertAdvancedSummary = $derived.by(() => {
        const parts: string[] = [];
        if (form.executionBackend && form.executionBackend !== 'nola') parts.push(formatExecutionBackend(form.executionBackend));
        else if (form.model) parts.push(models.find(m => m.id === form.model)?.displayName ?? form.model);
        if (form.effort) parts.push(form.effort);
        if (form.workspaceMode === 'worktree') parts.push('worktree');
        if (form.setIds.length) parts.push(`${form.setIds.length} sets`);
        if (form.tools.length) parts.push(`${form.tools.length} tools`);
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
        return !q ? experts : experts.filter(exp => exp.name.toLowerCase().includes(q) || (exp.description ?? '').toLowerCase().includes(q) || (exp.role ?? '').toLowerCase().includes(q));
    });

    async function confirmDiscardForm(): Promise<boolean> {
        return !formDirty || !confirmation || confirmation.ask({ title: t($locale, 'rooms.discardFormTitle'), description: t($locale, 'rooms.discardFormBody'), confirmLabel: t($locale, 'rooms.discardFormConfirm'), destructive: true });
    }
    async function requestClose() { if (!saving && await confirmDiscardForm()) { resetExpertForm(); onclose?.(); } }
    async function loadDirectory() {
        loading = true; error = '';
        try {
            const [dir, modelList, catalog] = await Promise.all([
                fetchV2AgentRoomsDirectory(),
                listV2ModelChoices().catch(() => [] as V2ModelChoice[]),
                api<{ toolsets: ToolsetOption[] }>('/api/toolsets').catch(cause => { if (!disposed) error = errorMessage(cause); return { toolsets: [] }; }),
            ]);
            if (disposed) return;
            setOptions = cachedSetOptions = catalog.toolsets.filter(s => s.enabled);
            experts = cachedExperts = dir.experts;
            roleTemplates = cachedRoleTemplates = dir.roleTemplates;
            if (dir.executionBackends?.length) executionBackends = cachedExecutionBackends = dir.executionBackends;
            models = cachedModels = modelList;
            loaded = cachedDirectoryLoaded = true;
            onupdated?.(dir.experts, dir.rooms);
        } catch (cause) { if (!disposed) error = errorMessage(cause); }
        finally { if (!disposed) loading = false; }
    }
    function resetExpertForm() { editorOpen = false; expertSaveError = ''; editingExpertId = null; editingExpert = undefined; form = defaultForm(); formBaseline = expertFormSnapshot(); }
    async function editExpert(exp: V2Expert) {
        if (editingExpertId !== exp.id && !(await confirmDiscardForm())) return;
        expertSaveError = ''; editorOpen = true; editingExpertId = exp.id; editingExpert = exp;
        form = {
            setIds: Array.isArray(exp.defaults?.toolsetIds) ? exp.defaults.toolsetIds.map(String) : [],
            effort: typeof exp.defaults?.expertReasoningEffort === 'string' ? exp.defaults.expertReasoningEffort : '',
            name: exp.name, role: exp.role || 'specialist', description: exp.description || '', model: exp.modelOverride || '',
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
        if (tpl.role) form.role = tpl.role;
        if (tpl.description) form.description = roleText(tpl, 'desc');
        if (tpl.systemPrompt) form.prompt = tpl.systemPrompt;
        if (tpl.suggestedTools?.length) form.tools = [...tpl.suggestedTools];
    }
    async function saveExpert() {
        if (!form.name.trim() || saving) return;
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
                allowedTools: form.tools, subagentCallable: form.subagentCallable, ...(editingExpert?.color ? { color: editingExpert.color } : {}),
            });
            if (disposed) return;
            experts = cachedExperts = dir.experts; onupdated?.(dir.experts, dir.rooms);
            notice = t($locale, 'chatKnowledge.saved'); resetExpertForm();
        } catch (cause) {
            if (!disposed && cause instanceof ApiError && cause.code === 'revision_conflict') { await loadDirectory(); expertSaveError = t($locale, 'rooms.editConflict'); }
            else if (!disposed) expertSaveError = errorMessage(cause);
        } finally { if (!disposed) saving = false; }
    }
    async function removeExpert(exp: V2Expert) {
        if (saving || !confirmation) return;
        if (!await confirmation.ask({ title: t($locale, 'chatInspector.deleteExpert'), description: t($locale, 'chatInspector.deleteExpertConfirm', { name: exp.name }), confirmLabel: t($locale, 'chatInspector.deleteExpert'), destructive: true }) || disposed || saving) return;
        saving = true; error = notice = '';
        try {
            const dir = await deleteV2Expert(exp.id);
            if (disposed) return;
            experts = cachedExperts = dir.experts;
            if (editingExpertId === exp.id) resetExpertForm();
            onupdated?.(dir.experts, dir.rooms);
        } catch (cause) { if (!disposed) error = errorMessage(cause); }
        finally { if (!disposed) saving = false; }
    }
    $effect(() => { if (!standalone) { if (open && dialog && !dialog.open) { dialog.showModal(); void loadDirectory(); } else if (!open && dialog?.open) dialog.close(); } });
    onMount(() => { if (standalone) void loadDirectory(); });
    onDestroy(() => { disposed = true; if (dialog?.open) dialog.close(); });
</script>

{#snippet managerContent()}
    <header class="mgr-header">
        <div class="mgr-title-group">
            <div>
                <div class="mgr-title-line">
                    <h2>{t($locale, 'rooms.manageExperts')}</h2>
                    <span class="mgr-count-badge">{experts.length}</span>
                </div>
                {#if !editorOpen}
                    <p class="mgr-subtitle">
                        {$locale.startsWith('zh')
                            ? '临时专业角色 · 在任意对话中输入 @专家名 按需召唤协作'
                            : 'Temporary specialists · type @Name in any chat to summon on demand'}
                    </p>
                {/if}
            </div>
        </div>
        <div class="mgr-header-actions">
            {#if !editorOpen}<button type="button" class="primary compact-btn" onclick={() => { resetExpertForm(); editorOpen = true; }}>{t($locale, 'customTools.newExpert')}</button>{/if}
            <button type="button" class="compact-btn" onclick={() => void loadDirectory()} disabled={loading}>{t($locale, 'rooms.refresh')}</button>
            {#if !standalone && onclose}<button type="button" class="icon-close-btn" aria-label={t($locale, 'rooms.close')} onclick={() => void requestClose()}><PrototypeIcon name="close" size={16} /></button>{/if}
        </div>
    </header>
    {#if notice}<p class="mgr-notice" role="status">{notice}</p>{/if}
    {#if error}<p class="mgr-error" role="alert">{error}</p>{/if}
    {#if !editorOpen && roleTemplates.length}
        <h3 class="section-label">{t($locale, 'customTools.templates')}</h3>
        <div class="starter-rail" aria-label={t($locale, 'rooms.experts')}>
            {#each roleTemplates as tpl (tpl.id)}
                {@const tplAccent = accentFor(tpl.id)}
                <button type="button" class="starter-card" style:--expert-accent={tplAccent} onclick={() => void applyStarterTemplate(tpl.id)}>
                    <span class="starter-avatar tinted" aria-hidden="true">{roleText(tpl, 'name').slice(0, 1).toUpperCase()}</span>
                    <span class="starter-copy">
                        <strong>{roleText(tpl, 'name')}</strong>
                        {#if tpl.description}<small>{roleText(tpl, 'desc')}</small>{/if}
                    </span>
                </button>
            {/each}
        </div>
    {/if}
    <div class="mgr-grid" class:editing={editorOpen}>
        {#if !editorOpen}
        <section class="mgr-list-col">
            <div class="section-head-row">
                <h3 class="section-label">{t($locale, 'customTools.mine')}</h3>
                {#if experts.length > 0}<input type="search" class="mgr-search" placeholder={t($locale, 'rooms.searchPlaceholder')} aria-label={t($locale, 'rooms.searchPlaceholder')} bind:value={searchQuery} />{/if}
            </div>
            {#if loading && !loaded && !experts.length}<p class="mgr-muted">{t($locale, 'rooms.loading')}</p>
            {:else if filteredExperts.length === 0}
                <div class="mgr-empty-card">
                    <p class="mgr-muted">{t($locale, 'rooms.noExperts')}</p>
                    {#if !searchQuery.trim()}
                        <button type="button" class="primary compact-btn" onclick={() => { resetExpertForm(); editorOpen = true; }}>{t($locale, 'customTools.newExpert')}</button>
                    {/if}
                </div>
            {:else}
                <ul class="entity-list">
                    {#each filteredExperts as exp (exp.id)}
                        {@const expAccent = accentFor(exp.id || exp.name, exp.color)}
                        <li class="entity-card" class:selected={editingExpertId === exp.id} style:--expert-accent={expAccent}>
                            <div class="entity-head">
                                <span class="starter-avatar tinted lg" aria-hidden="true">{(exp.name.trim() || 'E').slice(0, 1).toUpperCase()}</span>
                                <div class="entity-copy">
                                    <strong>@{exp.name}</strong>
                                    <small class="mgr-muted">{exp.role || 'specialist'}{exp.modelOverride ? ` · ${exp.modelOverride}` : ''}</small>
                                </div>
                            </div>
                            {#if exp.description}<p class="entity-desc">{exp.description}</p>{/if}
                            <div class="member-chips">
                                {#if exp.enabled === false}<span class="member-chip">{t($locale, 'rooms.inactive')}</span>{:else if exp.subagentCallable !== false}<span class="attached-pill">{t($locale, 'rooms.subagentBadge')}</span>{/if}
                                {#if exp.executionBackend && exp.executionBackend !== 'nola'}<span class="attached-pill">{formatExecutionBackend(exp.executionBackend)}</span>{/if}
                                {#if exp.defaultWorkspaceMode === 'worktree'}<span class="member-chip">{t($locale, 'rooms.workspaceModeWorktree')}</span>{/if}
                                {#if exp.allowedTools?.length}{#each exp.allowedTools.slice(0, 6) as toolId (toolId)}<span class="member-chip" title={toolId}>{localizedToolName($locale, toolId)}</span>{/each}{#if exp.allowedTools.length > 6}<span class="member-chip">+{exp.allowedTools.length - 6}</span>{/if}{/if}
                            </div>
                            <div class="entity-actions">
                                {#if exp.enabled !== false && standalone}
                                    <a class="primary compact-btn" href={`/chat?expert=${encodeURIComponent(exp.id)}`}>@{exp.name}</a>
                                {/if}
                                <button type="button" class="compact-btn" onclick={() => void editExpert(exp)}>{t($locale, 'chatInspector.edit')}</button>
                                <button type="button" class="compact-btn danger" disabled={saving} onclick={() => void removeExpert(exp)}>{t($locale, 'chatInspector.deleteExpert')}</button>
                            </div>
                        </li>
                    {/each}
                </ul>
            {/if}
        </section>
        {:else}
        {@const formAccent = accentFor(editingExpertId || form.name || 'new', editingExpert?.color)}
        <form class="mgr-form-col" style:--expert-accent={formAccent} onsubmit={e => { e.preventDefault(); void saveExpert(); }}>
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
                <button type="button" class="compact-btn" onclick={async () => { if (await confirmDiscardForm()) resetExpertForm(); }} disabled={saving}>{t($locale, 'shell.cancel')}</button>
            </div>
            <label class="field"><span>{t($locale, 'customTools.name')}</span><input type="text" bind:value={form.name} required maxlength="80" disabled={saving} /></label>
            <label class="field"><span>{t($locale, 'customTools.responsibility')}</span><input type="text" bind:value={form.description} maxlength="240" disabled={saving} /></label>
            <label class="field"><span>{t($locale, 'rooms.rolePrompt')}</span><textarea rows="5" bind:value={form.prompt} disabled={saving}></textarea></label>
            <details class="advanced">
                <summary>
                    <span>{t($locale, 'customTools.advanced')}</span>
                    {#if expertAdvancedSummary}<small class="advanced-meta">{expertAdvancedSummary}</small>{/if}
                </summary>
                <div class="advanced-body">
                    <label class="field"><span>{$locale.startsWith('zh') ? '角色标识' : 'Role Key'}</span><input type="text" bind:value={form.role} maxlength="64" placeholder="specialist" disabled={saving} /></label>
                    <label class="field"><span>{t($locale, 'rooms.executionBackend')}</span><select bind:value={form.executionBackend} disabled={saving}><option value="">{t($locale, 'rooms.executionBackendNola')}</option>{#each executionBackends.filter(b => b.id !== 'nola') as backend (backend.id)}<option value={backend.id}>{backend.displayName}</option>{/each}</select></label>
                    {#if !form.executionBackend || form.executionBackend === 'nola'}
                        <label class="field"><span>{t($locale, 'rooms.model')}</span><select bind:value={form.model} disabled={saving} onchange={() => (form.effort = '')}>{#if form.model && !models.some(m => m.id === form.model)}<option value={form.model}>{form.model}</option>{/if}<option value="">{t($locale, 'rooms.useConversationModel')}</option>{#each models as m (m.id)}<option value={m.id}>{m.displayName}</option>{/each}</select></label>
                        {#if effortOptions.length || form.effort || editingExpert?.defaults?.expertReasoningEffort}
                            <label class="field"><span>{t($locale, 'chatSession.reasoning')}</span><select bind:value={form.effort} disabled={saving}><option value="">{t($locale, 'chatSession.inherit')}</option>{#each [...new Set([...effortOptions, ...(form.effort ? [form.effort] : [])])] as effort (effort)}<option value={effort}>{['none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max'].includes(effort) ? t($locale, `chatSession.${effort}`) : effort}</option>{/each}</select></label>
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
                                    {option ? (option.builtin_preset ? t($locale, 'customTools.' + id + '_name') : option.name) : t($locale, 'customTools.unavailable')}{#if option?.read_only_only} · {t($locale, 'customTools.readOnly')}{/if}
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
                                    {#if active}<svg class="chip-check-icon" viewBox="0 0 24 24" aria-hidden="true"><polyline points="20 6 9 17 4 12" /></svg>{/if}{localizedToolName($locale, toolId)}
                                </button>
                            {/each}
                        </div>
                    </div>
                    <label class="subagent-toggle"><input type="checkbox" bind:checked={form.subagentCallable} disabled={saving} /><span>{t($locale, 'rooms.subagentCallable')}</span></label>
                </div>
            </details>
            {#if expertSaveError}<p class="mgr-error" role="alert">{expertSaveError}</p>{/if}
            <div class="form-actions">
                <button type="submit" class="primary compact-btn" disabled={saving || !form.name.trim()}>{saving ? t($locale, 'rooms.saving') : t($locale, 'rooms.saveAgent')}</button>
                <button type="button" class="compact-btn" onclick={async () => { if (await confirmDiscardForm()) resetExpertForm(); }} disabled={saving}>{t($locale, 'shell.cancel')}</button>
                {#if formDirty && !saving}
                    <span class="dirty-indicator"><span class="dirty-dot" aria-hidden="true"></span>{$locale.startsWith('zh') ? '有未保存更改' : 'Unsaved changes'}</span>
                {/if}
            </div>
        </form>
        {/if}
    </div>
{/snippet}

<ConfirmationDialog bind:this={confirmation} />
{#if standalone}
    <div class="mgr-standalone">{@render managerContent()}</div>
{:else}
    <dialog bind:this={dialog} use:dialogBackdropDismiss={() => { if (!saving) void requestClose(); }} class="expert-room-dialog" aria-label={t($locale, 'rooms.manageExperts')} oncancel={e => { e.preventDefault(); if (!saving) void requestClose(); }}>{@render managerContent()}</dialog>
{/if}

<style>
    .expert-room-dialog { box-sizing: border-box; width: min(860px, calc(100vw - 32px)); max-height: min(86dvh, 780px); padding: 20px; border: 1px solid var(--glass-rim); border-radius: var(--radius-card); background: var(--dialog-bg, var(--surface)); color: var(--content); box-shadow: var(--dialog-shadow); overflow: hidden; }
    .expert-room-dialog[open] { display: flex; flex-direction: column; gap: 12px; }
    .expert-room-dialog::backdrop { background: var(--dialog-scrim); backdrop-filter: blur(6px); -webkit-backdrop-filter: blur(6px); }
    .mgr-standalone { width: 100%; min-width: 0; container-type: inline-size; margin: 0 auto; padding: 0; display: flex; flex-direction: column; gap: 14px; }
    .mgr-header { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 10px; padding-bottom: 10px; border-bottom: 1px solid var(--border); }
    .mgr-title-group { display: flex; flex-wrap: wrap; align-items: center; gap: 12px; } .mgr-title-line { display: flex; align-items: center; gap: 8px; } .mgr-title-group h2 { margin: 0; font-size: 16px; }
    .mgr-subtitle { margin: 3px 0 0; font-size: 12.5px; color: var(--muted); }
    .mgr-standalone .mgr-title-group h2 { font-size: var(--text-title); line-height: 1.25; letter-spacing: -0.02em; }
    .mgr-count-badge { padding: 2px 10px; border: 1px solid var(--glass-rim); border-radius: 999px; background: var(--canvas); color: var(--muted); font-size: 12px; font-weight: 500; }
    .mgr-header-actions { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; }
    .icon-close-btn { display: grid; place-items: center; width: 34px; height: 34px; padding: 0; border: 1px solid transparent; border-radius: 999px; background: transparent; color: var(--muted); cursor: pointer; }
    .icon-close-btn:hover:not(:disabled) { background: var(--composer-pill-hover-bg); border-color: transparent; color: var(--content); }
    .mgr-grid { display: grid; grid-template-columns: minmax(0, 1fr); gap: 16px; min-height: 0; overflow: auto; }
    .mgr-grid.editing { width: 100%; max-width: 720px; margin-inline: auto; }
    .mgr-list-col, .mgr-form-col { display: flex; flex-direction: column; gap: 10px; min-width: 0; }
    .mgr-form-col { gap: 16px; padding: 16px; border-radius: 18px; background: var(--surface); }
    .mgr-form-col .form-actions { position: sticky; bottom: 0; background: var(--surface); padding-block: 10px; }
    .field { display: flex; flex-direction: column; gap: 4px; font-size: 12px; } .field span { font-weight: 600; color: var(--muted); }
    .field :is(input, select, textarea) { width: 100%; padding: 8px 12px; border: 1px solid var(--input-border); border-radius: var(--radius-control); background-color: var(--input-bg); color: var(--content); font-size: 12px; }
    .field select { padding-inline-end: 32px; }
    .entity-list { list-style: none; margin: 0; padding: 0; display: grid; grid-template-columns: repeat(auto-fill, minmax(min(100%, 300px), 1fr)); gap: 12px; }
    .entity-card { display: flex; flex-direction: column; gap: 10px; padding: 15px 16px; border: 1px solid var(--glass-rim); border-radius: var(--radius-card); background: var(--surface); transition: border-color 140ms ease, box-shadow 140ms ease, transform 140ms ease; }
    .entity-card:hover { border-color: color-mix(in srgb, var(--expert-accent, var(--primary)) 45%, var(--glass-rim)); box-shadow: 0 6px 18px color-mix(in srgb, var(--content) 5%, transparent); }
    .entity-card.selected { border-color: var(--primary); } .entity-head { display: flex; align-items: center; gap: 10px; }
    .entity-copy { display: flex; flex-direction: column; gap: 2px; min-width: 0; } .entity-desc, .mgr-muted { margin: 0; font-size: 12px; color: var(--muted); line-height: 1.45; }
    .entity-actions { margin-top: auto; padding-top: 4px; }
    .entity-actions, .form-actions, .tool-suite-grid { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; } .member-chips { display: flex; flex-wrap: wrap; gap: 5px; }
    .section-head-row { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 10px; }
    .section-head-row .mgr-search { width: min(260px, 100%); margin-bottom: 0; }
    .mgr-empty-card { display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 10px; padding: 28px 18px; border: 1px dashed var(--glass-rim); border-radius: var(--radius-card); background: var(--canvas); text-align: center; }
    .form-preview-banner { display: flex; align-items: center; gap: 12px; padding: 12px 14px; border: 1px solid color-mix(in srgb, var(--expert-accent, var(--primary)) 28%, var(--glass-rim)); border-radius: 14px; background: color-mix(in srgb, var(--expert-accent, var(--primary)) 7%, var(--canvas)); }
    .form-preview-copy { display: flex; flex-direction: column; gap: 2px; min-width: 0; flex: 1; }
    .form-preview-title { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; font-size: 14px; }
    .dirty-indicator { display: inline-flex; align-items: center; gap: 5px; margin-inline-start: auto; font-size: 11.5px; color: var(--muted); }
    .dirty-dot { width: 6px; height: 6px; border-radius: 999px; background: #e59326; }
    .member-chip, .attached-pill { padding: 2px 8px; border-radius: 999px; font-size: 11px; } .member-chip { border: 1px solid var(--chip-accent, var(--border)); }
    .attached-pill { background: var(--accent-subtle); color: var(--content); font-weight: 600; }
    .compact-btn { min-height: 30px; min-width: 0; padding: 4px 12px; font-size: 12px; border-radius: 999px; }
    .mgr-notice, .mgr-error { margin: 0; padding: 10px 12px; border-radius: 14px; font-size: 12px; }
    .entity-actions a.compact-btn { display: inline-flex; align-items: center; text-decoration: none; }
    .mgr-notice { border: 1px solid var(--glass-rim); background: var(--canvas); } .mgr-error { border: 1px solid var(--danger-border); background: var(--danger-bg); color: var(--danger); }
    .starter-rail { max-width: 100%; scroll-snap-type: x proximity; display: flex; flex-shrink: 0; gap: 8px; overflow-x: auto; padding-bottom: 4px; margin-bottom: 10px; }
    .starter-card { flex: 0 0 min(210px, 84%); scroll-snap-align: start; display: flex; align-items: flex-start; gap: 10px; text-align: left; padding: 12px 14px; border-radius: 16px; border: 1px solid var(--group-edge); background: var(--surface); box-shadow: var(--surface-shadow); color: var(--content); cursor: pointer; transition: border-color 140ms ease, transform 140ms ease; }
    .starter-card:hover { border-color: color-mix(in srgb, var(--expert-accent, var(--action)) 55%, var(--group-edge)); transform: translateY(-1px); }
    .starter-avatar { width: 28px; height: 28px; flex-shrink: 0; border-radius: 10px; display: inline-flex; align-items: center; justify-content: center; font-size: 12px; font-weight: 650; background: var(--accent-subtle); color: var(--content); }
    .starter-avatar.lg { width: 36px; height: 36px; border-radius: 11px; font-size: 14px; }
    .starter-avatar.tinted { background: color-mix(in srgb, var(--expert-accent, var(--primary)) 14%, transparent); color: var(--expert-accent, var(--content)); border: 1px solid color-mix(in srgb, var(--expert-accent, var(--primary)) 28%, transparent); }
    .starter-copy { display: flex; flex-direction: column; gap: 2px; min-width: 0; } .starter-copy strong { font-size: 12px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
    .starter-copy small { font-size: 11px; color: var(--muted); display: -webkit-box; -webkit-line-clamp: 2; line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; }
    .mgr-search { width: 100%; margin-bottom: 8px; padding: 8px 14px; border-radius: 999px; border: 1px solid var(--glass-rim); background: var(--surface); color: var(--content); font-size: 12px; }
    .tool-suite-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; } .link-btn { background: none; border: none; padding: 0; font-size: 11px; color: var(--accent); cursor: pointer; }
    .tool-chip { display: inline-flex; align-items: center; gap: 5px; padding: 5px 12px; border-radius: 999px; border: 1px solid var(--choice-border); background: var(--choice-bg); color: var(--content); font-size: 11.5px; cursor: pointer; }
    .chip-check-icon { width: 12px; height: 12px; flex: none; fill: none; stroke: currentColor; stroke-width: 1.75; stroke-linecap: round; stroke-linejoin: round; }
    .tool-chip:hover:not(:disabled) { background: var(--choice-hover-bg); border-color: var(--choice-hover-border); }
    .tool-chip.selected { background: var(--primary-bg); border-color: var(--primary-border); color: var(--on-primary-btn, var(--on-primary)); font-weight: 600; }
    .tool-chip.selected:hover:not(:disabled), .tool-chip.selected:active:not(:disabled) { background: var(--primary-hover-bg); border-color: var(--primary-hover-border); color: var(--on-primary-btn, var(--on-primary)); }
    .subagent-toggle { display: flex; align-items: center; gap: 8px; font-size: 12px; color: var(--content); cursor: pointer; }
    .section-label { margin: 8px 0; font-size: 13px; font-weight: 550; color: var(--muted); }
    .advanced { border: 1px solid var(--glass-rim); border-radius: 14px; background: var(--canvas); overflow: hidden; }
    .advanced summary { display: flex; align-items: center; justify-content: space-between; gap: 10px; cursor: pointer; font-size: 12.5px; font-weight: 600; padding: 10px 14px; user-select: none; }
    .advanced-meta { font-size: 11.5px; font-weight: 450; color: var(--muted); }
    .advanced-body { display: flex; flex-direction: column; gap: 12px; padding: 4px 14px 14px; border-top: 1px solid var(--border); }
    .mgr-standalone .starter-rail { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 218px), 1fr)); gap: 10px; overflow: visible; }
    .mgr-standalone .starter-card { min-width: 0; border-radius: 14px; gap: 10px; } .mgr-standalone .starter-copy strong { font-size: 14px; white-space: normal; overflow-wrap: anywhere; } .mgr-standalone .starter-copy small { font-size: 13px; line-height: 1.5; }
    @container (max-width: 680px) { .mgr-grid { grid-template-columns: minmax(0, 1fr); overflow: visible; } .field { font-size: 14px; } }
    @media (min-width: 761px) { .starter-rail { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(195px, 100%), 1fr)); overflow: visible; } .starter-card { min-width: 0; } }
    @media (pointer: coarse), (max-width: 760px) { .compact-btn, .tool-chip { min-height: 44px; } .icon-close-btn { width: 44px; height: 44px; } }
    @media (max-width: 760px) { .mgr-standalone { padding-bottom: 24px; } .mgr-header { border-bottom: none; padding-bottom: 2px; } .mgr-form-col { padding: 14px; } .field :is(input, textarea, select) { font-size: 16px; min-width: 0; } .mgr-standalone .form-actions { bottom: var(--mobile-navigation-clearance, calc(116px + env(safe-area-inset-bottom, 0px))); } }
</style>
