<script lang="ts">
    import type { ComponentProps } from 'svelte';
    import { slide } from 'svelte/transition';
    import { locale, t } from '../lib/i18n';
    import PrototypeIcon from './PrototypeIcon.svelte';

    /** One message for the whole app: a `bar` above a phone's page, a `card` in the sidebar, or an `icon` in the narrow sidebar. */
    let { icon, title, body = '', tone = 'info', layout = 'bar', action, onaction, ondismiss, ...rest }: {
        icon: ComponentProps<typeof PrototypeIcon>['name'];
        title: string;
        body?: string;
        tone?: 'info' | 'warning' | 'danger';
        layout?: 'bar' | 'card' | 'icon';
        action: string;
        onaction: () => void;
        ondismiss: () => void;
        [attribute: `data-${string}`]: string;
    } = $props();
</script>

{#if layout === 'icon'}
    <button type="button" class="rail" data-tone={tone} title={title} aria-label={`${title}. ${action}`} onclick={onaction} {...rest}><PrototypeIcon name={icon} size={16} /></button>
{:else}
    <div class="app-banner {layout}" data-tone={tone} role="status" aria-live="polite" transition:slide={{ duration: 180 }} {...rest}>
        <span class="tile" aria-hidden="true"><PrototypeIcon name={icon} size={layout === 'card' ? 13 : 15} /></span>
        <div class="text">
            <strong>{title}</strong>
            {#if body}<span>{body}</span>{/if}
        </div>
        <button type="button" class="act" onclick={onaction}>{action}</button>
        <button type="button" class="dismiss" aria-label={t($locale, 'shell.dismiss')} onclick={ondismiss}><PrototypeIcon name="close" size={14} /></button>
    </div>
{/if}

<style>
    .app-banner, .rail { --tone: var(--content); }
    .app-banner {
        flex: none; display: flex; align-items: center; gap: 10px; min-height: 44px;
        margin: calc(8px + env(safe-area-inset-top, 0px)) 12px 8px; padding-block: 8px; padding-inline: 12px 6px;
        border: 1px solid var(--hairline); border-radius: 12px; background: var(--surface); color: var(--content);
        font-size: .8125rem; line-height: 1.4;
    }
    [data-tone='warning'] { --tone: var(--warning); }
    [data-tone='danger'] { --tone: var(--danger); }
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
    .card {
        display: grid; grid-template: auto auto / auto minmax(0, 1fr) auto; align-items: start; gap: 8px;
        min-height: 0; margin: 0 0 10px; padding: 10px;
    }
    .card .tile { width: 22px; height: 22px; border-radius: 6px; }
    .card .text { gap: 2px; padding-top: 2px; font-size: .75rem; }
    .card .text > * { display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 2; line-clamp: 2; white-space: normal; overflow-wrap: anywhere; }
    .card .text strong { font-size: .8125rem; }
    .card .act { grid-area: 2 / 2; justify-self: start; }
    .card .dismiss { grid-area: 1 / 3; width: 24px; min-width: 24px; min-height: 24px; margin-block: -1px 0; margin-inline: 0 -3px; }
    .rail { position: relative; display: grid; place-items: center; width: 36px; min-width: 36px; height: 36px; margin-bottom: 8px; padding: 0; border-color: transparent; border-radius: 10px; background: transparent; }
    .rail:hover { background: var(--sidebar-hover-bg); }
    .rail::after { content: ''; position: absolute; top: 7px; inset-inline-end: 7px; width: 8px; height: 8px; border: 1.5px solid var(--canvas); border-radius: 50%; background: var(--tone); }
    @media (pointer: coarse) {
        button { min-height: 44px; }
        .dismiss { width: 44px; }
    }
</style>
