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

/** Native single-line form controls can implicitly click the submit button
 * before a component's submit handler gets any composition information. */
export function installFormImeGuard(owner: Document): () => void {
    const committed = new WeakMap<HTMLInputElement, number>();
    const recordCommit = (event: CompositionEvent) => {
        if (event.target instanceof HTMLInputElement && event.target.form) {
            committed.set(event.target, Date.now());
        }
    };
    const guardEnter = (event: KeyboardEvent) => {
        const input = event.target;
        if (!(input instanceof HTMLInputElement) || !input.form) return;
        if (event.key !== 'Enter' && event.code !== 'Enter' && event.code !== 'NumpadEnter') return;
        if (isImeComposingKeyEvent(event, committed.get(input))) event.preventDefault();
    };
    owner.addEventListener('compositionend', recordCommit, true);
    owner.addEventListener('keydown', guardEnter, true);
    return () => {
        owner.removeEventListener('compositionend', recordCommit, true);
        owner.removeEventListener('keydown', guardEnter, true);
    };
}
