<script lang="ts">
    import PrototypeIcon from './PrototypeIcon.svelte';
    import { fade, fly } from 'svelte/transition';
    import { locale, t } from '../lib/i18n';
    import { toasts, dismissToast } from '../lib/toast';

    let { hasMobileNav = false }: { hasMobileNav?: boolean } = $props();
    let hostEl = $state<HTMLDivElement>();
    let leavingCount = $state(0);
    const hasVisibleToasts = $derived($toasts.length > 0 || leavingCount > 0);

    $effect(() => {
        const el = hostEl;
        const open = hasVisibleToasts;
        if (!el || typeof el.showPopover !== 'function') return;
        try {
            if (open) {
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
    class:has-toasts={hasVisibleToasts}
    role="region"
    aria-live="polite"
    aria-label={t($locale, 'shell.notifications')}
>
    {#each $toasts as item (item.replaceKey ?? item.id)}
        <div class="toast" data-tone={item.tone} role={item.tone === 'error' ? 'alert' : 'status'}
            in:fly={{ y: -8, duration: 180 }} out:fade={{ duration: 120 }}
            onoutrostart={() => { leavingCount += 1; }}
            onoutroend={() => { leavingCount = Math.max(0, leavingCount - 1); }}>
            {#if item.tone !== 'info'}
                <svg viewBox="0 0 20 20" aria-hidden="true">
                    <circle cx="10" cy="10" r="8" />
                    <path d={item.tone === 'error' ? 'M10 6v5m0 3v.1' : 'M6 10l2.6 2.6L14 7'} />
                </svg>
            {/if}
            <span>{item.message}</span>
            {#if item.action}{@const action = item.action}<button type="button" class="toast-action" onclick={() => { dismissToast(item.id); action.run(); }}>{action.label}</button>{/if}
            <button type="button" class="toast-close" aria-label={t($locale, 'shell.dismiss')} onclick={() => dismissToast(item.id)}><PrototypeIcon name="close" size={13} /></button>
        </div>
    {/each}
</div>

<style>
    .toast-host {
        position: fixed;
        top: calc(var(--topbar-height, 56px) + 12px);
        inset-inline-end: 16px;
        bottom: auto;
        left: auto;
        z-index: 120;
        margin: 0;
        padding: 0;
        border: 0;
        background: transparent;
        backdrop-filter: none;
        -webkit-backdrop-filter: none;
        overflow: visible;
        display: grid;
        gap: 8px;
        max-width: min(360px, calc(100vw - 32px));
        pointer-events: none;
    }
    .toast-host:not(.has-toasts) {
        display: none;
    }
    .toast-host[popover],
    .toast-host[popover]:popover-open {
        inset: calc(var(--topbar-height, 56px) + 12px) 16px auto auto;
        opacity: 1;
        transform: none;
        backdrop-filter: none;
        -webkit-backdrop-filter: none;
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
        font-size: .9375rem;
        line-height: 1.5;
        box-shadow: var(--dialog-shadow);
    }
    .toast > span {
        flex: 1;
        min-width: 0;
        overflow-wrap: anywhere;
        text-wrap: pretty;
    }
    .toast svg {
        flex: none; width: 1.25em; height: 1.25em; fill: none;
        stroke: var(--toast-tint, currentColor); stroke-width: 1.7; stroke-linecap: round; stroke-linejoin: round;
    }
    .toast[data-tone='error'] { --toast-tint: var(--danger); }
    .toast[data-tone='success'] { --toast-tint: var(--success); }
    .toast-action { flex: none; min-height: 32px; padding: 4px 12px; border-radius: 999px; font-size: var(--text-button); font-weight: 600; white-space: nowrap; }
    @media (pointer: coarse) { .toast-action { min-height: 44px; margin-block: -6px; } }
    .toast-close {
        min-width: 28px;
        min-height: 28px;
        padding: 0;
        border: 0;
        border-radius: 999px;
        background: transparent;
        color: var(--muted);
        font-size: 1rem;
        line-height: 1;
        flex: none;
    }
    .toast-close:hover {
        color: var(--content);
        background: var(--composer-pill-hover-bg);
    }
    @media (pointer: coarse) {
        .toast-close { min-width: 44px; min-height: 44px; margin-block: -6px; margin-inline: 0 -8px; }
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
        .toast-close { min-width: 44px; min-height: 44px; margin-block: -6px; margin-inline: 0 -8px; }
    }
</style>
