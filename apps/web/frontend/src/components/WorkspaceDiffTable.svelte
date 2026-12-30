<script lang="ts">
    import { onDestroy } from 'svelte';
    import { SvelteSet } from 'svelte/reactivity';
    import type { DiffHunk, DiffLine } from '../lib/changeList';
    import { locale, t } from '../lib/i18n';

    let { hunks, wrap }: { hunks: DiffHunk[]; wrap: boolean } = $props();

    // The bounded patch may still contain over 100,000 short lines. Observe a
    // block of lines at a time, keeping both sides of the viewport ready.
    type Row = DiffLine | string;
    const blockSize = 96;
    const blocks = $derived.by(() => {
        const groups: { rows: Row[]; start: number; height: number }[] = [];
        function append(row: Row) {
            if (groups.length === 0 || groups[groups.length - 1].rows.length === blockSize) {
                groups.push({ rows: [], start: groups.length * blockSize, height: 0 });
            }
            const group = groups[groups.length - 1];
            group.rows.push(row);
            group.height += typeof row === 'string' ? 30 : 20;
        }
        for (const hunk of hunks) {
            append(hunk.header);
            for (const line of hunk.lines) append(line);
        }
        return groups;
    });

    const rowCount = $derived.by(() => {
        const last = blocks.at(-1);
        return last ? last.start + last.rows.length : 0;
    });
    const visible = new SvelteSet<number>([0]);
    const heights = new WeakMap<object, number>();
    const virtual = $derived(blocks.length > 4 && typeof IntersectionObserver !== 'undefined');
    let observer: IntersectionObserver | undefined;

    function observe(node: HTMLElement) {
        if (!virtual) return;
        observer ??= new IntersectionObserver(entries => {
            for (const { target, isIntersecting, boundingClientRect } of entries) {
                const index = Number((target as HTMLElement).dataset.block);
                if (!target.isConnected || !blocks[index]) continue;
                if (isIntersecting) {
                    visible.add(index);
                } else if (visible.delete(index) && boundingClientRect.height > 0) {
                    // Preserve measured heights when soft wrapping expands lines.
                    heights.set(blocks[index], boundingClientRect.height);
                }
            }
        }, { root: node.closest('.diff-scroll-body'), rootMargin: '720px 0px' });
        observer.observe(node);
        return { destroy: () => observer?.unobserve(node) };
    }

    onDestroy(() => observer?.disconnect());
</script>

<div class="diff-code-table" class:wrap-lines={wrap} role="table" aria-rowcount={rowCount}>
    {#each blocks as group, block (group)}
        {@const render = !virtual || visible.has(block)}
        <div role="rowgroup" data-block={block} use:observe style:height={render ? undefined : (heights.get(group) ?? group.height) + 'px'}>
            {#if render}
                {#each group.rows as line, index (index)}
                    {@const row = group.start + index + 1}
                    {#if typeof line === 'string'}
                        <div class="diff-hunk-row" role="row" aria-rowindex={row}>
                            <span class="diff-hunk-gutter" aria-hidden="true">···</span>
                            <span class="diff-hunk-header" role="cell" aria-colspan="3">{line}</span>
                        </div>
                    {:else}
                        <div class="diff-line" data-kind={line.kind} role="row" aria-rowindex={row}>
                            <span role="cell" class="diff-ln diff-ln-old" aria-label={t($locale, 'chatInspector.reviewOldLine')}>{line.oldLine ?? ''}</span>
                            <span role="cell" class="diff-ln diff-ln-new" aria-label={t($locale, 'chatInspector.reviewNewLine')}>{line.newLine ?? ''}</span>
                            <span class="diff-sign" aria-hidden="true">{line.kind === 'add' ? '+' : line.kind === 'delete' ? '-' : ' '}</span>
                            <span role="cell" class="diff-code">{line.content || ' '}</span>
                        </div>
                    {/if}
                {/each}
            {/if}
        </div>
    {/each}
</div>

<style>
    .diff-code-table { direction: ltr; display: flex; flex-direction: column; width: max-content; min-width: 100%; font-family: var(--font-code, monospace); font-size: var(--text-caption); line-height: 1.25rem; }
    .diff-code-table.wrap-lines { width: 100%; }
    .diff-hunk-row {
        display: flex; align-items: center; gap: 10px; padding: 4px 12px;
        background: var(--row-hover); color: var(--muted); font-size: var(--text-caption);
    }
    .diff-hunk-gutter { width: 112px; flex: none; text-align: center; opacity: 0.6; user-select: none; }
    .diff-hunk-header { font-size: var(--text-caption); line-height: 1.25rem; white-space: pre; }
    .wrap-lines .diff-hunk-header { white-space: pre-wrap; overflow-wrap: anywhere; }
    .diff-line { display: flex; align-items: stretch; min-width: 100%; }
    .diff-line[data-kind='add'] { background: color-mix(in srgb, var(--success) 11%, transparent); }
    .diff-line[data-kind='delete'] { background: color-mix(in srgb, var(--danger) 11%, transparent); }
    .diff-line[data-kind='meta'] { background: var(--surface-subtle); color: var(--muted); font-style: italic; }
    .diff-ln {
        width: 56px; flex: none; padding: 0 7px; text-align: end; color: var(--ink-muted, var(--muted));
        font-size: var(--text-micro); font-variant-numeric: tabular-nums; user-select: none; border-inline-end: 1px solid var(--hairline);
    }
    .diff-sign { width: 22px; flex: none; text-align: center; user-select: none; font-weight: 600; color: var(--muted); }
    .diff-line[data-kind='add'] .diff-sign { color: var(--success); }
    .diff-line[data-kind='delete'] .diff-sign { color: var(--danger); }
    .diff-code { flex: 1 1 auto; padding-block: 0; padding-inline: 4px 12px; white-space: pre; color: var(--content); }
    .wrap-lines .diff-code { white-space: pre-wrap; overflow-wrap: anywhere; }

    /* A narrow place has room for one number: where the line is now, or where a removed line was. */
    @container diff (max-width: 520px) {
        .diff-line:not([data-kind='delete']) .diff-ln-old, .diff-line[data-kind='delete'] .diff-ln-new, .diff-hunk-gutter { display: none; }
        .diff-ln { width: 40px; padding: 0 6px; }
        .diff-sign { width: 18px; }
    }
</style>
