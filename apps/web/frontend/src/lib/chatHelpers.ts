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

export function stickReasoningToBottom(node: HTMLElement, value: string) {
    let rafId = 0;
    let pinned = true;
    let lastValue = '';
    let lastScrollTop = node.scrollTop;
    let lastTouchY: number | null = null;
    const unpin = () => {
        pinned = false;
        if (rafId) {
            cancelAnimationFrame(rafId);
            rafId = 0;
        }
    };
    const onWheel = (event: WheelEvent) => {
        if (event.deltaY < 0) {
            unpin();
        }
    };
    const onTouchStart = (event: TouchEvent) => {
        lastTouchY = event.touches[0]?.clientY ?? null;
    };
    const onTouchMove = (event: TouchEvent) => {
        const currentY = event.touches[0]?.clientY;
        if (typeof currentY === 'number') {
            if (lastTouchY !== null && currentY > lastTouchY) {
                unpin();
            }
            lastTouchY = currentY;
        }
    };
    const onTouchEnd = () => {
        lastTouchY = null;
    };
    const onScroll = () => {
        const currentScrollTop = node.scrollTop;
        if (currentScrollTop < lastScrollTop) {
            unpin();
        } else {
            pinned = node.scrollHeight - currentScrollTop - node.clientHeight <= 40;
        }
        lastScrollTop = currentScrollTop;
    };
    node.addEventListener('wheel', onWheel, { passive: true });
    node.addEventListener('touchstart', onTouchStart, { passive: true });
    node.addEventListener('touchmove', onTouchMove, { passive: true });
    node.addEventListener('touchend', onTouchEnd, { passive: true });
    node.addEventListener('touchcancel', onTouchEnd, { passive: true });
    node.addEventListener('scroll', onScroll, { passive: true });
    const scroll = (v: string) => {
        if (!v || v === lastValue) {
            lastValue = v;
            return;
        }
        lastValue = v;
        if (!pinned || rafId) return;
        rafId = requestAnimationFrame(() => {
            rafId = 0;
            if (pinned) {
                const maxScrollTop = Math.max(0, node.scrollHeight - node.clientHeight);
                node.scrollTop = maxScrollTop;
                lastScrollTop = maxScrollTop;
            }
        });
    };
    scroll(value);
    return {
        update(next: string) {
            scroll(next);
        },
        destroy() {
            node.removeEventListener('wheel', onWheel);
            node.removeEventListener('touchstart', onTouchStart);
            node.removeEventListener('touchmove', onTouchMove);
            node.removeEventListener('touchend', onTouchEnd);
            node.removeEventListener('touchcancel', onTouchEnd);
            node.removeEventListener('scroll', onScroll);
            if (rafId) {
                cancelAnimationFrame(rafId);
                rafId = 0;
            }
        },
    };
}

export function shortenDisplayPath(raw: string): string {
    const cleaned = raw.trim().replace(/^['"]|['"]$/g, '');
    if (!cleaned) return '';
    const normalized = cleaned.replace(/\\/g, '/').replace(/\/+$/, '');
    const tempMatch = normalized.match(/(?:^|\/)(?:var\/folders\/[^/]+\/[^/]+\/T|private\/tmp|tmp)\/[^/]+\/(.+)$/);
    if (tempMatch?.[1]) {
        const parts = tempMatch[1].split('/').filter(Boolean);
        return parts.length > 2 ? parts.slice(-2).join('/') : parts.join('/');
    }
    const parts = normalized.split('/').filter(Boolean);
    if (parts.length > 2) return parts.slice(-2).join('/');
    return normalized || cleaned;
}

export function formatToolInlinePreview(tc: V2ToolCall, summary: string): string {
    const args =
        tc.arguments && typeof tc.arguments === 'object' && !Array.isArray(tc.arguments)
            ? (tc.arguments as Record<string, unknown>)
            : null;
    if (tc.status === 'failed' && summary) {
        const exitMatch = summary.match(/shell exited with status (\d+)[^:]*:\s*(.+)/i);
        if (exitMatch) {
            return `exit ${exitMatch[1]} · ${exitMatch[2].trim().split('\n')[0]}`;
        }
        const firstLine = summary.split('\n')[0].trim();
        return firstLine.replace(/\/(?:var\/folders\/[^\s]+|private\/tmp\/[^\s]+|tmp\/[^\s]+)/g, m => shortenDisplayPath(m));
    }
    if (args) {
        if (typeof args.description === 'string' && args.description.trim()) {
            return args.description.trim().split('\n')[0];
        }
        for (const key of ['path', 'file_path', 'filePath', 'target_path', 'target']) {
            if (typeof args[key] === 'string' && args[key].trim()) {
                const shortened = shortenDisplayPath(args[key]);
                const basename = shortened.split(/[\\/]/).filter(Boolean).pop() || shortened;
                return basename;
            }
        }
        for (const key of ['command', 'cmd', 'query', 'pattern', 'url', 'uri']) {
            if (typeof args[key] === 'string' && args[key].trim()) {
                return args[key].trim().split('\n')[0];
            }
        }
    }
    if (summary) {
        const firstLine = summary.split('\n')[0].trim();
        const readMatch = firstLine.match(/^Read\s+(.+?)(\s*\([^)]+\))?$/i);
        if (readMatch) {
            const shortened = shortenDisplayPath(readMatch[1]);
            const file = shortened.split(/[\\/]/).filter(Boolean).pop() || shortened;
            return `${file}${readMatch[2] ?? ''}`;
        }
        const wroteMatch = firstLine.match(/^Wrote\s+(.+?)(\s*\([^)]+\))?$/i);
        if (wroteMatch) {
            const shortened = shortenDisplayPath(wroteMatch[1]);
            const file = shortened.split(/[\\/]/).filter(Boolean).pop() || shortened;
            return `${file}${wroteMatch[2] ?? ''}`;
        }
        return firstLine.replace(/\/(?:var\/folders\/[^\s]+|private\/tmp\/[^\s]+|tmp\/[^\s]+)/g, m => shortenDisplayPath(m));
    }
    return '';
}

export function formatPermissionReason(prompt: V2PermissionPrompt, currentLocale: Locale): string {
    const raw = (prompt.reason ?? '').trim();
    if (!raw) return t(currentLocale, 'chatPermission.ready');
    const rule = raw.match(/^matched (?:Default|Project|ProjectLocal|User|CliOverride) rule for '(.+)'$/);
    if (rule) {
        return t(currentLocale, 'chatPermission.reasonRule', { detail: localizedToolName(currentLocale, rule[1]) });
    }
    const lower = raw.toLowerCase();
    if (lower === 'computer control requires approval' || lower === 'workspace_auto profile requires approval for desktop control via computer') {
        return t(currentLocale, 'chatPermission.reasonComputerControl');
    }
    if (lower === 'workspace_auto profile requires approval for delete_file') {
        return t(currentLocale, 'chatPermission.reasonDeleteFile');
    }
    const overwriteMatch = raw.match(/^cautious profile requires approval to overwrite existing file via (\S+)$/i);
    if (overwriteMatch) {
        return t(currentLocale, 'chatPermission.overwriteRequiresApproval', {
            tool: localizedToolName(currentLocale, overwriteMatch[1]),
        });
    }
    const outsideMatch = raw.match(/^workspace_auto profile requires approval for (.+) outside workspace$/i);
    if (outsideMatch) {
        return t(currentLocale, 'chatPermission.reasonOutsideWorkspace', {
            tool: localizedToolName(currentLocale, outsideMatch[1].trim()),
        });
    }
    const mcpMatch = raw.match(/^workspace_auto profile requires approval for mutating mcp tool (.+)$/i);
    if (mcpMatch) {
        return t(currentLocale, 'chatPermission.reasonMutatingMcp', {
            tool: localizedToolName(currentLocale, mcpMatch[1].trim()),
        });
    }
    const netMatch = raw.match(/^workspace_auto profile requires approval for network tool (.+)$/i);
    if (netMatch) {
        return t(currentLocale, 'chatPermission.reasonNetworkTool', {
            tool: localizedToolName(currentLocale, netMatch[1].trim()),
        });
    }
    const gitMatch = raw.match(/^workspace_auto profile requires approval for destructive git action '(.+)'$/i);
    if (gitMatch) {
        return t(currentLocale, 'chatPermission.reasonDestructiveGit', { detail: gitMatch[1].trim() });
    }
    const shellMatch = raw.match(/^dangerous shell command \((.+)\) requires approval$/i);
    if (shellMatch) {
        return t(currentLocale, 'chatPermission.reasonDangerousShell', { detail: shellMatch[1].trim() });
    }
    const metaMatch = raw.match(/^modifying protected workspace metadata '(.+)' requires approval$/i);
    if (metaMatch) {
        return t(currentLocale, 'chatPermission.reasonProtectedMetadata', { detail: metaMatch[1].trim() });
    }
    const sandboxEscMatch = raw.match(/^command failed inside workspace sandbox \((.+)\)\. run outside sandbox\?$/i);
    if (sandboxEscMatch) {
        return t(currentLocale, 'chatPermission.reasonSandboxEscalation', { detail: sandboxEscMatch[1].trim() });
    }
    if (lower === 'command requested execution outside workspace sandbox') {
        return t(currentLocale, 'chatPermission.reasonRequireEscalated');
    }
    const sensitiveMatch = raw.match(/^sensitive file (?:read|access) requires confirmation:\s*(.+)$/i);
    if (sensitiveMatch) {
        return t(currentLocale, 'chatPermission.reasonSensitiveFile', { detail: sensitiveMatch[1].trim() });
    }
    const outboundMatch = raw.match(/^outbound external send via '(.+)' requires confirmation$/i);
    if (outboundMatch) {
        return t(currentLocale, 'chatPermission.reasonOutboundSend', {
            tool: localizedToolName(currentLocale, outboundMatch[1].trim()),
        });
    }
    const switchWsMatch = raw.match(/^switch active workspace to '([^']+)'/i);
    if (switchWsMatch) {
        return t(currentLocale, 'chatPermission.reasonSwitchWorkspace', { path: switchWsMatch[1].trim() });
    }
    const cautiousMatch = raw.match(/^(?:(?:cautious|workspace_auto) profile requires approval for|approval required for)\s+(.+)$/i);
    if (cautiousMatch) {
        return t(currentLocale, 'chatPermission.cautiousRequiresApproval', {
            tool: localizedToolName(currentLocale, cautiousMatch[1].trim()),
        });
    }
    return raw;
}

export function formatDisplayError(raw: string): string {
    const trimmed = raw.trim();
    if (!trimmed) return '';
    const statusJsonMatch = trimmed.match(/^(?:llm error:\s*)?(?:provider returned\s+)?status\s+(\d{3})\s*:\s*(\{[\s\S]*\})$/i);
    if (statusJsonMatch) {
        const status = statusJsonMatch[1];
        try {
            const parsed = JSON.parse(statusJsonMatch[2]) as {
                error?: { message?: unknown; code?: unknown };
                message?: unknown;
                detail?: unknown;
            };
            const msg =
                (typeof parsed?.error?.message === 'string' && parsed.error.message.trim()) ||
                (typeof parsed?.message === 'string' && parsed.message.trim()) ||
                (typeof parsed?.detail === 'string' && parsed.detail.trim()) ||
                '';
            if (msg) {
                return msg.includes(status) ? msg : `HTTP ${status} · ${msg}`;
            }
        } catch {
            // Fall through to generic cleanup.
        }
    }
    const jsonIdx = trimmed.indexOf('{');
    if (jsonIdx > 0 && trimmed.endsWith('}')) {
        const prefix = trimmed.slice(0, jsonIdx).replace(/[:\s]+$/, '');
        try {
            const parsed = JSON.parse(trimmed.slice(jsonIdx)) as {
                error?: { message?: unknown };
                message?: unknown;
                detail?: unknown;
            };
            const msg =
                (typeof parsed?.error?.message === 'string' && parsed.error.message.trim()) ||
                (typeof parsed?.message === 'string' && parsed.message.trim()) ||
                (typeof parsed?.detail === 'string' && parsed.detail.trim()) ||
                '';
            if (msg) {
                const statusMatch = prefix.match(/\b([45]\d{2})\b/);
                if (statusMatch && !msg.includes(statusMatch[1])) {
                    return `HTTP ${statusMatch[1]} · ${msg}`;
                }
                return msg;
            }
        } catch {
            // Keep original message.
        }
    }
    return trimmed;
}

export function formatToolArguments(args: unknown): string {
    if (args === undefined || args === null) return '';
    if (typeof args === 'string') return args.trim();
    if (typeof args === 'object') {
        if (Array.isArray(args) && args.length === 0) return '';
        if (!Array.isArray(args) && Object.keys(args as Record<string, unknown>).length === 0) return '';
        try {
            return JSON.stringify(args, null, 2);
        } catch {
            return String(args);
        }
    }
    return String(args);
}

export function markRunningToolCallsFailed(msg: V2Message): V2Message {
    if (!msg.toolCalls?.some(tc => tc.status === 'running')) return msg;
    return {
        ...msg,
        toolCalls: msg.toolCalls.map(tc =>
            tc.status === 'running' ? { ...tc, status: 'failed' as const } : tc,
        ),
    };
}

export function mergeCanonicalWithPartialAssistant(
    canonicalMessages: V2Message[],
    preSendCount: number,
    partialAssistant: V2Message | undefined,
    hasAssistantOutput: boolean,
): V2Message[] {
    const base = canonicalMessages.map((m, idx) =>
        idx === canonicalMessages.length - 1 ? markRunningToolCallsFailed(m) : m,
    );
    if (!hasAssistantOutput || !partialAssistant) return base;
    const hasPersistedAssistant =
        base.length > preSendCount &&
        base.slice(preSendCount).some(m => m.role === 'assistant');
    if (hasPersistedAssistant) return base;
    return [...base, markRunningToolCallsFailed({ ...partialAssistant, streaming: false })];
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
        msg.role === 'assistant' &&
        !msg.outcome &&
        !msg.content.trim() &&
        !(msg.reasoning ?? '').trim() &&
        !(msg.toolCalls?.length) &&
        !(msg.uiSurfaces?.length) &&
        !(msg.expertReplies?.length)
    );
}

export function bytesToBase64(bytes: Uint8Array): string {
    let binary = '';
    const chunk = 0x8000;
    for (let i = 0; i < bytes.length; i += chunk) {
        binary += String.fromCharCode(...bytes.subarray(i, i + chunk));
    }
    return btoa(binary);
}

export async function processAttachmentFiles(
    files: FileList | File[],
): Promise<{ added: V2Attachment[]; rejected: string[]; partial: string[] }> {
    const list = Array.from(files);
    const added: V2Attachment[] = [];
    const rejected: string[] = [];
    const partial: string[] = [];
    for (const file of list) {
        const label = file.name || (file.type.startsWith('image/') ? 'image' : 'file');
        try {
            if (file.type.startsWith('image/')) {
                if (file.size > MAX_IMAGE_ATTACHMENT_BYTES) {
                    rejected.push(label);
                    continue;
                }
                const dataUrl = await new Promise<string>((resolve, reject) => {
                    const reader = new FileReader();
                    reader.onload = () => resolve(String(reader.result ?? ''));
                    reader.onerror = () => reject(reader.error ?? new Error('Failed to read image'));
                    reader.readAsDataURL(file);
                });
                if (!dataUrl) {
                    rejected.push(label);
                    continue;
                }
                added.push({ name: file.name || 'image', mimeType: file.type, dataUrl });
                continue;
            }
            if (file.size > MAX_NON_IMAGE_ATTACHMENT_BYTES) {
                rejected.push(label);
                continue;
            }
            const ext = file.name.split('.').pop()?.toLowerCase() ?? '';
            const inferredMimeByExt: Record<string, string> = {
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
            };
            const mimeType = file.type || inferredMimeByExt[ext] || 'application/octet-stream';
            const parsed = await parseV2Attachment({
                filename: file.name,
                mimeType,
                dataBase64: bytesToBase64(new Uint8Array(await file.arrayBuffer())),
            });
            let content = parsed.extracted ? parsed.text : '';
            let incomplete = parsed.truncated;
            if (parsed.ocrPages.length) {
                const scans = await import('./pdfScan')
                    .then(({ scanPDF }) => scanPDF(file, parsed.ocrPages))
                    .catch(() => []);
                if (scans.length && parsed.pdfPlan) {
                    const bytes = new TextEncoder().encode(JSON.stringify({ plan: parsed.pdfPlan, supplements: scans }));
                    const merged = await parseV2Attachment({
                        filename: file.name, mimeType, operation: 'merge_pdf_pages',
                        dataBase64: bytesToBase64(bytes),
                    }).catch(() => undefined);
                    if (merged?.extracted) {
                        content = merged.text;
                        incomplete = merged.truncated;
                    } else {
                        incomplete = true;
                    }
                } else if (scans.length) {
                    // Older Hosts lack a page plan. Preserve their text verbatim.
                    content = [content, ...scans.map(scan => `[Page ${scan.page}]\n${scan.text}`)]
                        .filter(Boolean).join('\n\n');
                    incomplete = true;
                }
            }
            if (!content.trim()) {
                rejected.push(label);
                continue;
            }
            // Preserve Unicode scalar boundaries at the conversation budget.
            const scalars = Array.from(content);
            // Keep Core's extracted text available for turn-local read_file queries.
            if (incomplete || scalars.length > MAX_DOCUMENT_CHARS) partial.push(label);
            const parsedText = scalars.slice(0, MAX_DOCUMENT_CHARS).join('');
            added.push({ name: file.name, mimeType, text: parsedText });
        } catch {
            rejected.push(label);
        }
    }
    return { added, rejected, partial };
}
