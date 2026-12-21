<script module lang="ts">
    import type { V2ContextBreakdown, V2Message, V2TokenUsage } from '../lib/v2Chat';

    interface ConversationMessageCacheEntry {
        messages: V2Message[];
        usage: V2TokenUsage;
        contextBreakdown: V2ContextBreakdown | null;
        beforeOrdinal: number | null;
        eventSequence: number | null;
    }

    const MAX_CONVERSATION_CACHE = 5;
    const conversationMessageCache = new Map<string, ConversationMessageCacheEntry>();

    function getCachedConversation(id: string): ConversationMessageCacheEntry | undefined {
        const entry = conversationMessageCache.get(id);
        if (!entry) return undefined;
        conversationMessageCache.delete(id);
        conversationMessageCache.set(id, entry);
        return entry;
    }

    function setCachedConversation(id: string, entry: ConversationMessageCacheEntry) {
        conversationMessageCache.delete(id);
        conversationMessageCache.set(id, entry);
        if (conversationMessageCache.size > MAX_CONVERSATION_CACHE) {
            const oldest = conversationMessageCache.keys().next().value;
            if (oldest !== undefined) conversationMessageCache.delete(oldest);
        }
    }
</script>

<script lang="ts">
    import { onMount, tick } from 'svelte';
    import { locale, t } from '../lib/i18n';
    import { darkAppearance, toggleAppearance } from '../lib/appearance';
    import { api, ApiError, errorMessage, isAbortError } from '../lib/api';
    import { copyTextToClipboard } from '../lib/clipboard';
    import { conversationErrorKey } from '../lib/conversationErrors';
    import { isImeComposingKeyEvent } from '../lib/ime';
    import { readWebPreferences } from '../lib/webPreferences';
    import {
        SLASH_COMMANDS,
        detectSlashCommandQuery,
        executeCoreSlashCommand,
        fetchCoreSlashCommands,
        filterSlashCommands,
        type SlashCommandItem,
    } from '../lib/slashCommands';
    import { dequeueByRequestId, enqueueByRequestId } from '../lib/interactionQueue';
    import {
        formatDisplayError,
        isEmptyAssistantMessage,
        markRunningToolCallsFailed,
        mergeCanonicalWithPartialAssistant,
        processAttachmentFiles,
    } from '../lib/chatHelpers';
    import { pushToast } from '../lib/toast';
    import { workspaceContentNavigationEvent, navigateWorkspace } from '../lib/workspaceNavigation';
    import { workspaceDialog, workspaceTabCloseEvent } from '../lib/workspacePageLocation';
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    import { composerHeightFor } from '../lib/composerSize';
    import { inspectorUsesOverlay, layoutDefaults, setWorkspaceWidth, visiblePanelWidths, workspaceWidths } from '../lib/workspaceLayout';
    import {
        expertAccentPalette,
        expertBubbleColor,
        expertBubblePalette,
        observeExpertBubbleColors,
    } from '../lib/expertBubbleColors';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import {
        emptyContentTabs,
        managementContentPath,
        openPageContentTab,
        selectContentTab,
        closeContentTab,
        updatePageContentLocation,
        conversationTabKey,
        contentTabDomId,
        type ConversationContentTabs,
    } from '../lib/conversationContentTabs';
    import {
        conversationTitleRequest,
        conversationUrl,
        displayConversationTitle,
        parseChatConversation,
        type ChatConversation,
    } from '../lib/chatConversations';
    import { uiIdentityKey, type UiInteraction, type UiSnapshot, type UiSubmissionOutcome } from '../lib/generativeUi';
    import {
        cancelV2Turn, compactV2Conversation, createV2Conversation, deduplicateSeededDelta, emptyV2TokenUsage,
        mergeV2ToolCall, extractPendingInteractionsFromSnapshot, fetchV2AgentRoomsDirectory, formatPermissionSummary,
        getV2Conversation, parseReplyAttribution, getV2ConversationConfiguration, getV2ConversationPlan,
        getV2ConversationRuntimeSnapshot, getV2ExecutionBackendsUsage, isActiveConversationPhase, isActiveBackgroundTask,
        enqueueV2ConversationMessage, steerV2QueuedMessageNow, removeV2QueuedMessage, popV2QueuedMessage,
        type V2QueuedMessageItem,
        listV2Conversations, listV2ModelChoices, listV2WorkspaceDirectories, loadV2MessagesWithUsage, messageRenderKey,
        normalizeV2PermissionProfile, normalizeV2ReasoningEffort, observeV2ConversationProgress, parseV2ExpertReplies,
        patchV2ConversationConfiguration, patchV2ConversationRuntimeState, reconcileCanonicalMessages, respondV2Permission,
        updateV2ConversationWorkspace, respondV2UserInput, streamV2ChatMessage, streamV2ConversationObserve,
        submitV2UiInteraction, updateV2ConversationPlan,
        type V2AgentRoom, type V2Attachment, type V2ConversationPlan,
        type V2ConversationRuntimeSnapshot, type V2Expert, type V2ExecutionBackendUsageItem,
        type V2ModelChoice, type V2PermissionProfile, type V2PermissionPrompt, type V2PermissionResolution,
        type V2ReasoningEffort, type V2StreamCallbacks, type V2UiActionPayload,
        type V2UserQuestion, type V2WorkspaceDirectoryListing,
    } from '../lib/v2Chat';
    import ChatConversationManager from '../components/ChatConversationManager.svelte';
    import ConfirmationDialog from '../components/ConfirmationDialog.svelte';
    import ConversationInspector from '../components/ConversationInspector.svelte';
    import FilePreviewModal from '../components/FilePreviewModal.svelte';
    import type { InspectorPreviewItem } from '../lib/inspectorPreview';
    import { INSPECTOR_REGIONS, type InspectorRegion } from '../lib/inspectorTabs';
    import DesktopPluginNavigation from '../components/DesktopPluginNavigation.svelte';
    import {
        desktopPluginPath,
        extractPluginPageId,
        localizedPluginPageTitle,
        openChatWithPromptEvent,
        type DesktopPluginPage,
        type OpenChatWithPromptDetail,
    } from '../lib/desktopPluginPages';
    import ExpertRoomManager from '../components/ExpertRoomManager.svelte';
    import PanelResizeHandle from '../components/PanelResizeHandle.svelte';
    import WorkspacePrimaryQuickNav from '../components/WorkspacePrimaryQuickNav.svelte';
    import ActionDisclosure from '../components/ActionDisclosure.svelte';
    import ConversationContentTabsView from '../components/ConversationContentTabs.svelte';
    import WorkspacePageTab from '../components/WorkspacePageTab.svelte';
    import PrototypeIcon from '../components/PrototypeIcon.svelte';
    import ChatEmptyState from '../components/chat/ChatEmptyState.svelte';
    import ChatMessageItem from '../components/chat/ChatMessageItem.svelte';
    import RuntimePickerPopover from '../components/chat/RuntimePickerPopover.svelte';
    import ChatPermissionCard from '../components/chat/ChatPermissionCard.svelte';
    import ChatQuestionCard from '../components/chat/ChatQuestionCard.svelte';
    import ChatPlanBanner from '../components/chat/ChatPlanBanner.svelte';
    import ChatErrorStrip from '../components/chat/ChatErrorStrip.svelte';
    import ChatExpertPicker from '../components/chat/ChatExpertPicker.svelte';
    import LocalModelStatusIndicator from '../components/LocalModelStatusIndicator.svelte';

    const NEW_DRAFT_KEY = '__new__';
    const ownDialog = workspaceDialog();

    let moreActions = $state<ActionDisclosure>();
    let contentTitle = $state<ConversationContentTabsView>();
    let viewportWidth = $state(typeof window === 'undefined' ? 1280 : window.innerWidth);
    let sidebarOpen = $state(true);
    let inspectorOpen = $state(false);
    let inspectorTab = $state<InspectorRegion>('tasks');
    let runtimeSnapshot = $state<V2ConversationRuntimeSnapshot | null>(null);
    let conversationListRefreshTimer: ReturnType<typeof setTimeout> | undefined;
    function scheduleConversationListRefresh() {
        if (conversationListRefreshTimer !== undefined) clearTimeout(conversationListRefreshTimer);
        conversationListRefreshTimer = setTimeout(() => {
            conversationListRefreshTimer = undefined;
            void conversationManager?.refresh();
        }, 350);
    }

    function toggleInspectorRegion(region: InspectorRegion) {
        if (inspectorOpen && inspectorTab === region) closeInspector();
        else { inspectorTab = region; inspectorOpen = true; }
    }

    // In-conversation transcript search state
    let transcriptSearchOpen = $state(false);
    let transcriptSearchQuery = $state('');
    let transcriptSearchIndex = $state(0);
    let transcriptSearchInputEl = $state<HTMLInputElement>();
    const transcriptSearchMatches = $derived.by(() => {
        const q = transcriptSearchQuery.trim().toLowerCase();
        return !transcriptSearchOpen || !q ? ([] as string[]) : messages.filter(m => m.content?.toLowerCase().includes(q)).map(m => m.id);
    });
    const activeSearchMatchId = $derived(
        transcriptSearchMatches.length > 0
            ? transcriptSearchMatches[((transcriptSearchIndex % transcriptSearchMatches.length) + transcriptSearchMatches.length) % transcriptSearchMatches.length]
            : null,
    );

    function openTranscriptSearch() {
        transcriptSearchOpen = true;
        void tick().then(() => { transcriptSearchInputEl?.focus(); transcriptSearchInputEl?.select(); });
    }
    function closeTranscriptSearch() { transcriptSearchOpen = false; transcriptSearchQuery = ''; transcriptSearchIndex = 0; }
    function stepTranscriptSearch(delta: 1 | -1) {
        if (!transcriptSearchMatches.length) return;
        transcriptSearchIndex = (transcriptSearchIndex + delta + transcriptSearchMatches.length) % transcriptSearchMatches.length;
        const targetId = transcriptSearchMatches[transcriptSearchIndex];
        if (targetId && transcriptEl) {
            transcriptEl.querySelector<HTMLElement>(`[data-message-id="${CSS.escape(targetId)}"]`)?.scrollIntoView({ block: 'center', behavior: 'smooth' });
        }
    }

    // Quote-reply & stable message item callbacks (zero inline closures inside {#each messages})
    let quotedMessage = $state<V2Message | null>(null);
    function quoteMessage(msg: V2Message) { quotedMessage = msg; void tick().then(() => composerEl?.focus()); }
    function clearQuotedMessage() { quotedMessage = null; }
    function cancelEditMessage() { confirmEditIndex = null; }
    function toggleMessageReasoning(msgId: string, next: boolean) { reasoningOpenByMessage[msgId] = next; }
    async function handleSurfaceRefresh() {
        const convId = active?.conversationId;
        if (!convId) return;
        const serial = generation;
        try {
            const [loaded, surfacesRes] = await Promise.all([
                refreshMessages(convId),
                api<{ surfaces?: UiSnapshot[]; result?: UiSnapshot[] }>(`${conversationUrl(convId)}/ui-surfaces`),
            ]);
            if (serial === generation && active?.conversationId === convId) {
                rememberHistory(loaded);
                applyCanonicalMessages(loaded.messages);
                for (const snap of surfacesRes.surfaces ?? surfacesRes.result ?? []) replaceSurfaceSnapshot(snap);
            }
        } catch (cause) {
            if (serial === generation && active?.conversationId === convId) {
                error = errorMessage(cause);
            }
        }
    }

    const activeExecutionEngineLabel = $derived.by(() => {
        if (selectedExecutionBackend !== 'nola') {
            const ext = externalBackends.find(b => b.id === selectedExecutionBackend);
            const name = ext?.display_name ?? selectedExecutionBackend;
            return selectedExternalModelId ? `${name} · ${selectedExternalModelId}` : name;
        }
        const chosen = selectedModelId
            ? modelChoices.find(m => m.id === selectedModelId)?.displayName ?? selectedModelId
            : modelChoices.find(m => m.selected)?.displayName ?? '';
        return chosen || 'Nola';
    });

    const activeBackgroundTaskCount = $derived(
        runtimeSnapshot?.background_tasks.filter(isActiveBackgroundTask).length ?? 0,
    );

    function refreshActiveRuntimeSnapshot() {
        const convId = active?.conversationId;
        if (!convId) return;
        const serial = generation;
        void getV2ConversationRuntimeSnapshot(convId)
            .then(snap => {
                if (serial === generation && active?.conversationId === convId) {
                    runtimeSnapshot = snap;
                }
            })
            .catch(() => {});
    }

    function closeInspector() {
        inspectorPreview = null;
        inspectorOpen = false;
        refreshActiveRuntimeSnapshot();
    }

    let conversationManager = $state<ChatConversationManager>();
    let confirmation = $state<ConfirmationHandle>();
    let isDragOver = $state(false);

    type ConversationDraftState = {
        text: string;
        attachments: V2Attachment[];
        experts: V2Expert[];
        updatedAtMs?: number;
    };

    let active = $state<ChatConversation | null>(null);
    let messages = $state<V2Message[]>([]);
    let sessionUsage = $state<V2TokenUsage>(emptyV2TokenUsage());
    let sessionContextBreakdown = $state<V2ContextBreakdown | null>(null);
    let draft = $state('');
    const conversationDrafts = new Map<string, ConversationDraftState>();
    let attachments = $state<V2Attachment[]>([]);
    let pendingImports = $state<Record<string, number>>({});
    const importingFiles = $derived((pendingImports[currentDraftKey()] ?? 0) > 0);
    let reasoningOpenByMessage = $state<Record<string, boolean>>({});
    let inspectorPreview = $state<InspectorPreviewItem | null>(null);
    let filePreviewModal = $state<InspectorPreviewItem | null>(null);
    let desktopPluginPages = $state<DesktopPluginPage[]>([]);
    const pluginPageTitles = $derived.by(() => {
        const out: Record<string, string> = {};
        for (const p of desktopPluginPages) {
            out[desktopPluginPath(p.id)] = localizedPluginPageTitle(p, $locale);
        }
        return out;
    });
    let loading = $state(false);
    let sending = $state(false);
    let surfaceCommitConversation = $state<string | null>(null);
    let streaming = $state(false);
    let queuedMessages = $state<V2QueuedMessageItem[]>([]);
    let queueBusy = $state(false);
    $effect(() => {
        const snapQueue = runtimeSnapshot?.queued_messages;
        if (Array.isArray(snapQueue) && runtimeSnapshot?.conversation_id === active?.conversationId) {
            queuedMessages = snapQueue;
        } else if (!active) {
            queuedMessages = [];
        }
    });

    async function enqueueActiveDraft(mode: 'queue' | 'steer' = 'queue') {
        if (!active || queueBusy) return;
        const text = draft.trim();
        if (!text) return;
        const convId = active.conversationId;
        queueBusy = true;
        try {
            const res = await enqueueV2ConversationMessage(convId, text, mode);
            if (active?.conversationId === convId) {
                queuedMessages = res.queued_messages ?? [];
                draft = '';
                saveDraftForKey(currentDraftKey(), '', attachments, selectedExperts, true);
            }
        } catch (cause) {
            error = errorMessage(cause);
        } finally {
            queueBusy = false;
        }
    }

    async function steerQueuedNow(itemId: string) {
        if (!active || queueBusy) return;
        const convId = active.conversationId;
        const expectedGen = generation;
        queueBusy = true;
        try {
            const res = await steerV2QueuedMessageNow(convId, itemId);
            if (active?.conversationId === convId) {
                queuedMessages = res.queued_messages ?? [];
                if (res.cancelled_active) {
                    cancellationNotice = 'chatPage.cancelPending';
                } else if (!streaming && !sending) {
                    queueBusy = false;
                    await drainNextQueuedMessage(convId, expectedGen);
                    return;
                }
            }
        } catch (cause) {
            const msg = errorMessage(cause);
            // If the previous turn finished a millisecond ago and already auto-drained this item,
            // refresh quietly instead of flashing an error banner.
            if (!/not[_\s]?found/i.test(msg)) {
                error = msg;
            }
        } finally {
            queueBusy = false;
        }
    }

    async function removeQueuedItem(itemId: string, restoreText?: string) {
        if (!active || queueBusy) return;
        const convId = active.conversationId;
        queueBusy = true;
        try {
            const res = await removeV2QueuedMessage(convId, itemId);
            if (active?.conversationId === convId) {
                queuedMessages = res.queued_messages ?? [];
                if (restoreText && !draft.trim()) {
                    draft = restoreText;
                    saveDraftForKey(currentDraftKey());
                    composerEl?.focus();
                }
            }
        } catch (cause) {
            error = errorMessage(cause);
        } finally {
            queueBusy = false;
        }
    }

    async function drainNextQueuedMessage(convId: string, expectedGen: number) {
        if (expectedGen !== generation || active?.conversationId !== convId || streaming || sending) return;
        try {
            const res = await popV2QueuedMessage(convId);
            if (expectedGen !== generation || active?.conversationId !== convId) return;
            queuedMessages = res.queued_messages ?? [];
            if (res.item?.content?.trim()) {
                await sendPrompt(res.item.content, []);
            }
        } catch {
            // Non-fatal; queued items stay in Core runtime until next refresh.
        }
    }
    let lastCompositionEndMs = 0;

    function openAttachmentPreview(att: V2Attachment) {
        const imageSrc = att.url || att.dataUrl;
        const isImage =
            (att.mimeType.toLowerCase().startsWith('image/') && Boolean(imageSrc))
            || Boolean(att.dataUrl?.startsWith('data:image/'));
        filePreviewModal = {
            title: att.name,
            subtitle: att.mimeType,
            kind: isImage ? 'image' : 'text',
            mimeType: att.mimeType,
            imageUrl: isImage ? imageSrc : undefined,
            text: isImage ? undefined : att.text || att.name,
        };
    }

    $effect(() => {
        active?.conversationId;
        inspectorPreview = null;
        filePreviewModal = null;
    });

    function isReasoningOpen(msgId: string, defaultOpen: boolean): boolean {
        if (Object.prototype.hasOwnProperty.call(reasoningOpenByMessage, msgId)) {
            return reasoningOpenByMessage[msgId];
        }
        return defaultOpen;
    }
    let error = $state('');
    let statusNotice = $state('');
    let statusNoticeTimer: ReturnType<typeof setTimeout> | undefined;
    function setStatusNotice(text: string, autoClearMs?: number) {
        if (statusNoticeTimer !== undefined) {
            clearTimeout(statusNoticeTimer);
            statusNoticeTimer = undefined;
        }
        statusNotice = text;
        if (text && autoClearMs && autoClearMs > 0) {
            statusNoticeTimer = setTimeout(() => {
                statusNoticeTimer = undefined;
                if (statusNotice === text) statusNotice = '';
            }, autoClearMs);
        }
    }
    let needsModelConfig = $state(false);
    type FailedPromptRecord = {
        text: string;
        attachments: V2Attachment[];
        experts: V2Expert[];
        uiAction?: V2UiActionPayload;
    };
    let lastFailedPrompt = $state<FailedPromptRecord | null>(null);
    let generation = $state(0);
    let streamController: AbortController | null = null;
    let transcriptEl = $state<HTMLDivElement>();
    let composerEl = $state<HTMLTextAreaElement>();
    let fileInputEl = $state<HTMLInputElement>();
    let expertPopupEl = $state<HTMLDivElement>();
    let expertToggleBtnEl = $state<HTMLButtonElement>();

    // Smart scroll anchor
    let isPinnedToBottom = $state(true);

    // Model, external agent runtime, 3-tier permission profile, and reasoning effort
    let modelChoices = $state<V2ModelChoice[]>([]);
    let hostNeedsModel = $state(false);
    let selectedModelId = $state('');
    let externalBackends = $state<V2ExecutionBackendUsageItem[]>([]);
    const initialWebPrefs = readWebPreferences();
    const initialExternalDefault = initialWebPrefs.defaultExecutionBackend !== 'nola'
        ? initialWebPrefs.externalAgentDefaults?.[initialWebPrefs.defaultExecutionBackend]
        : undefined;
    let selectedExecutionBackend = $state<string>(initialWebPrefs.defaultExecutionBackend);
    let selectedExternalModelId = $state(initialExternalDefault?.modelId ?? '');
    let defaultPermissionProfile = $state<V2PermissionProfile>('workspace_auto');
    let newChatPermissionTouched = $state(false);
    let permissionProfile = $state<V2PermissionProfile>('workspace_auto');
    let permissionSaving = $state(false);
    let hasPerConversationReasoningOverride = $state(false);
    let reasoningEffort = $state<V2ReasoningEffort>(
        initialExternalDefault?.reasoningEffort
            ? normalizeV2ReasoningEffort(initialExternalDefault.reasoningEffort)
            : initialWebPrefs.defaultReasoningEffort,
    );
    const availableReasoningEfforts = $derived.by((): V2ReasoningEffort[] => {
        const validEfforts = new Set<V2ReasoningEffort>(['none', 'low', 'medium', 'high', 'xhigh', 'max']);
        let raw: string[];
        if (selectedExecutionBackend !== 'nola') {
            const backend = externalBackends.find(b => b.id === selectedExecutionBackend);
            if (!backend) return [];
            const model = selectedExternalModelId
                ? backend.models?.find(m => m.id === selectedExternalModelId)
                : backend.models?.find(m => m.is_default) ?? backend.models?.[0];
            raw = model?.reasoning_efforts ?? [];
        } else {
            if (!selectedModelId) return [];
            raw = modelChoices.find(m => m.id === selectedModelId)?.efforts ?? [];
        }
        const filtered = raw
            .map(v => normalizeV2ReasoningEffort(v))
            .filter(v => validEfforts.has(v));
        return filtered.length ? ['automatic', ...Array.from(new Set(filtered))] : [];
    });
    let toolbarEl = $state<HTMLDivElement>();
    let toolbarHasOverflowRight = $state(false);
    let workspaceDialogEl = $state<HTMLDialogElement>();

    function updateToolbarOverflow() {
        const el = toolbarEl;
        if (!el) {
            toolbarHasOverflowRight = false;
            return;
        }
        toolbarHasOverflowRight = el.scrollWidth - el.clientWidth - el.scrollLeft > 4;
    }

    $effect(() => {
        const el = toolbarEl;
        modelChoices.length;
        activeWorkspaceDisplay;
        viewportWidth;
        if (!el) return;
        updateToolbarOverflow();
        if (typeof ResizeObserver === 'undefined') return;
        const ro = new ResizeObserver(() => updateToolbarOverflow());
        ro.observe(el);
        return () => ro.disconnect();
    });

    // Interactive prompts (FIFO queues) & submitting locks
    let pendingPermissions = $state<V2PermissionPrompt[]>([]);
    let permissionSubmitting = $state(false);
    let pendingQuestions = $state<V2UserQuestion[]>([]);
    let questionSubmitting = $state(false);
    let questionAnswerDraft = $state('');

    function clearPendingInteractions() {
        pendingPermissions = [];
        permissionSubmitting = false;
        pendingQuestions = [];
        questionSubmitting = false;
        questionAnswerDraft = '';
    }
    function enqueueQuestion(q: V2UserQuestion) {
        const wasEmpty = pendingQuestions.length === 0;
        pendingQuestions = enqueueByRequestId(pendingQuestions, q);
        if (wasEmpty) questionAnswerDraft = '';
    }

    // Inline Edit & Resend confirmation
    let confirmEditIndex = $state<number | null>(null);
    let nextStagedAttachmentId = 0;
    const stagedAttachmentKeys = new WeakMap<V2Attachment, number>();
    function stagedAttachmentKey(att: V2Attachment): number {
        let id = stagedAttachmentKeys.get(att);
        if (id === undefined) stagedAttachmentKeys.set(att, (id = ++nextStagedAttachmentId));
        return id;
    }

    // Per-message cancellable 1800ms copy feedback
    let copiedMessageIds = $state<Record<string, boolean>>({});
    const copyTimers = new Map<string, ReturnType<typeof setTimeout>>();

    // @ Expert mention picker & Rooms
    let availableExperts = $state<V2Expert[]>([]);
    let availableRooms = $state<V2AgentRoom[]>([]);
    let attachedRoom = $state<V2AgentRoom | null>(null);
    let hostId = $state('local');
    const isLoopbackBrowserHost =
        typeof window !== 'undefined' &&
        (window.location.hostname === '127.0.0.1' ||
            window.location.hostname === 'localhost' ||
            window.location.hostname === '::1' ||
            window.location.hostname === '[::1]' ||
            window.location.hostname.endsWith('.localhost'));
    const isRemoteHost = $derived(
        !isLoopbackBrowserHost && Boolean(hostId && hostId !== 'local' && !hostId.startsWith('local:')),
    );
    let expertManagerOpen = $state(false);
    let expertColorVersion = $state(0);
    let expertsLoading = $state(false);
    let expertsLoaded = $state(false);
    let expertDirectoryFailed = $state(false);
    let expertPickerOpen = $state(false);
    let expertQuery = $state('');
    let expertTriggerRange = $state<{ start: number; end: number } | null>(null);
    let expertHighlightIdx = $state(0);
    let selectedExperts = $state<V2Expert[]>([]);

    // Conversation-scoped Toolset Selector
    interface ChatToolsetOption {
        id: string;
        name: string;
        description: string;
        builtin_preset?: boolean;
        read_only_only: boolean;
        activation_mode: string;
        enabled: boolean;
    }
    function localizedChatToolset(ts: ChatToolsetOption, field: 'name' | 'desc'): string {
        const fallback = field === 'name' ? ts.name : ts.description;
        if (!ts.builtin_preset) return fallback;
        const key = `customTools.${ts.id}_${field}`;
        const val = t($locale, key);
        return val !== key ? val : fallback;
    }
    let availableToolsets = $state<ChatToolsetOption[]>([]);
    let toolsetsLoaded = $state(false);
    let accessOpen = $state(false);
    let setsExpanded = $state(false);
    let accessButton = $state<HTMLButtonElement>();
    let accessPanel = $state<HTMLDivElement>();
    const accessLabel = $derived(selectedExecutionBackend !== 'nola' ? t($locale, 'customTools.chatToolsetsLabel')
        : permissionProfile === 'allow_all' ? t($locale, 'chatSession.allowAll')
        : permissionProfile === 'cautious' ? t($locale, 'chatSession.cautious')
        : t($locale, 'chatSession.workspaceAuto'));
    let activeToolsetIds = $state<string[]>([]);
    let toolsetSaving = $state(false);
    const expertSetIds = $derived([...new Set(selectedExperts.flatMap(expert =>
        Array.isArray(expert.defaults?.toolsetIds) ? expert.defaults.toolsetIds.map(String) : []))]);
    const selectedSetNames = $derived(activeToolsetIds.map(id => {
        const set = availableToolsets.find(s => s.id === id);
        return set ? localizedChatToolset(set, 'name') : t($locale, 'customTools.unavailable');
    }));
    const toolsetSummary = $derived(selectedSetNames.join(' · ') || t($locale, 'customTools.defaultSet'));
    const accessSummary = $derived([accessLabel, toolsetSummary].join(' · '));
    const hasReadOnlySet = $derived(availableToolsets.some(s => s.read_only_only && activeToolsetIds.includes(s.id)));

    // Plan Mode
    let conversationPlan = $state<V2ConversationPlan>({ enabled: false, status: 'idle', steps: [] });
    let planBusy = $state(false);

    // Host identity, status & Workspace Directory visibility / picker
    let hostDisplayName = $state('');
    let hostOnline = $state(false);
    const isUnauthorizedError = $derived(/\b(unauthorized|401|403|forbidden)\b/i.test(error));
    let hostWorkspacePath = $state('');
    let conversationWorkspacePath = $state('');
    let hostWorkspaceIsScratch = $state(false);
    let workspacePickerOpen = $state(false);
    let workspaceListing = $state<V2WorkspaceDirectoryListing | null>(null);
    let workspacePickerLoading = $state(false);
    let workspacePickerError = $state('');
    let workspaceSaving = $state(false);

    // Slash command autocomplete popup (Core-converged CLI-style commands)
    let slashCatalog = $state<readonly SlashCommandItem[]>(SLASH_COMMANDS);
    let slashCommandResult = $state<{ title: string; output: string } | null>(null);
    let slashPickerOpen = $state(false);
    let slashQuery = $state('');
    let slashHighlightIdx = $state(0);
    let slashPopupEl = $state<HTMLDivElement>();
    const filteredSlashCommands = $derived(filterSlashCommands(slashQuery, slashCatalog));

    $effect(() => {
        const currentLocale = $locale;
        let cancelled = false;
        void fetchCoreSlashCommands(currentLocale)
            .then(items => {
                if (!cancelled && items.length > 0) slashCatalog = items;
            })
            .catch(() => {});
        return () => {
            cancelled = true;
        };
    });
    const composerPlaceholder = $derived(
        isRemoteHost && hostDisplayName
            ? t($locale, 'chatPage.placeholderHost', { host: hostDisplayName })
            : t($locale, 'chatPage.placeholderHost', { host: 'Nola' }),
    );

    const activeWorkspaceFullPath = $derived(conversationWorkspacePath || hostWorkspacePath);
    const activeWorkspaceDisplay = $derived.by(() => {
        const path = activeWorkspaceFullPath;
        if (!path) return '';
        const normalized = path.replace(/[\\/]+$/, '');
        const parts = normalized.split(/[\\/]/).filter(Boolean);
        return parts.length ? parts[parts.length - 1] : path;
    });

    async function refreshHostIdentity() {
        try {
            const res = await api<Record<string, unknown> & {
                default_chat_model_resolution?: { status: string };
            }>('/api/agent/settings');
            hostNeedsModel = res.default_chat_model_resolution?.status === 'no_automatic_candidate';
            hostOnline = true;
            const identity = res.host_identity && typeof res.host_identity === 'object'
                ? (res.host_identity as Record<string, unknown>)
                : null;
            const name =
                (typeof identity?.display_name === 'string' && identity.display_name.trim()) ||
                (typeof identity?.name === 'string' && identity.name.trim()) ||
                '';
            if (name) hostDisplayName = name;
            if (typeof res.default_workspace_dir === 'string' && res.default_workspace_dir.trim()) {
                hostWorkspacePath = res.default_workspace_dir.trim();
            }
            if (typeof res.is_scratch_workspace === 'boolean') {
                hostWorkspaceIsScratch = res.is_scratch_workspace;
            }
            const rawProfile = res.permission_profile ?? res.permissionProfile;
            if (typeof rawProfile === 'string') {
                const normalized = normalizeV2PermissionProfile(rawProfile);
                defaultPermissionProfile = normalized;
                if (!active && !newChatPermissionTouched) {
                    permissionProfile = normalized;
                }
            }
        } catch {
            hostOnline = false;
        }
    }

    async function refreshHostWorkspaceMetadata(path?: string | null) {
        workspacePickerLoading = true;
        workspacePickerError = '';
        try {
            const listing = await listV2WorkspaceDirectories(path);
            workspaceListing = listing;
            if (!hostWorkspacePath && listing.defaultWorkspaceDir) {
                hostWorkspacePath = listing.defaultWorkspaceDir;
                hostWorkspaceIsScratch = listing.isScratchWorkspace;
            }
        } catch (err) {
            workspacePickerError = formatDisplayError(errorMessage(err));
        } finally {
            workspacePickerLoading = false;
        }
    }

    function openWorkspacePicker() {
        workspacePickerOpen = true;
        const initialPath = activeWorkspaceFullPath || null;
        void refreshHostWorkspaceMetadata(initialPath);
    }

    function closeWorkspacePicker() {
        workspacePickerOpen = false;
        workspacePickerError = '';
    }

    $effect(() => {
        const dlg = workspaceDialogEl;
        if (!dlg) return;
        if (workspacePickerOpen && !dlg.open) {
            dlg.showModal();
        } else if (!workspacePickerOpen && dlg.open) {
            dlg.close();
        }
    });

    async function selectConversationWorkspace(targetPath: string) {
        const targetConvId = active?.conversationId ?? null;
        if (!targetConvId) {
            conversationWorkspacePath = targetPath === 'default' ? '' : targetPath;
            hostWorkspaceIsScratch = targetPath === 'default' ? (workspaceListing?.isScratchWorkspace ?? hostWorkspaceIsScratch) : false;
            closeWorkspacePicker();
            return;
        }
        workspaceSaving = true;
        workspacePickerError = '';
        try {
            const updated = await updateV2ConversationWorkspace(targetConvId, targetPath);
            if (active?.conversationId === targetConvId) {
                conversationWorkspacePath = updated.workspaceRoot;
                active = { ...active, workspaceRoot: updated.workspaceRoot || undefined };
                hostWorkspaceIsScratch = updated.isScratchWorkspace;
                closeWorkspacePicker();
            }
        } catch (err) {
            if (active?.conversationId === targetConvId) {
                workspacePickerError = formatDisplayError(errorMessage(err));
            }
        } finally {
            workspaceSaving = false;
        }
    }

    const inspectorOverlay = $derived(inspectorUsesOverlay(viewportWidth));
    const panelLayout = $derived(visiblePanelWidths(viewportWidth, $workspaceWidths, true));
    const showPlanBanner = $derived(
        conversationPlan.status === 'awaiting_approval' ||
            conversationPlan.status === 'proposed' ||
            conversationPlan.status === 'pending' ||
            (conversationPlan.enabled &&
                conversationPlan.status === 'draft' &&
                (Boolean(conversationPlan.markdown) || conversationPlan.steps.length > 0)),
    );

    const filteredExperts = $derived.by(() => {
        const q = expertQuery.trim().toLowerCase();
        const selectedIds = new Set(selectedExperts.map(e => e.id));
        return availableExperts.filter(exp => {
            if (exp.enabled === false || exp.subagentCallable === false || selectedIds.has(exp.id)) return false;
            if (!q) return true;
            return (
                exp.name.toLowerCase().includes(q) ||
                exp.id.toLowerCase().includes(q) ||
                (exp.description ?? '').toLowerCase().includes(q)
            );
        });
    });

    const pendingPermission = $derived(pendingPermissions[0] ?? null);
    const pendingQuestion = $derived(pendingQuestions[0] ?? null);
    const permissionSummary = $derived(pendingPermission ? formatPermissionSummary(pendingPermission) : null);

    const formattedError = $derived(error ? formatDisplayError(error) : '');
    const lastUserMessageIndex = $derived.by(() => {
        for (let i = messages.length - 1; i >= 0; i--) {
            if (messages[i].role === 'user') return i;
        }
        return -1;
    });
    const canRetryError = $derived(
        !streaming && !sending && (lastFailedPrompt !== null || lastUserMessageIndex >= 0),
    );

    let contentTabs = $state<ConversationContentTabs>(emptyContentTabs());
    const tabViewports = new Map<string, { top: number }>();
    const selectedContentTab = $derived(contentTabs.items.find(item => item.key === contentTabs.selected));
    const managementContentSelected = $derived(selectedContentTab?.kind === 'page');
    const isConversationTabActive = $derived(contentTabs.selected === conversationTabKey);
    const activeTabTitle = $derived(displayConversationTitle(active?.title, t($locale, 'shell.conversations.new')));
    const ownerKey = $derived(active?.conversationId ?? 'workspace');

    function currentDraftKey(conv: ChatConversation | null = active): string {
        return conv?.conversationId ?? NEW_DRAFT_KEY;
    }

    const NEW_DRAFT_STORAGE_KEY = 'nola:pending-draft:' + NEW_DRAFT_KEY;
    const draftSyncTimers = new Map<string, { timer: ReturnType<typeof setTimeout>; flush: (keepalive?: boolean) => void }>();
    let newDraftTimer: { timer: ReturnType<typeof setTimeout>; flush: () => void } | null = null;
    const draftWrites = new Map<string, Promise<void>>();
    const draftSyncedMetaSigs = new Map<string, { attSig: string; expSig: string }>();
    const draftWriteControllers = new Map<string, AbortController>();

    function readNewDraft(): ConversationDraftState | null {
        let raw: string | null = null;
        try { raw = sessionStorage.getItem(NEW_DRAFT_STORAGE_KEY); } catch { return null; }
        if (raw === null) return null;
        if (raw.startsWith('nola-draft-v2:')) {
            try {
                const value = JSON.parse(raw.slice('nola-draft-v2:'.length));
                if (typeof value.text === 'string' && Array.isArray(value.attachments) && Array.isArray(value.experts)) {
                    return {
                        text: value.text,
                        attachments: value.attachments,
                        experts: value.experts,
                        updatedAtMs: typeof value.updatedAtMs === 'number' && Number.isFinite(value.updatedAtMs) ? value.updatedAtMs : undefined,
                    };
                }
            } catch { /* Preserve an older plaintext draft with the same prefix. */ }
        }
        return { text: raw, attachments: [], experts: [] };
    }

    function writeNewDraft(serialized: string | null) {
        try {
            if (serialized === null) sessionStorage.removeItem(NEW_DRAFT_STORAGE_KEY);
            else sessionStorage.setItem(NEW_DRAFT_STORAGE_KEY, serialized);
        } catch {
            if (serialized !== null) error = t($locale, 'chatDraft.storageFull');
        }
    }

    function cancelNewDraftTimer() {
        if (!newDraftTimer) return;
        clearTimeout(newDraftTimer.timer);
        newDraftTimer = null;
    }

    function cancelDraftSyncTimer(key: string) {
        const pending = draftSyncTimers.get(key);
        if (!pending) return;
        clearTimeout(pending.timer);
        draftSyncTimers.delete(key);
    }

    function cancelDraftWrites(key: string) {
        if (key === NEW_DRAFT_KEY) {
            cancelNewDraftTimer();
            return;
        }
        cancelDraftSyncTimer(key);
        draftWriteControllers.get(key)?.abort();
        draftWriteControllers.delete(key);
        draftWrites.delete(key);
    }

    function flushAllDraftSyncTimers(keepalive = false) {
        if (newDraftTimer) {
            const pending = newDraftTimer;
            clearTimeout(pending.timer);
            newDraftTimer = null;
            pending.flush();
        }
        for (const [key, pending] of draftSyncTimers.entries()) {
            clearTimeout(pending.timer);
            draftSyncTimers.delete(key);
            pending.flush(keepalive);
        }
    }

    function persistDraftToRuntime(key: string, text: string, immediate = false) {
        if (!key) return;
        const staged = conversationDrafts.get(key);
        const draft_attachments = [...(staged?.attachments ?? [])];
        const draft_experts = (staged?.experts ?? []).map(({ id, name, revision }) => ({ id, name, revision }));
        const updatedAtMs = Date.now();
        if (staged) staged.updatedAtMs = updatedAtMs;

        // Unsaved brand-new draft (before a conversation ID exists) uses sessionStorage fallback.
        if (key === NEW_DRAFT_KEY) {
            cancelNewDraftTimer();
            const flushStage = () => {
                const lightAttachments = draft_attachments.map(att =>
                    att.dataUrl && att.dataUrl.length > 65536
                        ? { name: att.name, mimeType: att.mimeType, ...(att.text !== undefined ? { text: att.text } : {}) }
                        : att,
                );
                writeNewDraft('nola-draft-v2:' + JSON.stringify({ text, attachments: lightAttachments, experts: draft_experts, updatedAtMs }));
            };
            if (immediate) {
                flushStage();
            } else {
                const timer = setTimeout(() => { newDraftTimer = null; flushStage(); }, 200);
                newDraftTimer = { timer, flush: flushStage };
            }
            return;
        }

        // Saved conversations persist drafts directly to Rust ConversationControlState.
        cancelDraftSyncTimer(key);
        const push = (keepalive = false) => {
            let controller = draftWriteControllers.get(key);
            if (!controller || controller.signal.aborted) {
                controller = new AbortController();
                draftWriteControllers.set(key, controller);
            }
            const signal = controller.signal;
            const save = async () => {
                if (signal.aborted) return;
                try {
                    const attSig = draft_attachments.map(a => `${a.name}:${a.mimeType}:${a.dataUrl?.length ?? 0}`).join('|');
                    const expSig = draft_experts.map(e => e.id).join('|');
                    const prevMeta = draftSyncedMetaSigs.get(key);
                    const patch: {
                        draft_text: string;
                        draft_attachments?: V2Attachment[];
                        draft_experts?: V2Expert[];
                    } = { draft_text: text };
                    if (!prevMeta || prevMeta.attSig !== attSig) patch.draft_attachments = draft_attachments;
                    if (!prevMeta || prevMeta.expSig !== expSig) patch.draft_experts = draft_experts;
                    const snap = await patchV2ConversationRuntimeState(key, patch, signal, keepalive);
                    if (signal.aborted) return;
                    draftSyncedMetaSigs.set(key, { attSig, expSig });
                    const entry = conversationDrafts.get(key);
                    if (entry && snap.control?.updated_at_ms) entry.updatedAtMs = snap.control.updated_at_ms;
                } catch (cause) {
                    if (signal.aborted || isAbortError(cause)) return;
                    if (currentDraftKey() === key) error = errorMessage(cause);
                }
            };
            const write = (draftWrites.get(key) ?? Promise.resolve()).then(save);
            draftWrites.set(key, write);
            void write.finally(() => {
                if (draftWrites.get(key) === write) {
                    draftWrites.delete(key);
                    if (draftWriteControllers.get(key) === controller) draftWriteControllers.delete(key);
                }
            });
        };
        if (immediate) {
            push();
        } else {
            const timer = setTimeout(() => { draftSyncTimers.delete(key); push(); }, 350);
            draftSyncTimers.set(key, { timer, flush: push });
        }
    }

    function saveDraftForKey(
        key: string,
        text: string = draft,
        nextAttachments: V2Attachment[] = attachments,
        nextExperts: V2Expert[] = selectedExperts,
        immediateSync = false,
    ) {
        conversationDrafts.set(key, text || nextAttachments.length > 0 || nextExperts.length > 0
            ? { text, attachments: [...nextAttachments], experts: [...nextExperts] }
            : { text: '', attachments: [], experts: [] });
        persistDraftToRuntime(key, text, immediateSync);
    }

    function restoreDraftForKey(key: string) {
        const saved = conversationDrafts.get(key) ?? (key === NEW_DRAFT_KEY ? readNewDraft() : null);
        draft = saved?.text ?? '';
        attachments = saved ? [...saved.attachments] : [];
        selectedExperts = saved ? [...saved.experts] : [];
    }

    function restoreRuntimeDraft(key: string, control: V2ConversationRuntimeSnapshot['control']) {
        draft = control.draft_text;
        attachments = [...control.draft_attachments];
        selectedExperts = [...(control.draft_experts ?? [])];
        conversationDrafts.set(key, {
            text: draft,
            attachments,
            experts: selectedExperts,
            updatedAtMs: control.updated_at_ms ?? 0,
        });
    }

    async function renameConversation(id: string, nextTitle: string): Promise<string | undefined> {
        const expectedRevision = active?.conversationId === id ? active.revision : 0;
        let body: { title: string; expectedRevision: number };
        try {
            body = conversationTitleRequest(nextTitle, expectedRevision);
        } catch {
            const msg = t($locale, 'chatConversations.invalidTitle');
            pushToast(msg, 'error');
            return msg;
        }
        try {
            const result = await api<Record<string, unknown>>(conversationUrl(id), {
                method: 'PATCH',
                body: JSON.stringify(body),
            });
            const updated = parseChatConversation(result);
            if (updated.conversationId !== id) {
                throw new Error('Conversation id mismatch');
            }
            if (active?.conversationId === id) {
                active = updated;
            }
            void conversationManager?.refresh();
            return undefined;
        } catch (cause) {
            const msg = t($locale, conversationErrorKey(cause, 'write'));
            pushToast(msg, 'error');
            return msg;
        }
    }

    const supportsFieldSizing =
        typeof CSS !== 'undefined' && typeof CSS.supports === 'function' && CSS.supports('field-sizing', 'content');
    let lastComposerHeight = 0;
    let lastComposerLineCount = 1;
    let lastComposerLenBucket = 0;
    let composerResizeRaf = 0;
    $effect(() => {
        if (supportsFieldSizing) return;
        const value = draft;
        const el = composerEl;
        if (!el) return;
        const minHeight = composerHeightFor(0);
        const lineCount = value ? value.split('\n').length : 1;
        const lenBucket = Math.floor(value.length / 28);
        const isShortSingleLine = lineCount === 1 && value.length < 40;
        if (
            isShortSingleLine &&
            lastComposerLineCount === 1 &&
            lastComposerHeight === minHeight
        ) {
            lastComposerLenBucket = lenBucket;
            return;
        }
        if (
            lineCount === lastComposerLineCount &&
            lenBucket === lastComposerLenBucket &&
            lastComposerHeight > 0 &&
            value.length > 0
        ) {
            return;
        }
        lastComposerLineCount = lineCount;
        lastComposerLenBucket = lenBucket;
        if (composerResizeRaf) cancelAnimationFrame(composerResizeRaf);
        composerResizeRaf = requestAnimationFrame(() => {
            composerResizeRaf = 0;
            if (!el.isConnected) return;
            el.style.height = 'auto';
            const nextHeight = composerHeightFor(el.scrollHeight);
            el.style.height = `${nextHeight}px`;
            lastComposerHeight = nextHeight;
        });
        return () => {
            if (composerResizeRaf) {
                cancelAnimationFrame(composerResizeRaf);
                composerResizeRaf = 0;
            }
        };
    });

    function handleDraftInput(event: Event & { currentTarget: HTMLTextAreaElement }) {
        draft = event.currentTarget.value;
        saveDraftForKey(currentDraftKey());
        detectSlashCommandTrigger();
        detectExpertMentionTrigger();
    }

    function viewportFor(key: string): { top: number } {
        let entry = tabViewports.get(key);
        if (!entry) {
            entry = { top: 0 };
            tabViewports.set(key, entry);
        }
        return entry;
    }

    function syncUrl(conversationId: string | null, contentPath?: string | null) {
        if (typeof window === 'undefined') return;
        const url = new URL(window.location.href);
        if (conversationId) url.searchParams.set('conversation', conversationId);
        else url.searchParams.delete('conversation');
        if (contentPath !== undefined) {
            if (contentPath) url.searchParams.set('content', contentPath);
            else url.searchParams.delete('content');
        }
        window.history.replaceState(window.history.state, '', url);
    }

    // The keyed message survives a prepend. Measure it relative to the
    // viewport so changes below it (or native scroll anchoring) cost no jump.
    let historyAnchor: { row: HTMLElement; top: number; scrollTop: number } | null = null;

    function captureHistoryAnchor(viewport: HTMLElement) {
        const bounds = viewport.getBoundingClientRect();
        for (const row of viewport.querySelectorAll<HTMLElement>('.messages-list > .message')) {
            const rect = row.getBoundingClientRect();
            if (rect.bottom <= bounds.top) continue;
            if (rect.top >= bounds.bottom) break;
            return { row, top: rect.top - bounds.top, scrollTop: viewport.scrollTop };
        }
        return null;
    }

    let expectedProgrammaticTop: number | null = null;
    let followLockUntil = 0;
    let lastObservedScrollHeight = 0;
    let lastObservedClientHeight = 0;

    function recordViewportMetrics(top: number, scrollHeight: number, clientHeight: number) {
        lastScrollTop = top;
        lastObservedScrollHeight = scrollHeight;
        lastObservedClientHeight = clientHeight;
    }

    function syncViewportMetrics(viewport: HTMLElement) {
        recordViewportMetrics(viewport.scrollTop, viewport.scrollHeight, viewport.clientHeight);
    }

    function setProgrammaticScrollTop(
        viewport: HTMLElement,
        nextTop: number,
        scrollHeight?: number,
        clientHeight?: number,
    ) {
        const clampedTop =
            scrollHeight !== undefined && clientHeight !== undefined
                ? Math.max(0, Math.min(nextTop, Math.max(0, scrollHeight - clientHeight)))
                : Math.max(0, nextTop);
        expectedProgrammaticTop = clampedTop;
        viewport.scrollTop = clampedTop;
        if (scrollHeight !== undefined && clientHeight !== undefined) {
            recordViewportMetrics(clampedTop, scrollHeight, clientHeight);
        } else {
            lastScrollTop = clampedTop;
        }
    }

    function restoreHistoryAnchor(viewport: HTMLElement) {
        const anchor = historyAnchor;
        if (!anchor) return;
        const clientHeight = viewport.clientHeight;
        if (!viewport.contains(anchor.row) || !clientHeight) {
            historyAnchor = null;
            return;
        }
        const currentTop = viewport.scrollTop;
        const scrollHeight = viewport.scrollHeight;
        const delta = anchor.row.getBoundingClientRect().top - viewport.getBoundingClientRect().top - anchor.top;
        if (Math.abs(delta) > 0.5) {
            const nextTop = Math.max(0, Math.min(currentTop + delta, Math.max(0, scrollHeight - clientHeight)));
            setProgrammaticScrollTop(viewport, nextTop, scrollHeight, clientHeight);
            anchor.scrollTop = nextTop;
        } else {
            recordViewportMetrics(currentTop, scrollHeight, clientHeight);
            anchor.scrollTop = currentTop;
        }
    }

    // Both delayed content (images, code, tools) and the composer can resize
    // after the final stream event. Only follow while the reader is at the end.
    function observeTranscriptLayout(list: HTMLDivElement) {
        const viewport = list.parentElement;
        if (!viewport || typeof ResizeObserver === 'undefined') return;
        syncViewportMetrics(viewport);
        let resizeRafId = 0;
        const observer = new ResizeObserver(() => {
            if (resizeRafId) return;
            resizeRafId = requestAnimationFrame(() => {
                resizeRafId = 0;
                if (viewport !== transcriptEl || !list.isConnected) return;
                const scrollHeight = viewport.scrollHeight;
                const clientHeight = viewport.clientHeight;
                const currentTop = viewport.scrollTop;
                if (isPinnedToBottom) {
                    const maxTop = Math.max(0, scrollHeight - clientHeight);
                    if (Math.abs(currentTop - maxTop) > 1) {
                        setProgrammaticScrollTop(viewport, maxTop, scrollHeight, clientHeight);
                    } else {
                        recordViewportMetrics(currentTop, scrollHeight, clientHeight);
                    }
                } else if (historyAnchor && Math.abs(currentTop - historyAnchor.scrollTop) <= 1) {
                    restoreHistoryAnchor(viewport);
                } else {
                    recordViewportMetrics(currentTop, scrollHeight, clientHeight);
                }
            });
        });
        observer.observe(viewport);
        observer.observe(list);
        return {
            destroy: () => {
                if (resizeRafId) cancelAnimationFrame(resizeRafId);
                observer.disconnect();
            },
        };
    }

    let scrollRafId = 0;
    let scrollMetricsRafId = 0;
    let pendingForceScroll = false;
    let lastScrollTop = 0;
    let lastTouchY: number | null = null;
    let cachedSendShortcut = $state(readWebPreferences().sendShortcut);

    function cancelPendingScroll() {
        if (scrollRafId) {
            cancelAnimationFrame(scrollRafId);
            scrollRafId = 0;
        }
        pendingForceScroll = false;
    }

    function disengageFollowForUserScroll() {
        historyAnchor = null;
        followLockUntil = 0;
        expectedProgrammaticTop = null;
        isPinnedToBottom = false;
        cancelPendingScroll();
    }

    function processTranscriptScroll() {
        scrollMetricsRafId = 0;
        if (!transcriptEl) return;
        const now = performance.now();
        const top = transcriptEl.scrollTop;
        const scrollHeight = transcriptEl.scrollHeight;
        const clientHeight = transcriptEl.clientHeight;
        const layoutChanged =
            Math.abs(scrollHeight - lastObservedScrollHeight) > 0.5
            || Math.abs(clientHeight - lastObservedClientHeight) > 0.5;

        if (expectedProgrammaticTop !== null) {
            const matched = Math.abs(top - expectedProgrammaticTop) <= 2;
            expectedProgrammaticTop = null;
            if (matched) {
                recordViewportMetrics(top, scrollHeight, clientHeight);
                return;
            }
        }
        if (pendingForceScroll) {
            recordViewportMetrics(top, scrollHeight, clientHeight);
            return;
        }
        if (historyAnchor && Math.abs(top - historyAnchor.scrollTop) > 1) historyAnchor = null;
        const distanceFromBottom = Math.max(0, scrollHeight - top - clientHeight);
        if (distanceFromBottom <= 8) {
            isPinnedToBottom = true;
        } else if (isPinnedToBottom) {
            // Explicit upward user scroll (scrollbar thumb drag, PageUp/ArrowUp) must disengage
            // follow immediately even if document height grew on the same frame during streaming.
            if (top < lastScrollTop - 1 && distanceFromBottom > 8 && scrollHeight >= lastObservedScrollHeight) {
                disengageFollowForUserScroll();
            } else if (layoutChanged || now < followLockUntil) {
                // Mirror macOS MacTranscriptScrollController: never mistake document growth/shrink
                // (reasoning auto-collapse, completion settle, canonical refresh) or follow-lock
                // window for an explicit upward scroll by the user.
                recordViewportMetrics(top, scrollHeight, clientHeight);
                void scrollToBottom(false);
                return;
            } else if (top < lastScrollTop - 1) {
                isPinnedToBottom = false;
                cancelPendingScroll();
            }
        }
        if (
            !isPinnedToBottom
            && top <= 96
            && historyCursor
            && !loading
            && !sending
            && !streaming
            && !historyRequest
        ) {
            void loadEarlierMessages();
        }
        recordViewportMetrics(top, scrollHeight, clientHeight);
    }

    function handleTranscriptScroll() {
        if (scrollMetricsRafId) return;
        scrollMetricsRafId = requestAnimationFrame(processTranscriptScroll);
    }

    function handleTranscriptWheel(event: WheelEvent) {
        historyAnchor = null;
        if (event.deltaY < 0 && lastScrollTop > 0) {
            disengageFollowForUserScroll();
        }
    }

    function handleTranscriptTouchStart(event: TouchEvent) {
        historyAnchor = null;
        lastTouchY = event.touches[0]?.clientY ?? null;
    }

    function handleTranscriptTouchMove(event: TouchEvent) {
        const y = event.touches[0]?.clientY;
        if (y === undefined) return;
        if (lastTouchY !== null && y > lastTouchY + 2 && lastScrollTop > 0) {
            disengageFollowForUserScroll();
        }
        lastTouchY = y;
    }

    function transcriptScrollListeners(node: HTMLElement) {
        node.addEventListener('scroll', handleTranscriptScroll, { passive: true });
        node.addEventListener('wheel', handleTranscriptWheel, { passive: true });
        node.addEventListener('touchstart', handleTranscriptTouchStart, { passive: true });
        node.addEventListener('touchmove', handleTranscriptTouchMove, { passive: true });
        return {
            destroy() {
                node.removeEventListener('scroll', handleTranscriptScroll);
                node.removeEventListener('wheel', handleTranscriptWheel);
                node.removeEventListener('touchstart', handleTranscriptTouchStart);
                node.removeEventListener('touchmove', handleTranscriptTouchMove);
                if (scrollMetricsRafId) {
                    cancelAnimationFrame(scrollMetricsRafId);
                    scrollMetricsRafId = 0;
                }
            },
        };
    }

    async function scrollToBottom(force = false) {
        if (!force && !isPinnedToBottom) return;
        if (force) {
            historyAnchor = null;
            isPinnedToBottom = true;
            pendingForceScroll = true;
            followLockUntil = performance.now() + 350;
            const owner = generation;
            await tick();
            if (owner !== generation || !pendingForceScroll) return;
        }
        if (scrollRafId) return;
        scrollRafId = requestAnimationFrame(() => {
            scrollRafId = 0;
            pendingForceScroll = false;
            if (!isPinnedToBottom || !transcriptEl) return;
            const scrollHeight = transcriptEl.scrollHeight;
            const clientHeight = transcriptEl.clientHeight;
            const currentTop = transcriptEl.scrollTop;
            const bottom = Math.max(0, scrollHeight - clientHeight);
            if (Math.abs(bottom - currentTop) > 1) {
                setProgrammaticScrollTop(transcriptEl, bottom, scrollHeight, clientHeight);
            } else {
                recordViewportMetrics(currentTop, scrollHeight, clientHeight);
            }
        });
    }

    /** Detaches only the browser SSE reader without cancelling the Host run. */
    function detachStream() {
        streamController?.abort();
        streamController = null;
        clearPendingInteractions();
        permissionSaving = false;
        streaming = false;
        cancellationNotice = null;
    }

    let cancellationNotice = $state<'chatPage.cancelPending' | 'chatPage.cancelStillStopping' | null>(null);
    const cancelling = $derived(cancellationNotice !== null);
    let observeRetry: ReturnType<typeof setTimeout> | undefined;
    let conversationLoadController: AbortController | null = null;
    const RECONNECT_BACKOFF_MS = [2000, 4000, 8000, 15000] as const;
    const MAX_RECONNECT_ATTEMPTS = 8;

    /** Explicit user Stop button: cancels the active Host run. Keep observing if cancellation takes >3s. */
    async function cancelActiveRun() {
        if (cancelling) return;
        const targetId = active?.conversationId ?? null;
        if (!targetId) {
            detachStream();
            return;
        }
        const serial = generation;
        cancellationNotice = 'chatPage.cancelPending';
        error = '';
        setStatusNotice('');
        let stillRunningAfterDeadline = false;
        try {
            await cancelV2Turn(targetId);
            // Wait briefly for the host run to release its active turn lock so an
            // immediate follow-up send does not collide with HTTP 409 conversation_busy.
            const settleDeadline = Date.now() + 3000;
            while (serial === generation && streaming && Date.now() < settleDeadline) {
                try {
                    const obs = await observeV2ConversationProgress(targetId);
                    if (!obs.active) {
                        if (serial !== generation) return;
                        detachStream();
                        setStatusNotice('');
                        await reloadActiveConversation(targetId, serial);
                        return;
                    }
                } catch (cause) {
                    if (serial === generation) error = errorMessage(cause);
                    return;
                }
                await new Promise(resolve => setTimeout(resolve, 100));
            }
            if (serial === generation && streaming) {
                stillRunningAfterDeadline = true;
                cancellationNotice = 'chatPage.cancelStillStopping';
                if (!streamController) {
                    queueObservation(targetId, serial, 0);
                }
            }
        } catch (cause) {
            const msg = errorMessage(cause);
            if (serial === generation) {
                error = msg;
                setStatusNotice('');
            }
            pushToast(msg, 'error');
        } finally {
            if (serial === generation && !stillRunningAfterDeadline) {
                cancellationNotice = null;
            }
        }
    }

    function fallbackModelId(choices: V2ModelChoice[]): string {
        return choices.find(model => model.selected)?.id ?? choices[0]?.id ?? '';
    }

    async function refreshModelChoices() {
        void getV2ExecutionBackendsUsage()
            .then(list => { externalBackends = list; })
            .catch(() => {});
        try {
            const list = await listV2ModelChoices();
            modelChoices = list;
            if (!active && !list.some(model => model.id === selectedModelId)) {
                selectedModelId = fallbackModelId(list);
            }
            if (list.length > 0) {
                needsModelConfig = false;
            }
        } catch {
            // Optional toolbar metadata.
        }
    }

    async function ensureExpertsLoaded(forceRefresh = false) {
        if (expertsLoading || (expertsLoaded && !forceRefresh)) return;
        expertsLoading = true;
        try {
            const dir = await fetchV2AgentRoomsDirectory();
            hostId = dir.hostId;
            availableExperts = dir.experts;
            availableRooms = dir.rooms;
            if (active) {
                attachedRoom = dir.rooms.find(r => r.sessionId === active?.conversationId) ?? attachedRoom;
            }
            expertsLoaded = true;
            expertDirectoryFailed = false;
        } catch {
            availableExperts = [];
            expertsLoaded = false;
            expertDirectoryFailed = true;
        } finally {
            expertsLoading = false;
        }
    }

    function resolveExpertAccent(expertId?: string, expertName?: string, explicitColor?: string) {
        void expertColorVersion;
        const key = expertId || expertName || 'expert';
        const color = expertBubbleColor(hostId, key, explicitColor);
        return {
            accent: expertAccentPalette[color],
            light: expertBubblePalette[color][0],
            dark: expertBubblePalette[color][1],
        };
    }

    async function handlePlanDecision(action: 'approve' | 'reject' | 'clear') {
        if (!active || planBusy) return;
        const convId = active.conversationId;
        planBusy = true;
        error = '';
        try {
            const updated = await updateV2ConversationPlan(convId, {
                action,
                ...(action === 'clear' ? { enabled: false } : {}),
            });
            if (active?.conversationId === convId) {
                conversationPlan = updated;
            }
        } catch (cause) {
            if (active?.conversationId === convId) error = errorMessage(cause);
        } finally {
            planBusy = false;
        }
    }

    function upsertUiSurface(list: UiSnapshot[] | undefined, surface: UiSnapshot): UiSnapshot[] {
        const existing = list ?? [];
        const nextKey = uiIdentityKey(surface.identity);
        const idx = existing.findIndex(s => uiIdentityKey(s.identity) === nextKey);
        return idx >= 0
            ? existing.map((s, i) => (i === idx ? surface : s))
            : [...existing, surface];
    }

    function findLastNonEmptyMessageContent(list: readonly V2Message[]): string {
        for (let i = list.length - 1; i >= 0; i--) {
            const content = list[i].content;
            if (content && content.trim()) return content;
        }
        return '';
    }
    function formatSidebarPreview(raw: string): string {
        if (!raw) return '';
        return raw
            .slice(0, 320)
            .replace(/```[\s\S]*?```/g, ' ')
            .replace(/```[\s\S]*$/g, ' ')
            .replace(/\[([^\]]+)\]\([^)]+\)/g, '$1')
            .replace(/[*_`#>~]+/g, '')
            .replace(/\s+/g, ' ')
            .trim()
            .slice(0, 160);
    }
    let frozenSidebarPreview = $state('');
    $effect(() => {
        if (!sidebarOpen) {
            frozenSidebarPreview = '';
        } else if (!streaming) {
            frozenSidebarPreview = formatSidebarPreview(findLastNonEmptyMessageContent(messages));
        }
    });
    const activeSidebarPreview = $derived.by(() => {
        if (!sidebarOpen) return '';
        if (streaming) return frozenSidebarPreview;
        return formatSidebarPreview(findLastNonEmptyMessageContent(messages));
    });

    function createLiveTurnStreamCallbacks(options: {
        convId: string;
        messageId: string;
        serial: number;
        dedupeSeeded?: boolean;
        breakTextAfterTool?: boolean;
        scrollOnToolAndInteraction?: boolean;
    }) {
        const {
            convId,
            messageId,
            serial,
            dedupeSeeded = false,
            breakTextAfterTool = false,
            scrollOnToolAndInteraction = false,
        } = options;
        let cachedTargetIdx = -1;
        const resolveTargetIndex = (): number => {
            if (cachedTargetIdx >= 0 && cachedTargetIdx < messages.length && messages[cachedTargetIdx]?.id === messageId) {
                return cachedTargetIdx;
            }
            cachedTargetIdx = messages.findIndex(m => m.id === messageId);
            return cachedTargetIdx;
        };
        const resolveTarget = (): V2Message | undefined => {
            const idx = resolveTargetIndex();
            return idx >= 0 ? messages[idx] : undefined;
        };
        const updateMessage = (fn: (m: V2Message) => V2Message) => {
            const idx = resolveTargetIndex();
            if (idx >= 0) messages[idx] = fn(messages[idx]);
        };
        const seededTarget = dedupeSeeded ? resolveTarget() : undefined;
        let seededLiveText = seededTarget?.content ?? '';
        let seededLiveReasoning = seededTarget?.reasoning ?? '';
        let committedTextLen = (seededTarget?.toolCalls?.length ?? 0) > 0 ? seededLiveText.length : 0;
        let committedReasoningLen = (seededTarget?.toolCalls?.length ?? 0) > 0 ? seededLiveReasoning.length : 0;
        let needsTextBreakAfterTool = false;
        let pendingTextDelta = '';
        let pendingReasoningDelta = '';
        let flushRaf = 0;
        let flushTimer = 0;

        const takePacedSlice = (buf: string, minChars: number, maxChars: number, divisor: number): [string, string] => {
            if (buf.length <= minChars) return [buf, ''];
            let cut = Math.max(minChars, Math.min(maxChars, Math.ceil(buf.length / divisor)));
            if (cut >= buf.length) return [buf, ''];
            // Prefer a nearby whitespace or CJK/ASCII punctuation boundary so phrases flow like macOS.
            const lookahead = Math.min(buf.length, cut + 8);
            for (let i = cut; i < lookahead; i++) {
                const ch = buf.charCodeAt(i);
                if (ch === 0x20 || ch === 0x0a || ch === 0x2c || ch === 0x2e || ch === 0x3b || ch === 0x3a
                    || ch === 0x3002 || ch === 0xff0c || ch === 0xff1b || ch === 0xff1a || ch === 0xff01 || ch === 0xff1f) {
                    cut = i + 1;
                    break;
                }
            }
            // Never split a UTF-16 surrogate pair (emoji / CJK Extension B+).
            const prev = buf.charCodeAt(cut - 1);
            if (prev >= 0xd800 && prev <= 0xdbff && cut < buf.length) cut += 1;
            return [buf.slice(0, cut), buf.slice(cut)];
        };

        const applyDeltas = (drainAll: boolean) => {
            if (flushRaf) {
                cancelAnimationFrame(flushRaf);
                flushRaf = 0;
            }
            if (flushTimer) {
                clearTimeout(flushTimer);
                flushTimer = 0;
            }
            if (!pendingTextDelta && !pendingReasoningDelta) return;
            const forceDrain = drainAll || (typeof document !== 'undefined' && document.hidden);
            let textChunk = '';
            let reasoningChunk = '';
            if (forceDrain) {
                textChunk = pendingTextDelta;
                reasoningChunk = pendingReasoningDelta;
                pendingTextDelta = '';
                pendingReasoningDelta = '';
            } else {
                if (pendingTextDelta) {
                    const [head, rest] = takePacedSlice(pendingTextDelta, 12, 28, 5);
                    textChunk = head;
                    pendingTextDelta = rest;
                }
                if (pendingReasoningDelta) {
                    const [head, rest] = takePacedSlice(pendingReasoningDelta, 18, 48, 4);
                    reasoningChunk = head;
                    pendingReasoningDelta = rest;
                }
            }
            if (serial !== generation) {
                pendingTextDelta = '';
                pendingReasoningDelta = '';
                return;
            }
            const target = resolveTarget();
            if (!target) return;
            if (textChunk) {
                let prefix = '';
                if (breakTextAfterTool && needsTextBreakAfterTool) {
                    needsTextBreakAfterTool = false;
                    if (target.content.trim().length > 0 && !target.content.endsWith('\n\n') && !textChunk.startsWith('\n')) {
                        prefix = target.content.endsWith('\n') ? '\n' : '\n\n';
                    }
                }
                target.content += prefix + textChunk;
            }
            if (reasoningChunk) {
                target.reasoning = (target.reasoning ?? '') + reasoningChunk;
            }
            if (typeof ResizeObserver === 'undefined') void scrollToBottom();
            if (!forceDrain && (pendingTextDelta || pendingReasoningDelta)) {
                scheduleFlush();
            }
        };
        const flushDeltas = () => applyDeltas(true);
        const flushFrame = () => applyDeltas(false);
        const scheduleFlush = () => {
            if (flushRaf || flushTimer) return;
            if (typeof document !== 'undefined' && document.hidden) {
                flushTimer = window.setTimeout(flushDeltas, 50);
            } else {
                flushRaf = requestAnimationFrame(flushFrame);
            }
        };

        const appendDelta = (kind: 'text' | 'reasoning', delta: string) => {
            if (serial !== generation || !delta) return;
            let chunk = delta;
            if (dedupeSeeded) {
                const deduped = deduplicateSeededDelta(kind === 'text' ? seededLiveText : seededLiveReasoning, delta);
                if (kind === 'text') seededLiveText = deduped.remainingSeeded;
                else seededLiveReasoning = deduped.remainingSeeded;
                if (!deduped.append) return;
                chunk = deduped.append;
            }
            if (kind === 'text') pendingTextDelta += chunk;
            else pendingReasoningDelta += chunk;
            scheduleFlush();
        };
        const syncCommittedLens = () => {
            const currentTarget = resolveTarget();
            committedTextLen = currentTarget?.content.length ?? committedTextLen;
            committedReasoningLen = (currentTarget?.reasoning ?? '').length;
        };

        const callbacks: Pick<
            V2StreamCallbacks,
            | 'onStreamReset' | 'onTextDelta' | 'onReasoningDelta' | 'onToolStarted' | 'onToolFinished'
            | 'onUiSurface' | 'onPermissionRequested' | 'onPermissionResolved' | 'onUserQuestion'
            | 'onUserQuestionResolved' | 'onDeviceToolRequest' | 'onStatusNotice' | 'onCompacted' | 'onExpertReply'
        > = {
            onStreamReset: () => {
                if (serial !== generation) return;
                if (flushRaf) { cancelAnimationFrame(flushRaf); flushRaf = 0; }
                pendingTextDelta = pendingReasoningDelta = seededLiveText = seededLiveReasoning = '';
                needsTextBreakAfterTool = breakTextAfterTool && committedTextLen > 0;
                updateMessage(m => ({
                    ...m,
                    content: m.content.slice(0, committedTextLen),
                    reasoning: (m.reasoning ?? '').slice(0, committedReasoningLen),
                }));
            },
            onTextDelta: delta => appendDelta('text', delta),
            onReasoningDelta: delta => appendDelta('reasoning', delta),
            onToolStarted: (callId, name, args) => {
                if (serial !== generation) return;
                flushDeltas();
                syncCommittedLens();
                if (breakTextAfterTool) needsTextBreakAfterTool = true;
                updateMessage(m => ({ ...m, toolCalls: mergeV2ToolCall(m.toolCalls ?? [], { callId, name, arguments: args, status: 'running' }) }));
                if (scrollOnToolAndInteraction) void scrollToBottom(false);
            },
            onToolFinished: (callId, name, ok, summary) => {
                if (serial !== generation) return;
                flushDeltas();
                syncCommittedLens();
                updateMessage(m => ({ ...m, toolCalls: mergeV2ToolCall(m.toolCalls ?? [], { callId, name, status: ok ? 'completed' : 'failed', summary }) }));
                if (ok && name === 'propose_agent_plan') {
                    void getV2ConversationPlan(convId)
                        .then(plan => { if (isCurrentConversation(convId, serial)) conversationPlan = plan; })
                        .catch(() => {});
                }
            },
            onUiSurface: snapshot => {
                if (serial !== generation) return;
                flushDeltas();
                updateMessage(m => ({ ...m, uiSurfaces: upsertUiSurface(m.uiSurfaces, snapshot) }));
                void scrollToBottom(false);
            },
            onPermissionRequested: prompt => {
                if (serial !== generation) return;
                flushDeltas();
                pendingPermissions = enqueueByRequestId(pendingPermissions, prompt);
                if (scrollOnToolAndInteraction) void scrollToBottom(false);
            },
            onPermissionResolved: requestId => {
                if (serial === generation) pendingPermissions = dequeueByRequestId(pendingPermissions, requestId);
            },
            onUserQuestion: question => {
                if (serial !== generation) return;
                flushDeltas();
                enqueueQuestion(question);
                if (scrollOnToolAndInteraction) void scrollToBottom(false);
            },
            onUserQuestionResolved: requestId => {
                if (serial !== generation) return;
                const wasCurrent = pendingQuestions[0]?.requestId === requestId;
                pendingQuestions = dequeueByRequestId(pendingQuestions, requestId);
                if (wasCurrent) questionAnswerDraft = '';
            },
            onDeviceToolRequest: request => {
                if (serial !== generation) return;
                flushDeltas();
                updateMessage(m => ({
                    ...m,
                    toolCalls: mergeV2ToolCall(m.toolCalls ?? [], { callId: request.requestId, name: request.toolName, arguments: request.arguments, status: 'running' }),
                }));
                if (scrollOnToolAndInteraction) void scrollToBottom(false);
            },
            onStatusNotice: notice => {
                if (serial === generation && notice.message) {
                    setStatusNotice(notice.message, notice.delayMs ? Math.max(notice.delayMs + 1000, 4000) : 5000);
                }
            },
            onCompacted: summary => {
                if (serial !== generation) return;
                if (summary) setStatusNotice(summary);
                const now = Date.now();
                updateMessage(m => ({
                    ...m,
                    toolCalls: mergeV2ToolCall(m.toolCalls ?? [], {
                        callId: `compacted-${now}-${(m.toolCalls?.length ?? 0)}`,
                        name: 'context.compacted',
                        status: 'completed',
                        summary: summary || t($locale, 'chatPage.compactionRecord'),
                        startedAtMs: now,
                        finishedAtMs: now,
                    }),
                }));
                if (scrollOnToolAndInteraction) void scrollToBottom(false);
            },
            onExpertReply: reply => {
                if (serial !== generation) return;
                flushDeltas();
                updateMessage(m => ({ ...m, expertReplies: [...(m.expertReplies ?? []), reply] }));
                void scrollToBottom(false);
            },
        };

        return {
            callbacks,
            updateMessage,
            flushDeltas,
            resetSeeded(text?: string, reasoning?: string) {
                if (text !== undefined) seededLiveText = text;
                if (reasoning !== undefined) seededLiveReasoning = reasoning;
            },
            consumeTextBreakAfterTool() {
                if (!needsTextBreakAfterTool) return false;
                needsTextBreakAfterTool = false;
                return true;
            },
        };
    }

    async function reconnectActiveTurn(convId: string, serial: number, attempt = 0) {
        try {
            const obs = await observeV2ConversationProgress(convId);
            if (!isCurrentConversation(convId, serial)) return;
            if (obs.pendingPermission) pendingPermissions = enqueueByRequestId(pendingPermissions, obs.pendingPermission);
            if (obs.pendingQuestion) enqueueQuestion(obs.pendingQuestion);
            if (!obs.active) {
                if (streaming || messages.some(m => m.streaming || m.toolCalls?.some(tc => tc.status === 'running'))) {
                    await reloadActiveConversation(convId, serial);
                    if (serial !== generation) return;
                }
                streaming = false;
                cancellationNotice = null;
                clearPendingInteractions();
                setStatusNotice('');
                return;
            }
            streaming = true;
            setStatusNotice(t($locale, 'chatInspector.reconnecting'));
            const assistantId = `obs-${Date.now()}`;
            const trailing = messages.length > 0 ? messages[messages.length - 1] : undefined;
            const hasTrailingAssistant = Boolean(
                trailing && trailing.role === 'assistant' && (trailing.streaming || !trailing.seq),
            );
            const targetId = hasTrailingAssistant && trailing ? trailing.id : assistantId;
            if (!hasTrailingAssistant) {
                messages = [
                    ...messages,
                    {
                        id: assistantId,
                        renderKey: assistantId,
                        role: 'assistant',
                        content: obs.text ?? '',
                        reasoning: obs.reasoning ?? '',
                        toolCalls: obs.toolCalls ?? [],
                        uiSurfaces: [],
                        expertReplies: [],
                        createdAtMs: Date.now(),
                    },
                ];
            }
            await scrollToBottom(true);
            if (serial !== generation) return;

            const controller = new AbortController();
            streamController = controller;
            const liveStream = createLiveTurnStreamCallbacks({
                convId,
                messageId: targetId,
                serial,
                dedupeSeeded: true,
            });

            try {
                await streamV2ConversationObserve(
                    convId,
                    {
                        onSnapshot: snap => {
                            if (serial !== generation) return;
                            liveStream.flushDeltas();
                            liveStream.resetSeeded(snap.text, snap.reasoning);
                            liveStream.updateMessage(m => ({
                                ...m,
                                content: snap.text !== undefined ? snap.text : m.content,
                                reasoning: snap.reasoning !== undefined ? snap.reasoning : m.reasoning,
                                toolCalls: snap.toolCalls?.length ? snap.toolCalls : m.toolCalls,
                            }));
                            if (snap.pendingPermission !== undefined) {
                                pendingPermissions = snap.pendingPermission
                                    ? enqueueByRequestId(pendingPermissions, snap.pendingPermission)
                                    : [];
                            }
                            if (snap.pendingQuestion !== undefined) {
                                if (snap.pendingQuestion) enqueueQuestion(snap.pendingQuestion);
                                else { pendingQuestions = []; questionAnswerDraft = ''; }
                            }
                            void scrollToBottom(false);
                        },
                        ...liveStream.callbacks,
                        onTurnCompleted: (_finalText, _turnUsage, outcome, turnAttachments) => {
                            if (serial !== generation) return;
                            liveStream.flushDeltas();
                            if (outcome || turnAttachments?.length) {
                                liveStream.updateMessage(m => ({
                                    ...m,
                                    ...(outcome ? { outcome } : {}),
                                    ...(turnAttachments?.length ? { attachments: turnAttachments } : {}),
                                }));
                            }
                            streaming = false;
                            cancellationNotice = null;
                            if (isPinnedToBottom) {
                                followLockUntil = Math.max(followLockUntil, performance.now() + 260);
                                void scrollToBottom(false);
                            }
                        },
                        onError: msg => {
                            if (serial !== generation) return;
                            liveStream.flushDeltas();
                            liveStream.updateMessage(markRunningToolCallsFailed);
                            error = msg;
                        },
                    },
                    controller.signal,
                );
                if (serial !== generation || controller.signal.aborted) return;
                const snapshot = await getV2ConversationRuntimeSnapshot(convId);
                if (serial !== generation || controller.signal.aborted) return;
                runtimeSnapshot = snapshot;
                const pending = extractPendingInteractionsFromSnapshot(snapshot);
                pendingPermissions = pending.permissions;
                pendingQuestions = pending.questions;
                if (!pending.questions.length) questionAnswerDraft = '';
                if (isActiveConversationPhase(snapshot.phase)) {
                    queueObservation(convId, serial, 0);
                } else {
                    await reloadActiveConversation(convId, serial);
                    if (serial === generation) {
                        streaming = false;
                        cancellationNotice = null;
                        setStatusNotice('');
                    }
                }
            } finally {
                liveStream.flushDeltas();
                if (streamController === controller) streamController = null;
            }
        } catch (cause) {
            if (!isCurrentConversation(convId, serial)) return;
            const terminalStatus = cause instanceof ApiError && [401, 403, 404, 410].includes(cause.status);
            const nextAttempt = attempt + 1;
            if (terminalStatus || nextAttempt >= MAX_RECONNECT_ATTEMPTS) {
                streaming = false;
                setStatusNotice('');
                const detail = errorMessage(cause);
                error = detail ? formatDisplayError(detail) : t($locale, 'chatInspector.reconnectFailed');
                return;
            }
            queueObservation(convId, serial, nextAttempt);
        }
    }

    function queueObservation(id: string, serial: number, attempt = 0) {
        clearTimeout(observeRetry);
        const delayMs = RECONNECT_BACKOFF_MS[Math.min(attempt, RECONNECT_BACKOFF_MS.length - 1)];
        setStatusNotice(t($locale, 'chatInspector.reconnecting'));
        observeRetry = setTimeout(() => {
            if (serial === generation && active?.conversationId === id && !streamController && !sending) {
                void reconnectActiveTurn(id, serial, attempt);
            }
        }, delayMs);
    }

    function detectSlashCommandTrigger() {
        const cursor = composerEl?.selectionStart ?? draft.length;
        const query = detectSlashCommandQuery(draft, cursor);
        if (query !== null) {
            const matches = filterSlashCommands(query, slashCatalog);
            if (matches.length > 0) {
                slashQuery = query;
                const firstEnabled = matches.findIndex(cmd => !(cmd.requiresActiveConversation && !active));
                slashHighlightIdx = firstEnabled >= 0 ? firstEnabled : 0;
                slashPickerOpen = true;
                return;
            }
        }
        slashPickerOpen = false;
        slashQuery = '';
        slashHighlightIdx = 0;
    }

    function closeSlashPicker(restoreFocus = false) {
        slashPickerOpen = false;
        slashQuery = '';
        slashHighlightIdx = 0;
        if (restoreFocus) composerEl?.focus();
    }

    async function selectSlashCommand(item: SlashCommandItem) {
        if (item.requiresActiveConversation && !active) return;
        closeSlashPicker();
        if (item.acceptsArgument && item.command !== '/clear' && item.command !== '/new') {
            draft = `${item.command} `;
            await tick();
            if (composerEl) {
                composerEl.focus();
                composerEl.selectionStart = composerEl.selectionEnd = draft.length;
            }
            return;
        }
        if (item.command === '/clear' || item.command === '/new') {
            const hasExtraDraft =
                attachments.length > 0 ||
                selectedExperts.length > 0 ||
                (draft.trim().length > 0 && !draft.trim().startsWith('/'));
            if (hasExtraDraft && confirmation) {
                const confirmed = await confirmation.ask({
                    title: t($locale, 'shell.conversations.new'),
                    description: t($locale, 'chatInspector.clearDraftConfirm'),
                    confirmLabel: t($locale, 'shell.confirm'),
                    destructive: true,
                });
                if (!confirmed) return;
            }
        }
        draft = item.command;
        void sendPrompt(item.command, []);
    }

    function detectExpertMentionTrigger() {
        if (!composerEl) return;
        const cursor = composerEl.selectionStart ?? draft.length;
        const windowStart = Math.max(0, cursor - 45);
        const before = draft.slice(windowStart, cursor);
        if (!before.includes('@')) {
            if (expertTriggerRange !== null) {
                expertPickerOpen = false;
                expertTriggerRange = null;
                expertQuery = '';
            }
            return;
        }
        const match = before.match(/(?:^|\s)@([^\s@]{0,40})$/);
        if (match) {
            const query = match[1];
            const atPos = cursor - query.length - 1;
            expertTriggerRange = { start: atPos, end: cursor };
            expertQuery = query;
            expertHighlightIdx = 0;
            if (!expertPickerOpen) void ensureExpertsLoaded(true);
            expertPickerOpen = true;
        } else if (expertTriggerRange !== null) {
            expertPickerOpen = false;
            expertTriggerRange = null;
            expertQuery = '';
        }
    }

    function closeExpertPicker(restoreFocus = false) {
        expertPickerOpen = false;
        expertTriggerRange = null;
        expertQuery = '';
        expertHighlightIdx = 0;
        if (restoreFocus) composerEl?.focus();
    }

    function scrollHighlightedExpertIntoView() {
        void tick().then(() => {
            expertPopupEl
                ?.querySelectorAll<HTMLElement>('.expert-option')
                [expertHighlightIdx]?.scrollIntoView({ block: 'nearest' });
        });
    }

    function toggleExpertPicker() {
        if (expertPickerOpen) {
            closeExpertPicker();
            return;
        }
        expertTriggerRange = null;
        expertQuery = '';
        expertHighlightIdx = 0;
        expertPickerOpen = true;
        void ensureExpertsLoaded(true);
    }

    function selectExpert(expert: V2Expert) {
        if (!selectedExperts.some(e => e.id === expert.id)) {
            selectedExperts = [...selectedExperts, expert];
        }
        if (expertTriggerRange) {
            const { start, end } = expertTriggerRange;
            const before = draft.slice(0, start);
            const after = draft.slice(end);
            const cleaned = `${before}${after}`.replace(/  +/g, ' ');
            draft = cleaned;
        }
        saveDraftForKey(currentDraftKey());
        expertPickerOpen = false;
        expertTriggerRange = null;
        expertQuery = '';
        expertHighlightIdx = 0;
        composerEl?.focus();
    }

    function removeSelectedExpert(id: string) {
        selectedExperts = selectedExperts.filter(e => e.id !== id);
        saveDraftForKey(currentDraftKey());
    }

    async function ensureToolsetsLoaded(force = false) {
        if (toolsetsLoaded && !force) return;
        try {
            const res = await api<{ toolsets?: ChatToolsetOption[] }>('/api/toolsets');
            availableToolsets = Array.isArray(res.toolsets) ? res.toolsets.filter(item => item.enabled !== false) : [];
            toolsetsLoaded = true;
        } catch (cause) {
            pushToast(errorMessage(cause), 'error');
        }
    }

    function toggleAccess() {
        accessOpen = !accessOpen;
        setsExpanded = selectedExecutionBackend !== 'nola';
        if (accessOpen) {
            closeSlashPicker();
            void tick().then(() => accessPanel?.querySelector<HTMLElement>('select:enabled, summary')?.focus({ preventScroll: true }));
            expertPickerOpen = false;
            void ensureToolsetsLoaded(true);
        }
    }

    async function updateActiveToolsets(nextIds: string[]) {
        if (toolsetSaving || sending || streaming || loading) return;
        const serial = generation;
        const prev = activeToolsetIds;
        activeToolsetIds = nextIds;
        if (!active?.conversationId) return;
        toolsetSaving = true;
        try {
            const snap = await patchV2ConversationRuntimeState(active.conversationId, {
                active_toolset_ids: nextIds,
            });
            if (serial === generation) activeToolsetIds = [...(snap.control.active_toolset_ids ?? nextIds)];
        } catch (cause) {
            if (serial !== generation) return;
            activeToolsetIds = prev;
            pushToast(errorMessage(cause), 'error');
        } finally {
            if (serial === generation) toolsetSaving = false;
        }
    }

    function toggleConversationToolset(id: string) {
        const exists = activeToolsetIds.includes(id);
        const next = exists ? activeToolsetIds.filter(item => item !== id) : [...activeToolsetIds, id];
        void updateActiveToolsets(next);
    }

    async function handlePermissionModeChange(nextMode: V2PermissionProfile) {
        const prevMode = permissionProfile;
        const normalized = normalizeV2PermissionProfile(nextMode);
        permissionProfile = normalized;
        if (!active) {
            newChatPermissionTouched = true;
            return;
        }
        const targetId = active.conversationId;
        permissionSaving = true;
        try {
            const snap = await patchV2ConversationRuntimeState(targetId, { permission_profile: normalized });
            if (active?.conversationId === targetId) {
                runtimeSnapshot = snap;
                permissionProfile = snap.control.permission_profile;
                if (snap.control.reasoning_effort !== undefined) {
                    reasoningEffort = normalizeV2ReasoningEffort(snap.control.reasoning_effort);
                }
                pushToast(
                    streaming
                        ? t($locale, 'chatPermissionMode.active')
                        : t($locale, 'chatPermissionMode.saved'),
                    'info',
                );
            }
        } catch (cause) {
            if (active?.conversationId === targetId) {
                permissionProfile = prevMode;
                error = errorMessage(cause);
            }
        } finally {
            if (active?.conversationId === targetId) {
                permissionSaving = false;
            }
        }
    }

    function resolveModelSource(modelId: string): string {
        if (!modelId) return '';
        const choice = modelChoices.find(m => m.id === modelId);
        if (!choice) return active?.selectedModelId === modelId ? active.selectedModelSource ?? '' : '';
        if (choice.source === 'local') return 'local';
        return choice.endpointId || '';
    }

    async function handleModelChange(nextModelId: string) {
        const prevModelId = selectedModelId;
        selectedModelId = nextModelId;
        const nextModelSource = resolveModelSource(nextModelId);
        if (!active) return;
        const targetId = active.conversationId;
        try {
            await patchV2ConversationConfiguration(targetId, {
                selectedModelId: nextModelId,
                selectedModelSource: nextModelSource,
            });
            if (active?.conversationId === targetId && selectedModelId === nextModelId) {
                active = { ...active, selectedModelId: nextModelId, selectedModelSource: nextModelSource };
            }
        } catch (cause) {
            if (active?.conversationId === targetId && selectedModelId === nextModelId) {
                selectedModelId = prevModelId;
                error = errorMessage(cause);
            }
        }
    }

    async function handleReasoningEffortChange(nextEffort: V2ReasoningEffort) {
        const prevEffort = reasoningEffort;
        const normalized = normalizeV2ReasoningEffort(nextEffort);
        reasoningEffort = normalized;
        hasPerConversationReasoningOverride = normalized !== 'automatic';
        if (!active) return;
        const targetId = active.conversationId;
        try {
            const snap = await patchV2ConversationRuntimeState(targetId, { reasoning_effort: normalized });
            if (active?.conversationId === targetId) {
                runtimeSnapshot = snap;
                permissionProfile = snap.control.permission_profile;
                reasoningEffort = normalizeV2ReasoningEffort(snap.control.reasoning_effort);
            }
        } catch (cause) {
            if (active?.conversationId === targetId) {
                reasoningEffort = prevEffort;
                error = errorMessage(cause);
            }
        }
    }

    type HistoryPage = Awaited<ReturnType<typeof loadV2MessagesWithUsage>>;
    let historyCursor = $state<number | null>(null);
    let historySequence = $state<number | null>(null);

    function rememberHistory(page: HistoryPage) {
        historyCursor = page.beforeOrdinal;
        historySequence = page.eventSequence;
    }

    function applyHistoryUsage(page: HistoryPage) {
        rememberHistory(page);
        sessionUsage = page.usage;
        sessionContextBreakdown = page.contextBreakdown ?? null;
    }

    // Ordinals only address a single projection. Never join pages across a rewind.
    async function readHistoryPrefix(id: string, cursor: number, sequence: number | null,
        signal: AbortSignal, entirePrefix = false): Promise<HistoryPage | null> {
        const current = () => !signal.aborted && active?.conversationId === id &&
            historyCursor === cursor && historySequence === sequence;
        const page = await loadV2MessagesWithUsage(id, signal, {
            beforeOrdinal: cursor, fromOrdinal: entirePrefix ? 0 : undefined,
        });
        if (!current()) return null;
        if (page.eventSequence === sequence) return page;
        if (streaming || sending) return null;
        const latest = await loadV2MessagesWithUsage(id, signal);
        if (!current() || streaming || sending) return null;
        messages = latest.messages;
        rememberHistory(latest);
        sessionUsage = latest.usage;
        sessionContextBreakdown = latest.contextBreakdown ?? null;
        confirmEditIndex = null;
        await scrollToBottom(true);
        return null;
    }
    let historyRequest = $state<AbortController | null>(null);
    let inspectorPrefix = $state<V2Message[]>([]);

    // The inspector indexes the entire conversation only when Context or Artifacts is open.
    $effect(() => {
        const id = active?.conversationId;
        const cursor = historyCursor;
        const needsFullPrefix = inspectorOpen && (inspectorTab === 'context' || inspectorTab === 'artifacts');
        inspectorPrefix = [];
        if (!needsFullPrefix || !id || !cursor || loading) return;
        const controller = new AbortController();
        void readHistoryPrefix(id, cursor, historySequence, controller.signal, true)
            .then(page => {
                if (page && !controller.signal.aborted) inspectorPrefix = page.messages;
            })
            .catch(cause => {
                if (!controller.signal.aborted) error = errorMessage(cause);
            });
        return () => controller.abort();
    });

    async function loadEarlierMessages() {
        const id = active?.conversationId;
        const cursor = historyCursor;
        if (!id || !cursor || historyRequest || loading || sending || streaming) return;
        const controller = new AbortController();
        historyRequest = controller;
        try {
            const page = await readHistoryPrefix(id, cursor, historySequence, controller.signal);
            if (!page) return;
            const viewport = transcriptEl;
            if (controller.signal.aborted || historyCursor !== cursor || !viewport || sending || streaming) return;
            cancelPendingScroll();
            isPinnedToBottom = false;
            historyAnchor = captureHistoryAnchor(viewport);
            if (confirmEditIndex != null) confirmEditIndex += page.messages.length;
            messages = [...page.messages, ...messages];
            rememberHistory(page);
            await tick();
            if (!controller.signal.aborted && viewport === transcriptEl) {
                restoreHistoryAnchor(viewport);
            }
        } catch (cause) {
            if (!controller.signal.aborted) error = errorMessage(cause);
        } finally {
            if (historyRequest === controller) historyRequest = null;
        }
    }

    function refreshMessages(id: string) {
        return loadV2MessagesWithUsage(id, undefined, { fromOrdinal: historyCursor ?? 0 });
    }

    function refreshConversation(id: string, includePlan = true) {
        return Promise.all([
            refreshMessages(id),
            includePlan ? getV2ConversationPlan(id).catch(() => null) : null,
        ]);
    }

    function leaveConversation() {
        historyAnchor = null;
        historyRequest?.abort();
        historyRequest = null;
        historyCursor = null;
        historySequence = null;
        activeToolsetIds = [];
        toolsetSaving = false;
        accessOpen = false;
        ++generation;
        clearTimeout(observeRetry);
        cancelPendingScroll();
        conversationLoadController?.abort();
        conversationLoadController = null;
        detachStream();
        sending = false;
        loading = false;
    }

    function beginConversation(conv: ChatConversation | null) {
        // Flush edits before switching the draft owner. Initial hydration must not schedule writes.
        flushAllDraftSyncTimers();
        if (active?.conversationId && !loading && !streaming) {
            setCachedConversation(active.conversationId, {
                messages: $state.snapshot(messages),
                usage: $state.snapshot(sessionUsage),
                contextBreakdown: $state.snapshot(sessionContextBreakdown),
                beforeOrdinal: historyCursor,
                eventSequence: historySequence,
            });
        }
        leaveConversation();
        active = conv;
        messages = [];
        reasoningOpenByMessage = {};
        sessionUsage = emptyV2TokenUsage();
        sessionContextBreakdown = null;
        error = '';
        lastFailedPrompt = null;
        setStatusNotice('');
        needsModelConfig = false;
        confirmEditIndex = null;
        expertPickerOpen = false;
        expertTriggerRange = null;
        closeSlashPicker();
        conversationWorkspacePath = conv?.workspaceRoot ?? '';
        attachedRoom = conv ? availableRooms.find(r => r.sessionId === conv.conversationId) ?? null : null;
        runtimeSnapshot = null;
        conversationPlan = { enabled: false, status: 'idle', steps: [] };
        newChatPermissionTouched = false;
        hasPerConversationReasoningOverride = false;
        restoreDraftForKey(currentDraftKey());
    }

    function startNewChat() {
        beginConversation(null);
        permissionProfile = defaultPermissionProfile;
        hasPerConversationReasoningOverride = false;
        const latestPrefs = readWebPreferences();
        selectedExecutionBackend = latestPrefs.defaultExecutionBackend;
        const extDef = latestPrefs.defaultExecutionBackend !== 'nola'
            ? latestPrefs.externalAgentDefaults?.[latestPrefs.defaultExecutionBackend]
            : undefined;
        selectedExternalModelId = extDef?.modelId ?? '';
        reasoningEffort = extDef?.reasoningEffort
            ? normalizeV2ReasoningEffort(extDef.reasoningEffort)
            : latestPrefs.defaultReasoningEffort;
        selectedModelId = fallbackModelId(modelChoices);
        contentTabs = selectContentTab(contentTabs, conversationTabKey);
        syncUrl(null, null);
        void tick().then(() => composerEl?.focus());
    }

    async function openConversation(conv: ChatConversation, preserveTab = false) {
        beginConversation(conv);
        const serial = generation;
        isPinnedToBottom = true;
        lastScrollTop = 0;
        const initialModel = conv.selectedModelId ?? '';
        selectedModelId = initialModel;
        if (!preserveTab) {
            contentTabs = selectContentTab(contentTabs, conversationTabKey);
            syncUrl(conv.conversationId, null);
        } else {
            syncUrl(conv.conversationId);
        }
        const cached = getCachedConversation(conv.conversationId);
        if (cached) {
            messages = cached.messages;
            sessionUsage = cached.usage;
            sessionContextBreakdown = cached.contextBreakdown;
            historyCursor = cached.beforeOrdinal;
            historySequence = cached.eventSequence;
            loading = false;
            void scrollToBottom(true);
        } else {
            loading = true;
        }
        const loadController = new AbortController();
        conversationLoadController = loadController;
        const loadSignal = loadController.signal;
        const hydration = Promise.allSettled([
            getV2ConversationConfiguration(conv.conversationId, loadSignal),
            getV2ConversationRuntimeSnapshot(conv.conversationId, loadSignal),
        ]);
        try {
            // Unlock composer immediately as soon as messages arrive; hydrate config & runtime snapshot asynchronously.
            try {
                const page = await loadV2MessagesWithUsage(conv.conversationId, loadSignal);
                if (serial !== generation || loadSignal.aborted || sending || streaming) return;
                messages = page.messages;
                applyHistoryUsage(page);
                setCachedConversation(conv.conversationId, {
                    messages: page.messages,
                    usage: page.usage,
                    contextBreakdown: page.contextBreakdown ?? null,
                    beforeOrdinal: page.beforeOrdinal,
                    eventSequence: page.eventSequence,
                });
                loading = false;
                if (!cached || isPinnedToBottom) void scrollToBottom(true);
            } catch (cause) {
                if (serial !== generation || loadSignal.aborted) return;
                error = errorMessage(cause);
                loading = false;
            }

            const [cfgResult, runtimeResult] = await hydration;
            if (serial !== generation || loadSignal.aborted || sending || streaming) return;
            if (cfgResult.status === 'fulfilled') {
                permissionProfile = cfgResult.value.permissionProfile;
                reasoningEffort = cfgResult.value.reasoningEffort;
                hasPerConversationReasoningOverride = cfgResult.value.reasoningEffort !== 'automatic';
            }
            if (selectedModelId === initialModel) {
                selectedModelId = (runtimeResult.status === 'fulfilled' ? runtimeResult.value.control.model_override : null)
                    ?? (cfgResult.status === 'fulfilled' ? cfgResult.value.selectedModelId : null)
                    ?? initialModel;
            }
            if (cfgResult.status === 'rejected' && runtimeResult.status === 'rejected' && !error) {
                error = errorMessage(cfgResult.reason);
            }
            let shouldReconnect = false;
            if (runtimeResult.status === 'fulfilled') {
                const snap = runtimeResult.value;
                runtimeSnapshot = snap;
                activeToolsetIds = [...(snap.control.active_toolset_ids ?? [])];
                if (cfgResult.status === 'rejected') {
                    permissionProfile = snap.control.permission_profile;
                    reasoningEffort = normalizeV2ReasoningEffort(snap.control.reasoning_effort);
                }
                const extracted = extractPendingInteractionsFromSnapshot(snap);
                for (const p of extracted.permissions) {
                    pendingPermissions = enqueueByRequestId(pendingPermissions, p);
                }
                for (const q of extracted.questions) {
                    pendingQuestions = enqueueByRequestId(pendingQuestions, q);
                }
                restoreRuntimeDraft(conv.conversationId, snap.control);
                if (snap.control.plan_mode) {
                    conversationPlan = { ...conversationPlan, enabled: true };
                    void getV2ConversationPlan(conv.conversationId, loadSignal)
                        .then(plan => {
                            if (serial === generation && !loadSignal.aborted && active?.conversationId === conv.conversationId) {
                                conversationPlan = plan;
                            }
                        })
                        .catch(() => {});
                }
                if (snap.phase === 'failed' && snap.last_error) {
                    error = snap.last_error;
                }
                shouldReconnect = isActiveConversationPhase(snap.phase);
                if (
                    shouldReconnect &&
                    snap.live_turn &&
                    !messages.some(m => m.streaming)
                ) {
                    const live = snap.live_turn;
                    const liveId = `live-${live.run_id || Date.now()}`;
                    const liveUiSurfaces = Array.isArray(live.ui_surfaces)
                        ? live.ui_surfaces.filter((s): s is UiSnapshot => !!s && typeof s === 'object')
                        : [];
                    const liveExpertReplies = parseV2ExpertReplies(live.expert_replies);
                    const liveMsg: V2Message = {
                        id: liveId,
                        renderKey: liveId,
                        role: 'assistant',
                        content: live.text || '',
                        reasoning: live.reasoning || '',
                        toolCalls: (live.tool_calls ?? []).map(tc => ({
                            callId: tc.call_id,
                            name: tc.name,
                            arguments: tc.arguments,
                            status: tc.status,
                            summary: tc.summary,
                        })),
                        uiSurfaces: liveUiSurfaces.length ? liveUiSurfaces : undefined,
                        expertReplies: liveExpertReplies.length ? liveExpertReplies : undefined,
                        executionBackend: live.execution_backend ?? conv.executionBackend,
                        modelId: live.model || conv.selectedModelId || undefined,
                        replyAttribution: parseReplyAttribution(
                            live.reply_attribution ?? live.replyAttribution,
                        ),
                        streaming: true,
                    };
                    messages = [...messages, liveMsg];
                    streaming = true;
                }
            }
            await scrollToBottom(false);
            if (shouldReconnect) {
                void reconnectActiveTurn(conv.conversationId, serial);
            }
        } catch (cause) {
            if (serial !== generation) return;
            error = errorMessage(cause);
        } finally {
            if (conversationLoadController === loadController) {
                conversationLoadController = null;
            }
            if (serial === generation) loading = false;
        }
    }

    function isModelsTabPath(path: string): boolean {
        return path === '/models' || path.startsWith('/models?') || path.startsWith('/models#') || path.startsWith('/models/');
    }

    function openManagementTab(path: string) {
        if (viewportWidth <= 760) {
            navigateWorkspace(path);
            return;
        }
        const origin = typeof window === 'undefined' ? 'http://nola.invalid' : window.location.origin;
        const resolved = managementContentPath(path, origin);
        const resolvedPath = resolved?.path ?? path;
        contentTabs = openPageContentTab(
            contentTabs,
            resolvedPath,
            resolved?.titleKey ?? 'shell.settings',
        );
        syncUrl(active?.conversationId ?? null, resolvedPath);
    }

    function handleSelectContentTab(key: string) {
        const prevTab = selectedContentTab;
        contentTabs = selectContentTab(contentTabs, key);
        const sel = contentTabs.items.find(item => item.key === contentTabs.selected);
        syncUrl(active?.conversationId ?? null, sel?.kind === 'page' ? sel.path : null);
        if (key === conversationTabKey && prevTab?.kind === 'page' && isModelsTabPath(prevTab.path)) {
            void refreshModelChoices();
        }
    }

    async function handleCloseContentTab(key: string) {
        const closingTab = contentTabs.items.find(item => item.key === key);
        if (closingTab?.kind === 'page' && typeof window !== 'undefined') {
            const unloadEvent = workspaceTabCloseEvent(key);
            window.dispatchEvent(unloadEvent);
            if (unloadEvent.defaultPrevented) {
                const confirmed = confirmation
                    ? await confirmation.ask({
                          title: t($locale, 'shell.confirm'),
                          description: t($locale, 'shell.navigationDiscard'),
                          confirmLabel: t($locale, 'shell.confirm'),
                          destructive: true,
                      })
                    : false;
                if (!confirmed) return;
            }
        }
        const wasModelsTab = closingTab?.kind === 'page' && isModelsTabPath(closingTab.path);
        contentTabs = closeContentTab(contentTabs, key);
        tabViewports.delete(key);
        const sel = contentTabs.items.find(item => item.key === contentTabs.selected);
        syncUrl(active?.conversationId ?? null, sel?.kind === 'page' ? sel.path : null);
        if (wasModelsTab && contentTabs.selected === conversationTabKey) {
            void refreshModelChoices();
        }
    }

    async function ensureActiveConversation(serial?: number): Promise<ChatConversation | null> {
        if (active) return active;
        const created = await createV2Conversation({
            ...(selectedModelId
                ? {
                      selectedModelId,
                      selectedModelSource: resolveModelSource(selectedModelId),
                  }
                : {}),
            permissionProfile,
            reasoningEffort,
            ...(conversationWorkspacePath ? { workspace_root: conversationWorkspacePath } : {}),
        });
        if (serial !== undefined && serial !== generation) {
            return null;
        }
        if (activeToolsetIds.length) {
            await patchV2ConversationRuntimeState(created.conversationId, { active_toolset_ids: activeToolsetIds });
            if (serial !== undefined && serial !== generation) return null;
        }
        active = created;
        syncUrl(created.conversationId);
        void conversationManager?.refresh();
        return created;
    }

    function applyCanonicalMessages(nextMessages: V2Message[]): void {
        const wasPinned = isPinnedToBottom;
        const reconciled = reconcileCanonicalMessages(messages, nextMessages, reasoningOpenByMessage);
        messages = reconciled.messages;
        if (reconciled.reasoningOpenByMessage !== reasoningOpenByMessage) {
            reasoningOpenByMessage = reconciled.reasoningOpenByMessage;
        }
        if (wasPinned) {
            followLockUntil = Math.max(followLockUntil, performance.now() + 260);
            void scrollToBottom(false);
        }
    }

    async function reloadActiveConversation(conversationId: string, serial = generation): Promise<void> {
        const [canonical, plan] = await refreshConversation(conversationId);
        if (serial !== generation || active?.conversationId !== conversationId) return;
        applyCanonicalMessages(canonical.messages);
        applyHistoryUsage(canonical);
        if (plan) {
            conversationPlan = plan;
        }
    }

    async function addAttachmentFiles(files: FileList | File[]) {
        const list = Array.from(files);
        if (!list.length) return;
        const targetDraftKey = currentDraftKey();
        error = '';
        pendingImports[targetDraftKey] = (pendingImports[targetDraftKey] ?? 0) + 1;
        const { added, rejected, partial } = await processAttachmentFiles(list).finally(() => {
            if (--pendingImports[targetDraftKey] === 0) delete pendingImports[targetDraftKey];
        });
        if (added.length > 0) {
            if (currentDraftKey() === targetDraftKey) {
                attachments = [...attachments, ...added];
                saveDraftForKey(targetDraftKey);
            } else {
                const existing = conversationDrafts.get(targetDraftKey);
                saveDraftForKey(
                    targetDraftKey,
                    existing?.text ?? '',
                    [...(existing?.attachments ?? []), ...added],
                    existing?.experts ?? [],
                );
            }
        }
        if (rejected.length || partial.length) {
            const msg = [
                rejected.length && `${t($locale, 'chatTextAttachment.invalidFile')} (${rejected.join(', ')})`,
                partial.length && `${t($locale, 'chatTextAttachment.partialFile')} (${partial.join(', ')})`,
            ].filter(Boolean).join(' ');
            if (currentDraftKey() === targetDraftKey) {
                error = msg;
            } else {
                pushToast(msg, 'error');
            }
        }
    }

    async function handleFileSelect(event: Event) {
        const input = event.currentTarget as HTMLInputElement;
        const files = input.files;
        if (!files?.length) return;
        await addAttachmentFiles(files);
        input.value = '';
    }

    function handleComposerDragOver(event: DragEvent) {
        if (!event.dataTransfer?.types.includes('Files')) return;
        event.preventDefault();
        if (streaming) {
            if (event.dataTransfer) event.dataTransfer.dropEffect = 'none';
            return;
        }
        if (event.dataTransfer) event.dataTransfer.dropEffect = 'copy';
        isDragOver = true;
    }

    function handleComposerDragLeave(event: DragEvent) {
        const current = event.currentTarget as HTMLElement | null;
        const related = event.relatedTarget as Node | null;
        if (current && related && current.contains(related)) return;
        isDragOver = false;
    }

    async function handleComposerDrop(event: DragEvent) {
        isDragOver = false;
        const files = event.dataTransfer?.files;
        if (files?.length || event.dataTransfer?.types.includes('Files')) {
            event.preventDefault();
        }
        if (streaming || !files?.length) return;
        await addAttachmentFiles(files);
    }

    async function handleComposerPaste(event: ClipboardEvent) {
        if (streaming) return;
        const items = event.clipboardData?.items;
        const files: File[] = [];
        if (items) {
            for (const item of Array.from(items)) {
                if (item.kind === 'file') {
                    const file = item.getAsFile();
                    if (file) files.push(file);
                }
            }
        }
        if (!files.length && event.clipboardData?.files?.length) {
            files.push(...Array.from(event.clipboardData.files));
        }
        if (!files.length) return;
        event.preventDefault();
        await addAttachmentFiles(files);
    }

    function removeAttachment(index: number) {
        attachments = attachments.filter((_, idx) => idx !== index);
        saveDraftForKey(currentDraftKey());
    }

    async function sendPrompt(
        rawText: string,
        attached: V2Attachment[] = [],
        uiAction?: V2UiActionPayload,
        options: { preserveDraft?: boolean; experts?: V2Expert[]; replacement?: { fromSeq: number; latestUserSeq: number } } = {},
    ) {
        const preserveDraft = Boolean(options.preserveDraft);
        if (!preserveDraft && importingFiles) return;
        const draftKeyBeforeSend = currentDraftKey();
        let text = rawText.trim();
        if ((!text && !attached.length && !uiAction) || toolsetSaving || streaming || cancelling || sending) return;
        if (active && surfaceCommitConversation === active.conversationId) {
            pushToast(t($locale, 'chatPage.surfaceBusy'), 'error');
            return;
        }
        historyRequest?.abort();
        conversationLoadController?.abort();
        conversationLoadController = null;
        sending = true;
        const serial = generation;
        let reconnectAfterSendConvId: string | null = null;
        try {
            error = '';
            lastFailedPrompt = null;
            setStatusNotice('');
            needsModelConfig = false;
            if (!options.replacement) confirmEditIndex = null;
            expertPickerOpen = false;
            expertTriggerRange = null;
            closeSlashPicker();

            // Core-converged CLI-style slash commands
            let resolvedPromptText = text;
            if (!options.replacement && text.startsWith('/')) {
                try {
                    const res = await executeCoreSlashCommand({
                        conversationId: active?.conversationId ?? null,
                        input: text,
                        locale: $locale,
                    });
                    if (serial !== generation) return;
                    if (res.kind === 'error' || !res.ok) {
                        error = res.output || t($locale, 'chatPage.errorGeneric');
                        return;
                    }
                    if (res.kind === 'prompt' && res.prompt) {
                        resolvedPromptText = res.prompt;
                    } else if (res.kind === 'message') {
                        if (!preserveDraft) {
                            draft = '';
                            saveDraftForKey(currentDraftKey(), '', attachments, selectedExperts, true);
                        }
                        slashCommandResult = {
                            title: res.title || res.command || text,
                            output: res.output || '',
                        };
                        if (res.state_changed && active) {
                            await reloadActiveConversation(active.conversationId, serial).catch(() => {});
                        }
                        return;
                    } else if (res.kind === 'action') {
                        if (!preserveDraft && res.action !== 'steer_now') {
                            draft = '';
                            saveDraftForKey(currentDraftKey(), '', attachments, selectedExperts, true);
                        }
                        if (res.output) {
                            slashCommandResult = {
                                title: res.title || res.command || text,
                                output: res.output,
                            };
                        }
                        if (res.action === 'new_conversation') {
                            const fresh = await createV2Conversation({
                                ...(selectedModelId
                                    ? { selectedModelId, selectedModelSource: resolveModelSource(selectedModelId) }
                                    : {}),
                                permissionProfile: defaultPermissionProfile,
                                reasoningEffort,
                            });
                            if (serial !== generation) return;
                            isPinnedToBottom = true;
                            pendingForceScroll = true;
                            if (!preserveDraft) {
                                draft = '';
                                attachments = [];
                                selectedExperts = [];
                                saveDraftForKey(currentDraftKey(), draft, attachments, selectedExperts, true);
                            }
                            slashCommandResult = null;
                            await openConversation(fresh);
                            void conversationManager?.refresh();
                            return;
                        }
                        if (res.action === 'stop') {
                            streamController?.abort();
                            return;
                        }
                        if (res.action === 'steer_now') {
                            streamController?.abort();
                            if (res.prompt) {
                                resolvedPromptText = res.prompt;
                            } else {
                                return;
                            }
                        } else if (res.action === 'open_resources' || res.action === 'open_permissions') {
                            inspectorOpen = true;
                            return;
                        } else {
                            return;
                        }
                    }
                } catch (cause) {
                    if (serial === generation) error = errorMessage(cause);
                    return;
                }
            }
            text = resolvedPromptText;
            if (!options.replacement && text === '/compact' && active) {
                const convId = active.conversationId;
                try {
                    const res = await compactV2Conversation(convId);
                    if (serial !== generation || active?.conversationId !== convId) return;
                    setStatusNotice(t($locale, res.compacted ? 'chatInspector.compacted' : 'chatInspector.noCompactionNeeded'));
                    if (!preserveDraft) {
                        draft = '';
                        conversationDrafts.set(convId, { text: '', attachments: [], experts: [] });
                        persistDraftToRuntime(convId, '', true);
                    }
                    if (!res.compacted) return;
                    isPinnedToBottom = true;
                    pendingForceScroll = true;
                    await reloadActiveConversation(convId, serial).catch(() => {});
                } catch (cause) {
                    if (serial === generation && active?.conversationId === convId) {
                        error = errorMessage(cause);
                    }
                }
                return;
            }
            if (!options.replacement && text === '/clear') {
                const hasUnsavedMediaOrText =
                    attachments.length > 0 ||
                    selectedExperts.length > 0 ||
                    (draft.trim().length > 0 && draft.trim() !== '/clear');
                if (hasUnsavedMediaOrText && confirmation) {
                    const confirmed = await confirmation.ask({
                        title: t($locale, 'shell.conversations.new'),
                        description: t($locale, 'chatInspector.clearDraftConfirm'),
                        confirmLabel: t($locale, 'shell.confirm'),
                        destructive: true,
                    });
                    if (!confirmed || serial !== generation) return;
                }
                try {
                    const fresh = await createV2Conversation({
                        ...(selectedModelId
                            ? { selectedModelId, selectedModelSource: resolveModelSource(selectedModelId) }
                            : {}),
                        permissionProfile: defaultPermissionProfile,
                        reasoningEffort,
                    });
                    if (serial !== generation) return;
                    isPinnedToBottom = true;
            pendingForceScroll = true;
            if (!preserveDraft) {
                        draft = '';
                        attachments = [];
                        selectedExperts = [];
                        saveDraftForKey(currentDraftKey(), draft, attachments, selectedExperts, true);
                    }
                    await openConversation(fresh);
                    void conversationManager?.refresh();
                } catch (cause) {
                    if (serial === generation) error = errorMessage(cause);
                }
                return;
            }

            // The host resolves environment and external routes even when the picker is empty.
            let conv: ChatConversation | null;
            try {
                conv = await ensureActiveConversation(serial);
            } catch (cause) {
                if (serial === generation) error = errorMessage(cause);
                return;
            }
            if (!conv || serial !== generation) return;

            const sentText = text;
            if (!uiAction && !options.replacement && !preserveDraft) {
                // A platform without haptics must still send normally.
                try { navigator.vibrate?.(8); } catch { /* unsupported WebView */ }
            }
            const sentAttachments = [...attached];
            const sentExperts = options.experts ?? (preserveDraft ? [] : [...selectedExperts]);
            const sentConversationId = conv.conversationId;

            function restoreSentDraft() {
                if (preserveDraft || draft.trim() || !isCurrentConversation(sentConversationId, serial)) return;
                draft = sentText;
                attachments = [...sentAttachments];
                selectedExperts = [...sentExperts];
                saveDraftForKey(sentConversationId, sentText, sentAttachments, sentExperts);
            }

            function rememberFailedPrompt() {
                lastFailedPrompt = {
                    text: sentText,
                    attachments: [...sentAttachments],
                    experts: [...sentExperts],
                    uiAction,
                };
            }

            const boundary = options.replacement?.fromSeq;
            const preSendMessageCount = boundary === undefined ? messages.length
                : messages.filter(message => message.seq !== undefined && message.seq < boundary).length;
            let streamErrored = false;
            let sawTerminalEvent = false;
            let acceptedByHost = false;
            isPinnedToBottom = true;
            pendingForceScroll = true;
            if (!preserveDraft) {
                draft = '';
                if (draftKeyBeforeSend === NEW_DRAFT_KEY) {
                    conversationDrafts.delete(NEW_DRAFT_KEY);
                    cancelNewDraftTimer();
                    writeNewDraft(null);
                }
                conversationDrafts.set(conv.conversationId, { text: '', attachments: [], experts: [] });
                persistDraftToRuntime(conv.conversationId, '', true);
                attachments = [];
                selectedExperts = [];
            }
            streaming = true;
            clearPendingInteractions();

            const userId = `u-${Date.now()}`;
            const userMsg: V2Message = {
                id: userId,
                renderKey: userId,
                role: 'user',
                content: sentText,
                expertMentions: sentExperts.map(({ id, name }) => ({ id, name })),
                attachments: sentAttachments.length ? sentAttachments : undefined,
                createdAtMs: Date.now(),
            };
            const assistantId = `a-${Date.now()}`;
            const nowMs = Date.now();
            const assistantMsg: V2Message = {
                id: assistantId,
                renderKey: assistantId,
                role: 'assistant',
                content: '',
                reasoning: '',
                toolCalls: [],
                uiSurfaces: [],
                executionBackend: conv.executionBackend,
                modelId: conv.selectedModelId || undefined,
                startedAtMs: nowMs,
                createdAtMs: nowMs,
            };
            messages = [...messages, userMsg, assistantMsg];
            await scrollToBottom(true);
            if (serial !== generation) return;

            const controller = new AbortController();
            streamController = controller;

            const liveStream = createLiveTurnStreamCallbacks({
                convId: conv.conversationId,
                messageId: assistantId,
                serial,
                breakTextAfterTool: true,
                scrollOnToolAndInteraction: true,
            });
            const updateAssistant = liveStream.updateMessage;
            const flushStreamDeltas = liveStream.flushDeltas;

            try {
                const streamResult = await streamV2ChatMessage(
                    conv.conversationId,
                    sentText,
                    {
                        onAccepted: () => {
                            acceptedByHost = true;
                            if (options.replacement && isCurrentConversation(conv.conversationId, serial)) {
                                confirmEditIndex = null;
                                messages = messages.filter(m => (m.seq !== undefined && m.seq < options.replacement!.fromSeq) || m.id === userId || m.id === assistantId);
                            }
                        },
                        ...liveStream.callbacks,
                        onTurnCompleted: (finalText, _turnUsage, outcome, turnAttachments) => {
                            if (serial !== generation) return;
                            sawTerminalEvent = true;
                            lastFailedPrompt = null;
                            flushStreamDeltas();
                            if (outcome || turnAttachments?.length) {
                                updateAssistant(m => ({
                                    ...m,
                                    ...(outcome ? { outcome } : {}),
                                    ...(turnAttachments?.length ? { attachments: turnAttachments } : {}),
                                }));
                            }
                            if (finalText) {
                                updateAssistant(m => {
                                    if (!m.content) return { ...m, content: finalText };
                                    if (finalText.trim() && !m.content.includes(finalText.trim()) && liveStream.consumeTextBreakAfterTool()) {
                                        const sep = m.content.endsWith('\n\n') ? '' : m.content.endsWith('\n') ? '\n' : '\n\n';
                                        return { ...m, content: m.content + sep + finalText };
                                    }
                                    return m;
                                });
                            }
                            streaming = false;
                            if (isPinnedToBottom) {
                                followLockUntil = Math.max(followLockUntil, performance.now() + 260);
                                void scrollToBottom(false);
                            }
                        },
                        onError: msg => {
                            if (serial !== generation) return;
                            sawTerminalEvent = true;
                            streamErrored = true;
                            flushStreamDeltas();
                            updateAssistant(markRunningToolCallsFailed);
                            if (msg.includes('model_not_configured') || msg.includes('no_model_configured')) {
                                needsModelConfig = true;
                            } else {
                                rememberFailedPrompt();
                            }
                            error = msg;
                        },
                    },
                    controller.signal,
                    {
                        modelId: selectedExecutionBackend === 'nola' ? (selectedModelId || undefined) : undefined,
                        modelSource: selectedExecutionBackend === 'nola' && selectedModelId ? resolveModelSource(selectedModelId) : undefined,
                        executionBackend: selectedExecutionBackend !== 'nola' ? selectedExecutionBackend : undefined,
                        executionModel: selectedExecutionBackend !== 'nola' && selectedExternalModelId ? selectedExternalModelId : undefined,
                        permissionProfile,
                        reasoningEffort: reasoningEffort === 'automatic' ? undefined : reasoningEffort,
                        replacement: options.replacement,
                        attachments: sentAttachments,
                        selectedExperts: sentExperts.length ? sentExperts.map(e => e.id) : undefined,
                        uiAction,
                    },
                );
                flushStreamDeltas();
                if (serial === generation && !sawTerminalEvent && !streamResult.sawTerminalEvent && !controller.signal.aborted) {
                    try {
                        const snap = await getV2ConversationRuntimeSnapshot(conv.conversationId);
                        if (serial !== generation) return;
                        runtimeSnapshot = snap;
                        if (isActiveConversationPhase(snap.phase)) {
                            reconnectAfterSendConvId = conv.conversationId;
                        } else if (snap.phase === 'failed' && snap.last_error) {
                            streamErrored = true;
                            error = snap.last_error;
                            rememberFailedPrompt();
                        }
                    } catch {
                        if (serial !== generation) return;
                        reconnectAfterSendConvId = conv.conversationId;
                    }
                }
                if (serial === generation && !reconnectAfterSendConvId) {
                    if (streamErrored) {
                        updateAssistant(markRunningToolCallsFailed);
                    }
                    const currentAssistant = messages.find(m => m.id === assistantId);
                    const hasAssistantOutput = currentAssistant ? !isEmptyAssistantMessage(currentAssistant) : false;
                    // Debounce sidebar list refresh and skip redundant plan fetch when plan mode is inactive.
                    if (preSendMessageCount === 0 || streamErrored) {
                        scheduleConversationListRefresh();
                    }
                    const shouldFetchPlan =
                        conversationPlan.enabled ||
                        conversationPlan.steps.length > 0 ||
                        conversationPlan.status !== 'idle';
                    try {
                        const [canonical, plan] = await refreshConversation(conv.conversationId, shouldFetchPlan);
                        if (serial === generation && active?.conversationId === conv.conversationId) {
                            if (plan) {
                                conversationPlan = plan;
                            }
                            if (streamErrored && canonical.messages.length <= preSendMessageCount && !hasAssistantOutput) {
                                applyCanonicalMessages(canonical.messages);
                                restoreSentDraft();
                            } else if (canonical.messages.length) {
                                applyCanonicalMessages(
                                    streamErrored
                                        ? mergeCanonicalWithPartialAssistant(
                                              canonical.messages,
                                              preSendMessageCount,
                                              currentAssistant,
                                              hasAssistantOutput,
                                          )
                                        : canonical.messages,
                                );
                            } else if (streamErrored && !hasAssistantOutput) {
                                messages = messages.filter(m => m.id !== userMsg.id && m.id !== assistantId);
                                restoreSentDraft();
                            }
                            applyHistoryUsage(canonical);
                        }
                    } catch {
                        if (serial === generation && streamErrored && !hasAssistantOutput) {
                            messages = messages.filter(m => m.id !== assistantId);
                        }
                    }
                }
            } catch (cause) {
                if (serial !== generation) return;
                flushStreamDeltas();
                if (!controller.signal.aborted) {
                    const unavailableExpert = cause instanceof ApiError && cause.code === 'expert_unavailable';
                    const staleEdit = options.replacement && cause instanceof ApiError && cause.status === 409 && errorMessage(cause).includes('conversation_revision_conflict');
                    const msg = staleEdit ? t($locale, 'chatEdit.stale') : unavailableExpert ? t($locale, 'rooms.mentionUnavailable') : errorMessage(cause);
                    const isBusyConflict = cause instanceof ApiError && cause.status === 409 && !unavailableExpert && !options.replacement;
                    const missingModel =
                        (cause instanceof ApiError &&
                            (cause.code === 'model_not_configured' || cause.code === 'no_model_configured')) ||
                        msg.includes('model_not_configured') ||
                        msg.includes('no_model_configured');
                    if (acceptedByHost && !sawTerminalEvent) {
                        reconnectAfterSendConvId = conv.conversationId;
                    } else if (isBusyConflict) {
                        restoreSentDraft();
                        messages = messages.filter(m => m.id !== userMsg.id && m.id !== assistantId);
                        reconnectAfterSendConvId = conv.conversationId;
                    } else if (missingModel) {
                        needsModelConfig = true;
                        restoreSentDraft();
                        messages = messages.filter(m => m.id !== userMsg.id && m.id !== assistantId);
                    } else {
                        error = msg;
                        rememberFailedPrompt();
                        updateAssistant(markRunningToolCallsFailed);
                        const currentAssistant = messages.find(m => m.id === assistantId);
                        const hasAssistantOutput = currentAssistant
                            ? !isEmptyAssistantMessage(currentAssistant)
                            : false;
                        let canonicalReloaded = false;
                        try {
                            const [canonical, plan] = await refreshConversation(conv.conversationId);
                            if (serial !== generation || active?.conversationId !== conv.conversationId) return;
                            if (plan) {
                                conversationPlan = plan;
                            }
                            canonicalReloaded = true;
                            applyHistoryUsage(canonical);
                            applyCanonicalMessages(
                                mergeCanonicalWithPartialAssistant(
                                    canonical.messages,
                                    preSendMessageCount,
                                    currentAssistant,
                                    hasAssistantOutput,
                                ),
                            );
                            if (canonical.messages.length <= preSendMessageCount && !hasAssistantOutput) {
                                restoreSentDraft();
                            }
                        } catch {
                            // Fall back to local cleanup when host is unreachable.
                        }
                        if (!canonicalReloaded && !hasAssistantOutput) {
                            messages = messages.filter(m => m.id !== userMsg.id && m.id !== assistantId);
                            restoreSentDraft();
                        }
                    }
                }
            } finally {
                flushStreamDeltas();
                if (streamController === controller) streamController = null;
                if (serial === generation && !reconnectAfterSendConvId) {
                    if (streamErrored) updateAssistant(markRunningToolCallsFailed);
                    const finalAssistant = messages.find(m => m.id === assistantId);
                    if (finalAssistant && isEmptyAssistantMessage(finalAssistant)) {
                        messages = messages.filter(m => m.id !== assistantId);
                    }
                    streaming = false;
                    cancellationNotice = null;
                    clearPendingInteractions();
                }
            }
        } finally {
            if (serial === generation) sending = false;
        }
        if (reconnectAfterSendConvId && serial === generation && active?.conversationId === reconnectAfterSendConvId) {
            void reconnectActiveTurn(reconnectAfterSendConvId, serial);
        } else if (serial === generation && active?.conversationId && queuedMessages.length > 0 && !streaming && !sending) {
            void drainNextQueuedMessage(active.conversationId, serial);
        }
    }

    async function send() {
        if ((streaming || cancelling) && active) {
            await enqueueActiveDraft('queue');
            return;
        }
        let promptText = draft;
        if (quotedMessage && quotedMessage.content.trim()) {
            const excerpt = quotedMessage.content
                .trim()
                .split('\n')
                .slice(0, 4)
                .map(line => `> ${line}`)
                .join('\n');
            promptText = promptText.trim() ? `${excerpt}\n\n${promptText}` : excerpt;
            quotedMessage = null;
        }
        await sendPrompt(promptText, attachments);
    }

    async function submitInteractionResponse(
        kind: 'permission' | 'question',
        requestId: string,
        sendFn: (convId: string) => Promise<void>,
    ) {
        if (!active || (kind === 'permission' ? permissionSubmitting : questionSubmitting)) return;
        const convId = active.conversationId;
        const serial = generation;
        if (kind === 'permission') permissionSubmitting = true;
        else questionSubmitting = true;
        error = '';
        const dequeue = () => {
            if (kind === 'permission') pendingPermissions = dequeueByRequestId(pendingPermissions, requestId);
            else { pendingQuestions = dequeueByRequestId(pendingQuestions, requestId); questionAnswerDraft = ''; }
        };
        try {
            await sendFn(convId);
            if (isCurrentConversation(convId, serial)) dequeue();
        } catch (cause) {
            if (isCurrentConversation(convId, serial)) {
                if (cause instanceof ApiError && [404, 409, 410].includes(cause.status)) {
                    dequeue();
                    setStatusNotice(t($locale, 'chatPermission.inactive'), 4000);
                } else {
                    error = errorMessage(cause);
                }
            }
        } finally {
            if (serial === generation) {
                if (kind === 'permission') permissionSubmitting = false;
                else questionSubmitting = false;
            }
        }
    }

    async function handlePermissionDecision(decision: V2PermissionResolution) {
        const prompt = pendingPermission;
        if (prompt) await submitInteractionResponse('permission', prompt.requestId, convId => respondV2Permission(convId, prompt.requestId, decision));
    }

    async function handleQuestionAnswer(answer: string | null) {
        const q = pendingQuestion;
        if (q) await submitInteractionResponse('question', q.requestId, convId => respondV2UserInput(convId, q.requestId, answer));
    }

    function replaceSurfaceSnapshot(nextSnap: UiSnapshot) {
        const nextKey = uiIdentityKey(nextSnap.identity);
        messages = messages.map(m => {
            if (!m.uiSurfaces?.some(s => uiIdentityKey(s.identity) === nextKey)) return m;
            return {
                ...m,
                uiSurfaces: upsertUiSurface(m.uiSurfaces, nextSnap),
            };
        });
    }

    async function handleSurfaceInteraction(
        interaction: UiInteraction,
        requestId: string,
        submittedAtMs: number,
    ): Promise<UiSubmissionOutcome> {
        if (!active) return { status: 'rejected', message: t($locale, 'chatPage.noSession') };
        const convId = active.conversationId;
        const serial = generation;
        if (sending || streaming || cancelling || surfaceCommitConversation !== null) {
            return { status: 'rejected', message: t($locale, 'chatPage.surfaceBusy') };
        }
        surfaceCommitConversation = convId;
        const result = await submitV2UiInteraction(convId, interaction, requestId, submittedAtMs)
            .finally(() => { surfaceCommitConversation = null; });
        if (!isCurrentConversation(convId, serial)) {
            return result.outcome;
        }
        if (result.snapshot) {
            replaceSurfaceSnapshot(result.snapshot);
        }
        if (result.outcome.status === 'committed' && result.actionId) {
            const summary = result.summary || result.actionId;
            const uiAction: V2UiActionPayload = result.uiAction ?? {
                actionId: result.actionId,
                surfaceId: interaction.identity.surface_id,
                dataModel: {},
                summary,
            };
            // Stream the agent's follow-up reaction with structured ui_action metadata
            void sendPrompt(uiAction.summary, [], uiAction, { preserveDraft: true });
        }
        return result.outcome;
    }

    async function copyMessage(msg: V2Message) {
        const ok = await copyTextToClipboard(msg.content);
        if (!ok) {
            pushToast(t($locale, 'chatPage.copyFailed'), 'error');
            return;
        }
        const prevTimer = copyTimers.get(msg.id);
        if (prevTimer !== undefined) clearTimeout(prevTimer);
        copiedMessageIds = { ...copiedMessageIds, [msg.id]: true };
        const timer = setTimeout(() => {
            copyTimers.delete(msg.id);
            const next = { ...copiedMessageIds };
            delete next[msg.id];
            copiedMessageIds = next;
        }, 1800);
        copyTimers.set(msg.id, timer);
    }

    function isCurrentConversation(convId: string, serial: number): boolean {
        return serial === generation && active?.conversationId === convId;
    }

    function requestEditAndResend(index: number) {
        if (streaming || sending || !active) return;
        confirmEditIndex = confirmEditIndex === index ? null : index;
    }

    async function replaceMessage(msg: V2Message, text: string) {
        if (streaming || sending || !active) return;
        const latestUser = messages.slice().reverse().find(item => item.role === 'user');
        if (msg.seq === undefined || latestUser?.seq === undefined) {
            error = t($locale, 'chatConversations.invalidResponse');
            return;
        }
        await sendPrompt(text, msg.attachments ?? [], undefined, {
            preserveDraft: true, experts: msg.expertMentions ?? [],
            replacement: { fromSeq: msg.seq, latestUserSeq: latestUser.seq },
        });
    }

    async function regenerateFrom(index: number) {
        const msg = messages.slice(0, index).reverse().find(item => item.role === 'user');
        if (!msg) return;
        let lastAssistantIndex = -1;
        for (let i = messages.length - 1; i >= 0; i--) {
            if (messages[i].role === 'assistant') {
                lastAssistantIndex = i;
                break;
            }
        }
        const hasLaterTurns =
            (lastAssistantIndex >= 0 && index < lastAssistantIndex) ||
            messages.slice(index + 1).some(item => item.role === 'user' || item.role === 'assistant');
        if (hasLaterTurns && confirmation) {
            const confirmed = await confirmation.ask({
                title: t($locale, 'chatInspector.regenerate'),
                description: t($locale, 'chatInspector.regenerateTruncateConfirm'),
                confirmLabel: t($locale, 'chatInspector.regenerate'),
                destructive: true,
            });
            if (!confirmed) return;
        }
        await replaceMessage(msg, msg.content);
    }

    async function retryFailedTurn() {
        if (streaming || sending) return;
        const failed = lastFailedPrompt;
        const userIdx = lastUserMessageIndex;
        const userMsg = userIdx >= 0 ? messages[userIdx] : null;
        if (
            active &&
            userMsg &&
            typeof userMsg.seq === 'number' &&
            (!failed || userMsg.content === failed.text)
        ) {
            lastFailedPrompt = null;
            await regenerateFrom(userIdx + 1);
            return;
        }
        if (failed) {
            lastFailedPrompt = null;
            error = '';
            const preserveCurrentDraft = draft.trim().length > 0 && draft.trim() !== failed.text;
            if (!preserveCurrentDraft && failed.experts.length && selectedExperts.length === 0) {
                selectedExperts = [...failed.experts];
            }
            await sendPrompt(failed.text, failed.attachments, failed.uiAction, {
                preserveDraft: preserveCurrentDraft,
                experts: failed.experts,
            });
            return;
        }
        if (userMsg) {
            await regenerateFrom(userIdx + 1);
        }
    }

    function onComposerKeydown(event: KeyboardEvent) {
        if (slashPickerOpen && filteredSlashCommands.length > 0) {
            const isSlashDisabled = (cmd: SlashCommandItem) => Boolean(cmd.requiresActiveConversation && !active);
            const stepSlashHighlight = (delta: 1 | -1) => {
                const len = filteredSlashCommands.length;
                for (let i = 1; i <= len; i++) {
                    const nextIdx = (slashHighlightIdx + delta * i + len) % len;
                    if (!isSlashDisabled(filteredSlashCommands[nextIdx])) {
                        slashHighlightIdx = nextIdx;
                        return;
                    }
                }
            };
            if (event.key === 'Escape') {
                event.preventDefault();
                closeSlashPicker();
                return;
            }
            if (event.key === 'ArrowDown') {
                event.preventDefault();
                stepSlashHighlight(1);
                return;
            }
            if (event.key === 'ArrowUp') {
                event.preventDefault();
                stepSlashHighlight(-1);
                return;
            }
            if (
                (event.key === 'Enter' || event.key === 'Tab') &&
                !event.shiftKey &&
                !isImeComposingKeyEvent(event, lastCompositionEndMs)
            ) {
                const candidate = filteredSlashCommands[slashHighlightIdx];
                const target =
                    candidate && !isSlashDisabled(candidate)
                        ? candidate
                        : filteredSlashCommands.find(cmd => !isSlashDisabled(cmd));
                if (target) {
                    event.preventDefault();
                    selectSlashCommand(target);
                    return;
                }
            }
        }
        if (expertPickerOpen) {
            if (event.key === 'Escape') {
                event.preventDefault();
                closeExpertPicker();
                return;
            }
            if (event.key === 'ArrowDown') {
                event.preventDefault();
                if (filteredExperts.length > 0) {
                    expertHighlightIdx = (expertHighlightIdx + 1) % filteredExperts.length;
                    scrollHighlightedExpertIntoView();
                }
                return;
            }
            if (event.key === 'ArrowUp') {
                event.preventDefault();
                if (filteredExperts.length > 0) {
                    expertHighlightIdx = (expertHighlightIdx - 1 + filteredExperts.length) % filteredExperts.length;
                    scrollHighlightedExpertIntoView();
                }
                return;
            }
            if (
                event.key === 'Enter' &&
                !event.shiftKey &&
                !isImeComposingKeyEvent(event, lastCompositionEndMs) &&
                filteredExperts.length > 0
            ) {
                event.preventDefault();
                const target = filteredExperts[expertHighlightIdx] ?? filteredExperts[0];
                if (target) selectExpert(target);
                return;
            }
        }
        if (event.key !== 'Enter') return;
        if (!isImeComposingKeyEvent(event, lastCompositionEndMs)) {
            if (cachedSendShortcut === 'mod_enter') {
                if (event.metaKey || event.ctrlKey) {
                    event.preventDefault();
                    void send();
                }
            } else if (!event.shiftKey) {
                event.preventDefault();
                void send();
            }
        }
    }

    function handleSelectWelcomePrompt(prompt: string) {
        draft = prompt;
        saveDraftForKey(currentDraftKey());
        void tick().then(() => {
            if (composerEl) {
                composerEl.focus();
                composerEl.setSelectionRange(prompt.length, prompt.length);
            }
        });
    }

    onMount(() => {
        void ensureToolsetsLoaded();
        if (!active) restoreDraftForKey(NEW_DRAFT_KEY);
        const handleContentNav = (event: Event) => {
            if (!(event instanceof CustomEvent) || typeof event.detail !== 'string') return;
            const target = new URL(event.detail, window.location.origin);
            if (target.pathname !== '/chat') {
                event.preventDefault();
                openManagementTab(target.pathname + target.search + target.hash);
            }
        };
        const handleModelsUpdated = () => {
            void refreshHostIdentity();
            void refreshModelChoices();
        };
        const handleOpenChatWithPrompt = (event: Event) => {
            if (!(event instanceof CustomEvent) || !event.detail || typeof event.detail !== 'object') return;
            const detail = event.detail as OpenChatWithPromptDetail;
            if (typeof detail.prompt !== 'string' || !detail.prompt.trim()) return;
            event.preventDefault();
            if (detail.newConversation) {
                startNewChat();
            } else {
                handleSelectContentTab(conversationTabKey);
            }
            handleSelectWelcomePrompt(detail.prompt);
        };
        const handlePreferencesChanged = () => {
            const prefs = readWebPreferences();
            cachedSendShortcut = prefs.sendShortcut;
            if (!active) {
                selectedExecutionBackend = prefs.defaultExecutionBackend;
                const extDef = prefs.defaultExecutionBackend !== 'nola'
                    ? prefs.externalAgentDefaults?.[prefs.defaultExecutionBackend]
                    : undefined;
                selectedExternalModelId = extDef?.modelId ?? '';
                if (!hasPerConversationReasoningOverride) {
                    reasoningEffort = extDef?.reasoningEffort
                        ? normalizeV2ReasoningEffort(extDef.reasoningEffort)
                        : prefs.defaultReasoningEffort;
                }
            }
        };
        const flushPageDrafts = () => flushAllDraftSyncTimers(true);
        window.addEventListener('pagehide', flushPageDrafts);
        window.addEventListener(workspaceContentNavigationEvent, handleContentNav);
        window.addEventListener('nola:models-updated', handleModelsUpdated);
        window.addEventListener('nola:preferences-changed', handlePreferencesChanged);
        window.addEventListener(openChatWithPromptEvent, handleOpenChatWithPrompt);
        const stopColorObserver = observeExpertBubbleColors(() => {
            expertColorVersion++;
        });
        void refreshModelChoices();
        void ensureExpertsLoaded();
        void refreshHostIdentity();

        let disposed = false;
        const bootController = new AbortController();
        const bootGeneration = generation;

        void (async () => {
            try {
                const url = new URL(window.location.href);
                const initialContent = url.searchParams.get('content');
                const initialPrompt = url.searchParams.get('prompt');
                const initialNewChat = url.searchParams.get('new') === '1';
                if (initialContent) {
                    openManagementTab(initialContent);
                }
                const requestedId = url.searchParams.get('conversation');
                if (requestedId) {
                    const conv = await getV2Conversation(requestedId, bootController.signal);
                    if (disposed || bootController.signal.aborted || generation !== bootGeneration) return;
                    await openConversation(conv, Boolean(initialContent));
                } else if (!initialNewChat) {
                    const existing = await listV2Conversations(bootController.signal);
                    if (disposed || bootController.signal.aborted || generation !== bootGeneration) return;
                    if (existing.length > 0) {
                        await openConversation(existing[0], Boolean(initialContent));
                    }
                }
                if (initialPrompt && !disposed) {
                    handleSelectWelcomePrompt(initialPrompt);
                }
            } catch {
                // Start cleanly with an empty workspace when no conversation exists yet.
            }
        })();

        return () => {
            disposed = true;
            bootController.abort();
            window.removeEventListener('pagehide', flushPageDrafts);
            window.removeEventListener(workspaceContentNavigationEvent, handleContentNav);
            window.removeEventListener('nola:models-updated', handleModelsUpdated);
            window.removeEventListener('nola:preferences-changed', handlePreferencesChanged);
            window.removeEventListener(openChatWithPromptEvent, handleOpenChatWithPrompt);
            stopColorObserver();
            // Detach SSE reader on unmount WITHOUT killing the Host run!
            cancelPendingScroll();
            leaveConversation();
            flushAllDraftSyncTimers();
            if (statusNoticeTimer !== undefined) {
                clearTimeout(statusNoticeTimer);
                statusNoticeTimer = undefined;
            }
            if (conversationListRefreshTimer !== undefined) {
                clearTimeout(conversationListRefreshTimer);
                conversationListRefreshTimer = undefined;
            }
            for (const timer of copyTimers.values()) clearTimeout(timer);
            copyTimers.clear();
        };
    });
</script>

{#snippet modelPicker()}
    <RuntimePickerPopover
        executionBackend={selectedExecutionBackend}
        externalModelId={selectedExternalModelId}
        selectedNolaModelId={selectedModelId}
        {reasoningEffort}
        nolaModels={modelChoices}
        {externalBackends}
        disabled={streaming || loading}
        onSelectExecutionBackend={backendId => {
            selectedExecutionBackend = backendId;
            const prefs = readWebPreferences();
            if (backendId !== 'nola') {
                const extDef = prefs.externalAgentDefaults?.[backendId];
                selectedExternalModelId = extDef?.modelId ?? '';
                if (!hasPerConversationReasoningOverride) {
                    reasoningEffort = extDef?.reasoningEffort
                        ? normalizeV2ReasoningEffort(extDef.reasoningEffort)
                        : prefs.defaultReasoningEffort;
                }
            } else {
                selectedExternalModelId = '';
                if (!hasPerConversationReasoningOverride) {
                    reasoningEffort = prefs.defaultReasoningEffort;
                }
            }
        }}
        onSelectNolaModel={modelId => void handleModelChange(modelId)}
        onSelectExternalModel={modelId => {
            selectedExternalModelId = modelId;
        }}
        onSelectReasoningEffort={effort => void handleReasoningEffortChange(effort)}
        onConfigureModels={() => openManagementTab('/models')}
    />
{/snippet}

<svelte:window
    bind:innerWidth={viewportWidth}
    onclick={event => {
        const target = event.target;
        if (accessOpen && target instanceof Node && !accessPanel?.contains(target) && !accessButton?.contains(target)) {
            accessOpen = false;
        }
        if (
            slashPickerOpen &&
            target instanceof Node &&
            !slashPopupEl?.contains(target) &&
            !composerEl?.contains(target)
        ) {
            closeSlashPicker();
        }
        if (
            expertPickerOpen &&
            target instanceof Node &&
            !expertPopupEl?.contains(target) &&
            !expertToggleBtnEl?.contains(target) &&
            !composerEl?.contains(target)
        ) {
            closeExpertPicker();
        }
    }}
    onkeydown={event => {
        if (event.defaultPrevented) return;
        if (event.key === 'Escape') {
            if (accessOpen) {
                event.preventDefault();
                accessOpen = false;
                accessButton?.focus();
            } else if (slashPickerOpen) {
                event.preventDefault();
                closeSlashPicker(true);
            } else if (expertPickerOpen) {
                event.preventDefault();
                closeExpertPicker(true);
            } else if (transcriptSearchOpen) {
                event.preventDefault();
                closeTranscriptSearch();
            } else if (confirmEditIndex !== null) {
                event.preventDefault();
                confirmEditIndex = null;
            }
        } else if (
            (event.key === 'PageUp' || event.key === 'ArrowUp' || event.key === 'Home')
            && !event.metaKey && !event.ctrlKey && !event.altKey
            && isPinnedToBottom
            && lastScrollTop > 0
        ) {
            const target = event.target as HTMLElement | null;
            const isEditable = Boolean(
                target && (
                    target.tagName === 'INPUT'
                    || target.tagName === 'TEXTAREA'
                    || target.tagName === 'SELECT'
                    || target.isContentEditable
                )
            );
            if (!isEditable) {
                disengageFollowForUserScroll();
            }
        }
    }}
/>
<svelte:head><title>{activeTabTitle} — Nola</title></svelte:head>
<ConfirmationDialog bind:this={confirmation} />
<ExpertRoomManager
    open={expertManagerOpen}
    conversationId={active?.conversationId ?? null}
    attachedRoomId={attachedRoom?.id ?? null}
    onclose={async () => {
        expertManagerOpen = false;
        await tick();
        if (!expertManagerOpen) expertToggleBtnEl?.focus({ preventScroll: true });
    }}
    onupdated={(nextExperts, nextRooms) => {
        availableExperts = nextExperts;
        availableRooms = nextRooms;
        expertsLoaded = true;
    }}
    onattachRoom={room => {
        attachedRoom = room;
    }}
/>

{#snippet folderIcon(size = 14)}
    <svg class="inline-icon-svg" width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />
    </svg>
{/snippet}

{#snippet composerContext()}
    <div class="composer-context-bar">
        <button type="button" class="composer-context-pill workspace-pill-btn"
            aria-label={t($locale, 'chatWorkspace.title') + (activeWorkspaceDisplay ? ' · ' + activeWorkspaceDisplay : '')}
            title={activeWorkspaceFullPath || t($locale, 'chatWorkspace.title')} disabled={streaming} onclick={openWorkspacePicker}>
            {@render folderIcon(13.5)}
            <span class="workspace-pill-label">{activeWorkspaceDisplay || t($locale, 'chatWorkspace.title')}</span>
            {#if hostWorkspaceIsScratch}<span class="workspace-sandbox-tag">{t($locale, 'chatWorkspace.sandboxBadge')}</span>{/if}
        </button>
        <button bind:this={expertToggleBtnEl} type="button" class="composer-context-pill" class:active={expertPickerOpen}
            disabled={streaming} aria-expanded={expertPickerOpen} aria-label={t($locale, 'chatInspector.mentionExpert')} onclick={toggleExpertPicker}>
            <span class="context-at" aria-hidden="true">@</span>
            <span class="expert-label">{t($locale, 'rooms.experts')}</span>
        </button>
    </div>
{/snippet}

<div class="chat-shell" class:sidebar-collapsed={!sidebarOpen} style:--sidebar-width="{panelLayout.sidebar}px">
    <aside id="chat-sidebar-panel" class="chat-sidebar" aria-label={t($locale, 'chatInspector.list.conversations')}>
        <div class="sidebar-top">
            {#if sidebarOpen}
                <button type="button" class="sidebar-brand" aria-label="Nola" onclick={() => handleSelectContentTab(conversationTabKey)}>Nola</button>
            {/if}
            <div class="sidebar-tools">
                <button type="button" class="icon-btn sidebar-toggle" title={t($locale, 'shell.toggleSidebar')} aria-label={t($locale, 'shell.toggleSidebar')} aria-expanded={sidebarOpen} onclick={() => (sidebarOpen = !sidebarOpen)}>
                    <PrototypeIcon name="sidebar" size={16} />
                </button>
                <button type="button" class="icon-btn new-conversation" title={t($locale, 'shell.conversations.new')} aria-label={t($locale, 'shell.conversations.new')} disabled={streaming} onclick={() => (conversationManager ? void conversationManager.createConversation() : startNewChat())}>
                    <PrototypeIcon name="edit" size={16} />
                </button>
                <button type="button" class="icon-btn" title={t($locale, 'shell.toggleAppearance')} aria-label={t($locale, 'shell.toggleAppearance')} onclick={toggleAppearance}>
                    <PrototypeIcon name={$darkAppearance ? 'sun' : 'moon'} size={16} />
                </button>
            </div>
        </div>

        <DesktopPluginNavigation
            selectedPath={selectedContentTab?.kind === 'page' ? selectedContentTab.path : ''}
            compact={!sidebarOpen}
            onopen={openManagementTab}
            onpages={(pages, removed) => {
                desktopPluginPages = pages;
                if (!removed.size) return;
                const removedIds = new Set([...removed].map(p => extractPluginPageId(p)).filter(Boolean));
                for (const tab of contentTabs.items) {
                    if (tab.kind === 'page') {
                        const pid = extractPluginPageId(tab.path);
                        if (pid && removedIds.has(pid)) {
                            void handleCloseContentTab(tab.key);
                        }
                    }
                }
            }}
        />

        <WorkspacePrimaryQuickNav
            selectedPath={selectedContentTab?.kind === 'page' ? selectedContentTab.path : ''}
            compact={!sidebarOpen}
            onopen={openManagementTab}
        />

        <div class="sidebar-body" hidden={!sidebarOpen}>
            <ChatConversationManager
                    bind:this={conversationManager}
                    layout="sidebar"
                    activePreview={activeSidebarPreview}
                    activeId={active?.conversationId ?? null}
                    {generation}
                    busy={streaming}
                    hasMessages={messages.length > 0}
                    onselect={conv => void openConversation(conv)}
                    onchange={ev => {
                        if (ev.type === 'deleted') {
                            cancelDraftWrites(ev.conversationId);
                            conversationDrafts.delete(ev.conversationId);
                            conversationMessageCache.delete(ev.conversationId);
                            if (ev.conversationId === active?.conversationId) {
                                leaveConversation();
                                active = null;
                                messages = [];
                                reasoningOpenByMessage = {};
                                sessionUsage = emptyV2TokenUsage();
        sessionContextBreakdown = null;
                                conversationWorkspacePath = '';
                                permissionProfile = defaultPermissionProfile;
                                newChatPermissionTouched = false;
                                restoreDraftForKey(NEW_DRAFT_KEY);
                                syncUrl(null);
                            }
                        } else if ((ev.type === 'renamed' || ev.type === 'refreshed') && ev.conversation && ev.conversationId === active?.conversationId) {
                            active = ev.conversation;
                        }
                    }}
                />
        </div>

        <footer class="sidebar-footer">
            <button type="button" class="sidebar-action sidebar-footer-item"
                class:active={selectedContentTab?.kind === 'page' && selectedContentTab.path.startsWith('/settings')}
                title={t($locale, 'shell.settings')} aria-label={t($locale, 'shell.settings')}
                onclick={() => openManagementTab('/settings?section=general')}>
                <PrototypeIcon name="settings" size={16} />
                {#if sidebarOpen}<span>{t($locale, 'shell.settings')}</span>{/if}
            </button>
        </footer>
        {#if sidebarOpen && viewportWidth > 760}
            <PanelResizeHandle label={t($locale, 'shell.resizeSidebar')} controls="chat-sidebar-panel"
                value={panelLayout.sidebar} min={220} max={panelLayout.sidebarMax} defaultValue={layoutDefaults.sidebar}
                onchange={next => setWorkspaceWidth('sidebar', next)} />
        {/if}
    </aside>

    <main id="page-main" tabindex="-1" class="chat-main">
        <header class="workspace-topbar">
            {#if viewportWidth <= 760}
                <button type="button" class="icon-btn" aria-label={t($locale, 'chatPage.openConversations')} onclick={() => navigateWorkspace('/conversations')}>
                    <PrototypeIcon name="back" size={18} />
                </button>
                <button type="button" class="icon-btn" title={t($locale, 'shell.conversations.new')} aria-label={t($locale, 'shell.conversations.new')} disabled={streaming} onclick={startNewChat}>
                    <PrototypeIcon name="plus" size={18} />
                </button>
            {/if}
            <ConversationContentTabsView
                bind:this={contentTitle}
                modelPicker={viewportWidth <= 760 && isConversationTabActive ? modelPicker : undefined}
                state={contentTabs}
                title={activeTabTitle}
                pageTitles={pluginPageTitles}
                {ownerKey}
                conversationId={active?.conversationId ?? null}
                canRename={!!active && !streaming}
                onselect={handleSelectContentTab}
                onclose={handleCloseContentTab}
                onrename={renameConversation}
            />
            {#if isConversationTabActive}
                <div class="topbar-actions">
                    {#snippet secondaryActions()}
                        {#if hostOnline && !isUnauthorizedError && isRemoteHost}
                            <button
                                type="button"
                                class="topbar-pill topbar-icon-pill host-status-pill online"
                                data-testid="host-status-pill"
                                title={t($locale, 'chatPage.hostOnlinePill', { host: hostDisplayName || t($locale, 'chatPage.localHost') })}
                                aria-label={t($locale, 'chatPage.hostOnlinePill', { host: hostDisplayName || t($locale, 'chatPage.localHost') })}
                                onclick={() => { moreActions?.close(true); openManagementTab('/settings?section=host'); }}
                            >
                                <span class="host-status-dot" aria-hidden="true"></span>
                                <svg class="topbar-svg-icon host-monitor-icon" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                                    <rect x="2" y="3" width="20" height="14" rx="2" />
                                    <path d="M8 21h8M12 17v4" />
                                </svg>
                                <span class="host-status-text">
                                    {hostDisplayName || t($locale, 'chatPage.localHost')} · {t($locale, 'chatPage.hostOnline')}
                                </span>
                            </button>
                        {/if}
                    {/snippet}
                    {#if viewportWidth > 600}{@render secondaryActions()}{/if}
                    {#if active && !inspectorOpen && activeBackgroundTaskCount > 0}
                        <button
                            type="button"
                            class="topbar-pill topbar-icon-pill bg-tasks-pill"
                            data-testid="bg-tasks-pill"
                            title={t($locale, 'chatInspector.coordinatingTasks', { count: activeBackgroundTaskCount })}
                            aria-label={t($locale, 'chatInspector.coordinatingTasks', { count: activeBackgroundTaskCount })}
                            onclick={() => {
                                inspectorTab = 'tasks';
                                inspectorOpen = true;
                            }}
                        >
                            <span class="bg-tasks-dot" aria-hidden="true"></span>
                            <span class="bg-tasks-count">{activeBackgroundTaskCount}</span>
                        </button>
                    {/if}
                    <LocalModelStatusIndicator />
                    {#snippet searchAction(compact: boolean)}
                        <button
                            type="button"
                            class={compact ? "topbar-pill topbar-icon-pill" : "topbar-icon-btn"}
                            class:active={transcriptSearchOpen}
                            data-testid="transcript-search-toggle"
                            title={t($locale, 'chatPage.searchConversation')}
                            aria-label={t($locale, 'chatPage.searchConversation')}
                            aria-pressed={transcriptSearchOpen}
                            onclick={() => {
                                if (compact) moreActions?.close();
                                if (transcriptSearchOpen) closeTranscriptSearch();
                                else openTranscriptSearch();
                            }}
                        >
                            <svg class="topbar-svg-icon" viewBox="0 0 24 24" aria-hidden="true">
                                <circle cx="11" cy="11" r="7" />
                                <path d="m20 20-3.5-3.5" />
                            </svg>
                            {#if compact}<span class="topbar-btn-label">{t($locale, 'chatPage.searchConversation')}</span>{/if}
                        </button>
                    {/snippet}
                    {#if viewportWidth > 600}{@render searchAction(false)}{/if}
                    <div class="topbar-permission-anchor">
                        <button type="button" class="topbar-pill permission-control" bind:this={accessButton}
                            class:active={accessOpen} class:unrestricted={selectedExecutionBackend === 'nola' && permissionProfile === 'allow_all'}
                            aria-expanded={accessOpen} aria-label={[t($locale, 'chatSession.permission'), accessSummary].join(' · ')}
                            title={accessSummary} onclick={toggleAccess}>
                            <svg class="permission-icon" aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
                                <path d="M12 3 4 6v6c0 4.5 4 7.5 8 9 4-1.5 8-4.5 8-9V6Z" />
                                {#if permissionProfile === 'allow_all'}
                                    <path d="M12 8v4m0 3v.1" />
                                {:else if permissionProfile === 'cautious'}
                                    <rect x="9" y="11" width="6" height="5" rx="1" /><path d="M10 11V9a2 2 0 0 1 4 0v2" />
                                {:else}
                                    <path d="m8.5 12 2.5 2.5 4.5-5" />
                                {/if}
                            </svg>
                            <span class="permission-name">{accessLabel} ·</span>
                            <span class="set-name">{selectedSetNames[0] ?? toolsetSummary}</span>
                            {#if selectedSetNames.length > 1}<span class="permission-extra">+{selectedSetNames.length - 1}</span>{/if}
                        </button>
                        {#if accessOpen}
                            <div class="toolset-popover" bind:this={accessPanel}>
                                {#if selectedExecutionBackend === 'nola'}
                                    <label class="access-mode">
                                        {t($locale, 'chatSession.permission')}
                                        <select class="toolbar-select" aria-label={t($locale, 'chatSession.permission')}
                                            value={permissionProfile} disabled={permissionSaving || loading}
                                            onchange={e => void handlePermissionModeChange(e.currentTarget.value as V2PermissionProfile)}>
                                            <option value="workspace_auto">{t($locale, 'chatSession.workspaceAuto')}</option>
                                            <option value="cautious">{t($locale, 'chatSession.cautious')}</option>
                                            <option value="allow_all">{t($locale, 'chatSession.allowAll')}</option>
                                        </select>
                                    </label>
                                {/if}
                                <details bind:open={setsExpanded}>
                                    <summary>
                                        {t($locale, 'customTools.chatToolsetsLabel')}
                                        <small>{toolsetSummary}</small>
                                        {#if hasReadOnlySet}<small>{t($locale, 'customTools.readOnly')}</small>{/if}
                                    </summary>
                                    <button type="button" class="toolset-popover-item" class:selected={activeToolsetIds.length === 0}
                                        aria-pressed={activeToolsetIds.length === 0} disabled={toolsetSaving || streaming || sending || loading}
                                        onclick={() => { void updateActiveToolsets([]); accessOpen = false; }}>
                                        <span class="toolset-popover-title">{t($locale, 'customTools.inherit')}</span>
                                    </button>
                                    {#if availableToolsets.length === 0}
                                        <div class="toolset-popover-empty">{t($locale, 'customTools.chatToolsetsEmpty')}</div>
                                    {:else}
                                        {#each availableToolsets as ts (ts.id)}
                                            {@const tsDesc = localizedChatToolset(ts, 'desc')}
                                            <button type="button" class="toolset-popover-item" class:selected={activeToolsetIds.includes(ts.id)}
                                                aria-pressed={activeToolsetIds.includes(ts.id)} disabled={toolsetSaving || streaming || sending || loading}
                                                onclick={() => toggleConversationToolset(ts.id)}>
                                                <span class="toolset-popover-row">
                                                    <span class="toolset-popover-title">{localizedChatToolset(ts, 'name')}</span>
                                                    {#if expertSetIds.includes(ts.id)}<span class="toolset-popover-badge">{t($locale, 'rooms.experts')}</span>{/if}
                                                    {#if ts.read_only_only}<span class="toolset-popover-badge">{t($locale, 'customTools.readOnly')}</span>{/if}
                                                </span>
                                                {#if tsDesc}<span class="toolset-popover-desc">{tsDesc}</span>{/if}
                                            </button>
                                        {/each}
                                    {/if}
                                    <small class="toolset-note">{t($locale, 'customTools.strict')}</small>
                                    <div class="toolset-popover-foot">
                                        <button type="button" class="toolset-popover-manage" onclick={() => { accessOpen = false; navigateWorkspace('/capabilities?tab=toolsets'); }}>
                                            {t($locale, 'customTools.chatToolsetsManage')} →
                                        </button>
                                    </div>
                                </details>
                            </div>
                        {/if}
                    </div>
                    {#snippet inspectorActions(compact: boolean)}
                        <div class={compact ? "mobile-inspector-actions" : "topbar-inspector-segments"} role="group" aria-label={t($locale, 'chatInspector.panel')}>
                            {#each INSPECTOR_REGIONS as region (region.id)}
                                {@const activeRegion = inspectorOpen && inspectorTab === region.id}
                                {@const regionLabel = t($locale, region.labelKey)}
                                <button
                                    type="button"
                                    id={!inspectorOverlay ? `inspector-tab-${region.id}` : undefined}
                                    class={compact ? "topbar-pill topbar-icon-pill" : "topbar-inspector-seg"}
                                    class:active={activeRegion}
                                    data-testid={`inspector-toggle-${region.id}`}
                                    title={regionLabel}
                                    aria-label={regionLabel}
                                    aria-pressed={activeRegion}
                                    onclick={() => {
                                        if (compact) moreActions?.close();
                                        toggleInspectorRegion(region.id);
                                    }}
                                >
                                    {#if region.id === 'tasks'}
                                        <PrototypeIcon name="progress" size={14} />
                                    {:else if region.id === 'artifacts'}
                                        <PrototypeIcon name="artifacts" size={14} />
                                    {:else}
                                        <PrototypeIcon name="overview" size={14} />
                                    {/if}
                                    <span class={compact ? "topbar-btn-label" : "topbar-seg-label"}>{compact ? regionLabel : t($locale, region.shortLabelKey)}</span>
                                </button>
                            {/each}
                        </div>
                    {/snippet}
                    {#if viewportWidth > 600}{@render inspectorActions(false)}{/if}
                    {#if viewportWidth <= 600}
                        <div class="topbar-more">
                            <ActionDisclosure bind:this={moreActions} iconOnly label={t($locale, 'chatInspector.moreActions')}>
                                {@render inspectorActions(true)}
                                {@render searchAction(true)}
                                {#if active}
                                    <button type="button" class="topbar-pill topbar-icon-pill" disabled={streaming}
                                        onclick={() => { moreActions?.close(); void contentTitle?.beginRename(); }}>
                                        <svg aria-hidden="true" viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor">
                                            <path d="M11.5 2.5a1.4 1.4 0 0 1 2 2L5 13l-3 .7.7-3z" />
                                        </svg>
                                        <span class="topbar-btn-label">{t($locale, 'chatConversations.rename')}</span>
                                    </button>
                                {/if}
                                {@render secondaryActions()}
                            </ActionDisclosure>
                        </div>
                    {/if}
                </div>
            {:else}
                <div class="topbar-actions">
                    <LocalModelStatusIndicator />
                </div>
            {/if}
        </header>

        <div
            class="chat-stage"
            role="region"
            id={contentTabDomId('panel', ownerKey, conversationTabKey)}
            aria-labelledby={contentTabDomId('tab', ownerKey, conversationTabKey)}
            hidden={managementContentSelected}
        >
            <div class="chat-stage-columns">
                <div class="chat-conversation-column" class:welcome={!loading && messages.length === 0}>
                    {#if transcriptSearchOpen}
                        <div class="transcript-search-bar" role="search" data-testid="transcript-search-bar">
                            <input bind:this={transcriptSearchInputEl} type="search" class="transcript-search-input"
                                bind:value={transcriptSearchQuery} placeholder={t($locale, 'chatPage.searchConversationPlaceholder')}
                                aria-label={t($locale, 'chatPage.searchConversation')} oninput={() => { transcriptSearchIndex = 0; }}
                                onkeydown={event => {
                                    if (event.key === 'Enter') { event.preventDefault(); stepTranscriptSearch(event.shiftKey ? -1 : 1); }
                                    else if (event.key === 'Escape') { event.preventDefault(); closeTranscriptSearch(); }
                                }} />
                            <span class="transcript-search-count" aria-live="polite">
                                {transcriptSearchMatches.length > 0 ? `${((transcriptSearchIndex % transcriptSearchMatches.length) + transcriptSearchMatches.length) % transcriptSearchMatches.length + 1} / ${transcriptSearchMatches.length}` : '0 / 0'}
                            </span>
                            <button type="button" class="transcript-search-btn" disabled={!transcriptSearchMatches.length} title={t($locale, 'chatPage.searchPrev')} aria-label={t($locale, 'chatPage.searchPrev')} onclick={() => stepTranscriptSearch(-1)}>↑</button>
                            <button type="button" class="transcript-search-btn" disabled={!transcriptSearchMatches.length} title={t($locale, 'chatPage.searchNext')} aria-label={t($locale, 'chatPage.searchNext')} onclick={() => stepTranscriptSearch(1)}>↓</button>
                            <button type="button" class="transcript-search-btn" title={t($locale, 'chatInspector.close')} aria-label={t($locale, 'chatInspector.close')} onclick={closeTranscriptSearch}>×</button>
                        </div>
                    {/if}
                    <div class="transcript-stage">
                    <div
                        class="transcript"
                        role="region"
                        aria-labelledby={contentTabDomId('tab', ownerKey, conversationTabKey)}
                        bind:this={transcriptEl}
                        use:transcriptScrollListeners
                    >
                        {#if loading && messages.length === 0}
                            <p class="status-note muted" role="status">{t($locale, 'chatPage.loading')}</p>
                        {:else if messages.length === 0}
                            <ChatEmptyState
                                hasActiveConversation={Boolean(active)}
                                showConfigureModel={(hostNeedsModel && modelChoices.length === 0) || needsModelConfig}
                                onconfigureModel={() => openManagementTab('/models')}
                                onselectPrompt={handleSelectWelcomePrompt}
                            />
                        {:else}
                            <div class="messages-list" use:observeTranscriptLayout>
                                {#if historyCursor}
                                    <button class="toolbar-btn" type="button" onclick={loadEarlierMessages}
                                        disabled={loading || sending || streaming || !!historyRequest}>
                                        {t($locale, 'chatPage.history')}
                                    </button>
                                {/if}
                                {#each messages as msg, msgIndex (messageRenderKey(msg))}
                                    {@const isStreamingMsg = streaming && msgIndex === messages.length - 1 && msg.role === 'assistant'}
                                    <ChatMessageItem
                                        {msg}
                                        {msgIndex}
                                        activeError={msgIndex === messages.length - 1 ? error : ''}
                                        isLast={msgIndex === messages.length - 1}
                                        streaming={isStreamingMsg}
                                        liveTurn={isStreamingMsg ? (runtimeSnapshot?.live_turn ?? null) : null}
                                        sending={sending || streaming}
                                        copied={Boolean(copiedMessageIds[msg.id])}
                                        confirmingEdit={confirmEditIndex === msgIndex}
                                        reasoningOpen={isReasoningOpen(msg.id, false)}
                                        searchHighlighted={activeSearchMatchId === msg.id}
                                        resolveAccent={resolveExpertAccent}
                                        oncopy={copyMessage}
                                        onquote={quoteMessage}
                                        onrequestEdit={requestEditAndResend}
                                        onconfirmEdit={replaceMessage}
                                        oncancelEdit={cancelEditMessage}
                                        onregenerate={regenerateFrom}
                                        onopenAttachment={openAttachmentPreview}
                                        ontoggleReasoning={toggleMessageReasoning}
                                        onsurfaceInteraction={handleSurfaceInteraction}
                                        onsurfaceRefresh={handleSurfaceRefresh}
                                    />
                                {/each}

                                {#if pendingPermission && permissionSummary}
                                    <ChatPermissionCard
                                        prompt={pendingPermission}
                                        summary={permissionSummary}
                                        queueCount={pendingPermissions.length}
                                        submitting={permissionSubmitting}
                                        ondecision={decision => void handlePermissionDecision(decision)}
                                    />
                                {/if}

                                {#if pendingQuestion}
                                    <ChatQuestionCard
                                        question={pendingQuestion}
                                        queueCount={pendingQuestions.length}
                                        submitting={questionSubmitting}
                                        bind:draft={questionAnswerDraft}
                                        onanswer={answer => void handleQuestionAnswer(answer)}
                                        onskip={() => void handleQuestionAnswer(null)}
                                    />
                                {/if}
                            </div>
                        {/if}
                    </div>

                    {#if !isPinnedToBottom && messages.length > 0}
                        <div class="scroll-anchor-bar">
                            <button
                                type="button"
                                class="scroll-latest-btn"
                                aria-label={t($locale, 'chatPage.latest')}
                                title={t($locale, 'chatPage.latest')}
                                onclick={() => void scrollToBottom(true)}
                            >
                                <svg aria-hidden="true" width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                                    <path d="M12 5v14M5 12l7 7 7-7" />
                                </svg>
                            </button>
                        </div>
                    {/if}
                    </div>

                    <footer class="composer-wrap">
                        {#if needsModelConfig && messages.length > 0}
                            <div class="notice" role="status">
                                <a
                                    href="/models"
                                    onclick={e => {
                                        e.preventDefault();
                                        openManagementTab('/models');
                                    }}
                                >{t($locale, 'chatSession.configureModel')}</a>
                            </div>
                        {/if}
                        {#if showPlanBanner}
                            <ChatPlanBanner
                                plan={conversationPlan}
                                busy={planBusy}
                                ondecision={action => void handlePlanDecision(action)}
                            />
                        {/if}
                        {#if cancellationNotice || statusNotice}
                            <p class="notice" role="status">{cancellationNotice ? t($locale, cancellationNotice) : statusNotice}</p>
                        {/if}
                        {#if formattedError}
                            <ChatErrorStrip
                                {formattedError}
                                canRetry={canRetryError}
                                onretry={() => void retryFailedTurn()}
                                ondismiss={() => {
                                    error = '';
                                    lastFailedPrompt = null;
                                }}
                            />
                        {/if}

                        <div class="composer-anchor">
                            {#if slashCommandResult}
                                <div class="slash-result-card" role="status">
                                    <div class="slash-result-head">
                                        <code>{slashCommandResult.title}</code>
                                        <button
                                            type="button"
                                            class="slash-result-close"
                                            aria-label={t($locale, 'chatInspector.close')}
                                            onclick={() => (slashCommandResult = null)}
                                        >×</button>
                                    </div>
                                    <pre class="slash-result-body">{slashCommandResult.output}</pre>
                                </div>
                            {/if}
                            {#if slashPickerOpen && filteredSlashCommands.length > 0}
                                <div
                                    bind:this={slashPopupEl}
                                    class="slash-picker-popup"
                                    role="listbox"
                                    aria-label={t($locale, 'chatPage.slashCommands')}
                                >
                                    {#each filteredSlashCommands as cmd, idx (cmd.command)}
                                        {@const disabled = cmd.requiresActiveConversation && !active}
                                        <button
                                            type="button"
                                            role="option"
                                            class="slash-option"
                                            class:highlighted={idx === slashHighlightIdx}
                                            aria-selected={idx === slashHighlightIdx}
                                            {disabled}
                                            onmouseenter={() => (slashHighlightIdx = idx)}
                                            onmousedown={e => e.preventDefault()}
                                            onclick={() => void selectSlashCommand(cmd)}
                                        >
                                            <code class="slash-command-name">{cmd.usage || cmd.command}</code>
                                            <span class="slash-command-desc">{cmd.description || (cmd.descriptionKey ? t($locale, cmd.descriptionKey) : '')}</span>
                                        </button>
                                    {/each}
                                </div>
                            {/if}
                            {#if expertPickerOpen}
                                <ChatExpertPicker
                                    experts={filteredExperts}
                                    loading={expertsLoading}
                                    failed={expertDirectoryFailed}
                                    highlightIdx={expertHighlightIdx}
                                    resolveAccent={resolveExpertAccent}
                                    bind:popupEl={expertPopupEl}
                                    onselect={selectExpert}
                                    onrefresh={() => void ensureExpertsLoaded(true)}
                                    onmanage={() => {
                                        closeExpertPicker();
                                        expertManagerOpen = true;
                                    }}
                                />
                            {/if}

                            {#if viewportWidth > 760}{@render composerContext()}{/if}
                            <form
                                class="composer-box"
                                class:drag-over={isDragOver}
                                ondragover={handleComposerDragOver}
                                ondragleave={handleComposerDragLeave}
                                ondrop={event => void handleComposerDrop(event)}
                                onsubmit={event => {
                                    event.preventDefault();
                                    void send();
                                }}
                            >
                                {#if attachments.length || selectedExperts.length || importingFiles}
                                    <div class="attachment-chips composer-staged-chips">
                                        {#if importingFiles}
                                            <span role="status" class="attachment-chip">{t($locale, 'chatTextAttachment.reading')}</span>
                                        {/if}
                                        {#each selectedExperts as exp (exp.id)}
                                            <span class="attachment-chip expert-chip">
                                                @{exp.name}
                                                <button
                                                    type="button"
                                                    class="chip-remove"
                                                    aria-label={t($locale, 'chatInspector.clearExperts')}
                                                    onclick={() => removeSelectedExpert(exp.id)}
                                                >×</button>
                                            </span>
                                        {/each}
                                        {#each attachments as att, idx (stagedAttachmentKey(att))}
                                            <span class="attachment-chip" class:has-thumb={Boolean(att.dataUrl)}>
                                                <button
                                                    type="button"
                                                    class="chip-preview-btn"
                                                    title={att.name}
                                                    onclick={() => openAttachmentPreview(att)}
                                                >
                                                    {#if att.dataUrl}
                                                        <img class="attachment-thumb" src={att.dataUrl} alt={att.name} />
                                                    {/if}
                                                    <span>{att.name}</span>
                                                </button>
                                                <button type="button" class="chip-remove" aria-label={t($locale, 'shell.cancel')} onclick={() => removeAttachment(idx)}>×</button>
                                            </span>
                                        {/each}
                                    </div>
                                {/if}
                                {#if queuedMessages.length > 0}
                                    <div class="queued-messages-tray" data-testid="queued-messages-tray" role="region" aria-label={t($locale, 'chatPage.queuedHeader', { count: queuedMessages.length })}>
                                        <div class="queued-tray-head">
                                            <span class="queued-tray-dot" aria-hidden="true"></span>
                                            <span>{t($locale, 'chatPage.queuedHeader', { count: queuedMessages.length })}</span>
                                        </div>
                                        <div class="queued-tray-list">
                                            {#each queuedMessages as item (item.id)}
                                                <div class="queued-item" class:steering={item.mode === 'steer'}>
                                                    <span class="queued-item-text" title={item.content}>{item.content}</span>
                                                    <div class="queued-item-actions">
                                                        <button
                                                            type="button"
                                                            class="queued-steer-btn"
                                                            disabled={queueBusy}
                                                            onclick={() => void steerQueuedNow(item.id)}
                                                        >
                                                            {t($locale, 'chatPage.steerNow')}
                                                        </button>
                                                        <button
                                                            type="button"
                                                            class="chip-remove"
                                                            title={t($locale, 'chatPage.queueRemove')}
                                                            aria-label={t($locale, 'chatPage.queueRemove')}
                                                            disabled={queueBusy}
                                                            onclick={() => void removeQueuedItem(item.id, item.content)}
                                                        >×</button>
                                                    </div>
                                                </div>
                                            {/each}
                                        </div>
                                    </div>
                                {/if}
                                {#if quotedMessage}
                                    <div class="composer-quote-bar" data-testid="composer-quote-bar">
                                        <span class="composer-quote-accent" aria-hidden="true"></span>
                                        <div class="composer-quote-copy">
                                            <span class="composer-quote-label">{t($locale, 'chatPage.quotingReply')}</span>
                                            <span class="composer-quote-excerpt">{quotedMessage.content.trim().slice(0, 140)}</span>
                                        </div>
                                        <button
                                            type="button"
                                            class="chip-remove"
                                            title={t($locale, 'shell.cancel')}
                                            aria-label={t($locale, 'shell.cancel')}
                                            onclick={clearQuotedMessage}
                                        >×</button>
                                    </div>
                                {/if}
                                <textarea
                                    id="chat-composer"
                                    bind:this={composerEl}
                                    bind:value={draft}
                                    rows="2"
                                    placeholder={composerPlaceholder}
                                    aria-label={composerPlaceholder}
                                    disabled={loading}
                                    oncompositionend={() => (lastCompositionEndMs = Date.now())}
                                    oninput={handleDraftInput}
                                    onkeydown={onComposerKeydown}
                                    onpaste={event => void handleComposerPaste(event)}
                                ></textarea>
                                <div class="composer-footer">
                                    <input
                                        bind:this={fileInputEl}
                                        type="file"
                                        multiple
                                        hidden
                                        onchange={handleFileSelect}
                                    />
                                    <button
                                        type="button"
                                        class="toolbar-btn composer-plus-btn"
                                        title={t($locale, 'chatInspector.attach')}
                                        aria-label={t($locale, 'chatInspector.attach')}
                                        disabled={streaming}
                                        onclick={() => fileInputEl?.click()}
                                    >
                                        <svg class="composer-icon-svg" aria-hidden="true" viewBox="0 0 24 24">
                                            <path d="M12 5v14M5 12h14" />
                                        </svg>
                                    </button>
                                    {#if viewportWidth <= 760}{@render composerContext()}{/if}
                                    <div class="composer-footer-spacer"></div>
                                    {#if viewportWidth > 760}
                                        <div class="composer-toolbar-wrap" class:has-overflow-right={toolbarHasOverflowRight}>
                                            <div class="composer-toolbar" bind:this={toolbarEl} onscroll={updateToolbarOverflow}>
                                                {@render modelPicker()}
                                                {#if availableReasoningEfforts.length > 0}
                                                    <select
                                                        class="composer-effort-pill"
                                                        data-testid="composer-reasoning-effort"
                                                        aria-label={t($locale, 'chatSession.reasoning')}
                                                        title={t($locale, 'chatSession.reasoning')}
                                                        value={availableReasoningEfforts.includes(reasoningEffort) ? reasoningEffort : 'automatic'}
                                                        disabled={streaming || loading}
                                                        onchange={event => void handleReasoningEffortChange(event.currentTarget.value as V2ReasoningEffort)}
                                                    >
                                                        {#each availableReasoningEfforts as effort (effort)}
                                                            <option value={effort}>{t($locale, `chatSession.${effort}`)}</option>
                                                        {/each}
                                                    </select>
                                                {/if}
                                            </div>
                                        </div>
                                    {/if}
                                    <div class="composer-actions">
                                        {#if streaming || cancelling}
                                            {#if draft.trim() && active}
                                                <button
                                                    type="button"
                                                    class="primary composer-send-btn composer-queue-btn"
                                                    title={t($locale, 'chatPage.queueSend')}
                                                    aria-label={t($locale, 'chatPage.queueSend')}
                                                    disabled={queueBusy}
                                                    onclick={() => void enqueueActiveDraft('queue')}
                                                >
                                                    <svg class="composer-icon-svg" aria-hidden="true" viewBox="0 0 24 24">
                                                        <path d="M12 19V5M5 12l7-7 7 7" />
                                                    </svg>
                                                </button>
                                            {/if}
                                            {@const stopLabel = t($locale, cancellationNotice ?? 'chatPage.stop')}
                                            <button type="button" class="composer-stop-btn" disabled={cancelling}
                                                title={stopLabel} aria-label={stopLabel} aria-busy={cancelling}
                                                onclick={() => void cancelActiveRun()}>
                                                <svg width="16" height="16" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                                                    <rect x="4" y="4" width="16" height="16" rx="3" />
                                                </svg>
                                            </button>
                                        {:else}
                                            <button
                                                type="submit"
                                                class="primary composer-send-btn"
                                                title={t($locale, 'chatPage.send')}
                                                aria-label={t($locale, 'chatPage.send')}
                                                disabled={importingFiles || (!draft.trim() && !attachments.length) || loading || sending}
                                            >
                                                <svg class="composer-icon-svg" aria-hidden="true" viewBox="0 0 24 24">
                                                    <path d="M12 19V5M5 12l7-7 7 7" />
                                                </svg>
                                            </button>
                                        {/if}
                                    </div>
                                </div>
                            </form>
                        </div>
                    </footer>
                </div>

                {#if inspectorOpen}
                    <div class="inspector-split-wrap">
                        {#if !inspectorOverlay}
                            <PanelResizeHandle
                                label={t($locale, 'shell.resizeInspector')}
                                controls="conversation-inspector-panel"
                                value={panelLayout.inspector}
                                min={320}
                                max={panelLayout.inspectorMax}
                                defaultValue={layoutDefaults.inspector}
                                reverse={true}
                                onchange={next => setWorkspaceWidth('inspector', next)}
                            />
                        {/if}
                        <ConversationInspector
                            {historySequence}
                            conversationId={active?.conversationId ?? null}
                            messages={inspectorPrefix.length ? [...inspectorPrefix, ...messages] : messages}
                            usage={sessionUsage}
                            contextBreakdown={sessionContextBreakdown}
                            {streaming}
                            width={inspectorOverlay ? undefined : panelLayout.inspector}
                            overlay={inspectorOverlay}
                            initialTab={inspectorTab}
                            executionEngineLabel={activeExecutionEngineLabel}
                            plan={conversationPlan}
                            previewItem={inspectorPreview}
                            onclearpreview={() => (inspectorPreview = null)}
                            onclose={closeInspector}
                            ontabchange={next => (inspectorTab = next)}
                            onopenPage={openManagementTab}
                            onplanchange={next => (conversationPlan = next)}
                            oncompacted={() => {
                                if (active) {
                                    void reloadActiveConversation(active.conversationId, generation).catch(() => {});
                                }
                            }}
                        />
                    </div>
                {/if}
            </div>
        </div>

        <FilePreviewModal
            item={filePreviewModal}
            onclose={() => {
                filePreviewModal = null;
            }}
        />

        {#each contentTabs.items.filter(tab => tab.kind === 'page') as pageTab (pageTab.key)}
            {@const isPageActive = selectedContentTab?.key === pageTab.key}
            <div
                class="management-panel"
                role="region"
                id={contentTabDomId('panel', ownerKey, pageTab.key)}
                aria-labelledby={contentTabDomId('tab', ownerKey, pageTab.key)}
                hidden={!isPageActive}
            >
                <WorkspacePageTab
                    path={pageTab.path}
                    ownerKey={pageTab.key}
                    viewport={viewportFor(pageTab.key)}
                    active={isPageActive}
                    onlocation={nextPath => (contentTabs = updatePageContentLocation(contentTabs, pageTab.key, nextPath))}
                />
            </div>
        {/each}
    </main>
</div>

<dialog bind:this={workspaceDialogEl} use:ownDialog use:dialogBackdropDismiss={() => { if (!workspaceSaving) closeWorkspacePicker(); }}
    class="workspace-picker-dialog" aria-label={t($locale, 'chatWorkspace.title')}
    oncancel={e => { e.preventDefault(); if (!workspaceSaving) closeWorkspacePicker(); }}
    onclose={() => { workspacePickerOpen = false; }}>
    {#if workspacePickerOpen}
        <div class="workspace-picker-modal">
            <header class="workspace-picker-header">
                <h3>{t($locale, 'chatWorkspace.title')}</h3>
                <button type="button" class="picker-action-btn" disabled={workspaceSaving} onclick={closeWorkspacePicker}>{t($locale, 'chatWorkspace.close')}</button>
            </header>
            {#if workspacePickerError}<p class="notice error" role="alert">{workspacePickerError}</p>{/if}
            {#if workspaceListing}
                {#if workspaceListing.isScratchWorkspace}
                    <div class="workspace-sandbox-banner" role="note">
                        <svg class="inline-icon-svg" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                            <path d="M10.29 3.86 1.82 18a2 2 0 0 0 1.71 3h16.94a2 2 0 0 0 1.71-3L13.71 3.86a2 2 0 0 0-3.42 0Z" /><path d="M12 9v4M12 17h.01" />
                        </svg>
                        <span>{t($locale, 'chatWorkspace.sandboxWarning')}</span>
                    </div>
                {/if}
                <div class="workspace-picker-path">
                    <code>{workspaceListing.path ?? workspaceListing.defaultWorkspaceDir}</code>
                    {#if workspaceListing.isScratchWorkspace}<span class="workspace-sandbox-tag">{t($locale, 'chatWorkspace.sandboxBadge')}</span>{/if}
                </div>
                <div class="workspace-picker-nav">
                    <button type="button" class="picker-action-btn" disabled={workspacePickerLoading} onclick={() => void refreshHostWorkspaceMetadata(null)}>{t($locale, 'chatWorkspace.sharedRoots')}</button>
                    {#if workspaceListing.parent}
                        <button type="button" class="picker-action-btn" disabled={workspacePickerLoading} onclick={() => void refreshHostWorkspaceMetadata(workspaceListing?.parent)}>↑ {t($locale, 'chatWorkspace.parentDir')}</button>
                    {/if}
                    <button type="button" class="picker-action-btn" disabled={workspaceSaving} onclick={() => void selectConversationWorkspace('default')}>{t($locale, 'chatWorkspace.resetDefault')}</button>
                    {#if workspaceListing.path}
                        <button type="button" class="primary" disabled={workspaceSaving} onclick={() => workspaceListing?.path && void selectConversationWorkspace(workspaceListing.path)}>{t($locale, 'chatWorkspace.useCurrentDir')}</button>
                    {/if}
                </div>
                {#if workspaceListing.recentWorkspaces.length && !workspaceListing.path}
                    <div class="workspace-picker-section">
                        <div class="workspace-picker-label">{t($locale, 'chatWorkspace.recent')}</div>
                        <div class="workspace-picker-list">
                            {#each workspaceListing.recentWorkspaces as recentPath (recentPath)}
                                <button type="button" class="workspace-picker-row" disabled={workspaceSaving} onclick={() => void selectConversationWorkspace(recentPath)}>
                                    <span class="picker-row-label">{@render folderIcon()}<span>{recentPath}</span></span>
                                </button>
                            {/each}
                        </div>
                    </div>
                {/if}
                <div class="workspace-picker-list">
                    {#if workspaceListing.entries.length === 0}
                        <p class="muted">{t($locale, 'chatWorkspace.emptyDirs')}</p>
                    {:else}
                        {#each workspaceListing.entries as entry (entry.path)}
                            <div class="workspace-picker-row-wrap">
                                <button type="button" class="workspace-picker-row" title={entry.path} disabled={workspacePickerLoading} onclick={() => void refreshHostWorkspaceMetadata(entry.path)}>
                                    <span class="picker-row-label">{@render folderIcon()}<span>{entry.name}</span></span>
                                </button>
                                <button type="button" class="picker-action-btn" disabled={workspaceSaving} onclick={() => void selectConversationWorkspace(entry.path)}>{t($locale, 'chatWorkspace.useCurrentDir')}</button>
                            </div>
                        {/each}
                    {/if}
                </div>
            {:else if workspacePickerLoading}
                <p class="muted">…</p>
            {/if}
            <p class="muted workspace-picker-hint">{t($locale, 'chatWorkspace.scopeHint')}</p>
        </div>
    {/if}
</dialog>

<style>
    .chat-shell { --topbar-height: 54px; display: grid; grid-template-columns: var(--sidebar-width, 260px) minmax(0, 1fr); grid-template-rows: minmax(0, 1fr); height: 100dvh; min-height: 0; overflow: hidden; background: var(--canvas); color: var(--content); transition: grid-template-columns 180ms cubic-bezier(0.22, 1, 0.36, 1); }
    .chat-shell.sidebar-collapsed { grid-template-columns: 56px minmax(0, 1fr); }
    .chat-sidebar { position: relative; display: flex; flex-direction: column; min-width: 0; min-height: 0; overflow: visible; border-right: 1px solid var(--hairline); background: var(--sidebar-bg); padding: 0 10px 12px; gap: 10px; }
    .chat-shell.sidebar-collapsed .chat-sidebar { align-items: center; padding: 12px 6px; }
    .sidebar-top { display: flex; align-items: center; justify-content: space-between; gap: 6px; height: var(--topbar-height, 52px); min-height: var(--topbar-height, 52px); margin: 0 -10px; padding: 0 10px 0 18px; border-bottom: 1px solid var(--hairline); flex: none; }
    .sidebar-top .icon-btn { width: 30px; height: 30px; }
    .sidebar-brand { border: 0; background: transparent; padding: 2px 4px; min-height: 32px; font-size: 20px; font-weight: 700; letter-spacing: -0.03em; line-height: 1; color: var(--content); cursor: pointer; text-align: left; }
    .sidebar-brand:hover { opacity: 0.84; }
    .chat-shell.sidebar-collapsed .sidebar-top { flex-direction: column; align-items: center; justify-content: flex-start; height: auto; min-height: 0; width: 100%; margin: 0; padding: 10px 0 10px; gap: 6px; }
    .sidebar-tools { display: flex; align-items: center; gap: 4px; }
    .chat-shell.sidebar-collapsed .sidebar-tools { flex-direction: column; align-items: center; }
    .sidebar-body { flex: 1; min-height: 0; overflow-y: auto; overscroll-behavior: contain; contain: layout style; }
    .sidebar-body[hidden] { display: none; }
    .management-panel[hidden] { display: none; }
    .sidebar-footer { display: flex; flex-direction: column; gap: 4px; padding-top: 10px; border-top: 1px solid var(--hairline); }
    .chat-shell.sidebar-collapsed .sidebar-footer { margin-top: auto; width: 100%; align-items: center; }
    .chat-shell.sidebar-collapsed .sidebar-footer-item { width: 36px; height: 36px; min-width: 36px; min-height: 36px; padding: 0; justify-content: center; }
    .sidebar-footer-item {
        display: flex; align-items: center; gap: 9px; width: 100%; min-height: 36px; padding: 0 11px;
        border: 1px solid transparent; border-radius: 10px; background: transparent; box-shadow: none; color: var(--content);
        text-decoration: none; text-align: start; font: inherit; font-size: 13.5px; font-weight: 450; line-height: 1.4;
        cursor: pointer; transition: background-color 140ms ease, color 140ms ease, border-color 140ms ease;
    }
    .sidebar-footer-item :global(svg) { color: var(--content); transition: color 140ms ease; }
    .sidebar-footer-item.active :global(svg),
    .sidebar-footer-item.active:hover:not(:disabled) :global(svg) { color: var(--accent, var(--primary)); }
    .sidebar-footer-item:hover:not(:disabled) { background: var(--sidebar-hover-bg); border-color: transparent; color: var(--content); }
    .sidebar-footer-item:active:not(:disabled) { background: var(--control-active-bg); }
    .sidebar-footer-item.active,
    .sidebar-footer-item.active:hover { background: var(--sidebar-active-bg); border-color: transparent; color: var(--content); font-weight: 575; }

    /* Shared circular icon-button & pill primitives */
    .icon-btn,
    .topbar-icon-btn,
    .transcript-search-btn { display: inline-flex; align-items: center; justify-content: center; padding: 0; border-radius: 999px; cursor: pointer; }
    .icon-btn { display: grid; place-items: center; width: 34px; height: 34px; border: 1px solid transparent; background: transparent; color: var(--muted); }
    .icon-btn:hover { color: var(--content); background: var(--composer-pill-hover-bg); border-color: transparent; }

    .chat-main { display: flex; flex-direction: column; min-width: 0; min-height: 0; --chat-paper: var(--canvas); background: var(--chat-paper); contain: layout style; }
    .workspace-topbar { position: relative; z-index: 15; display: flex; align-items: center; min-height: var(--topbar-height, 54px); height: var(--topbar-height, 54px); padding: 0 16px; border-bottom: 1px solid var(--hairline); background: var(--chat-paper); gap: 8px; flex: none; overflow: visible; }
    .workspace-topbar .icon-btn {
        background: var(--glass-bg); border: 1px solid var(--glass-rim); box-shadow: var(--surface-shadow); color: var(--content);
        transition: transform 140ms var(--motion-spring), background-color var(--motion-fast) ease, border-color var(--motion-fast) ease, color var(--motion-fast) ease;
    }
    .topbar-actions { margin-left: auto; display: flex; align-items: center; gap: 8px; padding-block: 4px; margin-block: -4px; }
    .topbar-pill,
    .toolbar-btn,
    .toolbar-select {
        width: auto; height: 30px; min-height: 30px; min-width: 0; padding: 0 11px; border-radius: 999px;
        background-color: var(--composer-pill-bg); color: var(--content); font-size: 12px; font-weight: 500; cursor: pointer;
        transition: transform 140ms var(--motion-spring), background-color var(--motion-fast) ease, border-color var(--motion-fast) ease, color var(--motion-fast) ease;
    }
    .topbar-pill { max-width: 220px; height: 32px; min-height: 32px; border-radius: 10px; border: 1px solid var(--hairline); background: transparent; }
    .toolbar-btn,
    .toolbar-select { max-width: 200px; border: 1px solid transparent; white-space: nowrap; flex: 0 0 auto; }
    .toolbar-btn { display: inline-flex; align-items: center; gap: 5px; line-height: 1.2; }
    .toolbar-select { line-height: normal; padding: 0 24px 0 11px; background-image: var(--select-chevron); background-repeat: no-repeat; background-position: right 8px center; background-size: 12px 12px; }
    .toolbar-btn:hover:not(:disabled),
    .toolbar-select:hover:not(:disabled) { background-color: var(--composer-pill-hover-bg); border-color: var(--glass-rim); color: var(--content); }

    .composer-context-bar { display: flex; align-items: center; min-width: 0; gap: 2px; flex: 0 1 auto; opacity: 0.82; transition: opacity 140ms ease; }
    .composer-context-bar:hover,
    .composer-context-bar:focus-within { opacity: 1; }
    .composer-context-pill {
        display: inline-flex; align-items: center; justify-content: center; gap: 5px; min-height: 28px; min-width: 28px;
        padding: 0 9px; border: 1px solid transparent; border-radius: 999px; background: transparent; color: var(--muted);
        font-size: 13px; font-weight: 500; white-space: nowrap; cursor: pointer;
        transition: background-color var(--motion-fast) ease, color var(--motion-fast) ease;
    }
    .composer-context-pill svg { flex: none; }
    .context-at { font-size: 16px; line-height: 1; }
    .composer-context-pill:not(.workspace-pill-btn) { flex: none; }
    .composer-context-pill:hover:not(:disabled) { background: var(--composer-pill-hover-bg); border-color: var(--glass-rim); }
    .permission-control:hover:not(:disabled) { background: var(--sidebar-hover-bg); border-color: var(--border); }
    .composer-context-pill.active { background: var(--accent-subtle); border-color: var(--glass-rim); }
    .permission-control.active { background: var(--sidebar-active-bg); border-color: var(--border); }

    .access-mode,
    .toolset-popover summary { padding: 10px; font-size: 13px; color: var(--content); }
    .access-mode { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
    .access-mode select { max-width: 60%; }
    .access-mode + details { border-top: 1px solid var(--hairline); }
    .toolset-popover summary { cursor: pointer; }
    .toolset-popover summary small { display: block; margin: 4px 0 0 16px; color: var(--muted); overflow-wrap: anywhere; }
    .toolset-note { padding: 4px 10px; font-size: 12px; color: var(--muted); }
    .topbar-permission-anchor { position: relative; display: inline-flex; align-items: center; flex: none; }

    /* Shared floating popover surface */
    .toolset-popover,
    .slash-picker-popup { position: absolute; overflow-y: auto; padding: 6px; border-radius: 14px; border: 1px solid var(--glass-rim); box-shadow: var(--shadow-float); display: flex; flex-direction: column; }
    .toolset-popover { top: calc(100% + 6px); right: 0; z-index: 40; width: min(320px, calc(100vw - 24px)); max-height: min(380px, 56dvh); overscroll-behavior: contain; background: var(--surface); gap: 4px; }
    .slash-picker-popup { left: 0; right: 0; bottom: calc(100% + 8px); z-index: 30; gap: 2px; max-height: min(260px, 40dvh); background: var(--dialog-bg, var(--surface)); backdrop-filter: var(--glass-filter); -webkit-backdrop-filter: var(--glass-filter); }
    .slash-result-card { margin-bottom: 8px; padding: 10px 12px; border-radius: 14px; border: 1px solid var(--border); background: var(--surface); box-shadow: var(--shadow-float); display: flex; flex-direction: column; gap: 6px; }
    .slash-result-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; font-size: 0.8125rem; color: var(--muted); }
    .slash-result-head code { font-family: var(--font-code); color: var(--content); font-weight: 600; }
    .slash-result-close { border: 0; background: transparent; color: var(--muted); cursor: pointer; font-size: 1rem; line-height: 1; padding: 2px 6px; border-radius: 6px; }
    .slash-result-close:hover { background: var(--surface-subtle); color: var(--content); }
    .slash-result-body { margin: 0; max-height: min(240px, 34dvh); overflow: auto; white-space: pre-wrap; word-break: break-word; font-family: var(--font-reading, var(--font-interface)); font-size: 0.875rem; line-height: 1.55; color: var(--content); }
    .toolset-popover-item { display: flex; flex-direction: column; align-items: flex-start; gap: 2px; width: 100%; padding: 8px 10px; border: 1px solid transparent; border-radius: 10px; background: transparent; color: var(--content); text-align: left; cursor: pointer; }
    .toolset-popover-item:hover { background: var(--composer-pill-hover-bg); border-color: transparent; }
    .toolset-popover-item.selected { background: var(--accent-subtle); border-color: var(--glass-rim); }
    .toolset-popover-item.selected .toolset-popover-title::before { content: "✓ "; }
    .toolset-popover-row { display: flex; align-items: center; justify-content: space-between; gap: 8px; width: 100%; }
    .toolset-popover-title { font-size: 12.5px; font-weight: 600; color: var(--content); }
    .toolset-popover-badge { font-size: 10.5px; padding: 1px 6px; border-radius: 999px; color: var(--success); border: 1px solid color-mix(in srgb, var(--success) 35%, transparent); }
    .toolset-popover-desc { font-size: 11.5px; color: var(--muted); line-height: 1.35; }
    .toolset-popover-empty { padding: 10px; font-size: 12px; color: var(--muted); }
    .toolset-popover-foot { margin-top: 4px; padding-top: 6px; border-top: 1px solid var(--glass-rim); }
    .toolset-popover-manage { width: 100%; padding: 6px 8px; border: 0; border-radius: 8px; background: transparent; color: var(--muted); font-size: 12px; text-align: left; cursor: pointer; }
    .toolset-popover-manage:hover { background: var(--composer-pill-hover-bg); color: var(--content); }

    .composer-footer-spacer { flex: 1 1 auto; min-width: 6px; }
    .workspace-topbar .icon-btn:not(:disabled):active,
    .topbar-pill:not(:disabled):active,
    .composer-plus-btn:not(:disabled):active,
    .composer-send-btn:not(:disabled):active,
    .composer-stop-btn:not(:disabled):active { transform: scale(0.94); }
    .inline-icon-svg { flex-shrink: 0; display: block; }

    /* Shared single-line truncation */
    .workspace-pill-label,
    .picker-row-label span,
    .permission-control .set-name,
    .permission-control .permission-name,
    .host-status-text,
    .slash-command-desc,
    .composer-quote-excerpt { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .workspace-pill-label { max-width: 160px; }
    .picker-row-label { display: inline-flex; align-items: center; gap: 6px; min-width: 0; }
    .picker-row-label span { min-width: 0; }

    .composer-footer .composer-plus-btn { border-radius: 50%; }
    .composer-plus-btn,
    .composer-send-btn,
    .composer-stop-btn { width: 32px; height: 32px; min-width: 32px; min-height: 32px; padding: 0; display: inline-flex; align-items: center; justify-content: center; }
    .composer-plus-btn { flex-shrink: 0; border: none; background: var(--composer-pill-bg); color: var(--muted); }
    .composer-plus-btn:hover:not(:disabled) { color: var(--content); }
    .composer-icon-svg,
    .topbar-svg-icon { fill: none; stroke: currentColor; stroke-linecap: round; stroke-linejoin: round; }
    .composer-icon-svg { width: 16px; height: 16px; stroke-width: 2.2; }
    .topbar-svg-icon { width: 14px; height: 14px; flex-shrink: 0; stroke-width: 1.5; }
    .topbar-icon-pill { display: inline-flex; align-items: center; gap: 6px; }
    .topbar-pill:hover:not(:disabled) { border-color: var(--border); background: var(--sidebar-hover-bg); }
    .bg-tasks-pill { gap: 6px; padding-inline: 10px; font-variant-numeric: tabular-nums; color: var(--content); background: var(--surface-elevated); border-color: var(--border); }
    .bg-tasks-dot { width: 7px; height: 7px; border-radius: 999px; background: currentColor; opacity: 0.85; animation: bgTasksPulse 1.8s ease-in-out infinite; }
    .bg-tasks-count { font-size: 12px; font-weight: 600; line-height: 1; }
    @keyframes bgTasksPulse { 0%, 100% { opacity: 0.35; transform: scale(0.88); } 50% { opacity: 1; transform: scale(1.08); } }

    /* Main stage flex containers */
    .chat-stage,
    .management-panel,
    .transcript-stage,
    .transcript,
    .chat-conversation-column { flex: 1; min-height: 0; display: flex; flex-direction: column; }
    .chat-stage[hidden] { display: none; }
    .chat-stage-columns { flex: 1; min-height: 0; display: flex; flex-direction: row; }
    .chat-conversation-column { --transcript-width: 960px; --transcript-inset: 28px; min-width: 0; position: relative; }
    .transcript-stage { position: relative; }
    .transcript { overflow-y: auto; overflow-anchor: none; padding: 24px var(--transcript-inset) 32px; contain: layout style; }
    .scroll-anchor-bar { position: absolute; left: 0; right: 0; bottom: 12px; z-index: 10; display: flex; justify-content: flex-end; padding: 0 18px; pointer-events: none; }
    .scroll-latest-btn {
        pointer-events: auto;
        width: 28px; height: 28px; min-width: 28px; min-height: 28px; padding: 0;
        border-radius: 50%; display: inline-grid; place-items: center;
        background: var(--surface-elevated);
        border: 1px solid var(--border);
        color: var(--content); box-shadow: 0 2px 10px rgb(0 0 0 / 0.12);
        cursor: pointer;
        transition: transform 160ms ease-out, background-color 160ms ease-out, box-shadow 160ms ease-out;
    }
    .scroll-latest-btn:hover { background: var(--surface-elevated); border-color: color-mix(in srgb, var(--content) 22%, var(--border)); transform: scale(1.04); box-shadow: 0 4px 14px rgb(0 0 0 / 0.18); }
    .scroll-latest-btn:active { transform: scale(0.95); }
    .status-note { max-width: var(--transcript-width); margin: 24px auto; text-align: center; font-size: 13.5px; }
    .messages-list > .toolbar-btn { align-self: center; }
    .messages-list { width: 100%; max-width: var(--transcript-width); margin: 0 auto; display: flex; flex-direction: column; gap: 24px; animation: messagesReveal 160ms ease-out; }
    @keyframes messagesReveal { from { opacity: 0; } to { opacity: 1; } }
    .attachment-chips { display: flex; flex-wrap: wrap; gap: 6px; }
    .attachment-chip { display: inline-flex; align-items: center; gap: 6px; padding: 3px 8px; border: 1px solid var(--border); border-radius: 999px; background: var(--panel); font-size: 12px; }
    .attachment-chip.has-thumb { border-radius: 10px; padding: 4px 8px 4px 4px; }
    .chip-preview-btn { display: inline-flex; align-items: center; gap: 6px; padding: 0; border: 0; background: transparent; color: inherit; font: inherit; cursor: pointer; min-width: 0; min-height: 0; }
    .attachment-thumb { width: 28px; height: 28px; object-fit: cover; border-radius: 6px; border: 1px solid var(--border); flex-shrink: 0; }
    .expert-chip { border-color: var(--info); color: var(--content); }
    .chip-remove { border: 0; background: transparent; color: var(--muted); cursor: pointer; padding: 0 2px; min-width: 0; min-height: 0; }

    .composer-wrap {
        max-width: calc(var(--transcript-width) + 2 * var(--transcript-inset)); width: 100%; margin: 0 auto;
        padding: 10px var(--transcript-inset) max(18px, env(safe-area-inset-bottom)); background: var(--scrim-bottom);
        display: flex; flex-direction: column; gap: 8px; contain: layout style;
    }
    .composer-footer { container-type: inline-size; display: flex; align-items: center; justify-content: space-between; gap: 4px; padding-top: 2px; }
    .permission-control { display: inline-flex; align-items: center; gap: 5px; max-width: min(220px, 28vw); flex: none; }
    .permission-control .permission-name { flex-shrink: 0; max-width: 55%; }
    .permission-control .permission-extra { flex: none; }
    .permission-control .permission-icon { display: block; width: 14px; height: 14px; flex: none; }
    .permission-control.unrestricted { color: var(--warning); }

    .composer-toolbar-wrap { position: relative; flex: 0 1 auto; min-width: 0; display: flex; }
    .composer-toolbar-wrap.has-overflow-right::after { content: ''; position: absolute; top: 0; right: 0; bottom: 0; width: 28px; pointer-events: none; background: linear-gradient(90deg, transparent, var(--composer-bg) 88%); }
    .composer-toolbar {
        flex: 0 1 auto; min-width: 0; height: 34px; display: flex; flex-wrap: nowrap; align-items: center; justify-content: flex-start;
        gap: 6px; overflow-x: auto; scrollbar-width: none; -webkit-overflow-scrolling: touch;
    }
    .composer-toolbar::-webkit-scrollbar { display: none; }
    .composer-staged-chips { padding-bottom: 8px; border-bottom: 1px solid var(--hairline); }
    .queued-messages-tray {
        display: flex; flex-direction: column; gap: 6px; padding: 8px 10px;
        border-radius: 12px; background: var(--surface-subtle); border: 1px solid var(--hairline);
        animation: queueTrayIn 180ms cubic-bezier(0.22, 1, 0.36, 1);
    }
    @keyframes queueTrayIn { from { opacity: 0; transform: translateY(4px); } to { opacity: 1; transform: translateY(0); } }
    .queued-tray-head { display: flex; align-items: center; gap: 6px; font-size: 11.5px; font-weight: 600; color: var(--muted); }
    .queued-tray-dot { width: 6px; height: 6px; border-radius: 50%; background: var(--accent); opacity: 0.7; }
    .queued-tray-list { display: flex; flex-direction: column; gap: 4px; max-height: 112px; overflow-y: auto; }
    .queued-item {
        display: flex; align-items: center; justify-content: space-between; gap: 8px;
        padding: 4px 8px; border-radius: 8px; background: var(--surface); border: 1px solid var(--hairline);
        transition: border-color 140ms ease, background-color 140ms ease;
    }
    .queued-item.steering { border-color: color-mix(in srgb, var(--accent) 45%, transparent); }
    .queued-item-text { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 12.5px; color: var(--content); }
    .queued-item-actions { display: flex; align-items: center; gap: 6px; flex: none; }
    .queued-steer-btn {
        min-height: 24px; padding: 0 9px; border-radius: 999px; border: 1px solid var(--hairline);
        background: var(--composer-pill-bg); color: var(--content); font-size: 11.5px; font-weight: 550; cursor: pointer;
        transition: background-color 140ms ease, border-color 140ms ease, transform 120ms ease;
    }
    .queued-steer-btn:hover:not(:disabled) { background: var(--accent); color: var(--on-accent, var(--canvas)); border-color: transparent; }
    .queued-steer-btn:active:not(:disabled) { transform: scale(0.96); }
    .composer-queue-btn { animation: queueTrayIn 160ms cubic-bezier(0.22, 1, 0.36, 1); }
    .composer-anchor { position: relative; }
    .inspector-split-wrap { position: relative; display: flex; min-height: 0; flex-shrink: 0; }
    .composer-box {
        position: relative; display: flex; flex-direction: column; gap: 8px; padding: 12px 14px 10px;
        border: 1px solid var(--composer-border); border-radius: 20px; background: var(--composer-bg);
        box-shadow: var(--composer-shadow);
        transition: border-color var(--motion-base) var(--motion-spring), box-shadow var(--motion-base) var(--motion-spring), background-color var(--motion-fast) ease;
    }
    .composer-box.drag-over { border-color: var(--info); background: color-mix(in srgb, var(--info) 8%, var(--composer-bg)); box-shadow: 0 0 0 2px color-mix(in srgb, var(--info) 24%, transparent); }
    .composer-box:focus-within { border-color: var(--composer-focus-border); box-shadow: var(--composer-focus-shadow); }
    #chat-composer {
        width: 100%; min-width: 0; min-height: 34px; max-height: 152px; field-sizing: content; padding: 2px 4px 0;
        resize: none; border: none; background: transparent; box-shadow: none; color: var(--content); font: inherit; font-family: var(--font-reading, var(--font-interface)); font-size: 16px; line-height: 1.5;
    }
    #chat-composer::placeholder { color: var(--ink-muted); }
    #chat-composer:focus,
    #chat-composer:hover { border: none; outline: none; box-shadow: none; }
    .composer-actions { flex: none; display: flex; align-items: center; gap: 6px; }
    .composer-send-btn,
    .composer-stop-btn {
        border: 0; border-radius: 999px; background: var(--accent); color: var(--on-accent, var(--canvas)); white-space: nowrap; cursor: pointer;
        transition: transform 140ms var(--motion-spring), background-color var(--motion-fast) ease, opacity var(--motion-fast) ease;
    }
    .composer-stop-btn { background: var(--danger-solid); border: 1px solid var(--danger-solid); color: var(--on-danger-solid); }
    @media (prefers-reduced-motion: no-preference) { .composer-stop-btn svg { animation: stop-in 200ms var(--motion-spring); } }
    @keyframes stop-in { from { transform: scale(.72); opacity: .6; } }
    .composer-send-btn:not(:disabled):hover { background: color-mix(in srgb, var(--accent) 88%, var(--canvas)); color: var(--on-accent, var(--on-primary)); }
    .composer-send-btn:not(:disabled):active { background: color-mix(in srgb, var(--accent) 78%, var(--canvas)); color: var(--on-accent, var(--on-primary)); }
    .composer-send-btn:disabled { background: var(--composer-pill-bg); border-color: transparent; color: var(--muted); opacity: 0.72; box-shadow: none; }
    .composer-stop-btn:not(:disabled):hover { background: var(--danger-solid-hover); border-color: var(--danger-solid-hover); color: var(--on-danger-solid); }
    .composer-stop-btn:not(:disabled):active { background: color-mix(in srgb, var(--danger-solid-hover) 88%, #000000); border-color: var(--danger-solid-hover); color: var(--on-danger-solid); }
    .notice { margin: 0; padding: 9px 12px; border-radius: 10px; border: 1px solid var(--border); background: var(--panel); font-size: 13px; }
    .muted { color: var(--muted); }

    /* Workspace picker & status pills */
    .workspace-pill-btn { display: inline-flex; align-items: center; gap: 6px; max-width: 220px; padding: 0 10px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 0.82rem; }
    .workspace-sandbox-tag { padding: 1px 6px; border-radius: 999px; font-size: 0.72rem; color: var(--warning); background: color-mix(in srgb, var(--warning) 14%, transparent); border: 1px solid color-mix(in srgb, var(--warning) 28%, transparent); }
    .workspace-picker-dialog {
        width: min(560px, calc(100vw - 32px)); max-height: 78vh; padding: 18px; border-radius: 14px;
        background: var(--dialog-bg, var(--surface)); color: var(--content); border: 1px solid var(--dialog-border, var(--glass-rim));
        box-shadow: var(--dialog-shadow); overflow-y: auto;
    }
    .workspace-picker-modal { display: grid; grid-template-columns: minmax(0, 1fr); gap: 12px; }
    .picker-action-btn { flex: 0 0 auto; padding: 6px 12px; min-height: 34px; border-radius: 999px; border: 1px solid var(--border); background: transparent; color: var(--content); font-size: 0.84rem; cursor: pointer; }
    .picker-action-btn:hover:not(:disabled) { background: var(--hover); border-color: var(--outline); }
    .workspace-picker-header { display: flex; align-items: center; justify-content: space-between; gap: 12px; }
    .workspace-picker-header h3 { margin: 0; font-size: 1rem; }
    .workspace-picker-path { display: flex; align-items: center; gap: 8px; padding: 8px 10px; border-radius: 8px; background: var(--panel); overflow-x: auto; font-size: 0.82rem; }
    .workspace-picker-nav { display: flex; flex-wrap: wrap; gap: 8px; }
    .workspace-picker-section { display: grid; gap: 6px; }
    .workspace-picker-label { font-size: 0.78rem; opacity: 0.7; }
    .workspace-picker-list { display: grid; grid-template-columns: minmax(0, 1fr); gap: 6px; max-height: 280px; overflow-y: auto; }
    .workspace-picker-row-wrap { min-width: 0; display: flex; align-items: center; gap: 8px; }
    .workspace-picker-row-wrap .picker-action-btn { max-width: 48%; white-space: normal; overflow-wrap: anywhere; }
    .workspace-picker-row {
        flex: 1; min-width: 0; display: flex; align-items: center; justify-content: space-between; gap: 10px; padding: 8px 10px;
        border-radius: 8px; border: 1px solid var(--border, var(--glass-rim)); background: transparent; color: inherit; text-align: left; cursor: pointer;
    }
    .workspace-picker-row:hover { background: var(--hover); }
    .workspace-picker-hint { margin: 0; font-size: 0.78rem; }
    .host-status-pill { max-width: 260px; gap: 6px; padding: 4px 12px; border-color: color-mix(in srgb, var(--success) 34%, transparent); background: color-mix(in srgb, var(--success) 12%, transparent); color: var(--success); font-size: 12px; font-weight: 550; }
    .host-status-pill:hover:not(:disabled) { border-color: color-mix(in srgb, var(--success) 52%, transparent); background: color-mix(in srgb, var(--success) 20%, transparent); }
    .host-status-dot { width: 7px; height: 7px; border-radius: 999px; background: var(--success); flex: none; }
    .workspace-sandbox-banner { display: flex; align-items: flex-start; gap: 8px; padding: 10px 12px; border-radius: 10px; border: 1px solid color-mix(in srgb, var(--warning) 35%, transparent); background: color-mix(in srgb, var(--warning) 14%, transparent); color: var(--warning); font-size: 0.84rem; line-height: 1.45; }

    /* Dark appearance overrides (explicit + system) */
    :global(:root[data-appearance='dark']) .chat-main { --chat-paper: var(--canvas); }
    @media (prefers-color-scheme: dark) {
        :global(:root:not([data-appearance='light'])) .chat-main { --chat-paper: var(--canvas); }
    }

    .slash-option {
        display: flex; align-items: center; gap: 10px; width: 100%; min-height: 36px; padding: 6px 10px; border: 0; border-radius: 9px;
        background: transparent; color: var(--content); text-align: left; cursor: pointer; font: inherit; font-size: 13px;
    }
    .slash-option:hover:not(:disabled),
    .slash-option.highlighted:not(:disabled) { background: var(--composer-pill-hover-bg); }
    .slash-option:disabled { opacity: 0.5; cursor: not-allowed; }
    .slash-command-name { font-weight: 600; color: var(--content); flex: none; }
    .slash-command-desc { color: var(--muted); font-size: 12.5px; }

    .topbar-icon-btn { width: 32px; height: 32px; min-width: 32px; min-height: 32px; border-radius: 10px; border: 1px solid var(--hairline); background: transparent; color: var(--muted); transition: background-color 120ms ease, color 120ms ease, border-color 120ms ease; }
    .topbar-icon-btn:hover { background: var(--sidebar-hover-bg); color: var(--content); border-color: var(--border); }
    .topbar-icon-btn.active { background: var(--sidebar-active-bg); color: var(--content); border-color: var(--border); }
    .topbar-inspector-segments { display: inline-flex; align-items: center; height: 32px; gap: 2px; padding: 2px; border-radius: 10px; border: 1px solid var(--hairline); background: var(--glass-track-bg); box-sizing: border-box; }
    .topbar-inspector-seg {
        display: inline-flex; align-items: center; gap: 5px; height: 26px; min-height: 26px; min-width: 0; padding: 0 9px; border: 1px solid transparent; border-radius: 8px;
        background: transparent; color: var(--muted); font-size: 12px; font-weight: 500; cursor: pointer; white-space: nowrap;
        transition: background-color 120ms ease, color 120ms ease, border-color 120ms ease, box-shadow 120ms ease;
    }
    .topbar-inspector-seg:hover { background: var(--sidebar-hover-bg); color: var(--content); }
    .topbar-inspector-seg.active { background: var(--glass-pill-bg); border-color: var(--glass-pill-border); color: var(--content); font-weight: 600; box-shadow: var(--glass-pill-shadow); }

    .transcript-search-bar { display: flex; align-items: center; gap: 6px; padding: 6px 16px; border-bottom: 1px solid var(--hairline); background: var(--surface); flex: none; }
    .transcript-search-input { flex: 1; min-width: 0; height: 30px; min-height: 30px; padding: 4px 10px; border: 1px solid var(--border); border-radius: 999px; background: var(--canvas); color: var(--content); font-size: 12.5px; }
    .transcript-search-count { font-size: 11.5px; color: var(--muted); font-variant-numeric: tabular-nums; white-space: nowrap; }
    .transcript-search-btn { width: 26px; height: 26px; min-width: 26px; min-height: 26px; border: 1px solid var(--hairline); background: transparent; color: var(--content); font-size: 12px; }
    .transcript-search-btn:hover:not(:disabled) { background: var(--composer-pill-hover-bg); }
    .transcript-search-btn:disabled { opacity: 0.45; cursor: not-allowed; }

    .composer-quote-bar { display: flex; align-items: center; gap: 8px; padding: 6px 10px; margin-bottom: 6px; border-radius: 10px; background: var(--surface-subtle, var(--canvas)); border: 1px solid var(--hairline); font-size: 12px; }
    .composer-quote-accent { width: 3px; align-self: stretch; border-radius: 999px; background: var(--accent, var(--info)); flex: none; }
    .composer-quote-copy { display: flex; flex-direction: column; min-width: 0; flex: 1; gap: 1px; }
    .composer-quote-label { font-size: 11px; font-weight: 600; color: var(--muted); }
    .composer-quote-excerpt { color: var(--content); }
    .composer-effort-pill {
        width: auto; height: 28px; min-height: 28px; max-width: 156px; padding: 0 24px 0 11px; background-position: right 8px center;
        border: 1px solid var(--hairline); border-radius: 999px; background-color: var(--composer-pill-bg); color: var(--content);
        font-size: 12px; font-weight: 500; cursor: pointer; flex: none; text-overflow: ellipsis; box-sizing: border-box;
    }
    .composer-effort-pill:hover:not(:disabled) { background-color: var(--composer-pill-hover-bg); }

    /* Responsive & container queries */
    @media (min-width: 761px) {
        .composer-anchor > .composer-context-bar { margin: 0 0 4px 4px; gap: 6px; }
        .composer-context-bar .workspace-pill-btn::after,
        .permission-control::after { content: ''; width: 5px; height: 5px; border: solid currentColor; border-width: 0 1px 1px 0; transform: rotate(45deg); }
        .composer-context-bar .workspace-pill-btn::after { margin: -3px 4px 0 12px; }
        .permission-control::after { flex: none; margin: -3px 2px 0 4px; }
        .workspace-topbar .permission-control:not(.active, .unrestricted, :hover) { background: transparent; border-color: var(--hairline); box-shadow: none; }
    }
    @media (min-width: 761px) and (min-height: 680px) {
        .chat-conversation-column.welcome { justify-content: center; }
        .welcome .transcript-stage { flex: 0 1 auto; }
        .welcome .transcript { flex: 0 1 auto; padding-bottom: 14px; }
    }
    @container (max-width: 545px) {
        .composer-context-bar .expert-label { display: none; }
        .composer-context-bar .context-at { font-size: 19px; }
        .composer-context-bar .workspace-pill-btn { max-width: 35cqi; }
        .composer-context-bar .workspace-sandbox-tag { flex-shrink: 1; overflow: hidden; text-overflow: ellipsis; }
    }
    @container (max-width: 235px) { .composer-context-bar .workspace-pill-label { display: none; } }
    @media (max-width: 1520px) {
        .topbar-seg-label { display: none; }
        .topbar-inspector-seg { padding: 0 7px; }
    }
    @media (pointer: coarse), (max-width: 760px) {
        .composer-context-bar .composer-context-pill { min-width: 44px; min-height: 44px; padding: 0 6px; }
        .chip-remove { min-width: 36px; min-height: 36px; display: inline-flex; align-items: center; justify-content: center; margin: -4px -6px -4px 0; border-radius: 999px; }
    }
    @media (max-width: 760px) {
        .chat-shell,
        .chat-shell.sidebar-collapsed { grid-template-columns: minmax(0, 1fr); }
        .chat-sidebar,
        .host-status-text,
        .workspace-topbar .permission-control .permission-name,
        .workspace-topbar .permission-control .set-name,
        .workspace-topbar .permission-control .permission-extra { display: none; }
        .workspace-topbar { padding: 4px 8px; gap: 4px; flex-wrap: nowrap; height: auto; min-height: 52px; }
        .topbar-actions { gap: 4px; flex-shrink: 0; overflow: visible; }
        .topbar-actions .topbar-icon-pill { flex: none; }
        .topbar-btn-label { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
        .workspace-topbar .icon-btn,
        .workspace-topbar .topbar-icon-pill,
        .workspace-topbar .permission-control { width: 40px; min-width: 40px; min-height: 40px; padding: 0; display: inline-flex; align-items: center; justify-content: center; }
        .workspace-topbar .permission-control .permission-icon { width: 16px; height: 16px; }
        .workspace-topbar .host-status-pill { width: 44px; padding: 0; gap: 2px; }
        .chat-conversation-column { --transcript-inset: 18px; }
        .composer-wrap { padding: 8px 12px max(12px, env(safe-area-inset-bottom)); }
        .composer-box { padding: 10px 12px 8px; border-radius: var(--radius-floating, 26px); }
        .composer-toolbar { padding-bottom: 0; }
    }
    @media (pointer: coarse) {
        .workspace-topbar { height: auto; min-height: 52px; }
        .workspace-topbar .icon-btn,
        .workspace-topbar .topbar-pill,
        .composer-send-btn,
        .composer-stop-btn { min-width: 44px; min-height: 44px; }
        .composer-plus-btn { width: 44px; min-width: 44px; height: 44px; min-height: 44px; }
        .composer-toolbar { height: 44px; }
    }
    @media (max-width: 600px) {
        .workspace-topbar { padding-inline: 4px; gap: 2px; }
        .topbar-permission-anchor { position: static; }
        .toolset-popover { top: calc(100% + 4px); right: 8px; width: min(320px, calc(100vw - 16px)); }
        .composer-footer { gap: 4px; }
        .composer-toolbar-wrap.has-overflow-right::after,
        .topbar-more .host-status-dot { display: none; }
        .composer-toolbar { height: auto; min-height: 44px; overflow: visible; gap: 2px; }
        .topbar-actions { overflow: visible; max-width: none; }
        .topbar-more { --control-hit-size: 44px; }
        .topbar-more .topbar-icon-pill {
            display: flex; justify-content: flex-start; width: 100%; min-height: 44px; height: auto; gap: 10px;
            padding: 6px 12px; border: 0; border-radius: 10px; background: transparent; color: var(--content); box-shadow: none; backdrop-filter: none;
        }
        .topbar-more .topbar-icon-pill:hover { background: var(--composer-pill-hover-bg); }
        .topbar-more .topbar-btn-label,
        .topbar-more .host-status-text { display: block; position: static; width: auto; height: auto; clip-path: none; white-space: normal; text-align: start; }
    }
</style>
