import { replyMotion } from './replyMotion';

/** Repaint once per frame. Callers own the text, so tool boundaries can
 * flush it immediately and stream resets can discard it without replay. */
export function streamFrames(render: () => void) {
    let frame: number | undefined, timer: number | undefined;
    function cancel() {
        if (frame !== undefined) cancelAnimationFrame(frame);
        if (timer !== undefined) clearTimeout(timer);
        frame = timer = undefined;
    }
    function flush() {
        cancel();
        render();
    }
    function schedule(delayMs = 0) {
        if (timer !== undefined) return;
        if (document.hidden) {
            // A frame requested before a tab was hidden can stay suspended.
            cancel();
            timer = window.setTimeout(flush, 50);
        } else if (frame === undefined) {
            if (delayMs <= 0) frame = requestAnimationFrame(flush);
            else {
                timer = window.setTimeout(() => {
                    timer = undefined;
                    if (document.hidden) flush();
                    else frame = requestAnimationFrame(flush);
                }, delayMs);
            }
        }
    }
    return { cancel, flush, schedule };
}

/** Presentation-only ink reveal. Accepted text and line layout are never paced. */
export const TEXT_REVEAL_MS = replyMotion.appendMs;
export const TEXT_COMPLETION_MS = replyMotion.leaveMs;
export const MAX_REVEAL_PIECES = 32;
const GRAPHEMES_PER_PIECE = 12;
export type RevealPiece = {
    id: number; text: string; started: number; position: number; precedingStarted?: number;
};
export type RevealView = { settled: string; pieces: RevealPiece[] };

/** Same traveling wave as the Apple renderer; later batches follow the preceding tail. */
export function waterRemaining(elapsed: number, position: number, completionElapsed?: number,
    precedingElapsed?: number): number {
    if (completionElapsed !== undefined) {
        const before = Math.max(0, elapsed - completionElapsed);
        elapsed = before + Math.max(0, TEXT_REVEAL_MS - before)
            * Math.min(1, Math.max(0, completionElapsed) / TEXT_COMPLETION_MS);
    }
    const progress = Math.min(1, Math.max(0, elapsed / TEXT_REVEAL_MS));
    const local = Math.min(1, Math.max(0, (progress - .45 * position) / .55));
    const value = (1 - local) ** 2;
    return precedingElapsed === undefined ? value : Math.max(value,
        waterRemaining(precedingElapsed, 1, completionElapsed));
}

const graphemes = typeof Intl.Segmenter === 'function'
    ? new Intl.Segmenter(undefined, { granularity: 'grapheme' }) : undefined;

function groups(text: string): string[] {
    // A whole delta is safer than splitting emoji or combining marks on older engines.
    if (!graphemes || text.length <= GRAPHEMES_PER_PIECE) return [text];
    const result: string[] = [];
    let group = '', count = 0;
    for (const { segment } of graphemes.segment(text)) {
        group += segment;
        if (++count === GRAPHEMES_PER_PIECE) { result.push(group); group = ''; count = 0; }
    }
    if (group) result.push(group);
    return result;
}

export class TextReveal {
    private text = '';
    private nextId = 0;
    private settled = '';
    private pieces: RevealPiece[] = [];
    private streaming = false;
    private completedAt: number | undefined;

    update(text: string, visiblePrefix: number, streaming: boolean, now: number): RevealView {
        const finishing = this.streaming && !streaming;
        if (streaming) this.completedAt = undefined;
        else if (finishing) this.completedAt = now;
        this.retireElapsed(now);
        if (!text.startsWith(this.text) || (!streaming && !finishing)) {
            // An unchanged completed stream retains only its already-running tail.
            if (text !== this.text || this.completedAt === undefined) {
                this.settled = text;
                this.pieces = [];
            }
        } else if (text.length > this.text.length) {
            // A resumed stream can arrive in a single large burst. Only segment
            // the tail that can actually animate, never split a grapheme at the cut.
            let known = Math.max(this.text.length, Math.min(text.length, visiblePrefix),
                graphemes ? text.length - GRAPHEMES_PER_PIECE * MAX_REVEAL_PIECES : 0);
            const cluster = known > 0 && known < text.length ? graphemes?.segment(text).containing(known) : undefined;
            if (cluster && cluster.index < known) known = cluster.index + cluster.segment.length;
            if (known > this.text.length) {
                this.retire(this.pieces.length);
                this.settled += text.slice(this.text.length, known);
            }
            if (known < text.length) {
                const precedingStarted = this.pieces.at(-1)?.started;
                const additions = groups(text.slice(known));
                additions.forEach((part, index) => this.pieces.push({
                    id: this.nextId++, text: part, started: now,
                    position: index / Math.max(1, additions.length - 1), precedingStarted,
                }));
                this.retire(Math.max(0, this.pieces.length - MAX_REVEAL_PIECES));
            }
        }
        this.text = text;
        this.streaming = streaming;
        return this.view();
    }

    remaining(piece: RevealPiece, now: number): number {
        return waterRemaining(now - piece.started, piece.position,
            this.completedAt === undefined ? undefined : now - this.completedAt,
            piece.precedingStarted === undefined ? undefined : now - piece.precedingStarted);
    }

    // An opacity-only frame can paint the existing spans. Publish a snapshot
    // only when some text actually joins the settled prefix.
    advance(now: number): RevealView | undefined {
        if (this.retireElapsed(now)) return this.view();
    }

    private retireElapsed(now: number): boolean {
        let count = 0;
        while (count < this.pieces.length && this.remaining(this.pieces[count], now) <= 0) count++;
        this.retire(count);
        return count > 0;
    }

    private retire(count: number) {
        if (!count) return;
        for (const piece of this.pieces.splice(0, count)) this.settled += piece.text;
    }

    private view(): RevealView {
        return { settled: this.settled, pieces: [...this.pieces] };
    }
}

export const STREAMING_TEXT_SELECTION = Symbol('streaming-text-selection');

/** Preserve a reading selection when settled spans merge in one Markdown view. */
export function captureTextSelection(root: HTMLElement): (() => void) | undefined {
    const focused = root.ownerDocument.activeElement;
    if (focused?.tagName === 'INPUT' || focused?.tagName === 'TEXTAREA' || (focused as HTMLElement | null)?.isContentEditable) return;
    const selection = root.ownerDocument.getSelection();
    if (!selection || selection.isCollapsed || !selection.anchorNode || !selection.focusNode
        || !root.contains(selection.anchorNode) || !root.contains(selection.focusNode)) return;
    function offset(node: Node, position: number) {
        const range = root.ownerDocument.createRange();
        range.selectNodeContents(root);
        range.setEnd(node, position);
        return range.toString().length;
    }
    const anchor = offset(selection.anchorNode, selection.anchorOffset);
    const focus = offset(selection.focusNode, selection.focusOffset);
    return () => {
        if (!root.isConnected) return;
        const walker = root.ownerDocument.createTreeWalker(root, 4 /* SHOW_TEXT */);
        let node: Node | null, position = 0;
        let start: { node: Node; offset: number } | undefined;
        let end: { node: Node; offset: number } | undefined;
        while ((node = walker.nextNode())) {
            const length = node.textContent?.length ?? 0;
            if (!start && anchor <= position + length) start = { node, offset: anchor - position };
            if (!end && focus <= position + length) end = { node, offset: focus - position };
            if (start && end) break;
            position += length;
        }
        if (start && end) selection.setBaseAndExtent(start.node, start.offset, end.node, end.offset);
    };
}
