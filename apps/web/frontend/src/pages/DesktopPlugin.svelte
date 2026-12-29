<script lang="ts">
    import { onMount, untrack } from 'svelte';
    import PrototypeIcon from '../components/PrototypeIcon.svelte';
    import InformationEmpty from '../components/InformationEmpty.svelte';
    import { conceptIcons } from '../lib/conceptIcons';
    import { api as base, errorMessage } from '../lib/api';
    import { darkAppearance } from '../lib/appearance';
    import {
        desktopPluginCatalog,
        desktopPluginsChanged,
        dispatchOpenChatWithPrompt,
        isLoopbackPluginUrl,
        localizedPluginPageTitle,
        normalizeRenderMode,
        pluginFrameDocument,
        readHostThemeTokens,
        setPluginPageBadge,
        type DesktopPluginDocument,
        type DesktopPluginPage,
        type PluginRenderMode,
    } from '../lib/desktopPluginPages';
    import { locale, t } from '../lib/i18n';
    import { pushToast } from '../lib/toast';
    import { navigateWorkspace } from '../lib/workspaceNavigation';
    import { workspacePageApi, workspacePageLocation } from '../lib/workspacePageLocation';

    const location = workspacePageLocation();
    const api = workspacePageApi(base);
    const id = $derived(location.read().searchParams.get('id'));
    const catalogPage = $derived($desktopPluginCatalog.pages.find(item => item.id === id));

    let loaded = $state<DesktopPluginDocument>();
    let error = $state('');
    let reloadNonce = $state(0);
    let iframeEl = $state<HTMLIFrameElement | null>(null);

    const activePage = $derived<DesktopPluginPage | undefined>(
        loaded && loaded.id === id ? loaded : catalogPage,
    );
    const renderMode = $derived<PluginRenderMode>(normalizeRenderMode(activePage?.render_mode));
    const displayTitle = $derived(
        activePage ? localizedPluginPageTitle(activePage, $locale) : t($locale, 'plugin.pages'),
    );
    const modeLabel = $derived.by(() => {
        switch (renderMode) {
            case 'dsh_cordis': return t($locale, 'plugin.modeDsh');
            case 'a2ui': return t($locale, 'plugin.modeA2ui');
            case 'local_service': return t($locale, 'plugin.modeLocal');
            default: return t($locale, 'plugin.modeHtml');
        }
    });

    const currentLoaded = $derived(loaded?.id === id ? loaded : undefined);

    const loopbackEmbedUrl = $derived.by(() => {
        const rawUrl = currentLoaded?.url ?? catalogPage?.url;
        if (!rawUrl || !isLoopbackPluginUrl(rawUrl)) return undefined;
        try {
            const parsed = new URL(rawUrl);
            if (renderMode === 'dsh_cordis') {
                parsed.searchParams.set('embedded', 'nola');
                parsed.searchParams.set('theme', $darkAppearance ? 'dark' : 'light');
                parsed.searchParams.set('locale', $locale);
            }
            if (reloadNonce > 0) {
                parsed.searchParams.set('_nola_reload', String(reloadNonce));
            }
            return parsed.toString();
        } catch {
            return undefined;
        }
    });

    const dshCliMissing = $derived(
        renderMode === 'dsh_cordis'
        && !currentLoaded?.html
        && !loopbackEmbedUrl
        && currentLoaded?.dsh_cli_available === false
        && currentLoaded?.launch?.ready !== true,
    );

    const invalidLocalServiceUrl = $derived(
        renderMode === 'local_service'
        && Boolean(currentLoaded?.url ?? catalogPage?.url)
        && !loopbackEmbedUrl,
    );

    const a2uiPayload = $derived<Record<string, unknown> | null>(
        renderMode === 'a2ui'
        && (currentLoaded?.a2ui ?? catalogPage?.a2ui)
        && typeof (currentLoaded?.a2ui ?? catalogPage?.a2ui) === 'object'
            ? ((currentLoaded?.a2ui ?? catalogPage?.a2ui) as Record<string, unknown>)
            : null,
    );

    $effect(() => {
        const item = catalogPage;
        const nonce = reloadNonce;
        if (!item) {
            loaded = undefined;
            error = '';
            return;
        }
        if (!location.active()) return;

        const mode = normalizeRenderMode(item.render_mode);
        if (nonce === 0 && (mode === 'dsh_cordis' || mode === 'local_service') && item.url) {
            loaded = { ...item };
            error = '';
            return;
        }
        if (nonce === 0 && mode === 'a2ui' && item.a2ui) {
            loaded = { ...item };
            error = '';
            return;
        }

        const controller = new AbortController();
        error = '';
        void (async () => {
            try {
                const doc = await api<DesktopPluginDocument>(`/api/plugins/pages?${new URLSearchParams({ id: item.id, reload: String(nonce) })}`, {
                    signal: controller.signal,
                });
                if (controller.signal.aborted) return;
                if (doc.id !== item.id) throw new Error(t($locale, 'plugin.unavailable'));
                loaded = { ...item, ...doc };
            } catch (cause) {
                if (controller.signal.aborted) return;
                // Fallback to static asset route if plugin_id + entry are declared
                if (item.plugin_id && item.entry) {
                    try {
                        const pageSlug = item.id.includes(':') ? item.id.split(':').slice(1).join(':') : item.id;
                        const assetPath = `/api/plugins/${encodeURIComponent(item.plugin_id)}/pages/${encodeURIComponent(pageSlug)}/asset/${item.entry.replace(/^\/+/, '')}`;
                        const res = await fetch(assetPath, { signal: controller.signal });
                        if (res.ok) {
                            const html = await res.text();
                            if (!controller.signal.aborted) {
                                loaded = { ...item, html };
                                return;
                            }
                        }
                    } catch {
                        // Fall through to reporting original error
                    }
                }
                if (!controller.signal.aborted) {
                    loaded = undefined;
                    error = errorMessage(cause);
                }
            }
        })();
        return () => controller.abort();
    });

    // Build sandboxed blob document with initial theme/locale; subsequent theme/locale
    // switches sync live via postMessage without reloading the iframe.
    const frameDocument = $derived.by(() => {
        if (!loaded || loaded.id !== id || typeof loaded.html !== 'string') return undefined;
        const _nonce = reloadNonce;
        void _nonce;
        const initialTheme = untrack(() => ($darkAppearance ? 'dark' : 'light'));
        const initialLocale = untrack(() => $locale);
        const pluginId = loaded.plugin_id || loaded.package || loaded.id;
        return pluginFrameDocument(loaded.html, localizedPluginPageTitle(loaded, initialLocale), {
            pageId: loaded.id,
            pluginId,
            theme: initialTheme,
            locale: initialLocale,
            tokens: readHostThemeTokens(),
        });
    });

    let frameURL = $state<string>();
    $effect(() => {
        if (!frameDocument) {
            frameURL = undefined;
            return;
        }
        const url = URL.createObjectURL(new Blob([frameDocument], { type: 'text/html;charset=UTF-8' }));
        frameURL = url;
        return () => URL.revokeObjectURL(url);
    });

    function syncHostContextToIframe() {
        const win = iframeEl?.contentWindow;
        if (!win) return;
        const theme = $darkAppearance ? 'dark' : 'light';
        const tokens = readHostThemeTokens();
        win.postMessage({ type: 'nola:theme', theme, tokens }, '*');
        win.postMessage({ type: 'nola:locale', locale: $locale }, '*');
    }

    $effect(() => {
        const _dark = $darkAppearance;
        const _lang = $locale;
        void _dark;
        void _lang;
        // Wait a frame so documentElement computed CSS variables reflect the new appearance.
        const raf = requestAnimationFrame(() => syncHostContextToIframe());
        return () => cancelAnimationFrame(raf);
    });

    function openPromptInChat(prompt: string, newConversation = false) {
        const trimmed = prompt.trim();
        if (!trimmed) return;
        const handled = dispatchOpenChatWithPrompt({ prompt: trimmed, newConversation });
        if (!handled) {
            const params = new URLSearchParams({ prompt: trimmed });
            if (newConversation) params.set('new', '1');
            navigateWorkspace(`/chat?${params.toString()}`);
        }
        pushToast(t($locale, 'plugin.sentToChat'), 'success');
    }

    function handleSendToChat() {
        const prompt = t($locale, 'plugin.sendPromptTemplate', { title: displayTitle });
        openPromptInChat(prompt, false);
    }

    function handleRefresh() {
        reloadNonce += 1;
        window.dispatchEvent(new Event(desktopPluginsChanged));
    }

    onMount(() => {
        const handleMessage = (event: MessageEvent) => {
            if (!iframeEl?.contentWindow || event.source !== iframeEl.contentWindow) return;
            const data = event.data;
            if (!data || typeof data !== 'object') return;
            const msg = data as Record<string, unknown>;
            const current = activePage;
            if (!current) return;

            if (msg.type === 'nola:setBadge') {
                const count = typeof msg.count === 'number' ? msg.count : null;
                setPluginPageBadge(current.id, count);
                return;
            }

            if (msg.type === 'nola:toast' && typeof msg.message === 'string' && msg.message.trim()) {
                const level = msg.level === 'error' ? 'error' : msg.level === 'success' ? 'success' : 'info';
                pushToast(msg.message.trim(), level);
                return;
            }

            if (msg.type === 'nola:openWithPrompt' && typeof msg.prompt === 'string') {
                openPromptInChat(msg.prompt, Boolean(msg.newConversation));
                return;
            }
            if (msg.source === 'nola-plugin' && typeof msg.type === 'string') {
                const payload = (msg.payload && typeof msg.payload === 'object' ? msg.payload : {}) as Record<string, unknown>;
                if ((msg.type === 'openWithPrompt' || msg.type === 'chat.openWithPrompt') && typeof payload.prompt === 'string') {
                    openPromptInChat(payload.prompt, Boolean(payload.newConversation));
                    return;
                }
                if (msg.type === 'toast' && typeof payload.message === 'string') {
                    const level = payload.level === 'error' ? 'error' : payload.level === 'success' ? 'success' : 'info';
                    pushToast(payload.message, level);
                    return;
                }
            }

            if (msg.type === 'nola:rpc' && typeof msg.requestId === 'string' && typeof msg.method === 'string') {
                const requestId = msg.requestId;
                const method = msg.method;
                const params = msg.params && typeof msg.params === 'object' ? msg.params : {};
                const pluginId = current.plugin_id || current.package || current.id;
                const targetWin = iframeEl.contentWindow;
                void api<unknown>(`/api/plugins/${encodeURIComponent(pluginId)}/rpc`, {
                    method: 'POST',
                    body: JSON.stringify({ method, params, page_id: current.id }),
                }).then(result => {
                    targetWin?.postMessage({ type: 'nola:rpc:result', requestId, ok: true, result }, '*');
                }).catch(err => {
                    targetWin?.postMessage({ type: 'nola:rpc:result', requestId, ok: false, error: errorMessage(err) }, '*');
                });
            }
        };
        window.addEventListener('message', handleMessage);
        return () => window.removeEventListener('message', handleMessage);
    });
</script>

<div class="plugin-host">
    {#if activePage}
        <header class="plugin-header">
            <div class="plugin-header-title">
                <PrototypeIcon name="overview" size={16} />
                <h1 title={displayTitle}>{displayTitle}</h1>
                <span class="plugin-mode-badge" data-mode={renderMode}>{modeLabel}</span>
            </div>
            <div class="plugin-header-actions">
                <button
                    type="button"
                    class="plugin-header-btn"
                    onclick={handleRefresh}
                    title={t($locale, 'plugin.refresh')}
                >
                    {t($locale, 'plugin.refresh')}
                </button>
                <button
                    type="button"
                    class="plugin-header-btn primary"
                    onclick={handleSendToChat}
                >
                    <PrototypeIcon name="chat" size={14} />
                    <span>{t($locale, 'plugin.sendToChat')}</span>
                </button>
            </div>
        </header>
    {/if}

    <div class="plugin-body">
        {#if dshCliMissing}
            <section class="plugin-status-card" role="status">
                <h2>{t($locale, 'plugin.dshCliMissingTitle')}</h2>
                <p>{t($locale, 'plugin.dshCliMissing')}</p>
                <pre class="plugin-code-snippet"><code>npm install -g @deepseek-ai/dsh</code></pre>
                <div class="plugin-status-actions">
                    <button type="button" class="plugin-header-btn primary" onclick={handleRefresh}>
                        {t($locale, 'plugin.refresh')}
                    </button>
                    <a class="plugin-manage-link" href="/capabilities?tab=plugins">{t($locale, 'plugin.manage')}</a>
                </div>
            </section>
        {:else if invalidLocalServiceUrl}
            <section class="plugin-status-card" role="alert">
                <p>{t($locale, 'plugin.localServiceInvalid')}</p>
                <a class="plugin-manage-link" href="/capabilities?tab=plugins">{t($locale, 'plugin.manage')}</a>
            </section>
        {:else if loopbackEmbedUrl && (renderMode === 'dsh_cordis' || renderMode === 'local_service')}
            <iframe
                bind:this={iframeEl}
                title={displayTitle}
                src={loopbackEmbedUrl}
                sandbox="allow-scripts allow-forms allow-same-origin"
                referrerpolicy="no-referrer"
                onload={syncHostContextToIframe}
            ></iframe>
        {:else if renderMode === 'a2ui'}
            {#if a2uiPayload}
                <section class="plugin-a2ui-surface">
                    {#if typeof a2uiPayload.title === 'string'}
                        <h2>{a2uiPayload.title}</h2>
                    {/if}
                    {#if typeof a2uiPayload.subtitle === 'string'}
                        <p class="a2ui-subtitle">{a2uiPayload.subtitle}</p>
                    {/if}
                    {#if typeof a2uiPayload.summary === 'string'}
                        <p class="a2ui-summary">{a2uiPayload.summary}</p>
                    {/if}
                    {#if Array.isArray(a2uiPayload.items)}
                        <div class="a2ui-grid">
                            {#each a2uiPayload.items as item, idx (idx)}
                                {#if item && typeof item === 'object'}
                                    {@const card = item as Record<string, unknown>}
                                    <article class="a2ui-card">
                                        {#if typeof card.title === 'string'}
                                            <h3>{card.title}</h3>
                                        {/if}
                                        {#if typeof card.description === 'string'}
                                            <p>{card.description}</p>
                                        {:else if typeof card.value === 'string' || typeof card.value === 'number'}
                                            <p class="a2ui-metric">{String(card.value)}</p>
                                        {/if}
                                        {#if typeof card.prompt === 'string' && card.prompt.trim()}
                                            <button
                                                type="button"
                                                class="plugin-header-btn"
                                                onclick={() => openPromptInChat(String(card.prompt), false)}
                                            >
                                                {typeof card.actionLabel === 'string' ? card.actionLabel : t($locale, 'plugin.sendToChat')}
                                            </button>
                                        {/if}
                                    </article>
                                {/if}
                            {/each}
                        </div>
                    {/if}
                </section>
            {:else}
                <section class="plugin-status-card" role="status">
                    <p>{t($locale, 'plugin.a2uiUnsupported')}</p>
                </section>
            {/if}
        {:else if frameDocument && frameURL && loaded}
            <iframe
                bind:this={iframeEl}
                title={displayTitle}
                src={frameURL}
                sandbox="allow-scripts allow-forms"
                referrerpolicy="no-referrer"
                onload={syncHostContextToIframe}
            ></iframe>
        {:else if error || $desktopPluginCatalog.error || ($desktopPluginCatalog.ready && !catalogPage)}
            <InformationEmpty icon={conceptIcons.capabilities} title={t($locale, 'plugin.unavailable')} detail={error || $desktopPluginCatalog.error || undefined}>
                {#if error || $desktopPluginCatalog.error}
                    <button type="button" class="primary" onclick={handleRefresh}>{t($locale, 'plugin.refresh')}</button>
                {/if}
                <a class="button" class:primary={!error && !$desktopPluginCatalog.error} href="/capabilities?tab=plugins">{t($locale, 'plugin.manage')}</a>
            </InformationEmpty>
        {:else}
            <p class="content" role="status">{t($locale, 'shell.pageLoading')}</p>
        {/if}
    </div>
</div>

<style>
    .plugin-host {
        display: flex;
        flex-direction: column;
        width: 100%;
        height: 100%;
        min-height: 0;
        flex: 1;
        background: var(--canvas);
    }
    .plugin-header {
        height: 44px;
        min-height: 44px;
        flex: none;
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 12px;
        padding: 0 14px;
        border-bottom: 1px solid var(--hairline);
        background: var(--surface, var(--canvas));
    }
    .plugin-header-title {
        display: flex;
        align-items: center;
        gap: 8px;
        min-width: 0;
        color: var(--content);
    }
    .plugin-header-title h1 {
        margin: 0;
        font-size: 0.875rem;
        font-weight: 600;
        line-height: 1.2;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }
    .plugin-mode-badge {
        flex: none;
        display: inline-flex;
        align-items: center;
        padding: 1px 7px;
        border-radius: 999px;
        font-size: var(--text-micro);
        font-weight: 600;
        letter-spacing: 0.02em;
        color: var(--muted);
        background: var(--composer-pill-hover-bg, rgba(127, 127, 127, 0.12));
        border: 1px solid var(--hairline);
    }
    .plugin-mode-badge[data-mode='dsh_cordis'] {
        color: var(--accent, var(--content));
        background: var(--accent-subtle);
    }
    .plugin-header-actions {
        display: flex;
        align-items: center;
        gap: 8px;
        flex: none;
    }
    .plugin-header-btn {
        display: inline-flex;
        align-items: center;
        gap: 6px;
        min-height: 28px;
        padding: 4px 10px;
        border-radius: 8px;
        border: 1px solid var(--hairline);
        background: var(--control-bg);
        color: var(--content);
        font-size: 0.78rem;
        font-weight: 500;
        cursor: pointer;
        transition: background-color 140ms ease, border-color 140ms ease;
    }
    .plugin-header-btn:hover:not(:disabled) {
        background: var(--composer-pill-hover-bg);
    }
    .plugin-header-btn.primary {
        background: var(--primary-bg);
        border-color: var(--primary-border);
        color: var(--on-primary-btn, var(--on-primary));
        font-weight: 600;
    }
    .plugin-header-btn.primary:hover:not(:disabled) {
        background: var(--primary-hover-bg);
        border-color: var(--primary-hover-border);
        color: var(--on-primary-btn, var(--on-primary));
    }
    .plugin-header-btn.primary:active:not(:disabled) {
        background: var(--primary-active-bg);
        border-color: var(--primary-hover-border);
        color: var(--on-primary-btn, var(--on-primary));
    }
    .plugin-body {
        display: flex;
        flex-direction: column;
        flex: 1;
        min-height: 0;
        overflow: auto;
    }
    iframe {
        display: block;
        width: 100%;
        height: 100%;
        flex: 1;
        min-height: calc(100dvh - 93px);
        border: 0;
        background: var(--canvas);
    }
    :global(.content-document-panel) iframe {
        min-height: 100%;
    }
    @media (max-width: 700px) {
        iframe {
            min-height: calc(100dvh - 174px - env(safe-area-inset-top) - env(safe-area-inset-bottom));
        }
    }
    .plugin-status-card {
        max-width: 560px;
        margin: 32px auto;
        padding: 20px 24px;
        border-radius: 14px;
        border: 1px solid var(--hairline);
        background: var(--surface, var(--canvas));
        color: var(--content);
    }
    .plugin-status-card h2 {
        margin: 0 0 8px;
        font-size: 1rem;
        font-weight: 600;
    }
    .plugin-status-card p {
        margin: 0 0 12px;
        color: var(--muted);
        font-size: 0.875rem;
        line-height: 1.5;
    }
    .plugin-code-snippet {
        margin: 0 0 16px;
        padding: 10px 12px;
        border-radius: 8px;
        background: var(--canvas);
        border: 1px solid var(--hairline);
        font-size: 0.8125rem;
        overflow-x: auto;
    }
    .plugin-status-actions {
        display: flex;
        align-items: center;
        gap: 12px;
        flex-wrap: wrap;
    }
    .plugin-manage-link {
        display: inline-flex;
        align-items: center;
        min-height: 32px;
        font-size: 0.85rem;
        color: var(--accent, var(--content));
        text-decoration: none;
    }
    .plugin-manage-link:hover {
        text-decoration: underline;
    }
    .plugin-a2ui-surface {
        max-width: 820px;
        width: 100%;
        margin: 0 auto;
        padding: 20px 24px 32px;
        color: var(--content);
    }
    .plugin-a2ui-surface h2 {
        margin: 0 0 6px;
        font-size: 1.125rem;
    }
    .a2ui-subtitle, .a2ui-summary {
        margin: 0 0 14px;
        color: var(--muted);
        font-size: 0.875rem;
        line-height: 1.5;
    }
    .a2ui-grid {
        display: grid;
        grid-template-columns: repeat(auto-fill, minmax(220px, 1fr));
        gap: 12px;
    }
    .a2ui-card {
        padding: 14px 16px;
        border-radius: 12px;
        border: 1px solid var(--hairline);
        background: var(--surface, var(--canvas));
        display: flex;
        flex-direction: column;
        gap: 8px;
    }
    .a2ui-card h3 {
        margin: 0;
        font-size: 0.9rem;
        font-weight: 600;
    }
    .a2ui-card p {
        margin: 0;
        font-size: 0.84rem;
        color: var(--muted);
    }
    .a2ui-metric {
        font-size: 1.25rem !important;
        font-weight: 600;
        color: var(--content) !important;
    }
</style>
