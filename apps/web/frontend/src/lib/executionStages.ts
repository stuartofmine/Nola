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

/** Keep an exact command separate from explanatory prose and execution options.
 * Never choose one of two conflicting values for an approval or a copy action. */
export function commandPayload(input: unknown) {
    if (!input || typeof input !== 'object' || Array.isArray(input)) return;
    let fields = input as Record<string, unknown>;
    if ('protocol_version' in fields) {
        if (fields.protocol_version !== 1 || Object.keys(fields).length !== 2 ||
            !fields.value || typeof fields.value !== 'object' || Array.isArray(fields.value)) return;
        fields = fields.value as Record<string, unknown>;
    }
    if (fields.sensitive === true || ('command' in fields) === ('cmd' in fields)) return;
    const command = fields.command ?? fields.cmd;
    if (typeof command !== 'string' || !command.trim()) return;
    return { command, fields };
}

export function toolCommand(tc?: V2ToolCall): string {
    return commandPayload(tc?.arguments)?.command ?? '';
}

export function commandNote(fields: Record<string, unknown>): string {
    const text = fields.description;
    return typeof text === 'string' && text.length <= 1024 && new TextEncoder().encode(text).length <= 1024 ? text : '';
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
