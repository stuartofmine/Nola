import { readdirSync, readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import type { Plugin } from 'vite';

const SUPPORTED_LOCALES = ['zh-Hans', 'zh-Hant', 'en', 'ja', 'ko', 'de', 'es', 'fr', 'ru', 'pt-BR', 'ar', 'it', 'hi', 'id'] as const;
type SupportedLocale = (typeof SUPPORTED_LOCALES)[number];

const VIRTUAL_PREFIX = 'virtual:nola-locale/';
const RESOLVED_PREFIX = '\0virtual:nola-locale/';

// Preserve the exact merge precedence previously defined in i18n.ts.
const ORDERED_LOCALE_FILES = [
    'chatInspector.ts',
    'agentRooms.ts',
    'modelConnections.ts',
    'sourceAccounts.ts',
    'chatKnowledge.ts',
    'memoryCenter.ts',
    'customTools.ts',
    'shell.ts',
    'models.ts',
    'credentials.ts',
    'remoteModels.ts',
    'activity.ts',
    'capabilities.ts',
    'modelValidation.ts',
    'dataSources.ts',
    'settings.ts',
    'messagingSettings.ts',
    'agentAccessSettings.ts',
    'automations.ts',
    'chatConversations.ts',
    'chatPermissions.ts',
    'modelDisplay.ts',
    'chatPage.ts',
    'chatSessionSettings.ts',
    'chatResources.ts',
    'chatOverview.ts',
    'chatTextAttachments.ts',
    'chatActivity.ts',
    'chatDataSources.ts',
    'chatBrowser.ts',
    'modelTest.ts',
    'localModelCenter.ts',
    'executionScope.ts',
    'securityPolicy.ts',
    'verifyRuntime.ts',
    'commandPalette.ts',
] as const;

interface ToolNamesPayload {
    aliases: Record<string, string>;
    labels: Record<string, Record<string, string>>;
}

interface CompiledLocaleBundle {
    messages: Record<string, string>;
    toolLabels: Record<string, string>;
    toolAliases?: Record<string, string>;
}

const currentDir = dirname(fileURLToPath(import.meta.url));
const localesDir = resolve(currentDir, 'locales');
const toolNamesPath = resolve(currentDir, '../../../../../shared/localization/tool-names.json');
const relayCatalogPath = resolve(dirname(toolNamesPath), 'relay-pairing.json');
const sharedCatalogPaths = [
    resolve(dirname(toolNamesPath), 'bot-editor.json'),
    resolve(dirname(toolNamesPath), 'worker-pairing.json'),
    resolve(dirname(toolNamesPath), 'permissions.json'),
    resolve(dirname(toolNamesPath), 'reply-endings.json'),
    resolve(dirname(toolNamesPath), 'model-choice.json'),
    resolve(dirname(toolNamesPath), 'answering.json'),
    resolve(dirname(toolNamesPath), 'notices.json'),
    resolve(dirname(toolNamesPath), 'skills.json'),
    resolve(dirname(toolNamesPath), 'run-status.json'),
    relayCatalogPath,
];

function isSupportedLocale(value: string): value is SupportedLocale {
    return (SUPPORTED_LOCALES as readonly string[]).includes(value);
}

function listLocaleFiles(): string[] {
    const existing = new Set(
        readdirSync(localesDir).filter(name => name.endsWith('.ts') && !name.endsWith('.d.ts')),
    );
    const ordered: string[] = [];
    for (const file of ORDERED_LOCALE_FILES) {
        if (existing.has(file)) {
            ordered.push(file);
            existing.delete(file);
        }
    }
    for (const extra of [...existing].sort()) {
        ordered.push(extra);
    }
    return ordered.map(file => resolve(localesDir, file));
}

// Expose the ordered inputs to the source audit before Object.assign can hide
// duplicate keys or fill gaps across otherwise incomplete catalogs.
export async function loadLocaleCatalogs(cacheBust = 0): Promise<Record<string, unknown>[]> {
    const catalogs: Record<string, unknown>[] = sharedCatalogPaths.map(path => {
        const source: Record<string, Record<string, string>> = JSON.parse(readFileSync(path, 'utf8'));
        if (path !== relayCatalogPath) return source;
        // Keep the public settings.* keys while sharing the actual copy with Apple.
        return Object.fromEntries(Object.entries(source).map(([locale, messages]) => [
            locale, Object.fromEntries(Object.entries(messages).map(([key, message]) => ['settings.' + key, message])),
        ]));
    });
    for (const filePath of listLocaleFiles()) {
        const url = pathToFileURL(filePath).href + (cacheBust ? `?v=${cacheBust}` : '');
        const mod = (await import(url)) as Record<string, unknown>;
        for (const exported of Object.values(mod)) {
            if (!exported || typeof exported !== 'object' || Array.isArray(exported)) continue;
            const catalog = exported as Record<string, unknown>;
            // languageNames maps locales to strings, not message dictionaries.
            if (SUPPORTED_LOCALES.some(locale => typeof catalog[locale] === 'object' && catalog[locale] !== null)) {
                catalogs.push(catalog);
            }
        }
    }
    return catalogs;
}

async function compileAllLocaleBundles(cacheBust = 0): Promise<Map<SupportedLocale, CompiledLocaleBundle>> {
    const mergedByLocale = new Map<SupportedLocale, Record<string, string>>();
    for (const locale of SUPPORTED_LOCALES) {
        mergedByLocale.set(locale, {});
    }
    for (const catalog of await loadLocaleCatalogs(cacheBust)) {
        for (const locale of SUPPORTED_LOCALES) {
            const entries = catalog[locale];
            if (entries && typeof entries === 'object' && !Array.isArray(entries)) {
                Object.assign(mergedByLocale.get(locale)!, entries as Record<string, string>);
            }
        }
    }

    const toolNames = JSON.parse(readFileSync(toolNamesPath, 'utf8')) as ToolNamesPayload;
    const bundles = new Map<SupportedLocale, CompiledLocaleBundle>();
    for (const locale of SUPPORTED_LOCALES) {
        const messages = mergedByLocale.get(locale)!;
        const connectionLabel = (key: string) => {
            const label = messages['settings.connections.' + key];
            if (!label) throw new Error('Missing pairing label ' + locale + ' ' + key);
            return label;
        };
        const path = messages['verifyRuntime.pairingPath']
            .replace('{0}', 'Nola')
            .replace('{1}', connectionLabel('tabTitle'))
            .replace('{2}', connectionLabel('nav.workerPairing'));
        for (const guide of ['verifyRuntime.pairGuideMac', 'verifyRuntime.pairGuideWindows', 'verifyRuntime.workerIntro']) {
            const role = guide === 'verifyRuntime.workerIntro' ? 'worker.roleHostTitle' : 'worker.roleWorkerTitle';
            messages[guide] = messages[guide].replace('{0}', path.replace('{3}', connectionLabel(role)));
        }
        const toolLabels: Record<string, string> = {};
        for (const [toolId, labelsByLang] of Object.entries(toolNames.labels)) {
            const label = labelsByLang[locale];
            if (typeof label === 'string') {
                toolLabels[toolId] = label;
            }
        }
        bundles.set(locale, {
            messages,
            toolLabels,
            ...(locale === 'en' ? { toolAliases: toolNames.aliases } : {}),
        });
    }
    return bundles;
}

/**
 * Splits the 35 multi-language catalog files + tool-names.json into 9 per-locale
 * virtual modules (`virtual:nola-locale/<lang>`) so Vite emits separate lazy chunks
 * and cold boot only downloads the active locale (+ English fallback).
 */
export function localeBundlesPlugin(): Plugin {
    let version = 0;
    let cachedBundles: Promise<Map<SupportedLocale, CompiledLocaleBundle>> | null = null;

    const getBundles = () => {
        if (!cachedBundles) {
            cachedBundles = compileAllLocaleBundles(version);
        }
        return cachedBundles;
    };

    return {
        name: 'nola-locale-bundles',
        resolveId(id) {
            if (id.startsWith(VIRTUAL_PREFIX)) {
                const locale = id.slice(VIRTUAL_PREFIX.length);
                if (isSupportedLocale(locale)) {
                    return RESOLVED_PREFIX + locale;
                }
            }
            return null;
        },
        async load(id) {
            if (!id.startsWith(RESOLVED_PREFIX)) return null;
            const locale = id.slice(RESOLVED_PREFIX.length);
            if (!isSupportedLocale(locale)) return null;

            for (const filePath of listLocaleFiles()) {
                this.addWatchFile(filePath);
            }
            this.addWatchFile(toolNamesPath);
            for (const path of sharedCatalogPaths) this.addWatchFile(path);

            const bundles = await getBundles();
            const bundle = bundles.get(locale);
            if (!bundle) return null;

            return [
                `export const messages = ${JSON.stringify(bundle.messages)};`,
                `export const toolLabels = ${JSON.stringify(bundle.toolLabels)};`,
                ...(bundle.toolAliases
                    ? [`export const toolAliases = ${JSON.stringify(bundle.toolAliases)};`]
                    : []),
            ].join('\n');
        },
        handleHotUpdate(ctx) {
            const normalized = resolve(ctx.file);
            if (normalized === toolNamesPath || sharedCatalogPaths.includes(normalized) || normalized.startsWith(localesDir)) {
                version++;
                cachedBundles = null;
                const invalidated = [];
                for (const locale of SUPPORTED_LOCALES) {
                    const mod = ctx.server.moduleGraph.getModuleById(RESOLVED_PREFIX + locale);
                    if (mod) {
                        ctx.server.moduleGraph.invalidateModule(mod);
                        invalidated.push(mod);
                    }
                }
                if (invalidated.length > 0) {
                    return invalidated;
                }
            }
            return undefined;
        },
    };
}
