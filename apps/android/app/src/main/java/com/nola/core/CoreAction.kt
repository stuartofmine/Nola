// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.core

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonObject

/** Something Core offers to do, in the language of the reader. */
@Serializable
data class CoreAction(
    val id: String,
    val label: String,
    val style: String? = null,
    /** Sent to Core as it is. */
    val command: JsonObject? = null,
    /** Asked first, when work would be lost. */
    val confirm: Confirmation? = null,
    /** The conversation that "open" shows. */
    @SerialName("conversation_id") val conversationId: String? = null,
) {
    @Serializable
    data class Confirmation(val title: String, val text: String)
}

/** What Core says about a task handed to another agent. Shown as it is. */
@Serializable
data class DispatchedTaskView(
    val status: String,
    val tone: String,
    val agent: String = "",
    val progress: String? = null,
    val files: String? = null,
    val insertions: Int = 0,
    val deletions: Int = 0,
    val notice: Notice? = null,
    val actions: List<CoreAction> = emptyList(),
    val run: Run? = null,
) {
    @Serializable
    data class Notice(val text: String, val tone: String, val at_ms: Long? = null)

    @Serializable
    data class Run(val title: String = "", val status: String, val tone: String, val count: String? = null,
        val actions: List<CoreAction> = emptyList())
}
