import { get } from 'svelte/store';
import { locale, t } from './i18n.ts';
import { normalizeEngineStatus, type EngineStatus, type LocalEngine } from './modelAcquisition.ts';

export type ErrorCategory =
    | 'validation'
    | 'auth'
    | 'not_found'
    | 'conflict'
    | 'rate_limit'
    | 'upstream'
    | 'network'
    | 'cancelled'
    | 'storage'
    | 'internal';

export type RecoveryAction =
    | 'none'
    | 'retry'
    | 'edit_and_retry'
    | 'refresh_state'
    | 'switch_model'
    | 'configure_model'
    | 'reauthenticate'
    | 'reconnect_host'
    | 'check_network'
    | 'wait_and_retry'
    | 'cancel_active_turn';

export interface CanonicalError {
    schema_version: number;
    code: string;
    category: ErrorCategory;
    retryable: boolean;
    recovery_action: RecoveryAction;
    user_message: string;
    debug_detail?: string;
    retry_after_ms?: number;
    http_status?: number;
    request_id?: string;
    metadata?: Record<string, unknown>;
}

const VALID_ERROR_CATEGORIES: ReadonlySet<ErrorCategory> = new Set<ErrorCategory>([
    'validation',
    'auth',
    'not_found',
    'conflict',
    'rate_limit',
    'upstream',
    'network',
    'cancelled',
    'storage',
    'internal',
]);

const VALID_RECOVERY_ACTIONS: ReadonlySet<RecoveryAction> = new Set<RecoveryAction>([
    'none',
    'retry',
    'edit_and_retry',
    'refresh_state',
    'switch_model',
    'configure_model',
    'reauthenticate',
    'reconnect_host',
    'check_network',
    'wait_and_retry',
    'cancel_active_turn',
]);

function parseCanonicalErrorObject(candidate: unknown, status?: number): CanonicalError | undefined {
    if (!candidate || typeof candidate !== 'object' || Array.isArray(candidate)) return undefined;
    const record = candidate as Record<string, unknown>;

    const category = record.category;
    if (typeof category !== 'string' || !VALID_ERROR_CATEGORIES.has(category as ErrorCategory)) {
        return undefined;
    }

    const code = typeof record.code === 'string' ? record.code.trim() : '';
    const userMessage = typeof record.user_message === 'string' ? record.user_message.trim() : '';
    if (!code || !userMessage) return undefined;

    let schemaVersion = 1;
    if (record.schema_version !== undefined) {
        if (
            typeof record.schema_version !== 'number' ||
            !Number.isInteger(record.schema_version) ||
            record.schema_version < 1
        ) {
            return undefined;
        }
        schemaVersion = record.schema_version;
    }

    const retryable = typeof record.retryable === 'boolean' ? record.retryable : false;
    const recoveryAction: RecoveryAction =
        typeof record.recovery_action === 'string' &&
        VALID_RECOVERY_ACTIONS.has(record.recovery_action as RecoveryAction)
            ? (record.recovery_action as RecoveryAction)
            : 'none';

    const parsed: CanonicalError = {
        schema_version: schemaVersion,
        code,
        category: category as ErrorCategory,
        retryable,
        recovery_action: recoveryAction,
        user_message: userMessage,
    };

    if (typeof record.debug_detail === 'string' && record.debug_detail.length > 0) {
        parsed.debug_detail = record.debug_detail;
    }
    if (
        typeof record.retry_after_ms === 'number' &&
        Number.isFinite(record.retry_after_ms) &&
        record.retry_after_ms >= 0
    ) {
        parsed.retry_after_ms = Math.round(record.retry_after_ms);
    }
    if (
        typeof record.http_status === 'number' &&
        Number.isInteger(record.http_status) &&
        record.http_status >= 100 &&
        record.http_status <= 599
    ) {
        parsed.http_status = record.http_status;
    } else if (
        typeof status === 'number' &&
        Number.isInteger(status) &&
        status >= 100 &&
        status <= 599
    ) {
        parsed.http_status = status;
    }
    if (typeof record.request_id === 'string' && record.request_id.trim().length > 0) {
        parsed.request_id = record.request_id.trim();
    }
    if (record.metadata && typeof record.metadata === 'object' && !Array.isArray(record.metadata)) {
        parsed.metadata = record.metadata as Record<string, unknown>;
    }

    return parsed;
}

export function parseCanonicalError(value: unknown, status?: number): CanonicalError | undefined {
    if (!value || typeof value !== 'object' || Array.isArray(value)) return undefined;
    const record = value as Record<string, unknown>;

    if ('error_detail' in record && record.error_detail !== undefined && record.error_detail !== null) {
        const fromDetail = parseCanonicalErrorObject(record.error_detail, status);
        if (fromDetail) return fromDetail;
    }

    if (record.error && typeof record.error === 'object' && !Array.isArray(record.error)) {
        const errRecord = record.error as Record<string, unknown>;
        if ('schema_version' in errRecord && 'category' in errRecord) {
            const fromError = parseCanonicalErrorObject(errRecord, status);
            if (fromError) return fromError;
        }
    }

    return parseCanonicalErrorObject(record, status);
}

export class ApiError extends Error {
    status: number;
    code?: string;
    readonly canonical?: CanonicalError;
    constructor(status: number, message: string, code?: string, canonical?: CanonicalError) {
        const resolvedMessage = canonical?.user_message?.trim() || message;
        super(resolvedMessage);
        this.status = status;
        this.code = code ?? canonical?.code;
        this.canonical = canonical;
    }
}

export function csrfToken(cookie: string): string | undefined {
    const item = cookie.split(';').map(value => value.trim()).find(value => value.startsWith('nola_web_csrf='));
    return item?.slice('nola_web_csrf='.length);
}

const SHORT_TTL_CACHE_MS = 3000;
const HOT_GET_CACHE_PATHS: ReadonlySet<string> = new Set([
    '/api/local-models',
    '/api/model-profiles',
    '/api/execution-backends/usage',
    '/api/agent/settings',
    '/api/chat/conversations?header_only=true',
]);

interface CachedGetEntry {
    value: unknown;
    expiresAt: number;
}

const inFlightGets = new Map<string, Promise<unknown>>();
const shortTtlGetCache = new Map<string, CachedGetEntry>();
let cacheGeneration = 0;

export function clearApiCache(): void {
    cacheGeneration++;
    shortTtlGetCache.clear();
    inFlightGets.clear();
}

function isMutatingMethod(method?: string): boolean {
    if (!method) return false;
    const upper = method.toUpperCase();
    return upper === 'POST' || upper === 'PUT' || upper === 'PATCH' || upper === 'DELETE';
}

function clonePayload<T>(value: T): T {
    try {
        return structuredClone(value);
    } catch {
        return value;
    }
}

function raceWithSignal<T>(promise: Promise<T>, signal?: AbortSignal | null): Promise<T> {
    if (!signal) return promise;
    if (signal.aborted) {
        return Promise.reject(
            signal.reason instanceof Error
                ? signal.reason
                : new DOMException('The operation was aborted.', 'AbortError'),
        );
    }
    return new Promise<T>((resolve, reject) => {
        const onAbort = () => {
            reject(
                signal.reason instanceof Error
                    ? signal.reason
                    : new DOMException('The operation was aborted.', 'AbortError'),
            );
        };
        signal.addEventListener('abort', onAbort, { once: true });
        promise.then(
            value => {
                signal.removeEventListener('abort', onAbort);
                resolve(value);
            },
            error => {
                signal.removeEventListener('abort', onAbort);
                reject(error);
            },
        );
    });
}

/** Shared same-origin boundary for both JSON requests and streaming responses. */
export async function apiResponse(path: string, options: RequestInit = {}): Promise<Response> {
    // Credentials and CSRF tokens never leave the same-origin API boundary.
    if (!path.startsWith('/api/') || path.includes('\\')) throw new Error('Invalid API path');
    if (isMutatingMethod(options.method)) {
        clearApiCache();
    }
    const headers = new Headers(options.headers);
    if (!headers.has('Accept-Language')) headers.set('Accept-Language', get(locale));
    if (typeof options.body === 'string' && !headers.has('Content-Type')) headers.set('Content-Type', 'application/json');
    const token = csrfToken(document.cookie);
    if (token && options.method && !['GET', 'HEAD'].includes(options.method.toUpperCase())) headers.set('X-Nola-CSRF', token);
    return fetch(path, { ...options, headers, credentials: 'same-origin' });
}

export function extractErrorText(value: unknown, fallback = t(get(locale), 'shell.error.unknown')): string {
    if (typeof value === 'string') {
        const trimmed = value.trim();
        return trimmed || fallback;
    }
    const canonical = parseCanonicalError(value);
    if (canonical) {
        return canonical.user_message;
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

export function apiErrorFromPayload(status: number, value: unknown): ApiError {
    const record = value && typeof value === 'object' ? (value as Record<string, unknown>) : {};
    const canonical = parseCanonicalError(record, status);
    const errObj = record.error && typeof record.error === 'object' ? (record.error as Record<string, unknown>) : undefined;
    const explicitMessage = typeof record.message === 'string' && record.message.trim() ? record.message.trim() : undefined;
    const message =
        canonical?.user_message ||
        explicitMessage ||
        extractErrorText(record.error ?? record.detail ?? record.message ?? record, `HTTP ${status}`);
    const code =
        canonical?.code ??
        (typeof record.code === 'string'
            ? record.code
            : typeof record.errorCode === 'string'
              ? record.errorCode
              : typeof errObj?.code === 'string'
                ? errObj.code
                : typeof record.error === 'string' && record.error.trim()
                  ? record.error.trim()
                  : undefined);
    return new ApiError(status, message, code, canonical);
}

function sanitizeUserErrorString(raw: string): string | undefined {
    const trimmed = raw.trim();
    if (!trimmed) return undefined;

    if (
        (trimmed.startsWith('{') && trimmed.endsWith('}')) ||
        (trimmed.startsWith('[') && trimmed.endsWith(']'))
    ) {
        try {
            const parsed: unknown = JSON.parse(trimmed);
            const canonical = parseCanonicalError(parsed);
            if (canonical) return canonical.user_message;
            if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
                const rec = parsed as Record<string, unknown>;
                for (const candidate of [rec.user_message, rec.message, rec.detail, rec.error]) {
                    if (typeof candidate === 'string') {
                        const clean = sanitizeUserErrorString(candidate);
                        if (clean) return clean;
                    }
                }
            }
            return undefined;
        } catch {
            // Not valid JSON; continue to stack-trace stripping.
        }
    }

    const stackFrameIndex = trimmed.search(/\r?\n\s+at\s+/);
    const withoutStack = stackFrameIndex >= 0 ? trimmed.slice(0, stackFrameIndex).trim() : trimmed;
    if (!withoutStack || /^at\s+\S+\s*\(/.test(withoutStack)) {
        return undefined;
    }
    return withoutStack;
}

export function formatUserError(cause: unknown, fallback = t(get(locale), 'shell.error.requestFailed')): string {
    if (cause instanceof ApiError) {
        if (cause.canonical?.user_message?.trim()) {
            return cause.canonical.user_message.trim();
        }
        return sanitizeUserErrorString(cause.message) ?? fallback;
    }
    if (cause instanceof Error) {
        const maybeCanonical = parseCanonicalError((cause as { canonical?: unknown }).canonical);
        if (maybeCanonical) {
            return maybeCanonical.user_message;
        }
        return sanitizeUserErrorString(cause.message) ?? fallback;
    }
    if (typeof cause === 'string') {
        return sanitizeUserErrorString(cause) ?? fallback;
    }
    if (cause && typeof cause === 'object') {
        const canonical = parseCanonicalError(cause);
        if (canonical) {
            return canonical.user_message;
        }
        const record = cause as Record<string, unknown>;
        for (const candidate of [record.user_message, record.message, record.detail, record.error]) {
            if (typeof candidate === 'string') {
                const clean = sanitizeUserErrorString(candidate);
                if (clean) return clean;
            } else if (candidate && typeof candidate === 'object') {
                const nested = formatUserError(candidate, '');
                if (nested) return nested;
            }
        }
    }
    return fallback;
}

export async function api<T>(path: string, options: RequestInit = {}): Promise<T> {
    const method = (options.method ?? 'GET').toUpperCase();
    const isGet = method === 'GET';
    const bypassCache = options.cache === 'no-store';
    const hasCustomHeaders = options.headers !== undefined;

    if (isGet && !bypassCache && !hasCustomHeaders) {
        if (options.signal?.aborted) {
            throw options.signal.reason instanceof Error
                ? options.signal.reason
                : new DOMException('The operation was aborted.', 'AbortError');
        }
        const cacheKey = `${get(locale)}:${path}`;
        const isHotEndpoint = HOT_GET_CACHE_PATHS.has(path);

        if (isHotEndpoint) {
            const cached = shortTtlGetCache.get(cacheKey);
            if (cached && cached.expiresAt > Date.now()) {
                return clonePayload(cached.value as T);
            }
            if (cached) {
                shortTtlGetCache.delete(cacheKey);
            }
        }

        const existing = inFlightGets.get(cacheKey);
        if (existing) {
            const shared = await raceWithSignal(existing as Promise<T>, options.signal);
            return clonePayload(shared);
        }

        const startGeneration = cacheGeneration;
        const { signal: callerSignal, ...sharedOptions } = options;
        const requestPromise = (async () => {
            const response = await apiResponse(path, sharedOptions);
            const value = await response.json().catch(() => ({} as Record<string, unknown>));
            if (!response.ok) {
                throw apiErrorFromPayload(response.status, value);
            }
            if (isHotEndpoint && startGeneration === cacheGeneration) {
                shortTtlGetCache.set(cacheKey, {
                    value,
                    expiresAt: Date.now() + SHORT_TTL_CACHE_MS,
                });
            }
            return value as T;
        })().finally(() => {
            if (inFlightGets.get(cacheKey) === requestPromise) {
                inFlightGets.delete(cacheKey);
            }
        });

        inFlightGets.set(cacheKey, requestPromise);
        const result = await raceWithSignal(requestPromise, callerSignal);
        return clonePayload(result);
    }

    if (isGet && bypassCache) {
        shortTtlGetCache.delete(`${get(locale)}:${path}`);
    }

    const response = await apiResponse(path, options);
    const value = await response.json().catch(() => ({} as Record<string, unknown>));
    if (!response.ok) {
        throw apiErrorFromPayload(response.status, value);
    }
    return value as T;
}

export function isAbortError(cause: unknown): boolean {
    return (cause instanceof DOMException || cause instanceof Error) && cause.name === 'AbortError';
}

export function errorMessage(error: unknown): string {
    const canonical = parseCanonicalError(error);
    if (canonical) return canonical.user_message;
    return error instanceof Error ? error.message : String(error);
}

export type LocalEngineApiClient = <T>(path: string, options?: RequestInit) => Promise<T>;

export async function fetchLocalEngineStatus(
    engine: LocalEngine,
    options: { signal?: AbortSignal; client?: LocalEngineApiClient } = {},
): Promise<{ engineStatus?: EngineStatus }> {
    const request = options.client ?? api;
    const payload = await request<{ engineStatus?: unknown; engine_status?: unknown }>(
        '/api/local-models/engine-status?engine=' + encodeURIComponent(engine),
        { signal: options.signal },
    );
    const engineStatus = normalizeEngineStatus(payload?.engineStatus ?? payload?.engine_status);
    return { engineStatus };
}

export async function setupLocalEngine(
    engine: LocalEngine,
    options: { optInInstall?: boolean; variant?: string; client?: LocalEngineApiClient } = {},
): Promise<{ engineStatus?: EngineStatus }> {
    const request = options.client ?? api;
    const body: Record<string, unknown> = {
        engine,
        opt_in_install: options.optInInstall ?? true,
    };
    const trimmedVariant = options.variant?.trim();
    if (trimmedVariant) {
        body.variant = trimmedVariant;
    }
    const payload = await request<{ engineStatus?: unknown; engine_status?: unknown }>(
        '/api/local-models/setup-engine',
        {
            method: 'POST',
            body: JSON.stringify(body),
        },
    );
    const engineStatus = normalizeEngineStatus(payload?.engineStatus ?? payload?.engine_status);
    return { engineStatus };
}

export async function removeLocalEngineRuntime(
    engine: LocalEngine,
    options: { client?: LocalEngineApiClient } = {},
): Promise<{ engineStatus?: EngineStatus }> {
    const request = options.client ?? api;
    const payload = await request<{ engineStatus?: unknown; engine_status?: unknown }>(
        '/api/local-models/engine-runtime?engine=' + encodeURIComponent(engine),
        { method: 'DELETE' },
    );
    const engineStatus = normalizeEngineStatus(payload?.engineStatus ?? payload?.engine_status);
    return { engineStatus };
}
