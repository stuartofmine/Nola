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
        {
            id: 'plan',
            title: t($locale, 'chatPage.suggestionTitle1'),
            prompt: t($locale, 'chatPage.suggestion1'),
        },
        {
            id: 'workspace',
            title: t($locale, 'chatPage.suggestionTitle2'),
            prompt: t($locale, 'chatPage.suggestion2'),
        },
        {
            id: 'document',
            title: t($locale, 'chatPage.suggestionTitle3'),
            prompt: t($locale, 'chatPage.suggestion3'),
        },
    ]);
</script>

<div class="empty-state">
    <div class="welcome-header">
        <h1>{t($locale, greetingKey)}</h1>
        <p class="welcome-subtitle">{t($locale, 'chatPage.welcomeSubtitle')}</p>
    </div>

    <div class="suggestion-grid" role="group">
        {#each suggestions as item (item.id)}
            <button
                type="button"
                class="suggestion-card"
                onclick={() => (showConfigureModel ? onconfigureModel() : onselectPrompt?.(item.prompt))}
            >
                <div class="suggestion-top">
                    <span class="suggestion-badge" aria-hidden="true">
                        {#if item.id === 'plan'}
                            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
                                <circle cx="6" cy="6" r="2.5" /><circle cx="18" cy="6" r="2.5" /><circle cx="12" cy="18" r="2.5" />
                                <path d="M8.2 7.2L15.8 7.2M7.3 8.2L10.8 15.8M16.7 8.2L13.2 15.8" />
                            </svg>
                        {:else if item.id === 'workspace'}
                            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
                                <path d="m14.5 5.5 4 4L9 19H5v-4l9.5-9.5Z" />
                                <path d="m12 8 4 4" />
                            </svg>
                        {:else}
                            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
                                <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z" />
                                <path d="M14 2v6h6M8 13h8M8 17h5" />
                            </svg>
                        {/if}
                    </span>
                    <svg class="suggestion-arrow" width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                        <path d="M7 17L17 7M9 7h8v8" />
                    </svg>
                </div>
                <div class="suggestion-copy">
                    <span class="suggestion-title">{item.title}</span>
                    <span class="suggestion-text">{item.prompt}</span>
                </div>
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
        max-width: 740px;
        width: 100%;
        margin: auto;
        padding: 36px 8px 48px;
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
        align-items: stretch;
        gap: 12px;
        min-height: 112px;
        padding: 14px 16px;
        border-radius: 18px;
        border: 1px solid var(--glass-rim);
        background: var(--glass-bg, var(--surface));
        backdrop-filter: blur(18px);
        -webkit-backdrop-filter: blur(18px);
        color: var(--content);
        text-align: left;
        cursor: pointer;
        transition:
            transform 180ms var(--motion-spring, cubic-bezier(0.22, 1, 0.36, 1)),
            border-color 160ms ease,
            background-color 160ms ease,
            box-shadow 180ms ease;
    }
    .suggestion-top {
        display: flex;
        align-items: center;
        justify-content: space-between;
        width: 100%;
    }
    .suggestion-badge {
        display: inline-flex;
        align-items: center;
        justify-content: center;
        width: 28px;
        height: 28px;
        border-radius: 8px;
        background: var(--surface-subtle, rgba(127, 127, 127, 0.08));
        border: 1px solid var(--border-subtle, var(--glass-rim));
        color: var(--content);
        flex-shrink: 0;
    }
    .suggestion-copy {
        display: flex;
        flex-direction: column;
        gap: 4px;
    }
    .suggestion-title {
        font-size: 14px;
        font-weight: 600;
        line-height: 1.3;
        color: var(--content);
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
        display: -webkit-box;
        -webkit-line-clamp: 2;
        line-clamp: 2;
        -webkit-box-orient: vertical;
        overflow: hidden;
        font-size: 12px;
        font-weight: 400;
        line-height: 1.48;
        color: var(--muted);
    }
    .suggestion-arrow {
        color: var(--muted);
        opacity: 0.72;
        transition: transform 160ms ease, color 160ms ease, opacity 160ms ease;
    }
    .suggestion-card:hover:not(:disabled) .suggestion-arrow {
        color: var(--content);
        opacity: 1;
        transform: translate(1.5px, -1.5px);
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
