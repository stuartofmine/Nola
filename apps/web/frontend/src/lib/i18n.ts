import { get, writable } from 'svelte/store';

export type Locale = 'zh-Hans' | 'zh-Hant' | 'en' | 'ja' | 'ko' | 'de' | 'es' | 'fr' | 'ru' | 'pt-BR' | 'ar' | 'it' | 'hi' | 'id';

interface LocaleBundleModule {
    messages: Record<string, string>;
    toolLabels: Record<string, string>;
    toolAliases?: Record<string, string>;
}

const localeLoaders: Record<Locale, () => Promise<LocaleBundleModule>> = {
    'zh-Hans': () => import('virtual:nola-locale/zh-Hans'),
    'zh-Hant': () => import('virtual:nola-locale/zh-Hant'),
    en: () => import('virtual:nola-locale/en'),
    ja: () => import('virtual:nola-locale/ja'),
    ko: () => import('virtual:nola-locale/ko'),
    de: () => import('virtual:nola-locale/de'),
    es: () => import('virtual:nola-locale/es'),
    fr: () => import('virtual:nola-locale/fr'),
    ru: () => import('virtual:nola-locale/ru'),
    'pt-BR': () => import('virtual:nola-locale/pt-BR'),
    ar: () => import('virtual:nola-locale/ar'),
    it: () => import('virtual:nola-locale/it'),
    hi: () => import('virtual:nola-locale/hi'),
    id: () => import('virtual:nola-locale/id'),
};

const messages = new Map<Locale, Record<string, string>>();
const toolLabels = new Map<Locale, Record<string, string>>();
const toolAliases = new Map<string, string>();
const inFlightLoads = new Map<Locale, Promise<void>>();

function loadSingleLocale(language: Locale): Promise<void> {
    if (messages.has(language)) return Promise.resolve();
    const existing = inFlightLoads.get(language);
    if (existing) return existing;

    const promise = localeLoaders[language]()
        .then(mod => {
            messages.set(language, mod.messages);
            toolLabels.set(language, mod.toolLabels);
            if (mod.toolAliases) {
                for (const [alias, canonical] of Object.entries(mod.toolAliases)) {
                    toolAliases.set(alias, canonical);
                }
            }
        })
        .finally(() => {
            if (inFlightLoads.get(language) === promise) {
                inFlightLoads.delete(language);
            }
        });

    inFlightLoads.set(language, promise);
    return promise;
}

/** Ensure `language` and the English fallback catalog are loaded into memory. */
export async function ensureLocaleLoaded(language: Locale): Promise<void> {
    if (language === 'en') {
        await loadSingleLocale('en');
        return;
    }
    await Promise.all([loadSingleLocale('en'), loadSingleLocale(language)]);
}

const namedEfforts = new Set(['none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max', 'ultra']);
export function localizedReasoningEffort(language: Locale, level: string): string {
    const key = level.toLowerCase();
    if (key === 'automatic') return t(language, 'chatSession.automatic');
    return namedEfforts.has(key) ? t(language, 'modelDisplay.effort.' + key) : level;
}

export function localizedToolName(language: Locale, name: string): string {
    const canonical = toolAliases.get(name) ?? name;
    return toolLabels.get(language)?.[canonical] ?? toolLabels.get('en')?.[canonical] ?? name;
}

export const supportedLocales: readonly Locale[] = ['zh-Hans', 'zh-Hant', 'en', 'ja', 'ko', 'de', 'es', 'fr', 'ru', 'pt-BR', 'ar', 'it', 'hi', 'id'];

export function isRtlLocale(language: Locale): boolean {
    return language === 'ar';
}
const preferenceKey = 'nola.web.locale';
const preferenceCookie = 'nola_ui_locale';
export const locale = writable<Locale>('en');
export const localePreference = writable<Locale | 'system'>('system');

export function normalizeLocale(value: string): Locale | undefined {
    const normalized = value.trim().replaceAll('_', '-').toLowerCase();
    if (!normalized) return undefined;
    const subtags = normalized.split('-').filter(Boolean);
    const base = subtags[0];
    if (base === 'zh') {
        if (subtags.some(tag => tag === 'hant' || tag === 'tw' || tag === 'hk' || tag === 'mo')) {
            return 'zh-Hant';
        }
        return 'zh-Hans';
    }
    if (base === 'pt') return 'pt-BR';
    if (base === 'in') return 'id';
    return supportedLocales.find(candidate => candidate === base);
}

export function resolveLocale(preference: string | null, languages: readonly string[]): Locale {
    const explicit = preference && preference !== 'system' ? normalizeLocale(preference) : undefined;
    if (explicit) return explicit;
    for (const language of languages) {
        const match = normalizeLocale(language);
        if (match) return match;
    }
    return 'en';
}

export function t(language: Locale, key: string, params: Record<string, string | number> = {}): string {
    const template = messages.get(language)?.[key] ?? messages.get('en')?.[key] ?? key;
    if (!template.includes('{')) return template;
    // Values remain text. Never recursively interpolate or turn messages into HTML.
    return template.replace(/\{([A-Za-z][A-Za-z0-9_]*)\}/g, (token, name: string) =>
        Object.hasOwn(params, name) ? String(params[name]) : token);
}

/** Why a reply ended early. Core names the reason, and every client shows the same words. */
export function replyEnding(language: Locale, reason = ''): string {
    const key = `replyEnd.${reason}`;
    const words = t(language, key);
    return words === key ? t(language, 'replyEnd.other') : words;
}

function notifyDesktopLocale(language: Locale) {
    if (typeof window === 'undefined') return;
    const desktop = (window as Window & { NolaDesktop?: { setLocale?: (locale: string) => Promise<unknown> } }).NolaDesktop;
    try { void desktop?.setLocale?.(language)?.catch(() => {}); } catch { /* Desktop tray language is best effort. */ }
}

function writeLocaleCookie(preference: Locale | 'system') {
    if (typeof document === 'undefined') return;
    // This non-sensitive preference also reaches still-server-rendered pages.
    // Never copy authentication cookies or arbitrary locale input here.
    const secure = typeof location !== 'undefined' && location.protocol === 'https:' ? '; Secure' : '';
    try {
        document.cookie = `${preferenceCookie}=${preference === 'system' ? '' : preference}; Path=/; SameSite=Lax; Max-Age=${preference === 'system' ? 0 : 31536000}${secure}`;
    } catch { /* Cookies can be disabled without preventing a UI choice. */ }
}

function commitLocale(language: Locale) {
    locale.set(language);
    notifyDesktopLocale(language);
    if (typeof document !== 'undefined') {
        document.documentElement.lang = language;
        document.documentElement.dir = isRtlLocale(language) ? 'rtl' : 'ltr';
    }
}

let localeSwitchGeneration = 0;

function applyLocale(preference: Locale | 'system') {
    const language = resolveLocale(preference, typeof navigator === 'undefined' ? [] : navigator.languages);
    const generation = ++localeSwitchGeneration;
    localePreference.set(preference);
    writeLocaleCookie(preference);
    if (messages.has(language) && messages.has('en')) {
        commitLocale(language);
        return;
    }
    void ensureLocaleLoaded(language)
        .then(() => {
            if (generation === localeSwitchGeneration) {
                commitLocale(language);
            }
        })
        .catch(() => {
            if (generation === localeSwitchGeneration) {
                commitLocale(language);
            }
        });
}

export function localeFromCookie(cookie: string): Locale | undefined {
    const matches = cookie.split(';').map(item => item.trim()).filter(item => item.startsWith(`${preferenceCookie}=`));
    if (matches.length !== 1) return;
    const value = matches[0].slice(preferenceCookie.length + 1);
    return supportedLocales.find(language => language === value);
}

function readStoredPreference(): Locale | 'system' {
    let preference: string | null = null;
    try { preference = localStorage.getItem(preferenceKey); } catch { /* Browser-language fallback. */ }
    if (preference === null && typeof document !== 'undefined') {
        try { preference = localeFromCookie(document.cookie || '') ?? null; } catch { /* Cookies can be disabled too. */ }
    }
    return preference ? normalizeLocale(preference) ?? 'system' : 'system';
}

export function setLocale(preference: Locale | 'system') {
    if (preference !== 'system' && !supportedLocales.includes(preference)) return;
    try { localStorage.setItem(preferenceKey, preference); } catch { /* Privacy modes can disable storage. */ }
    applyLocale(preference);
}

export function initializeLocale() {
    applyLocale(readStoredPreference());
}

/** Load the active locale (+ English fallback) before mounting the UI so first paint has zero key flashes. */
export async function initializeLocaleAsync(): Promise<Locale> {
    const preference = readStoredPreference();
    const language = resolveLocale(preference, typeof navigator === 'undefined' ? [] : navigator.languages);
    await ensureLocaleLoaded(language);
    applyLocale(preference);
    return language;
}

/** Follow browser changes only in system mode; sync explicit choices across tabs. */
export function observeLocaleChanges(target: Window = window): () => void {
    const languageChanged = () => { if (get(localePreference) === 'system') applyLocale('system'); };
    const preferenceChanged = (event: StorageEvent) => {
        if (event.key === preferenceKey || event.key === null) initializeLocale();
    };
    target.addEventListener('languagechange', languageChanged);
    target.addEventListener('storage', preferenceChanged);
    return () => {
        target.removeEventListener('languagechange', languageChanged);
        target.removeEventListener('storage', preferenceChanged);
    };
}
