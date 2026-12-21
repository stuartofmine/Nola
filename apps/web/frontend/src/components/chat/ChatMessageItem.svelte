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
    import { tick, untrack } from 'svelte';
    import { locale, localizedToolName, t } from '../../lib/i18n';
    import { isImeComposingKeyEvent } from '../../lib/ime';
    import { formatToolInlinePreview, shouldShowMessageBody, stickReasoningToBottom } from '../../lib/chatHelpers';
    import { attachmentItemKey } from '../../lib/interactionQueue';
    import { extractMessageSources } from '../../lib/messageSources';
    import { resolveReplyAttribution } from '../../lib/replyAttribution';
    import { uiIdentityKey, type UiInteraction, type UiSubmissionOutcome } from '../../lib/generativeUi';
    import type { V2Attachment, V2LiveTurnSnapshot, V2Message } from '../../lib/v2Chat';
    import Markdown from '../Markdown.svelte';
    import Surface from '../../vendor/a2ui-svelte/render/Surface.svelte';
    import {
        computeExecutionElapsedMs,
        formatCompletedStageSummary,
        formatElapsedDuration,
        resolveActiveStage,
        resolveAnchorToolCall,
    } from '../../lib/executionStages';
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
    let replyWaitingMounted = $state(untrack(() => streaming && isLast && msg.role === 'assistant'));
    $effect(() => {
        if (isStreamingMessage) {
            replyWaitingMounted = true;
            return;
        }
        if (!replyWaitingMounted) return;
        const timer = setTimeout(() => {
            replyWaitingMounted = false;
        }, 240);
        return () => clearTimeout(timer);
    });
    let prevHasBodyContent = $state(false);
    $effect(() => {
        const hasBody = Boolean(msg.content?.trim());
        if (isStreamingMessage && hasBody && !prevHasBodyContent && reasoningOpen) {
            ontoggleReasoning(msg.id, false);
        }
        prevHasBodyContent = hasBody;
    });
    const hasReasoning = $derived(Boolean(msg.reasoning?.trim()));
    const toolCalls = $derived(msg.toolCalls ?? []);
    const hasTools = $derived(toolCalls.length > 0);
    const hasProcess = $derived(hasReasoning || hasTools);
    const hasRunningTool = $derived(toolCalls.some(tc => tc.status === 'running'));
    const isActivelyThinking = $derived(
        isStreamingMessage &&
            hasReasoning &&
            !msg.content?.trim() &&
            !hasRunningTool,
    );
    const isProcessLive = $derived(
        isActivelyThinking || hasRunningTool || (isStreamingMessage && hasTools && !msg.content?.trim()),
    );
    const processStage = $derived(
        isStreamingMessage ? (liveTurn?.stage ?? msg.stage ?? null) : (msg.stage ?? null),
    );
    const processStartedAtMs = $derived(
        isStreamingMessage
            ? (liveTurn?.started_at_ms ?? msg.startedAtMs ?? msg.createdAtMs ?? null)
            : (msg.startedAtMs ?? msg.createdAtMs ?? null),
    );
    const processUpdatedAtMs = $derived(
        isStreamingMessage ? (liveTurn?.updated_at_ms ?? null) : (msg.finishedAtMs ?? null),
    );
    let processNowMs = $state(Date.now());
    $effect(() => {
        if (!hasTools || !isProcessLive) return;
        processNowMs = Date.now();
        const timer = setInterval(() => {
            processNowMs = Date.now();
        }, 1000);
        return () => clearInterval(timer);
    });
    const toolElapsedMs = $derived(
        hasTools
            ? computeExecutionElapsedMs(toolCalls, processStartedAtMs, processUpdatedAtMs, processNowMs, isProcessLive)
            : 0,
    );
    const toolElapsedText = $derived(toolElapsedMs >= 1000 ? formatElapsedDuration(toolElapsedMs) : '');
    const activeToolStage = $derived(resolveActiveStage(toolCalls, processStage, Boolean(msg.content?.trim())));
    const activeToolDescription = $derived.by(() => {
        if (!hasRunningTool || activeToolStage === 'draftingReply') return '';
        const anchor = resolveAnchorToolCall(toolCalls);
        const args = anchor?.arguments && typeof anchor.arguments === 'object' && !Array.isArray(anchor.arguments)
            ? (anchor.arguments as Record<string, unknown>)
            : null;
        if (args && typeof args.description === 'string') {
            const cleaned = args.description.trim().split('\n')[0].trim();
            if (cleaned) return cleaned;
        }
        return '';
    });
    const liveToolHeading = $derived(
        activeToolDescription || t($locale, `chatPage.execStageLive_${activeToolStage}`),
    );
    const activeToolTarget = $derived.by(() => {
        if (!hasRunningTool || activeToolDescription || activeToolStage === 'draftingReply') return '';
        const anchor = resolveAnchorToolCall(toolCalls);
        if (!anchor) return '';
        return formatToolInlinePreview(anchor, '') || localizedToolName($locale, anchor.name);
    });
    const completedToolsSummary = $derived(
        hasTools
            ? (formatCompletedStageSummary(toolCalls, (key, params) => t($locale, key, params)) || t($locale, 'chatPage.execProcess'))
            : '',
    );
    let thinkingStartMs = $state<number | null>(null);
    let thinkingAccumulatedMs = $state(0);
    let thinkingElapsedSec = $state<number | null>(null);
    $effect(() => {
        if (isActivelyThinking) {
            const start = thinkingStartMs ?? Date.now();
            if (thinkingStartMs === null) thinkingStartMs = start;
            const update = () => {
                const totalMs = thinkingAccumulatedMs + Math.max(0, Date.now() - start);
                thinkingElapsedSec = Math.max(0, Math.floor(totalMs / 1000));
            };
            update();
            const timer = setInterval(update, 1000);
            return () => clearInterval(timer);
        } else if (thinkingStartMs !== null) {
            thinkingAccumulatedMs += Math.max(0, Date.now() - thinkingStartMs);
            thinkingElapsedSec = Math.max(1, Math.round(thinkingAccumulatedMs / 1000));
            thinkingStartMs = null;
        }
    });
    let reasoningMounted = $state(false);
    $effect(() => {
        if (reasoningOpen) {
            reasoningMounted = true;
            return;
        }
        if (!reasoningMounted) return;
        const timer = setTimeout(() => {
            reasoningMounted = false;
        }, 240);
        return () => clearTimeout(timer);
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
        showLiveThinkingPreview && (cleanLiveThinkingPreview.length > 120 || cleanLiveThinkingPreview.split('\n').length > 3),
    );
    const thinkingTriggerLabel = $derived.by(() => {
        if (isActivelyThinking || (isProcessLive && !hasRunningTool)) {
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
        if (msg.content?.trim()) {
            return t($locale, 'chatPage.working');
        }
        if (isActivelyThinking) {
            return t($locale, 'chatPage.thinkingLive');
        }
        const calls = msg.toolCalls ?? [];
        for (let i = calls.length - 1; i >= 0; i--) {
            if (calls[i].status === 'running') {
                return t($locale, 'chatPage.working');
            }
        }
        return t($locale, 'chatPage.thinkingLive');
    });
    const messageSources = $derived(
        !isStreamingMessage && msg.role === 'assistant' && msg.content
            ? extractMessageSources(msg.content)
            : [],
    );
    const assistantImageAttachments = $derived(
        msg.role === 'assistant' && msg.attachments?.length
            ? msg.attachments.filter(
                  att =>
                      att.mimeType?.toLowerCase().startsWith('image/') &&
                      Boolean(att.url || att.dataUrl),
              )
            : [],
    );
    const chipAttachments = $derived(
        msg.role === 'assistant'
            ? (msg.attachments ?? []).filter(
                  att =>
                      !(
                          att.mimeType?.toLowerCase().startsWith('image/') &&
                          Boolean(att.url || att.dataUrl)
                      ),
              )
            : (msg.attachments ?? []),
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

{#snippet nolaRoleMark()}
    <span class="nola-role-mark">
        <span class="nola-role-glyph" aria-hidden="true">n</span>
        <span class="nola-role-name">Nola</span>
    </span>
{/snippet}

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
                        {@render nolaRoleMark()}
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
                    {@render nolaRoleMark()}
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
    {#if chipAttachments.length}
        <div class="attachment-chips">
            {#each chipAttachments as att, attIdx (attachmentItemKey(msg.id, attIdx, att.id || att.name))}
                {@const hasImageThumb = (att.mimeType.toLowerCase().startsWith('image/') && Boolean(att.url || att.dataUrl)) || Boolean(att.dataUrl?.startsWith('data:image/'))}
                <button
                    type="button"
                    class="attachment-chip attachment-chip-btn"
                    class:has-thumb={hasImageThumb}
                    title={att.name}
                    onclick={() => onopenAttachment(att)}
                >
                    {#if hasImageThumb}
                        <img class="attachment-thumb message-thumb" src={att.dataUrl || att.url} alt={att.name} />
                    {/if}
                    <span>{att.name}</span>
                </button>
            {/each}
        </div>
    {/if}

    {#if hasProcess}
        <div
            class="process-disclosure"
            class:open={reasoningOpen}
            class:live={isProcessLive}
            class:live-thinking={isActivelyThinking}
            class:live-preview={showLiveThinkingPreview}
            data-live={isProcessLive ? 'true' : 'false'}
            data-open={reasoningOpen ? 'true' : 'false'}
        >
            <button
                type="button"
                class="process-trigger"
                aria-expanded={reasoningOpen}
                onclick={() => ontoggleReasoning(msg.id, !reasoningOpen)}
            >
                <span class="process-status-slot" aria-hidden="true">
                    {#if isProcessLive}
                        <span class="process-live-dot"></span>
                    {:else}
                        <svg class="process-done-icon" width="12" height="12" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round">
                            <circle cx="2.5" cy="4" r="0.9" fill="currentColor" stroke="none" />
                            <path d="M5.75 4H13.5" />
                            <circle cx="2.5" cy="8" r="0.9" fill="currentColor" stroke="none" />
                            <path d="M5.75 8H13.5" />
                            <circle cx="2.5" cy="12" r="0.9" fill="currentColor" stroke="none" />
                            <path d="M5.75 12H13.5" />
                        </svg>
                    {/if}
                </span>
                {#if hasRunningTool}
                    <span class="process-title">{liveToolHeading}</span>
                    {#if toolElapsedText}
                        <span class="process-meta">· {toolElapsedText}</span>
                    {/if}
                    {#if activeToolTarget}
                        <span class="process-target-chip" title={activeToolTarget}>{activeToolTarget}</span>
                    {/if}
                {:else if isProcessLive}
                    <span class="process-title shimmer">{thinkingTriggerLabel}</span>
                    {#if isActivelyThinking && activeThinkingHeading}
                        <span class="thinking-active-step" title={activeThinkingHeading}>· {activeThinkingHeading}</span>
                    {/if}
                {:else if hasTools}
                    <span class="process-title">{completedToolsSummary}</span>
                    {#if toolElapsedText}
                        <span class="process-meta">· {toolElapsedText}</span>
                    {/if}
                {:else}
                    <span class="process-title">{thinkingTriggerLabel}</span>
                {/if}
                <span class="process-trailing">
                    {#if hasTools}
                        <span class="process-tool-count">
                            <svg width="10.5" height="10.5" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                                <path d="M10.4 2.6a3.4 3.4 0 0 0-3.9 4.5L2.4 11.2a1.3 1.3 0 0 0 1.8 1.8l4.1-4.1a3.4 3.4 0 0 0 4.5-3.9l-1.9 1.9-1.8-1.8 1.3-2.5Z" />
                            </svg>
                            <span>{toolCalls.length}</span>
                        </span>
                    {/if}
                    <svg class="disclosure-chevron" width="14" height="14" viewBox="0 0 16 16" aria-hidden="true">
                        <path d="M4 6l4 4 4-4" />
                    </svg>
                </span>
            </button>
            {#if hasReasoning}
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
            {/if}
            <div class="reasoning-reveal" inert={!reasoningOpen}>
                <div class="reasoning-clip">
                    {#if hasReasoning && reasoningMounted}
                        <div class="reasoning-prose" use:stickReasoningToBottom={isStreamingMessage ? (msg.reasoning ?? '') : ''}>
                            <Markdown prose source={msg.reasoning ?? ''} streaming={isStreamingMessage} />
                        </div>
                    {/if}
                    {#if hasTools}
                        <ChatMessageToolCalls
                            embedded={true}
                            hasReasoningAbove={hasReasoning}
                            {toolCalls}
                            isLive={isStreamingMessage}
                            hasContent={Boolean(msg.content?.trim())}
                            stage={processStage}
                            startedAtMs={processStartedAtMs}
                            updatedAtMs={processUpdatedAtMs}
                        />
                    {/if}
                </div>
            </div>
        </div>
    {/if}

    {#if msg.uiSurfaces?.length}
        <div class="ui-surfaces">
            {#each msg.uiSurfaces as snap (uiIdentityKey(snap.identity))}
                <Surface
                    snapshot={snap}
                    streaming={isStreamingMessage}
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
    {#if assistantImageAttachments.length > 0}
        <div class="assistant-image-gallery">
            {#each assistantImageAttachments as att, imgIdx (attachmentItemKey(msg.id, imgIdx, att.id || att.url || att.name))}
                {@const imgSrc = att.url || att.dataUrl || ''}
                <figure class="assistant-image-card">
                    <button
                        type="button"
                        class="assistant-image-btn"
                        title={att.name}
                        onclick={() => onopenAttachment(att)}
                    >
                        <img
                            class="assistant-generated-image"
                            src={imgSrc}
                            alt={att.name}
                            loading="lazy"
                        />
                    </button>
                    {#if att.url}
                        <figcaption class="assistant-image-caption">
                            <a href={att.url} target="_blank" rel="noopener noreferrer" title={att.name}>{att.name}</a>
                        </figcaption>
                    {/if}
                </figure>
            {/each}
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
        {#if msg.role === 'assistant' && replyWaitingMounted}
            <div
                class="reply-waiting"
                class:is-hidden={!isStreamingMessage}
                role="status"
                aria-live="polite"
                aria-hidden={!isStreamingMessage ? 'true' : undefined}
                inert={!isStreamingMessage}
            >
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
            inert={msg.role !== 'user' && isStreamingMessage}
        >
            {@render messageTime()}
            <button type="button" class="msg-action" onclick={() => oncopy(msg)}>
                {@render actionLabel(copied ? 'check' : 'copy', copied ? t($locale, 'chatInspector.copied') : t($locale, 'chatInspector.copy'))}
            </button>
            {#if onquote && msg.content}
                <button type="button" class="msg-action" disabled={msg.role !== 'user' && isStreamingMessage} onclick={() => onquote(msg)}>
                    {@render actionLabel('quote', t($locale, 'chatPage.quote'))}
                </button>
            {/if}
            {#if msg.role === 'user'}
                {#if !streaming}
                    <button type="button" class="msg-action" disabled={sending} onclick={() => onrequestEdit(msgIndex)}>
                        {@render actionLabel('edit', t($locale, 'chatInspector.edit'))}
                    </button>
                {/if}
            {:else}
                {#if msg.content}
                    <button type="button" class="msg-action" class:active={showRaw} aria-pressed={showRaw} disabled={isStreamingMessage} onclick={() => (showRaw = !showRaw)}>
                        {@render actionLabel(showRaw ? 'rendered' : 'raw', showRaw ? t($locale, 'chatInspector.renderedView') : t($locale, 'chatInspector.rawOutput'))}
                    </button>
                {/if}
                <button type="button" class="msg-action" disabled={sending || isStreamingMessage} onclick={() => onregenerate(msgIndex)}>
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
    .reply-waiting { display: inline-flex; align-items: center; gap: 6px; min-height: 24px; max-width: 100%; font-size: 12.5px; font-weight: 500; color: var(--muted); opacity: 1; visibility: visible; transition: opacity 240ms ease-out, visibility 0s linear 0s; }
    .reply-waiting.is-hidden { opacity: 0; pointer-events: none; visibility: hidden; transition: opacity 240ms ease-out, visibility 0s linear 240ms; }
    .reply-waiting.is-hidden .dots i { animation-play-state: paused; }
    .reply-waiting-label { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .dots { display: flex; gap: 4px; contain: layout style paint; }
    .dots i { width: 4px; height: 4px; border-radius: 50%; background: currentColor; contain: layout style paint; }
    @media (prefers-reduced-motion: no-preference) {
        .reply-waiting:not(.is-hidden) .dots i { will-change: transform, opacity; animation: waiting 1.26s ease-in-out infinite; }
        .reply-waiting:not(.is-hidden) .dots i:nth-child(2) { animation-delay: .16s; }
        .reply-waiting:not(.is-hidden) .dots i:nth-child(3) { animation-delay: .32s; }
    }
    @keyframes waiting { 0%, 60%, 100% { opacity: .5; transform: translate3d(0, 0, 0); } 30% { opacity: 1; transform: translate3d(0, -2px, 0); } }
    .message { position: relative; display: flex; flex-direction: column; gap: 10px; min-width: 0; }
    .message.settled { contain: layout style paint; content-visibility: auto; contain-intrinsic-block-size: auto 120px; }
    .message.user { align-self: flex-end; max-width: min(76%, 760px); width: fit-content; align-items: flex-end; gap: 4px; }
    .message.user .message-body { max-width: 100%; min-width: 0; padding: 12px 16px; border-radius: 20px 20px 6px 20px; border: 1px solid var(--user-bubble-border); background: var(--user-bubble); color: var(--user-bubble-ink, var(--content)); box-shadow: 0 2px 6px rgb(0 0 0 / 0.06); }
    @media (prefers-color-scheme: dark) {
        :global(:root:not([data-appearance='light'])) .message.user .message-body { box-shadow: 0 2px 6px rgb(0 0 0 / 0.20); }
    }
    :global(:root[data-appearance='dark']) .message.user .message-body { box-shadow: 0 2px 6px rgb(0 0 0 / 0.20); }
    :global(:root[data-reading-font='serif']) .message.user .message-body { font-family: "Times New Roman", "Songti SC", "STSong", "Noto Serif CJK SC", Georgia, serif; }
    :global(:root[data-reading-font='mono']) .message.user .message-body { font-family: var(--font-code, ui-monospace, SFMono-Regular, Menlo, monospace); font-size: 0.94em; }
    .message.user.editing { align-items: stretch; width: min(84%, 640px); }
    .message.user .attachment-chip { color: var(--content); }
    .assistant-image-gallery { display: flex; flex-wrap: wrap; gap: 12px; margin-top: 4px; }
    .assistant-image-card { margin: 0; display: flex; flex-direction: column; gap: 6px; max-width: min(100%, 480px); }
    .assistant-image-btn { display: block; padding: 0; border: 1px solid var(--border); border-radius: 12px; overflow: hidden; background: var(--panel); cursor: zoom-in; transition: border-color 140ms ease, transform 140ms ease; }
    .assistant-image-btn:hover { border-color: var(--accent, var(--info)); }
    .assistant-generated-image { display: block; max-width: 100%; max-height: 360px; width: auto; height: auto; object-fit: contain; border-radius: 11px; }
    .assistant-image-caption { font-size: 11.5px; color: var(--muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .assistant-image-caption a { color: inherit; text-decoration: none; }
    .assistant-image-caption a:hover { text-decoration: underline; color: var(--content); }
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
    .external-pill .attribution-name { color: var(--attr-external-accent); }
    .attribution-kind-tag { display: inline-flex; align-items: center; padding: 1px 6px; border-radius: 999px; font-size: 10.5px; font-weight: 600; letter-spacing: 0.01em; }
    .attribution-kind-tag.expert-tag { color: var(--attr-expert-accent); background: color-mix(in srgb, var(--attr-expert-accent) 13%, transparent); }
    .attribution-via-pill { display: inline-flex; align-items: center; padding: 3px 8px; border-radius: 999px; font-size: 11px; font-weight: 600; color: var(--attr-external-accent); background: var(--attr-external-bg); border: 1px solid var(--attr-external-border); box-shadow: inset 0 1px 0 var(--glass-specular-top); }
    .attribution-model { font-size: 11.5px; font-weight: 500; color: var(--muted); }
    .attribution-model-mono { font-family: var(--font-code); font-size: 11px; font-weight: 500; color: var(--muted); padding: 2px 7px; border-radius: 999px; background: var(--composer-pill-bg); border: 1px solid var(--hairline); }
    .message-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; min-height: 24px; }
    .message-role { font-size: 12px; font-weight: 600; color: var(--muted); }
    .nola-role-mark { display: inline-flex; align-items: center; gap: 7px; color: var(--content); font-size: 14px; font-weight: 600; line-height: 1.25; }
    .nola-role-glyph { display: inline-grid; place-items: center; width: 21px; height: 21px; border-radius: 50%; background: color-mix(in srgb, var(--content) 7%, transparent); border: 1px solid color-mix(in srgb, var(--content) 20%, transparent); color: var(--content); font-family: var(--font-display); font-size: 12.5px; font-weight: 600; line-height: 1; flex: none; }
    .message-actions { display: flex; align-items: center; flex-wrap: wrap; gap: 4px; max-width: 100%; min-height: 32px; transition: opacity 240ms cubic-bezier(0.22, 1, 0.36, 1), transform 240ms cubic-bezier(0.22, 1, 0.36, 1); }
    .message-actions.is-hidden { opacity: 0; transform: translateY(4px); pointer-events: none; visibility: hidden; }
    .message-actions time { color: var(--ink-muted); font-size: 11.5px; font-variant-numeric: tabular-nums; margin-right: 7px; opacity: 0.55; transition: opacity 100ms ease-out; }
    .message:hover .message-actions time { opacity: 0.9; }
    .user-actions { justify-content: flex-end; }
    .message.search-highlighted { outline: 2px solid var(--accent, var(--info)); outline-offset: 4px; border-radius: 14px; }
    .msg-action { display: grid; place-items: center; min-width: 32px; min-height: 32px; padding: 0; border: none; background: transparent; color: var(--ink-muted); border-radius: 50%; cursor: pointer; transition: color 120ms ease, opacity 100ms ease; }
    .msg-action svg { width: 15px; height: 15px; }
    .msg-action span { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
    .msg-action.active, .msg-action:hover { color: var(--content); background: transparent; border-color: transparent; }
    .msg-action:active { opacity: 0.65; }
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
    .process-disclosure { padding: 2px 0; font-size: 13px; min-width: 0; }
    .process-trigger {
        width: 100%; border: 0; border-radius: 8px; background: transparent;
        padding: 3px 2px; font: inherit; font-size: 12px; text-align: start;
        cursor: pointer; color: var(--muted); display: flex; align-items: center; gap: 8px; min-height: 28px;
        min-width: 0; contain: layout style;
        transition: color 140ms ease;
    }
    .process-trigger:hover { color: var(--content); }
    .process-status-slot {
        width: 16px; height: 16px; display: inline-grid; place-items: center; flex: none;
    }
    .process-live-dot {
        width: 5.5px; height: 5.5px; border-radius: 50%; flex: none;
        background: var(--accent, var(--info));
        animation: processBreath 2.4s ease-in-out infinite;
    }
    @keyframes processBreath {
        0%, 100% { opacity: 0.65; }
        50% { opacity: 1; }
    }
    .process-done-icon {
        width: 12px; height: 12px; flex: none; color: var(--muted);
    }
    .process-title {
        flex: 0 1 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap;
        font-size: 12px; font-weight: 600; font-variant-numeric: tabular-nums; color: var(--muted);
        line-height: 1.35;
    }
    .process-trigger:hover .process-title:not(.shimmer) { color: var(--content); }
    .process-title.shimmer {
        color: var(--content);
        animation: thinkingPulse 1.8s ease-in-out infinite;
    }
    @keyframes thinkingPulse {
        0%, 100% { opacity: 0.55; }
        50% { opacity: 1; }
    }
    .process-meta {
        flex: none; font-size: 12px; font-weight: 600; font-variant-numeric: tabular-nums;
        color: var(--muted); white-space: nowrap;
    }
    .process-target-chip {
        flex: 0 1 auto; max-width: 240px; min-width: 0;
        overflow: hidden; text-overflow: ellipsis; white-space: nowrap;
        padding: 1.5px 6px; border-radius: 999px; border: none;
        background: color-mix(in srgb, var(--content) 5%, transparent);
        color: var(--muted); font-family: var(--font-code, monospace);
        font-size: 10.5px; font-weight: 500; line-height: 1.35;
    }
    .thinking-active-step {
        flex: 0 1 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap;
        font-size: 12px; font-weight: 400; color: var(--muted); opacity: 0.85;
    }
    .process-trailing {
        margin-left: auto; display: inline-flex; align-items: center; gap: 6px; flex: none;
    }
    .process-tool-count {
        display: inline-flex; align-items: center; gap: 4px;
        padding: 1.5px 6px; border-radius: 999px;
        background: color-mix(in srgb, var(--content) 6%, transparent);
        color: var(--muted); font-size: 11px; font-weight: 550;
        font-variant-numeric: tabular-nums; line-height: 1.3;
    }
    .disclosure-chevron {
        width: 14px; height: 14px; flex: none; fill: none; stroke: currentColor;
        stroke-width: 1.85; stroke-linecap: round; stroke-linejoin: round;
        color: var(--ink-muted); opacity: 0.75; transform-origin: 50% 50%;
        transition: transform 220ms cubic-bezier(0.25, 0.1, 0.25, 1), opacity 160ms ease;
    }
    .process-disclosure.open .disclosure-chevron { transform: rotate(180deg); opacity: 0.95; }
    .reasoning-live-collapse {
        display: grid; grid-template-rows: 0fr; opacity: 0;
        transition: grid-template-rows 220ms cubic-bezier(.22, 1, .36, 1), opacity 180ms ease;
    }
    .reasoning-live-collapse.visible { grid-template-rows: 1fr; opacity: 1; }
    .process-disclosure.open .reasoning-live-collapse { transition: none; }
    .reasoning-live-window {
        margin: 4px 0 6px 4px;
        padding: 2px 0 2px 12px;
        border-left: 2px solid var(--hairline);
        max-height: 78px;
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
        font-size: 12px; line-height: 1.5; color: var(--muted); opacity: 0.9;
    }
    .reasoning-reveal { display: grid; grid-template-rows: 0fr; opacity: 0; transition: grid-template-rows 220ms cubic-bezier(.25, .1, .25, 1), opacity 160ms ease; }
    .process-disclosure.open .reasoning-reveal { grid-template-rows: 1fr; opacity: 1; }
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
        .process-live-dot, .process-title.shimmer { animation: none; }
        .process-title.shimmer { opacity: 1; color: var(--muted); }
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
    .raw-output { margin: 0; padding: 12px 14px; border-radius: 10px; border: 1px solid var(--border); background: var(--surface-subtle); color: var(--content); font-family: var(--font-mono, ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace); font-size: 13px; line-height: 1.55; white-space: pre-wrap; overflow-wrap: anywhere; user-select: text; -webkit-user-select: text; max-height: 60vh; overflow: auto; }
    @media (pointer: coarse) { .reply-references li, .reply-references-toggle { min-height: 44px; } }
</style>
