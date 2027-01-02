import { executionConversationRoute } from './results';
import { formatTaskExecutionTarget } from './v2Chat';
export type ActivityCursor = {created_at_ms: number; run_id: string};
export type ActivityOwner = {conversation_id: string; run_id: string; assistant_message_id: string};
export type ActivityEntry = ActivityOwner & {
    source: 'agent' | 'automation' | 'conversation' | 'goal' | string;
    title: string;
    summary?: string | null;
    section: 'attention' | 'running' | 'outcome';
    action_kind?: string | null;
    progress_text?: string | null;
    created_at_ms: number;
    completed_at_ms: number | null;
    status: string;
    /** How it stands, worded by Core. */
    status_text: string;
    needs_response: boolean;
    /** The unread notice about it. */
    notification_id?: string;
    /** How many notices it stands for. */
    count?: number;
    /** What Core offers to do, in the language of the reader. */
    actions?: { id: string; label: string }[];
    /** Shown on the review page of its conversation. */
    opens?: 'conversation' | 'review';
    is_current: boolean;
    execution_backend?: string | null;
    executionBackend?: string | null;
    resolved_model?: string | null;
    resolvedModel?: string | null;
    reasoning_effort?: string | null;
    reasoningEffort?: string | null;
};

export function activitySummaryText(entry: ActivityEntry): string {
    return entry.summary || entry.progress_text || '';
}

export function activityExecutionTarget(entry: ActivityEntry | null | undefined): string {
    return formatTaskExecutionTarget(entry);
}
export type ActivityPage = {entries: ActivityEntry[]; next_cursor: ActivityCursor | null};
export type ActivityDetail = {entry: ActivityEntry; explanation: string | null; result_text: string | null; result_has_more: boolean;
    source_conversation_id: string | null; review_in_source: boolean; execution_host_id: string | null;
    context_scope: 'conversation' | 'task' | 'unavailable'};
export const activityPath = (entry: ActivityOwner) => `/activity?${new URLSearchParams({
    conversation_id: entry.conversation_id, run_id: entry.run_id, assistant_message_id: entry.assistant_message_id})}`;
export function activityOwner(url: URL): ActivityOwner | undefined {
    const conversation_id = url.searchParams.get('conversation_id'), run_id = url.searchParams.get('run_id'), assistant_message_id = url.searchParams.get('assistant_message_id');
    return conversation_id !== null && run_id && assistant_message_id !== null ? {conversation_id, run_id, assistant_message_id} : undefined;
}

/** UI navigation only. The destination still validates and resolves every request. */
export function activitySourcePath(detail: ActivityDetail): string | null {
    if (!detail.source_conversation_id) return null;
    const query = new URLSearchParams({conversation: detail.source_conversation_id, from_activity: activityPath(detail.entry)});
    const route = detail.entry.opens === 'review' ? '/workspace-review' : executionConversationRoute(detail.source_conversation_id);
    if (route === '/chat' && detail.entry.conversation_id === detail.source_conversation_id && (detail.entry.needs_response || detail.review_in_source)) {
        query.set('run', detail.entry.run_id);
        query.set('request_conversation', detail.entry.conversation_id);
        query.set('focus', 'request');
    }
    return route + '?' + query;
}
