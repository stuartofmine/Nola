<script lang="ts">
    import { locale, t } from '../../lib/i18n';
    import { isImeComposingKeyEvent } from '../../lib/ime';
    import type { V2UserQuestion } from '../../lib/v2Chat';

    let {
        question,
        queueCount,
        submitting,
        draft = $bindable(''),
        onanswer,
        onskip,
    }: {
        question: V2UserQuestion;
        queueCount: number;
        submitting: boolean;
        draft?: string;
        onanswer: (answer: string) => void;
        onskip?: () => void;
    } = $props();

    let questionCompositionEndMs = 0;
    // Core puts what the options mean below the question.
    const parts = $derived(question.question.split(/\n{2,}/));
</script>

<div class="interactive-card question-card">
    <header class="interactive-head">
        <strong role="status">{parts[0]}</strong>
        {#if onskip}
            <button type="button" class="question-skip" disabled={submitting} onclick={onskip}>
                {t($locale, 'chatInspector.questionSkip')}
            </button>
        {/if}
    </header>
    {#if parts.length > 1}<p class="question-detail">{parts.slice(1).join('\n\n')}</p>{/if}
    {#if queueCount > 1}
        <span class="queue-count-badge">
            1 / {queueCount} · {t($locale, 'chatInspector.queueMore', { count: queueCount - 1 })}
        </span>
    {/if}
    {#if question.options.length}
        <div class="question-options">
            {#each question.options as opt}
                <button
                    type="button"
                    class="question-choice-row"
                    disabled={submitting}
                    onclick={() => onanswer(opt)}
                >
                    <span class="question-choice-label">{opt}</span>
                    <svg class="question-choice-chevron" viewBox="0 0 16 16" aria-hidden="true">
                        <path d="M2 7.25 14 2l-5.25 12-1.5-5.25L2 7.25Zm5.25 1.5L14 2" />
                    </svg>
                </button>
            {/each}
        </div>
    {/if}
    {#if submitting}
        <!-- Most answers arrive at once. The line takes no room until one is late. -->
        <p class="muted permission-status late" role="status">{t($locale, 'chatPermission.submitting')}</p>
    {/if}
    <form
        class="question-form"
        onsubmit={e => {
            e.preventDefault();
            if (!submitting && draft.trim()) {
                onanswer(draft.trim());
            }
        }}
    >
        <textarea
            rows="1"
            bind:value={draft}
            disabled={submitting}
            placeholder={t($locale, 'chatPage.customAnswer')}
            title={t($locale, 'chatInspector.questionPlaceholder')}
            aria-label={parts[0] || t($locale, 'chatPage.stateWaitingInput')}
            oncompositionend={() => (questionCompositionEndMs = Date.now())}
            onkeydown={e => {
                if (e.key === 'Enter' && !e.shiftKey) {
                    if (isImeComposingKeyEvent(e, questionCompositionEndMs)) {
                        return;
                    }
                    e.preventDefault();
                    if (!submitting && draft.trim()) {
                        onanswer(draft.trim());
                    }
                }
            }}
        ></textarea>
        <div class="question-form-actions">
            <button type="submit" class="answer-submit" disabled={submitting || !draft.trim()}
                aria-label={t($locale, 'chatPage.send')} title={t($locale, 'chatPage.send')}>
                <svg viewBox="0 0 20 20" aria-hidden="true"><path d="M10 16V4m-5 5 5-5 5 5"/></svg>
            </button>
        </div>
    </form>
</div>

<style>
    .question-card {
        border: 1px solid var(--hairline);
        border-radius: var(--panel-radius);
        padding: 4px clamp(10px, 3vw, 16px) 12px;
        background: var(--surface);
        box-shadow: var(--surface-shadow);
        display: flex;
        flex-direction: column;
        --card-gap: 8px;
        gap: var(--card-gap);
        overflow-wrap: anywhere;
    }
    .interactive-head {
        display: flex;
        justify-content: space-between;
        align-items: center;
        min-height: 44px;
        gap: 8px;
    }
    .question-skip {
        flex: none; min-width: 44px; max-width: 45%; min-height: 44px; padding: 0 6px;
        background: transparent; color: var(--content); border: 0; box-shadow: none;
        font-size: .94em; font-weight: 550; white-space: normal; cursor: pointer;
    }
    .question-skip:hover:not(:disabled) { background: var(--choice-hover-bg); }
    .interactive-head strong { white-space: pre-wrap; line-height: 1.5; font-size: 1rem; text-wrap: pretty; min-width: 0; }
    .question-detail { margin: -6px 0 2px; white-space: pre-wrap; line-height: 1.55; font-size: var(--text-detail); color: var(--muted); }
    .queue-count-badge {
        align-self: flex-start;
        padding: 2px 7px;
        border-radius: 6px;
        background: var(--panel);
        border: 1px solid var(--border);
        font-size: var(--text-micro);
        font-weight: 500;
        font-variant-numeric: tabular-nums;
        color: var(--muted);
        max-width: 100%;
    }
    .permission-status {
        margin: 0;
        font-size: var(--text-detail);
        line-height: 1.1875rem;
    }
    .permission-status.late { max-height: 0; overflow: clip; margin-block-start: calc(-1 * var(--card-gap)); opacity: 0; animation: status-late var(--motion-base) 600ms ease-out forwards; }
    @keyframes status-late { to { max-height: 1.1875rem; margin-block-start: 0; opacity: 1; } }
    .question-form {
        display: flex;
        align-items: flex-end;
        border: 1px solid var(--choice-border);
        border-radius: 12px;
        background: var(--input-bg);
        transition: border-color var(--motion-fast) ease;
    }
    .question-form:focus-within {
        border-color: var(--accent);
    }
    .question-options {
        display: flex;
        flex-wrap: wrap;
        gap: 8px;
    }
    .question-choice-row {
        width: fit-content;
        max-width: 100%;
        min-height: 44px;
        padding: 7px 12px;
        border-radius: 12px;
        border: 1px solid var(--choice-border);
        background: var(--choice-bg);
        color: var(--content);
        font-size: var(--text-panel);
        font-weight: 500;
        line-height: 1.45;
        text-align: start;
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 8px;
        cursor: pointer;
        transition: transform 140ms var(--motion-spring), background-color var(--motion-fast) ease, border-color var(--motion-fast) ease;
    }
    .question-choice-label {
        flex: 1;
        min-width: 0;
        white-space: pre-wrap;
    }
    .question-choice-chevron {
        width: 14px;
        height: 14px;
        flex: none;
        fill: none;
        stroke: var(--muted);
        stroke-width: 1.85;
        stroke-linecap: round;
        stroke-linejoin: round;
        opacity: 0.72;
        transition: transform var(--motion-fast) ease, opacity var(--motion-fast) ease, stroke var(--motion-fast) ease;
    }
    .question-choice-row:hover:not(:disabled) {
        border-color: var(--choice-hover-border);
        background: var(--choice-hover-bg);
    }
    .question-choice-row:hover:not(:disabled) .question-choice-chevron {
        opacity: 1;
        stroke: var(--content);
        transform: translate(1px, -1px);
    }
    .question-choice-row:not(:disabled):active {
        background: var(--choice-active-bg);
        transform: scale(0.985);
    }
    .question-form textarea {
        flex: 1;
        min-width: 0;
        min-height: 44px;
        field-sizing: content;
        max-height: calc(4lh + 20px);
        padding: 10px 12px;
        border: 0;
        background: transparent;
        color: var(--content);
        resize: none;
        font: inherit;
        line-height: 1.5;
    }
    .question-form textarea:focus { outline: none; box-shadow: none; }
    .answer-submit {
        display: grid; place-items: center; min-height: 44px; min-width: 44px;
        border: 0; padding: 0; background: transparent; color: var(--content); box-shadow: none;
    }
    .answer-submit svg {
        width: 30px; height: 30px; padding: 6px; background: currentColor; border-radius: 50%;
        fill: none; stroke: var(--surface); stroke-width: 2; stroke-linecap: round; stroke-linejoin: round;
        transition: transform var(--motion-fast) ease;
    }
    .answer-submit:enabled:active svg { transform: scale(.93); }
    .answer-submit:disabled { opacity: .35; }
    @media (pointer: coarse), (max-width: 760px) {
        .question-form textarea { font-size: max(16px, 1rem); }
    }
    .muted {
        color: var(--muted);
    }
</style>
