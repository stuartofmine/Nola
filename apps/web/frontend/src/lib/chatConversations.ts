import { archiveDayMs, autoArchiveMax } from './corePresentationPolicy';

export interface HandoffStatus {
    active: boolean;
    owned: boolean;
    expires_at_ms: number;
    ttl_ms: number;
}

export function handoffStatus(value: unknown, id: string): HandoffStatus | undefined {
    const row = value as Partial<HandoffStatus> & { conversation_id?: string } | null;
    if (typeof row?.conversation_id !== 'string' || row.conversation_id.trim().toLowerCase() !== id.trim().toLowerCase()
        || typeof row.active !== 'boolean' || typeof row.owned !== 'boolean'
        || typeof row.expires_at_ms !== 'number' || typeof row.ttl_ms !== 'number') return;
    return { active: row.active, owned: row.owned, expires_at_ms: row.expires_at_ms, ttl_ms: row.ttl_ms };
}

export type ChatPermissionProfile = 'workspace_auto' | 'cautious' | 'allow_all';

export function isPermissionProfile(value: unknown): value is ChatPermissionProfile {
    return value === 'workspace_auto' || value === 'cautious' || value === 'allow_all';
}

export function parsePermissionProfile(value: unknown): ChatPermissionProfile {
    if (isPermissionProfile(value)) return value;
    throw new Error('chatConversations.invalidResponse');
}

/** Actual CLI Web conversation routes. Request bodies use camelCase. */
export interface ChatConversation {
    handoff?: { active: boolean; expires_at_ms: number };
    permissionProfile?: ChatPermissionProfile;
    expertContextOwner?: {roomId:string;participantId:string;agentId:string;agentRevision:number|null;isCurrent:boolean};
    expertParentConversationId?: string;
    isPinned: boolean;
    /** Filed away by someone. Core takes it back when a new message is sent. */
    isArchived?: boolean;
    /** Automatic archiving counts from here. Older Hosts leave it out. */
    idleSinceMs?: number;
    conversationId: string; title: string; createdAt: string; updatedAt: string;
    lastUserMessageAt?: string;
    selectedModelSource: string; selectedModelId: string; executionBackend: string;
    workspaceRoot?: string;
    botId?: string;
    botName?: string;
    botAvatarColor?: string;
    botAvatarImage?: string;
    botModelOverride?: string;
    botReasoningEffort?: string;
    botEnabled?: boolean;
    preview?: string;
    revision: number; configurationRevision: number;
}
export function workspaceDisplayName(workspaceRoot: string | undefined, defaultLabel: string): string {
    const cleaned = (workspaceRoot ?? '').trim().replace(/[\\/]+$/, '');
    if (!cleaned) return defaultLabel;
    const parts = cleaned.split(/[\\/]/).filter(Boolean);
    return parts[parts.length - 1] || cleaned;
}
export function isConversationArchived(
    conversation: Pick<ChatConversation, 'conversationId' | 'isPinned' | 'isArchived' | 'idleSinceMs' | 'lastUserMessageAt' | 'createdAt' | 'updatedAt'>,
    autoArchiveDays: number,
    activeId: string | null,
    nowMs = Date.now(),
): boolean {
    if (conversation.isPinned) return false;
    if (conversation.isArchived) return true;
    if (!Number.isFinite(autoArchiveDays) || autoArchiveDays <= 0) return false;
    if (activeId && conversation.conversationId === activeId) return false;
    // The threshold can change while the cached directory remains visible.
    const refMs = conversation.idleSinceMs ?? Date.parse(conversation.lastUserMessageAt || conversation.createdAt || conversation.updatedAt);
    return refMs > 0 && nowMs - refMs >= Math.min(autoArchiveDays, autoArchiveMax) * archiveDayMs;
}
export interface ConversationOperationOwner { conversationId: string | null; generation: number }
export function sameConversationOperation(a: ConversationOperationOwner, b: ConversationOperationOwner): boolean {
    return a.conversationId === b.conversationId && a.generation === b.generation;
}
export function displayConversationTitle(title: string | null | undefined, localizedDefault: string): string {
    return title?.trim() || localizedDefault;
}
export function parseChatConversation(value: unknown): ChatConversation {
    if (!value || typeof value !== 'object') throw new Error('chatConversations.invalidResponse');
    const object = value as Record<string, unknown>;
    if (typeof object.isPinned !== 'boolean') throw new Error('chatConversations.invalidResponse');
    if (![object.revision, object.configurationRevision].every(value => Number.isSafeInteger(value) && Number(value) >= 1)) throw new Error('chatConversations.invalidResponse');
    if (['conversationId', 'title', 'createdAt', 'updatedAt', 'selectedModelSource', 'selectedModelId', 'executionBackend'].some(key => typeof object[key] !== 'string') || !(object.conversationId as string).trim()) throw new Error('chatConversations.invalidResponse');
    let expertContextOwner: ChatConversation['expertContextOwner'];
    if (object.expertContextOwner !== undefined) {
        const owner = object.expertContextOwner as Record<string,unknown> | null;
        if (!owner || ['roomId','participantId','agentId'].some(key=>typeof owner[key] !== 'string' || !(owner[key] as string).trim()) ||
            typeof owner.isCurrent !== 'boolean' || !(owner.agentRevision === null || Number.isSafeInteger(owner.agentRevision) && Number(owner.agentRevision)>0)) throw new Error('chatConversations.invalidResponse');
        expertContextOwner = owner as unknown as NonNullable<ChatConversation['expertContextOwner']>;
    }
    if (object.expertParentConversationId !== undefined && (typeof object.expertParentConversationId !== 'string' || !object.expertParentConversationId.trim() || object.expertParentConversationId === object.conversationId || !expertContextOwner)) throw new Error('chatConversations.invalidResponse');
    const rawWorkspaceRoot = typeof object.workspace_root === 'string'
        ? object.workspace_root.trim()
        : typeof object.workspaceRoot === 'string'
          ? object.workspaceRoot.trim()
          : '';
    let lastUserMessageAt: string | undefined;
    if (typeof object.lastUserMessageAt === 'string' && object.lastUserMessageAt.trim()) {
        lastUserMessageAt = object.lastUserMessageAt.trim();
    } else if (typeof object.last_user_message_at_ms === 'number' && Number.isFinite(object.last_user_message_at_ms)) {
        lastUserMessageAt = new Date(object.last_user_message_at_ms).toISOString();
    }
    const rawPreview = typeof object.preview === 'string'
        ? object.preview.trim()
        : typeof object.lastMessagePreview === 'string'
          ? object.lastMessagePreview.trim()
          : typeof object.last_message_preview === 'string'
            ? object.last_message_preview.trim()
            : '';
    const rawBotId = typeof object.botId === 'string' && object.botId.trim()
        ? object.botId.trim()
        : typeof object.bot_id === 'string' && object.bot_id.trim()
          ? object.bot_id.trim()
          : '';
    const rawBotName = typeof object.botName === 'string' && object.botName.trim()
        ? object.botName.trim()
        : typeof object.bot_name === 'string' && object.bot_name.trim()
          ? object.bot_name.trim()
          : '';
    const rawBotAvatarColor = typeof object.botAvatarColor === 'string' && object.botAvatarColor.trim()
        ? object.botAvatarColor.trim()
        : typeof object.bot_avatar_color === 'string' && object.bot_avatar_color.trim()
          ? object.bot_avatar_color.trim()
          : '';
    const rawBotAvatarImage = typeof object.botAvatarImage === 'string' && object.botAvatarImage.trim()
        ? object.botAvatarImage.trim()
        : typeof object.bot_avatar_image === 'string' && object.bot_avatar_image.trim()
          ? object.bot_avatar_image.trim()
          : '';
    const rawBotModelOverride = typeof object.botModelOverride === 'string' && object.botModelOverride.trim()
        ? object.botModelOverride.trim()
        : typeof object.bot_model_override === 'string' && object.bot_model_override.trim()
          ? object.bot_model_override.trim()
          : '';
    const rawBotReasoningEffort = typeof object.botReasoningEffort === 'string' && object.botReasoningEffort.trim()
        ? object.botReasoningEffort.trim()
        : typeof object.bot_reasoning_effort === 'string' && object.bot_reasoning_effort.trim()
          ? object.bot_reasoning_effort.trim()
          : '';
    const rawBotEnabled = typeof object.botEnabled === 'boolean'
        ? object.botEnabled
        : typeof object.bot_enabled === 'boolean'
          ? object.bot_enabled
          : undefined;
    return {...(expertContextOwner ? {expertContextOwner} : {}),...(typeof object.expertParentConversationId === 'string' ? {expertParentConversationId:object.expertParentConversationId} : {}), ...(rawWorkspaceRoot ? { workspaceRoot: rawWorkspaceRoot } : {}), ...(rawBotId ? { botId: rawBotId } : {}), ...(rawBotName ? { botName: rawBotName } : {}), ...(rawBotAvatarColor ? { botAvatarColor: rawBotAvatarColor } : {}), ...(rawBotAvatarImage ? { botAvatarImage: rawBotAvatarImage } : {}), ...(rawBotModelOverride ? { botModelOverride: rawBotModelOverride } : {}), ...(rawBotReasoningEffort ? { botReasoningEffort: rawBotReasoningEffort } : {}), ...(rawBotEnabled !== undefined ? { botEnabled: rawBotEnabled } : {}), isArchived: object.isArchived === true, ...(Number.isSafeInteger(object.idleSinceMs) ? { idleSinceMs: Number(object.idleSinceMs) } : {}), ...(rawPreview ? { preview: rawPreview } : {}), ...(lastUserMessageAt ? { lastUserMessageAt } : {}), isPinned: object.isPinned, conversationId: object.conversationId as string, title: object.title as string, createdAt: object.createdAt as string, updatedAt: object.updatedAt as string, selectedModelSource: object.selectedModelSource as string, selectedModelId: object.selectedModelId as string, executionBackend: object.executionBackend as string,
        handoff: parseHandoffBadge(object.handoff),
        permissionProfile: isPermissionProfile(object.permissionProfile) ? object.permissionProfile : undefined,
        revision: object.revision as number, configurationRevision: object.configurationRevision as number };
}
function parseHandoffBadge(value: unknown): ChatConversation['handoff'] {
    const badge = value as Partial<NonNullable<ChatConversation['handoff']>> | undefined;
    if (typeof badge?.active === 'boolean' && typeof badge.expires_at_ms === 'number')
        return { active: badge.active, expires_at_ms: badge.expires_at_ms };
}
/** Core keeps pinned and archived apart, so one of them is enough. */
export type ConversationShelfChange = { isPinned: boolean } | { isArchived: boolean };
export function conversationShelfRequest(configuration: unknown, change: ConversationShelfChange): ConversationShelfChange & { expectedRevision: number } {
    const revision = Number((configuration as { configurationRevision?: unknown })?.configurationRevision);
    if (!Number.isSafeInteger(revision) || revision < 1) throw new Error('chatConversations.invalidResponse');
    return { expectedRevision: revision, ...change };
}
export function conversationShelfConfirmed(value: unknown, request: ConversationShelfChange & { expectedRevision: number }): boolean {
    const receipt = value as { configurationRevision?: unknown; isPinned?: unknown; isArchived?: unknown };
    return receipt?.configurationRevision === request.expectedRevision + 1
        && ('isPinned' in request ? receipt.isPinned === request.isPinned : (receipt.isArchived === true) === request.isArchived);
}
export function parseChatConversations(value: unknown): ChatConversation[] {
    const values = (value as { conversations?: unknown })?.conversations;
    if (!Array.isArray(values)) throw new Error('chatConversations.invalidResponse');
    const parsed = values.map(parseChatConversation);
    if (new Set(parsed.map(item => item.conversationId)).size !== parsed.length) throw new Error('chatConversations.invalidResponse');
    return parsed;
}
const sessionUuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

export function sameConversationId(a: string, b: string): boolean {
    return a === b || (sessionUuid.test(a) && a.toLowerCase() === b.toLowerCase());
}

/** Match the host's unreserved path characters, including in preview URL checks. */
export function encodeConversationSegment(id: string): string {
    if (!id.trim() || id === '.' || id === '..' || /[\p{Cc}\p{Cs}]/u.test(id)) throw new Error('chatConversations.invalidTarget');
    return encodeURIComponent(id).replace(/[!'()*]/g, char => '%' + char.charCodeAt(0).toString(16).toUpperCase());
}

export function conversationUrl(id: string): string {
    return `/api/chat/conversations/${encodeConversationSegment(id)}`;
}
export function conversationTitleRequest(title: string, expectedRevision: number): { title: string; expectedRevision: number } {
    if (!title.trim() || !Number.isSafeInteger(expectedRevision) || expectedRevision < 1) throw new Error('chatConversations.invalidTitle');
    return { title: title.trim(), expectedRevision };
}
export function conversationBranchRequest(messageId: string | null): { messageId: string } {
    if (messageId !== null && !messageId.trim()) throw new Error('chatConversations.invalidTarget');
    // The Host owns the complete-conversation boundary when no message is selected.
    return { messageId: messageId ?? '' };
}
export function conversationTruncateRequest(messageId: string): { messageId: string; keepMessage: true } {
    if (!messageId.trim()) throw new Error('chatConversations.invalidTarget');
    return { messageId, keepMessage: true };
}
export interface ConversationExport { filename: string; mimeType: string; content: string }
export function parseConversationExport(value: unknown): ConversationExport {
    const payload = value as Partial<ConversationExport> | null;
    if (!payload || typeof payload.filename !== 'string' || typeof payload.mimeType !== 'string' || typeof payload.content !== 'string') throw new Error('chatConversations.invalidResponse');
    // The caller downloads opaque text; never injects returned HTML into the page.
    return { filename: payload.filename.replace(/[\/\\\u0000-\u001f]/g, '_') || 'conversation.txt', mimeType: payload.mimeType, content: payload.content };
}
