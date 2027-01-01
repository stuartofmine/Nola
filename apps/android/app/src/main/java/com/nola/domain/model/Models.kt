package com.nola.domain.model

import com.nola.core.AgentPermissionInstruction
import com.nola.core.NolaJson
import com.nola.domain.projection.ConversationProjectionV1
import com.nola.util.hostToolContainsSensitiveData
import com.nola.util.redactHostToolText
import java.time.Instant
import java.util.UUID
import kotlinx.serialization.*
import kotlinx.serialization.descriptors.PrimitiveKind
import kotlinx.serialization.descriptors.PrimitiveSerialDescriptor
import kotlinx.serialization.encoding.Decoder
import kotlinx.serialization.encoding.Encoder
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonNames
import kotlinx.serialization.json.JsonObject

const val HOST_TOOL_EVENTS_META_KEY = "hostToolEvents"
const val AGENT_THINKING_META_KEY = "agentThinkingText"
const val AGENT_TRACE_PHASE_META_KEY = "agentTracePhase"
const val ANSWER_SOURCES_META_KEY = "agentAnswerSources"

private val hostToolEventsJson = NolaJson.Default

enum class ChatRole { user, assistant, system }

@Serializable
data class CompactedMemoryEntry(
    val id: String = UUID.randomUUID().toString(),
    @Serializable(with = CanonicalTimestampSerializer::class) val createdAt: Long = System.currentTimeMillis(),
    val summary: String, val rawExcerpt: String, @SerialName("archivedMessageIDs") val archivedMessageIds: List<String>,
)

@Serializable
data class ExecutionHostBinding(val baseURL: String, val tlsCertificateSHA256: String? = null)

@Serializable
data class Conversation(
    val id: String = UUID.randomUUID().toString(), val title: String? = null,
    val createdAt: Long = System.currentTimeMillis(), val lastActiveAt: Long = System.currentTimeMillis(),
    val language: String? = null, val sessionMemory: String = "", val knowledgePoints: String = "", val wiki: String = "",
    val lastCompactedAt: Long? = null, val selectedPromptTemplateId: String? = null,
    val dataSourceIds: List<String> = emptyList(), val modelSelectionID: String? = null,
    val agentRoomOwner: AgentRoomContextOwner? = null, val configurationRevision: Long = 0,
    val executionHostBinding: ExecutionHostBinding? = null, @Transient val selectedModelInfo: ModelInfo? = null,
    val generationOverrides: Map<String, ConversationGenerationOverride> = emptyMap(),
    val promptResponseStyle: String? = null, val permissionMode: String? = null,
    val executionBackend: String = "nola", val workspaceRoot: String? = null, val lastUserMessageAt: Long? = null,
    val externalExecutionSessions: Map<String, String> = emptyMap(), val persistenceEnabled: Boolean = true,
    val compactedMemoryEntries: List<CompactedMemoryEntry> = emptyList(), @Transient val shelf: ConversationShelf = ConversationShelf(),
    val botId: String? = null, val botName: String? = null, val botAvatarColor: String? = null, val botAvatarImage: String? = null,
    val botModelOverride: String? = null, val botReasoningEffort: String? = null, val botEnabled: Boolean? = null,
)

@Serializable
data class AgentRoomContextOwner(
    @SerialName("room_id") val roomId: String, @SerialName("participant_id") val participantId: String, @SerialName("agent_id") val agentId: String,
)

@Serializable
data class ConversationMessage(
    val id: String = UUID.randomUUID().toString(), val conversationId: String, val role: ChatRole, val text: String,
    val createdAt: Long = System.currentTimeMillis(), val meta: Map<String, String>? = null, val replyAttribution: ReplyAttribution? = null,
    @Transient val historicalParts: List<ConversationProjectionV1.Part.Historical> = emptyList(),
    @Transient val canonicalParts: List<ConversationProjectionV1.Part> = emptyList(),
    @Transient val replyProgress: ReplyProgress? = null,
    @Transient val replyOwnerId: String? = null,
) {
    // Visual identity only. All actions and reads still use the Host's id.
    val presentationId: String get() = replyOwnerId ?: id
}

@Serializable
enum class ModelWireProtocol(val wireValue: String) {
    @SerialName("chat_completions") ChatCompletions("chat_completions"),
    @SerialName("responses") Responses("responses"),
    @SerialName("anthropic") Anthropic("anthropic"),
    @SerialName("gemini") Gemini("gemini");

    companion object {
        fun fromWireValue(value: String): ModelWireProtocol? = when (value.trim().lowercase()) {
            "chat_completions", "openai_chat", "openai" -> ChatCompletions
            "responses", "openai_responses" -> Responses
            "anthropic", "anthropic_messages", "claude" -> Anthropic
            "gemini", "google_gemini", "google" -> Gemini
            else -> entries.firstOrNull { it.wireValue.equals(value.trim(), ignoreCase = true) }
        }
    }
}

@Serializable
enum class ChatOutputTokenField {
    @SerialName("auto") Auto, @SerialName("max_tokens") MaxTokens, @SerialName("max_completion_tokens") MaxCompletionTokens;

    // Only Rust knows which limit a gateway has accepted in automatic mode.
    val explicitKey: String? get() = when (this) {
        Auto -> null
        MaxTokens -> "max_tokens"
        MaxCompletionTokens -> "max_completion_tokens"
    }
}

@OptIn(ExperimentalSerializationApi::class)
@Serializable
data class ModelExecutionCapabilities(
    val toolCalls: Boolean = true, val imageInput: Boolean = true,
    @JsonNames("image_generation") val imageGeneration: Boolean = false,
    @JsonNames("video_generation") val videoGeneration: Boolean = false,
    val reasoning: Boolean = false, val samplingParameters: Boolean = false,
    val samplingRequiresNoReasoning: Boolean = false, val chatOutputTokenField: ChatOutputTokenField = ChatOutputTokenField.Auto,
    @EncodeDefault(EncodeDefault.Mode.NEVER)
    @JsonNames("native_pdf_input") val nativePdfInput: Boolean? = null,
)

@Serializable
data class ModelInfo(
    val id: String, val name: String, val source: ModelSource = ModelSource.Cloud,
    val profileId: String? = null, val profileRevision: Long? = null,
    val executionCapabilities: ModelExecutionCapabilities = ModelExecutionCapabilities(toolCalls = true),
    val executionCapabilitiesDeclared: Boolean = true,
    @Transient val endpointHost: String? = null,
    @Transient val endpointProtocol: ModelWireProtocol? = null,
    @Transient val managedConnection: Boolean = false,
    /** Only the page with the switches lists a model that is turned off. */
    @Transient val enabled: Boolean = true,
    /** It only makes pictures or videos, so nobody can chat with it. */
    @Transient val onlyMedia: Boolean = false,
) {
    enum class ModelSource { Local, Cloud, WebHost }
    val selectionId: String get() = profileId ?: id
    val isChatGptPlan: Boolean get() = source == ModelSource.Cloud && selectionId.startsWith("chatgpt-plan:")
    val parameterProfileId: String get() = profileId ?: id
}

@Serializable
data class ModelParameters(
    val temperature: Float = 0.7f, val topP: Float = 0.9f, val topK: Int? = null,
    @SerialName("maxOutputTokens") val maxCompletionTokens: Int = 16_384,
    @SerialName("maxContextLength") val maxContextTokens: Int = 262_144,
    @SerialName("compactThresholdTokens") val compactThresholdTokens: Int? = null,
    val presencePenalty: Double = 0.0, val frequencyPenalty: Double = 0.0, val repetitionPenalty: Double? = null,
    val seed: Long? = null, val stopSequences: String = "", val responseStyle: String = "casual",
    @SerialName("showThinking") val enableThinking: Boolean = true,
    val enableRetrieval: Boolean = false, val streamOutput: Boolean = true,
    val customSystemPrompt: String = "", val reasoningTier: String? = null, val reasoningPreference: String? = null,
)

@Serializable
data class ChatMemoryProfile(
    @Transient val canonicalMemorySnapshot: JsonArray? = null,
    val longTermMemory: List<String> = emptyList(), val memoryRecords: List<StructuredMemoryRecord> = emptyList(),
    val userPreferences: List<String> = emptyList(), val mcpServers: List<McpServerConfig> = emptyList(),
    val uploadedSkills: List<UploadedContent> = emptyList(), val uploadedDocuments: List<UploadedContent> = emptyList(),
    val customDataSources: List<CustomDataSourceConfig> = emptyList(), val dataSourceUsageRecords: List<DataSourceUsageRecord> = emptyList(),
)

@Serializable
data class StructuredMemoryRecord(
    val id: String, val owner: JsonObject, val namespace: String = "personal", val scope: String = "global",
    val kind: String = "reference", val content: String, val confidence: Double = 0.6, val sensitivity: String? = null,
    val provenanceKind: String = "imported", val sourceReference: String? = null, val observedAt: Long? = null,
    val createdAt: Long = System.currentTimeMillis(), val updatedAt: Long = createdAt, val retention: String = "permanent",
    val expiresAt: Long? = null, val supersedes: List<String> = emptyList(), val tags: List<String> = emptyList(),
    val contentHash: String? = null, val previousVersionId: String? = null,
    /** Where the profile page shows it, as decided by Core: `long_term`, `user_preferences` or nowhere. */
    val profileSection: String? = null,
)

@Serializable
data class McpServerConfig(
    @Transient val canonicalRevision: Long? = null, @Transient val canonicalConfiguration: JsonObject? = null,
    val name: String, val url: String, val enabled: Boolean = true, val serverId: String = name,
    val availability: String? = null, val protocolVersion: String? = null,
    val tools: List<String> = emptyList(), val resources: List<String> = emptyList(),
    val resourceTemplates: List<String> = emptyList(), val prompts: List<String> = emptyList(),
    val resourceId: String? = null, val accessOwnerId: String? = null, val accessRevision: Long = 1,
    val accessGrants: List<ResourceAccessGrantRecord> = emptyList(),
    // What the last contact showed. Core keeps it apart from the settings.
    @Transient val error: String? = null, @Transient val signedIn: Boolean = false, @Transient val checkedAtMs: Long = 0,
)

@Serializable
data class ResourceAccessGrantRecord(
    val grantId: String, val principalKind: String, val principalId: String, val permissions: List<String>,
    val hostId: String? = null, val resourceRevision: Long? = null, val contentDigest: String? = null, val expiresAtEpochMs: Long? = null,
)

@Serializable
data class UploadedContent(
    @Transient val canonicalRevision: Long? = null, @Transient val canonicalSkillRecord: JsonObject? = null,
    val name: String, val content: String, val kind: String = "text", val enabled: Boolean = true,
    val description: String = "", val version: String? = null,
    val requiredTools: List<String> = emptyList(), val validationSteps: List<String> = emptyList(),
    val resourceId: String? = null, val accessOwnerId: String? = null, val accessRevision: Long = 1,
    val accessGrants: List<ResourceAccessGrantRecord> = emptyList(),
)

data class HostComputerUseHost(val hostId: String, val capabilities: List<String> = emptyList(), val lastSeenAgeSec: Double? = null)
data class HostComputerUseStatus(val featureEnabled: Boolean = false, val tokenConfigured: Boolean = false, val connected: Boolean = false, val hosts: List<HostComputerUseHost> = emptyList(), val tools: List<String> = emptyList())
data class HostNativeBrowserHost(val hostId: String, val capabilities: List<String> = emptyList(), val lastSeenAgeSec: Double? = null)
data class HostNativeBrowserStatus(val tokenConfigured: Boolean = false, val connected: Boolean = false, val structuredSearch: Boolean = false, val hosts: List<HostNativeBrowserHost> = emptyList(), val pendingCommands: Int = 0, val inFlightCommands: Int = 0)

@Serializable
data class ContextUsage(
    val totalTokens: Int, val maxTokens: Int, val usagePercent: Float, val breakdown: ContextBreakdown,
    val suggestions: List<ContextSuggestion> = emptyList(), val cachedInputTokens: Int? = null,
    val cacheWriteInputTokens: Int? = null, val promptCacheStatus: String? = null, val contextIsEstimated: Boolean = false,
    val measuredRequestId: String? = null, val cacheDiagnosticRequestId: String? = null, val cacheDiagnosticAttemptId: String? = null,
    val cacheHitRateBps: Int? = null, val cacheReportedRequests: Long? = null, val cacheUnreportedRequests: Long? = null,
)

@Serializable
data class ContextBreakdown(
    val messages: Int = 0, val sessionMemory: Int = 0, val longTermMemory: Int = 0, val userPreferences: Int = 0,
    val mcpTools: Int = 0, val uploadedSkills: Int = 0, val uploadedDocuments: Int = 0, val dataSources: Int = 0, val scaffold: Int = 0,
)

@Serializable
data class ContextSuggestion(val title: String, val detail: String, val severity: String = "info", val estimatedSavingsTokens: Int = 0)
data class MemorySearchHit(val source: String, val preview: String, val score: Float, val timestamp: Long? = null)

data class HostAgentToolEvent(
    val id: String, val toolName: String, val args: Map<String, Any> = emptyMap(), val argsPreview: String = "",
    val status: String = "running", val resultSummary: String? = null, val detailPreview: String? = null,
    val fullOutputRef: String? = null, val recovery: String? = null, val nextAction: String? = null,
    val screenshotUrl: String? = null, val finalUrl: String? = null, val pageTitle: String? = null,
    val downloadUrl: String? = null, val downloadFilename: String? = null, val screenshotWarning: String? = null,
    val sensitive: Boolean = false, val error: Boolean = false,
)

@Serializable
data class AnswerSource(
    val id: String, val sourceId: String, val title: String, val uri: String,
    val mimeType: String? = null, val page: Long? = null, val lineStart: Long? = null, val lineEnd: Long? = null,
    val section: String? = null, val memoryScope: String? = null, val memoryNamespace: String? = null,
    val memorySource: String? = null, val memoryObservedAt: String? = null, val memoryUsageCount: Long = 0,
    val memorySupersedesCount: Int = 0, val memoryRequiresVerification: Boolean = false, val memoryTruncated: Boolean = false,
)

fun encodeAnswerSourcesForMeta(sources: List<AnswerSource>): Map<String, String> =
    if (sources.isEmpty()) emptyMap() else mapOf(ANSWER_SOURCES_META_KEY to hostToolEventsJson.encodeToString(sources))

fun decodeAnswerSourcesFromMeta(meta: Map<String, String>?): List<AnswerSource> =
    meta?.get(ANSWER_SOURCES_META_KEY)?.takeIf(String::isNotBlank)
        ?.let { runCatching { hostToolEventsJson.decodeFromString<List<AnswerSource>>(it) }.getOrDefault(emptyList()) }.orEmpty()

@Serializable
private data class HostAgentToolEventSnapshot(
    val id: String, val toolName: String, val argsPreview: String = "", val status: String,
    val resultSummary: String? = null, val detailPreview: String? = null, val fullOutputRef: String? = null,
    val recovery: String? = null, val nextAction: String? = null, val screenshotUrl: String? = null,
    val finalUrl: String? = null, val pageTitle: String? = null, val downloadUrl: String? = null,
    val downloadFilename: String? = null, val screenshotWarning: String? = null,
    val sensitive: Boolean = false, val error: Boolean = false,
)

fun encodeHostToolEventsForMeta(events: List<HostAgentToolEvent>): Map<String, String>? {
    if (events.isEmpty()) return null
    val snapshots = events.map { e ->
        val sensitive = e.sensitive || hostToolContainsSensitiveData(
            e.args.toString(), e.argsPreview, e.resultSummary, e.detailPreview, e.fullOutputRef, e.nextAction,
            e.screenshotUrl, e.finalUrl, e.pageTitle, e.downloadUrl, e.downloadFilename, e.screenshotWarning,
        )
        fun String?.redact() = this?.let(::redactHostToolText).takeUnless { sensitive }
        HostAgentToolEventSnapshot(
            e.id, e.toolName, if (sensitive) "" else redactHostToolText(e.argsPreview.ifBlank { e.args.toString() }),
            e.status, e.resultSummary.redact(), e.detailPreview.redact(), e.fullOutputRef.redact(), e.recovery,
            e.nextAction.redact(), e.screenshotUrl.takeUnless { sensitive }, e.finalUrl.takeUnless { sensitive },
            e.pageTitle.redact(), e.downloadUrl.takeUnless { sensitive }, e.downloadFilename.redact(),
            e.screenshotWarning?.let(::redactHostToolText), sensitive, e.error,
        )
    }
    return mapOf(HOST_TOOL_EVENTS_META_KEY to hostToolEventsJson.encodeToString(snapshots))
}

fun decodeHostToolEventsFromMeta(meta: Map<String, String>?): List<HostAgentToolEvent> {
    val raw = meta?.get(HOST_TOOL_EVENTS_META_KEY)?.takeIf { it.isNotBlank() } ?: return emptyList()
    return runCatching {
        hostToolEventsJson.decodeFromString<List<HostAgentToolEventSnapshot>>(raw).map { s ->
            HostAgentToolEvent(
                s.id, s.toolName, argsPreview = s.argsPreview, status = s.status, resultSummary = s.resultSummary,
                detailPreview = s.detailPreview, fullOutputRef = s.fullOutputRef, recovery = s.recovery,
                nextAction = s.nextAction, screenshotUrl = s.screenshotUrl, finalUrl = s.finalUrl, pageTitle = s.pageTitle,
                downloadUrl = s.downloadUrl, downloadFilename = s.downloadFilename, screenshotWarning = s.screenshotWarning,
                sensitive = s.sensitive, error = s.error,
            )
        }
    }.getOrDefault(emptyList())
}

fun encodeAgentTraceProjectionForMeta(thinking: String, phase: String?): Map<String, String> = buildMap {
    thinking.trim().takeIf(String::isNotEmpty)?.let { put(AGENT_THINKING_META_KEY, it) }
    phase?.trim()?.takeIf(String::isNotEmpty)?.let { put(AGENT_TRACE_PHASE_META_KEY, it) }
}

fun decodeAgentThinkingFromMeta(meta: Map<String, String>?): String = meta?.get(AGENT_THINKING_META_KEY).orEmpty()

data class HostAgentPermissionRequest(
    val allowConversation: Boolean, val id: String, val toolName: String, val args: Map<String, Any> = emptyMap(),
    val match: String = "", val reason: String = "", val message: String = "", val nonce: String? = null,
    val hostId: String? = null, val clientId: String? = null, val sessionId: String? = null, val taskId: String? = null,
    val expiresAt: Long? = null, val protocolVersion: Int? = null, val deviceBridge: Boolean = false,
    val permissionInstructions: List<AgentPermissionInstruction> = emptyList(), val safeReviewText: String? = null,
    val supportsIntervention: Boolean = false, val suggestedPrefix: String? = null,
    val riskLevel: String? = null,
    /** A short line, or a list written for people. [safeReviewText] has everything. */
    val targetPreview: String? = null,
)

object CanonicalTimestampSerializer : KSerializer<Long> {
    override val descriptor = PrimitiveSerialDescriptor("CanonicalTimestamp", PrimitiveKind.STRING)
    override fun serialize(encoder: Encoder, value: Long) = encoder.encodeString(Instant.ofEpochMilli(value).toString())
    override fun deserialize(decoder: Decoder): Long = Instant.parse(decoder.decodeString()).toEpochMilli()
}
