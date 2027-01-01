<script lang="ts">
    import { locale, t } from '../lib/i18n';
    import PrototypeIcon from './PrototypeIcon.svelte';
    let {loading = false, disabled = false, refresh, label, element = $bindable()}: {
        loading?: boolean; disabled?: boolean; refresh: () => void; label?: string; element?: HTMLButtonElement;
    } = $props();
    const name = $derived(label ?? t($locale, 'data_sources.action.refresh'));
    // It turns for the person who pressed it, long enough to be seen. A page that follows a change keeps still.
    const SEEN_MS = 400;
    let asked = $state(false), pressed = 0;
    $effect(() => {
        if (!asked || loading) return;
        const timer = setTimeout(() => { asked = false; }, SEEN_MS - (performance.now() - pressed));
        return () => clearTimeout(timer);
    });
    function press() {
        if (asked || disabled) return;
        asked = true; pressed = performance.now();
        if (!loading) refresh();
    }
</script>

<button type="button" class="refresh-button" bind:this={element} {disabled} aria-disabled={disabled || asked} aria-busy={asked}
    aria-label={name} title={name} onclick={press}>
    <span class:pending={asked}><PrototypeIcon name="refresh" size={16} /></span>
    {#if asked}<span class="spinner" aria-hidden="true"></span>{/if}
</button>

<style>
    .refresh-button {
        display: inline-grid; place-items: center; flex: none;
        width: max(32px, var(--control-hit-size)); min-height: max(32px, var(--control-hit-size)); padding: 0;
        border-color: transparent; border-radius: 50%; background: transparent; box-shadow: none; color: var(--muted);
    }
    .refresh-button > span { grid-area: 1 / 1; display: grid; }
    .pending { opacity: 0; }
    .spinner { width: 15px; height: 15px; border: 2px solid var(--border); border-top-color: currentColor; border-radius: 50%; animation: rotate .85s linear infinite; }
    @keyframes rotate { to { transform: rotate(1turn); } }
    @media (hover: hover) {
        .refresh-button:hover:not(:disabled, [aria-disabled='true']) { background: var(--row-hover); border-color: transparent; color: var(--content); }
    }
</style>
