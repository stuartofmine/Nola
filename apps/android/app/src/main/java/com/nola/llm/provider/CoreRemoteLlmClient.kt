package com.nola.llm.provider

import com.nola.core.AgentCoreNative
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
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonObject

/**
 * Single-source Core remote LLM streaming client for Android.
 *
 * Delegates OpenAI Chat Completions, OpenAI Responses (including encrypted
 * reasoning continuation replay), privacy redaction, retry backoff, and reactive
 * image-unsupported HTTP 400 fallback directly to Rust Core (`nola-llm`).
 */
internal object CoreRemoteLlmClient {
    private val json = Json { ignoreUnknownKeys = true; isLenient = true }

    fun isAvailableFor(config: OpenAiProvider.Config): Boolean {
        val url = config.baseUrl.trim().lowercase()
        return AgentCoreNative.isLlmStreamAvailable &&
            (url.startsWith("http://") || url.startsWith("https://"))
    }

    private fun buildCoreRequestPayload(
        input: ModelInput,
        config: OpenAiProvider.Config,
    ): ByteArray {
        val protocol = when (config.wireProtocol) {
            ModelWireProtocol.Responses -> "openai_responses"
            ModelWireProtocol.ChatCompletions -> "openai_chat"
            ModelWireProtocol.Anthropic -> "anthropic"
        }
        val enableThinking = input.userPrefs["enable_thinking"] != "false"
        val reasoningEffort = if (enableThinking) {
            config.reasoningSelection?.get("value")?.jsonPrimitive?.contentOrNull
                ?: if (config.executionCapabilities.reasoning) "medium" else null
        } else {
            null
        }
        val payload = buildJsonObject {
            put("protocol", protocol)
            put("endpoint", config.baseUrl)
            put("api_key", config.apiKey)
            put("model", config.model)
            put("max_output_tokens", config.maxCompletionTokens)
            put("stream", true)
            if (config.executionCapabilities.samplingParameters) {
                put("temperature", config.temperature.toDouble())
                put("top_p", config.topP.toDouble())
                config.topK?.let { put("top_k", it) }
            }
            reasoningEffort?.takeIf(String::isNotBlank)?.let { put("reasoning_effort", it) }
            config.promptCacheKey?.takeIf(String::isNotBlank)?.let { put("prompt_cache_key", it) }
            putJsonObject("capabilities") {
                put("toolCalls", config.executionCapabilities.toolCalls)
                put("imageInput", config.executionCapabilities.imageInput)
                put("reasoning", config.executionCapabilities.reasoning)
                put("samplingParameters", config.executionCapabilities.samplingParameters)
                put("streamReasoning", true)
            }
            put("messages", JsonArray(input.providerMessages()))
            if (input.attachments.isNotEmpty()) {
                put("attachments", buildJsonArray {
                    input.attachments.forEach { att ->
                        add(buildJsonObject {
                            put("name", att.name)
                            put("mime_type", att.mimeType)
                            put("base64_data", att.base64Data)
                        })
                    }
                })
            }
            if (input.tools.isNotEmpty()) {
                put("tools", JsonArray(input.tools))
            }
            input.providerContinuation?.let { put("provider_continuation", it) }
            val stops = config.stopSequences.lines().map(String::trim).filter(String::isNotEmpty)
            if (config.seed != null || stops.isNotEmpty() || config.topK != null || config.repetitionPenalty != null) {
                putJsonObject("generation") {
                    config.seed?.let { put("seed", it) }
                    if (stops.isNotEmpty()) put("stop", JsonArray(stops.map(::JsonPrimitive)))
                    if (config.sendTopK) config.topK?.let { put("top_k", it) }
                    config.repetitionPenalty?.let { put("repetition_penalty", it) }
                }
            }
        }
        return payload.toString().toByteArray(Charsets.UTF_8)
    }

    fun streamEvents(
        input: ModelInput,
        config: OpenAiProvider.Config,
    ): Flow<LlmStreamEvent> = flow {
        val requestBytes = buildCoreRequestPayload(input, config)
        val handle = AgentCoreNative.nativeLlmStreamStart(requestBytes)
        if (handle == 0L) {
            throw IllegalStateException("Core remote LLM stream failed to start for model '${config.model}'")
        }
        try {
            while (true) {
                currentCoroutineContext().ensureActive()
                val raw = AgentCoreNative.nativeLlmStreamPoll(handle, 100)
                    ?: break
                val event = json.decodeFromString<JsonObject>(raw.toString(Charsets.UTF_8))
                when (event["kind"]?.jsonPrimitive?.contentOrNull) {
                    "idle" -> continue
                    "eof" -> break
                    "stream_reset" -> continue
                    "text_delta" -> {
                        val text = event["text"]?.jsonPrimitive?.contentOrNull.orEmpty()
                        if (text.isNotEmpty()) emit(LlmStreamEvent.TextDelta(text))
                    }
                    "reasoning_delta" -> {
                        val text = event["text"]?.jsonPrimitive?.contentOrNull.orEmpty()
                        if (text.isNotEmpty()) emit(LlmStreamEvent.ReasoningDelta(text))
                    }
                    "tool_call_delta" -> {
                        emit(
                            LlmStreamEvent.ToolCallDelta(
                                index = event["index"]?.jsonPrimitive?.intOrNull ?: 0,
                                callId = event["call_id"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                                capabilityId = event["name"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                                argumentsDelta = event["arguments_delta"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                            )
                        )
                    }
                    "usage" -> {
                        val prompt = event["input_tokens"]?.jsonPrimitive?.intOrNull
                        val completion = event["output_tokens"]?.jsonPrimitive?.intOrNull
                        val total = if (prompt != null && completion != null) prompt + completion else null
                        emit(
                            LlmStreamEvent.Usage(
                                LlmStreamUsage(
                                    promptTokens = prompt,
                                    cachedInputTokens = event["cache_read_tokens"]?.jsonPrimitive?.intOrNull,
                                    cacheWriteInputTokens = event["cache_write_tokens"]?.jsonPrimitive?.intOrNull,
                                    completionTokens = completion,
                                    totalTokens = total,
                                    reasoningTokens = event["reasoning_tokens"]?.jsonPrimitive?.intOrNull,
                                )
                            )
                        )
                    }
                    "continuation" -> {
                        (event["value"] as? JsonObject)?.let { emit(LlmStreamEvent.Continuation(it)) }
                    }
                    "completed" -> {
                        val finish = event["stop_reason"]?.jsonPrimitive?.contentOrNull ?: "stop"
                        emit(LlmStreamEvent.Completed(finish))
                        break
                    }
                    "error" -> {
                        val status = event["status_code"]?.jsonPrimitive?.intOrNull ?: 500
                        val retryable = event["retryable"]?.jsonPrimitive?.booleanOrNull ?: false
                        val code = event["code"]?.jsonPrimitive?.contentOrNull
                        val message = event["message"]?.jsonPrimitive?.contentOrNull
                            ?: "Core remote LLM stream error"
                        throw LlmRequestException(
                            statusCode = status,
                            retryable = retryable,
                            providerErrorCode = code,
                            message = message,
                        )
                    }
                }
            }
        } finally {
            AgentCoreNative.nativeLlmStreamCancel(handle)
            AgentCoreNative.nativeLlmStreamFree(handle)
        }
    }.flowOn(Dispatchers.IO)

    fun streamSummaryText(
        input: ModelInput,
        config: OpenAiProvider.Config,
    ): Flow<String> = flow {
        val enableThinking = input.userPrefs["enable_thinking"] != "false"
        var thinkingOpen = false
        streamEvents(input, config).collect { event ->
            when (event) {
                is LlmStreamEvent.ReasoningDelta -> if (enableThinking && event.text.isNotEmpty()) {
                    if (!thinkingOpen) {
                        emit("<think>")
                        thinkingOpen = true
                    }
                    emit(event.text)
                }
                is LlmStreamEvent.TextDelta -> {
                    if (thinkingOpen) {
                        emit("</think>\n")
                        thinkingOpen = false
                    }
                    emit(event.text)
                }
                else -> Unit
            }
        }
        if (thinkingOpen) emit("</think>\n")
    }
}
