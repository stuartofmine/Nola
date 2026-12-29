<script lang="ts">
    import { onCoreChange } from '../lib/changes';
    import { onMount } from 'svelte';
    import { api, errorMessage } from '../lib/api';
    import { locale, t } from '../lib/i18n';
    import { cleanModelName, formatUnifiedGb } from '../lib/modelAcquisition';

    type LocalModelSnapshot = {
        id: string;
        name?: string;
        displayName?: string;
        runtime?: string;
        engine?: string;
        running?: boolean;
        starting?: boolean;
        status?: string;
        contextWindowTokens?: number;
        estimatedRuntimeBytes?: number;
        parameters?: {
            contextTokens?: number;
        };
    };

    type LocalModelsResponse = {
        models?: LocalModelSnapshot[];
    };

    let activeModel = $state<LocalModelSnapshot | null>(null);
    let open = $state(false);
    let stopping = $state(false);
    let stopError = $state('');
    let anchorEl = $state<HTMLDivElement>();
    let disposed = false;
    let pollTimer: ReturnType<typeof setInterval> | undefined;

    const isStarting = $derived(
        Boolean(activeModel && !activeModel.running && (activeModel.starting || activeModel.status === 'starting')),
    );

    const displayName = $derived(
        activeModel ? activeModel.displayName || cleanModelName(activeModel.name || activeModel.id) : '',
    );

    const shortName = $derived.by(() => {
        if (!displayName) return '';
        return displayName.length > 18 ? displayName.slice(0, 17).trimEnd() + '…' : displayName;
    });

    const engineLabel = $derived.by(() => {
        const raw = (activeModel?.runtime || activeModel?.engine || 'llama.cpp').toLowerCase();
        if (raw === 'mlx') return 'MLX';
        if (raw === 'vllm') return 'vLLM';
        return 'llama.cpp';
    });

    const contextLabel = $derived.by(() => {
        const tokens = activeModel?.parameters?.contextTokens ?? activeModel?.contextWindowTokens;
        if (!tokens || !Number.isFinite(tokens) || tokens <= 0) return '';
        if (tokens >= 1024 && tokens % 1024 === 0) return `${tokens / 1024}K`;
        if (tokens >= 1000) return `${Math.round(tokens / 1024)}K`;
        return tokens.toLocaleString($locale);
    });

    const memoryLabel = $derived(
        activeModel?.estimatedRuntimeBytes && activeModel.estimatedRuntimeBytes > 0
            ? formatUnifiedGb(activeModel.estimatedRuntimeBytes, $locale)
            : '',
    );

    async function refresh() {
        if (disposed) return;
        try {
            const res = await api<LocalModelsResponse>('/api/local-models');
            if (disposed) return;
            const list = res?.models ?? [];
            const found =
                list.find(m => m.running) ??
                list.find(m => m.starting || m.status === 'starting') ??
                null;
            activeModel = found;
            if (!found) {
                open = false;
                stopError = '';
            }
        } catch {
            // Non-fatal background status poll.
        }
    }

    onCoreChange(['models'], refresh, () => stopping);

    async function stopActiveModel() {
        if (!activeModel || stopping) return;
        const targetId = activeModel.id;
        stopping = true;
        stopError = '';
        try {
            await api(`/api/local-models/${encodeURIComponent(targetId)}/stop`, { method: 'POST' });
            if (disposed) return;
            activeModel = null;
            open = false;
            window.dispatchEvent(new CustomEvent('nola:local-model-changed'));
            window.dispatchEvent(new CustomEvent('nola:models-updated'));
        } catch (cause) {
            if (!disposed) {
                stopError = errorMessage(cause);
            }
        } finally {
            if (!disposed) stopping = false;
        }
    }

    function handleWindowClick(event: MouseEvent) {
        if (!open || !anchorEl) return;
        const target = event.target as Node | null;
        if (target && !anchorEl.contains(target)) {
            open = false;
        }
    }

    function handleWindowKeydown(event: KeyboardEvent) {
        if (open && event.key === 'Escape') {
            open = false;
        }
    }

    function startPolling() {
        if (pollTimer !== undefined) return;
        pollTimer = setInterval(() => {
            if (!document.hidden) void refresh();
        }, 10_000);
    }

    function stopPolling() {
        if (pollTimer !== undefined) {
            clearInterval(pollTimer);
            pollTimer = undefined;
        }
    }

    onMount(() => {
        void refresh();
        if (!document.hidden) startPolling();

        const onChanged = () => {
            void refresh();
        };
        const onVisibility = () => {
            if (document.hidden) {
                stopPolling();
            } else {
                void refresh();
                startPolling();
            }
        };

        window.addEventListener('nola:local-model-changed', onChanged);
        window.addEventListener('nola:models-updated', onChanged);
        document.addEventListener('visibilitychange', onVisibility);
        window.addEventListener('click', handleWindowClick, true);
        window.addEventListener('keydown', handleWindowKeydown);

        return () => {
            disposed = true;
            stopPolling();
            window.removeEventListener('nola:local-model-changed', onChanged);
            window.removeEventListener('nola:models-updated', onChanged);
            document.removeEventListener('visibilitychange', onVisibility);
            window.removeEventListener('click', handleWindowClick, true);
            window.removeEventListener('keydown', handleWindowKeydown);
        };
    });
</script>

{#if activeModel}
    <div class="local-model-indicator-anchor" bind:this={anchorEl}>
        <button
            type="button"
            class="local-model-trigger"
            class:active={open}
            data-testid="local-model-status-indicator"
            aria-expanded={open}
            aria-haspopup="dialog"
            title={`${t($locale, isStarting ? 'local.indicator.starting' : 'local.indicator.running')}: ${displayName}`}
            aria-label={`${t($locale, isStarting ? 'local.indicator.starting' : 'local.indicator.running')}: ${displayName}`}
            onclick={() => {
                stopError = '';
                open = !open;
            }}
        >
            <span class="status-dot" class:starting={isStarting} aria-hidden="true"></span>
            <svg class="chip-icon" viewBox="0 0 24 24" aria-hidden="true">
                <rect x="6" y="6" width="12" height="12" rx="2" />
                <path d="M9 2v4M15 2v4M9 18v4M15 18v4M2 9h4M2 15h4M18 9h4M18 15h4" />
            </svg>
            <span class="model-short-name">{shortName}</span>
        </button>

        {#if open}
            <div
                class="local-model-popover"
                role="dialog"
                aria-label={t($locale, isStarting ? 'local.indicator.starting' : 'local.indicator.running')}
                data-testid="local-model-status-popover"
            >
                <div class="popover-head">
                    <span class="status-dot" class:starting={isStarting} aria-hidden="true"></span>
                    <div class="popover-title-group">
                        <strong class="popover-model-name">{displayName}</strong>
                        <span class="popover-status-text">
                            {t($locale, isStarting ? 'local.indicator.starting' : 'local.indicator.running')}
                        </span>
                    </div>
                </div>

                <dl class="popover-meta tabular">
                    <div>
                        <dt>{t($locale, 'local.engine')}</dt>
                        <dd>{engineLabel}</dd>
                    </div>
                    {#if contextLabel}
                        <div>
                            <dt>{t($locale, 'local.context')}</dt>
                            <dd>{contextLabel}</dd>
                        </div>
                    {/if}
                    {#if memoryLabel}
                        <div>
                            <dt>{t($locale, 'local.runtime')}</dt>
                            <dd>{memoryLabel}</dd>
                        </div>
                    {/if}
                </dl>

                {#if stopError}
                    <p class="popover-error" role="alert">{stopError}</p>
                {/if}

                <div class="popover-actions">
                    <button
                        type="button"
                        class="stop-local-btn"
                        data-testid="local-model-stop-btn"
                        disabled={stopping}
                        onclick={() => void stopActiveModel()}
                    >
                        {t($locale, stopping ? 'local.indicator.stopping' : 'local.indicator.stopModel')}
                    </button>
                    <a
                        class="open-models-link"
                        href="/models?tab=local"
                        onclick={() => {
                            open = false;
                        }}
                    >
                        {t($locale, 'local.indicator.openModels')}
                    </a>
                </div>
            </div>
        {/if}
    </div>
{/if}

<style>
    .local-model-indicator-anchor {
        position: relative;
        display: inline-flex;
        align-items: center;
    }

    .local-model-trigger {
        display: inline-flex;
        align-items: center;
        gap: 6px;
        height: 30px;
        min-height: 30px;
        padding: 0 10px;
        border-radius: 999px;
        border: 1px solid var(--border);
        background: var(--surface);
        color: var(--content);
        font-size: var(--text-caption);
        font-weight: 500;
        cursor: pointer;
        white-space: nowrap;
        max-width: 190px;
        transition: background 140ms ease, border-color 140ms ease;
    }

    .local-model-trigger:hover,
    .local-model-trigger.active {
        background: var(--hover, var(--panel));
        border-color: var(--glass-rim, var(--border));
    }

    .status-dot {
        width: 7px;
        height: 7px;
        border-radius: 999px;
        background: var(--success, #22c55e);
        flex: none;
    }

    .status-dot.starting {
        background: var(--warning, #f59e0b);
        animation: local-model-pulse 1.3s ease-in-out infinite;
    }

    .chip-icon {
        width: 14px;
        height: 14px;
        flex: none;
        fill: none;
        stroke: currentColor;
        stroke-width: 1.8;
        stroke-linecap: round;
        stroke-linejoin: round;
        opacity: 0.85;
    }

    .model-short-name {
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }

    .local-model-popover {
        position: absolute;
        top: calc(100% + 8px);
        right: 0;
        z-index: 60;
        width: 280px;
        max-width: calc(100vw - 24px);
        padding: 14px;
        border-radius: 14px;
        border: 1px solid var(--glass-rim, var(--border));
        background: var(--surface);
        color: var(--content);
        box-shadow: 0 12px 32px rgba(0, 0, 0, 0.16);
        display: grid;
        gap: 12px;
    }

    .popover-head {
        display: flex;
        align-items: flex-start;
        gap: 9px;
    }

    .popover-head .status-dot {
        margin-top: 5px;
    }

    .popover-title-group {
        display: grid;
        gap: 2px;
        min-width: 0;
    }

    .popover-model-name {
        font-size: var(--text-detail);
        font-weight: 600;
        overflow-wrap: anywhere;
    }

    .popover-status-text {
        font-size: var(--text-caption);
        color: var(--muted);
    }

    .popover-meta {
        display: grid;
        gap: 6px;
        margin: 0;
        padding: 10px 0;
        border-top: 1px solid var(--border);
        border-bottom: 1px solid var(--border);
        font-size: var(--text-caption);
    }

    .popover-meta div {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 10px;
    }

    .popover-meta dt {
        color: var(--muted);
    }

    .popover-meta dd {
        margin: 0;
        font-weight: 550;
        color: var(--content);
    }

    .tabular {
        font-variant-numeric: tabular-nums;
    }

    .popover-error {
        margin: 0;
        font-size: var(--text-caption);
        color: var(--danger);
        overflow-wrap: anywhere;
    }

    .popover-actions {
        display: grid;
        gap: 8px;
    }

    .stop-local-btn {
        width: 100%;
        min-height: 34px;
        border-radius: 9px;
        border: 1px solid color-mix(in srgb, var(--danger) 45%, var(--border));
        background: color-mix(in srgb, var(--danger) 10%, transparent);
        color: var(--danger-button-text, var(--danger));
        font-size: var(--text-detail);
        font-weight: 600;
        cursor: pointer;
    }

    .stop-local-btn:hover:enabled {
        background: color-mix(in srgb, var(--danger) 18%, transparent);
    }

    .open-models-link {
        display: flex;
        align-items: center;
        justify-content: center;
        min-height: 32px;
        border-radius: 9px;
        font-size: var(--text-detail);
        color: var(--muted);
        text-decoration: none;
    }

    .open-models-link:hover,
    .open-models-link:focus-visible {
        background: var(--hover, var(--panel));
        color: var(--content);
    }

    @keyframes local-model-pulse {
        0%, 100% { opacity: 1; }
        50% { opacity: 0.35; }
    }

    @media (max-width: 900px) {
        .model-short-name {
            display: none;
        }
        .local-model-trigger {
            padding: 0 8px;
        }
    }
</style>
