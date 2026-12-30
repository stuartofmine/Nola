package com.nola.llm.provider

import com.nola.core.AgentCoreNative
import com.nola.core.NolaJson
import com.nola.core.bool
import com.nola.core.int
import com.nola.core.obj
import com.nola.core.str
import com.nola.data.local.AndroidApplicationRuntime
import com.nola.domain.model.ModelInput
import com.nola.domain.model.ModelWireProtocol
import com.nola.domain.model.providerMessages
import com.nola.llm.LlmRequestException
import com.nola.llm.LlmStreamEvent
import com.nola.llm.LlmStreamUsage
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.flowOn
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonObject

/**
 * Single-source Core remote LLM streaming client for Android.
 *
 * Delegates OpenAI Chat Completions, OpenAI Responses (including encrypted
 * reasoning continuation replay), Anthropic Messages, privacy redaction,
 * retry backoff, and reactive image-unsupported HTTP 400 fallback directly
 * to Rust Core (`nola-llm`).
 */
internal object CoreRemoteLlmClient {
    private fun buildCoreRequestPayload(
        input: ModelInput,
        config: OpenAiProvider.Config,
    ): ByteArray {
        val protocol = when (config.wireProtocol) {
            ModelWireProtocol.Responses -> "openai_responses"
            ModelWireProtocol.ChatCompletions -> "openai_chat"
            ModelWireProtocol.Anthropic -> "anthropic"
            ModelWireProtocol.Gemini -> "gemini"
        }
        val enableThinking = input.userPrefs["enable_thinking"] != "false"
        val budget = config.reasoningSelection?.takeIf { it.str("kind") == "budget" }?.int("tokens")
        val reasoningEffort = if (enableThinking && budget == null) {
            config.reasoningSelection?.str("value")
                ?.takeUnless { it.isBlank() || it.equals("automatic", ignoreCase = true) }
        } else {
            null
        }
        val payload = buildJsonObject {
            put("protocol", protocol)
            put("endpoint", config.baseUrl)
            if (config.chatGptPlan == null) put("api_key", config.apiKey)
            put("model", config.model)
            put("locale", java.util.Locale.getDefault().toLanguageTag())
            put("max_output_tokens", config.maxCompletionTokens)
            put("stream", true)
            if (config.executionCapabilities.samplingParameters) {
                put("temperature", config.temperature.toDouble())
                put("top_p", config.topP.toDouble())
            }
            reasoningEffort?.takeIf(String::isNotBlank)?.let { put("reasoning_effort", it) }
            if (config.supportsPromptCacheKey) {
                input.stablePromptDigest?.let { put("stable_prompt_digest", it) }
                config.promptCacheKey?.let { put("prompt_cache_key", it) }
                config.promptCacheKeyPrefix?.let { put("prompt_cache_key_prefix", it) }
            }
            putJsonObject("capabilities") {
                put("toolCalls", config.executionCapabilities.toolCalls)
                put("imageInput", config.executionCapabilities.imageInput)
                put("imageGeneration", config.executionCapabilities.imageGeneration)
                put("videoGeneration", config.executionCapabilities.videoGeneration)
                put("reasoning", config.executionCapabilities.reasoning)
                put("samplingParameters", config.executionCapabilities.samplingParameters)
                put("streamReasoning", true)
                put("supportsReasoningSummary", config.reasoningSummarySupported == true)
            }
            put("messages", JsonArray(input.copy(attachments = emptyList()).providerMessages()))
            if (input.attachments.isNotEmpty()) {
                put("attachments", buildJsonArray {
                    input.attachments.forEach { att ->
                        add(buildJsonObject {
                            put("name", att.name)
                            put("mime_type", att.mimeType)
                            att.text?.let { put("text", it) }
                            if (att.base64Data.isNotBlank()) put("base64_data", att.base64Data)
                        })
                    }
                })
            }
            if (input.tools.isNotEmpty()) {
                put("tools", JsonArray(input.tools))
                put("parallel_tool_calls", input.userPrefs["parallel_tool_calls"] == "true")
                input.userPrefs["required_tool_name"]?.trim()?.takeIf(String::isNotEmpty)?.let { name ->
                    putJsonObject("tool_choice") {
                        put("type", "function")
                        put("name", name)
                    }
                }
            }
            input.providerContinuation?.let { put("provider_continuation", it) }
            putJsonObject("generation") {
                put("enableThinking", enableThinking)
                put("chatOutputTokenField", config.executionCapabilities.chatOutputTokenField.requestKey(config.baseUrl))
                if (enableThinking && budget != null) put("thinkingBudget", budget)
                config.seed?.let { put("seed", it) }
                val stops = config.stopSequences.lines().map(String::trim).filter(String::isNotEmpty)
                if (stops.isNotEmpty()) put("stop", JsonArray(stops.map(::JsonPrimitive)))
                if (config.sendTopK) config.topK?.let { put("topK", it) }
                config.repetitionPenalty?.let { put("repetitionPenalty", it) }
                if (config.presencePenalty != 0.0) put("presencePenalty", config.presencePenalty)
                if (config.frequencyPenalty != 0.0) put("frequencyPenalty", config.frequencyPenalty)
            }
        }
        return payload.toString().toByteArray(Charsets.UTF_8)
    }

    fun streamEvents(
        runtime: AndroidApplicationRuntime,
        input: ModelInput,
        config: OpenAiProvider.Config,
    ): Flow<LlmStreamEvent> = flow {
        check(AgentCoreNative.isLlmStreamAvailable)
        val payload = buildCoreRequestPayload(input, config)
        val handle = runtime.startModelStream(payload)
        if (handle == 0L) {
            throw IllegalStateException("Core remote LLM stream failed to start for model '${config.model}'")
        }
        try {
            var receivedText = false
            while (true) {
                currentCoroutineContext().ensureActive()
                val raw = AgentCoreNative.nativeLlmStreamPoll(handle, 100) ?: throw java.io.EOFException()
                val event = NolaJson.Lenient.decodeFromString<JsonObject>(raw.toString(Charsets.UTF_8))
                when (event.str("kind")) {
                    "idle" -> continue
                    "stream_reset" -> {
                        receivedText = false
                        emit(LlmStreamEvent.StreamReset)
                    }
                    "eof" -> throw java.io.EOFException()
                    "text_delta" -> event.str("text")?.takeIf(String::isNotEmpty)?.let {
                        receivedText = true
                        emit(LlmStreamEvent.TextDelta(it))
                    }
                    "reasoning_delta" -> event.str("text")?.takeIf(String::isNotEmpty)?.let { emit(LlmStreamEvent.ReasoningDelta(it)) }
                    "tool_call_delta" -> emit(
                        LlmStreamEvent.ToolCallDelta(
                            index = event.int("index") ?: 0,
                            callId = event.str("call_id").orEmpty(),
                            capabilityId = event.str("name").orEmpty(),
                            argumentsDelta = event.str("arguments_delta").orEmpty(),
                        )
                    )
                    "usage" -> {
                        val prompt = event.int("input_tokens")
                        val completion = event.int("output_tokens")
                        emit(
                            LlmStreamEvent.Usage(
                                LlmStreamUsage(
                                    promptTokens = prompt,
                                    cachedInputTokens = event.int("cache_read_tokens"),
                                    cacheWriteInputTokens = event.int("cache_write_tokens"),
                                    completionTokens = completion,
                                    totalTokens = if (prompt != null && completion != null) prompt + completion else null,
                                    reasoningTokens = event.int("reasoning_tokens"),
                                )
                            )
                        )
                    }
                    "continuation" -> event.obj("value")?.let { emit(LlmStreamEvent.Continuation(it)) }
                    "completed" -> {
                        if (!receivedText) event.str("content")?.takeIf(String::isNotEmpty)?.let {
                            emit(LlmStreamEvent.TextDelta(it))
                        }
                        emit(LlmStreamEvent.Completed(event.str("stop_reason") ?: "stop"))
                        break
                    }
                    "error" -> throw LlmRequestException(
                        statusCode = event.int("status_code") ?: 500,
                        retryable = event.bool("retryable") ?: false,
                        providerErrorCode = event.str("code"),
                        message = event.str("message") ?: "Core remote LLM stream error",
                    )
                }
            }
        } finally {
            AgentCoreNative.nativeLlmStreamCancel(handle)
            AgentCoreNative.nativeLlmStreamFree(handle)
        }
    }.flowOn(Dispatchers.IO)
}
