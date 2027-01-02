import { api } from './api';
import type { ChangedFile } from './changeList';

/** Work handed to other agents. Core writes every text and decides which actions fit. */
export type DispatchTone = 'muted' | 'active' | 'waiting' | 'attention' | 'success' | 'danger';
export type DispatchActionId = 'merge' | 'diff' | 'continue' | 'discard' | 'cancel' | 'open';
export interface DispatchAction {
    id: DispatchActionId; label: string; confirm: { title: string; text: string } | null;
    /** The conversation that `open` shows. */
    conversation_id?: string;
}

export interface DispatchItem {
    id: string;
    title: string;
    output_summary?: string | null;
    insertions: number;
    deletions: number;
    view: {
        status: string; tone: DispatchTone; agent: string; progress: string | null; files: string | null;
        notice: { text: string; tone: DispatchTone; at_ms?: number; detail?: string } | null;
        actions: DispatchAction[];
    };
}
export interface DispatchRun {
    id: string;
    title: string;
    items: DispatchItem[];
    view: { status: string; tone: DispatchTone; count?: string | null; actions: DispatchAction[] };
}
/** One line about a run, for a place that does not list its items. */
export interface DispatchSummary { status: string; tone: DispatchTone; count?: string | null; open: boolean }

/** Reads the run from the view of one of its items. Open work still runs or waits for the reader. */
export function dispatchSummary(view: unknown): DispatchSummary | undefined {
    const { run, tone } = (view ?? {}) as { run?: Omit<DispatchSummary, 'open'>; tone?: DispatchTone };
    return run?.status ? { status: run.status, tone: run.tone, count: run.count, open: isOpenDispatch(tone) } : undefined;
}
export const isOpenDispatch = (tone?: DispatchTone) => tone === 'active' || tone === 'waiting' || tone === 'attention';
export interface DispatchDiff { files: ChangedFile[]; status: string; checks: string }

type RunEntry = { run: Omit<DispatchRun, 'items'>; work_items: DispatchItem[] };

export async function fetchDispatchRuns(conversationId: string, locale: string, signal?: AbortSignal): Promise<DispatchRun[]> {
    const query = new URLSearchParams({ conversation_id: conversationId, locale });
    const { runs } = await api<{ runs: RunEntry[] }>(`/api/orchestration/runs?${query}`, { signal });
    // A Host of an older version does not describe its runs.
    return runs.filter(({ run }) => run.view).map(({ run, work_items }) => ({ ...run, items: work_items }));
}

export async function fetchDispatchDiff(id: string, signal?: AbortSignal): Promise<DispatchDiff> {
    const report = await api<{ files?: ChangedFile[]; git_status?: string; verify_output?: string | null }>(
        `/api/orchestration/work/${encodeURIComponent(id)}/diff`, { signal });
    return { files: report.files ?? [], status: report.git_status ?? '', checks: report.verify_output ?? '' };
}

export async function controlDispatch(action: DispatchActionId, id: string, locale: string, prompt?: string): Promise<void> {
    const path = action === 'cancel' ? `runs/${encodeURIComponent(id)}/cancel`
        : `work/${encodeURIComponent(id)}/${action === 'continue' ? 'followup' : action}`;
    await api(`/api/orchestration/${path}`, { method: 'POST', body: JSON.stringify({ locale, prompt }) });
}
