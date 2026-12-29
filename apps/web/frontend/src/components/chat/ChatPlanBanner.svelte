<script lang="ts">
    import { locale, t } from '../../lib/i18n';
    import type { V2ConversationPlan } from '../../lib/v2Chat';
    import Markdown from '../Markdown.svelte';

    let {
        plan,
        busy,
        ondecision,
    }: {
        plan: V2ConversationPlan;
        busy: boolean;
        ondecision: (action: 'approve' | 'reject') => void;
    } = $props();

    let expanded = $state(false);
    const hasHiddenSteps = $derived(plan.steps.length > 6);
    const hasLongMarkdown = $derived(Boolean(plan.markdown && plan.markdown.length > 260));
    const canExpand = $derived(hasHiddenSteps || Boolean(plan.markdown && (plan.steps.length > 0 || hasLongMarkdown)));
    const visibleSteps = $derived(expanded ? plan.steps : plan.steps.slice(0, 6));
</script>

<div class="plan-approval-banner" role="region" aria-label={t($locale, 'chatInspector.planMode')}>
    <div class="plan-banner-head">
        <strong>
            {plan.status === 'awaiting_approval' ||
            plan.status === 'proposed' ||
            plan.status === 'pending'
                ? t($locale, 'chatInspector.planPendingApproval')
                : plan.summary || t($locale, 'chatInspector.planActive')}
        </strong>
        <div class="plan-banner-actions">
            {#if canExpand}
                <button
                    type="button"
                    class="compact-action"
                    aria-expanded={expanded}
                    onclick={() => (expanded = !expanded)}
                >
                    {expanded
                        ? t($locale, 'chatInspector.planCollapse')
                        : hasHiddenSteps
                          ? t($locale, 'chatInspector.planShowMore', { count: plan.steps.length - 6 })
                          : t($locale, 'chatInspector.planExpand')}
                </button>
            {/if}
            <button
                type="button"
                class="primary compact-action"
                disabled={busy}
                onclick={() => ondecision('approve')}
            >
                {t($locale, 'chatInspector.planApprove')}
            </button>
            <button
                type="button"
                class="compact-action danger"
                disabled={busy}
                onclick={() => ondecision('reject')}
            >
                {t($locale, 'chatInspector.planReject')}
            </button>
        </div>
    </div>
    {#if plan.steps.length}
        <ol class="plan-banner-steps" class:expanded>
            {#each visibleSteps as step, sIdx (step.id ?? sIdx)}
                <li>{step.title}</li>
            {/each}
        </ol>
        {#if !expanded && hasHiddenSteps}
            <p class="plan-more-hint">{t($locale, 'chatInspector.planShowMore', { count: plan.steps.length - 6 })}</p>
        {/if}
        {#if expanded && plan.markdown}
            <div class="plan-banner-markdown">
                <Markdown source={plan.markdown} />
            </div>
        {/if}
    {:else if plan.markdown}
        <div class="plan-banner-markdown" class:collapsed={!expanded && hasLongMarkdown}>
            <Markdown source={expanded || !hasLongMarkdown ? plan.markdown : `${plan.markdown.slice(0, 260)}…`} />
        </div>
    {/if}
</div>

<style>
    .plan-approval-banner {
        display: flex;
        flex-direction: column;
        gap: 8px;
        padding: 14px 16px;
        border: 1px solid var(--dialog-border);
        border-radius: 18px;
        background: var(--dialog-bg, var(--surface));
        box-shadow: var(--dialog-shadow);
        font-size: var(--text-detail);
    }
    .plan-banner-head {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        justify-content: space-between;
        gap: 8px;
    }
    .plan-banner-actions {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        gap: 6px;
    }
    .compact-action {
        min-height: 28px;
        min-width: 0;
        padding: 3px 10px;
        font-size: var(--text-caption);
        border-radius: 6px;
    }
    .plan-banner-steps {
        margin: 0;
        padding-inline-start: 18px;
        color: var(--content);
        font-size: var(--text-panel);
        line-height: 1.55;
    }
    .plan-banner-steps.expanded {
        max-height: 220px;
        overflow-y: auto;
        overscroll-behavior: contain;
    }
    .plan-more-hint {
        margin: 0;
        font-size: var(--text-caption);
        color: var(--muted);
    }
    .plan-banner-markdown {
        color: var(--content);
        font-size: var(--text-panel);
        line-height: 1.55;
        max-height: 260px;
        overflow-y: auto;
        overscroll-behavior: contain;
    }
    .plan-banner-markdown.collapsed {
        max-height: 120px;
        overflow: hidden;
    }
    @media (max-width: 760px), (pointer: coarse) {
        .compact-action {
            min-height: 44px;
            padding: 6px 14px;
        }
    }
</style>
