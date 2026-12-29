<script lang="ts">
    import type { ComponentProps } from 'svelte';
    import { slide } from 'svelte/transition';
    import { locale, t } from '../lib/i18n';
    import PrototypeIcon from './PrototypeIcon.svelte';

    /** One message above the page, in the manner of the inline notice on the Mac. */
    let { icon, title, body = '', tone = 'info', action, onaction, ondismiss, ...rest }: {
        icon: ComponentProps<typeof PrototypeIcon>['name'];
        title: string;
        body?: string;
        tone?: 'info' | 'warning' | 'danger';
        action: string;
        onaction: () => void;
        ondismiss: () => void;
        [attribute: `data-${string}`]: string;
    } = $props();
</script>

<div class="app-banner" data-tone={tone} role="status" aria-live="polite" transition:slide={{ duration: 180 }} {...rest}>
    <span class="tile" aria-hidden="true"><PrototypeIcon name={icon} size={15} /></span>
    <div class="text">
        <strong>{title}</strong>
        {#if body}<span>{body}</span>{/if}
    </div>
    <button type="button" onclick={onaction}>{action}</button>
    <button type="button" class="dismiss" aria-label={t($locale, 'shell.dismiss')} onclick={ondismiss}><PrototypeIcon name="close" size={14} /></button>
</div>

<style>
    .app-banner {
        --tone: var(--content);
        flex: none; display: flex; align-items: center; gap: 10px; min-height: 44px;
        margin: calc(8px + env(safe-area-inset-top, 0px)) 12px 8px; padding: 8px 6px 8px 12px;
        border: 1px solid var(--hairline); border-radius: 12px; background: var(--surface); color: var(--content);
        font-size: .8125rem; line-height: 1.4;
    }
    .app-banner[data-tone='warning'] { --tone: var(--warning); }
    .app-banner[data-tone='danger'] { --tone: var(--danger); }
    .app-banner:not([data-tone='info']) { border-color: color-mix(in srgb, var(--tone) 28%, var(--hairline)); }
    .tile {
        flex: none; display: grid; place-items: center; width: 26px; height: 26px; border-radius: 7px;
        background: color-mix(in srgb, var(--tone) 12%, transparent); color: var(--tone);
    }
    .text { flex: 1; min-width: 0; display: grid; }
    .text > * { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    strong { font-weight: 600; }
    .text span { color: var(--muted); }
    button { flex: none; min-height: 28px; padding: 0 12px; border-radius: var(--button-radius); font-size: .75rem; font-weight: 600; }
    .dismiss { display: grid; place-items: center; width: 28px; padding: 0; border-color: transparent; background: transparent; box-shadow: none; color: var(--muted); }
    .dismiss:hover { background: var(--control-hover-bg); color: var(--content); }
    @media (pointer: coarse) {
        button { min-height: 44px; }
        .dismiss { width: 44px; }
    }
</style>
