<script lang="ts">
    import { fly } from 'svelte/transition';
    import { locale, t } from '../../lib/i18n';
    import { expertDisplay, type V2Expert, type ExpertLabels } from '../../lib/v2Chat';

    let {
        experts,
        labels,
        hasFilter,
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
        labels: ExpertLabels;
        hasFilter: boolean;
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

<div bind:this={popupEl} class="expert-popup" role="listbox" aria-label={t($locale, 'rooms.experts')} aria-busy={loading} transition:fly={{ y: 6, duration: 150 }}>
    {#if loading && (!experts.length || !labels.size)}
        <p class="expert-popup-empty">{t($locale, 'rooms.loading')}</p>
    {:else if failed}
        <p class="expert-popup-empty">{t($locale, 'rooms.expertCatalogUnavailable')}</p>
        <button type="button" onclick={onrefresh}>{t($locale, 'rooms.refresh')}</button>
    {:else if experts.length === 0}
        <p class="expert-popup-empty">{t($locale, hasFilter ? 'capability.noMatches' : 'rooms.noExperts')}</p>
    {:else}
        {#each experts as exp, idx (exp.id)}
            {@const display = expertDisplay(exp, labels, $locale)}
            {@const expPalette = resolveAccent(exp.id, exp.name, exp.color)}
            <button
                type="button"
                role="option"
                class="expert-option"
                disabled={loading}
                class:highlighted={idx === highlightIdx}
                aria-selected={idx === highlightIdx}
                style:--expert-accent={expPalette.accent}
                onclick={() => onselect(exp)}
            >
                <span class="expert-option-avatar" aria-hidden="true">
                    {(Array.from(display.name.trim())[0] || 'E').toUpperCase()}
                </span>
                <span class="expert-option-body">
                    <span class="expert-option-name">
                        {#if display.name !== exp.name}{display.name} · {/if}@{exp.name}
                        {#if exp.executionBackend && exp.executionBackend !== 'nola'}
                            <span class="expert-backend-pill">{exp.executionBackend}</span>
                        {/if}
                    </span>
                    {#if display.description}
                        <small class="muted">{display.description}</small>
                    {/if}
                </span>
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
        flex-direction: row;
        align-items: center;
        gap: 10px;
        flex-shrink: 0;
        height: auto;
        min-height: unset;
        width: 100%;
        padding: 8px 10px;
        border: 1px solid transparent;
        border-radius: 11px;
        background: transparent;
        line-height: 1.4;
        white-space: normal;
        text-align: left;
        cursor: pointer;
        transition: background-color 120ms ease, border-color 120ms ease;
    }
    .expert-option-avatar {
        width: 28px;
        height: 28px;
        flex: none;
        border-radius: 9px;
        display: inline-flex;
        align-items: center;
        justify-content: center;
        font-size: 12px;
        font-weight: 650;
        color: var(--expert-accent, var(--info));
        background: color-mix(in srgb, var(--expert-accent, var(--info)) 14%, transparent);
        border: 1px solid color-mix(in srgb, var(--expert-accent, var(--info)) 28%, transparent);
    }
    .expert-option-body {
        display: flex;
        flex-direction: column;
        gap: 2px;
        min-width: 0;
        flex: 1;
    }
    .expert-option small {
        line-height: 1.38;
        white-space: normal;
        overflow-wrap: anywhere;
        display: -webkit-box;
        -webkit-line-clamp: 2;
        line-clamp: 2;
        -webkit-box-orient: vertical;
        overflow: hidden;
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
        flex-wrap: wrap;
    }
    .expert-backend-pill {
        padding: 1px 6px;
        border-radius: 999px;
        font-size: 10.5px;
        font-weight: 500;
        color: var(--muted);
        background: var(--canvas);
        border: 1px solid var(--border);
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
