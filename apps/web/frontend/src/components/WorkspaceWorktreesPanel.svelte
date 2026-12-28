<script lang="ts">
    import { onDestroy, untrack } from 'svelte';
    import { isAbortError } from '../lib/api';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import { locale, t } from '../lib/i18n';
    import { workspaceErrorKey } from '../lib/workspaceReview';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    import {
        createV2WorkspaceWorktree,
        integrateV2WorkspaceWorktree,
        listV2WorkspaceWorktrees,
        removeV2WorkspaceWorktree,
        updateV2ConversationWorkspace,
        type V2GitWorktree,
    } from '../lib/v2Chat';

    let {
        conversationId, root, active = true, compact = false, refreshToken = 0, onchanged,
    }: {
        conversationId: string;
        root: string;
        active?: boolean;
        compact?: boolean;
        refreshToken?: number;
        onchanged?: () => void;
    } = $props();

    let worktrees = $state.raw<V2GitWorktree[]>([]);
    let isRepository = $state<boolean | null>(null);
    let loading = $state(false);
    let busy = $state(false);
    let expanded = $state(false);
    let branchDraft = $state('');
    let pathDraft = $state('');
    let baseDraft = $state('');
    let notice = $state('');
    let error = $state('');
    let confirmation: ConfirmationHandle;
    let disposed = false;
    let controller: AbortController | undefined;
    let generation = 0;
    const current = $derived(worktrees.find(tree => tree.status === 'current' || tree.path === root));
    const editingDisabled = $derived(busy || loading || !current || !active);
    function apply(items: Awaited<ReturnType<typeof listV2WorkspaceWorktrees>>) {
        worktrees = items.worktrees;
        isRepository = items.isRepository;
    }

    async function load() {
        if (!active || !conversationId || !root || busy) return;
        controller?.abort();
        controller = new AbortController();
        const signal = controller.signal, version = ++generation;
        loading = true;
        error = '';
        try {
            const result = await listV2WorkspaceWorktrees(conversationId, signal);
            if (!disposed && !signal.aborted && version === generation) apply(result);
        } catch (cause) {
            if (disposed || signal.aborted || version !== generation || isAbortError(cause)) return;
            worktrees = [];
            isRepository = null;
            error = workspaceErrorKey(cause, 'chatInspector.worktreeLoadFailed');
        } finally {
            if (!disposed && version === generation) loading = false;
        }
    }

    async function switchWorktree(tree: V2GitWorktree) {
        if (editingDisabled || tree === current || tree.prunable || !conversationId) return;
        const owner = conversationId, folder = root;
        const version = ++generation;
        const valid = () => !disposed && version === generation && owner === conversationId && folder === root;
        busy = true;
        error = notice = '';
        try {
            await updateV2ConversationWorkspace(owner, tree.path);
            if (!valid()) return;
            onchanged?.();
            await load();
        } catch (cause) {
            if (valid() && !isAbortError(cause)) error = workspaceErrorKey(cause, 'chatInspector.worktreeChangeFailed');
        } finally {
            if (valid()) busy = false;
        }
    }

    async function change(action: 'create' | 'integrate' | 'remove', tree?: V2GitWorktree) {
        if (editingDisabled || (action === 'create' && !branchDraft.trim())) return;
        if (tree && (tree.isMain || tree === current || tree.prunable || tree.locked)) return;
        const owner = conversationId, folder = root;
        const version = ++generation;
        const valid = () => !disposed && version === generation && owner === conversationId && folder === root;
        busy = true;
        error = notice = '';
        try {
            if (tree) {
                const remove = action === 'remove';
                const label = t($locale, remove ? 'chatInspector.worktreeRemove' : 'chatInspector.worktreeIntegrate');
                const approved = await confirmation.ask({
                    title: label, confirmLabel: label, destructive: remove,
                    description: t($locale, remove ? 'chatInspector.worktreeRemoveConfirm' : 'chatInspector.worktreeMergeConfirm', {
                        name: tree.branch || tree.head?.slice(0, 8) || tree.path, path: tree.path,
                        target: current?.branch || folder, root: folder,
                    }),
                });
                if (!approved || !valid() || !active) return;
            }
            const result = tree
                ? action === 'remove'
                    ? await removeV2WorkspaceWorktree(owner, folder, tree)
                    : await integrateV2WorkspaceWorktree(owner, folder, tree)
                : await createV2WorkspaceWorktree(owner, folder, {
                      branch: branchDraft, path: pathDraft, baseRef: baseDraft,
                  });
            if (!valid()) return;
            notice = action === 'create' ? 'chatInspector.worktreeCreated'
                : action === 'remove' ? 'chatInspector.worktreeRemoved'
                : result.alreadyIntegrated ? 'chatInspector.worktreeUpToDate' : 'chatInspector.worktreeMerged';
            if (action === 'create') {
                branchDraft = pathDraft = baseDraft = '';
                expanded = false;
            }
            if (result.updated) apply(result.updated);
            else {
                worktrees = [];
                isRepository = null;
                error = 'chatInspector.worktreeLoadFailed';
            }
            onchanged?.();
        } catch (cause) {
            if (valid() && !isAbortError(cause)) error = workspaceErrorKey(cause,
                action === 'create' ? 'chatInspector.worktreeCreateFailed' : 'chatInspector.worktreeChangeFailed');
        } finally {
            if (valid()) busy = false;
        }
    }

    // Parent snapshots are replaced after each change. They can carry the same
    // root and the mutation receipt already contains the new worktree list.
    const refreshKey = $derived(active ? JSON.stringify([conversationId, root, refreshToken]) : null);
    $effect(() => {
        if (refreshKey) untrack(() => void load());
        else controller?.abort();
    });
    onDestroy(() => { disposed = true; controller?.abort(); });
</script>

<ConfirmationDialog bind:this={confirmation} />

<section class="worktrees-panel" class:compact aria-label={t($locale, 'chatInspector.worktrees')} aria-busy={busy || loading}>
    <div class="wt-head">
        {#if !compact}<h3>{t($locale, 'chatInspector.worktrees')}</h3>{/if}
        <div class="wt-actions">
            <button type="button" class="wt-btn" onclick={() => void load()} disabled={loading || busy}>{t($locale, 'rooms.refresh')}</button>
            {#if current}
                <button type="button" class="wt-btn" aria-expanded={expanded} disabled={editingDisabled}
                    onclick={() => expanded = !expanded}>{t($locale, expanded ? 'shell.cancel' : 'chatInspector.worktreeCreate')}</button>
            {/if}
        </div>
    </div>

    {#if expanded && current}
        <form class="wt-form" onsubmit={event => { event.preventDefault(); void change('create'); }}>
            <label>{t($locale, 'chatInspector.worktreeBranchPlaceholder')}
                <input name="branch" bind:value={branchDraft} autocomplete="off" spellcheck="false" disabled={editingDisabled} required />
            </label>
            <label>{t($locale, 'chatInspector.worktreeBase')}
                <input name="base_ref" bind:value={baseDraft} placeholder={current.branch || 'HEAD'} autocomplete="off" spellcheck="false" disabled={editingDisabled} />
            </label>
            <label>{t($locale, 'chatInspector.worktreePathPlaceholder')}
                <input name="path" bind:value={pathDraft} placeholder=".nola/worktrees/…" autocomplete="off" spellcheck="false" disabled={editingDisabled} />
            </label>
            <button type="submit" class="primary wt-btn" disabled={editingDisabled || !branchDraft.trim()}>{t($locale, 'chatInspector.worktreeCreate')}</button>
        </form>
    {/if}
    {#if notice}<p class="wt-notice" role="status">{t($locale, notice)}</p>{/if}
    {#if error}<p class="wt-error" role="alert">{t($locale, error)}</p>{/if}
    {#if loading && !worktrees.length}
        <p class="wt-muted" role="status">{t($locale, 'rooms.loading')}</p>
    {:else if isRepository === false}
        <p class="wt-muted">{t($locale, 'chatInspector.worktreeRequiresGit')}</p>
    {:else if !error && !worktrees.length}
        <p class="wt-muted">{t($locale, 'chatInspector.worktreeEmpty')}</p>
    {:else if worktrees.length}
        {#if !current}<p class="wt-muted">{t($locale, 'chatInspector.workspaceRootRequired')}</p>{/if}
        <ul class="wt-list">
            {#each worktrees as tree (tree.id)}
                <li class="wt-item" class:active={tree === current}>
                    <div class="wt-meta">
                        <div class="wt-branch-row">
                            <strong class="wt-branch">{tree.branch || t($locale, 'chatInspector.worktreeDetached')}</strong>
                            {#if tree === current}<span class="wt-badge active">{t($locale, 'chatInspector.worktreeCurrent')}</span>
                            {:else if tree.isMain}<span class="wt-badge">{t($locale, 'chatInspector.worktreeMain')}</span>{/if}
                            {#if tree.prunable}<span class="wt-badge warn">{t($locale, 'chatInspector.worktreeMissing')}</span>
                            {:else if tree.locked}<span class="wt-badge">{t($locale, 'chatInspector.worktreeLocked')}</span>
                            {:else if tree.dirty}<span class="wt-badge warn">{t($locale, 'chatInspector.worktreeDirty')}</span>{/if}
                            {#if tree.head}<code class="wt-head-sha">{tree.head.slice(0, 8)}</code>{/if}
                        </div>
                        <code class="wt-path">{tree.path}</code>
                    </div>
                    {#if current && tree !== current && !tree.prunable}
                        <div class="wt-actions">
                            <button type="button" class="wt-btn" disabled={editingDisabled}
                                onclick={() => void switchWorktree(tree)}>{t($locale, 'chatInspector.worktreeSwitch') !== 'chatInspector.worktreeSwitch' ? t($locale, 'chatInspector.worktreeSwitch') : ({ 'zh-Hans': '切换', 'zh-Hant': '切換', en: 'Switch', ja: '切替', ko: '전환', de: 'Wechseln', es: 'Cambiar', fr: 'Basculer', ru: 'Переключить' }[$locale] ?? 'Switch')}</button>
                            {#if !tree.isMain && !tree.locked}
                                {#if !tree.detached}
                                    <button type="button" class="wt-btn" disabled={editingDisabled || tree.dirty}
                                        onclick={() => void change('integrate', tree)}>{t($locale, 'chatInspector.worktreeIntegrate')}</button>
                                {/if}
                                <button type="button" class="wt-btn danger" disabled={editingDisabled}
                                    onclick={() => void change('remove', tree)}>{t($locale, 'chatInspector.worktreeRemove')}</button>
                            {/if}
                        </div>
                    {/if}
                </li>
            {/each}
        </ul>
    {/if}
</section>

<style>
    .worktrees-panel {
        display: flex;
        flex-direction: column;
        gap: 8px;
    }
    .worktrees-panel.compact { padding: 0 12px 12px; }
    .wt-head, .wt-form { min-width: 0; }
    .wt-form label { display: grid; gap: 4px; min-width: 0; color: var(--content); font-size: 13px; overflow-wrap: anywhere; }
    .wt-form input { min-width: 0; }
    .wt-branch { overflow-wrap: anywhere; }
    .wt-path { white-space: pre-wrap; }
    .wt-item.active { background: var(--accent-subtle); }
    .wt-badge.active { color: var(--content); background: var(--surface); }
    .wt-head {
        flex-wrap: wrap;
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 8px;
    }
    .wt-head h3 {
        margin: 0;
        font-size: 13px;
        font-weight: 600;
        color: var(--content);
    }
    .wt-form {
        display: flex;
        flex-direction: column;
        gap: 6px;
    }
    .wt-form input {
        width: 100%;
        padding: 8px 12px;
        border: 1px solid var(--input-border);
        border-radius: var(--radius-control);
        background: var(--input-bg);
        color: var(--content);
        font-size: 13px;
    }
    .wt-btn {
        min-height: var(--control-hit-size);
        max-width: 100%;
        min-width: 0;
        padding: 4px 12px;
        font-size: 12px;
        border-radius: 999px;
        align-self: flex-start;
    }
    .wt-list {
        min-width: 0;
        list-style: none;
        margin: 0;
        padding: 0;
        display: flex;
        flex-direction: column;
        gap: 8px;
    }
    .wt-item {
        min-width: 0;
        display: flex;
        flex-direction: column;
        gap: 8px;
        padding: 12px 14px;
        border: 1px solid var(--glass-rim);
        border-radius: 16px;
        background: var(--surface);
        font-size: 12px;
    }
    .wt-meta {
        display: flex;
        flex-direction: column;
        gap: 3px;
        min-width: 0;
    }
    .wt-branch-row {
        display: flex;
        align-items: center;
        flex-wrap: wrap;
        gap: 6px;
    }
    .wt-branch {
        font-family: var(--font-code, monospace);
        font-size: 12px;
    }
    .wt-badge {
        padding: 2px 8px;
        border-radius: 999px;
        border: 1px solid var(--glass-rim);
        font-size: 10px;
        color: var(--muted);
    }
    .wt-badge.warn {
        border-color: var(--warning);
        color: var(--warning);
    }
    .wt-head-sha,
    .wt-path {
        font-size: 11px;
        color: var(--muted);
        overflow-wrap: anywhere;
    }
    .wt-actions {
        display: flex;
        flex-wrap: wrap;
        gap: 6px;
    }
    .wt-muted {
        margin: 0;
        font-size: 12px;
        color: var(--muted);
    }
    .wt-notice {
        margin: 0;
        padding: 10px 12px;
        border: 1px solid var(--glass-rim);
        border-radius: 14px;
        background: var(--surface);
        font-size: 12px;
    }
    .wt-error {
        margin: 0;
        padding: 10px 12px;
        border: 1px solid var(--danger-border);
        background: var(--danger-bg);
        border-radius: 14px;
        color: var(--danger);
        font-size: 12px;
    }
    @media (pointer: coarse), (max-width: 760px) {
        .wt-form input { font-size: 16px; }
    }
</style>
