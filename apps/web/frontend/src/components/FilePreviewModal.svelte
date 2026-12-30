<script lang="ts">
    import { fade, scale } from 'svelte/transition';
    import { copyTextToClipboard } from '../lib/clipboard';
    import { locale, t } from '../lib/i18n';
    import type { InspectorPreviewItem } from '../lib/inspectorPreview';
    import { trapTab } from '../lib/workspaceLayout';
    import { pushToast } from '../lib/toast';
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
    let closeBtnEl = $state<HTMLButtonElement>();
    let dialogEl = $state<HTMLElement>();

    $effect(() => {
        item;
        imageDims = null;
        copied = false;
        if (copyTimer !== undefined) {
            clearTimeout(copyTimer);
            copyTimer = undefined;
        }
        return () => {
            if (copyTimer !== undefined) {
                clearTimeout(copyTimer);
                copyTimer = undefined;
            }
        };
    });

    async function copyContent(target: InspectorPreviewItem) {
        const text = target.text ?? target.path ?? '';
        if (!text) return;
        const ok = await copyTextToClipboard(text);
        if (ok) {
            copied = true;
            if (copyTimer !== undefined) clearTimeout(copyTimer);
            copyTimer = setTimeout(() => {
                copied = false;
                copyTimer = undefined;
            }, 1500);
        } else {
            pushToast(t($locale, 'chatPage.copyFailed'), 'error');
        }
    }

    $effect(() => {
        if (!item) return;
        const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
        queueMicrotask(() => closeBtnEl?.focus({ preventScroll: true }));
        const onKeydown = (event: KeyboardEvent) => {
            if (event.key === 'Escape') {
                event.preventDefault();
                event.stopPropagation();
                event.stopImmediatePropagation();
                onclose();
            } else if (event.key === 'Tab' && dialogEl) trapTab(event, dialogEl);
        };
        window.addEventListener('keydown', onKeydown, true);
        return () => {
            window.removeEventListener('keydown', onKeydown, true);
            if (opener?.isConnected) opener.focus({ preventScroll: true });
        };
    });
</script>

{#if item}
    <div
        class="file-preview-backdrop"
        role="presentation"
        data-testid="file-preview-modal"
        transition:fade={{ duration: 150 }}
        onclick={event => {
            if (event.target === event.currentTarget) onclose();
        }}
    >
        <div
            bind:this={dialogEl}
            class="file-preview-dialog"
            class:is-image={item.kind === 'image'}
            class:is-pdf={item.kind === 'pdf'}
            role="dialog"
            aria-modal="true"
            aria-label={item.title}
            transition:scale={{ start: 0.96, duration: 170 }}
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
                            aria-label={t($locale, 'chatResource.downloadFile')}
                            title={t($locale, 'chatResource.downloadFile')}
                        >
                            <PrototypeIcon name="download" size={15} />
                            <span class="sr-only">{t($locale, 'chatResource.downloadFile')}</span>
                        </a>
                    {:else if item.kind === 'video' && item.videoUrl}
                        <a
                            class="file-preview-pill"
                            href={item.videoUrl}
                            download={item.title}
                            aria-label={t($locale, 'chatResource.downloadFile')}
                            title={t($locale, 'chatResource.downloadFile')}
                        >
                            <PrototypeIcon name="download" size={15} />
                            <span class="sr-only">{t($locale, 'chatResource.downloadFile')}</span>
                        </a>
                    {:else if item.kind === 'pdf' && item.pdfUrl}
                        <a
                            class="file-preview-pill"
                            href={item.pdfUrl}
                            target="_blank"
                            rel="noopener noreferrer"
                            aria-label={t($locale, 'chatResource.openSeparate')}
                            title={t($locale, 'chatResource.openSeparate')}
                        >
                            <PrototypeIcon name="external" size={15} />
                            <span class="sr-only">{t($locale, 'chatResource.openSeparate')}</span>
                        </a>
                        <a
                            class="file-preview-pill"
                            href={item.pdfUrl}
                            download={item.title}
                            aria-label={t($locale, 'chatResource.download')}
                            title={t($locale, 'chatResource.download')}
                        >
                            <PrototypeIcon name="download" size={15} />
                            <span class="sr-only">{t($locale, 'chatResource.download')}</span>
                        </a>
                    {:else if item.text || item.path}
                        <button
                            type="button"
                            class="file-preview-pill"
                            class:copied
                            aria-label={copied ? t($locale, 'chatInspector.copied') : t($locale, 'chatInspector.copy')}
                            title={copied ? t($locale, 'chatInspector.copied') : t($locale, 'chatInspector.copy')}
                            onclick={() => void copyContent(item)}
                        >
                            <PrototypeIcon name={copied ? 'check' : 'copy'} size={15} />
                            <span class="sr-only">{copied ? t($locale, 'chatInspector.copied') : t($locale, 'chatInspector.copy')}</span>
                        </button>
                    {/if}
                    <button
                        type="button"
                        bind:this={closeBtnEl}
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
                {:else if item.kind === 'video' && item.videoUrl}
                    <div class="file-preview-video-stage">
                        <!-- svelte-ignore a11y_media_has_caption -->
                        <video class="file-preview-video" src={item.videoUrl} controls autoplay playsinline preload="metadata"></video>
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
        background: var(--dialog-scrim);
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
        border: 1px solid var(--dialog-border);
        background: var(--dialog-bg);
        color: var(--content);
        box-shadow: var(--dialog-shadow);
    }

    .file-preview-dialog.is-pdf {
        height: min(86vh, 840px);
    }

    .file-preview-video-stage {
        display: flex;
        align-items: center;
        justify-content: center;
        width: 100%;
        padding: 16px;
        background: #000;
    }

    .file-preview-video {
        max-width: 100%;
        max-height: 72vh;
        border-radius: 8px;
        background: #000;
    }

    .file-preview-header {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 12px;
        padding: 14px 18px;
        border-bottom: 1px solid var(--hairline);
        background: var(--surface-subtle);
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
        color: var(--content);
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }

    .file-preview-subtitle {
        font-size: 0.75rem;
        color: var(--muted);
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
        display: inline-grid;
        place-items: center;
        width: 30px;
        min-width: 30px;
        height: 30px;
        padding: 0;
        border-radius: 999px;
        border: 1px solid transparent;
        background: transparent;
        box-shadow: none;
        color: var(--content);
        text-decoration: none;
        cursor: pointer;
        transition: background-color 140ms ease, color 140ms ease;
    }

    .file-preview-pill:hover,
    .file-preview-pill:focus-visible {
        background: var(--control-hover-bg);
    }

    .file-preview-pill.copied {
        color: var(--success);
    }

    @media (pointer: coarse) {
        .file-preview-pill,
        .file-preview-close-btn {
            width: 44px;
            min-width: 44px;
            height: 44px;
        }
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
        color: var(--muted);
        cursor: pointer;
        transition: background-color 140ms ease, color 140ms ease;
    }

    .file-preview-close-btn:hover:not(:disabled) {
        background: var(--control-hover-bg);
        border-color: transparent;
        color: var(--content);
    }

    .file-preview-body {
        flex: 1 1 auto;
        min-height: 0;
        overflow: auto;
        display: flex;
        flex-direction: column;
        background: var(--surface);
    }

    .file-preview-image-stage {
        flex: 1 1 auto;
        display: flex;
        flex-direction: column;
        align-items: center;
        justify-content: center;
        gap: 12px;
        padding: 24px;
        background: var(--surface-subtle);
        min-height: 240px;
    }

    .file-preview-image {
        max-width: 100%;
        max-height: calc(86vh - 150px);
        object-fit: contain;
        border-radius: 8px;
        box-shadow: var(--shadow-float);
    }

    .file-preview-image.pixel-crisp {
        image-rendering: pixelated;
        min-width: 96px;
        min-height: 96px;
    }

    .file-preview-dims {
        font-size: 0.75rem;
        font-family: var(--font-mono, ui-monospace, SFMono-Regular, Menlo, monospace);
        color: var(--muted);
        padding: 3px 10px;
        border-radius: 999px;
        background: var(--surface);
        border: 1px solid var(--hairline);
    }

    .file-preview-pdf-frame {
        width: 100%;
        height: 100%;
        min-height: 540px;
        border: none;
        background: var(--surface-subtle);
    }

    .file-preview-text {
        flex: 0 0 auto;
        margin: 0;
        padding: 18px 20px;
        font-size: 0.84rem;
        line-height: 1.6;
        font-family: var(--font-mono, ui-monospace, SFMono-Regular, Menlo, monospace);
        color: var(--content);
        white-space: pre-wrap;
        word-break: break-word;
        user-select: text;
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
