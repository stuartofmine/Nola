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
</script>

<div class="interactive-card question-card">
    <header class="interactive-head">
        <div class="permission-title-row">
            <span class="answer-label">{t($locale, 'chatPage.stateWaitingInput')}</span>
            {#if queueCount > 1}
                <span class="queue-count-badge" aria-label={`1 / ${queueCount}`}>
                    1 / {queueCount} · {t($locale, 'chatInspector.queueMore', { count: queueCount - 1 })}
                </span>
            {/if}
        </div>
        <strong role="status">{question.question}</strong>
    </header>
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
                        <path d="M6 4l4 4-4 4" />
                    </svg>
                </button>
            {/each}
        </div>
    {/if}
    {#if submitting}
        <p class="muted permission-status" role="status">{t($locale, 'chatPermission.submitting')}</p>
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
            rows="2"
            bind:value={draft}
            disabled={submitting}
            placeholder={t($locale, 'chatInspector.questionPlaceholder')}
            aria-label={question.question || t($locale, 'chatPage.stateWaitingInput')}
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
            {#if onskip}
                <button type="button" disabled={submitting} onclick={onskip}>
                    {t($locale, 'chatInspector.questionSkip')}
                </button>
            {/if}
            <button type="submit" class="primary" disabled={submitting || !draft.trim()}>
                {t($locale, 'chatPage.send')}
            </button>
        </div>
    </form>
</div>

<style>
    .question-card {
        border: 1px solid var(--hairline);
        border-radius: var(--panel-radius);
        padding: clamp(12px, 3vw, 18px);
        background: var(--surface);
        box-shadow: var(--surface-shadow);
        display: flex;
        flex-direction: column;
        gap: 14px;
        overflow-wrap: anywhere;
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
    .answer-label { font-size: 13px; font-weight: 600; color: color-mix(in srgb, var(--info) 72%, var(--content)); }
    .interactive-head strong { white-space: pre-wrap; line-height: 1.5; font-size: 15px; }
    .queue-count-badge {
        margin-inline-start: auto;
        padding: 2px 7px;
        border-radius: 6px;
        background: var(--panel);
        border: 1px solid var(--border);
        font-size: 11px;
        font-weight: 500;
        font-variant-numeric: tabular-nums;
        color: var(--muted);
        max-width: 100%;
    }
    .permission-status {
        margin: 0;
        font-size: 13px;
        line-height: 19px;
    }
    .question-form {
        display: flex;
        flex-direction: column;
        gap: 8px;
    }
    .question-form-actions {
        display: flex;
        align-items: center;
        flex-wrap: wrap;
        justify-content: flex-end;
        gap: 8px;
    }
    .question-options {
        display: flex;
        flex-direction: column;
        gap: 8px;
    }
    .question-choice-row {
        width: 100%;
        min-height: 44px;
        padding: 11px 14px;
        border-radius: 12px;
        border: 1px solid var(--choice-border);
        background: var(--choice-bg);
        color: var(--content);
        font-size: 14px;
        font-weight: 500;
        line-height: 1.45;
        text-align: left;
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 12px;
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
        transform: translateX(2px);
    }
    .question-choice-row:not(:disabled):active {
        background: var(--choice-active-bg);
        transform: scale(0.985);
    }
    .question-form textarea {
        width: 100%;
        min-height: 60px;
        max-height: 200px;
        padding: 10px 14px;
        border: 1px solid var(--choice-border);
        border-radius: 12px;
        background: var(--input-bg);
        color: var(--content);
        resize: vertical;
        line-height: 1.5;
    }
    .question-form-actions button {
        min-height: 38px;
        padding: 0 16px;
        border-radius: 12px;
    }
    @media (pointer: coarse), (max-width: 760px) {
        .question-form-actions button { min-height: 44px; }
        .question-form textarea { font-size: 16px; }
    }
    .muted {
        color: var(--muted);
    }
</style>
