<script lang="ts">
    import type { ComponentProps } from 'svelte';
    import type { HTMLAnchorAttributes, HTMLButtonAttributes } from 'svelte/elements';
    import PrototypeIcon from './PrototypeIcon.svelte';

    type Shared = { label: string; icon?: ComponentProps<typeof PrototypeIcon>['name']; primary?: boolean; labelled?: boolean; element?: HTMLElement };
    /** `labelled` keeps the words on a phone, for the one button of an empty page. */
    let { label, icon = 'plus', primary = false, labelled = false, element = $bindable(), ...rest }: Shared
        & (({ href: string } & HTMLAnchorAttributes) | ({ href?: undefined } & HTMLButtonAttributes)) = $props();
</script>

{#snippet content()}<PrototypeIcon name={icon} size={16} /><span class="page-action-label">{label}</span>{/snippet}
{#if rest.href !== undefined}
    <a {...rest as HTMLAnchorAttributes} class="button page-action" class:primary class:labelled bind:this={element}>{@render content()}</a>
{:else}
    <button type="button" {...rest as HTMLButtonAttributes} class="page-action" class:primary class:labelled bind:this={element}>{@render content()}</button>
{/if}

<style>
    .page-action {
        display: inline-flex; align-items: center; justify-content: center; gap: 6px; flex: none; max-width: 100%;
        min-height: 32px; padding: 4px 12px; border-radius: var(--button-radius); font-size: var(--text-button); line-height: 1.4;
    }
    /* On a phone the actions stand beside the title, as in the native apps. */
    @media (max-width: 760px) {
        .labelled { min-height: 44px; }
        .page-action:not(.labelled), .page-action.primary:not(.labelled) {
            width: 44px; min-height: 44px; padding: 0; border-radius: 50%;
            color: var(--content); background: var(--control-bg); border-color: var(--control-border); box-shadow: var(--control-shadow);
        }
        .page-action:not(.labelled) > :global(.prototype-icon) { scale: 1.125; }
        .page-action:not(.labelled) > .page-action-label { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
        .page-action:not(.labelled):disabled { color: var(--muted); }
        .page-action:not(.labelled):is(:hover, :active):not(:disabled) { background: var(--control-active-bg); border-color: var(--control-border); }
    }
</style>
