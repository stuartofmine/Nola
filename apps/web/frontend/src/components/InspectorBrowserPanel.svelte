<script lang="ts">
    import { onDestroy, untrack } from 'svelte';
    import { errorMessage } from '../lib/api';
    import { locale, localizedToolName, t } from '../lib/i18n';
    import { getV2BrowserState, type V2BrowserState, type V2Message } from '../lib/v2Chat';
    import { safeExternalHttpUrl } from '../lib/safeUrl';
    const CHROME_WEB_STORE_EXTENSION_URL = 'https://chromewebstore.google.com/detail/jehlokkgfkkahdepoanebeonapkdbbic';

    let { conversationId, messages, active = true, refreshToken = 0, hideWhenConnected = false }: {
        conversationId: string;
        messages: V2Message[];
        active?: boolean;
        refreshToken?: number;
        hideWhenConnected?: boolean;
    } = $props();

    let browserState = $state<V2BrowserState>({ managedAvailable: false, managedConnected: false, nativeConnected: false, pages: [] });
    let loaded = $state(false);
    let loading = $state(false);
    let error = $state('');
    let previewExpanded = $state(false);
    let disposed = false, loadToken = 0, loadedConversationId = '';
    let controller: AbortController | null = null;

    // Structural key ignoring streaming text/reasoning deltas so regexes and page scans do not re-run at 60fps.
    const transcriptStructuralKey = $derived.by(() => {
        let toolCount = 0;
        for (const msg of messages) {
            if (msg.toolCalls) toolCount += msg.toolCalls.length;
        }
        return `${conversationId}:${messages.length}:${messages.at(-1)?.id ?? ''}:${toolCount}`;
    });

    const transcriptBrowserPages = $derived.by(() => {
        if (!active) return [];
        transcriptStructuralKey;
        const pages: Array<{ id: string; title: string; url: string }> = [];
        const seen = new Set<string>();
        for (const msg of untrack(() => messages)) {
            for (const tc of msg.toolCalls ?? []) {
                if (!/browser|web_fetch|web_search|navigate|page/i.test(tc.name)) continue;
                const args = tc.arguments && typeof tc.arguments === 'object' ? (tc.arguments as Record<string, unknown>) : null;
                const url = safeExternalHttpUrl(typeof args?.url === 'string' ? args.url : typeof args?.uri === 'string' ? args.uri : '');
                if (url && !seen.has(url)) {
                    seen.add(url);
                    pages.push({ id: tc.callId, title: localizedToolName($locale, tc.name), url });
                }
            }
        }
        return pages;
    });

    const browserHealthyAndHidden = $derived(
        hideWhenConnected && !error && (!loaded || browserState.nativeConnected || browserState.managedConnected),
    );
    const safePreviewUrl = $derived(safeExternalHttpUrl(browserState.previewUrl));
    const mergedPages = $derived.by(() => {
        const list: Array<{ id: string; title: string; url: string }> = [];
        const seen = new Set<string>();
        for (const page of browserState.pages) {
            const url = safeExternalHttpUrl(page.url);
            if (url && !seen.has(url)) { seen.add(url); list.push({ id: page.id, title: page.title, url }); }
        }
        for (const tp of transcriptBrowserPages) {
            if (!seen.has(tp.url)) { seen.add(tp.url); list.push(tp); }
        }
        return list;
    });

    async function load(id: string) {
        controller?.abort();
        controller = new AbortController();
        const { signal } = controller;
        const token = ++loadToken;
        loading = true; error = '';
        try {
            const next = await getV2BrowserState(signal);
            if (!disposed && !signal.aborted && conversationId === id && token === loadToken) {
                browserState = next;
                loaded = true;
            }
        } catch (cause) {
            if (!disposed && !signal.aborted && conversationId === id && loadToken === token) error = errorMessage(cause);
        } finally {
            if (!disposed && loadToken === token) loading = false;
        }
    }

    $effect(() => {
        if (!active) return;
        const id = conversationId;
        refreshToken;
        if (id !== loadedConversationId) {
            loadedConversationId = id;
            error = '';
            previewExpanded = false;
        }
        if (id) void load(id);
        return () => { controller?.abort(); };
    });

    onDestroy(() => { disposed = true; controller?.abort(); });
</script>

{#if active && !browserHealthyAndHidden}
<div class="browser-panel">
    {#if error}<p class="bp-error" role="alert">{error}</p>{/if}
    <section class="bp-section" aria-label={t($locale, 'chatBrowser.title')}>
        <div class="bp-head">
            <h3>{t($locale, 'chatBrowser.title')}</h3>
            <button type="button" class="bp-btn" onclick={() => void load(conversationId)} disabled={loading}>{t($locale, 'chatBrowser.refresh')}</button>
        </div>
        <div class="bp-status-grid">
            <div class="bp-stat">
                <span>{t($locale, 'chatBrowser.managed')}</span>
                <strong class:connected={browserState.managedConnected}>
                    {t($locale, browserState.managedConnected ? 'chatBrowser.active' : browserState.managedAvailable ? 'chatBrowser.available' : 'chatBrowser.disconnected')}
                </strong>
            </div>
            <div class="bp-stat">
                <span>{t($locale, 'chatBrowser.native')}</span>
                <strong class:connected={browserState.nativeConnected}>
                    {t($locale, browserState.nativeConnected ? 'chatBrowser.connected' : 'chatBrowser.disconnected')}
                </strong>
            </div>
        </div>
        {#if !browserState.nativeConnected}
            <div class="bp-item">
                <strong>{t($locale, 'chatBrowser.extensionTitle')}</strong>
                <p class="bp-guidance">{t($locale, 'chatBrowser.extensionHint')}</p>
                <div class="bp-actions">
                    <a class="bp-link-btn" href={CHROME_WEB_STORE_EXTENSION_URL} target="_blank" rel="noopener noreferrer">{t($locale, 'chatBrowser.installExtension')}</a>
                </div>
            </div>
        {/if}
        {#if safePreviewUrl}
            <div class="preview-box">
                <div class="bp-head">
                    <span class="bp-muted">{t($locale, 'chatBrowser.previewTitle')}</span>
                    <button type="button" class="bp-btn" onclick={() => (previewExpanded = !previewExpanded)}>
                        {t($locale, previewExpanded ? 'chatBrowser.collapse' : 'chatBrowser.expand')}
                    </button>
                </div>
                <iframe class="browser-iframe" class:expanded={previewExpanded} title={t($locale, 'chatBrowser.previewTitle')} src={safePreviewUrl} sandbox="allow-scripts" referrerpolicy="no-referrer"></iframe>
            </div>
        {/if}
        <div class="bp-sub">
            <span class="bp-sub-label">{t($locale, 'chatBrowser.pages')}</span>
            {#if mergedPages.length === 0}
                <p class="bp-muted">{t($locale, 'chatBrowser.noPages')}</p>
            {:else}
                <ul class="bp-list">
                    {#each mergedPages as page (page.url)}
                        <li class="bp-item">
                            <strong>{page.title || t($locale, 'chatBrowser.untitled')}</strong>
                            {#if page.url}<a href={page.url} target="_blank" rel="noopener noreferrer">{page.url}</a>{/if}
                        </li>
                    {/each}
                </ul>
            {/if}
        </div>
    </section>
</div>
{/if}

<style>
    .browser-panel, .bp-section, .bp-stat, .preview-box, .bp-sub, .bp-list, .bp-item { display: flex; flex-direction: column; }
    .browser-panel { gap: 16px; }
    .bp-section, .bp-list { gap: 8px; }
    .preview-box, .bp-sub, .bp-item { gap: 6px; }
    .bp-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
    .bp-item strong { min-width: 0; overflow-wrap: anywhere; }
    h3 { margin: 0; font-size: var(--text-caption); font-weight: 600; text-transform: uppercase; letter-spacing: 0.03em; color: var(--muted); }
    .bp-status-grid { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 8px; }
    .bp-stat, .bp-item { padding: 12px 14px; border: 1px solid var(--glass-rim); border-radius: 16px; background: var(--surface); font-size: var(--text-caption); }
    .bp-stat { gap: 2px; }
    .bp-stat span { font-size: var(--text-micro); color: var(--muted); }
    .bp-stat strong.connected { color: var(--success); }
    .browser-iframe { width: 100%; height: 180px; border: 1px solid var(--glass-rim); border-radius: 16px; background: var(--canvas); }
    .browser-iframe.expanded { height: 360px; }
    .bp-sub-label { font-size: var(--text-micro); font-weight: 600; color: var(--muted); }
    .bp-list { list-style: none; margin: 0; padding: 0; }
    .bp-item a { font-size: var(--text-caption); overflow-wrap: anywhere; }
    .bp-actions { display: flex; flex-wrap: wrap; gap: 6px; margin-top: 2px; }
    .bp-btn, .bp-link-btn { display: inline-flex; align-items: center; justify-content: center; min-height: 28px; padding: 4px 12px; font-size: var(--text-caption); font-weight: 500; border-radius: 999px; border: 1px solid var(--control-border); background: var(--surface); color: var(--content); text-decoration: none; cursor: pointer; transition: background-color var(--motion-fast) ease, border-color var(--motion-fast) ease; }
    .bp-btn:hover:not(:disabled), .bp-link-btn:hover { background: var(--control-hover-bg); border-color: var(--control-hover-border); }
    .bp-muted { margin: 0; font-size: var(--text-caption); color: var(--muted); }
    .bp-guidance { margin: 0; font-size: var(--text-detail); line-height: 1.55; color: var(--content); }
    .bp-error { margin: 0; padding: 10px 12px; border: 1px solid var(--danger-border); background: var(--danger-bg); border-radius: 14px; color: var(--danger); font-size: var(--text-caption); }
    @media (pointer: coarse), (max-width: 760px) { .bp-btn, .bp-link-btn { min-height: 44px; } }
</style>
