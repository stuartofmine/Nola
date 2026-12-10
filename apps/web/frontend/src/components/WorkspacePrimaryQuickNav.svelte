<script lang="ts">
    import { locale, t } from '../lib/i18n';
    import PrototypeIcon from './PrototypeIcon.svelte';

    let {
        selectedPath = '',
        compact = false,
        hasActiveConversation = false,
        onchat,
        onopen,
    }: {
        selectedPath?: string;
        compact?: boolean;
        hasActiveConversation?: boolean;
        onchat: () => void;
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

    const isChatActive = $derived(!pathname && !hasActiveConversation);
    const isModelsActive = $derived(pathname === '/models' || pathname.startsWith('/models/'));
    const isCapabilitiesActive = $derived(pathname === '/capabilities' || pathname === '/experts');
    const isAutomationsActive = $derived(pathname === '/automations' || pathname === '/scheduled-actions');
    const isDataSourcesActive = $derived(pathname === '/data-sources');
    const isActivityActive = $derived(pathname === '/activity' || pathname.startsWith('/activity/'));

    function handleLinkClick(event: MouseEvent, path: string) {
        if (event.button !== 0 || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
        event.preventDefault();
        onopen(path);
    }

    function handleChatClick(event: MouseEvent) {
        if (event.button !== 0 || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
        event.preventDefault();
        onchat();
    }
</script>

<nav class="primary-quick-nav" class:compact aria-label={t($locale, 'shell.quickNav.label')}>
    <a
        href="/chat"
        title={t($locale, 'chatInspector.list.conversations')}
        aria-label={t($locale, 'chatInspector.list.conversations')}
        aria-current={isChatActive ? 'page' : undefined}
        onclick={handleChatClick}
    >
        <PrototypeIcon name="chat" size={16} />
        {#if !compact}<span>{t($locale, 'chatInspector.list.conversations')}</span>{/if}
    </a>
    <a
        href="/models"
        title={t($locale, 'shell.nav.models')}
        aria-label={t($locale, 'shell.nav.models')}
        aria-current={isModelsActive ? 'page' : undefined}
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
        onclick={event => handleLinkClick(event, '/capabilities')}
    >
        <PrototypeIcon name="artifacts" size={16} />
        {#if !compact}<span>{t($locale, 'shell.quickNav.expertsSkills')}</span>{/if}
    </a>
    <a
        href="/automations"
        title={t($locale, 'shell.nav.automation')}
        aria-label={t($locale, 'shell.nav.automation')}
        aria-current={isAutomationsActive ? 'page' : undefined}
        onclick={event => handleLinkClick(event, '/automations')}
    >
        <PrototypeIcon name="clock" size={16} />
        {#if !compact}<span>{t($locale, 'shell.nav.automation')}</span>{/if}
    </a>
    <a
        href="/data-sources"
        title={t($locale, 'shell.quickNav.memoryData')}
        aria-label={t($locale, 'shell.quickNav.memoryData')}
        aria-current={isDataSourcesActive ? 'page' : undefined}
        onclick={event => handleLinkClick(event, '/data-sources')}
    >
        <PrototypeIcon name="folder" size={16} />
        {#if !compact}<span>{t($locale, 'shell.quickNav.memoryData')}</span>{/if}
    </a>
    <a
        href="/activity"
        title={t($locale, 'shell.informationActivity')}
        aria-label={t($locale, 'shell.informationActivity')}
        aria-current={isActivityActive ? 'page' : undefined}
        onclick={event => handleLinkClick(event, '/activity')}
    >
        <PrototypeIcon name="progress" size={16} />
        {#if !compact}<span>{t($locale, 'shell.informationActivity')}</span>{/if}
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
        min-height: 34px;
        padding: 0 11px;
        border-radius: 10px;
        border: 1px solid transparent;
        color: var(--content);
        text-decoration: none;
        font-size: 13.5px;
        font-weight: 400;
        transition: background-color 140ms ease, color 140ms ease;
    }
    a :global(svg) {
        color: var(--muted);
        transition: color 140ms ease;
    }
    a:hover :global(svg),
    a[aria-current='page'] :global(svg) {
        color: var(--content);
    }
    .primary-quick-nav.compact a {
        justify-content: center;
        width: 34px;
        height: 34px;
        padding: 0;
        border-radius: 10px;
    }
    a span {
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }
    a:hover {
        background: var(--composer-pill-hover-bg);
        color: var(--content);
    }
    a[aria-current='page'],
    a[aria-current='page']:hover {
        background: var(--accent-subtle);
        border-color: transparent;
        color: var(--content);
        font-weight: 600;
    }
</style>
