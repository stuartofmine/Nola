import { writable } from 'svelte/store';
import { managementContentPath } from './conversationContentTabs.ts';
import { pageLoader } from './pageRoutes.ts';

export const workspaceContentNavigationEvent = 'nola:workspace-content-navigation';
export const workspaceNavigationEvent = 'nola:workspace-navigation';
export function workspaceDestination(href: string, current: string): URL | null {
    const base = new URL(current);
    const target = new URL(href, base);
    if (target.origin !== base.origin || target.username || target.password || target.pathname === '/login'
        || base.pathname === '/login' || !pageLoader(target.pathname)) return null;
    // Preserve normal fragment navigation, including Markdown links within a page.
    if (target.pathname === base.pathname && target.search === base.search && target.hash) return null;
    return target;
}
export function workspaceClick(event: MouseEvent, anchor: HTMLAnchorElement): boolean {
    return !event.defaultPrevented && event.button === 0 && !event.metaKey && !event.ctrlKey && !event.shiftKey && !event.altKey
        && !anchor.hasAttribute('download') && (!anchor.target || anchor.target === '_self')
        && !anchor.relList.contains('external');
}
export function navigateWorkspace(href: string): void {
    const event = new CustomEvent(workspaceNavigationEvent, { detail: href, cancelable: true });
    if (window.dispatchEvent(event)) window.location.assign(href);
}

/** The page in front of the user. On a wide window most pages are a tab inside the chat. */
export const shownPage = writable('');
export function noteShownPage(): void {
    const url = new URL(window.location.href), content = url.pathname === '/chat' && url.searchParams.get('content');
    shownPage.set(content || url.pathname + url.search);
}

/** Resolve old mobile Settings links before creating a browser history entry. */
export function mobileSettingsDestination(target: URL, width: number): URL {
    if (width > 760 || target.pathname !== '/settings') return target;
    const section = target.searchParams.get('section') || target.hash.slice(1);
    if (section !== 'providers' && section !== 'connections') return target;
    target.pathname = section === 'providers' ? '/models' : '/connections';
    target.searchParams.delete('section');
    if (section === 'providers') target.searchParams.set('tab', 'api');
    if (target.hash === '#' + section) target.hash = '';
    return target;
}

/** Resolve the current layout before mounting a page, avoiding a chat flash on phones. */
export function initialWorkspaceLocation(href: string, width: number): URL {
    const location = new URL(href);
    if (!Number.isFinite(width) || width < 0) return location;
    if (location.pathname === '/' || location.pathname === '/ui' || location.pathname === '/ui/') {
        location.pathname = '/chat';
    } else if (location.pathname === '/today' || location.pathname === '/dashboard' || location.pathname === '/results') {
        location.pathname = '/chat';
        location.search = '';
        location.hash = '';
    } else if (!pageLoader(location.pathname)) {
        // An old or mistyped address leads to the chats, not to a page that can never load.
        location.pathname = '/chat';
    }
    if (width <= 760 && location.pathname === '/chat') {
        const content = location.searchParams.get('content');
        const management = content ? managementContentPath(content, location.origin) : null;
        if (management) return mobileSettingsDestination(new URL(management.path, location.origin), width);
        if (!location.search) location.pathname = '/conversations';
    } else if (width > 760 && managementContentPath(location.href, location.origin)) {
        const content = location.pathname + location.search + location.hash;
        location.pathname = '/chat'; location.search = ''; location.hash = '';
        location.searchParams.set('content', content);
    }
    return mobileSettingsDestination(location, width);
}
