import { tick } from 'svelte';
import { alongLine } from './direction';

/** Arrow keys, Home and End choose a tab, along the same path as a pointer click. */
export function navigateTabs(event: KeyboardEvent) {
    if (event.altKey || event.metaKey || event.ctrlKey || event.isComposing || event.defaultPrevented) return;
    const tab = (event.target as HTMLElement).closest<HTMLButtonElement>('[role="tab"]');
    const list = tab?.closest('[role="tablist"]');
    if (!tab || !list) return;
    const tabs = Array.from(list.querySelectorAll<HTMLButtonElement>('[role="tab"]:enabled'));
    const upright = list.getAttribute('aria-orientation') === 'vertical';
    const step = alongLine(event.key) || (upright ? Number(event.key === 'ArrowDown') - Number(event.key === 'ArrowUp') : 0);
    const next = event.key === 'Home' ? 0 : event.key === 'End' ? tabs.length - 1
        : step ? (tabs.indexOf(tab) + step + tabs.length) % tabs.length : undefined;
    if (next === undefined) return;
    event.preventDefault();
    tabs[next].focus({ preventScroll: true });
    if (tabs[next] !== tab) tabs[next].click();
    revealTab(list, tabs[next]);
}

/** Scroll a row of tabs sideways until the whole tab can be seen, with the edge of the next one. The page around it stays where it is. */
export function revealTab(row: Element, tab: Element) {
    const bounds = row.getBoundingClientRect(), item = tab.getBoundingClientRect();
    const room = Math.max(0, Math.min(36, (bounds.width - item.width) / 2));
    if (item.left < bounds.left + room) row.scrollLeft += item.left - bounds.left - room;
    else if (item.right > bounds.right - room) row.scrollLeft += item.right - bounds.right + room;
}

/** A row of tabs: its keys, and the highlight that moves to the active one.
 * Present the active ARIA tab without duplicating the selection or assuming
 * equal label widths. When the whole page is cached offscreen the observer
 * remeasures it on return, without animating from an invisible position. */
export function slideTabs(node: HTMLElement, selection: string | boolean) {
    let disposed = false;
    let current = selection;

    function measure(animate: boolean) {
        if (disposed) return;
        const active = node.querySelector<HTMLElement>(':scope > button:is([aria-selected="true"], [aria-pressed="true"])');
        if (!active || node.classList.contains('connection-subnav') || !active.offsetWidth) {
            delete node.dataset.indicator;
            return;
        }
        const { offsetLeft, offsetTop, offsetWidth, offsetHeight } = active;
        const position = `translate3d(${offsetLeft}px,${offsetTop}px,0)`;
        const width = offsetWidth + 'px', height = offsetHeight + 'px';
        if (node.dataset.indicator && node.style.getPropertyValue('--tab-offset') === position &&
            node.style.getPropertyValue('--tab-width') === width && node.style.getPropertyValue('--tab-height') === height) return;
        node.dataset.indicator = animate && node.dataset.indicator ? 'moving' : 'ready';
        node.style.setProperty('--tab-offset', position);
        node.style.setProperty('--tab-width', width);
        node.style.setProperty('--tab-height', height);
    }

    node.addEventListener('keydown', navigateTabs);
    const observer = new ResizeObserver(() => measure(false));
    observer.observe(node);
    const watchItems = () => { for (const item of node.children) observer.observe(item); };
    // A reply that is still being written adds tabs to the row one by one.
    const added = new MutationObserver(() => { watchItems(); measure(false); });
    added.observe(node, { childList: true });
    watchItems();
    measure(false);
    return {
        update(next: string | boolean) {
            if (next === current) return;
            current = next;
            void tick().then(() => measure(true));
        },
        destroy() {
            disposed = true;
            node.removeEventListener('keydown', navigateTabs);
            observer.disconnect();
            added.disconnect();
        },
    };
}
