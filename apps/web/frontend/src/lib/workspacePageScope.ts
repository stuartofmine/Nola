// Renderer-only ownership of mounted editors, DOM associations and native dialogs.
// No product data, execution state, or authorization is stored here.
export type WorkspacePageScope = ReturnType<typeof createWorkspacePageScope>;
export function createWorkspacePageScope(owner: string) {
    const prefix = `workspace-${encodeURIComponent(owner)}-`;
    let active = false, destroyed = false;
    const lifetime = new AbortController();
    let root: HTMLElement | undefined;
    let dialogOrder = 0;
    const dialogs = new Set<{sync: () => void; destroy: () => void; order: () => number}>();
    const id = (value: string) => value.startsWith(prefix) ? value : prefix + value;
    const references = [
        'for', 'form', 'list', 'headers', 'popovertarget', 'aria-labelledby', 'aria-describedby',
        'aria-controls', 'aria-owns', 'aria-activedescendant', 'aria-details', 'aria-errormessage',
    ];
    const attributes = ['id', 'href', ...references];
    const selector = ['[id]', 'a[href^="#"]', ...references.map(key => '[' + key + ']')].join(',');
    function associate(element: Element) {
        if (element.id && !element.id.startsWith(prefix)) {
            element.setAttribute('data-workspace-id', element.id);
            element.id = id(element.id);
        }
        for (const attribute of references) {
            const value = element.getAttribute(attribute);
            if (!value?.trim()) continue;
            const scoped = value.trim().split(/\s+/).map(id).join(' ');
            if (scoped !== value) element.setAttribute(attribute, scoped);
        }
        const href = element.getAttribute('href');
        if (href?.startsWith('#') && href.length > 1) {
            let fragment = href.slice(1);
            try { fragment = decodeURIComponent(fragment); } catch { /* Invalid URI stays literal. */ }
            if (!fragment.startsWith(prefix)) element.setAttribute('href', '#' + encodeURIComponent(id(fragment)));
        }
    }
    function associateSubtree(node: Element) {
        if (node.matches(selector)) associate(node);
        for (const element of node.querySelectorAll(selector)) associate(element);
    }
    function dom(node: HTMLElement) {
        associateSubtree(node);
        const observer = new MutationObserver(records => {
            // A mounted page already owns dialogs in its subtree. Keep the dialog
            // observer for portals, where a dialog can be mounted outside that page.
            if (node !== root && root?.contains(node)) return;
            const additions = new Set<Element>();
            const changes = new Set<Element>();
            for (const record of records) {
                if (record.type === 'attributes') {
                    if (record.target instanceof Element) changes.add(record.target);
                } else {
                    for (const child of record.addedNodes) if (child instanceof Element) additions.add(child);
                }
            }
            // Text streaming and removals don't create ID references. Inspect only
            // inserted branches and the individual elements whose attributes changed.
            for (const child of additions) {
                if (!node.contains(child)) continue;
                let parent = child.parentElement;
                while (parent && parent !== node && !additions.has(parent)) parent = parent.parentElement;
                if (parent === node) associateSubtree(child);
            }
            for (const element of changes) {
                if (!additions.has(element) && node.contains(element)) associate(element);
            }
        });
        observer.observe(node, { subtree: true, childList: true, attributes: true, attributeFilter: attributes });
        return {destroy() { observer.disconnect(); }};
    }
    function mount(node: HTMLElement) {
        root = node;
        const associations = dom(node);
        return {destroy() { associations.destroy(); if (root === node) root = undefined; }};
    }
    function dialog(node: HTMLDialogElement) {
        const associations = dom(node);
        const show = node.showModal.bind(node), close = node.close.bind(node);
        let requested = node.open, suppressedCloses = 0, alive = true;
        let order = node.open ? ++dialogOrder : 0;
        let lastFocus: HTMLElement | undefined;
        function suppressClose(event: Event) {
            if (suppressedCloses) { suppressedCloses--; event.stopImmediatePropagation(); }
            else requested = false;
        }
        node.addEventListener('close', suppressClose, true);
        function sync() {
            if (!alive) return;
            node.inert = !active;
            if (!active && node.open) {
                if (document.activeElement instanceof HTMLElement && node.contains(document.activeElement)) lastFocus = document.activeElement;
                requested = true;
                suppressedCloses++;
                close();
            } else if (active && requested && !node.open && node.isConnected) {
                show();
                if (lastFocus?.isConnected && node.contains(lastFocus)) lastFocus.focus({preventScroll: true});
            }
        }
        node.showModal = () => { if (!alive || destroyed) return; if (!requested) order = ++dialogOrder; requested = true; if (active && !node.open) show(); };
        node.close = value => { requested = false; if (node.open) close(value); };
        const entry = {sync, order: () => order, destroy() {
            if (!alive) return;
            alive = false; requested = false;
            if (node.open) { suppressedCloses++; close(); }
            node.removeEventListener('close', suppressClose, true);
            node.showModal = show; node.close = close;
            associations.destroy(); dialogs.delete(entry);
        }};
        dialogs.add(entry); sync();
        return {destroy: entry.destroy};
    }
    return {
        id, mount, dialog,
        signal: lifetime.signal,
        element: (value: string) => active ? document.getElementById(id(value)) : null,
        query: <T extends Element>(selector: string) => active ? root?.querySelector<T>(selector) ?? null : null,
        setActive(value: boolean) {
            active = value && !destroyed;
            if (root) root.inert = !active;
            // Deactivation closes top-layer dialogs synchronously. Activation
            // waits for the enclosing hidden panel's DOM update.
            if (!active) for (const entry of dialogs) entry.sync();
            else queueMicrotask(() => { if (active && !destroyed) for (const entry of [...dialogs].sort((a, b) => a.order() - b.order())) entry.sync(); });
        },
        destroy() { destroyed = true; active = false; lifetime.abort(); for (const entry of [...dialogs]) entry.destroy(); root = undefined; },
    };
}
