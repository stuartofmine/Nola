export interface SoftwareUpdateBannerInfo {
    version: string;
    build?: number;
    releaseId?: string;
}

const AVAILABLE_STATUSES = new Set(['available', 'update_available']);

export function extractAvailableUpdate(snapshot: unknown): SoftwareUpdateBannerInfo | null {
    if (!snapshot || typeof snapshot !== 'object' || Array.isArray(snapshot)) return null;
    const record = snapshot as Record<string, unknown>;
    const status = typeof record.status === 'string' ? record.status.trim().toLowerCase() : '';
    if (!AVAILABLE_STATUSES.has(status)) return null;
    const release = record.release && typeof record.release === 'object' && !Array.isArray(record.release)
        ? (record.release as Record<string, unknown>)
        : null;
    const version = typeof release?.version === 'string' && release.version.trim()
        ? release.version.trim()
        : '';
    if (!version) return null;
    const build = typeof release?.build === 'number' && Number.isFinite(release.build)
        ? release.build
        : undefined;
    const releaseId = typeof release?.release_id === 'string' && release.release_id.trim()
        ? release.release_id.trim()
        : undefined;
    return { version, build, releaseId };
}

export function updateBannerDismissKey(info: SoftwareUpdateBannerInfo): string {
    return info.releaseId || `${info.version}${info.build !== undefined ? `+${info.build}` : ''}`;
}
