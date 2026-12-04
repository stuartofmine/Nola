export interface SlashCommandItem {
    command: '/compact' | '/clear';
    descriptionKey: string;
    requiresActiveConversation: boolean;
}

export const SLASH_COMMANDS: readonly SlashCommandItem[] = [
    {
        command: '/compact',
        descriptionKey: 'chatPage.slashCompactDesc',
        requiresActiveConversation: true,
    },
    {
        command: '/clear',
        descriptionKey: 'chatPage.slashClearDesc',
        requiresActiveConversation: false,
    },
];

/**
 * Returns the lowercase query after `/` when the composer is actively entering a slash command,
 * or null when the slash command menu should remain closed.
 */
export function detectSlashCommandQuery(draft: string, cursorPos: number = draft.length): string | null {
    if (!draft.startsWith('/')) return null;
    if (/\s/.test(draft)) return null;
    if (cursorPos < 1 || cursorPos > draft.length) return null;
    return draft.slice(1, cursorPos).toLowerCase();
}

export function filterSlashCommands(query: string): readonly SlashCommandItem[] {
    const normalized = query.trim().toLowerCase();
    if (!normalized) return SLASH_COMMANDS;
    return SLASH_COMMANDS.filter(item => item.command.slice(1).includes(normalized));
}
