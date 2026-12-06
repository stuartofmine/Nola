<script lang="ts">
    import { onDestroy } from 'svelte';

    let {
        label,
        controls,
        value,
        min,
        max,
        defaultValue,
        reverse = false,
        onchange,
    }: {
        label: string;
        controls?: string;
        value: number;
        min: number;
        max: number;
        defaultValue: number;
        reverse?: boolean;
        onchange: (value: number) => void;
    } = $props();

    let drag: { id: number; x: number; width: number } | null = null;
    let dragging = $state(false);
    let rafId: number | null = null;
    let pendingWidth: number | null = null;
    const change = (next: number) => onchange(Math.round(Math.max(min, Math.min(max, next))));

    function setResizingCursor(active: boolean) {
        if (typeof document === 'undefined') return;
        document.documentElement.classList.toggle('nola-resizing-panel', active);
        document.body.style.userSelect = active ? 'none' : '';
        document.body.style.cursor = active ? 'col-resize' : '';
    }

    function flushPendingWidth() {
        if (rafId !== null) {
            cancelAnimationFrame(rafId);
            rafId = null;
        }
        if (pendingWidth !== null) {
            const next = pendingWidth;
            pendingWidth = null;
            change(next);
        }
    }

    function start(event: PointerEvent) {
        if (event.button !== 0) return;
        event.preventDefault();
        const handle = event.currentTarget as HTMLElement;
        handle.setPointerCapture(event.pointerId);
        drag = { id: event.pointerId, x: event.clientX, width: value };
        dragging = true;
        setResizingCursor(true);
    }

    function move(event: PointerEvent) {
        if (drag?.id === event.pointerId) {
            pendingWidth = drag.width + (event.clientX - drag.x) * (reverse ? -1 : 1);
            if (rafId === null) {
                rafId = requestAnimationFrame(() => {
                    rafId = null;
                    if (pendingWidth !== null) {
                        const next = pendingWidth;
                        pendingWidth = null;
                        change(next);
                    }
                });
            }
        }
    }

    function stopDrag(handle?: HTMLElement, pointerId?: number) {
        flushPendingWidth();
        drag = null;
        dragging = false;
        setResizingCursor(false);
        if (handle) {
            if (pointerId !== undefined && handle.hasPointerCapture(pointerId)) {
                handle.releasePointerCapture(pointerId);
            }
            if (document.activeElement === handle) {
                handle.blur();
            }
        }
    }

    function end(event: PointerEvent) {
        if (drag?.id !== event.pointerId) return;
        stopDrag(event.currentTarget as HTMLElement, event.pointerId);
    }

    onDestroy(() => {
        if (dragging || rafId !== null) {
            stopDrag();
        }
    });

    function key(event: KeyboardEvent) {
        if (event.altKey || event.ctrlKey || event.metaKey) return;
        const step = event.shiftKey ? 40 : 10;
        if (event.key === 'ArrowLeft' || event.key === 'ArrowRight') {
            event.preventDefault();
            change(value + (event.key === 'ArrowRight' ? step : -step) * (reverse ? -1 : 1));
        } else if (['Home', 'End', 'Enter'].includes(event.key)) {
            event.preventDefault();
            change(event.key === 'Home' ? min : event.key === 'End' ? max : defaultValue);
        }
    }
</script>

<!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions (Focusable window splitter with value semantics and keyboard resizing.) -->
<div
    class="resize-handle"
    class:reverse
    class:dragging
    role="separator"
    tabindex="0"
    aria-label={label}
    aria-controls={controls}
    aria-orientation="vertical"
    aria-valuemin={min}
    aria-valuemax={max}
    aria-valuenow={Math.round(value)}
    onpointerdown={start}
    onpointermove={move}
    onpointerup={end}
    onpointercancel={end}
    onlostpointercapture={event => stopDrag(event.currentTarget as HTMLElement)}
    onkeydown={key}
    ondblclick={() => change(defaultValue)}
></div>

<style>
    .resize-handle {
        position: absolute;
        z-index: 6;
        top: 0;
        bottom: 0;
        right: -7px;
        width: 14px;
        cursor: col-resize;
        touch-action: none;
        user-select: none;
        outline: none;
    }
    .resize-handle.reverse {
        right: auto;
        left: -7px;
    }
    .resize-handle::after {
        content: '';
        position: absolute;
        top: 12px;
        bottom: 12px;
        left: 6px;
        width: 2px;
        border-radius: 2px;
        background: transparent;
        transition: background-color 120ms ease;
    }
    .resize-handle:hover::after,
    .resize-handle.dragging::after {
        background: var(--outline);
    }
    .resize-handle:focus-visible::after {
        background: var(--primary, var(--accent));
    }
</style>
