<script lang="ts">
    import { locale, t } from '../../lib/i18n';

    let {
        showConfigureModel,
        onconfigureModel,
        onselectPrompt,
    }: {
        hasActiveConversation?: boolean;
        showConfigureModel: boolean;
        onconfigureModel: () => void;
        onselectPrompt?: (prompt: string) => void;
    } = $props();

    const greetingKey = $derived.by(() => {
        const hour = new Date().getHours();
        if (hour >= 5 && hour < 12) return 'chatPage.greetingMorning';
        if (hour >= 12 && hour < 18) return 'chatPage.greetingAfternoon';
        return 'chatPage.greetingEvening';
    });

    const suggestions = $derived([
        t($locale, 'chatPage.suggestion1'),
        t($locale, 'chatPage.suggestion2'),
        t($locale, 'chatPage.suggestion3'),
    ]);
</script>

<div class="empty-state">
    <div class="welcome-header">
        <h1>{t($locale, greetingKey)}</h1>
        <p class="welcome-subtitle">{t($locale, 'chatPage.welcomeSubtitle')}</p>
    </div>

    <div class="suggestion-grid" role="group">
        {#each suggestions as prompt (prompt)}
            <button
                type="button"
                class="suggestion-card"
                disabled={showConfigureModel}
                onclick={() => onselectPrompt?.(prompt)}
            >
                <span class="suggestion-text">{prompt}</span>
                <svg class="suggestion-arrow" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                    <path d="M5 12h14M13 6l6 6-6 6" />
                </svg>
            </button>
        {/each}
    </div>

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
        max-width: 720px;
        width: 100%;
        margin: min(14vh, 112px) auto 0;
        padding: 0 8px;
        text-align: left;
    }
    .welcome-header {
        margin-bottom: 24px;
    }
    .empty-state h1 {
        font-size: clamp(28px, 3.6vw, 34px);
        font-weight: 700;
        letter-spacing: -0.03em;
        line-height: 1.18;
        margin: 0 0 10px;
        color: var(--content);
    }
    .welcome-subtitle {
        margin: 0;
        font-size: 14.5px;
        line-height: 1.6;
        color: var(--muted);
        max-width: 560px;
    }
    .suggestion-grid {
        display: grid;
        grid-template-columns: repeat(3, minmax(0, 1fr));
        gap: 12px;
    }
    .suggestion-card {
        display: flex;
        flex-direction: column;
        justify-content: space-between;
        align-items: flex-start;
        gap: 14px;
        min-height: 104px;
        padding: 16px 18px;
        border-radius: 20px;
        border: 1px solid var(--glass-rim);
        background: var(--glass-bg, var(--surface));
        backdrop-filter: blur(18px);
        -webkit-backdrop-filter: blur(18px);
        color: var(--content);
        text-align: left;
        font-size: 13.5px;
        font-weight: 500;
        line-height: 1.48;
        cursor: pointer;
        transition:
            transform 180ms var(--motion-spring, cubic-bezier(0.22, 1, 0.36, 1)),
            border-color 160ms ease,
            background-color 160ms ease,
            box-shadow 180ms ease;
    }
    .suggestion-card:hover:not(:disabled) {
        transform: translateY(-2px);
        border-color: var(--outline, var(--glass-rim));
        background: var(--surface-elevated, var(--surface));
        box-shadow: var(--shadow-float);
    }
    .suggestion-card:active:not(:disabled) {
        transform: translateY(0) scale(0.985);
    }
    .suggestion-card:disabled {
        opacity: 0.48;
        cursor: not-allowed;
        transform: none;
        box-shadow: none;
    }
    .suggestion-text {
        display: block;
    }
    .suggestion-arrow {
        color: var(--muted);
        align-self: flex-end;
        transition: transform 160ms ease, color 160ms ease;
    }
    .suggestion-card:hover:not(:disabled) .suggestion-arrow {
        color: var(--content);
        transform: translateX(2px);
    }
    .empty-state-cta {
        margin-top: 22px;
        display: flex;
        justify-content: flex-start;
    }
    @media (max-width: 680px) {
        .empty-state {
            margin-top: 6vh;
        }
        .suggestion-grid {
            grid-template-columns: minmax(0, 1fr);
            gap: 10px;
        }
        .suggestion-card {
            min-height: 54px;
            flex-direction: row;
            align-items: center;
            padding: 14px 16px;
        }
        .suggestion-arrow {
            align-self: center;
            flex-shrink: 0;
        }
    }
</style>
