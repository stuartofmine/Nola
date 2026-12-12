<script lang="ts">
    import { onDestroy } from 'svelte';
    import { locale, localizedToolName, t } from '../../lib/i18n';
    import { formatToolArguments, formatToolInlinePreview } from '../../lib/chatHelpers';
    import { copyTextToClipboard } from '../../lib/clipboard';
    import {
        computeExecutionElapsedMs,
        formatConcreteToolTitle,
        formatElapsedDuration,
        groupToolCallsByStage,
        resolveActiveStage,
        resolveAnchorToolCall,
        summarizeStageCounts,
    } from '../../lib/executionStages';
    import { pushToast } from '../../lib/toast';
    import type { V2ToolCall } from '../../lib/v2Chat';

    let {
        toolCalls,
        isLive = false,
        hasContent = false,
        stage = null,
        stageDetail = null,
        stepCount = null,
        startedAtMs = null,
        updatedAtMs = null,
    }: {
        toolCalls: V2ToolCall[];
        isLive?: boolean;
        hasContent?: boolean;
        stage?: string | null;
        stageDetail?: string | null;
        stepCount?: number | null;
        startedAtMs?: number | null;
        updatedAtMs?: number | null;
    } = $props();

    const runningTools = $derived(toolCalls.filter(tc => tc.status === 'running'));
    const activeLive = $derived(isLive || runningTools.length > 0);
    const activeStage = $derived(resolveActiveStage(toolCalls, stage, hasContent));
    const stageGroups = $derived(groupToolCallsByStage(toolCalls));
    const stageCounts = $derived(summarizeStageCounts(toolCalls, 3));
    const totalSteps = $derived(
        typeof stepCount === 'number' && stepCount > 0
            ? Math.max(stepCount, toolCalls.length)
            : toolCalls.length,
    );

    let nowMs = $state(Date.now());
    $effect(() => {
        if (!activeLive) return;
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

    const liveHeading = $derived(t($locale, `chatPage.execStageLive_${activeStage}`));

    const activeTarget = $derived.by(() => {
        if (activeStage === 'draftingReply') return '';
        const anchor = resolveAnchorToolCall(toolCalls);
        if (!anchor) return '';
        const preview = formatToolInlinePreview(anchor, '') || localizedToolName($locale, anchor.name);
        return preview;
    });

    const completedStageClauses = $derived(
        stageCounts.map(item =>
            t($locale, `chatPage.execStageDone_${item.stage}`, { count: item.count }),
        ),
    );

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

    onDestroy(() => {
        clearTimeout(copyTimer);
    });
</script>

<details class="tool-history" data-live={activeLive ? 'true' : 'false'}>
    <summary class="tool-history-heading">
        {#if activeLive}
            <span class="exec-live-dot" aria-hidden="true"></span>
            <span class="exec-narrative">{liveHeading}</span>
            {#if totalSteps > 0}
                <span class="exec-meta">· {t($locale, 'chatPage.execSteps', { count: totalSteps })}</span>
            {/if}
            {#if elapsedText}
                <span class="exec-meta">· {elapsedText}</span>
            {/if}
            {#if activeTarget}
                <span class="exec-target-pill" title={activeTarget}>{activeTarget}</span>
            {/if}
        {:else}
            <span class="exec-title">{t($locale, 'chatPage.execProcess')}</span>
            {#if completedStageClauses.length > 0}
                <span class="exec-summary-clauses">· {completedStageClauses.join(' · ')}</span>
            {:else if totalSteps > 0}
                <span class="exec-meta">· {t($locale, 'chatPage.execSteps', { count: totalSteps })}</span>
            {/if}
            {#if elapsedText}
                <span class="exec-meta">· {elapsedText}</span>
            {/if}
        {/if}
        <svg class="disclosure-chevron" viewBox="0 0 16 16" aria-hidden="true">
            <path d="M4 6l4 4 4-4" />
        </svg>
    </summary>
    <div class="tool-calls">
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
                <div class="tool-stage-header">
                    <span class="tool-stage-dot" class:running={group.runningCount > 0} aria-hidden="true"></span>
                    <span class="tool-stage-label">{t($locale, `chatPage.execStageGroup_${group.stage}`)}</span>
                    <span class="tool-stage-count">({group.calls.length})</span>
                </div>
                <div class="tool-stage-list">
                    {#each group.calls as tc (tc.callId)}
                        {@const createConflict = tc.name === 'write_file' && tc.status === 'failed' && tc.summary?.startsWith('already_exists:')}
                        {@const summary = createConflict ? t($locale, 'chatPage.existingFileKept') : (tc.summary ?? '').trim()}
                        {@const inlinePreview = formatConcreteToolTitle(tc, $locale) || formatToolInlinePreview(tc, createConflict ? '' : summary)}
                        {@const formattedArgs = formatToolArguments(tc.arguments)}
                        {@const isSubagentTool = tc.name === 'spawn_agent' || tc.name === 'delegate_expert' || tc.name === 'task_control'}
                        {@const callDuration = tc.startedAtMs && tc.finishedAtMs && tc.finishedAtMs > tc.startedAtMs ? formatElapsedDuration(tc.finishedAtMs - tc.startedAtMs) : ''}
                        <details
                            class="tool-card"
                            class:subagent-tool-card={isSubagentTool}
                            data-status={tc.status}
                            data-call-id={tc.callId}
                            data-tool-name={tc.name}
                        >
                            <summary>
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
                            {#if formattedArgs}
                                {@const inputKey = `${tc.callId}:in`}
                                <div class="tool-detail-section">
                                    <div class="tool-detail-head">
                                        <span class="tool-detail-label">{t($locale, 'chatPage.toolInput')}</span>
                                        <button
                                            type="button"
                                            class="tool-copy-btn"
                                            onclick={() => void copyToolPayload(inputKey, formattedArgs)}
                                        >
                                            {t($locale, copiedKey === inputKey ? 'chatInspector.copied' : 'chatInspector.copy')}
                                        </button>
                                    </div>
                                    <pre class="interactive-args">{formattedArgs}</pre>
                                </div>
                            {/if}
                            {#if summary}
                                {@const outputKey = `${tc.callId}:out`}
                                <div class="tool-detail-section">
                                    <div class="tool-detail-head">
                                        <span class="tool-detail-label">{t($locale, 'chatPage.toolPreview')}</span>
                                        <button
                                            type="button"
                                            class="tool-copy-btn"
                                            onclick={() => void copyToolPayload(outputKey, summary)}
                                        >
                                            {t($locale, copiedKey === outputKey ? 'chatInspector.copied' : 'chatInspector.copy')}
                                        </button>
                                    </div>
                                    <pre class="tool-summary">{summary}</pre>
                                </div>
                            {/if}
                        </details>
                    {/each}
                </div>
            </div>
            {/if}
        {/each}
    </div>
</details>

<style>
    details.tool-history > summary,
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
        padding-block: 0;
    }
    .tool-history-heading::-webkit-details-marker {
        display: none;
    }
    .tool-history-heading .disclosure-chevron {
        margin-inline-start: auto;
    }
    .tool-history[open] > .tool-history-heading .disclosure-chevron {
        transform: rotate(180deg);
        opacity: 0.9;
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
    .exec-summary-clauses {
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        color: var(--muted);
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
        gap: 10px;
        padding-top: 2px;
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
    .tool-stage-list {
        display: flex;
        flex-direction: column;
        gap: 6px;
        padding-inline-start: 10px;
        border-inline-start: 1.5px solid var(--hairline);
        margin-inline-start: 4px;
    }
    .tool-card {
        border: 1px solid var(--hairline);
        border-radius: 13px;
        padding: 6px 12px;
        background: var(--surface-subtle);
        font-size: 13px;
    }
    .subagent-tool-card {
        border-inline-start: 3px solid var(--info);
        background: color-mix(in srgb, var(--info) 6%, var(--surface-subtle));
    }
    .tool-card summary {
        list-style: none;
        cursor: pointer;
        color: var(--muted);
        display: flex;
        align-items: center;
        gap: 8px;
        min-height: 28px;
        padding-block: 2px;
        font-size: 12px;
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
    .tool-summary,
    .interactive-args {
        margin: 8px 0 2px;
        white-space: pre-wrap;
        overflow-wrap: anywhere;
        font-size: 12px;
        color: var(--muted);
        max-height: 240px;
        overflow-y: auto;
        overscroll-behavior: contain;
    }
    .tool-detail-section {
        margin-top: 6px;
    }
    .tool-detail-head {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 8px;
        margin-bottom: 2px;
    }
    .tool-detail-label {
        display: block;
        font-size: 11px;
        font-weight: 600;
        color: var(--muted);
    }
    .tool-copy-btn {
        min-height: 24px;
        min-width: 0;
        padding: 2px 8px;
        border-radius: 6px;
        border: 1px solid var(--hairline);
        background: transparent;
        color: var(--muted);
        font-size: 11px;
        cursor: pointer;
    }
    .tool-copy-btn:hover {
        color: var(--content);
        background: var(--composer-pill-hover-bg);
    }
    .tool-name {
        overflow-wrap: anywhere;
        font-weight: 550;
        color: var(--content);
        min-width: 0;
    }
    .tool-inline-preview {
        flex: 1;
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        font-family: var(--font-code, monospace);
        font-size: 11.5px;
        color: var(--muted);
        opacity: 0.88;
    }
    .tool-card[open] .tool-inline-preview {
        opacity: 0.6;
    }
    .tool-duration {
        font-size: 11px;
        color: var(--muted);
        font-variant-numeric: tabular-nums;
        flex: none;
    }
    .tool-status {
        display: inline-flex;
        align-items: center;
        margin-inline-start: auto;
        padding: 1px 8px;
        border-radius: 999px;
        border: 1px solid var(--border);
        background: var(--surface);
        color: var(--muted);
        font-size: 11px;
        font-weight: 600;
        line-height: 1.45;
        flex: none;
    }
    .tool-card[data-status='running'] .tool-status {
        color: var(--info);
        border-color: color-mix(in srgb, var(--info) 40%, var(--border));
        background: color-mix(in srgb, var(--info) 12%, transparent);
    }
    .tool-card[data-status='completed'] .tool-status {
        color: var(--success);
        border-color: color-mix(in srgb, var(--success) 40%, var(--border));
        background: color-mix(in srgb, var(--success) 12%, transparent);
    }
    .tool-card[data-status='failed'] .tool-status,
    .tool-card[data-status='error'] .tool-status {
        color: var(--danger);
        border-color: color-mix(in srgb, var(--danger) 40%, var(--border));
        background: color-mix(in srgb, var(--danger) 12%, transparent);
    }
</style>
