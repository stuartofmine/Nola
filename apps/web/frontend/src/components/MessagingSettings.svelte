<script lang="ts">
    import type { Snippet } from 'svelte';
    import PrototypeIcon from './PrototypeIcon.svelte';
    import { onCoreChange } from '../lib/changes';
    import { workspaceBeforeUnload, workspaceDialog, workspacePageApi, workspacePageLocation } from '../lib/workspacePageLocation';
    const api = workspacePageApi(unscopedApi);
    const pageScope = workspacePageLocation().scope;
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    import { copyTextToClipboard } from '../lib/clipboard';
    const ownDialog = workspaceDialog();
    import { onMount, tick } from 'svelte';
    import { api as unscopedApi, apiResponse, ApiError } from '../lib/api';
    import { locale, t } from '../lib/i18n';
    import { latestRequest } from '../lib/latestRequest';
    import { slideTabs } from '../lib/slideTabs';
    import { resultTime } from '../lib/results';
    import { MessagingError, workerSnapshot, workerDraft, workerPayload, channelsSnapshot, channelDraft, channelPayload, channelReceipt, channelAccessSnapshot, allowedUsers, mergeAllowedUsers, callbackURL, messagingErrorKey, providerFields, channelKinds, isNativeImKind, listMessagingChannelConversations, listMessagingChannelMessages } from '../lib/messagingSettings';
    import type { Channel, WorkerSettings, WorkerDraft, ChannelDraft, PairingCodeRecord, MessagingChannelConversation, MessagingChannelMessage } from '../lib/messagingSettings';
    import ConfirmationDialog from './ConfirmationDialog.svelte';
    import Markdown from './Markdown.svelte';
    import PageAction from './PageAction.svelte';
    import RefreshButton from './RefreshButton.svelte';

    /** Where the page shows these actions, beside its title. Without it they stand here. */
    let { place }: { place?: (actions?: Snippet) => void } = $props();
    $effect(() => { const show = place; show?.(actions); return () => show?.(); });

    let confirmation: ConfirmationDialog, dialog: HTMLDialogElement;
    let settings = $state<WorkerSettings>(), draft = $state<WorkerDraft>();
    let token = $state('');
    let clearToken = $state(false);
    let workerError = $state(''), connectionError = $state(''), editorError = $state('');
    let workerNotice = $state(''), connectionNotice = $state('');
    let workerLoading = $state(false), channelsLoading = $state(false), saving = $state(false), confirming = $state(false);
    let testingId = $state('');
    let channels = $state<Channel[]>([]), channelsLoaded = $state(false);
    let editing = $state<ChannelDraft>(), baseline = $state<Channel>();
    let editorTab = $state<'config' | 'history'>('config');
    let historyConversations = $state<MessagingChannelConversation[]>([]);
    let historyLoading = $state(false);
    let historyError = $state('');
    let selectedHistorySessionId = $state('');
    let historyMessages = $state<MessagingChannelMessage[]>([]);
    let historyMessagesLoading = $state(false);
    let historyMessagesError = $state('');
    let historyVersion = 0;
    let wizardStep = $state<1 | 2 | 3 | 4>(1);
    let wizardChecklist = $state<Record<string, boolean>>({});
    let wizardCreatedChannel = $state<Channel | undefined>(undefined);
    let channelSecret = $state('');
    let blockUnknownDm = $state(true);
    let accessLoading = $state(false), accessFailed = $state(false), savedAllowedUsers = $state('');
    let accessVersion = 0, accessTag = '', accessConfig = '';
    let accessSaving = $state(false);
    let accessAllowedUsersText = $state('');
    let pendingPairings = $state<PairingCodeRecord[]>([]);
    let qrLoading = $state(false);
    let qrCodeUrl = $state('');
    let qrStatusKey = $state('');
    let qrCopyNotice = $state('');
    let savedDraft = $state('');
    let copyNotice = $state('');
    let workerOpen = $state(false), serviceOpen = $state(false);
    let workerPanel: HTMLDetailsElement;
    let disposed = false, workerVersion = 0, channelsVersion = 0, editorVersion = 0;

    const workerRead = latestRequest<WorkerSettings>(), channelsRead = latestRequest<Channel[]>();
    const busy = $derived(saving || confirming || accessSaving);
    const wizardMode = $derived(!!editing && !baseline);
    const workerDirty = $derived(!!draft && !!settings && (JSON.stringify(draft) !== JSON.stringify(workerDraft(settings)) || !!token || clearToken));
    const accessBlocked = $derived(!!baseline && !!editing && isNativeImKind(editing.kind) && (accessLoading || accessFailed));
    const editorDirty = $derived(!!editing && (!wizardMode || wizardStep !== 4) && (JSON.stringify(editing) !== savedDraft || !!channelSecret.trim() || accessAllowedUsersText !== savedAllowedUsers));
    const callback = $derived(callbackURL(settings, editing));

    const commonFields = ['connection_id', 'display_name', 'account_id', 'credential_ref', 'webhook_secret_ref', 'verify_token_ref'] as const;
    const nativeCommonFields = ['connection_id', 'display_name'] as const;
    function showWorkerError(cause: unknown) {
        workerError = messagingErrorKey(cause);
        workerOpen = true;
        if (['messaging.invalidURL', 'messaging.invalidToken', 'messaging.tokenRequired',
            'messaging.newTokenRequired', 'messaging.invalidBackend'].includes(workerError)) serviceOpen = true;
    }
    const quickPlatforms = [
        { kind: 'telegram', labelKey: 'messaging.provider.telegram', tagKey: 'messaging.tag.telegram', accent: 'tg' },
        { kind: 'feishu', labelKey: 'messaging.quickFeishu', tagKey: 'messaging.tag.feishu', accent: 'fs' },
        { kind: 'weixin', labelKey: 'messaging.quickWeChat', tagKey: 'messaging.tag.weixin', accent: 'wx' },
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
        const version = editorVersion, value = qrCodeUrl;
        const ok = await copyTextToClipboard(value);
        if (!disposed && version === editorVersion && value === qrCodeUrl) qrCopyNotice = ok ? 'shell.login.copied' : 'messaging.copyFailed';
    }

    async function loadChannelAccess(channelId: string, version: number, quiet = false) {
        const request = ++accessVersion;
        const current = () => !disposed && version === editorVersion && request === accessVersion;
        if (!quiet) { accessLoading = true; accessFailed = false; }
        try {
            const response = await apiResponse(`/api/messaging-channels/${encodeURIComponent(channelId)}/access`, {
                cache: 'no-store', signal: pageScope?.signal,
            });
            if (!response.ok) throw new Error('access_unavailable');
            const { config, pending } = channelAccessSnapshot(await response.json(), channelId);
            if (!current() || !editing) return;
            // While somebody edits the form, only the codes move. If the channel itself changed, saving says so.
            const seen = JSON.stringify(config), edited = quiet && editorDirty;
            if (edited) pendingPairings = pending;
            if (edited && seen !== accessConfig) return;
            accessTag = response.headers.get('ETag') ?? ''; accessConfig = seen;
            if (edited) return;
            blockUnknownDm = !config.open_dm;
            accessAllowedUsersText = mergeAllowedUsers(savedAllowedUsers, accessAllowedUsersText, config.allowed_users);
            savedAllowedUsers = config.allowed_users.join(', ');
            pendingPairings = pending;
            const original: ChannelDraft = JSON.parse(savedDraft);
            for (const [field, value] of Object.entries({
                app_id: config.feishu_app_id, domain: config.feishu_domain, base_url: config.weixin_base_url,
            })) {
                if (!value) continue;
                if (editing.provider_config[field] === original.provider_config[field]) editing.provider_config[field] = value;
                original.provider_config[field] = value;
            }
            savedDraft = JSON.stringify(original);
            accessFailed = false;
        } catch {
            if (current() && !quiet) accessFailed = true;
        } finally {
            if (current()) accessLoading = false;
        }
    }
    async function persistBlockUnknownDmChange() {
        if (!baseline?.connection_id || !editing || !isNativeImKind(editing.kind) || accessBlocked || busy) return;
        const version = editorVersion;
        const nextBlock = blockUnknownDm;
        const channelId = baseline.connection_id;
        accessSaving = true;
        editorError = '';
        try {
            await api(`/api/messaging-channels/${encodeURIComponent(channelId)}/access`, {
                method: 'PUT',
                headers: accessTag ? { 'If-Match': accessTag } : undefined,
                body: JSON.stringify({ open_dm: !nextBlock }),
            });
            if (!disposed && version === editorVersion) await loadChannelAccess(channelId, version);
        } catch (cause) {
            if (!disposed && version === editorVersion) {
                blockUnknownDm = !nextBlock;
                editorError = messagingErrorKey(cause);
                if (editorError === 'messaging.accessChanged') await loadChannelAccess(channelId, version);
            }
        } finally {
            if (!disposed && version === editorVersion) accessSaving = false;
        }
    }
    async function approvePairing(code: string) {
        if (!baseline || busy || accessBlocked) return;
        const version = editorVersion, id = baseline.connection_id;
        accessSaving = true;
        editorError = '';
        try {
            const receipt = await api<{ channel_id: string; approved_sender: string }>(
                `/api/messaging-channels/${encodeURIComponent(id)}/pairing/approve`,
                { method: 'POST', body: JSON.stringify({ code }) },
            );
            if (disposed || version !== editorVersion) return;
            const sender = receipt?.approved_sender;
            if (receipt?.channel_id !== id || typeof sender !== 'string' || !sender.trim()) {
                editorError = 'messaging.invalidResponse';
                return;
            }
            await loadChannelAccess(id, version);
        } catch (cause) {
            if (disposed || version !== editorVersion) return;
            editorError = messagingErrorKey(cause);
            if (editorError === 'messaging.inactivePairing') await loadChannelAccess(id, version);
        } finally {
            if (!disposed && version === editorVersion) accessSaving = false;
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
            if (disposed || version !== editorVersion) return;
            const qrcode = res?.qr?.qrcode ?? '';
            qrCodeUrl = res?.qr?.qrcode_img_content ?? '';
            if (!qrcode || !qrCodeUrl) { editorError = 'messaging.invalidResponse'; return; }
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

    // A refresh nobody asked for keeps the message about the user's last action.
    let workerReadFailed = false;
    async function loadWorker(keepDraft = false, quiet = false) {
        const version = ++workerVersion; if (!quiet) { workerLoading = true; workerNotice = ''; }
        try {
            const value = await workerRead.run(async signal => workerSnapshot(await api('/api/messaging-channel-worker', { signal })));
            if (value && !disposed) {
                if (keepDraft && workerDirty && settings) {
                    settings.running = value.running;
                    return;
                }
                settings = value; draft = workerDraft(value); token = ''; clearToken = false; if (!quiet || workerReadFailed) workerError = workerNotice = '';
                workerReadFailed = false;
            }
        } catch (cause) { if (!disposed && version === workerVersion) { workerReadFailed = true; showWorkerError(cause); } }
        finally { if (!disposed && version === workerVersion) workerLoading = false; }
    }
    let channelsReadFailed = false;
    async function loadChannels() {
        if (connectionNotice === 'messaging.setupRequired') connectionNotice = '';
        const version = ++channelsVersion; channelsLoading = true;
        try {
            const value = await channelsRead.run(async signal => channelsSnapshot(await api('/api/messaging-channels', { signal })));
            if (value && !disposed) {
                channels = value; channelsLoaded = true;
                if (channelsReadFailed) { channelsReadFailed = false; connectionError = ''; }
            }
        } catch (cause) { if (!disposed && version === channelsVersion) { channelsReadFailed = true; connectionError = messagingErrorKey(cause) === 'messaging.authError' ? 'messaging.authError' : 'messaging.loadError'; } }
        finally { if (!disposed && version === channelsVersion) channelsLoading = false; }
    }
    async function confirmDiscard() {
        confirming = true;
        const approved = await confirmation.ask({ title: t($locale, 'models.discard'), description: t($locale, 'messaging.reloadHint'), confirmLabel: t($locale, 'models.discard'), destructive: true });
        confirming = false; return approved && !disposed;
    }
    onCoreChange(['channels'], () => Promise.all([loadWorker(true, true), loadChannels()]), () => busy || !!editing || workerLoading || channelsLoading);
    // A pairing code arrives while the channel is open. The form stays usable, and keeps what is being typed.
    onCoreChange(['channels'], () => {
        if (baseline?.connection_id && editing && isNativeImKind(editing.kind)) return loadChannelAccess(baseline.connection_id, editorVersion, true);
    }, () => busy || accessLoading);
    async function reloadWorker() {
        if (busy || editing) return; if (workerDirty && !await confirmDiscard()) return;
        await loadWorker();
    }
    onMount(() => {
        void Promise.all([loadWorker(), loadChannels()]);
        return () => { disposed = true; ++editorVersion; workerRead.cancel(); channelsRead.cancel(); token = ''; };
    });
    async function saveWorker(event: SubmitEvent) {
        event.preventDefault(); if (busy || workerLoading || editing || !settings || !draft || !workerDirty) return;
        let payload;
        try { payload = workerPayload(draft, settings, token, clearToken); } catch (cause) { showWorkerError(cause); return; }
        saving = true; workerError = ''; workerNotice = ''; workerRead.cancel(); channelsRead.cancel(); ++workerVersion; ++channelsVersion; workerLoading = false; channelsLoading = false;
        try {
            const value = workerSnapshot(await api('/api/messaging-channel-worker', { method: 'PUT', body: JSON.stringify(payload) }));
            if (!disposed) {
                settings = value; draft = workerDraft(value); token = ''; clearToken = false;
                workerNotice = 'messaging.saved';
                await loadChannels();
            }
        } catch (cause) { if (!disposed) showWorkerError(cause); }
        finally { if (!disposed) saving = false; }
    }
    function formatEpochMs(ms: number): string {
        if (!ms || !Number.isFinite(ms)) return '';
        try {
            return resultTime(new Date(ms).toISOString(), $locale);
        } catch {
            return '';
        }
    }

    async function loadChannelHistory(channelId: string) {
        const version = ++historyVersion;
        historyLoading = true;
        historyError = '';
        try {
            const list = await listMessagingChannelConversations(channelId, api);
            if (disposed || version !== historyVersion) return;
            historyConversations = list;
            if (list.length === 0) {
                selectedHistorySessionId = '';
                historyMessages = [];
                historyMessagesError = '';
            } else {
                const keep = list.some(c => c.session_id === selectedHistorySessionId);
                const nextId = keep ? selectedHistorySessionId : list[0].session_id;
                await selectHistoryConversation(channelId, nextId, version);
            }
        } catch (cause) {
            if (!disposed && version === historyVersion) {
                historyError = messagingErrorKey(cause);
            }
        } finally {
            if (!disposed && version === historyVersion) historyLoading = false;
        }
    }

    async function selectHistoryConversation(channelId: string, sessionId: string, expectedVersion = historyVersion) {
        selectedHistorySessionId = sessionId;
        historyMessagesLoading = true;
        historyMessagesError = '';
        try {
            const msgs = await listMessagingChannelMessages(channelId, sessionId, api);
            if (disposed || expectedVersion !== historyVersion || selectedHistorySessionId !== sessionId) return;
            historyMessages = msgs;
        } catch (cause) {
            if (!disposed && expectedVersion === historyVersion && selectedHistorySessionId === sessionId) {
                historyMessagesError = messagingErrorKey(cause);
                historyMessages = [];
            }
        } finally {
            if (!disposed && expectedVersion === historyVersion && selectedHistorySessionId === sessionId) {
                historyMessagesLoading = false;
            }
        }
    }

    function resetTransientEditorState() {
        wizardChecklist = {}; wizardCreatedChannel = undefined;
        channelSecret = ''; blockUnknownDm = true; accessLoading = false; accessSaving = false;
        ++accessVersion;
        accessTag = accessConfig = ''; accessFailed = false; savedAllowedUsers = ''; accessAllowedUsersText = ''; pendingPairings = [];
        qrLoading = false; qrCodeUrl = ''; qrStatusKey = ''; qrCopyNotice = '';
        editorError = ''; copyNotice = '';
    }
    function resetHistoryState() {
        historyConversations = []; historyLoading = false; historyError = '';
        selectedHistorySessionId = ''; historyMessages = []; historyMessagesLoading = false; historyMessagesError = '';
        ++historyVersion;
    }
    async function persistChannelAccess(payload: ReturnType<typeof channelPayload>) {
        if (!isNativeImKind(payload.kind)) return;
        const body: Record<string, unknown> = {};
        if (!baseline) body.open_dm = !blockUnknownDm;
        if (accessAllowedUsersText !== savedAllowedUsers) body.allowed_users = allowedUsers(accessAllowedUsersText);
        const original = baseline ? (JSON.parse(savedDraft) as ChannelDraft).provider_config : {};
        const fields = payload.kind === 'weixin'
            ? (baseline ? { base_url: 'weixin_base_url' } : {})
            : { app_id: 'feishu_app_id', domain: 'feishu_domain' };
        for (const [field, key] of Object.entries(fields)) {
            const value = payload.provider_config[field];
            if (typeof value === 'string' && value !== original[field]) body[key] = value.trim();
        }
        if (Object.keys(body).length) {
            await api(`/api/messaging-channels/${encodeURIComponent(payload.connection_id)}/access`, {
                method: 'PUT', headers: accessTag ? { 'If-Match': accessTag } : undefined, body: JSON.stringify(body),
            });
        }
    }
    function upsertLocalChannel(receipt: Channel) {
        channels = channels.some(c => c.connection_id === receipt.connection_id)
            ? channels.map(c => c.connection_id === receipt.connection_id ? receipt : c)
            : [...channels, receipt];
    }

    async function open(channel?: Channel, preferredKind?: string, initialTab: 'config' | 'history' = 'config') {
        if (busy || editing) return;
        const snapshot = channel ? $state.snapshot(channel) : undefined;
        baseline = snapshot ? structuredClone(snapshot) : undefined;
        editing = snapshot ? channelDraft(snapshot) : defaultChannelDraft(preferredKind ?? 'telegram');
        savedDraft = JSON.stringify(editing);
        editorTab = snapshot ? initialTab : 'config';
        resetHistoryState();
        wizardStep = snapshot ? 1 : (preferredKind ? 2 : 1);
        resetTransientEditorState();
        connectionNotice = '';
        const version = ++editorVersion;
        await tick(); if (!disposed) dialog.showModal();
        if (snapshot?.connection_id) {
            if (isNativeImKind(snapshot.kind)) void loadChannelAccess(snapshot.connection_id, version);
            if (initialTab === 'history') void loadChannelHistory(snapshot.connection_id);
        }
    }
    function resetWizardForAnother() {
        if (busy) return;
        baseline = undefined;
        editing = defaultChannelDraft('telegram');
        savedDraft = JSON.stringify(editing);
        wizardStep = 1;
        resetTransientEditorState();
        ++editorVersion;
    }
    async function close(event?: Event) {
        event?.preventDefault(); if (busy) return;
        const version = editorVersion;
        if (editorDirty && !await confirmDiscard()) return;
        if (disposed || editorVersion !== version) return;
        dialog.close(); editing = undefined; baseline = undefined; wizardStep = 1; editorTab = 'config';
        resetHistoryState(); resetTransientEditorState(); ++editorVersion;
    }
    function closeForNavigation() {
        if (dialog?.open) dialog.close();
        editing = undefined; baseline = undefined; wizardStep = 1; editorTab = 'config';
        resetHistoryState(); resetTransientEditorState(); ++editorVersion;
    }
    function isSafeAttachmentUri(uri: string): boolean {
        return uri.startsWith('/api/') || uri.startsWith('https://') || uri.startsWith('http://');
    }
    function formatAttachmentSize(bytes: number): string {
        if (!bytes || bytes <= 0) return '';
        if (bytes < 1024) return `${bytes} B`;
        if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
        return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
    }
    async function saveConnection(payload: ReturnType<typeof channelPayload>) {
        try {
            const response = await api('/api/messaging-channels', {
                method: 'PUT',
                headers: baseline ? { 'If-Match': '*' } : { 'If-None-Match': '*' },
                body: JSON.stringify(payload),
            });
            return channelReceipt(response, payload);
        } catch (cause) {
            if (cause instanceof ApiError && cause.status === 412) throw new MessagingError('messaging.channelChanged');
            throw cause;
        }
    }
    async function revealWorker() {
        await close();
        if (disposed || editing) return;
        workerOpen = true;
        await tick();
        workerPanel?.querySelector('summary')?.focus({ preventScroll: true });
        workerPanel?.scrollIntoView({ block: 'nearest' });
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
            const receipt = await saveConnection(payload);
            await persistChannelAccess(payload);
            await loadWorker(true);
            if (disposed) return;
            upsertLocalChannel(receipt);
            wizardCreatedChannel = receipt; savedDraft = JSON.stringify(editing); channelSecret = '';
            connectionNotice = 'messaging.saved'; wizardStep = 4;
            void loadChannels();
        } catch (cause) { if (!disposed) editorError = messagingErrorKey(cause); }
        finally { if (!disposed) saving = false; }
    }
    async function saveChannel(event: SubmitEvent) {
        event.preventDefault(); if (busy || !editing || accessBlocked || qrLoading) return;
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
            // Reject a stale access edit before changing the connection.
            if (baseline) await persistChannelAccess(payload);
            if (disposed || version !== editorVersion) return;
            const receipt = await saveConnection(payload);
            if (!baseline) await persistChannelAccess(payload);
            if (disposed || version !== editorVersion) return;
            upsertLocalChannel(receipt);
            baseline = receipt; editing = channelDraft(receipt); savedDraft = JSON.stringify(editing); channelSecret = ''; connectionNotice = 'messaging.saved';
            dialog.close(); editing = undefined; baseline = undefined; ++editorVersion;
            await Promise.all([loadChannels(), loadWorker(true)]);
        } catch (cause) {
            if (disposed || version !== editorVersion) return;
            editorError = messagingErrorKey(cause);
            if (baseline && isNativeImKind(baseline.kind)) await loadChannelAccess(baseline.connection_id, version);
        } finally { if (!disposed) saving = false; }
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
            connectionNotice = 'messaging.deleted';
            dialog.close(); editing = undefined; baseline = undefined; ++editorVersion;
            await loadChannels();
        } catch (cause) { if (!disposed) editorError = messagingErrorKey(cause); }
        finally { if (!disposed) saving = false; }
    }
    async function testChannel(channel: Channel) {
        if (busy || testingId) return;
        testingId = channel.connection_id;
        connectionError = '';
        connectionNotice = '';
        try {
            const result = await api<{ ok?: boolean; connectivity_checked?: boolean }>(`/api/messaging-channels/${encodeURIComponent(channel.connection_id)}/test`, { method: 'POST', body: '{}' });
            if (disposed) return;
            if (result?.ok !== true) connectionError = 'messaging.testFailed';
            else connectionNotice = result.connectivity_checked ? 'messaging.testOk' : 'messaging.configuredOnly';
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

{#snippet providerIcon(kind: string, size = 18, large = false)}
    <span class="im-icon-badge" class:im-icon-lg={large} data-accent={providerAccent(kind)} aria-hidden="true">
        {#if kind === 'telegram'}
            <svg viewBox="0 0 24 24" width={size} height={size} fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m22 2-7 20-4-9-9-4Z"/><path d="M22 2 11 13"/></svg>
        {:else if kind === 'feishu' || kind === 'lark'}
            <svg viewBox="0 0 24 24" width={size} height={size} fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M13 2 3 14h9l-1 8 10-12h-9l1-8z"/></svg>
        {:else}
            <svg viewBox="0 0 24 24" width={size} height={size} fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 11.5a8.38 8.38 0 0 1-.9 3.8 8.5 8.5 0 0 1-7.6 4.7 8.38 8.38 0 0 1-3.8-.9L3 21l1.9-5.7a8.38 8.38 0 0 1-.9-3.8 8.5 8.5 0 0 1 4.7-7.6 8.38 8.38 0 0 1 3.8-.9h.5a8.48 8.48 0 0 1 8 8v.5z"/></svg>
        {/if}
    </span>
{/snippet}

{#snippet checkSvg(size = 12)}
    <PrototypeIcon name="check" size={size} />
{/snippet}

{#snippet setupGuideCard(kind: string)}
    {#if setupGuideSteps(kind).length > 0}
        <details class="im-guide-card" open={wizardMode}>
            <summary class="disclosure-toggle im-card-title">{t($locale, 'messaging.guide.title')}</summary>
            <ol class="im-guide-steps">
                {#each setupGuideSteps(kind) as stepKey, index (stepKey)}
                    <li class="im-guide-step">
                        <span class="im-step-badge" data-accent={providerAccent(kind)} aria-hidden="true">{index + 1}</span>
                        <span class="im-step-text">{t($locale, stepKey)}</span>
                    </li>
                {/each}
            </ol>
        </details>
    {/if}
{/snippet}

{#snippet qrLinkRow(centered = false)}
    {#if qrCodeUrl}
        <div class="im-qr-link-row" class:im-qr-link-centered={centered}>
            <code>{qrCodeUrl}</code>
            <button type="button" onclick={copyQrLink}>{t($locale, 'messaging.copyLink')}</button>
        </div>
        {#if qrCopyNotice}<p role="status" class="muted">{t($locale, qrCopyNotice)}</p>{/if}
    {/if}
{/snippet}

{#snippet pairingToggle(livePersist = false)}
    <div class="im-pairing-row-head">
        <label class="toggle im-pairing-toggle">
            <input type="checkbox" role="switch" disabled={busy || accessBlocked}
                checked={blockUnknownDm} onchange={event => {
                    blockUnknownDm = event.currentTarget.checked;
                    if (livePersist) void persistBlockUnknownDmChange();
                }} />
            <span>{t($locale, 'messaging.blockUnknownDmPairing')}</span>
        </label>
        <span class="im-pairing-pill" data-state={blockUnknownDm ? 'on' : 'off'}>
            <span class="im-status-dot" aria-hidden="true"></span>
            {t($locale, blockUnknownDm ? 'messaging.pairingStatusOn' : 'messaging.pairingStatusOff')}
        </span>
    </div>
    <p class="muted im-helper-text">{t($locale, 'messaging.blockUnknownDmPairingDetail')}</p>
{/snippet}

{#snippet actions()}
    <RefreshButton loading={channelsLoading} disabled={busy} refresh={() => { connectionError = connectionNotice = ''; void loadChannels(); }} />
    <PageAction primary disabled={busy} onclick={() => open()} label={t($locale, 'messaging.add')} />
{/snippet}

<section class="im-section" id="channels">
    <header class="im-header">
        <p class="muted">{t($locale, 'messaging.hint')}</p>
        {#if !place}<div class="im-header-actions">{@render actions()}</div>{/if}
    </header>

    <div class="im-quick-block">
        <span class="im-eyebrow">{t($locale, 'messaging.quickConnect')}</span>
        <div class="im-quick-grid">
            {#each quickPlatforms as p (p.kind)}
                <button type="button" class="im-quick-card" disabled={busy} onclick={() => open(undefined, p.kind)}>
                    {@render providerIcon(p.kind, 18)}
                    <strong>{t($locale, p.labelKey)}</strong>
                    <span class="im-quick-plus" aria-hidden="true"><PrototypeIcon name="plus" size={15} /></span>
                    <small>{t($locale, p.tagKey)}</small>
                </button>
            {/each}
        </div>
    </div>

    {#if channelsLoading && !channelsLoaded}<p role="status" class="muted">{t($locale, 'remote.loading')}</p>{/if}
    {#if connectionError}<p role="alert" class="error">{t($locale, connectionError)}</p>{/if}
    {#if connectionNotice}<p role="status" class="im-notice">{t($locale, connectionNotice)}</p>{/if}

    {#if channelsLoaded}
        <div class="card im-channel-list">
            {#each channels as channel (channel.connection_id)}
                <article class="im-channel-card">
                    <div class="im-channel-main">
                        {@render providerIcon(channel.kind, 17)}
                        <div class="im-channel-info">
                            <div class="im-channel-title-row">
                                <strong>{channel.display_name || channel.connection_id}</strong>
                                <span class="im-status-pill" data-tone={statusTone(channel)}>
                                    <span class="im-status-dot"></span>
                                    {channel.enabled ? ['connected','degraded','awaiting_verification','ready','disabled'].includes(channel.state) ? t($locale, `messaging.${channel.state}`) : channel.state : t($locale, 'remote.disabled')}
                                </span>
                                {#if channel.has_webhook_secret}
                                    <span class="im-meta-pill">{t($locale, 'messaging.vaultProtected')}</span>
                                {/if}
                            </div>
                            <div class="im-channel-sub">
                                <span>{providerName(channel.kind)}</span>
                                <span aria-hidden="true">·</span>
                                <span>{providerTransportBadge(channel.kind)}</span>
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
                        <button type="button" disabled={busy || !!testingId} onclick={() => open(channel, undefined, 'config')}>{t($locale, 'messaging.configure')}</button>
                        <button type="button" disabled={busy || !!testingId} onclick={() => open(channel, undefined, 'history')}>{t($locale, 'messaging.tabHistory')}</button>
                        <button type="button" disabled={busy || !!testingId} onclick={() => void testChannel(channel)}>{t($locale, testingId === channel.connection_id ? 'messaging.testing' : 'messaging.test')}</button>
                    </div>
                </article>
            {:else}
                <p class="muted im-empty">{t($locale, 'messaging.empty')}</p>
            {/each}
        </div>
    {/if}

    <details class="card im-worker-disclosure" bind:this={workerPanel} bind:open={workerOpen}>
        <summary class="disclosure-toggle">
            <span>{t($locale, 'messaging.worker')}</span>
            {#if settings?.running !== undefined}
                <span class="im-status-pill" data-tone={settings.running ? 'ok' : 'paused'}>
                    <span class="im-status-dot" aria-hidden="true"></span>
                    {t($locale, settings.running ? 'messaging.running' : 'messaging.paused')}
                </span>
            {/if}
        </summary>
        <form onsubmit={saveWorker} aria-busy={workerLoading || saving} class="im-worker-form" oninput={() => { workerError = ''; workerNotice = ''; }}>
            <div class="im-worker-head">
                <span class="muted">{t($locale, 'messaging.workerHint')}</span>
                <RefreshButton loading={workerLoading} disabled={busy || !!editing} refresh={reloadWorker} />
            </div>
            {#if workerLoading && !settings}<p role="status">{t($locale, 'remote.loading')}</p>{/if}
            {#if draft && settings}
                <fieldset disabled={busy || workerLoading || !!editing}>
                    <label class="toggle"><input type="checkbox" role="switch" bind:checked={draft.enabled} />{t($locale, 'messaging.enabled')}</label>
                    <label>{t($locale, 'messaging.project_root')}
                        <input name="project_root" bind:value={draft.project_root} autocomplete="off" spellcheck="false"
                            aria-describedby="im-project-hint" aria-invalid={workerError === 'messaging.workspaceUnavailable'}/>
                    </label>
                    <small class="muted" id="im-project-hint">{t($locale, 'messaging.projectHint')}</small>
                    <div class="im-worker-limits">
                        <label>{t($locale, 'messaging.poll_seconds')}<input name="poll_seconds" bind:value={draft.poll_seconds} inputmode="numeric" /></label>
                        <label>{t($locale, 'messaging.turn_timeout_seconds')}<input name="turn_timeout_seconds" bind:value={draft.turn_timeout_seconds} inputmode="numeric" /></label>
                    </div>
                    <details class="im-service-options" bind:open={serviceOpen}>
                        <summary class="disclosure-toggle">{t($locale, 'messaging.serviceOptions')}</summary>
                        <label>{t($locale, 'messaging.backend_url')}<input name="backend_url" bind:value={draft.backend_url} placeholder="https://api.example.com" autocomplete="off" spellcheck="false" /></label>
                        <label>{t($locale, 'messaging.token')}<input type="password" bind:value={token} disabled={clearToken} autocomplete="new-password" spellcheck="false" /></label>
                        {#if settings.has_access_token}
                            <small class="muted">{t($locale, 'messaging.tokenSaved')} · {t($locale, 'messaging.tokenHint')}</small>
                            <label class="toggle"><input type="checkbox" role="switch" checked={clearToken} onchange={e => { clearToken = e.currentTarget.checked; if (clearToken) token = ''; }} />{t($locale, 'messaging.clearToken')}</label>
                        {/if}
                        <label>{t($locale, 'messaging.execution_backend')}<select bind:value={draft.execution_backend}><option value={settings.execution_backend === 'nola-v2' ? 'nola-v2' : 'nola'}>Nola</option>{#if draft.execution_backend !== 'nola' && draft.execution_backend !== 'nola-v2'}<option value={draft.execution_backend}>{draft.execution_backend}</option>{/if}</select></label>
                    </details>
                    <div class="im-worker-actions">
                        {#if workerNotice}<span role="status" class="muted">{t($locale, workerNotice)}</span>{/if}
                        <button type="submit" class="primary" disabled={!workerDirty}>{t($locale, saving ? 'models.saving' : 'models.save')}</button>
                    </div>
                </fieldset>
            {/if}
            {#if workerError}<p class="error" role="alert">{t($locale, workerError)}</p>{/if}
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
                    <button type="button" class="im-close-btn" aria-label={t($locale, 'shell.cancel')} disabled={busy} onclick={() => close()}><PrototypeIcon name="close" size={16} /></button>
                </div>

                <nav class="im-stepper" aria-label={t($locale, 'messaging.wizard.title')}>
                    {#each wizardSteps as item, idx (item.step)}
                        {@const completed = item.step < wizardStep || wizardStep === 4}
                        {@const active = item.step === wizardStep && wizardStep < 4}
                        {@const clickable = item.step < wizardStep && wizardStep < 4 && !busy && !qrLoading}
                        {#if idx > 0}
                            <span class="im-step-line" class:done={item.step <= wizardStep} aria-hidden="true"></span>
                        {/if}
                        {#if clickable}
                            <button type="button" class="im-step-node" class:completed class:active onclick={() => { editorError = ''; wizardStep = item.step; }}>
                                <span class="im-step-dot" aria-hidden="true">{@render checkSvg()}</span>
                                <span class="im-step-label">{t($locale, item.key)}</span>
                            </button>
                        {:else}
                            <div class="im-step-node" class:completed class:active aria-current={active ? 'step' : undefined}>
                                <span class="im-step-dot" aria-hidden="true">{#if completed}{@render checkSvg()}{:else}{item.step}{/if}</span>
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
                                    {@render providerIcon(p.kind, 22, true)}
                                    <span class="im-platform-check" class:visible={selected} aria-hidden="true">{@render checkSvg()}</span>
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
                            {@render providerIcon(editing.kind, 18)}
                            <div>
                                <h3>{t($locale, 'messaging.wizard.step2Title', { platform: providerName(editing.kind) })}</h3>
                                <p class="muted">{providerTransportBadge(editing.kind)}</p>
                            </div>
                        </div>
                        {#if extLink}
                            <a class="im-ext-link" href={extLink.url} target="_blank" rel="noopener noreferrer">
                                <span>{t($locale, extLink.labelKey)}</span>
                                <PrototypeIcon name="external" size={13} />
                            </a>
                        {:else}
                            <span class="im-meta-pill">{t($locale, 'messaging.wizard.weixinReadyHint')}</span>
                        {/if}
                    </div>

                    {@render setupGuideCard(editing.kind)}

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
                                    <span class="im-check-box" aria-hidden="true">{#if wizardChecklist[checkKey]}{@render checkSvg(11)}{/if}</span>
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
                                    <PrototypeIcon name="check" size={32} />
                                {:else}
                                    <svg viewBox="0 0 24 24" width="32" height="32" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="7" height="7" rx="1"/><rect x="14" y="3" width="7" height="7" rx="1"/><rect x="3" y="14" width="7" height="7" rx="1"/><path d="M14 14h3v3h-3z"/><path d="M17 17h4v4h-4z"/><path d="M14 20h1"/></svg>
                                {/if}
                            </div>

                            {#if qrStatusKey}
                                <p role="status" class="im-weixin-poll-pill" data-state={qrStatusKey === 'messaging.weixinQrConfirmed' ? 'ok' : qrStatusKey === 'messaging.weixinQrExpired' ? 'warn' : 'waiting'}>
                                    {#if qrLoading && qrStatusKey === 'messaging.weixinQrWaiting'}<span class="im-pulse-dot" aria-hidden="true"></span>{/if}
                                    {t($locale, qrStatusKey)}
                                </p>
                            {/if}

                            {@render qrLinkRow(true)}

                            <button type="button" class="primary" disabled={busy || qrLoading} onclick={() => void startWeixinQr()}>
                                {qrCodeUrl ? t($locale, 'messaging.wizard.weixinQrRetry') : t($locale, 'messaging.weixinQrStart')}
                            </button>
                        </div>

                        <div class="im-group-card">
                            <h4 class="im-card-title">{t($locale, 'messaging.accessTitle')}</h4>
                            {@render pairingToggle(false)}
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

                                <div class="im-group-card">
                                    <h4 class="im-card-title">{t($locale, 'messaging.accessTitle')}</h4>
                                    {@render pairingToggle(false)}
                                </div>

                                <div class="im-vault-note">
                                    <PrototypeIcon name="shield" size={16} />
                                    <span>{t($locale, 'messaging.wizard.vaultNote')}</span>
                                </div>
                            </fieldset>
                        </form>
                    {/if}
                {:else}
                    {@const created = wizardCreatedChannel}
                    <div class="im-done-hero">
                        <span class="im-done-badge" aria-hidden="true">
                            <PrototypeIcon name="check" size={28} />
                        </span>
                        <h3>{t($locale, 'messaging.wizard.doneTitle')}</h3>
                        <p class="muted">{t($locale, settings?.running === false ? 'messaging.wizard.paused' : 'messaging.wizard.doneSubtitle')}</p>
                    </div>

                    {#if created}
                        <div class="im-done-summary">
                            {@render providerIcon(created.kind, 18)}
                            <div class="im-channel-info">
                                <div class="im-channel-title-row">
                                    <strong>{created.display_name || created.connection_id}</strong>
                                    <span class="im-status-pill" data-tone={settings?.running === false ? 'paused' : statusTone(created)}>
                                        <span class="im-status-dot"></span>{t($locale, settings?.running === false ? 'messaging.paused' : created.state === 'connected' ? 'messaging.connected' : 'messaging.ready')}
                                    </span>
                                    <span class="im-meta-pill">{providerTransportBadge(created.kind)}</span>
                                    {#if created.has_webhook_secret}<span class="im-meta-pill">{t($locale, 'messaging.vaultProtected')}</span>{/if}
                                </div>
                                <div class="im-channel-sub">
                                    <span>{providerName(created.kind)}</span>
                                    <span aria-hidden="true">·</span>
                                    <code>{created.connection_id}</code>
                                </div>
                            </div>
                        </div>
                    {/if}

                    {#if settings?.running === false}
                        <div class="im-guide-card">
                            <button type="button" class="primary" disabled={busy} onclick={revealWorker}>{t($locale, 'messaging.worker')}</button>
                        </div>
                    {:else if settings?.running && blockUnknownDm}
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
                                {t($locale, saving ? 'models.saving' : 'models.save')}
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
        <form class="im-editor" onsubmit={saveChannel} aria-busy={saving}>
            <header class="im-dialog-header">
                <div class="im-dialog-title">
                    {@render providerIcon(editing.kind, 18)}
                    <div>
                        <h2 id="messaging-editor-title">{editing.display_name || providerName(editing.kind)}</h2>
                        <p class="muted">{providerName(editing.kind)} · {providerTransportBadge(editing.kind)} · {editing.connection_id || t($locale, 'messaging.add')}</p>
                    </div>
                </div>
                <button type="button" class="im-close-btn" aria-label={t($locale, 'shell.cancel')} disabled={busy} onclick={() => close()}><PrototypeIcon name="close" size={16} /></button>
            </header>

            {#if baseline}
                <div class="tabs" use:slideTabs={editorTab} role="tablist" aria-label={t($locale, 'messaging.title')}>
                    <button
                        type="button"
                        role="tab"
                        aria-selected={editorTab === 'config'}
                        tabindex={editorTab === 'config' ? 0 : -1}
                        onclick={() => { editorTab = 'config'; }}
                    >
                        {t($locale, 'messaging.tabConfig')}
                    </button>
                    <button
                        type="button"
                        role="tab"
                        aria-selected={editorTab === 'history'}
                        tabindex={editorTab === 'history' ? 0 : -1}
                        onclick={() => {
                            editorTab = 'history';
                            if (baseline?.connection_id && historyConversations.length === 0 && !historyLoading) {
                                void loadChannelHistory(baseline.connection_id);
                            }
                        }}
                    >
                        {t($locale, 'messaging.tabHistory')}
                        {#if historyConversations.length > 0}
                            <span class="im-subtab-count">{historyConversations.length}</span>
                        {/if}
                    </button>
                </div>
            {/if}

            {#if editorError}<p class="error" role="alert">{t($locale, editorError)}</p>{/if}

            <div class="im-editor-body">
            {#if editorTab === 'history' && baseline}
                {@const activeConv = historyConversations.find(c => c.session_id === selectedHistorySessionId)}
                <section class="im-history-panel">
                    <div class="im-history-toolbar">
                        <span class="im-history-count muted">
                            {historyConversations.length > 0 ? `${historyConversations.length}` : ''}
                        </span>
                        <RefreshButton loading={historyLoading} label={t($locale, 'messaging.historyRefresh')} refresh={() => { if (baseline) void loadChannelHistory(baseline.connection_id); }} />
                    </div>

                    {#if historyError}<p class="error" role="alert">{t($locale, historyError)}</p>{/if}
                    {#if historyLoading && historyConversations.length === 0}
                        <p role="status" class="muted">{t($locale, 'remote.loading')}</p>
                    {:else if historyConversations.length === 0}
                        <p class="muted im-empty">{t($locale, 'messaging.historyEmpty')}</p>
                    {:else}
                        <div class="im-history-grid">
                            <div class="im-history-list">
                                {#each historyConversations as conv (conv.session_id)}
                                    {@const isSelected = conv.session_id === selectedHistorySessionId}
                                    <button
                                        type="button"
                                        class="im-conv-item"
                                        class:selected={isSelected}
                                        onclick={() => baseline && void selectHistoryConversation(baseline.connection_id, conv.session_id)}
                                    >
                                        <div class="im-conv-top">
                                            <strong class="im-conv-title">{conv.title || conv.sender || conv.chat_id || conv.session_id}</strong>
                                            <span class="im-meta-pill">{t($locale, 'messaging.messageCount', { count: String(conv.message_count) })}</span>
                                        </div>
                                        {#if conv.sender || conv.chat_id}
                                            <div class="im-conv-meta">
                                                {#if conv.sender}<span>{conv.sender}</span>{/if}
                                                {#if conv.sender && conv.chat_id && conv.sender !== conv.chat_id}<span aria-hidden="true">·</span>{/if}
                                                {#if conv.chat_id && conv.chat_id !== conv.sender}<code>{conv.chat_id}</code>{/if}
                                            </div>
                                        {/if}
                                        {#if conv.last_message_preview}
                                            <p class="im-conv-preview">{conv.last_message_preview}</p>
                                        {/if}
                                        {#if conv.updated_at_ms || conv.created_at_ms}
                                            <span class="im-conv-time">{formatEpochMs(conv.updated_at_ms || conv.created_at_ms)}</span>
                                        {/if}
                                    </button>
                                {/each}
                            </div>

                            <div class="im-transcript-pane">
                                {#if activeConv}
                                    <div class="im-transcript-head">
                                        <div class="im-transcript-head-info">
                                            <strong>{activeConv.title || activeConv.sender || activeConv.chat_id || activeConv.session_id}</strong>
                                            <span class="muted">{activeConv.sender || activeConv.chat_id || activeConv.session_id}</span>
                                        </div>
                                        <a
                                            class="im-open-chat-btn"
                                            href={`/chat?conversation=${encodeURIComponent(activeConv.session_id)}`}
                                            onclick={closeForNavigation}
                                        >
                                            {t($locale, 'messaging.openInChat')}
                                        </a>
                                    </div>

                                    {#if historyMessagesError}
                                        <p class="error" role="alert">{t($locale, historyMessagesError)}</p>
                                    {:else if historyMessagesLoading}
                                        <p role="status" class="muted">{t($locale, 'remote.loading')}</p>
                                    {:else if historyMessages.length === 0}
                                        <p class="muted im-empty">{t($locale, 'messaging.historyMessagesEmpty')}</p>
                                    {:else}
                                        <div class="im-transcript-list">
                                            {#each historyMessages as msg (`${msg.seq}-${msg.created_at_ms}`)}
                                                {@const isOutbound = msg.direction === 'outbound'}
                                                {#if isOutbound}
                                                    <article class="im-chat-msg assistant">
                                                        <div class="im-nola-mark">
                                                            <span class="im-nola-glyph" aria-hidden="true">n</span>
                                                            <span class="im-nola-name">Nola</span>
                                                        </div>
                                                        <div class="im-chat-prose">
                                                            <Markdown prose source={msg.text} streaming={false} />
                                                        </div>
                                                        {#if msg.attachments.length > 0}
                                                            <div class="im-att-list">
                                                                {#each msg.attachments as att (`${att.sha256}-${att.filename}-${att.uri}`)}
                                                                    {#if att.mime_type.startsWith('image/') && isSafeAttachmentUri(att.uri)}
                                                                        <a class="im-att-image-link" href={att.uri} target="_blank" rel="noopener noreferrer">
                                                                            <img class="im-att-image" src={att.uri} alt={att.filename || 'image'} loading="lazy" />
                                                                        </a>
                                                                    {:else if isSafeAttachmentUri(att.uri)}
                                                                        <a class="im-att-pill" href={att.uri} target="_blank" rel="noopener noreferrer">
                                                                            <span>{att.filename || att.uri}</span>
                                                                            {#if att.size_bytes > 0}<small>{formatAttachmentSize(att.size_bytes)}</small>{/if}
                                                                        </a>
                                                                    {:else}
                                                                        <span class="im-att-pill">
                                                                            <span>{att.filename || att.mime_type}</span>
                                                                            {#if att.size_bytes > 0}<small>{formatAttachmentSize(att.size_bytes)}</small>{/if}
                                                                        </span>
                                                                    {/if}
                                                                {/each}
                                                            </div>
                                                        {/if}
                                                        {#if msg.created_at_ms}
                                                            <div class="im-chat-meta">
                                                                <time>{formatEpochMs(msg.created_at_ms)}</time>
                                                            </div>
                                                        {/if}
                                                    </article>
                                                {:else}
                                                    <article class="im-chat-msg user">
                                                        {#if msg.text}
                                                            <div class="im-user-bubble">
                                                                <p class="im-user-text">{msg.text}</p>
                                                            </div>
                                                        {/if}
                                                        {#if msg.attachments.length > 0}
                                                            <div class="im-att-list user-att">
                                                                {#each msg.attachments as att (`${att.sha256}-${att.filename}-${att.uri}`)}
                                                                    {#if att.mime_type.startsWith('image/') && isSafeAttachmentUri(att.uri)}
                                                                        <a class="im-att-image-link" href={att.uri} target="_blank" rel="noopener noreferrer">
                                                                            <img class="im-att-image" src={att.uri} alt={att.filename || 'image'} loading="lazy" />
                                                                        </a>
                                                                    {:else if isSafeAttachmentUri(att.uri)}
                                                                        <a class="im-att-pill" href={att.uri} target="_blank" rel="noopener noreferrer">
                                                                            <span>{att.filename || att.uri}</span>
                                                                            {#if att.size_bytes > 0}<small>{formatAttachmentSize(att.size_bytes)}</small>{/if}
                                                                        </a>
                                                                    {:else}
                                                                        <span class="im-att-pill">
                                                                            <span>{att.filename || att.mime_type}</span>
                                                                            {#if att.size_bytes > 0}<small>{formatAttachmentSize(att.size_bytes)}</small>{/if}
                                                                        </span>
                                                                    {/if}
                                                                {/each}
                                                            </div>
                                                        {/if}
                                                        <div class="im-chat-meta user-meta">
                                                            <span>{msg.sender || t($locale, 'messaging.inboundLabel')}</span>
                                                            {#if msg.created_at_ms}
                                                                <span aria-hidden="true">·</span>
                                                                <time>{formatEpochMs(msg.created_at_ms)}</time>
                                                            {/if}
                                                        </div>
                                                    </article>
                                                {/if}
                                            {/each}
                                        </div>
                                    {/if}
                                {:else}
                                    <p class="muted im-empty">{t($locale, 'messaging.historySelectPrompt')}</p>
                                {/if}
                            </div>
                        </div>
                    {/if}
                </section>

            {:else}
            {#if accessFailed && baseline && isNativeImKind(editing.kind)}
                <div class="im-access-retry" role="alert">
                    <span>{t($locale, 'messaging.accessUnavailable')}</span>
                    <button type="button" disabled={busy || accessLoading} onclick={() => baseline && loadChannelAccess(baseline.connection_id, editorVersion)}>{t($locale, 'models.reload')}</button>
                </div>
            {:else if accessLoading}
                <p class="muted" role="status">{t($locale, 'remote.loading')}</p>
            {/if}
            <fieldset disabled={busy || accessBlocked}>
                {#if !baseline}
                    <label>{t($locale, 'messaging.kind')}
                        <select value={editing.kind} onchange={event => { editing = defaultChannelDraft(event.currentTarget.value); channelSecret = ''; qrCodeUrl = ''; qrStatusKey = ''; }}>
                            {#each channelKinds as kind}<option value={kind}>{providerName(kind)}</option>{/each}
                        </select>
                    </label>
                {/if}

                {@render setupGuideCard(editing.kind)}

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
                    <div class="im-group-card">
                        <div class="row between">
                            <strong>{t($locale, 'messaging.provider.weixin')}</strong>
                            <button type="button" class="primary" disabled={busy || qrLoading} onclick={() => void startWeixinQr()}>{t($locale, 'messaging.weixinQrStart')}</button>
                        </div>
                        {#if qrStatusKey}
                            <p role="status" class="im-qr-status" data-confirmed={qrStatusKey === 'messaging.weixinQrConfirmed'}>{t($locale, qrStatusKey)}</p>
                        {/if}
                        {@render qrLinkRow(false)}
                    </div>
                {/if}

                {#if isNativeImKind(editing.kind)}
                    <div class="im-group-card">
                        <h4 class="im-card-title">{t($locale, 'messaging.accessTitle')}</h4>
                        {@render pairingToggle(true)}
                        <label>{t($locale, 'messaging.allowedUsers')}<input name="allowed_users" bind:value={accessAllowedUsersText} placeholder={t($locale, 'messaging.allowedUsersPlaceholder')} autocomplete="off" spellcheck="false" /></label>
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

            {/if}
            </div>

            {#if editorTab === 'history' && baseline}
                <footer class="im-dialog-footer">
                    <div></div>
                    <div class="actions">
                        <button type="button" class="primary" onclick={() => close()}>{t($locale, 'messaging.wizard.finish')}</button>
                    </div>
                </footer>
            {:else}
            <footer class="im-dialog-footer">
                <div>
                    {#if baseline}
                        <button type="button" class="danger" disabled={busy} onclick={() => void deleteChannel()}>{t($locale, 'messaging.delete')}</button>
                    {/if}
                </div>
                <div class="actions">
                    <button type="button" disabled={busy} onclick={() => close()}>{t($locale, 'shell.cancel')}</button>
                    <button type="submit" class="primary" disabled={busy || accessBlocked || qrLoading}>{t($locale, saving ? 'models.saving' : editing.enabled ? 'messaging.apply' : 'models.save')}</button>
                </div>
            </footer>
            {/if}
        </form>
    {/if}
</dialog>

<style>
    .im-section { display: grid; grid-template-columns: minmax(0, 1fr); gap: 18px; font-size: var(--text-panel); }
    .im-header { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 10px 14px; padding-inline: 2px; }
    .im-header p, .im-card-title, .im-dialog-title h2, .im-wizard-head-row h2, .im-wizard-section-head h3, .im-prep-banner-left h3, .im-done-hero h3, p { margin: 0; }
    .im-header p { flex: 1 1 260px; align-self: center; font-size: var(--text-panel); line-height: 1.5; }
    .im-header-actions { display: flex; align-items: center; gap: 10px; margin-inline-start: auto; }
    .im-eyebrow { font-size: var(--text-detail); font-weight: 600; letter-spacing: 0.02em; color: var(--muted); }
    .im-quick-block { display: grid; gap: 10px; }
    .im-quick-block > .im-eyebrow { padding-inline: 2px; }
    .im-channel-list { gap: 0; padding: 2px 16px; }
    .im-quick-grid { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 12px; }
    .im-quick-card { display: grid; grid-template-columns: auto minmax(0, 1fr) auto; align-items: center; gap: 8px 10px; padding: 12px 14px; overflow-wrap: anywhere; border-radius: var(--panel-radius); border: 0; background: var(--group-bg); color: var(--content); text-align: start; box-shadow: none; }
    .im-quick-card:hover:not(:disabled) { background: color-mix(in srgb, var(--content) 4%, var(--group-bg)); }
    .im-quick-card strong { font-size: var(--text-section); font-weight: 600; }
    .im-quick-card small { grid-column: 1 / -1; font-size: var(--text-detail); color: var(--muted); }
    .im-quick-plus { display: inline-flex; color: var(--muted); }
    .im-icon-badge { width: 34px; height: 34px; border-radius: 10px; flex-shrink: 0; display: inline-flex; align-items: center; justify-content: center; background: var(--accent-subtle); color: var(--content); }
    .im-icon-badge[data-accent='tg'] { background: rgba(34, 158, 217, 0.14); color: #229ED9; }
    .im-icon-badge[data-accent='fs'] { background: rgba(51, 112, 255, 0.14); color: #3370FF; }
    .im-icon-badge[data-accent='lk'] { background: rgba(0, 168, 150, 0.14); color: #009988; }
    .im-icon-badge[data-accent='wx'] { background: rgba(7, 193, 96, 0.14); color: #07C160; }
    .im-icon-lg { width: 46px; height: 46px; border-radius: 13px; }
    .im-channel-card { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 10px 14px; min-width: 0; padding-block: 12px; }
    .im-channel-card + .im-channel-card { border-top: 1px solid var(--row-divider); }
    .im-channel-main { display: flex; align-items: center; gap: 12px; flex: 1 1 300px; min-width: 0; }
    .im-channel-info { display: grid; gap: 5px; min-width: 0; }
    .im-channel-title-row { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
    .im-channel-title-row strong { font-size: var(--text-section); }
    .im-channel-sub, .im-conv-meta { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; font-size: var(--text-detail); color: var(--muted); }
    .im-channel-actions { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; flex-shrink: 0; }
    .im-status-pill, .im-meta-pill { display: inline-flex; align-items: center; padding: 3px 10px; border-radius: 999px; font-size: var(--text-detail); font-weight: 500; background: color-mix(in srgb, currentColor 11%, transparent); color: var(--muted); }
    .im-status-pill { gap: 6px; }
    .im-meta-pill { border: 1px solid var(--hairline); }
    .im-status-dot { width: 7px; height: 7px; border-radius: 50%; background: currentColor; }
    .im-status-pill[data-tone='ok'], .im-checklist-count.all-done, .im-weixin-poll-pill[data-state='ok'] { background: rgba(22, 110, 67, 0.12); border-color: transparent; color: var(--success, #166E43); }
    .im-status-pill[data-tone='warn'], .im-weixin-poll-pill[data-state='warn'] { background: rgba(148, 84, 10, 0.12); border-color: transparent; color: var(--warning, #94540A); }
    .im-notice { padding: 10px 14px; border-radius: 10px; background: rgba(22, 110, 67, 0.10); color: var(--success, #166E43); font-size: var(--text-panel); }
    .im-empty { padding: 18px; text-align: center; font-size: var(--text-panel); }
    .im-worker-disclosure { display: block; padding: 2px 16px; font-size: var(--text-panel); }
    .im-worker-disclosure > summary { min-height: 44px; font-size: var(--text-body); }
    .im-worker-form, .im-worker-form fieldset { display: grid; grid-template-columns: minmax(0, 1fr); gap: 14px; min-width: 0; border: none; padding: 0; margin: 0; }
    .im-worker-form { padding-block: 4px 14px; }
    .im-worker-form label:not(.toggle), .im-service-options[open] { display: grid; gap: 6px; min-width: 0; }
    .im-service-options[open] { gap: 14px; }
    .im-worker-form small { font-size: var(--text-detail); line-height: 1.5; margin-top: -8px; }
    .im-worker-form input:not([type="checkbox"]), .im-worker-form select { width: 100%; min-width: 0; }
    .im-worker-form input[aria-invalid="true"] { border-color: var(--danger); }
    .im-worker-limits { display: grid; gap: 12px; grid-template-columns: repeat(auto-fit, minmax(min(100%, 180px), 1fr)); align-items: end; }
    .im-worker-head, .im-worker-actions, .im-access-retry { display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap; gap: 12px; }
    .im-worker-actions { justify-content: flex-end; }
    .im-worker-head span, .im-access-retry span { flex: 1 1 240px; }
    .im-service-options { border-block: 1px solid var(--hairline); padding-block: 12px; }
    .im-worker-form p { margin: 0; }
    .im-dialog { max-width: 860px; width: min(860px, calc(100vw - 32px)); padding: 0; --im-inset: clamp(14px, 3vw, 20px); border-radius: var(--radius-card, 20px); font-size: var(--text-panel); }
    .im-dialog-header { display: flex; align-items: center; justify-content: space-between; gap: 14px; padding-bottom: 14px; border-bottom: 1px solid var(--hairline); }
    .im-dialog-title { display: flex; align-items: center; gap: 14px; }
    .im-dialog-title p { margin-top: 3px; font-size: var(--text-detail); }
    .im-close-btn { width: 34px; height: 34px; padding: 0; border-radius: 999px; display: inline-flex; align-items: center; justify-content: center; }
    .im-subtab-count { font-size: var(--text-caption); padding: 1px 7px; border-radius: 999px; background: var(--accent-subtle); color: var(--accent); }
    form, fieldset { display: grid; gap: 16px; }
    fieldset { border: 0; min-width: 0; padding: 0; margin: 0; }
    .im-group-card, .im-guide-card { display: grid; padding: 16px 18px; border-radius: var(--radius-panel, 16px); }
    .im-group-card { gap: 14px; background: var(--group-bg); border: 0; }
    .im-guide-card { gap: 12px; background: var(--surface); border: 1px solid var(--border); }
    .im-card-title { font-size: var(--text-section); font-weight: 600; }
    .im-wizard-body .im-guide-card summary { cursor: pointer; }
    .im-guide-steps { list-style: none; margin: 0; padding: 0; display: grid; gap: 12px; }
    .im-guide-step { display: flex; align-items: flex-start; gap: 10px; font-size: var(--text-panel); line-height: 1.55; color: var(--content); }
    .im-step-badge { width: 24px; height: 24px; border-radius: 999px; flex-shrink: 0; display: inline-flex; align-items: center; justify-content: center; font-size: var(--text-detail); font-weight: 700; margin-top: 1px; background: var(--accent-subtle); color: var(--content); }
    .im-step-badge[data-accent='tg'] { background: rgba(34, 158, 217, 0.16); color: #167db0; }
    .im-step-badge[data-accent='fs'] { background: rgba(51, 112, 255, 0.16); color: #2457d6; }
    .im-step-badge[data-accent='lk'] { background: rgba(0, 168, 150, 0.16); color: #007d6e; }
    .im-step-badge[data-accent='wx'] { background: rgba(7, 193, 96, 0.16); color: #058a44; }
    .im-step-text { flex: 1; min-width: 0; }
    .im-span-full { grid-column: 1 / -1; }
    .toggle { display: flex; align-items: center; gap: 10px; font-size: var(--text-panel); font-weight: 500; }
    .toggle input { width: auto; }
    .im-pairing-row-head { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 10px; }
    .im-pairing-toggle { font-size: var(--text-section); font-weight: 600; }
    .im-pairing-pill { display: inline-flex; align-items: center; gap: 6px; padding: 3px 10px; border-radius: 999px; font-size: var(--text-detail); font-weight: 600; white-space: nowrap; }
    .im-pairing-pill[data-state='on'] { background: rgba(22, 110, 67, 0.13); color: var(--success, #166E43); }
    .im-pairing-pill[data-state='off'] { background: rgba(180, 92, 10, 0.13); color: var(--warning, #94540A); }
    .im-helper-text { font-size: var(--text-detail); line-height: 1.5; margin-top: -6px; }
    .im-qr-status { font-size: var(--text-panel); color: var(--muted); }
    .im-qr-status[data-confirmed='true'] { color: var(--success, #166E43); font-weight: 600; }
    .im-qr-link-row, .im-pairing-row { display: flex; align-items: center; justify-content: space-between; gap: 10px; padding: 10px 12px; border-radius: 10px; background: var(--surface); border: 1px solid var(--border); }
    .im-qr-link-row { flex-wrap: wrap; }
    .im-qr-link-row code { flex: 1 1 200px; font-size: var(--text-detail); overflow-wrap: anywhere; }
    .im-pairings { display: grid; gap: 10px; padding-top: 10px; border-top: 1px solid var(--hairline); }
    .im-pairing-info { display: flex; align-items: center; gap: 10px; min-width: 0; font-size: var(--text-panel); }
    .im-pairing-code { font-weight: 700; font-size: var(--text-panel); letter-spacing: 0.08em; padding: 3px 10px; border-radius: 6px; background: var(--accent-subtle); }
    .im-history-panel { display: grid; gap: 14px; }
    .im-history-toolbar { display: flex; align-items: center; justify-content: space-between; gap: 12px; }
    .im-history-count, .im-transcript-head-info span { font-size: var(--text-detail); }
    .im-history-grid { display: grid; grid-template-columns: minmax(220px, 280px) minmax(0, 1fr); gap: 14px; min-height: 360px; max-height: 58vh; }
    .im-history-list { display: flex; flex-direction: column; gap: 8px; overflow-y: auto; padding-inline-end: 4px; }
    .im-conv-item { display: grid; gap: 6px; padding: 12px 14px; border-radius: 12px; border: 1px solid var(--border); background: var(--surface); color: var(--content); text-align: start; cursor: pointer; }
    .im-conv-item:hover { border-color: var(--control-hover-border); background: var(--hover); }
    .im-conv-item.selected { border-color: var(--accent); background: var(--accent-subtle); }
    .im-conv-top { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
    .im-conv-title { font-size: var(--text-panel); font-weight: 600; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .im-conv-preview { font-size: var(--text-detail); color: var(--muted); display: -webkit-box; -webkit-line-clamp: 2; line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; line-height: 1.45; }
    .im-conv-time { font-size: var(--text-detail); color: var(--muted); }
    .im-transcript-pane { display: flex; flex-direction: column; gap: 12px; padding: 14px 16px; border-radius: 14px; border: 1px solid var(--hairline); background: var(--surface-subtle); overflow-y: auto; min-width: 0; }
    .im-transcript-head { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 10px; padding-bottom: 10px; border-bottom: 1px solid var(--hairline); }
    .im-transcript-head-info { display: grid; gap: 2px; min-width: 0; }
    .im-transcript-head-info strong { font-size: var(--text-section); }
    .im-open-chat-btn { display: inline-flex; align-items: center; justify-content: center; gap: 6px; padding: 7px 14px; border-radius: 10px; font-size: var(--text-panel); font-weight: 600; background: var(--accent); color: #ffffff; text-decoration: none; }
    .im-open-chat-btn:hover { opacity: 0.92; }
    .im-transcript-list { display: flex; flex-direction: column; gap: 18px; padding-block: 4px; }
    .im-chat-msg { display: flex; flex-direction: column; gap: 6px; min-width: 0; }
    .im-chat-msg.user { align-self: flex-end; align-items: flex-end; max-width: min(78%, 560px); width: fit-content; }
    .im-chat-msg.assistant { width: 100%; align-items: flex-start; padding: 2px; }
    .im-user-bubble { max-width: 100%; min-width: 0; padding: 11px 16px; border-radius: 20px; border-end-end-radius: 6px; border: 1px solid var(--user-bubble-border, var(--border)); background: var(--user-bubble, var(--content)); color: var(--user-bubble-ink, #ffffff); box-shadow: 0 2px 6px rgb(0 0 0 / 0.06); }
    .im-user-text { font-size: var(--text-section); line-height: 1.55; white-space: pre-wrap; overflow-wrap: anywhere; }
    .im-nola-mark { display: inline-flex; align-items: center; gap: 7px; color: var(--content); font-size: var(--text-panel); font-weight: 600; line-height: 1.25; }
    .im-nola-glyph { display: inline-grid; place-items: center; width: 21px; height: 21px; border-radius: 50%; background: color-mix(in srgb, var(--content) 7%, transparent); border: 1px solid color-mix(in srgb, var(--content) 20%, transparent); color: var(--content); font-family: var(--font-display, inherit); font-size: var(--text-detail); font-weight: 600; line-height: 1; flex: none; }
    .im-chat-prose { width: 100%; min-width: 0; color: var(--content); }
    .im-chat-meta { display: inline-flex; align-items: center; gap: 6px; font-size: var(--text-caption); color: var(--muted); font-variant-numeric: tabular-nums; }
    .im-chat-meta.user-meta { justify-content: flex-end; }
    .im-att-list { display: flex; flex-wrap: wrap; gap: 8px; max-width: 100%; }
    .im-att-list.user-att { justify-content: flex-end; }
    .im-att-image-link { display: inline-block; border-radius: 10px; overflow: hidden; border: 1px solid var(--border); background: var(--surface); max-width: 240px; }
    .im-att-image { display: block; max-width: 240px; max-height: 180px; width: auto; height: auto; object-fit: cover; }
    .im-att-pill { display: inline-flex; align-items: center; gap: 6px; padding: 5px 10px; border-radius: 999px; border: 1px solid var(--border); background: var(--surface); color: var(--content); font-size: var(--text-detail); text-decoration: none; max-width: 100%; }
    .im-att-pill span { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; max-width: 220px; }
    .im-att-pill small { color: var(--muted); font-size: var(--text-caption); flex: none; }
    .im-dialog-footer, .im-wizard-footer { display: flex; align-items: center; justify-content: space-between; gap: 12px; border-top: 1px solid var(--hairline); }
    .im-wizard-footer { padding: 14px 24px; background: var(--surface); }
    code { overflow-wrap: anywhere; }
    .im-wizard-dialog { --wizard-accent: #4F6BED; --wizard-accent-soft: rgba(79, 107, 237, 0.12); --wizard-accent-glow: rgba(79, 107, 237, 0.22); width: min(760px, 94vw); max-width: 760px; min-height: min(540px, 88dvh); padding: 0; overflow: auto; }
    .im-wizard-shell { display: flex; flex-direction: column; min-height: min(540px, 88dvh); max-height: min(calc(100dvh - 34px), 760px); }
    .im-wizard-top { display: grid; gap: 16px; padding: 20px 24px 16px; border-bottom: 1px solid var(--hairline); background: var(--surface); }
    .im-wizard-head-row { display: flex; align-items: flex-start; justify-content: space-between; gap: 12px; }
    .im-wizard-head-row h2 { font-size: var(--text-dialog); }
    .im-wizard-head-row p { margin-top: 4px; font-size: var(--text-panel); }
    .im-stepper { display: flex; align-items: center; gap: 8px; }
    .im-step-node { display: inline-flex; align-items: center; gap: 8px; padding-block: 4px; padding-inline: 4px 10px; border-radius: 999px; border: 0; background: transparent; color: var(--muted); font-size: var(--text-panel); font-weight: 500; white-space: nowrap; flex-shrink: 0; }
    button.im-step-node { cursor: pointer; transition: background-color 140ms ease, color 140ms ease; }
    button.im-step-node:hover { background: var(--surface-subtle); color: var(--content); }
    .im-step-node.active { color: var(--content); font-weight: 600; }
    .im-step-node.completed { color: var(--content); }
    .im-step-dot { width: 24px; height: 24px; border-radius: 999px; display: inline-flex; align-items: center; justify-content: center; font-size: var(--text-detail); font-weight: 700; background: var(--surface-subtle); border: 1px solid var(--border); color: var(--muted); flex-shrink: 0; }
    .im-step-node.active .im-step-dot { background: var(--wizard-accent); border-color: var(--wizard-accent); color: #ffffff; box-shadow: 0 0 0 3px var(--wizard-accent-glow); }
    .im-step-node.completed .im-step-dot { background: var(--wizard-accent-soft); border-color: var(--wizard-accent); color: var(--wizard-accent); }
    .im-step-line { flex: 1 1 16px; height: 2px; border-radius: 999px; background: var(--hairline); min-width: 10px; }
    .im-step-line.done { background: var(--wizard-accent); }
    .im-wizard-body { flex: 1 1 auto; overflow-y: auto; padding: 20px 24px; display: flex; flex-direction: column; gap: 16px; }
    .im-wizard-section-head h3 { font-size: 1.1rem; font-weight: 650; }
    .im-wizard-section-head p { margin-top: 5px; font-size: var(--text-panel); }
    .im-platform-grid { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 12px; }
    .im-platform-card { display: flex; flex-direction: column; align-items: flex-start; gap: 8px; padding: 16px; border-radius: 16px; border: 1.5px solid var(--border); background: var(--surface); color: var(--content); text-align: start; cursor: pointer; transition: border-color 150ms ease, box-shadow 150ms ease, transform 140ms ease, background-color 150ms ease; }
    .im-platform-card:hover { border-color: var(--wizard-accent); transform: translateY(-1px); }
    .im-platform-card.selected { border-color: var(--wizard-accent); background: color-mix(in srgb, var(--wizard-accent) 5%, var(--surface)); box-shadow: 0 0 0 3px var(--wizard-accent-glow); }
    .im-platform-card-top { width: 100%; display: flex; align-items: center; justify-content: space-between; }
    .im-platform-check { width: 22px; height: 22px; border-radius: 999px; display: inline-flex; align-items: center; justify-content: center; background: var(--wizard-accent); color: #ffffff; opacity: 0; transform: scale(0.85); transition: opacity 140ms ease, transform 140ms ease; }
    .im-platform-check.visible { opacity: 1; transform: scale(1); }
    .im-platform-name { font-size: var(--text-section); font-weight: 650; }
    .im-platform-badges { display: flex; flex-wrap: wrap; gap: 6px; }
    .im-platform-summary { font-size: var(--text-panel); line-height: 1.5; color: var(--muted); }
    .im-prep-banner, .im-checklist-card, .im-done-summary { padding: 14px 16px; border-radius: 14px; background: var(--surface-subtle); border: 1px solid var(--hairline); }
    .im-prep-banner { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 12px; }
    .im-prep-banner-left { display: flex; align-items: center; gap: 12px; }
    .im-prep-banner-left h3 { font-size: .96875rem; }
    .im-prep-banner-left p { margin-top: 2px; font-size: var(--text-detail); }
    .im-ext-link { display: inline-flex; align-items: center; gap: 6px; padding: 8px 14px; border-radius: 10px; border: 1px solid var(--wizard-accent); background: var(--wizard-accent-soft); color: var(--wizard-accent); font-size: var(--text-panel); font-weight: 600; text-decoration: none; transition: background-color 140ms ease; }
    .im-ext-link:hover { background: var(--wizard-accent-glow); }
    .im-checklist-card { display: grid; gap: 10px; }
    .im-checklist-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
    .im-checklist-count { font-size: var(--text-detail); font-weight: 650; padding: 2px 9px; border-radius: 999px; background: var(--surface); border: 1px solid var(--border); color: var(--muted); }
    .im-checklist-items { display: grid; gap: 8px; }
    .im-check-item { display: flex; align-items: center; gap: 10px; padding: 10px 13px; border-radius: 10px; border: 1px solid var(--border); background: var(--surface); cursor: pointer; font-size: var(--text-panel); transition: border-color 140ms ease, background-color 140ms ease; }
    .im-check-item input { position: absolute; opacity: 0; pointer-events: none; }
    .im-check-item:hover { border-color: var(--wizard-accent); }
    .im-check-item.checked { border-color: color-mix(in srgb, var(--wizard-accent) 45%, var(--border)); background: color-mix(in srgb, var(--wizard-accent) 5%, var(--surface)); }
    .im-check-box { width: 18px; height: 18px; border-radius: 6px; border: 1.5px solid var(--border); display: inline-flex; align-items: center; justify-content: center; flex-shrink: 0; background: var(--surface); color: #ffffff; transition: background-color 140ms ease, border-color 140ms ease; }
    .im-check-item.checked .im-check-box { background: var(--wizard-accent); border-color: var(--wizard-accent); }
    .im-check-text { flex: 1; min-width: 0; line-height: 1.4; }
    .im-check-item.checked .im-check-text { color: var(--muted); text-decoration: line-through; }
    .im-format-hint { display: block; margin-top: 4px; font-size: var(--text-detail); font-weight: 500; }
    .im-format-hint[data-tone='valid'] { color: var(--success, #166E43); }
    .im-format-hint[data-tone='warn'] { color: var(--warning, #94540A); }
    .im-vault-note { display: flex; align-items: center; gap: 10px; padding: 12px 15px; border-radius: 12px; background: var(--wizard-accent-soft); color: var(--content); font-size: var(--text-panel); }
    .im-vault-note :global(svg) { color: var(--wizard-accent); }
    .im-weixin-qr-hero { display: flex; flex-direction: column; align-items: center; justify-content: center; text-align: center; gap: 14px; padding: 26px 20px; border-radius: 16px; background: var(--surface-subtle); }
    .im-weixin-qr-icon { width: 68px; height: 68px; border-radius: 18px; display: inline-flex; align-items: center; justify-content: center; background: rgba(7, 193, 96, 0.14); color: #07C160; }
    .im-weixin-qr-icon[data-confirmed='true'] { background: rgba(22, 110, 67, 0.16); color: var(--success, #166E43); }
    .im-weixin-poll-pill { display: inline-flex; align-items: center; gap: 8px; padding: 6px 12px; border-radius: 999px; font-size: 0.82rem; font-weight: 500; background: var(--surface); border: 1px solid var(--border); color: var(--content); }
    .im-pulse-dot { width: 8px; height: 8px; border-radius: 50%; background: var(--wizard-accent); animation: imPulse 1.4s ease-in-out infinite; }
    @keyframes imPulse { 0%, 100% { opacity: 1; transform: scale(1); } 50% { opacity: 0.4; transform: scale(0.8); } }
    .im-qr-link-centered { width: 100%; max-width: 560px; text-align: start; }
    .im-done-hero { display: flex; flex-direction: column; align-items: center; text-align: center; gap: 8px; padding: 12px 0 4px; }
    .im-done-badge { width: 56px; height: 56px; border-radius: 999px; display: inline-flex; align-items: center; justify-content: center; background: rgba(22, 110, 67, 0.14); color: var(--success, #166E43); }
    .im-done-hero h3 { font-size: 1.12rem; }
    .im-done-hero p { font-size: 0.84rem; }
    .im-done-summary { display: flex; align-items: center; gap: 12px; }
    :global(:root[data-appearance='dark']) .im-step-badge[data-accent='tg'] { background: rgba(34, 158, 217, 0.24); color: #6bc8f5; }
    :global(:root[data-appearance='dark']) .im-step-badge[data-accent='fs'] { background: rgba(51, 112, 255, 0.24); color: #85abff; }
    :global(:root[data-appearance='dark']) .im-step-badge[data-accent='lk'] { background: rgba(0, 168, 150, 0.24); color: #5ce6d3; }
    :global(:root[data-appearance='dark']) .im-step-badge[data-accent='wx'] { background: rgba(7, 193, 96, 0.24); color: #47e08d; }
    :global(:root[data-appearance='dark']) .im-pairing-pill[data-state='on'] { background: rgba(52, 211, 153, 0.18); color: #6ee7b7; }
    :global(:root[data-appearance='dark']) .im-pairing-pill[data-state='off'] { background: rgba(251, 146, 60, 0.18); color: #fdba74; }
    :global(:root[data-appearance='dark']) .im-user-bubble { box-shadow: 0 2px 6px rgb(0 0 0 / 0.20); }
    :global(:root[data-appearance='dark']) .im-wizard-dialog { --wizard-accent: #7C9BFF; --wizard-accent-soft: rgba(124, 155, 255, 0.16); --wizard-accent-glow: rgba(124, 155, 255, 0.26); }
    @media (prefers-color-scheme: dark) {
        :global(:root:not([data-appearance='light'])) .im-step-badge[data-accent='tg'] { background: rgba(34, 158, 217, 0.24); color: #6bc8f5; }
        :global(:root:not([data-appearance='light'])) .im-step-badge[data-accent='fs'] { background: rgba(51, 112, 255, 0.24); color: #85abff; }
        :global(:root:not([data-appearance='light'])) .im-step-badge[data-accent='lk'] { background: rgba(0, 168, 150, 0.24); color: #5ce6d3; }
        :global(:root:not([data-appearance='light'])) .im-step-badge[data-accent='wx'] { background: rgba(7, 193, 96, 0.24); color: #47e08d; }
        :global(:root:not([data-appearance='light'])) .im-pairing-pill[data-state='on'] { background: rgba(52, 211, 153, 0.18); color: #6ee7b7; }
        :global(:root:not([data-appearance='light'])) .im-pairing-pill[data-state='off'] { background: rgba(251, 146, 60, 0.18); color: #fdba74; }
        :global(:root:not([data-appearance='light'])) .im-user-bubble { box-shadow: 0 2px 6px rgb(0 0 0 / 0.20); }
        :global(:root:not([data-appearance='light'])) .im-wizard-dialog { --wizard-accent: #7C9BFF; --wizard-accent-soft: rgba(124, 155, 255, 0.16); --wizard-accent-glow: rgba(124, 155, 255, 0.26); }
    }
    @media (max-width: 720px) { .im-history-grid { grid-template-columns: 1fr; max-height: none; } }
    @media (max-width: 620px) { .im-platform-grid { grid-template-columns: 1fr; } .im-step-label { display: none; } .im-wizard-top, .im-wizard-body, .im-wizard-footer { padding-inline: 16px; } }
    .im-editor { display: flex; flex-direction: column; max-height: calc(100dvh - 34px); gap: 12px; }
    .im-editor-body { display: grid; gap: 14px; grid-template-columns: minmax(0, 1fr); min-height: 0; overflow: auto; overscroll-behavior: contain; padding: 3px var(--im-inset); }
    .im-editor > .im-dialog-header { margin: var(--im-inset) var(--im-inset) 0; }
    .im-editor > :is(.tabs, .error) { margin-inline: var(--im-inset); } .im-editor > .tabs { align-self: flex-start; }
    .im-editor > :not(.im-editor-body) { flex-shrink: 0; }
    .im-editor > .error { line-height: 1.5; }
    .im-editor > .im-dialog-footer { padding: 14px var(--im-inset); flex-wrap: wrap; }
    .im-editor .im-dialog-title { min-width: 0; overflow-wrap: anywhere; }
    .im-editor .im-dialog-title h2, .im-editor .im-dialog-title p { display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 2; line-clamp: 2; overflow: hidden; }
    .im-editor .im-close-btn { flex: none; }
    .im-editor .im-guide-card { display: block; padding: 12px 16px; }
    .im-editor .im-guide-card summary { cursor: pointer; }
    .im-editor .im-guide-steps { margin-top: 10px; }
    .im-quick-block { container-type: inline-size; }
    @container (max-width: 568px) {
        .im-quick-grid { grid-template-columns: minmax(0, 1fr); gap: 0; overflow: hidden; border-radius: var(--panel-radius); background: var(--group-bg); }
        .im-quick-card { position: relative; padding: 10px 14px; gap: 1px 12px; border-radius: 0; background: transparent; }
        .im-quick-card + .im-quick-card::before { content: ''; position: absolute; inset: 0 0 auto 60px; height: 1px; background: var(--row-divider); }
        .im-quick-card .im-icon-badge, .im-quick-card .im-quick-plus { grid-row: 1 / 3; }
        .im-quick-card .im-quick-plus { grid-column: 3; }
        .im-quick-card small { grid-column: 2; }
    }
    @media (max-width: 620px) {
        .im-editor > .im-dialog-footer { padding-block: 10px; gap: 8px; }
        .im-editor .im-group-card { padding: 12px; }
        .im-editor .im-pairing-pill { white-space: normal; }
        .im-channel-actions { flex: 1 1 100%; }
        .im-channel-actions button { flex: 1 1 auto; }
    }
    @media (max-height: 580px) {
        .im-editor > .im-dialog-header { padding-bottom: 8px; }
        .im-editor > .im-dialog-header p, .im-wizard-top p, .im-stepper { display: none; }
        .im-editor .im-dialog-title h2 { -webkit-line-clamp: 1; line-clamp: 1; }
        .im-editor > .error { max-height: 16dvh; overflow: auto; }
        .im-editor > .im-dialog-header { margin-top: 10px; }
        .im-editor > .im-dialog-footer { padding-block: 8px; }
        .im-editor { gap: 6px; }
    }
</style>
