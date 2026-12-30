import { api } from './api';
import { coreComposerCommands, coreComposerLocales, coreComposerCopy } from './coreComposerCatalog';

export type MidRunScope = 'never' | 'alone' | 'always';

export interface CoreSlashCommandSpec {
    name: string;
    aliases?: string[];
    usage: string;
    description: string;
    accepts_argument: boolean;
    allow_mid_run: boolean;
    mid_run_scope?: MidRunScope;
    requires_conversation?: boolean;
    category: string;
    arguments?: string[];
}

export interface SlashCommandItem {
    command: string;
    /** Other names that work when typed. The menu shows only `command`. */
    aliases: readonly string[];
    usage: string;
    description?: string;
    acceptsArgument: boolean;
    allowMidRun: boolean;
    midRunScope: MidRunScope;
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

const answersTo = (item: Pick<SlashCommandItem, 'command' | 'aliases'>, name: string) => item.command === name || item.aliases.includes(name);

export function commandFeedback(locale: string, key: keyof typeof coreComposerCopy): string {
    return coreComposerCopy[key][Math.max(0, coreComposerLocales.indexOf(locale))];
}

export function bundledSlashCommands(locale: string): readonly SlashCommandItem[] {
    const index = Math.max(0, coreComposerLocales.indexOf(locale));
    return coreComposerCommands.map(({descriptions, usage, ...item}) => ({
        ...item, description: descriptions[index], acceptsArgument: usage.length > 0,
        usage: usage.length ? `${item.command} ${usage[index]}` : item.command,
    }));
}

/** The command that a typed name means. */
export function findSlashCommand(name: string, catalog: readonly SlashCommandItem[]): SlashCommandItem | undefined {
    return catalog.find(item => answersTo(item, name));
}

/** The name this client uses for a command, also when an older host still calls it by a former one. */
export function currentCommandName(name: string): string {
    return coreComposerCommands.find(item => answersTo(item, name))?.command ?? name;
}

/** The menu writes these into the composer. The others run as soon as they are chosen. */
export function needsArgument(item: SlashCommandItem): boolean {
    return item.usage.slice(item.command.length).trimStart().startsWith('<');
}

export function splitComposerCommand(text: string): {name: string; argument: string} | null {
    if (!text.startsWith('/') || text.startsWith('//')) return null;
    const firstSpace = text.search(/\s/);
    const name = (firstSpace < 0 ? text : text.slice(0, firstSpace)).toLowerCase();
    if (name.indexOf('/', 1) >= 0) return null;
    return { name, argument: firstSpace < 0 ? '' : text.slice(firstSpace).trim() };
}

/** Whether Core allows this slash command invocation while a reply is currently streaming. */
export function allowsMidRun(item: SlashCommandItem, argument = ''): boolean {
    if (item.midRunScope === 'always') return true;
    if (item.midRunScope === 'alone') {
        const trimmed = argument.trim().toLowerCase();
        return trimmed === '' || trimmed === 'list';
    }
    return false;
}

/** Returns the matched alias (e.g. `"/clear"`) when `query` matched an alias rather than `item.command`. */
export function matchedSlashAlias(item: SlashCommandItem, query: string): string | null {
    const normalized = query.trim().toLowerCase();
    if (!normalized) return null;
    const typed = `/${normalized}`;
    if (item.command.startsWith(typed)) return null;
    return item.aliases.find(alias => alias.startsWith(typed)) ?? null;
}

export function mapCoreSlashCommand(spec: CoreSlashCommandSpec): SlashCommandItem {
    const bundled = coreComposerCommands.find(c => c.command === spec.name);
    const midRunScope: MidRunScope = spec.mid_run_scope
        ?? bundled?.midRunScope
        ?? (spec.allow_mid_run ? 'always' : 'never');
    return {
        command: spec.name,
        aliases: spec.aliases ?? [],
        usage: spec.usage || spec.name,
        description: spec.description,
        acceptsArgument: Boolean(spec.accepts_argument),
        allowMidRun: midRunScope !== 'never',
        midRunScope,
        requiresActiveConversation: spec.requires_conversation ?? activeCommands.has(spec.name),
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
    const typed = `/${normalized}`;
    const rank = (item: SlashCommandItem) => {
        if (answersTo(item, typed)) return 0;
        if (item.command.startsWith(typed)) return 1;
        return item.aliases.some(name => name.startsWith(typed)) ? 2 : 3;
    };
    const named = catalog.filter(item => rank(item) < 3).sort((a, b) => rank(a) - rank(b));
    // What a command does is searched only when no name fits. One letter occurs in nearly every description.
    return named.length ? named : catalog.filter(item =>
        item.command.includes(normalized) || item.description?.toLowerCase().includes(normalized));
}
