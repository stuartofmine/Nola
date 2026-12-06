<script lang="ts">
    import { workspacePageApi, workspaceDialog } from '../lib/workspacePageLocation';
    const api = workspacePageApi(unscopedApi);
    const ownDialog = workspaceDialog();
    import { workspaceUnloadScope } from '../lib/workspacePageLocation';
    const acceptsWorkspaceUnload = workspaceUnloadScope();
    import { onMount } from 'svelte';
    import { api as unscopedApi, ApiError, errorMessage } from '../lib/api';
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    import { isImeComposingKeyEvent } from '../lib/ime';
    import { locale, t } from '../lib/i18n';
    import {
        agentAccessSnapshot,
        agentAccessReceipt,
        agentAccessDraft,
        agentAccessDirty,
        agentAccessPatch,
        parseDirectoryLines,
        permissionProfiles,
        knownPermissionProfile,
        requiresAllowAllConfirmation,
    } from '../lib/agentAccessSettings';
    import type { AgentAccessSnapshot, AgentAccessDraft } from '../lib/agentAccessSettings';
    import { listV2WorkspaceDirectories, type V2WorkspaceDirectoryListing } from '../lib/v2Chat';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    import type { ConfirmationHandle } from '../lib/confirmation';

    let confirmation: ConfirmationHandle;
    let snapshot = $state<AgentAccessSnapshot>();
    let draft = $state<AgentAccessDraft>();
    let loading = $state(false);
    let saving = $state(false);
    let uncertain = $state(false);
    let errorKey = $state('');
    let errorDetail = $state('');
    let notice = $state('');
    let pendingConfirmation = $state(false);
    let newRootDir = $state('');
    let newRootCompositionEndMs = 0;
    let controller: AbortController | undefined;
    let disposed = false;

    // Directory browser modal state
    let pickerDialog = $state<HTMLDialogElement>();
    let pickerTarget = $state<'default' | 'shared_root' | null>(null);
    let pickerListing = $state<V2WorkspaceDirectoryListing | null>(null);
    let pickerLoading = $state(false);
    let pickerError = $state('');

    const dirty = $derived(!!snapshot && !!draft && agentAccessDirty(snapshot, draft));
    const busy = $derived(loading || saving || pendingConfirmation);
    const sharedRootList = $derived(draft ? parseDirectoryLines(draft.allowedDirs) : []);
    const isUsingSandboxDefault = $derived(
        Boolean(draft && !draft.defaultWorkspaceDir.trim()),
    );

    function setSharedRootList(next: string[]) {
        if (!draft) return;
        draft.allowedDirs = parseDirectoryLines(next.join('\n')).join('\n');
    }

    function addSharedRoot(path: string) {
        const trimmed = path.trim();
        if (!draft || !trimmed) return;
        const current = parseDirectoryLines(draft.allowedDirs);
        if (!current.includes(trimmed)) {
            setSharedRootList([...current, trimmed]);
        }
        newRootDir = '';
    }

    function removeSharedRoot(path: string) {
        if (!draft) return;
        const current = parseDirectoryLines(draft.allowedDirs);
        setSharedRootList(current.filter(item => item !== path));
    }

    async function loadDirectoryPicker(path?: string | null) {
        pickerLoading = true;
        pickerError = '';
        try {
            pickerListing = await listV2WorkspaceDirectories(path);
        } catch (cause) {
            pickerError = errorMessage(cause);
        } finally {
            pickerLoading = false;
        }
    }

    function openDirectoryPicker(target: 'default' | 'shared_root') {
        pickerTarget = target;
        const initialPath =
            target === 'default' && draft?.defaultWorkspaceDir.trim()
                ? draft.defaultWorkspaceDir.trim()
                : null;
        void loadDirectoryPicker(initialPath);
    }

    function closeDirectoryPicker() {
        pickerTarget = null;
        pickerError = '';
        if (pickerDialog?.open) pickerDialog.close();
    }

    $effect(() => {
        const dlg = pickerDialog;
        if (!dlg) return;
        if (pickerTarget !== null && !dlg.open) {
            dlg.showModal();
        } else if (pickerTarget === null && dlg.open) {
            dlg.close();
        }
    });

    function applyPickedDirectory(selectedPath: string) {
        const trimmed = selectedPath.trim();
        if (!draft || !trimmed) return;
        if (pickerTarget === 'default') {
            draft.defaultWorkspaceDir = trimmed;
        } else if (pickerTarget === 'shared_root') {
            addSharedRoot(trimmed);
        }
        closeDirectoryPicker();
    }

    async function load() {
        if (busy) return;
        if (dirty || uncertain) {
            pendingConfirmation = true;
            const accepted = await confirmation.ask({
                title: t($locale, 'agentAccess.reloadTitle'),
                description: t($locale, 'agentAccess.reloadBody'),
                confirmLabel: t($locale, 'agentAccess.reloadConfirm'),
                destructive: true,
            });
            pendingConfirmation = false;
            if (!accepted || disposed) return;
        }
        controller?.abort();
        const request = new AbortController();
        controller = request;
        loading = true;
        errorKey = '';
        errorDetail = '';
        notice = '';
        try {
            const next = agentAccessSnapshot(await api('/api/agent/settings', { signal: request.signal }));
            if (disposed || request.signal.aborted || controller !== request) return;
            snapshot = next;
            draft = agentAccessDraft(next);
            uncertain = false;
        } catch {
            if (!disposed && !request.signal.aborted) errorKey = 'agentAccess.loadFailed';
        } finally {
            if (controller === request) loading = false;
        }
    }

    async function save(event: SubmitEvent) {
        event.preventDefault();
        if (busy || !snapshot || !draft || !dirty || !knownPermissionProfile(draft.permissionProfile)) return;
        // Capture the exact draft being approved; fields stay locked during confirmation.
        const baseline = snapshot;
        const submitted = { ...draft };
        if (requiresAllowAllConfirmation(baseline, submitted)) {
            pendingConfirmation = true;
            const accepted = await confirmation.ask({
                title: t($locale, 'agentAccess.allowAllTitle'),
                description: t($locale, 'agentAccess.allowAllBody'),
                confirmLabel: t($locale, 'agentAccess.allowAllConfirm'),
                destructive: true,
            });
            pendingConfirmation = false;
            if (!accepted || disposed || snapshot !== baseline) return;
        }
        saving = true;
        errorKey = '';
        errorDetail = '';
        notice = '';
        const patch = agentAccessPatch(baseline, submitted);
        try {
            const next = agentAccessReceipt(
                await api('/api/agent/settings', {
                    method: 'POST',
                    body: JSON.stringify(patch),
                }),
                patch,
            );
            if (disposed) return;
            snapshot = next;
            draft = agentAccessDraft(next);
            uncertain = false;
            notice = 'agentAccess.saved';
        } catch (cause) {
            if (!disposed) {
                if (cause instanceof ApiError && cause.status >= 400 && cause.status < 500 && cause.message.trim()) {
                    // Explicit backend validation rejection: keep form editable and surface the exact message.
                    uncertain = false;
                    errorKey = '';
                    errorDetail = cause.message.trim();
                } else {
                    uncertain = true;
                    errorKey = 'agentAccess.saveFailed';
                    errorDetail = cause instanceof ApiError && cause.message.trim() ? cause.message.trim() : '';
                }
            }
        } finally {
            saving = false;
        }
    }

    function beforeUnload(event: BeforeUnloadEvent) {
        if (!acceptsWorkspaceUnload(event)) return;
        if (dirty || saving || uncertain) {
            event.preventDefault();
            event.returnValue = '';
        }
    }

    onMount(() => {
        void load();
        return () => {
            disposed = true;
            controller?.abort();
        };
    });
</script>

<svelte:window onbeforeunload={beforeUnload} />
<ConfirmationDialog bind:this={confirmation} />
<section class="card agent-access" id="agent" aria-labelledby="agent-access-title" aria-busy={busy}>
    <header>
        <h2 id="agent-access-title">{t($locale, 'agentAccess.title')}</h2>
        <p class="muted">{t($locale, 'agentAccess.scope')}</p>
    </header>
    {#if loading}<p role="status">{t($locale, 'agentAccess.loading')}</p>{/if}
    {#if errorDetail || errorKey}
        <p class="notice error" role="alert">
            {#if errorKey && errorDetail}
                {t($locale, errorKey)} ({errorDetail})
            {:else if errorDetail}
                {errorDetail}
            {:else}
                {t($locale, errorKey)}
            {/if}
        </p>
    {/if}
    {#if notice}<p role="status">{t($locale, notice)}</p>{/if}
    {#if draft}
        <form onsubmit={save}>
            <fieldset disabled={busy}>
                <label>
                    {t($locale, 'agentAccess.profile')}
                    <select bind:value={draft.permissionProfile} aria-describedby="agent-access-profile-description">
                        {#if !knownPermissionProfile(draft.permissionProfile)}
                            <option value={draft.permissionProfile}>
                                {t($locale, 'agentAccess.unknownValue', { mode: draft.permissionProfile })}
                            </option>
                        {/if}
                        {#each permissionProfiles as profile}
                            <option value={profile}>{t($locale, `agentAccess.profile.${profile}`)}</option>
                        {/each}
                    </select>
                </label>
                <p id="agent-access-profile-description" class="muted" aria-live="polite">
                    {t($locale, knownPermissionProfile(draft.permissionProfile) ? `agentAccess.detail.${draft.permissionProfile}` : 'agentAccess.unknownProfile')}
                </p>
                <label>
                    {t($locale, 'agentAccess.prompt')}
                    <textarea rows="5" bind:value={draft.customSystemPrompt}></textarea>
                </label>
                <h3>{t($locale, 'agentAccess.devTools')}</h3>
                <label class="toggle">
                    <input type="checkbox" role="switch" bind:checked={draft.enableLocalDevTools} />
                    {t($locale, 'agentAccess.enableDevTools')}
                </label>
                <p class="muted">{t($locale, 'agentAccess.devHint')}</p>

                <div class="field-group">
                    <div class="field-label-row">
                        <label for="agent-default-workspace-dir">{t($locale, 'agentAccess.defaultWorkspaceDir')}</label>
                        {#if isUsingSandboxDefault}
                            <span class="sandbox-badge">{t($locale, 'chatWorkspace.sandboxBadge')}</span>
                        {/if}
                    </div>
                    <div class="dir-input-row">
                        <input
                            id="agent-default-workspace-dir"
                            type="text"
                            bind:value={draft.defaultWorkspaceDir}
                            placeholder={t($locale, 'agentAccess.defaultWorkspacePlaceholder')}
                            spellcheck="false"
                        />
                        <button
                            type="button"
                            class="dir-action-btn"
                            onclick={() => openDirectoryPicker('default')}
                        >
                            {t($locale, 'agentAccess.browseDirs')}
                        </button>
                        <button
                            type="button"
                            class="dir-action-btn"
                            disabled={isUsingSandboxDefault}
                            onclick={() => {
                                if (draft) draft.defaultWorkspaceDir = '';
                            }}
                        >
                            {t($locale, 'agentAccess.useSandboxDefault')}
                        </button>
                    </div>
                </div>

                <div class="field-group">
                    <label for="agent-new-shared-root">{t($locale, 'agentAccess.sharedRootsLabel')}</label>
                    {#if sharedRootList.length > 0}
                        <ul class="dir-chip-list" aria-label={t($locale, 'agentAccess.sharedRootsLabel')}>
                            {#each sharedRootList as rootPath (rootPath)}
                                <li class="dir-chip-row">
                                    <code class="dir-chip-path">{rootPath}</code>
                                    <button
                                        type="button"
                                        class="dir-chip-remove"
                                        aria-label={t($locale, 'agentAccess.removeDirectory', { path: rootPath })}
                                        title={t($locale, 'agentAccess.removeDirectory', { path: rootPath })}
                                        onclick={() => removeSharedRoot(rootPath)}
                                    >×</button>
                                </li>
                            {/each}
                        </ul>
                    {:else}
                        <p class="muted dir-empty-hint">{t($locale, 'agentAccess.sharedRootsEmpty')}</p>
                    {/if}
                    <div class="dir-input-row">
                        <input
                            id="agent-new-shared-root"
                            type="text"
                            bind:value={newRootDir}
                            placeholder={t($locale, 'agentAccess.addDirectoryPlaceholder')}
                            spellcheck="false"
                            oncompositionend={() => (newRootCompositionEndMs = Date.now())}
                            onkeydown={e => {
                                if (e.key === 'Enter') {
                                    if (isImeComposingKeyEvent(e, newRootCompositionEndMs)) {
                                        e.preventDefault();
                                        return;
                                    }
                                    e.preventDefault();
                                    addSharedRoot(newRootDir);
                                }
                            }}
                        />
                        <button
                            type="button"
                            class="dir-action-btn"
                            disabled={!newRootDir.trim()}
                            onclick={() => addSharedRoot(newRootDir)}
                        >
                            {t($locale, 'agentAccess.addDirectory')}
                        </button>
                        <button
                            type="button"
                            class="dir-action-btn"
                            onclick={() => openDirectoryPicker('shared_root')}
                        >
                            {t($locale, 'agentAccess.browseDirs')}
                        </button>
                    </div>
                    <p class="muted">{t($locale, 'agentAccess.directoriesHint')}</p>
                </div>

                <label>
                    {t($locale, 'agentAccess.prefixes')}
                    <textarea rows="3" bind:value={draft.bashPrefixes} spellcheck="false"></textarea>
                </label>
                <p class="muted">{t($locale, 'agentAccess.prefixHint')}</p>
            </fieldset>
            <div class="actions">
                <button type="button" disabled={busy} onclick={load}>{t($locale, 'agentAccess.reload')}</button>
                <button
                    class="primary"
                    disabled={busy || !dirty || !knownPermissionProfile(draft.permissionProfile)}
                >
                    {t($locale, saving ? 'agentAccess.saving' : 'agentAccess.save')}
                </button>
            </div>
        </form>
    {:else if !loading}
        <button disabled={busy} onclick={load}>{t($locale, 'agentAccess.reload')}</button>
    {/if}
</section>

<dialog
    bind:this={pickerDialog}
    use:ownDialog
    use:dialogBackdropDismiss={closeDirectoryPicker}
    class="dir-picker-dialog"
    aria-label={t($locale, 'agentAccess.browseModalTitle')}
    oncancel={e => {
        e.preventDefault();
        closeDirectoryPicker();
    }}
    onclose={() => {
        pickerTarget = null;
        pickerError = '';
    }}
>
    {#if pickerTarget !== null}
        <div class="dir-picker-modal">
            <header class="dir-picker-header">
                <h3>{t($locale, 'agentAccess.browseModalTitle')}</h3>
                <button type="button" class="dir-action-btn" onclick={closeDirectoryPicker}>
                    {t($locale, 'chatWorkspace.close')}
                </button>
            </header>
            {#if pickerError}
                <p class="notice error" role="alert">{pickerError}</p>
            {/if}
            {#if pickerListing}
                <div class="dir-picker-path">
                    <code>{pickerListing.path ?? pickerListing.defaultWorkspaceDir}</code>
                </div>
                <div class="dir-picker-nav">
                    <button
                        type="button"
                        class="dir-action-btn"
                        disabled={pickerLoading}
                        onclick={() => void loadDirectoryPicker(null)}
                    >
                        {t($locale, 'chatWorkspace.sharedRoots')}
                    </button>
                    {#if pickerListing.parent}
                        <button
                            type="button"
                            class="dir-action-btn"
                            disabled={pickerLoading}
                            onclick={() => void loadDirectoryPicker(pickerListing?.parent)}
                        >
                            ↑ {t($locale, 'chatWorkspace.parentDir')}
                        </button>
                    {/if}
                    {#if pickerListing.path}
                        <button
                            type="button"
                            class="primary"
                            onclick={() => pickerListing?.path && applyPickedDirectory(pickerListing.path)}
                        >
                            {t($locale, 'agentAccess.selectDirectory')}
                        </button>
                    {/if}
                </div>
                <div class="dir-picker-list">
                    {#if pickerListing.entries.length === 0}
                        <p class="muted">{t($locale, 'chatWorkspace.emptyDirs')}</p>
                    {:else}
                        {#each pickerListing.entries as entry (entry.path)}
                            <div class="dir-picker-row-wrap">
                                <button
                                    type="button"
                                    class="dir-picker-row"
                                    disabled={pickerLoading}
                                    onclick={() => void loadDirectoryPicker(entry.path)}
                                >
                                    <span class="dir-entry-label"><svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" /></svg>{entry.name}</span>
                                    <span class="muted dir-picker-row-path">{entry.path}</span>
                                </button>
                                <button
                                    type="button"
                                    class="dir-action-btn"
                                    onclick={() => applyPickedDirectory(entry.path)}
                                >
                                    {t($locale, 'agentAccess.selectDirectory')}
                                </button>
                            </div>
                        {/each}
                    {/if}
                </div>
            {:else if pickerLoading}
                <p class="muted">…</p>
            {/if}
        </div>
    {/if}
</dialog>

<style>
    .agent-access, form, fieldset { display: grid; gap: 16px; min-width: 0; }
    fieldset { border: 0; margin: 0; padding: 0; }
    h2, h3, p { margin: 0; }
    header { display: grid; gap: 8px; }
    textarea { width: 100%; min-height: 80px; resize: vertical; padding: 10px 12px; border-radius: var(--radius-control); border: 1px solid var(--input-border); background: var(--input-bg); color: inherit; font: inherit; }
    .toggle { display: flex; align-items: center; gap: 8px; }
    .toggle input { width: auto; }
    .field-group { display: grid; gap: 8px; min-width: 0; }
    .field-label-row { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
    .sandbox-badge {
        padding: 2px 10px;
        border-radius: 999px;
        font-size: 0.75rem;
        font-weight: 550;
        background: color-mix(in srgb, var(--warning) 14%, transparent);
        border: 1px solid color-mix(in srgb, var(--warning) 28%, transparent);
        color: var(--warning);
    }
    .dir-input-row {
        display: flex;
        align-items: center;
        gap: 8px;
        flex-wrap: wrap;
    }
    .dir-input-row input {
        flex: 1 1 240px;
        min-width: 0;
    }
    .dir-action-btn {
        flex: 0 0 auto;
        white-space: nowrap;
        border-radius: 999px;
    }
    .dir-chip-list {
        list-style: none;
        margin: 0;
        padding: 0;
        display: grid;
        gap: 8px;
    }
    .dir-chip-row {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 10px;
        padding: 10px 14px;
        border-radius: 14px;
        border: 1px solid var(--glass-rim);
        background: var(--panel);
        min-width: 0;
    }
    .dir-chip-path {
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        font-size: 0.85rem;
    }
    .dir-chip-remove {
        flex: none;
        min-width: 28px;
        min-height: 28px;
        padding: 0 6px;
        border-radius: 999px;
        border: 1px solid transparent;
        background: transparent;
        color: var(--muted);
        cursor: pointer;
        font-size: 1rem;
        line-height: 1;
    }
    .dir-chip-remove:hover:not(:disabled) {
        color: var(--danger);
        background: color-mix(in srgb, var(--danger) 12%, transparent);
    }
    .dir-empty-hint {
        font-size: 0.85rem;
    }
    .dir-picker-dialog {
        width: min(560px, calc(100vw - 32px));
        max-height: 78vh;
        padding: 20px;
        border-radius: var(--radius-card);
        background: var(--dialog-bg, var(--surface));
        border: 1px solid var(--glass-rim);
        box-shadow: var(--dialog-shadow);
        color: var(--content);
        overflow-y: auto;
    }
    .dir-picker-modal {
        display: grid;
        gap: 14px;
    }
    .dir-picker-header {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 12px;
    }
    .dir-picker-header h3 { margin: 0; font-size: 1rem; }
    .dir-picker-path {
        padding: 10px 12px;
        border-radius: var(--radius-control);
        border: 1px solid var(--glass-rim);
        background: var(--panel);
        overflow-x: auto;
        font-size: 0.82rem;
    }
    .dir-picker-nav {
        display: flex;
        flex-wrap: wrap;
        gap: 8px;
    }
    .dir-picker-list {
        display: grid;
        gap: 6px;
        max-height: 280px;
        overflow-y: auto;
    }
    .dir-picker-row-wrap {
        display: flex;
        align-items: center;
        gap: 8px;
    }
    .dir-picker-row {
        flex: 1;
        min-width: 0;
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 10px;
        padding: 10px 12px;
        border-radius: var(--radius-control);
        border: 1px solid var(--glass-rim);
        background: transparent;
        color: inherit;
        text-align: left;
        cursor: pointer;
    }
    .dir-picker-row:hover {
        background: var(--panel);
    }
    .dir-picker-row-path {
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        font-size: 0.78rem;
    }
    .dir-entry-label {
        display: inline-flex;
        align-items: center;
        gap: 6px;
        min-width: 0;
    }
    .dir-entry-label svg {
        flex-shrink: 0;
        color: var(--muted);
    }
</style>
