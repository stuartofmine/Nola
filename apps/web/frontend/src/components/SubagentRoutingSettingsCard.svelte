<script lang="ts">
    import { onCoreChange } from '../lib/changes';
    import { onMount } from 'svelte';
    import { api as unscopedApi, type LlmModelConfig, type ModelsConfigResponse } from '../lib/api';
    import { workspacePageApi } from '../lib/workspacePageLocation';
    import { locale, t } from '../lib/i18n';
    import { pushToast } from '../lib/toast';

    const api = workspacePageApi(unscopedApi);

    interface SubagentRoutingConfig {
        default_subagent_model: string;
        fast_model: string;
        strong_model: string;
        default_image_model: string;
        default_video_model: string;
    }
    interface RoutingModelOption {
        value: string;
        label: string;
        isLocal?: boolean;
    }
    type LocalChoice = { id?: string; displayName?: string; name?: string; running?: boolean };

    const routingSlots = [
        { field: 'default_subagent_model' as const, labelKey: 'models.defaultSubagentModel', hintKey: 'models.defaultSubagentModelHint' },
        { field: 'fast_model' as const, labelKey: 'models.fastModel', hintKey: 'models.fastModelHint' },
        { field: 'strong_model' as const, labelKey: 'models.strongModel', hintKey: 'models.strongModelHint' },
        { field: 'default_image_model' as const, labelKey: 'models.defaultImageModel', hintKey: 'models.defaultImageModelHint' },
        { field: 'default_video_model' as const, labelKey: 'models.defaultVideoModel', hintKey: 'models.defaultVideoModelHint' },
    ];

    let routingConfig = $state<SubagentRoutingConfig>({
        default_subagent_model: '',
        fast_model: '',
        strong_model: '',
        default_image_model: '',
        default_video_model: '',
    });
    let routingOptions = $state<RoutingModelOption[]>([]);
    let mediaRoutingOptions = $state<RoutingModelOption[]>([]);
    let missingSlots = $state<string[]>([]);
    let routingReady = $state(false);
    let routingLoading = $state(false);
    let routingSaving = $state(false);
    let routingSaved = $state(false);
    let routingError = $state('');
    let disposed = false;
    let savedTimer: ReturnType<typeof setTimeout> | undefined;

    const configuredRoutingCount = $derived(
        Number(Boolean(routingConfig.default_subagent_model))
        + Number(Boolean(routingConfig.fast_model))
        + Number(Boolean(routingConfig.strong_model))
        + Number(Boolean(routingConfig.default_image_model))
        + Number(Boolean(routingConfig.default_video_model)),
    );

    function extractRoutingConfig(llm: LlmModelConfig | null | undefined): SubagentRoutingConfig {
        return {
            default_subagent_model: String(llm?.default_subagent_model ?? llm?.defaultSubagentModel ?? '').trim(),
            fast_model: String(llm?.fast_model ?? llm?.fastModel ?? '').trim(),
            strong_model: String(llm?.strong_model ?? llm?.strongModel ?? '').trim(),
            default_image_model: String(llm?.default_image_model ?? llm?.defaultImageModel ?? '').trim(),
            default_video_model: String(llm?.default_video_model ?? llm?.defaultVideoModel ?? '').trim(),
        };
    }

    function buildRoutingModelOptions(
        profiles: unknown[] | undefined,
        localModels: LocalChoice[] | undefined,
        includeMediaOnly = false,
    ): RoutingModelOption[] {
        const options: RoutingModelOption[] = [];
        const seen = new Set<string>();
        const pushOption = (value: string, label: string, isLocal = false) => {
            if (!value || seen.has(value)) return;
            seen.add(value);
            options.push({ value, label, ...(isLocal ? { isLocal: true } : {}) });
        };
        for (const raw of profiles ?? []) {
            if (!raw || typeof raw !== 'object') continue;
            const p = raw as {
                id?: string; connectionId?: string | null; displayName?: string; display_name?: string;
                modelName?: string; model_name?: string; enabled?: boolean; capabilities?: string[];
                endpoint?: { id?: string; name?: string; enabled?: boolean };
            };
            if (p.enabled === false || p.endpoint?.enabled === false) continue;
            if (!includeMediaOnly && Array.isArray(p.capabilities) && p.capabilities.length > 0 && !p.capabilities.includes('chat')) continue;
            const epId = String(p.endpoint?.id || p.connectionId || '').trim();
            const modelName = String(p.modelName || p.model_name || '').trim();
            const rawId = String(p.id || '').trim();
            const value = epId && rawId.startsWith(`${epId}:`) ? rawId : (epId && modelName ? `${epId}:${modelName}` : rawId);
            if (!value) continue;
            const displayName = String(p.displayName || p.display_name || modelName || value).trim();
            const epLabel = String(p.endpoint?.name || epId || '').trim();
            const label = epLabel && !displayName.includes(epLabel) ? `${displayName} · ${epLabel}` : displayName;
            pushOption(value, label);
        }
        if (!includeMediaOnly) {
            for (const m of localModels ?? []) {
                if (!m.id || m.running !== true) continue;
                const value = m.id.startsWith('local:') ? m.id : `local:${m.id}`;
                pushOption(value, m.displayName || m.name || m.id, true);
            }
        }
        return options;
    }

    function routingOptionsWithFallback(currentValue: string, field?: keyof SubagentRoutingConfig): RoutingModelOption[] {
        const pool = field === 'default_image_model' || field === 'default_video_model'
            ? (mediaRoutingOptions.length > 0 ? mediaRoutingOptions : routingOptions)
            : routingOptions;
        if (!currentValue || pool.some(opt => opt.value === currentValue)) return pool;
        return [{ value: currentValue, label: currentValue }, ...pool];
    }

    // A refresh nobody asked for keeps the message about the user's last action.
    let readFailed = false;
    async function load(quiet = false) {
        if (disposed || routingLoading || routingSaving) return;
        routingLoading = true;
        if (!quiet || readFailed) routingError = '';
        readFailed = false;
        // A local inference engine may take longer to answer than the catalog.
        // Populate the configured routes as soon as Core returns them.
        const local = api<{ models?: LocalChoice[] }>('/api/local-models').catch(() => undefined);
        try {
            const catalog = await api<ModelsConfigResponse>('/api/model-profiles');
            if (disposed || routingSaving) return;
            if (!catalog.llm) throw new Error('invalid_settings_response');
            routingConfig = extractRoutingConfig(catalog.llm);
            missingSlots = catalog.llm.missing_routing_slots ?? [];
            routingOptions = buildRoutingModelOptions(catalog.profiles, undefined);
            mediaRoutingOptions = buildRoutingModelOptions(catalog.profiles, undefined, true);
            routingReady = true;
            const models = (await local)?.models;
            if (!disposed && models?.length) routingOptions = buildRoutingModelOptions(catalog.profiles, models);
        } catch {
            readFailed = true;
            if (!disposed) routingError = t($locale, 'settings.readFailed');
        } finally {
            if (!disposed) routingLoading = false;
        }
    }

    onCoreChange(['models', 'settings'], () => load(true), () => routingLoading || routingSaving);

    async function updateSlot(field: keyof SubagentRoutingConfig, value: string) {
        if (disposed || !routingReady || routingSaving || value === routingConfig[field]) return;
        const previous: SubagentRoutingConfig = { ...routingConfig };
        const next: SubagentRoutingConfig = { ...routingConfig, [field]: value.trim() };
        routingConfig = next;
        routingSaving = true;
        routingError = '';
        routingSaved = false;
        clearTimeout(savedTimer);
        try {
            const res = await api<ModelsConfigResponse>('/api/models/config', {
                method: 'POST',
                // Other devices can change a different slot while this page stays open.
                body: JSON.stringify({ [field]: next[field] || null }),
            });
            if (disposed) return;
            if (!res?.llm) throw new Error('invalid_settings_response');
            routingConfig = extractRoutingConfig(res.llm);
            missingSlots = res.llm.missing_routing_slots ?? [];
            routingSaved = true;
            savedTimer = setTimeout(() => { if (!disposed) routingSaved = false; }, 2200);
        } catch {
            if (!disposed) {
                routingConfig = previous;
                const msg = t($locale, 'models.routingSaveFailed');
                routingError = msg;
                pushToast(msg, 'error');
            }
        } finally {
            if (!disposed) routingSaving = false;
        }
    }

    onMount(() => {
        void load();
        return () => { disposed = true; clearTimeout(savedTimer); };
    });
</script>

<section class="card preferences-card" data-testid="subagent-routing-card" aria-busy={routingLoading || routingSaving}>
    <div class="card-head">
        <h2>{t($locale, 'models.subagentRoutingTitle')}</h2>
        <div class="routing-meta" role="status">
            {#if routingSaving}{t($locale, 'models.saving')}
            {:else if routingSaved}<span class="routing-saved">{t($locale, 'models.routingSaved')}</span>
            {:else if configuredRoutingCount > 0}{t($locale, 'models.routingConfiguredCount', { count: configuredRoutingCount })}{/if}
        </div>
    </div>
    <p class="muted">{t($locale, 'models.subagentRoutingSubtitle')}</p>
    {#if routingError}
        <p role="alert" class="error">{routingError}</p>
        {#if !routingReady}
            <button type="button" disabled={routingLoading} onclick={() => void load()}>{t($locale, 'settings.retryRead')}</button>
        {/if}
    {/if}
    {#if routingReady}
        {#each routingSlots as slot (slot.field)}
            <label>{t($locale, slot.labelKey)}
                <select value={routingConfig[slot.field]} data-route={slot.field} aria-describedby={`route-hint-${slot.field}`} disabled={routingSaving} onchange={e => void updateSlot(slot.field, e.currentTarget.value)}>
                    <option value="">{t($locale, 'models.routingInheritAuto')}</option>
                    {#each routingOptionsWithFallback(routingConfig[slot.field], slot.field) as opt (opt.value)}
                        <option value={opt.value}>{opt.isLocal ? `${opt.label} · ${t($locale, 'models.local')}` : opt.label}</option>
                    {/each}
                </select>
            </label>
            {#if missingSlots.includes(slot.field)}<p id={`route-hint-${slot.field}`} class="model-missing" role="status">{t($locale, 'botEditor.modelUnavailable')}</p>
            {:else}<p id={`route-hint-${slot.field}`}>{t($locale, slot.hintKey)}</p>{/if}
        {/each}
    {:else if !routingError}
        <progress class="routing-loader" aria-label={t($locale, 'models.subagentRoutingTitle')}></progress>
    {/if}
</section>

<style>
    .routing-meta { font-size: var(--text-caption); color: var(--muted); font-variant-numeric: tabular-nums; }
    .routing-saved { color: var(--success); font-weight: 550; }
    .preferences-card > p.model-missing { color: var(--warning); }
    .routing-loader { width: 100%; height: 6px; accent-color: currentColor; }
</style>
