// SPDX-License-Identifier: AGPL-3.0-only
import { api, ApiError, registerChatHandoff, type ChatHandoffScope } from './api';
import { conversationUrl, handoffStatus, type HandoffStatus } from './chatConversations';
import { relayTransportRevision } from './relayTransport';
import type { HandoffSource } from './handoffDirectory';

function leaseKey() {
    // Non-secure LAN origins may expose getRandomValues without randomUUID.
    if (crypto.randomUUID) return crypto.randomUUID();
    const bytes = crypto.getRandomValues(new Uint8Array(16));
    bytes[6] = (bytes[6] & 15) | 64;
    bytes[8] = (bytes[8] & 63) | 128;
    return Array.from(bytes, (byte, i) => ([4, 6, 8, 10].includes(i) ? '-' : '') + byte.toString(16).padStart(2, '0')).join('');
}

function request(id: string, key: string | undefined, action?: 'acquire' | 'renew' | 'release', signal?: AbortSignal, keepalive = false, source?: HandoffSource) {
    return api<unknown>(conversationUrl(id) + '/handoff', {
        cache: 'no-store', signal, keepalive,
        ...(key ? { headers: { 'X-Nola-Handoff-Key': key } } : {}),
        ...(action ? { method: 'POST', body: JSON.stringify({
            action, expected_host_id: source?.hostId, expected_source_store_epoch: source?.epoch,
        }) } : {}),
    });
}

// UI projection of the Core lease. Only the visible conversation has a watcher.
// Do not infer release from a missing field, a local clock or a transport error.
export class ChatHandoff {
    locked = $state(false);
    owned = $state(false);
    busy = $state(false);
    transferring = $state(false);
    checking = $state(false);
    lost = $state(false);
    available = $state<boolean | undefined>();
    private scope?: ChatHandoffScope;
    private source?: HandoffSource;
    private unregister?: () => void;
    private timer?: ReturnType<typeof setTimeout>;
    private expiry?: ReturnType<typeof setTimeout>;
    private read?: AbortController;
    private visible = true;
    private suspended = false;
    private renewAt = 0;

    constructor(
        private changed: (id: string, locked: boolean) => void,
        private pendingDraft: (id: string) => Promise<void> | undefined,
    ) {}

    bind(id?: string, active = false, created = false) {
        if (id === this.scope?.id && this.scope?.transport === relayTransportRevision()) return;
        this.dispose();
        this.locked = active;
        this.checking = Boolean(id && !active && !created);
        this.lost = this.owned = this.busy = this.transferring = false;
        this.available = undefined;
        if (!id) return;
        const scope: ChatHandoffScope = { id, blocked: active, transport: relayTransportRevision(), conflict: expired => {
            if (scope !== this.scope) return;
            this.block(expired || this.owned);
            void this.refresh();
        } };
        this.scope = scope;
        this.unregister = registerChatHandoff(scope);
        this.schedule(0);
    }

    private block(lost: boolean) {
        const scope = this.scope;
        if (!scope) return;
        clearTimeout(this.expiry);
        this.lost ||= lost;
        this.checking = false;
        this.owned = false;
        scope.key = undefined;
        scope.blocked = true;
        if (!this.locked) {
            this.locked = true;
            this.changed(scope.id, true);
        }
    }

    snapshot(id: string, status?: HandoffStatus) {
        // Snapshots can predate an acquire/release. Only use an unsolicited
        // positive lock here. A fresh scoped GET confirms every unlock.
        if (!status || id !== this.scope?.id || this.busy || this.owned) return;
        this.available = true;
        this.checking = false;
        if (status.active && !status.owned && !this.locked) {
            this.block(false);
            void this.refresh();
        }
    }

    private schedule(delay = this.owned ? Math.max(0, this.renewAt - Date.now()) : 3_000) {
        clearTimeout(this.timer);
        if (!this.visible || document.hidden || !this.scope || this.available === false || this.lost) return;
        this.timer = setTimeout(() => {
            if (this.owned) void this.change('renew');
            else void this.refresh();
        }, delay);
    }

    show(visible: boolean) {
        this.visible = visible;
        if (!visible || document.hidden) {
            this.suspended = true;
            clearTimeout(this.timer);
            this.read?.abort();
            if (!visible) void this.returnFromChat();
        } else if (this.available !== false && !this.lost) {
            // Only mask/inert while re-checking an actively locked conversation; never blur
            // or dismiss the keyboard on ordinary local chats or an already-held handoff lease.
            if (this.suspended && this.scope && this.scope.transport === relayTransportRevision()
                && !this.busy && this.locked && !this.owned) {
                this.checking = true;
            }
            this.suspended = false;
            void this.refresh();
        }
    }

    private async returnFromChat() {
        const scope = this.scope;
        if (!scope || !this.owned || this.busy) return;
        await this.pendingDraft(scope.id);
        if (scope !== this.scope || this.visible || !this.owned) return;
        try { await this.change('release'); }
        catch { if (scope === this.scope) this.block(true); }
    }

    // A debounced draft may be queued behind a prior PATCH when navigation
    // starts. Bind it now so it cannot become an unleased or cross-host write.
    draftScope(id: string) {
        const scope = this.scope?.id === id ? this.scope : undefined;
        const transport = relayTransportRevision();
        return () => {
            if (transport !== relayTransportRevision() || scope?.blocked) return null;
            return scope?.key;
        };
    }

    async refresh(manual = false) {
        const scope = this.scope;
        if (!scope || scope.transport !== relayTransportRevision() || this.busy || !this.visible || document.hidden) {
            if (!scope || scope.transport !== relayTransportRevision()) this.checking = false;
            return;
        }
        this.read?.abort();
        const reader = new AbortController();
        this.read = reader;
        clearTimeout(this.timer);
        try {
            const raw = await request(scope.id, scope.key, undefined, reader.signal);
            if (reader.signal.aborted || scope !== this.scope || scope.transport !== relayTransportRevision()) return;
            const next = handoffStatus(raw, scope.id);
            if (!next) throw new Error('chatConversations.invalidResponse');
            this.available = true;
            if (this.owned && (!next.owned || !next.active)) this.block(true);
            if (next.active && !next.owned) {
                this.lost = false;
                this.block(false);
            } else if (this.locked && !next.active && (!this.lost || manual)) {
                this.lost = this.locked = scope.blocked = false;
                this.changed(scope.id, false);
            }
        } catch (cause) {
            if (reader.signal.aborted || scope !== this.scope) return;
            if (this.checking && this.owned) this.block(true);
            if (cause instanceof ApiError && cause.status === 404 && !this.owned && !this.locked) this.available = false;
            if (manual) throw cause;
        } finally {
            if (reader === this.read) {
                this.read = undefined;
                if (!reader.signal.aborted && scope === this.scope) {
                    this.checking = false;
                    this.schedule();
                }
            }
        }
    }

    async change(action: 'acquire' | 'renew' | 'release', selection?: {
        id: string; source: HandoffSource; current: () => boolean;
    }) {
        let scope = this.scope;
        const transport = relayTransportRevision();
        const id = selection?.id ?? scope?.id;
        // A paused background tab may still have a positive lock after the
        // other client returned this chat. Only an explicit chooser action
        // may ask Core for a fresh grant while that projection is stale.
        const switching = selection && (id !== scope?.id || this.locked);
        if (!id || this.busy || (scope && scope.transport !== transport)
            || (selection && (action !== 'acquire' || !selection.current()))
            || (!switching && (this.locked || (action === 'acquire' ? this.owned : !this.owned)))) return false;
        const key = action === 'acquire' ? leaseKey() : scope?.key;
        if (!key) return false;
        const source = selection?.source ?? this.source;
        this.busy = true;
        this.checking = false;
        this.transferring = action !== 'renew';
        this.read?.abort();
        clearTimeout(this.timer);
        const started = performance.now();
        try {
            const next = handoffStatus(await request(id, key, action, undefined, false, source), id);
            if (transport !== relayTransportRevision()) return false;
            if (scope !== this.scope || (!switching && this.locked) || (selection && !selection.current())) {
                if (next?.owned) void request(id, key, 'release', undefined, false, source).catch(() => {});
                return false;
            }
            if (!next || (action === 'release' ? next.owned : !next.active || !next.owned)) {
                throw new Error('chatConversations.invalidResponse');
            }
            // Retain the previous chat (including its draft and lease) until
            // Core has granted this exact selection. A failed claim never
            // activates the requested chat or blocks the previous one.
            if (switching) {
                if (scope?.id === id) this.dispose();
                this.bind(id);
                scope = this.scope;
                this.checking = false;
            }
            if (!scope) return false;
            clearTimeout(this.expiry);
            this.available = true;
            this.source = next.owned ? source : undefined;
            this.owned = next.owned;
            scope.key = next.owned ? key : undefined;
            if (next.owned) {
                const remaining = Math.min(60_000, next.ttl_ms) - (performance.now() - started);
                this.renewAt = Date.now() + Math.min(20_000, remaining / 2);
                this.expiry = setTimeout(() => { if (scope === this.scope) this.block(true); }, Math.max(0, remaining));
            }
            return true;
        } catch (cause) {
            if (scope !== this.scope) return false;
            // A runner in another process can be busy without any handoff.
            // Keep its chat readable and allow another attempt once it finishes.
            if (!switching && cause instanceof ApiError && cause.status === 409
                && (cause.code === 'conversation_locked' || cause.code === 'handoff_expired')) {
                this.block(action !== 'acquire');
            }
            if (action === 'renew') this.renewAt = Date.now() + 5_000;
            // Never retry a command or silently reacquire a lost lease.
            if (action !== 'renew') throw cause;
            return false;
        } finally {
            if (scope === this.scope) {
                this.busy = this.transferring = false;
                this.schedule();
                if (!this.visible && this.owned && action !== 'release' && !selection) void this.returnFromChat();
            }
        }
    }

    dispose() {
        this.read?.abort();
        clearTimeout(this.timer);
        clearTimeout(this.expiry);
        this.unregister?.();
        const scope = this.scope;
        const source = this.source;
        this.source = undefined;
        this.scope = undefined;
        if (scope?.key && scope.transport === relayTransportRevision()) {
            const release = () => {
                scope.blocked = true;
                if (scope.key && scope.transport === relayTransportRevision()) {
                    void request(scope.id, scope.key, 'release', undefined, true, source).catch(() => {});
                }
                scope.key = undefined;
            };
            const pending = this.pendingDraft(scope.id);
            if (pending) void pending.then(release, release);
            else release();
        }
    }
}
