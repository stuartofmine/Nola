export const settingsCategories = ['general', 'providers', 'agent', 'connections', 'data', 'diagnostics'] as const;
export type SettingsCategory = typeof settingsCategories[number];

/** Existing notification and update links open their sections in General. */
export function resolveSettingsCategory(value: string | null): SettingsCategory | null {
    if (value === 'notifications' || value === 'updates') return 'general';
    return settingsCategories.find(category => category === value) ?? null;
}
