<script module lang="ts">
    import type { WorkerSettings, Channel } from '../lib/messagingSettings';

    let cachedSettings: WorkerSettings | undefined;
    let cachedChannels: Channel[] = [];
    let cachedChannelsLoaded = false;
</script>

<script lang="ts">
    import { workspaceBeforeUnload, workspaceDialog, workspacePageApi } from '../lib/workspacePageLocation';
    const api = workspacePageApi(unscopedApi);
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    import { copyTextToClipboard } from '../lib/clipboard';
    const ownDialog = workspaceDialog();
    import { onMount, tick } from 'svelte';
    import { api as unscopedApi } from '../lib/api';
    import { locale, t } from '../lib/i18n';
    import { latestRequest } from '../lib/latestRequest';
    import { resultTime } from '../lib/results';
    import { workerSnapshot, workerDraft, workerPayload, channelsSnapshot, channelDraft, channelPayload, channelReceipt, callbackURL, messagingErrorKey, providerFields, channelKinds, isNativeImKind } from '../lib/messagingSettings';
    import type { WorkerDraft, ChannelDraft, ChannelAccessConfig, PairingCodeRecord } from '../lib/messagingSettings';
    import ConfirmationDialog from './ConfirmationDialog.svelte';

    let confirmation: ConfirmationDialog, dialog: HTMLDialogElement;
    let settings = $state<WorkerSettings | undefined>(cachedSettings), draft = $state<WorkerDraft | undefined>(cachedSettings ? workerDraft(cachedSettings) : undefined);
    let token = $state('');
    let clearToken = $state(false);
    let workerError = $state(''), connectionError = $state(''), editorError = $state('');
    let workerNotice = $state(''), connectionNotice = $state('');
    let workerLoading = $state(false), channelsLoading = $state(false), saving = $state(false), confirming = $state(false);
    let testingId = $state('');
    let channels = $state<Channel[]>(cachedChannels), channelsLoaded = $state(cachedChannelsLoaded);
    let editing = $state<ChannelDraft>(), baseline = $state<Channel>();
    let wizardStep = $state<1 | 2 | 3 | 4>(1);
    let wizardChecklist = $state<Record<string, boolean>>({});
    let wizardCreatedChannel = $state<Channel | undefined>(undefined);
    let channelSecret = $state('');
    let accessOpenDm = $state(false);
    let accessAllowedUsersText = $state('');
    let pendingPairings = $state<PairingCodeRecord[]>([]);
    let qrLoading = $state(false);
    let qrCodeUrl = $state('');
    let qrStatusKey = $state('');
    let qrCopyNotice = $state('');
    let savedDraft = $state('');
    let copyNotice = $state('');
    let workerUncertain = $state(false);
    let disposed = false, workerVersion = 0, channelsVersion = 0, editorVersion = 0;

    const workerRead = latestRequest<WorkerSettings>(), channelsRead = latestRequest<Channel[]>();
    const busy = $derived(saving || confirming);
    const wizardMode = $derived(!!editing && !baseline);
    const workerDirty = $derived(!!draft && !!settings && (JSON.stringify(draft) !== JSON.stringify(workerDraft(settings)) || !!token || clearToken));
    const editorDirty = $derived(!!editing && (!wizardMode || wizardStep !== 4) && (JSON.stringify(editing) !== savedDraft || !!channelSecret.trim()));
    const callback = $derived(callbackURL(settings, editing));

    const commonFields = ['connection_id', 'display_name', 'account_id', 'credential_ref', 'webhook_secret_ref', 'verify_token_ref'] as const;
    const nativeCommonFields = ['connection_id', 'display_name'] as const;
    const workerFields = ['turn_timeout_seconds', 'poll_seconds', 'project_root'] as const;
    const quickPlatforms = [
        { kind: 'telegram', labelKey: 'messaging.provider.telegram', tagKey: 'messaging.tag.telegram', accent: 'tg' },
        { kind: 'feishu', labelKey: 'messaging.provider.feishu', tagKey: 'messaging.tag.feishu', accent: 'fs' },
        { kind: 'weixin', labelKey: 'messaging.provider.weixin', tagKey: 'messaging.tag.weixin', accent: 'wx' },
    ] as const;
    const wizardPlatforms = [
        { kind: 'telegram', labelKey: 'messaging.provider.telegram', accent: 'tg', transportKey: 'messaging.transport.longPoll', timeKey: 'messaging.wizard.time.2min', summaryKey: 'messaging.wizard.summary.telegram' },
        { kind: 'feishu', labelKey: 'messaging.provider.feishu', accent: 'fs', transportKey: 'messaging.transport.webSocket', timeKey: 'messaging.wizard.time.3min', summaryKey: 'messaging.wizard.summary.feishu' },
        { kind: 'lark', labelKey: 'messaging.provider.lark', accent: 'lk', transportKey: 'messaging.transport.webSocket', timeKey: 'messaging.wizard.time.3min', summaryKey: 'messaging.wizard.summary.lark' },
        { kind: 'weixin', labelKey: 'messaging.provider.weixin', accent: 'wx', transportKey: 'messaging.transport.ilinkQr', timeKey: 'messaging.wizard.time.1min', summaryKey: 'messaging.wizard.summary.weixin' },
    ] as const;
    const wizardSteps = [
        { step: 1 as const, key: 'messaging.wizard.step1' },
        { step: 2 as const, key: 'messaging.wizard.step2' },
        { step: 3 as const, key: 'messaging.wizard.step3' },
        { step: 4 as const, key: 'messaging.wizard.step4' },
    ] as const;

    function providerName(kind: string) {
        if (['telegram', 'whatsapp', 'wechat_official', 'we_com', 'feishu', 'lark', 'weixin'].includes(kind)) {
            return t($locale, `messaging.provider.${kind}`);
        }
        return kind;
    }
    function providerAccent(kind: string): 'tg' | 'fs' | 'lk' | 'wx' | 'other' {
        if (kind === 'telegram') return 'tg';
        if (kind === 'feishu') return 'fs';
        if (kind === 'lark') return 'lk';
        if (kind === 'weixin' || kind === 'wechat_official' || kind === 'we_com') return 'wx';
        return 'other';
    }
    function externalConsoleLink(kind: string): { url: string; labelKey: string } | null {
        if (kind === 'telegram') return { url: 'https://t.me/BotFather', labelKey: 'messaging.wizard.openBotFather' };
        if (kind === 'feishu') return { url: 'https://open.feishu.cn/app', labelKey: 'messaging.wizard.openFeishuConsole' };
        if (kind === 'lark') return { url: 'https://open.larksuite.com/app', labelKey: 'messaging.wizard.openLarkConsole' };
        return null;
    }
    function wizardChecklistKeys(kind: string): readonly string[] {
        if (kind === 'telegram') return ['messaging.wizard.check.telegram.1', 'messaging.wizard.check.telegram.2'];
        if (kind === 'feishu' || kind === 'lark') return ['messaging.wizard.check.feishu.1', 'messaging.wizard.check.feishu.2', 'messaging.wizard.check.feishu.3'];
        if (kind === 'weixin') return ['messaging.wizard.check.weixin.1', 'messaging.wizard.check.weixin.2'];
        return [];
    }
    function selectWizardPlatform(kind: string) {
        if (editing?.kind === kind) return;
        editing = defaultChannelDraft(kind);
        savedDraft = JSON.stringify(editing);
        channelSecret = '';
        qrCodeUrl = '';
        qrStatusKey = '';
        qrCopyNotice = '';
        wizardChecklist = {};
        editorError = '';
    }
    const telegramTokenState = $derived.by(() => {
        const val = channelSecret.trim();
        if (!val) return 'empty' as const;
        return val.includes(':') && val.length >= 16 ? ('valid' as const) : ('warn' as const);
    });
    const feishuAppIdState = $derived.by(() => {
        const raw = editing?.provider_config?.app_id;
        const val = typeof raw === 'string' ? raw.trim() : '';
        if (!val) return 'empty' as const;
        return val.startsWith('cli_') && val.length >= 8 ? ('valid' as const) : ('warn' as const);
    });
    const wizardCanSave = $derived.by(() => {
        if (!editing || saving) return false;
        if (!editing.connection_id.trim()) return false;
        if (editing.kind === 'telegram') return channelSecret.trim().length > 0;
        if (editing.kind === 'feishu' || editing.kind === 'lark') {
            const appId = typeof editing.provider_config.app_id === 'string' ? editing.provider_config.app_id.trim() : '';
            return appId.length > 0 && channelSecret.trim().length > 0;
        }
        return true;
    });
    const wizardChecklistCount = $derived.by(() => {
        if (!editing) return { checked: 0, total: 0 };
        const keys = wizardChecklistKeys(editing.kind);
        return { checked: keys.filter(k => wizardChecklist[k]).length, total: keys.length };
    });
    function providerTransportBadge(kind: string): string {
        if (kind === 'telegram') return t($locale, 'messaging.transport.longPoll');
        if (kind === 'feishu' || kind === 'lark') return t($locale, 'messaging.transport.webSocket');
        if (kind === 'weixin') return t($locale, 'messaging.transport.ilinkQr');
        return t($locale, 'messaging.transport.webhook');
    }
    function setupGuideSteps(kind: string): readonly string[] {
        if (kind === 'telegram') return ['messaging.guide.telegram.step1', 'messaging.guide.telegram.step2', 'messaging.guide.telegram.step3'];
        if (kind === 'feishu') return ['messaging.guide.feishu.step1', 'messaging.guide.feishu.step2', 'messaging.guide.feishu.step3'];
        if (kind === 'lark') return ['messaging.guide.lark.step1', 'messaging.guide.feishu.step2', 'messaging.guide.feishu.step3'];
        if (kind === 'weixin') return ['messaging.guide.weixin.step1', 'messaging.guide.weixin.step2', 'messaging.guide.weixin.step3'];
        return [];
    }
    function secretLabelKey(kind: string): string {
        if (kind === 'telegram') return 'messaging.secretInput.telegram';
        if (kind === 'feishu' || kind === 'lark') return 'messaging.secretInput.feishu';
        return 'messaging.secretInput';
    }
    function secretPlaceholder(kind: string, hasSavedSecret?: boolean): string {
        if (hasSavedSecret) return t($locale, 'messaging.secretSaved');
        if (kind === 'telegram') return t($locale, 'messaging.secretPlaceholder.telegram');
        if (kind === 'feishu' || kind === 'lark') return t($locale, 'messaging.secretPlaceholder.feishu');
        return '';
    }
    function statusTone(channel: Channel): 'ok' | 'warn' | 'off' {
        if (!channel.enabled) return 'off';
        if (channel.state === 'connected' || channel.state === 'ready') return 'ok';
        return 'warn';
    }
    function defaultChannelDraft(kind: string): ChannelDraft {
        const d = channelDraft(undefined, kind);
        const suffix = Math.random().toString(36).slice(2, 6);
        d.connection_id = `${kind}_${suffix}`;
        d.display_name = ['telegram', 'feishu', 'lark', 'weixin'].includes(kind) ? t($locale, `messaging.defaultName.${kind}`) : '';
        d.enabled = true;
        if (kind === 'feishu') d.provider_config = { domain: 'https://open.feishu.cn' };
        if (kind === 'lark') d.provider_config = { domain: 'https://open.larksuite.com' };
        if (kind === 'weixin') d.provider_config = { base_url: 'https://ilinkai.weixin.qq.com' };
        return d;
    }

    async function copyCallback() {
        const value = callback, version = editorVersion; if (!value) return;
        const ok = await copyTextToClipboard(value);
        if (!disposed && version === editorVersion && value === callback) {
            copyNotice = ok ? 'shell.login.copied' : 'messaging.copyFailed';
        }
    }
    async function copyQrLink() {
        if (!qrCodeUrl) return;
        const ok = await copyTextToClipboard(qrCodeUrl);
        if (!disposed) qrCopyNotice = ok ? 'shell.login.copied' : 'messaging.copyFailed';
    }

    async function loadChannelAccess(channelId: string, version: number) {
        try {
            const res = await api<{ config?: ChannelAccessConfig; pending_pairings?: PairingCodeRecord[] }>(`/api/messaging-channels/${encodeURIComponent(channelId)}/access`);
            if (disposed || version !== editorVersion) return;
            const cfg = res?.config;
            accessOpenDm = Boolean(cfg?.open_dm);
            accessAllowedUsersText = Array.isArray(cfg?.allowed_users) ? cfg.allowed_users.join(', ') : '';
            pendingPairings = Array.isArray(res?.pending_pairings) ? res.pending_pairings : [];
            if (editing && cfg) {
                if (cfg.feishu_app_id && !editing.provider_config.app_id) editing.provider_config.app_id = cfg.feishu_app_id;
                if (cfg.feishu_domain && !editing.provider_config.domain) editing.provider_config.domain = cfg.feishu_domain;
                if (cfg.weixin_base_url && !editing.provider_config.base_url) editing.provider_config.base_url = cfg.weixin_base_url;
                savedDraft = JSON.stringify(editing);
            }
        } catch {
            if (!disposed && version === editorVersion) {
                accessOpenDm = false; accessAllowedUsersText = ''; pendingPairings = [];
            }
        }
    }
    async function approvePairing(code: string) {
        if (!editing?.connection_id || busy) return;
        const version = editorVersion;
        try {
            await api(`/api/messaging-channels/${encodeURIComponent(editing.connection_id)}/pairing/approve`, {
                method: 'POST',
                body: JSON.stringify({ code }),
            });
            if (!disposed && version === editorVersion) {
                await loadChannelAccess(editing.connection_id, version);
            }
        } catch (cause) {
            if (!disposed && version === editorVersion) editorError = messagingErrorKey(cause);
        }
    }
    async function startWeixinQr() {
        if (!editing || qrLoading) return;
        const connId = editing.connection_id.trim();
        if (!/^[A-Za-z0-9._-]+$/.test(connId)) { editorError = 'messaging.invalidIdentity'; return; }
        const version = editorVersion;
        qrLoading = true; qrCodeUrl = ''; qrStatusKey = ''; qrCopyNotice = ''; editorError = '';
        try {
            const baseUrl = typeof editing.provider_config.base_url === 'string' ? editing.provider_config.base_url.trim() : '';
            const res = await api<{ qr?: { qrcode?: string; qrcode_img_content?: string; base_url?: string } }>(`/api/messaging-channels/${encodeURIComponent(connId)}/weixin/qr`, {
                method: 'POST',
                body: JSON.stringify(baseUrl ? { base_url: baseUrl } : {}),
            });
            const qrcode = res?.qr?.qrcode ?? '';
            qrCodeUrl = res?.qr?.qrcode_img_content ?? '';
            if (!qrcode || disposed || version !== editorVersion) return;
            qrStatusKey = 'messaging.weixinQrWaiting';
            let pollBase = res?.qr?.base_url ?? baseUrl;
            for (let i = 0; i < 12; i++) {
                if (disposed || version !== editorVersion) return;
                const q = new URLSearchParams({ qrcode });
                if (pollBase) q.set('base_url', pollBase);
                const st = await api<{ status?: { status?: string; confirmed?: boolean; redirect_host?: string } }>(`/api/messaging-channels/${encodeURIComponent(connId)}/weixin/qr/status?${q.toString()}`);
                if (disposed || version !== editorVersion) return;
                const code = st?.status?.status ?? 'wait';
                if (code === 'scaned_but_redirect' && st?.status?.redirect_host) {
                    const host = st.status.redirect_host;
                    pollBase = host.startsWith('http') ? host : `https://${host}`;
                    continue;
                }
                if (st?.status?.confirmed || code === 'confirmed') {
                    qrStatusKey = 'messaging.weixinQrConfirmed';
                    if (wizardMode) {
                        await saveWizardChannel();
                    } else {
                        await loadChannelAccess(connId, version);
                    }
                    return;
                }
                if (code === 'expired') {
                    qrStatusKey = 'messaging.weixinQrExpired';
                    return;
                }
            }
            qrStatusKey = 'messaging.weixinQrExpired';
        } catch (cause) {
            if (!disposed && version === editorVersion) editorError = messagingErrorKey(cause);
        } finally {
            if (!disposed && version === editorVersion) qrLoading = false;
        }
    }

    async function loadWorker() {
        const version = ++workerVersion; workerLoading = true;
        try {
            const value = await workerRead.run(async signal => workerSnapshot(await api('/api/messaging-channel-worker', { signal })));
            if (value && !disposed) {
                settings = value; draft = workerDraft(value); token = ''; clearToken = false; workerError = ''; workerUncertain = false;
                cachedSettings = value;
            }
        } catch (cause) { if (!disposed && version === workerVersion) workerError = messagingErrorKey(cause); }
        finally { if (!disposed && version === workerVersion) workerLoading = false; }
    }
    async function loadChannels() {
        if ((workerLoading && !settings) || workerUncertain) return;
        if (connectionNotice === 'messaging.setupRequired') connectionNotice = '';
        const version = ++channelsVersion; channelsLoading = true;
        try {
            const value = await channelsRead.run(async signal => channelsSnapshot(await api('/api/messaging-channels', { signal })));
            if (value && !disposed) {
                channels = value; channelsLoaded = true; connectionError = '';
                cachedChannels = value; cachedChannelsLoaded = true;
            }
        } catch (cause) { if (!disposed && version === channelsVersion) connectionError = messagingErrorKey(cause) === 'messaging.authError' ? 'messaging.authError' : 'messaging.loadError'; }
        finally { if (!disposed && version === channelsVersion) channelsLoading = false; }
    }
    async function confirmDiscard() {
        confirming = true;
        const approved = await confirmation.ask({ title: t($locale, 'models.discard'), description: t($locale, 'messaging.reloadHint'), confirmLabel: t($locale, 'models.discard'), destructive: true });
        confirming = false; return approved && !disposed;
    }
    async function reloadWorker() {
        if (busy || editing) return; if (workerDirty && !await confirmDiscard()) return;
        workerUncertain = true; channelsRead.cancel(); ++channelsVersion; channelsLoading = false;
        await loadWorker(); if (!disposed && !workerUncertain) await loadChannels();
    }
    onMount(() => { void loadWorker().then(() => { if (!disposed) return loadChannels(); }); return () => { disposed = true; ++editorVersion; workerRead.cancel(); channelsRead.cancel(); token = ''; }; });
    async function saveWorker(event: SubmitEvent) {
        event.preventDefault(); if (busy || editing || !settings || !draft) return;
        let payload;
        try { payload = workerPayload(draft, settings, token, clearToken); } catch (cause) { workerError = messagingErrorKey(cause); return; }
        saving = true; workerError = ''; workerNotice = ''; workerRead.cancel(); channelsRead.cancel(); ++workerVersion; ++channelsVersion; workerLoading = false; channelsLoading = false;
        try {
            const value = workerSnapshot(await api('/api/messaging-channel-worker', { method: 'PUT', body: JSON.stringify(payload) }));
            if (!disposed) {
                settings = value; draft = workerDraft(value); token = ''; clearToken = false;
                cachedSettings = value;
                workerNotice = 'messaging.saved'; workerUncertain = false;
                await loadChannels();
            }
        } catch (cause) { if (!disposed) workerError = messagingErrorKey(cause); }
        finally { if (!disposed) saving = false; }
    }
    async function open(channel?: Channel, preferredKind?: string) {
        if (busy || editing || (workerLoading && !settings) || workerUncertain) return;
        const snapshot = channel ? $state.snapshot(channel) : undefined;
        baseline = snapshot ? structuredClone(snapshot) : undefined;
        editing = snapshot ? channelDraft(snapshot) : defaultChannelDraft(preferredKind ?? 'telegram');
        savedDraft = JSON.stringify(editing);
        wizardStep = snapshot ? 1 : (preferredKind ? 2 : 1);
        wizardChecklist = {};
        wizardCreatedChannel = undefined;
        channelSecret = ''; accessOpenDm = false; accessAllowedUsersText = ''; pendingPairings = []; qrLoading = false; qrCodeUrl = ''; qrStatusKey = ''; qrCopyNotice = '';
        editorError = ''; connectionNotice = ''; copyNotice = '';
        const version = ++editorVersion;
        await tick(); if (!disposed) dialog.showModal();
        if (snapshot?.connection_id) void loadChannelAccess(snapshot.connection_id, version);
    }
    function resetWizardForAnother() {
        if (busy) return;
        baseline = undefined;
        editing = defaultChannelDraft('telegram');
        savedDraft = JSON.stringify(editing);
        wizardStep = 1;
        wizardChecklist = {};
        wizardCreatedChannel = undefined;
        channelSecret = '';
        accessOpenDm = false;
        accessAllowedUsersText = '';
        pendingPairings = [];
        qrLoading = false;
        qrCodeUrl = '';
        qrStatusKey = '';
        qrCopyNotice = '';
        editorError = '';
        copyNotice = '';
        ++editorVersion;
    }
    async function close(event?: Event) {
        event?.preventDefault(); if (busy) return;
        const version = editorVersion;
        if (editorDirty && !await confirmDiscard()) return;
        if (disposed || editorVersion !== version) return;
        dialog.close(); editing = undefined; baseline = undefined; wizardCreatedChannel = undefined; wizardChecklist = {}; wizardStep = 1; channelSecret = ''; qrCodeUrl = ''; qrStatusKey = ''; ++editorVersion;
    }
    async function saveWizardChannel(event?: SubmitEvent) {
        event?.preventDefault();
        if (busy || !editing) return;
        const draftSnapshot = $state.snapshot(editing);
        draftSnapshot.enabled = true;
        let payload;
        try { payload = channelPayload(draftSnapshot, undefined, channelSecret); } catch (cause) { editorError = messagingErrorKey(cause); return; }
        saving = true; editorError = ''; channelsRead.cancel(); ++channelsVersion; channelsLoading = false;
        try {
            const receipt = channelReceipt(await api('/api/messaging-channels', { method: 'PUT', body: JSON.stringify(payload) }), payload);
            if (isNativeImKind(payload.kind)) {
                const allowedUsers = accessAllowedUsersText.split(/[\s,]+/).map(s => s.trim()).filter(Boolean);
                const pc = payload.provider_config;
                await api(`/api/messaging-channels/${encodeURIComponent(payload.connection_id)}/access`, {
                    method: 'PUT',
                    body: JSON.stringify({
                        open_dm: accessOpenDm,
                        allowed_users: allowedUsers,
                        ...(typeof pc.app_id === 'string' && pc.app_id.trim() ? { feishu_app_id: pc.app_id.trim() } : {}),
                        ...(typeof pc.domain === 'string' && pc.domain.trim() ? { feishu_domain: pc.domain.trim() } : {}),
                        ...(typeof pc.base_url === 'string' && pc.base_url.trim() ? { weixin_base_url: pc.base_url.trim() } : {}),
                    }),
                });
            }
            if (disposed) return;
            channels = channels.some(channel => channel.connection_id === receipt.connection_id)
                ? channels.map(channel => channel.connection_id === receipt.connection_id ? receipt : channel)
                : [...channels, receipt];
            cachedChannels = channels;
            wizardCreatedChannel = receipt;
            savedDraft = JSON.stringify(editing);
            channelSecret = '';
            connectionNotice = 'messaging.saved';
            wizardStep = 4;
            void loadChannels();
        } catch (cause) {
            if (!disposed) editorError = messagingErrorKey(cause);
        } finally {
            if (!disposed) saving = false;
        }
    }
    async function saveChannel(event: SubmitEvent) {
        event.preventDefault(); if (busy || !editing) return;
        let payload;
        try { payload = channelPayload($state.snapshot(editing), baseline ? $state.snapshot(baseline) : undefined, channelSecret); } catch (cause) { editorError = messagingErrorKey(cause); return; }
        const version = editorVersion;
        if (payload.enabled) {
            confirming = true;
            const approved = await confirmation.ask({ title: t($locale, 'messaging.apply'), description: t($locale, 'messaging.applyHint'), confirmLabel: t($locale, 'messaging.apply') });
            confirming = false; if (!approved || disposed || version !== editorVersion) return;
        }
        saving = true; editorError = ''; channelsRead.cancel(); ++channelsVersion; channelsLoading = false;
        try {
            const receipt = channelReceipt(await api('/api/messaging-channels', { method: 'PUT', body: JSON.stringify(payload) }), payload);
            if (isNativeImKind(payload.kind)) {
                const allowedUsers = accessAllowedUsersText.split(/[\s,]+/).map(s => s.trim()).filter(Boolean);
                const pc = payload.provider_config;
                await api(`/api/messaging-channels/${encodeURIComponent(payload.connection_id)}/access`, {
                    method: 'PUT',
                    body: JSON.stringify({
                        open_dm: accessOpenDm,
                        allowed_users: allowedUsers,
                        ...(typeof pc.app_id === 'string' && pc.app_id.trim() ? { feishu_app_id: pc.app_id.trim() } : {}),
                        ...(typeof pc.domain === 'string' && pc.domain.trim() ? { feishu_domain: pc.domain.trim() } : {}),
                        ...(typeof pc.base_url === 'string' && pc.base_url.trim() ? { weixin_base_url: pc.base_url.trim() } : {}),
                    }),
                });
            }
            if (disposed) return;
            channels = channels.some(channel => channel.connection_id === receipt.connection_id) ? channels.map(channel => channel.connection_id === receipt.connection_id ? receipt : channel) : [...channels, receipt];
            cachedChannels = channels;
            baseline = receipt; editing = channelDraft(receipt); savedDraft = JSON.stringify(editing); channelSecret = ''; connectionNotice = 'messaging.saved';
            dialog.close(); editing = undefined; baseline = undefined; ++editorVersion; await loadChannels();
        } catch (cause) { if (!disposed) editorError = messagingErrorKey(cause); }
        finally { if (!disposed) saving = false; }
    }
    async function deleteChannel() {
        if (busy || !baseline) return;
        const target = $state.snapshot(baseline);
        const version = editorVersion;
        confirming = true;
        const approved = await confirmation.ask({
            title: t($locale, 'messaging.deleteTitle'),
            description: t($locale, 'messaging.deleteBody', { name: target.display_name || target.connection_id }),
            confirmLabel: t($locale, 'messaging.delete'),
            destructive: true,
        });
        confirming = false;
        if (!approved || disposed || version !== editorVersion) return;
        saving = true; editorError = ''; channelsRead.cancel(); ++channelsVersion; channelsLoading = false;
        try {
            await api(`/api/messaging-channels/${encodeURIComponent(target.connection_id)}`, { method: 'DELETE' });
            if (disposed) return;
            channels = channels.filter(channel => channel.connection_id !== target.connection_id);
            cachedChannels = channels;
            connectionNotice = 'messaging.deleted';
            dialog.close(); editing = undefined; baseline = undefined; ++editorVersion;
            await loadChannels();
        } catch (cause) { if (!disposed) editorError = messagingErrorKey(cause); }
        finally { if (!disposed) saving = false; }
    }
    async function testChannel(channel: Channel) {
        if (busy || (workerLoading && !settings) || testingId) return;
        testingId = channel.connection_id;
        connectionError = '';
        connectionNotice = '';
        try {
            const result = await api<{ ok?: boolean }>(`/api/messaging-channels/${encodeURIComponent(channel.connection_id)}/test`, { method: 'POST', body: '{}' });
            if (disposed) return;
            if (result?.ok === false) connectionError = 'messaging.testFailed';
            else connectionNotice = 'messaging.testOk';
        } catch (cause) {
            if (!disposed) connectionError = messagingErrorKey(cause) === 'messaging.authError' ? 'messaging.authError' : 'messaging.testFailed';
        } finally {
            if (!disposed) testingId = '';
        }
    }
    const beforeUnload = workspaceBeforeUnload(() => Boolean(workerDirty || editorDirty || saving));
</script>

<svelte:window onbeforeunload={beforeUnload} />
<ConfirmationDialog bind:this={confirmation} />

<section class="card im-section" id="channels">
    <header class="im-header">
        <div>
            <h2>{t($locale, 'messaging.title')}</h2>
            <p class="muted">{t($locale, 'messaging.hint')}</p>
        </div>
        <div class="im-header-actions">
            <button type="button" disabled={busy || (channelsLoading && !channelsLoaded) || (workerLoading && !settings) || workerUncertain} onclick={loadChannels}>{t($locale, 'models.reload')}</button>
            <button type="button" class="primary" disabled={busy || (workerLoading && !settings) || workerUncertain} onclick={() => open()}>{t($locale, 'messaging.add')}</button>
        </div>
    </header>

    <div class="im-quick-block">
        <span class="im-eyebrow">{t($locale, 'messaging.quickConnect')}</span>
        <div class="im-quick-grid">
            {#each quickPlatforms as p (p.kind)}
                <button type="button" class="im-quick-card" disabled={busy || (workerLoading && !settings) || workerUncertain} onclick={() => open(undefined, p.kind)}>
                    <span class="im-icon-badge" data-accent={p.accent} aria-hidden="true">
                        {#if p.kind === 'telegram'}
                            <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m22 2-7 20-4-9-9-4Z"/><path d="M22 2 11 13"/></svg>
                        {:else if p.kind === 'feishu'}
                            <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M13 2 3 14h9l-1 8 10-12h-9l1-8z"/></svg>
                        {:else}
                            <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 11.5a8.38 8.38 0 0 1-.9 3.8 8.5 8.5 0 0 1-7.6 4.7 8.38 8.38 0 0 1-3.8-.9L3 21l1.9-5.7a8.38 8.38 0 0 1-.9-3.8 8.5 8.5 0 0 1 4.7-7.6 8.38 8.38 0 0 1 3.8-.9h.5a8.48 8.48 0 0 1 8 8v.5z"/></svg>
                        {/if}
                    </span>
                    <span class="im-quick-meta">
                        <strong>{t($locale, p.labelKey)}</strong>
                        <small>{t($locale, p.tagKey)}</small>
                    </span>
                    <span class="im-quick-plus" aria-hidden="true">+</span>
                </button>
            {/each}
        </div>
    </div>

    {#if channelsLoading && !channelsLoaded}<p role="status" class="muted">{t($locale, 'remote.loading')}</p>{/if}
    {#if connectionError}<p role="alert" class="error">{t($locale, connectionError)}</p>{/if}
    {#if connectionNotice}<p role="status" class="im-notice">{t($locale, connectionNotice)}</p>{/if}

    {#if channelsLoaded}
        <div class="im-channel-list">
            {#each channels as channel (channel.connection_id)}
                <article class="im-channel-card">
                    <div class="im-channel-main">
                        <span class="im-icon-badge" data-accent={providerAccent(channel.kind)} aria-hidden="true">
                            {#if channel.kind === 'telegram'}
                                <svg viewBox="0 0 24 24" width="17" height="17" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m22 2-7 20-4-9-9-4Z"/><path d="M22 2 11 13"/></svg>
                            {:else if channel.kind === 'feishu' || channel.kind === 'lark'}
                                <svg viewBox="0 0 24 24" width="17" height="17" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M13 2 3 14h9l-1 8 10-12h-9l1-8z"/></svg>
                            {:else}
                                <svg viewBox="0 0 24 24" width="17" height="17" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 11.5a8.38 8.38 0 0 1-.9 3.8 8.5 8.5 0 0 1-7.6 4.7 8.38 8.38 0 0 1-3.8-.9L3 21l1.9-5.7a8.38 8.38 0 0 1-.9-3.8 8.5 8.5 0 0 1 4.7-7.6 8.38 8.38 0 0 1 3.8-.9h.5a8.48 8.48 0 0 1 8 8v.5z"/></svg>
                            {/if}
                        </span>
                        <div class="im-channel-info">
                            <div class="im-channel-title-row">
                                <strong>{channel.display_name || channel.connection_id}</strong>
                                <span class="im-status-pill" data-tone={statusTone(channel)}>
                                    <span class="im-status-dot"></span>
                                    {channel.enabled ? ['connected','degraded','awaiting_verification','ready','disabled'].includes(channel.state) ? t($locale, `messaging.${channel.state}`) : channel.state : t($locale, 'remote.disabled')}
                                </span>
                                <span class="im-meta-pill">{providerTransportBadge(channel.kind)}</span>
                                {#if channel.has_webhook_secret}
                                    <span class="im-meta-pill">{t($locale, 'messaging.vaultProtected')}</span>
                                {/if}
                            </div>
                            <div class="im-channel-sub">
                                <span>{providerName(channel.kind)}</span>
                                <span aria-hidden="true">·</span>
                                <code>{channel.connection_id}</code>
                                {#if channel.last_received_at}
                                    <span aria-hidden="true">·</span>
                                    <span>{resultTime(channel.last_received_at, $locale)}</span>
                                {/if}
                            </div>
                        </div>
                    </div>
                    <div class="im-channel-actions">
                        <button type="button" disabled={busy || (workerLoading && !settings) || !!testingId} onclick={() => open(channel)}>{t($locale, 'messaging.configure')}</button>
                        <button type="button" disabled={busy || (workerLoading && !settings) || !!testingId} onclick={() => void testChannel(channel)}>{t($locale, testingId === channel.connection_id ? 'messaging.testing' : 'messaging.test')}</button>
                    </div>
                </article>
            {:else}
                <p class="muted im-empty">{t($locale, 'messaging.empty')}</p>
            {/each}
        </div>
    {/if}

    <details class="disclosure im-worker-disclosure" open={workerDirty || !!workerError}>
        <summary>{t($locale, 'messaging.worker')}</summary>
        <form onsubmit={saveWorker} aria-busy={(workerLoading && !settings) || saving}>
            <div class="row between"><span class="muted">{t($locale, 'messaging.workerHint')}</span><button type="button" disabled={busy || (workerLoading && !settings) || !!editing} onclick={reloadWorker}>{t($locale, 'models.reload')}</button></div>
            {#if workerLoading && !settings}<p role="status">{t($locale, 'remote.loading')}</p>{/if}
            {#if workerError}<p class="error" role="alert">{t($locale, workerError)}</p>{/if}
            {#if workerNotice}<p role="status">{t($locale, workerNotice)}</p>{/if}
            {#if draft && settings}<fieldset disabled={busy || (workerLoading && !settings) || !!editing}>
                <label class="toggle"><input type="checkbox" role="switch" bind:checked={draft.enabled} />{t($locale, 'messaging.enabled')}</label>
                <label>{t($locale, 'messaging.backend_url')}<input bind:value={draft.backend_url} placeholder="https://api.example.com" autocomplete="off" /></label>
                <label>{t($locale, 'messaging.token')}<input type="password" bind:value={token} disabled={clearToken} autocomplete="new-password" spellcheck="false" /></label>
                <label class="toggle"><input type="checkbox" role="switch" bind:checked={clearToken} onchange={() => { if (clearToken) token = ''; }} />{t($locale, 'messaging.clearToken')}</label>
                <p class="muted">{t($locale, settings.has_access_token ? 'messaging.tokenSaved' : 'messaging.tokenMissing')} · {t($locale, 'messaging.tokenHint')}</p>
                <label>{t($locale, 'messaging.execution_backend')}<select bind:value={draft.execution_backend}><option value={settings.execution_backend === 'nola-v2' ? 'nola-v2' : 'nola'}>Nola</option>{#if draft.execution_backend !== 'nola' && draft.execution_backend !== 'nola-v2'}<option value={draft.execution_backend}>{draft.execution_backend}</option>{/if}</select></label>
                <div class="fields">{#each workerFields as field}<label>{t($locale, `messaging.${field}`)}<input bind:value={draft[field]} inputmode={field === 'project_root' ? 'text' : 'numeric'} /></label>{/each}</div>
                <button type="submit" class="primary" disabled={!workerDirty}>{t($locale, saving ? 'models.saving' : 'models.save')}</button>
            </fieldset>{/if}
        </form>
    </details>
</section>

<dialog class="im-dialog" class:im-wizard-dialog={wizardMode} use:ownDialog use:dialogBackdropDismiss={() => { if (!busy) void close(); }} bind:this={dialog} oncancel={close} aria-labelledby="messaging-editor-title">
    {#if editing && wizardMode}
        <div class="im-wizard-shell">
            <header class="im-wizard-top">
                <div class="im-wizard-head-row">
                    <div>
                        <h2 id="messaging-editor-title">{t($locale, 'messaging.wizard.title')}</h2>
                        <p class="muted">{t($locale, 'messaging.wizard.subtitle')}</p>
                    </div>
                    <button type="button" class="im-close-btn" aria-label={t($locale, 'shell.cancel')} disabled={busy} onclick={() => close()}>✕</button>
                </div>

                <nav class="im-stepper" aria-label={t($locale, 'messaging.wizard.title')}>
                    {#each wizardSteps as item, idx (item.step)}
                        {@const completed = item.step < wizardStep || wizardStep === 4}
                        {@const active = item.step === wizardStep && wizardStep < 4}
                        {@const clickable = item.step < wizardStep && wizardStep < 4 && !busy}
                        {#if idx > 0}
                            <span class="im-step-line" class:done={item.step <= wizardStep} aria-hidden="true"></span>
                        {/if}
                        {#if clickable}
                            <button type="button" class="im-step-node" class:completed class:active onclick={() => { editorError = ''; wizardStep = item.step; }}>
                                <span class="im-step-dot" aria-hidden="true">
                                    <svg viewBox="0 0 16 16" width="12" height="12" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 8.5 6.5 11.5 12.5 4.5"/></svg>
                                </span>
                                <span class="im-step-label">{t($locale, item.key)}</span>
                            </button>
                        {:else}
                            <div class="im-step-node" class:completed class:active aria-current={active ? 'step' : undefined}>
                                <span class="im-step-dot" aria-hidden="true">
                                    {#if completed}
                                        <svg viewBox="0 0 16 16" width="12" height="12" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 8.5 6.5 11.5 12.5 4.5"/></svg>
                                    {:else}
                                        {item.step}
                                    {/if}
                                </span>
                                <span class="im-step-label">{t($locale, item.key)}</span>
                            </div>
                        {/if}
                    {/each}
                </nav>
            </header>

            <div class="im-wizard-body">
                {#if editorError}<p class="error" role="alert">{t($locale, editorError)}</p>{/if}

                {#if wizardStep === 1}
                    <div class="im-wizard-section-head">
                        <h3>{t($locale, 'messaging.wizard.step1Title')}</h3>
                        <p class="muted">{t($locale, 'messaging.wizard.step1Subtitle')}</p>
                    </div>
                    <div class="im-platform-grid">
                        {#each wizardPlatforms as p (p.kind)}
                            {@const selected = editing.kind === p.kind}
                            <button type="button" class="im-platform-card" class:selected aria-pressed={selected} onclick={() => selectWizardPlatform(p.kind)}>
                                <div class="im-platform-card-top">
                                    <span class="im-icon-badge im-icon-lg" data-accent={p.accent} aria-hidden="true">
                                        {#if p.kind === 'telegram'}
                                            <svg viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m22 2-7 20-4-9-9-4Z"/><path d="M22 2 11 13"/></svg>
                                        {:else if p.kind === 'feishu' || p.kind === 'lark'}
                                            <svg viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M13 2 3 14h9l-1 8 10-12h-9l1-8z"/></svg>
                                        {:else}
                                            <svg viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 11.5a8.38 8.38 0 0 1-.9 3.8 8.5 8.5 0 0 1-7.6 4.7 8.38 8.38 0 0 1-3.8-.9L3 21l1.9-5.7a8.38 8.38 0 0 1-.9-3.8 8.5 8.5 0 0 1 4.7-7.6 8.38 8.38 0 0 1 3.8-.9h.5a8.48 8.48 0 0 1 8 8v.5z"/></svg>
                                        {/if}
                                    </span>
                                    <span class="im-platform-check" class:visible={selected} aria-hidden="true">
                                        <svg viewBox="0 0 16 16" width="12" height="12" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 8.5 6.5 11.5 12.5 4.5"/></svg>
                                    </span>
                                </div>
                                <strong class="im-platform-name">{t($locale, p.labelKey)}</strong>
                                <div class="im-platform-badges">
                                    <span class="im-meta-pill">{t($locale, p.transportKey)}</span>
                                    <span class="im-meta-pill">{t($locale, p.timeKey)}</span>
                                </div>
                                <p class="im-platform-summary">{t($locale, p.summaryKey)}</p>
                            </button>
                        {/each}
                    </div>
                {:else if wizardStep === 2}
                    {@const extLink = externalConsoleLink(editing.kind)}
                    <div class="im-prep-banner">
                        <div class="im-prep-banner-left">
                            <span class="im-icon-badge" data-accent={providerAccent(editing.kind)} aria-hidden="true">
                                {#if editing.kind === 'telegram'}
                                    <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m22 2-7 20-4-9-9-4Z"/><path d="M22 2 11 13"/></svg>
                                {:else if editing.kind === 'feishu' || editing.kind === 'lark'}
                                    <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M13 2 3 14h9l-1 8 10-12h-9l1-8z"/></svg>
                                {:else}
                                    <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 11.5a8.38 8.38 0 0 1-.9 3.8 8.5 8.5 0 0 1-7.6 4.7 8.38 8.38 0 0 1-3.8-.9L3 21l1.9-5.7a8.38 8.38 0 0 1-.9-3.8 8.5 8.5 0 0 1 4.7-7.6 8.38 8.38 0 0 1 3.8-.9h.5a8.48 8.48 0 0 1 8 8v.5z"/></svg>
                                {/if}
                            </span>
                            <div>
                                <h3>{t($locale, 'messaging.wizard.step2Title', { platform: providerName(editing.kind) })}</h3>
                                <p class="muted">{providerTransportBadge(editing.kind)}</p>
                            </div>
                        </div>
                        {#if extLink}
                            <a class="im-ext-link" href={extLink.url} target="_blank" rel="noopener noreferrer">
                                <span>{t($locale, extLink.labelKey)}</span>
                                <svg viewBox="0 0 16 16" width="13" height="13" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M6 3h7v7"/><path d="M13 3 6 10"/><path d="M11 9v4H3V5h4"/></svg>
                            </a>
                        {:else}
                            <span class="im-meta-pill">{t($locale, 'messaging.wizard.weixinReadyHint')}</span>
                        {/if}
                    </div>

                    {#if setupGuideSteps(editing.kind).length > 0}
                        <section class="im-guide-card" aria-label={t($locale, 'messaging.guide.title')}>
                            <h4 class="im-card-title">{t($locale, 'messaging.guide.title')}</h4>
                            <ol class="im-guide-steps">
                                {#each setupGuideSteps(editing.kind) as stepKey, index (stepKey)}
                                    <li class="im-guide-step">
                                        <span class="im-step-badge" data-accent={providerAccent(editing.kind)} aria-hidden="true">{index + 1}</span>
                                        <span class="im-step-text">{t($locale, stepKey)}</span>
                                    </li>
                                {/each}
                            </ol>
                        </section>
                    {/if}

                    <section class="im-checklist-card">
                        <div class="im-checklist-head">
                            <h4 class="im-card-title">{t($locale, 'messaging.wizard.checklistTitle')}</h4>
                            <span class="im-checklist-count" class:all-done={wizardChecklistCount.total > 0 && wizardChecklistCount.checked === wizardChecklistCount.total}>
                                {wizardChecklistCount.checked} / {wizardChecklistCount.total}
                            </span>
                        </div>
                        <div class="im-checklist-items">
                            {#each wizardChecklistKeys(editing.kind) as checkKey (checkKey)}
                                <label class="im-check-item" class:checked={Boolean(wizardChecklist[checkKey])}>
                                    <input type="checkbox" checked={Boolean(wizardChecklist[checkKey])} onchange={e => { wizardChecklist = { ...wizardChecklist, [checkKey]: e.currentTarget.checked }; }} />
                                    <span class="im-check-box" aria-hidden="true">
                                        {#if wizardChecklist[checkKey]}
                                            <svg viewBox="0 0 16 16" width="11" height="11" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 8.5 6.5 11.5 12.5 4.5"/></svg>
                                        {/if}
                                    </span>
                                    <span class="im-check-text">{t($locale, checkKey)}</span>
                                </label>
                            {/each}
                        </div>
                    </section>
                {:else if wizardStep === 3}
                    {#if editing.kind === 'weixin'}
                        <div class="im-wizard-section-head">
                            <h3>{t($locale, 'messaging.wizard.step3WeixinTitle')}</h3>
                            <p class="muted">{t($locale, 'messaging.wizard.weixinQrCardHint')}</p>
                        </div>

                        <div class="im-group-card">
                            <div class="fields">
                                <label>{t($locale, 'messaging.display_name')}<input bind:value={editing.display_name} autocomplete="off" /></label>
                                <label>{t($locale, 'messaging.base_url')}<input value={typeof editing.provider_config.base_url === 'string' ? editing.provider_config.base_url : ''} oninput={event => { if (editing) editing.provider_config.base_url = event.currentTarget.value; }} autocomplete="off" spellcheck="false" /></label>
                            </div>
                        </div>

                        <div class="im-weixin-qr-hero">
                            <div class="im-weixin-qr-icon" data-confirmed={qrStatusKey === 'messaging.weixinQrConfirmed'} aria-hidden="true">
                                {#if qrStatusKey === 'messaging.weixinQrConfirmed'}
                                    <svg viewBox="0 0 24 24" width="32" height="32" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="M20 6 9 17l-5-5"/></svg>
                                {:else}
                                    <svg viewBox="0 0 24 24" width="32" height="32" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="7" height="7" rx="1"/><rect x="14" y="3" width="7" height="7" rx="1"/><rect x="3" y="14" width="7" height="7" rx="1"/><path d="M14 14h3v3h-3z"/><path d="M17 17h4v4h-4z"/><path d="M14 20h1"/></svg>
                                {/if}
                            </div>

                            {#if qrStatusKey}
                                <p role="status" class="im-weixin-poll-pill" data-state={qrStatusKey === 'messaging.weixinQrConfirmed' ? 'ok' : qrStatusKey === 'messaging.weixinQrExpired' ? 'warn' : 'waiting'}>
                                    {#if qrLoading && qrStatusKey === 'messaging.weixinQrWaiting'}
                                        <span class="im-pulse-dot" aria-hidden="true"></span>
                                    {/if}
                                    {t($locale, qrStatusKey)}
                                </p>
                            {/if}

                            {#if qrCodeUrl}
                                <div class="im-qr-link-row im-qr-link-centered">
                                    <code>{qrCodeUrl}</code>
                                    <button type="button" onclick={copyQrLink}>{t($locale, 'messaging.copyLink')}</button>
                                </div>
                                {#if qrCopyNotice}<p role="status" class="muted">{t($locale, qrCopyNotice)}</p>{/if}
                            {/if}

                            <button type="button" class="primary" disabled={busy || qrLoading} onclick={() => void startWeixinQr()}>
                                {qrCodeUrl ? t($locale, 'messaging.wizard.weixinQrRetry') : t($locale, 'messaging.weixinQrStart')}
                            </button>
                        </div>
                    {:else}
                        <form id="im-wizard-cred-form" onsubmit={saveWizardChannel} aria-busy={saving}>
                            <div class="im-wizard-section-head">
                                <h3>{t($locale, 'messaging.wizard.step3Title')}</h3>
                                <p class="muted">{providerName(editing.kind)} · {providerTransportBadge(editing.kind)}</p>
                            </div>

                            <fieldset disabled={busy}>
                                <div class="im-group-card">
                                    <div class="fields">
                                        <label>{t($locale, 'messaging.display_name')}<input bind:value={editing.display_name} autocomplete="off" /></label>
                                        <label>{t($locale, 'messaging.connection_id')}<input bind:value={editing.connection_id} autocomplete="off" spellcheck="false" /></label>

                                        {#if editing.kind === 'feishu' || editing.kind === 'lark'}
                                            <label class="im-span-full">{t($locale, 'messaging.app_id')}
                                                <input value={typeof editing.provider_config.app_id === 'string' ? editing.provider_config.app_id : ''} oninput={event => { if (editing) editing.provider_config.app_id = event.currentTarget.value; }} placeholder="cli_xxxxxxxxxxxx" autocomplete="off" spellcheck="false" />
                                                {#if feishuAppIdState !== 'empty'}
                                                    <span class="im-format-hint" data-tone={feishuAppIdState}>
                                                        {t($locale, feishuAppIdState === 'valid' ? 'messaging.wizard.hint.feishuAppIdValid' : 'messaging.wizard.hint.feishuAppIdInvalid')}
                                                    </span>
                                                {/if}
                                            </label>
                                            <label class="im-span-full">{t($locale, secretLabelKey(editing.kind))}
                                                <input type="password" bind:value={channelSecret} placeholder={secretPlaceholder(editing.kind, false)} autocomplete="new-password" spellcheck="false" />
                                            </label>
                                            <label class="im-span-full">{t($locale, 'messaging.domain')}
                                                <input value={typeof editing.provider_config.domain === 'string' ? editing.provider_config.domain : ''} oninput={event => { if (editing) editing.provider_config.domain = event.currentTarget.value; }} autocomplete="off" spellcheck="false" />
                                            </label>
                                        {:else if editing.kind === 'telegram'}
                                            <label class="im-span-full">{t($locale, secretLabelKey(editing.kind))}
                                                <input type="password" bind:value={channelSecret} placeholder={secretPlaceholder(editing.kind, false)} autocomplete="new-password" spellcheck="false" />
                                                {#if telegramTokenState !== 'empty'}
                                                    <span class="im-format-hint" data-tone={telegramTokenState}>
                                                        {t($locale, telegramTokenState === 'valid' ? 'messaging.wizard.hint.telegramValid' : 'messaging.wizard.hint.telegramInvalid')}
                                                    </span>
                                                {/if}
                                            </label>
                                        {/if}
                                    </div>
                                </div>

                                <div class="im-vault-note">
                                    <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z"/></svg>
                                    <span>{t($locale, 'messaging.wizard.vaultNote')}</span>
                                </div>
                            </fieldset>
                        </form>
                    {/if}
                {:else}
                    {@const created = wizardCreatedChannel}
                    <div class="im-done-hero">
                        <span class="im-done-badge" aria-hidden="true">
                            <svg viewBox="0 0 24 24" width="28" height="28" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M20 6 9 17l-5-5"/></svg>
                        </span>
                        <h3>{t($locale, 'messaging.wizard.doneTitle')}</h3>
                        <p class="muted">{t($locale, 'messaging.wizard.doneSubtitle')}</p>
                    </div>

                    {#if created}
                        <div class="im-done-summary">
                            <span class="im-icon-badge" data-accent={providerAccent(created.kind)} aria-hidden="true">
                                {#if created.kind === 'telegram'}
                                    <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m22 2-7 20-4-9-9-4Z"/><path d="M22 2 11 13"/></svg>
                                {:else if created.kind === 'feishu' || created.kind === 'lark'}
                                    <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M13 2 3 14h9l-1 8 10-12h-9l1-8z"/></svg>
                                {:else}
                                    <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 11.5a8.38 8.38 0 0 1-.9 3.8 8.5 8.5 0 0 1-7.6 4.7 8.38 8.38 0 0 1-3.8-.9L3 21l1.9-5.7a8.38 8.38 0 0 1-.9-3.8 8.5 8.5 0 0 1 4.7-7.6 8.38 8.38 0 0 1 3.8-.9h.5a8.48 8.48 0 0 1 8 8v.5z"/></svg>
                                {/if}
                            </span>
                            <div class="im-channel-info">
                                <div class="im-channel-title-row">
                                    <strong>{created.display_name || created.connection_id}</strong>
                                    <span class="im-status-pill" data-tone="ok"><span class="im-status-dot"></span>{t($locale, 'messaging.connected')}</span>
                                    <span class="im-meta-pill">{providerTransportBadge(created.kind)}</span>
                                    <span class="im-meta-pill">{t($locale, 'messaging.vaultProtected')}</span>
                                </div>
                                <div class="im-channel-sub">
                                    <span>{providerName(created.kind)}</span>
                                    <span aria-hidden="true">·</span>
                                    <code>{created.connection_id}</code>
                                </div>
                            </div>
                        </div>
                    {/if}

                    <section class="im-guide-card">
                        <h4 class="im-card-title">{t($locale, 'messaging.wizard.pairingTitle')}</h4>
                        <ol class="im-guide-steps">
                            <li class="im-guide-step">
                                <span class="im-step-badge" data-accent={providerAccent(created?.kind ?? editing.kind)} aria-hidden="true">1</span>
                                <span class="im-step-text">{t($locale, 'messaging.wizard.pairingStep1', { platform: providerName(created?.kind ?? editing.kind) })}</span>
                            </li>
                            <li class="im-guide-step">
                                <span class="im-step-badge" data-accent={providerAccent(created?.kind ?? editing.kind)} aria-hidden="true">2</span>
                                <span class="im-step-text">{t($locale, 'messaging.wizard.pairingStep2')}</span>
                            </li>
                        </ol>
                    </section>
                {/if}
            </div>

            <footer class="im-wizard-footer">
                <div>
                    {#if wizardStep === 2 || wizardStep === 3}
                        <button type="button" disabled={busy || qrLoading} onclick={() => { editorError = ''; wizardStep = (wizardStep - 1) as 1 | 2; }}>{t($locale, 'messaging.wizard.back')}</button>
                    {/if}
                </div>
                <div class="actions">
                    {#if wizardStep === 1}
                        <button type="button" disabled={busy} onclick={() => close()}>{t($locale, 'shell.cancel')}</button>
                        <button type="button" class="primary" disabled={busy} onclick={() => { editorError = ''; wizardStep = 2; }}>{t($locale, 'messaging.wizard.next')}</button>
                    {:else if wizardStep === 2}
                        <button type="button" disabled={busy} onclick={() => close()}>{t($locale, 'shell.cancel')}</button>
                        <button type="button" class="primary" disabled={busy} onclick={() => { editorError = ''; wizardStep = 3; }}>{t($locale, 'messaging.wizard.next')}</button>
                    {:else if wizardStep === 3}
                        <button type="button" disabled={busy} onclick={() => close()}>{t($locale, 'shell.cancel')}</button>
                        {#if editing.kind !== 'weixin'}
                            <button type="submit" form="im-wizard-cred-form" class="primary" disabled={!wizardCanSave || busy}>
                                {t($locale, saving ? 'messaging.wizard.connecting' : 'messaging.wizard.saveAndConnect')}
                            </button>
                        {/if}
                    {:else}
                        <button type="button" disabled={busy} onclick={resetWizardForAnother}>{t($locale, 'messaging.wizard.addAnother')}</button>
                        <button type="button" class="primary" disabled={busy} onclick={() => close()}>{t($locale, 'messaging.wizard.finish')}</button>
                    {/if}
                </div>
            </footer>
        </div>
    {:else if editing}
        <form onsubmit={saveChannel} aria-busy={saving}>
            <header class="im-dialog-header">
                <div class="im-dialog-title">
                    <span class="im-icon-badge" data-accent={providerAccent(editing.kind)} aria-hidden="true">
                        {#if editing.kind === 'telegram'}
                            <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m22 2-7 20-4-9-9-4Z"/><path d="M22 2 11 13"/></svg>
                        {:else if editing.kind === 'feishu' || editing.kind === 'lark'}
                            <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M13 2 3 14h9l-1 8 10-12h-9l1-8z"/></svg>
                        {:else}
                            <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 11.5a8.38 8.38 0 0 1-.9 3.8 8.5 8.5 0 0 1-7.6 4.7 8.38 8.38 0 0 1-3.8-.9L3 21l1.9-5.7a8.38 8.38 0 0 1-.9-3.8 8.5 8.5 0 0 1 4.7-7.6 8.38 8.38 0 0 1 3.8-.9h.5a8.48 8.48 0 0 1 8 8v.5z"/></svg>
                        {/if}
                    </span>
                    <div>
                        <h2 id="messaging-editor-title">{providerName(editing.kind)}</h2>
                        <p class="muted">{providerTransportBadge(editing.kind)} · {editing.connection_id || t($locale, 'messaging.add')}</p>
                    </div>
                </div>
                <button type="button" class="im-close-btn" aria-label={t($locale, 'shell.cancel')} disabled={busy} onclick={() => close()}>✕</button>
            </header>

            {#if editorError}<p class="error" role="alert">{t($locale, editorError)}</p>{/if}

            <fieldset disabled={busy}>
                {#if !baseline}
                    <label>{t($locale, 'messaging.kind')}
                        <select value={editing.kind} onchange={event => { editing = defaultChannelDraft(event.currentTarget.value); channelSecret = ''; qrCodeUrl = ''; qrStatusKey = ''; }}>
                            {#each channelKinds as kind}<option value={kind}>{providerName(kind)}</option>{/each}
                        </select>
                    </label>
                {/if}

                {#if setupGuideSteps(editing.kind).length > 0}
                    <section class="im-guide-card" aria-label={t($locale, 'messaging.guide.title')}>
                        <h4 class="im-card-title">{t($locale, 'messaging.guide.title')}</h4>
                        <ol class="im-guide-steps">
                            {#each setupGuideSteps(editing.kind) as stepKey, index (stepKey)}
                                <li class="im-guide-step">
                                    <span class="im-step-badge" data-accent={providerAccent(editing.kind)} aria-hidden="true">{index + 1}</span>
                                    <span class="im-step-text">{t($locale, stepKey)}</span>
                                </li>
                            {/each}
                        </ol>
                    </section>
                {/if}

                <div class="im-group-card">
                    <div class="fields">
                        {#each isNativeImKind(editing.kind) ? nativeCommonFields : commonFields as field}
                            <label>{t($locale, `messaging.${field}`)}<input bind:value={editing[field]} readonly={field === 'connection_id' && !!baseline} autocomplete="off" spellcheck="false" /></label>
                        {/each}
                        {#each Object.hasOwn(providerFields, editing.kind) ? providerFields[editing.kind] : [] as field}
                            <label>{t($locale, `messaging.${field}`)}<input value={typeof editing.provider_config[field] === 'string' ? editing.provider_config[field] : ''} oninput={event => { if (editing) editing.provider_config[field] = event.currentTarget.value; }} autocomplete="off" spellcheck="false" /></label>
                        {/each}
                        {#if editing.kind === 'telegram' || editing.kind === 'feishu' || editing.kind === 'lark'}
                            <label class="im-span-full">{t($locale, secretLabelKey(editing.kind))}
                                <input type="password" bind:value={channelSecret} placeholder={secretPlaceholder(editing.kind, baseline?.has_webhook_secret)} autocomplete="new-password" spellcheck="false" />
                            </label>
                        {/if}
                    </div>
                    <label class="toggle"><input type="checkbox" role="switch" bind:checked={editing.enabled} />{t($locale, 'messaging.enableConnection')}</label>
                </div>

                {#if editing.kind === 'weixin'}
                    <div class="im-group-card im-qr-panel">
                        <div class="row between">
                            <strong>{t($locale, 'messaging.provider.weixin')}</strong>
                            <button type="button" class="primary" disabled={busy || qrLoading} onclick={() => void startWeixinQr()}>{t($locale, 'messaging.weixinQrStart')}</button>
                        </div>
                        {#if qrStatusKey}
                            <p role="status" class="im-qr-status" data-confirmed={qrStatusKey === 'messaging.weixinQrConfirmed'}>{t($locale, qrStatusKey)}</p>
                        {/if}
                        {#if qrCodeUrl}
                            <div class="im-qr-link-row">
                                <code>{qrCodeUrl}</code>
                                <button type="button" onclick={copyQrLink}>{t($locale, 'messaging.copyLink')}</button>
                            </div>
                            {#if qrCopyNotice}<p role="status" class="muted">{t($locale, qrCopyNotice)}</p>{/if}
                        {/if}
                    </div>
                {/if}

                {#if isNativeImKind(editing.kind)}
                    <div class="im-group-card">
                        <h4 class="im-card-title">{t($locale, 'messaging.accessTitle')}</h4>
                        <label class="toggle"><input type="checkbox" role="switch" bind:checked={accessOpenDm} />{t($locale, 'messaging.openDm')}</label>
                        <label>{t($locale, 'messaging.allowedUsers')}<input bind:value={accessAllowedUsersText} placeholder={t($locale, 'messaging.allowedUsersPlaceholder')} autocomplete="off" spellcheck="false" /></label>
                        {#if pendingPairings.length > 0}
                            <div class="im-pairings">
                                <span class="im-eyebrow">{t($locale, 'messaging.pendingPairings')}</span>
                                {#each pendingPairings as p (p.code)}
                                    <div class="im-pairing-row">
                                        <span class="im-pairing-info"><code class="im-pairing-code">{p.code}</code><span class="muted">{p.sender_id}</span></span>
                                        <button type="button" class="primary" disabled={busy} onclick={() => void approvePairing(p.code)}>{t($locale, 'messaging.approve')}</button>
                                    </div>
                                {/each}
                            </div>
                        {/if}
                    </div>
                {/if}
            </fieldset>

            {#if callback && !isNativeImKind(editing.kind)}
                <div class="im-group-card">
                    <p class="muted">{t($locale, 'messaging.callback')}</p>
                    <div class="im-qr-link-row"><code>{callback}</code><button type="button" onclick={copyCallback}>{t($locale, 'shell.markdown.copy')}</button></div>
                    {#if copyNotice}<p role="status" class="muted">{t($locale, copyNotice)}</p>{/if}
                </div>
            {/if}

            <footer class="im-dialog-footer">
                <div>
                    {#if baseline}
                        <button type="button" class="danger" disabled={busy} onclick={() => void deleteChannel()}>{t($locale, 'messaging.delete')}</button>
                    {/if}
                </div>
                <div class="actions">
                    <button type="button" disabled={busy} onclick={() => close()}>{t($locale, 'shell.cancel')}</button>
                    <button type="submit" class="primary" disabled={busy}>{t($locale, saving ? 'models.saving' : editing.enabled ? 'messaging.apply' : 'models.save')}</button>
                </div>
            </footer>
        </form>
    {/if}
</dialog>

<style>
    .im-section { display: grid; gap: 18px; }
    .im-header { display: flex; flex-wrap: wrap; align-items: flex-start; justify-content: space-between; gap: 12px; }
    .im-header h2, .im-header p { margin: 0; }
    .im-header p { margin-top: 4px; font-size: var(--text-detail, 0.85rem); }
    .im-header-actions { display: flex; align-items: center; gap: 8px; }

    .im-eyebrow { font-size: 0.75rem; font-weight: 600; letter-spacing: 0.03em; text-transform: uppercase; color: var(--muted); }
    .im-quick-block { display: grid; gap: 10px; }
    .im-quick-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(210px, 1fr)); gap: 10px; }
    .im-quick-card {
        display: flex; align-items: center; gap: 12px; padding: 12px 14px;
        border-radius: var(--radius-panel, 16px); border: 1px solid var(--border);
        background: var(--control-bg); color: var(--content); text-align: start;
        transition: border-color var(--motion-fast, 100ms), background var(--motion-fast, 100ms), transform var(--motion-fast, 100ms);
    }
    .im-quick-card:hover:not(:disabled) { border-color: var(--control-hover-border); background: var(--hover); transform: translateY(-1px); }
    .im-quick-meta { flex: 1; min-width: 0; display: grid; gap: 2px; }
    .im-quick-meta strong { font-size: 0.9rem; font-weight: 600; }
    .im-quick-meta small { font-size: 0.76rem; color: var(--muted); }
    .im-quick-plus { font-size: 1.1rem; color: var(--muted); font-weight: 500; }

    .im-icon-badge {
        width: 36px; height: 36px; border-radius: 11px; flex-shrink: 0;
        display: inline-flex; align-items: center; justify-content: center;
        background: var(--accent-subtle); color: var(--content);
    }
    .im-icon-badge[data-accent='tg'] { background: rgba(34, 158, 217, 0.14); color: #229ED9; }
    .im-icon-badge[data-accent='fs'] { background: rgba(51, 112, 255, 0.14); color: #3370FF; }
    .im-icon-badge[data-accent='lk'] { background: rgba(0, 168, 150, 0.14); color: #009988; }
    .im-icon-badge[data-accent='wx'] { background: rgba(7, 193, 96, 0.14); color: #07C160; }
    .im-icon-lg { width: 44px; height: 44px; border-radius: 13px; }

    .im-channel-list { display: grid; gap: 10px; }
    .im-channel-card {
        display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 12px;
        padding: 14px 16px; border-radius: var(--radius-panel, 16px);
        border: 1px solid var(--border); background: var(--surface);
    }
    .im-channel-main { display: flex; align-items: center; gap: 12px; flex: 1 1 280px; min-width: 0; }
    .im-channel-info { display: grid; gap: 4px; min-width: 0; }
    .im-channel-title-row { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
    .im-channel-title-row strong { font-size: 0.94rem; }
    .im-channel-sub { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; font-size: 0.8rem; color: var(--muted); }
    .im-channel-actions { display: flex; align-items: center; gap: 8px; flex-shrink: 0; }

    .im-status-pill {
        display: inline-flex; align-items: center; gap: 5px; padding: 2px 8px;
        border-radius: 999px; font-size: 0.74rem; font-weight: 500;
        background: var(--surface-subtle); color: var(--muted);
    }
    .im-status-dot { width: 6px; height: 6px; border-radius: 50%; background: currentColor; }
    .im-status-pill[data-tone='ok'] { background: rgba(22, 110, 67, 0.12); color: var(--success, #166E43); }
    .im-status-pill[data-tone='warn'] { background: rgba(148, 84, 10, 0.12); color: var(--warning, #94540A); }
    .im-meta-pill {
        display: inline-flex; align-items: center; padding: 2px 8px; border-radius: 999px;
        font-size: 0.72rem; font-weight: 500; background: var(--surface-subtle); color: var(--muted);
        border: 1px solid var(--hairline);
    }
    .im-notice { padding: 8px 12px; border-radius: 10px; background: rgba(22, 110, 67, 0.10); color: var(--success, #166E43); font-size: 0.85rem; margin: 0; }
    .im-empty { padding: 14px; text-align: center; border: 1px dashed var(--dashed-border); border-radius: var(--radius-panel, 16px); margin: 0; }
    .im-worker-disclosure { border-top: 1px solid var(--hairline); padding-top: 12px; }

    .im-dialog { max-width: 680px; width: min(680px, calc(100vw - 32px)); padding: 22px; border-radius: var(--radius-card, 20px); }
    .im-dialog-header { display: flex; align-items: center; justify-content: space-between; gap: 12px; padding-bottom: 12px; border-bottom: 1px solid var(--hairline); }
    .im-dialog-title { display: flex; align-items: center; gap: 12px; }
    .im-dialog-title h2 { margin: 0; font-size: 1.1rem; }
    .im-dialog-title p { margin: 2px 0 0; font-size: 0.8rem; }
    .im-close-btn { width: 32px; height: 32px; padding: 0; border-radius: 999px; display: inline-flex; align-items: center; justify-content: center; }

    form, fieldset { display: grid; gap: 14px; }
    fieldset { border: 0; min-width: 0; padding: 0; margin: 0; }
    p { margin: 0; }
    .im-group-card {
        display: grid; gap: 12px; padding: 14px 16px;
        border-radius: var(--radius-panel, 16px);
        background: var(--surface-subtle); border: 1px solid var(--hairline);
    }
    .im-card-title { margin: 0; font-size: 0.88rem; font-weight: 600; }
    .im-guide-card {
        display: grid; gap: 10px; padding: 14px 16px;
        border-radius: var(--radius-panel, 16px);
        background: var(--surface); border: 1px solid var(--border);
    }
    .im-guide-steps {
        list-style: none; margin: 0; padding: 0;
        display: grid; gap: 10px;
    }
    .im-guide-step {
        display: flex; align-items: flex-start; gap: 10px;
        font-size: 0.83rem; line-height: 1.5; color: var(--content);
    }
    .im-step-badge {
        width: 22px; height: 22px; border-radius: 999px; flex-shrink: 0;
        display: inline-flex; align-items: center; justify-content: center;
        font-size: 0.74rem; font-weight: 700; margin-top: 1px;
        background: var(--accent-subtle); color: var(--content);
    }
    .im-step-badge[data-accent='tg'] { background: rgba(34, 158, 217, 0.16); color: #167db0; }
    .im-step-badge[data-accent='fs'] { background: rgba(51, 112, 255, 0.16); color: #2457d6; }
    .im-step-badge[data-accent='wx'] { background: rgba(7, 193, 96, 0.16); color: #058a44; }
    :global(:root[data-appearance='dark']) .im-step-badge[data-accent='tg'] { background: rgba(34, 158, 217, 0.24); color: #6bc8f5; }
    :global(:root[data-appearance='dark']) .im-step-badge[data-accent='fs'] { background: rgba(51, 112, 255, 0.24); color: #85abff; }
    :global(:root[data-appearance='dark']) .im-step-badge[data-accent='wx'] { background: rgba(7, 193, 96, 0.24); color: #47e08d; }
    @media (prefers-color-scheme: dark) {
        :global(:root:not([data-appearance='light'])) .im-step-badge[data-accent='tg'] { background: rgba(34, 158, 217, 0.24); color: #6bc8f5; }
        :global(:root:not([data-appearance='light'])) .im-step-badge[data-accent='fs'] { background: rgba(51, 112, 255, 0.24); color: #85abff; }
        :global(:root:not([data-appearance='light'])) .im-step-badge[data-accent='wx'] { background: rgba(7, 193, 96, 0.24); color: #47e08d; }
    }
    .im-step-text { flex: 1; min-width: 0; }
    .im-span-full { grid-column: 1 / -1; }
    .toggle { display: flex; align-items: center; gap: 8px; }
    .toggle input { width: auto; }

    .im-qr-panel { border-style: dashed; }
    .im-qr-status { font-size: 0.84rem; color: var(--muted); }
    .im-qr-status[data-confirmed='true'] { color: var(--success, #166E43); font-weight: 600; }
    .im-qr-link-row { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 8px; padding: 8px 10px; border-radius: 10px; background: var(--surface); border: 1px solid var(--border); }
    .im-qr-link-row code { flex: 1 1 200px; font-size: 0.78rem; overflow-wrap: anywhere; }

    .im-pairings { display: grid; gap: 8px; padding-top: 8px; border-top: 1px solid var(--hairline); }
    .im-pairing-row { display: flex; align-items: center; justify-content: space-between; gap: 10px; padding: 8px 10px; border-radius: 10px; background: var(--surface); border: 1px solid var(--border); }
    .im-pairing-info { display: flex; align-items: center; gap: 8px; min-width: 0; }
    .im-pairing-code { font-weight: 700; letter-spacing: 0.08em; padding: 2px 8px; border-radius: 6px; background: var(--accent-subtle); }

    .im-dialog-footer { display: flex; align-items: center; justify-content: space-between; gap: 12px; padding-top: 12px; border-top: 1px solid var(--hairline); }
    code { overflow-wrap: anywhere; }

    /* 4-Step Guided Setup Wizard Modal */
    .im-wizard-dialog {
        --wizard-accent: #4F6BED;
        --wizard-accent-soft: rgba(79, 107, 237, 0.12);
        --wizard-accent-glow: rgba(79, 107, 237, 0.22);
        width: min(760px, 94vw);
        max-width: 760px;
        min-height: 540px;
        padding: 0;
        overflow: hidden;
    }
    :global(:root[data-appearance='dark']) .im-wizard-dialog {
        --wizard-accent: #7C9BFF;
        --wizard-accent-soft: rgba(124, 155, 255, 0.16);
        --wizard-accent-glow: rgba(124, 155, 255, 0.26);
    }
    @media (prefers-color-scheme: dark) {
        :global(:root:not([data-appearance='light'])) .im-wizard-dialog {
            --wizard-accent: #7C9BFF;
            --wizard-accent-soft: rgba(124, 155, 255, 0.16);
            --wizard-accent-glow: rgba(124, 155, 255, 0.26);
        }
    }

    .im-wizard-shell {
        display: flex;
        flex-direction: column;
        min-height: 540px;
        max-height: min(88vh, 760px);
    }
    .im-wizard-top {
        display: grid;
        gap: 16px;
        padding: 20px 24px 16px;
        border-bottom: 1px solid var(--hairline);
        background: var(--surface);
    }
    .im-wizard-head-row {
        display: flex;
        align-items: flex-start;
        justify-content: space-between;
        gap: 12px;
    }
    .im-wizard-head-row h2 { margin: 0; font-size: 1.15rem; }
    .im-wizard-head-row p { margin: 3px 0 0; font-size: 0.82rem; }

    .im-stepper {
        display: flex;
        align-items: center;
        gap: 8px;
    }
    .im-step-node {
        display: inline-flex;
        align-items: center;
        gap: 8px;
        padding: 4px 8px 4px 4px;
        border-radius: 999px;
        border: 0;
        background: transparent;
        color: var(--muted);
        font-size: 0.8rem;
        font-weight: 500;
        white-space: nowrap;
        flex-shrink: 0;
    }
    button.im-step-node { cursor: pointer; transition: background-color 140ms ease, color 140ms ease; }
    button.im-step-node:hover { background: var(--surface-subtle); color: var(--content); }
    .im-step-node.active { color: var(--content); font-weight: 600; }
    .im-step-node.completed { color: var(--content); }
    .im-step-dot {
        width: 24px;
        height: 24px;
        border-radius: 999px;
        display: inline-flex;
        align-items: center;
        justify-content: center;
        font-size: 0.74rem;
        font-weight: 700;
        background: var(--surface-subtle);
        border: 1px solid var(--border);
        color: var(--muted);
        flex-shrink: 0;
    }
    .im-step-node.active .im-step-dot {
        background: var(--wizard-accent);
        border-color: var(--wizard-accent);
        color: #ffffff;
        box-shadow: 0 0 0 3px var(--wizard-accent-glow);
    }
    .im-step-node.completed .im-step-dot {
        background: var(--wizard-accent-soft);
        border-color: var(--wizard-accent);
        color: var(--wizard-accent);
    }
    .im-step-line {
        flex: 1 1 16px;
        height: 2px;
        border-radius: 999px;
        background: var(--hairline);
        min-width: 10px;
    }
    .im-step-line.done { background: var(--wizard-accent); }

    .im-wizard-body {
        flex: 1 1 auto;
        overflow-y: auto;
        padding: 20px 24px;
        display: flex;
        flex-direction: column;
        gap: 16px;
    }
    .im-wizard-section-head h3 { margin: 0; font-size: 1rem; font-weight: 650; }
    .im-wizard-section-head p { margin: 4px 0 0; font-size: 0.83rem; }

    .im-platform-grid {
        display: grid;
        grid-template-columns: repeat(2, minmax(0, 1fr));
        gap: 12px;
    }
    .im-platform-card {
        display: flex;
        flex-direction: column;
        align-items: flex-start;
        gap: 8px;
        padding: 16px;
        border-radius: 16px;
        border: 1.5px solid var(--border);
        background: var(--surface);
        color: var(--content);
        text-align: start;
        cursor: pointer;
        transition: border-color 150ms ease, box-shadow 150ms ease, transform 140ms ease, background-color 150ms ease;
    }
    .im-platform-card:hover {
        border-color: var(--wizard-accent);
        transform: translateY(-1px);
    }
    .im-platform-card.selected {
        border-color: var(--wizard-accent);
        background: color-mix(in srgb, var(--wizard-accent) 5%, var(--surface));
        box-shadow: 0 0 0 3px var(--wizard-accent-glow);
    }
    .im-platform-card-top {
        width: 100%;
        display: flex;
        align-items: center;
        justify-content: space-between;
    }
    .im-platform-check {
        width: 22px;
        height: 22px;
        border-radius: 999px;
        display: inline-flex;
        align-items: center;
        justify-content: center;
        background: var(--wizard-accent);
        color: #ffffff;
        opacity: 0;
        transform: scale(0.85);
        transition: opacity 140ms ease, transform 140ms ease;
    }
    .im-platform-check.visible { opacity: 1; transform: scale(1); }
    .im-platform-name { font-size: 0.96rem; font-weight: 650; }
    .im-platform-badges { display: flex; flex-wrap: wrap; gap: 6px; }
    .im-platform-summary { font-size: 0.8rem; line-height: 1.45; color: var(--muted); }

    .im-prep-banner {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        justify-content: space-between;
        gap: 12px;
        padding: 14px 16px;
        border-radius: 14px;
        background: var(--surface-subtle);
        border: 1px solid var(--hairline);
    }
    .im-prep-banner-left { display: flex; align-items: center; gap: 12px; }
    .im-prep-banner-left h3 { margin: 0; font-size: 0.95rem; }
    .im-prep-banner-left p { margin: 2px 0 0; font-size: 0.78rem; }
    .im-ext-link {
        display: inline-flex;
        align-items: center;
        gap: 6px;
        padding: 7px 12px;
        border-radius: 10px;
        border: 1px solid var(--wizard-accent);
        background: var(--wizard-accent-soft);
        color: var(--wizard-accent);
        font-size: 0.82rem;
        font-weight: 600;
        text-decoration: none;
        transition: background-color 140ms ease;
    }
    .im-ext-link:hover { background: var(--wizard-accent-glow); }

    .im-checklist-card {
        display: grid;
        gap: 10px;
        padding: 14px 16px;
        border-radius: 14px;
        background: var(--surface-subtle);
        border: 1px solid var(--hairline);
    }
    .im-checklist-head {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 8px;
    }
    .im-checklist-count {
        font-size: 0.74rem;
        font-weight: 650;
        padding: 2px 8px;
        border-radius: 999px;
        background: var(--surface);
        border: 1px solid var(--border);
        color: var(--muted);
    }
    .im-checklist-count.all-done {
        background: rgba(22, 110, 67, 0.12);
        border-color: transparent;
        color: var(--success, #166E43);
    }
    .im-checklist-items { display: grid; gap: 8px; }
    .im-check-item {
        display: flex;
        align-items: center;
        gap: 10px;
        padding: 9px 12px;
        border-radius: 10px;
        border: 1px solid var(--border);
        background: var(--surface);
        cursor: pointer;
        font-size: 0.83rem;
        transition: border-color 140ms ease, background-color 140ms ease;
    }
    .im-check-item input { position: absolute; opacity: 0; pointer-events: none; }
    .im-check-item:hover { border-color: var(--wizard-accent); }
    .im-check-item.checked {
        border-color: color-mix(in srgb, var(--wizard-accent) 45%, var(--border));
        background: color-mix(in srgb, var(--wizard-accent) 5%, var(--surface));
    }
    .im-check-box {
        width: 18px;
        height: 18px;
        border-radius: 6px;
        border: 1.5px solid var(--border);
        display: inline-flex;
        align-items: center;
        justify-content: center;
        flex-shrink: 0;
        background: var(--surface);
        color: #ffffff;
        transition: background-color 140ms ease, border-color 140ms ease;
    }
    .im-check-item.checked .im-check-box {
        background: var(--wizard-accent);
        border-color: var(--wizard-accent);
    }
    .im-check-text { flex: 1; min-width: 0; line-height: 1.4; }
    .im-check-item.checked .im-check-text { color: var(--muted); text-decoration: line-through; }

    .im-format-hint {
        display: block;
        margin-top: 4px;
        font-size: 0.77rem;
        font-weight: 500;
    }
    .im-format-hint[data-tone='valid'] { color: var(--success, #166E43); }
    .im-format-hint[data-tone='warn'] { color: var(--warning, #94540A); }

    .im-vault-note {
        display: flex;
        align-items: center;
        gap: 9px;
        padding: 10px 14px;
        border-radius: 12px;
        background: var(--wizard-accent-soft);
        color: var(--content);
        font-size: 0.8rem;
    }
    .im-vault-note svg { color: var(--wizard-accent); flex-shrink: 0; }

    .im-weixin-qr-hero {
        display: flex;
        flex-direction: column;
        align-items: center;
        justify-content: center;
        text-align: center;
        gap: 14px;
        padding: 26px 20px;
        border-radius: 16px;
        border: 1.5px dashed var(--border);
        background: var(--surface-subtle);
    }
    .im-weixin-qr-icon {
        width: 68px;
        height: 68px;
        border-radius: 18px;
        display: inline-flex;
        align-items: center;
        justify-content: center;
        background: rgba(7, 193, 96, 0.14);
        color: #07C160;
    }
    .im-weixin-qr-icon[data-confirmed='true'] {
        background: rgba(22, 110, 67, 0.16);
        color: var(--success, #166E43);
    }
    .im-weixin-poll-pill {
        display: inline-flex;
        align-items: center;
        gap: 8px;
        padding: 6px 12px;
        border-radius: 999px;
        font-size: 0.82rem;
        font-weight: 500;
        background: var(--surface);
        border: 1px solid var(--border);
        color: var(--content);
    }
    .im-weixin-poll-pill[data-state='ok'] {
        background: rgba(22, 110, 67, 0.12);
        border-color: transparent;
        color: var(--success, #166E43);
    }
    .im-weixin-poll-pill[data-state='warn'] {
        background: rgba(148, 84, 10, 0.12);
        border-color: transparent;
        color: var(--warning, #94540A);
    }
    .im-pulse-dot {
        width: 8px;
        height: 8px;
        border-radius: 50%;
        background: var(--wizard-accent);
        animation: imPulse 1.4s ease-in-out infinite;
    }
    @keyframes imPulse {
        0%, 100% { opacity: 1; transform: scale(1); }
        50% { opacity: 0.4; transform: scale(0.8); }
    }
    .im-qr-link-centered { width: 100%; max-width: 560px; text-align: start; }

    .im-done-hero {
        display: flex;
        flex-direction: column;
        align-items: center;
        text-align: center;
        gap: 8px;
        padding: 12px 0 4px;
    }
    .im-done-badge {
        width: 56px;
        height: 56px;
        border-radius: 999px;
        display: inline-flex;
        align-items: center;
        justify-content: center;
        background: rgba(22, 110, 67, 0.14);
        color: var(--success, #166E43);
    }
    .im-done-hero h3 { margin: 0; font-size: 1.12rem; }
    .im-done-hero p { font-size: 0.84rem; }
    .im-done-summary {
        display: flex;
        align-items: center;
        gap: 12px;
        padding: 14px 16px;
        border-radius: 14px;
        background: var(--surface-subtle);
        border: 1px solid var(--hairline);
    }

    .im-wizard-footer {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 12px;
        padding: 14px 24px;
        border-top: 1px solid var(--hairline);
        background: var(--surface);
    }

    .im-step-badge[data-accent='lk'] { background: rgba(0, 168, 150, 0.16); color: #007d6e; }
    :global(:root[data-appearance='dark']) .im-step-badge[data-accent='lk'] { background: rgba(0, 168, 150, 0.24); color: #5ce6d3; }
    @media (prefers-color-scheme: dark) {
        :global(:root:not([data-appearance='light'])) .im-step-badge[data-accent='lk'] { background: rgba(0, 168, 150, 0.24); color: #5ce6d3; }
    }

    @media (max-width: 620px) {
        .im-platform-grid { grid-template-columns: 1fr; }
        .im-step-label { display: none; }
        .im-wizard-top, .im-wizard-body, .im-wizard-footer { padding-inline: 16px; }
    }
</style>
