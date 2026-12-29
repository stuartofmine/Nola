<script lang="ts">
    import { onDestroy, onMount, tick } from 'svelte';
    import { api, ApiError } from '../lib/api';
    import { safeLoginNext, validHostToken, loginErrorKind } from '../lib/login';
    import { settingsSession } from '../lib/settingsSession';
    import { locale, localePreference, supportedLocales, t, setLocale } from '../lib/i18n';
    import type { Locale } from '../lib/i18n';
    import { languageNames } from '../lib/locales/shell';
    const params = new URLSearchParams(window.location.search);
    const next = safeLoginNext(params.get('next'));
    let token = $state('');
    let revealed = $state(false);
    let busy = $state(false);
    let canReturn = $state(false);
    let pasteHint = $state(false);
    let pastePending = $state(false);
    let inputRevision = 0;
    let error = $state(params.has('error') ? loginErrorKind(params.get('error') ?? '') : '');
    let attempted = $state(false);
    const invalidToken = $derived(attempted && !validHostToken(token));
    let errorElement = $state<HTMLParagraphElement>();
    let input = $state<HTMLInputElement>();
    let disposed = false;
    const controller = new AbortController();
    onDestroy(() => { disposed = true; controller.abort(); token = ''; });
    onMount(() => {
        void api('/api/web/session', {signal: controller.signal}).then(value => {
            if (!disposed) canReturn = settingsSession(value).authenticated;
        }).catch(() => { /* Keep sign-in available when an existing session cannot be confirmed. */ });
    });
    const errorText = $derived(error ? t($locale, `shell.login.error.${error}`) : '');
    const isWindows = typeof navigator !== 'undefined' && /Win/i.test(navigator.platform || navigator.userAgent);

    async function pasteToken() {
        if (busy || pastePending) return;
        const revision = inputRevision;
        pastePending = true;
        pasteHint = false;
        try {
            const text = (await navigator.clipboard?.readText())?.trim();
            if (disposed || busy || revision !== inputRevision) return;
            if (text) {
                token = text;
                error = '';
                attempted = false;
            } else {
                pasteHint = true;
            }
        } catch {
            if (!disposed && !busy && revision === inputRevision) pasteHint = true;
        } finally {
            pastePending = false;
            if (!disposed && !busy && revision === inputRevision) input?.focus();
        }
    }

    async function connect(event: SubmitEvent) {
        event.preventDefault();
        if (busy) return;
        inputRevision++; pasteHint = false;
        attempted = true;
        if (!validHostToken(token)) { input?.focus(); return; }
        busy = true; error = '';
        try {
            const response = await api<{ authenticated: boolean }>('/api/web/login', {
                method: 'POST', body: JSON.stringify({ token: token.trim() }), signal: controller.signal,
            });
            if (disposed) return;
            if (response.authenticated !== true) throw new Error('session not established');
            token = ''; revealed = false;
            window.location.replace(next);
        } catch (cause) {
            if (disposed) return;
            error = cause instanceof ApiError ? loginErrorKind(cause.message) : 'network';
            busy = false;
            await tick(); errorElement?.focus();
        }
    }

</script>

<svelte:head><title>{t($locale, 'shell.login.page_title')}</title><meta name="referrer" content="no-referrer" /></svelte:head>
<main id="page-main" tabindex="-1" class="login-shell" lang={$locale}>
    <section class="login-card" aria-labelledby="login-title">
        <div class="topline">
            <div class="brand"><span class="mark" aria-hidden="true">n</span><span class="wordmark">Nola</span></div>
            <label class="language-selector"><span>{t($locale, 'shell.language')}</span>
                <select value={$localePreference} onchange={event => setLocale(event.currentTarget.value as Locale | 'system')}>
                    <option value="system">{t($locale, 'shell.language.system')}</option>
                    {#each supportedLocales as language}<option value={language} lang={language}>{languageNames[language]}</option>{/each}
                </select>
            </label>
        </div>
        <header><h1 id="login-title">{t($locale, 'shell.login.title')}</h1><p class="muted">{t($locale, 'shell.login.subtitle')}</p></header>
        {#if params.get('logged_out') === '1'}<p class="notice" role="status">{t($locale, 'shell.login.signed_out')}</p>{/if}
        {#if errorText}<p class="notice error" role="alert" tabindex="-1" bind:this={errorElement}>{errorText}</p>{/if}
        <form novalidate onsubmit={connect} aria-busy={busy} autocomplete="off">
            <label for="host-token">{t($locale, 'shell.login.token')}</label>
            <div class="secret">
                <input id="host-token" bind:this={input} type={revealed ? 'text' : 'password'} bind:value={token} placeholder={t($locale, 'shell.login.token_placeholder')} oninput={() => { inputRevision++; error = ''; attempted = false; pasteHint = false; }} required maxlength="256" autocomplete="off" spellcheck="false" autocapitalize="none" disabled={busy} aria-describedby={invalidToken ? "token-validation" : pasteHint ? "paste-help" : undefined} aria-invalid={invalidToken} />
                <button type="button" disabled={busy || pastePending} onclick={pasteToken}>{t($locale, 'shell.login.paste')}</button>
                <button type="button" disabled={busy} aria-controls="host-token" aria-pressed={revealed} onclick={() => { revealed = !revealed; input?.focus(); }}>{t($locale, revealed ? 'shell.login.hide' : 'shell.login.show')}</button>
            </div>
            {#if pasteHint}<p id="paste-help" class="muted" role="status">{t($locale, 'shell.login.paste_help')}</p>{/if}
            {#if invalidToken}<p id="token-validation" class="error" role="alert">{t($locale, 'shell.login.token_validation')}</p>{/if}
            <button class="primary connect" disabled={busy || !token.trim()}>{t($locale, busy ? 'shell.login.connecting' : 'shell.login.connect')}</button>
            {#if canReturn}<button type="button" disabled={busy} onclick={() => window.location.replace(next)}>{t($locale, 'shell.cancel')}</button>{/if}
        </form>
        <details>
            <summary class="disclosure-toggle">{t($locale, 'shell.login.need_token')}</summary>
            <p>{t($locale, 'shell.login.token_location')}</p>
            <div class="token-paths">
                {#if isWindows}
                    <div><span class="path-label">Windows</span><code>%USERPROFILE%\.nola\web\mobile-access-token</code></div>
                    <div><span class="path-label">macOS / Linux</span><code>~/.nola/web/mobile-access-token</code></div>
                {:else}
                    <div><span class="path-label">macOS / Linux</span><code>~/.nola/web/mobile-access-token</code></div>
                    <div><span class="path-label">Windows</span><code>%USERPROFILE%\.nola\web\mobile-access-token</code></div>
                {/if}
            </div>
        </details>
    </section>
</main>

<style>
    .login-shell {
        min-height: 100dvh; display: grid; grid-template-columns: minmax(0, 1fr); place-items: center;
        padding: max(24px, env(safe-area-inset-top, 0px)) max(16px, env(safe-area-inset-right, 0px))
            max(24px, env(safe-area-inset-bottom, 0px)) max(16px, env(safe-area-inset-left, 0px));
        background: var(--canvas);
    }
    .login-card {
        width: min(100%, 480px); display: grid; grid-template-columns: minmax(0, 1fr);
        gap: 20px; padding: clamp(18px, 5vw, 30px);
        background: var(--surface); border: 1px solid var(--hairline);
        border-radius: 20px; box-shadow: var(--surface-shadow);
    }
    .topline, .brand, .language-selector { display: flex; align-items: center; gap: 8px; }
    .topline { justify-content: space-between; }
    .brand { flex: none; }
    .mark {
        display: grid; place-items: center; width: 30px; height: 30px;
        background: var(--content); color: var(--canvas); border-radius: 9px;
        font: italic 600 20px/1 Georgia, serif;
    }
    .wordmark { font-size: var(--text-heading); font-weight: 650; letter-spacing: -.015em; }
    .language-selector { min-width: 0; font-size: var(--text-detail); color: var(--muted); }
    .language-selector select {
        width: auto; min-width: 0; min-height: 44px; color: var(--content); text-overflow: ellipsis;
        background-color: transparent; border-color: transparent; box-shadow: none;
        text-align: end; text-align-last: end;
    }
    .language-selector select:hover { background-color: var(--row-hover); }
    .language-selector select:focus-visible { border-color: var(--input-focus-border); }
    header h1 { margin: 0; font-size: 1.5rem; line-height: 1.3; }
    header p { margin: 6px 0 0; color: var(--content); line-height: 1.5; }
    form { display: grid; grid-template-columns: minmax(0, 1fr); gap: 8px; }
    form > label { font-size: var(--text-panel); font-weight: 550; }
    form p { margin: 0; font-size: var(--text-panel); line-height: 1.5; }
    form p.muted { color: var(--content); }
    .secret { display: grid; grid-template-columns: minmax(0, 1fr) auto auto; gap: 8px; }
    .secret input, form button { min-height: 44px; border-radius: var(--field-radius); }
    .secret input { min-width: 0; }
    .secret button { min-width: 60px; }
    .secret button[aria-pressed='true'] { background: var(--row-selected); border-color: var(--input-focus-border); }
    .connect { margin-top: 8px; font-size: var(--text-panel); }
    form > button:not(.primary) { background: transparent; box-shadow: none; border-color: transparent; }
    form > button:not(.primary):hover:not(:disabled) { background: var(--row-hover); }
    details { border-top: 1px solid var(--row-divider); }
    summary {
        width: 100%; min-height: 44px; padding-top: 8px; cursor: pointer;
        color: var(--content); font-size: var(--text-body); font-weight: 550;
    }
    details p { margin: 4px 0 12px; line-height: 1.5; }
    .token-paths {
        display: grid; grid-template-columns: minmax(0, 1fr); padding: 0 14px;
        border-radius: var(--panel-radius); background: var(--group-bg);
    }
    .token-paths > div { display: grid; gap: 5px; padding: 12px 0; }
    .token-paths > div + div { border-top: 1px solid var(--row-divider); }
    .path-label { font-size: var(--text-panel); font-weight: 600; }
    code { user-select: text; overflow-wrap: anywhere; font-size: var(--text-panel); line-height: 1.5; }
    @media (max-width: 480px) {
        .login-card { gap: 16px; }
        .language-selector span { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
        .secret { grid-template-columns: repeat(2, minmax(0, 1fr)); }
        .secret input { grid-column: 1 / -1; }
    }
    @media (prefers-contrast: more), (forced-colors: active) {
        .login-card, .language-selector select, form > button:not(.primary) { border-color: currentColor; }
    }
</style>
