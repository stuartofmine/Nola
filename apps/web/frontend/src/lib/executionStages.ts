import { backendStages, toolStages } from './corePresentationPolicy';
import type { V2ToolCall } from './v2Chat';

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
    // The Core projection already classifies command arguments. Older hosts still have a tool name.
    return (tc.stage && lookupTool(tc.stage, false)) || classifyToolStage(tc.name);
}

/** The command string is separate from the tool's other arguments (cwd, timeout, etc.). */
export function toolCommand(tc?: V2ToolCall): string {
    if (!tc?.arguments || typeof tc.arguments !== 'object') return '';
    const args = tc.arguments as Record<string, unknown>;
    const value = args.command ?? args.cmd;
    return typeof value === 'string' && value.trim() ? value : '';
}

export function normalizeBackendStage(stage: string | null | undefined): ExecutionStageKind | null {
    return typeof stage === 'string' ? lookupBackend(stage, false) : null;
}

const durationUnits = new Map<string, Intl.NumberFormat>();

export function formatElapsedDuration(durationMs: number, locale: string): string {
    if (!Number.isFinite(durationMs) || durationMs < 1000) return '';
    const duration = (amount: number, unit: 'hour' | 'minute' | 'second') => {
        const key = locale + '-' + unit;
        let formatter = durationUnits.get(key);
        if (!formatter) {
            formatter = new Intl.NumberFormat(locale, { style: 'unit', unit, unitDisplay: 'narrow' });
            durationUnits.set(key, formatter);
        }
        return formatter.format(amount);
    };
    const total = Math.round(durationMs / 1000);
    if (total < 60) return duration(total, 'second');
    const minutes = Math.floor(total / 60);
    if (minutes < 60) return [duration(minutes, 'minute'), total % 60 ? duration(total % 60, 'second') : ''].join(' ').trim();
    return [duration(Math.floor(minutes / 60), 'hour'), minutes % 60 ? duration(minutes % 60, 'minute') : ''].join(' ').trim();
}

// Use only settled tool timings. The assistant continues writing after the tools finish.
export function computeExecutionElapsedMs(toolCalls: readonly V2ToolCall[]): number {
    let earliest = Infinity, latest = 0;
    for (const tc of toolCalls) {
        if (!tc.startedAtMs || !tc.finishedAtMs || tc.finishedAtMs < tc.startedAtMs) continue;
        earliest = Math.min(earliest, tc.startedAtMs);
        latest = Math.max(latest, tc.finishedAtMs);
    }
    return Math.max(0, latest - earliest);
}
