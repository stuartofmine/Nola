<script lang="ts">
    import { locale, t } from '../../lib/i18n';

    let {
        formattedError,
        canRetry,
        onretry,
        ondismiss,
        reconnect = false,
        busy = false,
    }: {
        formattedError: string;
        canRetry: boolean;
        onretry: () => void;
        ondismiss?: () => void;
        reconnect?: boolean;
        busy?: boolean;
    } = $props();
</script>

<div class="chat-error-strip" class:host-recovery={reconnect} role="alert" aria-busy={busy}>
    <svg class="chat-error-icon" aria-hidden="true" viewBox="0 0 24 24">
        <circle cx="12" cy="12" r="9" />
        <path d="M12 8v4M12 16h.01" />
    </svg>
    <span class="chat-error-text" title={formattedError}>{formattedError}</span>
    {#if canRetry}
        <button
            type="button"
            class="chat-error-retry"
            onclick={onretry}
            disabled={busy}
        >
            {t($locale, reconnect ? 'settings.connections.host.retry' : 'chatOverview.retry')}
        </button>
    {/if}
    {#if ondismiss}
    <button
        type="button"
        class="chat-error-dismiss"
        title={t($locale, 'shell.dismiss')}
        aria-label={t($locale, 'shell.dismiss')}
        onclick={ondismiss}
    >×</button>
    {/if}
</div>

<style>
    .chat-error-strip {
        display: flex;
        align-items: flex-start;
        gap: 8px;
        padding: 6px 12px;
        background: transparent;
        border: none;
        box-shadow: none;
        color: color-mix(in srgb, var(--danger) 85%, var(--content));
    }
    .chat-error-strip.host-recovery {
        align-items: center;
        color: var(--content);
        background: color-mix(in srgb, #e99a28 10%, transparent);
        border-radius: 12px;
        font-size: 14px;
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
        font-size: 12.5px;
        line-height: 1.4;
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
        font-size: 12.5px;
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
        font-size: 15px;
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
            font-size: 18px;
        }
    }
</style>
