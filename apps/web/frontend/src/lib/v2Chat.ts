import { isRelayTransportActive } from './relayTransport';
import { conversationResourceUrl, parseConversationResource, MAX_PDF_BYTES } from './chatResources';
import { get } from 'svelte/store';
import { t, locale } from './i18n';
import { parseInitializationSession } from './chatInitialization';
import { parseWorkspaceReview, type WorkspaceReview } from './workspaceReview';
import type { ConfirmationHandle } from './confirmation';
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
    encodeConversationSegment, handoffStatus, type HandoffStatus,
    sameConversationId,
    parseChatConversation,
    parseChatConversations,
    parsePermissionProfile,
    type ChatPermissionProfile,
    conversationUrl,
    type ChatConversation,
} from './chatConversations';
import { knowledgeDocument, type ConversationKnowledge } from './chatKnowledge';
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

export type V2PermissionProfile = ChatPermissionProfile;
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

const pickStr = (o: Obj, ...keys: string[]): string | undefined => { for (const k of keys) if (typeof o[k] === 'string') return o[k] as string; };
const pickNonBlank = (o: Obj, ...keys: string[]): string | undefined => { for (const k of keys) { const v = o[k]; if (typeof v === 'string' && v.trim()) return v; } };
const pickTrim = (o: Obj, ...keys: string[]): string | undefined => pickNonBlank(o, ...keys)?.trim();
const pickNum = (o: Obj, ...keys: string[]): number | undefined => { for (const k of keys) { const v = o[k]; if (typeof v === 'number' && Number.isFinite(v)) return v; } };
const pickNonNegInt = (o: Obj, ...keys: string[]): number | undefined => { const v = pickNum(o, ...keys); return v !== undefined && v >= 0 ? Math.round(v) : undefined; };
const pickBool = (o: Obj, ...keys: string[]): boolean | undefined => { for (const k of keys) if (typeof o[k] === 'boolean') return o[k] as boolean; };
const pickArr = (o: Obj, ...keys: string[]): unknown[] | undefined => { for (const k of keys) if (Array.isArray(o[k])) return o[k] as unknown[]; };
const pickObj = (o: Obj, ...keys: string[]): Obj | undefined => { for (const k of keys) { const v = asObj(o[k]); if (v) return v; } };
const firstString = (...values: unknown[]): string | undefined => values.find((v): v is string => typeof v === 'string');
const firstNum = (...values: unknown[]): number | undefined => values.find((v): v is number => typeof v === 'number' && Number.isFinite(v));
const strList = (raw: unknown): string[] => (Array.isArray(raw) ? raw.map(String).filter(Boolean) : []);
const readOptionalMs = (raw: unknown): number | undefined => (typeof raw === 'number' && Number.isFinite(raw) && raw > 0 ? Math.round(raw) : undefined);

const mapObjList = <T>(raw: unknown, fn: (o: Obj, idx: number) => T | null | undefined): T[] => {
    if (!Array.isArray(raw)) return [];
    const out: T[] = [];
    raw.forEach((item, idx) => { const o = asObj(item); const mapped = o ? fn(o, idx) : null; if (mapped != null) out.push(mapped); });
    return out;
};

const parseRiskLevel = (raw: unknown): 'normal' | 'high' | undefined => raw === 'high' || raw === 'normal' ? raw : undefined;

function parsePermissionPrompt(o: Obj): V2PermissionPrompt | null {
    const requestId = pickNonBlank(o, 'requestId', 'request_id', 'id');
    if (!requestId) return null;
    return {
        requestId, tool: String(o.tool ?? o.tool_name ?? o.name ?? 'tool'),
        reason: pickStr(o, 'reason', 'message') ?? '', arguments: o.arguments ?? o.args,
        riskLevel: parseRiskLevel(o.risk_level), allowSessionGrant: pickBool(o, 'allow_session_grant', 'allowSessionGrant'),
        targetPreview: pickNonBlank(o, 'target_preview'), suggestedPrefix: parseSuggestedPrefix(o.suggested_prefix ?? o.suggestedPrefix),
    };
}

function parseUserQuestion(o: Obj): V2UserQuestion | null {
    const requestId = pickNonBlank(o, 'requestId', 'request_id', 'id');
    return requestId ? { requestId, question: String(o.question ?? o.prompt ?? o.text ?? ''), options: Array.isArray(o.options) ? o.options.map(String) : [] } : null;
}

async function openCheckedResponse(url: string, init: RequestInit, allow404 = false): Promise<Response | null> {
    const response = await apiResponse(url, init);
    if (!response.ok) {
        if (allow404 && response.status === 404) return null;
        throw apiErrorFromPayload(response.status, await response.json().catch(() => ({} as Obj)));
    }
    return response;
}

const postJson = <T = unknown>(url: string, body: unknown = {}, signal?: AbortSignal) => api<T>(url, { method: 'POST', body: JSON.stringify(body), signal });
const patchJson = <T = unknown>(url: string, body: unknown, signal?: AbortSignal) => api<T>(url, { method: 'PATCH', body: JSON.stringify(body), signal });
async function orOn404<T>(fn: () => Promise<T>, fallback: T): Promise<T> {
    try { return await fn(); } catch (cause) { if (cause instanceof ApiError && cause.status === 404) return fallback; throw cause; }
}

const VALID_REASONING_EFFORTS = new Set<V2ReasoningEffort>(['none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max', 'ultra']);
export const normalizeV2ReasoningEffort = (value: unknown): V2ReasoningEffort => {
    if (typeof value !== 'string') return 'automatic';
    const trimmed = value.trim().toLowerCase();
    if (trimmed === 'concise') return 'low';
    if (trimmed === 'balanced') return 'medium';
    if (trimmed === 'detailed') return 'high';
    return VALID_REASONING_EFFORTS.has(trimmed as V2ReasoningEffort) ? (trimmed as V2ReasoningEffort) : 'automatic';
};

export interface V2ToolCall {
    callId: string; name: string; arguments?: unknown;
    status: 'running' | 'completed' | 'failed' | 'cancelled' | 'unknown';
    summary?: string; startedAtMs?: number; finishedAtMs?: number; stage?: string; title?: string;
}

function reconcileToolCall(previous: V2ToolCall | undefined, incoming: V2ToolCall): V2ToolCall {
    if (!previous) return incoming;
    // A replayed start may supply missing arguments after the terminal event.
    const terminal = previous.status === 'completed' || previous.status === 'failed';
    const keepStatus = previous.status === 'cancelled' || incoming.status === 'unknown' || (incoming.status === 'running' && terminal);
    return {
        ...previous, ...incoming, status: keepStatus ? previous.status : incoming.status,
        arguments: incoming.arguments ?? previous.arguments,
        stage: incoming.stage ?? previous.stage,
        title: incoming.title ?? previous.title,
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
        // Core keeps v2's failed status for older readers when a call was cancelled.
        if (item.cancelled === true || state === 'cancelled') status = 'cancelled';
        else if (state === 'failed' || state === 'error' || item.ok === false || item.is_error === true) status = 'failed';
        else if (state === 'running') status = 'running';
        else if (state === 'completed' || state === 'sealed' || item.ok === true || item.is_error === false) status = 'completed';
        const callId = String(item.callId ?? item.call_id ?? item.tool_call_id ?? `${prefix}-${index}`);
        calls.set(callId, reconcileToolCall(calls.get(callId), {
            callId,
            name: String(item.name ?? item.capability_id ?? 'tool'), arguments: item.arguments ?? item.input,
            status, summary: typeof item.summary === 'string' ? item.summary : undefined,
            stage: pickTrim(item, 'stage', 'execution_stage') ?? (item.execution_stage?.kind === 'inline'
                ? pickTrim(item.execution_stage, 'value') : undefined),
            title: pickTrim(item, 'title'),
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
    dataBase64?: string;
    path?: string;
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
    return mapObjList(raw, obj => {
        const id = pickStr(obj, 'resourceId', 'resource_id', 'id', 'artifact_id', 'attachment_id'), path = pickStr(obj, 'path'), uri = pickStr(obj, 'uri');
        const url = sanitizeAttachmentUrl(pickStr(obj, 'url')), dataUrl = sanitizeAttachmentDataUrl(pickStr(obj, 'dataUrl', 'data_url'));
        const text = typeof obj.text === 'string' ? obj.text : undefined;
        return {
            name: pickStr(obj, 'name', 'filename', 'title') ?? 'attachment',
            mimeType: pickStr(obj, 'mimeType', 'mime_type') ?? 'application/octet-stream',
            ...(id ? { id } : {}), ...(text !== undefined ? { text } : {}), ...(dataUrl ? { dataUrl } : {}),
            ...(path ? { path } : {}), ...(url ? { url } : {}), ...(uri ? { uri } : {}),
        };
    });
}

export interface V2PermissionPrompt { requestId: string; tool: string; reason?: string; arguments: unknown; riskLevel?: 'normal' | 'high'; allowSessionGrant?: boolean; targetPreview?: string; suggestedPrefix?: string | null; }
const parseSuggestedPrefix = (raw: unknown): string | null | undefined => typeof raw === 'string' ? (raw.trim() || null) : raw === null ? null : undefined;
export interface V2UserQuestion { requestId: string; question: string; options: string[]; }
export interface V2TokenUsage { input_tokens: number; output_tokens: number; cache_read_tokens: number; cache_write_tokens: number; cache_hit_rate: number; usage_reported?: boolean; }
export interface V2ContextBreakdown { system_tokens: number; tools_tokens: number; memory_tokens: number; history_tokens: number; output_reserved_tokens: number; remaining_tokens: number; context_window_tokens: number; estimated?: boolean; }
export interface V2StageTimelineEntry { stage: string; started_at_ms?: number; finished_at_ms?: number; step_count?: number; }

export function parseV2ContextBreakdown(raw: unknown): V2ContextBreakdown | null {
    const o = asObj(raw);
    if (!o) return null;
    const cw = Number(o.context_window_tokens ?? o.contextWindowTokens ?? o.context_window ?? 0);
    if (!Number.isFinite(cw) || cw <= 0) return null;
    const readInt = (...keys: string[]) => { for (const k of keys) { const v = Number(o[k]); if (Number.isFinite(v) && v >= 0) return Math.round(v); } return 0; };
    const system_tokens = readInt('system_tokens', 'systemTokens'), tools_tokens = readInt('tools_tokens', 'toolsTokens');
    const memory_tokens = readInt('memory_tokens', 'memoryTokens'), history_tokens = readInt('history_tokens', 'historyTokens');
    const output_reserved_tokens = readInt('output_reserved_tokens', 'outputReservedTokens');
    const expRem = pickNum(o, 'remaining_tokens', 'remainingTokens');
    return {
        system_tokens, tools_tokens, memory_tokens, history_tokens, output_reserved_tokens,
        remaining_tokens: Math.max(0, Math.round(expRem ?? (cw - system_tokens - tools_tokens - memory_tokens - history_tokens - output_reserved_tokens))),
        context_window_tokens: Math.round(cw), estimated: o.estimated === true,
    };
}

export function parseV2StageTimeline(raw: unknown): V2StageTimelineEntry[] {
    return mapObjList(raw, o => {
        const stage = pickTrim(o, 'stage');
        return stage ? { stage, started_at_ms: readOptionalMs(o.started_at_ms ?? o.startedAtMs), finished_at_ms: readOptionalMs(o.finished_at_ms ?? o.finishedAtMs), step_count: pickNonNegInt(o, 'step_count', 'stepCount') } : null;
    });
}

export const emptyV2TokenUsage = (): V2TokenUsage => ({ input_tokens: 0, output_tokens: 0, cache_read_tokens: 0, cache_write_tokens: 0, cache_hit_rate: 0, usage_reported: false });

export function parseV2TokenUsage(raw: unknown): V2TokenUsage | null {
    const o = asObj(raw);
    if (!o) return null;
    const cache = pickObj(o, 'conversation_cache_usage');
    const input = Number(cache?.input_tokens ?? o.input_tokens ?? o.inputTokens ?? 0);
    const output = Number(o.output_tokens ?? o.outputTokens ?? 0);
    const cacheRead = Number(o.cache_read_tokens ?? o.cacheReadTokens ?? 0);
    const cacheWrite = Number(o.cache_write_tokens ?? o.cacheWriteTokens ?? 0);
    if (![input, output, cacheRead, cacheWrite].every(Number.isFinite)) return null;
    const unreported = o.usage_reported === false || o.usageReported === false;
    if (unreported && cacheRead <= 0) return null;
    const rate = pickNum(o, 'cache_hit_rate') ?? ((pickNum(o, 'cache_hit_rate_bps') ?? NaN) / 100);
    const explicitRate = Number.isFinite(rate) ? rate : input > 0 ? Math.min(100, (cacheRead / input) * 100) : 0;
    return {
        input_tokens: Math.max(0, Math.round(input)), output_tokens: Math.max(0, Math.round(output)),
        cache_read_tokens: Math.max(0, Math.round(cacheRead)), cache_write_tokens: Math.max(0, Math.round(cacheWrite)),
        cache_hit_rate: Math.max(0, Math.min(100, explicitRate)),
        usage_reported: (!unreported || cacheRead > 0) && (input > 0 || output > 0 || cacheRead > 0 || cacheWrite > 0 || o.usage_reported === true || o.usageReported === true),
    };
}

export interface V2UiActionPayload { actionId: string; surfaceId: string; dataModel: Obj; summary: string; }
export interface V2Expert {
    revision?: number; defaults?: Obj; id: string; name: string; description?: string; role?: string;
    systemPrompt?: string; modelOverride?: string; allowedTools?: string[]; subagentCallable?: boolean;
    color?: string; enabled?: boolean; executionBackend?: string; defaultWorkspaceMode?: 'inherit' | 'worktree'; defaultVerifyCmd?: string;
}
export interface V2AgentRoom { id: string; name: string; workspaceRoot?: string; participantExpertIds: string[]; sessionId?: string; createdAtMs?: number; updatedAtMs?: number; }
export interface V2RoleTemplate { id: string; name: string; description?: string; role?: string; systemPrompt?: string; suggestedTools?: string[]; }
export interface V2ExecutionBackendOption { id: string; displayName: string; kind: 'builtin' | 'external_cli'; installed: boolean; }
export interface V2AgentRoomsDirectory { hostId: string; rooms: V2AgentRoom[]; experts: V2Expert[]; roleTemplates: V2RoleTemplate[]; executionBackends?: V2ExecutionBackendOption[]; }
export interface V2ExpertReply {
    error?: string; expertId?: string; expertName: string; role?: string; content: string; status?: string; color?: string;
    backendId?: string; backendName?: string; modelId?: string; replyAttribution?: ReplyAttribution; createdAtMs?: number;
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
    seq?: number;
    resource?: boolean;
    resourceUnavailable?: boolean;
    downloadUrl?: string;
    imageUrl?: string;
    pdfUrl?: string;
}
export interface V2RecallHit { messageId: string; seq?: number; ordinal?: number; role: string; snippet: string; timestamp?: string; }
export interface V2DocumentSearchHit { id: string; kind: 'document' | 'memory' | 'file'; title: string; snippet?: string; path?: string; sourceId?: string; score?: number; }
export interface V2ConversationPlanStep { id?: string; title: string; status?: string; detail?: string; }
export interface V2ConversationPlan {
    enabled: boolean; status: 'idle' | 'draft' | 'proposed' | 'pending' | 'awaiting_approval' | 'approved' | 'rejected' | 'executing' | 'completed';
    summary?: string; markdown?: string; steps: V2ConversationPlanStep[]; updatedAt?: string;
}
export interface VerifyAssignment {
    kind: 'bot' | 'role' | 'node_bot' | 'node';
    name?: string; botId?: string; targetNodeId?: string;
}

export function parseVerifyAssignment(raw: unknown): VerifyAssignment | undefined {
    const row = asObj(raw);
    if (!row) return;
    const kind = row.kind;
    if (kind !== 'bot' && kind !== 'role' && kind !== 'node_bot' && kind !== 'node') return;
    return { kind, name: pickTrim(row, 'name'), botId: pickTrim(row, 'bot_id'), targetNodeId: pickTrim(row, 'target_node_id') };
}

export interface V2SubagentTask {
    id: string; parentId?: string; title: string; status: 'queued' | 'running' | 'completed' | 'failed' | 'cancelled' | 'waiting';
    assignment?: VerifyAssignment; claimedByNodeId?: string; modelSource?: string;
    waitingForCoordinator?: boolean;
    verifyCheckNumber?: number;
    kind?: string; agent?: string; detail?: string; progress?: number; updatedAt?: string; childSessionId?: string;
    worktreePath?: string; branch?: string; activeTool?: string; steps?: number; updatedAtMs?: number;
    executionBackend?: string; resolvedModel?: string; reasoningEffort?: string;
}

export function formatTaskExecutionTarget(
    task: { executionBackend?: string | null; execution_backend?: string | null; resolvedModel?: string | null; resolved_model?: string | null; reasoningEffort?: string | null; reasoning_effort?: string | null } | null | undefined,
): string {
    if (!task) return '';
    const backend = (task.executionBackend ?? task.execution_backend ?? '').trim();
    const model = (task.resolvedModel ?? task.resolved_model ?? '').trim();
    const effort = (task.reasoningEffort ?? task.reasoning_effort ?? '').trim();
    return [backend, model && model.toLowerCase() !== backend.toLowerCase() ? model : '', effort && effort.toLowerCase() !== 'automatic' ? effort : ''].filter(Boolean).join(' · ');
}

export interface V2GitWorktree { id: string; path: string; branch: string; head?: string; isMain: boolean; detached?: boolean; locked?: boolean; prunable?: boolean; dirty?: boolean; status?: string; }
export interface V2ReplyProgress {
    active_reasoning_start_utf16: number | null;
    text_before_tools_utf16: number;
}

function parseReplyProgress(raw: unknown): V2ReplyProgress | undefined {
    const value = asObj(raw);
    const start = value?.active_reasoning_start_utf16, before = value?.text_before_tools_utf16;
    const offset = (n: unknown): n is number => typeof n === 'number' && Number.isSafeInteger(n) && n >= 0;
    if (!offset(before) || (start !== null && !offset(start))) return;
    return { active_reasoning_start_utf16: start, text_before_tools_utf16: before };
}

export interface V2TurnObservation {
    replyProgress?: V2ReplyProgress;
    active: boolean; needsResponse?: boolean; status?: string; runId?: string; text?: string; reasoning?: string;
    pendingInteractions?: V2RuntimePendingInteraction[];
    toolCalls?: V2ToolCall[]; pendingPermission?: V2PermissionPrompt | null; pendingQuestion?: V2UserQuestion | null; usage?: V2TokenUsage | null; step?: string;
}
export interface V2BrowserState { managedAvailable: boolean; managedConnected: boolean; nativeConnected: boolean; previewUrl?: string; pages: Array<{ id: string; title: string; url: string; active?: boolean }>; }
export interface V2WorkspaceCheckpoint { id: string; label: string; summary?: string; createdAt?: string; }
export interface V2DataSourceItem { id: string; name: string; kind: string; location: string; enabled: boolean; blocked: boolean; }
export interface V2ConversationConfiguration {
    permissionProfile: V2PermissionProfile; reasoningEffort: V2ReasoningEffort; knowledge: string; keyPointsMarkdown: string;
    wikiMarkdown: string; executionBackend?: string; selectedModelId?: string; configurationRevision?: number; memoryEnabledOverride?: boolean | null; useRetrieval?: boolean;
}
interface V2TurnOutcome { status: 'failed' | 'cancelled' | 'incomplete'; stopReason?: string; error?: string; }

function parseTurnOutcome(record: Obj): V2TurnOutcome | undefined {
    const stopReason = pickStr(record, 'stop_reason');
    const status = record.cancelled === true ? 'cancelled' : record.status ?? (stopReason ? 'incomplete' : undefined);
    return status === 'failed' || status === 'cancelled' || status === 'incomplete'
        ? { status, stopReason, error: pickStr(record, 'error') } : undefined;
}

export interface V2Message {
    replyProgress?: V2ReplyProgress;
    outcome?: V2TurnOutcome; id: string; renderKey?: string; seq?: number; runId?: string; role: 'user' | 'assistant' | 'system';
    content: string; reasoning?: string; toolCalls?: V2ToolCall[]; uiSurfaces?: UiSnapshot[]; attachments?: V2Attachment[];
    expertId?: string; expertName?: string; expertColor?: string; executionBackend?: string; modelId?: string;
    replyAttribution?: ReplyAttribution; reply_attribution?: ReplyAttribution; expertReplies?: V2ExpertReply[];
    expertMentions?: Pick<V2Expert, 'id' | 'name'>[]; createdAtMs?: number; startedAtMs?: number; finishedAtMs?: number;
    stage?: string; stepCount?: number; stageTimeline?: V2StageTimelineEntry[]; streaming?: boolean;
    compaction?: { summary: string; before?: number; after?: number };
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
                if (prev.runId && result[i].runId && prev.runId !== result[i].runId) continue;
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
    keepRunningOnDisconnect?: boolean;
    queuedMessageId?: string;
    replacement?: { fromSeq: number; latestUserSeq: number };
    modelId?: string;
    modelSource?: string;
    executionBackend?: string;
    executionModel?: string;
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
    onAccepted?: (resumable: boolean, runId?: string) => void;
    onSessionStarted?: (sessionId: string) => void;
    onStreamReset?: () => void;
    onTextDelta?: (delta: string) => void;
    onReasoningDelta?: (delta: string) => void;
    onToolStarted?: (call: V2ToolCall) => void;
    onToolFinished?: (call: V2ToolCall) => void;
    onUiSurface?: (snapshot: UiSnapshot) => void;
    onPermissionRequested?: (prompt: V2PermissionPrompt) => void;
    onPermissionResolved?: (requestId: string) => void;
    onUserQuestion?: (question: V2UserQuestion) => void;
    onUserQuestionResolved?: (requestId: string) => void;
    onDeviceToolRequest?: (request: V2DeviceToolRequest) => void;
    onStatusNotice?: (notice: V2StatusNotice) => void;
    onExpertReply?: (reply: V2ExpertReply) => void;
    onCompacted?: (summary: string, before?: number, after?: number) => void;
    onTurnCompleted?: (finalText?: string, usage?: V2TokenUsage, outcome?: V2TurnOutcome, attachments?: V2Attachment[], replyProgress?: V2ReplyProgress) => void;
    onError?: (message: string, canonical?: CanonicalError) => void;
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

function conversationHeaders(signal?: AbortSignal) {
    return api<{conversations: unknown[]}>('/api/chat/conversations?header_only=true', { signal });
}

export async function listV2Conversations(signal?: AbortSignal): Promise<ChatConversation[]> {
    return parseChatConversations(await conversationHeaders(signal));
}

// Core already includes both saved documents in its batched header projection.
// Keep the regular chat directory lean and do not fetch each chat's configuration.
export async function listV2ConversationKnowledge(signal?: AbortSignal): Promise<ConversationKnowledge[]> {
    const headers = await conversationHeaders(signal);
    const rows = parseChatConversations(headers);
    const result: ConversationKnowledge[] = [];
    for (const [index, row] of rows.entries()) {
        const {document} = knowledgeDocument(headers.conversations[index], row.conversationId);
        if (!document.knowledgePoints.trim() && !document.wiki.trim()) continue;
        result.push({conversationId: row.conversationId, title: row.title, updatedAt: row.updatedAt, document});
    }
    return result;
}

export async function createV2Conversation(
    body: {
        title?: string;
        selectedModelSource?: string;
        executionBackend?: string;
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
    const conversation = parseChatConversation(await api(`${conversationUrl(id)}?header_only=true`, { signal }));
    if (!sameConversationId(id, conversation.conversationId)) throw new Error('chatConversations.invalidResponse');
    return conversation;
}

export async function listV2ModelChoices(signal?: AbortSignal): Promise<V2ModelChoice[]> {
    return (await loadV2ModelChoices(signal)).choices;
}

/** Only a complete Core catalog can establish that the user has no model choices. */
export async function loadV2ModelChoices(signal?: AbortSignal): Promise<{ choices: V2ModelChoice[]; complete: boolean }> {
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
    return {
        choices,
        complete: remoteRes.status === 'fulfilled' && Array.isArray(remoteRes.value.profiles)
            && localRes.status === 'fulfilled' && Array.isArray(localRes.value.models),
    };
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
    return mapObjList(raw, row => { const r = parseExpertReply(row); return r.content || r.expertName ? r : null; });
}

export async function loadV2MessagesWithUsage(
    id: string, signal?: AbortSignal, options: { beforeOrdinal?: number; fromOrdinal?: number; preview?: boolean } = {},
): Promise<{ messages: V2Message[]; beforeOrdinal: number | null; eventSequence: number | null; usage: V2TokenUsage; contextBreakdown?: V2ContextBreakdown | null }> {
    const query = new URLSearchParams({ [options.preview ? 'preview_only' : 'window_only']: 'true' });
    if (!options.preview && options.beforeOrdinal == null && options.fromOrdinal == null && isRelayTransportActive()) query.set('limit', '30');
    if (options.beforeOrdinal != null) query.set('before_ordinal', String(options.beforeOrdinal));
    if (options.fromOrdinal != null) query.set('from_ordinal', String(options.fromOrdinal));
    const res = await api<{ messages?: unknown[]; beforeOrdinal?: number; eventSequence?: number; usage?: { context_breakdown?: unknown } }>(`${conversationUrl(id)}/messages?${query}`, { signal });
    const messages: V2Message[] = Array.isArray(res.messages) ? res.messages.map((raw, idx) => {
        const m = asObj(raw) ?? {};
        const role: V2Message['role'] = m.role === 'user' || m.role === 'assistant' || m.role === 'system' ? m.role : 'assistant';
        const toolCalls = parseV2ToolCalls(m.toolCalls ?? m.tool_calls, `tool-${idx}`);
        const uiSurfaces = Array.isArray(m.uiSurfaces) ? (m.uiSurfaces as UiSnapshot[]) : [];
        const attachments = parseV2Attachments(m.attachments);
        const expertReplies = parseV2ExpertReplies(pickArr(m, 'expertReplies', 'expert_replies', 'roomReplies', 'room_replies'));
        const timeline = parseV2StageTimeline(m.stageTimeline ?? m.stage_timeline);
        return {
            id: pickStr(m, 'id') ?? `msg-${idx}`, seq: pickNum(m, 'seq'), role, outcome: parseTurnOutcome(m),
            runId: pickTrim(m, 'run_id', 'runId'),
            content: pickStr(m, 'content') ?? '', reasoning: typeof m.reasoning === 'string' && m.reasoning ? m.reasoning : undefined,
            replyProgress: parseReplyProgress(m.reply_progress),
            toolCalls: toolCalls.length ? toolCalls : undefined, uiSurfaces: uiSurfaces.length ? uiSurfaces : undefined,
            attachments: attachments.length ? attachments : undefined,
            expertMentions: Array.isArray(m.expertMentions) ? m.expertMentions.filter((x): x is { id: string; name: string } => typeof x?.id === 'string' && typeof x?.name === 'string') : undefined,
            expertId: pickStr(m, 'expertId', 'expert_id'), expertName: pickStr(m, 'expertName', 'expert_name'),
            expertColor: pickStr(m, 'expertColor', 'expert_color'), executionBackend: pickStr(m, 'executionBackend', 'execution_backend'),
            modelId: pickStr(m, 'modelId', 'model_id', 'model'), replyAttribution: parseReplyAttribution(m.reply_attribution ?? m.replyAttribution),
            expertReplies: expertReplies.length ? expertReplies : undefined, createdAtMs: pickNum(m, 'createdAtMs', 'created_at_ms'),
            startedAtMs: readOptionalMs(m.startedAtMs ?? m.started_at_ms), finishedAtMs: readOptionalMs(m.finishedAtMs ?? m.finished_at_ms),
            stage: pickTrim(m, 'stage'), stepCount: pickNonNegInt(m, 'stepCount', 'step_count'),
            stageTimeline: timeline.length ? timeline : undefined,
        };
    }) : [];
    const cursor = res.beforeOrdinal;
    return {
        messages, usage: parseV2TokenUsage(res.usage) ?? emptyV2TokenUsage(),
        contextBreakdown: parseV2ContextBreakdown(res.usage?.context_breakdown),
        beforeOrdinal: typeof cursor === 'number' && Number.isSafeInteger(cursor) && cursor > 0 ? cursor : null,
        eventSequence: typeof res.eventSequence === 'number' && Number.isSafeInteger(res.eventSequence) ? res.eventSequence : null,
    };
}

export async function getV2ConversationConfiguration(
    conversationId: string,
    signal?: AbortSignal,
): Promise<V2ConversationConfiguration> {
    const res = await api<Obj>(`${conversationUrl(conversationId)}/configuration?header_only=true`, { signal });
    const owner = res.conversationId ?? res.conversation_id;
    if (owner != null && (typeof owner !== 'string' || !sameConversationId(owner, conversationId))) throw new Error('chatConversations.invalidResponse');
    const kObj = asObj(res.knowledge);
    const keyPointsMarkdown = typeof res.knowledge === 'string'
        ? res.knowledge
        : kObj ? (pickStr(kObj, 'keyPointsMarkdown', 'summary', 'points') ?? '') : '';
    const wikiMarkdown = kObj ? (pickStr(kObj, 'wikiMarkdown', 'wiki') ?? '') : '';
    const rawBackend = pickStr(res, 'executionBackend', 'execution_backend');
    const rawModelId = pickStr(res, 'selectedModelId', 'selected_model_id');
    return {
        permissionProfile: parsePermissionProfile(res.permissionProfile ?? res.permission_profile),
        reasoningEffort: normalizeV2ReasoningEffort(res.reasoningEffort ?? res.reasoning_effort),
        knowledge: keyPointsMarkdown,
        keyPointsMarkdown,
        wikiMarkdown,
        executionBackend: rawBackend || undefined,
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
        executionBackend?: string;
        selectedModelId?: string;
        selectedModelSource?: string;
        memoryEnabledOverride?: boolean | null;
        useRetrieval?: boolean;
    },
    signal?: AbortSignal,
): Promise<{ status: string; snapshot?: Obj }> {
    return patchJson(`${conversationUrl(conversationId)}/configuration`, patch, signal);
}

export async function getV2WorkspaceReview(conversationId: string, signal?: AbortSignal, hostId?: string): Promise<WorkspaceReview> {
    const [raw, owner] = await Promise.all([
        api(`${conversationUrl(conversationId)}/workspace-review`, { signal }),
        hostId && hostId !== 'local' ? hostId : api('/api/web/session', { signal }).then(value => parseInitializationSession(value).hostId),
    ]);
    return parseWorkspaceReview(raw, owner, conversationId);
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

export async function restoreV2WorkspaceCheckpoint(
    conversationId: string,
    checkpointId: string,
    signal?: AbortSignal,
): Promise<{ ok: boolean; checkpoint_id: string; restored_count: number }> {
    return api<{ ok: boolean; checkpoint_id: string; restored_count: number }>(
        `${conversationUrl(conversationId)}/workspace/checkpoints/restore`,
        { method: 'POST', body: JSON.stringify({ checkpoint_id: checkpointId }), signal },
    );
}

async function postWorkspaceHistory(conversationId: string, action: 'undo' | 'redo', signal?: AbortSignal, root?: string) {
    const res = await postJson<Obj>(`${conversationUrl(conversationId)}/workspace/${action}`, { workspace_root: root }, signal);
    return { ok: res.ok === true, message: typeof res.stdout === 'string' ? res.stdout.trim() : pickStr(res, 'message') };
}

export async function changeWorkspaceHistory(
    action: 'undo' | 'redo', id: string, root: string, confirmation: ConfirmationHandle,
    current: () => boolean, signal?: AbortSignal,
): Promise<boolean> {
    if (!root || !id || !current()) return false;
    const lang = get(locale);
    const label = t(lang, 'chatInspector.' + action);
    const confirmed = await confirmation.ask({
        title: label,
        description: t(lang, 'chatInspector.' + action + 'Confirm', { root }),
        confirmLabel: label,
    });
    if (!confirmed || !current() || signal?.aborted) return false;
    const receipt = await postWorkspaceHistory(id, action, signal, root);
    if (!receipt.ok) throw new Error('review.invalid');
    return true;
}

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
): Promise<{ status?: string; text: string; extracted: boolean; truncated: boolean; ocrPages: number[]; pdfPlan?: PdfPlan }> {
    const res = await postJson<{ status?: string; text?: string; content?: string; extracted?: boolean; truncated?: boolean; ocr_pages?: number[]; pdf_plan?: PdfPlan }>(
        '/api/attachments/parse',
        { filename: payload.filename, mimeType: payload.mimeType, dataBase64: payload.dataBase64, operation: payload.operation },
        signal,
    );
    const text = firstString(res.text, res.content) ?? '';
    const ocrPages = Array.isArray(res.ocr_pages)
        ? res.ocr_pages.filter(page => Number.isInteger(page) && page > 0 && page <= MAX_PDF_ATTACHMENT_PAGES)
        : [];
    return {
        status: typeof res.status === 'string' ? res.status : undefined,
        text,
        extracted: res.extracted !== false && text.trim().length > 0,
        truncated: res.truncated === true,
        ocrPages,
        pdfPlan: res.pdf_plan,
    };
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

export async function submitV2UiInteraction(
    conversationId: string,
    interaction: UiInteraction,
    requestId?: string,
    submittedAtMs?: number,
): Promise<{ outcome: UiSubmissionOutcome; snapshot?: UiSnapshot; dataModel?: Obj; uiAction?: V2UiActionPayload; summary?: string; actionId?: string | null }> {
    try {
        const res = await postJson<{ status?: string; snapshot?: UiSnapshot; dataModel?: Obj; data_model?: Obj; uiAction?: V2UiActionPayload; summary?: string; actionId?: string | null; error?: string }>(
            `${conversationUrl(conversationId)}/ui-interactions`,
            { ...interaction, ...(requestId ? { requestId, request_id: requestId } : {}), ...(typeof submittedAtMs === 'number' ? { submittedAtMs, submitted_at_ms: submittedAtMs } : {}) },
        );
        if (res.status === 'committed') {
            return { outcome: { status: 'committed' }, snapshot: res.snapshot, dataModel: res.dataModel ?? res.data_model ?? {}, uiAction: res.uiAction, summary: res.summary, actionId: res.actionId };
        }
        return { outcome: { status: 'rejected', message: res.error || 'UI interaction rejected' } };
    } catch (cause) {
        if (cause instanceof ApiError) {
            if (cause.status === 409) return { outcome: { status: 'conflict', message: cause.message } };
            if (cause.status >= 400 && cause.status < 500) return { outcome: { status: 'rejected', message: cause.message } };
        }
        return { outcome: { status: 'unknown', message: cause instanceof Error ? cause.message : String(cause) } };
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
        case 'session_started': if (typeof ev.session_id === 'string') callbacks.onSessionStarted?.(ev.session_id); break;
        case 'stream_reset': callbacks.onStreamReset?.(); break;
        case 'text_delta': if (typeof ev.delta === 'string') callbacks.onTextDelta?.(ev.delta); break;
        case 'reasoning_delta': if (typeof ev.delta === 'string') callbacks.onReasoningDelta?.(ev.delta); break;
        case 'tool_started':
        case 'tool_finished': {
            const started = type === 'tool_started';
            const [call] = parseV2ToolCalls([{ ...ev, status: started ? 'running' : ev.status ?? 'completed' }], 'stream-tool');
            if (started) callbacks.onToolStarted?.(call); else callbacks.onToolFinished?.(call);
            break;
        }
        case 'ui_surface': if (ev.snapshot && typeof ev.snapshot === 'object') callbacks.onUiSurface?.(ev.snapshot as UiSnapshot); break;
        case 'permission_requested': { const p = parsePermissionPrompt(ev); if (p) callbacks.onPermissionRequested?.(p); break; }
        case 'permission_resolved': if (typeof ev.request_id === 'string') callbacks.onPermissionResolved?.(ev.request_id); break;
        case 'user_question': { const q = parseUserQuestion(ev); if (q) callbacks.onUserQuestion?.(q); break; }
        case 'user_question_resolved': if (typeof ev.request_id === 'string') callbacks.onUserQuestionResolved?.(ev.request_id); break;
        case 'device_tool_request': {
            const requestId = pickNonBlank(ev, 'request_id', 'id', 'call_id');
            if (requestId) callbacks.onDeviceToolRequest?.({
                requestId, conversationId: pickStr(ev, 'conversation_id', 'session_id'),
                toolName: pickNonBlank(ev, 'tool_name', 'tool') ?? 'device_tool', capability: pickStr(ev, 'capability'),
                arguments: ev.arguments ?? ev.args, clientId: pickStr(ev, 'client_id'), nonce: pickStr(ev, 'nonce'),
                expiresAtMs: pickNum(ev, 'expires_at', 'expires_at_ms'),
            });
            break;
        }
        case 'status_notice': {
            const message = pickTrim(ev, 'message', 'text', 'detail');
            if (message) callbacks.onStatusNotice?.({ message, status: pickNum(ev, 'status'), delayMs: pickNum(ev, 'delay_ms'), attempt: pickNum(ev, 'attempt'), maxRetries: pickNum(ev, 'max_retries') });
            break;
        }
        case 'status': {
            const title = pickTrim(ev, 'title'), detail = pickTrim(ev, 'detail'), text = pickTrim(ev, 'text');
            const message = pickTrim(ev, 'message') || [title, detail].filter(Boolean).join(': ') || text;
            if (message) callbacks.onStatusNotice?.({ message, title, detail, text });
            break;
        }
        case 'compacted':
            callbacks.onCompacted?.(pickTrim(ev, 'summary') ?? '', pickNum(ev, 'tokens_before'), pickNum(ev, 'tokens_after'));
            break;
        case 'expert_reply': case 'room_reply': {
            const reply = parseExpertReply(pickObj(ev, 'reply') ?? ev, true);
            if (reply.content || reply.expertName) callbacks.onExpertReply?.(reply);
            break;
        }
        case 'turn_completed': {
            const atts = parseV2Attachments(ev.attachments);
            callbacks.onTurnCompleted?.(pickStr(ev, 'final_text'), parseV2TokenUsage(ev.usage ?? ev.token_usage) ?? undefined,
                parseTurnOutcome(ev), atts.length ? atts : undefined, parseReplyProgress(ev.reply_progress));
            break;
        }
        case 'turn_failed': case 'error': {
            const canonical = parseCanonicalError(ev.error_detail) ?? parseCanonicalError(ev);
            callbacks.onError?.(canonical?.user_message ?? extractErrorText(ev.message ?? ev.error), canonical);
            break;
        }
    }
}

const MAX_SSE_FRAME_BYTES = 16 * 1024 * 1024;

/** Buffer one frame, not one ever-growing string per connection. Line
 * endings and UTF-8 scalars may be split at any network packet boundary. */
async function readSseFrames(response: Response, handleFrame: (frame: string) => void): Promise<void> {
    const reader = response.body?.getReader();
    if (!reader) return;
    const decoder = new TextDecoder();
    let bytes = new Uint8Array(8192);
    let length = 0;
    let lineStart = 0;
    let afterCr = false;
    let ended = false;
    function append(chunk: Uint8Array) {
        const needed = length + chunk.length;
        if (needed > MAX_SSE_FRAME_BYTES) {
            throw new ApiError(413, t(get(locale), 'chatInspector.frameTooLarge'));
        }
        if (needed > bytes.length) {
            const next = new Uint8Array(Math.min(MAX_SSE_FRAME_BYTES, Math.max(needed, bytes.length * 2)));
            next.set(bytes.subarray(0, length));
            bytes = next;
        }
        bytes.set(chunk, length);
        length = needed;
    }
    function flush(): boolean {
        if (!length) return false;
        const frame = decoder.decode(bytes.subarray(0, length));
        if (bytes.length > 256 * 1024) bytes = new Uint8Array(8192);
        length = lineStart = 0;
        if (/^data:\s*\[DONE\]\s*$/m.test(frame)) return true;
        if (frame.trim()) handleFrame(frame);
        return false;
    }
    const lf = new Uint8Array([10]);
    try {
        while (true) {
            const { value, done } = await reader.read();
            if (done) {
                ended = true;
                flush();
                return;
            }
            let start = 0;
            for (let i = 0; i < value.length; i++) {
                const byte = value[i];
                if (afterCr) {
                    afterCr = false;
                    if (byte === 10) { start = i + 1; continue; }
                }
                if (byte !== 10 && byte !== 13) continue;
                if (i > start) append(value.subarray(start, i));
                afterCr = byte === 13;
                start = i + 1;
                if (length === lineStart) {
                    if (flush()) return;
                } else {
                    append(lf);
                    lineStart = length;
                }
            }
            if (start < value.length) append(value.subarray(start));
        }
    } finally {
        // The Host may hold a socket after [DONE]. Also close on decoder
        // or callback errors so a failed reader cannot accumulate more data.
        if (!ended) await reader.cancel().catch(() => {});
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
            ...(options.keepRunningOnDisconnect ? { keep_running_on_disconnect: true } : {}),
            ...(options.queuedMessageId ? { queued_message_id: options.queuedMessageId } : {}),
            ...(options.replacement ? {replacement: options.replacement} : {}),
            ...(options.modelId ? { modelId: options.modelId } : {}),
            ...(options.modelSource !== undefined
                ? { selectedModelSource: options.modelSource, modelSource: options.modelSource }
                : {}),
            ...(options.executionBackend ? { execution_backend: options.executionBackend } : {}),
            ...(options.executionModel ? { execution_model: options.executionModel } : {}),
            // A profile here is a persistent override. Only creation and explicit control edits change it.
            ...(options.reasoningEffort ? { reasoningEffort: options.reasoningEffort } : {}),
            ...(options.attachments?.length ? { attachments: options.attachments } : {}),
            expert_dispatch: 'main_agent',
            ...(options.selectedExperts?.length ? { selected_experts: options.selectedExperts } : {}),
            ...(options.uiAction ? { ui_action: options.uiAction } : {}),
        }),
        signal,
        headers: { Accept: 'text/event-stream' },
    }))!;
    callbacks.onAccepted?.(
        options.keepRunningOnDisconnect === true && response.headers.get('X-Nola-Resumable') === '1',
        response.headers.get('X-Nola-Run-Id') || undefined,
    );
    let sawTerminalEvent = false;

    const trackedCallbacks: V2StreamCallbacks = {
        ...callbacks,
        onTurnCompleted: (...args) => {
            sawTerminalEvent = true;
            callbacks.onTurnCompleted?.(...args);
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
    const defaultsExec = defaults ? pickObj(defaults, 'expertExecutor') : undefined;
    const rawBackend = pickStr(o, 'executionBackend', 'execution_backend')
        ?? (defaultsExec ? pickStr(defaultsExec, 'backend') : undefined);
    const executionBackend = rawBackend?.toLowerCase() === 'open_code' ? 'opencode' : rawBackend;
    return {
        id, defaults, revision: pickNum(o, 'revision'), name, description: pickStr(o, 'description', 'responsibilities'),
        role: pickStr(o, 'role'), systemPrompt: pickStr(o, 'systemPrompt', 'system_prompt') ?? (defaults ? pickStr(defaults, 'systemPrompt') : undefined),
        modelOverride: pickStr(o, 'modelOverride', 'model_override'), allowedTools: rawTools ? strList(rawTools) : undefined,
        subagentCallable: (defaults ? pickBool(defaults, 'subagentCallable') : undefined) ?? pickBool(o, 'subagent_callable') ?? true,
        color: pickStr(o, 'color'), enabled: o.enabled !== false && !['disabled', 'archived'].includes(String(o.availability ?? '').toLowerCase()),
        executionBackend,
        defaultWorkspaceMode: rawMode === 'worktree' || rawMode === 'inherit' ? rawMode : undefined,
        defaultVerifyCmd: pickStr(o, 'defaultVerifyCmd', 'default_verify_cmd'),
    };
}

function parseRoomItem(raw: unknown): V2AgentRoom | null {
    const o = asObj(raw);
    if (!o) return null;
    const id = String(o.id ?? o.room_id ?? o.roomId ?? '').trim();
    if (!id) return null;
    const rawIds = pickArr(o, 'participant_expert_ids', 'participantExpertIds')
        ?? (Array.isArray(o.participants) ? o.participants.map(p => (typeof p === 'string' ? p : String(asObj(p)?.id ?? ''))) : []);
    return {
        id, name: String(o.name ?? o.title ?? id).trim() || id, workspaceRoot: pickStr(o, 'workspace_root', 'workspaceRoot'),
        participantExpertIds: strList(rawIds), sessionId: pickStr(o, 'session_id', 'sessionId'),
        createdAtMs: pickNum(o, 'created_at_ms', 'createdAtMs'), updatedAtMs: pickNum(o, 'updated_at_ms', 'updatedAtMs'),
    };
}

export async function fetchV2AgentRoomsDirectory(signal?: AbortSignal): Promise<V2AgentRoomsDirectory> {
    return parseAgentDirectory(await api<Obj>('/api/agent-rooms', { signal }));
}

// The existing read-only template command returns the directory in the same
// response. Keep display translations separate from saved handles and drafts.
export type ExpertLabels = ReadonlyMap<string, { name: Obj; description: Obj }>;

export async function fetchV2ExpertCatalog(signal?: AbortSignal) {
    const res = await postJson<Obj>('/api/agent-rooms', { command: { type: 'list_role_templates' } }, signal);
    const catalog = pickObj(res, 'result');
    const labels = new Map<string, { name: Obj; description: Obj }>();
    for (const raw of catalog ? pickArr(catalog, 'templates') ?? [] : []) {
        const item = asObj(raw);
        if (!item) continue;
        const id = pickStr(item, 'id'), name = pickObj(item, 'name'), description = pickObj(item, 'description');
        if (id && name && description) labels.set(id, { name, description });
    }
    return { ...parseAgentDirectory(res), labels };
}

export function expertDisplay(expert: V2Expert, labels: ExpertLabels, language: string) {
    const id = expert.defaults?.roleTemplateId;
    const template = typeof id === 'string' && expert.revision === 1 ? labels.get(id) : undefined;
    const localized = (field: 'name' | 'description') => {
        const copy = template?.[field];
        const original = expert[field];
        return copy && original === copy.en ? pickStr(copy, language) ?? original : original;
    };
    return { name: localized('name') ?? expert.name, description: localized('description') };
}

function parseAgentDirectory(res: Obj): V2AgentRoomsDirectory {
    const roleTemplates = mapObjList<V2RoleTemplate>(pickArr(res, 'roleTemplates', 'role_templates'), t => {
        const id = String(t.id ?? '');
        if (!id) return null;
        const tp = pickObj(t, 'tool_pack');
        return {
            id, name: String(t.name ?? t.title ?? id), description: pickStr(t, 'description'), role: pickStr(t, 'role'),
            systemPrompt: pickStr(t, 'system_prompt', 'prompt'),
            suggestedTools: strList(pickArr(t, 'suggested_tools', 'suggestedTools') ?? (tp ? pickArr(tp, 'tools') : undefined)),
        };
    });
    const executionBackends = mapObjList<V2ExecutionBackendOption>(pickArr(res, 'executionBackends', 'execution_backends'), b => {
        const id = String(b.id ?? '');
        return id ? { id, displayName: String(b.display_name ?? b.displayName ?? id), kind: b.kind === 'builtin' ? 'builtin' : 'external_cli', installed: b.installed !== false } : null;
    });
    return {
        hostId: String(res.host_id ?? res.hostId ?? 'local'),
        rooms: (pickArr(res, 'rooms') ?? []).map(parseRoomItem).filter((r): r is V2AgentRoom => !!r),
        experts: (pickArr(res, 'experts') ?? []).map(parseExpertItem).filter((e): e is V2Expert => !!e),
        roleTemplates, executionBackends,
    };
}

export async function upsertV2Expert(
    input: { id?: string; expectedRevision?: number; defaults?: Obj; name: string; role?: string; description?: string; systemPrompt?: string; modelOverride?: string | null; allowedTools?: string[]; subagentCallable?: boolean; color?: string; executionBackend?: string | null; defaultWorkspaceMode?: 'inherit' | 'worktree' | null; defaultVerifyCmd?: string | null },
    signal?: AbortSignal,
): Promise<V2AgentRoomsDirectory> {
    const trimOrNull = (v?: string | null) => (v?.trim() ? v.trim() : null);
    await postJson('/api/agent-rooms', {
        command: {
            type: 'configure_agent',
            input: {
                ...(input.id ? { id: input.id, expert_id: input.id } : {}),
                expected_agent_revision: input.expectedRevision, name: input.name.trim(), role: input.role?.trim() || 'specialist',
                description: input.description?.trim() ?? '', system_prompt: input.systemPrompt?.trim() ?? '',
                ...(input.modelOverride !== undefined ? { model_override: trimOrNull(input.modelOverride) } : {}),
                ...(input.executionBackend !== undefined ? { execution_backend: trimOrNull(input.executionBackend) } : {}),
                ...(input.defaultWorkspaceMode !== undefined ? { default_workspace_mode: input.defaultWorkspaceMode || null } : {}),
                ...(input.defaultVerifyCmd !== undefined ? { default_verify_cmd: trimOrNull(input.defaultVerifyCmd) } : {}),
                allowed_tools: input.allowedTools ?? [],
                defaults: { ...input.defaults, systemPrompt: input.systemPrompt?.trim() ?? '', allowedTools: input.allowedTools ?? [], subagentCallable: input.subagentCallable ?? true },
                ...(input.color ? { color: input.color } : {}),
            },
        },
    }, signal);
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
        if (res.conversationId != null && (typeof res.conversationId !== 'string'
            || !sameConversationId(res.conversationId, conversationId))) throw new Error('chatResource.invalidResponse');
        const raw = pickArr(res, 'artifacts', 'items') ?? (Array.isArray(res) ? (res as unknown[]) : []);
        return mapObjList(raw, (entry, idx) => {
            const item = pickObj(entry, 'item') ?? entry;
            const createdMs = firstNum(item.createdAtMs, item.created_at_ms, entry.createdAtMs, entry.created_at_ms);
            const artifact: V2Artifact = {
                id: String(entry.id ?? item.id ?? item.artifact_id ?? item.artifactId ?? pickObj(item, 'identity')?.surface_id ?? (entry.seq != null ? `art-seq-${entry.seq}-${idx}` : `art-${idx}`)),
                title: String(item.title ?? item.name ?? item.filename ?? item.path ?? entry.title ?? entry.name ?? entry.path ?? item.summary ?? `Artifact ${idx + 1}`),
                kind: String(entry.kind ?? item.kind ?? item.type ?? 'file'), path: firstString(item.path, entry.path),
                mimeType: firstString(item.mimeType, item.mime_type, entry.mimeType, entry.mime_type),
                size: firstNum(item.byteCount, item.size, item.byte_count, item.size_bytes, entry.size),
                content: firstString(item.content, item.text, entry.content), preview: firstString(item.preview, item.summary, entry.preview, entry.summary),
                seq: firstNum(item.seq, entry.seq),
                createdAt: firstString(item.createdAt, item.created_at, entry.createdAt, entry.created_at) ?? (createdMs !== undefined ? new Date(createdMs).toLocaleString() : undefined),
                messageId: firstString(item.messageId, item.message_id, entry.messageId, entry.message_id),
            };
            if (entry.source !== 'conversation_resource' && item.source !== 'conversation_resource') return artifact;
            artifact.resource = true;
            try {
                const resource = parseConversationResource(item, conversationId);
                if (resource.resourceId !== artifact.id) throw new Error('chatResource.invalidResponse');
                const file = item.path || (typeof item.uri === 'string' && item.uri.startsWith('file://'));
                const url = file
                    ? `${conversationUrl(resource.conversationId)}/artifacts/${encodeConversationSegment(resource.resourceId)}`
                    : conversationResourceUrl(resource.conversationId, resource.resourceId);
                const type = resource.mimeType.split(';')[0].trim().toLowerCase();
                artifact.title = resource.displayName;
                artifact.size = resource.byteCount;
                artifact.mimeType = type;
                artifact.downloadUrl = url;
                if (type === 'application/pdf') {
                    if (resource.byteCount > MAX_PDF_BYTES || file) artifact.resourceUnavailable = true;
                    else artifact.pdfUrl = url;
                } else if (['image/png', 'image/jpeg', 'image/gif', 'image/webp'].includes(type)) {
                    artifact.imageUrl = url;
                    artifact.kind = 'image';
                }
            } catch {
                // One unsupported legacy attachment must not conceal the rest of the list.
                artifact.resourceUnavailable = true;
            }
            return artifact;
        });
    }, []);
}

export async function searchV2ConversationRecall(conversationId: string, query: string, signal?: AbortSignal): Promise<V2RecallHit[]> {
    const trimmed = query.trim();
    if (!trimmed) return [];
    const res = await postJson<Obj>(`${conversationUrl(conversationId)}/recall`, { query: trimmed }, signal);
    return mapObjList(pickArr(res, 'hits', 'matches', 'events', 'results'), (item, idx) => {
        const payload = pickObj(item, 'payload') ?? item;
        const snippet = String(item.snippet ?? item.text ?? payload.text ?? payload.content ?? payload.summary ?? '');
        if (!snippet) return null;
        const seq = pickNum(item, 'seq'), createdMs = pickNum(item, 'createdAtMs', 'created_at_ms');
        return {
            messageId: String(item.messageId ?? item.message_id ?? item.id ?? (seq != null ? `msg-${seq}` : `hit-${idx}`)),
            seq, ordinal: pickNum(item, 'message_ordinal') ?? seq ?? idx + 1,
            role: String(item.role ?? payload.role ?? item.kind ?? 'message'), snippet,
            timestamp: pickStr(item, 'createdAt', 'created_at') ?? (createdMs !== undefined ? new Date(createdMs).toLocaleString() : undefined),
        };
    });
}

export async function searchV2Documents(query: string, signal?: AbortSignal): Promise<V2DocumentSearchHit[]> {
    const trimmed = query.trim();
    if (!trimmed) return [];
    const res = await postJson<Obj>('/api/documents/search', { query: trimmed }, signal);
    const hits: V2DocumentSearchHit[] = [], seen = new Set<string>();
    const pushDocs = (arr: unknown, defaultKind: V2DocumentSearchHit['kind']) => {
        for (const item of mapObjList(arr, (o, i) => {
            const kind: V2DocumentSearchHit['kind'] = o.kind === 'memory' || o.kind === 'file' || o.kind === 'document' ? o.kind : defaultKind;
            const id = String(o.id ?? o.chunk_id ?? o.path ?? `${kind}-${i}`);
            if (seen.has(`${kind}:${id}`)) return null;
            seen.add(`${kind}:${id}`);
            return { id, kind, title: String(o.title ?? o.source_name ?? o.name ?? o.path ?? `Match ${i + 1}`), snippet: pickStr(o, 'snippet', 'content', 'text'), path: pickStr(o, 'path', 'location'), sourceId: pickStr(o, 'source_id', 'sourceId'), score: pickNum(o, 'score') };
        })) hits.push(item);
    };
    pushDocs(res.documents, 'document'); pushDocs(res.chunks, 'document'); pushDocs(res.results, 'document');
    pushDocs(res.memory, 'memory'); pushDocs(res.files, 'file');
    return hits;
}

export async function indexV2DataSource(sourceId: string, signal?: AbortSignal): Promise<{ ok: boolean; indexedChunks?: number; message?: string }> {
    const res = await postJson<Obj>(`/api/data-sources/${encodeURIComponent(sourceId)}/index`, {}, signal);
    return { ok: res.ok !== false, indexedChunks: pickNum(res, 'indexed_chunks', 'indexedChunks', 'chunks'), message: pickStr(res, 'message') };
}

const VALID_PLAN_STATUSES = new Set<V2ConversationPlan['status']>(['draft', 'proposed', 'pending', 'awaiting_approval', 'approved', 'rejected', 'executing', 'completed']);

function parsePlanResponse(raw: unknown): V2ConversationPlan {
    const o = asObj(raw) ?? {}, inner = pickObj(o, 'plan') ?? o;
    const enabled = Boolean(o.enabled ?? o.planMode ?? o.plan_mode ?? inner.enabled ?? false);
    const rawSt = String(inner.status ?? o.status ?? (enabled ? 'draft' : 'idle')).toLowerCase();
    const mapped = rawSt === 'pending_approval' ? 'awaiting_approval' : rawSt;
    const status: V2ConversationPlan['status'] = VALID_PLAN_STATUSES.has(mapped as V2ConversationPlan['status']) ? (mapped as V2ConversationPlan['status']) : 'idle';
    const steps: V2ConversationPlanStep[] = (pickArr(inner, 'steps') ?? pickArr(o, 'steps') ?? [])
        .map((s, idx): V2ConversationPlanStep | null => {
            if (typeof s === 'string') return { id: `step-${idx}`, title: s };
            const so = asObj(s);
            const title = so ? String(so.title ?? so.description ?? so.step ?? so.content ?? '').trim() : '';
            return so && title ? { id: pickStr(so, 'id') ?? `step-${idx}`, title, status: pickStr(so, 'status'), detail: pickStr(so, 'detail') } : null;
        })
        .filter((s): s is V2ConversationPlanStep => s !== null);
    return {
        enabled, status, summary: firstString(inner.summary, inner.title, o.summary, o.title),
        markdown: firstString(inner.markdown, inner.content, o.markdown), steps, updatedAt: pickStr(inner, 'updatedAt', 'updated_at'),
    };
}

export const getV2ConversationPlan = (conversationId: string, signal?: AbortSignal) =>
    orOn404(async () => parsePlanResponse(await api<Obj>(`${conversationUrl(conversationId)}/plan`, { signal })), { enabled: false, status: 'idle', steps: [] });

export async function updateV2ConversationPlan(
    conversationId: string, payload: { enabled?: boolean; action?: 'enable' | 'disable' | 'approve' | 'reject' | 'clear'; feedback?: string }, signal?: AbortSignal,
): Promise<V2ConversationPlan> {
    return parsePlanResponse(await postJson<Obj>(`${conversationUrl(conversationId)}/plan`, {
        ...(payload.enabled !== undefined ? { enabled: payload.enabled, plan_mode: payload.enabled } : {}),
        ...(payload.action ? { action: payload.action } : {}),
        ...(payload.feedback ? { feedback: payload.feedback } : {}),
    }, signal));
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
    const assignment = parseVerifyAssignment(o.assignment);
    const title = assignment?.name ?? String(o.title ?? o.label ?? o.name ?? o.content ?? o.subject ?? o.task ?? o.goal ?? o.prompt ?? '').trim();
    if (!id || !title) return null;
    const updatedAtMs = pickNum(o, 'updated_at_ms', 'updatedAtMs');
    const checkNumber = pickNum(o, 'verify_check_number', 'verifyCheckNumber');
    const lineage = pickObj(o, 'lineage');
    return {
        id, title, assignment,
        parentId: pickNonBlank(o, 'parent_task_id', 'parentTaskId', 'parent_id', 'parentId') ?? (lineage && pickNonBlank(lineage, 'parent_task_id')),
        claimedByNodeId: pickTrim(o, 'claimed_by_node_id'), modelSource: pickTrim(o, 'model_source'),
        verifyCheckNumber: checkNumber && Number.isSafeInteger(checkNumber) && checkNumber > 0 ? checkNumber : undefined,
        status: normalizeSubagentTaskStatus(o.status ?? o.state), kind: pickStr(o, 'kind', 'type'),
        waitingForCoordinator: pickBool(o, 'waiting_for_coordinator', 'waitingForCoordinator'),
        agent: pickStr(o, 'agent', 'expert', 'role', 'expert_name'), detail: pickStr(o, 'detail', 'summary', 'message', 'current_step'),
        progress: pickNum(o, 'progress'), updatedAt: pickStr(o, 'updated_at', 'updatedAt') ?? (updatedAtMs !== undefined ? new Date(updatedAtMs).toLocaleTimeString() : undefined),
        childSessionId: pickNonBlank(o, 'child_session_id', 'childSessionId'), worktreePath: pickNonBlank(o, 'worktree_path', 'worktreePath'),
        branch: pickNonBlank(o, 'branch'), activeTool: pickNonBlank(o, 'active_tool', 'activeTool'), steps: pickNum(o, 'steps'),
        updatedAtMs, executionBackend: pickTrim(o, 'execution_backend', 'executionBackend'),
        resolvedModel: pickTrim(o, 'resolved_model', 'resolvedModel', 'model'), reasoningEffort: pickTrim(o, 'reasoning_effort', 'reasoningEffort'),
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
        if (signal.aborted || (owner != null && (typeof owner !== 'string' || !sameConversationId(owner, conversationId)))) return;
        const projection = event.taskProjection ?? event.task_projection ?? event.projection;
        const nested = projection as Record<string, unknown> | undefined;
        if (nested?.session_id != null && (typeof nested.session_id !== 'string' || !sameConversationId(nested.session_id, conversationId))) return;
        const raw = event.tasks ?? nested?.tasks ?? event.items ?? nested?.items;
        const byId = asObj(raw);
        // The durable projection is keyed by ID. The HTTP task_list_v1 feed
        // already supplies an ordered array of the same summaries.
        const rows = byId && Array.isArray(nested?.order)
            ? nested.order.filter(id => typeof id === 'string' && Object.hasOwn(byId, id)).map(id => byId[id])
            : raw;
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

function parseWorktreeItem(raw: unknown): V2GitWorktree | null {
    const o = asObj(raw);
    if (!o) return null;
    // Whitespace and line breaks can be part of a real path. Use it verbatim for Git.
    const path = pickStr(o, 'path', 'worktree');
    if (!path || !path.trim()) return null;
    const branch = pickStr(o, 'branch', 'ref', 'name') ?? '';
    return {
        id: pickTrim(o, 'id') || path, path, branch, head: pickStr(o, 'head', 'commit'),
        isMain: o.is_main === true || o.isMain === true || o.main === true,
        detached: o.detached === true || !branch,
        locked: o.locked === true, prunable: o.prunable === true, dirty: o.dirty === true,
        status: pickStr(o, 'status'),
    };
}

function parseWorktrees(res: Obj) {
    const rows = pickArr(res, 'worktrees', 'items') ?? (Array.isArray(res) ? res : undefined);
    if (!rows || res.ok === false) throw new Error('review.invalid');
    const worktrees = rows.map(row => {
        const entry = parseWorktreeItem(row);
        if (!entry) throw new Error('review.invalid');
        return entry;
    });
    if (new Set(worktrees.map(item => item.id)).size !== worktrees.length) throw new Error('review.invalid');
    return { isRepository: res.isRepository !== false, worktrees };
}

const worktreesUrl = (id: string) => `${conversationUrl(id)}/workspace/worktrees`;

export async function listV2WorkspaceWorktrees(id: string, signal?: AbortSignal) {
    return parseWorktrees(await api<Obj>(worktreesUrl(id), { signal, cache: 'no-store' }));
}

async function postWorktreeAction(id: string, root: string, body: Obj, signal?: AbortSignal) {
    const raw = await postJson<Obj>(worktreesUrl(id), { ...body, workspace_root: root }, signal);
    if (raw.ok !== true) throw new Error('review.invalid');
    return {
        updated: Array.isArray(raw.worktrees) ? parseWorktrees(raw) : undefined,
        alreadyIntegrated: asObj(raw.result)?.already_up_to_date === true,
    };
}

export function createV2WorkspaceWorktree(
    id: string, root: string, payload: { branch: string; path?: string; baseRef?: string }, signal?: AbortSignal,
) {
    return postWorktreeAction(id, root, {
        action: 'create', branch: payload.branch.trim(),
        ...(payload.path?.trim() ? { path: payload.path } : {}),
        ...(payload.baseRef?.trim() ? { base_ref: payload.baseRef.trim() } : {}),
    }, signal);
}

type WorktreeTarget = Pick<V2GitWorktree, 'id' | 'path' | 'branch' | 'head'>;

export function integrateV2WorkspaceWorktree(id: string, root: string, w: WorktreeTarget, signal?: AbortSignal) {
    return postWorktreeAction(id, root, { action: 'integrate', id: w.id, path: w.path, branch: w.branch, head: w.head }, signal);
}

export function removeV2WorkspaceWorktree(id: string, root: string, w: WorktreeTarget, signal?: AbortSignal) {
    return postWorktreeAction(id, root, { action: 'remove', id: w.id, path: w.path, branch: w.branch, head: w.head, force: false }, signal);
}

const firstRecord = (v: unknown): Obj | null => Array.isArray(v) ? (v.map(asObj).find(Boolean) ?? null) : asObj(v);
const ACTIVE_OBSERVE_STATUSES = new Set(['running', 'streaming', 'working', 'waiting_permission', 'waiting_input', 'waiting_for_input']);

function parseTurnObservation(raw: unknown): V2TurnObservation {
    const outer = asObj(raw) ?? {}, o = pickObj(outer, 'result') ?? outer;
    const status = String(o.status ?? o.state ?? o.phase ?? '').toLowerCase();
    const toolCalls = parseV2ToolCalls(o.toolCalls ?? o.tool_calls, 'obs-tool');
    const rawPerm = ['pendingPermission', 'pending_permission', 'pendingPermissions', 'pending_permissions', 'permissions'].map(k => firstRecord(o[k])).find(Boolean) ?? null;
    const pendingPermission = rawPerm ? parsePermissionPrompt(rawPerm) : null;
    const rawQ = ['pendingQuestion', 'pending_question', 'pendingQuestions', 'pending_questions', 'questions'].map(k => firstRecord(o[k])).find(Boolean) ?? null;
    const pendingQuestion = rawQ ? parseUserQuestion(rawQ) : null;
    const pendingInteractions = Array.isArray(o.pending_interactions)
        ? parseRuntimeInteractions(o, pickTrim(o, 'conversationId', 'conversation_id') ?? '') : undefined;
    const needsResponse = pendingInteractions ? pendingInteractions.length > 0
        : o.needsResponse === true || o.needs_response === true || Boolean(pendingPermission) || Boolean(pendingQuestion);
    const active = o.active === true || o.running === true || o.in_progress === true || o.inProgress === true || needsResponse || ACTIVE_OBSERVE_STATUSES.has(status);
    return {
        active, needsResponse, status: status || undefined, runId: pickStr(o, 'run_id', 'runId'),
        text: pickStr(o, 'text', 'partial_text', 'content'), reasoning: pickStr(o, 'reasoning', 'partial_reasoning'),
        replyProgress: parseReplyProgress(o.reply_progress),
        toolCalls: toolCalls.length ? toolCalls : undefined, pendingInteractions, pendingPermission, pendingQuestion,
        usage: parseV2TokenUsage(o.usage), step: pickStr(o, 'step', 'current_step'),
    };
}

function mergeObservations(a: V2TurnObservation, b: V2TurnObservation): V2TurnObservation {
    if (a.runId && b.runId && a.runId !== b.runId) return b;
    return {
        ...a, ...b, active: a.active || b.active, needsResponse: a.needsResponse || b.needsResponse,
        pendingPermission: b.pendingPermission ?? a.pendingPermission ?? null,
        pendingQuestion: b.pendingQuestion ?? a.pendingQuestion ?? null,
        toolCalls: b.toolCalls?.length ? b.toolCalls : a.toolCalls,
        replyProgress: b.replyProgress ?? a.replyProgress,
        text: b.text ?? a.text, reasoning: b.reasoning ?? a.reasoning, usage: b.usage ?? a.usage,
    };
}

export async function observeV2ConversationProgress(conversationId: string, signal?: AbortSignal): Promise<V2TurnObservation> {
    let progressObs: V2TurnObservation | null = null;
    try {
        progressObs = parseTurnObservation(await api<Obj>(`${conversationUrl(conversationId)}/progress`, { signal }));
        if (progressObs.pendingInteractions || !progressObs.needsResponse || progressObs.pendingPermission || progressObs.pendingQuestion) return progressObs;
    } catch (cause) {
        if (signal?.aborted) throw cause;
    }
    try {
        const observeObs = parseTurnObservation(await api<Obj>(`${conversationUrl(conversationId)}/observe`, { signal }));
        return progressObs ? mergeObservations(progressObs, observeObs) : observeObs;
    } catch (cause) {
        if (!progressObs || signal?.aborted) throw cause;
        return progressObs;
    }
}

export async function streamV2ConversationObserve(
    conversationId: string,
    callbacks: V2StreamCallbacks & { onSnapshot?: (obs: V2TurnObservation) => boolean | void },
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
        if (callbacks.onSnapshot?.(obs) === false) return;
        while (obs.active && !signal?.aborted) {
            await sleepWithAbort(900, signal);
            if (signal?.aborted) break;
            obs = await observeV2ConversationProgress(conversationId, signal);
            if (callbacks.onSnapshot?.(obs) === false) return;
        }
        if (!obs.active) {
            callbacks.onTurnCompleted?.(obs.text, obs.usage ?? undefined, undefined, undefined, obs.replyProgress);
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
export const isActiveConversationPhase = (phase: V2ConversationPhase) => phase === 'running' || phase === 'waiting_interaction' || phase === 'cancelling';

export interface V2ConversationControlState {
    draft_text: string; draft_attachments: V2Attachment[]; draft_experts?: V2Expert[];
    permission_profile: V2PermissionProfile; plan_mode: boolean; projection_cursor: number;
    model_override?: string | null; reasoning_effort?: string | null; active_toolset_ids?: string[]; updated_at_ms: number;
}
export type V2ConversationControlPatch = Partial<Omit<V2ConversationControlState, 'updated_at_ms'>>;
export interface V2RuntimePendingInteraction {
    kind: 'approval' | 'user_question' | 'device_tool'; request_id: string; conversation_id: string;
    run_id?: string | null; target_key?: string | null; capability?: string | null; client_id?: string | null;
    tool_name?: string; reason?: string; risk_level?: 'normal' | 'high'; allow_session_grant?: boolean;
    target_preview?: string; suggested_prefix?: string | null; arguments?: unknown; question?: string; options?: string[];
    created_at_ms?: number; expires_at_ms?: number;
}
export interface V2LiveTurnSnapshot {
    run_id: string; model: string; text: string; reasoning: string;
    reply_progress?: V2ReplyProgress;
    tool_calls: Array<{ call_id: string; name: string; arguments?: unknown; status: 'running' | 'completed' | 'failed'; cancelled?: boolean; is_error?: boolean; summary?: string; started_at_ms?: number; finished_at_ms?: number; stage?: string; title?: string }>;
    ui_surfaces: unknown[]; expert_replies: unknown[]; execution_backend?: string | null;
    reply_attribution?: ReplyAttribution | null; replyAttribution?: ReplyAttribution | null; compaction_notice?: string | null;
    usage?: V2TokenUsage; stage?: string | null; stage_detail?: string | null; step_count?: number | null;
    stage_timeline?: V2StageTimelineEntry[]; started_at_ms: number; updated_at_ms: number;
}
export interface V2QueuedMessageItem { id: string; content: string; mode: 'queue' | 'steer' | string; created_at_ms: number; }
export interface V2ConversationRuntimeSnapshot {
    handoff?: HandoffStatus;
    schema_version: number; conversation_id: string; revision: number; phase: V2ConversationPhase;
    active_run_id?: string | null; live_turn?: V2LiveTurnSnapshot | null; pending_interactions: V2RuntimePendingInteraction[];
    control: V2ConversationControlState; queued_messages?: V2QueuedMessageItem[]; background_tasks: V2SubagentTask[];
    last_error?: string | null; last_error_detail?: CanonicalError | null; updated_at_ms: number;
}

type QueueMutResult = { ok: boolean; item: V2QueuedMessageItem; queued_messages: V2QueuedMessageItem[]; cancelled_active: boolean };
export const enqueueV2ConversationMessage = (id: string, content: string, mode: 'queue' | 'steer' = 'queue', expectedRunId?: string) =>
    postJson<QueueMutResult>(`${conversationUrl(id)}/queue`, { content, mode, expected_run_id: expectedRunId });
export const steerV2QueuedMessageNow = (id: string, itemId: string, expectedRunId: string) =>
    postJson<QueueMutResult>(`${conversationUrl(id)}/queue/${encodeURIComponent(itemId)}/steer`, { expected_run_id: expectedRunId });
export const removeV2QueuedMessage = (id: string, itemId: string) =>
    api<{ ok: boolean; removed: boolean; queued_messages: V2QueuedMessageItem[] }>(`${conversationUrl(id)}/queue/${encodeURIComponent(itemId)}`, { method: 'DELETE' });
export const popV2QueuedMessage = (id: string) =>
    postJson<{ ok: boolean; item: V2QueuedMessageItem | null; queued_messages: V2QueuedMessageItem[] }>(`${conversationUrl(id)}/queue/pop`, {});

export type V2PendingPrompt = { requestId: string; permission?: V2PermissionPrompt; question?: V2UserQuestion };

/** InteractionHub defines a single FIFO, including device requests completed out of band. */
export function projectPendingInteractions(owner: string, items: V2RuntimePendingInteraction[]): V2PendingPrompt[] {
    const prompts: V2PendingPrompt[] = [];
    for (const item of items) {
        if (!sameConversationId(item.conversation_id, owner)) continue;
        const prompt: V2PendingPrompt = { requestId: item.request_id };
        if (item.kind === 'approval') prompt.permission = parsePermissionPrompt({ ...item, arguments: item.arguments ?? {} }) ?? undefined;
        if (item.kind === 'user_question') prompt.question = parseUserQuestion({ ...item }) ?? undefined;
        prompts.push(prompt);
    }
    return prompts;
}

export interface V2ExecutionBackendUsageBucket { id: string; group: string; window: string; remaining_percent: number; reset_time?: string | null; }
export interface V2ExecutionBackendUsageQuota {
    available: boolean; source?: string; plan_type?: string | null; allowed?: boolean; limit_reached?: boolean;
    used_percent?: number | null; remaining_percent?: number | null; window_seconds?: number | null; reset_after_seconds?: number | null;
    reset_at?: string | number | null; queried_at_ms?: number | null;
    has_credits?: boolean; unlimited?: boolean; credits_balance?: string | null; summary?: string | null;
    buckets?: V2ExecutionBackendUsageBucket[]; error?: string | null;
}
export interface V2ExecutionBackendModelOption { id: string; display_name: string; is_default?: boolean; supports_reasoning?: boolean; reasoning_efforts?: string[]; default_reasoning_effort?: string | null; context_window?: number | null; }
export interface V2ExecutionBackendInstallCommand { via: string; command: string; }
export interface V2ExecutionBackendUsageItem {
    id: string; display_name: string; available: boolean; version?: string | null; default_model_id?: string | null;
    default_reasoning_effort?: string | null; models?: V2ExecutionBackendModelOption[];
    install_commands?: V2ExecutionBackendInstallCommand[]; usage_quota?: V2ExecutionBackendUsageQuota | null;
}

export async function getV2ExecutionBackendsUsage(refresh = false, signal?: AbortSignal): Promise<V2ExecutionBackendUsageItem[]> {
    const raw = await api<{ backends?: V2ExecutionBackendUsageItem[] }>(`/api/execution-backends/usage${refresh ? '?refresh=1' : ''}`, { signal });
    return Array.isArray(raw?.backends) ? raw.backends : [];
}

export const getV2ConversationRuntimeSnapshot = async (conversationId: string, signal?: AbortSignal) =>
    parseRuntimeSnapshot(conversationId, await api<Obj>(`${conversationUrl(conversationId)}/runtime-snapshot`, { signal }));

/** Old hosts may ignore Prefer and return the full snapshot. Both acknowledge the same write. */
export async function saveV2ConversationDraft(
    conversationId: string,
    patch: Pick<V2ConversationControlPatch, 'draft_attachments' | 'draft_experts'> & { draft_text: string },
    signal: AbortSignal,
    keepalive = false,
    handoffKey?: string,
): Promise<void> {
    const body = JSON.stringify(patch);
    await api(`${conversationUrl(conversationId)}/runtime-state`, {
        method: 'PATCH', signal, headers: { Prefer: 'return=minimal', ...(handoffKey ? { 'X-Nola-Handoff-Key': handoffKey } : {}) }, body,
        keepalive: keepalive && new Blob([body]).size <= 64 * 1024,
    });
}

export async function patchV2ConversationRuntimeState(conversationId: string, patch: V2ConversationControlPatch, signal?: AbortSignal, keepalive = false) {
    const body = JSON.stringify(patch);
    return parseRuntimeSnapshot(conversationId, await api<Obj>(`${conversationUrl(conversationId)}/runtime-state`, {
        method: 'PATCH', body, keepalive: keepalive && new Blob([body]).size <= 64 * 1024, signal,
    }));
}

function parseRuntimeInteractions(raw: Obj, fallbackConversationId: string): V2RuntimePendingInteraction[] {
    return mapObjList<V2RuntimePendingInteraction>(pickArr(raw, 'pending_interactions'), o => {
        const request_id = pickTrim(o, 'request_id');
        if (!request_id || (o.kind !== 'approval' && o.kind !== 'user_question' && o.kind !== 'device_tool')) return null;
        return {
            kind: o.kind, request_id, conversation_id: String(o.conversation_id ?? fallbackConversationId),
            run_id: pickStr(o, 'run_id') ?? null, target_key: pickStr(o, 'target_key') ?? null,
            capability: pickStr(o, 'capability') ?? null, client_id: pickStr(o, 'client_id') ?? null,
            tool_name: pickStr(o, 'tool_name'), reason: pickStr(o, 'reason'), risk_level: parseRiskLevel(o.risk_level),
            allow_session_grant: pickBool(o, 'allow_session_grant'), target_preview: pickNonBlank(o, 'target_preview'),
            suggested_prefix: parseSuggestedPrefix(o.suggested_prefix ?? o.suggestedPrefix), arguments: o.arguments,
            question: pickStr(o, 'question'), options: Array.isArray(o.options) ? o.options.map(String) : undefined,
            created_at_ms: pickNum(o, 'created_at_ms'), expires_at_ms: pickNum(o, 'expires_at_ms'),
        };
    });
}

export function parseRuntimeSnapshot(fallbackConversationId: string, raw: Obj): V2ConversationRuntimeSnapshot {
    if (raw.conversation_id != null && (typeof raw.conversation_id !== 'string' || !sameConversationId(raw.conversation_id, fallbackConversationId))) {
        throw new Error('chatConversations.invalidResponse');
    }
    const ctrlRaw = pickObj(raw, 'control') ?? {};
    const rawPhase = String(raw.phase ?? 'idle');
    const phase: V2ConversationPhase = rawPhase === 'running' || rawPhase === 'waiting_interaction' || rawPhase === 'cancelling' || rawPhase === 'failed' ? rawPhase : 'idle';
    const pending_interactions = parseRuntimeInteractions(raw, fallbackConversationId);
    const lt = pickObj(raw, 'live_turn');
    const live_turn: V2LiveTurnSnapshot | null = lt ? (() => {
        const timeline = parseV2StageTimeline(lt.stage_timeline ?? lt.stageTimeline);
        return {
            ...(lt as unknown as V2LiveTurnSnapshot),
            reply_progress: parseReplyProgress(lt.reply_progress),
            reply_attribution: parseReplyAttribution(lt.reply_attribution ?? lt.replyAttribution) ?? null,
            stage: pickTrim(lt, 'stage') ?? null, stage_detail: pickTrim(lt, 'stage_detail', 'stageDetail') ?? null,
            step_count: pickNonNegInt(lt, 'step_count', 'stepCount') ?? null, stage_timeline: timeline.length ? timeline : undefined,
        };
    })() : null;
    const queued_messages = mapObjList<V2QueuedMessageItem>(pickArr(raw, 'queued_messages', 'queuedMessages'), o => {
        const id = pickTrim(o, 'id'), content = pickStr(o, 'content');
        return id && content !== undefined ? { id, content, mode: pickStr(o, 'mode') ?? 'queue', created_at_ms: pickNum(o, 'created_at_ms', 'createdAtMs') ?? 0 } : null;
    });
    const lastErrorDetail = parseCanonicalError(raw.last_error_detail) ?? null;
    return {
        handoff: handoffStatus(raw.handoff, fallbackConversationId),
        schema_version: Number(raw.schema_version ?? 1), conversation_id: String(raw.conversation_id ?? fallbackConversationId),
        revision: Number(raw.revision ?? 0), phase, active_run_id: pickStr(raw, 'active_run_id') ?? null,
        live_turn, pending_interactions,
        control: {
            draft_text: pickStr(ctrlRaw, 'draft_text') ?? '',
            draft_attachments: Array.isArray(ctrlRaw.draft_attachments)
                ? ctrlRaw.draft_attachments
                    .filter(x => typeof x?.name === 'string' && (typeof x?.mimeType === 'string' || typeof x?.mime_type === 'string'))
                    .map(x => (typeof x.mimeType === 'string' ? x : { ...x, mimeType: x.mime_type }))
                : [],
            draft_experts: Array.isArray(ctrlRaw.draft_experts) ? ctrlRaw.draft_experts.map(parseExpertItem).filter((x): x is V2Expert => x !== null) : [],
            permission_profile: parsePermissionProfile(ctrlRaw.permission_profile), plan_mode: ctrlRaw.plan_mode === true,
            projection_cursor: Number(ctrlRaw.projection_cursor ?? 0), model_override: pickStr(ctrlRaw, 'model_override') ?? null,
            reasoning_effort: pickStr(ctrlRaw, 'reasoning_effort') ?? null,
            active_toolset_ids: Array.isArray(ctrlRaw.active_toolset_ids) ? ctrlRaw.active_toolset_ids.filter((x): x is string => typeof x === 'string' && x.trim().length > 0) : [],
            updated_at_ms: Number(ctrlRaw.updated_at_ms ?? 0),
        },
        queued_messages, background_tasks: parseTaskList(pickArr(raw, 'background_tasks', 'backgroundTasks') ?? []),
        last_error: pickStr(raw, 'last_error') ?? lastErrorDetail?.user_message ?? null,
        last_error_detail: lastErrorDetail, updated_at_ms: Number(raw.updated_at_ms ?? 0),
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
    id: string; run_id: string; title: string; prompt?: string; role_kind: 'subagent' | 'expert'; role?: 'subagent' | 'expert';
    expert_id?: string | null; expert_name?: string | null; backend: string; model?: string | null; status: string;
    workspace_mode: 'inherit' | 'worktree'; branch?: string | null; worktree_path?: string | null;
    verify_cmd?: string | null; verify_output?: string | null; output_summary?: string | null; summary?: string | null;
    error?: string | null; created_at_ms?: number; started_at_ms?: number | null; finished_at_ms?: number | null; updated_at_ms: number;
}
export interface OrchestrationRun {
    id: string; conversation_id?: string | null; title: string; workspace_root: string; merge_policy: 'cautious' | 'allow_all' | string;
    max_concurrency?: number | null; status: string; work_item_ids?: string[]; work_items: OrchestrationWorkItem[]; created_at_ms: number; updated_at_ms: number;
}
export interface OrchestrationWorkDiff {
    ok?: boolean; work_id: string; branch?: string | null; worktree_path?: string | null; status?: string;
    git_status?: string; diff_stat?: string; diff_patch?: string; verify_output?: string | null; stat?: string; diff?: string; error?: string;
}

function parseOrchestrationWorkItem(o: Obj): OrchestrationWorkItem | null {
    const id = pickTrim(o, 'id');
    if (!id) return null;
    const role_kind: 'subagent' | 'expert' = (pickStr(o, 'role_kind', 'role') ?? '').trim().toLowerCase() === 'expert' ? 'expert' : 'subagent';
    const output_summary = pickStr(o, 'output_summary', 'summary') ?? null;
    return {
        id, run_id: pickStr(o, 'run_id') ?? '', title: pickStr(o, 'title') ?? id, prompt: pickStr(o, 'prompt'),
        role_kind, role: role_kind, expert_id: pickStr(o, 'expert_id') ?? null, expert_name: pickStr(o, 'expert_name') ?? null,
        backend: pickStr(o, 'backend') ?? 'nola', model: pickStr(o, 'model') ?? null, status: pickStr(o, 'status') ?? 'queued',
        workspace_mode: (pickStr(o, 'workspace_mode') ?? '').trim().toLowerCase() === 'inherit' ? 'inherit' : 'worktree',
        branch: pickStr(o, 'branch') ?? null, worktree_path: pickStr(o, 'worktree_path') ?? null,
        verify_cmd: pickStr(o, 'verify_cmd') ?? null, verify_output: pickStr(o, 'verify_output') ?? null,
        output_summary, summary: output_summary, error: pickStr(o, 'error') ?? null,
        created_at_ms: pickNum(o, 'created_at_ms'), started_at_ms: pickNum(o, 'started_at_ms') ?? null,
        finished_at_ms: pickNum(o, 'finished_at_ms') ?? null, updated_at_ms: pickNum(o, 'updated_at_ms') ?? 0,
    };
}

function parseOrchestrationRun(raw: Obj): OrchestrationRun | null {
    const r = pickObj(raw, 'run') ?? raw;
    const id = pickTrim(r, 'id');
    if (!id) return null;
    const work_items = mapObjList(pickArr(raw, 'work_items') ?? pickArr(r, 'work_items') ?? [], parseOrchestrationWorkItem);
    const rawItemIds = pickArr(r, 'work_item_ids');
    return {
        id, conversation_id: pickStr(r, 'conversation_id') ?? null, title: pickStr(r, 'title') ?? id,
        workspace_root: pickStr(r, 'workspace_root', 'repo_root') ?? '', merge_policy: pickStr(r, 'merge_policy') ?? 'cautious',
        max_concurrency: pickNum(r, 'max_concurrency') ?? null, status: pickStr(r, 'status') ?? 'running',
        work_item_ids: rawItemIds ? rawItemIds.filter((x): x is string => typeof x === 'string') : work_items.map(x => x.id),
        work_items, created_at_ms: pickNum(r, 'created_at_ms') ?? 0, updated_at_ms: pickNum(r, 'updated_at_ms') ?? 0,
    };
}

export async function fetchOrchestrationRuns(conversationId?: string, signal?: AbortSignal): Promise<OrchestrationRun[]> {
    const res = await api<Obj>(`/api/orchestration/runs${conversationId ? `?conversation_id=${encodeURIComponent(conversationId)}` : ''}`, { signal });
    return mapObjList(pickArr(res, 'runs') ?? [], parseOrchestrationRun);
}

export async function fetchOrchestrationWorkDiff(workId: string, signal?: AbortSignal): Promise<OrchestrationWorkDiff> {
    const raw = await api<Obj>(`/api/orchestration/work/${encodeURIComponent(workId)}/diff`, { signal });
    const diff_patch = pickStr(raw, 'diff_patch', 'diff') ?? '', diff_stat = pickStr(raw, 'diff_stat', 'stat') ?? '', error = pickStr(raw, 'error');
    return {
        ok: pickBool(raw, 'ok') ?? !error, work_id: pickStr(raw, 'work_id') ?? workId,
        branch: pickStr(raw, 'branch') ?? null, worktree_path: pickStr(raw, 'worktree_path') ?? null,
        status: pickStr(raw, 'status'), git_status: pickStr(raw, 'git_status') ?? '',
        diff_stat, diff_patch, verify_output: pickStr(raw, 'verify_output') ?? null, stat: diff_stat, diff: diff_patch, error,
    };
}

export const mergeOrchestrationWork = (workId: string, signal?: AbortSignal) => postJson<{ ok: boolean; error?: string }>(`/api/orchestration/work/${encodeURIComponent(workId)}/merge`, {}, signal);
export const discardOrchestrationWork = (workId: string, signal?: AbortSignal) => postJson<{ ok: boolean; error?: string }>(`/api/orchestration/work/${encodeURIComponent(workId)}/discard`, {}, signal);
export const cancelOrchestrationRun = (runId: string, signal?: AbortSignal) => postJson<{ ok: boolean; error?: string }>(`/api/orchestration/runs/${encodeURIComponent(runId)}/cancel`, {}, signal);
