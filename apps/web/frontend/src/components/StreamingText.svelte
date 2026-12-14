<script lang="ts">
    import { untrack, getContext, onDestroy } from 'svelte';
    import { prefersReducedMotion } from 'svelte/motion';
    import { TextReveal, STREAMING_TEXT_SELECTION, type RevealPiece } from '../lib/streamingText';
    let { text, streaming = false, visiblePrefix = text.length }: {
        text: string; streaming?: boolean; visiblePrefix?: number;
    } = $props();
    const preserveSelection = getContext<(() => void) | undefined>(STREAMING_TEXT_SELECTION);
    const reveal = new TextReveal();
    let view = $state.raw(untrack(() => reveal.update(text, visiblePrefix, streaming, performance.now(), prefersReducedMotion.current)));
    const nodes = new Map<number, { node: HTMLElement; piece: RevealPiece }>();
    let frame = 0;

    function paint(node: HTMLElement, piece: RevealPiece, now: number) {
        const remaining = reveal.remaining(piece, now);
        node.style.top = (2.5 * remaining) + 'px';
        node.style.opacity = String(1 - 0.78 * remaining);
    }
    function register(node: HTMLElement, piece: RevealPiece) {
        nodes.set(piece.id, { node, piece });
        paint(node, piece, performance.now());
        return { destroy: () => nodes.delete(piece.id) };
    }
    function animate(now: number) {
        frame = 0;
        const next = reveal.advance(now);
        if (next.pieces.length !== view.pieces.length) {
            preserveSelection?.();
            view = next;
        }
        for (const { node, piece } of nodes.values()) paint(node, piece, now);
        if (next.pieces.length) frame = requestAnimationFrame(animate);
    }
    $effect.pre(() => {
        const nextText = text, prefix = visiblePrefix, active = streaming, reduce = prefersReducedMotion.current;
        untrack(() => {
            const next = reveal.update(nextText, prefix, active, performance.now(), reduce);
            if (next.settled !== view.settled || next.pieces.length !== view.pieces.length) {
                preserveSelection?.();
                view = next;
            }
            if (!view.pieces.length) {
                if (frame) {
                    cancelAnimationFrame(frame);
                    frame = 0;
                }
            } else if (!frame) {
                frame = requestAnimationFrame(animate);
            }
        });
    });
    onDestroy(() => { if (frame) cancelAnimationFrame(frame); });
</script>

{view.settled}{#each view.pieces as piece (piece.id)}<span class="fresh" use:register={piece}>{piece.text}</span>{/each}

<style>
    .fresh {
        position: relative;
    }
    @media (prefers-reduced-motion: reduce) {
        .fresh { position: static; opacity: 1 !important; }
    }
</style>
