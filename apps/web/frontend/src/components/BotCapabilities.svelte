<script lang="ts" module>
    import { conceptIcons } from '../lib/conceptIcons';

    type Kind = 'mcp' | 'data_sources' | 'skills';
    export type Capabilities = Partial<Record<Kind, string[] | null>>;
    type Item = { id: string; name: string; available: boolean; summary?: string; localized?: Partial<Record<'display_name' | 'summary', Record<string, string>>> };
    type Mode = 'inherit' | 'custom' | 'off';
    const modes: Mode[] = ['inherit', 'custom', 'off'];
    const icons = {
        mcp: conceptIcons.mcp,
        data_sources: conceptIcons.sources,
        skills: conceptIcons.capabilities,
    } as const;
</script>

<script lang="ts">
    import { slideTabs } from '../lib/slideTabs';
    import PrototypeIcon from './PrototypeIcon.svelte';
    import SearchField from './SearchField.svelte';
    import { onCoreChange } from '../lib/changes';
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

    onCoreChange(['capabilities', 'data_sources'], () => { if (catalog) return load(true); }, () => busy);
    async function load(refresh = false) {
        if (busy || (catalog && !refresh)) return;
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
        const rows = (catalog?.[kind] ?? []).map(row => ({ ...row, name: row.localized?.display_name?.[$locale] ?? row.name,
            summary: row.localized?.summary?.[$locale] ?? row.summary }));
        const present = new Set(rows.map(row => row.id));
        return [...rows, ...ids.filter(id => !present.has(id)).map(id => ({ id, name: id, available: false, summary: undefined }))];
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
            <PrototypeIcon name={icons[kind]} size={17} />
            <strong>{labels[kind]}</strong>
            <span>{labels[current]}{current === 'custom' ? ' · ' + selected.length : ''}</span>
            <span class="caret"><PrototypeIcon name="chevron" size={14} /></span>
        </button>
        {#if open === kind}
            <div in:slide={{ duration: 160 }}>
                <div class="tabs fill modes" use:slideTabs={current}>
                    {#each modes as m}
                        <button type="button" data-mode={m} aria-pressed={current === m} onclick={() => choose(kind, m)}>{labels[m]}</button>
                    {/each}
                </div>
                {#if current === 'custom'}
                    {#if failed}
                        <button type="button" onclick={() => load()}>{t($locale, 'chatInspector.bot_caps_retry')}</button>
                    {:else if !catalog}
                        <progress></progress>
                    {:else}
                        {@const all = items(kind, selected)}
                        {#if all.length > 5 || query}
                            <SearchField bind:value={query} label={t($locale, 'chatInspector.bot_caps_search')}
                                onkeydown={(event: KeyboardEvent) => { if (event.key === 'Enter' && !event.isComposing) event.preventDefault(); }} />
                        {/if}
                        <div class="choices">
                            {#each all.filter(i => (i.name + ' ' + i.id + ' ' + (i.summary ?? '')).toLowerCase().includes(query.trim().toLowerCase())) as item (item.id)}
                                {@const checked = selected.includes(item.id)}
                                <label title={item.id}>
                                    <input type="checkbox" {checked} disabled={!checked && !item.available} onchange={() => {
                                        editing[kind] = true;
                                        value[kind] = checked ? selected.filter(id => id !== item.id) : [...selected, item.id];
                                    }} />
                                    <span class="choice"><b>{item.name}</b>{#if item.summary}<small>{item.summary}</small>{/if}</span>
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
    fieldset {
        min-width: 0;
        margin: 0;
        padding: 0;
        border: 0;
        border-top: 1px solid var(--row-divider);
    }
    legend { float: inline-start; width: 100%; padding: 12px 0 4px; font-weight: 600; font-size: var(--text-panel); }
    .category { background: transparent; color: var(--content); border: 0; box-shadow: none; padding: 0; font-size: var(--text-panel); }
    .category, label { display: flex; align-items: center; gap: 10px; width: 100%; min-height: 44px; overflow-wrap: anywhere; text-align: start; }
    .category { clear: both; border-radius: 0; }
    .category:not(:first-of-type) { border-top: 1px solid var(--row-divider); }
    .category strong { font-weight: 550; }
    .category .caret { display: inline-flex; margin: 0; color: var(--muted); transition: transform var(--motion-fast); }
    [aria-expanded=true] .caret { transform: rotate(var(--arrow-open)); }
    span, small { margin-inline-start: auto; color: var(--muted); text-align: end; font-size: var(--text-detail); font-weight: 400; }
    .choice { display: grid; flex: 1; min-width: 0; margin: 0; text-align: start; }
    .choice b { color: var(--content); font-size: var(--text-panel); font-weight: inherit; }
    label:has(input:disabled) b { color: var(--muted); }
    .choice small { overflow: hidden; margin: 0; text-align: start; text-overflow: ellipsis; white-space: nowrap; }
    p { color: var(--content); font-size: var(--text-detail); line-height: 1.5; margin: 8px 0 0; }
    .modes { margin: 2px 0 10px; }
    .choices { max-height: min(35dvh, 280px); overflow-y: auto; margin-bottom: 8px; }
    label { min-height: 36px; padding: 6px; border-radius: 8px; cursor: pointer; }
    label:has(input:checked) { background: var(--row-selected); font-weight: 550; }
    label:has(input:disabled) { color: var(--muted); cursor: default; }
    input[type=checkbox] { width: 16px; height: 16px; flex-shrink: 0; accent-color: var(--accent); }
    @media (hover: hover) {
        label:has(input:enabled):hover { background: var(--row-hover); }
        .category:hover:not(:disabled) { background: transparent; }
    }
    @media (pointer: coarse), (max-width: 760px) {
        label { min-height: 44px; }
    }
</style>
