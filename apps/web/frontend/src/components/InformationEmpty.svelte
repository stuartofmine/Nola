<script lang="ts">
    import type { ComponentProps, Snippet } from 'svelte';
    import PrototypeIcon from './PrototypeIcon.svelte';

    /** The one empty state, as `MacEmptyState` on the Mac. `page` is for a list that is empty as a whole. */
    let { icon, title, detail, page = false, children }: {
        icon: ComponentProps<typeof PrototypeIcon>['name'];
        title?: string;
        detail?: string;
        page?: boolean;
        children?: Snippet;
    } = $props();
    // A heading ends without a full stop. Some of these words are whole sentences elsewhere.
    const heading = $derived(title && !/[.。।؟?!！].*\S[.。।]$/s.test(title) ? title.replace(/([^.])[.。।]$/, '$1') : title);
</script>

<div class="information-empty" class:page>
    <span class="nola-empty-icon" aria-hidden="true"><PrototypeIcon name={icon} size={22} /></span>
    <div class="text" role="status">
        {#if heading}<strong>{heading}</strong>{/if}
        {#if detail}<p>{detail}</p>{/if}
    </div>
    {#if children}<div class="actions">{@render children()}</div>{/if}
</div>

<style>
    .information-empty {
        display: grid;
        grid-template-columns: minmax(0, 1fr);
        justify-items: center;
        gap: 14px;
        padding: clamp(24px, 6vh, 60px) 12px;
        color: var(--content);
        text-align: center;
        overflow-wrap: anywhere;
    }
    .information-empty.page { padding-block: clamp(44px, 14vh, 136px); }
    .text { display: grid; justify-items: center; gap: 5px; }
    strong { font-size: var(--text-dialog); font-weight: 600; line-height: 1.4; text-wrap: balance; }
    p { max-width: 42ch; font-size: var(--text-section); line-height: 1.55; margin: 0; text-wrap: pretty; }
    .actions { justify-content: center; max-width: 100%; margin-top: 2px; }
    .actions :global(:is(button, .button)) { min-height: var(--control-hit-size); max-width: 100%; white-space: normal; }
    @media (max-width: 760px) {
        .information-empty.page { padding-block: clamp(12px, 35dvh - 230px, 68px); }
    }
    /* The actions stay above the phone's navigation. */
    @media (max-width: 760px) and (max-height: 660px) {
        .page .nola-empty-icon { display: none; }
    }
</style>
