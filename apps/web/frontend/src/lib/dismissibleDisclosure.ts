/** Native details actions retain normal Tab/Enter semantics and dismiss predictably. */
export function dismissibleDisclosure(node: HTMLDetailsElement) {
    const close = (restore = false) => {
        node.open = false;
        if (restore) node.querySelector('summary')?.focus({preventScroll: true});
    };
    const outside = (event: Event) => {
        if (!node.open || event.composedPath().includes(node)) return;
        // A nested modal owns focus until it closes. Keep its opener available
        // for native focus restoration instead of hiding it behind the modal.
        if ([...document.querySelectorAll('dialog:modal')].some(modal => !modal.contains(node))) return;
        close();
    };
    const keydown = (event: KeyboardEvent) => {
        if (node.open && event.key === 'Escape' && event.composedPath().includes(node)) {
            event.preventDefault();
            event.stopPropagation();
            close(true);
        }
    };
    let globalListening = false;
    const attachGlobal = () => {
        if (globalListening) return;
        globalListening = true;
        document.addEventListener('pointerdown', outside);
        document.addEventListener('focusin', outside);
    };
    const detachGlobal = () => {
        if (!globalListening) return;
        globalListening = false;
        document.removeEventListener('pointerdown', outside);
        document.removeEventListener('focusin', outside);
    };
    const onToggle = () => {
        if (node.open) attachGlobal();
        else detachGlobal();
    };
    if (node.open) attachGlobal();
    node.addEventListener('toggle', onToggle);
    node.addEventListener('keydown', keydown);
    return {destroy() {
        detachGlobal();
        node.removeEventListener('toggle', onToggle);
        node.removeEventListener('keydown', keydown);
    }};
}

/** A chosen action closes its menu, and focus later returns to the button that opened it. */
export function menuOpener(item: HTMLElement): HTMLElement {
    const menu = item.closest('details');
    if (menu) menu.open = false;
    return menu?.querySelector('summary') ?? item;
}
