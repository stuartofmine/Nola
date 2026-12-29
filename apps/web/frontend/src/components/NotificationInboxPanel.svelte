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
    import { relativeTime } from '../lib/relativeTime';
    import { slideTabs } from '../lib/slideTabs';
    import PrototypeIcon from './PrototypeIcon.svelte';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import {
        clearCoreNotifications,
        coreNotificationsUpdatedEvent,
        deleteCoreNotification,
        fetchCoreNotifications,
        markCoreNotificationsRead,
        notificationActionKey,
        notificationPath,
        unreadNotificationCount,
    } from '../lib/notifications';

    let { onopen }: { onopen?: (href: string) => void } = $props();
    let confirmation: ConfirmationHandle;

    let items = $state<CoreNotificationItem[]>(cachedItems);
    let unreadCount = $state(cachedUnreadCount);
    let loaded = $state(cachedLoaded);
    const filters = [
        ['all', 'settings.notifications.filterAll'], ['unread', 'settings.notifications.filterUnread'], ['attention', 'settings.notifications.filterAttention'],
    ] as const;
    let filter = $state<typeof filters[number][0]>('all');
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
            const href = notificationPath(item);
            if (onopen) onopen(href);
            else window.location.assign(href);
        }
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
                <div class="tabs" use:slideTabs={filter} role="group" aria-label={t($locale, 'settings.notifications.inboxTitle')}>
                    {#each filters as [value, label] (value)}
                        <button type="button" aria-pressed={filter === value} onclick={() => (filter = value)}>{t($locale, label)}</button>
                    {/each}
                </div>
                <div class="inbox-actions">
                    {#if unreadCount > 0}
                        <button type="button" class="quiet" disabled={busy} onclick={() => void markRead()}>{t($locale, 'settings.notifications.markAllRead')}</button>
                    {/if}
                    <button type="button" class="quiet" disabled={busy} onclick={() => void clearAll()}>{t($locale, 'settings.notifications.clearAll')}</button>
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
                        <!-- The whole row opens its conversation and counts as read, as in the native inbox. -->
                        <button type="button" class="inbox-open" title={item.conversation_id ? t($locale, notificationActionKey(item)) : t($locale, 'settings.notifications.markRead')}
                            disabled={!item.conversation_id && (item.is_read || busy)} onclick={() => openItem(item)}>
                            <span class="dot" data-tier={item.tier} aria-hidden="true"></span>
                            <span class="item-text">
                                <strong>{item.title}{#if !item.is_read}<span class="sr-only"> · {t($locale, 'settings.notifications.filterUnread')}</span>{/if}</strong>
                                {#if item.body}<span class="item-body">{item.body}</span>{/if}
                            </span>
                            <time>{relativeTime(item.updated_at_ms, $locale)}</time>
                        </button>
                        <button type="button" class="remove" title={t($locale, 'chatInspector.worktreeRemove')} aria-label={`${t($locale, 'chatInspector.worktreeRemove')}: ${item.title}`}
                            disabled={busy} onclick={() => void mutate(() => deleteCoreNotification(item.id))}><PrototypeIcon name="close" size={14} /></button>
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
    .inbox-actions { display: flex; flex-wrap: wrap; gap: 2px; margin-inline-end: -8px; }
    .quiet { min-height: var(--control-hit-size); padding: 4px 8px; border-color: transparent; background: transparent; box-shadow: none; color: var(--muted); font-size: var(--text-detail); }
    .inbox-body > p.muted { font-size: .875rem; line-height: 1.55; margin: 0; text-wrap: pretty; }
    .inbox-list { list-style: none; margin: 0 -8px; padding: 0; }
    .inbox-item { display: flex; align-items: center; }
    .inbox-item + .inbox-item { border-top: 1px solid var(--row-divider); }
    .inbox-open {
        flex: 1; min-width: 0; display: grid; grid-template-columns: 8px minmax(0, 1fr) auto; align-items: start; gap: 10px;
        padding: 11px 8px; border: 0; border-radius: var(--radius-control); background: transparent; box-shadow: none; text-align: start; color: var(--content);
    }
    .inbox-open:disabled { opacity: 1; cursor: default; }
    .item-text { min-width: 0; display: grid; gap: 2px; }
    .item-text strong { font-size: .875rem; font-weight: 600; line-height: 1.4; }
    .inbox-item:not(.unread) strong { color: var(--muted); font-weight: 500; }
    .item-body { font-size: .8125rem; font-weight: 400; color: var(--muted); overflow-wrap: anywhere; line-height: 1.5; }
    time { padding-top: 2px; font-size: var(--text-caption); font-weight: 400; color: var(--muted); font-variant-numeric: tabular-nums; white-space: nowrap; }
    .dot { width: 7px; height: 7px; margin-top: 6px; border-radius: 50%; }
    .unread .dot { background: var(--info); }
    .unread .dot[data-tier='actionable'] { background: var(--warning); }
    .unread .dot[data-tier='critical'] { background: var(--danger); }
    .remove { flex: none; display: grid; place-items: center; width: var(--control-hit-size); min-height: var(--control-hit-size); padding: 0; border-color: transparent; border-radius: 999px; background: transparent; box-shadow: none; color: var(--muted); }
    @media (hover: hover) {
        :is(.inbox-open:enabled, .remove, .quiet):hover { background: var(--row-hover); border-color: transparent; color: var(--content); }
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
    .badge.accent {
        border-color: color-mix(in srgb, var(--accent) 35%, transparent);
        color: var(--accent);
    }
</style>
