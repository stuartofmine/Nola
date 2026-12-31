// SPDX-License-Identifier: AGPL-3.0-only
// RFC-002 Static PWA RelayTransport Adapter (app.nola.top):
// - Immediately scrubs #fragment pairing secrets via history.replaceState
// - Ordered single-relay failover (r1 -> r2 -> r3, 3s timeout + 0-500ms jitter)
// - 5-min background probe of higher-priority relays when degraded & idle
// - visibilitychange lock-screen unlock catch-up via mobile.hello(last_seq)
// - Transparently tunnels standard V2 HTTP & SSE calls through apiResponse()

import { settingsSession } from './settingsSession';
import { isLoopbackHostname } from './login';
import {
    base32LowerNoPadDecode,
    base64StdDecode,
    base64StdEncode,
    base64UrlDecode,
    base64UrlEncode,
    deriveRelaySessionKey,
    generateX25519Keypair,
    openRelayFrame,
    RELAY_PROTO_VERSION,
    sealRelayFrame,
    type RelayEncryptedFrame,
    type RelayX25519Keypair,
} from './relayCrypto';

export const DEFAULT_PUBLIC_RELAYS = [
    'wss://r1.relay.nola.top:8443/ws',
    'wss://r2.relay.nola.top/ws',
    'wss://r3.relay.nola.top:8443/ws',
    'wss://r4.relay.nola.top:8443/ws',
];
const SESSION_STORAGE_KEY = 'nola.relay.session.v1';
const CONNECT_TIMEOUT_MS = 3000;
const DEFAULT_FAILBACK_PROBE_MS = 5 * 60 * 1000;
// The same limits as Core's relay client (nola-app/relay/nats_ws.rs).
const PING_EVERY_MS = 20_000;
const ANSWER_WITHIN_MS = 10_000;
const SLOWEST_BYTES_PER_MS = 16;
const HOST_ANSWER_MS = 2500;
const MAX_REPEATED_PACKET_BYTES = 256 * 1024;

export const relaySnapshotEvent = 'nola:relay-snapshot';
export const relayStatusEvent = 'nola:relay-status';

interface PersistedRelayPairing {
    proto: number;
    roomId: string;
    capTicket: string;
    deviceId: string;
    role: string;
    desktopKemPkB64: string;
    pairPskB64: string;
    relays: string[];
    probeMs?: number;
    clientKemSecret?: { kind: 'pkcs8' | 'raw'; b64: string; pubB64: string };
}

export interface RelayTransportStatus {
    active: boolean;
    connected: boolean;
    roomId: string;
    deviceId: string;
    activeRelay: string;
    activeRelayIndex: number;
    relays: string[];
    usingFallbackX25519: boolean;
    lastError: string | null;
}

// Link failures are recoverable by reconnecting. Protocol, permission and
// content errors must reach the caller without changing the Host indicator.
export class RelayUnavailableError extends Error {}
class RelayInterruptedError extends RelayUnavailableError {
    constructor() { super('Relay connection interrupted'); }
}

const te = new TextEncoder();
const td = new TextDecoder();

function wsToHttpOrigin(wsUrl: string): string {
    const u = new URL(wsUrl);
    u.protocol = u.protocol === 'wss:' ? 'https:' : 'http:';
    u.pathname = '';
    u.search = '';
    u.hash = '';
    return u.toString().replace(/\/$/, '');
}

function validRelays(relays: string[]): boolean {
    if (!relays.length || relays.length > 8) return false;
    let privateRelay = false;
    let publicNola = false;
    for (const raw of relays) {
        const url = new URL(raw);
        const host = url.hostname;
        const local = isLoopbackHostname(host) || host.endsWith('.local')
            || /^(?:10[.]|192[.]168[.]|169[.]254[.]|172[.](?:1[6-9]|2[0-9]|3[01])[.])/.test(host) && /^[0-9.]+$/.test(host)
            || /^\[(?:f[cd][0-9a-f]{2}|fe[89ab][0-9a-f]):/i.test(host);
        if (!host || url.username || url.password || url.hash
            || !(url.protocol === 'wss:' || local && url.protocol === 'ws:')) return false;
        if (local) privateRelay = true;
        if (host === 'relay.nola.top' || host.endsWith('.relay.nola.top')) publicNola = true;
    }
    return !(publicNola && privateRelay);
}

function parseCapTicketPayload(ticket: string): { v: number; room_id: string; role: string; device_id: string; exp: number } {
    const [payloadB64] = ticket.split('.');
    if (!payloadB64) throw new Error('Invalid cap_ticket');
    const raw = td.decode(base64UrlDecode(payloadB64));
    return JSON.parse(raw);
}

const RETIRED_OFFICIAL_RELAYS = new Set([
    'wss://r1.relay.nola.top/ws',
    'wss://r1.relay.nola.top:443/ws',
    'wss://r3.relay.nola.top/ws',
    'wss://r3.relay.nola.top:443/ws',
    'wss://r4.relay.nola.top/ws',
    'wss://r4.relay.nola.top:443/ws',
]);

function isOfficialRelay(raw: string): boolean {
    try {
        const host = new URL(raw.trim()).hostname.toLowerCase();
        return host === 'relay.nola.top' || host.endsWith('.relay.nola.top');
    } catch {
        return false;
    }
}

function upgradeRetiredOfficialRelays(relays: string[]): string[] {
    if (
        relays.length > 0 &&
        relays.every(isOfficialRelay) &&
        relays.some(u => RETIRED_OFFICIAL_RELAYS.has(u.trim().toLowerCase()))
    ) {
        return [...DEFAULT_PUBLIC_RELAYS];
    }
    return relays;
}

function parsePairingFromHash(hash: string): PersistedRelayPairing | null {
    const raw = hash.startsWith('#') ? hash.slice(1) : hash;
    if (!raw || raw.length > 8192) return null;
    const params = new URLSearchParams(raw);
    for (const key of params.keys()) {
        if (!['v', 'r', 'ct', 'pk', 'psk', 'relays', 'probe_ms'].includes(key) || params.getAll(key).length !== 1) return null;
    }
    const v = Number(params.get('v'));
    const r = params.get('r')?.trim() ?? '';
    const ct = params.get('ct')?.trim() ?? '';
    const pk = params.get('pk')?.trim() ?? '';
    const psk = params.get('psk')?.trim() ?? '';
    if (v !== RELAY_PROTO_VERSION || !/^[a-z2-7]{52}$/.test(r) || !/^[A-Za-z0-9_-]+[.][A-Za-z0-9_-]{86}$/.test(ct)
        || !/^[A-Za-z0-9_-]{43}$/.test(pk) || !/^[A-Za-z0-9_-]{43}$/.test(psk)) return null;
    const payload = parseCapTicketPayload(ct);
    if (payload.v !== 1 || payload.room_id !== r || payload.role !== 'mobile' || !/^mob_[a-f0-9]{12}$/.test(payload.device_id)
        || !Number.isSafeInteger(payload.exp) || payload.exp * 1000 <= Date.now()) return null;
    const relaysParam = params.get('relays')?.trim() ?? 'default';
    let relays: string[];
    if (!relaysParam || relaysParam === 'default') {
        relays = [...DEFAULT_PUBLIC_RELAYS];
    } else {
        const decoded = td.decode(base64UrlDecode(relaysParam));
        relays = decoded.split(',').map(s => s.trim()).filter(Boolean);
        if (!validRelays(relays)) return null;
        relays = upgradeRetiredOfficialRelays(relays);
    }
    const probeMs = params.has('probe_ms') ? Number(params.get('probe_ms')) : undefined;
    return {
        proto: v,
        roomId: r,
        capTicket: ct,
        deviceId: payload.device_id,
        role: payload.role,
        desktopKemPkB64: pk,
        pairPskB64: psk,
        relays,
        probeMs: Number.isFinite(probeMs) && (probeMs ?? 0) >= 250 ? probeMs : undefined,
    };
}

// blocks_v1 mirrors nola-app/relay/blocks.rs. Keep the exact base pinned per
// request: concurrent responses may finish in a different order.
const blockSize = 8192;
const maxBase = 4 << 20;
type RelayBase = { bytes: Uint8Array; tags: string[] };
async function blockTag(bytes: Uint8Array) {
    return base64StdEncode(new Uint8Array(await crypto.subtle.digest('SHA-256', bytes as BufferSource)));
}
async function restoreBlocks(base: RelayBase | undefined, patch: Record<string, unknown>, data: Uint8Array) {
    const size = Number(patch.size);
    const mask = patch.reuse;
    if (!base || !Number.isSafeInteger(size) || size < 1024 || size > maxBase ||
        typeof mask !== 'string' || mask.length !== Math.ceil(size / blockSize) || /[^01]/.test(mask)) {
        throw new Error('Invalid relay block response');
    }
    const bytes = new Uint8Array(size);
    let cursor = 0;
    for (let i = 0; i < mask.length; i++) {
        const pos = i * blockSize;
        const length = Math.min(blockSize, size - pos);
        const reuse = mask[i] === '1';
        const start = reuse ? pos : cursor;
        const part = (reuse ? base.bytes : data).subarray(start, start + length);
        if (part.length !== length) throw new Error('Incomplete relay response');
        bytes.set(part, pos);
        if (!reuse) cursor += length;
    }
    if (cursor !== data.length || await blockTag(bytes) !== patch.digest) throw new Error('Invalid relay digest');
    return bytes;
}

interface PendingRequest {
    cacheKey?: string;
    base?: RelayBase;
    kind: 'unary' | 'stream';
    resolve: (res: Response) => void;
    reject: (err: Error) => void;
    timer: ReturnType<typeof setTimeout>;
    detach: () => void;
    controller?: ReadableStreamDefaultController<Uint8Array>;
    chunks?: Map<number, Uint8Array>;
    totalChunks?: number;
    chunkStatus?: number;
    chunkHeaders?: Record<string, string>;
    sent?: { packet: Uint8Array; at: number; repeats: number };
}

class WebRelayClient {
    readonly pairing: PersistedRelayPairing;
    private keypair?: RelayX25519Keypair;
    private sessionKey?: CryptoKey;
    private kemPkB64 = '';
    private ws?: WebSocket;
    private natsBuf: Uint8Array = new Uint8Array(0);
    private connected = false;
    private activeRelayIndex = 0;
    private txSeq = Math.max(1, Date.now() * 1000);
    private rxHighest = 0;
    private rxSeen: number[] = [];
    private rxSeenSet = new Set<number>();
    private lastError: string | null = null;
    private disposed = false;
    private connectPromise?: Promise<void>;
    private cancelHandshake?: () => void;
    private pending = new Map<string, PendingRequest>();
    private bases = new Map<string, RelayBase>();

    private async remember(key: string, bytes: Uint8Array) {
        if (bytes.length < 1024 || bytes.length > maxBase || !globalThis.crypto?.subtle) return;
        const tags: Promise<string>[] = [];
        for (let pos = 0; pos < bytes.length; pos += blockSize) {
            tags.push(blockTag(bytes.subarray(pos, pos + blockSize)));
        }
        const hashes = await Promise.all(tags);
        if (this.disposed) return;
        this.bases.delete(key);
        let total = bytes.length;
        for (const item of this.bases.values()) total += item.bytes.length;
        for (const [old, item] of this.bases) {
            if (total <= 2 * maxBase && this.bases.size < 6) break;
            this.bases.delete(old);
            total -= item.bytes.length;
        }
        this.bases.set(key, { bytes, tags: hashes });
    }
    private inboundChain: Promise<void> = Promise.resolve();
    private outboundChain: Promise<void> = Promise.resolve();
    private probeTimer?: ReturnType<typeof setInterval>;
    private pingTimer?: ReturnType<typeof setInterval>;
    private heardAt = 0;
    private pingAt = 0;
    private waitingSince = 0;
    private answerWithin = ANSWER_WITHIN_MS;
    private unheardBytes = 0;
    private hostAnswered?: () => void;

    constructor(pairing: PersistedRelayPairing) {
        this.pairing = pairing;
        if (typeof document !== 'undefined') {
            document.addEventListener('visibilitychange', this.onVisibilityChange);
            window.addEventListener('online', this.onVisibilityChange);
        }
    }

    private onVisibilityChange = () => {
        if (!this.disposed && !document.hidden) {
            // A connection rarely survives a locked phone, and the person looks at the page now.
            this.answerWithin = 4000;
            if (this.connected && !this.waitingSince) this.ping();
            void this.ensureConnected().then(() => this.sendMobileHello()).catch(() => {});
        }
    };

    status(): RelayTransportStatus {
        return {
            active: !this.disposed,
            connected: this.connected,
            roomId: this.pairing.roomId,
            deviceId: this.pairing.deviceId,
            activeRelay: this.pairing.relays[this.activeRelayIndex] ?? '',
            activeRelayIndex: this.activeRelayIndex,
            relays: [...this.pairing.relays],
            usingFallbackX25519: this.keypair?.usingFallback ?? false,
            lastError: this.lastError,
        };
    }

    private emitStatus() {
        if (typeof window !== 'undefined') {
            window.dispatchEvent(new CustomEvent(relayStatusEvent, { detail: this.status() }));
        }
    }

    private async ensureCrypto(): Promise<void> {
        if (this.sessionKey && this.keypair) return;
        const kp = await generateX25519Keypair(this.pairing.clientKemSecret);
        if (!this.pairing.clientKemSecret) {
            const exported = await kp.exportSecret();
            this.pairing.clientKemSecret = {
                kind: exported.kind,
                b64: exported.b64,
                pubB64: base64UrlEncode(kp.publicKeyRaw),
            };
            // Persist only after a verified response from the intended host.
        }
        const desktopKemPk = base64UrlDecode(this.pairing.desktopKemPkB64);
        const pairPsk = base64UrlDecode(this.pairing.pairPskB64);
        const desktopSignPk = base32LowerNoPadDecode(this.pairing.roomId);
        const shared = await kp.deriveShared(desktopKemPk);
        this.sessionKey = await deriveRelaySessionKey(shared, pairPsk, desktopSignPk);
        this.keypair = kp;
        this.kemPkB64 = base64UrlEncode(kp.publicKeyRaw);
    }

    async ensureConnected(): Promise<void> {
        if (this.disposed) throw new Error('Relay client disconnected');
        if (this.connected && this.ws?.readyState === WebSocket.OPEN) return;
        if (this.connectPromise) return this.connectPromise;
        this.connectPromise = this.connectOrdered().finally(() => {
            this.connectPromise = undefined;
        });
        return this.connectPromise;
    }

    private async connectOrdered(): Promise<void> {
        await this.ensureCrypto();
        const authToken = base64UrlEncode(te.encode(JSON.stringify({
            proto: RELAY_PROTO_VERSION,
            role: this.pairing.role,
            room_id: this.pairing.roomId,
            device_id: this.pairing.deviceId,
            cap_ticket: this.pairing.capTicket,
        })));
        let lastErr = 'Unable to connect to any relay';
        for (let idx = 0; idx < this.pairing.relays.length; idx++) {
            if (this.disposed) throw new Error('Relay client disconnected');
            if (idx > 0) {
                const jitter = Math.floor(Math.random() * 500);
                await new Promise(r => setTimeout(r, jitter));
            }
            const url = this.pairing.relays[idx];
            try {
                await this.connectSingle(idx, url, authToken);
                if (this.pairing.relays.length > 1 && !await this.findHost()) throw new Error(`The computer did not answer on ${url}`);
                if (this.disposed) throw new Error('Relay client disconnected');
                this.activeRelayIndex = idx;
                this.connected = true;
                this.lastError = null;
                this.emitStatus();
                this.startTimers();
                if (this.pairing.relays.length === 1) void this.sendMobileHello().catch(() => {});
                return;
            } catch (err) {
                lastErr = err instanceof Error ? err.message : String(err);
                this.lastError = lastErr;
                const unused = this.ws;
                this.ws = undefined;
                try { unused?.close(); } catch { /* already closed */ }
            }
        }
        this.connected = false;
        this.emitStatus();
        throw new RelayUnavailableError(lastErr);
    }

    // A relay can be up while the computer is only on another one.
    private async findHost(): Promise<boolean> {
        const answered = new Promise<boolean>(resolve => {
            this.hostAnswered = () => resolve(true);
            setTimeout(() => resolve(false), HOST_ANSWER_MS);
        });
        try {
            await this.sealAndSend(this.ws!, `nola.r.${this.pairing.roomId}.cmd`, this.hello());
            return await answered;
        } finally { this.hostAnswered = undefined; }
    }

    private hello(activeConversationId?: string) {
        return { kind: 'mobile.hello', last_seq: this.txSeq, active_conversation_id: activeConversationId ?? null };
    }

    private connectSingle(idx: number, wsUrl: string, authToken: string): Promise<void> {
        return new Promise((resolve, reject) => {
            let settled = false;
            if (this.disposed) return reject(new Error('Relay client disconnected'));
            const ws = new WebSocket(wsUrl);
            ws.binaryType = 'arraybuffer';
            const timer = setTimeout(() => {
                if (!settled) {
                    settled = true;
                    try { ws.close(); } catch { /* ignore */ }
                    reject(new Error(`Relay ${wsUrl} connect timeout`));
                }
            }, CONNECT_TIMEOUT_MS);

            let sentConnect = false;
            let localBuf: Uint8Array = new Uint8Array(0);
            const finishOk = () => {
                if (settled) return;
                settled = true;
                clearTimeout(timer);
                this.cancelHandshake = undefined;
                this.ws = ws;
                this.natsBuf = localBuf;
                this.heard();
                ws.onmessage = ev => { void this.onWsMessage(ev.data); };
                ws.onclose = () => { this.onWsClosed(ws); };
                ws.onerror = () => { this.onWsClosed(ws); };
                const room = this.pairing.roomId;
                this.sendRaw(`SUB nola.r.${room}.state 1\r\nSUB nola.r.${room}.log 2\r\n`);
                void idx;
                resolve();
            };
            const finishErr = (msg: string) => {
                if (settled) return;
                settled = true;
                clearTimeout(timer);
                try { ws.close(); } catch { /* ignore */ }
                reject(new Error(msg));
            };

            this.cancelHandshake = () => finishErr('Relay pairing cancelled');
            ws.onerror = () => finishErr(`WebSocket error on ${wsUrl}`);
            ws.onclose = () => finishErr(`WebSocket closed during auth on ${wsUrl}`);
            ws.onmessage = ev => {
                const chunk = ev.data instanceof ArrayBuffer ? new Uint8Array(ev.data) : te.encode(String(ev.data));
                localBuf = concatBytes(localBuf, chunk);
                while (true) {
                    const crlf = findCrlf(localBuf);
                    if (crlf < 0) break;
                    const line = td.decode(localBuf.subarray(0, crlf));
                    localBuf = localBuf.subarray(crlf + 2);
                    if (line.startsWith('INFO ') && !sentConnect) {
                        sentConnect = true;
                        const connectJson = JSON.stringify({
                            verbose: false,
                            pedantic: false,
                            tls_required: false,
                            name: `nola-pwa-${this.pairing.deviceId}`,
                            lang: 'ts',
                            version: '2.0.0',
                            protocol: 1,
                            auth_token: authToken,
                        });
                        ws.send(te.encode(`CONNECT ${connectJson}\r\nPING\r\n`));
                    } else if (line === 'PONG') {
                        finishOk();
                        return;
                    } else if (line.startsWith('-ERR ')) {
                        finishErr(line.slice(5).replace(/^'|'$/g, ''));
                        return;
                    }
                }
            };
        });
    }

    private startTimers() {
        clearInterval(this.pingTimer);
        clearInterval(this.probeTimer);
        this.pingTimer = setInterval(() => this.checkAlive(), 1000);
        const probeMs = this.pairing.probeMs ?? DEFAULT_FAILBACK_PROBE_MS;
        this.probeTimer = setInterval(() => {
            if (this.disposed || !this.connected || this.activeRelayIndex === 0 || this.pending.size > 0) return;
            void this.probeHigherPriority();
        }, probeMs);
    }

    private heard() {
        this.heardAt = Date.now();
        this.pingAt = this.heardAt + PING_EVERY_MS;
        this.waitingSince = this.unheardBytes = 0;
        this.answerWithin = ANSWER_WITHIN_MS;
    }

    private ping() {
        this.sendRaw('PING\r\n');
        this.waitingSince ||= Date.now();
    }

    // A browser reports a connection that went away without a word only after many minutes.
    private checkAlive() {
        const ws = this.ws;
        if (!this.connected || ws?.readyState !== WebSocket.OPEN) return;
        const now = Date.now();
        if (this.waitingSince && now - this.waitingSince > this.answerWithin + this.unheardBytes / SLOWEST_BYTES_PER_MS) {
            this.onWsClosed(ws);
            try { ws.close(); } catch { /* already gone */ }
            return;
        }
        if (!this.waitingSince && now >= this.pingAt) this.ping();
        // A relay drops what nobody receives, such as a request sent while the computer was
        // reconnecting. The sequence number makes the computer carry the same packet out once.
        for (const { sent, chunks, controller } of this.pending.values()) {
            if (!sent || chunks || controller || sent.repeats >= 4 || now - sent.at < 5000 * 2 ** sent.repeats) continue;
            sent.repeats++;
            ws.send(sent.packet as BufferSource);
        }
    }

    private async probeHigherPriority() {
        for (let i = 0; i < this.activeRelayIndex; i++) {
            try {
                const origin = wsToHttpOrigin(this.pairing.relays[i]);
                const res = await fetch(`${origin}/healthz`, { cache: 'no-store' });
                if (res.ok && this.pending.size === 0) {
                    // Higher-priority relay recovered while idle: reconnect cleanly to r1.
                    const old = this.ws;
                    this.ws = undefined;
                    this.connected = false;
                    try { old?.close(); } catch { /* ignore */ }
                    await this.ensureConnected();
                    return;
                }
            } catch { /* keep waiting */ }
        }
    }

    private finishRequest(id: string, error?: Error) {
        const entry = this.pending.get(id);
        if (!entry) return;
        this.pending.delete(id);
        clearTimeout(entry.timer);
        entry.detach();
        if (error) {
            if (entry.controller) {
                try { entry.controller.error(error); } catch { /* stream already closed/errored */ }
            } else {
                entry.reject(error);
            }
        }
    }

    private cancelRequest(id: string, error?: Error) {
        if (!this.pending.has(id)) return;
        this.finishRequest(id, error);
        if (this.connected) {
            void this.publishEncrypted(`nola.r.${this.pairing.roomId}.cmd`, { kind: 'http.abort', req_id: id }).catch(() => {});
        }
    }

    private reconnectTimer: ReturnType<typeof setTimeout> | undefined;
    private reconnectDelayMs = 250;

    private scheduleReconnect() {
        if (this.disposed || this.connected || this.reconnectTimer !== undefined) return;
        const delay = this.reconnectDelayMs;
        this.reconnectDelayMs = Math.min(15_000, Math.round(delay * 2));
        this.reconnectTimer = setTimeout(() => {
            this.reconnectTimer = undefined;
            if (this.disposed || this.connected) return;
            void this.ensureConnected()
                .then(() => { this.reconnectDelayMs = 250; })
                .catch(() => { this.scheduleReconnect(); });
        }, delay);
    }

    private onWsClosed(ws: WebSocket) {
        if (this.ws !== ws) return;
        this.ws = undefined;
        this.connected = false;
        this.emitStatus();
        for (const id of [...this.pending.keys()]) {
            this.finishRequest(id, new RelayInterruptedError());
        }
        this.scheduleReconnect();
    }

    private sendRaw(cmd: string) {
        if (this.ws?.readyState === WebSocket.OPEN) {
            this.ws.send(te.encode(cmd));
        }
    }

    private async publishEncrypted(subject: string, payload: Record<string, unknown>): Promise<void> {
        await this.ensureConnected();
        const socket = this.ws;
        if (!socket || socket.readyState !== WebSocket.OPEN) {
            throw new RelayUnavailableError('Relay WebSocket not open');
        }
        // Sealing yields. Concurrent requests can otherwise publish a later
        // sequence first and strand a valid request outside Core's receive
        // window. Serialize publication only, never the HTTP responses.
        const send = this.outboundChain.then(() => this.sealAndSend(socket, subject, payload));
        this.outboundChain = send.catch(() => {});
        return send;
    }

    private async sealAndSend(socket: WebSocket, subject: string, payload: Record<string, unknown>) {
        const cancelled = () => payload.kind === 'http.request' && !this.pending.has(String(payload.req_id));
        if (cancelled()) return;
        if (this.disposed || this.ws !== socket || socket.readyState !== WebSocket.OPEN) {
            throw new RelayInterruptedError();
        }
        if (!this.sessionKey) throw new Error('Relay session key not ready');
        this.txSeq += 1;
        const seq = this.txSeq;
        const frame = await sealRelayFrame(
            this.sessionKey,
            this.pairing.roomId,
            this.pairing.role,
            this.pairing.deviceId,
            this.kemPkB64,
            subject,
            seq,
            te.encode(JSON.stringify(payload)),
        );
        const wireBytes = te.encode(JSON.stringify(frame));
        const header = te.encode(`PUB ${subject} ${wireBytes.byteLength}\r\n`);
        const trailer = te.encode('\r\n');
        const packet = new Uint8Array(header.byteLength + wireBytes.byteLength + trailer.byteLength);
        packet.set(header, 0);
        packet.set(wireBytes, header.byteLength);
        packet.set(trailer, header.byteLength + wireBytes.byteLength);
        // Never send an abandoned call or move it to a replacement socket.
        if (cancelled()) return;
        if (this.disposed || this.ws !== socket || socket.readyState !== WebSocket.OPEN) {
            throw new RelayInterruptedError();
        }
        socket.send(packet);
        this.unheardBytes += packet.byteLength;
        const entry = this.pending.get(String(payload.req_id));
        if (entry && packet.byteLength <= MAX_REPEATED_PACKET_BYTES) entry.sent = { packet, at: Date.now(), repeats: 0 };
        // Someone waits for what this brings, so do not leave a silent relay for the usual time.
        this.pingAt = Math.min(this.pingAt, this.heardAt + 5000);
    }

    async sendMobileHello(activeConversationId?: string): Promise<void> {
        await this.publishEncrypted(`nola.r.${this.pairing.roomId}.cmd`, this.hello(activeConversationId));
    }

    private async onWsMessage(raw: unknown) {
        this.heard();
        const chunk = raw instanceof ArrayBuffer ? new Uint8Array(raw) : te.encode(String(raw));
        this.natsBuf = this.natsBuf.byteLength === 0 ? chunk : concatBytes(this.natsBuf, chunk);
        while (true) {
            const crlf = findCrlf(this.natsBuf);
            if (crlf < 0) break;
            const line = td.decode(this.natsBuf.subarray(0, crlf));
            if (line === 'PING') {
                this.natsBuf = this.natsBuf.subarray(crlf + 2);
                this.sendRaw('PONG\r\n');
                continue;
            }
            if (line === 'PONG' || line === '+OK' || line.startsWith('INFO ')) {
                this.natsBuf = this.natsBuf.subarray(crlf + 2);
                continue;
            }
            if (line.startsWith('-ERR ')) {
                this.natsBuf = this.natsBuf.subarray(crlf + 2);
                this.lastError = line.slice(5);
                this.emitStatus();
                continue;
            }
            if (line.startsWith('MSG ')) {
                const parts = line.slice(4).trim().split(/\s+/);
                const subject = parts[0] ?? '';
                const byteLen = Number(parts[parts.length - 1]);
                if (!Number.isFinite(byteLen) || byteLen < 0) {
                    this.natsBuf = this.natsBuf.subarray(crlf + 2);
                    continue;
                }
                const needed = crlf + 2 + byteLen + 2;
                if (this.natsBuf.byteLength < needed) break;
                const payload = this.natsBuf.slice(crlf + 2, crlf + 2 + byteLen);
                this.natsBuf = this.natsBuf.subarray(needed);
                this.inboundChain = this.inboundChain
                    .then(() => this.handleNatsPayload(subject, payload))
                    .catch(() => {});
                continue;
            }
            this.natsBuf = this.natsBuf.subarray(crlf + 2);
        }
    }

    private acceptInboundSeq(seq: number): boolean {
        if (!Number.isSafeInteger(seq) || seq <= 0) return false;
        if (this.rxSeenSet.has(seq)) return false;
        if (this.rxHighest > 256 && seq <= this.rxHighest - 256) return false;
        if (seq > this.rxHighest) this.rxHighest = seq;
        if (this.rxSeen.length >= 256) {
            const evicted = this.rxSeen.shift();
            if (evicted !== undefined) this.rxSeenSet.delete(evicted);
        }
        this.rxSeen.push(seq);
        this.rxSeenSet.add(seq);
        return true;
    }

    private async handleNatsPayload(subject: string, rawBytes: Uint8Array) {
        if (!this.sessionKey) return;
        let frame: RelayEncryptedFrame;
        try {
            frame = JSON.parse(td.decode(rawBytes));
        } catch { return; }
        let msg: Record<string, unknown>;
        try {
            const plain = await openRelayFrame(this.sessionKey, subject, frame);
            if (!this.acceptInboundSeq(frame.seq)) return;
            msg = JSON.parse(td.decode(plain));
        } catch { return; }

        const kind = String(msg.kind ?? '');
        if (kind === 'state.snapshot') {
            this.hostAnswered?.();
            if (typeof window !== 'undefined') {
                window.dispatchEvent(new CustomEvent(relaySnapshotEvent, { detail: msg }));
            }
            return;
        }
        const reqId = typeof msg.req_id === 'string' ? msg.req_id : '';
        if (!reqId) return;
        const entry = this.pending.get(reqId);
        if (!entry) return;

        // SSE callers can also receive ordinary JSON (including errors),
        // empty 204s and chunked responses. Only close a live stream on end,
        // cancel or transport failure, never just because headers arrived.
        try {
            if (kind === 'http.response' || kind === 'http.response_chunk') {
                const bytes = typeof msg.body_b64 === 'string' ? base64StdDecode(msg.body_b64) : new Uint8Array(0);
                let body = bytes;
                if (kind === 'http.response_chunk') {
                    const idx = Number(msg.chunk_index);
                    const total = Number(msg.total_chunks);
                    if (!Number.isInteger(idx) || !Number.isInteger(total) || idx < 0 || idx >= total || total > 64
                        || bytes.byteLength > 512 * 1024 || entry.totalChunks !== undefined && entry.totalChunks !== total) {
                        throw new Error('Invalid relay response chunk');
                    }
                    entry.totalChunks = total;
                    entry.chunks ??= new Map();
                    if (idx === 0) {
                        entry.chunkStatus = Number(msg.status ?? 200);
                        entry.chunkHeaders = (msg.headers as Record<string, string>) ?? {};
                    }
                    entry.chunks.set(idx, bytes);
                    if (entry.chunks.size < total) return;
                    body = concatBytesInOrder(entry.chunks);
                }
                const status = entry.chunkStatus ?? Number(msg.status ?? 200);
                const headers = new Headers(entry.chunkHeaders ?? (msg.headers as Record<string, string>));
                if (msg.blocks_v1 != null) {
                    if (entry.cacheKey) this.bases.delete(entry.cacheKey);
                    body = await restoreBlocks(entry.base, msg.blocks_v1 as Record<string, unknown>, body);
                }
                if (status === 200 && entry.cacheKey) {
                    void this.remember(entry.cacheKey, body).catch(() => { /* Cache is optional. */ });
                }
                const empty = status === 204 || status === 205 || status === 304;
                entry.resolve(new Response(empty ? null : body as BodyInit, { status, headers }));
                this.finishRequest(reqId);
            } else if (entry.kind === 'stream') {
                if (kind === 'http.stream_start') {
                    clearTimeout(entry.timer);
                    const stream = new ReadableStream<Uint8Array>({
                        start: ctrl => { entry.controller = ctrl; },
                        cancel: () => this.cancelRequest(reqId),
                    });
                    entry.resolve(new Response(stream, {
                        status: Number(msg.status ?? 200),
                        headers: new Headers((msg.headers as Record<string, string>) ?? {}),
                    }));
                } else if (kind === 'http.stream_chunk' && entry.controller) {
                    if (typeof msg.data_b64 === 'string' && msg.data_b64) entry.controller.enqueue(base64StdDecode(msg.data_b64));
                } else if (kind === 'http.stream_end' && entry.controller) {
                    entry.controller.close();
                    this.finishRequest(reqId);
                }
            }
        } catch (error) {
            this.finishRequest(reqId, error instanceof Error ? error : new Error('Invalid relay response'));
        }
    }

    async apiResponse(path: string, options: RequestInit = {}): Promise<Response> {
        try { return await this.exchange(path, options); }
        catch (error) {
            // A read that a dropped connection cut off is asked once more on the next one.
            // Anything else may have been carried out already.
            if (this.disposed || !(error instanceof RelayInterruptedError) || (options.method ?? 'GET').toUpperCase() !== 'GET') throw error;
            return this.exchange(path, options);
        }
    }

    private async exchange(path: string, options: RequestInit): Promise<Response> {
        const method = (options.method ?? 'GET').toUpperCase();
        const headers: Record<string, string> = {};
        if (options.headers) {
            new Headers(options.headers).forEach((v, k) => { headers[k] = v; });
        }
        const accept = (headers['accept'] ?? headers['Accept'] ?? '').toLowerCase();
        const wantsStream = accept.includes('text/event-stream')
            || (method === 'POST' && /^\/api\/chat\/conversations\/[^/]+\/messages(?:\?|$)/.test(path))
            || (method === 'GET' && /^\/api\/chat\/conversations\/[^/]+\/tasks\/events(?:\?|$)/.test(path));

        let bodyB64: string | null = null;
        if (typeof options.body === 'string') {
            bodyB64 = base64StdEncode(te.encode(options.body));
        } else if (options.body instanceof Uint8Array) {
            bodyB64 = base64StdEncode(options.body);
        } else if (options.body instanceof ArrayBuffer) {
            bodyB64 = base64StdEncode(new Uint8Array(options.body));
        }

        const cleanPath = path.split('?', 1)[0] ?? path;
        const normalizedPath = cleanPath.startsWith('/api/mobile/') ? `/api/${cleanPath.slice('/api/mobile/'.length)}` : cleanPath;
        const isApprove = normalizedPath === '/api/chat/agent/v2/device-tool'
            || (normalizedPath.startsWith('/api/chat/conversations/')
                && (normalizedPath.endsWith('/permission')
                    || normalizedPath.endsWith('/user-input')
                    || normalizedPath.endsWith('/device-tool')
                    || normalizedPath.includes('/approvals/')
                    || normalizedPath.includes('/questions/')));
        const subject = isApprove
            ? `nola.r.${this.pairing.roomId}.approve`
            : `nola.r.${this.pairing.roomId}.cmd`;
        const reqId = (typeof crypto !== 'undefined' && crypto.randomUUID) ? crypto.randomUUID() : `${Date.now()}-${Math.random()}`;

        const cacheKey = !wantsStream && method === 'GET' && path.length <= 2048 &&
            /^\/api\/chat\/conversations\/[^/]+\/(messages|runtime-snapshot)(?:\?|$)/.test(path) ? path : undefined;
        const base = cacheKey ? this.bases.get(cacheKey) : undefined;
        return new Promise<Response>((resolve, reject) => {
            const onAbort = () => this.cancelRequest(reqId, new DOMException('The operation was aborted.', 'AbortError'));
            const timer = setTimeout(() => this.cancelRequest(reqId, new RelayUnavailableError(`Relay request timeout: ${method} ${path}`)),
                wantsStream ? 30_000 : 60_000);
            this.pending.set(reqId, {
                cacheKey, base,
                kind: wantsStream ? 'stream' : 'unary',
                resolve,
                reject,
                timer,
                detach: () => options.signal?.removeEventListener('abort', onAbort),
            });
            if (options.signal?.aborted) {
                this.finishRequest(reqId, new DOMException('The operation was aborted.', 'AbortError'));
                return;
            }
            options.signal?.addEventListener('abort', onAbort, { once: true });
            void this.publishEncrypted(subject, {
                kind: 'http.request',
                req_id: reqId,
                method,
                path,
                headers,
                body_b64: bodyB64,
                blocks_v1: base?.tags,
                stream: wantsStream,
            }).catch(err => {
                this.finishRequest(reqId, err instanceof Error ? err : new Error(String(err)));
            });
        });
    }

    dispose() {
        this.disposed = true;
        this.bases.clear();
        clearTimeout(this.reconnectTimer);
        this.reconnectTimer = undefined;
        this.cancelHandshake?.();
        this.cancelHandshake = undefined;
        const socket = this.ws;
        if (socket) this.onWsClosed(socket);
        else for (const id of [...this.pending.keys()]) this.finishRequest(id, new Error('Relay client disconnected'));
        clearInterval(this.pingTimer);
        clearInterval(this.probeTimer);
        if (typeof document !== 'undefined') {
            document.removeEventListener('visibilitychange', this.onVisibilityChange);
            window.removeEventListener('online', this.onVisibilityChange);
        }
        try { socket?.close(); } catch { /* ignore */ }
        this.ws = undefined;
        this.connected = false;
        this.emitStatus();
    }
}

function concatBytesInOrder(chunks: Map<number, Uint8Array>) {
    let size = 0;
    for (const chunk of chunks.values()) size += chunk.byteLength;
    const full = new Uint8Array(size);
    let offset = 0;
    for (let i = 0; i < chunks.size; i++) {
        const part = chunks.get(i)!;
        full.set(part, offset);
        offset += part.byteLength;
    }
    return full;
}

function concatBytes(a: Uint8Array, b: Uint8Array): Uint8Array {
    if (a.byteLength === 0) return b;
    const out = new Uint8Array(a.byteLength + b.byteLength);
    out.set(a, 0);
    out.set(b, a.byteLength);
    return out;
}

function findCrlf(buf: Uint8Array): number {
    for (let i = 0; i + 1 < buf.byteLength; i++) {
        if (buf[i] === 13 && buf[i + 1] === 10) return i;
    }
    return -1;
}

let activeClient: WebRelayClient | null = null;
let transportRevision = 0;

// An opaque generation keeps late requests from a previously paired Host
// out of the new Host's availability state. No device identity is exposed.
export function relayTransportRevision(): number {
    return transportRevision;
}

export type RelayInvitation = {
    id: string;
    expiresAt: number;
    verify: (signal: AbortSignal) => Promise<void>;
};

function savedPairing(): PersistedRelayPairing | null {
    try {
        const raw = sessionStorage.getItem(SESSION_STORAGE_KEY);
        if (!raw) return null;
        const saved: PersistedRelayPairing = JSON.parse(raw);
        const ticket = parseCapTicketPayload(saved.capTicket);
        if (saved.proto === RELAY_PROTO_VERSION && saved.role === 'mobile' && ticket.role === 'mobile'
            && ticket.room_id === saved.roomId && ticket.device_id === saved.deviceId
            && ticket.exp * 1000 > Date.now() && validRelays(saved.relays)) return saved;
    } catch { /* unavailable or stale tab storage */ }
    return null;
}

function activate(client: WebRelayClient) {
    if (history.state?.nolaRelayReview) {
        const state = {...history.state};
        delete state.nolaRelayReview;
        history.replaceState(state, '');
    }
    activeClient?.dispose();
    ++transportRevision;
    activeClient = client;
    try { sessionStorage.setItem(SESSION_STORAGE_KEY, JSON.stringify(client.pairing)); }
    catch { /* Private browsing can still use the live connection. */ }
}

export function isRelayInvitationFragment(hash: string): boolean {
    const fields = new URLSearchParams(hash.slice(1));
    return fields.has('ct') || fields.has('psk') || fields.has('wt') || fields.has('v') && fields.has('r');
}

// A previous tab session is only a candidate. It must pass the same live
// authenticated host check as a new invitation before mounting the app.
export function previousRelayInvitation(): RelayInvitation | undefined {
    const previous = savedPairing();
    return previous?.clientKemSecret ? reviewPairing(previous) : undefined;
}

function reviewPairing(candidate: PersistedRelayPairing): RelayInvitation {
    const expiresAt = parseCapTicketPayload(candidate.capTicket).exp * 1000;
    return {
        id: candidate.deviceId.slice(-6).toUpperCase(),
        expiresAt,
        async verify(signal) {
            signal.throwIfAborted();
            if (expiresAt <= Date.now()) throw new Error('Expired invitation');
            const client = new WebRelayClient(candidate);
            const cancel = () => client.dispose();
            signal.addEventListener('abort', cancel, { once: true });
            try {
                const response = await client.apiResponse('/api/web/session', { signal });
                const session = response.ok && settingsSession(await response.json());
                if (!session || !session.authenticated || session.transportIngress !== 'relay') throw new Error('Host unavailable');
                signal.throwIfAborted();
                if (expiresAt <= Date.now()) throw new Error('Expired invitation');
                activate(client);
            } catch (error) {
                client.dispose();
                throw error;
            } finally {
                signal.removeEventListener('abort', cancel);
            }
        },
    };
}

// Scrub even expired or malformed invitation fragments before routing. A new
// invitation never replaces the user's working session before they confirm.
export function bootstrapRelayFromLocationHash(): RelayInvitation | 'invalid' | 'closed' | 'cancelled' | null {
    if (typeof window === 'undefined') return null;
    const hash = location.hash;
    if (isRelayInvitationFragment(hash)) {
        const previous = savedPairing();
        // Reloading the scrubbed review page must not silently reconnect the
        // previous computer. Only the review flag belongs in browser history.
        const state = previous ? {...history.state, nolaRelayReview: true} : history.state;
        history.replaceState(state, '', location.pathname + location.search);
        let pairing: PersistedRelayPairing | null;
        try { pairing = parsePairingFromHash(hash); } catch { return 'invalid'; }
        if (!pairing) return 'invalid';
        if (previous?.capTicket === pairing.capTicket && previous.desktopKemPkB64 === pairing.desktopKemPkB64
            && previous.pairPskB64 === pairing.pairPskB64) pairing.clientKemSecret = previous.clientKemSecret;
        return reviewPairing(pairing);
    }
    if (hash === '#relay-closed') {
        history.replaceState(history.state, '', location.pathname + location.search);
        return 'closed';
    }
    const saved = savedPairing();
    if (saved) {
        if (history.state?.nolaRelayReview) return 'cancelled';
        ++transportRevision;
        activeClient = new WebRelayClient(saved);
        void activeClient.ensureConnected().catch(() => {});
    } else {
        try {
            if (sessionStorage.getItem(SESSION_STORAGE_KEY)) {
                sessionStorage.removeItem(SESSION_STORAGE_KEY);
                return 'invalid';
            }
        } catch { /* No saved relay session. */ }
    }
    return null;
}

export function isRelayTransportActive(): boolean {
    return activeClient !== null;
}

export function getRelayTransportStatus(): RelayTransportStatus | null {
    return activeClient ? activeClient.status() : null;
}

export function disconnectRelayTransport(): void {
    activeClient?.dispose();
    if (activeClient) ++transportRevision;
    activeClient = null;
    try { sessionStorage.removeItem(SESSION_STORAGE_KEY); } catch { /* ignore */ }
}

export async function relayApiResponse(path: string, options: RequestInit = {}): Promise<Response> {
    if (!activeClient) throw new Error('Relay transport is not active');
    return activeClient.apiResponse(path, options);
}
