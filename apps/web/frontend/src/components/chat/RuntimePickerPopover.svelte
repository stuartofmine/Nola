<script lang="ts">
    import { tick } from 'svelte';
    import { trackPopoverPosition } from '../../lib/anchoredPopover';
    import PrototypeIcon from '../PrototypeIcon.svelte';
    import { locale, t } from '../../lib/i18n';
    import type { V2ExecutionBackendUsageItem, V2ModelChoice, V2ReasoningEffort } from '../../lib/v2Chat';

    const MAX_VISIBLE_EXTERNAL_MODELS = 60;
    const VALID_EFFORTS: ReadonlySet<string> = new Set(['none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max', 'ultra']);
    const EFFORT_KEYS: Partial<Record<V2ReasoningEffort, string>> = {
        none: 'chatSession.none', minimal: 'chatSession.minimal', low: 'chatSession.low',
        medium: 'chatSession.medium', high: 'chatSession.high', xhigh: 'chatSession.xhigh', max: 'chatSession.max',
    };

    let {
        executionBackend = 'nola', externalModelId = '', selectedNolaModelId = '',
        reasoningEffort = 'automatic', nolaModels = [], externalBackends = [], disabled = false,
        enabledExternalModelIds = {}, needsModel = false,
        onSelectExecutionBackend, onSelectNolaModel, onSelectExternalModel, onSelectExternalBackendAndModel, onSelectReasoningEffort, onConfigureModels,
    }: {
        executionBackend?: string; externalModelId?: string; selectedNolaModelId?: string;
        reasoningEffort?: V2ReasoningEffort; nolaModels?: V2ModelChoice[];
        externalBackends?: V2ExecutionBackendUsageItem[]; disabled?: boolean;
        enabledExternalModelIds?: Record<string, string[]>;
        needsModel?: boolean;
        onSelectExecutionBackend: (backendId: string) => void;
        onSelectNolaModel: (modelId: string) => void;
        onSelectExternalModel: (modelId: string) => void;
        onSelectExternalBackendAndModel?: (backendId: string, modelId: string) => void;
        onSelectReasoningEffort: (effort: V2ReasoningEffort) => void;
        onConfigureModels?: () => void;
    } = $props();

    let open = $state(false);
    let externalModelQuery = $state('');
    let containerEl = $state<HTMLDivElement>();
    let triggerEl = $state<HTMLButtonElement>();
    let popoverEl = $state<HTMLDivElement>();
    $effect(() => {
        executionBackend;
        if (!open) externalModelQuery = '';
    });

    function portalToBody(node: HTMLElement) {
        document.body.appendChild(node);
        function place() {
            if (!triggerEl || !open) return;
            const rect = triggerEl.getBoundingClientRect();
            const viewport = window.visualViewport;
            const left = viewport?.offsetLeft ?? 0;
            const top = viewport?.offsetTop ?? 0;
            const width = viewport?.width ?? window.innerWidth;
            const bottom = top + (viewport?.height ?? window.innerHeight);
            const popupWidth = Math.min(340, width - 24);
            const x = Math.max(left + 12, Math.min(rect.right - popupWidth, left + width - popupWidth - 12));
            const above = Math.max(0, rect.top - top - 20);
            const below = Math.max(0, bottom - rect.bottom - 20);
            const upward = above >= below;
            node.style.width = popupWidth + 'px';
            node.style.left = x + 'px';
            node.style.maxHeight = Math.max(44, upward ? above : below) + 'px';
            node.style.top = upward ? 'auto' : Math.max(top + 12, rect.bottom + 8) + 'px';
            node.style.bottom = upward ? window.innerHeight - Math.min(bottom - 12, rect.top - 8) + 'px' : 'auto';
            node.style.transformOrigin = upward ? 'bottom center' : 'top center';
        }
        place();
        const stopTracking = trackPopoverPosition(place, node);
        return { destroy() { stopTracking(); node.remove(); } };
    }

    async function toggleOpen(event: MouseEvent) {
        if (disabled) return;
        open = !open;
        if (open && event.detail === 0) {
            await tick();
            popoverEl?.querySelector<HTMLButtonElement>('button:enabled')?.focus({ preventScroll: true });
        }
    }

    function closePicker() {
        open = false;
        triggerEl?.focus({ preventScroll: true });
    }

    const isExternal = $derived(executionBackend !== 'nola' && executionBackend.trim() !== '');
    const missingModel = $derived(!isExternal && needsModel && !nolaModels.length);
    const activeExternal = $derived(isExternal ? externalBackends.find(b => b.id === executionBackend) ?? null : null);
    const showExternalSearch = $derived((activeExternal?.models?.length ?? 0) > 8);
    const filteredExternalModels = $derived.by(() => {
        const list = activeExternal?.models ?? [];
        const q = externalModelQuery.trim().toLowerCase();
        return q ? list.filter(m => m.id.toLowerCase().includes(q) || m.display_name.toLowerCase().includes(q)) : list;
    });
    const visibleExternalModels = $derived(filteredExternalModels.slice(0, MAX_VISIBLE_EXTERNAL_MODELS));

    const quickExternalModels = $derived.by(() => {
        const items: Array<{ backend: V2ExecutionBackendUsageItem; modelId: string; displayName: string; contextWindow?: number | null }> = [];
        for (const backend of externalBackends) {
            if (!backend.available) continue;
            const enabledIds = enabledExternalModelIds[backend.id] ?? [];
            const models = backend.models ?? [];
            if (enabledIds.length > 0) {
                let matchedAny = false;
                for (const id of enabledIds) {
                    const matched = models.find(m => m.id === id);
                    if (matched) {
                        matchedAny = true;
                        items.push({ backend, modelId: matched.id, displayName: matched.display_name, contextWindow: matched.context_window });
                    }
                }
                if (!matchedAny) {
                    const fallback = models.find(m => m.id === backend.default_model_id) ?? models[0];
                    if (fallback) {
                        items.push({ backend, modelId: fallback.id, displayName: fallback.display_name, contextWindow: fallback.context_window });
                    }
                }
            } else {
                const fallback = models.find(m => m.id === backend.default_model_id) ?? models[0];
                if (fallback) {
                    items.push({ backend, modelId: fallback.id, displayName: fallback.display_name, contextWindow: fallback.context_window });
                }
            }
        }
        return items;
    });

    const activeModelLabel = $derived.by(() => {
        if (isExternal) {
            const id = externalModelId || activeExternal?.default_model_id;
            return id ? (activeExternal?.models?.find(m => m.id === id)?.display_name ?? id) : t($locale, 'chatSession.autoModel');
        }
        if (missingModel) return t($locale, 'chatSession.noModel');
        if (selectedNolaModelId) return nolaModels.find(m => m.id === selectedNolaModelId)?.displayName ?? selectedNolaModelId;
        return nolaModels.find(m => m.selected)?.displayName ?? t($locale, 'chatSession.autoModel');
    });

    const triggerLabel = $derived(isExternal
        ? `${activeExternal?.display_name ?? executionBackend} · ${activeModelLabel}`
        : activeModelLabel);

    const matchedExternalModel = $derived(
        isExternal
            ? (externalModelId
                ? activeExternal?.models?.find(m => m.id === externalModelId)
                : activeExternal?.models?.find(m => m.id === activeExternal?.default_model_id) ?? activeExternal?.models?.[0])
            : undefined,
    );

    const availableEfforts = $derived.by<V2ReasoningEffort[]>(() => {
        const raw = isExternal
            ? (matchedExternalModel?.reasoning_efforts ?? [])
            : ((selectedNolaModelId ? nolaModels.find(m => m.id === selectedNolaModelId) : nolaModels.find(m => m.selected))?.efforts ?? []);
        const valid = raw.filter((e): e is V2ReasoningEffort => VALID_EFFORTS.has(e));
        return valid.length ? valid : isExternal ? ['low', 'medium', 'high'] : ['none', 'low', 'medium', 'high'];
    });

    const defaultEffortHint = $derived(
        isExternal ? (activeExternal?.default_reasoning_effort || matchedExternalModel?.default_reasoning_effort || '') : '',
    );

    function effortLabel(level: V2ReasoningEffort): string {
        if (level === 'automatic') {
            const base = t($locale, 'chatSession.automatic');
            return defaultEffortHint ? `${base} (${defaultEffortHint})` : base;
        }
        const key = EFFORT_KEYS[level];
        return key ? t($locale, key) : level;
    }

    const formatContextK = (tokens?: number | null) =>
        !tokens || tokens <= 0 ? '' : tokens >= 1_000_000 ? `${(tokens / 1_000_000).toFixed(tokens % 1_000_000 === 0 ? 0 : 1)}M` : `${Math.round(tokens / 1000)}k`;

    function dismissOutside(event: PointerEvent | FocusEvent) {
        if (!open) return;
        const target = event.target as Node | null;
        if (target && (containerEl?.contains(target) || popoverEl?.contains(target))) return;
        open = false;
    }
    function handleWindowKeyDown(event: KeyboardEvent) {
        if (!open || event.key !== 'Escape' || event.defaultPrevented || event.isComposing || event.keyCode === 229) return;
        event.preventDefault();
        closePicker();
    }
</script>

<svelte:window onpointerdown={dismissOutside} onfocusin={dismissOutside} onkeydown={handleWindowKeyDown} />

<div class="runtime-picker-wrap" bind:this={containerEl} data-backend={isExternal ? executionBackend : undefined}>
    <button
        type="button" class="runtime-pill-trigger" bind:this={triggerEl}
        data-external={isExternal || undefined} data-open={open || undefined}
        aria-haspopup="dialog" aria-expanded={open}
        aria-label={[t($locale, 'chatSession.model'), triggerLabel].join(' · ')}
        title={triggerLabel}
        {disabled} onclick={toggleOpen}
    >
        {#if isExternal}
            <span class="runtime-live-dot" aria-hidden="true"></span>
            <strong class="runtime-engine-name">{activeExternal?.display_name ?? executionBackend}</strong>
            <span class="runtime-sep" aria-hidden="true">·</span>
        {:else}
            <span class="runtime-model-icon" aria-hidden="true"><PrototypeIcon name="models" size={15} /></span>
        {/if}
        <span class="runtime-model-name">{activeModelLabel}</span>
        {#if !missingModel && reasoningEffort !== 'automatic'}
            <span class="runtime-effort-badge">{effortLabel(reasoningEffort)}</span>
        {/if}
        <svg class="runtime-caret" data-open={open || undefined} width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m6 9 6 6 6-6" /></svg>
    </button>

    {#if open}
        <div class="runtime-popover" bind:this={popoverEl} use:portalToBody data-backend={isExternal ? executionBackend : undefined} role="dialog" aria-label={t($locale, 'chatSession.model')}>
            {#if externalBackends.length > 0}
                <div class="runtime-section">
                    <div class="engine-strip" role="group" aria-label={t($locale, 'chatInspector.attributionExternalAgent')}>
                        <button type="button" class="engine-chip" aria-pressed={!isExternal} data-active={!isExternal || undefined} onclick={() => onSelectExecutionBackend('nola')}><span>Nola</span></button>
                        {#each externalBackends as backend (backend.id)}
                            <button type="button" class="engine-chip" aria-pressed={executionBackend === backend.id} data-active={executionBackend === backend.id || undefined} disabled={!backend.available} onclick={() => onSelectExecutionBackend(backend.id)}>
                                {#if backend.available}<span class="chip-dot" aria-hidden="true"></span>{/if}
                                <span>{backend.display_name}</span>
                                {#if typeof backend.usage_quota?.remaining_percent === 'number'}<span class="chip-quota tabular">{backend.usage_quota.remaining_percent}%</span>{/if}
                            </button>
                        {/each}
                    </div>
                </div>
            {/if}

            <div class="runtime-section">
                <div class="runtime-section-label">{t($locale, 'chatSession.model')}</div>
                {#if isExternal && showExternalSearch}
                    <input type="search" class="runtime-model-search" bind:value={externalModelQuery} placeholder={t($locale, 'models.searchPlaceholder')} aria-label={t($locale, 'models.searchPlaceholder')} />
                {/if}
                <div class="runtime-model-list">
                    {#if isExternal}
                        {#if !externalModelQuery.trim()}
                            <button type="button" class="runtime-model-option" aria-pressed={!externalModelId} data-selected={!externalModelId || undefined} onclick={() => { onSelectExternalModel(''); closePicker(); }}>
                                <span>{t($locale, 'chatSession.autoModel')}</span>
                                {#if activeExternal?.default_model_id}<span class="opt-meta">{activeExternal.default_model_id}</span>{/if}
                            </button>
                        {/if}
                        {#each visibleExternalModels as m (m.id)}
                            <button type="button" class="runtime-model-option" aria-pressed={externalModelId === m.id} data-selected={externalModelId === m.id || undefined} onclick={() => { onSelectExternalModel(m.id); closePicker(); }}>
                                <span>{m.display_name}</span>
                                {#if formatContextK(m.context_window)}<span class="opt-meta tabular">{formatContextK(m.context_window)}</span>{/if}
                            </button>
                        {/each}
                        {#if externalModelQuery.trim() && !filteredExternalModels.length}
                            <p class="no-model-matches" role="status">{t($locale, 'capability.noMatches')}</p>
                        {:else if filteredExternalModels.length > MAX_VISIBLE_EXTERNAL_MODELS}
                            <div class="runtime-model-count tabular">{t($locale, 'models.searchShowing', { shown: visibleExternalModels.length, total: filteredExternalModels.length })}</div>
                        {/if}
                    {:else}
                        {#if nolaModels.length}
                            <button type="button" class="runtime-model-option" aria-pressed={!selectedNolaModelId} data-selected={!selectedNolaModelId || undefined} onclick={() => { onSelectNolaModel(''); closePicker(); }}><span>{t($locale, 'chatSession.autoModel')}</span></button>
                            {#each nolaModels as choice (choice.id)}
                                <button type="button" class="runtime-model-option" aria-pressed={selectedNolaModelId === choice.id} data-selected={selectedNolaModelId === choice.id || undefined} onclick={() => { onSelectNolaModel(choice.id); closePicker(); }}><span>{choice.displayName}</span></button>
                            {/each}
                        {:else if onConfigureModels}
                            <button type="button" class="runtime-model-option configure-model" onclick={() => { open = false; onConfigureModels?.(); }}>
                                <PrototypeIcon name="plus" size={16} />
                                <span>{t($locale, 'chatSession.configureModel')}</span>
                            </button>
                        {/if}
                        {#if quickExternalModels.length}
                            <div class="runtime-group-divider">{t($locale, 'chatInspector.attributionExternalAgent')}</div>
                            {#each quickExternalModels as item (`${item.backend.id}:${item.modelId}`)}
                                <button type="button" class="runtime-model-option" onclick={() => {
                                    if (onSelectExternalBackendAndModel) onSelectExternalBackendAndModel(item.backend.id, item.modelId);
                                    else { onSelectExecutionBackend(item.backend.id); onSelectExternalModel(item.modelId); }
                                    closePicker();
                                }}>
                                    <span class="ext-quick-label"><span class="chip-dot" aria-hidden="true"></span><span>{item.backend.display_name} · {item.displayName}</span></span>
                                    {#if formatContextK(item.contextWindow)}<span class="opt-meta tabular">{formatContextK(item.contextWindow)}</span>{/if}
                                </button>
                            {/each}
                        {/if}
                    {/if}
                </div>
            </div>

            {#if !missingModel}
                <div class="runtime-section">
                    <div class="runtime-section-label">{t($locale, 'chatSession.reasoning')}</div>
                    <div class="runtime-effort-pills" role="group" aria-label={t($locale, 'chatSession.reasoning')}>
                        {#each (['automatic', ...availableEfforts] as V2ReasoningEffort[]) as level (level)}
                            <button type="button" class="effort-pill" aria-pressed={reasoningEffort === level}
                                data-active={reasoningEffort === level || undefined} onclick={() => onSelectReasoningEffort(level)}>
                                {effortLabel(level)}
                            </button>
                        {/each}
                    </div>
                </div>
            {/if}
        </div>
    {/if}
</div>

<style>
    .runtime-picker-wrap { position: relative; display: inline-flex; align-items: center; }
    .runtime-picker-wrap[data-backend], .runtime-popover[data-backend],
    .runtime-picker-wrap[data-backend='codex'], .runtime-popover[data-backend='codex'] { --runtime-tone: #0d9488; }
    .runtime-picker-wrap[data-backend='claude_code'], .runtime-popover[data-backend='claude_code'] { --runtime-tone: #c96442; }
    .runtime-picker-wrap[data-backend='antigravity'], .runtime-popover[data-backend='antigravity'] { --runtime-tone: #4f46e5; }
    .runtime-picker-wrap[data-backend='opencode'], .runtime-popover[data-backend='opencode'] { --runtime-tone: #6366f1; }
    .runtime-picker-wrap[data-backend='dsh'], .runtime-popover[data-backend='dsh'] { --runtime-tone: #4d6bfe; }
    .runtime-picker-wrap[data-backend='cursor_agent'], .runtime-popover[data-backend='cursor_agent'] { --runtime-tone: #0284c7; }
    .runtime-picker-wrap[data-backend='kimi_code'], .runtime-popover[data-backend='kimi_code'] { --runtime-tone: #0891b2; }
    .runtime-picker-wrap[data-backend='qwen_code'], .runtime-popover[data-backend='qwen_code'] { --runtime-tone: #7c3aed; }
    .runtime-picker-wrap[data-backend='copilot_cli'], .runtime-popover[data-backend='copilot_cli'] { --runtime-tone: #2563eb; }
    .runtime-picker-wrap[data-backend='goose'], .runtime-popover[data-backend='goose'] { --runtime-tone: #d97706; }
    :global(:root[data-appearance='dark']) .runtime-picker-wrap[data-backend], :global(:root[data-appearance='dark']) .runtime-popover[data-backend],
    :global(:root[data-appearance='dark']) .runtime-picker-wrap[data-backend='codex'], :global(:root[data-appearance='dark']) .runtime-popover[data-backend='codex'] { --runtime-tone: #2dd4bf; }
    :global(:root[data-appearance='dark']) .runtime-picker-wrap[data-backend='claude_code'], :global(:root[data-appearance='dark']) .runtime-popover[data-backend='claude_code'] { --runtime-tone: #e88b68; }
    :global(:root[data-appearance='dark']) .runtime-picker-wrap[data-backend='antigravity'], :global(:root[data-appearance='dark']) .runtime-popover[data-backend='antigravity'] { --runtime-tone: #818cf8; }
    :global(:root[data-appearance='dark']) .runtime-picker-wrap[data-backend='opencode'], :global(:root[data-appearance='dark']) .runtime-popover[data-backend='opencode'] { --runtime-tone: #a5b4fc; }
    :global(:root[data-appearance='dark']) .runtime-picker-wrap[data-backend='dsh'], :global(:root[data-appearance='dark']) .runtime-popover[data-backend='dsh'] { --runtime-tone: #7c94ff; }
    :global(:root[data-appearance='dark']) .runtime-picker-wrap[data-backend='cursor_agent'], :global(:root[data-appearance='dark']) .runtime-popover[data-backend='cursor_agent'] { --runtime-tone: #38bdf8; }
    :global(:root[data-appearance='dark']) .runtime-picker-wrap[data-backend='kimi_code'], :global(:root[data-appearance='dark']) .runtime-popover[data-backend='kimi_code'] { --runtime-tone: #22d3ee; }
    :global(:root[data-appearance='dark']) .runtime-picker-wrap[data-backend='qwen_code'], :global(:root[data-appearance='dark']) .runtime-popover[data-backend='qwen_code'] { --runtime-tone: #c084fc; }
    :global(:root[data-appearance='dark']) .runtime-picker-wrap[data-backend='copilot_cli'], :global(:root[data-appearance='dark']) .runtime-popover[data-backend='copilot_cli'] { --runtime-tone: #60a5fa; }
    :global(:root[data-appearance='dark']) .runtime-picker-wrap[data-backend='goose'], :global(:root[data-appearance='dark']) .runtime-popover[data-backend='goose'] { --runtime-tone: #fbbf24; }
    @media (prefers-color-scheme: dark) {
        :global(:root:not([data-appearance='light'])) .runtime-picker-wrap[data-backend], :global(:root:not([data-appearance='light'])) .runtime-popover[data-backend],
        :global(:root:not([data-appearance='light'])) .runtime-picker-wrap[data-backend='codex'], :global(:root:not([data-appearance='light'])) .runtime-popover[data-backend='codex'] { --runtime-tone: #2dd4bf; }
        :global(:root:not([data-appearance='light'])) .runtime-picker-wrap[data-backend='claude_code'], :global(:root:not([data-appearance='light'])) .runtime-popover[data-backend='claude_code'] { --runtime-tone: #e88b68; }
        :global(:root:not([data-appearance='light'])) .runtime-picker-wrap[data-backend='antigravity'], :global(:root:not([data-appearance='light'])) .runtime-popover[data-backend='antigravity'] { --runtime-tone: #818cf8; }
        :global(:root:not([data-appearance='light'])) .runtime-picker-wrap[data-backend='opencode'], :global(:root:not([data-appearance='light'])) .runtime-popover[data-backend='opencode'] { --runtime-tone: #a5b4fc; }
        :global(:root:not([data-appearance='light'])) .runtime-picker-wrap[data-backend='dsh'], :global(:root:not([data-appearance='light'])) .runtime-popover[data-backend='dsh'] { --runtime-tone: #7c94ff; }
        :global(:root:not([data-appearance='light'])) .runtime-picker-wrap[data-backend='cursor_agent'], :global(:root:not([data-appearance='light'])) .runtime-popover[data-backend='cursor_agent'] { --runtime-tone: #38bdf8; }
        :global(:root:not([data-appearance='light'])) .runtime-picker-wrap[data-backend='kimi_code'], :global(:root:not([data-appearance='light'])) .runtime-popover[data-backend='kimi_code'] { --runtime-tone: #22d3ee; }
        :global(:root:not([data-appearance='light'])) .runtime-picker-wrap[data-backend='qwen_code'], :global(:root:not([data-appearance='light'])) .runtime-popover[data-backend='qwen_code'] { --runtime-tone: #c084fc; }
        :global(:root:not([data-appearance='light'])) .runtime-picker-wrap[data-backend='copilot_cli'], :global(:root:not([data-appearance='light'])) .runtime-popover[data-backend='copilot_cli'] { --runtime-tone: #60a5fa; }
        :global(:root:not([data-appearance='light'])) .runtime-picker-wrap[data-backend='goose'], :global(:root:not([data-appearance='light'])) .runtime-popover[data-backend='goose'] { --runtime-tone: #fbbf24; }
    }
    @media (max-width: 600px) { .runtime-picker-wrap { flex: 1 1 84px; min-width: 0; } }
    .runtime-pill-trigger { display: inline-flex; align-items: center; gap: 5px; height: 32px; min-height: 32px; max-width: min(280px, 48vw); overflow: hidden; padding: 0 11px; border-radius: 999px; border: 1px solid transparent; background: transparent; color: var(--content); font-size: 13px; font-weight: 550; cursor: pointer; transition: border-color 160ms ease, background-color 160ms ease, transform 140ms cubic-bezier(0.22, 1, 0.36, 1); }
    @media (pointer: coarse), (max-width: 760px) { .runtime-pill-trigger { min-width: 44px; min-height: 44px; } }
    .runtime-pill-trigger:hover:not(:disabled) { background: var(--composer-pill-hover-bg); border-color: var(--glass-rim); }
    .runtime-pill-trigger[data-external] { border-color: color-mix(in srgb, var(--runtime-tone, #0d9488) 34%, var(--glass-rim)); background: color-mix(in srgb, var(--runtime-tone, #0d9488) 9%, var(--surface)); }
    .runtime-live-dot { width: 6px; height: 6px; border-radius: 999px; background: var(--runtime-tone, #0d9488); flex: none; animation: runtimePulse 2.4s ease-in-out infinite; }
    .runtime-engine-name, .runtime-model-name { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .runtime-engine-name { font-weight: 600; color: var(--runtime-tone, #0d9488); max-width: 96px; }
    .runtime-sep { color: var(--muted); flex: none; }
    .runtime-model-name { max-width: 188px; }
    .runtime-model-icon { display: inline-flex; flex: none; }
    @media (max-width: 460px) { .runtime-model-icon { display: none; } }
    .runtime-effort-badge { font-size: .7rem; padding: 1px 6px; border-radius: 999px; background: color-mix(in srgb, var(--runtime-tone, var(--accent)) 14%, transparent); color: var(--runtime-tone, var(--accent)); font-weight: 600; white-space: nowrap; }
    .runtime-caret { flex: none; color: var(--muted); transition: transform 200ms cubic-bezier(0.22, 1, 0.36, 1); }
    .runtime-caret[data-open] { transform: rotate(180deg); }
    .runtime-popover { overflow-y: auto; overscroll-behavior: contain; position: fixed; z-index: 1000; display: grid; grid-template-columns: minmax(0, 1fr); grid-auto-rows: max-content; gap: 12px; padding: 14px; border-radius: 16px; border: 1px solid var(--glass-rim); background: var(--surface); box-shadow: var(--shadow-float); transform-origin: bottom right; animation: runtimePopoverIn 210ms cubic-bezier(0.22, 1, 0.36, 1) both; }
    .runtime-section { display: grid; grid-template-columns: minmax(0, 1fr); gap: 6px; }
    .runtime-section-label { font-size: .8125rem; font-weight: 600; color: var(--content); }
    .engine-strip, .runtime-effort-pills { display: flex; flex-wrap: wrap; gap: 5px; }
    .engine-chip, .effort-pill { padding: 4px 10px; border-radius: 999px; border: 1px solid var(--glass-rim); background: color-mix(in srgb, var(--border) 22%, transparent); cursor: pointer; transition: background-color 160ms ease, border-color 160ms ease, color 160ms ease; }
    .engine-chip { display: inline-flex; align-items: center; gap: 5px; min-height: 30px; color: var(--content); font-size: .78rem; }
    .effort-pill { min-height: 30px; color: var(--content); font-size: .75rem; }
    .engine-chip[data-active], .effort-pill[data-active] { border-color: color-mix(in srgb, var(--runtime-tone, var(--accent)) 45%, transparent); background: color-mix(in srgb, var(--runtime-tone, var(--accent)) 14%, transparent); color: var(--content); font-weight: 600; }
    .engine-chip:disabled { opacity: .45; cursor: not-allowed; }
    .chip-dot { width: 5px; height: 5px; border-radius: 999px; background: var(--attr-external-accent, #0d9488); }
    .chip-quota { font-size: .7rem; color: var(--muted); }
    .runtime-model-search { width: 100%; min-height: 30px; padding: 4px 10px; border-radius: 9px; border: 1px solid var(--border); background: var(--input-bg, var(--canvas)); color: var(--content); font-size: .78rem; box-sizing: border-box; }
    .runtime-model-list { display: grid; grid-template-columns: minmax(0, 1fr); grid-auto-rows: max-content; padding: 4px; margin: -4px; scroll-padding: 5px; gap: 4px; max-height: 196px; overflow-y: auto; }
    .runtime-model-count { padding: 4px 8px 2px; font-size: .72rem; color: var(--muted); }
    .runtime-model-option { display: flex; min-width: 0; min-height: var(--control-hit-size); align-items: center; justify-content: space-between; gap: 8px; width: 100%; padding: 7px 10px; border-radius: 10px; border: 1px solid transparent; background: transparent; color: var(--content); font-size: .8125rem; text-align: left; cursor: pointer; transition: background-color 140ms ease, border-color 140ms ease; }
    .runtime-model-option:hover { background: color-mix(in srgb, var(--border) 32%, transparent); }
    .runtime-model-option[data-selected] { border-color: color-mix(in srgb, var(--runtime-tone, var(--accent)) 35%, transparent); background: color-mix(in srgb, var(--runtime-tone, var(--accent)) 10%, transparent); font-weight: 600; }
    .runtime-group-divider { margin-top: 6px; padding: 6px 8px 2px; border-top: 1px solid var(--border); font-size: .8125rem; font-weight: 600; color: var(--content); }
    .ext-quick-label { display: inline-flex; align-items: center; gap: 6px; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .opt-meta { font-size: .72rem; color: var(--muted); font-family: var(--font-mono, ui-monospace, monospace); }
    .configure-model { justify-content: flex-start; background: var(--choice-bg); font-weight: 550; }
    .no-model-matches { padding: 8px; margin: 0; font-size: 14px; }
    .ext-quick-label > span:last-child { overflow: hidden; text-overflow: ellipsis; }
    .runtime-popover button:focus-visible { outline-offset: -2px; box-shadow: none; }
    @media (pointer: coarse), (max-width: 760px) {
        .runtime-model-search, .runtime-model-option, .engine-chip, .effort-pill { min-height: 44px; font-size: 14px; }
        .runtime-model-search { font-size: 1rem; }
        .effort-pill { min-width: 44px; }
    }
    .tabular { font-variant-numeric: tabular-nums; }
    @keyframes runtimePopoverIn { from { opacity: 0; transform: translateY(6px) scale(0.97); } to { opacity: 1; transform: translateY(0) scale(1); } }
    @keyframes runtimePulse { 0%, 100% { opacity: 1; transform: scale(1); } 50% { opacity: 0.45; transform: scale(0.82); } }
</style>
