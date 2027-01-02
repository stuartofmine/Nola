// SPDX-License-Identifier: AGPL-3.0-only

import Foundation

/// Decides once for each reply whether the view follows it to the end.
///
/// A reply that fills the screen at once stays at its beginning, because nobody could
/// have read it. Every other reply is followed until the reader scrolls away. Lists, code and
/// short bursts later in the same reply never change the decision. The same rules as
/// `replyFollow.ts` on the web and `ReplyHold` on Android, with the values in `tokens.json`.
@MainActor
final class AppleReplyHold {
    private var reply: UUID?
    private var first: CGFloat = 0
    private var started: TimeInterval?
    private var seen: TimeInterval?
    private var decided = false
    private var expectsReply = false

    /// The reader has just sent something. The next reply is new, even if it appears whole.
    func expectReply() { expectsReply = true }
    /// A saved reply also grows while its chat opens, by its pictures and interfaces. That is not a new reply.
    func watches(_ id: UUID) -> Bool { expectsReply || reply == id }

    /// True in the moment the reply no longer fits and has to stay at its beginning.
    func holds(_ current: UUID, written: Bool, height: CGFloat, viewport: CGFloat,
               at now: TimeInterval = ProcessInfo.processInfo.systemUptime) -> Bool {
        guard height.isFinite, height > 0, viewport > 0 else { return false }
        let full = viewport * NolaReplyMotion.holdToFraction
        if reply != current {
            let isNew = expectsReply
            reply = current
            first = height
            // Words that are there at first sight, as on a second screen, began to grow before.
            seen = written ? now : nil
            started = seen
            decided = height >= full
            expectsReply = false
            // A reply that was already long when this view opened is followed.
            if decided { return isNew }
        }
        guard !decided else { return false }
        first = min(first, height)
        guard height >= first + viewport * NolaReplyMotion.holdFromFraction else {
            started = seen
            return false
        }
        let start = started ?? now
        started = start
        guard height >= full else { return false }
        decided = true
        return now - start < NolaReplyMotion.hold
    }
}

/// How far a view that follows the end of a transcript moves in one frame. A new line must not
/// move the text by its whole height at once. Settles about 98% in one handoff, whatever the
/// refresh rate. A late frame moves it no further than two frames would. The same curve as on the
/// web and on Android.
nonisolated enum AppleFollowGlide {
    static func step(_ gap: CGFloat, elapsed: TimeInterval) -> CGFloat {
        min(gap, max(1, gap * -expm1(-4 * min(max(0, elapsed), NolaReplyMotion.step) / NolaReplyMotion.handoff)))
    }
}
