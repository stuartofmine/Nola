<script lang="ts">
    import { slide } from 'svelte/transition';
    import { SvelteMap } from 'svelte/reactivity';
    import type { ChangeGroup } from '../lib/changeList';
    import { replyMotion } from '../lib/replyMotion';
    import FileChanges from './FileChanges.svelte';
    import PrototypeIcon from './PrototypeIcon.svelte';

    /** Changed files as rows. With `onselect` a row is chosen and shown elsewhere. Without it the changes open below the row. */
    let { groups, selected, onselect }: { groups: ChangeGroup[]; selected?: string; onselect?: (id: string) => void } = $props();
    const opened = new SvelteMap<string, boolean>();
    // A few files are read at once. A long list stays an overview.
    const few = $derived(groups.reduce((count, group) => count + group.files.length, 0) <= 3);
</script>

<div class="changed-files" class:choosing={!!onselect}>
    {#each groups as group (group.id)}
        <section>
            {#if group.label}<h3>{group.label}<span>{group.files.length}</span></h3>{/if}
            <ul>
                {#each group.files as file (file.id)}
                    {@const open = !onselect && (opened.get(file.id) ?? few)}
                    {@const chosen = !!onselect && selected === file.id}
                    <li>
                        <button type="button" class="file-row" class:chosen aria-current={chosen ? 'true' : undefined} aria-expanded={onselect ? undefined : open}
                            onclick={() => onselect ? onselect(file.id) : opened.set(file.id, !open)}>
                            <span class="mark" data-tone={file.tone} title={file.state}>{file.mark}</span>
                            <span class="names">
                                <span class="file-row-name" title={file.path}>{file.name}</span>
                                {#if file.folder}<span class="folder" title={file.folder}><bdi dir="ltr">{file.folder}</bdi></span>{/if}
                            </span>
                            <span class="line-counts">{#if file.added}<span class="added">+{file.added}</span>{/if}{#if file.removed}<span class="removed">−{file.removed}</span>{/if}</span>
                            {#if !onselect}<span class="chevron"><PrototypeIcon name="chevron-down" size={13} /></span>{/if}
                        </button>
                        {#if open}<div class="changes" transition:slide={{ duration: replyMotion.handoffMs }}><FileChanges {file} /></div>{/if}
                    </li>
                {/each}
            </ul>
        </section>
    {/each}
</div>

<style>
    .changed-files { min-width: 0; }
    ul { margin: 0; padding: 0; list-style: none; }
    h3 { display: flex; justify-content: space-between; margin: 0; padding: 10px 14px 4px; color: var(--muted); font-size: var(--text-caption); font-weight: 500; font-variant-numeric: tabular-nums; }
    .file-row {
        display: flex; align-items: center; gap: 9px; width: 100%; min-width: 0; min-height: 40px; padding: 5px 14px;
        border-color: transparent; border-radius: 0; background: transparent; box-shadow: none; text-align: start;
    }
    li + li { border-top: 1px solid var(--row-divider); }
    @media (hover: hover) { .file-row:hover { background: var(--row-hover); border-color: transparent; } }
    .names { display: grid; flex: 1; min-width: 0; }
    .file-row-name, .folder { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .file-row-name { color: var(--content); font-size: var(--text-detail); font-weight: 500; }
    /* The end of a path says more, so the start is cut. */
    .folder { direction: rtl; color: var(--muted); font-size: var(--text-micro); text-align: left; }
    .mark {
        --tone: var(--muted);
        display: grid; place-items: center; flex: none; width: 20px; height: 20px; border-radius: 6px;
        background: color-mix(in srgb, var(--tone) 13%, transparent); color: var(--tone); font-size: var(--text-micro); font-weight: 650; line-height: 1;
    }
    .mark[data-tone='modified'] { --tone: var(--warning); }
    .mark[data-tone='added'] { --tone: var(--success); }
    .mark:is([data-tone='deleted'], [data-tone='conflicted']) { --tone: var(--danger); }
    .mark[data-tone='renamed'] { --tone: var(--info); }
    .chevron { display: grid; flex: none; color: var(--muted); transition: rotate var(--motion-base) var(--motion-disclosure); }
    [aria-expanded='true'] > .chevron { rotate: 180deg; }
    .changes { display: flex; flex-direction: column; max-height: min(60dvh, 480px); border-top: 1px solid var(--row-divider); background: var(--canvas); }
    @media (max-width: 760px) {
        .file-row { min-height: 50px; padding: 6px 16px; }
        h3 { padding-inline: 16px; }
        .file-row-name { font-size: var(--text-panel); }
        .folder { font-size: var(--text-caption); }
    }

    /* Beside the changes: rounded rows with one of them chosen. */
    .choosing h3 { padding: 8px 8px 4px; }
    .choosing .file-row { min-height: 36px; padding: 5px 8px; border-radius: 9px; }
    .choosing .file-row.chosen { background: var(--row-selected); }
    .choosing li + li { border-top: 0; }
</style>
