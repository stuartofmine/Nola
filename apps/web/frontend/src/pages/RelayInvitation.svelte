<script lang="ts">
    import { onDestroy, onMount } from 'svelte';
    import { initializeAppearance } from '../lib/appearance';
    import { locale, t } from '../lib/i18n';
    import { pushToast } from '../lib/toast';
    import { previousRelayInvitation, type RelayInvitation } from '../lib/relayTransport';

    let { invitation, connected }: {
        invitation: RelayInvitation | 'invalid' | 'closed' | 'cancelled';
        connected: () => void;
    } = $props();
    let pending = $state(false);
    let failed = $state(false);
    let previous = $state(previousRelayInvitation());
    const candidate = $derived(typeof invitation !== 'string' ? invitation
        : invitation === 'closed' ? undefined : previous);
    let controller: AbortController | undefined;
    let verificationTimer: ReturnType<typeof setTimeout> | undefined;

    onMount(initializeAppearance);
    onDestroy(stopVerification);

    function stopVerification() {
        clearTimeout(verificationTimer);
        controller?.abort();
        controller = undefined;
        pending = false;
        failed = false;
    }

    function expireIfDue() {
        if (!candidate || candidate.expiresAt > Date.now()) return false;
        stopVerification();
        if (typeof invitation === 'string') previous = undefined;
        invitation = 'invalid';
        return true;
    }

    $effect(() => {
        if (!candidate) return;
        const deadline = candidate.expiresAt;
        let timer: ReturnType<typeof setTimeout> | undefined;
        function check() {
            clearTimeout(timer);
            if (expireIfDue() || !candidate) return;
            // Long-lived invitations may exceed the browser's signed timer range.
            timer = setTimeout(check, Math.min(2_147_483_647, deadline - Date.now()));
        }
        check();
        document.addEventListener('visibilitychange', check);
        window.addEventListener('pageshow', check);
        return () => {
            clearTimeout(timer);
            document.removeEventListener('visibilitychange', check);
            window.removeEventListener('pageshow', check);
        };
    });

    function cancel() {
        stopVerification();
        invitation = 'cancelled';
    }

    async function confirm() {
        if (!candidate || pending || expireIfDue()) return;
        const attempt = new AbortController();
        controller = attempt;
        pending = true;
        failed = false;
        verificationTimer = setTimeout(() => attempt.abort(), 18_000);
        try {
            await candidate.verify(attempt.signal);
            if (attempt === controller) {
                clearTimeout(verificationTimer);
                controller = undefined;
                connected();
                pushToast(t($locale, 'settings.connections.review.success'), 'success', 4500);
            }
        } catch {
            if (attempt === controller && !expireIfDue()) failed = true;
        } finally {
            if (attempt === controller) {
                clearTimeout(verificationTimer);
                controller = undefined;
                pending = false;
            }
        }
    }
</script>

<svelte:head>
    <title>{t($locale, 'settings.connections.tabTitle')} · Nola</title>
    <meta name="referrer" content="no-referrer"/>
</svelte:head>

<main lang={$locale} data-testid="invitation-review">
    <section aria-labelledby="invite-title">
        <div class="brand"><span aria-hidden="true">n</span>Nola</div>
        {#if invitation === 'closed' || invitation === 'cancelled'}
            <h1 id="invite-title" role="status">{t($locale, invitation === 'closed'
                ? 'settings.connections.review.closed' : candidate ? 'settings.connections.review.skipped'
                : 'settings.connections.review.cancelled')}</h1>
        {:else if invitation === 'invalid'}
            <h1 id="invite-title">{t($locale, 'settings.connections.review.title')}</h1>
            <p role="alert">{t($locale, 'settings.connections.review.invalid')}</p>
        {:else}
            <h1 id="invite-title">{t($locale, 'settings.connections.review.title')}</h1>
            <p>{t($locale, 'settings.connections.review.body')}</p>
            <div class="number" data-testid="invitation-id">
                <svg viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="currentColor"
                    stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                    <rect x="2" y="3.5" width="20" height="13" rx="2.5"/><path d="M12 17v3.5M7.5 20.5h9"/>
                </svg>
                {t($locale, 'settings.connections.share.mobile.number', {id: invitation.id})}
            </div>
            {#if failed}
                <p class="failure" role="alert">{t($locale, 'settings.connections.review.failed')}</p>
            {/if}
            <footer>
                <button type="button" data-testid="cancel-invitation" onclick={cancel}>{t($locale, 'shell.cancel')}</button>
                <button type="button" class="primary" disabled={pending} data-testid="confirm-invitation" onclick={confirm}>
                    <span aria-live="polite">{t($locale, pending ? 'settings.connections.review.connecting'
                        : failed ? 'shell.retry' : 'settings.connections.review.confirm')}</span>
                </button>
            </footer>
        {/if}
        {#if typeof invitation === 'string' && candidate}
            {#if failed}
                <p class="failure" role="alert">{t($locale, 'settings.connections.review.failed')}</p>
            {/if}
            <button type="button" class="primary" disabled={pending} data-testid="restore-connection" onclick={confirm}>
                <span aria-live="polite">{pending ? t($locale, 'settings.connections.review.connecting')
                    : t($locale, 'settings.connections.review.restore', {id: candidate.id})}</span>
            </button>
        {/if}
    </section>
</main>

<style>
    main {
        display: grid;
        min-height: 100dvh;
        padding: max(20px, env(safe-area-inset-top)) 16px max(20px, env(safe-area-inset-bottom));
        place-items: center;
        background: var(--canvas);
        color: var(--content);
        font: 400 1rem/1.55 var(--font-interface);
    }
    section {
        display: grid;
        width: min(100%, 28rem);
        gap: 18px;
        min-width: 0;
        padding: clamp(20px, 5vw, 32px);
        background: var(--panel);
        border: 1px solid var(--hairline);
        border-radius: var(--panel-radius);
        box-shadow: var(--glass-pill-shadow);
        overflow-wrap: anywhere;
    }
    .brand, .number { display: flex; align-items: center; gap: 10px; font-weight: 650; }
    .brand span {
        display: grid;
        place-items: center;
        width: 28px;
        height: 28px;
        border-radius: 8px;
        font: 700 1.25rem/1 var(--font-display);
        background: var(--content);
        color: var(--canvas);
    }
    h1, p { margin: 0; }
    h1 { font: 650 1.35rem/1.35 var(--font-display); text-wrap: balance; }
    .number { background: var(--group-bg); font-variant-numeric: tabular-nums; padding: 14px; border-radius: var(--field-radius); }
    .number svg { flex: none; }
    .failure { padding: 12px; border-radius: var(--field-radius); background: var(--danger-bg); }
    footer { display: flex; gap: 10px; flex-wrap: wrap; }
    button { min-height: 44px; height: auto; white-space: normal; flex: 1 1 5rem; font: inherit; font-weight: 550; }
    button.primary { flex: 2 1 9rem; }
</style>
