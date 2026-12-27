<script lang="ts">
    import { locale, t } from '../lib/i18n';
    import { pageLoader } from '../lib/pageRoutes';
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

    const isBotsActive = $derived(pathname === '/bots');
    const isModelsActive = $derived(pathname === '/models' || pathname.startsWith('/models/'));
    const isCapabilitiesActive = $derived(pathname === '/capabilities' || pathname === '/experts');
    const isAutomationsActive = $derived(pathname === '/automations' || pathname === '/scheduled-actions');
    const isDataSourcesActive = $derived(pathname === '/data-sources');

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
    <a
        href="/bots"
        title={t($locale, 'shell.nav.bots')}
        aria-label={t($locale, 'shell.nav.bots')}
        aria-current={isBotsActive ? 'page' : undefined}
        data-testid="quick-nav-bots"
        onpointerenter={() => warmRoute('/bots')}
        onclick={event => handleLinkClick(event, '/bots')}
    >
        <PrototypeIcon name="person" size={16} />
        {#if !compact}<span>{t($locale, 'shell.nav.bots')}</span>{/if}
    </a>
    <a
        href="/models"
        title={t($locale, 'shell.nav.models')}
        aria-label={t($locale, 'shell.nav.models')}
        aria-current={isModelsActive ? 'page' : undefined}
        onpointerenter={() => warmRoute('/models')}
        onclick={event => handleLinkClick(event, '/models')}
    >
        <PrototypeIcon name="models" size={16} />
        {#if !compact}<span>{t($locale, 'shell.nav.models')}</span>{/if}
    </a>
    <a
        href="/capabilities"
        title={t($locale, 'shell.quickNav.expertsSkills')}
        aria-label={t($locale, 'shell.quickNav.expertsSkills')}
        aria-current={isCapabilitiesActive ? 'page' : undefined}
        onpointerenter={() => warmRoute('/capabilities')}
        onclick={event => handleLinkClick(event, '/capabilities')}
    >
        <PrototypeIcon name="puzzle" size={16} />
        {#if !compact}<span>{t($locale, 'shell.quickNav.expertsSkills')}</span>{/if}
    </a>
    <a
        href="/automations"
        title={t($locale, 'shell.nav.automation')}
        aria-label={t($locale, 'shell.nav.automation')}
        aria-current={isAutomationsActive ? 'page' : undefined}
        onpointerenter={() => warmRoute('/automations')}
        onclick={event => handleLinkClick(event, '/automations')}
    >
        <PrototypeIcon name="automation" size={16} />
        {#if !compact}<span>{t($locale, 'shell.nav.automation')}</span>{/if}
    </a>
    <a
        href="/data-sources"
        title={t($locale, 'shell.quickNav.memoryData')}
        aria-label={t($locale, 'shell.quickNav.memoryData')}
        aria-current={isDataSourcesActive ? 'page' : undefined}
        onpointerenter={() => warmRoute('/data-sources')}
        onclick={event => handleLinkClick(event, '/data-sources')}
    >
        <PrototypeIcon name="brain" size={16} />
        {#if !compact}<span>{t($locale, 'shell.quickNav.memoryData')}</span>{/if}
    </a>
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
        font-size: 14px;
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
