<script lang="ts">
    import BotManager from '../components/BotManager.svelte';
    import { locale } from '../lib/i18n';
    import { workspacePageLocation } from '../lib/workspacePageLocation';

    const pageLocation = workspacePageLocation();
</script>

<svelte:head>
    {#if pageLocation.active()}
        <title>{$locale.startsWith('zh') ? '长期 Bot' : 'Bots'} — Nola</title>
    {/if}
</svelte:head>

<BotManager />
