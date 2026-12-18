<script module lang="ts">
    const timeFormatters = new Map<string, Intl.DateTimeFormat>();
    function formatMessageTime(ms: number, loc: string): string {
        let fmt = timeFormatters.get(loc);
        if (!fmt) {
            fmt = new Intl.DateTimeFormat(loc, { hour: '2-digit', minute: '2-digit' });
            timeFormatters.set(loc, fmt);
        }
        return fmt.format(ms);
    }
</script>

<script lang="ts">
    import { tick } from 'svelte';
    import { locale, t } from '../../lib/i18n';
    import { isImeComposingKeyEvent } from '../../lib/ime';
    import { shouldShowMessageBody, stickReasoningToBottom } from '../../lib/chatHelpers';
    import { attachmentItemKey } from '../../lib/interactionQueue';
    import { extractMessageSources } from '../../lib/messageSources';
    import { resolveReplyAttribution } from '../../lib/replyAttribution';
    import type { UiInteraction, UiSubmissionOutcome } from '../../lib/generativeUi';
    import type { V2Attachment, V2LiveTurnSnapshot, V2Message } from '../../lib/v2Chat';
    import Markdown from '../Markdown.svelte';
    import Surface from '../../vendor/a2ui-svelte/render/Surface.svelte';
    import { normalizeBackendStage } from '../../lib/executionStages';
    import ChatMessageToolCalls from './ChatMessageToolCalls.svelte';
    import ChatExpertReplies from './ChatExpertReplies.svelte';

    let {
        msg,
        msgIndex = 0,
        isLast,
        streaming,
        liveTurn = null,
        sending,
        copied,
        activeError = '',
        confirmingEdit,
        reasoningOpen,
        searchHighlighted = false,
        resolveAccent,
        oncopy,
        onquote,
        onrequestEdit,
        onconfirmEdit,
        oncancelEdit,
        onregenerate,
        onopenAttachment,
        ontoggleReasoning,
        onsurfaceInteraction,
        onsurfaceRefresh,
    }: {
        msg: V2Message;
        msgIndex?: number;
        isLast: boolean;
        streaming: boolean;
        liveTurn?: V2LiveTurnSnapshot | null;
        sending: boolean;
        copied: boolean;
        activeError?: string;
        confirmingEdit: boolean;
        reasoningOpen: boolean;
        searchHighlighted?: boolean;
        resolveAccent: (expertId?: string, expertName?: string, explicitColor?: string) => {
            accent: string;
            light: string;
            dark: string;
        };
        oncopy: (msg: V2Message) => void;
        onquote?: (msg: V2Message) => void;
        onrequestEdit: (index: number) => void;
        onconfirmEdit: (msg: V2Message, text: string) => void;
        oncancelEdit: () => void;
        onregenerate: (index: number) => void;
        onopenAttachment: (att: V2Attachment) => void;
        ontoggleReasoning: (msgId: string, open: boolean) => void;
        onsurfaceInteraction: (
            input: UiInteraction,
            requestId: string,
            submittedAtMs: number,
        ) => Promise<UiSubmissionOutcome>;
        onsurfaceRefresh: () => Promise<void>;
    } = $props();

    const attribution = $derived(
        msg.role === 'assistant' ? resolveReplyAttribution(msg) : null,
    );
    const isAttributed = $derived(
        Boolean(
            attribution &&
                (attribution.kind === 'expert' || attribution.kind === 'expert_via_external'),
        ),
    );
    const msgExpertPalette = $derived(
        attribution && (attribution.kind === 'expert' || attribution.kind === 'expert_via_external')
            ? resolveAccent(
                  attribution.expert_id ?? msg.expertId,
                  attribution.expert_name ?? msg.expertName ?? undefined,
                  msg.expertColor,
              )
            : null,
    );
    const messageAriaLabel = $derived(
        msg.role === 'user'
            ? t($locale, 'chatInspector.you')
            : attribution?.kind === 'expert' || attribution?.kind === 'expert_via_external'
              ? `@${attribution.expert_name ?? msg.expertName ?? 'Expert'}`
              : attribution?.kind === 'external_agent'
                ? attribution.backend_name ?? t($locale, 'chatInspector.attributionExternalAgent')
                : 'Nola',
    );
    const isStreamingMessage = $derived(streaming && isLast && msg.role === 'assistant');
    let prevHasBodyContent = $state(false);
    $effect(() => {
        const hasBody = Boolean(msg.content?.trim());
        if (isStreamingMessage && hasBody && !prevHasBodyContent && reasoningOpen) {
            ontoggleReasoning(msg.id, false);
        }
        prevHasBodyContent = hasBody;
    });
    const isActivelyThinking = $derived(
        isStreamingMessage &&
            Boolean(msg.reasoning?.trim()) &&
            !msg.content?.trim() &&
            !(msg.toolCalls?.some(tc => tc.status === 'running')),
    );
    let thinkingStartMs = $state<number | null>(null);
    let thinkingElapsedSec = $state<number | null>(null);
    $effect(() => {
        if (isActivelyThinking) {
            const start = thinkingStartMs ?? liveTurn?.started_at_ms ?? msg.startedAtMs ?? Date.now();
            if (thinkingStartMs === null) thinkingStartMs = start;
            const update = () => {
                thinkingElapsedSec = Math.max(0, Math.floor((Date.now() - start) / 1000));
            };
            update();
            const timer = setInterval(update, 1000);
            return () => clearInterval(timer);
        } else if (thinkingStartMs !== null && thinkingElapsedSec !== null) {
            thinkingElapsedSec = Math.max(1, Math.round((Date.now() - thinkingStartMs) / 1000));
            thinkingStartMs = null;
        }
    });
    const showLiveThinkingPreview = $derived(isActivelyThinking && !reasoningOpen);
    const activeThinkingHeading = $derived.by(() => {
        if (!isActivelyThinking) return '';
        const raw = msg.reasoning ?? '';
        if (!raw.trim()) return '';
        const tail = raw.length > 2000 ? raw.slice(-2000) : raw;
        const lines = tail.split('\n');
        for (let i = lines.length - 1; i >= 0; i--) {
            const line = lines[i].trim();
            if (!line) continue;
            const boldMatch = line.match(/^\*\*(.{3,60}?)\*\*[:：]?$/);
            if (boldMatch) return boldMatch[1].trim();
            const headingMatch = line.match(/^#{1,4}\s+(.{3,60})$/);
            if (headingMatch) return headingMatch[1].replace(/\*+/g, '').trim();
        }
        return '';
    });
    const cleanLiveThinkingPreview = $derived.by(() => {
        if (!showLiveThinkingPreview) return '';
        const raw = msg.reasoning ?? '';
        if (!raw.trim()) return '';
        const tail = raw.length > 1500 ? raw.slice(-1500) : raw;
        return tail
            .replace(/(^|\n)\s*#{1,6}\s+/g, '$1')
            .replace(/\*\*(.+?)\*\*/g, '$1')
            .replace(/`([^`]+)`/g, '$1')
            .replace(/\n{3,}/g, '\n\n')
            .trim();
    });
    const livePreviewNeedsMask = $derived(
        showLiveThinkingPreview && (cleanLiveThinkingPreview.length > 140 || cleanLiveThinkingPreview.split('\n').length > 3),
    );
    const thinkingTriggerLabel = $derived.by(() => {
        if (isActivelyThinking) {
            if (thinkingElapsedSec !== null && thinkingElapsedSec >= 1) {
                return t($locale, 'chatPage.thinkingLiveSeconds', { seconds: thinkingElapsedSec });
            }
            return t($locale, 'chatPage.thinkingLive');
        }
        if (thinkingElapsedSec !== null && thinkingElapsedSec >= 1) {
            return t($locale, 'chatPage.thoughtForSeconds', { seconds: thinkingElapsedSec });
        }
        return t($locale, 'chatPage.thinking');
    });
    const liveProcessingStatusLabel = $derived.by(() => {
        const runningTool = (msg.toolCalls ?? []).findLast(tc => tc.status === 'running');
        if (runningTool) {
            const detail = runningTool.summary?.trim() || runningTool.name?.trim();
            if (detail) return detail;
        }
        if (isActivelyThinking) {
            return thinkingTriggerLabel;
        }
        if (msg.content?.trim()) {
            return t($locale, 'chatPage.working');
        }
        return t($locale, 'chatPage.thinkingLive');
    });
    const messageSources = $derived(
        !isStreamingMessage && msg.role === 'assistant' && msg.content
            ? extractMessageSources(msg.content)
            : [],
    );
    let sourcesExpanded = $state(false);
    let showRaw = $state(false);
    const visibleSources = $derived(
        sourcesExpanded ? messageSources : messageSources.slice(0, 3),
    );
    let editText = $state('');
    let editTextarea = $state<HTMLTextAreaElement>();
    let editCompositionEndMs = 0;
    $effect(() => {
        if (confirmingEdit) {
            editText = msg.content;
            void tick().then(() => {
                if (editTextarea) {
                    editTextarea.focus();
                    const end = editTextarea.value.length;
                    editTextarea.setSelectionRange(end, end);
                }
            });
        }
    });
    const actionPaths = {
        copy: 'M9 9h12v12H9zM15 5V3H3v12h2',
        check: 'M4 12l5 5L20 6',
        quote: 'M3 6h7v6q0 5-6 7l3-6H3zM14 6h7v6q0 5-6 7l3-6h-4z',
        edit: 'M4 16 17 3l4 4L8 20l-5 1zM14 6l4 4',
        raw: 'M7 7l-5 5 5 5M17 7l5 5-5 5M14 4l-4 16',
        rendered: 'M2 12Q12-3 22 12Q12 27 2 12ZM15 12a3 3 0 1 1-6 0 3 3 0 1 1 6 0',
        regenerate: 'M20 10a8 8 0 1 0 0 5M20 4v6h-6',
    };
</script>

{#snippet expertPill()}
    <span class="attribution-glass-pill expert-pill">
        <svg class="attribution-icon" viewBox="0 0 16 16" fill="none" aria-hidden="true">
            <path d="M8 1.75 9.65 5.85 14 7.5 9.65 9.15 8 13.25 6.35 9.15 2 7.5 6.35 5.85 8 1.75Z" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round" />
        </svg>
        <strong class="attribution-name">{attribution?.expert_name ?? msg.expertName ?? t($locale, 'chatInspector.attributionExpert')}</strong>
        <span class="attribution-kind-tag expert-tag">{t($locale, 'chatInspector.attributionExpert')}</span>
    </span>
{/snippet}

{#snippet actionLabel(icon: keyof typeof actionPaths, label: string)}
    <svg aria-hidden="true" width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">
        <title>{label}</title>
        <path d={actionPaths[icon]} />
    </svg>
    <span>{label}</span>
{/snippet}

{#snippet messageTime()}
    {#if msg.createdAtMs && Number.isFinite(msg.createdAtMs)}
        <time>{formatMessageTime(msg.createdAtMs, $locale)}</time>
    {/if}
{/snippet}

<article
    class="message"
    class:settled={!isStreamingMessage && !confirmingEdit}
    class:user={msg.role === 'user'}
    class:editing={confirmingEdit}
    class:assistant={msg.role === 'assistant'}
    class:attributed={isAttributed}
    class:attributed-expert={attribution?.kind === 'expert'}
    class:attributed-external={attribution?.kind === 'external_agent'}
    class:attributed-hybrid={attribution?.kind === 'expert_via_external'}
    class:search-highlighted={searchHighlighted}
    style:--expert-accent={msgExpertPalette?.accent}
    style:--expert-light={msgExpertPalette?.light}
    style:--expert-dark={msgExpertPalette?.dark}
    data-role={msg.role}
    data-attribution={attribution?.kind ?? 'none'}
    data-message-id={msg.id}
    aria-label={messageAriaLabel}
>
    {#if msg.role === 'user'}
        <span class="sr-only">{t($locale, 'chatInspector.you')}</span>

    {:else}
        <div class="message-head">
            <div class="message-role">
                {#if attribution?.kind === 'expert'}
                    <div class="attribution-header attribution-expert">
                        {@render expertPill()}
                        {#if attribution.model_id}<span class="attribution-model">{attribution.model_id}</span>{/if}
                    </div>
                {:else if attribution?.kind === 'external_agent'}
                    <div class="attribution-header attribution-external">
                        <strong class="attribution-name">Nola</strong>
                        <span class="attribution-glass-pill external-pill">
                            <span aria-hidden="true">●</span>
                            <strong class="attribution-name">{attribution.backend_name ?? attribution.backend_id ?? t($locale, 'chatInspector.attributionExternalAgent')}</strong>
                        </span>
                        {#if attribution.model_id}<code class="attribution-model-mono">{attribution.model_id}</code>{/if}
                    </div>
                {:else if attribution?.kind === 'expert_via_external'}
                    <div class="attribution-header attribution-hybrid">
                        {@render expertPill()}
                        {#if attribution.backend_name || attribution.backend_id}
                            <span class="attribution-via-pill">
                                {t($locale, 'chatInspector.attributionViaBackend', { backend: attribution.backend_name ?? attribution.backend_id ?? '' })}
                            </span>
                        {/if}
                        {#if attribution.model_id}<code class="attribution-model-mono">{attribution.model_id}</code>{/if}
                    </div>
                {:else}
                    <span class="nola-role-mark">
                        <span class="nola-role-glyph" aria-hidden="true">n</span>
                        <span>Nola</span>
                    </span>
                {/if}
            </div>

        </div>
    {/if}

    {#if confirmingEdit && msg.role === 'user'}
        <div class="inline-confirm" role="alertdialog" aria-label={t($locale, 'chatInspector.editTruncateConfirm')}>
            <label>
                {t($locale, 'chatInspector.editTruncateConfirm')}
                <textarea
                    class="inline-edit-textarea"
                    bind:this={editTextarea}
                    bind:value={editText}
                    rows="4"
                    disabled={sending}
                    oncompositionend={() => (editCompositionEndMs = Date.now())}
                    onkeydown={e => {
                        if (e.key === 'Escape') {
                            e.preventDefault();
                            oncancelEdit();
                        } else if (
                            (e.metaKey || e.ctrlKey) &&
                            e.key === 'Enter' &&
                            !isImeComposingKeyEvent(e, editCompositionEndMs) &&
                            !sending &&
                            (editText.trim() || msg.attachments?.length)
                        ) {
                            e.preventDefault();
                            onconfirmEdit(msg, editText);
                        }
                    }}
                ></textarea>
            </label>
            <div class="inline-confirm-actions">
                <button
                    type="button"
                    class="primary compact-action"
                    disabled={sending || (!editText.trim() && !msg.attachments?.length)}
                    onclick={() => onconfirmEdit(msg, editText)}
                >
                    {t($locale, 'shell.confirm')}
                </button>
                <button
                    type="button"
                    class="compact-action"
                    onclick={oncancelEdit}
                >
                    {t($locale, 'shell.cancel')}
                </button>
            </div>
        </div>
    {/if}

    {#if msg.expertMentions?.length}
        <div class="attachment-chips" aria-label={t($locale, 'rooms.experts')}>
            {#each msg.expertMentions as exp (exp.id)}
                <span class="attachment-chip expert-chip">@{exp.name}</span>
            {/each}
        </div>
    {/if}
    {#if msg.attachments?.length}
        <div class="attachment-chips">
            {#each msg.attachments as att, attIdx (attachmentItemKey(msg.id, attIdx, att.name))}
                <button
                    type="button"
                    class="attachment-chip attachment-chip-btn"
                    class:has-thumb={Boolean(att.dataUrl)}
                    title={att.name}
                    onclick={() => onopenAttachment(att)}
                >
                    {#if att.dataUrl}
                        <img class="attachment-thumb message-thumb" src={att.dataUrl} alt={att.name} />
                    {/if}
                    <span>{att.name}</span>
                </button>
            {/each}
        </div>
    {/if}

    {#if msg.reasoning}
        <div
            class="reasoning-box"
            class:open={reasoningOpen}
            class:live-thinking={isActivelyThinking}
            class:live-preview={showLiveThinkingPreview}
        >
            <button
                type="button"
                class="reasoning-trigger"
                aria-expanded={reasoningOpen}
                onclick={() => ontoggleReasoning(msg.id, !reasoningOpen)}
            >
                <span class="thinking-status-dot" class:pulsing={isActivelyThinking} aria-hidden="true"></span>
                <span class="disclosure-label" class:shimmer={isActivelyThinking}>
                    {thinkingTriggerLabel}
                </span>
                {#if isActivelyThinking && activeThinkingHeading}
                    <span class="thinking-active-step" title={activeThinkingHeading}>· {activeThinkingHeading}</span>
                {/if}
                <svg class="disclosure-chevron" viewBox="0 0 16 16" aria-hidden="true">
                    <path d="M4 6l4 4 4-4" />
                </svg>
            </button>
            <div class="reasoning-live-collapse" class:visible={showLiveThinkingPreview} inert={!showLiveThinkingPreview}>
                <div class="reasoning-clip">
                    <div
                        class="reasoning-live-window"
                        class:masked={livePreviewNeedsMask}
                        use:stickReasoningToBottom={showLiveThinkingPreview ? cleanLiveThinkingPreview : ''}
                    >
                        <div class="reasoning-live-text">{cleanLiveThinkingPreview}</div>
                    </div>
                </div>
            </div>
            <div class="reasoning-reveal" inert={!reasoningOpen}>
                <div class="reasoning-clip">
                    {#if reasoningOpen}
                        <div class="reasoning-prose" use:stickReasoningToBottom={isStreamingMessage ? msg.reasoning : ''}>
                            <Markdown prose source={msg.reasoning} streaming={isStreamingMessage} />
                        </div>
                    {/if}
                </div>
            </div>
        </div>
    {/if}
    {#if msg.toolCalls?.length}
        <ChatMessageToolCalls
            toolCalls={msg.toolCalls ?? []}
            isLive={isStreamingMessage}
            hasContent={Boolean(msg.content?.trim())}
            stage={isStreamingMessage ? (liveTurn?.stage ?? msg.stage ?? null) : (msg.stage ?? null)}
            startedAtMs={isStreamingMessage ? (liveTurn?.started_at_ms ?? msg.startedAtMs ?? msg.createdAtMs ?? null) : (msg.startedAtMs ?? msg.createdAtMs ?? null)}
            updatedAtMs={isStreamingMessage ? (liveTurn?.updated_at_ms ?? null) : (msg.finishedAtMs ?? null)}
        />
    {/if}

    {#if msg.uiSurfaces?.length}
        <div class="ui-surfaces">
            {#each msg.uiSurfaces as snap (snap.identity.surface_id)}
                <Surface
                    snapshot={snap}
                    oninteraction={onsurfaceInteraction}
                    onrefresh={onsurfaceRefresh}
                />
            {/each}
        </div>
    {/if}

    {#if msg.expertReplies?.length}
        <ChatExpertReplies replies={msg.expertReplies} {resolveAccent} />
    {/if}

    {#if shouldShowMessageBody(msg) && !(confirmingEdit && msg.role === 'user')}
        <div class="message-body">
            {#if msg.role === 'assistant'}
                {#if msg.content}
                    {#if showRaw && !isStreamingMessage}
                        <pre class="raw-output"><code>{msg.content}</code></pre>
                    {:else}
                        <Markdown prose source={msg.content} streaming={streaming && isLast} />
                    {/if}
                {/if}
            {:else}
                <p class="user-text">{msg.content}</p>
            {/if}
        </div>
    {/if}
    {#if messageSources.length > 0 && !isStreamingMessage}
        <section class="reply-references" aria-label={t($locale, 'chatPage.sourcesTitle')}>
            <p class="reply-references-heading">
                {t($locale, 'chatPage.sourcesTitle')} <span>{messageSources.length}</span>
            </p>
            <ol>
                {#each visibleSources as src, idx (src.url)}
                    <li>
                        <span>[{idx + 1}]</span>
                        <a href={src.url} title={src.url} target="_blank" rel="noopener noreferrer">
                            {src.title}{#if src.title !== src.host && !src.title.startsWith(src.host + ' · ')} · <bdi>{src.host}</bdi>{/if}
                        </a>
                    </li>
                {/each}
            </ol>
            {#if messageSources.length > 3}
                <button
                    type="button"
                    class="reply-references-toggle"
                    aria-expanded={sourcesExpanded}
                    onclick={() => (sourcesExpanded = !sourcesExpanded)}
                >
                    {sourcesExpanded ? t($locale, 'chatPage.fewerSources') : t($locale, 'chatPage.allSources')}
                </button>
            {/if}
        </section>
    {/if}
    {#if msg.outcome}
        <p class="turn-outcome" data-status={msg.outcome.status}>
            {#if msg.outcome.status === 'incomplete' && msg.outcome.stopReason === 'max_steps'}
                {t($locale, 'chatPage.stepLimit')}
            {:else if msg.outcome.status === 'incomplete' && msg.outcome.stopReason === 'no_progress'}
                {t($locale, 'chatPage.noProgress')}
            {:else}
                {t($locale, `activity.status.${msg.outcome.status}`)}
            {/if}
            {#if msg.outcome.error && msg.outcome.error.trim() !== activeError.trim()}<span>{msg.outcome.error}</span>{/if}
        </p>
    {/if}
    <div class="message-footer-slot" class:user-footer={msg.role === 'user'}>
        {#if msg.role === 'assistant' && isStreamingMessage}
            <div class="reply-waiting" role="status" aria-live="polite">
                <span class="reply-waiting-label">{liveProcessingStatusLabel}</span>
                <span class="dots" aria-hidden="true"><i></i><i></i><i></i></span>
            </div>
        {/if}
        <div
            class="message-actions"
            class:user-actions={msg.role === 'user'}
            class:assistant-actions={msg.role !== 'user'}
            class:is-hidden={msg.role !== 'user' && isStreamingMessage}
            aria-hidden={msg.role !== 'user' && isStreamingMessage ? 'true' : undefined}
        >
            {@render messageTime()}
            <button type="button" class="msg-action" onclick={() => oncopy(msg)}>
                {@render actionLabel(copied ? 'check' : 'copy', copied ? t($locale, 'chatInspector.copied') : t($locale, 'chatInspector.copy'))}
            </button>
            {#if onquote && msg.content && (msg.role === 'user' || !streaming)}
                <button type="button" class="msg-action" onclick={() => onquote(msg)}>
                    {@render actionLabel('quote', t($locale, 'chatPage.quote'))}
                </button>
            {/if}
            {#if msg.role === 'user'}
                {#if !streaming}
                    <button type="button" class="msg-action" disabled={sending} onclick={() => onrequestEdit(msgIndex)}>
                        {@render actionLabel('edit', t($locale, 'chatInspector.edit'))}
                    </button>
                {/if}
            {:else if !streaming}
                {#if msg.content}
                    <button type="button" class="msg-action" class:active={showRaw} aria-pressed={showRaw} onclick={() => (showRaw = !showRaw)}>
                        {@render actionLabel(showRaw ? 'rendered' : 'raw', showRaw ? t($locale, 'chatInspector.renderedView') : t($locale, 'chatInspector.rawOutput'))}
                    </button>
                {/if}
                <button type="button" class="msg-action" disabled={sending} onclick={() => onregenerate(msgIndex)}>
                    {@render actionLabel('regenerate', t($locale, 'chatInspector.regenerate'))}
                </button>
            {/if}
        </div>
    </div>
</article>

<style>
    .sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
    .message-footer-slot { display: grid; align-items: center; min-height: 32px; }
    .message-footer-slot > * { grid-area: 1 / 1; }
    .message-footer-slot.user-footer { justify-items: end; }
    .reply-waiting { display: inline-flex; align-items: center; gap: 6px; min-height: 24px; max-width: 100%; font-size: 12.5px; font-weight: 500; color: var(--muted); transition: opacity 200ms ease; }
    .reply-waiting-label { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .dots { display: flex; gap: 4px; contain: layout style paint; will-change: transform, opacity; transform: translateZ(0); }
    .dots i { width: 4px; height: 4px; border-radius: 50%; background: currentColor; contain: layout style paint; will-change: transform, opacity; transform: translateZ(0); }
    @media (prefers-reduced-motion: no-preference) {
        .dots i { animation: waiting 1.26s ease-in-out infinite; }
        .dots i:nth-child(2) { animation-delay: .16s; }
        .dots i:nth-child(3) { animation-delay: .32s; }
    }
    @keyframes waiting { 0%, 60%, 100% { opacity: .5; transform: translate3d(0, 0, 0); } 30% { opacity: 1; transform: translate3d(0, -2px, 0); } }
    .message { position: relative; display: flex; flex-direction: column; gap: 10px; min-width: 0; }
    .message.settled { content-visibility: auto; contain-intrinsic-size: auto 180px; }
    .message.user { align-self: flex-end; max-width: min(82%, 760px); width: fit-content; align-items: flex-end; gap: 4px; }
    .message.user .message-body { max-width: 100%; min-width: 0; padding: 11px 16px; border-radius: 20px 20px 6px 20px; border: 1px solid var(--user-bubble-border); background: var(--user-bubble); color: var(--user-bubble-ink, var(--content)); }
    :global(:root[data-reading-font='serif']) .message.user .message-body { font-family: "Times New Roman", "Songti SC", "STSong", "Noto Serif CJK SC", Georgia, serif; }
    :global(:root[data-reading-font='mono']) .message.user .message-body { font-family: var(--font-code, ui-monospace, SFMono-Regular, Menlo, monospace); font-size: 0.94em; }
    .message.user.editing { align-items: stretch; width: min(84%, 640px); }
    .message.user .attachment-chip { color: var(--content); }
    .message.assistant { width: 100%; padding: 6px 2px; border: none; border-radius: 0; background: transparent; }
    .message.assistant.attributed { position: relative; padding: 8px 4px 8px 16px; }
    .message.assistant.attributed::before { content: ''; position: absolute; left: 2px; top: 8px; bottom: 8px; width: 2.5px; border-radius: 999px; background: var(--attr-expert-accent); }
    .message.assistant.attributed-hybrid::before { background: linear-gradient(180deg, var(--attr-expert-accent) 0%, var(--attr-external-accent) 100%); }
    .attribution-header { display: inline-flex; align-items: center; flex-wrap: wrap; gap: 6px; min-width: 0; }
    .attribution-glass-pill { display: inline-flex; align-items: center; gap: 6px; padding: 3px 9px 3px 7px; border-radius: 999px; font-size: 12px; line-height: 1.25; box-shadow: inset 0 1px 0 var(--glass-specular-top); }
    .attribution-glass-pill.expert-pill { color: var(--attr-expert-accent); background: var(--attr-expert-bg); border: 1px solid var(--attr-expert-border); }
    .attribution-glass-pill.external-pill { color: var(--attr-external-accent); background: var(--attr-external-bg); border: 1px solid var(--attr-external-border); }
    .attribution-icon { width: 13px; height: 13px; flex: none; }
    .attribution-name { color: var(--content); font-weight: 650; font-size: 12.5px; letter-spacing: -0.01em; }
    .attribution-kind-tag { display: inline-flex; align-items: center; padding: 1px 6px; border-radius: 999px; font-size: 10.5px; font-weight: 600; letter-spacing: 0.01em; }
    .attribution-kind-tag.expert-tag { color: var(--attr-expert-accent); background: color-mix(in srgb, var(--attr-expert-accent) 13%, transparent); }
    .attribution-via-pill { display: inline-flex; align-items: center; padding: 3px 8px; border-radius: 999px; font-size: 11px; font-weight: 600; color: var(--attr-external-accent); background: var(--attr-external-bg); border: 1px solid var(--attr-external-border); box-shadow: inset 0 1px 0 var(--glass-specular-top); }
    .attribution-model { font-size: 11.5px; font-weight: 500; color: var(--muted); }
    .attribution-model-mono { font-family: var(--font-code); font-size: 11px; font-weight: 500; color: var(--muted); padding: 2px 7px; border-radius: 999px; background: var(--composer-pill-bg); border: 1px solid var(--hairline); }
    .message-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; min-height: 24px; }
    .message-role { font-size: 12px; font-weight: 600; color: var(--muted); }
    .nola-role-mark { display: inline-flex; align-items: center; gap: 7px; color: var(--muted); font-size: 12.5px; font-weight: 600; }
    .nola-role-glyph { display: inline-grid; place-items: center; width: 20px; height: 20px; border-radius: 50%; background: var(--panel); border: 1px solid var(--border); color: var(--content); font-family: var(--font-display); font-size: 13px; font-weight: 700; line-height: 1; }
    .message-actions { display: flex; align-items: center; flex-wrap: wrap; gap: 0; max-width: 100%; min-height: 32px; transition: opacity 240ms cubic-bezier(0.22, 1, 0.36, 1), transform 240ms cubic-bezier(0.22, 1, 0.36, 1); }
    .message-actions.is-hidden { opacity: 0; transform: translateY(4px); pointer-events: none; visibility: hidden; }
    .message-actions time { color: var(--ink-muted); font-size: 11px; font-variant-numeric: tabular-nums; margin-right: 7px; }
    .user-actions { justify-content: flex-end; }
    .message.search-highlighted { outline: 2px solid var(--accent, var(--info)); outline-offset: 4px; border-radius: 14px; }
    .msg-action { display: grid; place-items: center; min-width: 32px; min-height: 32px; padding: 0; border: none; background: transparent; color: var(--ink-muted); border-radius: 50%; cursor: pointer; }
    .msg-action svg { width: 15px; height: 15px; }
    .msg-action span { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
    .msg-action.active, .msg-action:hover { color: var(--content); background: var(--composer-pill-hover-bg); border-color: transparent; }
    @media (hover: hover) and (pointer: fine) {
        .user-actions .msg-action { opacity: 0; transition: opacity 120ms ease; }
        .message.user:is(:hover, :focus-within) .msg-action { opacity: 1; }
    }
    @media (pointer: coarse), (max-width: 600px) {
        .msg-action { min-width: 44px; min-height: 44px; }
        .msg-action svg { width: 17px; height: 17px; }
    }
    .inline-confirm { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 10px; padding: 10px 14px; border-radius: 14px; border: 1px solid color-mix(in srgb, var(--warning) 36%, var(--dialog-border)); background: var(--dialog-bg, var(--surface)); color: var(--content); font-size: 12.5px; box-shadow: var(--shadow-float); }
    .inline-confirm label { flex: 1 1 100%; width: 100%; display: grid; gap: 6px; }
    .inline-edit-textarea { width: 100%; min-height: 92px; resize: vertical; }
    .inline-confirm-actions { display: flex; align-items: center; gap: 6px; }
    .compact-action { min-height: 28px; min-width: 0; padding: 3px 10px; font-size: 12px; border-radius: 6px; }
    .attachment-chips { display: flex; flex-wrap: wrap; gap: 6px; }
    .attachment-chip { display: inline-flex; align-items: center; gap: 6px; padding: 3px 8px; border: 1px solid var(--border); border-radius: 999px; background: var(--panel); font-size: 12px; }
    .attachment-chip.has-thumb { border-radius: 10px; padding: 4px 8px 4px 4px; }
    .attachment-chip-btn { color: var(--content); cursor: pointer; min-width: 0; min-height: 0; }
    .attachment-chip-btn:hover { border-color: var(--info); }
    .attachment-thumb { width: 28px; height: 28px; object-fit: cover; border-radius: 6px; border: 1px solid var(--border); flex-shrink: 0; }
    .attachment-thumb.message-thumb { width: 48px; height: 48px; }
    .expert-chip { border-color: var(--info); color: var(--content); }
    .reasoning-box { padding: 2px 0; font-size: 13px; }
    .reasoning-trigger {
        width: auto; max-width: 100%; border: 0; border-radius: 8px; background: transparent;
        padding: 3px 8px 3px 2px; font: inherit; font-size: 12.5px; text-align: start;
        cursor: pointer; color: var(--muted); display: inline-flex; align-items: center; gap: 7px; min-height: 28px;
        contain: layout style;
        transition: color 140ms ease, background-color 140ms ease;
    }
    .reasoning-trigger:hover { color: var(--content); background: var(--composer-pill-hover-bg); }
    .thinking-status-dot {
        width: 6px; height: 6px; border-radius: 999px; flex: none;
        background: color-mix(in srgb, var(--muted) 65%, transparent);
    }
    .thinking-status-dot.pulsing {
        background: var(--info);
        box-shadow: 0 0 0 3px color-mix(in srgb, var(--info) 20%, transparent);
        animation: thinkingDotPulse 1.8s ease-in-out infinite;
    }
    @keyframes thinkingDotPulse {
        0%, 100% { opacity: 0.45; transform: scale(0.88); }
        50% { opacity: 1; transform: scale(1.12); }
    }
    .disclosure-label { flex: none; font-weight: 500; font-variant-numeric: tabular-nums; }
    .disclosure-label.shimmer {
        color: var(--content);
        animation: thinkingShimmer 1.8s ease-in-out infinite;
        will-change: opacity;
    }
    @keyframes thinkingShimmer {
        0%, 100% { opacity: 0.58; }
        50% { opacity: 1; }
    }
    .thinking-active-step {
        min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap;
        font-size: 12px; font-weight: 400; color: var(--muted); opacity: 0.85;
    }
    .disclosure-chevron { width: 13px; height: 13px; flex: none; fill: none; stroke: currentColor; stroke-width: 1.9; stroke-linecap: round; stroke-linejoin: round; opacity: 0.6; transform-origin: 50% 50%; transition: transform 220ms cubic-bezier(.25, .1, .25, 1), opacity 160ms ease; }
    .reasoning-box.open .disclosure-chevron { transform: rotate(180deg); opacity: 0.9; }
    .reasoning-live-collapse {
        display: grid; grid-template-rows: 0fr; opacity: 0;
        transition: grid-template-rows 220ms cubic-bezier(.22, 1, .36, 1), opacity 180ms ease;
    }
    .reasoning-live-collapse.visible { grid-template-rows: 1fr; opacity: 1; }
    .reasoning-box.open .reasoning-live-collapse { transition: none; }
    .reasoning-live-window {
        margin: 4px 0 6px 4px;
        padding: 2px 0 2px 12px;
        border-left: 2px solid var(--hairline);
        max-height: 84px;
        overflow-y: auto;
        overscroll-behavior: contain;
        scrollbar-width: none;
    }
    .reasoning-live-window.masked {
        -webkit-mask-image: linear-gradient(to bottom, transparent 0%, #000 30%, #000 100%);
        mask-image: linear-gradient(to bottom, transparent 0%, #000 30%, #000 100%);
    }
    .reasoning-live-window::-webkit-scrollbar { display: none; }
    .reasoning-live-text {
        white-space: pre-wrap; overflow-wrap: anywhere;
        font-size: 12.5px; line-height: 1.58; color: var(--muted); opacity: 0.9;
    }
    .reasoning-reveal { display: grid; grid-template-rows: 0fr; opacity: 0; transition: grid-template-rows 220ms cubic-bezier(.25, .1, .25, 1), opacity 160ms ease; }
    .reasoning-box.open .reasoning-reveal { grid-template-rows: 1fr; opacity: 1; }
    .reasoning-clip { min-height: 0; min-width: 0; overflow: hidden; }
    .reasoning-prose {
        margin: 6px 0 8px 4px;
        padding: 2px 6px 2px 12px;
        border-left: 2px solid var(--hairline);
        max-height: 320px;
        overflow-y: auto;
        overscroll-behavior: contain;
        font-size: 12.5px;
        line-height: 1.62;
        color: var(--muted);
    }
    .reasoning-prose :global(p) { margin: 0 0 0.55em; }
    .reasoning-prose :global(p:last-child) { margin-bottom: 0; }
    .reasoning-prose :global(strong) { color: color-mix(in srgb, var(--content) 82%, var(--muted)); font-weight: 600; }
    @media (prefers-reduced-motion: reduce) {
        .reasoning-reveal, .disclosure-chevron { transition: none; }
        .thinking-status-dot.pulsing, .disclosure-label.shimmer { animation: none; }
        .disclosure-label.shimmer { background: none; color: var(--muted); -webkit-background-clip: border-box; background-clip: border-box; }
    }
    .ui-surfaces { display: flex; flex-direction: column; gap: 8px; }
    .user-text { margin: 0; white-space: pre-wrap; overflow-wrap: anywhere; line-height: 1.55; }
    @media (max-width: 760px) {
        .user-text { line-height: 1.72; }
        .reasoning-live-text, .reasoning-prose { line-height: 1.68; }
    }
    .turn-outcome { margin: 0.5rem 0 0; font-size: 0.875rem; color: var(--muted); overflow-wrap: anywhere; }
    .turn-outcome span { display: block; }
    .reply-references { font-size: 12px; color: var(--citation-muted, #606060); margin-top: 6px; padding-top: 8px; border-top: 1px solid var(--hairline); }
    @media (prefers-color-scheme: dark) { :global(:root:not([data-appearance='light'])) .reply-references { color: var(--citation-muted, #a3a3a3); } }
    :global(:root[data-appearance='dark']) .reply-references { color: var(--citation-muted, #a3a3a3); }
    .reply-references-heading { margin: 0; font-weight: 500; }
    .reply-references-heading span { margin-inline-start: 4px; font-variant-numeric: tabular-nums; }
    .reply-references ol { list-style: none; padding: 0; margin: 4px 0 0; }
    .reply-references li { display: flex; gap: 6px; align-items: baseline; min-height: 26px; padding-block: 3px; }
    .reply-references li > span { flex: none; font-variant-numeric: tabular-nums; }
    .reply-references a { color: inherit; text-decoration: none; overflow-wrap: anywhere; min-width: 0; }
    .reply-references-toggle { margin-top: 2px; padding: 4px 0; min-height: 28px; min-width: 0; border: 0; background: transparent; color: inherit; font: inherit; cursor: pointer; }
    .reply-references :is(a, .reply-references-toggle):is(:hover, :focus-visible) { color: var(--content); text-decoration: none; }
    .raw-output { margin: 0; padding: 12px 14px; border-radius: 10px; border: 1px solid var(--border); background: var(--surface-2, var(--bg-2)); color: var(--content, var(--fg)); font-family: var(--font-mono, ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace); font-size: 13px; line-height: 1.55; white-space: pre-wrap; overflow-wrap: anywhere; user-select: text; -webkit-user-select: text; max-height: 60vh; overflow: auto; }
    @media (pointer: coarse) { .reply-references li, .reply-references-toggle { min-height: 44px; } }
</style>
