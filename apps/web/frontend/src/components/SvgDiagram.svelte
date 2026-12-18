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

    async function copySource() {
        if (await copyTextToClipboard(source)) {
            copied = true;
            setTimeout(() => { copied = false; }, 1500);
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
                <button type="button" class="svg-btn" onclick={() => { zoom = Math.max(0.6, +(zoom - 0.15).toFixed(2)); }} aria-label={t($locale, 'a2ui.diagramZoomOut')}>−</button>
                <button type="button" class="svg-btn svg-zoom" onclick={() => { zoom = 1; }}>{Math.round(zoom * 100)}%</button>
                <button type="button" class="svg-btn" onclick={() => { zoom = Math.min(2, +(zoom + 0.15).toFixed(2)); }} aria-label={t($locale, 'a2ui.diagramZoomIn')}>+</button>
                <button type="button" class="svg-btn" onclick={toggleBackdrop} aria-label={t($locale, 'a2ui.diagramToggleTheme')}>{effectiveDark ? '☀︎' : '☾'}</button>
                <button type="button" class="svg-btn" onclick={openModal} aria-label={t($locale, 'shell.markdown.expand')} title={t($locale, 'shell.markdown.expand')}>⤢</button>
                <button type="button" class="svg-btn" onclick={copySource}>{copied ? t($locale, 'shell.markdown.copied') : t($locale, 'shell.markdown.copy')}</button>
                <button type="button" class="svg-btn" onclick={() => { showSource = !showSource; }}>{t($locale, 'a2ui.diagramSource')}</button>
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
                <button type="button" class="svg-btn" onclick={toggleBackdrop} aria-label={t($locale, 'a2ui.diagramToggleTheme')}>{effectiveDark ? '☀︎' : '☾'}</button>
                <button type="button" class="svg-btn" onclick={copySource}>{copied ? t($locale, 'shell.markdown.copied') : t($locale, 'shell.markdown.copy')}</button>
                <button type="button" class="svg-btn" onclick={closeModal}>{t($locale, 'a2ui.close')}</button>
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
    .svg-btn { padding: 3px 8px; min-height: 28px; border-radius: 7px; border: 1px solid var(--border); background: var(--surface); color: var(--muted); font-size: 12px; cursor: pointer; }
    .svg-btn:hover { color: var(--content); border-color: var(--outline); }
    .svg-zoom { min-width: 44px; font-variant-numeric: tabular-nums; }
    .svg-stage { overflow: auto; max-height: 680px; }
    iframe { display: block; width: 100%; border: 0; background: transparent; }
    .svg-code { max-height: 360px; margin: 0; padding: 12px; overflow: auto; white-space: pre; border-top: 1px solid var(--border); font-size: 12.5px; }
    .svg-modal { width: min(94vw, 1200px); max-height: 88vh; padding: 0; border: 1px solid var(--border); border-radius: 16px; background: var(--surface); color: var(--content); box-shadow: 0 24px 64px rgba(0,0,0,.32); }
    .svg-modal::backdrop { background: rgba(0,0,0,.45); backdrop-filter: blur(4px); }
    .svg-modal-head { display: flex; align-items: center; justify-content: space-between; padding: 10px 14px; border-bottom: 1px solid var(--border); background: var(--canvas); }
    .svg-modal-body { overflow: auto; max-height: calc(88vh - 52px); }
</style>
