<script lang="ts">
    import { onDestroy, untrack } from 'svelte';
    import { SvelteMap } from 'svelte/reactivity';
    import { formatToolArguments, formatToolInlinePreview } from '../../lib/chatHelpers';
    import { copyTextToClipboard } from '../../lib/clipboard';
    import { classifyToolCallStage, formatElapsedDuration, toolCommand } from '../../lib/executionStages';
    import { locale, localizedToolName, t } from '../../lib/i18n';
    import { localizedToolSummary } from '../../lib/toolSummary';
    import { pushToast } from '../../lib/toast';
    import type { V2ToolCall } from '../../lib/v2Chat';

    let { toolCalls, singleCall, onreveal }: {
        toolCalls: V2ToolCall[];
        singleCall?: V2ToolCall;
        onreveal: (trigger: HTMLElement) => void;
    } = $props();
    const labels = { command: 'chatPage.toolCommand', out: 'chatPage.toolOutputSummary', in: 'chatPage.toolInput' };
    const statusLabels = {
        running: 'chatPage.toolRunning', failed: 'chatPage.toolFailed', completed: 'chatPage.toolCompleted',
        cancelled: 'chatPage.toolCancelled', unknown: 'chatPage.toolUnreported',
    };
    type Pane = keyof typeof labels;
    // Opening a single call is already an explicit disclosure. Keep its keyed DOM
    // and pane when more calls arrive. Never auto-open calls added to an open history.
    const selected = new SvelteMap<string, Pane | 'auto'>();
    const directId = untrack(() => {
        const call = singleCall;
        if (!call) return undefined;
        selected.set(call.callId, initialPane(call));
        return call.callId;
    });

    // Keep the input a reader opened while the tool was running, even when
    // a result or error arrives. A fresh disclosure can prefer the result.
    function initialPane(tc: V2ToolCall): Pane | 'auto' {
        if (tc.status !== 'running') return 'auto';
        return toolDetails(tc, toolCommand(tc), '').available[0] ?? 'auto';
    }
    let copiedKey = $state<string | null>(null);
    let copyTimer: ReturnType<typeof setTimeout> | undefined;
    async function copyToolPayload(key: string, text: string) {
        if (!(await copyTextToClipboard(text))) { pushToast(t($locale, 'chatPage.copyFailed'), 'error'); return; }
        clearTimeout(copyTimer);
        copiedKey = key;
        copyTimer = setTimeout(() => { if (copiedKey === key) copiedKey = null; }, 1800);
    }
    onDestroy(() => clearTimeout(copyTimer));

    // Keep the copy action scoped to the command. A short description is
    // prose, while cwd, env and other execution options need the full input.
    function toolDetails(tc: V2ToolCall, command: string, summary: string) {
        const available: Pane[] = [];
        if (command) available.push('command');
        if (summary) available.push('out');
        const args = tc.arguments;
        let note = '';
        if (args && typeof args === 'object') {
            const fields = args as Record<string, unknown>;
            const keys = Object.keys(fields);
            if (command && keys.length === 2 && typeof fields.description === 'string'
                && fields.description.length <= 1024 && new TextEncoder().encode(fields.description).length <= 1024) {
                note = fields.description;
            } else if (keys.length && (!command || keys.length > 1)) {
                available.push('in');
            }
        } else if (args != null && args !== '') {
            available.push('in');
        }
        return { available, note };
    }
</script>

<div class="tool-calls">
    {#each toolCalls as tc (tc.callId)}
        {@const stage = classifyToolCallStage(tc)}
        {@const createConflict = tc.name === 'write_file' && tc.status === 'failed' && tc.summary?.startsWith('already_exists:')}
        {@const skillDisabled = tc.name === 'skill_load' && tc.status === 'failed' && tc.summary?.startsWith('skill_disabled:')}
        {@const summary = createConflict ? t($locale, 'chatPage.existingFileKept') : skillDisabled ? t($locale, 'chatPage.skillDisabled') : localizedToolSummary($locale, tc.name, tc.summary ?? '').trim()}
        {#if stage === 'compacting'}
            <div class="tool-compaction-row" data-stage={stage} data-status={tc.status} data-call-id={tc.callId}>
                <span class="tool-compaction-pill"><span class="tool-compaction-dot" aria-hidden="true"></span><span>{t($locale, 'chatPage.compactionRecord')}</span></span>
                {#if summary && summary !== t($locale, 'chatPage.compactionRecord')}<span class="tool-compaction-summary" title={summary}>{summary}</span>{/if}
            </div>
        {:else}
            {@const command = toolCommand(tc)}
            {@const preview = formatToolInlinePreview(tc)}
            {@const duration = tc.startedAtMs && tc.finishedAtMs ? formatElapsedDuration(tc.finishedAtMs - tc.startedAtMs, $locale) : ''}
            {@const pane = selected.get(tc.callId)}
            {@const direct = !!pane && tc.callId === singleCall?.callId && tc.callId === directId}
            <details class="tool-card" class:direct data-stage={stage} data-status={tc.status} data-call-id={tc.callId} data-tool-name={tc.name} open={!!pane}
                ontoggle={event => {
                    if (!event.currentTarget.open) selected.delete(tc.callId);
                    else if (!pane) {
                        selected.set(tc.callId, initialPane(tc));
                        onreveal(event.currentTarget);
                    }
                }}>
                <summary hidden={direct}>
                    <svg class="status-mark" viewBox="0 0 20 20" aria-hidden="true">{#if tc.status === 'completed'}<path d="m4 10 4 4 8-9" />{:else if tc.status === 'failed'}<circle cx="10" cy="10" r="7.5" /><path d="M10 6v5m0 3v.1" />{:else if tc.status === 'cancelled'}<circle cx="10" cy="10" r="7.5" /><path d="M6 10h8" />{:else}<circle cx="10" cy="10" r="6" />{/if}</svg>
                    <span class="tool-name" title={tc.name}>{localizedToolName($locale, tc.name)}</span>
                    {#if preview}<span class="tool-inline-preview" class:command={!!command} title={preview}>{preview}</span>{/if}
                    {#if duration}<span class="tool-duration">{duration}</span>{/if}
                    <span class="tool-status">{t($locale, statusLabels[tc.status])}</span>
                    <svg class="nola-chevron disclosure-chevron" viewBox="0 0 16 16" aria-hidden="true"><path d="M4 6l4 4 4-4" /></svg>
                </summary>
                {#if pane}
                    {@const { available, note } = toolDetails(tc, command, summary)}
                    {@const active = pane !== 'auto' && available.includes(pane) ? pane : tc.status === 'failed' && summary ? 'out' : available[0]}
                    {@const text = active === 'command' ? command : active === 'in' ? formatToolArguments(tc.arguments) : summary}
                    {@const copyKey = tc.callId + ':' + active}
                    {#if text}
                        <div class="tool-detail-section">
                            <div class="tool-detail-head">
                                {#each available as value (value)}
                                    {#if available.length > 1}
                                        <button type="button" class="tool-switch" data-pane={value} title={t($locale, labels[value])} aria-pressed={active === value} onclick={event => {
                                            selected.set(tc.callId, value);
                                            onreveal(event.currentTarget);
                                        }}>{t($locale, labels[value])}</button>
                                    {:else}
                                        <span class="tool-detail-label">{t($locale, labels[value])}</span>
                                    {/if}
                                {/each}
                                <button type="button" class="tool-copy-btn" class:copied={copiedKey === copyKey}
                                    aria-label={t($locale, copiedKey === copyKey ? 'chatInspector.copied' : 'chatInspector.copy')}
                                    title={t($locale, copiedKey === copyKey ? 'chatInspector.copied' : 'chatInspector.copy')}
                                    onclick={() => void copyToolPayload(copyKey, text)}>
                                    <svg viewBox="0 0 24 24" aria-hidden="true">{#if copiedKey === copyKey}<path d="M20 6 9 17l-5-5" />{:else}<rect x="9" y="9" width="13" height="13" rx="2" /><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" />{/if}</svg>
                                </button>
                            </div>
                            <pre role="region" aria-label={t($locale, labels[active])} class:tool-summary={active === 'out'} class:interactive-args={active === 'in'} class:tool-command={active === 'command'}>{text}</pre>
                            {#if active === 'command' && note}<p class="command-note">{note}</p>{/if}
                        </div>
                    {:else}
                        <span class="tool-detail-label">{t($locale, tc.status === 'running' ? 'chatPage.toolPending' : 'chatPage.toolUnreported')}</span>
                    {/if}
                {/if}
            </details>
        {/if}
    {/each}
</div>

<style>
    .tool-card[open] > summary .disclosure-chevron { transform: rotate(180deg); }
    .disclosure-chevron { flex: none; width: 14px; height: 14px; color: var(--muted); }
    .tool-inline-preview.command { font-family: var(--font-code, monospace); }

    .tool-compaction-row { display: flex; align-items: center; gap: 8px; min-width: 0; padding: 6px 10px; border-radius: 10px; border: 1px solid var(--hairline); background: var(--surface-subtle); font-size: 12px; color: var(--muted); }
    .tool-compaction-pill { display: inline-flex; align-items: center; gap: 6px; flex: none; font-weight: 550; color: var(--content); white-space: nowrap; }
    .tool-compaction-dot { width: 6px; height: 6px; border-radius: 50%; flex: none; background: var(--info); opacity: 0.85; }
    .tool-compaction-summary { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--muted); font-size: 11.5px; }
    .tool-calls { display: flex; flex-direction: column; gap: 0; padding-block: 2px 6px; }
    .tool-card { --tool-inset: 2px; --tool-end: 5px; --tool-icon: 17px; --tool-gap: 8px; --tool-body-inset: 8px; --tool-after: 6px; --state-color: var(--content); position: relative; min-width: 0; font-size: var(--text-tool, 0.8125rem); line-height: 1.385; }
    .tool-card[data-status='failed'] { --state-color: var(--danger); } .tool-card[data-status='completed'] { --state-color: var(--success); } .tool-card[data-status='running'] { --state-color: var(--info); }
    .tool-card[open]:not(.direct)::before { content: ''; position: absolute; inset-block: 33px var(--tool-after); inset-inline-start: calc(var(--tool-inset) + (var(--tool-icon) - 1px) / 2); width: 1px; background: var(--hairline); }
    .tool-card > summary[hidden], .tool-calls:empty { display: none; }
    .status-mark { width: var(--tool-icon); height: var(--tool-icon); flex: none; fill: none; stroke: var(--state-color); stroke-width: 1.8; stroke-linecap: round; stroke-linejoin: round; }
    .tool-card[data-status='running'] .status-mark { stroke-dasharray: 27 11; animation: tool-turn 900ms linear infinite; }
    @keyframes tool-turn { to { transform: rotate(1turn); } }
    .tool-card summary { width: 100%; list-style: none; cursor: pointer; color: var(--muted); display: flex; align-items: center; gap: var(--tool-gap); min-height: 39px; padding-inline: var(--tool-inset) var(--tool-end); border-radius: 8px; font-size: var(--text-tool, 0.8125rem); line-height: 1.385; }
    .tool-card summary::-webkit-details-marker { display: none; } .tool-card summary:hover { background: var(--surface-subtle); }
    .tool-detail-section { margin-block: 0 var(--tool-after); margin-inline: calc(var(--tool-inset) + var(--tool-icon) + var(--tool-gap)) var(--tool-end); min-width: 0; background: var(--surface-subtle); border-radius: 10px; padding: 0 12px var(--tool-body-inset); }
    .tool-detail-head { display: flex; align-items: center; gap: 14px; border-bottom: 1px solid var(--hairline); }
    .tool-detail-head button, .tool-detail-label { display: inline-flex; align-items: center; gap: 5px; padding: 0; min-height: 34px; border: 0; border-radius: 0; background: transparent; color: var(--muted); font: inherit; font-size: 13px; }
    .tool-detail-head button { cursor: pointer; box-shadow: none; color: var(--content); } .tool-detail-head button:hover, .tool-switch[aria-pressed='true'], .tool-detail-label { color: var(--content); }
    .tool-switch[aria-pressed='true'] { font-weight: 600; box-shadow: inset 0 -2px currentColor; }
    .tool-detail-head .tool-copy-btn { margin-inline-start: auto; justify-content: center; width: 30px; min-width: 30px; border-radius: 7px; transition: background-color 140ms ease, color 140ms ease; }
    .tool-copy-btn:hover, .tool-copy-btn:focus-visible { background: var(--composer-pill-hover-bg); }
    .tool-copy-btn.copied { color: var(--success); }
    .tool-copy-btn svg { width: 15px; height: 15px; stroke: currentColor; fill: none; stroke-width: 1.85; stroke-linecap: round; stroke-linejoin: round; }
    @media (pointer: coarse), (max-width: 760px) { .tool-detail-head .tool-copy-btn { width: 44px; min-width: 44px; } }
    .tool-detail-section pre { margin: var(--tool-body-inset) 0 0; white-space: pre-wrap; overflow-wrap: anywhere; font: 13px/1.6 var(--font-code, monospace); color: var(--content); max-height: min(32dvh, 240px); overflow-y: auto; overscroll-behavior: contain; tab-size: 2; }
    .direct .tool-detail-section { margin-inline: 0; }
    .tool-detail-head .tool-switch { display: block; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .tool-detail-head .tool-detail-label { font-weight: 600; }
    .command-note { margin: 6px 0 0; font-size: 13px; color: var(--content); line-height: 1.5; white-space: pre-wrap; overflow-wrap: anywhere; }
    .tool-card[data-status='failed'] .tool-summary { color: color-mix(in srgb, var(--danger) 72%, var(--content)); }
    .tool-name { max-width: 38%; font-weight: 550; color: var(--content); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
    .tool-inline-preview { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 13px; line-height: 1.35; color: var(--content); }
    .tool-duration, .tool-status { font-size: 13px; font-variant-numeric: tabular-nums; flex: none; }
    .tool-duration, .tool-name + .tool-status { margin-inline-start: auto; } .tool-status { color: var(--state-color); font-weight: 500; }
    .tool-detail-section { animation: reveal-detail 140ms ease-out; }
    @keyframes reveal-detail { from { opacity: 0; } }
    @media (pointer: coarse), (max-width: 760px) { .tool-card { --tool-gap: 6px; } .tool-card summary { min-height: 44px; } .tool-detail-section { padding-inline: 10px; } .tool-detail-head { gap: 0 10px; } .tool-detail-head button { min-height: 44px; } .tool-duration { display: none; } }
</style>
