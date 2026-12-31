<script lang="ts">
    import { locale, t } from '../lib/i18n';
    import type { InspectorPreviewItem } from '../lib/inspectorPreview';
    import Markdown from './Markdown.svelte';

    let { item, pdfUrl, inline = false }: {
        item: InspectorPreviewItem;
        pdfUrl?: string;
        inline?: boolean;
    } = $props();

    // Core emits Markdown headings for Word. Keep code and tabular data verbatim.
    const formatted = $derived(item.mimeType === 'text/markdown'
        || item.mimeType === 'application/vnd.openxmlformats-officedocument.wordprocessingml.document'
        || /\.(?:md|markdown|docx)$/i.test(item.title));
</script>

{#if pdfUrl && navigator.pdfViewerEnabled !== false}
    <iframe class:inspector-pdf-frame={inline} class:file-preview-pdf-frame={!inline}
        title={item.title} src={pdfUrl}></iframe>
{:else}
    {#if pdfUrl}<p class="note">{t($locale, 'chatResource.fallback')}</p>{/if}
    {#if item.text && formatted}
        <!-- Opening an untrusted document, including a draft, must not fetch its linked images. -->
        <div class="document" class:inline><Markdown source={item.text} prose embedImages={false} /></div>
    {:else if item.text || item.path}
        <pre class:inspector-text-preview={inline} class:file-preview-text={!inline}>{item.text || item.path}</pre>
    {:else if !pdfUrl}
        <p class="note">{t($locale, 'chatResource.previewUnavailable')}</p>
    {/if}
{/if}

<style>
    iframe { display: block; width: 100%; flex: 1; min-height: 0; border: 0; background: var(--surface-subtle); }
    .inspector-pdf-frame { min-height: 280px; border: 1px solid var(--glass-rim); border-radius: 12px; }
    .document, pre, .note {
        flex: 0 0 auto;
        padding: 18px 20px;
        margin: 0;
        line-height: 1.6;
        color: var(--content);
        overflow-wrap: anywhere;
        user-select: text;
    }
    .document, pre { min-width: 0; max-width: 100%; box-sizing: border-box; }
    .document { align-self: center; width: min(100%, 72ch); }
    pre { font: .875rem/1.6 var(--font-code, ui-monospace, monospace); tab-size: 4; white-space: pre-wrap; }
    .inline, .inspector-text-preview { padding: 12px; border-radius: 12px; background: var(--surface); }
    .inspector-text-preview { white-space: pre; overflow-x: auto; }
    @media (max-width: 640px) {
        .document, pre, .note { padding: 14px; }
    }
</style>
