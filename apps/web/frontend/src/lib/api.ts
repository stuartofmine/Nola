import { get } from 'svelte/store';
import { locale } from './i18n.ts';

export class ApiError extends Error {
    status: number;
    code?: string;
    constructor(status: number, message: string, code?: string) {
        super(message); this.status = status; this.code = code;
    }
}

export function csrfToken(cookie: string): string | undefined {
    const item = cookie.split(';').map(value => value.trim()).find(value => value.startsWith('nola_web_csrf='));
    return item?.slice('nola_web_csrf='.length);
}

/** Shared same-origin boundary for both JSON requests and streaming responses. */
export async function apiResponse(path: string, options: RequestInit = {}): Promise<Response> {
    // Credentials and CSRF tokens never leave the same-origin API boundary.
    if (!path.startsWith('/api/') || path.includes('\\')) throw new Error('Invalid API path');
    const headers = new Headers(options.headers);
    if (!headers.has('Accept-Language')) headers.set('Accept-Language', get(locale));
    if (typeof options.body === 'string' && !headers.has('Content-Type')) headers.set('Content-Type', 'application/json');
    const token = csrfToken(document.cookie);
    if (token && options.method && !['GET', 'HEAD'].includes(options.method.toUpperCase())) headers.set('X-Nola-CSRF', token);
    return fetch(path, { ...options, headers, credentials: 'same-origin' });
}

export function extractErrorText(value: unknown, fallback = 'Unknown error'): string {
    if (typeof value === 'string') {
        const trimmed = value.trim();
        return trimmed || fallback;
    }
    if (value && typeof value === 'object') {
        const record = value as Record<string, unknown>;
        for (const candidate of [record.message, record.error, record.detail]) {
            if (typeof candidate === 'string' && candidate.trim()) {
                return candidate.trim();
            }
            if (candidate && typeof candidate === 'object') {
                const nested = extractErrorText(candidate, '');
                if (nested) return nested;
            }
        }
        try {
            const serialized = JSON.stringify(value);
            if (serialized && serialized !== '{}') return serialized;
        } catch {
            // Fall through to fallback.
        }
    }
    if (typeof value === 'number' || typeof value === 'boolean') {
        return String(value);
    }
    return fallback;
}

export async function api<T>(path: string, options: RequestInit = {}): Promise<T> {
    const response = await apiResponse(path, options);
    const value = await response.json().catch(() => ({} as Record<string, unknown>));
    if (!response.ok) {
        const errObj = value.error && typeof value.error === 'object' ? (value.error as Record<string, unknown>) : undefined;
        const message = extractErrorText(value.error ?? value.detail ?? value.message ?? value, `HTTP ${response.status}`);
        const code =
            typeof value.code === 'string'
                ? value.code
                : typeof value.errorCode === 'string'
                  ? value.errorCode
                  : typeof errObj?.code === 'string'
                    ? errObj.code
                    : undefined;
        throw new ApiError(response.status, message, code);
    }
    return value as T;
}

export function errorMessage(error: unknown): string {
    return error instanceof Error ? error.message : String(error);
}
