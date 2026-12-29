// SPDX-License-Identifier: AGPL-3.0-only
import { ApiError, api } from './api';
import { subscribeChanges } from './changes';
import { autoArchiveMax, autoCompactMin, autoCompactMax } from './corePresentationPolicy';
import { readWebPreferences, writeWebPreferences, type ExternalAgentDefault, type WebAssistantPreferences } from './webPreferences';

/** Core owns these. The browser keeps the last answer only for the first paint. */
type Values = Pick<WebAssistantPreferences, 'autoCompactTriggerPercent' | 'groupConversationsByWorkspace' | 'conversationAutoArchiveDays'
    | 'defaultExecutionBackend' | 'defaultReasoningEffort' | 'externalAgentDefaults'>
    & { workspaceOrder: string[] };
export type CorePreference = Exclude<keyof Values, 'externalAgentDefaults'>;
type Group = 'conversations' | 'compaction' | 'assistant';
const fields = {
    autoCompactTriggerPercent: ['compaction', 'autoCompactTriggerPercent'],
    groupConversationsByWorkspace: ['conversations', 'groupByWorkspace'],
    conversationAutoArchiveDays: ['conversations', 'autoArchiveDays'],
    workspaceOrder: ['conversations', 'workspaceOrder'],
    defaultExecutionBackend: ['assistant', 'default_execution_backend'],
    defaultReasoningEffort: ['assistant', 'default_reasoning_effort'],
    externalAgentDefaults: ['assistant', 'external_agents'],
} as const satisfies Record<keyof Values, readonly [Group, string]>;
const group = (key: keyof Values): Group => fields[key][0];
const storageKey = 'nola.web.workspaceOrder.v1';
const reads = new Map<Group, Promise<void>>();
const versions = new Map<keyof Values, number>();
const pending = new Map<keyof Values, { next: Values[keyof Values]; done: Promise<void> }>();
const version = (key: keyof Values) => versions.get(key) ?? 0;

function parseOrder(value: unknown): string[] | undefined {
    if (!Array.isArray(value) || !value.every(v => typeof v === 'string')) return;
    return [...new Set<string>(value)];
}

function initialOrder(): string[] {
    try { return parseOrder(JSON.parse(localStorage.getItem(storageKey) ?? '[]')) ?? []; }
    catch { return []; }
}

let order = initialOrder();
export const readWorkspaceOrder = (): readonly string[] => order;

interface CoreAgentDefault { default_model_id?: string | null; enabled_model_ids?: string[]; default_reasoning_effort?: string | null }
function decodeAgents(value: unknown): Record<string, ExternalAgentDefault> | undefined {
    if (!value || typeof value !== 'object' || Array.isArray(value)) return;
    return Object.fromEntries(Object.entries(value as Record<string, CoreAgentDefault>).map(([id, agent]) => [id, {
        ...(agent.default_model_id ? { modelId: agent.default_model_id } : {}),
        ...(agent.enabled_model_ids?.length ? { enabledModelIds: agent.enabled_model_ids } : {}),
        ...(agent.default_reasoning_effort ? { reasoningEffort: agent.default_reasoning_effort } : {}),
    }]));
}
const encodeAgent = (agent: ExternalAgentDefault): CoreAgentDefault => ({
    ...('modelId' in agent ? { default_model_id: agent.modelId ?? null } : {}),
    ...('enabledModelIds' in agent ? { enabled_model_ids: agent.enabledModelIds ?? [] } : {}),
    ...('reasoningEffort' in agent ? { default_reasoning_effort: agent.reasoningEffort ?? null } : {}),
});

function decode(key: keyof Values, response: Record<string, unknown>): Values[keyof Values] | undefined {
    const value = response[fields[key][1]];
    // Null means the choice was never made.
    if (key === 'defaultExecutionBackend') return value === null ? 'nola' : typeof value === 'string' ? value : undefined;
    if (key === 'defaultReasoningEffort') return value === null ? 'automatic' : typeof value === 'string' ? value : undefined;
    if (key === 'externalAgentDefaults') return decodeAgents(value);
    if (key === 'workspaceOrder') return parseOrder(value);
    if (key === 'groupConversationsByWorkspace') return typeof value === 'boolean' ? value : undefined;
    const [min, max] = key === 'autoCompactTriggerPercent' ? [autoCompactMin, autoCompactMax] : [0, autoArchiveMax];
    return typeof value === 'number' && Number.isInteger(value) && value >= min && value <= max ? value : undefined;
}

const same = (left: unknown, right: unknown) => left === right || JSON.stringify(left) === JSON.stringify(right);
function display(changes: Partial<Values>) {
    const { workspaceOrder, ...settings } = changes;
    const orderChanged = workspaceOrder && (order.length !== workspaceOrder.length || order.some((v, i) => v !== workspaceOrder[i]));
    if (workspaceOrder && orderChanged) {
        order = [...workspaceOrder];
        try { localStorage.setItem(storageKey, JSON.stringify(order)); } catch { /* Keep the in-memory preview. */ }
    }
    const current = readWebPreferences();
    if ((Object.keys(settings) as (keyof typeof settings)[]).some(key => !same(current[key], settings[key]))) {
        writeWebPreferences(settings);
    } else if (orderChanged) {
        window.dispatchEvent(new CustomEvent('nola:preferences-changed', { detail: current }));
    }
}

// Earlier versions kept these in each browser. Hand them to Core once, and only
// where nobody has chosen anything there yet.
const movedKey = 'nola.web.assistantDefaults.moved';
async function moveAssistantDefaults(response: Record<string, unknown>): Promise<Record<string, unknown>> {
    try { if (localStorage.getItem(movedKey)) return response; } catch { return response; }
    const local = readWebPreferences(), known = decodeAgents(response.external_agents) ?? {};
    const agents = Object.entries(local.externalAgentDefaults ?? {}).filter(([id]) => !known[id]);
    const patch = {
        ...(response.default_execution_backend === null && local.defaultExecutionBackend !== 'nola'
            ? { default_execution_backend: local.defaultExecutionBackend } : {}),
        ...(response.default_reasoning_effort === null && local.defaultReasoningEffort !== 'automatic'
            ? { default_reasoning_effort: local.defaultReasoningEffort } : {}),
        ...(agents.length ? { external_agents: Object.fromEntries(agents.map(([id, agent]) => [id, encodeAgent(agent)])) } : {}),
    };
    const next = Object.keys(patch).length
        ? await api<Record<string, unknown>>('/api/settings/assistant', { method: 'PATCH', body: JSON.stringify(patch) }) : response;
    try { localStorage.setItem(movedKey, '1'); } catch { /* It is offered again next time. */ }
    return next;
}

// An older Host does not have this group. The browser keeps the choice there.
const unsupported = (section: Group, cause: unknown) => section === 'assistant' && cause instanceof ApiError && cause.status === 404;

// Several pages can ask at once. Only one GET per group is needed. A late
// response cannot overwrite an edit or rollback.
export function refreshCorePreferences(section: Group): Promise<void> {
    const current = reads.get(section);
    if (current) return current;
    const observed = (Object.keys(fields) as (keyof Values)[])
        .filter(key => group(key) === section && !pending.has(key))
        .map(key => [key, version(key)] as const);
    const request = api<Record<string, unknown>>('/api/settings/' + section)
        .then(response => section === 'assistant' ? moveAssistantDefaults(response) : response)
        .then(response => {
            const changes: Partial<Values> = {};
            for (const [key, ticket] of observed) {
                if (ticket !== version(key)) continue;
                const value = decode(key, response);
                if (value === undefined) throw new Error('invalid_settings_response');
                Object.assign(changes, { [key]: value });
            }
            display(changes);
        })
        .catch(cause => { if (!unsupported(section, cause)) throw cause; })
        .finally(() => { reads.delete(section); });
    reads.set(section, request);
    return request;
}

/** Keeps every page on Core's values, whoever changes them. */
export function followCorePreferences(active: () => boolean): () => void {
    const refresh = () => {
        if (!active()) return;
        for (const section of ['conversations', 'compaction', 'assistant'] as const) void refreshCorePreferences(section).catch(() => {});
    };
    refresh();
    return subscribeChanges(['settings', 'models'], refresh);
}

// One agent at a time, in order. Core keeps the default among the enabled
// models, so its answer replaces the preview.
let agentWrites: Promise<unknown> = Promise.resolve();
export async function saveExternalAgentDefault(id: string, patch: ExternalAgentDefault): Promise<void> {
    const key = 'externalAgentDefaults', before = readWebPreferences()[key] ?? {};
    const ticket = version(key) + 1;
    versions.set(key, ticket);
    display({ [key]: { ...before, [id]: { ...before[id], ...patch } } });
    const write = agentWrites.then(() => api<Record<string, unknown>>('/api/settings/assistant', {
        method: 'PATCH', body: JSON.stringify({ external_agents: { [id]: encodeAgent(patch) } }),
    }));
    agentWrites = write.catch(() => {});
    try {
        const saved = decodeAgents((await write).external_agents);
        if (ticket === version(key) && saved) display({ [key]: saved });
    } catch (cause) {
        if (unsupported('assistant', cause)) return;
        if (ticket === version(key)) await refreshCorePreferences('assistant').catch(() => display({ [key]: before }));
        throw cause;
    }
}

// Serialize changes to each Core setting independently. A quick succession of
// changes needs at most one pending value, even across page transitions.
export function saveCorePreference<K extends CorePreference>(key: K, next: Values[K]): Promise<void> {
    const active = pending.get(key);
    const previous = key === 'workspaceOrder' ? order : readWebPreferences()[key as Exclude<CorePreference, 'workspaceOrder'>];
    versions.set(key, version(key) + 1);
    if (active) {
        active.next = next;
        display({ [key]: next });
        return active.done;
    }
    const item: { next: Values[keyof Values]; done: Promise<void> } = { next, done: Promise.resolve() };
    pending.set(key, item);
    item.done = Promise.resolve().then(async () => {
        let confirmed: Values[keyof Values] = previous;
        try {
            while (true) {
                const ticket = version(key);
                const requested = item.next;
                try {
                    const result = await api<Record<string, unknown>>('/api/settings/' + group(key), {
                        method: 'PATCH', body: JSON.stringify({ [fields[key][1]]: requested }),
                    });
                    const saved = decode(key, result);
                    if (saved === undefined) throw new Error('invalid_settings_response');
                    confirmed = saved;
                } catch (cause) {
                    if (version(key) !== ticket) continue;
                    if (unsupported(group(key), cause)) return;
                    display({ [key]: confirmed });
                    throw cause;
                }
                if (ticket === version(key) || confirmed === item.next) {
                    display({ [key]: confirmed });
                    return;
                }
            }
        } finally {
            pending.delete(key);
        }
    });
    display({ [key]: next });
    return item.done;
}
