import { cubicInOut } from 'svelte/easing';
import type { TransitionConfig } from 'svelte/transition';
import { replyMotion } from './replyMotion';

/** An answered card folds away together with its gap in the list, so the page does not jump by either. */
export function foldAway(node: HTMLElement): TransitionConfig {
    const height = node.offsetHeight;
    const gap = Number.parseFloat(getComputedStyle(node.parentElement ?? node).rowGap) || 0;
    return {
        duration: matchMedia('(prefers-reduced-motion: reduce)').matches ? 0 : replyMotion.handoffMs,
        easing: cubicInOut,
        css: (shown, gone) => `overflow: clip; height: ${shown * height}px; margin-block-end: ${-gone * gap}px; opacity: ${shown};`,
    };
}
