import { excerptLinkPattern } from './corePresentationPolicy.ts';
import { safeExternalHttpUrl } from './safeUrl.ts';
import { Lexer, Marked, Tokenizer } from 'marked';
import type { Links, Token, Tokens, TokenizerExtension } from 'marked';
import { decodeHTML } from 'entities';

export type InlineNode =
    | { kind: 'text' | 'code' | 'math'; text: string }
    | { kind: 'strong' | 'em' | 'del'; children: InlineNode[] }
    | { kind: 'link'; children: InlineNode[]; href?: string; title?: string }
    | { kind: 'image'; text: string; href?: string }
    | { kind: 'br' };
export type MarkdownBlock =
    | { kind: 'paragraph'; children: InlineNode[] }
    | { kind: 'heading'; depth: number; children: InlineNode[] }
    | { kind: 'code'; text: string; language: string }
    | { kind: 'math'; text: string }
    | { kind: 'quote'; children: MarkdownBlock[] }
    | { kind: 'list'; ordered: boolean; start: number; items: { checked?: boolean; children: MarkdownBlock[] }[] }
    | { kind: 'table'; header: InlineNode[][]; rows: InlineNode[][][]; align: ('left' | 'center' | 'right' | null)[] }
    | { kind: 'hr' };

export type SearchMatch = {
    start: number;
    end: number;
    blockIndex: number;
    blockStart: number;
    blockEnd: number;
};

type TextSegment = {
    blockOffset: number;
    text: string;
};

export type MarkdownBlockMetric = {
    block: MarkdownBlock;
    text: string;
    offset: number;
    length: number;
    segments: readonly TextSegment[];
};

export type StreamingMarkdownSnapshot = {
    readonly blocks: MarkdownBlock[];
    readonly stableBlocks: readonly MarkdownBlock[];
    readonly tailBlocks: readonly MarkdownBlock[];
    stablePrefixSource: string;
    mutableTailSource: string;
    stableBlockCount: number;
    readonly text: string;
    readonly stableTextLength: number;
    readonly tailText: string;
    readonly blockMetrics: readonly MarkdownBlockMetric[];
    offsetOf(node: object): number;
    blockIdOf(block: MarkdownBlock): string | undefined;
};

const MARKED_OPTIONS = { gfm: true, breaks: false } as const;

type MathToken = Tokens.Generic & {
    type: 'mathBlock' | 'mathInline';
    text: string;
};

const MATH_OPENERS = /\$|\\[(\[]/g;

function matchInlineMath(src: string, offset: number): { raw: string; text: string } | null {
    // Display delimiters can also follow a label on the same line.
    const opener = src[offset] === '\\' ? src[offset + 1] : undefined;
    const close = opener === '(' ? ')' : opener === '[' ? ']' : undefined;
    const bodyStart = offset + (close ? 2 : 1);
    if (!close) {
        if (src[offset] !== '$' || src[offset + 1] === '$') return null;
        if (offset > 0 && (src[offset - 1] === '\\' || /[A-Za-z0-9]/.test(src[offset - 1]))) return null;
        if (!src[bodyStart] || /[ \t\n\r]/.test(src[bodyStart])) return null;
    }

    let braceDepth = 0;
    for (let i = bodyStart; i < src.length; i++) {
        const ch = src[i];
        if (close !== ']' && (ch === '\n' || ch === '\r')) return null;
        if (ch === '\\') {
            if (close && src[i + 1] === close) {
                const text = src.slice(bodyStart, i).trim();
                if (braceDepth !== 0 || !text) return null;
                return { raw: src.slice(offset, i + 2), text };
            }
            if (close && src[i + 1] === opener) return null;
            if (i + 1 < src.length && src[i + 1] !== '\n' && src[i + 1] !== '\r') {
                i++;
                continue;
            }
            return null;
        }
        if (ch === '{') {
            braceDepth++;
            continue;
        }
        if (ch === '}') {
            braceDepth--;
            if (braceDepth < 0) return null;
            continue;
        }
        if (!close && ch === '$') {
            if (src[i + 1] === '$') return null;
            const beforeClose = src[i - 1];
            if (!beforeClose || beforeClose === ' ' || beforeClose === '\t') return null;
            const afterClose = src[i + 1];
            if (afterClose && afterClose >= '0' && afterClose <= '9') return null;
            if (braceDepth !== 0) return null;
            const tex = src.slice(offset + 1, i);
            if (!tex.trim()) return null;
            return { raw: src.slice(offset, i + 1), text: tex };
        }
    }
    return null;
}

// Keep conversation previews plain text without exposing TeX delimiters.
export function mathPreviewText(raw: string): string {
    const source = raw.replace(/\$\$([\s\S]*?)\$\$/g, '\\[$1\\]');
    let result = '';
    let cursor = 0;
    for (const { index } of source.matchAll(MATH_OPENERS)) {
        if (index < cursor) continue;
        const math = matchInlineMath(source, index);
        if (!math) continue;
        result += source.slice(cursor, index) + math.text.replace(/\\([A-Za-z]+)/g, (raw, name) => {
            if (Object.hasOwn(MATH_GREEK, name)) return MATH_GREEK[name];
            if (Object.hasOwn(MATH_SYMBOLS, name)) return MATH_SYMBOLS[name];
            return raw;
        });
        cursor = index + math.raw.length;
    }
    return result + source.slice(cursor);
}

const mathBlockExtension: TokenizerExtension = {
    name: 'mathBlock',
    level: 'block',
    start(src: string) {
        const match = src.match(/(?:^|\n)[ \t]{0,3}(?:\$\$|\\\[)/);
        if (!match || match.index === undefined) return undefined;
        return match[0].startsWith('\n') ? match.index + 1 : match.index;
    },
    tokenizer(src: string) {
        const bracket = /^[ \t]{0,3}\\\[/.test(src);
        const close = bracket ? '\\]' : '$$';
        const singleLine = bracket
            ? /^[ \t]{0,3}\\\[([^\n]+?)\\\][ \t]*(?:\n|$)/.exec(src)
            : /^[ \t]{0,3}\$\$(?!\$)([^\n]+?)\$\$[ \t]*(?:\n|$)/.exec(src);
        if (singleLine && !singleLine[1].includes(close)) {
            const tex = singleLine[1].trim();
            if (tex.length > 0) {
                return { type: 'mathBlock', raw: singleLine[0], text: tex };
            }
        }
        const openLine = /^[ \t]{0,3}(?:\$\$|\\\[)[ \t]*\n/.exec(src);
        if (openLine) {
            let cursor = openLine[0].length;
            const bodyStart = cursor;
            while (cursor < src.length) {
                const nl = src.indexOf('\n', cursor);
                const lineEnd = nl === -1 ? src.length : nl;
                const line = src.slice(cursor, lineEnd);
                if (line.trim() === close && !/^[ \t]{4}/.test(line)) {
                    const tex = src.slice(bodyStart, cursor).trim();
                    if (tex.length > 0) {
                        const rawEnd = nl === -1 ? src.length : nl + 1;
                        return { type: 'mathBlock', raw: src.slice(0, rawEnd), text: tex };
                    }
                    return undefined;
                }
                if (line.trim().length === 0) return undefined;
                if (nl === -1) break;
                cursor = nl + 1;
            }
        }
        return undefined;
    },
};

const mathInlineExtension: TokenizerExtension = {
    name: 'mathInline',
    level: 'inline',
    start(src: string) {
        // Let the tokenizer consume TeX before Markdown treats \( as an escape.
        for (const match of src.matchAll(MATH_OPENERS)) {
            if (matchInlineMath(src, match.index)) return match.index;
        }
        return undefined;
    },
    tokenizer(src: string) {
        const matched = matchInlineMath(src, 0);
        if (!matched) return undefined;
        return { type: 'mathInline', raw: matched.raw, text: matched.text };
    },
};

const markdownParser = new Marked(MARKED_OPTIONS);
markdownParser.use({
    extensions: [mathBlockExtension, mathInlineExtension],
    tokenizer: {
        url(src) {
            const link = Tokenizer.prototype.url.call(this, src);
            if (!link || !/^https?:\/\//i.test(link.raw)) return link;

            // GFM may consume adjacent CJK prose or drop the last ')' of a nested path.
            // Leave the suffix in the lexer for both streaming and complete messages.
            let end = link.raw.search(/[。，；：！？）】》」』]/);
            if (end < 0) end = link.raw.length;
            let balance = 0;
            for (let i = 0; i < end; i++) {
                if (src[i] === '(') balance++;
                if (src[i] === ')' && --balance < 0) {
                    end = i;
                    break;
                }
            }
            while (balance > 0 && src[end] === ')') {
                end++;
                balance--;
            }
            if (end === link.raw.length) return link;
            const text = src.slice(0, end);
            return { ...link, raw: text, href: text, text, tokens: [{ type: 'text', raw: text, text }] };
        },
    },
});

// No model-generated URL can invoke a browser/app protocol or expose URL credentials.
// Local document links need a separate, authorized host-file contract.
export function markdownHref(value: string): string | undefined {
    const text = decodeHTML(value).trim();
    if (/[\u0000-\u0020\u007f]/.test(text)) return;
    return safeExternalHttpUrl(text) ?? undefined;
}

export function markdownImageHref(value: string): string | undefined {
    const text = decodeHTML(value).trim();
    if (!text || /[\u0000-\u0020\u007f]/.test(text)) return;
    if (text.startsWith('/api/chat/')) {
        if (text.startsWith('//') || text.includes('..') || text.includes('\\')) return;
        return text;
    }
    return safeExternalHttpUrl(text) ?? undefined;
}

const SAFE_INLINE_HTML_RE = /<(b|strong|i|em|code|s|del)>([\s\S]*?)<\/\1>/gi;

function normalizeSafeInlineHtml(source: string): string {
    if (!source.includes('<')) return source;
    // Protect inline code spans from HTML tag replacement.
    const parts = source.split(/(`+[^`]*`+)/g);
    for (let i = 0; i < parts.length; i += 2) {
        parts[i] = parts[i].replace(SAFE_INLINE_HTML_RE, (_m, tag: string, inner: string) => {
            const lower = tag.toLowerCase();
            if (lower === 'b' || lower === 'strong') return `**${inner}**`;
            if (lower === 'i' || lower === 'em') return `*${inner}*`;
            if (lower === 'code') return `\`${inner.replace(/`/g, '')}\``;
            if (lower === 's' || lower === 'del') return `~~${inner}~~`;
            return inner;
        });
    }
    return parts.join('');
}

function tableCellInlines(cell: Tokens.TableCell): InlineNode[] {
    const rawText = cell.text ?? '';
    if (/<(b|strong|i|em|code|s|del)>/i.test(rawText)) {
        const normalized = prepareMarkdown(normalizeSafeInlineHtml(rawText));
        try {
            const reparsed = markdownParser.lexer(normalized);
            const first = reparsed[0];
            if (first && 'tokens' in first && Array.isArray((first as Tokens.Paragraph).tokens)) {
                return inline((first as Tokens.Paragraph).tokens);
            }
        } catch {
            // Fall through to original tokens.
        }
    }
    return inline(cell.tokens);
}

function inlineNodesToMarkdown(nodes: readonly InlineNode[]): string {
    return nodes.map((node): string => {
        switch (node.kind) {
            case 'text': return node.text;
            case 'code': return `\`${node.text}\``;
            case 'math': return `$${node.text}$`;
            case 'strong': return `**${inlineNodesToMarkdown(node.children)}**`;
            case 'em': return `*${inlineNodesToMarkdown(node.children)}*`;
            case 'del': return `~~${inlineNodesToMarkdown(node.children)}~~`;
            case 'br': return '<br>';
            case 'link': {
                const label = inlineNodesToMarkdown(node.children);
                return node.href ? `[${label}](${node.href})` : label;
            }
            case 'image': return node.href ? `![${node.text}](${node.href})` : node.text;
        }
    }).join('');
}

export function serializeTableToMarkdown(
    header: readonly (readonly InlineNode[])[],
    rows: readonly (readonly (readonly InlineNode[])[])[],
    align: readonly ('left' | 'center' | 'right' | null)[],
): string {
    const escapeCell = (cells: readonly InlineNode[]) =>
        inlineNodesToMarkdown(cells).replace(/\r?\n/g, '<br>').replace(/\|/g, '\\|').trim();
    const headLine = `| ${header.map(escapeCell).join(' | ')} |`;
    const sepLine = `| ${header.map((_, idx) => {
        const a = align[idx];
        if (a === 'center') return ':---:';
        if (a === 'right') return '---:';
        if (a === 'left') return ':---';
        return '---';
    }).join(' | ')} |`;
    const bodyLines = rows.map(row => `| ${header.map((_, idx) => escapeCell(row[idx] ?? [])).join(' | ')} |`);
    return [headLine, sepLine, ...bodyLines].join('\n');
}

function inline(tokens: Token[], depth = 0): InlineNode[] {
    return tokens.flatMap((token): InlineNode[] => {
        if (depth > 48) return [{ kind: 'text', text: token.raw }];
        switch (token.type) {
            // Marked nests the checkbox in a paragraph for loose lists. The list renders it.
            case 'checkbox': return [];
            case 'strong': case 'em': case 'del':
                return [{ kind: token.type, children: inline((token as Tokens.Strong).tokens, depth + 1) }];
            case 'codespan': return [{ kind: 'code', text: withoutJoiners((token as Tokens.Codespan).text) }];
            case 'mathInline': return [{ kind: 'math', text: withoutJoiners((token as MathToken).text) }];
            case 'br': return [{ kind: 'br' }];
            case 'html': {
                if (/^<br\s*\/?>$/i.test((token.raw || '').trim())) {
                    return [{ kind: 'br' }];
                }
                return [{ kind: 'text', text: token.raw || '' }];
            }
            case 'link': {
                const link = token as Tokens.Link;
                return [{ kind: 'link', children: inline(link.tokens, depth + 1), href: markdownHref(link.href), title: link.title ? decodeHTML(link.title) : undefined }];
            }
            case 'image': {
                const image = token as Tokens.Image;
                return [{ kind: 'image', text: decodeHTML(image.text), href: markdownImageHref(image.href) }];
            }
            case 'text': {
                const text = token as Tokens.Text;
                if (text.tokens) return inline(text.tokens, depth + 1);
                const value = decodeHTML(withoutJoiners(text.text));
                return value ? [{ kind: 'text', text: value }] : [];
            }
            // HTML is deliberately text, never an innerHTML/{@html} sink.
            case 'escape': return [{ kind: 'text', text: (token as Tokens.Escape).text }];
            default: return [{ kind: 'text', text: token.raw }];
        }
    });
}

function blocks(tokens: Token[], depth = 0): MarkdownBlock[] {
    return tokens.flatMap((token): MarkdownBlock[] => {
        if (depth > 48) return [{ kind: 'paragraph', children: [{ kind: 'text', text: token.raw }] }];
        switch (token.type) {
            case 'space': case 'def': case 'checkbox': return [];
            case 'hr': return [{ kind: 'hr' }];
            case 'paragraph': case 'text': return [{ kind: 'paragraph', children: inline((token as Tokens.Paragraph).tokens ?? [token]) }];
            case 'heading': {
                const heading = token as Tokens.Heading;
                return [{ kind: 'heading', depth: heading.depth, children: inline(heading.tokens) }];
            }
            case 'code': {
                const code = token as Tokens.Code;
                return [{ kind: 'code', text: code.text, language: code.lang?.split(/\s/)[0] ?? '' }];
            }
            case 'mathBlock': return [{ kind: 'math', text: (token as MathToken).text }];
            case 'blockquote': return [{ kind: 'quote', children: blocks((token as Tokens.Blockquote).tokens, depth + 1) }];
            case 'list': {
                const list = token as Tokens.List;
                return [{ kind: 'list', ordered: list.ordered, start: typeof list.start === 'number' ? list.start : 1,
                    items: list.items.map(item => ({ checked: item.task ? !!item.checked : undefined, children: blocks(item.tokens, depth + 1) })) }];
            }
            case 'table': {
                const table = token as Tokens.Table;
                return [{ kind: 'table', header: table.header.map(cell => tableCellInlines(cell)),
                    rows: table.rows.map(row => row.map(cell => tableCellInlines(cell))), align: table.align }];
            }
            default: return [{ kind: 'paragraph', children: [{ kind: 'text', text: token.raw }] }];
        }
    });
}

const isAsciiAlnum = (c: number) => (c >= 0x30 && c <= 0x39) || (c >= 0x41 && c <= 0x5A) || (c >= 0x61 && c <= 0x7A);
const isForbiddenUrlPreceding = (c: number) => isAsciiAlnum(c) || c === 0x3D || c === 0x22 || c === 0x27 || c === 0x3C || c === 0x28 || c === 0x5F || c === 0x2D;
const isUrlTerminator = (source: string, idx: number): boolean => {
    const c = source.charCodeAt(idx);
    return c <= 0x20 || c === 0x7F || c === 0xA0 || c === 0x3C || c === 0x3E || c === 0x22 || c === 0x27 || c === 0x60
        || (c >= 0x2000 && c <= 0x206F) || (c >= 0x3000 && c <= 0x30FF) || (c >= 0x3400 && c <= 0x4DBF)
        || (c >= 0x4E00 && c <= 0x9FFF) || (c >= 0xAC00 && c <= 0xD7AF) || (c >= 0xF900 && c <= 0xFAFF)
        || (c >= 0xFE30 && c <= 0xFE4F) || (c >= 0xFF00 && c <= 0xFFEF) || /\s/.test(source[idx]);
};

function matchHttpSchemeLength(source: string, i: number): number {
    if (i + 7 > source.length) return 0;
    const prefix = source.slice(i, i + 8).toLowerCase();
    return prefix.startsWith('https://') ? 8 : prefix.startsWith('http://') ? 7 : 0;
}

function skipBacktickSpan(source: string, start: number): number {
    const len = source.length;
    let run = 1;
    while (start + run < len && source[start + run] === '`') run++;
    let k = start + run;
    while (k < len) {
        if (source[k] === '`') {
            let closeRun = 1;
            while (k + closeRun < len && source[k + closeRun] === '`') closeRun++;
            if (closeRun === run) return k + closeRun;
            k += closeRun;
        } else k++;
    }
    return start + run;
}

export function delimitBareWebURLs(source: string): string {
    if (!/https?:\/\//i.test(source)) return source;
    const len = source.length;
    let out = '', i = 0, atLineStart = true, fenceChar = '', fenceLen = 0;

    const findBalancedParenEnd = (openParen: number): number => {
        let depth = 0;
        for (let j = openParen; j < len; j++) {
            const ch = source[j];
            if (ch === '\\' && j + 1 < len) { j++; continue; }
            if (ch === '\n' && source[j + 1] === '\n') return -1;
            if (ch === '(') depth++;
            else if (ch === ')' && --depth === 0) return j + 1;
        }
        return -1;
    };

    const findInlineLinkEnd = (openBracket: number): number => {
        let depth = 0;
        for (let j = openBracket; j < len; j++) {
            const ch = source[j];
            if (ch === '\\' && j + 1 < len) { j++; continue; }
            if (ch === '\n' && source[j + 1] === '\n') return -1;
            if (ch === '`') { j = skipBacktickSpan(source, j) - 1; continue; }
            if (ch === '[') depth++;
            else if (ch === ']' && --depth === 0) return source[j + 1] === '(' ? findBalancedParenEnd(j + 1) : -1;
        }
        return -1;
    };

    const trimTrailingPunctuation = (start: number, end: number): number => {
        while (end > start) {
            const last = source.charCodeAt(end - 1);
            if (last === 0x2E || last === 0x2C || last === 0x3B || last === 0x3A || last === 0x21 || last === 0x3F) {
                end--;
            } else if (last === 0x29 || last === 0x5D || last === 0x7D) {
                const openCode = last === 0x29 ? 0x28 : last === 0x5D ? 0x5B : 0x7B;
                let balance = 0;
                for (let k = start; k < end; k++) {
                    const c = source.charCodeAt(k);
                    if (c === openCode) balance++;
                    else if (c === last) balance--;
                }
                if (balance < 0) end--; else break;
            } else break;
        }
        return end;
    };

    while (i < len) {
        if (atLineStart) {
            let lineEnd = source.indexOf('\n', i);
            if (lineEnd === -1) lineEnd = len;
            const nextLine = lineEnd < len ? lineEnd + 1 : lineEnd;
            let indentEnd = i;
            while (indentEnd < lineEnd && indentEnd - i < 3 && (source[indentEnd] === ' ' || source[indentEnd] === '\t')) indentEnd++;
            if (fenceChar) {
                if (indentEnd < lineEnd && source[indentEnd] === fenceChar) {
                    let run = 0;
                    while (indentEnd + run < lineEnd && source[indentEnd + run] === fenceChar) run++;
                    if (run >= fenceLen && /^[ \t\r]*$/.test(source.slice(indentEnd + run, lineEnd))) {
                        fenceChar = ''; fenceLen = 0;
                    }
                }
                out += source.slice(i, nextLine); i = nextLine; atLineStart = true; continue;
            }
            if (indentEnd < lineEnd && (source[indentEnd] === '`' || source[indentEnd] === '~')) {
                const marker = source[indentEnd];
                let run = 0;
                while (indentEnd + run < lineEnd && source[indentEnd + run] === marker) run++;
                if (run >= 3 && (marker === '~' || !source.slice(indentEnd + run, lineEnd).includes('`'))) {
                    fenceChar = marker; fenceLen = run;
                    out += source.slice(i, nextLine); i = nextLine; atLineStart = true; continue;
                }
            }
        }
        const ch = source[i];
        if (ch === '\n') { out += ch; i++; atLineStart = true; continue; }
        atLineStart = false;
        if (ch === '\\' && i + 1 < len) { out += source.slice(i, i + 2); atLineStart = source[i + 1] === '\n'; i += 2; continue; }
        if (ch === '`') {
            const spanEnd = skipBacktickSpan(source, i);
            out += source.slice(i, spanEnd); atLineStart = source[spanEnd - 1] === '\n'; i = spanEnd; continue;
        }
        if (ch === '<' && matchHttpSchemeLength(source, i + 1) > 0) {
            let j = i + 1;
            while (j < len && source[j] !== '>' && source[j] !== '<' && !/\s/.test(source[j])) j++;
            if (j < len && source[j] === '>') { out += source.slice(i, j + 1); i = j + 1; continue; }
        }
        if (ch === '[') {
            const linkEnd = findInlineLinkEnd(i);
            if (linkEnd >= 0) { out += source.slice(i, linkEnd); atLineStart = source[linkEnd - 1] === '\n'; i = linkEnd; continue; }
        }
        if (ch === ']' && source[i + 1] === '(') {
            const destEnd = findBalancedParenEnd(i + 1);
            if (destEnd >= 0) { out += source.slice(i, destEnd); atLineStart = source[destEnd - 1] === '\n'; i = destEnd; continue; }
        }
        const schemeLen = matchHttpSchemeLength(source, i);
        if (schemeLen > 0) {
            if (i === 0 || !isForbiddenUrlPreceding(source.charCodeAt(i - 1))) {
                let urlEnd = i + schemeLen;
                while (urlEnd < len && !isUrlTerminator(source, urlEnd)) urlEnd++;
                urlEnd = trimTrailingPunctuation(i + schemeLen, urlEnd);
                const host = source.slice(i + schemeLen, urlEnd).split(/[/?#]/, 1)[0];
                if (/[A-Za-z0-9]/.test(host)) { out += `<${source.slice(i, urlEnd)}>`; i = urlEnd; continue; }
            }
            out += source.slice(i, i + schemeLen); i += schemeLen; continue;
        }
        out += ch; i++;
    }
    return out;
}

const EMPHASIS_JOINER = '\u200B';

function withoutJoiners(text: string): string {
    return text.includes(EMPHASIS_JOINER) ? text.replaceAll(EMPHASIS_JOINER, '') : text;
}

function closingBackticks(text: string, at: number, run: number): number {
    for (;;) {
        at = text.indexOf('`', at);
        if (at < 0) return -1;
        let end = at + 1;
        while (text[end] === '`') end++;
        if (end - at === run) return end;
        at = end;
    }
}

function isSpace(char: string): boolean {
    return char === '' || /\s/.test(char);
}

function isPunctuation(char: string): boolean {
    return !isSpace(char) && char !== EMPHASIS_JOINER && !/[\p{Alphabetic}\p{N}]/u.test(char);
}

/** End of a complete formula in any of its notations. */
function formulaEnd(text: string, start: number): number {
    const close = ({ '$$': '$$', '\\(': '\\)', '\\[': '\\]' } as Record<string, string>)[text.slice(start, start + 2)];
    if (!close) return text[start] === '$' ? inlineMathEnd(text, start) : -1;
    const at = text.indexOf(close, start + 2);
    return at < 0 ? -1 : at + 2;
}

function addEmphasisJoiners(text: string, start: number, joiners: number[]) {
    const open: { marker: string; run: number; end: number; blocked: boolean }[] = [];
    let i = start;
    while (i < text.length) {
        const marker = text[i];
        const formula = marker === '$' || marker === '\\' ? formulaEnd(text, i) : -1;
        if (formula > 0) { i = formula; continue; }
        if (marker === '\\') { i += 2; continue; }
        if (marker !== '*' && marker !== '~' && marker !== '`') { i++; continue; }
        let end = i + 1;
        while (text[end] === marker) end++;
        const run = end - i;
        if (marker === '`') {
            const close = closingBackticks(text, end, run);
            i = close < 0 ? end : close;
            continue;
        }
        if (run <= 3 && (marker === '*' || run === 2)) {
            const before = /.$/su.exec(text.slice(Math.max(start, i - 2), i))?.[0] ?? '';
            const after = end < text.length ? String.fromCodePoint(text.codePointAt(end)!) : '';
            let opened = open.length - 1;
            while (opened >= 0 && (open[opened].marker !== marker || open[opened].run !== run)) opened--;
            if (opened >= 0) {
                if (!isSpace(before)) {
                    if (open[opened].blocked) joiners.push(open[opened].end);
                    open.length = opened;
                    if (isPunctuation(before) && !isSpace(after) && !isPunctuation(after)) joiners.push(i);
                }
            } else if (!isSpace(after)) {
                open.push({ marker, run, end, blocked: isPunctuation(after) && !isSpace(before) && !isPunctuation(before) });
            }
        }
        i = end;
    }
}

/**
 * CommonMark leaves the asterisks in `这是**“重点”**内容`, because its rules expect
 * spaces next to punctuation. A joiner without width makes them read as emphasis.
 * The same rules as `readable_emphasis` in `crates/nola-types/src/markdown.rs`.
 */
export function readableEmphasis(source: string): string {
    if (!source.includes('*') && !source.includes('~~')) return source;
    const joiners: number[] = [];
    let fence = '';
    let paragraph = 0;
    let pos = 0;
    while (pos < source.length) {
        const newline = source.indexOf('\n', pos);
        const next = newline < 0 ? source.length : newline + 1;
        const content = source.slice(pos, next).replace(/^[ \t\r\n]+|[ \t\r\n]+$/g, '');
        const run = /^[`~]*/.exec(content)![0].length;
        if (content === '' || run >= 3 || fence) {
            if (!fence) addEmphasisJoiners(source.slice(0, pos), paragraph, joiners);
            if (!fence && run >= 3) fence = content.slice(0, run);
            else if (fence && run === content.length && content.startsWith(fence)) fence = '';
            paragraph = next;
        }
        pos = next;
    }
    if (!fence) addEmphasisJoiners(source, paragraph, joiners);
    if (joiners.length === 0) return source;
    joiners.sort((a, b) => a - b);
    let out = '';
    let from = 0;
    for (const at of joiners) {
        out += source.slice(from, at) + EMPHASIS_JOINER;
        from = at;
    }
    return out + source.slice(from);
}

function prepareMarkdown(source: string): string {
    return readableEmphasis(delimitBareWebURLs(source));
}

export function parseMarkdown(source: string): MarkdownBlock[] {
    try { return blocks(markdownParser.lexer(prepareMarkdown(source))); }
    catch { return [{ kind: 'paragraph', children: [{ kind: 'text', text: source }] }]; }
}

function indexSingleBlock(
    block: MarkdownBlock,
    baseOffset: number,
    offsets?: Map<object, number> | WeakMap<object, number>,
): MarkdownBlockMetric {
    let text = '';
    const segments: TextSegment[] = [];
    function visitInlines(nodes: InlineNode[]) {
        for (const node of nodes) {
            offsets?.set(node, baseOffset + text.length);
            if (node.kind === 'text' || node.kind === 'code' || node.kind === 'math') text += node.text;
            else if ('children' in node) visitInlines(node.children);
        }
    }
    function recordInlineSegment(nodes: InlineNode[]) {
        const start = text.length;
        visitInlines(nodes);
        if (text.length > start) segments.push({ blockOffset: start, text: text.slice(start) });
    }
    function visitBlock(node: MarkdownBlock) {
        offsets?.set(node, baseOffset + text.length);
        if (node.kind === 'code' || node.kind === 'math') {
            const start = text.length;
            text += node.text;
            if (node.text.length > 0) segments.push({ blockOffset: start, text: node.text });
        } else if (node.kind === 'paragraph' || node.kind === 'heading') {
            recordInlineSegment(node.children);
        } else if (node.kind === 'quote') {
            for (const child of node.children) visitBlock(child);
        } else if (node.kind === 'list') {
            for (const item of node.items) for (const child of item.children) visitBlock(child);
        } else if (node.kind === 'table') {
            for (const cell of node.header) recordInlineSegment(cell);
            for (const row of node.rows) for (const cell of row) recordInlineSegment(cell);
        }
    }
    visitBlock(block);
    return { block, text, offset: baseOffset, length: text.length, segments };
}

function compileSearchPattern(query: string): RegExp | null {
    if (!query) return null;
    const escaped = query.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    return new RegExp(escaped, 'gi');
}

function collectBlockSearchMatches(
    metrics: readonly MarkdownBlockMetric[],
    startBlockIndex: number,
    pattern: RegExp,
    queryLength: number,
    out: SearchMatch[],
): void {
    for (let index = 0; index < metrics.length; index++) {
        const metric = metrics[index];
        if (metric.length < queryLength) continue;
        const blockIndex = startBlockIndex + index;
        for (const segment of metric.segments) {
            if (segment.text.length < queryLength) continue;
            pattern.lastIndex = 0;
            let match: RegExpExecArray | null;
            while ((match = pattern.exec(segment.text)) !== null) {
                const blockStart = segment.blockOffset + match.index;
                const blockEnd = blockStart + queryLength;
                out.push({
                    start: metric.offset + blockStart,
                    end: metric.offset + blockEnd,
                    blockIndex,
                    blockStart,
                    blockEnd,
                });
            }
        }
    }
}

function hasDefToken(tokens: readonly Token[]): boolean {
    for (const token of tokens) {
        if (token.type === 'def') return true;
        if (token.type === 'blockquote' && hasDefToken((token as Tokens.Blockquote).tokens)) return true;
        if (token.type === 'list') {
            for (const item of (token as Tokens.List).items) {
                if (hasDefToken(item.tokens)) return true;
            }
        }
    }
    return false;
}

/**
 * Finds the last blank-line `space` token before at least two trailing blocks
 * (with at least one blank-line boundary or a third block separating them),
 * ensuring lists, indented code, tables, setext headings, and open fences
 * in the active tail can never retroactively mutate frozen prefix blocks.
 */
function findSafeFreezeSpaceIndex(tokens: readonly Token[]): number {
    let nonSpaceAfter = 0;
    let spaceAfter = 0;
    let candidate = -1;
    for (let index = tokens.length - 1; index >= 0; index--) {
        if (tokens[index].type === 'space') {
            if (nonSpaceAfter >= 2 && (spaceAfter >= 1 || nonSpaceAfter >= 3)) {
                candidate = index;
                break;
            }
            spaceAfter++;
        } else {
            nonSpaceAfter++;
        }
    }
    if (candidate <= 0) return -1;
    for (let index = 0; index < candidate; index++) {
        if (tokens[index].type !== 'space') return candidate;
    }
    return -1;
}

// What part of a live reply can be shown. This is the web copy of
// crates/nola-types/src/markdown.rs. Keep both the same.
const INLINE_WINDOW = 1200, MAX_LABEL = 240;
const lineBody = (line: string) => line.replace(/^[ \t>]+/, '');
const UNFORMED_LINE = /^(?:=+|#{1,6}|(?:[-+*]+|\d{1,9}[.)])[ \t]*(?:\[[ xX]?\]?)?)[ \t]*$/;

/** Length without a last line whose block type is still open. */
function unformedLineStart(text: string): number {
    const lineStart = text.lastIndexOf('\n') + 1, dropped = Math.max(0, lineStart - 1);
    const line = lineBody(text.slice(lineStart));
    if (UNFORMED_LINE.test(line) || /^\[[^\]]+\]:/.test(line)) return dropped;
    // "3" on its own line is most often the start of "3. ".
    if (lineStart > 0 && /^\d{1,3}$/.test(line)) return dropped;
    if (lineStart === 0) return line.startsWith('|') ? 0 : text.length;
    const aboveStart = text.lastIndexOf('\n', dropped - 1) + 1;
    const above = dropped > 0 ? lineBody(text.slice(aboveStart, dropped)) : '';
    if (line.startsWith('|') && !above.startsWith('|')) return dropped;
    if (above.startsWith('|') && /^[|:\- \t]*$/.test(line)) {
        // Only the header and part of the delimiter row have arrived.
        const headerEnd = Math.max(0, aboveStart - 1);
        const before = headerEnd > 0 ? lineBody(text.slice(text.lastIndexOf('\n', headerEnd - 1) + 1, headerEnd)) : '';
        if (!before.startsWith('|')) return headerEnd;
    }
    // A row appears whole. Its columns would move with every word.
    if (line.startsWith('|')) return lineStart;
    return text.length;
}

/** End of a complete `$x$` on one line. Prices such as "$5 and $6" are not math. */
function inlineMathEnd(text: string, start: number): number {
    if (!startsMath(text, start)) return -1;
    for (let at = start + 1; at < text.length && text[at] !== '\n'; at++) {
        if (text[at] === '\\') { at++; continue; }
        if (text[at] !== '$') continue;
        return !/[ \t]/.test(text[at - 1]) && !/[\d$]/.test(text[at + 1] ?? '') && at > start + 1 ? at + 1 : -1;
    }
    return -1;
}
const startsMath = (text: string, start: number) =>
    !/[A-Za-z0-9]/.test(text[start - 1] ?? '') && /^[^ \t\r\n\f$]/.test(text[start + 1] ?? '');
function opensMath(text: string, start: number): boolean {
    const rest = text.slice(start + 1);
    if (!rest) return true;
    if (!startsMath(text, start) || rest.length > 160 || /^[\d{]/.test(rest) || /[\n$]/.test(rest)) return false;
    // $HOME and other shell variables are ordinary text.
    const name = /^[A-Z_]*/.exec(rest)![0].length;
    return name < 2 || /[A-Za-z0-9]/.test(rest[name] ?? '');
}

/** Start of trailing inline syntax that can still turn into something else. */
function unformedInlineStart(text: string): number {
    // A blank line ends every inline span.
    const blank = text.lastIndexOf('\n\n');
    for (let i = blank < 0 ? 0 : blank + 2; i < text.length; i++) {
        const ch = text[i];
        if (!'`\\$![<&'.includes(ch)) continue;
        const nearEnd = text.length - i <= INLINE_WINDOW, rest = nearEnd ? text.slice(i) : '';
        if (ch === '`') {
            let run = 1; while (text[i + run] === '`') run++;
            let at = i + run, length = 0;
            while (length !== run) {
                at = text.indexOf('`', at + length);
                if (at < 0) return text.length;
                length = 1; while (text[at + length] === '`') length++;
            }
            i = at + run - 1;
        } else if (ch === '\\') {
            const next = text[i + 1];
            if (next === undefined) return i;
            if (next === '(' || next === '[') {
                const close = text.indexOf(next === '(' ? '\\)' : '\\]', i + 2);
                if (close >= 0) { i = close + 1; continue; }
                if (next === '[' || (nearEnd && !rest.includes('\n'))) return i;
            }
            i++;
        } else if (ch === '$') {
            if (text[i + 1] === '$') {
                const close = text.indexOf('$$', i + 2);
                if (close < 0) return i;
                i = close + 1; continue;
            }
            const end = inlineMathEnd(text, i);
            if (end > 0) i = end - 1;
            else if (nearEnd && opensMath(text, i)) return i;
        } else if (!nearEnd) continue;
        else if (ch === '!' ? /^!(?:\[[^\]\n]{0,240}(?:\](?:\([^)\n]*)?)?)?$/.test(rest)
            : ch === '[' ? new RegExp(`^\\[[^\\]\\n]{0,${MAX_LABEL}}\\]?$`).test(rest)
                : ch === '<' ? /^<(?:[a-zA-Z/][^\s<>]*|br[ /]*)?$/i.test(rest)
                    : /^&[a-zA-Z0-9#]{0,9}$/.test(rest)) return i;
    }
    return text.length;
}

/** Part of a closing fence is not code. */
const dropPartialFence = (body: string, char: string) => body.replace(char === '~' ? /(^|\n)[ \t]*~+[ \t]*$/ : /(^|\n)[ \t]*`+[ \t]*$/, '$1');

type OpenFence = { char: string; len: number; indent: string };

/** The part of a live reply that can be shown, and where its last closed fence ends. */
export function settledMarkdown(text: string): { shown: string; fence: OpenFence | null; bodyStart: number } {
    let fence: OpenFence | null = null, bodyStart = 0, pos = 0;
    const lines = text.split('\n');
    for (let i = 0; i < lines.length; i++) {
        const line = lines[i];
        if (!fence) {
            // A fence can sit inside a list item, so any indent counts.
            const open = /^([ \t]*)(`{3,}|~{3,})(.*)$/.exec(line);
            if (open && (open[2][0] === '~' || !open[3].includes('`'))) {
                // The language is still arriving.
                if (i === lines.length - 1) return { shown: text.slice(0, Math.max(0, pos - 1)), fence, bodyStart: Math.min(bodyStart, Math.max(0, pos - 1)) };
                fence = { char: open[2][0], len: open[2].length, indent: open[1] };
            }
        } else {
            const close = /^[ \t]*(`+|~+)[ \t]*$/.exec(line);
            if (close && close[1][0] === fence.char && close[1].length >= fence.len) {
                fence = null;
                bodyStart = Math.min(text.length, pos + line.length + 1);
            }
        }
        pos += line.length + 1;
    }
    if (fence) return { shown: dropPartialFence(text, fence.char), fence, bodyStart };

    let body = text.slice(bodyStart);
    for (let before = -1; before !== body.length;) {
        before = body.length;
        body = body.slice(0, unformedLineStart(body)).replace(/[*_~`]+$/, '');
        body = body.slice(0, unformedInlineStart(body));
    }
    return { shown: text.slice(0, bodyStart) + body, fence, bodyStart };
}

/**
 * Stabilizes an active streaming Markdown tail so incomplete syntax (unclosed
 * code fences, dangling openers, partial links, or open inline spans) renders
 * cleanly without visual flicker. Never called for non-streaming parses or
 * frozen prefix blocks.
 */
export function stabilizeStreamingTail(tail: string): string {
    const { shown: result, fence, bodyStart } = settledMarkdown(tail);
    // A closing fence at the margin would end a list and open a second, empty block.
    if (fence) return (result.endsWith('\n') ? result : `${result}\n`) + fence.indent + fence.char.repeat(fence.len);
    if (!result) return result;
    let activeStart = bodyStart;
    const lastBlank = result.lastIndexOf('\n\n');
    if (lastBlank >= activeStart) activeStart = lastBlank + 2;
    const head = result.slice(0, activeStart);
    let seg = result.slice(activeStart);
    if (!seg) return head;

    // Replace an incomplete trailing link `[label](https://...` outside inline code.
    let inCode = 0, lastLinkStart = -1, lastLinkLabel = '';
    for (let i = 0; i < seg.length; i++) {
        const ch = seg[i];
        if (inCode > 0) {
            if (ch === '`') { let run = 1; while (seg[i + run] === '`') run++; if (run === inCode) inCode = 0; i += run - 1; }
            continue;
        }
        if (ch === '\\' && i + 1 < seg.length) { i++; continue; }
        if (ch === '`') { let run = 1; while (seg[i + run] === '`') run++; inCode = run; i += run - 1; continue; }
        if (ch === '[') {
            const m = /^([^\]\n]+)\]\(([^)\n]*)$/.exec(seg.slice(i + 1));
            if (m) { lastLinkStart = seg[i - 1] === '!' ? i - 1 : i; lastLinkLabel = m[1]; }
        }
    }
    if (lastLinkStart >= 0) seg = seg.slice(0, lastLinkStart) + lastLinkLabel;

    // Scan inline spans (`code`, **, __, ~~, *) to strip dangling openers or auto-close.
    type SpanKind = '**' | '__' | '~~' | '*';
    const stack: Array<{ kind: SpanKind; pos: number }> = [];
    const lastSpanIdx = (kind: SpanKind): number => {
        for (let k = stack.length - 1; k >= 0; k--) if (stack[k].kind === kind) return k;
        return -1;
    };
    const toggleSpan = (kind: SpanKind, pos: number) => {
        const idx = lastSpanIdx(kind);
        if (idx >= 0) stack.length = idx; else stack.push({ kind, pos });
    };
    let codeTickLen = 0, codeStart = -1, atLineStart = true;
    const isWord = (c?: string) => Boolean(c && /[A-Za-z0-9_]/.test(c));
    const isSpace = (c?: string) => c === ' ' || c === '\t' || c === '\n';
    for (let i = 0; i < seg.length; i++) {
        const ch = seg[i];
        if (codeTickLen > 0) {
            if (ch === '`') {
                let run = 1; while (seg[i + run] === '`') run++;
                if (run === codeTickLen) { codeTickLen = 0; codeStart = -1; }
                i += run - 1;
            }
            continue;
        }
        if (ch === '\n') { atLineStart = true; continue; }
        if (atLineStart && (ch === ' ' || ch === '\t')) continue;
        if (ch === '\\' && i + 1 < seg.length) { atLineStart = false; i++; continue; }
        if (ch === '`') {
            atLineStart = false;
            let run = 1; while (seg[i + run] === '`') run++;
            codeTickLen = run; codeStart = i; i += run - 1; continue;
        }
        if (atLineStart && ch === '*' && (seg[i + 1] === ' ' || seg[i + 1] === '\t')) { atLineStart = false; continue; }
        atLineStart = false;
        if (ch === '*' && seg[i + 1] === '*') { toggleSpan('**', i++); continue; }
        if (ch === '_' && seg[i + 1] === '_') { if (!(isWord(seg[i - 1]) && isWord(seg[i + 2]))) toggleSpan('__', i); i++; continue; }
        if (ch === '~' && seg[i + 1] === '~') { toggleSpan('~~', i++); continue; }
        if (ch === '*') {
            const idx = lastSpanIdx('*');
            if (idx >= 0) { if (!isSpace(seg[i - 1])) stack.length = idx; }
            else if (i + 1 === seg.length || !isSpace(seg[i + 1])) stack.push({ kind: '*', pos: i });
        }
    }
    if (codeTickLen > 0 && codeStart >= 0) {
        seg = seg.length === codeStart + codeTickLen ? seg.slice(0, codeStart) : seg + '`'.repeat(codeTickLen);
    }
    while (stack.length > 0 && !seg.slice(stack[stack.length - 1].pos + stack[stack.length - 1].kind.length).trim()) {
        seg = seg.slice(0, stack.pop()!.pos);
    }
    if (stack.length > 0) {
        seg = seg.replace(/[ \t]+$/, '');
        for (let i = stack.length - 1; i >= 0; i--) seg += stack[i].kind;
    }
    return head + seg;
}

/**
 * Incremental $O(\text{tail})$ Markdown block & text-offset prefix cache for SSE streaming.
 * Guarantees 100% AST and search-offset equivalence with `parseMarkdown(source)`.
 */
export class StreamingMarkdownCache {
    private rawSource = '';
    private rawEndedWithCR = false;
    private lastStreaming = false;
    private normalizedSource = '';
    private stablePrefix = '';
    private stableBlocks: MarkdownBlock[] = [];
    private stableBlocksSnapshot: readonly MarkdownBlock[] = [];
    private stableBlockMetrics: MarkdownBlockMetric[] = [];
    private stableMetricsSnapshot: readonly MarkdownBlockMetric[] = [];
    private stableText = '';
    private stableTextLength = 0;
    private stableLinks: Links = Object.create(null) as Links;
    private stableLinkCount = 0;
    private stableMayHaveBracket = false;
    private nodeOffsets = new WeakMap<object, number>();
    private blockIds = new WeakMap<MarkdownBlock, string>();
    private blockEpoch = 0;
    private tailBlockMetrics: MarkdownBlockMetric[] = [];
    private lastSnapshot: StreamingMarkdownSnapshot | null = null;

    private cachedSearchQuery = '';
    private cachedSearchPattern: RegExp | null = null;
    private cachedSearchStableCount = 0;
    private cachedStableMatches: SearchMatch[] = [];

    public cacheHits = 0;
    public prefixResets = 0;
    public lastParsedLength = 0;
    public totalParsedChars = 0;

    get stablePrefixSource(): string {
        return this.stablePrefix;
    }

    get frozenBlocks(): readonly MarkdownBlock[] {
        return this.stableBlocks;
    }

    reset(): void {
        this.rawSource = '';
        this.rawEndedWithCR = false;
        this.lastStreaming = false;
        this.normalizedSource = '';
        this.lastSnapshot = null;
        this.resetStableState();
    }

    private resetStableState(): void {
        this.stablePrefix = '';
        this.stableBlocks = [];
        this.stableBlocksSnapshot = [];
        this.stableBlockMetrics = [];
        this.stableMetricsSnapshot = [];
        this.stableText = '';
        this.stableTextLength = 0;
        this.stableLinks = Object.create(null) as Links;
        this.stableLinkCount = 0;
        this.stableMayHaveBracket = false;
        this.nodeOffsets = new WeakMap<object, number>();
        this.blockIds = new WeakMap<MarkdownBlock, string>();
        this.blockEpoch++;
        this.tailBlockMetrics = [];
        this.cachedSearchStableCount = 0;
        this.cachedStableMatches = [];
    }

    private normalizeInput(source: string): string {
        if (this.rawSource.length > 0 && source.startsWith(this.rawSource)) {
            let deltaStart = this.rawSource.length;
            if (this.rawEndedWithCR && source.charCodeAt(deltaStart) === 10) {
                deltaStart += 1;
            }
            const delta = source.slice(deltaStart);
            const normalizedDelta = delta.includes('\r') ? delta.replace(/\r\n|\r/g, '\n') : delta;
            this.normalizedSource += normalizedDelta;
        } else {
            this.normalizedSource = source.includes('\r') ? source.replace(/\r\n|\r/g, '\n') : source;
        }
        this.rawSource = source;
        this.rawEndedWithCR = source.length > 0 && source.charCodeAt(source.length - 1) === 13;
        return this.normalizedSource;
    }

    private makeSnapshot(
        stableBlocks: readonly MarkdownBlock[],
        tailBlocks: MarkdownBlock[],
        stableMetrics: readonly MarkdownBlockMetric[],
        tailMetrics: MarkdownBlockMetric[],
        stablePrefixSource: string,
        mutableTailSource: string,
        stableText: string,
        stableTextLength: number,
        tailText: string,
    ): StreamingMarkdownSnapshot {
        const offsets = this.nodeOffsets;
        const ids = this.blockIds;
        let cachedBlocks: MarkdownBlock[] | null = null;
        let cachedMetrics: readonly MarkdownBlockMetric[] | null = null;
        let cachedText: string | null = null;
        return {
            get blocks() {
                return (cachedBlocks ??= stableBlocks.length > 0 ? (stableBlocks as MarkdownBlock[]).concat(tailBlocks) : tailBlocks);
            },
            stableBlocks,
            tailBlocks,
            stablePrefixSource,
            mutableTailSource,
            stableBlockCount: stableBlocks.length,
            stableTextLength,
            tailText,
            get text() { return (cachedText ??= stableText + tailText); },
            get blockMetrics() {
                return (cachedMetrics ??= stableMetrics.length > 0 ? stableMetrics.concat(tailMetrics) : tailMetrics);
            },
            offsetOf: (node: object) => offsets.get(node) ?? 0,
            blockIdOf: (block: MarkdownBlock) => ids.get(block),
        };
    }

    update(source: string, streaming = false): StreamingMarkdownSnapshot {
        if (source === this.rawSource && streaming === this.lastStreaming && this.lastSnapshot) {
            this.lastParsedLength = 0;
            return this.lastSnapshot;
        }
        this.lastStreaming = streaming;

        const normalized = this.normalizeInput(source);
        if (!normalized) {
            if (this.stablePrefix.length > 0) this.prefixResets++;
            this.resetStableState();
            this.lastParsedLength = 0;
            return (this.lastSnapshot = this.makeSnapshot([], [], [], [], '', '', '', 0, ''));
        }

        const reusedPrefix = this.stablePrefix.length > 0 && normalized.startsWith(this.stablePrefix);
        if (!reusedPrefix && this.stablePrefix.length > 0) {
            this.prefixResets++;
            this.resetStableState();
        } else if (reusedPrefix) {
            this.cacheHits++;
        }

        try {
            return this.lexAndCommit(normalized, reusedPrefix, streaming);
        } catch {
            this.resetStableState();
            const fallbackBlocks: MarkdownBlock[] = [{ kind: 'paragraph', children: [{ kind: 'text', text: source }] }];
            const metric = indexSingleBlock(fallbackBlocks[0], 0, this.nodeOffsets);
            this.blockIds.set(fallbackBlocks[0], `${this.blockEpoch}:0`);
            this.tailBlockMetrics = [metric];
            return (this.lastSnapshot = this.makeSnapshot([], fallbackBlocks, [], [metric], '', normalized, '', 0, metric.text));
        }
    }

    private lexAndCommit(normalized: string, reusedPrefix: boolean, streaming: boolean): StreamingMarkdownSnapshot {
        let mutableInput = normalized.slice(this.stablePrefix.length);
        this.lastParsedLength = mutableInput.length;
        this.totalParsedChars += mutableInput.length;

        // O(1) fast path for an open fenced code block at the streaming tail:
        // avoids running marked Lexer.lex twice per animation frame on growing code blocks.
        if (streaming && mutableInput.length > 0) {
            const fenceMatch = /^([`~]{3,})([^\n]*)\n([\s\S]*)$/.exec(mutableInput);
            if (fenceMatch) {
                const fence = fenceMatch[1];
                const info = fenceMatch[2].trim();
                const body = fenceMatch[3];
                const fenceChar = fence[0];
                const closingRe = new RegExp(`^ {0,3}${fenceChar}{${fence.length},}[ \\t]*$`, 'm');
                if (!closingRe.test(body)) {
                    const lang = info.split(/\s+/)[0] ?? '';
                    const block: MarkdownBlock = { kind: 'code', language: lang, text: dropPartialFence(body, fenceChar) };
                    const stableBase = this.stableBlocks.length;
                    this.blockIds.set(block, `${this.blockEpoch}:${stableBase}`);
                    const metric = indexSingleBlock(block, this.stableTextLength, this.nodeOffsets);
                    this.tailBlockMetrics = [metric];
                    return (this.lastSnapshot = this.makeSnapshot(
                        this.stableBlocksSnapshot,
                        [block],
                        this.stableMetricsSnapshot,
                        [metric],
                        this.stablePrefix,
                        normalized,
                        this.stableText,
                        this.stableTextLength,
                        metric.text,
                    ));
                }
            }
        }

        let lexer = new Lexer(markdownParser.defaults);
        if (this.stableLinkCount > 0) {
            Object.assign(lexer.tokens.links, this.stableLinks);
        }
        let tailTokens: Token[] = lexer.lex(mutableInput);
        let discoveredNewDef = Object.keys(lexer.tokens.links).length > this.stableLinkCount;

        // Forward reference definition `[id]: url` arriving after `[id]` in frozen prefix:
        // re-lex full normalized source so earlier reference links resolve identically to `parseMarkdown(source)`.
        if (reusedPrefix && discoveredNewDef && this.stableMayHaveBracket) {
            this.prefixResets++;
            this.resetStableState();
            mutableInput = normalized;
            this.lastParsedLength = mutableInput.length;
            this.totalParsedChars += mutableInput.length;
            lexer = new Lexer(markdownParser.defaults);
            tailTokens = lexer.lex(mutableInput);
            discoveredNewDef = Object.keys(lexer.tokens.links).length > 0;
        }

        const cutSpaceIndex = findSafeFreezeSpaceIndex(tailTokens);
        if (cutSpaceIndex >= 0) {
            const remainingTokens = tailTokens.slice(cutSpaceIndex + 1);
            const holdForMutableDef = discoveredNewDef && hasDefToken(remainingTokens);
            if (!holdForMutableDef) {
                const tailRaw = remainingTokens.map(token => token.raw).join('');
                const cutOffset = mutableInput.length - tailRaw.length;
                if (
                    cutOffset > 0
                    && mutableInput.charCodeAt(cutOffset - 1) === 10
                    && mutableInput.endsWith(tailRaw)
                ) {
                    const frozenChunkSource = mutableInput.slice(0, cutOffset);
                    const delimitedFrozen = prepareMarkdown(frozenChunkSource);
                    const frozenTokens = delimitedFrozen === frozenChunkSource
                        ? tailTokens.slice(0, cutSpaceIndex + 1)
                        : (() => {
                            const frozenLexer = new Lexer(markdownParser.defaults);
                            if (this.stableLinkCount > 0) {
                                Object.assign(frozenLexer.tokens.links, this.stableLinks);
                            }
                            if (discoveredNewDef) {
                                Object.assign(frozenLexer.tokens.links, lexer.tokens.links);
                            }
                            return frozenLexer.lex(delimitedFrozen);
                        })();
                    const newlyFrozenBlocks = blocks(frozenTokens);
                    for (const block of newlyFrozenBlocks) {
                        const stableIndex = this.stableBlocks.length;
                        this.blockIds.set(block, `${this.blockEpoch}:${stableIndex}`);
                        const metric = indexSingleBlock(block, this.stableTextLength, this.nodeOffsets);
                        this.stableBlocks.push(block);
                        this.stableBlockMetrics.push(metric);
                        this.stableText += metric.text;
                        this.stableTextLength += metric.length;
                    }
                    if (newlyFrozenBlocks.length > 0) {
                        this.stableBlocksSnapshot = this.stableBlocks.slice();
                        this.stableMetricsSnapshot = this.stableBlockMetrics.slice();
                    }
                    this.stablePrefix += frozenChunkSource;
                    if (!this.stableMayHaveBracket && frozenChunkSource.includes('[')) {
                        this.stableMayHaveBracket = true;
                    }
                    if (discoveredNewDef) {
                        Object.assign(this.stableLinks, lexer.tokens.links);
                        this.stableLinkCount = Object.keys(this.stableLinks).length;
                    }
                    mutableInput = tailRaw;
                    tailTokens = remainingTokens;
                }
            }
        }

        if (mutableInput.length > 0) {
            const preparedTail = prepareMarkdown(streaming ? stabilizeStreamingTail(mutableInput) : mutableInput);
            if (preparedTail !== mutableInput) {
                const tailLexer = new Lexer(markdownParser.defaults);
                if (this.stableLinkCount > 0) {
                    Object.assign(tailLexer.tokens.links, this.stableLinks);
                }
                tailTokens = tailLexer.lex(preparedTail);
            }
        }

        const tailBlocks = blocks(tailTokens);
        const tailMetrics: MarkdownBlockMetric[] = [];
        let tailText = '';
        let cursor = this.stableTextLength;
        const stableBase = this.stableBlocks.length;
        for (let idx = 0; idx < tailBlocks.length; idx++) {
            const block = tailBlocks[idx];
            this.blockIds.set(block, `${this.blockEpoch}:${stableBase + idx}`);
            const metric = indexSingleBlock(block, cursor, this.nodeOffsets);
            tailMetrics.push(metric);
            tailText += metric.text;
            cursor += metric.length;
        }
        this.tailBlockMetrics = tailMetrics;
        return (this.lastSnapshot = this.makeSnapshot(
            this.stableBlocksSnapshot, tailBlocks, this.stableMetricsSnapshot, tailMetrics,
            this.stablePrefix, mutableInput, this.stableText, this.stableTextLength, tailText,
        ));
    }

    search(query: string): SearchMatch[] {
        if (!query) return [];
        if (query !== this.cachedSearchQuery || !this.cachedSearchPattern) {
            this.cachedSearchQuery = query;
            this.cachedSearchPattern = compileSearchPattern(query);
            this.cachedSearchStableCount = 0;
            this.cachedStableMatches = [];
        }
        const pattern = this.cachedSearchPattern;
        if (!pattern) return [];

        if (this.cachedSearchStableCount < this.stableBlockMetrics.length) {
            const newlyFrozen = this.stableBlockMetrics.slice(this.cachedSearchStableCount);
            collectBlockSearchMatches(
                newlyFrozen,
                this.cachedSearchStableCount,
                pattern,
                query.length,
                this.cachedStableMatches,
            );
            this.cachedSearchStableCount = this.stableBlockMetrics.length;
        }

        if (this.tailBlockMetrics.length === 0) {
            return this.cachedStableMatches.slice();
        }
        const tailMatches: SearchMatch[] = [];
        collectBlockSearchMatches(
            this.tailBlockMetrics,
            this.stableBlockMetrics.length,
            pattern,
            query.length,
            tailMatches,
        );
        return this.cachedStableMatches.length > 0
            ? this.cachedStableMatches.concat(tailMatches)
            : tailMatches;
    }
}

export function inlineText(nodes: InlineNode[], brText = '\n'): string {
    return nodes.map(node => node.kind === 'br' ? brText : 'children' in node ? inlineText(node.children, brText) : node.text).join('');
}

const HTML_ESCAPE_MAP: Readonly<Record<string, string>> = { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', '\'': '&#39;' };
const escapeHtml = (text: string): string => (/[&<>"']/.test(text) ? text.replace(/[&<>"']/g, ch => HTML_ESCAPE_MAP[ch]) : text);

class BoundedLruCache<V> {
    private readonly map = new Map<string, V>();
    constructor(private readonly maxSize: number) {}
    get(key: string): V | undefined {
        const value = this.map.get(key);
        if (value === undefined) return undefined;
        this.map.delete(key);
        this.map.set(key, value);
        return value;
    }
    set(key: string, value: V): void {
        if (this.map.has(key)) this.map.delete(key);
        else if (this.map.size >= this.maxSize) {
            const oldest = this.map.keys().next().value;
            if (oldest !== undefined) this.map.delete(oldest);
        }
        this.map.set(key, value);
    }
}

const HIGHLIGHT_CACHE = new BoundedLruCache<string>(512);
const MATH_CACHE = new BoundedLruCache<string>(512);
const tok = (cls: string, raw: string) => `<span class="tok-${cls}">${escapeHtml(raw)}</span>`;
const wordSet = (words: string): ReadonlySet<string> => new Set(words.split(' '));

type TokenRule = readonly [RegExp, string | ((raw: string, code: string, end: number) => string)];

function runTokenizer(code: string, rules: readonly TokenRule[]): string {
    const out: string[] = [];
    let i = 0, plainStart = -1;
    const len = code.length;
    const flush = (end: number) => {
        if (plainStart !== -1) { out.push(escapeHtml(code.slice(plainStart, end))); plainStart = -1; }
    };
    while (i < len) {
        let matched = false;
        for (const [re, action] of rules) {
            re.lastIndex = i;
            const m = re.exec(code);
            if (m && m[0].length > 0) {
                flush(i);
                const raw = m[0];
                out.push(typeof action === 'string' ? (action ? tok(action, raw) : escapeHtml(raw)) : action(raw, code, re.lastIndex));
                i = re.lastIndex;
                matched = true;
                break;
            }
        }
        if (!matched) { if (plainStart === -1) plainStart = i; i++; }
    }
    flush(len);
    return out.join('');
}

const isPascalType = (w: string) => w.length >= 2 && w[0] >= 'A' && w[0] <= 'Z' && /[a-z]/.test(w);
const R_LINE_SLASH: TokenRule = [/\/\/[^\n]*/y, 'cmt'];
const R_LINE_HASH: TokenRule = [/#[^\n]*/y, 'cmt'];
const R_LINE_DASH: TokenRule = [/--[^\n]*/y, 'cmt'];
const R_BLOCK_CMT: TokenRule = [/\/\*[\s\S]*?(?:\*\/|$)/y, 'cmt'];
const R_DSTR: TokenRule = [/"(?:[^"\\\n]|\\.)*"?/y, 'str'];
const R_SSTR: TokenRule = [/'(?:[^'\\\n]|\\.)*'?/y, 'str'];
const R_TRIPLE_DSTR: TokenRule = [/"""(?:[^"\\]|\\[\s\S]|"(?!""))*(?:"""|$)/y, 'str'];
const R_TRIPLE_SSTR: TokenRule = [/'''(?:[^'\\]|\\[\s\S]|'(?!''))*(?:'''|$)/y, 'str'];
const R_AT_DEC: TokenRule = [/@[A-Za-z_$][A-Za-z0-9_$.]*/y, 'meta'];
const R_NUM: TokenRule = [/(?:0[xX][0-9a-fA-F_]+|0[bB][01_]+|0[oO][0-7_]+|\d[\d_]*(?:\.\d[\d_]*)?(?:[eE][+-]?\d[\d_]*)?)(?:[uif](?:8|16|32|64|128)|usize|isize|UL|[nLfFl])?/y, 'num'];

function makeCodeRules(cfg: {
    kw: string; ty: string; line?: TokenRule; block?: boolean;
    triple?: boolean; sq?: boolean; bt?: 'escape' | 'raw'; pyPrefix?: boolean;
    rust?: boolean; at?: boolean; hashDir?: boolean; ci?: boolean; pascal?: boolean;
}): TokenRule[] {
    const kw = wordSet(cfg.kw), ty = wordSet(cfg.ty);
    const rules: TokenRule[] = [];
    if (cfg.line) rules.push(cfg.line);
    if (cfg.block) rules.push(R_BLOCK_CMT);
    if (cfg.rust) rules.push([/#!?\[(?:[^\]"\\]|"(?:[^"\\\n]|\\.)*")*\]?/y, 'meta']);
    if (cfg.hashDir) rules.push([/#[A-Za-z_$][A-Za-z0-9_$]*/y, 'meta']);
    if (cfg.at) rules.push(R_AT_DEC);
    if (cfg.rust) rules.push([/b?r(#*)"[\s\S]*?(?:"\1|$)/y, 'str']);
    if (cfg.pyPrefix) rules.push([/[rfbuRFBU]{1,2}(?:"""(?:[^"\\]|\\[\s\S]|"(?!""))*(?:"""|$)|'''(?:[^'\\]|\\[\s\S]|'(?!''))*(?:'''|$)|"(?:[^"\\\n]|\\.)*"?|'(?:[^'\\\n]|\\.)*'?)/y, 'str']);
    if (cfg.triple) { rules.push(R_TRIPLE_DSTR); if (cfg.sq) rules.push(R_TRIPLE_SSTR); }
    rules.push(R_DSTR);
    if (cfg.bt === 'escape') rules.push([/`(?:[^`\\]|\\[\s\S])*`?/y, 'str']);
    else if (cfg.bt === 'raw') rules.push([/`[^`]*`?/y, 'str']);
    if (cfg.rust) {
        rules.push([/'(?:\\[^'\n]{1,10}|[^'\n])'/y, 'str'], [/'[A-Za-z_][A-Za-z0-9_]*/y, 'meta']);
    } else if (cfg.sq) rules.push(R_SSTR);
    rules.push([R_NUM[0], (raw, code, end) => (end - raw.length > 0 && /[A-Za-z0-9_$]/.test(code[end - raw.length - 1])) ? escapeHtml(raw) : tok('num', raw)]);
    if (cfg.rust) rules.push([/[A-Za-z_$][A-Za-z0-9_$]*!(?!=)/y, 'meta']);
    rules.push([/[A-Za-z_$][A-Za-z0-9_$]*/y, word => {
        const key = cfg.ci ? word.toLowerCase() : word;
        return kw.has(key) ? tok('kw', word) : (ty.has(key) || (cfg.pascal && isPascalType(word))) ? tok('type', word) : escapeHtml(word);
    }]);
    return rules;
}

const BASH_KEYWORDS = wordSet('break case cd continue declare do done echo elif else esac eval exec exit export false fi for function if in local printf pwd readonly return set shift source test then trap true typeset unset until while');
const YAML_KEYWORDS = wordSet('true false null yes no on off ~');

const CODE_RULES: Record<string, readonly TokenRule[]> = {
    rust: makeCodeRules({
        kw: 'as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self static struct super trait true type unsafe use where while',
        ty: 'bool char str i8 i16 i32 i64 i128 isize u8 u16 u32 u64 u128 usize f32 f64 Self String Vec Option Result Box Arc Rc HashMap BTreeMap HashSet BTreeSet',
        line: R_LINE_SLASH, block: true, rust: true, pascal: true,
    }),
    ts: makeCodeRules({
        kw: 'as async await break case catch class const continue debugger declare default delete do else enum export extends false finally for from function get if implements import in infer instanceof interface is keyof let module namespace new null of override private protected public readonly return satisfies set static super switch this throw true try type typeof undefined var void while with yield',
        ty: 'any bigint boolean never number object string symbol unknown Promise Array Record Map Set WeakMap WeakSet Partial Required Readonly',
        line: R_LINE_SLASH, block: true, sq: true, bt: 'escape', at: true, pascal: true,
    }),
    python: makeCodeRules({
        kw: 'False None True and as assert async await break case class continue def del elif else except finally for from global if import in is lambda match nonlocal not or pass raise return try while with yield',
        ty: 'int float str bool bytes list dict set tuple object Any Optional Union Callable Sequence Mapping',
        line: R_LINE_HASH, triple: true, sq: true, pyPrefix: true, at: true, pascal: true,
    }),
    swift: makeCodeRules({
        kw: 'actor any as associatedtype async await break case catch class continue default defer deinit didSet do else enum extension fallthrough false fileprivate for func get guard if import in indirect infix init inout internal is isolated lazy let mutating nil nonisolated nonmutating open operator optional override postfix prefix private protocol public repeat rethrows return self set some static struct subscript super switch throw throws true try typealias unowned var weak where while willSet',
        ty: 'Int Int8 Int16 Int32 Int64 UInt UInt8 UInt16 UInt32 UInt64 Float Double Bool String Character Array Dictionary Set Optional Any AnyObject Void Never Self',
        line: R_LINE_SLASH, block: true, triple: true, at: true, hashDir: true, pascal: true,
    }),
    kotlin: makeCodeRules({
        kw: 'abstract actual annotation as break by catch class companion const constructor continue crossinline data do else enum expect external false final finally for fun get if import in infix init inline inner interface internal is lateinit noinline null object open operator out override package private protected public reified return sealed set super suspend tailrec this throw true try typealias val value var vararg when where while',
        ty: 'Int Long Short Byte Float Double Boolean Char String Unit Nothing Any List MutableList Map MutableMap Set MutableSet',
        line: R_LINE_SLASH, block: true, triple: true, sq: true, at: true, pascal: true,
    }),
    go: makeCodeRules({
        kw: 'break case chan const continue default defer else fallthrough false for func go goto if import interface iota map nil package range return select struct switch true type var',
        ty: 'any bool byte comparable complex64 complex128 error float32 float64 int int8 int16 int32 int64 rune string uint uint8 uint16 uint32 uint64 uintptr',
        line: R_LINE_SLASH, block: true, sq: true, bt: 'raw', pascal: true,
    }),
    sql: makeCodeRules({
        kw: 'all alter and as asc begin between by case cast check coalesce commit conflict create cross default delete desc distinct do drop else end exists explain false foreign from full group having in index inner insert into is join key left like limit not nothing null offset on or order outer pragma primary recursive references returning right rollback select set table then transaction true union unique update vacuum values view when where with',
        ty: 'bigint blob bool boolean char date decimal double float int integer json jsonb numeric real smallint text time timestamp uuid varchar',
        line: R_LINE_DASH, block: true, sq: true, bt: 'raw', ci: true,
    }),
    json: [
        R_LINE_SLASH, R_BLOCK_CMT,
        [/"(?:[^"\\\n]|\\.)*"?/y, (raw, code, end) => tok(/^[ \t]*:/.test(code.slice(end, end + 16)) ? 'key' : 'str', raw)],
        [/-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?/y, 'num'],
        [/\b(?:true|false|null)\b/y, 'kw'],
    ],
    bash: [
        [/#[^\n]*/y, (raw, code, end) => (end - raw.length === 0 || /[\s;|&(]/.test(code[end - raw.length - 1])) ? tok('cmt', raw) : escapeHtml(raw)],
        R_DSTR, R_SSTR,
        [/\$(?:\{[^}]*\}?|[A-Za-z_][A-Za-z0-9_]*|[0-9?@#*$!-])/y, 'var'],
        [/\d+/y, (raw, code, end) => {
            const s = end - raw.length;
            return (s === 0 || /[\s=:(,[]/.test(code[s - 1])) && (end === code.length || /[\s;)|&\],]/.test(code[end])) ? tok('num', raw) : escapeHtml(raw);
        }],
        [/[A-Za-z_$][A-Za-z0-9_$-]*/y, (word, code, end) => {
            const s = end - word.length;
            if (s > 0 && /[A-Za-z0-9_$-]/.test(code[s - 1])) return escapeHtml(word);
            if (code[end] === '=' && /^[A-Za-z_][A-Za-z0-9_]*$/.test(word)) return tok('var', word);
            return BASH_KEYWORDS.has(word) && code[end] !== '=' ? tok('kw', word) : escapeHtml(word);
        }],
    ],
    css: [
        R_BLOCK_CMT, R_LINE_SLASH, R_DSTR, R_SSTR,
        [/@[A-Za-z-][A-Za-z0-9_-]*/y, 'kw'],
        [/--[A-Za-z0-9_-]+/y, 'var'],
        [/#(?:[0-9a-fA-F]{8}|[0-9a-fA-F]{6}|[0-9a-fA-F]{4}|[0-9a-fA-F]{3})\b/y, 'num'],
        [/(?:\d+(?:\.\d+)?|\.\d+)[A-Za-z%]*/y, 'num'],
        [/[A-Za-z-][A-Za-z0-9_-]*/y, (word, code, end) => {
            const rest = code.slice(end, end + 16);
            return /^[ \t]*:(?!:)/.test(rest) ? tok('attr', word) : escapeHtml(word);
        }],
    ],
};

const HTML_TAG_RULES: readonly TokenRule[] = [
    [/"(?:[^"\\\n]|\\.)*"?|'(?:[^'\\\n]|\\.)*'?/y, 'str'],
    [/[A-Za-z0-9:@_.-]+(?==)/y, 'attr'],
    [/=(?:"(?:[^"\\\n]|\\.)*"?|'(?:[^'\\\n]|\\.)*'?|[^\s>]+)/y, raw => `=${tok('str', raw.slice(1))}`],
    [/[A-Za-z0-9:@_.-]+/y, 'attr'],
];

const HTML_RULES: readonly TokenRule[] = [
    [/<!--[\s\S]*?(?:-->|$)/y, 'cmt'],
    [/<![^>]*>?/y, 'meta'],
    [/<\/?[A-Za-z][A-Za-z0-9:_-]*(?:[^>"']|"(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*')*\/?>?/y, raw => {
        const m = /^(<\/?[A-Za-z][A-Za-z0-9:_-]*)([\s\S]*?)(\/?>)?$/.exec(raw);
        if (!m) return escapeHtml(raw);
        return tok('tag', m[1]) + runTokenizer(m[2], HTML_TAG_RULES) + (m[3] ? tok('tag', m[3]) : '');
    }],
];

function highlightYamlValue(v: string): string {
    const t = v.trim();
    if (!t) return escapeHtml(v);
    const i = v.indexOf(t);
    const cls = (t.startsWith('"') && t.endsWith('"')) || (t.startsWith('\'') && t.endsWith('\'')) ? 'str'
        : /^[&*!]/.test(t) ? 'meta'
        : YAML_KEYWORDS.has(t.toLowerCase()) ? 'kw'
        : /^-?(?:0x[0-9a-fA-F_]+|0o[0-7_]+|\d[\d_]*(?:\.\d[\d_]*)?(?:[eE][+-]?\d+)?)$/.test(t) ? 'num' : '';
    return cls ? `${escapeHtml(v.slice(0, i))}${tok(cls, t)}${escapeHtml(v.slice(i + t.length))}` : escapeHtml(v);
}

function highlightYaml(code: string): string {
    return code.split('\n').map(line => {
        const t = line.trim();
        if (t === '---' || t === '...') return tok('meta', line);
        if (t.startsWith('#')) return tok('cmt', line);
        const cmtMatch = /^(?:[^"'#]|"(?:\\.|[^"])*"|'(?:''|[^'])*')*?(?:^|[ \t])(#.*)$/.exec(line);
        const commentIdx = cmtMatch ? line.length - cmtMatch[1].length : -1;
        const body = commentIdx >= 0 ? line.slice(0, commentIdx) : line;
        const cmt = commentIdx >= 0 ? tok('cmt', line.slice(commentIdx)) : '';
        const km = /^(\s*(?:-\s+)?)("(?:\\.|[^"])*"|'(?:''|[^'])*'|[A-Za-z0-9_./-]+)(\s*:(?:\s|$))(.*)$/.exec(body);
        if (km) return `${escapeHtml(km[1])}${tok('key', km[2])}${escapeHtml(km[3])}${highlightYamlValue(km[4])}${cmt}`;
        const lm = /^(\s*-\s+)(.*)$/.exec(body);
        return lm ? `${escapeHtml(lm[1])}${highlightYamlValue(lm[2])}${cmt}` : `${highlightYamlValue(body)}${cmt}`;
    }).join('\n');
}

function highlightDiff(code: string): string {
    return code.split('\n').map(line =>
        /^(?:diff --git |index |--- |\+\+\+ |new file|deleted file|rename (?:from|to) )/.test(line) ? tok('meta', line)
            : line.startsWith('@@') ? tok('hunk', line)
            : line.startsWith('+') ? tok('add', line)
            : line.startsWith('-') ? tok('del', line) : escapeHtml(line)
    ).join('\n');
}

const LANGUAGE_ALIASES: Readonly<Record<string, string>> = {
    rs: 'rust', rust: 'rust',
    ts: 'ts', tsx: 'ts', typescript: 'ts', js: 'ts', jsx: 'ts', mjs: 'ts', cjs: 'ts', javascript: 'ts',
    py: 'python', py3: 'python', python: 'python',
    swift: 'swift',
    kt: 'kotlin', kts: 'kotlin', kotlin: 'kotlin',
    go: 'go', golang: 'go',
    json: 'json', jsonc: 'json',
    yaml: 'yaml', yml: 'yaml',
    sh: 'bash', bash: 'bash', zsh: 'bash', shell: 'bash', fish: 'bash',
    sql: 'sql', sqlite: 'sql', postgres: 'sql', postgresql: 'sql', mysql: 'sql',
    html: 'html', htm: 'html', xml: 'html', svg: 'html', svelte: 'html', vue: 'html',
    css: 'css', scss: 'css', less: 'css',
    diff: 'diff', patch: 'diff',
};

const HIGHLIGHTERS: Readonly<Record<string, (code: string) => string>> = {
    ...Object.fromEntries(Object.entries(CODE_RULES).map(([k, rules]) => [k, (c: string) => runTokenizer(c, rules)])),
    html: c => runTokenizer(c, HTML_RULES),
    yaml: highlightYaml,
    diff: highlightDiff,
};

/**
 * XSS-safe, zero-dependency syntax highlighter for fenced code blocks and diffs.
 * Every input character is HTML-escaped before wrapping in `<span class="tok-...">`.
 */
export function highlightCode(code: string, lang?: string): string {
    if (!code) return '';
    // Guard against main-thread stalls on huge logs/minified JSON dumps (>128 KiB).
    if (code.length > 131072) return escapeHtml(code);
    const normalized = LANGUAGE_ALIASES[(lang ?? '').trim().toLowerCase()] ?? '';
    const cacheable = code.length <= 32768;
    const cacheKey = cacheable ? `${normalized}\0${code}` : '';
    if (cacheable) {
        const hit = HIGHLIGHT_CACHE.get(cacheKey);
        if (hit !== undefined) return hit;
    }
    const result = (HIGHLIGHTERS[normalized] ?? escapeHtml)(code);
    if (cacheable) HIGHLIGHT_CACHE.set(cacheKey, result);
    return result;
}

const MATH_GREEK: Readonly<Record<string, string>> = {
    alpha: 'α', beta: 'β', gamma: 'γ', delta: 'δ', epsilon: 'ε', varepsilon: 'ε',
    zeta: 'ζ', eta: 'η', theta: 'θ', vartheta: 'ϑ', iota: 'ι', kappa: 'κ',
    lambda: 'λ', mu: 'μ', nu: 'ν', xi: 'ξ', omicron: 'ο', pi: 'π', varpi: 'ϖ',
    rho: 'ρ', varrho: 'ϱ', sigma: 'σ', varsigma: 'ς', tau: 'τ', upsilon: 'υ',
    phi: 'φ', varphi: 'ϕ', chi: 'χ', psi: 'ψ', omega: 'ω',
    Gamma: 'Γ', Delta: 'Δ', Theta: 'Θ', Lambda: 'Λ', Xi: 'Ξ', Pi: 'Π',
    Sigma: 'Σ', Upsilon: 'Υ', Phi: 'Φ', Psi: 'Ψ', Omega: 'Ω',
};

const MATH_SYMBOLS: Readonly<Record<string, string>> = {
    sum: '∑', prod: '∏', int: '∫', iint: '∬', iiint: '∭', oint: '∮', infty: '∞',
    pm: '±', mp: '∓', times: '×', div: '÷', cdot: '·', cdots: '⋯', ldots: '…', dots: '…', vdots: '⋮', ddots: '⋱',
    le: '≤', leq: '≤', ge: '≥', geq: '≥', ne: '≠', neq: '≠', approx: '≈', equiv: '≡',
    sim: '∼', simeq: '≃', cong: '≅', propto: '∝', ll: '≪', gg: '≫',
    to: '→', rightarrow: '→', leftarrow: '←', leftrightarrow: '↔',
    Rightarrow: '⇒', Leftarrow: '⇐', Leftrightarrow: '⇔', implies: '⇒', iff: '⇔', mapsto: '↦',
    in: '∈', notin: '∉', ni: '∋', subset: '⊂', supset: '⊃', subseteq: '⊆', supseteq: '⊇',
    cup: '∪', cap: '∩', emptyset: '∅', varnothing: '∅',
    forall: '∀', exists: '∃', nexists: '∄', neg: '¬', lnot: '¬',
    land: '∧', lor: '∨', wedge: '∧', vee: '∨',
    partial: '∂', nabla: '∇', degree: '°', angle: '∠', top: '⊤', bot: '⊥', perp: '⊥', parallel: '∥',
    prime: '′', dagger: '†', ddagger: '‡', ell: 'ℓ', hbar: 'ℏ', Re: 'ℜ', Im: 'ℑ', aleph: 'ℵ',
    circ: '∘', bullet: '•', star: '⋆', ast: '∗', setminus: '∖', oplus: '⊕', otimes: '⊗',
    langle: '⟨', rangle: '⟩', lfloor: '⌊', rfloor: '⌋', lceil: '⌈', rceil: '⌉',
    quad: '\u2001', qquad: '\u2001\u2001',
};

const MATH_OPERATORS = new Set([
    'sin', 'cos', 'tan', 'cot', 'sec', 'csc', 'arcsin', 'arccos', 'arctan',
    'sinh', 'cosh', 'tanh', 'log', 'ln', 'exp', 'lim', 'max', 'min', 'sup', 'inf',
    'det', 'dim', 'ker', 'deg', 'gcd', 'arg', 'Pr', 'mod',
]);

const MATH_BLACKBOARD: Readonly<Record<string, string>> = {
    C: 'ℂ', H: 'ℍ', N: 'ℕ', P: 'ℙ', Q: 'ℚ', R: 'ℝ', Z: 'ℤ',
};

function skipMathSpaces(src: string, pos: number, end: number): number {
    while (pos < end && (src[pos] === ' ' || src[pos] === '\t')) pos++;
    return pos;
}

function readMathGroup(src: string, start: number, end: number): { content: string; next: number } {
    const pos = skipMathSpaces(src, start, end);
    if (pos >= end) return { content: '', next: pos };
    if (src[pos] === '{') {
        let depth = 1;
        let i = pos + 1;
        while (i < end && depth > 0) {
            if (src[i] === '\\' && i + 1 < end) {
                i += 2;
                continue;
            }
            if (src[i] === '{') depth++;
            else if (src[i] === '}') depth--;
            if (depth === 0) {
                return { content: src.slice(pos + 1, i), next: i + 1 };
            }
            i++;
        }
        return { content: src.slice(pos + 1, end), next: end };
    }
    if (src[pos] === '\\' && pos + 1 < end) {
        if (/[A-Za-z]/.test(src[pos + 1])) {
            let i = pos + 2;
            while (i < end && /[A-Za-z]/.test(src[i])) i++;
            return { content: src.slice(pos, i), next: i };
        }
        return { content: src.slice(pos, pos + 2), next: pos + 2 };
    }
    return { content: src[pos], next: pos + 1 };
}

const MATH_ESCAPES: Readonly<Record<string, string>> = {
    '\\': '<br />', ',': '\u2009', ';': '\u2005', ':': '\u2005', '!': '', ' ': '&nbsp;', '|': '‖',
};
const MATH_STYLE_CLASS: Readonly<Record<string, string>> = {
    mathbf: 'math-bf', boldsymbol: 'math-bf', bm: 'math-bf', mathit: 'math-it', mathcal: 'math-cal',
};

function formatMathRange(src: string, start: number, end: number, depth: number): string {
    if (depth > 24) return escapeHtml(src.slice(start, end));
    const fmt = (s: string) => formatMathRange(s, 0, s.length, depth + 1);
    const out: string[] = [];
    let i = start;

    while (i < end) {
        const ch = src[i];

        if (ch === '\\' && i + 1 < end) {
            const next = src[i + 1];
            if (Object.hasOwn(MATH_ESCAPES, next)) {
                if (MATH_ESCAPES[next]) out.push(MATH_ESCAPES[next]);
                i += 2;
                continue;
            }
            if ('{}%$_&#'.includes(next)) {
                out.push(escapeHtml(next));
                i += 2;
                continue;
            }
            if (/[A-Za-z]/.test(next)) {
                let cmdEnd = i + 2;
                while (cmdEnd < end && /[A-Za-z]/.test(src[cmdEnd])) cmdEnd++;
                const cmd = src.slice(i + 1, cmdEnd);

                if (cmd === 'frac' || cmd === 'dfrac' || cmd === 'tfrac' || cmd === 'cfrac') {
                    const num = readMathGroup(src, cmdEnd, end);
                    const den = readMathGroup(src, num.next, end);
                    out.push(`<span class="math-frac"><span class="math-frac-num">${fmt(num.content)}</span><span class="math-frac-den">${fmt(den.content)}</span></span>`);
                    i = den.next;
                } else if (cmd === 'sqrt') {
                    let p = skipMathSpaces(src, cmdEnd, end);
                    let rootHtml = '';
                    if (p < end && src[p] === '[') {
                        let r = p + 1;
                        while (r < end && src[r] !== ']') r += src[r] === '\\' && r + 1 < end ? 2 : 1;
                        if (r < end && src[r] === ']') {
                            rootHtml = `<sup class="math-root">${fmt(src.slice(p + 1, r))}</sup>`;
                            p = r + 1;
                        }
                    }
                    const body = readMathGroup(src, p, end);
                    out.push(`<span class="math-sqrt">${rootHtml}<span class="math-sqrt-sign" aria-hidden="true">√</span><span class="math-sqrt-body">${fmt(body.content)}</span></span>`);
                    i = body.next;
                } else if (cmd === 'text' || cmd === 'mathrm' || cmd === 'operatorname') {
                    const body = readMathGroup(src, cmdEnd, end);
                    out.push(`<span class="math-text">${escapeHtml(body.content)}</span>`);
                    i = body.next;
                } else if (Object.hasOwn(MATH_STYLE_CLASS, cmd)) {
                    const body = readMathGroup(src, cmdEnd, end);
                    out.push(`<span class="${MATH_STYLE_CLASS[cmd]}">${fmt(body.content)}</span>`);
                    i = body.next;
                } else if (cmd === 'mathbb') {
                    const body = readMathGroup(src, cmdEnd, end);
                    const trimmed = body.content.trim();
                    out.push(trimmed.length === 1 && Object.hasOwn(MATH_BLACKBOARD, trimmed) ? MATH_BLACKBOARD[trimmed] : `<span class="math-bb">${fmt(body.content)}</span>`);
                    i = body.next;
                } else if (cmd === 'left' || cmd === 'right') {
                    const p = skipMathSpaces(src, cmdEnd, end);
                    i = p < end && src[p] === '.' ? p + 1 : p;
                } else if (Object.hasOwn(MATH_GREEK, cmd)) {
                    out.push(MATH_GREEK[cmd]); i = cmdEnd;
                } else if (Object.hasOwn(MATH_SYMBOLS, cmd)) {
                    out.push(MATH_SYMBOLS[cmd]); i = cmdEnd;
                } else if (MATH_OPERATORS.has(cmd)) {
                    out.push(`<span class="math-op">${escapeHtml(cmd)}</span>`); i = cmdEnd;
                } else {
                    out.push(escapeHtml(`\\${cmd}`)); i = cmdEnd;
                }
                continue;
            }
            out.push(escapeHtml(ch));
            i++;
            continue;
        }

        if (ch === '^' || ch === '_') {
            const tag = ch === '^' ? 'sup' : 'sub';
            const arg = readMathGroup(src, i + 1, end);
            out.push(`<${tag}>${fmt(arg.content)}</${tag}>`);
            i = arg.next;
        } else if (ch === '{') {
            const group = readMathGroup(src, i, end);
            out.push(fmt(group.content));
            i = group.next;
        } else if (ch === '}') {
            i++;
        } else if (ch === '\n') {
            out.push('<br />');
            i++;
        } else {
            out.push(escapeHtml(ch));
            i++;
        }
    }

    return out.join('');
}

/**
 * XSS-safe, zero-dependency LaTeX math expression formatter.
 * Formats common symbols, fractions, radicals, superscripts, and subscripts
 * into semantic HTML while escaping all raw user text via `escapeHtml`.
 */
export function renderMathExpression(tex: string): string {
    if (!tex) return '';
    const cacheable = tex.length <= 8192;
    if (cacheable) {
        const hit = MATH_CACHE.get(tex);
        if (hit !== undefined) return hit;
    }
    const result = formatMathRange(tex, 0, tex.length, 0);
    if (cacheable) MATH_CACHE.set(tex, result);
    return result;
}

/**
 * Returns true only for compact inline citation links such as `[1]`, `1`, `[source]`, or `[ref 2]`.
 * Normal HTTP/HTTPS web links return false so they render with standard readable link styling.
 */
export function isInlineReferenceLink(href: string | undefined, children: InlineNode[]): boolean {
    if (!href || !/^https?:/i.test(href)) return false;
    const label = inlineText(children, '').trim();
    return Boolean(label) && /^(?:\[\s*(?:\d{1,3}|source|ref(?:\s*\d{1,3})?)\s*\]|\d{1,3}|source|ref(?:\s*\d{1,3})?)$/i.test(label);
}

const excerptLink = new RegExp(excerptLinkPattern, 'g');

export function stripMarkdownPreview(raw: string): string {
    return mathPreviewText(raw.slice(0, 640))
        .replace(/```[\w-]*\n?/g, ' ')
        .replace(/^\s*\|?(?:\s*:?-{3,}:?\s*\|)+\s*$/gm, ' ')
        .replace(/\|/g, ' ')
        .replace(excerptLink, '$1')
        .replace(/`([^`]+)`/g, '$1')
        .replace(/^\s{0,3}(?:#{1,6}\s+|>\s*|[-*+]\s+|\d+\.\s+)/gm, '')
        .replace(/[*_~]+/g, '')
        .replace(/\s+/g, ' ')
        .trim()
        .slice(0, 240);
}
