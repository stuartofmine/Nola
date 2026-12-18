<script lang="ts">
    import { setContext, onMount, onDestroy, tick, untrack } from 'svelte';
    import { createWorkspacePageScope } from '../lib/workspacePageScope';
    import { getCachedPage, pageLoader } from '../lib/pageRoutes';
    import { workspacePageLocationContext, type WorkspacePageLocation } from '../lib/workspacePageLocation';
    import { locale, t } from '../lib/i18n';
    let {path, ownerKey, viewport, active, onlocation}: {path: string; ownerKey: string; viewport: {top: number}; active: boolean; onlocation: (path: string) => void} = $props();
    let scroller: HTMLDivElement;
    const reading = untrack(() => viewport);
    const scope = createWorkspacePageScope(untrack(() => ownerKey));
    $effect(() => scope.setActive(active));
    let alive = true;
    let loaded = $state(false);
    onMount(() => { void Promise.resolve(page).then(async () => { await tick(); if (alive) loaded = true; }, () => {}); });
    $effect.pre(() => {
        if (loaded && active && scroller) scroller.scrollTop = reading.top;
    });
    onDestroy(() => { alive = false; scope.destroy(); });
    const initial = new URL(untrack(() => path), typeof window === 'undefined' ? 'http://nola.invalid/' : window.location.origin);
    // Keep one mounted editor per tab. Section/query changes update only its
    // own location, not the top-level route or the conversation's owner.
    const load = pageLoader(initial.pathname);
    const cachedInitial = getCachedPage(initial.pathname);
    let resolvedModule = $state(cachedInitial);
    const initialPromise = cachedInitial ? Promise.resolve(cachedInitial) : load?.();
    let page = $state(initialPromise);
    if (!cachedInitial && initialPromise) {
        void initialPromise.then(mod => { if (alive) resolvedModule = mod; }, () => {});
    }
    function retryLoad() {
        loaded = false;
        resolvedModule = undefined;
        const next = load?.();
        page = next;
        void Promise.resolve(next).then(async mod => { await tick(); if (alive && page === next) { resolvedModule = mod; loaded = true; } }, () => {});
    }
    setContext<WorkspacePageLocation>(workspacePageLocationContext, {
        key: untrack(() => ownerKey),
        scope,
        read: () => new URL(path, typeof window === 'undefined' ? 'http://nola.invalid/' : window.location.origin),
        active: () => active,
        replace: url => {
            if (!alive || url.origin !== initial.origin || url.pathname !== initial.pathname) return;
            onlocation(url.pathname + url.search + url.hash);
        },
    });
</script>
<div class="page-tab" class:is-active={active} use:scope.mount bind:this={scroller} inert={!active} onscroll={() => { if (active && loaded) reading.top = scroller.scrollTop; }}>
    {#if resolvedModule}
        <resolvedModule.default />
    {:else}
        {#await page}<p role="status">{t($locale, 'shell.pageLoading')}</p>
        {:then module}{#if module}<module.default />{:else}<p role="alert">{t($locale, 'shell.pageLoadFailed')}</p>{/if}
        {:catch}
            <div class="content" role="alert">
                <p>{t($locale, 'shell.pageLoadFailed')}</p>
                <button type="button" onclick={retryLoad}>{t($locale, 'shell.retry')}</button>
            </div>
        {/await}
    {/if}
</div>
<style>
    .page-tab { min-width: 0; width: 100%; flex: 1 1 auto; align-self: stretch; height: 100%; overflow: auto; }
    .page-tab.is-active { animation: pageTabArrive 140ms ease-out; }
    @keyframes pageTabArrive {
        from { opacity: 0.78; }
        to { opacity: 1; }
    }
    .page-tab {
        --section-space: 16px;
        --text-title: 1.25rem;
        --text-section: .9375rem;
        --text-body: .875rem;
        scrollbar-gutter: stable;
    }
    .page-tab :global(.page-header) { padding-block: 16px 12px; gap: 10px; }
    .page-tab :global(.page-header .muted) { font-size: 13px; line-height: 1.5; margin: 3px 0 0; }
    .page-tab :global(.page-header + .content) { padding-top: 6px; }
    .page-tab :global(.content) { min-width: 0; }
    .page-tab :global(.tabs[role=tablist]) { gap: 2px; padding: 3px; }
    .page-tab :global(.tabs[role=tablist] > button) { padding-inline: 13px; font-size: 13px; }
    @media (pointer: fine) {
        .page-tab :global(.tabs[role=tablist] > button),
        .page-tab :global(.data-tabs > button) { min-height: 30px; padding-block: 4px; }
    }
    .page-tab :global(.management-content) {
        padding-block: 20px 36px;
        gap: 18px;
    }
    .page-tab :global(.management-content .card) {
        border-radius: 15px;
        border-color: var(--group-edge);
    }
    @media (min-width: 761px) and (pointer: fine) {
        .page-tab :global(.management-content button:not([role=tab])),
        .page-tab :global(.management-content .button) {
            --control-hit-size: 32px;
        }
    }
</style>
