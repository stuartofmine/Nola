package com.nola.data.repository

import com.nola.core.AgentCoreTaskProjection
import com.nola.core.decodeAgentCoreTaskProjection
import com.nola.data.local.AndroidApplicationRuntime
import kotlinx.serialization.json.*

data class GoalOperationObservation(val commandSha256: String, val goalRevision: ULong, val rejection: String?)
data class GoalControlObservation(val goalId: String?, val controlToken: String?, val revision: ULong,
    val appliedOperations: Map<String, GoalOperationObservation>,
    val canPause: Boolean, val canResume: Boolean, val canCancel: Boolean, val canSubmit: Boolean? = null)
data class GoalContractRun(val runId: String, val objective: String, val status: String)
data class ConversationProgressItem(val id: String, val text: String, val status: String)
data class ConversationProgress(val conversationId: String, val objective: String?, val status: String?,
    val requirements: List<ConversationProgressItem>, val todos: List<ConversationProgressItem>,
    val goalControl: GoalControlObservation? = null, val nextWakeAtEpochMs: Long? = null,
    val constraints: List<String> = emptyList(), val latestContractRun: GoalContractRun? = null,
    val tasks: AgentCoreTaskProjection? = null, val work: List<ConversationProgressItem> = emptyList())

class ConversationProgressRepository(private val runtime: AndroidApplicationRuntime) {
    fun load(owner: String): ConversationProgress {
        val projection = runtime.executeQuery(buildJsonObject {
            put("type", "load_session_projection")
            put("conversation_id", owner)
            put("view", "progress")
            put("locale", java.util.Locale.getDefault().toLanguageTag())
        }).jsonObject
        return decode(owner, projection, projection.getValue("plan"))
    }

    companion object {
        internal fun decodeRemote(owner: String, hostId: String, response: JsonObject): ConversationProgress {
            val required = setOf("source_host_id", "conversation_id", "goal_projection", "plan")
            require(response.keys == required || response.keys == required + "task_projection") { "Invalid remote progress response" }
            require(response["source_host_id"]?.jsonPrimitive?.isString == true && response["source_host_id"]?.jsonPrimitive?.content == hostId && hostId.isNotBlank()) { "Progress Host mismatch" }
            require(response["conversation_id"]?.jsonPrimitive?.isString == true && response["conversation_id"]?.jsonPrimitive?.content == owner && owner.isNotBlank()) { "Progress owner mismatch" }
            return decode(owner, response, response.getValue("plan"), requireRemoteControl = true)
        }

        internal fun decode(owner: String, projection: JsonElement, plan: JsonElement, requireRemoteControl: Boolean = false): ConversationProgress {
            val session = projection.takeUnless { it is JsonNull }?.jsonObject
            val savedPlan = plan.takeUnless { it is JsonNull }?.jsonObject
            require(session == null || session["conversation_id"]?.jsonPrimitive?.content == owner) { "Progress owner mismatch" }
            require(savedPlan == null || savedPlan["conversation_id"]?.jsonPrimitive?.content == owner) { "Plan owner mismatch" }
            val goalProjection = session?.get("goal_projection")?.takeUnless { it is JsonNull }?.jsonObject
            val goal = goalProjection?.get("active")?.takeUnless { it is JsonNull }?.jsonObject
            fun text(value: JsonElement, label: String): String {
                val primitive = value as? JsonPrimitive ?: error("Invalid $label")
                require(primitive.isString) { "Invalid $label" }
                return primitive.content
            }
            fun identity(value: JsonElement, label: String): String = text(value, label).also {
                require(it.isNotBlank() && it.toByteArray().size <= 512 && it.none { character -> character.isISOControl() }) { "Invalid $label" }
            }
            fun revision(value: JsonElement): ULong {
                val primitive = value as? JsonPrimitive ?: error("Invalid Goal revision")
                require(!primitive.isString)
                return primitive.content.toULongOrNull()?.also { require(it.toString() == primitive.content) }
                    ?: error("Invalid Goal revision")
            }
            val control = goalProjection?.let { value ->
                val id = goal?.let { identity(it.getValue("id"), "Goal identity") }
                val token = value["control_token"]?.takeUnless { it is JsonNull }?.let { identity(it, "Goal control token") }
                require(!requireRemoteControl || ("control_token" in value && (id == null) == (token == null))) { "Missing authoritative Goal control token" }
                require(token == null || id != null)
                goal?.let {
                    require(text(it.getValue("status"), "Goal status") in setOf(
                        "pending", "scheduled", "running", "paused", "needs_user", "completed", "failed", "cancelled",
                    ))
                }
                // Earlier v2 Hosts sent the ledger but omitted both counters.
                // Do not infer any permission or token from a legacy revision.
                val ledger = value["applied_operations"]?.jsonObject ?: JsonObject(emptyMap())
                val legacy = "control_generation" !in value && "revision" !in value
                val observedRevision = if (legacy) {
                    ledger.values.maxOfOrNull { revision(it.jsonObject.getValue("goal_revision")) } ?: 0uL
                } else revision(value.getValue("revision"))
                if (!legacy) {
                    val generation = revision(value.getValue("control_generation"))
                    require(generation <= observedRevision && (id == null || generation > 0uL))
                }
                val operations = ledger.mapValues { (operationId, entry) ->
                    require(operationId.isNotBlank())
                    val operation = entry.jsonObject
                    require(operation.keys == setOf("command_sha256", "goal_revision", "rejection"))
                    val digest = text(operation.getValue("command_sha256"), "Goal operation digest")
                    require(digest.matches(Regex("[0-9a-f]{64}")))
                    val appliedRevision = revision(operation.getValue("goal_revision"))
                    require(appliedRevision <= observedRevision)
                    GoalOperationObservation(digest, appliedRevision, operation.getValue("rejection").takeUnless { it is JsonNull }?.let { text(it, "Goal rejection") })
                }
                fun capability(key: String): Boolean {
                    val flag = value.getValue(key) as? JsonPrimitive ?: error("Invalid Goal control capability")
                    require(!flag.isString) { "Invalid Goal control capability" }
                    return flag.booleanOrNull ?: error("Invalid Goal control capability")
                }
                GoalControlObservation(id, token, observedRevision, operations,
                    capability("can_pause"), capability("can_resume"), capability("can_cancel"),
                    if ("can_submit" in value) capability("can_submit") else null)
            }
            fun item(value: JsonElement, textKey: String): ConversationProgressItem {
                val obj = value.jsonObject
                return ConversationProgressItem(obj.getValue("id").jsonPrimitive.content,
                    obj.getValue(textKey).jsonPrimitive.content, obj.getValue("status").jsonPrimitive.content)
            }
            val entries = goal?.get("work")?.takeUnless { it is JsonNull }?.jsonObject
                ?.get("entries")?.takeUnless { it is JsonNull }?.jsonArray.orEmpty()
            val superseded = entries.mapNotNullTo(mutableSetOf()) { entry ->
                entry.jsonObject["supersedes"]?.takeUnless { it is JsonNull }?.let { identity(it, "Goal progress ID") }
            }
            val work = entries.mapNotNull { entry ->
                val note = entry.jsonObject
                val noteId = identity(note.getValue("id"), "Goal progress ID")
                if (noteId in superseded) return@mapNotNull null
                ConversationProgressItem(
                    noteId,
                    text(note.getValue("content"), "Goal progress"),
                    note["progress"]?.takeUnless { it is JsonNull }?.let { text(it, "Goal progress status") }.orEmpty(),
                )
            }
            val latestRun = goal?.get("contracts")?.jsonArray?.asReversed()?.firstNotNullOfOrNull { raw ->
                val contract = raw.jsonObject
                contract["execution_run_id"]?.takeUnless { it == JsonNull }?.let { run ->
                    GoalContractRun(identity(run, "Goal contract run"), text(contract.getValue("objective"), "Goal contract objective"),
                        text(contract.getValue("status"), "Goal contract status"))
                }
            }
            return ConversationProgress(owner, goal?.get("objective")?.jsonPrimitive?.content,
                goal?.get("status")?.jsonPrimitive?.content,
                goal?.get("requirements")?.jsonObject?.values?.map { item(it, "description") }.orEmpty(),
                savedPlan?.get("todos")?.jsonArray?.map { item(it, "content") }.orEmpty(), control,
                goal?.get("next_wake_at_epoch_ms")?.takeUnless { it is JsonNull }?.jsonPrimitive?.longOrNull,
                constraints = goal?.get("constraints")?.jsonArray?.map { text(it, "Goal constraint") }.orEmpty(),
                latestContractRun = latestRun, work = work, tasks = decodeAgentCoreTaskProjection(session?.get("task_projection"), owner))
        }
    }
}
