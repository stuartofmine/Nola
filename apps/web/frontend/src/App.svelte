<script lang="ts">
    import PrototypeIcon from './components/PrototypeIcon.svelte';
    import VerifyNodesStatusIndicator from './components/VerifyNodesStatusIndicator.svelte';
    import ConfirmationDialog from './components/ConfirmationDialog.svelte';
    import ToastHost from './components/ToastHost.svelte';
    import type { ConfirmationHandle } from './lib/confirmation';
    import { onMount, setContext, tick } from 'svelte';
    import { loadWorkspaceWidths } from './lib/workspaceLayout';
    let viewportWidth = $state(1280);
    let confirmation: ConfirmationHandle;
    import { mobileInformationTabs } from './lib/dataSources';
    import { resolveSettingsCategory } from './lib/settingsCategories';
    import { getCachedPage, pageLoader, prefetchPrimaryPages } from './lib/pageRoutes';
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
    import { browserNotifications } from './lib/browserNotifications';
    import {
        coreNotificationsUpdatedEvent,
        fetchCoreNotifications,
        markCoreNotificationsRead,
        unreadNotificationCount,
        type CoreNotificationItem,
    } from './lib/notifications';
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
    const primaryRoot = $derived(['/conversations', '/activity', '/settings', '/data-sources'].includes(path));
    let page = $state(loadPage(initialLocation.pathname));
    let resolvedPage = $state(getCachedPage(initialLocation.pathname));
    let content: HTMLDivElement;
    const UPDATE_BANNER_DISMISS_STORAGE_KEY = 'nola.web.dismissedUpdate';
    let availableUpdate = $state<SoftwareUpdateBannerInfo | null>(null);
    let dismissedUpdateKey = $state<string | null>(null);
    let inAppBanner = $state<CoreNotificationItem | null>(null);
    const dismissedBannerKeys = new Set<string>();
    const showUpdateBanner = $derived(
        path !== '/login'
        && !!availableUpdate
        && updateBannerDismissKey(availableUpdate) !== dismissedUpdateKey,
    );
    function dismissInAppBanner() {
        if (inAppBanner) {
            dismissedBannerKeys.add(`${inAppBanner.id}:${inAppBanner.updated_at_ms}`);
        }
        inAppBanner = null;
    }
    function openInAppNotification(item: CoreNotificationItem) {
        dismissedBannerKeys.add(`${item.id}:${item.updated_at_ms}`);
        inAppBanner = null;
        void markCoreNotificationsRead({ id: item.id })
            .then(() => {
                unreadNotificationCount.update(c => Math.max(0, c - 1));
                window.dispatchEvent(new CustomEvent(coreNotificationsUpdatedEvent));
            })
            .catch(() => {});
        const href = item.conversation_id
            ? `/chat?conversation=${encodeURIComponent(item.conversation_id)}`
            : '/activity';
        const nav = new CustomEvent(workspaceNavigationEvent, { detail: href, cancelable: true });
        if (window.dispatchEvent(nav)) window.location.assign(href);
    }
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
            if (!window.dispatchEvent(content)) {
                currentSearch = target.search;
                loadingDetail = isMobileDetail(target);
                return;
            }
        }
        path = target.pathname; currentSearch = target.search; loadingDetail = isMobileDetail(target); routeVersion++;
        resolvedPage = getCachedPage(path);
        page = resolvedPage ? Promise.resolve(resolvedPage) : loadPage(path);
        if (!resolvedPage && page) {
            const targetPath = path;
            void page.then(mod => { if (path === targetPath) resolvedPage = mod; }, () => {});
        }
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
        const seenNotificationIds = new Set<string>();
        const MAX_SEEN_NOTIFICATIONS = 200;
        const RECENT_INITIAL_WINDOW_MS = 10 * 60_000;
        let notificationsPrimed = false;
        let lastUnreadSignature = '';
        let disposed = false;
        let activeNotifAbort: AbortController | undefined;
        let notifPollTimer: ReturnType<typeof setInterval> | undefined;
        function rememberNotificationKey(key: string) {
            seenNotificationIds.add(key);
            if (seenNotificationIds.size > MAX_SEEN_NOTIFICATIONS) {
                const oldest = seenNotificationIds.values().next().value;
                if (oldest !== undefined) seenNotificationIds.delete(oldest);
            }
        }
        function isBannerWorthy(item: CoreNotificationItem): boolean {
            return item.tier === 'critical'
                || item.tier === 'actionable'
                || item.kind === 'automation_completed'
                || item.kind === 'automation_failed';
        }
        async function pollCoreNotifications() {
            if (disposed || path === '/login') return;
            activeNotifAbort?.abort();
            const controller = new AbortController();
            activeNotifAbort = controller;
            try {
                const res = await fetchCoreNotifications({ locale: $locale, unreadOnly: true, limit: 15 }, controller.signal);
                if (disposed || controller.signal.aborted) return;
                const list = res.items ?? [];
                const nextUnread = typeof res.unread_count === 'number' ? res.unread_count : list.length;
                unreadNotificationCount.set(nextUnread);
                const sig = `${nextUnread}:${list.map(i => `${i.id}:${i.updated_at_ms}`).join(',')}`;
                if (sig !== lastUnreadSignature) {
                    lastUnreadSignature = sig;
                    window.dispatchEvent(new CustomEvent(coreNotificationsUpdatedEvent, { detail: { unreadCount: nextUnread, items: list } }));
                }
                if (inAppBanner && !list.some(i => i.id === inAppBanner?.id)) {
                    inAppBanner = null;
                }
                const snap = browserNotifications.snapshot();
                const canOsNotify = snap.supported && snap.enabled && snap.permission === 'granted';
                const now = Date.now();
                if (!notificationsPrimed) {
                    let latestRecent: CoreNotificationItem | null = null;
                    for (const item of list) {
                        const key = `${item.id}:${item.updated_at_ms}`;
                        rememberNotificationKey(key);
                        if (
                            !dismissedBannerKeys.has(key)
                            && isBannerWorthy(item)
                            && (now - item.updated_at_ms <= RECENT_INITIAL_WINDOW_MS || !item.updated_at_ms)
                            && (!latestRecent || item.updated_at_ms >= latestRecent.updated_at_ms)
                        ) {
                            latestRecent = item;
                        }
                    }
                    if (latestRecent) inAppBanner = latestRecent;
                    notificationsPrimed = true;
                    return;
                }
                for (const item of list) {
                    const key = `${item.id}:${item.updated_at_ms}`;
                    if (seenNotificationIds.has(key)) continue;
                    rememberNotificationKey(key);
                    if (!dismissedBannerKeys.has(key) && isBannerWorthy(item)) {
                        inAppBanner = item;
                    }
                    if (canOsNotify && item.os_alerted) {
                        browserNotifications.notify(item.title, item.body, {
                            tag: item.collapse_key || item.id,
                            onClick: item.conversation_id ? () => {
                                const href = `/chat?conversation=${encodeURIComponent(item.conversation_id!)}`;
                                const nav = new CustomEvent(workspaceNavigationEvent, { detail: href, cancelable: true });
                                if (window.dispatchEvent(nav)) window.location.assign(href);
                            } : undefined,
                        });
                    }
                }
            } catch { /* Ignore background polling errors while offline or unauthenticated. */ }
        }
        void pollCoreNotifications();
        notifPollTimer = setInterval(() => { void pollCoreNotifications(); }, 10_000);
        const onVisible = () => { if (!document.hidden) void pollCoreNotifications(); };
        document.addEventListener('visibilitychange', onVisible);
        return () => {
            disposed = true;
            activeNotifAbort?.abort();
            if (notifPollTimer !== undefined) clearInterval(notifPollTimer);
            document.removeEventListener('visibilitychange', onVisible);
        };
    });
    onMount(() => {
        const updateController = new AbortController();
        if (path !== '/login') {
            prefetchPrimaryPages();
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
                } else if (candidate.origin === location.origin && (candidate.pathname === '/today' || candidate.pathname === '/dashboard' || candidate.pathname === '/results')) {
                    candidate.pathname = '/chat';
                    candidate.search = '';
                    candidate.hash = '';
                    normalizedHref = candidate.href;
                }
            } catch { /* Let workspaceDestination handle malformed URLs. */ }
            const target = workspaceDestination(normalizedHref, location.href);
            if (!target) return false;
            if (viewportWidth <= 760 && target.pathname === '/chat' && !target.searchParams.has('conversation')) target.pathname = '/conversations';
            if (path === '/chat' && viewportWidth > 760) {
                const content = new CustomEvent(workspaceContentNavigationEvent, {detail: target.href, cancelable: true});
                if (!window.dispatchEvent(content)) return true;
                // An unhandled chat link must load its conversation, including on history navigation.
                if (target.href === location.href) return true;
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
    {#key routeVersion}
        {#if resolvedPage}
            <div class="page-transition-shell">
                <resolvedPage.default /><span hidden aria-hidden="true" use:pageReady></span>
            </div>
        {:else}
            {#await page}
                <div class="content" class:loading-detail={loadingDetail} role="status">{t($locale, 'shell.pageLoading')}</div>
            {:then module}
                {#if module}<div class="page-transition-shell"><module.default /><span hidden aria-hidden="true" use:pageReady></span></div>{:else}<div class="content" role="alert">{t($locale, 'shell.pageLoadFailed')}</div>{/if}
            {:catch}
                <div class="content" role="alert"><p>{t($locale, 'shell.pageLoadFailed')}</p><button onclick={() => window.location.reload()}>{t($locale, 'shell.retry')}</button></div>
            {/await}
        {/if}
    {/key}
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
{#if path !== '/login' && inAppBanner}
<div class="in-app-notification-banner" data-testid="in-app-notification-banner" data-tier={inAppBanner.tier} role="status" aria-live="polite">
    <div class="in-app-notification-copy">
        {#if $unreadNotificationCount > 0}
            <span class="notif-unread-badge" data-testid="notification-unread-badge" aria-label={t($locale, 'settings.notifications.inboxTitle')}>{$unreadNotificationCount}</span>
        {/if}
        <strong>{inAppBanner.title}</strong>
        {#if inAppBanner.body}<span>{inAppBanner.body}</span>{/if}
    </div>
    <div class="in-app-notification-actions">
        <button type="button" class="in-app-notification-open" onclick={() => openInAppNotification(inAppBanner!)}>
            {t($locale, inAppBanner.conversation_id ? 'settings.notifications.openConversation' : 'settings.notifications.inboxTitle')}
        </button>
        <button type="button" class="in-app-notification-dismiss" aria-label={t($locale, 'shell.dismiss')} onclick={dismissInAppBanner}><PrototypeIcon name="close" size={14} /></button>
    </div>
</div>
{/if}
{#if primaryRoot}<div class="mobile-brand-bar"><a href="/conversations" aria-label="Nola"><span class="nola-mark">n</span><strong>Nola</strong></a><div class="mobile-brand-actions"><VerifyNodesStatusIndicator /><button type="button" aria-label={t($locale, 'shell.toggleAppearance')} onclick={toggleAppearance}><svg aria-hidden="true" viewBox="0 0 24 24">{#if $darkAppearance}<circle cx="12" cy="12" r="4"/><path d="M12 2v2m0 16v2M2 12h2m16 0h2M5 5l1 1m12 12 1 1M5 19l1-1M18 6l1-1"/>{:else}<path d="M20 14A8 8 0 0 1 10 4a8 8 0 1 0 10 10Z"/>{/if}</svg></button></div></div>{/if}
{#if path === '/login' || path === '/chat' || path === '/conversations'}
    {@render pageContent()}
{:else}
<div class="management-shell">
    {#if !primaryRoot || viewportWidth > 760}<header class="management-navigation">
        <button type="button" aria-label={t($locale, 'shell.back')} onclick={() => {
            if (path === '/data-sources' && new URL(window.location.href).searchParams.has('tab')) window.dispatchEvent(new CustomEvent(workspaceNavigationEvent, {detail: '/data-sources', cancelable: true}));
            else if ((history.state?.nolaWorkspaceIndex ?? 0) > 0) history.back();
            else window.dispatchEvent(new CustomEvent(workspaceNavigationEvent, {detail: viewportWidth > 760 ? '/chat' : '/conversations', cancelable: true}));
        }}><PrototypeIcon name="back" size={18} /></button>
        {#if path === '/connections'}
            <strong class="management-title">{t($locale, 'settings.connections.tabTitle')}</strong>
        {/if}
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
            {#if viewportWidth > 760 || path !== '/connections'}
                <a href={viewportWidth > 760 ? '/chat' : '/conversations'}>{t($locale, 'chatInspector.list.conversations')}</a>
            {/if}
            {#if $unreadNotificationCount > 0}
                <a href="/activity" class="notif-unread-badge" data-testid="notification-unread-badge" aria-label={t($locale, 'settings.notifications.inboxTitle')}>
                    {$unreadNotificationCount}
                </a>
            {/if}
            <VerifyNodesStatusIndicator />
        </div>
    </header>{/if}
    <main id="page-main" tabindex="-1">{@render pageContent()}</main>
</div>
{/if}
{#if path !== '/chat' && path !== '/login'}
<nav class="mobile-primary-navigation" aria-label={t($locale, 'shell.primaryNavigation')}>
    <a href="/conversations" aria-label={t($locale, 'shell.conversations')} aria-current={path === '/conversations' ? 'page' : undefined}><PrototypeIcon name="chat" size={19} /><span>{t($locale, 'shell.mobileConversations')}</span></a>
    <a href="/activity" aria-current={['/activity', '/scheduled-actions', '/automations'].includes(path) ? 'page' : undefined}><PrototypeIcon name="clock" size={19} /><span>{t($locale, 'shell.mobileActivity')}</span></a>
    <a href="/data-sources" aria-label={t($locale, 'shell.information')} aria-current={path === '/data-sources' ? 'page' : undefined}><PrototypeIcon name="folder" size={19} /><span>{t($locale, 'shell.mobileInformation')}</span></a>
    <a href="/settings" aria-current={['/settings', '/models', '/capabilities', '/model-test', '/connections'].includes(path) ? 'page' : undefined}><PrototypeIcon name="settings" size={19} /><span>{t($locale, 'shell.settings')}</span></a>
</nav>
{/if}
</div>

<style>
    .mobile-brand-bar { display: none; }
    @media(max-width:760px) {
        .workspace-content:has(.loading-detail, :global(.information-back), :global(.settings-back)) .mobile-brand-bar { display:none; }
        .mobile-brand-bar {
            display: flex; align-items: center; justify-content: space-between;
            padding: calc(10px + env(safe-area-inset-top, 0px)) 20px 8px;
        }
        .mobile-brand-actions { display:flex; align-items:center; gap:6px; }
        .mobile-brand-bar a { display:flex; align-items:center; gap:9px; min-height:44px; color:var(--content); }
        .mobile-brand-bar strong { font-size:22px; font-weight:600; letter-spacing:-.5px; }
        .nola-mark {
            display: grid; place-items: center; width: 30px; height: 30px;
            color: var(--canvas); background: var(--content); border-radius: 9px;
            font: italic 600 20px/1 Georgia, serif;
        }
        .mobile-brand-bar button { width:44px; height:44px; padding:10px; border:0; background:transparent; color:var(--muted); -webkit-tap-highlight-color:transparent; transition:transform 140ms var(--motion-spring), background-color 160ms ease; }
        .mobile-brand-bar button:active { transform:scale(0.93); }
        .mobile-brand-bar svg { width:20px; height:20px; fill:none; stroke:currentColor; stroke-width:1.5; }
    }
    @media(max-width:359px) { .mobile-brand-bar { padding-inline:16px; } }

    .mobile-primary-navigation { display: none; }
    @media (max-width: 760px) {
        .with-mobile-navigation {
            --nav-bottom: max(12px, env(safe-area-inset-bottom, 0px));
            --mobile-navigation-clearance: calc(6rem + var(--nav-bottom));
            display: flex;
            flex-direction: column;
            min-height: 100dvh;
        }
        .with-mobile-navigation > .management-shell,
        .with-mobile-navigation > .page-transition-shell { flex: 1 0 auto; min-height: 0; }
        .with-mobile-navigation .management-shell :global(:focus-visible:not(dialog *)) {
            scroll-margin-block-end: var(--mobile-navigation-clearance);
        }
        /* Keep the bottom bar in the document flow. Its actual height, including
           wrapped labels, is reserved after the last row on every page. */
        .mobile-primary-navigation {
            position: sticky;
            bottom: var(--nav-bottom);
            z-index: 30;
            flex: none;
            display: grid;
            grid-template-columns: repeat(4, minmax(0, 1fr));
            margin: 12px max(14px, env(safe-area-inset-right, 0px)) var(--nav-bottom) max(14px, env(safe-area-inset-left, 0px));
            gap: 2px;
            padding: 5px;
            border-radius: 999px;
            background: var(--surface);
            border: 1px solid var(--hairline);
            box-shadow: var(--shadow-float);
        }
        .mobile-primary-navigation a {
            display: flex; flex-direction: column; align-items: center; justify-content: center;
            min-width: 0; min-height: 48px; gap: 3px; padding: 4px 2px;
            font-size: var(--text-caption); line-height: 1.25; color: var(--muted);
            text-decoration: none; text-align: center; white-space: normal;
            border: 1px solid transparent; border-radius: 24px; outline-offset: -2px;
            transition: background-color var(--motion-fast) ease, color var(--motion-fast) ease;
        }
        .mobile-primary-navigation span { max-width: 100%; text-wrap: balance; hyphens: auto; overflow-wrap: anywhere; }
        .mobile-primary-navigation a[aria-current] {
            color: var(--content); font-weight: 650;
            background: var(--row-selected); box-shadow: none;
        }
        .mobile-primary-navigation a:active { background: var(--control-active-bg); color: var(--content); }
    }
    @media (max-width: 399px) {
        /* Long labels can use the spare width beside a short neighbor. */
        .mobile-primary-navigation { grid-template-columns: repeat(4, minmax(44px, auto)); }
    }
    @media (max-width: 359px) {
        .mobile-primary-navigation { margin-inline: 10px; padding: 4px; }
    }
    @media (prefers-reduced-transparency: reduce), (prefers-contrast: more) {
        .mobile-primary-navigation { box-shadow: none; border-color: var(--border); }
    }
    @media (prefers-contrast: more), (forced-colors: active) {
        .mobile-primary-navigation a[aria-current] { border-color: currentColor; }
    }
    .workspace-content:focus, #page-main:focus { outline: none; }
    .workspace-content.chat-route { display: flex; flex-direction: column; height: 100dvh; min-height: 0; }
    .workspace-content.chat-route > .page-transition-shell { flex: 1; min-height: 0; display: flex; flex-direction: column; }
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
    .in-app-notification-banner {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 12px;
        padding: calc(7px + env(safe-area-inset-top, 0px)) 14px 7px;
        background: var(--surface);
        border-bottom: 1px solid var(--hairline);
        border-left: 3px solid var(--accent);
        color: var(--content);
        font-size: 0.8125rem;
        line-height: 1.4;
        flex: none;
    }
    .in-app-notification-banner[data-tier='critical'] { border-left-color: var(--danger); }
    .in-app-notification-copy { display: flex; align-items: baseline; gap: 8px; min-width: 0; overflow: hidden; }
    .in-app-notification-copy strong { flex: none; font-weight: 600; }
    .in-app-notification-copy span { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--muted); }
    .in-app-notification-actions { display: flex; align-items: center; gap: 6px; flex: none; }
    .in-app-notification-open {
        min-height: 26px;
        padding: 2px 10px;
        border-radius: 999px;
        border: 1px solid var(--hairline);
        background: var(--accent-subtle);
        color: var(--content);
        font-size: 0.75rem;
        font-weight: 600;
        cursor: pointer;
    }
    .in-app-notification-open:hover { background: var(--composer-pill-hover-bg); }
    .in-app-notification-dismiss {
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
    .in-app-notification-dismiss:hover { background: var(--composer-pill-hover-bg); color: var(--content); }
    .notif-unread-badge {
        display: inline-flex;
        align-items: center;
        justify-content: center;
        min-width: 20px;
        height: 20px;
        min-height: 20px !important;
        padding: 0 6px;
        border-radius: 999px;
        background: var(--accent);
        color: #ffffff !important;
        font-size: 11.5px !important;
        font-weight: 700;
        line-height: 1;
        text-decoration: none;
    }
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
    .management-title { flex: 1 0 auto; font-size: 1rem; font-weight: 600; }
    .management-nav-links { display: flex; align-items: center; gap: 14px; min-width: 0; }
    .management-plugin-links { display: flex; align-items: center; gap: 10px; overflow-x: auto; }
    .management-plugin-links a { white-space: nowrap; }
    .management-nav-links a[aria-current='page'] { color: var(--content); font-weight: 600; }
</style>
