// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.core

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

/** A delegation describes the requested identity. Only the separate claim identifies the executor. */
@Serializable
data class TaskAssignment(
    val kind: String,
    val name: String? = null,
    @SerialName("bot_id") val botId: String? = null,
    @SerialName("target_node_id") val targetNodeId: String? = null,
) {
    val displayName: String? get() = name?.trim()?.takeIf(String::isNotEmpty)

    companion object {
        internal fun decode(raw: JsonElement?): TaskAssignment? {
            if (raw !is JsonObject || raw.nonBlankExactStr("kind") == null) return null
            return NolaJson.Default.decodeFromJsonElement(serializer(), raw)
        }
    }
}

/** Work that a conversation gave to somebody else. Core writes its state, its tone and what can be done with it. */
@Serializable
data class DelegatedTask(
    val id: String,
    val state: String = "",
    val title: String? = null,
    @SerialName("status_text") val statusText: String? = null,
    val tone: String? = null,
    @SerialName("current_step") val currentStep: String? = null,
    @SerialName("expert_name") val expertName: String? = null,
    @SerialName("execution_backend") val executionBackend: String? = null,
    @SerialName("resolved_model") val resolvedModel: String? = null,
    val progress: Double? = null,
    @SerialName("waiting_for_coordinator") val waitingForCoordinator: Boolean = false,
    @SerialName("verify_check_number") val verifyCheckNumber: Int? = null,
    val assignment: TaskAssignment? = null,
    @SerialName("claimed_by_node_id") val claimedByNodeId: String? = null,
    @SerialName("model_source") val modelSource: String? = null,
    val lineage: Lineage = Lineage(),
    val actions: List<CoreAction> = emptyList(),
    /** Only a task handed to another agent has this. */
    val view: DispatchedTaskView? = null,
) {
    @Serializable
    data class Lineage(
        @SerialName("parent_task_id") val parentTaskId: String? = null,
        @SerialName("child_session_id") val childSessionId: String? = null,
        val title: String? = null,
    )

    val isActive: Boolean get() = tone?.let { it == "active" || it == "waiting" } ?: (state == "running")
    val awaitingCoordinatorReply: Boolean get() = waitingForCoordinator && state == "running"
    val displayTitle: String?
        get() = listOf(assignment?.displayName, title, lineage.title, expertName, currentStep).firstOrNull { !it.isNullOrBlank() }
}

/** The list in a stream has flat rows. A saved conversation has the tasks by id, next to their order. */
internal fun decodeDelegatedTasks(value: JsonElement?): List<DelegatedTask> {
    val source = value as? JsonObject ?: return emptyList()
    fun task(row: JsonElement?) = (row as? JsonObject)
        ?.let { runCatching { NolaJson.Default.decodeFromJsonElement(DelegatedTask.serializer(), it) }.getOrNull() }
    return when (val tasks = source["tasks"]) {
        is JsonObject -> {
            val order = source.arr("order").orEmpty().mapNotNull { (it as? JsonPrimitive)?.content }
            (order + tasks.keys).distinct().mapNotNull { task(tasks[it]) }
        }
        is JsonArray -> tasks.filterIsInstance<JsonObject>().filter { it.str("kind") != "todo" }.mapNotNull { row ->
            task(row)?.let { it.copy(
                state = row.str("status").orEmpty(), currentStep = row.str("summary") ?: it.currentStep, expertName = it.expertName ?: row.str("role"),
                lineage = DelegatedTask.Lineage(row.str("parent_task_id"), row.str("child_session_id")),
            ) }
        }
        else -> emptyList()
    }
}
