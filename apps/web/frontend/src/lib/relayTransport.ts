// SPDX-License-Identifier: Apache-2.0
// RFC-002 Static PWA RelayTransport Adapter (app.nola.top):
// - Immediately scrubs #fragment pairing secrets via history.replaceState
// - Ordered single-relay failover (r1 -> r2 -> r3, 3s timeout + 0-500ms jitter)
// - 5-min background probe of higher-priority relays when degraded & idle
// - visibilitychange lock-screen unlock catch-up via mobile.hello(last_seq)
// - Transparently tunnels standard V2 HTTP & SSE calls through apiResponse()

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

const DEFAULT_PUBLIC_RELAYS = [
    'wss://r1.relay.nola.top/ws',
    'wss://r2.relay.nola.top/ws',
    'wss://r3.relay.nola.top/ws',
];
const SESSION_STORAGE_KEY = 'nola.relay.session.v1';
const CONNECT_TIMEOUT_MS = 3000;
const DEFAULT_FAILBACK_PROBE_MS = 5 * 60 * 1000;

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

function parseCapTicketPayload(ticket: string): { room_id: string; role: string; device_id: string; exp: number } {
    const [payloadB64] = ticket.split('.');
    if (!payloadB64) throw new Error('Invalid cap_ticket');
    const raw = td.decode(base64UrlDecode(payloadB64));
    return JSON.parse(raw);
}

function parsePairingFromHash(hash: string): PersistedRelayPairing | null {
    const raw = hash.startsWith('#') ? hash.slice(1) : hash;
    if (!raw || !raw.includes('r=') || !raw.includes('ct=') || !raw.includes('psk=')) return null;
    const params = new URLSearchParams(raw);
    const v = Number(params.get('v'));
    const r = params.get('r')?.trim() ?? '';
    const ct = params.get('ct')?.trim() ?? '';
    const pk = params.get('pk')?.trim() ?? '';
    const psk = params.get('psk')?.trim() ?? '';
    if (v !== RELAY_PROTO_VERSION || r.length !== 52 || !ct || !pk || !psk) return null;
    const payload = parseCapTicketPayload(ct);
    if (payload.room_id !== r || payload.role !== 'mobile' || !payload.device_id) return null;
    const relaysParam = params.get('relays')?.trim() ?? 'default';
    let relays: string[];
    if (!relaysParam || relaysParam === 'default') {
        relays = [...DEFAULT_PUBLIC_RELAYS];
    } else {
        const decoded = td.decode(base64UrlDecode(relaysParam));
        relays = decoded.split(',').map(s => s.trim()).filter(Boolean);
        if (!relays.length) return null;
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

interface PendingUnary {
    kind: 'unary';
    resolve: (res: Response) => void;
    reject: (err: Error) => void;
    timer: ReturnType<typeof setTimeout>;
    chunks?: Map<number, Uint8Array>;
    totalChunks?: number;
    chunkStatus?: number;
    chunkHeaders?: Record<string, string>;
}

interface PendingStream {
    kind: 'stream';
    resolve: (res: Response) => void;
    reject: (err: Error) => void;
    timer: ReturnType<typeof setTimeout>;
    controller?: ReadableStreamDefaultController<Uint8Array>;
    started: boolean;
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
    private txSeq = 1;
    private lastError: string | null = null;
    private disposed = false;
    private connectPromise?: Promise<void>;
    private pending = new Map<string, PendingUnary | PendingStream>();
    private inboundChain: Promise<void> = Promise.resolve();
    private probeTimer?: ReturnType<typeof setInterval>;
    private pingTimer?: ReturnType<typeof setInterval>;

    constructor(pairing: PersistedRelayPairing) {
        this.pairing = pairing;
        if (typeof document !== 'undefined') {
            document.addEventListener('visibilitychange', this.onVisibilityChange);
        }
    }

    private onVisibilityChange = () => {
        if (!this.disposed && !document.hidden) {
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
            try {
                sessionStorage.setItem(SESSION_STORAGE_KEY, JSON.stringify(this.pairing));
            } catch { /* ignore private mode quota */ }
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
                this.activeRelayIndex = idx;
                this.connected = true;
                this.lastError = null;
                this.emitStatus();
                this.startTimers();
                void this.sendMobileHello();
                return;
            } catch (err) {
                lastErr = err instanceof Error ? err.message : String(err);
                this.lastError = lastErr;
            }
        }
        this.connected = false;
        this.emitStatus();
        throw new Error(lastErr);
    }

    private connectSingle(idx: number, wsUrl: string, authToken: string): Promise<void> {
        return new Promise((resolve, reject) => {
            let settled = false;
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
                this.ws = ws;
                this.natsBuf = localBuf;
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
        this.pingTimer = setInterval(() => {
            if (this.connected && this.ws?.readyState === WebSocket.OPEN) {
                this.sendRaw('PING\r\n');
            }
        }, 25_000);
        const probeMs = this.pairing.probeMs ?? DEFAULT_FAILBACK_PROBE_MS;
        this.probeTimer = setInterval(() => {
            if (this.disposed || !this.connected || this.activeRelayIndex === 0 || this.pending.size > 0) return;
            void this.probeHigherPriority();
        }, probeMs);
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

    private onWsClosed(ws: WebSocket) {
        if (this.ws !== ws) return;
        this.ws = undefined;
        this.connected = false;
        this.emitStatus();
        for (const [reqId, entry] of this.pending.entries()) {
            clearTimeout(entry.timer);
            if (entry.kind === 'stream' && entry.started && entry.controller) {
                try { entry.controller.error(new Error('Relay connection interrupted')); } catch { /* ignore */ }
            } else {
                entry.reject(new Error('Relay connection interrupted'));
            }
            this.pending.delete(reqId);
        }
        if (!this.disposed) {
            setTimeout(() => { void this.ensureConnected().catch(() => {}); }, 250);
        }
    }

    private sendRaw(cmd: string) {
        if (this.ws?.readyState === WebSocket.OPEN) {
            this.ws.send(te.encode(cmd));
        }
    }

    private async publishEncrypted(subject: string, payload: Record<string, unknown>): Promise<void> {
        await this.ensureConnected();
        if (!this.sessionKey) throw new Error('Relay session key not ready');
        this.txSeq = Math.max(this.txSeq + 1, Date.now() * 1000);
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
        if (!this.ws || this.ws.readyState !== WebSocket.OPEN) {
            throw new Error('Relay WebSocket not open');
        }
        this.ws.send(packet);
    }

    async sendMobileHello(activeConversationId?: string): Promise<void> {
        const subject = `nola.r.${this.pairing.roomId}.cmd`;
        await this.publishEncrypted(subject, {
            kind: 'mobile.hello',
            last_seq: this.txSeq,
            active_conversation_id: activeConversationId ?? null,
        });
    }

    private async onWsMessage(raw: unknown) {
        const chunk = raw instanceof ArrayBuffer ? new Uint8Array(raw) : te.encode(String(raw));
        this.natsBuf = concatBytes(this.natsBuf, chunk);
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

    private async handleNatsPayload(subject: string, rawBytes: Uint8Array) {
        if (!this.sessionKey) return;
        let frame: RelayEncryptedFrame;
        try {
            frame = JSON.parse(td.decode(rawBytes));
        } catch { return; }
        let msg: Record<string, unknown>;
        try {
            const plain = await openRelayFrame(this.sessionKey, subject, frame);
            msg = JSON.parse(td.decode(plain));
        } catch { return; }

        const kind = String(msg.kind ?? '');
        if (kind === 'state.snapshot') {
            if (typeof window !== 'undefined') {
                window.dispatchEvent(new CustomEvent(relaySnapshotEvent, { detail: msg }));
            }
            return;
        }
        const reqId = typeof msg.req_id === 'string' ? msg.req_id : '';
        if (!reqId) return;
        const entry = this.pending.get(reqId);
        if (!entry) return;

        if (kind === 'http.response') {
            clearTimeout(entry.timer);
            this.pending.delete(reqId);
            const status = Number(msg.status ?? 200);
            const headers = new Headers((msg.headers as Record<string, string>) ?? {});
            const bytes = typeof msg.body_b64 === 'string' && msg.body_b64 ? base64StdDecode(msg.body_b64) : new Uint8Array(0);
            entry.resolve(new Response(bytes as BodyInit, { status, headers }));
            return;
        }
        if (kind === 'http.response_chunk' && entry.kind === 'unary') {
            const idx = Number(msg.chunk_index ?? 0);
            const total = Number(msg.total_chunks ?? 1);
            if (!entry.chunks) {
                entry.chunks = new Map();
                entry.totalChunks = total;
                entry.chunkStatus = Number(msg.status ?? 200);
                entry.chunkHeaders = (msg.headers as Record<string, string>) ?? {};
            }
            const data = typeof msg.body_b64 === 'string' ? base64StdDecode(msg.body_b64) : new Uint8Array(0);
            entry.chunks.set(idx, data);
            if (entry.chunks.size >= (entry.totalChunks ?? 1)) {
                clearTimeout(entry.timer);
                this.pending.delete(reqId);
                let totalLen = 0;
                for (let i = 0; i < (entry.totalChunks ?? 1); i++) totalLen += entry.chunks.get(i)?.byteLength ?? 0;
                const full = new Uint8Array(totalLen);
                let off = 0;
                for (let i = 0; i < (entry.totalChunks ?? 1); i++) {
                    const part = entry.chunks.get(i);
                    if (part) { full.set(part, off); off += part.byteLength; }
                }
                entry.resolve(new Response(full as BodyInit, { status: entry.chunkStatus ?? 200, headers: new Headers(entry.chunkHeaders) }));
            }
            return;
        }
        if (kind === 'http.stream_start' && entry.kind === 'stream') {
            clearTimeout(entry.timer);
            entry.started = true;
            const status = Number(msg.status ?? 200);
            const headers = new Headers((msg.headers as Record<string, string>) ?? {});
            const stream = new ReadableStream<Uint8Array>({
                start: ctrl => { entry.controller = ctrl; },
                cancel: () => {
                    this.pending.delete(reqId);
                    void this.publishEncrypted(`nola.r.${this.pairing.roomId}.cmd`, { kind: 'http.abort', req_id: reqId }).catch(() => {});
                },
            });
            entry.resolve(new Response(stream, { status, headers }));
            return;
        }
        if (kind === 'http.stream_chunk' && entry.kind === 'stream') {
            const data = typeof msg.data_b64 === 'string' ? base64StdDecode(msg.data_b64) : new Uint8Array(0);
            if (data.byteLength > 0 && entry.controller) {
                try { entry.controller.enqueue(data); } catch { /* stream closed */ }
            }
            return;
        }
        if (kind === 'http.stream_end' && entry.kind === 'stream') {
            this.pending.delete(reqId);
            if (entry.controller) {
                try { entry.controller.close(); } catch { /* already closed */ }
            }
        }
    }

    async apiResponse(path: string, options: RequestInit = {}): Promise<Response> {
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

        const isApprove = path.includes('/approvals/') || path.includes('/questions/');
        const subject = isApprove
            ? `nola.r.${this.pairing.roomId}.approve`
            : `nola.r.${this.pairing.roomId}.cmd`;
        const reqId = (typeof crypto !== 'undefined' && crypto.randomUUID) ? crypto.randomUUID() : `${Date.now()}-${Math.random()}`;

        return new Promise<Response>((resolve, reject) => {
            const onAbort = () => {
                const entry = this.pending.get(reqId);
                if (entry) {
                    clearTimeout(entry.timer);
                    this.pending.delete(reqId);
                }
                void this.publishEncrypted(`nola.r.${this.pairing.roomId}.cmd`, { kind: 'http.abort', req_id: reqId }).catch(() => {});
                reject(new DOMException('The operation was aborted.', 'AbortError'));
            };
            if (options.signal?.aborted) {
                onAbort();
                return;
            }
            options.signal?.addEventListener('abort', onAbort, { once: true });

            const timer = setTimeout(() => {
                this.pending.delete(reqId);
                options.signal?.removeEventListener('abort', onAbort);
                reject(new Error(`Relay request timeout: ${method} ${path}`));
            }, wantsStream ? 30_000 : 60_000);

            if (wantsStream) {
                this.pending.set(reqId, {
                    kind: 'stream',
                    resolve: res => { options.signal?.removeEventListener('abort', onAbort); resolve(res); },
                    reject: err => { options.signal?.removeEventListener('abort', onAbort); reject(err); },
                    timer,
                    started: false,
                });
            } else {
                this.pending.set(reqId, {
                    kind: 'unary',
                    resolve: res => { options.signal?.removeEventListener('abort', onAbort); resolve(res); },
                    reject: err => { options.signal?.removeEventListener('abort', onAbort); reject(err); },
                    timer,
                });
            }

            void this.publishEncrypted(subject, {
                kind: 'http.request',
                req_id: reqId,
                method,
                path,
                headers,
                body_b64: bodyB64,
                stream: wantsStream,
            }).catch(err => {
                clearTimeout(timer);
                this.pending.delete(reqId);
                options.signal?.removeEventListener('abort', onAbort);
                reject(err instanceof Error ? err : new Error(String(err)));
            });
        });
    }

    dispose() {
        this.disposed = true;
        clearInterval(this.pingTimer);
        clearInterval(this.probeTimer);
        if (typeof document !== 'undefined') {
            document.removeEventListener('visibilitychange', this.onVisibilityChange);
        }
        try { this.ws?.close(); } catch { /* ignore */ }
        this.ws = undefined;
        this.connected = false;
        this.emitStatus();
    }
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

/**
 * Must run at startup BEFORE App.svelte mutates location.
 * Parses `#v=1&r=...&ct=...&pk=...&psk=...&relays=...`, saves to sessionStorage,
 * and IMMEDIATELY scrubs the secret fragment from the browser address bar/history.
 */
export function bootstrapRelayFromLocationHash(): boolean {
    if (typeof window === 'undefined') return false;
    let pairing: PersistedRelayPairing | null = null;
    if (window.location.hash) {
        try {
            pairing = parsePairingFromHash(window.location.hash);
        } catch {
            pairing = null;
        }
        if (pairing) {
            try {
                sessionStorage.setItem(SESSION_STORAGE_KEY, JSON.stringify(pairing));
            } catch { /* ignore private mode quota */ }
            // RFC-002 Section 3.3: immediately scrub secret #fragment from URL & history.
            window.history.replaceState(window.history.state, '', window.location.pathname + window.location.search);
        }
    }
    if (!pairing) {
        try {
            const saved = sessionStorage.getItem(SESSION_STORAGE_KEY);
            if (saved) pairing = JSON.parse(saved) as PersistedRelayPairing;
        } catch {
            pairing = null;
        }
    }
    if (!pairing) return false;
    activeClient?.dispose();
    activeClient = new WebRelayClient(pairing);
    void activeClient.ensureConnected().catch(() => {});
    return true;
}

export function isRelayTransportActive(): boolean {
    return activeClient !== null;
}

export function getRelayTransportStatus(): RelayTransportStatus | null {
    return activeClient ? activeClient.status() : null;
}

export function disconnectRelayTransport(): void {
    activeClient?.dispose();
    activeClient = null;
    try { sessionStorage.removeItem(SESSION_STORAGE_KEY); } catch { /* ignore */ }
}

export async function relayApiResponse(path: string, options: RequestInit = {}): Promise<Response> {
    if (!activeClient) throw new Error('Relay transport is not active');
    return activeClient.apiResponse(path, options);
}
