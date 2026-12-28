<script lang="ts">
    import { untrack } from 'svelte';
    import { locale, t } from '../lib/i18n';
    import { workspacePageLocation } from '../lib/workspacePageLocation';
    import { getV2Conversation, loadV2MessagesWithUsage, messageRenderKey, type V2Message } from '../lib/v2Chat';
    import { navigateWorkspace } from '../lib/workspaceNavigation';
    import Markdown from '../components/Markdown.svelte';
    import InformationEmpty from '../components/InformationEmpty.svelte';

    const pageLocation = workspacePageLocation();
    const conversationId = $derived(pageLocation.read().searchParams.get('conversation')?.trim() ?? '');
    let title = $state('');
    let messages = $state<V2Message[]>([]);
    let loading = $state(false);
    let failed = $state(false);
    let request: AbortController | undefined;
    async function loadSession(cid: string) {
        request?.abort();
        if (!cid) {
            failed = false;
            loading = false;
            return;
        }
        const controller = new AbortController();
        request = controller;
        const { signal } = controller;
        loading = true;
        failed = false;
        try {
            const [conv, loaded] = await Promise.all([
                getV2Conversation(cid, signal),
                loadV2MessagesWithUsage(cid, signal),
            ]);
            if (signal.aborted || conversationId !== cid) return;
            title = conv.title ?? '';
            messages = loaded.messages;
        } catch {
            if (!signal.aborted && conversationId === cid) failed = true;
        } finally {
            if (!signal.aborted && conversationId === cid) loading = false;
        }
    }

    $effect(() => {
        const id = conversationId;
        title = '';
        messages = [];
        untrack(() => { void loadSession(id); });
        return () => request?.abort();
    });
</script>

<div class="auto-session-page">
    {#if !conversationId}
    <InformationEmpty icon="automation" title={t($locale, 'settings.connections.automationTabFallback')}
        detail={t($locale, 'settings.automation.chooseRun')}>
        <a class="button primary" href="/scheduled-actions">{t($locale, 'settings.connections.backToAutomations')}</a>
    </InformationEmpty>
    {:else}
    <header class="auto-session-header">
        <div class="auto-session-title">
            <h1>{title || t($locale, 'settings.connections.automationReadOnly')}</h1>
            {#if title}<span>{t($locale, 'settings.connections.automationReadOnly')}</span>{/if}
        </div>
        <div class="auto-session-actions">
            <button type="button" onclick={() => navigateWorkspace('/automations')}>
                {t($locale, 'settings.connections.backToAutomations')}
            </button>
            <button type="button" disabled={loading} onclick={() => void loadSession(conversationId)}>
                {t($locale, 'models.reload')}
            </button>
        </div>
    </header>

    <div class="auto-session-body">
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
                        <div class="auto-msg-content">
                            <Markdown source={msg.content} />
                        </div>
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
