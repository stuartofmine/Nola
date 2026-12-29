<script lang="ts">
    import { onMount } from 'svelte';
    import { api } from '../lib/api';
    import { copyTextToClipboard } from '../lib/clipboard';
    import { locale, t } from '../lib/i18n';
    import { disconnectRelayTransport, isRelayTransportActive } from '../lib/relayTransport';
    import RefreshButton from './RefreshButton.svelte';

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
        worker_node_id?: string | null;
        worker_os?: string | null;
        worker_command?: string | null;
        worker_posix_command?: string | null;
        worker_powershell_command?: string | null;
    }

    let status = $state<RelayStatusResponse | null>(null);
    let loading = $state(false);
    let busy = $state(false);
    let errorKey = $state('');
    let latestPair = $state<RelayPairResult | null>(null);
    let workerOs = $state<'auto' | 'windows' | 'macos' | 'linux'>('auto');
    let workerCap = $state<'default' | 'gui' | 'headless'>('default');
    let customRelaysInput = $state('');
    let customAppUrlInput = $state('');
    let copiedTag = $state('');
    let alive = true;
    const clientViaRelay = $derived(isRelayTransportActive() || status?.via_relay === true);

    async function load() {
        if (loading) return;
        loading = true;
        errorKey = '';
        try {
            const res = await api<RelayStatusResponse>('/api/relay/status', { cache: 'no-store' });
            if (alive) {
                status = res;
                if (!customRelaysInput && res.relays?.length) customRelaysInput = res.relays.join(', ');
                if (!customAppUrlInput && res.app_url) customAppUrlInput = res.app_url;
            }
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

    async function saveCustomRelays() {
        if (busy) return;
        busy = true;
        errorKey = '';
        try {
            const relays = customRelaysInput
                .split(/[,\n]/)
                .map(s => s.trim())
                .filter(Boolean);
            const payload: Record<string, unknown> = {};
            if (relays.length) payload.relays = relays;
            if (customAppUrlInput.trim()) payload.app_url = customAppUrlInput.trim();
            const res = await api<RelayStatusResponse>('/api/relay/config', {
                method: 'POST',
                body: JSON.stringify(payload),
            });
            if (alive) {
                status = res;
                customRelaysInput = res.relays.join(', ');
                customAppUrlInput = res.app_url;
            }
        } catch {
            if (alive) errorKey = 'settings.relay.actionFailed';
        } finally {
            if (alive) busy = false;
        }
    }

    async function resetRelays() {
        if (busy) return;
        busy = true;
        errorKey = '';
        try {
            const res = await api<RelayStatusResponse>('/api/relay/config', {
                method: 'POST',
                body: JSON.stringify({ reset_relays: true }),
            });
            if (alive) {
                status = res;
                customRelaysInput = res.relays.join(', ');
                customAppUrlInput = res.app_url;
            }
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
        copiedTag = '';
        try {
            const body: Record<string, unknown> = { role, auto_enable: true };
            if (role === 'worker') {
                body.os = workerOs;
                body.allowed_caps = [workerCap];
            }
            const res = await api<RelayPairResult>('/api/relay/pairings', {
                method: 'POST',
                body: JSON.stringify(body),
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

    async function copyValue(value: string | null | undefined, tag: string) {
        if (!value) return;
        const ok = await copyTextToClipboard(value);
        if (alive && ok) {
            copiedTag = tag;
            setTimeout(() => { if (alive && copiedTag === tag) copiedTag = ''; }, 2000);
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
        <RefreshButton {loading} disabled={busy} refresh={load} />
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
                <button type="button" class="danger" disabled={busy} onclick={() => void rotateRoom()}>
                    {t($locale, 'settings.relay.rotateRoom')}
                </button>
            </div>

            <div class="actions worker-pair-controls">
                <select aria-label={t($locale, 'settings.relay.workerOS')} bind:value={workerOs} disabled={busy}>
                    <option value="auto">{t($locale, 'settings.relay.osAuto')}</option>
                    <option value="windows">Windows</option>
                    <option value="macos">macOS</option>
                    <option value="linux">Linux</option>
                </select>
                <select aria-label={t($locale, 'settings.relay.workerCap')} bind:value={workerCap} disabled={busy}>
                    <option value="default">{t($locale, 'verifyRuntime.defaultCap')}</option>
                    <option value="gui">{t($locale, 'verifyRuntime.guiCap')}</option>
                    <option value="headless">{t($locale, 'verifyRuntime.headlessCap')}</option>
                </select>
                <button type="button" disabled={busy} onclick={() => void mintPairing('worker')}>
                    {t($locale, 'settings.relay.pairWorker')}
                </button>
            </div>

            {#if latestPair}
                {#if latestPair.role === 'worker'}
                    <div class="pair-box worker-pair-box">
                        <div class="pair-details">
                            <p class="muted"><strong>{latestPair.worker_node_id ?? latestPair.device_id}</strong> · {latestPair.worker_os ?? workerOs}</p>
                            {#if latestPair.worker_posix_command}
                                <label class="cmd-label">
                                    <span>macOS / Linux</span>
                                    <div class="cmd-row">
                                        <input type="text" readonly class="pair-url" value={latestPair.worker_posix_command} onclick={e => e.currentTarget.select()} />
                                        <button type="button" onclick={() => void copyValue(latestPair?.worker_posix_command, 'posix')}>
                                            {t($locale, copiedTag === 'posix' ? 'settings.relay.copied' : 'settings.relay.copyCmd')}
                                        </button>
                                    </div>
                                </label>
                            {/if}
                            {#if latestPair.worker_powershell_command}
                                <label class="cmd-label">
                                    <span>Windows (PowerShell)</span>
                                    <div class="cmd-row">
                                        <input type="text" readonly class="pair-url" value={latestPair.worker_powershell_command} onclick={e => e.currentTarget.select()} />
                                        <button type="button" onclick={() => void copyValue(latestPair?.worker_powershell_command, 'ps')}>
                                            {t($locale, copiedTag === 'ps' ? 'settings.relay.copied' : 'settings.relay.copyCmd')}
                                        </button>
                                    </div>
                                </label>
                            {/if}
                        </div>
                    </div>
                {:else}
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
                                <button type="button" onclick={() => void copyValue(latestPair?.pairing_url, 'link')}>
                                    {t($locale, copiedTag === 'link' ? 'settings.relay.copied' : 'settings.relay.copyLink')}
                                </button>
                            </div>
                        </div>
                    </div>
                {/if}
            {/if}

            <details class="relay-advanced">
                <summary class="disclosure-toggle">{t($locale, 'settings.relay.advancedServers')}</summary>
                <p class="custom-relay-hint">{t($locale, 'settings.relay.customRelaysHint')}</p>
                <div class="advanced-fields">
                    <label class="cmd-label">
                        <span>{t($locale, 'settings.relay.customRelayAddresses')}</span>
                        <input type="text" bind:value={customRelaysInput} placeholder="wss://r1.example.com/ws, wss://r2.example.com/ws" disabled={busy} />
                    </label>
                    <label class="cmd-label">
                        <span>{t($locale, 'settings.relay.webAppURL')}</span>
                        <input type="text" bind:value={customAppUrlInput} placeholder="https://app.nola.top" disabled={busy} />
                    </label>
                    <div class="actions">
                        <button type="button" disabled={busy} onclick={() => void saveCustomRelays()}>{t($locale, 'settings.relay.saveServers')}</button>
                        <button type="button" disabled={busy} onclick={() => void resetRelays()}>{t($locale, 'settings.relay.resetServers')}</button>
                    </div>
                </div>
            </details>

            <div class="devices-section">
                <h3>{t($locale, 'settings.relay.devices')}</h3>
                {#if status.paired_devices.length === 0}
                    <p class="muted">{t($locale, 'settings.relay.noDevices')}</p>
                {:else}
                    <ul class="device-list">
                        {#each status.paired_devices as dev (dev.device_id)}
                            <li class="device-item">
                                <span class="device-meta">
                                    <strong>{dev.worker_node_id ?? dev.label}</strong>
                                    <span class="role-badge">{dev.role === 'worker' ? t($locale, 'settings.connections.share.roleWorkerE2EE') : dev.role === 'mobile' ? t($locale, 'settings.connections.share.roleMobileE2EE') : dev.role}</span>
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
    .relay-card {
        container-type: inline-size;
        display: grid;
        gap: 16px;
        padding: 20px 24px;
        font-size: var(--text-body, 0.9375rem);
        line-height: 1.6;
    }
    .custom-relay-hint {
        margin: 8px 0 4px;
        color: var(--content);
        font-size: 0.875rem;
        line-height: 1.55;
    }
    .relay-card h2 { margin: 0; font-size: 1.125rem; font-weight: 600; color: var(--content); }
    .relay-card h3 { margin: 0 0 8px; font-size: 1rem; font-weight: 600; color: var(--content); }
    .relay-switch-row { display: flex; align-items: center; justify-content: space-between; min-height: 42px; font-size: var(--text-body, 0.9375rem); font-weight: 550; }
    .relay-meta { margin: 0; display: grid; grid-template-columns: auto minmax(0, 1fr); gap: 10px 18px; align-items: center; }
    .relay-meta dt { color: var(--content); font-size: var(--text-body, 0.9375rem); font-weight: 550; }
    .relay-meta dd { margin: 0; min-width: 0; }
    .room-code { font-family: var(--font-code, ui-monospace, SFMono-Regular, Menlo, monospace); font-size: 0.875rem; word-break: break-all; }
    .relay-pills { display: flex; flex-wrap: wrap; gap: 8px; }
    .relay-pill { display: inline-flex; align-items: center; gap: 6px; font-size: 0.84375rem; padding: 4px 11px; border-radius: 999px; border: 1px solid var(--hairline); background: var(--surface); color: var(--muted); }
    .relay-pill.online { color: var(--content); border-color: color-mix(in srgb, #22c55e 45%, var(--hairline)); }
    .dot { width: 8px; height: 8px; border-radius: 50%; background: var(--muted); }
    .relay-pill.online .dot { background: #22c55e; }
    .pair-box { display: flex; flex-wrap: wrap; gap: 16px; align-items: center; padding: 16px; border: 1px solid var(--hairline); border-radius: 12px; background: color-mix(in srgb, var(--content) 3%, transparent); }
    .qr-frame { width: 184px; height: 184px; flex: none; border-radius: 10px; overflow: hidden; background: #ffffff; padding: 8px; border: 1px solid var(--hairline); }
    .qr-frame :global(svg) { width: 100%; height: 100%; display: block; }
    .pair-details { flex: 1 1 240px; min-width: 0; display: grid; gap: 10px; }
    .pair-url { width: 100%; font-family: var(--font-code, ui-monospace, SFMono-Regular, Menlo, monospace); font-size: 0.875rem; min-height: 38px; padding: 6px 10px; }
    .device-list { list-style: none; margin: 0; padding: 0; display: grid; gap: 8px; }
    .device-item { display: flex; align-items: center; justify-content: space-between; gap: 10px; padding: 10px 14px; border: 1px solid var(--hairline); border-radius: 10px; }
    .device-meta { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; min-width: 0; font-size: var(--text-body, 0.9375rem); }
    .role-badge { font-size: 0.8125rem; padding: 2px 8px; border-radius: 999px; background: var(--accent-subtle); color: var(--content); }
    .danger-link { border: 0; border-radius: 6px; background: transparent; color: var(--danger-button-text, var(--danger)); font-size: 0.90625rem; padding: 6px 10px; cursor: pointer; }
    .actions { display: flex; flex-wrap: wrap; gap: 10px; align-items: center; justify-content: flex-start; }
    .worker-pair-controls { display: flex; flex-wrap: wrap; gap: 10px; align-items: center; justify-content: flex-start; }
    .worker-pair-controls select { width: auto; min-width: 148px; flex: 0 1 auto; min-height: 38px; padding: 6px 28px 6px 12px; border-radius: 8px; border: 1px solid var(--hairline); background: var(--surface); color: var(--content); font-size: var(--text-body, 0.9375rem); }
    .cmd-label { display: grid; gap: 6px; font-size: 0.90625rem; font-weight: 550; color: var(--content); }
    .cmd-row { display: flex; gap: 8px; align-items: center; }
    .cmd-row .pair-url { flex: 1 1 auto; }
    .relay-advanced { border: 1px solid var(--hairline); border-radius: 10px; overflow: hidden; }
    .relay-advanced summary { display: flex; align-items: center; justify-content: space-between; width: 100%; box-sizing: border-box; cursor: pointer; user-select: none; padding: 11px 14px; font-size: var(--text-body, 0.9375rem); font-weight: 550; }
    .relay-advanced summary:hover { background: color-mix(in srgb, var(--content) 4%, transparent); }
    .relay-advanced > p, .relay-advanced .advanced-fields { padding: 0 14px 12px; font-size: var(--text-body, 0.9375rem); }
    .advanced-fields { display: grid; gap: 10px; margin-top: 8px; }
</style>
