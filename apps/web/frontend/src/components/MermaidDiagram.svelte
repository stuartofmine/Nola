<script lang="ts">
    import PrototypeIcon from './PrototypeIcon.svelte';
    import library from '../../../app/static/vendor/mermaid/mermaid.min.js?url';
    import { darkAppearance } from '../lib/appearance';
    import { copyTextToClipboard } from '../lib/clipboard';
    import { diagramDocument } from '../lib/diagramDocument';
    import { locale, t } from '../lib/i18n';
    let { source }: { source: string } = $props();
    let frame = $state<HTMLIFrameElement>();
    let modalFrame = $state<HTMLIFrameElement>();
    let dialog = $state<HTMLDialogElement>();
    let height = $state(240);
    let zoom = $state(1);
    let modalZoom = $state(1);
    let showSource = $state(false);
    let copied = $state(false);
    let status = $state<'loading' | 'ready' | 'failed'>('loading');
    const document = $derived(typeof location === 'undefined' ? '' : diagramDocument(source, new URL(library, location.href).href, $darkAppearance));
    $effect(() => { document; height = 240; zoom = 1; modalZoom = 1; status = 'loading'; });
    $effect(() => {
        if (status === 'ready') frame?.contentWindow?.postMessage({ type: 'nola-zoom', zoom }, '*');
    });
    $effect(() => {
        if (dialog?.open) modalFrame?.contentWindow?.postMessage({ type: 'nola-zoom', zoom: modalZoom }, '*');
    });
    function receive(event: MessageEvent) {
        if ((event.source !== frame?.contentWindow && event.source !== modalFrame?.contentWindow) || event.data?.type !== 'nola-diagram') return;
        if (event.data.status === 'failed') status = 'failed';
        if (event.data.status === 'ready' && Number.isFinite(event.data.height)) {
            if (event.source === frame?.contentWindow) {
                height = Math.min(720, Math.max(200, event.data.height));
            }
            status = 'ready';
        }
    }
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
    let modalOpen = $state(false);
    function openModal() {
        modalZoom = 1;
        modalOpen = true;
        dialog?.showModal();
    }
    function closeModal() {
        dialog?.close();
        modalOpen = false;
    }
</script>
<svelte:window onmessage={receive} />
<section class="diagram" aria-label={t($locale, 'a2ui.diagram')} aria-busy={status === 'loading'}>
    <header class="diagram-bar">
        <span class="diagram-badge">{t($locale, 'a2ui.diagram')}</span>
        <div class="diagram-actions">
            {#if status === 'ready'}
                <button type="button" class="diag-btn" onclick={() => { zoom = Math.max(0.6, +(zoom - 0.2).toFixed(2)); }} aria-label={t($locale, 'a2ui.diagramZoomOut')} title={t($locale, 'a2ui.diagramZoomOut')}>
                    <svg aria-hidden="true" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M5 12h14" /></svg>
                </button>
                <button type="button" class="diag-btn diag-zoom" onclick={() => { zoom = 1; }}>{Math.round(zoom * 100)}%</button>
                <button type="button" class="diag-btn" onclick={() => { zoom = Math.min(2.4, +(zoom + 0.2).toFixed(2)); }} aria-label={t($locale, 'a2ui.diagramZoomIn')} title={t($locale, 'a2ui.diagramZoomIn')}>
                    <PrototypeIcon name="plus" size={14} />
                </button>
                <button type="button" class="diag-btn" onclick={openModal} aria-label={t($locale, 'shell.markdown.expand')} title={t($locale, 'shell.markdown.expand')}>
                    <PrototypeIcon name="expand" size={15} />
                </button>
            {/if}
            <button type="button" class="diag-btn diag-copy" class:copied onclick={copySource} aria-label={t($locale, copied ? 'shell.markdown.copied' : 'shell.markdown.copy')} title={t($locale, copied ? 'shell.markdown.copied' : 'shell.markdown.copy')}>
                <PrototypeIcon name={copied ? 'check' : 'copy'} size={15} />
            </button>
            <button type="button" class="diag-btn" aria-pressed={showSource} aria-label={t($locale, 'a2ui.diagramSource')} title={t($locale, 'a2ui.diagramSource')} onclick={() => { showSource = !showSource; }}>
                <PrototypeIcon name="review" size={15} />
            </button>
        </div>
    </header>
    {#if status !== 'failed'}
        <div class="diagram-stage">
            <iframe
                bind:this={frame}
                title={t($locale, 'a2ui.diagram')}
                loading="lazy"
                sandbox="allow-scripts"
                srcdoc={document}
                style:height={`${height}px`}
            ></iframe>
        </div>
    {/if}
    {#if status === 'loading'}<p class="diag-status" role="status">{t($locale, 'a2ui.diagramLoading')}</p>{/if}
    {#if status === 'failed'}<p class="diag-status" role="status">{t($locale, 'a2ui.diagramFailed')}</p>{/if}
    {#if showSource || status === 'failed'}<pre class="diag-code"><code>{source}</code></pre>{/if}
</section>
<dialog bind:this={dialog} class="diagram-modal" onclose={() => { modalOpen = false; }} onclick={e => { if (e.target === dialog) closeModal(); }}>
    <div class="diagram-modal-head">
        <span class="diagram-badge">{t($locale, 'a2ui.diagram')}</span>
        <div class="diagram-actions">
            <button type="button" class="diag-btn" onclick={() => { modalZoom = Math.max(0.6, +(modalZoom - 0.2).toFixed(2)); }} aria-label={t($locale, 'a2ui.diagramZoomOut')} title={t($locale, 'a2ui.diagramZoomOut')}>
                <svg aria-hidden="true" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M5 12h14" /></svg>
            </button>
            <button type="button" class="diag-btn diag-zoom" onclick={() => { modalZoom = 1; }}>{Math.round(modalZoom * 100)}%</button>
            <button type="button" class="diag-btn" onclick={() => { modalZoom = Math.min(2.6, +(modalZoom + 0.2).toFixed(2)); }} aria-label={t($locale, 'a2ui.diagramZoomIn')} title={t($locale, 'a2ui.diagramZoomIn')}>
                <PrototypeIcon name="plus" size={14} />
            </button>
            <button type="button" class="diag-btn diag-copy" class:copied onclick={copySource} aria-label={t($locale, copied ? 'shell.markdown.copied' : 'shell.markdown.copy')} title={t($locale, copied ? 'shell.markdown.copied' : 'shell.markdown.copy')}>
                <PrototypeIcon name={copied ? 'check' : 'copy'} size={15} />
            </button>
            <button type="button" class="diag-btn" onclick={closeModal} aria-label={t($locale, 'a2ui.close')} title={t($locale, 'a2ui.close')}>
                <PrototypeIcon name="close" size={15} />
            </button>
        </div>
    </div>
    <div class="diagram-modal-body">
        {#if modalOpen}
            <iframe bind:this={modalFrame} title={t($locale, 'a2ui.diagram')} sandbox="allow-scripts" srcdoc={document} style:height="78vh"></iframe>
        {/if}
    </div>
</dialog>
<style>
    .diagram { min-width: 0; margin: 1em 0; border: 1px solid var(--border); border-radius: 14px; overflow: hidden; background: var(--surface); }
    .diagram-bar { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding: 6px 10px; border-bottom: 1px solid var(--border); background: var(--canvas); }
    .diagram-badge { font-size: var(--text-micro); font-weight: 600; letter-spacing: .04em; text-transform: uppercase; color: var(--muted); }
    .diagram-actions { display: flex; align-items: center; gap: 4px; flex-wrap: wrap; }
    .diag-btn { display: inline-grid; place-items: center; padding: 0 6px; min-width: 30px; min-height: max(30px, var(--control-hit-size, 30px)); border-radius: 7px; border: 1px solid transparent; background: transparent; box-shadow: none; color: var(--muted); font-size: var(--text-caption); cursor: pointer; transition: background-color 140ms ease, color 140ms ease; }
    @media (pointer: coarse) { .diag-btn { min-width: 44px; min-height: 44px; } }
    .diag-btn:hover, .diag-btn:focus-visible, .diag-btn[aria-pressed='true'] { color: var(--content); background: var(--composer-pill-hover-bg); }
    .diag-btn.copied { color: var(--success); }
    .diag-zoom { min-width: 44px; font-variant-numeric: tabular-nums; }
    .diagram-stage { overflow: auto; max-height: 680px; }
    iframe { display: block; width: 100%; border: 0; background: transparent; }
    .diag-status { margin: 0; padding: 10px 12px; color: var(--muted); font-size: var(--text-detail); }
    .diag-code { max-height: 360px; margin: 0; padding: 12px; overflow: auto; white-space: pre; border-top: 1px solid var(--border); font-size: var(--text-detail); }
    .diagram-modal { width: min(92vw, 1120px); max-height: 88vh; padding: 0; border: 1px solid var(--border); border-radius: 16px; background: var(--surface); color: var(--content); box-shadow: 0 24px 64px rgba(0,0,0,.32); }
    .diagram-modal::backdrop { background: rgba(0,0,0,.45); backdrop-filter: blur(4px); }
    .diagram-modal-head { display: flex; align-items: center; justify-content: space-between; padding: 10px 14px; border-bottom: 1px solid var(--border); background: var(--canvas); }
    .diagram-modal-body { overflow: auto; max-height: calc(88vh - 52px); }
</style>
