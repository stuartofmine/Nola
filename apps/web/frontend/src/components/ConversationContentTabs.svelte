<script lang="ts">
    import { tick, untrack, type Snippet } from 'svelte';
    import { locale, t } from '../lib/i18n';
    import { isImeComposingKeyEvent } from '../lib/ime';
    import { visibleTabScrollLeft } from '../lib/settingsTabVisibility';
    import { conversationTabKey, contentTabDomId, isConnectionsPage, type ConversationContentTabs } from '../lib/conversationContentTabs';
    import PrototypeIcon from './PrototypeIcon.svelte';
    import VerifyNodesStatusIndicator from './VerifyNodesStatusIndicator.svelte';

    type PrimarySectionMeta = {
        icon: 'models' | 'puzzle' | 'automation' | 'brain' | 'settings' | 'person' | 'host';
        labelKey: string;
        subtitleKey?: string;
    };

    function primarySectionForPath(path: string): PrimarySectionMeta | null {
        let pathname = path;
        try {
            pathname = new URL(path, 'http://nola.invalid').pathname;
        } catch {
            // Keep raw path when URL parsing fails.
        }
        if (pathname === '/bots') {
            return { icon: 'person', labelKey: 'shell.nav.bots', subtitleKey: 'botEditor.summary' };
        }
        if (pathname === '/models' || pathname.startsWith('/models/')) {
            return { icon: 'models', labelKey: 'shell.nav.models', subtitleKey: 'models.subtitle' };
        }
        if (pathname === '/capabilities' || pathname === '/experts') {
            return { icon: 'puzzle', labelKey: 'shell.quickNav.expertsSkills', subtitleKey: 'capability.subtitle' };
        }
        if (pathname === '/automations' || pathname === '/scheduled-actions') {
            return { icon: 'automation', labelKey: 'shell.nav.automation', subtitleKey: 'automation.subtitle' };
        }
        if (pathname === '/data-sources') {
            return { icon: 'brain', labelKey: 'shell.quickNav.memoryData', subtitleKey: 'data_sources.header.subtitle' };
        }
        if (isConnectionsPage(pathname)) {
            return { icon: 'host', labelKey: 'settings.connections.tabTitle' };
        }
        if (pathname === '/settings') {
            return { icon: 'settings', labelKey: 'shell.settings' };
        }
        return null;
    }

    let {
        state: tabsState,
        title,
        modelPicker,
        pageTitles = {},
        ownerKey,
        conversationId = null,
        conversationActive = false,
        canRename = false,
        onselect,
        onclose,
        onrename,
    }: {
        state: ConversationContentTabs;
        title: string;
        modelPicker?: Snippet;
        pageTitles?: Record<string, string>;
        ownerKey: string;
        conversationId?: string | null;
        conversationActive?: boolean;
        canRename?: boolean;
        onselect?: (key: string) => void;
        onclose?: (key: string) => void | Promise<void>;
        onrename?: (conversationId: string, nextTitle: string) => Promise<string | undefined | void> | void;
    } = $props();

    let renameTarget = $state<{ id: string; baseline: string } | null>(null);
    let draftTitle = $state('');
    let renaming = $state(false);
    let renameInput = $state<HTMLInputElement>();
    let renameCompositionEndMs = 0;

    const isConversationSelected = $derived(tabsState.selected === conversationTabKey);
    const activeItem = $derived(tabsState.items.find(item => item.key === tabsState.selected));
    const activePrimarySection = $derived(
        activeItem?.kind === 'page' ? primarySectionForPath(activeItem.path) : null,
    );
    const secondaryItems = $derived(
        tabsState.items.filter(
            item => item.kind === 'pdf' || (item.kind === 'page' && !primarySectionForPath(item.path)),
        ),
    );
    const hasSecondaryTabs = $derived(!activePrimarySection && secondaryItems.length > 0);
    function labelForTab(item: ConversationContentTabs['items'][number]): string {
        return item.kind === 'pdf'
            ? item.resource.displayName
            : pageTitles[item.path] ?? t($locale, item.titleKey);
    }
    const displayTitle = $derived.by(() => {
        if (isConversationSelected || !activeItem) return title;
        return labelForTab(activeItem);
    });
    const activeDomKey = $derived(activeItem ? activeItem.key : conversationTabKey);
    let tabStrip = $state<HTMLDivElement>();

    $effect(() => {
        const rail = tabStrip;
        if (!rail) return;
        activeDomKey;
        secondaryItems.length;
        const active = rail.querySelector<HTMLElement>('.content-tab-pill.active');
        if (!active) return;
        // A locale change, sidebar resize or newly opened tab can move the
        // selection. Reveal the whole pill without scrolling the content pane.
        const observer = new ResizeObserver(() => {
            if (!rail.clientWidth || rail.scrollWidth <= rail.clientWidth) return;
            const bounds = rail.getBoundingClientRect();
            const pill = active.getBoundingClientRect();
            rail.scrollLeft = visibleTabScrollLeft(rail.scrollLeft, bounds.left, bounds.right, pill.left, pill.right);
        });
        observer.observe(rail);
        for (const child of rail.children) observer.observe(child);
        return () => observer.disconnect();
    });

    $effect(() => {
        if (renameTarget && (!canRename || !isConversationSelected || conversationId !== renameTarget.id)) {
            untrack(() => { renameTarget = null; });
        }
    });

    export async function beginRename() {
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

<div class="topbar-title-bar" class:has-tabs={hasSecondaryTabs}>
    {#if !isConversationSelected && (activePrimarySection || hasSecondaryTabs)}
        <button
            type="button"
            class="back-to-chat-btn"
            title={t($locale, 'chatPage.backToChat')}
            aria-label={t($locale, 'chatPage.backToChat')}
            onclick={() => onselect?.(conversationTabKey)}
        >
            <svg aria-hidden="true" viewBox="0 0 16 16"><path d="M10 3.5L5.5 8 10 12.5" /></svg>
            <span>{t($locale, 'chatPage.backToChat')}</span>
        </button>
    {/if}
    {#if activePrimarySection}
        <div class="section-header-title" id={contentTabDomId('tab', ownerKey, activeDomKey)}>
            <PrototypeIcon name={activePrimarySection.icon} size={18} />
            <div class="section-title-copy">
                <h1 class="section-title-text" title={t($locale, activePrimarySection.labelKey)}>
                    {t($locale, activePrimarySection.labelKey)}
                </h1>
                {#if activePrimarySection.subtitleKey}
                    <p class="section-subtitle-text" title={t($locale, activePrimarySection.subtitleKey)}>
                        {t($locale, activePrimarySection.subtitleKey)}
                    </p>
                {/if}
            </div>
        </div>
    {:else if isConversationSelected && renameTarget && conversationId === renameTarget.id && canRename}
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
                oncompositionend={() => { renameCompositionEndMs = Date.now(); }}
                onkeydown={event => {
                    if (isImeComposingKeyEvent(event, renameCompositionEndMs)) {
                        if (event.key === 'Enter') event.preventDefault();
                        return;
                    }
                    if (event.key === 'Escape') {
                        event.preventDefault();
                        renameTarget = null;
                    }
                }}
            />
        </form>
    {:else if hasSecondaryTabs}
        {#if modelPicker}
            <div class="phone-model">{@render modelPicker()}</div>
        {/if}
        <div class="content-tab-strip" bind:this={tabStrip} role="tablist" aria-label={t($locale, 'shell.workspace')}>
            <div class="content-tab-pill" class:active={isConversationSelected}>
                <button
                    type="button"
                    role="tab"
                    id={contentTabDomId('tab', ownerKey, conversationTabKey)}
                    class="content-tab-btn"
                    aria-selected={isConversationSelected}
                    title={title}
                    onclick={() => onselect?.(conversationTabKey)}
                    ondblclick={() => { if (isConversationSelected && canRename) void beginRename(); }}
                >
                    <span class="content-tab-label">{modelPicker ? t($locale, 'chatPage.backToChat') : title}</span>
                </button>
                {#if isConversationSelected && canRename}
                    <button
                        type="button"
                        class="edit-hint tab-edit-hint"
                        title={t($locale, 'chatConversations.rename')}
                        aria-label={t($locale, 'chatConversations.rename')}
                        onclick={() => void beginRename()}
                    >
                        <svg aria-hidden="true" viewBox="0 0 16 16"><path d="M11.5 2.5a1.4 1.4 0 0 1 2 2L5 13l-3 .7.7-3z" /></svg>
                    </button>
                {/if}
            </div>
            {#each secondaryItems as item (item.key)}
                {@const tabLabel = labelForTab(item)}
                {@const isSelected = tabsState.selected === item.key}
                <div class="content-tab-pill" class:active={isSelected}>
                    <button
                        type="button"
                        role="tab"
                        id={contentTabDomId('tab', ownerKey, item.key)}
                        class="content-tab-btn"
                        aria-selected={isSelected}
                        title={tabLabel}
                        onclick={() => onselect?.(item.key)}
                    >
                        <span class="content-tab-label">{tabLabel}</span>
                    </button>
                    <button
                        type="button"
                        class="tab-close-btn"
                        title={t($locale, 'chatPage.closeTab')}
                        aria-label={`${t($locale, 'chatPage.closeTab')}: ${tabLabel}`}
                        onclick={() => void onclose?.(item.key)}
                    >×</button>
                </div>
            {/each}
        </div>
    {:else}
        <div class="title-group">
            {#if modelPicker}
                <div class="phone-model" id={contentTabDomId('tab', ownerKey, activeDomKey)}>
                    {@render modelPicker()}
                </div>
            {:else}
                <h1
                    id={contentTabDomId('tab', ownerKey, activeDomKey)}
                    class="topbar-title-text"
                    title={displayTitle}
                ><span role="presentation" ondblclick={() => { if (isConversationSelected && canRename) void beginRename(); }}>{displayTitle}</span></h1>
            {/if}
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
    <div class="topbar-nodes-trailing">
        <VerifyNodesStatusIndicator {conversationId} {conversationActive} />
    </div>
</div>

<style>
    .topbar-title-bar {
        display: flex;
        align-items: center;
        gap: 8px;
        flex: 1;
        min-width: 0;
        padding-inline: 4px;
    }
    .topbar-nodes-trailing {
        margin-left: auto;
        display: inline-flex;
        align-items: center;
        flex: none;
    }
    .section-header-title {
        display: inline-flex;
        align-items: center;
        gap: 10px;
        min-width: 0;
        max-width: 100%;
        color: var(--content);
    }
    .section-header-title :global(svg) {
        flex: none;
        color: var(--muted);
    }
    .section-title-copy {
        display: flex;
        flex-direction: column;
        justify-content: center;
        gap: 1px;
        min-width: 0;
    }
    .section-title-text {
        margin: 0;
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        font-size: 15px;
        font-weight: 600;
        letter-spacing: -0.015em;
        line-height: 1.2;
        color: var(--content);
    }
    .section-subtitle-text {
        margin: 0;
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        font-size: 11.5px;
        font-weight: 400;
        line-height: 1.25;
        color: var(--muted);
    }
    @media (max-width: 600px) {
        .section-subtitle-text {
            display: none;
        }
    }
    .back-to-chat-btn {
        flex: none;
        display: inline-flex;
        align-items: center;
        gap: 4px;
        min-height: 36px;
        min-width: 0;
        padding: 0 12px 0 8px;
        border: 1px solid var(--glass-rim);
        border-radius: 999px;
        background: var(--glass-bg);
        color: var(--content);
        font-size: 12.5px;
        font-weight: 500;
        white-space: nowrap;
        cursor: pointer;
    }
    .back-to-chat-btn:focus-visible { outline: 2px solid var(--info); outline-offset: 2px; }
    @media (max-width: 760px), (pointer: coarse) {
        .back-to-chat-btn { min-height: 44px; }
    }
    @media (max-width: 360px) {
        .back-to-chat-btn { width: 44px; padding: 0; justify-content: center; }
        .back-to-chat-btn span { display: none; }
    }
    .back-to-chat-btn:hover {
        background: var(--composer-pill-hover-bg);
    }
    .back-to-chat-btn svg {
        width: 14px;
        height: 14px;
        fill: none;
        stroke: currentColor;
        stroke-width: 1.75;
        stroke-linecap: round;
        stroke-linejoin: round;
    }
    .content-tab-strip {
        display: flex;
        align-items: center;
        gap: 4px;
        flex: 1;
        min-width: 0;
        overflow-x: auto;
        scrollbar-width: none;
    }
    .content-tab-strip::-webkit-scrollbar {
        display: none;
    }
    .content-tab-pill {
        display: inline-flex;
        align-items: center;
        gap: 2px;
        max-width: min(220px, 100%);
        min-width: 0;
        height: 30px;
        padding: 0 4px 0 10px;
        border: 1px solid transparent;
        border-radius: 999px;
        background: transparent;
        color: var(--muted);
        flex: 0 0 auto;
        transition: background-color 120ms ease, border-color 120ms ease, color 120ms ease;
    }
    .content-tab-pill:hover {
        background: var(--composer-pill-hover-bg);
        color: var(--content);
    }
    .content-tab-pill.active {
        background: var(--accent-subtle);
        border-color: var(--hairline);
        color: var(--content);
        font-weight: 600;
    }
    .content-tab-btn {
        display: inline-flex;
        align-items: center;
        min-width: 0;
        min-height: 26px;
        height: 26px;
        padding: 0 4px 0 0;
        border: 0;
        border-radius: 999px;
        background: transparent;
        color: inherit;
        font: inherit;
        font-size: 12.5px;
        cursor: pointer;
    }
    .content-tab-btn:hover {
        background: transparent;
        border-color: transparent;
    }
    .content-tab-label {
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }
    .tab-close-btn {
        flex: none;
        display: inline-flex;
        align-items: center;
        justify-content: center;
        width: 22px;
        height: 22px;
        min-width: 22px;
        min-height: 22px;
        padding: 0;
        border: 0;
        border-radius: 999px;
        background: transparent;
        color: var(--muted);
        font-size: 14px;
        line-height: 1;
        cursor: pointer;
    }
    .tab-close-btn:hover {
        background: var(--control-hover-bg);
        color: var(--content);
    }
    .content-tab-pill .tab-edit-hint {
        opacity: 0.72;
        width: 22px;
        height: 22px;
        min-width: 22px;
        min-height: 22px;
    }
    .phone-model {
        min-width: 0;
        display: flex;
        justify-content: center;
    }
    @media (max-width: 600px) {
        .topbar-title-bar:has(.phone-model) .edit-hint { display: none; }
        .topbar-title-bar:has(.phone-model) { gap: 2px; padding-inline: 0; }
        .phone-model { flex: 1; container: phone-model / inline-size; }
    }
    .title-group:has(.phone-model) { flex: 1; justify-content: center; }
    .phone-model :global(.runtime-picker-wrap) { min-width: 0; flex: 0 1 auto; }
    .phone-model :global(.runtime-pill-trigger) {
        min-height: 44px;
        padding-inline: 4px;
        background: transparent;
        font-size: 14px;
        font-weight: 600;
    }
    @container phone-model (width < 150px) {
        .phone-model :global(.runtime-effort-badge),
        .phone-model :global(.runtime-sep),
        .phone-model :global(.runtime-engine-name) { display: none; }
        .phone-model :global(.runtime-pill-trigger) { gap: 2px; padding-inline: 0; }
    }
    @container phone-model (width < 100px) {
        .phone-model :global(.runtime-model-name) {
            font-size: .8125rem;
            line-height: 1.2;
            white-space: normal;
            text-wrap: balance;
            overflow-wrap: anywhere;
            display: -webkit-box;
            -webkit-box-orient: vertical;
            -webkit-line-clamp: 2;
            line-clamp: 2;
        }
    }
    @container phone-model (width < 70px) {
        .phone-model :global(.runtime-caret) { display: none; }
        .phone-model :global(.runtime-pill-trigger) { background: var(--control-bg); }
    }
    .title-group {
        display: inline-flex;
        align-items: center;
        gap: 6px;
        min-width: 0;
        max-width: 100%;
    }
    @media (min-width: 761px) {
        .topbar-title-text {
            padding: 5px 13px;
            border: 1px solid var(--hairline);
            border-radius: 999px;
            background: var(--canvas);
        }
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
    @media (max-width: 600px) {
        .topbar-title-bar { padding-inline: 0; }
        .title-group { gap: 2px; }
        .back-to-chat-btn ~ .content-tab-strip > .content-tab-pill:first-child { display: none; }
        .content-tab-pill { height: 42px; padding-inline: 12px 0; }
        .content-tab-btn { min-height: 40px; }
        .tab-close-btn { min-width: 40px; min-height: 40px; font-size: 17px; }
    }
    @media (pointer: coarse) {
        .edit-hint {
            min-width: 44px;
            min-height: 44px;
            opacity: 0.85;
        }
    }
</style>
