// SPDX-License-Identifier: Apache-2.0
package com.nola.domain.model

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.contentOrNull

@Serializable
data class ReplyAttribution(
    val kind: String = KIND_NOLA,
    @SerialName("expert_id") val expertId: String? = null,
    @SerialName("expert_name") val expertName: String? = null,
    @SerialName("backend_id") val backendId: String? = null,
    @SerialName("backend_name") val backendName: String? = null,
    @SerialName("model_id") val modelId: String? = null,
) {
    val normalizedKind: String
        get() = when (kind.trim().lowercase()) {
            KIND_EXPERT -> KIND_EXPERT
            KIND_EXTERNAL_AGENT -> KIND_EXTERNAL_AGENT
            KIND_EXPERT_VIA_EXTERNAL -> KIND_EXPERT_VIA_EXTERNAL
            else -> KIND_NOLA
        }

    val isNola: Boolean
        get() = normalizedKind == KIND_NOLA

    val isExpert: Boolean
        get() = normalizedKind == KIND_EXPERT

    val isExternalAgent: Boolean
        get() = normalizedKind == KIND_EXTERNAL_AGENT

    val isExpertViaExternal: Boolean
        get() = normalizedKind == KIND_EXPERT_VIA_EXTERNAL

    val displayBackendName: String?
        get() = backendName?.trim()?.takeIf { it.isNotEmpty() }
            ?: displayNameForBackend(backendId)

    companion object {
        const val KIND_NOLA = "nola"
        const val KIND_EXPERT = "expert"
        const val KIND_EXTERNAL_AGENT = "external_agent"
        const val KIND_EXPERT_VIA_EXTERNAL = "expert_via_external"

        fun displayNameForBackend(backendId: String?): String? {
            val trimmed = backendId?.trim()?.takeIf { it.isNotEmpty() } ?: return null
            return when (trimmed.lowercase()) {
                KIND_NOLA -> null
                "codex" -> "Codex"
                "antigravity", "agy" -> "Antigravity"
                "claude_code", "claude-code", "claude" -> "Claude Code"
                "opencode", "open_code", "open-code" -> "OpenCode"
                else -> trimmed
            }
        }

        fun derive(
            expertId: String? = null,
            expertName: String? = null,
            executionBackend: String? = null,
            backendName: String? = null,
            modelId: String? = null,
        ): ReplyAttribution {
            val cleanExpertId = expertId?.trim()?.takeIf { it.isNotEmpty() }
            val cleanExpertName = expertName?.trim()?.takeIf { it.isNotEmpty() }
            val cleanBackendId = executionBackend?.trim()
                ?.takeIf { it.isNotEmpty() && !it.equals(KIND_NOLA, ignoreCase = true) }
            val cleanBackendName = backendName?.trim()?.takeIf { it.isNotEmpty() }
            val cleanModelId = modelId?.trim()?.takeIf { it.isNotEmpty() }

            val hasExpert = cleanExpertName != null
            val hasExternal = cleanBackendId != null || cleanBackendName != null
            val kind = when {
                hasExpert && hasExternal -> KIND_EXPERT_VIA_EXTERNAL
                hasExpert -> KIND_EXPERT
                hasExternal -> KIND_EXTERNAL_AGENT
                else -> KIND_NOLA
            }
            return ReplyAttribution(
                kind = kind,
                expertId = if (hasExpert) cleanExpertId else null,
                expertName = cleanExpertName,
                backendId = if (hasExternal) cleanBackendId else null,
                backendName = if (hasExternal) (cleanBackendName ?: displayNameForBackend(cleanBackendId)) else null,
                modelId = cleanModelId,
            )
        }

        fun fromJsonObject(obj: JsonObject): ReplyAttribution {
            val expertId = obj.optStr("expert_id", "expertId")
            val expertName = obj.optStr("expert_name", "expertName")
            val backendId = obj.optStr("backend_id", "backendId")
            val backendName = obj.optStr("backend_name", "backendName")
            val modelId = obj.optStr("model_id", "modelId")
            val rawKind = obj.optStr("kind")?.lowercase()
            val resolvedKind = when (rawKind) {
                KIND_NOLA, KIND_EXPERT, KIND_EXTERNAL_AGENT, KIND_EXPERT_VIA_EXTERNAL -> rawKind
                else -> derive(
                    expertId = expertId,
                    expertName = expertName,
                    executionBackend = backendId,
                    backendName = backendName,
                    modelId = modelId,
                ).kind
            }
            return ReplyAttribution(
                kind = resolvedKind,
                expertId = expertId,
                expertName = expertName,
                backendId = backendId,
                backendName = backendName ?: displayNameForBackend(backendId),
                modelId = modelId,
            )
        }

        fun fromJsonElement(element: JsonElement?): ReplyAttribution? {
            val obj = element as? JsonObject ?: return null
            return fromJsonObject(obj)
        }

        fun parseFromMessageJson(
            messageObj: JsonObject,
            fallbackExecutionBackend: String? = null,
        ): ReplyAttribution {
            val explicit = (messageObj["reply_attribution"] ?: messageObj["replyAttribution"]) as? JsonObject
            if (explicit != null) {
                return fromJsonObject(explicit)
            }
            return derive(
                expertId = messageObj.optStr("expert_id", "expertId"),
                expertName = messageObj.optStr("expert_name", "expertName"),
                executionBackend = messageObj.optStr("execution_backend", "executionBackend", "backend_id", "backendId")
                    ?: fallbackExecutionBackend,
                backendName = messageObj.optStr("backend_name", "backendName"),
                modelId = messageObj.optStr("model_id", "modelId", "model"),
            )
        }

        fun parseOptionalFromMessageJson(
            messageObj: JsonObject,
            fallbackExecutionBackend: String? = null,
        ): ReplyAttribution? {
            val explicit = (messageObj["reply_attribution"] ?: messageObj["replyAttribution"]) as? JsonObject
            if (explicit != null) {
                return fromJsonObject(explicit)
            }
            val derived = derive(
                expertId = messageObj.optStr("expert_id", "expertId"),
                expertName = messageObj.optStr("expert_name", "expertName"),
                executionBackend = messageObj.optStr("execution_backend", "executionBackend", "backend_id", "backendId")
                    ?: fallbackExecutionBackend,
                backendName = messageObj.optStr("backend_name", "backendName"),
                modelId = messageObj.optStr("model_id", "modelId", "model"),
            )
            return if (derived.isNola) null else derived
        }

        private fun JsonObject.optStr(vararg keys: String): String? {
            for (key in keys) {
                val value = (this[key] as? JsonPrimitive)
                    ?.takeIf { it.isString }
                    ?.contentOrNull
                    ?.trim()
                if (!value.isNullOrEmpty()) return value
            }
            return null
        }
    }
}
