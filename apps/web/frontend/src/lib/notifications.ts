import { writable } from 'svelte/store';
import { api } from './api';

export const unreadNotificationCount = writable(0);
/** The number on the way to the Activity page: unread, and of a kind the person wants to hear. */
export const newsCount = writable(0);

export type CoreNotificationTier = 'critical' | 'actionable' | 'digest';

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
    sound?: boolean;
    created_at_ms: number;
    updated_at_ms: number;
}

export const notificationPath = (item: CoreNotificationItem) => !item.conversation_id ? '/activity'
    : `${item.opens === 'review' ? '/workspace-review' : '/chat'}?${new URLSearchParams({ conversation: item.conversation_id })}`;
export const notificationActionKey = (item: CoreNotificationItem) => !item.conversation_id ? 'shell.mobileActivity'
    : item.opens === 'review' ? 'chatInspector.review' : 'settings.notifications.openConversation';

export interface CoreNotificationPreferences {
    tiers: {
        critical: boolean;
        actionable: boolean;
        digest: boolean;
    };
    quiet_hours: {
        enabled: boolean;
        start_hour: number;
        end_hour: number;
    };
}

/** What to show now and what to take back. Core decides both. */
export interface CoreNotificationNews {
    alerts: CoreNotificationItem[];
    withdrawn: string[];
    until_ms: number;
    unread_count: number;
    badge: number;
}

export async function takeCoreNotifications(asked: {
    since_ms?: number; shown_conversation_id?: string; showing: string[]; locale: string;
}): Promise<CoreNotificationNews> {
    return api<CoreNotificationNews>('/api/notifications/take', { method: 'POST', body: JSON.stringify(asked) });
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
