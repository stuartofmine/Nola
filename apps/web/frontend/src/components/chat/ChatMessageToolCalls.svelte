<script lang="ts">
    import { onDestroy } from 'svelte';
    import { locale, localizedToolName, t } from '../../lib/i18n';
    import { formatToolArguments, formatToolInlinePreview } from '../../lib/chatHelpers';
    import { copyTextToClipboard } from '../../lib/clipboard';
    import { pushToast } from '../../lib/toast';
    import type { V2ToolCall } from '../../lib/v2Chat';

    let {
        toolCalls,
    }: {
        toolCalls: V2ToolCall[];
    } = $props();

    const runningTools = $derived(toolCalls.filter(tc => tc.status === 'running'));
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

<details class="tool-history">
    <summary class="tool-history-heading">
        <span>{t($locale, 'chatPage.toolHistory', { count: toolCalls.length })}</span>
        {#if runningTools.length}
            <span class="tool-current">{localizedToolName($locale, runningTools[runningTools.length - 1].name)} · {t($locale, 'chatPage.toolRunning')}</span>
        {/if}
        <svg class="disclosure-chevron" viewBox="0 0 16 16" aria-hidden="true">
            <path d="M4 6l4 4 4-4" />
        </svg>
    </summary>
    <div class="tool-calls">
        {#each toolCalls as tc (tc.callId)}
            {@const createConflict = tc.name === 'write_file' && tc.status === 'failed' && tc.summary?.startsWith('already_exists:')}
            {@const summary = createConflict ? t($locale, 'chatPage.existingFileKept') : (tc.summary ?? '').trim()}
            {@const inlinePreview = formatToolInlinePreview(tc, createConflict ? '' : summary)}
            {@const formattedArgs = formatToolArguments(tc.arguments)}
            {@const isSubagentTool = tc.name === 'spawn_agent' || tc.name === 'delegate_expert' || tc.name === 'task_control'}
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
</details>

<style>
    .tool-history-heading {
        list-style: none;
        display: flex;
        align-items: center;
        gap: 6px;
        min-width: 0;
        cursor: pointer;
        color: var(--muted);
        font-size: 13px;
        line-height: 1.5;
        padding-block: 8px;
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
    .tool-current {
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }
    .tool-calls {
        display: flex;
        flex-direction: column;
        gap: 8px;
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
