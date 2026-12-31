import { conversationResourceUrl, MAX_CHAT_FILE_BYTES } from './chatResources';
import type { V2Attachment } from './v2Chat';

export type InspectorPreviewItem = {
    title: string;
    subtitle?: string;
    kind: 'image' | 'video' | 'pdf' | 'text' | 'file';
    mimeType?: string;
    path?: string;
    imageUrl?: string;
    videoUrl?: string;
    pdfUrl?: string;
    downloadUrl?: string;
    draftBase64?: string;
    text?: string;
};

export function formatFileSize(bytes?: number) {
    if (!bytes || bytes < 0) return '';
    return bytes < 1024 ? `${bytes} B` : bytes < 1024 * 1024 ? `${(bytes / 1024).toFixed(1)} KB` : `${(bytes / 1048576).toFixed(1)} MB`;
}

export function previewSubtitle(name: string, mime?: string, bytes?: number, path?: string, fallback = '') {
    const extension = /\.([\da-z]{1,10})$/i.exec(name)?.[1];
    const type = mime?.split(';')[0].trim().toLowerCase();
    const format = type === 'application/pdf' ? 'PDF' : extension?.toUpperCase()
        || type?.match(/^(?:image|video|audio)\/([a-z0-9]{1,10})$/)?.[1].toUpperCase() || fallback;
    return [format, path, formatFileSize(bytes)].filter(Boolean).join(' · ');
}

const SAFE_PREVIEW_RASTER_DATA_URL_RE = /^data:image\/(?:png|jpe?g|gif|webp|bmp|avif);base64,[A-Za-z0-9+/=\s]+$/i;

function sanitizePreviewUrl(raw: string | undefined): string | undefined {
    const trimmed = raw?.trim();
    if (!trimmed) return undefined;
    if (trimmed.startsWith('/api/chat/')) return trimmed;
    if (SAFE_PREVIEW_RASTER_DATA_URL_RE.test(trimmed)) return trimmed;
    try {
        const parsed = new URL(trimmed);
        if (parsed.protocol === 'http:' || parsed.protocol === 'https:' || parsed.protocol === 'blob:') {
            return parsed.href;
        }
    } catch {
        return undefined;
    }
    return undefined;
}

export function attachmentPreview(att: V2Attachment, conversationId?: string): InspectorPreviewItem {
    const mime = att.mimeType.split(';')[0].trim().toLowerCase();
    const safeUrl = sanitizePreviewUrl(att.url);
    const safeDataUrl = sanitizePreviewUrl(att.dataUrl);
    const source = safeUrl || safeDataUrl;
    const imageUrl = mime.startsWith('image/') || safeDataUrl?.startsWith('data:image/') ? source : undefined;
    const videoUrl = mime.startsWith('video/') ? safeUrl : undefined;
    // Only the current conversation's indexed original can become an embedded
    // document. Never navigate an iframe to a URL supplied by a message.
    let downloadUrl: string | undefined;
    if (safeUrl && conversationId && att.id) {
        try {
            if (safeUrl === conversationResourceUrl(conversationId, att.id)) downloadUrl = safeUrl;
        } catch { /* A local or legacy attachment can still have readable text. */ }
    }
    const draftBase64 = downloadUrl ? undefined : att.dataBase64;
    const size = att.byteCount ?? (draftBase64 ? Math.floor(draftBase64.length * 3 / 4) : undefined);
    const pdf = mime === 'application/pdf' && (downloadUrl || draftBase64)
        && (size ?? 0) <= MAX_CHAT_FILE_BYTES;
    return {
        title: att.name, subtitle: previewSubtitle(att.name, mime, size), mimeType: mime,
        kind: imageUrl ? 'image' : videoUrl ? 'video' : pdf ? 'pdf' : att.text ? 'text' : 'file',
        imageUrl, videoUrl, pdfUrl: pdf ? downloadUrl : undefined,
        downloadUrl, draftBase64, text: att.text,
    };
}

export function originalUrl(item: InspectorPreviewItem) {
    return sanitizePreviewUrl(item.downloadUrl || item.pdfUrl || item.imageUrl || item.videoUrl);
}
