<script module lang="ts">
    import type { ChatConversation } from '../lib/chatConversations';
    import { shortcutLabel } from '../lib/commandPalette';
    import { relayTransportRevision } from '../lib/relayTransport';
    let cachedConversations: ChatConversation[] = [], cachedConversationsLoaded = false, cachedConversationsRevision = -1;
</script>

<script lang="ts">
    import { flip } from 'svelte/animate';
    import { onMount, tick, untrack } from 'svelte';
    import { api } from '../lib/api';
    import { copyTextToClipboard } from '../lib/clipboard';
    import { textTranscript } from '../lib/conversationTranscript';
    import ChatHandoffLock from './ChatHandoffLock.svelte';
    import { pushToast } from '../lib/toast';
    import { parseChatConversation, conversationUrl, conversationTitleRequest, conversationBranchRequest, conversationTruncateRequest, parseConversationExport, sameConversationOperation, displayConversationTitle, workspaceDisplayName, isConversationArchived, conversationShelfRequest, conversationShelfConfirmed, type ConversationOperationOwner, type ConversationShelfChange } from '../lib/chatConversations';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import { conceptIcons } from '../lib/conceptIcons';
    import { liveChats, onCoreChange } from '../lib/changes';
    import type { IconName } from '../lib/workspaceDestinations';
    import { committedConversationConfiguration } from '../lib/conversationConfigurationCommit';
    import { conversationErrorKey } from '../lib/conversationErrors';
    import { anchoredPopover } from '../lib/anchoredPopover';
    import { dismissibleDisclosure } from '../lib/dismissibleDisclosure';
    import { avatarInitial } from '../lib/avatarInitial';
    import { identitySolid } from '../lib/identityColors';
    import { locale, t } from '../lib/i18n';
    import { isImeComposingKeyEvent } from '../lib/ime';
    import { mobileWorkspaceFilters } from '../lib/mobileWorkspace';
    import { listV2Conversations } from '../lib/v2Chat';
    import { readWebPreferences } from '../lib/webPreferences';
    import { refreshCorePreferences, saveCorePreference, readWorkspaceOrder } from '../lib/corePreferences';
    import { workspaceUnloadScope } from '../lib/workspacePageLocation';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    import PrototypeIcon from './PrototypeIcon.svelte';

    interface Change { type: 'created' | 'renamed' | 'deleted' | 'branched' | 'truncated' | 'refreshed'; conversationId: string; conversation?: ChatConversation }
    interface Props { oncommands?: () => void; onhandoff?: () => void; hostName?: string; activeLocked?: boolean; creationPermissionProfile?: ChatConversation['permissionProfile']; activePreview?: string; layout?: 'page' | 'sidebar'; highlightSelection?: boolean; navigationDisabled?: boolean; activeId: string | null; generation: number; busy?: boolean; hasMessages?: boolean; canBranchDuringMaintenance?: boolean; showHistoryActions?: boolean; selectedMessageId?: string | null; messageIds?: string[]; writing?: boolean; confirm?: ConfirmationHandle['ask']; onselect: (conversation: ChatConversation, created?: boolean) => void; onchange?: (event: Change) => void }

    const acceptsWorkspaceUnload = workspaceUnloadScope(), COLLAPSED_WS_KEY = 'nola.web.collapsedWorkspaces.v1';
    let { oncommands, onhandoff, hostName, activeLocked, creationPermissionProfile, activePreview = '', layout = 'sidebar', highlightSelection = true, navigationDisabled = false, activeId, generation, busy = false, hasMessages = false, canBranchDuringMaintenance = false, showHistoryActions = true, selectedMessageId = null, messageIds = [], writing = $bindable(false), confirm, onselect, onchange }: Props = $props();

    let createButton = $state<HTMLButtonElement>();
    let listElement: HTMLDivElement;
    let searchInput = $state<HTMLInputElement>();
    export function focusCreateEntry() { createButton?.focus(); }
    /** The newest chats, or the ones that match, in the order of the list. */
    export function find(text: string, limit: number) {
        const q = text.trim().toLocaleLowerCase($locale);
        const found = q ? conversations.filter(item => matchesSearch(item, q) || (!handoffLocked(item) && item.preview?.toLocaleLowerCase($locale).includes(q))) : [...conversations];
        return found.sort((a, b) => Number(b.isPinned) - Number(a.isPinned)).slice(0, limit).map(conversation => {
            const title = labelFor(conversation), preview = handoffLocked(conversation) ? '' : conversation.preview ?? '';
            return { conversation, title, preview: preview === title ? '' : preview };
        });
    }
    export function patchConversation(conversationId: string, patch: Partial<ChatConversation>) {
        conversations = conversations.map(c => c.conversationId === conversationId ? { ...c, ...patch } : c);
        cachedConversations = conversations;
        cachedConversationsRevision = relayTransportRevision();
    }
    const cacheValid = cachedConversationsRevision === relayTransportRevision();
    let confirmation = $state<ConfirmationHandle>(), conversations = $state<ChatConversation[]>(cacheValid ? cachedConversations : []), loaded = $state(cacheValid && cachedConversationsLoaded), loading = $state(false);
    const filters = mobileWorkspaceFilters(untrack(() => layout === 'page'));
    let query = $state(filters?.conversationQuery ?? ''), error = $state(''), renameError = $state(''), loadError = $state(''), title = $state('');
    let editingTarget = $state<{ id: string; baseline: string; expectedRevision: number } | null>(null);
    const editing = $derived(editingTarget?.id ?? null);
    let renameInput = $state<HTMLInputElement>(), renameOpener: HTMLElement | undefined, renameCompositionEndMs = 0;
    let navPointerActive = false;

    const WS_DRAG_PREFIX = 'nola.workspace:';
    function parseWorkspaceDragPayload(raw: string | undefined): string | null {
        if (!raw || !raw.startsWith(WS_DRAG_PREFIX)) return null;
        return raw.slice(WS_DRAG_PREFIX.length);
    }

    function loadCollapsedWorkspaces(): Set<string> {
        try { const arr = JSON.parse(localStorage.getItem(COLLAPSED_WS_KEY) || 'null'); return Array.isArray(arr) ? new Set(arr.filter((v): v is string => typeof v === 'string')) : new Set(); }
        catch { return new Set(); }
    }
    const initialPrefs = readWebPreferences();
    let autoArchiveDays = $state(initialPrefs.conversationAutoArchiveDays), groupByWorkspace = $state(initialPrefs.groupConversationsByWorkspace);
    let collapsedWorkspaces = $state<Set<string>>(loadCollapsedWorkspaces()), workspaceOrder = $state<string[]>([...readWorkspaceOrder()]), archivedExpanded = $state(false);
    let draggingWorkspaceKey = $state<string | null>(null), dropTargetWorkspaceKey = $state<string | null>(null);
    let disposed = false, mounted = false, loadVersion = $state(0), loadController: AbortController | undefined;

    const locked = $derived(navigationDisabled || busy || writing);
    const metadataLocked = $derived(navigationDisabled || writing);
    const branchLocked = $derived(navigationDisabled || writing || (busy && !canBranchDuringMaintenance));
    const rowLocked = (target?: ChatConversation) => navigationDisabled || writing || (busy && (!target || target.conversationId === activeId));
    const handoffLocked = (c: ChatConversation) =>
        c.conversationId === activeId && activeLocked !== undefined ? activeLocked : c.handoff?.active === true;
    const menuLocked = (target: ChatConversation) => metadataLocked || handoffLocked(target);
    let exporting = $state<string | null>(null);
    let exportController: AbortController | undefined;
    $effect(() => {
        if (!activeLocked || !activeId) return;
        if (editing === activeId) editingTarget = null;
        if (exporting === activeId) exportController?.abort();
    });
    const renameDirty = $derived(editingTarget !== null && title !== editingTarget.baseline);
    const active = $derived(conversations.find(i => i.conversationId === activeId));
    const labelFor = (c: ChatConversation) => displayConversationTitle(c.title, t($locale, 'shell.conversations.new'));
    const owner = (): ConversationOperationOwner => ({ conversationId: activeId, generation });
    const current = (captured: ConversationOperationOwner) => !disposed && sameConversationOperation(captured, owner());

    function matchesSearch(item: ChatConversation, q: string) {
        return labelFor(item).toLocaleLowerCase($locale).includes(q) || item.title.toLocaleLowerCase($locale).includes(q)
            || item.workspaceRoot?.toLocaleLowerCase($locale).includes(q) || item.botName?.toLocaleLowerCase($locale).includes(q);
    }
    const visible = $derived.by(() => {
        const q = query.trim().toLocaleLowerCase($locale);
        const list = q ? conversations.filter(i => matchesSearch(i, q)) : [...conversations];
        return list.sort((a, b) => Number(b.isPinned) - Number(a.isPinned));
    });
    function normalizeWorkspaceGroupKey(rawPath: string | undefined, botId?: string | null): string {
        let trimmed = (rawPath ?? '').trim();
        if (!trimmed) return '';
        if (trimmed.length > 1 && !/^[A-Za-z]:[\\/]$/.test(trimmed)) {
            trimmed = trimmed.replace(/[\\/]+$/, '');
        }
        const normalized = trimmed.replace(/\\/g, '/');
        if (
            normalized.includes('/.nola/bots/')
            || normalized.includes('/.nola/scratch')
            || normalized.includes('/.nola/worktrees/')
            || normalized.includes('/Nola/Runtime/')
            || normalized.endsWith('/Nola/Workspace')
            || (botId && /\/bots\/[^/]+\/workspace$/i.test(normalized))
        ) {
            return '';
        }
        return trimmed;
    }

    const partitioned = $derived.by(() => {
        const pinned: ChatConversation[] = [], activeList: ChatConversation[] = [], archived: ChatConversation[] = [], nowMs = Date.now();
        for (const conv of visible) {
            if (conv.isPinned) pinned.push(conv);
            else if (isConversationArchived(conv, autoArchiveDays, activeId, nowMs)) archived.push(conv);
            else activeList.push(conv);
        }
        const workspaceGroups: Array<{ key: string; label: string; fullPath: string; items: ChatConversation[] }> = [];
        if (groupByWorkspace) {
            const byKey = new Map<string, { key: string; label: string; fullPath: string; items: ChatConversation[] }>(), defaultLabel = t($locale, 'chatConversations.defaultWorkspace');
            for (const conv of activeList) {
                const key = normalizeWorkspaceGroupKey(conv.workspaceRoot, conv.botId), existing = byKey.get(key);
                if (existing) existing.items.push(conv);
                else byKey.set(key, { key, label: workspaceDisplayName(key, defaultLabel), fullPath: key || defaultLabel, items: [conv] });
            }
            const savedIndex = new Map(workspaceOrder.map((k, i) => [k, i]));
            for (const g of [...byKey.values()].sort((a, b) => {
                const ai = savedIndex.get(a.key), bi = savedIndex.get(b.key);
                if (ai !== undefined && bi !== undefined) return ai - bi;
                if (ai !== undefined) return -1;
                if (bi !== undefined) return 1;
                if ((a.key === '') !== (b.key === '')) return a.key === '' ? -1 : 1;
                return a.label.localeCompare(b.label, $locale) || a.key.localeCompare(b.key);
            })) workspaceGroups.push(g);
        }
        return { pinned, activeList, archived, workspaceGroups };
    });

    let cachedLocale = '', fmtTodayTime: Intl.DateTimeFormat | null = null, fmtMonthDay: Intl.DateTimeFormat | null = null, fmtMonthDayYear: Intl.DateTimeFormat | null = null, fmtMonthYear: Intl.DateTimeFormat | null = null, fmtFullDateTime: Intl.DateTimeFormat | null = null, fmtRelDay: Intl.RelativeTimeFormat | null = null;
    function ensureFormatters(loc: string) {
        if (cachedLocale === loc && fmtTodayTime) return;
        cachedLocale = loc;
        fmtTodayTime = new Intl.DateTimeFormat(loc, { hour: '2-digit', minute: '2-digit' });
        fmtMonthDay = new Intl.DateTimeFormat(loc, { month: 'short', day: 'numeric' });
        fmtMonthDayYear = new Intl.DateTimeFormat(loc, { month: 'short', day: 'numeric', year: 'numeric' });
        fmtMonthYear = new Intl.DateTimeFormat(loc, { month: 'long', year: 'numeric' });
        fmtFullDateTime = new Intl.DateTimeFormat(loc, { dateStyle: 'medium', timeStyle: 'short' });
        fmtRelDay = new Intl.RelativeTimeFormat(loc, { numeric: 'auto' });
    }
    function conversationTime(value: string): string {
        const date = new Date(value); if (!Number.isFinite(date.getTime())) return '—';
        ensureFormatters($locale); const today = new Date();
        return date.toDateString() === today.toDateString() ? fmtTodayTime!.format(date) : date.getFullYear() !== today.getFullYear() ? fmtMonthDayYear!.format(date) : fmtMonthDay!.format(date);
    }
    function conversationFullTime(value: string): string { const date = new Date(value); if (!Number.isFinite(date.getTime())) return '—'; ensureFormatters($locale); return fmtFullDateTime!.format(date); }
    function conversationGroup(conversation: ChatConversation): string {
        if (conversation.isPinned) return t($locale, 'chatConversations.pinned');
        if (layout === 'sidebar') return t($locale, 'chatConversations.recent');
        ensureFormatters($locale);
        const date = new Date(conversation.updatedAt), today = new Date(), yesterday = new Date(); yesterday.setDate(today.getDate() - 1);
        if (date.toDateString() === today.toDateString()) return fmtRelDay!.format(0, 'day');
        if (date.toDateString() === yesterday.toDateString()) return fmtRelDay!.format(-1, 'day');
        return Number.isFinite(date.getTime()) ? fmtMonthYear!.format(date) : t($locale, 'chatConversations.recent');
    }
    function toggleWorkspaceSection(key: string) {
        const next = new Set(collapsedWorkspaces);
        if (next.has(key)) next.delete(key); else next.add(key);
        collapsedWorkspaces = next;
        try { localStorage.setItem(COLLAPSED_WS_KEY, JSON.stringify([...next])); } catch {}
    }
    let dropAfter = $state(false);
    function targetAfter(event: DragEvent, target: HTMLElement): boolean {
        const rect = target.getBoundingClientRect();
        return event.clientY >= rect.top + rect.height / 2;
    }
    function reorderWorkspaceGroups(sourceKey: string, targetKey: string, after: boolean) {
        if (sourceKey === targetKey) return;
        const keys = partitioned.workspaceGroups.map(g => g.key);
        const visible = new Set(keys);
        if (!visible.has(sourceKey) || !visible.has(targetKey)) return;

        const reordered = keys.filter(key => key !== sourceKey);
        reordered.splice(reordered.indexOf(targetKey) + Number(after), 0, sourceKey);
        if (keys.every((key, index) => key === reordered[index])) return;

        // Keep filtered-out workspaces in their original slots.
        let index = 0;
        const merged = [...new Set([...workspaceOrder, ...keys])].map(key => visible.has(key) ? reordered[index++] : key);
        error = '';
        void saveCorePreference('workspaceOrder', merged).catch(() => {
            if (!disposed) error = 'settings.writeFailed';
        });
    }
    function moveWorkspace(key: string, position: number, direction: -1 | 1) {
        const target = partitioned.workspaceGroups[position + direction];
        if (target) reorderWorkspaceGroups(key, target.key, direction > 0);
    }
    function workspaceKeyDown(event: KeyboardEvent, key: string, position: number) {
        if (event.isComposing || event.keyCode === 229 || !event.altKey || event.metaKey || event.ctrlKey || event.shiftKey) return;
        if (event.key !== 'ArrowUp' && event.key !== 'ArrowDown') return;
        event.preventDefault();
        event.stopPropagation();
        moveWorkspace(key, position, event.key === 'ArrowUp' ? -1 : 1);
    }
    function openRowContextMenu(event: MouseEvent, conversation: ChatConversation) {
        if (editing === conversation.conversationId || menuLocked(conversation)) return;
        event.preventDefault();
        const menu = (event.currentTarget as HTMLElement | null)?.querySelector<HTMLDetailsElement>('details.row-actions');
        if (!menu) return;
        if (listElement) for (const other of listElement.querySelectorAll<HTMLDetailsElement>('details.row-actions[open]')) if (other !== menu) other.open = false;
        menu.open = true; menu.querySelector<HTMLElement>('summary')?.focus({ preventScroll: true });
    }
    async function rename(conversation: ChatConversation, opener?: HTMLElement) {
        if (metadataLocked) return;
        const captured = owner();
        if (editing === conversation.conversationId) { renameInput?.focus(); return; }
        if (!await discardRename() || !current(captured)) return;
        const menu = opener?.closest('details'); if (menu) menu.open = false;
        renameOpener = menu?.querySelector('summary') ?? undefined; title = conversation.title; renameError = '';
        editingTarget = { id: conversation.conversationId, baseline: conversation.title, expectedRevision: conversation.revision };
        await tick(); renameInput?.focus(); renameInput?.select();
    }
    async function closeRename() { editingTarget = null; renameError = ''; await tick(); if (renameOpener?.isConnected) renameOpener.focus(); renameOpener = undefined; }
    async function deleteRow(conversation: ChatConversation, opener: HTMLButtonElement) {
        const captured = owner(); await mutate('delete', undefined, conversation); await tick();
        if (!current(captured)) return;
        if (opener.isConnected && !opener.disabled) { const menu = opener.closest('details'); if (menu) menu.open = true; opener.focus(); }
        else listElement?.querySelector<HTMLElement>('.conversation[aria-current]')?.focus();
    }
    async function discardRename(): Promise<boolean> {
        if (!renameDirty) return true;
        const captured = owner(); writing = true;
        try {
            const accepted = await (confirm ?? confirmation!.ask)({ title: t($locale, 'chatConversations.discardRenameTitle'), description: t($locale, 'chatConversations.discardRenameBody'), confirmLabel: t($locale, 'chatConversations.discardRename'), destructive: true });
            if (!current(captured)) return false;
            if (accepted) editingTarget = null;
            return accepted;
        } finally { if (!disposed) writing = false; await tick(); if (current(captured) && editing) renameInput?.focus(); }
    }
    function renameBlur(event: FocusEvent, conversation: ChatConversation) {
        if (metadataLocked || editing !== conversation.conversationId) return;
        const next = event.relatedTarget;
        if (next instanceof Node && renameInput?.closest('.rename-form')?.contains(next)) return;
        // A blur fires on pointer-down. Saving here disables the destination before
        // pointer-up can deliver its click. Let that action save and then navigate.
        // On macOS Chromium/WebKit, <button> is not mouse-focusable so relatedTarget
        // falls back to the workspace container; navPointerActive tracks pointer-down.
        if (navPointerActive || (next instanceof Element && next.closest('[data-conversation-nav]'))) return;
        if (renameDirty && title.trim()) void mutate('rename', undefined, conversation);
        else void closeRename();
    }
    async function finishRenameForNavigation() {
        const captured = owner();
        const row = conversations.find(item => item.conversationId === editing);
        if (metadataLocked || !row) return false;
        if (renameDirty) await mutate('rename', undefined, row);
        else await closeRename();
        if (!current(captured) || metadataLocked) return false;
        if (editing) {
            await tick();
            if (current(captured)) renameInput?.focus();
            return false;
        }
        return true;
    }
    async function pickHandoff() {
        if (metadataLocked || (editing && !await finishRenameForNavigation())) return;
        onhandoff?.();
    }
    async function selectConversation(conversation: ChatConversation) {
        if (metadataLocked || (editing && !await finishRenameForNavigation())) return;
        onselect(conversation);
    }
    async function shelve(target: ChatConversation, change: ConversationShelfChange, opener: HTMLButtonElement) {
        if (metadataLocked || !conversations.some(i => i.conversationId === target.conversationId)) return;
        const menu = opener.closest('details'); if (menu) menu.open = false;
        const focusTarget = menu?.querySelector('summary') ?? opener, captured = owner();
        writing = true; error = '';
        try {
            const path = `${conversationUrl(target.conversationId)}/configuration`, configuration = await api(path);
            if (!current(captured)) return;
            const request = conversationShelfRequest(configuration, change);
            if (!conversationShelfConfirmed(committedConversationConfiguration(await api(path, { method: 'PATCH', body: JSON.stringify(request) })), request)) throw new Error();
            if (current(captured)) await refresh();
        } catch (cause) { if (current(captured)) error = conversationErrorKey(cause, 'write'); }
        finally { if (!disposed) writing = false; await tick(); if (current(captured) && focusTarget.isConnected) focusTarget.focus(); }
    }
    /** What a closed group would show on its rows. A chat that needs the person comes first. */
    function liveIn(items: ChatConversation[]) {
        const states = items.filter(item => !handoffLocked(item)).flatMap(item => $liveChats[item.conversationId] ?? []);
        return states.find(state => state.waiting) ?? states[0];
    }

    export async function refresh() {
        const captured = owner(), version = ++loadVersion;
        loadController?.abort(); const request = new AbortController(); loadController = request; loading = true;
        try {
            const result = await listV2Conversations(request.signal);
            if (current(captured) && version === loadVersion) {
                conversations = cachedConversations = result; loadError = ''; loaded = cachedConversationsLoaded = true; cachedConversationsRevision = relayTransportRevision();
                const selected = result.find(i => i.conversationId === activeId);
                if (selected) onchange?.({ type: 'refreshed', conversationId: selected.conversationId, conversation: selected });
            }
        } catch (cause) { if (current(captured) && version === loadVersion && !request.signal.aborted) loadError = conversationErrorKey(cause, 'load'); }
        finally { if (!disposed && version === loadVersion) loading = false; }
    }
    onCoreChange(['conversations', 'agents'], refresh);
    $effect(() => { generation; if (mounted) untrack(() => { editingTarget = null; }); });
    $effect(() => {
        const currentActiveId = activeId; generation;
        if (mounted) untrack(() => { error = loadError = ''; if (currentActiveId && !conversations.some(i => i.conversationId === currentActiveId)) void refresh(); });
    });
    onMount(() => {
        mounted = true; void refresh();
        const onPrefsChanged = () => {
            const next = readWebPreferences();
            autoArchiveDays = next.conversationAutoArchiveDays;
            groupByWorkspace = next.groupConversationsByWorkspace;
            const order = readWorkspaceOrder();
            if (order.length !== workspaceOrder.length || order.some((key, i) => workspaceOrder[i] !== key)) {
                workspaceOrder = [...order];
            }
        };
        const onNavPointerDown = (event: MouseEvent | PointerEvent) => {
            if (!editing) return;
            const target = event.target instanceof Element ? event.target.closest('[data-conversation-nav]') : null;
            if (target && !(target as HTMLButtonElement).disabled) {
                navPointerActive = true;
                setTimeout(() => { navPointerActive = false; }, 0);
            }
        };
        document.addEventListener('mousedown', onNavPointerDown, true);
        window.addEventListener('nola:preferences-changed', onPrefsChanged);
        void refreshCorePreferences('conversations').catch(() => {
            if (!disposed && !error) error = 'settings.readFailed';
        });
        return () => {
            if (filters) filters.conversationQuery = query;
            disposed = true;
            exportController?.abort();
            loadController?.abort();
            document.removeEventListener('mousedown', onNavPointerDown, true);
            window.removeEventListener('nola:preferences-changed', onPrefsChanged);
        };
    });
    export async function mutateMessage(operation: 'branch' | 'truncate', messageId: string, captured: ConversationOperationOwner) { if (current(captured) && messageIds.includes(messageId)) return await mutate(operation, messageId); }
    export async function createConversation() {
        if (editing && !await finishRenameForNavigation()) return;
        return await mutate('create');
    }
    export async function duplicateConversation() { return await mutate('branch', null); }
    export async function renameConversationById(id: string, nextTitle: string, expectedRevision?: number): Promise<string | undefined> {
        const target = conversations.find(i => i.conversationId === id) ?? (active?.conversationId === id ? active : undefined);
        return !target || metadataLocked ? 'chatConversations.writeFailed' : await mutate('rename', undefined, target, nextTitle, expectedRevision ?? target.revision);
    }
    async function mutate(operation: 'create' | 'rename' | 'delete' | 'branch' | 'truncate', explicitMessageId?: string | null, rowTarget?: ChatConversation, explicitTitle?: string, explicitRevision?: number) {
        const target = rowTarget ?? active;
        if (operation !== 'create' && target && handoffLocked(target)) return 'chatConversations.locked';
        const blockedByRun = () => busy && operation !== 'create' && operation !== 'rename' && (!target || target.conversationId === activeId) && !(operation === 'branch' && canBranchDuringMaintenance);
        if (navigationDisabled || writing || blockedByRun()) return;
        const initialQuery = query;
        const captured = owner();
        if (operation !== 'rename' && (!await discardRename() || !current(captured) || metadataLocked)) return;
        if (rowTarget && (!['rename', 'delete'].includes(operation) || !conversations.some(i => i.conversationId === rowTarget.conversationId))) return;
        const messageId = explicitMessageId === undefined ? selectedMessageId : explicitMessageId;
        if (operation !== 'create' && !target) return;
        if ((operation === 'branch' && !hasMessages) || (operation === 'truncate' && !messageId)) return;
        const renameExpectedRevision = explicitRevision ?? (editingTarget?.id === target?.conversationId ? editingTarget?.expectedRevision : undefined) ?? target?.revision ?? 0;
        let body: unknown;
        try { body = operation === 'create' ? { permissionProfile: creationPermissionProfile } : operation === 'rename' ? conversationTitleRequest(explicitTitle ?? title, renameExpectedRevision) : operation === 'branch' ? conversationBranchRequest(messageId) : operation === 'truncate' ? conversationTruncateRequest(messageId!) : undefined; }
        catch { if (operation === 'rename') renameError = 'chatConversations.invalidTitle'; else error = 'chatConversations.invalidTitle'; return 'chatConversations.invalidTitle'; }
        writing = true; if (operation === 'rename') renameError = ''; else error = '';
        try {
            if (operation === 'delete' || operation === 'truncate' || operation === 'branch') {
                const accepted = await (confirm ?? confirmation!.ask)({ title: t($locale, `chatConversations.${operation}Title`), description: t($locale, operation === 'branch' && !messageId ? 'chatConversations.branchWholeBody' : `chatConversations.${operation}Body`, { name: target!.title }), confirmLabel: t($locale, operation === 'branch' && !messageId ? 'chatConversations.branchWhole' : `chatConversations.${operation}`), destructive: operation !== 'branch' });
                const boundaryValid = explicitMessageId === undefined ? selectedMessageId === messageId : explicitMessageId === null || messageIds.includes(explicitMessageId);
                if (!accepted || !current(captured) || blockedByRun() || (operation !== 'delete' && !boundaryValid)) return;
            }
            if (!current(captured)) return;
            const path = operation === 'create' ? '/api/chat/conversations' : `${conversationUrl(target!.conversationId)}${operation === 'branch' || operation === 'truncate' ? `/${operation}` : ''}`;
            const result = await api<Record<string, unknown>>(path, { method: operation === 'delete' ? 'DELETE' : operation === 'rename' ? 'PATCH' : 'POST', ...(body === undefined ? {} : { body: JSON.stringify(body) }) });
            let conversation: ChatConversation | undefined;
            if (['create', 'rename', 'branch'].includes(operation)) conversation = parseChatConversation(operation === 'branch' ? result.conversation : result);
            else if (result.ok !== true) throw new Error();
            if (operation === 'rename' && conversation!.conversationId !== target!.conversationId) throw new Error();
            if (disposed) return;
            const type = ({ create: 'created', rename: 'renamed', delete: 'deleted', branch: 'branched', truncate: 'truncated' } as const)[operation];
            onchange?.({ type, conversationId: operation === 'create' ? conversation!.conversationId : target!.conversationId, ...(conversation ? { conversation } : {}) });
            if (current(captured)) {
                if (operation === 'rename') await closeRename(); else editingTarget = null;
                if ((operation === 'create' || operation === 'branch') && conversation) {
                    // Publish the exact created row before selection so the active-id effect
                    // doesn't start a second list fetch with the previous conversation owner.
                    const id = conversation.conversationId;
                    conversations = cachedConversations = [conversation, ...conversations.filter(item => item.conversationId !== id)];
                    cachedConversationsRevision = relayTransportRevision();
                    if (initialQuery && query === initialQuery && !matchesSearch(conversation, query.trim().toLocaleLowerCase($locale))) query = '';
                    onselect(conversation, operation === 'create');
                    await tick();
                    if (!disposed) void refresh();
                    return;
                }
            }
            await refresh();
        } catch (cause) { if (current(captured)) { const key = conversationErrorKey(cause, operation === 'create' ? 'create' : 'write'); if (operation === 'rename') renameError = key; else error = key; return key; } }
        finally { if (!disposed) writing = false; }
    }
    function dismissActions(button: HTMLButtonElement) {
        const menu = button.closest('details');
        if (menu) { menu.open = false; menu.querySelector('summary')?.focus({ preventScroll: true }); }
    }

    async function copyId(target: ChatConversation, button: HTMLButtonElement) {
        dismissActions(button);
        const copied = await copyTextToClipboard(target.conversationId);
        if (copied) pushToast(t($locale, 'chatConversations.idCopied'), 'success', 2300, 'conversation-action');
        else pushToast(t($locale, 'chatConversations.idCopyFailed'), 'error');
    }

    async function download(format: 'text' | 'markdown' | 'json', target: ChatConversation, button: HTMLButtonElement) {
        if (exporting || menuLocked(target) || !conversations.some(i => i.conversationId === target.conversationId)) return;
        dismissActions(button);
        const captured = owner(), controller = new AbortController();
        exportController = controller;
        exporting = target.conversationId;
        error = '';
        try {
            let filename: string, blob: Blob;
            if (format === 'text') {
                ({ filename, blob } = await textTranscript(target.conversationId, $locale, controller.signal));
            } else {
                const result = parseConversationExport(await api(conversationUrl(target.conversationId) + '/export?format=' + format, { signal: controller.signal }));
                filename = result.filename;
                blob = new Blob([result.content], { type: format === 'json' ? 'application/json;charset=utf-8' : 'text/markdown;charset=utf-8' });
            }
            if (controller.signal.aborted || !current(captured) || handoffLocked(target)) return;
            const href = URL.createObjectURL(blob);
            const link = document.createElement('a'); link.href = href; link.download = filename;
            document.body.append(link); link.click(); link.remove(); setTimeout(() => URL.revokeObjectURL(href), 1000);
        } catch { if (!controller.signal.aborted && current(captured)) error = 'chatConversations.exportFailed'; }
        finally { if (!disposed) exporting = null; }
    }
</script>

<svelte:window onbeforeunload={e => { if (acceptsWorkspaceUnload(e) && renameDirty) { e.preventDefault(); e.returnValue = ''; } }} />
{#if !confirm}<ConfirmationDialog bind:this={confirmation} />{/if}
{#snippet computerEntry()}
    {#if onhandoff}
        {@const label = [t($locale, 'chatConversations.computerChats'), hostName].filter(Boolean).join(' · ')}
        <button type="button" class="list-action handoff-entry" data-testid="computer-chats" data-conversation-nav
            aria-label={label} title={label} disabled={metadataLocked} onclick={pickHandoff}>
            <PrototypeIcon name="host" size={20} />
        </button>
    {/if}
{/snippet}
<section class="conversation-manager" class:page-list={layout === 'page'} class:sidebar-list={layout === 'sidebar'} aria-label={t($locale, 'chatInspector.list.conversations')}>
    {#if layout === 'page'}
        <header class="list-heading mobile-root-heading">
            <h1>{t($locale, 'chatInspector.list.conversations')}</h1>
            <div class="list-actions">
                {@render computerEntry()}
                <button type="button" bind:this={createButton} class="list-action new-conversation" data-conversation-nav
                    aria-label={t($locale, 'shell.conversations.new')} title={t($locale, 'shell.conversations.new')}
                    disabled={navigationDisabled || writing} onclick={() => createConversation()}>
                    <PrototypeIcon name="edit" size={19} />
                </button>
            </div>
        </header>
    {/if}
    {#if layout === 'sidebar' || conversations.length || query}
        <div class="search-row">
            <label class="conversation-search">
                <span class="sr-only">{t($locale, 'chatConversations.search')}</span>
                <PrototypeIcon name="search" size={16} />
                <input type="search" bind:this={searchInput} bind:value={query} placeholder={t($locale, 'chatConversations.search')} title={t($locale, 'chatConversations.localSearch')} />
                {#if oncommands && !query}<button type="button" class="search-keys" title={t($locale, 'commandPalette.title')} aria-label={t($locale, 'commandPalette.title')} aria-keyshortcuts="Control+K Meta+K" onclick={oncommands}>{shortcutLabel('K')}</button>{/if}
            </label>
            {#if layout === 'sidebar'}{@render computerEntry()}{/if}
        </div>
    {/if}
    {#if error}<p class="error" role="alert">{t($locale, error)}</p>{/if}
    {#if loadError}
        <div class="empty-state" role="alert">
            <p class="error">{t($locale, loadError)}</p>
            <button type="button" class="clear-search-btn" disabled={loading} onclick={() => refresh()}>{t($locale, 'chatConversations.refresh')}</button>
        </div>
    {/if}
    {#if loading}<p class="initial-load-status" role="status" class:sr-only={loaded || conversations.length > 0}>{t($locale, 'chatConversations.loading')}</p>{/if}
    {#snippet conversationRow(conversation: ChatConversation)}
        {@const protectedRow = handoffLocked(conversation)}
        {@const archived = isConversationArchived(conversation, autoArchiveDays, activeId)}
        <div class="conversation-row" class:is-editing={editing === conversation.conversationId} role="group" data-conversation-id={conversation.conversationId} oncontextmenu={e => openRowContextMenu(e, conversation)}>
            {#if editing === conversation.conversationId && !protectedRow}
                <form class="rename-form" onsubmit={e => { e.preventDefault(); void mutate('rename', undefined, conversation); }}>
                    <input bind:this={renameInput} bind:value={title} aria-label={t($locale, 'chatConversations.titleField')} disabled={metadataLocked} required oninput={() => { if (renameError) renameError = ''; }} oncompositionend={() => (renameCompositionEndMs = Date.now())} onblur={e => renameBlur(e, conversation)} onkeydown={e => { if (isImeComposingKeyEvent(e, renameCompositionEndMs)) { if (e.key === 'Enter') e.preventDefault(); return; } if (e.key === 'Escape' && !metadataLocked) { e.preventDefault(); void closeRename(); } }} />
                    <button type="submit" class="rename-icon-btn primary" aria-label={t($locale, writing ? 'models.saving' : 'chatConversations.save')} title={t($locale, writing ? 'models.saving' : 'chatConversations.save')} disabled={metadataLocked}><PrototypeIcon name="check" size={14} /></button>
                    <button type="button" class="rename-icon-btn cancel" aria-label={t($locale, 'chatConversations.cancel')} title={t($locale, 'chatConversations.cancel')} disabled={metadataLocked} onclick={closeRename}><PrototypeIcon name="close" size={14} /></button>
                </form>
                {#if renameError}<p class="error rename-error" role="alert">{t($locale, renameError)}</p>{/if}
            {:else}
                <button type="button" class="conversation" data-conversation-nav aria-current={highlightSelection && activeId === conversation.conversationId ? 'true' : undefined} disabled={navigationDisabled || writing} onclick={() => selectConversation(conversation)}>
                    <span class="sr-only">{t($locale, 'chatConversations.open')} </span>
                    <span class="conversation-heading">
                        {#if protectedRow}
                            <span class="lock-mark" role="img" aria-label={t($locale, 'chatConversations.locked')}
                                title={t($locale, 'chatConversations.locked')}><ChatHandoffLock /></span>
                        {/if}
                        {#if conversation.isPinned}<span class="pin-indicator" role="img" aria-label={t($locale, 'chatConversations.pinned')}><PrototypeIcon name="pin" size={12} /></span>{/if}
                        {#if conversation.botId}
                            {@const botDisplayName = conversation.botName || 'Bot'}
                            {@const rowTitle = labelFor(conversation)}
                            <span class="conv-bot-prefix" title={botDisplayName}>
                                <span class="conv-bot-avatar" style:background={conversation.botAvatarImage ? 'transparent' : identitySolid(conversation.botAvatarColor)} aria-hidden="true">
                                    {#if conversation.botAvatarImage}<img src={conversation.botAvatarImage} alt="" />{:else}{avatarInitial(botDisplayName)}{/if}
                                </span>
                                <span class="conv-bot-name">{botDisplayName}</span>
                            </span>
                            {#if rowTitle.toLowerCase() !== botDisplayName.toLowerCase()}
                                <span class="bot-topic" title={rowTitle}>{rowTitle}</span>
                            {:else}
                                {@const botTopic = protectedRow ? t($locale, 'chatConversations.locked') : conversation.preview || (activeId === conversation.conversationId ? activePreview : '') || t($locale, 'shell.conversations.new')}
                                <span class="bot-topic muted" title={botTopic}>{botTopic}</span>
                            {/if}
                        {:else}
                            <span title={labelFor(conversation)}>{labelFor(conversation)}</span>
                        {/if}
                        <small title={conversationFullTime(conversation.updatedAt)}>{conversationTime(conversation.updatedAt)}</small>
                    </span>
                    {#if !protectedRow}
                        {@const live = $liveChats[conversation.conversationId]}
                        {@const rowPreview = conversation.preview || (activeId === conversation.conversationId ? activePreview : '')}
                        {#if live}
                            <span class="row-preview live" class:waiting={live.waiting}><span class="live-dot" class:waiting={live.waiting} aria-hidden="true"></span>{live.text}</span>
                        {:else if rowPreview && rowPreview !== labelFor(conversation)}<span class="row-preview">{rowPreview}</span>{/if}
                    {/if}
                </button>
            {/if}
            <details class="row-actions" hidden={protectedRow || editing === conversation.conversationId} use:dismissibleDisclosure>
                <summary aria-label={t($locale, 'chatConversations.actionsFor', { name: labelFor(conversation) })} title={t($locale, 'chatConversations.actionsFor', { name: labelFor(conversation) })} aria-disabled={menuLocked(conversation)} onclick={e => { if (menuLocked(conversation)) e.preventDefault(); }}><PrototypeIcon name="more" size={16} /></summary>
                <div class="row-action-buttons" popover="manual" use:anchoredPopover={{ width: 208, height: 440 }}>
                    <button type="button" disabled={metadataLocked} onclick={e => shelve(conversation, { isPinned: !conversation.isPinned }, e.currentTarget)}>{t($locale, conversation.isPinned ? 'chatConversations.unpin' : 'chatConversations.pin')}</button>
                    <button type="button" data-testid="archive-conversation" disabled={metadataLocked} onclick={e => shelve(conversation, { isArchived: !archived }, e.currentTarget)}>{t($locale, archived ? 'chatConversations.unarchive' : 'chatConversations.archive')}</button>
                    <button type="button" data-testid="rename-conversation" disabled={metadataLocked} onclick={e => rename(conversation, e.currentTarget)}>{t($locale, 'chatConversations.rename')}</button>
                    <button type="button" data-testid="copy-conversation-id" disabled={metadataLocked} onclick={e => void copyId(conversation, e.currentTarget)}>{t($locale, 'chatConversations.copyId')}</button>
                    <button type="button" data-testid="export-conversation-text" disabled={metadataLocked || !!exporting} onclick={e => void download('text', conversation, e.currentTarget)}>{t($locale, 'chatConversations.exportText')}</button>
                    <button type="button" disabled={metadataLocked || !!exporting} onclick={e => void download('markdown', conversation, e.currentTarget)}>{t($locale, 'chatConversations.exportMarkdown')}</button>
                    <button type="button" disabled={metadataLocked || !!exporting} onclick={e => void download('json', conversation, e.currentTarget)}>{t($locale, 'chatConversations.exportJson')}</button>
                    {#if activeId === conversation.conversationId && showHistoryActions}
                        <div class="history-actions">
                            <button type="button" disabled={branchLocked || !hasMessages} onclick={() => mutate('branch')}>{t($locale, selectedMessageId ? 'chatConversations.branch' : 'chatConversations.branchWhole')}</button>
                            {#if selectedMessageId}<button type="button" disabled={locked} onclick={() => mutate('truncate')}>{t($locale, 'chatConversations.truncate')}</button>{/if}
                            {#if selectedMessageId || (busy && canBranchDuringMaintenance)}<p class="muted">{t($locale, busy && canBranchDuringMaintenance ? 'chatConversations.compactionCopyHint' : 'chatConversations.selectionHint')}</p>{/if}
                        </div>
                    {/if}
                    <div class="menu-divider" aria-hidden="true"></div>
                    <button type="button" class="danger" disabled={rowLocked(conversation)} onclick={e => deleteRow(conversation, e.currentTarget)}>{t($locale, 'chatConversations.delete')}</button>
                </div>
            </details>
        </div>
    {/snippet}
    {#snippet collapsibleSection(icon: IconName, label: string, count: number, expanded: boolean, extraClass: string, titleText: string | undefined, onclick: () => void, items: ChatConversation[], dragKey?: string, position = 0)}
        {@const live = expanded ? undefined : liveIn(items)}
        <div
            class="workspace-group-container"
            class:dragging={dragKey !== undefined && draggingWorkspaceKey === dragKey}
            class:drag-over={dragKey !== undefined && dropTargetWorkspaceKey === dragKey && draggingWorkspaceKey !== dragKey}
            role={dragKey !== undefined ? 'group' : undefined}
            class:drop-after={dropAfter}
            ondragover={dragKey !== undefined ? e => {
                if (draggingWorkspaceKey === null) return;
                e.preventDefault();
                if (e.dataTransfer) e.dataTransfer.dropEffect = 'move';
                dropTargetWorkspaceKey = dragKey;
                dropAfter = targetAfter(e, e.currentTarget);
            } : undefined}
            ondragleave={dragKey !== undefined ? e => {
                if (dropTargetWorkspaceKey === dragKey && !(e.relatedTarget instanceof Node && e.currentTarget.contains(e.relatedTarget))) {
                    dropTargetWorkspaceKey = null;
                }
            } : undefined}
            ondrop={dragKey !== undefined ? e => {
                e.preventDefault();
                const src = draggingWorkspaceKey ?? parseWorkspaceDragPayload(e.dataTransfer?.getData('text/plain'));
                if (src !== null) reorderWorkspaceGroups(src, dragKey, targetAfter(e, e.currentTarget));
                draggingWorkspaceKey = dropTargetWorkspaceKey = null;
            } : undefined}
        >
            <div class="workspace-heading">
                <button
                    type="button"
                    class="workspace-group-header {extraClass}"
                    class:collapsed={!expanded}
                    aria-expanded={expanded}
                    title={titleText}
                    aria-keyshortcuts={dragKey !== undefined ? 'Alt+ArrowUp Alt+ArrowDown' : undefined}
                    onkeydown={dragKey !== undefined ? e => workspaceKeyDown(e, dragKey, position) : undefined}
                    draggable={dragKey !== undefined && partitioned.workspaceGroups.length > 1}
                    ondragstart={dragKey !== undefined ? e => {
                        draggingWorkspaceKey = dragKey;
                        if (e.dataTransfer) {
                            e.dataTransfer.effectAllowed = 'move';
                            e.dataTransfer.setData('text/plain', WS_DRAG_PREFIX + dragKey);
                        }
                    } : undefined}
                    ondragend={dragKey !== undefined ? () => { draggingWorkspaceKey = dropTargetWorkspaceKey = null; } : undefined}
                    {onclick}
                >
                    <span class="group-chevron" aria-hidden="true"><PrototypeIcon name="chevron" size={12} /></span>
                    <span class="group-icon" aria-hidden="true"><PrototypeIcon name={icon} size={13} /></span>
                    <span class="group-name">{label}</span>
                    {#if live}<span class="live-dot" class:waiting={live.waiting} role="img" aria-label={live.text} title={live.text}></span>{/if}
                    <span class="group-count">{count}</span>
                </button>
                {#if dragKey !== undefined && partitioned.workspaceGroups.length > 1}
                    <div class="workspace-moves">
                        {#each [-1, 1] as direction}
                            {@const action = t($locale, direction < 0 ? 'settings.moveWorkspaceUp' : 'settings.moveWorkspaceDown')}
                            <button type="button" class:up={direction < 0}
                                aria-label={action + ' · ' + label} title={action + (direction < 0 ? '  Alt ↑' : '  Alt ↓')}
                                disabled={!partitioned.workspaceGroups[position + direction]}
                                onclick={() => moveWorkspace(dragKey, position, direction < 0 ? -1 : 1)}>
                                <PrototypeIcon name="chevron" size={13} />
                            </button>
                        {/each}
                    </div>
                {/if}
            </div>
            {#if expanded}{#each items as conversation (conversation.conversationId)}{@render conversationRow(conversation)}{/each}{/if}
        </div>
    {/snippet}
    <div class="conversation-list" bind:this={listElement}>
        {#if query.trim()}
            {#each visible as conversation (conversation.conversationId)}{@render conversationRow(conversation)}{/each}
        {:else}
            {#if partitioned.pinned.length > 0}<h3 class="group-title">{t($locale, 'chatConversations.pinned')}</h3>{#each partitioned.pinned as conversation (conversation.conversationId)}{@render conversationRow(conversation)}{/each}{/if}
            {#if groupByWorkspace}
                {#each partitioned.workspaceGroups as group, position (group.key)}
                    <div class="workspace-group-flip" animate:flip={{ duration: 220 }}>
                        {@render collapsibleSection(conceptIcons.workspace, group.label, group.items.length, !collapsedWorkspaces.has(group.key), '', group.fullPath, () => toggleWorkspaceSection(group.key), group.items, group.key, position)}
                    </div>
                {/each}
            {:else}
                {#each partitioned.activeList as conversation, index (conversation.conversationId)}
                    {#if (layout !== 'sidebar' || partitioned.pinned.length > 0) && (index === 0 || conversationGroup(conversation) !== conversationGroup(partitioned.activeList[index - 1]))}<h3 class="group-title">{conversationGroup(conversation)}</h3>{/if}
                    {@render conversationRow(conversation)}
                {/each}
            {/if}
            {#if partitioned.archived.length > 0}
                <div class="archived-divider" aria-hidden="true"></div>
                {@render collapsibleSection(conceptIcons.archive, t($locale, 'chatConversations.archived'), partitioned.archived.length, archivedExpanded, 'archived-group-header', autoArchiveDays > 0 ? t($locale, 'settings.conversations.autoArchiveDays', { days: autoArchiveDays }) : undefined, () => { archivedExpanded = !archivedExpanded; }, partitioned.archived)}
            {/if}
        {/if}
    </div>
    {#if layout === 'page' && loaded && !loadError && !conversations.length && !query}
        <div class="empty-state first-conversation">
            <PrototypeIcon name="chat" size={32} />
            <strong>{t($locale, 'chatConversations.firstTitle')}</strong>
            <p>{t($locale, 'chatConversations.firstPrompt')}</p>
            <button type="button" class="start-chat primary" data-conversation-nav
                disabled={navigationDisabled || writing} onclick={() => createConversation()}>
                <PrototypeIcon name="edit" size={18} />
                {t($locale, 'shell.conversations.new')}
            </button>
        </div>
    {:else if loaded && !loading && !loadError && !visible.length}
        <div class="empty-state">
            <p role="status">{t($locale, query.trim() ? 'chatConversations.empty' : 'chatConversations.noConversations')}</p>
            {#if query.trim()}
                <button type="button" class="clear-search-btn" onclick={() => { query = ''; searchInput?.focus(); }}>{t($locale, 'memoryCenter.clearSearch')}</button>
            {/if}
        </div>
    {/if}
</section>
<style>
    .conversation-manager { display: grid; gap: 12px; min-width: 0; }
    .list-heading, .list-actions { display: flex; align-items: center; }
    .list-heading { justify-content: space-between; gap: 8px; min-width: 0; }
    .list-heading h1 { margin: 0; min-width: 0; overflow-wrap: anywhere; }
    @media (min-width: 761px) { .list-heading h1 { font-size: 1.375rem; line-height: 1.25; font-weight: 650; } }
    .list-actions { flex: none; gap: 2px; }
    .list-action {
        display: inline-grid; place-items: center; flex: none; min-width: 44px; min-height: 44px;
        padding: 0; border: 0; border-radius: 50%; background: transparent; color: var(--content);
        box-shadow: none; transition: background-color var(--motion-fast) ease, transform var(--motion-fast) ease;
    }
    @media (hover: hover) { .list-action:hover:not(:disabled) { background: var(--row-hover); } }
    .list-action:active:not(:disabled) { transform: scale(.94); background: var(--row-hover); }
    .sidebar-list .handoff-entry { color: var(--muted); }
    .search-row { display: flex; align-items: center; gap: 6px; min-width: 0; }
    .sidebar-list .search-row { position: sticky; top: 0; z-index: 4; background: var(--sidebar-bg); padding: 2px 0 6px; }
    .conversation-search { flex: 1; display: flex; align-items: center; gap: 8px; min-width: 0; height: 34px; box-sizing: border-box; padding: 0 9px 0 11px; background: var(--surface); border: 1px solid var(--glass-rim); border-radius: 999px; color: var(--muted); transition: border-color var(--motion-fast) ease, background-color var(--motion-fast) ease, box-shadow var(--motion-fast) ease; }
    .conversation-search:hover { border-color: var(--control-hover-border); }
    .conversation-search:focus-within, .conversation-search:focus { border-color: var(--input-focus-border); background: var(--surface); box-shadow: 0 0 0 2px color-mix(in srgb, var(--content) 6%, transparent); }
    .conversation-search input { min-height: 0; height: 100%; padding: 0; border: 0; border-radius: 0; background: transparent; box-shadow: none; font-size: var(--text-panel); }
    .search-keys { flex: none; min-height: 0; height: 22px; margin-inline-end: -4px; padding: 0 6px; border: 0; border-radius: 999px; background: var(--row-hover); box-shadow: none; color: var(--muted); font-size: var(--text-micro); font-weight: 550; }
    .conversation-search input { text-overflow: ellipsis; }
    .search-keys:hover { color: var(--content); }
    @media (hover: none), (max-width: 760px) { .search-keys { display: none; } }
    .conversation-search input:hover, .conversation-search input:focus { border-color: transparent; outline: none; box-shadow: none; }
    .conversation-heading > .pin-indicator { display: inline-flex; flex: none; color: var(--muted); align-self: center; } .rename-error { margin: 4px 0 0 4px; font-size: var(--text-caption); }
    .conversation-heading > .conv-bot-prefix { display: inline-flex; align-items: center; gap: 5px; flex: 0 1 auto; min-width: 26px; max-width: 48%; }
    .conv-bot-avatar { width: 18px; height: 18px; border-radius: 50%; display: inline-grid; place-items: center; color: #fff; font-size: var(--text-micro); font-weight: 700; overflow: hidden; flex: none; line-height: 1; }
    .conv-bot-avatar img { width: 100%; height: 100%; object-fit: cover; display: block; }
    .conv-bot-name { font-size: inherit; font-weight: 600; color: var(--content); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
    .group-title { display: flex; align-items: center; gap: 12px; font-size: var(--text-caption); line-height: 1.25rem; color: var(--muted); margin: 12px 0 4px; font-weight: 600; }
    .workspace-group-flip { min-width: 0; }
    .workspace-group-container { display: grid; gap: 3px; min-width: 0; border-radius: 10px; transition: opacity 150ms ease, transform 150ms ease, box-shadow 150ms ease; }
    .workspace-group-container.dragging { opacity: 0.45; transform: scale(0.985); }
    .workspace-group-container.drag-over { box-shadow: inset 0 2px 0 var(--brand, var(--content)); }
    .workspace-group-header { display: flex; align-items: center; gap: 6px; width: 100%; min-height: 28px; margin-top: 8px; padding: 3px 8px; border: 0; border-radius: 8px; background: transparent; box-shadow: none; color: var(--muted); font-size: var(--text-caption); font-weight: 600; text-align: left; cursor: grab; transition: background-color 140ms ease, color 140ms ease; }
    .workspace-group-container.drag-over.drop-after { box-shadow: inset 0 -2px 0 var(--brand, var(--content)); }
    .workspace-heading { display: flex; align-items: center; gap: 2px; min-width: 0; }
    .workspace-heading .workspace-group-header { min-width: 0; flex: 1; }
    .workspace-group-header[draggable="true"]:active { cursor: grabbing; }
    .workspace-group-header[draggable="false"] { cursor: pointer; }
    .workspace-heading button:focus-visible { outline-offset: -2px; }
    .workspace-moves { display: flex; align-items: center; }
    .workspace-moves button { display: grid; place-items: center; width: 24px; min-height: 28px; padding: 0; box-shadow: none; border: 0; border-radius: 7px; color: var(--muted); background: transparent; }
    .workspace-moves button:not(:disabled):hover { color: var(--content); background: var(--composer-pill-hover-bg); }
    .workspace-moves button:disabled { opacity: 0.42; }
    .workspace-moves button :global(svg) { transform: rotate(90deg); }
    .workspace-moves button.up :global(svg) { transform: rotate(-90deg); }
    @media (hover: hover) and (pointer: fine) {
        .workspace-moves { opacity: 0; pointer-events: none; transition: opacity 120ms ease; }
        .workspace-heading:hover .workspace-moves, .workspace-heading:focus-within .workspace-moves { opacity: 1; pointer-events: auto; }
    }
    .workspace-group-header:first-child { margin-top: 2px; } .workspace-group-header:hover { background: var(--composer-pill-hover-bg); color: var(--content); }
    .workspace-group-header .group-chevron { display: inline-flex; align-items: center; transition: transform 160ms ease; transform: rotate(90deg); opacity: 0.72; }
    .workspace-group-header.collapsed .group-chevron { transform: rotate(0deg); }
    .workspace-group-header .group-icon { display: inline-flex; align-items: center; opacity: 0.85; flex: none; }
    .workspace-group-header .group-name { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .workspace-group-header .group-count { flex: none; font-size: var(--text-micro); font-weight: 600; line-height: 1; padding: 2px 6px; border-radius: 999px; background: var(--accent-subtle); color: var(--muted); font-variant-numeric: tabular-nums; }
    .archived-divider { height: 1px; background: var(--hairline); margin: 10px 4px 4px; } .archived-group-header { margin-top: 0; border-radius: 8px; }
    .conversation-list { display: grid; gap: 3px; }
    .conversation-row { scroll-margin-block-end: var(--mobile-navigation-clearance, 8px); position: relative; display: grid; grid-template-columns: minmax(0, 1fr); min-width: 0; }
    .conversation-row:has(.row-actions[open]) { z-index: 20; }
    .conversation { display: grid; align-content: center; gap: 4px; min-width: 0; width: 100%; border: 1px solid transparent; border-radius: 10px; background: transparent; color: var(--content); padding: 7px 36px 7px 11px; min-height: 36px; text-align: left; overflow-wrap: anywhere; font-size: var(--text-panel); }
    .conversation:hover:not(:disabled) { background: var(--sidebar-hover-bg); border-color: transparent; }
    .conversation[aria-current], .conversation[aria-current]:hover { background: var(--sidebar-active-bg); border-color: transparent; box-shadow: none; color: var(--content); font-weight: 575; }
    .conversation[aria-current] .conversation-heading > span { font-weight: 575; }
    .conversation-heading { display: flex; align-items: center; gap: 6px; min-width: 0; }
    .conversation-heading .bot-topic::before { content: '·'; margin-inline-end: 6px; color: var(--ink-muted); }
    .conversation-heading > span { flex: 1; min-width: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; font-weight: 500; }
    .conversation-heading small { flex-shrink: 0; max-width: 30%; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; color: var(--muted); font-size: var(--text-caption); font-weight: 400; }
    .page-list { display: grid; gap: 8px; }
    .page-list .conversation-search { height: 44px; background: var(--surface); border-radius: 16px; }
    .page-list .conversation-search:hover { background: var(--surface-elevated); } .page-list .conversation-search:not(:focus-within) { border-color: transparent; }
    .page-list .conversation-search input { font-size: max(16px, 1rem); min-width: 0; }
    .page-list .conversation-list { max-height: none; overflow: visible; gap: 0; }
    /* A directory is one plain list. Hairlines separate rows; cards do not stack. */
    .page-list .conversation-row { border-bottom: 1px solid var(--row-divider); }
    .page-list .conversation-row:active { background: var(--row-hover); }
    .page-list .conversation-row .conversation { padding: 11px 48px 11px 0; border-radius: 0; gap: 2px; min-height: 64px; align-content: center; }
    .page-list .row-preview { font-size: .9375rem; line-height: 1.4; }
    .page-list .conv-bot-avatar { width: 22px; height: 22px; font-size: var(--text-micro); }
    .page-list .conversation-row .conversation-heading small { font-variant-numeric: tabular-nums; }
    .page-list .conversation-row .conversation:is(:hover, :active, [aria-current]) { background: transparent; }
    .page-list .conversation-heading > span { font-size: var(--text-section); line-height: 1.375rem; font-weight: 550; }

    /* A row with one line is as tall as its line and its padding, so the title stays when a second line comes. */
    .sidebar-list .conversation { min-height: 0; padding: 8px 12px; gap: 3px; border-radius: 10px; }
    .sidebar-list .conversation-heading > span { font-size: var(--text-panel); line-height: 1.1875rem; } .sidebar-list .conversation-heading small { font-size: var(--text-caption); font-variant-numeric: tabular-nums; }
    .row-preview.live { display: flex; align-items: center; gap: 6px; }
    .row-preview.waiting { color: var(--warning); }
    .row-preview { font-size: var(--text-caption); line-height: 1rem; color: var(--muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .sidebar-list .list-heading { min-height: 28px; padding-inline: 10px 0; flex-wrap: nowrap; gap: 6px; }
    .sidebar-list .conversation-search { height: 36px; padding-left: 11px; gap: 7px; } .sidebar-list .conversation-search input { min-height: 0; height: 100%; font-size: var(--text-detail); }
    .sidebar-list .group-title { margin-left: 12px; margin-top: 4px; }
    .sidebar-list .row-actions { top: 6px; right: 4px; } .sidebar-list .row-actions > summary { width: 32px; height: 32px; min-width: 32px; min-height: 32px; padding: 0; }
    .empty-state { display: flex; flex-direction: column; align-items: center; gap: 8px; padding: 16px 10px; text-align: center; }
    .empty-state p { margin: 0; font-size: var(--text-panel); line-height: 1.5; text-wrap: balance; }
    .first-conversation { flex: 1; justify-content: center; color: var(--content-muted); }
    .first-conversation strong { font-size: 1.0625rem; color: var(--content); }
    .first-conversation p { font-size: .9375rem; }
    .first-conversation .start-chat {
        display: inline-flex; align-items: center; justify-content: center; gap: 8px;
        min-height: 44px; margin-top: 8px; padding: 8px 20px; border-radius: 999px;
        font-size: .9375rem; font-weight: 600;
    }
    @media (max-width: 760px) {
        .page-list { display: flex; flex-direction: column; flex: 1; }
        .page-list .conversation-list:empty { display: none; }
    }
    @media (pointer: coarse), (max-width: 760px) {
        .empty-state .clear-search-btn, .conversation-search { min-height: 44px; }
    }
    .clear-search-btn { min-width: 0; min-height: 28px; padding: 4px 12px; border-radius: 999px; border: 1px solid var(--border); background: var(--surface); box-shadow: none; color: var(--content); font-size: var(--text-caption); font-weight: 500; cursor: pointer; transition: background-color var(--motion-fast) ease, border-color var(--motion-fast) ease; }
    .clear-search-btn:hover { background: var(--surface-elevated); border-color: color-mix(in srgb, var(--content) 24%, var(--border)); }
    .muted { font-size: var(--text-caption); margin: 0; }
    .row-actions { position: absolute; top: 6px; right: 6px; z-index: 2; } .row-actions[open] { z-index: 25; } .row-actions[hidden] { display: none; }
    .row-actions > summary { position: relative; width: 36px; height: 36px; min-width: 36px; min-height: 36px; display: grid; place-items: center; cursor: pointer; list-style: none; border: 0; border-radius: 8px; color: var(--muted); transition: opacity var(--motion-fast) ease, background-color var(--motion-fast) ease, color var(--motion-fast) ease; }
    .row-actions > summary:hover:not([aria-disabled='true']) { background: var(--composer-pill-hover-bg); color: var(--content); }
    .row-actions > summary::-webkit-details-marker { display: none; } .row-actions > summary[aria-disabled='true'] { color: var(--muted); background: var(--panel); cursor: not-allowed; }
    .page-list .row-actions { top: 50%; right: -8px; translate: 0 -50%; } .page-list .row-actions > summary { width: 40px; height: 40px; min-width: 40px; min-height: 40px; color: var(--muted); }
    .conversation-heading .lock-mark { display: inline-flex; flex: none; align-self: center; }
    .row-action-buttons { position: fixed; inset: auto; margin: 0; box-sizing: border-box; overflow-y: auto; scroll-padding-block: 6px; color: var(--content); flex-direction: column; gap: 2px; padding: 5px; border-radius: 12px; background: var(--dialog-bg, var(--surface)); border: 1px solid var(--dialog-border, var(--border)); box-shadow: var(--shadow-float); backdrop-filter: var(--glass-filter); -webkit-backdrop-filter: var(--glass-filter); }
    .row-action-buttons:popover-open { display: flex; }
    .history-actions { display: flex; flex-direction: column; gap: 2px; width: 100%; border-top: 1px solid var(--hairline); padding-top: 4px; margin-top: 2px; }
    .history-actions p { width: 100%; padding: 4px 10px; font-size: var(--text-caption); } .menu-divider { height: 1px; background: var(--hairline); margin: 2px 4px; }
    .row-action-buttons button { display: flex; align-items: center; justify-content: flex-start; width: 100%; min-width: 0; min-height: 30px; text-align: left; padding: 6px 10px; border-radius: 8px; border: none; box-shadow: none; background: transparent; color: var(--content); font-size: var(--text-detail); font-weight: 450; white-space: normal; overflow-wrap: anywhere; transition: background-color 120ms ease, color 120ms ease; }
    .row-action-buttons button:hover:not(:disabled) { background: var(--composer-pill-hover-bg); } .row-action-buttons button:focus-visible { outline-offset: -2px; }
    @media (max-width: 760px), (pointer: coarse) { .row-action-buttons button { min-height: 44px; font-size: var(--text-panel); } }
    .row-action-buttons > .danger { color: var(--danger-button-text, var(--danger)); background: transparent; border: none; font-weight: 500; }
    .row-action-buttons > .danger:hover:not(:disabled) { background: var(--danger-bg); }
    .rename-form { min-height: 38px; border-radius: 8px; background: color-mix(in srgb, var(--accent, var(--info)) 10%, var(--surface)); border: 1px solid color-mix(in srgb, var(--accent, var(--info)) 35%, transparent); padding: 4px 6px 4px 10px; display: flex; align-items: center; gap: 4px; min-width: 0; box-sizing: border-box; }
    .rename-form input { flex: 1; min-width: 0; min-height: 0; padding: 0; font-size: var(--text-panel); font-weight: 500; color: var(--content); background: transparent; border: none; border-radius: 0; box-shadow: none; outline: none; }
    .rename-form input:hover, .rename-form input:focus { border: none; outline: none; box-shadow: none; }
    .rename-icon-btn { width: 24px; height: 24px; min-width: 24px; min-height: 24px; padding: 0; border: none; border-radius: 6px; box-shadow: none; display: inline-flex; align-items: center; justify-content: center; flex: none; cursor: pointer; transition: background-color 120ms ease, color 120ms ease, opacity 120ms ease; }
    .rename-icon-btn.primary { background: var(--primary-bg); border: 1px solid var(--primary-border); color: var(--on-primary-btn, var(--on-primary)); padding-inline: 0; }
    .rename-icon-btn.primary:hover:not(:disabled) { background: var(--primary-hover-bg); border-color: var(--primary-hover-border); color: var(--on-primary-btn, var(--on-primary)); }
    .rename-icon-btn.primary:active:not(:disabled) { background: var(--primary-active-bg); border-color: var(--primary-hover-border); color: var(--on-primary-btn, var(--on-primary)); }
    .rename-icon-btn.cancel { background: transparent; color: var(--muted); } .rename-icon-btn.cancel:hover:not(:disabled) { background: var(--composer-pill-hover-bg); color: var(--content); }
    @media (hover: hover) {
        .conversation:not([aria-current]):not(:disabled):hover { background: var(--sidebar-hover-bg); border-color: transparent; }
        .conversation[aria-current]:not(:disabled):hover { background: var(--sidebar-active-bg); }
        .sidebar-list .conversation-row:is(:hover, :focus-within, :has(details[open])) small { visibility: hidden; }
        .row-actions:not([open]) > summary { opacity: 0; }
        .conversation-row:hover .row-actions > summary, .conversation-row:focus-within .row-actions > summary, .row-actions[open] > summary { opacity: 1; }
    }
    @media (hover: none) { .sidebar-list .conversation { padding-right: 44px; } }
    @media (max-width: 760px) { .page-list .conversation-heading > span { font-size: 1rem; line-height: 1.4375rem; } }
    @media (max-width: 760px), (pointer: coarse) {
        .sidebar-list .conversation { min-height: 44px; } .sidebar-list .conversation-search { height: 44px; }
        .sidebar-list .row-actions { top: 0; right: 0; } .sidebar-list .row-actions > summary { width: 44px; height: 44px; min-width: 44px; min-height: 44px; }
    }
</style>
