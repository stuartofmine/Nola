// SPDX-License-Identifier: Apache-2.0
import type { V2ReasoningEffort } from './v2Chat';

export type SendShortcutMode = 'enter' | 'mod_enter';

export interface WebAssistantPreferences {
    sendShortcut: SendShortcutMode;
    defaultExecutionBackend: string;
    defaultReasoningEffort: V2ReasoningEffort;
    autoCompactTriggerPercent: number;
    conversationAutoArchiveDays: number;
    groupConversationsByWorkspace: boolean;
}

const STORAGE_KEY = 'nola.web.preferences.v1';

const DEFAULTS: WebAssistantPreferences = {
    sendShortcut: 'enter',
    defaultExecutionBackend: 'nola',
    defaultReasoningEffort: 'automatic',
    autoCompactTriggerPercent: 85,
    conversationAutoArchiveDays: 7,
    groupConversationsByWorkspace: true,
};

let cachedPreferences: WebAssistantPreferences | null = null;
let storageListenerAttached = false;

function ensureStorageInvalidationListener() {
    if (storageListenerAttached || typeof window === 'undefined') return;
    storageListenerAttached = true;
    window.addEventListener('storage', event => {
        if (event.key === null || event.key === STORAGE_KEY) {
            cachedPreferences = null;
        }
    });
}

export function readWebPreferences(): WebAssistantPreferences {
    if (cachedPreferences) return cachedPreferences;
    if (typeof localStorage === 'undefined') return { ...DEFAULTS };
    ensureStorageInvalidationListener();
    try {
        const raw = localStorage.getItem(STORAGE_KEY);
        if (!raw) {
            cachedPreferences = { ...DEFAULTS };
            return cachedPreferences;
        }
        const parsed = JSON.parse(raw) as Partial<WebAssistantPreferences>;
        cachedPreferences = {
            sendShortcut: parsed.sendShortcut === 'mod_enter' ? 'mod_enter' : 'enter',
            defaultExecutionBackend:
                typeof parsed.defaultExecutionBackend === 'string' && parsed.defaultExecutionBackend.trim()
                    ? parsed.defaultExecutionBackend.trim()
                    : 'nola',
            defaultReasoningEffort:
                typeof parsed.defaultReasoningEffort === 'string' && parsed.defaultReasoningEffort.trim()
                    ? (parsed.defaultReasoningEffort.trim() as V2ReasoningEffort)
                    : 'automatic',
            autoCompactTriggerPercent:
                typeof parsed.autoCompactTriggerPercent === 'number' &&
                Number.isFinite(parsed.autoCompactTriggerPercent) &&
                parsed.autoCompactTriggerPercent >= 50 &&
                parsed.autoCompactTriggerPercent <= 92
                    ? Math.round(parsed.autoCompactTriggerPercent)
                    : DEFAULTS.autoCompactTriggerPercent,
            conversationAutoArchiveDays:
                typeof parsed.conversationAutoArchiveDays === 'number' &&
                Number.isFinite(parsed.conversationAutoArchiveDays) &&
                parsed.conversationAutoArchiveDays >= 0 &&
                parsed.conversationAutoArchiveDays <= 365
                    ? Math.round(parsed.conversationAutoArchiveDays)
                    : DEFAULTS.conversationAutoArchiveDays,
            groupConversationsByWorkspace:
                typeof parsed.groupConversationsByWorkspace === 'boolean'
                    ? parsed.groupConversationsByWorkspace
                    : DEFAULTS.groupConversationsByWorkspace,
        };
        return cachedPreferences;
    } catch {
        cachedPreferences = { ...DEFAULTS };
        return cachedPreferences;
    }
}

export function writeWebPreferences(patch: Partial<WebAssistantPreferences>): WebAssistantPreferences {
    const next = { ...readWebPreferences(), ...patch };
    cachedPreferences = next;
    if (typeof localStorage !== 'undefined') {
        try {
            localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
        } catch {
            // Ignore quota/storage errors in private browsing.
        }
    }
    if (typeof window !== 'undefined') {
        window.dispatchEvent(new CustomEvent('nola:preferences-changed', { detail: next }));
    }
    return next;
}
