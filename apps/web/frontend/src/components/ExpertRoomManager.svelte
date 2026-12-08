<script lang="ts">
    import { onDestroy, onMount } from 'svelte';
    import { randomId } from '../lib/randomId';
    import { ApiError, errorMessage } from '../lib/api';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    import { locale, localizedToolName, t } from '../lib/i18n';
    import {
        deleteV2Expert,
        fetchV2AgentRoomsDirectory,
        listV2ModelChoices,
        upsertV2Expert,
        type V2AgentRoom,
        type V2Expert,
        type V2ModelChoice,
        type V2RoleTemplate,
    } from '../lib/v2Chat';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    import PrototypeIcon from './PrototypeIcon.svelte';

    let {
        open = false,
        standalone = false,
        conversationId: _conversationId = null,
        attachedRoomId: _attachedRoomId = null,
        onclose,
        onupdated,
        onattachRoom: _onattachRoom,
    }: {
        open?: boolean;
        standalone?: boolean;
        conversationId?: string | null;
        attachedRoomId?: string | null;
        onclose?: () => void;
        onupdated?: (experts: V2Expert[], rooms: V2AgentRoom[]) => void;
        onattachRoom?: (room: V2AgentRoom | null) => void;
    } = $props();

    let dialog = $state<HTMLDialogElement>();
    let experts = $state<V2Expert[]>([]);
    let rooms = $state<V2AgentRoom[]>([]);
    const STANDARD_TOOL_SUITE = [
        'web_search',
        'web_fetch',
        'read_file',
        'edit_file',
        'write_file',
        'grep',
        'codebase_search',
        'git',
        'bash',
        'memory_search',
        'skill_load',
    ];

    let roleTemplates = $state<V2RoleTemplate[]>([]);
    let models = $state<V2ModelChoice[]>([]);
    let loading = $state(false);
    let saving = $state(false);
    let expertSaveError = $state('');
    let error = $state('');
    let notice = $state('');

    // Expert form state
    let editingExpertId = $state<string | null>(null);
    let editingExpert = $state<V2Expert>();
    let expertEffort = $state('');
    let expertName = $state('');
    let expertRole = $state('specialist');
    let expertDescription = $state('');
    let expertModel = $state('');
    let expertExecutionBackend = $state('');
    let expertWorkspaceMode = $state<'' | 'inherit' | 'worktree'>('');
    let expertVerifyCmd = $state('');
    const effortOptions = $derived((expertModel ? models.find(model => model.id === expertModel) : models.find(model => model.selected))?.efforts ?? []);
    let expertPrompt = $state('');
    let expertTools = $state<string[]>([]);
    let expertSubagentCallable = $state(true);
    let searchQuery = $state('');
    let selectedTemplateId = $state('');

    const EXECUTION_BACKEND_LABELS: Record<string, string> = {
        nola: 'Nola',
        codex: 'Codex CLI',
        claude_code: 'Claude Code',
        antigravity: 'Antigravity',
        opencode: 'OpenCode',
    };

    function formatExecutionBackend(backend?: string): string {
        if (!backend) return '';
        return EXECUTION_BACKEND_LABELS[backend] ?? backend;
    }

    function expertFormSnapshot() {
        return JSON.stringify([
            editingExpertId,
            expertEffort,
            selectedTemplateId,
            expertName,
            expertRole,
            expertDescription,
            expertModel,
            expertExecutionBackend,
            expertWorkspaceMode,
            expertVerifyCmd,
            expertPrompt,
            expertTools,
            expertSubagentCallable,
        ]);
    }
    let formBaseline = $state(expertFormSnapshot());
    const formDirty = $derived(expertFormSnapshot() !== formBaseline);

    async function confirmDiscardForm(): Promise<boolean> {
        if (!formDirty) return true;
        if (!confirmation) return true;
        return confirmation.ask({
            title: t($locale, 'rooms.discardFormTitle'),
            description: t($locale, 'rooms.discardFormBody'),
            confirmLabel: t($locale, 'rooms.discardFormConfirm'),
            destructive: true,
        });
    }

    async function requestClose() {
        if (saving) return;
        if (!(await confirmDiscardForm())) return;
        resetExpertForm();
        onclose?.();
    }

    const availableToolOptions = $derived.by(() => {
        const set = new Set<string>(STANDARD_TOOL_SUITE);
        for (const tId of expertTools) if (tId) set.add(tId);
        for (const tpl of roleTemplates) {
            for (const tId of tpl.suggestedTools ?? []) if (tId) set.add(tId);
        }
        return Array.from(set);
    });

    function toggleExpertTool(toolId: string) {
        if (expertTools.includes(toolId)) {
            expertTools = expertTools.filter(id => id !== toolId);
        } else {
            expertTools = [...expertTools, toolId];
        }
    }

    const filteredExperts = $derived.by(() => {
        const q = searchQuery.trim().toLowerCase();
        if (!q) return experts;
        return experts.filter(
            exp =>
                exp.name.toLowerCase().includes(q) ||
                (exp.description ?? '').toLowerCase().includes(q) ||
                (exp.role ?? '').toLowerCase().includes(q),
        );
    });

    let disposed = false;

    async function loadDirectory() {
        loading = true;
        error = '';
        try {
            const [dir, modelList] = await Promise.all([
                fetchV2AgentRoomsDirectory(),
                listV2ModelChoices().catch(() => [] as V2ModelChoice[]),
            ]);
            if (disposed) return;
            experts = dir.experts;
            rooms = dir.rooms;
            roleTemplates = dir.roleTemplates;
            models = modelList;
            onupdated?.(dir.experts, dir.rooms);
        } catch (cause) {
            if (!disposed) error = errorMessage(cause);
        } finally {
            if (!disposed) loading = false;
        }
    }

    function resetExpertForm() {
        expertSaveError = '';
        editingExpertId = null;
        editingExpert = undefined;
        expertEffort = '';
        selectedTemplateId = '';
        expertName = '';
        expertRole = 'specialist';
        expertDescription = '';
        expertModel = '';
        expertExecutionBackend = '';
        expertWorkspaceMode = '';
        expertVerifyCmd = '';
        expertPrompt = '';
        expertTools = [];
        expertSubagentCallable = true;
        formBaseline = expertFormSnapshot();
    }

    async function editExpert(exp: V2Expert) {
        if (editingExpertId !== exp.id && !(await confirmDiscardForm())) return;
        expertSaveError = '';
        editingExpertId = exp.id;
        editingExpert = exp;
        expertEffort = typeof exp.defaults?.expertReasoningEffort === 'string' ? exp.defaults.expertReasoningEffort : '';
        selectedTemplateId = typeof exp.defaults?.selectedPromptTemplateID === 'string' ? exp.defaults.selectedPromptTemplateID : '';
        expertName = exp.name;
        expertRole = exp.role || 'specialist';
        expertDescription = exp.description || '';
        expertModel = exp.modelOverride || '';
        expertExecutionBackend = exp.executionBackend || '';
        expertWorkspaceMode = exp.defaultWorkspaceMode || '';
        expertVerifyCmd = exp.defaultVerifyCmd || '';
        expertPrompt = exp.systemPrompt || '';
        expertTools = [...(exp.allowedTools ?? [])];
        expertSubagentCallable = exp.subagentCallable !== false;
        formBaseline = expertFormSnapshot();
    }

    function applyTemplate(templateId: string, replaceIdentity = false) {
        selectedTemplateId = templateId;
        const tpl = roleTemplates.find(item => item.id === templateId);
        if (!tpl) return;
        if (replaceIdentity || !expertName.trim()) expertName = tpl.name;
        if (tpl.role) expertRole = tpl.role;
        if (tpl.description && (replaceIdentity || !expertDescription.trim())) expertDescription = tpl.description;
        if (tpl.systemPrompt) expertPrompt = tpl.systemPrompt;
        if (tpl.suggestedTools?.length) expertTools = [...tpl.suggestedTools];
    }

    async function applyStarterTemplate(templateId: string) {
        if (!(await confirmDiscardForm())) return;
        resetExpertForm();
        applyTemplate(templateId, true);
    }

    async function handleTemplateSelectChange(nextTemplateId: string) {
        const previousTemplateId = selectedTemplateId;
        if (formDirty && !(await confirmDiscardForm())) {
            selectedTemplateId = previousTemplateId;
            return;
        }
        applyTemplate(nextTemplateId);
    }

    async function saveExpert() {
        if (!expertName.trim() || saving) return;
        saving = true;
        expertSaveError = '';
        error = '';
        notice = '';
        try {
            const id = editingExpertId ?? randomId();
            const defaults = { ...editingExpert?.defaults };
            if (expertEffort) defaults.expertReasoningEffort = expertEffort;
            else delete defaults.expertReasoningEffort;
            if (selectedTemplateId) defaults.selectedPromptTemplateID = selectedTemplateId;
            else delete defaults.selectedPromptTemplateID;
            const dir = await upsertV2Expert({
                id,
                defaults,
                expectedRevision: editingExpert ? editingExpert.revision ?? 1 : 0,
                name: expertName,
                role: expertRole,
                description: expertDescription,
                systemPrompt: expertPrompt,
                modelOverride: expertModel.trim() ? expertModel.trim() : null,
                executionBackend: expertExecutionBackend.trim() ? expertExecutionBackend.trim() : null,
                defaultWorkspaceMode: expertWorkspaceMode || null,
                defaultVerifyCmd: expertVerifyCmd.trim() ? expertVerifyCmd.trim() : null,
                allowedTools: expertTools,
                subagentCallable: expertSubagentCallable,
                ...(editingExpert?.color ? { color: editingExpert.color } : {}),
            });
            if (disposed) return;
            experts = dir.experts;
            rooms = dir.rooms;
            onupdated?.(dir.experts, dir.rooms);
            notice = t($locale, 'chatKnowledge.saved');
            resetExpertForm();
        } catch (cause) {
            if (!disposed && cause instanceof ApiError && cause.code === 'revision_conflict') {
                await loadDirectory();
                expertSaveError = t($locale, 'rooms.editConflict');
            } else if (!disposed) {
                expertSaveError = errorMessage(cause);
            }
        } finally {
            if (!disposed) saving = false;
        }
    }

    let confirmation = $state<ConfirmationHandle>();

    async function removeExpert(exp: V2Expert) {
        if (saving) return;
        const confirmed = confirmation
            ? await confirmation.ask({
                  title: t($locale, 'chatInspector.deleteExpert'),
                  description: t($locale, 'chatInspector.deleteExpertConfirm', { name: exp.name }),
                  confirmLabel: t($locale, 'chatInspector.deleteExpert'),
                  destructive: true,
              })
            : false;
        if (!confirmed || disposed || saving) return;
        saving = true;
        error = '';
        notice = '';
        try {
            const dir = await deleteV2Expert(exp.id);
            if (disposed) return;
            experts = dir.experts;
            rooms = dir.rooms;
            if (editingExpertId === exp.id) resetExpertForm();
            onupdated?.(dir.experts, dir.rooms);
        } catch (cause) {
            if (!disposed) error = errorMessage(cause);
        } finally {
            if (!disposed) saving = false;
        }
    }

    $effect(() => {
        if (standalone) return;
        if (open && dialog && !dialog.open) {
            dialog.showModal();
            void loadDirectory();
        } else if (!open && dialog?.open) {
            dialog.close();
        }
    });

    onMount(() => {
        if (standalone) void loadDirectory();
    });

    onDestroy(() => {
        disposed = true;
        if (dialog?.open) dialog.close();
    });
</script>

{#snippet managerContent()}
    <header class="mgr-header">
        <div class="mgr-title-group">
            <h2>{t($locale, 'rooms.manageExperts')}</h2>
            <span class="mgr-count-badge">{t($locale, 'rooms.experts')} ({experts.length})</span>
        </div>
        <div class="mgr-header-actions">
            <button type="button" class="compact-btn" onclick={() => void loadDirectory()} disabled={loading}>
                {t($locale, 'rooms.refresh')}
            </button>
            {#if !standalone && onclose}
                <button type="button" class="icon-close-btn" aria-label={t($locale, 'rooms.close')} onclick={() => void requestClose()}>
                    <PrototypeIcon name="close" size={16} />
                </button>
            {/if}
        </div>
    </header>

    {#if notice}<p class="mgr-notice" role="status">{notice}</p>{/if}
    {#if error}<p class="mgr-error" role="alert">{error}</p>{/if}

    {#if roleTemplates.length}
            <div class="starter-rail" aria-label={t($locale, 'rooms.promptTemplate')}>
                {#each roleTemplates as tpl (tpl.id)}
                    <button
                        type="button"
                        class="starter-card"
                        onclick={() => void applyStarterTemplate(tpl.id)}
                    >
                        <span class="starter-avatar" aria-hidden="true">{tpl.name.slice(0, 1).toUpperCase()}</span>
                        <span class="starter-copy">
                            <strong>{tpl.name}</strong>
                            {#if tpl.description}<small>{tpl.description}</small>{/if}
                        </span>
                    </button>
                {/each}
            </div>
        {/if}
        <div class="mgr-grid">
            <section class="mgr-list-col">
                {#if experts.length > 0}
                    <input
                        type="search"
                        class="mgr-search"
                        placeholder={t($locale, 'rooms.searchPlaceholder')}
                        aria-label={t($locale, 'rooms.searchPlaceholder')}
                        bind:value={searchQuery}
                    />
                {/if}
                {#if loading && !experts.length}
                    <p class="mgr-muted">{t($locale, 'rooms.loading')}</p>
                {:else if filteredExperts.length === 0}
                    <p class="mgr-muted">{t($locale, 'rooms.noExperts')}</p>
                {:else}
                    <ul class="entity-list">
                        {#each filteredExperts as exp (exp.id)}
                            <li class="entity-card" class:selected={editingExpertId === exp.id}>
                                <div class="entity-head">
                                    <span class="starter-avatar" aria-hidden="true">
                                        {(exp.name.trim() || 'E').slice(0, 1).toUpperCase()}
                                    </span>
                                    <div class="entity-copy">
                                        <strong>@{exp.name}</strong>
                                        <small class="mgr-muted">
                                            {exp.role || 'specialist'}{exp.modelOverride ? ` · ${exp.modelOverride}` : ''}
                                        </small>
                                    </div>
                                </div>
                                {#if exp.description}
                                    <p class="entity-desc">{exp.description}</p>
                                {/if}
                                <div class="member-chips">
                                    {#if exp.enabled === false}
                                        <span class="member-chip">{t($locale, 'rooms.inactive')}</span>
                                    {:else if exp.subagentCallable !== false}
                                        <span class="attached-pill">{t($locale, 'rooms.subagentBadge')}</span>
                                    {/if}
                                    {#if exp.executionBackend && exp.executionBackend !== 'nola'}
                                        <span class="attached-pill">{formatExecutionBackend(exp.executionBackend)}</span>
                                    {/if}
                                    {#if exp.defaultWorkspaceMode === 'worktree'}
                                        <span class="member-chip">{t($locale, 'rooms.workspaceModeWorktree')}</span>
                                    {/if}
                                    {#if exp.allowedTools?.length}
                                        {#each exp.allowedTools as toolId (toolId)}
                                            <span class="member-chip" title={toolId}>{localizedToolName($locale, toolId)}</span>
                                        {/each}
                                    {/if}
                                </div>
                                <div class="entity-actions">
                                    <button type="button" class="compact-btn" onclick={() => void editExpert(exp)}>
                                        {t($locale, 'chatInspector.edit')}
                                    </button>
                                    <button
                                        type="button"
                                        class="compact-btn danger"
                                        disabled={saving}
                                        onclick={() => void removeExpert(exp)}
                                    >
                                        {t($locale, 'chatInspector.deleteExpert')}
                                    </button>
                                </div>
                            </li>
                        {/each}
                    </ul>
                {/if}
            </section>

            <form
                class="mgr-form-col"
                onsubmit={e => {
                    e.preventDefault();
                    void saveExpert();
                }}
            >
                <h3>{editingExpertId ? t($locale, 'rooms.saveAgent') : t($locale, 'rooms.createAgent')}</h3>
                <div class="live-preview-banner">
                    <span class="preview-avatar" aria-hidden="true">
                        {(expertName.trim() || 'E').slice(0, 1).toUpperCase()}
                    </span>
                    <div class="preview-copy">
                        <strong>@{expertName.trim() || t($locale, 'rooms.createAgent')}</strong>
                        <small>{expertDescription.trim() || (expertRole || 'specialist')}</small>
                    </div>
                </div>
                {#if roleTemplates.length}
                    <label class="field">
                        <span>{t($locale, 'rooms.promptTemplate')}</span>
                        <select value={selectedTemplateId} disabled={saving} onchange={e => void handleTemplateSelectChange(e.currentTarget.value)}>
                            <option value="">{t($locale, 'rooms.defaultPromptTemplate')}</option>
                            {#each roleTemplates as tpl (tpl.id)}
                                <option value={tpl.id}>{tpl.name}</option>
                            {/each}
                        </select>
                    </label>
                {/if}
                <label class="field">
                    <span>{t($locale, 'rooms.agentName')}</span>
                    <input type="text" bind:value={expertName} required maxlength="80" disabled={saving} />
                </label>
                <label class="field">
                    <span>{t($locale, 'rooms.agentDescription')}</span>
                    <input type="text" bind:value={expertDescription} maxlength="240" disabled={saving} />
                </label>
                <label class="field">
                    <span>{t($locale, 'rooms.model')}</span>
                    <select bind:value={expertModel} disabled={saving} onchange={() => (expertEffort = '')}>
                        {#if expertModel && !models.some(model => model.id === expertModel)}<option value={expertModel}>{expertModel}</option>{/if}
                        <option value="">{t($locale, 'rooms.useConversationModel')}</option>
                        {#each models as m (m.id)}
                            <option value={m.id}>{m.displayName}</option>
                        {/each}
                    </select>
                </label>
                {#if effortOptions.length || expertEffort || editingExpert?.defaults?.expertReasoningEffort}
                    <label class="field">
                        <span>{t($locale, 'chatSession.reasoning')}</span>
                        <select bind:value={expertEffort} disabled={saving}>
                            <option value="">{t($locale, 'chatSession.inherit')}</option>
                            {#each [...new Set([...effortOptions, ...(expertEffort ? [expertEffort] : [])])] as effort (effort)}
                                <option value={effort}>{['none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max'].includes(effort) ? t($locale, `chatSession.${effort}`) : effort}</option>
                            {/each}
                        </select>
                    </label>
                {/if}
                <label class="field">
                    <span>{t($locale, 'rooms.executionBackend')}</span>
                    <select bind:value={expertExecutionBackend} disabled={saving}>
                        <option value="">{t($locale, 'rooms.executionBackendNola')}</option>
                        <option value="codex">Codex CLI</option>
                        <option value="claude_code">Claude Code</option>
                        <option value="antigravity">Antigravity</option>
                        <option value="opencode">OpenCode</option>
                    </select>
                </label>
                <label class="field">
                    <span>{t($locale, 'rooms.workspaceMode')}</span>
                    <select bind:value={expertWorkspaceMode} disabled={saving}>
                        <option value="">{t($locale, 'rooms.workspaceModeInherit')}</option>
                        <option value="worktree">{t($locale, 'rooms.workspaceModeWorktree')}</option>
                    </select>
                </label>
                <label class="field">
                    <span>{t($locale, 'rooms.verifyCmd')}</span>
                    <input
                        type="text"
                        bind:value={expertVerifyCmd}
                        placeholder={t($locale, 'rooms.verifyCmdPlaceholder')}
                        maxlength="240"
                        disabled={saving}
                    />
                </label>
                <label class="field">
                    <span>{t($locale, 'rooms.rolePrompt')}</span>
                    <textarea rows="5" bind:value={expertPrompt} disabled={saving}></textarea>
                </label>
                <div class="field">
                    <div class="tool-suite-head">
                        <span>{expertTools.length ? t($locale, 'rooms.toolSuiteCount', { count: expertTools.length }) : t($locale, 'rooms.toolSuiteDefaults')}</span>
                        {#if expertTools.length}
                            <button type="button" class="link-btn" onclick={() => (expertTools = [])} disabled={saving}>
                                {t($locale, 'rooms.resetToAll')}
                            </button>
                        {/if}
                    </div>
                    <div class="tool-suite-grid">
                        {#each availableToolOptions as toolId (toolId)}
                            {@const active = expertTools.includes(toolId)}
                            <button
                                type="button"
                                class="tool-chip"
                                class:selected={active}
                                aria-pressed={active}
                                title={toolId}
                                disabled={saving}
                                onclick={() => toggleExpertTool(toolId)}
                            >
                                {#if active}
                                    <svg class="chip-check-icon" viewBox="0 0 24 24" aria-hidden="true"><polyline points="20 6 9 17 4 12" /></svg>
                                {/if}
                                {localizedToolName($locale, toolId)}
                            </button>
                        {/each}
                    </div>
                </div>
                <label class="subagent-toggle">
                    <input type="checkbox" bind:checked={expertSubagentCallable} disabled={saving} />
                    <span>{t($locale, 'rooms.subagentCallable')} (<code>delegate_expert</code> / <code>spawn_agent</code>)</span>
                </label>
                {#if expertSaveError}<p class="mgr-error" role="alert">{expertSaveError}</p>{/if}
                <div class="form-actions">
                    <button type="submit" class="primary compact-btn" disabled={saving || !expertName.trim()}>
                        {saving ? t($locale, 'rooms.saving') : t($locale, 'rooms.saveAgent')}
                    </button>
                    {#if editingExpertId}
                        <button type="button" class="compact-btn" onclick={async () => { if (await confirmDiscardForm()) resetExpertForm(); }} disabled={saving}>
                            {t($locale, 'shell.cancel')}
                        </button>
                    {/if}
                </div>
            </form>
        </div>
{/snippet}

<ConfirmationDialog bind:this={confirmation} />

{#if standalone}
    <div class="mgr-standalone">{@render managerContent()}</div>
{:else}
    <dialog
        bind:this={dialog}
        use:dialogBackdropDismiss={() => { if (!saving) void requestClose(); }}
        class="expert-room-dialog"
        aria-label={t($locale, 'rooms.manageExperts')}
        oncancel={e => {
            e.preventDefault();
            if (!saving) void requestClose();
        }}
    >
        {@render managerContent()}
    </dialog>
{/if}

<style>
    .expert-room-dialog {
        box-sizing: border-box;
        width: min(860px, calc(100vw - 32px));
        max-height: min(86dvh, 780px);
        padding: 20px;
        border: 1px solid var(--glass-rim);
        border-radius: var(--radius-card);
        background: var(--dialog-bg, var(--surface));
        color: var(--content);
        box-shadow: var(--dialog-shadow);
        overflow: hidden;
    }
    .expert-room-dialog[open] {
        display: flex;
        flex-direction: column;
        gap: 12px;
    }
    .expert-room-dialog::backdrop {
        background: rgb(0 0 0 / 0.48);
        backdrop-filter: blur(6px);
        -webkit-backdrop-filter: blur(6px);
    }
    .mgr-standalone {
        max-width: 980px;
        margin: 0 auto;
        padding: 20px;
        display: flex;
        flex-direction: column;
        gap: 14px;
    }
    .mgr-header {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        justify-content: space-between;
        gap: 10px;
        padding-bottom: 10px;
        border-bottom: 1px solid var(--border);
    }
    .mgr-title-group {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        gap: 12px;
    }
    .mgr-title-group h2 {
        margin: 0;
        font-size: 16px;
    }
    .mgr-count-badge {
        padding: 2px 10px;
        border: 1px solid var(--glass-rim);
        border-radius: 999px;
        background: var(--canvas);
        color: var(--muted);
        font-size: 12px;
        font-weight: 500;
    }
    .mgr-header-actions {
        display: flex;
        align-items: center;
        gap: 6px;
    }
    .icon-close-btn {
        display: grid;
        place-items: center;
        width: 34px;
        height: 34px;
        padding: 0;
        border: 1px solid transparent;
        border-radius: 999px;
        background: transparent;
        color: var(--muted);
        cursor: pointer;
    }
    .mgr-grid {
        display: grid;
        grid-template-columns: minmax(0, 1fr) minmax(260px, 340px);
        gap: 16px;
        min-height: 0;
        overflow: auto;
    }
    .mgr-list-col,
    .mgr-form-col {
        display: flex;
        flex-direction: column;
        gap: 10px;
        min-width: 0;
    }
    .mgr-form-col {
        padding: 16px;
        border: 1px solid var(--glass-rim);
        border-radius: var(--radius-card);
        background: var(--canvas);
    }
    .mgr-form-col h3 {
        margin: 0;
        font-size: 13px;
    }
    .field {
        display: flex;
        flex-direction: column;
        gap: 4px;
        font-size: 12px;
    }
    .field span {
        font-weight: 600;
        color: var(--muted);
    }
    .field input,
    .field select,
    .field textarea {
        width: 100%;
        padding: 8px 12px;
        border: 1px solid var(--input-border);
        border-radius: var(--radius-control);
        background: var(--input-bg);
        color: var(--content);
        font-size: 12px;
    }
    .entity-list {
        list-style: none;
        margin: 0;
        padding: 0;
        display: flex;
        flex-direction: column;
        gap: 10px;
    }
    .entity-card {
        display: flex;
        flex-direction: column;
        gap: 8px;
        padding: 14px 16px;
        border: 1px solid var(--glass-rim);
        border-radius: var(--radius-card);
        background: var(--canvas);
    }
    .entity-card.selected {
        border-color: var(--primary);
    }
    .entity-head {
        display: flex;
        align-items: center;
        gap: 8px;
    }
    .entity-copy {
        display: flex;
        flex-direction: column;
        min-width: 0;
    }
    .entity-desc {
        margin: 0;
        font-size: 12px;
        color: var(--muted);
    }
    .entity-actions,
    .form-actions {
        display: flex;
        flex-wrap: wrap;
        gap: 6px;
    }
    .member-chips {
        display: flex;
        flex-wrap: wrap;
        gap: 4px;
    }
    .member-chip {
        padding: 2px 8px;
        border-radius: 999px;
        border: 1px solid var(--chip-accent, var(--border));
        font-size: 11px;
    }
    .attached-pill {
        padding: 2px 8px;
        border-radius: 999px;
        background: var(--accent-subtle);
        color: var(--content);
        font-size: 11px;
        font-weight: 600;
    }
    .compact-btn {
        min-height: 30px;
        min-width: 0;
        padding: 4px 12px;
        font-size: 12px;
        border-radius: 999px;
    }
    .mgr-muted {
        margin: 0;
        font-size: 12px;
        color: var(--muted);
    }
    .mgr-notice {
        margin: 0;
        padding: 10px 12px;
        border: 1px solid var(--glass-rim);
        border-radius: 14px;
        background: var(--canvas);
        font-size: 12px;
    }
    .mgr-error {
        margin: 0;
        padding: 10px 12px;
        border: 1px solid var(--danger-border);
        background: var(--danger-bg);
        border-radius: 14px;
        color: var(--danger);
        font-size: 12px;
    }
    .starter-rail {
        display: flex;
        flex-shrink: 0;
        gap: 8px;
        overflow-x: auto;
        padding-bottom: 4px;
        margin-bottom: 10px;
    }
    .starter-card {
        flex: 0 0 180px;
        display: flex;
        align-items: flex-start;
        gap: 8px;
        text-align: left;
        padding: 12px 14px;
        border-radius: 16px;
        border: 1px solid var(--glass-rim);
        background: var(--surface);
        color: var(--content);
        cursor: pointer;
    }
    .starter-card:hover {
        border-color: var(--action);
    }
    .starter-avatar {
        width: 26px;
        height: 26px;
        flex-shrink: 0;
        border-radius: 999px;
        display: inline-flex;
        align-items: center;
        justify-content: center;
        font-size: 12px;
        font-weight: 600;
        background: var(--accent-subtle);
        color: var(--content);
    }
    .starter-copy {
        display: flex;
        flex-direction: column;
        gap: 2px;
        min-width: 0;
    }
    .starter-copy strong {
        font-size: 12px;
        white-space: nowrap;
        overflow: hidden;
        text-overflow: ellipsis;
    }
    .starter-copy small {
        font-size: 11px;
        color: var(--muted);
        display: -webkit-box;
        -webkit-line-clamp: 2;
        line-clamp: 2;
        -webkit-box-orient: vertical;
        overflow: hidden;
    }
    .mgr-search {
        width: 100%;
        margin-bottom: 8px;
        padding: 8px 14px;
        border-radius: 999px;
        border: 1px solid var(--glass-rim);
        background: var(--surface);
        color: var(--content);
        font-size: 12px;
    }
    .live-preview-banner {
        display: flex;
        align-items: center;
        gap: 10px;
        padding: 12px 14px;
        border-radius: 16px;
        border: 1px solid var(--glass-rim);
        background: var(--accent-subtle, var(--surface));
    }
    .preview-avatar {
        width: 34px;
        height: 34px;
        border-radius: 999px;
        display: inline-flex;
        align-items: center;
        justify-content: center;
        font-weight: 600;
        font-size: 14px;
        background: var(--surface);
        border: 1px solid var(--glass-rim);
        color: var(--content);
        flex-shrink: 0;
    }
    .preview-copy {
        display: flex;
        flex-direction: column;
        min-width: 0;
    }
    .preview-copy strong {
        font-size: 13px;
        white-space: nowrap;
        overflow: hidden;
        text-overflow: ellipsis;
    }
    .preview-copy small {
        font-size: 11px;
        color: var(--muted);
        white-space: nowrap;
        overflow: hidden;
        text-overflow: ellipsis;
    }
    .tool-suite-head {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 8px;
    }
    .link-btn {
        background: none;
        border: none;
        padding: 0;
        font-size: 11px;
        color: var(--accent);
        cursor: pointer;
    }
    .tool-suite-grid {
        display: flex;
        flex-wrap: wrap;
        gap: 6px;
    }
    .tool-chip {
        display: inline-flex;
        align-items: center;
        gap: 5px;
        padding: 5px 12px;
        border-radius: 999px;
        border: 1px solid var(--choice-border);
        background: var(--choice-bg);
        color: var(--content);
        font-size: 11.5px;
        cursor: pointer;
    }
    .chip-check-icon {
        width: 12px;
        height: 12px;
        flex: none;
        fill: none;
        stroke: currentColor;
        stroke-width: 1.75;
        stroke-linecap: round;
        stroke-linejoin: round;
    }
    .tool-chip:hover:not(:disabled) {
        background: var(--choice-hover-bg);
        border-color: var(--choice-hover-border);
    }
    .tool-chip.selected {
        background: var(--primary-bg);
        border-color: var(--primary-border);
        color: var(--on-primary);
        font-weight: 600;
    }
    .subagent-toggle {
        display: flex;
        align-items: center;
        gap: 8px;
        font-size: 12px;
        color: var(--content);
        cursor: pointer;
    }
    @media (max-width: 720px) {
        .mgr-grid {
            grid-template-columns: minmax(0, 1fr);
        }
    }
</style>
