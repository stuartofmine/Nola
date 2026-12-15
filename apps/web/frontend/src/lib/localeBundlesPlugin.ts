import { readdirSync, readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import type { Plugin } from 'vite';

const SUPPORTED_LOCALES = ['zh-Hans', 'zh-Hant', 'en', 'ja', 'ko', 'de', 'es', 'fr', 'ru'] as const;
type SupportedLocale = (typeof SUPPORTED_LOCALES)[number];

const VIRTUAL_PREFIX = 'virtual:nola-locale/';
const RESOLVED_PREFIX = '\0virtual:nola-locale/';

// Preserve the exact merge precedence previously defined in i18n.ts.
const ORDERED_LOCALE_FILES = [
    'expertColors.ts',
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
    'chatPermissionMode.ts',
    'chatDataSources.ts',
    'chatTools.ts',
    'chatBrowser.ts',
    'modelTest.ts',
    'localModelCenter.ts',
    'recovery.ts',
    'executionScope.ts',
    'workspaceWorkflow.ts',
    'securityPolicy.ts',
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

async function compileAllLocaleBundles(cacheBust = 0): Promise<Map<SupportedLocale, CompiledLocaleBundle>> {
    const files = listLocaleFiles();
    const mergedByLocale = new Map<SupportedLocale, Record<string, string>>();
    for (const locale of SUPPORTED_LOCALES) {
        mergedByLocale.set(locale, {});
    }

    for (const filePath of files) {
        const url = pathToFileURL(filePath).href + (cacheBust ? `?v=${cacheBust}` : '');
        const mod = (await import(url)) as Record<string, unknown>;
        for (const exported of Object.values(mod)) {
            if (!exported || typeof exported !== 'object' || Array.isArray(exported)) continue;
            const catalog = exported as Record<string, unknown>;
            for (const locale of SUPPORTED_LOCALES) {
                const entries = catalog[locale];
                if (entries && typeof entries === 'object' && !Array.isArray(entries)) {
                    Object.assign(mergedByLocale.get(locale)!, entries as Record<string, string>);
                }
            }
        }
    }

    const toolNames = JSON.parse(readFileSync(toolNamesPath, 'utf8')) as ToolNamesPayload;
    const bundles = new Map<SupportedLocale, CompiledLocaleBundle>();
    for (const locale of SUPPORTED_LOCALES) {
        const toolLabels: Record<string, string> = {};
        for (const [toolId, labelsByLang] of Object.entries(toolNames.labels)) {
            const label = labelsByLang[locale];
            if (typeof label === 'string') {
                toolLabels[toolId] = label;
            }
        }
        bundles.set(locale, {
            messages: mergedByLocale.get(locale)!,
            toolLabels,
            ...(locale === 'en' ? { toolAliases: toolNames.aliases } : {}),
        });
    }
    return bundles;
}

/**
 * Splits the 39 multi-language catalog files + tool-names.json into 9 per-locale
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
            if (normalized === toolNamesPath || normalized.startsWith(localesDir)) {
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
