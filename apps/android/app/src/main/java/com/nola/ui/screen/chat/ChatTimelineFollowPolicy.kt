package com.nola.ui.screen.chat

import com.nola.ui.components.NolaReplyMotion
import kotlin.math.exp

/** Layout and generation transitions cannot manufacture a user's follow intent. */
internal fun followAfterViewportChange(
    followsLatest: Boolean,
    userDragging: Boolean,
    movedTowardHistory: Boolean,
    atLatest: Boolean,
    reviewingPermission: Boolean,
): Boolean = when {
    !userDragging -> followsLatest
    movedTowardHistory -> false
    atLatest && !reviewingPermission -> true
    else -> followsLatest
}

/**
 * Decides once for each reply whether the view follows it to the end.
 *
 * A reply that fills the screen at once stays at its beginning, because nobody could
 * have read it. Every other reply is followed until the reader scrolls away. Lists, code and
 * short bursts later in the same reply never change the decision. The same rules as
 * `replyFollow.ts` on the web and `AppleReplyHold`, with the values in `tokens.json`.
 */
internal class ReplyHold {
    private var reply: Any? = null
    private var first = 0
    private var started: Long? = null
    private var seen: Long? = null
    private var decided = false
    private var expectsReply = false

    /** The reader has just sent something. The next reply is new, even if it appears whole. */
    fun expectReply() { expectsReply = true }

    /** True in the moment the reply no longer fits and has to stay at its beginning. */
    fun holds(current: Any, written: Boolean, height: Int, viewport: Int, nowMs: Long): Boolean {
        if (height <= 0 || viewport <= 0) return false
        val full = viewport * NolaReplyMotion.holdToFraction
        if (current != reply) {
            val isNew = expectsReply
            reply = current
            first = height
            // Words that are there at first sight, as on a second screen, began to grow before.
            seen = nowMs.takeIf { written }
            started = seen
            decided = height >= full
            expectsReply = false
            // A reply that was already long when this view opened is followed.
            if (decided) return isNew
        }
        if (decided) return false
        first = minOf(first, height)
        if (height < first + viewport * NolaReplyMotion.holdFromFraction) {
            started = seen
            return false
        }
        val start = started ?: nowMs.also { started = it }
        if (height < full) return false
        decided = true
        return nowMs - start < NolaReplyMotion.holdMs
    }
}

/**
 * How far a view that follows the end of a transcript moves in one frame. A new line must not
 * move the text by its whole height at once. Settles about 98% in one handoff, whatever the
 * refresh rate. A late frame moves it no further than two frames would. The same curve as on the
 * web and on Apple devices.
 */
internal fun followGlideStep(gapPx: Int, elapsedMs: Float): Float =
    (gapPx * (1f - exp(-4f * elapsedMs.coerceIn(0f, NolaReplyMotion.stepMs.toFloat()) / NolaReplyMotion.handoffMs))).coerceIn(minOf(1f, gapPx.toFloat()), gapPx.toFloat())
