export interface ImeKeyEventLike {
    isComposing: boolean;
    keyCode: number;
    key: string;
}

const POST_COMPOSITION_ENTER_GUARD_MS = 50;

/**
 * Returns true when a keydown event is part of an active CJK / IME composition,
 * including Safari/WebKit/WebView2 keyCode === 229 and the immediate
 * post-compositionend Enter quirk.
 */
export function isImeComposingKeyEvent(
    event: ImeKeyEventLike,
    lastCompositionEndMs = 0,
    nowMs = Date.now(),
): boolean {
    if (event.isComposing || event.keyCode === 229 || event.key === 'Process') {
        return true;
    }
    if (
        event.key === 'Enter' &&
        lastCompositionEndMs > 0 &&
        nowMs >= lastCompositionEndMs &&
        nowMs - lastCompositionEndMs < POST_COMPOSITION_ENTER_GUARD_MS
    ) {
        return true;
    }
    return false;
}
