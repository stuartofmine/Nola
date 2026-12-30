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

    let { selectedModelId = '', onChanged }: { selectedModelId?: string; onChanged: () => void } = $props();
    let snapshot = $state<Status | undefined>();
    let url = $state('');
    let actionFailed = $state(false);
    let revision = 0;
    let busy = $state(false);
    let savingDefaultId = $state('');
    let planOpen = $state(false);
    let modelsExpanded = $state(false);
    let unavailable = $state(false);
    let revokeUnconfirmed = $state(false);
    let confirmLogout = $state(false);
    let alive = true;
    let timer: ReturnType<typeof setTimeout> | undefined;

    const desktopBridge = typeof window !== 'undefined'
        ? (window as Window & { NolaDesktop?: { platform?: string; focusWindow?: () => Promise<void> } }).NolaDesktop
        : undefined;

    const activePlanModel = $derived(
        (snapshot?.models ?? []).find(m => m.id === selectedModelId)
    );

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
        if (next.state === 'connected' || next.state === 'pending') planOpen = true;
        if (changed) {
            void desktopBridge?.focusWindow?.();
            onChanged();
        }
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
        clearTimeout(timer);
        const request = ++revision;
        try {
            const next = await api<Status>(endpoint + 'status', {signal: AbortSignal.timeout(8000)});
            if (!alive || revision !== request) return;
            unavailable = false;
            update(next);
            if (next.state === 'pending') timer = setTimeout(read, 1000);
        } catch {
            if (!alive || revision !== request) return;
            unavailable = true;
            if (snapshot?.state === 'pending') timer = setTimeout(read, 2500);
        }
    }
    async function setAsDefaultChatModel(profileId: string) {
        if (!profileId || busy || savingDefaultId) return;
        const slash = profileId.indexOf('/');
        const connId = slash > 0 ? profileId.slice(0, slash) : profileId;
        const modelSlug = slash > 0 ? profileId.slice(slash + 1) : profileId;
        savingDefaultId = profileId;
        actionFailed = false;
        try {
            await api('/api/models/config', {
                method: 'POST',
                body: JSON.stringify({ connection_id: connId, model: modelSlug }),
            });
            if (!alive) return;
            onChanged();
        } catch {
            if (alive) actionFailed = true;
        } finally {
            if (alive) savingDefaultId = '';
        }
    }
    async function action(name: 'start' | 'cancel' | 'disconnect' | 'refresh-models') {
        if (busy) return;
        clearTimeout(timer);
        revision++;
        busy = true; actionFailed = false; revokeUnconfirmed = false; unavailable = false;
        try {
            const payload = name === 'cancel'
                ? { attemptId: snapshot?.attemptId }
                : name === 'start' && !desktopBridge
                    ? { returnUrl: window.location.origin + '/models?tab=api' }
                    : {};
            const next = await api<Status>(endpoint + name, {
                method: 'POST', body: JSON.stringify(payload),
                signal: AbortSignal.timeout(55_000),
            });
            if (!alive) return;
            update(next);
            if (name === 'start') {
                url = safeAuthorizationURL(next.authorizationUrl);
                if (next.state === 'pending') timer = setTimeout(read, 1000);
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

    function handleOAuthMessage(ev: MessageEvent) {
        if (ev.data && typeof ev.data === 'object' && (ev.data as { type?: string }).type === 'nola:chatgpt-oauth-complete') {
            void read();
        }
    }

    function handleWindowFocus() {
        if (snapshot?.state === 'pending') void read();
    }

    onMount(() => {
        window.addEventListener('message', handleOAuthMessage);
        window.addEventListener('focus', handleWindowFocus);
        void read();
    });
    onDestroy(() => {
        alive = false;
        clearTimeout(timer);
        window.removeEventListener('message', handleOAuthMessage);
        window.removeEventListener('focus', handleWindowFocus);
    });
</script>

<details class="chatgpt-plan disclosure account-entry" bind:open={planOpen}>
    <summary class="provider-row" aria-live="polite">
        <ModelSetupLabel icon="person" title="ChatGPT" detail={t($locale,
            snapshot?.state === 'connected' ? 'sourceAccounts.planConnected'
            : snapshot?.state === 'pending' ? 'sourceAccounts.planPending'
            : snapshot?.state === 'plan_disabled' ? 'sourceAccounts.planDisabled'
            : 'sourceAccounts.planIntro')} />
        {#if snapshot?.state === 'connected'}
            <span class="status-pill">{t($locale, 'sourceAccounts.signedInBadge')}</span>
        {/if}
    </summary>
    <div class="account-actions" aria-busy={busy}>
        {#if unavailable}
            <p role="status">{t($locale, 'sourceAccounts.planUnavailable')}</p>
            <button type="button" onclick={() => void read()} disabled={busy}>{t($locale, 'models.reload')}</button>
        {:else if snapshot}
            {#if snapshot.state === 'pending'}
                {#if url}<a class="button account-sign-in" href={url} target="_blank">{#snippet icon()}<PrototypeIcon name="person" size={16} />{/snippet}{@render icon()}{t($locale, 'sourceAccounts.planContinue')}</a>{/if}
                <button type="button" disabled={busy || !snapshot.attemptId} onclick={() => action('cancel')}>{t($locale, 'shell.cancel')}</button>
            {:else if snapshot.state === 'connected'}
                <div class="connected-header">
                    <div class="account-identity">
                        <strong>{snapshot.account || 'ChatGPT'}</strong>
                        {#if activePlanModel}
                            <span class="default-pill">✓ {t($locale, 'remote.default_active')} · {activePlanModel.name}</span>
                        {/if}
                    </div>
                    <div class="header-buttons">
                        {#if !activePlanModel && snapshot.models?.length}
                            <button
                                type="button"
                                class="primary set-default-cta"
                                data-testid="chatgpt-set-default-primary"
                                disabled={busy || !!savingDefaultId}
                                onclick={() => void setAsDefaultChatModel(snapshot!.models![0].id)}>
                                {t($locale, 'sourceAccounts.setDefaultChatModel')}
                            </button>
                        {/if}
                        <button type="button" disabled={busy} onclick={() => action('refresh-models')}>{t($locale, 'remote.discover')}</button>
                        <button type="button" class="button account-sign-in" disabled={busy} onclick={() => action('start')}>
                            <PrototypeIcon name="person" size={16} />
                            {t($locale, 'sourceAccounts.planReconnect')}
                        </button>
                        {#if confirmLogout}
                            <button type="button" class="danger" disabled={busy} onclick={() => action('disconnect')}>{t($locale, 'sourceAccounts.planConfirmDisconnect')}</button>
                            <button type="button" disabled={busy} onclick={() => { confirmLogout = false; }}>{t($locale, 'shell.cancel')}</button>
                        {:else}
                            <button type="button" disabled={busy} onclick={() => { confirmLogout = true; }}>{t($locale, 'sourceAccounts.planDisconnect')}</button>
                        {/if}
                    </div>
                </div>

                {#if !snapshot.models?.length}
                    <p role="status">{t($locale, 'modelTest.notConfigured')}</p>
                {:else}
                    <details class="models-fold" bind:open={modelsExpanded}>
                        <summary class="models-fold-summary" data-testid="chatgpt-models-toggle">
                            <span class="models-fold-title">
                                {t($locale, 'sourceAccounts.availableModels')}
                                <span class="count-badge">{snapshot.models.length}</span>
                            </span>
                            <span class="models-fold-right">
                                {#if activePlanModel && !modelsExpanded}
                                    <span class="active-model-chip">{activePlanModel.name}</span>
                                {/if}
                                <PrototypeIcon name="chevron" size={14} />
                            </span>
                        </summary>
                        <ul class="models-list">
                            {#each snapshot.models as model (model.id)}
                                {@const isDefault = selectedModelId === model.id}
                                <li class:is-default={isDefault}>
                                    <span class="model-name">{model.name}</span>
                                    <div class="model-row-actions">
                                        {#if isDefault}
                                            <span class="default-badge" data-testid="chatgpt-default-active">{t($locale, 'remote.default_active')}</span>
                                        {:else}
                                            <button
                                                type="button"
                                                class="use-default-btn"
                                                data-testid="chatgpt-set-default"
                                                disabled={busy || savingDefaultId === model.id}
                                                onclick={() => void setAsDefaultChatModel(model.id)}>
                                                {t($locale, 'sourceAccounts.setDefaultChatModel')}
                                            </button>
                                        {/if}
                                        <a class="test-link" href={'/model-test?profile=' + encodeURIComponent(model.id)}>{t($locale, 'modelTest.title')}</a>
                                    </div>
                                </li>
                            {/each}
                        </ul>
                    </details>
                {/if}
            {:else}
                {#if snapshot.state === 'plan_disabled' && snapshot.account}
                    <p><strong>{snapshot.account}</strong></p>
                {/if}
                <button type="button" class="button account-sign-in" disabled={busy} onclick={() => action('start')}>
                    <PrototypeIcon name="person" size={16} />
                    {t($locale, 'sourceAccounts.planContinue')}
                </button>
                {#if snapshot.state === 'plan_disabled'}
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
    .account-actions { display: flex; flex-wrap: wrap; align-items: center; gap: 10px; padding: 0 16px 16px; }
    .account-actions > :is(p, ul, .connected-header, .models-fold) { flex: 1 1 100%; margin: 0; min-width: 0; }
    .account-actions > :is(button, a) { white-space: normal; overflow-wrap: anywhere; }
    .status-pill {
        flex: none; padding: 3px 10px; border-radius: 999px; font-size: var(--text-caption); font-weight: 600;
        background: color-mix(in srgb, var(--success, #198754) 14%, transparent); color: var(--success, #198754);
    }
    .connected-header {
        display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 10px;
        padding-top: 4px;
    }
    .account-identity { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; min-width: 0; }
    .default-pill {
        display: inline-flex; align-items: center; padding: 2px 9px; border-radius: 999px;
        font-size: var(--text-caption); font-weight: 600;
        background: color-mix(in srgb, var(--accent, var(--content)) 12%, transparent); color: var(--content);
    }
    .header-buttons { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
    .account-sign-in {
        --control-bg: var(--surface-elevated);
        --control-hover-bg: color-mix(in srgb, var(--surface-elevated) 93%, var(--content));
        gap: 8px;
        min-height: var(--control-hit-size);
        max-width: 100%;
        font-weight: 560;
        text-decoration: none;
    }
    .models-fold {
        border: 1px solid var(--row-divider); border-radius: 12px;
        background: var(--surface); overflow: hidden;
    }
    .models-fold-summary {
        display: flex; align-items: center; justify-content: space-between; gap: 10px;
        width: 100%; min-height: 44px; padding: 10px 14px; cursor: pointer;
        font-weight: 560; color: var(--content); list-style: none;
    }
    .models-fold-summary::-webkit-details-marker { display: none; }
    .models-fold-summary:hover { background: var(--row-hover); }
    .models-fold-title, .models-fold-right { display: inline-flex; align-items: center; gap: 8px; }
    .models-fold[open] .models-fold-right :global(svg) { transform: rotate(90deg); }
    .count-badge, .active-model-chip {
        padding: 2px 8px; border-radius: 999px; font-size: var(--text-caption);
        background: var(--group-bg); color: var(--content); font-weight: 550;
    }
    .models-list { margin: 0; padding: 0 14px 6px; border-top: 1px solid var(--row-divider); }
    .models-list li {
        list-style: none; display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between;
        gap: 10px; padding: 10px 0;
    }
    .models-list li + li { border-top: 1px solid var(--row-divider); }
    .model-name { font-weight: 520; color: var(--content); }
    .model-row-actions { display: inline-flex; align-items: center; gap: 10px; flex-wrap: wrap; }
    .default-badge {
        padding: 3px 10px; border-radius: 999px; font-size: var(--text-caption); font-weight: 600;
        background: color-mix(in srgb, var(--success, #198754) 14%, transparent); color: var(--success, #198754);
    }
    .use-default-btn { min-height: 32px; padding: 0 11px; font-size: var(--text-detail); font-weight: 550; }
    .test-link { font-size: var(--text-detail); font-weight: 520; }
    p { overflow-wrap: anywhere; }
</style>
