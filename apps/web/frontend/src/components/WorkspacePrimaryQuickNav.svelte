<script lang="ts">
    import { locale, t } from '../lib/i18n';
    import { pageLoader } from '../lib/pageRoutes';
    import { isAtDestination, workspaceDestinations } from '../lib/workspaceDestinations';
    import PrototypeIcon from './PrototypeIcon.svelte';

    let {
        selectedPath = '',
        compact = false,
        onopen,
    }: {
        selectedPath?: string;
        compact?: boolean;
        onopen: (path: string) => void;
    } = $props();

    const pathname = $derived.by(() => {
        if (!selectedPath) return '';
        try {
            return new URL(selectedPath, 'http://nola.invalid').pathname;
        } catch {
            return selectedPath;
        }
    });

    function handleLinkClick(event: MouseEvent, path: string) {
        if (event.button !== 0 || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
        event.preventDefault();
        onopen(path);
    }

    function warmRoute(path: string) {
        const loader = pageLoader(path);
        if (loader) void loader().catch(() => {});
    }
</script>

<nav class="primary-quick-nav" class:compact aria-label={t($locale, 'shell.quickNav.label')}>
    {#each workspaceDestinations as destination (destination.path)}
        {@const { path, icon, labelKey } = destination}
        {@const label = t($locale, labelKey)}
        <a href={path} title={label} aria-label={label} aria-current={isAtDestination(destination, pathname) ? 'page' : undefined}
            onpointerenter={() => warmRoute(path)} onclick={event => handleLinkClick(event, path)}>
            <PrototypeIcon name={icon} size={16} />
            {#if !compact}<span>{label}</span>{/if}
        </a>
    {/each}
</nav>

<style>
    .primary-quick-nav {
        display: grid;
        gap: 2px;
        padding-bottom: 8px;
        border-bottom: 1px solid var(--hairline);
        flex: none;
    }
    .primary-quick-nav.compact {
        justify-items: center;
        gap: 4px;
    }
    a {
        display: flex;
        align-items: center;
        gap: 9px;
        min-height: 36px;
        padding: 0 11px;
        border-radius: 10px;
        border: 1px solid transparent;
        color: var(--content);
        text-decoration: none;
        font-size: var(--text-panel);
        font-weight: 500;
        transition: background-color 140ms ease, color 140ms ease, border-color 140ms ease;
    }
    a :global(svg) {
        color: var(--content);
        transition: color 140ms ease;
    }
    a[aria-current='page'] :global(svg),
    a[aria-current='page']:hover :global(svg) {
        color: var(--accent, var(--primary));
    }
    .primary-quick-nav.compact a {
        justify-content: center;
        width: 34px;
        height: 34px;
        padding: 0;
        border-radius: 10px;
    }
    @media (pointer: coarse) {
        .primary-quick-nav a { min-height: 44px; }
        .primary-quick-nav.compact a { min-width: 44px; }
    }
    a span {
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }
    a:hover {
        background: var(--sidebar-hover-bg);
        color: var(--content);
    }
    a[aria-current='page'],
    a[aria-current='page']:hover {
        background: var(--sidebar-active-bg);
        border-color: transparent;
        color: var(--content);
        font-weight: 575;
    }
</style>
