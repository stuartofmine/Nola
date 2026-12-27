// SPDX-License-Identifier: AGPL-3.0-only
import { autoArchiveDefault, autoArchiveMax, autoCompactDefault, autoCompactMin, autoCompactMax } from './corePresentationPolicy';
import type { V2ReasoningEffort } from './v2Chat';

export type SendShortcutMode = 'enter' | 'mod_enter';
export type FontScale = 'small' | 'standard' | 'large' | 'xlarge';

export const FONT_SCALE_MULTIPLIERS: Record<FontScale, number> = {
    small: 0.9,
    standard: 1.0,
    large: 1.12,
    xlarge: 1.25,
};

export interface ExternalAgentDefault {
    modelId?: string;
    enabledModelIds?: string[];
    reasoningEffort?: string;
}

export interface WebAssistantPreferences {
    sendShortcut: SendShortcutMode;
    fontScale: FontScale;
    defaultExecutionBackend: string;
    defaultReasoningEffort: V2ReasoningEffort;
    autoCompactTriggerPercent: number;
    conversationAutoArchiveDays: number;
    groupConversationsByWorkspace: boolean;
    externalAgentDefaults?: Record<string, ExternalAgentDefault>;
}

const STORAGE_KEY = 'nola.web.preferences.v1';
const FONT_SCALE_STORAGE_KEY = 'nola_font_scale';

const DEFAULTS: WebAssistantPreferences = {
    sendShortcut: 'enter',
    fontScale: 'standard',
    defaultExecutionBackend: 'nola',
    defaultReasoningEffort: 'automatic',
    autoCompactTriggerPercent: autoCompactDefault,
    conversationAutoArchiveDays: autoArchiveDefault,
    groupConversationsByWorkspace: false,
    externalAgentDefaults: {},
};

export function parseFontScale(raw: unknown): FontScale {
    if (raw === 'small' || raw === 'standard' || raw === 'large' || raw === 'xlarge') {
        return raw;
    }
    return 'standard';
}

export function applyFontScale(scale: FontScale): void {
    if (typeof document === 'undefined') return;
    const resolved = parseFontScale(scale);
    const mult = FONT_SCALE_MULTIPLIERS[resolved];
    document.documentElement.style.setProperty('--font-scale', String(mult));
    document.documentElement.style.fontSize = `${Math.round(mult * 100)}%`;
}

function sanitizeExternalAgentDefaults(raw: unknown): Record<string, ExternalAgentDefault> {
    if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return {};
    const out: Record<string, ExternalAgentDefault> = {};
    for (const [key, val] of Object.entries(raw as Record<string, unknown>)) {
        const id = key.trim();
        if (!id || !val || typeof val !== 'object' || Array.isArray(val)) continue;
        const entry = val as { modelId?: unknown; enabledModelIds?: unknown; reasoningEffort?: unknown };
        const cleaned: ExternalAgentDefault = {};
        if (typeof entry.modelId === 'string' && entry.modelId.trim()) {
            cleaned.modelId = entry.modelId.trim();
        }
        if (Array.isArray(entry.enabledModelIds)) {
            const seen = new Set<string>();
            const list: string[] = [];
            for (const rawId of entry.enabledModelIds) {
                if (typeof rawId !== 'string') continue;
                const trimmed = rawId.trim();
                if (!trimmed || seen.has(trimmed)) continue;
                seen.add(trimmed);
                list.push(trimmed);
            }
            if (list.length > 0) cleaned.enabledModelIds = list;
        }
        if (typeof entry.reasoningEffort === 'string' && entry.reasoningEffort.trim()) {
            cleaned.reasoningEffort = entry.reasoningEffort.trim();
        }
        if (cleaned.modelId || cleaned.enabledModelIds?.length || cleaned.reasoningEffort) {
            out[id] = cleaned;
        }
    }
    return out;
}

let cachedPreferences: WebAssistantPreferences | null = null;
let storageListenerAttached = false;

function ensureStorageInvalidationListener() {
    if (storageListenerAttached || typeof window === 'undefined') return;
    storageListenerAttached = true;
    window.addEventListener('storage', event => {
        if (event.key === null || event.key === STORAGE_KEY || event.key === FONT_SCALE_STORAGE_KEY) {
            cachedPreferences = null;
            if (event.key === null || event.key === FONT_SCALE_STORAGE_KEY) {
                applyFontScale(readWebPreferences().fontScale);
            }
        }
    });
}

export function readWebPreferences(): WebAssistantPreferences {
    if (cachedPreferences) return cachedPreferences;
    if (typeof localStorage === 'undefined') return { ...DEFAULTS };
    ensureStorageInvalidationListener();
    try {
        const storedScale = localStorage.getItem(FONT_SCALE_STORAGE_KEY);
        const raw = localStorage.getItem(STORAGE_KEY);
        if (!raw) {
            cachedPreferences = {
                ...DEFAULTS,
                fontScale: storedScale ? parseFontScale(storedScale) : DEFAULTS.fontScale,
            };
            return cachedPreferences;
        }
        const parsed = JSON.parse(raw) as Partial<WebAssistantPreferences>;
        cachedPreferences = {
            sendShortcut: parsed.sendShortcut === 'mod_enter' ? 'mod_enter' : 'enter',
            fontScale: storedScale ? parseFontScale(storedScale) : parseFontScale(parsed.fontScale),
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
                parsed.autoCompactTriggerPercent >= autoCompactMin &&
                parsed.autoCompactTriggerPercent <= autoCompactMax
                    ? Math.round(parsed.autoCompactTriggerPercent)
                    : DEFAULTS.autoCompactTriggerPercent,
            conversationAutoArchiveDays:
                typeof parsed.conversationAutoArchiveDays === 'number' &&
                Number.isFinite(parsed.conversationAutoArchiveDays) &&
                parsed.conversationAutoArchiveDays >= 0 &&
                parsed.conversationAutoArchiveDays <= autoArchiveMax
                    ? Math.round(parsed.conversationAutoArchiveDays)
                    : DEFAULTS.conversationAutoArchiveDays,
            groupConversationsByWorkspace:
                typeof parsed.groupConversationsByWorkspace === 'boolean'
                    ? parsed.groupConversationsByWorkspace
                    : DEFAULTS.groupConversationsByWorkspace,
            externalAgentDefaults: sanitizeExternalAgentDefaults(parsed.externalAgentDefaults),
        };
        return cachedPreferences;
    } catch {
        cachedPreferences = { ...DEFAULTS };
        return cachedPreferences;
    }
}

export function writeWebPreferences(patch: Partial<WebAssistantPreferences>): WebAssistantPreferences {
    const next: WebAssistantPreferences = {
        ...readWebPreferences(),
        ...patch,
        ...(patch.fontScale !== undefined ? { fontScale: parseFontScale(patch.fontScale) } : {}),
    };
    cachedPreferences = next;
    if (typeof localStorage !== 'undefined') {
        try {
            localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
            if (patch.fontScale !== undefined) {
                localStorage.setItem(FONT_SCALE_STORAGE_KEY, next.fontScale);
            }
        } catch {
            // Ignore quota/storage errors in private browsing.
        }
    }
    if (patch.fontScale !== undefined) {
        applyFontScale(next.fontScale);
    }
    if (typeof window !== 'undefined') {
        window.dispatchEvent(new CustomEvent('nola:preferences-changed', { detail: next }));
    }
    return next;
}
