<script lang="ts">
    import { externalAgentTone, findExternalAgent } from '../../lib/externalAgents';
    import { tick } from 'svelte';
    import { trackPopoverPosition } from '../../lib/anchoredPopover';
    import { isRtl } from '../../lib/direction';
    import BotFace from '../BotFace.svelte';
    import PrototypeIcon from '../PrototypeIcon.svelte';
    import SearchField from '../SearchField.svelte';
    import { locale, localizedReasoningEffort, t } from '../../lib/i18n';
    import type { V2BotChoice, V2ExecutionBackendUsageItem, V2ModelChoice, V2ReasoningEffort } from '../../lib/v2Chat';

    const MAX_MODELS_PER_AGENT = 60;
    const VALID_EFFORTS: ReadonlySet<string> = new Set(['none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max', 'ultra']);

    let {
        executionBackend = 'nola', externalModelId = '', selectedNolaModelId = '',
        reasoningEffort = 'automatic', nolaModels = [], modelsComplete = false, offModels = {}, bots = [], bot = null, hasMessages = false,
        externalBackends = [], enabledExternalModelIds = {}, disabled = false, needsModel = false,
        onSelectBot, onSelectNolaModel, onSelectExternal, onSelectReasoningEffort, onConfigureModels, onManage, onPicked,
    }: {
        executionBackend?: string; externalModelId?: string; selectedNolaModelId?: string;
        reasoningEffort?: V2ReasoningEffort; nolaModels?: V2ModelChoice[]; modelsComplete?: boolean;
        /** Names of models that are turned off. A conversation may still name one. */
        offModels?: Record<string, string>;
        bots?: V2BotChoice[]; bot?: V2BotChoice | null;
        /** A Bot joins a conversation only before its first message. */
        hasMessages?: boolean;
        externalBackends?: V2ExecutionBackendUsageItem[]; enabledExternalModelIds?: Record<string, string[]>;
        disabled?: boolean; needsModel?: boolean;
        onSelectBot: (botId: string | null) => void;
        onSelectNolaModel: (modelId: string) => void;
        onSelectExternal: (backendId: string, modelId: string) => void;
        onSelectReasoningEffort: (effort: V2ReasoningEffort) => void;
        onConfigureModels?: () => void;
        onManage?: (target: 'bots' | 'models') => void;
        onPicked?: () => void;
    } = $props();

    let open = $state(false);
    let query = $state('');
    let containerEl = $state<HTMLDivElement>();
    let triggerEl = $state<HTMLButtonElement>();
    let popoverEl = $state<HTMLDivElement>();
    let searchEl = $state<HTMLInputElement>();
    /** Typing filters the list but does not move the search box under the pointer. */
    let heldHeight = $state(0);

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
            const popupWidth = Math.min(360, width - 24);
            const x = Math.max(left + 12, Math.min(isRtl() ? rect.left : rect.right - popupWidth, left + width - popupWidth - 12));
            const above = Math.max(0, rect.top - top - 20);
            const below = Math.max(0, bottom - rect.bottom - 20);
            const upward = above >= below;
            node.style.width = popupWidth + 'px';
            node.style.left = x + 'px';
            node.style.maxHeight = Math.min(600, Math.max(44, upward ? above : below)) + 'px';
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
        if (!open) return;
        query = '';
        await tick();
        const list = popoverEl?.querySelector('.runtime-list'), chosen = list?.querySelector<HTMLElement>('[data-selected]');
        // Scroll inside the list only, so the page behind it stays where it is.
        if (list && chosen && chosen.offsetTop + chosen.offsetHeight > list.clientHeight) list.scrollTop = chosen.offsetTop - list.clientHeight / 2;
        const fine = matchMedia('(hover: hover) and (pointer: fine)').matches;
        heldHeight = fine ? list?.clientHeight ?? 0 : 0;
        if (searchEl && fine) searchEl.focus({ preventScroll: true });
        else if (event.detail === 0) popoverEl?.querySelector<HTMLButtonElement>('button:enabled')?.focus({ preventScroll: true });
    }

    function closePicker() {
        open = false;
        triggerEl?.focus({ preventScroll: true });
    }

    function pick(run: () => void) {
        closePicker();
        run();
        onPicked?.();
    }

    const isExternal = $derived(executionBackend !== 'nola' && executionBackend.trim() !== '');
    const missingModel = $derived(!isExternal && needsModel && !nolaModels.length);
    const activeExternal = $derived(isExternal ? externalBackends.find(b => b.id === executionBackend) ?? null : null);
    const defaultModel = $derived(nolaModels.find(model => model.selected));
    /** The conversation names a model that was turned off or removed. */
    const stoppedModel = $derived(!isExternal && !!selectedNolaModelId && modelsComplete && nolaModels.length > 0 && !nolaModels.some(model => model.id === selectedNolaModelId));

    interface Row { key: string; label: string; meta?: string; title?: string; selected: boolean; tone?: string; bot?: V2BotChoice; quota?: number; run: () => void }
    interface Group { id: string; label: string; rows: Row[]; more?: string }

    // A model that only makes pictures or videos does not hold a conversation.
    const chatModels = $derived(nolaModels.filter(model => !model.media || model.id === selectedNolaModelId));
    const connections = $derived(new Set(chatModels.map(model => model.endpointId)).size);
    const nolaName = (id: string) => nolaModels.find(model => model.id === id)?.displayName ?? offModels[id] ?? id.slice(id.indexOf(':') + 1);

    const botRows = $derived.by((): Row[] => {
        const shown = bot && !bots.some(item => item.id === bot.id) ? [bot, ...bots] : bots;
        const rows = shown.map((item): Row => ({
            key: 'bot:' + item.id, label: item.name, title: item.description || undefined, selected: item.id === bot?.id, bot: item,
            meta: hasMessages && item.id !== bot?.id ? t($locale, 'modelChoice.newChat') : undefined,
            run: () => pick(() => { if (item.id !== bot?.id) onSelectBot(item.id); }),
        }));
        // Once a Bot has answered, its memory and folder belong to the conversation.
        if (bot && !hasMessages) rows.push({ key: 'bot:', label: t($locale, 'modelChoice.withoutBot'), selected: false, run: () => pick(() => onSelectBot(null)) });
        return rows;
    });
    const nolaRows = $derived.by((): Row[] => {
        if (!chatModels.length) return [];
        const choose = (id: string) => () => pick(() => onSelectNolaModel(id));
        return [
            { key: 'nola:', label: t($locale, 'chatSession.autoModel'), meta: defaultModel?.displayName, selected: !isExternal && !selectedNolaModelId, run: choose('') },
            ...chatModels.map(model => ({
                key: 'nola:' + model.id, label: model.displayName, title: model.modelName, meta: model.source === 'local' ? t($locale, 'models.local') : connections > 1 ? model.endpointName : undefined,
                selected: !isExternal && selectedNolaModelId === model.id, run: choose(model.id),
            })),
        ];
    });
    /** Each agent stands once with its own default, followed by the models that the person turned on for it. */
    const agentRows = $derived.by((): Row[] => externalBackends.filter(agent => agent.available || agent.id === executionBackend).flatMap(agent => {
        const models = agent.models ?? [], active = agent.id === executionBackend, enabled = enabledExternalModelIds[agent.id] ?? [];
        const auto = models.find(model => model.id === agent.default_model_id) ?? models.find(model => model.is_default);
        const listed = active || query.trim() ? models : models.filter(model => enabled.includes(model.id));
        const base = { tone: externalAgentTone(agent.id), quota: agent.usage_quota?.remaining_percent ?? undefined };
        return [
            { ...base, key: agent.id, label: agent.display_name, meta: auto?.display_name ?? agent.default_model_id ?? undefined,
                selected: active && !externalModelId, run: () => pick(() => onSelectExternal(agent.id, '')) },
            ...listed.map(model => ({
                ...base, quota: undefined, key: agent.id + ':' + model.id, label: `${agent.display_name} · ${model.display_name}`, title: model.id,
                meta: formatContextK(model.context_window), selected: active && externalModelId === model.id, run: () => pick(() => onSelectExternal(agent.id, model.id)),
            })),
        ];
    }));

    const total = $derived(bots.length + nolaModels.length + externalBackends.reduce((sum, agent) => sum + (agent.available ? 1 + (agent.models?.length ?? 0) : 0), 0));
    const searchable = $derived(total > 8);
    const groups = $derived.by((): Group[] => {
        const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
        const matching = (rows: Row[]) => words.length
            ? rows.filter(row => { const text = `${row.label} ${row.title ?? ''} ${row.meta ?? ''}`.toLowerCase(); return words.every(word => text.includes(word)); }) : rows;
        const agents = matching(agentRows), shown = agents.slice(0, MAX_MODELS_PER_AGENT);
        return [
            { id: 'bots', label: 'Bot', rows: matching(botRows) },
            { id: 'models', label: bot ? t($locale, 'modelChoice.botModel', { name: bot.name }) : t($locale, 'chatSession.model'), rows: matching(nolaRows) },
            { id: 'agents', label: t($locale, 'chatInspector.attributionExternalAgent'), rows: shown,
                more: agents.length > shown.length ? t($locale, 'models.searchShowing', { shown: shown.length, total: agents.length }) : undefined },
        ].filter(group => group.rows.length);
    });

    const engineName = $derived(activeExternal?.display_name ?? findExternalAgent(executionBackend)?.name ?? executionBackend);
    const activeModelLabel = $derived.by(() => {
        if (isExternal) {
            const id = externalModelId || activeExternal?.default_model_id;
            return id ? (activeExternal?.models?.find(m => m.id === id)?.display_name ?? id) : t($locale, 'chatSession.autoModel');
        }
        if (missingModel) return t($locale, 'chatSession.noModel');
        if (selectedNolaModelId) return nolaName(selectedNolaModelId);
        return defaultModel?.displayName ?? t($locale, 'chatSession.autoModel');
    });
    const triggerLabel = $derived([bot?.name, isExternal ? engineName : '', activeModelLabel, stoppedModel ? t($locale, 'modelChoice.modelOff') : ''].filter(Boolean).join(' · '));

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
            : ((selectedNolaModelId ? nolaModels.find(m => m.id === selectedNolaModelId) : defaultModel)?.efforts ?? []);
        const valid = raw.filter((e): e is V2ReasoningEffort => VALID_EFFORTS.has(e));
        return valid.length ? valid : isExternal ? ['low', 'medium', 'high'] : ['none', 'low', 'medium', 'high'];
    });

    const defaultEffortHint = $derived(
        isExternal ? (activeExternal?.default_reasoning_effort || matchedExternalModel?.default_reasoning_effort || '') : '',
    );

    function effortLabel(level: V2ReasoningEffort): string {
        if (level === 'automatic') {
            const base = t($locale, 'chatSession.automatic');
            return defaultEffortHint ? `${base} (${localizedReasoningEffort($locale, defaultEffortHint)})` : base;
        }
        return localizedReasoningEffort($locale, level);
    }

    function formatContextK(tokens?: number | null) {
        return !tokens || tokens <= 0 ? '' : tokens >= 1_000_000 ? `${(tokens / 1_000_000).toFixed(tokens % 1_000_000 === 0 ? 0 : 1)}M` : `${Math.round(tokens / 1000)}K`;
    }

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
    /** Arrow keys walk through the whole list; Enter in the search box takes the first match. */
    function walk(event: KeyboardEvent) {
        if (event.isComposing || event.keyCode === 229) return;
        const options = [...(popoverEl?.querySelectorAll<HTMLButtonElement>('.runtime-list button') ?? [])];
        const inSearch = event.target === searchEl, at = options.indexOf(document.activeElement as HTMLButtonElement);
        if (event.key === 'Enter' && inSearch && query.trim()) { event.preventDefault(); options[0]?.click(); return; }
        if ((event.key !== 'ArrowDown' && event.key !== 'ArrowUp') || (at < 0 && !inSearch)) return;
        event.preventDefault();
        const next = at + (event.key === 'ArrowDown' ? 1 : -1);
        if (next < 0) searchEl?.focus();
        else options[Math.min(next, options.length - 1)]?.focus();
    }
</script>

<svelte:window onpointerdown={dismissOutside} onfocusin={dismissOutside} onkeydown={handleWindowKeyDown} />

<div class="runtime-picker-wrap" bind:this={containerEl} data-backend={isExternal ? executionBackend : undefined} style:--runtime-tone={isExternal ? externalAgentTone(executionBackend) : undefined}>
    <button
        type="button" class="runtime-pill-trigger" bind:this={triggerEl}
        data-external={isExternal || undefined} data-open={open || undefined} data-stopped={stoppedModel || undefined} data-bot={bot?.id}
        aria-haspopup="dialog" aria-expanded={open}
        aria-label={[t($locale, 'chatSession.model'), triggerLabel].join(' · ')}
        title={triggerLabel}
        {disabled} onclick={toggleOpen}
    >
        {#if bot}
            <BotFace name={bot.name} color={bot.avatarColor} image={bot.avatarImage} size={20} />
            <strong class="runtime-bot-name">{bot.name}</strong>
            <span class="runtime-sep with-bot" aria-hidden="true">·</span>
        {/if}
        {#if isExternal}
            {#if !bot}<span class="runtime-live-dot" aria-hidden="true"></span>{/if}
            <strong class="runtime-engine-name" class:with-bot={!!bot}>{engineName}</strong>
            <span class="runtime-sep" class:with-bot={!!bot} aria-hidden="true">·</span>
        {:else if !bot}
            <span class="runtime-model-icon" aria-hidden="true"><PrototypeIcon name={stoppedModel ? 'warning' : 'models'} size={15} /></span>
        {/if}
        <span class="runtime-model-name" class:with-bot={!!bot && !stoppedModel}>{activeModelLabel}</span>
        {#if stoppedModel}<span class="runtime-stopped">{t($locale, 'modelChoice.modelOff')}</span>
        {:else if !missingModel && reasoningEffort !== 'automatic'}
            <span class="runtime-effort-badge">{effortLabel(reasoningEffort)}</span>
        {/if}
        <span class="runtime-caret" data-open={open || undefined}><PrototypeIcon name="chevron-down" size={12} /></span>
    </button>

    {#if open}
        <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
        <div class="runtime-popover" bind:this={popoverEl} use:portalToBody data-backend={isExternal ? executionBackend : undefined} style:--runtime-tone={isExternal ? externalAgentTone(executionBackend) : undefined} role="dialog" tabindex="-1" aria-label={t($locale, 'chatSession.model')} onkeydown={walk}>
            {#if searchable}
                <div class="runtime-search"><SearchField bind:value={query} bind:input={searchEl} label={t($locale, bots.length ? 'modelChoice.search' : 'models.searchPlaceholder')} /></div>
            {/if}
            <div class="runtime-list" style:min-height={query.trim() && heldHeight ? heldHeight + 'px' : undefined}>
                {#if missingModel && onConfigureModels && !query.trim()}
                    <button type="button" class="runtime-model-option configure-model" onclick={() => { open = false; onConfigureModels?.(); }}>
                        <PrototypeIcon name="plus" size={16} />
                        <span>{t($locale, 'chatSession.configureModel')}</span>
                    </button>
                {/if}
                {#each groups as group (group.id)}
                    <div class="runtime-group" role="group" aria-label={group.label}>
                        <div class="runtime-section-label" aria-hidden="true">{group.label}</div>
                        {#each group.rows as row (row.key)}
                            <button type="button" class="runtime-model-option" data-kind={group.id} aria-pressed={row.selected} data-selected={row.selected || undefined} title={row.title} onclick={row.run}>
                                {#if row.bot}<BotFace name={row.bot.name} color={row.bot.avatarColor} image={row.bot.avatarImage} />{:else if row.tone}<span class="chip-dot" style:background={row.tone} aria-hidden="true"></span>{/if}
                                <span class="opt-name">{row.label}</span>
                                {#if row.meta}<span class="opt-meta">{row.meta}</span>{/if}
                                {#if typeof row.quota === 'number'}<span class="opt-meta tabular">{row.quota}%</span>{/if}
                                <span class="opt-check" aria-hidden="true">{#if row.selected}<PrototypeIcon name="check" size={14} />{/if}</span>
                            </button>
                        {/each}
                        {#if group.more}<div class="runtime-model-count tabular">{group.more}</div>{/if}
                    </div>
                {:else}
                    {#if query.trim()}<p class="no-model-matches" role="status">{t($locale, 'capability.noMatches')}</p>{/if}
                {/each}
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
            {#if onManage}
                <div class="runtime-manage">
                    <button type="button" onclick={() => { open = false; onManage?.('models'); }}>{t($locale, 'modelChoice.manageModels')}</button>
                    <button type="button" onclick={() => { open = false; onManage?.('bots'); }}>{t($locale, 'modelChoice.manageBots')}</button>
                </div>
            {/if}
        </div>
    {/if}
</div>

<style>
    .runtime-picker-wrap { position: relative; display: inline-flex; align-items: center; }
    @media (max-width: 600px) { .runtime-picker-wrap { flex: 1 1 84px; min-width: 0; } }
    .runtime-pill-trigger { display: inline-flex; align-items: center; gap: 5px; height: 32px; min-height: 32px; max-width: min(300px, 48vw); overflow: hidden; padding: 0 11px; border-radius: 999px; border: 1px solid transparent; background: transparent; color: var(--content); font-size: var(--text-detail); font-weight: 550; cursor: pointer; transition: border-color 160ms ease, background-color 160ms ease, transform 140ms cubic-bezier(0.22, 1, 0.36, 1); }
    .runtime-pill-trigger[data-bot] { padding-inline-start: 7px; }
    @media (pointer: coarse), (max-width: 760px) { .runtime-pill-trigger { min-width: 44px; min-height: 44px; } }
    .runtime-pill-trigger:hover:not(:disabled) { background: var(--composer-pill-hover-bg); border-color: var(--glass-rim); }
    .runtime-pill-trigger[data-external] { border-color: color-mix(in srgb, var(--runtime-tone) 34%, var(--glass-rim)); background: color-mix(in srgb, var(--runtime-tone) 9%, var(--surface)); }
    .runtime-pill-trigger[data-stopped] { color: var(--warning); }
    .runtime-live-dot { width: 6px; height: 6px; border-radius: 999px; background: var(--runtime-tone); flex: none; animation: runtimePulse 2.4s ease-in-out infinite; }
    .runtime-engine-name, .runtime-model-name, .runtime-bot-name { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .runtime-bot-name { font-weight: 600; max-width: 130px; }
    .runtime-engine-name { font-weight: 600; color: var(--runtime-tone); max-width: 96px; }
    .runtime-sep { color: var(--muted); flex: none; }
    .runtime-model-name { max-width: 188px; }
    .runtime-model-name.with-bot { color: var(--muted); font-weight: 500; }
    .runtime-stopped { flex: none; font-size: .7rem; font-weight: 600; }
    .runtime-model-icon { display: inline-flex; flex: none; }
    /* On a phone the name of the Bot is enough; its model stands in the list. */
    @media (max-width: 460px) { .runtime-model-icon, .with-bot { display: none; } }
    .runtime-effort-badge { font-size: .7rem; padding: 1px 6px; border-radius: 999px; background: color-mix(in srgb, var(--runtime-tone, var(--accent)) 14%, transparent); color: var(--runtime-tone, var(--accent)); font-weight: 600; white-space: nowrap; }
    .runtime-caret { display: inline-flex; flex: none; color: var(--muted); transition: transform 200ms cubic-bezier(0.22, 1, 0.36, 1); }
    .runtime-caret[data-open] { transform: rotate(180deg); }

    .runtime-popover { display: flex; flex-direction: column; overflow-y: auto; overscroll-behavior: contain; position: fixed; z-index: 1000; outline: none; border-radius: 16px; border: 1px solid var(--glass-rim); background: var(--surface); box-shadow: var(--shadow-float); transform-origin: bottom right; animation: runtimePopoverIn 210ms cubic-bezier(0.22, 1, 0.36, 1) both; }
    .runtime-search { flex: none; padding: 10px 10px 4px; }
    .runtime-list { position: relative; flex: 1 1 auto; min-height: min(220px, 40vh); overflow-y: auto; overscroll-behavior: contain; padding: 6px; scrollbar-width: thin; }
    .runtime-group + .runtime-group { margin-top: 6px; }
    .runtime-section { flex: none; display: grid; grid-template-columns: minmax(0, 1fr); gap: 6px; padding: 10px 14px 12px; border-top: 1px solid var(--border); }
    .runtime-section-label { font-size: .75rem; font-weight: 600; color: var(--muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .runtime-group .runtime-section-label { padding: 6px 8px 4px; }
    .runtime-effort-pills { display: flex; flex-wrap: wrap; gap: 5px; }
    .effort-pill { min-height: 30px; padding: 4px 10px; border-radius: 999px; border: 1px solid var(--glass-rim); background: color-mix(in srgb, var(--border) 22%, transparent); color: var(--content); font-size: .75rem; cursor: pointer; transition: background-color 160ms ease, border-color 160ms ease, color 160ms ease; }
    .effort-pill[data-active] { border-color: color-mix(in srgb, var(--runtime-tone, var(--accent)) 45%, transparent); background: color-mix(in srgb, var(--runtime-tone, var(--accent)) 14%, transparent); font-weight: 600; }
    .chip-dot { flex: none; width: 7px; height: 7px; border-radius: 999px; }
    .runtime-model-count { padding: 4px 8px 2px; font-size: .72rem; color: var(--muted); }
    .runtime-model-option { display: flex; min-width: 0; min-height: max(34px, var(--control-hit-size)); align-items: center; gap: 8px; width: 100%; padding: 5px 8px; border-radius: 9px; border: 1px solid transparent; background: transparent; color: var(--content); font-size: .8125rem; font-weight: 500; text-align: start; cursor: pointer; transition: background-color 120ms ease; }
    .runtime-model-option:hover, .runtime-model-option:focus-visible { background: color-mix(in srgb, var(--border) 36%, transparent); }
    .runtime-model-option[data-selected] { background: color-mix(in srgb, var(--runtime-tone, var(--accent)) 10%, transparent); font-weight: 600; }
    .opt-name { flex: 1 1 auto; min-width: 72px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .opt-meta { flex: 0 1 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: .72rem; font-weight: 400; color: var(--muted); }
    .opt-check { display: inline-flex; flex: none; width: 14px; color: var(--runtime-tone, var(--accent)); }
    .configure-model { background: var(--choice-bg); font-weight: 550; }
    .no-model-matches { padding: 14px 8px; margin: 0; font-size: var(--text-panel); color: var(--muted); text-align: center; }
    .runtime-manage { display: flex; flex: none; gap: 4px; padding: 4px 6px; border-top: 1px solid var(--border); }
    .runtime-manage button { min-height: max(30px, var(--control-hit-size)); padding: 0 8px; border: 0; border-radius: 9px; background: transparent; box-shadow: none; color: var(--muted); font-size: .75rem; font-weight: 500; cursor: pointer; }
    .runtime-manage button:hover { background: color-mix(in srgb, var(--border) 36%, transparent); color: var(--content); }
    .runtime-popover button:focus-visible { outline-offset: -2px; box-shadow: none; }
    @media (pointer: coarse), (max-width: 760px) {
        .runtime-model-option, .effort-pill, .runtime-manage button { min-height: 44px; font-size: var(--text-panel); }
        .effort-pill { min-width: 44px; }
    }
    .tabular { font-variant-numeric: tabular-nums; }
    @keyframes runtimePopoverIn { from { opacity: 0; transform: translateY(6px) scale(0.97); } to { opacity: 1; transform: translateY(0) scale(1); } }
    @keyframes runtimePulse { 0%, 100% { opacity: 1; transform: scale(1); } 50% { opacity: 0.45; transform: scale(0.82); } }
</style>
