<script lang="ts">
    import type { Snippet } from 'svelte';
    import { locale, t } from '../lib/i18n';
    import PrototypeIcon from './PrototypeIcon.svelte';

    /** The search box of every list page. */
    let { value = $bindable(''), input = $bindable(), label, placeholder = label, class: name = '', children, ...rest }: {
        value?: string; input?: HTMLInputElement; label: string; placeholder?: string; class?: string;
        /** Stands at the end while nothing is typed. */
        children?: Snippet;
        [attribute: string]: unknown;
    } = $props();
</script>

<div class="search-field">
    <PrototypeIcon name="search" size={15} />
    <input {...rest} type="search" class={name} bind:this={input} bind:value aria-label={label} {placeholder} />
    {#if value}
        <button type="button" class="search-clear" aria-label={t($locale, 'data_sources.hub.clear_search')}
            onclick={() => { value = ''; input?.focus(); }}><PrototypeIcon name="close" size={13} /></button>
    {:else}{@render children?.()}{/if}
</div>

<style>
    .search-field {
        display: flex; flex-direction: row; align-items: center; gap: 8px; flex: 0 1 auto; box-sizing: border-box;
        width: 100%; min-width: 0; min-height: max(var(--search-height, 38px), var(--control-hit-size)); padding: 0 12px;
        border: 1px solid var(--input-border); border-radius: 999px; background: var(--input-bg); color: var(--muted);
    }
    .search-field :global(svg) { flex: none; }
    .search-field input {
        flex: 1; align-self: stretch; width: auto; min-width: 0; min-height: 0; padding: 0; border: 0; border-radius: 0; outline: none;
        background: transparent; box-shadow: none; color: var(--content); font-size: var(--text-detail); text-overflow: ellipsis;
    }
    .search-field input::-webkit-search-cancel-button { display: none; }
    .search-clear {
        display: grid; place-items: center; flex: none; width: var(--control-hit-size); height: var(--control-hit-size); min-height: 0;
        margin-inline-end: -10px; padding: 0; border: 0; border-radius: 50%; background: transparent; box-shadow: none; color: var(--muted);
    }
    .search-clear:hover { color: var(--content); }
    .search-field:focus-within { border-color: var(--info); box-shadow: 0 0 0 3px var(--focus-ring); }
    @media (max-width: 760px) { .search-field input { font-size: 1rem; } }
    @media (forced-colors: active) { .search-field:focus-within { outline: 2px solid Highlight; } }
</style>
