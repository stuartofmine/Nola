<script lang="ts">
    // What the last contact with an MCP server showed. Core finds and keeps it; this only asks for more.
    import { onDestroy, onMount } from 'svelte';
    import { api as rawApi, errorMessage } from '../lib/api';
    import type { Capability } from '../lib/capabilities';
    import { onCoreChange } from '../lib/changes';
    import { locale, t } from '../lib/i18n';
    import { workspacePageApi } from '../lib/workspacePageLocation';
    import McpState from './McpState.svelte';
    const api = workspacePageApi(rawApi);

    let { server, onchange }: { server: Capability; onchange: (now: Capability) => void } = $props();
    const path = $derived('/api/mcp/' + encodeURIComponent(String(server.server_id ?? server.id)) + '/');
    const remote = $derived(!!(server.url || server.endpoint));
    let busy = $state(''), failure = $state(''), address = $state(''), blocked = $state(false);
    let alive = true;
    const desktop = typeof window !== 'undefined' && !!(window as Window & { NolaDesktop?: unknown }).NolaDesktop;

    async function refresh() {
        const all = await api<{ servers: Capability[] }>('/api/mcp', { cache: 'no-store' });
        const now = all.servers.find(item => item.id === (server.server_id ?? server.id));
        if (!alive || !now) return;
        if (now.availability !== 'authorization_required') address = '';
        onchange(now);
    }
    onCoreChange(['capabilities'], refresh, () => !!busy);
    onMount(() => {
        const finished = (event: MessageEvent) => { if ((event.data as { type?: string } | null)?.type === 'nola:signin-complete') void refresh(); };
        window.addEventListener('message', finished);
        return () => window.removeEventListener('message', finished);
    });
    onDestroy(() => { alive = false; });

    async function act(what: 'check' | 'sign-in' | 'sign-out') {
        if (busy) return;
        // A browser opens a page only while it answers the click.
        const popup = what === 'sign-in' && !desktop ? window.open('about:blank', 'nola_mcp_sign_in', 'popup=yes,width=560,height=760') : null;
        busy = what; failure = address = '';
        try {
            const done = await api<{ server: Capability; address?: string }>(path + what, { method: 'POST', body: '{}', signal: AbortSignal.timeout(90_000) });
            if (!alive) { popup?.close(); return; }
            if (done.address && /^https?:/.test(done.address)) {
                address = done.address;
                blocked = !popup && !desktop;
                if (popup) popup.location.replace(address); else if (desktop) window.location.assign(address);
            } else onchange(done.server);
        } catch (cause) {
            popup?.close();
            if (alive) failure = errorMessage(cause);
        } finally { if (alive) busy = ''; }
    }
</script>

<section class="connection" aria-busy={!!busy}>
    <div class="head">
        <h3>{t($locale, 'capability.mcpConnection')}</h3>
        <McpState server={busy === 'check' ? {} : server} checking={busy === 'check'} />
    </div>
    {#if failure}<p class="error" role="alert">{failure}</p>
    {:else if address}<p class="muted" role="status">{t($locale, 'capability.mcpFinish')}</p>
    {:else if server.error && server.availability === 'unavailable'}<p class="reason">{server.error}</p>{/if}
    <div class="buttons">
        {#if address && blocked}<a class="button primary" href={address} target="_blank" onclick={() => blocked = false}>{t($locale, 'capability.mcpOpenPage')}</a>
        {:else if remote && server.availability === 'authorization_required'}
            <button type="button" class="primary" disabled={!!busy} onclick={() => void act('sign-in')}>{t($locale, 'capability.mcpSignIn')}</button>
        {/if}
        <button type="button" disabled={!!busy} onclick={() => void act('check')}>{t($locale, 'capability.mcpCheck')}</button>
        {#if remote && server.signed_in}<button type="button" disabled={!!busy} onclick={() => void act('sign-out')}>{t($locale, 'capability.mcpSignOut')}</button>{/if}
    </div>
</section>

<style>
    .connection { display: grid; gap: 10px; padding: 12px 14px; border-radius: var(--panel-radius); background: color-mix(in srgb, var(--content) 4%, transparent); }
    .head { display: flex; align-items: center; justify-content: space-between; gap: 12px; flex-wrap: wrap; }
    h3 { margin: 0; font-size: var(--text-section); }
    p { margin: 0; font-size: var(--text-panel); line-height: 1.5; overflow-wrap: anywhere; }
    .reason { color: var(--muted); font-family: ui-monospace, monospace; font-size: var(--text-caption); white-space: pre-wrap; max-height: 9.5em; overflow-y: auto; }
    .buttons { display: flex; flex-wrap: wrap; gap: 8px; }
    @media (pointer: coarse), (max-width: 760px) { .buttons > * { flex: 1 1 auto; min-height: 44px; justify-content: center; } }
</style>
