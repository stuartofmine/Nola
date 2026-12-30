<script lang="ts">
    import type { Snippet } from 'svelte';
    import { anchoredPopover } from '../lib/anchoredPopover';
    import { dismissibleDisclosure } from '../lib/dismissibleDisclosure';
    import type { IconName } from '../lib/workspaceDestinations';
    import PrototypeIcon from './PrototypeIcon.svelte';

    /** The "…" button of a row or a page with its menu. Choosing an item closes the menu. */
    let { label, children, icon = 'more', raised = false, width = 216 }: {
        label: string; children: Snippet; icon?: IconName; raised?: boolean; width?: number;
    } = $props();
    let root: HTMLDetailsElement;
    export function close(restore = false) {
        if (root) root.open = false;
        if (restore) root?.querySelector('summary')?.focus();
    }
    function choose(event: MouseEvent) {
        if (event.target instanceof Element && event.target.closest('button, a')) close();
    }
</script>

<details class="action-menu" bind:this={root} use:dismissibleDisclosure>
    <summary class:raised aria-label={label} title={label}><PrototypeIcon name={icon} size={raised ? 18 : 16} /></summary>
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions (The items are buttons and links.) -->
    <div class="menu-panel" popover="manual" use:anchoredPopover={{ width, height: 440 }} onclick={choose}>{@render children()}</div>
</details>

<style>
    .action-menu { position: relative; flex: none; }
    summary {
        display: grid; place-items: center; box-sizing: border-box; width: var(--control-hit-size); height: var(--control-hit-size);
        min-height: 0; padding: 0; border-radius: 50%; color: var(--muted); list-style: none; cursor: pointer;
    }
    summary::-webkit-details-marker { display: none; }
    .raised { border: 1px solid var(--control-border); background: var(--control-bg); color: var(--content); }
    .action-menu[open] > summary { background: var(--row-hover); color: var(--content); }
    @media (hover: hover) { summary:hover { background: var(--row-hover); color: var(--content); } }
</style>
