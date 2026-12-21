<script lang="ts">
    import { locale, t } from '../lib/i18n';
    import { activityOwner } from '../lib/activity';
    import { workspacePageLocation } from '../lib/workspacePageLocation';
    import { navigateWorkspace } from '../lib/workspaceNavigation';
    import WorkspaceActivityList from '../components/WorkspaceActivityList.svelte';
    import NotificationInboxPanel from '../components/NotificationInboxPanel.svelte';
    const page = workspacePageLocation();
    const hostedInWorkspace = Boolean(page.key);
    const requestedOwner = $derived(activityOwner(page.read()));
</script>
<svelte:head>{#if page.active()}<title>{t($locale, 'chatInspector.list.activity')} — Nola</title>{/if}</svelte:head>
{#if !hostedInWorkspace}
<header class="page-header"><h1>{t($locale, 'chatInspector.list.activity')}</h1></header>
{/if}
<div class="content management-content activity-content" class:hosted-in-workspace={hostedInWorkspace}>
    <NotificationInboxPanel onopen={navigateWorkspace} />
    <WorkspaceActivityList full {requestedOwner} onopen={navigateWorkspace} />
</div>
<style>
    .hosted-in-workspace { padding-top: 16px; }
    .activity-content :global(.notif-inbox),
    .activity-content :global(.act-glass-card) {
        border-radius: 14px;
        border-color: var(--hairline);
        transition: border-color var(--motion-fast) ease, background-color var(--motion-fast) ease, transform 180ms var(--motion-spring);
    }
    :global(:root[data-appearance='dark']) .activity-content :global(.notif-inbox),
    :global(:root[data-appearance='dark']) .activity-content :global(.act-glass-card:not(.act-empty)) {
        box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.055);
    }
    @media (prefers-color-scheme: dark) {
        :global(:root:not([data-appearance='light'])) .activity-content :global(.notif-inbox),
        :global(:root:not([data-appearance='light'])) .activity-content :global(.act-glass-card:not(.act-empty)) {
            box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.055);
        }
    }
    @media (hover: hover) {
        .activity-content :global(.act-glass-card:not(.act-empty):hover) {
            transform: translateY(-1px);
            border-color: color-mix(in srgb, var(--content) 18%, transparent);
            background: var(--surface-elevated);
        }
    }
    .activity-content :global(.act-empty) {
        background: var(--surface);
        border: 1px solid var(--hairline);
        border-radius: 16px;
        padding: 44px 24px;
        gap: 12px;
    }
    .activity-content :global(.act-pill-btn.is-primary) {
        background: var(--btn-primary-fill);
        border-color: var(--btn-primary-border);
        color: var(--btn-primary-fg);
        font-weight: 600;
    }
    @media (hover: hover) {
        .activity-content :global(.act-pill-btn.is-primary:hover:not(:disabled)) {
            background: var(--btn-primary-hover-fill);
            border-color: var(--btn-primary-hover-border);
            color: var(--btn-primary-fg);
        }
    }
    .activity-content :global(.act-search:focus-visible) {
        border-color: var(--info);
        box-shadow: 0 0 0 3px var(--focus-ring);
        outline: none;
    }
</style>
