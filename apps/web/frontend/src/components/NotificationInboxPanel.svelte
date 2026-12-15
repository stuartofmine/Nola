<script lang="ts">
    import { onMount } from 'svelte';
    import { errorMessage } from '../lib/api';
    import { locale, t } from '../lib/i18n';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import {
        clearCoreNotifications,
        deleteCoreNotification,
        fetchCoreNotifications,
        markCoreNotificationsRead,
        type CoreNotificationItem,
    } from '../lib/notifications';

    let { onopen }: { onopen?: (href: string) => void } = $props();
    let confirmation: ConfirmationHandle;

    let items = $state<CoreNotificationItem[]>([]);
    let unreadCount = $state(0);
    let filter = $state<'all' | 'unread' | 'attention'>('all');
    let loading = $state(false);
    let busy = $state(false);
    let error = $state('');
    let mounted = false;

    const visibleItems = $derived.by(() => {
        if (filter === 'unread') return items.filter(i => !i.is_read);
        if (filter === 'attention') return items.filter(i => i.tier === 'critical' || i.tier === 'actionable');
        return items;
    });

    async function load() {
        loading = true;
        error = '';
        try {
            const res = await fetchCoreNotifications({ locale: $locale, limit: 80 });
            if (!mounted) return;
            items = res.items ?? [];
            unreadCount = res.unread_count ?? 0;
        } catch (cause) {
            if (mounted) error = errorMessage(cause);
        } finally {
            if (mounted) loading = false;
        }
    }

    async function markRead(id: string) {
        if (busy) return;
        busy = true;
        try {
            await markCoreNotificationsRead({ id });
            await load();
        } catch (cause) {
            if (mounted) error = errorMessage(cause);
        } finally {
            if (mounted) busy = false;
        }
    }

    async function markAllRead() {
        if (busy || !unreadCount) return;
        busy = true;
        try {
            await markCoreNotificationsRead({ all: true });
            await load();
        } catch (cause) {
            if (mounted) error = errorMessage(cause);
        } finally {
            if (mounted) busy = false;
        }
    }

    async function removeItem(id: string) {
        if (busy) return;
        busy = true;
        try {
            await deleteCoreNotification(id);
            await load();
        } catch (cause) {
            if (mounted) error = errorMessage(cause);
        } finally {
            if (mounted) busy = false;
        }
    }

    async function clearAll() {
        if (busy || !items.length) return;
        const confirmed = await confirmation.ask({
            title: t($locale, 'settings.notifications.clearAllConfirmTitle'),
            description: t($locale, 'settings.notifications.clearAllConfirmBody'),
            confirmLabel: t($locale, 'settings.notifications.clearAll'),
            destructive: true,
        });
        if (!confirmed || !mounted) return;
        busy = true;
        try {
            await clearCoreNotifications();
            await load();
        } catch (cause) {
            if (mounted) error = errorMessage(cause);
        } finally {
            if (mounted) busy = false;
        }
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
        mounted = true;
        void load();
        return () => {
            mounted = false;
        };
    });

    $effect(() => {
        $locale;
        if (mounted) void load();
    });
</script>

<ConfirmationDialog bind:this={confirmation} />
<section class="card notif-inbox" aria-label={t($locale, 'settings.notifications.inboxTitle')}>
    <header class="inbox-head">
        <div class="inbox-title">
            <h2>{t($locale, 'settings.notifications.inboxTitle')}</h2>
            {#if unreadCount > 0}
                <span class="badge accent">{unreadCount}</span>
            {/if}
        </div>
        <div class="actions">
            <button type="button" disabled={loading || busy} onclick={() => void load()}>
                {t($locale, 'rooms.refresh')}
            </button>
            {#if unreadCount > 0}
                <button type="button" disabled={busy} onclick={() => void markAllRead()}>
                    {t($locale, 'settings.notifications.markAllRead')}
                </button>
            {/if}
            {#if items.length > 0}
                <button type="button" disabled={busy} onclick={() => void clearAll()}>
                    {t($locale, 'settings.notifications.clearAll')}
                </button>
            {/if}
        </div>
    </header>

    <div class="filter-row" role="tablist">
        <button type="button" class="filter-chip" class:active={filter === 'all'} onclick={() => (filter = 'all')}>
            {t($locale, 'settings.notifications.filterAll')} ({items.length})
        </button>
        <button type="button" class="filter-chip" class:active={filter === 'unread'} onclick={() => (filter = 'unread')}>
            {t($locale, 'settings.notifications.filterUnread')} ({unreadCount})
        </button>
        <button type="button" class="filter-chip" class:active={filter === 'attention'} onclick={() => (filter = 'attention')}>
            {t($locale, 'settings.notifications.filterAttention')}
        </button>
    </div>

    {#if error}<p role="alert" class="error">{error}</p>{/if}

    {#if loading && !items.length}
        <p class="muted" role="status">{t($locale, 'chatPage.loading')}</p>
    {:else if visibleItems.length === 0}
        <p class="muted">{t($locale, 'settings.notifications.inboxEmpty')}</p>
    {:else}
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
                            <button type="button" class="compact-btn" disabled={busy} onclick={() => void removeItem(item.id)}>
                                {t($locale, 'chatInspector.worktreeRemove')}
                            </button>
                        </div>
                    </div>
                    <p class="item-body">{item.body}</p>
                </li>
            {/each}
        </ul>
    {/if}
</section>

<style>
    .notif-inbox {
        display: grid;
        gap: 12px;
        margin-bottom: 0;
    }
    .inbox-head {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        justify-content: space-between;
        gap: 10px;
    }
    .inbox-title {
        display: flex;
        align-items: center;
        gap: 8px;
    }
    .inbox-title h2 {
        margin: 0;
        font-size: 1rem;
    }
    .filter-row {
        display: flex;
        justify-self: start;
        flex-wrap: wrap;
        gap: 2px;
        padding: 3px;
        border-radius: 18px;
        background: var(--surface-subtle);
    }
    .notif-inbox > p.muted { font-size: 13px; line-height: 1.55; margin: 0; }
    .filter-chip {
        padding: 4px 10px;
        border-radius: 999px;
        border: 1px solid transparent;
        background: var(--surface-subtle);
        color: var(--muted);
        font-size: 12px;
        cursor: pointer;
    }
    .filter-chip.active {
        background: var(--primary);
        color: var(--on-primary);
        font-weight: 600;
    }
    .filter-chip.active:hover:not(:disabled),
    .filter-chip.active:active:not(:disabled) {
        background: var(--primary-hover-bg);
        border-color: var(--primary-hover-border);
        color: var(--on-primary);
    }
    .inbox-list {
        list-style: none;
        margin: 0;
        padding: 0;
        display: grid;
        gap: 8px;
    }
    .inbox-item {
        padding: 12px 14px;
        border: 1px solid var(--border);
        border-radius: 12px;
        background: var(--surface);
        display: grid;
        gap: 6px;
    }
    .inbox-item.unread {
        border-left: 3px solid var(--accent);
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
        color: var(--muted);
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
        font-size: 11px;
        font-weight: 500;
        white-space: nowrap;
    }
    .badge.accent,
    .badge.actionable {
        border-color: color-mix(in srgb, var(--accent) 35%, transparent);
        color: var(--accent);
    }
    .badge.critical {
        border-color: color-mix(in srgb, var(--danger, #c62828) 40%, transparent);
        color: var(--danger, #c62828);
    }
    .actions {
        display: flex;
        flex-wrap: wrap;
        gap: 6px;
    }
    .compact-btn {
        padding: 4px 10px;
        font-size: 12px;
    }
</style>
