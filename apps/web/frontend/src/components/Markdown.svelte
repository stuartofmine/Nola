<script module lang="ts">
    import { MediaQuery } from 'svelte/reactivity';
    const reducedMotionQuery = new MediaQuery('(prefers-reduced-motion: reduce)');
</script>

<script lang="ts">
    import { genericLinkLabels } from '../lib/corePresentationPolicy';
    import { untrack, setContext, tick, onDestroy } from 'svelte';
    import { STREAMING_TEXT_SELECTION, captureTextSelection } from '../lib/streamingText';
    import StreamingText from './StreamingText.svelte';
    import MermaidDiagram from './MermaidDiagram.svelte';
    import SvgDiagram from './SvgDiagram.svelte';
    import { StreamingMarkdownCache, highlightCode, inlineText, isInlineReferenceLink, renderMathExpression, serializeTableToMarkdown } from '../lib/markdown';
    import type { InlineNode, MarkdownBlock } from '../lib/markdown';
    import { locale, t } from '../lib/i18n';
    import { copyTextToClipboard } from '../lib/clipboard';
    import { pushToast } from '../lib/toast';
    let { source, streaming = false, initialText = '', prose = false }: { source: string; prose?: boolean; streaming?: boolean; initialText?: string } = $props();
    function proseScript(nodes: readonly InlineNode[]): 'ja' | 'ko' | undefined {
        if (!prose) return;
        for (const node of nodes) {
            if (node.kind === 'text') {
                const match = /[\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}]/u.exec(node.text);
                if (match) return /\p{Script=Hangul}/u.test(match[0]) ? 'ko' : 'ja';
            } else if ('children' in node) {
                const script = proseScript(node.children);
                if (script) return script;
            }
        }
    }

    let wrapOverrides = $state<Record<string, boolean>>({});
    let container: HTMLDivElement;
    let selectionQueued = false;
    function preserveSelection() {
        if (selectionQueued || !container) return;
        const selection = container.ownerDocument.getSelection();
        if (!selection || selection.isCollapsed) return;
        const restore = captureTextSelection(container);
        if (!restore) return;
        selectionQueued = true;
        void tick().then(() => { selectionQueued = false; restore(); });
    }
    setContext(STREAMING_TEXT_SELECTION, preserveSelection);
    let wasStreaming = untrack(() => streaming);
    $effect.pre(() => {
        source;
        if (streaming || wasStreaming) preserveSelection();
        wasStreaming = streaming;
    });
    const cache = new StreamingMarkdownCache();
    const initialSnapshot = untrack(() => (streaming && initialText ? cache.update(initialText, true) : null));
    let previousStableLen = initialSnapshot ? initialSnapshot.stableTextLength : 0;
    let previousTail = initialSnapshot ? initialSnapshot.tailText : '';
    let previousPrefixResets = cache.prefixResets;
    let visiblePrefix = $state(previousStableLen + previousTail.length);
    let prevStreaming = untrack(() => streaming);
    let lastNonStreamingSource = untrack(() => source);
    let settling = $state(false);
    let settleTimer: ReturnType<typeof setTimeout> | undefined;
    const snapshot = $derived(cache.update(source, streaming));
    $effect.pre(() => {
        const currentSource = source;
        if (streaming) {
            clearTimeout(settleTimer);
            settleTimer = undefined;
            settling = false;
            prevStreaming = true;
            lastNonStreamingSource = currentSource;
            const nextStableLen = snapshot.stableTextLength;
            const nextTail = snapshot.tailText;
            const nextTotalLen = nextStableLen + nextTail.length;
            const prevTotalLen = previousStableLen + previousTail.length;
            const resets = cache.prefixResets;
            if (resets === previousPrefixResets) {
                if (nextStableLen === previousStableLen && nextTail.startsWith(previousTail)) {
                    visiblePrefix = prevTotalLen;
                } else if (nextStableLen > previousStableLen) {
                    visiblePrefix = Math.min(prevTotalLen, nextTotalLen);
                } else {
                    visiblePrefix = nextTotalLen;
                }
            } else {
                visiblePrefix = nextTotalLen;
            }
            previousStableLen = nextStableLen;
            previousTail = nextTail;
            previousPrefixResets = resets;
            return;
        }
        if (prevStreaming) {
            prevStreaming = false;
            lastNonStreamingSource = currentSource;
            if (!reducedMotionQuery.current && previousStableLen + previousTail.length > 0) {
                settling = true;
                clearTimeout(settleTimer);
                settleTimer = setTimeout(() => {
                    settleTimer = undefined;
                    settling = false;
                    previousStableLen = 0;
                    previousTail = '';
                    previousPrefixResets = cache.prefixResets;
                    visiblePrefix = 0;
                }, 160);
                return;
            }
        }
        if (settling && currentSource !== lastNonStreamingSource) {
            clearTimeout(settleTimer);
            settleTimer = undefined;
            settling = false;
        }
        lastNonStreamingSource = currentSource;
        if (!settling) {
            previousStableLen = 0;
            previousTail = '';
            previousPrefixResets = cache.prefixResets;
            visiblePrefix = 0;
        }
    });
    function prefix(node: object, length: number) {
        return Math.max(0, Math.min(length, visiblePrefix - snapshot.offsetOf(node)));
    }
    let copyNotice = $state('');
    let copiedBlockKey = $state<string | null>(null);
    let copyGeneration = 0;
    let copyTimer: ReturnType<typeof setTimeout> | undefined;
    $effect.pre(() => {
        source;
        if (untrack(() => streaming)) return;
        copyGeneration++; clearTimeout(copyTimer); copyNotice = ''; copiedBlockKey = null;
    });
    onDestroy(() => { copyGeneration++; clearTimeout(copyTimer); clearTimeout(settleTimer); });
    function blockKey(node: MarkdownBlock, scope: string, index: number): string {
        return snapshot.blockIdOf(node) ?? `${scope}:${index}`;
    }
    function codeBlockKey(node: MarkdownBlock, scope: string, index: number): string {
        return `${blockKey(node, scope, index)}:code`;
    }
    type TableBlock = Extract<MarkdownBlock, { kind: 'table' }>;
    let expandedTable = $state<TableBlock | null>(null);
    let expandedTableKey = $state<string>('');
    let tableDialog = $state<HTMLDialogElement>();
    function openTableModal(node: TableBlock, key: string) {
        expandedTable = node;
        expandedTableKey = key;
        void tick().then(() => {
            if (tableDialog && !tableDialog.open) tableDialog.showModal();
        });
    }
    function closeTableModal() {
        tableDialog?.close();
        expandedTable = null;
        expandedTableKey = '';
    }
    async function copy(text: string, blockKey: string) {
        const generation = ++copyGeneration;
        clearTimeout(copyTimer); copyNotice = ''; copiedBlockKey = null;
        const current = () => generation === copyGeneration;
        const ok = await copyTextToClipboard(text);
        if (!current()) return;
        if (ok) {
            copiedBlockKey = blockKey;
            copyNotice = 'shell.markdown.copied';
            copyTimer = setTimeout(() => { if (current()) { copyNotice = ''; copiedBlockKey = null; } }, 1800);
        } else {
            copyNotice = 'shell.markdown.copy_failed';
            copiedBlockKey = null;
            pushToast(t($locale, 'shell.markdown.copy_failed'), 'error');
        }
    }
</script>

{#snippet inlines(nodes: InlineNode[], live: boolean)}
    {#each nodes as node}
        {#if node.kind === 'text'}{#if live}<StreamingText text={node.text} streaming={streaming} visiblePrefix={prefix(node, node.text.length)} />{:else}{node.text}{/if}
        {:else if node.kind === 'code'}<code>{#if live}<StreamingText text={node.text} streaming={streaming} visiblePrefix={prefix(node, node.text.length)} />{:else}{node.text}{/if}</code>
        {:else if node.kind === 'math'}<span class="math-inline">{@html renderMathExpression(node.text)}</span>
        {:else if node.kind === 'strong'}<strong>{@render inlines(node.children, live)}</strong>
        {:else if node.kind === 'em'}<em>{@render inlines(node.children, live)}</em>
        {:else if node.kind === 'del'}<del>{@render inlines(node.children, live)}</del>
        {:else if node.kind === 'br'}<br />
        {:else if node.kind === 'link'}
            {#if node.href}
                {@const label = inlineText(node.children).trim().toLowerCase()}
                {@const host = genericLinkLabels.includes(label) ? new URL(node.href).host : ''}
                <a class:inline-reference={!host && isInlineReferenceLink(node.href, node.children)} href={node.href} title={node.title ? `${node.href} · ${node.title}` : node.href} target="_blank" rel="noopener noreferrer">{@render inlines(node.children, live)}{#if host} (<bdi>{host}</bdi>){/if}</a>
            {:else}{@render inlines(node.children, live)}{/if}
        {:else if node.kind === 'image'}
            {#if node.href}<a class="markdown-image-link" href={node.href} target="_blank" rel="noopener noreferrer" aria-label={t($locale, 'shell.markdown.image', { label: node.text || t($locale, 'shell.markdown.view_image') })}><img class="markdown-image" src={node.href} alt={node.text || t($locale, 'shell.markdown.view_image')} loading="lazy" /></a>
            {:else}{node.text}{/if}
        {/if}
    {/each}
{/snippet}

{#snippet renderBlocks(nodes: readonly MarkdownBlock[], live: boolean, scope: string, stableCount = 0)}
    {#each nodes as node, blockIndex (blockKey(node, scope, blockIndex))}
        {@const bKey = blockKey(node, scope, blockIndex)}
        {@const isTail = blockIndex >= stableCount}
        {@const blockLive = live && streaming && isTail}
        {@const inlineLive = (live || settling) && isTail}
        {#if node.kind === 'paragraph'}<p data-script={proseScript(node.children)}>{@render inlines(node.children, inlineLive)}</p>
        {:else if node.kind === 'heading'}<svelte:element this={`h${Math.min(6, Math.max(1, node.depth))}`} data-script={proseScript(node.children)}>{@render inlines(node.children, inlineLive)}</svelte:element>
        {:else if node.kind === 'hr'}<hr />
        {:else if node.kind === 'quote'}<blockquote>{@render renderBlocks(node.children, inlineLive, `${bKey}.q`, inlineLive ? 0 : node.children.length)}</blockquote>
        {:else if node.kind === 'code'}
            {#if node.language?.toLowerCase() === 'mermaid' && !blockLive}
                <MermaidDiagram source={node.text} />
            {:else if node.language?.toLowerCase() === 'svg' && !blockLive}
                <SvgDiagram source={node.text} />
            {:else}
            {@const key = codeBlockKey(node, scope, blockIndex)}
            {@const wrapped = wrapOverrides[key] ?? false}
            <div class="code-block">
                <div class="code-header">
                    <span>{node.language || t($locale, 'shell.markdown.code')}</span>
                    <button type="button" aria-pressed={wrapped} aria-label={t($locale, 'chatInspector.reviewWrapLines')}
                        title={t($locale, 'chatInspector.reviewWrapLines')} onclick={() => wrapOverrides[key] = !wrapped}>
                        <svg aria-hidden="true" width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
                            <path d="M3 5h18M3 11h14a3.5 3.5 0 0 1 0 7h-5m3-3-3 3 3 3M3 18h4" />
                        </svg>
                    </button>
                    <button type="button" class="code-copy-btn" onclick={() => copy(node.text, key)}>
                        {#if copiedBlockKey === key}
                            <svg aria-hidden="true" width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round">
                                <path d="M20 6 9 17l-5-5" />
                            </svg>
                        {:else}
                            <svg aria-hidden="true" width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                                <rect x="9" y="9" width="13" height="13" rx="2" />
                                <path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" />
                            </svg>
                        {/if}
                        <span>{t($locale, copiedBlockKey === key ? 'shell.markdown.copied' : 'shell.markdown.copy')}</span>
                    </button>
                </div>
                <!-- svelte-ignore a11y_no_noninteractive_tabindex (Keyboard users need to focus this overflow region to scroll code.) -->
                <pre class:wrapped tabindex="0" role="region" aria-label={t($locale, 'shell.markdown.code')}><code>{#if blockLive}<StreamingText text={node.text} streaming={true} visiblePrefix={prefix(node, node.text.length)} />{:else}{@html highlightCode(node.text, node.language)}{/if}</code></pre>
            </div>
            {/if}
        {:else if node.kind === 'math'}
            <div class="math-block" role="math" aria-label={node.text}>{@html renderMathExpression(node.text)}</div>
        {:else if node.kind === 'list'}
            <svelte:element this={node.ordered ? 'ol' : 'ul'} start={node.ordered ? node.start : undefined}>
                {#each node.items as item, itemIndex}<li class:task={item.checked !== undefined}>
                    {#if item.checked !== undefined}<input type="checkbox" checked={item.checked} disabled aria-label={t($locale, item.checked ? 'shell.markdown.completed' : 'shell.markdown.incomplete')} />{/if}
                    <div>{@render renderBlocks(item.children, inlineLive, `${bKey}.l${itemIndex}`, inlineLive ? 0 : item.children.length)}</div>
                </li>{/each}
            </svelte:element>
        {:else if node.kind === 'table'}
            {@const tKey = `${bKey}:table`}
            <div class="table-card">
                <div class="table-header">
                    <span>{t($locale, 'shell.markdown.table_label')}</span>
                    <div class="table-actions">
                        <button type="button" onclick={() => copy(serializeTableToMarkdown(node.header, node.rows, node.align), tKey)}>{t($locale, copiedBlockKey === tKey ? 'shell.markdown.copied' : 'shell.markdown.copy')}</button>
                        <button type="button" onclick={() => openTableModal(node, tKey)} aria-label={t($locale, 'shell.markdown.expand')} title={t($locale, 'shell.markdown.expand')}>⤢</button>
                    </div>
                </div>
                <!-- svelte-ignore a11y_no_noninteractive_tabindex (Keyboard users need to focus this overflow region to scroll wide tables.) -->
                <div class="table-scroll" tabindex="0" role="region" aria-label={t($locale, 'shell.markdown.table')}><table>
                    <thead><tr>{#each node.header as cell, index}<th scope="col" style:text-align={node.align[index] ?? 'left'}>{@render inlines(cell, inlineLive)}</th>{/each}</tr></thead>
                    <tbody>{#each node.rows as row}<tr>{#each row as cell, index}<td style:text-align={node.align[index] ?? 'left'}>{@render inlines(cell, inlineLive)}</td>{/each}</tr>{/each}</tbody>
                </table></div>
            </div>
        {/if}
    {/each}
{/snippet}

<div class="markdown" class:prose bind:this={container}>{@render renderBlocks(snapshot.blocks, streaming, 'b', snapshot.stableBlocks.length)}{#if copyNotice}<p class="copy-notice" role="status">{t($locale, copyNotice)}</p>{/if}</div>
{#if expandedTable}
    <dialog bind:this={tableDialog} class="table-modal" onclose={closeTableModal} onclick={e => { if (e.target === tableDialog) closeTableModal(); }}>
        <div class="table-modal-head">
            <span>{t($locale, 'shell.markdown.table_label')}</span>
            <div class="table-actions">
                <button type="button" onclick={() => expandedTable && copy(serializeTableToMarkdown(expandedTable.header, expandedTable.rows, expandedTable.align), expandedTableKey)}>{t($locale, copiedBlockKey === expandedTableKey ? 'shell.markdown.copied' : 'shell.markdown.copy')}</button>
                <button type="button" onclick={closeTableModal}>{t($locale, 'a2ui.close')}</button>
            </div>
        </div>
        <div class="table-modal-body">
            <table>
                <thead><tr>{#each expandedTable.header as cell, index}<th scope="col" style:text-align={expandedTable.align[index] ?? 'left'}>{@render inlines(cell, false)}</th>{/each}</tr></thead>
                <tbody>{#each expandedTable.rows as row}<tr>{#each row as cell, index}<td style:text-align={expandedTable.align[index] ?? 'left'}>{@render inlines(cell, false)}</td>{/each}</tr>{/each}</tbody>
            </table>
        </div>
    </dialog>
{/if}

<style>
    .markdown { min-width: 0; line-height: 1.625; overflow-wrap: anywhere; }
    .markdown.prose {
        --paper-font: var(--font-reading, var(--font-sans-default, inherit));
    }
    :global(:root[data-reading-font='serif']) .markdown.prose {
        --paper-font: "Times New Roman", "Liberation Serif", Times, "Songti SC", SimSun, "Noto Serif CJK SC", serif;
    }
    :global(:root[data-reading-font='serif']) .markdown.prose:lang(zh-Hant),
    :global(:root[data-reading-font='serif']) .markdown.prose:lang(zh-TW) {
        --paper-font: "Times New Roman", "Liberation Serif", Times, "Songti TC", PMingLiU, "Noto Serif CJK TC", serif;
    }
    :global(:root[data-reading-font='serif']) .markdown.prose:lang(ja),
    :global(:root[data-reading-font='serif']) .markdown.prose :global([data-script="ja"]) {
        --paper-font: "Times New Roman", "Liberation Serif", Times, "Hiragino Mincho ProN", "Yu Mincho", "Noto Serif CJK JP", "Noto Serif JP", serif;
    }
    :global(:root[data-reading-font='serif']) .markdown.prose:lang(ko),
    :global(:root[data-reading-font='serif']) .markdown.prose :global([data-script="ko"]) {
        --paper-font: "Times New Roman", "Liberation Serif", Times, "Nanum Myeongjo", "AppleMyungjo", Batang, "Noto Serif CJK KR", "Noto Serif KR", serif;
    }
    :global(:root[data-reading-font='mono']) .markdown.prose {
        --paper-font: var(--font-mono, ui-monospace, SFMono-Regular, Menlo, monospace);
    }
    .markdown.prose :global(:is(p, h1, h2, h3, h4, h5, h6)), .markdown.prose :global(li::marker) {
        font-family: var(--paper-font);
    }
    .markdown.prose :global(p:not(.copy-notice)) { font-size: 0.96875rem; line-height: 1.65; }
    .markdown > :global(:first-child) { margin-top: 0; }
    .markdown > :global(:last-child) { margin-bottom: 0; }
    .markdown :global(p) { margin: 14px 0; }
    .markdown :global(h1), .markdown :global(h2), .markdown :global(h3), .markdown :global(h4), .markdown :global(h5), .markdown :global(h6) { font-weight: 650; line-height: 1.35; margin: 1.2em 0 .5em; }
    .markdown :global(h1) { font-size: 1.5em; } .markdown :global(h2) { font-size: 1.3em; } .markdown :global(h3) { font-size: 1.15em; }
    .markdown :global(a) { color: var(--accent); text-decoration: underline; text-decoration-color: color-mix(in srgb, var(--accent) 38%, transparent); text-underline-offset: 2px; }
    .markdown :global(a:hover), .markdown :global(a:focus-visible) { text-decoration-color: var(--accent); }
    .markdown :global(a.markdown-image-link) { display: inline-block; max-width: 100%; text-decoration: none; }
    .markdown :global(img.markdown-image) { display: block; max-width: 100%; max-height: 480px; width: auto; height: auto; border-radius: 10px; border: 1px solid var(--border); margin: 6px 0; object-fit: contain; }
    .markdown :global(ul), .markdown :global(ol) { padding-inline-start: 1.65em; margin: .65em 0; }
    .markdown :global(li) { margin: .3em 0; padding-inline-start: .15em; }
    .markdown :global(li > div > p:first-child) { margin-top: 0; } .markdown :global(li > div > p:last-child) { margin-bottom: 0; }
    li.task { list-style: none; display: flex; align-items: baseline; gap: .55em; } .task input { width: auto; margin: 0; }
    blockquote {
        position: relative;
        margin: 14px 0;
        padding: 10px 14px 10px 17px;
        border-radius: 8px;
        border: none;
        background: color-mix(in srgb, var(--content) 3%, transparent);
        color: var(--muted);
    }
    blockquote::before {
        content: '';
        position: absolute;
        left: 4px;
        top: 6px;
        bottom: 6px;
        width: 3px;
        border-radius: 999px;
        background: color-mix(in srgb, var(--info) 78%, transparent);
    }
    blockquote > :global(:first-child) { margin-top: 0; }
    blockquote > :global(:last-child) { margin-bottom: 0; }
    .markdown :global(code) { font-family: var(--font-code); font-size: .9em; background: color-mix(in srgb, var(--content) 6%, transparent); border: none; border-radius: 5px; padding: .12em .38em; }
    .code-block { margin: 1em 0; border: 1px solid color-mix(in srgb, var(--content) 10%, transparent); border-radius: 10px; background: color-mix(in srgb, var(--content) 3.5%, transparent); overflow: hidden; contain: layout style paint; }
    .code-header { display: flex; justify-content: space-between; align-items: center; gap: 6px; min-height: 36px; padding: 4px 12px; background: color-mix(in srgb, var(--content) 4%, transparent); border-bottom: 1px solid color-mix(in srgb, var(--content) 8%, transparent); font-size: .85em; color: var(--muted); }
    .code-header > span {
        margin-inline-end: auto;
        max-width: 60%;
        overflow: hidden;
        white-space: nowrap;
        text-overflow: ellipsis;
        font-size: 10.5px;
        font-weight: 600;
        line-height: 1.2;
        text-transform: uppercase;
        letter-spacing: 0.05em;
        padding: 2.5px 7px;
        border-radius: 999px;
        background: color-mix(in srgb, var(--content) 6%, transparent);
        color: var(--muted);
    }
    .code-header button { display: grid; place-items: center; background: transparent; border-color: transparent; box-shadow: none; color: var(--muted); padding: 3px 8px; min-width: 44px; }
    .code-header button.code-copy-btn { display: inline-flex; align-items: center; gap: 4px; font-size: 11px; font-weight: 600; }
    .code-header button[aria-pressed="true"] { color: var(--content); background: var(--composer-pill-hover-bg); }
    .code-header button, .table-header button, .table-modal-head button { min-height: max(32px, var(--control-hit-size, 32px)); }
    pre { margin: 0; padding: 12px; overflow-x: auto; overflow-y: auto; max-height: 480px; white-space: pre; word-break: normal; overflow-wrap: normal; line-height: 1.5; tab-size: 4; background: transparent; }
    .markdown pre code { padding: 0; background: none; border: 0; border-radius: 0; white-space: pre; word-break: normal; overflow-wrap: normal; }
    .markdown pre.wrapped, .markdown pre.wrapped code { white-space: pre-wrap; overflow-wrap: break-word; word-break: normal; }
    .markdown {
        --tok-kw: #9B2393;
        --tok-str: #C41A16;
        --tok-num: #1C00CF;
        --tok-cmt: #248A3D;
        --tok-type: #3F6E74;
        --tok-attr: #643820;
        --tok-tag: #9B2393;
        --tok-meta: #643820;
        --tok-key: #5856D6;
        --tok-var: #326D74;
        --tok-add: var(--success);
        --tok-del: var(--danger);
        --tok-hunk: var(--info);
    }
    @media (prefers-color-scheme: dark) {
        :global(:root:not([data-appearance="light"])) .code-block {
            background: color-mix(in srgb, var(--content) 6%, transparent);
        }
        :global(:root:not([data-appearance="light"])) .markdown {
            --tok-kw: #BF5AF2;
            --tok-str: #FF6961;
            --tok-num: #409CFF;
            --tok-cmt: #30D158;
            --tok-type: #5DD8FF;
            --tok-attr: #D0A8FF;
            --tok-tag: #BF5AF2;
            --tok-meta: #FD8F3F;
            --tok-key: #9EF1DD;
            --tok-var: #67B7A4;
        }
    }
    :global(:root[data-appearance="dark"]) .code-block {
        background: color-mix(in srgb, var(--content) 6%, transparent);
    }
    :global(:root[data-appearance="dark"]) .markdown {
        --tok-kw: #BF5AF2;
        --tok-str: #FF6961;
        --tok-num: #409CFF;
        --tok-cmt: #30D158;
        --tok-type: #5DD8FF;
        --tok-attr: #D0A8FF;
        --tok-tag: #BF5AF2;
        --tok-meta: #FD8F3F;
        --tok-key: #9EF1DD;
        --tok-var: #67B7A4;
    }
    .markdown :global(.tok-kw) { color: var(--tok-kw); }
    .markdown :global(.tok-str) { color: var(--tok-str); }
    .markdown :global(.tok-num) { color: var(--tok-num); }
    .markdown :global(.tok-cmt) { color: var(--tok-cmt); font-style: italic; }
    .markdown :global(.tok-type) { color: var(--tok-type); }
    .markdown :global(.tok-attr) { color: var(--tok-attr); }
    .markdown :global(.tok-tag) { color: var(--tok-tag); }
    .markdown :global(.tok-meta) { color: var(--tok-meta); }
    .markdown :global(.tok-key) { color: var(--tok-key); }
    .markdown :global(.tok-var) { color: var(--tok-var); }
    .markdown :global(.tok-add) { display: inline-block; min-width: 100%; background: color-mix(in srgb, var(--tok-add) 11%, transparent); color: var(--tok-add); }
    .markdown :global(.tok-del) { display: inline-block; min-width: 100%; background: color-mix(in srgb, var(--tok-del) 11%, transparent); color: var(--tok-del); }
    .markdown :global(.tok-hunk) { display: inline-block; min-width: 100%; background: color-mix(in srgb, var(--tok-hunk) 12%, transparent); color: var(--tok-hunk); font-weight: 600; }
    .markdown :global(.math-inline) {
        display: inline-block;
        max-width: 100%;
        overflow-x: auto;
        vertical-align: middle;
        font-family: 'Cambria Math', 'STIX Two Math', 'Latin Modern Math', Georgia, 'Times New Roman', serif;
        font-size: 1.03em;
        padding: 0 .14em;
        color: var(--content);
        white-space: nowrap;
    }
    .markdown :global(.math-block) {
        margin: 1em 0;
        padding: 12px 16px;
        border: 1px solid var(--border);
        border-radius: 10px;
        background: var(--canvas);
        color: var(--content);
        font-family: 'Cambria Math', 'STIX Two Math', 'Latin Modern Math', Georgia, 'Times New Roman', serif;
        font-size: 1.12em;
        line-height: 1.7;
        text-align: center;
        overflow-x: auto;
    }
    .markdown :global(.math-inline sup),
    .markdown :global(.math-block sup),
    .markdown :global(.math-inline sub),
    .markdown :global(.math-block sub) {
        font-size: .74em;
        line-height: 0;
    }
    .markdown :global(.math-frac) {
        display: inline-flex;
        flex-direction: column;
        align-items: center;
        vertical-align: middle;
        margin: 0 .18em;
        font-size: .92em;
        line-height: 1.25;
        text-align: center;
    }
    .markdown :global(.math-frac-num) {
        display: block;
        padding: 0 .24em .1em;
        border-bottom: 1px solid currentColor;
        width: 100%;
    }
    .markdown :global(.math-frac-den) {
        display: block;
        padding: .1em .24em 0;
        width: 100%;
    }
    .markdown :global(.math-sqrt) {
        display: inline-flex;
        align-items: baseline;
    }
    .markdown :global(.math-sqrt-sign) {
        font-size: 1.08em;
        margin-right: .04em;
    }
    .markdown :global(.math-sqrt-body) {
        border-top: 1px solid currentColor;
        padding: .05em .18em 0;
    }
    .markdown :global(.math-root) {
        font-size: .68em;
        margin-right: -.15em;
    }
    .markdown :global(.math-text),
    .markdown :global(.math-op) {
        font-family: inherit;
        font-style: normal;
    }
    .markdown :global(.math-bf) { font-weight: 700; }
    .markdown :global(.math-it) { font-style: italic; }
    .markdown :global(.math-bb) { font-weight: 600; letter-spacing: .04em; }
    .markdown :global(.math-cal) { font-style: italic; font-family: Georgia, serif; }
    .markdown :global(a.inline-reference) {
        display: inline-flex;
        align-items: center;
        min-height: 26px;
        padding: 2px 8px;
        margin: 0 2px;
        border-radius: 999px;
        background: color-mix(in srgb, var(--muted) 12%, transparent);
        color: var(--muted);
        font-size: .84rem;
        font-weight: 400;
        line-height: 1.3;
        text-decoration: none;
        vertical-align: baseline;
        cursor: pointer;
        transition: background-color 140ms ease, color 140ms ease;
    }
    .markdown :global(a.inline-reference:hover), .markdown :global(a.inline-reference:focus-visible) {
        background: color-mix(in srgb, var(--muted) 22%, transparent);
        color: var(--content);
        text-decoration: none;
    }
    .markdown :global(a.inline-reference strong) { font-weight: 400; }
    .table-card {
        margin: 1.1em 0;
        border: 1px solid var(--hairline);
        border-radius: 14px;
        overflow: hidden;
        contain: layout style paint;
        background: var(--surface);
        box-shadow: 0 1px 2px rgba(0, 0, 0, 0.03);
    }
    .table-header {
        display: flex;
        justify-content: space-between;
        align-items: center;
        gap: 10px;
        min-height: 34px;
        padding: 4px 10px 4px 14px;
        background: transparent;
        border-bottom: 1px solid var(--hairline);
        font-size: 12px;
        font-weight: 500;
        color: var(--muted);
    }
    .table-actions { display: flex; align-items: center; gap: 4px; }
    .table-header button, .table-modal-head button {
        padding: 3px 10px;
        box-shadow: none;
        border-radius: 999px;
        border: 1px solid transparent;
        background: transparent;
        color: var(--muted);
        font-size: 12px;
        font-weight: 500;
        cursor: pointer;
        transition: background-color 140ms ease, color 140ms ease;
    }
    .code-header button:hover, .table-header button:hover, .table-modal-head button:hover {
        color: var(--content);
    }
    .table-scroll { overflow-x: auto; -webkit-overflow-scrolling: touch; }
    table {
        border-collapse: collapse;
        min-width: 100%;
        font-size: 13.5px;
        line-height: 1.55;
        font-variant-numeric: tabular-nums;
    }
    th, td {
        padding: 10px 14px;
        border-bottom: 1px solid var(--hairline);
        min-width: 64px;
        max-width: 380px;
        text-align: left;
        vertical-align: top;
        overflow-wrap: break-word;
    }
    th {
        padding: 9px 14px;
        background: color-mix(in srgb, var(--surface-subtle) 55%, var(--surface));
        border-bottom: 1px solid var(--border);
        color: var(--muted);
        font-size: 12.5px;
        font-weight: 600;
        letter-spacing: 0.01em;
        white-space: nowrap;
    }
    td { background: var(--surface); color: var(--content); }
    tbody tr:nth-child(even) td { background: color-mix(in srgb, var(--surface-subtle) 28%, var(--surface)); }
    tbody tr:hover td { background: color-mix(in srgb, var(--surface-subtle) 62%, var(--surface)); }
    tbody tr:last-child td { border-bottom: 0; }
    .table-modal { width: min(94vw, 1240px); max-height: 88vh; padding: 0; border: 1px solid var(--border); border-radius: 16px; background: var(--surface); color: var(--content); box-shadow: 0 24px 64px rgba(0,0,0,.32); }
    .table-modal::backdrop { background: rgba(0,0,0,.45); backdrop-filter: blur(4px); }
    .table-modal-head { display: flex; align-items: center; justify-content: space-between; gap: 10px; padding: 10px 14px; border-bottom: 1px solid var(--border); background: var(--canvas); font-size: .88em; font-weight: 600; color: var(--muted); }
    .table-modal-body { overflow: auto; max-height: calc(88vh - 52px); }
    .table-modal-body th, .table-modal-body td { max-width: 520px; }
    hr { border: 0; border-top: 1px solid var(--border); margin: 1.3em 0; }
    .copy-notice { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; margin: 0; }
    @media (pointer: coarse) { .code-header button, .table-header button, .table-modal-head button { min-height: 44px; } }
    @media (max-width: 760px) {
        .markdown { line-height: 1.8; }
        .markdown :global(p) { margin: 0.75em 0; }
        .markdown :global(li) { margin-block: 0.3em; }
        pre { line-height: 1.6; }
        th, td { padding: 7px 9px; min-width: 64px; font-size: 13px; }
    }
</style>
