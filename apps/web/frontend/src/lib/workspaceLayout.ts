import { writable } from 'svelte/store';

export const layoutDefaults = {sidebar: 260, inspector: 360};
export type PanelWidths = typeof layoutDefaults;
export const workspaceWidths = writable<PanelWidths>({...layoutDefaults});
export const layoutStorageKey = 'nola.workspace.panel-widths.v1';
const limits = {sidebar: [220, 360], inspector: [320, 480]} as const;
export function panelWidth(panel: keyof PanelWidths, value: unknown): number {
    return typeof value === 'number' && Number.isFinite(value)
        ? Math.round(Math.max(limits[panel][0], Math.min(limits[panel][1], value))) : layoutDefaults[panel];
}
export function loadWorkspaceWidths(storage: Pick<Storage, 'getItem'>): void {
    try {
        const value = JSON.parse(storage.getItem(layoutStorageKey) ?? '{}');
        workspaceWidths.set({sidebar: panelWidth('sidebar', value?.sidebar), inspector: panelWidth('inspector', value?.inspector)});
    } catch { workspaceWidths.set({...layoutDefaults}); }
}
let persistTimer: ReturnType<typeof setTimeout> | null = null;
let latestWidths: PanelWidths = {...layoutDefaults};

function schedulePersistWidths(next: PanelWidths): void {
    latestWidths = next;
    if (persistTimer !== null) clearTimeout(persistTimer);
    persistTimer = setTimeout(() => {
        persistTimer = null;
        try {
            localStorage.setItem(layoutStorageKey, JSON.stringify(latestWidths));
        } catch {
            /* Layout still works when storage is unavailable. */
        }
    }, 180);
}

export function setWorkspaceWidth(panel: keyof PanelWidths, width: number): void {
    const clamped = panelWidth(panel, width);
    workspaceWidths.update(current => {
        if (current[panel] === clamped) return current;
        const next = {...current, [panel]: clamped};
        schedulePersistWidths(next);
        return next;
    });
}
/** Clamp the rendered layout, not the saved preference, when a window narrows. */
export function visiblePanelWidths(viewport: number, saved: PanelWidths, chat: boolean) {
    const inspectorVisible = chat && viewport > 1250;
    const sidebarMax = Math.max(220, Math.min(360, viewport - 420 - 56 - (inspectorVisible ? 332 : 0)));
    const sidebar = Math.min(panelWidth('sidebar', saved.sidebar), sidebarMax);
    const inspectorMax = Math.max(320, Math.min(viewport <= 1000 ? 380 : 480, viewport - sidebar - 420 - 56));
    return {sidebar, inspector: Math.min(panelWidth('inspector', saved.inspector), inspectorMax), sidebarMax, inspectorMax};
}

/** Widths at or below this render the Inspector as an overlay drawer instead of squeezing the chat column. */
export const inspectorOverlayMaxWidth = 1080;
export function inspectorUsesOverlay(viewport: number): boolean {
    return viewport <= inspectorOverlayMaxWidth;
}
/** Next focus target for a Tab key press inside a modal container; null lets the browser proceed. */
export function trapFocusTarget<T>(focusables: T[], active: T | null, shift: boolean): T | null {
    if (focusables.length === 0) return null;
    const first = focusables[0], last = focusables[focusables.length - 1];
    const index = active === null ? -1 : focusables.indexOf(active);
    if (index < 0) return shift ? last : first;
    if (shift && active === first) return last;
    if (!shift && active === last) return first;
    return null;
}

const FOCUSABLE = 'a[href],button,input,select,textarea,summary,iframe,[contenteditable="true"],[tabindex]';

/** Keep Tab inside a modal surface that is not a native `<dialog>`. */
export function trapTab(event: KeyboardEvent, surface: HTMLElement): void {
    const items = Array.from(surface.querySelectorAll<HTMLElement>(FOCUSABLE)).filter(el =>
        el.tabIndex >= 0 && !el.matches(':disabled') && !el.closest('[inert]') && el.getClientRects().length > 0,
    );
    const active = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const target = trapFocusTarget(items, active && surface.contains(active) ? active : null, event.shiftKey);
    if (target) { event.preventDefault(); target.focus(); }
}
