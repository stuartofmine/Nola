<script lang="ts">
    import PrototypeIcon from '../components/PrototypeIcon.svelte';
    import { onMount, untrack } from 'svelte';
    import { onCoreChange } from '../lib/changes';
    import { workspacePageLocation } from '../lib/workspacePageLocation';
    import { workspaceErrorKey, type WorkspaceReview } from '../lib/workspaceReview';
    import {
        listV2WorkspaceCheckpoints,
        changeWorkspaceHistory,
        getV2WorkspaceReview,
        type V2WorkspaceCheckpoint,
    } from '../lib/v2Chat';
    import ChangedFiles from '../components/ChangedFiles.svelte';
    import FileChanges from '../components/FileChanges.svelte';
    import DispatchPanel from '../components/DispatchPanel.svelte';
    import WorkspaceWorktreesPanel from '../components/WorkspaceWorktreesPanel.svelte';
    import HeterogeneousVerifyPanel from '../components/HeterogeneousVerifyPanel.svelte';
    import ConfirmationDialog from '../components/ConfirmationDialog.svelte';
    import ActionMenu from '../components/ActionMenu.svelte';
    import RefreshButton from '../components/RefreshButton.svelte';
    import SearchField from '../components/SearchField.svelte';
    import InformationEmpty from '../components/InformationEmpty.svelte';
    import { conceptIcons } from '../lib/conceptIcons';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import { locale, t } from '../lib/i18n';

    const location = workspacePageLocation();
    const hostedInWorkspace = Boolean(location.key);
    const selected = $derived(location.read().searchParams.get('conversation') ?? '');
    let confirmation: ConfirmationHandle;
    let review = $state.raw<WorkspaceReview | null>(null);
    let loading = $state(false);
    let failed = $state('');
    let checkpoints = $state.raw<V2WorkspaceCheckpoint[]>([]);
    let checkpointsLoading = $state(false);
    let checkpointsFailed = $state(false);
    let loadedOwner = $state('');
    let ownerVersion = 0;
    let refreshToken = $state(0);
    let checkpointBusy = $state(false);
    let checkpointNotice = $state('');
    let checkpointError = $state('');
    let mounted = $state(false);
    let request: AbortController | null = null;
    let sequence = 0;
    const editingBlocked = $derived(loading || !!failed || checkpointBusy || loadedOwner !== selected);

    let searchQuery = $state('');
    let selectedFile = $state('');
    let width = $state(0);
    const narrow = $derived(width > 0 && width <= 700);

    /** One of these is open above the changes at a time, so the changes stay close. */
    type Panel = 'checkpoints' | 'worktrees' | 'verify' | 'dispatch';
    let choice = $state<Panel | 'none' | null>(untrack(() => location.read().searchParams.get('verify') === '1' ? 'verify' : null));
    let dispatchCount = $state(0);
    let dispatchPending = $state(false);
    // Work that runs or waits for a decision is shown until the user hides it.
    const panel = $derived(choice ?? (dispatchPending ? 'dispatch' : 'none'));
    const toggle = (name: Panel) => { choice = panel === name ? 'none' : name; };
    const repository = $derived(!!review?.isGitRepository && !failed);
    const tools = $derived<{ name: Panel; label: string; count?: number }[]>([
        { name: 'checkpoints', label: 'chatInspector.checkpoints', count: checkpoints.length },
        ...(repository ? [{ name: 'worktrees' as const, label: 'chatInspector.worktrees' }] : []),
        { name: 'verify', label: 'verifyRuntime.title' },
        ...(dispatchCount ? [{ name: 'dispatch' as const, label: 'chatInspector.orchestrationTitle', count: dispatchCount }] : []),
    ]);

    const changes = $derived(review?.changes);
    const shownGroups = $derived.by(() => {
        const query = searchQuery.trim().toLowerCase();
        const groups = changes?.groups ?? [];
        return query ? groups.map(group => ({ ...group, files: group.files.filter(file => file.path.toLowerCase().includes(query)) })).filter(group => group.files.length) : groups;
    });
    const shownFiles = $derived(shownGroups.flatMap(group => group.files));
    const activeFile = $derived(shownFiles.find(file => file.id === selectedFile) ?? shownFiles[0]);

    function deactivate() {
        request?.abort();
        ++sequence;
        ++ownerVersion;
        checkpointBusy = false;
    }

    /** A quiet read follows work on the host. What is on the page stays until the answer is here. */
    async function load(refreshTrees = true, quiet = false) {
        if (!mounted || !location.active()) return;
        request?.abort();
        const id = selected;
        if (loadedOwner !== id) {
            deactivate();
            review = null;
            checkpoints = [];
            searchQuery = '';
            selectedFile = '';
            choice = choice === 'verify' ? choice : null;
            loadedOwner = id;
        }
        if (!quiet) {
            loading = checkpointsLoading = !!id;
            failed = '';
            checkpointsFailed = false;
            checkpointNotice = checkpointError = '';
        }
        if (!id) return;
        const controller = request = new AbortController();
        const { signal } = controller;
        const epoch = ++sequence;
        const current = () => mounted && location.active() && !signal.aborted && epoch === sequence && id === selected;
        // A slow task or history list must never hold up the file diff.
        void listV2WorkspaceCheckpoints(id, signal).then(items => {
            if (!current()) return;
            checkpoints = items;
            checkpointsFailed = false;
        }).catch(() => {
            if (!current() || quiet) return;
            checkpoints = [];
            checkpointsFailed = true;
        }).finally(() => {
            if (current()) checkpointsLoading = false;
        });
        try {
            const result = await getV2WorkspaceReview(id, signal);
            if (!current()) return;
            if (refreshTrees && review?.root === result.root) ++refreshToken;
            review = result;
            failed = result.failed ? 'chatInspector.reviewUnavailable' : '';
        } catch (cause) {
            if (current() && !(quiet && review)) {
                review = null;
                failed = workspaceErrorKey(cause);
            }
        } finally {
            if (current()) loading = false;
        }
    }

    async function runCheckpointAction(action: 'undo' | 'redo') {
        if (!selected || editingBlocked || !review?.isGitRepository) return;
        const owner = selected, version = ownerVersion, root = review.root;
        const valid = () => mounted && owner === selected && ownerVersion === version && location.active();
        const current = () => valid() && review?.root === root && !failed;
        checkpointBusy = true;
        checkpointNotice = checkpointError = '';
        try {
            const changed = await changeWorkspaceHistory(action, selected, root, confirmation, () => current() && !loading);
            if (!changed || !current()) return;
            await load();
            if (valid()) checkpointNotice = action === 'undo' ? 'chatInspector.changesShelved' : 'chatInspector.changesRestored';
        } catch (cause) {
            if (!current()) return;
            const message = workspaceErrorKey(cause, 'chatInspector.workspaceActionFailed');
            if (message === 'chatInspector.workspaceStashRetained') await load();
            if (valid()) checkpointError = message;
        } finally {
            if (valid()) checkpointBusy = false;
        }
    }

    onMount(() => {
        mounted = true;
        return () => {
            mounted = false;
            deactivate();
        };
    });

    $effect(() => {
        selected; $locale;
        if (!mounted) return;
        if (location.active()) untrack(() => void load());
        else untrack(deactivate);
    });

    onCoreChange(['conversation_state'], () => load(true, true), () => loading || checkpointBusy);

    const folderName = (root: string) => root.split(/[\\/]/).filter(Boolean).at(-1) ?? root;

    function formatFileSize(bytes: number): string {
        if (bytes < 1024) return `${bytes} B`;
        if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
        return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
    }
</script>

<svelte:head>
    {#if location.active()}
        <title>{t($locale, 'chatInspector.review')} — Nola</title>
    {/if}
</svelte:head>
<ConfirmationDialog bind:this={confirmation} />

{#snippet history(action: 'undo' | 'redo')}
    <button type="button" class:quiet-tool={!narrow} onclick={() => void runCheckpointAction(action)} disabled={editingBlocked || (action === 'undo' && !changes?.count)}>
        {t($locale, `chatInspector.${action}`)}
    </button>
{/snippet}

<section class="workspace-review" aria-label={t($locale, 'chatInspector.review')} bind:clientWidth={width}>
    {#if !hostedInWorkspace}
        <header class="page-header review-page-header"><div><h1>{t($locale, 'chatInspector.review')}</h1></div></header>
    {/if}
    <div class="content review-page-content" class:hosted-in-workspace={hostedInWorkspace}>
        {#if !selected}
            {#if panel === 'verify'}
                <section class="card"><HeterogeneousVerifyPanel /></section>
            {:else}
                <InformationEmpty page icon={conceptIcons.chats} title={t($locale, 'chatPage.choose')}>
                    <a class="button" href="/conversations">{t($locale, 'shell.conversations')}</a>
                </InformationEmpty>
            {/if}
        {:else}
            <header class="summary-bar">
                <span class="icon-tile"><PrototypeIcon name={conceptIcons.workspace} size={17} /></span>
                <div class="summary-facts">
                    {#if review}
                        <strong title={review.root}>{folderName(review.root)}<span class="workspace-kind-tag">{review.isGitRepository ? 'Git' : t($locale, review.isSessionSandbox ? 'chatInspector.temporaryWorkspace' : 'chatInspector.workspace')}</span></strong>
                        <p>
                            {#if repository && changes}<span class="summary-counts">{changes.summary}<span class="line-counts">{#if changes.added}<span class="added">+{changes.added}</span>{/if}{#if changes.removed}<span class="removed">−{changes.removed}</span>{/if}</span></span>{/if}
                            {#if !narrow || !repository}<span class="summary-path"><bdi dir="ltr">{review.root}</bdi></span>{/if}
                        </p>
                    {/if}
                </div>
                {#if !narrow}
                    <div class="summary-drawer-toggles">
                        {#each tools as tool (tool.name)}
                            <button type="button" class="quiet-tool" aria-expanded={panel === tool.name} onclick={() => toggle(tool.name)}>{t($locale, tool.label)}{#if tool.count}<span class="count">{tool.count}</span>{/if}</button>
                        {/each}
                    </div>
                {/if}
                <div class="summary-actions">
                    {#if review?.isGitRepository && !narrow}{@render history('undo')}{@render history('redo')}{/if}
                    <RefreshButton {loading} disabled={checkpointBusy} refresh={() => void load()} />
                    {#if narrow}
                        <ActionMenu label={t($locale, 'chatInspector.moreActions')}>
                            {#each tools as tool (tool.name)}
                                <button type="button" aria-pressed={panel === tool.name} onclick={() => toggle(tool.name)}>
                                    <span class="menu-name">{t($locale, tool.label)}</span>{#if panel === tool.name}<PrototypeIcon name="check" size={15} />{:else if tool.count}<span class="count">{tool.count}</span>{/if}
                                </button>
                            {/each}
                            {#if review?.isGitRepository}<div class="menu-divider"></div>{@render history('undo')}{@render history('redo')}{/if}
                        </ActionMenu>
                    {/if}
                </div>
            </header>

            {#if checkpointNotice}<p role="status" class="status-banner">{t($locale, checkpointNotice)}</p>{/if}
            {#if checkpointError}<p role="alert" class="status-banner error">{t($locale, checkpointError)}</p>{/if}

            {#if panel === 'checkpoints'}
                <section class="card preferences-card" aria-label={t($locale, 'chatInspector.checkpoints')}>
                    <h3>{t($locale, 'chatInspector.checkpoints')}</h3>
                    {#if checkpointsFailed}
                        <p class="error" role="alert">{t($locale, 'chatInspector.checkpointsFailed')}</p>
                    {:else if checkpoints.length}
                        <ul class="row-list">
                            {#each checkpoints as cp (cp.id)}
                                <li>
                                    <span class="checkpoint-label">{cp.label}{#if cp.summary}<small>{cp.summary}</small>{/if}</span>
                                    {#if cp.createdAt}<span class="file-meta">{cp.createdAt}</span>{/if}
                                </li>
                            {/each}
                        </ul>
                    {:else}
                        <p role={checkpointsLoading ? 'status' : undefined}>{t($locale, checkpointsLoading ? 'chatPage.loading' : 'chatInspector.noCheckpoints')}</p>
                    {/if}
                </section>
            {:else if panel === 'worktrees' && review && repository && selected === loadedOwner}
                <section class="card" aria-label={t($locale, 'chatInspector.worktrees')}>
                    {#key JSON.stringify([selected, review.root])}
                        <WorkspaceWorktreesPanel conversationId={selected} root={review.root} active={location.active()}
                            {refreshToken} onchanged={() => void load(false)} />
                    {/key}
                </section>
            {:else if panel === 'verify'}
                <section class="card" aria-label={t($locale, 'verifyRuntime.title')}>
                    {#key selected}
                        <HeterogeneousVerifyPanel conversationId={selected} repoRoot={loadedOwner === selected && repository ? review?.root : ''} />
                    {/key}
                </section>
            {/if}
            <DispatchPanel conversationId={selected} active={mounted && location.active()} open={panel === 'dispatch'}
                bind:count={dispatchCount} bind:pending={dispatchPending} onmerged={() => void load()} />

            {#if loading && !review}
                <p class="muted review-loading" role="status">{t($locale, 'chatPage.loading')}</p>
            {:else if failed}
                <InformationEmpty page icon="error" title={t($locale, failed)}>
                    <button type="button" onclick={() => void load()}>{t($locale, 'shell.retry')}</button>
                </InformationEmpty>
            {:else if review && !review.isGitRepository}
                {#if review.files.length || review.truncated}
                    <section class="card preferences-card">
                        <ul class="row-list">
                            {#each review.files as file (file.path)}
                                <li>
                                    <span class="workspace-file"><PrototypeIcon name={file.isDir ? 'folder' : 'file'} size={16} /><span>{file.path}</span></span>
                                    <span class="file-meta">{file.isDir ? t($locale, 'chatInspector.directory') : formatFileSize(file.size)}</span>
                                </li>
                            {/each}
                        </ul>
                        {#if review.truncated}<p role="status">{t($locale, 'chatInspector.filesTruncated')}</p>{/if}
                    </section>
                {:else}
                    <InformationEmpty page icon={conceptIcons.workspace} title={t($locale, 'chatInspector.emptyWorkspace')} detail={review.root} />
                {/if}
            {:else if review && !changes?.count}
                {#if review.truncated}
                    <InformationEmpty page icon="error" title={t($locale, 'chatInspector.reviewTruncated')} />
                {:else if panel === 'none'}
                    <InformationEmpty page icon="check" title={t($locale, 'chatInspector.noChanges')} detail={review.root} />
                {/if}
            {:else if review}
                {#if review.truncated}<p role="status" class="status-banner">{t($locale, 'chatInspector.reviewTruncated')}</p>{/if}
                {#snippet search()}<SearchField bind:value={searchQuery} label={t($locale, 'chatInspector.reviewSearchFiles')} />{/snippet}
                {#snippet noMatch()}{#if !shownFiles.length}<p class="no-match">{t($locale, 'chatInspector.reviewNoMatchingFiles')}</p>{/if}{/snippet}
                {#if narrow}
                    {#if (changes?.count ?? 0) > 6}{@render search()}{/if}
                    <div class="card review-files"><ChangedFiles groups={shownGroups} />{@render noMatch()}</div>
                {:else}
                    <div class="card review-workbench">
                        <aside aria-label={t($locale, 'chatInspector.review')}>
                            {@render search()}
                            <div class="file-scroll"><ChangedFiles groups={shownGroups} selected={activeFile?.id} onselect={id => (selectedFile = id)} />{@render noMatch()}</div>
                        </aside>
                        <div class="diff-pane">{#if activeFile}<FileChanges file={activeFile} counts />{/if}</div>
                    </div>
                {/if}
            {/if}
        {/if}
    </div>
</section>

<style>
    .workspace-review { min-width: 0; max-width: 100%; overflow-x: clip; }
    .review-page-header { padding-bottom: 12px; }
    .review-page-content { grid-template-columns: minmax(0, 1fr); gap: 14px; min-width: 0; max-width: 100%; padding-top: 8px; }
    .review-page-content.hosted-in-workspace { padding-top: 16px; }
    /* The end of a path names the project, so the start is cut. */
    .summary-path { min-width: 0; overflow: hidden; direction: rtl; text-align: left; text-overflow: ellipsis; white-space: nowrap; }

    .summary-bar { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 12px; min-width: 0; min-height: 44px; }
    .summary-facts { display: grid; gap: 1px; flex: 1 1 200px; min-width: 0; }
    .summary-facts strong { display: flex; align-items: center; gap: 8px; min-width: 0; font-size: var(--text-section); font-weight: 600; overflow-wrap: anywhere; }
    .workspace-kind-tag { flex: none; color: var(--muted); font-size: var(--text-caption); font-weight: 500; }
    .summary-facts p { display: flex; gap: 12px; min-width: 0; margin: 0; color: var(--muted); font-size: var(--text-caption); line-height: 1.5; }
    .summary-counts { display: inline-flex; flex: none; gap: 7px; font-variant-numeric: tabular-nums; }
    .summary-drawer-toggles, .summary-actions { display: flex; flex-wrap: wrap; align-items: center; gap: 2px; }
    .summary-actions { margin-inline-end: -8px; }
    .summary-drawer-toggles + .summary-actions { padding-inline-start: 10px; border-inline-start: 1px solid var(--hairline); }
    .quiet-tool {
        display: inline-flex; align-items: center; gap: 6px; min-height: max(30px, var(--control-hit-size)); padding: 0 11px;
        border-color: transparent; border-radius: 999px; background: transparent; box-shadow: none; color: var(--muted); font-size: var(--text-detail); font-weight: 500;
    }
    .quiet-tool[aria-expanded='true'] { background: var(--row-selected); color: var(--content); }
    .count { color: var(--muted); font-size: var(--text-caption); font-weight: 500; font-variant-numeric: tabular-nums; }
    .menu-name { flex: 1; }

    .status-banner { margin: 0; padding: 9px 14px; border-radius: var(--radius-control); background: var(--surface); color: var(--muted); font-size: var(--text-detail); }
    .status-banner.error { background: var(--danger-bg); color: var(--danger); }
    .review-loading { margin: 0; padding: 28px 20px; text-align: center; }
    .checkpoint-label { display: grid; flex: 1; min-width: 0; overflow-wrap: anywhere; }
    .checkpoint-label small { color: var(--muted); font-size: var(--text-caption); }
    .file-meta { flex: none; color: var(--muted); font-size: var(--text-caption); font-variant-numeric: tabular-nums; }
    .workspace-file { display: flex; align-items: center; gap: 10px; flex: 1; min-width: 0; overflow-wrap: anywhere; }
    .workspace-file :global(.prototype-icon) { color: var(--muted); }

    /* The files at the start, and the changes of the chosen one beside them. */
    .review-workbench { grid-template-columns: minmax(230px, 300px) minmax(0, 1fr); gap: 0; height: max(420px, calc(100dvh - 158px)); padding: 0; overflow: hidden; }
    aside { display: flex; flex-direction: column; gap: 6px; min-width: 0; min-height: 0; padding: 10px 0 0; border-inline-end: 1px solid var(--row-divider); }
    aside > :global(.search-field) { flex: none; width: auto; min-height: 32px; margin-inline: 10px; }
    .file-scroll { flex: 1; min-height: 0; overflow-y: auto; padding: 0 8px 10px; }
    .diff-pane { display: flex; flex-direction: column; min-width: 0; min-height: 0; }
    .no-match { margin: 0; padding: 28px 16px; color: var(--muted); font-size: var(--text-detail); text-align: center; }
    @media (hover: hover) { .quiet-tool:not(:disabled, [aria-expanded='true']):hover { background: var(--row-hover); border-color: transparent; } }
    .review-files { grid-template-columns: minmax(0, 1fr); gap: 0; padding: 0; overflow: hidden; }
</style>
