<script lang="ts">
    import { flushSync, tick } from 'svelte';
    import { locale, t } from '../lib/i18n';
    import { isImeComposingKeyEvent } from '../lib/ime';
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    import { matchesCommand, type PaletteCommand } from '../lib/commandPalette';
    import PrototypeIcon from './PrototypeIcon.svelte';

    /** Finds chats and commands from the keyboard, like the palette on the Mac. */
    let { commands, chats }: {
        commands: readonly PaletteCommand[];
        chats: (query: string) => readonly PaletteCommand[];
    } = $props();

    const id = $props.id();
    let dialog: HTMLDialogElement;
    let input = $state<HTMLInputElement>();
    let list = $state<HTMLElement>();
    let shown = $state(false);
    let query = $state('');
    let selected = $state(0);
    let compositionEnd = 0;

    const wanted = $derived(query.trim());
    const items = $derived(!shown ? [] : [
        ...chats(wanted),
        ...commands.filter(command => !wanted || matchesCommand(command, wanted, $locale)),
    ]);
    const current = $derived(Math.min(selected, items.length - 1));

    export function toggle() {
        if (dialog.open) { dialog.close(); return; }
        // Keys typed right after the shortcut already belong to the search.
        flushSync(() => { query = ''; selected = 0; shown = true; });
        dialog.showModal();
        input?.focus();
    }

    // Focus returns to where it was before a command moves it elsewhere.
    function choose(item: PaletteCommand | undefined) {
        if (!item) return;
        dialog.close();
        item.run();
    }

    function select(index: number) {
        selected = index;
        void tick().then(() => list?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: 'nearest' }));
    }

    function keydown(event: KeyboardEvent) {
        if (isImeComposingKeyEvent(event, compositionEnd)) return;
        const count = items.length;
        const page = 8;
        if (event.key === 'Enter') choose(items[current]);
        else if (!count) return;
        else if (event.key === 'ArrowDown') select((current + 1) % count);
        else if (event.key === 'ArrowUp') select((current - 1 + count) % count);
        else if (event.key === 'PageDown') select(Math.min(current + page, count - 1));
        else if (event.key === 'PageUp') select(Math.max(current - page, 0));
        else return;
        event.preventDefault();
    }
</script>

<dialog bind:this={dialog} class="command-palette" aria-label={t($locale, 'commandPalette.title')} data-testid="command-palette"
    use:dialogBackdropDismiss={() => dialog.close()} onclose={() => { shown = dialog.open; }}>
    {#if shown}
        <div class="palette-search">
            <PrototypeIcon name="search" size={16} />
            <input bind:this={input} bind:value={query} type="text" role="combobox" autocomplete="off" autocapitalize="off" spellcheck="false" enterkeyhint="go"
                aria-expanded="true" aria-controls={`${id}-list`} aria-autocomplete="list" aria-activedescendant={items.length ? `${id}-${current}` : undefined}
                aria-label={t($locale, 'commandPalette.search')} placeholder={t($locale, 'commandPalette.search')}
                oninput={() => { selected = 0; if (list) list.scrollTop = 0; }} onkeydown={keydown} oncompositionend={() => { compositionEnd = Date.now(); }} />
            <span class="palette-keys" aria-hidden="true"><kbd>↑↓</kbd><kbd>↩</kbd><kbd>esc</kbd></span>
        </div>
        <!-- The search field keeps the focus and moves the selection. -->
        <div class="palette-list" id={`${id}-list`} bind:this={list} role="listbox" aria-label={t($locale, 'commandPalette.title')}>
            {#each items as item, index (item.id)}
                {#if item.section !== items[index - 1]?.section}<div class="palette-section" role="presentation">{item.section}</div>{/if}
                <!-- svelte-ignore a11y_click_events_have_key_events -->
                <div id={`${id}-${index}`} class="palette-row" role="option" tabindex="-1" aria-selected={index === current} data-command={item.id}
                    onpointermove={() => { if (selected !== index) selected = index; }} onmousedown={event => event.preventDefault()} onclick={() => choose(item)}>
                    <PrototypeIcon name={item.icon} size={16} />
                    <span class="palette-text"><span class="palette-label">{item.label}</span>{#if item.detail}<small>{item.detail}</small>{/if}</span>
                    {#if item.shortcut}<kbd class="palette-shortcut">{item.shortcut}</kbd>{/if}
                </div>
            {:else}
                <div class="palette-empty" role="status"><PrototypeIcon name="search" size={20} />{t($locale, 'commandPalette.noResults')}</div>
            {/each}
        </div>
    {/if}
</dialog>

<style>
    .command-palette {
        width: min(calc(100% - 32px), clamp(480px, 48vw, 640px)); max-width: none; height: min(calc(100dvh - 32px), clamp(380px, 58dvh, 600px));
        margin-block: max(16px, 12dvh) auto; padding: 0; overflow: hidden;
    }
    .command-palette:modal { display: flex; flex-direction: column; }
    .palette-search { display: flex; align-items: center; gap: 10px; flex: none; height: 52px; padding: 0 16px; border-bottom: 1px solid var(--hairline); color: var(--muted); }
    .palette-search input {
        flex: 1; min-width: 0; height: 100%; min-height: 0; padding: 0; border: 0; border-radius: 0; outline: none;
        background: transparent; box-shadow: none; color: var(--content); font-size: var(--text-section);
    }
    .palette-keys { display: flex; gap: 5px; }
    kbd { flex: none; font-family: inherit; font-size: var(--text-micro); font-weight: 550; color: var(--muted); }
    .palette-keys kbd { padding: 2px 6px; border-radius: 5px; background: var(--row-hover); }
    .palette-list { flex: 1; min-height: 0; padding: 4px 8px 8px; overflow-y: auto; overscroll-behavior: contain; scroll-padding-block: 30px 8px; }
    .palette-section { padding: 10px 10px 4px; font-size: var(--text-caption); font-weight: 600; color: var(--muted); }
    .palette-row { display: flex; align-items: center; gap: 11px; min-height: 36px; padding: 4px 10px; box-sizing: border-box; border-radius: 10px; color: var(--muted); cursor: default; }
    .palette-row[aria-selected='true'] { background: var(--row-selected); }
    .palette-row[aria-selected='true'] > :global(.prototype-icon) { color: var(--accent, var(--primary)); }
    .palette-text { flex: 1; min-width: 0; display: grid; }
    .palette-text > * { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .palette-label { font-size: var(--text-panel); font-weight: 500; line-height: 1.25rem; color: var(--content); }
    .palette-text small { font-size: var(--text-caption); line-height: 1rem; }
    .palette-empty { display: grid; justify-items: center; gap: 10px; padding: 56px 16px; font-size: var(--text-detail); color: var(--muted); }
    @media (pointer: coarse) { .palette-row { min-height: 44px; } .palette-keys { display: none; } }
    @media (max-width: 760px) { .command-palette { width: calc(100% - 24px); margin-top: 12px; } .palette-search input { font-size: 1rem; } }
    @media (forced-colors: active) { .palette-row[aria-selected='true'] { outline: 2px solid Highlight; outline-offset: -2px; } }
</style>
