import { get, readonly, writable } from 'svelte/store';
import { locale, t } from './i18n.ts';
import { normalizeEngineStatus, type EngineStatus, type LocalEngine } from './modelAcquisition.ts';
import { isRelayTransportActive, relayApiResponse, relayTransportRevision, RelayUnavailableError } from './relayTransport.ts';
import { conversationUrl } from './chatConversations.ts';

export type ErrorCategory =
    | 'validation' | 'auth' | 'not_found' | 'conflict' | 'rate_limit'
    | 'upstream' | 'network' | 'cancelled' | 'storage' | 'internal';

export type RecoveryAction =
    | 'none' | 'retry' | 'edit_and_retry' | 'compact_and_retry' | 'refresh_state' | 'switch_model'
    | 'configure_model' | 'reauthenticate' | 'reconnect_host' | 'check_network'
    | 'wait_and_retry' | 'cancel_active_turn';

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

const VALID_ERROR_CATEGORIES = new Set<ErrorCategory>([
    'validation', 'auth', 'not_found', 'conflict', 'rate_limit',
    'upstream', 'network', 'cancelled', 'storage', 'internal',
]);

const VALID_RECOVERY_ACTIONS = new Set<RecoveryAction>([
    'none', 'retry', 'edit_and_retry', 'compact_and_retry', 'refresh_state', 'switch_model',
    'configure_model', 'reauthenticate', 'reconnect_host', 'check_network',
    'wait_and_retry', 'cancel_active_turn',
]);

const isPlainObject = (v: unknown): v is Record<string, unknown> =>
    Boolean(v) && typeof v === 'object' && !Array.isArray(v);

const nonEmptyStr = (v: unknown): string | undefined =>
    typeof v === 'string' && v.trim() ? v.trim() : undefined;

const isHttpStatus = (v: unknown): v is number =>
    typeof v === 'number' && Number.isInteger(v) && v >= 100 && v <= 599;

function parseCanonicalErrorObject(candidate: unknown, status?: number): CanonicalError | undefined {
    if (!isPlainObject(candidate)) return undefined;
    const category = candidate.category;
    if (typeof category !== 'string' || !VALID_ERROR_CATEGORIES.has(category as ErrorCategory)) return undefined;
    const code = nonEmptyStr(candidate.code);
    const userMessage = nonEmptyStr(candidate.user_message);
    if (!code || !userMessage) return undefined;

    let schemaVersion = 1;
    if (candidate.schema_version !== undefined) {
        if (typeof candidate.schema_version !== 'number' || !Number.isInteger(candidate.schema_version) || candidate.schema_version < 1) {
            return undefined;
        }
        schemaVersion = candidate.schema_version;
    }

    const recoveryAction: RecoveryAction =
        typeof candidate.recovery_action === 'string' && VALID_RECOVERY_ACTIONS.has(candidate.recovery_action as RecoveryAction)
            ? (candidate.recovery_action as RecoveryAction)
            : 'none';

    const parsed: CanonicalError = {
        schema_version: schemaVersion,
        code,
        category: category as ErrorCategory,
        retryable: typeof candidate.retryable === 'boolean' ? candidate.retryable : false,
        recovery_action: recoveryAction,
        user_message: userMessage,
    };
    if (typeof candidate.debug_detail === 'string' && candidate.debug_detail.length > 0) parsed.debug_detail = candidate.debug_detail;
    if (typeof candidate.retry_after_ms === 'number' && Number.isFinite(candidate.retry_after_ms) && candidate.retry_after_ms >= 0) {
        parsed.retry_after_ms = Math.round(candidate.retry_after_ms);
    }
    if (isHttpStatus(candidate.http_status)) parsed.http_status = candidate.http_status;
    else if (isHttpStatus(status)) parsed.http_status = status;
    const reqId = nonEmptyStr(candidate.request_id);
    if (reqId) parsed.request_id = reqId;
    if (isPlainObject(candidate.metadata)) parsed.metadata = candidate.metadata;
    return parsed;
}

export function parseCanonicalError(value: unknown, status?: number): CanonicalError | undefined {
    if (!isPlainObject(value)) return undefined;
    if (value.error_detail != null) {
        const fromDetail = parseCanonicalErrorObject(value.error_detail, status);
        if (fromDetail) return fromDetail;
    }
    if (isPlainObject(value.error) && 'schema_version' in value.error && 'category' in value.error) {
        const fromError = parseCanonicalErrorObject(value.error, status);
        if (fromError) return fromError;
    }
    return parseCanonicalErrorObject(value, status);
}

export class ApiError extends Error {
    status: number;
    code?: string;
    readonly canonical?: CanonicalError;
    constructor(status: number, message: string, code?: string, canonical?: CanonicalError) {
        super(canonical?.user_message?.trim() || message);
        this.status = status;
        this.code = code ?? canonical?.code;
        this.canonical = canonical;
    }
}

export function csrfToken(cookie: string): string | undefined {
    const item = cookie.split(';').map(v => v.trim()).find(v => v.startsWith('nola_web_csrf='));
    return item?.slice('nola_web_csrf='.length);
}

const SHORT_TTL_CACHE_MS = 12000;
const HOT_GET_CACHE_PATHS: ReadonlySet<string> = new Set([
    '/api/local-models', '/api/local-models/hardware', '/api/local-models/recommend',
    '/api/model-profiles', '/api/execution-backends/usage', '/api/agent/settings',
    '/api/chat/conversations?header_only=true', '/api/skills', '/api/mcp', '/api/agent-rooms',
    '/api/automations', '/api/data-sources', '/api/plugins/pages', '/api/notifications', '/api/security/policy',
]);

interface InFlightGetEntry {
    promise: Promise<unknown>;
    controller: AbortController;
    waiters: number;
    shared: boolean;
}
const inFlightGets = new Map<string, InFlightGetEntry>();
const shortTtlGetCache = new Map<string, { value: unknown; expiresAt: number }>();
let cacheGeneration = 0;

/** Forgets what was read, and every read on its way, because it may have begun before a change.
 * A running reply changes only conversations, so the catalogs can stay. */
export function clearApiCache(keepCatalogs = false): void {
    cacheGeneration++;
    inFlightGets.clear();
    for (const key of [...shortTtlGetCache.keys()]) {
        if (!keepCatalogs || key.includes('/api/chat/conversations')) shortTtlGetCache.delete(key);
    }
}

const isMutatingMethod = (method?: string): boolean =>
    Boolean(method && ['POST', 'PUT', 'PATCH', 'DELETE'].includes(method.toUpperCase()));

const clonePayload = <T>(value: T): T => {
    try { return structuredClone(value); } catch { return value; }
};

const abortErrorFor = (signal: AbortSignal): Error | DOMException =>
    signal.reason instanceof Error ? signal.reason : new DOMException('The operation was aborted.', 'AbortError');

function raceWithSignal<T>(promise: Promise<T>, signal?: AbortSignal | null): Promise<T> {
    if (!signal) return promise;
    if (signal.aborted) return Promise.reject(abortErrorFor(signal));
    return new Promise<T>((resolve, reject) => {
        const onAbort = () => reject(abortErrorFor(signal));
        signal.addEventListener('abort', onAbort, { once: true });
        promise.then(
            value => { signal.removeEventListener('abort', onAbort); resolve(value); },
            error => { signal.removeEventListener('abort', onAbort); reject(error); },
        );
    });
}

// A rejected transport is different from a reachable Host rejecting an
// operation (permissions, model errors or a conflict). Only a fresh read
// can clear an outage. An older in-flight response cannot win this race.
const disconnected = writable(false);
/** The last request did not reach the host. Nothing may be sent until one does. */
export const hostDisconnected = readonly(disconnected);
const offline = writable(false);
/** The link stays down. This is what a person sees, so one lost request never makes the page flicker. */
export const hostOffline = readonly(offline);
let retryTimer: ReturnType<typeof setTimeout> | undefined;
let offlineTimer: ReturnType<typeof setTimeout> | undefined;
disconnected.subscribe(lost => {
    clearTimeout(retryTimer);
    clearTimeout(offlineTimer);
    if (!lost) { offline.set(false); return; }
    retryTimer = setTimeout(() => void apiResponse('/api/verify/nodes', { cache: 'no-store' }).catch(() => {}), 300);
    offlineTimer = setTimeout(() => offline.set(true), 900);
});
let nextProbe = 0;
let lastResult = 0;
export class HostTransportError extends Error {
    constructor() {
        super(t(get(locale), 'settings.connections.host.offline'));
        this.name = 'HostTransportError';
    }
}

// A single chat surface owns a lease in this tab. Never store its key in
// preferences, URLs, GET cache keys or global request defaults.
export interface ChatHandoffScope {
    id: string;
    transport: number;
    key?: string;
    blocked: boolean;
    conflict: (expired: boolean) => void;
}
let handoffScope: ChatHandoffScope | undefined;
export function registerChatHandoff(scope: ChatHandoffScope) {
    handoffScope = scope;
    return () => { if (handoffScope === scope) handoffScope = undefined; };
}

function matchingHandoff(path: string, body?: BodyInit | null) {
    const scope = handoffScope;
    if (!scope) return;
    const base = conversationUrl(scope.id);
    if (path === base || path.startsWith(base + '?') || path.startsWith(base + '/')) return scope;
    if (path === '/api/chat/slash-commands/execute' && typeof body === 'string') {
        try { if (JSON.parse(body)?.conversation_id === scope.id) return scope; } catch { /* unrelated request */ }
    }
}

/** Shared same-origin boundary for both JSON requests and streaming responses. */
export async function apiResponse(path: string, options: RequestInit = {}): Promise<Response> {
    if (!path.startsWith('/api/') || path.includes('\\')) throw new Error('Invalid API path');
    // Interactive terminal frames aren't cached. Typing or resizing must not
    // discard unrelated in-flight catalog, model and MCP reads.
    const headers = new Headers(options.headers);
    const scope = matchingHandoff(path, options.body);
    const handoff = path.endsWith('/handoff');
    if (scope && !handoff) {
        const prior = headers.get('X-Nola-Handoff-Key');
        if (scope.transport !== relayTransportRevision() || (prior && prior !== scope.key)
            || (scope.blocked && isMutatingMethod(options.method))) {
            throw new ApiError(409, t(get(locale), 'chatConversations.locked'), 'conversation_locked');
        }
        if (scope.key) headers.set('X-Nola-Handoff-Key', scope.key);
    }
    if (headers.has('X-Nola-Handoff-Key')) options = { ...options, redirect: 'error', cache: 'no-store' };
    if (options.method === 'PATCH' && headers.get('Prefer') === 'return=minimal'
        && /^\/api\/chat\/conversations\/[^/]+\/runtime-state$/.test(path)) {
        // An autosave changes only this conversation. Drop stale in-flight reads
        // without evicting MCP, provider, skill and model catalogs on each edit.
        const owner = path.slice(0, path.lastIndexOf('/') + 1);
        for (const key of inFlightGets.keys()) {
            if (key.includes(owner)) inFlightGets.delete(key);
        }
    } else if (!handoff && isMutatingMethod(options.method)
        && !/^\/api\/chat\/conversations\/[^/]+\/external-terminal\/(input|resize|takeover|stop)$/.test(path)) {
        clearApiCache();
    }
    if (!headers.has('Accept-Language')) headers.set('Accept-Language', get(locale));
    if (typeof options.body === 'string' && !headers.has('Content-Type')) headers.set('Content-Type', 'application/json');
    const token = csrfToken(document.cookie);
    if (token && options.method && !['GET', 'HEAD'].includes(options.method.toUpperCase())) headers.set('X-Nola-CSRF', token);
    const relay = isRelayTransportActive();
    const transport = relayTransportRevision();
    const monitor = path.startsWith('/api/chat/') || path === '/api/verify/nodes';
    const sequence = monitor ? ++nextProbe : 0;
    const current = () => sequence > lastResult && transport === relayTransportRevision() && !options.signal?.aborted;
    try {
        const response = await (relay
            ? relayApiResponse(path, { ...options, headers })
            : fetch(path, { ...options, headers, credentials: 'same-origin' }));
        if (scope && !handoff && response.status === 409 && !options.signal?.aborted) {
            const body = await response.clone().json().catch(() => null);
            const code = apiErrorFromPayload(409, body).code;
            // A new grant can arrive while decoding an older conflict, even
            // when the conversation and the transport have not changed.
            if (scope === handoffScope && transport === relayTransportRevision() && !options.signal?.aborted
                && (headers.get('X-Nola-Handoff-Key') ?? undefined) === scope.key
                && (code === 'conversation_locked' || code === 'handoff_expired')) scope.conflict(code === 'handoff_expired');
        }
        if (current() && (options.method ?? 'GET').toUpperCase() === 'GET'
            && (response.ok || response.status === 401 || response.status === 403)) {
            lastResult = sequence;
            disconnected.set(false);
        }
        return response;
    } catch (cause) {
        const linkFailed = relay ? cause instanceof RelayUnavailableError : cause instanceof TypeError;
        if (!monitor || options.signal?.aborted || isAbortError(cause) || !linkFailed) throw cause;
        if (current()) {
            lastResult = sequence;
            disconnected.set(true);
        }
        throw new HostTransportError();
    }
}

export function extractErrorText(value: unknown, fallback = t(get(locale), 'shell.error.unknown')): string {
    if (typeof value === 'string') return value.trim() || fallback;
    const canonical = parseCanonicalError(value);
    if (canonical) return canonical.user_message;
    if (value && typeof value === 'object') {
        const rec = value as Record<string, unknown>;
        for (const candidate of [rec.message, rec.error, rec.detail]) {
            const str = nonEmptyStr(candidate);
            if (str) return str;
            if (candidate && typeof candidate === 'object') {
                const nested = extractErrorText(candidate, '');
                if (nested) return nested;
            }
        }
        try {
            const serialized = JSON.stringify(value);
            if (serialized && serialized !== '{}') return serialized;
        } catch { /* fall through */ }
    }
    if (typeof value === 'number' || typeof value === 'boolean') return String(value);
    return fallback;
}

export function apiErrorFromPayload(status: number, value: unknown): ApiError {
    const rec = value && typeof value === 'object' ? (value as Record<string, unknown>) : {};
    const canonical = parseCanonicalError(rec, status);
    const errObj = rec.error && typeof rec.error === 'object' ? (rec.error as Record<string, unknown>) : undefined;
    const message =
        canonical?.user_message ||
        nonEmptyStr(rec.message) ||
        extractErrorText(rec.error ?? rec.detail ?? rec.message ?? rec, `HTTP ${status}`);
    const code =
        canonical?.code ??
        (typeof rec.code === 'string' ? rec.code
            : typeof rec.errorCode === 'string' ? rec.errorCode
                : typeof errObj?.code === 'string' ? errObj.code
                    : nonEmptyStr(rec.error));
    return new ApiError(status, message, code, canonical);
}

function sanitizeUserErrorString(raw: string): string | undefined {
    const trimmed = raw.trim();
    if (!trimmed) return undefined;
    if ((trimmed.startsWith('{') && trimmed.endsWith('}')) || (trimmed.startsWith('[') && trimmed.endsWith(']'))) {
        try {
            const parsed: unknown = JSON.parse(trimmed);
            const canonical = parseCanonicalError(parsed);
            if (canonical) return canonical.user_message;
            if (isPlainObject(parsed)) {
                for (const candidate of [parsed.user_message, parsed.message, parsed.detail, parsed.error]) {
                    if (typeof candidate === 'string') {
                        const clean = sanitizeUserErrorString(candidate);
                        if (clean) return clean;
                    }
                }
            }
            return undefined;
        } catch { /* continue to stack-trace stripping */ }
    }
    const stackIdx = trimmed.search(/\r?\n\s+at\s+/);
    const withoutStack = stackIdx >= 0 ? trimmed.slice(0, stackIdx).trim() : trimmed;
    return !withoutStack || /^at\s+\S+\s*\(/.test(withoutStack) ? undefined : withoutStack;
}

export function formatUserError(cause: unknown, fallback = t(get(locale), 'shell.error.requestFailed')): string {
    if (cause instanceof ApiError) {
        return cause.canonical?.user_message?.trim() || sanitizeUserErrorString(cause.message) || fallback;
    }
    if (cause instanceof Error) {
        const maybeCanonical = parseCanonicalError((cause as { canonical?: unknown }).canonical);
        return maybeCanonical?.user_message ?? (sanitizeUserErrorString(cause.message) || fallback);
    }
    if (typeof cause === 'string') return sanitizeUserErrorString(cause) ?? fallback;
    if (cause && typeof cause === 'object') {
        const canonical = parseCanonicalError(cause);
        if (canonical) return canonical.user_message;
        const rec = cause as Record<string, unknown>;
        for (const candidate of [rec.user_message, rec.message, rec.detail, rec.error]) {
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

async function fetchJson<T>(path: string, options: RequestInit): Promise<T> {
    const response = await apiResponse(path, options);
    if (response.status === 204) return {} as T;
    let value: unknown;
    try {
        value = await response.json();
    } catch (cause) {
        // A body cut short by a cancelled or dropped request is a failed read.
        // Treating it as `{}` would also put that empty answer in the GET cache.
        if (options.signal?.aborted || isAbortError(cause)) throw cause;
        if (response.ok && !(cause instanceof SyntaxError)) throw new HostTransportError();
        value = {};
    }
    if (!response.ok) throw apiErrorFromPayload(response.status, value);
    return value as T;
}

export async function api<T>(path: string, options: RequestInit = {}): Promise<T> {
    const isGet = (options.method ?? 'GET').toUpperCase() === 'GET';
    const bypassCache = options.cache === 'no-store' || Boolean(matchingHandoff(path)?.key);
    const cacheKey = `${get(locale)}:${path}`;

    if (isGet && !bypassCache && options.headers === undefined) {
        if (options.signal?.aborted) throw abortErrorFor(options.signal);
        const isHotEndpoint = HOT_GET_CACHE_PATHS.has(path);
        if (isHotEndpoint) {
            const cached = shortTtlGetCache.get(cacheKey);
            if (cached && cached.expiresAt > Date.now()) return clonePayload(cached.value as T);
            if (cached) shortTtlGetCache.delete(cacheKey);
        }
        const existing = inFlightGets.get(cacheKey);
        if (existing) {
            existing.waiters += 1;
            existing.shared = true;
            const release = () => {
                existing.waiters = Math.max(0, existing.waiters - 1);
                if (existing.waiters === 0) {
                    if (inFlightGets.get(cacheKey) === existing) inFlightGets.delete(cacheKey);
                    existing.controller.abort();
                }
            };
            const onCallerAbort = () => release();
            options.signal?.addEventListener('abort', onCallerAbort, { once: true });
            try {
                const value = await raceWithSignal(existing.promise as Promise<T>, options.signal);
                return clonePayload(value);
            } finally {
                options.signal?.removeEventListener('abort', onCallerAbort);
                if (!options.signal?.aborted) existing.waiters = Math.max(0, existing.waiters - 1);
            }
        }

        const startGeneration = cacheGeneration;
        const { signal: callerSignal, ...sharedOptions } = options;
        const sharedController = new AbortController();
        const entry: InFlightGetEntry = {
            promise: Promise.resolve(),
            controller: sharedController,
            waiters: 1,
            shared: false,
        };
        const requestPromise = fetchJson<T>(path, { ...sharedOptions, signal: sharedController.signal })
            .then(value => {
                if (isHotEndpoint && startGeneration === cacheGeneration) {
                    shortTtlGetCache.set(cacheKey, { value, expiresAt: Date.now() + SHORT_TTL_CACHE_MS });
                }
                return value;
            })
            .finally(() => {
                if (inFlightGets.get(cacheKey) === entry) inFlightGets.delete(cacheKey);
            });
        entry.promise = requestPromise;
        inFlightGets.set(cacheKey, entry);
        const onCallerAbort = () => {
            entry.waiters = Math.max(0, entry.waiters - 1);
            if (entry.waiters === 0) {
                if (inFlightGets.get(cacheKey) === entry) inFlightGets.delete(cacheKey);
                sharedController.abort();
            }
        };
        callerSignal?.addEventListener('abort', onCallerAbort, { once: true });
        try {
            const value = await raceWithSignal(requestPromise, callerSignal);
            return (isHotEndpoint || entry.shared) ? clonePayload(value) : value;
        } finally {
            callerSignal?.removeEventListener('abort', onCallerAbort);
            if (!callerSignal?.aborted) entry.waiters = Math.max(0, entry.waiters - 1);
        }
    }

    if (isGet && bypassCache) shortTtlGetCache.delete(cacheKey);
    return fetchJson<T>(path, options);
}

export function isAbortError(cause: unknown): boolean {
    return (cause instanceof DOMException || cause instanceof Error) && cause.name === 'AbortError';
}

export function conversationActionError(cause: unknown, fallback: string): string {
    if (!(cause instanceof ApiError)) return errorMessage(cause);
    const lang = get(locale);
    switch (cause.code) {
        case 'conversation_locked': return t(lang, 'chatConversations.locked');
        case 'handoff_expired': return t(lang, 'chatConversations.lost');
        case 'conversation_busy': return t(lang, 'chatConversations.busy');
        case 'side_question_busy':
        case 'side_question_unavailable':
        case 'side_question_failed':
        case 'invalid_argument':
            // Core localizes model selection, prompt limits and connection errors.
            if (cause.message && cause.message !== cause.code) return errorMessage(cause);
    }
    return cause.canonical ? errorMessage(cause) : fallback;
}

export function errorMessage(error: unknown): string {
    // Only translate the browser's opaque fetch errors. Keep server diagnostics,
    // aborts and unrelated TypeErrors intact for recovery and troubleshooting.
    if (error instanceof TypeError && /^(?:Failed to fetch|Load failed|NetworkError when attempting to fetch resource\.?)$/i.test(error.message)) {
        return t(get(locale), 'shell.login.error.network');
    }
    return parseCanonicalError(error)?.user_message ?? (error instanceof Error ? error.message : String(error));
}

export type LocalEngineApiClient = <T>(path: string, options?: RequestInit) => Promise<T>;

export interface LlmModelConfig {
    default_model?: { connection?: string; model?: string } | null;
    default_image_model?: string | null;
    defaultImageModel?: string | null;
    default_video_model?: string | null;
    defaultVideoModel?: string | null;
    /** Slots whose saved model is gone, decided by Core. */
    missing_routing_slots?: string[];
    /** The models that can make pictures and videos, decided by Core. The first option stands for no choice. */
    media_models?: Partial<Record<'image' | 'video', { selected: string; options: { value: string; label: string }[] }>>;
    default_subagent_model?: string | null;
    defaultSubagentModel?: string | null;
    fast_model?: string | null;
    fastModel?: string | null;
    strong_model?: string | null;
    strongModel?: string | null;
    connections?: unknown[];
}

export interface ModelsConfigResponse {
    profiles?: unknown[];
    llm?: LlmModelConfig | null;
}

async function requestLocalEngineStatus(
    endpoint: string,
    engine: LocalEngine,
    options: RequestInit & { client?: LocalEngineApiClient } = {},
): Promise<{ engineStatus?: EngineStatus }> {
    const { client, ...reqInit } = options;
    const payload = await (client ?? api)<{ engineStatus?: unknown; engine_status?: unknown }>(
        `${endpoint}?engine=${encodeURIComponent(engine)}`,
        reqInit,
    );
    return { engineStatus: normalizeEngineStatus(payload?.engineStatus ?? payload?.engine_status) };
}

export const fetchLocalEngineStatus = (
    engine: LocalEngine,
    options: { signal?: AbortSignal; client?: LocalEngineApiClient } = {},
) => requestLocalEngineStatus('/api/local-models/engine-status', engine, options);

export const removeLocalEngineRuntime = (
    engine: LocalEngine,
    options: { client?: LocalEngineApiClient } = {},
) => requestLocalEngineStatus('/api/local-models/engine-runtime', engine, { method: 'DELETE', ...options });
