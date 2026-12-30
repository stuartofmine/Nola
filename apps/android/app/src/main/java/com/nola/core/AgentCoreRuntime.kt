@file:OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)

package com.nola.core

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

internal object AgentCoreNative {
    private val loaded: Boolean = runCatching {
        System.loadLibrary("nola_core_jni")
    }.isSuccess

    val isLoaded: Boolean
        get() = loaded

    val isIntelligenceAvailable: Boolean
        get() = loaded && runCatching { nativeIntelligenceAbiVersion() == 1 }.getOrDefault(false)

    val isToolPolicyAvailable: Boolean
        get() = loaded && runCatching { nativeToolPolicyAbiVersion() == 1 }.getOrDefault(false)

    val isPromptComposerAvailable: Boolean
        get() = loaded && runCatching { nativePromptComposerAbiVersion() == 1 }.getOrDefault(false)

    val isMemorySelectionAvailable: Boolean
        get() = loaded && runCatching { nativeMemorySelectionAbiVersion() == 1 }.getOrDefault(false)

    val isApplicationAvailable: Boolean
        get() = loaded && runCatching {
            supportsApplicationContract(nativeApplicationAbiVersion(), nativeApplicationProtocolVersion())
        }.getOrDefault(false)

    val isLlmStreamAvailable: Boolean
        get() = loaded && runCatching { nativeLlmStreamAbiVersion() == 1 }.getOrDefault(false)

    val isAgentTurnAvailable: Boolean
        get() = loaded && runCatching { nativeAgentTurnAbiVersion() == 1 }.getOrDefault(false)

    val isRemoteHostAvailable: Boolean
        get() = loaded && runCatching { nativeRemoteHostAbiVersion() == 1 }.getOrDefault(false)

    // Match the single shipped Application command contract, never a raw Core ABI.
    internal fun supportsApplicationContract(abi: Int, protocol: Int): Boolean = abi == 1 && protocol == 1

    external fun nativeGithubSkillPackage(root: ByteArray, request: ByteArray): ByteArray?
    external fun nativeMobileMcpRetain(handle: Long): Long
    external fun nativeMobileMcpHost(handle: Long, input: ByteArray): ByteArray?
    external fun nativeIntelligenceAbiVersion(): Int
    external fun nativeSoftwareUpdate(input: ByteArray): ByteArray?
    external fun nativeMemorySelectionAbiVersion(): Int
    external fun nativeMemorySelect(input: ByteArray): ByteArray?
    external fun nativeDataSourceAbiVersion(): Int
    external fun nativeDataSourceResolve(input: ByteArray): ByteArray?
    external fun nativeResourceAccessAbiVersion(): Int
    external fun nativeResourceAccessEvaluate(input: ByteArray): ByteArray?
    external fun nativeToolPolicyAbiVersion(): Int
    external fun nativeToolPolicy(input: ByteArray): ByteArray?
    external fun nativePromptComposerAbiVersion(): Int
    external fun nativeComposeAgentPrompt(input: ByteArray): ByteArray?
    external fun nativeParseAgentModelOutput(input: ByteArray): ByteArray?
    external fun nativeStitchAgentModelContinuation(input: ByteArray): ByteArray?
    external fun nativeApplicationIntelligenceIngest(handle: Long, input: ByteArray): ByteArray?
    external fun nativeApplicationIntelligenceRecall(handle: Long, input: ByteArray): ByteArray?
    external fun nativeApplicationIntelligenceSnapshot(handle: Long): ByteArray?
    external fun nativeApplicationIntelligenceClear(handle: Long): Boolean
    external fun nativeApplicationAbiVersion(): Int
    external fun nativeApplicationOpen(path: ByteArray): Long
    external fun nativeApplicationLastOpenError(): String?
    external fun nativeApplicationExecute(handle: Long, command: ByteArray): ByteArray?
    external fun nativeApplicationExpertHostOperation(handle: Long, operation: ByteArray): ByteArray?
    external fun nativeApplicationAttestEditedResendHostPolicy(handle: Long, target: ByteArray, config: ByteArray): ByteArray?
    external fun nativeApplicationProtocolVersion(): Int
    external fun nativeApplicationSubmit(handle: Long, envelope: ByteArray): ByteArray?
    external fun nativeChildPumpStart(application: Long, input: ByteArray): Long
    external fun nativeChildPumpPoll(handle: Long, waitMs: Int): ByteArray?
    external fun nativeChildPumpRespond(handle: Long, input: ByteArray): ByteArray?
    external fun nativeChildPumpClose(handle: Long)
    external fun nativeChildPumpFree(handle: Long)
    external fun nativeApplicationFree(handle: Long)
    external fun nativeLlmStreamAbiVersion(): Int
    external fun nativeLlmStreamStart(input: ByteArray): Long
    external fun nativeApplicationLlmStreamStart(application: Long, input: ByteArray): Long
    external fun nativeLlmStreamPoll(handle: Long, waitMs: Int): ByteArray?
    external fun nativeLlmStreamCancel(handle: Long)
    external fun nativeLlmStreamFree(handle: Long)
    external fun nativeExtractDocument(metadata: ByteArray, input: ByteArray): ByteArray?
    external fun nativeToolMetadata(name: ByteArray): ByteArray?
    external fun nativeDefaultCapabilities(): ByteArray?
    external fun nativeModelCatalogParse(input: ByteArray): ByteArray?
    external fun nativeModelCatalogEnrichProps(input: ByteArray): ByteArray?
    external fun nativeModelCatalogDiscover(input: ByteArray): ByteArray?
    external fun nativeValidateRemoteEndpointUrl(url: ByteArray): ByteArray?
    external fun nativeContextBudget(input: ByteArray): ByteArray?
    external fun nativeClassifyError(input: ByteArray): ByteArray?
    external fun nativeWebToolExecute(input: ByteArray): ByteArray?
    external fun nativeEstimateTokens(text: ByteArray): Long
    external fun nativeEstimateJsonTokens(jsonBytes: ByteArray): Long
    external fun nativeMarkdown(text: ByteArray, live: Boolean): ByteArray?
    external fun nativeRevealStep(waiting: ByteArray, elapsed: Double, quiet: Double, carry: DoubleArray): Int
    external fun nativeAgentTurnAbiVersion(): Int
    external fun nativeAgentTurnStart(application: Long, input: ByteArray): Long
    external fun nativeAgentTurnPoll(handle: Long, waitMs: Int): ByteArray?
    external fun nativeAgentTurnRespond(handle: Long, input: ByteArray): ByteArray?
    external fun nativeAgentTurnCancel(handle: Long)
    external fun nativeAgentTurnFree(handle: Long)
    external fun nativeRemoteHostAbiVersion(): Int
    external fun nativeRemoteHostRequest(input: ByteArray): ByteArray?
    external fun nativeRemoteHostStreamStart(input: ByteArray): Long
    external fun nativeRemoteHostStreamPoll(handle: Long, waitMs: Int): ByteArray?
    external fun nativeRemoteHostStreamCancel(handle: Long)
    external fun nativeRemoteHostStreamFree(handle: Long)
    external fun nativeLanDiscover(input: ByteArray): ByteArray?
    external fun nativeAutomationPlan(input: ByteArray): ByteArray?
    external fun nativeApprovalWords(input: ByteArray): ByteArray?
}

/** Pure evaluation only: no execution handle or mutable reducer authority. */
object AgentCoreToolPolicyEvaluator {
    fun evaluate(input: AgentCoreToolPolicyInput): AgentCoreToolPolicyOutput? {
        if (!AgentCoreNative.isToolPolicyAvailable) return null
        val bytes = AgentCoreNative.nativeToolPolicy(AgentCoreToolPolicyCodec.encode(input))
            ?: return null
        return AgentCoreToolPolicyCodec.decode(bytes)
    }
}

@Serializable
data class AgentCoreRuntimeConfig(
    val platform: String = "android",
    @SerialName("execution_mode") val executionMode: String = "device_local",
    @SerialName("host_id") val hostId: String? = null,
    val model: String? = null,
    @SerialName("prepared_host_invocation") val preparedHostInvocation: JsonObject? = null,
    @SerialName("stable_prompt_digest") val stablePromptDigest: String? = null,
    @SerialName("prompt_fragment_ids") val promptFragmentIds: List<String> = emptyList(),
    @SerialName("stable_prompt_fragment_digests") val stablePromptFragmentDigests: Map<String, String> = emptyMap(),
    @SerialName("max_iterations") val maxIterations: Int = 0,
    @SerialName("context_window_tokens") val contextWindowTokens: Int? = null,
    @SerialName("compact_threshold_tokens") val compactThresholdTokens: Int? = null,
    @SerialName("reserved_output_tokens") val reservedOutputTokens: Int = 16_384,
    @SerialName("discloses_to_cloud") val disclosesToCloud: Boolean = true,
    @SerialName("granted_capabilities") val grantedCapabilities: List<String> = listOf("network")
)

/**
 * Canonical policy used by both the foreground Turn and its deferred worker.
 * Keeping one typed builder prevents cold recovery from restoring the same
 * checkpoint with a different policy and makes Turn completion enqueue work.
 */
internal fun automaticMemoryPolicyConfig(): JsonObject = buildJsonObject {
    put("long_term_enabled", true)
    put("automatic_extraction_enabled", true)
    put("search_limit", 20)
    put("minimum_confidence", 0.5)
    put("maximum_age_days", JsonNull)
    put("allowed_sensitivities", JsonArray(emptyList()))
}

@Serializable
data class AgentCoreMessage(
    val role: String,
    val content: String,
    val name: String? = null,
    @SerialName("tool_call_id") val toolCallId: String? = null,
    @SerialName("tool_calls") val toolCalls: List<JsonObject> = emptyList(),
    @SerialName("context_kind") val contextKind: String? = null,
    @SerialName("context_source_id") val contextSourceId: String? = null,
    @SerialName("context_system_source") val contextSystemSource: String? = null,
)

@Serializable
data class AgentCoreTokenUsage(
    @SerialName("prompt_tokens") val promptTokens: Int? = null,
    @SerialName("cached_input_tokens") val cachedInputTokens: Int? = null,
    @SerialName("cache_write_input_tokens") val cacheWriteInputTokens: Int? = null,
    @SerialName("completion_tokens") val completionTokens: Int? = null,
    @SerialName("total_tokens") val totalTokens: Int? = null,
    @SerialName("reasoning_tokens") val reasoningTokens: Int? = null,
)

@Serializable
data class AgentActivePermissionPolicy(
    @SerialName("run_id") val runId: String,
    @SerialName("configuration_revision") val configurationRevision: Long,
    val profile: String,
) {
    init {
        require(runId.isNotBlank() && configurationRevision > 0 && profile in setOf("workspace_auto", "cautious", "allow_all")) {
            "Invalid active permission policy"
        }
    }
}

@Serializable
data class AgentPermissionInstruction(
    @SerialName("permission_request_id") val permissionRequestId: String,
    val instruction: String,
) {
    init {
        require(permissionRequestId.isNotBlank() && instruction.isNotBlank()) {
            "Invalid permission instruction metadata"
        }
    }
}
