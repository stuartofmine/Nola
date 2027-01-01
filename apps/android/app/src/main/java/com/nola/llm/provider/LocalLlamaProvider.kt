package com.nola.llm.provider

import com.nola.core.NolaJson
import android.content.Context
import com.arm.aichat.AiChat
import com.arm.aichat.InferenceEngine
import com.arm.aichat.UnsupportedArchitectureException
import com.arm.aichat.UnsupportedDeviceException
import com.nola.R
import com.nola.domain.model.ModelInput
import com.nola.domain.model.ModelOutput
import com.nola.domain.model.ModelParameters
import com.nola.domain.model.providerMessages
import com.nola.llm.LlmClient
import com.nola.llm.local.DeviceModelRecord
import com.nola.llm.local.DeviceModelStore
import dagger.hilt.android.qualifiers.ApplicationContext
import java.util.concurrent.atomic.AtomicLong
import javax.inject.Inject
import javax.inject.Singleton
import kotlin.time.Duration
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collect
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject

sealed interface LocalModelRuntimeState {
    data object Stopped : LocalModelRuntimeState
    data class Starting(val modelId: String) : LocalModelRuntimeState
    data class Ready(val modelId: String) : LocalModelRuntimeState
    data class Generating(val modelId: String) : LocalModelRuntimeState
    data class Failed(val modelId: String?, val message: String) : LocalModelRuntimeState
}

@Singleton
class LocalLlamaProvider @Inject constructor(
    @ApplicationContext private val context: Context,
    private val modelStore: DeviceModelStore,
) : LlmClient {
    private val engine: InferenceEngine = AiChat.getInferenceEngine(context)
    private val json = NolaJson.Strict
    private val engineOperation = Mutex()
    private val stopScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val loadGeneration = AtomicLong(0L)
    private val _state = MutableStateFlow<LocalModelRuntimeState>(LocalModelRuntimeState.Stopped)
    val state: StateFlow<LocalModelRuntimeState> = _state.asStateFlow()

    var activeModel: DeviceModelRecord? = null
        private set
    var parameters: ModelParameters = ModelParameters()
        private set

    suspend fun start(model: DeviceModelRecord, parameters: ModelParameters) {
        require(parameters.maxContextTokens > 0 && parameters.maxContextTokens <= model.contextWindow) {
            "The requested context exceeds the installed model capacity"
        }
        check(engineOperation.tryLock()) { "The local model is executing another operation" }
        try {
            loadGeneration.incrementAndGet()
            if (activeModel == model && this.parameters == parameters && _state.value is LocalModelRuntimeState.Ready) return
            stopLocked()
            _state.value = LocalModelRuntimeState.Starting(model.id)
            try {
                engine.loadModel(
                    pathToModel = modelStore.modelPath(model),
                    contextSize = parameters.maxContextTokens,
                    temperature = parameters.temperature,
                    topK = parameters.topK ?: 40,
                    topP = parameters.topP,
                )
                engine.setSystemPrompt(
                    "You are Nola. Follow the complete policy, conversation, context, and tool contracts supplied in each user turn."
                )
                this.activeModel = model
                this.parameters = parameters
                _state.value = LocalModelRuntimeState.Ready(model.id)
            } catch (error: Throwable) {
                if (error is CancellationException) {
                    stopLocked()
                    throw error
                }
                stopLocked()
                val reason = when (error) {
                    is UnsupportedDeviceException -> context.getString(R.string.models_local_unsupported_device)
                    is UnsupportedArchitectureException -> context.getString(R.string.models_local_unsupported_model)
                    else -> null
                }
                _state.value = LocalModelRuntimeState.Failed(model.id, reason ?: error.message ?: error::class.java.simpleName)
                throw reason?.let { IllegalStateException(it, error) } ?: error
            }
        } finally { engineOperation.unlock() }
    }

    fun stop() {
        val stopTargetGen = loadGeneration.get()
        if (engineOperation.tryLock()) {
            try {
                if (loadGeneration.get() == stopTargetGen) {
                    stopLocked()
                }
            } finally {
                engineOperation.unlock()
            }
        } else {
            stopScope.launch {
                engineOperation.withLock {
                    if (loadGeneration.get() == stopTargetGen) {
                        stopLocked()
                    }
                }
            }
        }
    }

    suspend fun stopAsync() {
        engineOperation.withLock {
            withContext(Dispatchers.IO) {
                stopLocked()
            }
        }
    }

    private fun stopLocked() {
        val engineState = engine.state.value
        if (engineState !is InferenceEngine.State.Uninitialized && engineState !is InferenceEngine.State.Initialized) {
            engine.cleanUp()
        }
        activeModel = null
        _state.value = LocalModelRuntimeState.Stopped
    }

    override fun generateSummaryStream(input: ModelInput): Flow<String> = generateBoundStream(input, null, null)

    private fun generateBoundStream(input: ModelInput, expectedModel: String?, expectedParameters: ModelParameters?): Flow<String> = flow {
        check(engineOperation.tryLock()) { "The local model is executing another operation" }
        try {
            if (expectedModel != null) check(activeModel?.id == expectedModel && parameters == expectedParameters) {
                "The captured model or parameters are no longer loaded"
            }
            val model = requireReady()
            _state.value = LocalModelRuntimeState.Generating(model.id)
            try {
                engine.sendUserPrompt(buildPrompt(input), parameters.maxCompletionTokens)
                    .collect { emit(it) }
                _state.value = LocalModelRuntimeState.Ready(model.id)
            } catch (error: Throwable) {
                if (error is CancellationException) {
                    _state.value = LocalModelRuntimeState.Ready(model.id)
                    throw error
                }
                _state.value = LocalModelRuntimeState.Failed(model.id, error.message ?: error::class.java.simpleName)
                throw error
            }
        } finally { engineOperation.unlock() }
    }

    /** Identity is rechecked while holding the same lock as reload and generation. */
    internal fun clientForTurn(modelId: String, parameters: ModelParameters): LlmClient = object : LlmClient {
        override fun generateSummaryStream(input: ModelInput) = generateBoundStream(input, modelId, parameters)
        override suspend fun generateSummary(input: ModelInput, timeout: Duration?): ModelOutput {
            val generate: suspend () -> String = { buildString { generateSummaryStream(input).collect(::append) } }
            return ModelOutput(text = if (timeout == null) generate() else withTimeout(timeout.inWholeMilliseconds) { generate() })
        }
        override suspend fun chat(message: String, systemPrompt: String?, enableThinking: Boolean, timeout: Duration?): String =
            generateSummary(ModelInput(messages = listOf(mapOf("role" to "user", "content" to message)), systemPrompt = systemPrompt), timeout).text
    }

    override suspend fun generateSummary(input: ModelInput, timeout: Duration?): ModelOutput {
        val generate: suspend () -> String = {
            buildString { generateSummaryStream(input).collect(::append) }
        }
        val text = if (timeout != null) withTimeout(timeout.inWholeMilliseconds) { generate() } else generate()
        return ModelOutput(text = text)
    }

    override suspend fun chat(
        message: String,
        systemPrompt: String?,
        enableThinking: Boolean,
        timeout: Duration?,
    ): String = generateSummary(
        ModelInput(messages = listOf(mapOf("role" to "user", "content" to message)), systemPrompt = systemPrompt),
        timeout,
    ).text

    internal fun buildPrompt(input: ModelInput): String = buildString {
        val wire = ModelRequestPrivacy.redact(JsonObject(mapOf(
            "messages" to JsonArray(input.providerMessages()),
            "tools" to JsonArray(input.tools),
        )), "", "http://localhost")
        val filtered = json.parseToJsonElement(wire.decodeToString()).jsonObject
        append("<nola_request>\n")
        append("<messages>")
        append(filtered.getValue("messages"))
        append("</messages>\n")
        if (input.tools.isNotEmpty()) {
            append("<tools>")
            append(filtered.getValue("tools"))
            append("</tools>\n")
        }
        append("Respond to the final user message. Use only the supplied tool contract when a tool is needed.\n")
        append("</nola_request>")
    }

    private fun requireReady(): DeviceModelRecord {
        val model = activeModel
        check(model != null && _state.value is LocalModelRuntimeState.Ready) {
            "No on-device model is running"
        }
        return model
    }
}
