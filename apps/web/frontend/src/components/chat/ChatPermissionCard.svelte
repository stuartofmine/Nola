<script lang="ts">
    import { locale, localizedToolName, t } from '../../lib/i18n';
    import { formatPermissionReason, repeatsPermissionTitle } from '../../lib/chatHelpers';
    import { classifyToolStage, commandNote, commandPayload } from '../../lib/executionStages';
    import ToolPayloadCopy from './ToolPayloadCopy.svelte';
    import type {
        formatPermissionSummary,
        V2PermissionPrompt,
        V2PermissionResolution,
    } from '../../lib/v2Chat';

    let {
        prompt,
        summary,
        queueCount,
        submitting,
        ondecision,
    }: {
        prompt: V2PermissionPrompt;
        summary: ReturnType<typeof formatPermissionSummary>;
        queueCount: number;
        submitting: boolean;
        ondecision: (decision: V2PermissionResolution) => void;
    } = $props();

    const isHighRiskPermission = $derived(prompt.riskLevel === 'high');
    const allowSessionGrant = $derived(prompt.allowSessionGrant !== false);
    const suggestedPrefix = $derived(
        typeof prompt.suggestedPrefix === 'string' ? prompt.suggestedPrefix.trim() : '',
    );
    const review = $derived.by(() => {
        const stage = classifyToolStage(prompt.tool);
        if (!['command', 'testing', 'building', 'inspectingDevice'].includes(stage)) return;
        // target_preview is a short label. Approval arguments are the Core's
        // redacted review payload, including anything after character 240.
        const payload = commandPayload(prompt.arguments);
        if (!payload) return;
        const note = commandNote(payload.fields);
        const options = Object.entries(payload.fields).filter(([key]) =>
            key !== 'command' && key !== 'cmd' && !(key === 'description' && note));
        return { command: payload.command, note, options: options.length ? JSON.stringify(Object.fromEntries(options), null, 2) : '' };
    });
    const reason = $derived(formatPermissionReason(prompt, $locale));
    const repeatsTitle = $derived(!!review?.command && !isHighRiskPermission && repeatsPermissionTitle(prompt));
    const effectiveTarget = $derived(review?.command || prompt.targetPreview || summary.target);
</script>

<div
    class="interactive-card permission-card"
    class:is-danger={isHighRiskPermission}
    role="region"
    aria-label={t($locale, 'chatPermission.title')}
>
    <header class="interactive-head">
        <div class="permission-title-row">
            <span
                class="interaction-icon-box"
                class:danger={isHighRiskPermission}
                class:warn={!isHighRiskPermission}
                aria-hidden="true"
            >
                <svg viewBox="0 0 24 24">
                    {#if isHighRiskPermission}
                        <path d="M10.3 3.9L1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z" />
                        <path d="M12 9v4M12 17h.01" />
                    {:else}
                        <path d="M12 3l8 4v5c0 5-3.5 8.5-8 9-4.5-.5-8-4-8-9V7l8-4z" />
                        <path d="M12 9v4M12 16h.01" />
                    {/if}
                </svg>
            </span>
            <strong class="interaction-title">
                {summary.headline && summary.headline !== prompt.tool && summary.headline !== effectiveTarget
                    ? summary.headline
                    : t($locale, 'chatPermission.title')}
            </strong>
            {#if isHighRiskPermission}
                <span class="permission-risk-badge">{t($locale, 'chatPermission.highRisk')}</span>
            {/if}
            <span class="permission-tool-badge" title={prompt.tool}>{localizedToolName($locale, prompt.tool)}</span>
            {#if queueCount > 1}
                <span class="queue-count-badge" aria-label={`1 / ${queueCount}`}>
                    1 / {queueCount} · {t($locale, 'chatInspector.queueMore', { count: queueCount - 1 })}
                </span>
            {/if}
        </div>
        {#if effectiveTarget}
            <div class="permission-target">
                <span class="permission-target-prefix" aria-hidden="true">
                    {review ? '$' : isHighRiskPermission ? '!' : '→'}
                </span>
                <code>{effectiveTarget}</code>
                {#if review}
                    <ToolPayloadCopy text={review.command} />
                {/if}
            </div>
        {/if}
        {#if review?.options}
            <pre class="interactive-args">{review.options}</pre>
        {/if}
        {#if review?.note}
            <p class="permission-note">{review.note}</p>
        {/if}
        {#if !repeatsTitle}<p class="permission-reason">{reason}</p>{/if}
    </header>
    <details class="permission-raw-details">
        <summary>
            <span class="disclosure-label">{t($locale, 'chatPage.toolTechnicalDetails')}</span>
            <svg class="disclosure-chevron" viewBox="0 0 16 16" aria-hidden="true">
                <path d="M4 6l4 4 4-4" />
            </svg>
        </summary>
        {#if repeatsTitle}<p class="permission-reason">{reason}</p>{/if}
        <pre class="interactive-args">{JSON.stringify(prompt.arguments, null, 2)}</pre>
    </details>
    {#if submitting}
        <!-- Most answers arrive at once. The line takes no room until one is late. -->
        <p class="muted permission-status late" role="status">{t($locale, 'chatPermission.submitting')}</p>
    {/if}
    <div class="interactive-actions permission-footer">
        <button
            type="button"
            class="danger-outline"
            disabled={submitting}
            onclick={() => ondecision('deny')}
        >
            {t($locale, 'chatPermission.deny')}
        </button>
        <div class="interactive-actions-right">
            {#if allowSessionGrant}
                <button
                    type="button"
                    class="choice-action-btn"
                    disabled={submitting}
                    onclick={() => ondecision(suggestedPrefix ? 'allow_always' : 'allow_session')}
                >
                    {suggestedPrefix
                        ? t($locale, 'chatPermission.allowAlwaysPrefix', { prefix: suggestedPrefix })
                        : t($locale, 'chatPermission.allowConversation')}
                </button>
            {/if}
            <button
                type="button"
                class="primary"
                disabled={submitting}
                onclick={() => ondecision('allow_once')}
            >
                {t($locale, 'chatPermission.allowOnce')}
            </button>
        </div>
    </div>
</div>

<style>
    .interactive-card {
        border: 1px solid color-mix(in srgb, var(--warning) 28%, var(--dialog-border));
        border-radius: 20px;
        padding: 18px 20px;
        background: var(--dialog-bg, var(--surface));
        box-shadow: var(--dialog-shadow);
        display: flex;
        flex-direction: column;
        --card-gap: 14px;
        gap: var(--card-gap);
    }
    .interactive-card.is-danger {
        border-color: color-mix(in srgb, var(--danger) 36%, var(--dialog-border));
    }
    .interactive-head {
        display: flex;
        flex-direction: column;
        gap: 8px;
    }
    .permission-title-row {
        display: flex;
        align-items: center;
        gap: 9px;
        flex-wrap: wrap;
    }
    .interaction-icon-box {
        width: 28px;
        height: 28px;
        border-radius: 8px;
        flex: none;
        display: inline-grid;
        place-items: center;
    }
    .interaction-icon-box svg {
        width: 15px;
        height: 15px;
        fill: none;
        stroke: currentColor;
        stroke-width: 1.85;
        stroke-linecap: round;
        stroke-linejoin: round;
    }
    .interaction-icon-box.warn {
        background: color-mix(in srgb, var(--warning) 13%, transparent);
        color: var(--warning);
    }
    .interaction-icon-box.danger {
        background: color-mix(in srgb, var(--danger) 12%, transparent);
        color: var(--danger);
    }
    .interaction-title {
        font-size: var(--text-panel);
        font-weight: 600;
        line-height: 1.25rem;
        color: var(--content);
        letter-spacing: -0.15px;
    }
    .permission-risk-badge {
        padding: 2px 7px;
        border-radius: 999px;
        background: color-mix(in srgb, var(--danger) 12%, transparent);
        border: 1px solid color-mix(in srgb, var(--danger) 30%, transparent);
        font-size: var(--text-micro);
        font-weight: 600;
        color: var(--danger);
        white-space: nowrap;
    }
    .permission-tool-badge {
        padding: 2px 7px;
        border-radius: 6px;
        background: var(--panel);
        border: 1px solid var(--border);
        font-size: var(--text-micro);
        color: var(--muted);
    }
    .queue-count-badge {
        margin-inline-start: auto;
        padding: 2px 7px;
        border-radius: 6px;
        background: var(--panel);
        border: 1px solid var(--border);
        font-size: var(--text-micro);
        font-weight: 500;
        font-variant-numeric: tabular-nums;
        color: var(--muted);
        white-space: nowrap;
    }
    .permission-target {
        display: flex;
        align-items: flex-start;
        gap: 8px;
        padding: 5px 6px 5px 12px;
        border-radius: 9px;
        background: var(--panel);
        border: 1px solid var(--border);
        font: 0.93em/1.55 var(--font-code, monospace);
        overflow-wrap: anywhere;
        white-space: pre-wrap;
        max-block-size: var(--reply-detail-limit);
        overflow-y: auto;
    }
    .permission-target :global(.tool-copy-btn) {
        position: sticky;
        inset-block-start: 0;
    }
    .permission-target code {
        flex: 1;
        min-width: 0;
        background: transparent;
        padding-block: 7px;
        font: inherit;
        color: var(--content);
    }
    .permission-target-prefix {
        padding-block: 7px;
        color: var(--muted);
        user-select: none;
        flex: none;
        font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    }
    .permission-note { margin: 0; white-space: pre-wrap; overflow-wrap: anywhere; }
    .permission-reason { margin: 0; color: var(--content); font-size: var(--text-panel); line-height: 1.55; overflow-wrap: anywhere; }
    .permission-note,
    .permission-status {
        margin: 0;
        font-size: var(--text-detail);
        line-height: 1.1875rem;
    }
    .permission-status.late { max-height: 0; overflow: clip; margin-block-start: calc(-1 * var(--card-gap)); opacity: 0; animation: status-late var(--motion-base) 600ms ease-out forwards; }
    @keyframes status-late { to { max-height: 1.1875rem; margin-block-start: 0; opacity: 1; } }
    .permission-raw-details {
        border: 1px solid var(--hairline);
        border-radius: 13px;
        padding: 6px 12px;
        background: var(--surface-subtle);
        font-size: var(--text-detail);
    }
    .permission-raw-details summary {
        width: 100%;
        list-style: none;
        cursor: pointer;
        color: var(--content);
        display: flex;
        align-items: center;
        gap: 8px;
        min-height: 28px;
        padding-block: 2px;
        font-size: var(--text-detail);
    }
    .permission-raw-details summary::-webkit-details-marker {
        display: none;
    }
    .disclosure-label {
        flex: 1;
        min-width: 0;
        font-weight: 500;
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
    .permission-raw-details[open] > summary .disclosure-chevron {
        transform: rotate(180deg);
        opacity: 0.9;
    }
    .interactive-args {
        margin: 8px 0 2px;
        white-space: pre-wrap;
        overflow-wrap: anywhere;
        font: 0.93em/1.55 var(--font-code, monospace);
        color: var(--content);
        max-block-size: var(--reply-detail-limit);
        overflow-y: auto;
    }
    .interactive-actions {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        gap: 8px;
    }
    .permission-footer {
        justify-content: space-between;
        padding-top: 4px;
    }
    .permission-footer button {
        white-space: normal;
        overflow-wrap: anywhere;
        border-radius: 12px;
        padding: 9px 16px;
        min-height: 38px;
        font-weight: 550;
        transition: transform 140ms var(--motion-spring), background-color var(--motion-fast) ease, border-color var(--motion-fast) ease, color var(--motion-fast) ease;
    }
    .permission-footer button:not(:disabled):active {
        transform: scale(0.985);
    }
    .interactive-actions-right {
        display: flex;
        align-items: center;
        gap: 8px;
        margin-inline-start: auto;
        flex-wrap: wrap;
    }
    @media (pointer: coarse), (max-width: 760px) {
        .interactive-card { padding: 12px; --card-gap: 10px; border-radius: 16px; }
        .permission-raw-details { padding-block: 0; }
        .permission-raw-details summary, .permission-footer button { min-block-size: 44px; }
        .permission-footer button { padding-inline: 12px; }
        .permission-target { padding-block: 0; }
        .permission-target code, .permission-target-prefix { padding-block: 11px; }
    }
    .choice-action-btn {
        background: var(--choice-bg);
        border: 1px solid var(--choice-border);
        color: var(--content);
    }
    .choice-action-btn:hover:not(:disabled) {
        background: var(--choice-hover-bg);
        border-color: var(--choice-hover-border);
        color: var(--content);
    }
    .choice-action-btn:active:not(:disabled) {
        background: var(--choice-active-bg);
    }
    .danger-outline {
        background: var(--danger-bg);
        color: var(--danger-button-text, var(--danger));
        border: 1px solid var(--danger-border);
    }
    .danger-outline:hover:not(:disabled) {
        background: var(--danger-hover-bg);
        border-color: color-mix(in srgb, var(--danger) 48%, transparent);
    }
    .danger-outline:active:not(:disabled) {
        background: var(--danger-active-bg);
    }
    .muted {
        color: var(--muted);
    }
</style>
