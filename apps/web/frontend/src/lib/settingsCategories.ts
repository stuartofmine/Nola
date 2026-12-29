import { conceptIcons } from './conceptIcons';

export const settingsCategories = ['general', 'providers', 'agent', 'hooks', 'permissions', 'messaging', 'connections', 'diagnostics', 'about'] as const;
export type SettingsCategory = typeof settingsCategories[number];
export const settingsCategoryIcons = {
    general: conceptIcons.settings, providers: conceptIcons.models, agent: conceptIcons.agent, hooks: conceptIcons.hooks,
    permissions: conceptIcons.permissions, messaging: conceptIcons.messaging, connections: conceptIcons.computers,
    diagnostics: conceptIcons.diagnostics, about: conceptIcons.about,
} as const satisfies Record<SettingsCategory, string>;

/** Existing notification, update, and data links open their canonical sections. */
export function resolveSettingsCategory(value: string | null): SettingsCategory | null {
    if (value === 'notifications' || value === 'updates') return 'general';
    if (value === 'security' || value === 'permissions_and_data' || value === 'data') return 'permissions';
    if (value === 'messaging' || value === 'channels') return 'messaging';
    return settingsCategories.find(category => category === value) ?? null;
}
