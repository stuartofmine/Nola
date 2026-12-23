<script lang="ts">
    import { onDestroy, onMount } from 'svelte';
    import { api } from '../lib/api';
    import { locale, t } from '../lib/i18n';
    import { workspaceNavigationEvent } from '../lib/workspaceNavigation';

    interface ActiveJobSummary {
        job_id: string;
        run_id: string;
        subtask_id: string;
        command?: string | null;
        slot_id?: number | null;
    }

    interface NodeSummary {
        node_id: string;
        os: string;
        capabilities: string[];
        max_slots: number;
        busy_slots: number;
        online: boolean;
        invoked: boolean;
        active_job_count: number;
        active_jobs: ActiveJobSummary[];
    }

    interface HostSummary {
        os: string;
        invoked: boolean;
        active_runs: number;
        active_jobs: number;
        online_nodes: number;
        busy_nodes: number;
        total_nodes: number;
    }

    let {
        conversationId = null,
    }: {
        conversationId?: string | null;
    } = $props();

    let host = $state<HostSummary>({
        os: 'macos',
        invoked: false,
        active_runs: 0,
        active_jobs: 0,
        online_nodes: 0,
        busy_nodes: 0,
        total_nodes: 0,
    });
    let nodes = $state<NodeSummary[]>([]);
    let open = $state(false);
    let rootEl = $state<HTMLDivElement>();
    let sheetEl = $state<HTMLDivElement>();
    let pollTimer: ReturnType<typeof setInterval> | undefined;

    function portalOnMobile(node: HTMLElement) {
        if (typeof window === 'undefined' || window.innerWidth > 760) return;
        document.body.appendChild(node);
        return {
            destroy() {
                node.remove();
            },
        };
    }

    async function loadStatus() {
        try {
            const res = await api<{ ok: boolean; host?: HostSummary; nodes?: NodeSummary[] }>('/api/verify/nodes');
            if (res.host) host = res.host;
            nodes = res.nodes ?? [];
        } catch {
            // Keep last known status silently when offline or unauthenticated.
        }
    }

    function osLabel(os: string): string {
        switch (os.toLowerCase()) {
            case 'macos': return 'macOS';
            case 'windows': return 'Windows';
            case 'linux': return 'Linux';
            default: return os;
        }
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
        if (event.key === 'Escape' && open) open = false;
    }

    onMount(() => {
        void loadStatus();
        pollTimer = setInterval(() => void loadStatus(), 4000);
        window.addEventListener('click', handleWindowClick);
        window.addEventListener('keydown', handleKeydown);
    });

    onDestroy(() => {
        clearInterval(pollTimer);
        window.removeEventListener('click', handleWindowClick);
        window.removeEventListener('keydown', handleKeydown);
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
        class:is-invoked={host.invoked}
        aria-expanded={open}
        aria-haspopup="dialog"
        title={t($locale, 'verifyRuntime.clusterStatus')}
        onclick={(e) => { e.stopPropagation(); open = !open; if (open) void loadStatus(); }}
    >
        <!-- Current Machine Invocation Icon -->
        <span class="host-badge" class:invoked={host.invoked}>
            {@render osGlyph(host.os, 13)}
            {#if host.invoked}
                <span class="invoke-bolt" aria-hidden="true">
                    <svg width="10" height="10" viewBox="0 0 16 16" fill="currentColor">
                        <path d="M9.5 1.2 3.2 9h4.3l-1 5.8L12.8 7H8.5l1-5.8Z"/>
                    </svg>
                </span>
            {:else}
                <span class="status-dot dot-host-idle" aria-hidden="true"></span>
            {/if}
        </span>

        <!-- Other Nodes Icons -->
        {#if nodes.length > 0}
            <span class="pill-divider" aria-hidden="true"></span>
            <span class="peer-icons">
                {#each nodes.slice(0, 4) as node (node.node_id)}
                    <span
                        class="peer-icon-slot"
                        class:online={node.online}
                        class:invoked={node.invoked}
                        class:offline={!node.online}
                        title={`${node.node_id} (${osLabel(node.os)}) · ${node.invoked ? t($locale, 'verifyRuntime.nodeInvoked') : node.online ? t($locale, 'verifyRuntime.online') : t($locale, 'verifyRuntime.offline')}`}
                    >
                        {@render osGlyph(node.os, 13)}
                        {#if node.invoked}
                            <span class="status-dot dot-invoked"></span>
                        {:else if node.online}
                            <span class="status-dot dot-online"></span>
                        {:else}
                            <span class="status-dot dot-offline"></span>
                        {/if}
                    </span>
                {/each}
            </span>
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
            aria-label={t($locale, 'verifyRuntime.clusterStatus')}
        >
            <div class="sheet-grabber" aria-hidden="true"></div>
            <div class="pop-header">
                <strong>{t($locale, 'verifyRuntime.clusterStatus')}</strong>
                <button type="button" class="pop-link" onclick={openVerifyWorkbench}>
                    {t($locale, 'verifyRuntime.openVerifyPanel')}
                </button>
            </div>

            <!-- Current Machine Row -->
            <div class="pop-row pop-host-row" class:row-invoked={host.invoked}>
                <div class="pop-row-left">
                    <span class="pop-os-icon" class:icon-invoked={host.invoked}>
                        {@render osGlyph(host.os, 15)}
                    </span>
                    <div class="pop-row-text">
                        <span class="pop-name">{t($locale, 'verifyRuntime.currentHost')} ({osLabel(host.os)})</span>
                        <span class="pop-sub">
                            {host.invoked
                                ? `${t($locale, 'verifyRuntime.hostInvoked')} · ${host.active_runs || 1}`
                                : t($locale, 'verifyRuntime.hostIdle')}
                        </span>
                    </div>
                </div>
                <span class="pop-state-badge" class:badge-invoked={host.invoked} class:badge-online={!host.invoked}>
                    {#if host.invoked}
                        <span class="pulse-ring"></span>
                        {t($locale, 'verifyRuntime.hostInvoked')}
                    {:else}
                        <span class="solid-dot"></span>
                        {t($locale, 'verifyRuntime.hostIdle')}
                    {/if}
                </span>
            </div>

            <!-- Other Nodes -->
            <div class="pop-section-title">{t($locale, 'verifyRuntime.onlineNodes')} ({host.online_nodes}/{host.total_nodes})</div>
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
                                        {osLabel(node.os)} · {node.capabilities.join(', ')} · {t($locale, 'verifyRuntime.slots', { busy: node.busy_slots, max: node.max_slots })}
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

    .host-badge, .peer-icon-slot {
        position: relative;
        display: inline-flex;
        align-items: center;
        justify-content: center;
        width: 20px;
        height: 20px;
        color: var(--content);
    }
    .host-badge.invoked { color: #d97706; }
    .peer-icon-slot.invoked { color: #2563eb; }
    .peer-icon-slot.offline { opacity: 0.4; }

    .pill-divider {
        width: 1px;
        height: 13px;
        background: var(--hairline);
    }
    .peer-icons {
        display: inline-flex;
        align-items: center;
        gap: 4px;
    }

    .status-dot {
        position: absolute;
        right: -1px;
        bottom: 0;
        width: 6.5px;
        height: 6.5px;
        border-radius: 50%;
        border: 1.5px solid var(--surface);
    }
    .dot-host-idle, .dot-online { background: #10b981; }
    .dot-invoked {
        background: #f59e0b;
        animation: nola-node-pulse 1.4s ease-in-out infinite;
    }
    .dot-offline { background: var(--muted); }

    .invoke-bolt {
        position: absolute;
        right: -3px;
        top: -2px;
        display: inline-flex;
        color: #f59e0b;
        animation: nola-node-pulse 1.2s ease-in-out infinite;
    }

    .nodes-popover {
        position: absolute;
        top: calc(100% + 8px);
        right: 0;
        z-index: 900;
        width: min(340px, 88vw);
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
    .pop-os-icon.icon-online { color: #059669; }

    .pop-row-text { display: flex; flex-direction: column; gap: 2px; min-width: 0; }
    .pop-name { font-size: 12.5px; font-weight: 600; color: var(--content); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .pop-sub { font-size: 11px; color: var(--muted); }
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
        .pop-sub { font-size: 12px; }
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
    :global(:root[data-appearance='dark']) .peer-icon-slot.invoked { color: #38bdf8; }
    :global(:root[data-appearance='dark']) .peer-icon-slot.online { color: #34d399; }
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
        :global(:root:not([data-appearance='light'])) .peer-icon-slot.invoked { color: #38bdf8; }
        :global(:root:not([data-appearance='light'])) .peer-icon-slot.online { color: #34d399; }
        :global(:root:not([data-appearance='light'])) .pop-link { color: #60a5fa; }
        :global(:root:not([data-appearance='light'])) .badge-invoked { background: rgba(245, 158, 11, 0.22); color: #fcd34d; }
        :global(:root:not([data-appearance='light'])) .badge-online { background: rgba(16, 185, 129, 0.2); color: #6ee7b7; }
        :global(:root:not([data-appearance='light'])) .sheet-grabber { background: rgba(148, 179, 255, 0.32); }
    }
</style>
