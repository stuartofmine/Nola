import { utilityDestinations } from './workspaceDestinations';

export type ConnectionSection = 'sharing' | 'remoteHost' | 'workerPairing';
export type ConnectionRoute = ConnectionSection | 'asWorker';

export const windowsDesktop = typeof window !== 'undefined' &&
    (window as Window & {NolaDesktop?: {platform?: string}}).NolaDesktop?.platform === 'windows';

export function isConnectionsPage(path: string): boolean {
    const pathname = path.split(/[?#]/, 1)[0];
    const { path: root, aliases } = utilityDestinations.connections;
    return pathname === root || aliases.some(alias => alias === pathname);
}

// An unspecified section lets the workspace choose based on session trust.
export function requestedConnection(params: URLSearchParams): ConnectionRoute | undefined {
    const section = params.get('section');
    const receive = windowsDesktop && params.get('mode') === 'asWorker';
    // Older Windows links put the receiving role under remoteHost.
    if (section === 'remoteHost') return receive ? 'asWorker' : 'remoteHost';
    if (section === 'workerPairing' || params.get('target') === 'worker') {
        return receive ? 'asWorker' : 'workerPairing';
    }
    return section === 'sharing' ? 'sharing' : undefined;
}

export function connectionSection(route: ConnectionRoute): ConnectionSection {
    return route === 'asWorker' ? 'workerPairing' : route;
}

function setDirection(params: URLSearchParams, route: ConnectionRoute) {
    params.set('section', connectionSection(route));
    params.delete('target');
    if (route === 'asWorker') params.set('mode', 'asWorker');
    else params.delete('mode');
}

// Navigation remembers only the direction. In-place switches retain page-local parameters.
export function connectionHref(route?: ConnectionRoute): string {
    const root = utilityDestinations.connections.path;
    if (!route) return root;
    const params = new URLSearchParams();
    setDirection(params, route);
    return root + '?' + params;
}

export function withConnectionRoute(current: URL, route: ConnectionRoute): URL {
    const next = new URL(current);
    setDirection(next.searchParams, route);
    return next;
}

// Mounted tabs accept location changes only on their original pathname.
// Resolve aliases before mounting so later direction changes stay on that path.
export function connectionTabPath(url: URL): string {
    const route = requestedConnection(url.searchParams);
    const target = route ? withConnectionRoute(url, route) : url;
    return connectionHref() + target.search + target.hash;
}
