<script lang="ts">
    import { locale, t } from '../lib/i18n';
    import { activityOwner } from '../lib/activity';
    import { workspacePageLocation } from '../lib/workspacePageLocation';
    import { navigateWorkspace } from '../lib/workspaceNavigation';
    import WorkspaceActivityList from '../components/WorkspaceActivityList.svelte';
    import NotificationInboxPanel from '../components/NotificationInboxPanel.svelte';
    import PrototypeIcon from '../components/PrototypeIcon.svelte';
    const page = workspacePageLocation();
    const hostedInWorkspace = Boolean(page.key);
    const requestedOwner = $derived(activityOwner(page.read()));
    function openAutomations(event: MouseEvent) {
        if (event.button !== 0 || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
        event.preventDefault();
        navigateWorkspace('/automations');
    }
</script>
<svelte:head>{#if page.active()}<title>{t($locale, 'chatInspector.list.activity')} — Nola</title>{/if}</svelte:head>
{#if !hostedInWorkspace}
<header class="page-header activity-header">
    <h1>{t($locale, 'chatInspector.list.activity')}</h1>
    <a class="activity-mobile-auto-btn" href="/automations" aria-label={t($locale, 'activity.automations')} title={t($locale, 'activity.automations')} onclick={openAutomations}>
        <PrototypeIcon name="calendar" size={18} />
    </a>
</header>
{/if}
<div class="content management-content activity-content" class:hosted-in-workspace={hostedInWorkspace}>
    <NotificationInboxPanel onopen={navigateWorkspace} />
    <WorkspaceActivityList full {requestedOwner} onopen={navigateWorkspace} />
</div>
<style>
    .hosted-in-workspace { padding-top: 16px; }
    .activity-mobile-auto-btn { display: none; }
    .activity-content :global(.notif-inbox), .activity-content :global(.act-glass-card) { border-radius: 14px; border-color: var(--hairline); transition: border-color var(--motion-fast) ease, background-color var(--motion-fast) ease, transform 180ms var(--motion-spring); }
    .activity-content :global(.notif-inbox), .activity-content :global(.act-glass-card:not(.act-empty)) { box-shadow: var(--dark-card-rim); }
    @media (hover: hover) {
        .activity-content :global(.act-glass-card:not(.act-empty):hover) { transform: translateY(-1px); border-color: color-mix(in srgb, var(--content) 18%, transparent); background: var(--surface-elevated); }
        .activity-content :global(.act-pill-btn.is-primary:hover:not(:disabled)) { background: var(--btn-primary-hover-fill); border-color: var(--btn-primary-hover-border); color: var(--btn-primary-fg); }
    }
    .activity-content :global(.act-empty) { background: var(--surface); border: 1px solid var(--hairline); border-radius: 16px; padding: 44px 24px; gap: 12px; }
    .activity-content :global(.act-pill-btn.is-primary) { background: var(--btn-primary-fill); border-color: var(--btn-primary-border); color: var(--btn-primary-fg); font-weight: 600; }
    .activity-content :global(.act-search:focus-visible) { border-color: var(--info); box-shadow: 0 0 0 3px var(--focus-ring); outline: none; }
    @media (max-width: 760px) {
        .activity-header { padding: 6px 20px 14px; flex-wrap: nowrap; }
        .activity-header h1 { font-size: 28px; line-height: 36px; font-weight: 650; }
        .activity-mobile-auto-btn { width: 40px; height: 40px; min-width: 40px; min-height: 40px; border-radius: 999px; display: inline-flex; align-items: center; justify-content: center; background: rgba(255, 255, 255, 0.88); border: 1px solid rgba(24, 24, 27, 0.09); color: #18181B; box-shadow: 0 1px 3px rgba(0, 0, 0, 0.05); }
        .activity-content { padding: 0 16px 28px; gap: 16px; }
        .activity-content :global(.act-glass-card:not(.act-empty)) { background: rgba(255, 255, 255, 0.88); border-color: rgba(24, 24, 27, 0.08); border-radius: 18px; box-shadow: 0 1px 4px rgba(0, 0, 0, 0.04), inset 0 1px 0 rgba(255, 255, 255, 0.9); }
        .activity-content :global(.act-pill-btn.is-primary) { background: #18181B; border-color: #18181B; color: #FFFFFF; }
        :global(:root[data-appearance='dark']) .activity-mobile-auto-btn { background: linear-gradient(180deg, rgba(255, 255, 255, 0.06) 0%, rgba(255, 255, 255, 0.025) 100%); border-color: rgba(255, 255, 255, 0.10); color: #F4F4F5; box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.08); }
        :global(:root[data-appearance='dark']) .activity-content :global(.act-glass-card:not(.act-empty)),
        :global(:root[data-appearance='dark']) .activity-content :global(.notif-inbox) { background: linear-gradient(180deg, rgba(255, 255, 255, 0.052) 0%, rgba(255, 255, 255, 0.022) 100%); border-color: rgba(255, 255, 255, 0.09); box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.08); }
        :global(:root[data-appearance='dark']) .activity-content :global(.act-pill-btn.is-primary) { background: #F4F4F5; border-color: #F4F4F5; color: #09090B; }
        @media (prefers-color-scheme: dark) {
            :global(:root:not([data-appearance='light'])) .activity-mobile-auto-btn { background: linear-gradient(180deg, rgba(255, 255, 255, 0.06) 0%, rgba(255, 255, 255, 0.025) 100%); border-color: rgba(255, 255, 255, 0.10); color: #F4F4F5; box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.08); }
            :global(:root:not([data-appearance='light'])) .activity-content :global(.act-glass-card:not(.act-empty)),
            :global(:root:not([data-appearance='light'])) .activity-content :global(.notif-inbox) { background: linear-gradient(180deg, rgba(255, 255, 255, 0.052) 0%, rgba(255, 255, 255, 0.022) 100%); border-color: rgba(255, 255, 255, 0.09); box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.08); }
            :global(:root:not([data-appearance='light'])) .activity-content :global(.act-pill-btn.is-primary) { background: #F4F4F5; border-color: #F4F4F5; color: #09090B; }
        }
    }
</style>
