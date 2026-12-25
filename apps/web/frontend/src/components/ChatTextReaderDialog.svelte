<script lang="ts">
    import { onDestroy, onMount } from 'svelte';
    import { copyTextToClipboard } from '../lib/clipboard';
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    import { locale, t } from '../lib/i18n';

    export interface TextReaderSnapshot {
        title: string;
        text: string;
        subtitle?: string;
    }

    let {
        snapshot,
        onclose,
    }: {
        snapshot: TextReaderSnapshot;
        onclose: () => void;
    } = $props();

    let dialog: HTMLDialogElement;
    let back: HTMLButtonElement;
    let copyState = $state<'idle' | 'copying' | 'copied' | 'failed'>('idle');
    let opener: HTMLElement | null = null;
    let alive = true;

    onMount(() => {
        opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
        dialog?.showModal();
        back?.focus();
    });

    function close() {
        onclose();
    }

    async function copy() {
        if (copyState === 'copying') return;
        copyState = 'copying';
        const ok = await copyTextToClipboard(snapshot.text);
        if (alive && dialog?.open) copyState = ok ? 'copied' : 'failed';
    }

    onDestroy(() => {
        alive = false;
        if (dialog?.open) dialog.close();
        const target = opener;
        opener = null;
        if (target?.isConnected) target.focus({ preventScroll: true });
    });
</script>

<dialog
    class="text-reader"
    bind:this={dialog}
    use:dialogBackdropDismiss={() => close()}
    aria-label={snapshot.title}
    oncancel={event => {
        event.preventDefault();
        close();
    }}
>
    <header>
        <div class="reader-title-group">
            <h2 title={snapshot.title}>{snapshot.title}</h2>
            {#if snapshot.subtitle}
                <small class="reader-subtitle">{snapshot.subtitle}</small>
            {/if}
        </div>
        <div class="reader-actions">
            <button type="button" class="reader-icon-btn" class:copied={copyState === 'copied'} disabled={copyState === 'copying'} aria-busy={copyState === 'copying'} aria-label={copyState === 'copied' ? t($locale, 'chatInspector.copied') : t($locale, 'chatPage.copyText')} title={copyState === 'copied' ? t($locale, 'chatInspector.copied') : t($locale, 'chatPage.copyText')} onclick={copy}>
                <svg aria-hidden="true" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width={copyState === 'copied' ? '2.1' : '1.85'} stroke-linecap="round" stroke-linejoin="round">{#if copyState === 'copied'}<path d="M20 6 9 17l-5-5" />{:else}<rect x="9" y="9" width="13" height="13" rx="2" /><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" />{/if}</svg>
            </button>
            <button type="button" class="reader-icon-btn" bind:this={back} aria-label={t($locale, 'chatPage.closeReader')} title={t($locale, 'chatPage.closeReader')} onclick={close}>
                <svg aria-hidden="true" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.85" stroke-linecap="round" stroke-linejoin="round"><path d="M18 6 6 18M6 6l12 12" /></svg>
            </button>
        </div>
    </header>
    <!-- svelte-ignore a11y_no_noninteractive_tabindex (Notices can scroll on short viewports.) -->
    <div class="reader-notices" role="region" aria-label={t($locale, 'chatPage.readerSnapshot')} tabindex="0">
        <p class="snapshot-note">{t($locale, 'chatPage.readerSnapshot')}</p>
        {#if copyState === 'failed' || copyState === 'copied'}
            <p class="copy-status" role="status" aria-atomic="true">
                {copyState === 'failed' ? t($locale, 'chatPage.copyFailed') : t($locale, 'chatPage.textCopied')}
            </p>
        {/if}
    </div>
    <!-- svelte-ignore a11y_no_noninteractive_tabindex (Scrollable output must be keyboard reachable.) -->
    <pre role="region" aria-label={snapshot.title} tabindex="0">{snapshot.text}</pre>
</dialog>

<style>
    :global(html:has(dialog.text-reader[open])) {
        overflow: hidden;
    }
    .text-reader {
        box-sizing: border-box;
        width: min(960px, calc(100vw - 48px));
        max-width: none;
        height: min(85dvh, 900px);
        max-height: none;
        padding: 20px;
        background: var(--dialog-bg, var(--surface));
        color: var(--content);
        border: 1px solid var(--glass-rim);
        border-radius: var(--radius-card);
        box-shadow: var(--dialog-shadow);
        overflow: hidden;
    }
    .text-reader[open] {
        display: flex;
        flex-direction: column;
        gap: 12px;
    }
    .text-reader::backdrop {
        background: rgb(0 0 0 / 0.48);
        backdrop-filter: blur(6px);
        -webkit-backdrop-filter: blur(6px);
    }
    header {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        gap: 8px;
        flex: 0 0 auto;
        min-width: 0;
    }
    .reader-title-group {
        flex: 1 1 200px;
        min-width: 0;
        display: flex;
        flex-direction: column;
        gap: 2px;
    }
    h2 {
        min-width: 0;
        margin: 0;
        font-size: 16px;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }
    .reader-subtitle {
        font-size: 12px;
        color: var(--muted);
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }
    .reader-actions {
        display: flex;
        align-items: center;
        gap: 4px;
    }
    .reader-icon-btn {
        display: inline-grid;
        place-items: center;
        width: 32px;
        min-width: 32px;
        min-height: 32px;
        padding: 0;
        border: 1px solid transparent;
        border-radius: 7px;
        background: transparent;
        box-shadow: none;
        color: var(--muted);
        cursor: pointer;
        transition: background-color 140ms ease, color 140ms ease;
    }
    .reader-icon-btn:hover:not(:disabled),
    .reader-icon-btn:focus-visible:not(:disabled) {
        color: var(--content);
        background: var(--composer-pill-hover-bg);
    }
    .reader-icon-btn.copied {
        color: var(--success);
    }
    @media (pointer: coarse) {
        .reader-icon-btn {
            width: 44px;
            min-width: 44px;
            min-height: 44px;
        }
    }
    pre {
        min-height: 0;
        flex: 1;
        margin: 0;
        padding: 16px;
        overflow: auto;
        overscroll-behavior: contain;
        white-space: pre-wrap;
        overflow-wrap: anywhere;
        background: var(--canvas);
        border: 1px solid var(--glass-rim);
        border-radius: 14px;
        font-family: var(--font-code, monospace);
        font-size: 13px;
        line-height: 1.6;
    }
    .reader-notices {
        flex: 0 1 auto;
        min-height: 0;
    }
    .snapshot-note,
    .copy-status {
        margin: 0;
        font-size: 12px;
        color: var(--muted);
    }
    .copy-status {
        margin-top: 4px;
        color: var(--content);
    }
    @media (max-width: 600px), (max-height: 500px) {
        .text-reader {
            width: 100%;
            height: 100dvh;
            margin: 0;
            border-radius: 0;
            padding: calc(16px + env(safe-area-inset-top, 0px)) 16px calc(16px + env(safe-area-inset-bottom, 0px));
        }
    }
</style>
