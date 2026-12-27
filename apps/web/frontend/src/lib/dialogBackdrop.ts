// SPDX-License-Identifier: AGPL-3.0-only

export interface DialogRect {
    left: number;
    right: number;
    top: number;
    bottom: number;
}

export interface BackdropPointerEventLike {
    target: unknown;
    clientX: number;
    clientY: number;
    button?: number;
}

/**
 * Returns true when viewport coordinates lie strictly outside the dialog's
 * border-box rectangle (i.e. on the native `::backdrop`, not inside the
 * dialog's inner padding or scrollbars).
 */
export function isPointOutsideRect(x: number, y: number, rect: DialogRect): boolean {
    if (rect.right <= rect.left || rect.bottom <= rect.top) return false;
    return x < rect.left || x > rect.right || y < rect.top || y > rect.bottom;
}

/**
 * Stateful backdrop-dismiss guard for native `<dialog>` elements.
 *
 * Prevents accidental closes when clicking inside the dialog's inner padding,
 * interacting with its scrollbar, or starting a text selection inside the
 * dialog and releasing outside on the backdrop.
 */
export function createDialogBackdropGuard(dialogTarget: unknown) {
    let startedOnBackdrop = false;

    return {
        onPointerDown(event: BackdropPointerEventLike, rect: DialogRect): void {
            const isPrimaryButton = event.button === undefined || event.button === 0;
            startedOnBackdrop =
                isPrimaryButton &&
                event.target === dialogTarget &&
                isPointOutsideRect(event.clientX, event.clientY, rect);
        },
        onClick(event: BackdropPointerEventLike, rect: DialogRect): boolean {
            const shouldDismiss =
                startedOnBackdrop &&
                event.target === dialogTarget &&
                isPointOutsideRect(event.clientX, event.clientY, rect);
            startedOnBackdrop = false;
            return shouldDismiss;
        },
        reset(): void {
            startedOnBackdrop = false;
        },
    };
}

/**
 * Svelte action that triggers `onDismiss` only when both `pointerdown` and
 * `click` happen directly on the `<dialog>`'s backdrop outside its border box.
 */
export function dialogBackdropDismiss(node: HTMLDialogElement, onDismiss: () => void) {
    let handler = onDismiss;
    const guard = createDialogBackdropGuard(node);

    const handlePointerDown = (event: PointerEvent) => {
        guard.onPointerDown(event, node.getBoundingClientRect());
    };
    const handleClick = (event: MouseEvent) => {
        if (guard.onClick(event, node.getBoundingClientRect())) {
            handler();
        }
    };
    const handleReset = () => {
        guard.reset();
    };

    node.addEventListener('pointerdown', handlePointerDown);
    node.addEventListener('click', handleClick);
    node.addEventListener('pointercancel', handleReset);
    node.addEventListener('close', handleReset);

    return {
        update(nextHandler: () => void) {
            handler = nextHandler;
        },
        destroy() {
            node.removeEventListener('pointerdown', handlePointerDown);
            node.removeEventListener('click', handleClick);
            node.removeEventListener('pointercancel', handleReset);
            node.removeEventListener('close', handleReset);
        },
    };
}
