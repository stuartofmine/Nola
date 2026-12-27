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
    .activity-content { gap: 16px; }
    @media (max-width: 760px) {
        .activity-header { padding: 6px 20px 14px; flex-wrap: nowrap; }
        .activity-header h1 { font-size: 28px; line-height: 36px; font-weight: 650; }
        .activity-mobile-auto-btn {
            flex: none;
            width: 44px;
            height: 44px;
            border-radius: 50%;
            display: grid;
            place-items: center;
            background: var(--control-bg);
            border: 1px solid var(--control-border);
            color: var(--content);
            box-shadow: var(--control-shadow);
        }
        .activity-content { padding: 0 16px 28px; }
    }
</style>
