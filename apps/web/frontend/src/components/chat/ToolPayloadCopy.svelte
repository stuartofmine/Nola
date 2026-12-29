<script lang="ts">
    import PrototypeIcon from '../PrototypeIcon.svelte';
    import { onDestroy } from 'svelte';
    import { copyTextToClipboard } from '../../lib/clipboard';
    import { locale, t } from '../../lib/i18n';
    import { pushToast } from '../../lib/toast';

    let { text }: { text: string } = $props();
    let lastCopy = $state<string>();
    let timer: ReturnType<typeof setTimeout> | undefined;
    let revision = 0;
    const copied = $derived(lastCopy === text);
    const label = $derived(t($locale, copied ? 'chatInspector.copied' : 'chatInspector.copy'));

    async function copy() {
        const value = text;
        const current = ++revision;
        const ok = await copyTextToClipboard(value);
        if (revision !== current) return;
        clearTimeout(timer);
        lastCopy = ok ? value : undefined;
        if (ok) timer = setTimeout(() => { lastCopy = undefined; }, 1800);
        else pushToast(t($locale, 'chatPage.copyFailed'), 'error');
    }

    onDestroy(() => { revision++; clearTimeout(timer); });
</script>

<button type="button" class="tool-copy-btn" class:copied aria-label={label} title={label} onclick={copy}>
    <PrototypeIcon name={copied ? 'check' : 'copy'} size={16} />
</button>

<style>
    .tool-copy-btn {
        display: inline-grid;
        place-items: center;
        flex: none;
        margin-inline-start: auto;
        min-inline-size: 34px;
        min-block-size: 34px;
        padding: 0;
        color: var(--content);
        background: transparent;
        border: 0;
        border-radius: 8px;
        cursor: pointer;
        box-shadow: none;
        transition: background-color var(--motion-fast) ease, color var(--motion-fast) ease;
    }
    .tool-copy-btn:hover, .tool-copy-btn:focus-visible { background: var(--composer-pill-hover-bg); }
    .tool-copy-btn.copied { color: var(--success); }
    @media (pointer: coarse), (max-width: 760px) {
        .tool-copy-btn { min-inline-size: 44px; min-block-size: 44px; }
    }
</style>
