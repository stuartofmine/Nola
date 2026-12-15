/** Keep a details-owned action popup in the viewport and above content paint layers. */
export function anchoredPopover(node: HTMLElement, preferredWidth = 320) {
    const owner = node.closest('details');
    const anchor = owner?.querySelector('summary');
    if (!owner || !anchor) return {};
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
        node.style.maxHeight = `${Math.max(44, Math.min(280, upward ? above : below))}px`;
        const x = Math.min(rect.right - node.offsetWidth, right - node.offsetWidth - 12);
        const y = upward ? rect.top - node.offsetHeight - 4 : rect.bottom + 4;
        node.style.left = `${Math.max(left + 12, x)}px`;
        node.style.top = `${Math.max(top + 12, Math.min(y, bottom - node.offsetHeight - 12))}px`;
    }
    function sync() {
        if (owner!.open) { if (!node.matches(':popover-open')) node.showPopover(); place(); }
        else if (node.matches(':popover-open')) node.hidePopover();
    }
    owner.addEventListener('toggle', sync);
    window.addEventListener('resize', place);
    window.visualViewport?.addEventListener('resize', place);
    window.visualViewport?.addEventListener('scroll', place);
    document.addEventListener('scroll', place, true);
    sync();
    return { destroy() {
        owner.removeEventListener('toggle', sync);
        window.removeEventListener('resize', place);
        window.visualViewport?.removeEventListener('resize', place);
        window.visualViewport?.removeEventListener('scroll', place);
        document.removeEventListener('scroll', place, true);
        if (node.matches(':popover-open')) node.hidePopover();
    } };
}
