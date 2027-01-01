import { validPairing, verifiedInvite, type WorkerInviteResponse, type WorkerPairing } from './verifyNodes';

export type WorkerOS = 'windows' | 'linux' | 'macos';
export type Network = 'lan' | 'relay';
export function supportsWorkerModel(network: Network, source: WorkerPairing['source']) {
    return network === 'lan' || source === 'host' || source === 'worker';
}
export interface WorkerTarget {
    os: WorkerOS;
    network: Network;
    name: string;
    cap: string;
    source: WorkerPairing['source'];
}
export interface RelayDevice {
    device_id: string;
    role: 'mobile' | 'worker';
    label: string;
    bound: boolean;
    worker_node_id?: string | null;
    exp_sec: number;
}
export interface RelayAccountStatus {
    linked: boolean;
    room_id?: string;
    linked_at_ms?: number | null;
    account_label?: string | null;
    portal_origin?: string;
    portal_url?: string;
}
export interface RelayTrafficStatus {
    day_utc8?: string;
    today_tx_bytes: number;
    today_rx_bytes: number;
    today_total_bytes: number;
    session_tx_bytes?: number;
    session_rx_bytes?: number;
    official_daily_limit_bytes: number;
    usage_ratio?: number;
    severity?: 'normal' | 'warning' | 'critical';
}
export interface RelayStatus {
    ok: boolean;
    enabled: boolean;
    room_id: string;
    relays: string[];
    default_relays?: string[];
    /** Core knows which relays are official. */
    using_official_relays: boolean;
    app_url?: string;
    relay_health: {id: string; url: string; connected: boolean; last_error?: string | null}[];
    paired_devices: RelayDevice[];
    account?: RelayAccountStatus;
    traffic?: RelayTrafficStatus;
}

interface PairResponse {
    ok: boolean;
    role: 'mobile' | 'worker';
    device_id: string;
    room_id: string;
    pairing_url: string;
    expires_at_sec: number;
    qr_svg?: string | null;
    worker_node_id?: string;
    worker_os?: string;
    worker_model_source?: string;
    worker_caps?: string[];
    worker_posix_command?: string;
    worker_powershell_command?: string;
}

export interface MobileInvite {
    id: string;
    link: string;
    qr?: string;
    expires: number;
}
export interface ComputerInvite {
    id: string;
    target: WorkerTarget;
    command: string;
    lan?: {address: string; code: string; pin: string};
    expires: number;
}

type Request = typeof import('./api').api;

// Open the other host as a separate site. Never navigate the desktop shell
// away from its own origin or carry cookies, invites or tokens in this link.
export function hostWebAddress(raw: string): URL | undefined {
    const text = raw.trim();
    if (!text || text.length > 512 || /[\\?#@\s\x00-\x1f\x7f]/.test(text)) return;
    try {
        const url = new URL(text);
        if (!/^https?:\/\//i.test(text) || !url.hostname || url.username || url.password || url.pathname !== '/') return;
        return url;
    } catch {
        return;
    }
}

export function relaySnapshot(status: RelayStatus): RelayStatus {
    const devices = status.paired_devices;
    if (status.ok !== true || typeof status.enabled !== 'boolean' || !status.room_id
        || !Array.isArray(status.relays) || !Array.isArray(status.relay_health)
        || !Array.isArray(devices) || devices.some(d => !d.device_id || typeof d.bound !== 'boolean'
            || !['mobile', 'worker'].includes(d.role) || !Number.isFinite(d.exp_sec))
        || new Set(devices.map(d => d.device_id)).size !== devices.length) throw new Error();
    return status;
}

// A successful invitation can precede the relay connection. Only expose its
// credentials once Core reports both a matching unbound device and a live route.
export function relayInvitePhase(status?: RelayStatus, device?: RelayDevice) {
    if (!status) return 'offline';
    if (!device) return 'starting';
    if (device.bound || !status.enabled) return 'offline';
    if (status.relay_health.some(node => node.connected)) return 'ready';
    return status.relay_health.some(node => node.last_error === null) ? 'starting' : 'offline';
}

export async function readPairings(api: Request, signal: AbortSignal) {
    const data = await api<{ok: boolean; pairings: WorkerPairing[]}>('/api/verify/tokens', { signal, cache: 'no-store' });
    if (data.ok !== true || !Array.isArray(data.pairings) || !data.pairings.every(validPairing)
        || new Set(data.pairings.map(p => p.token_id)).size !== data.pairings.length) throw new Error();
    return data.pairings;
}

async function createRelayInvite(api: Request, room: string, role: PairResponse['role'], extra: object = {}) {
    const result = await api<PairResponse>('/api/relay/pairings', {
        method: 'POST', body: JSON.stringify({role, auto_enable: true, ...extra}),
    });
    if (result.ok !== true || result.role !== role || !result.device_id || result.room_id !== room
        || !(result.expires_at_sec > Date.now() / 1000) || !result.pairing_url) throw new Error();
    return result;
}

export async function createMobileInvite(api: Request, room: string): Promise<MobileInvite> {
    const result = await createRelayInvite(api, room, 'mobile');
    return {
        id: result.device_id,
        link: result.pairing_url,
        qr: result.qr_svg ? 'data:image/svg+xml;charset=utf-8,' + encodeURIComponent(result.qr_svg) : undefined,
        expires: result.expires_at_sec * 1000,
    };
}

export async function issueLanCode(api: Request, options: {
    node_id: string; os: string; model_source: WorkerPairing['source']; allowed_caps: string[];
}) {
    const fallbackDeadline = Date.now() + 300_000;
    const result = await api<WorkerInviteResponse>('/api/verify/tokens', {
        method: 'POST',
        body: JSON.stringify({...options, pairing_method: 'code_v1', runner_protocol: options.model_source === 'delegated' ? 3 : 2}),
    });
    const invite = verifiedInvite(result, options.node_id, options.os, options.model_source, options.allowed_caps[0]);
    const deadline = typeof result.expires_at_sec === 'number' && result.expires_at_sec > 0
        ? result.expires_at_sec * 1000
        : fallbackDeadline;
    if (deadline <= Date.now()) throw new Error('pairing_unavailable');
    return {
        ...invite,
        deadline,
        code: result.code,
        command: result.worker_command || ('nola worker --pair ' + invite.address + ' --model-source ' + options.model_source),
    };
}

export async function createComputerInvite(api: Request, room: string, target: WorkerTarget): Promise<ComputerInvite> {
    const {os, name, cap, source} = target;
    if (!supportsWorkerModel(target.network, source)) throw new Error('pairing_unavailable');
    const options = {os, node_id: name, model_source: source, allowed_caps: [cap]};
    if (target.network === 'lan') {
        const {entry, address, pin, code, deadline, command} = await issueLanCode(api, options);
        return {
            id: entry.token_id, target, expires: deadline, lan: {address, code, pin},
            command,
        };
    }
    const result = await createRelayInvite(api, room, 'worker', {...options, label: name});
    // Core owns shell quoting. Never build a shell pipeline out of a credential URL or free-form input.
    const command = os === 'windows' ? result.worker_powershell_command : result.worker_posix_command;
    if (result.worker_os !== os || result.worker_node_id !== name || result.worker_model_source !== source
        || result.worker_caps?.length !== 1 || result.worker_caps[0] !== cap || !command?.trim()) throw new Error();
    return {id: result.device_id, target, command, expires: result.expires_at_sec * 1000};
}
