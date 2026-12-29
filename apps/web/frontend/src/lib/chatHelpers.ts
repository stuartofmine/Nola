import { commandPreviewPrograms } from './corePresentationPolicy';
import { toolCommand } from './executionStages';
import { MAX_DOCUMENT_CHARS } from './documentLimits';
import { localizedToolName, t, type Locale } from './i18n';
import {
    parseV2Attachment,
    type V2Attachment,
    type V2Message,
    type V2PermissionPrompt,
    type V2ToolCall,
} from './v2Chat';

export const MAX_IMAGE_ATTACHMENT_BYTES = 20 * 1024 * 1024;
export const MAX_NON_IMAGE_ATTACHMENT_BYTES = 20 * 1024 * 1024;
export const LONG_PASTE_CHAR_THRESHOLD = 2500;
export const LONG_PASTE_LINE_THRESHOLD = 40;

const INFERRED_MIME_BY_EXT: Record<string, string> = {
    pdf: 'application/pdf',
    docx: 'application/vnd.openxmlformats-officedocument.wordprocessingml.document',
    ppt: 'application/vnd.ms-powerpoint',
    pptx: 'application/vnd.openxmlformats-officedocument.presentationml.presentation',
    xlsx: 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet',
    xls: 'application/vnd.ms-excel',
    ods: 'application/vnd.oasis.opendocument.spreadsheet',
    odt: 'application/vnd.oasis.opendocument.text',
    rtf: 'application/rtf',
    doc: 'application/msword',
    zip: 'application/zip',
    gz: 'application/gzip',
    tar: 'application/x-tar',
    '7z': 'application/x-7z-compressed',
    rar: 'application/vnd.rar',
};

const toolApprovalReason = /^(?:(?:cautious|workspace_auto) profile requires approval for|approval required for)\s+(.+)$/i;

export function repeatsPermissionTitle(prompt: V2PermissionPrompt): boolean {
    const generic = prompt.reason?.trim().match(toolApprovalReason);
    return !!generic && generic[1].trim().toLowerCase() === prompt.tool.trim().toLowerCase();
}

const PERMISSION_REASON_RULES: ReadonlyArray<readonly [RegExp, string, 'detail' | 'tool' | 'path', boolean?]> = [
    [/^matched (?:Default|Project|ProjectLocal|User|CliOverride) rule for '(.+)'$/, 'chatPermission.reasonRule', 'detail', true],
    [/^cautious profile requires approval to overwrite existing file via (\S+)$/i, 'chatPermission.overwriteRequiresApproval', 'tool', true],
    [/^workspace_auto profile requires approval for (.+) outside workspace$/i, 'chatPermission.reasonOutsideWorkspace', 'tool', true],
    [/^workspace_auto profile requires approval for mutating mcp tool (.+)$/i, 'chatPermission.reasonMutatingMcp', 'tool', true],
    [/^workspace_auto profile requires approval for network tool (.+)$/i, 'chatPermission.reasonNetworkTool', 'tool', true],
    [/^workspace_auto profile requires approval for destructive git action '(.+)'$/i, 'chatPermission.reasonDestructiveGit', 'detail'],
    [/^dangerous shell command \((.+)\) requires approval$/i, 'chatPermission.reasonDangerousShell', 'detail'],
    [/^modifying protected workspace metadata '(.+)' requires approval$/i, 'chatPermission.reasonProtectedMetadata', 'detail'],
    [/^command failed inside workspace sandbox \((.+)\)\. run outside sandbox\?$/i, 'chatPermission.reasonSandboxEscalation', 'detail'],
    [/^sensitive file (?:read|access) requires confirmation:\s*(.+)$/i, 'chatPermission.reasonSensitiveFile', 'detail'],
    [/^outbound external send via '(.+)' requires confirmation$/i, 'chatPermission.reasonOutboundSend', 'tool', true],
    [/^switch active workspace to '([^']+)'/i, 'chatPermission.reasonSwitchWorkspace', 'path'],
    [toolApprovalReason, 'chatPermission.cautiousRequiresApproval', 'tool', true],
];

export function shouldConvertPastedTextToFile(text: string): boolean {
    if (text.length >= LONG_PASTE_CHAR_THRESHOLD) return true;
    let newlines = 0;
    for (let i = 0; i < text.length; i += 1) {
        const code = text.charCodeAt(i);
        if (code === 10 || (code === 13 && text.charCodeAt(i + 1) !== 10)) {
            if (++newlines >= LONG_PASTE_LINE_THRESHOLD) return true;
        }
    }
    return false;
}

export function nextPastedTextFilename(existingNames: string[]): string {
    const used = new Set(existingNames.map(name => name.toLowerCase()));
    let index = 1;
    while (used.has(`pasted-text-${index}.txt`)) index += 1;
    return `pasted-text-${index}.txt`;
}

export function stickReasoningToBottom(node: HTMLElement, value: string) {
    let rafId = 0, pinned = true, lastValue = '', lastScrollTop = node.scrollTop, lastTouchY: number | null = null;
    const unpin = () => {
        pinned = false;
        if (rafId) { cancelAnimationFrame(rafId); rafId = 0; }
    };
    const onTouchEnd = () => { lastTouchY = null; };
    const listeners: Array<[keyof HTMLElementEventMap, EventListener]> = [
        ['wheel', e => { if ((e as WheelEvent).deltaY < 0) unpin(); }],
        ['touchstart', e => { lastTouchY = (e as TouchEvent).touches[0]?.clientY ?? null; }],
        ['touchmove', e => {
            const y = (e as TouchEvent).touches[0]?.clientY;
            if (typeof y === 'number') {
                if (lastTouchY !== null && y > lastTouchY) unpin();
                lastTouchY = y;
            }
        }],
        ['touchend', onTouchEnd],
        ['touchcancel', onTouchEnd],
        ['scroll', () => {
            const top = node.scrollTop;
            if (top < lastScrollTop) unpin();
            else pinned = node.scrollHeight - top - node.clientHeight <= 40;
            lastScrollTop = top;
            node.toggleAttribute('data-scrolled', top > 0);
        }],
    ];
    for (const [ev, fn] of listeners) node.addEventListener(ev, fn, { passive: true });
    const scroll = (v: string) => {
        if (!v || v === lastValue) { lastValue = v; return; }
        lastValue = v;
        if (!pinned || rafId) return;
        rafId = requestAnimationFrame(() => {
            rafId = 0;
            if (pinned) {
                const maxTop = Math.max(0, node.scrollHeight - node.clientHeight);
                node.scrollTop = maxTop;
                lastScrollTop = maxTop;
            }
        });
    };
    scroll(value);
    return {
        update: scroll,
        destroy() {
            for (const [ev, fn] of listeners) node.removeEventListener(ev, fn);
            if (rafId) { cancelAnimationFrame(rafId); rafId = 0; }
        },
    };
}

export function shortenDisplayPath(raw: string): string {
    const cleaned = raw.trim().replace(/^['"]|['"]$/g, '');
    if (!cleaned) return '';
    const normalized = cleaned.replace(/\\/g, '/').replace(/\/+$/, '');
    const tempMatch = normalized.match(/(?:^|\/)(?:var\/folders\/[^/]+\/[^/]+\/T|private\/tmp|tmp)\/[^/]+\/(.+)$/);
    const parts = (tempMatch?.[1] ?? normalized).split('/').filter(Boolean);
    return parts.length > 2 ? parts.slice(-2).join('/') : (tempMatch?.[1] ? parts.join('/') : normalized || cleaned);
}

export const basenameOf = (raw: string): string => {
    const shortened = shortenDisplayPath(raw);
    return shortened.split(/[\\/]/).filter(Boolean).pop() || shortened;
};

// Collapsed captions may be visible in a screen share. Never echo arbitrary arguments, URLs,
// descriptions or output. Only display a known program name or the basename of a local file.
export function formatToolInlinePreview(tc: V2ToolCall): string {
    const command = toolCommand(tc);
    if (command) {
        if ((tc.arguments as Record<string, unknown>).sensitive === true || command.length > 8192) return '';
        const raw = command.trimStart().split(/\s/, 1)[0];
        const program = raw.split(/[\\/]/).at(-1)?.toLowerCase().replace(/\.exe$/, '');
        return program && commandPreviewPrograms.has(program) ? program + (command.trim() === raw ? '' : ' …') : '';
    }
    if (!['read_file', 'edit_file', 'write_file', 'multi_edit_file', 'list_dir', 'delete_file'].includes(tc.name)) return '';
    const args = tc.arguments as Record<string, unknown> | undefined;
    const path = args?.path ?? args?.file_path ?? args?.filePath;
    return typeof path === 'string' && !/[\r\n?#=]/.test(path) ? basenameOf(path).slice(0, 80) : '';
}

export function formatPermissionReason(prompt: V2PermissionPrompt, currentLocale: Locale): string {
    const raw = (prompt.reason ?? '').trim();
    if (!raw) return t(currentLocale, 'chatPermission.ready');
    const lower = raw.toLowerCase();
    if (lower === 'computer control requires approval' || lower === 'workspace_auto profile requires approval for desktop control via computer') {
        return t(currentLocale, 'chatPermission.reasonComputerControl');
    }
    if (lower === 'workspace_auto profile requires approval for delete_file') return t(currentLocale, 'chatPermission.reasonDeleteFile');
    if (lower === 'command requested execution outside workspace sandbox') return t(currentLocale, 'chatPermission.reasonRequireEscalated');
    for (const [re, key, param, localizeTool] of PERMISSION_REASON_RULES) {
        const m = raw.match(re);
        if (m) {
            const val = localizeTool ? localizedToolName(currentLocale, m[1].trim()) : m[1].trim();
            return t(currentLocale, key, { [param]: val });
        }
    }
    return raw;
}

function parseJsonErrorMessage(jsonText: string): string {
    try {
        const parsed = JSON.parse(jsonText) as { error?: { message?: unknown }; message?: unknown; detail?: unknown };
        for (const c of [parsed?.error?.message, parsed?.message, parsed?.detail]) {
            if (typeof c === 'string' && c.trim()) return c.trim();
        }
    } catch { /* ignore */ }
    return '';
}

export function formatDisplayError(raw: string): string {
    const trimmed = raw.trim();
    if (!trimmed) return '';
    const statusJsonMatch = trimmed.match(/^(?:llm error:\s*)?(?:provider returned\s+)?status\s+(\d{3})\s*:\s*(\{[\s\S]*\})$/i);
    if (statusJsonMatch) {
        const msg = parseJsonErrorMessage(statusJsonMatch[2]);
        if (msg) return msg.includes(statusJsonMatch[1]) ? msg : `HTTP ${statusJsonMatch[1]} · ${msg}`;
    }
    const jsonIdx = trimmed.indexOf('{');
    if (jsonIdx > 0 && trimmed.endsWith('}')) {
        const msg = parseJsonErrorMessage(trimmed.slice(jsonIdx));
        if (msg) {
            const statusMatch = trimmed.slice(0, jsonIdx).replace(/[:\s]+$/, '').match(/\b([45]\d{2})\b/);
            return statusMatch && !msg.includes(statusMatch[1]) ? `HTTP ${statusMatch[1]} · ${msg}` : msg;
        }
    }
    return trimmed;
}

export function formatToolArguments(args: unknown): string {
    if (args === undefined || args === null) return '';
    if (typeof args === 'string') return args.trim();
    if (typeof args === 'object') {
        if (Array.isArray(args) ? args.length === 0 : Object.keys(args as Record<string, unknown>).length === 0) return '';
        try { return JSON.stringify(args, null, 2); } catch { return String(args); }
    }
    return String(args);
}

/** A broken stream is not evidence that each unfinished call failed. Keep
 * all reported results and let the next Core snapshot fill any missing ones. */
export function settleInterruptedToolCalls(msg: V2Message): V2Message {
    if (!msg.toolCalls?.some(tc => tc.status === 'running')) return msg;
    const status = msg.outcome?.status === 'cancelled' ? 'cancelled' as const : 'unknown' as const;
    return { ...msg, toolCalls: msg.toolCalls.map(tc => tc.status === 'running' ? { ...tc, status } : tc) };
}

export function mergeCanonicalWithPartialAssistant(
    canonicalMessages: V2Message[],
    preSendCount: number,
    partialAssistant: V2Message | undefined,
    hasAssistantOutput: boolean,
): V2Message[] {
    // Persisted history owns its statuses. It can include a newer turn by
    // the time this older request's refresh completes.
    const base = canonicalMessages;
    if (!hasAssistantOutput || !partialAssistant) return base;
    if (base.length > preSendCount && base.slice(preSendCount).some(m => m.role === 'assistant' && !isEmptyAssistantMessage(m))) return base;
    const merged = settleInterruptedToolCalls({ ...partialAssistant, streaming: false });
    const last = base[base.length - 1];
    if (last && isEmptyAssistantMessage(last)) {
        return [...base.slice(0, -1), merged];
    }
    return [...base, merged];
}

export function shouldShowMessageBody(msg: V2Message): boolean {
    const trimmed = msg.content?.trim() ?? '';
    if (msg.role === 'assistant' && msg.outcome?.error?.trim() === trimmed) return false;
    if (!msg.expertReplies?.length) return true;
    if (!trimmed) return false;
    if (msg.expertReplies.some(reply => reply.content.trim() === trimmed)) return false;
    const joined = msg.expertReplies.map(reply => reply.content.trim()).filter(Boolean).join('\n\n');
    if (trimmed === joined) return false;
    const headedJoined = msg.expertReplies
        .filter(reply => reply.content.trim())
        .map(reply => `### @${reply.expertName}\n\n${reply.content.trim()}`)
        .join('\n\n');
    return trimmed !== headedJoined;
}

export function isEmptyAssistantMessage(msg: V2Message): boolean {
    return (
        msg.role === 'assistant' && !msg.outcome && !msg.content.trim() && !(msg.reasoning ?? '').trim() &&
        !(msg.toolCalls?.length) && !(msg.uiSurfaces?.length) && !(msg.expertReplies?.length) &&
        !(msg.attachments?.length)
    );
}

export function bytesToBase64(bytes: Uint8Array): string {
    let binary = '';
    for (let i = 0; i < bytes.length; i += 0x8000) {
        binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
    }
    return btoa(binary);
}

export async function processAttachmentFiles(
    files: FileList | File[],
): Promise<{ added: V2Attachment[]; rejected: string[]; partial: string[] }> {
    const added: V2Attachment[] = [], rejected: string[] = [], partial: string[] = [];
    for (const file of Array.from(files)) {
        const label = file.name || (file.type.startsWith('image/') ? 'image' : 'file');
        try {
            if (file.type.startsWith('image/')) {
                if (file.size > MAX_IMAGE_ATTACHMENT_BYTES) { rejected.push(label); continue; }
                const dataUrl = await new Promise<string>((resolve, reject) => {
                    const reader = new FileReader();
                    reader.onload = () => resolve(String(reader.result ?? ''));
                    reader.onerror = () => reject(reader.error ?? new Error('Failed to read image'));
                    reader.readAsDataURL(file);
                });
                if (!dataUrl) { rejected.push(label); continue; }
                added.push({ name: file.name || 'image', mimeType: file.type, dataUrl });
                continue;
            }
            if (file.size > MAX_NON_IMAGE_ATTACHMENT_BYTES) { rejected.push(label); continue; }
            const ext = file.name.split('.').pop()?.toLowerCase() ?? '';
            const mimeType = file.type || INFERRED_MIME_BY_EXT[ext] || 'application/octet-stream';
            const dataBase64 = bytesToBase64(new Uint8Array(await file.arrayBuffer()));
            const parsed = await parseV2Attachment({ filename: file.name, mimeType, dataBase64 });
            if (parsed.status === 'unsupported') { added.push({ name: file.name, mimeType, dataBase64 }); continue; }
            let content = parsed.extracted ? parsed.text : '';
            let incomplete = parsed.truncated;
            if (parsed.ocrPages.length) {
                const scans = await import('./pdfScan').then(({ scanPDF }) => scanPDF(file, parsed.ocrPages)).catch(() => []);
                if (scans.length && parsed.pdfPlan) {
                    const bytes = new TextEncoder().encode(JSON.stringify({ plan: parsed.pdfPlan, supplements: scans }));
                    const merged = await parseV2Attachment({
                        filename: file.name, mimeType, operation: 'merge_pdf_pages', dataBase64: bytesToBase64(bytes),
                    }).catch(() => undefined);
                    if (merged?.extracted) { content = merged.text; incomplete = merged.truncated; }
                    else incomplete = true;
                } else if (scans.length) {
                    content = [content, ...scans.map(scan => `[Page ${scan.page}]\n${scan.text}`)].filter(Boolean).join('\n\n');
                    incomplete = true;
                }
            }
            if (!content.trim()) { rejected.push(label); continue; }
            const scalars = Array.from(content);
            if (incomplete || scalars.length > MAX_DOCUMENT_CHARS) partial.push(label);
            added.push({ name: file.name, mimeType, text: scalars.slice(0, MAX_DOCUMENT_CHARS).join('') });
        } catch {
            rejected.push(label);
        }
    }
    return { added, rejected, partial };
}
