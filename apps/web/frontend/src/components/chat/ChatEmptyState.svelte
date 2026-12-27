<script lang="ts">
    import { locale, t } from '../../lib/i18n';
    import PrototypeIcon from '../PrototypeIcon.svelte';

    let {
        showConfigureModel,
        onconfigureModel,
        onconnectComputer,
        onselectPrompt,
    }: {
        showConfigureModel: boolean;
        onconfigureModel: () => void;
        onconnectComputer?: () => void;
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

<div class="empty-state" class:setup={showConfigureModel}>
    <div class="welcome-header">
        <h1>{t($locale, showConfigureModel ? 'chatSession.setupTitle' : greetingKey)}</h1>
        <p class="welcome-subtitle" class:guidance={showConfigureModel}>
            {t($locale, !showConfigureModel ? 'chatPage.welcomeSubtitle'
                : onconnectComputer ? 'chatSession.setupChoices' : 'chatSession.setupHint')}
        </p>
    </div>

    {#if showConfigureModel}
        <div class="empty-state-cta">
            <button
                type="button"
                class="primary"
                onclick={onconfigureModel}
            >
                <svg aria-hidden="true" viewBox="0 0 20 20" width="17" height="17" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round">
                    <path d="M10 3v14M3 10h14"/>
                </svg>
                {t($locale, 'chatSession.configureModel')}
            </button>
            {#if onconnectComputer}
                <button type="button" class="open-computer" onclick={onconnectComputer}>
                    <PrototypeIcon name="host" size={17} />
                    {t($locale, 'settings.connections.nav.remoteHost')}
                </button>
            {/if}
        </div>
    {:else}
        <div class="suggestion-grid" role="group">
            {#each suggestions as item (item.id)}
                <button
                    type="button"
                    class="suggestion-card"
                    onclick={() => onselectPrompt?.(item.prompt)}
                >
                    <div class="suggestion-top">
                        <span class="suggestion-badge" aria-hidden="true">
                            {#if item.id === 'plan'}
                                <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
                                    <circle cx="6" cy="6" r="2.5" /><circle cx="18" cy="6" r="2.5" /><circle cx="12" cy="18" r="2.5" />
                                    <path d="M8.2 7.2L15.8 7.2M7.3 8.2L10.8 15.8M16.7 8.2L13.2 15.8" />
                                </svg>
                            {:else if item.id === 'workspace'}
                                <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
                                    <path d="m14.5 5.5 4 4L9 19H5v-4l9.5-9.5Z" />
                                    <path d="m12 8 4 4" />
                                </svg>
                            {:else}
                                <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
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
    {/if}
</div>

<style>
    .empty-state {
        container-type: inline-size;
        flex: none;
        max-width: var(--transcript-width);
        width: 100%;
        margin: auto;
        overflow-wrap: anywhere;
        text-align: left;
    }
    .setup .welcome-header, .empty-state-cta {
        max-width: 500px;
        margin-inline: auto;
    }
    .welcome-header {
        margin-bottom: 20px;
    }
    .setup .welcome-header {
        margin-bottom: 16px;
    }
    .empty-state h1 {
        font-size: clamp(1.375rem, 4cqi, 1.625rem);
        font-weight: 700;
        letter-spacing: -0.02em;
        line-height: 1.2;
        margin: 0 0 8px;
        color: var(--content);
    }
    .welcome-subtitle {
        margin: 0;
        font-size: 1rem;
        line-height: 1.45;
        color: var(--muted);
        max-width: 560px;
    }
    .welcome-subtitle.guidance { color: var(--content); }
    .empty-state-cta {
        display: flex;
        flex-wrap: wrap;
        gap: 10px;
    }
    .empty-state-cta button {
        display: inline-flex;
        align-items: center;
        gap: 8px;
        min-height: 36px;
        padding: 7px 16px;
        border-radius: var(--field-radius);
        white-space: normal;
        font-size: .875rem;
    }
    .empty-state-cta .open-computer {
        background: var(--row-selected);
        color: var(--content);
        border-color: transparent;
    }
    .empty-state-cta .open-computer:hover { background: var(--control-active-bg); }
    @media (pointer: coarse), (max-width: 760px) {
        .empty-state-cta button { min-height: 44px; }
    }
    @container (max-width: 350px) {
        .empty-state-cta button { width: 100%; justify-content: center; }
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
        gap: 14px;
        min-height: 118px;
        padding: 16px;
        border-radius: 14px;
        border: 1px solid var(--hairline);
        background: var(--surface);
        box-shadow: var(--surface-shadow);
        color: var(--content);
        text-align: left;
        white-space: normal;
        cursor: pointer;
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
        width: 34px;
        height: 34px;
        border-radius: 10px;
        background: var(--composer-pill-bg);
        color: var(--content);
        transition: background-color 150ms ease, color 150ms ease;
    }
    .suggestion-copy {
        display: flex;
        flex-direction: column;
        gap: 4px;
        min-width: 0;
    }
    .suggestion-title {
        font-size: 14.5px;
        font-weight: 600;
        letter-spacing: -0.01em;
        line-height: 1.35;
        color: var(--content);
    }
    @media (hover: hover) {
        .suggestion-card {
            transition: transform 160ms var(--motion-spring), background-color 150ms ease, border-color 150ms ease, box-shadow 180ms var(--motion-spring);
        }
        .suggestion-arrow {
            transition: transform 160ms var(--motion-spring), color 150ms ease, opacity 150ms ease;
        }
        .suggestion-card:hover {
            transform: translateY(-1.5px);
        }
        .suggestion-card:hover .suggestion-arrow {
            transform: translate(2px, -2px);
            color: var(--content);
            opacity: 1;
        }
    }
    .suggestion-card:hover {
        background: var(--surface-elevated);
        border-color: var(--border);
        box-shadow: var(--surface-shadow), 0 4px 12px -6px var(--glass-rim);
    }
    .suggestion-card:hover .suggestion-badge {
        background: var(--sidebar-active-bg);
    }
    .suggestion-card:active {
        transform: translateY(0);
        background: var(--surface-subtle);
    }
    .suggestion-text {
        font-size: 14px;
        font-weight: 400;
        line-height: 1.5;
        color: var(--muted);
    }
    .suggestion-arrow {
        color: var(--muted);
        opacity: 0.7;
    }
    @container (max-width: 620px) {
        .suggestion-grid {
            grid-template-columns: minmax(0, 1fr);
            gap: 0;
            background: var(--surface);
            border: 1px solid var(--hairline);
            border-radius: 14px;
        }
        .suggestion-card {
            display: grid;
            grid-template-columns: 34px minmax(0, 1fr) 16px;
            justify-items: start;
            align-items: center;
            min-height: 76px;
            padding: 14px;
            border: none;
            border-radius: 0;
            background: transparent;
            box-shadow: none;
            position: relative;
            outline-offset: -3px;
        }
        .suggestion-card:hover {
            transform: none;
            box-shadow: none;
            background: var(--surface-subtle);
        }
        .suggestion-card:first-child {
            border-radius: 14px 14px 0 0;
        }
        .suggestion-card:last-child {
            border-radius: 0 0 14px 14px;
        }
        .suggestion-card + .suggestion-card::before {
            content: '';
            position: absolute;
            inset: 0 0 auto 58px;
            height: 1px;
            background: var(--border);
        }
        .suggestion-top {
            display: contents;
        }
        .suggestion-arrow {
            order: 1;
        }
    }
</style>
