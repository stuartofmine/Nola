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

export function normalizeV2PermissionProfile(value: unknown): V2PermissionProfile {
    if (value === 'allow_all') return 'allow_all';
    if (value === 'cautious') return 'cautious';
    return 'workspace_auto';
}

export function normalizeV2ReasoningEffort(value: unknown): V2ReasoningEffort {
    if (
        value === 'none' ||
        value === 'minimal' ||
        value === 'low' ||
        value === 'medium' ||
        value === 'high' ||
        value === 'xhigh' ||
        value === 'max' ||
        value === 'ultra'
    ) {
        return value;
    }
    return 'automatic';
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
    name: string;
    mimeType: string;
    text?: string;
    dataUrl?: string;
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
    if (!raw || typeof raw !== 'object') return null;
    const o = raw as Record<string, unknown>;
    const contextWindow = Number(
        o.context_window_tokens ?? o.contextWindowTokens ?? o.context_window ?? 0,
    );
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
    const explicitRemaining = o.remaining_tokens ?? o.remainingTokens;
    const remaining =
        typeof explicitRemaining === 'number' && Number.isFinite(explicitRemaining)
            ? Math.max(0, Math.round(explicitRemaining))
            : Math.max(0, Math.round(contextWindow) - system - tools - memory - history - outputReserved);
    return {
        system_tokens: system,
        tools_tokens: tools,
        memory_tokens: memory,
        history_tokens: history,
        output_reserved_tokens: outputReserved,
        remaining_tokens: remaining,
        context_window_tokens: Math.round(contextWindow),
        estimated: o.estimated === true,
    };
}

export function parseV2StageTimeline(raw: unknown): V2StageTimelineEntry[] {
    if (!Array.isArray(raw)) return [];
    const items: V2StageTimelineEntry[] = [];
    for (const entry of raw) {
        if (!entry || typeof entry !== 'object') continue;
        const o = entry as Record<string, unknown>;
        const stage = typeof o.stage === 'string' ? o.stage.trim() : '';
        if (!stage) continue;
        items.push({
            stage,
            started_at_ms: readOptionalMs(o.started_at_ms ?? o.startedAtMs),
            finished_at_ms: readOptionalMs(o.finished_at_ms ?? o.finishedAtMs),
            step_count:
                typeof (o.step_count ?? o.stepCount) === 'number' &&
                Number.isFinite(Number(o.step_count ?? o.stepCount))
                    ? Math.max(0, Math.round(Number(o.step_count ?? o.stepCount)))
                    : undefined,
        });
    }
    return items;
}

export function emptyV2TokenUsage(): V2TokenUsage {
    return {
        input_tokens: 0,
        output_tokens: 0,
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        cache_hit_rate: 0,
        usage_reported: false,
    };
}

export function parseV2TokenUsage(raw: unknown): V2TokenUsage | null {
    if (!raw || typeof raw !== 'object') return null;
    const o = raw as Record<string, unknown>;
    const input = Number(o.input_tokens ?? o.inputTokens ?? 0);
    const output = Number(o.output_tokens ?? o.outputTokens ?? 0);
    const cacheRead = Number(o.cache_read_tokens ?? o.cacheReadTokens ?? 0);
    const cacheWrite = Number(o.cache_write_tokens ?? o.cacheWriteTokens ?? 0);
    if (![input, output, cacheRead, cacheWrite].every(Number.isFinite)) return null;
    const explicitlyUnreported = o.usage_reported === false || o.usageReported === false;
    if (explicitlyUnreported && cacheRead <= 0) return null;
    const usageReported =
        !explicitlyUnreported ||
        cacheRead > 0;
    const explicitRate = typeof o.cache_hit_rate === 'number' && Number.isFinite(o.cache_hit_rate)
        ? o.cache_hit_rate
        : typeof o.cache_hit_rate_bps === 'number' && Number.isFinite(o.cache_hit_rate_bps)
          ? o.cache_hit_rate_bps / 100
          : input > 0
            ? Math.min(100, (cacheRead / input) * 100)
            : 0;
    return {
        input_tokens: Math.max(0, Math.round(input)),
        output_tokens: Math.max(0, Math.round(output)),
        cache_read_tokens: Math.max(0, Math.round(cacheRead)),
        cache_write_tokens: Math.max(0, Math.round(cacheWrite)),
        cache_hit_rate: Math.max(0, Math.min(100, explicitRate)),
        usage_reported: usageReported && (input > 0 || output > 0 || cacheRead > 0 || cacheWrite > 0 || o.usage_reported === true || o.usageReported === true),
    };
}

export function mergeV2TokenUsage(prev: V2TokenUsage, delta: V2TokenUsage): V2TokenUsage {
    const input = prev.input_tokens + delta.input_tokens;
    const output = prev.output_tokens + delta.output_tokens;
    const cacheRead = prev.cache_read_tokens + delta.cache_read_tokens;
    const cacheWrite = prev.cache_write_tokens + delta.cache_write_tokens;
    const cacheHitRate = input > 0 ? Math.min(100, (cacheRead / input) * 100) : 0;
    const usageReported = Boolean(
        prev.usage_reported ||
            delta.usage_reported ||
            input > 0 ||
            output > 0 ||
            cacheRead > 0 ||
            cacheWrite > 0,
    );
    return {
        input_tokens: input,
        output_tokens: output,
        cache_read_tokens: cacheRead,
        cache_write_tokens: cacheWrite,
        cache_hit_rate: cacheHitRate,
        usage_reported: usageReported,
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

    const prevById = new Map<string, V2Message>();
    for (const prev of previous) {
        prevById.set(prev.id, prev);
    }
    const incomingIds = new Set(incoming.map(m => m.id));
    const result: V2Message[] = incoming.map(m => ({ ...m }));
    const matchedIncomingIndices = new Set<number>();
    const usedRenderKeys = new Set<string>();
    const idMigrations: Array<[string, string]> = [];

    for (let i = 0; i < result.length; i += 1) {
        const prev = prevById.get(result[i].id);
        if (!prev) continue;
        matchedIncomingIndices.add(i);
        const key = messageRenderKey(prev);
        if (!usedRenderKeys.has(key)) {
            result[i].renderKey = key;
            usedRenderKeys.add(key);
        }
        if (prev.role === 'assistant' && prev.reasoning?.trim() && !result[i].reasoning?.trim()) {
            result[i].reasoning = prev.reasoning;
        }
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
                if (matchedIncomingIndices.has(i) || pairedIncoming.has(i)) continue;
                if (result[i].role === prev.role) {
                    matchIdx = i;
                    break;
                }
            }
            if (matchIdx < 0) continue;
            pairedIncoming.add(matchIdx);
            const key = messageRenderKey(prev);
            if (!usedRenderKeys.has(key)) {
                result[matchIdx].renderKey = key;
                usedRenderKeys.add(key);
            }
            idMigrations.push([prev.id, result[matchIdx].id]);
            if (
                prev.role === 'assistant' &&
                prev.reasoning?.trim() &&
                !result[matchIdx].reasoning?.trim()
            ) {
                result[matchIdx].reasoning = prev.reasoning;
            }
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
    onTurnCompleted?: (finalText?: string, usage?: V2TokenUsage, outcome?: V2TurnOutcome) => void;
    onError?: (message: string) => void;
}

export function formatPermissionSummary(prompt: V2PermissionPrompt): {
    headline: string;
    target?: string;
} {
    const args = prompt.arguments && typeof prompt.arguments === 'object' && !Array.isArray(prompt.arguments)
        ? (prompt.arguments as Record<string, unknown>)
        : null;
    if (!args) {
        return {
            headline: prompt.tool,
            target: typeof prompt.arguments === 'string' && prompt.arguments.trim() ? prompt.arguments.trim() : undefined,
        };
    }

    const pickString = (...keys: string[]): string | undefined => {
        for (const k of keys) {
            const v = args[k];
            if (typeof v === 'string' && v.trim()) return v.trim();
        }
        return undefined;
    };

    const command = pickString('command', 'cmd', 'script');
    if (command) {
        return { headline: prompt.tool, target: command };
    }
    const filePath = pickString('path', 'file_path', 'filePath', 'target_path', 'target', 'cwd', 'directory');
    if (filePath) {
        return { headline: prompt.tool, target: filePath };
    }
    const url = pickString('url', 'uri', 'endpoint', 'href');
    if (url) {
        return { headline: prompt.tool, target: url };
    }
    const query = pickString('query', 'pattern', 'search', 'prompt');
    if (query) {
        return { headline: prompt.tool, target: query };
    }

    const previewPairs = Object.entries(args)
        .slice(0, 3)
        .map(([k, v]) => {
            const rendered = typeof v === 'string' ? v : (JSON.stringify(v) ?? 'undefined');
            const clipped = rendered.length > 80 ? `${rendered.slice(0, 77)}…` : rendered;
            return `${k}: ${clipped}`;
        });
    return {
        headline: prompt.tool,
        target: previewPairs.length ? previewPairs.join(' · ') : undefined,
    };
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
    return parseChatConversation(
        await api('/api/chat/conversations', {
            method: 'POST',
            body: JSON.stringify(body),
            signal,
        }),
    );
}

export async function getV2Conversation(id: string, signal?: AbortSignal): Promise<ChatConversation> {
    return parseChatConversation(await api(`${conversationUrl(id)}?header_only=true`, { signal }));
}

export async function listV2ModelChoices(signal?: AbortSignal): Promise<V2ModelChoice[]> {
    const [remoteRes, localRes] = await Promise.allSettled([
        api<{
            profiles?: Array<{
                id?: string;
                displayName?: string;
                modelName?: string;
                enabled?: boolean;
                selected?: boolean;
                capabilities?: string[];
                reasoning?: ReasoningConfiguration;
                endpoint?: { id?: string; enabled?: boolean; wireProtocol?: string };
            }>;
        }>('/api/model-profiles', { signal }),
        api<{
            models?: Array<{
                id?: string;
                displayName?: string;
                name?: string;
                runtime?: string;
                installed?: boolean;
                selected?: boolean;
            }>;
        }>('/api/local-models', { signal }),
    ]);

    const choices: V2ModelChoice[] = [];
    const seen = new Set<string>();

    if (remoteRes.status === 'fulfilled' && Array.isArray(remoteRes.value.profiles)) {
        for (const p of remoteRes.value.profiles) {
            if (
                !p.id ||
                p.enabled === false ||
                p.endpoint?.enabled === false ||
                (p.capabilities && !p.capabilities.includes('chat'))
            ) {
                continue;
            }
            const id = String(p.id);
            if (seen.has(id)) continue;
            seen.add(id);
            choices.push({
                id,
                displayName: String(p.displayName || p.modelName || p.id),
                modelName: String(p.modelName || p.id),
                endpointId: String(p.endpoint?.id || ''),
                efforts: p.reasoning?.control === 'effort' ? reasoningOptions(p.reasoning, p.endpoint?.wireProtocol ?? '') : [],
                selected: p.selected === true,
                source: 'remote',
            });
        }
    }

    if (localRes.status === 'fulfilled' && Array.isArray(localRes.value.models)) {
        for (const m of localRes.value.models) {
            if (!m.id || m.installed !== true) continue;
            const id = String(m.id);
            if (seen.has(id)) continue;
            seen.add(id);
            choices.push({
                id,
                displayName: String(m.displayName || m.name || m.id),
                modelName: String(m.name || m.id),
                endpointId: String(m.runtime || 'local'),
                selected: m.selected === true,
                source: 'local',
            });
        }
    }

    return choices;
}

function extractUsageFromEvents(events: unknown[]): V2TokenUsage {
    let total = emptyV2TokenUsage();
    // WebHost emits `chat_assistant` right after `AgentEngine`'s `turn_completed`
    // for the same turn. Deduplicate paired events so turn tokens are never counted twice.
    let lastUsageKind: 'turn_completed' | 'chat_assistant' | null = null;
    for (const raw of events) {
        if (!raw || typeof raw !== 'object') continue;
        const ev = raw as Record<string, unknown>;
        const kind = String(ev.kind ?? ev.type ?? '');
        if (kind === 'user_message' || kind === 'chat_user' || kind === 'turn_started') {
            lastUsageKind = null;
            continue;
        }
        const payload = (ev.payload && typeof ev.payload === 'object' ? ev.payload : ev) as Record<string, unknown>;
        const usage = parseV2TokenUsage(payload.usage ?? ev.usage);
        if (!usage) continue;
        if (kind === 'turn_completed') {
            if (lastUsageKind === 'chat_assistant') {
                lastUsageKind = null;
                continue;
            }
            total = mergeV2TokenUsage(total, usage);
            lastUsageKind = 'turn_completed';
        } else if (kind === 'chat_assistant' || kind === 'assistant_message') {
            if (lastUsageKind === 'turn_completed') {
                lastUsageKind = null;
                continue;
            }
            total = mergeV2TokenUsage(total, usage);
            lastUsageKind = 'chat_assistant';
        } else {
            total = mergeV2TokenUsage(total, usage);
            lastUsageKind = null;
        }
    }
    return total;
}

export function parseV2ExpertReplies(raw: unknown): V2ExpertReply[] {
    if (!Array.isArray(raw)) return [];
    return raw
        .filter((r): r is Record<string, unknown> => !!r && typeof r === 'object')
        .map(r => {
            const replyAttribution = parseReplyAttribution(r.reply_attribution ?? r.replyAttribution);
            const backendId =
                typeof r.backendId === 'string'
                    ? r.backendId
                    : typeof r.backend_id === 'string'
                      ? r.backend_id
                      : typeof r.executionBackend === 'string'
                        ? r.executionBackend
                        : typeof r.execution_backend === 'string'
                          ? r.execution_backend
                          : undefined;
            const backendName =
                typeof r.backendName === 'string'
                    ? r.backendName
                    : typeof r.backend_name === 'string'
                      ? r.backend_name
                      : undefined;
            const modelId =
                typeof r.modelId === 'string'
                    ? r.modelId
                    : typeof r.model_id === 'string'
                      ? r.model_id
                      : typeof r.model === 'string'
                        ? r.model
                        : undefined;
            return {
                expertId: typeof r.expertId === 'string' ? r.expertId : typeof r.expert_id === 'string' ? r.expert_id : undefined,
                expertName: String(r.expertName ?? r.expert_name ?? r.name ?? r.speaker ?? 'Expert'),
                role: typeof r.role === 'string' ? r.role : undefined,
                content: String(r.content ?? r.text ?? r.reply ?? ''),
                error: typeof r.error === 'string' ? r.error : undefined,
                status: typeof r.status === 'string' ? r.status : undefined,
                color: typeof r.color === 'string' ? r.color : undefined,
                backendId,
                backendName,
                modelId,
                replyAttribution,
                createdAtMs: typeof r.createdAtMs === 'number' ? r.createdAtMs : typeof r.created_at_ms === 'number' ? r.created_at_ms : undefined,
            };
        })
        .filter(r => r.content || r.expertName);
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
        events?: unknown[];
        usage?: unknown;
        context_breakdown?: unknown;
        contextBreakdown?: unknown;
    }>(`${conversationUrl(id)}/messages?${query}`, { signal });
    const messages = Array.isArray(res.messages)
        ? res.messages.map((raw, idx) => {
              const m = (raw && typeof raw === 'object' ? raw : {}) as Record<string, unknown>;
              const role: V2Message['role'] =
                  m.role === 'user' || m.role === 'assistant' || m.role === 'system' ? m.role : 'assistant';
              const toolCalls = parseV2ToolCalls(m.toolCalls ?? m.tool_calls, `tool-${idx}`);
              const uiSurfaces = Array.isArray(m.uiSurfaces) ? (m.uiSurfaces as UiSnapshot[]) : [];
              const attachments = Array.isArray(m.attachments) ? (m.attachments as V2Attachment[]) : [];
              const rawExpertReplies = Array.isArray(m.expertReplies)
                  ? m.expertReplies
                  : Array.isArray(m.expert_replies)
                    ? m.expert_replies
                    : Array.isArray(m.roomReplies)
                      ? m.roomReplies
                      : Array.isArray(m.room_replies)
                        ? m.room_replies
                        : [];
              const expertReplies = parseV2ExpertReplies(rawExpertReplies);
              const expertId = typeof m.expertId === 'string' ? m.expertId : typeof m.expert_id === 'string' ? m.expert_id : undefined;
              const expertName = typeof m.expertName === 'string' ? m.expertName : typeof m.expert_name === 'string' ? m.expert_name : undefined;
              const expertColor = typeof m.expertColor === 'string' ? m.expertColor : typeof m.expert_color === 'string' ? m.expert_color : undefined;
              const executionBackend =
                  typeof m.executionBackend === 'string'
                      ? m.executionBackend
                      : typeof m.execution_backend === 'string'
                        ? m.execution_backend
                        : undefined;
              const modelId =
                  typeof m.modelId === 'string'
                      ? m.modelId
                      : typeof m.model_id === 'string'
                        ? m.model_id
                        : typeof m.model === 'string'
                          ? m.model
                          : undefined;
              const replyAttribution = parseReplyAttribution(m.reply_attribution ?? m.replyAttribution);
              return {
                  id: typeof m.id === 'string' ? m.id : `msg-${idx}`,
                  seq: typeof m.seq === 'number' ? m.seq : undefined,
                  role,
                  outcome: parseTurnOutcome(m),
                  content: typeof m.content === 'string' ? m.content : '',
                  reasoning: typeof m.reasoning === 'string' && m.reasoning ? m.reasoning : undefined,
                  toolCalls: toolCalls.length ? toolCalls : undefined,
                  uiSurfaces: uiSurfaces.length ? uiSurfaces : undefined,
                  attachments: attachments.length ? attachments : undefined,
                  expertMentions: Array.isArray(m.expertMentions)
                      ? m.expertMentions.filter((item): item is { id: string; name: string } =>
                          typeof item?.id === 'string' && typeof item?.name === 'string')
                      : undefined,
                  expertId,
                  expertName,
                  expertColor,
                  executionBackend,
                  modelId,
                  replyAttribution,
                  expertReplies: expertReplies.length ? expertReplies : undefined,
                  createdAtMs: typeof m.createdAtMs === 'number' ? m.createdAtMs : typeof m.created_at_ms === 'number' ? m.created_at_ms : undefined,
                  startedAtMs: readOptionalMs(m.startedAtMs ?? m.started_at_ms),
                  finishedAtMs: readOptionalMs(m.finishedAtMs ?? m.finished_at_ms),
                  stage: typeof m.stage === 'string' && m.stage.trim() ? m.stage.trim() : undefined,
                  stepCount:
                      typeof (m.stepCount ?? m.step_count) === 'number' &&
                      Number.isFinite(Number(m.stepCount ?? m.step_count))
                          ? Math.max(0, Math.round(Number(m.stepCount ?? m.step_count)))
                          : undefined,
                  stageTimeline: (() => {
                      const timeline = parseV2StageTimeline(m.stageTimeline ?? m.stage_timeline);
                      return timeline.length ? timeline : undefined;
                  })(),
              };
          })
        : [];
    const directUsage = parseV2TokenUsage(res.usage);
    const usage = directUsage ?? (Array.isArray(res.events) ? extractUsageFromEvents(res.events) : emptyV2TokenUsage());
    const contextBreakdown = parseV2ContextBreakdown(res.context_breakdown ?? res.contextBreakdown);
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
    const res = await api<Record<string, unknown>>(`${conversationUrl(conversationId)}/configuration?header_only=true`, { signal });
    const rawKnowledge = res.knowledge;
    let keyPointsMarkdown = '';
    let wikiMarkdown = '';
    if (typeof rawKnowledge === 'string') {
        keyPointsMarkdown = rawKnowledge;
    } else if (rawKnowledge && typeof rawKnowledge === 'object') {
        const kObj = rawKnowledge as Record<string, unknown>;
        keyPointsMarkdown =
            typeof kObj.keyPointsMarkdown === 'string'
                ? kObj.keyPointsMarkdown
                : typeof kObj.summary === 'string'
                  ? kObj.summary
                  : typeof kObj.points === 'string'
                    ? kObj.points
                    : '';
        wikiMarkdown =
            typeof kObj.wikiMarkdown === 'string'
                ? kObj.wikiMarkdown
                : typeof kObj.wiki === 'string'
                  ? kObj.wiki
                  : '';
    }
    const rawModelId = res.selectedModelId ?? res.selected_model_id;
    const rawMemoryOverride = res.memoryEnabledOverride ?? res.memory_enabled_override;
    const memoryEnabledOverride =
        typeof rawMemoryOverride === 'boolean' ? rawMemoryOverride : null;
    const rawUseRetrieval = res.useRetrieval ?? res.use_retrieval;
    const useRetrieval = typeof rawUseRetrieval === 'boolean' ? rawUseRetrieval : true;
    return {
        permissionProfile: normalizeV2PermissionProfile(res.permissionProfile ?? res.permission_profile),
        reasoningEffort: normalizeV2ReasoningEffort(res.reasoningEffort ?? res.reasoning_effort),
        knowledge: keyPointsMarkdown,
        keyPointsMarkdown,
        wikiMarkdown,
        selectedModelId: typeof rawModelId === 'string' && rawModelId ? rawModelId : undefined,
        configurationRevision:
            typeof res.configurationRevision === 'number' ? res.configurationRevision : undefined,
        memoryEnabledOverride,
        useRetrieval,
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
): Promise<{ status: string; snapshot?: Record<string, unknown> }> {
    return api<{ status: string; snapshot?: Record<string, unknown> }>(
        `${conversationUrl(conversationId)}/configuration`,
        {
            method: 'PATCH',
            body: JSON.stringify(patch),
            signal,
        },
    );
}

function parseConversationGoal(raw: unknown): V2ConversationGoal | null {
    if (!raw || typeof raw !== 'object') return null;
    const g = raw as Record<string, unknown>;
    const title = String(g.title ?? g.text ?? g.goal ?? '').trim();
    const description = typeof g.description === 'string' ? g.description : '';
    if (!title && !description) return null;
    return {
        id: typeof g.id === 'string' ? g.id : undefined,
        revision: typeof g.revision === 'number' ? g.revision : undefined,
        title: title || description,
        description: description || undefined,
        status: typeof g.controlState === 'string' ? g.controlState : typeof g.status === 'string' ? g.status : undefined,
        updatedAt: typeof g.updatedAt === 'string' ? g.updatedAt : undefined,
    };
}

export async function getV2ConversationGoal(
    conversationId: string,
    signal?: AbortSignal,
): Promise<V2ConversationGoal | null> {
    const res = await api<{ goal?: unknown }>(`${conversationUrl(conversationId)}/goal`, { signal });
    return parseConversationGoal(res.goal);
}

export async function saveV2ConversationGoal(
    conversationId: string,
    control: ({ title: string; description?: string } | {action: 'pause' | 'resume'}) & { expectedRevision?: number },
    signal?: AbortSignal,
): Promise<V2ConversationGoal | null> {
    const res = await api<{goal?: unknown}>(`${conversationUrl(conversationId)}/goal`, {
        method: 'POST',
        body: JSON.stringify(control),
        signal,
    });
    return parseConversationGoal(res.goal);
}

export async function clearV2ConversationGoal(conversationId: string, signal?: AbortSignal): Promise<void> {
    await api(`${conversationUrl(conversationId)}/goal`, { method: 'DELETE', signal });
}

export async function getV2WorkspaceDiff(
    conversationId: string,
    signal?: AbortSignal,
): Promise<V2WorkspaceDiffSnapshot> {
    const raw = await api<Record<string, unknown>>(`${conversationUrl(conversationId)}/workspace-review`, { signal });
    const root = typeof raw.workspace_root === 'string' ? raw.workspace_root : typeof raw.root === 'string' ? raw.root : '';
    const isGitRepository = raw.is_git_repository !== false && raw.isGitRepository !== false;
    const review = (raw.review && typeof raw.review === 'object' ? raw.review : raw) as Record<string, unknown>;
    const inventory = (review.inventory && typeof review.inventory === 'object' ? review.inventory : {}) as Record<string, unknown>;
    const rawEntries = Array.isArray(inventory.entries) ? inventory.entries : Array.isArray(raw.entries) ? raw.entries : [];
    const entries = rawEntries
        .filter((e): e is Record<string, unknown> => !!e && typeof e === 'object')
        .map(e => ({
            path: String(e.path ?? ''),
            index: String(e.index_status ?? e.index ?? ''),
            worktree: String(e.worktree_status ?? e.worktree ?? ''),
        }))
        .filter(e => e.path);
    const rawFiles = Array.isArray(raw.files) ? raw.files : [];
    const files = rawFiles
        .filter((f): f is Record<string, unknown> => !!f && typeof f === 'object')
        .map(f => ({
            path: String(f.path ?? ''),
            size: Number(f.size ?? 0),
            isDir: f.is_dir === true || f.isDir === true,
        }))
        .filter(f => f.path);

    const readDiffText = (field: unknown): string => {
        if (typeof field === 'string') return field;
        if (field && typeof field === 'object' && typeof (field as Record<string, unknown>).text === 'string') {
            return String((field as Record<string, unknown>).text);
        }
        return '';
    };
    const stagedText = readDiffText(review.staged);
    const unstagedText = readDiffText(review.unstaged);
    const rawDiffText = typeof raw.diff === 'string' ? raw.diff : undefined;

    return { root, isGitRepository, entries, files, stagedText, unstagedText, rawDiffText };
}

export async function listV2WorkspaceCheckpoints(
    conversationId: string,
    signal?: AbortSignal,
): Promise<V2WorkspaceCheckpoint[]> {
    const res = await api<{ checkpoints?: unknown[] }>(
        `${conversationUrl(conversationId)}/workspace/checkpoints`,
        { signal },
    );
    const items = Array.isArray(res.checkpoints) ? res.checkpoints : [];
    return items.map((raw, idx) => {
        const o = (raw && typeof raw === 'object' ? raw : {}) as Record<string, unknown>;
        const id = String(o.id ?? o.checkpoint_id ?? `cp-${idx}`);
        const label = String(o.label ?? o.title ?? o.message ?? o.name ?? id);
        const summary = typeof o.summary === 'string' ? o.summary : typeof o.commit === 'string' ? o.commit : undefined;
        const createdAt =
            typeof o.createdAt === 'string'
                ? o.createdAt
                : typeof o.created_at === 'string'
                  ? o.created_at
                  : typeof o.created_at_ms === 'number'
                    ? new Date(o.created_at_ms).toLocaleString()
                    : undefined;
        return { id, label, summary, createdAt };
    });
}

export async function undoV2Workspace(
    conversationId: string,
    signal?: AbortSignal,
): Promise<{ ok: boolean; message?: string }> {
    const res = await api<Record<string, unknown>>(`${conversationUrl(conversationId)}/workspace/undo`, {
        method: 'POST',
        body: '{}',
        signal,
    });
    return {
        ok: res.ok !== false,
        message: typeof res.stdout === 'string' ? res.stdout.trim() : typeof res.message === 'string' ? res.message : undefined,
    };
}

export async function redoV2Workspace(
    conversationId: string,
    signal?: AbortSignal,
): Promise<{ ok: boolean; message?: string }> {
    const res = await api<Record<string, unknown>>(`${conversationUrl(conversationId)}/workspace/redo`, {
        method: 'POST',
        body: '{}',
        signal,
    });
    return {
        ok: res.ok !== false,
        message: typeof res.stdout === 'string' ? res.stdout.trim() : typeof res.message === 'string' ? res.message : undefined,
    };
}

export async function listV2ConversationDataSources(
    conversationId: string,
    signal?: AbortSignal,
): Promise<V2DataSourceItem[]> {
    const { items } = await api<{ items: V2DataSourceItem[] }>(
        `${conversationUrl(conversationId)}/data-sources`, { signal });
    if (!Array.isArray(items)) throw new Error('chatDataSources.loadFailed');
    return items;
}

export async function setV2ConversationDataSource(
    conversationId: string,
    sourceId: string,
    enabled: boolean,
    signal?: AbortSignal,
): Promise<void> {
    await api(`${conversationUrl(conversationId)}/data-sources`, {
        method: 'PATCH', body: JSON.stringify({ sourceId, enabled }), signal,
    });
}

export async function parseV2Attachment(
    payload: { filename: string; mimeType: string; dataBase64: string },
    signal?: AbortSignal,
): Promise<{ text: string; extracted: boolean; truncated: boolean; ocrPages: number[] }> {
    const res = await api<{ text?: string; content?: string; extracted?: boolean; truncated?: boolean; ocr_pages?: number[] }>('/api/attachments/parse', {
        method: 'POST',
        body: JSON.stringify({
            filename: payload.filename,
            mimeType: payload.mimeType,
            dataBase64: payload.dataBase64,
        }),
        signal,
    });
    const text = typeof res.text === 'string' ? res.text : typeof res.content === 'string' ? res.content : '';
    const ocrPages = Array.isArray(res.ocr_pages)
        ? res.ocr_pages.filter(page => Number.isInteger(page) && page > 0 && page <= 50)
        : [];
    return { text, extracted: res.extracted !== false && text.trim().length > 0, truncated: res.truncated === true, ocrPages };
}

export async function cancelV2Turn(conversationId: string): Promise<void> {
    await api(`${conversationUrl(conversationId)}/cancel`, { method: 'POST', body: '{}' });
}

export async function respondV2Permission(
    conversationId: string,
    requestId: string,
    decisionOrAllow: V2PermissionResolution | boolean,
    scope?: V2PermissionScope,
): Promise<void> {
    let allow: boolean;
    let resolvedScope: V2PermissionScope | undefined;
    let decision: V2PermissionResolution;
    if (typeof decisionOrAllow === 'boolean') {
        allow = decisionOrAllow;
        resolvedScope = allow ? (scope ?? 'once') : undefined;
        decision = !allow
            ? 'deny'
            : resolvedScope === 'always'
              ? 'allow_always'
              : resolvedScope === 'session'
                ? 'allow_session'
                : 'allow_once';
    } else {
        decision = decisionOrAllow;
        allow = decision !== 'deny';
        resolvedScope =
            decision === 'allow_always'
                ? 'always'
                : decision === 'allow_session'
                  ? 'session'
                  : decision === 'allow_once'
                    ? 'once'
                    : undefined;
    }
    await api(`${conversationUrl(conversationId)}/permission`, {
        method: 'POST',
        body: JSON.stringify({
            request_id: requestId,
            allow,
            decision,
            ...(allow && resolvedScope ? { scope: resolvedScope } : {}),
        }),
    });
}

export async function respondV2UserInput(
    conversationId: string,
    requestId: string,
    answer: string | null,
): Promise<void> {
    await api(`${conversationUrl(conversationId)}/user-input`, {
        method: 'POST',
        body: JSON.stringify({ request_id: requestId, answer }),
    });
}

export async function compactV2Conversation(conversationId: string): Promise<{ summary: string }> {
    return api<{ summary: string }>(`${conversationUrl(conversationId)}/compact`, {
        method: 'POST',
        body: '{}',
    });
}

export async function branchV2Conversation(conversationId: string): Promise<ChatConversation> {
    const res = await api<{ conversation: unknown }>(`${conversationUrl(conversationId)}/branch`, {
        method: 'POST',
        body: '{}',
    });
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
        if (cause instanceof ApiError && cause.status === 409) {
            return { outcome: { status: 'conflict', message: cause.message } };
        }
        return {
            outcome: {
                status: 'rejected',
                message: cause instanceof Error ? cause.message : String(cause),
            },
        };
    }
}

export async function hasConfiguredChatModel(signal?: AbortSignal): Promise<boolean> {
    const [remote, local] = await Promise.allSettled([
        api<{ profiles?: Array<{ enabled?: boolean; endpoint?: { enabled?: boolean }; capabilities?: string[] }> }>(
            '/api/model-profiles',
            { signal },
        ),
        api<{ models?: Array<{ installed?: boolean }> }>('/api/local-models', { signal }),
    ]);
    const hasRemote =
        remote.status === 'fulfilled' &&
        Array.isArray(remote.value.profiles) &&
        remote.value.profiles.some(
            p => p.enabled !== false && p.endpoint?.enabled !== false && (!p.capabilities || p.capabilities.includes('chat')),
        );
    const hasLocal =
        local.status === 'fulfilled' &&
        Array.isArray(local.value.models) &&
        local.value.models.some(m => m.installed === true);
    return hasRemote || hasLocal;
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

export function dispatchV2StreamFrame(
    frame: string,
    callbacks: V2StreamCallbacks & { onSnapshot?: (obs: V2TurnObservation) => void },
    allowSnapshots = false,
): void {
    const dataLines = frame
        .split(/\r?\n/)
        .filter(line => line.startsWith('data:'))
        .map(line => line.slice(5).trimStart());
    if (!dataLines.length) return;
    const payload = dataLines.join('\n').trim();
    if (!payload || payload === '[DONE]') return;
    let ev: Record<string, unknown>;
    try {
        ev = JSON.parse(payload) as Record<string, unknown>;
    } catch {
        return;
    }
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
        case 'permission_requested':
            if (typeof ev.request_id === 'string') {
                callbacks.onPermissionRequested?.({
                    requestId: ev.request_id,
                    tool: String(ev.tool ?? 'tool'),
                    reason: typeof ev.reason === 'string' ? ev.reason : '',
                    arguments: ev.arguments,
                    riskLevel: ev.risk_level === 'high' ? 'high' : ev.risk_level === 'normal' ? 'normal' : undefined,
                    allowSessionGrant: typeof ev.allow_session_grant === 'boolean' ? ev.allow_session_grant : undefined,
                    targetPreview: typeof ev.target_preview === 'string' && ev.target_preview.trim() ? ev.target_preview : undefined,
                    suggestedPrefix: parseSuggestedPrefix(ev.suggested_prefix ?? ev.suggestedPrefix),
                });
            }
            break;
        case 'permission_resolved':
            if (typeof ev.request_id === 'string') {
                callbacks.onPermissionResolved?.(ev.request_id);
            }
            break;
        case 'user_question':
            if (typeof ev.request_id === 'string') {
                callbacks.onUserQuestion?.({
                    requestId: ev.request_id,
                    question: String(ev.question ?? ''),
                    options: Array.isArray(ev.options) ? ev.options.map(String) : [],
                });
            }
            break;
        case 'user_question_resolved':
            if (typeof ev.request_id === 'string') {
                callbacks.onUserQuestionResolved?.(ev.request_id);
            }
            break;
        case 'device_tool_request': {
            const requestId =
                typeof ev.request_id === 'string' && ev.request_id.trim()
                    ? ev.request_id
                    : typeof ev.id === 'string' && ev.id.trim()
                      ? ev.id
                      : typeof ev.call_id === 'string' && ev.call_id.trim()
                        ? ev.call_id
                        : '';
            if (requestId) {
                const toolName =
                    typeof ev.tool_name === 'string' && ev.tool_name.trim()
                        ? ev.tool_name
                        : typeof ev.tool === 'string' && ev.tool.trim()
                          ? ev.tool
                          : 'device_tool';
                const conversationId =
                    typeof ev.conversation_id === 'string'
                        ? ev.conversation_id
                        : typeof ev.session_id === 'string'
                          ? ev.session_id
                          : undefined;
                const expiresRaw = ev.expires_at ?? ev.expires_at_ms;
                callbacks.onDeviceToolRequest?.({
                    requestId,
                    conversationId,
                    toolName,
                    capability: typeof ev.capability === 'string' ? ev.capability : undefined,
                    arguments: ev.arguments ?? ev.args,
                    clientId: typeof ev.client_id === 'string' ? ev.client_id : undefined,
                    nonce: typeof ev.nonce === 'string' ? ev.nonce : undefined,
                    expiresAtMs: typeof expiresRaw === 'number' && Number.isFinite(expiresRaw) ? expiresRaw : undefined,
                });
            }
            break;
        }
        case 'status_notice': {
            const message =
                typeof ev.message === 'string' && ev.message.trim()
                    ? ev.message.trim()
                    : typeof ev.text === 'string' && ev.text.trim()
                      ? ev.text.trim()
                      : typeof ev.detail === 'string' && ev.detail.trim()
                        ? ev.detail.trim()
                        : '';
            if (message) {
                callbacks.onStatusNotice?.({
                    message,
                    status: typeof ev.status === 'number' ? ev.status : undefined,
                    delayMs: typeof ev.delay_ms === 'number' ? ev.delay_ms : undefined,
                    attempt: typeof ev.attempt === 'number' ? ev.attempt : undefined,
                    maxRetries: typeof ev.max_retries === 'number' ? ev.max_retries : undefined,
                });
            }
            break;
        }
        case 'status': {
            const title = typeof ev.title === 'string' ? ev.title.trim() : '';
            const detail = typeof ev.detail === 'string' ? ev.detail.trim() : '';
            const text = typeof ev.text === 'string' ? ev.text.trim() : '';
            const explicitMessage = typeof ev.message === 'string' ? ev.message.trim() : '';
            const message = explicitMessage || [title, detail].filter(Boolean).join(': ') || text;
            if (message) {
                callbacks.onStatusNotice?.({
                    message,
                    title: title || undefined,
                    detail: detail || undefined,
                    text: text || undefined,
                });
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
            const content = String(payloadObj.content ?? payloadObj.text ?? payloadObj.reply ?? '');
            const expertName = String(payloadObj.expertName ?? payloadObj.expert_name ?? payloadObj.name ?? 'Expert');
            if (content || expertName) {
                callbacks.onExpertReply?.({
                    expertId: typeof payloadObj.expertId === 'string' ? payloadObj.expertId : typeof payloadObj.expert_id === 'string' ? payloadObj.expert_id : undefined,
                    expertName,
                    error: typeof payloadObj.error === 'string' ? payloadObj.error : undefined,
                    role: typeof payloadObj.role === 'string' ? payloadObj.role : undefined,
                    content,
                    status: typeof payloadObj.status === 'string' ? payloadObj.status : 'completed',
                    color: typeof payloadObj.color === 'string' ? payloadObj.color : undefined,
                    backendId:
                        typeof payloadObj.backendId === 'string'
                            ? payloadObj.backendId
                            : typeof payloadObj.backend_id === 'string'
                              ? payloadObj.backend_id
                              : typeof payloadObj.executionBackend === 'string'
                                ? payloadObj.executionBackend
                                : typeof payloadObj.execution_backend === 'string'
                                  ? payloadObj.execution_backend
                                  : undefined,
                    backendName:
                        typeof payloadObj.backendName === 'string'
                            ? payloadObj.backendName
                            : typeof payloadObj.backend_name === 'string'
                              ? payloadObj.backend_name
                              : undefined,
                    modelId:
                        typeof payloadObj.modelId === 'string'
                            ? payloadObj.modelId
                            : typeof payloadObj.model_id === 'string'
                              ? payloadObj.model_id
                              : undefined,
                    replyAttribution: parseReplyAttribution(
                        payloadObj.reply_attribution ?? payloadObj.replyAttribution,
                    ),
                    createdAtMs: Date.now(),
                });
            }
            break;
        }
        case 'turn_completed':
            callbacks.onTurnCompleted?.(
                typeof ev.final_text === 'string' ? ev.final_text : undefined,
                parseV2TokenUsage(ev.usage ?? ev.token_usage) ?? undefined,
                parseTurnOutcome(ev),
            );
            break;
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
async function readTurnFrames(response: Response, handleFrame: (frame: string) => void): Promise<void> {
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
    const response = await apiResponse(`${conversationUrl(conversationId)}/messages`, {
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
    });
    if (!response.ok) {
        const body = await response.json().catch(() => ({} as Record<string, unknown>));
        throw apiErrorFromPayload(response.status, body);
    }
    callbacks.onAccepted?.();
    let sawTerminalEvent = false;

    const trackedCallbacks: V2StreamCallbacks = {
        ...callbacks,
        onTurnCompleted: (finalText, usage, outcome) => {
            sawTerminalEvent = true;
            callbacks.onTurnCompleted?.(finalText, usage, outcome);
        },
        onError: msg => {
            sawTerminalEvent = true;
            callbacks.onError?.(msg);
        },
    };

    await readTurnFrames(response, frame => dispatchV2StreamFrame(frame, trackedCallbacks, false));
    return { sawTerminalEvent };
}

function parseExpertItem(raw: unknown): V2Expert | null {
    if (!raw || typeof raw !== 'object') return null;
    const o = raw as Record<string, unknown>;
    const id = String(o.id ?? o.expert_id ?? o.agentId ?? o.agent_id ?? '').trim();
    const name = String(o.name ?? o.displayName ?? o.display_name ?? o.title ?? id).trim();
    if (!id || !name) return null;
    const defaults = o.defaults && typeof o.defaults === 'object' ? (o.defaults as Record<string, unknown>) : undefined;
    const rawTools = Array.isArray(o.allowedTools)
        ? o.allowedTools
        : Array.isArray(o.allowed_tools)
          ? o.allowed_tools
          : Array.isArray(defaults?.allowedTools)
            ? defaults.allowedTools
            : undefined;
    return {
        id,
        defaults,
        revision: typeof o.revision === 'number' ? o.revision : undefined,
        name,
        description: typeof o.description === 'string' ? o.description : typeof o.responsibilities === 'string' ? o.responsibilities : undefined,
        role: typeof o.role === 'string' ? o.role : undefined,
        systemPrompt:
            typeof o.systemPrompt === 'string'
                ? o.systemPrompt
                : typeof o.system_prompt === 'string'
                  ? o.system_prompt
                  : typeof defaults?.systemPrompt === 'string'
                    ? defaults.systemPrompt
                    : undefined,
        modelOverride: typeof o.modelOverride === 'string' ? o.modelOverride : typeof o.model_override === 'string' ? o.model_override : undefined,
        allowedTools: rawTools ? rawTools.map(String).filter(Boolean) : undefined,
        subagentCallable:
            typeof defaults?.subagentCallable === 'boolean'
                ? defaults.subagentCallable
                : typeof o.subagent_callable === 'boolean'
                  ? o.subagent_callable
                  : true,
        color: typeof o.color === 'string' ? o.color : undefined,
        enabled: o.enabled !== false && !['disabled', 'archived'].includes(String(o.availability ?? '').toLowerCase()),
        executionBackend:
            typeof o.executionBackend === 'string'
                ? o.executionBackend
                : typeof o.execution_backend === 'string'
                  ? o.execution_backend
                  : undefined,
        defaultWorkspaceMode: (() => {
            const rawMode =
                typeof o.defaultWorkspaceMode === 'string'
                    ? o.defaultWorkspaceMode
                    : typeof o.default_workspace_mode === 'string'
                      ? o.default_workspace_mode
                      : undefined;
            return rawMode === 'worktree' || rawMode === 'inherit' ? rawMode : undefined;
        })(),
        defaultVerifyCmd:
            typeof o.defaultVerifyCmd === 'string'
                ? o.defaultVerifyCmd
                : typeof o.default_verify_cmd === 'string'
                  ? o.default_verify_cmd
                  : undefined,
    };
}

function parseRoomItem(raw: unknown): V2AgentRoom | null {
    if (!raw || typeof raw !== 'object') return null;
    const o = raw as Record<string, unknown>;
    const id = String(o.id ?? o.room_id ?? o.roomId ?? '').trim();
    const name = String(o.name ?? o.title ?? id).trim();
    if (!id) return null;
    const rawIds = Array.isArray(o.participant_expert_ids)
        ? o.participant_expert_ids
        : Array.isArray(o.participantExpertIds)
          ? o.participantExpertIds
          : Array.isArray(o.participants)
            ? o.participants.map(p => (typeof p === 'string' ? p : String((p as Record<string, unknown>)?.id ?? '')))
            : [];
    return {
        id,
        name: name || id,
        workspaceRoot: typeof o.workspace_root === 'string' ? o.workspace_root : typeof o.workspaceRoot === 'string' ? o.workspaceRoot : undefined,
        participantExpertIds: rawIds.map(String).filter(Boolean),
        sessionId: typeof o.session_id === 'string' ? o.session_id : typeof o.sessionId === 'string' ? o.sessionId : undefined,
        createdAtMs: typeof o.created_at_ms === 'number' ? o.created_at_ms : typeof o.createdAtMs === 'number' ? o.createdAtMs : undefined,
        updatedAtMs: typeof o.updated_at_ms === 'number' ? o.updated_at_ms : typeof o.updatedAtMs === 'number' ? o.updatedAtMs : undefined,
    };
}

export async function fetchV2AgentRoomsDirectory(signal?: AbortSignal): Promise<V2AgentRoomsDirectory> {
    const res = await api<Record<string, unknown>>('/api/agent-rooms', { signal });
    const hostId = String(res.host_id ?? res.hostId ?? 'local');
    const rooms = (Array.isArray(res.rooms) ? res.rooms : []).map(parseRoomItem).filter((r): r is V2AgentRoom => !!r);
    const experts = (Array.isArray(res.experts) ? res.experts : []).map(parseExpertItem).filter((e): e is V2Expert => !!e);
    const rawTemplates = Array.isArray(res.roleTemplates)
        ? res.roleTemplates
        : Array.isArray(res.role_templates)
          ? res.role_templates
          : [];
    const roleTemplates: V2RoleTemplate[] = rawTemplates
        .filter((t): t is Record<string, unknown> => !!t && typeof t === 'object')
        .map(t => {
            const toolPack = t.tool_pack && typeof t.tool_pack === 'object' ? (t.tool_pack as Record<string, unknown>) : undefined;
            const rawTools = Array.isArray(t.suggested_tools)
                ? t.suggested_tools
                : Array.isArray(t.suggestedTools)
                  ? t.suggestedTools
                  : Array.isArray(toolPack?.tools)
                    ? toolPack.tools
                    : [];
            return {
                id: String(t.id ?? ''),
                name: String(t.name ?? t.title ?? t.id ?? ''),
                description: typeof t.description === 'string' ? t.description : undefined,
                role: typeof t.role === 'string' ? t.role : undefined,
                systemPrompt:
                    typeof t.system_prompt === 'string'
                        ? t.system_prompt
                        : typeof t.prompt === 'string'
                          ? t.prompt
                          : undefined,
                suggestedTools: rawTools.map(String).filter(Boolean),
            };
        })
        .filter(t => t.id);
    const rawBackends = Array.isArray(res.executionBackends)
        ? res.executionBackends
        : Array.isArray(res.execution_backends)
          ? res.execution_backends
          : [];
    const executionBackends: V2ExecutionBackendOption[] = rawBackends
        .filter((b): b is Record<string, unknown> => !!b && typeof b === 'object')
        .map(b => ({
            id: String(b.id ?? ''),
            displayName: String(b.display_name ?? b.displayName ?? b.id ?? ''),
            kind: (b.kind === 'builtin' ? 'builtin' : 'external_cli') as 'builtin' | 'external_cli',
            installed: b.installed !== false,
        }))
        .filter(b => b.id);
    return { hostId, rooms, experts, roleTemplates, executionBackends };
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
    await api('/api/agent-rooms', { method: 'POST', body: JSON.stringify(payload), signal });
        return fetchV2AgentRoomsDirectory(signal);
}

export async function deleteV2Expert(expertId: string, signal?: AbortSignal): Promise<V2AgentRoomsDirectory> {
    try {
        await api(`/api/agent-rooms/experts/${encodeURIComponent(expertId)}`, { method: 'DELETE', signal });
    } catch (cause) {
        if (cause instanceof ApiError && (cause.status === 404 || cause.status === 405)) {
            await api('/api/agent-rooms', {
                method: 'POST',
                body: JSON.stringify({
                    command: { type: 'delete_agent', input: { id: expertId, expert_id: expertId } },
                }),
                signal,
            });
        } else {
            throw cause;
        }
    }
    return fetchV2AgentRoomsDirectory(signal);
}

export async function updateV2AgentRoom(
    roomId: string,
    input: { name?: string; participantExpertIds?: string[]; sessionId?: string },
    signal?: AbortSignal,
): Promise<V2AgentRoomsDirectory> {
    const restBody = {
        ...(input.name !== undefined ? { name: input.name.trim() } : {}),
        ...(input.participantExpertIds !== undefined ? { participant_expert_ids: input.participantExpertIds } : {}),
        ...(input.sessionId !== undefined ? { session_id: input.sessionId } : {}),
    };
    await api('/api/agent-rooms', {
        method: 'POST',
        body: JSON.stringify({
            command: {
                type: 'update_room',
                input: { id: roomId, room_id: roomId, ...restBody },
            },
        }),
        signal,
    });
    return fetchV2AgentRoomsDirectory(signal);
}

export async function attachV2ConversationToRoom(
    conversationId: string,
    roomId: string | null,
    signal?: AbortSignal,
    currentRoomId?: string | null,
): Promise<V2AgentRoom | null> {
    if (!roomId) {
        let targetRoomId = currentRoomId ?? null;
        if (!targetRoomId) {
            const dir = await fetchV2AgentRoomsDirectory(signal);
            targetRoomId = dir.rooms.find(r => r.sessionId === conversationId)?.id ?? null;
        }
        if (!targetRoomId) return null;
        await api<Record<string, unknown>>('/api/agent-rooms', {
            method: 'POST',
            body: JSON.stringify({
                command: {
                    type: 'update_room',
                    input: { id: targetRoomId, detach: true, session_id: null },
                },
            }),
            signal,
        });
        return null;
    }
    const res = await api<Record<string, unknown>>('/api/agent-rooms', {
        method: 'POST',
        body: JSON.stringify({
            command: {
                type: 'update_room',
                input: { id: roomId, room_id: roomId, session_id: conversationId, conversation_id: conversationId },
            },
        }),
        signal,
    });
    const result = (res.result && typeof res.result === 'object' ? res.result : res) as Record<string, unknown>;
    return parseRoomItem(result.room ?? res.item);
}

export interface V2WorkspaceDirectoryEntry {
    name: string;
    path: string;
    isRoot: boolean;
}

export interface V2WorkspaceDirectoryListing {
    path: string | null;
    parent: string | null;
    entries: V2WorkspaceDirectoryEntry[];
    sharedRootDirs: string[];
    defaultWorkspaceDir: string;
    isScratchWorkspace: boolean;
    recentWorkspaces: string[];
}

export async function listV2WorkspaceDirectories(
    path?: string | null,
    signal?: AbortSignal,
): Promise<V2WorkspaceDirectoryListing> {
    const query = path && path.trim() ? `?path=${encodeURIComponent(path.trim())}` : '';
    const res = await api<Record<string, unknown>>(`/api/workspace/directories${query}`, { signal });
    const rawEntries = Array.isArray(res.entries) ? res.entries : [];
    return {
        path: typeof res.path === 'string' ? res.path : null,
        parent: typeof res.parent === 'string' ? res.parent : null,
        entries: rawEntries
            .filter((e): e is Record<string, unknown> => !!e && typeof e === 'object')
            .map(e => ({
                name: String(e.name ?? ''),
                path: String(e.path ?? ''),
                isRoot: e.is_root === true,
            }))
            .filter(e => e.path.length > 0),
        sharedRootDirs: Array.isArray(res.shared_root_dirs) ? res.shared_root_dirs.map(String) : [],
        defaultWorkspaceDir: typeof res.default_workspace_dir === 'string' ? res.default_workspace_dir : '',
        isScratchWorkspace: res.is_scratch_workspace === true,
        recentWorkspaces: Array.isArray(res.recent_workspaces) ? res.recent_workspaces.map(String) : [],
    };
}

export async function updateV2ConversationWorkspace(
    conversationId: string,
    workspaceRoot: string,
): Promise<{ workspaceRoot: string; isScratchWorkspace: boolean }> {
    const res = await api<Record<string, unknown>>(`${conversationUrl(conversationId)}/workspace`, {
        method: 'PATCH',
        body: JSON.stringify({ workspace_root: workspaceRoot }),
    });
    return {
        workspaceRoot: typeof res.workspace_root === 'string' ? res.workspace_root : workspaceRoot,
        isScratchWorkspace: res.is_scratch_workspace === true,
    };
}

export async function listV2ConversationArtifacts(
    conversationId: string,
    signal?: AbortSignal,
): Promise<V2Artifact[]> {
    try {
        const res = await api<Record<string, unknown>>(`${conversationUrl(conversationId)}/artifacts`, { signal });
        const raw = Array.isArray(res.artifacts)
            ? res.artifacts
            : Array.isArray(res.items)
              ? res.items
              : Array.isArray(res)
                ? (res as unknown[])
                : [];
        return raw
            .filter((entry): entry is Record<string, unknown> => !!entry && typeof entry === 'object')
            .map((entry, idx) => {
                const item = (
                    entry.item && typeof entry.item === 'object' && !Array.isArray(entry.item)
                        ? entry.item
                        : entry
                ) as Record<string, unknown>;
                const createdMs =
                    typeof item.createdAtMs === 'number'
                        ? item.createdAtMs
                        : typeof item.created_at_ms === 'number'
                          ? item.created_at_ms
                          : typeof entry.createdAtMs === 'number'
                            ? entry.createdAtMs
                            : typeof entry.created_at_ms === 'number'
                              ? entry.created_at_ms
                              : undefined;
                const pathVal =
                    typeof item.path === 'string'
                        ? item.path
                        : typeof entry.path === 'string'
                          ? entry.path
                          : undefined;
                const identityObj =
                    item.identity && typeof item.identity === 'object'
                        ? (item.identity as Record<string, unknown>)
                        : null;
                return {
                    id: String(
                        entry.id ??
                            item.id ??
                            item.artifact_id ??
                            item.artifactId ??
                            identityObj?.surface_id ??
                            (entry.seq != null ? `art-seq-${entry.seq}-${idx}` : `art-${idx}`),
                    ),
                    title: String(
                        item.title ??
                            item.name ??
                            item.filename ??
                            item.path ??
                            entry.title ??
                            entry.name ??
                            entry.path ??
                            item.summary ??
                            `Artifact ${idx + 1}`,
                    ),
                    kind: String(entry.kind ?? item.kind ?? item.type ?? 'file'),
                    path: pathVal,
                    mimeType:
                        typeof item.mimeType === 'string'
                            ? item.mimeType
                            : typeof item.mime_type === 'string'
                              ? item.mime_type
                              : typeof entry.mimeType === 'string'
                                ? entry.mimeType
                                : typeof entry.mime_type === 'string'
                                  ? entry.mime_type
                                  : undefined,
                    size:
                        typeof item.size === 'number'
                            ? item.size
                            : typeof item.byte_count === 'number'
                              ? item.byte_count
                              : typeof item.size_bytes === 'number'
                                ? item.size_bytes
                                : typeof entry.size === 'number'
                                  ? entry.size
                                  : undefined,
                    content:
                        typeof item.content === 'string'
                            ? item.content
                            : typeof item.text === 'string'
                              ? item.text
                              : typeof entry.content === 'string'
                                ? entry.content
                                : undefined,
                    preview:
                        typeof item.preview === 'string'
                            ? item.preview
                            : typeof item.summary === 'string'
                              ? item.summary
                              : typeof entry.preview === 'string'
                                ? entry.preview
                                : typeof entry.summary === 'string'
                                  ? entry.summary
                                  : undefined,
                    createdAt:
                        typeof item.createdAt === 'string'
                            ? item.createdAt
                            : typeof item.created_at === 'string'
                              ? item.created_at
                              : typeof entry.createdAt === 'string'
                                ? entry.createdAt
                                : typeof entry.created_at === 'string'
                                  ? entry.created_at
                                  : createdMs !== undefined
                                    ? new Date(createdMs).toLocaleString()
                                    : undefined,
                    messageId:
                        typeof item.messageId === 'string'
                            ? item.messageId
                            : typeof item.message_id === 'string'
                              ? item.message_id
                              : typeof entry.messageId === 'string'
                                ? entry.messageId
                                : typeof entry.message_id === 'string'
                                  ? entry.message_id
                                  : undefined,
                };
            });
    } catch (cause) {
        if (cause instanceof ApiError && cause.status === 404) return [];
        throw cause;
    }
}

export async function searchV2ConversationRecall(
    conversationId: string,
    query: string,
    signal?: AbortSignal,
): Promise<V2RecallHit[]> {
    const trimmed = query.trim();
    if (!trimmed) return [];
    const res = await api<Record<string, unknown>>(
        `${conversationUrl(conversationId)}/recall`,
        {
            method: 'POST',
            body: JSON.stringify({ query: trimmed }),
            signal,
        },
    );
    const raw = Array.isArray(res.hits)
        ? res.hits
        : Array.isArray(res.matches)
          ? res.matches
          : Array.isArray(res.events)
            ? res.events
            : Array.isArray(res.results)
              ? res.results
              : [];
    return raw
        .filter((item): item is Record<string, unknown> => !!item && typeof item === 'object')
        .map((item, idx) => {
            const payload = (item.payload && typeof item.payload === 'object' ? item.payload : item) as Record<string, unknown>;
            const seq = typeof item.seq === 'number' ? item.seq : undefined;
            const createdMs =
                typeof item.createdAtMs === 'number'
                    ? item.createdAtMs
                    : typeof item.created_at_ms === 'number'
                      ? item.created_at_ms
                      : undefined;
            return {
                messageId: String(
                    item.messageId ??
                        item.message_id ??
                        item.id ??
                        (seq != null ? `msg-${seq}` : `hit-${idx}`),
                ),
                seq,
                ordinal: typeof item.message_ordinal === 'number' ? item.message_ordinal : seq !== undefined ? seq : idx + 1,
                role: String(item.role ?? payload.role ?? item.kind ?? 'message'),
                snippet: String(item.snippet ?? item.text ?? payload.text ?? payload.content ?? payload.summary ?? ''),
                timestamp: typeof item.createdAt === 'string'
                    ? item.createdAt
                    : typeof item.created_at === 'string'
                      ? item.created_at
                      : createdMs !== undefined
                        ? new Date(createdMs).toLocaleString()
                        : undefined,
            };
        })
        .filter(h => h.snippet);
}

export async function searchV2Documents(query: string, signal?: AbortSignal): Promise<V2DocumentSearchHit[]> {
    const trimmed = query.trim();
    if (!trimmed) return [];
    const res = await api<Record<string, unknown>>('/api/documents/search', {
        method: 'POST',
        body: JSON.stringify({ query: trimmed }),
        signal,
    });
    const hits: V2DocumentSearchHit[] = [];
    const seen = new Set<string>();
    const pushDocs = (arr: unknown, defaultKind: V2DocumentSearchHit['kind']) => {
        if (!Array.isArray(arr)) return;
        for (let i = 0; i < arr.length; i++) {
            const item = arr[i];
            if (!item || typeof item !== 'object') continue;
            const o = item as Record<string, unknown>;
            const kind: V2DocumentSearchHit['kind'] =
                o.kind === 'memory' || o.kind === 'file' || o.kind === 'document' ? o.kind : defaultKind;
            const id = String(o.id ?? o.chunk_id ?? o.path ?? `${kind}-${i}`);
            const dedupeKey = `${kind}:${id}`;
            if (seen.has(dedupeKey)) continue;
            seen.add(dedupeKey);
            hits.push({
                id,
                kind,
                title: String(o.title ?? o.source_name ?? o.name ?? o.path ?? `Match ${i + 1}`),
                snippet: typeof o.snippet === 'string'
                    ? o.snippet
                    : typeof o.content === 'string'
                      ? o.content
                      : typeof o.text === 'string'
                        ? o.text
                        : undefined,
                path: typeof o.path === 'string' ? o.path : typeof o.location === 'string' ? o.location : undefined,
                sourceId: typeof o.source_id === 'string' ? o.source_id : typeof o.sourceId === 'string' ? o.sourceId : undefined,
                score: typeof o.score === 'number' ? o.score : undefined,
            });
        }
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
    const res = await api<Record<string, unknown>>(`/api/data-sources/${encodeURIComponent(sourceId)}/index`, {
        method: 'POST',
        body: '{}',
        signal,
    });
    return {
        ok: res.ok !== false,
        indexedChunks:
            typeof res.indexed_chunks === 'number'
                ? res.indexed_chunks
                : typeof res.indexedChunks === 'number'
                  ? res.indexedChunks
                  : typeof res.chunks === 'number'
                    ? res.chunks
                    : undefined,
        message: typeof res.message === 'string' ? res.message : undefined,
    };
}

function parsePlanResponse(raw: unknown): V2ConversationPlan {
    const o = (raw && typeof raw === 'object' ? raw : {}) as Record<string, unknown>;
    const inner = (o.plan && typeof o.plan === 'object' ? o.plan : o) as Record<string, unknown>;
    const enabled = Boolean(o.enabled ?? o.planMode ?? o.plan_mode ?? inner.enabled ?? false);
    const statusRaw = String(inner.status ?? o.status ?? (enabled ? 'draft' : 'idle')).toLowerCase();
    const status: V2ConversationPlan['status'] =
        statusRaw === 'draft' ||
        statusRaw === 'proposed' ||
        statusRaw === 'pending' ||
        statusRaw === 'awaiting_approval' ||
        statusRaw === 'pending_approval' ||
        statusRaw === 'approved' ||
        statusRaw === 'rejected' ||
        statusRaw === 'executing' ||
        statusRaw === 'completed'
            ? (statusRaw === 'pending_approval' ? 'awaiting_approval' : statusRaw)
            : 'idle';
    const rawSteps = Array.isArray(inner.steps) ? inner.steps : Array.isArray(o.steps) ? o.steps : [];
    const steps: V2ConversationPlanStep[] = rawSteps
        .map((s, idx): V2ConversationPlanStep | null => {
            if (typeof s === 'string') return { id: `step-${idx}`, title: s };
            if (!s || typeof s !== 'object') return null;
            const so = s as Record<string, unknown>;
            const title = String(so.title ?? so.description ?? so.step ?? so.content ?? '').trim();
            if (!title) return null;
            return {
                id: typeof so.id === 'string' ? so.id : `step-${idx}`,
                title,
                status: typeof so.status === 'string' ? so.status : undefined,
                detail: typeof so.detail === 'string' ? so.detail : undefined,
            };
        })
        .filter((s): s is V2ConversationPlanStep => s !== null);
    return {
        enabled,
        status,
        summary:
            typeof inner.summary === 'string'
                ? inner.summary
                : typeof inner.title === 'string'
                  ? inner.title
                  : typeof o.summary === 'string'
                    ? o.summary
                    : typeof o.title === 'string'
                      ? o.title
                      : undefined,
        markdown: typeof inner.markdown === 'string'
            ? inner.markdown
            : typeof inner.content === 'string'
              ? inner.content
              : typeof o.markdown === 'string'
                ? o.markdown
                : undefined,
        steps,
        updatedAt: typeof inner.updatedAt === 'string'
            ? inner.updatedAt
            : typeof inner.updated_at === 'string'
              ? inner.updated_at
              : undefined,
    };
}

export async function getV2ConversationPlan(
    conversationId: string,
    signal?: AbortSignal,
): Promise<V2ConversationPlan> {
    try {
        const res = await api<Record<string, unknown>>(`${conversationUrl(conversationId)}/plan`, { signal });
        return parsePlanResponse(res);
    } catch (cause) {
        if (cause instanceof ApiError && cause.status === 404) {
            return { enabled: false, status: 'idle', steps: [] };
        }
        throw cause;
    }
}

export async function updateV2ConversationPlan(
    conversationId: string,
    payload: {
        enabled?: boolean;
        action?: 'enable' | 'disable' | 'approve' | 'reject' | 'clear';
        feedback?: string;
    },
    signal?: AbortSignal,
): Promise<V2ConversationPlan> {
    const res = await api<Record<string, unknown>>(`${conversationUrl(conversationId)}/plan`, {
        method: 'POST',
        body: JSON.stringify({
            ...(payload.enabled !== undefined ? { enabled: payload.enabled, plan_mode: payload.enabled } : {}),
            ...(payload.action ? { action: payload.action } : {}),
            ...(payload.feedback ? { feedback: payload.feedback } : {}),
        }),
        signal,
    });
    return parsePlanResponse(res);
}

export function normalizeSubagentTaskStatus(rawStatus: unknown, fallback: V2SubagentTask['status'] = 'queued'): V2SubagentTask['status'] {
    const st = String(rawStatus ?? '').trim().toLowerCase();
    if (!st) return fallback;
    if (st === 'completed' || st === 'done' || st === 'succeeded' || st === 'finished') return 'completed';
    if (st === 'failed' || st === 'error' || st === 'interrupted') return 'failed';
    if (st === 'cancelled' || st === 'canceled' || st === 'stopped') return 'cancelled';
    if (st === 'queued' || st === 'pending' || st === 'todo' || st === 'open') return 'queued';
    if (st === 'waiting' || st === 'waiting_input' || st === 'waiting_for_input') return 'waiting';
    if (st === 'running' || st === 'in_progress' || st === 'executing' || st === 'active' || st === 'working' || st === 'started') return 'running';
    return fallback;
}

export function parseSubagentTask(raw: unknown, idx = 0): V2SubagentTask | null {
    if (!raw || typeof raw !== 'object') return null;
    const o = raw as Record<string, unknown>;
    const rawId = o.id ?? o.task_id ?? o.taskId ?? o.subagent_id ?? o.call_id ?? o.callId;
    const id = String(rawId ?? `task-${idx}`).trim();
    const rawTitle = o.title ?? o.label ?? o.name ?? o.content ?? o.subject ?? o.task ?? o.goal ?? o.prompt;
    const title = String(rawTitle ?? '').trim();
    if (!id || !title) return null;
    const status = normalizeSubagentTaskStatus(o.status ?? o.state, 'queued');
    const updatedAtMs =
        typeof o.updated_at_ms === 'number' && Number.isFinite(o.updated_at_ms)
            ? o.updated_at_ms
            : typeof o.updatedAtMs === 'number' && Number.isFinite(o.updatedAtMs)
              ? o.updatedAtMs
              : undefined;
    const parentId =
        typeof o.parent_task_id === 'string' && o.parent_task_id.trim()
            ? o.parent_task_id
            : typeof o.parentTaskId === 'string' && o.parentTaskId.trim()
              ? o.parentTaskId
              : typeof o.parent_id === 'string' && o.parent_id.trim()
                ? o.parent_id
                : typeof o.parentId === 'string' && o.parentId.trim()
                  ? o.parentId
                  : undefined;
    const childSessionId =
        typeof o.child_session_id === 'string' && o.child_session_id.trim()
            ? o.child_session_id
            : typeof o.childSessionId === 'string' && o.childSessionId.trim()
              ? o.childSessionId
              : undefined;
    const worktreePath =
        typeof o.worktree_path === 'string' && o.worktree_path.trim()
            ? o.worktree_path
            : typeof o.worktreePath === 'string' && o.worktreePath.trim()
              ? o.worktreePath
              : undefined;
    const branch = typeof o.branch === 'string' && o.branch.trim() ? o.branch : undefined;
    const activeTool =
        typeof o.active_tool === 'string' && o.active_tool.trim()
            ? o.active_tool
            : typeof o.activeTool === 'string' && o.activeTool.trim()
              ? o.activeTool
              : undefined;
    const steps = typeof o.steps === 'number' && Number.isFinite(o.steps) ? o.steps : undefined;
    return {
        id,
        parentId,
        title,
        status,
        kind: typeof o.kind === 'string' ? o.kind : typeof o.type === 'string' ? o.type : undefined,
        agent:
            typeof o.agent === 'string'
                ? o.agent
                : typeof o.expert === 'string'
                  ? o.expert
                  : typeof o.role === 'string'
                    ? o.role
                    : undefined,
        detail: typeof o.detail === 'string' ? o.detail : typeof o.summary === 'string' ? o.summary : typeof o.message === 'string' ? o.message : undefined,
        progress: typeof o.progress === 'number' ? o.progress : undefined,
        updatedAt: typeof o.updated_at === 'string'
            ? o.updated_at
            : typeof o.updatedAt === 'string'
              ? o.updatedAt
              : updatedAtMs !== undefined
                ? new Date(updatedAtMs).toLocaleTimeString()
                : undefined,
        childSessionId,
        worktreePath,
        branch,
        activeTool,
        steps,
        updatedAtMs,
    };
}

function parseTaskEventFrame(ev: Record<string, unknown>): { tasks?: V2SubagentTask[]; update?: V2SubagentTask } | null {
    const kind = String(ev.kind ?? '').trim().toLowerCase();
    const payload = (ev.payload && typeof ev.payload === 'object' && !Array.isArray(ev.payload)
        ? ev.payload
        : {}) as Record<string, unknown>;
    const nestedList = Array.isArray(payload.tasks)
        ? payload.tasks
        : Array.isArray(payload.todos)
          ? payload.todos
          : null;
    if (nestedList) {
        return { tasks: nestedList.map(parseSubagentTask).filter((t): t is V2SubagentTask => !!t) };
    }
    const isTrackedKind =
        kind.startsWith('tool_') ||
        kind.startsWith('subagent_') ||
        kind.startsWith('task_');
    if (!isTrackedKind) return null;

    const rawId =
        payload.task_id ??
        payload.taskId ??
        payload.subagent_id ??
        payload.call_id ??
        payload.callId ??
        payload.id;
    const id = rawId != null ? String(rawId).trim() : '';
    const title = String(
        payload.title ??
            payload.label ??
            payload.name ??
            payload.tool ??
            payload.tool_name ??
            payload.content ??
            payload.goal ??
            '',
    ).trim();
    if (!id || !title) return null;

    let inferredStatus: V2SubagentTask['status'] | null = null;
    if (payload.status !== undefined || payload.state !== undefined) {
        inferredStatus = normalizeSubagentTaskStatus(payload.status ?? payload.state, 'queued');
    } else if (kind.endsWith('_finished') || kind.endsWith('_completed') || kind.endsWith('_succeeded')) {
        inferredStatus = payload.is_error === true || payload.ok === false ? 'failed' : 'completed';
    } else if (kind.endsWith('_failed') || kind.endsWith('_error')) {
        inferredStatus = 'failed';
    } else if (kind.endsWith('_cancelled') || kind.endsWith('_canceled') || kind.endsWith('_stopped')) {
        inferredStatus = 'cancelled';
    } else if (kind.endsWith('_started') || kind.endsWith('_running') || kind.endsWith('_progress')) {
        inferredStatus = 'running';
    } else if (kind.endsWith('_queued') || kind.endsWith('_created')) {
        inferredStatus = 'queued';
    }
    if (!inferredStatus) return null;

    const createdMs =
        typeof ev.created_at_ms === 'number'
            ? ev.created_at_ms
            : typeof ev.createdAtMs === 'number'
              ? ev.createdAtMs
              : undefined;
    return {
        update: {
            id,
            parentId:
                typeof payload.parent_task_id === 'string'
                    ? payload.parent_task_id
                    : typeof payload.parentTaskId === 'string'
                      ? payload.parentTaskId
                      : typeof payload.parent_id === 'string'
                        ? payload.parent_id
                        : typeof payload.parentId === 'string'
                          ? payload.parentId
                          : undefined,
            title,
            status: inferredStatus,
            kind:
                typeof payload.kind === 'string'
                    ? payload.kind
                    : kind.startsWith('tool_')
                      ? 'tool'
                      : kind.startsWith('subagent_')
                        ? 'subagent'
                        : 'task',
            agent:
                typeof payload.agent === 'string'
                    ? payload.agent
                    : typeof payload.expert === 'string'
                      ? payload.expert
                      : typeof payload.role === 'string'
                        ? payload.role
                        : undefined,
            detail:
                typeof payload.summary === 'string'
                    ? payload.summary
                    : typeof payload.detail === 'string'
                      ? payload.detail
                      : typeof payload.message === 'string'
                        ? payload.message
                        : undefined,
            progress: typeof payload.progress === 'number' ? payload.progress : undefined,
            updatedAt: createdMs !== undefined ? new Date(createdMs).toLocaleTimeString() : undefined,
            childSessionId:
                typeof payload.child_session_id === 'string'
                    ? payload.child_session_id
                    : typeof payload.childSessionId === 'string'
                      ? payload.childSessionId
                      : undefined,
            worktreePath:
                typeof payload.worktree_path === 'string'
                    ? payload.worktree_path
                    : typeof payload.worktreePath === 'string'
                      ? payload.worktreePath
                      : undefined,
            branch: typeof payload.branch === 'string' ? payload.branch : undefined,
            activeTool:
                typeof payload.active_tool === 'string'
                    ? payload.active_tool
                    : typeof payload.activeTool === 'string'
                      ? payload.activeTool
                      : undefined,
            steps: typeof payload.steps === 'number' && Number.isFinite(payload.steps) ? payload.steps : undefined,
            updatedAtMs: createdMs,
        },
    };
}

export async function subscribeV2ConversationTasks(
    conversationId: string,
    callbacks: {
        onTasks: (tasks: V2SubagentTask[]) => void;
        onTaskUpdate?: (task: V2SubagentTask) => void;
        onError?: (message: string) => void;
    },
    signal?: AbortSignal,
): Promise<void> {
    const response = await apiResponse(`${conversationUrl(conversationId)}/tasks/events`, {
        method: 'GET',
        signal,
        headers: { Accept: 'text/event-stream, application/json' },
    });
    if (!response.ok) {
        if (response.status === 404) return;
        const body = await response.json().catch(() => ({} as Record<string, unknown>));
        throw apiErrorFromPayload(response.status, body);
    }
    const contentType = response.headers.get('content-type') ?? '';
    if (contentType.includes('application/json')) {
        const data = (await response.json().catch(() => ({}))) as Record<string, unknown>;
        const arr = Array.isArray(data.tasks)
            ? data.tasks
            : Array.isArray(data.todos)
              ? data.todos
              : Array.isArray(data.items)
                ? data.items
                : [];
        callbacks.onTasks(arr.map(parseSubagentTask).filter((t): t is V2SubagentTask => !!t));
        return;
    }
    const reader = response.body?.getReader();
    if (!reader) return;
    const decoder = new TextDecoder();
    let buffer = '';

    const handleFrame = (frame: string) => {
        const dataLines = frame
            .split(/\r?\n/)
            .filter(line => line.startsWith('data:'))
            .map(line => line.slice(5).trimStart());
        if (!dataLines.length) return;
        const payload = dataLines.join('\n').trim();
        if (!payload || payload === '[DONE]') return;
        let ev: Record<string, unknown>;
        try {
            ev = JSON.parse(payload) as Record<string, unknown>;
        } catch {
            return;
        }
        const evType = typeof ev.type === 'string' ? ev.type : '';
        const list = Array.isArray(ev.tasks)
            ? ev.tasks
            : Array.isArray(ev.todos)
              ? ev.todos
              : null;
        if (list) {
            callbacks.onTasks(list.map(parseSubagentTask).filter((t): t is V2SubagentTask => !!t));
            return;
        }
        if (evType === 'task_snapshot') {
            return;
        }
        if (evType === 'task_projection') {
            const proj = (ev.taskProjection ?? ev.task_projection ?? ev.projection) as Record<string, unknown> | null | undefined;
            const projList = proj && typeof proj === 'object'
                ? (Array.isArray(proj.tasks)
                    ? proj.tasks
                    : Array.isArray(proj.todos)
                      ? proj.todos
                      : Array.isArray(proj.items)
                        ? proj.items
                        : null)
                : null;
            if (projList) {
                callbacks.onTasks(projList.map(parseSubagentTask).filter((t): t is V2SubagentTask => !!t));
            }
            return;
        }
        if (evType === 'task_event') {
            const normalized = parseTaskEventFrame(ev);
            if (normalized?.tasks) {
                callbacks.onTasks(normalized.tasks);
            } else if (normalized?.update) {
                callbacks.onTaskUpdate?.(normalized.update);
            }
            return;
        }
        if (ev.task && typeof ev.task === 'object') {
            const parsed = parseSubagentTask(ev.task, 0);
            if (parsed) callbacks.onTaskUpdate?.(parsed);
        } else if (!evType && (typeof ev.id === 'string' || typeof ev.task_id === 'string') && (ev.status !== undefined || ev.state !== undefined)) {
            const parsed = parseSubagentTask(ev, 0);
            if (parsed) callbacks.onTaskUpdate?.(parsed);
        }
    };

    let scanFrom = 0;
    try {
        while (true) {
            const { value, done } = await reader.read();
            if (done) {
                buffer += decoder.decode();
                break;
            }
            buffer += decoder.decode(value, { stream: true });
            let frameStart = 0;
            let pos = scanFrom;
            while (true) {
                const sep = findSseFrameSeparator(buffer, pos);
                if (!sep) break;
                const part = buffer.slice(frameStart, sep.index);
                frameStart = sep.index + sep.length;
                pos = frameStart;
                handleFrame(part);
            }
            if (frameStart > 0) {
                buffer = buffer.slice(frameStart);
            }
            scanFrom = Math.max(0, buffer.length - 3);
        }
        if (buffer.trim()) handleFrame(buffer);
    } finally {
        reader.releaseLock();
    }
}

export async function stopV2ConversationTask(
    conversationId: string,
    taskId: string,
    signal?: AbortSignal,
): Promise<void> {
    await api(`${conversationUrl(conversationId)}/tasks/${encodeURIComponent(taskId)}/stop`, {
        method: 'POST',
        body: JSON.stringify({ task_id: taskId }),
        signal,
    });
}

function parseWorktreeItem(raw: unknown, idx: number): V2GitWorktree | null {
    if (!raw || typeof raw !== 'object') return null;
    const o = raw as Record<string, unknown>;
    const path = String(o.path ?? o.worktree ?? '').trim();
    const rawBranch =
        typeof o.branch === 'string'
            ? o.branch.trim()
            : typeof o.ref === 'string'
              ? o.ref.trim()
              : typeof o.name === 'string'
                ? o.name.trim()
                : '';
    const detached =
        o.detached === true ||
        !rawBranch ||
        rawBranch === '(detached)' ||
        rawBranch === 'detached';
    const branch = rawBranch || '(detached)';
    if (!path && !rawBranch) return null;
    return {
        id: String(o.id ?? path ?? `${branch}-${idx}`),
        path: path || branch,
        branch,
        head: typeof o.head === 'string' ? o.head : typeof o.commit === 'string' ? o.commit : undefined,
        isMain: o.is_main === true || o.isMain === true || o.main === true,
        detached,
        locked: o.locked === true,
        prunable: o.prunable === true,
        dirty: o.dirty === true,
        status: typeof o.status === 'string' ? o.status : undefined,
    };
}

export async function listV2WorkspaceWorktrees(signal?: AbortSignal): Promise<{isRepository: boolean; worktrees: V2GitWorktree[]}> {
    try {
        const res = await api<Record<string, unknown>>('/api/workspace/worktrees', { signal });
        const raw = Array.isArray(res.worktrees)
            ? res.worktrees
            : Array.isArray(res.items)
              ? res.items
              : Array.isArray(res)
                ? (res as unknown[])
                : [];
        return { isRepository: res.isRepository !== false, worktrees: raw.map(parseWorktreeItem).filter((w): w is V2GitWorktree => !!w) };
    } catch (cause) {
        if (cause instanceof ApiError && cause.status === 404) return { isRepository: false, worktrees: [] };
        throw cause;
    }
}

export async function createV2WorkspaceWorktree(
    payload: { branch: string; path?: string; baseRef?: string },
    signal?: AbortSignal,
): Promise<{ ok: boolean; message?: string; worktree?: V2GitWorktree | null }> {
    const res = await api<Record<string, unknown>>('/api/workspace/worktrees', {
        method: 'POST',
        body: JSON.stringify({
            action: 'create',
            branch: payload.branch.trim(),
            ...(payload.path?.trim() ? { path: payload.path.trim() } : {}),
            ...(payload.baseRef?.trim() ? { base_ref: payload.baseRef.trim(), baseRef: payload.baseRef.trim() } : {}),
        }),
        signal,
    });
    return {
        ok: res.ok !== false,
        message: typeof res.message === 'string' ? res.message : undefined,
        worktree: parseWorktreeItem(res.worktree, 0),
    };
}

export async function integrateV2WorkspaceWorktree(
    worktree: Pick<V2GitWorktree, 'id' | 'path' | 'branch'>,
    signal?: AbortSignal,
): Promise<{ ok: boolean; message?: string }> {
    const res = await api<Record<string, unknown>>('/api/workspace/worktrees', {
        method: 'POST',
        body: JSON.stringify({
            action: 'integrate',
            id: worktree.id,
            path: worktree.path,
            branch: worktree.branch,
        }),
        signal,
    });
    return {
        ok: res.ok !== false,
        message: typeof res.message === 'string' ? res.message : typeof res.stdout === 'string' ? res.stdout : undefined,
    };
}

export async function removeV2WorkspaceWorktree(
    worktree: Pick<V2GitWorktree, 'id' | 'path' | 'branch'>,
    force = false,
    signal?: AbortSignal,
): Promise<{ ok: boolean; message?: string }> {
    const res = await api<Record<string, unknown>>('/api/workspace/worktrees', {
        method: 'POST',
        body: JSON.stringify({
            action: 'remove',
            id: worktree.id,
            path: worktree.path,
            branch: worktree.branch,
            force,
        }),
        signal,
    });
    return {
        ok: res.ok !== false,
        message: typeof res.message === 'string' ? res.message : typeof res.stdout === 'string' ? res.stdout : undefined,
    };
}

function firstRecord(value: unknown): Record<string, unknown> | null {
    if (Array.isArray(value)) {
        const first = value.find(item => !!item && typeof item === 'object' && !Array.isArray(item));
        return first ? (first as Record<string, unknown>) : null;
    }
    if (value && typeof value === 'object' && !Array.isArray(value)) {
        return value as Record<string, unknown>;
    }
    return null;
}

function parseTurnObservation(raw: unknown): V2TurnObservation {
    const outer = (raw && typeof raw === 'object' ? raw : {}) as Record<string, unknown>;
    const o = (outer.result && typeof outer.result === 'object' && !Array.isArray(outer.result)
        ? outer.result
        : outer) as Record<string, unknown>;
    const status = String(o.status ?? o.state ?? o.phase ?? '').toLowerCase();
    const toolCalls = parseV2ToolCalls(o.toolCalls ?? o.tool_calls, 'obs-tool');
    const rawPerm =
        firstRecord(o.pendingPermission) ??
        firstRecord(o.pending_permission) ??
        firstRecord(o.pendingPermissions) ??
        firstRecord(o.pending_permissions) ??
        firstRecord(o.permissions);
    const permId = rawPerm ? (rawPerm.requestId ?? rawPerm.request_id ?? rawPerm.id) : undefined;
    const pendingPermission: V2PermissionPrompt | null =
        rawPerm && typeof permId === 'string' && permId.trim()
            ? {
                  requestId: permId,
                  tool: String(rawPerm.tool ?? rawPerm.tool_name ?? rawPerm.name ?? 'tool'),
                  reason:
                      typeof rawPerm.reason === 'string'
                          ? rawPerm.reason
                          : typeof rawPerm.message === 'string'
                            ? rawPerm.message
                            : '',
                  arguments: rawPerm.arguments ?? rawPerm.args,
                  riskLevel: rawPerm.risk_level === 'high' ? 'high' : rawPerm.risk_level === 'normal' ? 'normal' : undefined,
                  allowSessionGrant:
                      typeof rawPerm.allow_session_grant === 'boolean'
                          ? rawPerm.allow_session_grant
                          : typeof rawPerm.allowSessionGrant === 'boolean'
                            ? rawPerm.allowSessionGrant
                            : undefined,
                  targetPreview: typeof rawPerm.target_preview === 'string' ? rawPerm.target_preview : undefined,
                  suggestedPrefix: parseSuggestedPrefix(rawPerm.suggested_prefix ?? rawPerm.suggestedPrefix),
              }
            : null;
    const rawQ =
        firstRecord(o.pendingQuestion) ??
        firstRecord(o.pending_question) ??
        firstRecord(o.pendingQuestions) ??
        firstRecord(o.pending_questions) ??
        firstRecord(o.questions);
    const qId = rawQ ? (rawQ.requestId ?? rawQ.request_id ?? rawQ.id) : undefined;
    const pendingQuestion: V2UserQuestion | null =
        rawQ && typeof qId === 'string' && qId.trim()
            ? {
                  requestId: qId,
                  question: String(rawQ.question ?? rawQ.prompt ?? rawQ.text ?? ''),
                  options: Array.isArray(rawQ.options) ? rawQ.options.map(String) : [],
              }
            : null;
    const needsResponse =
        o.needsResponse === true ||
        o.needs_response === true ||
        Boolean(pendingPermission) ||
        Boolean(pendingQuestion);
    const active =
        o.active === true ||
        o.running === true ||
        o.in_progress === true ||
        o.inProgress === true ||
        needsResponse ||
        status === 'running' ||
        status === 'streaming' ||
        status === 'working' ||
        status === 'waiting_permission' ||
        status === 'waiting_input' ||
        status === 'waiting_for_input';
    return {
        active,
        needsResponse,
        status: status || undefined,
        runId: typeof o.run_id === 'string' ? o.run_id : typeof o.runId === 'string' ? o.runId : undefined,
        text: typeof o.text === 'string' ? o.text : typeof o.partial_text === 'string' ? o.partial_text : typeof o.content === 'string' ? o.content : undefined,
        reasoning: typeof o.reasoning === 'string' ? o.reasoning : typeof o.partial_reasoning === 'string' ? o.partial_reasoning : undefined,
        toolCalls: toolCalls.length ? toolCalls : undefined,
        pendingPermission,
        pendingQuestion,
        usage: parseV2TokenUsage(o.usage),
        step: typeof o.step === 'string' ? o.step : typeof o.current_step === 'string' ? o.current_step : undefined,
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
    const response = await apiResponse(`${conversationUrl(conversationId)}/observe`, {
        method: 'GET',
        signal,
        headers: { Accept: 'text/event-stream, application/json' },
    });
    if (!response.ok) {
        if (response.status === 404) return;
        const body = await response.json().catch(() => ({} as Record<string, unknown>));
        throw apiErrorFromPayload(response.status, body);
    }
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

    await readTurnFrames(response, frame => dispatchV2StreamFrame(frame, callbacks, true));
}

export async function getV2BrowserState(signal?: AbortSignal): Promise<V2BrowserState> {
    const fallback: V2BrowserState = { managedAvailable: false, managedConnected: false, nativeConnected: false, pages: [] };
    try {
        const res = await api<Record<string, unknown>>('/api/native-browser/status', { signal });
        const rawPages = Array.isArray(res.pages) ? res.pages : Array.isArray(res.tabs) ? res.tabs : [];
        return {
            managedAvailable: Boolean(res.managed_available ?? res.managedAvailable ?? res.available ?? false),
            managedConnected: Boolean(res.managed_connected ?? res.managedConnected ?? res.running ?? false),
            nativeConnected: Boolean(res.native_connected ?? res.nativeConnected ?? res.connected ?? false),
            previewUrl: typeof res.preview_url === 'string' ? res.preview_url : typeof res.previewUrl === 'string' ? res.previewUrl : undefined,
            pages: rawPages
                .filter((p): p is Record<string, unknown> => !!p && typeof p === 'object')
                .map((p, idx) => ({
                    id: String(p.id ?? p.page_id ?? `page-${idx}`),
                    title: String(p.title ?? p.url ?? 'Page'),
                    url: String(p.url ?? ''),
                    active: p.active === true,
                })),
        };
    } catch {
        return fallback;
    }
}

export type V2ConversationPhase = 'idle' | 'running' | 'waiting_interaction' | 'cancelling' | 'failed';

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
    context_breakdown?: V2ContextBreakdown | null;
    started_at_ms: number;
    updated_at_ms: number;
}

export interface BackgroundTaskSummary {
    id: string;
    title: string;
    role: string;
    status: V2SubagentTask['status'];
    kind: string;
    summary?: string;
    active_tool?: string;
    steps: number;
    parent_task_id?: string;
    child_session_id?: string;
    worktree_path?: string;
    branch?: string;
    updated_at_ms: number;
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
    background_tasks: BackgroundTaskSummary[];
    context_breakdown?: V2ContextBreakdown | null;
    conversation_cache_usage?: V2TokenUsage | null;
    cache_hit_rate?: number | null;
    last_error?: string | null;
    last_error_detail?: CanonicalError | null;
    updated_at_ms: number;
}

export function extractPendingInteractionsFromSnapshot(
    snapshot: V2ConversationRuntimeSnapshot | null | undefined,
): { permissions: V2PermissionPrompt[]; questions: V2UserQuestion[] } {
    const permissions: V2PermissionPrompt[] = [];
    const questions: V2UserQuestion[] = [];
    if (!snapshot || !Array.isArray(snapshot.pending_interactions)) {
        return { permissions, questions };
    }
    for (const item of snapshot.pending_interactions) {
        if (!item || typeof item !== 'object' || !item.request_id) continue;
        if (item.kind === 'approval') {
            permissions.push({
                requestId: item.request_id,
                tool: item.tool_name ?? 'tool',
                reason: item.reason ?? '',
                arguments: item.arguments ?? {},
                riskLevel: item.risk_level === 'high' ? 'high' : item.risk_level === 'normal' ? 'normal' : undefined,
                allowSessionGrant: typeof item.allow_session_grant === 'boolean' ? item.allow_session_grant : undefined,
                targetPreview: typeof item.target_preview === 'string' && item.target_preview.trim() ? item.target_preview : undefined,
                suggestedPrefix: parseSuggestedPrefix(item.suggested_prefix),
            });
        } else if (item.kind === 'user_question') {
            questions.push({
                requestId: item.request_id,
                question: item.question ?? '',
                options: Array.isArray(item.options) ? item.options.map(String) : [],
            });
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

export function parseRuntimeSnapshot(
    fallbackConversationId: string,
    raw: Record<string, unknown>,
): V2ConversationRuntimeSnapshot {
    const ctrlRaw = (raw.control && typeof raw.control === 'object'
        ? (raw.control as Record<string, unknown>)
        : {}) as Record<string, unknown>;
    const rawPhase = String(raw.phase ?? 'idle');
    const phase: V2ConversationPhase =
        rawPhase === 'running' ||
        rawPhase === 'waiting_interaction' ||
        rawPhase === 'cancelling' ||
        rawPhase === 'failed'
            ? rawPhase
            : 'idle';
    const pendingRaw = Array.isArray(raw.pending_interactions) ? raw.pending_interactions : [];
    const pending_interactions: V2RuntimePendingInteraction[] = [];
    for (const item of pendingRaw) {
        if (!item || typeof item !== 'object') continue;
        const o = item as Record<string, unknown>;
        const kind = o.kind;
        const request_id = String(o.request_id ?? '').trim();
        if (!request_id) continue;
        if (kind === 'approval' || kind === 'user_question' || kind === 'device_tool') {
            pending_interactions.push({
                kind,
                request_id,
                conversation_id: String(o.conversation_id ?? fallbackConversationId),
                tool_name: typeof o.tool_name === 'string' ? o.tool_name : undefined,
                reason: typeof o.reason === 'string' ? o.reason : undefined,
                risk_level: o.risk_level === 'high' ? 'high' : o.risk_level === 'normal' ? 'normal' : undefined,
                allow_session_grant: typeof o.allow_session_grant === 'boolean' ? o.allow_session_grant : undefined,
                target_preview: typeof o.target_preview === 'string' && o.target_preview.trim() ? o.target_preview : undefined,
                suggested_prefix: parseSuggestedPrefix(o.suggested_prefix ?? o.suggestedPrefix),
                arguments: o.arguments,
                question: typeof o.question === 'string' ? o.question : undefined,
                options: Array.isArray(o.options) ? o.options.map(String) : undefined,
                expires_at_ms: typeof o.expires_at_ms === 'number' ? o.expires_at_ms : undefined,
            });
        }
    }
    const bgRaw = Array.isArray(raw.background_tasks)
        ? raw.background_tasks
        : Array.isArray(raw.backgroundTasks)
          ? raw.backgroundTasks
          : [];
    const background_tasks: BackgroundTaskSummary[] = [];
    for (const [idx, item] of bgRaw.entries()) {
        const parsed = parseSubagentTask(item, idx);
        if (!parsed) continue;
        background_tasks.push({
            id: parsed.id,
            title: parsed.title,
            role: parsed.agent ?? '',
            status: parsed.status,
            kind: parsed.kind ?? 'subagent',
            summary: parsed.detail,
            active_tool: parsed.activeTool,
            steps: parsed.steps !== undefined ? Math.max(0, Math.round(parsed.steps)) : 0,
            parent_task_id: parsed.parentId,
            child_session_id: parsed.childSessionId,
            worktree_path: parsed.worktreePath,
            branch: parsed.branch,
            updated_at_ms: parsed.updatedAtMs ?? 0,
        });
    }
    const lastErrorDetail = parseCanonicalError(raw.last_error_detail) ?? null;
    const contextBreakdown = parseV2ContextBreakdown(
        raw.context_breakdown ?? raw.contextBreakdown,
    );
    const rawCacheUsageObj =
        (raw.conversation_cache_usage ?? raw.conversationCacheUsage) as Record<string, unknown> | null | undefined;
    const rawUsageExplicitlyUnreported = Boolean(
        rawCacheUsageObj &&
            typeof rawCacheUsageObj === 'object' &&
            (rawCacheUsageObj.usage_reported === false || rawCacheUsageObj.usageReported === false),
    );
    const conversationCacheUsage = parseV2TokenUsage(rawCacheUsageObj);
    const rawCacheHitRate = raw.cache_hit_rate ?? raw.cacheHitRate;
    const cacheHitRate =
        rawUsageExplicitlyUnreported && !conversationCacheUsage
            ? null
            : typeof rawCacheHitRate === 'number' && Number.isFinite(rawCacheHitRate)
              ? conversationCacheUsage && conversationCacheUsage.usage_reported !== false && (conversationCacheUsage.input_tokens > 0 || conversationCacheUsage.cache_read_tokens > 0)
                  ? Math.max(0, Math.min(100, rawCacheHitRate))
                  : rawCacheHitRate > 0
                    ? Math.max(0, Math.min(100, rawCacheHitRate))
                    : null
              : conversationCacheUsage &&
                  conversationCacheUsage.usage_reported !== false &&
                  conversationCacheUsage.input_tokens > 0
                ? conversationCacheUsage.cache_hit_rate
                : null;
    return {
        schema_version: Number(raw.schema_version ?? 1),
        conversation_id: String(raw.conversation_id ?? fallbackConversationId),
        revision: Number(raw.revision ?? 0),
        phase,
        active_run_id: typeof raw.active_run_id === 'string' ? raw.active_run_id : null,
        live_turn:
            raw.live_turn && typeof raw.live_turn === 'object'
                ? (() => {
                      const lt = raw.live_turn as Record<string, unknown>;
                      const parsedAttr = parseReplyAttribution(
                          lt.reply_attribution ?? lt.replyAttribution,
                      );
                      const parsedStageTimeline = parseV2StageTimeline(
                          lt.stage_timeline ?? lt.stageTimeline,
                      );
                      const parsedLtBreakdown = parseV2ContextBreakdown(
                          lt.context_breakdown ?? lt.contextBreakdown,
                      );
                      const rawStepCount = lt.step_count ?? lt.stepCount;
                      return {
                          ...(lt as unknown as V2LiveTurnSnapshot),
                          reply_attribution: parsedAttr ?? null,
                          stage: typeof lt.stage === 'string' && lt.stage.trim() ? lt.stage.trim() : null,
                          stage_detail:
                              typeof (lt.stage_detail ?? lt.stageDetail) === 'string' &&
                              String(lt.stage_detail ?? lt.stageDetail).trim()
                                  ? String(lt.stage_detail ?? lt.stageDetail).trim()
                                  : null,
                          step_count:
                              typeof rawStepCount === 'number' && Number.isFinite(rawStepCount)
                                  ? Math.max(0, Math.round(rawStepCount))
                                  : null,
                          stage_timeline: parsedStageTimeline.length ? parsedStageTimeline : undefined,
                          context_breakdown: parsedLtBreakdown ?? null,
                      };
                  })()
                : null,
        pending_interactions,
        control: {
            draft_text: typeof ctrlRaw.draft_text === 'string' ? ctrlRaw.draft_text : '',
            draft_attachments: Array.isArray(ctrlRaw.draft_attachments) ? ctrlRaw.draft_attachments.filter(item => typeof item?.name === 'string' && typeof item?.mimeType === 'string') : [],
            draft_experts: Array.isArray(ctrlRaw.draft_experts) ? ctrlRaw.draft_experts.map(parseExpertItem).filter((item): item is V2Expert => item !== null) : [],
            permission_profile: normalizeV2PermissionProfile(ctrlRaw.permission_profile),
            plan_mode: ctrlRaw.plan_mode === true,
            projection_cursor: Number(ctrlRaw.projection_cursor ?? 0),
            model_override: typeof ctrlRaw.model_override === 'string' ? ctrlRaw.model_override : null,
            reasoning_effort: typeof ctrlRaw.reasoning_effort === 'string' ? ctrlRaw.reasoning_effort : null,
            active_toolset_ids: Array.isArray(ctrlRaw.active_toolset_ids)
                ? ctrlRaw.active_toolset_ids.filter((item): item is string => typeof item === 'string' && item.trim().length > 0)
                : [],
            updated_at_ms: Number(ctrlRaw.updated_at_ms ?? 0),
        },
        background_tasks,
        context_breakdown: contextBreakdown,
        conversation_cache_usage: conversationCacheUsage,
        cache_hit_rate: cacheHitRate,
        last_error: typeof raw.last_error === 'string' ? raw.last_error : lastErrorDetail?.user_message ?? null,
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
    key: string;
    title: string;
    role: 'subagent' | 'expert';
    expert_id?: string | null;
    expert_name?: string | null;
    backend: string;
    status: string;
    workspace_mode: 'inherit' | 'worktree';
    branch?: string | null;
    worktree_path?: string | null;
    verify_cmd?: string | null;
    verify_passed?: boolean | null;
    summary?: string | null;
    error?: string | null;
    updated_at_ms: number;
}

export interface OrchestrationRun {
    id: string;
    conversation_id: string;
    title: string;
    repo_root: string;
    base_ref: string;
    status: string;
    work_items: OrchestrationWorkItem[];
    created_at_ms: number;
    updated_at_ms: number;
}

export interface OrchestrationWorkDiff {
    ok: boolean;
    work_id: string;
    branch?: string;
    base_ref?: string;
    stat?: string;
    diff?: string;
    changed_files?: string[];
    error?: string;
}

export async function fetchOrchestrationRuns(
    conversationId?: string,
    signal?: AbortSignal,
): Promise<OrchestrationRun[]> {
    const query = conversationId ? `?conversation_id=${encodeURIComponent(conversationId)}` : '';
    const res = await api<Record<string, unknown>>(`/api/orchestration/runs${query}`, { signal });
    const list = Array.isArray(res.runs) ? res.runs : [];
    return list as OrchestrationRun[];
}

export async function fetchOrchestrationWorkDiff(
    workId: string,
    signal?: AbortSignal,
): Promise<OrchestrationWorkDiff> {
    return api<OrchestrationWorkDiff>(`/api/orchestration/work/${encodeURIComponent(workId)}/diff`, { signal });
}

export async function mergeOrchestrationWork(
    workId: string,
    signal?: AbortSignal,
): Promise<{ ok: boolean; error?: string }> {
    return api<{ ok: boolean; error?: string }>(`/api/orchestration/work/${encodeURIComponent(workId)}/merge`, {
        method: 'POST',
        body: JSON.stringify({}),
        signal,
    });
}

export async function discardOrchestrationWork(
    workId: string,
    signal?: AbortSignal,
): Promise<{ ok: boolean; error?: string }> {
    return api<{ ok: boolean; error?: string }>(`/api/orchestration/work/${encodeURIComponent(workId)}/discard`, {
        method: 'POST',
        body: JSON.stringify({}),
        signal,
    });
}

export async function cancelOrchestrationRun(
    runId: string,
    signal?: AbortSignal,
): Promise<{ ok: boolean; error?: string }> {
    return api<{ ok: boolean; error?: string }>(`/api/orchestration/runs/${encodeURIComponent(runId)}/cancel`, {
        method: 'POST',
        body: JSON.stringify({}),
        signal,
    });
}
