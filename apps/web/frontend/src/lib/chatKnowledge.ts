export type KnowledgeField = 'knowledgePoints' | 'wiki';
export type KnowledgeDocument = Record<KnowledgeField, string>;
export interface KnowledgeSnapshot { document: KnowledgeDocument; revision: number }
export interface KnowledgeDraft {
    value: KnowledgeDocument; baseline: KnowledgeDocument; revision: number;
    // Persist an unconfirmed write across component remounts; read before retry.
    uncertain?: boolean; conflict?: boolean; remote?: KnowledgeSnapshot;
}

export function knowledgeDocument(value: unknown, conversationId: string): KnowledgeSnapshot {
    if (!value || typeof value !== 'object') throw new Error('Invalid knowledge response');
    const record = value as Record<string, unknown>;
    if (record.conversationId !== conversationId || !Number.isSafeInteger(record.configurationRevision)
        || (record.configurationRevision as number) < 1) throw new Error('Invalid knowledge owner or revision');
    const knowledge = record.knowledge;
    if (knowledge === null) return {revision: record.configurationRevision as number, document: {knowledgePoints: '', wiki: ''}};
    if (!knowledge || typeof knowledge !== 'object') throw new Error('Missing knowledge document');
    const fields = knowledge as Record<string, unknown>;
    if (typeof fields.keyPointsMarkdown !== 'string' || typeof fields.wikiMarkdown !== 'string'
        || (fields.updatedAt !== undefined && fields.updatedAt !== null
            && (typeof fields.updatedAt !== 'number' || !Number.isFinite(fields.updatedAt)))) {
        throw new Error('Invalid knowledge document');
    }
    return {revision: record.configurationRevision as number,
        document: {knowledgePoints: fields.keyPointsMarkdown, wiki: fields.wikiMarkdown}};
}
export function knowledgeDirty(draft: KnowledgeDraft): boolean {
    return draft.value.knowledgePoints !== draft.baseline.knowledgePoints || draft.value.wiki !== draft.baseline.wiki;
}
export function knowledgeUrl(conversationId: string): string {
    if (!conversationId.trim()) throw new Error('Missing conversation');
    return `/api/chat/conversations/${encodeURIComponent(conversationId)}/configuration`;
}
