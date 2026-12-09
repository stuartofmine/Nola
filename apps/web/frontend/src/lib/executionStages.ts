import type { V2ToolCall } from './v2Chat';

export type ExecutionStageKind =
    | 'reading'
    | 'searching'
    | 'editing'
    | 'git'
    | 'command'
    | 'web'
    | 'memory'
    | 'delegating'
    | 'compacting'
    | 'analyzing'
    | 'working';

export type ExecutionStage = ExecutionStageKind;
export type LiveNarrativeStage = ExecutionStageKind | 'draftingReply';

export interface ToolCallStageGroup {
    id: string;
    stage: ExecutionStageKind;
    calls: V2ToolCall[];
    completedCount: number;
    failedCount: number;
    runningCount: number;
}

export interface StageCountSummary {
    stage: ExecutionStageKind;
    count: number;
}

const COMPACTING_EXACT = new Set([
    'context.compacted',
    'context_compacted',
    'compact',
    'compact_context',
    'compaction',
]);

const READING_EXACT = new Set([
    'read',
    'read_file',
    'view',
    'view_file',
    'view_file_outline',
    'view_code_item',
    'inspect',
    'inspect_file',
    'read_document',
    'read_pdf',
    'lsp',
]);

const SEARCHING_EXACT = new Set([
    'grep',
    'grep_search',
    'ripgrep',
    'glob',
    'glob_files',
    'list_dir',
    'list_files',
    'find',
    'find_by_name',
    'find_files',
    'search',
    'search_files',
    'code_search',
]);

const EDITING_EXACT = new Set([
    'edit_file',
    'write_file',
    'create_file',
    'delete_file',
    'patch_file',
    'apply_patch',
    'multi_edit',
    'replace_file_content',
    'multi_replace_file_content',
    'rename_file',
    'move_file',
]);

const GIT_EXACT = new Set([
    'git',
    'diff',
    'status',
    'commit',
    'git_status',
    'git_diff',
    'git_log',
    'git_commit',
    'workspace_diff',
    'workspace_review',
]);

const COMMAND_EXACT = new Set([
    'run_command',
    'bash',
    'pty_exec',
    'shell',
    'exec',
    'terminal',
    'run_tests',
    'test',
    'build',
    'code_exec',
    'quickjs',
    'execute_code',
]);

const WEB_EXACT = new Set([
    'web_search',
    'search_web',
    'web_fetch',
    'fetch_url',
    'open_url',
    'read_url',
]);

const MEMORY_EXACT = new Set([
    'search_memory',
    'save_memory',
    'read_memory',
    'update_memory',
    'delete_memory',
    'document_search',
    'recall',
    'recall_messages',
]);

const DELEGATING_EXACT = new Set([
    'spawn_agent',
    'delegate_expert',
    'task_control',
    'invoke_subagent',
    'define_subagent',
    'manage_subagents',
    'send_message',
]);

/**
 * Classifies a tool call into a concrete semantic execution stage using strictly
 * its canonical tool name (never user prompt keywords).
 */
export function classifyToolStage(toolName: string): ExecutionStageKind {
    const raw = (toolName || '').trim().toLowerCase();
    const normalized = raw.includes(':') ? raw.slice(raw.lastIndexOf(':') + 1) : raw;

    if (COMPACTING_EXACT.has(normalized) || normalized.includes('compact')) {
        return 'compacting';
    }
    if (
        WEB_EXACT.has(normalized) ||
        normalized.startsWith('browser_') ||
        normalized.startsWith('cdp_') ||
        normalized.startsWith('web_')
    ) {
        return 'web';
    }
    if (
        MEMORY_EXACT.has(normalized) ||
        normalized.startsWith('memory_') ||
        normalized.startsWith('recall_') ||
        normalized.startsWith('knowledge_') ||
        normalized.startsWith('data_source_') ||
        normalized.startsWith('skill_')
    ) {
        return 'memory';
    }
    if (
        DELEGATING_EXACT.has(normalized) ||
        normalized.startsWith('subagent_') ||
        normalized.startsWith('room_') ||
        normalized.startsWith('agent_')
    ) {
        return 'delegating';
    }
    if (
        GIT_EXACT.has(normalized) ||
        normalized.startsWith('git_') ||
        normalized.startsWith('git.')
    ) {
        return 'git';
    }
    if (
        EDITING_EXACT.has(normalized) ||
        normalized.startsWith('edit_') ||
        normalized.startsWith('write_') ||
        normalized.startsWith('delete_') ||
        normalized.startsWith('patch_')
    ) {
        return 'editing';
    }
    if (
        COMMAND_EXACT.has(normalized) ||
        normalized.startsWith('pty_') ||
        normalized.startsWith('shell_') ||
        normalized.startsWith('run_')
    ) {
        return 'command';
    }
    if (
        SEARCHING_EXACT.has(normalized) ||
        normalized.startsWith('grep_') ||
        normalized.startsWith('glob_') ||
        normalized.startsWith('find_') ||
        normalized.startsWith('list_')
    ) {
        return 'searching';
    }
    if (
        READING_EXACT.has(normalized) ||
        normalized.startsWith('lsp_') ||
        normalized.startsWith('lsp.') ||
        normalized.startsWith('inspect_') ||
        normalized.startsWith('view_') ||
        normalized.startsWith('read_')
    ) {
        return 'reading';
    }
    return 'working';
}

export function normalizeBackendStage(stage: string | null | undefined): ExecutionStageKind | null {
    if (!stage || typeof stage !== 'string') return null;
    const normalized = stage.trim().toLowerCase().replace(/[\s.-]+/g, '_');
    switch (normalized) {
        case 'reading':
        case 'inspecting':
            return 'reading';
        case 'searching':
        case 'exploring':
        case 'exploring_codebase':
            return 'searching';
        case 'editing':
        case 'editing_files':
        case 'writing':
            return 'editing';
        case 'git':
        case 'diff':
        case 'reviewing_diff':
            return 'git';
        case 'command':
        case 'running_command':
        case 'running':
        case 'executing':
        case 'testing':
        case 'building':
            return 'command';
        case 'web':
        case 'searching_web':
        case 'browsing':
        case 'fetching':
            return 'web';
        case 'memory':
        case 'consulting_memory':
        case 'recalling':
            return 'memory';
        case 'delegating':
        case 'delegating_subtask':
        case 'subagent':
            return 'delegating';
        case 'compacting':
        case 'compact':
        case 'context_compacted':
            return 'compacting';
        case 'analyzing':
        case 'planning':
        case 'thinking':
        case 'reasoning':
        case 'synthesizing':
            return 'analyzing';
        case 'working':
        case 'processing':
            return 'working';
        default:
            return null;
    }
}

/**
 * Resolves the live execution narrative stage:
 * 1. If a tool is actively running, uses that tool's concrete stage.
 * 2. During inter-tool gaps (`toolCalls.length > 0`, none running):
 *    - If assistant reply text has started streaming, returns `'draftingReply'`.
 *    - Otherwise anchors on the most recent concrete tool stage (avoiding generic "Analyzing results…").
 * 3. Before any tool calls: returns `'draftingReply'` if content is streaming,
 *    otherwise the explicit backend stage or `'working'`.
 */
export function resolveActiveStage(
    toolCalls: readonly V2ToolCall[],
    backendStage?: string | null,
    hasStreamedContent = false,
): LiveNarrativeStage {
    for (let i = toolCalls.length - 1; i >= 0; i -= 1) {
        if (toolCalls[i].status === 'running') {
            return classifyToolStage(toolCalls[i].name);
        }
    }
    if (toolCalls.length > 0) {
        if (hasStreamedContent) return 'draftingReply';
        for (let i = toolCalls.length - 1; i >= 0; i -= 1) {
            const stage = classifyToolStage(toolCalls[i].name);
            if (stage !== 'analyzing' && stage !== 'working') {
                return stage;
            }
        }
        return classifyToolStage(toolCalls[toolCalls.length - 1].name);
    }
    if (hasStreamedContent) return 'draftingReply';
    const explicit = normalizeBackendStage(backendStage);
    if (explicit) return explicit;
    return 'working';
}

/**
 * Returns the tool call whose target chip should anchor the live summary row:
 * the latest running tool call, or during inter-tool gaps the most recent tool call.
 */
export function resolveAnchorToolCall(toolCalls: readonly V2ToolCall[]): V2ToolCall | null {
    for (let i = toolCalls.length - 1; i >= 0; i -= 1) {
        if (toolCalls[i].status === 'running') {
            return toolCalls[i];
        }
    }
    if (toolCalls.length === 0) return null;
    for (let i = toolCalls.length - 1; i >= 0; i -= 1) {
        const stage = classifyToolStage(toolCalls[i].name);
        if (stage !== 'analyzing' && stage !== 'working') {
            return toolCalls[i];
        }
    }
    return toolCalls[toolCalls.length - 1];
}

export function groupToolCallsByStage(toolCalls: readonly V2ToolCall[]): ToolCallStageGroup[] {
    const groups: ToolCallStageGroup[] = [];
    for (const tc of toolCalls) {
        const stage = classifyToolStage(tc.name);
        const last = groups[groups.length - 1];
        if (last && last.stage === stage) {
            last.calls.push(tc);
            if (tc.status === 'completed') last.completedCount += 1;
            else if (tc.status === 'failed') last.failedCount += 1;
            else if (tc.status === 'running') last.runningCount += 1;
        } else {
            groups.push({
                id: `${stage}-${groups.length}-${tc.callId}`,
                stage,
                calls: [tc],
                completedCount: tc.status === 'completed' ? 1 : 0,
                failedCount: tc.status === 'failed' ? 1 : 0,
                runningCount: tc.status === 'running' ? 1 : 0,
            });
        }
    }
    return groups;
}

/**
 * Summarizes stage counts in encounter order. When `maxItems` truncates the list,
 * `'compacting'` is always preserved so context compaction is never hidden.
 */
export function summarizeStageCounts(
    toolCalls: readonly V2ToolCall[],
    maxItems = 3,
): StageCountSummary[] {
    const counts = new Map<ExecutionStageKind, number>();
    for (const tc of toolCalls) {
        const stage = classifyToolStage(tc.name);
        counts.set(stage, (counts.get(stage) ?? 0) + 1);
    }
    const all = [...counts.entries()].map(([stage, count]) => ({ stage, count }));
    if (!Number.isFinite(maxItems) || maxItems <= 0 || all.length <= maxItems) {
        return all;
    }
    const head = all.slice(0, maxItems);
    const compactingEntry = all.find(item => item.stage === 'compacting');
    if (compactingEntry && !head.some(item => item.stage === 'compacting')) {
        return [...all.slice(0, Math.max(0, maxItems - 1)), compactingEntry];
    }
    return head;
}

export function formatElapsedDuration(durationMs: number): string {
    if (!Number.isFinite(durationMs) || durationMs <= 0) return '';
    const totalSeconds = Math.max(1, Math.round(durationMs / 1000));
    if (totalSeconds < 60) return `${totalSeconds}s`;
    const minutes = Math.floor(totalSeconds / 60);
    const seconds = totalSeconds % 60;
    if (minutes < 60) {
        return seconds > 0 ? `${minutes}m ${seconds}s` : `${minutes}m`;
    }
    const hours = Math.floor(minutes / 60);
    const remMinutes = minutes % 60;
    return remMinutes > 0 ? `${hours}h ${remMinutes}m` : `${hours}h`;
}

export function computeExecutionElapsedMs(
    toolCalls: readonly V2ToolCall[],
    startedAtMs?: number | null,
    updatedAtMs?: number | null,
    nowMs = Date.now(),
    isLive = false,
): number {
    let earliest = typeof startedAtMs === 'number' && startedAtMs > 0 ? startedAtMs : Infinity;
    let latest = typeof updatedAtMs === 'number' && updatedAtMs > 0 ? updatedAtMs : 0;

    for (const tc of toolCalls) {
        if (typeof tc.startedAtMs === 'number' && tc.startedAtMs > 0 && tc.startedAtMs < earliest) {
            earliest = tc.startedAtMs;
        }
        if (typeof tc.finishedAtMs === 'number' && tc.finishedAtMs > latest) {
            latest = tc.finishedAtMs;
        }
    }

    if (!Number.isFinite(earliest)) return 0;
    const end = isLive ? Math.max(nowMs, latest) : latest;
    if (end <= earliest) return 0;
    return end - earliest;
}
