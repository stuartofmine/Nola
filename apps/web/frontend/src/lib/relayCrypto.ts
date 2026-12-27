// SPDX-License-Identifier: AGPL-3.0-only
// RFC-002 WebCrypto E2EE primitives with pure-TS RFC 7748 X25519 fallback for pre-Safari 17.4 iOS.

export const RELAY_PROTO_VERSION = 1;
const COMPRESS_THRESHOLD_BYTES = 512;
const MAX_DECOMPRESSED_BYTES = 8 * 1024 * 1024;
const BASE32_ALPHABET = 'abcdefghijklmnopqrstuvwxyz234567';
const te = new TextEncoder();

export function base64UrlEncode(bytes: Uint8Array): string {
    let bin = '';
    for (let i = 0; i < bytes.length; i++) bin += String.fromCharCode(bytes[i]);
    return btoa(bin).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/g, '');
}

export function base64UrlDecode(str: string): Uint8Array {
    const padded = str.trim().replace(/-/g, '+').replace(/_/g, '/') + '='.repeat((4 - (str.trim().length % 4)) % 4);
    const bin = atob(padded);
    const out = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out;
}

export function base64StdEncode(bytes: Uint8Array): string {
    let bin = '';
    for (let i = 0; i < bytes.length; i++) bin += String.fromCharCode(bytes[i]);
    return btoa(bin);
}

export function base64StdDecode(str: string): Uint8Array {
    const bin = atob(str.trim());
    const out = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out;
}

export function base32LowerNoPadDecode(input: string): Uint8Array {
    const out: number[] = [];
    let buffer = 0;
    let bits = 0;
    for (let i = 0; i < input.length; i++) {
        const idx = BASE32_ALPHABET.indexOf(input[i]);
        if (idx < 0) throw new Error('Invalid base32 character in room_id');
        buffer = (buffer << 5) | idx;
        bits += 5;
        if (bits >= 8) {
            bits -= 8;
            out.push((buffer >> bits) & 0xff);
        }
    }
    if (bits > 0 && (buffer & ((1 << bits) - 1)) !== 0) {
        throw new Error('Non-zero trailing base32 bits');
    }
    return new Uint8Array(out);
}

// --- Pure-TS RFC 7748 X25519 Montgomery Ladder Fallback (pre-Safari 17.4 compatibility) ---
const P = (1n << 255n) - 19n;
const A24 = 121665n;

function modP(x: bigint): bigint {
    const r = x % P;
    return r >= 0n ? r : r + P;
}

function powP(base: bigint, exp: bigint): bigint {
    let result = 1n;
    let b = modP(base);
    let e = exp;
    while (e > 0n) {
        if ((e & 1n) === 1n) result = (result * b) % P;
        b = (b * b) % P;
        e >>= 1n;
    }
    return result;
}

function decodeLE25519(bytes: Uint8Array): bigint {
    let v = 0n;
    for (let i = 31; i >= 0; i--) {
        const b = i === 31 ? (bytes[i] & 0x7f) : bytes[i];
        v = (v << 8n) | BigInt(b);
    }
    return v;
}

function decodeScalar25519(bytes: Uint8Array): bigint {
    const c = new Uint8Array(bytes);
    c[0] &= 248;
    c[31] &= 127;
    c[31] |= 64;
    let v = 0n;
    for (let i = 31; i >= 0; i--) v = (v << 8n) | BigInt(c[i]);
    return v;
}

function encodeLE25519(n: bigint): Uint8Array {
    let v = modP(n);
    const out = new Uint8Array(32);
    for (let i = 0; i < 32; i++) {
        out[i] = Number(v & 0xffn);
        v >>= 8n;
    }
    return out;
}

export function x25519Fallback(scalarBytes: Uint8Array, uBytes: Uint8Array): Uint8Array {
    const k = decodeScalar25519(scalarBytes);
    const u = decodeLE25519(uBytes);
    let x1 = u;
    let x2 = 1n;
    let z2 = 0n;
    let x3 = u;
    let z3 = 1n;
    let swap = 0n;
    for (let t = 254; t >= 0; t--) {
        const kt = (k >> BigInt(t)) & 1n;
        swap ^= kt;
        if (swap === 1n) {
            [x2, x3] = [x3, x2];
            [z2, z3] = [z3, z2];
        }
        swap = kt;
        const A = modP(x2 + z2);
        const AA = modP(A * A);
        const B = modP(x2 - z2);
        const BB = modP(B * B);
        const E = modP(AA - BB);
        const C = modP(x3 + z3);
        const D = modP(x3 - z3);
        const DA = modP(D * A);
        const CB = modP(C * B);
        x3 = modP((DA + CB) * (DA + CB));
        z3 = modP(x1 * modP((DA - CB) * (DA - CB)));
        x2 = modP(AA * BB);
        z2 = modP(E * modP(AA + modP(A24 * E)));
    }
    if (swap === 1n) {
        [x2, x3] = [x3, x2];
        [z2, z3] = [z3, z2];
    }
    const invZ2 = powP(z2, P - 2n);
    return encodeLE25519(modP(x2 * invZ2));
}

const X25519_BASEPOINT = new Uint8Array(32);
X25519_BASEPOINT[0] = 9;

export interface RelayX25519Keypair {
    publicKeyRaw: Uint8Array;
    usingFallback: boolean;
    exportSecret(): Promise<{ kind: 'pkcs8' | 'raw'; b64: string }>;
    deriveShared(peerPubRaw: Uint8Array): Promise<Uint8Array>;
}

export async function generateX25519Keypair(
    savedSecret?: { kind: 'pkcs8' | 'raw'; b64: string; pubB64: string },
): Promise<RelayX25519Keypair> {
    const forceFallback = (globalThis as Record<string, unknown>).__NOLA_FORCE_FALLBACK_X25519 === true;
    if (savedSecret && savedSecret.kind === 'raw') {
        const sk = base64UrlDecode(savedSecret.b64);
        const pk = x25519Fallback(sk, X25519_BASEPOINT);
        return {
            publicKeyRaw: pk,
            usingFallback: true,
            async exportSecret() { return { kind: 'raw', b64: base64UrlEncode(sk) }; },
            async deriveShared(peerPubRaw: Uint8Array): Promise<Uint8Array> {
                return x25519Fallback(sk, peerPubRaw);
            },
        };
    }
    if (!forceFallback && typeof crypto !== 'undefined' && crypto.subtle) {
        try {
            if (savedSecret && savedSecret.kind === 'pkcs8') {
                const priv = await crypto.subtle.importKey(
                    'pkcs8',
                    base64UrlDecode(savedSecret.b64) as BufferSource,
                    { name: 'X25519' },
                    true,
                    ['deriveBits'],
                );
                const rawPub = base64UrlDecode(savedSecret.pubB64);
                return {
                    publicKeyRaw: rawPub,
                    usingFallback: false,
                    async exportSecret() { return { kind: 'pkcs8', b64: savedSecret.b64 }; },
                    async deriveShared(peerPubRaw: Uint8Array): Promise<Uint8Array> {
                        const peerKey = await crypto.subtle.importKey('raw', peerPubRaw as BufferSource, { name: 'X25519' }, false, []);
                        const bits = await crypto.subtle.deriveBits({ name: 'X25519', public: peerKey }, priv, 256);
                        return new Uint8Array(bits);
                    },
                };
            }
            const pair = (await crypto.subtle.generateKey({ name: 'X25519' }, true, ['deriveBits'])) as CryptoKeyPair;
            const rawPub = new Uint8Array(await crypto.subtle.exportKey('raw', pair.publicKey));
            const pkcs8 = new Uint8Array(await crypto.subtle.exportKey('pkcs8', pair.privateKey));
            if (rawPub.length === 32) {
                const pkcs8B64 = base64UrlEncode(pkcs8);
                return {
                    publicKeyRaw: rawPub,
                    usingFallback: false,
                    async exportSecret() { return { kind: 'pkcs8', b64: pkcs8B64 }; },
                    async deriveShared(peerPubRaw: Uint8Array): Promise<Uint8Array> {
                        const peerKey = await crypto.subtle.importKey('raw', peerPubRaw as BufferSource, { name: 'X25519' }, false, []);
                        const bits = await crypto.subtle.deriveBits({ name: 'X25519', public: peerKey }, pair.privateKey, 256);
                        return new Uint8Array(bits);
                    },
                };
            }
        } catch {
            // Fall through to pure-TS RFC 7748 X25519 (pre-Safari 17.4 iOS).
        }
    }
    const sk = new Uint8Array(32);
    crypto.getRandomValues(sk);
    const pk = x25519Fallback(sk, X25519_BASEPOINT);
    return {
        publicKeyRaw: pk,
        usingFallback: true,
        async exportSecret() { return { kind: 'raw', b64: base64UrlEncode(sk) }; },
        async deriveShared(peerPubRaw: Uint8Array): Promise<Uint8Array> {
            return x25519Fallback(sk, peerPubRaw);
        },
    };
}

export async function deriveRelaySessionKey(
    sharedEcdh: Uint8Array,
    pairPsk: Uint8Array,
    desktopSignPk: Uint8Array,
): Promise<CryptoKey> {
    if (sharedEcdh.length !== 32 || sharedEcdh.every(b => b === 0)) {
        throw new Error('Rejected low-order X25519 shared secret');
    }
    const ikm = new Uint8Array(64);
    ikm.set(sharedEcdh, 0);
    ikm.set(pairPsk, 32);
    const baseKey = await crypto.subtle.importKey('raw', ikm as BufferSource, 'HKDF', false, ['deriveKey']);
    return crypto.subtle.deriveKey(
        {
            name: 'HKDF',
            hash: 'SHA-256',
            salt: desktopSignPk as BufferSource,
            info: te.encode('nola-relay-e2ee-v1') as BufferSource,
        },
        baseKey,
        { name: 'AES-GCM', length: 256 },
        false,
        ['encrypt', 'decrypt'],
    );
}

async function maybeCompressDeflateRaw(plaintext: Uint8Array): Promise<{ comp: 'none' | 'deflate-raw'; data: Uint8Array }> {
    if (plaintext.length <= COMPRESS_THRESHOLD_BYTES || typeof CompressionStream === 'undefined') {
        return { comp: 'none', data: plaintext };
    }
    try {
        const cs = new CompressionStream('deflate-raw');
        const writer = cs.writable.getWriter();
        const writeTask = writer.write(plaintext as BufferSource).then(() => writer.close());
        const [buf] = await Promise.all([new Response(cs.readable).arrayBuffer(), writeTask]);
        const compressed = new Uint8Array(buf);
        if (compressed.length < plaintext.length) {
            return { comp: 'deflate-raw', data: compressed };
        }
    } catch {
        // Fallback to uncompressed when deflate-raw is unavailable.
    }
    return { comp: 'none', data: plaintext };
}

async function decompressDeflateRaw(data: Uint8Array): Promise<Uint8Array> {
    if (typeof DecompressionStream === 'undefined') {
        throw new Error('DecompressionStream deflate-raw unavailable');
    }
    const ds = new DecompressionStream('deflate-raw');
    const writer = ds.writable.getWriter();
    const writeTask = writer.write(data as BufferSource).then(() => writer.close());
    writeTask.catch(() => {});
    const reader = ds.readable.getReader();
    const chunks: Uint8Array[] = [];
    let total = 0;
    while (true) {
        const { done, value } = await reader.read();
        if (done) break;
        total += value.byteLength;
        if (total > MAX_DECOMPRESSED_BYTES) {
            await reader.cancel();
            throw new Error('Decompressed relay frame exceeds 8 MiB limit');
        }
        chunks.push(value);
    }
    await writeTask;
    const out = new Uint8Array(total);
    let offset = 0;
    for (const c of chunks) {
        out.set(c, offset);
        offset += c.byteLength;
    }
    return out;
}

export interface RelayEncryptedFrame {
    proto: number;
    room_id: string;
    role: string;
    sender_id: string;
    kem_pk?: string;
    seq: number;
    comp: 'none' | 'deflate-raw';
    nonce: string;
    ct: string;
}

function buildFrameAad(proto: number, roomId: string, role: string, senderId: string, subject: string, seq: number): Uint8Array {
    return te.encode(`nola-relay-aad-v1\n${proto}\n${roomId}\n${role}\n${senderId}\n${subject}\n${seq}`);
}

export async function sealRelayFrame(
    sessionKey: CryptoKey,
    roomId: string,
    role: string,
    senderId: string,
    kemPkB64: string,
    subject: string,
    seq: number,
    plaintext: Uint8Array,
): Promise<RelayEncryptedFrame> {
    const { comp, data } = await maybeCompressDeflateRaw(plaintext);
    const nonce = new Uint8Array(12);
    crypto.getRandomValues(nonce);
    const aad = buildFrameAad(RELAY_PROTO_VERSION, roomId, role, senderId, subject, seq);
    const encrypted = new Uint8Array(
        await crypto.subtle.encrypt(
            { name: 'AES-GCM', iv: nonce as BufferSource, additionalData: aad as BufferSource },
            sessionKey,
            data as BufferSource,
        ),
    );
    return {
        proto: RELAY_PROTO_VERSION,
        room_id: roomId,
        role,
        sender_id: senderId,
        kem_pk: kemPkB64,
        seq,
        comp,
        nonce: base64UrlEncode(nonce),
        ct: base64UrlEncode(encrypted),
    };
}

export async function openRelayFrame(
    sessionKey: CryptoKey,
    subject: string,
    frame: RelayEncryptedFrame,
): Promise<Uint8Array> {
    if (frame.proto !== RELAY_PROTO_VERSION) {
        throw new Error(`Unsupported relay frame proto ${frame.proto}`);
    }
    const nonce = base64UrlDecode(frame.nonce);
    const ct = base64UrlDecode(frame.ct);
    const aad = buildFrameAad(frame.proto, frame.room_id, frame.role, frame.sender_id, subject, frame.seq);
    const decrypted = new Uint8Array(
        await crypto.subtle.decrypt(
            { name: 'AES-GCM', iv: nonce as BufferSource, additionalData: aad as BufferSource },
            sessionKey,
            ct as BufferSource,
        ),
    );
    if (frame.comp === 'deflate-raw') {
        return decompressDeflateRaw(decrypted);
    }
    return decrypted;
}
