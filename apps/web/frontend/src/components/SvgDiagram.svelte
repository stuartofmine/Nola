<script lang="ts">
    import { darkAppearance } from '../lib/appearance';
    import { copyTextToClipboard } from '../lib/clipboard';
    import { locale, t } from '../lib/i18n';
    import { sanitizeInlineSvg, svgSandboxDocument } from '../lib/svgSanitizer';

    let { source }: { source: string } = $props();
    let dialog = $state<HTMLDialogElement>();
    let zoom = $state(1);
    let showSource = $state(false);
    let copied = $state(false);
    let backdropOverride = $state<'auto' | 'light' | 'dark'>('auto');

    const sanitized = $derived(sanitizeInlineSvg(source));
    const effectiveDark = $derived(
        backdropOverride === 'auto' ? $darkAppearance : backdropOverride === 'dark'
    );
    const sandboxDoc = $derived(
        sanitized ? svgSandboxDocument(sanitized.svg, effectiveDark) : ''
    );
    const frameHeight = $derived(
        sanitized ? Math.min(640, Math.max(180, Math.round(sanitized.height + 40))) : 240
    );

    let copyTimer: ReturnType<typeof setTimeout> | undefined;
    $effect(() => () => {
        if (copyTimer !== undefined) { clearTimeout(copyTimer); copyTimer = undefined; }
    });
    async function copySource() {
        if (await copyTextToClipboard(source)) {
            copied = true;
            if (copyTimer !== undefined) clearTimeout(copyTimer);
            copyTimer = setTimeout(() => { copied = false; copyTimer = undefined; }, 1500);
        }
    }

    function toggleBackdrop() {
        backdropOverride = effectiveDark ? 'light' : 'dark';
    }

    let modalOpen = $state(false);
    function openModal() {
        modalOpen = true;
        dialog?.showModal();
    }

    function closeModal() {
        dialog?.close();
        modalOpen = false;
    }
</script>

{#if sanitized}
    <section class="svg-card" aria-label={t($locale, 'a2ui.diagram')}>
        <header class="svg-bar">
            <span class="svg-badge">SVG</span>
            <div class="svg-actions">
                <button type="button" class="svg-btn" onclick={() => { zoom = Math.max(0.6, +(zoom - 0.15).toFixed(2)); }} aria-label={t($locale, 'a2ui.diagramZoomOut')} title={t($locale, 'a2ui.diagramZoomOut')}>
                    <svg aria-hidden="true" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M5 12h14" /></svg>
                </button>
                <button type="button" class="svg-btn svg-zoom" onclick={() => { zoom = 1; }}>{Math.round(zoom * 100)}%</button>
                <button type="button" class="svg-btn" onclick={() => { zoom = Math.min(2, +(zoom + 0.15).toFixed(2)); }} aria-label={t($locale, 'a2ui.diagramZoomIn')} title={t($locale, 'a2ui.diagramZoomIn')}>
                    <svg aria-hidden="true" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M12 5v14M5 12h14" /></svg>
                </button>
                <button type="button" class="svg-btn" onclick={toggleBackdrop} aria-label={t($locale, 'a2ui.diagramToggleTheme')} title={t($locale, 'a2ui.diagramToggleTheme')}>
                    <svg aria-hidden="true" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.85" stroke-linecap="round" stroke-linejoin="round">{#if effectiveDark}<circle cx="12" cy="12" r="4" /><path d="M12 2v2m0 16v2M4.93 4.93l1.41 1.41m11.32 11.32 1.41 1.41M2 12h2m16 0h2M6.34 17.66l-1.41 1.41M19.07 4.93l-1.41 1.41" />{:else}<path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z" />{/if}</svg>
                </button>
                <button type="button" class="svg-btn" onclick={openModal} aria-label={t($locale, 'shell.markdown.expand')} title={t($locale, 'shell.markdown.expand')}>
                    <svg aria-hidden="true" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.85" stroke-linecap="round" stroke-linejoin="round"><path d="M15 3h6v6M9 21H3v-6M21 3l-7 7M3 21l7-7" /></svg>
                </button>
                <button type="button" class="svg-btn" class:copied onclick={copySource} aria-label={t($locale, copied ? 'shell.markdown.copied' : 'shell.markdown.copy')} title={t($locale, copied ? 'shell.markdown.copied' : 'shell.markdown.copy')}>
                    <svg aria-hidden="true" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width={copied ? '2.1' : '1.85'} stroke-linecap="round" stroke-linejoin="round">{#if copied}<path d="M20 6 9 17l-5-5" />{:else}<rect x="9" y="9" width="13" height="13" rx="2" /><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" />{/if}</svg>
                </button>
                <button type="button" class="svg-btn" aria-pressed={showSource} aria-label={t($locale, 'a2ui.diagramSource')} title={t($locale, 'a2ui.diagramSource')} onclick={() => { showSource = !showSource; }}>
                    <svg aria-hidden="true" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.85" stroke-linecap="round" stroke-linejoin="round"><path d="m16 18 6-6-6-6M8 6l-6 6 6 6" /></svg>
                </button>
            </div>
        </header>
        <div class="svg-stage">
            <iframe
                title={t($locale, 'a2ui.diagram')}
                loading="lazy"
                sandbox=""
                srcdoc={sandboxDoc}
                style:height={`${Math.round(frameHeight * zoom)}px`}
                style:transform={zoom === 1 ? undefined : `scale(${zoom})`}
                style:transform-origin="top left"
                style:width={zoom === 1 ? '100%' : `${100 / zoom}%`}
            ></iframe>
        </div>
        {#if showSource}
            <pre class="svg-code"><code>{source}</code></pre>
        {/if}
    </section>

    <dialog bind:this={dialog} class="svg-modal" onclose={() => { modalOpen = false; }} onclick={e => { if (e.target === dialog) closeModal(); }}>
        <div class="svg-modal-head">
            <span class="svg-badge">SVG</span>
            <div class="svg-actions">
                <button type="button" class="svg-btn" onclick={toggleBackdrop} aria-label={t($locale, 'a2ui.diagramToggleTheme')} title={t($locale, 'a2ui.diagramToggleTheme')}>
                    <svg aria-hidden="true" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.85" stroke-linecap="round" stroke-linejoin="round">{#if effectiveDark}<circle cx="12" cy="12" r="4" /><path d="M12 2v2m0 16v2M4.93 4.93l1.41 1.41m11.32 11.32 1.41 1.41M2 12h2m16 0h2M6.34 17.66l-1.41 1.41M19.07 4.93l-1.41 1.41" />{:else}<path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z" />{/if}</svg>
                </button>
                <button type="button" class="svg-btn" class:copied onclick={copySource} aria-label={t($locale, copied ? 'shell.markdown.copied' : 'shell.markdown.copy')} title={t($locale, copied ? 'shell.markdown.copied' : 'shell.markdown.copy')}>
                    <svg aria-hidden="true" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width={copied ? '2.1' : '1.85'} stroke-linecap="round" stroke-linejoin="round">{#if copied}<path d="M20 6 9 17l-5-5" />{:else}<rect x="9" y="9" width="13" height="13" rx="2" /><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" />{/if}</svg>
                </button>
                <button type="button" class="svg-btn" onclick={closeModal} aria-label={t($locale, 'a2ui.close')} title={t($locale, 'a2ui.close')}>
                    <svg aria-hidden="true" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.85" stroke-linecap="round" stroke-linejoin="round"><path d="M18 6 6 18M6 6l12 12" /></svg>
                </button>
            </div>
        </div>
        <div class="svg-modal-body">
            {#if modalOpen}
                <iframe
                    title={t($locale, 'a2ui.diagram')}
                    sandbox=""
                    srcdoc={sandboxDoc}
                    style:height={`${Math.max(520, sanitized.height + 60)}px`}
                ></iframe>
            {/if}
        </div>
    </dialog>
{:else}
    <pre class="svg-code"><code>{source}</code></pre>
{/if}

<style>
    .svg-card { min-width: 0; margin: 1em 0; border: 1px solid var(--border); border-radius: 14px; overflow: hidden; background: var(--surface); }
    .svg-bar { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding: 6px 10px; border-bottom: 1px solid var(--border); background: var(--canvas); }
    .svg-badge { font-size: 11px; font-weight: 600; letter-spacing: .05em; text-transform: uppercase; color: var(--muted); }
    .svg-actions { display: flex; align-items: center; gap: 4px; flex-wrap: wrap; }
    .svg-btn { display: inline-grid; place-items: center; padding: 0 6px; min-width: 30px; min-height: max(30px, var(--control-hit-size, 30px)); border-radius: 7px; border: 1px solid transparent; background: transparent; box-shadow: none; color: var(--muted); font-size: 12px; cursor: pointer; transition: background-color 140ms ease, color 140ms ease; }
    @media (pointer: coarse) { .svg-btn { min-width: 44px; min-height: 44px; } }
    .svg-btn:hover, .svg-btn:focus-visible, .svg-btn[aria-pressed='true'] { color: var(--content); background: var(--composer-pill-hover-bg); }
    .svg-btn.copied { color: var(--success); }
    .svg-zoom { min-width: 44px; font-variant-numeric: tabular-nums; }
    .svg-stage { overflow: auto; max-height: 680px; }
    iframe { display: block; width: 100%; border: 0; background: transparent; }
    .svg-code { max-height: 360px; margin: 0; padding: 12px; overflow: auto; white-space: pre; border-top: 1px solid var(--border); font-size: 12.5px; }
    .svg-modal { width: min(94vw, 1200px); max-height: 88vh; padding: 0; border: 1px solid var(--border); border-radius: 16px; background: var(--surface); color: var(--content); box-shadow: 0 24px 64px rgba(0,0,0,.32); }
    .svg-modal::backdrop { background: rgba(0,0,0,.45); backdrop-filter: blur(4px); }
    .svg-modal-head { display: flex; align-items: center; justify-content: space-between; padding: 10px 14px; border-bottom: 1px solid var(--border); background: var(--canvas); }
    .svg-modal-body { overflow: auto; max-height: calc(88vh - 52px); }
</style>
