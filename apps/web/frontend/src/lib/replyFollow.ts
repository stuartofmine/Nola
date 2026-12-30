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
    let seen: number | undefined;
    let decided = false;
    let expectsReply = false;
    /** True in the moment the reply no longer fits and has to stay at its beginning. */
    function holds(current: unknown, written: boolean, height: number, viewport: number, now: number): boolean {
        if (!(height > 0) || !(viewport > 0)) return false;
        const full = viewport * replyMotion.holdToFraction;
        if (current !== reply) {
            const isNew = expectsReply;
            reply = current;
            first = height;
            // Words that are there at first sight, as in a second window, began to grow before.
            started = seen = written ? now : undefined;
            decided = height >= full;
            expectsReply = false;
            // A reply that was already long when this view opened is followed.
            if (decided) return isNew;
        }
        if (decided) return false;
        first = Math.min(first, height);
        if (height < first + viewport * replyMotion.holdFromFraction) {
            started = seen;
            return false;
        }
        started ??= now;
        if (height < full) return false;
        decided = true;
        return now - started < replyMotion.holdMs;
    }
    /** The reader has just sent something. The next reply is new, even if it appears whole. */
    holds.expectReply = () => { expectsReply = true; };
    return holds;
}
