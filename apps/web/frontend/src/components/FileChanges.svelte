<script module lang="ts">
    import { writable } from 'svelte/store';
    /** Kept while files are opened one after another. */
    const wrap = writable(false);
</script>

<script lang="ts">
    import { onDestroy, untrack } from 'svelte';
    import { readHunks, type ChangedFile } from '../lib/changeList';
    import { copyTextToClipboard } from '../lib/clipboard';
    import { locale, t } from '../lib/i18n';
    import { pushToast } from '../lib/toast';
    import PrototypeIcon from './PrototypeIcon.svelte';
    import WorkspaceDiffTable from './WorkspaceDiffTable.svelte';

    /** The changes of one file. `counts` belongs to a page whose list does not stand right above. */
    let { file, counts = false }: { file: ChangedFile; counts?: boolean } = $props();
    // A list that was read again without a change must not draw the lines again.
    const patch = $derived(file.patch), hunks = $derived(readHunks(patch));
    let copied = $state(false);
    let timer: ReturnType<typeof setTimeout> | undefined;

    async function copy() {
        const { id } = file;
        const ok = await copyTextToClipboard(patch);
        if (file.id !== id) return;
        if (!ok) return pushToast(t($locale, 'chatPage.copyFailed'), 'error');
        clearTimeout(timer);
        copied = true;
        timer = setTimeout(() => { copied = false; }, 1800);
    }
    $effect(() => { file.id; untrack(() => { copied = false; clearTimeout(timer); }); });
    onDestroy(() => clearTimeout(timer));
</script>

{#if hunks.length}
    <div class="diff-head">
        <code class="diff-path" title={file.path}>{file.from ? `${file.from} → ${file.path}` : file.path}</code>
        {#if counts}<span class="line-counts">{#if file.added}<span class="added">+{file.added}</span>{/if}{#if file.removed}<span class="removed">−{file.removed}</span>{/if}</span>{/if}
        <span class="tools">
            <button type="button" class="diff-tool-btn" aria-pressed={$wrap} aria-label={t($locale, 'chatInspector.reviewWrapLines')} title={t($locale, 'chatInspector.reviewWrapLines')}
                onclick={() => ($wrap = !$wrap)}><PrototypeIcon name="wrap" size={16} /></button>
            <button type="button" class="diff-tool-btn" class:copied aria-label={t($locale, copied ? 'chatInspector.copied' : 'chatInspector.reviewCopyDiff')} title={t($locale, copied ? 'chatInspector.copied' : 'chatInspector.reviewCopyDiff')}
                onclick={() => void copy()}><PrototypeIcon name={copied ? 'check' : 'copy'} size={15} /></button>
        </span>
    </div>
    {#key file.id}
        <!-- svelte-ignore a11y_no_noninteractive_tabindex (Scrollable diff supports keyboard reading.) -->
        <div class="diff-scroll-body" tabindex="0" role="region" aria-label={file.path}><WorkspaceDiffTable {hunks} wrap={$wrap} /></div>
    {/key}
{:else}
    <p class="note">{file.from ? `${file.from} → ${file.path}. ` : ''}{file.note}</p>
{/if}

<style>
    .diff-head { display: flex; align-items: center; gap: 10px; flex: none; min-width: 0; min-height: 40px; padding-block: 3px; padding-inline: 14px 8px; border-bottom: 1px solid var(--row-divider); }
    .diff-path { min-width: 0; overflow: hidden; color: var(--muted); font-size: var(--text-caption); text-overflow: ellipsis; white-space: nowrap; }
    .tools { display: flex; flex: none; margin-inline-start: auto; }
    .diff-tool-btn {
        display: grid; place-items: center; flex: none; width: max(30px, var(--control-hit-size)); min-height: max(30px, var(--control-hit-size)); padding: 0;
        border-color: transparent; border-radius: 8px; background: transparent; box-shadow: none; color: var(--muted);
    }
    .diff-tool-btn[aria-pressed='true'] { background: var(--row-selected); color: var(--content); }
    .diff-tool-btn.copied { color: var(--success); }
    @media (hover: hover) { .diff-tool-btn:hover { background: var(--row-hover); border-color: transparent; color: var(--content); } }
    .diff-scroll-body { flex: 1; min-height: 0; overflow: auto; container: diff / inline-size; }
    .note { margin: 0; padding: 28px 20px; color: var(--muted); font-size: var(--text-detail); line-height: 1.5; text-align: center; overflow-wrap: anywhere; }
</style>
