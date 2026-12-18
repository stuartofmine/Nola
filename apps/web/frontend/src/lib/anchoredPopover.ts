/** Keep a details-owned action popup in the viewport and above content paint layers without 1-frame position jumps. */
export function anchoredPopover(node: HTMLElement, preferredWidth = 320) {
    const owner = node.closest('details');
    const anchor = owner?.querySelector('summary');
    if (!owner || !anchor) return {};
    let rafId = 0;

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
        const needed = Math.min(280, node.scrollHeight + node.offsetHeight - node.clientHeight);
        const upward = below < needed && above > below;
        node.dataset.placement = upward ? 'top' : 'bottom';
        node.style.maxHeight = `${Math.max(44, Math.min(280, upward ? above : below))}px`;
        const x = Math.min(rect.right - node.offsetWidth, right - node.offsetWidth - 12);
        const y = upward ? rect.top - node.offsetHeight - 6 : rect.bottom + 6;
        node.style.left = `${Math.max(left + 12, x)}px`;
        node.style.top = `${Math.max(top + 12, Math.min(y, bottom - node.offsetHeight - 12))}px`;
    }

    function schedulePlace() {
        if (rafId) return;
        rafId = requestAnimationFrame(() => {
            rafId = 0;
            place();
        });
    }

    let listenersAttached = false;
    function attachListeners() {
        if (listenersAttached) return;
        listenersAttached = true;
        window.addEventListener('resize', schedulePlace, { passive: true });
        window.visualViewport?.addEventListener('resize', schedulePlace, { passive: true });
        window.visualViewport?.addEventListener('scroll', schedulePlace, { passive: true });
        document.addEventListener('scroll', schedulePlace, { capture: true, passive: true });
    }
    function detachListeners() {
        if (!listenersAttached) return;
        listenersAttached = false;
        if (rafId) { cancelAnimationFrame(rafId); rafId = 0; }
        window.removeEventListener('resize', schedulePlace);
        window.visualViewport?.removeEventListener('resize', schedulePlace);
        window.visualViewport?.removeEventListener('scroll', schedulePlace);
        document.removeEventListener('scroll', schedulePlace, true);
    }

    function sync() {
        if (owner!.open) {
            attachListeners();
            if (!node.matches(':popover-open')) {
                node.style.visibility = 'hidden';
                node.showPopover();
                place();
                node.style.visibility = '';
            } else {
                place();
            }
        } else {
            detachListeners();
            if (node.matches(':popover-open')) {
                node.hidePopover();
            }
        }
    }

    owner.addEventListener('toggle', sync);
    sync();
    return { destroy() {
        detachListeners();
        if (rafId) cancelAnimationFrame(rafId);
        owner.removeEventListener('toggle', sync);
        window.removeEventListener('resize', schedulePlace);
        window.visualViewport?.removeEventListener('resize', schedulePlace);
        window.visualViewport?.removeEventListener('scroll', schedulePlace);
        document.removeEventListener('scroll', schedulePlace, true);
        if (node.matches(':popover-open')) node.hidePopover();
    } };
}
