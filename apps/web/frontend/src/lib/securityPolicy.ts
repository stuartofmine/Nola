// SPDX-License-Identifier: Apache-2.0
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

export const TOOL_DOMAIN_DECISIONS = ['allow', 'ask', 'deny'] as const;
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
    resource_pattern: string;
    enabled: boolean;
    source?: string;
    created_at_ms?: number;
}

export interface ConnectionTrustEntry {
    id: string;
    name: string;
    kind: string;
    trust_tier: DataTrustTier;
    default_trust_tier?: DataTrustTier;
    is_overridden?: boolean;
}

export interface DataSourceDisclosureEntry {
    id: string;
    name: string;
    kind?: string;
    allow_cloud_context: boolean;
}

export interface SecurityPolicySnapshot {
    schema_version: number;
    default_local_trust_tier: DataTrustTier;
    default_cloud_trust_tier: DataTrustTier;
    connection_trust_tiers: Record<string, DataTrustTier>;
    connections: ConnectionTrustEntry[];
    pii_redaction_mode: PiiRedactionMode;
    auto_recall_memory: boolean;
    memory_host_allowed: boolean;
    retrieval_default: boolean;
    data_source_cloud_disclosure: Record<string, boolean>;
    data_sources: DataSourceDisclosureEntry[];
    permission_profile: PermissionProfileMode;
    tool_domains: ToolDomainPolicy;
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
    retrieval_default?: boolean | { mode: 'auto' | 'off' };
    data_source_privacy?: Record<string, 'allow-cloud-context' | 'local-only'>;
    permission_profile?: PermissionProfileMode;
    default_permission_profile?: PermissionProfileMode;
    domain_policies?: Partial<ToolDomainPolicy>;
    enable_local_dev_tools?: boolean;
    default_workspace_dir?: string;
    allowed_dirs?: string[];
    shared_root_dirs?: string[];
    bash_prefixes?: string[];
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

export const DEFAULT_TOOL_DOMAIN_POLICY: ToolDomainPolicy = {
    files: 'ask',
    shell: 'ask',
    network: 'allow',
    mcp: 'ask',
    browser_desktop: 'ask',
    external_agents: 'allow',
};

function asRecord(value: unknown): Record<string, unknown> {
    return value && typeof value === 'object' && !Array.isArray(value)
        ? (value as Record<string, unknown>)
        : {};
}

function pickString(records: Record<string, unknown>[], keys: string[], fallback = ''): string {
    for (const rec of records) {
        for (const key of keys) {
            if (typeof rec[key] === 'string') return rec[key] as string;
        }
    }
    return fallback;
}

function pickBoolean(records: Record<string, unknown>[], keys: string[], fallback: boolean): boolean {
    for (const rec of records) {
        for (const key of keys) {
            if (typeof rec[key] === 'boolean') return rec[key] as boolean;
        }
    }
    return fallback;
}

function pickStringArray(records: Record<string, unknown>[], keys: string[]): string[] {
    for (const rec of records) {
        for (const key of keys) {
            const candidate = rec[key];
            if (Array.isArray(candidate)) {
                return candidate
                    .filter((item): item is string => typeof item === 'string')
                    .map(item => item.trim())
                    .filter(Boolean);
            }
        }
    }
    return [];
}

function parseRetrievalDefault(records: Record<string, unknown>[], fallback = true): boolean {
    const keys = [
        'retrieval_default',
        'assistant_retrieval_default',
        'web_retrieval_default',
        'retrieval_enabled',
    ];
    for (const rec of records) {
        for (const key of keys) {
            const val = rec[key];
            if (typeof val === 'boolean') return val;
            if (val && typeof val === 'object' && !Array.isArray(val)) {
                const obj = val as Record<string, unknown>;
                if (typeof obj.mode === 'string') {
                    const mode = obj.mode.trim().toLowerCase();
                    return mode !== 'off' && mode !== 'disabled' && mode !== 'never';
                }
                if (typeof obj.enabled === 'boolean') {
                    return obj.enabled;
                }
            }
        }
    }
    return fallback;
}

export function normalizeTrustTier(
    value: unknown,
    fallback: DataTrustTier = 'controlled_cloud',
): DataTrustTier {
    if (typeof value === 'string') {
        const clean = value.trim().toLowerCase();
        if (clean === 'local_trusted' || clean === 'controlled_cloud' || clean === 'strict_isolated') {
            return clean;
        }
    }
    return fallback;
}

export function normalizePiiRedactionMode(
    value: unknown,
    fallback: PiiRedactionMode = 'auto',
): PiiRedactionMode {
    if (typeof value === 'string') {
        const clean = value.trim().toLowerCase();
        if (clean === 'auto' || clean === 'always' || clean === 'never') {
            return clean;
        }
    }
    return fallback;
}

export function normalizePermissionProfile(
    value: unknown,
    fallback: PermissionProfileMode = 'cautious',
): PermissionProfileMode {
    if (typeof value === 'string') {
        const clean = value.trim().toLowerCase();
        if (clean === 'cautious' || clean === 'workspace_auto' || clean === 'allow_all') {
            return clean;
        }
    }
    return fallback;
}

export function normalizeToolDomainDecision(
    value: unknown,
    fallback: ToolDomainDecision = 'ask',
): ToolDomainDecision {
    if (typeof value === 'string') {
        const clean = value.trim().toLowerCase();
        if (clean === 'allow' || clean === 'ask' || clean === 'deny') {
            return clean;
        }
    }
    return fallback;
}

export function normalizeCapabilityGroup(value: unknown): ConversationCapabilityGroup | null {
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

export function parseSecurityPolicySnapshot(raw: unknown): SecurityPolicySnapshot {
    const root = asRecord(raw);
    const dataBoundary = asRecord(root.data_boundary ?? root.dataBoundary);
    const toolPerms = asRecord(root.tool_policy ?? root.tool_permissions ?? root.toolPermissions);
    const savedSection = asRecord(root.saved_rules ?? root.savedRules);
    const sources = [root, dataBoundary, toolPerms, savedSection];

    const schemaVersion =
        typeof root.schema_version === 'number' && Number.isInteger(root.schema_version) && root.schema_version >= 1
            ? root.schema_version
            : 1;

    const rawTrustMap = asRecord(
        root.connection_trust_tiers ??
            dataBoundary.connection_trust_tiers ??
            root.model_trust_tiers ??
            dataBoundary.model_trust_tiers,
    );
    const connectionTrustTiers: Record<string, DataTrustTier> = {};
    for (const [key, val] of Object.entries(rawTrustMap)) {
        if (!key.trim()) continue;
        connectionTrustTiers[key] = normalizeTrustTier(val);
    }

    const rawConnections =
        root.connections ??
        dataBoundary.connections ??
        root.model_connections ??
        dataBoundary.model_connections;
    const connections: ConnectionTrustEntry[] = Array.isArray(rawConnections)
        ? rawConnections
              .map(item => {
                  const rec = asRecord(item);
                  const id = typeof rec.id === 'string' ? rec.id.trim() : '';
                  if (!id) return null;
                  const name =
                      typeof rec.display_name === 'string' && rec.display_name.trim()
                          ? rec.display_name.trim()
                          : typeof rec.name === 'string' && rec.name.trim()
                            ? rec.name.trim()
                            : id;
                  const isLocalOrLan =
                      typeof rec.is_local_or_lan === 'boolean' ? rec.is_local_or_lan : undefined;
                  const kind =
                      typeof rec.kind === 'string' && rec.kind.trim()
                          ? rec.kind.trim()
                          : isLocalOrLan !== undefined
                            ? isLocalOrLan
                                ? 'local'
                                : 'cloud_api'
                            : 'cloud_api';
                  const defaultTier = rec.default_trust_tier
                      ? normalizeTrustTier(rec.default_trust_tier)
                      : undefined;
                  const tier = normalizeTrustTier(
                      rec.trust_tier ?? connectionTrustTiers[id],
                      defaultTier ?? (kind === 'local' ? 'local_trusted' : 'controlled_cloud'),
                  );
                  connectionTrustTiers[id] = tier;
                  return {
                      id,
                      name,
                      kind,
                      trust_tier: tier,
                      default_trust_tier: defaultTier,
                      is_overridden: typeof rec.is_overridden === 'boolean' ? rec.is_overridden : undefined,
                  } as ConnectionTrustEntry;
              })
              .filter((entry): entry is ConnectionTrustEntry => entry !== null)
        : [];

    const rawDisclosureMap = asRecord(
        root.data_source_privacy ??
            dataBoundary.data_source_privacy ??
            root.data_source_cloud_disclosure ??
            dataBoundary.data_source_cloud_disclosure ??
            root.data_source_disclosure ??
            dataBoundary.data_source_disclosure,
    );
    const dataSourceCloudDisclosure: Record<string, boolean> = {};
    for (const [key, val] of Object.entries(rawDisclosureMap)) {
        if (!key.trim()) continue;
        if (typeof val === 'boolean') {
            dataSourceCloudDisclosure[key] = val;
        } else if (typeof val === 'string') {
            dataSourceCloudDisclosure[key] = val === 'allow-cloud-context' || val === 'allow_cloud_context';
        }
    }

    const rawDataSources = root.data_sources ?? dataBoundary.data_sources;
    const dataSources: DataSourceDisclosureEntry[] = Array.isArray(rawDataSources)
        ? rawDataSources
              .map(item => {
                  const rec = asRecord(item);
                  const id = typeof rec.id === 'string' ? rec.id.trim() : '';
                  if (!id) return null;
                  const name = typeof rec.name === 'string' && rec.name.trim() ? rec.name.trim() : id;
                  const kind = typeof rec.kind === 'string' ? rec.kind.trim() : undefined;
                  const rawPrivacy =
                      typeof rec.privacy === 'string'
                          ? rec.privacy
                          : typeof rec.cloud_disclosure === 'string'
                            ? rec.cloud_disclosure
                            : undefined;
                  const allowCloud =
                      typeof rec.allow_cloud_context === 'boolean'
                          ? rec.allow_cloud_context
                          : rawPrivacy !== undefined
                            ? rawPrivacy.trim().toLowerCase() === 'allow-cloud-context' ||
                              rawPrivacy.trim().toLowerCase() === 'allow_cloud_context'
                            : Boolean(dataSourceCloudDisclosure[id]);
                  dataSourceCloudDisclosure[id] = allowCloud;
                  return { id, name, kind, allow_cloud_context: allowCloud } as DataSourceDisclosureEntry;
              })
              .filter((entry): entry is DataSourceDisclosureEntry => entry !== null)
        : [];

    const rawDomains = asRecord(
        root.domain_policies ??
            toolPerms.domain_policies ??
            root.tool_domains ??
            toolPerms.tool_domains ??
            root.domain_policy ??
            toolPerms.domain_policy,
    );
    const toolDomains: ToolDomainPolicy = {
        files: normalizeToolDomainDecision(rawDomains.files, DEFAULT_TOOL_DOMAIN_POLICY.files),
        shell: normalizeToolDomainDecision(rawDomains.shell, DEFAULT_TOOL_DOMAIN_POLICY.shell),
        network: normalizeToolDomainDecision(rawDomains.network, DEFAULT_TOOL_DOMAIN_POLICY.network),
        mcp: normalizeToolDomainDecision(rawDomains.mcp, DEFAULT_TOOL_DOMAIN_POLICY.mcp),
        browser_desktop: normalizeToolDomainDecision(
            rawDomains.browser_desktop,
            DEFAULT_TOOL_DOMAIN_POLICY.browser_desktop,
        ),
        external_agents: normalizeToolDomainDecision(
            rawDomains.external_agents,
            DEFAULT_TOOL_DOMAIN_POLICY.external_agents,
        ),
    };

    const rawRules =
        root.permission_rules ??
        savedSection.permission_rules ??
        savedSection.rules ??
        root.rules;
    const permissionRules: SavedPermissionRule[] = Array.isArray(rawRules)
        ? rawRules
              .map((item, index) => {
                  const rec = asRecord(item);
                  const toolPattern = pickString([rec], ['tool_pattern', 'tool'], '');
                  const resourcePattern = pickString([rec], ['resource_pattern', 'resource'], '');
                  if (!toolPattern && !resourcePattern) return null;
                  const id =
                      pickString([rec], ['id'], '') ||
                      `rule-${index}-${toolPattern}:${resourcePattern}`;
                  return {
                      id,
                      action: pickString([rec], ['action', 'decision'], 'allow'),
                      tool_pattern: toolPattern || '*',
                      resource_pattern: resourcePattern || '*',
                      enabled: rec.enabled !== false,
                      source: typeof rec.source === 'string' ? rec.source : undefined,
                      created_at_ms:
                          typeof rec.created_at_ms === 'number' && Number.isFinite(rec.created_at_ms)
                              ? rec.created_at_ms
                              : undefined,
                  } as SavedPermissionRule;
              })
              .filter((entry): entry is SavedPermissionRule => entry !== null)
        : [];

    const sharedRoots = pickStringArray(sources, ['shared_root_dirs']);
    const allowedDirsRaw = pickStringArray(sources, ['allowed_dirs']);
    const allowedDirs = sharedRoots.length > 0 ? sharedRoots : allowedDirsRaw;
    const bashPrefixes = pickStringArray(sources, ['bash_prefixes']);

    return {
        schema_version: schemaVersion,
        default_local_trust_tier: normalizeTrustTier(
            root.default_local_trust_tier ?? dataBoundary.default_local_trust_tier,
            'local_trusted',
        ),
        default_cloud_trust_tier: normalizeTrustTier(
            root.default_cloud_trust_tier ?? dataBoundary.default_cloud_trust_tier,
            'controlled_cloud',
        ),
        connection_trust_tiers: connectionTrustTiers,
        connections,
        pii_redaction_mode: normalizePiiRedactionMode(
            root.pii_redaction_mode ?? dataBoundary.pii_redaction_mode,
            'auto',
        ),
        auto_recall_memory: pickBoolean(
            sources,
            ['auto_recall_memory_default', 'auto_recall_memory', 'memory_default', 'memory_auto_recall'],
            true,
        ),
        memory_host_allowed: pickBoolean(sources, ['memory_host_allowed', 'host_allowed'], true),
        retrieval_default: parseRetrievalDefault(sources, true),
        data_source_cloud_disclosure: dataSourceCloudDisclosure,
        data_sources: dataSources,
        permission_profile: normalizePermissionProfile(
            toolPerms.default_permission_profile ??
                root.default_permission_profile ??
                root.permission_profile ??
                toolPerms.permission_profile,
            'cautious',
        ),
        tool_domains: toolDomains,
        enable_local_dev_tools: pickBoolean(
            sources,
            ['enable_local_dev_tools', 'local_dev_tools_enabled'],
            true,
        ),
        default_workspace_dir: pickString(sources, ['default_workspace_dir'], ''),
        is_scratch_workspace: pickBoolean(sources, ['is_scratch_workspace'], false),
        allowed_dirs: allowedDirs,
        permission_rules: permissionRules,
        bash_prefixes: bashPrefixes,
    };
}

export function parseConversationAccessSnapshot(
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

export function toggleCapabilityBlocked(
    blocked: readonly ConversationCapabilityGroup[],
    group: ConversationCapabilityGroup,
): ConversationCapabilityGroup[] {
    if (blocked.includes(group)) {
        return blocked.filter(item => item !== group);
    }
    return [...blocked, group];
}

export function parsePrefixLines(value: string): string[] {
    const seen = new Set<string>();
    const out: string[] = [];
    for (const line of value.split('\n')) {
        const trimmed = line.trim();
        if (!trimmed || seen.has(trimmed)) continue;
        seen.add(trimmed);
        out.push(trimmed);
    }
    return out;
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
