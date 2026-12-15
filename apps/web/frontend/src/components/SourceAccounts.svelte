<script lang="ts">
    import { onMount } from 'svelte';
    import { settingsSession } from '../lib/settingsSession';
    import { workspacePageApi } from '../lib/workspacePageLocation';
    const api = workspacePageApi(unscopedApi);
    import { api as unscopedApi } from '../lib/api';
    import { locale, t } from '../lib/i18n';
    import ChatGPTPlan from './ChatGPTPlan.svelte';
    let { onChanged }: { onChanged: () => void } = $props();
    let management = $state<'checking' | 'local' | 'remote' | 'unavailable'>('checking');
    async function checkManagement() {
        if (location.protocol !== 'http:' || !['127.0.0.1', 'localhost', '[::1]'].includes(location.hostname)) {
            management = 'remote';
            return;
        }
        management = 'checking';
        try {
            const session = settingsSession(await api('/api/web/session'));
            management = session.localTrust ? 'local' : 'remote';
        } catch {
            management = 'unavailable';
        }
    }
    onMount(() => { void checkManagement(); });
</script>

{#if management === 'remote'}
    <p class="muted" role="status">{t($locale, 'sourceAccounts.manageOnHost')}</p>
{:else if management === 'unavailable'}
    <p role="alert" class="error">{t($locale, 'settings.sessionError')}</p>
    <button type="button" onclick={checkManagement}>{t($locale, 'models.reload')}</button>
{:else if management === 'local'}
    <ChatGPTPlan {onChanged} />
{/if}

<style>p { overflow-wrap: anywhere; }</style>
