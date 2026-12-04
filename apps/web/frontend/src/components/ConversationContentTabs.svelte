<script lang="ts">
    import { tick, untrack } from 'svelte';
    import { locale, t } from '../lib/i18n';
    import { conversationTabKey, contentTabDomId, type ConversationContentTabs } from '../lib/conversationContentTabs';

    let {
        state: tabsState,
        title,
        pageTitles = {},
        ownerKey,
        conversationId = null,
        canRename = false,
        onrename,
    }: {
        state: ConversationContentTabs;
        title: string;
        pageTitles?: Record<string, string>;
        ownerKey: string;
        conversationId?: string | null;
        canRename?: boolean;
        onselect?: (key: string) => void;
        onclose?: (key: string) => void | Promise<void>;
        onrename?: (conversationId: string, nextTitle: string) => Promise<string | undefined | void> | void;
    } = $props();

    let renameTarget = $state<{ id: string; baseline: string } | null>(null);
    let draftTitle = $state('');
    let renaming = $state(false);
    let renameInput = $state<HTMLInputElement>();

    const isConversationSelected = $derived(tabsState.selected === conversationTabKey);
    const activeItem = $derived(tabsState.items.find(item => item.key === tabsState.selected));
    const displayTitle = $derived.by(() => {
        if (isConversationSelected || !activeItem) return title;
        return activeItem.kind === 'pdf'
            ? activeItem.resource.displayName
            : pageTitles[activeItem.path] ?? t($locale, activeItem.titleKey);
    });
    const activeDomKey = $derived(activeItem ? activeItem.key : conversationTabKey);

    $effect(() => {
        if (renameTarget && (!canRename || !isConversationSelected || conversationId !== renameTarget.id)) {
            untrack(() => { renameTarget = null; });
        }
    });

    async function beginRename() {
        if (!canRename || !isConversationSelected || !conversationId || renaming) return;
        renameTarget = { id: conversationId, baseline: title };
        draftTitle = title;
        await tick();
        renameInput?.focus();
        renameInput?.select();
    }

    async function commitRename(closeOnFailure = false) {
        const target = renameTarget;
        if (!target || renaming || !onrename) { renameTarget = null; return; }
        const trimmed = draftTitle.trim();
        if (!trimmed || trimmed === target.baseline) { renameTarget = null; return; }
        renaming = true;
        try {
            const failure = await onrename(target.id, trimmed);
            if (!failure || closeOnFailure) renameTarget = null;
        } catch {
            if (closeOnFailure) renameTarget = null;
        } finally {
            renaming = false;
        }
    }
</script>

<div class="topbar-title-bar">
    {#if isConversationSelected && renameTarget && conversationId === renameTarget.id && canRename}
        <form class="title-rename" onsubmit={event => { event.preventDefault(); void commitRename(); }}>
            <input
                bind:this={renameInput}
                bind:value={draftTitle}
                disabled={renaming}
                aria-label={t($locale, 'chatConversations.titleField')}
                onblur={() => {
                    if (!renaming && renameTarget) {
                        const next = draftTitle.trim();
                        if (next && next !== renameTarget.baseline) void commitRename(true);
                        else renameTarget = null;
                    }
                }}
                onkeydown={event => {
                    if (event.key === 'Escape') {
                        event.preventDefault();
                        renameTarget = null;
                    }
                }}
            />
        </form>
    {:else}
        <div class="title-group">
            <h1
                id={contentTabDomId('tab', ownerKey, activeDomKey)}
                class="topbar-title-text"
                title={displayTitle}
            ><span role="presentation" ondblclick={() => { if (isConversationSelected && canRename) void beginRename(); }}>{displayTitle}</span></h1>
            {#if isConversationSelected && canRename}
                <button
                    type="button"
                    class="edit-hint"
                    title={t($locale, 'chatConversations.rename')}
                    aria-label={t($locale, 'chatConversations.rename')}
                    onclick={() => void beginRename()}
                >
                    <svg aria-hidden="true" viewBox="0 0 16 16"><path d="M11.5 2.5a1.4 1.4 0 0 1 2 2L5 13l-3 .7.7-3z" /></svg>
                </button>
            {/if}
        </div>
    {/if}
</div>

<style>
    .topbar-title-bar {
        display: flex;
        align-items: center;
        flex: 1;
        min-width: 0;
        padding-inline: 4px;
    }
    .title-group {
        display: inline-flex;
        align-items: center;
        gap: 6px;
        min-width: 0;
        max-width: 100%;
    }
    .topbar-title-text {
        margin: 0;
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        font-size: 14px;
        font-weight: 600;
        letter-spacing: -0.01em;
        color: var(--content);
        line-height: 1.3;
    }
    .edit-hint {
        flex: none;
        display: inline-flex;
        align-items: center;
        justify-content: center;
        width: 24px;
        height: 24px;
        min-height: 24px;
        min-width: 24px;
        padding: 0;
        border: 0;
        border-radius: 999px;
        background: transparent;
        color: var(--muted);
        opacity: 0;
        cursor: pointer;
        transition: opacity 120ms ease, color 120ms ease, background-color 120ms ease;
    }
    .edit-hint:hover {
        color: var(--content);
        background: var(--composer-pill-hover-bg);
    }
    .edit-hint svg {
        width: 13px;
        height: 13px;
        fill: none;
        stroke: currentColor;
        stroke-width: 1.5;
        stroke-linecap: round;
        stroke-linejoin: round;
    }
    .title-group:hover .edit-hint,
    .title-group:focus-within .edit-hint {
        opacity: 1;
    }
    .title-rename {
        display: flex;
        align-items: center;
    }
    .title-rename input {
        min-height: 32px;
        height: 32px;
        width: min(280px, 44vw);
        padding: 2px 12px;
        border: 1px solid var(--input-focus-border);
        border-radius: 999px;
        background: var(--glass-bg);
        color: var(--content);
        font-size: 13.5px;
    }
    @media (pointer: coarse) {
        .edit-hint {
            min-width: 44px;
            min-height: 44px;
            opacity: 0.85;
        }
    }
</style>
