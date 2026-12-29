<script module lang="ts">
    import type { CoreNotificationItem } from '../lib/notifications';

    let cachedItems: CoreNotificationItem[] = [];
    let cachedUnreadCount = 0;
    let cachedLoaded = false;
</script>

<script lang="ts">
    import { onDestroy, onMount } from 'svelte';
    import { errorMessage } from '../lib/api';
    import { locale, t } from '../lib/i18n';
    import PrototypeIcon from './PrototypeIcon.svelte';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import {
        clearCoreNotifications,
        coreNotificationsUpdatedEvent,
        deleteCoreNotification,
        fetchCoreNotifications,
        markCoreNotificationsRead,
        unreadNotificationCount,
    } from '../lib/notifications';

    let { onopen }: { onopen?: (href: string) => void } = $props();
    let confirmation: ConfirmationHandle;

    let items = $state<CoreNotificationItem[]>(cachedItems);
    let unreadCount = $state(cachedUnreadCount);
    let loaded = $state(cachedLoaded);
    let filter = $state<'all' | 'unread' | 'attention'>('all');
    let loading = $state(false);
    let busy = $state(false);
    let error = $state('');
    let expanded = $state(cachedUnreadCount > 0);
    let mounted = true;
    let pending: AbortController | undefined;

    const visibleItems = $derived.by(() => {
        if (filter === 'unread') return items.filter(i => !i.is_read);
        if (filter === 'attention') return items.filter(i => i.tier === 'critical' || i.tier === 'actionable');
        return items;
    });

    export function refresh() {
        if (mounted && !busy && !loading) return load();
    }

    async function load() {
        pending?.abort();
        const request = pending = new AbortController();
        loading = true;
        error = '';
        try {
            const res = await fetchCoreNotifications({ locale: $locale, limit: 80 }, request.signal);
            if (request.signal.aborted) return;
            items = res.items ?? [];
            unreadCount = res.unread_count ?? 0;
            unreadNotificationCount.set(unreadCount);
            // Only open for unread mail on the initial visit. A background poll or
            // marking the last item read must not move the activity list.
            if (!loaded && unreadCount > 0) expanded = true;
            loaded = true;
            cachedItems = items;
            cachedUnreadCount = unreadCount;
            cachedLoaded = true;
        } catch (cause) {
            if (!request.signal.aborted) error = errorMessage(cause);
        } finally {
            if (!request.signal.aborted) loading = false;
        }
    }

    async function mutate(action: () => Promise<unknown>) {
        if (busy || !mounted) return;
        busy = true;
        try {
            await action();
            if (mounted) await load();
        } catch (cause) {
            if (mounted) error = errorMessage(cause);
        } finally {
            if (mounted) busy = false;
        }
    }

    function markRead(id?: string) {
        return mutate(() => markCoreNotificationsRead(id === undefined ? { all: true } : { id }));
    }

    async function clearAll() {
        if (busy || !items.length) return;
        const confirmed = await confirmation.ask({
            title: t($locale, 'settings.notifications.clearAllConfirmTitle'),
            description: t($locale, 'settings.notifications.clearAllConfirmBody'),
            confirmLabel: t($locale, 'settings.notifications.clearAll'),
            destructive: true,
        });
        if (confirmed) await mutate(clearCoreNotifications);
    }

    function openItem(item: CoreNotificationItem) {
        if (!item.is_read) void markRead(item.id);
        if (item.conversation_id) {
            const href = `/chat?conversation=${encodeURIComponent(item.conversation_id)}`;
            if (onopen) onopen(href);
            else window.location.assign(href);
        }
    }

    function tierLabelKey(tier: CoreNotificationItem['tier']): string {
        if (tier === 'critical') return 'settings.notifications.tierCritical';
        if (tier === 'actionable') return 'settings.notifications.tierActionable';
        return 'settings.notifications.tierDigest';
    }

    onMount(() => {
        const onUpdated = () => {
            void refresh();
        };
        const onVisible = () => {
            if (!document.hidden) void refresh();
        };
        window.addEventListener(coreNotificationsUpdatedEvent, onUpdated);
        document.addEventListener('visibilitychange', onVisible);
        return () => {
            window.removeEventListener(coreNotificationsUpdatedEvent, onUpdated);
            document.removeEventListener('visibilitychange', onVisible);
        };
    });

    onDestroy(() => {
        mounted = false;
        pending?.abort();
    });

    $effect(() => { void load(); });
</script>

<ConfirmationDialog bind:this={confirmation} />
<details class="card disclosure notif-inbox" bind:open={expanded}>
    <summary>
        <PrototypeIcon name="bell" size={18} />
        <span>{t($locale, 'settings.notifications.inboxTitle')}</span>
        {#if unreadCount > 0}
            <span class="badge accent">{t($locale, 'settings.notifications.filterUnread')} {unreadCount}</span>
        {/if}
    </summary>
    <div class="inbox-body" aria-busy={loading}>
        {#if items.length > 0}
            <div class="inbox-head">
                <div class="filter-row" role="group" aria-label={t($locale, 'settings.notifications.inboxTitle')}>
                    <button type="button" aria-pressed={filter === 'all'} class="filter-chip" class:active={filter === 'all'} onclick={() => (filter = 'all')}>
                        {t($locale, 'settings.notifications.filterAll')} ({items.length})
                    </button>
                    <button type="button" aria-pressed={filter === 'unread'} class="filter-chip" class:active={filter === 'unread'} onclick={() => (filter = 'unread')}>
                        {t($locale, 'settings.notifications.filterUnread')} ({unreadCount})
                    </button>
                    <button type="button" aria-pressed={filter === 'attention'} class="filter-chip" class:active={filter === 'attention'} onclick={() => (filter = 'attention')}>
                        {t($locale, 'settings.notifications.filterAttention')}
                    </button>
                </div>
                <div class="actions">
                    {#if unreadCount > 0}
                        <button type="button" disabled={busy} onclick={() => void markRead()}>
                            {t($locale, 'settings.notifications.markAllRead')}
                        </button>
                    {/if}
                    <button type="button" disabled={busy} onclick={() => void clearAll()}>
                        {t($locale, 'settings.notifications.clearAll')}
                    </button>
                </div>
            </div>
        {/if}
        {#if loading && !loaded && !items.length}
            <p class="muted" role="status">{t($locale, 'rooms.loading')}</p>
        {:else if visibleItems.length === 0 && !error}
            <p class="muted">{t($locale, 'settings.notifications.inboxEmpty')}</p>
        {:else if visibleItems.length > 0}
            <ul class="inbox-list">
                {#each visibleItems as item (item.id)}
                    <li class="inbox-item" class:unread={!item.is_read}>
                        <div class="item-head">
                            <div class="item-badges">
                                <span class="badge" class:critical={item.tier === 'critical'} class:actionable={item.tier === 'actionable'}>
                                    {t($locale, tierLabelKey(item.tier))}
                                </span>
                                {#if item.count > 1}
                                    <span class="badge">×{item.count}</span>
                                {/if}
                                <strong>{item.title}</strong>
                            </div>
                            <div class="actions">
                                {#if item.conversation_id}
                                    <button type="button" class="compact-btn" onclick={() => openItem(item)}>
                                        {t($locale, 'settings.notifications.openConversation')}
                                    </button>
                                {/if}
                                {#if !item.is_read}
                                    <button type="button" class="compact-btn" disabled={busy} onclick={() => void markRead(item.id)}>
                                        {t($locale, 'settings.notifications.markRead')}
                                    </button>
                                {/if}
                                <button type="button" class="compact-btn" disabled={busy} onclick={() => void mutate(() => deleteCoreNotification(item.id))}>
                                    {t($locale, 'chatInspector.worktreeRemove')}
                                </button>
                            </div>
                        </div>
                        <p class="item-body">{item.body}</p>
                    </li>
                {/each}
            </ul>
        {/if}
    </div>
</details>
{#if error}<p role="alert" class="error">{error}</p>{/if}

<style>
    .notif-inbox {
        padding: 0;
        border: 0;
        border-radius: var(--panel-radius);
        background: var(--group-bg);
        box-shadow: none;
        backdrop-filter: none;
        margin: 0;
    }
    .notif-inbox > summary {
        justify-content: flex-start;
        background: transparent;
        border: 0;
        border-radius: inherit;
        padding: 12px 16px;
        min-height: 44px;
        color: var(--content);
        font-size: .9375rem;
        font-weight: 600;
        line-height: 1.4;
    }
    .notif-inbox > summary:hover { background: var(--row-hover); }
    .inbox-body {
        display: grid;
        grid-template-columns: minmax(0, 1fr);
        padding: 0 16px 14px;
        gap: 10px;
    }
    .inbox-head {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        justify-content: space-between;
        gap: 10px;
    }
    .inbox-head button { font-size: .8125rem; min-height: var(--control-hit-size); }
    .filter-row {
        display: flex;
        justify-self: start;
        max-width: 100%;
        gap: 2px;
        padding: 3px;
        border-radius: 22px;
        background: var(--glass-track-bg);
        border: 1px solid var(--glass-track-border);
    }
    .inbox-body > p.muted { font-size: .875rem; line-height: 1.55; margin: 0; text-wrap: pretty; }
    .filter-chip {
        padding: 4px 11px;
        font-variant-numeric: tabular-nums;
        overflow-wrap: anywhere;
        min-width: var(--control-hit-size);
        min-height: var(--control-hit-size);
        text-wrap: balance;
        hyphens: auto;
        outline-offset: -2px;
        box-shadow: none;
        border-radius: 18px;
        border: 1px solid transparent;
        background: transparent;
        color: var(--muted);
        font-size: var(--text-caption);
        cursor: pointer;
        transition: background-color 140ms ease, color 140ms ease, border-color 140ms ease;
    }
    @media (max-width: 760px) {
        .filter-chip { padding-inline: 7px; }
    }
    .filter-chip:not(.active):hover:not(:disabled) { color: var(--content); border-color: transparent; background: var(--row-hover); }
    .filter-chip.active {
        background: var(--glass-pill-bg);
        color: var(--content);
        border-color: var(--glass-pill-border);
        box-shadow: var(--glass-pill-shadow);
        font-weight: 600;
    }
    .filter-chip.active:hover:not(:disabled),
    .filter-chip.active:active:not(:disabled) {
        background: var(--glass-pill-bg);
        border-color: var(--glass-pill-border);
        color: var(--content);
    }
    .inbox-list {
        list-style: none;
        margin: 0;
        padding: 0;
        display: grid;
        gap: 8px;
    }
    .inbox-item {
        padding: 12px 0 4px;
        border-top: 1px solid var(--row-divider);
        min-width: 0;
        display: grid;
        gap: 6px;
    }
    .inbox-item.unread .item-badges::before {
        content: '';
        width: 7px;
        height: 7px;
        background: var(--info);
        border-radius: 50%;
    }
    .item-head {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        justify-content: space-between;
        gap: 8px;
    }
    .item-badges {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        gap: 6px;
        min-width: 0;
    }
    .item-body {
        margin: 0;
        font-size: 0.875rem;
        color: var(--content);
        overflow-wrap: anywhere;
        line-height: 1.5;
    }
    .badge {
        display: inline-flex;
        align-items: center;
        padding: 2px 8px;
        border-radius: 999px;
        border: 1px solid var(--glass-rim);
        background: var(--canvas);
        color: var(--muted);
        font-size: var(--text-micro);
        font-weight: 500;
        font-variant-numeric: tabular-nums;
        white-space: nowrap;
    }
    .badge.accent,
    .badge.actionable {
        border-color: color-mix(in srgb, var(--accent) 35%, transparent);
        color: var(--accent);
    }
    .badge.critical {
        border-color: color-mix(in srgb, var(--danger) 40%, transparent);
        color: var(--danger);
    }
    .actions {
        display: flex;
        flex-wrap: wrap;
        gap: 6px;
    }
    .compact-btn {
        padding: 4px 10px;
        font-size: var(--text-caption);
    }
</style>
