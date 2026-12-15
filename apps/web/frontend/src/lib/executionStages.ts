import type { V2ToolCall } from './v2Chat';
import { t, type Locale } from './i18n';

export type ExecutionStageKind =
    | 'reading'
    | 'searching'
    | 'editing'
    | 'git'
    | 'building'
    | 'testing'
    | 'inspectingDevice'
    | 'desktop'
    | 'command'
    | 'web'
    | 'memory'
    | 'savingMemory'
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
    if (normalized === 'computer' || normalized.startsWith('computer_')) {
        return 'desktop';
    }
    if (
        WEB_EXACT.has(normalized) ||
        normalized.startsWith('browser_') ||
        normalized.startsWith('cdp_') ||
        normalized.startsWith('web_')
    ) {
        return 'web';
    }
    if (normalized === 'memory_save' || normalized === 'save_memory') return 'savingMemory';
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

export function classifyToolCallStage(tc: V2ToolCall): ExecutionStageKind {
    const base = classifyToolStage(tc.name);
    if (base !== 'command') return base;
    const args = (tc.arguments && typeof tc.arguments === 'object' ? tc.arguments : {}) as Record<string, unknown>;
    const cmd = typeof args.command === 'string' ? args.command.toLowerCase() : '';
    if (!cmd) return base;
    if (cmd.includes('adb ') || cmd.includes('/adb') || cmd.includes('uiautomator') || cmd.includes('screencap') || cmd.includes('simctl ')) {
        return 'inspectingDevice';
    }
    if (
        cmd.includes('cargo test') ||
        cmd.includes('xcodebuild test') ||
        cmd.includes('node --test') ||
        cmd.includes('pytest') ||
        cmd.includes('vitest') ||
        cmd.includes('jest') ||
        (cmd.includes('gradlew ') && cmd.includes('test')) ||
        cmd.includes('npm test')
    ) {
        return 'testing';
    }
    if (
        cmd.includes('gradlew ') ||
        cmd.includes('xcodebuild ') ||
        cmd.includes('cargo build') ||
        cmd.includes('cargo check') ||
        cmd.includes('vite build') ||
        cmd.includes('npm run build')
    ) {
        return 'building';
    }
    return base;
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
            return 'command';
        case 'building':
        case 'build':
            return 'building';
        case 'testing':
        case 'test':
            return 'testing';
        case 'inspecting_device':
        case 'device':
            return 'inspectingDevice';
        case 'controlling_desktop':
        case 'desktop':
        case 'computer':
            return 'desktop';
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
            return classifyToolCallStage(toolCalls[i]);
        }
    }
    if (toolCalls.length > 0) {
        if (hasStreamedContent) return 'draftingReply';
        for (let i = toolCalls.length - 1; i >= 0; i -= 1) {
            const stage = classifyToolCallStage(toolCalls[i]);
            if (stage !== 'analyzing' && stage !== 'working') {
                return stage;
            }
        }
        return classifyToolCallStage(toolCalls[toolCalls.length - 1]);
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
        const stage = classifyToolCallStage(tc);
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
        const stage = classifyToolCallStage(tc);
        // Waiting for or polling a delegated task does not create another task.
        if (stage === 'delegating' && tc.name === 'task_control') continue;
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

function clipText(raw: string, maxChars: number): string {
    const collapsed = raw.replace(/\s+/g, ' ').trim();
    if (collapsed.length <= maxChars) return collapsed;
    return `${collapsed.slice(0, Math.max(1, maxChars - 1))}…`;
}

function basenameOf(raw: string): string {
    const cleaned = raw.replace(/[\\/]+$/, '');
    const parts = cleaned.split(/[\\/]/);
    const last = parts[parts.length - 1]?.trim();
    return last || clipText(raw, 40);
}

function summarizeShellCommand(raw: string, loc: Locale): string {
    const v = (key: string) => t(loc, `customTools.${key}`);
    let best = raw.trim();
    for (const seg of raw.split(/[;\n]/)) {
        const s = seg.trim();
        if (
            !s ||
            s.startsWith('#') ||
            s.startsWith('set ') ||
            s.startsWith('export ') ||
            s.startsWith('cd ') ||
            s.includes('(){') ||
            s.startsWith('for ')
        ) {
            continue;
        }
        if (/^[A-Za-z_][A-Za-z0-9_]*=/.test(s)) continue;
        best = s;
        break;
    }
    let cleaned = best.trim();
    while (cleaned.includes('&&')) {
        const idx = cleaned.indexOf('&&');
        const left = cleaned.slice(0, idx).trim();
        if (left.startsWith('cd ') || left.startsWith('set ') || left.startsWith('export ')) {
            cleaned = cleaned.slice(idx + 2).trim();
        } else {
            break;
        }
    }
    const tokens = cleaned.split(/\s+/).filter(Boolean);
    if (tokens.length > 0) {
        const bin = basenameOf(tokens[0]);
        if (bin === 'gradlew') {
            const task = tokens.slice(1).find(tok => !tok.startsWith('-'));
            return task ? `Gradle ${clipText(task, 36)}` : v('actionGradleBuild');
        }
        if (bin === 'xcodebuild') {
            const action = tokens.slice(1).find(tok => !tok.startsWith('-'));
            return action ? `Xcode ${clipText(action, 32)}` : v('actionXcodeBuild');
        }
        if (bin === 'cargo') {
            return `Cargo ${clipText(tokens[1] ?? 'build', 32)}`;
        }
        if (bin === 'adb') {
            const rest = tokens
                .slice(1)
                .filter((tok, idx, arr) => tok !== '-s' && arr[idx - 1] !== '-s' && !tok.startsWith('emulator-'))
                .slice(0, 3)
                .join(' ');
            return rest ? `ADB ${clipText(rest, 36)}` : v('actionAdbCommand');
        }
        if (bin === 'git') {
            return `Git ${clipText(tokens[1] ?? 'status', 32)}`;
        }
    }
    return `Run ${clipText(cleaned, 48)}`;
}

/**
 * Derive a concrete, human-readable action title for a tool call from its
 * structured name and arguments so streaming headings reflect the exact step.
 */
export function formatConcreteToolTitle(tc: V2ToolCall | null | undefined, loc: Locale = 'en'): string {
    if (!tc) return '';
    const v = (key: string) => t(loc, `customTools.${key}`);
    const args = (tc.arguments && typeof tc.arguments === 'object' ? tc.arguments : {}) as Record<string, unknown>;
    const str = (key: string): string => (typeof args[key] === 'string' ? (args[key] as string).trim() : '');
    const explicitDesc = str('description');
    if (explicitDesc && explicitDesc.length <= 60) {
        return clipText(explicitDesc, 52);
    }
    const rawName = (tc.name || '').trim().toLowerCase();
    const name = rawName.includes(':') ? rawName.slice(rawName.lastIndexOf(':') + 1) : rawName;
    switch (name) {
        case 'read_file': {
            const p = str('path') || str('file_path');
            return p ? `${v('actionRead')} ${basenameOf(p)}` : '';
        }
        case 'write_file': {
            const p = str('path') || str('file_path');
            return p ? `${v('actionWrite')} ${basenameOf(p)}` : '';
        }
        case 'edit_file':
        case 'multi_edit_file': {
            const p = str('path') || str('file_path');
            return p ? `${v('actionEdit')} ${basenameOf(p)}` : '';
        }
        case 'delete_file': {
            const p = str('path') || str('file_path');
            return p ? `${v('actionDelete')} ${basenameOf(p)}` : '';
        }
        case 'bash':
        case 'shell':
        case 'run_command': {
            const cmd = str('command');
            if (!cmd) return '';
            const summarized = summarizeShellCommand(cmd, loc);
            return summarized.startsWith('Run ') ? `${v('actionRun')} ${summarized.slice(4)}` : summarized;
        }
        case 'bash_control': {
            const action = str('action') || 'status';
            if (action === 'wait_any' || action === 'wait') return v('actionWaitJobs');
            if (action === 'send_input') return v('actionSendInput');
            if (action === 'kill' || action === 'cancel') return v('actionStopJob');
            return v('actionCheckJob');
        }
        case 'computer': {
            const action = str('action') || 'action';
            if (action === 'open_item') {
                const target = str('target');
                return target ? `${v('actionOpen')} ${basenameOf(target)}` : v('actionOpen');
            }
            if (action === 'activate_app' || action === 'launch_app') {
                const app = str('app') || str('target');
                return app ? `${v('actionOpen')} ${clipText(app, 32)}` : v('actionOpen');
            }
            if (action === 'click_text') {
                const text = str('text');
                return text ? `${v('actionClick')} "${clipText(text, 28)}"` : v('actionClick');
            }
            if (action === 'find_text') {
                const text = str('text');
                return text ? `${v('actionFind')} "${clipText(text, 28)}"` : v('actionFind');
            }
            if (action === 'click' || action === 'double_click' || action === 'right_click') {
                const x = typeof args.x === 'number' ? Math.round(args.x) : null;
                const y = typeof args.y === 'number' ? Math.round(args.y) : null;
                return x !== null && y !== null ? `${v('actionClick')} (${x}, ${y})` : v('actionClick');
            }
            if (action === 'type_text' || action === 'paste_text') {
                const text = str('text');
                return text ? `${v('actionType')} "${clipText(text, 24)}"` : v('actionType');
            }
            if (action === 'press_key' || action === 'hotkey') {
                const key = str('key') || str('keys');
                return key ? `${v('actionPress')} ${clipText(key, 24)}` : v('actionPress');
            }
            if (action === 'screenshot') return v('actionCaptureScreen');
            if (action === 'scroll') return v('actionScrollScreen');
            return '';
        }
        case 'git': {
            const sub = str('subcommand') || str('action') || str('command');
            return sub ? `Git ${clipText(sub, 36)}` : '';
        }
        case 'web_search': {
            const q = str('query');
            return q ? `${v('actionSearch')} "${clipText(q, 42)}"` : '';
        }
        case 'web_fetch': {
            const u = str('url');
            return u ? `${v('actionFetch')} ${clipText(u.replace(/^https?:\/\//, ''), 42)}` : '';
        }
        case 'tool_search': {
            const q = str('query');
            return q ? `${v('actionFindTools')}: ${clipText(q, 36)}` : '';
        }
        case 'grep': {
            const pat = str('pattern');
            return pat ? `${v('actionSearch')} "${clipText(pat, 40)}"` : '';
        }
        case 'glob': {
            const pat = str('pattern');
            return pat ? `${v('actionFind')} ${clipText(pat, 40)}` : '';
        }
        case 'list_dir': {
            const p = str('path');
            return p ? `${v('actionList')} ${basenameOf(p)}` : v('actionListWorkspace');
        }
        default:
            return '';
    }
}
