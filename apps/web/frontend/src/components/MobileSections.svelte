<script lang="ts">
    import { locale, t } from '../lib/i18n';
    import { conceptIcons } from '../lib/conceptIcons';
    import { newsCount } from '../lib/notifications';
    import CountBadge from './CountBadge.svelte';
    import PrototypeIcon from './PrototypeIcon.svelte';

    let { page, computer = '/connections', models = '/models?tab=api' }: {
        page: 'computer' | 'models' | 'activity' | 'library';
        computer?: string;
        models?: string;
    } = $props();

    const second = $derived(page === 'models' || page === 'library');
    const connections = $derived(page === 'computer' || page === 'models');
    const items = $derived(connections ? [
        { page: 'computer', href: computer, label: 'shell.mobileComputer', icon: conceptIcons.computers },
        { page: 'models', href: models, label: 'shell.mobileProviders', icon: conceptIcons.models },
    ] as const : [
        { page: 'activity', href: '/activity', label: 'shell.mobileActivity', icon: conceptIcons.activity },
        { page: 'library', href: '/data-sources', label: 'shell.mobileInformation', icon: conceptIcons.sources },
    ] as const);
</script>

<nav class="mobile-sections" class:connections class:second
    aria-label={t($locale, connections ? 'shell.mobileConnections' : 'shell.mobileWorkspace')}>
    {#each items as item (item.page)}
        <a href={item.href} data-mobile-section={item.page} aria-current={page === item.page ? 'page' : undefined}
            onclick={event => { if (page === item.page && !event.ctrlKey && !event.metaKey && !event.shiftKey && !event.altKey) event.preventDefault(); }}>
            <PrototypeIcon name={item.icon} size={17} />
            <span>{t($locale, item.label)}</span>
            {#if item.page === 'activity' && page !== 'activity'}<CountBadge count={$newsCount} alert />{/if}
        </a>
    {/each}
</nav>

<style>
    .mobile-sections { display: none; }
    @media (max-width: 760px) {
        .mobile-sections {
            --inset: 3px;
            position: relative; isolation: isolate;
            display: grid; gap: 0; grid-template-columns: repeat(2, minmax(0, 1fr));
            margin: 0 var(--mobile-gutter, 16px) 14px; padding: var(--inset);
            border-radius: 999px; background: var(--glass-track-bg); box-shadow: inset 0 0 0 1px var(--glass-track-border);
        }
        .mobile-sections::before {
            content: ''; z-index: -1; position: absolute; inset-block: var(--inset);
            inset-inline-start: var(--inset); inline-size: calc(50% - var(--inset));
            box-sizing: border-box; border-radius: inherit;
            background: var(--glass-pill-bg); border: 1px solid var(--glass-pill-border); box-shadow: var(--glass-pill-shadow);
            transition: transform var(--motion-slow) cubic-bezier(.22, 1, .36, 1);
        }
        .mobile-sections { --other-side: 100%; --origin: var(--other-side); }
        .mobile-sections:dir(rtl) { --other-side: -100%; }
        .mobile-sections.second { --origin: 0%; }
        .mobile-sections.second::before { transform: translateX(var(--other-side)); }
        /* The workspace routes mount a new nav in each direction. An entry
           animation does not depend on a previous computed style surviving. */
        :global(.workspace-switch) .mobile-sections::before {
            animation: sectionSlide var(--motion-slow) cubic-bezier(.22, 1, .36, 1);
        }
        @keyframes sectionSlide { from { transform: translateX(var(--origin)); } }
        a {
            display: flex; align-items: center; justify-content: center; gap: 6px; min-height: 44px;
            text-decoration: none; text-align: center; font-size: .9375rem; font-weight: 575;
            line-height: 1.35; padding: 6px 8px; border-radius: inherit; color: var(--content-muted);
            text-wrap: balance; overflow-wrap: anywhere; outline-offset: -2px;
            -webkit-tap-highlight-color: transparent;
            transition: color var(--motion-base) ease, transform var(--motion-fast) ease;
        }
        /* The shared nav fill would paint a second pill at the destination
           while the indicator is still sliding out of the previous section. */
        .mobile-sections a, .mobile-sections a:hover { background: transparent; box-shadow: none; border: 0; }
        a:active { transform: scale(.97); }
        a[aria-current] { color: var(--content); }
        .connections { margin-bottom: 4px; }
    }
    @media (max-width: 359px) {
        a { padding-inline: 4px; font-size: .875rem; gap: 4px; }
    }
    @media (max-width: 760px) and (max-height: 460px) {
        .mobile-sections { margin-bottom: 4px; }
    }
</style>
