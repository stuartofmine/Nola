<script lang="ts">
    import { onMount, untrack } from 'svelte';
    import { copyTextToClipboard } from '../lib/clipboard';
    import {
        classifyGitEntryBadge,
        parseUnifiedDiffByFile,
        splitPathForDisplay,
        type GitBadgeInfo,
        type GitFileGroup,
        type ParsedFileDiff,
    } from '../lib/diffParser';
    import { pushToast } from '../lib/toast';
    import { workspacePageLocation } from '../lib/workspacePageLocation';
    import { workspaceErrorKey, type WorkspaceReview } from '../lib/workspaceReview';
    import {
        cancelOrchestrationRun,
        discardOrchestrationWork,
        fetchOrchestrationRuns,
        fetchOrchestrationWorkDiff,
        listV2WorkspaceCheckpoints,
        mergeOrchestrationWork,
        changeWorkspaceHistory,
        getV2WorkspaceReview,
        type OrchestrationRun,
        type V2WorkspaceCheckpoint,
        type OrchestrationWorkDiff,
    } from '../lib/v2Chat';
    import WorkspaceDiffTable from '../components/WorkspaceDiffTable.svelte';
    import WorkspaceWorktreesPanel from '../components/WorkspaceWorktreesPanel.svelte';
    import HeterogeneousVerifyPanel from '../components/HeterogeneousVerifyPanel.svelte';
    import ConfirmationDialog from '../components/ConfirmationDialog.svelte';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import { locale, t } from '../lib/i18n';

    interface ReviewFileRow {
        key: string;
        path: string;
        fileName: string;
        dirPath: string;
        group: GitFileGroup;
        badge: GitBadgeInfo;
        diff: ParsedFileDiff | null;
        additions: number;
        deletions: number;
    }

    let {
        conversationId,
        hostId,
        onopen,
    }: {
        conversationId?: string;
        hostId?: string;
        onopen?: () => void;
    } = $props();

    const location = workspacePageLocation();
    const hostedInWorkspace = Boolean(location.key);
    const selected = $derived(conversationId ?? location.read().searchParams.get('conversation') ?? '');

    const ownerKey = $derived(JSON.stringify([hostId, selected]));
    let confirmation: ConfirmationHandle;
    let review = $state.raw<WorkspaceReview | null>(null);
    let loading = $state(false);
    let failed = $state('');
    let checkpoints = $state.raw<V2WorkspaceCheckpoint[]>([]);
    let checkpointsLoading = $state(false);
    let checkpointsFailed = $state(false);
    let orchestrationRuns = $state.raw<OrchestrationRun[]>([]);
    let orchestrationFailed = $state(false);
    let loadedOwner = $state('');
    let ownerVersion = 0;
    let refreshToken = $state(0);
    let orchestrationBusyId = $state('');
    let orchestrationError = $state('');
    let orchestrationNotice = $state('');
    let workDiffs = $state.raw<Record<string, OrchestrationWorkDiff | 'loading'>>({});
    let checkpointBusy = $state(false);
    let checkpointNotice = $state('');
    let checkpointError = $state('');
    let mounted = $state(false);
    let request: AbortController | null = null;
    let sequence = 0;
    const editingBlocked = $derived(loading || !!failed || checkpointBusy || !!orchestrationBusyId || loadedOwner !== ownerKey
        || !!review?.staged.failed || !!review?.unstaged.failed);

    // Workbench UI state
    let searchQuery = $state('');
    let selectedFileKey = $state<string | null>(null);
    let wrapLines = $state(false);
    let copiedDiff = $state(false);
    let copyTimer: ReturnType<typeof setTimeout> | undefined;
    let showCheckpoints = $state(false);
    let showWorktrees = $state(false);
    let showOrchestration = $state(false);
    let showVerify = $state(untrack(() => location.read().searchParams.get('verify') === '1'));

    const diffMap = (text?: string | null) => new Map(parseUnifiedDiffByFile(text).map(item => [item.path, item]));
    const stagedDiffMap = $derived(diffMap(review?.staged.text));
    const unstagedDiffMap = $derived(diffMap(review?.unstaged.text));

    const allFileRows = $derived.by<ReviewFileRow[]>(() => {
        if (!review?.isGitRepository) return [];
        const rows: ReviewFileRow[] = [];
        const seenKeys = new Set<string>();
        const pushRow = (group: GitFileGroup, path: string, badge: GitBadgeInfo, diff: ParsedFileDiff | null) => {
            const key = `${group}:${path}`;
            if (seenKeys.has(key)) return;
            seenKeys.add(key);
            const { fileName, dirPath } = splitPathForDisplay(path);
            rows.push({
                key, path, fileName, dirPath, group, badge, diff,
                additions: diff?.additions ?? 0,
                deletions: diff?.deletions ?? 0,
            });
        };

        for (const entry of review.entries) {
            const idx = entry.index.trim();
            const wt = entry.worktree.trim();
            const isUntracked = idx === '?' || wt === '?';
            const hasStaged = !isUntracked && idx !== '' && idx !== '.';
            const hasUnstaged = !isUntracked && wt !== '' && wt !== '.';
            if (isUntracked) {
                pushRow('untracked', entry.path, classifyGitEntryBadge(entry.index, entry.worktree), unstagedDiffMap.get(entry.path) ?? null);
                continue;
            }
            if (hasStaged) pushRow('staged', entry.path, classifyGitEntryBadge(entry.index, ''), stagedDiffMap.get(entry.path) ?? null);
            if (hasUnstaged || !hasStaged) {
                pushRow('unstaged', entry.path, classifyGitEntryBadge('', entry.worktree || entry.index), unstagedDiffMap.get(entry.path) ?? null);
            }
        }
        // Also include any files present only in unified diff text
        for (const [path, diff] of stagedDiffMap) pushRow('staged', path, classifyGitEntryBadge(diff.status, ''), diff);
        for (const [path, diff] of unstagedDiffMap) pushRow('unstaged', path, classifyGitEntryBadge('', diff.status), diff);
        return rows;
    });

    const filteredRows = $derived.by(() => {
        const q = searchQuery.trim().toLowerCase();
        return q ? allFileRows.filter(row => row.path.toLowerCase().includes(q)) : allFileRows;
    });

    const FILE_GROUPS: Array<[GitFileGroup, string]> = [
        ['staged', 'chatInspector.reviewGroupStaged'],
        ['unstaged', 'chatInspector.reviewGroupUnstaged'],
        ['untracked', 'chatInspector.reviewGroupUntracked'],
    ];
    const groupedRows = $derived(
        FILE_GROUPS.map(([group, labelKey]) => ({ group, labelKey, items: filteredRows.filter(r => r.group === group) }))
            .filter(g => g.items.length > 0),
    );

    const totalStats = $derived.by(() => {
        let additions = 0;
        let deletions = 0;
        const uniquePaths = new Set<string>();
        for (const row of allFileRows) {
            uniquePaths.add(row.path);
            additions += row.additions;
            deletions += row.deletions;
        }
        return { files: uniquePaths.size, additions, deletions };
    });

    const activeFile = $derived.by<ReviewFileRow | null>(() => {
        if (!filteredRows.length) return null;
        if (selectedFileKey) {
            const found = filteredRows.find(r => r.key === selectedFileKey);
            if (found) return found;
        }
        return filteredRows[0];
    });

    $effect(() => {
        if (activeFile && activeFile.key !== selectedFileKey) {
            selectedFileKey = activeFile.key;
        } else if (!activeFile && selectedFileKey !== null) {
            selectedFileKey = null;
        }
    });

    const diffRequests = new Map<string, AbortController>();
    function closeWorkDiffs() {
        for (const pending of diffRequests.values()) pending.abort();
        diffRequests.clear();
        workDiffs = {};
    }

    function deactivate() {
        request?.abort();
        closeWorkDiffs();
        ++sequence;
        ++ownerVersion;
        orchestrationBusyId = '';
        checkpointBusy = false;
        clearTimeout(copyTimer);
        copiedDiff = false;
    }

    async function load(refreshTrees = true) {
        if (!mounted || !location.active()) return;
        request?.abort();
        const id = selected, host = hostId, owner = ownerKey;
        if (loadedOwner !== owner) {
            deactivate();
            review = null;
            checkpoints = [];
            orchestrationRuns = [];
            searchQuery = '';
            selectedFileKey = null;
            showWorktrees = showCheckpoints = showOrchestration = false;
            loadedOwner = owner;
        }
        loading = checkpointsLoading = !!id;
        failed = '';
        checkpointsFailed = orchestrationFailed = false;
        checkpointNotice = checkpointError = orchestrationError = orchestrationNotice = '';
        if (!id) return;
        const controller = request = new AbortController();
        const { signal } = controller;
        const epoch = ++sequence;
        const current = () => mounted && location.active() && !signal.aborted && epoch === sequence && owner === ownerKey;
        // A slow task or history list must never hold up the file diff.
        void listV2WorkspaceCheckpoints(id, signal).then(items => {
            if (current()) checkpoints = items;
        }).catch(() => {
            if (!current()) return;
            checkpoints = [];
            checkpointsFailed = true;
        }).finally(() => {
            if (current()) checkpointsLoading = false;
        });
        void fetchOrchestrationRuns(id, signal).then(items => {
            if (!current()) return;
            orchestrationRuns = items;
            const activeIds = new Set(items.flatMap(run => run.work_items.map(work => work.id)));
            for (const workId of Object.keys(workDiffs)) {
                if (!activeIds.has(workId)) closeWorkDiff(workId);
            }
        }).catch(() => {
            if (!current()) return;
            orchestrationRuns = [];
            closeWorkDiffs();
            orchestrationFailed = true;
        });
        try {
            const result = await getV2WorkspaceReview(id, signal, host);
            if (!current()) return;
            if (refreshTrees && review?.root === result.root) ++refreshToken;
            review = result;
            if (result.failed) failed = 'chatInspector.reviewUnavailable';
        } catch (cause) {
            if (current()) {
                review = null;
                failed = workspaceErrorKey(cause);
            }
        } finally {
            if (current()) loading = false;
        }
    }

    async function runCheckpointAction(action: 'undo' | 'redo') {
        if (!selected || editingBlocked || !review?.isGitRepository) return;
        const owner = ownerKey, version = ownerVersion, root = review.root;
        const valid = () => mounted && owner === ownerKey && ownerVersion === version && location.active();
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

    function closeWorkDiff(workId: string) {
        diffRequests.get(workId)?.abort();
        diffRequests.delete(workId);
        const next = { ...workDiffs };
        delete next[workId];
        workDiffs = next;
    }

    async function toggleWorkDiff(workId: string) {
        if (workDiffs[workId]) return closeWorkDiff(workId);
        const owner = ownerKey;
        const controller = new AbortController();
        diffRequests.set(workId, controller);
        const current = () => mounted && location.active() && ownerKey === owner && diffRequests.get(workId) === controller;
        workDiffs = { ...workDiffs, [workId]: 'loading' };
        try {
            const diff = await fetchOrchestrationWorkDiff(workId, controller.signal);
            if (current()) workDiffs = { ...workDiffs, [workId]: diff };
        } catch {
            if (current()) workDiffs = { ...workDiffs, [workId]: { ok: false, work_id: workId } };
        } finally {
            if (current()) diffRequests.delete(workId);
        }
    }

    const ORCHESTRATION_STATUS_KEYS: Record<string, string> = {
        queued: 'chatInspector.orchestrationStatus.queued',
        running: 'chatInspector.orchestrationStatus.running',
        completed: 'chatInspector.orchestrationStatus.completed',
        failed: 'chatInspector.orchestrationStatus.failed',
        cancelled: 'chatInspector.orchestrationStatus.cancelled',
        ready_to_merge: 'chatInspector.orchestrationStatus.ready_to_merge',
        merged: 'chatInspector.orchestrationStatus.merged',
        discarded: 'chatInspector.orchestrationStatus.discarded',
    };
    const ORCHESTRATION_BACKEND_LABELS: Record<string, string> = {
        nola: 'Nola',
        codex: 'Codex',
        claude_code: 'Claude Code',
        antigravity: 'Antigravity',
        opencode: 'OpenCode',
    };
    function formatOrchestrationStatus(status: string): string {
        const key = ORCHESTRATION_STATUS_KEYS[status.trim().toLowerCase()];
        return key ? t($locale, key) : status;
    }
    function formatOrchestrationBackend(backend: string): string {
        return ORCHESTRATION_BACKEND_LABELS[backend.trim().toLowerCase()] ?? backend;
    }

    const ORCHESTRATION_ACTIONS = {
        merge: { fn: mergeOrchestrationWork, notice: 'chatInspector.orchestrationMerged' },
        discard: {
            fn: discardOrchestrationWork,
            notice: 'chatInspector.orchestrationDiscarded',
            confirm: ['chatInspector.orchestrationDiscardConfirmTitle', 'chatInspector.orchestrationDiscardConfirmBody', 'chatInspector.orchestrationDiscard'] as const,
        },
        cancel: {
            fn: cancelOrchestrationRun,
            notice: 'chatInspector.orchestrationCancelled',
            confirm: ['chatInspector.orchestrationCancelConfirmTitle', 'chatInspector.orchestrationCancelConfirmBody', 'chatInspector.orchestrationCancel'] as const,
        },
    };

    async function runOrchestrationAction(kind: keyof typeof ORCHESTRATION_ACTIONS, targetId: string) {
        if (!selected || !targetId || orchestrationBusyId || checkpointBusy || loadedOwner !== ownerKey || (kind !== 'cancel' && editingBlocked)) return;
        const version = ownerVersion, owner = ownerKey;
        const current = () => mounted && location.active() && owner === ownerKey && version === ownerVersion;
        const spec = ORCHESTRATION_ACTIONS[kind];
        orchestrationBusyId = targetId;
        orchestrationError = orchestrationNotice = '';
        try {
            if ('confirm' in spec) {
                const [title, description, confirmLabel] = spec.confirm;
                const approved = await confirmation.ask({
                    title: t($locale, title),
                    description: t($locale, description),
                    confirmLabel: t($locale, confirmLabel),
                    destructive: true,
                });
                if (!approved) return;
            }
            if (!current() || (loading && kind !== 'cancel') || !orchestrationRuns.some(run => kind === 'cancel'
                ? run.id === targetId && ['running', 'queued'].includes(run.status)
                : run.work_items.some(work => work.id === targetId && work.status === 'ready_to_merge'))) return;
            const res = await spec.fn(targetId);
            if (!current()) return;
            if (!res.ok) throw new Error('review.invalid');
            closeWorkDiff(targetId);
            await load();
            if (current()) orchestrationNotice = spec.notice;
        } catch (cause) {
            if (current()) orchestrationError = workspaceErrorKey(cause, 'chatInspector.workspaceActionFailed');
        } finally {
            if (current()) orchestrationBusyId = '';
        }
    }

    async function handleCopyActiveDiff() {
        const raw = activeFile?.diff?.rawText;
        if (!raw) return;
        const version = ownerVersion;
        const ok = await copyTextToClipboard(raw);
        if (!mounted || version !== ownerVersion || raw !== activeFile?.diff?.rawText) return;
        if (!ok) {
            pushToast(t($locale, 'chatPage.copyFailed'), 'error');
            return;
        }
        clearTimeout(copyTimer);
        copiedDiff = true;
        copyTimer = setTimeout(() => {
            copiedDiff = false;
        }, 1800);
    }

    onMount(() => {
        mounted = true;
        return () => {
            mounted = false;
            deactivate();
        };
    });

    $effect(() => {
        activeFile?.key;
        copiedDiff = false;
        clearTimeout(copyTimer);
    });

    $effect(() => {
        ownerKey;
        if (!mounted) return;
        if (location.active()) untrack(() => void load());
        else untrack(deactivate);
    });

    function formatFileSize(bytes: number): string {
        if (bytes < 1024) return `${bytes} B`;
        if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
        return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
    }
</script>

<svelte:head>
    {#if !onopen && location.active()}
        <title>{t($locale, 'chatInspector.review')} — Nola</title>
    {/if}
</svelte:head>
<ConfirmationDialog bind:this={confirmation} />

{#snippet reviewBody()}
    {#if !selected}
        {#if showVerify}
            <section class="collapsible-drawer verify-drawer">
                <HeterogeneousVerifyPanel />
            </section>
        {:else}
            <div class="review-empty-card choose-conversation">
                <svg width="26" height="26" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                    <path d="M5 3h14a2 2 0 0 1 2 2v11a2 2 0 0 1-2 2H9l-6 4V5a2 2 0 0 1 2-2Z M8 8h8 M8 13h5"/>
                </svg>
                <p>{t($locale, 'chatPage.choose')}</p>
                <div class="actions start">
                    <a class="button" href="/conversations">{t($locale, 'shell.conversations')}</a>
                </div>
            </div>
        {/if}
    {:else}
        <!-- Top Summary Bar -->
        <div class="summary-bar">
            <div class="summary-left">
                {#if review}
                    <span class="workspace-path-pill" title={review.root}>
                        <span class="workspace-kind-tag">
                            {review.isGitRepository
                                ? 'Git'
                                : t($locale, review.isSessionSandbox ? 'chatInspector.temporaryWorkspace' : 'chatInspector.workspace')}
                        </span>
                        <code class="workspace-path-text"><bdi dir="ltr">{review.root}</bdi></code>
                    </span>
                {/if}
                {#if review?.isGitRepository && !failed}
                    <div class="summary-stats">
                        <span class="stat-files">
                            {t($locale, 'chatInspector.reviewChangedFilesCount', { count: totalStats.files })}
                        </span>
                        {#if totalStats.additions > 0 || totalStats.deletions > 0}
                            <span class="stat-add">+{totalStats.additions}</span>
                            <span class="stat-del">-{totalStats.deletions}</span>
                        {/if}
                    </div>
                {/if}
            </div>

            <div class="summary-controls">
                <div class="summary-drawer-toggles">
                    <button type="button" class="pill-toggle" class:active={showCheckpoints} aria-expanded={showCheckpoints} onclick={() => (showCheckpoints = !showCheckpoints)}>
                        <span>{t($locale, 'chatInspector.checkpoints')}</span>
                        {#if checkpoints.length}<span class="pill-count">{checkpoints.length}</span>{/if}
                    </button>
                    {#if review?.isGitRepository && !failed}
                        <button type="button" class="pill-toggle" class:active={showWorktrees} aria-expanded={showWorktrees} onclick={() => (showWorktrees = !showWorktrees)}>
                            <span>{t($locale, 'chatInspector.worktrees')}</span>
                        </button>
                    {/if}
                    <button type="button" class="pill-toggle" class:active={showVerify} aria-expanded={showVerify} onclick={() => (showVerify = !showVerify)}>
                        <span>{t($locale, 'verifyRuntime.title')}</span>
                    </button>
                    {#if orchestrationRuns.length}
                        <button type="button" class="pill-toggle" class:active={showOrchestration} aria-expanded={showOrchestration} onclick={() => { showOrchestration = !showOrchestration; if (!showOrchestration) closeWorkDiffs(); }}>
                            <span>{t($locale, 'chatInspector.orchestrationTitle')}</span>
                            <span class="pill-count">{orchestrationRuns.length}</span>
                        </button>
                    {/if}
                </div>
                <div class="summary-actions">
                    {#if review?.isGitRepository}
                        {#each (['undo', 'redo'] as const) as act}
                            <button type="button" class="compact-control" onclick={() => void runCheckpointAction(act)} disabled={editingBlocked || (act === 'undo' && !allFileRows.length)}>
                                {t($locale, `chatInspector.${act}`)}
                            </button>
                        {/each}
                    {/if}
                    <button type="button" class="compact-control review-refresh" onclick={() => void load()}
                        disabled={loading || !selected || checkpointBusy || !!orchestrationBusyId}
                        aria-label={t($locale, 'rooms.refresh')} title={t($locale, 'rooms.refresh')}>
                        <svg aria-hidden="true" width="16" height="16" viewBox="0 0 24 24" stroke="currentColor" fill="none" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
                            <path d="M20 11a8 8 0 1 0-2.3 6.7M20 4v7h-7" />
                        </svg>
                    </button>
                </div>
            </div>
        </div>

        {#if checkpointNotice}
            <p role="status" class="status-banner">{t($locale, checkpointNotice)}</p>
        {/if}
        {#if checkpointError}
            <p role="alert" class="status-banner error">{t($locale, checkpointError)}</p>
        {/if}
        {#if orchestrationFailed}
            <p role="alert" class="status-banner error">{t($locale, 'chatInspector.orchestrationLoadFailed')}</p>
        {/if}
        {#if orchestrationNotice}
            <p role="status" class="status-banner">{t($locale, orchestrationNotice)}</p>
        {/if}
        {#if orchestrationError}
            <p role="alert" class="status-banner error">{t($locale, orchestrationError)}</p>
        {/if}

        <!-- Collapsible Drawers (never push diff below the fold by default) -->
        {#if showCheckpoints}
            <section class="collapsible-drawer" aria-label={t($locale, 'chatInspector.checkpoints')}>
                <div class="drawer-head">
                    <h3>{t($locale, 'chatInspector.checkpoints')}</h3>
                    {#if checkpoints.length}<span class="pill-count">{checkpoints.length}</span>{/if}
                </div>
                {#if checkpointsFailed}
                    <p class="error" role="alert">{t($locale, 'chatInspector.checkpointsFailed')}</p>
                {:else if checkpoints.length}
                    <ul class="checkpoint-list">
                        {#each checkpoints as cp (cp.id)}
                            <li class="checkpoint-item">
                                <span class="checkpoint-label">{cp.label}</span>
                                {#if cp.summary}<code class="checkpoint-summary">{cp.summary}</code>{/if}
                                {#if cp.createdAt}<span class="file-meta">{cp.createdAt}</span>{/if}
                            </li>
                        {/each}
                    </ul>
                {:else if checkpointsLoading}
                    <p class="muted" role="status">{t($locale, 'chatPage.loading')}</p>
                {:else}
                    <p class="muted">{t($locale, 'chatInspector.noCheckpoints')}</p>
                {/if}
            </section>
        {/if}

        {#if showWorktrees && selected && review?.isGitRepository && !failed && ownerKey === loadedOwner}
            <section class="collapsible-drawer" aria-label={t($locale, 'chatInspector.worktrees')}>
                {#key JSON.stringify([ownerKey, review.root])}
                    <WorkspaceWorktreesPanel conversationId={selected} root={review.root} active={location.active()}
                        {refreshToken} onchanged={() => void load(false)} />
                {/key}
            </section>
        {/if}

        {#if showVerify}
            <section class="collapsible-drawer verify-drawer" aria-label={t($locale, 'verifyRuntime.title')}>
                {#key ownerKey}
                    <HeterogeneousVerifyPanel conversationId={selected} repoRoot={loadedOwner === ownerKey && !failed && review?.isGitRepository ? review.root : ''} />
                {/key}
            </section>
        {/if}

        {#if showOrchestration && orchestrationRuns.length}
            <section class="collapsible-drawer" aria-label={t($locale, 'chatInspector.orchestrationTitle')}>
                {#each orchestrationRuns as run (run.id)}
                    <div class="orch-run">
                        <div class="orch-run-head">
                            <div class="orch-run-title">
                                <strong>{run.title}</strong>
                                <span class="badge">{formatOrchestrationStatus(run.status)}</span>
                            </div>
                            {#if run.status === 'running' || run.status === 'queued'}
                                <button
                                    type="button"
                                    class="compact-control"
                                    disabled={!!orchestrationBusyId || checkpointBusy || loadedOwner !== ownerKey}
                                    onclick={() => void runOrchestrationAction('cancel', run.id)}
                                >
                                    {t($locale, 'chatInspector.orchestrationCancel')}
                                </button>
                            {/if}
                        </div>
                        <ul class="orch-items">
                            {#each run.work_items as item (item.id)}
                                {@const diffEntry = workDiffs[item.id]}
                                <li class="orch-item">
                                    <div class="orch-item-row">
                                        <div class="orch-item-meta">
                                            <span class="orch-item-title">{item.title}</span>
                                            <span class="badge">{(item.role_kind ?? item.role) === 'expert' ? item.expert_name || t($locale, 'chatInspector.orchestrationExpert') : t($locale, 'chatInspector.orchestrationSubagent')}</span>
                                            <span class="badge">{formatOrchestrationBackend(item.backend)}</span>
                                            <span class="badge">{formatOrchestrationStatus(item.status)}</span>
                                            {#if item.branch}<code class="orch-branch">{item.branch}</code>{/if}
                                        </div>
                                        <div class="summary-actions">
                                            {#if item.branch}
                                                <button type="button" class="compact-control" onclick={() => void toggleWorkDiff(item.id)}>
                                                    {diffEntry ? t($locale, 'chatInspector.orchestrationHideDiff') : t($locale, 'chatInspector.orchestrationDiff')}
                                                </button>
                                            {/if}
                                            {#if item.status === 'ready_to_merge'}
                                                <button type="button" class="compact-control" disabled={editingBlocked} onclick={() => void runOrchestrationAction('merge', item.id)}>{t($locale, 'chatInspector.orchestrationMerge')}</button>
                                                <button type="button" class="compact-control" disabled={editingBlocked} onclick={() => void runOrchestrationAction('discard', item.id)}>{t($locale, 'chatInspector.orchestrationDiscard')}</button>
                                            {/if}
                                        </div>
                                    </div>
                                    {#if item.output_summary || item.summary}
                                        <p class="muted">{item.output_summary || item.summary}</p>
                                    {/if}
                                    {#if item.error}<p role="alert" class="error">{item.error}</p>{/if}
                                    {#if diffEntry === 'loading'}
                                        <p role="status" class="muted">{t($locale, 'chatPage.loading')}</p>
                                    {:else if diffEntry}
                                        {@const patchText = diffEntry.diff_patch || diffEntry.diff || ''}
                                        {@const statText = diffEntry.diff_stat || diffEntry.stat || ''}
                                        {@const statusText = diffEntry.git_status || ''}
                                        {@const verifyText = diffEntry.verify_output || ''}
                                        {@const displayDiff = [statText, patchText].filter(Boolean).join('\n\n') || statusText}
                                        {#if !diffEntry.ok || diffEntry.error}
                                            <p role="alert" class="error">{t($locale, 'chatInspector.diffUnavailable')}</p>
                                        {:else if displayDiff || verifyText}
                                            {#if displayDiff}
                                                <!-- svelte-ignore a11y_no_noninteractive_tabindex (Scrollable diff supports keyboard reading.) -->
                                                <pre class="orch-diff-pre" tabindex="0" role="region" aria-label={item.title}>{displayDiff}</pre>
                                            {/if}
                                            {#if verifyText}
                                                <!-- svelte-ignore a11y_no_noninteractive_tabindex (Scrollable diff supports keyboard reading.) -->
                                                <pre class="orch-diff-pre" tabindex="0" role="region" aria-label={item.title}>{verifyText}</pre>
                                            {/if}
                                        {:else}
                                            <p class="muted">{t($locale, 'chatInspector.noChanges')}</p>
                                        {/if}
                                    {/if}
                                </li>
                            {/each}
                        </ul>
                    </div>
                {/each}
            </section>
        {/if}

        {#if loading && !review}
            <div class="review-empty-card" role="status">
                <p class="muted">{t($locale, 'chatPage.loading')}</p>
            </div>
        {:else if failed}
            <div class="review-empty-card" role="alert">
                <p class="error">{t($locale, failed)}</p>
            </div>
        {:else if review}
            {#if review.isGitRepository === false}
                <!-- Non-Git Workspace File List -->
                <div class="non-git-card">
                    {#if review.files.length}
                        <ul class="workspace-files">
                            {#each review.files as file (file.path)}
                                <li>
                                    <span class="file-path">{file.path}</span>
                                    <span class="file-meta">
                                        {file.isDir ? t($locale, 'chatInspector.directory') : formatFileSize(file.size)}
                                    </span>
                                </li>
                            {/each}
                        </ul>
                    {:else}
                        <p class="muted">{t($locale, 'chatInspector.emptyWorkspace')}</p>
                    {/if}
                    {#if review.truncated}
                        <p role="status" class="muted">{t($locale, 'chatInspector.filesTruncated')}</p>
                    {/if}
                </div>
            {:else if !allFileRows.length && (review.staged.failed || review.unstaged.failed || review.truncated)}
                <div class="review-empty-card" role="alert">
                    <p class="error">{t($locale, review.truncated ? 'chatInspector.reviewTruncated' : 'chatInspector.diffUnavailable')}</p>
                </div>
            {:else if allFileRows.length === 0}
                <!-- Clean Empty State -->
                <div class="review-empty-card">
                    <p class="empty-title">{t($locale, 'chatInspector.noChanges')}</p>
                    <p class="muted">{review.root}</p>
                </div>
            {:else}
                {#if review.truncated}
                    <p role="status" class="status-banner">{t($locale, 'chatInspector.reviewTruncated')}</p>
                {/if}
                {#if review.staged.failed || review.unstaged.failed}
                    <p role="alert" class="status-banner error">{t($locale, 'chatInspector.diffUnavailable')}</p>
                {/if}

                <!-- Master-Detail Split Workbench -->
                <div class="review-workbench" class:stacked={!!onopen}>
                    <!-- Left Pane: File Tree / List -->
                    <aside class="file-list-pane" aria-label={t($locale, 'chatInspector.review')}>
                        <div class="file-search-bar">
                            <input
                                type="search"
                                class="file-search-input"
                                placeholder={t($locale, 'chatInspector.reviewSearchFiles')}
                                aria-label={t($locale, 'chatInspector.reviewSearchFiles')}
                                bind:value={searchQuery}
                            />
                        </div>

                        <div class="file-groups-scroll">
                            {#if groupedRows.length === 0}
                                <p class="file-list-empty">{t($locale, 'chatInspector.reviewNoMatchingFiles')}</p>
                            {:else}
                                {#each groupedRows as section (section.group)}
                                    <div class="file-group">
                                        <div class="file-group-head">
                                            <span>{t($locale, section.labelKey)}</span>
                                            <span class="file-group-count">{section.items.length}</span>
                                        </div>
                                        <ul class="file-group-list">
                                            {#each section.items as row (row.key)}
                                                {@const isSelected = activeFile?.key === row.key}
                                                <li>
                                                    <button
                                                        type="button"
                                                        class="file-row-btn"
                                                        class:selected={isSelected}
                                                        aria-current={isSelected ? 'true' : undefined}
                                                        onclick={() => (selectedFileKey = row.key)}
                                                    >
                                                        <span
                                                            class="git-status-badge"
                                                            data-tone={row.badge.tone}
                                                            title={t($locale, row.badge.statusKey)}
                                                        >
                                                            {row.badge.letter}
                                                        </span>
                                                        <span class="file-row-names">
                                                            <span class="file-row-name" title={row.path}>{row.fileName}</span>
                                                            {#if row.dirPath}
                                                                <span class="file-row-dir" title={row.dirPath}>{row.dirPath}</span>
                                                            {/if}
                                                        </span>
                                                        {#if row.additions > 0 || row.deletions > 0}
                                                            <span class="file-row-stats">
                                                                {#if row.additions > 0}<span class="stat-add">+{row.additions}</span>{/if}
                                                                {#if row.deletions > 0}<span class="stat-del">-{row.deletions}</span>{/if}
                                                            </span>
                                                        {/if}
                                                    </button>
                                                </li>
                                            {/each}
                                        </ul>
                                    </div>
                                {/each}
                            {/if}
                        </div>
                    </aside>

                    <!-- Right Pane: Structured Colored Diff Viewer -->
                    <div class="diff-viewer-pane">
                        {#if !activeFile}
                            <div class="diff-empty-state">
                                <p class="muted">{t($locale, 'chatInspector.reviewSelectFile')}</p>
                            </div>
                        {:else}
                            <div class="diff-sticky-header">
                                <div class="diff-header-identity">
                                    <span
                                        class="git-status-badge"
                                        data-tone={activeFile.badge.tone}
                                        title={t($locale, activeFile.badge.statusKey)}
                                    >
                                        {activeFile.badge.letter}
                                    </span>
                                    <code class="diff-header-path" title={activeFile.path}>
                                        {#if activeFile.diff?.oldPath && activeFile.diff.oldPath !== activeFile.path}
                                            {activeFile.diff.oldPath} → {activeFile.path}
                                        {:else}
                                            {activeFile.path}
                                        {/if}
                                    </code>
                                    {#if activeFile.additions > 0 || activeFile.deletions > 0}
                                        <span class="diff-header-stats">
                                            <span class="stat-add">+{activeFile.additions}</span>
                                            <span class="stat-del">-{activeFile.deletions}</span>
                                        </span>
                                    {/if}
                                </div>
                                <div class="diff-header-actions">
                                    <button type="button" class="diff-tool-btn" class:active={wrapLines} aria-pressed={wrapLines} aria-label={t($locale, 'chatInspector.reviewWrapLines')} title={t($locale, 'chatInspector.reviewWrapLines')} onclick={() => (wrapLines = !wrapLines)}>
                                        <svg aria-hidden="true" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.85" stroke-linecap="round" stroke-linejoin="round"><path d="M3 5h18M3 11h14a3.5 3.5 0 0 1 0 7h-5m3-3-3 3 3 3M3 18h4" /></svg>
                                    </button>
                                    {#if activeFile.diff?.rawText}
                                        <button type="button" class="diff-tool-btn" class:copied={copiedDiff} aria-label={t($locale, copiedDiff ? 'chatInspector.copied' : 'chatInspector.reviewCopyDiff')} title={t($locale, copiedDiff ? 'chatInspector.copied' : 'chatInspector.reviewCopyDiff')} onclick={() => void handleCopyActiveDiff()}>
                                            <svg aria-hidden="true" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width={copiedDiff ? '2.1' : '1.85'} stroke-linecap="round" stroke-linejoin="round">{#if copiedDiff}<path d="M20 6 9 17l-5-5" />{:else}<rect x="9" y="9" width="13" height="13" rx="2" /><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" />{/if}</svg>
                                        </button>
                                    {/if}
                                </div>
                            </div>
                            {#key activeFile.key}
                            <!-- svelte-ignore a11y_no_noninteractive_tabindex (Scrollable diff supports keyboard reading.) -->
                            <div class="diff-scroll-body" tabindex="0" role="region" aria-label={activeFile.path}>
                                {#if activeFile.group === 'untracked' && !activeFile.diff}
                                    <div class="diff-empty-state"><p class="muted">{t($locale, 'chatInspector.reviewUntrackedPreview')}</p></div>
                                {:else if activeFile.diff?.isBinary}
                                    <div class="diff-empty-state"><p class="muted">{t($locale, 'chatInspector.reviewBinaryFile')}</p></div>
                                {:else if !activeFile.diff || activeFile.diff.hunks.length === 0}
                                    <div class="diff-empty-state"><p class="muted">{t($locale, 'chatInspector.reviewNoDiffContent')}</p></div>
                                {:else}
                                    <WorkspaceDiffTable hunks={activeFile.diff.hunks} wrap={wrapLines} />
                                {/if}
                            </div>
                            {/key}
                        {/if}
                    </div>
                </div>
            {/if}
        {/if}
    {/if}
{/snippet}

<section
    class="workspace-review"
    class:embedded-review={!!onopen}
    aria-label={t($locale, 'chatInspector.review')}
>
    {#if onopen}
        <header class="review-header">
            <h2>{t($locale, 'chatInspector.review')}</h2>
            <button type="button" class="compact-control" onclick={onopen}>
                {t($locale, 'chatResource.openTab')}
            </button>
        </header>
        {@render reviewBody()}
    {:else}
        {#if !hostedInWorkspace}
            <header class="page-header review-page-header">
                <div>
                    <h1>{t($locale, 'chatInspector.review')}</h1>
                </div>
            </header>
        {/if}
        <div class="content review-page-content" class:hosted-in-workspace={hostedInWorkspace}>{@render reviewBody()}</div>
    {/if}
</section>

<style>
    .workspace-review { min-width: 0; max-width: 100%; overflow-x: clip; container-type: inline-size; }
    .review-page-header { padding-bottom: 12px; }
    .review-page-content { padding-top: 8px; gap: 14px; grid-template-columns: minmax(0, 1fr); min-width: 0; max-width: 100%; }
    .review-page-content.hosted-in-workspace { padding-top: 16px; }
    .embedded-review { display: grid; gap: 12px; }
    .review-header { display: flex; justify-content: space-between; align-items: center; gap: 12px; }
    .review-header h2 { margin: 0; font-size: 1rem; }

    /* Shared truncation, surfaces & flex rows */
    .workspace-path-text,
    .file-row-name,
    .file-row-dir,
    .diff-header-path { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .summary-bar,
    .collapsible-drawer,
    .review-workbench {
        border: 1px solid var(--glass-rim);
        border-radius: var(--radius-panel);
        background: color-mix(in srgb, var(--glass-bg) 86%, transparent);
        backdrop-filter: blur(20px) saturate(170%);
        -webkit-backdrop-filter: blur(20px) saturate(170%);
        box-shadow: var(--glass-inset-highlight), var(--surface-shadow);
        min-width: 0;
        max-width: 100%;
        box-sizing: border-box;
    }
    .summary-controls,
    .summary-drawer-toggles,
    .summary-actions,
    .orch-run-title,
    .orch-item-meta { display: flex; flex-wrap: wrap; align-items: center; }

    /* Top Summary Bar */
    .summary-bar { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 10px 14px; padding: 12px 16px; overflow: hidden; }
    .summary-left { display: flex; flex-wrap: wrap; align-items: center; gap: 10px; min-width: 0; max-width: 100%; flex: 1 1 220px; }
    .workspace-path-pill {
        display: inline-flex; align-items: center; gap: 7px; min-width: 0; max-width: 100%;
        padding: 4px 10px 4px 6px; border-radius: 999px; border: 1px solid var(--hairline);
        background: var(--surface-subtle); font-size: 12px;
    }
    .workspace-kind-tag {
        padding: 1px 7px; border-radius: 999px; background: var(--surface); border: 1px solid var(--hairline);
        font-size: 11px; font-weight: 600; color: var(--content); flex: none;
    }
    /* Keep the project name visible when its parent path is long. */
    .workspace-path-text { min-width: 0; font-size: 11.5px; color: var(--muted); direction: rtl; text-align: end; }
    .summary-stats { display: inline-flex; align-items: center; gap: 8px; font-size: 12.5px; font-variant-numeric: tabular-nums; white-space: nowrap; }
    .stat-files { font-weight: 600; color: var(--content); }
    .stat-add,
    .stat-del { font-weight: 600; font-family: var(--font-code, monospace); font-size: 12px; }
    .stat-add { color: var(--success); }
    .stat-del { color: var(--danger); }
    .summary-controls,
    .orch-run-title { gap: 8px; }
    .summary-drawer-toggles,
    .summary-actions,
    .orch-item-meta { gap: 6px; }
    .pill-toggle,
    .compact-control {
        min-height: 32px; min-width: 0; padding: 4px 11px; border-radius: 999px;
        font-size: 12px; font-weight: 500; display: inline-flex; align-items: center; gap: 6px;
    }
    .pill-toggle.active,
    .diff-tool-btn.active { background: var(--accent-subtle); border-color: var(--outline); color: var(--content); font-weight: 600; }
    :global(:root[data-appearance='dark']) .collapsible-drawer.verify-drawer {
        background: rgba(14, 19, 32, 0.78);
        border-color: rgba(129, 140, 248, 0.22);
    }
    :global(:root[data-appearance='dark']) .pill-toggle.active {
        background: rgba(59, 130, 246, 0.22);
        border-color: rgba(96, 165, 250, 0.55);
        color: #dbeafe;
    }
    .pill-count {
        display: inline-flex; align-items: center; justify-content: center; min-width: 18px; height: 18px;
        padding: 0 5px; border-radius: 999px; background: var(--surface-subtle); border: 1px solid var(--hairline);
        font-size: 11px; font-variant-numeric: tabular-nums; color: var(--muted);
    }
    .status-banner {
        margin: 0; padding: 8px 12px; border-radius: var(--radius-control);
        border: 1px solid var(--hairline); background: var(--surface); font-size: 12.5px; color: var(--muted);
    }
    .status-banner.error { color: var(--danger); border-color: var(--danger-border); background: var(--danger-bg); }

    /* Collapsible Drawers */
    .collapsible-drawer { display: grid; grid-template-columns: minmax(0, 1fr); gap: 10px; padding: 14px 16px; overflow: hidden; }
    .drawer-head { display: flex; align-items: center; gap: 8px; }
    .drawer-head h3 { margin: 0; font-size: 0.875rem; font-weight: 600; }
    .checkpoint-list,
    .workspace-files,
    .orch-items,
    .file-group-list { list-style: none; margin: 0; padding: 0; }
    .checkpoint-item,
    .workspace-files li {
        display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap;
        gap: 8px; padding-block: 8px; border-bottom: 1px solid var(--hairline); font-size: 13px;
    }
    .checkpoint-item:last-child,
    .workspace-files li:last-child { border-bottom: none; }
    .checkpoint-summary,
    .orch-branch { font-size: 11.5px; color: var(--muted); }
    .file-meta { color: var(--muted); font-size: 11.5px; white-space: nowrap; }

    /* Empty & Non-Git Cards */
    .review-empty-card.choose-conversation { justify-items: center; padding-block: clamp(36px, 10vh, 104px); background: transparent; border: 0; color: var(--muted); }
    .review-empty-card,
    .non-git-card {
        display: grid; gap: 8px; padding: 28px 20px; border: 1px dashed var(--dashed-border);
        border-radius: var(--radius-panel); background: var(--surface); text-align: center;
    }
    .non-git-card { text-align: left; border-style: solid; border-color: var(--glass-rim); padding: 14px 18px; }
    .empty-title { margin: 0; font-size: 0.9375rem; font-weight: 600; color: var(--content); }

    /* Master-Detail Split Workbench */
    .review-workbench { display: grid; grid-template-columns: minmax(250px, 310px) minmax(0, 1fr); overflow: hidden; min-height: 460px; max-height: calc(100dvh - 210px); }

    /* Left Pane */
    .file-list-pane { display: flex; flex-direction: column; min-width: 0; min-height: 0; border-inline-end: 1px solid var(--hairline); background: var(--surface-subtle); }
    .file-search-bar { padding: 10px; border-bottom: 1px solid var(--hairline); flex: none; }
    .file-search-input { min-height: 32px; padding: 5px 10px; font-size: 12.5px; border-radius: 10px; background: var(--surface-elevated); }
    .file-groups-scroll { flex: 1 1 auto; min-height: 0; overflow-y: auto; padding: 8px 6px 12px; display: flex; flex-direction: column; gap: 10px; }
    .file-list-empty { margin: 16px 10px; font-size: 12.5px; color: var(--muted); text-align: center; }
    .file-group,
    .file-group-list { display: flex; flex-direction: column; gap: 2px; }
    .file-group-head {
        display: flex; align-items: center; justify-content: space-between; padding: 4px 10px;
        font-size: 11px; font-weight: 650; text-transform: uppercase; letter-spacing: 0.03em; color: var(--muted);
    }
    .file-group-count { font-variant-numeric: tabular-nums; opacity: 0.8; }
    .file-row-btn {
        width: 100%; min-height: 36px; min-width: 0; padding: 6px 9px; border: 1px solid transparent;
        border-radius: 10px; background: transparent; display: flex; align-items: center; gap: 8px; text-align: left; cursor: pointer;
    }
    .file-row-btn:hover { background: var(--composer-pill-hover-bg); border-color: transparent; }
    .file-row-btn.selected { background: var(--surface-elevated); border-color: var(--hairline); box-shadow: var(--surface-shadow); }
    .file-row-names { flex: 1 1 auto; min-width: 0; display: flex; flex-direction: column; gap: 1px; }
    .file-row-name { font-size: 12.5px; font-weight: 550; color: var(--content); }
    .file-row-dir { font-size: 11px; color: var(--muted); }
    .file-row-stats { flex: none; display: inline-flex; align-items: center; gap: 4px; font-size: 11px; }

    /* Semantic Git Status Badges */
    .git-status-badge {
        --badge-tone: var(--muted);
        flex: none; display: inline-flex; align-items: center; justify-content: center;
        width: 20px; height: 20px; border-radius: 6px; font-family: var(--font-code, monospace);
        font-size: 11px; font-weight: 700; line-height: 1;
        color: var(--badge-tone);
        background: color-mix(in srgb, var(--badge-tone) 14%, transparent);
        border: 1px solid color-mix(in srgb, var(--badge-tone) 34%, transparent);
    }
    .git-status-badge[data-tone='modified'] { --badge-tone: var(--warning); }
    .git-status-badge[data-tone='added'],
    .git-status-badge[data-tone='untracked'] { --badge-tone: var(--success); }
    .git-status-badge[data-tone='deleted'],
    .git-status-badge[data-tone='conflicted'] { --badge-tone: var(--danger); }
    .git-status-badge[data-tone='renamed'] { --badge-tone: var(--info); }

    /* Right Pane: Diff Viewer */
    .diff-viewer-pane { display: flex; flex-direction: column; min-width: 0; min-height: 0; background: var(--canvas); }
    .diff-sticky-header {
        position: sticky; top: 0; z-index: 2; display: flex; flex-wrap: wrap; align-items: center;
        justify-content: space-between; gap: 8px 12px; padding: 10px 14px;
        border-bottom: 1px solid var(--hairline); background: var(--panel); flex: none;
    }
    .diff-header-identity { display: flex; align-items: center; gap: 8px; min-width: 0; flex: 1 1 200px; }
    .diff-header-path { font-size: 12.5px; font-weight: 550; color: var(--content); min-width: 0; }
    .diff-header-stats { display: inline-flex; align-items: center; gap: 5px; flex: none; }
    .diff-header-actions { display: flex; align-items: center; gap: 4px; flex: none; }
    .diff-tool-btn { display: inline-grid; place-items: center; width: 30px; min-width: 30px; min-height: max(30px, var(--control-hit-size, 30px)); padding: 0; border-radius: 7px; border: 1px solid transparent; background: transparent; box-shadow: none; color: var(--muted); cursor: pointer; transition: background-color 140ms ease, color 140ms ease; }
    .diff-tool-btn:hover, .diff-tool-btn:focus-visible, .diff-tool-btn[aria-pressed='true'] { color: var(--content); background: var(--composer-pill-hover-bg); }
    .diff-tool-btn.copied { color: var(--success); }
    @media (pointer: coarse) { .diff-tool-btn { width: 44px; min-width: 44px; min-height: 44px; } }
    .diff-scroll-body { flex: 1 1 auto; min-height: 0; overflow: auto; background: var(--canvas); }
    .diff-empty-state { padding: 40px 20px; text-align: center; font-size: 13px; }
    /* Orchestration */
    .badge {
        display: inline-flex; align-items: center; flex: none; padding: 2px 9px;
        border: 1px solid var(--glass-rim); border-radius: 999px; background: var(--surface-subtle);
        color: var(--muted); font-size: 11.5px; font-weight: 500; line-height: 1.4; white-space: nowrap;
    }
    .orch-run { display: grid; gap: 8px; padding-top: 8px; border-top: 1px solid var(--hairline); }
    .orch-run:first-of-type { border-top: none; padding-top: 0; }
    .orch-run-head,
    .orch-item-row { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 8px; }
    .orch-items { display: grid; gap: 8px; }
    .orch-item { display: grid; gap: 6px; padding-top: 6px; border-top: 1px solid var(--hairline); }
    .orch-item-meta { min-width: 0; }
    .orch-item-title { font-weight: 550; font-size: 13px; }
    .orch-diff-pre {
        max-height: 360px; overflow: auto; padding: 12px; border: 1px solid var(--hairline);
        border-radius: 12px; background: var(--surface-subtle); font: 12px/1.6 var(--font-code, monospace);
        white-space: pre; margin: 0;
    }
    .review-workbench.stacked { grid-template-columns: minmax(0, 1fr); max-height: none; }
    .review-workbench.stacked .file-list-pane { border-inline-end: none; border-bottom: 1px solid var(--hairline); max-height: 280px; }
    .review-workbench.stacked .diff-scroll-body { max-height: 60dvh; }
    @container (max-width: 760px) {
        .review-workbench { grid-template-columns: minmax(0, 1fr); max-height: none; }
        .file-list-pane { border-inline-end: none; border-bottom: 1px solid var(--hairline); max-height: 280px; }
        .diff-scroll-body { max-height: 60dvh; }
    }
    @container (max-width: 550px) {
        .summary-bar { padding: 10px 12px; }
        .summary-left, .summary-controls { gap: 6px; flex-basis: 100%; }
        .summary-actions, .summary-drawer-toggles { width: 100%; gap: 4px; }
        .summary-actions .compact-control, .pill-toggle {
            flex: 1; padding-inline: 6px; justify-content: center; overflow-wrap: anywhere; line-height: 1.25;
        }
        .summary-actions .review-refresh { flex: 0 0 44px; }
        .file-row-dir { direction: rtl; text-align: end; unicode-bidi: plaintext; }
        .collapsible-drawer { padding: 10px 12px; }
        .review-workbench { min-height: 0; }
        .file-list-pane { max-height: clamp(172px, 31dvh, 260px); }
        .diff-header-actions { flex-wrap: wrap; }
        .diff-sticky-header { padding: 8px 10px; }
    }
    @media (pointer: coarse), (max-width: 760px) {
        .pill-toggle,
        .compact-control,
        .diff-tool-btn,
        .file-row-btn { min-height: 44px; }
    }
</style>
