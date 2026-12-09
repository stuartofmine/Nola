export const settingsCategories = ['general', 'providers', 'agent', 'permissions', 'connections', 'diagnostics'] as const;
export type SettingsCategory = typeof settingsCategories[number];

/** Existing notification, update, and data links open their canonical sections. */
export function resolveSettingsCategory(value: string | null): SettingsCategory | null {
    if (value === 'notifications' || value === 'updates') return 'general';
    if (value === 'security' || value === 'permissions_and_data' || value === 'data') return 'permissions';
    return settingsCategories.find(category => category === value) ?? null;
}
