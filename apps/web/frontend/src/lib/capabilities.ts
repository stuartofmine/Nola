export type CapabilityMode = 'skills' | 'mcp';
export type Capability = Record<string, unknown> & { name?: string; display_name?: string; server_id?: string; revision?: number; enabled?: boolean;
    /** Core's translations of built-in text the user has not changed. */
    localized?: { display_name?: Record<string, string>; summary?: Record<string, string> } };
export type CapabilitySettings = { skills: Capability[]; mcp_servers: Capability[]; skill_settings_backup_key?: string | null };
export type ExecutionBackendSummary = { id: string; display_name: string; capabilities: { supports_permission_bridge: boolean } };
export type CapabilitySnapshot = CapabilitySettings & { execution_backends: ExecutionBackendSummary[] };

/** Reject incomplete Host catalogs before publishing any part of the snapshot. */
export function capabilitySnapshot(value: unknown): CapabilitySnapshot {
    const object = (item: unknown): item is Record<string, unknown> => !!item && typeof item === 'object' && !Array.isArray(item);
    if (!object(value) || !Array.isArray(value.skills) || !value.skills.every(object)
        || !Array.isArray(value.mcp_servers) || !value.mcp_servers.every(object)
        || !Array.isArray(value.execution_backends)
        || !value.execution_backends.every(item => object(item) && typeof item.id === 'string' && !!item.id.trim()
            && typeof item.display_name === 'string' && !!item.display_name.trim()
            && object(item.capabilities) && typeof item.capabilities.supports_permission_bridge === 'boolean')
        || new Set(value.execution_backends.map(item => item.id)).size !== value.execution_backends.length
        || (value.skill_settings_backup_key !== undefined && value.skill_settings_backup_key !== null && typeof value.skill_settings_backup_key !== 'string')) {
        throw new CapabilityValidationError('capability.loadFailed');
    }
    // Hosts predating view=capabilities may return the full settings response.
    const { skills, mcp_servers, skill_settings_backup_key, execution_backends } = value as CapabilitySnapshot;
    return {
        skills, mcp_servers, skill_settings_backup_key,
        execution_backends: execution_backends.map(({ id, display_name, capabilities }) => ({
            id, display_name, capabilities: { supports_permission_bridge: capabilities.supports_permission_bridge },
        })),
    };
}
export function builtin(item: Capability) { return item.built_in === true || item.source === 'built_in' || item.source === 'built-in' || item.builtin === true || item.isBuiltin === true || item.isBuiltIn === true || item.source === 'builtin'; }
export function isPluginOwnedCapability(item: Capability) {
    return Boolean(item.plugin_id) || String(item.id ?? '').startsWith('plugin:') || String(item.server_id ?? '').startsWith('plugin:');
}
export function capabilityName(item: Capability, fallback = '') { return String(item.display_name || item.name || item.title || item.server_id || fallback); }
export class CapabilityValidationError extends Error {
    readonly key: string;
    constructor(key: string) { super(key); this.key = key; }
}
export function stdioMcp(item: Capability) { return typeof item.command === 'string' || Array.isArray(item.command); }
export function capabilityDraft(item: Capability) {
    return { name: capabilityName(item), description: String(item.description || item.summary || ''),
        primary: stdioMcp(item) ? JSON.stringify({ command: item.command, ...(item.args !== undefined ? { args: item.args } : {}), ...(item.cwd !== undefined ? { cwd: item.cwd } : {}) }, null, 2) : String(item.content || item.instructions || item.markdown || item.endpoint || item.url || ''), enabled: item.enabled !== false };
}
export function capabilityMutation(settings: CapabilitySettings, mode: CapabilityMode, index: number | null, replacement?: Capability) {
    const current = mode === 'skills' ? settings.skills : settings.mcp_servers;
    const updated = current.filter((_, i) => i !== index);
    if (replacement) updated.splice(index ?? updated.length, 0, replacement);
    if (mode === 'skills') {
        return {
            skills: updated,
            skill_baseline: settings.skills.map(({ id, revision }) => ({ id, revision })),
        };
    }
    const userUpdated = updated.filter(item => !isPluginOwnedCapability(item));
    const userBaseline = settings.mcp_servers.filter(item => !isPluginOwnedCapability(item));
    return {
        mcp_servers: userUpdated,
        mcp_baseline: userBaseline.map(({ server_id, revision }) => ({ server_id, revision })),
    };
}
export type McpLaunch = { command: string | string[]; args?: string[]; cwd?: string };

/** Accept a blank command while editing. Never discard unrecognized JSON fields. */
export function parseMcpLaunch(text: string): McpLaunch | undefined {
    const strings = (value: unknown): value is string[] =>
        Array.isArray(value) && value.every(item => typeof item === 'string');
    let launch: McpLaunch;
    try { launch = JSON.parse(text); } catch { return; }
    if (!launch || typeof launch !== 'object' || Object.keys(launch).some(key => !['command', 'args', 'cwd'].includes(key))) return;
    if (typeof launch.command !== 'string' && !(strings(launch.command) && launch.command.length)) return;
    if (launch.args !== undefined && (!strings(launch.args) || Array.isArray(launch.command))) return;
    if (launch.cwd !== undefined && typeof launch.cwd !== 'string') return;
    return launch;
}

export function updatedCapability(original: Capability, draft: ReturnType<typeof capabilityDraft>, mode: CapabilityMode): Capability {
    if (!draft.name.trim()) throw new CapabilityValidationError('capability.nameRequired');
    if (mode === 'mcp' && stdioMcp(original)) {
        const launch = parseMcpLaunch(draft.primary);
        if (!launch || !(Array.isArray(launch.command) ? launch.command[0] : launch.command).trim()) {
            throw new CapabilityValidationError('capability.invalidLaunch');
        }
        const result: Capability = { ...original, name: draft.name.trim(), display_name: draft.name.trim(), description: draft.description.trim(), enabled: draft.enabled, ...launch };
        if (launch.args === undefined) delete result.args;
        if (launch.cwd === undefined) delete result.cwd;
        return result;
    }
    if (mode === 'mcp') {
        let url: URL;
        try { url = new URL(draft.primary.trim()); }
        catch { throw new CapabilityValidationError('capability.invalidEndpoint'); }
        if (!['http:', 'https:'].includes(url.protocol) || url.username || url.password) throw new CapabilityValidationError('capability.invalidEndpoint');
    }
    return { ...original, name: draft.name.trim(), description: draft.description.trim(), enabled: draft.enabled,
        ...(mode === 'skills' ? { content: draft.primary } : { display_name: draft.name.trim(), url: draft.primary.trim(), endpoint: draft.primary.trim() }) };
}
export function capabilityCatalog(item: Capability) {
    return ['tools', 'resources', 'resource_templates', 'prompts'].map(key => {
        const value = item[key];
        const entries = value && typeof value === 'object' && !Array.isArray(value) ? Object.entries(value) : [];
        return { key, titleKey: `capability.catalog.${key}`, entries: entries.map(([id, descriptor]) => {
            const data = descriptor && typeof descriptor === 'object' ? descriptor as Record<string, unknown> : {};
            return { id, name: String(data.title || data.name || data.uri || data.uri_template || id), description: String(data.description || '') };
        }) };
    });
}

const categories = [
    'documents', 'data-analysis', 'design-presentations', 'communication',
    'planning-automation', 'knowledge-research', 'workspace', 'custom',
];
export function capabilitySections(entries: { item: Capability; index: number }[], mode: CapabilityMode) {
    const groups = mode === 'mcp' ? ['mcp'] : categories;
    return groups.map(id => ({ id, titleKey: `capability.category.${id}`, entries: entries.filter(({ item }) => {
        if (mode === 'mcp') return true;
        const category = builtin(item) && categories.some(key => key === item.category_id) ? item.category_id : 'custom';
        return category === id;
    }).sort((a, b) => Number(builtin(b.item)) - Number(builtin(a.item)) || capabilityName(a.item).localeCompare(capabilityName(b.item))) }))
        .filter(group => group.entries.length > 0);
}

export function restoredSkill(item: Capability): Capability {
    if (!builtin(item) || typeof item.default_content !== 'string') throw new CapabilityValidationError('capability.noDefaultContent');
    // Restoring instructions is not permission to re-enable a disabled skill.
    return { ...item, content: item.default_content };
}
