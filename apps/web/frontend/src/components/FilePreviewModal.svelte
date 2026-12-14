<script lang="ts">
    import { locale, t } from '../lib/i18n';
    import type { InspectorPreviewItem } from '../lib/inspectorPreview';
    import PrototypeIcon from './PrototypeIcon.svelte';

    let {
        item = null,
        onclose,
    }: {
        item?: InspectorPreviewItem | null;
        onclose: () => void;
    } = $props();

    let copied = $state(false);
    let imageDims = $state<{ width: number; height: number } | null>(null);
    let copyTimer: ReturnType<typeof setTimeout> | undefined;

    $effect(() => {
        item;
        imageDims = null;
        copied = false;
    });

    async function copyContent(target: InspectorPreviewItem) {
        const text = target.text ?? target.path ?? '';
        if (!text) return;
        let ok = false;
        try {
            if (navigator.clipboard?.writeText) {
                await navigator.clipboard.writeText(text);
                ok = true;
            }
        } catch {
            ok = false;
        }
        if (!ok) {
            try {
                const ta = document.createElement('textarea');
                ta.value = text;
                ta.style.position = 'fixed';
                ta.style.opacity = '0';
                document.body.appendChild(ta);
                ta.select();
                ok = document.execCommand('copy');
                ta.remove();
            } catch {
                ok = false;
            }
        }
        if (ok) {
            copied = true;
            if (copyTimer !== undefined) clearTimeout(copyTimer);
            copyTimer = setTimeout(() => {
                copied = false;
                copyTimer = undefined;
            }, 1500);
        }
    }

    $effect(() => {
        if (!item) return;
        const onKeydown = (event: KeyboardEvent) => {
            if (event.key === 'Escape') {
                event.preventDefault();
                event.stopPropagation();
                event.stopImmediatePropagation();
                onclose();
            }
        };
        window.addEventListener('keydown', onKeydown, true);
        return () => window.removeEventListener('keydown', onKeydown, true);
    });
</script>

{#if item}
    <div
        class="file-preview-backdrop"
        role="presentation"
        data-testid="file-preview-modal"
        onclick={event => {
            if (event.target === event.currentTarget) onclose();
        }}
    >
        <div
            class="file-preview-dialog"
            class:is-image={item.kind === 'image'}
            class:is-pdf={item.kind === 'pdf'}
            role="dialog"
            aria-modal="true"
            aria-label={item.title}
        >
            <header class="file-preview-header">
                <div class="file-preview-title-stack">
                    <h2 class="file-preview-title" title={item.path || item.title}>{item.title}</h2>
                    {#if item.subtitle}
                        <span class="file-preview-subtitle">{item.subtitle}</span>
                    {/if}
                </div>
                <div class="file-preview-actions">
                    {#if item.kind === 'image' && item.imageUrl}
                        <a
                            class="file-preview-pill"
                            href={item.imageUrl}
                            download={item.title}
                        >
                            {t($locale, 'chatResource.downloadFile')}
                        </a>
                    {:else if item.kind === 'pdf' && item.pdfUrl}
                        <a
                            class="file-preview-pill"
                            href={item.pdfUrl}
                            target="_blank"
                            rel="noopener noreferrer"
                        >
                            {t($locale, 'chatResource.openSeparate')}
                        </a>
                        <a
                            class="file-preview-pill"
                            href={item.pdfUrl}
                            download={item.title}
                        >
                            {t($locale, 'chatResource.download')}
                        </a>
                    {:else if item.text || item.path}
                        <button
                            type="button"
                            class="file-preview-pill"
                            onclick={() => void copyContent(item)}
                        >
                            {copied ? t($locale, 'chatInspector.copied') : t($locale, 'chatInspector.copy')}
                        </button>
                    {/if}
                    <button
                        type="button"
                        class="file-preview-close-btn"
                        title={t($locale, 'chatInspector.close')}
                        aria-label={t($locale, 'chatInspector.close')}
                        onclick={onclose}
                    >
                        <PrototypeIcon name="close" size={16} />
                    </button>
                </div>
            </header>

            <div class="file-preview-body" data-testid="file-preview-modal-body">
                {#if item.kind === 'image' && item.imageUrl}
                    <div class="file-preview-image-stage">
                        <img
                            class="file-preview-image"
                            class:pixel-crisp={Boolean(imageDims && imageDims.width <= 64 && imageDims.height <= 64)}
                            src={item.imageUrl}
                            alt={item.title}
                            onload={event => {
                                const img = event.currentTarget as HTMLImageElement;
                                if (img.naturalWidth > 0 && img.naturalHeight > 0) {
                                    imageDims = { width: img.naturalWidth, height: img.naturalHeight };
                                }
                            }}
                        />
                        {#if imageDims}
                            <span class="file-preview-dims">{imageDims.width} × {imageDims.height} px</span>
                        {/if}
                    </div>
                {:else if item.kind === 'pdf' && item.pdfUrl}
                    <iframe
                        class="file-preview-pdf-frame"
                        title={item.title}
                        src={item.pdfUrl}
                    ></iframe>
                {:else}
                    <pre class="file-preview-text">{item.text ?? item.path ?? ''}</pre>
                {/if}
            </div>
        </div>
    </div>
{/if}

<style>
    .file-preview-backdrop {
        position: fixed;
        inset: 0;
        z-index: 1200;
        display: flex;
        align-items: center;
        justify-content: center;
        padding: 24px;
        background: rgba(15, 23, 42, 0.56);
        backdrop-filter: blur(6px);
        -webkit-backdrop-filter: blur(6px);
    }

    .file-preview-dialog {
        width: min(920px, 92vw);
        max-height: min(86vh, 840px);
        display: flex;
        flex-direction: column;
        overflow: hidden;
        border-radius: 16px;
        border: 1px solid var(--border, #e5e7eb);
        background: var(--surface, #ffffff);
        color: var(--content, #111827);
        box-shadow: 0 24px 64px rgba(15, 23, 42, 0.28);
    }

    .file-preview-dialog.is-pdf {
        height: min(86vh, 840px);
    }

    .file-preview-header {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 12px;
        padding: 14px 18px;
        border-bottom: 1px solid var(--hairline, #eceef2);
        background: var(--surface-subtle, #f8f9fb);
        flex-shrink: 0;
    }

    .file-preview-title-stack {
        min-width: 0;
        display: flex;
        flex-direction: column;
        gap: 2px;
    }

    .file-preview-title {
        margin: 0;
        font-size: 0.9375rem;
        font-weight: 600;
        color: var(--content, #111827);
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }

    .file-preview-subtitle {
        font-size: 0.75rem;
        color: var(--muted, #6b7280);
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }

    .file-preview-actions {
        display: flex;
        align-items: center;
        gap: 8px;
        flex-shrink: 0;
    }

    .file-preview-pill {
        display: inline-flex;
        align-items: center;
        justify-content: center;
        height: 30px;
        padding: 0 12px;
        border-radius: 999px;
        border: 1px solid var(--border, #e5e7eb);
        background: var(--surface, #ffffff);
        color: var(--content, #111827);
        font-size: 0.78rem;
        font-weight: 500;
        text-decoration: none;
        cursor: pointer;
        transition: background-color 140ms ease, border-color 140ms ease;
    }

    .file-preview-pill:hover {
        background: var(--control-hover-bg, #f3f4f6);
    }

    .file-preview-close-btn {
        display: inline-flex;
        align-items: center;
        justify-content: center;
        width: 30px;
        height: 30px;
        border-radius: 999px;
        border: 1px solid transparent;
        background: transparent;
        color: var(--muted, #6b7280);
        cursor: pointer;
        transition: background-color 140ms ease, color 140ms ease;
    }

    .file-preview-close-btn:hover {
        background: var(--control-hover-bg, #f3f4f6);
        color: var(--content, #111827);
    }

    .file-preview-body {
        flex: 1 1 auto;
        min-height: 0;
        overflow: auto;
        display: flex;
        flex-direction: column;
        background: var(--surface, #ffffff);
    }

    .file-preview-image-stage {
        flex: 1 1 auto;
        display: flex;
        flex-direction: column;
        align-items: center;
        justify-content: center;
        gap: 12px;
        padding: 24px;
        background: var(--surface-subtle, #f5f6f8);
        min-height: 240px;
    }

    .file-preview-image {
        max-width: 100%;
        max-height: calc(86vh - 150px);
        object-fit: contain;
        border-radius: 8px;
        box-shadow: 0 4px 20px rgba(15, 23, 42, 0.12);
    }

    .file-preview-image.pixel-crisp {
        image-rendering: pixelated;
        min-width: 96px;
        min-height: 96px;
    }

    .file-preview-dims {
        font-size: 0.75rem;
        font-family: var(--font-mono, ui-monospace, SFMono-Regular, Menlo, monospace);
        color: var(--muted, #6b7280);
        padding: 3px 10px;
        border-radius: 999px;
        background: var(--surface, #ffffff);
        border: 1px solid var(--hairline, #eceef2);
    }

    .file-preview-pdf-frame {
        width: 100%;
        height: 100%;
        min-height: 540px;
        border: none;
        background: #ffffff;
    }

    .file-preview-text {
        flex: 0 0 auto;
        margin: 0;
        padding: 18px 20px;
        font-size: 0.84rem;
        line-height: 1.6;
        font-family: var(--font-mono, ui-monospace, SFMono-Regular, Menlo, monospace);
        color: var(--content, #111827);
        white-space: pre-wrap;
        word-break: break-word;
        user-select: text;
    }

    :global(:root[data-appearance='dark']) .file-preview-dialog {
        background: var(--surface, #16181d);
        color: var(--content, #f3f4f6);
        border-color: var(--border, rgba(255, 255, 255, 0.12));
        box-shadow: 0 24px 64px rgba(0, 0, 0, 0.55);
    }

    :global(:root[data-appearance='dark']) .file-preview-title,
    :global(:root[data-appearance='dark']) .file-preview-text,
    :global(:root[data-appearance='dark']) .file-preview-pill {
        color: var(--content, #f3f4f6);
    }

    :global(:root[data-appearance='dark']) .file-preview-header {
        background: var(--surface-subtle, #1d2027);
        border-bottom-color: var(--hairline, rgba(255, 255, 255, 0.08));
    }

    :global(:root[data-appearance='dark']) .file-preview-image-stage {
        background: var(--surface-subtle, #101216);
    }

    :global(:root[data-appearance='dark']) .file-preview-pill,
    :global(:root[data-appearance='dark']) .file-preview-dims {
        background: rgba(255, 255, 255, 0.06);
        border-color: rgba(255, 255, 255, 0.12);
    }

    :global(:root[data-appearance='dark']) .file-preview-pill:hover,
    :global(:root[data-appearance='dark']) .file-preview-close-btn:hover {
        background: rgba(255, 255, 255, 0.12);
    }

    @media (prefers-color-scheme: dark) {
        :global(:root:not([data-appearance='light'])) .file-preview-dialog {
            background: var(--surface, #16181d);
            color: var(--content, #f3f4f6);
            border-color: var(--border, rgba(255, 255, 255, 0.12));
            box-shadow: 0 24px 64px rgba(0, 0, 0, 0.55);
        }

        :global(:root:not([data-appearance='light'])) .file-preview-title,
        :global(:root:not([data-appearance='light'])) .file-preview-text,
        :global(:root:not([data-appearance='light'])) .file-preview-pill {
            color: var(--content, #f3f4f6);
        }

        :global(:root:not([data-appearance='light'])) .file-preview-header {
            background: var(--surface-subtle, #1d2027);
            border-bottom-color: var(--hairline, rgba(255, 255, 255, 0.08));
        }

        :global(:root:not([data-appearance='light'])) .file-preview-image-stage {
            background: var(--surface-subtle, #101216);
        }

        :global(:root:not([data-appearance='light'])) .file-preview-pill,
        :global(:root:not([data-appearance='light'])) .file-preview-dims {
            background: rgba(255, 255, 255, 0.06);
            border-color: rgba(255, 255, 255, 0.12);
        }

        :global(:root:not([data-appearance='light'])) .file-preview-pill:hover,
        :global(:root:not([data-appearance='light'])) .file-preview-close-btn:hover {
            background: rgba(255, 255, 255, 0.12);
        }
    }

    @media (max-width: 640px) {
        .file-preview-backdrop {
            padding: 12px;
        }
        .file-preview-dialog {
            width: 100%;
            max-height: 90vh;
            border-radius: 14px;
        }
    }
</style>
