import { readable } from 'svelte/store';
import { api } from './api';
import { t, type Locale } from './i18n';
import { pollWhileVisible, type VisiblePoll } from './visiblePoll';

export interface VerifyNode {
    node_id: string;
    os: string;
    capabilities: string[];
    model_source?: 'host' | 'worker' | 'delegated' | null;
    task_scope?: 'all' | 'commands' | 'models';
    max_slots: number;
    busy_slots: number;
    online: boolean;
    invoked: boolean;
    active_job_count: number;
    active_jobs: {
        job_id: string;
        run_id: string;
        subtask_id: string;
        command?: string | null;
        slot_id?: number | null;
    }[];
}

export interface WorkerPairing {
    token_id: string;
    node_id: string;
    os: string;
    source: 'host' | 'worker' | 'delegated';
    bound: boolean;
}

export interface WorkerInviteResponse {
    ok: boolean;
    code: string;
    record: {
        token_id: string;
        node_id: string;
        secure_source: WorkerPairing['source'];
        os: string;
        allowed_caps: string[];
    };
    tls: {host?: string; port: number; fingerprint: string};
    expires_at_sec?: number;
    address?: string;
    local_only?: boolean;
    worker_command?: string;
}

export function validPairing(row: WorkerPairing): boolean {
    return typeof row.token_id === 'string' && /^[a-zA-Z0-9_-]{1,128}$/.test(row.token_id)
        && !!row.node_id?.trim() && ['host', 'worker', 'delegated'].includes(row.source)
        && typeof row.os === 'string' && typeof row.bound === 'boolean';
}

// Only a numeric socket address may be copied into a terminal command.
export function verifiedInvite(value: WorkerInviteResponse, name: string, os: string, source: WorkerPairing['source'], cap: string) {
    const {record, tls, code} = value;
    const entry: WorkerPairing = {
        token_id: record.token_id, node_id: record.node_id, os: record.os, source: record.secure_source, bound: false,
    };
    if (value.ok !== true || !validPairing(entry) || entry.node_id !== name || entry.os !== os || entry.source !== source
        || record.allowed_caps.length !== 1 || record.allowed_caps[0] !== cap
        || typeof code !== 'string' || !/^[0-9]{8}$/.test(code)
        || typeof tls.fingerprint !== 'string' || !/^[a-fA-F0-9]{64}$/.test(tls.fingerprint)
        || !Number.isInteger(tls.port) || tls.port < 1 || tls.port > 65535) throw new Error('pairing_unavailable');

    let host = tls.host || window.location.hostname;
    if (host === 'localhost') host = '127.0.0.1';
    if (host.startsWith('[') && host.endsWith(']')) host = host.slice(1, -1);
    if (host.includes(':')) {
        if (!/^[0-9a-fA-F:.]{2,45}$/.test(host)) throw new Error('pairing_unavailable');
        host = new URL('https://[' + host + ']').hostname;
    } else {
        const octets = host.split('.');
        if (octets.length !== 4 || !octets.every(part => /^(0|[1-9][0-9]{0,2})$/.test(part) && Number(part) <= 255)) {
            throw new Error('pairing_unavailable');
        }
    }
    return { entry, address: host + ':' + tls.port, pin: tls.fingerprint };
}

interface VerifyHost {
    os: string;
    sharing?: boolean;
    has_activity?: boolean;
    invoked: boolean;
    active_runs: number;
    active_jobs: number;
    online_nodes: number;
    busy_nodes: number;
    total_nodes: number;
}

export function deviceHasActivity(host: VerifyHost | null): boolean {
    return !!host && (host.has_activity ?? (host.invoked || host.busy_nodes > 0 || host.active_jobs > 0));
}

interface Status {
    host: VerifyHost | null;
    nodes: VerifyNode[];
    unavailable: boolean;
}

export function verifyOsName(os: string, locale?: Locale): string {
    switch (os.toLowerCase()) {
        case 'any': return locale ? t(locale, 'verifyRuntime.anyPlatform') : os;
        case 'macos': return 'macOS';
        case 'windows': return 'Windows';
        case 'linux': return 'Linux';
        default: return os;
    }
}

export function verifyCapabilityName(cap: string, locale: Locale): string {
    if (cap === 'default') return t(locale, 'verifyRuntime.defaultCap');
    if (cap === 'gui') return t(locale, 'verifyRuntime.guiCap');
    if (cap === 'headless') return t(locale, 'verifyRuntime.headlessCap');
    return cap;
}

const empty: Status = { host: null, nodes: [], unavailable: false };
let poll: VisiblePoll | undefined;
let watching = 0;

// Navigation, chat and the workbench consume the very same host snapshot.
// The last unsubscribe aborts the GET and releases the host's data.
export const verifyNodes = readable<Status>(empty, set => {
    set(empty);
    let last = '';
    let active = false;
    let failures = 0;
    poll = pollWhileVisible({
        read: signal => api<{ ok: boolean; host: VerifyHost; nodes: VerifyNode[] }>(
            '/api/verify/nodes', { cache: 'no-store', signal },
        ),
        update(result) {
            if (result.ok !== true || !result.host || !Array.isArray(result.nodes)
                || result.nodes.some(row => !row.node_id || !Array.isArray(row.capabilities) || !Array.isArray(row.active_jobs))
                || new Set(result.nodes.map(row => row.node_id)).size !== result.nodes.length) throw new Error();
            active = deviceHasActivity(result.host);
            failures = 0;
            // A heartbeat alone does not change availability, routing or slot usage.
            const key = JSON.stringify(result, (field, value) => field === 'last_heartbeat_ms' ? undefined : value);
            if (last === key) return;
            last = key;
            set({ host: result.host, nodes: result.nodes, unavailable: false });
        },
        failed() {
            if (!failures++) {
                last = '';
                set({ ...empty, unavailable: true });
            }
        },
        interval: () => failures ? Math.min(30_000, 4000 * failures) : watching || active ? 3000 : 12_000,
        topics: ['devices', 'activity', 'conversations'],
    });
    return () => {
        poll?.stop();
        poll = undefined;
    };
});

export function refreshVerifyNodes(afterMutation = false): Promise<void> {
    return poll?.refresh(afterMutation) ?? Promise.resolve();
}

// An open workbench or popover needs faster updates than a passive badge.
export function watchVerifyNodes() {
    watching++;
    void refreshVerifyNodes();
    return () => { watching--; };
}
