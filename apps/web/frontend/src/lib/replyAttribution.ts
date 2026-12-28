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
    antigravity: 'Antigravity CLI',
    agy: 'Antigravity CLI',
    claude_code: 'Claude Code',
    'claude-code': 'Claude Code',
    claude: 'Claude Code',
    opencode: 'OpenCode',
    open_code: 'OpenCode',
    'open-code': 'OpenCode',
    dsh: 'DeepSeek Harness',
    deepseek_harness: 'DeepSeek Harness',
    'deepseek-harness': 'DeepSeek Harness',
    cursor_agent: 'Cursor Agent',
    'cursor-agent': 'Cursor Agent',
    cursor: 'Cursor Agent',
    kimi_code: 'Kimi Code',
    'kimi-code': 'Kimi Code',
    kimi: 'Kimi Code',
    qwen_code: 'Qwen Code',
    'qwen-code': 'Qwen Code',
    qwen: 'Qwen Code',
    copilot_cli: 'GitHub Copilot CLI',
    'copilot-cli': 'GitHub Copilot CLI',
    copilot: 'GitHub Copilot CLI',
    goose: 'Goose',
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
    const parsed = parseReplyAttribution(msg?.reply_attribution ?? msg?.replyAttribution);
    const expertName = nonEmptyString(msg?.expertName ?? msg?.expert_name);
    const backend = nonEmptyString(
        msg?.executionBackend ?? msg?.execution_backend ?? msg?.backendId ?? msg?.backend_id,
    );
    // Optimistic messages can arrive before the host supplies attribution.
    const external = parsed
        ? parsed.kind === 'external_agent' || parsed.kind === 'expert_via_external'
        : isExternalBackendId(backend);
    const expert = parsed
        ? parsed.kind === 'expert' || parsed.kind === 'expert_via_external'
        : Boolean(expertName);
    const backendId = parsed?.backend_id ?? (external ? backend : null);
    const kind = parsed?.kind ?? (expert
        ? external ? 'expert_via_external' : 'expert'
        : external ? 'external_agent' : 'nola');

    return {
        kind,
        expert_id: parsed?.expert_id ?? (expert ? nonEmptyString(msg?.expertId ?? msg?.expert_id) : null),
        expert_name: parsed?.expert_name ?? (expert ? expertName : null),
        backend_id: backendId,
        backend_name: parsed?.backend_name ?? (external
            ? formatBackendDisplayName(backendId, msg?.backendName ?? msg?.backend_name)
            : null),
        model_id: parsed?.model_id ?? nonEmptyString(msg?.modelId ?? msg?.model_id ?? msg?.model),
    };
}
