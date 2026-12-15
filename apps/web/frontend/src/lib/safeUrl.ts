import { externalWebSchemes } from './corePresentationPolicy.ts';

/**
 * Validates that a URL string is a safe external http(s) URL.
 * Rejects javascript:, data:, file:, vbscript:, relative URLs, control characters,
 * and URLs containing embedded credentials.
 */
export function safeExternalHttpUrl(raw: unknown): string | null {
    if (typeof raw !== 'string') return null;
    const trimmed = raw.trim();
    if (!trimmed || /[\u0000-\u001f\u007f]/.test(trimmed)) return null;
    let parsed: URL;
    try {
        parsed = new URL(trimmed);
    } catch {
        return null;
    }
    if (!externalWebSchemes.includes(parsed.protocol) || !parsed.hostname) return null;
    if (parsed.username || parsed.password) return null;
    return parsed.href;
}
