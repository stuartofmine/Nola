import { writable } from 'svelte/store';
import { api } from './api';

export const coreNotificationsUpdatedEvent = 'nola:notifications-updated';
export const unreadNotificationCount = writable(0);

export type CoreNotificationTier = 'critical' | 'actionable' | 'digest' | 'silent';

export interface CoreNotificationItem {
    id: string;
    kind: string;
    tier: CoreNotificationTier;
    dedupe_key: string;
    collapse_key: string;
    conversation_id?: string | null;
    run_id?: string | null;
    /** The page that shows what it is about. Absent on a Host of an older version. */
    opens?: 'conversation' | 'review';
    count: number;
    title: string;
    body: string;
    locale: string;
    is_read: boolean;
    os_alerted: boolean;
    created_at_ms: number;
    updated_at_ms: number;
}

export const notificationPath = (item: CoreNotificationItem) => !item.conversation_id ? '/activity'
    : `${item.opens === 'review' ? '/workspace-review' : '/chat'}?${new URLSearchParams({ conversation: item.conversation_id })}`;
export const notificationActionKey = (item: CoreNotificationItem) => !item.conversation_id ? 'settings.notifications.inboxTitle'
    : item.opens === 'review' ? 'chatInspector.review' : 'settings.notifications.openConversation';

export interface CoreNotificationPreferences {
    enabled: boolean;
    tiers: {
        critical: boolean;
        actionable: boolean;
        digest: boolean;
    };
    sound_for_critical: boolean;
    long_task_threshold_secs: number;
    cooldown_secs: number;
    max_alerts_per_minute: number;
    quiet_hours: {
        enabled: boolean;
        start_hour: number;
        end_hour: number;
        allow_critical: boolean;
    };
}

export interface CoreNotificationsPayload {
    locale: string;
    unread_count: number;
    items: CoreNotificationItem[];
    preferences: CoreNotificationPreferences;
}

export async function fetchCoreNotifications(
    params: { locale?: string; unreadOnly?: boolean; tier?: CoreNotificationTier; limit?: number } = {},
    signal?: AbortSignal,
): Promise<CoreNotificationsPayload> {
    const qs = new URLSearchParams();
    if (params.locale) qs.set('locale', params.locale);
    if (params.unreadOnly) qs.set('unread_only', '1');
    if (params.tier) qs.set('tier', params.tier);
    if (params.limit) qs.set('limit', String(params.limit));
    const suffix = qs.toString() ? `?${qs.toString()}` : '';
    return api<CoreNotificationsPayload>(`/api/notifications${suffix}`, { signal });
}

export async function fetchCoreNotificationPreferences(signal?: AbortSignal): Promise<CoreNotificationPreferences> {
    const res = await api<{ preferences: CoreNotificationPreferences }>('/api/notifications/preferences', { signal });
    return res.preferences;
}

export async function patchCoreNotificationPreferences(
    patch: Record<string, unknown>,
    signal?: AbortSignal,
): Promise<CoreNotificationPreferences> {
    const res = await api<{ preferences: CoreNotificationPreferences }>('/api/notifications/preferences', {
        method: 'PATCH',
        body: JSON.stringify(patch),
        signal,
    });
    return res.preferences;
}

export async function markCoreNotificationsRead(
    input: { id?: string; conversationId?: string; all?: boolean },
    signal?: AbortSignal,
): Promise<{ ok: boolean; updated: number }> {
    return api<{ ok: boolean; updated: number }>('/api/notifications/read', {
        method: 'POST',
        body: JSON.stringify({
            ...(input.id ? { id: input.id } : {}),
            ...(input.conversationId ? { conversation_id: input.conversationId } : {}),
            ...(input.all ? { all: true } : {}),
        }),
        signal,
    });
}

export async function deleteCoreNotification(id: string, signal?: AbortSignal): Promise<{ ok: boolean }> {
    return api<{ ok: boolean }>(`/api/notifications/${encodeURIComponent(id)}`, { method: 'DELETE', signal });
}

export async function clearCoreNotifications(signal?: AbortSignal): Promise<{ ok: boolean; deleted: number }> {
    return api<{ ok: boolean; deleted: number }>('/api/notifications/clear', {
        method: 'POST',
        body: JSON.stringify({}),
        signal,
    });
}
