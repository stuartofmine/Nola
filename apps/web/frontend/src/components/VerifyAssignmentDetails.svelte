<script lang="ts">
    import { locale, t } from '../lib/i18n';
    import type { VerifyAssignment } from '../lib/v2Chat';

    let { assignment, claimedByNodeId, modelSource, checkNumber }: {
        assignment?: VerifyAssignment; claimedByNodeId?: string | null; modelSource?: string | null;
        checkNumber?: number;
    } = $props();

    const target = $derived(assignment?.targetNodeId);
    const claimed = $derived(claimedByNodeId?.trim());
    const kindLabel = $derived(assignment?.kind === 'bot' ? 'verifyRuntime.assignmentBot'
        : assignment?.kind === 'role' ? 'verifyRuntime.assignmentRole'
        : assignment?.kind === 'node_bot' ? 'verifyRuntime.assignmentNodeBot' : '');
</script>

{#if kindLabel}<span class="identity-kind">{t($locale, kindLabel)}</span>{/if}
{#if assignment?.name && checkNumber}
    <span>{t($locale, 'verifyRuntime.numberedCheck', { number: checkNumber })}</span>
{/if}
{#if target && target !== claimed}
    <span class="device target">{t($locale, 'verifyRuntime.assignmentTarget')} <bdi>{target}</bdi></span>
{/if}
{#if claimed}
    <span class="device claimed">
        {t($locale, 'verifyRuntime.assignmentClaimed')} <bdi>{claimed}</bdi>
    </span>
{/if}
{#if modelSource === 'worker' || modelSource === 'host' || modelSource === 'delegated'}
    <span class="model-source">{t($locale, 'verifyRuntime.' + modelSource + 'Model')}</span>
{/if}

<style>
    span {
        max-width: 100%;
        overflow-wrap: anywhere;
        color: var(--content);
        font-size: var(--text-caption);
        line-height: 1.45;
    }
    .identity-kind, bdi { font-weight: 600; }
</style>
