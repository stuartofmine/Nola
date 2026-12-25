<script lang="ts">
    import { onMount } from 'svelte';
    import { api } from '../lib/api';
    import { copyTextToClipboard } from '../lib/clipboard';
    import { locale, t } from '../lib/i18n';
    import { disconnectRelayTransport, isRelayTransportActive } from '../lib/relayTransport';

    interface RelayNodeHealth {
        id: string;
        url: string;
        connected: boolean;
        last_error?: string | null;
    }

    interface RelayPairedDevice {
        device_id: string;
        role: string;
        label: string;
        bound: boolean;
        worker_node_id?: string | null;
    }

    interface RelayStatusResponse {
        enabled: boolean;
        room_id: string;
        epoch: number;
        relays: string[];
        app_url: string;
        relay_health: RelayNodeHealth[];
        paired_devices: RelayPairedDevice[];
        via_relay?: boolean;
    }

    interface RelayPairResult {
        device_id: string;
        role: string;
        pairing_url: string;
        qr_svg?: string | null;
        worker_command?: string | null;
    }

    let status = $state<RelayStatusResponse | null>(null);
    let loading = $state(false);
    let busy = $state(false);
    let errorKey = $state('');
    let latestPair = $state<RelayPairResult | null>(null);
    let copied = $state(false);
    let alive = true;
    const clientViaRelay = $derived(isRelayTransportActive() || status?.via_relay === true);

    async function load() {
        if (loading) return;
        loading = true;
        errorKey = '';
        try {
            const res = await api<RelayStatusResponse>('/api/relay/status', { cache: 'no-store' });
            if (alive) status = res;
        } catch {
            if (alive) errorKey = 'settings.relay.loadFailed';
        } finally {
            if (alive) loading = false;
        }
    }

    async function toggleEnabled(next: boolean) {
        if (busy) return;
        busy = true;
        errorKey = '';
        try {
            const res = await api<RelayStatusResponse>('/api/relay/config', {
                method: 'POST',
                body: JSON.stringify({ enabled: next }),
            });
            if (alive) status = res;
        } catch {
            if (alive) errorKey = 'settings.relay.actionFailed';
        } finally {
            if (alive) busy = false;
        }
    }

    async function mintPairing(role: 'mobile' | 'worker') {
        if (busy) return;
        busy = true;
        errorKey = '';
        copied = false;
        try {
            const res = await api<RelayPairResult>('/api/relay/pairings', {
                method: 'POST',
                body: JSON.stringify({ role }),
            });
            if (alive) {
                latestPair = res;
                await load();
            }
        } catch {
            if (alive) errorKey = 'settings.relay.actionFailed';
        } finally {
            if (alive) busy = false;
        }
    }

    async function revokeDevice(deviceId: string) {
        if (busy) return;
        busy = true;
        errorKey = '';
        try {
            await api(`/api/relay/pairings/${encodeURIComponent(deviceId)}/revoke`, {
                method: 'POST',
                body: '{}',
            });
            if (alive) {
                if (latestPair?.device_id === deviceId) latestPair = null;
                await load();
            }
        } catch {
            if (alive) errorKey = 'settings.relay.actionFailed';
        } finally {
            if (alive) busy = false;
        }
    }

    async function rotateRoom() {
        if (busy) return;
        busy = true;
        errorKey = '';
        try {
            await api('/api/relay/rotate', { method: 'POST', body: '{}' });
            if (alive) {
                latestPair = null;
                await load();
            }
        } catch {
            if (alive) errorKey = 'settings.relay.actionFailed';
        } finally {
            if (alive) busy = false;
        }
    }

    async function copyLink() {
        if (!latestPair?.pairing_url) return;
        const ok = await copyTextToClipboard(latestPair.pairing_url);
        if (alive && ok) {
            copied = true;
            setTimeout(() => { if (alive) copied = false; }, 2000);
        }
    }

    function disconnectClient() {
        disconnectRelayTransport();
        window.location.reload();
    }

    onMount(() => {
        void load();
        return () => { alive = false; };
    });
</script>

<section class="card relay-card" id="relay-pairing" aria-busy={loading || busy}>
    <div class="row between">
        <h2>{t($locale, 'settings.relay.title')}</h2>
        <button type="button" disabled={loading || busy} onclick={load}>{t($locale, 'models.reload')}</button>
    </div>
    <p class="muted">{t($locale, 'settings.relay.subtitle')}</p>

    {#if errorKey}<p role="alert" class="error">{t($locale, errorKey)}</p>{/if}

    {#if clientViaRelay}
        <p class="muted">{t($locale, 'settings.relayIngress')}</p>
        {#if isRelayTransportActive()}
            <div class="actions">
                <button type="button" class="danger" onclick={disconnectClient}>{t($locale, 'settings.relay.disconnect')}</button>
            </div>
        {/if}
    {/if}

    {#if status}
        {#if !clientViaRelay}
            <label class="relay-switch-row">
                <span>{t($locale, 'settings.relay.enable')}</span>
                <input
                    type="checkbox"
                    role="switch"
                    checked={status.enabled}
                    disabled={busy}
                    onchange={e => void toggleEnabled(e.currentTarget.checked)}
                />
            </label>
        {/if}

        <dl class="relay-meta">
            <dt>{t($locale, 'settings.relay.roomId')}</dt>
            <dd><code class="room-code">{status.room_id}</code></dd>
            <dt>{t($locale, 'settings.relay.nodes')}</dt>
            <dd>
                <div class="relay-pills">
                    {#if status.relay_health.length}
                        {#each status.relay_health as node (node.id)}
                            <span class="relay-pill" class:online={node.connected} title={node.url}>
                                <span class="dot" aria-hidden="true"></span>
                                {node.id.toUpperCase()} · {t($locale, node.connected ? 'settings.relay.connected' : 'settings.relay.offline')}
                            </span>
                        {/each}
                    {:else}
                        {#each status.relays as url, i (url)}
                            <span class="relay-pill" title={url}>
                                <span class="dot" aria-hidden="true"></span>
                                R{i + 1} · {t($locale, 'settings.relay.offline')}
                            </span>
                        {/each}
                    {/if}
                </div>
            </dd>
        </dl>

        {#if !clientViaRelay}
            <div class="actions">
                <button type="button" class="primary" disabled={busy} onclick={() => void mintPairing('mobile')}>
                    {t($locale, 'settings.relay.pairMobile')}
                </button>
                <button type="button" disabled={busy} onclick={() => void mintPairing('worker')}>
                    {t($locale, 'settings.relay.pairWorker')}
                </button>
                <button type="button" class="danger" disabled={busy} onclick={() => void rotateRoom()}>
                    {t($locale, 'settings.relay.rotateRoom')}
                </button>
            </div>

            {#if latestPair}
                <div class="pair-box">
                    {#if latestPair.qr_svg}
                        <div class="qr-frame" aria-label={t($locale, 'settings.relay.pairMobile')}>
                            {@html latestPair.qr_svg}
                        </div>
                    {/if}
                    <div class="pair-details">
                        <input
                            type="text"
                            readonly
                            class="pair-url"
                            value={latestPair.pairing_url}
                            onclick={e => e.currentTarget.select()}
                        />
                        <div class="actions">
                            <button type="button" onclick={copyLink}>
                                {t($locale, copied ? 'settings.relay.copied' : 'settings.relay.copyLink')}
                            </button>
                        </div>
                    </div>
                </div>
            {/if}

            <div class="devices-section">
                <h3>{t($locale, 'settings.relay.devices')}</h3>
                {#if status.paired_devices.length === 0}
                    <p class="muted">{t($locale, 'settings.relay.noDevices')}</p>
                {:else}
                    <ul class="device-list">
                        {#each status.paired_devices as dev (dev.device_id)}
                            <li class="device-item">
                                <span class="device-meta">
                                    <strong>{dev.label}</strong>
                                    <span class="role-badge">{dev.role}</span>
                                    <code>{dev.device_id}</code>
                                </span>
                                <button type="button" class="danger-link" disabled={busy} onclick={() => void revokeDevice(dev.device_id)}>
                                    {t($locale, 'settings.relay.revoke')}
                                </button>
                            </li>
                        {/each}
                    </ul>
                {/if}
            </div>
        {/if}
    {/if}
</section>

<style>
    .relay-card { display: grid; gap: 12px; padding: 16px 20px; }
    .relay-card h2 { margin: 0; font-size: 1rem; font-weight: 600; }
    .relay-card h3 { margin: 0 0 6px; font-size: 0.875rem; font-weight: 600; }
    .relay-switch-row { display: flex; align-items: center; justify-content: space-between; min-height: 40px; }
    .relay-meta { margin: 0; display: grid; grid-template-columns: auto minmax(0, 1fr); gap: 8px 16px; align-items: center; }
    .relay-meta dt { color: var(--muted); font-size: 0.85rem; }
    .relay-meta dd { margin: 0; min-width: 0; }
    .room-code { font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 0.78rem; word-break: break-all; }
    .relay-pills { display: flex; flex-wrap: wrap; gap: 6px; }
    .relay-pill { display: inline-flex; align-items: center; gap: 6px; font-size: 0.75rem; padding: 3px 9px; border-radius: 999px; border: 1px solid var(--hairline); background: var(--surface); color: var(--muted); }
    .relay-pill.online { color: var(--content); border-color: color-mix(in srgb, #22c55e 45%, var(--hairline)); }
    .dot { width: 7px; height: 7px; border-radius: 50%; background: var(--muted); }
    .relay-pill.online .dot { background: #22c55e; }
    .pair-box { display: flex; flex-wrap: wrap; gap: 14px; align-items: center; padding: 12px; border: 1px solid var(--hairline); border-radius: 12px; background: color-mix(in srgb, var(--content) 3%, transparent); }
    .qr-frame { width: 168px; height: 168px; flex: none; border-radius: 10px; overflow: hidden; background: #ffffff; padding: 6px; border: 1px solid var(--hairline); }
    .qr-frame :global(svg) { width: 100%; height: 100%; display: block; }
    .pair-details { flex: 1 1 220px; min-width: 0; display: grid; gap: 8px; }
    .pair-url { width: 100%; font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 0.78rem; }
    .device-list { list-style: none; margin: 0; padding: 0; display: grid; gap: 6px; }
    .device-item { display: flex; align-items: center; justify-content: space-between; gap: 10px; padding: 8px 10px; border: 1px solid var(--hairline); border-radius: 10px; }
    .device-meta { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; min-width: 0; font-size: 0.85rem; }
    .role-badge { font-size: 0.72rem; padding: 1px 7px; border-radius: 999px; background: var(--accent-subtle); color: var(--content); }
    .danger-link { border: 0; border-radius: 6px; background: transparent; color: var(--danger-button-text, var(--danger)); font-size: 0.82rem; padding: 4px 8px; cursor: pointer; }
</style>
