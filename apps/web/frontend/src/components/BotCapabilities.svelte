<script lang="ts" module>
    type Kind = 'mcp' | 'data_sources' | 'skills';
    export type Capabilities = Partial<Record<Kind, string[] | null>>;
    type Item = { id: string; name: string; available: boolean };
    type Mode = 'inherit' | 'custom' | 'off';
    const modes: Mode[] = ['inherit', 'custom', 'off'];
    const icons = {
        mcp: 'M9 3v5m6-5v5M6 8h12v4a6 6 0 0 1-12 0ZM12 18v4',
        data_sources: 'M4 6a8 3 0 1 0 16 0a8 3 0 1 0-16 0v12a8 3 0 0 0 16 0V6M4 12a8 3 0 0 0 16 0',
        skills: 'M3 19 15 7l3 3L6 22ZM12 10l3 3M6 3v6M3 6h6m10-4v4m-2-2h4m-2 12v5m-2.5-2.5h5',
    };
</script>

<script lang="ts">
    import { api } from '../lib/api';
    import { locale, t } from '../lib/i18n';
    import { slide } from 'svelte/transition';

    let { value = $bindable(), botId, saving }: { value: Capabilities; botId?: string; saving: boolean } = $props();
    let open = $state<Kind>();
    let query = $state('');
    let catalog = $state<Record<Kind, Item[]>>();
    let busy = $state(false);
    let failed = $state(false);
    let remembered: Capabilities = {};
    let editing = $state<Partial<Record<Kind, boolean>>>({});
    const kinds = Object.keys(icons) as Kind[];
    const labels = $derived({
        mcp: 'MCP', data_sources: t($locale, 'chatInspector.bot_caps_sources'), skills: t($locale, 'chatInspector.bot_caps_skills'),
        inherit: t($locale, 'chatInspector.bot_caps_inherit'), custom: t($locale, 'chatInspector.bot_caps_custom'), off: t($locale, 'chatInspector.bot_caps_off'),
    });

    function mode(kind: Kind): Mode {
        if (value[kind] == null) return 'inherit';
        return value[kind]?.length || editing[kind] ? 'custom' : 'off';
    }

    function choose(kind: Kind, next: Mode) {
        if (mode(kind) === 'custom') remembered[kind] = value[kind];
        editing[kind] = next === 'custom';
        value[kind] = next === 'inherit' ? null : next === 'off' ? [] : remembered[kind] ?? [];
        query = '';
    }

    async function load() {
        if (busy || catalog) return;
        busy = true;
        failed = false;
        try {
            catalog = await api('/api/bots/capabilities/catalog?bot_id=' + encodeURIComponent(botId ?? ''));
        } catch {
            failed = true;
        } finally {
            busy = false;
        }
    }

    function items(kind: Kind, ids: string[]) {
        const rows = catalog?.[kind] ?? [];
        const present = new Set(rows.map(row => row.id));
        return [...rows, ...ids.filter(id => !present.has(id)).map(id => ({ id, name: id, available: false }))];
    }
</script>

<fieldset class="bot-caps" disabled={saving}>
    <legend>{t($locale, 'chatInspector.bot_caps_title')}</legend>
    {#each kinds as kind (kind)}
        {@const selected = value[kind] ?? []}
        {@const current = mode(kind)}
        <button type="button" class="category" data-kind={kind} aria-expanded={open === kind} onclick={() => {
            open = open === kind ? undefined : kind;
            query = '';
            if (open) void load();
        }}>
            <svg viewBox="0 0 24 24" aria-hidden="true"><path d={icons[kind]} /></svg>
            <strong>{labels[kind]}</strong>
            <span>{labels[current]}{current === 'custom' ? ' · ' + selected.length : ''}</span>
            <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m9 6 6 6-6 6" /></svg>
        </button>
        {#if open === kind}
            <div in:slide={{ duration: matchMedia('(prefers-reduced-motion: reduce)').matches ? 0 : 160 }}>
                <div class="modes">
                    {#each modes as m}
                        <button type="button" data-mode={m} aria-pressed={current === m} onclick={() => choose(kind, m)}>{labels[m]}</button>
                    {/each}
                </div>
                {#if current === 'custom'}
                    {#if failed}
                        <button type="button" onclick={load}>{t($locale, 'chatInspector.bot_caps_retry')}</button>
                    {:else if !catalog}
                        <progress></progress>
                    {:else}
                        {@const all = items(kind, selected)}
                        {#if all.length > 5 || query}
                            <input type="search" bind:value={query} placeholder={t($locale, 'chatInspector.bot_caps_search')}
                                onkeydown={event => { if (event.key === 'Enter' && !event.isComposing) event.preventDefault(); }} />
                        {/if}
                        <div class="choices">
                            {#each all.filter(i => (i.name + ' ' + i.id).toLowerCase().includes(query.trim().toLowerCase())) as item (item.id)}
                                {@const checked = selected.includes(item.id)}
                                <label title={item.id}>
                                    <input type="checkbox" {checked} disabled={!checked && !item.available} onchange={() => {
                                        editing[kind] = true;
                                        value[kind] = checked ? selected.filter(id => id !== item.id) : [...selected, item.id];
                                    }} />
                                    {item.name}
                                    {#if !item.available}<small>{t($locale, 'chatInspector.bot_caps_unavailable')}</small>{/if}
                                </label>
                            {:else}
                                <p>{t($locale, 'chatInspector.bot_caps_empty')}</p>
                            {/each}
                        </div>
                    {/if}
                    {#if !selected.length}<p>{t($locale, 'chatInspector.bot_caps_none')}</p>{/if}
                {/if}
            </div>
        {/if}
    {/each}
    <p>{t($locale, 'chatInspector.bot_caps_hint')}</p>
</fieldset>

<style>
    fieldset { min-width: 0; margin: 0; padding: 4px 14px 12px; background: var(--canvas); border: 1px solid var(--glass-rim); border-radius: 14px; }
    legend { font-weight: 600; padding: 0 5px; font-size: 13px; }
    button { background: transparent; color: var(--content); border: 0; box-shadow: none; padding: 0; cursor: pointer; font-size: 13px; }
    .category, label { display: flex; align-items: center; gap: 10px; width: 100%; min-height: 42px; }
    .category + .category { border-top: 1px solid var(--glass-rim); border-radius: 0; }
    svg { width: 17px; fill: none; stroke: currentColor; stroke-width: 1.7; stroke-linecap: round; stroke-linejoin: round; }
    svg:first-child { color: var(--accent); }
    svg:last-child { color: var(--muted); transition: transform .16s; }
    [aria-expanded=true] svg:last-child { transform: rotate(90deg); }
    span, small { margin-left: auto; color: var(--muted); }
    p { color: var(--muted); font-size: 12px; margin: 7px 0 0; }
    .modes { display: flex; padding: 3px; border-radius: 10px; background: var(--glass-rim); margin-bottom: 8px; }
    .modes button { flex: 1; min-width: 0; min-height: 32px; border-radius: 8px; overflow-wrap: anywhere; }
    [aria-pressed=true] { background: var(--canvas); font-weight: 600; box-shadow: 0 1px 4px #0001; }
    input[type=search] { width: 100%; padding: 8px; margin-bottom: 4px; }
    .choices { max-height: 200px; overflow-y: auto; }
    label { font-size: 13px; cursor: pointer; overflow-wrap: anywhere; min-height: 36px; }
    label:hover { background: var(--glass-rim); }
    input[type=checkbox] { width: 16px; height: 16px; flex-shrink: 0; accent-color: var(--accent); }
</style>
