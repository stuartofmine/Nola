// SPDX-License-Identifier: AGPL-3.0-only
import { api } from './api';
import { conversationUrl } from './chatConversations';
import { relayTransportRevision } from './relayTransport';
import type { Locale } from './i18n';

interface TranscriptChunk {
    conversation_id: string;
    revision: number;
    title: string;
    text: string;
    has_more: boolean;
    next_offset: number;
}

/** The Core transcript includes history outside the rendered chat window. */
export async function textTranscript(id: string, language: Locale, signal: AbortSignal) {
    const parts: string[] = [];
    const transport = relayTransportRevision();
    let title = '', offset = 0, revision: number | undefined;
    for (;;) {
        const query = new URLSearchParams({ offset: String(offset), limit: '65536', locale: language });
        if (revision !== undefined) query.set('revision', String(revision));
        const result = await api<TranscriptChunk>(conversationUrl(id) + '/transcript?' + query, { cache: 'no-store', signal });
        if (transport !== relayTransportRevision() || result?.conversation_id !== id
            || typeof result.text !== 'string' || typeof result.title !== 'string' || typeof result.has_more !== 'boolean'
            || !Number.isSafeInteger(result.revision) || (revision !== undefined && result.revision !== revision)
            || (result.has_more && (!Number.isSafeInteger(result.next_offset) || result.next_offset <= offset || !result.text))) {
            throw new Error('chatConversations.exportFailed');
        }
        if (revision === undefined) title = result.title;
        revision = result.revision;
        parts.push(result.text);
        if (!result.has_more) break;
        offset = result.next_offset;
    }
    const safe = Array.from(title.replace(/[\p{Cc}\p{Cf}<>:"/\\|?*]/gu, ' ').trim()).slice(0, 52).join('').trim();
    return { filename: (safe ? 'Nola - ' + safe : 'Nola') + '.txt', blob: new Blob(parts, { type: 'text/plain;charset=utf-8' }) };
}
