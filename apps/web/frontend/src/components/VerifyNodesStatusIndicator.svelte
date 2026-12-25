<script lang="ts">
    import { tick } from 'svelte';
    import { verifyNodes, refreshVerifyNodes, watchVerifyNodes, verifyOsName } from '../lib/verifyNodes';
    import { locale, t } from '../lib/i18n';
    import { workspaceNavigationEvent } from '../lib/workspaceNavigation';

    let {
        conversationId = null,
    }: {
        conversationId?: string | null;
    } = $props();

    const host = $derived($verifyNodes.host);
    const nodes = $derived($verifyNodes.nodes);
    const unavailable = $derived($verifyNodes.unavailable);
    const status = $derived(unavailable
        ? t($locale, 'verifyRuntime.unavailable')
        : host ? t($locale, 'verifyRuntime.onlineCount', {count: host.online_nodes, total: host.total_nodes})
            : t($locale, 'remote.loading'));
    const label = $derived(t($locale, 'verifyRuntime.title') + ' · ' + status);
    let open = $state(false);
    let rootEl = $state<HTMLDivElement>();
    let button = $state<HTMLButtonElement>();
    let sheetEl = $state<HTMLDivElement>();

    function portalOnMobile(node: HTMLElement) {
        if (typeof window === 'undefined' || window.innerWidth > 760) return;
        document.body.appendChild(node);
        return {
            destroy() {
                node.remove();
            },
        };
    }

    function openVerifyWorkbench() {
        open = false;
        const target = conversationId
            ? `/workspace-review?conversation=${encodeURIComponent(conversationId)}&verify=1`
            : '/workspace-review?verify=1';
        window.dispatchEvent(new CustomEvent(workspaceNavigationEvent, { detail: target, cancelable: true }));
    }

    function handleWindowClick(event: MouseEvent) {
        if (!open) return;
        const target = event.target as Node;
        if (rootEl?.contains(target) || sheetEl?.contains(target)) return;
        open = false;
    }

    function handleKeydown(event: KeyboardEvent) {
        if (event.key === 'Escape' && open) {
            open = false;
            button?.focus({ preventScroll: true });
        }
    }

    $effect(() => {
        if (!open) return;
        const release = watchVerifyNodes();
        window.addEventListener('click', handleWindowClick);
        window.addEventListener('keydown', handleKeydown);
        void tick().then(() => { if (open) sheetEl?.querySelector('button')?.focus({ preventScroll: true }); });
        return () => {
            release();
            window.removeEventListener('click', handleWindowClick);
            window.removeEventListener('keydown', handleKeydown);
        };
    });
</script>

{#snippet osGlyph(os: string, size: number)}
    {#if os.toLowerCase() === 'windows'}
        <svg width={size} height={size} viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
            <rect x="1.5" y="1.5" width="5.7" height="5.7" rx="1"/>
            <rect x="8.8" y="1.5" width="5.7" height="5.7" rx="1"/>
            <rect x="1.5" y="8.8" width="5.7" height="5.7" rx="1"/>
            <rect x="8.8" y="8.8" width="5.7" height="5.7" rx="1"/>
        </svg>
    {:else if os.toLowerCase() === 'linux'}
        <svg width={size} height={size} viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <rect x="1.75" y="2.5" width="12.5" height="11" rx="2"/>
            <path d="M4.75 6.25 7.25 8.25 4.75 10.25M8.5 10.25h2.75"/>
        </svg>
    {:else}
        <svg width={size} height={size} viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <rect x="2.25" y="2.75" width="11.5" height="8.25" rx="1.5"/>
            <path d="M1.25 13h13.5"/>
        </svg>
    {/if}
{/snippet}

<div class="nodes-indicator-root" bind:this={rootEl}>
    <button
        type="button"
        class="nodes-trigger"
        bind:this={button}
        class:is-invoked={host?.invoked}
        aria-expanded={open}
        aria-haspopup="dialog"
        aria-label={label}
        title={label}
        onclick={(e) => { e.stopPropagation(); open = !open; }}
    >
        <span class="host-badge" class:invoked={host?.invoked} aria-hidden="true">
            <svg width="17" height="17" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.55">
                <rect x="6.5" y="2" width="7" height="5.5" rx="1.5" />
                <path d="M10 7.5v3M4.5 13v-2.5h11V13" stroke-linejoin="round" />
                <rect x="1.5" y="13" width="6" height="5" rx="1.4" />
                <rect x="12.5" y="13" width="6" height="5" rx="1.4" />
            </svg>
        </span>
        {#if unavailable}
            <span class="badge-count badge-warning" aria-hidden="true">!</span>
        {:else if host && host.total_nodes > 0}
            <span class="badge-count" aria-hidden="true">{host.online_nodes}/{host.total_nodes}</span>
        {/if}
    </button>

    {#if open}
        <div
            class="nodes-sheet-backdrop"
            use:portalOnMobile
            role="presentation"
            onclick={() => (open = false)}
            onkeydown={(e) => { if (e.key === 'Escape') open = false; }}
        ></div>
        <div
            class="nodes-popover"
            bind:this={sheetEl}
            use:portalOnMobile
            role="dialog"
            aria-label={t($locale, 'verifyRuntime.title')}
        >
            <div class="sheet-grabber" aria-hidden="true"></div>
            <div class="pop-header">
                <strong>{t($locale, 'verifyRuntime.title')}</strong>
                <button type="button" class="pop-link" onclick={openVerifyWorkbench}>
                    {t($locale, 'verifyRuntime.openVerifyPanel')}
                </button>
            </div>

            {#if unavailable}
                <div class="pop-row">
                    <span class="pop-sub" role="status">{status}</span>
                    <button type="button" class="pop-link" onclick={() => void refreshVerifyNodes()}>
                        {t($locale, 'verifyRuntime.refresh')}
                    </button>
                </div>
            {:else if !host}
                <p class="pop-empty" role="status">{status}</p>
            {:else}
            <div class="pop-row pop-host-row" class:row-invoked={host.invoked}>
                <div class="pop-row-left">
                    <span class="pop-os-icon" class:icon-invoked={host.invoked}>
                        {@render osGlyph(host.os, 15)}
                    </span>
                    <div class="pop-row-text">
                        <span class="pop-name">{t($locale, 'verifyRuntime.currentHost')}</span>
                        <span class="pop-sub">{verifyOsName(host.os)}</span>
                    </div>
                </div>
                <span class="pop-state-badge" class:badge-invoked={host.invoked} class:badge-online={!host.invoked}>
                    {#if host.invoked}
                        <span class="pulse-ring"></span>
                        {t($locale, 'verifyRuntime.hostInvoked')} · {host.active_runs}
                    {:else}
                        <span class="solid-dot"></span>
                        {t($locale, 'verifyRuntime.hostIdle')}
                    {/if}
                </span>
            </div>

            <!-- Other Nodes -->
            <div class="pop-section-title">{status}</div>
            {#if nodes.length === 0}
                <p class="pop-empty">{t($locale, 'verifyRuntime.noNodes')}</p>
            {:else}
                <ul class="pop-node-list">
                    {#each nodes as node (node.node_id)}
                        <li class="pop-row" class:row-invoked={node.invoked} class:row-offline={!node.online}>
                            <div class="pop-row-left">
                                <span class="pop-os-icon os-{node.os.toLowerCase()}" class:icon-invoked={node.invoked}>
                                    {@render osGlyph(node.os, 15)}
                                </span>
                                <div class="pop-row-text">
                                    <span class="pop-name">{node.node_id}</span>
                                    <span class="pop-sub">
                                        {verifyOsName(node.os)} · {node.capabilities.join(', ')} · {t($locale, 'verifyRuntime.slots', { busy: node.busy_slots, max: node.max_slots })}
                                    </span>
                                    {#if node.active_jobs.length > 0 && node.active_jobs[0].command}
                                        <code class="pop-active-cmd">{node.active_jobs[0].command}</code>
                                    {/if}
                                </div>
                            </div>
                            <span
                                class="pop-state-badge"
                                class:badge-invoked={node.invoked}
                                class:badge-online={node.online && !node.invoked}
                                class:badge-offline={!node.online}
                            >
                                {#if node.invoked}
                                    <span class="pulse-ring"></span>
                                    {t($locale, 'verifyRuntime.nodeInvoked')}
                                {:else if node.online}
                                    <span class="solid-dot"></span>
                                    {t($locale, 'verifyRuntime.online')}
                                {:else}
                                    <span class="hollow-dot"></span>
                                    {t($locale, 'verifyRuntime.offline')}
                                {/if}
                            </span>
                        </li>
                    {/each}
                </ul>
            {/if}
            {/if}
        </div>
    {/if}
</div>

<style>
    .nodes-indicator-root {
        position: relative;
        display: inline-flex;
        align-items: center;
        flex: none;
    }

    .nodes-sheet-backdrop {
        display: none;
    }
    .sheet-grabber {
        display: none;
    }

    .nodes-trigger {
        display: inline-flex;
        align-items: center;
        gap: 6px;
        height: 30px;
        padding: 0 9px;
        border-radius: 999px;
        border: 1px solid var(--glass-rim);
        background: color-mix(in srgb, var(--glass-bg) 78%, transparent);
        backdrop-filter: blur(20px) saturate(180%);
        -webkit-backdrop-filter: blur(20px) saturate(180%);
        box-shadow: var(--glass-pill-shadow), var(--glass-inset-highlight);
        color: var(--content);
        cursor: pointer;
        -webkit-tap-highlight-color: transparent;
        transition: transform 0.14s ease, border-color 0.15s ease, background 0.15s ease, box-shadow 0.15s ease;
    }
    .nodes-trigger:active {
        transform: scale(0.96);
    }
    .nodes-trigger:hover {
        background: var(--glass-bg);
        border-color: var(--outline, var(--glass-rim));
    }
    .nodes-trigger.is-invoked {
        border-color: rgba(245, 158, 11, 0.45);
        background: color-mix(in srgb, var(--glass-bg) 74%, rgba(245, 158, 11, 0.18));
        box-shadow: 0 0 0 1px rgba(245, 158, 11, 0.16), 0 4px 14px -4px rgba(245, 158, 11, 0.25), var(--glass-inset-highlight);
    }

    .host-badge {
        position: relative;
        display: inline-flex;
        align-items: center;
        justify-content: center;
        width: 20px;
        height: 20px;
        color: var(--content);
    }
    .host-badge.invoked { color: #d97706; }
    .badge-count {
        font-size: 12px;
        font-weight: 600;
        font-variant-numeric: tabular-nums;
    }
    .badge-warning { color: var(--danger, #b45309); }
    .nodes-trigger:focus-visible, .pop-link:focus-visible {
        outline: 2px solid var(--accent);
        outline-offset: 2px;
    }

    .nodes-popover {
        position: absolute;
        top: calc(100% + 8px);
        right: 0;
        z-index: 900;
        width: min(360px, 88vw);
        max-height: min(70dvh, 520px);
        overflow-y: auto;
        overscroll-behavior: contain;
        padding: 12px;
        border-radius: 16px;
        border: 1px solid var(--glass-rim);
        background: rgba(255, 255, 255, 0.84);
        backdrop-filter: blur(32px) saturate(190%);
        -webkit-backdrop-filter: blur(32px) saturate(190%);
        color: var(--content);
        box-shadow: var(--shadow-float);
        display: flex;
        flex-direction: column;
        gap: 10px;
    }

    .pop-header {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 8px;
        font-size: 12.5px;
    }
    .pop-link {
        border: 0;
        background: transparent;
        color: #2563eb;
        font-size: 12px;
        font-weight: 500;
        cursor: pointer;
        padding: 2px 4px;
    }

    .pop-section-title {
        font-size: 11px;
        font-weight: 600;
        color: var(--muted);
        text-transform: uppercase;
        letter-spacing: 0.03em;
    }

    .pop-node-list {
        list-style: none;
        margin: 0;
        padding: 0;
        display: flex;
        flex-direction: column;
        gap: 6px;
    }

    .pop-row {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 10px;
        padding: 8px 10px;
        border-radius: 11px;
        border: 1px solid var(--glass-rim);
        background: rgba(255, 255, 255, 0.58);
        box-shadow: var(--glass-inset-highlight);
    }
    .pop-row.row-invoked {
        border-color: rgba(245, 158, 11, 0.42);
        background: rgba(254, 243, 199, 0.58);
    }
    .pop-row.row-offline { opacity: 0.6; }

    .pop-row-left { display: flex; align-items: center; gap: 9px; min-width: 0; }
    .pop-os-icon {
        display: inline-flex;
        align-items: center;
        justify-content: center;
        width: 28px;
        height: 28px;
        border-radius: 8px;
        background: var(--surface);
        border: 1px solid var(--hairline);
        color: var(--content);
        flex: none;
    }
    .pop-os-icon.icon-invoked { color: #d97706; border-color: rgba(245, 158, 11, 0.45); }

    .pop-row-text { display: flex; flex-direction: column; gap: 2px; min-width: 0; }
    .pop-name { font-size: 12.5px; font-weight: 600; color: var(--content); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .pop-sub { overflow-wrap: anywhere; font-size: 11px; color: var(--muted); }
    .pop-active-cmd {
        font-family: var(--font-code, monospace);
        font-size: 10.5px;
        color: var(--content);
        opacity: 0.85;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        max-width: 170px;
    }

    .pop-state-badge {
        display: inline-flex;
        align-items: center;
        gap: 5px;
        padding: 2px 8px;
        border-radius: 999px;
        font-size: 11px;
        font-weight: 600;
        white-space: nowrap;
        flex: none;
    }
    .badge-invoked { background: rgba(245, 158, 11, 0.16); color: #b45309; }
    .badge-online { background: rgba(16, 185, 129, 0.14); color: #047857; }
    .badge-offline { background: rgba(100, 116, 139, 0.14); color: var(--muted); }

    .solid-dot { width: 6px; height: 6px; border-radius: 50%; background: #10b981; }
    .hollow-dot { width: 6px; height: 6px; border-radius: 50%; border: 1.5px solid var(--muted); }
    .pulse-ring {
        width: 6px;
        height: 6px;
        border-radius: 50%;
        background: #f59e0b;
        animation: nola-node-pulse 1.2s ease-in-out infinite;
    }

    .pop-empty { margin: 0; font-size: 12px; color: var(--muted); }

    @keyframes nola-node-pulse {
        0%, 100% { opacity: 1; transform: scale(1); }
        50% { opacity: 0.45; transform: scale(1.22); }
    }

    @keyframes nola-sheet-rise {
        from { opacity: 0; transform: translateY(18px); }
        to { opacity: 1; transform: translateY(0); }
    }

    @media (max-width: 760px) {
        .nodes-trigger {
            height: 34px;
            padding: 0 11px;
            gap: 7px;
        }
        .nodes-sheet-backdrop {
            display: block;
            position: fixed;
            inset: 0;
            z-index: 980;
            background: rgba(15, 23, 42, 0.26);
        }
        .nodes-popover {
            position: fixed;
            top: auto;
            left: 10px;
            right: 10px;
            bottom: max(10px, env(safe-area-inset-bottom, 0px));
            z-index: 990;
            width: auto;
            max-height: 78dvh;
            overflow-y: auto;
            padding: 10px 16px 18px;
            border-radius: 26px;
            border: 1px solid var(--glass-rim);
            background: rgba(255, 255, 255, 0.84);
            backdrop-filter: blur(36px) saturate(195%);
            -webkit-backdrop-filter: blur(36px) saturate(195%);
            box-shadow: 0 20px 52px rgba(0, 0, 0, 0.22), inset 0 1px 0 rgba(255, 255, 255, 0.85);
            gap: 12px;
            animation: nola-sheet-rise 220ms cubic-bezier(0.22, 1, 0.36, 1);
        }
        .sheet-grabber {
            display: block;
            width: 36px;
            height: 4px;
            border-radius: 999px;
            background: var(--hairline);
            margin: 0 auto 2px;
        }
        .pop-header { font-size: 15px; }
        .pop-link { font-size: 13.5px; padding: 6px 4px; }
        .pop-row { padding: 11px 12px; border-radius: 13px; }
        .pop-os-icon { width: 34px; height: 34px; border-radius: 10px; }
        .pop-name { font-size: 14px; }
        .pop-sub { overflow-wrap: anywhere; font-size: 12px; }
        .pop-active-cmd { max-width: 210px; font-size: 11.5px; }
        .pop-state-badge { padding: 4px 10px; font-size: 11.5px; }
    }

    :global(:root[data-appearance='dark']) .nodes-trigger {
        background: rgba(18, 23, 36, 0.78);
        border-color: rgba(148, 179, 255, 0.22);
    }
    :global(:root[data-appearance='dark']) .nodes-popover {
        background: rgba(15, 19, 30, 0.86);
        border-color: rgba(148, 179, 255, 0.22);
        box-shadow: 0 22px 56px rgba(0, 0, 0, 0.62), inset 0 1px 0 rgba(191, 219, 254, 0.16);
    }
    :global(:root[data-appearance='dark']) .pop-row {
        background: rgba(30, 41, 66, 0.42);
        border-color: rgba(148, 179, 255, 0.16);
    }
    :global(:root[data-appearance='dark']) .pop-row.row-invoked {
        background: rgba(245, 158, 11, 0.14);
        border-color: rgba(251, 191, 36, 0.42);
    }
    :global(:root[data-appearance='dark']) .pop-os-icon {
        background: rgba(30, 41, 66, 0.72);
        border-color: rgba(148, 179, 255, 0.22);
        color: #a5b4fc;
    }
    :global(:root[data-appearance='dark']) .pop-os-icon.os-windows { color: #38bdf8; border-color: rgba(56, 189, 248, 0.34); background: rgba(14, 165, 233, 0.14); }
    :global(:root[data-appearance='dark']) .pop-os-icon.os-linux { color: #34d399; border-color: rgba(52, 211, 153, 0.34); background: rgba(16, 185, 129, 0.14); }
    :global(:root[data-appearance='dark']) .pop-os-icon.os-macos { color: #a5b4fc; border-color: rgba(129, 140, 248, 0.34); background: rgba(99, 102, 241, 0.14); }
    :global(:root[data-appearance='dark']) .host-badge.invoked,
    :global(:root[data-appearance='dark']) .pop-os-icon.icon-invoked { color: #fbbf24; border-color: rgba(251, 191, 36, 0.48); background: rgba(245, 158, 11, 0.16); }
    :global(:root[data-appearance='dark']) .pop-link { color: #60a5fa; }
    :global(:root[data-appearance='dark']) .badge-invoked { background: rgba(245, 158, 11, 0.22); color: #fcd34d; }
    :global(:root[data-appearance='dark']) .badge-online { background: rgba(16, 185, 129, 0.2); color: #6ee7b7; }
    :global(:root[data-appearance='dark']) .sheet-grabber { background: rgba(148, 179, 255, 0.32); }

    @media (prefers-color-scheme: dark) {
        :global(:root:not([data-appearance='light'])) .nodes-trigger {
            background: rgba(18, 23, 36, 0.78);
            border-color: rgba(148, 179, 255, 0.22);
        }
        :global(:root:not([data-appearance='light'])) .nodes-popover {
            background: rgba(15, 19, 30, 0.86);
            border-color: rgba(148, 179, 255, 0.22);
            box-shadow: 0 22px 56px rgba(0, 0, 0, 0.62), inset 0 1px 0 rgba(191, 219, 254, 0.16);
        }
        :global(:root:not([data-appearance='light'])) .pop-row {
            background: rgba(30, 41, 66, 0.42);
            border-color: rgba(148, 179, 255, 0.16);
        }
        :global(:root:not([data-appearance='light'])) .pop-row.row-invoked {
            background: rgba(245, 158, 11, 0.14);
            border-color: rgba(251, 191, 36, 0.42);
        }
        :global(:root:not([data-appearance='light'])) .pop-os-icon {
            background: rgba(30, 41, 66, 0.72);
            border-color: rgba(148, 179, 255, 0.22);
            color: #a5b4fc;
        }
        :global(:root:not([data-appearance='light'])) .pop-os-icon.os-windows { color: #38bdf8; border-color: rgba(56, 189, 248, 0.34); background: rgba(14, 165, 233, 0.14); }
        :global(:root:not([data-appearance='light'])) .pop-os-icon.os-linux { color: #34d399; border-color: rgba(52, 211, 153, 0.34); background: rgba(16, 185, 129, 0.14); }
        :global(:root:not([data-appearance='light'])) .pop-os-icon.os-macos { color: #a5b4fc; border-color: rgba(129, 140, 248, 0.34); background: rgba(99, 102, 241, 0.14); }
        :global(:root:not([data-appearance='light'])) .host-badge.invoked,
        :global(:root:not([data-appearance='light'])) .pop-os-icon.icon-invoked { color: #fbbf24; border-color: rgba(251, 191, 36, 0.48); background: rgba(245, 158, 11, 0.16); }
        :global(:root:not([data-appearance='light'])) .pop-link { color: #60a5fa; }
        :global(:root:not([data-appearance='light'])) .badge-invoked { background: rgba(245, 158, 11, 0.22); color: #fcd34d; }
        :global(:root:not([data-appearance='light'])) .badge-online { background: rgba(16, 185, 129, 0.2); color: #6ee7b7; }
        :global(:root:not([data-appearance='light'])) .sheet-grabber { background: rgba(148, 179, 255, 0.32); }
    }
    @media (prefers-reduced-motion: reduce) {
        .nodes-trigger { transition: none; }
        .nodes-popover, .pulse-ring { animation: none; }
    }
</style>
