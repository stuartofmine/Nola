<script lang="ts">
    import { onDestroy } from 'svelte';
    import { locale, localizedToolName, t } from '../../lib/i18n';
    import { formatToolArguments, formatToolInlinePreview } from '../../lib/chatHelpers';
    import { copyTextToClipboard } from '../../lib/clipboard';
    import {
        computeExecutionElapsedMs,
        formatCompletedStageSummary,
        formatConcreteToolTitle,
        formatElapsedDuration,
        groupToolCallsByStage,
        resolveActiveStage,
        resolveAnchorToolCall,
    } from '../../lib/executionStages';
    import { pushToast } from '../../lib/toast';
    import type { V2ToolCall } from '../../lib/v2Chat';

    let {
        toolCalls,
        isLive = false,
        hasContent = false,
        stage = null,
        startedAtMs = null,
        updatedAtMs = null,
        embedded = false,
        hasReasoningAbove = false,
    }: {
        toolCalls: V2ToolCall[];
        isLive?: boolean;
        hasContent?: boolean;
        stage?: string | null;
        startedAtMs?: number | null;
        updatedAtMs?: number | null;
        embedded?: boolean;
        hasReasoningAbove?: boolean;
    } = $props();

    const runningTools = $derived(toolCalls.filter(tc => tc.status === 'running'));
    const activeLive = $derived(isLive || runningTools.length > 0);
    const activeStage = $derived(resolveActiveStage(toolCalls, stage, hasContent));
    const stageGroups = $derived(groupToolCallsByStage(toolCalls));
    const completedSummary = $derived(
        formatCompletedStageSummary(toolCalls, (key, params) => t($locale, key, params)) || t($locale, 'chatPage.execProcess'),
    );
    let nowMs = $state(Date.now());
    $effect(() => {
        if (embedded || !activeLive) return;
        nowMs = Date.now();
        const intervalId = setInterval(() => {
            nowMs = Date.now();
        }, 1000);
        return () => clearInterval(intervalId);
    });

    const elapsedMs = $derived(
        computeExecutionElapsedMs(toolCalls, startedAtMs, updatedAtMs, nowMs, activeLive),
    );
    const elapsedText = $derived(formatElapsedDuration(elapsedMs));

    const betweenTools = $derived(!runningTools.length && !hasContent && toolCalls.length > 0);
    const activeToolDescription = $derived.by(() => {
        if (betweenTools || activeStage === 'draftingReply') return '';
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
    const liveHeading = $derived(activeToolDescription
        ? activeToolDescription
        : betweenTools || activeStage === 'analyzing'
            ? t($locale, 'chatPage.thinkingLive')
            : t($locale, `chatPage.execStageLive_${activeStage}`));

    const activeTarget = $derived.by(() => {
        if (activeToolDescription || betweenTools || activeStage === 'draftingReply') return '';
        const anchor = resolveAnchorToolCall(toolCalls);
        if (!anchor) return '';
        const preview = formatToolInlinePreview(anchor, '') || localizedToolName($locale, anchor.name);
        return preview;
    });

    let selectedPayload = $state<Record<string, 'in' | 'out'>>({});
    let copiedKey = $state<string | null>(null);
    let copyTimer: ReturnType<typeof setTimeout> | undefined;

    async function copyToolPayload(key: string, text: string) {
        const ok = await copyTextToClipboard(text);
        if (!ok) {
            pushToast(t($locale, 'chatPage.copyFailed'), 'error');
            return;
        }
        clearTimeout(copyTimer);
        copiedKey = key;
        copyTimer = setTimeout(() => {
            if (copiedKey === key) copiedKey = null;
        }, 1800);
    }

    let expanded = $state(false);
    let prevHasContent = false;
    $effect(() => {
        if (hasContent && !prevHasContent && expanded) {
            expanded = false;
        }
        prevHasContent = hasContent;
    });

    onDestroy(() => {
        clearTimeout(copyTimer);
    });
</script>

{#snippet toolCallsTimeline()}
    <div class="tool-calls" class:embedded class:with-reasoning-gap={embedded && hasReasoningAbove}>
        {#each stageGroups as group (group.id)}
            {#if group.stage === 'compacting'}
                <div class="tool-compaction-group" data-stage="compacting">
                    {#each group.calls as tc (tc.callId)}
                        {@const summary = (tc.summary ?? '').trim()}
                        <div class="tool-compaction-row" data-status={tc.status} data-call-id={tc.callId}>
                            <span class="tool-compaction-pill">
                                <span class="tool-compaction-dot" aria-hidden="true"></span>
                                <span>{t($locale, 'chatPage.compactionRecord')}</span>
                            </span>
                            {#if summary && summary !== t($locale, 'chatPage.compactionRecord')}
                                <span class="tool-compaction-summary" title={summary}>{summary}</span>
                            {/if}
                        </div>
                    {/each}
                </div>
            {:else}
            <div class="tool-stage-group" data-stage={group.stage}>
                {#if group.calls.length > 1}
                <div class="tool-stage-header">
                    <span class="tool-stage-dot" class:running={group.runningCount > 0} aria-hidden="true"></span>
                    <span class="tool-stage-label">{t($locale, `chatPage.execStageGroup_${group.stage}`)}</span>
                    <span class="tool-stage-count">({group.calls.length})</span>
                </div>
                {/if}
                <div class="tool-stage-list">
                    {#each group.calls as tc (tc.callId)}
                        {@const createConflict = tc.name === 'write_file' && tc.status === 'failed' && tc.summary?.startsWith('already_exists:')}
                        {@const skillDisabled = tc.name === 'skill_load' && tc.status === 'failed' && tc.summary?.startsWith('skill_disabled:')}
                        {@const summary = createConflict ? t($locale, 'chatPage.existingFileKept') : skillDisabled ? t($locale, 'chatPage.skillDisabled') : (tc.summary ?? '').trim()}
                        {@const inlinePreview = formatConcreteToolTitle(tc, $locale) || formatToolInlinePreview(tc, createConflict ? '' : summary)}
                        {@const formattedArgs = formatToolArguments(tc.arguments)}
                        {@const isSubagentTool = tc.name === 'spawn_agent' || tc.name === 'delegate_expert' || tc.name === 'task_control'}
                        {@const callDuration = tc.startedAtMs && tc.finishedAtMs && tc.finishedAtMs > tc.startedAtMs ? formatElapsedDuration(tc.finishedAtMs - tc.startedAtMs) : ''}
                        {@const input = !!formattedArgs && (!summary || selectedPayload[tc.callId] === 'in')}
                        {@const copyKey = tc.callId + (input ? ':in' : ':out')}
                        <details
                            class="tool-card"
                            class:subagent-tool-card={isSubagentTool}
                            data-status={tc.status}
                            data-call-id={tc.callId}
                            data-tool-name={tc.name}
                        >
                            <summary>
                                <svg class="status-mark" viewBox="0 0 20 20" aria-hidden="true">
                                    {#if tc.status === 'completed'}
                                        <path d="m4 10 4 4 8-9" />
                                    {:else if tc.status === 'failed'}
                                        <circle cx="10" cy="10" r="7.5" /><path d="M10 6v5m0 3v.1" />
                                    {:else}
                                        <circle cx="10" cy="10" r="6" />
                                    {/if}
                                </svg>
                                <span class="tool-name" title={tc.name}>{localizedToolName($locale, tc.name)}</span>
                                {#if inlinePreview}
                                    <span class="tool-inline-preview" title={inlinePreview}>{inlinePreview}</span>
                                {/if}
                                {#if callDuration}
                                    <span class="tool-duration">{callDuration}</span>
                                {/if}
                                <span class="tool-status">
                                    {tc.status === 'running'
                                        ? t($locale, 'chatPage.toolRunning')
                                        : tc.status === 'failed'
                                          ? t($locale, 'chatPage.toolFailed')
                                          : tc.status === 'completed' ? t($locale, 'chatPage.toolCompleted') : t($locale, 'chatPage.toolUnreported')}
                                </span>
                                <svg class="disclosure-chevron" viewBox="0 0 16 16" aria-hidden="true">
                                    <path d="M4 6l4 4 4-4" />
                                </svg>
                            </summary>
                            {#if formattedArgs || summary}
                                <div class="tool-detail-section">
                                    <div class="tool-detail-head">
                                        {#if summary && formattedArgs}
                                            <button type="button" class="tool-switch" aria-pressed={!input}
                                                onclick={() => selectedPayload[tc.callId] = 'out'}>{t($locale, 'chatPage.toolPreview')}</button>
                                            <button type="button" class="tool-switch" aria-pressed={input}
                                                onclick={() => selectedPayload[tc.callId] = 'in'}>{t($locale, 'chatPage.toolInput')}</button>
                                        {:else}
                                            <span class="tool-detail-label">{t($locale, input ? 'chatPage.toolInput' : 'chatPage.toolPreview')}</span>
                                        {/if}
                                        <button type="button" class="tool-copy-btn"
                                            onclick={() => void copyToolPayload(copyKey, input ? formattedArgs : summary)}>
                                            <svg viewBox="0 0 16 16" aria-hidden="true">
                                                <rect x="5.5" y="5.5" width="8" height="9" rx="1.5"/>
                                                <path d="M3 11H2.5A1.5 1.5 0 0 1 1 9.5V3a1.5 1.5 0 0 1 1.5-1.5H9A1.5 1.5 0 0 1 10.5 3"/>
                                            </svg>
                                            {t($locale, copiedKey === copyKey ? 'chatInspector.copied' : 'chatInspector.copy')}
                                        </button>
                                    </div>
                                    {#if summary}<pre class="tool-summary" hidden={input}>{summary}</pre>{/if}
                                    {#if formattedArgs}<pre class="interactive-args" hidden={!input}>{formattedArgs}</pre>{/if}
                                </div>
                            {/if}
                        </details>
                    {/each}
                </div>
            </div>
            {/if}
        {/each}
    </div>
{/snippet}

{#if embedded}
    {@render toolCallsTimeline()}
{:else}
<div class="tool-history" data-live={activeLive ? 'true' : 'false'} data-open={expanded ? 'true' : 'false'}>
    <button
        type="button"
        class="tool-history-heading"
        aria-expanded={expanded}
        onclick={() => { expanded = !expanded; }}
    >
        {#if activeLive}
            <span class="exec-live-dot" aria-hidden="true"></span>
            <span class="exec-narrative">{liveHeading}</span>
            {#if elapsedText}
                <span class="exec-meta">· {elapsedText}</span>
            {/if}
            {#if activeTarget}
                <span class="exec-target-pill" title={activeTarget}>{activeTarget}</span>
            {/if}
        {:else}
            <span class="exec-title">{completedSummary}</span>
            {#if elapsedText}
                <span class="exec-meta">· {elapsedText}</span>
            {/if}
        {/if}
        <svg class="disclosure-chevron" viewBox="0 0 16 16" aria-hidden="true">
            <path d="M4 6l4 4 4-4" />
        </svg>
    </button>
    <div class="tool-calls-collapse" data-open={expanded ? 'true' : 'false'} inert={!expanded}>
        {@render toolCallsTimeline()}
    </div>
</div>
{/if}

<style>
    .tool-history-heading {
        list-style: none;
        display: flex;
        align-items: center;
        gap: 6px;
        min-width: 0;
        height: 36px;
        min-height: 36px;
        box-sizing: border-box;
        overflow: hidden;
        cursor: pointer;
        color: var(--muted);
        font-size: 13px;
        line-height: 20px;
        padding: 0;
        width: 100%;
        background: transparent;
        border: 0;
        text-align: left;
    }
    .tool-history-heading .disclosure-chevron {
        margin-inline-start: auto;
        transition: transform 200ms cubic-bezier(0.25, 0.1, 0.25, 1), opacity 180ms ease;
    }
    .tool-history[data-open='true'] > .tool-history-heading .disclosure-chevron {
        transform: rotate(180deg);
        opacity: 0.9;
    }
    .tool-calls-collapse {
        display: grid;
        grid-template-rows: 0fr;
        opacity: 0;
        transition: grid-template-rows 220ms cubic-bezier(0.25, 0.1, 0.25, 1), opacity 180ms ease;
    }
    .tool-calls-collapse[data-open='true'] {
        grid-template-rows: 1fr;
        opacity: 1;
    }
    .tool-calls-collapse > .tool-calls {
        overflow: hidden;
    }
    .exec-live-dot {
        width: 8px;
        height: 8px;
        border-radius: 50%;
        flex: none;
        background: var(--info);
        box-shadow: 0 0 0 3px color-mix(in srgb, var(--info) 22%, transparent);
        animation: exec-pulse 1.6s ease-in-out infinite;
    }
    @keyframes exec-pulse {
        0%, 100% {
            opacity: 1;
            transform: scale(1);
        }
        50% {
            opacity: 0.55;
            transform: scale(0.85);
        }
    }
    .exec-narrative {
        font-weight: 550;
        color: var(--content);
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        flex: 0 1 auto;
        line-height: 20px;
    }
    .exec-title {
        font-weight: 550;
        color: var(--content);
        white-space: nowrap;
        flex: none;
    }
    .exec-meta {
        font-size: 12px;
        color: var(--muted);
        font-variant-numeric: tabular-nums;
        white-space: nowrap;
        flex: none;
    }
    .exec-target-pill {
        max-width: 240px;
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        padding: 1px 8px;
        border-radius: 999px;
        border: 1px solid var(--hairline);
        background: var(--surface-subtle);
        font-family: var(--font-code, monospace);
        font-size: 11px;
        line-height: 18px;
        max-height: 22px;
        box-sizing: border-box;
        color: var(--muted);
    }
    .tool-compaction-group {
        display: flex;
        flex-direction: column;
        gap: 6px;
    }
    .tool-compaction-row {
        display: flex;
        align-items: center;
        gap: 8px;
        min-width: 0;
        padding: 6px 10px;
        border-radius: 10px;
        border: 1px solid var(--hairline);
        background: var(--surface-subtle);
        font-size: 12px;
        color: var(--muted);
    }
    .tool-compaction-pill {
        display: inline-flex;
        align-items: center;
        gap: 6px;
        flex: none;
        font-weight: 550;
        color: var(--content);
        white-space: nowrap;
    }
    .tool-compaction-dot {
        width: 6px;
        height: 6px;
        border-radius: 50%;
        flex: none;
        background: var(--info);
        opacity: 0.85;
    }
    .tool-compaction-summary {
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        color: var(--muted);
        font-size: 11.5px;
    }
    .tool-calls {
        display: flex;
        flex-direction: column;
        gap: 0;
        padding-block: 2px 6px;
    }
    .tool-calls.embedded {
        padding-block: 2px 4px;
    }
    .tool-calls.embedded.with-reasoning-gap {
        margin-top: 8px;
    }
    .tool-stage-group {
        display: flex;
        flex-direction: column;
        gap: 6px;
    }
    .tool-stage-header {
        display: flex;
        align-items: center;
        gap: 6px;
        font-size: 11.5px;
        font-weight: 600;
        color: var(--muted);
        padding-inline: 2px;
    }
    .tool-stage-dot {
        width: 6px;
        height: 6px;
        border-radius: 50%;
        flex: none;
        background: var(--outline);
        opacity: 0.75;
    }
    .tool-stage-dot.running {
        background: var(--info);
        opacity: 1;
    }
    .tool-stage-count {
        font-weight: 500;
        font-variant-numeric: tabular-nums;
        opacity: 0.8;
    }
    .tool-stage-list, .tool-stage-group, .tool-history {
        min-width: 0;
    }
    .tool-stage-header { margin-top: 8px; }
    .tool-card {
        --tool-inset: 2px;
        --tool-end: 5px;
        --tool-icon: 17px;
        --tool-gap: 8px;
        --tool-body-inset: 8px;
        --tool-after: 6px;
        --state-color: var(--muted);
        position: relative;
        min-width: 0;
        font-size: 13px;
    }
    .tool-card[data-status='failed'] { --state-color: var(--danger); }
    .tool-card[data-status='completed'] { --state-color: var(--success); }
    .tool-card[data-status='running'] { --state-color: var(--info); }
    .tool-card[open]::before {
        content: '';
        position: absolute;
        inset-block: 33px var(--tool-after);
        inset-inline-start: calc(var(--tool-inset) + (var(--tool-icon) - 1px) / 2);
        width: 1px;
        background: var(--hairline);
    }
    .status-mark {
        width: var(--tool-icon);
        height: var(--tool-icon);
        flex: none;
        fill: none;
        stroke: var(--state-color);
        stroke-width: 1.8;
        stroke-linecap: round;
        stroke-linejoin: round;
    }
    .tool-card[data-status='running'] .status-mark {
        stroke-dasharray: 27 11;
        animation: tool-turn 900ms linear infinite;
    }
    @keyframes tool-turn { to { transform: rotate(1turn); } }
    .subagent-tool-card .tool-name { color: var(--info); }
    .tool-card summary {
        list-style: none;
        cursor: pointer;
        color: var(--muted);
        display: flex;
        align-items: center;
        gap: var(--tool-gap);
        min-height: 39px;
        padding-inline: var(--tool-inset) var(--tool-end);
        border-radius: 8px;
        font-size: 13px;
    }
    .tool-card summary::-webkit-details-marker {
        display: none;
    }
    .disclosure-chevron {
        width: 14px;
        height: 14px;
        flex: none;
        fill: none;
        stroke: currentColor;
        stroke-width: 1.9;
        stroke-linecap: round;
        stroke-linejoin: round;
        opacity: 0.65;
        transform-origin: 50% 50%;
        transition: transform 140ms ease, opacity 140ms ease;
    }
    .tool-card[open] > summary .disclosure-chevron {
        transform: rotate(180deg);
        opacity: 0.9;
    }
    .tool-card summary:hover { background: var(--surface-subtle); }
    .tool-detail-section {
        margin-block: 0 var(--tool-after);
        margin-inline: calc(var(--tool-inset) + var(--tool-icon) + var(--tool-gap)) var(--tool-end);
        min-width: 0;
        background: var(--surface-subtle);
        border-radius: 10px;
        padding: 0 12px var(--tool-body-inset);
    }
    .tool-detail-head {
        display: flex;
        align-items: center;
        gap: 14px;
        flex-wrap: wrap;
        row-gap: 0;
        border-bottom: 1px solid var(--hairline);
    }
    .tool-detail-head button, .tool-detail-label {
        display: inline-flex;
        align-items: center;
        gap: 5px;
        padding: 0;
        min-height: 34px;
        border: 0;
        border-radius: 0;
        background: transparent;
        color: var(--muted);
        font: inherit;
        font-size: 12px;
    }
    .tool-detail-head button { cursor: pointer; }
    .tool-detail-head button:hover, .tool-switch[aria-pressed='true'], .tool-detail-label {
        color: var(--content);
    }
    .tool-switch[aria-pressed='true'] {
        font-weight: 600;
        box-shadow: inset 0 -2px currentColor;
    }
    .tool-copy-btn { margin-inline-start: auto; }
    .tool-copy-btn svg { width: 14px; height: 14px; stroke: currentColor; fill: none; stroke-width: 1.4; }
    .tool-detail-section pre {
        margin: var(--tool-body-inset) 0 0;
        white-space: pre-wrap;
        overflow-wrap: anywhere;
        font: 12px/1.6 var(--font-code, monospace);
        color: var(--content);
        max-height: min(32dvh, 240px);
        overflow-y: auto;
        overscroll-behavior: contain;
        tab-size: 2;
    }
    .tool-detail-section pre[hidden] { display: none; }
    .tool-card[data-status='failed'] .tool-summary { color: color-mix(in srgb, var(--danger) 72%, var(--content)); }
    .tool-name { font-weight: 550; color: var(--content); overflow-wrap: anywhere; }
    .tool-inline-preview {
        flex: 1;
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        font-size: 12px;
        color: var(--muted);
    }
    .tool-duration, .tool-status {
        font-size: 11.5px;
        font-variant-numeric: tabular-nums;
        flex: none;
    }
    .tool-duration, .tool-name + .tool-status { margin-inline-start: auto; }
    .tool-status { color: var(--state-color); font-weight: 500; }
    @supports (interpolate-size: allow-keywords) {
        .tool-history, .tool-card { interpolate-size: allow-keywords; }
        .tool-history::details-content, .tool-card::details-content {
            height: 0;
            overflow: clip;
            opacity: 0;
            transition: height 220ms ease, opacity 180ms ease, content-visibility 220ms allow-discrete;
        }
        .tool-card[open]::details-content {
            height: auto;
            opacity: 1;
        }
    }
    @media (max-width: 600px) {
        .tool-card { --tool-gap: 6px; }
        .tool-card summary { min-height: 44px; }
        .tool-detail-section { padding-inline: 10px; }
        .tool-detail-head { gap: 0 10px; }
        .tool-detail-head button { min-height: 40px; }
    }
    @media (prefers-reduced-motion: reduce) {
        .tool-history::details-content, .tool-card::details-content, .disclosure-chevron { transition: none; }
        .tool-card[data-status='running'] .status-mark { animation: none; }
    }
</style>
