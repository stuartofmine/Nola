<script lang="ts">
    import { locale, t } from '../../lib/i18n';
    import type {
        V2ExecutionBackendUsageItem,
        V2ModelChoice,
        V2ReasoningEffort,
    } from '../../lib/v2Chat';

    let {
        executionBackend = 'nola',
        externalModelId = '',
        selectedNolaModelId = '',
        reasoningEffort = 'automatic',
        nolaModels = [],
        externalBackends = [],
        disabled = false,
        onSelectExecutionBackend,
        onSelectNolaModel,
        onSelectExternalModel,
        onSelectReasoningEffort,
        onConfigureModels,
    }: {
        executionBackend?: string;
        externalModelId?: string;
        selectedNolaModelId?: string;
        reasoningEffort?: V2ReasoningEffort;
        nolaModels?: V2ModelChoice[];
        externalBackends?: V2ExecutionBackendUsageItem[];
        disabled?: boolean;
        onSelectExecutionBackend: (backendId: string) => void;
        onSelectNolaModel: (modelId: string) => void;
        onSelectExternalModel: (modelId: string) => void;
        onSelectReasoningEffort: (effort: V2ReasoningEffort) => void;
        onConfigureModels?: () => void;
    } = $props();

    const MAX_VISIBLE_EXTERNAL_MODELS = 60;
    let open = $state(false);
    let externalModelQuery = $state('');
    let containerEl = $state<HTMLDivElement>();
    let triggerEl = $state<HTMLButtonElement>();
    let popoverEl = $state<HTMLDivElement>();
    let popoverStyle = $state('');

    $effect(() => {
        executionBackend;
        if (!open) externalModelQuery = '';
    });

    function portalToBody(node: HTMLElement) {
        if (typeof document !== 'undefined') {
            document.body.appendChild(node);
        }
        return {
            destroy() {
                node.remove();
            },
        };
    }

    function toggleOpen() {
        if (disabled) return;
        if (!open && triggerEl && typeof window !== 'undefined') {
            const rect = triggerEl.getBoundingClientRect();
            const popWidth = Math.min(340, window.innerWidth - 24);
            const preferredLeft = rect.right - popWidth;
            const left = Math.max(12, Math.min(preferredLeft, window.innerWidth - popWidth - 12));
            const below = rect.top < window.innerHeight - rect.bottom;
            const edge = below ? rect.bottom : window.innerHeight - rect.top;
            const gap = Math.round(edge + 8);
            popoverStyle = `left:${Math.round(left)}px;${below ? 'top' : 'bottom'}:${gap}px;width:${Math.round(popWidth)}px;max-height:calc(100dvh - ${gap + 12}px);transform-origin:${below ? 'top' : 'bottom'} center;`;
        }
        open = !open;
    }

    const isExternal = $derived(executionBackend !== 'nola' && executionBackend.trim() !== '');
    const activeExternal = $derived(
        isExternal ? externalBackends.find(b => b.id === executionBackend) ?? null : null,
    );
    const showExternalSearch = $derived((activeExternal?.models?.length ?? 0) > 8);
    const filteredExternalModels = $derived.by(() => {
        const list = activeExternal?.models ?? [];
        const q = externalModelQuery.trim().toLowerCase();
        if (!q) return list;
        return list.filter(m => m.id.toLowerCase().includes(q) || m.display_name.toLowerCase().includes(q));
    });
    const visibleExternalModels = $derived(filteredExternalModels.slice(0, MAX_VISIBLE_EXTERNAL_MODELS));

    const activeModelLabel = $derived.by(() => {
        if (isExternal) {
            if (externalModelId) {
                return (
                    activeExternal?.models?.find(m => m.id === externalModelId)?.display_name ??
                    externalModelId
                );
            }
            const defId = activeExternal?.default_model_id;
            if (defId) {
                return activeExternal?.models?.find(m => m.id === defId)?.display_name ?? defId;
            }
            return t($locale, 'chatSession.autoModel');
        }
        if (selectedNolaModelId) {
            return (
                nolaModels.find(m => m.id === selectedNolaModelId)?.displayName ??
                selectedNolaModelId
            );
        }
        return (
            nolaModels.find(m => m.selected)?.displayName ?? t($locale, 'chatSession.autoModel')
        );
    });

    const availableEfforts = $derived.by<V2ReasoningEffort[]>(() => {
        if (isExternal) {
            const matchedModel = externalModelId
                ? activeExternal?.models?.find(m => m.id === externalModelId)
                : activeExternal?.models?.find(m => m.id === activeExternal?.default_model_id) ??
                  activeExternal?.models?.[0];
            const raw = matchedModel?.reasoning_efforts ?? [];
            const valid = raw.filter(
                (e): e is V2ReasoningEffort =>
                    e === 'none' ||
                    e === 'minimal' ||
                    e === 'low' ||
                    e === 'medium' ||
                    e === 'high' ||
                    e === 'xhigh' ||
                    e === 'max' ||
                    e === 'ultra',
            );
            return valid.length ? valid : ['low', 'medium', 'high'];
        }
        const nolaModel = selectedNolaModelId
            ? nolaModels.find(m => m.id === selectedNolaModelId)
            : nolaModels.find(m => m.selected);
        const raw = nolaModel?.efforts ?? [];
        const valid = raw.filter(
            (e): e is V2ReasoningEffort =>
                e === 'none' ||
                e === 'minimal' ||
                e === 'low' ||
                e === 'medium' ||
                e === 'high' ||
                e === 'xhigh' ||
                e === 'max' ||
                e === 'ultra',
        );
        return valid.length ? valid : ['none', 'low', 'medium', 'high'];
    });

    const defaultEffortHint = $derived.by(() => {
        if (!isExternal) return '';
        const matchedModel = externalModelId
            ? activeExternal?.models?.find(m => m.id === externalModelId)
            : activeExternal?.models?.find(m => m.id === activeExternal?.default_model_id);
        return activeExternal?.default_reasoning_effort || matchedModel?.default_reasoning_effort || '';
    });

    function effortLabel(level: V2ReasoningEffort): string {
        if (level === 'automatic') {
            const base = t($locale, 'chatSession.automatic');
            return defaultEffortHint ? `${base} (${defaultEffortHint})` : base;
        }
        if (level === 'none') return t($locale, 'chatSession.none');
        if (level === 'minimal') return t($locale, 'chatSession.minimal');
        if (level === 'low') return t($locale, 'chatSession.low');
        if (level === 'medium') return t($locale, 'chatSession.medium');
        if (level === 'high') return t($locale, 'chatSession.high');
        if (level === 'xhigh') return t($locale, 'chatSession.xhigh');
        if (level === 'max') return t($locale, 'chatSession.max');
        return level;
    }

    function formatContextK(tokens?: number | null): string {
        if (!tokens || tokens <= 0) return '';
        if (tokens >= 1_000_000) return `${(tokens / 1_000_000).toFixed(tokens % 1_000_000 === 0 ? 0 : 1)}M`;
        return `${Math.round(tokens / 1000)}k`;
    }

    function handleWindowPointerDown(event: PointerEvent) {
        if (!open) return;
        const target = event.target as Node | null;
        if (target && (containerEl?.contains(target) || popoverEl?.contains(target))) return;
        open = false;
    }

    function handleWindowKeyDown(event: KeyboardEvent) {
        if (open && event.key === 'Escape') {
            open = false;
        }
    }
</script>

<svelte:window onpointerdown={handleWindowPointerDown} onkeydown={handleWindowKeyDown} />

<div
    class="runtime-picker-wrap"
    bind:this={containerEl}
    data-backend={isExternal ? executionBackend : undefined}
>
    <button
        type="button"
        class="runtime-pill-trigger"
        bind:this={triggerEl}
        data-external={isExternal || undefined}
        data-open={open || undefined}
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-label={t($locale, 'chatSession.model')}
        title={isExternal ? `${activeExternal?.display_name ?? executionBackend} · ${activeModelLabel}` : activeModelLabel}
        {disabled}
        onclick={toggleOpen}
    >
        {#if isExternal}
            <span class="runtime-live-dot" aria-hidden="true"></span>
            <strong class="runtime-engine-name">{activeExternal?.display_name ?? executionBackend}</strong>
            <span class="runtime-sep" aria-hidden="true">·</span>
        {/if}
        <span class="runtime-model-name">{activeModelLabel}</span>
        {#if reasoningEffort !== 'automatic'}
            <span class="runtime-effort-badge">{effortLabel(reasoningEffort)}</span>
        {/if}
        <svg class="runtime-caret" data-open={open || undefined} width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="m6 9 6 6 6-6" />
        </svg>
    </button>

    {#if open}
        <div
            class="runtime-popover"
            bind:this={popoverEl}
            use:portalToBody
            data-backend={isExternal ? executionBackend : undefined}
            style={popoverStyle}
            role="dialog"
            aria-label={t($locale, 'chatSession.model')}
        >
            {#if externalBackends.length > 0}
                <div class="runtime-section">
                    <div class="engine-strip" role="tablist" aria-label={t($locale, 'chatInspector.attributionExternalAgent')}>
                        <button
                            type="button"
                            role="tab"
                            class="engine-chip"
                            aria-selected={!isExternal}
                            data-active={!isExternal || undefined}
                            onclick={() => onSelectExecutionBackend('nola')}
                        >
                            <span>Nola</span>
                        </button>
                        {#each externalBackends as backend (backend.id)}
                            <button
                                type="button"
                                role="tab"
                                class="engine-chip"
                                aria-selected={executionBackend === backend.id}
                                data-active={executionBackend === backend.id || undefined}
                                disabled={!backend.available}
                                onclick={() => onSelectExecutionBackend(backend.id)}
                            >
                                {#if backend.available}
                                    <span class="chip-dot" aria-hidden="true"></span>
                                {/if}
                                <span>{backend.display_name}</span>
                                {#if typeof backend.usage_quota?.remaining_percent === 'number'}
                                    <span class="chip-quota tabular">{backend.usage_quota.remaining_percent}%</span>
                                {/if}
                            </button>
                        {/each}
                    </div>
                </div>
            {/if}

            <div class="runtime-section">
                <div class="runtime-section-label">{t($locale, 'chatSession.model')}</div>
                {#if isExternal && showExternalSearch}
                    <input
                        type="search"
                        class="runtime-model-search"
                        bind:value={externalModelQuery}
                        placeholder={t($locale, 'models.searchPlaceholder')}
                        aria-label={t($locale, 'models.searchPlaceholder')}
                    />
                {/if}
                <div class="runtime-model-list">
                    {#if isExternal}
                        {#if !externalModelQuery.trim()}
                            <button
                                type="button"
                                class="runtime-model-option"
                                data-selected={!externalModelId || undefined}
                                onclick={() => { onSelectExternalModel(''); open = false; }}
                            >
                                <span>{t($locale, 'chatSession.autoModel')}</span>
                                {#if activeExternal?.default_model_id}
                                    <span class="opt-meta">{activeExternal.default_model_id}</span>
                                {/if}
                            </button>
                        {/if}
                        {#each visibleExternalModels as m (m.id)}
                            <button
                                type="button"
                                class="runtime-model-option"
                                data-selected={externalModelId === m.id || undefined}
                                onclick={() => { onSelectExternalModel(m.id); open = false; }}
                            >
                                <span>{m.display_name}</span>
                                {#if formatContextK(m.context_window)}
                                    <span class="opt-meta tabular">{formatContextK(m.context_window)}</span>
                                {/if}
                            </button>
                        {/each}
                        {#if filteredExternalModels.length > MAX_VISIBLE_EXTERNAL_MODELS}
                            <div class="runtime-model-count tabular">
                                {t($locale, 'models.searchShowing', { shown: visibleExternalModels.length, total: filteredExternalModels.length })}
                            </div>
                        {/if}
                    {:else}
                        {#if nolaModels.length}
                            <button
                                type="button"
                                class="runtime-model-option"
                                data-selected={!selectedNolaModelId || undefined}
                                onclick={() => { onSelectNolaModel(''); open = false; }}
                            >
                                <span>{t($locale, 'chatSession.autoModel')}</span>
                            </button>
                            {#each nolaModels as choice (choice.id)}
                                <button
                                    type="button"
                                    class="runtime-model-option"
                                    data-selected={selectedNolaModelId === choice.id || undefined}
                                    onclick={() => { onSelectNolaModel(choice.id); open = false; }}
                                >
                                    <span>{choice.displayName}</span>
                                </button>
                            {/each}
                        {:else if onConfigureModels}
                            <button
                                type="button"
                                class="runtime-model-option"
                                onclick={() => { open = false; onConfigureModels?.(); }}
                            >
                                <span>{t($locale, 'chatSession.configureModel')}</span>
                            </button>
                        {/if}
                    {/if}
                </div>
            </div>

            <div class="runtime-section">
                <div class="runtime-section-label">{t($locale, 'chatSession.reasoning')}</div>
                <div class="runtime-effort-pills">
                    <button
                        type="button"
                        class="effort-pill"
                        data-active={reasoningEffort === 'automatic' || undefined}
                        onclick={() => onSelectReasoningEffort('automatic')}
                    >
                        {effortLabel('automatic')}
                    </button>
                    {#each availableEfforts as level (level)}
                        <button
                            type="button"
                            class="effort-pill"
                            data-active={reasoningEffort === level || undefined}
                            onclick={() => onSelectReasoningEffort(level)}
                        >
                            {effortLabel(level)}
                        </button>
                    {/each}
                </div>
            </div>
        </div>
    {/if}
</div>

<style>
    .runtime-picker-wrap { position: relative; display: inline-flex; align-items: center; }
    .runtime-picker-wrap[data-backend],
    .runtime-popover[data-backend],
    .runtime-picker-wrap[data-backend='codex'],
    .runtime-popover[data-backend='codex'] { --runtime-tone: #0d9488; }
    .runtime-picker-wrap[data-backend='claude_code'],
    .runtime-popover[data-backend='claude_code'] { --runtime-tone: #c96442; }
    .runtime-picker-wrap[data-backend='antigravity'],
    .runtime-popover[data-backend='antigravity'] { --runtime-tone: #4f46e5; }
    .runtime-picker-wrap[data-backend='opencode'],
    .runtime-popover[data-backend='opencode'] { --runtime-tone: #6366f1; }
    :global(:root[data-appearance='dark']) .runtime-picker-wrap[data-backend],
    :global(:root[data-appearance='dark']) .runtime-popover[data-backend],
    :global(:root[data-appearance='dark']) .runtime-picker-wrap[data-backend='codex'],
    :global(:root[data-appearance='dark']) .runtime-popover[data-backend='codex'] { --runtime-tone: #2dd4bf; }
    :global(:root[data-appearance='dark']) .runtime-picker-wrap[data-backend='claude_code'],
    :global(:root[data-appearance='dark']) .runtime-popover[data-backend='claude_code'] { --runtime-tone: #e88b68; }
    :global(:root[data-appearance='dark']) .runtime-picker-wrap[data-backend='antigravity'],
    :global(:root[data-appearance='dark']) .runtime-popover[data-backend='antigravity'] { --runtime-tone: #818cf8; }
    :global(:root[data-appearance='dark']) .runtime-picker-wrap[data-backend='opencode'],
    :global(:root[data-appearance='dark']) .runtime-popover[data-backend='opencode'] { --runtime-tone: #a5b4fc; }
    @media (prefers-color-scheme: dark) {
        :global(:root:not([data-appearance='light'])) .runtime-picker-wrap[data-backend],
        :global(:root:not([data-appearance='light'])) .runtime-popover[data-backend],
        :global(:root:not([data-appearance='light'])) .runtime-picker-wrap[data-backend='codex'],
        :global(:root:not([data-appearance='light'])) .runtime-popover[data-backend='codex'] { --runtime-tone: #2dd4bf; }
        :global(:root:not([data-appearance='light'])) .runtime-picker-wrap[data-backend='claude_code'],
        :global(:root:not([data-appearance='light'])) .runtime-popover[data-backend='claude_code'] { --runtime-tone: #e88b68; }
        :global(:root:not([data-appearance='light'])) .runtime-picker-wrap[data-backend='antigravity'],
        :global(:root:not([data-appearance='light'])) .runtime-popover[data-backend='antigravity'] { --runtime-tone: #818cf8; }
        :global(:root:not([data-appearance='light'])) .runtime-picker-wrap[data-backend='opencode'],
        :global(:root:not([data-appearance='light'])) .runtime-popover[data-backend='opencode'] { --runtime-tone: #a5b4fc; }
    }
    @media (max-width: 600px) {
        /* Let the model name truncate before wrapping the permission picker. */
        .runtime-picker-wrap { flex: 1 1 84px; min-width: 0; }
    }
    .runtime-pill-trigger {
        display: inline-flex;
        align-items: center;
        gap: 5px;
        height: 30px;
        min-height: 30px;
        max-width: 184px;
        overflow: hidden;
        padding: 0 11px;
        border-radius: 999px;
        border: 1px solid transparent;
        background: var(--composer-pill-bg);
        color: var(--content);
        font-size: 12px;
        font-weight: 500;
        cursor: pointer;
        transition:
            border-color 160ms ease,
            background-color 160ms ease,
            transform 140ms cubic-bezier(0.22, 1, 0.36, 1);
    }
    @media (pointer: coarse) {
        .runtime-pill-trigger {
            min-width: 44px;
            min-height: 44px;
        }
    }
    .runtime-pill-trigger:hover:not(:disabled) {
        background: var(--composer-pill-hover-bg);
        border-color: var(--glass-rim);
    }
    .runtime-pill-trigger[data-external] {
        border-color: color-mix(in srgb, var(--runtime-tone, #0d9488) 34%, var(--glass-rim));
        background: color-mix(in srgb, var(--runtime-tone, #0d9488) 9%, var(--surface));
    }
    .runtime-live-dot {
        width: 6px;
        height: 6px;
        border-radius: 999px;
        background: var(--runtime-tone, #0d9488);
        flex: none;
        animation: runtimePulse 2.4s ease-in-out infinite;
    }
    .runtime-engine-name { font-weight: 600; color: var(--runtime-tone, #0d9488); min-width: 0; max-width: 84px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .runtime-sep { color: var(--muted); flex: none; }
    .runtime-model-name { min-width: 0; max-width: 108px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .runtime-effort-badge {
        font-size: .7rem;
        padding: 1px 6px;
        border-radius: 999px;
        background: color-mix(in srgb, var(--runtime-tone, var(--accent)) 14%, transparent);
        color: var(--runtime-tone, var(--accent));
        font-weight: 600;
        white-space: nowrap;
    }
    .runtime-caret {
        flex: none;
        color: var(--muted);
        transition: transform 200ms cubic-bezier(0.22, 1, 0.36, 1);
    }
    .runtime-caret[data-open] { transform: rotate(180deg); }
    .runtime-popover {
        overflow-y: auto;
        overscroll-behavior: contain;
        position: fixed;
        z-index: 1000;
        display: grid;
        gap: 12px;
        padding: 14px;
        border-radius: 16px;
        border: 1px solid var(--glass-rim);
        background: var(--surface);
        box-shadow: 0 18px 42px -14px rgba(15, 23, 42, 0.24), var(--glass-inset-highlight);
        transform-origin: bottom right;
        animation: runtimePopoverIn 210ms cubic-bezier(0.22, 1, 0.36, 1) both;
    }
    .runtime-section { display: grid; gap: 6px; }
    .runtime-section-label { font-size: .72rem; font-weight: 600; color: var(--muted); letter-spacing: .01em; }
    .engine-strip { display: flex; flex-wrap: wrap; gap: 5px; }
    .engine-chip {
        display: inline-flex;
        align-items: center;
        gap: 5px;
        padding: 4px 10px;
        min-height: 28px;
        border-radius: 999px;
        border: 1px solid var(--glass-rim);
        background: color-mix(in srgb, var(--border) 22%, transparent);
        color: var(--content);
        font-size: .78rem;
        cursor: pointer;
        transition: background-color 160ms ease, border-color 160ms ease, color 160ms ease;
    }
    .engine-chip[data-active] {
        border-color: color-mix(in srgb, var(--runtime-tone, var(--accent)) 45%, transparent);
        background: color-mix(in srgb, var(--runtime-tone, var(--accent)) 14%, transparent);
        color: var(--runtime-tone, var(--accent));
        font-weight: 600;
    }
    .engine-chip:disabled { opacity: .45; cursor: not-allowed; }
    .chip-dot { width: 5px; height: 5px; border-radius: 999px; background: var(--attr-external-accent, #0d9488); }
    .chip-quota { font-size: .7rem; color: var(--muted); }
    .runtime-model-search {
        width: 100%;
        min-height: 30px;
        padding: 4px 10px;
        border-radius: 9px;
        border: 1px solid var(--border);
        background: var(--input-bg, var(--canvas));
        color: var(--content);
        font-size: .78rem;
        box-sizing: border-box;
    }
    .runtime-model-list { display: grid; gap: 4px; max-height: 196px; overflow-y: auto; }
    .runtime-model-count { padding: 4px 8px 2px; font-size: .72rem; color: var(--muted); }
    .runtime-model-option {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 8px;
        width: 100%;
        padding: 7px 10px;
        border-radius: 10px;
        border: 1px solid transparent;
        background: transparent;
        color: var(--content);
        font-size: .8125rem;
        text-align: left;
        cursor: pointer;
        transition: background-color 140ms ease, border-color 140ms ease;
    }
    .runtime-model-option:hover { background: color-mix(in srgb, var(--border) 32%, transparent); }
    .runtime-model-option[data-selected] {
        border-color: color-mix(in srgb, var(--runtime-tone, var(--accent)) 35%, transparent);
        background: color-mix(in srgb, var(--runtime-tone, var(--accent)) 10%, transparent);
        font-weight: 600;
    }
    .opt-meta { font-size: .72rem; color: var(--muted); font-family: var(--font-mono, ui-monospace, monospace); }
    .runtime-effort-pills { display: flex; flex-wrap: wrap; gap: 5px; }
    .effort-pill {
        padding: 4px 10px;
        min-height: 26px;
        border-radius: 999px;
        border: 1px solid var(--glass-rim);
        background: color-mix(in srgb, var(--border) 22%, transparent);
        color: var(--muted);
        font-size: .75rem;
        cursor: pointer;
        transition: background-color 160ms ease, color 160ms ease, border-color 160ms ease;
    }
    .effort-pill[data-active] {
        border-color: color-mix(in srgb, var(--runtime-tone, var(--accent)) 45%, transparent);
        background: color-mix(in srgb, var(--runtime-tone, var(--accent)) 14%, transparent);
        color: var(--runtime-tone, var(--accent));
        font-weight: 600;
    }
    .tabular { font-variant-numeric: tabular-nums; }
    @keyframes runtimePopoverIn {
        from { opacity: 0; transform: translateY(6px) scale(0.97); }
        to { opacity: 1; transform: translateY(0) scale(1); }
    }
    @keyframes runtimePulse {
        0%, 100% { opacity: 1; transform: scale(1); }
        50% { opacity: 0.45; transform: scale(0.82); }
    }
</style>
