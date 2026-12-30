// SPDX-License-Identifier: AGPL-3.0-only
import { api } from './api';
import { workspaceDisplayName } from './chatConversations';
import type { LiveChat } from './changes';
import { isLoopbackHostname } from './login';
import { isRelayTransportActive } from './relayTransport';

export const handoffPickerPath = '/chat?handoff=select';

export function isHandoffClient(width: number) {
    // A narrow local Tauri window still owns its own chats. A paired PWA may
    // have a loopback origin even though the transport points at another host.
    return isRelayTransportActive() || !isLoopbackHostname() ||
        (width <= 760 && !('NolaDesktop' in window));
}

export type HandoffRow = {
    id: string;
    title: string;
    bot: string;
    project: string;
    updated: number;
    locked: boolean;
    live?: LiveChat;
};

export type HandoffSource = { hostId?: string; epoch?: string };

function text(value: unknown) {
    return typeof value === 'string' ? value.trim() : '';
}

// The old header endpoint ignores handoff_only and offset. Do not retain
// previews, avatars or absolute workspace paths from an older response.
export async function handoffDirectory(offset: number, signal: AbortSignal) {
    const result = await api<Record<string, unknown>>(
        '/api/chat/conversations?handoff_only=true&limit=200&offset=' + offset,
        { signal, cache: 'no-store' },
    );
    if (!Array.isArray(result?.conversations)) throw new Error('chatConversations.invalidResponse');
    const rows: HandoffRow[] = result.conversations.map(value => {
        const id = text(value?.conversationId) || text(value?.id);
        if (!id) throw new Error('chatConversations.invalidResponse');
        return {
            id, title: text(value.title), bot: text(value.botName) || text(value.bot_name),
            project: text(value.workspace_display_name) ||
                workspaceDisplayName(text(value.workspace_root) || text(value.workspaceRoot), ''),
            updated: Number.isSafeInteger(value.updated_at_ms) ? value.updated_at_ms : Date.parse(value.updatedAt),
            locked: value.handoff?.active === true, live: value.live,
        };
    });
    return {
        rows,
        hasMore: result.has_more === true && rows.length > 0,
        name: text(result.host_name),
        source: { hostId: text(result.source_host_id) || undefined, epoch: text(result.source_store_epoch) || undefined },
    };
}
