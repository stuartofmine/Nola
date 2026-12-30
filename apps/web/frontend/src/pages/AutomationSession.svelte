<script lang="ts">
    import { untrack } from 'svelte';
    import { api as base, errorMessage } from '../lib/api';
    import { locale, t } from '../lib/i18n';
    import { workspacePageApi, workspacePageLocation } from '../lib/workspacePageLocation';
    import { getV2Conversation, getV2ConversationRuntimeSnapshot, loadV2MessagesWithUsage, messageRenderKey, type V2Message } from '../lib/v2Chat';
    import { navigateWorkspace } from '../lib/workspaceNavigation';
    import Markdown from '../components/Markdown.svelte';
    import ChatMessageToolCalls from '../components/chat/ChatMessageToolCalls.svelte';
    import InformationEmpty from '../components/InformationEmpty.svelte';
    import { conceptIcons } from '../lib/conceptIcons';

    const continueLabels: Record<string, string> = {
        'zh-Hans': '在对话中继续',
        'zh-Hant': '在對話中繼續',
        en: 'Continue in Chat',
        ja: 'チャットで続ける',
        ko: '대화에서 계속하기',
        de: 'Im Chat fortsetzen',
        es: 'Continuar en el chat',
        fr: 'Continuer dans le chat',
        ru: 'Продолжить в чате',
        'pt-BR': 'Continuar no chat',
        ar: 'المتابعة في المحادثة',
        it: 'Continua nella chat',
        hi: 'चैट में जारी रखें',
        id: 'Lanjutkan di Obrolan',
    };

    const api = workspacePageApi(base);
    const pageLocation = workspacePageLocation();
    const conversationId = $derived(pageLocation.read().searchParams.get('conversation')?.trim() ?? '');
    let title = $state('');
    let messages = $state<V2Message[]>([]);
    let loading = $state(false);
    let failed = $state(false);
    let liveActive = $state(false);
    let branching = $state(false);
    let branchError = $state('');
    let request: AbortController | undefined;
    let pollTimer: ReturnType<typeof setTimeout> | undefined;

    function clearPoll() {
        if (pollTimer !== undefined) {
            clearTimeout(pollTimer);
            pollTimer = undefined;
        }
    }

    async function loadSession(cid: string, silent = false) {
        clearPoll();
        request?.abort();
        if (!cid) {
            failed = false;
            loading = false;
            liveActive = false;
            return;
        }
        const controller = new AbortController();
        request = controller;
        const { signal } = controller;
        if (!silent) {
            loading = true;
            failed = false;
        }
        try {
            const [conv, loaded, snapshot] = await Promise.all([
                getV2Conversation(cid, signal),
                loadV2MessagesWithUsage(cid, signal),
                getV2ConversationRuntimeSnapshot(cid, signal).catch(() => null),
            ]);
            if (signal.aborted || conversationId !== cid) return;
            title = conv.title ?? '';
            messages = loaded.messages;
            const active = snapshot?.phase === 'running' || snapshot?.phase === 'waiting_interaction';
            liveActive = active;
            if (active) {
                pollTimer = setTimeout(() => {
                    if (conversationId === cid) void loadSession(cid, true);
                }, 2500);
            }
        } catch {
            if (!signal.aborted && conversationId === cid && !silent) failed = true;
        } finally {
            if (!signal.aborted && conversationId === cid && !silent) loading = false;
        }
    }

    async function continueInChat() {
        const cid = conversationId;
        if (!cid || branching) return;
        branching = true;
        branchError = '';
        try {
            const res = await api<{ conversation?: { id?: string } }>(`/api/chat/conversations/${encodeURIComponent(cid)}/branch`, {
                method: 'POST',
                body: JSON.stringify({}),
            });
            const nextId = res?.conversation?.id?.trim();
            if (!nextId) throw new Error('Missing branched conversation id');
            navigateWorkspace(`/chat?${new URLSearchParams({ conversation: nextId })}`);
        } catch (err) {
            branchError = errorMessage(err);
        } finally {
            branching = false;
        }
    }

    $effect(() => {
        const id = conversationId;
        title = '';
        messages = [];
        liveActive = false;
        branchError = '';
        untrack(() => { void loadSession(id); });
        return () => {
            clearPoll();
            request?.abort();
        };
    });
</script>

<div class="auto-session-page">
    {#if !conversationId}
    <InformationEmpty icon={conceptIcons.automations} title={t($locale, 'settings.connections.automationTabFallback')}
        detail={t($locale, 'settings.automation.chooseRun')}>
        <a class="button primary" href="/scheduled-actions">{t($locale, 'settings.connections.backToAutomations')}</a>
    </InformationEmpty>
    {:else}
    <header class="auto-session-header">
        <div class="auto-session-title">
            <h1>{title || t($locale, 'settings.connections.automationReadOnly')}</h1>
            {#if title}<span>{t($locale, 'settings.connections.automationReadOnly')}{#if liveActive} · {t($locale, 'activity.status.running')}{/if}</span>{/if}
        </div>
        <div class="auto-session-actions">
            <button type="button" onclick={() => navigateWorkspace('/automations')}>
                {t($locale, 'settings.connections.backToAutomations')}
            </button>
            {#if messages.length > 0}
                <button type="button" class="primary" disabled={branching} onclick={() => void continueInChat()} data-testid="automation-continue-in-chat">
                    {continueLabels[$locale] ?? 'Continue in Chat'}
                </button>
            {/if}
            <button type="button" disabled={loading} onclick={() => void loadSession(conversationId)}>
                {t($locale, 'models.reload')}
            </button>
        </div>
    </header>

    <div class="auto-session-body">
        {#if branchError}
            <p role="alert" class="auto-session-error">{branchError}</p>
        {/if}
        {#if failed}
            <p role="alert" class="auto-session-error">{t($locale, 'settings.connections.automationUnavailable')}</p>
        {/if}
        {#if loading && messages.length === 0}
            <p role="status" class="auto-session-empty">{t($locale, 'settings.loading')}</p>
        {:else if messages.length === 0 && !failed}
            <p class="auto-session-empty">{t($locale, 'settings.connections.automationNoMessages')}</p>
        {:else if messages.length}
            <div class="auto-session-messages">
                {#each messages as msg (messageRenderKey(msg))}
                    <article class="auto-msg" class:is-user={msg.role === 'user'}>
                        <div class="auto-msg-role">{msg.role === 'assistant' ? 'Nola' : t($locale, msg.role === 'user' ? 'role.user' : 'role.system')}</div>
                        {#if msg.role === 'assistant' && msg.reasoning?.trim()}
                            <details class="auto-reasoning">
                                <summary class="disclosure-toggle">{t($locale, 'chatPage.thinking')}</summary>
                                <div class="auto-reasoning-body"><Markdown source={msg.reasoning} /></div>
                            </details>
                        {/if}
                        {#if msg.role === 'assistant' && msg.toolCalls?.length}
                            <div class="auto-tools">
                                <ChatMessageToolCalls toolCalls={msg.toolCalls} onreveal={() => {}} />
                            </div>
                        {/if}
                        {#if msg.content?.trim()}
                            <div class="auto-msg-content">
                                <Markdown source={msg.content} />
                            </div>
                        {:else if msg.role === 'assistant' && msg.outcome}
                            <p class="auto-msg-outcome">{t($locale, msg.outcome.status === 'cancelled' ? 'activity.status.cancelled' : 'activity.status.failed')}</p>
                        {/if}
                    </article>
                {/each}
            </div>
        {/if}
    </div>
    {/if}
</div>

<style>
    .auto-session-page {
        --text-body: 0.9375rem;
        --text-prose: 0.96875rem;
        min-height: 100%;
        background: var(--canvas);
        color: var(--content);
        font-size: var(--text-prose, 0.96875rem);
        line-height: 1.65;
    }
    .auto-session-header {
        position: sticky;
        top: 0;
        z-index: 10;
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 16px;
        flex-wrap: wrap;
        max-width: 1040px;
        margin: 0 auto;
        padding: 16px 28px;
        background: color-mix(in srgb, var(--canvas) 94%, transparent);
        border-bottom: 1px solid var(--hairline);
    }
    .auto-session-title { min-width: 0; overflow-wrap: anywhere; }
    .auto-session-title span { font-size: 0.875rem; color: var(--muted); }
    .auto-session-title h1 { margin: 0; font-size: 1.125rem; font-weight: 650; }
    .auto-session-actions { display: flex; flex-wrap: wrap; gap: 8px; }
    .auto-session-actions button { min-height: 40px; }
    .auto-session-body {
        max-width: 1040px;
        margin: 0 auto;
        padding: 20px 28px 48px;
    }
    .auto-session-messages { display: flex; flex-direction: column; gap: 24px; }
    .auto-msg { min-width: 0; overflow-wrap: anywhere; }
    .auto-msg-role { font-size: .875rem; font-weight: 600; margin-bottom: 6px; }
    .auto-reasoning { margin-bottom: 10px; border: 1px solid var(--row-divider); border-radius: 10px; padding: 8px 12px; background: var(--surface); }
    .auto-reasoning summary { font-size: 0.85rem; font-weight: 500; color: var(--content); cursor: pointer; width: 100%; display: flex; align-items: center; justify-content: space-between; }
    .auto-reasoning-body { margin-top: 8px; font-size: 0.9rem; color: var(--muted); }
    .auto-tools { margin-bottom: 10px; }
    .auto-msg-outcome { margin: 4px 0 0; font-size: 0.875rem; color: var(--danger); }
    .auto-msg.is-user { align-self: flex-end; max-width: min(76%, 760px); }
    .is-user .auto-msg-role { color: var(--muted); text-align: end; font-weight: 500; }
    .is-user .auto-msg-content {
        padding: 10px 16px;
        border: 1px solid var(--user-bubble-border);
        border-radius: 20px 20px 6px 20px;
        color: var(--user-bubble-ink);
        background: var(--user-bubble);
    }
    /* Rich content keeps its own link, math and code palette. */
    .is-user .auto-msg-content:has(:global(:is(a, code, blockquote, table, .math-inline, .math-block))) {
        background: var(--group-bg);
        color: var(--content);
        border-color: var(--row-divider);
    }
    .auto-session-empty { color: var(--muted); font-size: var(--text-body); }
    .auto-session-error { color: var(--danger); font-size: var(--text-body); }
    @media (max-width: 600px) {
        .auto-session-header { gap: 8px; padding: 12px 16px; }
        .auto-session-title h1 { display: -webkit-box; -webkit-line-clamp: 2; line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; }
        .auto-session-body { padding: 16px 16px 40px; }
        .auto-session-actions button { min-height: 44px; }
        .auto-msg.is-user { max-width: 90%; }
    }
</style>
