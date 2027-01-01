<script lang="ts">
    import { onMount } from 'svelte';
    import { settingsSession } from '../lib/settingsSession';
    import { workspacePageApi } from '../lib/workspacePageLocation';
    const api = workspacePageApi(unscopedApi);
    import { api as unscopedApi } from '../lib/api';
    import { locale, t } from '../lib/i18n';
    import type { RemoteProfile } from '../lib/modelProfiles';
    import ChatGPTPlan from './ChatGPTPlan.svelte';
    import ModelSetupLabel from './ModelSetupLabel.svelte';
    let { profiles, onSaved, onChanged }: { profiles: RemoteProfile[]; onSaved: (profiles: RemoteProfile[]) => void; onChanged: () => void } = $props();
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

{#if management === 'local'}
    <ChatGPTPlan {profiles} {onSaved} {onChanged} />
{:else if management === 'unavailable'}
    <div class="account-entry provider-row">
        <p role="alert" class="error">{t($locale, 'settings.sessionError')}</p>
        <button type="button" onclick={checkManagement}>{t($locale, 'models.reload')}</button>
    </div>
{:else}
    <div class="account-entry provider-row" aria-busy={management === 'checking'}>
        <ModelSetupLabel icon="person" title="ChatGPT" detail={t($locale, management === 'remote' ? 'sourceAccounts.manageOnHost' : 'sourceAccounts.planIntro')} />
    </div>
{/if}

<style>p { overflow-wrap: anywhere; }</style>
