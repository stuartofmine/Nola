// SPDX-License-Identifier: AGPL-3.0-only
import { getContext, setContext } from 'svelte';
import { relayTransportRevision } from './relayTransport';

interface Filters {
    conversationQuery?: string;
    activityQuery?: string;
    activityTab?: 'all' | 'attention' | 'background';
    libraryQuery?: string;
}

// A section may unmount while the other is visible. Keep just its filters in
// memory, never store searches in the URL or reuse them for another host.
const context = Symbol('mobile-workspace');

export function provideMobileWorkspace() {
    let transport = relayTransportRevision();
    let filters: Filters = {};
    setContext(context, () => {
        const current = relayTransportRevision();
        if (current !== transport) { transport = current; filters = {}; }
        return filters;
    });
}

export function mobileWorkspaceFilters(standalone: boolean) {
    if (!standalone || window.innerWidth > 760) return;
    return getContext<(() => Filters) | undefined>(context)?.();
}
