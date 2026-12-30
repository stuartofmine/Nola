// SPDX-License-Identifier: AGPL-3.0-only
import { api, type ApiError } from './api.ts';

export const DATA_TRUST_TIERS = ['local_trusted', 'controlled_cloud', 'strict_isolated'] as const;
export type DataTrustTier = typeof DATA_TRUST_TIERS[number];

export const PII_REDACTION_MODES = ['auto', 'always', 'never'] as const;
export type PiiRedactionMode = typeof PII_REDACTION_MODES[number];

export const PERMISSION_PROFILE_MODES = ['cautious', 'workspace_auto', 'allow_all'] as const;
export type PermissionProfileMode = typeof PERMISSION_PROFILE_MODES[number];

export const TOOL_DOMAINS = [
    'files',
    'shell',
    'network',
    'mcp',
    'browser_desktop',
    'external_agents',
] as const;
export type ToolDomain = typeof TOOL_DOMAINS[number];

const TOOL_DOMAIN_DECISIONS = ['allow', 'ask', 'deny'] as const;
export type ToolDomainDecision = typeof TOOL_DOMAIN_DECISIONS[number];

export const CONVERSATION_CAPABILITY_GROUPS = [
    'web',
    'memory',
    'files',
    'clipboard',
    'location',
    'calendar',
] as const;
export type ConversationCapabilityGroup = typeof CONVERSATION_CAPABILITY_GROUPS[number];

export type ToolDomainPolicy = Record<ToolDomain, ToolDomainDecision>;

export interface SavedPermissionRule {
    id: string;
    action: string;
    tool_pattern: string;
    enabled: boolean;
    source?: string;
    created_at_ms?: number;
    /** What the rule covers. Core reads it from the pattern. */
    covers: { subject: string; prefix: boolean; outsideSandbox: boolean; workspace: string; oneChat: boolean; automation: string; toolDomain: string };
}

export interface ConnectionTrustEntry {
    id: string;
    name: string;
    trust_tier: DataTrustTier;
}

export interface DataSourceDisclosureEntry {
    id: string;
    name: string;
    kind?: string;
    allow_cloud_context: boolean;
}

export interface SecurityPolicySnapshot {
    schema_version: number;
    connections: ConnectionTrustEntry[];
    pii_redaction_mode: PiiRedactionMode;
    auto_recall_memory: boolean;
    memory_host_allowed: boolean;
    data_sources: DataSourceDisclosureEntry[];
    permission_profile: PermissionProfileMode;
    tool_domains: ToolDomainPolicy;
    tool_choices: Record<ToolDomain, readonly ToolDomainDecision[]>;
    enable_local_dev_tools: boolean;
    default_workspace_dir: string;
    is_scratch_workspace: boolean;
    allowed_dirs: string[];
    permission_rules: SavedPermissionRule[];
    bash_prefixes: string[];
}

export interface SecurityPolicyPatch {
    connection_trust_tiers?: Record<string, DataTrustTier>;
    pii_redaction_mode?: PiiRedactionMode;
    auto_recall_memory?: boolean;
    auto_recall_memory_default?: boolean;
    data_source_privacy?: Record<string, 'allow-cloud-context' | 'local-only'>;
    permission_profile?: PermissionProfileMode;
    default_permission_profile?: PermissionProfileMode;
    domain_policies?: Partial<ToolDomainPolicy>;
    enable_local_dev_tools?: boolean;
    default_workspace_dir?: string;
    shared_root_dirs_add?: string[];
    shared_root_dirs_remove?: string[];
    bash_prefixes_add?: string[];
    bash_prefixes_remove?: string[];
}

export interface ConversationAccessSnapshot {
    conversation_id: string;
    blocked: ConversationCapabilityGroup[];
    inherited_blocked?: ConversationCapabilityGroup[];
    blocked_tools: string[];
    blocked_context_kinds: string[];
    is_overridden: boolean;
}

export type ConversationAccessPatch =
    | { group: ConversationCapabilityGroup; allowed: boolean }
    | { blocked: ConversationCapabilityGroup[] }
    | { reset: true };

export interface TrustTierBadgeMeta {
    tier: DataTrustTier;
    tone: 'trusted' | 'controlled' | 'isolated';
    labelKey: string;
    descriptionKey: string;
}

export type SecurityApiFetcher = <T>(path: string, options?: RequestInit) => Promise<T>;

function asRecord(value: unknown): Record<string, unknown> {
    return value && typeof value === 'object' && !Array.isArray(value)
        ? (value as Record<string, unknown>)
        : {};
}

function normalizeCapabilityGroup(value: unknown): ConversationCapabilityGroup | null {
    if (typeof value !== 'string') return null;
    const clean = value.trim().toLowerCase();
    return (CONVERSATION_CAPABILITY_GROUPS as readonly string[]).includes(clean)
        ? (clean as ConversationCapabilityGroup)
        : null;
}

export function trustTierBadgeMeta(tier: DataTrustTier): TrustTierBadgeMeta {
    switch (tier) {
        case 'local_trusted':
            return {
                tier,
                tone: 'trusted',
                labelKey: 'securityPolicy.trustTier.local_trusted',
                descriptionKey: 'securityPolicy.trustTierDesc.local_trusted',
            };
        case 'strict_isolated':
            return {
                tier,
                tone: 'isolated',
                labelKey: 'securityPolicy.trustTier.strict_isolated',
                descriptionKey: 'securityPolicy.trustTierDesc.strict_isolated',
            };
        case 'controlled_cloud':
        default:
            return {
                tier: 'controlled_cloud',
                tone: 'controlled',
                labelKey: 'securityPolicy.trustTier.controlled_cloud',
                descriptionKey: 'securityPolicy.trustTierDesc.controlled_cloud',
            };
    }
}

// Core resolves defaults and overrides. Never infer grants or invent rule IDs in the UI.
function policyValue<T extends string>(value: unknown, choices: readonly T[]): T {
    if (!choices.includes(value as T)) throw new Error();
    return value as T;
}

function policyString(value: unknown): string {
    if (typeof value !== 'string') throw new Error();
    return value;
}

function policyFlag(value: unknown): boolean {
    if (typeof value !== 'boolean') throw new Error();
    return value;
}

function policyList(value: unknown): unknown[] {
    if (!Array.isArray(value)) throw new Error();
    return value;
}

function parseSecurityPolicySnapshot(raw: unknown): SecurityPolicySnapshot {
    const root = asRecord(raw);
    if (root.schema_version !== 1) throw new Error();
    const boundary = asRecord(root.data_boundary);
    const tools = asRecord(root.tool_policy);
    const saved = asRecord(root.saved_rules);
    const domains = asRecord(tools.domain_policies);
    const choices = asRecord(tools.domain_choices);
    const roots = policyList(tools.shared_root_dirs);
    return {
        schema_version: root.schema_version,
        connections: policyList(boundary.connections).map(value => {
            const item = asRecord(value);
            return {
                id: policyString(item.id),
                name: policyString(item.display_name),
                trust_tier: policyValue(item.trust_tier, DATA_TRUST_TIERS),
            };
        }),
        data_sources: policyList(boundary.data_sources).map(value => {
            const item = asRecord(value);
            return {
                id: policyString(item.id),
                name: policyString(item.name),
                kind: policyString(item.kind),
                allow_cloud_context: item.privacy === 'allow-cloud-context',
            };
        }),
        pii_redaction_mode: policyValue(boundary.pii_redaction_mode, PII_REDACTION_MODES),
        auto_recall_memory: policyFlag(boundary.auto_recall_memory_default),
        memory_host_allowed: boundary.memory_host_allowed !== false,
        permission_profile: policyValue(tools.default_permission_profile, PERMISSION_PROFILE_MODES),
        tool_domains: Object.fromEntries(TOOL_DOMAINS.map(domain => [
            domain, policyValue(domains[domain], TOOL_DOMAIN_DECISIONS),
        ])) as ToolDomainPolicy,
        tool_choices: Object.fromEntries(TOOL_DOMAINS.map(domain => [
            domain, policyList(choices[domain]).map(choice => policyValue(choice, TOOL_DOMAIN_DECISIONS)),
        ])) as Record<ToolDomain, ToolDomainDecision[]>,
        enable_local_dev_tools: policyFlag(tools.enable_local_dev_tools),
        default_workspace_dir: policyString(tools.default_workspace_dir),
        is_scratch_workspace: tools.is_scratch_workspace === true,
        allowed_dirs: (roots.length ? roots : policyList(tools.allowed_dirs)).map(policyString),
        permission_rules: policyList(saved.permission_rules).map(value => {
            const rule = asRecord(value), covers = asRecord(rule.covers);
            return {
                id: policyString(rule.id),
                action: policyString(rule.action),
                tool_pattern: policyString(rule.tool_pattern),
                enabled: policyFlag(rule.enabled),
                source: typeof rule.source === 'string' ? rule.source : undefined,
                created_at_ms: typeof rule.created_at_ms === 'number' ? rule.created_at_ms : undefined,
                covers: {
                    subject: policyString(covers.subject ?? ''), prefix: covers.prefix === true, outsideSandbox: covers.outside_sandbox === true,
                    workspace: policyString(covers.workspace ?? ''), oneChat: covers.one_chat === true,
                    automation: policyString(covers.automation ?? ''), toolDomain: policyString(covers.tool_domain ?? ''),
                },
            };
        }),
        bash_prefixes: policyList(saved.bash_prefixes).map(policyString),
    };
}

function parseConversationAccessSnapshot(
    raw: unknown,
    fallbackConversationId = '',
): ConversationAccessSnapshot {
    const rec = asRecord(raw);
    const conversationId =
        typeof rec.conversation_id === 'string' && rec.conversation_id.trim()
            ? rec.conversation_id.trim()
            : fallbackConversationId;
    const rawBlocked = Array.isArray(rec.blocked)
        ? rec.blocked
        : Array.isArray(rec.blocked_groups)
          ? rec.blocked_groups
          : [];
    const seen = new Set<ConversationCapabilityGroup>();
    const blocked: ConversationCapabilityGroup[] = [];
    for (const item of rawBlocked) {
        const group = normalizeCapabilityGroup(item);
        if (group && !seen.has(group)) {
            seen.add(group);
            blocked.push(group);
        }
    }
    const blockedTools = Array.isArray(rec.blocked_tools)
        ? rec.blocked_tools.filter((v): v is string => typeof v === 'string')
        : [];
    const blockedContextKinds = Array.isArray(rec.blocked_context_kinds)
        ? rec.blocked_context_kinds.filter((v): v is string => typeof v === 'string')
        : [];
    const isOverridden =
        typeof rec.is_overridden === 'boolean' ? rec.is_overridden : blocked.length > 0;
    return {
        conversation_id: conversationId,
        blocked,
        inherited_blocked: Array.isArray(rec.inherited_blocked)
            ? blocked.filter(group => (rec.inherited_blocked as unknown[]).includes(group))
            : [],
        blocked_tools: blockedTools,
        blocked_context_kinds: blockedContextKinds,
        is_overridden: isOverridden,
    };
}

export function isConversationAccessOverridden(
    access: Pick<ConversationAccessSnapshot, 'blocked' | 'is_overridden'> | null | undefined,
): boolean {
    if (!access) return false;
    return access.is_overridden ?? access.blocked.length > 0;
}

export function isCapabilityAllowed(
    access: Pick<ConversationAccessSnapshot, 'blocked'> | null | undefined,
    group: ConversationCapabilityGroup,
): boolean {
    if (!access || !Array.isArray(access.blocked)) return true;
    return !access.blocked.includes(group);
}

export async function fetchSecurityPolicy(
    options: RequestInit = {},
    fetcher: SecurityApiFetcher = api,
): Promise<SecurityPolicySnapshot> {
    const raw = await fetcher<unknown>('/api/security/policy', {
        ...options,
        method: 'GET',
    });
    return parseSecurityPolicySnapshot(raw);
}

export async function patchSecurityPolicy(
    patch: SecurityPolicyPatch,
    options: RequestInit = {},
    fetcher: SecurityApiFetcher = api,
): Promise<SecurityPolicySnapshot> {
    const raw = await fetcher<unknown>('/api/security/policy', {
        ...options,
        method: 'PATCH',
        body: JSON.stringify(patch),
    });
    return parseSecurityPolicySnapshot(raw);
}

export async function revokeSecurityRule(
    id?: string,
    options: RequestInit = {},
    fetcher: SecurityApiFetcher = api,
): Promise<SecurityPolicySnapshot | null> {
    const trimmed = typeof id === 'string' ? id.trim() : '';
    const path = trimmed
        ? `/api/security/policy/rules/${encodeURIComponent(trimmed)}`
        : '/api/security/policy/rules';
    const raw = await fetcher<unknown>(path, {
        ...options,
        method: 'DELETE',
    });
    if (raw && typeof raw === 'object' && ('permission_rules' in raw || 'schema_version' in raw)) {
        return parseSecurityPolicySnapshot(raw);
    }
    return null;
}

export async function fetchConversationAccess(
    conversationId: string,
    options: RequestInit = {},
    fetcher: SecurityApiFetcher = api,
): Promise<ConversationAccessSnapshot> {
    const id = conversationId.trim();
    if (!id) throw new Error('conversationId is required');
    const raw = await fetcher<unknown>(
        `/api/chat/conversations/${encodeURIComponent(id)}/access`,
        {
            ...options,
            method: 'GET',
        },
    );
    return parseConversationAccessSnapshot(raw, id);
}

export async function patchConversationAccess(
    conversationId: string,
    patch: ConversationAccessPatch,
    options: RequestInit = {},
    fetcher: SecurityApiFetcher = api,
): Promise<ConversationAccessSnapshot> {
    const id = conversationId.trim();
    if (!id) throw new Error('conversationId is required');
    const raw = await fetcher<unknown>(
        `/api/chat/conversations/${encodeURIComponent(id)}/access`,
        {
            ...options,
            method: 'PATCH',
            body: JSON.stringify(patch),
        },
    );
    return parseConversationAccessSnapshot(raw, id);
}

export function isNotFoundApiError(cause: unknown): boolean {
    return Boolean(cause && typeof cause === 'object' && (cause as ApiError).status === 404);
}
