import catalog from '../../../../../shared/localization/tool-summaries.json';
import type { Locale } from './i18n';

const rules = new Map(Object.entries(catalog).map(([tool, entries]) => [
    tool,
    entries.map(({ pattern, labels }) => ({ pattern: new RegExp(pattern), labels })),
] as const));

/** Display only. Match the entire Core summary, never tool output or arguments. */
export function localizedToolSummary(language: Locale, name: string, raw: string): string {
    if (!raw || raw.length > 4096) return raw;
    for (const key of [name, '*']) {
        for (const { pattern, labels } of rules.get(key) ?? []) {
            const match = pattern.exec(raw);
            if (!match || match[0] !== raw) continue;
            return labels[language].replace(/\{([1-9]\d*)\}/g, (_, index: string) => match[Number(index)] ?? '');
        }
    }
    return raw;
}
