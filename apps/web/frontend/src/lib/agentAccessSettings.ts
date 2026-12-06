export const permissionProfiles = ['workspace_auto', 'cautious', 'allow_all'] as const;
export type AgentAccessSnapshot = {
    permission_profile: string;
    custom_system_prompt: string;
    enable_local_dev_tools: boolean;
    allowed_dirs: string[];
    shared_root_dirs?: string[];
    bash_prefixes: string[];
    default_workspace_dir?: string;
    is_scratch_workspace?: boolean;
};
export type AgentAccessDraft = {
    permissionProfile: string;
    customSystemPrompt: string;
    enableLocalDevTools: boolean;
    allowedDirs: string;
    bashPrefixes: string;
    defaultWorkspaceDir: string;
};
export function knownPermissionProfile(value: string): boolean {
    return permissionProfiles.some(profile => profile === value);
}
export function parseDirectoryLines(value: string): string[] {
    const seen = new Set<string>();
    const out: string[] = [];
    for (const raw of value.split('\n')) {
        const trimmed = raw.trim();
        if (!trimmed || seen.has(trimmed)) continue;
        seen.add(trimmed);
        out.push(trimmed);
    }
    return out;
}
export function agentAccessSnapshot(value: unknown): AgentAccessSnapshot {
    if (!value || typeof value !== 'object') throw new Error('agentAccess.invalidSnapshot');
    const data = value as Record<string, unknown>;
    const prefixes = data.bash_prefixes;
    const stringArray = (input: unknown): input is string[] => Array.isArray(input) && input.every(item => typeof item === 'string');
    const hasSharedRoots = data.shared_root_dirs !== undefined;
    const hasAllowedDirs = data.allowed_dirs !== undefined;
    if (hasSharedRoots && !stringArray(data.shared_root_dirs)) throw new Error('agentAccess.invalidSnapshot');
    if (hasAllowedDirs && !stringArray(data.allowed_dirs)) throw new Error('agentAccess.invalidSnapshot');
    const rawDirs = hasSharedRoots
        ? (data.shared_root_dirs as string[])
        : hasAllowedDirs
          ? (data.allowed_dirs as string[])
          : null;
    if (typeof data.permission_profile !== 'string' || typeof data.custom_system_prompt !== 'string'
        || typeof data.enable_local_dev_tools !== 'boolean' || !rawDirs || !stringArray(prefixes)) {
        throw new Error('agentAccess.invalidSnapshot');
    }
    // Unknown permission modes remain visible; they never acquire a permissive default.
    const base: AgentAccessSnapshot = {
        permission_profile: data.permission_profile,
        custom_system_prompt: data.custom_system_prompt,
        enable_local_dev_tools: data.enable_local_dev_tools,
        allowed_dirs: [...rawDirs],
        bash_prefixes: [...prefixes],
    };
    if (hasSharedRoots) base.shared_root_dirs = [...rawDirs];
    if (typeof data.default_workspace_dir === 'string') base.default_workspace_dir = data.default_workspace_dir;
    if (typeof data.is_scratch_workspace === 'boolean') base.is_scratch_workspace = data.is_scratch_workspace;
    return base;
}
export function agentAccessDraft(snapshot: AgentAccessSnapshot): AgentAccessDraft {
    const roots = snapshot.shared_root_dirs ?? snapshot.allowed_dirs;
    return {
        permissionProfile: snapshot.permission_profile,
        customSystemPrompt: snapshot.custom_system_prompt,
        enableLocalDevTools: snapshot.enable_local_dev_tools,
        allowedDirs: roots.join('\n'),
        bashPrefixes: snapshot.bash_prefixes.join('\n'),
        defaultWorkspaceDir: snapshot.is_scratch_workspace ? '' : (snapshot.default_workspace_dir ?? ''),
    };
}
export function agentAccessDirty(snapshot: AgentAccessSnapshot, draft: AgentAccessDraft): boolean {
    return JSON.stringify(agentAccessDraft(snapshot)) !== JSON.stringify(draft);
}
export function agentAccessPatch(snapshot: AgentAccessSnapshot, draft: AgentAccessDraft): Partial<AgentAccessSnapshot> {
    if (!knownPermissionProfile(draft.permissionProfile)) throw new Error('agentAccess.unknownProfile');
    const baseline = agentAccessDraft(snapshot);
    const result: Partial<AgentAccessSnapshot> = {};
    const lines = (value: string) => value.split('\n').map(line => line.trim()).filter(Boolean);
    if (baseline.permissionProfile !== draft.permissionProfile) result.permission_profile = draft.permissionProfile;
    if (baseline.customSystemPrompt !== draft.customSystemPrompt) result.custom_system_prompt = draft.customSystemPrompt;
    if (baseline.enableLocalDevTools !== draft.enableLocalDevTools) result.enable_local_dev_tools = draft.enableLocalDevTools;
    if (baseline.allowedDirs !== draft.allowedDirs) {
        const nextRoots = parseDirectoryLines(draft.allowedDirs);
        result.allowed_dirs = nextRoots;
        result.shared_root_dirs = nextRoots;
    }
    if (baseline.bashPrefixes !== draft.bashPrefixes) result.bash_prefixes = lines(draft.bashPrefixes);
    if (baseline.defaultWorkspaceDir !== draft.defaultWorkspaceDir) result.default_workspace_dir = draft.defaultWorkspaceDir.trim();
    return result;
}
export function requiresAllowAllConfirmation(snapshot: AgentAccessSnapshot, draft: AgentAccessDraft): boolean {
    return snapshot.permission_profile !== 'allow_all' && draft.permissionProfile === 'allow_all';
}

/** A well-formed but unchanged response is not proof that the requested write committed. */
export function agentAccessReceipt(value: unknown, submitted: Partial<AgentAccessSnapshot>): AgentAccessSnapshot {
    const snapshot = agentAccessSnapshot(value);
    for (const key of Object.keys(submitted) as (keyof AgentAccessSnapshot)[]) {
        if (key === 'default_workspace_dir') {
            const sent = submitted.default_workspace_dir ?? '';
            if (sent === '') {
                if (snapshot.default_workspace_dir === '' || snapshot.is_scratch_workspace === true) continue;
                throw new Error('agentAccess.saveFailed');
            }
            if (typeof snapshot.default_workspace_dir === 'string' && snapshot.default_workspace_dir.trim().length > 0) {
                continue;
            }
            throw new Error('agentAccess.saveFailed');
        }
        if (key === 'shared_root_dirs' || key === 'allowed_dirs') {
            const sent = submitted[key];
            const returned = snapshot.shared_root_dirs ?? snapshot.allowed_dirs;
            if (!Array.isArray(sent) || !Array.isArray(returned)) throw new Error('agentAccess.saveFailed');
            if (sent.length === 0 && returned.length !== 0) throw new Error('agentAccess.saveFailed');
            if (sent.length > 0 && returned.length === 0) throw new Error('agentAccess.saveFailed');
            continue;
        }
        if (JSON.stringify(snapshot[key]) !== JSON.stringify(submitted[key])) throw new Error('agentAccess.saveFailed');
    }
    return snapshot;
}
