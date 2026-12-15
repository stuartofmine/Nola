<script lang="ts">
    import { locale, t } from '../../lib/i18n';
    import type { V2Expert } from '../../lib/v2Chat';

    let {
        experts,
        loading,
        failed,
        highlightIdx,
        resolveAccent,
        popupEl = $bindable(),
        onselect,
        onrefresh,
        onmanage,
    }: {
        experts: V2Expert[];
        loading: boolean;
        failed: boolean;
        highlightIdx: number;
        resolveAccent: (expertId?: string, expertName?: string, explicitColor?: string) => {
            accent: string;
            light: string;
            dark: string;
        };
        popupEl?: HTMLDivElement;
        onselect: (expert: V2Expert) => void;
        onrefresh: () => void;
        onmanage: () => void;
    } = $props();
</script>

<div bind:this={popupEl} class="expert-popup" role="listbox" aria-label={t($locale, 'rooms.experts')}>
    {#if loading}
        <p class="expert-popup-empty">{t($locale, 'rooms.loading')}</p>
    {:else if failed}
        <p class="expert-popup-empty">{t($locale, 'rooms.expertCatalogUnavailable')}</p>
        <button type="button" onclick={onrefresh}>{t($locale, 'rooms.refresh')}</button>
    {:else if experts.length === 0}
        <p class="expert-popup-empty">{t($locale, 'rooms.noExperts')}</p>
    {:else}
        {#each experts as exp, idx (exp.id)}
            {@const expPalette = resolveAccent(exp.id, exp.name, exp.color)}
            <button
                type="button"
                role="option"
                class="expert-option"
                class:highlighted={idx === highlightIdx}
                aria-selected={idx === highlightIdx}
                onclick={() => onselect(exp)}
            >
                <span class="expert-option-name">
                    <span class="expert-dot" style:background={expPalette.accent} aria-hidden="true"></span>
                    @{exp.name}
                </span>
                {#if exp.description}
                    <small class="muted">{exp.description}</small>
                {/if}
            </button>
        {/each}
    {/if}
    <div class="expert-popup-footer">
        <button
            type="button"
            class="expert-manage-btn"
            onclick={onmanage}
        >
            {t($locale, 'rooms.manageExperts')}
        </button>
    </div>
</div>

<style>
    .expert-popup {
        position: absolute;
        left: 0;
        width: min(100%, 380px);
        bottom: calc(100% + 6px);
        max-height: 280px;
        overflow-y: auto;
        padding: 8px;
        border-radius: 16px;
        border: 1px solid var(--dialog-border);
        background: var(--dialog-bg, var(--surface));
        box-shadow: var(--dialog-shadow);
        z-index: 20;
        display: flex;
        flex-direction: column;
        gap: 4px;
    }
    .expert-popup-empty {
        margin: 0;
        padding: 8px 10px;
        font-size: 12px;
        color: var(--muted);
    }
    .expert-option {
        display: flex;
        flex-direction: column;
        align-items: flex-start;
        gap: 3px;
        flex-shrink: 0;
        height: auto;
        min-height: unset;
        width: 100%;
        padding: 8px 10px;
        border: 1px solid transparent;
        border-radius: 10px;
        background: transparent;
        line-height: 1.4;
        white-space: normal;
        text-align: left;
        cursor: pointer;
    }
    .expert-option small {
        line-height: 1.4;
        white-space: normal;
        overflow-wrap: anywhere;
    }
    .expert-option:hover,
    .expert-option.highlighted {
        background: var(--choice-hover-bg);
        border-color: var(--choice-border);
    }
    .expert-option-name {
        display: inline-flex;
        align-items: center;
        gap: 6px;
        font-size: 13px;
        font-weight: 600;
    }
    .expert-dot {
        display: inline-block;
        width: 8px;
        height: 8px;
        border-radius: 999px;
        background: var(--expert-accent, var(--info));
        flex: none;
    }
    .expert-popup-footer {
        border-top: 1px solid var(--border);
        margin-top: 4px;
        padding-top: 6px;
    }
    .expert-manage-btn {
        width: 100%;
        min-height: 32px;
        padding: 4px 10px;
        border-radius: 7px;
        font-size: 12px;
        text-align: center;
    }
    .muted {
        color: var(--muted);
    }
</style>
