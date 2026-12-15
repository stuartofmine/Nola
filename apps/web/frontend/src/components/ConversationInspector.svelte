<script lang="ts">
    import { sourceKindLabel } from '../lib/sourceKindLabel';
    import { onDestroy, tick, untrack } from 'svelte';
    import { locale, localizedToolName, t, type Locale } from '../lib/i18n';
    import { errorMessage, isAbortError } from '../lib/api';
    import { copyTextToClipboard } from '../lib/clipboard';
    import { pushToast } from '../lib/toast';
    import {
        clearV2ConversationGoal,
        compactV2Conversation,
        getV2ConversationConfiguration,
        getV2ConversationGoal,
        getV2ConversationPlan,
        getV2WorkspaceDiff,
        indexV2DataSource,
        listV2ConversationDataSources,
        listV2WorkspaceCheckpoints,
        patchV2ConversationConfiguration,
        redoV2Workspace,
        setV2ConversationDataSource,
        saveV2ConversationGoal,
        sleepWithAbort,
        stopV2ConversationTask,
        subscribeV2ConversationTasks,
        undoV2Workspace,
        updateV2ConversationPlan,
        type V2ContextBreakdown,
        type V2ConversationGoal,
        type V2ConversationPlan,
        type V2ConversationRuntimeSnapshot,
        type V2DataSourceItem,
        type V2Message,
        type V2SubagentTask,
        type V2TokenUsage,
        type V2WorkspaceCheckpoint,
        type V2WorkspaceDiffSnapshot,
    } from '../lib/v2Chat';
    import {
        buildDonutModel,
        classifyCacheHitRate,
        CONTEXT_SEGMENT_COLORS,
        formatCompactTokens,
        resolveCacheHitRate,
        resolveContextBreakdown,
        type ContextSegmentKey,
    } from '../lib/contextBreakdown';
    import InspectorArtifactsPanel from './InspectorArtifactsPanel.svelte';
    import InspectorBrowserPdfPanel from './InspectorBrowserPdfPanel.svelte';
    import InspectorRecallPanel from './InspectorRecallPanel.svelte';
    import PrototypeIcon from './PrototypeIcon.svelte';
    import WorkspaceWorktreesPanel from './WorkspaceWorktreesPanel.svelte';
    import { trapFocusTarget } from '../lib/workspaceLayout';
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
        type ConversationCapabilityGroup,
    } from '../lib/securityPolicy';

    let {
        conversationId,
        messages,
        usage,
        streaming = false,
        width,
        overlay = false,
        initialTab = 'tasks',
        plan = null,
        runtimeSnapshot = null,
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
        messages: V2Message[];
        usage: V2TokenUsage;
        streaming?: boolean;
        width?: number;
        overlay?: boolean;
        initialTab?: LegacyInspectorTab;
        plan?: V2ConversationPlan | null;
        runtimeSnapshot?: V2ConversationRuntimeSnapshot | null;
        contextBreakdown?: V2ContextBreakdown | null;
        executionEngineLabel?: string;
        previewItem?: InspectorPreviewItem | null;
        onclearpreview?: () => void;
        onclose: () => void;
        ontabchange?: (tab: InspectorRegion) => void;
        onopenPage?: (path: string) => void;
        oncompacted?: (summary: string) => void;
        onplanchange?: (next: V2ConversationPlan) => void;
    } = $props();

    let activeTab = $state<InspectorRegion>('tasks');
    let knowledgeSubTab = $state<'points' | 'wiki' | 'recall'>('points');
    let dataSourcesSectionOpen = $state(true);
    let accessSectionOpen = $state(true);
    let memoryEnabledOverride = $state<boolean | null>(null);
    let useRetrieval = $state<boolean>(true);
    let workingContextSaving = $state(false);
    let workingContextError = $state('');

    function setActiveTab(next: InspectorRegion) {
        if (activeTab === next) return;
        activeTab = next;
        ontabchange?.(next);
    }

    $effect(() => {
        if (!initialTab) return;
        activeTab = normalizeInspectorTab(initialTab);
        if (initialTab === 'recall') knowledgeSubTab = 'recall';
        if (initialTab === 'knowledge') knowledgeSubTab = 'points';
        if (initialTab === 'data-sources') dataSourcesSectionOpen = true;
    });
    let refreshToken = $state(0);
    let localPreview = $state<InspectorPreviewItem | null>(null);
    let previewCopied = $state(false);
    let previewImageDims = $state<{ width: number; height: number } | null>(null);
    const activePreview = $derived(previewItem ?? localPreview);

    const usingSnapshotUsage = $derived.by(() => {
        const snapUsage = runtimeSnapshot?.conversation_cache_usage;
        return Boolean(snapUsage && snapUsage.input_tokens > usage.input_tokens);
    });
    const effectiveCacheUsage = $derived(
        usingSnapshotUsage && runtimeSnapshot?.conversation_cache_usage
            ? runtimeSnapshot.conversation_cache_usage
            : usage,
    );
    const effectiveCacheHitRate = $derived(
        resolveCacheHitRate(
            effectiveCacheUsage,
            usingSnapshotUsage ? runtimeSnapshot?.cache_hit_rate : undefined,
        ),
    );
    const cacheHitTier = $derived(
        classifyCacheHitRate(effectiveCacheHitRate, effectiveCacheUsage.input_tokens),
    );

    const EMPTY_BREAKDOWN: V2ContextBreakdown = {
        system_tokens: 0,
        tools_tokens: 0,
        memory_tokens: 0,
        history_tokens: 0,
        output_reserved_tokens: 0,
        remaining_tokens: 128_000,
        context_window_tokens: 128_000,
        estimated: true,
    };
    let resolvedBreakdown = $state<V2ContextBreakdown>(EMPTY_BREAKDOWN);
    let lastBreakdownComputedAt = 0;
    let breakdownThrottleTimer: ReturnType<typeof setTimeout> | undefined;

    $effect(() => {
        if (activeTab !== 'context') {
            if (breakdownThrottleTimer !== undefined) {
                clearTimeout(breakdownThrottleTimer);
                breakdownThrottleTimer = undefined;
            }
            return;
        }
        const backendBreakdown =
            runtimeSnapshot?.context_breakdown ??
            runtimeSnapshot?.live_turn?.context_breakdown ??
            contextBreakdown;
        const currentUsage = effectiveCacheUsage;
        const currentMessages = messages;
        const isStreamingNow = streaming;

        const compute = () => {
            lastBreakdownComputedAt = Date.now();
            resolvedBreakdown = resolveContextBreakdown(
                backendBreakdown,
                currentUsage,
                currentMessages,
            );
        };

        if (!isStreamingNow) {
            if (breakdownThrottleTimer !== undefined) {
                clearTimeout(breakdownThrottleTimer);
                breakdownThrottleTimer = undefined;
            }
            compute();
            return;
        }

        const elapsed = Date.now() - lastBreakdownComputedAt;
        if (elapsed >= 500) {
            if (breakdownThrottleTimer !== undefined) {
                clearTimeout(breakdownThrottleTimer);
                breakdownThrottleTimer = undefined;
            }
            compute();
        } else if (breakdownThrottleTimer === undefined) {
            breakdownThrottleTimer = setTimeout(() => {
                breakdownThrottleTimer = undefined;
                if (!disposed && activeTab === 'context') {
                    compute();
                }
            }, 500 - elapsed);
        }
    });

    const donutModel = $derived(buildDonutModel(resolvedBreakdown, 40));
    const legendItems = $derived<Array<{ key: ContextSegmentKey; labelKey: string; tokens: number; color: string }>>([
        { key: 'system', labelKey: 'chatInspector.contextSegmentSystem', tokens: donutModel.breakdown.system_tokens, color: CONTEXT_SEGMENT_COLORS.system },
        { key: 'tools', labelKey: 'chatInspector.contextSegmentTools', tokens: donutModel.breakdown.tools_tokens, color: CONTEXT_SEGMENT_COLORS.tools },
        { key: 'memory', labelKey: 'chatInspector.contextSegmentMemory', tokens: donutModel.breakdown.memory_tokens, color: CONTEXT_SEGMENT_COLORS.memory },
        { key: 'history', labelKey: 'chatInspector.contextSegmentHistory', tokens: donutModel.breakdown.history_tokens, color: CONTEXT_SEGMENT_COLORS.history },
        { key: 'remaining', labelKey: 'chatInspector.contextSegmentRemaining', tokens: donutModel.breakdown.remaining_tokens, color: CONTEXT_SEGMENT_COLORS.remaining },
    ]);

    function localizeTaskStatus(status: string, currentLocale: Locale): string {
        switch (status.toLowerCase()) {
            case 'completed':
            case 'done':
                return t(currentLocale, 'chatPage.toolCompleted');
            case 'failed':
            case 'error':
                return t(currentLocale, 'chatPage.toolFailed');
            case 'running':
            case 'executing':
            case 'in_progress':
                return t(currentLocale, 'chatPage.toolRunning');
            case 'pending':
            case 'waiting':
                return t(currentLocale, 'chatPage.toolPending');
            case 'paused': return t(currentLocale, 'chatActivity.goalPaused');
            case 'needs_user': return t(currentLocale, 'chatActivity.goalNeeds_user');
            case 'scheduled': return t(currentLocale, 'chatActivity.tracePending');
            case 'queued':
                return t(currentLocale, 'chatPage.stateQueued');
            case 'cancelled':
            case 'canceled':
                return t(currentLocale, 'chatPage.toolCancelled');
            default:
                return status;
        }
    }

    $effect(() => {
        activePreview?.imageUrl;
        previewImageDims = null;
    });

    function openInlinePreview(item: InspectorPreviewItem) {
        onclearpreview?.();
        localPreview = item;
        previewCopied = false;
    }

    let previewCopyTimer: ReturnType<typeof setTimeout> | undefined;

    async function closeInlinePreview() {
        clearTimeout(previewCopyTimer);
        previewCopyTimer = undefined;
        clearTimeout(breakdownThrottleTimer);
        breakdownThrottleTimer = undefined;
        localPreview = null;
        previewCopied = false;
        onclearpreview?.();
        await tick();
        drawerEl?.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]')?.focus();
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
    const activeTabMeta = $derived(
        inspectorTabs.find(tab => tab.id === activeTab) ?? inspectorTabs[0],
    );

    function handleTabKeydown(event: KeyboardEvent & { currentTarget: HTMLButtonElement }, index: number) {
        const nextIndex =
            event.key === 'ArrowRight'
                ? (index + 1) % inspectorTabs.length
                : event.key === 'ArrowLeft'
                  ? (index + inspectorTabs.length - 1) % inspectorTabs.length
                  : event.key === 'Home'
                    ? 0
                    : event.key === 'End'
                      ? inspectorTabs.length - 1
                      : null;
        if (nextIndex === null) return;
        event.preventDefault();
        setActiveTab(inspectorTabs[nextIndex].id);
        const buttons = event.currentTarget.parentElement?.querySelectorAll<HTMLButtonElement>('[role="tab"]');
        const target = buttons?.[nextIndex];
        target?.focus();
        target?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
    }

    // Tab 1: Plan Mode, Goal & Live Subagent Tasks
    let localPlan = $state<V2ConversationPlan>({ enabled: false, status: 'idle', steps: [] });
    let planBusy = $state(false);
    let planError = $state('');
    let goal = $state<V2ConversationGoal | null>(null);
    let goalTitleDraft = $state('');
    let goalDescDraft = $state('');
    let goalLoading = $state(false);
    let goalSaving = $state(false);
    let goalError = $state('');
    let subagentTasks = $state<V2SubagentTask[]>([]);
    let stoppingTaskIds = $state<Set<string>>(new Set());
    let taskError = $state('');

    const effectivePlan = $derived(plan ?? localPlan);
    let selectedFocusTaskId = $state<string | null>(null);
    let showGoalEditor = $state(false);

    function isActiveSubagentStatus(status: string): boolean {
        return ['running', 'queued', 'waiting', 'in_progress', 'executing'].includes(status.toLowerCase());
    }

    function isStoppableTask(task: V2SubagentTask): boolean {
        return (task.kind ?? '').toLowerCase() !== 'todo' && isActiveSubagentStatus(task.status);
    }

    const realSubagentTasks = $derived.by(() =>
        displayedTasks.filter(t => (t.kind ?? '').toLowerCase() !== 'todo'),
    );
    const activeSubagentTasks = $derived.by(() =>
        realSubagentTasks.filter(t => isActiveSubagentStatus(t.status)),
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
            const explicit = displayedTasks.find(item => item.id === selectedFocusTaskId);
            if (explicit) return explicit;
        }
        return activeSubagentTasks[0] ?? null;
    });
    const currentFocusHeadline = $derived.by(() => {
        if (focusedTask) return focusedTask.title;
        if (activePlanStep) return activePlanStep.title;
        if (goal?.title) return goal.title;
        return streaming ? t($locale, 'chatPage.toolRunning') : t($locale, 'chatInspector.noLiveTasks');
    });
    const currentFocusSubtitle = $derived.by(() => {
        if (focusedTask?.detail) return focusedTask.detail;
        if (activePlanStep && goal?.title) return goal.title;
        if (goal?.description) return goal.description;
        return '';
    });
    const currentFocusStatus = $derived.by(() => {
        if (focusedTask) return focusedTask.status;
        if (activePlanStep?.status) return activePlanStep.status;
        if (streaming) return 'running';
        return goal ? 'pending' : 'idle';
    });

    // Tab 2: Diff, Checkpoints & Worktrees
    let diffSnapshot = $state<V2WorkspaceDiffSnapshot | null>(null);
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
    let knowledgeSaving = $state(false);
    let knowledgeNotice = $state('');
    let knowledgeError = $state('');

    let disposed = false;
    let tabController: AbortController | null = null;
    let tasksSseController: AbortController | null = null;
    let actionController: AbortController | null = null;
    let dataSourcesSaveController: AbortController | null = null;

    const actionTokens = {
        goalLoad: 0,
        plan: 0,
        goalSave: 0,
        stopTask: 0,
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
        actionTokens.goalLoad++;
        actionTokens.plan++;
        actionTokens.goalSave++;
        actionTokens.stopTask++;
        actionTokens.diffLoad++;
        actionTokens.diffAction++;
        actionTokens.compact++;
        actionTokens.dataSourcesLoad++;
        actionTokens.dataSourcesSave++;
        actionTokens.knowledgeLoad++;
        actionTokens.knowledgeSave++;
        actionTokens.accessLoad++;
        actionTokens.accessSave++;
        goalLoading = false;
        planBusy = false;
        goalSaving = false;
        stoppingTaskIds = new Set();
        diffLoading = false;
        diffBusy = false;
        compacting = false;
        dataSourcesLoading = false;
        dataSourcesSaving = false;
        knowledgeLoading = false;
        knowledgeSaving = false;
        accessLoading = false;
        accessSaving = false;
        conversationAccess = null;
        accessError = '';
        goal = null;
        goalTitleDraft = '';
        goalDescDraft = '';
        goalError = '';
        showGoalEditor = false;
        localPlan = { enabled: false, status: 'idle', steps: [] };
        planError = '';
        subagentTasks = [];
        selectedFocusTaskId = null;
        taskError = '';
        diffSnapshot = null;
        checkpoints = [];
        diffNotice = '';
        diffError = '';
        compactNotice = '';
        compactError = '';
        dataSources = [];
        dataSourcesNotice = '';
        dataSourcesError = '';
        savedKeyPoints = '';
        keyPointsDraft = '';
        savedWiki = '';
        wikiDraft = '';
        knowledgeNotice = '';
        knowledgeError = '';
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
        clearTimeout(breakdownThrottleTimer);
        breakdownThrottleTimer = undefined;
        tabController?.abort();
        tabController = null;
        tasksSseController?.abort();
        tasksSseController = null;
        actionController?.abort();
        actionController = null;
        dataSourcesSaveController?.abort();
        dataSourcesSaveController = null;
    });

    // Structural key ignoring streaming content/reasoning deltas so fallbackTodos
    // and message counts do not rebuild arrays at 60fps during active streaming.
    const transcriptStructureKey = $derived.by(() => {
        let userCount = 0;
        let assistantCount = 0;
        let completedTodoCalls = 0;
        let lastTodoCallId = '';
        for (let i = 0; i < messages.length; i++) {
            const msg = messages[i];
            if (msg.role === 'user') userCount++;
            else if (msg.role === 'assistant') assistantCount++;
            const tcs = msg.toolCalls;
            if (tcs) {
                for (let j = 0; j < tcs.length; j++) {
                    const tc = tcs[j];
                    if (tc.name === 'update_agent_todos' && tc.status === 'completed') {
                        completedTodoCalls++;
                        lastTodoCallId = tc.callId;
                    }
                }
            }
        }
        return `${conversationId}:${messages.length}:${userCount}:${assistantCount}:${completedTodoCalls}:${lastTodoCallId}`;
    });

    const fallbackTodos = $derived.by(() => {
        transcriptStructureKey;
        const currentMessages = untrack(() => messages);
        let items: V2SubagentTask[] = [];
        for (const msg of currentMessages) {
            for (const tc of msg.toolCalls ?? []) {
                if (tc.name !== 'update_agent_todos' || tc.status !== 'completed') continue;
                const args = tc.arguments && typeof tc.arguments === 'object' ? tc.arguments as Record<string, unknown> : null;
                const todos = args?.todos ?? args?.tasks;
                if (!Array.isArray(todos)) continue;
                items = todos.flatMap((row, index) => {
                    if (!row || typeof row !== 'object') return [];
                    const title = String(row.title ?? row.content ?? '').trim();
                    if (!title) return [];
                    const status: V2SubagentTask['status'] =
                        row.status === 'completed' || row.status === 'done' ? 'completed'
                        : row.status === 'failed' ? 'failed'
                        : row.status === 'in_progress' ? 'running' : 'queued';
                    return [{ id: `${tc.callId}-todo-${index}`, title, status, kind: 'todo' }];
                });
            }
        }
        return items;
    });

    const displayedTasks = $derived(subagentTasks.length > 0 ? subagentTasks : fallbackTodos);

    const rootTasks = $derived.by(() => {
        const ids = new Set(displayedTasks.map(item => item.id));
        return displayedTasks.filter(item => !item.parentId || !ids.has(item.parentId));
    });

    function childTasksOf(parentId: string): V2SubagentTask[] {
        return displayedTasks.filter(item => item.parentId === parentId);
    }

    const messageRoleCounts = $derived.by(() => {
        transcriptStructureKey;
        const currentMessages = untrack(() => messages);
        let user = 0;
        let assistant = 0;
        for (const m of currentMessages) {
            if (m.role === 'user') user++;
            else if (m.role === 'assistant') assistant++;
        }
        return { user, assistant };
    });
    const userMsgCount = $derived(messageRoleCounts.user);
    const assistantMsgCount = $derived(messageRoleCounts.assistant);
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
        transcriptStructureKey;
        const currentMessages = untrack(() => messages);
        const byKey = new Map<string, { id: string; name: string; role?: string; modelId?: string; count: number }>();
        for (const msg of currentMessages) {
            for (const mention of msg.expertMentions ?? []) {
                const key = mention.id || mention.name;
                if (!key) continue;
                const existing = byKey.get(key);
                if (existing) existing.count++;
                else byKey.set(key, { id: key, name: mention.name || mention.id, count: 1 });
            }
            if (msg.expertName || msg.expertId) {
                const key = msg.expertId || msg.expertName || '';
                if (key) {
                    const existing = byKey.get(key);
                    if (existing) existing.count++;
                    else byKey.set(key, { id: key, name: msg.expertName || key, modelId: msg.modelId, count: 1 });
                }
            }
            for (const reply of msg.expertReplies ?? []) {
                const key = reply.expertId || reply.expertName;
                if (!key) continue;
                const existing = byKey.get(key);
                if (existing) {
                    existing.count++;
                    if (!existing.role && reply.role) existing.role = reply.role;
                    if (!existing.modelId && reply.modelId) existing.modelId = reply.modelId;
                } else {
                    byKey.set(key, {
                        id: key,
                        name: reply.expertName || key,
                        role: reply.role,
                        modelId: reply.modelId,
                        count: 1,
                    });
                }
            }
        }
        return Array.from(byKey.values());
    });

    const expertChildHistory = $derived.by(() => {
        transcriptStructureKey;
        const currentMessages = untrack(() => messages);
        const items: Array<{
            id: string;
            expertName: string;
            role?: string;
            status?: string;
            content: string;
            modelId?: string;
        }> = [];
        for (const msg of currentMessages) {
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
    const goalDirty = $derived(
        goalTitleDraft !== (goal?.title ?? '') || goalDescDraft !== (goal?.description ?? ''),
    );

    async function loadGoalAndPlan(convId: string, signal: AbortSignal) {
        const token = ++actionTokens.goalLoad;
        goalLoading = true;
        goalError = '';
        planError = '';
        try {
            const [goalRes, planRes] = await Promise.allSettled([
                getV2ConversationGoal(convId, signal),
                getV2ConversationPlan(convId, signal),
            ]);
            if (disposed || signal.aborted || conversationId !== convId) return;
            if (goalRes.status === 'fulfilled') {
                const wasGoalDirty = goalDirty;
                goal = goalRes.value;
                if (!wasGoalDirty) {
                    goalTitleDraft = goalRes.value?.title ?? '';
                    goalDescDraft = goalRes.value?.description ?? '';
                }
            } else if (!isAbortError(goalRes.reason)) {
                goalError = errorMessage(goalRes.reason);
            }
            if (planRes.status === 'fulfilled') {
                localPlan = planRes.value;
                onplanchange?.(planRes.value);
            }
        } finally {
            if (!disposed && actionTokens.goalLoad === token) goalLoading = false;
        }
    }

    function connectTasksEvents(convId: string) {
        tasksSseController?.abort();
        const controller = new AbortController();
        tasksSseController = controller;
        const signal = controller.signal;
        subagentTasks = [];
        selectedFocusTaskId = null;
        taskError = '';
        const MAX_RECONNECT_ATTEMPTS = 8;
        void (async () => {
            let attempt = 0;
            while (!disposed && !signal.aborted && conversationId === convId) {
                let receivedEvent = false;
                try {
                    await subscribeV2ConversationTasks(
                        convId,
                        {
                            onTasks: items => {
                                receivedEvent = true;
                                attempt = 0;
                                if (!disposed && !signal.aborted && conversationId === convId) {
                                    subagentTasks = items;
                                }
                            },
                            onTaskUpdate: item => {
                                receivedEvent = true;
                                attempt = 0;
                                if (disposed || signal.aborted || conversationId !== convId) return;
                                const idx = subagentTasks.findIndex(t => t.id === item.id);
                                if (idx >= 0) {
                                    subagentTasks = subagentTasks.map((t, i) => (i === idx ? item : t));
                                } else {
                                    subagentTasks = [item, ...subagentTasks];
                                }
                            },
                        },
                        signal,
                    );
                } catch (cause) {
                    if (disposed || signal.aborted || isAbortError(cause)) return;
                }
                if (disposed || signal.aborted || conversationId !== convId) return;
                if (!receivedEvent) attempt++;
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
                subagentTasks = subagentTasks.map(item =>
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
            localPlan = updated;
            onplanchange?.(updated);
        } catch (cause) {
            if (!disposed && conversationId === convId) planError = errorMessage(cause);
        } finally {
            if (!disposed && actionTokens.plan === token) planBusy = false;
        }
    }

    async function saveGoal(action?: 'pause' | 'resume') {
        if (!conversationId || goalSaving || (action ? !goal : !goalTitleDraft.trim())) return;
        const convId = conversationId;
        const token = ++actionTokens.goalSave;
        goalSaving = true;
        goalError = '';
        actionController?.abort();
        actionController = new AbortController();
        const signal = actionController.signal;
        try {
            const saved = await saveV2ConversationGoal(
                convId,
                action ? {action, expectedRevision: goal?.revision} : {title: goalTitleDraft.trim(), description: goalDescDraft.trim(), expectedRevision: goal?.revision},
                signal,
            );
            if (disposed || signal.aborted || conversationId !== convId) return;
            if (!saved) {
                goalError = t($locale, 'chatActivity.writeFailed');
                return;
            }
            goal = saved;
            if (!action) {
                goalTitleDraft = saved.title;
                goalDescDraft = saved.description ?? '';
                showGoalEditor = false;
            }
        } catch (cause) {
            if (!disposed && !signal.aborted && !isAbortError(cause) && conversationId === convId) {
                goalError = errorMessage(cause);
            }
        } finally {
            if (!disposed && actionTokens.goalSave === token) goalSaving = false;
        }
    }

    async function clearGoal() {
        if (!conversationId || goalSaving) return;
        const convId = conversationId;
        const token = ++actionTokens.goalSave;
        goalSaving = true;
        goalError = '';
        actionController?.abort();
        actionController = new AbortController();
        const signal = actionController.signal;
        try {
            await clearV2ConversationGoal(convId, signal);
            if (disposed || signal.aborted || conversationId !== convId) return;
            goal = null;
            goalTitleDraft = '';
            goalDescDraft = '';
        } catch (cause) {
            if (!disposed && !signal.aborted && !isAbortError(cause) && conversationId === convId) {
                goalError = errorMessage(cause);
            }
        } finally {
            if (!disposed && actionTokens.goalSave === token) goalSaving = false;
        }
    }

    async function loadDiffAndCheckpoints(convId: string, signal: AbortSignal) {
        const token = ++actionTokens.diffLoad;
        diffLoading = true;
        diffError = '';
        try {
            const [diffRes, cpRes] = await Promise.allSettled([
                getV2WorkspaceDiff(convId, signal),
                listV2WorkspaceCheckpoints(convId, signal),
            ]);
            if (disposed || signal.aborted || conversationId !== convId) return;
            if (diffRes.status === 'fulfilled') {
                diffSnapshot = diffRes.value;
            } else if (!isAbortError(diffRes.reason)) {
                diffError = errorMessage(diffRes.reason);
            }
            if (cpRes.status === 'fulfilled') {
                checkpoints = cpRes.value;
            }
        } finally {
            if (!disposed && actionTokens.diffLoad === token) diffLoading = false;
        }
    }

    async function handleWorkspaceAction(kind: 'undo' | 'redo') {
        if (!conversationId || diffBusy) return;
        const convId = conversationId;
        const token = ++actionTokens.diffAction;
        diffBusy = true;
        diffError = '';
        diffNotice = '';
        actionController?.abort();
        actionController = new AbortController();
        const signal = actionController.signal;
        try {
            const res = kind === 'undo'
                ? await undoV2Workspace(convId, signal)
                : await redoV2Workspace(convId, signal);
            if (disposed || signal.aborted || conversationId !== convId) return;
            diffNotice = res.message || (kind === 'undo' ? t($locale, 'chatInspector.undo') : t($locale, 'chatInspector.redo'));
            await loadDiffAndCheckpoints(convId, nextTabSignal());
        } catch (cause) {
            if (!disposed && !signal.aborted && !isAbortError(cause) && conversationId === convId) {
                diffError = errorMessage(cause);
            }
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
            compactNotice = res.summary || t($locale, 'chatPage.compactionRecord');
            oncompacted?.(compactNotice);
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
        actionController?.abort();
        actionController = new AbortController();
        const signal = actionController.signal;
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

    async function handleMemoryOverrideChange(next: boolean | null) {
        if (!conversationId || workingContextSaving) return;
        const convId = conversationId;
        const prev = memoryEnabledOverride;
        memoryEnabledOverride = next;
        workingContextSaving = true;
        workingContextError = '';
        try {
            await patchV2ConversationConfiguration(convId, { memoryEnabledOverride: next });
        } catch (cause) {
            if (!disposed && conversationId === convId) {
                memoryEnabledOverride = prev;
                workingContextError = errorMessage(cause);
            }
        } finally {
            if (!disposed && conversationId === convId) workingContextSaving = false;
        }
    }

    async function handleUseRetrievalToggle(next: boolean) {
        if (!conversationId || workingContextSaving) return;
        const convId = conversationId;
        const prev = useRetrieval;
        useRetrieval = next;
        workingContextSaving = true;
        workingContextError = '';
        try {
            await patchV2ConversationConfiguration(convId, { useRetrieval: next });
        } catch (cause) {
            if (!disposed && conversationId === convId) {
                useRetrieval = prev;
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
                conversationAccess = {
                    conversation_id: convId,
                    blocked: [],
                    blocked_tools: [],
                    blocked_context_kinds: [],
                    is_overridden: false,
                };
            } else {
                accessError = errorMessage(cause);
            }
        } finally {
            if (!disposed && actionTokens.accessLoad === token) accessLoading = false;
        }
    }

    async function handleToggleCapabilityAccess(group: ConversationCapabilityGroup) {
        if (!conversationId || accessSaving) return;
        const convId = conversationId;
        const token = ++actionTokens.accessSave;
        const currentlyAllowed = isCapabilityAllowed(conversationAccess, group);
        accessSaving = true;
        accessError = '';
        try {
            const next = await patchConversationAccess(convId, { group, allowed: !currentlyAllowed });
            if (!disposed && conversationId === convId && actionTokens.accessSave === token) {
                conversationAccess = next;
            }
        } catch (cause) {
            if (!disposed && conversationId === convId) {
                accessError = errorMessage(cause) || t($locale, 'conversationAccess.saveError');
            }
        } finally {
            if (!disposed && actionTokens.accessSave === token) accessSaving = false;
        }
    }

    async function handleResetConversationAccess() {
        if (!conversationId || accessSaving || !accessOverridden) return;
        const convId = conversationId;
        const token = ++actionTokens.accessSave;
        accessSaving = true;
        accessError = '';
        try {
            const next = await patchConversationAccess(convId, { blocked: [] });
            if (!disposed && conversationId === convId && actionTokens.accessSave === token) {
                conversationAccess = next;
            }
        } catch (cause) {
            if (!disposed && conversationId === convId) {
                accessError = errorMessage(cause) || t($locale, 'conversationAccess.saveError');
            }
        } finally {
            if (!disposed && actionTokens.accessSave === token) accessSaving = false;
        }
    }

    function refreshCurrentTab() {
        if (!conversationId) return;
        refreshToken++;
        const signal = nextTabSignal();
        if (activeTab === 'tasks') {
            void loadGoalAndPlan(conversationId, signal);
            connectTasksEvents(conversationId);
        } else if (activeTab === 'artifacts') {
            void loadDiffAndCheckpoints(conversationId, signal);
        } else if (activeTab === 'context') {
            void loadConversationAccess(conversationId, signal);
            void loadDataSources(conversationId, signal);
            void loadKnowledge(conversationId, signal);
        }
    }

    $effect(() => {
        conversationId;
        localPreview = null;
        previewCopied = false;
        resetConversationTransientState();
    });

    $effect(() => {
        const convId = conversationId;
        const tab = activeTab;
        if (!convId) {
            tabController?.abort();
            tabController = null;
            tasksSseController?.abort();
            tasksSseController = null;
            goal = null;
            goalTitleDraft = '';
            goalDescDraft = '';
            subagentTasks = [];
            localPlan = { enabled: false, status: 'idle', steps: [] };
            diffSnapshot = null;
            checkpoints = [];
            dataSources = [];
            savedKeyPoints = '';
            keyPointsDraft = '';
            savedWiki = '';
            wikiDraft = '';
            compactNotice = '';
            compactError = '';
            conversationAccess = null;
            accessError = '';
            return;
        }
        const signal = nextTabSignal();
        if (tab === 'tasks') {
            void loadGoalAndPlan(convId, signal);
            connectTasksEvents(convId);
        } else {
            tasksSseController?.abort();
            tasksSseController = null;
            if (tab === 'artifacts') {
                void loadDiffAndCheckpoints(convId, signal);
            } else if (tab === 'context') {
                void loadConversationAccess(convId, signal);
                void loadDataSources(convId, signal);
                void loadKnowledge(convId, signal);
            }
        }
        return () => {
            tabController?.abort();
            tabController = null;
            tasksSseController?.abort();
            tasksSseController = null;
        };
    });

    let drawerEl = $state<HTMLElement>();
    const focusableSelector = 'a[href],button:not([disabled]),input:not([disabled]):not([type="hidden"]),select:not([disabled]),textarea:not([disabled]),[tabindex]:not([tabindex="-1"])';
    function trapTab(event: KeyboardEvent) {
        if (!overlay || event.key !== 'Tab' || !drawerEl) return;
        const items = Array.from(drawerEl.querySelectorAll<HTMLElement>(focusableSelector)).filter(el => el.offsetParent !== null || el === document.activeElement);
        const active = document.activeElement instanceof HTMLElement ? document.activeElement : null;
        const target = trapFocusTarget(items, active && drawerEl.contains(active) ? active : null, event.shiftKey);
        if (target) { event.preventDefault(); target.focus(); }
    }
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

<svelte:window
    onkeydown={event => {
        trapTab(event);
        if (event.defaultPrevented) return;
        if (event.key === 'Escape' && !document.querySelector('dialog:modal, [data-testid="file-preview-modal"]')) {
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
                <button
                    type="button"
                    class="inspector-icon-btn"
                    title={t($locale, 'chatPage.closeReader')}
                    aria-label={t($locale, 'chatPage.closeReader')}
                    onclick={closeInlinePreview}
                >
                    ←
                </button>
                <div class="preview-title-stack">
                    <h2 class="inspector-title" title={activePreview.path || activePreview.title}>{activePreview.title}</h2>
                    {#if activePreview.subtitle}
                        <span class="preview-subtitle">{activePreview.subtitle}</span>
                    {/if}
                </div>
            </div>
            <div class="inspector-header-actions">
                {#if activePreview.text || activePreview.path}
                    <button
                        type="button"
                        class="compact-btn"
                        onclick={() => void copyPreviewContent(activePreview)}
                    >
                        {previewCopied ? t($locale, 'chatInspector.copied') : t($locale, 'chatInspector.copy')}
                    </button>
                {/if}
                <button
                    type="button"
                    class="inspector-icon-btn"
                    title={t($locale, 'chatInspector.close')}
                    aria-label={t($locale, 'chatInspector.close')}
                    onclick={onclose}
                >
                    <PrototypeIcon name="close" size={16} />
                </button>
            </div>
        </header>
        <div class="inspector-body inspector-preview-body" data-testid="inspector-inline-preview">
            {#if activePreview.kind === 'image' && activePreview.imageUrl}
                <div class="inspector-image-stage">
                    <img
                        class="inspector-image-full"
                        class:pixel-crisp={Boolean(previewImageDims && previewImageDims.width <= 64 && previewImageDims.height <= 64)}
                        src={activePreview.imageUrl}
                        alt={activePreview.title}
                        onload={e => {
                            const img = e.currentTarget as HTMLImageElement;
                            if (img.naturalWidth > 0 && img.naturalHeight > 0) {
                                previewImageDims = { width: img.naturalWidth, height: img.naturalHeight };
                            }
                        }}
                    />
                    {#if previewImageDims}
                        <span class="image-dims-badge">{previewImageDims.width} × {previewImageDims.height} px</span>
                    {/if}
                </div>
            {:else if activePreview.kind === 'pdf' && activePreview.pdfUrl}
                <div class="inspector-pdf-actions">
                    <a class="pdf-toolbar-pill" href={activePreview.pdfUrl} target="_blank" rel="noopener noreferrer">
                        {t($locale, 'chatResource.openSeparate')}
                    </a>
                    <a class="pdf-toolbar-pill" href={activePreview.pdfUrl} download={activePreview.title}>
                        {t($locale, 'chatResource.download')}
                    </a>
                </div>
                <iframe
                    class="inspector-pdf-frame"
                    title={activePreview.title}
                    src={activePreview.pdfUrl}
                ></iframe>
            {:else}
                <pre class="inspector-text-preview">{activePreview.text ?? activePreview.path ?? ''}</pre>
            {/if}
        </div>
    {:else}
    {#if overlay}
        <header class="inspector-header">
            <h2 class="inspector-title">{t($locale, 'chatPage.details')}</h2>
            <div class="inspector-header-actions">
                {#if conversationId}
                    <button
                        type="button"
                        class="inspector-icon-btn"
                        title={t($locale, 'chatConversations.refresh')}
                        aria-label={t($locale, 'chatConversations.refresh')}
                        onclick={refreshCurrentTab}
                    >
                        <svg class="inspector-refresh-icon" aria-hidden="true" viewBox="0 0 24 24">
                            <path d="M20 7v5h-5M20 12a8 8 0 1 0-2 5" />
                        </svg>
                    </button>
                {/if}
                <button
                    type="button"
                    class="inspector-icon-btn"
                    title={t($locale, 'chatInspector.close')}
                    aria-label={t($locale, 'chatInspector.close')}
                    onclick={onclose}
                >
                    <PrototypeIcon name="close" size={16} />
                </button>
            </div>
        </header>

        <div class="inspector-tabs-wrap">
            <div class="inspector-tabs" role="tablist" aria-label={t($locale, 'chatInspector.panel')}>
                {#each inspectorTabs as tab, idx (tab.id)}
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
                        onkeydown={event => handleTabKeydown(event, idx)}
                    >
                        {t($locale, tab.shortLabelKey)}
                    </button>
                {/each}
            </div>
        </div>
    {:else}
        <header class="inspector-header inspector-docked-header">
            <h2 class="inspector-title">{t($locale, activeTabMeta.labelKey)}</h2>
            <div class="inspector-header-actions">
                {#if conversationId}
                    <button
                        type="button"
                        class="inspector-icon-btn"
                        title={t($locale, 'chatConversations.refresh')}
                        aria-label={t($locale, 'chatConversations.refresh')}
                        onclick={refreshCurrentTab}
                    >
                        <svg class="inspector-refresh-icon" aria-hidden="true" viewBox="0 0 24 24">
                            <path d="M20 7v5h-5M20 12a8 8 0 1 0-2 5" />
                        </svg>
                    </button>
                {/if}
                <button
                    type="button"
                    class="inspector-icon-btn"
                    title={t($locale, 'chatInspector.close')}
                    aria-label={t($locale, 'chatInspector.close')}
                    onclick={onclose}
                >
                    <PrototypeIcon name="close" size={15} />
                </button>
            </div>
        </header>
    {/if}

    <div
        class="inspector-body"
        role="tabpanel"
        id={`inspector-panel-${activeTab}`}
        aria-labelledby={`inspector-tab-${activeTab}`}
    >
        {#if !conversationId}
            {#if activeTab === 'tasks'}
                <section class="focus-spotlight" data-status="idle" data-testid="inspector-focus-card">
                    <div class="focus-eyebrow-row">
                        <span class="focus-dot"></span>
                        <span class="focus-eyebrow">{t($locale, 'chatInspector.focusMainSession')}</span>
                        <span class="status-pill" data-status="idle">{t($locale, 'chatInspector.statusIdle')}</span>
                    </div>
                    <strong class="focus-title">{t($locale, 'chatInspector.noLiveTasks')}</strong>
                    <p class="focus-sub">{t($locale, 'chatInspector.noConversationSelected')}</p>
                </section>
                <section class="inspector-section" data-testid="inspector-delegation-tree">
                    <div class="section-row">
                        <h3>{t($locale, 'chatInspector.delegationTitle')}</h3>
                    </div>
                    <div class="delegation-graph">
                        <div class="main-session-root">
                            <span class="root-monogram" aria-hidden="true">n</span>
                            <div class="root-copy">
                                <strong>{t($locale, 'chatInspector.mainSessionNola')}</strong>
                                <small class="inspector-muted">{t($locale, 'chatInspector.mainReadyHint')}</small>
                            </div>
                            <span class="status-pill" data-status="completed">{t($locale, 'chatInspector.statusReady')}</span>
                        </div>
                        <p class="delegation-empty inspector-muted">{t($locale, 'chatInspector.noLiveTasks')}</p>
                    </div>
                </section>
                <section class="inspector-section">
                    <div class="section-row">
                        <h3>{t($locale, 'chatInspector.goal')}</h3>
                    </div>
                    <div class="inspector-empty-card">
                        <p class="inspector-muted">{t($locale, 'chatInspector.noGoal')}</p>
                    </div>
                </section>
            {:else if activeTab === 'artifacts'}
                <section class="inspector-section">
                    <h3>{t($locale, 'chatInspector.tabArtifacts')}</h3>
                    <div class="inspector-empty-card">
                        <p class="inspector-muted">{t($locale, 'chatInspector.noConversationSelected')}</p>
                    </div>
                </section>
                <section class="inspector-section">
                    <h3>{t($locale, 'chatInspector.review')}</h3>
                    <div class="inspector-empty-card">
                        <p class="inspector-muted">{t($locale, 'chatInspector.noChanges')}</p>
                    </div>
                </section>
                <section class="inspector-section">
                    <h3>{t($locale, 'chatInspector.checkpoints')}</h3>
                    <div class="inspector-empty-card">
                        <p class="inspector-muted">{t($locale, 'chatInspector.noCheckpoints')}</p>
                    </div>
                </section>
            {:else}
                <section class="inspector-section context-overview-section" data-testid="inspector-context-usage">
                    <div class="section-row">
                        <h3>{t($locale, 'chatInspector.contextStructure')}</h3>
                    </div>
                    <div class="context-visual-card">
                        <div class="context-visual-row">
                            <div
                                class="context-donut-wrap"
                                role="img"
                                aria-label={t($locale, 'chatInspector.contextStructure')}
                            >
                                <svg class="context-donut-svg" viewBox="0 0 104 104" width="104" height="104" aria-hidden="true">
                                    <circle
                                        class="context-donut-track"
                                        cx="52"
                                        cy="52"
                                        r="40"
                                        fill="none"
                                        stroke-width="11"
                                    />
                                </svg>
                                <div class="context-donut-center">
                                    <strong class="context-donut-pct">0%</strong>
                                    <span class="context-donut-ratio">-- / --</span>
                                </div>
                            </div>
                            <div class="cache-hit-card" data-tier="neutral">
                                <div class="cache-hit-head">
                                    <span class="cache-hit-dot" aria-hidden="true"></span>
                                    <span class="cache-hit-label">{t($locale, 'chatInspector.cacheHitRate')}</span>
                                </div>
                                <strong class="cache-hit-value">--</strong>
                                <span class="cache-hit-sub">{t($locale, 'chatInspector.cacheNoData')}</span>
                            </div>
                        </div>
                        <div class="context-engine-row">
                            <span class="inspector-muted">{t($locale, 'chatInspector.executionEngine')}</span>
                            <strong class="context-engine-val">{executionEngineLabel || 'Nola'} · --</strong>
                        </div>
                    </div>
                </section>
                <section class="inspector-section">
                    <h3>{t($locale, 'chatInspector.tabKnowledge')}</h3>
                    <div class="inspector-empty-card">
                        <p class="inspector-muted">{t($locale, 'chatInspector.noConversationSelected')}</p>
                    </div>
                </section>
            {/if}
        {:else if activeTab === 'tasks'}
            <!-- 1. Current Focus Spotlight Card -->
            <section class="focus-spotlight" data-status={currentFocusStatus} data-testid="inspector-focus-card">
                <div class="focus-eyebrow-row">
                    <span class="focus-dot" class:live={streaming || activeSubagentTasks.length > 0}></span>
                    <span class="focus-eyebrow">
                        {#if focusedTask}
                            {t($locale, 'chatInspector.focusSubagent')}
                        {:else if activePlanStep}
                            {t($locale, 'chatInspector.focusPlanStep')}
                        {:else if goal}
                            {t($locale, 'chatInspector.focusGoal')}
                        {:else}
                            {t($locale, 'chatInspector.focusMainSession')}
                        {/if}
                    </span>
                    <span class="status-pill" data-status={currentFocusStatus}>
                        {currentFocusStatus === 'idle'
                            ? t($locale, 'chatInspector.statusIdle')
                            : localizeTaskStatus(currentFocusStatus, $locale)}
                    </span>
                </div>
                <strong class="focus-title">{currentFocusHeadline}</strong>
                {#if focusedTask && (focusedTask.agent || focusedTask.activeTool || focusedTask.branch || (typeof focusedTask.steps === 'number' && focusedTask.steps > 0) || selectedFocusTaskId)}
                    <div class="focus-meta-row">
                        {#if focusedTask.agent}
                            <span class="focus-agent-pill">@{focusedTask.agent}</span>
                        {/if}
                        {#if focusedTask.activeTool}
                            <span class="task-meta-badge task-tool-badge" title={focusedTask.activeTool}>{localizedToolName($locale, focusedTask.activeTool)}</span>
                        {/if}
                        {#if typeof focusedTask.steps === 'number' && focusedTask.steps > 0}
                            <span class="task-meta-badge task-steps-badge">#{focusedTask.steps}</span>
                        {/if}
                        {#if focusedTask.branch}
                            <span class="task-meta-badge task-branch-badge">
                                <svg class="meta-inline-icon" viewBox="0 0 24 24" aria-hidden="true"><line x1="6" y1="3" x2="6" y2="15" /><circle cx="18" cy="6" r="3" /><circle cx="6" cy="18" r="3" /><path d="M18 9a9 9 0 0 1-9 9" /></svg>
                                {focusedTask.branch}
                            </span>
                        {/if}
                        {#if selectedFocusTaskId}
                            <button type="button" class="link-mini" onclick={() => (selectedFocusTaskId = null)}>
                                {t($locale, 'chatInspector.autoFollow')}
                            </button>
                        {/if}
                    </div>
                {/if}
                {#if currentFocusSubtitle}
                    <p class="focus-sub">{currentFocusSubtitle.slice(0, 180)}</p>
                {/if}
                {#if effectivePlan.steps.length}
                    <div class="focus-progress">
                        <div class="focus-progress-track">
                            <div
                                class="focus-progress-fill"
                                style:width={`${Math.round((completedPlanSteps / Math.max(1, effectivePlan.steps.length)) * 100)}%`}
                            ></div>
                        </div>
                        <span class="focus-progress-count">{completedPlanSteps} / {effectivePlan.steps.length}</span>
                    </div>
                {/if}
                {#if focusedTask && isStoppableTask(focusedTask)}
                    <div class="inspector-btn-row">
                        <button
                            type="button"
                            class="task-stop-btn danger"
                            disabled={stoppingTaskIds.has(focusedTask.id)}
                            onclick={() => void handleStopTask(focusedTask)}
                        >
                            {t($locale, 'chatInspector.stopTask')}
                        </button>
                    </div>
                {/if}
            </section>

            <!-- 2. Main Session ↔ Subagent Delegation Tree -->
            <section class="inspector-section" data-testid="inspector-delegation-tree">
                <div class="section-row">
                    <h3>{t($locale, 'chatInspector.delegationTitle')}</h3>
                    {#if displayedTasks.length}
                        <span class="inspector-muted">
                            {activeSubagentTasks.length > 0
                                ? t($locale, 'chatInspector.delegationActiveSummary', {
                                      active: activeSubagentTasks.length,
                                      total: realSubagentTasks.length,
                                  })
                                : `${displayedTasks.length}`}
                        </span>
                    {/if}
                </div>
                {#if taskError}<p class="inspector-error" role="alert">{taskError}</p>{/if}

                <div class="delegation-graph">
                    <div class="main-session-root" class:active={streaming || activeSubagentTasks.length > 0}>
                        <span class="root-monogram" aria-hidden="true">n</span>
                        <div class="root-copy">
                            <strong>{t($locale, 'chatInspector.mainSessionNola')}</strong>
                            <small class="inspector-muted">
                                {#if activeSubagentTasks.length > 0}
                                    {t($locale, 'chatInspector.coordinatingTasks', { count: activeSubagentTasks.length })}
                                {:else if streaming}
                                    {t($locale, 'chatInspector.mainResponding')}
                                {:else}
                                    {t($locale, 'chatInspector.mainReadyHint')}
                                {/if}
                            </small>
                        </div>
                        <span class="status-pill" data-status={streaming || activeSubagentTasks.length > 0 ? 'running' : 'completed'}>
                            {activeSubagentTasks.length > 0
                                ? t($locale, 'chatInspector.statusCoordinating')
                                : streaming
                                  ? localizeTaskStatus('running', $locale)
                                  : t($locale, 'chatInspector.statusReady')}
                        </span>
                    </div>

                    {#if rootTasks.length === 0}
                        <p class="delegation-empty inspector-muted">{t($locale, 'chatInspector.noLiveTasks')}</p>
                    {:else}
                        <ul class="delegation-branches">
                            {#each rootTasks as item (item.id)}
                                {@const children = childTasksOf(item.id)}
                                {@const isFocused = focusedTask?.id === item.id}
                                <li class="delegation-branch">
                                    <div
                                        class="delegation-node"
                                        class:focused={isFocused}
                                        data-status={item.status}
                                        role="button"
                                        tabindex="0"
                                        onclick={() => (selectedFocusTaskId = isFocused ? null : item.id)}
                                        onkeydown={e => {
                                            if (e.key === 'Enter' || e.key === ' ') {
                                                e.preventDefault();
                                                selectedFocusTaskId = isFocused ? null : item.id;
                                            }
                                        }}
                                    >
                                        <span class="node-avatar" aria-hidden="true">
                                            {(item.agent || item.title || 'S').slice(0, 1).toUpperCase()}
                                        </span>
                                        <div class="task-copy">
                                            <div class="task-title-row">
                                                <span class="task-label">{item.title}</span>
                                                <span class="status-pill" data-status={item.status}>
                                                    {localizeTaskStatus(item.status, $locale)}
                                                </span>
                                            </div>
                                            <div class="node-meta-row">
                                                {#if item.agent}
                                                    <span class="focus-agent-pill">@{item.agent}</span>
                                                {/if}
                                                {#if item.activeTool}
                                                    <span class="task-meta-badge task-tool-badge" title={item.activeTool}>{localizedToolName($locale, item.activeTool)}</span>
                                                {/if}
                                                {#if typeof item.steps === 'number' && item.steps > 0}
                                                    <span class="task-meta-badge task-steps-badge">#{item.steps}</span>
                                                {/if}
                                                {#if item.branch}
                                                    <span class="task-meta-badge task-branch-badge">
                                                        <svg class="meta-inline-icon" viewBox="0 0 24 24" aria-hidden="true"><line x1="6" y1="3" x2="6" y2="15" /><circle cx="18" cy="6" r="3" /><circle cx="6" cy="18" r="3" /><path d="M18 9a9 9 0 0 1-9 9" /></svg>
                                                        {item.branch}
                                                    </span>
                                                {/if}
                                                <span class="node-edge-tag">
                                                    {t($locale, 'chatInspector.delegatedFromMain')}
                                                </span>
                                            </div>
                                            {#if item.detail}
                                                <small class="inspector-muted">{item.detail.slice(0, 140)}</small>
                                            {/if}
                                        </div>
                                        {#if isStoppableTask(item)}
                                            <button
                                                type="button"
                                                class="task-stop-btn danger"
                                                disabled={stoppingTaskIds.has(item.id)}
                                                onclick={e => {
                                                    e.stopPropagation();
                                                    void handleStopTask(item);
                                                }}
                                            >
                                                {t($locale, 'chatInspector.stopTask')}
                                            </button>
                                        {/if}
                                    </div>
                                    {#if children.length}
                                        <ul class="delegation-subbranches">
                                            {#each children as child (child.id)}
                                                <li class="delegation-branch">
                                                    <div class="delegation-node sub" data-status={child.status}>
                                                        <span class="task-dot" aria-hidden="true">
                                                            {#if child.status === 'completed'}
                                                                <svg class="meta-inline-icon" viewBox="0 0 24 24" aria-hidden="true"><polyline points="20 6 9 17 4 12" /></svg>
                                                            {:else if child.status === 'failed'}
                                                                <svg class="meta-inline-icon" viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="9" /><line x1="12" y1="8" x2="12" y2="12" /><line x1="12" y1="16" x2="12.01" y2="16" /></svg>
                                                            {:else}
                                                                <svg class="meta-inline-icon" viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="4" fill="currentColor" stroke="none" /></svg>
                                                            {/if}
                                                        </span>
                                                        <div class="task-copy">
                                                            <div class="task-title-row">
                                                                <span class="task-label">{child.title}</span>
                                                                <span class="status-pill" data-status={child.status}>
                                                                    {localizeTaskStatus(child.status, $locale)}
                                                                </span>
                                                            </div>
                                                            {#if child.activeTool || child.branch || (typeof child.steps === 'number' && child.steps > 0)}
                                                                <div class="node-meta-row">
                                                                    {#if child.activeTool}
                                                                        <span class="task-meta-badge task-tool-badge" title={child.activeTool}>{localizedToolName($locale, child.activeTool)}</span>
                                                                    {/if}
                                                                    {#if typeof child.steps === 'number' && child.steps > 0}
                                                                        <span class="task-meta-badge task-steps-badge">#{child.steps}</span>
                                                                    {/if}
                                                                    {#if child.branch}
                                                                        <span class="task-meta-badge task-branch-badge">
                                                                            <svg class="meta-inline-icon" viewBox="0 0 24 24" aria-hidden="true"><line x1="6" y1="3" x2="6" y2="15" /><circle cx="18" cy="6" r="3" /><circle cx="6" cy="18" r="3" /><path d="M18 9a9 9 0 0 1-9 9" /></svg>
                                                                            {child.branch}
                                                                        </span>
                                                                    {/if}
                                                                </div>
                                                            {/if}
                                                            {#if child.detail}
                                                                <small class="inspector-muted">{child.detail.slice(0, 100)}</small>
                                                            {/if}
                                                        </div>
                                                        {#if isStoppableTask(child)}
                                                            <button
                                                                type="button"
                                                                class="task-stop-btn danger"
                                                                disabled={stoppingTaskIds.has(child.id)}
                                                                onclick={e => {
                                                                    e.stopPropagation();
                                                                    void handleStopTask(child);
                                                                }}
                                                            >
                                                                {t($locale, 'chatInspector.stopTask')}
                                                            </button>
                                                        {/if}
                                                    </div>
                                                </li>
                                            {/each}
                                        </ul>
                                    {/if}
                                </li>
                            {/each}
                        </ul>
                    {/if}
                </div>
            </section>

            <!-- 3. Proposed Plan (only shown when agent proposes a plan; no Plan/Build mode split) -->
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
                                <button
                                    type="button"
                                    class="primary compact-btn"
                                    disabled={planBusy}
                                    onclick={() => void handlePlanAction({ action: 'approve' })}
                                >
                                    {t($locale, 'chatInspector.planApprove')}
                                </button>
                                <button
                                    type="button"
                                    class="compact-btn danger"
                                    disabled={planBusy}
                                    onclick={() => void handlePlanAction({ action: 'reject' })}
                                >
                                    {t($locale, 'chatInspector.planReject')}
                                </button>
                            {/if}
                            <button
                                type="button"
                                class="compact-btn"
                                disabled={planBusy}
                                onclick={() => void handlePlanAction({ action: 'clear', enabled: false })}
                            >
                                {t($locale, 'chatInspector.planClear')}
                            </button>
                        </div>
                    </div>
                {#if planError}<p class="inspector-error" role="alert">{planError}</p>{/if}
            </section>
            {/if}

            <!-- 4. Goal Controls -->
            <section class="inspector-section">
                <div class="section-row">
                    <h3>{t($locale, 'chatInspector.goal')}</h3>
                    <button type="button" class="link-mini" onclick={() => (showGoalEditor = !showGoalEditor)}>
                        {showGoalEditor
                            ? t($locale, 'shell.cancel')
                            : goal
                              ? t($locale, 'chatInspector.updateGoal')
                              : t($locale, 'chatInspector.setGoal')}
                    </button>
                </div>
                {#if goalLoading}
                    <p class="inspector-muted">{t($locale, 'rooms.loading')}</p>
                {:else}
                    {#if goal}
                        <div class="goal-active-card" data-status={goal.status}>
                            <div class="section-row">
                                <span class="status-pill">{goal.status ? localizeTaskStatus(goal.status, $locale) : t($locale, 'chatActivity.unknown')}</span>
                                {#if !showGoalEditor && ['pending', 'running', 'scheduled', 'paused'].includes(goal.status ?? '')}
                                    <button type="button" class="compact-btn" disabled={goalSaving || goalLoading} onclick={() => void saveGoal(goal?.status === 'paused' ? 'resume' : 'pause')}>
                                        {t($locale, goal.status === 'paused' ? 'chatActivity.resume' : 'chatActivity.pause')}
                                    </button>
                                {/if}
                            </div>
                            <strong>{goal.title}</strong>
                            {#if goal.description}
                                <p class="inspector-muted">{goal.description}</p>
                            {/if}
                        </div>
                    {:else if !showGoalEditor}
                        <p class="inspector-muted">{t($locale, 'chatInspector.noGoal')}</p>
                    {/if}
                    {#if showGoalEditor}
                        <form
                            class="inspector-form"
                            onsubmit={e => {
                                e.preventDefault();
                                void saveGoal();
                            }}
                        >
                            <input
                                type="text"
                                bind:value={goalTitleDraft}
                                placeholder={t($locale, 'chatInspector.goalTitlePlaceholder')}
                                aria-label={t($locale, 'chatInspector.goalTitlePlaceholder')}
                                disabled={goalSaving}
                            />
                            <textarea
                                rows="2"
                                bind:value={goalDescDraft}
                                placeholder={t($locale, 'chatInspector.goalDescPlaceholder')}
                                aria-label={t($locale, 'chatInspector.goalDescPlaceholder')}
                                disabled={goalSaving}
                            ></textarea>
                            <div class="inspector-btn-row">
                                <button type="submit" class="primary compact-btn" disabled={goalSaving || !goalTitleDraft.trim()}>
                                    {goal ? t($locale, 'chatInspector.updateGoal') : t($locale, 'chatInspector.setGoal')}
                                </button>
                                {#if goal}
                                    <button type="button" class="compact-btn" disabled={goalSaving} onclick={clearGoal}>
                                        {t($locale, 'chatInspector.clearGoal')}
                                    </button>
                                {/if}
                            </div>
                        </form>
                    {/if}
                    {#if goalError}
                        <p class="inspector-error" role="alert">{goalError}</p>
                    {/if}
                {/if}
            </section>

            <!-- 5. Participants (active experts in the conversation) -->
            <section class="inspector-section" data-testid="inspector-participants-section">
                <div class="section-row">
                    <h3>{t($locale, 'chatInspector.participants')}</h3>
                    {#if conversationParticipants.length > 0}
                        <span class="status-pill">{conversationParticipants.length}</span>
                    {/if}
                </div>
                {#if conversationParticipants.length === 0}
                    <p class="inspector-muted">{t($locale, 'chatInspector.noParticipants')}</p>
                {:else}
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
                {/if}
            </section>

            <!-- 6. Expert Child History (read-only) -->
            <section class="inspector-section" data-testid="inspector-expert-history-section">
                <div class="section-row">
                    <h3>{t($locale, 'chatInspector.expertChildHistory')}</h3>
                    {#if expertChildHistory.length > 0}
                        <span class="status-pill">{expertChildHistory.length}</span>
                    {/if}
                </div>
                {#if expertChildHistory.length === 0}
                    <p class="inspector-muted">{t($locale, 'chatInspector.noExpertChildHistory')}</p>
                {:else}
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
                {/if}
            </section>

        {:else if activeTab === 'artifacts'}
            <InspectorArtifactsPanel {conversationId} {messages} {refreshToken} onpreview={openInlinePreview} />

            <InspectorBrowserPdfPanel section="documents" {conversationId} {messages} {refreshToken} onpreview={openInlinePreview} />

            <!-- Workspace Git Changes & File Review (flat, directly visible) -->
            <section class="inspector-section" data-testid="inspector-diff-section">
                <div class="section-row">
                    <h3>{t($locale, 'chatInspector.review')}</h3>
                    <div class="inspector-btn-row">
                        {#if onopenPage && conversationId}
                            <button
                                type="button"
                                class="compact-btn"
                                onclick={() => onopenPage?.(`/workspace-review?conversation=${encodeURIComponent(conversationId)}`)}
                            >
                                {t($locale, 'chatInspector.openReview')}
                            </button>
                        {/if}
                        <button type="button" class="compact-btn" disabled={diffBusy || diffLoading} onclick={() => void handleWorkspaceAction('undo')}>
                            {t($locale, 'chatInspector.undo')}
                        </button>
                        <button type="button" class="compact-btn" disabled={diffBusy || diffLoading} onclick={() => void handleWorkspaceAction('redo')}>
                            {t($locale, 'chatInspector.redo')}
                        </button>
                    </div>
                </div>
                {#if diffNotice}
                    <p class="inspector-notice" role="status">{diffNotice}</p>
                {/if}
                {#if diffError}
                    <p class="inspector-error" role="alert">{diffError}</p>
                {/if}
                {#if diffLoading}
                    <p class="inspector-muted">{t($locale, 'rooms.loading')}</p>
                {:else if diffSnapshot}
                    {#if diffSnapshot.isGitRepository}
                        {#if diffSnapshot.entries.length === 0 && !diffSnapshot.stagedText && !diffSnapshot.unstagedText && !diffSnapshot.rawDiffText}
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
                            {#if diffSnapshot.unstagedText}
                                <details class="diff-details" open>
                                    <summary>{t($locale, 'chatInspector.unstaged')}</summary>
                                    <pre class="diff-pre">{diffSnapshot.unstagedText}</pre>
                                </details>
                            {/if}
                            {#if diffSnapshot.stagedText}
                                <details class="diff-details">
                                    <summary>{t($locale, 'chatInspector.staged')}</summary>
                                    <pre class="diff-pre">{diffSnapshot.stagedText}</pre>
                                </details>
                            {/if}
                            {#if !diffSnapshot.unstagedText && !diffSnapshot.stagedText && diffSnapshot.rawDiffText}
                                <pre class="diff-pre">{diffSnapshot.rawDiffText}</pre>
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
                    {:else}
                        <p class="inspector-muted">{t($locale, 'chatInspector.emptyWorkspace')}</p>
                    {/if}
                {/if}
            </section>

            <section class="inspector-section">
                <h3>{t($locale, 'chatInspector.checkpoints')}</h3>
                {#if checkpoints.length === 0}
                    <p class="inspector-muted">{t($locale, 'chatInspector.noCheckpoints')}</p>
                {:else}
                    <ul class="checkpoint-list">
                        {#each checkpoints as cp (cp.id)}
                            <li class="checkpoint-item">
                                <strong>{cp.label}</strong>
                                {#if cp.createdAt}<small class="inspector-muted">{cp.createdAt}</small>{/if}
                                {#if cp.summary}<small class="inspector-muted">{cp.summary}</small>{/if}
                            </li>
                        {/each}
                    </ul>
                {/if}
            </section>

            <WorkspaceWorktreesPanel
                compact={true}
                {refreshToken}
                onchanged={() => conversationId && void loadDiffAndCheckpoints(conversationId, nextTabSignal())}
            />
        {:else if activeTab === 'context'}
            <!-- 1. Context Usage Ring Chart + Engine/Window + Expandable Cache Diagnostics (TOP) -->
            <section class="inspector-section context-overview-section" data-testid="inspector-context-usage">
                <div class="section-row">
                    <h3>{t($locale, 'chatInspector.contextStructure')}</h3>
                    {#if resolvedBreakdown.estimated}
                        <span class="context-est-pill">{t($locale, 'chatInspector.contextEstimated')}</span>
                    {/if}
                </div>

                <div class="context-visual-card">
                    <div class="context-visual-row">
                        <div
                            class="context-donut-wrap"
                            role="img"
                            aria-label={t($locale, 'chatInspector.contextUsageAria', {
                                percent: String(Math.round(donutModel.usedPercent)),
                                used: formatCompactTokens(donutModel.usedTokens),
                                window: formatCompactTokens(donutModel.windowTokens),
                            })}
                        >
                            <svg class="context-donut-svg" viewBox="0 0 104 104" width="104" height="104" aria-hidden="true">
                                <circle
                                    class="context-donut-track"
                                    cx="52"
                                    cy="52"
                                    r="40"
                                    fill="none"
                                    stroke-width="11"
                                />
                                {#each donutModel.segments as seg (seg.key)}
                                    {#if seg.key !== 'remaining'}
                                        <circle
                                            class="context-donut-seg"
                                            cx="52"
                                            cy="52"
                                            r="40"
                                            fill="none"
                                            stroke={seg.color}
                                            stroke-width="11"
                                            stroke-dasharray={`${seg.dashLength.toFixed(2)} ${donutModel.circumference.toFixed(2)}`}
                                            stroke-dashoffset={seg.dashOffset.toFixed(2)}
                                            transform="rotate(-90 52 52)"
                                        />
                                    {/if}
                                {/each}
                            </svg>
                            <div class="context-donut-center">
                                <strong class="context-donut-pct">{Math.round(donutModel.usedPercent)}%</strong>
                                <span class="context-donut-ratio">
                                    {formatCompactTokens(donutModel.usedTokens)} / {formatCompactTokens(donutModel.windowTokens)}
                                </span>
                            </div>
                        </div>

                        <div class="cache-hit-card" data-tier={cacheHitTier}>
                            <div class="cache-hit-head">
                                <span class="cache-hit-dot" aria-hidden="true"></span>
                                <span class="cache-hit-label">{t($locale, 'chatInspector.cacheHitRate')}</span>
                            </div>
                            {#if effectiveCacheHitRate !== null}
                                <strong class="cache-hit-value">{effectiveCacheHitRate.toFixed(1)}%</strong>
                                <span class="cache-hit-sub">
                                    {t($locale, 'chatInspector.cacheHitRatio', {
                                        read: formatCompactTokens(effectiveCacheUsage.cache_read_tokens),
                                        input: formatCompactTokens(effectiveCacheUsage.input_tokens),
                                    })}
                                </span>
                            {:else}
                                <strong class="cache-hit-value">--</strong>
                                <span class="cache-hit-sub">{t($locale, 'chatInspector.cacheNoData')}</span>
                            {/if}
                        </div>
                    </div>

                    <ul class="context-legend" aria-label={t($locale, 'chatInspector.contextStructure')}>
                        {#each legendItems as item (item.key)}
                            <li class="context-legend-item">
                                <span class="context-legend-dot" style:background={item.color} aria-hidden="true"></span>
                                <span class="context-legend-name">{t($locale, item.labelKey)}</span>
                                <span class="context-legend-val">{formatCompactTokens(item.tokens)}</span>
                            </li>
                        {/each}
                    </ul>

                    <div class="context-engine-row">
                        <span class="inspector-muted">{t($locale, 'chatInspector.executionEngine')}</span>
                        <strong class="context-engine-val">
                            {executionEngineLabel || 'Nola'} · {formatCompactTokens(donutModel.windowTokens)}
                        </strong>
                    </div>
                </div>

                <details class="cache-diag-details">
                    <summary class="cache-diag-summary">
                        <span>{t($locale, 'chatInspector.cacheDiagnostics')}</span>
                        <span class="inspector-muted">{messages.length} ({userMsgCount}/{assistantMsgCount})</span>
                    </summary>
                    <div class="cache-diag-body">
                        <div class="metrics-grid compact-counters">
                            <div class="metric-card">
                                <span class="metric-label">{t($locale, 'chatInspector.inputTokens')}</span>
                                <strong class="metric-value">{effectiveCacheUsage.input_tokens.toLocaleString()}</strong>
                            </div>
                            <div class="metric-card">
                                <span class="metric-label">{t($locale, 'chatInspector.outputTokens')}</span>
                                <strong class="metric-value">{effectiveCacheUsage.output_tokens.toLocaleString()}</strong>
                            </div>
                        </div>
                        <div class="metric-card full-row">
                            <span class="metric-label">{t($locale, 'chatInspector.messageCount')}</span>
                            <strong class="metric-value">{messages.length} ({userMsgCount} / {assistantMsgCount})</strong>
                        </div>
                    </div>
                </details>

                <div class="inspector-btn-row">
                    <button
                        type="button"
                        class="primary compact-btn"
                        disabled={compacting || streaming || messages.length === 0}
                        onclick={handleCompact}
                    >
                        {compacting ? t($locale, 'chatInspector.compacting') : t($locale, 'chatInspector.compactContext')}
                    </button>
                </div>
                {#if compactNotice}
                    <p class="inspector-notice" role="status">{compactNotice}</p>
                {/if}
                {#if compactError}
                    <p class="inspector-error" role="alert">{compactError}</p>
                {/if}
            </section>

            <!-- 2. Conversation Knowledge: Compact 3-Tab Segmented Switcher (Points | Wiki | Recall) -->
            <section class="inspector-section knowledge-segmented-section" data-testid="inspector-knowledge-section">
                <div class="section-row">
                    <h3>{t($locale, 'chatInspector.tabKnowledge')}</h3>
                    <div class="knowledge-count-pills">
                        <span class="status-pill" title={t($locale, 'chatInspector.messageCount')}>{messages.length}</span>
                        <span class="status-pill" title={t($locale, 'chatKnowledge.knowledgePoints')}>{knowledgePointCount}</span>
                    </div>
                </div>
                <div class="knowledge-segmented-bar" role="tablist" aria-label={t($locale, 'chatInspector.tabKnowledge')}>
                    <button
                        type="button"
                        role="tab"
                        class="knowledge-seg-btn"
                        class:active={knowledgeSubTab === 'points'}
                        aria-selected={knowledgeSubTab === 'points'}
                        onclick={() => (knowledgeSubTab = 'points')}
                    >
                        {t($locale, 'chatInspector.knowledgeSegmentPoints')}
                    </button>
                    <button
                        type="button"
                        role="tab"
                        class="knowledge-seg-btn"
                        class:active={knowledgeSubTab === 'wiki'}
                        aria-selected={knowledgeSubTab === 'wiki'}
                        onclick={() => (knowledgeSubTab = 'wiki')}
                    >
                        {t($locale, 'chatInspector.knowledgeSegmentWiki')}
                    </button>
                    <button
                        type="button"
                        role="tab"
                        class="knowledge-seg-btn"
                        class:active={knowledgeSubTab === 'recall'}
                        aria-selected={knowledgeSubTab === 'recall'}
                        onclick={() => (knowledgeSubTab = 'recall')}
                    >
                        {t($locale, 'chatInspector.knowledgeSegmentRecall')}
                    </button>
                </div>

                {#if knowledgeSubTab === 'recall'}
                    <div data-testid="inspector-recall-section">
                        <InspectorRecallPanel {conversationId} onjump={() => { if (overlay) onclose(); }} />
                    </div>
                {:else if knowledgeLoading}
                    <p class="inspector-muted">{t($locale, 'chatKnowledge.loading')}</p>
                {:else}
                    {#if knowledgeSubTab === 'points'}
                        <textarea
                            class="knowledge-textarea compact"
                            rows="4"
                            bind:value={keyPointsDraft}
                            placeholder={t($locale, 'chatInspector.knowledgeSummaryPlaceholder')}
                            aria-label={t($locale, 'chatKnowledge.knowledgePoints')}
                            disabled={knowledgeSaving}
                        ></textarea>
                    {:else}
                        <textarea
                            class="knowledge-textarea compact"
                            rows="4"
                            bind:value={wikiDraft}
                            placeholder={t($locale, 'chatKnowledge.wiki')}
                            aria-label={t($locale, 'chatKnowledge.wiki')}
                            disabled={knowledgeSaving}
                        ></textarea>
                    {/if}
                    <div class="inspector-btn-row">
                        <button
                            type="button"
                            class="primary compact-btn"
                            disabled={knowledgeSaving || !knowledgeDirty}
                            onclick={saveKnowledge}
                        >
                            {knowledgeSaving ? t($locale, 'rooms.saving') : t($locale, 'chatKnowledge.save')}
                        </button>
                        <button
                            type="button"
                            class="compact-btn"
                            disabled={knowledgeSaving}
                            onclick={() => conversationId && void loadKnowledge(conversationId, nextTabSignal())}
                        >
                            {t($locale, 'chatKnowledge.reload')}
                        </button>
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
                            <button
                                type="button"
                                class="wc-seg-btn"
                                class:active={memoryEnabledOverride === null}
                                aria-pressed={memoryEnabledOverride === null}
                                disabled={workingContextSaving}
                                onclick={() => void handleMemoryOverrideChange(null)}
                            >
                                {t($locale, 'chatInspector.memoryDefault')}
                            </button>
                            <button
                                type="button"
                                class="wc-seg-btn"
                                class:active={memoryEnabledOverride === true}
                                aria-pressed={memoryEnabledOverride === true}
                                disabled={workingContextSaving}
                                onclick={() => void handleMemoryOverrideChange(true)}
                            >
                                {t($locale, 'chatInspector.memoryEnabled')}
                            </button>
                            <button
                                type="button"
                                class="wc-seg-btn"
                                class:active={memoryEnabledOverride === false}
                                aria-pressed={memoryEnabledOverride === false}
                                disabled={workingContextSaving}
                                onclick={() => void handleMemoryOverrideChange(false)}
                            >
                                {t($locale, 'chatInspector.memoryDisabled')}
                            </button>
                        </div>
                    </div>
                    <label class="access-option wc-toggle-row">
                        <span>{t($locale, 'chatInspector.useRetrieval')}</span>
                        <input
                            type="checkbox"
                            role="switch"
                            checked={useRetrieval}
                            disabled={workingContextSaving}
                            onchange={event => void handleUseRetrievalToggle(event.currentTarget.checked)}
                        />
                    </label>
                    {#if workingContextError}
                        <p class="inspector-error" role="alert">{workingContextError}</p>
                    {/if}
                </div>

                <details class="inspector-collapsible" bind:open={accessSectionOpen} data-testid="inspector-session-access-section">
                    <summary class="inspector-collapsible-summary">
                        <span>{t($locale, 'conversationAccess.title')}</span>
                        <span class="status-pill" hidden={!conversationAccess} class:access-pill-overridden={accessOverridden}>
                            {t($locale, accessOverridden ? 'conversationAccess.overridden' : 'conversationAccess.inherited')}
                        </span>
                    </summary>
                    <div class="inspector-collapsible-body">
                        <section class="inspector-section session-access-card" aria-busy={accessLoading || accessSaving}>
                            <div class="section-row">
                                <p class="inspector-muted">{t($locale, 'conversationAccess.hint')}</p>
                                {#if accessOverridden}
                                    <button
                                        type="button"
                                        class="compact-btn"
                                        disabled={accessSaving || accessLoading}
                                        onclick={handleResetConversationAccess}
                                    >
                                        {t($locale, 'conversationAccess.reset')}
                                    </button>
                                {/if}
                            </div>
                            {#if conversationAccess}
                                <div class="access-options" role="group" aria-label={t($locale, 'conversationAccess.title')}>
                                    {#each CONVERSATION_CAPABILITY_GROUPS as group (group)}
                                        {@const allowed = isCapabilityAllowed(conversationAccess, group)}
                                        {@const groupLabel = t($locale, `conversationAccess.group.${group}`)}
                                        {@const inherited = conversationAccess.inherited_blocked?.includes(group)}
                                        <label class="access-option">
                                            <span>{groupLabel}{#if inherited} <small>{t($locale, 'conversationAccess.inherited')}</small>{/if}</span>
                                            <input
                                                type="checkbox"
                                                role="switch"
                                                checked={allowed}
                                                disabled={accessLoading || inherited}
                                                aria-disabled={accessSaving || inherited}
                                                onchange={event => {
                                                    event.currentTarget.checked = allowed;
                                                    void handleToggleCapabilityAccess(group);
                                                }}
                                            />
                                        </label>
                                    {/each}
                                </div>
                            {/if}
                            {#if accessError}
                                <p class="inspector-error" role="alert">{accessError}</p>
                            {/if}
                        </section>
                    </div>
                </details>
            </section>

            <!-- 4. Data Sources Toggles -->
            <details class="inspector-collapsible" bind:open={dataSourcesSectionOpen} data-testid="inspector-data-sources-section">
                <summary class="inspector-collapsible-summary">
                    <span>{t($locale, 'chatDataSources.title')}</span>
                    {#if dataSources.length}
                        <span class="status-pill">{dataSources.filter(s => s.enabled && !s.blocked).length}/{dataSources.length}</span>
                    {/if}
                </summary>
                <div class="inspector-collapsible-body">
                    <section class="inspector-section source-settings">
                        <div class="section-row">
                            <p class="inspector-muted">{t($locale, 'chatDataSources.scope')}</p>
                            {#if onopenPage}
                                <button type="button" class="compact-btn" onclick={() => onopenPage?.('/data-sources')}>
                                    {t($locale, 'chatDataSources.manage')}
                                </button>
                            {/if}
                        </div>
                        {#if dataSourcesNotice}
                            <p class="inspector-notice" role="status">{dataSourcesNotice}</p>
                        {/if}
                        {#if dataSourcesLoading}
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
                                            {#if isBlocked}
                                                <span class="source-blocked-badge">{t($locale, 'chatDataSources.blocked')}</span>
                                            {/if}
                                            <input
                                                type="checkbox"
                                                role="switch"
                                                checked={!isBlocked && src.enabled}
                                                disabled={dataSourcesSaving || isBlocked}
                                                onchange={() => void toggleDataSource(src.id)}
                                            />
                                        </label>
                                        <div class="source-row">
                                            {#if src.location}
                                                <details class="source-location inspector-muted">
                                                    <summary>{sourceKindLabel(src.kind, $locale)}</summary>
                                                    <bdi>{src.location}</bdi>
                                                </details>
                                            {:else}
                                                <small class="inspector-muted">{sourceKindLabel(src.kind, $locale)}</small>
                                            {/if}
                                            {#if !isBlocked}
                                                <button
                                                    type="button"
                                                    class="index-btn"
                                                    disabled={Boolean(indexingSourceIds[src.id])}
                                                    onclick={() => void handleIndexDataSource(src)}
                                                >
                                                    {indexingSourceIds[src.id]
                                                        ? t($locale, 'chatInspector.indexing')
                                                        : t($locale, 'chatInspector.indexNow')}
                                                </button>
                                            {/if}
                                        </div>
                                    </li>
                                {/each}
                            </ul>
                        {/if}
                        {#if dataSourcesError}
                            <p class="inspector-error" role="alert">{dataSourcesError}</p>
                        {/if}
                    </section>
                </div>
            </details>

            <!-- 5. Conditional Managed Browser (hidden when healthy/connected) -->
            <InspectorBrowserPdfPanel section="browser" hideWhenConnected={true} {conversationId} {messages} {refreshToken} />
        {/if}
    </div>
    {/if}
</aside>

<style>
    .preview-header-title {
        display: flex;
        align-items: center;
        gap: 6px;
        min-width: 0;
        flex: 1;
    }
    .preview-title-stack {
        display: flex;
        flex-direction: column;
        min-width: 0;
        gap: 1px;
    }
    .preview-title-stack .inspector-title {
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }
    .preview-subtitle {
        font-size: 11px;
        color: var(--muted);
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }
    .inspector-preview-body {
        display: flex;
        flex-direction: column;
        gap: 10px;
        padding: 12px;
        flex: 1;
        min-height: 0;
        overflow-y: auto;
    }
    .inspector-image-stage {
        position: relative;
        display: flex;
        align-items: center;
        justify-content: center;
        padding: 24px 16px 32px;
        border: 1px solid var(--glass-rim);
        border-radius: 16px;
        background-color: var(--surface-subtle);
        background-image:
            linear-gradient(45deg, color-mix(in srgb, var(--content) 6%, transparent) 25%, transparent 25%),
            linear-gradient(-45deg, color-mix(in srgb, var(--content) 6%, transparent) 25%, transparent 25%),
            linear-gradient(45deg, transparent 75%, color-mix(in srgb, var(--content) 6%, transparent) 75%),
            linear-gradient(-45deg, transparent 75%, color-mix(in srgb, var(--content) 6%, transparent) 75%);
        background-size: 16px 16px;
        background-position: 0 0, 0 8px, 8px -8px, -8px 0;
        min-height: 200px;
    }
    .inspector-image-full {
        max-width: 100%;
        max-height: calc(100dvh - 200px);
        object-fit: contain;
        border-radius: 10px;
        box-shadow: 0 2px 12px rgb(0 0 0 / 0.14);
    }
    .inspector-image-full.pixel-crisp {
        min-width: 72px;
        min-height: 72px;
        image-rendering: pixelated;
    }
    .image-dims-badge {
        position: absolute;
        right: 10px;
        bottom: 8px;
        padding: 2px 10px;
        border-radius: 999px;
        border: 1px solid var(--glass-rim);
        background: color-mix(in srgb, var(--surface-elevated) 88%, transparent);
        backdrop-filter: blur(6px);
        font-family: var(--font-code);
        font-size: 10.5px;
        color: var(--muted);
        font-variant-numeric: tabular-nums;
    }
    .inspector-pdf-actions {
        display: flex;
        flex-wrap: wrap;
        gap: 8px;
    }
    .pdf-toolbar-pill {
        display: inline-flex;
        align-items: center;
        justify-content: center;
        gap: 5px;
        min-height: 30px;
        padding: 4px 12px;
        border-radius: 999px;
        border: 1px solid var(--control-border);
        background: var(--surface);
        color: var(--content);
        font-size: 12px;
        font-weight: 500;
        text-decoration: none;
        cursor: pointer;
        transition: background-color var(--motion-fast) ease, border-color var(--motion-fast) ease;
    }
    .pdf-toolbar-pill:hover {
        background: var(--control-hover-bg);
        border-color: var(--control-hover-border);
    }
    .inspector-pdf-frame {
        width: 100%;
        flex: 1;
        min-height: 480px;
        border: 1px solid var(--glass-rim);
        border-radius: 16px;
        background: var(--surface-subtle);
    }
    .inspector-text-preview {
        margin: 0;
        padding: 14px 16px;
        border: 1px solid var(--glass-rim);
        border-radius: 16px;
        background: var(--surface);
        color: var(--content);
        font-family: var(--font-code);
        font-size: 12px;
        line-height: 1.55;
        tab-size: 4;
        white-space: pre;
        overflow-x: auto;
        user-select: text;
    }
    .inspector-scrim {
        display: none;
    }
    .inspector-drawer {
        width: 360px;
        flex-shrink: 0;
        display: flex;
        flex-direction: column;
        min-height: 0;
        border-left: 1px solid var(--hairline);
        background: var(--panel);
        color: var(--content);
        position: relative;
    }
    .inspector-header {
        display: flex;
        align-items: center;
        justify-content: space-between;
        padding: 8px 12px;
        border-bottom: 1px solid var(--hairline);
        gap: 8px;
    }
    .inspector-docked-header {
        padding: 6px 10px 6px 14px;
        min-height: 40px;
    }
    .inspector-empty-card {
        padding: 14px;
        border-radius: 14px;
        border: 1px solid var(--hairline);
        background: var(--surface);
    }
    .inspector-title {
        margin: 0;
        font-size: 13px;
        font-weight: 600;
    }
    .inspector-header-actions {
        display: flex;
        align-items: center;
        gap: 4px;
    }
    .inspector-icon-btn,
    .inspector-icon-btn:not(:disabled) {
        display: grid;
        place-items: center;
        width: 32px;
        height: 32px;
        min-width: 32px;
        min-height: 32px;
        padding: 0;
        border: 1px solid transparent;
        border-radius: 999px;
        background: transparent;
        box-shadow: none;
        color: var(--muted);
        cursor: pointer;
        transition: background-color var(--motion-fast) ease, color var(--motion-fast) ease;
    }
    .inspector-icon-btn:not(:disabled):hover {
        color: var(--content);
        border-color: transparent;
        background: var(--composer-pill-hover-bg);
    }
    .inspector-refresh-icon {
        width: 16px;
        height: 16px;
        fill: none;
        stroke: currentColor;
        stroke-width: 1.6;
        stroke-linecap: round;
        stroke-linejoin: round;
    }
    .inspector-tabs-wrap {
        padding: 8px 10px;
        border-bottom: 1px solid var(--hairline);
        background: var(--canvas);
    }
    .inspector-tabs {
        display: grid;
        grid-template-columns: repeat(3, minmax(0, 1fr));
        gap: 3px;
        padding: 3px;
        background: var(--glass-track-bg);
        border: 1px solid var(--glass-track-border);
        border-radius: 999px;
    }
    .inspector-tab {
        min-width: 0;
        min-height: 28px;
        padding: 4px 6px;
        border: 1px solid transparent;
        border-radius: 999px;
        background: transparent;
        box-shadow: none;
        color: var(--muted);
        font-size: 11px;
        line-height: 1.2;
        text-align: center;
        white-space: nowrap;
        overflow: hidden;
        text-overflow: ellipsis;
        cursor: pointer;
    }
    .inspector-tab:not(:disabled):hover {
        color: var(--content);
        border-color: transparent;
        background: var(--composer-pill-hover-bg);
    }
    .inspector-tab.active,
    .inspector-tab.active:not(:disabled):hover {
        background: var(--glass-pill-bg);
        border-color: var(--glass-pill-border);
        box-shadow: var(--glass-pill-shadow);
        color: var(--content);
        font-weight: 600;
    }
    .inspector-body {
        flex: 1;
        min-height: 0;
        overflow-y: auto;
        padding: 12px;
        display: flex;
        flex-direction: column;
        gap: 16px;
    }
    .inspector-body > :global(*) {
        flex-shrink: 0;
    }
    .inspector-section {
        display: flex;
        flex-direction: column;
        gap: 8px;
    }
    .inspector-section h3 {
        margin: 0;
        font-size: 12px;
        font-weight: 600;
        text-transform: uppercase;
        letter-spacing: 0.03em;
        color: var(--muted);
    }
    .inspector-collapsible {
        border: 1px solid var(--glass-rim);
        border-radius: var(--radius-card);
        background: var(--surface);
        overflow: hidden;
    }
    .inspector-collapsible-summary {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 8px;
        padding: 12px 14px;
        cursor: pointer;
        font-size: 12px;
        font-weight: 600;
        color: var(--muted);
        user-select: none;
    }
    .inspector-collapsible[open] > .inspector-collapsible-summary {
        color: var(--content);
        border-bottom: 1px solid var(--hairline);
    }
    .inspector-collapsible-body {
        padding: 12px 14px;
        display: flex;
        flex-direction: column;
        gap: 12px;
    }
    .section-row {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 8px;
    }
    .inspector-muted {
        margin: 0;
        font-size: 12px;
        color: var(--muted);
    }
    .inspector-notice {
        margin: 0;
        padding: 10px 12px;
        border-radius: 14px;
        border: 1px solid var(--glass-rim);
        background: var(--surface);
        font-size: 12px;
    }
    .inspector-error {
        margin: 0;
        padding: 10px 12px;
        border-radius: 14px;
        border: 1px solid var(--danger-border);
        background: var(--danger-bg);
        color: var(--danger);
        font-size: 12px;
    }
    .plan-card,
    .goal-active-card {
        padding: 14px 16px;
        border: 1px solid var(--glass-rim);
        border-radius: var(--radius-card);
        background: var(--surface);
        display: flex;
        flex-direction: column;
        gap: 8px;
        font-size: 12px;
    }
    .plan-card[data-status='awaiting_approval'] {
        border-color: var(--primary);
    }
    .plan-steps {
        margin: 0;
        padding-inline-start: 18px;
        display: flex;
        flex-direction: column;
        gap: 3px;
    }
    .plan-preview {
        margin: 0;
        white-space: pre-wrap;
        overflow-wrap: anywhere;
        font-size: 11px;
        color: var(--muted);
    }
    .status-pill {
        padding: 1px 7px;
        border-radius: 999px;
        border: 1px solid var(--border);
        background: var(--panel);
        font-size: 10.5px;
        font-weight: 550;
        color: var(--muted);
        white-space: nowrap;
    }
    .status-pill[data-status='completed'] {
        color: var(--success);
        border-color: color-mix(in srgb, var(--success) 40%, var(--border));
        background: color-mix(in srgb, var(--success) 12%, transparent);
    }
    .status-pill[data-status='failed'],
    .status-pill[data-status='error'] {
        color: var(--danger);
        border-color: color-mix(in srgb, var(--danger) 40%, var(--border));
        background: color-mix(in srgb, var(--danger) 12%, transparent);
    }
    .status-pill[data-status='running'] {
        color: var(--info);
        border-color: color-mix(in srgb, var(--info) 40%, var(--border));
        background: color-mix(in srgb, var(--info) 12%, transparent);
    }
    .inspector-form {
        display: flex;
        flex-direction: column;
        gap: 6px;
    }
    .inspector-form input,
    .inspector-form textarea,
    .knowledge-textarea {
        width: 100%;
        padding: 8px 12px;
        border: 1px solid var(--input-border);
        border-radius: var(--radius-control);
        background: var(--input-bg);
        color: var(--content);
        font-size: 12px;
    }
    .inspector-form textarea {
        resize: none;
    }
    .knowledge-textarea {
        resize: vertical;
    }
    .inspector-btn-row {
        display: flex;
        flex-wrap: wrap;
        gap: 6px;
    }
    .compact-btn {
        min-height: 30px;
        min-width: 0;
        padding: 4px 12px;
        font-size: 12px;
        border-radius: 999px;
        white-space: nowrap;
        flex-shrink: 0;
    }
    .diff-file-list,
    .checkpoint-list,
    .source-list {
        list-style: none;
        margin: 0;
        padding: 0;
        display: flex;
        flex-direction: column;
        gap: 8px;
    }
    .task-title-row {
        display: flex;
        align-items: center;
        flex-wrap: wrap;
        gap: 5px;
    }
    .task-stop-btn {
        margin-inline-start: auto;
        min-height: 26px;
        padding: 2px 10px;
        font-size: 11px;
        border-radius: 999px;
        flex: none;
    }
    .task-dot {
        display: inline-flex;
        align-items: center;
        justify-content: center;
        font-weight: 700;
        color: var(--muted);
    }
    .meta-inline-icon {
        width: 12px;
        height: 12px;
        flex: none;
        fill: none;
        stroke: currentColor;
        stroke-width: 1.75;
        stroke-linecap: round;
        stroke-linejoin: round;
    }
    .delegation-node[data-status='completed'] .task-dot {
        color: var(--success);
    }
    .delegation-node[data-status='failed'] .task-dot {
        color: var(--danger);
    }
    .delegation-node[data-status='running'] .task-dot {
        color: var(--info);
    }
    .task-copy {
        display: flex;
        flex-direction: column;
        gap: 2px;
        min-width: 0;
        flex: 1;
        overflow-wrap: anywhere;
    }
    .task-label {
        font-family: var(--font-code, monospace);
        font-size: 12px;
    }
    .diff-file-item {
        display: flex;
        align-items: center;
        gap: 6px;
        padding: 8px 10px;
        border-radius: 12px;
        background: var(--surface);
        border: 1px solid var(--glass-rim);
        font-size: 12px;
    }
    .diff-status {
        font-size: 11px;
        color: var(--info);
        min-width: 18px;
    }
    .diff-path {
        overflow-wrap: anywhere;
        font-family: var(--font-code, monospace);
    }
    .diff-details {
        border: 1px solid var(--glass-rim);
        border-radius: 14px;
        background: var(--surface);
        padding: 8px 12px;
        font-size: 12px;
    }
    .diff-details summary {
        cursor: pointer;
        color: var(--muted);
    }
    .diff-pre {
        margin: 6px 0 0;
        max-height: 240px;
        overflow: auto;
        font-size: 11px;
        white-space: pre;
    }
    .checkpoint-item {
        display: flex;
        flex-direction: column;
        gap: 3px;
        padding: 10px 12px;
        border-radius: 14px;
        border: 1px solid var(--glass-rim);
        background: var(--surface);
        font-size: 12px;
    }
    .context-est-pill {
        display: inline-flex;
        align-items: center;
        padding: 1px 7px;
        border-radius: 999px;
        border: 1px solid var(--hairline);
        background: var(--surface-subtle);
        color: var(--muted);
        font-size: 10.5px;
        font-weight: 500;
    }
    .context-visual-card {
        display: flex;
        flex-direction: column;
        gap: 12px;
        padding: 14px;
        border-radius: 16px;
        border: 1px solid var(--glass-rim);
        background: var(--surface);
    }
    .context-visual-row {
        display: flex;
        align-items: center;
        gap: 12px;
        flex-wrap: wrap;
    }
    .context-donut-wrap {
        position: relative;
        width: 104px;
        height: 104px;
        flex: none;
        display: grid;
        place-items: center;
    }
    .context-donut-svg {
        display: block;
        width: 104px;
        height: 104px;
    }
    .context-donut-track {
        stroke: color-mix(in srgb, var(--border) 65%, transparent);
    }
    .context-donut-seg {
        transition: stroke-dasharray 240ms ease, stroke-dashoffset 240ms ease;
    }
    .context-donut-center {
        position: absolute;
        inset: 0;
        display: flex;
        flex-direction: column;
        align-items: center;
        justify-content: center;
        text-align: center;
        pointer-events: none;
        padding: 0 10px;
    }
    .context-donut-pct {
        font-size: 16px;
        font-weight: 700;
        line-height: 1.15;
        font-variant-numeric: tabular-nums;
        color: var(--content);
    }
    .context-donut-ratio {
        font-size: 10px;
        line-height: 1.25;
        color: var(--muted);
        font-variant-numeric: tabular-nums;
        margin-top: 2px;
    }
    .cache-hit-card {
        flex: 1 1 120px;
        min-width: 0;
        display: flex;
        flex-direction: column;
        gap: 4px;
        padding: 11px 12px;
        border-radius: 14px;
        border: 1px solid var(--hairline);
        background: var(--surface-subtle);
    }
    .cache-hit-card[data-tier='high'] {
        border-color: color-mix(in srgb, var(--success) 34%, var(--hairline));
        background: color-mix(in srgb, var(--success) 9%, var(--surface-subtle));
    }
    .cache-hit-card[data-tier='medium'] {
        border-color: color-mix(in srgb, var(--warning) 36%, var(--hairline));
        background: color-mix(in srgb, var(--warning) 9%, var(--surface-subtle));
    }
    .cache-hit-head {
        display: flex;
        align-items: center;
        gap: 6px;
    }
    .cache-hit-dot {
        width: 7px;
        height: 7px;
        border-radius: 50%;
        flex: none;
        background: var(--muted);
    }
    .cache-hit-card[data-tier='high'] .cache-hit-dot {
        background: var(--success);
    }
    .cache-hit-card[data-tier='medium'] .cache-hit-dot {
        background: var(--warning);
    }
    .cache-hit-label {
        font-size: 11px;
        font-weight: 550;
        color: var(--muted);
    }
    .cache-hit-value {
        font-size: 20px;
        font-weight: 700;
        line-height: 1.15;
        font-variant-numeric: tabular-nums;
        color: var(--content);
    }
    .cache-hit-card[data-tier='high'] .cache-hit-value {
        color: var(--success);
    }
    .cache-hit-card[data-tier='medium'] .cache-hit-value {
        color: var(--warning);
    }
    .cache-hit-card[data-tier='none'] .cache-hit-value {
        color: var(--muted);
    }
    .cache-hit-sub {
        font-size: 11px;
        color: var(--muted);
        font-variant-numeric: tabular-nums;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }
    .context-legend {
        list-style: none;
        margin: 0;
        padding: 10px 0 0;
        border-top: 1px solid var(--hairline);
        display: grid;
        grid-template-columns: repeat(2, minmax(0, 1fr));
        gap: 6px 12px;
    }
    .context-legend-item {
        display: flex;
        align-items: center;
        gap: 6px;
        min-width: 0;
        font-size: 11.5px;
    }
    .context-legend-dot {
        width: 7px;
        height: 7px;
        border-radius: 50%;
        flex: none;
    }
    .context-legend-name {
        color: var(--muted);
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }
    .context-legend-val {
        margin-inline-start: auto;
        font-variant-numeric: tabular-nums;
        font-weight: 600;
        color: var(--content);
        flex: none;
    }
    .metrics-grid {
        display: grid;
        grid-template-columns: repeat(2, minmax(0, 1fr));
        gap: 8px;
    }
    .metric-card {
        display: flex;
        flex-direction: column;
        gap: 3px;
        padding: 12px 14px;
        border-radius: 16px;
        border: 1px solid var(--glass-rim);
        background: var(--surface);
    }
    .metric-card.full-row {
        flex-direction: row;
        align-items: center;
        justify-content: space-between;
    }
    .metric-label {
        font-size: 11px;
        color: var(--muted);
    }
    .metric-value {
        font-size: 14px;
        font-variant-numeric: tabular-nums;
    }
    .source-item {
        min-width: 0;
        border-top: 1px solid var(--hairline);
        overflow-wrap: anywhere;
    }
    .source-row,
    .source-toggle {
        display: flex;
        align-items: center;
        gap: 8px;
        justify-content: space-between;
    }
    .source-toggle {
        min-height: 44px;
        padding: 0;
        font-size: 13px;
    }
    .source-toggle strong { flex: 1; }
    .source-row { flex-wrap: wrap; }
    .source-location { flex: 1 1 110px; min-width: 0; }
    .source-location[open] { flex-basis: 100%; }
    .source-location summary {
        min-height: 34px;
        padding-block: 8px;
        cursor: pointer;
    }
    .index-btn {
        min-height: 34px;
        padding: 2px 10px;
        font-size: 12px;
    }
    .source-blocked-badge {
        display: inline-flex;
        align-items: center;
        padding: 1px 6px;
        border-radius: 999px;
        border: 1px solid var(--border);
        background: var(--canvas);
        color: var(--muted);
        font-size: 10px;
        font-weight: 600;
        line-height: 1.4;
    }
    .focus-spotlight {
        display: flex;
        flex-direction: column;
        gap: 8px;
        padding: 14px 16px;
        border-radius: var(--radius-card);
        border: 1px solid var(--glass-rim);
        background: var(--surface);
        box-shadow: 0 1px 2px rgb(0 0 0 / 0.04);
    }
    .focus-spotlight[data-status='running'],
    .focus-spotlight[data-status='in_progress'],
    .focus-spotlight[data-status='executing'] {
        border-color: color-mix(in srgb, var(--action) 42%, var(--border));
    }
    .focus-eyebrow-row {
        display: flex;
        align-items: center;
        gap: 6px;
    }
    .focus-dot {
        width: 7px;
        height: 7px;
        border-radius: 999px;
        background: var(--muted);
        flex-shrink: 0;
    }
    .focus-dot.live {
        background: var(--success);
        box-shadow: 0 0 0 3px color-mix(in srgb, var(--success) 20%, transparent);
    }
    .focus-eyebrow {
        font-size: 10px;
        font-weight: 700;
        letter-spacing: 0.04em;
        color: var(--muted);
        margin-inline-end: auto;
    }
    .focus-title {
        font-size: 13.5px;
        line-height: 1.35;
        color: var(--content);
        word-break: break-word;
    }
    .focus-meta-row,
    .node-meta-row {
        display: flex;
        align-items: center;
        flex-wrap: wrap;
        gap: 6px;
    }
    .focus-agent-pill {
        padding: 1px 7px;
        border-radius: 999px;
        font-size: 10.5px;
        font-weight: 600;
        background: var(--accent-subtle);
        color: var(--content);
        border: 1px solid var(--border);
    }
    .task-meta-badge {
        display: inline-flex;
        align-items: center;
        gap: 4px;
        max-width: 150px;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        padding: 2px 8px;
        border-radius: 999px;
        font-size: 10.5px;
        font-weight: 500;
        font-family: var(--font-mono, ui-monospace, SFMono-Regular, Menlo, monospace);
        background: var(--surface-elevated);
        color: var(--muted);
        border: 1px solid var(--glass-rim);
    }
    .task-tool-badge {
        color: var(--content);
    }
    .node-edge-tag {
        font-size: 10.5px;
        color: var(--muted);
    }
    .focus-sub {
        margin: 0;
        font-size: 12px;
        line-height: 1.4;
        color: var(--muted);
    }
    .focus-progress {
        display: flex;
        align-items: center;
        gap: 8px;
    }
    .focus-progress-track {
        flex: 1;
        height: 4px;
        border-radius: 999px;
        background: color-mix(in srgb, var(--content) 10%, transparent);
        overflow: hidden;
    }
    .focus-progress-fill {
        height: 100%;
        border-radius: 999px;
        background: var(--info);
        transition: width 180ms ease;
    }
    .focus-progress-count {
        font-size: 11px;
        font-variant-numeric: tabular-nums;
        color: var(--muted);
    }
    .link-mini {
        background: none;
        border: none;
        padding: 0;
        font-size: 11px;
        color: var(--accent);
        cursor: pointer;
    }
    .delegation-graph {
        display: flex;
        flex-direction: column;
        gap: 0;
    }
    .main-session-root {
        display: flex;
        align-items: center;
        gap: 10px;
        padding: 12px 14px;
        border-radius: var(--radius-card);
        border: 1px solid var(--glass-rim);
        background: var(--surface);
    }
    .main-session-root.active {
        border-color: color-mix(in srgb, var(--accent) 38%, var(--glass-rim));
    }
    .root-monogram {
        width: 28px;
        height: 28px;
        border-radius: 999px;
        display: inline-flex;
        align-items: center;
        justify-content: center;
        font-size: 13px;
        font-weight: 700;
        background: var(--primary-bg);
        border: 1px solid var(--primary-border);
        color: var(--on-primary);
        flex-shrink: 0;
    }
    .root-copy {
        display: flex;
        flex-direction: column;
        gap: 1px;
        min-width: 0;
        flex: 1;
    }
    .root-copy strong {
        font-size: 12.5px;
        color: var(--content);
    }
    .delegation-empty {
        margin: 8px 0 0 14px;
        padding-left: 12px;
        border-left: 1.5px solid var(--border);
    }
    .delegation-branches {
        list-style: none;
        margin: 0 0 0 13px;
        padding: 8px 0 0 14px;
        border-left: 1.5px solid var(--border);
        display: flex;
        flex-direction: column;
        gap: 8px;
    }
    .delegation-branch {
        position: relative;
    }
    .delegation-branch::before {
        content: '';
        position: absolute;
        left: -14px;
        top: 17px;
        width: 14px;
        height: 1.5px;
        background: var(--border);
    }
    .delegation-node {
        display: flex;
        align-items: flex-start;
        gap: 9px;
        padding: 12px 14px;
        border-radius: 16px;
        border: 1px solid var(--glass-rim);
        background: var(--surface);
        cursor: pointer;
        transition: border-color 140ms ease, background 140ms ease;
    }
    .delegation-node:hover {
        border-color: color-mix(in srgb, var(--action) 45%, var(--glass-rim));
    }
    .delegation-node.focused {
        border-color: var(--action);
        background: color-mix(in srgb, var(--action) 6%, var(--surface));
    }
    .delegation-node.sub {
        cursor: default;
        padding: 10px 12px;
    }
    .node-avatar {
        width: 24px;
        height: 24px;
        border-radius: 999px;
        display: inline-flex;
        align-items: center;
        justify-content: center;
        font-size: 11px;
        font-weight: 700;
        background: var(--accent-subtle);
        border: 1px solid var(--glass-rim);
        color: var(--content);
        flex-shrink: 0;
        margin-top: 1px;
    }
    .delegation-subbranches {
        list-style: none;
        margin: 6px 0 0 12px;
        padding: 0 0 0 12px;
        border-left: 1.5px solid var(--border);
        display: flex;
        flex-direction: column;
        gap: 6px;
    }
    .inspector-scrim.overlay {
        display: block;
        position: fixed;
        inset: 0;
        z-index: 49;
        background: rgb(0 0 0 / 0.42);
    }
    .inspector-drawer.overlay {
        position: fixed;
        inset: 0 0 0 auto;
        padding-top: env(safe-area-inset-top, 0px);
        padding-bottom: env(safe-area-inset-bottom, 0px);
        width: min(92vw, 380px) !important;
        z-index: 50;
        box-shadow: var(--dialog-shadow);
        outline: none;
    }
    @media (max-width: 1024px) {
        .inspector-drawer {
            width: 300px;
        }
    }
    @media (pointer: coarse) {
        .inspector-icon-btn,
        .inspector-icon-btn:not(:disabled) {
            width: 44px;
            height: 44px;
            min-width: 44px;
            min-height: 44px;
        }
        .inspector-tab {
            min-height: 34px;
        }
    }
    @media (max-width: 760px) {
        .inspector-scrim {
            display: block;
            position: fixed;
            inset: 0;
            z-index: 49;
            background: rgb(0 0 0 / 0.42);
        }
        .inspector-drawer {
            position: fixed;
            inset: 0 0 0 auto;
            padding-top: env(safe-area-inset-top, 0px);
            padding-bottom: env(safe-area-inset-bottom, 0px);
            width: min(92vw, 340px) !important;
            z-index: 50;
            box-shadow: var(--dialog-shadow);
        }
        .inspector-icon-btn,
        .inspector-icon-btn:not(:disabled) {
            width: 44px;
            height: 44px;
            min-width: 44px;
            min-height: 44px;
        }
        .inspector-tab {
            min-height: 34px;
        }
    }
    .session-access-card {
        display: grid;
        gap: 10px;
    }
    .access-pill-overridden {
        background: color-mix(in srgb, var(--warning) 12%, transparent);
        color: var(--warning);
    }
    .session-access-card .section-row,
    .source-settings .section-row {
        flex-wrap: wrap;
    }
    .session-access-card .inspector-muted,
    .source-settings .section-row > .inspector-muted { flex: 1 1 150px; }
    .access-options {
        display: grid;
        grid-template-columns: repeat(auto-fit, minmax(min(130px, 100%), 1fr));
        column-gap: 18px;
    }
    .access-option {
        display: flex;
        align-items: center;
        justify-content: space-between;
        min-height: 44px;
        padding: 4px 0;
        font-size: 13px;
        overflow-wrap: anywhere;
    }
    .inspector-collapsible-summary:focus-visible {
        outline: 2px solid var(--info);
        outline-offset: -2px;
    }
    .inspector-collapsible-summary > span:first-child {
        flex: 1;
        overflow-wrap: anywhere;
    }
    .inspector-collapsible-summary::after {
        content: '';
        flex: none;
        width: 6px;
        height: 6px;
        border-right: 1.5px solid currentColor;
        border-bottom: 1.5px solid currentColor;
        transform: rotate(-45deg);
    }
    .inspector-collapsible[open] > summary::after { transform: rotate(45deg); }
    .context-engine-row {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 8px;
        padding-top: 8px;
        border-top: 1px solid var(--hairline);
        font-size: 12px;
    }
    .context-engine-val {
        font-weight: 600;
        color: var(--content);
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }
    .cache-diag-details {
        border: 1px solid var(--hairline);
        border-radius: 12px;
        background: var(--surface);
        padding: 6px 10px;
    }
    .cache-diag-summary {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 8px;
        cursor: pointer;
        font-size: 12px;
        font-weight: 500;
        color: var(--content);
        list-style: none;
    }
    .cache-diag-summary::-webkit-details-marker { display: none; }
    .cache-diag-body {
        display: flex;
        flex-direction: column;
        gap: 8px;
        margin-top: 8px;
    }
    .knowledge-count-pills {
        display: flex;
        align-items: center;
        gap: 4px;
    }
    .knowledge-segmented-bar,
    .wc-segmented {
        display: grid;
        grid-template-columns: repeat(3, minmax(0, 1fr));
        gap: 2px;
        padding: 2px;
        border-radius: 10px;
        border: 1px solid var(--hairline);
        background: var(--surface-subtle, var(--canvas));
    }
    .knowledge-seg-btn,
    .wc-seg-btn {
        min-height: 28px;
        min-width: 0;
        padding: 3px 8px;
        border: 0;
        border-radius: 8px;
        background: transparent;
        color: var(--muted);
        font-size: 11.5px;
        font-weight: 500;
        cursor: pointer;
        white-space: nowrap;
        overflow: hidden;
        text-overflow: ellipsis;
        transition: background-color 120ms ease, color 120ms ease;
    }
    .knowledge-seg-btn:hover,
    .wc-seg-btn:hover {
        color: var(--content);
    }
    .knowledge-seg-btn.active,
    .wc-seg-btn.active {
        background: var(--surface);
        color: var(--content);
        font-weight: 600;
        box-shadow: 0 1px 2px rgba(0, 0, 0, 0.06);
    }
    .knowledge-textarea.compact {
        min-height: 84px;
    }
    .working-context-controls {
        display: flex;
        flex-direction: column;
        gap: 8px;
        padding: 10px 12px;
        border-radius: 14px;
        border: 1px solid var(--glass-rim);
        background: var(--surface);
    }
    .wc-row {
        display: flex;
        flex-direction: column;
        gap: 6px;
    }
    .wc-label {
        font-size: 12px;
        font-weight: 500;
        color: var(--content);
    }
    .wc-toggle-row {
        min-height: 32px;
        padding: 2px 0;
    }
    .participant-list,
    .expert-history-list {
        list-style: none;
        margin: 0;
        padding: 0;
        display: flex;
        flex-direction: column;
        gap: 8px;
    }
    .participant-item {
        display: flex;
        align-items: center;
        gap: 8px;
        padding: 8px 10px;
        border-radius: 12px;
        border: 1px solid var(--glass-rim);
        background: var(--surface);
        font-size: 12px;
    }
    .participant-avatar {
        width: 24px;
        height: 24px;
        border-radius: 999px;
        display: grid;
        place-items: center;
        background: var(--accent-subtle);
        color: var(--content);
        font-size: 11px;
        font-weight: 650;
        flex: none;
    }
    .participant-copy {
        display: flex;
        flex-direction: column;
        min-width: 0;
        flex: 1;
    }
    .expert-history-item {
        display: flex;
        flex-direction: column;
        gap: 6px;
        padding: 10px 12px;
        border-radius: 12px;
        border: 1px solid var(--glass-rim);
        background: var(--surface);
        font-size: 12px;
    }
    .expert-history-excerpt {
        margin: 0;
        font-size: 11.5px;
        line-height: 1.45;
        color: var(--muted);
        white-space: pre-wrap;
        overflow-wrap: anywhere;
    }
</style>
