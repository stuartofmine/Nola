<script lang="ts">
    import { onMount } from 'svelte';
    import { fade, fly } from 'svelte/transition';
    import { locale, t } from '../lib/i18n';
    import { toasts, dismissToast } from '../lib/toast';

    let { hasMobileNav = false }: { hasMobileNav?: boolean } = $props();
    let hostEl = $state<HTMLDivElement>();

    let reducedMotion = $state(typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches);
    onMount(() => {
        if (typeof matchMedia !== 'function') return;
        const preference = matchMedia('(prefers-reduced-motion: reduce)');
        const update = () => { reducedMotion = preference.matches; };
        update();
        preference.addEventListener('change', update);
        return () => preference.removeEventListener('change', update);
    });

    $effect(() => {
        const el = hostEl;
        const count = $toasts.length;
        if (!el || typeof el.showPopover !== 'function') return;
        try {
            if (count > 0) {
                if (!el.matches(':popover-open')) el.showPopover();
            } else if (el.matches(':popover-open')) {
                el.hidePopover();
            }
        } catch {
            // Gracefully fall back to fixed z-index positioning when Top Layer popover API is unavailable.
        }
    });
</script>

<div
    bind:this={hostEl}
    popover="manual"
    class="toast-host"
    class:with-mobile-nav={hasMobileNav}
    class:has-toasts={$toasts.length > 0}
    role="region"
    aria-live="polite"
    aria-label={t($locale, 'shell.notifications')}
>
    {#each $toasts as item (item.id)}
        <div class="toast" data-tone={item.tone} role={item.tone === 'error' ? 'alert' : 'status'}
            in:fly={{ y: -8, duration: reducedMotion ? 0 : 180 }} out:fade={{ duration: reducedMotion ? 0 : 100 }}>
            <span>{item.message}</span>
            <button type="button" class="toast-close" aria-label={t($locale, 'shell.dismiss')} onclick={() => dismissToast(item.id)}>×</button>
        </div>
    {/each}
</div>

<style>
    .toast-host {
        position: fixed;
        top: calc(var(--topbar-height, 56px) + 12px);
        right: 16px;
        bottom: auto;
        left: auto;
        z-index: 120;
        margin: 0;
        padding: 0;
        border: 0;
        background: transparent;
        overflow: visible;
        display: grid;
        gap: 8px;
        max-width: min(360px, calc(100vw - 32px));
        pointer-events: none;
    }
    .toast-host:not(.has-toasts) {
        display: none;
    }
    .toast-host[popover] {
        inset: calc(var(--topbar-height, 56px) + 12px) 16px auto auto;
        opacity: 1;
        transform: none;
    }
    .toast {
        pointer-events: auto;
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 10px;
        padding: 12px 16px;
        border: 1px solid var(--glass-rim);
        border-radius: var(--radius-card);
        background: var(--dialog-bg, var(--surface));
        color: var(--content);
        font-size: .875rem;
        box-shadow: var(--dialog-shadow);
    }
    .toast > span {
        min-width: 0;
        overflow-wrap: anywhere;
    }
    .toast[data-tone='error'] { border-color: color-mix(in srgb, var(--danger) 55%, var(--border)); color: var(--danger); }
    .toast[data-tone='success'] { border-color: color-mix(in srgb, var(--success) 55%, var(--border)); }
    .toast-close {
        min-width: 28px;
        min-height: 28px;
        padding: 0;
        border: 0;
        border-radius: 999px;
        background: transparent;
        color: var(--muted);
        font-size: 16px;
        line-height: 1;
        flex: none;
    }
    .toast-close:hover {
        color: var(--content);
        background: var(--composer-pill-hover-bg);
    }
    @media (pointer: coarse) {
        .toast-close { min-width: 44px; min-height: 44px; margin: -6px -8px -6px 0; }
    }
    @media (max-width: 760px) {
        .toast-host,
        .toast-host[popover] {
            inset: calc(var(--topbar-height, 56px) + env(safe-area-inset-top, 0px) + 8px) 16px auto 16px;
            max-width: none;
        }
        .toast-host.with-mobile-nav,
        .toast-host.with-mobile-nav[popover] {
            inset: calc(84px + env(safe-area-inset-top, 0px)) 16px auto 16px;
            max-width: none;
        }
        .toast-close { min-width: 44px; min-height: 44px; margin: -6px -8px -6px 0; }
    }
</style>
