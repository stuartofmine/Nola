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
    import { connectionHref, isConnectionsPage } from '../lib/connectionRoutes';
    import { liveChats, onCoreChange } from '../lib/changes';
    import { onMount, tick, untrack } from 'svelte';
    import { fade, fly, slide } from 'svelte/transition';
    import { SvelteMap, SvelteSet } from 'svelte/reactivity';
    import { createAdaptiveStreamPacer } from '../lib/streamingText';
    import { createReplyHold } from '../lib/replyFollow';
    import { foldAway } from '../lib/foldAway';
    import { replyMotion } from '../lib/replyMotion';
    import { AnonymousDraft } from '../lib/anonymousDraft.svelte.ts';
    import { ChatHandoff } from '../lib/chatHandoff.svelte.ts';
    import { isHandoffClient, type HandoffSource } from '../lib/handoffDirectory';
    import ChatHandoffPicker from '../components/ChatHandoffPicker.svelte';
    import SearchField from '../components/SearchField.svelte';
    import ChatHandoffLock from '../components/ChatHandoffLock.svelte';
    import ChatSideQuestion from '../components/chat/ChatSideQuestion.svelte';
    import { locale, t } from '../lib/i18n';
    import { darkAppearance, toggleAppearance } from '../lib/appearance';
    import { api, ApiError, conversationActionError, errorMessage, hostDisconnected, hostOffline, HostTransportError, isAbortError, type CanonicalError } from '../lib/api';
    import { copyTextToClipboard } from '../lib/clipboard';
    import { isRelayTransportActive, relayTransportRevision } from '../lib/relayTransport';
    import { isImeComposingKeyEvent } from '../lib/ime';
    import { readWebPreferences } from '../lib/webPreferences';
    import { allowsMidRun, bundledSlashCommands, splitComposerCommand, commandFeedback, currentCommandName, detectSlashCommandQuery, executeCoreSlashCommand, fetchCoreSlashCommands, filterSlashCommands, findSlashCommand, matchedSlashAlias, needsArgument, type SlashCommandItem } from '../lib/slashCommands';
    import { dequeueByRequestId, enqueueByRequestId } from '../lib/interactionQueue';
    import { formatDisplayError, isEmptyAssistantMessage, settleInterruptedToolCalls, mergeCanonicalWithPartialAssistant, nextPastedTextFilename, processAttachmentFiles, shouldConvertPastedTextToFile } from '../lib/chatHelpers';
    import { pushToast } from '../lib/toast';
    import { workspaceContentNavigationEvent, navigateWorkspace, noteShownPage } from '../lib/workspaceNavigation';
    import { workspaceDialog, workspaceTabCloseEvent } from '../lib/workspacePageLocation';
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    import { composerHeightFor } from '../lib/composerSize';
    import { inspectorUsesOverlay, layoutDefaults, setWorkspaceWidth, visiblePanelWidths, workspaceWidths } from '../lib/workspaceLayout';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import { emptyContentTabs, managementContentPath, openPageContentTab, selectContentTab, closeContentTab, updatePageContentLocation, conversationTabKey, contentTabDomId, type ConversationContentTabs } from '../lib/conversationContentTabs';
    import { PERMISSION_PROFILE_MODES } from '../lib/securityPolicy';
    import { conversationUrl, displayConversationTitle, parsePermissionProfile, sameConversationId, type ChatConversation } from '../lib/chatConversations';
    import { uiIdentityKey, type UiInteraction, type UiSnapshot, type UiSubmissionOutcome } from '../lib/generativeUi';
    import {
        cancelV2Turn, compactV2Conversation, createV2Conversation, emptyV2TokenUsage,
        mergeV2ToolCall, parseV2ToolCalls, projectPendingInteractions, fetchV2AgentRoomsDirectory, expertDisplay,
        getV2Conversation, parseReplyAttribution, getV2ConversationConfiguration, getV2ConversationPlan,
        getV2ConversationRuntimeSnapshot, getV2ExecutionBackendsUsage, isActiveConversationPhase, isActiveBackgroundTask,
        enqueueV2ConversationMessage, steerV2QueuedMessageNow, removeV2QueuedMessage,
        chooseV2Bot, listV2BotChoices, listV2Conversations, loadV2ModelChoices, listV2WorkspaceDirectories, loadV2MessagesWithUsage, messageRenderKey,
        normalizeV2ReasoningEffort, observeV2ConversationProgress, parseV2ExpertReplies,
        patchV2ConversationConfiguration, patchV2ConversationRuntimeState, saveV2ConversationDraft, reconcileCanonicalMessages, respondV2Permission,
        updateV2ConversationWorkspace, respondV2UserInput, streamV2ChatMessage, followV2Reply,
        submitV2UiInteraction, updateV2ConversationPlan,
        type V2AgentRoom, type V2Attachment, type V2ConversationPlan, type V2ConversationRuntimeSnapshot,
        type V2BotChoice, type V2Expert, type V2ExecutionBackendUsageItem, type V2ModelChoice, type V2PermissionProfile,
        type V2PermissionPrompt, type V2PermissionResolution, type V2QueuedMessageItem, type V2ReasoningEffort,
        type V2PendingPrompt, type V2StreamCallbacks, type V2TurnObservation, type V2UiActionPayload, type V2UserQuestion, type V2WorkspaceDirectoryListing,
    } from '../lib/v2Chat';
    import ChatConversationManager from '../components/ChatConversationManager.svelte';
    import ConfirmationDialog from '../components/ConfirmationDialog.svelte';
    import { attachmentPreview, type InspectorPreviewItem } from '../lib/inspectorPreview';
    import { INSPECTOR_REGIONS, type InspectorRegion } from '../lib/inspectorTabs';
    import CommandPalette from '../components/CommandPalette.svelte';
    import { conceptIcons } from '../lib/conceptIcons';
    import { isShortcut, shortcutLabel, type PaletteCommand } from '../lib/commandPalette';
    import { utilityDestinations, workspaceDestinations } from '../lib/workspaceDestinations';
    import { settingsCategories, settingsCategoryIcons } from '../lib/settingsCategories';
    import DesktopPluginNavigation from '../components/DesktopPluginNavigation.svelte';
    import { desktopPluginPath, extractPluginPageId, localizedPluginPageTitle, openChatWithPromptEvent, type DesktopPluginPage, type OpenChatWithPromptDetail } from '../lib/desktopPluginPages';
    import PanelResizeHandle from '../components/PanelResizeHandle.svelte';
    import WorkspacePrimaryQuickNav from '../components/WorkspacePrimaryQuickNav.svelte';
    import ActionMenu from '../components/ActionMenu.svelte';
    import ConversationContentTabsView from '../components/ConversationContentTabs.svelte';
    import WorkspacePageTab from '../components/WorkspacePageTab.svelte';
    import { newsCount } from '../lib/notifications';
    import CountBadge from '../components/CountBadge.svelte';
    import PrototypeIcon from '../components/PrototypeIcon.svelte';
    import ChatEmptyState from '../components/chat/ChatEmptyState.svelte';
    import { sidebarNotices } from '../lib/sidebarNotices';
    import ChatMessageItem from '../components/chat/ChatMessageItem.svelte';
    import BotFace from '../components/BotFace.svelte';
    import RuntimePickerPopover from '../components/chat/RuntimePickerPopover.svelte';
    import ChatPermissionCard from '../components/chat/ChatPermissionCard.svelte';
    import ChatMessageQueue from '../components/chat/ChatMessageQueue.svelte';
    import ChatQuestionCard from '../components/chat/ChatQuestionCard.svelte';
    import ChatPlanBanner from '../components/chat/ChatPlanBanner.svelte';
    import InlineError from '../components/InlineError.svelte';
    import ChatExpertPicker from '../components/chat/ChatExpertPicker.svelte';
    import LocalModelStatusIndicator from '../components/LocalModelStatusIndicator.svelte';
    import ExternalTerminalDrawer from '../components/ExternalTerminalDrawer.svelte';

    const NEW_DRAFT_KEY = '__new__';
    const ownDialog = workspaceDialog();

    let moreActions = $state<ActionMenu>();
    let contentTitle = $state<ConversationContentTabsView>();
    let viewportWidth = $state(typeof window === 'undefined' ? 1280 : window.innerWidth);
    const notices = sidebarNotices();
    let sidebarOpen = $state(true);
    let inspectorOpen = $state(false);
    let inspectorTab = $state<InspectorRegion>('tasks');
    type ConversationInspectorComponent = typeof import('../components/ConversationInspector.svelte').default;
    type ExpertRoomManagerComponent = typeof import('../components/ExpertRoomManager.svelte').default;
    type FilePreviewModalComponent = typeof import('../components/FilePreviewModal.svelte').default;
    let ConversationInspectorView = $state<ConversationInspectorComponent | null>(null);
    let ExpertRoomManagerView = $state<ExpertRoomManagerComponent | null>(null);
    let FilePreviewModalView = $state<FilePreviewModalComponent | null>(null);
    $effect(() => { if (inspectorOpen && !ConversationInspectorView) void import('../components/ConversationInspector.svelte').then(m => { ConversationInspectorView = m.default; }); });
    $effect(() => { if (expertManagerOpen && !ExpertRoomManagerView) void import('../components/ExpertRoomManager.svelte').then(m => { ExpertRoomManagerView = m.default; }); });
    $effect(() => { if (filePreviewModal && !FilePreviewModalView) void import('../components/FilePreviewModal.svelte').then(m => { FilePreviewModalView = m.default; }); });
    let runtimeSnapshot = $state<V2ConversationRuntimeSnapshot | null>(null);
    let conversationListRefreshTimer: ReturnType<typeof setTimeout> | undefined;
    function scheduleConversationListRefresh() {
        if (conversationListRefreshTimer !== undefined) clearTimeout(conversationListRefreshTimer);
        conversationListRefreshTimer = setTimeout(() => {
            conversationListRefreshTimer = undefined;
            void conversationManager?.refresh();
        }, 350);
    }

    let palette = $state<CommandPalette>();
    let runInChat = $state.raw<() => void>();
    const inDesktopApp = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
    const paletteCommands = $derived.by((): PaletteCommand[] => {
        const conversation = t($locale, 'commandPalette.sectionActions'), view = t($locale, 'commandPalette.sectionView');
        const go = t($locale, 'commandPalette.sectionDestinations'), settings = t($locale, 'shell.settings');
        const inChat = (run: () => void) => () => { if (!isConversationTabActive) handleSelectContentTab(conversationTabKey); runInChat = run; };
        return [
            { id: 'new', section: conversation, label: t($locale, 'shell.conversations.new'), icon: 'edit', keywords: 'new',
                shortcut: inDesktopApp ? shortcutLabel('N') : undefined, run: () => void createFromSidebar() },
            ...(shielded ? [] : [{ id: 'write', section: conversation, label: t($locale, 'commandPalette.focusComposer'), icon: 'chat', keywords: 'message', run: inChat(() => void focusComposerEnd()) }] as const),
            ...(active && !shielded ? [
                { id: 'find', section: conversation, label: t($locale, 'chatPage.searchConversation'), icon: 'search', keywords: 'find', run: inChat(openTranscriptSearch) },
                { id: 'side', section: conversation, label: t($locale, 'chatConversations.sideTitle'), icon: 'question', keywords: 'btw', run: inChat(() => openSideQuestion()) },
            ] as const : []),
            ...(viewportWidth > 760 ? [{ id: 'sidebar', section: view, label: t($locale, 'shell.toggleSidebar'), icon: 'sidebar', keywords: 'sidebar', shortcut: shortcutLabel('B'),
                run: () => { sidebarOpen = !sidebarOpen; } }] as const : []),
            ...(shielded ? [] : INSPECTOR_REGIONS.map(region => ({ id: region.id, section: view, label: t($locale, region.labelKey), icon: inspectorIcons[region.id], keywords: region.id,
                run: inChat(() => toggleInspectorRegion(region.id)) }))),
            { id: 'appearance', section: view, label: t($locale, 'shell.toggleAppearance'), icon: $darkAppearance ? 'sun' : 'moon', keywords: 'theme dark light', run: toggleAppearance },
            // Settings are listed one by one below.
            ...[...workspaceDestinations, utilityDestinations.activity, utilityDestinations.connections].map(({ path, icon, labelKey }) => ({ id: path, section: go, label: t($locale, labelKey), icon, keywords: path, run: () => openManagementTab(path) })),
            // Connections already have a page of their own above.
            ...settingsCategories.filter(category => category !== 'connections').map(category => ({ id: `settings-${category}`, section: settings,
                label: t($locale, `settings.category.${category}`), icon: settingsCategoryIcons[category], keywords: `settings ${category}`,
                shortcut: category === 'general' ? shortcutLabel(',') : undefined, run: () => openManagementTab(`/settings?section=${category}`) })),
        ];
    });
    function paletteChats(query: string): PaletteCommand[] {
        return (conversationManager?.find(query, query ? 8 : 5) ?? []).map(({ conversation, title, preview }) => ({
            id: `chat-${conversation.conversationId}`, section: t($locale, 'commandPalette.conversations'), label: title, detail: preview,
            icon: conversation.botId ? conceptIcons.bots : conceptIcons.chats, run: () => {
                if (!isConversationTabActive) handleSelectContentTab(conversationTabKey);
                const opened = conversation.conversationId === active?.conversationId ? Promise.resolve() : openConversation(conversation);
                void Promise.resolve(opened).then(() => { runInChat = () => void focusComposerEnd(); });
            },
        }));
    }
    /** Returns whether the key was one of ours. */
    function runShortcut(event: KeyboardEvent): boolean {
        if (isShortcut(event, 'k')) { if (!document.querySelector('dialog:modal:not(.command-palette)')) palette?.toggle(); }
        else if (document.querySelector('dialog:modal')) return false;
        else if (isShortcut(event, 'b') && viewportWidth > 760) sidebarOpen = !sidebarOpen;
        else if (isShortcut(event, ',')) openManagementTab('/settings?section=general');
        // Browsers keep this one for a new window.
        else if (inDesktopApp && isShortcut(event, 'n')) void createFromSidebar();
        else return false;
        return true;
    }

    const inspectorIcons = { tasks: conceptIcons.tasks, artifacts: conceptIcons.artifacts, context: conceptIcons.context } as const satisfies Record<InspectorRegion, string>;
    function toggleInspectorRegion(region: InspectorRegion) {
        if (inspectorOpen && inspectorTab === region) closeInspector();
        else { inspectorTab = region; inspectorOpen = true; }
    }

    // In-conversation transcript search state
    let transcriptSearchOpen = $state(false);
    let transcriptSearchQuery = $state('');
    let transcriptSearchIndex = $state(0);
    let externalTerminalOpen = $state(false);
    let externalTerminalConversationId = $state<string | null>(null);
    $effect(() => {
        const cid = active?.conversationId ?? null;
        if (cid !== externalTerminalConversationId) {
            externalTerminalConversationId = cid;
            externalTerminalOpen = false;
        }
        if (selectedExecutionBackend === 'nola' || !cid) {
            externalTerminalOpen = false;
        }
    });
    let transcriptSearchInputEl = $state<HTMLInputElement>();
    let transcriptSearchCompositionEndMs = 0;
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
        externalTerminalOpen = false;
        transcriptSearchOpen = true;
        void tick().then(() => { transcriptSearchInputEl?.focus(); transcriptSearchInputEl?.select(); });
    }
    function closeTranscriptSearch() { transcriptSearchOpen = false; transcriptSearchQuery = ''; transcriptSearchIndex = 0; }
    $effect(() => {
        const targetId = activeSearchMatchId;
        if (!transcriptSearchOpen || !targetId || !transcriptEl) return;
        transcriptEl.querySelector<HTMLElement>(`[data-message-id="${CSS.escape(targetId)}"]`)?.scrollIntoView({ block: 'center', behavior: 'smooth' });
    });
    function stepTranscriptSearch(delta: 1 | -1) {
        if (!transcriptSearchMatches.length) return;
        transcriptSearchIndex = (transcriptSearchIndex + delta + transcriptSearchMatches.length) % transcriptSearchMatches.length;
    }

    // Quote-reply & stable message item callbacks (zero inline closures inside {#each messages})
    // A selection is local to the conversation. Keep only the selected excerpt,
    // never a second copy of the draft, tool arguments or message attachments.
    type MessageQuote = { messageId: string; seq?: number; excerpt: string };
    const quotes = new SvelteMap<string, MessageQuote>();
    const quoteExcerpt = (text: string) => text.trim().split('\n', 4).join('\n');
    function quoteMessage(msg: V2Message, visibleText: string) {
        const id = active?.conversationId;
        const excerpt = quoteExcerpt(visibleText);
        if (!id || !excerpt || !messages.includes(msg)) return;
        const selection = { messageId: msg.id, seq: msg.seq, excerpt };
        quotes.set(id, selection);
        void tick().then(() => { if (quotedMessage === selection) composerEl?.focus(); });
    }
    function clearQuotedMessage() { if (active) quotes.delete(active.conversationId); }
    function withQuote(text: string, quote?: MessageQuote | null) {
        if (!quote) return text;
        const prefix = quote.excerpt.split('\n').map(line => `> ${line}`).join('\n');
        return text.trim() ? `${prefix}\n\n${text}` : prefix;
    }
    function cancelEditMessage() { confirmEditIndex = null; }
    async function toggleMessageReasoning(msgId: string, next: boolean, trigger: HTMLElement) {
        // A native details toggle can arrive after a cached conversation switch.
        if (!transcriptEl?.contains(trigger)) return;
        reasoningOpenByMessage[msgId] = next;
        if (!next) return;
        // Reveal the first lines once on explicit open or pane change. Subsequent data
        // and layout changes must not move the reader away from this selection.
        disengageFollowForUserScroll();
        await tick();
        const viewport = transcriptEl;
        if (!viewport?.contains(trigger)) return;
        // The first disclosure may create both the detail and the jump button.
        // Measure their actual positions once, while the user is opening the view.
        const originalTop = viewport.scrollTop;
        const panel = trigger.closest('.process-history') ?? trigger.nextElementSibling;
        if (panel?.matches('.process-history') && panel.getAnimations().length) {
            // Svelte replaces its initial zero-duration animation with the intro.
            // Bounded fallback timeout guarantees listeners never leak on unmount/switch.
            await new Promise<void>(resolve => {
                let done = false;
                const fallback = setTimeout(finish, replyMotion.handoffMs + 150);
                function finish() {
                    if (done) return;
                    done = true;
                    clearTimeout(fallback);
                    panel?.removeEventListener('introend', finish);
                    panel?.removeEventListener('outrostart', finish);
                    resolve();
                }
                panel.addEventListener('introend', finish);
                panel.addEventListener('outrostart', finish);
            });
            if (!reasoningOpenByMessage[msgId] || viewport !== transcriptEl || !viewport.contains(trigger)
                || Math.abs(viewport.scrollTop - originalTop) > 1) return;
        }
        syncViewportMetrics(viewport);
        await tick();
        if (viewport !== transcriptEl || !viewport.contains(trigger) || Math.abs(viewport.scrollTop - originalTop) > 1) return;
        const card = trigger.closest('.tool-card') ?? trigger.nextElementSibling?.querySelector('.tool-card.direct[open]');
        const detail = card ? card.querySelector('pre, :scope > .tool-detail-label') : trigger.nextElementSibling;
        if (!detail) return;
        const view = viewport.getBoundingClientRect();
        const bounds = detail.getBoundingClientRect();
        const source = trigger.getBoundingClientRect();
        // A second call may add a row header. The detail toolbar keeps its
        // height when a result arrives, so only reserve the extra row.
        const reserve = card?.matches('.direct[data-status="running"]')
            ? source.height
            : card?.nextElementSibling?.querySelector(':scope > summary')?.getBoundingClientRect().height ?? 0;
        const lineHeight = (node: Element) => {
            const style = getComputedStyle(node);
            return parseFloat(style.lineHeight) || parseFloat(style.fontSize);
        };
        const line = lineHeight(detail);
        const reveal = Math.min(line * (card ? 5 : 3), view.height / 2);
        let desiredBottom = Math.min(bounds.bottom, bounds.top + reveal) + reserve;
        // On short replies, an explicit reveal should not leave half a line
        // peeking out from under the composer. Never chase later deltas.
        if (card?.matches('.direct:not([data-status="running"])')) {
            const reply = card.closest('.process-disclosure')?.nextElementSibling;
            if (reply?.matches('.message-body')) {
                const prose = reply.getBoundingClientRect();
                const replyLine = lineHeight(reply.querySelector('p') ?? reply);
                if (prose.top - desiredBottom < 3 * replyLine && prose.height <= Math.min(4 * replyLine, view.height / 4)) {
                    desiredBottom = Math.max(desiredBottom, prose.bottom);
                }
            }
        }
        const buttonTop = viewport.parentElement?.querySelector('.scroll-anchor-bar .scroll-latest-btn')?.getBoundingClientRect().top;
        const offset = Math.min(desiredBottom + line / 2 - (buttonTop ?? view.bottom), source.top - view.top - line / 3);
        if (offset > 0) setProgrammaticScrollTop(viewport, viewport.scrollTop + offset, viewport.scrollHeight, viewport.clientHeight);
    }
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
                reportChatError(cause);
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
        runtimeSnapshot?.background_tasks.filter(task => !task.run && isActiveBackgroundTask(task)).length ?? 0,
    );
    /** Work handed to other agents that still runs or waits for the reader. */
    const openDispatch = $derived(runtimeSnapshot?.background_tasks.find(task => task.run?.open)?.run);

    function refreshActiveRuntimeSnapshot() {
        const convId = active?.conversationId;
        if (!convId) return;
        const serial = generation;
        void getV2ConversationRuntimeSnapshot(convId)
            .then(snap => {
                if (serial === generation && active?.conversationId === convId) {
                    applyRuntimeSnapshot(snap);
                }
            })
            .catch(() => {});
    }
    // Core writes what the snapshot says about dispatched work.
    $effect(() => { void $locale; untrack(refreshActiveRuntimeSnapshot); });

    function syncRecoveredDraft(owner: string) {
        if (shielded || interruptedDrafts.has(owner) || active?.conversationId !== owner || !permissionProfile || !dirtyDrafts.has(owner)) return;
        // Sync only this conversation's latest local edit. This never
        // enqueues a message or replays a failed send.
        const staged = conversationDrafts.get(owner);
        if (staged) persistDraftToRuntime(owner, staged.text, true);
    }

    let reconnectingHost = $state(false);
    let recoveringLink = false;
    $effect(() => {
        if ($hostDisconnected) {
            recoveringLink = true;
            workspacePickerOpen = false;
        } else if (recoveringLink) {
            recoveringLink = false;
            // Passive recovery is read-only. A failed permission write still
            // needs an explicit retry for the original conversation.
            untrack(() => {
                if (!reconnectingHost && active) void reconnectHost();
            });
        }
    });

    async function reconnectHost() {
        if (reconnectingHost || shielded) return;
        reconnectingHost = true;
        const owner = active?.conversationId, serial = generation;
        try {
            if (!owner) {
                await api('/api/verify/nodes', {cache: 'no-store'});
                return;
            }
            if (active && permissionReadFailed && !streaming && !sending) {
                await openConversation(active, true);
                if (!$hostDisconnected) syncRecoveredDraft(owner);
                return;
            }
            const snapshot = await getV2ConversationRuntimeSnapshot(owner);
            if (!isCurrentConversation(owner, serial)) return;
            applyRuntimeSnapshot(snapshot);
            if (runtimeSnapshot?.revision !== snapshot.revision) return;
            syncRecoveredDraft(owner);
            // A reply that waits for its next try is picked up at once.
            if (!sending && (!streaming || !streamController)) {
                restorePrompts(snapshot);
                if (streaming || snapshot.queued_messages?.[0]?.host_send || isActiveConversationPhase(snapshot.phase)) void reconnectActiveTurn(owner, serial);
                else await reloadActiveConversation(owner, serial);
            }
        } catch (cause) {
            if (serial === generation && !isAbortError(cause)) {
                reportChatError(cause);
            }
        } finally {
            reconnectingHost = false;
        }
    }

    function closeInspector() {
        inspectorPreview = null;
        inspectorOpen = false;
        refreshActiveRuntimeSnapshot();
    }

    let conversationManager = $state<ChatConversationManager>();
    let conversationWriting = $state(false);
    let confirmation = $state<ConfirmationHandle>();
    let isDragOver = $state(false);

    type ConversationDraftState = {
        text: string;
        attachments: V2Attachment[];
        experts: V2Expert[];
        updatedAtMs?: number;
    };

    let active = $state<ChatConversation | null>(null);
    const handoff = new ChatHandoff(onHandoffChanged, id => draftWrites.get(id));
    const canPickHandoff = $derived(isHandoffClient(viewportWidth));
    const pickerEntry = new URL(window.location.href).searchParams.get('handoff') === 'select'
        && isHandoffClient(window.innerWidth);
    let pickingHandoff = $state(pickerEntry);
    let revealing = $state(false);
    const shielded = $derived(handoff.locked || revealing);
    // Keep the model, device status and handoff readable on the narrowest
    // phones. Decide before the host responds so buttons never change places.
    const newChatInMenu = $derived(viewportWidth < 375 && !shielded);
    let sideQuestion = $state<string | null>(null);
    const interruptedDrafts = new Set<string>();

    function onHandoffChanged(id: string, locked: boolean) {
        if (!active || active.conversationId !== id) return;
        conversationMessageCache.delete(id);
        scheduleConversationListRefresh();
        if (locked) {
            // The Host retains the turn. Detach this view, invalidate pending UI
            // callbacks, and stop all automatic sends and draft flushes.
            if (dirtyDrafts.has(id)) interruptedDrafts.add(id);
            cancelDraftWrites(id);
            leaveConversation();
            closeTranscriptSearch();
            closeInspector();
            closeWorkspacePicker();
            closeSlashPicker();
            closeExpertPicker();
            externalTerminalOpen = expertManagerOpen = false;
            filePreviewModal = sideQuestion = null;
            slashCommandResult = goalInput = null;
            confirmEditIndex = null;
            moreActions?.close();
            return;
        }
        // A new Core snapshot must replace the old draft, history, interactions
        // and queues before this browser can accept another action.
        void openConversation(active, true, false, true);
    }

    function closeHandoffPicker() {
        if (pickerEntry && !active && viewportWidth <= 760) {
            // The picker can be opened from either Connections or the chat
            // directory. A direct link has no in-app history to return to.
            if ((window.history.state?.nolaWorkspaceIndex ?? 0) > 0) window.history.back();
            else navigateWorkspace('/conversations');
            return;
        }
        pickingHandoff = false;
        if (pickerEntry && !active) loadChatSources();
    }

    async function acquireSelection(id: string, source: HandoffSource, signal: AbortSignal) {
        const serial = generation;
        const transport = relayTransportRevision();
        const current = () => !signal.aborted && pickingHandoff && !document.hidden &&
            generation === serial && transport === relayTransportRevision();
        const failed = t($locale, 'chatConversations.transferFailed');
        if (!current() || handoff.busy || conversationWriting) return failed;
        // A directory entry may be older than the ordinary sidebar page.
        // Resolve its exact header, never a title match or the first chat.
        const target = await getV2Conversation(id, signal);
        if (!current() || target.conversationId !== id) return failed;
        const owners = new Set([currentDraftKey(), id]);
        flushAllDraftSyncTimers();
        await Promise.allSettled([...owners].map(key => draftWrites.get(key)));
        if (!current()) return failed;
        if ([...owners].some(key => dirtyDrafts.has(key))) return t($locale, 'chatConversations.unsaved');
        if (!await handoff.change('acquire', { id, source, current })) return failed;
        pickingHandoff = false;
        conversationMessageCache.delete(id);
        void openConversation(target, false, false, true);
        if (conversationManager) scheduleConversationListRefresh();
        pushToast(t($locale, 'chatConversations.acquired'), 'success', 2300, 'conversation-action');
    }

    async function changeHandoff() {
        const id = active?.conversationId, serial = generation;
        if (!id || shielded || handoff.busy) return;
        const release = handoff.owned;
        if (!release && !await confirmation?.ask({
            title: t($locale, 'chatConversations.acquire'),
            description: t($locale, 'chatConversations.acquireHint'),
            details: [{ label: t($locale, 'chatConversations.titleField'), value: activeTabTitle },
                { label: t($locale, 'settings.host'), value: hostDisplayName || (isRelayTransportActive() ? 'Nola' : location.host) }],
            confirmLabel: t($locale, 'chatConversations.acquire'),
        })) return;
        if (!isCurrentConversation(id, serial) || handoff.owned !== release) return;
        flushAllDraftSyncTimers();
        await draftWrites.get(id)?.catch(() => {});
        if (!isCurrentConversation(id, serial)) return;
        if (dirtyDrafts.has(id)) { pushToast(t($locale, 'chatConversations.unsaved'), 'error'); return; }
        try {
            const changed = await handoff.change(release ? 'release' : 'acquire');
            if (!changed || !isCurrentConversation(id, serial)) return;
            scheduleConversationListRefresh();
            if (release) {
                pushToast(t($locale, 'chatConversations.released'), 'success', 2300, 'conversation-action');
                if (viewportWidth <= 760) navigateWorkspace('/conversations');
            } else {
                pushToast(t($locale, 'chatConversations.acquired'), 'success', 2300, 'conversation-action');
                onHandoffChanged(id, false);
            }
        } catch (cause) {
            if (isCurrentConversation(id, serial) && !handoff.locked) {
                pushToast(conversationActionError(cause, t($locale, 'chatConversations.transferFailed')), 'error', 4200, 'conversation-action');
            }
        }
    }

    function openSideQuestion(question = '', fromComposer = false) {
        if (!active || shielded || sideQuestion !== null) return;
        moreActions?.close();
        closeSlashPicker();
        closeExpertPicker();
        if (fromComposer) restoreDraftForKey(active.conversationId);
        sideQuestion = question;
    }
    const quotedMessage = $derived(active && quotes.get(active.conversationId));
    let unavailableConversationId = $state<string | null>(null);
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
    // Keep the composer bound to a known owner, including the first frame of a deep link.
    const bootController = new AbortController();
    let loading = $state(true);
    let hydratingControls = $state(false);
    let showLoadingIndicator = $state(false);
    let transcriptRevealed = $state(true);
    /** The page was empty for a moment before. A chat that is ready at once is simply there. */
    let revealsFromEmpty = $state(false);
    let loadingIndicatorTimer: ReturnType<typeof setTimeout> | undefined;
    // During a gesture, coalesce layout work without accumulating a second
    // character queue. StreamingText owns the visual reveal of new text.
    const scrollBatchMs = 64;
    let scrollingUntil = 0;
    let sending = $state(false);
    let modelSaving = $state(false);
    let toolsetSaving = $state(false);
    let surfaceCommitConversation = $state<string | null>(null);
    let streaming = $state(false);
    // Preparing the next draft is independent of the running tool.
    // Workspace changes still affect execution and must wait for this turn.
    const draftToolsDisabled = $derived(loading || hydratingControls || (sending && !streaming));
    let queuedMessages = $state<V2QueuedMessageItem[]>([]);
    let queueMutation = $state(false);
    const queueBusy = $derived(shielded || handoff.transferring || queueMutation || $hostDisconnected || reconnectingHost);
    // Core owns the queue and sends what waits in it. This page only shows it.
    const hostSendsNext = $derived(!!queuedMessages[0]?.host_send);
    /** Right between two replies: the next message is about to go. */
    let awaitingNext = $state(false);
    const queuePaused = $derived(queuedMessages.length > 0 && !hostSendsNext && !streaming && !sending && !awaitingNext);
    const staleQueueError = 'queued_message_stale';
    async function expectedSteerRunId(id: string, serial: number): Promise<string> {
        const tail = messages.at(-1);
        const interrupt = streaming;
        if (interrupt && tail?.role === 'assistant' && tail.runId && (tail.streaming || !tail.seq)) return tail.runId;
        // An older host may not send the run ID in its admission headers.
        // Never turn an idle "Send now" into a request to stop a new run.
        const snap = await getV2ConversationRuntimeSnapshot(id);
        const runId = snap.live_turn?.run_id || snap.active_run_id;
        if (!isCurrentConversation(id, serial) || streaming !== interrupt || cancelling
            || isActiveConversationPhase(snap.phase) !== interrupt || (interrupt && (!runId || messages.at(-1)?.id !== tail?.id))
            || (prompts[0] && snap.pending_interactions[0]?.request_id !== prompts[0].requestId)) {
            throw new ApiError(409, staleQueueError, staleQueueError);
        }
        return interrupt ? runId! : '';
    }
    async function refreshStaleQueue(id: string, serial: number) {
        error = staleQueueError;
        try {
            const snap = await getV2ConversationRuntimeSnapshot(id);
            if (!isCurrentConversation(id, serial)) return;
            applyRuntimeSnapshot(snap);
            queuedMessages = snap.queued_messages ?? [];
            return snap;
        } catch (cause) {
            if (serial === generation && !(cause instanceof HostTransportError)) pushToast(errorMessage(cause), 'error');
        }
    }
    function applyRuntimeSnapshot(snap: V2ConversationRuntimeSnapshot) {
        if (snap.conversation_id !== active?.conversationId) return;
        handoff.snapshot(snap.conversation_id, snap.handoff);
        if (handoff.locked) return;
        if (runtimeSnapshot && snap.revision < runtimeSnapshot.revision) return;
        runtimeSnapshot = snap;
        permissionProfile = snap.control.permission_profile;
        if (!queueMutation) queuedMessages = snap.queued_messages ?? [];
    }

    async function runQueueMutation(fn: (convId: string, expectedGen: number) => Promise<void>) {
        if (!active || queueBusy || hydratingControls) return;
        const convId = active.conversationId, expectedGen = generation;
        if (error === staleQueueError) error = '';
        queueMutation = true;
        try { await fn(convId, expectedGen); }
        catch (cause) {
            if (!isCurrentConversation(convId, expectedGen)) return;
            if (cause instanceof ApiError && (cause.code === staleQueueError || cause.code === 'not_found')) {
                const snap = await refreshStaleQueue(convId, expectedGen);
                if (snap && isActiveConversationPhase(snap.phase) && !streamController && !sending) void reconnectActiveTurn(convId, expectedGen);
            } else if (!(cause instanceof HostTransportError)) pushToast(errorMessage(cause), 'error');
        }
        finally { if (expectedGen === generation) queueMutation = false; }
    }

    const enqueueActiveDraft = (mode: 'queue' | 'steer' = 'queue', content?: string) => {
        if (permissionBlocked || queueHasExtras) return;
        const original = draft;
        const text = content ?? (original.startsWith('//') ? original.slice(1) : original).trim();
        if (!text) return;
        const quote = quotedMessage;
        const submitted = conversationDrafts.get(currentDraftKey());
        return runQueueMutation(async (convId, serial) => {
            const expectedRunId = mode === 'steer' ? await expectedSteerRunId(convId, serial) : undefined;
            if (!isCurrentConversation(convId, serial)) return;
            const res = await enqueueV2ConversationMessage(convId, withQuote(text, quote), mode, expectedRunId);
            if (quote && quotes.get(convId) === quote) quotes.delete(convId);
            if (isCurrentConversation(convId, serial)) {
                queuedMessages = res.queued_messages ?? [];
                if (conversationDrafts.get(convId) === submitted && draft === original) {
                    draft = '';
                    saveDraftForKey(currentDraftKey(), '', attachments, selectedExperts, true);
                }
                if (res.cancelled_active && streaming) cancellationNotice = 'chatPage.cancelPending';
                void followQueue(convId, serial);
            }
        });
    };

    const steerQueuedNow = (itemId: string, onAccepted?: () => void) => runQueueMutation(async (convId, expectedGen) => {
        const expectedRunId = await expectedSteerRunId(convId, expectedGen);
        if (!isCurrentConversation(convId, expectedGen)) return;
        const res = await steerV2QueuedMessageNow(convId, itemId, expectedRunId);
        if (!isCurrentConversation(convId, expectedGen)) return;
        if (res.item?.id !== itemId) throw new ApiError(409, staleQueueError, staleQueueError);
        queuedMessages = res.queued_messages ?? [];
        onAccepted?.();
        if (res.cancelled_active && streaming) cancellationNotice = 'chatPage.cancelPending';
        void followQueue(convId, expectedGen);
    });

    const removeQueuedItem = (itemId: string, restoreText?: string) => runQueueMutation(async (convId, expectedGen) => {
        const res = await removeV2QueuedMessage(convId, itemId);
        if (!isCurrentConversation(convId, expectedGen)) return;
        queuedMessages = res.queued_messages ?? [];
        if (res.removed && restoreText && !draft.trim()) { draft = restoreText; saveDraftForKey(currentDraftKey()); composerEl?.focus(); }
    });

    /** Goes over to the reply to the next message, which the host sends by itself. */
    async function followQueue(convId: string, serial: number) {
        if (!hostSendsNext || awaitingNext || streaming || sending || !isCurrentConversation(convId, serial)) return;
        awaitingNext = true;
        try {
            for (;;) {
                const snap = await getV2ConversationRuntimeSnapshot(convId);
                const live = isActiveConversationPhase(snap.phase) ? snap.live_turn : null;
                if (live || !snap.queued_messages?.[0]?.host_send) {
                    if (isCurrentConversation(convId, serial)) await reloadActiveConversation(convId, serial);
                    if (!isCurrentConversation(convId, serial) || !active || sending) return;
                    applyRuntimeSnapshot(snap);
                    if (!live) return;
                    clearPendingInteractions();
                    restorePrompts(snap);
                    appendLiveTurn(live, active);
                    settleAtEnd();
                    void reconnectActiveTurn(convId, serial);
                    return;
                }
                await new Promise(resolve => setTimeout(resolve, 80));
                if (!isCurrentConversation(convId, serial) || sending) return;
            }
        } catch (cause) {
            // The link recovers by itself, and then the conversation is read again.
            if (serial === generation) reportChatError(cause);
        } finally {
            if (serial === generation) awaitingNext = false;
        }
    }
    let lastCompositionEndMs = 0;

    function openAttachmentPreview(att: V2Attachment) {
        filePreviewModal = attachmentPreview(att, active?.conversationId);
    }

    $effect(() => {
        active?.conversationId;
        inspectorPreview = null;
        filePreviewModal = null;
    });

    function reasoningChoice(msgId: string): boolean | undefined {
        const choice = reasoningOpenByMessage[msgId];
        return typeof choice === 'boolean' ? choice : undefined;
    }
    let error = $state('');
    function reportChatError(cause: unknown) {
        // The shared strip owns network errors through recovery. Do not leave
        // a second translated string behind when a later read succeeds.
        if (!(cause instanceof HostTransportError)) error = errorMessage(cause);
    }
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
        retryDraft?: boolean;
    };
    let lastFailedPrompt = $state<FailedPromptRecord | null>(null);
    let generation = $state(0);
    let streamController: AbortController | null = null;
    // Older Hosts cancel when the initial SSE reader disconnects. Keep only unacknowledged
    // readers until completion. Detached views ignore their events by generation.
    const legacyTurnReaders = new Set<AbortController>();
    let transcriptEl = $state<HTMLDivElement>();
    let composerEl = $state<HTMLTextAreaElement>();
    let fileInputEl = $state<HTMLInputElement>();
    let expertPopupEl = $state<HTMLDivElement>();
    let expertToggleBtnEl = $state<HTMLButtonElement>();

    // Smart scroll anchor
    let isPinnedToBottom = $state(true);
    let transcriptHasMoreBelow = $state(false);

    // Model, external agent runtime, 3-tier permission profile, and reasoning effort
    let modelChoices = $state<V2ModelChoice[]>([]);
    let offModels = $state.raw<Record<string, string>>({});
    let botChoices = $state.raw<V2BotChoice[]>([]);
    let hostNeedsModel = $state<boolean>();
    let modelCatalog = $state<'loading' | 'complete' | 'partial'>('loading');
    let modelRequest = 0;
    let hostRequest = 0;
    let selectedModelId = $state('');
    let externalBackends = $state<V2ExecutionBackendUsageItem[]>([]);
    function readEnabledExternalModelIds(): Record<string, string[]> {
        const defaults = readWebPreferences().externalAgentDefaults ?? {};
        const out: Record<string, string[]> = {};
        for (const [id, entry] of Object.entries(defaults)) {
            if (entry.enabledModelIds?.length) out[id] = entry.enabledModelIds;
            else if (entry.modelId) out[id] = [entry.modelId];
        }
        return out;
    }
    let enabledExternalModelIds = $state<Record<string, string[]>>(readEnabledExternalModelIds());
    const initialWebPrefs = readWebPreferences();
    const initialExternalDefault = initialWebPrefs.defaultExecutionBackend !== 'nola'
        ? initialWebPrefs.externalAgentDefaults?.[initialWebPrefs.defaultExecutionBackend]
        : undefined;
    let selectedExecutionBackend = $state<string>(initialWebPrefs.defaultExecutionBackend);
    // The complete model list usually arrives well before optional external CLI discovery.
    const checkingModels = $derived(selectedExecutionBackend === 'nola' && modelCatalog === 'loading');
    const modelIsMissing = $derived(needsModelConfig || queuedMessages[0]?.error?.recovery_action === 'configure_model');
    const showModelSetup = $derived(!$hostOffline && selectedExecutionBackend === 'nola' && (modelIsMissing ||
        (modelChoices.length === 0 && (hostNeedsModel ?? modelCatalog === 'complete'))));
    let selectedExternalModelId = $state(initialExternalDefault?.modelId ?? '');
    let defaultPermissionProfile = $state<V2PermissionProfile | null>(null);
    let newChatPermissionTouched = $state(false);
    let newChatRuntimeTouched = false;
    let permissionProfile = $state<V2PermissionProfile | null>(null);
    // Keep an unconfirmed edit attached to its owner, even when navigating away during a write.
    const permissionChanges = new SvelteMap<string, { profile: V2PermissionProfile; request?: Promise<V2ConversationRuntimeSnapshot> }>();
    const permissionChange = $derived(active ? permissionChanges.get(active.conversationId) : undefined);
    const permissionSaving = $derived(!!permissionChange?.request);
    const permissionReadFailed = $derived(!!active && !hydratingControls && !permissionProfile);
    const permissionBlocked = $derived($hostDisconnected || reconnectingHost || !!unavailableConversationId || permissionReadFailed || !!permissionChange);
    const requestedNewProfile = $derived(!active && newChatPermissionTouched && permissionProfile ? permissionProfile : undefined);
    let hasPerConversationReasoningOverride = $state(false);
    let reasoningEffort = $state<V2ReasoningEffort>(
        initialExternalDefault?.reasoningEffort
            ? normalizeV2ReasoningEffort(initialExternalDefault.reasoningEffort)
            : initialWebPrefs.defaultReasoningEffort,
    );
    const availableReasoningEfforts = $derived.by((): V2ReasoningEffort[] => {
        const validEfforts = new Set<V2ReasoningEffort>(['none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max', 'ultra']);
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
        toolbarHasOverflowRight = el.scrollWidth - el.clientWidth - Math.abs(el.scrollLeft) > 4;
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
    let prompts = $state<V2PendingPrompt[]>([]);
    let permissionSubmitting = $state(false);
    let questionSubmitting = $state(false);
    let questionAnswerDraft = $state('');
    // Unsent replies belong to a single Hub request. Never mix them with a normal message draft.
    const suspendedAnswers = new Map<string, { requestId: string; answer: string }>();
    let legacyPromptRead: AbortController | undefined;

    function clearPendingInteractions() {
        legacyPromptRead?.abort();
        legacyPromptRead = undefined;
        prompts = [];
        permissionSubmitting = false;
        questionSubmitting = false;
        questionAnswerDraft = '';
    }
    function enqueuePermission(permission: V2PermissionPrompt) {
        prompts = enqueueByRequestId(prompts, { requestId: permission.requestId, permission });
    }
    function enqueueQuestion(question: V2UserQuestion) {
        prompts = enqueueByRequestId(prompts, { requestId: question.requestId, question });
    }
    function resolvePrompt(id: string) {
        if (prompts[0]?.requestId === id) questionAnswerDraft = '';
        prompts = dequeueByRequestId(prompts, id);
    }
    function restorePrompts(snapshot: Pick<V2ConversationRuntimeSnapshot, 'conversation_id' | 'pending_interactions'>) {
        const id = active?.conversationId;
        if (!id || !sameConversationId(snapshot.conversation_id, id)) return;
        const ordered = projectPendingInteractions(id, snapshot.pending_interactions);
        const saved = suspendedAnswers.get(id);
        suspendedAnswers.delete(id);
        if (ordered[0]?.requestId !== prompts[0]?.requestId) {
            questionAnswerDraft = saved && saved.requestId === ordered[0]?.question?.requestId ? saved.answer : '';
        }
        if (ordered.length === prompts.length && ordered.every((p, i) => prompts[i].requestId === p.requestId)) return;
        prompts = ordered;
    }
    function syncObservedPrompts(id: string, serial: number, observation: V2TurnObservation) {
        if (observation.pendingInteractions) {
            restorePrompts({ conversation_id: id, pending_interactions: observation.pendingInteractions });
            return;
        }
        // Older hosts only report the first request of each kind. When either changes, ask
        // the Hub for the actual order instead of placing permissions ahead of questions.
        if (legacyPromptRead || (Boolean(prompts.length) === Boolean(observation.needsResponse)
            && prompts.find(p => p.permission)?.requestId === observation.pendingPermission?.requestId
            && prompts.find(p => p.question)?.requestId === observation.pendingQuestion?.requestId)) return;
        const before = prompts;
        const read = legacyPromptRead = new AbortController();
        void getV2ConversationRuntimeSnapshot(id, read.signal).then(snapshot => {
            if (!read.signal.aborted && isCurrentConversation(id, serial) && prompts === before) restorePrompts(snapshot);
        }).catch(cause => {
            if (!read.signal.aborted && isCurrentConversation(id, serial)) reportChatError(cause);
        }).finally(() => { if (legacyPromptRead === read) legacyPromptRead = undefined; });
    }

    // Device requests are completed out of band. Retain their FIFO slot until
    // the Host confirms a different head, including after a reconnect.
    $effect(() => {
        const head = prompts[0], id = active?.conversationId, serial = generation;
        if (!id || !head || head.permission || head.question || $hostDisconnected) return;
        const controller = new AbortController();
        let timer: ReturnType<typeof setTimeout>;
        const check = async () => {
            try {
                const snap = await getV2ConversationRuntimeSnapshot(id, controller.signal);
                if (controller.signal.aborted || !isCurrentConversation(id, serial) || prompts[0] !== head) return;
                if (snap.pending_interactions[0]?.request_id !== head.requestId) {
                    restorePrompts(snap);
                    return;
                }
            } catch (cause) {
                if (controller.signal.aborted) return;
                reportChatError(cause);
            }
            timer = setTimeout(check, 1500);
        };
        timer = setTimeout(check, 500);
        return () => { clearTimeout(timer); controller.abort(); };
    });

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
    let expertDirectoryRequest = $state.raw<AbortController>();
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
    let toolsetsLoadFailed = $state(false);
    let toolsetsRequest = 0;
    let accessOpen = $state(false);
    let setsExpanded = $state(false);
    let accessButton = $state<HTMLButtonElement>();
    let accessPanel = $state<HTMLDivElement>();
    function permissionName(profile: V2PermissionProfile) {
        return t($locale, `securityPolicy.mode.${profile}`);
    }
    const accessLabel = $derived(
        permissionSaving ? t($locale, 'models.saving')
        : permissionProfile ? permissionName(permissionProfile)
        : t($locale, 'securityPolicy.mode.label')
    );
    let canonicalError = $state<CanonicalError | null>(null);
    let recoveringError = $state(false);
    let activeToolsetIds = $state<string[]>([]);
    const expertSetIds = $derived([...new Set(selectedExperts.flatMap(expert =>
        Array.isArray(expert.defaults?.toolsetIds) ? expert.defaults.toolsetIds.map(String) : []))]);
    const selectedSetNames = $derived(activeToolsetIds.map(id => {
        const set = availableToolsets.find(s => s.id === id);
        return set ? localizedChatToolset(set, 'name') : t($locale, 'customTools.unavailable');
    }));
    const toolsetMissing = $derived(toolsetsLoaded && activeToolsetIds.some(id => !availableToolsets.some(s => s.id === id)));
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
    let hostCatalog = $state.raw<{locale: string; items: readonly SlashCommandItem[]} | null>(null);
    const knownCommands = $derived(hostCatalog?.locale === $locale ? hostCatalog.items : bundledSlashCommands($locale));
    const slashCatalog = $derived(knownCommands.filter(item =>
        (!(streaming || cancelling || sending) || item.allowMidRun) && (active || !item.requiresActiveConversation)));
    let slashCommandResult = $state<{ title: string; output: string } | null>(null);
    let slashExecuting = $state(false);
    let goalInput = $state.raw<{ owner: string; text: string; consume: () => void } | null>(null);
    let slashPickerOpen = $state(false);
    let slashQuery = $state('');
    let slashHighlightIdx = $state(0);
    let slashPopupEl = $state<HTMLDivElement>();
    const filteredSlashCommands = $derived.by(() => {
        if (!slashPickerOpen) return [];
        const matches = filterSlashCommands(slashQuery, slashCatalog);
        // Text that is already there becomes the argument, so nothing gets lost.
        return writtenText ? matches.filter(item => item.acceptsArgument) : matches;
    });
    const commandDraft = $derived(splitComposerCommand(draft));
    /** The text in the composer, without a command in front of it. */
    const writtenText = $derived((commandDraft?.argument ?? draft).trim());
    const queueHasExtras = $derived(importingFiles || attachments.length > 0 || selectedExperts.length > 0);
    const queueHint = $derived.by(() => {
        if (commandDraft?.name === '/now' && !commandDraft.argument)
            return !hydratingControls && !queueBusy && !queuedMessages.length ? 'chatPage.queueEmpty' : null;
        return (streaming || cancelling) && queueHasExtras && (!commandDraft || commandDraft.name === '/now')
            ? 'chatPage.queueTextOnly' : null;
    });
    // Only redirect a new, plain Nola draft when Core has ruled out an automatic
    // route. A partial catalog alone cannot tell us whether this host can send.
    const setupBeforeFirstSend = $derived((!active || messages.length === 0) && !commandDraft && selectedExperts.length === 0
        && selectedExecutionBackend === 'nola' && !selectedModelId && !modelChoices.length
        && hostOnline && hostNeedsModel === true && modelCatalog === 'complete');

    $effect(() => {
        const currentLocale = $locale;
        // Local shells use the catalog bundled with this Core. A paired host
        // may be a different release. Only its own locale's response may win.
        if (!isRemoteHost) { hostCatalog = null; return; }
        const controller = new AbortController();
        void fetchCoreSlashCommands(currentLocale, false, controller.signal).then(items => {
            if (!controller.signal.aborted) {
                hostCatalog = { locale: currentLocale, items };
            }
        }).catch(() => { if (!controller.signal.aborted) hostCatalog = null; });
        return () => controller.abort();
    });
    const composerPlaceholder = $derived(
        t($locale, 'chatPage.placeholderHost', { host: active?.botName || (isRemoteHost && hostDisplayName) || 'Nola' }),
    );

    const activeWorkspaceFullPath = $derived(conversationWorkspacePath || hostWorkspacePath);
    const activeWorkspaceDisplay = $derived.by(() => {
        const path = activeWorkspaceFullPath;
        if (!path) return '';
        const normalized = path.replace(/[\\/]+$/, '');
        // The folder that Nola made for a Bot has a long id as its name.
        if (active?.botId && /[\\/]\.nola[\\/]bots[\\/]/.test(normalized)) return active.botName || 'Bot';
        const parts = normalized.split(/[\\/]/).filter(Boolean);
        return parts.length ? parts[parts.length - 1] : path;
    });

    async function refreshHostIdentity() {
        const request = ++hostRequest;
        try {
            const res = await api<Record<string, unknown> & { default_chat_model_resolution?: { status: string } }>('/api/agent/settings?view=models');
            if (request !== hostRequest) return;
            const status = res.default_chat_model_resolution?.status;
            hostNeedsModel = status ? status === 'no_automatic_candidate' : undefined;
            hostOnline = true;
            const identity = res.host_identity && typeof res.host_identity === 'object' ? (res.host_identity as Record<string, unknown>) : null;
            const name = (typeof identity?.display_name === 'string' && identity.display_name.trim()) || (typeof identity?.name === 'string' && identity.name.trim()) || '';
            if (name) hostDisplayName = name;
            if (typeof res.default_workspace_dir === 'string' && res.default_workspace_dir.trim()) hostWorkspacePath = res.default_workspace_dir.trim();
            if (typeof res.is_scratch_workspace === 'boolean') hostWorkspaceIsScratch = res.is_scratch_workspace;
            const rawProfile = res.permission_profile ?? res.permissionProfile;
            if (typeof rawProfile === 'string') {
                const normalized = parsePermissionProfile(rawProfile);
                defaultPermissionProfile = normalized;
                if (!active && !newChatPermissionTouched) permissionProfile = normalized;
            }
        } catch { if (request === hostRequest) hostOnline = false; }
    }

    let workspaceMetadataRequestId = 0;

    async function refreshHostWorkspaceMetadata(path?: string | null) {
        const requestId = ++workspaceMetadataRequestId;
        workspacePickerLoading = true; workspacePickerError = '';
        try {
            const listing = await listV2WorkspaceDirectories(path);
            if (requestId !== workspaceMetadataRequestId) return;
            workspaceListing = listing;
            if (!hostWorkspacePath && listing.defaultWorkspaceDir) {
                hostWorkspacePath = listing.defaultWorkspaceDir;
                hostWorkspaceIsScratch = listing.isScratchWorkspace;
            }
        } catch (err) {
            if (requestId === workspaceMetadataRequestId) workspacePickerError = formatDisplayError(errorMessage(err));
        } finally {
            if (requestId === workspaceMetadataRequestId) workspacePickerLoading = false;
        }
    }

    const openWorkspacePicker = () => { workspacePickerOpen = true; void refreshHostWorkspaceMetadata(activeWorkspaceFullPath || null); };
    const closeWorkspacePicker = () => { workspacePickerOpen = false; workspacePickerError = ''; };

    $effect(() => {
        const dlg = workspaceDialogEl;
        if (!dlg) return;
        if (workspacePickerOpen && !dlg.open) dlg.showModal();
        else if (!workspacePickerOpen && dlg.open) dlg.close();
    });

    async function selectConversationWorkspace(targetPath: string) {
        const targetConvId = active?.conversationId ?? null;
        if (!targetConvId) {
            conversationWorkspacePath = targetPath === 'default' ? '' : targetPath;
            hostWorkspaceIsScratch = targetPath === 'default' ? (workspaceListing?.isScratchWorkspace ?? hostWorkspaceIsScratch) : false;
            closeWorkspacePicker();
            return;
        }
        workspaceSaving = true; workspacePickerError = '';
        try {
            const updated = await updateV2ConversationWorkspace(targetConvId, targetPath);
            if (active?.conversationId === targetConvId) {
                conversationWorkspacePath = updated.workspaceRoot;
                active = { ...active, workspaceRoot: updated.workspaceRoot || undefined };
                hostWorkspaceIsScratch = updated.isScratchWorkspace;
                closeWorkspacePicker();
            }
            void conversationManager?.refresh();
        } catch (err) {
            if (active?.conversationId === targetConvId) workspacePickerError = formatDisplayError(errorMessage(err));
        } finally { workspaceSaving = false; }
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
        if (!expertPickerOpen) return [];
        const q = expertQuery.trim().toLowerCase();
        const selectedIds = new Set(selectedExperts.map(e => e.id));
        return availableExperts.filter(exp => {
            if (exp.enabled === false || selectedIds.has(exp.id)) return false;
            if (!q) return true;
            const display = expertDisplay(exp, $locale);
            return [exp.name, exp.id, exp.description, display.name, display.description].some(v => v?.toLowerCase().includes(q));
        });
    });

    const pendingPermission = $derived(prompts[0]?.permission ?? null);
    const pendingQuestion = $derived(prompts[0]?.question ?? null);
    let interactionCard = $state<HTMLDivElement>();
    let interactionVisible = $state(false);
    const interactionLabel = $derived(pendingQuestion ? t($locale, 'chatPage.stateWaitingInput')
        : pendingPermission ? t($locale, 'chatPermission.waiting') : '');
    const jumpLabel = $derived(!interactionVisible && interactionLabel ? interactionLabel : t($locale, 'chatPage.latest'));
    const showJump = $derived(!isPinnedToBottom && transcriptHasMoreBelow && messages.length > 0 && transcriptRevealed && !interactionVisible);
    let composerGapWidth = $state(0);
    let jumpWidth = $state(0);
    // Both placements use the same intrinsic size. Measure the localized
    // button itself so font changes and zoom cannot clip a docked label.
    const dockJump = $derived(!!interactionLabel && !unavailableConversationId
        && jumpWidth > 0 && jumpWidth <= composerGapWidth);
    $effect(() => {
        const card = interactionCard;
        interactionVisible = false;
        if (!card || !transcriptEl || typeof IntersectionObserver === 'undefined') return;
        const observer = new IntersectionObserver(entries => {
            // One call can bring several changes. The last one is how it is now.
            if (interactionCard === card) interactionVisible = entries.at(-1)?.isIntersecting ?? false;
        }, { root: transcriptEl, rootMargin: '0px 0px -48px' });
        observer.observe(card);
        return () => observer.disconnect();
    });

    const formattedError = $derived(error === staleQueueError ? t($locale, 'chatPage.queueChanged') : error ? formatDisplayError(error) : '');
    function findLastUserMessageIndex(): number {
        for (let i = messages.length - 1; i >= 0; i--) {
            if (messages[i].role === 'user') return i;
        }
        return -1;
    }
    const needsNewChat = $derived(canonicalError?.code === 'corrupted_session_state');
    // Dismissing the strip doesn't make an unreadable conversation writable.
    const failedContext = $derived(runtimeSnapshot?.conversation_id === active?.conversationId
        && runtimeSnapshot?.phase === 'failed' ? runtimeSnapshot.last_error_detail : null);
    const unreadableSession = $derived(needsNewChat ? canonicalError
        : failedContext?.code === 'corrupted_session_state' ? failedContext : null);
    const canRetryError = $derived(
        Boolean(error) && !unreadableSession && error !== staleQueueError && !streaming && !sending && (lastFailedPrompt?.retryDraft
            ? withQuote((draft.startsWith('//') ? draft.slice(1) : draft).trim(), quotedMessage) === lastFailedPrompt.text
            : lastFailedPrompt !== null || (runtimeSnapshot?.phase === 'failed'
                && runtimeSnapshot.last_error === error && findLastUserMessageIndex() >= 0)),
    );

    let contentTabs = $state<ConversationContentTabs>(emptyContentTabs());
    const tabViewports = new Map<string, { top: number }>();
    const selectedContentTab = $derived(contentTabs.items.find(item => item.key === contentTabs.selected));
    const managementContentSelected = $derived(selectedContentTab?.kind === 'page');
    const externalTerminalVisible = $derived(externalTerminalOpen && !!active && selectedExecutionBackend !== 'nola' && !managementContentSelected);
    const isConversationTabActive = $derived(contentTabs.selected === conversationTabKey);
    $effect(() => {
        const visible = isConversationTabActive;
        untrack(() => {
            if (!visible) {
                sideQuestion = null;
                if (handoff.owned || handoff.transferring) flushAllDraftSyncTimers();
            } else if (pendingChatSources) {
                void loadChatSources();
            }
            handoff.show(visible);
        });
    });
    // The chat takes no input until its owner is known, which is checked again
    // each time it comes back into view.
    $effect(() => {
        const run = runInChat;
        if (!run || !isConversationTabActive || handoff.checking) return;
        untrack(() => { runInChat = undefined; if (!shielded) void tick().then(run); });
    });
    const activeTabTitle = $derived(displayConversationTitle(active?.title, t($locale, 'shell.conversations.new')));
    const ownerKey = $derived(active?.conversationId ?? 'workspace');

    function currentDraftKey(conv: ChatConversation | null = active): string {
        return conv?.conversationId ?? NEW_DRAFT_KEY;
    }

    const newDraft = new AnonymousDraft('nola:pending-draft:' + NEW_DRAFT_KEY);
    const draftSyncTimers = new Map<string, { timer: ReturnType<typeof setTimeout>; flush: (keepalive?: boolean) => void }>();
    let newDraftTimer: { timer: ReturnType<typeof setTimeout>; flush: () => void } | null = null;
    const dirtyDrafts = new Set<string>();
    const draftWrites = new Map<string, Promise<void>>();
    const draftSyncedMetaSigs = new Map<string, { attSig: string; expSig: string }>();
    const draftWriteControllers = new Map<string, AbortController>();

    const cancelNewDraftTimer = () => { if (newDraftTimer) { clearTimeout(newDraftTimer.timer); newDraftTimer = null; } };
    const cancelDraftSyncTimer = (key: string) => {
        const pending = draftSyncTimers.get(key);
        if (pending) { clearTimeout(pending.timer); draftSyncTimers.delete(key); }
    };
    function cancelDraftWrites(key: string) {
        if (key === NEW_DRAFT_KEY) { cancelNewDraftTimer(); return; }
        cancelDraftSyncTimer(key);
        draftWriteControllers.get(key)?.abort();
        draftWriteControllers.delete(key);
        draftWrites.delete(key);
    }

    function flushAllDraftSyncTimers(keepalive = false) {
        if (newDraftTimer) { const p = newDraftTimer; clearTimeout(p.timer); newDraftTimer = null; p.flush(); }
        for (const [key, pending] of draftSyncTimers.entries()) {
            clearTimeout(pending.timer); draftSyncTimers.delete(key); pending.flush(keepalive);
        }
    }

    const draftExperts = (experts: V2Expert[]) => experts.map(({ id, name, revision }) => ({ id, name, revision }));

    function persistDraftToRuntime(key: string, text: string, immediate = false) {
        if (!key || (active?.conversationId === key && shielded)) return;
        const staged = conversationDrafts.get(key);
        const draft_attachments = [...(staged?.attachments ?? [])];
        const draft_experts = draftExperts(staged?.experts ?? []);
        const updatedAtMs = Date.now();
        if (staged) staged.updatedAtMs = updatedAtMs;

        if (key === NEW_DRAFT_KEY) {
            cancelNewDraftTimer();
            const flushStage = () => {
                if (!newDraft.write({ text, attachments: draft_attachments, experts: draft_experts, updatedAtMs })) {
                    if (currentDraftKey() === key) error = t($locale, 'chatDraft.storageFull');
                    else pushToast(t($locale, 'chatDraft.storageFull'), 'error');
                }
            };
            if (immediate) flushStage();
            else newDraftTimer = { timer: setTimeout(() => { newDraftTimer = null; flushStage(); }, 200), flush: flushStage };
            return;
        }

        dirtyDrafts.add(key);
        cancelDraftSyncTimer(key);
        const boundLease = handoff.draftScope(key);
        const push = (keepalive = false) => {
            let controller = draftWriteControllers.get(key);
            if (!controller || controller.signal.aborted) {
                controller = new AbortController();
                draftWriteControllers.set(key, controller);
            }
            const { signal } = controller;
            const save = async () => {
                const handoffKey = boundLease();
                if (signal.aborted || handoffKey === null) return;
                try {
                    // Each import gets a fresh object, including replacements
                    // with the same name and byte count as the previous file.
                    const attSig = draft_attachments.map(stagedAttachmentKey).join(',');
                    const expSig = JSON.stringify(draft_experts);
                    const prevMeta = draftSyncedMetaSigs.get(key);
                    const patch: { draft_text: string; draft_attachments?: V2Attachment[]; draft_experts?: V2Expert[] } = { draft_text: text };
                    if (!prevMeta || prevMeta.attSig !== attSig) patch.draft_attachments = draft_attachments;
                    if (!prevMeta || prevMeta.expSig !== expSig) patch.draft_experts = draft_experts;
                    await saveV2ConversationDraft(key, patch, signal, keepalive, handoffKey);
                    if (signal.aborted) return;
                    draftSyncedMetaSigs.set(key, { attSig, expSig });
                    const entry = conversationDrafts.get(key);
                    if (entry === staged) dirtyDrafts.delete(key);
                } catch (cause) {
                    if (!signal.aborted && !isAbortError(cause) && !(cause instanceof HostTransportError)
                        && currentDraftKey() === key) reportChatError(cause);
                }
            };
            const previous = draftWrites.get(key);
            const write = previous ? previous.then(save) : save();
            draftWrites.set(key, write);
            void write.finally(() => {
                if (draftWrites.get(key) === write) {
                    draftWrites.delete(key);
                    if (draftWriteControllers.get(key) === controller) draftWriteControllers.delete(key);
                }
            });
        };
        if (immediate) push();
        else draftSyncTimers.set(key, { timer: setTimeout(() => { draftSyncTimers.delete(key); push(); }, 350), flush: push });
    }

    function saveDraftForKey(key: string, text = draft, nextAttachments = attachments, nextExperts = selectedExperts, immediateSync = false) {
        if (key === active?.conversationId && (shielded || splitComposerCommand(text)?.name === '/btw')) return;
        interruptedDrafts.delete(key);
        conversationDrafts.set(key, text || nextAttachments.length || nextExperts.length
            ? { text, attachments: [...nextAttachments], experts: [...nextExperts] }
            : { text: '', attachments: [], experts: [] });
        persistDraftToRuntime(key, text, immediateSync);
    }

    async function restoreDraftForKey(key: string) {
        let saved = conversationDrafts.get(key);
        if (!saved && key === NEW_DRAFT_KEY) {
            const serial = generation, wasLoading = loading;
            // A previous conversation must not remain in the anonymous composer
            // while its files are being restored.
            draft = '';
            attachments = [];
            selectedExperts = [];
            loading = true;
            const restored = await newDraft.read().catch(() => undefined);
            if (serial !== generation || currentDraftKey() !== key) return;
            loading = wasLoading;
            if (conversationDrafts.has(key)) return;
            if (restored === undefined) error = t($locale, 'chatDraft.storageFull');
            else if (restored?.missing) error = t($locale, 'chatTextAttachment.invalidFile');
            saved = restored ?? undefined;
            if (saved) conversationDrafts.set(key, saved);
        }
        draft = saved?.text ?? '';
        attachments = saved ? [...saved.attachments] : [];
        selectedExperts = saved ? [...saved.experts] : [];
    }

    function restoreRuntimeDraft(key: string, control: V2ConversationRuntimeSnapshot['control']) {
        draft = control.draft_text;
        attachments = [...control.draft_attachments];
        selectedExperts = [...(control.draft_experts ?? [])];
        // Core already owns these files. A text-only edit after a reload must
        // not upload them again, especially in a pagehide keepalive request.
        draftSyncedMetaSigs.set(key, {
            attSig: attachments.map(stagedAttachmentKey).join(','),
            expSig: JSON.stringify(draftExperts(selectedExperts)),
        });
        conversationDrafts.set(key, { text: draft, attachments, experts: selectedExperts, updatedAtMs: control.updated_at_ms ?? 0 });
    }

    async function renameConversation(id: string, nextTitle: string, expectedRevision: number) {
        if (active?.conversationId !== id || !conversationManager) return 'chatConversations.writeFailed';
        const serial = generation;
        const failure = await conversationManager.renameConversation(active, nextTitle, expectedRevision);
        if (failure && serial === generation && active?.conversationId === id) pushToast(t($locale, failure), 'error');
        return failure;
    }

    const supportsFieldSizing = typeof CSS !== 'undefined' && typeof CSS.supports === 'function' && CSS.supports('field-sizing', 'content');
    let lastComposerHeight = 0, lastComposerLineCount = 1, lastComposerLenBucket = 0, composerResizeRaf = 0;
    $effect(() => {
        if (supportsFieldSizing) return;
        const value = draft, el = composerEl;
        if (!el) return;
        const minHeight = composerHeightFor(0);
        const lineCount = value ? value.split('\n').length : 1;
        const lenBucket = Math.floor(value.length / 28);
        if (lineCount === 1 && value.length < 40 && lastComposerLineCount === 1 && lastComposerHeight === minHeight) {
            lastComposerLenBucket = lenBucket; return;
        }
        if (lineCount === lastComposerLineCount && lenBucket === lastComposerLenBucket && lastComposerHeight > 0 && value.length > 0) return;
        lastComposerLineCount = lineCount; lastComposerLenBucket = lenBucket;
        if (composerResizeRaf) cancelAnimationFrame(composerResizeRaf);
        composerResizeRaf = requestAnimationFrame(() => {
            composerResizeRaf = 0;
            if (!el.isConnected) return;
            el.style.height = 'auto';
            const nextHeight = composerHeightFor(el.scrollHeight);
            el.style.height = `${nextHeight}px`;
            lastComposerHeight = nextHeight;
        });
        return () => { if (composerResizeRaf) { cancelAnimationFrame(composerResizeRaf); composerResizeRaf = 0; } };
    });

    function handleDraftInput(event: Event & { currentTarget: HTMLTextAreaElement }) {
        if (shielded) return;
        draft = event.currentTarget.value;
        // Do not autosave a side question or its command prefix over a main
        // draft. The last ordinary draft remains in the existing Core store.
        if (!active || !draft || !'/btw'.startsWith(draft.toLowerCase())) saveDraftForKey(currentDraftKey());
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
        url.searchParams.delete('handoff');
        if (conversationId) url.searchParams.set('conversation', conversationId);
        else url.searchParams.delete('conversation');
        if (contentPath !== undefined) {
            if (contentPath) url.searchParams.set('content', contentPath);
            else url.searchParams.delete('content');
        }
        window.history.replaceState(window.history.state, '', url);
        noteShownPage();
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
    let settlesUntil = 0;
    let lastObservedScrollHeight = 0;
    let lastObservedClientHeight = 0;
    let lastObservedClientWidth = 0;

    /** Whether the reader moved the view up. When the view gets another size, as with a turned
        phone or its keyboard, the browser moves it. */
    function readerScrolledUp(viewport: HTMLElement, top: number, scrollHeight: number, clientHeight: number) {
        if (viewport.clientWidth !== lastObservedClientWidth || Math.abs(clientHeight - lastObservedClientHeight) > 0.5) return false;
        const shrink = Math.max(0, lastObservedScrollHeight - scrollHeight);
        return top < lastScrollTop - shrink - 2 && scrollHeight - clientHeight - top > 8;
    }

    function recordViewportMetrics(top: number, scrollHeight: number, clientHeight: number) {
        transcriptHasMoreBelow = scrollHeight - top - clientHeight > 8;
        lastScrollTop = top;
        lastObservedScrollHeight = scrollHeight;
        lastObservedClientHeight = clientHeight;
        lastObservedClientWidth = transcriptEl?.clientWidth ?? 0;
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

    const replyHolds = createReplyHold();
    /** The reply that stays at its beginning. The view stops once it is there. */
    let heldReply: HTMLElement | null = null;

    /** Where a pinned view stops: at the question that needs an answer, at a held reply, or nowhere. */
    function readingStop(viewport: HTMLElement, clientHeight: number): number | null {
        const reply = viewport.querySelector<HTMLElement>('.messages-list > .message.assistant:last-child');
        if (heldReply && heldReply !== reply) heldReply = null;
        const now = performance.now();
        // A saved reply also grows while the chat opens, by its pictures and interfaces. That is not a new reply.
        if (reply && (streaming || now < settlesUntil)
            && replyHolds(reply, !!messages.at(-1)?.content, reply.getBoundingClientRect().height, clientHeight, now)) heldReply = reply;
        const card = interactionLabel ? interactionCard : null;
        const row = card ?? (heldReply?.isConnected ? heldReply : null);
        if (!row) return null;
        // A question shows together with its actions. A long one shows its heading.
        const margin = card ? 10 : Math.min(140, clientHeight * (1 - replyMotion.holdToFraction));
        return Math.max(0, viewport.scrollTop + row.getBoundingClientRect().top - viewport.getBoundingClientRect().top - margin);
    }

    // Both delayed content (images, code, tools) and the composer can resize
    // after the final stream event. Only follow while the reader is at the end.
    function observeTranscriptLayout(list: HTMLDivElement) {
        const viewport = list.parentElement;
        if (!viewport || typeof ResizeObserver === 'undefined') return;
        syncViewportMetrics(viewport);
        let resizeRafId = 0;
        const observer = new ResizeObserver(() => {
            if (viewport !== transcriptEl || !list.isConnected) return;
            if (isPinnedToBottom) {
                // Content that got shorter moves the view up by itself. Note it now, before new
                // text hides the difference and it looks like the reader scrolled.
                const { scrollTop, scrollHeight, clientHeight } = viewport;
                if (scrollTop < lastScrollTop && scrollHeight - clientHeight - scrollTop <= 1) {
                    recordViewportMetrics(scrollTop, scrollHeight, clientHeight);
                }
                // A Markdown reflow and a stream update can land in the same
                // frame. Both must move the viewport through the same writer.
                void scrollToBottom();
                return;
            }
            if (!historyAnchor) {
                transcriptHasMoreBelow = viewport.scrollHeight - viewport.scrollTop - viewport.clientHeight > 8;
                return;
            }
            if (resizeRafId) return;
            resizeRafId = requestAnimationFrame(() => {
                resizeRafId = 0;
                if (viewport !== transcriptEl || !list.isConnected || isPinnedToBottom) return;
                if (historyAnchor && Math.abs(viewport.scrollTop - historyAnchor.scrollTop) <= 1) {
                    restoreHistoryAnchor(viewport);
                } else {
                    syncViewportMetrics(viewport);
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
    let interfaceHeld = false;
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
        heldReply = null;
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
        // An interface that is used at the very end is no wish to follow. Moving down to the end is one.
        if (distanceFromBottom <= 8 && !(interfaceHeld && top <= lastScrollTop + 1)) {
            isPinnedToBottom = true;
            interfaceHeld = false;
        } else if (isPinnedToBottom) {
            // Explicit upward user scroll (scrollbar thumb drag, PageUp/ArrowUp) must disengage
            // follow immediately even if document height grew or shrank slightly on the same frame.
            if (readerScrolledUp(transcriptEl, top, scrollHeight, clientHeight)) {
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

    function markUserScrolling() {
        scrollingUntil = performance.now() + 140;
    }

    function handleTranscriptScroll() { if (!scrollMetricsRafId) scrollMetricsRafId = requestAnimationFrame(processTranscriptScroll); }
    function handleTranscriptWheel(event: WheelEvent) {
        historyAnchor = null;
        if (streaming) markUserScrolling();
        if (event.deltaY < 0 && lastScrollTop > 0) disengageFollowForUserScroll();
    }
    function handleTranscriptTouchStart(event: TouchEvent) { historyAnchor = null; lastTouchY = event.touches[0]?.clientY ?? null; }
    function handleTranscriptTouchMove(event: TouchEvent) {
        const y = event.touches[0]?.clientY;
        if (y === undefined) return;
        if (streaming) markUserScrolling();
        if (lastTouchY !== null && y > lastTouchY + 2 && lastScrollTop > 0) disengageFollowForUserScroll();
        lastTouchY = y;
    }

    /** Someone who uses an interface in the reply keeps it in place. The text below goes on without moving it. */
    function handleInterfaceUse(event: Event) {
        if (!streaming || !isPinnedToBottom || !(event.target as Element).closest?.('.ui-surfaces')) return;
        disengageFollowForUserScroll();
        interfaceHeld = true;
    }

    function transcriptScrollListeners(node: HTMLElement) {
        const listeners: Array<[keyof HTMLElementEventMap, EventListener]> = [
            ['scroll', handleTranscriptScroll], ['wheel', handleTranscriptWheel as EventListener],
            ['touchstart', handleTranscriptTouchStart as EventListener], ['touchmove', handleTranscriptTouchMove as EventListener],
            ['focusin', handleInterfaceUse], ['click', handleInterfaceUse], ['input', handleInterfaceUse],
        ];
        for (const [ev, fn] of listeners) node.addEventListener(ev, fn, { passive: true });
        return {
            destroy() {
                for (const [ev, fn] of listeners) node.removeEventListener(ev, fn);
                if (scrollMetricsRafId) { cancelAnimationFrame(scrollMetricsRafId); scrollMetricsRafId = 0; }
            },
        };
    }

    async function scrollToBottom(force = false) {
        if (!force && !isPinnedToBottom) return;
        if (force) {
            cancelPendingScroll(); historyAnchor = null; heldReply = null; interfaceHeld = false; isPinnedToBottom = true; pendingForceScroll = true;
            followLockUntil = performance.now() + 350;
            const owner = generation;
            await tick();
            if (owner !== generation || !pendingForceScroll) return;
            pendingForceScroll = false;
            if (transcriptEl) {
                const { scrollHeight, clientHeight } = transcriptEl;
                setProgrammaticScrollTop(transcriptEl, Math.max(0, scrollHeight - clientHeight), scrollHeight, clientHeight);
            }
            return;
        }
        if (!scrollRafId) {
            const start = document.timeline.currentTime;
            scrollRafId = requestAnimationFrame(now => followLatestFrame(now, typeof start === 'number' ? start : now));
        }
    }

    /** Sources and actions appear below a finished reply. The view moves to them as smoothly as before. */
    function settleAtEnd() {
        if (!isPinnedToBottom) return;
        const now = performance.now();
        followLockUntil = Math.max(followLockUntil, now + 260);
        settlesUntil = now + 500;
        void scrollToBottom(false);
    }

    function followLatestFrame(now: number, previous: number) {
        scrollRafId = 0;
        const viewport = transcriptEl;
        if (!isPinnedToBottom || !viewport || !viewport.isConnected) return;
        const { scrollHeight, clientHeight, scrollTop } = viewport;
        // An answered card is about to give its room back. The end is where it will be then.
        const folding = viewport.querySelector<HTMLElement>('.pending-slot[inert]')?.offsetHeight ?? 0;
        const bottom = Math.max(0, scrollHeight - clientHeight - folding);
        // A scrollbar drag can arrive before the scheduled scroll event.
        // Never write over that movement, even if another line just appeared or shrank.
        if (!pendingForceScroll && readerScrolledUp(viewport, scrollTop, scrollHeight, clientHeight)) {
            disengageFollowForUserScroll();
            recordViewportMetrics(scrollTop, scrollHeight, clientHeight);
            return;
        }
        const stop = readingStop(viewport, clientHeight);
        const stops = stop !== null && bottom > stop + 4;
        const target = stops ? stop : bottom, gap = target - scrollTop;
        if (folding && gap <= 0) {
            recordViewportMetrics(scrollTop, scrollHeight, clientHeight);
            return;
        }
        // Follow a moving endpoint instead of restarting a smooth scroll on
        // every token. Settle about 98% in one handoff, independent of Hz.
        // The queue folds away just as its next message arrives, so between two
        // replies a changing height is no reason to jump.
        const glide = (now < settlesUntil || (streaming && clientHeight === lastObservedClientHeight))
            && transcriptRevealed && !pendingForceScroll && gap > 2 && gap < clientHeight;
        pendingForceScroll = false;
        if (glide) {
            // A late frame moves the text no further than two frames would. It catches up over the next ones.
            const elapsed = Math.min(Math.max(0, now - previous), replyMotion.stepMs);
            const fraction = -Math.expm1(-4 * elapsed / replyMotion.handoffMs);
            const next = scrollTop + Math.max(1, gap * fraction);
            setProgrammaticScrollTop(viewport, next, scrollHeight, clientHeight);
            scrollRafId = requestAnimationFrame(time => followLatestFrame(time, now));
            return;
        }
        if (stops) {
            // Never move back to a place the reader has already passed.
            if (gap > 0.5) setProgrammaticScrollTop(viewport, target, scrollHeight, clientHeight);
            else recordViewportMetrics(scrollTop, scrollHeight, clientHeight);
            followLockUntil = 0;
            heldReply = null;
            isPinnedToBottom = false;
        } else if (Math.abs(gap) > 0.5) {
            setProgrammaticScrollTop(viewport, target, scrollHeight, clientHeight);
        } else {
            recordViewportMetrics(scrollTop, scrollHeight, clientHeight);
        }
    }

    function jumpToLatestFromButton() {
        if (interactionCard && !interactionVisible) {
            interactionCard.focus({ preventScroll: true });
            interactionCard.scrollIntoView({ block: 'start' });
            return;
        }
        void scrollToBottom(true);
        // The button goes away. A touch screen would open its keyboard here.
        if (!window.matchMedia('(pointer: coarse)').matches) composerEl?.focus({ preventScroll: true });
    }

    /** Stop observing without accidentally cancelling the Host run. */
    function detachStream() {
        scrollingUntil = 0;
        if (streamController && !legacyTurnReaders.has(streamController)) streamController.abort();
        streamController = null;
        clearPendingInteractions();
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
        canonicalError = null;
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
                    if (serial === generation) reportChatError(cause);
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
            if (serial === generation) {
                reportChatError(cause);
                setStatusNotice('');
            }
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
        const request = ++modelRequest;
        void getV2ExecutionBackendsUsage()
            .then(list => { if (request === modelRequest) externalBackends = list; })
            .catch(() => {});
        try {
            const { choices: list, off, complete } = await loadV2ModelChoices();
            if (request !== modelRequest) return;
            modelCatalog = complete ? 'complete' : 'partial';
            if (!complete && !list.length) return;
            modelChoices = list;
            offModels = off;
            if (!active && !list.some(model => model.id === selectedModelId)) {
                selectedModelId = fallbackModelId(list);
            }
            if (list.length > 0) {
                needsModelConfig = false;
            }
        } catch {
            if (request === modelRequest) modelCatalog = 'partial';
        }
    }

    const activeBot = $derived<V2BotChoice | null>(active?.botId ? {
        id: active.botId, name: active.botName || 'Bot', avatarColor: active.botAvatarColor, avatarImage: active.botAvatarImage,
        description: botChoices.find(bot => bot.id === active?.botId)?.description,
    } : null);
    let botRequest = 0;
    async function refreshBotChoices() {
        const request = ++botRequest;
        const bots = await listV2BotChoices().catch(() => undefined);
        if (bots && request === botRequest) botChoices = bots;
    }

    async function ensureExpertsLoaded(forceRefresh = false) {
        if (!forceRefresh && (expertDirectoryRequest || expertsLoaded)) return;
        expertDirectoryRequest?.abort();
        expertDirectoryRequest = new AbortController();
        const { signal } = expertDirectoryRequest;
        expertDirectoryFailed = false;
        try {
            const dir = await fetchV2AgentRoomsDirectory(signal);
            if (signal.aborted) return;
            hostId = dir.hostId;
            availableExperts = dir.experts;
            availableRooms = dir.rooms;
            if (active) {
                attachedRoom = dir.rooms.find(r => r.sessionId === active?.conversationId) ?? attachedRoom;
            }
            expertsLoaded = true;
        } catch {
            if (signal.aborted) return;
            availableExperts = [];
            expertsLoaded = false;
            expertDirectoryFailed = true;
        } finally {
            if (!signal.aborted) expertDirectoryRequest = undefined;
        }
    }

    /** Core owns the colours, so a changed one also reaches the replies above. */
    const expertColor = (id?: string, name?: string) =>
        availableExperts.find(expert => id ? expert.id === id : expert.name === name)?.color;
    const showsExperts = $derived(messages.some(msg => msg.expertId || msg.expertReplies?.length));
    $effect(() => { if (isConversationTabActive && showsExperts) untrack(() => void ensureExpertsLoaded()); });

    async function handlePlanDecision(action: 'approve' | 'reject' | 'clear') {
        if (!active || planBusy) return;
        const convId = active.conversationId;
        planBusy = true;
        error = '';
        canonicalError = null;
        try {
            const updated = await updateV2ConversationPlan(convId, {
                action,
                ...(action === 'clear' ? { enabled: false } : {}),
            });
            if (active?.conversationId === convId) {
                conversationPlan = updated;
            }
            if (action === 'approve' && active?.conversationId === convId && !streaming && !sending) {
                const proceedText = t($locale, 'chatPage.planApprovedProceed');
                draft = proceedText;
                await tick();
                void send();
            }
        } catch (cause) {
            if (active?.conversationId === convId) reportChatError(cause);
        } finally {
            planBusy = false;
        }
    }

    async function handleCompactAndRetry() {
        if (!active || recoveringError) return;
        const convId = active.conversationId;
        const serial = generation;
        recoveringError = true;
        try {
            await compactV2Conversation(convId);
            if (!isCurrentConversation(convId, serial)) return;
            error = '';
            canonicalError = null;
            await retryFailedTurn();
        } catch (cause) {
            if (isCurrentConversation(convId, serial)) reportChatError(cause);
        } finally {
            if (serial === generation) recoveringError = false;
        }
    }

    function upsertUiSurface(list: UiSnapshot[] | undefined, surface: UiSnapshot): UiSnapshot[] {
        const existing = list ?? [];
        const nextKey = uiIdentityKey(surface.identity);
        const idx = existing.findIndex(s => uiIdentityKey(s.identity) === nextKey);
        // The answer to a click and the arriving reply can cross. The newer state stays.
        if (idx >= 0 && existing[idx].revision > surface.revision) return existing;
        return idx >= 0
            ? existing.map((s, i) => (i === idx ? { ...surface, place: surface.place ?? s.place } : s))
            : [...existing, surface];
    }

    /** Another chat needs the person while the list is out of sight. */
    const waitingElsewhere = $derived(Object.entries($liveChats).find(([id, chat]) => chat.waiting && id !== active?.conversationId)?.[1].text ?? '');
    const withWaiting = (label: string) => waitingElsewhere ? `${label} · ${waitingElsewhere}` : label;

    function interruptedReply(msg: V2Message): V2Message {
        // Until canonical history supplies the outcome, keep all partial text
        // visible. Page errors (draft, queue, etc.) never change another reply.
        const partial = settleInterruptedToolCalls(msg);
        if (!partial.replyProgress?.text_before_tools_utf16 || partial.outcome || partial.seq !== undefined) return partial;
        return { ...partial, replyProgress: undefined };
    }

    function createLiveTurnStreamCallbacks(options: {
        convId: string; messageId: string; serial: number;
        breakTextAfterTool?: boolean; scrollOnToolAndInteraction?: boolean;
    }) {
        const { convId, messageId, serial, breakTextAfterTool = false, scrollOnToolAndInteraction = false } = options;
        let cachedTargetIdx = -1;
        const resolveTargetIndex = () => {
            if (cachedTargetIdx >= 0 && cachedTargetIdx < messages.length && messages[cachedTargetIdx]?.id === messageId) return cachedTargetIdx;
            return (cachedTargetIdx = messages.findIndex(m => m.id === messageId));
        };
        const resolveTarget = () => { const idx = resolveTargetIndex(); return idx >= 0 ? messages[idx] : undefined; };
        const updateMessage = (fn: (m: V2Message) => V2Message) => { const idx = resolveTargetIndex(); if (idx >= 0) messages[idx] = fn(messages[idx]); };
        // The stream already supplies ordered deltas and tool boundaries.
        // Track offsets against exactly the UTF-16 strings being rendered.
        let committedTextLen = 0, committedReasoningLen = 0, lastTextStart = 0;
        const progress = (start: number | null) => ({ active_reasoning_start_utf16: start, text_before_tools_utf16: committedTextLen, last_text_start_utf16: lastTextStart });
        let needsTextBreakAfterTool = false;
        const frames = createAdaptiveStreamPacer((textChunk, reasoningChunk) => {
            if (serial !== generation || (!textChunk && !reasoningChunk)) return;
            const target = resolveTarget();
            if (!target) return;
            if (target.retrying) target.retrying = undefined;
            const beginsAnswer = !!textChunk.trim();
            if (textChunk) {
                let prefix = '';
                if (breakTextAfterTool && needsTextBreakAfterTool) {
                    needsTextBreakAfterTool = false;
                    if (target.content.trim().length > 0 && !target.content.endsWith('\n\n') && !textChunk.startsWith('\n')) {
                        prefix = target.content.endsWith('\n') ? '\n' : '\n\n';
                    }
                }
                target.content += prefix + textChunk;
                if (beginsAnswer && target.replyProgress?.active_reasoning_start_utf16 != null) target.replyProgress = progress(null);
            }
            if (reasoningChunk) {
                if (!beginsAnswer && target.replyProgress?.active_reasoning_start_utf16 == null && reasoningChunk.trim()) {
                    target.replyProgress = progress(target.reasoning?.length ?? 0);
                }
                target.reasoning = (target.reasoning ?? '') + reasoningChunk;
            }
            if (typeof ResizeObserver === 'undefined') void scrollToBottom();
        });
        const flushDeltas = frames.flush;

        const appendDelta = (kind: 'text' | 'reasoning', delta: string) => {
            if (serial !== generation || !delta) return;
            frames.push(kind, delta, Math.min(scrollBatchMs, scrollingUntil - performance.now()));
        };
        const syncCommittedLens = () => {
            const t = resolveTarget();
            if (t?.content.slice(committedTextLen).trim()) lastTextStart = committedTextLen;
            committedTextLen = t?.content.length ?? committedTextLen;
            committedReasoningLen = (t?.reasoning ?? '').length;
        };

        const callbacks: Pick<
            V2StreamCallbacks,
            | 'onStreamReset' | 'onTextDelta' | 'onReasoningDelta' | 'onToolStarted' | 'onToolFinished'
            | 'onUiSurface' | 'onPermissionRequested' | 'onPermissionResolved' | 'onUserQuestion'
            | 'onUserQuestionResolved' | 'onDeviceToolRequest' | 'onStatusNotice' | 'onCompacted' | 'onExpertReply'
        > = {
            onStreamReset: () => {
                if (serial !== generation) return;
                frames.cancel();
                needsTextBreakAfterTool = breakTextAfterTool && committedTextLen > 0;
                updateMessage(m => ({ ...m, content: m.content.slice(0, committedTextLen), reasoning: (m.reasoning ?? '').slice(0, committedReasoningLen), replyProgress: progress(null) }));
            },
            onTextDelta: delta => appendDelta('text', delta),
            onReasoningDelta: delta => appendDelta('reasoning', delta),
            onToolStarted: call => {
                if (serial !== generation) return;
                flushDeltas(); syncCommittedLens();
                if (breakTextAfterTool) needsTextBreakAfterTool = true;
                updateMessage(m => ({ ...m, retrying: undefined, replyProgress: progress(null), toolCalls: mergeV2ToolCall(m.toolCalls ?? [], { ...call, textEnd: committedTextLen, reasoningEnd: committedReasoningLen }) }));
                if (scrollOnToolAndInteraction) void scrollToBottom(false);
            },
            onToolFinished: call => {
                if (serial !== generation) return;
                flushDeltas(); syncCommittedLens();
                updateMessage(m => ({ ...m, retrying: undefined, replyProgress: progress(null), toolCalls: mergeV2ToolCall(m.toolCalls ?? [], { ...call, textEnd: committedTextLen, reasoningEnd: committedReasoningLen }) }));
                if (call.status === 'completed' && call.name === 'propose_agent_plan') {
                    void getV2ConversationPlan(convId).then(plan => { if (isCurrentConversation(convId, serial)) conversationPlan = plan; }).catch(() => {});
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
                enqueuePermission(prompt);
                if (scrollOnToolAndInteraction) void scrollToBottom(false);
            },
            onPermissionResolved: requestId => { if (serial === generation) resolvePrompt(requestId); },
            onUserQuestion: question => {
                if (serial !== generation) return;
                flushDeltas(); enqueueQuestion(question);
                if (scrollOnToolAndInteraction) void scrollToBottom(false);
            },
            onUserQuestionResolved: requestId => {
                if (serial !== generation) return;
                resolvePrompt(requestId);
            },
            onDeviceToolRequest: request => {
                if (serial !== generation) return;
                flushDeltas();
                prompts = enqueueByRequestId(prompts, { requestId: request.requestId });
                // A device request ID owns a FIFO prompt. The corresponding
                // tool row is already identified by Core's distinct call ID.
                if (scrollOnToolAndInteraction) void scrollToBottom(false);
            },
            onStatusNotice: notice => { if (serial === generation) { flushDeltas(); updateMessage(m => ({ ...m, retrying: notice.message })); } },
            onCompacted: (summary, before, after) => {
                if (serial !== generation) return;
                // Compaction is a runtime notice, never a tool call. Keep the
                // same caption slot and the reader's current scroll position.
                updateMessage(m => ({ ...m, compaction: { summary, before, after } }));
            },
            onExpertReply: reply => {
                if (serial !== generation) return;
                flushDeltas();
                updateMessage(m => ({ ...m, expertReplies: [...(m.expertReplies ?? []), reply] }));
                void scrollToBottom(false);
            },
        };

        return {
            callbacks, updateMessage, flushDeltas,
            finishDeltas(finalText?: string, replyProgress?: V2Message['replyProgress']) {
                flushDeltas();
                // A terminal event can precede the canonical history read on
                // reconnect. Do not leave its last reasoning fragment live.
                const target = resolveTarget();
                if (!target) return;
                // The host's offsets refer to its final text, never to a local
                // rendering that added paragraph breaks between tool steps.
                if (replyProgress && finalText) {
                    target.content = finalText;
                    target.replyProgress = replyProgress;
                    return;
                }
                if (target.reasoning && target.replyProgress?.active_reasoning_start_utf16 !== null) {
                    target.replyProgress = progress(null);
                }
                if (!finalText) return;
                if (!target.content) target.content = finalText;
                else if (needsTextBreakAfterTool && finalText.trim() && !target.content.includes(finalText.trim())) {
                    const sep = target.content.endsWith('\n\n') ? '' : target.content.endsWith('\n') ? '\n' : '\n\n';
                    target.content += sep + finalText;
                    needsTextBreakAfterTool = false;
                }
            },
        };
    }

    function appendLiveTurn(live: NonNullable<V2ConversationRuntimeSnapshot['live_turn']>, conv: ChatConversation) {
        const liveId = `live-${live.run_id || Date.now()}`;
        const liveUiSurfaces = Array.isArray(live.ui_surfaces) ? live.ui_surfaces.filter((s): s is UiSnapshot => !!s && typeof s === 'object') : [];
        const liveExpertReplies = parseV2ExpertReplies(live.expert_replies);
        messages = [...messages, {
            id: liveId, renderKey: liveId, runId: live.run_id, role: 'assistant',
            content: live.text || '', reasoning: live.reasoning || '', replyProgress: live.reply_progress,
            toolCalls: parseV2ToolCalls(live.tool_calls, 'live-tool'),
            uiSurfaces: liveUiSurfaces.length ? liveUiSurfaces : undefined,
            expertReplies: liveExpertReplies.length ? liveExpertReplies : undefined,
            executionBackend: live.execution_backend ?? conv.executionBackend,
            modelId: live.model || conv.selectedModelId || undefined,
            replyAttribution: parseReplyAttribution(live.reply_attribution ?? live.replyAttribution),
            streaming: true,
        }];
        streaming = true;
    }

    async function reconcileObservedTurn(convId: string, serial: number, runId?: string, partial?: V2Message, previousCount = 0) {
        const previousUser = messages.at(messages.at(-1)?.role === 'assistant' ? -2 : -1);
        const signal = streamController?.signal;
        const snap = await getV2ConversationRuntimeSnapshot(convId, signal);
        if (signal?.aborted || !isCurrentConversation(convId, serial)) return;
        const running = isActiveConversationPhase(snap.phase);
        const currentId = snap.live_turn?.run_id || snap.active_run_id;
        const changed = running && currentId && currentId !== runId;
        if (changed) clearPendingInteractions();
        if (!running || changed) await reloadActiveConversation(convId, serial, signal);
        if (signal?.aborted || !isCurrentConversation(convId, serial) || !active) return;
        applyRuntimeSnapshot(snap);
        restorePrompts(snap);
        if (running) {
            if (changed && snap.live_turn) {
                appendLiveTurn(snap.live_turn, active);
                setStatusNotice('');
                void reconnectActiveTurn(convId, serial);
            } else queueObservation(convId, serial);
            return;
        }
        const last = messages.at(-1);
        // Some v2 hosts omit run_id in archived replies. Only accept a reply
        // adjacent to the very same persisted user row, never a text match.
        const sameRun = runId && last?.runId ? last.runId === runId
            : previousUser?.role === 'user' && previousUser.seq !== undefined && messages.at(-2)?.id === previousUser.id;
        if (partial && !isEmptyAssistantMessage(partial) && (!runId || sameRun)
            && (!last || last.role !== 'assistant' || isEmptyAssistantMessage(last))) {
            applyCanonicalMessages(mergeCanonicalWithPartialAssistant(messages, previousCount, partial, true));
        }
        streaming = false;
        cancellationNotice = null;
        setStatusNotice('');
        void followQueue(convId, serial);
    }

    async function reconnectActiveTurn(convId: string, serial: number, attempt = 0) {
        clearTimeout(observeRetry);
        historyRequest?.abort();
        streamController?.abort();
        const controller = new AbortController();
        streamController = controller;
        try {
            const obs = await observeV2ConversationProgress(convId, controller.signal);
            if (controller.signal.aborted || !isCurrentConversation(convId, serial)) return;
            const trailing = messages.at(-1);
            const hasTrailingAssistant = Boolean(trailing && trailing.role === 'assistant' && (trailing.streaming || !trailing.seq));
            const previousRunId = hasTrailingAssistant ? trailing?.runId : undefined;
            if (!obs.active || (obs.runId && obs.runId !== previousRunId)) {
                await reconcileObservedTurn(convId, serial, previousRunId);
                return;
            }
            const runId = obs.runId || previousRunId;
            streaming = true;
            syncObservedPrompts(convId, serial, obs);
            const reconnecting = t($locale, 'chatInspector.reconnecting');
            if (statusNotice === reconnecting) setStatusNotice('');
            const assistantId = `obs-${Date.now()}`;
            const targetId = hasTrailingAssistant && trailing ? trailing.id : assistantId;
            const preReconnectCount = hasTrailingAssistant ? Math.max(0, messages.length - 1) : messages.length;
            if (!hasTrailingAssistant) {
                messages = [...messages, {
                    id: assistantId, renderKey: assistantId, runId, role: 'assistant',
                    content: obs.text ?? '', reasoning: obs.reasoning ?? '', replyProgress: obs.replyProgress, toolCalls: obs.toolCalls ?? [],
                    uiSurfaces: [], expertReplies: [], createdAtMs: Date.now(),
                }];
            }
            await scrollToBottom(false);
            if (serial !== generation || controller.signal.aborted) return;

            const liveStream = createLiveTurnStreamCallbacks({ convId, messageId: targetId, serial });
            const target = messages.find(m => m.id === targetId);
            let drawn = '', text = target?.content ?? '', reasoning = target?.reasoning ?? '';
            try {
                const last = await followV2Reply(convId, obs, snap => {
                    if (serial !== generation || controller.signal.aborted) return false;
                    if (snap.runId && runId && snap.runId !== runId) return false;
                    if (!snap.active) return;
                    const steps = JSON.stringify([snap.toolCalls, snap.replyProgress, snap.pendingInteractions?.map(item => item.request_id)]);
                    const nextText = snap.text ?? text, nextReasoning = snap.reasoning ?? reasoning;
                    if (steps === drawn && nextText.startsWith(text) && nextReasoning.startsWith(reasoning)) {
                        // Only words were added. They appear like those of a reply that this page started.
                        liveStream.callbacks.onReasoningDelta?.(nextReasoning.slice(reasoning.length));
                        liveStream.callbacks.onTextDelta?.(nextText.slice(text.length));
                    } else {
                        liveStream.flushDeltas();
                        liveStream.updateMessage(m => ({
                            ...m, runId: snap.runId || runId, content: nextText, reasoning: nextReasoning,
                            replyProgress: snap.replyProgress, toolCalls: snap.toolCalls?.length ? snap.toolCalls : m.toolCalls,
                        }));
                        syncObservedPrompts(convId, serial, snap);
                        void scrollToBottom(false);
                    }
                    drawn = steps; text = nextText; reasoning = nextReasoning;
                }, controller.signal);
                if (serial !== generation || controller.signal.aborted) return;
                liveStream.finishDeltas(last?.text, last?.replyProgress);
                if (last) settleAtEnd();
                await reconcileObservedTurn(convId, serial, runId, messages.find(m => m.id === targetId), preReconnectCount);
            } finally {
                liveStream.flushDeltas();
            }
        } catch (cause) {
            if (controller.signal.aborted || !isCurrentConversation(convId, serial)) return;
            const terminalStatus = cause instanceof ApiError && [401, 403, 404, 410].includes(cause.status);
            const nextAttempt = attempt + 1;
            if (terminalStatus || nextAttempt >= MAX_RECONNECT_ATTEMPTS) {
                streaming = false; setStatusNotice('');
                if (!(cause instanceof HostTransportError)) {
                    const detail = errorMessage(cause);
                    error = detail ? formatDisplayError(detail) : t($locale, 'chatInspector.reconnectFailed');
                }
                return;
            }
            queueObservation(convId, serial, nextAttempt);
        } finally {
            if (streamController === controller) streamController = null;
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

    function closeSlashPicker(restoreFocus = false) { slashPickerOpen = false; slashQuery = ''; slashHighlightIdx = 0; if (restoreFocus) composerEl?.focus(); }

    async function writeSlashCommand(item: SlashCommandItem) {
        draft = `${item.command} ${writtenText}`;
        closeSlashPicker();
        saveDraftForKey(currentDraftKey());
        await focusComposerEnd();
    }

    async function selectSlashCommand(item: SlashCommandItem) {
        if (shielded || (item.requiresActiveConversation && !active)) return;
        if (writtenText || needsArgument(item) && item.command !== '/btw') { await writeSlashCommand(item); return; }
        if (item.command === '/btw') { openSideQuestion('', true); return; }
        closeSlashPicker();
        draft = item.command;
        saveDraftForKey(currentDraftKey());
        await send();
    }

    function detectExpertMentionTrigger() {
        if (!composerEl) return;
        const cursor = composerEl.selectionStart ?? draft.length;
        const before = draft.slice(Math.max(0, cursor - 45), cursor);
        if (!before.includes('@')) {
            if (expertTriggerRange !== null) { expertPickerOpen = false; expertTriggerRange = null; expertQuery = ''; }
            return;
        }
        const match = before.match(/(?<![A-Za-z0-9._%+@-])@([^\s@，。！？、；：]{0,40})$/);
        if (match) {
            expertTriggerRange = { start: cursor - match[1].length - 1, end: cursor };
            expertQuery = match[1]; expertHighlightIdx = 0;
            if (!expertPickerOpen) void ensureExpertsLoaded(true);
            expertPickerOpen = true;
        } else if (expertTriggerRange !== null) {
            expertPickerOpen = false; expertTriggerRange = null; expertQuery = '';
        }
    }

    function closeExpertPicker(restoreFocus = false) {
        expertPickerOpen = false; expertTriggerRange = null; expertQuery = ''; expertHighlightIdx = 0;
        if (restoreFocus) composerEl?.focus();
    }
    const scrollHighlightedExpertIntoView = () => {
        void tick().then(() => expertPopupEl?.querySelectorAll<HTMLElement>('.expert-option')[expertHighlightIdx]?.scrollIntoView({ block: 'nearest' }));
    };
    function toggleExpertPicker() {
        if (expertPickerOpen) { closeExpertPicker(); return; }
        expertTriggerRange = null; expertQuery = ''; expertHighlightIdx = 0; expertPickerOpen = true;
        void ensureExpertsLoaded(true);
    }

    function selectExpert(expert: V2Expert) {
        if (!selectedExperts.some(e => e.id === expert.id)) selectedExperts = [...selectedExperts, expert];
        if (expertTriggerRange) draft = `${draft.slice(0, expertTriggerRange.start)}${draft.slice(expertTriggerRange.end)}`.replace(/  +/g, ' ');
        saveDraftForKey(currentDraftKey());
        closeExpertPicker(true);
    }

    function removeSelectedExpert(id: string) { selectedExperts = selectedExperts.filter(e => e.id !== id); saveDraftForKey(currentDraftKey()); }

    async function ensureToolsetsLoaded(force = false) {
        if (toolsetsLoaded && !force) return;
        const request = ++toolsetsRequest;
        try {
            const res = await api<{ toolsets?: ChatToolsetOption[] }>('/api/toolsets');
            if (request !== toolsetsRequest) return;
            availableToolsets = Array.isArray(res.toolsets) ? res.toolsets.filter(item => item.enabled !== false) : [];
            toolsetsLoaded = true;
            toolsetsLoadFailed = false;
        } catch { if (request === toolsetsRequest) toolsetsLoadFailed = true; }
    }

    function toggleAccess() {
        accessOpen = !accessOpen;
        setsExpanded = toolsetMissing;
        if (accessOpen) {
            closeSlashPicker();
            void tick().then(() => accessPanel?.querySelector<HTMLElement>('select:enabled, summary')?.focus({ preventScroll: true }));
            expertPickerOpen = false;
            if (selectedExecutionBackend === 'nola') void ensureToolsetsLoaded(true);
        }
    }

    async function updateActiveToolsets(nextIds: string[]) {
        if (toolsetSaving || sending || streaming || loading) return;
        const serial = generation, prev = activeToolsetIds;
        activeToolsetIds = nextIds;
        if (!active?.conversationId) return;
        toolsetSaving = true;
        try {
            const snap = await patchV2ConversationRuntimeState(active.conversationId, { active_toolset_ids: nextIds });
            if (serial === generation) activeToolsetIds = [...(snap.control.active_toolset_ids ?? nextIds)];
        } catch {
            if (serial !== generation) return;
            activeToolsetIds = prev; pushToast(t($locale, 'settings.writeFailed'), 'error');
        } finally { if (serial === generation) toolsetSaving = false; }
    }

    // Choosing a set also drops one that was removed since; keeping it would leave the model without tools.
    const toggleConversationToolset = (id: string) => {
        const kept = activeToolsetIds.filter(i => i !== id && availableToolsets.some(set => set.id === i));
        void updateActiveToolsets(activeToolsetIds.includes(id) ? kept : [...kept, id]);
    };

    async function handlePermissionModeChange(nextMode: V2PermissionProfile) {
        if (permissionSaving || loading || hydratingControls || slashExecuting || (sending && !streaming)) return;
        const profile = parsePermissionProfile(nextMode);
        if (!active) {
            newChatPermissionTouched = true;
            permissionProfile = profile;
            return;
        }
        const targetId = active.conversationId, serial = generation;
        const request = patchV2ConversationRuntimeState(targetId, { permission_profile: profile });
        permissionChanges.set(targetId, { profile, request });
        try {
            const snap = await request;
            if (permissionChanges.get(targetId)?.request !== request) return;
            if (snap.conversation_id !== targetId || snap.control.permission_profile !== profile) {
                permissionChanges.set(targetId, { profile });
                return;
            }
            permissionChanges.delete(targetId);
            if (isCurrentConversation(targetId, serial)) {
                applyRuntimeSnapshot(snap);
                pushToast(t($locale, streaming ? 'chatPermissionMode.active' : 'chatPermissionMode.saved'), 'info');
            }
        } catch {
            if (permissionChanges.get(targetId)?.request === request) permissionChanges.set(targetId, { profile });
        }
    }

    async function retryPermission() {
        if (!active || hydratingControls || permissionSaving) return;
        if (permissionReadFailed) {
            const id = active.conversationId;
            await openConversation(active, true);
            syncRecoveredDraft(id);
        } else if (permissionChange) {
            await handlePermissionModeChange(permissionChange.profile);
        }
    }

    function resolveModelSource(modelId: string): string {
        if (!modelId) return '';
        const choice = modelChoices.find(m => m.id === modelId);
        if (!choice) return active?.selectedModelId === modelId ? active.selectedModelSource ?? '' : '';
        return choice.source === 'local' ? 'local' : (choice.endpointId || '');
    }

    let queuedBackendSelection: { backend: string; model?: string } | null = null;
    let openingNewConversation = $state.raw<Promise<void> | null>(null);

    async function selectBackend(backend: string, model?: string) {
        if (modelSaving) {
            queuedBackendSelection = { backend, model };
            return;
        }
        const previous = { backend: selectedExecutionBackend, own: selectedModelId, model: selectedExternalModelId, effort: reasoningEffort };
        if (backend !== selectedExecutionBackend) applyBackendPrefs(backend, true);
        if (model !== undefined) { if (backend === 'nola') selectedModelId = model; else selectedExternalModelId = model; }
        if (!active) { newChatRuntimeTouched = true; return; }
        const id = active.conversationId, serial = generation;
        const selected = backend === 'nola' ? selectedModelId : selectedExternalModelId;
        const source = backend === 'nola' ? resolveModelSource(selected) : '';
        modelSaving = true;
        try {
            await patchV2ConversationConfiguration(id, {
                executionBackend: backend, selectedModelId: selected, selectedModelSource: source,
            });
            if (isCurrentConversation(id, serial)) {
                active = { ...active, executionBackend: backend, selectedModelId: selected, selectedModelSource: source };
            }
            conversationManager?.patchConversation(id, { executionBackend: backend, selectedModelId: selected, selectedModelSource: source });
        } catch (cause) {
            if (!isCurrentConversation(id, serial)) return;
            selectedExecutionBackend = previous.backend;
            selectedModelId = previous.own;
            selectedExternalModelId = previous.model;
            reasoningEffort = previous.effort;
            reportChatError(cause);
        } finally {
            if (serial === generation) {
                modelSaving = false;
                const queued = queuedBackendSelection;
                queuedBackendSelection = null;
                if (queued && isCurrentConversation(id, serial)) {
                    void selectBackend(queued.backend, queued.model);
                }
            }
        }
    }

    /** Core moves the Bot into an empty conversation. One with messages stays, and the Bot gets a new one with the draft. */
    async function chooseBot(botId: string | null) {
        if (modelSaving || (active?.botId ?? null) === botId) return;
        const from = active?.conversationId, key = currentDraftKey(), serial = generation;
        modelSaving = true;
        try {
            if (from) { flushAllDraftSyncTimers(); await draftWrites.get(key); }
            const result = await chooseV2Bot(from, botId);
            const conv = await getV2Conversation(result.conversationId);
            void conversationManager?.refresh();
            if (serial !== generation) return;
            modelSaving = false;
            if (!result.created) { await syncActiveConversation(); return; }
            // The text stays in the field while the new conversation opens.
            const held = { text: draft, attachments: [...attachments], experts: [...selectedExperts] };
            if (from) {
                conversationDrafts.delete(key);
                conversationDrafts.set(conv.conversationId, held);
            } else {
                saveDraftForKey(conv.conversationId, held.text, held.attachments, held.experts, true);
                conversationDrafts.delete(NEW_DRAFT_KEY);
                cancelNewDraftTimer();
                newDraft.write(null);
            }
            await openNewConversation(conv);
        } catch (cause) {
            if (serial === generation) reportChatError(cause);
        } finally {
            if (serial === generation) modelSaving = false;
        }
    }

    let modelChangeRequestId = 0;
    let reasoningEffortRequestId = 0;

    async function handleModelChange(nextModelId: string) {
        const prevModelId = selectedModelId;
        selectedModelId = nextModelId;
        const nextModelSource = resolveModelSource(nextModelId);
        if (!active) return;
        const targetId = active.conversationId;
        const requestId = ++modelChangeRequestId;
        try {
            await patchV2ConversationConfiguration(targetId, { executionBackend: 'nola', selectedModelId: nextModelId, selectedModelSource: nextModelSource });
            if (requestId !== modelChangeRequestId) return;
            if (active?.conversationId === targetId && selectedModelId === nextModelId) {
                active = { ...active, executionBackend: 'nola', selectedModelId: nextModelId, selectedModelSource: nextModelSource };
            }
            conversationManager?.patchConversation(targetId, { executionBackend: 'nola', selectedModelId: nextModelId, selectedModelSource: nextModelSource });
        } catch (cause) {
            if (requestId === modelChangeRequestId && active?.conversationId === targetId && selectedModelId === nextModelId) {
                selectedModelId = prevModelId;
                reportChatError(cause);
            }
        }
    }

    async function handleReasoningEffortChange(nextEffort: V2ReasoningEffort) {
        const prevEffort = reasoningEffort, normalized = normalizeV2ReasoningEffort(nextEffort);
        reasoningEffort = normalized; hasPerConversationReasoningOverride = normalized !== 'automatic';
        if (!active) return;
        const targetId = active.conversationId;
        const requestId = ++reasoningEffortRequestId;
        try {
            const snap = await patchV2ConversationRuntimeState(targetId, { reasoning_effort: normalized });
            if (requestId !== reasoningEffortRequestId) return;
            if (active?.conversationId === targetId) {
                applyRuntimeSnapshot(snap);
                reasoningEffort = normalizeV2ReasoningEffort(snap.control.reasoning_effort);
            }
        } catch (cause) {
            if (requestId === reasoningEffortRequestId && active?.conversationId === targetId) {
                reasoningEffort = prevEffort;
                reportChatError(cause);
            }
        }
    }

    type HistoryPage = Awaited<ReturnType<typeof loadV2MessagesWithUsage>>;
    let historyCursor = $state<number | null>(null);
    let historySequence = $state<number | null>(null);

    function rememberHistory(page: HistoryPage) {
        historyCursor = page.beforeOrdinal;
        historySequence = page.eventSequence;
        const owner = active?.conversationId;
        const quote = owner && quotes.get(owner);
        if (owner && quote && quote.seq !== undefined) {
            const source = page.messages.find(message => message.id === quote.messageId);
            // Older, unloaded messages may still be valid. Discard a quote only
            // when its source was replaced or removed in the loaded range.
            if (source ? quoteExcerpt(source.content) !== quote.excerpt
                : !page.beforeOrdinal || (page.messages[0]?.seq ?? Infinity) <= quote.seq) quotes.delete(owner);
        }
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
                if (!controller.signal.aborted) reportChatError(cause);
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
            if (!controller.signal.aborted) reportChatError(cause);
        } finally {
            if (historyRequest === controller) historyRequest = null;
        }
    }

    function refreshMessages(id: string, signal?: AbortSignal) {
        return loadV2MessagesWithUsage(id, signal, { fromOrdinal: historyCursor ?? 0 });
    }

    function refreshConversation(id: string, includePlan = true, signal?: AbortSignal) {
        return Promise.all([
            refreshMessages(id, signal),
            includePlan ? getV2ConversationPlan(id, signal).catch(() => null) : null,
        ]);
    }

    function leaveConversation() {
        historyAnchor = null;
        heldReply = null;
        recoveringError = false;
        historyRequest?.abort();
        historyRequest = null;
        historyCursor = null;
        historySequence = null;
        activeToolsetIds = [];
        toolsetSaving = false;
        if (active !== null) {
            accessOpen = false;
        }
        ++generation;
        revealing = false;
        modelSaving = false;
        hydratingControls = false;
        openingNewConversation = null;
        queueMutation = false;
        awaitingNext = false;
        queuedMessages = [];
        clearTimeout(observeRetry);
        clearTimeout(loadingIndicatorTimer);
        showLoadingIndicator = false;
        cancelPendingScroll();
        conversationLoadController?.abort();
        conversationLoadController = null;
        detachStream();
        sending = false;
        loading = false;
    }

    function beginConversation(conv: ChatConversation | null, created = false, reloadFromHost = false) {
        // Flush edits before switching the draft owner. Initial hydration must not schedule writes.
        flushAllDraftSyncTimers();
        if (active && pendingQuestion && questionAnswerDraft) {
            suspendedAnswers.set(active.conversationId, { requestId: pendingQuestion.requestId, answer: questionAnswerDraft });
        }
        if (active?.conversationId && !reloadFromHost && !shielded && !loading && !streaming) {
            setCachedConversation(active.conversationId, {
                messages: $state.snapshot(messages),
                usage: $state.snapshot(sessionUsage),
                contextBreakdown: $state.snapshot(sessionContextBreakdown),
                beforeOrdinal: historyCursor,
                eventSequence: historySequence,
            });
        }
        // The stored copy ends before the reply that is running now.
        else if (active?.conversationId && streaming) conversationMessageCache.delete(active.conversationId);
        if (!conv || conv.conversationId !== active?.conversationId || reloadFromHost) reasoningOpenByMessage = {};
        openRequest++;
        leaveConversation();
        active = conv;
        handoff.bind(conv?.conversationId, conv?.handoff?.active, created);
        sideQuestion = null;
        revealing = reloadFromHost && !handoff.locked;
        unavailableConversationId = null;
        slashExecuting = false;
        goalInput = null;
        slashCommandResult = null;
        closeSlashPicker();
        closeTranscriptSearch();
        queuedBackendSelection = null;
        if (conv === null) {
            transcriptRevealed = true;
            messages = [];
        }
        sessionUsage = emptyV2TokenUsage();
        sessionContextBreakdown = null;
        error = '';
        canonicalError = null;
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
        newChatPermissionTouched = newChatRuntimeTouched = false;
        hasPerConversationReasoningOverride = false;
        restoreDraftForKey(currentDraftKey());
    }

    async function focusComposerEnd() {
        await tick();
        if (composerEl) {
            composerEl.focus();
            composerEl.setSelectionRange(draft.length, draft.length);
        }
    }

    function applyBackendPrefs(backendId?: string, respectOverride = false) {
        const prefs = readWebPreferences();
        const nextBackend = backendId ?? prefs.defaultExecutionBackend;
        selectedExecutionBackend = nextBackend;
        const extDef = nextBackend !== 'nola' ? prefs.externalAgentDefaults?.[nextBackend] : undefined;
        selectedExternalModelId = extDef?.modelId ?? '';
        if (!respectOverride || !hasPerConversationReasoningOverride) {
            reasoningEffort = extDef?.reasoningEffort
                ? normalizeV2ReasoningEffort(extDef.reasoningEffort)
                : prefs.defaultReasoningEffort;
        }
    }

    async function createAndOpenFreshConversation(serial: number, current: () => boolean) {
        const fresh = await createV2Conversation({
            ...executionSelection(),
            permissionProfile: requestedNewProfile,
            reasoningEffort,
        });
        if (serial !== generation) return;
        isPinnedToBottom = true;
        pendingForceScroll = true;
        if (current()) {
            draft = '';
            attachments = [];
            selectedExperts = [];
            saveDraftForKey(currentDraftKey(), '', [], [], true);
        }
        else { void conversationManager?.refresh(); return; }
        slashCommandResult = null;
        await openNewConversation(fresh);
        void conversationManager?.refresh();
    }

    /** Opens a conversation that Core just made from the current one. */
    async function openCopiedConversation(conversationId: string, title = '') {
        const nowIso = new Date().toISOString();
        void conversationManager?.refresh();
        await openConversation({
            conversationId,
            title,
            createdAt: nowIso,
            updatedAt: nowIso,
            selectedModelSource: active?.selectedModelSource ?? '',
            selectedModelId: active?.selectedModelId ?? '',
            executionBackend: active?.executionBackend ?? 'nola',
            workspaceRoot: active?.workspaceRoot,
            isPinned: false,
            revision: 1,
            configurationRevision: 1,
        }, false, false, true);
    }

    async function confirmDiscardDraftIfNeeded(hasUnsaved: boolean): Promise<boolean> {
        if (!hasUnsaved || !confirmation) return true;
        return confirmation.ask({
            title: t($locale, 'shell.conversations.new'),
            description: t($locale, 'chatInspector.clearDraftConfirm'),
            confirmLabel: t($locale, 'shell.confirm'),
            destructive: true,
        });
    }

    async function createFromSidebar() {
        if (conversationWriting) return;
        if (!conversationManager) { startNewChat(); return; }
        const resolvingInitial = loading && !active;
        if (resolvingInitial) bootController.abort();
        await conversationManager.createConversation();
        if (resolvingInitial && !active && loading) startNewChat();
    }

    function startNewChat() {
        beginConversation(null);
        permissionProfile = defaultPermissionProfile;
        hasPerConversationReasoningOverride = false;
        applyBackendPrefs();
        selectedModelId = fallbackModelId(modelChoices);
        contentTabs = selectContentTab(contentTabs, conversationTabKey);
        syncUrl(null, null);
        void tick().then(() => composerEl?.focus());
    }

    function normalizeExecutionBackendId(raw: string | null | undefined): string {
        const trimmed = (raw ?? '').trim().toLowerCase();
        if (!trimmed || trimmed === 'nola' || trimmed === 'nola-v2' || trimmed === 'builtin' || trimmed === 'default') {
            return 'nola';
        }
        return trimmed;
    }

    async function openNewConversation(conv: ChatConversation) {
        if (requestedNewProfile && requestedNewProfile !== conv.permissionProfile) {
            permissionChanges.set(conv.conversationId, { profile: requestedNewProfile });
        }
        // The Host has assigned an id. Accept input now, but send only with its resolved controls.
        const ready = openConversation(conv, false, true);
        openingNewConversation = ready;
        try {
            await tick();
            if (openingNewConversation === ready && !managementContentSelected) composerEl?.focus({ preventScroll: true });
            await ready;
        } finally {
            if (openingNewConversation === ready) openingNewConversation = null;
        }
    }

    async function retryOpenConversation() {
        const id = unavailableConversationId, serial = generation;
        if (!id || loading) return;
        loading = true;
        try {
            const conv = await getV2Conversation(id, bootController.signal);
            if (generation === serial && !bootController.signal.aborted) await openConversation(conv, true);
        } catch {
            // Keep the original destination and its retry action visible.
        } finally {
            if (generation === serial) loading = false;
        }
    }

    let openRequest = 0;

    // A pagehide PATCH may outlive the document. Store only Core's last
    // observed timestamp so the next tab load can detect a stale read.
    const pendingDraftKey = (id: string) => 'nola:pending-draft-refresh:' + id;

    function readConversation(id: string, signal: AbortSignal) {
        const key = pendingDraftKey(id);
        let pendingStamp: string | null = null;
        try { pendingStamp = sessionStorage.getItem(key); } catch { /* Storage unavailable. */ }
        const readOpeningSnapshot = async () => {
            let snap = await getV2ConversationRuntimeSnapshot(id, signal);
            if (pendingStamp === null) return snap;
            // A previous minimal PATCH acknowledged the write without returning
            // its timestamp. Recheck once, then only if Core still shows the old version.
            snap = await getV2ConversationRuntimeSnapshot(id, signal);
            if (String(snap.control.updated_at_ms) === pendingStamp) {
                snap = await getV2ConversationRuntimeSnapshot(id, signal);
            }
            if (!signal.aborted) {
                try { sessionStorage.removeItem(key); } catch { /* Storage unavailable. */ }
            }
            return snap;
        };
        // A prior visit may still be changing this conversation. Read only after its PATCH settles.
        const pending = permissionChanges.get(id)?.request;
        const hydration = Promise.resolve(pending).catch(() => {}).then(() => Promise.allSettled([
            getV2ConversationConfiguration(id, signal), readOpeningSnapshot(),
        ]));
        // Stored messages and a reply in progress appear together.
        const history = Promise.all([
            loadV2MessagesWithUsage(id, signal),
            pendingStamp !== null ? hydration : Promise.race([hydration, new Promise<undefined>(resolve => setTimeout(resolve, 300))]),
        ]);
        history.catch(() => {});
        return { hydration, history };
    }

    async function openConversation(conv: ChatConversation, preserveTab = false, created = false, reloadFromHost = false) {
        const continuingInitialLoad = !active && showLoadingIndicator;
        const firstHandoff = reloadFromHost && pickerEntry && !active;
        const loadController = new AbortController(), { signal: loadSignal } = loadController;
        let reading: ReturnType<typeof readConversation> | undefined;
        if (active && active.conversationId !== conv.conversationId && !created && !reloadFromHost && !conv.handoff?.active
            && !getCachedConversation(conv.conversationId)) {
            // The open chat stays for the moment that a fast read takes, instead of an empty page.
            const request = ++openRequest;
            reading = readConversation(conv.conversationId, loadSignal);
            await Promise.race([reading.history.catch(() => {}), new Promise(resolve => setTimeout(resolve, 120))]);
            if (request !== openRequest) { loadController.abort(); return; }
        }
        beginConversation(conv, created, reloadFromHost);
        const serial = generation;
        hydratingControls = true;
        permissionProfile = null;
        reasoningEffort = 'automatic';
        const draftOwner = conv.conversationId;
        const initialDraft = conversationDrafts.get(draftOwner);
        const localWritePending = dirtyDrafts.has(draftOwner);
        isPinnedToBottom = true; lastScrollTop = 0;
        const restoredBackend = normalizeExecutionBackendId(conv.executionBackend);
        const initialModel = restoredBackend === 'nola' ? conv.selectedModelId ?? '' : fallbackModelId(modelChoices);
        selectedModelId = initialModel;
        selectedExecutionBackend = restoredBackend;
        selectedExternalModelId = restoredBackend !== 'nola' ? (conv.selectedModelId || readWebPreferences().externalAgentDefaults?.[restoredBackend]?.modelId || '') : '';
        if (!preserveTab) { contentTabs = selectContentTab(contentTabs, conversationTabKey); syncUrl(conv.conversationId, null); }
        else syncUrl(conv.conversationId);

        if (handoff.locked) {
            messages = [];
            hydratingControls = loading = false;
            return;
        }
        const cached = getCachedConversation(conv.conversationId);
        // Hide reused transcript until cached messages are laid out and snapped to bottom
        // so switching between cached conversations never flashes a top/stale scroll frame.
        transcriptRevealed = created;
        revealsFromEmpty = false;
        const openedAt = performance.now();
        let attached = false;
        if (cached) {
            messages = cached.messages; sessionUsage = cached.usage; sessionContextBreakdown = cached.contextBreakdown;
            historyCursor = cached.beforeOrdinal; historySequence = cached.eventSequence;
            loading = false; showLoadingIndicator = false;
            void scrollToBottom(true).then(() => {
                if (serial === generation) transcriptRevealed = true;
            });
        } else {
            messages = [];
            loading = !created;
            if (loading && continuingInitialLoad) showLoadingIndicator = true;
            else if (loading) {
                loadingIndicatorTimer = setTimeout(() => {
                    if (serial === generation && loading) showLoadingIndicator = true;
                }, 150);
            }
        }
        conversationLoadController = loadController;
        const { hydration, history } = reading ?? readConversation(conv.conversationId, loadSignal);
        try {
            try {
                const [page, state] = await history;
                if (serial !== generation || loadSignal.aborted || sending || streaming) return;
                clearTimeout(loadingIndicatorTimer); showLoadingIndicator = false;
                const preserveEarlier = Boolean(
                    cached
                    && cached.messages.length > page.messages.length
                    && page.eventSequence !== null
                    && cached.eventSequence === page.eventSequence
                );
                if (preserveEarlier && cached) {
                    applyCanonicalMessages(cached.messages);
                    applyHistoryUsage({ ...page, beforeOrdinal: cached.beforeOrdinal });
                } else {
                    if (cached) applyCanonicalMessages(page.messages);
                    else messages = page.messages;
                    applyHistoryUsage(page);
                    setCachedConversation(conv.conversationId, {
                        messages: page.messages, usage: page.usage, contextBreakdown: page.contextBreakdown ?? null,
                        beforeOrdinal: page.beforeOrdinal, eventSequence: page.eventSequence,
                    });
                }
                const running = state?.[1].status === 'fulfilled' ? state[1].value : undefined;
                if (running?.live_turn && isActiveConversationPhase(running.phase)
                    && (!running.handoff?.active || running.handoff?.owned)) {
                    appendLiveTurn(running.live_turn, conv);
                    attached = true;
                }
                loading = false;
                revealsFromEmpty = !cached && performance.now() - openedAt > 150;
                if (!cached || isPinnedToBottom) {
                    await scrollToBottom(true);
                }
                if (serial === generation) transcriptRevealed = true;
            } catch (cause) {
                if (serial !== generation || loadSignal.aborted) return;
                clearTimeout(loadingIndicatorTimer); showLoadingIndicator = false;
                if (!cached) messages = [];
                reportChatError(cause);
                loading = false; transcriptRevealed = true;
            }

            const [cfgResult, runtimeResult] = await hydration;
            if (serial !== generation || loadSignal.aborted || sending || (streaming && !attached)) return;
            if (runtimeResult.status === 'rejected' && cfgResult.status === 'fulfilled') {
                permissionProfile = cfgResult.value.permissionProfile;
                reasoningEffort = cfgResult.value.reasoningEffort;
                hasPerConversationReasoningOverride = cfgResult.value.reasoningEffort !== 'automatic';
            }
            if (cfgResult.status === 'fulfilled' && cfgResult.value.executionBackend) {
                const cfgBackend = normalizeExecutionBackendId(cfgResult.value.executionBackend);
                if (selectedExecutionBackend === restoredBackend) {
                    selectedExecutionBackend = cfgBackend;
                    if (cfgBackend !== 'nola') {
                        selectedExternalModelId = cfgResult.value.selectedModelId || selectedExternalModelId;
                    }
                    if (active?.conversationId === conv.conversationId) {
                        active = { ...active, executionBackend: cfgBackend, selectedModelId: cfgResult.value.selectedModelId ?? active.selectedModelId };
                    }
                    conversationManager?.patchConversation(conv.conversationId, {
                        executionBackend: cfgBackend,
                        selectedModelId: cfgResult.value.selectedModelId ?? conv.selectedModelId,
                    });
                }
            }
            if (selectedExecutionBackend === 'nola' && selectedModelId === initialModel) {
                selectedModelId = (runtimeResult.status === 'fulfilled' ? runtimeResult.value.control.model_override : null)
                    ?? (cfgResult.status === 'fulfilled' ? cfgResult.value.selectedModelId : null) ?? initialModel;
            }
            let shouldReconnect = false;
            if (runtimeResult.status === 'fulfilled') {
                const snap = runtimeResult.value;
                applyRuntimeSnapshot(snap);
                if (handoff.locked || serial !== generation) return;
                if (snap.live_turn?.execution_backend) {
                    const liveBackend = normalizeExecutionBackendId(snap.live_turn.execution_backend);
                    selectedExecutionBackend = liveBackend;
                    selectedExternalModelId = liveBackend !== 'nola' && snap.live_turn.model ? snap.live_turn.model : liveBackend === 'nola' ? '' : selectedExternalModelId;
                }
                activeToolsetIds = [...(snap.control.active_toolset_ids ?? [])];
                reasoningEffort = normalizeV2ReasoningEffort(snap.control.reasoning_effort);
                hasPerConversationReasoningOverride = reasoningEffort !== 'automatic';
                restorePrompts(snap);
                if (!localWritePending && !dirtyDrafts.has(draftOwner) && conversationDrafts.get(draftOwner) === initialDraft) {
                    restoreRuntimeDraft(draftOwner, snap.control);
                }
                if (snap.control.plan_mode) {
                    conversationPlan = { ...conversationPlan, enabled: true };
                    void getV2ConversationPlan(conv.conversationId, loadSignal)
                        .then(plan => { if (!loadSignal.aborted && isCurrentConversation(conv.conversationId, serial)) conversationPlan = plan; })
                        .catch(() => {});
                }
                if (snap.phase === 'failed' && snap.last_error) {
                    error = snap.last_error;
                    canonicalError = snap.last_error_detail ?? null;
                }
                shouldReconnect = isActiveConversationPhase(snap.phase);
                if (shouldReconnect && snap.live_turn && !messages.some(m => m.streaming)) {
                    appendLiveTurn(snap.live_turn, conv);
                }
            }
            await scrollToBottom(false);
            if (!isCurrentConversation(conv.conversationId, serial)) return;
            if (shouldReconnect) void reconnectActiveTurn(conv.conversationId, serial);
            else void followQueue(conv.conversationId, serial);
        } catch (cause) {
            if (serial !== generation) return;
            reportChatError(cause);
        } finally {
            if (conversationLoadController === loadController) conversationLoadController = null;
            if (serial === generation) {
                const change = permissionChanges.get(conv.conversationId);
                if (change && !change.request && change.profile === permissionProfile) permissionChanges.delete(conv.conversationId);
                loading = false;
                hydratingControls = false;
                revealing = false;
                // On a phone the first conversation and its Core draft take
                // priority over the model, expert and tool catalogs.
                if (firstHandoff) loadChatSources();
            }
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
        syncSelectedContent();
    }

    function syncSelectedContent() {
        const selected = selectedContentTab;
        syncUrl(active?.conversationId ?? null, selected?.kind === 'page' ? selected.path : null);
    }

    function updateContentLocation(key: string, path: string) {
        contentTabs = updatePageContentLocation(contentTabs, key, path);
        if (key === contentTabs.selected && isConnectionsPage(path)) syncSelectedContent();
    }

    function handleSelectContentTab(key: string) {
        const prevTab = selectedContentTab;
        contentTabs = selectContentTab(contentTabs, key);
        syncSelectedContent();
        if (key === conversationTabKey && prevTab?.kind === 'page' && isModelsTabPath(prevTab.path)) {
            void loadChatSources();
        }
        if (key === conversationTabKey && prevTab?.kind === 'page' && (prevTab.path === '/bots' || prevTab.path.startsWith('/bots?'))) {
            void conversationManager?.refresh();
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
        syncSelectedContent();
        if (wasModelsTab && contentTabs.selected === conversationTabKey) {
            void loadChatSources();
        }
    }

    function executionSelection() {
        return selectedExecutionBackend === 'nola'
            ? { selectedModelId, selectedModelSource: resolveModelSource(selectedModelId) }
            : { executionBackend: selectedExecutionBackend, selectedModelId: selectedExternalModelId };
    }

    async function ensureActiveConversation(serial?: number): Promise<ChatConversation | null> {
        if (active) return active;
        const requested = requestedNewProfile;
        const created = await createV2Conversation({
            ...executionSelection(),
            permissionProfile: requested,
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
        handoff.bind(created.conversationId, false, true);
        permissionProfile = created.permissionProfile ?? null;
        syncUrl(created.conversationId);
        void conversationManager?.refresh();
        if (!permissionProfile || (requested && requested !== permissionProfile)) {
            if (requested) permissionChanges.set(created.conversationId, { profile: requested });
            saveDraftForKey(created.conversationId);
            conversationDrafts.delete(NEW_DRAFT_KEY);
            cancelNewDraftTimer();
            newDraft.write(null);
            return null;
        }
        return created;
    }

    function applyCanonicalMessages(nextMessages: V2Message[]): void {
        const reconciled = reconcileCanonicalMessages(messages, nextMessages, reasoningOpenByMessage);
        messages = reconciled.messages;
        if (reconciled.reasoningOpenByMessage !== reasoningOpenByMessage) {
            reasoningOpenByMessage = reconciled.reasoningOpenByMessage;
        }
        settleAtEnd();
    }

    async function reloadActiveConversation(conversationId: string, serial = generation, signal?: AbortSignal): Promise<void> {
        const [canonical, plan] = await refreshConversation(conversationId, true, signal);
        if (signal?.aborted || serial !== generation || active?.conversationId !== conversationId) return;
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
        const { added, rejected, partial } = await processAttachmentFiles(list).then(async result => {
            if (targetDraftKey === NEW_DRAFT_KEY) result.added = await newDraft.stage(result.added);
            return result;
        }).finally(() => {
            if (--pendingImports[targetDraftKey] === 0) delete pendingImports[targetDraftKey];
        });
        if (added.length > 0) {
            if (currentDraftKey() === targetDraftKey) {
                attachments = [...attachments, ...added];
                saveDraftForKey(targetDraftKey, draft, attachments, selectedExperts, true);
            } else {
                const existing = conversationDrafts.get(targetDraftKey);
                saveDraftForKey(
                    targetDraftKey,
                    existing?.text ?? '',
                    [...(existing?.attachments ?? []), ...added],
                    existing?.experts ?? [],
                    true,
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
        if (draftToolsDisabled) { input.value = ''; return; }
        const files = input.files;
        if (!files?.length) return;
        await addAttachmentFiles(files);
        input.value = '';
    }

    function handleComposerDragOver(event: DragEvent) {
        if (!event.dataTransfer?.types.includes('Files')) return;
        event.preventDefault();
        if (draftToolsDisabled) {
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
        if (draftToolsDisabled || !files?.length) return;
        await addAttachmentFiles(files);
    }

    async function handleComposerPaste(event: ClipboardEvent) {
        if (draftToolsDisabled) return;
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
        if (files.length) {
            event.preventDefault();
            await addAttachmentFiles(files);
            return;
        }
        const pasted = event.clipboardData?.getData('text/plain') ?? '';
        if (!shouldConvertPastedTextToFile(pasted)) return;
        event.preventDefault();
        const filename = nextPastedTextFilename(attachments.map(a => a.name));
        const file = new File([pasted], filename, { type: 'text/plain' });
        await addAttachmentFiles([file]);
    }

    function removeAttachment(index: number) {
        attachments = attachments.filter((_, idx) => idx !== index);
        saveDraftForKey(currentDraftKey(), draft, attachments, selectedExperts, true);
    }

    async function sendPrompt(
        rawText: string,
        attached: V2Attachment[] = [],
        uiAction?: V2UiActionPayload,
        options: { quote?: MessageQuote | null; preserveDraft?: boolean; experts?: V2Expert[]; replacement?: { fromSeq: number; latestUserSeq: number } } = {},
    ) {
        const preserveDraft = Boolean(options.preserveDraft);
        if (shielded || hydratingControls || permissionBlocked || modelSaving || (!preserveDraft && importingFiles)) return;
        const draftKeyBeforeSend = currentDraftKey();
        const text = rawText.trim();
        const quote = options.quote;
        if (quote && quotes.get(draftKeyBeforeSend) !== quote) return;
        if ((!text && !attached.length && !uiAction) || toolsetSaving || streaming || cancelling || sending) return;
        if (unreadableSession) {
            canonicalError = unreadableSession;
            error = unreadableSession.user_message;
            return;
        }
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
            canonicalError = null;
            heldReply = null;
            lastFailedPrompt = null;
            setStatusNotice('');
            needsModelConfig = false;
            if (!options.replacement) confirmEditIndex = null;
            expertPickerOpen = false;
            expertTriggerRange = null;
            closeSlashPicker();

            // The host resolves environment and external routes even when the picker is empty.
            let conv: ChatConversation | null;
            try {
                conv = await ensureActiveConversation(serial);
            } catch (cause) {
                if (serial === generation) reportChatError(cause);
                return;
            }
            if (!conv || serial !== generation || permissionBlocked) return;

            const sentText = withQuote(text, quote);
            const submitted = conversationDrafts.get(conv.conversationId);
            if (!uiAction && !options.replacement && !preserveDraft) {
                // A platform without haptics must still send normally.
                try { navigator.vibrate?.(8); } catch { /* unsupported WebView */ }
            }
            const sentAttachments = [...attached];
            const sentExperts = options.experts ?? (preserveDraft ? [] : [...selectedExperts]);
            const sentConversationId = conv.conversationId;

            function restoreSentDraft() {
                if (preserveDraft || draft.trim() || !isCurrentConversation(sentConversationId, serial)) return;
                if (quote) {
                    if (acceptedByHost && !quotes.has(sentConversationId)) quotes.set(sentConversationId, quote);
                    if (lastFailedPrompt) lastFailedPrompt.retryDraft = true;
                }
                draft = quote ? submitted?.text ?? rawText : sentText;
                attachments = [...sentAttachments];
                selectedExperts = [...sentExperts];
                saveDraftForKey(sentConversationId, draft, sentAttachments, sentExperts);
            }

            function rememberFailedPrompt() {
                lastFailedPrompt = {
                    text: sentText,
                    retryDraft: !!quote && !acceptedByHost,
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
            // A reader at the end glides on to the new question. From elsewhere the view goes there at once.
            const glides = isPinnedToBottom && preSendMessageCount > 0 && transcriptRevealed;
            isPinnedToBottom = true;
            pendingForceScroll = !glides;
            replyHolds.expectReply();
            if (!preserveDraft) {
                draft = '';
                if (draftKeyBeforeSend === NEW_DRAFT_KEY) {
                    conversationDrafts.delete(NEW_DRAFT_KEY);
                    cancelNewDraftTimer();
                    newDraft.write(null);
                }
                // Keep the original Core draft until this quoted send has been admitted.
                if (!quote) saveDraftForKey(conv.conversationId, '', [], [], true);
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
            if (glides) settleAtEnd();
            else await scrollToBottom(true);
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
            const syncCanonicalAfterSend = async (includePlan: boolean, isError: boolean, dropUserOnFail: boolean, signal?: AbortSignal) => {
                const currentAssistant = messages.find(m => m.id === assistantId);
                const hasOutput = currentAssistant ? !isEmptyAssistantMessage(currentAssistant) : false;
                try {
                    const [canonical, plan] = await refreshConversation(conv.conversationId, includePlan, signal);
                    if (signal?.aborted || !isCurrentConversation(conv.conversationId, serial)) return;
                    if (plan) conversationPlan = plan;
                    if (isError && canonical.messages.length <= preSendMessageCount && !hasOutput) {
                        applyCanonicalMessages(canonical.messages);
                        restoreSentDraft();
                    } else if (canonical.messages.length) {
                        const lastCanonical = canonical.messages[canonical.messages.length - 1];
                        const missingCompletedReply = hasOutput && (canonical.messages.length <= preSendMessageCount + 1 || lastCanonical?.role !== 'assistant' || isEmptyAssistantMessage(lastCanonical));
                        applyCanonicalMessages((isError || missingCompletedReply) ? mergeCanonicalWithPartialAssistant(canonical.messages, preSendMessageCount, currentAssistant, hasOutput) : canonical.messages);
                    } else if (isError && !hasOutput) {
                        messages = messages.filter(m => m.id !== userMsg.id && m.id !== assistantId);
                        restoreSentDraft();
                    }
                    applyHistoryUsage(canonical);
                } catch {
                    if (serial === generation && isError && !hasOutput) {
                        messages = messages.filter(m => m.id !== assistantId && (!dropUserOnFail || m.id !== userMsg.id));
                        if (dropUserOnFail) restoreSentDraft();
                    }
                }
            };

            try {
                const streamResult = await streamV2ChatMessage(
                    conv.conversationId,
                    sentText,
                    {
                        onAccepted: (resumable, runId) => {
                            acceptedByHost = true;
                            if (runId && isCurrentConversation(sentConversationId, serial)) {
                                messages = messages.map(m => m.id === assistantId || m.id === userId ? { ...m, runId } : m);
                            }
                            if (quote) {
                                if (quotes.get(sentConversationId) === quote) quotes.delete(sentConversationId);
                                if (submitted && conversationDrafts.get(sentConversationId) === submitted) saveDraftForKey(sentConversationId, '', [], [], true);
                            }
                            if (!resumable && !controller.signal.aborted) legacyTurnReaders.add(controller);
                            if (options.replacement && isCurrentConversation(conv.conversationId, serial)) {
                                confirmEditIndex = null;
                                const selected = quotes.get(sentConversationId);
                                if (selected && (selected.seq === undefined || selected.seq >= options.replacement.fromSeq)) quotes.delete(sentConversationId);
                                messages = messages.filter(m => (m.seq !== undefined && m.seq < options.replacement!.fromSeq) || m.id === userId || m.id === assistantId);
                            }
                        },
                        ...liveStream.callbacks,
                        onTurnCompleted: (finalText, _turnUsage, outcome, turnAttachments, replyProgress) => {
                            if (serial !== generation) return;
                            sawTerminalEvent = true;
                            lastFailedPrompt = null;
                            liveStream.finishDeltas(finalText, outcome ? undefined : replyProgress);
                            if (outcome || turnAttachments?.length) {
                                updateAssistant(m => ({
                                    ...m,
                                    ...(outcome ? { outcome } : {}),
                                    ...(turnAttachments?.length ? { attachments: turnAttachments } : {}),
                                }));
                            }
                            streaming = false;
                            settleAtEnd();
                        },
                        onError: (msg, canonical) => {
                            if (serial !== generation) return;
                            sawTerminalEvent = true;
                            streamErrored = true;
                            liveStream.finishDeltas();
                            updateAssistant(interruptedReply);
                            canonicalError = canonical ?? null;
                            if (canonical?.recovery_action === 'configure_model'
                                || msg.includes('model_not_configured')
                                || msg.includes('no_model_configured')) {
                                needsModelConfig = true;
                            } else {
                                rememberFailedPrompt();
                            }
                            error = msg;
                        },
                    },
                    controller.signal,
                    {
                        keepRunningOnDisconnect: true,
                        modelId: selectedExecutionBackend === 'nola' ? (selectedModelId || undefined) : undefined,
                        modelSource: selectedExecutionBackend === 'nola' && selectedModelId ? resolveModelSource(selectedModelId) : undefined,
                        executionBackend: selectedExecutionBackend,
                        executionModel: selectedExecutionBackend !== 'nola' && selectedExternalModelId ? selectedExternalModelId : undefined,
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
                        applyRuntimeSnapshot(snap);
                        if (isActiveConversationPhase(snap.phase)) {
                            reconnectAfterSendConvId = conv.conversationId;
                        } else if (snap.phase === 'failed' && snap.last_error) {
                            streamErrored = true;
                            error = snap.last_error;
                            canonicalError = snap.last_error_detail ?? null;
                            rememberFailedPrompt();
                        }
                    } catch {
                        if (serial !== generation) return;
                        reconnectAfterSendConvId = conv.conversationId;
                    }
                }
                if (serial === generation && !reconnectAfterSendConvId) {
                    if (streamErrored) updateAssistant(interruptedReply);
                    const currentAssistant = messages.find(m => m.id === assistantId);
                    const ranSetWorkspace = Boolean(currentAssistant?.toolCalls?.some(tc => tc.name === 'set_workspace'));
                    if (preSendMessageCount === 0 || streamErrored || ranSetWorkspace) scheduleConversationListRefresh();
                    if (ranSetWorkspace) {
                        void getV2Conversation(conv.conversationId).then(updatedConv => {
                            if (serial === generation && active?.conversationId === conv.conversationId) {
                                const nextRoot = updatedConv.workspaceRoot ?? '';
                                conversationWorkspacePath = nextRoot;
                                active = { ...active, workspaceRoot: nextRoot || undefined };
                            }
                        }).catch(() => {});
                    }
                    const shouldFetchPlan = conversationPlan.enabled || conversationPlan.steps.length > 0 || conversationPlan.status !== 'idle';
                    // Core persists the answer and releases the run before turn_completed.
                    // Only edits need the new sequence numbers. A new turn or navigation
                    // cancels this read, so a late page cannot overwrite a newer reply.
                    if (sawTerminalEvent && !streamErrored && !hostSendsNext && !queueBusy
                        && !cancelling && currentAssistant && !isEmptyAssistantMessage(currentAssistant)) {
                        const refresh = new AbortController();
                        historyRequest = refresh;
                        void syncCanonicalAfterSend(shouldFetchPlan, false, false, refresh.signal).finally(() => {
                            if (historyRequest === refresh) historyRequest = null;
                        });
                    } else {
                        await syncCanonicalAfterSend(shouldFetchPlan, streamErrored, false);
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
                    const missingModel = (cause instanceof ApiError && (cause.code === 'model_not_configured' || cause.code === 'no_model_configured')) || msg.includes('model_not_configured') || msg.includes('no_model_configured');
                    if (acceptedByHost && !sawTerminalEvent) {
                        reconnectAfterSendConvId = conv.conversationId;
                    } else if (cause instanceof HostTransportError) {
                        // No admission receipt. Keep the draft and reconcile with
                        // Core on recovery, never resend an uncertain request.
                        restoreSentDraft();
                        messages = messages.filter(m => m.id !== userMsg.id && m.id !== assistantId);
                    } else if (isBusyConflict || missingModel) {
                        if (missingModel) needsModelConfig = true;
                        restoreSentDraft();
                        messages = messages.filter(m => m.id !== userMsg.id && m.id !== assistantId);
                        if (isBusyConflict) reconnectAfterSendConvId = conv.conversationId;
                    } else {
                        error = msg;
                        rememberFailedPrompt();
                        updateAssistant(interruptedReply);
                        await syncCanonicalAfterSend(true, true, true);
                    }
                }
            } finally {
                flushStreamDeltas();
                legacyTurnReaders.delete(controller);
                if (streamController === controller) streamController = null;
                if (serial === generation && !reconnectAfterSendConvId) {
                    if (streamErrored) updateAssistant(interruptedReply);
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
        if (serial !== generation || !active) return;
        if (reconnectAfterSendConvId) {
            if (active.conversationId === reconnectAfterSendConvId) void reconnectActiveTurn(reconnectAfterSendConvId, serial);
        } else void followQueue(active.conversationId, serial);
    }

    async function applyCommandState(id: string, serial: number, name: string) {
        const snap = await getV2ConversationRuntimeSnapshot(id);
        if (!isCurrentConversation(id, serial) || (runtimeSnapshot && snap.revision < runtimeSnapshot.revision)) return;
        applyRuntimeSnapshot(snap);
        const { control } = snap;
        if (name === '/thinking' || name === '/model') {
            reasoningEffort = normalizeV2ReasoningEffort(control.reasoning_effort);
            hasPerConversationReasoningOverride = reasoningEffort !== 'automatic';
        }
        if (name === '/model' && active) {
            selectedModelId = control.model_override || '';
            active = {...active, selectedModelId, selectedModelSource: resolveModelSource(selectedModelId)};
        }
        if (name === '/plan') conversationPlan = { ...conversationPlan, enabled: control.plan_mode };
        if (name === '/experts') selectedExperts = [...(control.draft_experts ?? [])];
        if (name === '/compact') await reloadActiveConversation(id, serial);
    }

    // Interpret commands only when the user submits the editor. Replayed,
    // queued and edited turns already contain their final, literal text.
    async function submitCommand(command: { name: string; argument: string }) {
        if (shielded || slashExecuting || loading || importingFiles) return;
        const { argument } = command;
        const item = findSlashCommand(command.name, knownCommands);
        const name = currentCommandName(command.name);
        if (name === '/btw' && active) { openSideQuestion(argument, true); return; }
        const running = streaming || cancelling || sending;
        if (!item || (!item.acceptsArgument && argument)) {
            pushToast(commandFeedback($locale, 'invalid'), 'error');
            return;
        }
        if (running && !allowsMidRun(item, argument)) {
            pushToast(commandFeedback($locale, 'busy'), 'error');
            return;
        }
        if (!active && item.requiresActiveConversation) {
            pushToast(commandFeedback($locale, 'selectConversation'), 'error');
            return;
        }
        closeSlashPicker();
        if (name === '/help') {
            draft = '/';
            saveDraftForKey(currentDraftKey());
            slashQuery = '';
            slashHighlightIdx = 0;
            slashPickerOpen = true;
            await focusComposerEnd();
            return;
        }
        const serial = generation;
        const original = draft, key = currentDraftKey(), revision = conversationDrafts.get(key);
        const current = () => serial === generation && draft === original && conversationDrafts.get(key) === revision;
        const consume = () => {
            if (!current()) return;
            draft = '';
            if (key !== currentDraftKey()) {
                conversationDrafts.delete(key);
                cancelNewDraftTimer();
                newDraft.write(null);
            }
            saveDraftForKey(currentDraftKey(), '', attachments, selectedExperts, true);
        };
        // Sent once the command is over. A reply lasts, and must not hold up the next command.
        let message: { text: string; quote?: typeof quotedMessage } | undefined;
        slashExecuting = true;
        try {
            if (name === '/now') {
                if (!argument) {
                    const head = queuedMessages[0];
                    if (head && !cancelling) await steerQueuedNow(head.id, consume);
                } else if (running) {
                    if (active && !cancelling) await enqueueActiveDraft('steer', argument);
                } else {
                    message = { text: argument, quote: quotedMessage };
                }
                return;
            }
            if (name === '/new') {
                if (!await confirmDiscardDraftIfNeeded(!!(attachments.length || selectedExperts.length)) || !current()) return;
            }
            if (!active && (name === '/goal' || name === '/plan' || (argument && (name === '/experts' || name === '/permissions' || name === '/model')))) {
                if (!await ensureActiveConversation(serial) || !current()) return;
            }
            const id = active?.conversationId;
            const res = await executeCoreSlashCommand({ conversationId: id, input: original, locale: $locale });
            if (serial !== generation || id !== active?.conversationId) return;
            if (!res.ok || res.kind === 'error') {
                pushToast(res.output || commandFeedback($locale, 'invalid'), 'error');
                return;
            }
            if (running && name === '/guide' && res.kind !== 'message') {
                pushToast(commandFeedback($locale, 'guideClosed'), 'error');
                return;
            }
            if (res.state_changed && id) {
                await applyCommandState(id, serial, name);
                if (!isCurrentConversation(id, serial)) return;
            }
            if (res.kind === 'message') {
                slashCommandResult = { title: res.title || name, output: res.output || '' };
                consume();
                return;
            }
            if (!current()) return;
            if (res.kind === 'prompt' || res.action === 'steer_now') {
                if (!res.prompt) { consume(); return; }
                if (!streaming && !sending && !cancelling) message = { text: res.prompt };
                else if (permissionBlocked || queueHasExtras) pushToast(commandFeedback($locale, 'busy'), 'error');
                else await enqueueActiveDraft('queue', res.prompt);
                return;
            }
            switch (res.action) {
                case 'new_conversation':
                    await createAndOpenFreshConversation(serial, current);
                    return;
                case 'open_conversation':
                    if (!res.argument) return;
                    consume();
                    await openCopiedConversation(res.argument);
                    if (res.output) pushToast(res.output, 'success');
                    return;
                case 'stop':
                    if (res.output) slashCommandResult = { title: res.title || name, output: res.output };
                    break;
                case 'open_search':
                    transcriptSearchQuery = res.argument || '';
                    transcriptSearchIndex = 0;
                    openTranscriptSearch();
                    break;
                case 'open_model_picker': {
                    const trigger = document.querySelector<HTMLButtonElement>('.runtime-picker-wrap > button');
                    if (trigger) trigger.click(); else openManagementTab('/models');
                    break;
                }
                case 'open_experts':
                    if (!expertPickerOpen) toggleExpertPicker();
                    break;
                case 'open_permissions':
                case 'open_resources':
                case 'open_goal':
                case 'toggle_plan':
                    inspectorTab = res.action === 'open_permissions' ? 'context' : res.action === 'open_resources' ? 'artifacts' : 'tasks';
                    inspectorOpen = true;
                    if (res.action === 'open_goal' && id && res.argument) {
                        goalInput = { owner: id, text: res.argument, consume };
                        return;
                    }
                    break;
                default:
                    pushToast(commandFeedback($locale, 'invalid'), 'error');
                    return;
            }
            consume();
        } catch (cause) {
            if (serial === generation) pushToast(errorMessage(cause), 'error');
        } finally {
            if (serial === generation) slashExecuting = false;
            if (message) void sendPrompt(message.text, attachments, undefined, { quote: message.quote });
        }
    }

    async function send() {
        if (shielded) return;
        if (hydratingControls && openingNewConversation) {
            const ready = openingNewConversation;
            const serial = generation;
            const owner = currentDraftKey();
            const submitted = conversationDrafts.get(owner);
            openingNewConversation = null;
            await ready;
            if (serial !== generation || managementContentSelected || error ||
                owner !== currentDraftKey() || submitted !== conversationDrafts.get(owner)) return;
        }
        if (loading || hydratingControls || permissionBlocked || modelSaving || slashExecuting) return;
        if (commandDraft) {
            await submitCommand(commandDraft);
            return;
        }
        if ((streaming || cancelling || hostSendsNext) && active) {
            await enqueueActiveDraft('queue');
            return;
        }
        if (setupBeforeFirstSend && (draft.trim() || attachments.length)) {
            if (importingFiles || loading || sending) return;
            saveDraftForKey(active?.conversationId ?? NEW_DRAFT_KEY, draft, attachments, selectedExperts, true);
            openManagementTab('/models');
            return;
        }
        const promptText = draft.startsWith('//') ? draft.slice(1) : draft;
        await sendPrompt(promptText, attachments, undefined, { quote: quotedMessage });
    }

    async function submitInteractionResponse(
        kind: 'permission' | 'question',
        requestId: string,
        sendFn: (convId: string) => Promise<void>,
    ) {
        if (!active || prompts[0]?.requestId !== requestId || permissionSubmitting || questionSubmitting) return;
        const convId = active.conversationId;
        const serial = generation;
        if (kind === 'permission') permissionSubmitting = true;
        else questionSubmitting = true;
        error = '';
        try {
            await sendFn(convId);
            if (isCurrentConversation(convId, serial)) {
                // A long question stops the view at its heading. The answer sends it on.
                if (interactionVisible) isPinnedToBottom = true;
                resolvePrompt(requestId);
                settleAtEnd();
            }
        } catch (cause) {
            if (isCurrentConversation(convId, serial)) {
                if (cause instanceof ApiError && [404, 409, 410].includes(cause.status)) {
                    try {
                        const current = await getV2ConversationRuntimeSnapshot(convId);
                        if (!isCurrentConversation(convId, serial)) return;
                        restorePrompts(current);
                    } catch (refreshError) {
                        if (isCurrentConversation(convId, serial)) reportChatError(refreshError);
                        return;
                    }
                    setStatusNotice(t($locale, 'chatPermission.inactive'), 4000);
                } else {
                    reportChatError(cause);
                }
            }
        } finally {
            if (serial === generation) {
                if (kind === 'permission') permissionSubmitting = false;
                else questionSubmitting = false;
            }
        }
    }

    async function handlePermissionDecision(requestId: string, decision: V2PermissionResolution) {
        await submitInteractionResponse('permission', requestId, convId => respondV2Permission(convId, requestId, decision));
    }

    async function handleQuestionAnswer(requestId: string, answer: string | null) {
        await submitInteractionResponse('question', requestId, convId => respondV2UserInput(convId, requestId, answer));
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

    async function handleSurfaceInteraction(interaction: UiInteraction, requestId: string, submittedAtMs: number): Promise<UiSubmissionOutcome> {
        if (!active) return { status: 'rejected', message: t($locale, 'chatPage.noSession') };
        const convId = active.conversationId, serial = generation;
        // A click that only changes the interface starts no reply, so it also works while one arrives.
        const local = interaction.action?.local === true;
        if (!local) {
            if (sending || streaming || cancelling || surfaceCommitConversation !== null) {
                return { status: 'rejected', message: t($locale, 'chatPage.surfaceBusy') };
            }
            surfaceCommitConversation = convId;
        }
        const result = await submitV2UiInteraction(convId, interaction, requestId, submittedAtMs)
            .finally(() => { if (!local) surfaceCommitConversation = null; });
        if (!isCurrentConversation(convId, serial)) return result.outcome;
        if (result.snapshot) replaceSurfaceSnapshot(result.snapshot);
        if (result.outcome.status === 'committed' && result.actionId) {
            const summary = result.summary || result.actionId;
            const uiAction: V2UiActionPayload = result.uiAction ?? { actionId: result.actionId, surfaceId: interaction.identity.surface_id, dataModel: {}, summary };
            void sendPrompt(uiAction.summary, [], uiAction, { preserveDraft: true });
        }
        return result.outcome;
    }

    async function copyMessage(msg: V2Message, visibleText: string) {
        if (!visibleText.trim() || !messages.includes(msg)) return;
        if (!await copyTextToClipboard(visibleText)) { pushToast(t($locale, 'chatPage.copyFailed'), 'error'); return; }
        const prevTimer = copyTimers.get(msg.id);
        if (prevTimer !== undefined) clearTimeout(prevTimer);
        copiedMessageIds = { ...copiedMessageIds, [msg.id]: true };
        copyTimers.set(msg.id, setTimeout(() => {
            copyTimers.delete(msg.id);
            const next = { ...copiedMessageIds };
            delete next[msg.id];
            copiedMessageIds = next;
        }, 1800));
    }

    const isCurrentConversation = (convId: string, serial: number) => !handoff.locked && serial === generation && active?.conversationId === convId;
    const requestEditAndResend = (index: number) => { if (!streaming && !sending && active) confirmEditIndex = confirmEditIndex === index ? null : index; };

    async function replaceMessage(msg: V2Message, text: string) {
        if (streaming || sending || !active) return;
        const latestUser = messages.slice().reverse().find(item => item.role === 'user');
        if (msg.seq === undefined || latestUser?.seq === undefined) { error = t($locale, 'chatConversations.invalidResponse'); return; }
        await sendPrompt(text, msg.attachments ?? [], undefined, {
            preserveDraft: true, experts: msg.expertMentions ?? [], replacement: { fromSeq: msg.seq, latestUserSeq: latestUser.seq },
        });
    }

    async function regenerateFrom(index: number) {
        if (streaming || sending || !active) return;
        const convId = active.conversationId, serial = generation;
        const msg = messages.slice(0, index).reverse().find(item => item.role === 'user');
        if (!msg) return;
        let lastAssistantIndex = -1;
        for (let i = messages.length - 1; i >= 0; i--) {
            if (messages[i].role === 'assistant') { lastAssistantIndex = i; break; }
        }
        const hasLaterTurns = (lastAssistantIndex >= 0 && index < lastAssistantIndex) ||
            messages.slice(index + 1).some(item => item.role === 'user' || item.role === 'assistant');
        if (hasLaterTurns && confirmation && !await confirmation.ask({
            title: t($locale, 'chatInspector.regenerate'), description: t($locale, 'chatInspector.regenerateTruncateConfirm'),
            confirmLabel: t($locale, 'chatInspector.regenerate'), destructive: true,
        })) return;
        if (!isCurrentConversation(convId, serial) || streaming || sending) return;
        await replaceMessage(msg, msg.content);
    }

    async function retryFailedTurn() {
        if (streaming || sending || hydratingControls || permissionBlocked) return;
        const failed = lastFailedPrompt;
        if (failed?.retryDraft) { if (canRetryError) await send(); return; }
        const userIdx = findLastUserMessageIndex();
        const userMsg = userIdx >= 0 ? messages[userIdx] : null;
        if (active && userMsg && typeof userMsg.seq === 'number' && (!failed || userMsg.content === failed.text)) {
            lastFailedPrompt = null; await regenerateFrom(userIdx + 1); return;
        }
        if (failed) {
            lastFailedPrompt = null; error = '';
            const preserveCurrentDraft = draft.trim().length > 0 && draft.trim() !== failed.text;
            if (!preserveCurrentDraft && failed.experts.length && selectedExperts.length === 0) selectedExperts = [...failed.experts];
            await sendPrompt(failed.text, failed.attachments, failed.uiAction, { preserveDraft: preserveCurrentDraft, experts: failed.experts });
            return;
        }
        if (userMsg) await regenerateFrom(userIdx + 1);
    }

    function onComposerKeydown(event: KeyboardEvent) {
        if (shielded) { event.preventDefault(); return; }
        const composing = isImeComposingKeyEvent(event, lastCompositionEndMs);
        if (composing) return;
        if (slashPickerOpen && filteredSlashCommands.length > 0) {
            const isDisabled = (cmd: SlashCommandItem) => Boolean(cmd.requiresActiveConversation && !active);
            const step = (delta: 1 | -1) => {
                for (let i = 1, n = filteredSlashCommands.length; i <= n; i++) {
                    const nextIdx = (slashHighlightIdx + delta * i + n) % n;
                    if (isDisabled(filteredSlashCommands[nextIdx])) continue;
                    slashHighlightIdx = nextIdx;
                    void tick().then(() => slashPopupEl?.querySelector('.highlighted')?.scrollIntoView({block: 'nearest'}));
                    return;
                }
            };
            if (event.key === 'Escape') { event.preventDefault(); closeSlashPicker(); return; }
            if (event.key === 'ArrowDown' || event.key === 'ArrowUp') { event.preventDefault(); step(event.key === 'ArrowDown' ? 1 : -1); return; }
            if ((event.key === 'Enter' || event.key === 'Tab') && !event.shiftKey && !composing) {
                const candidate = filteredSlashCommands[slashHighlightIdx];
                const target = candidate && !isDisabled(candidate) ? candidate : filteredSlashCommands.find(c => !isDisabled(c));
                if (target) {
                    event.preventDefault();
                    if (event.key === 'Tab' && target.command !== '/btw') void writeSlashCommand(target);
                    else if (target.command === '/now' && commandDraft?.name === '/now') {
                        if (cachedSendShortcut === 'mod_enter' && !(event.metaKey || event.ctrlKey)) closeSlashPicker();
                        else void send();
                    } else void selectSlashCommand(target);
                    return;
                }
            }
        }
        if (expertPickerOpen) {
            if (event.key === 'Escape') { event.preventDefault(); closeExpertPicker(); return; }
            if ((event.key === 'ArrowDown' || event.key === 'ArrowUp') && filteredExperts.length > 0) {
                event.preventDefault();
                expertHighlightIdx = (expertHighlightIdx + (event.key === 'ArrowDown' ? 1 : -1) + filteredExperts.length) % filteredExperts.length;
                scrollHighlightedExpertIntoView();
                return;
            }
            if (event.key === 'Enter' && !event.shiftKey && !composing) {
                event.preventDefault();
                // An unfinished mention must not submit the surrounding draft.
                if (expertDirectoryRequest || !filteredExperts.length) return;
                const target = filteredExperts[expertHighlightIdx] ?? filteredExperts[0];
                if (target) selectExpert(target);
                return;
            }
        }
        if (event.key === 'Enter' && !composing) {
            if (cachedSendShortcut === 'mod_enter' ? (event.metaKey || event.ctrlKey) : !event.shiftKey) {
                event.preventDefault();
                void send();
            }
        }
    }

    function handleSelectWelcomePrompt(prompt: string) {
        if (shielded) return;
        draft = prompt;
        saveDraftForKey(currentDraftKey());
        void focusComposerEnd();
    }

    // Desktop management pages share the chat shell. Probing external CLIs
    // from that hidden shell can unpack their runtimes just to open Settings.
    let pendingChatSources = false;
    function loadChatSources() {
        if (!isConversationTabActive || (pickerEntry && pickingHandoff && !active)) {
            pendingChatSources = true;
            return;
        }
        pendingChatSources = false;
        void ensureToolsetsLoaded();
        void ensureExpertsLoaded();
        return Promise.all([refreshModelChoices(), refreshBotChoices(), refreshHostIdentity()]);
    }

    /**
     * Bring the open conversation up to date with Core without reopening it.
     * Another module may have changed its Bot, model, sources or permissions,
     * and an automation or another client may have added a turn.
     */
    async function syncActiveConversation() {
        const id = active?.conversationId, serial = generation;
        if (!id) return;
        const [conv, snap, page] = await Promise.all([
            getV2Conversation(id), getV2ConversationRuntimeSnapshot(id), refreshMessages(id),
        ]);
        if (!isCurrentConversation(id, serial) || conversationHeld()) return;
        active = conv;
        conversationWorkspacePath = conv.workspaceRoot ?? '';
        applyRuntimeSnapshot(snap);
        if (handoff.locked) return;
        const backend = normalizeExecutionBackendId(conv.executionBackend);
        selectedExecutionBackend = backend;
        // Empty means automatic. Naming a model here would pin the conversation to it on the next send.
        if (backend === 'nola') selectedModelId = snap.control.model_override || conv.selectedModelId || '';
        else selectedExternalModelId = conv.selectedModelId || selectedExternalModelId;
        reasoningEffort = normalizeV2ReasoningEffort(snap.control.reasoning_effort);
        hasPerConversationReasoningOverride = reasoningEffort !== 'automatic';
        if (!toolsetSaving) activeToolsetIds = [...(snap.control.active_toolset_ids ?? [])];
        if (page.eventSequence !== historySequence) applyCanonicalMessages(page.messages);
        applyHistoryUsage(page);
        if (isActiveConversationPhase(snap.phase)) {
            if (snap.live_turn && !messages.some(m => m.streaming)) appendLiveTurn(snap.live_turn, conv);
            void reconnectActiveTurn(id, serial);
        } else void followQueue(id, serial);
    }
    const conversationHeld = () => streaming || sending || loading || hydratingControls || modelSaving
        || (!!active && permissionChanges.has(active.conversationId)) || queueBusy || awaitingNext || cancelling || recoveringError || handoff.locked || !!streamController || !!historyRequest;

    onCoreChange(['models', 'settings'], loadChatSources);
    onCoreChange(['agents'], () => Promise.all([refreshBotChoices(), expertsLoaded ? ensureExpertsLoaded(true) : undefined]));
    onCoreChange(['capabilities'], () => { if (toolsetsLoaded) return ensureToolsetsLoaded(true); });
    onCoreChange(
        ['conversation_state', 'conversations', 'activity', 'models', 'agents', 'permissions', 'data_sources', 'goals'],
        syncActiveConversation,
        () => !!active && conversationHeld(),
    );

    onMount(() => {
        const listeners: Array<[string, EventListener]> = [
            ['pagehide', () => {
                flushAllDraftSyncTimers(true);
                if (active && !shielded && dirtyDrafts.has(active.conversationId)) {
                    try {
                        sessionStorage.setItem(pendingDraftKey(active.conversationId), String(runtimeSnapshot?.control.updated_at_ms ?? 0));
                    } catch { /* Storage unavailable. */ }
                }
                handoff.dispose();
            }],
            ['pageshow', event => {
                if ((event as PageTransitionEvent).persisted && active) {
                    handoff.bind(active.conversationId, true);
                    void handoff.refresh();
                }
            }],
            ['focus', () => handoff.show(isConversationTabActive)],
            [workspaceContentNavigationEvent, event => {
                if (!(event instanceof CustomEvent) || typeof event.detail !== 'string') return;
                const target = new URL(event.detail, window.location.origin);
                if (target.pathname === '/chat' && target.searchParams.get('handoff') === 'select' && canPickHandoff) {
                    event.preventDefault();
                    pickingHandoff = true;
                    return;
                }
                if (target.pathname !== '/chat') { event.preventDefault(); openManagementTab(target.pathname + target.search + target.hash); }
            }],
            ['nola:models-updated', () => { void loadChatSources(); }],
            ['nola:bots-updated', event => {
                void conversationManager?.refresh();
                const detail = event instanceof CustomEvent ? (event.detail as {
                    deletedBotId?: string;
                    bot?: {
                        id: string; name: string; avatar_color?: string | null; avatar_image?: string | null;
                        execution_backend?: string | null; model_override?: string | null;
                        reasoning_effort?: string | null; permission_profile?: string | null;
                        enabled?: boolean;
                    };
                } | undefined) : undefined;
                if (detail?.deletedBotId && active?.botId === detail.deletedBotId) {
                    active = { ...active, botId: undefined, botName: undefined, botAvatarColor: undefined, botAvatarImage: undefined, botModelOverride: undefined };
                    return;
                }
                if (detail?.bot && active?.botId === detail.bot.id) {
                    const nextBackend = detail.bot.execution_backend ? normalizeExecutionBackendId(detail.bot.execution_backend) : 'nola';
                    const nextModel = detail.bot.model_override?.trim() || '';
                    const nextEffort = detail.bot.reasoning_effort?.trim() || 'automatic';
                    active = {
                        ...active,
                        botName: detail.bot.name,
                        botAvatarColor: detail.bot.avatar_color ?? undefined,
                        botAvatarImage: detail.bot.avatar_image ?? undefined,
                        executionBackend: nextBackend,
                        botModelOverride: nextModel || undefined,
                        selectedModelId: nextModel,
                    };
                    selectedExecutionBackend = nextBackend;
                    if (nextBackend !== 'nola') {
                        selectedExternalModelId = nextModel;
                    } else {
                        selectedModelId = nextModel;
                    }
                    const validEfforts = new Set<V2ReasoningEffort>(['automatic', 'none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max']);
                    reasoningEffort = validEfforts.has(nextEffort as V2ReasoningEffort)
                        ? (nextEffort as V2ReasoningEffort)
                        : 'automatic';
                    const botPerm = detail.bot.permission_profile;
                    if (botPerm === 'workspace_auto' || botPerm === 'cautious' || botPerm === 'allow_all') {
                        permissionProfile = botPerm;
                    }
                }
            }],
            ['nola:preferences-changed', () => {
                cachedSendShortcut = readWebPreferences().sendShortcut;
                enabledExternalModelIds = readEnabledExternalModelIds();
                // A new chat follows the defaults until its engine is chosen by hand.
                if (!active && !newChatRuntimeTouched) applyBackendPrefs(undefined, true);
            }],
            [openChatWithPromptEvent, event => {
                if (!(event instanceof CustomEvent) || !event.detail || typeof event.detail !== 'object') return;
                const detail = event.detail as OpenChatWithPromptDetail;
                if (typeof detail.prompt !== 'string' || !detail.prompt.trim()) return;
                event.preventDefault();
                if (detail.newConversation) startNewChat(); else handleSelectContentTab(conversationTabKey);
                handleSelectWelcomePrompt(detail.prompt);
            }],
        ];
        const updateHandoffVisibility = () => {
            if (document.hidden && handoff.owned) flushAllDraftSyncTimers(true);
            handoff.show(isConversationTabActive);
        };
        document.addEventListener('visibilitychange', updateHandoffVisibility);
        for (const [ev, fn] of listeners) window.addEventListener(ev, fn);

        let disposed = false;
        const bootGeneration = generation;
        const bootCurrent = () => !disposed && !bootController.signal.aborted && generation === bootGeneration;
        void (async () => {
            const url = new URL(window.location.href);
            const requestedId = url.searchParams.get('conversation');
            const initialContent = url.searchParams.get('content'), initialPrompt = url.searchParams.get('prompt');
            try {
                // The URL opens the picker only. It never grants a lease or
                // loads a chat, even if a conversation ID accompanies it.
                if (pickerEntry) {
                    window.history.replaceState(window.history.state, '', '/chat');
                    await restoreDraftForKey(NEW_DRAFT_KEY);
                    return;
                }
                if (initialContent) openManagementTab(initialContent);
                void loadChatSources();
                loadingIndicatorTimer = setTimeout(() => {
                    if (bootCurrent() && loading) showLoadingIndicator = true;
                }, 150);
                const conv = requestedId
                    ? await getV2Conversation(requestedId, bootController.signal)
                    : url.searchParams.get('new') === '1' ? null : (await listV2Conversations(bootController.signal))[0];
                if (!bootCurrent()) return;
                if (conv) {
                    const ready = openConversation(conv, Boolean(initialContent));
                    const serial = generation;
                    await ready;
                    if (disposed || !isCurrentConversation(conv.conversationId, serial)) return;
                } else {
                    await restoreDraftForKey(NEW_DRAFT_KEY);
                    if (!bootCurrent()) return;
                }
                if (initialPrompt) handleSelectWelcomePrompt(initialPrompt);
            } catch (cause) {
                if (!bootCurrent()) return;
                if (requestedId) {
                    unavailableConversationId = requestedId;
                    syncUrl(requestedId);
                    return;
                }
                await restoreDraftForKey(NEW_DRAFT_KEY);
                if (bootCurrent()) reportChatError(cause);
            } finally {
                if (bootCurrent()) {
                    clearTimeout(loadingIndicatorTimer);
                    showLoadingIndicator = false;
                    loading = false;
                }
            }
        })();

        return () => {
            disposed = true; bootController.abort();
            expertDirectoryRequest?.abort();
            ++modelRequest;
            ++hostRequest;
            for (const [ev, fn] of listeners) window.removeEventListener(ev, fn);
            for (const reader of legacyTurnReaders) reader.abort();
            legacyTurnReaders.clear();
            document.removeEventListener('visibilitychange', updateHandoffVisibility);
            cancelPendingScroll(); leaveConversation(); flushAllDraftSyncTimers();
            handoff.dispose();
            if (statusNoticeTimer !== undefined) { clearTimeout(statusNoticeTimer); statusNoticeTimer = undefined; }
            if (conversationListRefreshTimer !== undefined) { clearTimeout(conversationListRefreshTimer); conversationListRefreshTimer = undefined; }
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
        modelsComplete={modelCatalog === 'complete'}
        {offModels}
        bots={botChoices}
        bot={activeBot}
        hasMessages={messages.length > 0}
        needsModel={showModelSetup}
        {externalBackends}
        {enabledExternalModelIds}
        disabled={streaming || loading || hydratingControls || modelSaving}
        onSelectBot={botId => void chooseBot(botId)}
        onSelectNolaModel={modelId => void (selectedExecutionBackend === 'nola' ? handleModelChange(modelId) : selectBackend('nola', modelId))}
        onSelectExternal={(backend, modelId) => void selectBackend(backend, modelId)}
        onSelectReasoningEffort={effort => void handleReasoningEffortChange(effort)}
        onConfigureModels={() => openManagementTab('/models')}
        onManage={target => openManagementTab('/' + target)}
        onPicked={() => { if (viewportWidth > 760) composerEl?.focus({ preventScroll: true }); }}
    />
{/snippet}

<svelte:window
    bind:innerWidth={viewportWidth}
    onclick={event => {
        const target = event.target;
        if (!(target instanceof Node)) return;
        if (accessOpen && !accessPanel?.contains(target) && !accessButton?.contains(target)) accessOpen = false;
        if (slashPickerOpen && !slashPopupEl?.contains(target) && !composerEl?.contains(target) && !(target instanceof Element && target.closest('.composer-slash-btn'))) closeSlashPicker();
        if (expertPickerOpen && !expertPopupEl?.contains(target) && !expertToggleBtnEl?.contains(target) && !composerEl?.contains(target)) closeExpertPicker();
    }}
    onkeydown={event => {
        if (event.defaultPrevented || pickingHandoff) return;
        if (runShortcut(event)) { event.preventDefault(); return; }
        if (shielded) return;
        if (event.key === 'Escape') {
            if (accessOpen) { event.preventDefault(); accessOpen = false; accessButton?.focus(); }
            else if (slashPickerOpen) { event.preventDefault(); closeSlashPicker(true); }
            else if (expertPickerOpen) { event.preventDefault(); closeExpertPicker(true); }
            else if (transcriptSearchOpen) { event.preventDefault(); closeTranscriptSearch(); }
            else if (confirmEditIndex !== null) { event.preventDefault(); confirmEditIndex = null; }
            else if (streaming && !cancelling && !isImeComposingKeyEvent(event, lastCompositionEndMs) && event.target === composerEl) { event.preventDefault(); void cancelActiveRun(); }
        } else if (
            (event.key === 'PageUp' || event.key === 'ArrowUp' || event.key === 'Home')
            && !event.metaKey && !event.ctrlKey && !event.altKey && isPinnedToBottom && lastScrollTop > 0
        ) {
            const target = event.target as HTMLElement | null;
            if (!target || (!['INPUT', 'TEXTAREA', 'SELECT'].includes(target.tagName) && !target.isContentEditable)) {
                disengageFollowForUserScroll();
            }
        }
    }}
/>
<svelte:head><title>{activeTabTitle} — Nola</title></svelte:head>
<CommandPalette bind:this={palette} commands={paletteCommands} chats={paletteChats} />
{#key handoff.locked}<ConfirmationDialog bind:this={confirmation} />{/key}
{#if pickingHandoff}
    <ChatHandoffPicker hostName={hostDisplayName} ownedId={handoff.owned ? active?.conversationId : undefined}
        onclose={closeHandoffPicker} onacquire={acquireSelection} />
{/if}
{#if active && !shielded && sideQuestion !== null}
    {#key active.conversationId}
        <ChatSideQuestion
            id={active.conversationId}
            question={sideQuestion}
            onclose={() => { sideQuestion = null; }}
            onpromote={async (promotedId, title) => {
                await openCopiedConversation(promotedId, title);
            }}
        />
    {/key}
{/if}
{#if expertManagerOpen && ExpertRoomManagerView}
    <ExpertRoomManagerView
        open={expertManagerOpen}
        conversationId={active?.conversationId ?? null}
        attachedRoomId={attachedRoom?.id ?? null}
        onclose={async () => {
            expertManagerOpen = false;
            await tick();
            if (!expertManagerOpen) expertToggleBtnEl?.focus({ preventScroll: true });
        }}
        onupdated={(nextExperts, nextRooms) => {
            expertDirectoryRequest?.abort();
            expertDirectoryRequest = undefined;
            expertDirectoryFailed = false;
            availableExperts = nextExperts;
            availableRooms = nextRooms;
            expertsLoaded = true;
        }}
        onattachRoom={room => {
            attachedRoom = room;
        }}
    />
{/if}

{#snippet folderIcon(size = 14)}
    <PrototypeIcon name="folder" size={size} />
{/snippet}

{#snippet latestButton()}
    <button type="button" class="scroll-latest-btn" bind:offsetWidth={jumpWidth} class:pending={!!interactionLabel} aria-label={jumpLabel} title={jumpLabel} onclick={jumpToLatestFromButton}>
        {#if interactionLabel}<span role="status">{interactionLabel}</span>{/if}
        <svg aria-hidden="true" width="1em" height="1em" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 5v14M5 12l7 7 7-7" /></svg>
    </button>
{/snippet}

{#snippet dispatchPill()}
    {#if active && openDispatch}
        <button type="button" class="composer-context-pill dispatch-pill" data-tone={openDispatch.tone} data-testid="composer-dispatch"
            onclick={() => { inspectorTab = 'tasks'; inspectorOpen = true; }}>
            <span class="dispatch-dot" aria-hidden="true"></span>
            {t($locale, 'chatInspector.orchestrationTitle')}
            <span class="dispatch-state">{openDispatch.count ?? openDispatch.status}</span>
        </button>
    {/if}
{/snippet}

{#snippet composerContext()}
    <div class="composer-context-bar">
        {#if !$hostOffline}
        <button type="button" class="composer-context-pill workspace-pill-btn"
            aria-label={t($locale, 'chatWorkspace.title') + (activeWorkspaceDisplay ? ' · ' + activeWorkspaceDisplay : '')}
            title={activeWorkspaceFullPath || t($locale, 'chatWorkspace.title')} disabled={draftToolsDisabled || streaming} onclick={openWorkspacePicker}>
            {@render folderIcon(13.5)}
            <span class="workspace-pill-label">{activeWorkspaceDisplay || t($locale, 'chatWorkspace.title')}</span>
            {#if hostWorkspaceIsScratch}<span class="workspace-sandbox-tag">{t($locale, 'chatWorkspace.sandboxBadge')}</span>{/if}
        </button>
        {/if}
        <div class="composer-permission-anchor">
            <button type="button" class="composer-context-pill permission-control" bind:this={accessButton}
                class:active={accessOpen} class:unrestricted={selectedExecutionBackend === 'nola' && permissionProfile === 'allow_all'}
                aria-expanded={accessOpen} aria-label={[t($locale, 'securityPolicy.mode.label'), accessSummary].join(' · ')}
                title={accessSummary} disabled={loading} onclick={toggleAccess}>
                <svg class="permission-icon" aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
                    <path d="M12 3 4 6v6c0 4.5 4 7.5 8 9 4-1.5 8-4.5 8-9V6Z" />
                    {#if permissionProfile === 'allow_all'}
                        <path d="M12 8v4m0 3v.1" />
                    {:else if permissionProfile === 'cautious'}
                        <rect x="9" y="11" width="6" height="5" rx="1" /><path d="M10 11V9a2 2 0 0 1 4 0v2" />
                    {:else if permissionProfile}
                        <path d="m8.5 12 2.5 2.5 4.5-5" />
                    {/if}
                </svg>
                <span class="permission-name">{accessLabel}</span>
                {#if selectedExecutionBackend === 'nola'}
                    <span class="permission-extra" aria-hidden="true">·</span>
                    <span class="set-name" class:missing={toolsetMissing}>{selectedSetNames[0] ?? toolsetSummary}</span>
                    {#if selectedSetNames.length > 1}<span class="permission-extra">+{selectedSetNames.length - 1}</span>{/if}
                {/if}
            </button>
            {#if accessOpen}
                <div class="toolset-popover" bind:this={accessPanel} transition:fly={{ y: 6, duration: 150 }}>
                    <label class="access-mode">
                        {t($locale, 'securityPolicy.mode.label')}
                        <select class="toolbar-select" aria-label={t($locale, 'securityPolicy.mode.label')}
                            value={permissionChange?.profile ?? permissionProfile ?? ''}
                            disabled={permissionSaving || permissionReadFailed || loading || hydratingControls || slashExecuting || (sending && !streaming) || (!active && conversationWriting)}
                            onchange={e => void handlePermissionModeChange(e.currentTarget.value as V2PermissionProfile)}>
                            {#if !permissionProfile}<option value="" disabled>{t($locale, 'securityPolicy.mode.label')}</option>{/if}
                            {#each PERMISSION_PROFILE_MODES as mode}<option value={mode}>{permissionName(mode)}</option>{/each}
                        </select>
                    </label>
                    {#if selectedExecutionBackend === 'nola'}
                    <details bind:open={setsExpanded}>
                        <summary class="disclosure-toggle">
                            <span>
                                {t($locale, 'customTools.chatToolsetsLabel')}
                                <small>{toolsetSummary}</small>
                                {#if hasReadOnlySet}<small>{t($locale, 'customTools.readOnly')}</small>{/if}
                            </span>
                        </summary>
                        {#if toolsetMissing}<p class="toolset-note missing" role="status">{t($locale, 'customTools.missingHint')}</p>{/if}
                        <button type="button" class="toolset-popover-item" class:selected={activeToolsetIds.length === 0}
                            aria-pressed={activeToolsetIds.length === 0} disabled={toolsetSaving || streaming || sending || loading || hydratingControls}
                            onclick={() => { void updateActiveToolsets([]); accessOpen = false; }}>
                            <span class="toolset-popover-title">{t($locale, 'customTools.inherit')}</span>
                        </button>
                        {#if toolsetsLoadFailed}
                            <div class="settings-recovery" role="alert">
                                <span>{t($locale, 'settings.readFailed')}</span>
                                <button type="button" onclick={() => void ensureToolsetsLoaded(true)}>{t($locale, 'chatOverview.retry')}</button>
                            </div>
                        {:else if availableToolsets.length === 0}
                            <div class="toolset-popover-empty">{t($locale, 'customTools.chatToolsetsEmpty')}</div>
                        {:else}
                            {#each availableToolsets as ts (ts.id)}
                                {@const tsDesc = localizedChatToolset(ts, 'desc')}
                                <button type="button" class="toolset-popover-item" class:selected={activeToolsetIds.includes(ts.id)}
                                    aria-pressed={activeToolsetIds.includes(ts.id)} disabled={toolsetSaving || streaming || sending || loading || hydratingControls}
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
                    {/if}
                </div>
            {/if}
        </div>
        <button bind:this={expertToggleBtnEl} type="button" class="composer-context-pill" class:active={expertPickerOpen}
            disabled={draftToolsDisabled} aria-expanded={expertPickerOpen} aria-label={t($locale, 'chatInspector.mentionExpert')} onclick={toggleExpertPicker}>
            <span class="context-at" aria-hidden="true">@</span>
            <span class="expert-label">{t($locale, 'rooms.experts')}</span>
        </button>
        {#if viewportWidth > 760}{@render dispatchPill()}{/if}
    </div>
{/snippet}

<div class="chat-shell" class:sidebar-collapsed={!sidebarOpen} style:--sidebar-width="{panelLayout.sidebar}px">
    <aside id="chat-sidebar-panel" class="chat-sidebar" inert={!sidebarOpen} aria-label={t($locale, 'chatInspector.list.conversations')}>
        <div class="sidebar-top">
            <button type="button" class="icon-btn sidebar-toggle" title={t($locale, 'shell.toggleSidebar')} aria-label={t($locale, 'shell.toggleSidebar')} aria-expanded={sidebarOpen} onclick={() => (sidebarOpen = !sidebarOpen)}>
                <PrototypeIcon name="sidebar" size={16} />
            </button>
            <button type="button" class="icon-btn new-conversation" data-conversation-nav title={t($locale, 'shell.conversations.new')} aria-label={t($locale, 'shell.conversations.new')} disabled={conversationWriting} aria-busy={conversationWriting} onclick={createFromSidebar}>
                <PrototypeIcon name="edit" size={16} />
            </button>
        </div>

        <DesktopPluginNavigation
            selectedPath={selectedContentTab?.kind === 'page' ? selectedContentTab.path : ''}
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
            onopen={openManagementTab}
        />

        <div class="sidebar-body">
            {#if !pickerEntry || active || !pickingHandoff || viewportWidth > 760}
            <ChatConversationManager
                    bind:this={conversationManager}
                    bind:writing={conversationWriting}
                    layout="sidebar"
                    oncommands={() => palette?.toggle()}
                    onhandoff={canPickHandoff ? () => { pickingHandoff = true; } : undefined}
                    hostName={hostDisplayName}
                    activeLocked={shielded ? true : handoff.available ? false : undefined}
                    activeId={active?.conversationId ?? null}
                    highlightSelection={!managementContentSelected}
                    {generation}
                    creationPermissionProfile={requestedNewProfile}
                    busy={streaming}
                    hasMessages={messages.length > 0}
                    onselect={(conv, created) => created ? void openNewConversation(conv) : void openConversation(conv)}
                    onchange={ev => {
                        if (ev.type === 'deleted') {
                            cancelDraftWrites(ev.conversationId);
                            conversationDrafts.delete(ev.conversationId);
                            quotes.delete(ev.conversationId);
                            dirtyDrafts.delete(ev.conversationId);
                            interruptedDrafts.delete(ev.conversationId);
                            permissionChanges.delete(ev.conversationId);
                            draftSyncedMetaSigs.delete(ev.conversationId);
                            if (ev.conversationId === active?.conversationId) {
                                beginConversation(null);
                                permissionProfile = defaultPermissionProfile;
                                syncUrl(null);
                            }
                            conversationMessageCache.delete(ev.conversationId);
                            suspendedAnswers.delete(ev.conversationId);
                        } else if ((ev.type === 'renamed' || ev.type === 'refreshed') && ev.conversation && ev.conversationId === active?.conversationId) {
                            active = ev.conversation;
                        }
                    }}
                />
            {/if}
        </div>

        {#if sidebarOpen && notices().length}
            <div class="sidebar-notices">{#each notices() as notice (notice)}{@render notice(true)}{/each}</div>
        {/if}
        <footer class="sidebar-footer">
            <button type="button" class="sidebar-action sidebar-footer-item"
                class:active={selectedContentTab?.kind === 'page' && selectedContentTab.path.startsWith('/activity')}
                title={t($locale, utilityDestinations.activity.labelKey)} data-testid="sidebar-activity"
                onclick={() => openManagementTab(utilityDestinations.activity.path)}>
                <PrototypeIcon name={utilityDestinations.activity.icon} size={16} />
                <span>{t($locale, utilityDestinations.activity.labelKey)}</span>
                <CountBadge count={$newsCount} />
            </button>
            <button type="button" class="sidebar-action sidebar-footer-item"
                class:active={selectedContentTab?.kind === 'page' && isConnectionsPage(selectedContentTab.path)}
                title={t($locale, 'settings.connections.tabTitle')} aria-label={t($locale, 'settings.connections.tabTitle')}
                data-testid="sidebar-connections"
                onclick={() => openManagementTab(connectionHref())}>
                <PrototypeIcon name={utilityDestinations.connections.icon} size={16} />
                <span>{t($locale, 'settings.connections.tabTitle')}</span>
            </button>
            <button type="button" class="sidebar-action sidebar-footer-item"
                class:active={selectedContentTab?.kind === 'page' && selectedContentTab.path.startsWith('/settings')}
                title={t($locale, 'shell.settings')} aria-label={t($locale, 'shell.settings')}
                onclick={() => openManagementTab('/settings?section=general')}>
                <PrototypeIcon name="settings" size={16} />
                <span>{t($locale, 'shell.settings')}</span>
            </button>
        </footer>
        {#if sidebarOpen && viewportWidth > 760}
            <PanelResizeHandle label={t($locale, 'shell.resizeSidebar')} controls="chat-sidebar-panel"
                value={panelLayout.sidebar} min={220} max={panelLayout.sidebarMax} defaultValue={layoutDefaults.sidebar}
                onchange={next => setWorkspaceWidth('sidebar', next)} />
        {/if}
    </aside>

    <main id="page-main" tabindex="-1" class="chat-main">
        {#if !sidebarOpen}{#each notices() as notice (notice)}{@render notice(false)}{/each}{/if}
        <header class="workspace-topbar">
            {#if viewportWidth <= 760 && isConversationTabActive}
                <button type="button" class="icon-btn" aria-label={withWaiting(t($locale, 'chatPage.openConversations'))} onclick={() => navigateWorkspace('/conversations')}>
                    <PrototypeIcon name="back" size={18} />
                    {#if waitingElsewhere}<span class="live-dot waiting" aria-hidden="true"></span>{/if}
                </button>
                {#if !newChatInMenu}
                    <button type="button" class="icon-btn" title={t($locale, 'shell.conversations.new')} aria-label={t($locale, 'shell.conversations.new')} onclick={startNewChat}>
                        <PrototypeIcon name="plus" size={18} />
                    </button>
                {/if}
            {:else if viewportWidth > 760 && !sidebarOpen}
                <div class="topbar-leading-tools">
                    <button type="button" class="icon-btn sidebar-toggle" title={withWaiting(t($locale, 'shell.toggleSidebar'))} aria-label={withWaiting(t($locale, 'shell.toggleSidebar'))} aria-expanded={sidebarOpen} onclick={() => (sidebarOpen = true)}>
                        <PrototypeIcon name="sidebar" size={16} />
                        {#if waitingElsewhere}<span class="live-dot waiting" aria-hidden="true"></span>{/if}
                    </button>
                    <button type="button" class="icon-btn new-conversation" data-conversation-nav title={t($locale, 'shell.conversations.new')} aria-label={t($locale, 'shell.conversations.new')} disabled={conversationWriting} aria-busy={conversationWriting} onclick={createFromSidebar}>
                        <PrototypeIcon name="edit" size={16} />
                    </button>
                </div>
            {/if}
            <ConversationContentTabsView
                bind:this={contentTitle}
                modelPicker={viewportWidth <= 760 && !shielded && isConversationTabActive ? modelPicker : undefined}
                state={contentTabs}
                title={activeTabTitle}
                titleRevision={active?.revision ?? 0}
                pageTitles={pluginPageTitles}
                {ownerKey}
                conversationId={active?.conversationId ?? null}
                canRename={!!active && !shielded}
                onselect={handleSelectContentTab}
                onclose={handleCloseContentTab}
                onrename={renameConversation}
            />
            {#if isConversationTabActive && handoff.locked}
                <span class="topbar-lock" role="img" aria-label={t($locale, 'chatConversations.locked')}
                    title={t($locale, 'chatConversations.locked')}><ChatHandoffLock size={18} /></span>
            {:else if isConversationTabActive && !revealing}
                <div class="topbar-actions">
                    {#if active && handoff.available && (handoff.owned || canPickHandoff)}
                        {@const transferLabel = t($locale, handoff.owned ? 'chatConversations.release' : 'chatConversations.acquire')}
                        <button type="button" class="toolbar-control handoff-action" class:owned={handoff.owned} title={transferLabel}
                            data-testid="handoff-action" aria-label={transferLabel} aria-pressed={handoff.owned}
                            disabled={handoff.busy || hydratingControls || loading} onclick={() => void changeHandoff()}>
                            <PrototypeIcon name="host" size={16} />
                            <span>{t($locale, handoff.owned ? 'chatConversations.releaseShort' : 'chatConversations.acquireShort')}</span>
                        </button>
                    {/if}
                    {#snippet secondaryActions()}
                        {#if hostOnline && !isUnauthorizedError && isRemoteHost}
                            <button
                                type="button"
                                class="toolbar-control topbar-icon-pill host-status-pill"
                                data-testid="host-status-pill"
                                title={t($locale, 'chatPage.hostOnlinePill', { host: hostDisplayName || t($locale, 'chatPage.localHost') })}
                                aria-label={t($locale, 'chatPage.hostOnlinePill', { host: hostDisplayName || t($locale, 'chatPage.localHost') })}
                                onclick={() => { moreActions?.close(true); openManagementTab(connectionHref('remoteHost')); }}
                            >
                                <span class="host-status-dot" aria-hidden="true"></span>
                                <PrototypeIcon name="host" size={14} />
                                <span class="host-status-text">
                                    {hostDisplayName || t($locale, 'chatPage.localHost')} · {t($locale, 'chatPage.hostOnline')}
                                </span>
                            </button>
                        {/if}
                    {/snippet}
                    {#if viewportWidth > 600}{@render secondaryActions()}{/if}
                    {#if active?.botId && viewportWidth > 760}
                        {@const topBotName = active.botName || 'Bot'}
                        <button
                            type="button"
                            class="toolbar-control topbar-icon-pill"
                            data-testid="active-bot-pill"
                            title={t($locale, 'chatPage.editTopBot', { name: topBotName })}
                            aria-label={t($locale, 'chatPage.editTopBot', { name: topBotName })}
                            onclick={() => openManagementTab('/bots?bot=' + encodeURIComponent(active?.botId ?? ''))}
                        >
                            <BotFace name={topBotName} color={active.botAvatarColor} image={active.botAvatarImage} size={20} />
                            <span class="topbar-bot-name">{topBotName}</span>
                        </button>
                    {/if}
                    {#if active && !inspectorOpen && activeBackgroundTaskCount > 0}
                        <button type="button" class="toolbar-control bg-tasks-pill" data-testid="bg-tasks-pill" title={t($locale, 'chatInspector.coordinatingTasks', { count: activeBackgroundTaskCount })} aria-label={t($locale, 'chatInspector.coordinatingTasks', { count: activeBackgroundTaskCount })} onclick={() => { inspectorTab = 'tasks'; inspectorOpen = true; }}>
                            <span class="bg-tasks-dot" aria-hidden="true"></span>
                            <span class="bg-tasks-count">{activeBackgroundTaskCount}</span>
                        </button>
                    {/if}
                    <LocalModelStatusIndicator />
                    {#snippet searchAction(compact: boolean)}
                        {#if active && !compact}
                            <button type="button" class="toolbar-control icon"
                                data-testid="open-side-question" title={t($locale, 'chatConversations.sideTitle') + ' · /btw'}
                                aria-label={t($locale, 'chatConversations.sideTitle')} onclick={() => openSideQuestion()}>
                                <PrototypeIcon name="question" size={16} />
                            </button>
                        {/if}
                        <button type="button" class={compact ? "topbar-pill topbar-icon-pill" : "toolbar-control icon"} class:active={transcriptSearchOpen} data-testid="transcript-search-toggle" title={t($locale, 'chatPage.searchConversation')} aria-label={t($locale, 'chatPage.searchConversation')} aria-pressed={transcriptSearchOpen} onclick={() => { if (compact) moreActions?.close(); if (transcriptSearchOpen) closeTranscriptSearch(); else openTranscriptSearch(); }}>
                            <PrototypeIcon name="search" size={compact ? 14 : 16} />
                            {#if compact}<span class="topbar-btn-label">{t($locale, 'chatPage.searchConversation')}</span>{/if}
                        </button>
                    {/snippet}
                    {#if viewportWidth > 600 && active && selectedExecutionBackend !== 'nola'}
                        <button
                            type="button"
                            class="toolbar-control icon"
                            class:active={externalTerminalOpen}
                            data-testid="external-terminal-toggle"
                            title={t($locale,'verifyRuntime.terminal')}
                            aria-label={t($locale,'verifyRuntime.terminal')}
                            aria-pressed={externalTerminalOpen}
                            onclick={() => {
                                if (!externalTerminalOpen) closeTranscriptSearch();
                                externalTerminalOpen = !externalTerminalOpen;
                            }}
                        >
                            <svg class="topbar-svg-icon" viewBox="0 0 24 24" aria-hidden="true">
                                <rect x="3" y="4" width="18" height="16" rx="2.5" />
                                <path d="m8 10 3 2.5L8 15M13 15h3.5" />
                            </svg>
                        </button>
                    {/if}
                    {#if viewportWidth > 600}{@render searchAction(false)}{/if}
                    {#snippet inspectorActions(compact: boolean)}
                        <div class={compact ? "mobile-inspector-actions" : "topbar-inspector-segments"} role="group" aria-label={t($locale, 'chatInspector.panel')}>
                            {#each INSPECTOR_REGIONS as region (region.id)}
                                {@const activeRegion = inspectorOpen && inspectorTab === region.id}
                                {@const regionLabel = t($locale, region.labelKey)}
                                <button type="button" id={!inspectorOverlay ? `inspector-tab-${region.id}` : undefined} class={compact ? "topbar-pill topbar-icon-pill" : "topbar-inspector-seg"} class:active={activeRegion} data-testid={`inspector-toggle-${region.id}`} title={regionLabel} aria-label={regionLabel} aria-pressed={activeRegion} onclick={() => { if (compact) moreActions?.close(); toggleInspectorRegion(region.id); }}>
                                    <PrototypeIcon name={inspectorIcons[region.id]} size={compact ? 14 : 16} />
                                    <span class={compact ? "topbar-btn-label" : "topbar-seg-label"}>{compact ? regionLabel : t($locale, region.shortLabelKey)}</span>
                                </button>
                            {/each}
                        </div>
                    {/snippet}
                    {#if viewportWidth > 600}{@render inspectorActions(false)}{/if}
                    {#if viewportWidth <= 600}
                        <div class="topbar-more">
                            <ActionMenu bind:this={moreActions} label={t($locale, 'chatInspector.moreActions')}>
                                {#if newChatInMenu}
                                    <button type="button" class="topbar-pill topbar-icon-pill" data-testid="new-chat-compact"
                                        onclick={() => { moreActions?.close(); startNewChat(); }}>
                                        <PrototypeIcon name="plus" size={14} />
                                        <span class="topbar-btn-label">{t($locale, 'shell.conversations.new')}</span>
                                    </button>
                                {/if}
                                {@render inspectorActions(true)}
                                {@render searchAction(true)}
                                {#if active}
                                    <button type="button" class="topbar-pill topbar-icon-pill"
                                        onclick={() => { moreActions?.close(); void contentTitle?.beginRename(); }}>
                                        <PrototypeIcon name="edit" size={14} />
                                        <span class="topbar-btn-label">{t($locale, 'chatConversations.rename')}</span>
                                    </button>
                                {/if}
                                {@render secondaryActions()}
                            </ActionMenu>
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
            {#if shielded}
                <div class="handoff-mask" data-testid={revealing ? 'handoff-loading' : 'handoff-lock'}
                    aria-busy={revealing} role="status">
                    <div class="handoff-note">
                        {#if handoff.locked}<span aria-hidden="true"><ChatHandoffLock size={30} /></span>{/if}
                        <strong>{t($locale, revealing ? 'chatPage.loading' : handoff.lost ? 'chatConversations.lost' : 'chatConversations.locked')}</strong>
                        {#if !revealing}
                            <p>{t($locale, handoff.lost ? 'chatConversations.lostHint' : 'chatConversations.lockHint')}</p>
                            <button type="button" onclick={() => void handoff.refresh(true).catch(cause =>
                                pushToast(conversationActionError(cause, t($locale, 'chatConversations.transferFailed')), 'error'))}>
                                {t($locale, 'chatConversations.refresh')}
                            </button>
                        {/if}
                    </div>
                </div>
            {/if}
            <div class="chat-stage-columns" class:protected={shielded || handoff.checking}
                inert={shielded || handoff.checking || handoff.transferring} aria-hidden={shielded || handoff.checking}>
                <div class="chat-conversation-column" class:terminal-visible={externalTerminalVisible}>
                    {#if transcriptSearchOpen}
                        <div class="transcript-search-bar" role="search" data-testid="transcript-search-bar" transition:slide={{ duration: 160 }}>
                            <SearchField bind:input={transcriptSearchInputEl} bind:value={transcriptSearchQuery}
                                placeholder={t($locale, 'chatPage.searchConversationPlaceholder')} label={t($locale, 'chatPage.searchConversation')} oninput={() => { transcriptSearchIndex = 0; }}
                                oncompositionend={() => { transcriptSearchCompositionEndMs = Date.now(); }}
                                onkeydown={(event: KeyboardEvent) => {
                                    if (isImeComposingKeyEvent(event, transcriptSearchCompositionEndMs)) return;
                                    if (event.key === 'Enter') { event.preventDefault(); stepTranscriptSearch(event.shiftKey ? -1 : 1); }
                                    else if (event.key === 'Escape') { event.preventDefault(); closeTranscriptSearch(); }
                                }} />
                            <span class="transcript-search-count" aria-live="polite">
                                {transcriptSearchMatches.length > 0 ? `${((transcriptSearchIndex % transcriptSearchMatches.length) + transcriptSearchMatches.length) % transcriptSearchMatches.length + 1} / ${transcriptSearchMatches.length}` : '0 / 0'}
                            </span>
                            <button type="button" class="transcript-search-btn" disabled={!transcriptSearchMatches.length} title={t($locale, 'chatPage.searchPrev')} aria-label={t($locale, 'chatPage.searchPrev')} onclick={() => stepTranscriptSearch(-1)}>↑</button>
                            <button type="button" class="transcript-search-btn" disabled={!transcriptSearchMatches.length} title={t($locale, 'chatPage.searchNext')} aria-label={t($locale, 'chatPage.searchNext')} onclick={() => stepTranscriptSearch(1)}>↓</button>
                            <button type="button" class="transcript-search-btn" title={t($locale, 'chatInspector.close')} aria-label={t($locale, 'chatInspector.close')} onclick={closeTranscriptSearch}><PrototypeIcon name="close" size={15} /></button>
                        </div>
                    {/if}
                    <div class="transcript-stage" inert={externalTerminalVisible}>
                    <div
                        class="transcript"
                        role="region"
                        aria-labelledby={contentTabDomId('tab', ownerKey, conversationTabKey)}
                        bind:this={transcriptEl}
                        use:transcriptScrollListeners
                    >
                        {#if unavailableConversationId}
                            <div class="conversation-recovery" role="alert">
                                <strong>{t($locale, 'chatConversations.openFailed')}</strong>
                                <div>
                                    <button type="button" class="primary" disabled={loading} onclick={() => void retryOpenConversation()}>{t($locale, loading ? 'chatPage.loading' : 'chatOverview.retry')}</button>
                                    <button type="button" onclick={startNewChat}>{t($locale, 'shell.conversations.new')}</button>
                                </div>
                            </div>
                        {:else if (showLoadingIndicator || (!loading && checkingModels)) && messages.length === 0}
                            <div class="transcript-opening-loader" class:checking={checkingModels && !showLoadingIndicator} role="status" aria-live="polite">
                                <span class="opening-loader-dot" aria-hidden="true"></span>
                                <span>{t($locale, 'chatPage.loading')}</span>
                            </div>
                        {:else if !loading && messages.length === 0 && !$hostOffline}
                            <ChatEmptyState
                                showConfigureModel={showModelSetup}
                                bot={activeBot}
                                onconfigureModel={() => openManagementTab('/models')}
                                onconnectComputer={isRelayTransportActive() || isUnauthorizedError ? undefined
                                    : () => openManagementTab(connectionHref('remoteHost'))}
                                onselectPrompt={handleSelectWelcomePrompt}
                            />
                        {:else if messages.length > 0}
                            <div class="messages-list" class:transcript-hydrating={!transcriptRevealed} class:from-empty={revealsFromEmpty} use:observeTranscriptLayout>
                                {#if historyCursor}
                                    <button class="toolbar-btn" type="button" onclick={loadEarlierMessages}
                                        disabled={loading || sending || streaming || !!historyRequest}>
                                        {t($locale, 'chatPage.history')}
                                    </button>
                                {/if}
                                <!-- Core fallback IDs (msg-{seq}) are unique only within a conversation. -->
                                {#each messages as msg, msgIndex (`${active?.conversationId}/${messageRenderKey(msg)}`)}
                                    {@const isStreamingMsg = streaming && msgIndex === messages.length - 1 && msg.role === 'assistant'}
                                    {@const activeBotIdentity = active?.botId ? { id: active.botId, name: active.botName || 'Bot', avatarColor: active.botAvatarColor, avatarImage: active.botAvatarImage } : null}
                                    <ChatMessageItem {msg} {msgIndex} readOnly={!!unreadableSession || !!active?.taskOf} botIdentity={activeBotIdentity} interactionLabel={isStreamingMsg ? interactionLabel : ''} activeError={msgIndex === messages.length - 1 ? error : ''} isLast={msgIndex === messages.length - 1} streaming={isStreamingMsg} liveTurn={isStreamingMsg ? (runtimeSnapshot?.live_turn ?? null) : null} sending={sending || streaming || !!historyRequest} copied={Boolean(copiedMessageIds[msg.id])} confirmingEdit={confirmEditIndex === msgIndex} reasoningChoice={reasoningChoice(msg.id)} searchHighlighted={activeSearchMatchId === msg.id} {expertColor} oncopy={copyMessage} onquote={quoteMessage} onrequestEdit={requestEditAndResend} onconfirmEdit={replaceMessage} oncancelEdit={cancelEditMessage} onregenerate={regenerateFrom} onopenAttachment={openAttachmentPreview} ontoggleReasoning={toggleMessageReasoning} onsurfaceInteraction={handleSurfaceInteraction} onsurfaceRefresh={handleSurfaceRefresh} />
                                {/each}

                                {#key active?.conversationId}
                                {#if interactionLabel}
                                    <div class="pending-slot" out:foldAway>
                                    {#key prompts[0].requestId}
                                        {@const requestId = prompts[0].requestId}
                                        <div class="pending-interaction" bind:this={interactionCard} tabindex="-1" role="group" aria-label={interactionLabel} in:fly|global={{ y: 8, duration: 180 }}>
                                            {#if pendingPermission}
                                                <ChatPermissionCard prompt={pendingPermission} queueCount={prompts.length} submitting={permissionSubmitting || questionSubmitting} ondecision={decision => void handlePermissionDecision(requestId, decision)} />
                                            {:else if pendingQuestion}
                                                <ChatQuestionCard question={pendingQuestion} queueCount={prompts.length} submitting={permissionSubmitting || questionSubmitting} bind:draft={questionAnswerDraft} onanswer={answer => void handleQuestionAnswer(requestId, answer)} onskip={() => void handleQuestionAnswer(requestId, null)} />
                                            {/if}
                                        </div>
                                    {/key}
                                    </div>
                                {/if}
                                {/key}
                            </div>
                        {/if}
                    </div>

                    {#if showJump && !dockJump}
                        <div class="scroll-anchor-bar" transition:fade={{ duration: 140 }}>{@render latestButton()}</div>
                    {/if}
                    </div>

                    {#if externalTerminalVisible && active}
                        <div class="external-terminal-slot">
                            {#key [active.conversationId, selectedExecutionBackend].join(":")}
                            <ExternalTerminalDrawer
                                conversationId={active.conversationId}
                                backend={selectedExecutionBackend}
                                workspace={active.workspaceRoot ?? ''}
                                onclose={() => { externalTerminalOpen = false; }}
                            />
                            {/key}
                        </div>
                    {/if}

                    {#if active?.taskOf}
                    <footer class="composer-wrap">
                        <div class="task-of-bar">
                            <span>{t($locale, 'chatPage.taskReadOnly')}</span>
                            <a class="button" href={'/chat?conversation=' + encodeURIComponent(active.taskOf)}>{t($locale, 'chatPage.closeReader')}</a>
                        </div>
                    </footer>
                    {:else if !unavailableConversationId}
                    <footer class="composer-wrap" inert={externalTerminalVisible}>
                        {#if !$hostOffline && selectedExecutionBackend === 'nola' && modelIsMissing && messages.length > 0}
                            <div class="notice" role="status"><a href="/models" onclick={e => { e.preventDefault(); openManagementTab('/models'); }}>{t($locale, 'chatSession.configureModel')}</a></div>
                        {/if}
                        {#key active?.conversationId}
                        {#if showPlanBanner}
                            <div transition:slide={{ duration: 180 }}>
                                <ChatPlanBanner plan={conversationPlan} busy={planBusy} ondecision={action => void handlePlanDecision(action)} />
                            </div>
                        {/if}
                        {/key}
                        {#if queueHint && !$hostOffline}
                            <p class="notice queue-hint" role="status">{t($locale, queueHint)}</p>
                        {/if}
                        {#if !$hostOffline && (cancellationNotice || statusNotice)}
                            <p class="notice" role="status">{cancellationNotice ? t($locale, cancellationNotice) : statusNotice}</p>
                        {/if}
                        {#if $hostOffline}
                            <InlineError formattedError={t($locale, 'settings.connections.host.offline')}
                                canRetry reconnect busy={reconnectingHost || hydratingControls} onretry={() => void reconnectHost()} />
                        {:else if !$hostDisconnected && !hydratingControls && (permissionReadFailed || (permissionChange && !permissionSaving))}
                            <div class="permission-recovery settings-recovery" role="alert">
                                <span>{permissionReadFailed || !permissionChange
                                    ? t($locale, 'chatConversations.permissionReadFailed')
                                    : t($locale, 'chatConversations.permissionSaveFailed', { mode: permissionName(permissionChange.profile) })}</span>
                                <button type="button" onclick={() => void retryPermission()}>{t($locale, 'chatOverview.retry')}</button>
                            </div>
                        {:else if formattedError}
                            {@const recovery = canonicalError?.recovery_action}
                            {@const secondaryRecovery = needsNewChat
                                ? { label: t($locale, 'shell.conversations.new'), action: startNewChat }
                                : recovery === 'compact_and_retry' && active
                                    ? { label: t($locale, 'chatInspector.compactContext'), action: () => void handleCompactAndRetry() }
                                    : (recovery === 'configure_model' || recovery === 'switch_model' || recovery === 'reauthenticate')
                                        ? { label: t($locale, 'models.title'), action: () => openManagementTab('/models') }
                                        : null}
                            <InlineError
                                {formattedError}
                                canRetry={canRetryError && !permissionBlocked}
                                busy={recoveringError}
                                secondaryLabel={secondaryRecovery?.label ?? ''}
                                onsecondary={secondaryRecovery?.action}
                                onretry={() => void retryFailedTurn()}
                                ondismiss={() => { error = ''; canonicalError = null; lastFailedPrompt = null; }}
                            />
                        {/if}

                        <div class="composer-anchor">
                            {#key active?.conversationId}
                            {#if slashCommandResult}
                                <div class="slash-result-card" role="status" transition:fly={{ y: 6, duration: 160 }}>
                                    <div class="slash-result-head">
                                        <code>{slashCommandResult.title}</code>
                                        <div class="slash-result-actions">
                                            <button type="button" class="slash-result-copy"
                                                aria-label={t($locale, 'chatConversations.copyAnswer')}
                                                onclick={() => {
                                                    if (!slashCommandResult) return;
                                                    void copyTextToClipboard(slashCommandResult.output).then(ok => {
                                                        if (ok) pushToast(t($locale, 'chatConversations.copied'), 'success', 1800, 'slash-copy');
                                                        else pushToast(t($locale, 'chatPage.copyFailed'), 'error');
                                                    });
                                                }}>
                                                <PrototypeIcon name="copy" size={13} />
                                            </button>
                                            <button type="button" class="slash-result-close" aria-label={t($locale, 'chatInspector.close')} onclick={() => (slashCommandResult = null)}><PrototypeIcon name="close" size={15} /></button>
                                        </div>
                                    </div>
                                    <pre class="slash-result-body">{slashCommandResult.output}</pre>
                                </div>
                            {/if}
                            {/key}
                            {#if slashPickerOpen && filteredSlashCommands.length > 0}
                                <div bind:this={slashPopupEl} class="slash-picker-popup" role="listbox" aria-label={t($locale, 'chatPage.slashCommands')} transition:fly={{ y: 6, duration: 150 }}>
                                    <div class="slash-picker-header">
                                        <span class="slash-header-badge" aria-hidden="true">/</span>
                                        <span class="slash-header-title">{t($locale, 'chatPage.slashCommands')}</span>
                                        <span class="slash-header-count">{filteredSlashCommands.length}</span>
                                    </div>
                                    <div class="slash-picker-list">
                                        {#each filteredSlashCommands as cmd, idx (cmd.command)}
                                            {@const disabled = cmd.requiresActiveConversation && !active}
                                            {@const aliasMatch = matchedSlashAlias(cmd, slashQuery)}
                                            {@const actionHint = cmd.command === '/btw' && !writtenText
                                                ? t($locale, 'chatConversations.slashActionOpen')
                                                : (writtenText || needsArgument(cmd) ? t($locale, 'chatConversations.slashActionTab') : t($locale, 'chatConversations.slashActionRun'))}
                                            <button type="button" role="option" class="slash-option" class:highlighted={idx === slashHighlightIdx} aria-selected={idx === slashHighlightIdx} {disabled} onmouseenter={() => (slashHighlightIdx = idx)} onmousedown={e => e.preventDefault()} onclick={() => void selectSlashCommand(cmd)}>
                                                <code class="slash-command-name">{cmd.command}{#if aliasMatch}<span class="slash-command-usage"> ({aliasMatch})</span>{/if}{#if cmd.acceptsArgument}<span class="slash-command-usage">{cmd.usage.slice(cmd.command.length)}</span>{/if}</code>
                                                <span class="slash-command-desc">{cmd.description ?? ''}</span>
                                                {#if idx === slashHighlightIdx}
                                                    <span class="slash-key-hint" aria-hidden="true">{actionHint}</span>
                                                {/if}
                                            </button>
                                        {/each}
                                    </div>
                                    {#if viewportWidth > 760}
                                        <div class="slash-picker-footer">{t($locale, 'chatConversations.slashHint')}</div>
                                    {/if}
                                </div>
                            {/if}
                            {#if expertPickerOpen}
                                <ChatExpertPicker
                                    experts={filteredExperts} hasFilter={!!expertQuery.trim()}
                                    loading={!!expertDirectoryRequest} failed={expertDirectoryFailed}
                                    highlightIdx={expertHighlightIdx}
                                    bind:popupEl={expertPopupEl} onselect={selectExpert}
                                    onrefresh={() => void ensureExpertsLoaded(true)}
                                    onmanage={() => { closeExpertPicker(); expertManagerOpen = true; }}
                                />
                            {/if}

                            {#if viewportWidth > 760}{@render composerContext()}{:else}{@render dispatchPill()}{/if}
                            <form class="composer-box" class:drag-over={isDragOver} ondragover={handleComposerDragOver} ondragleave={handleComposerDragLeave} ondrop={event => void handleComposerDrop(event)} onsubmit={event => { event.preventDefault(); void send(); }}>
                                {#if attachments.length || selectedExperts.length || importingFiles}
                                    <div class="attachment-chips composer-staged-chips">
                                        {#if importingFiles}<span role="status" class="attachment-chip">{t($locale, 'chatTextAttachment.reading')}</span>{/if}
                                        {#each selectedExperts as exp (exp.id)}
                                            <span class="attachment-chip expert-chip">@{exp.name}<button type="button" class="chip-remove" aria-label={t($locale, 'chatInspector.clearExperts')} onclick={() => removeSelectedExpert(exp.id)}><PrototypeIcon name="close" size={11} /></button></span>
                                        {/each}
                                        {#each attachments as att, idx (stagedAttachmentKey(att))}
                                            <span class="attachment-chip" class:has-thumb={Boolean(att.dataUrl)}>
                                                <button type="button" class="chip-preview-btn" title={att.name} onclick={() => openAttachmentPreview(att)}>
                                                    {#if att.dataUrl}<img class="attachment-thumb" src={att.dataUrl} alt={att.name} />{/if}
                                                    <span>{att.name}</span>
                                                </button>
                                                <button type="button" class="chip-remove" aria-label={t($locale, 'chatTextAttachment.remove', { name: att.name })} title={t($locale, 'chatTextAttachment.remove', { name: att.name })} onclick={() => removeAttachment(idx)}><PrototypeIcon name="close" size={11} /></button>
                                            </span>
                                        {/each}
                                    </div>
                                {/if}
                                <!-- What a conversation shows here must not close inside the next one. -->
                                {#key active?.conversationId}
                                {#if queuedMessages.length > 0}
                                    <ChatMessageQueue items={queuedMessages} streaming={streaming || awaitingNext} paused={queuePaused} busy={queueBusy}
                                        steerDisabled={permissionBlocked || hydratingControls || cancelling}
                                        onSteer={steerQueuedNow} onRemove={removeQueuedItem} />
                                {/if}
                                {#if quotedMessage}
                                    <div class="composer-quote-bar" data-testid="composer-quote-bar" transition:slide={{ duration: 150 }}>
                                        <span class="composer-quote-accent" aria-hidden="true"></span>
                                        <div class="composer-quote-copy">
                                            <span class="composer-quote-label">{t($locale, 'chatPage.quotingReply')}</span>
                                            <span class="composer-quote-excerpt">{quotedMessage.excerpt.slice(0, 140)}</span>
                                        </div>
                                        <button type="button" class="chip-remove" title={t($locale, 'chatPage.removeQuote')} aria-label={t($locale, 'chatPage.removeQuote')} onclick={clearQuotedMessage}><PrototypeIcon name="close" size={11} /></button>
                                    </div>
                                {/if}
                                {/key}
                                <textarea id="chat-composer" dir={draft ? 'auto' : undefined} bind:this={composerEl} bind:value={draft} rows="2" placeholder={composerPlaceholder} aria-label={composerPlaceholder} disabled={loading || shielded || handoff.checking} oncompositionend={() => (lastCompositionEndMs = Date.now())} oninput={handleDraftInput} onkeydown={onComposerKeydown} onpaste={event => void handleComposerPaste(event)}></textarea>
                                <div class="composer-footer">
                                    <input bind:this={fileInputEl} type="file" multiple hidden onchange={handleFileSelect} />
                                    <button type="button" class="toolbar-btn composer-plus-btn" title={t($locale, 'chatInspector.attach')} aria-label={t($locale, 'chatInspector.attach')} disabled={draftToolsDisabled} onclick={() => fileInputEl?.click()}>
                                        <PrototypeIcon name="plus" size={18} />
                                    </button>
                                    <button type="button" class="toolbar-btn composer-plus-btn composer-slash-btn" class:active={slashPickerOpen}
                                        data-testid="composer-slash-btn"
                                        title={t($locale, 'chatPage.slashCommands') + ' (/)'}
                                        aria-label={t($locale, 'chatPage.slashCommands')}
                                        aria-pressed={slashPickerOpen}
                                        disabled={loading || shielded}
                                        onclick={() => {
                                            if (slashPickerOpen) {
                                                closeSlashPicker();
                                            } else {
                                                slashQuery = '';
                                                slashHighlightIdx = 0;
                                                slashPickerOpen = true;
                                                composerEl?.focus();
                                            }
                                        }}>/</button>
                                    {#if viewportWidth <= 760}{@render composerContext()}{/if}
                                    <div class="composer-footer-spacer" bind:clientWidth={composerGapWidth}>
                                        {#if showJump && dockJump}{@render latestButton()}{/if}
                                    </div>
                                    {#if viewportWidth > 760}
                                        <div class="composer-toolbar-wrap" class:has-overflow-right={toolbarHasOverflowRight}>
                                            <div class="composer-toolbar" bind:this={toolbarEl} onscroll={updateToolbarOverflow}>
                                                {@render modelPicker()}
                                                {#if availableReasoningEfforts.length > 0}
                                                    <select class="composer-effort-pill" data-testid="composer-reasoning-effort" aria-label={t($locale, 'chatSession.reasoning')} title={t($locale, 'chatSession.reasoning')} value={availableReasoningEfforts.includes(reasoningEffort) ? reasoningEffort : 'automatic'} disabled={streaming || loading || hydratingControls} onchange={event => void handleReasoningEffortChange(event.currentTarget.value as V2ReasoningEffort)}>
                                                        {#each availableReasoningEfforts as effort (effort)}
                                                            <option value={effort}>{t($locale, `chatSession.${effort}`)}</option>
                                                        {/each}
                                                    </select>
                                                {/if}
                                            </div>
                                        </div>
                                    {/if}
                                    <div class="composer-actions">
                                        {#if streaming || awaitingNext || cancelling}
                                            {#if commandDraft}
                                                {@const commandLabel = t($locale, commandDraft.name === '/now' ? 'chatPage.interruptAndSend' : 'chatPage.send')}
                                                <button type="submit" class="primary composer-send-btn" title={commandLabel} aria-label={commandLabel} disabled={slashExecuting || queueBusy || hydratingControls || permissionBlocked || (commandDraft.name === '/now' && (!!queueHint || cancelling))}>
                                                    <PrototypeIcon name="arrow" size={18} />
                                                </button>
                                            {:else if draft.trim() && active}
                                                <button type="button" class="primary composer-send-btn composer-queue-btn" title={t($locale, 'chatPage.queueSend')} aria-label={t($locale, 'chatPage.queueSend')} disabled={queueBusy || permissionBlocked || queueHasExtras} onclick={() => void send()}>
                                                    <PrototypeIcon name="arrow" size={18} />
                                                </button>
                                            {/if}
                                            {@const stopLabel = t($locale, cancellationNotice ?? 'chatPage.stop')}
                                            <button type="button" class="composer-stop-btn" disabled={cancelling} title={`${stopLabel} (Esc)`} aria-label={stopLabel} aria-keyshortcuts="Escape" aria-busy={cancelling} onclick={() => void cancelActiveRun()}>
                                                <svg width="16" height="16" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><rect x="4" y="4" width="16" height="16" rx="3" /></svg>
                                            </button>
                                        {:else}
                                            {@const actionLabel = t($locale, setupBeforeFirstSend ? 'chatSession.configureModel' : 'chatPage.send')}
                                            <button type="submit" class="primary composer-send-btn" title={actionLabel} aria-label={actionLabel}
                                                data-setup-model={setupBeforeFirstSend || undefined}
                                                disabled={!!queueHint || importingFiles || (!draft.trim() && !attachments.length) || loading || (hydratingControls && !openingNewConversation) || permissionBlocked || modelSaving || sending || slashExecuting}>
                                                <svg class="composer-icon-svg" aria-hidden="true" viewBox="0 0 24 24">
                                                    <path d={setupBeforeFirstSend ? 'M5 12h14m-7-7 7 7-7 7' : 'M12 19V5M5 12l7-7 7 7'} />
                                                </svg>
                                            </button>
                                        {/if}
                                    </div>
                                </div>
                            </form>
                        </div>
                    </footer>
                    {/if}
                </div>

                {#if inspectorOpen}
                    <div class="inspector-split-wrap" class:overlay={inspectorOverlay} transition:fade={{ duration: 150 }}>
                        {#if !inspectorOverlay}
                            <PanelResizeHandle label={t($locale, 'shell.resizeInspector')} controls="conversation-inspector-panel" value={panelLayout.inspector} min={320} max={panelLayout.inspectorMax} defaultValue={layoutDefaults.inspector} reverse={true} onchange={next => setWorkspaceWidth('inspector', next)} />
                        {/if}
                        {#if ConversationInspectorView}
                            <ConversationInspectorView {hostId} {goalInput} ongoalinput={used => { if (used === goalInput) goalInput = null; }} hasBot={!!active?.botId} {historySequence} conversationId={active?.conversationId ?? null} messages={inspectorPrefix.length ? [...inspectorPrefix, ...messages] : messages} usage={sessionUsage} contextBreakdown={sessionContextBreakdown} {streaming} width={inspectorOverlay ? undefined : panelLayout.inspector} overlay={inspectorOverlay} initialTab={inspectorTab} executionEngineLabel={activeExecutionEngineLabel} plan={conversationPlan} previewItem={inspectorPreview} onclearpreview={() => (inspectorPreview = null)} onclose={closeInspector} ontabchange={next => (inspectorTab = next)} onopenPage={openManagementTab} onplanchange={next => (conversationPlan = next)} oncompacted={() => { if (active) void reloadActiveConversation(active.conversationId, generation).catch(() => {}); }} />
                        {/if}
                    </div>
                {/if}
            </div>
        </div>

        {#if filePreviewModal && FilePreviewModalView}
            <FilePreviewModalView item={filePreviewModal} onclose={() => { filePreviewModal = null; }} />
        {/if}

        {#each contentTabs.items.filter(tab => tab.kind === 'page') as pageTab (pageTab.key)}
            {@const isPageActive = selectedContentTab?.key === pageTab.key}
            <div class="management-panel" role="region" id={contentTabDomId('panel', ownerKey, pageTab.key)} aria-labelledby={contentTabDomId('tab', ownerKey, pageTab.key)} hidden={!isPageActive}>
                <WorkspacePageTab path={pageTab.path} ownerKey={pageTab.key} viewport={viewportFor(pageTab.key)} active={isPageActive} onlocation={nextPath => updateContentLocation(pageTab.key, nextPath)} />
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
                        <PrototypeIcon name="warning" size={15} />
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
                                    <span class="picker-row-label">{@render folderIcon()}<bdi dir="ltr">{recentPath}</bdi></span>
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
    .chat-shell.sidebar-collapsed { grid-template-columns: 0px minmax(0, 1fr); }
    .chat-sidebar { position: relative; display: flex; flex-direction: column; justify-self: end; width: var(--sidebar-width, 260px); min-height: 0; overflow: visible; border-inline-end: 1px solid var(--hairline); background: var(--sidebar-bg); padding: 0 10px 12px; gap: 10px; }
    /* It slides out as a whole, at its full width. */
    .chat-shell.sidebar-collapsed .chat-sidebar { visibility: hidden; transition: visibility 0s 180ms; }
    .chat-sidebar :global(:is(button, a[href], summary)) {
        -webkit-user-select: none;
        user-select: none;
    }
    .chat-sidebar :global(:is(button:enabled, a[href], summary):not([aria-disabled="true"], [draggable="true"])) { cursor: pointer; }
    .sidebar-top { display: flex; align-items: center; justify-content: space-between; gap: 6px; height: var(--topbar-height, 52px); min-height: var(--topbar-height, 52px); margin: 0 -10px; padding: 0 10px; border-bottom: 1px solid var(--hairline); flex: none; }
    .sidebar-top .icon-btn { width: 30px; height: 30px; color: var(--content); }
    .sidebar-top .new-conversation:disabled, .topbar-leading-tools .new-conversation:disabled { cursor: progress; }
    .topbar-leading-tools { display: inline-flex; align-items: center; gap: 6px; flex: none; margin-inline-end: 4px; }
    .topbar-leading-tools .icon-btn { width: 30px; height: 30px; background: transparent; border-color: transparent; box-shadow: none; }
    .topbar-leading-tools .icon-btn:hover { background: var(--composer-pill-hover-bg); }
    .sidebar-body { flex: 1; min-height: 0; overflow-y: auto; overscroll-behavior: contain; contain: layout style; }
    .management-panel[hidden] { display: none; }
    .sidebar-footer { display: flex; flex-direction: column; gap: 4px; padding-top: 10px; border-top: 1px solid var(--hairline); }
    .sidebar-footer-item { display: flex; align-items: center; gap: 9px; width: 100%; min-height: 36px; padding: 0 11px; border: 1px solid transparent; border-radius: 10px; background: transparent; box-shadow: none; color: var(--content); text-decoration: none; text-align: start; font: inherit; font-size: var(--text-panel); font-weight: 500; line-height: 1.4; cursor: pointer; transition: background-color 140ms ease, color 140ms ease, border-color 140ms ease; }
    .sidebar-footer-item > :global(.count-badge) { margin-inline-start: auto; }
    .sidebar-footer-item :global(svg) { color: var(--content); transition: color 140ms ease; }
    .sidebar-footer-item.active :global(svg), .sidebar-footer-item.active:hover:not(:disabled) :global(svg) { color: var(--accent, var(--primary)); }
    .sidebar-footer-item:hover:not(:disabled) { background: var(--sidebar-hover-bg); border-color: transparent; color: var(--content); }
    .sidebar-footer-item:active:not(:disabled) { background: var(--control-active-bg); }
    .sidebar-footer-item.active, .sidebar-footer-item.active:hover { background: var(--sidebar-active-bg); border-color: transparent; color: var(--content); font-weight: 575; }
    .icon-btn, .transcript-search-btn { display: inline-flex; align-items: center; justify-content: center; padding: 0; border-radius: 999px; cursor: pointer; }
    .icon-btn { display: grid; place-items: center; width: 34px; height: 34px; border: 1px solid transparent; background: transparent; color: var(--muted); }
    .icon-btn:hover { color: var(--content); background: var(--composer-pill-hover-bg); border-color: transparent; }
    .chat-main { display: flex; flex-direction: column; min-width: 0; min-height: 0; background: var(--canvas); contain: layout style; }
    .workspace-topbar { position: relative; z-index: 15; display: flex; align-items: center; min-height: var(--topbar-height, 54px); height: var(--topbar-height, 54px); padding: 0 16px; border-bottom: 1px solid var(--hairline); background: var(--canvas); gap: 8px; flex: none; overflow: visible; }
    .workspace-topbar .icon-btn { background: var(--glass-bg); border: 1px solid var(--glass-rim); box-shadow: var(--surface-shadow); color: var(--content); transition: transform 140ms var(--motion-spring), background-color var(--motion-fast) ease, border-color var(--motion-fast) ease, color var(--motion-fast) ease; }
    .topbar-actions { margin-inline-start: auto; display: flex; align-items: center; gap: 8px; padding-block: 4px; margin-block: -4px; }
    .topbar-pill, .toolbar-btn, .toolbar-select { width: auto; height: 30px; min-height: 30px; min-width: 0; padding: 0 11px; border-radius: 999px; background-color: var(--composer-pill-bg); color: var(--content); font-size: var(--text-caption); font-weight: 500; cursor: pointer; transition: transform 140ms var(--motion-spring), background-color var(--motion-fast) ease, border-color var(--motion-fast) ease, color var(--motion-fast) ease; }
    .topbar-pill { max-width: 220px; height: 32px; min-height: 32px; border-radius: 10px; border: 1px solid var(--hairline); background: transparent; }
    .toolbar-btn, .toolbar-select { max-width: 200px; border: 1px solid transparent; white-space: nowrap; flex: 0 0 auto; }
    .toolbar-btn { display: inline-flex; align-items: center; gap: 5px; line-height: 1.2; }
    .toolbar-select { line-height: normal; padding-block: 0; padding-inline: 11px 24px; background-image: var(--select-chevron); background-repeat: no-repeat; background-position: right 8px center; background-size: 12px 12px; }
    .toolbar-btn:hover:not(:disabled), .toolbar-select:hover:not(:disabled) { background-color: var(--composer-pill-hover-bg); border-color: var(--glass-rim); color: var(--content); }
    .composer-context-bar { display: flex; align-items: center; flex-wrap: nowrap; min-height: 28px; min-width: 0; gap: 2px; flex: 0 1 auto; }
    .composer-context-pill { display: inline-flex; align-items: center; justify-content: center; gap: 5px; min-height: 28px; min-width: 28px; padding: 0 9px; border: 1px solid transparent; border-radius: 999px; background: transparent; color: var(--content); font-size: var(--text-detail); font-weight: 500; white-space: nowrap; cursor: pointer; transition: background-color var(--motion-fast) ease, color var(--motion-fast) ease; }
    .composer-context-pill svg { flex: none; }
    .context-at { font-size: 1rem; line-height: 1; }
    .dispatch-pill { --tone: var(--info); }
    .dispatch-pill:is([data-tone='waiting'], [data-tone='attention']) { --tone: var(--warning); }
    .dispatch-dot { width: 6px; height: 6px; border-radius: 50%; background: var(--tone); }
    .dispatch-state { font-variant-numeric: tabular-nums; }
    .composer-anchor > .dispatch-pill { min-height: 44px; margin-block: 0 2px; margin-inline: 4px 0; }
    .composer-context-pill:not(.workspace-pill-btn) { flex: none; }
    .composer-context-pill:hover:not(:disabled) { background: var(--composer-pill-hover-bg); border-color: var(--glass-rim); }
    .permission-control:hover:not(:disabled) { background: var(--sidebar-hover-bg); border-color: var(--border); }
    .composer-context-pill.active { background: var(--accent-subtle); border-color: var(--glass-rim); }
    .permission-control.active { background: var(--sidebar-active-bg); border-color: var(--border); }

    .access-mode,
    .toolset-popover summary { padding: 10px; font-size: var(--text-detail); color: var(--content); }
    .access-mode { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
    .access-mode select { max-width: 60%; }
    .access-mode + details { border-top: 1px solid var(--hairline); }
    .toolset-popover summary { cursor: pointer; }
    .toolset-popover summary small { display: block; margin-top: 4px; font-size: var(--text-caption); color: var(--muted); overflow-wrap: anywhere; }
    .toolset-note { padding: 4px 10px; font-size: var(--text-caption); color: var(--muted); }
    p.toolset-note { margin: 0 0 4px; line-height: 1.5; }
    .toolset-note.missing, .permission-control .set-name.missing { color: var(--warning); }
    .composer-permission-anchor { position: relative; display: inline-flex; align-items: center; flex: none; }

    /* Shared floating popover surface */
    .toolset-popover { position: absolute; overflow-y: auto; padding: 6px; border-radius: 14px; border: 1px solid var(--glass-rim); box-shadow: var(--shadow-float); display: flex; flex-direction: column; }
    .slash-picker-popup { position: absolute; overflow: hidden; border-radius: 16px; border: 1px solid var(--border); box-shadow: var(--shadow-float); display: flex; flex-direction: column; }
    .toolset-popover { bottom: calc(100% + 8px); top: auto; inset-inline: 0 auto; z-index: 45; width: min(320px, calc(100vw - 24px)); max-height: min(380px, 56dvh); overscroll-behavior: contain; background: var(--surface); gap: 4px; }
    .slash-picker-popup { left: 0; right: 0; bottom: calc(100% + 8px); z-index: 30; background: var(--dialog-bg, var(--surface)); backdrop-filter: var(--glass-filter); -webkit-backdrop-filter: var(--glass-filter); animation: slashPopIn 180ms cubic-bezier(0.22, 1, 0.36, 1); transform-origin: bottom center; }
    @keyframes slashPopIn { from { opacity: 0; transform: translateY(8px) scale(0.985); } to { opacity: 1; transform: translateY(0) scale(1); } }
    .slash-picker-header { display: flex; align-items: center; gap: 8px; padding: 9px 12px; border-bottom: 1px solid var(--hairline); }
    .slash-header-badge { width: 20px; height: 20px; border-radius: 6px; display: grid; place-items: center; font-family: var(--font-code); font-size: var(--text-micro); font-weight: 700; color: var(--accent, var(--content)); background: color-mix(in srgb, var(--accent, var(--content)) 14%, transparent); }
    .slash-header-title { font-size: var(--text-caption); font-weight: 600; color: var(--content); }
    .slash-header-count { margin-inline-start: auto; font-size: var(--text-micro); font-weight: 550; font-variant-numeric: tabular-nums; color: var(--muted); padding: 1px 7px; border-radius: 999px; background: var(--surface-subtle, var(--control-bg)); }
    .slash-picker-list { overflow-y: auto; padding: 6px; display: flex; flex-direction: column; gap: 2px; max-height: min(296px, 42dvh); }
    .slash-picker-footer { padding: 7px 12px; border-top: 1px solid var(--hairline); font-size: var(--text-micro); color: var(--muted); background: color-mix(in srgb, var(--surface-subtle, var(--control-bg)) 55%, transparent); }
    .slash-key-hint { margin-inline-start: auto; flex: none; padding: 2px 7px; border-radius: 6px; font-size: var(--text-micro); font-weight: 550; color: var(--accent, var(--content)); background: color-mix(in srgb, var(--accent, var(--content)) 12%, transparent); }
    .composer-slash-btn { font-family: var(--font-code); font-size: var(--text-panel); font-weight: 650; transition: background-color 140ms ease, color 140ms ease, transform 120ms ease; }
    .composer-slash-btn.active { color: var(--accent, var(--content)); background: color-mix(in srgb, var(--accent, var(--content)) 16%, transparent); }
    .slash-result-card { margin-bottom: 8px; padding: 10px 12px; border-radius: 14px; border: 1px solid var(--border); background: var(--surface); box-shadow: var(--shadow-float); display: flex; flex-direction: column; gap: 8px; animation: slashPopIn 180ms cubic-bezier(0.22, 1, 0.36, 1); transform-origin: bottom center; }
    .slash-result-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding-bottom: 6px; border-bottom: 1px solid var(--hairline); font-size: 0.8125rem; color: var(--muted); }
    .slash-result-head code { font-family: var(--font-code); color: var(--content); font-weight: 600; }
    .slash-result-actions { display: inline-flex; align-items: center; gap: 4px; }
    .slash-result-copy,
    .slash-result-close { border: 0; background: transparent; color: var(--muted); cursor: pointer; font-size: 1rem; line-height: 1; padding: 3px 6px; border-radius: 6px; display: inline-grid; place-items: center; transition: background-color 120ms ease, color 120ms ease; }
    .slash-result-copy:hover,
    .slash-result-close:hover { background: var(--surface-subtle); color: var(--content); }
    .slash-result-body { margin: 0; max-height: min(240px, 34dvh); overflow: auto; white-space: pre-wrap; word-break: break-word; font-family: var(--font-reading, var(--font-interface)); font-size: 0.875rem; line-height: 1.55; color: var(--content); }
    .toolset-popover-item { display: flex; flex-direction: column; align-items: flex-start; gap: 2px; width: 100%; padding: 8px 10px; border: 1px solid transparent; border-radius: 10px; background: transparent; color: var(--content); text-align: start; cursor: pointer; }
    .toolset-popover-item:hover { background: var(--composer-pill-hover-bg); border-color: transparent; }
    .toolset-popover-item.selected { background: var(--accent-subtle); border-color: var(--glass-rim); }
    .toolset-popover-item.selected .toolset-popover-title::before { content: "✓ "; }
    .toolset-popover-row { display: flex; align-items: center; justify-content: space-between; gap: 8px; width: 100%; }
    .toolset-popover-title { font-size: var(--text-detail); font-weight: 600; color: var(--content); }
    .toolset-popover-badge { font-size: var(--text-micro); padding: 1px 6px; border-radius: 999px; color: var(--success); border: 1px solid color-mix(in srgb, var(--success) 35%, transparent); }
    .toolset-popover-desc { font-size: var(--text-caption); color: var(--muted); line-height: 1.35; }
    .toolset-popover-empty { padding: 10px; font-size: var(--text-caption); color: var(--muted); }
    .toolset-popover-foot { margin-top: 4px; padding-top: 6px; border-top: 1px solid var(--glass-rim); }
    .toolset-popover-manage { width: 100%; padding: 6px 8px; border: 0; border-radius: 8px; background: transparent; color: var(--muted); font-size: var(--text-caption); text-align: start; cursor: pointer; }
    .toolset-popover-manage:hover { background: var(--composer-pill-hover-bg); color: var(--content); }

    .composer-footer-spacer { flex: 1 1 auto; min-width: 6px; position: relative; display: grid; place-items: center; }
    .composer-footer-spacer .scroll-latest-btn { position: absolute; inset-inline-end: 0; box-shadow: none; }
    .composer-footer-spacer .scroll-latest-btn.pending {
        background: color-mix(in srgb, var(--warning) 9%, var(--surface-elevated));
        border-color: color-mix(in srgb, var(--warning) 34%, var(--border));
    }
    .workspace-topbar .icon-btn:not(:disabled):active,
    .topbar-pill:not(:disabled):active,
    .composer-plus-btn:not(:disabled):active,
    .composer-send-btn:not(:disabled):active,
    .composer-stop-btn:not(:disabled):active { transform: scale(0.94); }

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
    .picker-row-label :is(span, bdi) { min-width: 0; }

    .composer-footer .composer-plus-btn { border-radius: 50%; }
    .composer-plus-btn,
    .composer-send-btn,
    .composer-stop-btn { width: 32px; height: 32px; min-width: 32px; min-height: 32px; padding: 0; display: inline-flex; align-items: center; justify-content: center; }
    .composer-plus-btn { flex-shrink: 0; border: none; background: var(--composer-pill-bg); color: var(--muted); }
    .composer-plus-btn:hover:not(:disabled) { color: var(--content); background: var(--composer-pill-hover-bg); }
    .composer-icon-svg,
    .topbar-svg-icon { fill: none; stroke: currentColor; stroke-linecap: round; stroke-linejoin: round; }
    .composer-icon-svg { width: 16px; height: 16px; stroke-width: 2.2; }
    .topbar-svg-icon { width: 16px; height: 16px; flex-shrink: 0; stroke-width: 1.5; }
    .topbar-bot-name { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .topbar-icon-pill { display: inline-flex; align-items: center; gap: 6px; }
    .topbar-pill:hover:not(:disabled) { border-color: var(--border); background: var(--sidebar-hover-bg); }
    .bg-tasks-pill { font-variant-numeric: tabular-nums; }
    .bg-tasks-dot { width: 7px; height: 7px; border-radius: 999px; background: currentColor; opacity: 0.85; animation: bgTasksPulse 1.8s ease-in-out infinite; }
    .bg-tasks-count { font-size: var(--text-caption); font-weight: 600; line-height: 1; }
    @keyframes bgTasksPulse { 0%, 100% { opacity: 0.35; transform: scale(0.88); } 50% { opacity: 1; transform: scale(1.08); } }

    /* Main stage flex containers */
    .chat-stage,
    .management-panel,
    .transcript-stage,
    .transcript,
    .chat-conversation-column { flex: 1; min-height: 0; display: flex; flex-direction: column; }
    .chat-stage[hidden] { display: none; }
    .chat-stage { position: relative; isolation: isolate; }
    .chat-stage-columns.protected { filter: blur(16px); user-select: none; pointer-events: none; opacity: .48; overflow: hidden; }
    .handoff-mask { position: absolute; inset: 0; z-index: 5; display: grid; align-items: center; justify-items: center; padding: 20px; overflow-y: auto; background: color-mix(in srgb, var(--canvas) 48%, transparent); }
    .handoff-note { text-align: center; width: min(100%, 380px); font-size: var(--text-section); line-height: 1.55; overflow-wrap: anywhere; }
    .handoff-note > span { display: block; margin-bottom: 8px; }
    .handoff-note strong { font-size: 1.1875rem; }
    .handoff-note p { margin: 8px 0 18px; }
    .handoff-note button { min-height: 42px; }
    .topbar-lock { margin-inline: 6px; }
    .handoff-action { color: var(--content); font-weight: 550; }
    .handoff-action.owned, .handoff-action.owned:hover { background: var(--content); border-color: transparent; color: var(--canvas); }
    @media (max-width: 480px) {
        .handoff-action, .handoff-action.owned, .handoff-action.owned:hover { position: relative; z-index: 0; padding-inline: 13px; gap: 0; border-color: transparent; background: transparent; }
        .handoff-action::before { content: ''; position: absolute; z-index: -1; inset: 4px 0; border: 1px solid var(--glass-rim); border-radius: inherit; background: var(--glass-bg); }
        .handoff-action.owned::before { border-color: transparent; background: var(--content); }
        .handoff-action :global(.prototype-icon) { display: none; }
    }
    .handoff-note { animation: reveal-handoff var(--motion-base) ease-out; }
    .handoff-mask[aria-busy=true] .handoff-note { animation-delay: var(--motion-fast); animation-fill-mode: backwards; }
    @keyframes reveal-handoff { from { transform: translateY(6px); opacity: 0; } }
    .chat-stage-columns { flex: 1; min-height: 0; display: flex; flex-direction: row; }
    /* Fading creates a stacking context. Without its own level the composer shows through the drawer. */
    .inspector-split-wrap.overlay { position: relative; z-index: 50; }
    .chat-conversation-column { --transcript-width: 960px; --transcript-inset: 28px; min-width: 0; position: relative; }
    .transcript-stage { position: relative; }
    .transcript { --reply-detail-limit: max(3lh, 100cqh * var(--reply-detail-fraction)); overflow-y: auto; scrollbar-gutter: stable both-edges; overflow-anchor: none; padding: 24px var(--transcript-inset) 32px; contain: layout style; container-type: size; }
    .scroll-anchor-bar { position: absolute; left: 0; right: 0; bottom: 12px; z-index: 10; display: flex; justify-content: flex-end; padding: 0 18px; pointer-events: none; }
    .scroll-latest-btn {
        pointer-events: auto;
        min-width: var(--control-hit-size); min-height: var(--control-hit-size); padding: 0;
        border-radius: 50%; display: inline-grid; place-items: center;
        background: var(--surface-elevated);
        border: 1px solid var(--border);
        color: var(--content); box-shadow: 0 2px 10px rgb(0 0 0 / 0.12);
        cursor: pointer;
        transition: transform 160ms ease-out, background-color 160ms ease-out, box-shadow 160ms ease-out;
    }
    .pending-slot { min-width: 0; flex: none; }
    .pending-interaction { min-width: 0; scroll-margin-block-start: 10px; border-radius: var(--panel-radius); }
    .scroll-latest-btn.pending {
        display: inline-flex; align-items: center; width: max-content; gap: .45em;
        padding: .42em .85em; border-radius: 999px; color: var(--content);
    }
    .scroll-latest-btn.pending svg { flex-shrink: 0; }
    .scroll-anchor-bar .scroll-latest-btn.pending { max-width: 100%; }
    .scroll-latest-btn:hover { background: var(--surface-elevated); border-color: color-mix(in srgb, var(--content) 22%, var(--border)); transform: scale(1.04); box-shadow: 0 4px 14px rgb(0 0 0 / 0.18); }
    .scroll-latest-btn:active { transform: scale(0.95); }
    .messages-list > .toolbar-btn { align-self: center; }
    .messages-list { width: 100%; max-width: var(--transcript-width); margin: 0 auto; display: flex; flex-direction: column; gap: 24px; }
    .attachment-chips { display: flex; flex-wrap: wrap; gap: 6px; }
    .attachment-chip { display: inline-flex; align-items: center; gap: 6px; padding: 3px 8px; border: 1px solid var(--border); border-radius: 999px; background: var(--panel); font-size: var(--text-caption); }
    .attachment-chip.has-thumb { border-radius: 10px; padding-block: 4px; padding-inline: 4px 8px; }
    .chip-preview-btn { display: inline-flex; align-items: center; gap: 6px; padding: 0; border: 0; background: transparent; color: inherit; font: inherit; cursor: pointer; min-width: 0; min-height: 0; }
    .attachment-thumb { width: 28px; height: 28px; object-fit: cover; border-radius: 6px; border: 1px solid var(--border); flex-shrink: 0; }
    .expert-chip { border-color: var(--info); color: var(--content); }
    .chip-remove { border: 0; background: transparent; color: var(--muted); cursor: pointer; padding: 0 2px; min-width: 0; min-height: 0; }

    .task-of-bar { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 8px 16px; padding: 8px 8px 8px 16px; border: 1px solid var(--border); border-radius: var(--radius-card); background: var(--surface); color: var(--content-muted); font-size: var(--text-detail); }
    .composer-wrap { max-width: calc(var(--transcript-width) + 2 * var(--transcript-inset)); width: 100%; margin: 0 auto; padding: 10px var(--transcript-inset) max(18px, env(safe-area-inset-bottom)); display: flex; flex-direction: column; gap: 8px; contain: layout style; }
    .composer-footer { container-type: inline-size; display: flex; align-items: center; justify-content: space-between; gap: 4px; padding-top: 2px; }
    .permission-control { display: inline-flex; align-items: center; gap: 5px; max-width: min(260px, 30vw); flex: none; }
    /* The tool set gives way first; the permission itself stays readable. */
    .permission-control .permission-name { flex: 0 1 auto; min-width: 3em; }
    .permission-control .set-name { flex: 0 100 auto; min-width: 2em; }
    .permission-control .permission-extra { flex: none; }
    .permission-control .permission-icon { display: block; width: 14px; height: 14px; flex: none; }
    .permission-control.unrestricted { color: var(--warning); }
    .composer-toolbar-wrap { position: relative; flex: 0 1 auto; min-width: 0; display: flex; }
    .composer-toolbar-wrap.has-overflow-right::after { content: ''; position: absolute; inset-block: 0; inset-inline-end: 0; width: 28px; pointer-events: none; background: linear-gradient(90deg, transparent, var(--composer-bg) 88%); }
    .composer-toolbar-wrap.has-overflow-right:dir(rtl)::after { background: linear-gradient(-90deg, transparent, var(--composer-bg) 88%); }
    .composer-toolbar { flex: 0 1 auto; min-width: 0; height: 34px; display: flex; flex-wrap: nowrap; align-items: center; justify-content: flex-start; gap: 6px; overflow-x: auto; scrollbar-width: none; -webkit-overflow-scrolling: touch; }
    .composer-toolbar::-webkit-scrollbar { display: none; }
    .composer-staged-chips { padding-bottom: 8px; border-bottom: 1px solid var(--hairline); }
    @keyframes queueTrayIn { from { opacity: 0; transform: translateY(4px); } to { opacity: 1; transform: translateY(0); } }
    .composer-queue-btn { animation: queueTrayIn 160ms cubic-bezier(0.22, 1, 0.36, 1); }
    .composer-anchor { position: relative; }
    .inspector-split-wrap { position: relative; display: flex; min-height: 0; flex-shrink: 0; }
    .composer-box { position: relative; display: flex; flex-direction: column; gap: 8px; padding: 14px 12px 10px; border: 1px solid var(--composer-border); border-radius: 20px; background: var(--composer-bg); box-shadow: var(--composer-shadow); transition: border-color var(--motion-base) var(--motion-spring), box-shadow var(--motion-base) var(--motion-spring), background-color var(--motion-fast) ease; }
    .composer-box.drag-over { border-color: var(--info); background: color-mix(in srgb, var(--info) 8%, var(--composer-bg)); box-shadow: 0 0 0 2px color-mix(in srgb, var(--info) 24%, transparent); }
    .composer-box:focus-within { border-color: var(--composer-focus-border); box-shadow: var(--composer-focus-shadow); }
    #chat-composer { width: 100%; min-width: 0; min-height: 34px; max-height: 152px; field-sizing: content; padding: 2px 4px 0; border-radius: 0; resize: none; border: none; background: transparent; box-shadow: none; color: var(--content); font: inherit; font-family: var(--font-reading, var(--font-interface)); font-size: max(16px, 1rem); line-height: 1.5; }
    #chat-composer::placeholder { color: var(--ink-muted); }
    #chat-composer:focus, #chat-composer:hover { border: none; outline: none; box-shadow: none; }
    .composer-actions { flex: none; display: flex; align-items: center; gap: 6px; }
    .composer-send-btn, .composer-stop-btn { border: 0; border-radius: 999px; background: var(--accent); color: var(--on-accent, var(--canvas)); white-space: nowrap; cursor: pointer; transition: transform 140ms var(--motion-spring), background-color var(--motion-fast) ease, opacity var(--motion-fast) ease; }
    .composer-stop-btn { background: var(--danger-solid); border: 1px solid var(--danger-solid); color: var(--on-danger-solid); }
    .composer-stop-btn svg { animation: stop-in 200ms var(--motion-spring); }
    @keyframes stop-in { from { transform: scale(.72); opacity: .6; } }
    .composer-send-btn:not(:disabled):hover { background: color-mix(in srgb, var(--accent) 88%, var(--canvas)); color: var(--on-accent, var(--on-primary)); }
    .composer-send-btn:not(:disabled):active { background: color-mix(in srgb, var(--accent) 78%, var(--canvas)); color: var(--on-accent, var(--on-primary)); }
    .composer-send-btn:disabled { background: var(--composer-pill-bg); border-color: transparent; color: var(--muted); opacity: 0.72; box-shadow: none; }
    .composer-stop-btn:not(:disabled):hover { background: var(--danger-solid-hover); border-color: var(--danger-solid-hover); color: var(--on-danger-solid); }
    .composer-stop-btn:not(:disabled):active { background: color-mix(in srgb, var(--danger-solid-hover) 88%, #000000); border-color: var(--danger-solid-hover); color: var(--on-danger-solid); }
    .notice.queue-hint { font-size: var(--text-panel); line-height: 1.45; color: var(--content); }
    .notice { margin: 0; padding: 9px 12px; border-radius: 10px; border: 1px solid var(--border); background: var(--panel); font-size: var(--text-detail); }
    .conversation-recovery { display: grid; gap: 16px; margin: auto; text-align: center; color: var(--content); }
    .conversation-recovery > div { display: flex; flex-wrap: wrap; gap: 10px; justify-content: center; }
    .settings-recovery { display: flex; align-items: center; gap: 12px; padding: 3px 8px; font-size: var(--text-panel); line-height: 1.45; color: var(--content); }
    .settings-recovery span { flex: 1; min-width: 0; overflow-wrap: anywhere; }
    .settings-recovery button, .conversation-recovery button { flex: none; min-height: 34px; }
    @media (pointer: coarse), (max-width: 760px) { .settings-recovery button, .conversation-recovery button { min-height: 44px; } }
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
        border-radius: 8px; border: 1px solid var(--border, var(--glass-rim)); background: transparent; color: inherit; text-align: start; cursor: pointer;
    }
    .workspace-picker-row:hover { background: var(--hover); }
    .workspace-picker-hint { margin: 0; font-size: 0.78rem; }
    .host-status-pill { max-width: 260px; }
    .host-status-dot { width: 7px; height: 7px; border-radius: 999px; background: var(--success); flex: none; }
    .workspace-sandbox-banner { display: flex; align-items: flex-start; gap: 8px; padding: 10px 12px; border-radius: 10px; border: 1px solid color-mix(in srgb, var(--warning) 35%, transparent); background: color-mix(in srgb, var(--warning) 14%, transparent); color: var(--warning); font-size: 0.84rem; line-height: 1.45; }

    .slash-option {
        display: flex; align-items: center; gap: 10px; width: 100%; min-height: 38px; padding: 6px 10px; border: 1px solid transparent; border-radius: 10px;
        background: transparent; color: var(--content); text-align: start; cursor: pointer; font: inherit; font-size: var(--text-detail);
        transition: background-color 120ms ease, border-color 120ms ease;
    }
    .slash-option:hover:not(:disabled) { background: var(--composer-pill-hover-bg); }
    .slash-option.highlighted:not(:disabled) {
        background: color-mix(in srgb, var(--accent, var(--content)) 10%, var(--composer-pill-hover-bg));
        border-color: color-mix(in srgb, var(--accent, var(--content)) 24%, transparent);
    }
    .slash-option:disabled { opacity: 0.5; cursor: not-allowed; }
    .slash-command-name { font-weight: 600; color: var(--content); flex: none; }
    .slash-command-usage { font-weight: 400; color: var(--muted); }
    .slash-command-desc { color: var(--muted); font-size: var(--text-detail); }

    .topbar-inspector-segments { display: inline-flex; align-items: center; height: 36px; gap: 2px; padding: 2px; border-radius: 999px; border: 1px solid var(--glass-rim); background: var(--glass-bg); box-sizing: border-box; }
    .topbar-inspector-seg {
        display: inline-flex; align-items: center; justify-content: center; gap: 5px; height: 30px; min-height: 30px; min-width: 32px; padding: 0 8px; border: 1px solid transparent; border-radius: 999px;
        background: transparent; color: var(--muted); font-size: var(--text-caption); font-weight: 500; cursor: pointer; white-space: nowrap;
        transition: background-color 120ms ease, color 120ms ease, border-color 120ms ease, box-shadow 120ms ease;
    }
    /* The words depend on the window only, so a button never moves under the pointer when the panel opens. */
    @media (max-width: 1180px) { .topbar-seg-label { display: none; } }
    .topbar-inspector-seg:hover { background: var(--sidebar-hover-bg); color: var(--content); }
    .topbar-inspector-seg.active { background: var(--row-selected); border-color: var(--hairline); color: var(--content); }

    .transcript-search-bar { --search-height: 32px; display: flex; align-items: center; gap: 6px; padding: 6px 16px; border-bottom: 1px solid var(--hairline); background: var(--surface); flex: none; }
    .transcript-search-count { font-size: var(--text-caption); color: var(--muted); font-variant-numeric: tabular-nums; white-space: nowrap; }
    .transcript-search-btn { width: 26px; height: 26px; min-width: 26px; min-height: 26px; border: 1px solid var(--hairline); background: transparent; color: var(--content); font-size: var(--text-caption); }
    .transcript-search-btn:hover:not(:disabled) { background: var(--composer-pill-hover-bg); }
    .transcript-search-btn:disabled { opacity: 0.45; cursor: not-allowed; }
    .messages-list.from-empty { transition: opacity 160ms ease-out; }
    .messages-list.transcript-hydrating { opacity: 0; pointer-events: none; transition: none; }
    .transcript-opening-loader { display: inline-flex; align-items: center; gap: 10px; padding: 10px 18px; border-radius: 999px; background: var(--glass-pill-bg, var(--surface)); border: 1px solid var(--hairline); color: var(--muted); font-size: var(--text-detail); font-weight: 500; box-shadow: var(--glass-pill-shadow, none); margin: auto; }
    .transcript-opening-loader.checking { animation: show-model-check 120ms ease-out 220ms backwards; }
    @keyframes show-model-check { from { opacity: 0; } to { opacity: 1; } }
    .opening-loader-dot { width: 8px; height: 8px; border-radius: 50%; background: var(--accent, var(--info)); animation: nola-opening-pulse 1.1s ease-in-out infinite; }
    @keyframes nola-opening-pulse { 0%, 100% { opacity: 0.35; transform: scale(0.85); } 50% { opacity: 1; transform: scale(1.1); } }

    .composer-quote-bar { display: flex; align-items: center; gap: 8px; padding: 6px 12px; margin-bottom: 6px; border-radius: 12px; background: var(--surface-subtle); font-size: var(--text-caption); }
    .composer-quote-accent { width: 3px; align-self: stretch; border-radius: 999px; background: var(--accent, var(--info)); flex: none; }
    .composer-quote-copy { display: flex; flex-direction: column; min-width: 0; flex: 1; gap: 1px; }
    .composer-quote-label { font-size: var(--text-micro); font-weight: 600; color: var(--muted); }
    .composer-quote-excerpt { color: var(--content); font-size: var(--text-detail); }
    .composer-quote-bar .chip-remove { display: grid; place-items: center; min-width: 32px; min-height: 32px; margin-block: -4px; margin-inline: 0 -6px; border-radius: 50%; color: var(--content); }
    .composer-quote-bar .chip-remove:hover { background: var(--composer-pill-hover-bg); }
    @media (pointer: coarse), (max-width: 760px) {
        .composer-quote-bar .chip-remove { min-width: 44px; min-height: 44px; }
    }
    .composer-effort-pill {
        width: auto; height: 28px; min-height: 28px; max-width: 156px; padding-block: 0; padding-inline: 11px 24px; background-position: right 8px center;
        border: 1px solid var(--hairline); border-radius: 999px; background-color: var(--composer-pill-bg); color: var(--content);
        font-size: var(--text-caption); font-weight: 500; cursor: pointer; flex: none; text-overflow: ellipsis; box-sizing: border-box;
    }
    .composer-effort-pill:hover:not(:disabled) { background-color: var(--composer-pill-hover-bg); }

    /* Responsive & container queries */
    @media (min-width: 761px) {
        .composer-anchor > .composer-context-bar { margin-block: 0 4px; margin-inline: 4px 0; gap: 6px; }
        .composer-context-bar .workspace-pill-btn::after,
        .permission-control::after { content: ''; width: 5px; height: 5px; border: solid currentColor; border-width: 0 1px 1px 0; transform: rotate(45deg); }
        .composer-context-bar .workspace-pill-btn::after { margin-block: -3px 0; margin-inline: 12px 4px; }
        .permission-control::after { flex: none; margin-block: -3px 0; margin-inline: 4px 2px; }
    }
    @container (max-width: 545px) {
        .composer-context-bar .expert-label { display: none; }
        .composer-context-bar .context-at { font-size: 1.1875rem; }
        .composer-context-bar .workspace-pill-btn { max-width: 35cqi; }
        .composer-context-bar .workspace-sandbox-tag { flex-shrink: 1; overflow: hidden; text-overflow: ellipsis; }
    }
    @container (max-width: 235px) { .composer-context-bar .workspace-pill-label { display: none; } }
    @media (pointer: coarse), (max-width: 760px) {
        .composer-context-bar .composer-context-pill { min-width: 44px; min-height: 44px; padding: 0 6px; }
        .chip-remove { min-width: 36px; min-height: 36px; display: inline-flex; align-items: center; justify-content: center; margin-block: -4px; margin-inline: 0 -6px; border-radius: 999px; }
    }
    @media (max-width: 760px) {
        .chat-shell,
        .chat-shell.sidebar-collapsed { grid-template-columns: minmax(0, 1fr); }
        .chat-sidebar,
        .host-status-text,
        .composer-context-bar .permission-control .permission-name,
        .composer-context-bar .permission-control .set-name,
        .composer-context-bar .permission-control .permission-extra,
        .composer-context-bar .permission-control::after { display: none; }
        .composer-permission-anchor { position: static; }
        .composer-context-bar .permission-control { width: 40px; min-width: 40px; min-height: 40px; padding: 0; justify-content: center; }
        .composer-context-bar .permission-control .permission-icon { width: 16px; height: 16px; }
        .toolset-popover { left: 0; right: 0; bottom: calc(100% + 8px); top: auto; width: auto; max-width: calc(100vw - 24px); }
        .workspace-topbar { padding: 4px 8px; gap: 4px; flex-wrap: nowrap; height: auto; min-height: 52px; }
        .topbar-actions { gap: 4px; flex-shrink: 0; overflow: visible; }
        .topbar-actions .topbar-icon-pill { flex: none; }
        /* The transcript names the Bot; the toolbar keeps its avatar. */
        .topbar-bot-name { display: none; }
        .topbar-btn-label { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
        .workspace-topbar .icon-btn,
        .workspace-topbar .topbar-icon-pill { width: 40px; min-width: 40px; min-height: 40px; padding: 0; display: inline-flex; align-items: center; justify-content: center; }
        /* Plain symbols, as on the other phone pages. */
        .workspace-topbar .icon-btn { background: transparent; border-color: transparent; box-shadow: none; }
        .workspace-topbar .icon-btn:active { background: var(--composer-pill-hover-bg); }
        .workspace-topbar .host-status-pill { width: 44px; padding: 0; gap: 2px; }
        .chat-conversation-column { --transcript-inset: 18px; }
        .composer-wrap { padding: 8px 12px max(12px, env(safe-area-inset-bottom)); }
        .composer-box { padding: 10px 12px 8px; border-radius: var(--radius-floating, 26px); }
        .composer-toolbar { padding-bottom: 0; }
    }
    @media (pointer: coarse), (max-width: 760px) {
        .workspace-topbar { height: auto; min-height: var(--topbar-height); }
        .sidebar-top .icon-btn { width: 44px; height: 44px; }
        .sidebar-footer-item { min-height: 44px; }
        .topbar-inspector-segments { height: 44px; }
        .topbar-inspector-seg { height: 38px; min-width: 42px; }
        .workspace-topbar .icon-btn,
        .workspace-topbar .topbar-pill,
        .composer-send-btn,
        .composer-stop-btn { min-width: 44px; min-height: 44px; }
        .composer-plus-btn { width: 44px; min-width: 44px; height: 44px; min-height: 44px; }
        .composer-toolbar { height: 44px; }
    }
    @media (max-width: 600px) {
        .workspace-topbar { padding-inline: 4px; gap: 2px; }
        .composer-footer { gap: 4px; }
        .composer-toolbar-wrap.has-overflow-right::after,
        .topbar-more .host-status-dot { display: none; }
        .composer-toolbar { height: auto; min-height: 44px; overflow: visible; gap: 2px; }
        .topbar-actions { overflow: visible; max-width: none; gap: 2px; }
        .topbar-more { --control-hit-size: 44px; }
        .topbar-more .topbar-icon-pill {
            display: flex; justify-content: flex-start; width: 100%; min-height: 44px; height: auto; gap: 10px;
            padding: 6px 12px; border: 0; border-radius: 10px; background: transparent; color: var(--content); box-shadow: none; backdrop-filter: none;
        }
        .topbar-more .topbar-icon-pill:hover { background: var(--composer-pill-hover-bg); }
        .topbar-more .topbar-btn-label,
        .topbar-more .host-status-text { display: block; position: static; width: auto; height: auto; clip-path: none; white-space: normal; text-align: start; }
    }
    /* Keep chat geometry and scroll position intact while the CLI owns input. */
    .terminal-visible > .transcript-stage, .terminal-visible > .composer-wrap { visibility: hidden; }
    .external-terminal-slot { position: absolute; inset: 12px; display: flex; min-width: 0; min-height: 0; }
</style>
