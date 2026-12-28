import { tick } from 'svelte';

/** Roving focus and selection share the same path as a pointer click. */
export function navigateTabs(event: KeyboardEvent) {
    if (event.altKey || event.metaKey || event.ctrlKey || event.isComposing) return;
    const button = event.currentTarget as HTMLButtonElement;
    const tabs = Array.from(button.parentElement?.querySelectorAll<HTMLButtonElement>(':scope > button[role="tab"]:enabled') ?? []);
    const index = tabs.indexOf(button);
    if (index < 0) return;
    let next: number;
    switch (event.key) {
        case 'Home': next = 0; break;
        case 'End': next = tabs.length - 1; break;
        case 'ArrowRight': next = (index + 1) % tabs.length; break;
        case 'ArrowLeft': next = (index + tabs.length - 1) % tabs.length; break;
        default: return;
    }
    event.preventDefault();
    tabs[next].focus();
    tabs[next].click();
}

/** Present the active ARIA tab without duplicating the selection or assuming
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

    const observer = new ResizeObserver(() => measure(false));
    observer.observe(node);
    for (const item of node.children) observer.observe(item);
    measure(false);
    return {
        update(next: string | boolean) {
            if (next === current) return;
            current = next;
            void tick().then(() => measure(true));
        },
        destroy() {
            disposed = true;
            observer.disconnect();
        },
    };
}
