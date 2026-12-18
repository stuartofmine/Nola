import { api } from './api';

export interface CoreSlashCommandSpec {
    name: string;
    usage: string;
    description: string;
    accepts_argument: boolean;
    allow_mid_run: boolean;
    category: string;
    arguments?: string[];
}

export interface SlashCommandItem {
    command: string;
    usage: string;
    description?: string;
    descriptionKey?: string;
    acceptsArgument: boolean;
    allowMidRun: boolean;
    requiresActiveConversation: boolean;
    category?: string;
}

export interface SlashCommandExecuteResult {
    ok: boolean;
    command: string;
    kind: 'message' | 'action' | 'prompt' | 'error';
    title?: string;
    output?: string;
    action?: string;
    argument?: string;
    prompt?: string;
    state_changed?: boolean;
}

export const SLASH_COMMANDS: readonly SlashCommandItem[] = [
    {
        command: '/help',
        usage: '/help',
        description: 'Show all slash commands',
        acceptsArgument: false,
        allowMidRun: true,
        requiresActiveConversation: false,
        category: 'session',
    },
    {
        command: '/status',
        usage: '/status',
        description: 'Show session, model, permission, and usage overview',
        acceptsArgument: false,
        allowMidRun: true,
        requiresActiveConversation: false,
        category: 'session',
    },
    {
        command: '/compact',
        usage: '/compact',
        descriptionKey: 'chatPage.slashCompactDesc',
        acceptsArgument: false,
        allowMidRun: false,
        requiresActiveConversation: true,
        category: 'session',
    },
    {
        command: '/clear',
        usage: '/clear',
        descriptionKey: 'chatPage.slashClearDesc',
        acceptsArgument: false,
        allowMidRun: true,
        requiresActiveConversation: false,
        category: 'session',
    },
];

const ACTIVE_CONVERSATION_COMMANDS = new Set([
    '/compact',
    '/thinking',
    '/allow',
    '/history',
    '/checkpoints',
]);

export function mapCoreSlashCommand(spec: CoreSlashCommandSpec): SlashCommandItem {
    return {
        command: spec.name,
        usage: spec.usage || spec.name,
        description: spec.description,
        acceptsArgument: Boolean(spec.accepts_argument),
        allowMidRun: Boolean(spec.allow_mid_run),
        requiresActiveConversation: ACTIVE_CONVERSATION_COMMANDS.has(spec.name),
        category: spec.category,
    };
}

export async function fetchCoreSlashCommands(
    locale: string,
    running = false,
): Promise<readonly SlashCommandItem[]> {
    const qs = new URLSearchParams();
    if (locale) qs.set('locale', locale);
    if (running) qs.set('running', '1');
    const data = await api<{ ok?: boolean; commands?: CoreSlashCommandSpec[] }>(
        `/api/chat/slash-commands?${qs.toString()}`,
    );
    if (!Array.isArray(data?.commands) || data.commands.length === 0) {
        return SLASH_COMMANDS;
    }
    return data.commands.map(mapCoreSlashCommand);
}

export async function executeCoreSlashCommand(params: {
    conversationId?: string | null;
    input: string;
    locale?: string;
}): Promise<SlashCommandExecuteResult> {
    return api<SlashCommandExecuteResult>('/api/chat/slash-commands/execute', {
        method: 'POST',
        body: JSON.stringify({
            conversation_id: params.conversationId || undefined,
            input: params.input,
            locale: params.locale || undefined,
        }),
    });
}

/**
 * Returns the lowercase query after `/` when the composer is actively entering a slash command,
 * or null when the slash command menu should remain closed.
 */
export function detectSlashCommandQuery(draft: string, cursorPos: number = draft.length): string | null {
    if (!draft.startsWith('/') || draft.startsWith('//')) return null;
    if (/\s/.test(draft)) return null;
    if (cursorPos < 1 || cursorPos > draft.length) return null;
    return draft.slice(1, cursorPos).toLowerCase();
}

export function filterSlashCommands(
    query: string,
    catalog: readonly SlashCommandItem[] = SLASH_COMMANDS,
): readonly SlashCommandItem[] {
    const normalized = query.trim().toLowerCase();
    if (!normalized) return catalog;
    return catalog.filter(item =>
        item.command.slice(1).toLowerCase().includes(normalized) ||
        (item.description?.toLowerCase().includes(normalized) ?? false),
    );
}
