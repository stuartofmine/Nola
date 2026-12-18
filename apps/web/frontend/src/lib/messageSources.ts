import { genericLinkLabels } from './corePresentationPolicy.ts';
import { inlineText, parseMarkdown, type InlineNode, type MarkdownBlock } from './markdown.ts';

export interface MessageSourceItem {
    url: string;
    title: string;
    host: string;
}

function isMeaningfulTitle(label: string): boolean {
    if (!label) return false;
    if (/^\[?\d+\]?$/.test(label)) return false;
    if (/^https?:\/\//i.test(label)) return false;
    if (genericLinkLabels.includes(label.toLowerCase())) return false;
    return true;
}

function fallbackTitleFromUrl(parsed: URL): string {
    const host = parsed.host;
    const segment = parsed.pathname.split('/').filter(Boolean).at(-1);
    if (!segment) return host;
    try {
        const tail = decodeURIComponent(segment).replace(/[-_]+/g, ' ').trim();
        const shortTail = tail.length > 48 ? `${tail.slice(0, 47)}…` : tail;
        return shortTail ? `${host} · ${shortTail}` : host;
    } catch {
        return host;
    }
}

/** Walk only clickable Markdown links, in reading order. The AST already validates each href. */
export function extractMessageSources(markdown: string | null | undefined): MessageSourceItem[] {
    if (!markdown) return [];
    const byUrl = new Map<string, MessageSourceItem>();

    function visitInlines(nodes: InlineNode[]) {
        for (const node of nodes) {
            if (node.kind === 'link') {
                if (!node.href || node.children.some(child => child.kind === 'image')) continue;
                const existing = byUrl.get(node.href);
                if (existing?.title) continue;
                const title = [inlineText(node.children), node.title ?? '']
                    .map(value => value.replace(/\s+/g, ' ').trim())
                    .find(isMeaningfulTitle) ?? '';
                if (existing) {
                    existing.title = title;
                } else {
                    byUrl.set(node.href, { url: node.href, title, host: new URL(node.href).host });
                }
            } else if ('children' in node) {
                visitInlines(node.children);
            }
        }
    }

    function visitBlocks(blocks: MarkdownBlock[]) {
        for (const block of blocks) {
            switch (block.kind) {
                case 'paragraph': case 'heading': visitInlines(block.children); break;
                case 'quote': visitBlocks(block.children); break;
                case 'list':
                    for (const item of block.items) visitBlocks(item.children);
                    break;
                case 'table':
                    block.header.forEach(visitInlines);
                    for (const row of block.rows) row.forEach(visitInlines);
                    break;
            }
        }
    }

    if (!markdown || (!markdown.includes('http://') && !markdown.includes('https://'))) {
        return [];
    }
    visitBlocks(parseMarkdown(markdown));
    for (const source of byUrl.values()) {
        if (!source.title) source.title = fallbackTitleFromUrl(new URL(source.url));
    }
    return [...byUrl.values()];
}
