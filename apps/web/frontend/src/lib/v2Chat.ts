import { MAX_PDF_ATTACHMENT_PAGES } from './documentLimits';
import { reasoningOptions, type ReasoningConfiguration } from './modelProfiles';
import {
    api,
    ApiError,
    apiErrorFromPayload,
    apiResponse,
    extractErrorText,
    parseCanonicalError,
    type CanonicalError,
} from './api';
import {
    parseChatConversation,
    parseChatConversations,
    conversationUrl,
    type ChatConversation,
} from './chatConversations';
import type { UiInteraction, UiSnapshot, UiSubmissionOutcome } from './generativeUi';
import {
    parseReplyAttribution,
    resolveReplyAttribution,
    formatBackendDisplayName,
    type ReplyAttribution,
    type ReplyAttributionKind,
} from './replyAttribution';
import { safeExternalHttpUrl } from './safeUrl';

export {
    parseReplyAttribution,
    resolveReplyAttribution,
    formatBackendDisplayName,
    type ReplyAttribution,
    type ReplyAttributionKind,
};

export type V2PermissionProfile = 'workspace_auto' | 'cautious' | 'allow_all';
export type V2PermissionScope = 'once' | 'session' | 'always';
export type V2PermissionResolution = 'allow_once' | 'allow_session' | 'allow_always' | 'deny';
export type V2ReasoningEffort =
    | 'automatic'
    | 'none'
    | 'minimal'
    | 'low'
    | 'medium'
    | 'high'
    | 'xhigh'
    | 'max'
    | 'ultra';

type Obj = Record<string, unknown>;

const asObj = (raw: unknown): Obj | null =>
    raw && typeof raw === 'object' && !Array.isArray(raw) ? (raw as Obj) : null;

const pickStr = (o: Obj, ...keys: string[]): string | undefined => {
    for (const k of keys) if (typeof o[k] === 'string') return o[k] as string;
    return undefined;
};

const pickNonBlank = (o: Obj, ...keys: string[]): string | undefined => {
    for (const k of keys) {
        const v = o[k];
        if (typeof v === 'string' && v.trim()) return v;
    }
    return undefined;
};

const pickTrim = (o: Obj, ...keys: string[]): string | undefined => pickNonBlank(o, ...keys)?.trim();

const pickNum = (o: Obj, ...keys: string[]): number | undefined => {
    for (const k of keys) {
        const v = o[k];
        if (typeof v === 'number' && Number.isFinite(v)) return v;
    }
    return undefined;
};

const pickNonNegInt = (o: Obj, ...keys: string[]): number | undefined => {
    const v = pickNum(o, ...keys);
    return v !== undefined && v >= 0 ? Math.round(v) : undefined;
};

const pickBool = (o: Obj, ...keys: string[]): boolean | undefined => {
    for (const k of keys) if (typeof o[k] === 'boolean') return o[k] as boolean;
    return undefined;
};

const pickArr = (o: Obj, ...keys: string[]): unknown[] | undefined => {
    for (const k of keys) if (Array.isArray(o[k])) return o[k] as unknown[];
    return undefined;
};

const pickObj = (o: Obj, ...keys: string[]): Obj | undefined => {
    for (const k of keys) {
        const v = asObj(o[k]);
        if (v) return v;
    }
    return undefined;
};

const firstString = (...values: unknown[]): string | undefined =>
    values.find((v): v is string => typeof v === 'string');

const firstNum = (...values: unknown[]): number | undefined =>
    values.find((v): v is number => typeof v === 'number' && Number.isFinite(v));

const mapObjList = <T>(raw: unknown, fn: (o: Obj, idx: number) => T | null | undefined): T[] => {
    if (!Array.isArray(raw)) return [];
    const out: T[] = [];
    raw.forEach((item, idx) => {
        const o = asObj(item);
        const mapped = o ? fn(o, idx) : null;
        if (mapped != null) out.push(mapped);
    });
    return out;
};

const parseRiskLevel = (raw: unknown): 'normal' | 'high' | undefined =>
    raw === 'high' ? 'high' : raw === 'normal' ? 'normal' : undefined;

function parsePermissionPrompt(o: Obj): V2PermissionPrompt | null {
    const requestId = pickNonBlank(o, 'requestId', 'request_id', 'id');
    if (!requestId) return null;
    return {
        requestId,
        tool: String(o.tool ?? o.tool_name ?? o.name ?? 'tool'),
        reason: pickStr(o, 'reason', 'message') ?? '',
        arguments: o.arguments ?? o.args,
        riskLevel: parseRiskLevel(o.risk_level),
        allowSessionGrant: pickBool(o, 'allow_session_grant', 'allowSessionGrant'),
        targetPreview: pickNonBlank(o, 'target_preview'),
        suggestedPrefix: parseSuggestedPrefix(o.suggested_prefix ?? o.suggestedPrefix),
    };
}

function parseUserQuestion(o: Obj): V2UserQuestion | null {
    const requestId = pickNonBlank(o, 'requestId', 'request_id', 'id');
    if (!requestId) return null;
    return {
        requestId,
        question: String(o.question ?? o.prompt ?? o.text ?? ''),
        options: Array.isArray(o.options) ? o.options.map(String) : [],
    };
}

async function openCheckedResponse(url: string, init: RequestInit, allow404 = false): Promise<Response | null> {
    const response = await apiResponse(url, init);
    if (!response.ok) {
        if (allow404 && response.status === 404) return null;
        const body = await response.json().catch(() => ({} as Record<string, unknown>));
        throw apiErrorFromPayload(response.status, body);
    }
    return response;
}

const postJson = <T = unknown>(url: string, body: unknown = {}, signal?: AbortSignal) =>
    api<T>(url, { method: 'POST', body: JSON.stringify(body), signal });

const patchJson = <T = unknown>(url: string, body: unknown, signal?: AbortSignal) =>
    api<T>(url, { method: 'PATCH', body: JSON.stringify(body), signal });

async function orOn404<T>(fn: () => Promise<T>, fallback: T): Promise<T> {
    try {
        return await fn();
    } catch (cause) {
        if (cause instanceof ApiError && cause.status === 404) return fallback;
        throw cause;
    }
}

export function normalizeV2PermissionProfile(value: unknown): V2PermissionProfile {
    return value === 'allow_all' || value === 'cautious' ? value : 'workspace_auto';
}

const VALID_REASONING_EFFORTS = new Set<V2ReasoningEffort>([
    'none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max', 'ultra',
]);

export function normalizeV2ReasoningEffort(value: unknown): V2ReasoningEffort {
    return typeof value === 'string' && VALID_REASONING_EFFORTS.has(value as V2ReasoningEffort)
        ? (value as V2ReasoningEffort)
        : 'automatic';
}

export interface V2ToolCall {
    callId: string;
    name: string;
    arguments?: unknown;
    status: 'running' | 'completed' | 'failed' | 'unknown';
    summary?: string;
    startedAtMs?: number;
    finishedAtMs?: number;
}

function readOptionalMs(raw: unknown): number | undefined {
    if (typeof raw === 'number' && Number.isFinite(raw) && raw > 0) return Math.round(raw);
    return undefined;
}

function reconcileToolCall(previous: V2ToolCall | undefined, incoming: V2ToolCall): V2ToolCall {
    if (!previous) return incoming;
    // A replayed start may supply missing arguments after the terminal event.
    const terminal = previous.status === 'completed' || previous.status === 'failed';
    const keepStatus = incoming.status === 'unknown' || (incoming.status === 'running' && terminal);
    return {
        ...previous, ...incoming, status: keepStatus ? previous.status : incoming.status,
        arguments: incoming.arguments ?? previous.arguments,
        summary: incoming.summary || previous.summary,
        startedAtMs: incoming.startedAtMs ?? previous.startedAtMs,
        finishedAtMs: incoming.finishedAtMs ?? previous.finishedAtMs,
    };
}

export function mergeV2ToolCall(calls: V2ToolCall[], incoming: V2ToolCall): V2ToolCall[] {
    const index = calls.findIndex(existing => existing.callId === incoming.callId);
    if (index < 0) return [...calls, incoming];
    const updated = [...calls];
    updated[index] = reconcileToolCall(calls[index], incoming);
    return updated;
}

export function parseV2ToolCalls(raw: unknown, prefix: string): V2ToolCall[] {
    if (!Array.isArray(raw)) return [];
    const calls = new Map<string, V2ToolCall>();
    raw.forEach((item, index) => {
        if (!item || typeof item !== 'object') return;
        const state = item.status ?? item.state;
        let status: V2ToolCall['status'] = 'unknown';
        if (state === 'failed' || state === 'error' || item.ok === false || item.is_error === true) status = 'failed';
        else if (state === 'running') status = 'running';
        else if (state === 'completed' || item.ok === true || item.is_error === false) status = 'completed';
        const callId = String(item.callId ?? item.call_id ?? `${prefix}-${index}`);
        calls.set(callId, reconcileToolCall(calls.get(callId), {
            callId,
            name: String(item.name ?? 'tool'), arguments: item.arguments,
            status, summary: typeof item.summary === 'string' ? item.summary : undefined,
            startedAtMs: readOptionalMs(item.started_at_ms ?? item.startedAtMs),
            finishedAtMs: readOptionalMs(item.finished_at_ms ?? item.finishedAtMs),
        }));
    });
    return [...calls.values()];
}

export interface V2Attachment {
    id?: string;
    name: string;
    mimeType: string;
    text?: string;
    dataUrl?: string;
    url?: string;
    uri?: string;
}

const SAFE_RASTER_IMAGE_DATA_URL_RE = /^data:image\/(?:png|jpeg|jpg|gif|webp|avif);base64,/i;

function sanitizeAttachmentUrl(raw: string | undefined): string | undefined {
    if (!raw) return undefined;
    const trimmed = raw.trim();
    if (!trimmed || /[\u0000-\u0020\u007f]/.test(trimmed)) return undefined;
    if (trimmed.startsWith('/api/chat/')) {
        if (trimmed.startsWith('//') || trimmed.includes('..') || trimmed.includes('\\')) return undefined;
        return trimmed;
    }
    return safeExternalHttpUrl(trimmed) ?? undefined;
}

function sanitizeAttachmentDataUrl(raw: string | undefined): string | undefined {
    if (!raw) return undefined;
    const trimmed = raw.trim();
    if (!trimmed || /[\u0000-\u001f\u007f]/.test(trimmed)) return undefined;
    return SAFE_RASTER_IMAGE_DATA_URL_RE.test(trimmed) ? trimmed : undefined;
}

export function parseV2Attachments(raw: unknown): V2Attachment[] {
    if (!Array.isArray(raw)) return [];
    const out: V2Attachment[] = [];
    for (const item of raw) {
        const obj = asObj(item);
        if (!obj) continue;
        const mimeType = pickStr(obj, 'mimeType', 'mime_type') ?? 'application/octet-stream';
        const name = pickStr(obj, 'name', 'filename', 'title') ?? 'attachment';
        const id = pickStr(obj, 'id', 'artifact_id', 'attachment_id');
        const url = sanitizeAttachmentUrl(pickStr(obj, 'url'));
        const uri = pickStr(obj, 'uri');
        const dataUrl = sanitizeAttachmentDataUrl(pickStr(obj, 'dataUrl', 'data_url'));
        const text = typeof obj.text === 'string' ? obj.text : undefined;
        out.push({
            ...(id ? { id } : {}),
            name,
            mimeType,
            ...(text !== undefined ? { text } : {}),
            ...(dataUrl ? { dataUrl } : {}),
            ...(url ? { url } : {}),
            ...(uri ? { uri } : {}),
        });
    }
    return out;
}

export interface V2PermissionPrompt {
    requestId: string;
    tool: string;
    reason?: string;
    arguments: unknown;
    riskLevel?: 'normal' | 'high';
    allowSessionGrant?: boolean;
    targetPreview?: string;
    suggestedPrefix?: string | null;
}

function parseSuggestedPrefix(raw: unknown): string | null | undefined {
    if (typeof raw === 'string') {
        const trimmed = raw.trim();
        return trimmed ? trimmed : null;
    }
    return raw === null ? null : undefined;
}

export interface V2UserQuestion {
    requestId: string;
    question: string;
    options: string[];
}

export interface V2TokenUsage {
    input_tokens: number;
    output_tokens: number;
    cache_read_tokens: number;
    cache_write_tokens: number;
    cache_hit_rate: number;
    usage_reported?: boolean;
}

export interface V2ContextBreakdown {
    system_tokens: number;
    tools_tokens: number;
    memory_tokens: number;
    history_tokens: number;
    output_reserved_tokens: number;
    remaining_tokens: number;
    context_window_tokens: number;
    estimated?: boolean;
}

export interface V2StageTimelineEntry {
    stage: string;
    started_at_ms?: number;
    finished_at_ms?: number;
    step_count?: number;
}

export function parseV2ContextBreakdown(raw: unknown): V2ContextBreakdown | null {
    const o = asObj(raw);
    if (!o) return null;
    const contextWindow = Number(o.context_window_tokens ?? o.contextWindowTokens ?? o.context_window ?? 0);
    if (!Number.isFinite(contextWindow) || contextWindow <= 0) return null;
    const readInt = (...keys: string[]) => {
        for (const key of keys) {
            const val = Number(o[key]);
            if (Number.isFinite(val) && val >= 0) return Math.round(val);
        }
        return 0;
    };
    const system = readInt('system_tokens', 'systemTokens');
    const tools = readInt('tools_tokens', 'toolsTokens');
    const memory = readInt('memory_tokens', 'memoryTokens');
    const history = readInt('history_tokens', 'historyTokens');
    const outputReserved = readInt('output_reserved_tokens', 'outputReservedTokens');
    const explicitRemaining = pickNum(o, 'remaining_tokens', 'remainingTokens');
    return {
        system_tokens: system,
        tools_tokens: tools,
        memory_tokens: memory,
        history_tokens: history,
        output_reserved_tokens: outputReserved,
        remaining_tokens: explicitRemaining !== undefined
            ? Math.max(0, Math.round(explicitRemaining))
            : Math.max(0, Math.round(contextWindow) - system - tools - memory - history - outputReserved),
        context_window_tokens: Math.round(contextWindow),
        estimated: o.estimated === true,
    };
}

export function parseV2StageTimeline(raw: unknown): V2StageTimelineEntry[] {
    return mapObjList(raw, o => {
        const stage = pickTrim(o, 'stage');
        return stage ? {
            stage,
            started_at_ms: readOptionalMs(o.started_at_ms ?? o.startedAtMs),
            finished_at_ms: readOptionalMs(o.finished_at_ms ?? o.finishedAtMs),
            step_count: pickNonNegInt(o, 'step_count', 'stepCount'),
        } : null;
    });
}

export function emptyV2TokenUsage(): V2TokenUsage {
    return { input_tokens: 0, output_tokens: 0, cache_read_tokens: 0, cache_write_tokens: 0, cache_hit_rate: 0, usage_reported: false };
}

export function parseV2TokenUsage(raw: unknown): V2TokenUsage | null {
    const o = asObj(raw);
    if (!o) return null;
    const cache = pickObj(o, 'conversation_cache_usage');
    const input = Number(cache?.input_tokens ?? o.input_tokens ?? o.inputTokens ?? 0);
    const output = Number(o.output_tokens ?? o.outputTokens ?? 0);
    const cacheRead = Number(o.cache_read_tokens ?? o.cacheReadTokens ?? 0);
    const cacheWrite = Number(o.cache_write_tokens ?? o.cacheWriteTokens ?? 0);
    if (![input, output, cacheRead, cacheWrite].every(Number.isFinite)) return null;
    const explicitlyUnreported = o.usage_reported === false || o.usageReported === false;
    if (explicitlyUnreported && cacheRead <= 0) return null;
    const rate = pickNum(o, 'cache_hit_rate');
    const rateBps = pickNum(o, 'cache_hit_rate_bps');
    const explicitRate = rate ?? (rateBps !== undefined ? rateBps / 100 : input > 0 ? Math.min(100, (cacheRead / input) * 100) : 0);
    return {
        input_tokens: Math.max(0, Math.round(input)),
        output_tokens: Math.max(0, Math.round(output)),
        cache_read_tokens: Math.max(0, Math.round(cacheRead)),
        cache_write_tokens: Math.max(0, Math.round(cacheWrite)),
        cache_hit_rate: Math.max(0, Math.min(100, explicitRate)),
        usage_reported: (!explicitlyUnreported || cacheRead > 0) &&
            (input > 0 || output > 0 || cacheRead > 0 || cacheWrite > 0 || o.usage_reported === true || o.usageReported === true),
    };
}

export interface V2UiActionPayload {
    actionId: string;
    surfaceId: string;
    dataModel: Record<string, unknown>;
    summary: string;
}

export interface V2Expert {
    revision?: number;
    defaults?: Record<string, unknown>;
    id: string;
    name: string;
    description?: string;
    role?: string;
    systemPrompt?: string;
    modelOverride?: string;
    allowedTools?: string[];
    subagentCallable?: boolean;
    color?: string;
    enabled?: boolean;
    executionBackend?: string;
    defaultWorkspaceMode?: 'inherit' | 'worktree';
    defaultVerifyCmd?: string;
}

export interface V2AgentRoom {
    id: string;
    name: string;
    workspaceRoot?: string;
    participantExpertIds: string[];
    sessionId?: string;
    createdAtMs?: number;
    updatedAtMs?: number;
}

export interface V2RoleTemplate {
    id: string;
    name: string;
    description?: string;
    role?: string;
    systemPrompt?: string;
    suggestedTools?: string[];
}

export interface V2ExecutionBackendOption {
    id: string;
    displayName: string;
    kind: 'builtin' | 'external_cli';
    installed: boolean;
}

export interface V2AgentRoomsDirectory {
    hostId: string;
    rooms: V2AgentRoom[];
    experts: V2Expert[];
    roleTemplates: V2RoleTemplate[];
    executionBackends?: V2ExecutionBackendOption[];
}

export interface V2ExpertReply {
    error?: string;
    expertId?: string;
    expertName: string;
    role?: string;
    content: string;
    status?: string;
    color?: string;
    backendId?: string;
    backendName?: string;
    modelId?: string;
    replyAttribution?: ReplyAttribution;
    createdAtMs?: number;
}

export interface V2Artifact {
    id: string;
    title: string;
    kind: string;
    path?: string;
    mimeType?: string;
    size?: number;
    content?: string;
    preview?: string;
    createdAt?: string;
    messageId?: string;
}

export interface V2RecallHit {
    messageId: string;
    seq?: number;
    ordinal?: number;
    role: string;
    snippet: string;
    timestamp?: string;
}

export interface V2DocumentSearchHit {
    id: string;
    kind: 'document' | 'memory' | 'file';
    title: string;
    snippet?: string;
    path?: string;
    sourceId?: string;
    score?: number;
}

export interface V2ConversationPlanStep {
    id?: string;
    title: string;
    status?: string;
    detail?: string;
}

export interface V2ConversationPlan {
    enabled: boolean;
    status: 'idle' | 'draft' | 'proposed' | 'pending' | 'awaiting_approval' | 'approved' | 'rejected' | 'executing' | 'completed';
    summary?: string;
    markdown?: string;
    steps: V2ConversationPlanStep[];
    updatedAt?: string;
}

export interface V2SubagentTask {
    id: string;
    parentId?: string;
    title: string;
    status: 'queued' | 'running' | 'completed' | 'failed' | 'cancelled' | 'waiting';
    kind?: string;
    agent?: string;
    detail?: string;
    progress?: number;
    updatedAt?: string;
    childSessionId?: string;
    worktreePath?: string;
    branch?: string;
    activeTool?: string;
    steps?: number;
    updatedAtMs?: number;
    executionBackend?: string;
    resolvedModel?: string;
    reasoningEffort?: string;
}

export function formatTaskExecutionTarget(
    task: {
        executionBackend?: string | null;
        execution_backend?: string | null;
        resolvedModel?: string | null;
        resolved_model?: string | null;
        reasoningEffort?: string | null;
        reasoning_effort?: string | null;
    } | null | undefined,
): string {
    if (!task) return '';
    const backend = (task.executionBackend ?? task.execution_backend ?? '').trim();
    const model = (task.resolvedModel ?? task.resolved_model ?? '').trim();
    const effort = (task.reasoningEffort ?? task.reasoning_effort ?? '').trim();
    const parts: string[] = [];
    if (backend) parts.push(backend);
    if (model && model.toLowerCase() !== backend.toLowerCase()) parts.push(model);
    if (effort && effort.toLowerCase() !== 'automatic') parts.push(effort);
    return parts.join(' · ');
}

export interface V2GitWorktree {
    id: string;
    path: string;
    branch: string;
    head?: string;
    isMain: boolean;
    detached?: boolean;
    locked?: boolean;
    prunable?: boolean;
    dirty?: boolean;
    status?: string;
}

export interface V2TurnObservation {
    active: boolean;
    needsResponse?: boolean;
    status?: string;
    runId?: string;
    text?: string;
    reasoning?: string;
    toolCalls?: V2ToolCall[];
    pendingPermission?: V2PermissionPrompt | null;
    pendingQuestion?: V2UserQuestion | null;
    usage?: V2TokenUsage | null;
    step?: string;
}

export interface V2BrowserState {
    managedAvailable: boolean;
    managedConnected: boolean;
    nativeConnected: boolean;
    previewUrl?: string;
    pages: Array<{ id: string; title: string; url: string; active?: boolean }>;
}

export interface V2ConversationGoal {
    id?: string;
    revision?: number;
    title: string;
    description?: string;
    status?: string;
    updatedAt?: string;
}

export interface V2WorkspaceCheckpoint {
    id: string;
    label: string;
    summary?: string;
    createdAt?: string;
}

export interface V2WorkspaceDiffSnapshot {
    root: string;
    isGitRepository: boolean;
    entries: Array<{ path: string; index: string; worktree: string }>;
    files: Array<{ path: string; size: number; isDir: boolean }>;
    stagedText: string;
    unstagedText: string;
    rawDiffText?: string;
}

export interface V2DataSourceItem {
    id: string;
    name: string;
    kind: string;
    location: string;
    enabled: boolean;
    blocked: boolean;
}

export interface V2ConversationConfiguration {
    permissionProfile: V2PermissionProfile;
    reasoningEffort: V2ReasoningEffort;
    knowledge: string;
    keyPointsMarkdown: string;
    wikiMarkdown: string;
    selectedModelId?: string;
    configurationRevision?: number;
    memoryEnabledOverride?: boolean | null;
    useRetrieval?: boolean;
}

interface V2TurnOutcome {
    status: 'failed' | 'cancelled' | 'incomplete';
    stopReason?: string;
    error?: string;
}

function parseTurnOutcome(record: Record<string, unknown>): V2TurnOutcome | undefined {
    const stopReason = typeof record.stop_reason === 'string' ? record.stop_reason : undefined;
    const status = record.status ?? (record.cancelled === true ? 'cancelled' : stopReason ? 'incomplete' : undefined);
    if (status !== 'failed' && status !== 'cancelled' && status !== 'incomplete') return undefined;
    return { status, stopReason, error: typeof record.error === 'string' ? record.error : undefined };
}

export interface V2Message {
    outcome?: V2TurnOutcome;
    id: string;
    renderKey?: string;
    seq?: number;
    role: 'user' | 'assistant' | 'system';
    content: string;
    reasoning?: string;
    toolCalls?: V2ToolCall[];
    uiSurfaces?: UiSnapshot[];
    attachments?: V2Attachment[];
    expertId?: string;
    expertName?: string;
    expertColor?: string;
    executionBackend?: string;
    modelId?: string;
    replyAttribution?: ReplyAttribution;
    reply_attribution?: ReplyAttribution;
    expertReplies?: V2ExpertReply[];
    expertMentions?: Pick<V2Expert, 'id' | 'name'>[];
    createdAtMs?: number;
    startedAtMs?: number;
    finishedAtMs?: number;
    stage?: string;
    stepCount?: number;
    stageTimeline?: V2StageTimelineEntry[];
    streaming?: boolean;
}

export function messageRenderKey(msg: Pick<V2Message, 'id' | 'renderKey'>): string {
    return msg.renderKey || msg.id;
}

export function isOptimisticMessageId(id: string): boolean {
    return (
        id.startsWith('u-') ||
        id.startsWith('a-') ||
        id.startsWith('live-') ||
        id.startsWith('obs-')
    );
}

export function reconcileCanonicalMessages(
    previous: readonly V2Message[],
    incoming: readonly V2Message[],
    reasoningOpenByMessage: Record<string, boolean>,
): { messages: V2Message[]; reasoningOpenByMessage: Record<string, boolean> } {
    if (!incoming.length) {
        return { messages: [], reasoningOpenByMessage };
    }
    if (!previous.length) {
        return { messages: incoming.map(m => ({ ...m })), reasoningOpenByMessage };
    }

    const prevById = new Map(previous.map(prev => [prev.id, prev]));
    const incomingIds = new Set(incoming.map(m => m.id));
    const result: V2Message[] = incoming.map(m => ({ ...m }));
    const matchedIncomingIndices = new Set<number>();
    const usedRenderKeys = new Set<string>();
    const idMigrations: Array<[string, string]> = [];
    const inheritPrev = (prev: V2Message, target: V2Message) => {
        const key = messageRenderKey(prev);
        if (!usedRenderKeys.has(key)) {
            target.renderKey = key;
            usedRenderKeys.add(key);
        }
        if (prev.role === 'assistant' && prev.reasoning?.trim() && !target.reasoning?.trim()) {
            target.reasoning = prev.reasoning;
        }
    };

    for (let i = 0; i < result.length; i += 1) {
        const prev = prevById.get(result[i].id);
        if (!prev) continue;
        matchedIncomingIndices.add(i);
        inheritPrev(prev, result[i]);
    }

    const unmatchedOptimistic = previous.filter(
        prev => isOptimisticMessageId(prev.id) && !incomingIds.has(prev.id),
    );
    if (unmatchedOptimistic.length > 0) {
        const pairedIncoming = new Set<number>();
        for (let p = unmatchedOptimistic.length - 1; p >= 0; p -= 1) {
            const prev = unmatchedOptimistic[p];
            let matchIdx = -1;
            for (let i = result.length - 1; i >= 0; i -= 1) {
                if (!matchedIncomingIndices.has(i) && !pairedIncoming.has(i) && result[i].role === prev.role) {
                    matchIdx = i;
                    break;
                }
            }
            if (matchIdx < 0) continue;
            pairedIncoming.add(matchIdx);
            inheritPrev(prev, result[matchIdx]);
            idMigrations.push([prev.id, result[matchIdx].id]);
        }
    }

    let nextReasoningOpen = reasoningOpenByMessage;
    if (idMigrations.length > 0) {
        let migrated: Record<string, boolean> | null = null;
        for (const [oldId, newId] of idMigrations) {
            if (!Object.prototype.hasOwnProperty.call(reasoningOpenByMessage, oldId)) continue;
            if (!migrated) migrated = { ...reasoningOpenByMessage };
            if (!Object.prototype.hasOwnProperty.call(migrated, newId)) {
                migrated[newId] = migrated[oldId];
            }
            delete migrated[oldId];
        }
        if (migrated) nextReasoningOpen = migrated;
    }

    return { messages: result, reasoningOpenByMessage: nextReasoningOpen };
}

export interface V2ModelChoice {
    id: string;
    displayName: string;
    modelName: string;
    endpointId: string;
    efforts?: string[];
    selected: boolean;
    source?: 'remote' | 'local';
}

export interface V2SendOptions {
    replacement?: { fromSeq: number; latestUserSeq: number };
    modelId?: string;
    modelSource?: string;
    executionBackend?: string;
    executionModel?: string;
    permissionProfile?: V2PermissionProfile;
    reasoningEffort?: Exclude<V2ReasoningEffort, 'automatic'>;
    attachments?: V2Attachment[];
    selectedExperts?: string[];
    uiAction?: V2UiActionPayload;
}

export interface V2StatusNotice {
    message: string;
    title?: string;
    detail?: string;
    text?: string;
    status?: number;
    delayMs?: number;
    attempt?: number;
    maxRetries?: number;
}

export interface V2DeviceToolRequest {
    requestId: string;
    conversationId?: string;
    toolName: string;
    capability?: string;
    arguments?: unknown;
    clientId?: string;
    nonce?: string;
    expiresAtMs?: number;
}

export interface V2StreamCallbacks {
    onAccepted?: () => void;
    onSessionStarted?: (sessionId: string) => void;
    onStreamReset?: () => void;
    onTextDelta?: (delta: string) => void;
    onReasoningDelta?: (delta: string) => void;
    onToolStarted?: (callId: string, name: string, argumentsJson?: unknown) => void;
    onToolFinished?: (callId: string, name: string, ok: boolean, summary: string) => void;
    onUiSurface?: (snapshot: UiSnapshot) => void;
    onPermissionRequested?: (prompt: V2PermissionPrompt) => void;
    onPermissionResolved?: (requestId: string) => void;
    onUserQuestion?: (question: V2UserQuestion) => void;
    onUserQuestionResolved?: (requestId: string) => void;
    onDeviceToolRequest?: (request: V2DeviceToolRequest) => void;
    onStatusNotice?: (notice: V2StatusNotice) => void;
    onExpertReply?: (reply: V2ExpertReply) => void;
    onCompacted?: (summary: string) => void;
    onTurnCompleted?: (finalText?: string, usage?: V2TokenUsage, outcome?: V2TurnOutcome, attachments?: V2Attachment[]) => void;
    onError?: (message: string) => void;
}

export function formatPermissionSummary(prompt: V2PermissionPrompt): {
    headline: string;
    target?: string;
} {
    const args = asObj(prompt.arguments);
    if (!args) {
        return {
            headline: prompt.tool,
            target: typeof prompt.arguments === 'string' && prompt.arguments.trim() ? prompt.arguments.trim() : undefined,
        };
    }
    const target = pickTrim(
        args,
        'command', 'cmd', 'script',
        'path', 'file_path', 'filePath', 'target_path', 'target', 'cwd', 'directory',
        'url', 'uri', 'endpoint', 'href',
        'query', 'pattern', 'search', 'prompt',
    );
    if (target) return { headline: prompt.tool, target };
    const previewPairs = Object.entries(args)
        .slice(0, 3)
        .map(([k, v]) => {
            const rendered = typeof v === 'string' ? v : (JSON.stringify(v) ?? 'undefined');
            return `${k}: ${rendered.length > 80 ? `${rendered.slice(0, 77)}…` : rendered}`;
        });
    return { headline: prompt.tool, target: previewPairs.length ? previewPairs.join(' · ') : undefined };
}

export async function listV2Conversations(signal?: AbortSignal): Promise<ChatConversation[]> {
    return parseChatConversations(await api('/api/chat/conversations?header_only=true', { signal }));
}

export async function createV2Conversation(
    body: {
        title?: string;
        selectedModelSource?: string;
        selectedModelId?: string;
        permissionProfile?: V2PermissionProfile;
        reasoningEffort?: V2ReasoningEffort;
        workspace_root?: string;
    } = {},
    signal?: AbortSignal,
): Promise<ChatConversation> {
    return parseChatConversation(await postJson('/api/chat/conversations', body, signal));
}

export async function getV2Conversation(id: string, signal?: AbortSignal): Promise<ChatConversation> {
    return parseChatConversation(await api(`${conversationUrl(id)}?header_only=true`, { signal }));
}

export async function listV2ModelChoices(signal?: AbortSignal): Promise<V2ModelChoice[]> {
    type RemoteItem = { id?: string; displayName?: string; modelName?: string; enabled?: boolean; selected?: boolean; capabilities?: string[]; reasoning?: ReasoningConfiguration; endpoint?: { id?: string; enabled?: boolean; wireProtocol?: string } };
    type LocalItem = { id?: string; displayName?: string; name?: string; runtime?: string; installed?: boolean; selected?: boolean };
    const [remoteRes, localRes] = await Promise.allSettled([
        api<{ profiles?: RemoteItem[] }>('/api/model-profiles', { signal }),
        api<{ models?: LocalItem[] }>('/api/local-models', { signal }),
    ]);
    const choices: V2ModelChoice[] = [];
    const seen = new Set<string>();
    const push = (c: V2ModelChoice) => { if (!seen.has(c.id)) { seen.add(c.id); choices.push(c); } };

    for (const p of (remoteRes.status === 'fulfilled' && Array.isArray(remoteRes.value.profiles) ? remoteRes.value.profiles : [])) {
        if (!p.id || p.enabled === false || p.endpoint?.enabled === false || (p.capabilities && !p.capabilities.includes('chat'))) continue;
        const id = String(p.id);
        push({
            id, displayName: String(p.displayName || p.modelName || id), modelName: String(p.modelName || id),
            endpointId: String(p.endpoint?.id || ''),
            efforts: p.reasoning?.control === 'effort' ? reasoningOptions(p.reasoning, p.endpoint?.wireProtocol ?? '') : [],
            selected: p.selected === true, source: 'remote',
        });
    }
    for (const m of (localRes.status === 'fulfilled' && Array.isArray(localRes.value.models) ? localRes.value.models : [])) {
        if (!m.id || m.installed !== true) continue;
        const id = String(m.id);
        push({
            id, displayName: String(m.displayName || m.name || id), modelName: String(m.name || id),
            endpointId: String(m.runtime || 'local'), selected: m.selected === true, source: 'local',
        });
    }
    return choices;
}

function parseExpertReply(row: Obj, live = false): V2ExpertReply {
    return {
        expertId: pickStr(row, 'expertId', 'expert_id'),
        expertName: String(row.expertName ?? row.expert_name ?? row.name ?? row.speaker ?? 'Expert'),
        role: pickStr(row, 'role'),
        content: String(row.content ?? row.text ?? row.reply ?? ''),
        error: pickStr(row, 'error'),
        status: pickStr(row, 'status') ?? (live ? 'completed' : undefined),
        color: pickStr(row, 'color'),
        backendId: pickStr(row, 'backendId', 'backend_id', 'executionBackend', 'execution_backend'),
        backendName: pickStr(row, 'backendName', 'backend_name'),
        modelId: pickStr(row, 'modelId', 'model_id', 'model'),
        replyAttribution: parseReplyAttribution(row.reply_attribution ?? row.replyAttribution),
        createdAtMs: live ? Date.now() : pickNum(row, 'createdAtMs', 'created_at_ms'),
    };
}

export function parseV2ExpertReplies(raw: unknown): V2ExpertReply[] {
    return mapObjList(raw, row => {
        const reply = parseExpertReply(row);
        return reply.content || reply.expertName ? reply : null;
    });
}

export async function loadV2MessagesWithUsage(
    id: string,
    signal?: AbortSignal,
    options: { beforeOrdinal?: number; fromOrdinal?: number; preview?: boolean } = {},
): Promise<{
    messages: V2Message[];
    beforeOrdinal: number | null;
    eventSequence: number | null;
    usage: V2TokenUsage;
    contextBreakdown?: V2ContextBreakdown | null;
}> {
    const query = new URLSearchParams();
    query.set(options.preview ? 'preview_only' : 'window_only', 'true');
    if (options.beforeOrdinal != null) query.set('before_ordinal', String(options.beforeOrdinal));
    if (options.fromOrdinal != null) query.set('from_ordinal', String(options.fromOrdinal));
    const res = await api<{
        messages?: unknown[];
        beforeOrdinal?: number;
        eventSequence?: number;
        usage?: { context_breakdown?: unknown };
    }>(`${conversationUrl(id)}/messages?${query}`, { signal });
    const messages = Array.isArray(res.messages)
        ? res.messages.map((raw, idx) => {
              const m = asObj(raw) ?? {};
              const role: V2Message['role'] =
                  m.role === 'user' || m.role === 'assistant' || m.role === 'system' ? m.role : 'assistant';
              const toolCalls = parseV2ToolCalls(m.toolCalls ?? m.tool_calls, `tool-${idx}`);
              const uiSurfaces = Array.isArray(m.uiSurfaces) ? (m.uiSurfaces as UiSnapshot[]) : [];
              const attachments = parseV2Attachments(m.attachments);
              const expertReplies = parseV2ExpertReplies(
                  pickArr(m, 'expertReplies', 'expert_replies', 'roomReplies', 'room_replies'),
              );
              const timeline = parseV2StageTimeline(m.stageTimeline ?? m.stage_timeline);
              return {
                  id: pickStr(m, 'id') ?? `msg-${idx}`,
                  seq: pickNum(m, 'seq'),
                  role,
                  outcome: parseTurnOutcome(m),
                  content: pickStr(m, 'content') ?? '',
                  reasoning: typeof m.reasoning === 'string' && m.reasoning ? m.reasoning : undefined,
                  toolCalls: toolCalls.length ? toolCalls : undefined,
                  uiSurfaces: uiSurfaces.length ? uiSurfaces : undefined,
                  attachments: attachments.length ? attachments : undefined,
                  expertMentions: Array.isArray(m.expertMentions)
                      ? m.expertMentions.filter((item): item is { id: string; name: string } =>
                          typeof item?.id === 'string' && typeof item?.name === 'string')
                      : undefined,
                  expertId: pickStr(m, 'expertId', 'expert_id'),
                  expertName: pickStr(m, 'expertName', 'expert_name'),
                  expertColor: pickStr(m, 'expertColor', 'expert_color'),
                  executionBackend: pickStr(m, 'executionBackend', 'execution_backend'),
                  modelId: pickStr(m, 'modelId', 'model_id', 'model'),
                  replyAttribution: parseReplyAttribution(m.reply_attribution ?? m.replyAttribution),
                  expertReplies: expertReplies.length ? expertReplies : undefined,
                  createdAtMs: pickNum(m, 'createdAtMs', 'created_at_ms'),
                  startedAtMs: readOptionalMs(m.startedAtMs ?? m.started_at_ms),
                  finishedAtMs: readOptionalMs(m.finishedAtMs ?? m.finished_at_ms),
                  stage: pickTrim(m, 'stage'),
                  stepCount: pickNonNegInt(m, 'stepCount', 'step_count'),
                  stageTimeline: timeline.length ? timeline : undefined,
              };
          })
        : [];
    const usage = parseV2TokenUsage(res.usage) ?? emptyV2TokenUsage();
    const contextBreakdown = parseV2ContextBreakdown(res.usage?.context_breakdown);
    const cursor = res.beforeOrdinal;
    const beforeOrdinal = typeof cursor === 'number' && Number.isSafeInteger(cursor) && cursor > 0 ? cursor : null;
    const eventSequence = typeof res.eventSequence === 'number' && Number.isSafeInteger(res.eventSequence)
        ? res.eventSequence : null;
    return { messages, usage, contextBreakdown, beforeOrdinal, eventSequence };
}

export async function getV2ConversationConfiguration(
    conversationId: string,
    signal?: AbortSignal,
): Promise<V2ConversationConfiguration> {
    const res = await api<Obj>(`${conversationUrl(conversationId)}/configuration?header_only=true`, { signal });
    const kObj = asObj(res.knowledge);
    const keyPointsMarkdown = typeof res.knowledge === 'string'
        ? res.knowledge
        : kObj ? (pickStr(kObj, 'keyPointsMarkdown', 'summary', 'points') ?? '') : '';
    const wikiMarkdown = kObj ? (pickStr(kObj, 'wikiMarkdown', 'wiki') ?? '') : '';
    const rawModelId = pickStr(res, 'selectedModelId', 'selected_model_id');
    return {
        permissionProfile: normalizeV2PermissionProfile(res.permissionProfile ?? res.permission_profile),
        reasoningEffort: normalizeV2ReasoningEffort(res.reasoningEffort ?? res.reasoning_effort),
        knowledge: keyPointsMarkdown,
        keyPointsMarkdown,
        wikiMarkdown,
        selectedModelId: rawModelId || undefined,
        configurationRevision: pickNum(res, 'configurationRevision'),
        memoryEnabledOverride: pickBool(res, 'memoryEnabledOverride', 'memory_enabled_override') ?? null,
        useRetrieval: pickBool(res, 'useRetrieval', 'use_retrieval') ?? true,
    };
}

export async function patchV2ConversationConfiguration(
    conversationId: string,
    patch: {
        permissionProfile?: V2PermissionProfile;
        reasoningEffort?: V2ReasoningEffort;
        knowledge?: string | { keyPointsMarkdown?: string; wikiMarkdown?: string; summary?: string };
        selectedModelId?: string;
        selectedModelSource?: string;
        memoryEnabledOverride?: boolean | null;
        useRetrieval?: boolean;
    },
    signal?: AbortSignal,
): Promise<{ status: string; snapshot?: Obj }> {
    return patchJson(`${conversationUrl(conversationId)}/configuration`, patch, signal);
}

function parseConversationGoal(raw: unknown): V2ConversationGoal | null {
    const g = asObj(raw);
    if (!g) return null;
    const title = String(g.title ?? g.text ?? g.goal ?? '').trim();
    const description = pickStr(g, 'description') ?? '';
    if (!title && !description) return null;
    return {
        id: pickStr(g, 'id'),
        revision: pickNum(g, 'revision'),
        title: title || description,
        description: description || undefined,
        status: pickStr(g, 'controlState', 'status'),
        updatedAt: pickStr(g, 'updatedAt'),
    };
}

export async function getV2ConversationGoal(conversationId: string, signal?: AbortSignal): Promise<V2ConversationGoal | null> {
    const res = await api<{ goal?: unknown }>(`${conversationUrl(conversationId)}/goal`, { signal });
    return parseConversationGoal(res.goal);
}

export async function saveV2ConversationGoal(
    conversationId: string,
    control: ({ title: string; description?: string } | { action: 'pause' | 'resume' }) & { expectedRevision?: number },
    signal?: AbortSignal,
): Promise<V2ConversationGoal | null> {
    const res = await postJson<{ goal?: unknown }>(`${conversationUrl(conversationId)}/goal`, control, signal);
    return parseConversationGoal(res.goal);
}

export async function clearV2ConversationGoal(conversationId: string, signal?: AbortSignal): Promise<void> {
    await api(`${conversationUrl(conversationId)}/goal`, { method: 'DELETE', signal });
}

export async function getV2WorkspaceDiff(conversationId: string, signal?: AbortSignal): Promise<V2WorkspaceDiffSnapshot> {
    const raw = await api<Obj>(`${conversationUrl(conversationId)}/workspace-review`, { signal });
    const review = pickObj(raw, 'review') ?? raw;
    const inventory = pickObj(review, 'inventory') ?? {};
    const entries = mapObjList(pickArr(inventory, 'entries') ?? pickArr(raw, 'entries'), e => {
        const path = String(e.path ?? '');
        return path ? { path, index: String(e.index_status ?? e.index ?? ''), worktree: String(e.worktree_status ?? e.worktree ?? '') } : null;
    });
    const files = mapObjList(pickArr(raw, 'files'), f => {
        const path = String(f.path ?? '');
        return path ? { path, size: Number(f.size ?? 0), isDir: f.is_dir === true || f.isDir === true } : null;
    });
    const readDiffText = (field: unknown): string =>
        typeof field === 'string' ? field : (pickStr(asObj(field) ?? {}, 'text') ?? '');
    return {
        root: pickStr(raw, 'workspace_root', 'root') ?? '',
        isGitRepository: raw.is_git_repository !== false && raw.isGitRepository !== false,
        entries,
        files,
        stagedText: readDiffText(review.staged),
        unstagedText: readDiffText(review.unstaged),
        rawDiffText: pickStr(raw, 'diff'),
    };
}

export async function listV2WorkspaceCheckpoints(conversationId: string, signal?: AbortSignal): Promise<V2WorkspaceCheckpoint[]> {
    const res = await api<{ checkpoints?: unknown[] }>(`${conversationUrl(conversationId)}/workspace/checkpoints`, { signal });
    return mapObjList(res.checkpoints, (o, idx) => {
        const id = String(o.id ?? o.checkpoint_id ?? `cp-${idx}`);
        const createdMs = pickNum(o, 'created_at_ms');
        return {
            id,
            label: String(o.label ?? o.title ?? o.message ?? o.name ?? id),
            summary: pickStr(o, 'summary', 'commit'),
            createdAt: pickStr(o, 'createdAt', 'created_at') ?? (createdMs !== undefined ? new Date(createdMs).toLocaleString() : undefined),
        };
    });
}

async function postWorkspaceHistory(conversationId: string, action: 'undo' | 'redo', signal?: AbortSignal) {
    const res = await postJson<Obj>(`${conversationUrl(conversationId)}/workspace/${action}`, {}, signal);
    return { ok: res.ok !== false, message: typeof res.stdout === 'string' ? res.stdout.trim() : pickStr(res, 'message') };
}

export const undoV2Workspace = (conversationId: string, signal?: AbortSignal) =>
    postWorkspaceHistory(conversationId, 'undo', signal);

export const redoV2Workspace = (conversationId: string, signal?: AbortSignal) =>
    postWorkspaceHistory(conversationId, 'redo', signal);

export async function listV2ConversationDataSources(conversationId: string, signal?: AbortSignal): Promise<V2DataSourceItem[]> {
    const { items } = await api<{ items: V2DataSourceItem[] }>(`${conversationUrl(conversationId)}/data-sources`, { signal });
    if (!Array.isArray(items)) throw new Error('chatDataSources.loadFailed');
    return items;
}

export async function setV2ConversationDataSource(
    conversationId: string,
    sourceId: string,
    enabled: boolean,
    signal?: AbortSignal,
): Promise<void> {
    await patchJson(`${conversationUrl(conversationId)}/data-sources`, { sourceId, enabled }, signal);
}

interface PdfPlan {
    pages: string[];
    limited: boolean;
}

export async function parseV2Attachment(
    payload: { filename: string; mimeType: string; dataBase64: string; operation?: 'merge_pdf_pages' },
    signal?: AbortSignal,
): Promise<{ text: string; extracted: boolean; truncated: boolean; ocrPages: number[]; pdfPlan?: PdfPlan }> {
    const res = await postJson<{ text?: string; content?: string; extracted?: boolean; truncated?: boolean; ocr_pages?: number[]; pdf_plan?: PdfPlan }>(
        '/api/attachments/parse',
        { filename: payload.filename, mimeType: payload.mimeType, dataBase64: payload.dataBase64, operation: payload.operation },
        signal,
    );
    const text = firstString(res.text, res.content) ?? '';
    const ocrPages = Array.isArray(res.ocr_pages)
        ? res.ocr_pages.filter(page => Number.isInteger(page) && page > 0 && page <= MAX_PDF_ATTACHMENT_PAGES)
        : [];
    return { text, extracted: res.extracted !== false && text.trim().length > 0, truncated: res.truncated === true, ocrPages, pdfPlan: res.pdf_plan };
}

export async function cancelV2Turn(conversationId: string): Promise<void> {
    await postJson(`${conversationUrl(conversationId)}/cancel`);
}

export async function respondV2Permission(
    conversationId: string,
    requestId: string,
    decisionOrAllow: V2PermissionResolution | boolean,
    scope?: V2PermissionScope,
): Promise<void> {
    const decision: V2PermissionResolution = typeof decisionOrAllow === 'boolean'
        ? !decisionOrAllow ? 'deny' : scope === 'always' ? 'allow_always' : scope === 'session' ? 'allow_session' : 'allow_once'
        : decisionOrAllow;
    const allow = decision !== 'deny';
    const resolvedScope: V2PermissionScope | undefined =
        decision === 'allow_always' ? 'always' : decision === 'allow_session' ? 'session' : decision === 'allow_once' ? 'once' : undefined;
    await postJson(`${conversationUrl(conversationId)}/permission`, {
        request_id: requestId,
        allow,
        decision,
        ...(allow && resolvedScope ? { scope: resolvedScope } : {}),
    });
}

export async function respondV2UserInput(conversationId: string, requestId: string, answer: string | null): Promise<void> {
    await postJson(`${conversationUrl(conversationId)}/user-input`, { request_id: requestId, answer });
}

export const compactV2Conversation = (conversationId: string) =>
    postJson<{ compacted: boolean }>(`${conversationUrl(conversationId)}/compact`);

export async function branchV2Conversation(conversationId: string): Promise<ChatConversation> {
    const res = await postJson<{ conversation: unknown }>(`${conversationUrl(conversationId)}/branch`);
    return parseChatConversation(res.conversation);
}

export async function submitV2UiInteraction(
    conversationId: string,
    interaction: UiInteraction,
    requestId?: string,
    submittedAtMs?: number,
): Promise<{
    outcome: UiSubmissionOutcome;
    snapshot?: UiSnapshot;
    dataModel?: Record<string, unknown>;
    uiAction?: V2UiActionPayload;
    summary?: string;
    actionId?: string | null;
}> {
    try {
        const res = await api<{
            status?: string;
            snapshot?: UiSnapshot;
            dataModel?: Record<string, unknown>;
            data_model?: Record<string, unknown>;
            uiAction?: V2UiActionPayload;
            summary?: string;
            actionId?: string | null;
            error?: string;
        }>(`${conversationUrl(conversationId)}/ui-interactions`, {
            method: 'POST',
            body: JSON.stringify({
                ...interaction,
                ...(requestId ? { requestId, request_id: requestId } : {}),
                ...(typeof submittedAtMs === 'number' ? { submittedAtMs, submitted_at_ms: submittedAtMs } : {}),
            }),
        });
        if (res.status === 'committed') {
            return {
                outcome: { status: 'committed' },
                snapshot: res.snapshot,
                dataModel: res.dataModel ?? res.data_model ?? {},
                uiAction: res.uiAction,
                summary: res.summary,
                actionId: res.actionId,
            };
        }
        return {
            outcome: { status: 'rejected', message: res.error || 'UI interaction rejected' },
        };
    } catch (cause) {
        if (cause instanceof ApiError) {
            if (cause.status === 409) {
                return { outcome: { status: 'conflict', message: cause.message } };
            }
            if (cause.status >= 400 && cause.status < 500) {
                return { outcome: { status: 'rejected', message: cause.message } };
            }
        }
        return {
            outcome: {
                status: 'unknown',
                message: cause instanceof Error ? cause.message : String(cause),
            },
        };
    }
}

export function sleepWithAbort(ms: number, signal?: AbortSignal): Promise<void> {
    if (signal?.aborted) {
        return Promise.reject(new DOMException('Aborted', 'AbortError'));
    }
    return new Promise<void>((resolve, reject) => {
        const onAbort = () => {
            clearTimeout(timer);
            reject(new DOMException('Aborted', 'AbortError'));
        };
        const timer = setTimeout(() => {
            signal?.removeEventListener('abort', onAbort);
            resolve();
        }, ms);
        signal?.addEventListener('abort', onAbort, { once: true });
    });
}

function parseSseEvent(frame: string): Record<string, unknown> | null {
    const data = frame
        .split(/\r?\n/)
        .filter(line => line.startsWith('data:'))
        .map(line => line.slice(5).trimStart())
        .join('\n').trim();
    if (!data || data === '[DONE]') return null;
    try {
        const event = JSON.parse(data);
        return event && typeof event === 'object' && !Array.isArray(event) ? event : null;
    } catch {
        return null;
    }
}

export function dispatchV2StreamFrame(
    frame: string,
    callbacks: V2StreamCallbacks & { onSnapshot?: (obs: V2TurnObservation) => void },
    allowSnapshots = false,
): void {
    const ev = parseSseEvent(frame);
    if (!ev) return;
    const type = String(ev.type ?? '');
    if (allowSnapshots && (type === 'snapshot' || type === 'progress' || (!type && ('active' in ev || 'status' in ev)))) {
        callbacks.onSnapshot?.(parseTurnObservation(ev));
        return;
    }
    switch (type) {
        case 'session_started':
            if (typeof ev.session_id === 'string') callbacks.onSessionStarted?.(ev.session_id);
            break;
        case 'stream_reset':
            callbacks.onStreamReset?.();
            break;
        case 'text_delta':
            if (typeof ev.delta === 'string') callbacks.onTextDelta?.(ev.delta);
            break;
        case 'reasoning_delta':
            if (typeof ev.delta === 'string') callbacks.onReasoningDelta?.(ev.delta);
            break;
        case 'tool_started':
            callbacks.onToolStarted?.(
                String(ev.call_id ?? ''),
                String(ev.name ?? 'tool'),
                ev.arguments,
            );
            break;
        case 'tool_finished':
            callbacks.onToolFinished?.(
                String(ev.call_id ?? ''),
                String(ev.name ?? 'tool'),
                ev.is_error !== true && ev.ok !== false,
                String(ev.summary ?? ''),
            );
            break;
        case 'ui_surface':
            if (ev.snapshot && typeof ev.snapshot === 'object') {
                callbacks.onUiSurface?.(ev.snapshot as UiSnapshot);
            }
            break;
        case 'permission_requested': {
            const prompt = parsePermissionPrompt(ev);
            if (prompt) callbacks.onPermissionRequested?.(prompt);
            break;
        }
        case 'permission_resolved':
            if (typeof ev.request_id === 'string') callbacks.onPermissionResolved?.(ev.request_id);
            break;
        case 'user_question': {
            const q = parseUserQuestion(ev);
            if (q) callbacks.onUserQuestion?.(q);
            break;
        }
        case 'user_question_resolved':
            if (typeof ev.request_id === 'string') callbacks.onUserQuestionResolved?.(ev.request_id);
            break;
        case 'device_tool_request': {
            const requestId = pickNonBlank(ev, 'request_id', 'id', 'call_id');
            if (requestId) {
                callbacks.onDeviceToolRequest?.({
                    requestId,
                    conversationId: pickStr(ev, 'conversation_id', 'session_id'),
                    toolName: pickNonBlank(ev, 'tool_name', 'tool') ?? 'device_tool',
                    capability: pickStr(ev, 'capability'),
                    arguments: ev.arguments ?? ev.args,
                    clientId: pickStr(ev, 'client_id'),
                    nonce: pickStr(ev, 'nonce'),
                    expiresAtMs: pickNum(ev, 'expires_at', 'expires_at_ms'),
                });
            }
            break;
        }
        case 'status_notice': {
            const message = pickTrim(ev, 'message', 'text', 'detail');
            if (message) {
                callbacks.onStatusNotice?.({
                    message,
                    status: pickNum(ev, 'status'),
                    delayMs: pickNum(ev, 'delay_ms'),
                    attempt: pickNum(ev, 'attempt'),
                    maxRetries: pickNum(ev, 'max_retries'),
                });
            }
            break;
        }
        case 'status': {
            const title = pickTrim(ev, 'title');
            const detail = pickTrim(ev, 'detail');
            const text = pickTrim(ev, 'text');
            const message = pickTrim(ev, 'message') || [title, detail].filter(Boolean).join(': ') || text;
            if (message) {
                callbacks.onStatusNotice?.({ message, title, detail, text });
            }
            break;
        }
        case 'compacted': {
            const explicitSummary = typeof ev.summary === 'string' ? ev.summary.trim() : '';
            if (explicitSummary) {
                callbacks.onCompacted?.(explicitSummary);
                break;
            }
            const tokensBefore = typeof ev.tokens_before === 'number' ? ev.tokens_before : null;
            const tokensAfter = typeof ev.tokens_after === 'number' ? ev.tokens_after : null;
            const microTools = typeof ev.micro_tools === 'number' ? ev.micro_tools : 0;
            const summaryMessages = typeof ev.summary_messages === 'number' ? ev.summary_messages : 0;
            const parts: string[] = [];
            if (tokensBefore !== null && tokensAfter !== null) {
                parts.push(`${tokensBefore.toLocaleString()} -> ${tokensAfter.toLocaleString()} tokens`);
            }
            if (microTools > 0) {
                parts.push(`micro_tools: ${microTools}`);
            }
            if (summaryMessages > 0) {
                parts.push(`summary_messages: ${summaryMessages}`);
            }
            callbacks.onCompacted?.(parts.join(' · '));
            break;
        }
        case 'expert_reply':
        case 'room_reply': {
            const payloadObj = (ev.reply && typeof ev.reply === 'object' ? ev.reply : ev) as Record<string, unknown>;
            const reply = parseExpertReply(payloadObj, true);
            if (reply.content || reply.expertName) {
                callbacks.onExpertReply?.(reply);
            }
            break;
        }
        case 'turn_completed': {
            const turnAttachments = parseV2Attachments(ev.attachments);
            callbacks.onTurnCompleted?.(
                typeof ev.final_text === 'string' ? ev.final_text : undefined,
                parseV2TokenUsage(ev.usage ?? ev.token_usage) ?? undefined,
                parseTurnOutcome(ev),
                turnAttachments.length ? turnAttachments : undefined,
            );
            break;
        }
        case 'turn_failed':
        case 'error': {
            const canonical = parseCanonicalError(ev.error_detail) ?? parseCanonicalError(ev);
            callbacks.onError?.(
                canonical?.user_message ?? extractErrorText(ev.message ?? ev.error),
            );
            break;
        }
    }
}

function findSseFrameSeparator(buf: string, from: number): { index: number; length: number } | null {
    let i = from;
    while (i < buf.length) {
        const nl = buf.indexOf('\n', i);
        if (nl === -1) return null;
        if (nl + 1 < buf.length && buf.charCodeAt(nl + 1) === 10) {
            const start = nl > 0 && buf.charCodeAt(nl - 1) === 13 ? nl - 1 : nl;
            return { index: start, length: nl + 2 - start };
        }
        if (nl + 2 < buf.length && buf.charCodeAt(nl + 1) === 13 && buf.charCodeAt(nl + 2) === 10) {
            const start = nl > 0 && buf.charCodeAt(nl - 1) === 13 ? nl - 1 : nl;
            return { index: start, length: nl + 3 - start };
        }
        i = nl + 1;
    }
    return null;
}

/** A Host may keep a socket alive after its SSE terminator. The marker closes the stream,
 * while the turn result still requires an explicit turn_completed or error event. */
async function readSseFrames(response: Response, handleFrame: (frame: string) => void): Promise<void> {
    const reader = response.body?.getReader();
    if (!reader) return;
    const decoder = new TextDecoder();
    let buffer = '';
    let scanFrom = 0;
    try {
        while (true) {
            const { value, done } = await reader.read();
            if (value) {
                buffer += decoder.decode(value, { stream: !done });
            } else if (done) {
                buffer += decoder.decode();
            }
            let frameStart = 0;
            let pos = scanFrom;
            while (true) {
                const sep = findSseFrameSeparator(buffer, pos);
                if (!sep) break;
                const frame = buffer.slice(frameStart, sep.index);
                frameStart = sep.index + sep.length;
                pos = frameStart;
                if (/^data:\s*\[DONE\]\s*$/m.test(frame)) {
                    await reader.cancel().catch(() => {});
                    return;
                }
                if (frame.trim()) handleFrame(frame);
            }
            if (frameStart > 0) {
                buffer = buffer.slice(frameStart);
            }
            scanFrom = Math.max(0, buffer.length - 3);
            if (done) {
                if (buffer.trim()) {
                    if (/^data:\s*\[DONE\]\s*$/m.test(buffer)) {
                        await reader.cancel().catch(() => {});
                        return;
                    }
                    handleFrame(buffer);
                }
                return;
            }
        }
    } finally {
        reader.releaseLock();
    }
}

export async function streamV2ChatMessage(
    conversationId: string,
    content: string,
    callbacks: V2StreamCallbacks,
    signal?: AbortSignal,
    options: V2SendOptions = {},
): Promise<{ sawTerminalEvent: boolean }> {
    const response = (await openCheckedResponse(`${conversationUrl(conversationId)}/messages`, {
        method: 'POST',
        body: JSON.stringify({
            content,
            ...(options.replacement ? {replacement: options.replacement} : {}),
            ...(options.modelId ? { modelId: options.modelId } : {}),
            ...(options.modelSource !== undefined
                ? { selectedModelSource: options.modelSource, modelSource: options.modelSource }
                : {}),
            ...(options.executionBackend ? { execution_backend: options.executionBackend } : {}),
            ...(options.executionModel ? { execution_model: options.executionModel } : {}),
            ...(options.permissionProfile ? { permissionProfile: options.permissionProfile } : {}),
            ...(options.reasoningEffort ? { reasoningEffort: options.reasoningEffort } : {}),
            ...(options.attachments?.length ? { attachments: options.attachments } : {}),
            expert_dispatch: 'main_agent',
            ...(options.selectedExperts?.length ? { selected_experts: options.selectedExperts } : {}),
            ...(options.uiAction ? { ui_action: options.uiAction } : {}),
        }),
        signal,
        headers: { Accept: 'text/event-stream' },
    }))!;
    callbacks.onAccepted?.();
    let sawTerminalEvent = false;

    const trackedCallbacks: V2StreamCallbacks = {
        ...callbacks,
        onTurnCompleted: (finalText, usage, outcome, turnAttachments) => {
            sawTerminalEvent = true;
            callbacks.onTurnCompleted?.(finalText, usage, outcome, turnAttachments);
        },
        onError: msg => {
            sawTerminalEvent = true;
            callbacks.onError?.(msg);
        },
    };

    await readSseFrames(response, frame => dispatchV2StreamFrame(frame, trackedCallbacks, false));
    return { sawTerminalEvent };
}

function parseExpertItem(raw: unknown): V2Expert | null {
    const o = asObj(raw);
    if (!o) return null;
    const id = String(o.id ?? o.expert_id ?? o.agentId ?? o.agent_id ?? '').trim();
    const name = String(o.name ?? o.displayName ?? o.display_name ?? o.title ?? id).trim();
    if (!id || !name) return null;
    const defaults = pickObj(o, 'defaults');
    const rawTools = pickArr(o, 'allowedTools', 'allowed_tools') ?? (defaults ? pickArr(defaults, 'allowedTools') : undefined);
    const rawMode = pickStr(o, 'defaultWorkspaceMode', 'default_workspace_mode');
    return {
        id,
        defaults,
        revision: pickNum(o, 'revision'),
        name,
        description: pickStr(o, 'description', 'responsibilities'),
        role: pickStr(o, 'role'),
        systemPrompt: pickStr(o, 'systemPrompt', 'system_prompt') ?? (defaults ? pickStr(defaults, 'systemPrompt') : undefined),
        modelOverride: pickStr(o, 'modelOverride', 'model_override'),
        allowedTools: rawTools ? rawTools.map(String).filter(Boolean) : undefined,
        subagentCallable: (defaults ? pickBool(defaults, 'subagentCallable') : undefined) ?? pickBool(o, 'subagent_callable') ?? true,
        color: pickStr(o, 'color'),
        enabled: o.enabled !== false && !['disabled', 'archived'].includes(String(o.availability ?? '').toLowerCase()),
        executionBackend: pickStr(o, 'executionBackend', 'execution_backend'),
        defaultWorkspaceMode: rawMode === 'worktree' || rawMode === 'inherit' ? rawMode : undefined,
        defaultVerifyCmd: pickStr(o, 'defaultVerifyCmd', 'default_verify_cmd'),
    };
}

function parseRoomItem(raw: unknown): V2AgentRoom | null {
    const o = asObj(raw);
    if (!o) return null;
    const id = String(o.id ?? o.room_id ?? o.roomId ?? '').trim();
    const name = String(o.name ?? o.title ?? id).trim();
    if (!id) return null;
    const rawIds =
        pickArr(o, 'participant_expert_ids', 'participantExpertIds') ??
        (Array.isArray(o.participants)
            ? o.participants.map(p => (typeof p === 'string' ? p : String(asObj(p)?.id ?? '')))
            : []);
    return {
        id,
        name: name || id,
        workspaceRoot: pickStr(o, 'workspace_root', 'workspaceRoot'),
        participantExpertIds: rawIds.map(String).filter(Boolean),
        sessionId: pickStr(o, 'session_id', 'sessionId'),
        createdAtMs: pickNum(o, 'created_at_ms', 'createdAtMs'),
        updatedAtMs: pickNum(o, 'updated_at_ms', 'updatedAtMs'),
    };
}

export async function fetchV2AgentRoomsDirectory(signal?: AbortSignal): Promise<V2AgentRoomsDirectory> {
    const res = await api<Obj>('/api/agent-rooms', { signal });
    const roleTemplates = mapObjList<V2RoleTemplate>(pickArr(res, 'roleTemplates', 'role_templates'), t => {
        const id = String(t.id ?? '');
        if (!id) return null;
        const toolPack = pickObj(t, 'tool_pack');
        const rawTools = pickArr(t, 'suggested_tools', 'suggestedTools') ?? (toolPack ? pickArr(toolPack, 'tools') : undefined) ?? [];
        return {
            id,
            name: String(t.name ?? t.title ?? id),
            description: pickStr(t, 'description'),
            role: pickStr(t, 'role'),
            systemPrompt: pickStr(t, 'system_prompt', 'prompt'),
            suggestedTools: rawTools.map(String).filter(Boolean),
        };
    });
    const executionBackends = mapObjList<V2ExecutionBackendOption>(pickArr(res, 'executionBackends', 'execution_backends'), b => {
        const id = String(b.id ?? '');
        return id ? {
            id,
            displayName: String(b.display_name ?? b.displayName ?? id),
            kind: b.kind === 'builtin' ? 'builtin' : 'external_cli',
            installed: b.installed !== false,
        } : null;
    });
    return {
        hostId: String(res.host_id ?? res.hostId ?? 'local'),
        rooms: (pickArr(res, 'rooms') ?? []).map(parseRoomItem).filter((r): r is V2AgentRoom => !!r),
        experts: (pickArr(res, 'experts') ?? []).map(parseExpertItem).filter((e): e is V2Expert => !!e),
        roleTemplates,
        executionBackends,
    };
}

export async function upsertV2Expert(
    input: {
        id?: string;
        expectedRevision?: number;
        defaults?: Record<string, unknown>;
        name: string;
        role?: string;
        description?: string;
        systemPrompt?: string;
        modelOverride?: string | null;
        allowedTools?: string[];
        subagentCallable?: boolean;
        color?: string;
        executionBackend?: string | null;
        defaultWorkspaceMode?: 'inherit' | 'worktree' | null;
        defaultVerifyCmd?: string | null;
    },
    signal?: AbortSignal,
): Promise<V2AgentRoomsDirectory> {
    const payload = {
        command: {
            type: 'configure_agent',
            input: {
                ...(input.id ? { id: input.id, expert_id: input.id } : {}),
                expected_agent_revision: input.expectedRevision,
                name: input.name.trim(),
                role: input.role?.trim() || 'specialist',
                description: input.description?.trim() ?? '',
                system_prompt: input.systemPrompt?.trim() ?? '',
                ...(input.modelOverride !== undefined
                    ? { model_override: input.modelOverride?.trim() ? input.modelOverride.trim() : null }
                    : {}),
                ...(input.executionBackend !== undefined
                    ? { execution_backend: input.executionBackend?.trim() ? input.executionBackend.trim() : null }
                    : {}),
                ...(input.defaultWorkspaceMode !== undefined
                    ? { default_workspace_mode: input.defaultWorkspaceMode || null }
                    : {}),
                ...(input.defaultVerifyCmd !== undefined
                    ? { default_verify_cmd: input.defaultVerifyCmd?.trim() ? input.defaultVerifyCmd.trim() : null }
                    : {}),
                allowed_tools: input.allowedTools ?? [],
                defaults: {
                    ...input.defaults,
                    systemPrompt: input.systemPrompt?.trim() ?? '',
                    allowedTools: input.allowedTools ?? [],
                    subagentCallable: input.subagentCallable ?? true,
                },
                ...(input.color ? { color: input.color } : {}),
            },
        },
    };
    await postJson('/api/agent-rooms', payload, signal);
    return fetchV2AgentRoomsDirectory(signal);
}

export async function deleteV2Expert(expertId: string, signal?: AbortSignal): Promise<V2AgentRoomsDirectory> {
    try {
        await api(`/api/agent-rooms/experts/${encodeURIComponent(expertId)}`, { method: 'DELETE', signal });
    } catch (cause) {
        if (cause instanceof ApiError && (cause.status === 404 || cause.status === 405)) {
            await postJson('/api/agent-rooms', { command: { type: 'delete_agent', input: { id: expertId, expert_id: expertId } } }, signal);
        } else {
            throw cause;
        }
    }
    return fetchV2AgentRoomsDirectory(signal);
}

export interface V2WorkspaceDirectoryEntry { name: string; path: string; isRoot: boolean; }

export interface V2WorkspaceDirectoryListing {
    path: string | null;
    parent: string | null;
    entries: V2WorkspaceDirectoryEntry[];
    sharedRootDirs: string[];
    defaultWorkspaceDir: string;
    isScratchWorkspace: boolean;
    recentWorkspaces: string[];
}

export async function listV2WorkspaceDirectories(path?: string | null, signal?: AbortSignal): Promise<V2WorkspaceDirectoryListing> {
    const query = path?.trim() ? `?path=${encodeURIComponent(path.trim())}` : '';
    const res = await api<Obj>(`/api/workspace/directories${query}`, { signal });
    return {
        path: pickStr(res, 'path') ?? null,
        parent: pickStr(res, 'parent') ?? null,
        entries: mapObjList(res.entries, e => {
            const p = String(e.path ?? '');
            return p ? { name: String(e.name ?? ''), path: p, isRoot: e.is_root === true } : null;
        }),
        sharedRootDirs: (pickArr(res, 'shared_root_dirs') ?? []).map(String),
        defaultWorkspaceDir: pickStr(res, 'default_workspace_dir') ?? '',
        isScratchWorkspace: res.is_scratch_workspace === true,
        recentWorkspaces: (pickArr(res, 'recent_workspaces') ?? []).map(String),
    };
}

export async function updateV2ConversationWorkspace(
    conversationId: string,
    workspaceRoot: string,
): Promise<{ workspaceRoot: string; isScratchWorkspace: boolean }> {
    const res = await patchJson<Obj>(`${conversationUrl(conversationId)}/workspace`, { workspace_root: workspaceRoot });
    return {
        workspaceRoot: pickStr(res, 'workspace_root') ?? workspaceRoot,
        isScratchWorkspace: res.is_scratch_workspace === true,
    };
}

export async function listV2ConversationArtifacts(conversationId: string, signal?: AbortSignal): Promise<V2Artifact[]> {
    return orOn404(async () => {
        const res = await api<Obj>(`${conversationUrl(conversationId)}/artifacts`, { signal });
        const raw = pickArr(res, 'artifacts', 'items') ?? (Array.isArray(res) ? (res as unknown[]) : []);
        return mapObjList(raw, (entry, idx) => {
            const item = pickObj(entry, 'item') ?? entry;
            const createdMs = firstNum(item.createdAtMs, item.created_at_ms, entry.createdAtMs, entry.created_at_ms);
            const identityObj = pickObj(item, 'identity');
            return {
                id: String(entry.id ?? item.id ?? item.artifact_id ?? item.artifactId ?? identityObj?.surface_id ?? (entry.seq != null ? `art-seq-${entry.seq}-${idx}` : `art-${idx}`)),
                title: String(item.title ?? item.name ?? item.filename ?? item.path ?? entry.title ?? entry.name ?? entry.path ?? item.summary ?? `Artifact ${idx + 1}`),
                kind: String(entry.kind ?? item.kind ?? item.type ?? 'file'),
                path: firstString(item.path, entry.path),
                mimeType: firstString(item.mimeType, item.mime_type, entry.mimeType, entry.mime_type),
                size: firstNum(item.size, item.byte_count, item.size_bytes, entry.size),
                content: firstString(item.content, item.text, entry.content),
                preview: firstString(item.preview, item.summary, entry.preview, entry.summary),
                createdAt: firstString(item.createdAt, item.created_at, entry.createdAt, entry.created_at) ??
                    (createdMs !== undefined ? new Date(createdMs).toLocaleString() : undefined),
                messageId: firstString(item.messageId, item.message_id, entry.messageId, entry.message_id),
            };
        });
    }, []);
}

export async function searchV2ConversationRecall(
    conversationId: string,
    query: string,
    signal?: AbortSignal,
): Promise<V2RecallHit[]> {
    const trimmed = query.trim();
    if (!trimmed) return [];
    const res = await postJson<Obj>(`${conversationUrl(conversationId)}/recall`, { query: trimmed }, signal);
    return mapObjList(pickArr(res, 'hits', 'matches', 'events', 'results'), (item, idx) => {
        const payload = pickObj(item, 'payload') ?? item;
        const snippet = String(item.snippet ?? item.text ?? payload.text ?? payload.content ?? payload.summary ?? '');
        if (!snippet) return null;
        const seq = pickNum(item, 'seq');
        const createdMs = pickNum(item, 'createdAtMs', 'created_at_ms');
        return {
            messageId: String(item.messageId ?? item.message_id ?? item.id ?? (seq != null ? `msg-${seq}` : `hit-${idx}`)),
            seq,
            ordinal: pickNum(item, 'message_ordinal') ?? seq ?? idx + 1,
            role: String(item.role ?? payload.role ?? item.kind ?? 'message'),
            snippet,
            timestamp: pickStr(item, 'createdAt', 'created_at') ?? (createdMs !== undefined ? new Date(createdMs).toLocaleString() : undefined),
        };
    });
}

export async function searchV2Documents(query: string, signal?: AbortSignal): Promise<V2DocumentSearchHit[]> {
    const trimmed = query.trim();
    if (!trimmed) return [];
    const res = await postJson<Obj>('/api/documents/search', { query: trimmed }, signal);
    const hits: V2DocumentSearchHit[] = [];
    const seen = new Set<string>();
    const pushDocs = (arr: unknown, defaultKind: V2DocumentSearchHit['kind']) => {
        if (!Array.isArray(arr)) return;
        arr.forEach((item, i) => {
            const o = asObj(item);
            if (!o) return;
            const kind: V2DocumentSearchHit['kind'] =
                o.kind === 'memory' || o.kind === 'file' || o.kind === 'document' ? o.kind : defaultKind;
            const id = String(o.id ?? o.chunk_id ?? o.path ?? `${kind}-${i}`);
            const dedupeKey = `${kind}:${id}`;
            if (seen.has(dedupeKey)) return;
            seen.add(dedupeKey);
            hits.push({
                id,
                kind,
                title: String(o.title ?? o.source_name ?? o.name ?? o.path ?? `Match ${i + 1}`),
                snippet: pickStr(o, 'snippet', 'content', 'text'),
                path: pickStr(o, 'path', 'location'),
                sourceId: pickStr(o, 'source_id', 'sourceId'),
                score: pickNum(o, 'score'),
            });
        });
    };
    pushDocs(res.documents, 'document');
    pushDocs(res.chunks, 'document');
    pushDocs(res.results, 'document');
    pushDocs(res.memory, 'memory');
    pushDocs(res.files, 'file');
    return hits;
}

export async function indexV2DataSource(
    sourceId: string,
    signal?: AbortSignal,
): Promise<{ ok: boolean; indexedChunks?: number; message?: string }> {
    const res = await postJson<Obj>(`/api/data-sources/${encodeURIComponent(sourceId)}/index`, {}, signal);
    return {
        ok: res.ok !== false,
        indexedChunks: pickNum(res, 'indexed_chunks', 'indexedChunks', 'chunks'),
        message: pickStr(res, 'message'),
    };
}

const VALID_PLAN_STATUSES = new Set<V2ConversationPlan['status']>([
    'draft', 'proposed', 'pending', 'awaiting_approval', 'approved', 'rejected', 'executing', 'completed',
]);

function parsePlanResponse(raw: unknown): V2ConversationPlan {
    const o = asObj(raw) ?? {};
    const inner = pickObj(o, 'plan') ?? o;
    const enabled = Boolean(o.enabled ?? o.planMode ?? o.plan_mode ?? inner.enabled ?? false);
    const statusRaw = String(inner.status ?? o.status ?? (enabled ? 'draft' : 'idle')).toLowerCase();
    const mapped = statusRaw === 'pending_approval' ? 'awaiting_approval' : statusRaw;
    const status: V2ConversationPlan['status'] = VALID_PLAN_STATUSES.has(mapped as V2ConversationPlan['status'])
        ? (mapped as V2ConversationPlan['status'])
        : 'idle';
    const rawSteps = pickArr(inner, 'steps') ?? pickArr(o, 'steps') ?? [];
    const steps: V2ConversationPlanStep[] = rawSteps
        .map((s, idx): V2ConversationPlanStep | null => {
            if (typeof s === 'string') return { id: `step-${idx}`, title: s };
            const so = asObj(s);
            if (!so) return null;
            const title = String(so.title ?? so.description ?? so.step ?? so.content ?? '').trim();
            return title ? { id: pickStr(so, 'id') ?? `step-${idx}`, title, status: pickStr(so, 'status'), detail: pickStr(so, 'detail') } : null;
        })
        .filter((s): s is V2ConversationPlanStep => s !== null);
    return {
        enabled,
        status,
        summary: firstString(inner.summary, inner.title, o.summary, o.title),
        markdown: firstString(inner.markdown, inner.content, o.markdown),
        steps,
        updatedAt: pickStr(inner, 'updatedAt', 'updated_at'),
    };
}

export async function getV2ConversationPlan(conversationId: string, signal?: AbortSignal): Promise<V2ConversationPlan> {
    return orOn404(
        async () => parsePlanResponse(await api<Obj>(`${conversationUrl(conversationId)}/plan`, { signal })),
        { enabled: false, status: 'idle', steps: [] },
    );
}

export async function updateV2ConversationPlan(
    conversationId: string,
    payload: { enabled?: boolean; action?: 'enable' | 'disable' | 'approve' | 'reject' | 'clear'; feedback?: string },
    signal?: AbortSignal,
): Promise<V2ConversationPlan> {
    const res = await postJson<Obj>(
        `${conversationUrl(conversationId)}/plan`,
        {
            ...(payload.enabled !== undefined ? { enabled: payload.enabled, plan_mode: payload.enabled } : {}),
            ...(payload.action ? { action: payload.action } : {}),
            ...(payload.feedback ? { feedback: payload.feedback } : {}),
        },
        signal,
    );
    return parsePlanResponse(res);
}

function normalizeSubagentTaskStatus(rawStatus: unknown): V2SubagentTask['status'] {
    const st = String(rawStatus ?? '').trim().toLowerCase();
    if (st === 'completed' || st === 'done' || st === 'succeeded' || st === 'finished') return 'completed';
    if (st === 'failed' || st === 'error' || st === 'interrupted') return 'failed';
    if (st === 'cancelled' || st === 'canceled' || st === 'stopped') return 'cancelled';
    if (st === 'waiting' || st === 'waiting_input' || st === 'waiting_for_input') return 'waiting';
    if (st === 'running' || st === 'in_progress' || st === 'executing' || st === 'active' || st === 'working' || st === 'started') return 'running';
    return 'queued';
}

function parseSubagentTask(raw: unknown, idx = 0): V2SubagentTask | null {
    const o = asObj(raw);
    if (!o) return null;
    const id = String(o.id ?? o.task_id ?? o.taskId ?? o.subagent_id ?? o.call_id ?? o.callId ?? `task-${idx}`).trim();
    const title = String(o.title ?? o.label ?? o.name ?? o.content ?? o.subject ?? o.task ?? o.goal ?? o.prompt ?? '').trim();
    if (!id || !title) return null;
    const updatedAtMs = pickNum(o, 'updated_at_ms', 'updatedAtMs');
    return {
        id,
        parentId: pickNonBlank(o, 'parent_task_id', 'parentTaskId', 'parent_id', 'parentId'),
        title,
        status: normalizeSubagentTaskStatus(o.status ?? o.state),
        kind: pickStr(o, 'kind', 'type'),
        agent: pickStr(o, 'agent', 'expert', 'role'),
        detail: pickStr(o, 'detail', 'summary', 'message'),
        progress: pickNum(o, 'progress'),
        updatedAt: pickStr(o, 'updated_at', 'updatedAt') ?? (updatedAtMs !== undefined ? new Date(updatedAtMs).toLocaleTimeString() : undefined),
        childSessionId: pickNonBlank(o, 'child_session_id', 'childSessionId'),
        worktreePath: pickNonBlank(o, 'worktree_path', 'worktreePath'),
        branch: pickNonBlank(o, 'branch'),
        activeTool: pickNonBlank(o, 'active_tool', 'activeTool'),
        steps: pickNum(o, 'steps'),
        updatedAtMs,
        executionBackend: pickTrim(o, 'execution_backend', 'executionBackend'),
        resolvedModel: pickTrim(o, 'resolved_model', 'resolvedModel', 'model'),
        reasoningEffort: pickTrim(o, 'reasoning_effort', 'reasoningEffort'),
    };
}

function parseTaskList(rows: unknown[]): V2SubagentTask[] {
    return rows.map(parseSubagentTask).filter((task): task is V2SubagentTask => task !== null);
}

export function isActiveBackgroundTask(task: V2SubagentTask): boolean {
    return task.kind?.toLowerCase() !== 'todo' &&
        (task.status === 'running' || task.status === 'queued' || task.status === 'waiting');
}

export async function subscribeV2ConversationTasks(
    conversationId: string,
    afterCursor: number,
    onTasks: (tasks: V2SubagentTask[], cursor: number) => void,
    signal: AbortSignal,
): Promise<void> {
    // Supplying afterCursor selects Core's full task_list_v1 projection on every update.
    const response = await openCheckedResponse(`${conversationUrl(conversationId)}/tasks/events?afterCursor=${afterCursor}`, {
        method: 'GET',
        signal,
        headers: { Accept: 'text/event-stream, application/json' },
    }, true);
    if (!response) return;

    function applyProjection(event: Record<string, unknown>) {
        const owner = event.conversationId ?? event.conversation_id;
        if (signal.aborted || (owner != null && owner !== conversationId)) return;
        const projection = event.taskProjection ?? event.task_projection ?? event.projection;
        const nested = projection as Record<string, unknown> | undefined;
        if (nested?.session_id != null && nested.session_id !== conversationId) return;
        const rows = event.tasks ?? nested?.tasks ?? event.items ?? nested?.items;
        const todos = event.todos ?? nested?.todos;
        const todoRows = Array.isArray(todos) ? todos : (todos as { todos?: unknown })?.todos;
        if (!Array.isArray(rows) && !Array.isArray(todoRows)) return;
        const tasks = Array.isArray(rows) ? parseTaskList(rows) : [];
        // Session todos can be wrapped separately when only durable tasks are in the list.
        if (Array.isArray(todoRows) && !tasks.some(task => task.kind === 'todo')) {
            for (const todo of parseTaskList(todoRows)) {
                tasks.push({ ...todo, kind: 'todo' });
            }
        }
        const cursor = event.cursor;
        onTasks(tasks, typeof cursor === 'number' && Number.isSafeInteger(cursor) && cursor >= 0
            ? cursor
            : afterCursor);
    }

    if (response.headers.get('content-type')?.includes('application/json')) {
        applyProjection(await response.json());
        return;
    }
    await readSseFrames(response, frame => {
        const event = parseSseEvent(frame);
        if (event) applyProjection(event);
    });
}

export async function stopV2ConversationTask(conversationId: string, taskId: string, signal?: AbortSignal): Promise<void> {
    await postJson(`${conversationUrl(conversationId)}/tasks/${encodeURIComponent(taskId)}/stop`, { task_id: taskId }, signal);
}

function parseWorktreeItem(raw: unknown, idx: number): V2GitWorktree | null {
    const o = asObj(raw);
    if (!o) return null;
    const path = String(o.path ?? o.worktree ?? '').trim();
    const rawBranch = pickTrim(o, 'branch', 'ref', 'name') ?? '';
    const detached = o.detached === true || !rawBranch || rawBranch === '(detached)' || rawBranch === 'detached';
    const branch = rawBranch || '(detached)';
    if (!path && !rawBranch) return null;
    return {
        id: String(o.id ?? path ?? `${branch}-${idx}`),
        path: path || branch,
        branch,
        head: pickStr(o, 'head', 'commit'),
        isMain: o.is_main === true || o.isMain === true || o.main === true,
        detached,
        locked: o.locked === true,
        prunable: o.prunable === true,
        dirty: o.dirty === true,
        status: pickStr(o, 'status'),
    };
}

export async function listV2WorkspaceWorktrees(signal?: AbortSignal): Promise<{ isRepository: boolean; worktrees: V2GitWorktree[] }> {
    return orOn404(async () => {
        const res = await api<Obj>('/api/workspace/worktrees', { signal });
        const raw = pickArr(res, 'worktrees', 'items') ?? (Array.isArray(res) ? (res as unknown[]) : []);
        return { isRepository: res.isRepository !== false, worktrees: raw.map(parseWorktreeItem).filter((w): w is V2GitWorktree => !!w) };
    }, { isRepository: false, worktrees: [] });
}

async function postWorktreeAction(body: Obj, signal?: AbortSignal): Promise<{ ok: boolean; message?: string; raw: Obj }> {
    const raw = await postJson<Obj>('/api/workspace/worktrees', body, signal);
    return { ok: raw.ok !== false, message: pickStr(raw, 'message', 'stdout'), raw };
}

export async function createV2WorkspaceWorktree(
    payload: { branch: string; path?: string; baseRef?: string },
    signal?: AbortSignal,
): Promise<{ ok: boolean; message?: string; worktree?: V2GitWorktree | null }> {
    const { ok, raw } = await postWorktreeAction({
        action: 'create',
        branch: payload.branch.trim(),
        ...(payload.path?.trim() ? { path: payload.path.trim() } : {}),
        ...(payload.baseRef?.trim() ? { base_ref: payload.baseRef.trim(), baseRef: payload.baseRef.trim() } : {}),
    }, signal);
    return { ok, message: pickStr(raw, 'message'), worktree: parseWorktreeItem(raw.worktree, 0) };
}

export async function integrateV2WorkspaceWorktree(
    worktree: Pick<V2GitWorktree, 'id' | 'path' | 'branch'>,
    signal?: AbortSignal,
): Promise<{ ok: boolean; message?: string }> {
    const { ok, message } = await postWorktreeAction({ action: 'integrate', id: worktree.id, path: worktree.path, branch: worktree.branch }, signal);
    return { ok, message };
}

export async function removeV2WorkspaceWorktree(
    worktree: Pick<V2GitWorktree, 'id' | 'path' | 'branch'>,
    force = false,
    signal?: AbortSignal,
): Promise<{ ok: boolean; message?: string }> {
    const { ok, message } = await postWorktreeAction({ action: 'remove', id: worktree.id, path: worktree.path, branch: worktree.branch, force }, signal);
    return { ok, message };
}

function firstRecord(value: unknown): Obj | null {
    return Array.isArray(value) ? (value.map(asObj).find(Boolean) ?? null) : asObj(value);
}

const ACTIVE_OBSERVE_STATUSES = new Set([
    'running', 'streaming', 'working', 'waiting_permission', 'waiting_input', 'waiting_for_input',
]);

function parseTurnObservation(raw: unknown): V2TurnObservation {
    const outer = asObj(raw) ?? {};
    const o = pickObj(outer, 'result') ?? outer;
    const status = String(o.status ?? o.state ?? o.phase ?? '').toLowerCase();
    const toolCalls = parseV2ToolCalls(o.toolCalls ?? o.tool_calls, 'obs-tool');
    const rawPerm = ['pendingPermission', 'pending_permission', 'pendingPermissions', 'pending_permissions', 'permissions']
        .map(k => firstRecord(o[k])).find(Boolean) ?? null;
    const pendingPermission = rawPerm ? parsePermissionPrompt(rawPerm) : null;
    const rawQ = ['pendingQuestion', 'pending_question', 'pendingQuestions', 'pending_questions', 'questions']
        .map(k => firstRecord(o[k])).find(Boolean) ?? null;
    const pendingQuestion = rawQ ? parseUserQuestion(rawQ) : null;
    const needsResponse = o.needsResponse === true || o.needs_response === true || Boolean(pendingPermission) || Boolean(pendingQuestion);
    const active = o.active === true || o.running === true || o.in_progress === true || o.inProgress === true ||
        needsResponse || ACTIVE_OBSERVE_STATUSES.has(status);
    return {
        active,
        needsResponse,
        status: status || undefined,
        runId: pickStr(o, 'run_id', 'runId'),
        text: pickStr(o, 'text', 'partial_text', 'content'),
        reasoning: pickStr(o, 'reasoning', 'partial_reasoning'),
        toolCalls: toolCalls.length ? toolCalls : undefined,
        pendingPermission,
        pendingQuestion,
        usage: parseV2TokenUsage(o.usage),
        step: pickStr(o, 'step', 'current_step'),
    };
}

export async function observeV2ConversationProgress(
    conversationId: string,
    signal?: AbortSignal,
): Promise<V2TurnObservation> {
    let progressObs: V2TurnObservation | null = null;
    try {
        const res = await api<Record<string, unknown>>(`${conversationUrl(conversationId)}/progress`, { signal });
        progressObs = parseTurnObservation(res);
        if (!progressObs.needsResponse || progressObs.pendingPermission || progressObs.pendingQuestion) {
            return progressObs;
        }
    } catch (cause) {
        if (signal?.aborted) throw cause;
        if (!(cause instanceof ApiError && cause.status === 404)) {
            progressObs = null;
        }
    }
    try {
        const res = await api<Record<string, unknown>>(`${conversationUrl(conversationId)}/observe`, { signal });
        const observeObs = parseTurnObservation(res);
        if (!progressObs) return observeObs;
        return {
            ...progressObs,
            ...observeObs,
            active: progressObs.active || observeObs.active,
            needsResponse: progressObs.needsResponse || observeObs.needsResponse,
            pendingPermission: observeObs.pendingPermission ?? progressObs.pendingPermission ?? null,
            pendingQuestion: observeObs.pendingQuestion ?? progressObs.pendingQuestion ?? null,
            toolCalls: observeObs.toolCalls?.length ? observeObs.toolCalls : progressObs.toolCalls,
            text: observeObs.text ?? progressObs.text,
            reasoning: observeObs.reasoning ?? progressObs.reasoning,
            usage: observeObs.usage ?? progressObs.usage,
        };
    } catch (cause) {
        if (!progressObs || signal?.aborted) throw cause;
        return progressObs;
    }
}

export async function streamV2ConversationObserve(
    conversationId: string,
    callbacks: V2StreamCallbacks & { onSnapshot?: (obs: V2TurnObservation) => void },
    signal?: AbortSignal,
): Promise<void> {
    const response = await openCheckedResponse(`${conversationUrl(conversationId)}/observe`, {
        method: 'GET',
        signal,
        headers: { Accept: 'text/event-stream, application/json' },
    }, true);
    if (!response) return;
    const contentType = response.headers.get('content-type') ?? '';
    if (contentType.includes('application/json')) {
        // Polling fallback when /observe returns JSON snapshots instead of SSE
        let obs = parseTurnObservation(await response.json());
        callbacks.onSnapshot?.(obs);
        while (obs.active && !signal?.aborted) {
            await sleepWithAbort(900, signal);
            if (signal?.aborted) break;
            obs = await observeV2ConversationProgress(conversationId, signal);
            callbacks.onSnapshot?.(obs);
        }
        if (!obs.active) {
            callbacks.onTurnCompleted?.(obs.text, obs.usage ?? undefined);
        }
        return;
    }

    await readSseFrames(response, frame => dispatchV2StreamFrame(frame, callbacks, true));
}

export async function getV2BrowserState(signal?: AbortSignal): Promise<V2BrowserState> {
    try {
        const res = await api<Obj>('/api/native-browser/status', { signal });
        return {
            managedAvailable: Boolean(res.managed_available ?? res.managedAvailable ?? res.available ?? false),
            managedConnected: Boolean(res.managed_connected ?? res.managedConnected ?? res.running ?? false),
            nativeConnected: Boolean(res.native_connected ?? res.nativeConnected ?? res.connected ?? false),
            previewUrl: pickStr(res, 'preview_url', 'previewUrl'),
            pages: mapObjList(pickArr(res, 'pages', 'tabs'), (p, idx) => ({
                id: String(p.id ?? p.page_id ?? `page-${idx}`),
                title: String(p.title ?? p.url ?? 'Page'),
                url: String(p.url ?? ''),
                active: p.active === true,
            })),
        };
    } catch {
        return { managedAvailable: false, managedConnected: false, nativeConnected: false, pages: [] };
    }
}

export type V2ConversationPhase = 'idle' | 'running' | 'waiting_interaction' | 'cancelling' | 'failed';

export function isActiveConversationPhase(phase: V2ConversationPhase): boolean {
    return phase === 'running' || phase === 'waiting_interaction' || phase === 'cancelling';
}

export interface V2ConversationControlState {
    draft_text: string;
    draft_attachments: V2Attachment[];
    draft_experts?: V2Expert[];
    permission_profile: V2PermissionProfile;
    plan_mode: boolean;
    projection_cursor: number;
    model_override?: string | null;
    reasoning_effort?: string | null;
    active_toolset_ids?: string[];
    updated_at_ms: number;
}

export interface V2ConversationControlPatch {
    draft_text?: string;
    draft_attachments?: V2Attachment[];
    draft_experts?: V2Expert[];
    permission_profile?: V2PermissionProfile;
    plan_mode?: boolean;
    projection_cursor?: number;
    model_override?: string | null;
    reasoning_effort?: string | null;
    active_toolset_ids?: string[];
}

export interface V2RuntimePendingInteraction {
    kind: 'approval' | 'user_question' | 'device_tool';
    request_id: string;
    conversation_id: string;
    tool_name?: string;
    reason?: string;
    risk_level?: 'normal' | 'high';
    allow_session_grant?: boolean;
    target_preview?: string;
    suggested_prefix?: string | null;
    arguments?: unknown;
    question?: string;
    options?: string[];
    expires_at_ms?: number;
}

export interface V2LiveTurnSnapshot {
    run_id: string;
    model: string;
    text: string;
    reasoning: string;
    tool_calls: Array<{
        call_id: string;
        name: string;
        arguments?: unknown;
        status: 'running' | 'completed' | 'failed';
        is_error?: boolean;
        summary?: string;
        started_at_ms?: number;
        finished_at_ms?: number;
    }>;
    ui_surfaces: unknown[];
    expert_replies: unknown[];
    execution_backend?: string | null;
    reply_attribution?: ReplyAttribution | null;
    replyAttribution?: ReplyAttribution | null;
    compaction_notice?: string | null;
    usage?: V2TokenUsage;
    stage?: string | null;
    stage_detail?: string | null;
    step_count?: number | null;
    stage_timeline?: V2StageTimelineEntry[];
    started_at_ms: number;
    updated_at_ms: number;
}

export interface V2QueuedMessageItem {
    id: string;
    content: string;
    mode: 'queue' | 'steer' | string;
    created_at_ms: number;
}

export interface V2ConversationRuntimeSnapshot {
    schema_version: number;
    conversation_id: string;
    revision: number;
    phase: V2ConversationPhase;
    active_run_id?: string | null;
    live_turn?: V2LiveTurnSnapshot | null;
    pending_interactions: V2RuntimePendingInteraction[];
    control: V2ConversationControlState;
    queued_messages?: V2QueuedMessageItem[];
    background_tasks: V2SubagentTask[];
    last_error?: string | null;
    last_error_detail?: CanonicalError | null;
    updated_at_ms: number;
}

export async function enqueueV2ConversationMessage(
    conversationId: string,
    content: string,
    mode: 'queue' | 'steer' = 'queue',
): Promise<{ ok: boolean; item: V2QueuedMessageItem; queued_messages: V2QueuedMessageItem[]; cancelled_active: boolean }> {
    return api(`/api/chat/conversations/${encodeURIComponent(conversationId)}/queue`, {
        method: 'POST',
        body: JSON.stringify({ content, mode }),
    });
}

export async function steerV2QueuedMessageNow(
    conversationId: string,
    itemId: string,
): Promise<{ ok: boolean; item: V2QueuedMessageItem; queued_messages: V2QueuedMessageItem[]; cancelled_active: boolean }> {
    return api(`/api/chat/conversations/${encodeURIComponent(conversationId)}/queue/${encodeURIComponent(itemId)}/steer`, {
        method: 'POST',
        body: JSON.stringify({}),
    });
}

export async function removeV2QueuedMessage(
    conversationId: string,
    itemId: string,
): Promise<{ ok: boolean; removed: boolean; queued_messages: V2QueuedMessageItem[] }> {
    return api(`/api/chat/conversations/${encodeURIComponent(conversationId)}/queue/${encodeURIComponent(itemId)}`, {
        method: 'DELETE',
    });
}

export async function popV2QueuedMessage(
    conversationId: string,
): Promise<{ ok: boolean; item: V2QueuedMessageItem | null; queued_messages: V2QueuedMessageItem[] }> {
    return api(`/api/chat/conversations/${encodeURIComponent(conversationId)}/queue/pop`, {
        method: 'POST',
        body: JSON.stringify({}),
    });
}

export function extractPendingInteractionsFromSnapshot(
    snapshot: V2ConversationRuntimeSnapshot | null | undefined,
): { permissions: V2PermissionPrompt[]; questions: V2UserQuestion[] } {
    const permissions: V2PermissionPrompt[] = [];
    const questions: V2UserQuestion[] = [];
    for (const item of snapshot?.pending_interactions ?? []) {
        const o = asObj(item);
        if (!o || !item?.request_id) continue;
        if (item.kind === 'approval') {
            const p = parsePermissionPrompt({ ...o, arguments: o.arguments ?? {} });
            if (p) permissions.push(p);
        } else if (item.kind === 'user_question') {
            const q = parseUserQuestion(o);
            if (q) questions.push(q);
        }
    }
    return { permissions, questions };
}

export interface V2ExecutionBackendUsageBucket {
    id: string;
    group: string;
    window: string;
    remaining_percent: number;
    reset_time?: string | null;
}

export interface V2ExecutionBackendUsageQuota {
    available: boolean;
    source?: string;
    plan_type?: string | null;
    allowed?: boolean;
    limit_reached?: boolean;
    used_percent?: number | null;
    remaining_percent?: number | null;
    window_seconds?: number | null;
    reset_after_seconds?: number | null;
    has_credits?: boolean;
    unlimited?: boolean;
    credits_balance?: string | null;
    summary?: string | null;
    buckets?: V2ExecutionBackendUsageBucket[];
    error?: string | null;
}

export interface V2ExecutionBackendModelOption {
    id: string;
    display_name: string;
    is_default?: boolean;
    supports_reasoning?: boolean;
    reasoning_efforts?: string[];
    default_reasoning_effort?: string | null;
    context_window?: number | null;
}

export interface V2ExecutionBackendInstallCommand {
    via: string;
    command: string;
}

export interface V2ExecutionBackendUsageItem {
    id: string;
    display_name: string;
    available: boolean;
    version?: string | null;
    default_model_id?: string | null;
    default_reasoning_effort?: string | null;
    models?: V2ExecutionBackendModelOption[];
    install_commands?: V2ExecutionBackendInstallCommand[];
    usage_quota?: V2ExecutionBackendUsageQuota | null;
}

export async function getV2ExecutionBackendsUsage(
    refresh = false,
    signal?: AbortSignal,
): Promise<V2ExecutionBackendUsageItem[]> {
    const query = refresh ? '?refresh=1' : '';
    const raw = await api<{ backends?: V2ExecutionBackendUsageItem[] }>(
        `/api/execution-backends/usage${query}`,
        { signal },
    );
    return Array.isArray(raw?.backends) ? raw.backends : [];
}

export async function getV2ConversationRuntimeSnapshot(
    conversationId: string,
    signal?: AbortSignal,
): Promise<V2ConversationRuntimeSnapshot> {
    const raw = await api<Record<string, unknown>>(
        `${conversationUrl(conversationId)}/runtime-snapshot`,
        { signal },
    );
    return parseRuntimeSnapshot(conversationId, raw);
}

export async function patchV2ConversationRuntimeState(
    conversationId: string,
    patch: V2ConversationControlPatch,
    signal?: AbortSignal,
    keepalive = false,
): Promise<V2ConversationRuntimeSnapshot> {
    const body = JSON.stringify(patch);
    const raw = await api<Record<string, unknown>>(
        `${conversationUrl(conversationId)}/runtime-state`,
        {
            method: 'PATCH',
            body,
            keepalive: keepalive && new Blob([body]).size <= 64 * 1024,
            signal,
        },
    );
    return parseRuntimeSnapshot(conversationId, raw);
}

export function parseRuntimeSnapshot(fallbackConversationId: string, raw: Obj): V2ConversationRuntimeSnapshot {
    const ctrlRaw = pickObj(raw, 'control') ?? {};
    const rawPhase = String(raw.phase ?? 'idle');
    const phase: V2ConversationPhase =
        rawPhase === 'running' || rawPhase === 'waiting_interaction' || rawPhase === 'cancelling' || rawPhase === 'failed'
            ? rawPhase
            : 'idle';
    const pending_interactions = mapObjList<V2RuntimePendingInteraction>(pickArr(raw, 'pending_interactions'), o => {
        const request_id = String(o.request_id ?? '').trim();
        if (!request_id || (o.kind !== 'approval' && o.kind !== 'user_question' && o.kind !== 'device_tool')) return null;
        return {
            kind: o.kind,
            request_id,
            conversation_id: String(o.conversation_id ?? fallbackConversationId),
            tool_name: pickStr(o, 'tool_name'),
            reason: pickStr(o, 'reason'),
            risk_level: parseRiskLevel(o.risk_level),
            allow_session_grant: pickBool(o, 'allow_session_grant'),
            target_preview: pickNonBlank(o, 'target_preview'),
            suggested_prefix: parseSuggestedPrefix(o.suggested_prefix ?? o.suggestedPrefix),
            arguments: o.arguments,
            question: pickStr(o, 'question'),
            options: Array.isArray(o.options) ? o.options.map(String) : undefined,
            expires_at_ms: pickNum(o, 'expires_at_ms'),
        };
    });
    const lt = pickObj(raw, 'live_turn');
    const live_turn: V2LiveTurnSnapshot | null = lt
        ? (() => {
              const timeline = parseV2StageTimeline(lt.stage_timeline ?? lt.stageTimeline);
              return {
                  ...(lt as unknown as V2LiveTurnSnapshot),
                  reply_attribution: parseReplyAttribution(lt.reply_attribution ?? lt.replyAttribution) ?? null,
                  stage: pickTrim(lt, 'stage') ?? null,
                  stage_detail: pickTrim(lt, 'stage_detail', 'stageDetail') ?? null,
                  step_count: pickNonNegInt(lt, 'step_count', 'stepCount') ?? null,
                  stage_timeline: timeline.length ? timeline : undefined,
              };
          })()
        : null;
    const queued_messages = mapObjList<V2QueuedMessageItem>(
        pickArr(raw, 'queued_messages', 'queuedMessages'),
        o => {
            const id = pickStr(o, 'id')?.trim();
            const content = pickStr(o, 'content');
            if (!id || content === undefined) return null;
            return {
                id,
                content,
                mode: pickStr(o, 'mode') ?? 'queue',
                created_at_ms: pickNum(o, 'created_at_ms', 'createdAtMs') ?? 0,
            };
        },
    );
    const lastErrorDetail = parseCanonicalError(raw.last_error_detail) ?? null;
    return {
        schema_version: Number(raw.schema_version ?? 1),
        conversation_id: String(raw.conversation_id ?? fallbackConversationId),
        revision: Number(raw.revision ?? 0),
        phase,
        active_run_id: pickStr(raw, 'active_run_id') ?? null,
        live_turn,
        pending_interactions,
        control: {
            draft_text: pickStr(ctrlRaw, 'draft_text') ?? '',
            draft_attachments: Array.isArray(ctrlRaw.draft_attachments)
                ? ctrlRaw.draft_attachments.filter(item => typeof item?.name === 'string' && typeof item?.mimeType === 'string')
                : [],
            draft_experts: Array.isArray(ctrlRaw.draft_experts)
                ? ctrlRaw.draft_experts.map(parseExpertItem).filter((item): item is V2Expert => item !== null)
                : [],
            permission_profile: normalizeV2PermissionProfile(ctrlRaw.permission_profile),
            plan_mode: ctrlRaw.plan_mode === true,
            projection_cursor: Number(ctrlRaw.projection_cursor ?? 0),
            model_override: pickStr(ctrlRaw, 'model_override') ?? null,
            reasoning_effort: pickStr(ctrlRaw, 'reasoning_effort') ?? null,
            active_toolset_ids: Array.isArray(ctrlRaw.active_toolset_ids)
                ? ctrlRaw.active_toolset_ids.filter((item): item is string => typeof item === 'string' && item.trim().length > 0)
                : [],
            updated_at_ms: Number(ctrlRaw.updated_at_ms ?? 0),
        },
        queued_messages,
        background_tasks: parseTaskList(pickArr(raw, 'background_tasks', 'backgroundTasks') ?? []),
        last_error: pickStr(raw, 'last_error') ?? lastErrorDetail?.user_message ?? null,
        last_error_detail: lastErrorDetail,
        updated_at_ms: Number(raw.updated_at_ms ?? 0),
    };
}

/**
 * Deduplicates an incoming `/observe` text/reasoning delta against already-seeded
 * `live_turn` content when `/observe` replays initial output without a preceding
 * `stream_reset`.
 */
export function deduplicateSeededDelta(
    seededRemaining: string,
    delta: string,
): { append: string; remainingSeeded: string } {
    if (!delta) {
        return { append: '', remainingSeeded: seededRemaining };
    }
    if (!seededRemaining) {
        return { append: delta, remainingSeeded: '' };
    }
    if (seededRemaining.startsWith(delta)) {
        return { append: '', remainingSeeded: seededRemaining.slice(delta.length) };
    }
    if (delta.startsWith(seededRemaining)) {
        return { append: delta.slice(seededRemaining.length), remainingSeeded: '' };
    }
    const maxOverlap = Math.min(seededRemaining.length, delta.length) - 1;
    const minOverlap = 3;
    for (let len = maxOverlap; len >= minOverlap; len--) {
        if (seededRemaining.endsWith(delta.slice(0, len))) {
            return { append: delta.slice(len), remainingSeeded: '' };
        }
    }
    return { append: delta, remainingSeeded: '' };
}

export interface OrchestrationWorkItem {
    id: string;
    run_id: string;
    title: string;
    prompt?: string;
    role_kind: 'subagent' | 'expert';
    role?: 'subagent' | 'expert';
    expert_id?: string | null;
    expert_name?: string | null;
    backend: string;
    model?: string | null;
    status: string;
    workspace_mode: 'inherit' | 'worktree';
    branch?: string | null;
    worktree_path?: string | null;
    verify_cmd?: string | null;
    verify_output?: string | null;
    output_summary?: string | null;
    summary?: string | null;
    error?: string | null;
    created_at_ms?: number;
    started_at_ms?: number | null;
    finished_at_ms?: number | null;
    updated_at_ms: number;
}

export interface OrchestrationRun {
    id: string;
    conversation_id?: string | null;
    title: string;
    workspace_root: string;
    merge_policy: 'cautious' | 'allow_all' | string;
    max_concurrency?: number | null;
    status: string;
    work_item_ids?: string[];
    work_items: OrchestrationWorkItem[];
    created_at_ms: number;
    updated_at_ms: number;
}

export interface OrchestrationWorkDiff {
    ok?: boolean;
    work_id: string;
    branch?: string | null;
    worktree_path?: string | null;
    status?: string;
    git_status?: string;
    diff_stat?: string;
    diff_patch?: string;
    verify_output?: string | null;
    stat?: string;
    diff?: string;
    error?: string;
}

function parseOrchestrationWorkItem(o: Obj): OrchestrationWorkItem | null {
    const id = pickStr(o, 'id')?.trim() ?? '';
    if (!id) return null;
    const rawRole = (pickStr(o, 'role_kind', 'role') ?? 'subagent').trim().toLowerCase();
    const role_kind: 'subagent' | 'expert' = rawRole === 'expert' ? 'expert' : 'subagent';
    const rawWorkspaceMode = (pickStr(o, 'workspace_mode') ?? 'worktree').trim().toLowerCase();
    const output_summary = pickStr(o, 'output_summary', 'summary') ?? null;
    return {
        id,
        run_id: pickStr(o, 'run_id') ?? '',
        title: pickStr(o, 'title') ?? id,
        prompt: pickStr(o, 'prompt'),
        role_kind,
        role: role_kind,
        expert_id: pickStr(o, 'expert_id') ?? null,
        expert_name: pickStr(o, 'expert_name') ?? null,
        backend: pickStr(o, 'backend') ?? 'nola',
        model: pickStr(o, 'model') ?? null,
        status: pickStr(o, 'status') ?? 'queued',
        workspace_mode: rawWorkspaceMode === 'inherit' ? 'inherit' : 'worktree',
        branch: pickStr(o, 'branch') ?? null,
        worktree_path: pickStr(o, 'worktree_path') ?? null,
        verify_cmd: pickStr(o, 'verify_cmd') ?? null,
        verify_output: pickStr(o, 'verify_output') ?? null,
        output_summary,
        summary: output_summary,
        error: pickStr(o, 'error') ?? null,
        created_at_ms: pickNum(o, 'created_at_ms'),
        started_at_ms: pickNum(o, 'started_at_ms') ?? null,
        finished_at_ms: pickNum(o, 'finished_at_ms') ?? null,
        updated_at_ms: pickNum(o, 'updated_at_ms') ?? 0,
    };
}

function parseOrchestrationRun(raw: Obj): OrchestrationRun | null {
    const runObj = pickObj(raw, 'run') ?? raw;
    const id = pickStr(runObj, 'id')?.trim() ?? '';
    if (!id) return null;
    const rawItems = pickArr(raw, 'work_items') ?? pickArr(runObj, 'work_items') ?? [];
    const work_items = mapObjList(rawItems, parseOrchestrationWorkItem);
    const rawItemIds = pickArr(runObj, 'work_item_ids');
    return {
        id,
        conversation_id: pickStr(runObj, 'conversation_id') ?? null,
        title: pickStr(runObj, 'title') ?? id,
        workspace_root: pickStr(runObj, 'workspace_root', 'repo_root') ?? '',
        merge_policy: pickStr(runObj, 'merge_policy') ?? 'cautious',
        max_concurrency: pickNum(runObj, 'max_concurrency') ?? null,
        status: pickStr(runObj, 'status') ?? 'running',
        work_item_ids: rawItemIds
            ? rawItemIds.filter((item): item is string => typeof item === 'string')
            : work_items.map(item => item.id),
        work_items,
        created_at_ms: pickNum(runObj, 'created_at_ms') ?? 0,
        updated_at_ms: pickNum(runObj, 'updated_at_ms') ?? 0,
    };
}

export async function fetchOrchestrationRuns(conversationId?: string, signal?: AbortSignal): Promise<OrchestrationRun[]> {
    const query = conversationId ? `?conversation_id=${encodeURIComponent(conversationId)}` : '';
    const res = await api<Obj>(`/api/orchestration/runs${query}`, { signal });
    return mapObjList(pickArr(res, 'runs') ?? [], parseOrchestrationRun);
}

export async function fetchOrchestrationWorkDiff(workId: string, signal?: AbortSignal): Promise<OrchestrationWorkDiff> {
    const raw = await api<Obj>(`/api/orchestration/work/${encodeURIComponent(workId)}/diff`, { signal });
    const diff_patch = pickStr(raw, 'diff_patch', 'diff') ?? '';
    const diff_stat = pickStr(raw, 'diff_stat', 'stat') ?? '';
    const error = pickStr(raw, 'error');
    return {
        ok: pickBool(raw, 'ok') ?? !error,
        work_id: pickStr(raw, 'work_id') ?? workId,
        branch: pickStr(raw, 'branch') ?? null,
        worktree_path: pickStr(raw, 'worktree_path') ?? null,
        status: pickStr(raw, 'status'),
        git_status: pickStr(raw, 'git_status') ?? '',
        diff_stat,
        diff_patch,
        verify_output: pickStr(raw, 'verify_output') ?? null,
        stat: diff_stat,
        diff: diff_patch,
        error,
    };
}

export const mergeOrchestrationWork = (workId: string, signal?: AbortSignal) =>
    postJson<{ ok: boolean; error?: string }>(`/api/orchestration/work/${encodeURIComponent(workId)}/merge`, {}, signal);

export const discardOrchestrationWork = (workId: string, signal?: AbortSignal) =>
    postJson<{ ok: boolean; error?: string }>(`/api/orchestration/work/${encodeURIComponent(workId)}/discard`, {}, signal);

export const cancelOrchestrationRun = (runId: string, signal?: AbortSignal) =>
    postJson<{ ok: boolean; error?: string }>(`/api/orchestration/runs/${encodeURIComponent(runId)}/cancel`, {}, signal);
