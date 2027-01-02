<script lang="ts">
    import { onMount, onDestroy } from 'svelte';
    import { api as rawApi, errorMessage } from '../lib/api';
    import { locale, t } from '../lib/i18n';
    import type { ConfirmationHandle } from '../lib/confirmation';
    import type { RemoteProfile } from '../lib/modelProfiles';
    import { ModelSwitches } from '../lib/modelSwitches.svelte';
    import { primaryChatModelId } from '../lib/remoteCatalogDraft';
    import ActionMenu from './ActionMenu.svelte';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    import ModelRow from './ModelRow.svelte';
    import PrototypeIcon from './PrototypeIcon.svelte';
    import ModelSetupLabel from './ModelSetupLabel.svelte';
    import { workspacePageApi } from '../lib/workspacePageLocation';
    const api = workspacePageApi(rawApi);
    const endpoint = '/api/chatgpt-plan/';
    type Status = { state: 'pending' | 'connected' | 'plan_disabled' | 'signed_out'; account?: string | null;
        error?: string | null; attemptId?: string; authorizationUrl?: string; remoteRevoked?: boolean };

    /** Its models are in the shared list, so they have the same rows and switches as all others. */
    let { profiles, onSaved, onChanged }: { profiles: RemoteProfile[]; onSaved: (profiles: RemoteProfile[]) => void; onChanged: () => void } = $props();
    let confirmation: ConfirmationHandle;
    let snapshot = $state<Status | undefined>();
    let url = $state('');
    let actionFailed = $state(false), switchError = $state('');
    let revision = 0;
    let busy = $state(false);
    let planOpen = $state(false);
    let unavailable = $state(false);
    let revokeUnconfirmed = $state(false);
    let alive = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const connected = $derived(snapshot?.state === 'connected');
    const models = $derived(profiles.filter(model => model.provider === 'chatgpt-plan'));
    const defaultModel = $derived(primaryChatModelId(profiles));
    const switches = new ModelSwitches({ api, locale: () => $locale, saved: rows => onSaved(rows),
        problem: (_, cause) => { switchError = cause ? errorMessage(cause) : ''; } });

    const desktopBridge = typeof window !== 'undefined'
        ? (window as Window & { NolaDesktop?: { platform?: string; focusWindow?: () => Promise<void> } }).NolaDesktop
        : undefined;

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
        if (changed) {
            planOpen = true;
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

    async function disconnect() {
        if (await confirmation.ask({ title: t($locale, 'sourceAccounts.planDisconnect'), description: t($locale, 'sourceAccounts.planDisconnectBody'), confirmLabel: t($locale, 'sourceAccounts.planConfirmDisconnect'), destructive: true })) void action('disconnect');
    }
    function handleOAuthMessage(ev: MessageEvent) {
        if (ev.data && typeof ev.data === 'object' && (ev.data as { type?: string }).type === 'nola:signin-complete') {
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

<ConfirmationDialog bind:this={confirmation} />
{#snippet label(detail: string)}<ModelSetupLabel icon="person" title="ChatGPT" {detail} />{/snippet}
{#snippet signIn()}
    <button type="button" class="account-sign-in" disabled={busy} onclick={() => action('start')}>{t($locale, 'sourceAccounts.planContinue')}</button>
{/snippet}
<svelte:element this={connected ? 'details' : 'section'} class="chatgpt-plan account-entry" aria-busy={busy}
    {...connected ? { open: planOpen, ontoggle: (event: Event & { currentTarget: HTMLDetailsElement }) => { planOpen = event.currentTarget.open; } } : {}}>
    {#if connected}
        <summary class="provider-row">
            {@render label([snapshot?.account, t($locale, 'modelChoice.enabledCount', { enabled: models.filter(switches.isOn).length, total: models.length })].filter(Boolean).join(' · '))}
            <PrototypeIcon name="chevron" size={16} />
        </summary>
        <div class="plan-models">
            <div class="plan-toolbar">
                <h3>{t($locale, 'remote.models')}</h3>
                <button type="button" disabled={busy} onclick={() => action('refresh-models')}>{t($locale, 'remote.refresh_models')}</button>
                <ActionMenu label={`${t($locale, 'remote.more_actions')}: ChatGPT`}>
                    <button type="button" disabled={busy} onclick={() => action('start')}>{t($locale, 'sourceAccounts.planReconnect')}</button>
                    <button type="button" class="danger" disabled={busy} onclick={disconnect}>{t($locale, 'sourceAccounts.planDisconnect')}</button>
                </ActionMenu>
            </div>
            {#each models as model (model.id)}
                <ModelRow {model} {busy} on={switches.isOn(model)} isDefault={defaultModel === model.id}
                    onToggle={on => switches.press(model.endpoint.id, [model], on)} onDefault={() => switches.press(model.endpoint.id, [model], true, model.modelName)} />
            {:else}<p class="muted" role="status">{t($locale, 'modelTest.notConfigured')}</p>{/each}
        </div>
    {:else}
        <div class="provider-row" aria-live="polite">
            {@render label(t($locale, unavailable ? 'sourceAccounts.planUnavailable' : snapshot?.state === 'pending' ? 'sourceAccounts.planPending' : snapshot?.state === 'plan_disabled' ? 'sourceAccounts.planDisabled' : 'sourceAccounts.planIntro'))}
            <div class="plan-actions">
                {#if unavailable}<button type="button" onclick={() => void read()} disabled={busy}>{t($locale, 'models.reload')}</button>
                {:else if snapshot?.state === 'pending'}
                    {#if url}<a class="button account-sign-in" href={url} target="_blank">{t($locale, 'sourceAccounts.planContinue')}</a>{/if}
                    <button type="button" disabled={busy || !snapshot.attemptId} onclick={() => action('cancel')}>{t($locale, 'shell.cancel')}</button>
                {:else if snapshot}
                    {@render signIn()}
                    {#if snapshot.state === 'plan_disabled'}<button type="button" disabled={busy} onclick={disconnect}>{t($locale, 'sourceAccounts.planDisconnect')}</button>{/if}
                {/if}
            </div>
        </div>
    {/if}
    {#if !busy && snapshot && (actionFailed || switchError || (snapshot.error && snapshot.error !== 'authorization_cancelled'))}
        <p class="plan-error" role="alert">{switchError || t($locale, failureKey(actionFailed ? null : snapshot.error))}</p>
    {/if}
    {#if revokeUnconfirmed}
        <p class="plan-error" role="alert">{t($locale, 'sourceAccounts.planRevocationUnconfirmed')}
            <a href="https://chatgpt.com/settings/connected-apps" target="_blank" rel="noopener noreferrer">ChatGPT</a></p>
    {/if}
</svelte:element>

<style>
    .chatgpt-plan { container-type: inline-size; }
    summary { cursor: pointer; list-style: none; } summary::-webkit-details-marker { display: none; }
    summary > :global(.prototype-icon) { flex: none; color: var(--muted); transition: rotate var(--motion-fast) ease; } details[open] > summary > :global(.prototype-icon) { rotate: 90deg; }
    .plan-models { padding: 0 16px 8px; }
    .plan-toolbar { display: flex; align-items: center; gap: 8px; padding-block: 8px; border-top: 1px solid var(--hairline); } .plan-toolbar h3 { flex: 1; margin: 0; font-size: var(--text-panel); font-weight: 600; }
    .plan-toolbar button { min-height: max(30px, var(--control-hit-size)); padding: 3px 12px; border-radius: var(--button-radius); font-size: var(--text-button); }
    .plan-actions { display: flex; flex: none; flex-wrap: wrap; justify-content: flex-end; gap: 8px; max-width: 60%; } .plan-actions > * { min-height: var(--control-hit-size); white-space: normal; text-decoration: none; }
    .plan-error { margin: 0; padding: 0 16px 14px; color: var(--danger); overflow-wrap: anywhere; }
    @container (max-width: 480px) { .provider-row:is(div) { flex-wrap: wrap; } .plan-actions { flex: 1 1 100%; max-width: 100%; justify-content: flex-start; padding-inline-start: 49px; } }
</style>
