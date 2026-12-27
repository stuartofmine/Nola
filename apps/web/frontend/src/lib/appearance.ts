import { derived, get, writable } from 'svelte/store';
import { applyFontScale, readWebPreferences } from './webPreferences';

export type Appearance = 'system' | 'light' | 'dark';
export type ReadingFont = 'system' | 'serif' | 'mono';
const key = 'nola.appearance';
const readingFontKey = 'nola.reading_font';
const uiFontKey = 'nola.ui_font';
const systemDark = writable(typeof matchMedia === 'function' && matchMedia('(prefers-color-scheme: dark)').matches);
export const appearance = writable<Appearance>('system');
export const readingFont = writable<ReadingFont>('system');
export const uiFont = writable<ReadingFont>('system');
export const darkAppearance = derived([appearance, systemDark], ([value, dark]) => value === 'dark' || value === 'system' && dark);

// Hover and press styles fade their colors independently. When the palette
// flips those fades can briefly put light text on a light surface. Settle
// just the palette properties before paint, preserving motion and focus.
function settlePalette() {
    if (typeof CSSTransition === 'undefined' || !document.getAnimations) return;
    for (const animation of document.getAnimations()) {
        if (!(animation instanceof CSSTransition) || animation.playState !== 'running') continue;
        const property = animation.transitionProperty;
        if (property.endsWith('color') || property.endsWith('shadow') || property === 'fill' || property === 'stroke') {
            animation.finish();
        }
    }
}

export function initializeAppearance() {
    if (typeof document === 'undefined' || typeof matchMedia !== 'function') return () => {};
    try {
        const saved = localStorage.getItem(key);
        if (saved === 'system' || saved === 'light' || saved === 'dark') appearance.set(saved);
        const savedFont = localStorage.getItem(readingFontKey);
        if (savedFont === 'system' || savedFont === 'serif' || savedFont === 'mono') readingFont.set(savedFont);
        const savedUiFont = localStorage.getItem(uiFontKey);
        if (savedUiFont === 'system' || savedUiFont === 'serif' || savedUiFont === 'mono') uiFont.set(savedUiFont);
    } catch { /* Browser storage is optional. */ }
    applyFontScale(readWebPreferences().fontScale);
    const media = matchMedia('(prefers-color-scheme: dark)');
    const changed = () => {
        systemDark.set(media.matches);
        if (get(appearance) === 'system') settlePalette();
    };
    systemDark.set(media.matches);
    media.addEventListener('change', changed);
    const unsubscribe = appearance.subscribe(value => {
        const root = document.documentElement;
        const previous = root.dataset.appearance ?? 'system';
        if (value === 'system') delete root.dataset.appearance;
        else root.dataset.appearance = value;
        if (value !== previous) settlePalette();
        try { localStorage.setItem(key, value); } catch { /* Keep the current page preference. */ }
        const desktop = (window as Window & { NolaDesktop?: { setTheme?: (theme: Appearance) => Promise<unknown> } }).NolaDesktop;
        void desktop?.setTheme?.(value)?.catch(() => {});
    });
    const unsubscribeFont = readingFont.subscribe(value => {
        if (value === 'system') delete document.documentElement.dataset.readingFont;
        else document.documentElement.dataset.readingFont = value;
        try { localStorage.setItem(readingFontKey, value); } catch { /* Keep the current page preference. */ }
    });
    const unsubscribeUiFont = uiFont.subscribe(value => {
        if (value === 'system') delete document.documentElement.dataset.uiFont;
        else document.documentElement.dataset.uiFont = value;
        try { localStorage.setItem(uiFontKey, value); } catch { /* Keep the current page preference. */ }
    });
    return () => { unsubscribe(); unsubscribeFont(); unsubscribeUiFont(); media.removeEventListener('change', changed); };
}
export function toggleAppearance() { appearance.set(get(darkAppearance) ? 'light' : 'dark'); }
