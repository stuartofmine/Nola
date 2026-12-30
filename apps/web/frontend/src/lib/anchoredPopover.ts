import { isRtl } from './direction';

/** Coalesce viewport movement and avoid layout work when scrolling inside the popup. */
export function trackPopoverPosition(place: () => void, contents?: HTMLElement) {
    let rafId = 0;
    function schedulePlace(event: Event) {
        if (contents && event.target instanceof Node && contents.contains(event.target)) return;
        if (rafId) return;
        rafId = requestAnimationFrame(() => {
            rafId = 0;
            place();
        });
    }

    const viewport = window.visualViewport;
    window.addEventListener('resize', schedulePlace, { passive: true });
    viewport?.addEventListener('resize', schedulePlace, { passive: true });
    viewport?.addEventListener('scroll', schedulePlace, { passive: true });
    document.addEventListener('scroll', schedulePlace, { capture: true, passive: true });
    return () => {
        if (rafId) cancelAnimationFrame(rafId);
        window.removeEventListener('resize', schedulePlace);
        viewport?.removeEventListener('resize', schedulePlace);
        viewport?.removeEventListener('scroll', schedulePlace);
        document.removeEventListener('scroll', schedulePlace, true);
    };
}

/** Keep a details-owned action popup in the viewport and above content paint layers without 1-frame position jumps. */
export function anchoredPopover(node: HTMLElement, size: number | { width?: number; height?: number } = {}) {
    const { width: preferredWidth = 320, height: tallest = 280 } = typeof size === 'number' ? { width: size } : size;
    const owner = node.closest('details');
    const anchor = owner?.querySelector('summary');
    if (!owner || !anchor) return {};
    let stopTracking: (() => void) | undefined;

    function place() {
        if (!node.matches(':popover-open')) return;
        const rect = anchor!.getBoundingClientRect();
        const viewport = window.visualViewport;
        const left = viewport?.offsetLeft ?? 0;
        const top = viewport?.offsetTop ?? 0;
        const right = left + (viewport?.width ?? window.innerWidth);
        const bottom = top + (viewport?.height ?? window.innerHeight);
        if (!anchor!.getClientRects().length || rect.bottom <= top || rect.top >= bottom || rect.right <= left || rect.left >= right) {
            owner!.open = false; node.hidePopover(); return;
        }
        // Measure after wrapping labels at the actual popup width. Leave room
        // for the fixed navigation bar when the anchor sits above it.
        const nav = document.querySelector('.mobile-primary-navigation')?.getBoundingClientRect();
        const edge = nav?.height && nav.top >= rect.bottom ? Math.min(nav.top, bottom) : bottom;
        const below = Math.max(0, edge - rect.bottom - 16);
        const above = Math.max(0, rect.top - top - 16);
        node.style.width = `${Math.min(preferredWidth, right - left - 24)}px`;
        const needed = Math.min(tallest, node.scrollHeight + node.offsetHeight - node.clientHeight);
        const upward = below < needed && above > below;
        node.dataset.placement = upward ? 'top' : 'bottom';
        node.style.maxHeight = `${Math.max(44, Math.min(tallest, upward ? above : below))}px`;
        // The menu ends where its button ends.
        const x = Math.min(isRtl() ? rect.left : rect.right - node.offsetWidth, right - node.offsetWidth - 12);
        const y = upward ? rect.top - node.offsetHeight - 6 : rect.bottom + 6;
        node.style.left = `${Math.max(left + 12, x)}px`;
        node.style.top = `${Math.max(top + 12, Math.min(y, bottom - node.offsetHeight - 12))}px`;
    }

    function sync() {
        if (owner!.open) {
            stopTracking ??= trackPopoverPosition(place, node);
            if (!node.matches(':popover-open')) {
                node.style.visibility = 'hidden';
                node.showPopover();
                place();
                node.style.visibility = '';
            } else {
                place();
            }
        } else {
            stopTracking?.();
            stopTracking = undefined;
            if (node.matches(':popover-open')) {
                node.hidePopover();
            }
        }
    }

    owner.addEventListener('toggle', sync);
    sync();
    return { destroy() {
        stopTracking?.();
        owner.removeEventListener('toggle', sync);
        if (node.matches(':popover-open')) node.hidePopover();
    } };
}
