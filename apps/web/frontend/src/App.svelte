<script lang="ts">
    import { subscribeChanges } from './lib/changes';
    import { followCorePreferences } from './lib/corePreferences';
    import PrototypeIcon from './components/PrototypeIcon.svelte';
    import { conceptIcons } from './lib/conceptIcons';
    import MobileSections from './components/MobileSections.svelte';
    import VerifyNodesStatusIndicator from './components/VerifyNodesStatusIndicator.svelte';
    import ConfirmationDialog from './components/ConfirmationDialog.svelte';
    import ToastHost from './components/ToastHost.svelte';
    import type { ConfirmationHandle } from './lib/confirmation';
    import { onMount, setContext, tick } from 'svelte';
    import { slide } from 'svelte/transition';
    import { loadWorkspaceWidths } from './lib/workspaceLayout';
    let viewportWidth = $state(window.innerWidth);
    let confirmation: ConfirmationHandle;
    import { mobileInformationTabs } from './lib/dataSources';
    import { resolveSettingsCategory } from './lib/settingsCategories';
    import { modelTestParent, requestedModelTarget } from './lib/modelTest';
    import { getCachedPage, pageLoader, prefetchPrimaryPages } from './lib/pageRoutes';
    import { observedPageLoad } from './lib/pageLoad';
    function loadPage(path: string) {
        const loader = pageLoader(path);
        return loader ? observedPageLoad<Awaited<ReturnType<typeof loader>>>(path, loader, failure => console.error('[Nola] page load failed', JSON.stringify(failure))) : undefined;
    }
    import { locale, t } from './lib/i18n';
    import { desktopPluginCatalog, desktopPluginPath, extractPluginPageId, localizedPluginPageTitle } from './lib/desktopPluginPages';
    import { createWorkspaceDrafts, workspaceDraftsContext } from './lib/workspaceDrafts';
    import { initialWorkspaceLocation, mobileSettingsDestination, workspaceClick, workspaceDestination, workspaceNavigationEvent, workspaceContentNavigationEvent } from './lib/workspaceNavigation';
    import { workspacePageLocation } from './lib/workspacePageLocation';
    import { provideMobileWorkspace } from './lib/mobileWorkspace';
    import { api } from './lib/api';
    import { browserNotifications } from './lib/browserNotifications';
    import {
        coreNotificationsUpdatedEvent,
        fetchCoreNotifications,
        markCoreNotificationsRead,
        unreadNotificationCount,
        type CoreNotificationItem,
    } from './lib/notifications';
    import { destinationAt } from './lib/workspaceDestinations';
    import { extractAvailableUpdate, updateBannerDismissKey, type SoftwareUpdateBannerInfo } from './lib/softwareUpdateBanner';
    const drafts = createWorkspaceDrafts();
    setContext(workspaceDraftsContext, drafts);
    provideMobileWorkspace();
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
    const mobileLocation = workspacePageLocation();
    const connectionPath = (value: string) => value === '/connections' || value === '/device-collaboration' || value === '/models';
    const connectionRoot = $derived(connectionPath(path));
    let returnToChat = $state<number>();
    const inConnections = $derived(connectionRoot || path === '/model-test');
    const inWorkspace = $derived(['/activity', '/data-sources', '/scheduled-actions', '/automations', '/automation-session'].includes(path));
    const inSettings = $derived(['/settings', '/capabilities', '/bots', '/experts', '/plugin', '/plugin-page'].includes(path));
    const inConversations = $derived(path === '/conversations' || path === '/workspace-review');
    // Direct links have no in-app back stack. Keep the destination in the
    // same section as the selected bottom tab, including after a refresh.
    function defaultParent() {
        if (viewportWidth > 760) return '/chat';
        if (path === '/plugin' || path === '/plugin-page') return '/capabilities?tab=plugins';
        if (path === '/automation-session') return '/scheduled-actions';
        if (inConnections) return modelsHref;
        if (inWorkspace) return '/activity';
        if (inSettings) return '/settings';
        return '/conversations';
    }
    /** The page a phone returns to, named like its tab or its title. */
    let cameFrom = $state<string | undefined>(history.state?.nolaFrom);
    const backLabel = $derived.by(() => {
        const at = cameFrom ?? defaultParent().split('?')[0];
        return connectionPath(at) ? 'shell.mobileConnections'
            : at === '/activity' || at === '/data-sources' ? 'shell.mobileWorkspace'
            : at === '/chat' || at === '/conversations' ? 'shell.mobileConversations'
            : destinationAt(at)?.labelKey ?? 'shell.back';
    });
    let computerHref = $state('/connections');
    let modelsHref = $state('/models?tab=api');
    let lastWasModels = $state(false);
    let workspaceHref = $state('/activity');
    // Remember only the selected section, never an invite, requested editor,
    // specific activity or other transient parameters from a deep link.
    $effect(() => {
        if (viewportWidth > 760) return;
        const url = mobileLocation.read();
        if (url.pathname !== path) return;
        if (path === '/model-test') {
            lastWasModels = true;
            modelsHref = modelTestParent(requestedModelTarget(url.searchParams));
        } else if (connectionRoot) {
            lastWasModels = path === '/models';
            if (path === '/models') {
                const tab = url.searchParams.get('tab');
                modelsHref = '/models?tab=' + (tab === 'external' || tab === 'local' ? tab : 'api');
            } else {
                const section = url.searchParams.get('section');
                computerHref = section === 'sharing' || section === 'remoteHost' || section === 'workerPairing'
                    ? '/connections?section=' + section : '/connections';
            }
        } else if (inWorkspace) workspaceHref = path === '/data-sources' ? path : '/activity';
    });
    const activePluginPageId = $derived(
        extractPluginPageId(path + currentSearch),
    );
    let routeVersion = $state(0);
    let switchingWorkspaceSections = $state(false);
    import { darkAppearance, toggleAppearance, initializeAppearance } from './lib/appearance';
    import { dismissKeyboardOnBackgroundTap } from './lib/touchKeyboard';
    onMount(initializeAppearance);
    onMount(dismissKeyboardOnBackgroundTap);
    const primaryRoot = $derived(['/conversations', '/activity', '/settings', '/data-sources'].includes(path)
        || (viewportWidth <= 760 && connectionRoot));
    const initialPage = getCachedPage(initialLocation.pathname);
    let resolvedPage = $state(initialPage);
    let page = $state(initialPage ? undefined : loadPage(initialLocation.pathname));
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
        // Activity and Library have separate route lifetimes. Keep the tab
        // indicator moving only on a direct switch between the two overviews.
        switchingWorkspaceSections = viewportWidth <= 760 && !isMobileDetail(target) && (
            (path === '/activity' && target.pathname === '/data-sources') ||
            (path === '/data-sources' && target.pathname === '/activity' && !loadingDetail)
        );
        path = target.pathname; currentSearch = target.search; loadingDetail = isMobileDetail(target); routeVersion++;
        cameFrom = history.state?.nolaFrom;
        const fromChat = history.state?.nolaChatOrigin;
        returnToChat = connectionRoot && Number.isSafeInteger(fromChat) && fromChat >= 0 &&
            fromChat < history.state.nolaWorkspaceIndex ? fromChat : undefined;
        resolvedPage = getCachedPage(path);
        // On a cold route, the await block owns this mount. The route cache
        // serves subsequent visits without swapping an already mounted page.
        page = resolvedPage ? undefined : loadPage(path);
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
                const main = document.getElementById('page-main');
                const heading = viewportWidth <= 760 ? main?.querySelector<HTMLElement>('.page-header h1[tabindex="-1"]') : null;
                (heading ?? main ?? content)?.focus({preventScroll: true});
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
        const stopNotifFeed = subscribeChanges(['notifications'], () => { if (!document.hidden) void pollCoreNotifications(); });
        // The feed delivers changes; this only covers a Host without one.
        notifPollTimer = setInterval(() => { void pollCoreNotifications(); }, 60_000);
        const onVisible = () => { if (!document.hidden) void pollCoreNotifications(); };
        document.addEventListener('visibilitychange', onVisible);
        return () => {
            disposed = true;
            stopNotifFeed();
            activeNotifAbort?.abort();
            if (notifPollTimer !== undefined) clearInterval(notifPollTimer);
            document.removeEventListener('visibilitychange', onVisible);
        };
    });
    onMount(() => {
        const updateController = new AbortController();
        const signedIn = () => path !== '/login';
        const loadUpdate = () => {
            if (!signedIn()) return;
            void api<unknown>('/api/software-update', { signal: updateController.signal })
                .then(snapshot => {
                    if (!updateController.signal.aborted) availableUpdate = extractAvailableUpdate(snapshot);
                })
                .catch(() => { /* Never block workspace or fail noisily when update status is unavailable. */ });
        };
        if (signedIn()) prefetchPrimaryPages();
        loadUpdate();
        const stopFeeds = [followCorePreferences(signedIn), subscribeChanges(['updates'], loadUpdate)];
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
            mobileSettingsDestination(target, viewportWidth);
            if (viewportWidth <= 760 && target.pathname === '/chat' && !target.searchParams.has('conversation')
                && target.searchParams.get('handoff') !== 'select') target.pathname = '/conversations';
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
                // Preserve a direct route back to an unsent chat when setup
                // was opened from its composer. Normal tab visits are roots.
                const origin = viewportWidth <= 760 && connectionPath(target.pathname)
                    ? path === '/chat' ? index : returnToChat : undefined;
                history.pushState({nolaWorkspaceIndex: ++index, nolaChatOrigin: origin, nolaFrom: path}, '', target);
                show(target);
            }).finally(() => {
                if (token === navigationToken) navigationInFlight = false;
            });
            return true;
        };
        const click = (event: MouseEvent) => {
            const anchor = event.target instanceof Element ? event.target.closest('a') : null;
            if (!(anchor instanceof HTMLAnchorElement) || !workspaceClick(event, anchor)) return;
            if (anchor.dataset.mobileRoot && anchor.hasAttribute('aria-current')
                && (connectionRoot || path === '/activity' || path === '/data-sources' && !location.search)) {
                event.preventDefault();
                window.scrollTo({ top: 0, behavior: 'smooth' });
                return;
            }
            if (navigate(anchor.href)) event.preventDefault();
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
            for (const stop of stopFeeds) stop();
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
                <div class="content initial-load-status" class:loading-detail={loadingDetail} role="status">{t($locale, 'shell.pageLoading')}</div>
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
<div class="software-update-banner" role="status" aria-live="polite" transition:slide={{ duration: 180 }}>
    <span class="software-update-banner-text">{t($locale, 'softwareUpdate.bannerAvailable', { version: availableUpdate.version })}</span>
    <div class="software-update-banner-actions">
        <button type="button" class="software-update-banner-link" onclick={openUpdateSettings}>{t($locale, 'softwareUpdate.bannerView')}</button>
        <button type="button" class="software-update-banner-dismiss" aria-label={t($locale, 'softwareUpdate.bannerDismiss')} onclick={dismissUpdateBanner}><PrototypeIcon name="close" size={14} /></button>
    </div>
</div>
{/if}
{#if path !== '/login' && inAppBanner}
<div class="in-app-notification-banner" data-testid="in-app-notification-banner" data-tier={inAppBanner.tier} role="status" aria-live="polite" transition:slide={{ duration: 180 }}>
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
{#if primaryRoot}
    <div class="mobile-brand-bar">
        <a href="/conversations" aria-label="Nola"><span class="nola-mark">n</span><strong>Nola</strong></a>
        <div class="mobile-brand-actions">
            <VerifyNodesStatusIndicator />
            <button type="button" aria-label={t($locale, 'shell.toggleAppearance')} data-testid="mobile-appearance"
                onclick={toggleAppearance}>
                <PrototypeIcon name={$darkAppearance ? 'sun' : 'moon'} size={19} />
            </button>
        </div>
    </div>
{/if}
{#if path === '/login' || path === '/chat' || path === '/conversations'}
    {@render pageContent()}
{:else}
<div class="management-shell">
    {#if !primaryRoot || viewportWidth > 760}<header class="management-navigation">
        <button type="button" aria-label={viewportWidth <= 760 && backLabel !== 'shell.back' ? `${t($locale, 'shell.back')}: ${t($locale, backLabel)}` : t($locale, 'shell.back')} onclick={() => {
            if (path === '/data-sources' && new URL(window.location.href).searchParams.has('tab')) window.dispatchEvent(new CustomEvent(workspaceNavigationEvent, {detail: '/data-sources', cancelable: true}));
            else if ((history.state?.nolaWorkspaceIndex ?? 0) > 0) history.back();
            else window.dispatchEvent(new CustomEvent(workspaceNavigationEvent, {detail: defaultParent(), cancelable: true}));
        }}><PrototypeIcon name="back" size={18} />{#if viewportWidth <= 760}{t($locale, backLabel)}{/if}</button>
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
            {#if viewportWidth > 760}
                <a href="/chat">{t($locale, 'chatInspector.list.conversations')}</a>
            {/if}
            {#if $unreadNotificationCount > 0}
                <a href="/activity" class="notif-unread-badge" data-testid="notification-unread-badge" aria-label={t($locale, 'settings.notifications.inboxTitle')}>
                    {$unreadNotificationCount}
                </a>
            {/if}
            <VerifyNodesStatusIndicator />
        </div>
    </header>{/if}
    <main id="page-main" class:workspace-switch={switchingWorkspaceSections} tabindex="-1">
        {#if viewportWidth <= 760 && connectionRoot}
            <div class="mobile-connection-controls">
                <header class="page-header mobile-connection-header mobile-root-heading">
                    <h1 tabindex="-1">{t($locale, 'shell.mobileConnections')}</h1>
                    {#if returnToChat !== undefined}
                        <button type="button" data-testid="return-to-chat"
                            onclick={() => { if (returnToChat !== undefined) history.go(returnToChat - history.state.nolaWorkspaceIndex); }}>
                            <PrototypeIcon name="back" size={16} />{t($locale, 'chatPage.backToChat')}
                        </button>
                    {/if}
                </header>
                <MobileSections page={path === '/models' ? 'models' : 'computer'} computer={computerHref} models={modelsHref} />
            </div>
        {/if}
        {@render pageContent()}
    </main>
</div>
{/if}
{#if path !== '/chat' && path !== '/login'}
<nav class="mobile-primary-navigation" aria-label={t($locale, 'shell.primaryNavigation')}>
    <a href="/conversations" aria-label={t($locale, 'shell.conversations')} aria-current={inConversations ? 'page' : undefined}><PrototypeIcon name={conceptIcons.chats} size={19} /><span>{t($locale, 'shell.mobileConversations')}</span></a>
    <a href={lastWasModels ? modelsHref : computerHref} data-mobile-root="connections" aria-current={inConnections ? 'page' : undefined}><PrototypeIcon name={conceptIcons.connections} size={19} /><span>{t($locale, 'shell.mobileConnections')}</span></a>
    <a href={workspaceHref} data-mobile-root="workspace" aria-current={inWorkspace ? 'page' : undefined}><PrototypeIcon name={conceptIcons.workspace} size={19} /><span>{t($locale, 'shell.mobileWorkspace')}</span></a>
    <a href="/settings" aria-current={inSettings ? 'page' : undefined}><PrototypeIcon name={conceptIcons.settings} size={19} /><span>{t($locale, 'shell.settings')}</span></a>
</nav>
{/if}
</div>

<style>
    .mobile-brand-bar { display: none; }
    @media(max-width:760px) {
        .workspace-content:has(.loading-detail, :global(.information-back), :global(.settings-back)) .mobile-brand-bar { display:none; }
        .mobile-brand-bar {
            display: flex; align-items: center; justify-content: space-between;
            padding: calc(4px + env(safe-area-inset-top, 0px)) calc(var(--mobile-gutter) - 10px) 0 var(--mobile-gutter);
        }
        .mobile-brand-actions { display:flex; align-items:center; gap:0; }
        .mobile-brand-bar a { display:flex; align-items:center; gap:8px; min-height:44px; color:var(--content); }
        .mobile-brand-bar strong { font-size:.9375rem; font-weight:600; letter-spacing:-.01em; color:var(--muted); }
        .nola-mark {
            display: grid; place-items: center; width: 22px; height: 22px;
            color: var(--canvas); background: var(--content); border-radius: 7px;
            font: italic 600 15px/1 Georgia, serif;
        }
        .mobile-brand-bar button { display:grid; place-items:center; width:44px; height:44px; padding:0; border:0; background:transparent; color:var(--muted); -webkit-tap-highlight-color:transparent; transition:transform 140ms var(--motion-spring), background-color 160ms ease; }
        .mobile-brand-bar button:active { transform:scale(0.93); }
    }

    .mobile-primary-navigation { display: none; }
    @media (max-width: 760px) {
        .management-shell :global(.page-header h1[tabindex="-1"]:focus-visible) {
            outline: 2px solid var(--info); outline-offset: 3px; box-shadow: none; border-radius: 5px;
        }
        .mobile-connection-header button { max-width: 52%; min-height: 44px; white-space: normal; }
        .with-mobile-navigation {
            --mobile-gutter: clamp(12px, 4.25vw, 20px);
            --nav-bottom: max(12px, env(safe-area-inset-bottom, 0px));
            --mobile-navigation-clearance: calc(6rem + var(--nav-bottom));
            display: flex;
            flex-direction: column;
            min-height: 100dvh;
        }
        .with-mobile-navigation > .management-shell,
        .with-mobile-navigation > .page-transition-shell { flex: 1 0 auto; min-height: 0; }
        .with-mobile-navigation > .page-transition-shell:has(> :global(.conversation-list-page)) {
            display: flex; flex-direction: column;
        }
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
    @media (min-width: 520px) and (max-width: 760px) and (max-height: 460px) {
        .mobile-brand-bar { padding-block: max(2px, env(safe-area-inset-top)) 2px; }
        .mobile-connection-controls { display: flex; align-items: center; flex-wrap: wrap; }
        .mobile-connection-controls .mobile-connection-header {
            padding-block: 0; min-height: 44px;
        }
        .mobile-connection-header:not(:has(button)) { width: auto; margin-inline: 0; padding-inline-end: 0; }
        .mobile-connection-controls :global(.mobile-sections) { flex: 1 1 19rem; }
        .mobile-primary-navigation { padding: 3px; }
        .mobile-primary-navigation a { flex-direction: row; min-height: 44px; gap: 6px; }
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
        color: var(--on-accent) !important;
        font-size: var(--text-caption) !important;
        font-weight: 700;
        line-height: 1;
        text-decoration: none;
    }
    @media (pointer: coarse) {
        .software-update-banner-dismiss,
        .in-app-notification-dismiss {
            width: 44px;
            height: 44px;
            min-width: 44px;
            min-height: 44px;
        }
        .software-update-banner-link,
        .in-app-notification-open {
            min-height: 44px;
            padding-inline: 14px;
        }
    }
    .management-shell { display: flex; flex-direction: column; min-height: 100dvh; }
    .management-shell > main { flex: 1; display: flex; flex-direction: column; min-height: 0; }
    .management-navigation { min-height: 48px; display: flex; align-items: center; justify-content: space-between; gap: 16px; padding: env(safe-area-inset-top, 0px) 16px 0; border-bottom: 1px solid var(--hairline); }
    .management-navigation button, .management-navigation a { min-height: 44px; display: flex; align-items: center; color: var(--muted); }
    .management-navigation button { min-width: 44px; justify-content: center; border: 0; background: transparent; }
    @media (max-width: 760px) {
        .management-navigation > button { flex-shrink: 0; gap: 4px; margin-inline-start: -6px; padding-inline: 0 12px; color: var(--content); font-size: var(--text-body); font-weight: 500; }
        /* An open Bot or expert has its own way back to the list. */
        .management-shell:has(:global(.bot-mgr.showing-detail), :global(.capability-panel:not([hidden]) .mgr-standalone.showing-detail)) > .management-navigation { display: none; }
        .management-navigation { padding: calc(4px + env(safe-area-inset-top, 0px)) calc(var(--mobile-gutter, 16px) - 10px) 0 var(--mobile-gutter, 16px); border-bottom: 0; }
        .management-navigation > button:active { background: var(--control-active-bg); }
    }
    .management-navigation a { text-decoration: none; font-size: .875rem; }
    .management-title { flex: 1 0 auto; font-size: 1rem; font-weight: 600; }
    .management-nav-links { display: flex; align-items: center; gap: 14px; min-width: 0; }
    .management-plugin-links { display: flex; align-items: center; gap: 10px; overflow-x: auto; }
    .management-plugin-links a { white-space: nowrap; }
    .management-nav-links a[aria-current='page'] { color: var(--content); font-weight: 600; }
</style>
