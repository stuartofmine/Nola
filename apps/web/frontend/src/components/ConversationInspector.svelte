<script lang="ts">
    import { onCoreChange } from '../lib/changes';
    import ConversationGoalPanel from './ConversationGoalPanel.svelte';
    import { sourceKindLabel } from '../lib/sourceKindLabel';
    import { onDestroy, tick, untrack } from 'svelte';
    import { locale, localizedToolName, t, type Locale } from '../lib/i18n';
    import { slideTabs } from '../lib/slideTabs';
    import { api, errorMessage, isAbortError } from '../lib/api';
    import { copyTextToClipboard } from '../lib/clipboard';
    import { pushToast } from '../lib/toast';
    import {
        compactV2Conversation,
        formatTaskExecutionTarget,
        getV2ConversationConfiguration,
        getV2ConversationPlan,
        getV2WorkspaceReview,
        indexV2DataSource,
        isActiveBackgroundTask,
        listV2ConversationDataSources,
        listV2WorkspaceCheckpoints,
        restoreV2WorkspaceCheckpoint,
        patchV2ConversationConfiguration,
        changeWorkspaceHistory,
        setV2ConversationDataSource,
        sleepWithAbort,
        stopV2ConversationTask,
        subscribeV2ConversationTasks,
        updateV2ConversationPlan,
        type V2ContextBreakdown,
        type V2ConversationPlan,
        type V2DataSourceItem,
        type V2Message,
        type V2SubagentTask,
        type V2TokenUsage,
        type V2WorkspaceCheckpoint,
    } from '../lib/v2Chat';
    import { verifyOsName, verifyCapabilityName } from '../lib/verifyNodes';
    import VerifyAssignmentDetails from './VerifyAssignmentDetails.svelte';
    import {
        buildDonutModel,
        classifyCacheHitRate,
        formatCompactTokens,
        type ContextSegmentKey,
    } from '../lib/contextBreakdown';
    import InspectorArtifactsPanel from './InspectorArtifactsPanel.svelte';
    import InspectorBrowserPanel from './InspectorBrowserPanel.svelte';
    import InspectorRecallPanel from './InspectorRecallPanel.svelte';
    import PrototypeIcon from './PrototypeIcon.svelte';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import { workspaceErrorKey, type WorkspaceReview } from '../lib/workspaceReview';
    import WorkspaceWorktreesPanel from './WorkspaceWorktreesPanel.svelte';
    import { trapTab } from '../lib/workspaceLayout';
    import type { InspectorPreviewItem } from '../lib/inspectorPreview';
    import {
        INSPECTOR_REGIONS,
        normalizeInspectorTab,
        type InspectorRegion,
        type LegacyInspectorTab,
    } from '../lib/inspectorTabs';
    import {
        CONVERSATION_CAPABILITY_GROUPS,
        fetchConversationAccess,
        isCapabilityAllowed,
        isConversationAccessOverridden,
        isNotFoundApiError,
        patchConversationAccess,
        type ConversationAccessSnapshot,
    } from '../lib/securityPolicy';

    let {
        conversationId,
        hostId,
        hasBot = false,
        goalInput,
        ongoalinput,
        messages,
        usage,
        streaming = false,
        width,
        overlay = false,
        initialTab = 'tasks',
        plan: effectivePlan,
        historySequence,
        contextBreakdown = null,
        executionEngineLabel = '',
        previewItem = null,
        onclearpreview,
        onclose,
        ontabchange,
        onopenPage,
        oncompacted,
        onplanchange,
    }: {
        conversationId: string | null;
        hostId?: string;
        hasBot?: boolean;
        goalInput?: { owner: string; text: string; consume: () => void } | null;
        ongoalinput?: (used: NonNullable<typeof goalInput>) => void;
        messages: V2Message[];
        usage: V2TokenUsage;
        streaming?: boolean;
        width?: number;
        overlay?: boolean;
        initialTab?: LegacyInspectorTab;
        plan: V2ConversationPlan;
        historySequence: number | null;
        contextBreakdown?: V2ContextBreakdown | null;
        executionEngineLabel?: string;
        previewItem?: InspectorPreviewItem | null;
        onclearpreview?: () => void;
        onclose: () => void;
        ontabchange?: (tab: InspectorRegion) => void;
        onopenPage?: (path: string) => void;
        oncompacted?: () => void;
        onplanchange: (next: V2ConversationPlan) => void;
    } = $props();

    interface BotContextSnapshot {
        text: string;
        estimated_tokens: number;
        memory_tokens: number;
        memory_budget: number;
        truncated: string[];
        unreadable: string[];
    }
    let expandedBot = $state<string | null>(null);
    let botContext = $state<BotContextSnapshot | null | undefined>();
    let botReadFailed = $state(false);
    $effect(() => {
        const id = conversationId;
        botContext = undefined;
        botReadFailed = false;
        if (!hasBot || !id || expandedBot !== id || activeTab !== 'context') return;
        // Request again on turn boundaries, never on each streaming delta.
        const running = streaming;
        const controller = new AbortController();
        const { signal } = controller;
        void api<{context: BotContextSnapshot | null}>(`/api/bots/context/latest?conversation_id=${encodeURIComponent(id)}`, { signal })
            .then(result => {
                if (!signal.aborted && running === streaming) botContext = result.context;
            }).catch(() => {
                if (!signal.aborted) botReadFailed = true;
            });
        return () => controller.abort();
    });


    let activeTab = $state<InspectorRegion>('tasks');
    let visitedTabs = $state<Record<InspectorRegion, boolean>>({ tasks: true, artifacts: false, context: false });
    let knowledgeSubTab = $state<'points' | 'wiki' | 'recall'>('points');
    let accessSectionOpen = $state(true);
    let memoryEnabledOverride = $state<boolean | null>(null);
    let useRetrieval = $state<boolean>(true);
    let workingContextSaving = $state(false);
    let workingContextError = $state('');

    function setActiveTab(next: InspectorRegion) {
        if (activeTab === next) return;
        activeTab = next;
        visitedTabs[next] = true;
        ontabchange?.(next);
    }

    $effect(() => {
        if (!initialTab) return;
        const normalized = normalizeInspectorTab(initialTab);
        if (untrack(() => activeTab) !== normalized) localPreview = null;
        activeTab = normalized;
        visitedTabs[normalized] = true;
        if (initialTab === 'recall') knowledgeSubTab = 'recall';
        if (initialTab === 'knowledge') knowledgeSubTab = 'points';
    });
    let refreshToken = $state(0);
    let localPreview = $state<InspectorPreviewItem | null>(null);
    let previewCopied = $state(false);
    let previewImageDims = $state<{ width: number; height: number } | null>(null);
    const activePreview = $derived(previewItem ?? localPreview);

    const effectiveCacheHitRate = $derived(
        usage.usage_reported && usage.input_tokens > 0 ? usage.cache_hit_rate : null,
    );
    const cacheHitTier = $derived(classifyCacheHitRate(effectiveCacheHitRate, usage.input_tokens));
    const donutModel = $derived(contextBreakdown && buildDonutModel(contextBreakdown, 40));
    const displayedPercent = $derived.by(() => {
        const percent = donutModel?.usedPercent ?? 0;
        if (percent > 0 && percent < 0.1) return '<0.1';
        return percent.toLocaleString($locale, { maximumFractionDigits: percent < 10 ? 1 : 0 });
    });
    const segmentLabels: Record<ContextSegmentKey, string> = {
        system: 'chatInspector.contextSegmentSystem',
        tools: 'chatInspector.contextSegmentTools',
        memory: 'chatInspector.contextSegmentMemory',
        history: 'chatInspector.contextSegmentHistory',
        reserved: 'chatInspector.contextSegmentReserved',
        remaining: 'chatInspector.contextSegmentRemaining',
    };

    const TASK_STATUS_KEYS: Record<string, string> = {
        completed: 'chatPage.toolCompleted', done: 'chatPage.toolCompleted',
        failed: 'chatPage.toolFailed', error: 'chatPage.toolFailed',
        running: 'chatPage.toolRunning', executing: 'chatPage.toolRunning', in_progress: 'chatPage.toolRunning',
        pending: 'chatPage.toolPending', waiting: 'chatPage.toolPending',
        paused: 'chatActivity.goalPaused', needs_user: 'chatActivity.goalNeeds_user',
        scheduled: 'chatInspector.goalScheduled', queued: 'chatPage.stateQueued',
        cancelled: 'chatPage.toolCancelled', canceled: 'chatPage.toolCancelled',
    };
    const localizeTaskStatus = (status: string, currentLocale: Locale, waitingForCoordinator = false) => {
        if (status === 'running' && waitingForCoordinator) return t(currentLocale, 'verifyRuntime.waitingForCoordinator');
        const key = TASK_STATUS_KEYS[status.toLowerCase()];
        return key ? t(currentLocale, key) : status;
    };
    const verificationRun = (task: V2SubagentTask) =>
        task.id.startsWith('vj_') && task.parentId?.startsWith('vr_') ? task.parentId : null;
    function taskDetail(task: V2SubagentTask) {
        if (task.detail === task.title) return;
        // Older workers send a literal "running" on lease renewal, even while waiting.
        if (task.status === 'running' && task.detail === task.status && verificationRun(task)) return;
        return task.detail;
    }

    $effect(() => {
        activePreview?.imageUrl;
        previewImageDims = null;
    });

    let previewTrigger: HTMLElement | null = null;
    async function openInlinePreview(item: InspectorPreviewItem) {
        previewTrigger = document.activeElement instanceof HTMLElement && drawerEl?.contains(document.activeElement)
            ? document.activeElement : null;
        onclearpreview?.();
        localPreview = item;
        previewCopied = false;
        await tick();
        drawerEl?.querySelector<HTMLElement>('.preview-header-title button')?.focus({ preventScroll: true });
    }

    let previewCopyTimer: ReturnType<typeof setTimeout> | undefined;

    async function closeInlinePreview() {
        clearTimeout(previewCopyTimer);
        previewCopyTimer = undefined;
        localPreview = null;
        previewCopied = false;
        onclearpreview?.();
        await tick();
        const target = previewTrigger?.isConnected ? previewTrigger : drawerEl?.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]');
        previewTrigger = null;
        target?.focus({ preventScroll: true });
    }

    async function copyPreviewContent(item: InspectorPreviewItem) {
        const value = item.text ?? item.path ?? item.pdfUrl ?? item.title;
        const ok = await copyTextToClipboard(value);
        if (!ok) {
            clearTimeout(previewCopyTimer);
            previewCopyTimer = undefined;
            previewCopied = false;
            pushToast(t($locale, 'chatPage.copyFailed'), 'error');
            return;
        }
        previewCopied = true;
        clearTimeout(previewCopyTimer);
        previewCopyTimer = setTimeout(() => {
            previewCopyTimer = undefined;
            if (!disposed) previewCopied = false;
        }, 1600);
    }

    const inspectorTabs = INSPECTOR_REGIONS;

    function handleTabKeydown(event: KeyboardEvent & { currentTarget: HTMLButtonElement }) {
        if (event.defaultPrevented || event.isComposing || event.keyCode === 229 || event.altKey || event.ctrlKey || event.metaKey) return;
        const tabs = Array.from(event.currentTarget.parentElement?.querySelectorAll<HTMLButtonElement>(':scope > [role="tab"]') ?? []);
        const index = tabs.indexOf(event.currentTarget);
        if (index < 0) return;
        let next: number;
        switch (event.key) {
            case 'ArrowRight': next = (index + 1) % tabs.length; break;
            case 'ArrowLeft': next = (index + tabs.length - 1) % tabs.length; break;
            case 'Home': next = 0; break;
            case 'End': next = tabs.length - 1; break;
            default: return;
        }
        event.preventDefault();
        const target = tabs[next];
        target.focus({ preventScroll: true });
        if (index !== next) target.click();
        target.scrollIntoView({ block: 'nearest', inline: 'nearest' });
    }

    // Tab 1: Plan Mode, Goal & Live Subagent Tasks
    let planBusy = $state(false);
    let planError = $state('');
    let displayedTasks = $state<V2SubagentTask[]>([]);
    let stoppingTaskIds = $state<Set<string>>(new Set());
    let taskError = $state('');
    let taskFeedOffline = $state(false);

    let selectedFocusTaskId = $state<string | null>(null);

    const realSubagentTasks = $derived.by(() =>
        displayedTasks.filter(task => (task.kind ?? '').toLowerCase() !== 'todo').map(task =>
            task.verifyCheckNumber && !task.assignment?.name
                ? { ...task, title: t($locale, 'verifyRuntime.numberedCheck', { number: task.verifyCheckNumber }) } : task),
    );
    const activeSubagentTasks = $derived.by(() =>
        realSubagentTasks.filter(isActiveBackgroundTask),
    );
    const activePlanStep = $derived.by(
        () =>
            effectivePlan.steps.find(s => ['in_progress', 'running'].includes((s.status ?? '').toLowerCase())) ??
            effectivePlan.steps.find(s => ['pending', 'queued', ''].includes((s.status ?? '').toLowerCase())) ??
            null,
    );
    const completedPlanSteps = $derived.by(
        () => effectivePlan.steps.filter(s => ['completed', 'done'].includes((s.status ?? '').toLowerCase())).length,
    );
    const focusedTask = $derived.by(() => {
        if (selectedFocusTaskId) {
            const explicit = realSubagentTasks.find(item => item.id === selectedFocusTaskId);
            if (explicit) return explicit;
        }
        return activeSubagentTasks[0] ?? null;
    });
    const currentFocusHeadline = $derived.by(() => {
        if (focusedTask) return focusedTask.title;
        if (activePlanStep) return activePlanStep.title;
        return streaming ? t($locale, 'chatPage.toolRunning') : t($locale, 'chatInspector.noLiveTasks');
    });
    const currentFocusSubtitle = $derived(focusedTask && taskDetail(focusedTask));
    const currentFocusStatus = $derived.by(() => {
        if (focusedTask) return focusedTask.status;
        if (activePlanStep?.status) return activePlanStep.status;
        if (streaming) return 'running';
        return 'idle';
    });

    // Tab 2: Diff, Checkpoints & Worktrees
    let reviewConfirmation: ConfirmationHandle;
    let showWorktrees = $state(false), checkpointsFailed = $state(false);
    let diffSnapshot = $state.raw<WorkspaceReview | null>(null);
    let checkpointsLoading = $state(false);
    const reviewFailed = $derived(diffSnapshot?.failed || diffSnapshot?.staged.failed || diffSnapshot?.unstaged.failed);
    let checkpoints = $state<V2WorkspaceCheckpoint[]>([]);
    let diffLoading = $state(false);
    let diffBusy = $state(false);
    let diffNotice = $state('');
    let diffError = $state('');

    // Tab 3: Context & Cache
    let compacting = $state(false);
    let compactNotice = $state('');
    let compactError = $state('');

    // Session Access Overrides (per-conversation capability toggles)
    let conversationAccess = $state<ConversationAccessSnapshot | null>(null);
    let accessLoading = $state(false);
    let accessSaving = $state(false);
    let accessError = $state('');
    const accessOverridden = $derived(isConversationAccessOverridden(conversationAccess));

    // Tab 4: Data Sources + Index Now
    let dataSources = $state<V2DataSourceItem[]>([]);
    let dataSourcesLoading = $state(false);
    let dataSourcesSaving = $state(false);
    let indexingSourceIds = $state<Record<string, boolean>>({});
    let dataSourcesNotice = $state('');
    let dataSourcesError = $state('');

    // Tab 5: Knowledge (key points and wiki kept strictly separate)
    let keyPointsDraft = $state('');
    let savedKeyPoints = $state('');
    let wikiDraft = $state('');
    let savedWiki = $state('');
    let knowledgeLoading = $state(false);
    let knowledgeLoaded = $state(false);
    let knowledgeSaving = $state(false);
    let knowledgeNotice = $state('');
    let knowledgeError = $state('');

    let disposed = false;
    let tabController: AbortController | null = null;
    let tasksSseController: AbortController | null = null;
    let actionController: AbortController | null = null;
    let dataSourcesSaveController: AbortController | null = null;

    const actionTokens = {
        plan: 0,
        diffLoad: 0,
        diffAction: 0,
        compact: 0,
        dataSourcesLoad: 0,
        dataSourcesSave: 0,
        knowledgeLoad: 0,
        knowledgeSave: 0,
        accessLoad: 0,
        accessSave: 0,
    };

    function resetConversationTransientState() {
        actionController?.abort();
        actionController = null;
        dataSourcesSaveController?.abort();
        dataSourcesSaveController = null;
        for (const k of Object.keys(actionTokens) as Array<keyof typeof actionTokens>) actionTokens[k]++;
        planBusy = diffLoading = diffBusy = compacting = false;
        dataSourcesLoading = dataSourcesSaving = knowledgeLoading = knowledgeLoaded = knowledgeSaving = accessLoading = accessSaving = false;
        stoppingTaskIds = new Set();
        conversationAccess = selectedFocusTaskId = diffSnapshot = null;
        displayedTasks = [];
        taskFeedOffline = false;
        checkpoints = [];
        checkpointsFailed = checkpointsLoading = showWorktrees = false;
        dataSources = [];
        accessError = planError = taskError = diffNotice = diffError = compactNotice = compactError = dataSourcesNotice = dataSourcesError = savedKeyPoints = keyPointsDraft = savedWiki = wikiDraft = knowledgeNotice = knowledgeError = '';
    }

    function nextActionSignal(): AbortSignal {
        actionController?.abort();
        actionController = new AbortController();
        return actionController.signal;
    }

    function nextTabSignal(): AbortSignal {
        tabController?.abort();
        tabController = new AbortController();
        return tabController.signal;
    }

    onDestroy(() => {
        disposed = true;
        clearTimeout(previewCopyTimer);
        previewCopyTimer = undefined;
        tabController?.abort();
        tabController = null;
        tasksSseController?.abort();
        tasksSseController = null;
        actionController?.abort();
        actionController = null;
        dataSourcesSaveController?.abort();
        dataSourcesSaveController = null;
    });

    // Keep checklist items out of the agent hierarchy. Limit visual indentation,
    // never the task count or depth of restored delegation chains.
    const taskRows = $derived.by(() => {
        const byId = new Map(realSubagentTasks.map(task => [task.id, task]));
        const children = new Map<string, V2SubagentTask[]>();
        const roots: V2SubagentTask[] = [];
        for (const task of byId.values()) {
            if (task.parentId && task.parentId !== task.id && byId.has(task.parentId)) {
                const list = children.get(task.parentId);
                if (list) list.push(task);
                else children.set(task.parentId, [task]);
            } else roots.push(task);
        }
        const visited = new Set<string>();
        const rows: { item: V2SubagentTask; depth: number; parent?: string }[] = [];
        function visit(first: V2SubagentTask) {
            const stack = [{ item: first, depth: 0 }];
            while (stack.length) {
                const row = stack.pop()!;
                const id = row.item.id;
                if (visited.has(id)) continue;
                visited.add(id);
                rows.push({ ...row, parent: row.depth ? byId.get(row.item.parentId ?? '')?.title : undefined });
                const nested = children.get(id);
                if (!nested) continue;
                for (let index = nested.length - 1; index >= 0; index--) {
                    stack.push({ item: nested[index], depth: Math.min(4, row.depth + 1) });
                }
            }
        }
        for (const task of roots) visit(task);
        for (const task of byId.values()) if (!visited.has(task.id)) visit(task);
        return rows;
    });
    const checklist = $derived.by(() => {
        const planIds = new Set(effectivePlan.steps.map(row => row.id));
        const rows = displayedTasks.filter(row => row.kind?.toLowerCase() === 'todo' && !planIds.has(row.id));
        return Array.from(new Map(rows.map(row => [row.id, row])).values());
    });

    const knowledgePointCount = $derived.by(() => {
        const text = keyPointsDraft.trim();
        if (!text) return 0;
        return text
            .split('\n')
            .map(line => line.trim())
            .filter(line => line.length > 0 && !line.startsWith('#')).length;
    });

    // Participants (active experts) and read-only Expert Child History derived from transcript
    const conversationParticipants = $derived.by(() => {
        const byKey = new Map<string, { id: string; name: string; role?: string; modelId?: string; count: number }>();
        const add = (key: string | undefined, name: string | undefined, role?: string, modelId?: string) => {
            if (!key) return;
            const existing = byKey.get(key);
            if (existing) {
                existing.count++;
                if (!existing.role && role) existing.role = role;
                if (!existing.modelId && modelId) existing.modelId = modelId;
            } else {
                byKey.set(key, { id: key, name: name || key, role, modelId, count: 1 });
            }
        };
        for (const msg of messages) {
            for (const m of msg.expertMentions ?? []) add(m.id || m.name, m.name || m.id);
            if (msg.expertName || msg.expertId) add(msg.expertId || msg.expertName, msg.expertName, undefined, msg.modelId);
            for (const r of msg.expertReplies ?? []) add(r.expertId || r.expertName, r.expertName, r.role, r.modelId);
        }
        return Array.from(byKey.values());
    });

    const expertChildHistory = $derived.by(() => {
        const items: Array<{
            id: string;
            expertName: string;
            role?: string;
            status?: string;
            content: string;
            modelId?: string;
        }> = [];
        for (const msg of messages) {
            const replies = msg.expertReplies ?? [];
            for (let idx = 0; idx < replies.length; idx++) {
                const reply = replies[idx];
                items.push({
                    id: `${msg.id}:exp:${reply.expertId ?? reply.expertName}:${idx}`,
                    expertName: reply.expertName || reply.expertId || 'Expert',
                    role: reply.role,
                    status: reply.status,
                    content: reply.content || reply.error || '',
                    modelId: reply.modelId,
                });
            }
        }
        return items;
    });

    const knowledgeDirty = $derived(keyPointsDraft !== savedKeyPoints || wikiDraft !== savedWiki);
    async function loadPlan(convId: string, signal: AbortSignal) {
        if (untrack(() => planBusy)) return;
        const token = actionTokens.plan;
        planError = '';
        try {
            const result = await getV2ConversationPlan(convId, signal);
            if (!disposed && !signal.aborted && token === actionTokens.plan && conversationId === convId) {
                onplanchange(result);
            }
        } catch (cause) {
            if (!disposed && !signal.aborted && !isAbortError(cause) && token === actionTokens.plan && conversationId === convId) {
                planError = errorMessage(cause);
            }
        }
    }

    function connectTasksEvents(convId: string) {
        tasksSseController?.abort();
        const controller = new AbortController();
        tasksSseController = controller;
        const signal = controller.signal;
        taskFeedOffline = false;
        const MAX_RECONNECT_ATTEMPTS = 8;
        void (async () => {
            let attempt = 0;
            let cursor = untrack(() => historySequence) ?? 0;
            while (!disposed && !signal.aborted && conversationId === convId) {
                let receivedEvent = false;
                try {
                    await subscribeV2ConversationTasks(
                        convId,
                        cursor,
                        (items, nextCursor) => {
                            if (disposed || signal.aborted || conversationId !== convId) return;
                            receivedEvent = true;
                            attempt = 0;
                            cursor = nextCursor;
                            displayedTasks = items;
                            taskFeedOffline = false;
                            if (selectedFocusTaskId && !items.some(item => item.id === selectedFocusTaskId)) {
                                selectedFocusTaskId = null;
                            }
                        },
                        signal,
                    );
                } catch (cause) {
                    if (disposed || signal.aborted || isAbortError(cause)) return;
                }
                if (disposed || signal.aborted || conversationId !== convId) return;
                if (!receivedEvent) attempt++;
                if (attempt >= 2) taskFeedOffline = true;
                if (attempt > MAX_RECONNECT_ATTEMPTS) return;
                const delayMs = Math.min(15000, 1000 * Math.pow(2, Math.max(0, attempt - 1)));
                try {
                    await sleepWithAbort(delayMs, signal);
                } catch {
                    return;
                }
            }
        })();
    }

    async function handleStopTask(task: V2SubagentTask) {
        if (!conversationId || stoppingTaskIds.has(task.id)) return;
        const convId = conversationId;
        const nextStopping = new Set(stoppingTaskIds);
        nextStopping.add(task.id);
        stoppingTaskIds = nextStopping;
        taskError = '';
        try {
            await stopV2ConversationTask(convId, task.id);
            if (!disposed && conversationId === convId) {
                displayedTasks = displayedTasks.map(item =>
                    item.id === task.id ? { ...item, status: 'cancelled' } : item,
                );
            }
        } catch (cause) {
            if (!disposed && conversationId === convId) taskError = errorMessage(cause);
        } finally {
            if (!disposed && conversationId === convId) {
                const remaining = new Set(stoppingTaskIds);
                remaining.delete(task.id);
                stoppingTaskIds = remaining;
            }
        }
    }

    async function handlePlanAction(
        payload: { enabled?: boolean; action?: 'enable' | 'disable' | 'approve' | 'reject' | 'clear' },
    ) {
        if (!conversationId || planBusy) return;
        const convId = conversationId;
        const token = ++actionTokens.plan;
        planBusy = true;
        planError = '';
        try {
            const updated = await updateV2ConversationPlan(convId, payload);
            if (disposed || conversationId !== convId) return;
            onplanchange(updated);
        } catch (cause) {
            if (!disposed && conversationId === convId) planError = errorMessage(cause);
        } finally {
            if (!disposed && actionTokens.plan === token) planBusy = false;
        }
    }

    async function loadDiffAndCheckpoints(convId: string, signal: AbortSignal) {
        const token = ++actionTokens.diffLoad, host = hostId;
        const current = () => !disposed && !signal.aborted && token === actionTokens.diffLoad &&
            convId === conversationId && host === hostId && activeTab === 'artifacts';
        diffLoading = checkpointsLoading = true;
        diffError = '';
        checkpointsFailed = false;
        void listV2WorkspaceCheckpoints(convId, signal).then(items => {
            if (current()) checkpoints = items;
        }).catch(() => {
            if (!current()) return;
            checkpoints = [];
            checkpointsFailed = true;
        }).finally(() => {
            if (current()) checkpointsLoading = false;
        });
        try {
            const result = await getV2WorkspaceReview(convId, signal, host);
            if (!current()) return;
            diffSnapshot = result;
            if (result.failed) diffError = 'chatInspector.reviewUnavailable';
            else if (result.staged.failed || result.unstaged.failed) diffError = 'chatInspector.diffUnavailable';
        } catch (cause) {
            if (!current() || isAbortError(cause)) return;
            diffSnapshot = null;
            diffError = workspaceErrorKey(cause);
        } finally {
            if (current()) diffLoading = false;
        }
    }

    async function handleWorkspaceAction(kind: 'undo' | 'redo') {
        if (!conversationId || diffBusy || diffLoading || !diffSnapshot?.isGitRepository || reviewFailed || streaming) return;
        const convId = conversationId, root = diffSnapshot.root, host = hostId;
        const token = ++actionTokens.diffAction;
        diffBusy = true;
        diffError = diffNotice = '';
        const signal = nextActionSignal();
        const current = () => !disposed && !signal.aborted && conversationId === convId && token === actionTokens.diffAction
            && root === diffSnapshot?.root && hostId === host && activeTab === 'artifacts';
        try {
            const changed = await changeWorkspaceHistory(kind, convId, root, reviewConfirmation, () => current() && !streaming && !diffLoading && !reviewFailed, signal);
            if (!changed || !current()) return;
            diffNotice = kind === 'undo' ? 'chatInspector.changesShelved' : 'chatInspector.changesRestored';
            await loadDiffAndCheckpoints(convId, nextTabSignal());
        } catch (cause) {
            if (!current() || isAbortError(cause)) return;
            const message = workspaceErrorKey(cause, 'chatInspector.workspaceActionFailed');
            if (message === 'chatInspector.workspaceStashRetained') await loadDiffAndCheckpoints(convId, nextTabSignal());
            if (current()) diffError = message;
        } finally {
            if (!disposed && actionTokens.diffAction === token) diffBusy = false;
        }
    }

    async function handleCompact() {
        if (!conversationId || compacting || streaming) return;
        const convId = conversationId;
        const token = ++actionTokens.compact;
        compacting = true;
        compactError = '';
        compactNotice = '';
        try {
            const res = await compactV2Conversation(convId);
            if (disposed || conversationId !== convId) return;
            compactNotice = t($locale, res.compacted ? 'chatInspector.compacted' : 'chatInspector.noCompactionNeeded');
            if (res.compacted) oncompacted?.();
        } catch (cause) {
            if (!disposed && conversationId === convId) compactError = errorMessage(cause);
        } finally {
            if (!disposed && actionTokens.compact === token) compacting = false;
        }
    }

    async function loadDataSources(convId: string, signal: AbortSignal) {
        const token = ++actionTokens.dataSourcesLoad;
        dataSourcesLoading = true;
        dataSourcesError = '';
        dataSourcesNotice = '';
        try {
            const items = await listV2ConversationDataSources(convId, signal);
            if (disposed || signal.aborted || conversationId !== convId || actionTokens.dataSourcesLoad !== token) return;
            dataSources = items;
        } catch (cause) {
            if (!disposed && !signal.aborted && !isAbortError(cause) && conversationId === convId) {
                dataSourcesError = t($locale, 'chatDataSources.loadFailed');
            }
        } finally {
            if (!disposed && actionTokens.dataSourcesLoad === token) dataSourcesLoading = false;
        }
    }

    async function toggleDataSource(sourceId: string) {
        if (!conversationId || dataSourcesSaving) return;
        const target = dataSources.find(item => item.id === sourceId);
        if (!target || target.blocked) return;
        const convId = conversationId;
        const token = ++actionTokens.dataSourcesSave;
        ++actionTokens.dataSourcesLoad;
        dataSourcesLoading = false;
        const previous = dataSources;
        const next = dataSources.map(item => (item.id === sourceId ? { ...item, enabled: !item.enabled } : item));
        dataSources = next;
        dataSourcesSaving = true;
        dataSourcesError = '';
        dataSourcesSaveController?.abort();
        const controller = new AbortController();
        dataSourcesSaveController = controller;
        const signal = controller.signal;
        let saved = false;
        try {
            await setV2ConversationDataSource(convId, sourceId, !target.enabled, signal);
            saved = true;
            const items = await listV2ConversationDataSources(convId, signal);
            if (!disposed && !signal.aborted && conversationId === convId) {
                dataSources = items;
            }
        } catch (cause) {
            if (!disposed && !signal.aborted && !isAbortError(cause) && conversationId === convId) {
                dataSourcesError = errorMessage(cause);
            }
        } finally {
            if (!saved && !disposed && conversationId === convId && actionTokens.dataSourcesSave === token) {
                dataSources = previous;
            }
            if (dataSourcesSaveController === controller) {
                dataSourcesSaveController = null;
            }
            if (!disposed && actionTokens.dataSourcesSave === token) dataSourcesSaving = false;
        }
    }

    async function handleIndexDataSource(src: V2DataSourceItem) {
        if (!conversationId || indexingSourceIds[src.id]) return;
        const convId = conversationId;
        indexingSourceIds = { ...indexingSourceIds, [src.id]: true };
        dataSourcesError = '';
        dataSourcesNotice = '';
        try {
            const res = await indexV2DataSource(src.id);
            if (disposed || conversationId !== convId) return;
            const chunksNote = typeof res.indexedChunks === 'number' ? ` (${res.indexedChunks})` : '';
            dataSourcesNotice = res.message || `${src.name}: ${t($locale, 'chatInspector.indexed')}${chunksNote}`;
        } catch (cause) {
            if (!disposed && conversationId === convId) dataSourcesError = errorMessage(cause);
        } finally {
            if (!disposed) {
                const copy = { ...indexingSourceIds };
                delete copy[src.id];
                indexingSourceIds = copy;
            }
        }
    }

    async function loadKnowledge(convId: string, signal: AbortSignal) {
        const token = ++actionTokens.knowledgeLoad;
        knowledgeLoading = true;
        knowledgeError = '';
        knowledgeNotice = '';
        try {
            const cfg = await getV2ConversationConfiguration(convId, signal);
            if (disposed || signal.aborted || conversationId !== convId) return;
            const wasKnowledgeDirty = knowledgeDirty;
            savedKeyPoints = cfg.keyPointsMarkdown;
            savedWiki = cfg.wikiMarkdown;
            knowledgeLoaded = true;
            memoryEnabledOverride = cfg.memoryEnabledOverride ?? null;
            useRetrieval = cfg.useRetrieval ?? true;
            if (!wasKnowledgeDirty) {
                keyPointsDraft = cfg.keyPointsMarkdown;
                wikiDraft = cfg.wikiMarkdown;
            }
        } catch (cause) {
            if (!disposed && !signal.aborted && !isAbortError(cause) && conversationId === convId) {
                knowledgeError = errorMessage(cause);
            }
        } finally {
            if (!disposed && actionTokens.knowledgeLoad === token) knowledgeLoading = false;
        }
    }

    async function saveKnowledge() {
        if (!conversationId || knowledgeSaving || !knowledgeDirty) return;
        const convId = conversationId;
        const token = ++actionTokens.knowledgeSave;
        knowledgeSaving = true;
        knowledgeError = '';
        knowledgeNotice = '';
        const signal = nextActionSignal();
        const nextKeyPoints = keyPointsDraft;
        const nextWiki = wikiDraft;
        const patch: { keyPointsMarkdown?: string; wikiMarkdown?: string; summary?: string } = {};
        if (nextKeyPoints !== savedKeyPoints) {
            patch.keyPointsMarkdown = nextKeyPoints;
            patch.summary = nextKeyPoints;
        }
        if (nextWiki !== savedWiki) {
            patch.wikiMarkdown = nextWiki;
        }
        try {
            await patchV2ConversationConfiguration(convId, { knowledge: patch }, signal);
            if (disposed || signal.aborted || conversationId !== convId) return;
            savedKeyPoints = nextKeyPoints;
            savedWiki = nextWiki;
            knowledgeNotice = t($locale, 'chatKnowledge.saved');
        } catch (cause) {
            if (!disposed && !signal.aborted && !isAbortError(cause) && conversationId === convId) {
                knowledgeError = errorMessage(cause);
            }
        } finally {
            if (!disposed && actionTokens.knowledgeSave === token) knowledgeSaving = false;
        }
    }

    async function patchWorkingContext(
        patch: { memoryEnabledOverride?: boolean | null; useRetrieval?: boolean },
        apply: () => void,
        rollback: () => void,
    ) {
        if (!conversationId || workingContextSaving) return;
        const convId = conversationId;
        apply();
        workingContextSaving = true;
        workingContextError = '';
        try {
            await patchV2ConversationConfiguration(convId, patch);
        } catch (cause) {
            if (!disposed && conversationId === convId) {
                rollback();
                workingContextError = errorMessage(cause);
            }
        } finally {
            if (!disposed && conversationId === convId) workingContextSaving = false;
        }
    }

    async function loadConversationAccess(convId: string, signal: AbortSignal) {
        const token = ++actionTokens.accessLoad;
        accessLoading = true;
        accessError = '';
        try {
            const snap = await fetchConversationAccess(convId, { signal });
            if (!disposed && !signal.aborted && conversationId === convId && actionTokens.accessLoad === token) {
                conversationAccess = snap;
            }
        } catch (cause) {
            if (disposed || signal.aborted || isAbortError(cause) || conversationId !== convId) return;
            if (isNotFoundApiError(cause)) {
                conversationAccess = { conversation_id: convId, blocked: [], blocked_tools: [], blocked_context_kinds: [], is_overridden: false };
            } else {
                accessError = errorMessage(cause);
            }
        } finally {
            if (!disposed && actionTokens.accessLoad === token) accessLoading = false;
        }
    }

    async function applyConversationAccessPatch(patch: Parameters<typeof patchConversationAccess>[1]) {
        if (!conversationId || accessSaving) return;
        const convId = conversationId;
        const token = ++actionTokens.accessSave;
        accessSaving = true;
        accessError = '';
        try {
            const next = await patchConversationAccess(convId, patch);
            if (!disposed && conversationId === convId && actionTokens.accessSave === token) conversationAccess = next;
        } catch (cause) {
            if (!disposed && conversationId === convId) {
                accessError = errorMessage(cause) || t($locale, 'conversationAccess.saveError');
            }
        } finally {
            if (!disposed && actionTokens.accessSave === token) accessSaving = false;
        }
    }

    function loadTab(convId: string, tab: InspectorRegion) {
        const signal = nextTabSignal();
        if (tab === 'tasks') {
            void loadPlan(convId, signal);
            if (!document.hidden) connectTasksEvents(convId);
        } else if (tab === 'artifacts') {
            void loadDiffAndCheckpoints(convId, signal);
        } else if (tab === 'context') {
            void loadConversationAccess(convId, signal);
            void loadDataSources(convId, signal);
            void loadKnowledge(convId, signal);
        }
    }

    $effect(() => {
        const onVisibility = () => {
            if (document.hidden) {
                tasksSseController?.abort();
                tasksSseController = null;
            } else if (activeTab === 'tasks' && conversationId) {
                connectTasksEvents(conversationId);
            }
        };
        document.addEventListener('visibilitychange', onVisibility);
        return () => document.removeEventListener('visibilitychange', onVisibility);
    });

    onCoreChange(['data_sources', 'memory', 'conversation_state', 'permissions', 'agents'], () => {
        if (conversationId && activeTab === 'context') loadTab(conversationId, 'context');
    }, () => accessSaving);
    // Files, restore points, plan and goal of this conversation can come from
    // another client, a tool or an automation while the panel is open.
    onCoreChange(['conversation_state', 'goals'], () => {
        if (!conversationId || activeTab === 'context') return;
        // Tasks keep their own event stream; only what it does not carry is read again.
        if (activeTab === 'tasks' && tabController) {
            refreshToken++;
            void loadPlan(conversationId, tabController.signal);
        } else refreshCurrentTab();
    }, () => streaming || diffBusy || planBusy);
    function refreshCurrentTab() {
        if (!conversationId) return;
        refreshToken++;
        loadTab(conversationId, activeTab);
    }

    $effect(() => {
        conversationId;
        hostId;
        previewTrigger = null;
        localPreview = null;
        previewCopied = false;
        resetConversationTransientState();
    });

    $effect(() => {
        const convId = conversationId, tab = activeTab;
        hostId;
        if (!convId) return;
        untrack(() => loadTab(convId, tab));
        return () => {
            tabController?.abort();
            tabController = null;
            tasksSseController?.abort();
            tasksSseController = null;
        };
    });

    let drawerEl = $state<HTMLElement>();
    $effect(() => {
        if (!overlay || !drawerEl) return;
        const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null;
        const body = document.body, priorOverflow = body.style.overflow;
        body.style.overflow = 'hidden';
        if (!drawerEl.contains(document.activeElement)) drawerEl.focus();
        return () => {
            body.style.overflow = priorOverflow;
            if (previous?.isConnected) previous.focus();
        };
    });
</script>

<ConfirmationDialog bind:this={reviewConfirmation} />
<svelte:window
    onkeydown={event => {
        if (event.defaultPrevented || event.isComposing || event.keyCode === 229) return;
        if (event.key !== 'Escape' && !(overlay && event.key === 'Tab')) return;
        if (document.querySelector('dialog:modal, [data-testid="file-preview-modal"]')) return;
        if (event.key === 'Tab') {
            if (drawerEl) trapTab(event, drawerEl);
        } else {
            const focusInsideDrawer = Boolean(
                drawerEl && document.activeElement instanceof Node && drawerEl.contains(document.activeElement),
            );
            if (!overlay && !activePreview && !focusInsideDrawer) return;
            event.preventDefault();
            if (activePreview) {
                closeInlinePreview();
            } else {
                onclose();
            }
        }
    }}
/>

{#snippet taskMetaBadges(task: V2SubagentTask, showAgent = true)}
    {@const targetBadge = formatTaskExecutionTarget(task)}
    {@const remote = verificationRun(task)}
    {#if remote || task.assignment}
        <VerifyAssignmentDetails assignment={task.assignment} checkNumber={task.verifyCheckNumber}
            claimedByNodeId={task.claimedByNodeId} modelSource={task.modelSource} />
    {/if}
    {#if remote && task.agent}
        {@const [os, ...cap] = task.agent.split(':')}
        <span class="focus-agent-pill">{verifyOsName(os, $locale)}{cap.length ? ' · ' + verifyCapabilityName(cap.join(':'), $locale) : ''}</span>
    {:else if showAgent && !task.assignment && task.agent}
        <span class="focus-agent-pill">@{task.agent}</span>
    {/if}
    {#if targetBadge}
        <span class="task-meta-badge task-target-badge" title={targetBadge}>{targetBadge}</span>
    {/if}
    {#if task.activeTool && !(remote && (task.claimedByNodeId || task.assignment))}
        <span class="task-meta-badge task-tool-badge" title={task.activeTool}>{remote ? task.activeTool : localizedToolName($locale, task.activeTool)}</span>
    {/if}
    {#if !remote && typeof task.steps === 'number' && task.steps > 0}
        <span class="task-meta-badge task-steps-badge">#{task.steps}</span>
    {/if}
    {#if task.branch}
        <span class="task-meta-badge task-branch-badge">
            <svg class="meta-inline-icon" viewBox="0 0 24 24" aria-hidden="true"><line x1="6" y1="3" x2="6" y2="15" /><circle cx="18" cy="6" r="3" /><circle cx="6" cy="18" r="3" /><path d="M18 9a9 9 0 0 1-9 9" /></svg>
            {task.branch}
        </span>
    {/if}
{/snippet}

{#snippet taskAction(task: V2SubagentTask, stopProp = false)}
    {@const runId = verificationRun(task)}
    {#if runId}
        {#if conversationId && onopenPage}
            <button type="button" class="task-run-btn" onclick={() => {
                if (!conversationId) return;
                const query = new URLSearchParams({ conversation: conversationId, verify: '1', run: runId });
                onopenPage?.('/workspace-review?' + query);
            }}>{t($locale, 'verifyRuntime.openRun')}</button>
        {/if}
    {:else if isActiveBackgroundTask(task)}
        <button type="button" class="task-stop-btn danger" disabled={stoppingTaskIds.has(task.id)} onclick={e => { if (stopProp) e.stopPropagation(); void handleStopTask(task); }}>
            {t($locale, 'chatInspector.stopTask')}
        </button>
    {/if}
{/snippet}

{#snippet refreshBtn(docked = false)}
    <button type="button" class="inspector-icon-btn" class:inspector-docked-refresh={docked} title={t($locale, 'chatConversations.refresh')} aria-label={t($locale, 'chatConversations.refresh')} onclick={refreshCurrentTab}>
        <PrototypeIcon name="refresh" size={15} />
    </button>
{/snippet}

{#snippet focusSpotlight(idle: boolean)}
    {@const status = idle ? 'idle' : currentFocusStatus}
    <section class="focus-spotlight" data-status={status} data-testid="inspector-focus-card">
        <div class="focus-eyebrow-row">
            <span class="focus-dot" class:live={!idle && (streaming || activeSubagentTasks.length > 0)}></span>
            <span class="focus-eyebrow">
                {t($locale, idle ? 'chatInspector.focusMainSession' : focusedTask && verificationRun(focusedTask)
                    ? 'verifyRuntime.title' : focusedTask ? 'chatInspector.focusSubagent' : activePlanStep ? 'chatInspector.focusPlanStep' : 'chatInspector.focusMainSession')}
            </span>
            <span class="status-pill" data-status={status}>
                {status === 'idle' ? t($locale, 'chatInspector.statusIdle') : localizeTaskStatus(status, $locale, focusedTask?.waitingForCoordinator)}
            </span>
        </div>
        <strong class="focus-title">{idle ? t($locale, 'chatInspector.noLiveTasks') : currentFocusHeadline}</strong>
        {#if idle}
            <p class="focus-sub">{t($locale, 'chatInspector.noConversationSelected')}</p>
        {:else}
            {#if focusedTask && (focusedTask.assignment || focusedTask.claimedByNodeId || focusedTask.agent || formatTaskExecutionTarget(focusedTask) || focusedTask.activeTool || focusedTask.branch || (typeof focusedTask.steps === 'number' && focusedTask.steps > 0) || selectedFocusTaskId)}
                <div class="focus-meta-row">
                    {@render taskMetaBadges(focusedTask)}
                    {#if selectedFocusTaskId}
                        <button type="button" class="link-mini" onclick={() => (selectedFocusTaskId = null)}>{t($locale, 'chatInspector.autoFollow')}</button>
                    {/if}
                </div>
            {/if}
            {#if focusedTask?.status === 'running' && focusedTask.waitingForCoordinator}
                <p class="coordinator-hint" role="status">{t($locale, 'verifyRuntime.coordinatorHint')}</p>
            {:else if currentFocusSubtitle}
                <p class="focus-sub">{currentFocusSubtitle.slice(0, 180)}</p>
            {/if}
            {#if effectivePlan.steps.length}
                <div class="focus-progress">
                    <div class="focus-progress-track"><div class="focus-progress-fill" style:width={`${Math.round((completedPlanSteps / Math.max(1, effectivePlan.steps.length)) * 100)}%`}></div></div>
                    <span class="focus-progress-count">{completedPlanSteps} / {effectivePlan.steps.length}</span>
                </div>
            {/if}
            {#if focusedTask && isActiveBackgroundTask(focusedTask)}
                <div class="inspector-btn-row">{@render taskAction(focusedTask)}</div>
            {/if}
        {/if}
    </section>
{/snippet}

{#snippet delegationTree(idle: boolean)}
    {@const active = !idle && (streaming || activeSubagentTasks.length > 0)}
    <section class="inspector-section" data-testid="inspector-delegation-tree">
        <div class="section-row">
            <h3>{t($locale, 'chatInspector.delegationTitle')}</h3>
            {#if !idle && taskRows.length}
                <span class="inspector-muted">
                    {activeSubagentTasks.length > 0 ? t($locale, 'chatInspector.delegationActiveSummary', { active: activeSubagentTasks.length, total: taskRows.length }) : taskRows.length}
                </span>
            {/if}
        </div>
        {#if !idle && taskError}<p class="inspector-error" role="alert">{taskError}</p>{/if}
        <div class="delegation-graph">
            <div class="main-session-root" class:active>
                <span class="root-monogram" aria-hidden="true">n</span>
                <div class="root-copy">
                    <strong>{t($locale, 'chatInspector.mainSessionNola')}</strong>
                    <small class="inspector-muted">
                        {#if !idle && activeSubagentTasks.length > 0}{t($locale, 'chatInspector.coordinatingTasks', { count: activeSubagentTasks.length })}
                        {:else if !idle && streaming}{t($locale, 'chatInspector.mainResponding')}
                        {:else}{t($locale, 'chatInspector.mainReadyHint')}{/if}
                    </small>
                </div>
                <span class="status-pill" data-status={active ? 'running' : 'completed'}>
                    {!idle && activeSubagentTasks.length > 0 ? t($locale, 'chatInspector.statusCoordinating') : !idle && streaming ? localizeTaskStatus('running', $locale) : t($locale, 'chatInspector.statusReady')}
                </span>
            </div>
            {#if idle || taskRows.length === 0}
                <p class="delegation-empty inspector-muted">{t($locale, 'chatInspector.noLiveTasks')}</p>
            {:else}
                <ul class="delegation-branches">
                    {#each taskRows as { item, depth, parent } (item.id)}
                        {@const isFocused = focusedTask?.id === item.id}
                        {@const detail = taskDetail(item)}
                        <li class="delegation-branch" style:margin-inline-start={depth * 10 + 'px'}>
                            <div class="delegation-node" class:assigned={!!item.assignment} class:focused={isFocused} data-status={item.status}>
                                <button type="button" class="focus-task" aria-pressed={isFocused}
                                    onclick={() => (selectedFocusTaskId = isFocused ? null : item.id)}>
                                    <span class="node-avatar" aria-hidden="true">{Array.from(item.assignment?.name || item.agent || item.title || 'S')[0].toUpperCase()}</span>
                                    <span class="task-copy">
                                        <span class="task-title-row">
                                            <span class="task-label" class:assigned={!!item.assignment}>{item.title}</span>
                                            <span class="status-pill" data-status={item.status}>{localizeTaskStatus(item.status, $locale, item.waitingForCoordinator)}</span>
                                        </span>
                                        <span class="node-meta-row">
                                            {@render taskMetaBadges(item)}
                                            <span class="node-edge-tag">{parent ? t($locale, 'chatInspector.taskParent', { name: parent })
                                                : t($locale, verificationRun(item) ? 'verifyRuntime.title' : 'chatInspector.delegatedFromMain')}</span>
                                        </span>
                                        {#if detail}
                                            <small class="inspector-muted">{detail.slice(0, 140)}</small>
                                        {/if}
                                    </span>
                                </button>
                                {@render taskAction(item, true)}
                            </div>
                        </li>
                    {/each}
                </ul>
            {/if}
        </div>
    </section>
{/snippet}

{#snippet contextOverview(idle: boolean)}
    {@const model = idle ? null : donutModel}
    {@const showDonut = idle || Boolean(model)}
    {@const tier = idle ? 'neutral' : cacheHitTier}
    <section class="inspector-section context-overview-section" data-testid="inspector-context-usage">
        <div class="section-row">
            <h3>
                {t($locale, 'chatInspector.contextStructure')}
                {#if !idle && contextBreakdown?.estimated}<span class="context-est-pill">{t($locale, 'chatInspector.contextEstimated')}</span>{/if}
            </h3>
            {#if !idle}
                <button type="button" class="context-action compact-btn" disabled={compacting || streaming || messages.length === 0} onclick={handleCompact}>
                    {compacting ? t($locale, 'chatInspector.compacting') : t($locale, 'chatInspector.compactContext')}
                </button>
            {/if}
        </div>
        <div class="context-visual-card">
            {#if showDonut}
                <div class="context-visual-row">
                    <div class="context-donut-wrap" role="img" aria-label={model ? t($locale, 'chatInspector.contextUsageAria', { percent: displayedPercent, used: formatCompactTokens(model.usedTokens), window: formatCompactTokens(model.windowTokens) }) : t($locale, 'chatInspector.contextStructure')}>
                        <svg class="context-donut-svg" viewBox="0 0 104 104" width="104" height="104" aria-hidden="true">
                            <circle class="context-donut-track" cx="52" cy="52" r="40" fill="none" stroke-width="11" />
                            {#if model}
                                {#each model.segments as seg (seg.key)}
                                    {#if seg.key !== 'remaining'}
                                        <circle class="context-donut-seg" cx="52" cy="52" r="40" fill="none" stroke={seg.color} stroke-width="11" stroke-dasharray={`${seg.dashLength.toFixed(2)} ${model.circumference.toFixed(2)}`} stroke-dashoffset={seg.dashOffset.toFixed(2)} transform="rotate(-90 52 52)" />
                                    {/if}
                                {/each}
                            {/if}
                        </svg>
                        <div class="context-donut-center">
                            <strong class="context-donut-pct">{model ? `${displayedPercent}%` : '0%'}</strong>
                            <span class="context-donut-ratio">{model ? `${formatCompactTokens(model.usedTokens)} / ${formatCompactTokens(model.windowTokens)}` : '-- / --'}</span>
                        </div>
                    </div>
                    {#if model}
                        <ul class="context-legend" aria-label={t($locale, 'chatInspector.contextStructure')}>
                            {#each model.segments as item (item.key)}
                                <li class="context-legend-item">
                                    <span class="context-legend-dot" style:background={item.color} aria-hidden="true"></span>
                                    <span class="context-legend-name">{t($locale, segmentLabels[item.key])}</span>
                                    <span class="context-legend-val">{formatCompactTokens(item.tokens)}</span>
                                </li>
                            {/each}
                        </ul>
                    {:else if idle}
                        <div class="cache-hit-card" data-tier="neutral">
                            <div class="cache-hit-head"><span class="cache-hit-dot" aria-hidden="true"></span><span class="cache-hit-label">{t($locale, 'chatInspector.cacheHitRate')}</span></div>
                            <span class="cache-hit-sub">{t($locale, 'chatInspector.cacheNoData')}</span>
                        </div>
                    {/if}
                </div>
            {:else}
                <span class="context-donut-ratio">—</span>
            {/if}
            {#if !idle}
                <div class="cache-hit-card" data-tier={tier}>
                    <div class="cache-hit-head"><span class="cache-hit-dot" aria-hidden="true"></span><span class="cache-hit-label">{t($locale, 'chatInspector.cacheHitRate')}</span></div>
                    {#if effectiveCacheHitRate !== null}
                        <strong class="cache-hit-value">{effectiveCacheHitRate.toFixed(1)}%</strong>
                        <span class="cache-hit-sub">{t($locale, 'chatInspector.cacheHitRatio', { read: formatCompactTokens(usage.cache_read_tokens), input: formatCompactTokens(usage.input_tokens) })}</span>
                    {:else}
                        <span class="cache-hit-sub">{t($locale, 'chatInspector.cacheNoData')}</span>
                    {/if}
                </div>
            {/if}
            <div class="context-engine-row">
                <span class="inspector-muted">{t($locale, 'chatInspector.executionEngine')}</span>
                <strong class="context-engine-val">{executionEngineLabel || 'Nola'} · {idle ? '--' : model ? formatCompactTokens(model.windowTokens) : '—'}</strong>
            </div>
        </div>
        {#if !idle && compactNotice}<p class="inspector-notice" role="status">{compactNotice}</p>{/if}
        {#if !idle && compactError}<p class="inspector-error" role="alert">{compactError}</p>{/if}
    </section>
{/snippet}

{#snippet emptySection(titleKey: string, bodyKey: string)}
    <section class="inspector-section">
        <h3>{t($locale, titleKey)}</h3>
        <div class="inspector-empty-card">
            <p class="inspector-muted">{t($locale, bodyKey)}</p>
        </div>
    </section>
{/snippet}

<div class="inspector-scrim" class:overlay aria-hidden="true" onclick={onclose}></div>

<aside
    id="conversation-inspector-panel"
    bind:this={drawerEl}
    class="inspector-drawer"
    class:overlay
    tabindex="-1"
    role={overlay ? 'dialog' : undefined}
    aria-modal={overlay ? 'true' : undefined}
    style:width={width ? `${width}px` : undefined}
    data-testid="conversation-inspector"
    aria-label={t($locale, 'chatPage.details')}
>
    {#if activePreview}
        <header class="inspector-header">
            <div class="preview-header-title">
                <button type="button" class="inspector-icon-btn" title={t($locale, 'chatPage.closeReader')} aria-label={t($locale, 'chatPage.closeReader')} onclick={closeInlinePreview}><PrototypeIcon name="back" size={15} /></button>
                <div class="preview-title-stack">
                    <h2 class="inspector-title" title={activePreview.path || activePreview.title}>{activePreview.title}</h2>
                    {#if activePreview.subtitle}<span class="preview-subtitle">{activePreview.subtitle}</span>{/if}
                </div>
            </div>
            <div class="inspector-header-actions">
                {#if activePreview.text || activePreview.path}
                    <button type="button" class="inspector-icon-btn" class:copied={previewCopied} aria-label={previewCopied ? t($locale, 'chatInspector.copied') : t($locale, 'chatInspector.copy')} title={previewCopied ? t($locale, 'chatInspector.copied') : t($locale, 'chatInspector.copy')} onclick={() => void copyPreviewContent(activePreview)}>
                        <PrototypeIcon name={previewCopied ? 'check' : 'copy'} size={15} />
                    </button>
                {/if}
                <button type="button" class="inspector-icon-btn" title={t($locale, 'chatInspector.close')} aria-label={t($locale, 'chatInspector.close')} onclick={onclose}><PrototypeIcon name="close" size={16} /></button>
            </div>
        </header>
        <div class="inspector-body inspector-preview-body" data-testid="inspector-inline-preview">
            {#if activePreview.kind === 'image' && activePreview.imageUrl}
                <div class="inspector-image-stage">
                    <img class="inspector-image-full" class:pixel-crisp={Boolean(previewImageDims && previewImageDims.width <= 64 && previewImageDims.height <= 64)} src={activePreview.imageUrl} alt={activePreview.title} onload={e => { const img = e.currentTarget as HTMLImageElement; if (img.naturalWidth > 0 && img.naturalHeight > 0) previewImageDims = { width: img.naturalWidth, height: img.naturalHeight }; }} />
                    {#if previewImageDims}<span class="image-dims-badge">{previewImageDims.width} × {previewImageDims.height} px</span>{/if}
                </div>
            {:else if activePreview.kind === 'pdf' && activePreview.pdfUrl}
                <div class="inspector-pdf-actions">
                    <a class="pdf-toolbar-pill" href={activePreview.pdfUrl} target="_blank" rel="noopener noreferrer">{t($locale, 'chatResource.openSeparate')}</a>
                    <a class="pdf-toolbar-pill" href={activePreview.pdfUrl} download={activePreview.title}>{t($locale, 'chatResource.download')}</a>
                </div>
                <iframe class="inspector-pdf-frame" title={activePreview.title} src={activePreview.pdfUrl}></iframe>
            {:else}
                <pre class="inspector-text-preview">{activePreview.text ?? activePreview.path ?? ''}</pre>
            {/if}
        </div>
    {/if}
        {#if overlay && !activePreview}
            <header class="inspector-header">
                <h2 class="inspector-title">{t($locale, 'chatPage.details')}</h2>
                <div class="inspector-header-actions">
                    {#if conversationId}{@render refreshBtn(false)}{/if}
                    <button type="button" class="inspector-icon-btn" title={t($locale, 'chatInspector.close')} aria-label={t($locale, 'chatInspector.close')} onclick={onclose}>
                        <PrototypeIcon name="close" size={16} />
                    </button>
                </div>
            </header>
            <div class="inspector-tabs-wrap">
                <div class="inspector-tabs" use:slideTabs={activeTab} role="tablist" aria-label={t($locale, 'chatInspector.panel')}>
                    {#each inspectorTabs as tab (tab.id)}
                        {@const fullLabel = t($locale, tab.labelKey)}
                        <button
                            type="button"
                            role="tab"
                            id={`inspector-tab-${tab.id}`}
                            aria-controls={`inspector-panel-${tab.id}`}
                            class="inspector-tab"
                            class:active={activeTab === tab.id}
                            title={fullLabel}
                            aria-label={fullLabel}
                            aria-selected={activeTab === tab.id}
                            tabindex={activeTab === tab.id ? 0 : -1}
                            onclick={() => setActiveTab(tab.id)}
                            onkeydown={handleTabKeydown}
                        >
                            {t($locale, tab.shortLabelKey)}
                        </button>
                    {/each}
                </div>
            </div>
        {/if}

    <div
        class="inspector-body"
        hidden={!!activePreview}
        class:context-panel={activeTab === 'context'}
        role="tabpanel"
        id={`inspector-panel-${activeTab}`}
        aria-labelledby={`inspector-tab-${activeTab}`}
    >
        {#if !overlay && conversationId && activeTab !== 'artifacts'}
            <div class="inspector-header-actions inspector-docked-actions">{@render refreshBtn(true)}</div>
        {/if}
        {#if !conversationId}
            {#if activeTab === 'tasks'}
                {@render focusSpotlight(true)}
                {@render delegationTree(true)}
                {@render emptySection('chatInspector.goal', 'chatInspector.noGoal')}
            {:else if activeTab === 'artifacts'}
                {@render emptySection('chatInspector.tabArtifacts', 'chatInspector.noConversationSelected')}
                {@render emptySection('chatInspector.review', 'chatInspector.noChanges')}
                {@render emptySection('chatInspector.checkpoints', 'chatInspector.noCheckpoints')}
            {:else}
                {@render contextOverview(true)}
                {@render emptySection('chatInspector.tabKnowledge', 'chatInspector.noConversationSelected')}
            {/if}
        {:else}
        {#if visitedTabs.tasks}
        <div class="inspector-tab-pane" hidden={activeTab !== 'tasks'}>
            {#if focusedTask || activePlanStep || streaming}
                {@render focusSpotlight(false)}
            {/if}
            {#if taskFeedOffline}
                <div class="section-row" role="alert">
                    <span class="inspector-error">{t($locale, 'chatInspector.tasksOffline')}</span>
                    <button class="compact-btn" type="button" onclick={refreshCurrentTab}>{t($locale, 'shell.retry')}</button>
                </div>
            {/if}
            <!-- 1. Active Plan Proposal (highest priority when pending approval or active) -->
            {#if effectivePlan.summary || effectivePlan.markdown || effectivePlan.steps.length || effectivePlan.status === 'proposed' || effectivePlan.status === 'pending' || effectivePlan.status === 'awaiting_approval'}
            <section class="inspector-section">
                <div class="plan-card" data-status={effectivePlan.status}>
                        <div class="section-row">
                            <strong>
                                {effectivePlan.status === 'awaiting_approval' || effectivePlan.status === 'proposed' || effectivePlan.status === 'pending'
                                    ? t($locale, 'chatInspector.planPendingApproval')
                                    : effectivePlan.summary || t($locale, 'chatInspector.planMode')}
                            </strong>
                            <span class="status-pill">{localizeTaskStatus(effectivePlan.status, $locale)}</span>
                        </div>
                        {#if effectivePlan.steps.length}
                            <ol class="plan-steps">
                                {#each effectivePlan.steps as step, sIdx (step.id ?? sIdx)}
                                    <li>
                                        <span>{step.title}</span>
                                        {#if step.status}<small class="inspector-muted">({localizeTaskStatus(step.status, $locale)})</small>{/if}
                                    </li>
                                {/each}
                            </ol>
                        {:else if effectivePlan.markdown}
                            <pre class="plan-preview">{effectivePlan.markdown.slice(0, 600)}</pre>
                        {/if}
                        <div class="inspector-btn-row">
                            {#if effectivePlan.status === 'awaiting_approval' || effectivePlan.status === 'proposed' || effectivePlan.status === 'pending' || effectivePlan.status === 'draft'}
                                <button type="button" class="primary compact-btn" disabled={planBusy} onclick={() => void handlePlanAction({ action: 'approve' })}>{t($locale, 'chatInspector.planApprove')}</button>
                                <button type="button" class="compact-btn danger" disabled={planBusy} onclick={() => void handlePlanAction({ action: 'reject' })}>{t($locale, 'chatInspector.planReject')}</button>
                            {/if}
                            <button type="button" class="compact-btn" disabled={planBusy} onclick={() => void handlePlanAction({ action: 'clear', enabled: false })}>{t($locale, 'chatInspector.planClear')}</button>
                        </div>
                    </div>
            </section>
            {/if}
            {#if checklist.length}
                <section class="inspector-section" data-testid="inspector-checklist">
                    <div class="section-row">
                        <h3>{t($locale, 'chatInspector.checklist')}</h3>
                        <span class="status-pill">{checklist.filter(item => item.status === 'completed').length} / {checklist.length}</span>
                    </div>
                    <ol class="task-checklist">
                        {#each checklist as item (item.id)}
                            <li>
                                <span>{item.title}</span>
                                <span class="status-pill" data-status={item.status}>{localizeTaskStatus(item.status, $locale)}</span>
                            </li>
                        {/each}
                    </ol>
                </section>
            {/if}
            {#if taskRows.length > 0 || streaming || taskError}
                {@render delegationTree(false)}
            {/if}
            {#key conversationId}
                <ConversationGoalPanel owner={conversationId} {goalInput} {ongoalinput} visible={activeTab === 'tasks'} {refreshToken} />
            {/key}

            {#if planError}<p class="inspector-error" role="alert">{planError}</p>{/if}

            {#if conversationParticipants.length > 0}
                <section class="inspector-section" data-testid="inspector-participants-section">
                    <div class="section-row">
                        <h3>{t($locale, 'chatInspector.participants')}</h3>
                        <span class="status-pill">{conversationParticipants.length}</span>
                    </div>
                    <ul class="participant-list">
                        {#each conversationParticipants as participant (participant.id)}
                            <li class="participant-item">
                                <span class="participant-avatar" aria-hidden="true">
                                    {participant.name.slice(0, 1).toUpperCase()}
                                </span>
                                <div class="participant-copy">
                                    <strong>@{participant.name}</strong>
                                    {#if participant.role || participant.modelId}
                                        <small class="inspector-muted">
                                            {[participant.role, participant.modelId].filter(Boolean).join(' · ')}
                                        </small>
                                    {/if}
                                </div>
                                <span class="status-pill">{participant.count}</span>
                            </li>
                        {/each}
                    </ul>
                </section>
            {/if}

            {#if expertChildHistory.length > 0}
                <section class="inspector-section" data-testid="inspector-expert-history-section">
                    <div class="section-row">
                        <h3>{t($locale, 'chatInspector.expertChildHistory')}</h3>
                        <span class="status-pill">{expertChildHistory.length}</span>
                    </div>
                    <ul class="expert-history-list">
                        {#each expertChildHistory as item (item.id)}
                            <li class="expert-history-item">
                                <div class="section-row">
                                    <strong>@{item.expertName}</strong>
                                    {#if item.status}
                                        <span class="status-pill" data-status={item.status}>
                                            {localizeTaskStatus(item.status, $locale)}
                                        </span>
                                    {/if}
                                </div>
                                {#if item.content}
                                    <p class="expert-history-excerpt">{item.content.slice(0, 200)}</p>
                                {/if}
                                {#if item.content.length > 200}
                                    <button
                                        type="button"
                                        class="link-mini"
                                        onclick={() =>
                                            openInlinePreview({
                                                title: `@${item.expertName}`,
                                                subtitle: [item.role, item.modelId].filter(Boolean).join(' · '),
                                                kind: 'text',
                                                text: item.content,
                                            })}
                                    >
                                        {t($locale, 'chatPage.openTextReader')}
                                    </button>
                                {/if}
                            </li>
                        {/each}
                    </ul>
                </section>
            {/if}
        </div>
        {/if}

        {#if visitedTabs.artifacts}
        <div class="inspector-tab-pane" hidden={activeTab !== 'artifacts'}>
            <InspectorArtifactsPanel actions={overlay ? undefined : refreshBtn} {streaming} active={activeTab === 'artifacts'} {conversationId} {messages} {refreshToken} onpreview={openInlinePreview} />

            <!-- Workspace Git Changes & File Review (flat, directly visible) -->
            <section class="inspector-section inspector-diff-section" data-testid="inspector-diff-section">
                <div class="section-row">
                    <h3>{t($locale, 'chatInspector.review')}</h3>
                    <div class="inspector-btn-row">
                        {#if onopenPage && conversationId}
                            <button type="button" class="compact-btn" onclick={() => onopenPage?.(`/workspace-review?conversation=${encodeURIComponent(conversationId)}`)}>{t($locale, 'chatInspector.openReview')}</button>
                        {/if}
                        {#if diffSnapshot?.isGitRepository}
                            {#each (['undo', 'redo'] as const) as action}
                                <button type="button" class="compact-btn" disabled={diffBusy || diffLoading || streaming || reviewFailed || (action === 'undo' && !diffSnapshot.entries.length)}
                                    onclick={() => void handleWorkspaceAction(action)}>{t($locale, 'chatInspector.' + action)}</button>
                            {/each}
                        {/if}
                    </div>
                </div>
                {#if diffNotice}<p class="inspector-notice" role="status">{t($locale, diffNotice)}</p>{/if}
                {#if diffError}<p class="inspector-error" role="alert">{t($locale, diffError)}</p>{/if}
                {#if diffLoading && !diffSnapshot}
                    <p class="inspector-muted">{t($locale, 'rooms.loading')}</p>
                {:else if diffSnapshot}
                    {#if diffSnapshot.truncated || diffSnapshot.files.length > 40}
                        <p class="inspector-muted" role="status">{t($locale, diffSnapshot.isGitRepository ? 'chatInspector.reviewTruncated' : 'chatInspector.filesTruncated')}</p>
                    {/if}
                    {#if diffSnapshot.isGitRepository}
                        {#if !reviewFailed && !diffSnapshot.truncated && !diffSnapshot.entries.length && !diffSnapshot.staged.text && !diffSnapshot.unstaged.text}
                            <p class="inspector-muted">{t($locale, 'chatInspector.noChanges')}</p>
                        {:else}
                            {#if diffSnapshot.entries.length > 0}
                                <ul class="diff-file-list">
                                    {#each diffSnapshot.entries as entry (entry.path)}
                                        <li class="diff-file-item">
                                            <code class="diff-status">{(entry.index + entry.worktree).trim() || 'M'}</code>
                                            <span class="diff-path">{entry.path}</span>
                                        </li>
                                    {/each}
                                </ul>
                            {/if}
                            {#if diffSnapshot.unstaged.text}
                                <details class="diff-details" open>
                                    <summary class="disclosure-toggle">{t($locale, 'chatInspector.unstaged')}</summary>
                                    <pre class="diff-pre">{diffSnapshot.unstaged.text}</pre>
                                </details>
                            {/if}
                            {#if diffSnapshot.staged.text}
                                <details class="diff-details">
                                    <summary class="disclosure-toggle">{t($locale, 'chatInspector.staged')}</summary>
                                    <pre class="diff-pre">{diffSnapshot.staged.text}</pre>
                                </details>
                            {/if}
                        {/if}
                    {:else if diffSnapshot.files.length > 0}
                        <ul class="diff-file-list">
                            {#each diffSnapshot.files.slice(0, 40) as file (file.path)}
                                <li class="diff-file-item">
                                    <span class="diff-path">{file.isDir ? `${file.path}/` : file.path}</span>
                                </li>
                            {/each}
                        </ul>
                    {:else if !diffSnapshot.failed}
                        <p class="inspector-muted">{t($locale, 'chatInspector.emptyWorkspace')}</p>
                    {/if}
                {/if}
                {#if conversationId && diffSnapshot?.isGitRepository}
                    <details class="diff-details wt-disclosure" bind:open={showWorktrees}>
                        <summary class="disclosure-toggle">{t($locale, 'chatInspector.worktrees')}</summary>
                        {#key [hostId, conversationId, diffSnapshot.root].join('\u0000')}
                            <WorkspaceWorktreesPanel {conversationId} root={diffSnapshot.root} compact
                                active={showWorktrees && activeTab === 'artifacts'}
                                {refreshToken}
                                onchanged={() => conversationId && activeTab === 'artifacts' && void loadDiffAndCheckpoints(conversationId, nextTabSignal())} />
                        {/key}
                    </details>
                {/if}
            </section>

            <section class="inspector-section">
                <h3>{t($locale, 'chatInspector.checkpoints')}</h3>
                {#if checkpointsFailed}
                    <p class="inspector-error" role="alert">{t($locale, 'chatInspector.checkpointsFailed')}</p>
                {:else if checkpointsLoading && !checkpoints.length}
                    <p class="inspector-muted" role="status">{t($locale, 'rooms.loading')}</p>
                {:else if checkpoints.length === 0}
                    <p class="inspector-muted">{t($locale, 'chatInspector.noCheckpoints')}</p>
                {:else}
                    <ul class="checkpoint-list">
                        {#each checkpoints as cp (cp.id)}
                            <li class="checkpoint-item">
                                <div class="section-row">
                                    <strong>{cp.label}</strong>
                                    {#if conversationId && !streaming}
                                        <button type="button" class="compact-btn" onclick={async () => {
                                            if (!conversationId) return;
                                            try {
                                                await restoreV2WorkspaceCheckpoint(conversationId, cp.id);
                                                pushToast(t($locale, 'chatInspector.restored'), 'success');
                                                refreshCurrentTab();
                                            } catch (err) {
                                                pushToast(errorMessage(err) || t($locale, 'chatInspector.checkpointsFailed'), 'error');
                                            }
                                        }}>{t($locale, 'chatInspector.restore')}</button>
                                    {/if}
                                </div>
                                {#if cp.createdAt}<small class="inspector-muted">{cp.createdAt}</small>{/if}
                                {#if cp.summary}<small class="inspector-muted">{cp.summary}</small>{/if}
                            </li>
                        {/each}
                    </ul>
                {/if}
            </section>

        </div>
        {/if}

        {#if visitedTabs.context}
        <div class="inspector-tab-pane" hidden={activeTab !== 'context'}>
            {@render contextOverview(false)}
            {#if hasBot && conversationId}
                {#key conversationId}
                    <details class="inspector-section bot-context" ontoggle={e => expandedBot = e.currentTarget.open ? conversationId : null}>
                        <summary class="disclosure-toggle">{t($locale, 'chatInspector.bot_context_title')}</summary>
                        {#if botReadFailed}
                            <p role="alert">{t($locale, 'chatInspector.bot_context_failed')}</p>
                        {:else if botContext === null}
                            <p>{t($locale, 'chatInspector.bot_context_empty')}</p>
                        {:else if botContext}
                            <p>{t($locale, 'chatInspector.bot_context_tokens')} · {botContext.estimated_tokens}</p>
                            <p>memory.md · {botContext.memory_tokens} / {botContext.memory_budget}</p>
                            {#if botContext.truncated.length}
                                <p>{t($locale, 'chatInspector.bot_context_trimmed')} · {botContext.truncated.join(', ')}</p>
                            {/if}
                            {#if botContext.unreadable.length}
                                <p role="alert">{t($locale, 'chatInspector.bot_context_failed')} · {botContext.unreadable.join(', ')}</p>
                            {/if}
                            <pre>{botContext.text}</pre>
                        {:else}
                            <progress></progress>
                        {/if}
                    </details>
                {/key}
            {/if}

            <!-- 2. Conversation Knowledge: Compact 3-Tab Segmented Switcher (Points | Wiki | Recall) -->
            <section class="inspector-section knowledge-segmented-section" data-testid="inspector-knowledge-section">
                <div class="section-row">
                    <h3>{t($locale, 'chatInspector.tabKnowledge')}</h3>
                </div>
                <div class="knowledge-segmented-bar" role="tablist" aria-label={t($locale, 'chatInspector.tabKnowledge')}>
                    {#each ([
                        ['points', 'chatInspector.knowledgeSegmentPoints'],
                        ['wiki', 'chatInspector.knowledgeSegmentWiki'],
                        ['recall', 'chatInspector.knowledgeSegmentRecall'],
                    ] as const) as [id, labelKey]}
                        <button type="button" role="tab" class="knowledge-seg-btn" class:active={knowledgeSubTab === id}
                            aria-selected={knowledgeSubTab === id} tabindex={knowledgeSubTab === id ? 0 : -1}
                            onkeydown={handleTabKeydown} onclick={() => (knowledgeSubTab = id)}>
                            {t($locale, labelKey)}{#if id === 'points' && knowledgePointCount} · {knowledgePointCount}{/if}
                        </button>
                    {/each}
                </div>

                {#if knowledgeSubTab === 'recall'}
                    <div data-testid="inspector-recall-section">
                        <InspectorRecallPanel {conversationId} onjump={() => { if (overlay) onclose(); }} />
                    </div>
                {:else if knowledgeLoading && !knowledgeLoaded}
                    <p class="inspector-muted">{t($locale, 'chatKnowledge.loading')}</p>
                {:else}
                    {#if knowledgeSubTab === 'points'}
                        <textarea class="knowledge-textarea compact" rows="4" bind:value={keyPointsDraft} onblur={() => { if (knowledgeDirty && !knowledgeSaving) void saveKnowledge(); }} placeholder={t($locale, 'chatInspector.knowledgeSummaryPlaceholder')} aria-label={t($locale, 'chatKnowledge.knowledgePoints')} disabled={knowledgeSaving}></textarea>
                    {:else}
                        <textarea class="knowledge-textarea compact" rows="4" bind:value={wikiDraft} onblur={() => { if (knowledgeDirty && !knowledgeSaving) void saveKnowledge(); }} placeholder={t($locale, 'chatKnowledge.wiki')} aria-label={t($locale, 'chatKnowledge.wiki')} disabled={knowledgeSaving}></textarea>
                    {/if}
                    <div class="inspector-btn-row">
                        <button type="button" class="primary compact-btn" disabled={knowledgeSaving || !knowledgeDirty} onclick={saveKnowledge}>{knowledgeSaving ? t($locale, 'rooms.saving') : t($locale, 'chatKnowledge.save')}</button>
                        <button type="button" class="compact-btn context-action" disabled={knowledgeSaving} onclick={() => conversationId && void loadKnowledge(conversationId, nextTabSignal())}>{t($locale, 'chatKnowledge.reload')}</button>
                    </div>
                    {#if knowledgeNotice}
                        <p class="inspector-notice" role="status">{knowledgeNotice}</p>
                    {/if}
                    {#if knowledgeError}
                        <p class="inspector-error" role="alert">{knowledgeError}</p>
                    {/if}
                {/if}
            </section>

            <!-- 3. Working Context: Long-term Memory Override + Use Retrieval + Capability Access -->
            <section class="inspector-section working-context-section" data-testid="inspector-working-context-section">
                <h3>{t($locale, 'chatInspector.workingContext')}</h3>
                <div class="working-context-controls">
                    <div class="wc-row">
                        <span class="wc-label">{t($locale, 'chatInspector.longTermMemory')}</span>
                        <div class="wc-segmented" role="group" aria-label={t($locale, 'chatInspector.longTermMemory')}>
                            {#each ([[null, 'chatInspector.memoryDefault'], [true, 'chatInspector.memoryEnabled'], [false, 'chatInspector.memoryDisabled']] as const) as [val, labelKey]}
                                <button type="button" class="wc-seg-btn" class:active={memoryEnabledOverride === val} aria-pressed={memoryEnabledOverride === val} disabled={workingContextSaving} onclick={() => { const prev = memoryEnabledOverride; void patchWorkingContext({ memoryEnabledOverride: val }, () => (memoryEnabledOverride = val), () => (memoryEnabledOverride = prev)); }}>{t($locale, labelKey)}</button>
                            {/each}
                        </div>
                    </div>
                    <label class="access-option wc-toggle-row">
                        <span>{t($locale, 'chatInspector.useRetrieval')}</span>
                        <input type="checkbox" role="switch" checked={useRetrieval} disabled={workingContextSaving} onchange={event => { const next = event.currentTarget.checked; const prev = useRetrieval; void patchWorkingContext({ useRetrieval: next }, () => (useRetrieval = next), () => (useRetrieval = prev)); }} />
                    </label>
                    {#if workingContextError}<p class="inspector-error" role="alert">{workingContextError}</p>{/if}
                </div>

                <details class="inspector-collapsible" bind:open={accessSectionOpen} data-testid="inspector-session-access-section">
                    <summary class="inspector-collapsible-summary disclosure-toggle">
                        <span>{t($locale, 'conversationAccess.title')}</span>
                        <span class="status-pill" hidden={!conversationAccess} class:access-pill-overridden={accessOverridden}>{t($locale, accessOverridden ? 'conversationAccess.overridden' : 'conversationAccess.inherited')}</span>
                    </summary>
                    <div class="inspector-collapsible-body">
                        <section class="inspector-section session-access-card" aria-busy={accessLoading || accessSaving}>
                            <div class="section-row">
                                <p class="inspector-muted">{t($locale, 'conversationAccess.hint')}</p>
                                {#if accessOverridden}
                                    <button type="button" class="compact-btn" disabled={accessSaving || accessLoading} onclick={() => accessOverridden && void applyConversationAccessPatch({ blocked: [] })}>{t($locale, 'conversationAccess.reset')}</button>
                                {/if}
                            </div>
                            {#if conversationAccess}
                                <div class="access-options" role="group" aria-label={t($locale, 'conversationAccess.title')}>
                                    {#each CONVERSATION_CAPABILITY_GROUPS as group (group)}
                                        {@const allowed = isCapabilityAllowed(conversationAccess, group)}
                                        {@const inherited = conversationAccess.inherited_blocked?.includes(group)}
                                        <label class="access-option">
                                            <span>{t($locale, `conversationAccess.group.${group}`)}{#if inherited} <small>{t($locale, 'conversationAccess.inherited')}</small>{/if}</span>
                                            <input type="checkbox" role="switch" checked={allowed} disabled={accessLoading || inherited} aria-disabled={accessSaving || inherited} onchange={event => { event.currentTarget.checked = allowed; void applyConversationAccessPatch({ group, allowed: !allowed }); }} />
                                        </label>
                                    {/each}
                                </div>
                            {/if}
                            {#if accessError}<p class="inspector-error" role="alert">{accessError}</p>{/if}
                        </section>
                    </div>
                </details>
            </section>

            <!-- 4. Data Sources Toggles -->
            <section class="inspector-section source-settings" data-testid="inspector-data-sources-section">
                <div class="section-row">
                    <h3>{t($locale, 'chatDataSources.title')}{#if dataSources.length} <span class="inspector-muted">{dataSources.filter(s => s.enabled && !s.blocked).length}/{dataSources.length}</span>{/if}</h3>
                    {#if onopenPage}<button type="button" class="context-action compact-btn" onclick={() => onopenPage?.('/data-sources')}>{t($locale, 'chatDataSources.manage')}</button>{/if}
                </div>
                {#if dataSources.length}<p class="inspector-muted">{t($locale, 'chatDataSources.scope')}</p>{/if}
                {#if dataSourcesNotice}<p class="inspector-notice" role="status">{dataSourcesNotice}</p>{/if}
                {#if dataSourcesLoading && !dataSources.length}
                    <p class="inspector-muted">{t($locale, 'chatDataSources.loading')}</p>
                {:else if dataSources.length === 0}
                    <p class="inspector-muted">{t($locale, 'chatDataSources.empty')}</p>
                {:else}
                    <ul class="source-list">
                        {#each dataSources as src (src.id)}
                            {@const isBlocked = src.blocked}
                            <li class="source-item" class:blocked={isBlocked}>
                                <label class="source-toggle">
                                    <strong>{src.name}</strong>
                                    <input type="checkbox" role="switch" checked={!isBlocked && src.enabled} disabled={dataSourcesSaving || isBlocked} onchange={() => void toggleDataSource(src.id)} />
                                </label>
                                <div class="source-row">
                                    {#if src.location}
                                        <details class="source-location inspector-muted"><summary class="disclosure-toggle">{sourceKindLabel(src.kind, $locale)}</summary><bdi>{src.location}</bdi></details>
                                    {:else}
                                        <small class="inspector-muted">{sourceKindLabel(src.kind, $locale)}</small>
                                    {/if}
                                    {#if isBlocked}
                                        <span class="source-blocked-badge">{t($locale, 'chatDataSources.blocked')}</span>
                                    {:else}
                                        <button type="button" class="index-btn" disabled={Boolean(indexingSourceIds[src.id])} onclick={() => void handleIndexDataSource(src)}>{indexingSourceIds[src.id] ? t($locale, 'chatInspector.indexing') : t($locale, 'chatInspector.indexNow')}</button>
                                    {/if}
                                </div>
                            </li>
                        {/each}
                    </ul>
                {/if}
                {#if dataSourcesError}<p class="inspector-error" role="alert">{dataSourcesError}</p>{/if}
            </section>

            <!-- 5. Conditional Managed Browser (hidden when healthy/connected) -->
            <InspectorBrowserPanel active={activeTab === 'context'} hideWhenConnected={true} {conversationId} {messages} {refreshToken} />
        </div>
        {/if}
        {/if}
    </div>
</aside>

<style>
    .bot-context summary { cursor: pointer; font-weight: 600; }
    .bot-context p { margin: 8px 0; font-size: var(--text-caption); }
    .bot-context pre { white-space: pre-wrap; overflow-wrap: anywhere; font-size: var(--text-caption); user-select: text; }

    .inspector-tab-pane { display: contents; }
    .inspector-body[hidden], .inspector-tab-pane[hidden] { display: none; }
    /* Shared primitives: truncation, vertical stacks, flat lists, and surface cards */
    .preview-title-stack .inspector-title,
    .preview-subtitle,
    .context-engine-val { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .preview-title-stack,
    .inspector-section,
    .task-copy,
    .root-copy,
    .participant-copy,
    .wc-row { display: flex; flex-direction: column; }
    .diff-file-list,
    .checkpoint-list,
    .source-list,
    .participant-list,
    .expert-history-list { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 8px; }
    .inspector-notice,
    .plan-card,
    .diff-file-list,
    .diff-details,
    .checkpoint-item,
    .focus-spotlight,
    .main-session-root,
    .delegation-node,
    .participant-item,
    .expert-history-item { border: 1px solid var(--glass-rim); background: var(--surface); }

    .preview-header-title { display: flex; align-items: center; gap: 6px; min-width: 0; flex: 1; }
    .preview-title-stack { min-width: 0; gap: 1px; }
    .preview-subtitle { font-size: var(--text-micro); color: var(--muted); }
    .inspector-preview-body { display: flex; flex-direction: column; gap: 10px; padding: 12px; flex: 1; min-height: 0; overflow-y: auto; }
    .inspector-image-stage {
        position: relative; display: flex; align-items: center; justify-content: center;
        padding: 24px 16px 32px; border: 1px solid var(--glass-rim); border-radius: 16px; background-color: var(--surface-subtle);
        background-image:
            linear-gradient(45deg, color-mix(in srgb, var(--content) 6%, transparent) 25%, transparent 25%),
            linear-gradient(-45deg, color-mix(in srgb, var(--content) 6%, transparent) 25%, transparent 25%),
            linear-gradient(45deg, transparent 75%, color-mix(in srgb, var(--content) 6%, transparent) 75%),
            linear-gradient(-45deg, transparent 75%, color-mix(in srgb, var(--content) 6%, transparent) 75%);
        background-size: 16px 16px; background-position: 0 0, 0 8px, 8px -8px, -8px 0; min-height: 200px;
    }
    .inspector-image-full { max-width: 100%; max-height: calc(100dvh - 200px); object-fit: contain; border-radius: 10px; box-shadow: 0 2px 12px rgb(0 0 0 / 0.14); }
    .inspector-image-full.pixel-crisp { min-width: 72px; min-height: 72px; image-rendering: pixelated; }
    .image-dims-badge {
        position: absolute; right: 10px; bottom: 8px; padding: 2px 10px; border-radius: 999px;
        border: 1px solid var(--glass-rim); background: color-mix(in srgb, var(--surface-elevated) 88%, transparent);
        backdrop-filter: blur(6px); font-family: var(--font-code); font-size: var(--text-micro); color: var(--muted); font-variant-numeric: tabular-nums;
    }
    .inspector-pdf-actions { display: flex; flex-wrap: wrap; gap: 8px; }
    .pdf-toolbar-pill {
        display: inline-flex; align-items: center; justify-content: center; gap: 5px; min-height: 30px; padding: 4px 12px;
        border-radius: 999px; border: 1px solid var(--control-border); background: var(--surface); color: var(--content);
        font-size: var(--text-caption); font-weight: 500; text-decoration: none; cursor: pointer;
        transition: background-color var(--motion-fast) ease, border-color var(--motion-fast) ease;
    }
    .pdf-toolbar-pill:hover { background: var(--control-hover-bg); border-color: var(--control-hover-border); }
    .inspector-pdf-frame { width: 100%; flex: 1; min-height: 480px; border: 1px solid var(--glass-rim); border-radius: 16px; background: var(--surface-subtle); }
    .inspector-text-preview {
        margin: 0; padding: 14px 16px; border: 1px solid var(--glass-rim); border-radius: 16px; background: var(--surface); color: var(--content);
        font-family: var(--font-code); font-size: var(--text-caption); line-height: 1.55; tab-size: 4; white-space: pre; overflow-x: auto; user-select: text;
    }

    /* Drawer shell & header */
    .inspector-scrim { display: none; }
    .inspector-drawer {
        width: 360px; flex-shrink: 0; display: flex; flex-direction: column; min-height: 0;
        border-left: 1px solid var(--hairline); background: var(--panel); color: var(--content); position: relative;
    }
    .inspector-header { display: flex; align-items: center; justify-content: space-between; padding: 8px 12px; border-bottom: 1px solid var(--hairline); gap: 8px; }
    .inspector-header:has(+ .inspector-tabs-wrap) { border-bottom: 0; padding-bottom: 4px; }
    .inspector-docked-actions { justify-content: flex-end; padding-bottom: 4px; }
    .inspector-docked-refresh,
    .inspector-docked-refresh:not(:disabled) { width: 26px; height: 26px; min-width: 26px; min-height: 26px; }
    .inspector-empty-card { padding: 14px; border-radius: 14px; border: 1px solid var(--hairline); background: var(--surface); }
    .inspector-title { margin: 0; font-size: var(--text-detail); font-weight: 600; }
    .inspector-header-actions { display: flex; align-items: center; gap: 4px; }
    .inspector-icon-btn,
    .inspector-icon-btn:not(:disabled) {
        display: grid; place-items: center; width: 32px; height: 32px; min-width: 32px; min-height: 32px; padding: 0;
        border: 1px solid transparent; border-radius: 999px; background: transparent; box-shadow: none; color: var(--muted);
        cursor: pointer; transition: background-color var(--motion-fast) ease, color var(--motion-fast) ease;
    }
    .inspector-icon-btn:not(:disabled):hover { color: var(--content); border-color: transparent; background: var(--composer-pill-hover-bg); }
    .inspector-icon-btn.copied { color: var(--success); }
    .meta-inline-icon { fill: none; stroke: currentColor; stroke-linecap: round; stroke-linejoin: round; }
    .meta-inline-icon { width: 12px; height: 12px; flex: none; stroke-width: 1.75; }

    .inspector-tabs-wrap { padding: 8px 10px; border-bottom: 1px solid var(--hairline); background: var(--panel); }
    .inspector-tabs { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 3px; padding: 3px; background: var(--glass-track-bg); border: 1px solid var(--glass-track-border); border-radius: 999px; }
    .inspector-tab {
        min-width: 0; min-height: 28px; padding: 4px 6px; border: 1px solid transparent; border-radius: 999px; background: transparent;
        box-shadow: none; color: var(--muted); font-size: var(--text-caption); line-height: 1.25; text-align: center;
        white-space: normal; overflow-wrap: anywhere; cursor: pointer;
    }
    .inspector-tab:not(:disabled):hover { color: var(--content); border-color: transparent; background: var(--composer-pill-hover-bg); }
    .inspector-tab.active,
    .inspector-tab.active:not(:disabled):hover { background: var(--glass-pill-bg); border-color: var(--glass-pill-border); box-shadow: var(--glass-pill-shadow); color: var(--content); font-weight: 600; }
    .inspector-body { flex: 1; min-height: 0; overflow-y: auto; overscroll-behavior: contain; padding: 12px; display: flex; flex-direction: column; gap: 16px; }
    .inspector-body > :global(*) { flex-shrink: 0; }
    .inspector-section { gap: 8px; }
    .inspector-section h3 { margin: 0; font-size: var(--text-detail); font-weight: 600; color: var(--content); overflow-wrap: anywhere; }

    /* Collapsible sections */
    .inspector-collapsible { border: 1px solid var(--group-edge); border-radius: var(--panel-radius); background: var(--surface); overflow: hidden; }
    .inspector-collapsible-summary { padding: 12px 14px; font-size: var(--text-detail); font-weight: 600; color: var(--content); user-select: none; }
    .inspector-collapsible-summary:focus-visible { outline: 2px solid var(--info); outline-offset: -2px; }
    .inspector-collapsible-summary > span:first-child { flex: 1; overflow-wrap: anywhere; }
    .inspector-collapsible[open] > .inspector-collapsible-summary { border-bottom: 1px solid var(--row-divider); }
    .inspector-collapsible-body { padding: 12px 14px; display: flex; flex-direction: column; gap: 12px; }

    .section-row { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
    .inspector-muted { margin: 0; font-size: var(--text-caption); color: var(--muted); }
    .inspector-notice,
    .inspector-error { margin: 0; padding: 10px 12px; border-radius: 14px; font-size: var(--text-caption); }
    .inspector-error { border: 1px solid var(--danger-border); background: var(--danger-bg); color: var(--danger); }

    /* Plan, goal, forms & buttons */
    .plan-card { padding: 14px 16px; border-radius: var(--radius-card); display: flex; flex-direction: column; gap: 8px; font-size: var(--text-caption); }
    .plan-card[data-status='awaiting_approval'] { border-color: var(--primary); }
    .plan-steps { margin: 0; padding-inline-start: 18px; display: flex; flex-direction: column; gap: 3px; }
    .plan-preview { margin: 0; white-space: pre-wrap; overflow-wrap: anywhere; font-size: var(--text-micro); color: var(--muted); }

    .status-pill { padding: 1px 7px; border-radius: 999px; border: 1px solid var(--border); background: var(--accent-subtle); font-size: var(--text-micro); font-weight: 550; color: var(--muted); white-space: nowrap; }
    .status-pill[data-status='completed'] { color: var(--success); border-color: color-mix(in srgb, var(--success) 40%, var(--border)); background: color-mix(in srgb, var(--success) 12%, transparent); }
    .status-pill[data-status='failed'],
    .status-pill[data-status='error'] { color: var(--danger); border-color: color-mix(in srgb, var(--danger) 40%, var(--border)); background: color-mix(in srgb, var(--danger) 12%, transparent); }
    .status-pill[data-status='running'] { max-width: 100%; white-space: normal; overflow-wrap: anywhere; color: color-mix(in srgb, var(--info) 75%, var(--content)); border-color: color-mix(in srgb, var(--info) 40%, var(--border)); background: color-mix(in srgb, var(--info) 12%, transparent); }

    .knowledge-textarea { width: 100%; padding: 8px 12px; border: 1px solid var(--input-border); border-radius: var(--radius-control); background: var(--input-bg); color: var(--content); font-size: var(--text-caption); }
    .knowledge-textarea { resize: vertical; }
    .knowledge-textarea.compact { min-height: 108px; border-radius: 13px; padding: 10px 12px; line-height: 1.55; font-size: var(--text-detail); }
    .inspector-btn-row { display: flex; flex-wrap: wrap; gap: 6px; }
    .knowledge-segmented-section .inspector-btn-row { justify-content: flex-end; }
    .compact-btn { min-height: 30px; min-width: 0; max-width: 100%; padding: 4px 12px; font-size: var(--text-caption); border-radius: 8px; white-space: normal; }

    /* Tasks & delegation */
    .task-title-row { display: flex; align-items: center; flex-wrap: wrap; gap: 5px; }
    .task-stop-btn, .task-run-btn { margin-inline-start: auto; min-height: 30px; padding: 3px 10px; font-size: var(--text-caption); border-radius: 8px; flex: none; }
    .task-run-btn { max-width: 46%; white-space: normal; overflow-wrap: anywhere; }
    .task-copy { gap: 2px; min-width: 0; flex: 1; overflow-wrap: anywhere; }
    .task-label { font-family: var(--font-code, monospace); font-size: var(--text-caption); }
    .task-label.assigned { font: inherit; font-size: var(--text-detail); font-weight: 600; }

    /* Diff & checkpoints */
    .diff-file-list { gap: 0; border-radius: var(--panel-radius); padding-inline: 12px; }
    .diff-file-item { display: flex; align-items: baseline; gap: 6px; padding-block: 9px; font-size: var(--text-caption); }
    .diff-file-item + .diff-file-item { border-top: 1px solid var(--row-divider); }
    .diff-status { font-size: var(--text-micro); color: var(--info); min-width: 18px; }
    .diff-path { overflow-wrap: anywhere; font-family: var(--font-code, monospace); }
    .diff-details { border-radius: var(--panel-radius); font-size: var(--text-caption); }
    .inspector-diff-section > .section-row { flex-wrap: wrap; }
    .diff-details > summary { padding: 10px 12px; font-size: var(--text-detail); font-weight: 550; color: var(--content); border-radius: inherit; }
    .diff-pre { margin: 0 12px 12px; max-height: 240px; overflow: auto; font-size: var(--text-caption); white-space: pre; }
    .checkpoint-item { display: flex; flex-direction: column; gap: 3px; padding: 10px 12px; border-radius: 14px; font-size: var(--text-caption); }

    /* Context panel & donut chart */
    .context-est-pill { display: inline-flex; align-items: center; padding: 1px 7px; border-radius: 999px; border: 1px solid var(--hairline); background: var(--surface-subtle); color: var(--muted); font-size: var(--text-micro); font-weight: 500; }
    .context-panel { padding: 12px 16px 24px; gap: 18px; }
    .context-panel .inspector-section h3 { margin-inline-end: auto; }
    .context-panel .context-action { background: transparent; box-shadow: none; border: none; color: var(--info); max-width: 55%; flex-shrink: 1; overflow-wrap: anywhere; padding: 4px 6px; white-space: normal; }
    .context-panel .context-action:hover:not(:disabled) { background: var(--hairline); }
    .context-panel .source-list { background: var(--surface); padding: 0 12px; border-radius: 12px; gap: 0; }
    .source-item:first-child { border-top: none; }
    .context-visual-card { display: flex; flex-direction: column; gap: 12px; }
    .context-visual-row { display: flex; align-items: center; flex-wrap: wrap; gap: 12px; }
    .context-donut-wrap { position: relative; width: 104px; height: 104px; flex: none; display: grid; place-items: center; }
    .context-donut-svg { display: block; width: 104px; height: 104px; }
    .context-donut-track { stroke: color-mix(in srgb, var(--border) 65%, transparent); }
    .context-donut-seg { transition: stroke-dasharray 240ms ease, stroke-dashoffset 240ms ease; }
    .context-donut-center { position: absolute; inset: 0; display: flex; flex-direction: column; align-items: center; justify-content: center; text-align: center; pointer-events: none; padding: 0 10px; }
    .context-donut-pct { font-size: 1rem; font-weight: 700; line-height: 1.15; font-variant-numeric: tabular-nums; color: var(--content); }
    .context-donut-ratio { font-size: var(--text-micro); line-height: 1.25; color: var(--muted); font-variant-numeric: tabular-nums; margin-top: 2px; }
    .cache-hit-card { display: grid; grid-template-columns: 1fr auto; align-items: center; gap: 3px 8px; padding: 10px 12px; border-radius: 10px; background: color-mix(in srgb, var(--content) 4%, transparent); }
    .cache-hit-head { display: flex; align-items: center; gap: 6px; }
    .cache-hit-dot,
    .context-legend-dot { width: 7px; height: 7px; border-radius: 50%; flex: none; }
    .cache-hit-dot { background: var(--muted); }
    .cache-hit-card[data-tier='high'] .cache-hit-dot { background: var(--success); }
    .cache-hit-card[data-tier='medium'] .cache-hit-dot { background: var(--warning); }
    .cache-hit-label { font-size: var(--text-micro); font-weight: 550; color: var(--muted); }
    .cache-hit-value { font-size: var(--text-panel); font-weight: 700; line-height: 1.15; font-variant-numeric: tabular-nums; color: var(--content); }
    .cache-hit-card[data-tier='high'] .cache-hit-value { color: var(--success); }
    .cache-hit-card[data-tier='medium'] .cache-hit-value { color: var(--warning); }
    .cache-hit-card[data-tier='neutral'] { flex: 1; }
    .cache-hit-sub { grid-column: 1 / -1; padding-inline-start: 13px; font-size: var(--text-micro); color: var(--muted); font-variant-numeric: tabular-nums; overflow-wrap: anywhere; }
    .context-legend { flex: 1 1 140px; min-width: 0; list-style: none; margin: 0; padding: 0; display: grid; gap: 5px; }
    .context-legend-item { display: flex; align-items: center; gap: 6px; min-width: 0; font-size: var(--text-caption); }
    .context-legend-name { color: var(--muted); overflow-wrap: anywhere; }
    .context-legend-val { margin-inline-start: auto; font-variant-numeric: tabular-nums; font-weight: 600; color: var(--content); flex: none; }

    /* Data sources */
    .source-item { padding-block: 8px; min-width: 0; border-top: 1px solid var(--hairline); overflow-wrap: anywhere; }
    .source-row,
    .source-toggle { display: flex; align-items: center; gap: 8px; justify-content: space-between; }
    .source-toggle { min-height: 44px; padding: 0; font-size: var(--text-detail); }
    .source-toggle strong { flex: 1; min-width: 0; }
    .source-toggle input { flex-shrink: 0; }
    .source-row { flex-wrap: wrap; }
    .source-location { flex: 1 1 110px; min-width: 0; }
    .source-location[open] { flex-basis: 100%; }
    .source-location summary { min-height: 34px; padding-block: 8px; cursor: pointer; }
    .index-btn { min-height: 34px; padding: 2px 10px; font-size: var(--text-caption); }
    .source-blocked-badge { display: inline-flex; align-items: center; padding: 1px 6px; border-radius: 999px; border: 1px solid var(--border); background: var(--canvas); color: var(--muted); font-size: var(--text-micro); font-weight: 600; line-height: 1.4; }

    /* Focus spotlight & delegation graph */
    .focus-spotlight { display: flex; flex-direction: column; gap: 8px; padding: 14px 16px; border-radius: var(--radius-card); box-shadow: var(--surface-shadow); }
    .focus-spotlight[data-status='running'],
    .focus-spotlight[data-status='in_progress'],
    .focus-spotlight[data-status='executing'] { border-color: color-mix(in srgb, var(--action) 42%, var(--border)); }
    .focus-eyebrow-row { display: flex; align-items: center; flex-wrap: wrap; gap: 6px; }
    .focus-dot { width: 7px; height: 7px; border-radius: 999px; background: var(--muted); flex-shrink: 0; }
    .focus-dot.live { background: var(--success); box-shadow: 0 0 0 3px color-mix(in srgb, var(--success) 20%, transparent); }
    .focus-eyebrow { font-size: var(--text-micro); font-weight: 700; letter-spacing: 0.04em; color: var(--muted); margin-inline-end: auto; }
    .focus-title { font-size: var(--text-panel); line-height: 1.35; color: var(--content); word-break: break-word; }
    .focus-meta-row,
    .node-meta-row { display: flex; align-items: center; flex-wrap: wrap; gap: 6px; }
    .focus-agent-pill { padding: 1px 7px; border-radius: 999px; font-size: var(--text-micro); font-weight: 600; background: var(--accent-subtle); color: var(--content); border: 1px solid var(--border); }
    .task-meta-badge {
        display: inline-flex; align-items: center; gap: 4px; max-width: 150px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap;
        padding: 2px 8px; border-radius: 999px; font-size: var(--text-micro); font-weight: 500;
        font-family: var(--font-mono, ui-monospace, SFMono-Regular, Menlo, monospace);
        background: color-mix(in srgb, var(--content) 6%, transparent); color: var(--muted); border: 1px solid var(--glass-rim);
    }
    .task-tool-badge { color: var(--content); }
    .task-target-badge { max-width: 220px; color: var(--muted); }
    .node-edge-tag { font-size: var(--text-micro); color: var(--muted); }
    .focus-sub { margin: 0; font-size: var(--text-caption); line-height: 1.4; color: var(--muted); }
    .coordinator-hint { margin: 0; font-size: var(--text-detail); line-height: 1.5; color: var(--content); text-wrap: balance; }
    .focus-progress { display: flex; align-items: center; gap: 8px; }
    .focus-progress-track { flex: 1; height: 4px; border-radius: 999px; background: color-mix(in srgb, var(--content) 10%, transparent); overflow: hidden; }
    .focus-progress-fill { height: 100%; border-radius: 999px; background: var(--info); transition: width 180ms ease; }
    .focus-progress-count { font-size: var(--text-micro); font-variant-numeric: tabular-nums; color: var(--muted); }
    .link-mini { background: none; border: none; padding: 0; font-size: var(--text-micro); color: var(--accent); cursor: pointer; text-decoration: underline; text-decoration-color: color-mix(in srgb, var(--accent) 42%, transparent); text-underline-offset: 2px; }
    .link-mini:hover { text-decoration-color: var(--accent); }

    .delegation-graph { display: flex; flex-direction: column; gap: 0; }
    .main-session-root { display: flex; align-items: center; gap: 10px; padding: 12px 14px; border-radius: var(--radius-card); }
    .main-session-root.active { border-color: color-mix(in srgb, var(--accent) 38%, var(--glass-rim)); }
    .root-monogram,
    .node-avatar,
    .participant-avatar { border-radius: 999px; display: inline-flex; align-items: center; justify-content: center; flex-shrink: 0; }
    .root-monogram { width: 28px; height: 28px; font-size: var(--text-detail); font-weight: 700; background: var(--primary-bg); border: 1px solid var(--primary-border); color: var(--on-primary-btn, var(--on-primary)); }
    .node-avatar,
    .participant-avatar { width: 24px; height: 24px; font-size: var(--text-micro); background: var(--accent-subtle); color: var(--content); }
    .node-avatar { font-weight: 700; border: 1px solid var(--glass-rim); margin-top: 1px; }
    .participant-avatar { font-weight: 650; }
    .root-copy { gap: 1px; min-width: 0; flex: 1; }
    .root-copy strong { font-size: var(--text-detail); color: var(--content); }
    .delegation-empty { margin: 8px 0 0 14px; padding-left: 12px; border-left: 1.5px solid var(--border); }
    .delegation-branches { list-style: none; border-left: 1.5px solid var(--border); display: flex; flex-direction: column; }
    .delegation-branches { margin: 0 0 0 13px; padding: 8px 0 0 14px; gap: 8px; }
    .delegation-branch { position: relative; }
    .delegation-branch::before { content: ''; position: absolute; left: -14px; top: 17px; width: 14px; height: 1.5px; background: var(--border); }
    .delegation-node { display: flex; align-items: flex-start; gap: 9px; padding: 12px 14px; border-radius: 16px; cursor: pointer; transition: border-color 140ms ease, background 140ms ease; }
    .delegation-node.assigned { flex-wrap: wrap; }
    .delegation-node.assigned .focus-task { flex-basis: 168px; }
    .delegation-node.assigned .task-run-btn { max-width: 100%; }
    .delegation-node:hover { border-color: color-mix(in srgb, var(--action) 45%, var(--glass-rim)); }
    .delegation-node.focused { border-color: var(--action); background: color-mix(in srgb, var(--action) 6%, var(--surface)); }
    .focus-task {
        display: flex; flex: 1; min-width: 0; gap: 9px; padding: 0; background: none;
        border: 0; font: inherit; color: inherit; text-align: start; cursor: pointer;
    }
    .focus-task:focus-visible { outline: 2px solid var(--action); outline-offset: 4px; }
    .task-checklist { display: grid; gap: 8px; list-style: none; margin: 0; padding: 0; }
    .task-checklist li { display: flex; align-items: baseline; gap: 10px; justify-content: space-between; font-size: var(--text-caption); overflow-wrap: anywhere; }

    /* Overlay & responsive drawer */
    .inspector-scrim.overlay { display: block; position: fixed; inset: 0; z-index: 49; background: var(--dialog-scrim); }
    .inspector-drawer.overlay {
        position: fixed; inset: 0 0 0 auto; padding-top: env(safe-area-inset-top, 0px); padding-bottom: env(safe-area-inset-bottom, 0px);
        width: min(92vw, 380px) !important; z-index: 50; box-shadow: var(--dialog-shadow); outline: none;
    }
    @media (max-width: 1024px) { .inspector-drawer { width: 300px; } }
    @media (pointer: coarse), (max-width: 760px) {
        .inspector-icon-btn,
        .inspector-icon-btn:not(:disabled) { width: 44px; height: 44px; min-width: 44px; min-height: 44px; }
        .inspector-tab,
        .compact-btn,
        .task-stop-btn,
        .task-run-btn,
        .index-btn,
        .pdf-toolbar-pill { min-height: 44px; }
        .knowledge-textarea.compact { font-size: max(16px, 1rem); }
    }
    @media (max-width: 760px) {
        .inspector-scrim { display: block; position: fixed; inset: 0; z-index: 49; background: var(--dialog-scrim); }
        .inspector-drawer,
        .inspector-drawer.overlay {
            position: fixed; inset: 0 0 0 auto; padding-top: env(safe-area-inset-top, 0px); padding-bottom: env(safe-area-inset-bottom, 0px);
            width: min(92vw, 340px) !important; z-index: 50; box-shadow: var(--dialog-shadow);
        }
    }

    /* Access, working context, segmented bars, participants & expert history */
    .session-access-card { display: grid; gap: 10px; }
    .access-pill-overridden { background: color-mix(in srgb, var(--warning) 12%, transparent); color: var(--warning); }
    .session-access-card .section-row,
    .source-settings .section-row { flex-wrap: wrap; }
    .session-access-card .inspector-muted { flex: 1 1 150px; }
    .access-options { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(130px, 100%), 1fr)); column-gap: 18px; }
    .access-option { display: flex; align-items: center; justify-content: space-between; min-height: 44px; padding: 4px 0; font-size: var(--text-detail); overflow-wrap: anywhere; }
    .context-engine-row { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding-top: 8px; border-top: 1px solid var(--hairline); font-size: var(--text-caption); }
    .context-engine-val { font-weight: 600; color: var(--content); }
    .knowledge-segmented-bar,
    .wc-segmented { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 2px; padding: 2px; border-radius: 10px; border: 1px solid var(--glass-track-border); background: var(--glass-track-bg); }
    .wc-segmented { display: flex; }
    .wc-seg-btn { flex: 1 1 auto; }
    .knowledge-seg-btn,
    .wc-seg-btn {
        min-height: var(--control-hit-size); min-width: 0; padding: 3px 6px; border: 0; border-radius: 8px; background: transparent;
        color: var(--muted); font-size: var(--text-caption); font-weight: 500; white-space: normal; overflow-wrap: anywhere;
        transition: background-color 120ms ease, color 120ms ease;
    }
    .knowledge-seg-btn:hover,
    .wc-seg-btn:hover { color: var(--content); }
    .knowledge-seg-btn.active,
    .wc-seg-btn.active { background: var(--glass-pill-bg); color: var(--content); font-weight: 600; box-shadow: var(--glass-pill-shadow); }
    .working-context-controls { display: flex; flex-direction: column; gap: 8px; padding: 10px 12px; border-radius: 14px; border: 1px solid var(--group-edge); background: var(--surface); box-shadow: var(--surface-shadow); }
    .wc-row { gap: 6px; }
    .wc-label { font-size: var(--text-caption); font-weight: 500; color: var(--content); }
    .wc-toggle-row { min-height: var(--control-hit-size); padding: 2px 0; }
    .participant-item { display: flex; align-items: center; gap: 8px; padding: 8px 10px; border-radius: 12px; font-size: var(--text-caption); }
    .participant-copy { min-width: 0; flex: 1; }
    .expert-history-item { display: flex; flex-direction: column; gap: 6px; padding: 10px 12px; border-radius: 12px; font-size: var(--text-caption); }
    .expert-history-excerpt { margin: 0; font-size: var(--text-caption); line-height: 1.45; color: var(--muted); white-space: pre-wrap; overflow-wrap: anywhere; }
</style>
