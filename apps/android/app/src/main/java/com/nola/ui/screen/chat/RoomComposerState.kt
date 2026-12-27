// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.chat

import com.nola.data.repository.RoomSubmission

/** Late polling/submit receipts cannot erase messages or regress terminal state. */
internal fun mergeRoomSubmissions(roomId: String, current: List<RoomSubmission>, received: List<RoomSubmission>): List<RoomSubmission> {
    val merged = current.filter { it.input.roomId == roomId }.associateBy { it.input.submissionId }.toMutableMap()
    received.filter { it.input.roomId == roomId }.forEach { value ->
        val prior = merged[value.input.submissionId]
        if (prior == null || (prior.input == value.input && value.revision > prior.revision)) {
            merged[value.input.submissionId] = value
        }
    }
    return merged.values.sortedWith(compareBy({ it.input.atMs }, { it.input.submissionId }))
}
