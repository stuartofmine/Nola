import { backendStages, toolStages } from './corePresentationPolicy';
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
    | 'skill'
    | 'savingMemory'
    | 'delegating'
    | 'compacting'
    | 'analyzing'
    | 'working';

export type LiveNarrativeStage = ExecutionStageKind | 'draftingReply';

export type CompletedStageBucket =
    | 'inspecting'
    | 'searching'
    | 'editing'
    | 'running'
    | 'testing'
    | 'browsing'
    | 'delegating'
    | 'planning'
    | 'compacting'
    | 'other';

export interface ToolCallStageGroup {
    id: string;
    stage: ExecutionStageKind;
    calls: V2ToolCall[];
    completedCount: number;
    failedCount: number;
    runningCount: number;
}

function stageIndex(rows: readonly string[]) {
    const index = new Map<string, number>();
    const stages = rows.map((row, rank) => {
        for (const alias of row.toLowerCase().split(' ')) index.set(alias, rank);
        const name = row.split(' ', 1)[0];
        return name === 'toolLookup' ? 'searching' : name as ExecutionStageKind;
    });
    return (raw: string, useSegments: boolean): ExecutionStageKind | null => {
        const parts = raw.trim().toLowerCase().split(/[_.:/\s-]+/);
        let rank = index.get(parts.join('_'));
        if (rank === undefined && useSegments) {
            const suffix = parts.length > 2 ? index.get(parts.slice(-2).join('_')) : undefined;
            if (suffix !== undefined) return stages[suffix];
            for (const part of parts) {
                const candidate = index.get(part);
                if (candidate !== undefined && (rank === undefined || candidate < rank)) rank = candidate;
            }
        }
        return rank === undefined ? null : stages[rank];
    };
}

const lookupTool = stageIndex(toolStages);
const lookupBackend = stageIndex(backendStages);

export function classifyToolStage(toolName: string): ExecutionStageKind {
    return lookupTool(toolName || '', true) ?? 'working';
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
    return typeof stage === 'string' ? lookupBackend(stage, false) : null;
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
    isThinking = false,
): LiveNarrativeStage {
    for (let i = toolCalls.length - 1; i >= 0; i -= 1) {
        if (toolCalls[i].status === 'running') {
            return classifyToolCallStage(toolCalls[i]);
        }
    }
    if (toolCalls.length > 0) {
        if (hasStreamedContent && !isThinking) return 'draftingReply';
        for (let i = toolCalls.length - 1; i >= 0; i -= 1) {
            const stage = classifyToolCallStage(toolCalls[i]);
            if (stage !== 'analyzing' && stage !== 'working') {
                return stage;
            }
        }
        return classifyToolCallStage(toolCalls[toolCalls.length - 1]);
    }
    if (hasStreamedContent && !isThinking) return 'draftingReply';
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
        case 'skill_load':
            return clipText(str('name'), 52);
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

function classifyCompletedBucket(tc: V2ToolCall): CompletedStageBucket {
    const stage = classifyToolCallStage(tc);
    switch (stage) {
        case 'reading':
        case 'inspectingDevice':
            return 'inspecting';
        case 'searching':
        case 'memory':
            return 'searching';
        case 'editing':
        case 'savingMemory':
            return 'editing';
        case 'command':
        case 'building':
        case 'git':
        case 'desktop':
            return 'running';
        case 'testing':
            return 'testing';
        case 'web':
            return 'browsing';
        case 'delegating':
            return 'delegating';
        case 'analyzing':
            return 'planning';
        case 'compacting':
            return 'compacting';
        case 'skill':
        case 'working':
        default:
            return 'other';
    }
}

export function formatCompletedStageSummary(
    toolCalls: readonly V2ToolCall[],
    tFn: (key: string, params?: Record<string, string | number>) => string,
): string {
    if (!toolCalls.length) return '';
    const order: CompletedStageBucket[] = [];
    const counts = new Map<CompletedStageBucket, number>();
    for (const tc of toolCalls) {
        const bucket = classifyCompletedBucket(tc);
        const prev = counts.get(bucket);
        if (prev === undefined) {
            order.push(bucket);
            counts.set(bucket, 1);
        } else {
            counts.set(bucket, prev + 1);
        }
    }
    const selected = order.slice(0, 3);
    if (counts.has('compacting') && !selected.includes('compacting')) {
        selected.push('compacting');
    }
    const fragments: string[] = [];
    for (const bucket of selected) {
        const count = counts.get(bucket) ?? 0;
        if (count <= 0) continue;
        const fragment = bucket === 'compacting'
            ? tFn('chatPage.execStageDone_compacting')
            : tFn(`chatPage.execStageDone_${bucket}`, { count });
        if (fragment) fragments.push(fragment);
    }
    if (fragments.length > 0) {
        return fragments.join(' · ');
    }
    return tFn('chatPage.execStageDone_other', { count: toolCalls.length });
}
