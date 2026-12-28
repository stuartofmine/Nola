<script lang="ts">
    import { onMount, onDestroy } from 'svelte';
    import { api as rawApi } from '../lib/api';
    import { locale, t } from '../lib/i18n';
    import PrototypeIcon from './PrototypeIcon.svelte';
    import ModelSetupLabel from './ModelSetupLabel.svelte';
    import { workspacePageApi } from '../lib/workspacePageLocation';
    const api = workspacePageApi(rawApi);
    const endpoint = '/api/chatgpt-plan/';
    type Status = { state: 'pending' | 'connected' | 'plan_disabled' | 'signed_out'; account?: string | null;
        error?: string | null; attemptId?: string; authorizationUrl?: string; remoteRevoked?: boolean;
        models?: { id: string; name: string }[] };

    let { onChanged }: { onChanged: () => void } = $props();
    let snapshot = $state<Status | undefined>();
    let url = $state('');
    let actionFailed = $state(false);
    let revision = 0;
    let busy = $state(false);
    let unavailable = $state(false);
    let revokeUnconfirmed = $state(false);
    let confirmLogout = $state(false);
    let alive = true;
    let timer: ReturnType<typeof setTimeout> | undefined;

    function safeAuthorizationURL(raw?: string) {
        try {
            const address = new URL(raw ?? '');
            return address.origin === 'https://auth.openai.com'
                && (address.pathname === '/oauth/authorize' || address.pathname === '/api/accounts/authorize')
                && !address.username && !address.password ? address.href : '';
        } catch { return ''; }
    }
    function update(next: Status) {
        const changed = snapshot?.state === 'pending' && next.state === 'connected';
        if (next.state !== 'pending' || !next.attemptId || next.attemptId !== snapshot?.attemptId) url = '';
        snapshot = next;
        if (changed) onChanged();
    }
    function failureKey(code?: string | null) {
        switch (code) {
            case 'invalid_token_response':
            case 'invalid_identity': return 'sourceAccounts.planInvalid';
            case 'authorization_expired':
            case 'authorization_declined': return 'sourceAccounts.planIncomplete';
            default: return 'sourceAccounts.planFailed';
        }
    }
    async function read() {
        // Retry and the pending sign-in timer share one reader. A slow status
        // response must not overwrite a newer cancellation or schedule a second poll.
        clearTimeout(timer);
        const request = ++revision;
        try {
            const next = await api<Status>(endpoint + 'status', {signal: AbortSignal.timeout(8000)});
            if (!alive || revision !== request) return;
            unavailable = false;
            update(next);
            if (next.state === 'pending') timer = setTimeout(read, 1200);
        } catch {
            if (!alive || revision !== request) return;
            unavailable = true;
            if (snapshot?.state === 'pending') timer = setTimeout(read, 2500);
        }
    }
    async function action(name: 'start' | 'cancel' | 'disconnect' | 'refresh-models') {
        if (busy) return;
        clearTimeout(timer);
        revision++;
        busy = true; actionFailed = false; revokeUnconfirmed = false; unavailable = false;
        try {
            const next = await api<Status>(endpoint + name, {
                method: 'POST', body: JSON.stringify(name === 'cancel' ? {attemptId: snapshot?.attemptId} : {}),
                signal: AbortSignal.timeout(55_000),
            });
            if (!alive) return;
            update(next);
            if (name === 'start') {
                url = safeAuthorizationURL(next.authorizationUrl);
                if (next.state === 'pending') timer = setTimeout(read, 1200);
            } else {
                confirmLogout = false;
                revokeUnconfirmed = name === 'disconnect' && next.remoteRevoked === false;
                if (name !== 'cancel') onChanged();
            }
        } catch {
            if (!alive) return;
            actionFailed = true;
            void read();
        } finally {
            if (alive) busy = false;
        }
    }
    onMount(() => { void read(); });
    onDestroy(() => { alive = false; clearTimeout(timer); });
</script>

<details class="chatgpt-plan disclosure account-entry">
    <summary class="provider-row" aria-live="polite">
        <ModelSetupLabel icon="person" title="ChatGPT" detail={t($locale,
            snapshot?.state === 'connected' ? 'sourceAccounts.planConnected'
            : snapshot?.state === 'pending' ? 'sourceAccounts.planPending'
            : snapshot?.state === 'plan_disabled' ? 'sourceAccounts.planDisabled'
            : 'sourceAccounts.planIntro')} />
    </summary>
    <div class="account-actions" aria-busy={busy}>
        {#if unavailable}
            <p role="status">{t($locale, 'sourceAccounts.planUnavailable')}</p>
            <button type="button" onclick={() => void read()} disabled={busy}>{t($locale, 'models.reload')}</button>
        {:else if snapshot}
            {#if snapshot.state === 'pending'}
                {#if url}<a class="button account-sign-in" href={url} target="_blank" rel="noopener noreferrer"><PrototypeIcon name="person" size={16} />{t($locale, 'sourceAccounts.planContinue')}</a>{/if}
                <button type="button" disabled={busy || !snapshot.attemptId} onclick={() => action('cancel')}>{t($locale, 'shell.cancel')}</button>
            {:else}
                {#if snapshot.state === 'connected' || snapshot.state === 'plan_disabled'}
                    {#if snapshot.account}<p><strong>{snapshot.account}</strong></p>{/if}
                {/if}
                <button type="button" class="button account-sign-in" disabled={busy} onclick={() => action('start')}>
                    <PrototypeIcon name="person" size={16} />
                    {t($locale, snapshot.state === 'connected' ? 'sourceAccounts.planReconnect' : 'sourceAccounts.planContinue')}
                </button>
                {#if snapshot.state === 'connected'}
                    <button type="button" disabled={busy} onclick={() => action('refresh-models')}>{t($locale, 'remote.discover')}</button>
                    {#if !snapshot.models?.length}<p role="status">{t($locale, 'modelTest.notConfigured')}</p>{/if}
                    <ul>
                        {#each snapshot.models ?? [] as model (model.id)}
                            <li><span>{model.name}</span><a href={'/model-test?profile=' + encodeURIComponent(model.id)}>{t($locale, 'modelTest.title')}</a></li>
                        {/each}
                    </ul>
                {/if}
                {#if snapshot.state === 'connected' || snapshot.state === 'plan_disabled'}
                    {#if confirmLogout}
                        <button type="button" disabled={busy} onclick={() => action('disconnect')}>{t($locale, 'sourceAccounts.planConfirmDisconnect')}</button>
                        <button type="button" disabled={busy} onclick={() => { confirmLogout = false; }}>{t($locale, 'shell.cancel')}</button>
                    {:else}
                        <button type="button" disabled={busy} onclick={() => { confirmLogout = true; }}>{t($locale, 'sourceAccounts.planDisconnect')}</button>
                    {/if}
                {/if}
            {/if}
            {#if busy}<p role="status">{t($locale, 'rooms.loading')}</p>{/if}
            {#if !busy && (actionFailed || (snapshot.error && snapshot.error !== 'authorization_cancelled'))}
                <p role="alert">{t($locale, failureKey(actionFailed ? null : snapshot.error))}</p>
            {/if}
            {#if revokeUnconfirmed}
                <p role="alert">{t($locale, 'sourceAccounts.planRevocationUnconfirmed')}
                    <a href="https://chatgpt.com/settings/connected-apps" target="_blank" rel="noopener noreferrer">ChatGPT</a>
                </p>
            {/if}
        {:else}
            <p role="status">{t($locale, 'rooms.loading')}</p>
        {/if}
    </div>
</details>
<style>
    .account-actions { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; padding: 0 16px 16px; }
    .account-actions > :is(p,ul) { flex: 1 1 100%; margin: 0; min-width: 0; }
    .account-actions > :is(button,a) { white-space: normal; overflow-wrap: anywhere; }
    .account-sign-in {
        --control-bg: var(--surface-elevated);
        --control-hover-bg: color-mix(in srgb, var(--surface-elevated) 93%, var(--content));
        gap: 8px;
        min-height: var(--control-hit-size);
        max-width: 100%;
        font-weight: 560;
        text-decoration: none;
    }
    ul { padding-inline-start: 0; }
    li { list-style: none; display: flex; align-items: baseline; justify-content: space-between; gap: 12px; padding-block: 6px; }
    p { overflow-wrap: anywhere; }
</style>
