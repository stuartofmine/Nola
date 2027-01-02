import type { ComponentProps } from 'svelte';
import type PrototypeIcon from '../components/PrototypeIcon.svelte';
import { conceptIcons } from './conceptIcons';

export type IconName = ComponentProps<typeof PrototypeIcon>['name'];
export interface WorkspaceDestination { path: string; icon: IconName; labelKey: string; subtitleKey?: string; aliases?: readonly string[] }

/** The main work areas, in the order of the sidebar and the command palette. */
export const workspaceDestinations: readonly WorkspaceDestination[] = [
    { path: '/bots', icon: conceptIcons.bots, labelKey: 'botEditor.title', subtitleKey: 'botEditor.summary' },
    { path: '/models', icon: conceptIcons.models, labelKey: 'shell.nav.models', subtitleKey: 'models.subtitle' },
    { path: '/capabilities', icon: conceptIcons.capabilities, labelKey: 'shell.quickNav.expertsSkills', subtitleKey: 'capability.subtitle', aliases: ['/experts'] },
    { path: '/automations', icon: conceptIcons.automations, labelKey: 'shell.nav.automation', subtitleKey: 'automation.subtitle', aliases: ['/scheduled-actions'] },
    { path: '/data-sources', icon: conceptIcons.memory, labelKey: 'shell.quickNav.memoryData', subtitleKey: 'data_sources.header.subtitle' },
];
/** Kept apart at the bottom of the sidebar. */
export const utilityDestinations = {
    activity: { path: '/activity', icon: conceptIcons.activity, labelKey: 'shell.mobileActivity' },
    connections: { path: '/connections', icon: conceptIcons.computers, labelKey: 'settings.connections.tabTitle', aliases: ['/device-collaboration'] },
    settings: { path: '/settings', icon: conceptIcons.settings, labelKey: 'shell.settings' },
} as const satisfies Record<string, WorkspaceDestination>;

export function isAtDestination({ path, aliases }: WorkspaceDestination, pathname: string): boolean {
    return pathname === path || pathname.startsWith(path + '/') || !!aliases?.includes(pathname);
}

/** The work area an address belongs to. Addresses may carry a query or be relative. */
export function destinationAt(address: string): WorkspaceDestination | undefined {
    const pathname = address.split(/[?#]/, 1)[0];
    return [...workspaceDestinations, ...Object.values(utilityDestinations)].find(item => isAtDestination(item, pathname));
}
