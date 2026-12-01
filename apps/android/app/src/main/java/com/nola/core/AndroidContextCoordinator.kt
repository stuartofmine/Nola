package com.nola.core

import com.nola.domain.model.ContextBreakdown
import com.nola.domain.model.ContextUsage
import com.nola.domain.model.ModelInput
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

enum class AndroidContextRoute {
    Cloud,
    Web,
    Local,
    PermissionResume,
    DeviceResume,
}

class AndroidContextPreparationException(message: String) : IllegalStateException(message)

data class AndroidContextRequest(
    val route: AndroidContextRoute,
    val messages: List<JsonObject>,
    val components: List<AgentCoreContextComponent>,
    val tools: List<JsonElement>,
    val budget: AgentCoreContextPrepareBudget,
    val mode: String = "normal",
    val existingSummary: String? = null,
    val userPrefs: Map<String, String> = emptyMap(),
)

data class AndroidPreparedContext(
    val route: AndroidContextRoute,
    val modelInput: ModelInput,
    val output: AgentCoreContextPrepareOutput,
    val turnContextComponents: List<AgentCoreContextComponent> = emptyList(),
)

/** Only forward Core-budgeted material from this turn. Imported system history cannot supply a reference. */
internal fun AndroidPreparedContext.modelReferences(): List<AgentCoreMessage> {
    val currentComponents = turnContextComponents.filter { it.kind != "system" }.associateBy { it.id }
    val admitted = output.componentMetrics.flatMap { it.usedIds + it.truncatedIds }.toSet()
    return output.messages.mapNotNull { message ->
        if (message["role"] != JsonPrimitive("system")) return@mapNotNull null
        val id = (message["id"] as? JsonPrimitive)?.content ?: return@mapNotNull null
        val component = currentComponents[id] ?: return@mapNotNull null
        val original = (component.content as? JsonPrimitive)?.content ?: return@mapNotNull null
        val bounded = (message["content"] as? JsonPrimitive)?.content ?: return@mapNotNull null
        val truncation = "\n...[truncated]"
        val approvedPrefix = bounded.endsWith(truncation) && original.startsWith(bounded.removeSuffix(truncation))
        if (id !in admitted || (bounded != original && !approvedPrefix)) return@mapNotNull null
        val kind = (message["context_kind"] as? JsonPrimitive)?.content ?: return@mapNotNull null
        val sourceId = (message["context_source_id"] as? JsonPrimitive)?.content
        val systemSource = (message["context_system_source"] as? JsonPrimitive)?.content
        if (kind != component.kind || sourceId != component.contextSourceId || systemSource != component.contextSystemSource) return@mapNotNull null
        id to AgentCoreMessage(role = "system", content = bounded, contextKind = kind, contextSourceId = sourceId, contextSystemSource = systemSource)
    }.distinctBy { it.first }.map { it.second }
}

class AndroidContextCoordinator(
    private val corePrepare: (AgentCoreContextPrepareInput) -> AgentCoreContextPrepareOutput? =
        AgentCoreContextPreparation::prepare,
) {
    suspend fun prepare(
        request: AndroidContextRequest,
    ): AndroidPreparedContext {
        val baseInput = AgentCoreContextPrepareInput(
            mode = request.mode,
            components = request.components,
            messages = request.messages,
            tools = request.tools,
            budget = request.budget,
            existingSummary = request.existingSummary,
        )
        val finalOutput = prepareOrThrow(baseInput)
        if (finalOutput.action != "ready") {
            throw AndroidContextPreparationException("Context maintenance requires its Application transaction: ${finalOutput.reason}")
        }
        if (finalOutput.schemaVersion != AGENT_CORE_CONTEXT_SCHEMA_VERSION) {
            throw AndroidContextPreparationException("Unexpected Core context schema ${finalOutput.schemaVersion}")
        }
        if (finalOutput.payloadDigest.isBlank()) {
            throw AndroidContextPreparationException("Core returned a payload without a digest")
        }
        return AndroidPreparedContext(
            route = request.route,
            modelInput = ModelInput(
                userPrefs = request.userPrefs,
                canonicalMessages = finalOutput.messages,
                tools = finalOutput.tools,
                contextPayloadDigest = finalOutput.payloadDigest,
            ),
            output = finalOutput,
            turnContextComponents = request.components.filter { it.kind != "system" },
        )
    }

    private fun prepareOrThrow(input: AgentCoreContextPrepareInput): AgentCoreContextPrepareOutput =
        corePrepare(input)
            ?: throw AndroidContextPreparationException("Nola Core context engine ABI 2 is unavailable")
}

fun AgentCoreContextPrepareOutput.toContextUsage(): ContextUsage {
    fun used(vararg kinds: String): Int = componentMetrics
        .filter { it.kind in kinds }
        .sumOf { it.usedTokens }

    val componentTokens = componentMetrics.sumOf { it.usedTokens }
    return ContextUsage(
        totalTokens = metrics.totalPromptTokens,
        maxTokens = metrics.promptTokenLimit,
        usagePercent = metrics.usagePercent.toFloat(),
        breakdown = ContextBreakdown(
            messages = (metrics.messageTokens - componentTokens).coerceAtLeast(0),
            sessionMemory = used("session_memory"),
            longTermMemory = used("memory", "personal_intelligence"),
            userPreferences = used("user_preference"),
            mcpTools = metrics.toolSchemaTokens + used("mcp"),
            uploadedSkills = used("skill"),
            uploadedDocuments = used("document"),
            dataSources = used("attachment", "web_retrieval", "platform_data"),
            scaffold = used("system", "prompt_template"),
        ),
        suggestions = emptyList(),
    )
}
