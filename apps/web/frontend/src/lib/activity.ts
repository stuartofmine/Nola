import { stripMarkdownPreview } from './markdown';
export type ActivityCursor = {created_at_ms: number; run_id: string};
export type ActivityOwner = {conversation_id: string; run_id: string; assistant_message_id: string};
export type ActivityEntry = ActivityOwner & {
    source: 'agent' | 'automation' | 'conversation' | 'goal' | string;
    title: string;
    summary?: string | null;
    section?: 'attention' | 'running' | 'outcome' | string | null;
    action_kind?: string | null;
    progress_text?: string | null;
    created_at_ms: number;
    completed_at_ms: number | null;
    status: string;
    needs_response: boolean;
    is_current: boolean;
};

export function resolveActivitySection(entry: ActivityEntry): 'attention' | 'running' | 'outcome' {
    if (entry.section === 'attention' || entry.section === 'running' || entry.section === 'outcome') {
        return entry.section;
    }
    if (entry.needs_response || entry.status === 'failed' || entry.status === 'error' || entry.status === 'waiting' || entry.status === 'waiting_input') {
        return 'attention';
    }
    if (entry.status === 'running' || entry.status === 'in_progress') {
        return 'running';
    }
    return 'outcome';
}

export function activitySummaryText(entry: ActivityEntry): string {
    return stripMarkdownPreview(entry.summary || entry.progress_text || '');
}
export type ActivityPage = {entries: ActivityEntry[]; next_cursor: ActivityCursor | null};
export type ActivityDetail = {entry: ActivityEntry; explanation: string | null; result_text: string | null; result_has_more: boolean;
    source_conversation_id: string | null; review_in_source: boolean; execution_host_id: string | null;
    context_scope: 'conversation' | 'task' | 'unavailable'};
export const activityPath = (entry: ActivityOwner) => `/activity?${new URLSearchParams({
    conversation_id: entry.conversation_id, run_id: entry.run_id, assistant_message_id: entry.assistant_message_id})}`;
export function activityOwner(url: URL): ActivityOwner | undefined {
    const conversation_id = url.searchParams.get('conversation_id'), run_id = url.searchParams.get('run_id'), assistant_message_id = url.searchParams.get('assistant_message_id');
    return conversation_id && run_id && assistant_message_id ? {conversation_id, run_id, assistant_message_id} : undefined;
}

/** UI navigation only. The destination still validates and resolves every request. */
export function activitySourcePath(detail: ActivityDetail): string | null {
    if (!detail.source_conversation_id) return null;
    const query = new URLSearchParams({conversation: detail.source_conversation_id, from_activity: activityPath(detail.entry)});
    if (detail.entry.needs_response || detail.review_in_source) {
        query.set('run', detail.entry.run_id);
        query.set('request_conversation', detail.entry.conversation_id);
        query.set('focus', 'request');
    }
    return `/chat?${query}`;
}
