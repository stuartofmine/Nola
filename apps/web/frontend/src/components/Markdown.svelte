<script module lang="ts">
    import type { InlineNode, MarkdownBlock } from '../lib/markdown';
    const proseScriptCache = new WeakMap<readonly InlineNode[], 'ja' | 'ko' | null>();
    type MermaidDiagramComponent = typeof import('./MermaidDiagram.svelte').default;
    type SvgDiagramComponent = typeof import('./SvgDiagram.svelte').default;
    let cachedMermaid: MermaidDiagramComponent | null = null, mermaidPromise: Promise<MermaidDiagramComponent> | null = null;
    let cachedSvg: SvgDiagramComponent | null = null, svgPromise: Promise<SvgDiagramComponent> | null = null;
    const loadMermaidDiagram = () => cachedMermaid ? Promise.resolve(cachedMermaid) : (mermaidPromise ??= import('./MermaidDiagram.svelte').then(m => (cachedMermaid = m.default)));
    const loadSvgDiagram = () => cachedSvg ? Promise.resolve(cachedSvg) : (svgPromise ??= import('./SvgDiagram.svelte').then(m => (cachedSvg = m.default)));
    function detectDiagramBlocks(nodes: readonly MarkdownBlock[]): { mermaid: boolean; svg: boolean } {
        let mermaid = false, svg = false;
        const visit = (list: readonly MarkdownBlock[]) => {
            for (const node of list) {
                if (mermaid && svg) return;
                if (node.kind === 'code') { const lang = node.language?.toLowerCase(); if (lang === 'mermaid') mermaid = true; else if (lang === 'svg') svg = true; }
                else if (node.kind === 'quote') visit(node.children);
                else if (node.kind === 'list') for (const item of node.items) visit(item.children);
            }
        };
        visit(nodes); return { mermaid, svg };
    }
</script>

<script lang="ts">
    import PrototypeIcon from './PrototypeIcon.svelte';
    import { untrack, setContext, tick, onDestroy } from 'svelte';
    import { copyTextToClipboard } from '../lib/clipboard';
    import { genericLinkLabels } from '../lib/corePresentationPolicy';
    import { locale, t } from '../lib/i18n';
    import { StreamingMarkdownCache, highlightCode, inlineText, isInlineReferenceLink, renderMathExpression, serializeTableToMarkdown } from '../lib/markdown';
    import { STREAMING_TEXT_SELECTION, TEXT_REVEAL_MS, captureTextSelection, hasTextSelection } from '../lib/streamingText';
    import { pushToast } from '../lib/toast';
    import StreamingText from './StreamingText.svelte';

    import { replyMotion } from '../lib/replyMotion';

    let { source, streaming = false, initialText = '', prose = false, embedImages = true }: {
        source: string; prose?: boolean; streaming?: boolean; initialText?: string; embedImages?: boolean;
    } = $props();
    let MermaidDiagramView = $state<MermaidDiagramComponent | null>(cachedMermaid), SvgDiagramView = $state<SvgDiagramComponent | null>(cachedSvg);
    let wrapOverrides = $state<Record<string, boolean>>({}), container: HTMLDivElement, selectionQueued = false;

    function compactBareUrlLabel(rawLabel: string, href: string): string | null {
        const lower = rawLabel.trim().toLowerCase();
        if (!lower.startsWith('https://') && !lower.startsWith('http://')) return null;
        try {
            const p = new URL(href);
            let display = p.host.toLowerCase().startsWith('www.') ? p.host.slice(4) : p.host;
            if (p.pathname && p.pathname !== '/') display += p.pathname.endsWith('/') ? p.pathname.slice(0, -1) : p.pathname;
            if (p.search) display += p.search;
            return display.length > 44 ? `${display.slice(0, 43)}…` : display;
        } catch { return null; }
    }
    function detectProseScript(nodes: readonly InlineNode[]): 'ja' | 'ko' | null {
        for (const node of nodes) {
            if (node.kind === 'text') { const m = /[\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}]/u.exec(node.text); if (m) return /\p{Script=Hangul}/u.test(m[0]) ? 'ko' : 'ja'; }
            else if ('children' in node) { const s = detectProseScript(node.children); if (s) return s; }
        }
        return null;
    }
    function proseScript(nodes: readonly InlineNode[]): 'ja' | 'ko' | undefined {
        if (!prose) return;
        const cached = proseScriptCache.get(nodes);
        if (cached !== undefined) return cached ?? undefined;
        const script = detectProseScript(nodes); proseScriptCache.set(nodes, script); return script ?? undefined;
    }
    function preserveSelection() {
        if (selectionQueued || !container || !hasTextSelection()) return;
        const restore = captureTextSelection(container);
        if (!restore) return;
        selectionQueued = true; void tick().then(() => { selectionQueued = false; restore(); });
    }
    setContext(STREAMING_TEXT_SELECTION, preserveSelection);
    let wasStreaming = untrack(() => streaming), streamed = $state(untrack(() => streaming));
    $effect.pre(() => { if (streaming) streamed = true; });
    $effect.pre(() => { source; if (streaming || wasStreaming) preserveSelection(); wasStreaming = streaming; });

    const cache = new StreamingMarkdownCache();
    const initialSnapshot = untrack(() => (streaming && initialText ? cache.update(initialText, true) : null));
    let previousStableLen = initialSnapshot ? initialSnapshot.stableTextLength : 0, previousTail = initialSnapshot ? initialSnapshot.tailText : '', previousPrefixResets = cache.prefixResets;
    let previousStableBlockCount = initialSnapshot ? initialSnapshot.stableBlocks.length : 0;
    let visiblePrefix = $state(previousStableLen + previousTail.length), prevStreaming = untrack(() => streaming), lastNonStreamingSource = untrack(() => source);
    let settling = $state(false), settleTimer: ReturnType<typeof setTimeout> | undefined;
    let settlingBlockKeys = $state<Record<string, true>>({});
    const blockSettleTimers = new Map<string, ReturnType<typeof setTimeout>>();
    const snapshot = $derived(cache.update(source, streaming));

    let scannedStableCount = 0;
    let scannedResets = cache.prefixResets;
    $effect(() => {
        if (MermaidDiagramView && SvgDiagramView) return;
        if (cache.prefixResets !== scannedResets || snapshot.stableBlocks.length < scannedStableCount) {
            scannedStableCount = 0;
            scannedResets = cache.prefixResets;
        }
        const newStable = snapshot.stableBlocks.slice(scannedStableCount);
        const foundStable = newStable.length > 0 ? detectDiagramBlocks(newStable) : { mermaid: false, svg: false };
        scannedStableCount = snapshot.stableBlocks.length;
        const foundTail = snapshot.tailBlocks.length > 0 ? detectDiagramBlocks(snapshot.tailBlocks) : { mermaid: false, svg: false };
        if ((foundStable.mermaid || foundTail.mermaid) && !MermaidDiagramView) void loadMermaidDiagram().then(c => (MermaidDiagramView = c));
        if ((foundStable.svg || foundTail.svg) && !SvgDiagramView) void loadSvgDiagram().then(c => (SvgDiagramView = c));
    });
    $effect.pre(() => {
        const currentSource = source;
        if (streaming) {
            clearTimeout(settleTimer); settleTimer = undefined; settling = false; prevStreaming = true; lastNonStreamingSource = currentSource;
            const nextStableLen = snapshot.stableTextLength, nextTail = snapshot.tailText, nextTotalLen = nextStableLen + nextTail.length, prevTotalLen = previousStableLen + previousTail.length, resets = cache.prefixResets;
            const nextStableCount = snapshot.stableBlocks.length;
            if (resets !== previousPrefixResets || nextStableCount < previousStableBlockCount) {
                previousStableBlockCount = nextStableCount;
            } else if (nextStableCount > previousStableBlockCount) {
                // Keep StreamingText mounted for TEXT_REVEAL_MS after a heading,
                // paragraph, or list seals into stableBlocks so its water-wave
                // finishes fading instead of snapping to 100% opacity mid-wave.
                const nextKeys = { ...settlingBlockKeys };
                for (let idx = previousStableBlockCount; idx < nextStableCount; idx++) {
                    const promoted = snapshot.stableBlocks[idx];
                    const key = snapshot.blockIdOf(promoted) ?? `b:${idx}`;
                    nextKeys[key] = true;
                    const existing = blockSettleTimers.get(key);
                    if (existing) clearTimeout(existing);
                    blockSettleTimers.set(key, setTimeout(() => {
                        blockSettleTimers.delete(key);
                        if (settlingBlockKeys[key]) {
                            const updated = { ...settlingBlockKeys };
                            delete updated[key];
                            settlingBlockKeys = updated;
                        }
                    }, TEXT_REVEAL_MS + 40));
                }
                settlingBlockKeys = nextKeys;
                previousStableBlockCount = nextStableCount;
            }
            visiblePrefix = resets === previousPrefixResets
                ? (nextStableLen === previousStableLen && nextTail.startsWith(previousTail) ? prevTotalLen : nextStableLen > previousStableLen ? Math.min(prevTotalLen, nextTotalLen) : nextTotalLen)
                : nextTotalLen;
            previousStableLen = nextStableLen; previousTail = nextTail; previousPrefixResets = resets; return;
        }
        if (prevStreaming) {
            prevStreaming = false; lastNonStreamingSource = currentSource;
            previousStableBlockCount = 0;
            if (previousStableLen + previousTail.length > 0) {
                settling = true; clearTimeout(settleTimer);
                settleTimer = setTimeout(() => { settleTimer = undefined; settling = false; previousStableLen = 0; previousTail = ''; previousPrefixResets = cache.prefixResets; visiblePrefix = 0; }, Math.max(replyMotion.handoffMs, TEXT_REVEAL_MS + 20));
                return;
            }
        }
        if (settling && currentSource !== lastNonStreamingSource) { clearTimeout(settleTimer); settleTimer = undefined; settling = false; }
        lastNonStreamingSource = currentSource;
        if (!settling) { previousStableLen = 0; previousTail = ''; previousStableBlockCount = 0; previousPrefixResets = cache.prefixResets; visiblePrefix = 0; }
    });
    const prefix = (node: object, length: number) => Math.max(0, Math.min(length, visiblePrefix - snapshot.offsetOf(node)));
    const blockKey = (node: MarkdownBlock, scope: string, index: number) => snapshot.blockIdOf(node) ?? `${scope}:${index}`;
    const codeBlockKey = (node: MarkdownBlock, scope: string, index: number) => `${blockKey(node, scope, index)}:code`;

    let copyNotice = $state(''), copiedBlockKey = $state<string | null>(null), copyGeneration = 0, copyTimer: ReturnType<typeof setTimeout> | undefined;
    $effect.pre(() => { source; if (!untrack(() => streaming)) { copyGeneration++; clearTimeout(copyTimer); copyNotice = ''; copiedBlockKey = null; } });
    onDestroy(() => {
        copyGeneration++;
        clearTimeout(copyTimer);
        clearTimeout(settleTimer);
        for (const timer of blockSettleTimers.values()) clearTimeout(timer);
        blockSettleTimers.clear();
    });

    type TableBlock = Extract<MarkdownBlock, { kind: 'table' }>;
    // Set a reading width in em from the immutable header. Incoming rows
    // can wrap but must not shift numbers the reader is already comparing.
    function columnWidths({ header, align }: TableBlock): number[] {
        return header.map((cell, index) => {
            const minimum = align[index] === 'center' || align[index] === 'right' ? 3 : 5;
            let width = 0;
            for (const character of inlineText(cell)) {
                width += character.charCodeAt(0) < 128 ? 0.58 : 1;
                if (width >= 14) break;
            }
            return Math.min(14, Math.max(minimum, width)) + 2;
        });
    }
    let expandedTableKey = $state<string | null>(null);
    function showTableDialog(dialog: HTMLDialogElement) {
        dialog.showModal();
        return { destroy() { dialog.close(); } };
    }
    async function copy(text: string, key: string) {
        const gen = ++copyGeneration; clearTimeout(copyTimer); copyNotice = ''; copiedBlockKey = null;
        const ok = await copyTextToClipboard(text);
        if (gen !== copyGeneration) return;
        if (ok) { copiedBlockKey = key; copyNotice = 'shell.markdown.copied'; copyTimer = setTimeout(() => { if (gen === copyGeneration) { copyNotice = ''; copiedBlockKey = null; } }, 1800); }
        else { copyNotice = 'shell.markdown.copy_failed'; copiedBlockKey = null; pushToast(t($locale, 'shell.markdown.copy_failed'), 'error'); }
    }
</script>

{#snippet tableToolbar(node: TableBlock, tKey: string, expanded: boolean)}
    <div class:table-modal-head={expanded} class:table-header={!expanded}>
        <span>{t($locale, 'shell.markdown.table_label')}</span>
        <div class="table-actions">
            <button type="button" class:copied={copiedBlockKey === tKey} aria-label={t($locale, copiedBlockKey === tKey ? 'shell.markdown.copied' : 'shell.markdown.copy')} title={t($locale, copiedBlockKey === tKey ? 'shell.markdown.copied' : 'shell.markdown.copy')} onclick={() => copy(serializeTableToMarkdown(node.header, node.rows, node.align), tKey)}>
                <PrototypeIcon name={copiedBlockKey === tKey ? 'check' : 'copy'} size={15} />
            </button>
            {#if expanded}
                <button type="button" aria-label={t($locale, 'a2ui.close')} title={t($locale, 'a2ui.close')} onclick={event => event.currentTarget.closest('dialog')?.close()}>
                    <PrototypeIcon name="close" size={15} />
                </button>
            {:else}
                <button type="button" aria-haspopup="dialog" onclick={() => expandedTableKey = tKey} aria-label={t($locale, 'shell.markdown.expand')} title={t($locale, 'shell.markdown.expand')}>
                    <PrototypeIcon name="expand" size={15} />
                </button>
            {/if}
        </div>
    </div>
{/snippet}

{#snippet markdownTable(node: TableBlock, live: boolean)}
    {@const widths = columnWidths(node)}
    <table style:min-width={widths.reduce((sum, width) => sum + width, 0) + 'em'}>
        <colgroup>{#each widths as width}<col style:width={width + 'em'} />{/each}</colgroup>
        <thead><tr>{#each node.header as cell, i}<th scope="col" style:text-align={node.align[i] ?? 'left'}>{@render inlines(cell, live && node.rows.length === 0)}</th>{/each}</tr></thead>
        <tbody>{#each node.rows as row, rowIdx}<tr>{#each row as cell, i}<td style:text-align={node.align[i] ?? 'left'}>{@render inlines(cell, live && rowIdx === node.rows.length - 1)}</td>{/each}</tr>{/each}</tbody>
    </table>
{/snippet}

{#snippet inlines(nodes: InlineNode[], live: boolean, activeStream = streaming)}
    {#each nodes as node}
        {#if node.kind === 'text'}{#if live}<StreamingText text={node.text} streaming={activeStream} visiblePrefix={prefix(node, node.text.length)} />{:else}{node.text}{/if}
        {:else if node.kind === 'code'}<code>{#if live}<StreamingText text={node.text} streaming={activeStream} visiblePrefix={prefix(node, node.text.length)} />{:else}{node.text}{/if}</code>
        {:else if node.kind === 'math'}<span class="math-inline">{@html renderMathExpression(node.text)}</span>
        {:else if node.kind === 'strong'}<strong>{@render inlines(node.children, live, activeStream)}</strong>
        {:else if node.kind === 'em'}<em>{@render inlines(node.children, live, activeStream)}</em>
        {:else if node.kind === 'del'}<del>{@render inlines(node.children, live, activeStream)}</del>
        {:else if node.kind === 'br'}<br />
        {:else if node.kind === 'link'}
            {#if node.href}
                {@const rawLabel = inlineText(node.children)}
                {@const host = genericLinkLabels.includes(rawLabel.trim().toLowerCase()) ? new URL(node.href).host : ''}
                {@const compactBare = !host ? compactBareUrlLabel(rawLabel, node.href) : null}
                <a class:inline-reference={!host && isInlineReferenceLink(node.href, node.children)} href={node.href} title={node.title ? `${node.href} · ${node.title}` : node.href} target="_blank" rel="noopener noreferrer">{#if compactBare}{compactBare}{:else}{@render inlines(node.children, live, activeStream)}{#if host}{' '}(<bdi>{host}</bdi>){/if}{/if}</a>
            {:else}{@render inlines(node.children, live, activeStream)}{/if}
        {:else if node.kind === 'image'}
            {#if node.href}
                {@const label = node.text || t($locale, 'shell.markdown.view_image')}
                <a class="markdown-image-link" href={node.href} target="_blank" rel="noopener noreferrer"
                    title={node.href} aria-label={t($locale, 'shell.markdown.image', { label })}>
                    {#if embedImages}
                        <img class="markdown-image" src={node.href} alt={label} loading="lazy" referrerpolicy="no-referrer" />
                    {:else}
                        {label} <PrototypeIcon name="external" size={13} />
                    {/if}
                </a>
            {:else}{node.text}{/if}
        {/if}
    {/each}
{/snippet}

{#snippet renderBlocks(nodes: readonly MarkdownBlock[], live: boolean, scope: string, stableCount = 0)}
    {#each nodes as node, blockIndex (blockKey(node, scope, blockIndex))}
        {@const bKey = blockKey(node, scope, blockIndex)}
        {@const isTail = blockIndex >= stableCount}
        {@const isSettlingPromoted = Boolean(settlingBlockKeys[bKey])}
        {@const blockLive = live && streaming && isTail}
        {@const inlineLive = (live || settling) && (isTail || isSettlingPromoted)}
        {@const inlineStreaming = streaming && isTail}
        {#if node.kind === 'paragraph'}<p data-script={proseScript(node.children)} data-live={inlineLive ? '' : undefined}>{@render inlines(node.children, inlineLive, inlineStreaming)}</p>
        {:else if node.kind === 'heading'}<svelte:element this={`h${Math.min(6, Math.max(1, node.depth))}`} data-script={proseScript(node.children)} data-live={inlineLive ? '' : undefined}>{@render inlines(node.children, inlineLive, inlineStreaming)}</svelte:element>
        {:else if node.kind === 'hr'}<hr />
        {:else if node.kind === 'quote'}<blockquote>{@render renderBlocks(node.children, inlineLive, `${bKey}.q`, inlineLive ? 0 : node.children.length)}</blockquote>
        {:else if node.kind === 'code'}
            {#if node.language?.toLowerCase() === 'mermaid' && !blockLive && MermaidDiagramView}<MermaidDiagramView source={node.text} />
            {:else if node.language?.toLowerCase() === 'svg' && !blockLive && SvgDiagramView}<SvgDiagramView source={node.text} />
            {:else if !(blockLive && !node.text.trim())}
            {@const key = codeBlockKey(node, scope, blockIndex)}
            {@const wrapped = wrapOverrides[key] ?? false}
            <div class="code-block">
                <div class="code-header">
                    <span>{node.language || t($locale, 'shell.markdown.code')}</span>
                    <button type="button" aria-pressed={wrapped} aria-label={t($locale, 'chatInspector.reviewWrapLines')} title={t($locale, 'chatInspector.reviewWrapLines')} onclick={() => (wrapOverrides[key] = !wrapped)}><svg aria-hidden="true" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.85" stroke-linecap="round" stroke-linejoin="round"><path d="M3 5h18M3 11h14a3.5 3.5 0 0 1 0 7h-5m3-3-3 3 3 3M3 18h4" /></svg></button>
                    <button type="button" class="code-copy-btn" class:copied={copiedBlockKey === key} aria-label={t($locale, copiedBlockKey === key ? 'shell.markdown.copied' : 'shell.markdown.copy')} title={t($locale, copiedBlockKey === key ? 'shell.markdown.copied' : 'shell.markdown.copy')} onclick={() => copy(node.text, key)}>
                        <PrototypeIcon name={copiedBlockKey === key ? 'check' : 'copy'} size={15} />
                    </button>
                </div>
                <!-- svelte-ignore a11y_no_noninteractive_tabindex (Keyboard users need to focus this overflow region to scroll code.) -->
                <pre class:wrapped tabindex="0" role="region" aria-label={t($locale, 'shell.markdown.code')}><code>{#if blockLive}<StreamingText text={node.text} streaming={true} visiblePrefix={prefix(node, node.text.length)} />{:else}{@html highlightCode(node.text, node.language)}{/if}</code></pre>
            </div>
            {/if}
        {:else if node.kind === 'math'}<div class="math-block" role="math" aria-label={node.text}>{@html renderMathExpression(node.text)}</div>
        {:else if node.kind === 'list'}
            <svelte:element this={node.ordered ? 'ol' : 'ul'} start={node.ordered ? node.start : undefined} data-live={inlineLive ? '' : undefined}>
                {#each node.items as item, itemIndex}<li class:task={item.checked !== undefined}>{#if item.checked !== undefined}<input type="checkbox" checked={item.checked} disabled aria-label={t($locale, item.checked ? 'shell.markdown.completed' : 'shell.markdown.incomplete')} />{/if}<div>{@render renderBlocks(item.children, inlineLive, `${bKey}.l${itemIndex}`, inlineLive ? 0 : item.children.length)}</div></li>{/each}
            </svelte:element>
        {:else if node.kind === 'table'}
            {@const tKey = `${bKey}:table`}
            <div class="table-card">
                {@render tableToolbar(node, tKey, false)}
                <!-- svelte-ignore a11y_no_noninteractive_tabindex (Keyboard users need to focus this overflow region to scroll wide tables.) -->
                <div class="table-scroll" tabindex="0" role="region" aria-label={t($locale, 'shell.markdown.table')}>{@render markdownTable(node, inlineLive)}</div>
            </div>
            {#if expandedTableKey === tKey}
                <dialog use:showTableDialog class="table-modal" aria-label={t($locale, 'shell.markdown.table')}
                    onclose={() => { if (expandedTableKey === tKey) expandedTableKey = null; }}
                    onclick={event => { if (event.target === event.currentTarget) event.currentTarget.close(); }}>
                    {@render tableToolbar(node, tKey, true)}
                    <div class="table-modal-body">{@render markdownTable(node, false)}</div>
                </dialog>
            {/if}
        {/if}
    {/each}
{/snippet}

<div class="markdown" dir="auto" class:prose class:streamed bind:this={container}>{@render renderBlocks(snapshot.blocks, streaming, 'b', snapshot.stableBlocks.length)}{#if copyNotice}<p class="sr-only copy-notice" role="status">{t($locale, copyNotice)}</p>{/if}</div>

<style>
    .markdown { min-width: 0; line-height: 1.625; overflow-wrap: anywhere; }
    .markdown.prose { --paper-font: var(--font-reading, var(--font-sans-default, inherit)); }
    :global(:root[data-reading-font='serif']) .markdown.prose { --paper-font: var(--font-reading, "Times New Roman", "Liberation Serif", Times, "Songti SC", "STSong", "SimSun", "NSimSun", "Noto Serif CJK SC", "Noto Serif SC", serif); }
    :global(:root[data-reading-font='serif']) .markdown.prose:lang(zh-Hant), :global(:root[data-reading-font='serif']) .markdown.prose:lang(zh-TW) { --paper-font: "Times New Roman", "Liberation Serif", Times, "Songti TC", "STSong", "PMingLiU", "MingLiU", "Noto Serif CJK TC", "Noto Serif TC", serif; }
    :global(:root[data-reading-font='serif']) .markdown.prose:lang(ja), :global(:root[data-reading-font='serif']) .markdown.prose :global([data-script="ja"]) { --paper-font: "Times New Roman", "Liberation Serif", Times, "Hiragino Mincho ProN", "Yu Mincho", "YuMincho", "MS PMincho", "Noto Serif CJK JP", "Noto Serif JP", serif; }
    :global(:root[data-reading-font='serif']) .markdown.prose:lang(ko), :global(:root[data-reading-font='serif']) .markdown.prose :global([data-script="ko"]) { --paper-font: "Times New Roman", "Liberation Serif", Times, "AppleMyungjo", "Nanum Myeongjo", "Batang", "Noto Serif CJK KR", "Noto Serif KR", serif; }
    :global(:root[data-reading-font='mono']) .markdown.prose { --paper-font: var(--font-mono, ui-monospace, SFMono-Regular, Menlo, monospace); }
    .markdown.prose :global(:is(p, h1, h2, h3, h4, h5, h6, li, blockquote, th, td)), .markdown.prose :global(li::marker) { font-family: var(--paper-font); }
    .markdown.prose :global(:is(p:not(.copy-notice), li)) { font-size: var(--text-prose, 0.96875rem); line-height: var(--prose-leading, 1.65); font-weight: var(--prose-weight, 450); }
    .markdown.prose > :global(:is(p, ul, ol, blockquote, h1, h2, h3, h4, h5, h6)) { max-width: min(100%, 68ch); }
    .markdown.prose > :global(:is(p, h1, h2, h3, h4, h5, h6)[data-script="cjk"]),
    .markdown.prose > :global(:is(p, h1, h2, h3, h4, h5, h6)[data-script="ja"]),
    .markdown.prose:lang(zh-Hans) > :global(:is(p, ul, ol, blockquote, h1, h2, h3, h4, h5, h6)),
    .markdown.prose:lang(zh-Hant) > :global(:is(p, ul, ol, blockquote, h1, h2, h3, h4, h5, h6)),
    .markdown.prose:lang(ja) > :global(:is(p, ul, ol, blockquote, h1, h2, h3, h4, h5, h6)) { max-width: min(100%, 42ic); }
    .markdown > :global(:first-child), blockquote > :global(:first-child), .markdown :global(li > div > p:first-child) { margin-top: 0; }
    .markdown > :global(:last-child), blockquote > :global(:last-child), .markdown :global(li > div > p:last-child) { margin-bottom: 0; }
    .markdown :global(p) { margin: 14px 0; }
    /* Preserve soft line breaks in replies without splitting a growing text node per line. */
    .markdown.prose :global(p) { white-space: pre-line; }
    /* Text someone watched arrive keeps its line breaks. Balancing it afterwards moves words already read. */
    .markdown:not(.streamed) :global(p) { text-wrap: pretty; }
    .markdown :global(h1), .markdown :global(h2), .markdown :global(h3), .markdown :global(h4), .markdown :global(h5), .markdown :global(h6) { font-weight: 650; margin: 1.45em 0 .4em; }
    .markdown:not(.streamed) :global(:is(h1, h2, h3, h4, h5, h6)) { text-wrap: balance; } .markdown.streamed :global(:is(h1, h2, h3, h4, h5, h6)) { text-wrap: wrap; }
    .markdown :global(h1) { font-size: 1.48em; line-height: 1.22; letter-spacing: -0.024em; }
    .markdown :global(h2) { font-size: 1.26em; line-height: 1.28; letter-spacing: -0.018em; }
    .markdown :global(h3) { font-size: 1.12em; line-height: 1.34; letter-spacing: -0.012em; }
    .markdown :global(h4), .markdown :global(h5), .markdown :global(h6) { font-size: 1em; line-height: 1.4; letter-spacing: -0.006em; }
    .markdown :global(a) { color: var(--md-link); text-decoration: underline; text-decoration-thickness: 1px; text-decoration-color: color-mix(in srgb, currentColor 32%, transparent); text-underline-offset: 3px; border-radius: 3px; transition: color 120ms ease, text-decoration-color 120ms ease, background-color 120ms ease; }
    .markdown :global(a:hover), .markdown :global(a:focus-visible) { text-decoration-color: color-mix(in srgb, currentColor 82%, transparent); background-color: color-mix(in srgb, currentColor 8%, transparent); }
    .markdown :global(a.markdown-image-link) { display: inline-block; max-width: 100%; text-decoration: none; }
    .markdown :global(img.markdown-image) { display: block; max-width: 100%; max-height: 480px; width: auto; height: auto; border-radius: 10px; border: 1px solid var(--border); margin: 6px 0; object-fit: contain; }
    .markdown :global(ul), .markdown :global(ol) { padding-inline-start: 1.65em; margin: .65em 0; } .markdown :global(li) { margin: .3em 0; padding-inline-start: .15em; }
    /* A list inside an item keeps the rhythm of the items around it. */
    .markdown :global(li :is(ul, ol)), .markdown :global(li > div > p:has(+ :is(ul, ol))) { margin-block: .3em; }
    .markdown :global(li > div > p:first-child) { margin-top: 0; }
    .markdown:not(.streamed) :global(li) { text-wrap: pretty; }
    li.task { list-style: none; display: flex; align-items: baseline; gap: .55em; } .task input { width: auto; margin: 0; }
    blockquote { position: relative; margin: 14px 0; padding-block: 10px; padding-inline: 17px 14px; border-radius: 8px; border: none; background: color-mix(in srgb, var(--content) 3%, transparent); color: var(--muted); }
    blockquote::before { content: ''; position: absolute; inset-inline-start: 4px; top: 6px; bottom: 6px; width: 3px; border-radius: 999px; background: color-mix(in srgb, var(--info) 78%, transparent); }
    .markdown :global(:not(pre) > code) { font-family: var(--font-code); font-size: .865em; font-weight: 450; background: color-mix(in srgb, var(--content) 6%, transparent); border: none; border-radius: 5px; padding: .12em .38em; }
    .code-block { margin: 1em 0; border: 1px solid color-mix(in srgb, var(--content) 10%, transparent); border-radius: 10px; background: var(--md-code-bg); overflow: hidden; contain: layout style paint; }
    .code-header { display: flex; justify-content: space-between; align-items: center; gap: 6px; min-height: 36px; padding-block: 3px; padding-inline: 12px 10px; background: color-mix(in srgb, var(--content) 4%, transparent); border-bottom: 1px solid color-mix(in srgb, var(--content) 8%, transparent); font-size: .85em; color: var(--muted); }
    .code-header > span { margin-inline-end: auto; max-width: 60%; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; font-size: var(--text-micro); font-weight: 600; line-height: 1.2; text-transform: uppercase; letter-spacing: 0.05em; padding: 2.5px 7px; border-radius: 999px; background: color-mix(in srgb, var(--content) 6%, transparent); color: var(--muted); }
    .code-header button, .table-header button, .table-modal-head button { display: inline-grid; place-items: center; width: 30px; min-width: 30px; min-height: 30px; padding: 0; border-radius: 7px; border: 1px solid transparent; background: transparent; box-shadow: none; color: var(--muted); cursor: pointer; transition: background-color 140ms ease, color 140ms ease; }
    .code-header button[aria-pressed="true"] { color: var(--content); background: var(--composer-pill-hover-bg); }
    .code-header button.copied, .table-header button.copied, .table-modal-head button.copied { color: var(--success); }
    pre { margin: 0; padding: 12px; overflow-x: auto; white-space: pre; word-break: normal; overflow-wrap: normal; line-height: 1.5; tab-size: 4; background: transparent; }
    .markdown pre code { font-family: var(--font-code); font-size: 0.8125rem; line-height: 1.55; padding: 0; background: none; border: 0; border-radius: 0; white-space: pre; word-break: normal; overflow-wrap: normal; }
    .markdown pre.wrapped, .markdown pre.wrapped code { white-space: pre-wrap; overflow-wrap: break-word; word-break: normal; }
    .markdown :global(.tok-kw) { color: var(--tok-kw); } .markdown :global(.tok-str) { color: var(--tok-str); } .markdown :global(.tok-num) { color: var(--tok-num); }
    .markdown :global(.tok-cmt) { color: var(--tok-cmt); font-style: italic; } .markdown :global(.tok-type) { color: var(--tok-type); } .markdown :global(.tok-attr) { color: var(--tok-attr); }
    .markdown :global(.tok-tag) { color: var(--tok-tag); } .markdown :global(.tok-meta) { color: var(--tok-meta); } .markdown :global(.tok-key) { color: var(--tok-key); } .markdown :global(.tok-var) { color: var(--tok-var); }
    .markdown :global(.tok-add) { display: inline-block; min-width: 100%; background: color-mix(in srgb, var(--tok-add) 11%, transparent); color: var(--tok-add); }
    .markdown :global(.tok-del) { display: inline-block; min-width: 100%; background: color-mix(in srgb, var(--tok-del) 11%, transparent); color: var(--tok-del); }
    .markdown :global(.tok-hunk) { display: inline-block; min-width: 100%; background: color-mix(in srgb, var(--tok-hunk) 12%, transparent); color: var(--tok-hunk); font-weight: 600; }
    .markdown :global(.math-inline) { line-height: 1; font-family: 'Cambria Math', 'STIX Two Math', 'Latin Modern Math', Georgia, 'Times New Roman', serif; font-size: 1.03em; padding: 0 .14em; color: var(--content); overflow-wrap: anywhere; }
    .markdown :global(.math-block) { margin: 1em 0; padding: 12px 16px; border: 1px solid var(--border); border-radius: 10px; background: var(--canvas); color: var(--content); font-family: 'Cambria Math', 'STIX Two Math', 'Latin Modern Math', Georgia, 'Times New Roman', serif; font-size: 1.12em; line-height: 1.7; text-align: center; overflow-x: auto; }
    .markdown :global(:is(.math-inline, .math-block) :is(sup, sub)) { font-size: .74em; line-height: 0; }
    .markdown :global(.math-frac) { display: inline-flex; flex-direction: column; align-items: center; vertical-align: middle; margin: 0 .18em; font-size: .92em; line-height: 1.25; text-align: center; }
    .markdown :global(.math-frac-num) { display: block; padding: 0 .24em .1em; border-bottom: 1px solid currentColor; width: 100%; } .markdown :global(.math-frac-den) { display: block; padding: .1em .24em 0; width: 100%; }
    .markdown :global(.math-sqrt) { display: inline-flex; align-items: baseline; } .markdown :global(.math-sqrt-sign) { font-size: 1.08em; margin-inline-end: .04em; } .markdown :global(.math-sqrt-body) { border-top: 1px solid currentColor; padding: .05em .18em 0; } .markdown :global(.math-root) { font-size: .68em; margin-inline-end: -.15em; }
    .markdown :global(.math-text), .markdown :global(.math-op) { font-family: inherit; font-style: normal; } .markdown :global(.math-bf) { font-weight: 700; } .markdown :global(.math-it) { font-style: italic; } .markdown :global(.math-bb) { font-weight: 600; letter-spacing: .04em; } .markdown :global(.math-cal) { font-style: italic; font-family: Georgia, serif; }
    .markdown :global(a.inline-reference) { display: inline-flex; align-items: center; min-height: 0; padding: 1px 7px; margin: 0 2px; border-radius: 999px; background: color-mix(in srgb, var(--muted) 12%, transparent); color: var(--muted); font-size: .82em; font-weight: 400; line-height: 1.35; text-decoration: none; vertical-align: baseline; cursor: pointer; transition: background-color 140ms ease, color 140ms ease; }
    .markdown :global(a.inline-reference:hover), .markdown :global(a.inline-reference:focus-visible) { background: color-mix(in srgb, var(--muted) 22%, transparent); color: var(--content); text-decoration: none; }
    .markdown :global(a.inline-reference strong) { font-weight: 400; }
    .table-card { margin: 1.1em 0; border: 1px solid var(--hairline); border-radius: var(--panel-radius); overflow: hidden; contain: layout style paint; background: var(--surface); box-shadow: var(--surface-shadow); }
    .table-header { display: flex; justify-content: space-between; align-items: center; gap: 10px; min-height: 34px; padding-block: 4px; padding-inline: 14px 10px; background: transparent; border-bottom: 1px solid var(--hairline); font-size: var(--text-caption); font-weight: 500; color: var(--muted); }
    .table-actions { display: flex; align-items: center; gap: 4px; }
    .code-header button:hover, .code-header button:focus-visible, .table-header button:hover, .table-header button:focus-visible, .table-modal-head button:hover, .table-modal-head button:focus-visible { color: var(--content); background: var(--composer-pill-hover-bg); }
    pre:focus-visible, .table-scroll:focus-visible { outline-offset: -2px; }
    .table-scroll { overflow-x: auto; -webkit-overflow-scrolling: touch; }
    table { border-collapse: collapse; table-layout: fixed; width: 100%; font-size: .875rem; line-height: 1.55; font-variant-numeric: tabular-nums; }
    th, td { padding: .7em 1em; border-bottom: 1px solid var(--hairline); text-align: start; vertical-align: top; overflow-wrap: anywhere; }
    th { background: color-mix(in srgb, var(--surface-subtle) 55%, var(--surface)); border-bottom: 1px solid var(--border); color: var(--content); font-size: .8125rem; font-weight: 600; }
    td { background: var(--surface); color: var(--content); }
    tbody tr:nth-child(even) td { background: color-mix(in srgb, var(--surface-subtle) 28%, var(--surface)); }
    tbody tr:hover td { background: color-mix(in srgb, var(--surface-subtle) 62%, var(--surface)); }
    tbody tr:last-child td { border-bottom: 0; }
    .table-modal { width: min(94vw, 1240px); max-height: 88vh; padding: 0; border: 1px solid var(--dialog-border); border-radius: var(--panel-radius); background: var(--dialog-bg); color: var(--content); box-shadow: var(--dialog-shadow); }
    .table-modal[open] { display: flex; flex-direction: column; overflow: hidden; max-height: 88dvh; margin-block-start: 6dvh; }
    .table-modal-head { flex: none; display: flex; align-items: center; justify-content: space-between; gap: 10px; padding: 10px 14px; border-bottom: 1px solid var(--border); background: var(--canvas); font-size: .88em; font-weight: 600; color: var(--muted); }
    .table-modal-body { min-height: 0; overflow: auto; overscroll-behavior: contain; }
    .table-modal-body th { position: sticky; top: 0; z-index: 1; }
    hr { border: 0; border-top: 1px solid var(--border); margin: 1.3em 0; } .copy-notice { margin: 0; }
    @media (pointer: coarse), (max-width: 760px) { .code-header button, .table-header button, .table-modal-head button { width: 44px; min-width: 44px; min-height: 44px; } }
    @media (max-width: 760px) { .markdown { line-height: 1.8; } .markdown :global(p) { margin: 0.75em 0; } .markdown :global(li) { margin-block: 0.3em; } pre { line-height: 1.6; } th, td { padding: 7px 9px; min-width: 64px; font-size: var(--text-detail); } }
</style>
