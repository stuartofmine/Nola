export interface GithubSkillSearchResult {
    repo: string;
    description: string;
    stars: number;
    url: string;
    default_branch: string;
    updated_at: string;
}

export interface GithubSkillInstallPayload {
    source: string;
    skill_path?: string;
    ref?: string;
}

export interface GithubSkillInstallResult {
    name: string;
    description?: string;
    repo?: string;
}

export function parseGithubSkillSearchResponse(value: unknown): GithubSkillSearchResult[] {
    if (!value || typeof value !== 'object' || Array.isArray(value)) return [];
    const record = value as Record<string, unknown>;
    if (!Array.isArray(record.results)) return [];
    const items: GithubSkillSearchResult[] = [];
    for (const entry of record.results) {
        if (!entry || typeof entry !== 'object' || Array.isArray(entry)) continue;
        const item = entry as Record<string, unknown>;
        const repo = typeof item.repo === 'string' ? item.repo.trim() : '';
        if (!repo) continue;
        const starsRaw = typeof item.stars === 'number' && Number.isFinite(item.stars) ? item.stars : 0;
        items.push({
            repo,
            description: typeof item.description === 'string' ? item.description.trim() : '',
            stars: Math.max(0, Math.round(starsRaw)),
            url: typeof item.url === 'string' ? item.url.trim() : '',
            default_branch: typeof item.default_branch === 'string' ? item.default_branch.trim() : '',
            updated_at: typeof item.updated_at === 'string' ? item.updated_at.trim() : '',
        });
    }
    return items;
}

export function buildGithubSkillInstallPayload(input: {
    source: string;
    skillPath?: string;
    ref?: string;
}): GithubSkillInstallPayload {
    const source = input.source.trim();
    const payload: GithubSkillInstallPayload = { source };
    const skillPath = input.skillPath?.trim();
    if (skillPath) payload.skill_path = skillPath;
    const ref = input.ref?.trim();
    if (ref) payload.ref = ref;
    return payload;
}

export function parseGithubSkillInstallResponse(value: unknown, fallbackSource = ''): GithubSkillInstallResult {
    const record = value && typeof value === 'object' && !Array.isArray(value)
        ? (value as Record<string, unknown>)
        : {};
    const installed = record.installed && typeof record.installed === 'object' && !Array.isArray(record.installed)
        ? (record.installed as Record<string, unknown>)
        : {};
    const repo = typeof installed.repo === 'string' && installed.repo.trim()
        ? installed.repo.trim()
        : fallbackSource.trim() || undefined;
    const name = typeof installed.name === 'string' && installed.name.trim()
        ? installed.name.trim()
        : repo || fallbackSource.trim() || 'skill';
    const description = typeof installed.description === 'string' && installed.description.trim()
        ? installed.description.trim()
        : undefined;
    return { name, description, repo };
}
