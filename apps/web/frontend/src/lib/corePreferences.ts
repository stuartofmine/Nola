// SPDX-License-Identifier: AGPL-3.0-only
import { api } from './api';
import { autoArchiveMax, autoCompactMin, autoCompactMax } from './corePresentationPolicy';
import { readWebPreferences, writeWebPreferences, type WebAssistantPreferences } from './webPreferences';

type Values = Pick<WebAssistantPreferences, 'autoCompactTriggerPercent' | 'groupConversationsByWorkspace' | 'conversationAutoArchiveDays'>
    & { workspaceOrder: string[] };
export type CorePreference = keyof Values;
type Group = 'conversations' | 'compaction';
const fields = {
    autoCompactTriggerPercent: 'autoCompactTriggerPercent',
    groupConversationsByWorkspace: 'groupByWorkspace',
    conversationAutoArchiveDays: 'autoArchiveDays',
    workspaceOrder: 'workspaceOrder',
} as const;
const group = (key: CorePreference): Group => key === 'autoCompactTriggerPercent' ? 'compaction' : 'conversations';
const storageKey = 'nola.web.workspaceOrder.v1';
const reads = new Map<Group, Promise<void>>();
const versions = new Map<CorePreference, number>();
const pending = new Map<CorePreference, { next: Values[CorePreference]; done: Promise<void> }>();
const version = (key: CorePreference) => versions.get(key) ?? 0;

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

function decode(key: CorePreference, response: Record<string, unknown>): Values[CorePreference] | undefined {
    const value = response[fields[key]];
    if (key === 'workspaceOrder') return parseOrder(value);
    if (key === 'groupConversationsByWorkspace') return typeof value === 'boolean' ? value : undefined;
    const [min, max] = key === 'autoCompactTriggerPercent' ? [autoCompactMin, autoCompactMax] : [0, autoArchiveMax];
    return typeof value === 'number' && Number.isInteger(value) && value >= min && value <= max ? value : undefined;
}

function display(changes: Partial<Values>) {
    const { workspaceOrder, ...settings } = changes;
    const orderChanged = workspaceOrder && (order.length !== workspaceOrder.length || order.some((v, i) => v !== workspaceOrder[i]));
    if (workspaceOrder && orderChanged) {
        order = [...workspaceOrder];
        try { localStorage.setItem(storageKey, JSON.stringify(order)); } catch { /* Keep the in-memory preview. */ }
    }
    const current = readWebPreferences();
    if ((Object.keys(settings) as (keyof typeof settings)[]).some(key => current[key] !== settings[key])) {
        writeWebPreferences(settings);
    } else if (orderChanged) {
        window.dispatchEvent(new CustomEvent('nola:preferences-changed', { detail: current }));
    }
}

// Both settings and the conversation directory can be mounted. Only one GET
// per group is needed. A late response cannot overwrite an edit or rollback.
export function refreshCorePreferences(section: Group): Promise<void> {
    const current = reads.get(section);
    if (current) return current;
    const observed = (Object.keys(fields) as CorePreference[])
        .filter(key => group(key) === section && !pending.has(key))
        .map(key => [key, version(key)] as const);
    const request = api<Record<string, unknown>>('/api/settings/' + section).then(response => {
        const changes: Partial<Values> = {};
        for (const [key, ticket] of observed) {
            if (ticket !== version(key)) continue;
            const value = decode(key, response);
            if (value === undefined) throw new Error('invalid_settings_response');
            Object.assign(changes, { [key]: value });
        }
        display(changes);
    }).finally(() => { reads.delete(section); });
    reads.set(section, request);
    return request;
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
    const item = { next: next as Values[CorePreference], done: Promise.resolve() };
    pending.set(key, item);
    item.done = Promise.resolve().then(async () => {
        let confirmed: Values[CorePreference] = previous;
        try {
            while (true) {
                const ticket = version(key);
                const requested = item.next;
                try {
                    const result = await api<Record<string, unknown>>('/api/settings/' + group(key), {
                        method: 'PATCH', body: JSON.stringify({ [fields[key]]: requested }),
                    });
                    const saved = decode(key, result);
                    if (saved === undefined) throw new Error('invalid_settings_response');
                    confirmed = saved;
                } catch (cause) {
                    if (version(key) !== ticket) continue;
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
