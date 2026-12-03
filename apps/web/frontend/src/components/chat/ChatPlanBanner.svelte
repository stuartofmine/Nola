<script lang="ts">
    import { locale, t } from '../../lib/i18n';
    import type { V2ConversationPlan } from '../../lib/v2Chat';

    let {
        plan,
        busy,
        ondecision,
    }: {
        plan: V2ConversationPlan;
        busy: boolean;
        ondecision: (action: 'approve' | 'reject') => void;
    } = $props();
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
        <ol class="plan-banner-steps">
            {#each plan.steps.slice(0, 6) as step, sIdx (step.id ?? sIdx)}
                <li>{step.title}</li>
            {/each}
        </ol>
    {:else if plan.markdown}
        <p class="plan-banner-summary">{plan.markdown.slice(0, 260)}</p>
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
        font-size: 12.5px;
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
        align-items: center;
        gap: 6px;
    }
    .compact-action {
        min-height: 28px;
        min-width: 0;
        padding: 3px 10px;
        font-size: 12px;
        border-radius: 6px;
    }
    .plan-banner-steps {
        margin: 0;
        padding-inline-start: 18px;
        color: var(--muted);
    }
    .plan-banner-summary {
        margin: 0;
        color: var(--muted);
        white-space: pre-wrap;
    }
</style>
