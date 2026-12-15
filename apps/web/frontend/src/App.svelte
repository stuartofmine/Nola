<script lang="ts">
    import PrototypeIcon from './components/PrototypeIcon.svelte';
    import ConfirmationDialog from './components/ConfirmationDialog.svelte';
    import ToastHost from './components/ToastHost.svelte';
    import type { ConfirmationHandle } from './lib/confirmation';
    import { onMount, setContext, tick } from 'svelte';
    import { loadWorkspaceWidths } from './lib/workspaceLayout';
    let viewportWidth = $state(1280);
    let confirmation: ConfirmationHandle;
    import { mobileInformationTabs } from './lib/dataSources';
    import { resolveSettingsCategory } from './lib/settingsCategories';
    import { pageLoader } from './lib/pageRoutes';
    import { observedPageLoad } from './lib/pageLoad';
    function loadPage(path: string) {
        const loader = pageLoader(path);
        return loader ? observedPageLoad<Awaited<ReturnType<typeof loader>>>(path, loader, failure => console.error('[Nola] page load failed', JSON.stringify(failure))) : undefined;
    }
    import { locale, t } from './lib/i18n';
    import { desktopPluginCatalog, desktopPluginPath, extractPluginPageId, localizedPluginPageTitle } from './lib/desktopPluginPages';
    import { createWorkspaceDrafts, workspaceDraftsContext } from './lib/workspaceDrafts';
    import { initialWorkspaceLocation, workspaceClick, workspaceDestination, workspaceNavigationEvent, workspaceContentNavigationEvent } from './lib/workspaceNavigation';
    import { api } from './lib/api';
    import { extractAvailableUpdate, updateBannerDismissKey, type SoftwareUpdateBannerInfo } from './lib/softwareUpdateBanner';
    const drafts = createWorkspaceDrafts();
    setContext(workspaceDraftsContext, drafts);
    const initialLocation = initialWorkspaceLocation(window.location.href, window.innerWidth);
    if (initialLocation.href !== window.location.href) window.history.replaceState(window.history.state, '', initialLocation);
    function isMobileDetail(target: URL) {
        const tab = target.searchParams.get('tab');
        return target.pathname === '/data-sources' && (tab === 'usage' || mobileInformationTabs.some(item => item === tab))
            || target.pathname === '/settings' && !!resolveSettingsCategory(target.searchParams.get('section'));
    }
    let loadingDetail = $state(isMobileDetail(initialLocation));
    let path = $state(initialLocation.pathname);
    let currentSearch = $state(initialLocation.search);
    const activePluginPageId = $derived(
        extractPluginPageId(path + currentSearch),
    );
    let routeVersion = $state(0);
    import { darkAppearance, toggleAppearance, initializeAppearance } from './lib/appearance';
    import { dismissKeyboardOnBackgroundTap } from './lib/touchKeyboard';
    onMount(initializeAppearance);
    onMount(dismissKeyboardOnBackgroundTap);
    const primaryRoot = $derived(['/today', '/conversations', '/activity', '/settings', '/data-sources'].includes(path));
    let page = $state(loadPage(initialLocation.pathname));
    let content: HTMLDivElement;
    const UPDATE_BANNER_DISMISS_STORAGE_KEY = 'nola.web.dismissedUpdate';
    let availableUpdate = $state<SoftwareUpdateBannerInfo | null>(null);
    let dismissedUpdateKey = $state<string | null>(null);
    const showUpdateBanner = $derived(
        path !== '/login'
        && !!availableUpdate
        && updateBannerDismissKey(availableUpdate) !== dismissedUpdateKey,
    );
    function dismissUpdateBanner() {
        if (!availableUpdate) return;
        const key = updateBannerDismissKey(availableUpdate);
        dismissedUpdateKey = key;
        try { sessionStorage.setItem(UPDATE_BANNER_DISMISS_STORAGE_KEY, key); } catch { /* Optional browser preference. */ }
    }
    function openUpdateSettings() {
        const event = new CustomEvent(workspaceNavigationEvent, { detail: '/settings?section=updates', cancelable: true });
        if (window.dispatchEvent(event)) window.location.assign('/settings?section=updates');
    }
    async function mayLeave() {
        // Preserve all existing editor guards when navigation no longer unloads
        // the document. The browser itself only prompts on trusted unload events.
        const event = new Event('beforeunload', {cancelable: true});
        window.dispatchEvent(event);
        if (!event.defaultPrevented) return true;
        if (confirmation) {
            return confirmation.ask({
                title: t($locale, 'shell.confirm'),
                description: t($locale, 'shell.navigationDiscard'),
                confirmLabel: t($locale, 'shell.confirm'),
                destructive: true,
            });
        }
        return false;
    }
    function show(target: URL) {
        const isDesktopChatMounted = path === '/chat' && viewportWidth > 760;
        if (isDesktopChatMounted && target.pathname !== '/login') {
            const content = new CustomEvent(workspaceContentNavigationEvent, { detail: target.href, cancelable: true });
            if (!window.dispatchEvent(content) || target.pathname === '/chat') {
                currentSearch = target.search;
                loadingDetail = isMobileDetail(target);
                return;
            }
        }
        path = target.pathname; currentSearch = target.search; loadingDetail = isMobileDetail(target); routeVersion++;
        page = loadPage(path);
        window.scrollTo(0, 0);
    }
    function pageReady(node: HTMLElement) {
        const generation = routeVersion;
        let cancelled = false, frame = 0;
        if (generation > 0) void tick().then(() => {
            if (cancelled) return;
            frame = requestAnimationFrame(() => {
                if (cancelled || generation !== routeVersion || !node.isConnected
                    || document.querySelector('dialog:modal')) return;
                const focused = document.activeElement;
                if (focused instanceof HTMLInputElement || focused instanceof HTMLTextAreaElement
                    || focused instanceof HTMLSelectElement || (focused instanceof HTMLElement && focused.isContentEditable)) return;
                (document.getElementById('page-main') ?? content)?.focus({preventScroll: true});
            });
        });
        return {destroy() { cancelled = true; if (frame) cancelAnimationFrame(frame); }};
    }
    onMount(() => {
        try { loadWorkspaceWidths(localStorage); } catch { /* Optional browser preference. */ }
        try { dismissedUpdateKey = sessionStorage.getItem(UPDATE_BANNER_DISMISS_STORAGE_KEY); } catch { /* Optional browser preference. */ }
        const updateController = new AbortController();
        if (path !== '/login') {
            void api<unknown>('/api/software-update', { signal: updateController.signal })
                .then(snapshot => {
                    if (!updateController.signal.aborted) {
                        availableUpdate = extractAvailableUpdate(snapshot);
                    }
                })
                .catch(() => { /* Never block workspace or fail noisily when update status is unavailable. */ });
        }
        let index = 0;
        let restoring = false;
        let restoringTimer: ReturnType<typeof setTimeout> | undefined;
        const armRestoring = () => {
            restoring = true;
            clearTimeout(restoringTimer);
            restoringTimer = setTimeout(() => {
                restoring = false;
                restoringTimer = undefined;
            }, 500);
        };
        const clearRestoring = () => {
            restoring = false;
            clearTimeout(restoringTimer);
            restoringTimer = undefined;
        };
        let navigationToken = 0;
        let navigationInFlight = false;
        history.replaceState({...history.state, nolaWorkspaceIndex: index}, '');
        const navigate = (href: string) => {
            let normalizedHref = href;
            try {
                const candidate = new URL(href, location.href);
                if (candidate.origin === location.origin && (candidate.pathname === '/' || candidate.pathname === '/ui' || candidate.pathname === '/ui/')) {
                    candidate.pathname = '/chat';
                    normalizedHref = candidate.href;
                }
            } catch { /* Let workspaceDestination handle malformed URLs. */ }
            const target = workspaceDestination(normalizedHref, location.href);
            if (!target) return false;
            if (viewportWidth <= 760 && target.pathname === '/chat' && !target.searchParams.has('conversation')) target.pathname = '/conversations';
            if (path === '/chat' && viewportWidth > 760) {
                const content = new CustomEvent(workspaceContentNavigationEvent, {detail: target.href, cancelable: true});
                if (!window.dispatchEvent(content)) return true;
                if (target.pathname === '/chat') {
                    if (target.href !== location.href) {
                        history.pushState({nolaWorkspaceIndex: ++index}, '', target);
                    }
                    currentSearch = target.search;
                    return true;
                }
            }
            if (navigationInFlight) return true;
            const token = ++navigationToken;
            navigationInFlight = true;
            void mayLeave().then(allowed => {
                if (token !== navigationToken) return;
                if (!allowed) return;
                history.pushState({nolaWorkspaceIndex: ++index}, '', target);
                show(target);
            }).finally(() => {
                if (token === navigationToken) navigationInFlight = false;
            });
            return true;
        };
        const click = (event: MouseEvent) => {
            const anchor = event.target instanceof Element ? event.target.closest('a') : null;
            if (anchor instanceof HTMLAnchorElement && workspaceClick(event, anchor) && navigate(anchor.href)) event.preventDefault();
        };
        const requested = (event: Event) => {
            if (event instanceof CustomEvent && typeof event.detail === 'string' && navigate(event.detail)) event.preventDefault();
        };
        const pop = (event: PopStateEvent) => {
            if (restoring) { clearRestoring(); return; }
            const next = event.state?.nolaWorkspaceIndex;
            if (!Number.isSafeInteger(next)) { location.reload(); return; }
            // Native fragment entries keep the same workspace index. They do
            // not discard an editor and must not remount the current page.
            if (next === index) return;
            if (navigationInFlight) {
                armRestoring();
                history.go(index - next);
                return;
            }
            const token = ++navigationToken;
            const prevIndex = index;
            navigationInFlight = true;
            void mayLeave().then(allowed => {
                if (token !== navigationToken) return;
                if (!allowed) {
                    const current = history.state?.nolaWorkspaceIndex;
                    const delta = Number.isSafeInteger(current) ? prevIndex - current : prevIndex - next;
                    if (delta !== 0) {
                        armRestoring();
                        history.go(delta);
                    }
                    return;
                }
                const current = history.state?.nolaWorkspaceIndex;
                index = Number.isSafeInteger(current) ? current : next;
                show(new URL(location.href));
            }).finally(() => {
                if (token === navigationToken) navigationInFlight = false;
            });
        };
        const unload = (event: BeforeUnloadEvent) => {
            if (event.isTrusted && drafts.needsUnloadConfirmation) { event.preventDefault(); event.returnValue = ''; }
        };
        document.addEventListener('click', click);
        window.addEventListener(workspaceNavigationEvent, requested);
        window.addEventListener('popstate', pop);
        window.addEventListener('beforeunload', unload);
        return () => {
            clearRestoring();
            navigationToken++;
            navigationInFlight = false;
            updateController.abort();
            document.removeEventListener('click', click);
            window.removeEventListener(workspaceNavigationEvent, requested);
            window.removeEventListener('popstate', pop);
            window.removeEventListener('beforeunload', unload);
            drafts.clear();
        };
    });
</script>

{#snippet pageContent()}
    {#key routeVersion}{#await page}
        <div class="content" class:loading-detail={loadingDetail} role="status">{t($locale, 'shell.pageLoading')}</div>
    {:then module}
        {#if module}<module.default /><span hidden aria-hidden="true" use:pageReady></span>{:else}<div class="content" role="alert">{t($locale, 'shell.pageLoadFailed')}</div>{/if}
    {:catch}
        <div class="content" role="alert"><p>{t($locale, 'shell.pageLoadFailed')}</p><button onclick={() => window.location.reload()}>{t($locale, 'shell.retry')}</button></div>
    {/await}{/key}
{/snippet}

<svelte:window bind:innerWidth={viewportWidth} />
<ConfirmationDialog bind:this={confirmation} />
<ToastHost hasMobileNav={path !== '/chat' && path !== '/login'} />
<a class="skip-content" href="#page-main" onclick={event => { event.preventDefault(); (document.getElementById('page-main') ?? content)?.focus(); }}>{t($locale, 'shell.skipContent')}</a>
<div bind:this={content} tabindex="-1" class="workspace-content" class:chat-route={path === '/chat'} class:with-mobile-navigation={path !== '/chat' && path !== '/login'}>
{#if showUpdateBanner && availableUpdate}
<div class="software-update-banner" role="status" aria-live="polite">
    <span class="software-update-banner-text">{t($locale, 'softwareUpdate.bannerAvailable', { version: availableUpdate.version })}</span>
    <div class="software-update-banner-actions">
        <button type="button" class="software-update-banner-link" onclick={openUpdateSettings}>{t($locale, 'softwareUpdate.bannerView')}</button>
        <button type="button" class="software-update-banner-dismiss" aria-label={t($locale, 'softwareUpdate.bannerDismiss')} onclick={dismissUpdateBanner}><PrototypeIcon name="close" size={14} /></button>
    </div>
</div>
{/if}
{#if primaryRoot}<div class="mobile-brand-bar"><a href="/conversations" aria-label="Nola"><span class="nola-mark">n</span><strong>Nola</strong></a><button type="button" aria-label={t($locale, 'shell.toggleAppearance')} onclick={toggleAppearance}><svg aria-hidden="true" viewBox="0 0 24 24">{#if $darkAppearance}<circle cx="12" cy="12" r="4"/><path d="M12 2v2m0 16v2M2 12h2m16 0h2M5 5l1 1m12 12 1 1M5 19l1-1M18 6l1-1"/>{:else}<path d="M20 14A8 8 0 0 1 10 4a8 8 0 1 0 10 10Z"/>{/if}</svg></button></div>{/if}
{#if path === '/login' || path === '/chat' || path === '/conversations' || path === '/today'}
    {@render pageContent()}
{:else}
<div class="management-shell">
    {#if !primaryRoot || viewportWidth > 760}<header class="management-navigation">
        <button type="button" aria-label={t($locale, 'shell.back')} onclick={() => {
            if (path === '/data-sources' && new URL(window.location.href).searchParams.has('tab')) window.dispatchEvent(new CustomEvent(workspaceNavigationEvent, {detail: '/data-sources', cancelable: true}));
            else if ((history.state?.nolaWorkspaceIndex ?? 0) > 0) history.back();
            else window.dispatchEvent(new CustomEvent(workspaceNavigationEvent, {detail: viewportWidth > 760 ? '/chat' : '/conversations', cancelable: true}));
        }}><PrototypeIcon name="back" size={18} /></button>
        <div class="management-nav-links">
            {#if $desktopPluginCatalog.pages.length}
                <nav class="management-plugin-links" aria-label={t($locale, 'plugin.pages')}>
                    {#each $desktopPluginCatalog.pages as pluginPage (pluginPage.id)}
                        <a
                            href={desktopPluginPath(pluginPage.id)}
                            aria-current={activePluginPageId === pluginPage.id ? 'page' : undefined}
                        >
                            {localizedPluginPageTitle(pluginPage, $locale)}
                        </a>
                    {/each}
                </nav>
            {/if}
            <a href={viewportWidth > 760 ? '/chat' : '/conversations'}>{t($locale, 'chatInspector.list.conversations')}</a>
        </div>
    </header>{/if}
    <main id="page-main" tabindex="-1">{@render pageContent()}</main>
</div>
{/if}
{#if path !== '/chat' && path !== '/login'}
<nav class="mobile-primary-navigation" aria-label={t($locale, 'shell.primaryNavigation')}>
    <a href="/conversations" aria-label={t($locale, 'shell.conversations')} aria-current={path === '/conversations' ? 'page' : undefined}><PrototypeIcon name="chat" size={19} /><span>{t($locale, 'shell.mobileConversations')}</span></a>
    <a href="/activity" aria-current={['/activity', '/results', '/scheduled-actions', '/automations'].includes(path) ? 'page' : undefined}><PrototypeIcon name="clock" size={19} /><span>{t($locale, 'shell.mobileActivity')}</span></a>
    <a href="/data-sources" aria-label={t($locale, 'shell.information')} aria-current={path === '/data-sources' ? 'page' : undefined}><PrototypeIcon name="folder" size={19} /><span>{t($locale, 'shell.mobileInformation')}</span></a>
    <a href="/settings" aria-current={['/settings', '/models', '/capabilities', '/model-test'].includes(path) ? 'page' : undefined}><PrototypeIcon name="settings" size={19} /><span>{t($locale, 'shell.settings')}</span></a>
</nav>
{/if}
</div>

<style>
    .mobile-brand-bar { display: none; }
    @media(max-width:760px) {
        .workspace-content:has(.loading-detail, :global(.information-back), :global(.settings-back)) .mobile-brand-bar { display:none; }
        .mobile-brand-bar { display:flex; align-items:center; justify-content:space-between; padding:calc(20px + env(safe-area-inset-top)) 20px 12px; min-height:80px; }
        .mobile-brand-bar a { display:flex; align-items:center; gap:14px; color:var(--content); }
        .mobile-brand-bar strong { font-size:22px; font-weight:600; letter-spacing:-.5px; }
        .nola-mark { font: bold 34px Georgia,serif; }
        .mobile-brand-bar button { width:44px; height:44px; padding:10px; border:0; background:transparent; color:var(--muted); -webkit-tap-highlight-color:transparent; transition:transform 140ms var(--motion-spring), background-color 160ms ease; }
        .mobile-brand-bar button:active { transform:scale(0.93); }
        .mobile-brand-bar svg { width:20px; height:20px; fill:none; stroke:currentColor; stroke-width:1.5; }
    }
    @media(max-width:359px) { .mobile-brand-bar { padding-inline:16px; } }

    .mobile-primary-navigation { display: none; }
    @media (max-width: 760px) {
        .with-mobile-navigation { display: flex; flex-direction: column; min-height: 100dvh; --mobile-navigation-clearance: calc(116px + env(safe-area-inset-bottom, 0px)); padding-bottom: var(--mobile-navigation-clearance); }
        .with-mobile-navigation::after {
            content: '';
            position: fixed;
            left: 0;
            right: 0;
            bottom: 0;
            height: calc(44px + env(safe-area-inset-bottom, 0px));
            z-index: 25;
            pointer-events: none;
            background: linear-gradient(0deg, color-mix(in srgb, var(--canvas) 48%, transparent) 0%, transparent 100%);
        }
        .with-mobile-navigation .management-shell { flex: 1; min-height: 0; }
        .mobile-primary-navigation {
            position: fixed;
            left: 14px;
            right: 14px;
            bottom: max(12px, env(safe-area-inset-bottom, 0px));
            z-index: 30;
            display: grid;
            grid-template-columns: repeat(4, minmax(0, 1fr));
            gap: 4px;
            padding: 5px;
            border-radius: 999px;
            background: var(--glass-bg);
            backdrop-filter: var(--glass-filter);
            -webkit-backdrop-filter: var(--glass-filter);
            border: 1px solid color-mix(in srgb, var(--glass-rim) 85%, rgba(255, 255, 255, 0.45));
            box-shadow:
                inset 0 1px 0 rgba(255, 255, 255, 0.72),
                inset 0 -0.5px 0 rgba(0, 0, 0, 0.06),
                0 12px 32px rgba(0, 0, 0, 0.11),
                0 2px 8px rgba(0, 0, 0, 0.05);
        }
        :global(:root[data-appearance='dark']) .mobile-primary-navigation {
            border-color: rgba(255, 255, 255, 0.16);
            box-shadow:
                inset 0 1px 0 rgba(255, 255, 255, 0.22),
                inset 0 -0.5px 0 rgba(255, 255, 255, 0.05),
                0 14px 36px rgba(0, 0, 0, 0.46),
                0 2px 10px rgba(0, 0, 0, 0.28);
        }
        @media (prefers-color-scheme: dark) {
            :global(:root:not([data-appearance='light'])) .mobile-primary-navigation {
                border-color: rgba(255, 255, 255, 0.16);
                box-shadow:
                    inset 0 1px 0 rgba(255, 255, 255, 0.22),
                    inset 0 -0.5px 0 rgba(255, 255, 255, 0.05),
                    0 14px 36px rgba(0, 0, 0, 0.46),
                    0 2px 10px rgba(0, 0, 0, 0.28);
            }
        }
        .mobile-primary-navigation a {
            min-width: 0;
            min-height: 48px;
            display: flex;
            flex-direction: column;
            gap: 3px;
            align-items: center;
            justify-content: center;
            padding: 4px 6px;
            font-size: 11.5px;
            line-height: 15px;
            color: var(--muted);
            text-decoration: none;
            border: 1px solid transparent;
            border-radius: 999px;
            -webkit-tap-highlight-color: transparent;
            transition: transform 140ms var(--motion-spring), background-color 160ms ease, box-shadow 160ms ease;
        }
        .mobile-primary-navigation a:active {
            transform: scale(0.93);
        }
        .mobile-primary-navigation a[aria-current] {
            color: var(--content);
            font-weight: 600;
            background: rgba(255, 255, 255, 0.78);
            border-color: rgba(255, 255, 255, 0.9);
            box-shadow: 0 2px 8px rgba(0, 0, 0, 0.08);
        }
        :global(:root[data-appearance='dark']) .mobile-primary-navigation a[aria-current] {
            background: rgba(255, 255, 255, 0.14);
            border-color: rgba(255, 255, 255, 0.18);
            box-shadow: 0 2px 10px rgba(0, 0, 0, 0.28);
        }
        @media (prefers-color-scheme: dark) {
            :global(:root:not([data-appearance='light'])) .mobile-primary-navigation a[aria-current] {
                background: rgba(255, 255, 255, 0.14);
                border-color: rgba(255, 255, 255, 0.18);
                box-shadow: 0 2px 10px rgba(0, 0, 0, 0.28);
            }
        }
    }

    @media (max-width: 359px) { .mobile-primary-navigation { left: 10px; right: 10px; padding: 4px; } }
    .mobile-primary-navigation span { max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .workspace-content:focus, #page-main:focus { outline: none; }
    .workspace-content.chat-route { display: flex; flex-direction: column; height: 100dvh; min-height: 0; }
    .workspace-content.chat-route :global(.chat-shell) { flex: 1; height: auto; min-height: 0; }
    .software-update-banner {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 12px;
        padding: calc(6px + env(safe-area-inset-top, 0px)) 14px 6px;
        background: var(--accent-subtle);
        border-bottom: 1px solid var(--hairline);
        color: var(--content);
        font-size: 0.8125rem;
        line-height: 1.4;
        flex: none;
    }
    .software-update-banner-text { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-weight: 500; }
    .software-update-banner-actions { display: flex; align-items: center; gap: 6px; flex: none; }
    .software-update-banner-link {
        min-height: 26px;
        padding: 2px 10px;
        border-radius: 999px;
        border: 1px solid var(--hairline);
        background: var(--surface);
        color: var(--content);
        font-size: 0.75rem;
        font-weight: 600;
        cursor: pointer;
    }
    .software-update-banner-link:hover { background: var(--composer-pill-hover-bg); }
    .software-update-banner-dismiss {
        display: grid;
        place-items: center;
        width: 26px;
        height: 26px;
        min-width: 26px;
        min-height: 26px;
        padding: 0;
        border: 0;
        border-radius: 999px;
        background: transparent;
        color: var(--muted);
        cursor: pointer;
    }
    .software-update-banner-dismiss:hover { background: var(--composer-pill-hover-bg); color: var(--content); }
    @media (pointer: coarse) {
        .software-update-banner-dismiss {
            width: 44px;
            height: 44px;
            min-width: 44px;
            min-height: 44px;
        }
    }
    .management-shell { display: flex; flex-direction: column; min-height: 100dvh; }
    .management-shell > main { flex: 1; display: flex; flex-direction: column; min-height: 0; }
    .management-navigation { min-height: 48px; display: flex; align-items: center; justify-content: space-between; gap: 16px; padding: env(safe-area-inset-top, 0px) 16px 0; border-bottom: 1px solid var(--hairline); }
    .management-navigation button, .management-navigation a { min-height: 44px; display: flex; align-items: center; color: var(--muted); }
    .management-navigation button { min-width: 44px; justify-content: center; border: 0; background: transparent; }
    .management-navigation a { text-decoration: none; font-size: .875rem; }
    .management-nav-links { display: flex; align-items: center; gap: 14px; overflow-x: auto; }
    .management-plugin-links { display: flex; align-items: center; gap: 10px; }
    .management-nav-links a[aria-current='page'] { color: var(--content); font-weight: 600; }
</style>
