package com.nola.data.local

import com.nola.core.AndroidAgentPermissionMode
import kotlinx.serialization.json.*

/** Definition authority and occurrence ownership; never a client success flag. */
data class AndroidAutomationSpec(val prompt: String, val hostId: String,
    val permissionProfile: String, val contextRefs: List<Pair<String, String>>, val skillRefs: List<String>) {
    init {
        require(prompt.isNotBlank() && hostId.isNotBlank())
        AndroidAgentPermissionMode.fromWireValue(permissionProfile)
        require(contextRefs.all { it.first in setOf("personal_data", "web_source") && it.second.isNotBlank() })
        require(skillRefs.all(String::isNotBlank))
    }
    fun toJson(): JsonObject = buildJsonObject {
        put("prompt", prompt)
        put("execution_scope", buildJsonObject { put("kind", "device_local"); put("host_id", hostId) })
        put("permission_profile", permissionProfile)
        put("model_selection", "use_current_default_at_admission")
        put("context_refs", JsonArray(contextRefs.map { (kind, id) -> buildJsonObject { put("kind", kind); put("id", id) } }))
        put("skill_refs", JsonArray(skillRefs.map(::JsonPrimitive)))
    }
}

data class AndroidAutomationLease(val occurrenceId: String, val definitionRevision: Long,
    val workerId: String, val leaseToken: String) {
    init {
        require(definitionRevision > 0)
        require(occurrenceId.isNotBlank() && workerId.isNotBlank() && leaseToken.isNotBlank())
    }
    fun toJson() = buildJsonObject {
        put("occurrence_id", occurrenceId); put("definition_revision", definitionRevision)
        put("worker_id", workerId); put("lease_token", leaseToken)
    }
}
