<script lang="ts">
    import { onMount, tick } from 'svelte';
    import { locale, t } from '../lib/i18n';
    import { ApiError, conversationActionError } from '../lib/api';
    import { dialogBackdropDismiss } from '../lib/dialogBackdrop';
    import { workspaceDialog } from '../lib/workspacePageLocation';
    import { handoffDirectory, type HandoffRow, type HandoffSource } from '../lib/handoffDirectory';
    import { isRelayTransportActive, relayTransportRevision } from '../lib/relayTransport';
    import PrototypeIcon from './PrototypeIcon.svelte';
    import ChatHandoffLock from './ChatHandoffLock.svelte';

    let { hostName, ownedId, onclose, onacquire }: {
        hostName: string;
        ownedId?: string;
        onclose: () => void;
        onacquire: (id: string, source: HandoffSource, signal: AbortSignal) => Promise<string | undefined>;
    } = $props();

    const ownDialog = workspaceDialog();
    const controller = new AbortController();
    const transport = relayTransportRevision();
    let dialog: HTMLDialogElement;
    let heading: HTMLHeadingElement;
    let backButton = $state<HTMLButtonElement>();
    let opener: HTMLButtonElement | undefined;
    let rows = $state.raw<HandoffRow[]>([]);
    let source: HandoffSource = {};
    let offset = 0;
    let hasMore = $state(false);
    let loading = $state(false);
    let busy = $state(false);
    let error = $state('');
    let selected = $state.raw<HandoffRow>();
    let resizing: Animation | undefined;
    let name = $state('');
    let search = $state('');
    const computer = $derived(name || hostName || (isRelayTransportActive() ? 'Nola' : location.host));
    const title = (row: HandoffRow) => row.title || t($locale, 'shell.conversations.new');
    const format = $derived(new Intl.DateTimeFormat($locale, { dateStyle: 'short', timeStyle: 'short' }));
    const when = (row: HandoffRow) => Number.isFinite(row.updated) ? format.format(row.updated) : '—';
    const duplicates = $derived.by(() => {
        const seen = new Set<string>(), repeated = new Set<string>();
        for (const row of rows) {
            const text = title(row);
            if (seen.has(text)) repeated.add(text);
            seen.add(text);
        }
        return repeated;
    });
    const filtered = $derived.by(() => {
        const q = search.trim().toLocaleLowerCase($locale);
        return q ? rows.filter(row => [title(row), row.bot, row.project, row.id].some(
            value => value.toLocaleLowerCase($locale).includes(q))) : rows;
    });

    onMount(() => {
        const root = dialog;
        root.showModal();
        heading.focus({ preventScroll: true });
        void load();
        return () => { controller.abort(); resizing?.cancel(); root.close(); };
    });

    async function load(append = false) {
        if (loading || busy) return;
        loading = true;
        error = '';
        try {
            const page = await handoffDirectory(append ? offset : 0, controller.signal);
            if (controller.signal.aborted) return;
            if (transport !== relayTransportRevision() ||
                (append && (page.source.hostId !== source.hostId || page.source.epoch !== source.epoch))) {
                rows = []; hasMore = false;
                throw new Error();
            }
            name = page.name;
            source = page.source;
            const byId = new Map((append ? rows : []).map(row => [row.id, row]));
            for (const row of page.rows) byId.set(row.id, row);
            hasMore = page.hasMore && (!append || byId.size > rows.length);
            offset = (append ? offset : 0) + page.rows.length;
            rows = [...byId.values()];
        } catch {
            if (!controller.signal.aborted) error = t($locale, 'chatConversations.loadFailed');
        } finally { loading = false; }
    }

    async function showReview(row?: HandoffRow) {
        // The directory stays mounted to preserve its search and scroll position.
        // Measure only on navigation. After the animation CSS owns the size again.
        const from = dialog.offsetHeight;
        resizing?.cancel();
        selected = row;
        await tick();
        if (!dialog?.open || selected !== row) return;
        const to = dialog.offsetHeight;
        if (from === to) return;
        const motion = getComputedStyle(dialog);
        const duration = Number.parseFloat(motion.getPropertyValue('--motion-base')) || 0;
        const easing = motion.getPropertyValue('--motion-disclosure').trim() || 'ease-out';
        resizing = dialog.animate?.({ height: [from + 'px', to + 'px'] }, { duration, easing });
    }

    async function choose(row: HandoffRow, button: HTMLButtonElement) {
        if (busy || loading) return;
        if (row.id === ownedId) { onclose(); return; }
        if (row.locked) return;
        error = '';
        opener = button;
        await showReview(row);
        if (selected === row) backButton?.focus({ preventScroll: true });
    }

    async function back() {
        if (busy) return;
        if (!selected) { onclose(); return; }
        error = '';
        await showReview();
        if (selected || controller.signal.aborted) return;
        if (opener?.isConnected && !opener.disabled) opener.focus({ preventScroll: true });
        else heading.focus({ preventScroll: true });
    }

    async function acquire() {
        if (!selected || busy || loading || controller.signal.aborted) return;
        busy = true;
        error = '';
        let refresh = false;
        try {
            if (transport !== relayTransportRevision()) throw new Error();
            error = await onacquire(selected.id, source, controller.signal) ?? '';
        } catch (cause) {
            if (controller.signal.aborted) return;
            refresh = cause instanceof ApiError && [404, 409].includes(cause.status) && cause.code !== 'conversation_busy';
            const fallback = t($locale, 'chatConversations.transferFailed');
            error = cause instanceof ApiError && ['host_identity_mismatch', 'source_store_epoch_mismatch'].includes(cause.code ?? '')
                ? t($locale, 'chatConversations.hostChanged')
                : cause instanceof ApiError ? conversationActionError(cause, fallback) : fallback;
        } finally { busy = false; }
        if (refresh) {
            const reason = error;
            await showReview();
            if (controller.signal.aborted) return;
            await load();
            if (!error) error = reason;
            heading?.focus({ preventScroll: true });
        }
    }
</script>

<dialog bind:this={dialog} use:ownDialog use:dialogBackdropDismiss={back}
    data-testid="handoff-picker" aria-labelledby="handoff-heading" aria-busy={busy || loading}
    oncancel={event => { event.preventDefault(); void back(); }}>
    <header>
        <div class="heading">
            <h2 id="handoff-heading" tabindex="-1" bind:this={heading}>
                {t($locale, selected ? 'chatConversations.acquire' : 'chatConversations.computerChats')}
            </h2>
            <span class="host" title={computer}><PrototypeIcon name="host" size={16} /><bdi>{computer}</bdi></span>
        </div>
        {#if !selected}
            <button type="button" class="refresh" disabled={loading} onclick={() => load()}
                title={t($locale, 'chatConversations.refresh')} aria-label={t($locale, 'chatConversations.refresh')}>
                <svg aria-hidden="true" viewBox="0 0 24 24" width="19" height="19" fill="none"
                    stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
                    <path d="M20 7v5h-5M20 12a8 8 0 1 0-2 5" />
                </svg>
            </button>
            <button type="button" class="close" aria-label={t($locale, 'a2ui.close')} onclick={onclose}><PrototypeIcon name="close" size={18} /></button>
        {/if}
    </header>
    {#if error}<p role="alert" class="problem">{error}</p>{/if}
    {#if selected}
        <section data-testid="handoff-review">
            <div class="target">
                <strong><bdi>{title(selected)}</bdi></strong>
                <div class="metadata">
                    {#if selected.bot || selected.project}<bdi>{[selected.bot, selected.project].filter(Boolean).join(' · ')}</bdi>{/if}
                    <span>{when(selected)}</span>
                </div>
                <span class="chat-id">{t($locale, 'chatConversations.chatId')} <bdi>{selected.id}</bdi></span>
            </div>
            <p>{t($locale, 'chatConversations.acquireHint')}</p>
            {#if ownedId}<p>{t($locale, 'chatConversations.switchHint')}</p>{/if}
        </section>
        <footer>
            <button type="button" bind:this={backButton} disabled={busy} onclick={back}>{t($locale, 'chatConversations.cancel')}</button>
            <button type="button" class="primary" disabled={busy} onclick={acquire}>
                {t($locale, busy ? 'chatConversations.takingOver' : 'chatConversations.acquireShort')}
            </button>
        </footer>
    {/if}
    <div class="directory" hidden={!!selected}>
        <label>
            <PrototypeIcon name="search" size={18} />
            <input type="search" aria-label={t($locale, 'chatConversations.search')}
                placeholder={t($locale, 'chatConversations.computerSearch')} bind:value={search} />
        </label>
        <div class="rows">
            <p class="hint">{t($locale, 'chatConversations.pickHint')}</p>
            {#each filtered as row (row.id)}
                {@const owned = row.id === ownedId}
                {@const locked = row.locked && !owned}
                <button type="button" class="choice" data-handoff-id={row.id} class:locked disabled={locked || loading}
                    onclick={event => choose(row, event.currentTarget)}>
                    <span class="summary">
                        <strong><bdi>{title(row)}</bdi></strong>
                        {#if row.bot || row.project}<span>{[row.bot, row.project].filter(Boolean).join(' · ')}</span>{/if}
                    </span>
                    <span class="time">{#if duplicates.has(title(row))}<bdi>#{row.id.slice(-8)}</bdi>{' · '}{/if}{when(row)}</span>
                    {#if locked}
                        <span class="state in-use" role="img" title={t($locale, 'chatConversations.locked')}
                            aria-label={t($locale, 'chatConversations.locked')}>
                            <ChatHandoffLock />{t($locale, 'chatConversations.inUse')}
                        </span>
                    {:else}
                        <span class="state" class:owned>{t($locale, owned ? 'chatConversations.owned' : 'chatConversations.available')}</span>
                    {/if}
                </button>
            {/each}
            {#if loading}
                <p class="notice" role="status">{t($locale, 'chatConversations.loading')}</p>
            {:else if !filtered.length && !error}
                <p class="notice" role="status">{t($locale, search.trim() ? 'chatConversations.empty' : 'chatConversations.noConversations')}</p>
            {/if}
            {#if hasMore}
                <button type="button" class="older" disabled={loading} onclick={() => load(true)}>{t($locale, 'chatConversations.loadEarlier')}</button>
            {/if}
        </div>
    </div>
</dialog>

<style>
    dialog {
        width: min(560px, calc(100vw - 28px)); padding: 0; max-height: min(86dvh, 740px);
        border-radius: 20px; box-sizing: border-box; color: var(--content); overflow-wrap: anywhere;
    }
    dialog[open] { display: flex; flex-direction: column; }
    header, footer, .host, .state, label { display: flex; align-items: center; gap: 8px; }
    header { padding: 18px 12px 14px 20px; gap: 4px; }
    header, footer { flex-shrink: 0; }
    .heading { flex: 1; min-width: 0; }
    h2 { font-size: 1.25rem; margin: 0 0 6px; line-height: 1.25; outline: none; }
    .host { font-size: .9375rem; font-weight: 500; }
    .host bdi { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    button { min-height: 44px; max-width: 100%; white-space: normal; }
    .close, .refresh { flex: 0 0 44px; padding: 0; background: transparent; box-shadow: none; border: 0; }
    .close:hover, .refresh:hover, .choice:hover:not(:disabled) { background: var(--row-hover); }
    .directory:not([hidden]) { display: flex; flex-direction: column; min-height: 0; height: min(59dvh, 550px); }
    label { flex-shrink: 0; margin: 0 20px 12px; background: var(--input-bg); padding-left: 12px; border-radius: var(--field-radius); border: 1px solid var(--row-divider); }
    label:focus-within { outline: 2px solid var(--info); }
    input[type=search] { flex: 1; min-width: 0; background: transparent; border: 0; box-shadow: none; outline: none; min-height: 44px; padding-inline: 0 10px; }
    p { margin: 0; line-height: 1.5; }
    .hint { padding: 0 10px 12px; }
    .problem { color: var(--danger); padding: 0 20px 12px; }
    .notice { padding: 18px 8px; text-align: center; }
    .rows { min-height: 0; overflow-y: auto; overscroll-behavior: contain; padding: 0 10px 12px; }
    .choice {
        position: relative; display: grid; grid-template-columns: minmax(0, 1fr) fit-content(40%);
        align-items: center; gap: 3px 8px; width: 100%; margin: 0; padding: 12px 10px;
        border-radius: 10px; background: transparent; box-shadow: none; border: 0; text-align: start;
        color: var(--content); font-size: .9375rem; font-weight: 400; line-height: 1.45;
    }
    .choice + .choice::before {
        content: ''; position: absolute; top: 0; inset-inline: 10px; height: 1px;
        background: color-mix(in srgb, var(--row-divider) 65%, transparent);
    }
    .choice:disabled { opacity: 1; }
    .choice:focus-visible { outline-offset: -2px; }
    .summary { min-width: 0; display: grid; gap: 3px; }
    .summary strong { font-size: 1rem; font-weight: 600; }
    .summary > * { overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
    .time { grid-column: 1 / -1; font-size: .8125rem; color: var(--muted); font-variant-numeric: tabular-nums; }
    .state { grid-column: 2; grid-row: 1; justify-self: end; font-size: .875rem; font-weight: 550; text-align: end; }
    .in-use { gap: 4px; white-space: nowrap; }
    .choice:not(.locked) .state:not(.owned) { color: color-mix(in srgb, var(--success) 68%, var(--content)); }
    .older { width: 100%; margin-top: 6px; }
    section { display: grid; gap: 12px; padding: 0 20px; overflow-y: auto; }
    .metadata, .chat-id { display: flex; flex-wrap: wrap; align-items: baseline; gap: 2px 8px; }
    .metadata { justify-content: space-between; font-size: .9375rem; }
    .chat-id { font-size: .875rem; }
    .chat-id bdi { font: .875rem/1.5 ui-monospace, monospace; user-select: all; -webkit-user-select: all; }
    .target { display: grid; gap: 5px; line-height: 1.4; padding: 12px; border-radius: var(--panel-radius); background: var(--group-bg); }
    footer { justify-content: flex-end; flex-wrap: wrap; padding: 20px; }
    @media (max-width: 480px) {
        dialog { width: calc(100vw - 20px); max-height: calc(100dvh - 32px); }
        header { padding: 14px 10px 12px 16px; }
        h2 { font-size: 1.125rem; }
        label { margin-inline: 16px; }
        .rows { padding-inline: 6px; }
        section { padding-inline: 16px; }
        footer { padding: 14px 16px 16px; }
        footer button { flex: 1 1 auto; }
        .choice { column-gap: 6px; }
    }
    @media (max-height: 460px) {
        dialog { max-height: calc(100dvh - 16px); }
        header, footer { padding-block: 8px; }
        .heading { display: flex; flex-wrap: wrap; align-items: baseline; gap: 2px 14px; }
        h2 { margin-bottom: 0; font-size: 1.0625rem; }
        .host { min-width: 0; }
        label { margin-bottom: 6px; }
        .directory:not([hidden]) { height: 78dvh; }
        section { min-height: 0; gap: 8px; }
        .target { padding-block: 8px; gap: 3px; }
    }
</style>
