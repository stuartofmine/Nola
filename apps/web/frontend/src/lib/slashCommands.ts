import { api } from './api';
import { coreComposerCommands, coreComposerLocales, coreComposerCopy } from './coreComposerCatalog';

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

const activeCommands = new Set<string>(coreComposerCommands.filter(item => item.requiresActiveConversation).map(item => item.command));

export function commandFeedback(locale: string, key: keyof typeof coreComposerCopy): string {
    return coreComposerCopy[key][Math.max(0, coreComposerLocales.indexOf(locale))];
}

export function bundledSlashCommands(locale: string): readonly SlashCommandItem[] {
    const index = Math.max(0, coreComposerLocales.indexOf(locale));
    return coreComposerCommands.map(({descriptions, usages, ...item}) => ({
        ...item, description: descriptions[index], usage: usages[index] ?? item.usage,
    }));
}

export function splitComposerCommand(text: string): {name: string; argument: string} | null {
    if (!text.startsWith('/') || text.startsWith('//')) return null;
    const firstSpace = text.search(/\s/);
    const name = (firstSpace < 0 ? text : text.slice(0, firstSpace)).toLowerCase();
    if (name.indexOf('/', 1) >= 0) return null;
    return { name: name === '/commands' ? '/command' : name, argument: firstSpace < 0 ? '' : text.slice(firstSpace).trim() };
}

export function mapCoreSlashCommand(spec: CoreSlashCommandSpec): SlashCommandItem {
    return {
        command: spec.name,
        usage: spec.usage || spec.name,
        description: spec.description,
        acceptsArgument: Boolean(spec.accepts_argument),
        allowMidRun: Boolean(spec.allow_mid_run),
        requiresActiveConversation: activeCommands.has(spec.name),
        category: spec.category,
    };
}

export async function fetchCoreSlashCommands(
    locale: string,
    running = false,
    signal?: AbortSignal,
): Promise<readonly SlashCommandItem[]> {
    const qs = new URLSearchParams();
    if (locale) qs.set('locale', locale);
    if (running) qs.set('running', '1');
    const data = await api<{ ok?: boolean; commands?: CoreSlashCommandSpec[] }>(
        `/api/chat/slash-commands?${qs.toString()}`, { signal },
    );
    if (!Array.isArray(data?.commands) || data.commands.length === 0) {
        return bundledSlashCommands(locale);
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
    catalog: readonly SlashCommandItem[],
): readonly SlashCommandItem[] {
    const normalized = query.trim().toLowerCase();
    if (!normalized) return catalog;
    const key = normalized === 'commands' ? 'command' : normalized;
    const rank = (item: SlashCommandItem) => {
        const command = item.command.slice(1).toLowerCase();
        if (command === key) return 0;
        if (command.startsWith(key)) return 1;
        if (command.includes(key)) return 2;
        return item.description?.toLowerCase().includes(key) ? 3 : 4;
    };
    return catalog.filter(item => rank(item) < 4).sort((a, b) => rank(a) - rank(b));
}
