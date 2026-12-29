import { replyMotion } from './replyMotion';

/**
 * Decides once for each reply whether the view follows it to the end.
 *
 * A reply that fills the screen at once stays at its beginning, because nobody could
 * have read it. Every other reply is followed until the reader scrolls away. Lists, code and
 * short bursts later in the same reply never change the decision. The same rules as
 * `AppleReplyHold` and `ReplyHold` on Android, with the values in `tokens.json`.
 */
export function createReplyHold() {
    let reply: unknown;
    let first = 0;
    let started: number | undefined;
    let decided = false;
    /** True in the moment the reply no longer fits and has to stay at its beginning. */
    return function holds(current: unknown, height: number, viewport: number, now: number): boolean {
        if (!(height > 0) || !(viewport > 0)) return false;
        const full = viewport * replyMotion.holdToFraction;
        if (current !== reply) {
            reply = current;
            first = height;
            started = undefined;
            // A reply that was already long when this view opened is followed.
            decided = height >= full;
        }
        if (decided) return false;
        first = Math.min(first, height);
        if (height < first + viewport * replyMotion.holdFromFraction) {
            started = undefined;
            return false;
        }
        started ??= now;
        if (height < full) return false;
        decided = true;
        return now - started < replyMotion.holdMs;
    };
}
