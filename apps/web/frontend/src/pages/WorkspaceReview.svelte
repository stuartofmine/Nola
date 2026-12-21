<script module lang="ts">
    import type { WorkspaceReview } from '../lib/workspaceReview';
    import type { OrchestrationRun, V2WorkspaceCheckpoint } from '../lib/v2Chat';

    interface ReviewCacheEntry {
        review: WorkspaceReview;
        checkpoints: V2WorkspaceCheckpoint[];
        orchestrationRuns: OrchestrationRun[];
    }

    const reviewCache = new Map<string, ReviewCacheEntry>();
    const MAX_REVIEW_CACHE = 5;

    function saveReviewCache(id: string, entry: ReviewCacheEntry) {
        reviewCache.delete(id);
        reviewCache.set(id, entry);
        if (reviewCache.size > MAX_REVIEW_CACHE) {
            const oldest = reviewCache.keys().next().value;
            if (oldest !== undefined) reviewCache.delete(oldest);
        }
    }
</script>

<script lang="ts">
    import { onDestroy, onMount, untrack } from 'svelte';
    import { api, errorMessage } from '../lib/api';
    import { parseInitializationSession } from '../lib/chatInitialization';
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
    import { parseWorkspaceReview } from '../lib/workspaceReview';
    import {
        cancelOrchestrationRun,
        discardOrchestrationWork,
        fetchOrchestrationRuns,
        fetchOrchestrationWorkDiff,
        listV2WorkspaceCheckpoints,
        mergeOrchestrationWork,
        redoV2Workspace,
        undoV2Workspace,
        type OrchestrationWorkDiff,
    } from '../lib/v2Chat';
    import WorkspaceWorktreesPanel from '../components/WorkspaceWorktreesPanel.svelte';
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

    const initialCache = untrack(() => (selected ? reviewCache.get(selected) : undefined));
    let confirmation: ConfirmationHandle;
    let review = $state<WorkspaceReview | null>(initialCache?.review ?? null);
    let loading = $state(false);
    let failed = $state(false);
    let checkpoints = $state<V2WorkspaceCheckpoint[]>(initialCache?.checkpoints ?? []);
    let orchestrationRuns = $state<OrchestrationRun[]>(initialCache?.orchestrationRuns ?? []);
    let loadedId = untrack(() => (initialCache ? selected : ''));
    let orchestrationBusyId = $state('');
    let orchestrationError = $state('');
    let orchestrationNotice = $state('');
    let workDiffs = $state<Record<string, OrchestrationWorkDiff | 'loading'>>({});
    let checkpointBusy = $state(false);
    let checkpointNotice = $state('');
    let checkpointError = $state('');
    let mounted = $state(false);
    let request: AbortController | null = null;
    let sequence = 0;

    // Workbench UI state
    let searchQuery = $state('');
    let selectedFileKey = $state<string | null>(null);
    let wrapLines = $state(false);
    let copiedDiff = $state(false);
    let copyTimer: ReturnType<typeof setTimeout> | undefined;
    let showCheckpoints = $state(false);
    let showWorktrees = $state(false);
    let showOrchestration = $state(false);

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

    async function load() {
        request?.abort();
        const controller = new AbortController();
        request = controller;
        const id = selected;
        const host = hostId;
        const epoch = ++sequence;
        const current = () =>
            mounted &&
            !controller.signal.aborted &&
            epoch === sequence &&
            id === selected &&
            host === hostId;
        if (id !== loadedId) {
            const cached = id ? reviewCache.get(id) : undefined;
            review = cached?.review ?? null;
            checkpoints = cached?.checkpoints ?? [];
            orchestrationRuns = cached?.orchestrationRuns ?? [];
            loadedId = id;
        }
        loading = true;
        failed = false;
        checkpointNotice = '';
        checkpointError = '';
        orchestrationError = '';
        orchestrationNotice = '';
        try {
            if (!id) {
                review = null;
                checkpoints = [];
                orchestrationRuns = [];
                loading = false;
                return;
            }
            const ownerHost =
                host ||
                parseInitializationSession(
                    await api('/api/web/session', { signal: controller.signal }),
                ).hostId;
            const [reviewResult, cpResult, orchResult] = await Promise.allSettled([
                api(`/api/chat/conversations/${encodeURIComponent(id)}/workspace-review`, {
                    signal: controller.signal,
                }),
                listV2WorkspaceCheckpoints(id, controller.signal),
                fetchOrchestrationRuns(id, controller.signal),
            ]);
            if (!current()) return;
            const nextCheckpoints = cpResult.status === 'fulfilled' ? cpResult.value : checkpoints;
            const nextOrch = orchResult.status === 'fulfilled' ? orchResult.value : orchestrationRuns;
            checkpoints = nextCheckpoints;
            orchestrationRuns = nextOrch;
            if (reviewResult.status === 'fulfilled') {
                const parsed = parseWorkspaceReview(reviewResult.value, ownerHost, id);
                review = parsed;
                saveReviewCache(id, { review: parsed, checkpoints: nextCheckpoints, orchestrationRuns: nextOrch });
            } else {
                failed = true;
            }
        } catch {
            if (current()) failed = true;
        } finally {
            if (current()) loading = false;
        }
    }

    async function runCheckpointAction(action: 'undo' | 'redo') {
        const id = selected;
        if (!id || checkpointBusy || (loading && !review) || !review?.isGitRepository) return;
        checkpointBusy = true;
        checkpointNotice = '';
        checkpointError = '';
        try {
            const res = action === 'undo' ? await undoV2Workspace(id) : await redoV2Workspace(id);
            if (!mounted || id !== selected) return;
            if (res.ok) {
                const notice =
                    res.message || t($locale, action === 'undo' ? 'chatInspector.undo' : 'chatInspector.redo');
                await load();
                if (mounted && id === selected) checkpointNotice = notice;
            } else {
                checkpointError = res.message || t($locale, 'chatInspector.reviewUnavailable');
            }
        } catch (cause) {
            if (mounted && id === selected) checkpointError = errorMessage(cause);
        } finally {
            if (mounted) checkpointBusy = false;
        }
    }

    async function toggleWorkDiff(workId: string) {
        if (workDiffs[workId]) {
            const next = { ...workDiffs };
            delete next[workId];
            workDiffs = next;
            return;
        }
        workDiffs = { ...workDiffs, [workId]: 'loading' };
        try {
            const diff = await fetchOrchestrationWorkDiff(workId);
            if (!mounted) return;
            workDiffs = { ...workDiffs, [workId]: diff };
        } catch (cause) {
            if (!mounted) return;
            workDiffs = {
                ...workDiffs,
                [workId]: { ok: false, work_id: workId, error: errorMessage(cause) },
            };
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
        if (orchestrationBusyId) return;
        const spec = ORCHESTRATION_ACTIONS[kind];
        if ('confirm' in spec) {
            const [title, description, confirmLabel] = spec.confirm;
            const approved = await confirmation.ask({
                title: t($locale, title),
                description: t($locale, description),
                confirmLabel: t($locale, confirmLabel),
                destructive: true,
            });
            if (!approved || !mounted) return;
        }
        orchestrationBusyId = targetId;
        orchestrationError = '';
        orchestrationNotice = '';
        try {
            const res = await spec.fn(targetId);
            if (!mounted) return;
            if (res.ok === false) {
                orchestrationError = res.error || t($locale, 'chatInspector.reviewUnavailable');
            } else {
                const notice = t($locale, spec.notice);
                await load();
                if (mounted) orchestrationNotice = notice;
            }
        } catch (cause) {
            if (mounted) orchestrationError = errorMessage(cause);
        } finally {
            if (mounted) orchestrationBusyId = '';
        }
    }

    async function handleCopyActiveDiff() {
        const raw = activeFile?.diff?.rawText;
        if (!raw) return;
        const ok = await copyTextToClipboard(raw);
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
            ++sequence;
            request?.abort();
        };
    });

    onDestroy(() => {
        clearTimeout(copyTimer);
    });

    $effect(() => {
        selected;
        hostId;
        if (mounted) void load();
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
        <div class="review-empty-card choose-conversation">
            <svg width="26" height="26" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M5 3h14a2 2 0 0 1 2 2v11a2 2 0 0 1-2 2H9l-6 4V5a2 2 0 0 1 2-2Z M8 8h8 M8 13h5"/>
            </svg>
            <p>{t($locale, 'chatPage.choose')}</p>
            <div class="actions start">
                <a class="button" href="/conversations">{t($locale, 'shell.conversations')}</a>
            </div>
        </div>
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
                        <code class="workspace-path-text">{review.root}</code>
                    </span>
                {/if}
                {#if review?.isGitRepository}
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
                    <button
                        type="button"
                        class="pill-toggle"
                        class:active={showCheckpoints}
                        aria-expanded={showCheckpoints}
                        onclick={() => (showCheckpoints = !showCheckpoints)}
                    >
                        <span>{t($locale, 'chatInspector.checkpoints')}</span>
                        {#if checkpoints.length}
                            <span class="pill-count">{checkpoints.length}</span>
                        {/if}
                    </button>
                    <button
                        type="button"
                        class="pill-toggle"
                        class:active={showWorktrees}
                        aria-expanded={showWorktrees}
                        onclick={() => (showWorktrees = !showWorktrees)}
                    >
                        <span>{t($locale, 'chatInspector.worktrees')}</span>
                    </button>
                    {#if orchestrationRuns.length}
                        <button
                            type="button"
                            class="pill-toggle"
                            class:active={showOrchestration}
                            aria-expanded={showOrchestration}
                            onclick={() => (showOrchestration = !showOrchestration)}
                        >
                            <span>{t($locale, 'chatInspector.orchestrationTitle')}</span>
                            <span class="pill-count">{orchestrationRuns.length}</span>
                        </button>
                    {/if}
                </div>

                <div class="summary-actions">
                    {#if review?.isGitRepository}
                        <button
                            type="button"
                            class="compact-control"
                            onclick={() => void runCheckpointAction('undo')}
                            disabled={(loading && !review) || checkpointBusy || !selected}
                        >
                            {t($locale, 'chatInspector.undo')}
                        </button>
                        <button
                            type="button"
                            class="compact-control"
                            onclick={() => void runCheckpointAction('redo')}
                            disabled={(loading && !review) || checkpointBusy || !selected}
                        >
                            {t($locale, 'chatInspector.redo')}
                        </button>
                    {/if}
                    <button
                        type="button"
                        class="compact-control"
                        onclick={() => void load()}
                        disabled={loading || !selected}
                    >
                        {t($locale, 'chatPage.refresh')}
                    </button>
                </div>
            </div>
        </div>

        {#if checkpointNotice}
            <p role="status" class="status-banner">{checkpointNotice}</p>
        {/if}
        {#if checkpointError}
            <p role="alert" class="status-banner error">{checkpointError}</p>
        {/if}
        {#if orchestrationNotice}
            <p role="status" class="status-banner">{orchestrationNotice}</p>
        {/if}
        {#if orchestrationError}
            <p role="alert" class="status-banner error">{orchestrationError}</p>
        {/if}

        <!-- Collapsible Drawers (never push diff below the fold by default) -->
        {#if showCheckpoints}
            <section class="collapsible-drawer" aria-label={t($locale, 'chatInspector.checkpoints')}>
                <div class="drawer-head">
                    <h3>{t($locale, 'chatInspector.checkpoints')}</h3>
                    {#if checkpoints.length}<span class="pill-count">{checkpoints.length}</span>{/if}
                </div>
                {#if checkpoints.length}
                    <ul class="checkpoint-list">
                        {#each checkpoints as cp (cp.id)}
                            <li class="checkpoint-item">
                                <span class="checkpoint-label">{cp.label}</span>
                                {#if cp.summary}<code class="checkpoint-summary">{cp.summary}</code>{/if}
                                {#if cp.createdAt}<span class="file-meta">{cp.createdAt}</span>{/if}
                            </li>
                        {/each}
                    </ul>
                {:else if !loading}
                    <p class="muted">{t($locale, 'chatInspector.noCheckpoints')}</p>
                {/if}
            </section>
        {/if}

        {#if showWorktrees}
            <section class="collapsible-drawer" aria-label={t($locale, 'chatInspector.worktrees')}>
                <WorkspaceWorktreesPanel onchanged={() => void load()} />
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
                                    disabled={!!orchestrationBusyId}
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
                                            <span class="badge">
                                                {(item.role_kind ?? item.role) === 'expert'
                                                    ? item.expert_name || t($locale, 'chatInspector.orchestrationExpert')
                                                    : t($locale, 'chatInspector.orchestrationSubagent')}
                                            </span>
                                            <span class="badge">{formatOrchestrationBackend(item.backend)}</span>
                                            <span class="badge">{formatOrchestrationStatus(item.status)}</span>
                                            {#if item.branch}<code class="orch-branch">{item.branch}</code>{/if}
                                        </div>
                                        <div class="summary-actions">
                                            {#if item.branch}
                                                <button
                                                    type="button"
                                                    class="compact-control"
                                                    onclick={() => void toggleWorkDiff(item.id)}
                                                >
                                                    {diffEntry
                                                        ? t($locale, 'chatInspector.orchestrationHideDiff')
                                                        : t($locale, 'chatInspector.orchestrationDiff')}
                                                </button>
                                            {/if}
                                            {#if item.status === 'ready_to_merge'}
                                                <button
                                                    type="button"
                                                    class="compact-control"
                                                    disabled={!!orchestrationBusyId}
                                                    onclick={() => void runOrchestrationAction('merge', item.id)}
                                                >
                                                    {t($locale, 'chatInspector.orchestrationMerge')}
                                                </button>
                                                <button
                                                    type="button"
                                                    class="compact-control"
                                                    disabled={!!orchestrationBusyId}
                                                    onclick={() => void runOrchestrationAction('discard', item.id)}
                                                >
                                                    {t($locale, 'chatInspector.orchestrationDiscard')}
                                                </button>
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
                                        {#if diffEntry.error}
                                            <p role="alert" class="error">{diffEntry.error}</p>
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
        {:else if failed && !review}
            <div class="review-empty-card" role="alert">
                <p class="error">{t($locale, 'chatInspector.reviewUnavailable')}</p>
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
                                    <button
                                        type="button"
                                        class="diff-tool-btn"
                                        class:active={wrapLines}
                                        aria-pressed={wrapLines}
                                        onclick={() => (wrapLines = !wrapLines)}
                                    >
                                        {t($locale, 'chatInspector.reviewWrapLines')}
                                    </button>
                                    {#if activeFile.diff?.rawText}
                                        <button
                                            type="button"
                                            class="diff-tool-btn"
                                            onclick={() => void handleCopyActiveDiff()}
                                        >
                                            {t($locale, copiedDiff ? 'chatInspector.copied' : 'chatInspector.reviewCopyDiff')}
                                        </button>
                                    {/if}
                                </div>
                            </div>

                            <!-- svelte-ignore a11y_no_noninteractive_tabindex (Scrollable diff supports keyboard reading.) -->
                            <div
                                class="diff-scroll-body"
                                class:wrap-lines={wrapLines}
                                tabindex="0"
                                role="region"
                                aria-label={activeFile.path}
                            >
                                {#if activeFile.group === 'untracked' && !activeFile.diff}
                                    <div class="diff-empty-state">
                                        <p class="muted">{t($locale, 'chatInspector.reviewUntrackedPreview')}</p>
                                    </div>
                                {:else if activeFile.diff?.isBinary}
                                    <div class="diff-empty-state">
                                        <p class="muted">{t($locale, 'chatInspector.reviewBinaryFile')}</p>
                                    </div>
                                {:else if !activeFile.diff || activeFile.diff.hunks.length === 0}
                                    <div class="diff-empty-state">
                                        <p class="muted">{t($locale, 'chatInspector.reviewNoDiffContent')}</p>
                                    </div>
                                {:else}
                                    <div class="diff-code-table" role="table">
                                        {#each activeFile.diff.hunks as hunk, hunkIdx (`${activeFile.key}-h-${hunkIdx}`)}
                                            <div class="diff-hunk-row" role="row">
                                                <span class="diff-hunk-gutter" aria-hidden="true">···</span>
                                                <code class="diff-hunk-header">{hunk.header}</code>
                                            </div>
                                            {#each hunk.lines as line, lineIdx (`${activeFile.key}-h-${hunkIdx}-l-${lineIdx}`)}
                                                <div class="diff-line" data-kind={line.kind} role="row">
                                                    <span
                                                        class="diff-ln diff-ln-old"
                                                        aria-label={t($locale, 'chatInspector.reviewOldLine')}
                                                    >
                                                        {line.oldLine ?? ''}
                                                    </span>
                                                    <span
                                                        class="diff-ln diff-ln-new"
                                                        aria-label={t($locale, 'chatInspector.reviewNewLine')}
                                                    >
                                                        {line.newLine ?? ''}
                                                    </span>
                                                    <span class="diff-sign" aria-hidden="true">
                                                        {line.kind === 'add' ? '+' : line.kind === 'delete' ? '-' : line.kind === 'meta' ? '\\' : ' '}
                                                    </span>
                                                    <span class="diff-code">{line.content || ' '}</span>
                                                </div>
                                            {/each}
                                        {/each}
                                    </div>
                                {/if}
                            </div>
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
    .workspace-review { min-width: 0; }
    .review-page-header { padding-bottom: 12px; }
    .review-page-content { padding-top: 8px; gap: 14px; }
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
    .review-workbench { border: 1px solid var(--glass-rim); border-radius: var(--radius-panel); background: var(--surface); }
    .summary-controls,
    .summary-drawer-toggles,
    .summary-actions,
    .orch-run-title,
    .orch-item-meta { display: flex; flex-wrap: wrap; align-items: center; }

    /* Top Summary Bar */
    .summary-bar { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 10px 14px; padding: 12px 16px; }
    .summary-left { display: flex; flex-wrap: wrap; align-items: center; gap: 10px; min-width: 0; flex: 1 1 260px; }
    .workspace-path-pill {
        display: inline-flex; align-items: center; gap: 7px; min-width: 0; max-width: 100%;
        padding: 4px 10px 4px 6px; border-radius: 999px; border: 1px solid var(--hairline);
        background: var(--surface-subtle); font-size: 12px;
    }
    .workspace-kind-tag {
        padding: 1px 7px; border-radius: 999px; background: var(--surface); border: 1px solid var(--hairline);
        font-size: 11px; font-weight: 600; color: var(--content); flex: none;
    }
    .workspace-path-text { min-width: 0; font-size: 11.5px; color: var(--muted); }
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
    .collapsible-drawer { display: grid; gap: 10px; padding: 14px 16px; }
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
    .diff-header-actions { display: flex; align-items: center; gap: 6px; flex: none; }
    .diff-tool-btn { min-height: 28px; min-width: 0; padding: 3px 10px; border-radius: 8px; font-size: 11.5px; font-weight: 500; }
    .diff-scroll-body { flex: 1 1 auto; min-height: 0; overflow: auto; background: var(--canvas); }
    .diff-empty-state { padding: 40px 20px; text-align: center; font-size: 13px; }
    .diff-code-table { display: flex; flex-direction: column; width: max-content; min-width: 100%; font-family: var(--font-code, monospace); font-size: 12px; line-height: 1.62; }
    .diff-scroll-body.wrap-lines .diff-code-table { width: 100%; }
    .diff-hunk-row {
        display: flex; align-items: center; gap: 10px; padding: 4px 12px;
        background: color-mix(in srgb, var(--info) 8%, var(--surface-subtle));
        border-block: 1px solid var(--hairline); color: var(--muted); font-size: 11.5px;
    }
    .diff-hunk-gutter { width: 88px; flex: none; text-align: center; opacity: 0.6; user-select: none; }
    .diff-hunk-header { color: var(--info); font-size: 11.5px; white-space: pre; }
    .diff-scroll-body.wrap-lines .diff-hunk-header { white-space: pre-wrap; overflow-wrap: anywhere; }
    .diff-line { display: flex; align-items: stretch; min-width: 100%; }
    .diff-line[data-kind='add'] { background: color-mix(in srgb, var(--success) 11%, transparent); }
    .diff-line[data-kind='delete'] { background: color-mix(in srgb, var(--danger) 11%, transparent); }
    .diff-line[data-kind='meta'] { background: var(--surface-subtle); color: var(--muted); font-style: italic; }
    .diff-ln {
        width: 44px; flex: none; padding: 0 7px; text-align: right; color: var(--ink-muted, var(--muted));
        font-size: 11px; font-variant-numeric: tabular-nums; user-select: none; border-inline-end: 1px solid var(--hairline);
    }
    .diff-sign { width: 22px; flex: none; text-align: center; user-select: none; font-weight: 600; color: var(--muted); }
    .diff-line[data-kind='add'] .diff-sign { color: var(--success); }
    .diff-line[data-kind='delete'] .diff-sign { color: var(--danger); }
    .diff-code { flex: 1 1 auto; padding: 0 12px 0 4px; white-space: pre; color: var(--content); }
    .diff-scroll-body.wrap-lines .diff-code { white-space: pre-wrap; overflow-wrap: anywhere; }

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
    @media (max-width: 899px) {
        .review-workbench { grid-template-columns: minmax(0, 1fr); max-height: none; }
        .file-list-pane { border-inline-end: none; border-bottom: 1px solid var(--hairline); max-height: 280px; }
        .diff-scroll-body { max-height: 60dvh; }
    }
    @media (max-width: 760px) {
        .diff-ln { width: 34px; padding: 0 4px; }
        .diff-sign { width: 18px; }
        .diff-hunk-gutter { width: 68px; }
    }
    @media (pointer: coarse), (max-width: 760px) {
        .pill-toggle,
        .compact-control,
        .diff-tool-btn,
        .file-row-btn { min-height: 44px; }
    }
</style>
