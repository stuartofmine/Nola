<script lang="ts">
    import type { ComponentProps, Snippet } from 'svelte';
    import PrototypeIcon from './PrototypeIcon.svelte';

    let { icon, title, detail, children }: {
        icon: ComponentProps<typeof PrototypeIcon>['name'];
        title?: string;
        detail?: string;
        children?: Snippet;
    } = $props();
</script>

<div class="information-empty" role="status">
    <span class="nola-empty-icon" aria-hidden="true"><PrototypeIcon name={icon} size={22} /></span>
    {#if title}<strong>{title}</strong>{/if}
    {#if detail}<p>{detail}</p>{/if}
    {#if children}<div class="actions">{@render children()}</div>{/if}
</div>

<style>
    .information-empty {
        display: grid;
        justify-items: center;
        gap: 6px;
        padding: clamp(24px, 6vh, 60px) 12px;
        color: var(--content);
        text-align: center;
        overflow-wrap: anywhere;
    }
    .nola-empty-icon { margin-bottom: 6px; }
    strong { font-size: 1rem; font-weight: 600; line-height: 1.4; text-wrap: balance; }
    p { max-width: 48ch; font-size: .9375rem; line-height: 1.55; margin: 0; text-wrap: pretty; }
    .actions { display: flex; gap: 8px; flex-wrap: wrap; justify-content: center; margin-top: 8px; }
</style>
