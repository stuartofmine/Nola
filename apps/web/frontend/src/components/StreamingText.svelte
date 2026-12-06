<script lang="ts" module>
    let sharedReducedMotion = typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;
    const motionListeners = new Set<(value: boolean) => void>();
    let motionQuery: MediaQueryList | null = null;

    function subscribeReducedMotion(cb: (value: boolean) => void): () => void {
        if (typeof matchMedia !== 'function') return () => {};
        if (!motionQuery) {
            motionQuery = matchMedia('(prefers-reduced-motion: reduce)');
            sharedReducedMotion = motionQuery.matches;
            motionQuery.addEventListener('change', () => {
                sharedReducedMotion = motionQuery?.matches ?? false;
                for (const listener of motionListeners) listener(sharedReducedMotion);
            });
        }
        motionListeners.add(cb);
        cb(sharedReducedMotion);
        return () => {
            motionListeners.delete(cb);
        };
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
    let reducedMotion = $state(sharedReducedMotion);
    let view = $state.raw(untrack(() => reveal.update(text, visiblePrefix, streaming, performance.now(), reducedMotion)));
    const observeMotion = $derived(streaming || view.pieces.length > 0);
    const nodes = new Map<number, { node: HTMLElement; piece: RevealPiece }>();
    let frame = 0;

    function paint(node: HTMLElement, piece: RevealPiece, now: number) {
        const remaining = reveal.remaining(piece, now);
        node.style.opacity = String(1 - .85 * remaining);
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
        const nextText = text, prefix = visiblePrefix, active = streaming, reduced = reducedMotion;
        untrack(() => {
            const next = reveal.update(nextText, prefix, active, performance.now(), reduced);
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
    $effect(() => {
        if (!observeMotion) return;
        return subscribeReducedMotion(value => {
            reducedMotion = value;
        });
    });
    onDestroy(() => { if (frame) cancelAnimationFrame(frame); });
</script>

{view.settled}{#each view.pieces as piece (piece.id)}<span class="fresh" use:register={piece}>{piece.text}</span>{/each}

<style>
    @media (prefers-reduced-motion: reduce) {
        .fresh { opacity: 1 !important; }
    }
</style>
