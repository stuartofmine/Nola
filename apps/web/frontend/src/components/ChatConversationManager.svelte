<script module lang="ts">
    import type { ChatConversation } from '../lib/chatConversations';

    let cachedConversations: ChatConversation[] = [];
    let cachedConversationsLoaded = false;
</script>

<script lang="ts">
    import { listV2Conversations } from '../lib/v2Chat';
    import { workspaceUnloadScope } from '../lib/workspacePageLocation';
    const acceptsWorkspaceUnload = workspaceUnloadScope();
    import { dismissibleDisclosure } from '../lib/dismissibleDisclosure';
    import { onMount, tick, untrack } from 'svelte';
    import { api } from '../lib/api';
    import { conversationErrorKey } from '../lib/conversationErrors';
    import { locale, t } from '../lib/i18n';
    import { isImeComposingKeyEvent } from '../lib/ime';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    import ConversationRowDetails from './ConversationRowDetails.svelte';
    import PrototypeIcon from './PrototypeIcon.svelte';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import { parseChatConversation, conversationUrl, conversationTitleRequest, conversationBranchRequest, conversationTruncateRequest, parseConversationExport, sameConversationOperation, displayConversationTitle, workspaceDisplayName, isConversationAutoArchived } from '../lib/chatConversations';
    import type { ConversationOperationOwner } from '../lib/chatConversations';
    import { conversationPinRequest, conversationPinConfirmed } from '../lib/chatConversations';
    import { committedConversationConfiguration } from '../lib/conversationConfigurationCommit';
    import { readWebPreferences, writeWebPreferences } from '../lib/webPreferences';
    interface Change { type: 'created' | 'renamed' | 'deleted' | 'branched' | 'truncated' | 'refreshed'; conversationId: string; conversation?: ChatConversation }
    interface Props { activePreview?: string; layout?: 'page' | 'sidebar'; highlightSelection?: boolean; navigationDisabled?: boolean; activeId: string | null; generation: number; busy?: boolean; hasMessages?: boolean; canBranchDuringMaintenance?: boolean; showHistoryActions?: boolean; selectedMessageId?: string | null; messageIds?: string[]; writing?: boolean; confirm?: ConfirmationHandle['ask']; onselect: (conversation: ChatConversation) => void; onchange?: (event: Change) => void }
    let { activePreview = '', layout = 'sidebar', highlightSelection = true, navigationDisabled = false, activeId, generation, busy = false, hasMessages = false, canBranchDuringMaintenance = false, showHistoryActions = true, selectedMessageId = null, messageIds = [], writing = $bindable(false), confirm, onselect, onchange }: Props = $props();
    let createButton: HTMLButtonElement;
    export function focusCreateEntry() { createButton?.focus(); }
    let confirmation = $state<ConfirmationHandle>();
    let conversations = $state<ChatConversation[]>(cachedConversations);
    let loaded = $state(cachedConversationsLoaded);
    let loading = $state(false);
    let query = $state('');
    let error = $state('');
    let renameError = $state('');
    let loadError = $state('');
    let title = $state('');
    let editingTarget = $state<{ id: string; baseline: string; expectedRevision: number } | null>(null);
    const editing = $derived(editingTarget?.id ?? null);
    let renameInput = $state<HTMLInputElement>();
    let renameOpener: HTMLElement | undefined;
    let renameCompositionEndMs = 0;
    const COLLAPSED_WS_KEY = 'nola.web.collapsedWorkspaces.v1';
    function loadCollapsedWorkspaces(): Set<string> {
        try {
            const raw = localStorage.getItem(COLLAPSED_WS_KEY);
            if (!raw) return new Set();
            const arr = JSON.parse(raw);
            return Array.isArray(arr) ? new Set(arr.filter((v): v is string => typeof v === 'string')) : new Set();
        } catch {
            return new Set();
        }
    }
    let listElement: HTMLDivElement;
    let initialPrefs = readWebPreferences();
    let autoArchiveDays = $state(initialPrefs.conversationAutoArchiveDays);
    let groupByWorkspace = $state(initialPrefs.groupConversationsByWorkspace);
    let collapsedWorkspaces = $state<Set<string>>(loadCollapsedWorkspaces());
    let archivedExpanded = $state(false);
    function toggleWorkspaceSection(key: string) {
        const next = new Set(collapsedWorkspaces);
        if (next.has(key)) next.delete(key);
        else next.add(key);
        collapsedWorkspaces = next;
        try { localStorage.setItem(COLLAPSED_WS_KEY, JSON.stringify([...next])); } catch {}
    }
    function openRowContextMenu(event: MouseEvent, conversation: ChatConversation) {
        if (editing === conversation.conversationId || menuLocked(conversation)) return;
        event.preventDefault();
        const row = event.currentTarget as HTMLElement | null;
        const menu = row?.querySelector<HTMLDetailsElement>('details.row-actions');
        if (!menu) return;
        if (listElement) {
            for (const other of listElement.querySelectorAll<HTMLDetailsElement>('details.row-actions[open]')) {
                if (other !== menu) other.open = false;
            }
        }
        menu.open = true;
        menu.querySelector<HTMLElement>('summary')?.focus({ preventScroll: true });
    }
    async function rename(conversation: ChatConversation, opener?: HTMLElement) {
        if (rowLocked(conversation)) return;
        const captured = owner();
        if (editing === conversation.conversationId) { renameInput?.focus(); return; }
        if (!await discardRename() || !current(captured)) return;
        const menu = opener?.closest('details'); if (menu) menu.open = false;
        renameOpener = menu?.querySelector('summary') ?? undefined;
        title = conversation.title;
        renameError = '';
        editingTarget = { id: conversation.conversationId, baseline: conversation.title, expectedRevision: conversation.revision };
        await tick(); renameInput?.focus(); renameInput?.select();
    }
    async function closeRename() {
        editingTarget = null; renameError = ''; await tick();
        if (renameOpener?.isConnected) renameOpener.focus();
        renameOpener = undefined;
    }
    async function deleteRow(conversation: ChatConversation, opener: HTMLButtonElement) {
        const captured = owner();
        await mutate('delete', undefined, conversation);
        await tick();
        if (!current(captured)) return;
        if (opener.isConnected && !opener.disabled) {
            const menu = opener.closest('details');
            if (menu) menu.open = true;
            opener.focus();
        }
        else listElement?.querySelector<HTMLElement>('.conversation[aria-current]')?.focus();
    }
    let disposed = false;
    let mounted = false;
    let loadVersion = $state(0);
    let loadController: AbortController | undefined;
    const locked = $derived(navigationDisabled || busy || writing);
    const branchLocked = $derived(navigationDisabled || writing || (busy && !canBranchDuringMaintenance));
    function menuLocked(target: ChatConversation) {
        return rowLocked(target) && !(target.conversationId === activeId && showHistoryActions && !branchLocked && hasMessages);
    }
    function rowLocked(target?: ChatConversation) {
        return navigationDisabled || writing || (busy && (!target || target.conversationId === activeId));
    }
    const renameDirty = $derived(editingTarget !== null && title !== editingTarget.baseline);
    const active = $derived(conversations.find(item => item.conversationId === activeId));
    function labelFor(conversation: ChatConversation): string {
        return displayConversationTitle(conversation.title, t($locale, 'shell.conversations.new'));
    }
    const visible = $derived.by(() => {
        const trimmed = query.trim();
        const q = trimmed ? trimmed.toLocaleLowerCase($locale) : '';
        const list = q
            ? conversations.filter(
                  item =>
                      labelFor(item).toLocaleLowerCase($locale).includes(q) ||
                      item.title.toLocaleLowerCase($locale).includes(q) ||
                      (item.workspaceRoot ?? '').toLocaleLowerCase($locale).includes(q),
              )
            : [...conversations];
        return list.sort((a, b) => Number(b.isPinned) - Number(a.isPinned));
    });
    const partitioned = $derived.by(() => {
        const pinned: ChatConversation[] = [];
        const activeList: ChatConversation[] = [];
        const archived: ChatConversation[] = [];
        const nowMs = Date.now();
        for (const conv of visible) {
            if (conv.isPinned) {
                pinned.push(conv);
            } else if (isConversationAutoArchived(conv, autoArchiveDays, activeId, nowMs)) {
                archived.push(conv);
            } else {
                activeList.push(conv);
            }
        }
        const workspaceGroups: Array<{ key: string; label: string; fullPath: string; items: ChatConversation[] }> = [];
        if (groupByWorkspace) {
            const byKey = new Map<string, { key: string; label: string; fullPath: string; items: ChatConversation[]; latestMs: number }>();
            const defaultLabel = t($locale, 'chatConversations.defaultWorkspace');
            for (const conv of activeList) {
                const key = (conv.workspaceRoot ?? '').trim();
                const updatedMs = Date.parse(conv.updatedAt) || 0;
                const existing = byKey.get(key);
                if (existing) {
                    existing.items.push(conv);
                    if (updatedMs > existing.latestMs) existing.latestMs = updatedMs;
                } else {
                    byKey.set(key, {
                        key,
                        label: workspaceDisplayName(key, defaultLabel),
                        fullPath: key || defaultLabel,
                        items: [conv],
                        latestMs: updatedMs,
                    });
                }
            }
            for (const group of [...byKey.values()].sort((a, b) => b.latestMs - a.latestMs)) {
                workspaceGroups.push({ key: group.key, label: group.label, fullPath: group.fullPath, items: group.items });
            }
        }
        return { pinned, activeList, archived, workspaceGroups };
    });
    const owner = (): ConversationOperationOwner => ({ conversationId: activeId, generation });
    const current = (captured: ConversationOperationOwner) => !disposed && sameConversationOperation(captured, owner());
    let cachedLocale = '';
    let fmtTodayTime: Intl.DateTimeFormat | null = null;
    let fmtMonthDay: Intl.DateTimeFormat | null = null;
    let fmtMonthDayYear: Intl.DateTimeFormat | null = null;
    let fmtMonthYear: Intl.DateTimeFormat | null = null;
    let fmtFullDateTime: Intl.DateTimeFormat | null = null;
    let fmtRelDay: Intl.RelativeTimeFormat | null = null;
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
        const date = new Date(value);
        if (!Number.isFinite(date.getTime())) return '—';
        ensureFormatters($locale);
        const today = new Date();
        if (date.toDateString() === today.toDateString()) return fmtTodayTime!.format(date);
        return date.getFullYear() !== today.getFullYear() ? fmtMonthDayYear!.format(date) : fmtMonthDay!.format(date);
    }
    function conversationFullTime(value: string): string {
        const date = new Date(value);
        if (!Number.isFinite(date.getTime())) return '—';
        ensureFormatters($locale);
        return fmtFullDateTime!.format(date);
    }
    function conversationGroup(conversation: ChatConversation): string {
        if (conversation.isPinned) return t($locale, 'chatConversations.pinned');
        if (layout === 'sidebar') return t($locale, 'chatConversations.recent');
        ensureFormatters($locale);
        const date = new Date(conversation.updatedAt), today = new Date(), yesterday = new Date();
        yesterday.setDate(today.getDate() - 1);
        if (date.toDateString() === today.toDateString()) return fmtRelDay!.format(0, 'day');
        if (date.toDateString() === yesterday.toDateString()) return fmtRelDay!.format(-1, 'day');
        return Number.isFinite(date.getTime()) ? fmtMonthYear!.format(date) : t($locale, 'chatConversations.recent');
    }
    async function discardRename(): Promise<boolean> {
        if (!renameDirty) return true;
        const captured = owner();
        writing = true;
        try {
            const accepted = await (confirm ?? confirmation!.ask)({ title: t($locale, 'chatConversations.discardRenameTitle'), description: t($locale, 'chatConversations.discardRenameBody'), confirmLabel: t($locale, 'chatConversations.discardRename'), destructive: true });
            if (!current(captured)) return false;
            if (accepted) editingTarget = null;
            return accepted;
        } finally {
            if (!disposed) writing = false;
            await tick();
            if (current(captured) && editing) renameInput?.focus();
        }
    }
    async function selectConversation(conversation: ChatConversation) {
        const captured = owner();
        if (navigationDisabled || writing || !current(captured)) return;
        onselect(conversation);
    }
    async function pin(target: ChatConversation, opener: HTMLButtonElement) {
        if (rowLocked(target) || !conversations.some(item => item.conversationId === target.conversationId)) return;
        const menu = opener.closest('details');
        if (menu) menu.open = false;
        const focusTarget = menu?.querySelector('summary') ?? opener;
        const captured = owner();
        const expectedPinned = target.isPinned;
        writing = true; error = '';
        try {
            const path = `${conversationUrl(target.conversationId)}/configuration`;
            const configuration = await api(path);
            if (!current(captured)) return;
            const request = conversationPinRequest(configuration, expectedPinned);
            const receipt = committedConversationConfiguration(await api(path, { method: 'PATCH', body: JSON.stringify(request) }));
            if (!conversationPinConfirmed(receipt, request)) throw new Error();
            if (current(captured)) await refresh();
        } catch (cause) { if (current(captured)) error = conversationErrorKey(cause, 'write'); }
        finally {
            if (!disposed) writing = false;
            await tick();
            if (current(captured) && focusTarget.isConnected) focusTarget.focus();
        }
    }
    export async function refresh() {
        const captured = owner();
        const version = ++loadVersion;
        loadController?.abort(); const request = new AbortController(); loadController = request;
        loading = true;
        try { const result = await listV2Conversations(request.signal); if (current(captured) && version === loadVersion) {
                conversations = result; loadError = ''; loaded = true;
                cachedConversations = result; cachedConversationsLoaded = true;
                const selected = result.find(item => item.conversationId === activeId);
                if (selected) onchange?.({type: 'refreshed', conversationId: selected.conversationId, conversation: selected});
            } }
        catch (cause) { if (current(captured) && version === loadVersion && !request.signal.aborted) loadError = conversationErrorKey(cause, 'load'); }
        finally { if (!disposed && version === loadVersion) loading = false; }
    }
    $effect(() => { generation; if (mounted) untrack(() => { editingTarget = null; }); });
    $effect(() => {
        const currentActiveId = activeId;
        generation;
        if (mounted) {
            untrack(() => {
                error = '';
                loadError = '';
                if (currentActiveId && !conversations.some(item => item.conversationId === currentActiveId)) {
                    void refresh();
                }
            });
        }
    });
    onMount(() => {
        mounted = true;
        void refresh();
        const onPrefsChanged = () => {
            const next = readWebPreferences();
            autoArchiveDays = next.conversationAutoArchiveDays;
            groupByWorkspace = next.groupConversationsByWorkspace;
        };
        window.addEventListener('nola:preferences-changed', onPrefsChanged);
        void api<{ autoArchiveDays?: number; groupByWorkspace?: boolean }>('/api/settings/conversations')
            .then(res => {
                if (disposed || !res) return;
                const patch: Partial<ReturnType<typeof readWebPreferences>> = {};
                if (typeof res.autoArchiveDays === 'number' && Number.isFinite(res.autoArchiveDays) && res.autoArchiveDays >= 0 && res.autoArchiveDays <= 365) {
                    autoArchiveDays = Math.round(res.autoArchiveDays);
                    patch.conversationAutoArchiveDays = autoArchiveDays;
                }
                if (typeof res.groupByWorkspace === 'boolean') {
                    groupByWorkspace = res.groupByWorkspace;
                    patch.groupConversationsByWorkspace = groupByWorkspace;
                }
                if (Object.keys(patch).length > 0) writeWebPreferences(patch);
            })
            .catch(() => {});
        return () => {
            disposed = true;
            loadController?.abort();
            window.removeEventListener('nola:preferences-changed', onPrefsChanged);
        };
    });
    export async function mutateMessage(operation: 'branch' | 'truncate', messageId: string, captured: ConversationOperationOwner) {
        if (!current(captured) || !messageIds.includes(messageId)) return;
        return await mutate(operation, messageId);
    }
    export async function createConversation() { return await mutate('create'); }
    export async function duplicateConversation() { return await mutate('branch', null); }
    export async function renameConversationById(id: string, nextTitle: string, expectedRevision?: number): Promise<string | undefined> {
        const target = conversations.find(item => item.conversationId === id) ?? (active?.conversationId === id ? active : undefined);
        if (!target || rowLocked(target)) return 'chatConversations.writeFailed';
        return await mutate('rename', undefined, target, nextTitle, expectedRevision ?? target.revision);
    }
    async function mutate(operation: 'create' | 'rename' | 'delete' | 'branch' | 'truncate', explicitMessageId?: string | null, rowTarget?: ChatConversation, explicitTitle?: string, explicitRevision?: number) {
        const target = rowTarget ?? active;
        const blockedByRun = () => busy && operation !== 'create' &&
            (!target || target.conversationId === activeId) && !(operation === 'branch' && canBranchDuringMaintenance);
        if (navigationDisabled || writing || blockedByRun()) return;
        const captured = owner();
        if (operation !== 'rename' && (!await discardRename() || !current(captured))) return;
        if (rowTarget && (!['rename', 'delete'].includes(operation) || !conversations.some(item => item.conversationId === rowTarget.conversationId))) return;
        const messageId = explicitMessageId === undefined ? selectedMessageId : explicitMessageId;
        if (operation !== 'create' && !target) return;
        if ((operation === 'branch' && !hasMessages) || (operation === 'truncate' && !messageId)) return;
        const renameTitle = explicitTitle ?? title;
        const renameExpectedRevision = explicitRevision ?? (editingTarget?.id === target?.conversationId ? editingTarget?.expectedRevision : undefined) ?? target?.revision ?? 0;
        let body: unknown;
        try { body = operation === 'create' ? {} : operation === 'rename' ? conversationTitleRequest(renameTitle, renameExpectedRevision) : operation === 'branch' ? conversationBranchRequest(messageId) : operation === 'truncate' ? conversationTruncateRequest(messageId!) : undefined; }
        catch {
            if (operation === 'rename') renameError = 'chatConversations.invalidTitle';
            else error = 'chatConversations.invalidTitle';
            return 'chatConversations.invalidTitle';
        }
        writing = true;
        if (operation === 'rename') renameError = '';
        else error = '';
        try {
            if (operation === 'delete' || operation === 'truncate' || operation === 'branch') {
                const descriptionKey = operation === 'branch' && !messageId ? 'chatConversations.branchWholeBody' : `chatConversations.${operation}Body`;
                const confirmKey = operation === 'branch' && !messageId ? 'chatConversations.branchWhole' : `chatConversations.${operation}`;
                const accepted = await (confirm ?? confirmation!.ask)({ title: t($locale, `chatConversations.${operation}Title`), description: t($locale, descriptionKey, { name: target!.title }), confirmLabel: t($locale, confirmKey), destructive: operation !== 'branch' });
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
                if ((operation === 'create' || operation === 'branch') && conversation) onselect(conversation);
            }
            await refresh();
        } catch (cause) { if (current(captured)) { const key = conversationErrorKey(cause, operation === 'create' ? 'create' : 'write'); if (operation === 'rename') renameError = key; else error = key; return key; } }
        finally { if (!disposed) writing = false; }
    }
    async function download(format: 'markdown' | 'json', target = active) {
        if (rowLocked(target) || !target || !conversations.some(item => item.conversationId === target.conversationId)) return;
        const captured = owner();
        writing = true; error = '';
        try {
            const result = parseConversationExport(await api(`${conversationUrl(target.conversationId)}/export?format=${format}`));
            if (!current(captured)) return;
            const href = URL.createObjectURL(new Blob([result.content], { type: format === 'json' ? 'application/json;charset=utf-8' : 'text/markdown;charset=utf-8' }));
            const link = document.createElement('a'); link.href = href; link.download = result.filename;
            document.body.append(link); link.click(); link.remove();
            setTimeout(() => URL.revokeObjectURL(href), 1000);
        } catch { if (current(captured)) error = 'chatConversations.exportFailed'; }
        finally { if (!disposed) writing = false; }
    }
</script>

<svelte:window onbeforeunload={event => { if (!acceptsWorkspaceUnload(event)) return; if (renameDirty) { event.preventDefault(); event.returnValue = ''; } }} />
{#if !confirm}<ConfirmationDialog bind:this={confirmation} />{/if}
{#snippet createEntry()}
    <button type="button" bind:this={createButton} class="new-conversation" class:icon-only={layout === 'sidebar'} aria-label={t($locale, 'shell.conversations.new')} title={t($locale, 'shell.conversations.new')} disabled={navigationDisabled || writing} onclick={() => mutate('create')}><svg aria-hidden="true" viewBox="0 0 24 24"><path d="M12 5v14M5 12h14" /></svg>{#if layout !== 'sidebar'}<span>{t($locale, 'shell.conversations.new')}</span>{/if}</button>
{/snippet}
<section class="conversation-manager" class:page-list={layout === 'page'} class:sidebar-list={layout === 'sidebar'} aria-label={t($locale, 'chatInspector.list.conversations')}>
    {#if layout === 'page'}
        <header class="list-heading">
            <h1>{t($locale, 'chatInspector.list.conversations')}</h1>{@render createEntry()}
        </header>
    {/if}
    <div class="search-row">
        <label class="conversation-search"><span class="sr-only">{t($locale, 'chatConversations.search')}</span><svg aria-hidden="true" viewBox="0 0 24 24"><circle cx="10.5" cy="10.5" r="7"/><path d="m16 16 5 5"/></svg><input type="search" bind:value={query} placeholder={t($locale, 'chatConversations.search')} title={t($locale, 'chatConversations.localSearch')} /></label>
    </div>

    {#if error || loadError}<p class="error" role="alert">{t($locale, error || loadError)}</p>{/if}
    {#if loading}<p role="status" class:sr-only={loaded || conversations.length > 0}>{t($locale, 'chatConversations.loading')}</p>{/if}
    {#snippet conversationRow(conversation: ChatConversation)}
        <div
            class="conversation-row"
            class:is-editing={editing === conversation.conversationId}
            role="group"
            data-conversation-id={conversation.conversationId}
            oncontextmenu={event => openRowContextMenu(event, conversation)}
        >
            {#if editing === conversation.conversationId}
                <form class="rename-form" onsubmit={event => { event.preventDefault(); void mutate('rename', undefined, conversation); }}>
                    <input
                        bind:this={renameInput}
                        bind:value={title}
                        aria-label={t($locale, 'chatConversations.titleField')}
                        disabled={rowLocked(conversation)}
                        required
                        oninput={() => { if (renameError) renameError = ''; }}
                        oncompositionend={() => (renameCompositionEndMs = Date.now())}
                        onkeydown={event => {
                            if (isImeComposingKeyEvent(event, renameCompositionEndMs)) {
                                if (event.key === 'Enter') event.preventDefault();
                                return;
                            }
                            if (event.key === 'Escape' && !rowLocked(conversation)) {
                                event.preventDefault();
                                void closeRename();
                            }
                        }}
                    />
                    <button
                        type="submit"
                        class="rename-icon-btn primary"
                        aria-label={t($locale, writing ? 'models.saving' : 'chatConversations.save')}
                        title={t($locale, writing ? 'models.saving' : 'chatConversations.save')}
                        disabled={rowLocked(conversation)}
                    >
                        <svg aria-hidden="true" viewBox="0 0 16 16"><path d="M3.2 8.4 6.5 11.6 12.8 4.6" /></svg>
                    </button>
                    <button
                        type="button"
                        class="rename-icon-btn cancel"
                        aria-label={t($locale, 'chatConversations.cancel')}
                        title={t($locale, 'chatConversations.cancel')}
                        disabled={rowLocked(conversation)}
                        onclick={closeRename}
                    >
                        <svg aria-hidden="true" viewBox="0 0 16 16"><path d="M4.2 4.2 11.8 11.8M11.8 4.2 4.2 11.8" /></svg>
                    </button>
                </form>
                {#if renameError}<p class="error rename-error" role="alert">{t($locale, renameError)}</p>{/if}
            {:else}
                <button type="button" class="conversation" aria-current={highlightSelection && activeId === conversation.conversationId ? 'true' : undefined} disabled={navigationDisabled || writing} onclick={() => selectConversation(conversation)}>
                    <span class="sr-only">{t($locale, 'chatConversations.open')} </span>
                    <span class="conversation-heading">
                        {#if conversation.isPinned}
                            <svg class="pin-indicator" aria-label={t($locale, 'chatConversations.pinned')} viewBox="0 0 16 16"><path d="M9.8 2.2 13.8 6.2 11.5 8.5l.8 2.2-1.1 1.1-3-3-3.4 3.4-.8-.8 3.4-3.4-3-3 1.1-1.1 2.2.8z" /></svg>
                        {/if}
                        <span title={labelFor(conversation)}>{labelFor(conversation)}</span><small title={conversationFullTime(conversation.updatedAt)}>{conversationTime(conversation.updatedAt)}</small>
                    </span>
                    {#if layout === 'sidebar'}
                        {@const rowPreview = conversation.preview || (activeId === conversation.conversationId ? activePreview : '')}
                        {#if rowPreview}
                            <span class="sidebar-preview">{rowPreview}</span>
                        {/if}
                    {/if}
                    {#if layout === 'page'}<ConversationRowDetails conversationId={conversation.conversationId} version={JSON.stringify([generation, loadVersion, conversation.updatedAt, conversation.revision])} />{/if}
                </button>
            {/if}
            <details class="row-actions" hidden={editing === conversation.conversationId} use:dismissibleDisclosure
                ontoggle={event => {
                    const menu = event.currentTarget;
                    if (menu.open) menu.closest('.conversation-row')?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
                }}>
                <summary aria-label={t($locale, 'chatConversations.actionsFor', {name: labelFor(conversation)})} title={t($locale, 'chatConversations.actionsFor', {name: labelFor(conversation)})} aria-disabled={menuLocked(conversation)} onclick={event => { if (menuLocked(conversation)) event.preventDefault(); }}><PrototypeIcon name="more" size={16} /></summary>
                <div class="row-action-buttons">
                    <button type="button" disabled={rowLocked(conversation)} onclick={event => pin(conversation, event.currentTarget)}>{t($locale, conversation.isPinned ? 'chatConversations.unpin' : 'chatConversations.pin')}</button>
                    <button type="button" disabled={rowLocked(conversation)} onclick={event => rename(conversation, event.currentTarget)}>{t($locale, 'chatConversations.rename')}</button>
                    <button type="button" disabled={rowLocked(conversation)} onclick={event => { const menu = event.currentTarget.closest('details'); if (menu) menu.open = false; void download('markdown', conversation); }}>{t($locale, 'chatConversations.exportMarkdown')}</button>
                    <button type="button" disabled={rowLocked(conversation)} onclick={event => { const menu = event.currentTarget.closest('details'); if (menu) menu.open = false; void download('json', conversation); }}>{t($locale, 'chatConversations.exportJson')}</button>
                    {#if activeId === conversation.conversationId && showHistoryActions}
                        <div class="history-actions">
                            <button type="button" disabled={branchLocked || !hasMessages} onclick={() => mutate('branch')}>{t($locale, selectedMessageId ? 'chatConversations.branch' : 'chatConversations.branchWhole')}</button>
                            {#if selectedMessageId}
                                <button type="button" disabled={locked} onclick={() => mutate('truncate')}>{t($locale, 'chatConversations.truncate')}</button>
                            {/if}
                            {#if selectedMessageId || (busy && canBranchDuringMaintenance)}
                                <p class="muted">{t($locale, busy && canBranchDuringMaintenance ? 'chatConversations.compactionCopyHint' : 'chatConversations.selectionHint')}</p>
                            {/if}
                        </div>
                    {/if}
                    <div class="menu-divider" aria-hidden="true"></div>
                    <button type="button" class="danger" disabled={rowLocked(conversation)} onclick={event => deleteRow(conversation, event.currentTarget)}>{t($locale, 'chatConversations.delete')}</button>
                </div>
            </details>
        </div>
    {/snippet}
    <div class="conversation-list" bind:this={listElement}>
        {#if query.trim()}
            {#each visible as conversation (conversation.conversationId)}
                {@render conversationRow(conversation)}
            {/each}
        {:else}
            {#if partitioned.pinned.length > 0}
                <h3 class="group-title">{t($locale, 'chatConversations.pinned')}</h3>
                {#each partitioned.pinned as conversation (conversation.conversationId)}
                    {@render conversationRow(conversation)}
                {/each}
            {/if}
            {#if groupByWorkspace}
                {#each partitioned.workspaceGroups as group (group.key)}
                    {@const isCollapsed = collapsedWorkspaces.has(group.key)}
                    <button
                        type="button"
                        class="workspace-group-header"
                        class:collapsed={isCollapsed}
                        aria-expanded={!isCollapsed}
                        title={group.fullPath}
                        onclick={() => toggleWorkspaceSection(group.key)}
                    >
                        <span class="group-chevron" aria-hidden="true"><PrototypeIcon name="chevron" size={12} /></span>
                        <span class="group-icon" aria-hidden="true"><PrototypeIcon name="folder" size={13} /></span>
                        <span class="group-name">{group.label}</span>
                        <span class="group-count">{group.items.length}</span>
                    </button>
                    {#if !isCollapsed}
                        {#each group.items as conversation (conversation.conversationId)}
                            {@render conversationRow(conversation)}
                        {/each}
                    {/if}
                {/each}
            {:else}
                {#each partitioned.activeList as conversation, index (conversation.conversationId)}
                    {#if (layout !== 'sidebar' || partitioned.pinned.length > 0) && (index === 0 || conversationGroup(conversation) !== conversationGroup(partitioned.activeList[index - 1]))}
                        <h3 class="group-title">{conversationGroup(conversation)}</h3>
                    {/if}
                    {@render conversationRow(conversation)}
                {/each}
            {/if}
            {#if partitioned.archived.length > 0}
                <div class="archived-divider" aria-hidden="true"></div>
                <button
                    type="button"
                    class="workspace-group-header archived-group-header"
                    class:collapsed={!archivedExpanded}
                    aria-expanded={archivedExpanded}
                    title={autoArchiveDays > 0 ? t($locale, 'settings.conversations.autoArchiveDays', { days: autoArchiveDays }) : undefined}
                    onclick={() => { archivedExpanded = !archivedExpanded; }}
                >
                    <span class="group-chevron" aria-hidden="true"><PrototypeIcon name="chevron" size={12} /></span>
                    <span class="group-icon" aria-hidden="true"><PrototypeIcon name="clock" size={13} /></span>
                    <span class="group-name">{t($locale, 'chatConversations.archived')}</span>
                    <span class="group-count">{partitioned.archived.length}</span>
                </button>
                {#if archivedExpanded}
                    {#each partitioned.archived as conversation (conversation.conversationId)}
                        {@render conversationRow(conversation)}
                    {/each}
                {/if}
            {/if}
        {/if}
    </div>
    {#if !loading && !loadError && !visible.length}
        <div class="empty-state">
            <p class="muted">{t($locale, query.trim() ? 'chatConversations.empty' : 'chatConversations.noConversations')}</p>
            {#if query.trim()}
                <button type="button" class="clear-search-btn" onclick={() => { query = ''; }}>
                    {t($locale, 'memoryCenter.clearSearch')}
                </button>
            {/if}
        </div>
    {/if}
</section>
<style>
    .conversation-manager { display: grid; gap: 12px; min-width: 0; }
    .list-heading { display: flex; align-items: center; justify-content: space-between; gap: 12px; min-width: 0; }
    .list-heading h1 { font-size: 28px; line-height: 36px; font-weight: 650; margin: 0; min-width: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
    .new-conversation { display: inline-flex; align-items: center; justify-content: flex-start; gap: 6px; min-height: 44px; max-width: 100%; flex-shrink: 0; padding: 6px 10px; border: 0; border-radius: 999px; background: transparent; color: var(--muted); text-align: start; }
    .new-conversation span { min-width: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
    svg { width: 20px; height: 20px; flex: none; fill: none; stroke: currentColor; stroke-width: 1.6; }
    .search-row { display: flex; align-items: center; gap: 6px; min-width: 0; }
    .sidebar-list .search-row {
        position: sticky;
        top: 0;
        z-index: 4;
        background: var(--sidebar-bg);
        padding: 8px 0 10px;
        margin-top: -2px;
    }
    .conversation-search {
        flex: 1;
        display: flex;
        align-items: center;
        gap: 8px;
        min-width: 0;
        height: 34px;
        box-sizing: border-box;
        padding-left: 11px;
        padding-right: 9px;
        background: var(--composer-pill-bg);
        border: 1px solid transparent;
        border-radius: 10px;
        color: var(--muted);
        transition: border-color var(--motion-fast) ease, background-color var(--motion-fast) ease, box-shadow var(--motion-fast) ease;
    }
    .conversation-search svg { width: 15px; height: 15px; opacity: 0.72; }
    .conversation-search:hover {
        background: var(--composer-pill-hover-bg);
    }
    .conversation-search:focus-within,
    .conversation-search:focus {
        border-color: var(--input-focus-border);
        background: var(--surface);
        box-shadow: 0 0 0 2px color-mix(in srgb, var(--content) 6%, transparent);
    }
    .conversation-search input { min-height: 0; height: 100%; padding: 0; border: 0; border-radius: 0; background: transparent; box-shadow: none; font-size: 13.5px; }
    .conversation-search input:hover, .conversation-search input:focus { border-color: transparent; outline: none; box-shadow: none; }
    .pin-indicator { width: 10px; height: 10px; flex: none; color: var(--muted); align-self: center; }
    .rename-error { margin: 4px 0 0 4px; font-size: 12px; }
    .sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
    .group-title { display: flex; align-items: center; gap: 12px; font-size: 12px; line-height: 20px; color: var(--muted); margin: 12px 0 4px; font-weight: 600; }
    .page-list .group-title::after { content: ''; flex: 1; height: 1px; background: var(--hairline); }
    .workspace-group-header {
        display: flex; align-items: center; gap: 6px; width: 100%; min-height: 28px;
        margin-top: 8px; padding: 3px 8px; border: 0; border-radius: 8px;
        background: transparent; box-shadow: none; color: var(--muted);
        font-size: 11.5px; font-weight: 600; text-align: left; cursor: pointer;
        transition: background-color 140ms ease, color 140ms ease;
    }
    .workspace-group-header:first-child { margin-top: 2px; }
    .workspace-group-header:hover { background: var(--composer-pill-hover-bg); color: var(--content); }
    .workspace-group-header .group-chevron { display: inline-flex; align-items: center; transition: transform 160ms ease; transform: rotate(90deg); opacity: 0.72; }
    .workspace-group-header.collapsed .group-chevron { transform: rotate(0deg); }
    .workspace-group-header .group-icon { display: inline-flex; align-items: center; opacity: 0.85; flex: none; }
    .workspace-group-header .group-name { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .workspace-group-header .group-count {
        flex: none; font-size: 10.5px; font-weight: 600; line-height: 1;
        padding: 2px 6px; border-radius: 999px;
        background: var(--accent-subtle); color: var(--muted); font-variant-numeric: tabular-nums;
    }
    .archived-divider { height: 1px; background: var(--hairline); margin: 10px 4px 4px; }
    .archived-group-header { margin-top: 0; border-radius: 8px; }
    .conversation-list { display: grid; gap: 3px; }
    .conversation-row { scroll-margin-block-end: var(--mobile-navigation-clearance, 8px); position: relative; display: grid; grid-template-columns: minmax(0, 1fr); min-width: 0; }
    .conversation-row:has(.row-actions[open]) { z-index: 20; }
    .conversation { display: grid; align-content: center; gap: 4px; min-width: 0; width: 100%; border: 1px solid transparent; border-radius: 10px; background: transparent; color: var(--content); padding: 7px 36px 7px 11px; min-height: 36px; text-align: left; overflow-wrap: anywhere; font-size: 13.5px; }
    .conversation:hover:not(:disabled) { background: var(--sidebar-hover-bg); border-color: transparent; }
    .conversation[aria-current], .conversation[aria-current]:hover { background: var(--sidebar-active-bg); border-color: transparent; box-shadow: none; color: var(--content); font-weight: 575; }
    .conversation[aria-current] .conversation-heading > span { font-weight: 575; }
    @media (hover: hover) { .conversation:not([aria-current]):not(:disabled):hover { background: var(--sidebar-hover-bg); border-color: transparent; } .conversation[aria-current]:not(:disabled):hover { background: var(--sidebar-active-bg); } }
    .conversation-heading { display: flex; align-items: baseline; gap: 8px; min-width: 0; }
    .conversation-heading > span { flex: 1; min-width: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; font-weight: 500; }
    .conversation-heading small { flex-shrink: 0; max-width: 30%; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; color: var(--muted); font-size: 12px; font-weight: 400; }
    .page-list { gap: 16px; }
    .page-list .conversation-search { height: 44px; background: var(--surface); border-radius: 16px; }
    .page-list .conversation-search:hover { background: var(--surface-elevated); }
    .page-list .conversation-search:not(:focus-within) { border-color: transparent; }
    .page-list .conversation-search input { font-size: 16px; min-width: 0; }
    .page-list .list-heading { min-height: 44px; flex-wrap: wrap; }
    .page-list .list-heading h1 { white-space: normal; overflow-wrap: anywhere; }
    .page-list .new-conversation { flex: 0 0 auto; max-width: 100%; padding-inline: 4px; }
    .page-list .conversation-list { max-height: none; overflow: visible; gap: 3px; }
    .page-list { display: grid; gap: 8px; }
    .page-list .conversation-row {
        border-bottom: 0;
        border-radius: 16px;
        border: 1px solid var(--glass-rim);
        background: color-mix(in srgb, var(--surface) 84%, transparent);
        box-shadow: var(--glass-inset-highlight);
        transition: background-color 140ms ease, border-color 140ms ease;
    }
    .page-list .conversation-row:hover {
        background: color-mix(in srgb, var(--surface) 88%, transparent);
    }
    .page-list .conversation-row .conversation { padding: 14px 14px; border-radius: 15px; }
    .page-list .conversation-row .conversation-heading small { font-variant-numeric: tabular-nums; }
    .page-list .conversation-row .conversation[aria-current] { background: var(--accent-subtle); }
    .page-list .conversation-row:has(.conversation[aria-current]) { border-color: color-mix(in srgb, var(--accent) 38%, var(--glass-rim)); }
    .page-list .conversation { gap: 4px; min-height: 68px; align-content: start; }
    .page-list .conversation-heading > span { font-size: 15px; line-height: 22px; font-weight: 550; }
    @media (max-width: 760px) {
        .page-list .conversation-heading > span { font-size: 16px; line-height: 23px; }
    }
    .page-list .conversation :global(.row-details) { padding-right: 44px; }
    .sidebar-list .conversation {
        min-height: 44px;
        padding: 8px 12px;
        gap: 3px;
        border-radius: 10px;
    }
    .sidebar-list .conversation-heading > span { font-size: 13.5px; line-height: 19px; }
    .sidebar-list .conversation-heading small { font-size: 11px; font-variant-numeric: tabular-nums; }
    .sidebar-preview {
        font-size: 12px;
        line-height: 16px;
        color: var(--muted);
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }
    @media (hover: hover) {
        .sidebar-list .conversation-row:is(:hover, :focus-within, :has(details[open])) small { visibility: hidden; }
    }
    @media (hover: none) {
        .sidebar-list .conversation { padding-right: 44px; }
    }
    .sidebar-list .list-heading { min-height: 28px; padding-inline: 10px 0; flex-wrap: nowrap; gap: 6px; }
    .sidebar-list .conversation-search { height: 36px; padding-left: 10px; gap: 6px; }
    .sidebar-list .conversation-search > svg { width: 15px; height: 15px; }
    .sidebar-list .conversation-search input { min-height: 0; height: 100%; font-size: 12.5px; }
    .sidebar-list .group-title { margin-left: 12px; margin-top: 4px; }
    .sidebar-list .new-conversation.icon-only { display: inline-flex; align-items: center; justify-content: center; width: 30px; height: 30px; min-width: 30px; min-height: 30px; padding: 0; border-radius: 999px; color: var(--muted); }
    .sidebar-list .new-conversation.icon-only:hover:not(:disabled) { background: var(--composer-pill-hover-bg); color: var(--content); }
    .sidebar-list .new-conversation svg { width: 15px; height: 15px; }
    .sidebar-list .row-actions { top: 6px; right: 4px; }
    .sidebar-list .row-actions > summary { width: 32px; height: 32px; min-width: 32px; min-height: 32px; padding: 0; }
    @media (max-width: 760px), (pointer: coarse) {
        .sidebar-list .conversation, .sidebar-list .new-conversation { min-height: 44px; }
        .sidebar-list .conversation-search { height: 44px; }
        .sidebar-list .row-actions { top: 0; right: 0; }
        .sidebar-list .row-actions > summary { width: 44px; height: 44px; min-width: 44px; min-height: 44px; }
    }
    .empty-state {
        display: flex;
        flex-direction: column;
        align-items: center;
        gap: 8px;
        padding: 16px 10px;
        text-align: center;
    }
    .clear-search-btn {
        min-width: 0;
        min-height: 28px;
        padding: 4px 12px;
        border-radius: 999px;
        border: 1px solid var(--border);
        background: var(--surface);
        box-shadow: none;
        color: var(--content);
        font-size: 12px;
        font-weight: 500;
        cursor: pointer;
        transition: background-color var(--motion-fast) ease, border-color var(--motion-fast) ease;
    }
    .clear-search-btn:hover {
        background: var(--surface-elevated);
        border-color: color-mix(in srgb, var(--content) 24%, var(--border));
    }
    .muted { font-size: 12px; margin: 0; }
    .row-actions { position: absolute; top: 6px; right: 6px; z-index: 2; }
    .row-actions[open] { z-index: 25; }
    .row-actions[hidden] { display: none; }
    .row-actions > summary {
        position: relative;
        width: 36px;
        height: 36px;
        min-width: 36px;
        min-height: 36px;
        display: grid;
        place-items: center;
        cursor: pointer;
        list-style: none;
        border: 0;
        border-radius: 8px;
        color: var(--muted);
        transition: opacity var(--motion-fast) ease, background-color var(--motion-fast) ease, color var(--motion-fast) ease;
    }
    .row-actions > summary:hover:not([aria-disabled='true']) { background: var(--composer-pill-hover-bg); color: var(--content); }
    .page-list .row-actions { top: 24px; right: 8px; }
    .page-list .row-actions > summary { width: 40px; height: 40px; min-width: 40px; min-height: 40px; color: var(--muted); }
    @media (hover: hover) {
        .row-actions:not([open]) > summary { opacity: 0; }
        .conversation-row:hover .row-actions > summary,
        .conversation-row:focus-within .row-actions > summary,
        .row-actions[open] > summary { opacity: 1; }
    }
    .row-actions > summary::-webkit-details-marker { display: none; }
    .row-actions > summary[aria-disabled='true'] { color: var(--muted); background: var(--panel); cursor: not-allowed; }
    .row-action-buttons {
        position: absolute;
        right: 0;
        top: calc(100% + 4px);
        z-index: 30;
        min-width: 148px;
        max-height: min(360px, 50dvh);
        overflow-y: auto;
        scroll-padding-block: 6px;
        display: flex;
        flex-direction: column;
        gap: 2px;
        padding: 5px;
        border-radius: 12px;
        background: var(--dialog-bg, var(--surface));
        border: 1px solid var(--dialog-border, var(--border));
        box-shadow: var(--shadow-float);
        backdrop-filter: var(--glass-filter);
        -webkit-backdrop-filter: var(--glass-filter);
    }
    .history-actions { display: flex; flex-direction: column; gap: 2px; width: 100%; border-top: 1px solid var(--hairline); padding-top: 4px; margin-top: 2px; }
    .history-actions p { width: 100%; padding: 4px 10px; font-size: 11.5px; }
    .menu-divider { height: 1px; background: var(--hairline); margin: 2px 4px; }
    .row-action-buttons button {
        display: flex;
        align-items: center;
        justify-content: flex-start;
        width: 100%;
        min-width: 0;
        min-height: 30px;
        text-align: left;
        padding: 6px 10px;
        border-radius: 8px;
        border: none;
        box-shadow: none;
        background: transparent;
        color: var(--content);
        font-size: 12.5px;
        font-weight: 450;
        white-space: nowrap;
        transition: background-color 120ms ease, color 120ms ease;
    }
    .row-action-buttons button:hover:not(:disabled) {
        background: var(--composer-pill-hover-bg);
    }
    .row-action-buttons button:focus-visible { outline-offset: -2px; }
    .row-action-buttons > .danger {
        color: var(--danger-button-text, var(--danger));
        background: transparent;
        border: none;
        font-weight: 500;
    }
    .row-action-buttons > .danger:hover:not(:disabled) {
        background: var(--danger-bg);
    }
    .rename-form {
        min-height: 38px;
        border-radius: 8px;
        background: color-mix(in srgb, var(--accent, var(--info)) 10%, var(--surface));
        border: 1px solid color-mix(in srgb, var(--accent, var(--info)) 35%, transparent);
        padding: 4px 6px 4px 10px;
        display: flex;
        align-items: center;
        gap: 4px;
        min-width: 0;
        box-sizing: border-box;
    }
    .rename-form input {
        flex: 1;
        min-width: 0;
        min-height: 0;
        padding: 0;
        font-size: 13.5px;
        font-weight: 500;
        color: var(--content);
        background: transparent;
        border: none;
        border-radius: 0;
        box-shadow: none;
        outline: none;
    }
    .rename-form input:hover,
    .rename-form input:focus {
        border: none;
        outline: none;
        box-shadow: none;
    }
    .rename-icon-btn {
        width: 24px;
        height: 24px;
        min-width: 24px;
        min-height: 24px;
        padding: 0;
        border: none;
        border-radius: 6px;
        box-shadow: none;
        display: inline-flex;
        align-items: center;
        justify-content: center;
        flex: none;
        cursor: pointer;
        transition: background-color 120ms ease, color 120ms ease, opacity 120ms ease;
    }
    .rename-icon-btn svg {
        width: 14px;
        height: 14px;
        stroke-width: 2;
        stroke-linecap: round;
        stroke-linejoin: round;
    }
    .rename-icon-btn.primary {
        background: var(--primary-bg);
        border: 1px solid var(--primary-border);
        color: var(--on-primary-btn, var(--on-primary));
        padding-inline: 0;
    }
    .rename-icon-btn.primary:hover:not(:disabled) {
        background: var(--primary-hover-bg);
        border-color: var(--primary-hover-border);
        color: var(--on-primary-btn, var(--on-primary));
    }
    .rename-icon-btn.primary:active:not(:disabled) {
        background: var(--primary-active-bg);
        border-color: var(--primary-hover-border);
        color: var(--on-primary-btn, var(--on-primary));
    }
    .rename-icon-btn.cancel {
        background: transparent;
        color: var(--muted);
    }
    .rename-icon-btn.cancel:hover:not(:disabled) {
        background: var(--composer-pill-hover-bg);
        color: var(--content);
    }
</style>
