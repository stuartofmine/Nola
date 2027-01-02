<script lang="ts">
    import { locale, t } from '../lib/i18n';
    import { activityOwner } from '../lib/activity';
    import { workspacePageLocation } from '../lib/workspacePageLocation';
    import { navigateWorkspace } from '../lib/workspaceNavigation';
    import WorkspaceActivityList from '../components/WorkspaceActivityList.svelte';
    import { conceptIcons } from '../lib/conceptIcons';
    import PrototypeIcon from '../components/PrototypeIcon.svelte';
    import MobileSections from '../components/MobileSections.svelte';
    const page = workspacePageLocation();
    const hostedInWorkspace = Boolean(page.key);
    let width = $state(window.innerWidth);
    const title = $derived(t($locale, !hostedInWorkspace && width <= 760 ? 'shell.mobileWorkspace' : 'chatInspector.list.activity'));
    const requestedOwner = $derived(activityOwner(page.read()));
    // The history of one automation.
    const task = $derived.by(() => {
        const query = page.read().searchParams, id = query.get('automation');
        return id ? { id, name: query.get('name') || id } : undefined;
    });
    function openAutomations(event: MouseEvent) {
        if (event.button !== 0 || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
        event.preventDefault();
        navigateWorkspace('/automations');
    }
</script>
<svelte:window bind:innerWidth={width} />
<svelte:head>{#if page.active()}<title>{title} — Nola</title>{/if}</svelte:head>
{#if !hostedInWorkspace}
<header class="page-header mobile-root-heading">
    <h1 tabindex="-1">{title}</h1>
    <a class="activity-mobile-auto-btn" href="/automations" aria-label={t($locale, 'activity.automations')} title={t($locale, 'activity.automations')} onclick={openAutomations}>
        <PrototypeIcon name={conceptIcons.automations} size={18} />
    </a>
</header>
{#if width <= 760}<MobileSections page="activity" />{/if}
{/if}
<div class="content management-content activity-content" class:hosted-in-workspace={hostedInWorkspace}>
    <WorkspaceActivityList {task} onclear={() => page.replace(new URL('/activity', page.read()))} {requestedOwner} onopen={navigateWorkspace} />
</div>
<style>
    .hosted-in-workspace { padding-top: 16px; }
    .activity-mobile-auto-btn { display: none; }
    .activity-content { gap: 16px; }
    @media (max-width: 760px) {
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
        .activity-content { padding: 0 var(--mobile-gutter, 16px) 28px; }
    }
</style>
