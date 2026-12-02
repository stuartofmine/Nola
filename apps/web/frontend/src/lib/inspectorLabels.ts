import { t, type Locale } from './i18n.ts';

const ROLE_KEYS: Record<string, string> = {
    user: 'chatInspector.role.user',
    assistant: 'chatInspector.role.assistant',
    system: 'chatInspector.role.system',
    tool: 'chatInspector.role.tool',
};

const KIND_KEYS: Record<string, string> = {
    document: 'chatInspector.kind.document',
    memory: 'chatInspector.kind.memory',
    file: 'chatInspector.kind.file',
    image: 'chatInspector.kind.image',
    attachment: 'chatInspector.kind.attachment',
    output: 'chatInspector.kind.output',
    code: 'chatInspector.kind.code',
    text: 'chatInspector.kind.text',
};

export function localizedRoleLabel(currentLocale: Locale, role: string): string {
    const normalized = role.trim().toLowerCase();
    const key = Object.hasOwn(ROLE_KEYS, normalized) ? ROLE_KEYS[normalized] : undefined;
    return key ? t(currentLocale, key) : role;
}

export function localizedKindLabel(currentLocale: Locale, kind: string): string {
    const normalized = kind.trim().toLowerCase();
    const key = Object.hasOwn(KIND_KEYS, normalized) ? KIND_KEYS[normalized] : undefined;
    return key ? t(currentLocale, key) : kind;
}
