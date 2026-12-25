import { ApiError, api as defaultApi } from './api.ts';

export const channelKinds = ['telegram', 'feishu', 'lark', 'weixin', 'whatsapp', 'wechat_official', 'we_com'] as const;
export const nativeImKinds = ['telegram', 'feishu', 'lark', 'weixin'] as const;
export type WorkerSettings = { running?: boolean; enabled: boolean; backend_url: string; has_access_token: boolean; execution_backend: string; turn_timeout_seconds: number; poll_seconds: number; project_root: string | null };
export type WorkerDraft = { enabled: boolean; backend_url: string; execution_backend: string; turn_timeout_seconds: string; poll_seconds: string; project_root: string };
export type Channel = { connection_id: string; kind: string; display_name: string; account_id: string; credential_ref: string; webhook_secret_ref: string; verify_token_ref: string; provider_config: Record<string, unknown>; enabled: boolean; state: string; last_received_at?: string; has_webhook_secret?: boolean };
export type ChannelDraft = Omit<Channel, 'state' | 'last_received_at' | 'has_webhook_secret'>;
export type PairingCodeRecord = { code: string; sender_id: string; created_at_ms: number; expires_at_ms: number };
export type ChannelAccessConfig = { allowed_users: string[]; open_dm: boolean; telegram_api_base?: string | null; feishu_app_id?: string | null; feishu_domain?: string | null; weixin_base_url?: string | null; weixin_account_id?: string | null };
export type MessagingChannelConversation = {
    session_id: string;
    title: string;
    chat_id: string;
    sender: string;
    workspace_root: string;
    message_count: number;
    last_message_preview: string;
    created_at_ms: number;
    updated_at_ms: number;
};
export type MessagingChannelAttachment = {
    filename: string;
    mime_type: string;
    size_bytes: number;
    sha256: string;
    uri: string;
};
export type MessagingChannelMessage = {
    seq: number;
    direction: string;
    sender: string;
    chat_id: string;
    text: string;
    created_at_ms: number;
    attachments: MessagingChannelAttachment[];
};
export class MessagingError extends Error { key: string; constructor(key: string) { super(key); this.key = key; } }
function invalid(): never { throw new MessagingError('messaging.invalidResponse'); }
function object(value: unknown): Record<string, unknown> { return value && typeof value === 'object' && !Array.isArray(value) ? value as Record<string, unknown> : invalid(); }
function string(value: unknown): string { return typeof value === 'string' ? value : invalid(); }
function bool(value: unknown): boolean { return value === true || value === 1 ? true : value === false || value === 0 ? false : invalid(); }
function integer(value: unknown, min: number, max: number): number { return Number.isSafeInteger(value) && Number(value) >= min && Number(value) <= max ? Number(value) : invalid(); }
export function workerSnapshot(value: unknown): WorkerSettings {
    const data = object(value);
    return { running: data.running == null ? undefined : bool(data.running), enabled: bool(data.enabled), backend_url: string(data.backend_url), has_access_token: bool(data.has_access_token), execution_backend: string(data.execution_backend),
        turn_timeout_seconds: integer(data.turn_timeout_seconds, 30, 14400), poll_seconds: integer(data.poll_seconds, 1, 300), project_root: data.project_root === null ? null : string(data.project_root) };
}
export function workerDraft(value: WorkerSettings): WorkerDraft { return { enabled: value.enabled, backend_url: value.backend_url, execution_backend: value.execution_backend,
    turn_timeout_seconds: String(value.turn_timeout_seconds), poll_seconds: String(value.poll_seconds), project_root: value.project_root ?? '' }; }
export function validBackendURL(value: string): boolean {
    try { const url = new URL(value); return ['http:', 'https:'].includes(url.protocol) && !url.username && !url.password && !url.search && !url.hash; } catch { return false; }
}
export function workerPayload(draft: WorkerDraft, baseline: WorkerSettings, token: string, clearToken = false) {
    const backend = draft.backend_url.trim(); const secret = token.trim();
    if ((backend && !validBackendURL(backend)) || (secret && !backend)) throw new MessagingError('messaging.invalidURL');
    if (secret && !/^[\x21-\x7e]{1,8192}$/.test(secret)) throw new MessagingError('messaging.invalidToken');
    if (secret && clearToken) throw new MessagingError('messaging.invalidToken');
    if (backend && draft.enabled && !secret && (!baseline.has_access_token || clearToken)) throw new MessagingError('messaging.tokenRequired');
    // Never silently reuse saved account credentials for a different service.
    if (backend !== baseline.backend_url.trim() && baseline.has_access_token && !secret && !clearToken) throw new MessagingError('messaging.newTokenRequired');
    const timeout = Number(draft.turn_timeout_seconds), poll = Number(draft.poll_seconds);
    if (!Number.isSafeInteger(timeout) || timeout < 30 || timeout > 14400 || !Number.isSafeInteger(poll) || poll < 1 || poll > 300) throw new MessagingError('messaging.invalidRange');
    if (!draft.execution_backend.trim()) throw new MessagingError('messaging.invalidBackend');
    return { enabled: draft.enabled, backend_url: backend, execution_backend: draft.execution_backend.trim(), turn_timeout_seconds: timeout, poll_seconds: poll,
        project_root: draft.project_root.trim() || null, ...(secret ? { access_token: secret } : {}), ...(clearToken ? { clear_access_token: true } : {}) };
}
export function channelSnapshot(value: unknown): Channel {
    const row = object(value);
    return { connection_id: string(row.connection_id), kind: string(row.kind), display_name: string(row.display_name), account_id: string(row.account_id),
        credential_ref: string(row.credential_ref), webhook_secret_ref: string(row.webhook_secret_ref), verify_token_ref: string(row.verify_token_ref),
        provider_config: structuredClone(object(row.provider_config)), enabled: bool(row.enabled), state: string(row.state),
        ...(typeof row.has_webhook_secret === 'boolean' ? { has_webhook_secret: row.has_webhook_secret } : {}),
        ...(typeof row.last_received_at === 'string' ? { last_received_at: row.last_received_at } : {}) };
}
export function channelsSnapshot(value: unknown): Channel[] {
    const rows = object(value).channels; if (!Array.isArray(rows)) return invalid();
    const channels = rows.map(channelSnapshot);
    if (new Set(channels.map(channel => channel.connection_id)).size !== channels.length) return invalid();
    return channels;
}
export function channelAccessSnapshot(value: unknown, channelId: string) {
    const row = object(value), cfg = object(row.config);
    if (row.channel_id !== channelId || !Array.isArray(cfg.allowed_users) || typeof cfg.open_dm !== 'boolean'
        || !Array.isArray(row.pending_pairings)) return invalid();
    const config: ChannelAccessConfig = {
        allowed_users: cfg.allowed_users.map(string),
        open_dm: cfg.open_dm,
    };
    for (const key of ['feishu_app_id', 'feishu_domain', 'weixin_base_url'] as const) {
        if (cfg[key] != null) config[key] = string(cfg[key]);
    }
    const pending = row.pending_pairings.map(item => {
        const entry = object(item);
        return {
            code: string(entry.code),
            sender_id: string(entry.sender_id),
            created_at_ms: integer(entry.created_at_ms, 0, Number.MAX_SAFE_INTEGER),
            expires_at_ms: integer(entry.expires_at_ms, 0, Number.MAX_SAFE_INTEGER),
        };
    });
    if (new Set(pending.map(item => item.code)).size !== pending.length) return invalid();
    return { config, pending };
}
export function allowedUsers(text: string): string[] {
    return [...new Set(text.split(/[\s,]+/).filter(Boolean))];
}
export function mergeAllowedUsers(saved: string, draft: string, users: string[]): string {
    if (saved === draft) return users.join(', ');
    const before = new Set(allowedUsers(saved)), edited = new Set(allowedUsers(draft));
    const updated = new Set(users);
    // Keep local edits while adopting approvals and removals made since the last snapshot.
    return [...new Set([
        ...[...edited].filter(id => !before.has(id) || updated.has(id)),
        ...users.filter(id => !before.has(id)),
    ])].join(', ');
}
export function channelDraft(value?: Channel, kind = 'telegram'): ChannelDraft {
    return value ? { connection_id: value.connection_id, kind: value.kind, display_name: value.display_name, account_id: value.account_id,
        credential_ref: value.credential_ref, webhook_secret_ref: value.webhook_secret_ref, verify_token_ref: value.verify_token_ref, provider_config: structuredClone(value.provider_config), enabled: value.enabled }
        : { connection_id: '', kind, display_name: '', account_id: '', credential_ref: '', webhook_secret_ref: '', verify_token_ref: '', provider_config: {}, enabled: false };
}
export const providerFields: Record<string, readonly string[]> = { telegram: [], feishu: ['app_id', 'domain'], lark: ['app_id', 'domain'], weixin: ['base_url'], whatsapp: ['phone_number_id', 'graph_version'], wechat_official: ['app_id'], we_com: ['corp_id', 'agent_id'] };
export function isNativeImKind(kind: string): boolean { return (nativeImKinds as readonly string[]).includes(kind); }
export function channelPayload(draft: ChannelDraft, baseline?: Channel, secret?: string): ChannelDraft & { webhook_secret?: string } {
    if (!channelKinds.includes(draft.kind as typeof channelKinds[number]) || !/^[A-Za-z0-9._-]+$/.test(draft.connection_id)) throw new MessagingError('messaging.invalidIdentity');
    if (baseline && (draft.connection_id !== baseline.connection_id || draft.kind !== baseline.kind)) throw new MessagingError('messaging.changedIdentity');
    if (!isNativeImKind(draft.kind)) {
        for (const ref of [draft.credential_ref, draft.webhook_secret_ref]) if (!/^[A-Za-z0-9._-]+$/.test(ref.trim())) throw new MessagingError('messaging.invalidRef');
    } else {
        for (const ref of [draft.credential_ref, draft.webhook_secret_ref]) if (ref.trim() && !/^[A-Za-z0-9._-]+$/.test(ref.trim())) throw new MessagingError('messaging.invalidRef');
    }
    if (draft.verify_token_ref && !/^[A-Za-z0-9._-]+$/.test(draft.verify_token_ref.trim())) throw new MessagingError('messaging.invalidRef');
    // The server treats an empty verify ref as preserve, not clear. Do not report a false clear.
    if (baseline?.verify_token_ref && !draft.verify_token_ref.trim()) throw new MessagingError('messaging.cannotClearRef');
    const trimmedSecret = secret?.trim() ?? '';
    return {
        ...structuredClone(draft),
        display_name: draft.display_name.trim(),
        account_id: draft.account_id.trim(),
        credential_ref: draft.credential_ref.trim(),
        webhook_secret_ref: draft.webhook_secret_ref.trim(),
        verify_token_ref: draft.verify_token_ref.trim(),
        ...(trimmedSecret ? { webhook_secret: trimmedSecret } : {}),
    };
}
export function channelReceipt(value: unknown, request: ChannelDraft): Channel {
    const row = object(value);
    if (row.connection_id !== request.connection_id || row.kind !== request.kind) return invalid();
    return channelSnapshot(row);
}
export function callbackURL(settings: WorkerSettings | undefined, channel: ChannelDraft | undefined): string {
    if (!settings || !channel || !validBackendURL(settings.backend_url) || !channelKinds.includes(channel.kind as typeof channelKinds[number]) || !/^[A-Za-z0-9._-]+$/.test(channel.connection_id)) return '';
    return `${settings.backend_url.replace(/\/$/, '')}/v1/channels/webhook/${channel.kind}/${encodeURIComponent(channel.connection_id)}`;
}
// Provider failures can echo credentials or URLs. Never render their raw bodies.
export function messagingErrorKey(error: unknown): string {
    if (error instanceof MessagingError) return error.key;
    if (error instanceof ApiError) {
        if (error.status === 412) return 'messaging.accessChanged';
        if ([401, 403].includes(error.status)) return 'messaging.authError';
        switch (error.code ?? error.message) {
            case 'invalid_url': return 'messaging.invalidURL';
            case 'invalid_token': return 'messaging.invalidToken';
            case 'credential_target_changed': return 'messaging.newTokenRequired';
            case 'workspace_unavailable': return 'messaging.workspaceUnavailable';
            case 'inactive_pairing': return 'messaging.inactivePairing';
        }
    }
    return 'messaging.requestError';
}

export async function listMessagingChannelConversations(
    channelId: string,
    fetchApi: typeof defaultApi = defaultApi,
): Promise<MessagingChannelConversation[]> {
    const res = await fetchApi<{ conversations?: unknown[] }>(
        `/api/messaging-channels/${encodeURIComponent(channelId)}/conversations`,
    );
    const rows = Array.isArray(res?.conversations) ? res.conversations : [];
    return rows
        .filter((row): row is Record<string, unknown> => Boolean(row && typeof row === 'object' && !Array.isArray(row)))
        .map(row => ({
            session_id: typeof row.session_id === 'string' ? row.session_id : '',
            title: typeof row.title === 'string' ? row.title : '',
            chat_id: typeof row.chat_id === 'string' ? row.chat_id : '',
            sender: typeof row.sender === 'string' ? row.sender : '',
            workspace_root: typeof row.workspace_root === 'string' ? row.workspace_root : '',
            message_count: typeof row.message_count === 'number' && Number.isFinite(row.message_count) ? row.message_count : 0,
            last_message_preview: typeof row.last_message_preview === 'string' ? row.last_message_preview : '',
            created_at_ms: typeof row.created_at_ms === 'number' && Number.isFinite(row.created_at_ms) ? row.created_at_ms : 0,
            updated_at_ms: typeof row.updated_at_ms === 'number' && Number.isFinite(row.updated_at_ms) ? row.updated_at_ms : 0,
        }))
        .filter(item => item.session_id.length > 0);
}

export async function listMessagingChannelMessages(
    channelId: string,
    sessionId: string,
    fetchApi: typeof defaultApi = defaultApi,
): Promise<MessagingChannelMessage[]> {
    const res = await fetchApi<{ messages?: unknown[] }>(
        `/api/messaging-channels/${encodeURIComponent(channelId)}/conversations/${encodeURIComponent(sessionId)}/messages`,
    );
    const rows = Array.isArray(res?.messages) ? res.messages : [];
    return rows
        .filter((row): row is Record<string, unknown> => Boolean(row && typeof row === 'object' && !Array.isArray(row)))
        .map((row, idx) => ({
            seq: typeof row.seq === 'number' && Number.isFinite(row.seq) ? row.seq : idx + 1,
            direction: typeof row.direction === 'string' ? row.direction : 'inbound',
            sender: typeof row.sender === 'string' ? row.sender : '',
            chat_id: typeof row.chat_id === 'string' ? row.chat_id : '',
            text: typeof row.text === 'string' ? row.text : '',
            created_at_ms: typeof row.created_at_ms === 'number' && Number.isFinite(row.created_at_ms) ? row.created_at_ms : 0,
            attachments: Array.isArray(row.attachments)
                ? row.attachments
                    .filter((att): att is Record<string, unknown> => Boolean(att && typeof att === 'object' && !Array.isArray(att)))
                    .map(att => ({
                        filename: typeof att.filename === 'string' ? att.filename : '',
                        mime_type: typeof att.mime_type === 'string' ? att.mime_type : '',
                        size_bytes: typeof att.size_bytes === 'number' && Number.isFinite(att.size_bytes) ? att.size_bytes : 0,
                        sha256: typeof att.sha256 === 'string' ? att.sha256 : '',
                        uri: typeof att.uri === 'string' ? att.uri : '',
                    }))
                    .filter(att => att.filename.length > 0 || att.uri.length > 0)
                : [],
        }));
}
