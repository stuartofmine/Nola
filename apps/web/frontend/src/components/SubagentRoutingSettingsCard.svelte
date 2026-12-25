<script lang="ts">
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
    ];

    let routingConfig = $state<SubagentRoutingConfig>({ default_subagent_model: '', fast_model: '', strong_model: '' });
    let routingOptions = $state<RoutingModelOption[]>([]);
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
        + Number(Boolean(routingConfig.strong_model)),
    );

    function extractRoutingConfig(llm: LlmModelConfig | null | undefined): SubagentRoutingConfig {
        return {
            default_subagent_model: String(llm?.default_subagent_model ?? llm?.defaultSubagentModel ?? '').trim(),
            fast_model: String(llm?.fast_model ?? llm?.fastModel ?? '').trim(),
            strong_model: String(llm?.strong_model ?? llm?.strongModel ?? '').trim(),
        };
    }

    function buildRoutingModelOptions(
        profiles: unknown[] | undefined,
        localModels: LocalChoice[] | undefined,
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
            if (Array.isArray(p.capabilities) && p.capabilities.length > 0 && !p.capabilities.includes('chat')) continue;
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
        for (const m of localModels ?? []) {
            if (!m.id || m.running !== true) continue;
            const value = m.id.startsWith('local:') ? m.id : `local:${m.id}`;
            pushOption(value, m.displayName || m.name || m.id, true);
        }
        return options;
    }

    function routingOptionsWithFallback(currentValue: string): RoutingModelOption[] {
        if (!currentValue || routingOptions.some(opt => opt.value === currentValue)) return routingOptions;
        return [{ value: currentValue, label: currentValue }, ...routingOptions];
    }

    async function load() {
        if (disposed || routingLoading || routingSaving) return;
        routingLoading = true;
        routingError = '';
        // A local inference engine may take longer to answer than the catalog.
        // Populate the configured routes as soon as Core returns them.
        const local = api<{ models?: LocalChoice[] }>('/api/local-models').catch(() => undefined);
        try {
            const catalog = await api<ModelsConfigResponse>('/api/model-profiles');
            if (disposed) return;
            if (!catalog.llm) throw new Error('invalid_settings_response');
            routingConfig = extractRoutingConfig(catalog.llm);
            routingOptions = buildRoutingModelOptions(catalog.profiles, undefined);
            routingReady = true;
            const models = (await local)?.models;
            if (!disposed && models?.length) routingOptions = buildRoutingModelOptions(catalog.profiles, models);
        } catch {
            if (!disposed) routingError = t($locale, 'settings.readFailed');
        } finally {
            if (!disposed) routingLoading = false;
        }
    }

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

<section class="card preferences-card subagent-routing-settings-card" data-testid="subagent-routing-card">
    <div class="routing-head">
        <h2>{t($locale, 'models.subagentRoutingTitle')}</h2>
        <div class="routing-meta">
            {#if configuredRoutingCount > 0}
                <span class="routing-pill">{t($locale, 'models.routingConfiguredCount', { count: configuredRoutingCount })}</span>
            {/if}
            {#if routingSaving}
                <span class="muted" role="status">{t($locale, 'models.saving')}</span>
            {:else if routingSaved}
                <span class="routing-saved" role="status">{t($locale, 'models.routingSaved')}</span>
            {/if}
        </div>
    </div>
    <p class="muted">{t($locale, 'models.subagentRoutingSubtitle')}</p>
    {#if routingError}
        <p role="alert" class="error">{routingError}</p>
        {#if !routingReady}
            <button type="button" disabled={routingLoading} onclick={() => void load()}>{t($locale, 'settings.retryRead')}</button>
        {/if}
    {/if}
    <div class="routing-grid">
        {#each routingSlots as slot (slot.field)}
            <label class="routing-field">
                <span>{t($locale, slot.labelKey)}</span>
                <select value={routingConfig[slot.field]} data-route={slot.field} disabled={!routingReady || routingSaving} onchange={e => void updateSlot(slot.field, e.currentTarget.value)}>
                    <option value="">{t($locale, 'models.routingInheritAuto')}</option>
                    {#each routingOptionsWithFallback(routingConfig[slot.field]) as opt (opt.value)}
                        <option value={opt.value}>{opt.isLocal ? `${opt.label} · ${t($locale, 'models.local')}` : opt.label}</option>
                    {/each}
                </select>
                <small class="muted">{t($locale, slot.hintKey)}</small>
            </label>
        {/each}
    </div>
</section>

<style>
    .routing-head { display: flex; align-items: center; justify-content: space-between; gap: 10px; }
    .routing-head h2 { margin: 0; }
    .routing-meta { display: flex; align-items: center; gap: 8px; font-size: 12px; }
    .routing-pill { padding: 2px 8px; border-radius: 999px; background: var(--choice-bg); color: var(--muted); font-variant-numeric: tabular-nums; }
    .routing-saved { color: var(--success, #16a34a); font-weight: 550; }
    .routing-grid { display: grid; gap: 12px; margin-top: 8px; }
    .routing-field { display: grid; gap: 4px; min-width: 0; grid-template-columns: minmax(0, 1fr); }
    .routing-field select { min-width: 0; max-width: 100%; text-overflow: ellipsis; }
    .routing-field small { font-size: 12px; }
</style>
