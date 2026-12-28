import { t, type Locale } from './i18n.ts';

/** Scheduled occurrences and manual Web runs use different Core namespaces. */
export function executionConversationRoute(conversationId: string, origin?: string | null): '/automation-session' | '/chat' {
    if (origin === 'automation') return '/automation-session';
    return conversationId.startsWith('automation:') || conversationId.startsWith('auto-') || conversationId.startsWith('auto_') ? '/automation-session' : '/chat';
}

export function executionConversationLink(conversationId: unknown, runId: unknown, origin?: string | null): string | undefined {
    if (typeof conversationId !== 'string' || !conversationId.trim() || typeof runId !== 'string' || !runId.trim()) return;
    return executionConversationRoute(conversationId, origin) + '?' + new URLSearchParams({ conversation: conversationId, run: runId });
}
const resultStatusAliases: Record<string, string> = {
    waiting_for_input: 'waiting_input',
    waiting: 'waiting_input',
    succeeded: 'success',
    completed: 'action_completed',
};
export function resultStatus(value: string, locale: Locale): string {
    if (value === 'paused') return t(locale, 'chatActivity.goalPaused');
    const normalized = Object.hasOwn(resultStatusAliases, value) ? resultStatusAliases[value] : value;
    return ['answered', 'action_completed', 'delegation_accepted', 'incomplete', 'blocked', 'cancelled', 'failed', 'running', 'waiting_input', 'queued', 'idle', 'success', 'skipped', 'partial'].includes(normalized) ? t(locale, `activity.status.${normalized}`) : value;
}
export function resultTime(value: string | null | undefined, locale: Locale = 'en'): string {
    if (!value) return '—';
    const date = new Date(value);
    return Number.isFinite(date.getTime()) ? date.toLocaleString(locale) : '—';
}
