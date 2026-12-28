export const expertBubbleColors = ['red', 'orange', 'yellow', 'green', 'teal', 'blue', 'purple', 'pink'] as const;
export type ExpertBubbleColor = typeof expertBubbleColors[number];

export const expertBubblePalette: Record<ExpertBubbleColor, readonly [string, string]> = {
    red: ['#F8F1F1', '#1C1313'],
    orange: ['#F8F4EF', '#1C1712'],
    yellow: ['#F7F6ED', '#1A190F'],
    green: ['#F1F6F2', '#111A14'],
    teal: ['#EFF6F6', '#101A1B'],
    blue: ['#F2F6F8', '#11171B'],
    purple: ['#F6F3F7', '#18141C'],
    pink: ['#F8F2F5', '#1C1318'],
};

export const expertAccentPalette: Record<ExpertBubbleColor, string> = {
    red: '#D64545',
    orange: '#D97724',
    yellow: '#C29B1B',
    green: '#2E8B57',
    teal: '#1F8A8A',
    blue: '#2F6FD6',
    purple: '#7E57C2',
    pink: '#C94B88',
};

const botColorAliases: Record<string, string> = {
    ...expertAccentPalette,
    indigo: '#4f46e5',
    emerald: '#059669',
    amber: '#d97706',
    rose: '#e11d48',
    violet: '#7c3aed',
    slate: '#475569',
};

export function botAccentColor(color?: string | null): string {
    return botColorAliases[(color ?? 'teal').trim().toLowerCase()] ?? expertAccentPalette.teal;
}

export function botAvatarInitial(name?: string | null): string {
    const trimmed = (name ?? '').trim();
    const first = Array.from(trimmed)[0];
    return first ? first.toUpperCase() : 'B';
}

const storageKey = 'nola.experts.bubble-colors';
const saved = new Map<string, ExpertBubbleColor>();
const listeners = new Set<() => void>();
let loaded = false;

const key = (host: string, agent: string) => JSON.stringify([host || 'local', agent]);
const valid = (value: unknown): value is ExpertBubbleColor =>
    typeof value === 'string' && expertBubbleColors.includes(value as ExpertBubbleColor);

function load() {
    if (loaded || typeof localStorage === 'undefined') return;
    loaded = true;
    try {
        const value: unknown = JSON.parse(localStorage.getItem(storageKey) ?? '{}');
        if (!value || typeof value !== 'object' || Array.isArray(value)) return;
        for (const [id, color] of Object.entries(value)) {
            if (valid(color)) saved.set(id, color);
        }
    } catch {
        /* Local display preference only. */
    }
}

export function expertBubbleColor(host: string, agent: string, fallback?: string): ExpertBubbleColor {
    load();
    const stored = saved.get(key(host, agent));
    if (stored) return stored;
    if (valid(fallback)) return fallback;
    // Stable hash fallback so different experts automatically get distinct colors
    let hash = 0;
    for (let i = 0; i < agent.length; i++) {
        hash = ((hash << 5) - hash + agent.charCodeAt(i)) | 0;
    }
    return expertBubbleColors[Math.abs(hash) % expertBubbleColors.length];
}

export function observeExpertBubbleColors(listener: () => void): () => void {
    listeners.add(listener);
    return () => listeners.delete(listener);
}
