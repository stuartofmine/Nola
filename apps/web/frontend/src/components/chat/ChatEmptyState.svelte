<script lang="ts">
    import { locale, t } from '../../lib/i18n';

    let {
        hasActiveConversation,
        showConfigureModel,
        onconfigureModel,
    }: {
        hasActiveConversation: boolean;
        showConfigureModel: boolean;
        onconfigureModel: () => void;
    } = $props();
</script>

<div class="empty-state">
    <h1>{t($locale, 'chatPage.welcome')}</h1>
    {#if !hasActiveConversation}
        <p class="muted">{t($locale, 'chatPage.choose')}</p>
    {/if}
    {#if showConfigureModel}
        <div class="empty-state-cta">
            <button
                type="button"
                class="primary"
                onclick={onconfigureModel}
            >
                {t($locale, 'chatSession.configureModel')}
            </button>
        </div>
    {/if}
</div>

<style>
    .empty-state {
        max-width: 680px;
        margin: 12vh auto 0;
        text-align: center;
    }
    .empty-state h1 {
        font-size: 26px;
        font-weight: 600;
        margin: 0 0 8px;
    }
    .empty-state-cta {
        margin-top: 16px;
        display: flex;
        justify-content: center;
    }
    .muted {
        color: var(--muted);
    }
</style>
