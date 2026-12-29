<script lang="ts">
    import { onMount } from 'svelte';
    import { locale, t } from '../lib/i18n';
    import {
        desktopPluginCatalog,
        desktopPluginPath,
        extractPluginPageId,
        localizedPluginPageTitle,
        pluginPageBadges,
        type DesktopPluginPage,
    } from '../lib/desktopPluginPages';
    import PrototypeIcon from './PrototypeIcon.svelte';

    let {
        selectedPath = '',
        compact = false,
        onopen,
        onpages,
    }: {
        selectedPath?: string;
        compact?: boolean;
        onopen?: (path: string) => void;
        onpages?: (pages: DesktopPluginPage[], removed: Set<string>) => void;
    } = $props();

    const MAX_VISIBLE_DEFAULT = 4;

    let pages = $state<DesktopPluginPage[]>([]);
    let expanded = $state(false);

    const activePluginId = $derived(extractPluginPageId(selectedPath));
    const hasOverflow = $derived(pages.length > MAX_VISIBLE_DEFAULT);
    const overflowCount = $derived(Math.max(0, pages.length - MAX_VISIBLE_DEFAULT));
    const visiblePages = $derived(
        expanded || !hasOverflow ? pages : pages.slice(0, MAX_VISIBLE_DEFAULT),
    );

    // If the currently active plugin page is in the overflow section, auto-expand so highlight stays visible.
    $effect(() => {
        if (!activePluginId || expanded || !hasOverflow) return;
        const idx = pages.findIndex(item => item.id === activePluginId);
        if (idx >= MAX_VISIBLE_DEFAULT) {
            expanded = true;
        }
    });

    onMount(() => {
        let previous = new Set<string>();
        return desktopPluginCatalog.subscribe(snapshot => {
            pages = snapshot.pages.filter(page => page.sidebar?.pinned !== false);
            const current = new Set(pages.map(page => desktopPluginPath(page.id)));
            const removed = snapshot.ready
                ? new Set([...previous].filter(path => !current.has(path)))
                : new Set<string>();
            if (snapshot.ready) previous = current;
            onpages?.(pages, removed);
        });
    });

    function iconNameFor(icon?: string): 'overview' | 'progress' | 'folder' | 'settings' | 'artifacts' | 'clock' | 'chat' | 'file' {
        const key = (icon ?? '').toLowerCase();
        if (key.includes('terminal') || key.includes('chart') || key.includes('pulse') || key.includes('progress')) return 'progress';
        if (key.includes('folder') || key.includes('book') || key.includes('archive')) return 'folder';
        if (key.includes('gear') || key.includes('setting') || key.includes('wrench')) return 'settings';
        if (key.includes('clock') || key.includes('timer') || key.includes('calendar')) return 'clock';
        if (key.includes('doc') || key.includes('file') || key.includes('note')) return 'file';
        if (key.includes('spark') || key.includes('cube') || key.includes('puzzle')) return 'artifacts';
        if (key.includes('chat') || key.includes('message')) return 'chat';
        return 'overview';
    }

    function handleClick(event: MouseEvent, path: string) {
        if (!onopen) return;
        if (event.button !== 0 || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
        event.preventDefault();
        onopen(path);
    }
</script>

{#if pages.length > 0}
    <nav class="plugin-pages-slot" class:compact aria-label={t($locale, 'plugin.pages')}>
        {#each visiblePages as page (page.id)}
            {@const path = desktopPluginPath(page.id)}
            {@const title = localizedPluginPageTitle(page, $locale)}
            {@const badge = $pluginPageBadges[page.id] ?? 0}
            {@const isActive = activePluginId === page.id}
            {@const duplicate = pages.some(other => other.id !== page.id && localizedPluginPageTitle(other, $locale) === title)}
            <a
                class="plugin-nav-item"
                href={path}
                aria-current={isActive ? 'page' : undefined}
                title={page.package ? `${title} (${page.package})` : title}
                onclick={event => handleClick(event, path)}
            >
                <PrototypeIcon name={iconNameFor(page.icon)} size={16} />
                {#if !compact}
                    <span class="plugin-title">
                        {title}
                        {#if duplicate && page.package}
                            <small>{page.package}</small>
                        {/if}
                    </span>
                    {#if badge > 0}
                        <span class="plugin-badge" aria-label={String(badge)}>{badge > 99 ? '99+' : badge}</span>
                    {/if}
                {:else if badge > 0}
                    <span class="plugin-badge-dot" aria-hidden="true"></span>
                {/if}
            </a>
        {/each}
        {#if hasOverflow && !compact}
            <button
                type="button"
                class="plugin-overflow-toggle"
                aria-expanded={expanded}
                onclick={() => (expanded = !expanded)}
            >
                <svg class="overflow-chevron" class:expanded width="12" height="12" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                    <path d="M4 6l4 4 4-4" />
                </svg>
                <span>
                    {expanded
                        ? t($locale, 'plugin.showLessPlugins')
                        : t($locale, 'plugin.morePlugins', { count: overflowCount })}
                </span>
            </button>
        {/if}
    </nav>
{/if}

<style>
    .plugin-pages-slot {
        display: grid;
        gap: 2px;
        flex: none;
        padding: 4px;
        margin: 6px 0 4px;
        border-radius: 12px;
        background: color-mix(in srgb, var(--surface-subtle, var(--panel)) 50%, transparent);
        border-bottom: 0;
    }
    .plugin-pages-slot.compact {
        justify-items: center;
        gap: 4px;
    }
    .plugin-nav-item,
    .plugin-overflow-toggle {
        position: relative;
        display: flex;
        align-items: center;
        gap: 9px;
        border: 1px solid transparent;
        border-radius: 10px;
        color: var(--content);
        text-decoration: none;
        cursor: pointer;
        text-align: left;
        transition: background-color 140ms ease, color 140ms ease, border-color 140ms ease;
    }
    .plugin-nav-item {
        min-height: 34px;
        padding: 0 11px;
        background: transparent;
        font-size: var(--text-panel);
        font-weight: 400;
    }
    .plugin-overflow-toggle {
        min-height: 28px;
        padding: 0 11px;
        background: color-mix(in srgb, var(--surface-subtle, var(--panel)) 60%, transparent);
        color: var(--muted);
        font-size: var(--text-caption);
        font-weight: 500;
    }
    .overflow-chevron {
        flex: none;
        transition: transform 140ms ease, color 140ms ease;
    }
    .overflow-chevron.expanded {
        transform: rotate(180deg);
    }
    .plugin-nav-item :global(svg) {
        color: var(--content);
        transition: color 140ms ease;
    }
    .plugin-overflow-toggle :global(svg) {
        color: var(--muted);
        transition: color 140ms ease;
    }
    .plugin-overflow-toggle:hover :global(svg) {
        color: var(--content);
    }
    .plugin-nav-item[aria-current='page'] :global(svg),
    .plugin-nav-item[aria-current='page']:hover :global(svg) {
        color: var(--accent, var(--primary));
    }
    .plugin-pages-slot.compact .plugin-nav-item {
        justify-content: center;
        width: 34px;
        height: 34px;
        padding: 0;
        border-radius: 10px;
    }
    .plugin-nav-item[aria-current='page'],
    .plugin-nav-item[aria-current='page']:hover {
        background: var(--sidebar-active-bg);
        border-color: transparent;
        color: var(--content);
        font-weight: 575;
    }
    .plugin-nav-item:hover:not([aria-current='page']),
    .plugin-overflow-toggle:hover {
        background: var(--sidebar-hover-bg);
        color: var(--content);
    }
    .plugin-nav-item:focus-visible,
    .plugin-overflow-toggle:focus-visible {
        outline: 2px solid var(--primary, var(--accent));
        outline-offset: -2px;
    }
    .plugin-title,
    .plugin-overflow-toggle span {
        flex: 1;
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }
    small {
        display: block;
        color: var(--muted);
        font-size: var(--text-micro);
    }
    .plugin-badge {
        flex: none;
        min-width: 18px;
        height: 18px;
        padding: 0 5px;
        border-radius: 999px;
        display: inline-flex;
        align-items: center;
        justify-content: center;
        font-size: var(--text-micro);
        font-weight: 600;
        line-height: 1;
        background: var(--surface-subtle, var(--accent-subtle));
        color: var(--content);
    }
    .plugin-badge-dot {
        position: absolute;
        top: 6px;
        right: 6px;
        width: 6px;
        height: 6px;
        border-radius: 999px;
        background: var(--accent, var(--primary));
    }
</style>
