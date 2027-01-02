import type { Locale } from './i18n.ts';

/** Scheduled occurrences and manual Web runs use different Core namespaces. */
export function executionConversationRoute(conversationId: string, origin?: string | null): '/automation-session' | '/chat' {
    if (origin === 'automation') return '/automation-session';
    return conversationId.startsWith('automation:') || conversationId.startsWith('auto-') || conversationId.startsWith('auto_') ? '/automation-session' : '/chat';
}

export function executionConversationLink(conversationId: unknown, runId: unknown, origin?: string | null): string | undefined {
    if (typeof conversationId !== 'string' || !conversationId.trim() || typeof runId !== 'string' || !runId.trim()) return;
    return executionConversationRoute(conversationId, origin) + '?' + new URLSearchParams({ conversation: conversationId, run: runId });
}
export function resultTime(value: string | null | undefined, locale: Locale = 'en'): string {
    if (!value) return '—';
    const date = new Date(value);
    return Number.isFinite(date.getTime()) ? date.toLocaleString(locale) : '—';
}
