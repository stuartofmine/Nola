import type { Component } from 'svelte';

type PageModule = { default: Component<Record<string, never>> };

// Static import targets keep bundling predictable; URL input never becomes a module path.
const pages: Record<string, () => Promise<PageModule>> = {
    '/plugin': () => import('../pages/DesktopPlugin.svelte') as Promise<PageModule>,
    '/plugin-page': () => import('../pages/DesktopPlugin.svelte') as Promise<PageModule>,
    '/models': () => import('../pages/ModelCenter.svelte') as Promise<PageModule>,
    '/model-test': () => import('../pages/ModelTest.svelte') as Promise<PageModule>,
    '/login': () => import('../pages/Login.svelte') as Promise<PageModule>,
    '/capabilities': () => import('../pages/Capabilities.svelte') as Promise<PageModule>,
    '/activity': () => import('../pages/Activity.svelte') as Promise<PageModule>,
    '/data-sources': () => import('../pages/DataSources.svelte') as Promise<PageModule>,
    '/settings': () => import('../pages/Settings.svelte') as Promise<PageModule>,
    '/scheduled-actions': () => import('../pages/Automations.svelte') as Promise<PageModule>,
    '/automations': () => import('../pages/Automations.svelte') as Promise<PageModule>,
    '/workspace-review': () => import('../pages/WorkspaceReview.svelte') as Promise<PageModule>,
    '/device-collaboration': () => import('../pages/ConnectionsWorkspace.svelte') as Promise<PageModule>,
    '/connections': () => import('../pages/ConnectionsWorkspace.svelte') as Promise<PageModule>,
    '/automation-session': () => import('../pages/AutomationSession.svelte') as Promise<PageModule>,
    '/bots': () => import('../pages/Bots.svelte') as Promise<PageModule>,
    '/experts': () => import('../pages/Capabilities.svelte') as Promise<PageModule>,
    '/conversations': () => import('../pages/Conversations.svelte') as Promise<PageModule>,
    '/chat': () => import('../pages/Chat.svelte') as Promise<PageModule>,
};

const resolvedModules = new Map<string, PageModule>();
const inflightLoads = new Map<string, Promise<PageModule>>();

export function getCachedPage(path: string): PageModule | undefined {
    return resolvedModules.get(path);
}

export function pageLoader(path: string): (() => Promise<PageModule>) | undefined {
    if (!Object.hasOwn(pages, path)) return undefined;
    return () => {
        const cached = resolvedModules.get(path);
        if (cached) return Promise.resolve(cached);
        const inflight = inflightLoads.get(path);
        if (inflight) return inflight;
        const promise = pages[path]().then(
            mod => { resolvedModules.set(path, mod); inflightLoads.delete(path); return mod; },
            err => { inflightLoads.delete(path); throw err; },
        );
        inflightLoads.set(path, promise);
        return promise;
    };
}

let prefetched = false;

/** Pre-warm primary desktop sidebar routes during browser idle time without competing with cold /chat startup. */
export function prefetchPrimaryPages(): void {
    if (prefetched || typeof window === 'undefined') return;
    if ((navigator as Navigator & { connection?: { saveData?: boolean } }).connection?.saveData) return;
    prefetched = true;
    const primary = ['/models', '/capabilities', '/automations', '/data-sources', '/settings'];
    const run = () => {
        for (const route of primary) {
            const loader = pageLoader(route);
            if (loader && !resolvedModules.has(route)) void loader().catch(() => {});
        }
    };
    const schedule = () => {
        const ric = (window as Window & { requestIdleCallback?: (cb: () => void, opts?: { timeout: number }) => number }).requestIdleCallback;
        if (typeof ric === 'function') ric(run, { timeout: 3500 });
        else setTimeout(run, 3500);
    };
    if (document.readyState === 'complete') schedule();
    else window.addEventListener('load', schedule, { once: true });
}
