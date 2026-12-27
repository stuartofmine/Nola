<script module lang="ts">
    const timeFormatters = new Map<string, Intl.DateTimeFormat>();
    function formatMessageTime(ms: number, loc: string): string {
        let fmt = timeFormatters.get(loc);
        if (!fmt) { fmt = new Intl.DateTimeFormat(loc, { hour: '2-digit', minute: '2-digit' }); timeFormatters.set(loc, fmt); }
        return fmt.format(ms);
    }
    type SurfaceComponent = typeof import('../../vendor/a2ui-svelte/render/Surface.svelte').default;
    let cachedSurfaceComponent: SurfaceComponent | null = null, surfaceComponentPromise: Promise<SurfaceComponent> | null = null;
    function loadSurfaceComponent(): Promise<SurfaceComponent> {
        if (cachedSurfaceComponent) return Promise.resolve(cachedSurfaceComponent);
        return (surfaceComponentPromise ??= import('../../vendor/a2ui-svelte/render/Surface.svelte').then(m => (cachedSurfaceComponent = m.default)));
    }
</script>

<script lang="ts">
    import { slide } from 'svelte/transition';
    import { tick } from 'svelte';
    import { formatToolInlinePreview, shouldShowMessageBody, stickReasoningToBottom } from '../../lib/chatHelpers';
    import { classifyToolCallStage, computeExecutionElapsedMs, formatElapsedDuration, normalizeBackendStage, toolCommand } from '../../lib/executionStages';
    import { uiIdentityKey, type UiInteraction, type UiSubmissionOutcome } from '../../lib/generativeUi';
    import { locale, localizedToolName, t } from '../../lib/i18n';
    import { isImeComposingKeyEvent } from '../../lib/ime';
    import { attachmentItemKey } from '../../lib/interactionQueue';
    import { extractMessageSources } from '../../lib/messageSources';
    import { resolveReplyAttribution } from '../../lib/replyAttribution';
    import type { V2Attachment, V2LiveTurnSnapshot, V2Message } from '../../lib/v2Chat';
    import Markdown from '../Markdown.svelte';
    import ChatExpertReplies from './ChatExpertReplies.svelte';
    import ChatMessageToolCalls from './ChatMessageToolCalls.svelte';

    let {
        msg, msgIndex = 0, isLast, streaming, liveTurn = null, sending, copied, activeError = '', confirmingEdit, reasoningOpen, searchHighlighted = false,
        botIdentity = null, interactionLabel = '',
        resolveAccent, oncopy, onquote, onrequestEdit, onconfirmEdit, oncancelEdit, onregenerate, onopenAttachment, ontoggleReasoning, onsurfaceInteraction, onsurfaceRefresh,
    }: {
        msg: V2Message; msgIndex?: number; isLast: boolean; streaming: boolean; liveTurn?: V2LiveTurnSnapshot | null; sending: boolean; copied: boolean; activeError?: string; confirmingEdit: boolean; reasoningOpen: boolean; searchHighlighted?: boolean;
        botIdentity?: { id: string; name: string; avatarColor?: string | null; avatarImage?: string | null } | null;
        interactionLabel?: string;
        resolveAccent: (expertId?: string, expertName?: string, explicitColor?: string) => { accent: string; light: string; dark: string };
        oncopy: (msg: V2Message) => void; onquote?: (msg: V2Message) => void; onrequestEdit: (index: number) => void; onconfirmEdit: (msg: V2Message, text: string) => void; oncancelEdit: () => void; onregenerate: (index: number) => void; onopenAttachment: (att: V2Attachment) => void; ontoggleReasoning: (msgId: string, open: boolean, trigger: HTMLElement) => void;
        onsurfaceInteraction: (input: UiInteraction, requestId: string, submittedAtMs: number) => Promise<UiSubmissionOutcome>; onsurfaceRefresh: () => Promise<void>;
    } = $props();

    const botColorHex: Record<string, string> = {
        blue: '#2563eb', indigo: '#4f46e5', teal: '#0d9488', emerald: '#059669',
        amber: '#d97706', rose: '#e11d48', violet: '#7c3aed', slate: '#475569',
    };
    const resolvedBotColor = $derived(botIdentity ? (botColorHex[(botIdentity.avatarColor ?? 'teal').toLowerCase()] ?? '#0d9488') : '');
    const resolvedBotInitial = $derived(botIdentity ? ((botIdentity.name.trim()[0] ?? 'B').toUpperCase()) : '');
    const attribution = $derived(msg.role === 'assistant' ? resolveReplyAttribution(msg) : null);
    const isAttributed = $derived(Boolean(attribution && (attribution.kind === 'expert' || attribution.kind === 'expert_via_external')));
    const msgExpertPalette = $derived(isAttributed && attribution ? resolveAccent(attribution.expert_id ?? msg.expertId, attribution.expert_name ?? msg.expertName ?? undefined, msg.expertColor) : null);
    const messageAriaLabel = $derived(msg.role === 'user' ? t($locale, 'chatInspector.you') : isAttributed ? `@${attribution?.expert_name ?? msg.expertName ?? 'Expert'}` : attribution?.kind === 'external_agent' ? attribution.backend_name ?? t($locale, 'chatInspector.attributionExternalAgent') : (botIdentity?.name || 'Nola'));
    const isStreamingMessage = $derived(streaming && isLast && msg.role === 'assistant');

    let SurfaceComponentRef = $state<SurfaceComponent | null>(cachedSurfaceComponent);
    $effect(() => { if (msg.uiSurfaces?.length && !SurfaceComponentRef) void loadSurfaceComponent().then(c => (SurfaceComponentRef = c)); });
    const hasBody = $derived(Boolean(msg.content?.trim()));
    const showBody = $derived(hasBody && shouldShowMessageBody(msg));
    const hasReasoning = $derived(Boolean(msg.reasoning?.trim()));
    // Standalone v2 runs preserve context notices in the ordered journal.
    // Keep those rows readable without changing the command count or duration.
    const records = $derived(msg.toolCalls ?? []);
    const toolCalls = $derived(records.filter(call => call.name !== 'context.compacted'));
    const hasProcess = $derived(hasReasoning || records.length > 0);
    const running = $derived(toolCalls.filter(tc => tc.status === 'running'));
    const completed = $derived(toolCalls.filter(tc => tc.status === 'completed'));
    const hasFailedStep = $derived(toolCalls.some(tc => tc.status === 'failed'));
    const cancelledCount = $derived(toolCalls.filter(tc => tc.status === 'cancelled').length);
    const stoppedAfterWork = $derived(msg.outcome?.status === 'cancelled' && completed.length > 0);
    const unknownStatus = $derived(toolCalls.some(tc => tc.status === 'unknown'));
    const cancelled = $derived(msg.outcome?.status === 'cancelled');
    const isProcessLive = $derived(isStreamingMessage && !cancelled && (!!interactionLabel || running.length > 0 || !hasBody));
    const anchor = $derived(running.at(-1));
    // Keep one row in place. Only the transient caption waits for a sustained call.
    const captionTarget = $derived(isProcessLive ? anchor?.callId : undefined);
    let captionId = $state('');
    $effect(() => {
        const id = captionTarget;
        if (!id) { captionId = ''; return; }
        if (interactionLabel) { captionId = id; return; }
        const timer = setTimeout(() => { captionId = id; }, 180);
        return () => clearTimeout(timer);
    });
    const compaction = $derived(isStreamingMessage ? msg.compaction : undefined);
    let compacted = $state<V2Message['compaction']>();
    $effect(() => {
        compacted = compaction;
        if (!compaction) return;
        const timer = setTimeout(() => { compacted = undefined; }, 3200);
        return () => clearTimeout(timer);
    });
    const currentCall = $derived(isProcessLive && (interactionLabel || captionId === anchor?.callId) ? anchor : undefined);
    const singleCall = $derived(toolCalls.length === 1 ? toolCalls[0] : undefined);
    const allCommands = $derived(completed.length > 0 && completed.every(tc => !!toolCommand(tc) || classifyToolCallStage(tc) === 'command'));
    // While the model is composing the next sentence, the command already
    // has an outcome. Keep that receipt visible until a new sustained step
    // actually starts. The dot still reflects the live reply as a whole.
    const showResult = $derived(!isProcessLive || (
        !interactionLabel && !currentCall && !compacted
        && (completed.length > 0 || (!anchor && toolCalls.length > 0))
    ));
    const activityTitle = $derived.by(() => {
        if (interactionLabel) return interactionLabel;
        if (cancelled && !stoppedAfterWork) return t($locale, 'chatPage.toolCancelled');
        if (showResult) {
            if (!toolCalls.length) return t($locale, records.length ? 'chatPage.execStageDone_compacting' : 'chatPage.thinking');
            // Recovery is normal. Keep individual outcomes in the expanded
            // history without calling a mixed group an all-successful run.
            if (hasFailedStep) return singleCall ? localizedToolName($locale, singleCall.name) : t($locale, 'chatPage.execProcess');
            if (allCommands) return t($locale, completed.length === 1 ? 'chatPage.commandDone' : 'chatPage.commandsDone', { count: completed.length });
            if (completed.length > 1) return t($locale, 'chatPage.stepsDone', { count: completed.length });
            if (completed.length === 1) {
                const call = completed[0];
                if (classifyToolCallStage(call) === 'compacting') return t($locale, 'chatPage.execStageDone_compacting');
                return localizedToolName($locale, call.name) + ' · ' + t($locale, 'chatPage.toolCompleted');
            }
            return singleCall ? localizedToolName($locale, singleCall.name) : t($locale, 'chatPage.execProcess');
        }
        if (currentCall) {
            const stage = classifyToolCallStage(currentCall);
            if (stage === 'working') return localizedToolName($locale, currentCall.name) + ' · ' + t($locale, 'chatPage.toolRunning');
            return t($locale, `chatPage.execStageLive_${stage}`);
        }
        if (compacted && !anchor) return t($locale, 'chatPage.execStageDone_compacting');
        const stage = !toolCalls.length && normalizeBackendStage(liveTurn?.stage ?? msg.stage);
        if (stage) return t($locale, `chatPage.execStageLive_${stage}`);
        return t($locale, toolCalls.length ? 'chatPage.working' : 'chatPage.thinkingLive');
    });
    const activityDetail = $derived.by(() => {
        if (currentCall) return formatToolInlinePreview(currentCall);
        if (compacted && isProcessLive && !anchor && !interactionLabel) {
            const { summary, before, after } = compacted;
            if (summary) return summary;
            if (before !== undefined && after !== undefined) {
                return t($locale, 'chatPage.compactionTokens', {
                    before: before.toLocaleString($locale), after: after.toLocaleString($locale),
                });
            }
        }
        if (!showResult || cancelled) return '';
        if (singleCall) return formatToolInlinePreview(singleCall);
        if (completed.length < 2 || allCommands) return '';
        const names = new Set(completed.map(tc => localizedToolName($locale, tc.name)));
        return names.size <= 2 ? [...names].join(' · ') : '';
    });
    const elapsed = $derived.by(() => {
        if (!showResult || anchor || !toolCalls.length) return '';
        return formatElapsedDuration(computeExecutionElapsedMs(toolCalls), $locale);
    });

    const messageSources = $derived(!isStreamingMessage && msg.role === 'assistant' && msg.content ? extractMessageSources(msg.content) : []);
    const isAssistantImg = (att: V2Attachment) => att.mimeType?.toLowerCase().startsWith('image/') && Boolean(att.url || att.dataUrl);
    const assistantImageAttachments = $derived(msg.role === 'assistant' && msg.attachments?.length ? msg.attachments.filter(isAssistantImg) : []);
    const chipAttachments = $derived(msg.role === 'assistant' ? (msg.attachments ?? []).filter(a => !isAssistantImg(a)) : (msg.attachments ?? []));
    let sourcesExpanded = $state(false), showRaw = $state(false), editText = $state(''), editTextarea = $state<HTMLTextAreaElement>(), editCompositionEndMs = 0;
    const visibleSources = $derived(sourcesExpanded ? messageSources : messageSources.slice(0, 3));
    $effect(() => {
        if (confirmingEdit) {
            editText = msg.content;
            void tick().then(() => { if (editTextarea) { editTextarea.focus(); const end = editTextarea.value.length; editTextarea.setSelectionRange(end, end); } });
        }
    });
    const actionPaths = {
        copy: 'M9 9h12v12H9zM15 5V3H3v12h2', check: 'M4 12l5 5L20 6', quote: 'M3 6h7v6q0 5-6 7l3-6H3zM14 6h7v6q0 5-6 7l3-6h-4z',
        edit: 'M4 16 17 3l4 4L8 20l-5 1zM14 6l4 4', raw: 'M7 7l-5 5 5 5M17 7l5 5-5 5M14 4l-4 16',
        rendered: 'M2 12Q12-3 22 12Q12 27 2 12ZM15 12a3 3 0 1 1-6 0 3 3 0 1 1 6 0', regenerate: 'M20 10a8 8 0 1 0 0 5M20 4v6h-6',
    };
</script>

{#snippet nolaRoleMark()}{#if botIdentity}<span class="nola-role-mark"><span class="nola-role-glyph bot-role-glyph" style:background={resolvedBotColor} aria-hidden="true">{#if botIdentity.avatarImage}<img class="bot-role-avatar-img" src={botIdentity.avatarImage} alt="" />{:else}{resolvedBotInitial}{/if}</span><span class="nola-role-name">{botIdentity.name}</span></span>{:else}<span class="nola-role-mark"><span class="nola-role-glyph" aria-hidden="true">n</span><span class="nola-role-name">Nola</span></span>{/if}{/snippet}
{#snippet expertPill()}
    <span class="attribution-glass-pill expert-pill">
        <svg class="attribution-icon" viewBox="0 0 16 16" fill="none" aria-hidden="true"><path d="M8 1.75 9.65 5.85 14 7.5 9.65 9.15 8 13.25 6.35 9.15 2 7.5 6.35 5.85 8 1.75Z" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round" /></svg>
        <strong class="attribution-name">{attribution?.expert_name ?? msg.expertName ?? t($locale, 'chatInspector.attributionExpert')}</strong>
        <span class="attribution-kind-tag expert-tag">{t($locale, 'chatInspector.attributionExpert')}</span>
    </span>
{/snippet}
{#snippet actionLabel(icon: keyof typeof actionPaths, label: string)}
    <svg aria-hidden="true" width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><title>{label}</title><path d={actionPaths[icon]} /></svg>
    <span>{label}</span>
{/snippet}

<article
    class="message"
    class:settled={!isLast && !isStreamingMessage && !confirmingEdit && !searchHighlighted && !(msg.uiSurfaces && msg.uiSurfaces.length > 0)}
    class:user={msg.role === 'user'} class:editing={confirmingEdit} class:assistant={msg.role === 'assistant'}
    class:attributed={isAttributed} class:attributed-expert={attribution?.kind === 'expert'} class:attributed-external={attribution?.kind === 'external_agent'} class:attributed-hybrid={attribution?.kind === 'expert_via_external'}
    class:search-highlighted={searchHighlighted}
    style:--expert-accent={msgExpertPalette?.accent} style:--expert-light={msgExpertPalette?.light} style:--expert-dark={msgExpertPalette?.dark}
    data-role={msg.role} data-attribution={attribution?.kind ?? 'none'} data-message-id={msg.id} aria-label={messageAriaLabel}
>
    {#if msg.role === 'user'}
        <span class="sr-only">{t($locale, 'chatInspector.you')}</span>
    {:else}
        <div class="message-head"><div class="message-role">
            {#if attribution?.kind === 'expert'}
                <div class="attribution-header attribution-expert">{@render expertPill()}{#if attribution.model_id}<span class="attribution-model">{attribution.model_id}</span>{/if}</div>
            {:else if attribution?.kind === 'external_agent'}
                <div class="attribution-header attribution-external">{@render nolaRoleMark()}<span class="attribution-glass-pill external-pill"><span aria-hidden="true">●</span><strong class="attribution-name">{attribution.backend_name ?? attribution.backend_id ?? t($locale, 'chatInspector.attributionExternalAgent')}</strong></span>{#if attribution.model_id}<code class="attribution-model-mono">{attribution.model_id}</code>{/if}</div>
            {:else if attribution?.kind === 'expert_via_external'}
                <div class="attribution-header attribution-hybrid">{@render expertPill()}{#if attribution.backend_name || attribution.backend_id}<span class="attribution-via-pill">{t($locale, 'chatInspector.attributionViaBackend', { backend: attribution.backend_name ?? attribution.backend_id ?? '' })}</span>{/if}{#if attribution.model_id}<code class="attribution-model-mono">{attribution.model_id}</code>{/if}</div>
            {:else}{@render nolaRoleMark()}{/if}
        </div></div>
    {/if}

    {#if confirmingEdit && msg.role === 'user'}
        <div class="inline-confirm" role="alertdialog" aria-label={t($locale, 'chatInspector.editTruncateConfirm')}>
            <label>{t($locale, 'chatInspector.editTruncateConfirm')}
                <textarea class="inline-edit-textarea" bind:this={editTextarea} bind:value={editText} rows="4" disabled={sending} oncompositionend={() => (editCompositionEndMs = Date.now())} onkeydown={e => { if (e.key === 'Escape') { e.preventDefault(); oncancelEdit(); } else if ((e.metaKey || e.ctrlKey) && e.key === 'Enter' && !isImeComposingKeyEvent(e, editCompositionEndMs) && !sending && (editText.trim() || msg.attachments?.length)) { e.preventDefault(); onconfirmEdit(msg, editText); } }}></textarea>
            </label>
            <div class="inline-confirm-actions">
                <button type="button" class="primary compact-action" disabled={sending || (!editText.trim() && !msg.attachments?.length)} onclick={() => onconfirmEdit(msg, editText)}>{t($locale, 'shell.confirm')}</button>
                <button type="button" class="compact-action" onclick={oncancelEdit}>{t($locale, 'shell.cancel')}</button>
            </div>
        </div>
    {/if}

    {#if msg.expertMentions?.length}<div class="attachment-chips" aria-label={t($locale, 'rooms.experts')}>{#each msg.expertMentions as exp (exp.id)}<span class="attachment-chip expert-chip">@{exp.name}</span>{/each}</div>{/if}
    {#if chipAttachments.length}
        <div class="attachment-chips">
            {#each chipAttachments as att, attIdx (attachmentItemKey(msg.id, attIdx, att.id || att.name))}
                {@const hasImageThumb = (att.mimeType.toLowerCase().startsWith('image/') && Boolean(att.url || att.dataUrl)) || Boolean(att.dataUrl?.startsWith('data:image/'))}
                <button type="button" class="attachment-chip attachment-chip-btn" class:has-thumb={hasImageThumb} title={att.name} onclick={() => onopenAttachment(att)}>{#if hasImageThumb}<img class="attachment-thumb message-thumb" src={att.dataUrl || att.url} alt={att.name} />{/if}<span>{att.name}</span></button>
            {/each}
        </div>
    {/if}

    {#if hasProcess || isProcessLive}
        <div class="process-disclosure" class:open={reasoningOpen} data-live={isProcessLive} data-status={cancelled ? 'cancelled' : undefined}>
            <button type="button" class="process-trigger" class:waiting={!!interactionLabel} class:live={isProcessLive}
                disabled={!hasProcess} aria-expanded={hasProcess ? reasoningOpen : undefined}
                onclick={event => ontoggleReasoning(msg.id, !reasoningOpen, event.currentTarget)}>
                <span class="process-marker" aria-hidden="true">
                    {#if isProcessLive}
                        <span class="process-live-dot"></span>
                    {:else}
                        <svg width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.55" stroke-linecap="round" stroke-linejoin="round">
                            {#if cancelled || cancelledCount}
                                <circle cx="8" cy="8" r="6.2"/><rect x="5.7" y="5.7" width="4.6" height="4.6" rx="1" fill="currentColor" stroke="none"/>
                            {:else if hasFailedStep || unknownStatus || !completed.length}
                                <path d="M3 4h10M3 8h10M3 12h6"/>
                            {:else}
                                <path d="m2.8 8.3 3.3 3.2 7.1-7.1"/>
                            {/if}
                        </svg>
                    {/if}
                </span>
                <span class="process-title" aria-live={isStreamingMessage ? 'polite' : undefined}>{activityTitle}</span>
                {#if !reasoningOpen && activityDetail}<span class="process-target" class:command={!!toolCommand(currentCall ?? singleCall)}>{activityDetail}</span>{/if}
                {#if isProcessLive && running.length > 1}
                    <span class="process-meta">{t($locale, 'chatPage.toolsParallel', { count: running.length })}</span>
                {:else if stoppedAfterWork}
                    <span class="process-meta">· {cancelledCount ? t($locale, 'chatPage.toolsCancelledCount', { count: cancelledCount }) : t($locale, 'chatPage.generationStopped')}</span>
                {:else if unknownStatus && showResult && !cancelled && !cancelledCount}
                    <span class="process-meta">{t($locale, 'chatPage.toolUnreported')}</span>
                {:else if elapsed && !cancelledCount}
                    <span class="process-meta">· {elapsed}</span>
                {/if}
                {#if cancelledCount && !cancelled}
                    <span class="process-meta">{t($locale, 'chatPage.toolCancelled')}</span>
                {/if}
                {#if hasReasoning && !toolCalls.length}<svg class="nola-chevron disclosure-chevron" width="14" height="14" viewBox="0 0 16 16" aria-hidden="true"><path d="M4 6l4 4 4-4" /></svg>{/if}
            </button>
            {#if reasoningOpen}
                <div class="process-history" transition:slide={{ duration: 160 }}>
                    <div class="process-content">
                        <ChatMessageToolCalls toolCalls={records} {singleCall} onreveal={trigger => ontoggleReasoning(msg.id, true, trigger)} />
                        {#if hasReasoning}<div class="reasoning-prose" use:stickReasoningToBottom={isStreamingMessage ? (msg.reasoning ?? '') : ''}><Markdown prose source={msg.reasoning ?? ''} streaming={isStreamingMessage} /></div>{/if}
                    </div>
                </div>
            {/if}
        </div>
    {/if}

    {#if msg.uiSurfaces?.length && SurfaceComponentRef}<div class="ui-surfaces">{#each msg.uiSurfaces as snap (uiIdentityKey(snap.identity))}<SurfaceComponentRef snapshot={snap} streaming={isStreamingMessage} oninteraction={onsurfaceInteraction} onrefresh={onsurfaceRefresh} />{/each}</div>{/if}
    {#if msg.expertReplies?.length}<ChatExpertReplies replies={msg.expertReplies} {resolveAccent} />{/if}
    {#if showBody && !(confirmingEdit && msg.role === 'user')}
        <div class="message-body">
            {#if msg.role === 'assistant'}{#if msg.content}{#if showRaw && !isStreamingMessage}<pre class="raw-output"><code>{msg.content}</code></pre>{:else}<Markdown prose source={msg.content} streaming={streaming && isLast} />{/if}{/if}
            {:else}<p class="user-text">{msg.content}</p>{/if}
        </div>
    {/if}
    {#if assistantImageAttachments.length > 0}
        <div class="assistant-image-gallery">
            {#each assistantImageAttachments as att, imgIdx (attachmentItemKey(msg.id, imgIdx, att.id || att.url || att.name))}
                <figure class="assistant-image-card">
                    <button type="button" class="assistant-image-btn" title={att.name} onclick={() => onopenAttachment(att)}><img class="assistant-generated-image" src={att.url || att.dataUrl || ''} alt={att.name} loading="lazy" /></button>
                    {#if att.url}<figcaption class="assistant-image-caption"><a href={att.url} target="_blank" rel="noopener noreferrer" title={att.name}>{att.name}</a></figcaption>{/if}
                </figure>
            {/each}
        </div>
    {/if}
    {#if messageSources.length > 0 && !isStreamingMessage}
        <section class="reply-references" aria-label={t($locale, 'chatPage.sourcesTitle')}>
            <p class="reply-references-heading">{t($locale, 'chatPage.sourcesTitle')} <span>{messageSources.length}</span></p>
            <ol>{#each visibleSources as src, idx (src.url)}<li><span>[{idx + 1}]</span><a href={src.url} title={src.url} target="_blank" rel="noopener noreferrer">{src.title}{#if src.title !== src.host && !src.title.startsWith(src.host + ' · ')} · <bdi>{src.host}</bdi>{/if}</a></li>{/each}</ol>
            {#if messageSources.length > 3}<button type="button" class="reply-references-toggle" aria-expanded={sourcesExpanded} onclick={() => (sourcesExpanded = !sourcesExpanded)}>{sourcesExpanded ? t($locale, 'chatPage.fewerSources') : t($locale, 'chatPage.allSources')}</button>{/if}
        </section>
    {/if}
    {#if msg.outcome && !(cancelled && hasProcess && !msg.outcome.error)}
        <p class="turn-outcome" data-status={msg.outcome.status}>{msg.outcome.status === 'incomplete' && msg.outcome.stopReason === 'max_steps' ? t($locale, 'chatPage.stepLimit') : msg.outcome.status === 'incomplete' && msg.outcome.stopReason === 'no_progress' ? t($locale, 'chatPage.noProgress') : t($locale, `activity.status.${msg.outcome.status}`)}{#if msg.outcome.error && msg.outcome.error.trim() !== activeError.trim()}<span>{msg.outcome.error}</span>{/if}</p>
    {/if}
    <div class="message-footer-slot" class:user-footer={msg.role === 'user'} hidden={!!interactionLabel}>

        <div class="message-actions" class:user-actions={msg.role === 'user'} class:assistant-actions={msg.role !== 'user'} class:is-hidden={msg.role !== 'user' && isStreamingMessage} aria-hidden={msg.role !== 'user' && isStreamingMessage ? 'true' : undefined} inert={msg.role !== 'user' && isStreamingMessage}>
            {#if msg.createdAtMs && Number.isFinite(msg.createdAtMs)}<time>{formatMessageTime(msg.createdAtMs, $locale)}</time>{/if}
            {#if showBody}
                <button type="button" class="msg-action" data-action="copy" onclick={() => oncopy(msg)}>{@render actionLabel(copied ? 'check' : 'copy', copied ? t($locale, 'chatInspector.copied') : t($locale, 'chatInspector.copy'))}</button>
                {#if onquote}<button type="button" class="msg-action" data-action="quote" disabled={msg.role !== 'user' && isStreamingMessage} onclick={() => onquote(msg)}>{@render actionLabel('quote', t($locale, 'chatPage.quote'))}</button>{/if}
            {/if}
            {#if msg.role === 'user'}
                {#if !streaming}<button type="button" class="msg-action" disabled={sending} onclick={() => onrequestEdit(msgIndex)}>{@render actionLabel('edit', t($locale, 'chatInspector.edit'))}</button>{/if}
            {:else}
                {#if hasBody}<button type="button" class="msg-action" class:active={showRaw} aria-pressed={showRaw} disabled={isStreamingMessage} onclick={() => (showRaw = !showRaw)}>{@render actionLabel(showRaw ? 'rendered' : 'raw', showRaw ? t($locale, 'chatInspector.renderedView') : t($locale, 'chatInspector.rawOutput'))}</button>{/if}
                <button type="button" class="msg-action" disabled={sending || isStreamingMessage} onclick={() => onregenerate(msgIndex)}>{@render actionLabel('regenerate', t($locale, 'chatInspector.regenerate'))}</button>
            {/if}
        </div>
    </div>
</article>

<style>
    .message-footer-slot[hidden] { display: none; }
    .message-footer-slot { display: grid; align-items: center; min-height: 32px; } .message-footer-slot > * { grid-area: 1 / 1; } .message-footer-slot.user-footer { justify-items: end; }

    .message { position: relative; display: flex; flex-direction: column; gap: 10px; min-width: 0; }
    .message.settled { contain: layout style paint; content-visibility: auto; contain-intrinsic-size: auto 280px; }
    .message.user.settled { contain-intrinsic-size: auto 72px; }
    .reply-references { animation: statusLabelEnter 180ms cubic-bezier(0.22, 1, 0.36, 1) both; }
    .message.user { align-self: flex-end; max-width: min(76%, 760px); width: fit-content; align-items: flex-end; gap: 4px; }
    .message.user .message-body { max-width: 100%; min-width: 0; padding: 12px 16px; border-radius: 20px 20px 6px 20px; border: 1px solid var(--user-bubble-border); background: var(--user-bubble); color: var(--user-bubble-ink); box-shadow: var(--user-bubble-shadow); }
    :global(:root[data-reading-font='serif']) .message.user .message-body { font-family: var(--font-reading); }
    :global(:root[data-reading-font='mono']) .message.user .message-body { font-family: var(--font-code, ui-monospace, SFMono-Regular, Menlo, monospace); font-size: 0.94em; }
    .message.user.editing { align-items: stretch; width: min(84%, 640px); } .message.user .attachment-chip { color: var(--content); }
    .assistant-image-gallery { display: flex; flex-wrap: wrap; gap: 12px; margin-top: 4px; } .assistant-image-card { margin: 0; display: flex; flex-direction: column; gap: 6px; max-width: min(100%, 480px); }
    .assistant-image-btn { display: block; padding: 0; border: 1px solid var(--border); border-radius: 12px; overflow: hidden; background: var(--panel); cursor: zoom-in; transition: border-color 140ms ease, transform 140ms ease; }
    .assistant-image-btn:hover { border-color: var(--accent, var(--info)); }
    .assistant-generated-image { display: block; max-width: 100%; max-height: 360px; width: auto; height: auto; object-fit: contain; border-radius: 11px; }
    .assistant-image-caption { font-size: 11.5px; color: var(--muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; } .assistant-image-caption a { color: inherit; text-decoration: none; } .assistant-image-caption a:hover { text-decoration: underline; color: var(--content); }
    .message.assistant { width: 100%; padding: 6px 2px; border: none; border-radius: 0; background: transparent; }
    .message.assistant.attributed { position: relative; padding: 8px 4px 8px 16px; }
    .message.assistant.attributed::before { content: ''; position: absolute; left: 2px; top: 8px; bottom: 8px; width: 2.5px; border-radius: 999px; background: var(--attr-expert-accent); }
    .message.assistant.attributed-hybrid::before { background: linear-gradient(180deg, var(--attr-expert-accent) 0%, var(--attr-external-accent) 100%); }
    .attribution-header { display: inline-flex; align-items: center; flex-wrap: wrap; gap: 6px; min-width: 0; }
    .attribution-glass-pill { display: inline-flex; align-items: center; gap: 6px; padding: 3px 9px 3px 7px; border-radius: 999px; font-size: 12px; line-height: 1.25; box-shadow: inset 0 1px 0 var(--glass-specular-top); }
    .attribution-glass-pill.expert-pill { color: var(--attr-expert-accent); background: var(--attr-expert-bg); border: 1px solid var(--attr-expert-border); }
    .attribution-glass-pill.external-pill { color: var(--attr-external-accent); background: var(--attr-external-bg); border: 1px solid var(--attr-external-border); }
    .attribution-icon { width: 13px; height: 13px; flex: none; } .attribution-name { color: var(--content); font-weight: 650; font-size: 12.5px; letter-spacing: -0.01em; } .external-pill .attribution-name { color: var(--attr-external-accent); }
    .attribution-kind-tag { display: inline-flex; align-items: center; padding: 1px 6px; border-radius: 999px; font-size: 10.5px; font-weight: 600; letter-spacing: 0.04em; }
    .attribution-kind-tag.expert-tag { color: var(--attr-expert-accent); background: color-mix(in srgb, var(--attr-expert-accent) 13%, transparent); }
    .attribution-via-pill { display: inline-flex; align-items: center; padding: 3px 8px; border-radius: 999px; font-size: 11px; font-weight: 600; color: var(--attr-external-accent); background: var(--attr-external-bg); border: 1px solid var(--attr-external-border); box-shadow: inset 0 1px 0 var(--glass-specular-top); }
    .attribution-model { font-size: 11.5px; font-weight: 500; color: var(--muted); }
    .attribution-model-mono { font-family: var(--font-code); font-size: 11px; font-weight: 500; color: var(--muted); padding: 2px 7px; border-radius: 999px; background: var(--composer-pill-bg); border: 1px solid var(--hairline); }
    .message-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; min-height: 24px; } .message-role { font-size: 12px; font-weight: 600; color: var(--muted); }
    .nola-role-mark { display: inline-flex; align-items: center; gap: 7px; color: var(--content); font-size: 14px; font-weight: 600; line-height: 1.25; }
    .nola-role-glyph { display: inline-grid; place-items: center; width: 21px; height: 21px; border-radius: 50%; background: color-mix(in srgb, var(--content) 7%, transparent); border: 1px solid color-mix(in srgb, var(--content) 20%, transparent); color: var(--content); font-family: var(--font-display); font-size: 12.5px; font-weight: 600; line-height: 1; flex: none; }
    .nola-role-glyph.bot-role-glyph { color: #ffffff; border-color: color-mix(in srgb, #ffffff 28%, transparent); font-weight: 700; font-size: 11.5px; overflow: hidden; }
    .bot-role-avatar-img { width: 100%; height: 100%; object-fit: cover; display: block; }
    .message-actions { display: flex; align-items: center; flex-wrap: wrap; gap: 4px; max-width: 100%; min-height: 32px; transition: opacity 180ms ease-out; }
    .message-actions.is-hidden { opacity: 0; pointer-events: none; visibility: hidden; }
    .message-actions time { color: var(--ink-muted); font-size: 12px; font-variant-numeric: tabular-nums; margin-right: 7px; }
    .user-actions { justify-content: flex-end; }
    .message.search-highlighted { outline: 2px solid var(--accent, var(--info)); outline-offset: 4px; border-radius: 14px; }
    .msg-action { display: grid; place-items: center; min-width: 32px; min-height: 32px; padding: 0; border: none; background: transparent; color: var(--ink-muted); border-radius: 50%; cursor: pointer; transition: background-color 120ms ease, color 120ms ease, opacity 100ms ease; }
    .msg-action svg { width: 15px; height: 15px; } .msg-action span { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
    .msg-action.active, .msg-action:hover { color: var(--content); background: var(--row-hover); border-color: transparent; } .msg-action:active { opacity: 0.65; }
    .inline-confirm { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 10px; padding: 10px 14px; border-radius: 14px; border: 1px solid color-mix(in srgb, var(--warning) 36%, var(--dialog-border)); background: var(--dialog-bg, var(--surface)); color: var(--content); font-size: 12.5px; box-shadow: var(--shadow-float); }
    .inline-confirm label { flex: 1 1 100%; width: 100%; display: grid; gap: 6px; } .inline-edit-textarea { width: 100%; min-height: 92px; resize: vertical; }
    .inline-confirm-actions { display: flex; align-items: center; gap: 6px; } .compact-action { min-height: 28px; min-width: 0; padding: 3px 10px; font-size: 12px; border-radius: 6px; }
    .attachment-chips { display: flex; flex-wrap: wrap; gap: 6px; }
    .attachment-chip { display: inline-flex; align-items: center; gap: 6px; padding: 3px 8px; border: 1px solid var(--border); border-radius: 999px; background: var(--panel); font-size: 12px; }
    .attachment-chip.has-thumb { border-radius: 10px; padding: 4px 8px 4px 4px; } .attachment-chip-btn { color: var(--content); cursor: pointer; min-width: 0; min-height: 0; } .attachment-chip-btn:hover { border-color: var(--info); }
    .attachment-thumb { width: 28px; height: 28px; object-fit: cover; border-radius: 6px; border: 1px solid var(--border); flex-shrink: 0; } .attachment-thumb.message-thumb { width: 48px; height: 48px; }
    .expert-chip { border-color: var(--info); color: var(--content); }
    .process-disclosure { min-width: 0; }
    .process-trigger {
        display: flex; align-items: center; gap: 8px; width: 100%; min-width: 0; min-height: 34px;
        padding: 4px 0; background: transparent; box-shadow: none; border: 0; border-radius: 7px;
        color: var(--content); text-align: start; font-size: 14px; line-height: 1.4; font-weight: 500;
    }
    .process-trigger:disabled { opacity: 1; cursor: default; }
    .process-trigger:hover:not(:disabled) { background: var(--row-hover); }
    .process-title, .process-target { min-width: 0; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
    .process-title { flex: 0 1 auto; }
    .process-target { flex: 0 1 auto; max-width: 52%; font-size: 13px; font-weight: 400; }
    .process-target.command { font-family: var(--font-code, monospace); }
    .process-marker { display: inline-grid; place-items: center; flex: 0 0 15px; height: 15px; color: var(--muted); }
    .process-live-dot { width: 7px; height: 7px; border-radius: 50%; background: var(--content); }
    .waiting .process-live-dot { background: var(--warning); }
    .process-meta { flex: none; white-space: nowrap; font-size: 13px; font-variant-numeric: tabular-nums; }
    .disclosure-chevron { color: var(--muted); flex: none; }
    .open .disclosure-chevron { transform: rotate(180deg); }
    .process-history { min-width: 0; }
    /* Keep command text and the copy button anchored while the parent slides. */
    .process-content { padding-block: 2px 6px; }
    .process-trigger:not(.waiting) .process-live-dot { animation: processBreath 1.8s ease-in-out infinite; }
    .disclosure-chevron { transition: transform 180ms ease; }
    .process-marker svg { animation: historyAppear 150ms ease-out; }
    @keyframes processBreath { 0%, 100% { opacity: .48; } 50% { opacity: 1; } }
    @keyframes historyAppear { from { opacity: .4; } to { opacity: 1; } }
    @media (pointer: coarse), (max-width: 760px) {
        .process-trigger { min-height: 44px; font-size: 14px; gap: 6px; }
        .process-target { max-width: 44%; }
    }
    .reasoning-prose { --text-prose: 0.8125rem; --prose-leading: 1.58; --prose-weight: 400; margin: 6px 0 8px 4px; padding: 2px 6px 2px 12px; border-left: 2px solid var(--hairline); max-height: 320px; overflow-y: auto; overscroll-behavior: contain; font-size: 0.8125rem; line-height: 1.58; color: var(--content); }
    .reasoning-prose :global(p) { margin: 0 0 0.55em; } .reasoning-prose :global(p:last-child) { margin-bottom: 0; }
    .reasoning-prose :global(strong) { color: color-mix(in srgb, var(--content) 82%, var(--muted)); font-weight: 600; }
    .ui-surfaces { display: flex; flex-direction: column; gap: 8px; } .user-text { margin: 0; white-space: pre-wrap; overflow-wrap: anywhere; line-height: 1.55; text-wrap: pretty; }
    .turn-outcome { margin: 0.5rem 0 0; font-size: 0.875rem; color: var(--content); overflow-wrap: anywhere; } .turn-outcome span { display: block; }
    .reply-references { font-size: 12px; color: var(--citation-muted, var(--citation-muted-default)); margin-top: 6px; padding-top: 8px; border-top: 1px solid var(--hairline); }
    .reply-references-heading { margin: 0; font-weight: 500; } .reply-references-heading span { margin-inline-start: 4px; font-variant-numeric: tabular-nums; }
    .reply-references ol { list-style: none; padding: 0; margin: 4px 0 0; } .reply-references li { display: flex; gap: 6px; align-items: baseline; min-height: 26px; padding-block: 3px; }
    .reply-references li > span { flex: none; font-variant-numeric: tabular-nums; } .reply-references a { color: inherit; text-decoration: none; overflow-wrap: anywhere; min-width: 0; }
    .reply-references-toggle { margin-top: 2px; padding: 4px 0; min-height: 28px; min-width: 0; border: 0; background: transparent; color: inherit; font: inherit; cursor: pointer; }
    .reply-references :is(a, .reply-references-toggle):is(:hover, :focus-visible) { color: var(--content); text-decoration: none; }
    .raw-output { margin: 0; padding: 12px 14px; border-radius: 10px; border: 1px solid var(--border); background: var(--surface-subtle); color: var(--content); font-family: var(--font-mono, ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace); font-size: 13px; line-height: 1.55; white-space: pre-wrap; overflow-wrap: anywhere; user-select: text; -webkit-user-select: text; max-height: 60vh; overflow: auto; }
    @media (hover: hover) and (pointer: fine) { .user-actions .msg-action { opacity: 0; transition: opacity 120ms ease; } .message.user:is(:hover, :focus-within) .msg-action { opacity: 1; } }
    @media (pointer: coarse), (max-width: 600px) { .msg-action { min-width: 44px; min-height: 44px; } .msg-action svg { width: 17px; height: 17px; } }
    @media (max-width: 760px) { .user-text { line-height: 1.72; } .reasoning-prose { line-height: 1.68; } }
    @media (pointer: coarse) { .reply-references li, .reply-references-toggle { min-height: 44px; } }

</style>
