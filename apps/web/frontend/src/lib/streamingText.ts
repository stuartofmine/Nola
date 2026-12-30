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

const WORD = /[A-Za-z0-9\u00C0-\u024F\u0400-\u04FF'’_-]/;
const MIN_CHARS_PER_SECOND = 60, CATCH_UP = 7.5, MAX_FRAME_SECONDS = 0.1;
const MAX_WORD = 32, WORD_WAIT_SECONDS = 0.12;

function graphemeCut(source: string, count: number): number {
    if (count >= source.length) return source.length;
    if (!graphemes) {
        // Avoid splitting UTF-16 surrogate pairs when Intl.Segmenter is absent.
        const code = source.charCodeAt(count - 1);
        return code >= 0xd800 && code <= 0xdbff ? count + 1 : count;
    }
    let seen = 0;
    for (const { index } of graphemes.segment(source)) if (seen++ === count) return index;
    return source.length;
}

/** Shows words whole. Half a word at the end of a line would jump to the next one. */
function wholeWord(text: string, cut: number, quiet: number): number {
    // A space appears together with the word behind it.
    if (quiet < WORD_WAIT_SECONDS && /^ *$/.test(text.slice(0, cut))) return 0;
    if (cut <= 0 || !WORD.test(text[cut - 1]) || (cut < text.length && !WORD.test(text[cut]))) return cut;
    let end = cut;
    while (end < text.length && end - cut < MAX_WORD && WORD.test(text[end])) end++;
    if (end - cut < MAX_WORD && end < text.length) return end;
    let start = cut;
    while (start > 0 && WORD.test(text[start - 1])) start--;
    if (end - cut >= MAX_WORD || cut - start >= MAX_WORD) return cut;
    // The rest of the last word may still be arriving.
    return quiet >= WORD_WAIT_SECONDS ? text.length : start;
}

/**
 * How much of the waiting text to show in this frame, and the pace that is left over.
 * `elapsed` is the time since the last frame and `quiet` the time since text arrived, in
 * seconds. The same rules as `reveal_step` in `crates/nola-types/src/reveal.rs`.
 */
export function revealStep(waiting: string, elapsed: number, quiet: number, carry: number): [cut: number, carry: number] {
    if (!waiting) return [0, 0];
    const pace = Math.max(MIN_CHARS_PER_SECOND, waiting.length * CATCH_UP);
    const budget = pace * Math.min(MAX_FRAME_SECONDS, Math.max(0, elapsed)) + carry;
    if (budget < 1) return [0, budget];
    const count = Math.floor(budget);
    const cut = wholeWord(waiting, graphemeCut(waiting, count), quiet);
    // A long word is paid back by the next frames. A held one must not build up a burst.
    return [cut, cut > 0 ? budget - cut : Math.min(budget, count)];
}

/**
 * Adaptive display-synced stream pacer (60/120Hz via requestAnimationFrame).
 * Decouples bursty SSE network arrival from smooth visual character reveal.
 * Tool boundaries, resets, and completion call `flush()` / `cancel()` immediately.
 */
export function createAdaptiveStreamPacer(
    emit: (textChunk: string, reasoningChunk: string) => void
) {
    let textBuf = '';
    let reasoningBuf = '';
    let textCarry = 0;
    let reasoningCarry = 0;
    let frame: number | undefined;
    let timer: number | undefined;
    let lastTick = 0;
    let lastPush = 0;
    let firstText = true;
    let firstReasoning = true;
    let draining = false;
    let drainResolvers: Array<() => void> = [];
    let drainFallbackTimer: number | undefined;
    const coarse = window.matchMedia('(pointer: coarse)').matches;

    function resolveDrainWaiters() {
        draining = false;
        if (drainFallbackTimer !== undefined) {
            clearTimeout(drainFallbackTimer);
            drainFallbackTimer = undefined;
        }
        if (drainResolvers.length > 0) {
            const waiters = drainResolvers.splice(0, drainResolvers.length);
            for (const resolve of waiters) resolve();
        }
    }

    function stopTimers() {
        if (frame !== undefined) cancelAnimationFrame(frame);
        if (timer !== undefined) clearTimeout(timer);
        frame = timer = undefined;
    }

    function cancel() {
        stopTimers();
        textBuf = '';
        reasoningBuf = '';
        textCarry = 0;
        reasoningCarry = 0;
        lastTick = 0;
        firstText = true;
        firstReasoning = true;
        resolveDrainWaiters();
    }

    function flush() {
        stopTimers();
        textCarry = 0;
        reasoningCarry = 0;
        lastTick = 0;
        const t = textBuf;
        const r = reasoningBuf;
        textBuf = '';
        reasoningBuf = '';
        if (t || r) emit(t, r);
        resolveDrainWaiters();
    }

    function stepBuffer(buf: string, carry: number, elapsed: number, isFirst: boolean): [string, string, number] {
        // During completion drain, accelerate catch-up (~2.2x) while keeping
        // whole-word & grapheme pacing so buffered synthesis reveals with water-wave.
        const effectiveElapsed = draining ? elapsed * 2.2 : elapsed;
        const quiet = draining || isFirst ? 1 : (performance.now() - lastPush) / 1000;
        const [cut, rest] = revealStep(buf, effectiveElapsed, quiet, carry);
        return [buf.slice(0, cut), buf.slice(cut), rest];
    }

    function tick(now: number) {
        frame = undefined;
        if (!textBuf && !reasoningBuf) {
            lastTick = 0;
            resolveDrainWaiters();
            return;
        }
        // Phones lay out new text about 30 times a second. The fade still runs on every frame.
        if (coarse && !draining && lastTick > 0 && now - lastTick < 30) { scheduleNext(0); return; }
        const dt = lastTick > 0 ? (now - lastTick) / 1000 : 1 / 60;
        lastTick = now;

        const [tChunk, nextT, nextTCarry] = stepBuffer(textBuf, textCarry, dt, firstText);
        const [rChunk, nextR, nextRCarry] = stepBuffer(reasoningBuf, reasoningCarry, dt, firstReasoning);
        textBuf = nextT;
        textCarry = nextTCarry;
        if (tChunk) firstText = false;
        reasoningBuf = nextR;
        reasoningCarry = nextRCarry;
        if (rChunk) firstReasoning = false;

        if (tChunk || rChunk) emit(tChunk, rChunk);
        if (textBuf || reasoningBuf) scheduleNext(0);
        else {
            lastTick = 0;
            resolveDrainWaiters();
        }
    }

    function scheduleNext(delayMs: number) {
        if (timer !== undefined) return;
        if (document.hidden) {
            stopTimers();
            timer = window.setTimeout(flush, 50);
            return;
        }
        if (delayMs > 0) {
            if (frame !== undefined) { cancelAnimationFrame(frame); frame = undefined; }
            timer = window.setTimeout(() => {
                timer = undefined;
                if (document.hidden) flush();
                else if (frame === undefined && (textBuf || reasoningBuf)) {
                    frame = requestAnimationFrame(tick);
                }
            }, delayMs);
        } else if (frame === undefined) {
            frame = requestAnimationFrame(tick);
        }
    }

    function push(kind: 'text' | 'reasoning', delta: string, delayMs = 0) {
        if (!delta) return;
        lastPush = performance.now();
        if (kind === 'text') {
            textBuf += delta;
            if (firstText && delayMs <= 0 && !document.hidden) {
                firstText = false;
                const [head, rest] = stepBuffer(textBuf, 0, 1 / 60, true);
                textBuf = rest;
                lastTick = performance.now();
                if (head) emit(head, '');
                if (textBuf || reasoningBuf) scheduleNext(0);
                return;
            }
        } else {
            if (textBuf) flush();
            reasoningBuf += delta;
            if (firstReasoning && delayMs <= 0 && !document.hidden) {
                firstReasoning = false;
                const [head, rest] = stepBuffer(reasoningBuf, 0, 1 / 60, true);
                reasoningBuf = rest;
                lastTick = performance.now();
                if (head) emit('', head);
                if (textBuf || reasoningBuf) scheduleNext(0);
                return;
            }
        }
        scheduleNext(delayMs);
    }

    function drain(maxMs = 240): Promise<void> {
        if ((!textBuf && !reasoningBuf) || document.hidden || maxMs <= 0) {
            flush();
            return Promise.resolve();
        }
        draining = true;
        scheduleNext(0);
        return new Promise<void>(resolve => {
            drainResolvers.push(resolve);
            if (drainFallbackTimer === undefined) {
                drainFallbackTimer = window.setTimeout(() => {
                    drainFallbackTimer = undefined;
                    flush();
                }, maxMs);
            }
        });
    }

    return { push, flush, cancel, drain };
}

/** Presentation-only ink reveal. */
export const TEXT_REVEAL_MS = 200;
export const TEXT_COMPLETION_MS = replyMotion.leaveMs;
export const MAX_REVEAL_PIECES = 48;
const GRAPHEMES_PER_PIECE = 4;
export type RevealPiece = {
    id: number; text: string; started: number; position: number; precedingStarted?: number;
};
export type RevealView = { settled: string; pieces: RevealPiece[] };

/** Smooth liquid-ink wave aligned with Apple renderer without dimming settled words. */
export function waterRemaining(elapsed: number, position: number, completionElapsed?: number,
    precedingElapsed?: number): number {
    void precedingElapsed;
    if (completionElapsed !== undefined) {
        const before = Math.max(0, elapsed - completionElapsed);
        elapsed = before + Math.max(0, TEXT_REVEAL_MS - before)
            * Math.min(1, Math.max(0, completionElapsed) / TEXT_COMPLETION_MS);
    }
    const progress = Math.min(1, Math.max(0, elapsed / TEXT_REVEAL_MS));
    const local = Math.min(1, Math.max(0, (progress - 0.28 * position) / 0.72));
    return (1 - local) ** 2;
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
    // A space alone has nothing to fade in, and the browser counts it as moving at each line break.
    if (group && !group.trim()) result[result.length - 1] += group;
    else if (group) result.push(group);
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
                const last = this.pieces.at(-1);
                if (last && !additions.some(part => part.trim())) {
                    this.pieces[this.pieces.length - 1] = { ...last, text: last.text + additions.splice(0).join('') };
                }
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

// Reading a selection forces layout, so a stream must not ask on every frame.
let selecting = false;
if (typeof document !== 'undefined') {
    document.addEventListener('selectionchange', () => {
        const selection = document.getSelection();
        selecting = !!selection && !selection.isCollapsed;
    }, { passive: true });
}
export const hasTextSelection = () => selecting;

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
