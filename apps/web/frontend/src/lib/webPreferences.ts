// SPDX-License-Identifier: Apache-2.0
import type { V2ReasoningEffort } from './v2Chat';

export type SendShortcutMode = 'enter' | 'mod_enter';
export type ResponseStylePreference = 'concise' | 'balanced' | 'detailed';

export interface WebAssistantPreferences {
    sendShortcut: SendShortcutMode;
    defaultExecutionBackend: string;
    defaultReasoningEffort: V2ReasoningEffort;
    responseStyle: ResponseStylePreference;
    autoCompactTriggerPercent: number;
}

const STORAGE_KEY = 'nola.web.preferences.v1';

const DEFAULTS: WebAssistantPreferences = {
    sendShortcut: 'enter',
    defaultExecutionBackend: 'nola',
    defaultReasoningEffort: 'automatic',
    responseStyle: 'balanced',
    autoCompactTriggerPercent: 85,
};

export function readWebPreferences(): WebAssistantPreferences {
    if (typeof localStorage === 'undefined') return { ...DEFAULTS };
    try {
        const raw = localStorage.getItem(STORAGE_KEY);
        if (!raw) return { ...DEFAULTS };
        const parsed = JSON.parse(raw) as Partial<WebAssistantPreferences>;
        return {
            sendShortcut: parsed.sendShortcut === 'mod_enter' ? 'mod_enter' : 'enter',
            defaultExecutionBackend:
                typeof parsed.defaultExecutionBackend === 'string' && parsed.defaultExecutionBackend.trim()
                    ? parsed.defaultExecutionBackend.trim()
                    : 'nola',
            defaultReasoningEffort:
                typeof parsed.defaultReasoningEffort === 'string' && parsed.defaultReasoningEffort.trim()
                    ? (parsed.defaultReasoningEffort.trim() as V2ReasoningEffort)
                    : 'automatic',
            responseStyle:
                parsed.responseStyle === 'concise' || parsed.responseStyle === 'detailed'
                    ? parsed.responseStyle
                    : 'balanced',
            autoCompactTriggerPercent:
                typeof parsed.autoCompactTriggerPercent === 'number' &&
                parsed.autoCompactTriggerPercent >= 60 &&
                parsed.autoCompactTriggerPercent <= 95
                    ? Math.round(parsed.autoCompactTriggerPercent)
                    : 80,
        };
    } catch {
        return { ...DEFAULTS };
    }
}

export function writeWebPreferences(patch: Partial<WebAssistantPreferences>): WebAssistantPreferences {
    const next = { ...readWebPreferences(), ...patch };
    if (typeof localStorage !== 'undefined') {
        try {
            localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
        } catch {
            // Ignore quota/storage errors in private browsing.
        }
    }
    return next;
}
