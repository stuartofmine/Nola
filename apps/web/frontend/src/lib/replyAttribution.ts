export type ReplyAttributionKind =
    | 'nola'
    | 'expert'
    | 'external_agent'
    | 'expert_via_external';

export interface ReplyAttribution {
    kind: ReplyAttributionKind;
    expert_id?: string | null;
    expert_name?: string | null;
    backend_id?: string | null;
    backend_name?: string | null;
    model_id?: string | null;
}

export interface ReplyAttributionInput {
    reply_attribution?: ReplyAttribution | Record<string, unknown> | null;
    replyAttribution?: ReplyAttribution | Record<string, unknown> | null;
    expertId?: string | null;
    expert_id?: string | null;
    expertName?: string | null;
    expert_name?: string | null;
    executionBackend?: string | null;
    execution_backend?: string | null;
    backendId?: string | null;
    backend_id?: string | null;
    backendName?: string | null;
    backend_name?: string | null;
    modelId?: string | null;
    model_id?: string | null;
    model?: string | null;
}

const KNOWN_BACKEND_DISPLAY_NAMES: Record<string, string> = {
    codex: 'Codex',
    antigravity: 'Antigravity',
    agy: 'Antigravity',
    claude_code: 'Claude Code',
    'claude-code': 'Claude Code',
    claude: 'Claude Code',
    opencode: 'OpenCode',
    open_code: 'OpenCode',
    'open-code': 'OpenCode',
};

const VALID_KINDS = new Set<ReplyAttributionKind>([
    'nola',
    'expert',
    'external_agent',
    'expert_via_external',
]);

function nonEmptyString(value: unknown): string | null {
    if (typeof value !== 'string') return null;
    const trimmed = value.trim();
    return trimmed ? trimmed : null;
}

function isExternalBackendId(value: string | null | undefined): boolean {
    if (!value) return false;
    const normalized = value.trim().toLowerCase();
    return Boolean(normalized && normalized !== 'nola' && normalized !== 'nola-v2');
}

export function formatBackendDisplayName(
    backendId?: string | null,
    explicitName?: string | null,
): string | null {
    const trimmedName = nonEmptyString(explicitName);
    if (trimmedName) {
        const lowerName = trimmedName.toLowerCase();
        if (lowerName in KNOWN_BACKEND_DISPLAY_NAMES) {
            return KNOWN_BACKEND_DISPLAY_NAMES[lowerName];
        }
        return trimmedName;
    }
    const trimmedId = nonEmptyString(backendId);
    if (!trimmedId) return null;
    const lowerId = trimmedId.toLowerCase();
    return KNOWN_BACKEND_DISPLAY_NAMES[lowerId] ?? trimmedId;
}

export function parseReplyAttribution(raw: unknown): ReplyAttribution | undefined {
    if (!raw || typeof raw !== 'object') return undefined;
    const obj = raw as Record<string, unknown>;
    const rawKind = nonEmptyString(obj.kind);
    if (!rawKind || !VALID_KINDS.has(rawKind as ReplyAttributionKind)) {
        return undefined;
    }
    const kind = rawKind as ReplyAttributionKind;
    const expert_id = nonEmptyString(obj.expert_id ?? obj.expertId);
    const expert_name = nonEmptyString(obj.expert_name ?? obj.expertName);
    const backend_id = nonEmptyString(obj.backend_id ?? obj.backendId);
    const backend_name = formatBackendDisplayName(
        backend_id,
        nonEmptyString(obj.backend_name ?? obj.backendName),
    );
    const model_id = nonEmptyString(obj.model_id ?? obj.modelId);
    return {
        kind,
        expert_id,
        expert_name,
        backend_id,
        backend_name,
        model_id,
    };
}

export function resolveReplyAttribution(
    msg: ReplyAttributionInput | null | undefined,
): ReplyAttribution {
    if (!msg) {
        return {
            kind: 'nola',
            expert_id: null,
            expert_name: null,
            backend_id: null,
            backend_name: null,
            model_id: null,
        };
    }

    const legacyExpertId = nonEmptyString(msg.expertId ?? msg.expert_id);
    const legacyExpertName = nonEmptyString(msg.expertName ?? msg.expert_name);
    const legacyBackendId = nonEmptyString(
        msg.executionBackend ?? msg.execution_backend ?? msg.backendId ?? msg.backend_id,
    );
    const legacyBackendName = nonEmptyString(msg.backendName ?? msg.backend_name);
    const legacyModelId = nonEmptyString(msg.modelId ?? msg.model_id ?? msg.model);

    const parsed = parseReplyAttribution(msg.reply_attribution ?? msg.replyAttribution);
    if (parsed) {
        const backendId = parsed.backend_id ?? (parsed.kind === 'external_agent' || parsed.kind === 'expert_via_external' ? legacyBackendId : null);
        const backendName =
            parsed.backend_name ??
            (parsed.kind === 'external_agent' || parsed.kind === 'expert_via_external'
                ? formatBackendDisplayName(backendId, legacyBackendName)
                : null);
        const expertId =
            parsed.expert_id ??
            (parsed.kind === 'expert' || parsed.kind === 'expert_via_external' ? legacyExpertId : null);
        const expertName =
            parsed.expert_name ??
            (parsed.kind === 'expert' || parsed.kind === 'expert_via_external' ? legacyExpertName : null);
        return {
            kind: parsed.kind,
            expert_id: expertId,
            expert_name: expertName,
            backend_id: backendId,
            backend_name: backendName,
            model_id: parsed.model_id ?? legacyModelId,
        };
    }

    const hasExternal = isExternalBackendId(legacyBackendId);
    const resolvedBackendName = hasExternal
        ? formatBackendDisplayName(legacyBackendId, legacyBackendName)
        : null;

    if (legacyExpertName && hasExternal) {
        return {
            kind: 'expert_via_external',
            expert_id: legacyExpertId,
            expert_name: legacyExpertName,
            backend_id: legacyBackendId,
            backend_name: resolvedBackendName,
            model_id: legacyModelId,
        };
    }
    if (legacyExpertName) {
        return {
            kind: 'expert',
            expert_id: legacyExpertId,
            expert_name: legacyExpertName,
            backend_id: null,
            backend_name: null,
            model_id: legacyModelId,
        };
    }
    if (hasExternal) {
        return {
            kind: 'external_agent',
            expert_id: null,
            expert_name: null,
            backend_id: legacyBackendId,
            backend_name: resolvedBackendName,
            model_id: legacyModelId,
        };
    }
    return {
        kind: 'nola',
        expert_id: null,
        expert_name: null,
        backend_id: null,
        backend_name: null,
        model_id: legacyModelId,
    };
}
