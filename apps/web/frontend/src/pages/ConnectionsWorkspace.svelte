<script lang="ts">
    import { connectionHref, connectionSection, requestedConnection, windowsDesktop as desktop, withConnectionRoute, type ConnectionRoute } from '../lib/connectionRoutes';
    import { onDestroy, tick } from 'svelte';
    import { locale, t } from '../lib/i18n';
    import { api as request } from '../lib/api';
    import { isLoopbackHostname } from '../lib/login';
    import { handoffPickerPath, isHandoffClient } from '../lib/handoffDirectory';
    import { innerWidth } from 'svelte/reactivity/window';
    import { copyTextToClipboard } from '../lib/clipboard';
    import { workspacePageApi, workspacePageLocation } from '../lib/workspacePageLocation';
    import { settingsSession, logoutConfirmed, type SettingsSession } from '../lib/settingsSession';
    import { DEFAULT_PUBLIC_RELAYS, disconnectRelayTransport, isRelayInvitationFragment, isRelayTransportActive } from '../lib/relayTransport';
    import { pollWhileVisible, type VisiblePoll } from '../lib/visiblePoll';
    import { refreshVerifyNodes, verifyOsName, type WorkerPairing } from '../lib/verifyNodes';
    import {
        createComputerInvite, createMobileInvite, hostWebAddress, readPairings, relayInvitePhase, relaySnapshot, supportsWorkerModel,
        type ComputerInvite, type MobileInvite, type Network, type RelayStatus, type WorkerOS,
    } from '../lib/connectionPairing';
    import DesktopWorker from '../components/DesktopWorker.svelte';
    import ConfirmationDialog from '../components/ConfirmationDialog.svelte';
    import PrototypeIcon from '../components/PrototypeIcon.svelte';
    import { slideTabs } from '../lib/slideTabs';
    import type { ConfirmationHandle } from '../lib/confirmation';

    const api = workspacePageApi(request);
    const page = workspacePageLocation();
    const phone = $derived(!page.key && (innerWidth.current ?? window.innerWidth) <= 760);
    const url = $derived(page.read());
    const hostOrigin = hostWebAddress(window.location.origin);
    const canShareAddress = hostOrigin && !isLoopbackHostname(hostOrigin.hostname) &&
        !['0.0.0.0', '[::]'].includes(hostOrigin.hostname);
    const remoteNext = encodeURIComponent(connectionHref('remoteHost'));
    const route = $derived.by((): ConnectionRoute => {
        const requested = requestedConnection(url.searchParams);
        if (requested === 'workerPairing' || requested === 'asWorker') return requested;
        if (viaRelay || (session && !session.authenticated) ||
            (!requested && phone && session && !session.localTrust)) return 'remoteHost';
        return requested ?? 'sharing';
    });
    const section = $derived(connectionSection(route));
    const pairingHost = $derived(route === 'workerPairing');
    const asWorker = $derived(route === 'asWorker');
    const needsHostStatus = $derived(route === 'sharing' || pairingHost);
    let hostAddress = $state('');
    let checkAddress = $state(false);
    let blockedAddress = $state('');
    const address = $derived(hostWebAddress(hostAddress));
    const sameHost = $derived(address && (address.origin === url.origin ||
        address.protocol === url.protocol && address.port === url.port &&
        isLoopbackHostname(address.hostname) && isLoopbackHostname(url.hostname)));
    const addressError = $derived(blockedAddress || (!address ? 'settings.connections.remote.addressInvalid'
        : sameHost ? 'settings.connections.remote.sameHost' : ''));

    // Inspect pasted text before maxlength truncates the invitation. Only the
    // guidance key may survive a rejected paste, never the link or its secret.
    function blockHostCredentials(raw: string): boolean {
        if (!/[?#@{}]/.test(raw)) return false;
        const hash = raw.indexOf('#');
        const fragment = hash < 0 ? '' : raw.slice(hash);
        if (raw.includes('nola-worker-relay://') || new URLSearchParams(fragment.slice(1)).has('wt')) {
            blockedAddress = 'settings.connections.remote.workerLink';
        } else if (isRelayInvitationFragment(fragment)) {
            blockedAddress = 'settings.connections.remote.pairingLink';
        } else {
            blockedAddress = 'settings.connections.remote.addressInvalid';
        }
        hostAddress = '';
        checkAddress = true;
        return true;
    }

    function editHostAddress(input: HTMLInputElement) {
        if (blockHostCredentials(input.value)) {
            input.value = '';
            return;
        }
        blockedAddress = '';
        checkAddress = false;
        hostAddress = input.value;
    }
    const directions = [
        {key: 'sharing', label: 'shareHost', short: 'mobileShort', icon: 'in'},
        {key: 'remoteHost', label: 'remoteHost', short: 'remoteShort', icon: 'out'},
        {key: 'workerPairing', label: 'workerPairing', short: 'workerShort', icon: 'tasks'},
    ] as const;
    let pendingAccountNonce = $state('');
    let returnedAccountLink = $state.raw<{nonce: string; label: string}>();
    let completingLink = false;
    const accountPortalOrigin = 'https://account.nola.top';

    function formatTrafficBytes(bytes: number): string {
        const value = Math.max(0, Number(bytes) || 0);
        if (value >= 1_000_000_000) return (value / 1_000_000_000).toFixed(2) + ' GB';
        if (value >= 1_000_000) return (value / 1_000_000).toFixed(2) + ' MB';
        if (value >= 1_000) return (value / 1_000).toFixed(1) + ' KB';
        return Math.round(value) + ' B';
    }
    const platforms: WorkerOS[] = ['windows', 'macos', 'linux'];
    const hostCommand = 'nola server --host 0.0.0.0 --port 5001';
    let confirmation = $state<ConfirmationHandle>();
    let alive = true;
    let copied = $state('');
    let copyError = $state('');
    let copyTimer: ReturnType<typeof setTimeout> | undefined;

    let root: HTMLDivElement;
    let navHeight = $state(0);

    async function select(next: ConnectionRoute) {
        const changed = route !== next;
        copied = copyError = '';
        page.replace(withConnectionRoute(url, next));
        // Start a newly selected role at its explanation. Polling for a receipt
        // must leave the reader's place and any in-progress form edits alone.
        if (!changed) return;
        await tick();
        if (!alive || !page.active()) return;
        const start = (!page.key && root.closest('.with-mobile-navigation')) || root.closest('.management-shell') || root;
        start.scrollIntoView({block: 'start', behavior: 'instant'});
    }

    async function copy(value: string, key: string) {
        clearTimeout(copyTimer);
        copied = copyError = '';
        const ok = await copyTextToClipboard(value);
        if (!alive) return;
        if (ok) copied = key;
        else copyError = key;
        copyTimer = setTimeout(() => { copied = copyError = ''; }, 3200);
    }

    let session = $state<SettingsSession>();
    let sessionError = $state('');
    let signingOut = $state(false);
    let sessionRevision = $state(0);
    const viaRelay = $derived(isRelayTransportActive() || session?.transportIngress === 'relay');

    $effect(() => {
        if (!page.active()) return;
        sessionRevision;
        const controller = new AbortController();
        sessionError = '';
        void api('/api/web/session', {cache: 'no-store', signal: controller.signal})
            .then(data => { if (!controller.signal.aborted) session = settingsSession(data); })
            .catch(() => {
                if (controller.signal.aborted) return;
                session = undefined;
                sessionError = 'settings.sessionError';
            });
        return () => controller.abort();
    });

    function closeRelaySession() {
        disconnectRelayTransport();
        window.history.replaceState(null, '', '/#relay-closed');
        window.location.reload();
    }

    async function logout() {
        if (signingOut || !session?.sessionAuthenticated || !await confirmation?.ask({
            title: t($locale, 'settings.logoutTitle'), description: t($locale, 'settings.logoutBody'),
            confirmLabel: t($locale, 'settings.logout'), destructive: true,
        }) || !page.active()) return;
        signingOut = true;
        sessionError = '';
        try {
            const result = await api('/api/web/logout', {method: 'POST', body: '{}'});
            if (!logoutConfirmed(result)) throw new Error();
            if (alive) window.location.assign('/login?logged_out=1&next=' + remoteNext);
        } catch {
            if (alive) sessionError = 'settings.logoutError';
        } finally {
            signingOut = false;
        }
    }

    let status = $state.raw<RelayStatus>();
    let pairings = $state.raw<WorkerPairing[]>();
    let relayFailed = $state(false);
    let lanFailed = $state(false);
    let poll: VisiblePoll | undefined;
    let busy = $state('');
    let failure = $state('');
    let notice = $state('');
    let mobile = $state.raw<MobileInvite>();
    let computer = $state.raw<ComputerInvite>();
    let mobileResult = $state<{id: string} | 'expired'>();
    let computerResult = $state<{id: string; network: Network} | 'expired'>();
    let os = $state<WorkerOS>('windows');
    let network = $state<Network>('lan');
    let source = $state<WorkerPairing['source']>('host');
    let workerOptionsOpen = $state(false);
    const unsupportedModel = $derived(!supportsWorkerModel(network, source));
    let customName = $state('');
    let capability = $state('default');
    let customRelays = $state('');
    let custom = $state(false);
    let now = $state(Date.now());
    const accountLinked = $derived(status?.account?.linked === true && status.account.room_id === status.room_id);
    const accountLabel = $derived((status?.account?.account_label ?? '').trim());
    const accountPortalUrl = $derived(status?.account?.portal_origin === accountPortalOrigin ? accountPortalOrigin + '/' : '');
    const usingOfficialRelays = $derived(!custom && (status?.using_official_relays ?? true));
    const devices = $derived(status?.paired_devices ?? []);
    const usedNames = $derived(new Set([
        ...(pairings ?? []).map(p => p.node_id),
        ...devices.map(d => d.worker_node_id).filter(Boolean),
    ]));
    const suggestedName = $derived.by(() => {
        let n = 1;
        while (usedNames.has(os + '-' + n)) n++;
        return os + '-' + n;
    });
    const nameTaken = $derived(!!customName.trim() && usedNames.has(customName.trim()));
    const relayReady = $derived(!!status && !relayFailed);
    const lanReady = $derived(!!pairings && !lanFailed);
    const manageable = $derived(!!session?.authenticated && !viaRelay);
    const showComputerChats = $derived(session?.authenticated && !sessionError && (!manageable || section === 'remoteHost')
        && (viaRelay || isHandoffClient(innerWidth.current ?? window.innerWidth)));
    const shownDevices = $derived(devices.filter(d => d.role === (pairingHost ? 'worker' : 'mobile')));
    const hasRecords = $derived(shownDevices.length || pairingHost && pairings?.length);
    // A successful enrollment is scoped to the exact invitation. A new poll
    // can remove it, even when another window performed the revocation.
    const mobileDone = $derived(relayReady && mobileResult && mobileResult !== 'expired'
        && relayDevice(mobileResult.id, 'mobile')?.bound);
    const pairedComputer = $derived.by(() => {
        const result = computerResult;
        if (!result || result === 'expired') return;
        if (result.network === 'lan') {
            return lanReady ? pairings?.find(p => p.token_id === result.id && p.bound)?.node_id : undefined;
        }
        const device = relayDevice(result.id, 'worker');
        return relayReady && device?.bound ? device.worker_node_id : undefined;
    });
    const isWaiting = $derived(!!mobile || !!computer);

    function relayDevice(id: string, role: 'worker' | 'mobile') {
        return devices.find(d => d.device_id === id && d.role === role && d.exp_sec * 1000 > now);
    }

    function relayPhase(id: string, role: 'worker' | 'mobile') {
        return relayInvitePhase(relayFailed ? undefined : status, relayDevice(id, role));
    }

    function isStatusOfficial(value: RelayStatus): boolean {
        return value.using_official_relays ?? value.relays.every(host => DEFAULT_PUBLIC_RELAYS.includes(host));
    }

    function applyRelayStatus(next: RelayStatus) {
        const previous = status;
        const relaysChanged = previous && (previous.relays.length !== next.relays.length
            || previous.relays.some((url, i) => url !== next.relays[i]));
        status = next;
        if (mobile) {
            const row = relayDevice(mobile.id, 'mobile');
            if (!row || previous?.room_id !== next.room_id) {
                mobileResult = 'expired';
                mobile = undefined;
            } else if (row.bound) {
                mobileResult = {id: mobile.id};
                mobile = undefined;
            } else if (relaysChanged || previous?.app_url !== next.app_url) {
                // Only the host can issue an invitation for the new endpoints.
                mobile = undefined;
                notice = 'settings.connections.share.addressChanged';
            }
        }
        if (computer?.target.network === 'relay') {
            const row = previous?.room_id === next.room_id ? relayDevice(computer.id, 'worker') : undefined;
            if (row && !row.bound && relaysChanged) {
                computer = undefined;
                notice = 'settings.connections.share.addressChanged';
            } else {
                reconcileComputer(row?.bound);
            }
        }
    }

    function updateRelayDraft(value: RelayStatus) {
        custom = !isStatusOfficial(value);
        customRelays = custom ? value.relays.join(', ') : '';
    }

    function expireInvites() {
        now = Date.now();
        if (mobile && mobile.expires <= now) {
            mobile = undefined;
            mobileResult = 'expired';
        }
        if (computer && computer.expires <= now) {
            computer = undefined;
            computerResult = 'expired';
        }
    }

    function reconcileComputer(bound?: boolean) {
        if (!computer || bound === false) return;
        computerResult = bound ? {id: computer.id, network: computer.target.network} : 'expired';
        computer = undefined;
        if (bound) {
            customName = '';
            void refreshVerifyNodes(true);
        }
    }

    $effect(() => {
        if (!page.active() || !needsHostStatus || !manageable) return;
        const includeLan = pairingHost || !!computer?.lan;
        poll = pollWhileVisible({
            read: signal => Promise.allSettled([
                api<RelayStatus>('/api/relay/status', {cache: 'no-store', signal}).then(relaySnapshot),
                includeLan ? readPairings(api, signal) : undefined,
            ]),
            update([relay, lan]) {
                expireInvites();
                relayFailed = relay.status === 'rejected';
                if (includeLan) lanFailed = lan.status === 'rejected';
                if (relay.status === 'fulfilled') {
                    if (!status) updateRelayDraft(relay.value);
                    applyRelayStatus(relay.value);
                }
                if (lan.status === 'fulfilled' && lan.value) {
                    pairings = lan.value;
                    if (computer?.lan) reconcileComputer(pairings.find(p => p.token_id === computer?.id)?.bound);
                }
            },
            failed() {
                relayFailed = true;
                if (includeLan) lanFailed = true;
            },
            interval: () => isWaiting ? 3500 : relayFailed || includeLan && lanFailed ? 8000 : 30_000,
            topics: ['devices'],
        });
        return () => { poll?.stop(); poll = undefined; };
    });

    $effect(() => {
        if (!isWaiting || !page.active() || !needsHostStatus) return;
        // Only the visible LAN code counts down in seconds. Do not tick the
        // seven-day phone invitation on every frame of an unrelated screen.
        const nextExpiry = Math.min(mobile?.expires ?? Infinity, computer?.expires ?? Infinity);
        const maxWait = pairingHost && computer?.lan ? 1000 : 2_147_483_647;
        // Read now reactively for the one-second code timer. A hidden page
        // may resume much later than the last snapshot.
        const delay = nextExpiry - Math.max(now, Date.now());
        const timer = setTimeout(expireInvites, Math.min(maxWait, Math.max(0, delay)));
        return () => clearTimeout(timer);
    });

    async function completeAccountLink(nonce: string, label?: string) {
        if (!manageable || !page.active() || completingLink || !/^[\w-]{43}$/.test(nonce)
            || (pendingAccountNonce && nonce !== pendingAccountNonce)) return;
        const room = status?.room_id;
        completingLink = true;
        try {
            const next = relaySnapshot(await api<RelayStatus>('/api/relay/account-link/complete', {
                method: 'POST',
                body: JSON.stringify({nonce, ...(label ? {account_label: label} : {})}),
                cache: 'no-store',
            }));
            if (!alive || (room && status?.room_id !== room)) return;
            if (!next.account?.linked || next.account.room_id !== next.room_id || (room && next.room_id !== room)) throw new Error();
            applyRelayStatus(next);
            notice = 'settings.connections.share.accountLinked';
            pendingAccountNonce = '';
        } catch {
            if (alive) {
                failure = 'settings.relay.actionFailed';
                void poll?.refresh(true);
            }
        } finally {
            completingLink = false;
        }
    }

    function handleAccountCallback(event: Event) {
        const raw = (event as CustomEvent<string>).detail ?? '';
        const match = /^nola-account:\/\/(linked|cancel)\/([\w-]{43})(?:\?([^#]*))?$/.exec(raw);
        if (!match || (pendingAccountNonce && match[2] !== pendingAccountNonce)) return;
        if (match[1] === 'cancel') pendingAccountNonce = '';
        else void completeAccountLink(match[2], new URLSearchParams(match[3]).get('label') ?? '');
    }

    function handleAccountPostMessage(event: MessageEvent) {
        if (event.origin !== accountPortalOrigin || !pendingAccountNonce) return;
        const data = event.data as {type?: string; ok?: boolean; nonce?: string; accountLabel?: string} | null;
        if (data?.type !== 'nola:account-linked' || data.nonce !== pendingAccountNonce) return;
        if (data.ok === true) void completeAccountLink(data.nonce, data.accountLabel);
        else if (data.ok === false) pendingAccountNonce = '';
    }

    $effect(() => {
        if (typeof window === 'undefined') return;
        window.addEventListener('nola:account-callback', handleAccountCallback);
        window.addEventListener('message', handleAccountPostMessage);
        if (url.searchParams.get('account_linked') === '1') {
            const nonce = url.searchParams.get('account_nonce') ?? '';
            const label = url.searchParams.get('account_label') ?? '';
            const cleaned = new URL(url);
            cleaned.searchParams.delete('account_linked');
            cleaned.searchParams.delete('account_nonce');
            cleaned.searchParams.delete('account_label');
            page.replace(cleaned);
            if (/^[\w-]{43}$/.test(nonce)) returnedAccountLink = {nonce, label};
        }
        return () => {
            window.removeEventListener('nola:account-callback', handleAccountCallback);
            window.removeEventListener('message', handleAccountPostMessage);
        };
    });

    // A same-tab return starts a new document. Clean the URL immediately, but
    // consume the receipt only after this host's session and first status load.
    $effect(() => {
        if (!returnedAccountLink || !page.active() || !manageable) return;
        if (needsHostStatus && !status && !relayFailed) return;
        const {nonce, label} = returnedAccountLink;
        returnedAccountLink = undefined;
        void completeAccountLink(nonce, label);
    });

    function linkAccount() {
        if (!status || busy || !manageable || !page.active()) return;
        const room = status.room_id;
        // On Web, open a script-owned popup WITHOUT severing `popup.opener = null` so
        // `window.close()` on `account.nola.top` succeeds; on Windows Tauri, launch `#mac=`
        // in the system browser so `nola-account://linked/<nonce>` wakes & focuses Nola.
        const popup = desktop ? null : window.open('about:blank', 'nola_account_link', 'popup=yes,width=500,height=740');
        void change('account', async () => {
            try {
                const mode = desktop ? 'mac' : (popup ? 'web' : 'tab');
                const returnUrl = !desktop ? window.location.origin + '/connections?account_linked=1' : undefined;
                const result = await api<{proof: string; nonce?: string; portal_origin?: string; authorize_url?: string}>(
                    '/api/relay/account-link',
                    {method: 'POST', body: JSON.stringify({mode, ...(returnUrl ? {return_url: returnUrl} : {})}), cache: 'no-store'},
                );
                if (!result.proof.startsWith(room + '.') || !alive || room !== status?.room_id) throw new Error();
                const target = result.authorize_url;
                if (!target || result.portal_origin !== accountPortalOrigin) throw new Error();
                const parsed = new URL(target);
                if (parsed.origin !== accountPortalOrigin || parsed.pathname !== '/' || parsed.username || parsed.password
                    || parsed.hash !== '#' + mode + '=' + result.proof || result.nonce !== result.proof.split('.')[2]) throw new Error();
                pendingAccountNonce = result.nonce;
                if (popup) {
                    popup.location.replace(target);
                    const watch = setInterval(() => {
                        if (!alive) { clearInterval(watch); return; }
                        if (popup.closed) {
                            clearInterval(watch);
                            void poll?.refresh(true);
                        }
                    }, 600);
                } else {
                    window.location.assign(target);
                }
            } catch (error) {
                popup?.close();
                throw error;
            }
        });
    }

    async function change(key: string, operation: () => Promise<void>) {
        if (busy || !manageable || !page.active()) return;
        busy = key;
        failure = notice = copied = copyError = '';
        poll?.cancel();
        try {
            await operation();
        } catch {
            if (alive) failure = key === 'lan' ? 'verifyRuntime.pairFailed' : 'settings.relay.actionFailed';
        } finally {
            if (alive) {
                busy = '';
                void poll?.refresh(true);
            }
        }
    }

    function pairMobile() {
        if (!status || !relayReady || mobile) return;
        const room = status.room_id;
        void change('mobile', async () => {
            mobileResult = undefined;
            const invite = await createMobileInvite(api, room);
            if (alive) mobile = invite;
        });
    }

    function pairComputer() {
        if (computer || unsupportedModel || nameTaken || !(network === 'lan' ? lanReady : relayReady)) return;
        const target = {os, source, network, name: customName.trim() || suggestedName, cap: capability.trim().toLowerCase() || 'default'};
        void change(network, async () => {
            computerResult = undefined;
            const invite = await createComputerInvite(api, status?.room_id ?? '', target);
            if (alive) computer = invite;
        });
    }

    async function revoke(kind: Network, id: string, name: string, bound: boolean) {
        const label = t($locale, 'settings.relay.revoke');
        const description = kind === 'relay' ? 'settings.connections.share.revokeHint'
            : bound ? 'verifyRuntime.revokeNotice' : 'verifyRuntime.revokePending';
        if (busy || !await confirmation?.ask({
            title: t($locale, 'verifyRuntime.confirmRevoke'),
            // The other computer has read the host's own key. Ending the pairing does not take it back.
            description: [description, ...(bound && pairings?.find(p => p.token_id === id)?.source === 'delegated' ? ['verifyRuntime.rotateNotice'] : [])].map(key => t($locale, key)).join(' '),
            details: [{label: t($locale, 'settings.connections.share.' + kind), value: name}],
            confirmLabel: label, destructive: true,
        }) || !alive) return;
        const current = kind === 'relay' ? devices.find(d => d.device_id === id) : pairings?.find(p => p.token_id === id);
        if (!current || current.bound !== bound || !(kind === 'lan' ? lanReady : relayReady)) {
            failure = 'verifyRuntime.stale';
            return;
        }
        void change(kind, async () => {
            const base = kind === 'relay' ? '/api/relay/pairings/' : '/api/verify/tokens/';
            const result = await api<{ok: boolean; revoked?: boolean; device_id?: string}>(
                base + encodeURIComponent(id) + '/revoke', {method: 'POST', body: '{}'});
            if (result.ok !== true || (kind === 'relay' && (result.revoked !== true || result.device_id !== id))) throw new Error();
            if (kind === 'relay' && status) {
                if (mobile?.id === id) mobile = undefined;
                status = {...status, paired_devices: devices.filter(d => d.device_id !== id)};
            } else if (kind === 'lan') {
                pairings = pairings?.filter(p => p.token_id !== id);
            }
            if (computer?.target.network === kind && computer.id === id) computer = undefined;
            void refreshVerifyNodes(true);
        });
    }

    async function rotateRoom() {
        const room = status?.room_id;
        const title = t($locale, 'settings.relay.rotateRoom');
        if (busy || !room || !await confirmation?.ask({
            title, description: t($locale, 'settings.connections.share.resetHint'),
            confirmLabel: title, destructive: true,
        }) || !alive || !relayReady || room !== status?.room_id) return;
        void change('rotate', async () => {
            const result = await api<{ok: boolean; rotated: boolean; room_id: string}>(
                '/api/relay/rotate', {method: 'POST', body: '{}'});
            if (!result.ok || !result.rotated || !result.room_id || result.room_id === room) throw new Error();
            mobile = undefined;
            mobileResult = undefined;
            if (computer?.target.network === 'relay') computer = undefined;
            if (status) status = {...status, room_id: result.room_id, paired_devices: []};
            notice = 'settings.connections.share.roomReset';
            void refreshVerifyNodes(true);
        });
    }

    function configure(payload: {reset_relays: true} | {relays: string[]} | {enabled: boolean}) {
        if (!relayReady) return;
        void change('config', async () => {
            const next = relaySnapshot(await api<RelayStatus>('/api/relay/config', {method: 'POST', body: JSON.stringify(payload)}));
            notice = 'settings.connections.share.relaySaved';
            applyRelayStatus(next);
            if (!('enabled' in payload)) updateRelayDraft(next);
        });
    }

    onDestroy(() => {
        alive = false;
        clearTimeout(copyTimer);
    });
</script>

<ConfirmationDialog bind:this={confirmation} />

{#snippet copyButton(value: string, key: string, label: string, primary = false, disabled = false)}
    <button type="button" class:primary data-copy={key} {disabled} onclick={() => void copy(value, key)}>
        <PrototypeIcon name="copy" size={16}/>
        <span aria-live="polite">{t($locale, copied === key ? 'settings.relay.copied' : label)}</span>
    </button>
    {#if copyError === key}<p class="error" role="alert">{t($locale, 'settings.connections.share.copyFailed')}</p>{/if}
{/snippet}

{#snippet commandBox(cmd: string, key: string, label: string)}
    <details class="command">
        <summary>{t($locale, label)}</summary>
        <div class="stack">
            <code>{cmd}</code>
            {@render copyButton(cmd, key, 'settings.relay.copyCmd')}
        </div>
    </details>
{/snippet}

{#snippet stepStrip(keys: string[])}
    <ol class="step-strip">
        {#each keys as key, i (key)}
            <li>
                <span class="step-num" aria-hidden="true">{i + 1}</span>
                <span>{t($locale, 'settings.connections.steps.' + key)}</span>
            </li>
        {/each}
    </ol>
{/snippet}

{#snippet relayAccountAndTrafficStrip()}
    {#if status && !relayFailed}
        {@const traffic = status.traffic}
        {@const usedBytes = traffic?.today_total_bytes ?? 0}
        {@const txBytes = traffic?.today_tx_bytes ?? 0}
        {@const rxBytes = traffic?.today_rx_bytes ?? 0}
        {@const limitBytes = traffic?.official_daily_limit_bytes ?? 0}
        {@const showsLimit = usingOfficialRelays && accountLinked && limitBytes > 0}
        {@const pct = showsLimit ? Math.min(100, Math.max(0, (traffic?.usage_ratio ?? usedBytes / limitBytes) * 100)) : 0}
        {@const severity = traffic?.severity ?? 'normal'}
        {@const canLinkLocal = manageable && usingOfficialRelays
            && isLoopbackHostname(window.location.hostname) && session?.transportIngress !== 'tailcat'}
        <div class="account-traffic-box stack" data-testid="relay-account-strip">
            <div class="row account-row">
                <div class="account-identity">
                    <span class="status-dot" class:online={usingOfficialRelays && accountLinked}
                        class:warn={usingOfficialRelays && !accountLinked} aria-hidden="true"></span>
                    <strong>
                        {t($locale, !usingOfficialRelays
                            ? 'settings.connections.share.account.customRelay'
                            : accountLinked
                                ? 'settings.connections.share.account.hostBound'
                                : 'settings.connections.share.account.hostUnbound')}
                    </strong>
                    {#if usingOfficialRelays && accountLinked && accountLabel}
                        <span class="account-email" dir="auto">· {accountLabel}</span>
                    {/if}
                </div>
                {#if usingOfficialRelays}
                    {#if accountLinked}
                        {#if accountPortalUrl}
                            <a class="button compact-btn" href={accountPortalUrl} target="_blank" rel="noopener noreferrer"
                                data-testid="manage-relay-account">
                                {t($locale, 'settings.connections.share.account.manage')}
                            </a>
                        {/if}
                    {:else if canLinkLocal}
                        <button type="button" class="compact-btn" disabled={!!busy} onclick={linkAccount}
                            data-testid="link-relay-account">
                            {t($locale, 'settings.connections.share.linkAccount')}
                        </button>
                    {/if}
                {/if}
            </div>
            {#if traffic}
                <div class="traffic-meter" data-testid="relay-traffic">
                    <div class="traffic-head">
                        <span>{t($locale, 'settings.connections.share.traffic.title')}</span>
                        <strong class="traffic-value">
                            {showsLimit
                                ? t($locale, 'settings.connections.share.traffic.usedOfLimit', {
                                    used: formatTrafficBytes(usedBytes),
                                    limit: formatTrafficBytes(limitBytes),
                                })
                                : t($locale, 'settings.connections.share.traffic.usedOnly', {
                                    used: formatTrafficBytes(usedBytes),
                                })}
                        </strong>
                    </div>
                    {#if showsLimit}
                        <div class="traffic-bar" role="progressbar" aria-valuenow={Math.round(pct)} aria-valuemin={0} aria-valuemax={100}>
                            <span class="traffic-bar-fill" class:warn={severity === 'warning'} class:danger={severity === 'critical'}
                                style:width={usedBytes > 0 ? Math.max(2, pct) + '%' : '0%'}></span>
                        </div>
                    {/if}
                    <div class="traffic-meta">
                        <span>{t($locale, 'settings.connections.share.traffic.breakdown', {
                            tx: formatTrafficBytes(txBytes),
                            rx: formatTrafficBytes(rxBytes),
                        })}</span>
                        <span>{t($locale, 'settings.connections.share.traffic.note')}</span>
                    </div>
                </div>
            {/if}
        </div>
    {/if}
{/snippet}

{#snippet mobilePanel()}
    <section class="card stack" data-testid="mobile-invite">
        <div class="card-heading-row">
            <h2>{t($locale, 'settings.connections.share.mobile.relayTitle')}</h2>
            <span class="rec-badge">{t($locale, 'settings.connections.share.mobile.relayBadge')}</span>
        </div>
        <p class="card-subtitle">{t($locale, 'settings.connections.share.mobile.relayDesc')}</p>
        {@render relayAccountAndTrafficStrip()}
        {#if mobile}
            {@const invite = mobile}
            {@const phase = relayPhase(invite.id, 'mobile')}
            {@const relayOnline = phase === 'ready'}
            <div class="mobile-pair" data-testid="pending-mobile">
                {#if relayOnline && invite.qr}
                    <img width="304" height="304" src={invite.qr} draggable="false"
                        alt={t($locale, 'settings.connections.share.mobile.step2Title')}/>
                {/if}
                <div class="stack">
                    {#if relayOnline}
                        <strong data-testid="invitation-number">
                            {t($locale, 'settings.connections.share.mobile.number', {id: invite.id.slice(-6).toUpperCase()})}
                        </strong>
                    {/if}
                    {#if phase !== 'offline'}
                        <span class="badge" role="status">
                            {t($locale, relayOnline ? 'settings.connections.share.lanPending'
                                : 'settings.connections.share.mobile.relayStarting')}
                        </span>
                    {:else}
                        <p class="warning" role="status">{t($locale, 'settings.connections.share.mobile.relayUnavailable')}</p>
                    {/if}
                    {#if relayOnline && !invite.qr}
                        <p role="alert">{t($locale, 'settings.connections.share.mobile.qrUnavailable')}</p>
                    {/if}
                    {#if relayOnline}
                        <p>{t($locale, invite.qr ? 'settings.connections.share.mobile.webGuide' : 'settings.connections.share.mobile.linkGuide')}</p>
                    {:else if phase === 'offline' && canShareAddress && !desktop}
                        <p>{t($locale, 'settings.connections.share.mobile.lanFallback')}</p>
                    {/if}
                    <time datetime={new Date(invite.expires).toISOString()}>
                        {t($locale, 'settings.connections.share.mobile.timeLeft', {
                            time: new Date(invite.expires).toLocaleString($locale, {dateStyle: 'medium', timeStyle: 'short'}),
                        })}
                    </time>
                    {#if relayOnline}
                        {@render copyButton(invite.link, 'mobile-link', 'settings.relay.copyLink', true, !!busy)}
                    {/if}
                </div>
            </div>
        {:else}
            {@render stepStrip(['mobile1', 'mobile2', 'mobile3'])}
            {#if mobileDone || mobileResult === 'expired'}
                <p role="status">{t($locale, mobileDone
                    ? 'settings.connections.share.mobile.done' : 'settings.connections.share.expired')}</p>
            {/if}
            <p>{t($locale, 'settings.connections.share.mobile.before')}</p>
            <button class="primary" type="button" data-testid="create-mobile"
                disabled={!!busy || !relayReady} onclick={pairMobile}>
                {@render directionIcon('qr')}
                {t($locale, busy === 'mobile' ? 'settings.connections.share.mobile.generating'
                    : mobileDone ? 'settings.connections.share.mobile.another' : 'settings.relay.pairMobile')}
            </button>
        {/if}
    </section>
    {#if !desktop}
        <section class="card stack direct-peer" data-testid="mobile-direct">
            <div class="card-heading-row">
                <h2>{t($locale, 'settings.connections.share.mobile.lanPeerTitle')}</h2>
                <span class="lan-badge">{t($locale, 'settings.connections.share.mobile.lanPeerBadge')}</span>
            </div>
            <p class="card-subtitle">{t($locale, 'settings.connections.share.mobile.lanPeerDesc')}</p>
            {#if canShareAddress && hostOrigin}
                {@render stepStrip(['lan1', 'lan2', 'lan3'])}
                <p>{t($locale, 'settings.connections.share.mobile.lanManual')}</p>
                <div class="row">
                    <code>{hostOrigin.origin}</code>
                    {@render copyButton(hostOrigin.origin, 'mobile-address', 'shell.markdown.copy')}
                </div>
                <p class="card-subtitle">{t($locale, 'settings.connections.share.mobile.lanToken')}</p>
            {:else}
                <p>{t($locale, 'settings.connections.share.mobile.localOnly')}</p>
            {/if}
        </section>
    {/if}
{/snippet}

{#snippet setupWorker()}
    <div class="stack">
        <h2>{t($locale, 'settings.connections.share.worker.step2Title')}</h2>
        {@render stepStrip(['workerSend1', 'workerSend2', 'workerSend3'])}
        {#if pairedComputer || computerResult === 'expired'}
            <p role="status" class:success={!!pairedComputer}>
                {pairedComputer ? t($locale, 'verifyRuntime.pairComplete', {name: pairedComputer})
                    : t($locale, 'settings.connections.share.expired')}
            </p>
        {/if}
        <fieldset disabled={!!busy} class="stack">
            <div class="field">
                <span>{t($locale, 'verifyRuntime.pairDeviceOS')}</span>
                <div class="tabs fill-phone" use:slideTabs={os} role="group" aria-label={t($locale, 'verifyRuntime.pairDeviceOS')}>
                    {#each platforms as value (value)}
                        <button type="button" data-platform={value} aria-pressed={os === value}
                            onclick={() => os = value}>{verifyOsName(value)}</button>
                    {/each}
                </div>
            </div>
            <div class="field">
                <span>{t($locale, 'settings.connections.share.worker.networkMode')}</span>
                <div class="tabs fill-phone" use:slideTabs={network} role="group" aria-label={t($locale, 'settings.connections.share.worker.networkMode')}>
                    <button type="button" data-net="lan" aria-pressed={network === 'lan'} onclick={() => network = 'lan'}>
                        {t($locale, 'settings.connections.share.worker.modeLan')}
                    </button>
                    <button type="button" data-net="relay" aria-pressed={network === 'relay'} onclick={() => {
                        network = 'relay';
                        if (unsupportedModel) workerOptionsOpen = true;
                    }}>
                        {t($locale, 'settings.connections.share.worker.modeRelay')}
                    </button>
                </div>
            </div>
            <details class="options" bind:open={workerOptionsOpen}>
                <summary>{t($locale, 'settings.connections.share.worker.optionalSettings')}</summary>
                <div class="stack">
                    <label class="field">
                        <span>{t($locale, 'verifyRuntime.modelSource')}</span>
                        <select bind:value={source} aria-invalid={unsupportedModel}>
                            <option value="host">{t($locale, 'verifyRuntime.hostModel')}</option>
                            <option value="worker">{t($locale, 'verifyRuntime.workerModel')}</option>
                            <option value="delegated" disabled={!supportsWorkerModel(network, 'delegated')}>
                                {network === 'relay' ? t($locale, 'verifyRuntime.lanModelOnly', {model: t($locale, 'verifyRuntime.delegatedModel')})
                                    : t($locale, 'verifyRuntime.delegatedModel')}
                            </option>
                        </select>
                    </label>
                    {#if unsupportedModel && workerOptionsOpen}
                        {@render relayModelNotice()}
                    {:else if source !== 'delegated'}
                        <p>{t($locale, source === 'host' ? 'verifyRuntime.hostNote'
                            : os === 'windows' ? 'verifyRuntime.workerNoteWindows' : 'verifyRuntime.workerNote')}</p>
                    {/if}
                    <label class="field">
                        <span>{t($locale, 'verifyRuntime.nodeIdLabel')}</span>
                        <input type="text" bind:value={customName} maxlength="128" placeholder={suggestedName}
                            aria-invalid={nameTaken} autocomplete="off"/>
                    </label>
                    <label class="field">
                        <span>{t($locale, 'verifyRuntime.capLabel')}</span>
                        <select bind:value={capability}>
                            <option value="default">{t($locale, 'verifyRuntime.defaultCap')}</option>
                            <option value="gui">{t($locale, 'verifyRuntime.guiCap')}</option>
                            <option value="headless">{t($locale, 'verifyRuntime.headlessCap')}</option>
                        </select>
                    </label>
                </div>
            </details>
        </fieldset>
        {#if nameTaken}<p class="error" role="alert">{t($locale, 'verifyRuntime.nameInUse')}</p>{/if}
        {#if unsupportedModel}
            {#if !workerOptionsOpen}{@render relayModelNotice()}{/if}
        {:else if source === 'delegated'}
            <p class="sensitive">{t($locale, 'verifyRuntime.delegatedNote')}</p>
        {/if}
        <p>{t($locale, network === 'relay' ? 'settings.connections.share.worker.requireCLI' : 'verifyRuntime.tokenScopeNote')}</p>
        <button class="primary" type="button" data-testid="create-worker"
            disabled={!!busy || unsupportedModel || nameTaken || !(network === 'lan' ? lanReady : relayReady)} onclick={pairComputer}>
            {t($locale, busy ? 'settings.loading' : network === 'lan' ? 'verifyRuntime.mintToken' : 'settings.connections.share.worker.generateCmd')}
        </button>
    </div>
{/snippet}

{#snippet relayModelNotice()}
    <p class="warning" role="status" data-testid="relay-model-choice">{t($locale, 'verifyRuntime.relayModelChoice')}</p>
{/snippet}

{#snippet finishWorker(invite: ComputerInvite)}
    {@const platform = invite.target.os}
    {@const cli = platform === 'linux'}
    {@const phase = invite.lan ? 'ready' : relayPhase(invite.id, 'worker')}
    <div class="stack" data-testid="finish-worker">
        <div class="row">
            <h2>{t($locale, 'verifyRuntime.finishThere', {os: verifyOsName(platform)})}</h2>
            {#if phase !== 'offline'}
                <span class="badge" role="status">{t($locale, phase === 'ready'
                    ? 'settings.connections.share.lanPending' : 'settings.connections.share.mobile.relayStarting')}</span>
            {/if}
        </div>
        {#if invite.lan}
            {#if /^(?:127\.|0\.0\.0\.0:|\[::1?\]:)/.test(invite.lan.address)}
                <p class="sensitive">{t($locale, 'settings.connections.share.worker.localOnly')}</p>
            {/if}
            <p class="guide">{t($locale, cli ? 'verifyRuntime.pairGuideLinux' :
                platform === 'windows' ? 'verifyRuntime.pairGuideWindows' : 'verifyRuntime.pairGuideMac')}</p>
            {#if cli}
                <code>{invite.command}</code>
                {@render copyButton(invite.command, 'lan-cmd', 'settings.relay.copyCmd')}
            {:else}
                <p>{t($locale, 'verifyRuntime.pairCompare')}</p>
            {/if}
            <dl class="credentials">
                <dt>{t($locale, 'verifyRuntime.workerHost')}</dt>
                <dd><code>{invite.lan.address}</code></dd>
                <dt>{t($locale, 'verifyRuntime.codeLabel')}</dt>
                <dd><code class="digits">{invite.lan.code}</code></dd>
                <dt>{t($locale, 'verifyRuntime.workerPin')}</dt>
                <dd><code class="fingerprint">{invite.lan.pin}</code></dd>
            </dl>
            {@const seconds = Math.max(0, Math.ceil((invite.expires - now) / 1000))}
            <p class="timer" role="timer">{t($locale, 'settings.connections.share.worker.timeLeft', {
                time: Math.floor(seconds / 60) + ':' + String(seconds % 60).padStart(2, '0'),
            })}</p>
            {#if !cli}
                {@render commandBox(invite.command, 'lan-cmd', 'settings.connections.share.worker.cliOption')}
            {/if}
        {:else if phase === 'ready'}
            <p>{t($locale, platform === 'windows' ? 'settings.relay.shellPowerShell' : 'settings.relay.shellTerminal', {os: verifyOsName(platform)})}</p>
            <p>{t($locale, 'settings.connections.share.worker.waitingHint')}</p>
            <p class="sensitive">{t($locale, 'settings.connections.share.pendingHint')}</p>
            {@render copyButton(invite.command, 'relay-cmd', 'settings.relay.copyCmd', true)}
            <details class="command">
                <summary>{t($locale, 'settings.connections.share.worker.showCommand')}</summary>
                <code>{invite.command}</code>
            </details>
        {:else if phase === 'offline'}
            <div class="row">
                <p class="warning" role="status">{t($locale, 'settings.connections.share.relay')} · {t($locale, 'settings.relay.offline')}</p>
                {#if relayReady && !status?.enabled}
                    <button type="button" disabled={!!busy} onclick={() => configure({enabled: true})}>{t($locale, 'settings.relay.enable')}</button>
                {:else if relayReady}
                    <button type="button" disabled={!!busy} onclick={() => poll?.refresh(true)}>{t($locale, 'shell.retry')}</button>
                {/if}
            </div>
        {/if}
        <div class="row">
            <span>{invite.target.name} · {t($locale, 'verifyRuntime.' + invite.target.source + 'Model')}</span>
            <button type="button" class="danger" disabled={!!busy}
                onclick={() => revoke(invite.target.network, invite.id, invite.target.name, false)}>
                {t($locale, 'settings.relay.revoke')}
            </button>
        </div>
    </div>
{/snippet}

{#snippet deviceRow(kind: Network, id: string, name: string, bound: boolean, subtitle: string, expired = false)}
    <li class="row" data-bound={bound} data-kind={kind}>
        <div class="device">
            <div>
                <strong>{name}</strong>
                <span>{subtitle}</span>
            </div>
            <span class="badge" class:paired={bound && !expired}>{t($locale,
                expired ? 'settings.connections.share.stale' : bound ? 'settings.connections.share.paired'
                    : 'settings.connections.share.lanPending')}</span>
        </div>
        <button type="button" class="danger" disabled={!!busy || !(kind === 'lan' ? lanReady : relayReady)}
            onclick={() => revoke(kind, id, name, bound)}>
            {t($locale, 'settings.relay.revoke')}<span class="sr-only"> {name}</span>
        </button>
    </li>
{/snippet}

{#snippet advanced(relay: RelayStatus)}
    <details class="card advanced">
        <summary>{t($locale, 'settings.connections.share.advancedDisclosure')}</summary>
        <div class="stack">
            <label class="relay-switch">
                <span>{t($locale, 'settings.relay.enable')}</span>
                <input type="checkbox" role="switch" checked={relay.enabled} disabled={!!busy || relayFailed}
                    onchange={event => {
                        const enabled = event.currentTarget.checked;
                        event.currentTarget.checked = relay.enabled;
                        configure({enabled});
                    }}/>
            </label>
            {#if relay.enabled && relay.relay_health.length}
                <div class="health">
                    {#each relay.relay_health as node (node.id)}
                        <span class="badge" class:paired={node.connected}>
                            {node.id.toUpperCase()} · {t($locale, node.connected ? 'settings.relay.connected' : 'settings.relay.offline')}
                        </span>
                    {/each}
                </div>
            {/if}
            <fieldset disabled={!!busy || relayFailed} class="stack">
                <label class="field">
                    <span>{t($locale, 'settings.connections.share.relayModeLabel')}</span>
                    <select bind:value={custom} data-testid="relay-mode">
                        <option value={false}>{t($locale, 'settings.connections.share.relayModeOfficial')}</option>
                        <option value={true}>{t($locale, 'settings.connections.share.relayModeCustom')}</option>
                    </select>
                </label>
                {#if custom}
                    <label class="stack">
                        <span>{t($locale, 'settings.relay.customRelaysHint')}</span>
                        <input data-testid="relay-draft" type="text" bind:value={customRelays}
                            autocapitalize="off" spellcheck="false" placeholder="wss://relay.example.com/ws"/>
                    </label>
                    <button type="button" disabled={!customRelays.trim()}
                        onclick={() => configure({relays: customRelays.split(/[,\n]/).map(s => s.trim()).filter(Boolean)})}>
                        {t($locale, 'settings.relay.saveServers')}
                    </button>
                {/if}
                {#if !isStatusOfficial(relay)}
                    <button type="button" onclick={() => configure({reset_relays: true})}>{t($locale, 'settings.relay.resetServers')}</button>
                {/if}
            </fieldset>
            <div class="row room">
                <span>{t($locale, 'settings.relay.roomId')}</span>
                <code>{relay.room_id}</code>
                <button type="button" class="danger" data-testid="rotate-room"
                    disabled={!!busy || relayFailed} onclick={rotateRoom}>{t($locale, 'settings.relay.rotateRoom')}</button>
            </div>
            {#if notice && notice !== 'settings.connections.share.addressChanged'}
                <p role="status" class="success">{t($locale, notice)}</p>
            {/if}
        </div>
    </details>
{/snippet}

{#snippet directionIcon(kind: 'in' | 'out' | 'tasks' | 'phone' | 'screen' | 'qr')}
    <svg width="20" height="20" viewBox="0 0 24 24" aria-hidden="true" fill="none"
        stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">
        {#if kind === 'in'}
            <path d="M20 13v5a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h5m9 0L10 14m0-6v6h6"/>
        {:else if kind === 'out'}
            <path d="M20 13v5a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h5m-1 10L20 4m-6 0h6v6"/>
        {:else if kind === 'tasks'}
            <path d="M3 7h17l-4-4m5 14H4l4 4"/>
        {:else if kind === 'qr'}
            <path d="M3 3h7v7H3zM14 3h7v7h-7zM3 14h7v7H3zM14 14h3v3h-3zM21 14v3M21 21h-4M14 21h.01"/>
        {:else if kind === 'phone'}
            <rect x="5.5" y="1.75" width="13" height="20.5" rx="3"/><path d="M10 5h4M11 19h2"/>
        {:else}
            <rect x="2" y="3.5" width="20" height="13" rx="2.5"/><path d="M12 17v3.5M7.5 20.5h9"/>
        {/if}
    </svg>
{/snippet}

{#snippet direction(from: string, to: string, guide: string)}
    <header class="flow">
        <svelte:element this={phone ? 'h2' : 'h1'} class="direction-heading">
            <span>{@render directionIcon(from === 'nav.webSender' || (phone && from === 'nav.thisDevice') ? 'phone' : 'screen')}{t($locale, 'settings.connections.' + from)}</span>
            <svg width="28" height="16" viewBox="0 0 28 16" fill="none" aria-hidden="true" class="arrow">
                <path d="M2 8h23m-6-6 6 6-6 6" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5"/>
            </svg>
            <span>{@render directionIcon('screen')}{t($locale, 'settings.connections.' + to)}</span>
        </svelte:element>
        <p>{t($locale, 'settings.connections.' + guide)}</p>
    </header>
{/snippet}

{#snippet hostStatusAndRecords()}
    {#if notice === 'settings.connections.share.addressChanged'}
        <p class="warning" data-testid="address-changed" role="status">{t($locale, notice)}</p>
    {/if}
    {#if relayFailed || (pairingHost && lanFailed)}
        <div class="row error" role="alert">
            <div>
                {#if relayFailed}<p>{t($locale, 'settings.relay.loadFailed')}</p>{/if}
                {#if pairingHost && lanFailed}<p>{t($locale, 'verifyRuntime.pairingsUnavailable')}</p>{/if}
            </div>
            <button type="button" disabled={!!busy} onclick={() => poll?.refresh()}>{t($locale, 'shell.retry')}</button>
        </div>
    {/if}
{/snippet}

{#snippet hostRecordsAndAdvanced()}
    {#if failure}
        <div class="error row" role="alert">
            <p>{t($locale, failure)}</p>
            <button type="button" onclick={() => { failure = ''; void poll?.refresh(); }}>{t($locale, 'verifyRuntime.refresh')}</button>
        </div>
    {/if}
    {#if hasRecords}
        <section class="card stack records">
            <h2>{t($locale, 'settings.connections.share.pairedDevicesTitle')}</h2>
            <ul>
                {#each shownDevices as device (device.device_id)}
                    {@const title = device.role === 'mobile' && device.label === 'mobile-' + device.device_id.slice(4)
                        ? t($locale, 'settings.connections.share.mobile.device', {id: device.device_id.slice(-6).toUpperCase()})
                        : device.worker_node_id || device.label || device.device_id}
                    {@render deviceRow('relay', device.device_id, title, device.bound, t($locale, 'settings.connections.share.relay'),
                        device.exp_sec * 1000 <= now)}
                {/each}
                {#each pairingHost ? pairings ?? [] : [] as item (item.token_id)}
                    {@render deviceRow('lan', item.token_id, item.node_id, item.bound,
                        verifyOsName(item.os) + ' · ' + t($locale, 'settings.connections.share.lan'))}
                {/each}
            </ul>
        </section>
    {/if}
    {#if status}{@render advanced(status)}{/if}
{/snippet}

{#snippet sharePanel()}
    {@render hostStatusAndRecords()}
    {@render mobilePanel()}
    {@render hostRecordsAndAdvanced()}
{/snippet}

{#snippet workerPanel()}
    {#if desktop}
        <div class="share-role-grid" role="group" aria-label={t($locale, 'settings.connections.nav.workerPairing')}>
            <button type="button" class="share-role-card" data-worker-role="host" aria-pressed={pairingHost}
                onclick={() => select('workerPairing')}>
                <span class="role-card-top">
                    {@render directionIcon('out')}
                    <span class="role-pill">{t($locale, 'settings.connections.worker.roleHostBadge')}</span>
                </span>
                <strong class="role-card-title">{t($locale, 'settings.connections.worker.roleHostTitle')}</strong>
                <span class="role-card-desc">{t($locale, 'settings.connections.worker.roleHostDesc')}</span>
            </button>
            <button type="button" class="share-role-card" data-worker-role="worker" aria-pressed={asWorker}
                onclick={() => select('asWorker')}>
                <span class="role-card-top">
                    {@render directionIcon('in')}
                    <span class="role-pill">{t($locale, 'settings.connections.worker.roleWorkerBadge')}</span>
                </span>
                <strong class="role-card-title">{t($locale, 'settings.connections.worker.roleWorkerTitle')}</strong>
                <span class="role-card-desc">{t($locale, 'settings.connections.worker.roleWorkerDesc')}</span>
            </button>
        </div>
    {/if}
    {#if asWorker}
        {@render stepStrip(['workerRecv1', 'workerRecv2', 'workerRecv3'])}
        <DesktopWorker active={page.active()}/>
    {:else}
        {@render hostStatusAndRecords()}
        <section class="card" data-testid="computer-invite">
            {#if computer}{@render finishWorker(computer)}{:else}{@render setupWorker()}{/if}
        </section>
        {@render hostRecordsAndAdvanced()}
    {/if}
{/snippet}

{#snippet remotePanel()}
    {@render direction('nav.thisDevice', 'share.kind.clientTitle', 'guide.remoteWeb')}
    <section class="card stack" data-testid="open-host">
        <label class="host-field">
            <strong>{t($locale, 'settings.connections.remote.directAddress')}</strong>
            <input type="url" inputmode="url" placeholder="http://192.168.1.2:5001" maxlength="512"
                value={hostAddress} autocomplete="off" autocapitalize="none" autocorrect="off" spellcheck="false"
                aria-invalid={checkAddress && !!addressError} aria-describedby="host-address-help"
                onpaste={event => {
                    if (blockHostCredentials(event.clipboardData?.getData('text/plain') ?? '')) event.preventDefault();
                }}
                oninput={event => editHostAddress(event.currentTarget)}
                onblur={() => checkAddress = !!blockedAddress || !!hostAddress.trim()}/>
        </label>
        <div class="row direct-action">
            <p id="host-address-help" aria-live="polite" class:invalid={checkAddress && addressError}>
                {t($locale, checkAddress && addressError ? addressError : 'settings.connections.remote.addressHint')}
            </p>
            {#if address && !addressError}
                <a class="button primary" data-testid="open-host-link" href={address.href} rel="noopener noreferrer" target="_blank">
                    {t($locale, 'settings.connections.remote.openComputer')}{@render directionIcon('out')}
                </a>
            {:else}
                <button type="button" class="primary" onclick={() => checkAddress = true} disabled={!hostAddress.trim()}>
                    {t($locale, 'settings.connections.remote.openComputer')}{@render directionIcon('out')}
                </button>
            {/if}
        </div>
        {@render commandBox(hostCommand, 'host-cli', 'settings.connections.remote.serverStartGuide')}
    </section>
{/snippet}

{#snippet connection(session: SettingsSession)}
    <section class="card stack" data-testid="current-connection">
        <h2>{t($locale, 'settings.connections.nav.session')}</h2>
        {#if session.authenticated && !session.localTrust}
            <p>{t($locale, 'settings.connections.guide.current')}</p>
        {/if}
        <dl class:paired-access={viaRelay}>
            <dt>{t($locale, 'settings.connection')}</dt>
            <dd>{t($locale, viaRelay ? 'settings.connections.share.relay' : session.sessionAuthenticated ? 'settings.signedIn'
                : session.localTrust ? 'settings.local' : session.bearerAuthenticated
                    ? 'settings.connections.remote.tokenAccess' : 'settings.signedOut')}</dd>
            {#if !viaRelay}
                <dt>{t($locale, 'settings.connections.remote.serverUrl')}</dt>
                <dd><code>{window.location.origin}</code></dd>
            {/if}
        </dl>
        {#if !viaRelay && session.transportIngress === 'tailcat'}
            <p>{t($locale, 'settings.tailcatIngress')}</p>
        {:else if !viaRelay && session.localTrust}
            <p>{t($locale, 'settings.localHint')}</p>
        {/if}
        <div class="stack session-actions">
            <details class="command">
                <summary>{t($locale, 'settings.host')}</summary>
                <code>{session.hostId}</code>
            </details>
            {#if viaRelay && isRelayTransportActive()}
                <button type="button" class="danger" onclick={closeRelaySession}>
                    {t($locale, 'settings.relay.disconnect')}
                </button>
            {/if}
            {#if session.sessionAuthenticated && !viaRelay}
                <button type="button" data-testid="logout" class="danger" disabled={signingOut} onclick={logout}>
                    {t($locale, 'settings.logout')}
                </button>
            {:else if !session.authenticated}
                <a class="button primary" href="/login?next={remoteNext}">{t($locale, 'settings.signIn')}</a>
            {/if}
        </div>
    </section>
{/snippet}

<div class="connections-page" class:standalone={!page.key} bind:this={root}>
    {#if manageable || (!session && !viaRelay)}
        <nav bind:offsetHeight={navHeight} aria-label={t($locale, 'settings.connections.tabTitle')}>
            <div class="tabs" class:connection-subnav={phone} use:slideTabs={section}
                style:--active-section={directions.findIndex(item => item.key === section)}
                style:--section-count={directions.length}>
                {#each directions as item (item.key)}
                    <button type="button" data-section={item.key}
                        aria-pressed={section === item.key} aria-label={t($locale, 'settings.connections.nav.' + item.label)}
                        onclick={() => select(item.key === section ? route : item.key)}>
                        {@render directionIcon(item.icon)}
                        <span class="label">{t($locale, 'settings.connections.nav.' + item.label)}</span>
                        <span class="compact">{t($locale, 'settings.connections.nav.' + item.short)}</span>
                    </button>
                {/each}
            </div>
        </nav>
    {/if}
    <div class="body stack" style:--nav-height={(manageable ? navHeight : 0) + 'px'}>
        {#if showComputerChats}
            <a class="card computer-chats" data-testid="connection-computer-chats" href={handoffPickerPath}>
                <PrototypeIcon name="chat" size={20} />
                <span>
                    <strong>{t($locale, 'chatConversations.computerChats')}</strong>
                    <span class="hint">{t($locale, 'chatConversations.pickHint')}</span>
                </span>
                <PrototypeIcon name="chevron" size={16} />
            </a>
        {/if}
        {#if sessionError}
            <div class="row error" role="alert">
                <p>{t($locale, sessionError)}</p>
                <button type="button" onclick={() => sessionRevision++}>{t($locale, 'shell.retry')}</button>
            </div>
            {#if isRelayTransportActive()}
                <button type="button" onclick={closeRelaySession}>
                    {t($locale, 'settings.relay.disconnect')}
                </button>
            {/if}
        {:else if !session}
            <p class="initial-load-status" role="status">{t($locale, 'shell.pageLoading')}</p>
        {:else if !manageable}
            {@render connection(session)}
        {:else if section === 'remoteHost'}
            {#if !session.localTrust}{@render connection(session)}{/if}
            {@render remotePanel()}
            {#if session.localTrust}{@render connection(session)}{/if}
        {:else if section === 'workerPairing'}
            {#if asWorker}
                {@render direction('share.kind.clientTitle', 'nav.thisDevice', 'remote.asWorkerGuide')}
            {:else}
                {@render direction('nav.thisHost', 'share.kind.clientTitle', 'guide.sendWorker')}
            {/if}
            {@render workerPanel()}
        {:else}
            {@render direction('nav.webSender', 'nav.thisHost', 'guide.shareHost')}
            {@render sharePanel()}
        {/if}
    </div>
</div>

<style>
    .connections-page {
        container-type: inline-size;
        --highlight: var(--content);
        color: var(--content);
        font: 400 0.9375rem/1.55 var(--font-interface);
        overflow-wrap: anywhere;
        padding-bottom: 40px;
    }
    nav {
        display: flex;
        padding: 20px max(24px, calc((100% - var(--page-width)) / 2 + 24px)) 8px;
        position: sticky;
        top: 0;
        z-index: 2;
        background: color-mix(in srgb, var(--canvas) 94%, transparent);
        backdrop-filter: blur(12px);
    }
    .body { max-width: var(--page-width); padding: 12px 24px 20px; margin: 0 auto; }
    .stack { display: flex; flex-direction: column; gap: 14px; min-width: 0; }
    .stack > button, .stack > .badge, .stack > a { align-self: flex-start; }
    .body { gap: 18px; }
    .body a.computer-chats {
        display: grid; grid-template-columns: auto minmax(0, 1fr) auto;
        align-items: center; align-self: stretch; gap: 12px; color: var(--content);
        font-size: .9375rem; line-height: 1.45; text-decoration: none; overflow-wrap: anywhere;
    }
    .computer-chats strong { display: block; margin-bottom: 3px; font-size: 1rem; }
    .computer-chats:active { background: color-mix(in srgb, var(--content) 7%, var(--group-bg)); }
    .body .flow, .body :global(:focus-visible) { scroll-margin-block-start: calc(var(--nav-height) + 16px); }
    .card { margin: 0; border-radius: var(--panel-radius); background: var(--group-bg); border: 0; box-shadow: none; }
    .row, .device, .health { display: flex; align-items: center; flex-wrap: wrap; gap: 12px; }
    .row, .device { justify-content: space-between; }
    .row > :first-child { flex: 1 1 12rem; min-width: 0; }
    h1, h2, p, dl, dd, fieldset, ul { margin: 0; }
    h1, h2 { font: 650 1.125rem/1.35 var(--font-display); text-wrap: balance; }
    h1 { font-size: 1.0625rem; }
    h2 { font-size: 1rem; }
    h2, fieldset, .field, label { color: var(--content); }
    button, .button { display: inline-flex; align-items: center; justify-content: center; gap: 8px; max-width: 100%; white-space: normal; }
    nav .tabs { flex-wrap: nowrap; min-width: 0; }
    nav .tabs button { flex: 1 1 auto; min-width: 0; }
    nav .compact { display: none; }
    .tabs svg { width: 16px; height: 16px; }
    .tabs svg, .direction-heading > span svg { flex: none; }
    .share-role-grid {
        display: grid;
        grid-template-columns: repeat(auto-fit, minmax(220px, 1fr));
        gap: 12px;
    }
    .share-role-card {
        display: flex;
        flex-direction: column;
        align-items: flex-start;
        justify-content: flex-start;
        text-align: start;
        gap: 6px;
        padding: 14px 16px;
        border-radius: var(--panel-radius);
        background: var(--group-bg);
        border: 1.5px solid var(--hairline);
        color: var(--content);
        box-shadow: none;
        cursor: pointer;
        transition: border-color 150ms ease, background-color 150ms ease;
    }
    .share-role-card:hover { background: var(--row-hover); }
    .share-role-card[aria-pressed='true'] {
        border-color: var(--accent, var(--content));
        background: color-mix(in srgb, var(--accent, var(--content)) 7%, var(--group-bg));
    }
    .role-card-top { display: inline-flex; align-items: center; gap: 8px; }
    .role-pill, .rec-badge, .lan-badge {
        display: inline-flex;
        align-items: center;
        padding: 2px 8px;
        border-radius: 999px;
        font-size: 0.75rem;
        font-weight: 600;
        background: color-mix(in srgb, var(--accent, var(--content)) 12%, transparent);
        color: var(--accent, var(--content));
    }
    .lan-badge {
        background: color-mix(in srgb, var(--success) 14%, transparent);
        color: color-mix(in srgb, var(--success) 75%, var(--content));
    }
    .card-subtitle { font-size: 0.875rem; color: var(--content-muted); line-height: 1.5; }
    .account-traffic-box {
        padding: 12px 14px;
        border-radius: var(--field-radius);
        background: color-mix(in srgb, var(--content) 3.5%, var(--surface));
        border: 1px solid var(--hairline);
        gap: 10px;
    }
    .account-row { gap: 8px 12px; }
    .account-identity {
        display: inline-flex;
        align-items: center;
        flex-wrap: wrap;
        gap: 7px;
        font-size: 0.875rem;
    }
    .status-dot {
        width: 8px;
        height: 8px;
        border-radius: 999px;
        flex: none;
        background: var(--content-muted);
    }
    .status-dot.online { background: var(--success); }
    .status-dot.warn { background: var(--warning, #d97706); }
    .account-email { font-size: 0.8125rem; color: var(--content-muted); }
    .compact-btn { min-height: 34px; padding: 6px 12px; font-size: 0.8125rem; }
    .traffic-meter { display: flex; flex-direction: column; gap: 6px; }
    .traffic-head {
        display: flex;
        align-items: baseline;
        justify-content: space-between;
        flex-wrap: wrap;
        gap: 6px;
        font-size: 0.8125rem;
        color: var(--content-muted);
    }
    .traffic-value { color: var(--content); font-variant-numeric: tabular-nums; }
    .traffic-bar {
        width: 100%;
        height: 6px;
        border-radius: 999px;
        background: color-mix(in srgb, var(--content) 10%, transparent);
        overflow: hidden;
    }
    .traffic-bar-fill {
        display: block;
        height: 100%;
        border-radius: 999px;
        background: var(--accent, var(--content));
        transition: width 220ms ease;
    }
    .traffic-bar-fill.warn { background: var(--warning, #d97706); }
    .traffic-bar-fill.danger { background: var(--danger-button-text); }
    .traffic-meta {
        display: flex;
        align-items: center;
        justify-content: space-between;
        flex-wrap: wrap;
        gap: 4px 12px;
        font-size: 0.78125rem;
        color: var(--content-muted);
        font-variant-numeric: tabular-nums;
    }
    .role-card-title { font-size: 0.9375rem; line-height: 1.35; }
    .role-card-desc { font-size: 0.84375rem; color: var(--content-muted); line-height: 1.45; }
    .card-heading-row { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
    .step-strip {
        list-style: none;
        margin: 0;
        padding: 10px 12px;
        border-radius: var(--field-radius);
        background: color-mix(in srgb, var(--content) 4%, var(--surface));
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        gap: 8px 16px;
    }
    .step-strip li {
        display: inline-flex;
        align-items: center;
        gap: 7px;
        font-size: 0.84375rem;
        font-weight: 500;
        color: var(--content);
    }
    .step-num {
        display: inline-flex;
        align-items: center;
        justify-content: center;
        width: 20px;
        height: 20px;
        flex: none;
        border-radius: 999px;
        font-size: 0.75rem;
        font-weight: 700;
        font-variant-numeric: tabular-nums;
        background: color-mix(in srgb, var(--accent, var(--content)) 14%, transparent);
        color: var(--accent, var(--content));
    }
    .flow { display: grid; gap: 10px; padding: 4px 0; }
    .direction-heading {
        display: grid;
        grid-template-columns: minmax(0, max-content) max-content minmax(0, max-content);
        align-items: center;
        gap: 10px;
        font-size: 1rem;
    }
    .direction-heading > span {
        display: inline-flex;
        align-items: center;
        gap: 7px;
        min-width: 0;
        padding: 5px 11px;
        border-radius: 999px;
        background: var(--group-bg);
        border: 1px solid var(--hairline);
        font-size: 0.9375rem;
        font-weight: 600;
    }
    .flow .arrow { color: var(--content-muted); }
    .flow .arrow:dir(rtl) { scale: -1 1; }
    .host-field { display: grid; gap: 8px; }
    .host-field input { font-family: var(--font-code); }
    .invalid { color: var(--danger-button-text); }
    .warning { padding: 10px 12px; border-radius: var(--field-radius); background: var(--row-selected); }
    .mobile-pair { display: flex; gap: 22px; align-items: center; }
    .mobile-pair time { color: var(--content-muted); font-size: .875rem; }
    .mobile-pair img {
        flex: none;
        width: 304px;
        max-width: 100%;
        height: auto;
        aspect-ratio: 1;
        background: white;
        border-radius: 10px;
        image-rendering: pixelated;
    }
    fieldset { padding: 0; border: 0; }
    .field { display: grid; grid-template-columns: minmax(140px, 30%) 1fr; gap: 16px; align-items: center; }
    .field > span, .guide, dt { font-weight: 600; }
    input:not([role='switch']), select { width: 100%; font-size: 1rem; min-height: 42px; min-width: 0; }
    .relay-switch {
        display: grid;
        grid-template-columns: minmax(0, 1fr) auto;
        align-items: center;
        gap: 12px;
        min-height: 44px;
        cursor: pointer;
    }
    .relay-switch:has(input:disabled) { cursor: not-allowed; }
    .options, .room, .command { border-top: 1px solid var(--row-divider); }
    .room { padding-top: 14px; }
    .room > :first-child { flex: none; }
    .room code { flex: 1 1 10rem; }
    .card.advanced { padding-block: 0; }
    .advanced > .stack, .options[open] > .stack { padding-bottom: 16px; }
    summary {
        display: flex;
        width: 100%;
        gap: 14px;
        align-items: center;
        justify-content: space-between;
        padding: 14px 0;
        cursor: pointer;
        list-style: none;
        font-weight: 550;
        min-height: 48px;
    }
    summary::-webkit-details-marker { display: none; }
    summary::after {
        content: ''; flex: none; width: 14px; height: 14px; background: var(--content-muted);
        mask: url("../../../../../assets/icons/chevron.svg") center / contain no-repeat;
        transition: transform var(--motion-fast) ease;
    }
    summary:dir(rtl)::after { scale: -1 1; }
    details[open] > summary::after { transform: rotate(90deg); }
    .options > summary { padding-bottom: 6px; }
    .options[open] > summary { padding-bottom: 16px; }
    .badge {
        display: inline-flex;
        align-items: center;
        font-size: .875rem;
        background: var(--panel);
        color: var(--content);
        padding: 4px 10px;
        border-radius: 16px;
    }
    .badge.paired, .success { color: color-mix(in srgb, var(--success) 60%, var(--content)); }
    .badge.paired { background: color-mix(in srgb, var(--success) 12%, var(--surface)); }
    .sensitive, .error { border-radius: 10px; padding: 12px 14px; background: var(--danger-bg); color: var(--content); }
    .error { color: var(--danger-button-text); }
    .records ul { list-style: none; padding: 0; }
    .records li { padding: 12px 0; }
    .records li + li { border-top: 1px solid var(--row-divider); }
    .records li:first-child { padding-top: 0; }
    .records li:last-child { padding-bottom: 0; }
    .device > div { display: grid; gap: 2px; }
    .device > div span { color: var(--muted); font-size: .875rem; }
    dl { display: grid; grid-template-columns: fit-content(34%) minmax(0, 1fr); gap: 12px 20px; align-items: center; }
    dl.paired-access {
        display: flex;
        flex-wrap: wrap;
        gap: 4px 16px;
        justify-content: space-between;
        align-items: baseline;
    }
    .paired-access dd { color: var(--content-muted); }
    .session-actions { gap: 0; }
    .session-actions details[open] { padding-bottom: 14px; }
    .session-actions button.danger {
        width: 100%;
        justify-content: flex-start;
        text-align: start;
        min-height: 48px;
        padding: 10px 0;
        font-size: inherit;
        color: var(--danger-button-text);
        background: transparent;
        border: 0;
        border-top: 1px solid var(--row-divider);
        border-radius: 0;
        box-shadow: none;
    }
    dl.credentials, .command code { background: var(--input-bg); padding: 14px; border-radius: var(--field-radius); }
    code { display: block; font: 0.9375rem/1.5 var(--font-code); white-space: pre-wrap; user-select: all; overflow-wrap: anywhere; color: var(--content); }
    code.digits { font-weight: 700; font-size: 1.45rem; letter-spacing: 0.12em; color: var(--highlight); }
    .fingerprint { word-break: break-all; }
    .timer { font-variant-numeric: tabular-nums; }
    .sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
    @media (hover:hover) {
        .computer-chats:hover:not(:active) { background: color-mix(in srgb, var(--content) 4%, var(--group-bg)); }
        summary:hover::after { color: var(--content); }
        .session-actions button.danger:not(:disabled):hover { background: var(--row-hover); }
    }
    .session-actions button.danger:not(:disabled):active { background: var(--danger-active-bg); }
    @container (max-width: 640px) {
        nav { padding: 9px 12px; }
        nav .tabs { width: 100%; border-radius: var(--panel-radius); }
        .body { padding: 16px 12px; gap: 16px; }
        nav .tabs button {
            min-height: 58px;
            flex: 1 1 0;
            flex-direction: column;
            gap: 4px;
            padding: 7px 5px;
            border-radius: var(--field-radius);
        }
        nav .compact { display: block; font-size: 0.8125rem; line-height: 1.25; }
        nav .label { display: none; }
        .direction-heading { gap: 8px; font-size: 0.9375rem; }
        .direction-heading > span { gap: 5px; padding: 4px 9px; font-size: 0.875rem; }
        button, .button { min-height: 44px; }
        .mobile-pair { flex-direction: column; gap: 12px; }
        .mobile-pair > .stack { width: 100%; }
        .stack > button, .stack > a { align-self: stretch; }
        .field, dl { grid-template-columns: minmax(0, 1fr); gap: 6px; }
        dd + dt { margin-top: 6px; }
        .device { gap: 6px; }
        .records li > .device { flex-basis: 9rem; }
        code.digits { font-size: 1.35rem; }
    }
    @media (max-width: 760px) {
        .standalone nav { padding: 0 var(--mobile-gutter, 16px); }
        .standalone nav .tabs {
            width: 100%; background: transparent; padding: 0; border: 0; gap: 0; box-shadow: none;
            border-radius: 0; border-bottom: 1px solid var(--hairline);
        }
        .standalone nav .tabs button {
            min-height: 44px; padding: 6px 3px;
            border: 0; border-radius: 8px; background: transparent; box-shadow: none;
            color: var(--content-muted); font-size: .8125rem; font-weight: 550; text-wrap: balance;
        }
        .standalone nav .tabs button[aria-pressed='true'] { color: var(--content); }
        .standalone nav .tabs button svg { display: none; }
        .standalone nav .compact { display: inline; }
        .standalone nav .label { display: none; }
        .standalone .body { padding: 16px var(--mobile-gutter, 16px); gap: 16px; }
        .standalone .hint { color: var(--content-muted); }
        .standalone .computer-chats { transition: background-color var(--motion-base) ease, transform var(--motion-fast) ease; }
        .standalone .computer-chats:active { transform: scale(.988); }
        .standalone .flow { gap: 6px; text-wrap: pretty; }
        .standalone .direct-action { display: grid; grid-template-columns: minmax(0, 1fr); }
        .standalone .direct-action .primary { width: 100%; }
        .standalone .direct-action p { text-wrap: pretty; }
        .standalone .body > :is(.flow, .card) { animation: connectionPaneIn var(--motion-base) ease-out; }
    }
    @media (min-width: 520px) and (max-width: 760px) and (max-height: 460px) {
        .standalone .body { padding-top: 8px; }
        .standalone .computer-chats { padding-block: 10px; }
    }
</style>
