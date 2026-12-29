import type { IconName } from './workspaceDestinations';

export interface PaletteCommand {
    id: string;
    section: string;
    label: string;
    icon: IconName;
    detail?: string;
    shortcut?: string;
    /** More words that find this command, such as its path. */
    keywords?: string;
    run: () => void;
}

const isApple = typeof navigator !== 'undefined' && /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);

/** The keys as this computer names them: ⌘K, or Ctrl+K. */
export function shortcutLabel(key: string): string {
    return isApple ? `⌘${key}` : `Ctrl+${key}`;
}

/** Command on an Apple keyboard, Control on others, and no other modifier. */
export function isShortcut(event: KeyboardEvent, key: string): boolean {
    return !event.repeat && !event.isComposing && !event.shiftKey && !event.altKey
        && (isApple ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey)
        && event.key.toLowerCase() === key.toLowerCase();
}

/** Every typed word must occur, in any order. */
export function matchesCommand(command: PaletteCommand, query: string, language: string): boolean {
    const text = `${command.label} ${command.section} ${command.keywords ?? ''}`.toLocaleLowerCase(language);
    return query.toLocaleLowerCase(language).split(/\s+/).every(word => text.includes(word));
}
