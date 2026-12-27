// SPDX-License-Identifier: AGPL-3.0-only
import { api, ApiError } from './api';
import { conversationUrl, sameConversationId } from './chatConversations';
import { randomId } from './randomId';

type Row = Record<string, unknown>;
const object = (value: unknown): Row | undefined =>
    typeof value === 'object' && value !== null && !Array.isArray(value) ? value as Row : undefined;
const text = (value: unknown): string => typeof value === 'string' ? value.trim() : '';
const invalid = () => new ApiError(409, '', 'goal_revision_conflict');

export interface GoalSnapshot {
    owner: string;
    host: string;
    epoch: string;
    revision: number;
    canStart: boolean;
    canPause: boolean;
    canResume: boolean;
    canCancel: boolean;
    device: boolean;
    goal: {
        id: string;
        token: string;
        title: string;
        objective: string;
        status: string;
        constraints: string[];
        requirements: { id: string; description: string; status: string }[];
        entries: { id: string; content: string; status: string }[];
        wake?: number;
    } | null;
}

export type GoalChange =
    | { action: 'create' | 'update'; title: string; objective: string; constraints: string[] }
    | { action: 'pause' | 'resume' | 'cancel' | 'clear' }
    | { action: 'schedule'; time: number };

function parse(owner: string, value: unknown, expected?: GoalSnapshot): GoalSnapshot {
    const envelope = object(value);
    const projection = object(envelope?.goalProjection);
    const raw = object(envelope?.goal);
    const host = text(envelope?.source_host_id);
    const epoch = text(envelope?.source_store_epoch);
    if (!envelope || !host || !epoch || (expected && (expected.host !== host || expected.epoch !== epoch))
        || (envelope.conversationId !== undefined && !sameConversationId(text(envelope.conversationId), owner))) throw invalid();
    const active = projection ? object(projection.active) : raw;
    const id = text(active?.id);
    const token = text(projection?.control_token ?? raw?.control_token);
    const revision = projection?.revision ?? raw?.revision ?? 0;
    if (typeof revision !== 'number' || !Number.isSafeInteger(revision) || revision < 0 ||
        (active && (!id || !raw || raw.id !== id)) || (!active && raw) ||
        (projection && (typeof projection.can_submit !== 'boolean' || !('active' in projection)))) throw invalid();
    const device = raw?.execution_driver === 'device';
    const result: GoalSnapshot = {
        owner, host, epoch, revision, device, goal: null,
        // A legacy v2 GET can still display the goal. Never guess a control
        // token or offer an action not granted by the current projection.
        canStart: !device && (projection ? projection.can_submit === true : !active),
        canPause: !device && !!token && projection?.can_pause === true,
        canResume: !device && !!token && projection?.can_resume === true,
        canCancel: !device && !!token && projection?.can_cancel === true,
    };
    if (!active) return result;
    const requirements = Object.values(object(active.requirements) ?? {}).flatMap(item => {
        const row = object(item);
        if (!row || !text(row.id) || !text(row.description)) return [];
        return [{ id: text(row.id), description: text(row.description), status: text(row.status) }];
    });
    const work = object(active.work)?.entries;
    const entries = Array.isArray(work) ? work.map(object).filter((entry): entry is Row => !!entry) : [];
    const removed = new Set(entries.map(entry => text(entry.supersedes)));
    const wake = active.next_wake_at_epoch_ms;
    result.goal = {
        id, token, title: text(raw?.title), objective: text(active.objective ?? raw?.description),
        status: text(active.controlState ?? active.status), requirements,
        constraints: Array.isArray(active.constraints) ? active.constraints.map(text).filter(Boolean) : [],
        entries: entries.flatMap(row => {
            const key = text(row.id);
            if (!key || removed.has(key) || !text(row.content)) return [];
            removed.add(key);
            return [{ id: key, content: text(row.content), status: text(row.progress) }];
        }),
        wake: typeof wake === 'number' && Number.isSafeInteger(wake) && wake > 0 && wake <= 8.64e15 ? wake : undefined,
    };
    return result;
}

export async function readGoal(owner: string, signal: AbortSignal) {
    return parse(owner, await api(conversationUrl(owner) + '/goal', { signal, cache: 'no-store' }));
}

export function sameGoalVersion(a: GoalSnapshot, b: GoalSnapshot) {
    return a.owner === b.owner && a.epoch === b.epoch && a.host === b.host &&
        a.revision === b.revision && a.goal?.id === b.goal?.id && a.goal?.token === b.goal?.token;
}

export async function changeGoal(seen: GoalSnapshot, change: GoalChange, signal: AbortSignal) {
    const { owner, goal } = seen;
    const url = conversationUrl(owner) + '/goal';
    const scope = { expected_host_id: seen.host, expected_source_store_epoch: seen.epoch, expectedRevision: seen.revision };
    const target = { expectedGoalId: goal?.id, expectedControlToken: goal?.token };
    if (seen.device || (change.action !== 'create' && !goal?.token)) throw invalid();
    if (change.action === 'clear') {
        const result = await api<{ deleted: boolean }>(url, {
            method: 'DELETE', body: JSON.stringify({ ...scope, ...target }), signal,
        });
        if (!result.deleted) throw invalid();
        return readGoal(owner, signal);
    }
    const operationId = randomId();
    const body = change.action === 'create' || change.action === 'update'
        ? { ...scope, operationId, ...change, id: change.action === 'update' ? goal?.id : undefined }
        : { ...scope, control: { operationId, action: change.action, ...target,
            wakeAtEpochMs: change.action === 'schedule' ? change.time : undefined } };
    const result = await api<Row>(url, { method: 'POST', body: JSON.stringify(body), signal });
    if (result.operationId !== operationId || result.authoritative !== true) throw invalid();
    return parse(owner, result, seen);
}
