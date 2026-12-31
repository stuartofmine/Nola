<script lang="ts">
    import PrototypeIcon from '../PrototypeIcon.svelte';
    import { slide } from 'svelte/transition';
    import { locale, t } from '../../lib/i18n';
    import { formatDisplayError } from '../../lib/chatHelpers';
    import type { V2QueuedMessageItem } from '../../lib/v2Chat';

    let { items, streaming, paused, busy, steerDisabled, onSteer, onRemove }: {
        items: V2QueuedMessageItem[];
        streaming: boolean;
        /** No reply runs and the host sends nothing on its own: after Stop or a failed reply. */
        paused: boolean;
        busy: boolean;
        steerDisabled: boolean;
        onSteer: (id: string) => void;
        onRemove: (id: string, content: string) => void;
    } = $props();

    let list = $state<HTMLDivElement>();
    let height = $state<number>();
    let overflow = $state(false);
    let atEnd = $state(false);
    // An app that sends its own messages may be about to go on, so say it only once it lasts.
    let stands = $state(false);
    $effect(() => {
        if (!paused) return;
        const timer = setTimeout(() => { stands = true; }, 1200);
        return () => { clearTimeout(timer); stands = false; };
    });
    const reason = $derived(paused ? formatDisplayError(items[0]?.error?.user_message ?? '') : '');
    const title = $derived(t($locale, stands ? 'chatPage.queuePaused' : 'chatPage.queuedHeader', { count: items.length }));

    function readPosition() {
        if (list) atEnd = list.scrollTop > 0 && list.scrollTop + list.clientHeight >= list.scrollHeight - 1;
    }

    // Fit complete rows. Neither a translated button nor a software keyboard
    // should leave a clipped action at the lower edge of the queue.
    $effect(() => {
        const viewport = list;
        if (!viewport || !items.length) return;
        const rows = Array.from(viewport.querySelectorAll<HTMLElement>('.queued-item')).slice(0, 3);
        const visual = window.visualViewport;
        const measure = () => {
            const budget = Math.min(window.innerHeight, visual?.height ?? Infinity) / 5;
            let end = 0;
            for (const row of rows) {
                const bottom = row.offsetTop + row.offsetHeight;
                if (end && bottom > budget) break;
                end = bottom;
            }
            height = end || undefined;
            overflow = viewport.scrollHeight > end + 1;
            readPosition();
        };
        const observer = new ResizeObserver(measure);
        rows.forEach(row => observer.observe(row));
        observer.observe(viewport);
        visual?.addEventListener('resize', measure);
        window.addEventListener('resize', measure);
        measure();
        return () => {
            observer.disconnect();
            visual?.removeEventListener('resize', measure);
            window.removeEventListener('resize', measure);
        };
    });
</script>

<div class="queued-messages-tray" transition:slide={{ duration: 160 }} data-testid="queued-messages-tray" role="region" aria-label={title}>
    {#if overflow}
        <button class="queued-tray-head queue-jump" type="button"
            onclick={() => list?.scrollTo({ top: atEnd ? 0 : list.scrollHeight, behavior: 'smooth' })}>
            <span>{title}</span>
            <span>{t($locale, atEnd ? 'chatPage.queueFirst' : 'chatPage.queueLast')}</span>
            <svg class:up={atEnd} viewBox="0 0 16 16" aria-hidden="true"><path d="M3 6l5 5 5-5" /></svg>
        </button>
    {:else}
        <div class="queued-tray-head">{title}</div>
    {/if}
    {#if reason}<p class="queued-tray-reason" role="alert">{reason}</p>{/if}
    <div class="queued-tray-list" bind:this={list} onscroll={readPosition} style:max-height={height ? height + 'px' : undefined}>
        {#each items as item (item.id)}
            <div class="queued-item" class:steering={item.mode === 'steer'}>
                <span class="queued-item-text" dir="auto" title={item.content}>{item.content}</span>
                <div class="queued-item-actions">
                    <button type="button" class="queued-steer-btn" disabled={busy || steerDisabled}
                        onclick={() => onSteer(item.id)}>{t($locale, streaming ? 'chatPage.interruptAndSend' : 'chatPage.steerNow')}</button>
                    <button type="button" class="chip-remove" title={t($locale, 'chatPage.queueRemove')}
                        aria-label={t($locale, 'chatPage.queueRemove')} disabled={busy}
                        onclick={() => onRemove(item.id, item.content)}><PrototypeIcon name="close" size={11} /></button>
                </div>
            </div>
        {/each}
    </div>
</div>

<style>
    .queued-tray-head {
        display: flex; align-items: center; gap: 6px; min-width: 0; width: 100%;
        color: var(--content); font-size: .9em; font-weight: 600; font-variant-numeric: tabular-nums;
        text-align: start; white-space: normal; overflow-wrap: anywhere; text-wrap: balance;
    }
    .queue-jump {
        min-height: 28px; padding-block: 0; padding-inline: 0 2px; background: transparent; border: none; border-radius: 6px;
        box-shadow: none; cursor: pointer;
    }
    .queue-jump span:first-child { margin-inline-end: auto; }
    @media (hover: hover) { .queue-jump:hover { background: var(--composer-pill-hover-bg); } }
    .queue-jump svg {
        flex: none; width: 14px; height: 14px; fill: none; stroke: currentColor; stroke-width: 1.8;
        stroke-linecap: round; stroke-linejoin: round; transition: transform var(--motion-fast) ease;
    }
    .queue-jump svg.up { transform: rotate(180deg); }
    .queued-tray-reason { margin: 0; color: var(--danger); font-size: .9em; overflow-wrap: anywhere; }
    .queued-tray-list {
        position: relative; display: grid; align-content: start; max-height: 20dvh; min-width: 0;
        grid-template-columns: minmax(0, 1fr); grid-auto-rows: max-content;
        overflow-y: auto; overscroll-behavior: contain; scroll-snap-type: y proximity;
    }
    .chip-remove {
        min-width: 28px; min-height: 28px; border: 0; background: transparent; box-shadow: none;
        color: var(--content); cursor: pointer; padding: 0; font-size: 1.15em;
    }
    .queued-messages-tray { display: flex; flex-direction: column; gap: 4px; padding-block: 8px 4px; padding-inline: 12px 6px; border-radius: 12px; background: var(--surface-subtle); }
    .queued-item { display: flex; scroll-snap-align: start; align-items: center; justify-content: space-between; gap: 8px; min-height: 36px; }
    .queued-item + .queued-item { border-top: 1px solid var(--hairline); }
    .queued-item.steering .queued-item-text { color: var(--accent); }
    .queued-item-text { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: .94em; color: var(--content); }
    .queued-item-actions { display: flex; align-items: center; gap: 6px; flex: none; }
    .queued-steer-btn { min-height: 24px; padding: 0 9px; border-radius: 999px; border: 1px solid var(--hairline); background: var(--composer-pill-bg); color: var(--content); font-size: .9em; font-weight: 550; cursor: pointer; transition: background-color 140ms ease, border-color 140ms ease, transform 120ms ease; }
    .queued-steer-btn:hover:not(:disabled) { background: var(--accent); color: var(--on-accent, var(--canvas)); border-color: transparent; }
    .queued-steer-btn:active:not(:disabled) { transform: scale(0.96); }
    @media (pointer: coarse), (max-width: 760px) {
        .queue-jump { min-height: 44px; margin-block: -6px; }
        .queued-item-actions { gap: 2px; max-width: 70%; }
        .queued-item-actions .chip-remove { flex: none; }
        .queued-steer-btn { white-space: normal; text-wrap: balance; overflow-wrap: anywhere; padding-inline: 6px; }
        .queued-item-actions button { min-width: 44px; min-height: 44px; margin: 0; }
        .queued-steer-btn { border-color: transparent; background: transparent; font-size: var(--text-detail); font-weight: 600; }
    }
</style>
