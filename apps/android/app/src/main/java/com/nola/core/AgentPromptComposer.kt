@file:OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)

package com.nola.core

import com.nola.domain.model.ModelInput
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put

const val AGENT_PROMPT_COMPOSER_SCHEMA_VERSION = 1

@Serializable
enum class AgentPromptLayer {
    @SerialName("identity") Identity,
    @SerialName("safety") Safety,
    @SerialName("tool_policy") ToolPolicy,
    @SerialName("execution_policy") ExecutionPolicy,
    @SerialName("memory_policy") MemoryPolicy,
    @SerialName("host_capabilities") HostCapabilities,
    @SerialName("runtime_state") RuntimeState,
    @SerialName("skill_context") SkillContext,
    @SerialName("conversation_context") ConversationContext,
    @SerialName("response_style") ResponseStyle,
}

@Serializable
enum class AgentPromptTrust {
    @SerialName("host_fact") HostFact,
    @SerialName("host_instruction") HostInstruction,
    @SerialName("user_instruction") UserInstruction,
    @SerialName("reference") Reference,
}

@Serializable
data class AgentPromptFragment(
    val id: String,
    val layer: AgentPromptLayer,
    val trust: AgentPromptTrust,
    val cacheable: Boolean,
    val content: String,
)

@Serializable
data class AgentPromptComposeInput(
    @SerialName("schema_version") val schemaVersion: Int = AGENT_PROMPT_COMPOSER_SCHEMA_VERSION,
    val fragments: List<AgentPromptFragment>,
)

@Serializable
data class AgentPromptComposition(
    @SerialName("stable_prefix") val stablePrefix: String,
    @SerialName("dynamic_suffix") val dynamicSuffix: String,
    val rendered: String,
    @SerialName("fragment_ids") val fragmentIds: List<String>,
    @SerialName("stable_prefix_sha256") val stablePrefixSha256: String,
    @SerialName("stable_fragment_sha256") val stableFragmentSha256: Map<String, String> = emptyMap(),
)

@Serializable
data class AgentPromptComposeError(val code: String, val message: String)

@Serializable
data class AgentPromptComposeResponse(
    @SerialName("schema_version") val schemaVersion: Int,
    val composition: AgentPromptComposition? = null,
    val error: AgentPromptComposeError? = null,
)

internal object AgentPromptComposerCodec {
    private val json = NolaJson.WireNoNulls

    fun encode(input: AgentPromptComposeInput): ByteArray =
        json.encodeToString(input).encodeToByteArray()

    fun decode(bytes: ByteArray): AgentPromptComposeResponse =
        json.decodeFromString(bytes.decodeToString())
}

fun interface AgentPromptComposer {
    fun compose(fragments: List<AgentPromptFragment>): AgentPromptComposition
}

object CoreAgentPromptComposer : AgentPromptComposer {
    override fun compose(fragments: List<AgentPromptFragment>): AgentPromptComposition {
        check(AgentCoreNative.isPromptComposerAvailable) {
            "Nola Core prompt composer ABI 1 is unavailable"
        }
        val bytes = AgentCoreNative.nativeComposeAgentPrompt(
            AgentPromptComposerCodec.encode(AgentPromptComposeInput(fragments = fragments)),
        ) ?: error("Nola Core prompt composer returned no response")
        val response = AgentPromptComposerCodec.decode(bytes)
        check(response.schemaVersion == AGENT_PROMPT_COMPOSER_SCHEMA_VERSION) {
            "Unexpected Nola Core prompt composer schema ${response.schemaVersion}"
        }
        response.error?.let { error("Nola Core prompt composition failed (${it.code}): ${it.message}") }
        return response.composition ?: error("Nola Core prompt composer returned no composition")
    }
}
