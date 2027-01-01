<script module lang="ts">
    import { cubicOut } from 'svelte/easing';
    import { replyMotion } from '../../lib/replyMotion';

    // A slide freezes its initial pixel height. A fractional grid track follows
    // newly wrapped lines during the transition and reverses from its live size.
    function revealDetails(_node: Element) {
        return {
            duration: replyMotion.handoffMs, easing: cubicOut,
            css: (t: number) => `grid-template-rows: ${t}fr; opacity: ${Math.min(1, t * 2)}`,
        };
    }

    // A short new thought does not pull up what is below the preview.
    function holdHeight(node: HTMLElement) {
        let width = 0, height = 0;
        const observer = new ResizeObserver(() => {
            if (node.offsetWidth !== width) { width = node.offsetWidth; height = 0; node.style.minHeight = ''; }
            if (node.offsetHeight > height) node.style.minHeight = `${height = node.offsetHeight}px`;
        });
        observer.observe(node);
        return { destroy: () => observer.disconnect() };
    }

    function textBoundary(text: string, at: number) {
        return at >= 0 && at <= text.length && !(at > 0 && at < text.length
            && text.charCodeAt(at - 1) >= 0xd800 && text.charCodeAt(at - 1) <= 0xdbff
            && text.charCodeAt(at) >= 0xdc00 && text.charCodeAt(at) <= 0xdfff);
    }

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
    import { fade, slide } from 'svelte/transition';
    import { replyActivity, replyDetailsOpen } from '../../lib/corePresentationPolicy';
    import { onMount, tick, untrack } from 'svelte';
    import { formatToolInlinePreview, shouldShowMessageBody, stickReasoningToBottom } from '../../lib/chatHelpers';
    import { classifyToolCallStage, computeExecutionElapsedMs, formatElapsedDuration, normalizeBackendStage, toolCommand } from '../../lib/executionStages';
    import { uiIdentityKey, type UiInteraction, type UiSnapshot, type UiSubmissionOutcome } from '../../lib/generativeUi';
    import { locale, localizedToolName, replyEnding, t } from '../../lib/i18n';
    import { isImeComposingKeyEvent } from '../../lib/ime';
    import { attachmentItemKey } from '../../lib/interactionQueue';
    import { extractMessageSources } from '../../lib/messageSources';
    import { resolveReplyAttribution } from '../../lib/replyAttribution';
    import { avatarInitial } from '../../lib/avatarInitial';
    import { externalAgentTone } from '../../lib/externalAgents';
    import { identityAccent, identitySolid } from '../../lib/identityColors';
    import type { V2ToolCall, V2Attachment, V2LiveTurnSnapshot, V2Message } from '../../lib/v2Chat';
    import Markdown from '../Markdown.svelte';
    import ChatExpertReplies from './ChatExpertReplies.svelte';
    import ChatMessageToolCalls from './ChatMessageToolCalls.svelte';

    let {
        msg, msgIndex = 0, isLast, streaming, liveTurn = null, sending, copied, activeError = '', confirmingEdit, reasoningChoice, searchHighlighted = false, readOnly = false,
        botIdentity = null, interactionLabel = '',
        expertColor, oncopy, onquote, onrequestEdit, onconfirmEdit, oncancelEdit, onregenerate, onopenAttachment, ontoggleReasoning, onsurfaceInteraction, onsurfaceRefresh,
    }: {
        msg: V2Message; msgIndex?: number; isLast: boolean; streaming: boolean; liveTurn?: V2LiveTurnSnapshot | null; sending: boolean; copied: boolean; activeError?: string; confirmingEdit: boolean; reasoningChoice?: boolean; searchHighlighted?: boolean; readOnly?: boolean;
        botIdentity?: { id: string; name: string; avatarColor?: string | null; avatarImage?: string | null } | null;
        interactionLabel?: string;
        expertColor: (expertId?: string, expertName?: string) => string | undefined;
        oncopy: (msg: V2Message, visibleText: string) => void; onquote?: (msg: V2Message, visibleText: string) => void; onrequestEdit: (index: number) => void; onconfirmEdit: (msg: V2Message, text: string) => void; oncancelEdit: () => void; onregenerate: (index: number) => void; onopenAttachment: (att: V2Attachment) => void; ontoggleReasoning: (msgId: string, open: boolean, trigger: HTMLElement) => void;
        onsurfaceInteraction: (input: UiInteraction, requestId: string, submittedAtMs: number) => Promise<UiSubmissionOutcome>; onsurfaceRefresh: () => Promise<void>;
    } = $props();

    const resolvedBotColor = $derived(botIdentity ? identitySolid(botIdentity.avatarColor) : '');
    const resolvedBotInitial = $derived(botIdentity ? avatarInitial(botIdentity.name) : '');
    const attribution = $derived(msg.role === 'assistant' ? resolveReplyAttribution(msg) : null);
    const isAttributed = $derived(Boolean(attribution && (attribution.kind === 'expert' || attribution.kind === 'expert_via_external')));
    const expertAccent = $derived(isAttributed && attribution ? identityAccent(expertColor(attribution.expert_id ?? msg.expertId, attribution.expert_name ?? msg.expertName ?? undefined)) : undefined);
    const agentTone = $derived(attribution?.backend_id || attribution?.backend_name ? externalAgentTone(attribution.backend_id ?? attribution.backend_name) : undefined);
    const messageAriaLabel = $derived(msg.role === 'user' ? t($locale, 'chatInspector.you') : isAttributed ? `@${attribution?.expert_name ?? msg.expertName ?? 'Expert'}` : attribution?.kind === 'external_agent' ? attribution.backend_name ?? t($locale, 'chatInspector.attributionExternalAgent') : (botIdentity?.name || 'Nola'));
    const isStreamingMessage = $derived(streaming && isLast && msg.role === 'assistant');

    let SurfaceComponentRef = $state<SurfaceComponent | null>(cachedSurfaceComponent);
    $effect(() => { if (msg.uiSurfaces?.length && !SurfaceComponentRef) void loadSurfaceComponent().then(c => (SurfaceComponentRef = c)); });
    const hasBody = $derived(Boolean(msg.content?.trim()));
    const showBody = $derived(hasBody && shouldShowMessageBody(msg));
    // The last words are the answer, also while a tool runs after them. What
    // was said before earlier tools belongs to the process.
    // Incomplete turns keep every visible fragment in the main reply.
    const beforeTools = $derived.by(() => {
        const progress = msg.replyProgress, tools = progress?.text_before_tools_utf16;
        if (msg.role !== 'assistant' || !tools || msg.outcome || !showBody || !textBoundary(msg.content, tools)) return '';
        const end = msg.content.slice(tools).trim() ? tools : progress.last_text_start_utf16;
        const prefix = textBoundary(msg.content, end) ? msg.content.slice(0, end) : '';
        return prefix.trim() ? prefix : '';
    });
    const answerText = $derived(beforeTools ? msg.content.slice(beforeTools.length).replace(/^[\r\n]+/, '') : msg.content);
    // The answer with each interface where it was written. One without a place comes last.
    type AnswerPart = { key: string; text?: string; shown?: UiSnapshot };
    const answerParts = $derived.by((): AnswerPart[] => {
        const parts: AnswerPart[] = [], before = msg.content.length - answerText.length;
        let said = 0;
        const say = (end: number, index: number) => {
            const text = answerText.slice(said, end);
            if (text.trim()) { parts.push({ key: 't' + index, text }); said = end; }
        };
        msg.uiSurfaces?.forEach((shown, index) => {
            const end = (shown.place?.text_end_utf16 ?? Infinity) - before;
            if (end > said) say(textBoundary(answerText, end) ? end : answerText.length, index);
            parts.push({ key: uiIdentityKey(shown.identity), shown });
        });
        say(answerText.length, msg.uiSurfaces?.length ?? 0);
        return parts;
    });
    let arrived = $state(false);
    onMount(() => { arrived = true; });
    const hasReply = $derived(hasBody || !!msg.expertReplies?.length || !!msg.uiSurfaces?.length || !!msg.attachments?.length);
    // Words that turn out to lead to a step move into the process in one go. Their room closes
    // gently, so what is read around it does not jump. New words grow in it as usual.
    let bodyElement = $state<HTMLElement>(), roomBefore = 0;
    $effect.pre(() => {
        void beforeTools;
        roomBefore = untrack(() => isStreamingMessage && bodyElement ? bodyElement.offsetHeight : 0);
    });
    $effect(() => {
        void beforeTools;
        const body = untrack(() => bodyElement), spare = roomBefore - (roomBefore && body ? body.offsetHeight : 0);
        if (!body || spare < 1 || !roomBefore || matchMedia('(prefers-reduced-motion: reduce)').matches) return;
        body.animate([{ paddingBlockEnd: `${spare}px` }, { paddingBlockEnd: '0px' }], { duration: replyMotion.handoffMs, easing: 'cubic-bezier(.2, .75, .26, 1)' });
    });
    // A resumed or archived turn arrives with visible text already in place.
    // Only a new block enters. Markdown reveals subsequent increments in situ.
    const revealFirstReply = untrack(() => isStreamingMessage && !hasReply);
    const hasReasoning = $derived(Boolean(msg.reasoning?.trim()));
    // Standalone v2 runs preserve context notices in the ordered journal.
    // Keep those rows readable without changing the command count or duration.
    const records = $derived(msg.toolCalls ?? []);
    const toolCalls = $derived(records.filter(call => call.name !== 'context.compacted'));
    const hasProcess = $derived(hasReasoning || records.length > 0 || !!beforeTools);
    const running = $derived(toolCalls.filter(tc => tc.status === 'running'));
    const completed = $derived(toolCalls.filter(tc => tc.status === 'completed'));
    const hasFailedStep = $derived(toolCalls.some(tc => tc.status === 'failed'));
    const cancelledCount = $derived(toolCalls.filter(tc => tc.status === 'cancelled').length);
    const stoppedAfterWork = $derived(msg.outcome?.status === 'cancelled' && completed.length > 0);
    const unknownStatus = $derived(toolCalls.some(tc => tc.status === 'unknown'));
    const cancelled = $derived(msg.outcome?.status === 'cancelled');
    const backendStage = $derived(!running.length && normalizeBackendStage(liveTurn?.stage ?? msg.stage));
    const liveReasoning = $derived.by(() => {
        if (!isStreamingMessage || !hasReasoning || !msg.reasoning || msg.outcome) return '';
        // Older snapshots have no offsets. Never reopen a prior step after a tool.
        const start = msg.replyProgress ? msg.replyProgress.active_reasoning_start_utf16
            : !hasReply && !toolCalls.length ? 0 : null;
        return start !== null && textBoundary(msg.reasoning, start) ? msg.reasoning.slice(start) : '';
    });
    const hasLiveReasoning = $derived(Boolean(liveReasoning.trim()));
    const live = $derived(isStreamingMessage && !msg.outcome);
    // Words from before the last tool are still shown, but nothing is being said.
    const betweenSteps = $derived(toolCalls.length > 0 && !!msg.replyProgress
        && !msg.content.slice(msg.replyProgress.text_before_tools_utf16).trim());
    const activity = $derived(replyActivity({
        live,
        input: !!interactionLabel,
        executing: running.length > 0,
        answer: hasReply && !hasLiveReasoning && !betweenSteps && !(msg.retrying && hasProcess),
        thinking: hasLiveReasoning || !!backendStage || !!msg.retrying,
        history: hasProcess,
    }));
    // Words that lead straight to the next tool do not replace the title either.
    let fromStep = $state(false);
    $effect(() => {
        if (activity !== 'answer') { fromStep = activity === 'thinking' || activity === 'executing'; return; }
        const timer = setTimeout(() => { fromStep = false; }, replyMotion.delayMs);
        return () => clearTimeout(timer);
    });
    const passing = $derived(activity === 'answer' && fromStep);
    const isProcessLive = $derived(passing || activity !== 'settled' && activity !== 'answer');
    const reasoningOpen = $derived(hasProcess && replyDetailsOpen(
        { live, answered: hasReply, reasoning: hasReasoning, calls: toolCalls.length }, reasoningChoice));
    type ProcessStep = { key: string; text?: string; reasoning?: string; calls?: V2ToolCall[]; last?: boolean };
    // Thoughts, words and tools in the order in which they happened. Core notes
    // where each call stood; older replies without it keep one block of each.
    const steps = $derived.by((): ProcessStep[] => {
        const reasoning = msg.reasoning ?? '', ordered: ProcessStep[] = [];
        const placed = records.every((call, i) => call.reasoningEnd !== undefined && call.textEnd !== undefined
            && textBoundary(reasoning, call.reasoningEnd) && textBoundary(beforeTools, Math.min(call.textEnd, beforeTools.length))
            && call.reasoningEnd >= (records[i - 1]?.reasoningEnd ?? 0) && call.textEnd >= (records[i - 1]?.textEnd ?? 0));
        if (!placed) {
            if (reasoning.trim()) ordered.push({ key: 'reasoning', reasoning, last: true });
            if (beforeTools) ordered.push({ key: 'text', text: beforeTools });
            if (records.length) ordered.push({ key: 'calls', calls: records });
            return ordered;
        }
        let thought = 0, said = 0;
        const advance = (index: number, reasoningEnd: number, textEnd: number, last = false) => {
            const nextThought = reasoning.slice(thought, reasoningEnd), nextText = beforeTools.slice(said, textEnd);
            if (nextThought.trim()) ordered.push({ key: 'r' + index, reasoning: nextThought, last });
            if (nextText.trim()) ordered.push({ key: 't' + index, text: nextText });
            thought = reasoningEnd; said = textEnd;
        };
        records.forEach((call, index) => {
            advance(index, call.reasoningEnd!, call.textEnd!);
            const current = ordered.at(-1);
            if (current?.calls) current.calls.push(call);
            else ordered.push({ key: 'c' + index, calls: [call] });
        });
        advance(records.length, reasoning.length, beforeTools.length, true);
        return ordered;
    });
    // The latest thoughts stay in the preview while the tool they led to runs.
    const latestThoughts = $derived(isStreamingMessage && !reasoningChoice ? steps.filter(step => step.reasoning).at(-1) : undefined);
    const anchor = $derived(running.at(-1));
    // Keep one row in place. Only the transient caption waits for a sustained call.
    const captionTarget = $derived(isProcessLive ? anchor?.callId : undefined);
    let captionId = $state('');
    $effect(() => {
        const id = captionTarget;
        if (!id) { captionId = ''; return; }
        if (interactionLabel) { captionId = id; return; }
        const timer = setTimeout(() => { captionId = id; }, replyMotion.delayMs);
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
    // The row that the reader picked in the live preview. The full history opens it.
    let revealedCall = $state<string>();
    const allCommands = $derived(completed.length > 0 && completed.every(tc => !!toolCommand(tc) || classifyToolCallStage(tc) === 'command'));
    const showResult = $derived(!isProcessLive);
    const preparing = $derived(!compacted && activity === 'waiting');
    const showsHeaderActivity = $derived(msg.role === 'assistant' && isStreamingMessage && !msg.outcome && activity !== 'input');
    const activityTitle = $derived.by(() => {
        if (activity === 'input') return interactionLabel;
        if (cancelled && !stoppedAfterWork) return t($locale, 'chatPage.toolCancelled');
        if (showResult) {
            if (!toolCalls.length) return t($locale, records.length ? 'chatPage.execStageDone_compacting' : hasReasoning ? 'chatPage.thinking' : 'chatPage.execProcess');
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
        if (msg.retrying) return msg.retrying;
        if (currentCall) {
            const stage = classifyToolCallStage(currentCall);
            if (stage === 'working') return localizedToolName($locale, currentCall.name) + ' · ' + t($locale, 'chatPage.toolRunning');
            return t($locale, `chatPage.execStageLive_${stage}`);
        }
        if (activity === 'thinking' && hasLiveReasoning) return t($locale, 'chatPage.thinkingLive');
        if (compacted && !anchor) return t($locale, 'chatPage.execStageDone_compacting');
        if (backendStage && backendStage !== 'analyzing') return t($locale, `chatPage.execStageLive_${backendStage}`);
        // A brief call does not replace the title.
        if (activeInk) return t($locale, 'chatPage.thinkingLive');
        return t($locale, hasReply ? 'chatPage.working' : 'chatPage.preparingReply');
    });
    const activeInk = $derived(passing || activity === 'thinking' || activity === 'executing');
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
        if (activeInk) {
            return completed.length && !msg.retrying ? t($locale, 'chatPage.stepsDone', { count: completed.length }) : '';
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

    const messageSources = $derived(!isStreamingMessage && msg.role === 'assistant' && showBody ? extractMessageSources(answerText) : []);
    const isAssistantImg = (att: V2Attachment) => att.mimeType?.toLowerCase().startsWith('image/') && Boolean(att.url || att.dataUrl);
    const isAssistantVid = (att: V2Attachment) => att.mimeType?.toLowerCase().startsWith('video/') && Boolean(att.url || att.dataUrl);
    const assistantImageAttachments = $derived(msg.role === 'assistant' && msg.attachments?.length ? msg.attachments.filter(isAssistantImg) : []);
    const assistantVideoAttachments = $derived(msg.role === 'assistant' && msg.attachments?.length ? msg.attachments.filter(isAssistantVid) : []);
    const chipAttachments = $derived(msg.role === 'assistant' ? (msg.attachments ?? []).filter(a => !isAssistantImg(a) && !isAssistantVid(a)) : (msg.attachments ?? []));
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

{#snippet thoughts(source: string, live: boolean, entering = false)}
    <div class="reasoning-prose" use:stickReasoningToBottom={live ? source : ''}>
        <Markdown prose {source} initialText={entering ? '' : source} streaming={live} />
    </div>
{/snippet}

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
    style:--expert-accent={expertAccent} style:--agent-tone={agentTone}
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
            {#if showsHeaderActivity}
                <span class="assistant-header-dot" aria-hidden="true"></span>
                <!-- Beside plain words: a line above them would push them down. -->
                {#if msg.retrying && hasReply && !hasProcess}<span class="assistant-header-note" role="status" in:fade={{ duration: replyMotion.leaveMs }}>{msg.retrying}</span>{/if}
            {/if}
        </div></div>
    {/if}

    {#if confirmingEdit && msg.role === 'user'}
        <div class="inline-confirm" role="alertdialog" aria-label={t($locale, 'chatInspector.editTruncateConfirm')}>
            <label>{t($locale, 'chatInspector.editTruncateConfirm')}
                <textarea class="inline-edit-textarea" dir="auto" bind:this={editTextarea} bind:value={editText} rows="4" disabled={sending} oncompositionend={() => (editCompositionEndMs = Date.now())} onkeydown={e => { if (e.key === 'Escape' && !isImeComposingKeyEvent(e, editCompositionEndMs)) { e.preventDefault(); oncancelEdit(); } else if ((e.metaKey || e.ctrlKey) && e.key === 'Enter' && !isImeComposingKeyEvent(e, editCompositionEndMs) && !sending && (editText.trim() || msg.attachments?.length)) { e.preventDefault(); onconfirmEdit(msg, editText); } }}></textarea>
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
                <button type="button" class="attachment-chip attachment-chip-btn" class:has-thumb={hasImageThumb} title={att.name} onclick={() => onopenAttachment(att)}>{#if hasImageThumb}<img class="attachment-thumb message-thumb" loading="lazy" decoding="async" src={att.dataUrl || att.url} alt={att.name} />{/if}<span>{att.name}</span></button>
            {/each}
        </div>
    {/if}

    <div class="reply-flow" class:overlay={msg.role === 'assistant' && !hasProcess}>
        {#if hasProcess || isProcessLive}
            <div class="process-disclosure" class:open={reasoningOpen} data-live={isProcessLive && !showResult}
                data-status={cancelled ? 'cancelled' : undefined}
                in:slide={{ duration: isStreamingMessage && hasReply && !reasoningOpen ? replyMotion.handoffMs : 0 }}
                out:fade={{ duration: replyMotion.leaveMs }}>
                <button type="button" class="process-trigger" class:waiting={activity === 'input'} class:preparing
                    class:live={activeInk} class:history={showResult && !interactionLabel}
                    disabled={!hasProcess} aria-expanded={hasProcess ? reasoningOpen : undefined}
                    onclick={event => ontoggleReasoning(msg.id, !reasoningOpen, event.currentTarget)}>
                    <span class="process-title" aria-live={isStreamingMessage ? 'polite' : undefined} aria-atomic="true">
                        {#key activityTitle}
                            <span class="process-caption" class:changing={revealFirstReply && !preparing}>
                                <span class="process-ink">{activityTitle}</span>
                            </span>
                        {/key}
                    </span>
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
                    {#if hasReasoning && !records.length}<svg class="nola-chevron disclosure-chevron" width="1em" height="1em" viewBox="0 0 16 16" aria-hidden="true"><path d="M4 6l4 4 4-4" /></svg>{/if}
                </button>
                {#if reasoningOpen}
                    <div class="process-history" transition:revealDetails>
                        <div class="process-clip">
                            <div class="process-content">
                                {#if reasoningChoice}
                                    {#each steps as step (step.key)}
                                        {#if step.calls}
                                            <ChatMessageToolCalls toolCalls={step.calls} {singleCall} {revealedCall} onreveal={trigger => ontoggleReasoning(msg.id, true, trigger)} />
                                        {:else if step.text}
                                            <div class="process-preface"><Markdown prose source={step.text} /></div>
                                        {:else if step.reasoning}
                                            {@render thoughts(step.reasoning, !!step.last && activity === 'thinking')}
                                        {/if}
                                    {/each}
                                {:else}<div class="process-preview" use:holdHeight>
                                    {#if toolCalls.length > 0}
                                        <div class="live-tool-rows">
                                            {#each toolCalls.slice(-6) as tc (tc.callId)}
                                                <button type="button" class="live-tool-row" data-status={tc.status} onclick={event => {
                                                    revealedCall = tc.callId;
                                                    ontoggleReasoning(msg.id, true, event.currentTarget.closest('.process-disclosure')!.querySelector<HTMLElement>('.process-trigger')!);
                                                }}>
                                                    <span class="live-tool-status" aria-hidden="true"></span>
                                                    <span class="live-tool-name">{localizedToolName($locale, tc.name)}</span>
                                                    {#if formatToolInlinePreview(tc)}
                                                        <span class="live-tool-target">{formatToolInlinePreview(tc)}</span>
                                                    {/if}
                                                </button>
                                            {/each}
                                        </div>
                                    {/if}
                                    {#if latestThoughts?.reasoning}{#key latestThoughts.key}{@render thoughts(latestThoughts.reasoning, hasLiveReasoning && activity === 'thinking', revealFirstReply)}{/key}{/if}
                                </div>{/if}
                            </div>
                        </div>
                    </div>
                {/if}
            </div>
        {/if}

        {#if msg.expertReplies?.length}<ChatExpertReplies replies={msg.expertReplies} {expertColor} />{/if}
        {#if (showBody || msg.uiSurfaces?.length) && !(confirmingEdit && msg.role === 'user')}
            <div class="message-body" bind:this={bodyElement}>
                {#if msg.role === 'assistant'}
                    {#if showRaw && !isStreamingMessage && msg.content}<pre class="raw-output"><code>{answerText}</code></pre>{/if}
                    {#each answerParts as part, index (part.key)}
                        {#if part.shown}{#if SurfaceComponentRef}<div class="ui-surfaces"><SurfaceComponentRef snapshot={part.shown} streaming={isStreamingMessage} oninteraction={onsurfaceInteraction} onrefresh={onsurfaceRefresh} /></div>{/if}
                        {:else if showBody && !(showRaw && !isStreamingMessage)}<Markdown prose source={part.text ?? ''} initialText={revealFirstReply || arrived ? '' : part.text} streaming={isStreamingMessage && index === answerParts.length - 1} />{/if}
                    {/each}
                {:else}<p class="user-text" dir="auto">{msg.content}</p>{/if}
            </div>
        {/if}
    </div>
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
    {#if assistantVideoAttachments.length > 0}
        <div class="assistant-video-gallery">
            {#each assistantVideoAttachments as att, vidIdx (attachmentItemKey(msg.id, vidIdx, att.id || att.url || att.name))}
                <figure class="assistant-video-card">
                    <!-- svelte-ignore a11y_media_has_caption -->
                    <video class="assistant-generated-video" src={att.url || att.dataUrl || ''} controls playsinline preload="metadata"></video>
                    <figcaption class="assistant-video-caption">
                        <button type="button" class="assistant-video-open-btn" title={att.name} onclick={() => onopenAttachment(att)}>{att.name}</button>
                        {#if att.url}<a href={att.url} download={att.name} title={t($locale, 'chatResource.downloadFile')}>{t($locale, 'chatResource.downloadFile')}</a>{/if}
                    </figcaption>
                </figure>
            {/each}
        </div>
    {/if}
    {#if messageSources.length > 0 && !isStreamingMessage}
        <section class="reply-references" aria-label={t($locale, 'chatPage.sourcesTitle')} in:fade={{ duration: replyMotion.handoffMs }}>
            <p class="reply-references-heading">{t($locale, 'chatPage.sourcesTitle')} <span>{messageSources.length}</span></p>
            <ol>{#each visibleSources as src, idx (src.url)}<li><span>[{idx + 1}]</span><a href={src.url} title={src.url} target="_blank" rel="noopener noreferrer">{src.title}{#if src.title !== src.host && !src.title.startsWith(src.host + ' · ')}{' · '}<bdi>{src.host}</bdi>{/if}</a></li>{/each}</ol>
            {#if messageSources.length > 3}<button type="button" class="reply-references-toggle" aria-expanded={sourcesExpanded} onclick={() => (sourcesExpanded = !sourcesExpanded)}>{sourcesExpanded ? t($locale, 'chatPage.fewerSources') : t($locale, 'chatPage.allSources')}</button>{/if}
        </section>
    {/if}
    {#if msg.outcome && !(cancelled && hasProcess && !msg.outcome.error)}
        <p class="turn-outcome" data-status={msg.outcome.status}>{msg.outcome.status === 'incomplete' ? replyEnding($locale, msg.outcome.stopReason) : t($locale, `activity.status.${msg.outcome.status}`)}{#if msg.outcome.error && msg.outcome.error.trim() !== activeError.trim()}<span>{msg.outcome.error}</span>{/if}</p>
    {/if}
    <div class="message-actions" hidden={!!interactionLabel} class:user-actions={msg.role === 'user'} class:assistant-actions={msg.role !== 'user'} class:is-hidden={msg.role !== 'user' && isStreamingMessage} aria-hidden={msg.role !== 'user' && isStreamingMessage ? 'true' : undefined} inert={msg.role !== 'user' && isStreamingMessage}>
        {#if msg.createdAtMs && Number.isFinite(msg.createdAtMs)}<time>{formatMessageTime(msg.createdAtMs, $locale)}</time>{/if}
        {#if showBody}
            <button type="button" class="msg-action" data-action="copy" onclick={() => oncopy(msg, answerText)}>{@render actionLabel(copied ? 'check' : 'copy', copied ? t($locale, 'chatInspector.copied') : t($locale, 'chatInspector.copy'))}</button>
            {#if onquote && !readOnly}<button type="button" class="msg-action" data-action="quote" disabled={msg.role !== 'user' && isStreamingMessage} onclick={() => onquote(msg, answerText)}>{@render actionLabel('quote', t($locale, 'chatPage.quote'))}</button>{/if}
        {/if}
        {#if msg.role === 'user'}
            {#if !readOnly}<button type="button" class="msg-action" disabled={streaming || sending} onclick={() => onrequestEdit(msgIndex)}>{@render actionLabel('edit', t($locale, 'chatInspector.edit'))}</button>{/if}
        {:else}
            {#if showBody}<button type="button" class="msg-action" class:active={showRaw} aria-pressed={showRaw} disabled={isStreamingMessage} onclick={() => (showRaw = !showRaw)}>{@render actionLabel(showRaw ? 'rendered' : 'raw', showRaw ? t($locale, 'chatInspector.renderedView') : t($locale, 'chatInspector.rawOutput'))}</button>{/if}
            {#if !readOnly}<button type="button" class="msg-action" disabled={sending || isStreamingMessage} onclick={() => onregenerate(msgIndex)}>{@render actionLabel('regenerate', t($locale, 'chatInspector.regenerate'))}</button>{/if}
        {/if}
    </div>
</article>

<style>
    .message { --message-gap: 10px; position: relative; display: flex; flex-direction: column; gap: var(--message-gap); min-width: 0; }
    .message.settled { contain: layout style; }
    .reply-references { animation: statusLabelEnter 180ms cubic-bezier(0.22, 1, 0.36, 1) both; }
    .message.user { align-self: flex-end; max-width: min(76%, 760px); width: fit-content; align-items: flex-end; gap: 4px; }
    .message.user .message-body { max-width: 100%; min-width: 0; padding: 12px 16px; border-radius: 20px; border-end-end-radius: 6px; border: 1px solid var(--user-bubble-border); background: var(--user-bubble); color: var(--user-bubble-ink); box-shadow: var(--user-bubble-shadow); }
    :global(:root[data-reading-font='serif']) .message.user .message-body { font-family: var(--font-reading); }
    :global(:root[data-reading-font='mono']) .message.user .message-body { font-family: var(--font-code, ui-monospace, SFMono-Regular, Menlo, monospace); font-size: 0.94em; }
    .message.user.editing { align-items: stretch; width: min(84%, 640px); } .message.user .attachment-chip { color: var(--content); }
    .assistant-image-gallery { display: flex; flex-wrap: wrap; gap: 12px; margin-top: 4px; } .assistant-image-card { margin: 0; display: flex; flex-direction: column; gap: 6px; max-width: min(100%, 480px); }
    .assistant-image-btn { display: block; padding: 0; border: 1px solid var(--border); border-radius: 12px; overflow: hidden; background: var(--panel); cursor: zoom-in; transition: border-color 140ms ease, transform 140ms ease; }
    .assistant-image-btn:hover { border-color: var(--accent, var(--info)); }
    .assistant-generated-image { display: block; max-width: 100%; max-height: 360px; width: auto; height: auto; object-fit: contain; border-radius: 11px; }
    .assistant-image-caption { font-size: var(--text-caption); color: var(--muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; } .assistant-image-caption a { color: inherit; text-decoration: none; } .assistant-image-caption a:hover { text-decoration: underline; color: var(--content); }
    .message.assistant { width: 100%; padding: 6px 2px; border: none; border-radius: 0; background: transparent; }
    .message.assistant.attributed { position: relative; padding-block: 8px; padding-inline: 16px 4px; }
    .message.assistant.attributed::before { content: ''; position: absolute; inset-inline-start: 2px; top: 8px; bottom: 8px; width: 2.5px; border-radius: 999px; background: var(--expert-accent); }
    .message.assistant.attributed-hybrid::before { background: linear-gradient(180deg, var(--expert-accent) 0%, var(--agent-tone) 100%); }
    .attribution-header { display: inline-flex; align-items: center; flex-wrap: wrap; gap: 6px; min-width: 0; }
    .attribution-glass-pill { display: inline-flex; align-items: center; gap: 6px; padding-block: 3px; padding-inline: 7px 9px; border-radius: 999px; font-size: var(--text-caption); line-height: 1.25; box-shadow: inset 0 1px 0 var(--glass-specular-top); }
    .attribution-glass-pill.expert-pill { color: var(--expert-accent); background: color-mix(in srgb, var(--expert-accent) 11%, transparent); border: 1px solid color-mix(in srgb, var(--expert-accent) 24%, transparent); }
    .external-pill, .attribution-via-pill { color: var(--agent-tone); background: color-mix(in srgb, var(--agent-tone) 11%, transparent); border: 1px solid color-mix(in srgb, var(--agent-tone) 24%, transparent); }
    .attribution-icon { width: 13px; height: 13px; flex: none; } .attribution-name { color: var(--content); font-weight: 650; font-size: var(--text-detail); letter-spacing: -0.01em; } .external-pill .attribution-name { color: inherit; }
    .attribution-kind-tag { display: inline-flex; align-items: center; padding: 1px 6px; border-radius: 999px; font-size: var(--text-micro); font-weight: 600; letter-spacing: 0.04em; }
    .attribution-kind-tag.expert-tag { color: var(--expert-accent); background: color-mix(in srgb, var(--expert-accent) 13%, transparent); }
    .attribution-via-pill { display: inline-flex; align-items: center; padding: 3px 8px; border-radius: 999px; font-size: var(--text-micro); font-weight: 600; box-shadow: inset 0 1px 0 var(--glass-specular-top); }
    .attribution-model { font-size: var(--text-caption); font-weight: 500; color: var(--muted); }
    .attribution-model-mono { font-family: var(--font-code); font-size: var(--text-micro); font-weight: 500; color: var(--muted); padding: 2px 7px; border-radius: 999px; background: var(--composer-pill-bg); border: 1px solid var(--hairline); }
    .message-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; min-height: 24px; } .message-role { display: inline-flex; align-items: center; gap: 8px; flex-wrap: wrap; font-size: var(--text-caption); font-weight: 600; color: var(--muted); }
    .assistant-header-dot { width: 6px; height: 6px; border-radius: 50%; background: var(--accent, var(--info)); flex: none; animation: reply-pulse 1.56s ease-in-out infinite; }
    .assistant-header-note { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: var(--text-caption); font-weight: 400; color: var(--muted); }
    .live-tool-rows { display: flex; flex-direction: column; gap: 4px; margin-block: 2px 6px; margin-inline: 4px 0; padding-inline-start: 10px; border-inline-start: 2px solid var(--hairline); }
    .live-tool-row { display: flex; align-items: center; gap: 6px; min-width: 0; min-height: 20px; margin-inline: -6px; padding: 0 6px; border: 0; border-radius: 6px; background: none; box-shadow: none; font-size: var(--text-caption); font-weight: 400; text-align: start; color: var(--muted); }
    @media (hover: hover) { .live-tool-row:hover { background: var(--row-hover); color: var(--content); } }
    @media (pointer: coarse) { .live-tool-rows { gap: 0; } .live-tool-row { min-height: 32px; } }
    .live-tool-row[data-status='running'] { color: var(--content); font-weight: 500; }
    .live-tool-status { width: 7px; height: 7px; border-radius: 50%; flex: none; background: var(--success, #22c55e); }
    .live-tool-row[data-status='running'] .live-tool-status { background: var(--accent, var(--info)); animation: reply-pulse 1.56s ease-in-out infinite; }
    .live-tool-row[data-status='failed'] .live-tool-status { background: var(--danger, #ef4444); }
    .live-tool-row[data-status='cancelled'] .live-tool-status { background: var(--muted); }
    .live-tool-name { flex: none; white-space: nowrap; }
    .live-tool-target { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-family: var(--font-code, monospace); font-size: var(--text-caption); color: var(--muted); opacity: 0.85; }
    .nola-role-mark { display: inline-flex; align-items: center; gap: 7px; color: var(--content); font-size: var(--text-panel); font-weight: 600; line-height: 1.25; }
    .nola-role-glyph { display: inline-grid; place-items: center; width: 21px; height: 21px; border-radius: 50%; background: color-mix(in srgb, var(--content) 7%, transparent); border: 1px solid color-mix(in srgb, var(--content) 20%, transparent); color: var(--content); font-family: var(--font-display); font-size: var(--text-detail); font-weight: 600; line-height: 1; flex: none; }
    .nola-role-glyph.bot-role-glyph { color: #ffffff; border-color: color-mix(in srgb, #ffffff 28%, transparent); font-weight: 700; font-size: var(--text-caption); overflow: hidden; }
    .bot-role-avatar-img { width: 100%; height: 100%; object-fit: cover; display: block; }
    .message-actions { display: flex; align-items: center; flex-wrap: wrap; gap: 4px; max-width: 100%; transition: opacity var(--reply-handoff) ease-out; }
    .message-actions[hidden] { display: none; }
    .message-actions.is-hidden { opacity: 0; pointer-events: none; visibility: hidden; }
    .message-actions time { color: var(--ink-muted); font-size: var(--text-caption); font-variant-numeric: tabular-nums; white-space: nowrap; }
    .assistant-actions time { margin-inline-end: 7px; }
    .user-actions { justify-content: flex-end; }
    .user-actions time { order: 1; margin-inline-start: 7px; }
    .message.search-highlighted { outline: 2px solid var(--accent, var(--info)); outline-offset: 4px; border-radius: 14px; }
    .msg-action { display: grid; place-items: center; min-width: var(--control-hit-size); min-height: var(--control-hit-size); padding: 0; border: none; background: transparent; color: var(--ink-muted); border-radius: 50%; cursor: pointer; transition: background-color 120ms ease, color 120ms ease, opacity 100ms ease; }
    .msg-action svg { width: 15px; height: 15px; } .msg-action span { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
    .msg-action.active, .msg-action:enabled:is(:hover, :focus-visible) { color: var(--content); background: var(--row-hover); border-color: transparent; }
    .msg-action:enabled:active { opacity: 0.65; }
    .msg-action:disabled { opacity: 0.45; cursor: not-allowed; }
    .inline-confirm { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 10px; padding: 10px 14px; border-radius: 14px; border: 1px solid color-mix(in srgb, var(--warning) 36%, var(--dialog-border)); background: var(--dialog-bg, var(--surface)); color: var(--content); font-size: var(--text-detail); box-shadow: var(--shadow-float); }
    .inline-confirm label { flex: 1 1 100%; width: 100%; display: grid; gap: 6px; } .inline-edit-textarea { width: 100%; min-height: 92px; resize: vertical; }
    .inline-confirm-actions { display: flex; align-items: center; gap: 6px; } .compact-action { min-height: 28px; min-width: 0; padding: 3px 10px; font-size: var(--text-caption); border-radius: 6px; }
    .attachment-chips { display: flex; flex-wrap: wrap; gap: 6px; }
    .attachment-chip { display: inline-flex; align-items: center; gap: 6px; padding: 3px 8px; border: 1px solid var(--border); border-radius: 999px; background: var(--panel); font-size: var(--text-caption); }
    .attachment-chip.has-thumb { border-radius: 10px; padding-block: 4px; padding-inline: 4px 8px; } .attachment-chip-btn { color: var(--content); cursor: pointer; min-width: 0; min-height: 0; } .attachment-chip-btn:hover { border-color: var(--info); }
    .attachment-thumb { width: 28px; height: 28px; object-fit: cover; border-radius: 6px; border: 1px solid var(--border); flex-shrink: 0; } .attachment-thumb.message-thumb { width: 48px; height: 48px; }
    .expert-chip { border-color: var(--info); color: var(--content); }
    /* A plain answer takes over the waiting line. During the brief outro these
       siblings share a grid cell, so there's never a spare row above the text. */
    .reply-flow { display: contents; }
    .message.assistant .reply-flow:not(:empty) { display: grid; grid-template-columns: minmax(0, 1fr); }
    /* Include spacing in the measured transition when a tool follows prose. */
    .reply-flow:not(.overlay) > .process-disclosure:not(:last-child) { padding-block-end: var(--message-gap); }
    .reply-flow > :not(.process-disclosure) + * { margin-block-start: var(--message-gap); }
    .overlay > .process-disclosure, .overlay > .process-disclosure + * { grid-area: 1 / 1; }
    @keyframes first-reply { from { opacity: var(--reply-append-opacity); } }
    /* Keep an intrinsic line of prose. Extend only the target into the gap. */
    .process-disclosure {
        --line: calc(var(--text-prose) * var(--prose-leading, 1.65));
        --hit: max(var(--control-hit-size), var(--line));
        --inset: min(var(--message-gap), (var(--hit) - var(--line)) / 2);
        min-width: 0; display: flex; flex-direction: column;
    }
    .process-trigger {
        display: flex; align-items: center; gap: 8px; width: 100%; min-width: 0;
        min-height: var(--hit); margin-block: calc(-1 * var(--inset)); flex: none;
        padding: 0; background: transparent; box-shadow: none; border: 0; border-radius: var(--radius-control);
        color: var(--content); text-align: start; font-size: var(--text-panel); line-height: 1.4; font-weight: 500;
    }
    .process-trigger:disabled { opacity: 1; cursor: default; }
    @media (hover: hover) { .process-trigger:hover:not(:disabled) { background: var(--row-hover); } }
    .process-trigger.preparing { animation: process-appear var(--reply-leave) var(--reply-delay) ease-out both; }
    .preparing .process-title { position: absolute; inline-size: 0; clip-path: inset(50%); }
    .preparing::before {
        content: ''; inline-size: calc(var(--text-prose) * var(--reply-dot-em)); aspect-ratio: 1;
        margin-inline: calc(var(--text-prose) * (1 - var(--reply-dot-em)) / 2); border-radius: 50%;
        background: var(--content); animation: reply-pulse var(--reply-pulse) ease-in-out infinite;
    }
    @keyframes reply-pulse { 50% { opacity: var(--reply-pulse-opacity); transform: scale(var(--reply-pulse-scale)); } }
    /* Do not surface a delayed dot once its parent has started leaving. */
    .process-disclosure:global([inert]) .process-trigger.preparing { animation-play-state: paused; }
    .process-trigger.history, .process-trigger.preparing { color: color-mix(in srgb, var(--content) 76%, var(--canvas)); }
    .process-trigger.history:is(:hover, :focus-visible), .open .process-trigger.history { color: var(--content); }
    .process-title, .process-caption, .process-target { min-width: 0; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
    .process-title { position: relative; flex: 0 1 auto; }
    .process-caption { display: block; }
    .process-caption.changing { animation: first-reply var(--reply-handoff) ease-out; }
    @supports (background-clip: text) {
        .live .process-ink {
            --ink-base: color-mix(in srgb, var(--content) calc(100% * var(--reply-active-opacity)), var(--canvas));
            --band: calc(25% * var(--reply-band-fraction));
            background: linear-gradient(90deg, var(--ink-base) calc(50% - var(--band)), var(--content) 50%, var(--ink-base) calc(50% + var(--band))) 100% 0 / 200% 100%;
            background-clip: text; color: transparent; animation: process-ink var(--reply-sweep) linear infinite;
        }
    }
    @media (forced-colors: active) { .live .process-ink { color: ButtonText; } }
    .process-target { flex: 0 1 auto; max-width: 52%; color: var(--muted); font-size: var(--text-detail); font-weight: 400; }
    .process-target.command { font-family: var(--font-code, monospace); }
    .process-meta { flex: none; white-space: nowrap; font-size: var(--text-detail); font-variant-numeric: tabular-nums; }
    .disclosure-chevron { color: var(--muted); flex: none; }
    .open .disclosure-chevron { transform: rotate(180deg); }
    .process-history { min-width: 0; display: grid; grid-template-columns: minmax(0, 1fr); grid-template-rows: 1fr; }
    .process-clip { min-height: 0; overflow: hidden; }
    /* Keep command text and the copy button anchored while the parent slides. */
    .process-content { padding-block: calc(2px + var(--inset)) 6px; }
    .disclosure-chevron { transition: transform var(--reply-handoff) ease; }
    @keyframes process-ink { to { background-position: 0 0; } }
    @keyframes process-appear { from { opacity: 0; } }
    @media (pointer: coarse), (max-width: 760px) {
        .process-trigger { gap: 6px; }
        .process-target { max-width: 44%; }
    }
    .reasoning-prose, .process-preface { --text-prose: 0.8125rem; --prose-leading: 1.58; --prose-weight: 400; margin-block: 6px 8px; margin-inline: 4px 0; padding-block: 2px; padding-inline: 12px 6px; border-inline-start: 2px solid var(--hairline); max-block-size: var(--reply-detail-limit); overflow-y: auto; font-size: 0.8125rem; line-height: 1.58; color: var(--content); }
    .reasoning-prose { color: color-mix(in srgb, var(--content) 72%, var(--canvas)); } .process-preface { margin-inline-start: 0; padding-inline-start: 2px; border: 0; max-block-size: none; }
    .process-preview { display: flow-root; }
    .process-preview .reasoning-prose { max-block-size: min(6.5lh, var(--reply-detail-limit)); scrollbar-width: none; }
    .process-preview .reasoning-prose:global([data-scrolled]) { mask-image: linear-gradient(transparent, #000 1.5lh); }
    .reasoning-prose :global(p) { margin: 0 0 0.55em; } .reasoning-prose :global(p:last-child) { margin-bottom: 0; }
    .reasoning-prose :global(strong) { color: color-mix(in srgb, var(--content) 82%, var(--muted)); font-weight: 600; }
    .ui-surfaces:not(:first-child) { margin-block-start: 12px; } .ui-surfaces:not(:last-child) { margin-block-end: 12px; } .user-text { margin: 0; white-space: pre-wrap; overflow-wrap: anywhere; line-height: 1.55; text-wrap: pretty; }
    .turn-outcome { margin: 0.5rem 0 0; font-size: 0.875rem; color: var(--content); overflow-wrap: anywhere; } .turn-outcome span { display: block; }
    .reply-references { font-size: var(--text-caption); color: var(--citation-muted, var(--citation-muted-default)); margin-top: 6px; padding-top: 8px; border-top: 1px solid var(--hairline); }
    .reply-references-heading { margin: 0; font-weight: 500; } .reply-references-heading span { margin-inline-start: 4px; font-variant-numeric: tabular-nums; }
    .reply-references ol { list-style: none; padding: 0; margin: 4px 0 0; } .reply-references li { display: flex; gap: 6px; align-items: baseline; min-height: 26px; padding-block: 3px; }
    .reply-references li > span { flex: none; font-variant-numeric: tabular-nums; } .reply-references a { color: inherit; text-decoration: none; overflow-wrap: anywhere; min-width: 0; }
    .reply-references-toggle { margin-top: 2px; padding: 4px 0; min-height: 28px; min-width: 0; border: 0; background: transparent; color: inherit; font: inherit; cursor: pointer; }
    .reply-references :is(a, .reply-references-toggle):is(:hover, :focus-visible) { color: var(--content); text-decoration: none; }
    .raw-output { margin: 0; padding: 12px 14px; border-radius: 10px; border: 1px solid var(--border); background: var(--surface-subtle); color: var(--content); font-family: var(--font-mono, ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace); font-size: var(--text-detail); line-height: 1.55; white-space: pre-wrap; overflow-wrap: anywhere; user-select: text; -webkit-user-select: text; max-height: 60vh; overflow: auto; }
    @media (pointer: coarse), (max-width: 600px) { .msg-action svg { width: 17px; height: 17px; } }
    @media (max-width: 760px) { .user-text { line-height: 1.72; } .reasoning-prose { line-height: 1.68; } }
    @media (pointer: coarse) { .reply-references li, .reply-references-toggle { min-height: 44px; } }
    .assistant-video-gallery { display: flex; flex-direction: column; gap: 12px; margin-top: 10px; max-width: 520px; }
    .assistant-video-card { margin: 0; border-radius: var(--radius-md); overflow: hidden; border: 1px solid var(--border); background: var(--surface-elevated); }
    .assistant-generated-video { display: block; width: 100%; max-height: 360px; background: #000; }
    .assistant-video-caption { display: flex; align-items: center; justify-content: space-between; gap: 10px; padding: 8px 12px; font-size: var(--text-caption); color: var(--muted); }
    .assistant-video-open-btn { border: 0; background: transparent; padding: 0; color: var(--content); font: inherit; font-weight: 500; cursor: pointer; text-align: start; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .assistant-video-open-btn:hover { text-decoration: underline; }
    .assistant-video-caption a { color: var(--accent); text-decoration: none; flex-shrink: 0; }
    .assistant-video-caption a:hover { text-decoration: underline; }

</style>
