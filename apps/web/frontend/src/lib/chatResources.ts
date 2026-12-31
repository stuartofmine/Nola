import { conversationUrl, encodeConversationSegment, sameConversationId } from './chatConversations';

export interface ConversationResource {
    resourceId: string;
    conversationId: string;
    displayName: string;
    mimeType: string;
    byteCount: number;
    sha256: string;
}

export interface ConversationPdfResource extends ConversationResource {
    mimeType: 'application/pdf';
}

const sha256 = /^[0-9a-f]{64}$/i;
export const MAX_CHAT_FILE_BYTES = 20 * 1024 * 1024;

export function conversationResourcesUrl(conversationId: string): string {
    return `${conversationUrl(conversationId)}/resources`;
}

const resourceEncoder = new TextEncoder();

export function conversationResourceUrl(conversationId: string, resourceId: string): string {
    if (resourceId.length > 512 || /[\\/]/.test(resourceId) || resourceEncoder.encode(resourceId).length > 512) {
        throw new Error('chatResource.invalidResource');
    }
    return `${conversationResourcesUrl(conversationId)}/${encodeConversationSegment(resourceId)}`;
}

export function parseConversationResource(value: unknown, conversationId: string): ConversationResource {
    if (!value || typeof value !== 'object' || Array.isArray(value)) throw new Error('chatResource.invalidResponse');
    const item = value as Record<string, unknown>;
    if (typeof item.resourceId !== 'string' || typeof item.conversationId !== 'string'
        || !sameConversationId(item.conversationId, conversationId)
        || typeof item.displayName !== 'string' || !item.displayName.trim() || [...item.displayName].length > 256
        || typeof item.mimeType !== 'string' || !item.mimeType.trim() || !Number.isSafeInteger(item.byteCount)
        || Number(item.byteCount) < 1
        || typeof item.sha256 !== 'string' || !sha256.test(item.sha256)
        || item.previewUrl !== conversationResourceUrl(item.conversationId, item.resourceId)) {
        throw new Error('chatResource.invalidResponse');
    }
    return {
        resourceId: item.resourceId, conversationId: item.conversationId, displayName: item.displayName,
        mimeType: item.mimeType, byteCount: item.byteCount as number, sha256: item.sha256,
    };
}
