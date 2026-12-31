import type { V2Attachment, V2Expert } from './v2Chat';

type Draft = { text: string; attachments: V2Attachment[]; experts: V2Expert[]; updatedAtMs?: number };
type FileRef = { id: string; key: number[]; iv: number[] };
const prefix = 'nola-draft-v2:';
const cacheName = 'nola-anonymous-draft-v1';
const fileUrl = (id: string) => location.origin + '/.nola-draft/' + encodeURIComponent(id);

// Only ciphertext enters the origin-wide cache. Each file has its own key,
// held with the draft in sessionStorage and never attached to a Core message.
async function fileKey(ref: FileRef) {
    return crypto.subtle.importKey('raw', new Uint8Array(ref.key), 'AES-GCM', false, ['encrypt', 'decrypt']);
}
const algorithm = (ref: FileRef) => ({ name: 'AES-GCM', iv: new Uint8Array(ref.iv) });

export class AnonymousDraft {
    private refs = new WeakMap<V2Attachment, FileRef>();
    private saved = new Set<string>();
    private cache?: Cache;

    constructor(private storageKey: string) {}

    // Closing a tab can leave ciphertext without a session key. Sweep old
    // entries on the next import, leaving this draft's live files alone.
    private async prune(cache: Cache) {
        const cutoff = Date.now() - 7 * 24 * 60 * 60 * 1000;
        for (const request of await cache.keys()) {
            const id = request.url.split('/').pop() ?? '';
            if (Number(id.split('-')[0]) < cutoff && !this.saved.has(id)) await cache.delete(request);
        }
    }

    // Finish staging before the chip becomes available. Keep the same Svelte
    // object identity through edits, including same-name, same-size replacements.
    async stage(files: V2Attachment[]) {
        const staged = $state(files);
        if (!files.length) return staged;
        try { this.cache ??= await caches.open(cacheName); } catch { return staged; }
        void this.prune(this.cache).catch(() => {});
        for (const file of staged) {
            try {
                const ref = {
                    id: Date.now() + '-' + crypto.randomUUID(),
                    key: Array.from(crypto.getRandomValues(new Uint8Array(32))),
                    iv: Array.from(crypto.getRandomValues(new Uint8Array(12))),
                };
                const bytes = new TextEncoder().encode(JSON.stringify(file));
                const encrypted = await crypto.subtle.encrypt(algorithm(ref), await fileKey(ref), bytes);
                await this.cache.put(fileUrl(ref.id), new Response(encrypted));
                this.refs.set(file, ref);
            } catch { /* Still sendable from memory. write() flags the missing copy. */ }
        }
        return staged;
    }

    async read(): Promise<(Draft & { missing?: boolean }) | null> {
        const raw = sessionStorage.getItem(this.storageKey);
        if (raw === null) return null;
        let value: Draft & { files?: (FileRef | null)[] } | undefined;
        if (raw.startsWith(prefix)) {
            try { value = JSON.parse(raw.slice(prefix.length)); } catch { /* Older plaintext draft. */ }
        }
        if (typeof value?.text !== 'string' || !Array.isArray(value.attachments) || !Array.isArray(value.experts)) {
            return { text: raw, attachments: [], experts: [] };
        }
        if (!Array.isArray(value.files)) {
            const attachments = await this.stage(value.attachments);
            const draft = { text: value.text, experts: value.experts, updatedAtMs: value.updatedAtMs, attachments };
            if (attachments.length && attachments.every(file => this.refs.has(file))
                && sessionStorage.getItem(this.storageKey) === raw) this.write(draft);
            return draft;
        }
        const attachments = $state<V2Attachment[]>([]);
        for (const ref of value.files) {
            if (!ref) continue;
            try {
                this.cache ??= await caches.open(cacheName);
                const response = await this.cache.match(fileUrl(ref.id));
                if (!response) continue;
                const bytes = await crypto.subtle.decrypt(algorithm(ref), await fileKey(ref), await response.arrayBuffer());
                attachments.push(JSON.parse(new TextDecoder().decode(bytes)));
                this.refs.set(attachments[attachments.length - 1], ref);
                this.saved.add(ref.id);
            } catch { /* Evicted or damaged. Never substitute a different file. */ }
        }
        return { text: value.text, experts: value.experts, updatedAtMs: value.updatedAtMs,
            attachments, missing: attachments.length !== value.files.length };
    }

    write(draft: Draft | null): boolean {
        const files = draft?.attachments.map(file => this.refs.get(file) ?? null) ?? [];
        const next = new Set(files.flatMap(ref => ref ? [ref.id] : []));
        let complete = !files.includes(null);
        try {
            if (draft) sessionStorage.setItem(this.storageKey, prefix + JSON.stringify({ ...draft, attachments: [], files }));
            else sessionStorage.removeItem(this.storageKey);
        } catch {
            // A failed setItem leaves the old draft intact, including removed files.
            complete = false;
            try {
                sessionStorage.removeItem(this.storageKey);
                if (draft) sessionStorage.setItem(this.storageKey, prefix + JSON.stringify({
                    text: draft.text, experts: [], attachments: [], files: files.length ? [null] : [],
                }));
            } catch { /* Storage blocked or even the text won't fit. */ }
        }
        for (const id of this.saved) {
            if (!next.has(id)) void this.cache?.delete(fileUrl(id)).catch(() => {});
        }
        this.saved = next;
        return complete;
    }
}
