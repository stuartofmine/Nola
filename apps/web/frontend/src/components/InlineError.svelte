<script lang="ts">
    import PrototypeIcon from './PrototypeIcon.svelte';
    import { locale, t } from '../lib/i18n';

    let {
        formattedError,
        canRetry,
        onretry,
        secondaryLabel = '',
        onsecondary,
        ondismiss,
        reload = false,
        reconnect = false,
        busy = false,
    }: {
        formattedError: string;
        canRetry: boolean;
        onretry: () => void;
        secondaryLabel?: string;
        onsecondary?: () => void;
        ondismiss?: () => void;
        reload?: boolean;
        reconnect?: boolean;
        busy?: boolean;
    } = $props();
</script>

<div class="inline-error" class:chat-error-strip={!reload} class:host-recovery={reconnect} class:read-error={reload} role="alert" aria-busy={busy}>
    <svg class="chat-error-icon" aria-hidden="true" viewBox="0 0 24 24">
        <circle cx="12" cy="12" r="9" />
        <path d="M12 8v4M12 16h.01" />
    </svg>
    <span class="chat-error-text" title={formattedError}>{formattedError}</span>
    {#if secondaryLabel && onsecondary}
        <button
            type="button"
            class="chat-error-retry chat-error-action"
            onclick={onsecondary}
            disabled={busy}
        >
            {secondaryLabel}
        </button>
    {/if}
    {#if canRetry}
        <button
            type="button"
            class="chat-error-retry"
            onclick={onretry}
            disabled={busy}
        >
            {t($locale, reload ? 'models.reload' : reconnect ? 'settings.connections.host.retry' : 'chatOverview.retry')}
        </button>
    {/if}
    {#if ondismiss}
    <button
        type="button"
        class="chat-error-dismiss"
        title={t($locale, 'shell.dismiss')}
        aria-label={t($locale, 'shell.dismiss')}
        onclick={ondismiss}
    ><PrototypeIcon name="close" size={13} /></button>
    {/if}
</div>

<style>
    .inline-error {
        display: flex;
        align-items: flex-start;
        gap: 8px;
        padding: 6px 12px;
        background: transparent;
        border: none;
        box-shadow: none;
        color: color-mix(in srgb, var(--danger) 85%, var(--content));
    }
    .inline-error.host-recovery {
        align-items: center;
        color: var(--content);
        background: color-mix(in srgb, #e99a28 10%, transparent);
        border-radius: 12px;
        font-size: var(--text-panel);
        line-height: 1.45;
    }
    .host-recovery .chat-error-icon { stroke: var(--content); margin-top: 0; }
    .host-recovery .chat-error-retry { color: var(--content); font-weight: 600; min-height: 32px; }
    .host-recovery .chat-error-retry:disabled { opacity: 0.6; cursor: progress; }
    .chat-error-icon {
        flex: none;
        width: 14px;
        height: 14px;
        margin-top: 2px;
        fill: none;
        stroke: color-mix(in srgb, var(--danger) 78%, var(--muted));
        stroke-width: 1.9;
        stroke-linecap: round;
        stroke-linejoin: round;
    }
    .chat-error-text {
        flex: 1;
        min-width: 0;
        white-space: normal;
        overflow-wrap: anywhere;
        font-size: .875rem;
        line-height: 1.5;
        text-wrap: pretty;
    }
    .chat-error-retry {
        flex: none;
        padding: 0 2px;
        min-width: 0;
        min-height: 0;
        border: none;
        box-shadow: none;
        background: transparent;
        color: color-mix(in srgb, var(--danger) 88%, var(--content));
        font-size: .875rem;
        font-weight: 500;
        line-height: 1.4;
        text-decoration: underline;
        text-underline-offset: 2px;
        cursor: pointer;
    }
    .chat-error-retry:hover:not(:disabled),
    .chat-error-retry:active:not(:disabled) {
        color: var(--danger);
        background: transparent;
        border-color: transparent;
    }
    .chat-error-dismiss {
        flex: none;
        display: inline-grid;
        place-items: center;
        width: 20px;
        height: 20px;
        min-width: 20px;
        min-height: 20px;
        padding: 0;
        border: 0;
        border-radius: 4px;
        box-shadow: none;
        background: transparent;
        color: var(--muted);
        font-size: var(--text-section);
        line-height: 1;
        cursor: pointer;
    }
    .chat-error-dismiss:hover:not(:disabled),
    .chat-error-dismiss:active:not(:disabled) {
        color: var(--content);
        background: color-mix(in srgb, var(--danger) 10%, transparent);
        border-color: transparent;
    }
    @media (pointer: coarse), (max-width: 760px) {
        .chat-error-retry {
            display: inline-flex;
            align-items: center;
            min-height: 44px;
            padding: 8px 10px;
        }
        .chat-error-dismiss {
            width: 44px;
            height: 44px;
            min-width: 44px;
            min-height: 44px;
            font-size: 1.125rem;
        }
    }
    .inline-error.read-error {
        align-items: center;
        gap: 10px;
        padding: 10px 14px;
        border: 1px solid var(--glass-rim);
        border-radius: var(--radius-card);
        background: var(--surface);
        color: var(--content);
        font-size: .9375rem;
        line-height: 1.5;
    }
    .read-error .chat-error-icon { width: 1.2em; height: 1.2em; stroke: var(--warning); margin: 0; }
    .read-error .chat-error-text { font-size: inherit; }
    .read-error .chat-error-retry {
        padding: 0 6px;
        color: var(--content);
        font: inherit;
        font-weight: 600;
        max-width: 42%;
        overflow-wrap: anywhere;
        min-height: 36px;
        text-underline-offset: .25em;
    }
    .read-error .chat-error-retry:hover:not(:disabled) { color: var(--content); text-decoration-thickness: 2px; }
    .read-error .chat-error-retry:disabled { cursor: progress; opacity: .62; }
    @media (pointer: coarse), (max-width: 760px) {
        .read-error .chat-error-retry { min-height: 44px; }
    }
</style>
