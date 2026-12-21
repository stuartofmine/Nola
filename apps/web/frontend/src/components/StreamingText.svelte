<script module lang="ts">
    import { MediaQuery } from 'svelte/reactivity';
    type FrameTicker = (now: number) => boolean;

    const reducedMotionQuery = new MediaQuery('(prefers-reduced-motion: reduce)');
    const activeTickers = new Set<FrameTicker>();
    let sharedRafId = 0;

    function runSharedTick(now: number) {
        sharedRafId = 0;
        for (const ticker of Array.from(activeTickers)) {
            if (!ticker(now)) {
                activeTickers.delete(ticker);
            }
        }
        if (activeTickers.size > 0) {
            sharedRafId = requestAnimationFrame(runSharedTick);
        }
    }

    function subscribeTicker(ticker: FrameTicker) {
        activeTickers.add(ticker);
        if (!sharedRafId) {
            sharedRafId = requestAnimationFrame(runSharedTick);
        }
    }

    function unsubscribeTicker(ticker: FrameTicker) {
        activeTickers.delete(ticker);
        if (activeTickers.size === 0 && sharedRafId) {
            cancelAnimationFrame(sharedRafId);
            sharedRafId = 0;
        }
    }
</script>

<script lang="ts">
    import { untrack, getContext, onDestroy } from 'svelte';
    import { TextReveal, STREAMING_TEXT_SELECTION, type RevealPiece } from '../lib/streamingText';

    let { text, streaming = false, visiblePrefix = text.length }: {
        text: string; streaming?: boolean; visiblePrefix?: number;
    } = $props();

    const preserveSelection = getContext<(() => void) | undefined>(STREAMING_TEXT_SELECTION);
    const reveal = new TextReveal();
    let view = $state.raw(untrack(() => reveal.update(text, visiblePrefix, streaming, performance.now(), reducedMotionQuery.current)));
    const nodes = new Map<number, { node: HTMLElement; piece: RevealPiece }>();

    function paint(node: HTMLElement, piece: RevealPiece, now: number) {
        const remaining = reveal.remaining(piece, now);
        node.style.opacity = String(1 - 0.88 * remaining);
    }

    function register(node: HTMLElement, piece: RevealPiece) {
        nodes.set(piece.id, { node, piece });
        paint(node, piece, performance.now());
        return { destroy: () => nodes.delete(piece.id) };
    }

    const tickFrame: FrameTicker = (now: number) => {
        const next = reveal.advance(now);
        if (next.pieces.length !== view.pieces.length) {
            preserveSelection?.();
            view = next;
        }
        for (const { node, piece } of nodes.values()) paint(node, piece, now);
        return next.pieces.length > 0;
    };

    $effect.pre(() => {
        const nextText = text, prefix = visiblePrefix, active = streaming;
        untrack(() => {
            const next = reveal.update(nextText, prefix, active, performance.now(), reducedMotionQuery.current);
            if (next.settled !== view.settled || next.pieces.length !== view.pieces.length) {
                preserveSelection?.();
                view = next;
            }
            if (!view.pieces.length) {
                unsubscribeTicker(tickFrame);
            } else {
                subscribeTicker(tickFrame);
            }
        });
    });

    onDestroy(() => {
        unsubscribeTicker(tickFrame);
    });
</script>

{view.settled}{#each view.pieces as piece (piece.id)}<span class="fresh" use:register={piece}>{piece.text}</span>{/each}

<style>
    .fresh {
        display: inline;
    }
    @media (prefers-reduced-motion: reduce) {
        .fresh {
            opacity: 1 !important;
        }
    }
</style>
