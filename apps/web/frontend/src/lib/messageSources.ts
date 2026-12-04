import { safeExternalHttpUrl } from './safeUrl.ts';

export interface MessageSourceItem {
    url: string;
    title: string;
    host: string;
}

const GENERIC_LINK_LABELS = new Set([
    'source',
    'sources',
    'link',
    'ref',
    'reference',
    'citation',
    'here',
    '来源',
    '來源',
    '链接',
    '連結',
    '参考',
    '參考',
    '出典',
    '출처',
    'quelle',
    'fuente',
    'источник',
]);

function stripCodeBlocks(markdown: string): string {
    // Strip fenced code blocks first, then inline code spans, so code examples do not become citations.
    return markdown
        .replace(/```[\s\S]*?```/g, ' ')
        .replace(/~~~[\s\S]*?~~~/g, ' ')
        .replace(/`[^`\n]+`/g, ' ');
}

function cleanLinkLabel(raw: string): string {
    return raw
        .replace(/[*_~`]/g, '')
        .replace(/\[([^\]]*)\]/g, '$1')
        .replace(/\s+/g, ' ')
        .trim();
}

function isMeaningfulTitle(label: string): boolean {
    if (!label) return false;
    if (/^\[?\d+\]?$/.test(label)) return false;
    if (/^https?:\/\//i.test(label)) return false;
    if (GENERIC_LINK_LABELS.has(label.toLowerCase())) return false;
    return true;
}

function fallbackTitleFromUrl(href: string): { title: string; host: string } {
    try {
        const parsed = new URL(href);
        const host = parsed.hostname.replace(/^www\./i, '');
        const segments = parsed.pathname.split('/').filter(Boolean);
        if (segments.length === 0) {
            return { title: host, host };
        }
        const tail = decodeURIComponent(segments[segments.length - 1]).replace(/[-_]+/g, ' ').trim();
        const shortTail = tail.length > 48 ? `${tail.slice(0, 47)}…` : tail;
        return { title: shortTail ? `${host} · ${shortTail}` : host, host };
    } catch {
        return { title: href, host: '' };
    }
}

function trimTrailingUrlPunctuation(raw: string): string {
    let out = raw;
    while (out.length > 0 && /[.,;:!?'"`>\]。，；：！？）】》」』]$/.test(out)) {
        out = out.slice(0, -1);
    }
    // Balance trailing ')' if there are more ')' than '(' in the URL.
    while (out.endsWith(')')) {
        const opens = (out.match(/\(/g) ?? []).length;
        const closes = (out.match(/\)/g) ?? []).length;
        if (closes > opens) {
            out = out.slice(0, -1);
        } else {
            break;
        }
    }
    return out;
}

/**
 * Extracts unique, safe external HTTP(S) citations from an assistant message's Markdown content.
 * Preserves first-appearance order and rejects non-HTTP(S) schemes (javascript:, data:, file:, etc.).
 */
export function extractMessageSources(markdown: string | null | undefined): MessageSourceItem[] {
    if (!markdown || (!markdown.includes('http://') && !markdown.includes('https://'))) {
        return [];
    }
    const cleaned = stripCodeBlocks(markdown);
    const byUrl = new Map<string, MessageSourceItem>();

    const record = (rawUrl: string, rawLabel?: string) => {
        const safe = safeExternalHttpUrl(rawUrl);
        if (!safe) return;
        const label = rawLabel ? cleanLinkLabel(rawLabel) : '';
        const meaningful = isMeaningfulTitle(label);
        const existing = byUrl.get(safe);
        if (existing) {
            // Upgrade title if we previously only saw a bare URL or generic label.
            if (meaningful && existing.title === fallbackTitleFromUrl(safe).title) {
                existing.title = label;
            }
            return;
        }
        const fallback = fallbackTitleFromUrl(safe);
        byUrl.set(safe, {
            url: safe,
            title: meaningful ? label : fallback.title,
            host: fallback.host,
        });
    };

    // Pass 1: Markdown links [label](url) (excluding images ![alt](url))
    const mdLinkRe = /(!?)\[([^\]\n]{1,240})\]\(([^)\s]+)(?:\s+"[^"]*")?\)/g;
    let withoutMdLinks = cleaned;
    for (const match of cleaned.matchAll(mdLinkRe)) {
        const isImage = match[1] === '!';
        if (!isImage) {
            record(match[3], match[2]);
        }
    }
    withoutMdLinks = cleaned.replace(mdLinkRe, ' ');

    // Pass 2: Bare http(s):// URLs
    const bareUrlRe = /https?:\/\/[^\s<>()[\]"']+(?:\([^\s<>()[\]"']*\))?[^\s<>[\]"']*/gi;
    for (const match of withoutMdLinks.matchAll(bareUrlRe)) {
        record(trimTrailingUrlPunctuation(match[0]));
    }

    return [...byUrl.values()];
}
