package com.nola.llm.provider

import com.nola.core.NolaJson
import com.nola.core.arr
import com.nola.core.obj
import com.nola.core.nonBlankExactStr
import com.nola.data.local.ApiModelCatalog
import com.nola.core.str
import com.nola.data.local.AndroidApplicationRuntime
import com.nola.data.local.ChatGptPlanRoute
import com.nola.domain.model.ModelExecutionCapabilities
import com.nola.domain.model.ModelInput
import com.nola.domain.model.ModelOutput
import com.nola.domain.model.ModelParameterLimits
import com.nola.domain.model.ModelParameters
import com.nola.domain.model.ModelWireProtocol
import com.nola.domain.model.providerMessages
import com.nola.llm.LlmClient
import com.nola.llm.LlmStreamEvent
import com.nola.llm.LlmStreamUsage
import javax.inject.Inject
import javax.inject.Singleton
import kotlin.time.Duration
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.emitAll
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.withTimeout
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put

private fun validateExecution(input: ModelInput, config: OpenAiProvider.Config) {
    val capabilities = config.executionCapabilities
    ModelParameterLimits.validatedOutputTokens(config.maxCompletionTokens)
    require(config.temperature in 0f..2f && config.topP in 0f..1f)
    require(config.topK == null || config.topK >= 1)
    require(config.presencePenalty in -2.0..2.0 && config.frequencyPenalty in -2.0..2.0)
    require(config.repetitionPenalty == null || config.repetitionPenalty.isFinite() && config.repetitionPenalty > 0)
    require(capabilities.imageInput || input.attachments.none { it.text == null }) {
        "This model does not declare image-input support"
    }
    if (!capabilities.toolCalls) {
        require(input.tools.isEmpty() && input.providerMessages().none { message ->
            message.str("role") == "tool" || message["tool_calls"] != null
        }) { "This model does not declare native tool-call support" }
    }
}

@Singleton
class OpenAiProvider @Inject constructor(
    private val runtime: AndroidApplicationRuntime,
) : LlmClient {

    data class Config(
        val baseUrl: String,
        val apiKey: String,
        val model: String,
        val wireProtocol: ModelWireProtocol = ModelWireProtocol.ChatCompletions,
        val executionCapabilities: ModelExecutionCapabilities = ModelExecutionCapabilities(),
        val temperature: Float = 0.7f,
        val topP: Float = 0.9f,
        val topK: Int? = null,
        val sendTopK: Boolean = false,
        val presencePenalty: Double = 0.0,
        val frequencyPenalty: Double = 0.0,
        val repetitionPenalty: Double? = null,
        val seed: Long? = null,
        val stopSequences: String = "",
        val maxCompletionTokens: Int = 16_384,
        val supportsPromptCacheKey: Boolean = false,
        val promptCacheKey: String? = null,
        val promptCacheKeyPrefix: String? = null,
        val reasoningSelection: JsonObject? = null,
        val reasoningSummarySupported: Boolean? = null,
        val chatGptPlan: ChatGptPlanRoute? = null,
    ) {
        fun withResolvedRuntime(runtime: JsonObject?): Config = if (runtime == null) this else copy(
            reasoningSelection = runtime["reasoning_selection"]?.takeUnless { it is JsonNull }?.jsonObject,
            reasoningSummarySupported = runtime.obj("model_capabilities")?.get("reasoning_summary_supported")
                ?.let { if (it == JsonNull) null else it.jsonPrimitive.boolean },
        )

        fun withParameters(value: ModelParameters): Config = copy(
            temperature = value.temperature,
            topP = value.topP,
            topK = value.topK,
            sendTopK = value.topK != null,
            maxCompletionTokens = value.maxCompletionTokens,
            presencePenalty = value.presencePenalty,
            frequencyPenalty = value.frequencyPenalty,
            repetitionPenalty = value.repetitionPenalty,
            seed = value.seed,
            stopSequences = value.stopSequences,
        )
    }

    var config: Config? = null

    // The returned instance is not the mutable application-wide provider.
    internal fun clientForTurn(configuration: Config): LlmClient =
        OpenAiProvider(runtime).apply { config = configuration }

    override val supportsNativeEventStream: Boolean get() = true

    suspend fun testConnection(
        baseUrl: String,
        apiKey: String,
        wireProtocol: ModelWireProtocol = ModelWireProtocol.ChatCompletions,
    ): Int = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
        val normalized = baseUrl.trim().trimEnd('/')
        require(normalized.isNotEmpty()) { "Endpoint must not be empty" }
        discoverRemoteModelsViaCore(normalized, apiKey, wireProtocol).models.size
    }

    override suspend fun generateSummary(input: ModelInput, timeout: Duration?): ModelOutput {
        if (config == null) return ModelOutput("No model configured")
        val collectOutput: suspend () -> ModelOutput = {
            val text = StringBuilder()
            val reasoning = StringBuilder()
            val toolStates = linkedMapOf<Int, NativeToolCallState>()
            var usage = LlmStreamUsage()
            var continuation: JsonObject? = null
            var finishReason = "stop"
            generateEventStream(input).collect { event ->
                when (event) {
                    LlmStreamEvent.StreamReset -> {
                        text.clear()
                        reasoning.clear()
                        toolStates.clear()
                        usage = LlmStreamUsage()
                        continuation = null
                        finishReason = "stop"
                    }
                    is LlmStreamEvent.TextDelta -> text.append(event.text)
                    is LlmStreamEvent.ReasoningDelta -> reasoning.append(event.text)
                    is LlmStreamEvent.ToolCallDelta -> {
                        val state = toolStates.getOrPut(event.index) {
                            NativeToolCallState(callId = event.callId)
                        }
                        if (event.capabilityId.isNotEmpty()) {
                            state.capabilityId = event.capabilityId
                        }
                        state.pendingArguments.append(event.argumentsDelta)
                    }
                    is LlmStreamEvent.Usage -> usage = event.usage
                    is LlmStreamEvent.Continuation -> continuation = event.value
                    is LlmStreamEvent.Completed -> finishReason = event.finishReason
                }
            }
            val toolCalls = toolStates.values.map { state ->
                val rawArgs = state.pendingArguments.toString().ifEmpty { "{}" }
                val args = runCatching { NolaJson.Lenient.parseToJsonElement(rawArgs) as? JsonObject }
                    .getOrNull() ?: JsonObject(emptyMap())
                buildJsonObject {
                    put("id", state.callId)
                    put("name", state.capabilityId)
                    put("arguments", args)
                }
            }
            ModelOutput(
                text = text.toString(),
                tokensUsed = usage.totalTokens,
                finishReason = finishReason,
                reasoning = reasoning.toString(),
                toolCalls = toolCalls,
                providerContinuation = continuation,
            )
        }
        return if (timeout != null) withTimeout(timeout) { collectOutput() } else collectOutput()
    }

    override fun generateSummaryStream(input: ModelInput): Flow<String> = flow {
        if (config == null) return@flow
        val enableThinking = input.userPrefs["enable_thinking"] != "false"
        var thinkingOpen = false
        var emitted = false
        generateEventStream(input).collect { event ->
            when (event) {
                is LlmStreamEvent.StreamReset -> {
                    if (emitted) throw java.io.IOException("Stream reset after partial output")
                }
                is LlmStreamEvent.ReasoningDelta -> if (enableThinking && event.text.isNotEmpty()) {
                    if (!thinkingOpen) {
                        emit("<think>")
                        thinkingOpen = true
                    }
                    emitted = true
                    emit(event.text)
                }
                is LlmStreamEvent.TextDelta -> {
                    if (thinkingOpen) {
                        emit("</think>\n")
                        thinkingOpen = false
                    }
                    if (event.text.isNotEmpty()) emitted = true
                    emit(event.text)
                }
                else -> Unit
            }
        }
        if (thinkingOpen) emit("</think>\n")
    }

    override fun generateEventStream(input: ModelInput): Flow<LlmStreamEvent> = flow {
        val cfg = config ?: error("No model configured")
        validateExecution(input, cfg)
        emitAll(CoreRemoteLlmClient.streamEvents(runtime, input, cfg))
    }

    override suspend fun chat(
        message: String,
        systemPrompt: String?,
        enableThinking: Boolean,
        timeout: Duration?
    ): String = generateSummary(
        ModelInput(
            messages = listOf(mapOf("role" to "user", "content" to message)),
            systemPrompt = systemPrompt,
            userPrefs = mapOf("enable_thinking" to enableThinking.toString()),
        ),
        timeout = timeout,
    ).text
}

private class NativeToolCallState(
    val callId: String,
    var capabilityId: String = "",
    val pendingArguments: StringBuilder = StringBuilder(),
)

internal fun discoverRemoteModelsViaCore(
    endpoint: String,
    apiKey: String,
    wireProtocol: ModelWireProtocol = ModelWireProtocol.ChatCompletions,
): ApiModelCatalog {
    val req = buildJsonObject {
        put("endpoint", endpoint.trim())
        put("wire_protocol", wireProtocol.wireValue)
        put("api_key", apiKey)
    }.toString().toByteArray(Charsets.UTF_8)
    val raw = com.nola.core.AgentCoreNative.nativeModelCatalogDiscover(req)
        ?: throw IllegalStateException("Core model catalog discovery returned null")
    val obj = NolaJson.Lenient.decodeFromString<JsonObject>(raw.toString(Charsets.UTF_8))
    if (obj["ok"]?.jsonPrimitive?.content != "true") {
        val err = obj["error"]?.jsonPrimitive?.content?.takeIf { it.isNotBlank() } ?: "Model discovery failed"
        throw IllegalStateException(err)
    }
    val models = linkedMapOf<String, JsonObject>()
    for (item in obj.arr("models").orEmpty()) {
        val row = item as? JsonObject ?: continue
        val id = row.nonBlankExactStr("model_id") ?: continue
        if (ModelWireProtocol.fromWireValue(row.str("protocol").orEmpty()) == wireProtocol) {
            models.putIfAbsent(id, row)
        }
    }
    return ApiModelCatalog(endpoint.trim().trimEnd('/'), wireProtocol, models)
}
