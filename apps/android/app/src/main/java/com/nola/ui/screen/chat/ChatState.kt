package com.nola.ui.screen.chat

import com.nola.agent.trace.AgentTraceProjection
import com.nola.core.AgentCoreSnapshot
import com.nola.core.AgentCoreTaskProjection
import com.nola.core.AndroidAgentPermissionAction
import com.nola.core.AndroidAgentPermissionRequest
import com.nola.data.remote.dto.ExecutionBackendDto
import com.nola.domain.model.AnswerSource
import com.nola.domain.model.ChatRole
import com.nola.domain.model.ContextBreakdown
import com.nola.domain.model.ContextUsage
import com.nola.domain.model.Conversation
import com.nola.domain.model.ConversationGenerationOverride
import com.nola.domain.model.ConversationMessage
import com.nola.domain.model.CustomDataSourceConfig
import com.nola.domain.model.HostAgentPermissionRequest
import com.nola.domain.model.HostAgentToolEvent
import com.nola.domain.model.HostComputerUseStatus
import com.nola.domain.model.HostNativeBrowserStatus
import com.nola.domain.model.McpServerConfig
import com.nola.domain.model.ModelInfo
import com.nola.domain.model.ModelParameters
import com.nola.domain.model.ProcessingState
import com.nola.domain.model.UnifiedDataSource
import com.nola.domain.model.UploadedContent
import com.nola.domain.projection.asLegacyLongOrNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonPrimitive

/** A rendered error may acknowledge only its original immutable snapshot. */
internal fun ChatUiState.dismissingDisplayedError(expected: ChatUiState): ChatUiState =
    if (this === expected) copy(
        error = null,
        processingState = if (processingState == ProcessingState.Error) {
            ProcessingState.Idle
        } else {
            processingState
        },

    ) else this

data class V2UserQuestionPrompt(
    val requestId: String,
    val conversationId: String,
    val question: String,
    val options: List<String> = emptyList(),
)

data class V2WorkspaceFileEntry(
    val path: String,
    val status: String = "",
    val isDir: Boolean = false,
    val sizeBytes: Long? = null,
)

data class V2WorkspaceReviewState(
    val loading: Boolean = false,
    val workspaceRoot: String = "",
    val isGitRepository: Boolean = false,
    val entries: List<V2WorkspaceFileEntry> = emptyList(),
    val stagedDiff: String = "",
    val unstagedDiff: String = "",
    val truncated: Boolean = false,
    val error: String? = null,
)

internal fun parseV2WorkspaceReview(raw: JsonObject): V2WorkspaceReviewState {
    val workspaceRoot = (raw["workspace_root"] as? kotlinx.serialization.json.JsonPrimitive)?.contentOrNull.orEmpty()
    val isGit = (raw["is_git_repository"] as? kotlinx.serialization.json.JsonPrimitive)?.contentOrNull?.toBooleanStrictOrNull() ?: false
    val truncated = (raw["truncated"] as? kotlinx.serialization.json.JsonPrimitive)?.contentOrNull?.toBooleanStrictOrNull() ?: false
    val error = (raw["error"] as? kotlinx.serialization.json.JsonPrimitive)?.takeIf { it.isString }?.contentOrNull?.takeIf { it.isNotBlank() }
    val review = raw["review"] as? JsonObject
    val gitEntries = ((review?.get("inventory") as? JsonObject)?.get("entries") as? kotlinx.serialization.json.JsonArray)
        ?.mapNotNull { elem ->
            val obj = elem as? JsonObject ?: return@mapNotNull null
            val path = (obj["path"] as? kotlinx.serialization.json.JsonPrimitive)?.contentOrNull?.takeIf { it.isNotBlank() }
                ?: return@mapNotNull null
            val idx = (obj["index_status"] as? kotlinx.serialization.json.JsonPrimitive)?.contentOrNull.orEmpty()
            val wt = (obj["worktree_status"] as? kotlinx.serialization.json.JsonPrimitive)?.contentOrNull.orEmpty()
            V2WorkspaceFileEntry(path = path, status = (idx + wt).trim())
        }
        ?: emptyList()
    val plainFiles = (raw["files"] as? kotlinx.serialization.json.JsonArray)
        ?.mapNotNull { elem ->
            val obj = elem as? JsonObject ?: return@mapNotNull null
            val path = (obj["path"] as? kotlinx.serialization.json.JsonPrimitive)?.contentOrNull?.takeIf { it.isNotBlank() }
                ?: return@mapNotNull null
            val isDir = (obj["is_dir"] as? kotlinx.serialization.json.JsonPrimitive)?.contentOrNull?.toBooleanStrictOrNull() ?: false
            val size = (obj["size"] as? kotlinx.serialization.json.JsonPrimitive)?.contentOrNull?.toLongOrNull()
            V2WorkspaceFileEntry(path = path, isDir = isDir, sizeBytes = size)
        }
        ?: emptyList()
    val stagedDiff = ((review?.get("staged") as? JsonObject)?.get("text") as? kotlinx.serialization.json.JsonPrimitive)
        ?.takeIf { it.isString }?.contentOrNull.orEmpty()
    val unstagedDiff = ((review?.get("unstaged") as? JsonObject)?.get("text") as? kotlinx.serialization.json.JsonPrimitive)
        ?.takeIf { it.isString }?.contentOrNull.orEmpty()
    return V2WorkspaceReviewState(
        loading = false,
        workspaceRoot = workspaceRoot,
        isGitRepository = isGit,
        entries = if (isGit) gitEntries else plainFiles,
        stagedDiff = stagedDiff,
        unstagedDiff = unstagedDiff,
        truncated = truncated,
        error = error,
    )
}

data class ChatUiState(
    val expertContextOwner: com.nola.domain.model.AgentRoomContextOwner? = null,
    val expertContextParentId: String? = null,
    val taskChildOwner: com.nola.domain.projection.ConversationProjectionV1.TaskChildOwner? = null,
    val rejectedQueuedUiAction: com.nola.data.remote.api.RemoteSubmissionReceipt? = null,
    val cancellingQueuedUiAction: Boolean = false,
    val messages: List<ConversationMessage> = emptyList(),
    val historyBeforeOrdinal: Long? = null,
    val hasMoreHistory: Boolean = false,
    val compactionSourceTargetId: String? = null,
    val compactionSourceRequest: Long = 0,
    val compactionSourceStatus: CompactionSourceStatus = CompactionSourceStatus.Idle,
    val conversations: List<Conversation> = emptyList(),
    val conversationId: String? = null,
    val unknownEffectRecovery: UnknownEffectRecoveryPresentation? = null,
    val resolvingUnknownEffects: Boolean = false,
    val processingState: ProcessingState = ProcessingState.Idle,
    val hostGoalInProgress: Boolean = false,
    val executionTeardownPending: Boolean = false,
    val currentResponse: String = "",
    val journalResponse: ConversationMessage? = null,
    val activeResponseId: String? = null,
    val revealResponseId: String? = null,
    val activeTurnId: String? = null,
    val activeResponseStartedAt: Long? = null,
    val thinking: String = "",
    val thinkingFinished: Boolean = false,
    val toolEvents: List<HostAgentToolEvent> = emptyList(),
    val permissionRequest: HostAgentPermissionRequest? = null,
    val pendingPermissionRequests: List<HostAgentPermissionRequest> = emptyList(),
    val contextUsage: Float = 0f,
    val contextTokens: Int = 0,
    val contextMaxTokens: Int = 32000,
    val agentMode: Boolean = false,
    val permissionMode: com.nola.core.AndroidAgentPermissionMode = com.nola.core.AndroidAgentPermissionMode.WorkspaceAuto,
    val permissionSaving: Boolean = false,
    val permissionSaveFailed: Boolean = false,
    val failedPermissionMode: com.nola.core.AndroidAgentPermissionMode? = null,
    val permissionConfigurationOwner: com.nola.data.local.PermissionConfigurationOwner? = null,
    val permissionCommitRevision: Long = 0,
    val permissionPolicyRunId: String? = null,
    val permissionPolicyRevision: Long = 0,
    val remotePermissionApplicationState: String? = null,
    val remotePermissionPolicy: com.nola.core.AgentActivePermissionPolicy? = null,
    val hybridDeviceToolsEnabled: Boolean = false,
    val hybridDeviceCapabilities: Set<String> = emptySet(),
    val pairedHostIdentity: String = "",
    val currentModel: ModelInfo? = null,
    val configurationRevision: Long = 0,
    val executionHostBinding: com.nola.domain.model.ExecutionHostBinding? = null,
    val availableModels: List<ModelInfo> = emptyList(),
    val executionBackends: List<ExecutionBackendDto> = emptyList(),
    val currentExecutionBackend: String = "nola",
    val responseStyleOverride: String? = null,
    val sessionMemory: String = "",
    val knowledgePoints: String = "",
    val conversationWiki: String = "",
    val longTermMemory: String = "",
    val userPreferences: String = "",
    val uploadedSkills: List<UploadedContent> = emptyList(),
    val hostUploadedSkills: List<UploadedContent> = emptyList(),
    val hostUploadedDocuments: List<UploadedContent> = emptyList(),
    val hostMcpServers: List<McpServerConfig> = emptyList(),
    val hostComputerUseStatus: HostComputerUseStatus? = null,
    val hostNativeBrowserStatus: HostNativeBrowserStatus? = null,
    val uploadedDocuments: List<UploadedContent> = emptyList(),
    val mcpServers: List<McpServerConfig> = emptyList(),
    val dataSources: List<UnifiedDataSource> = emptyList(),
    val customDataSources: List<CustomDataSourceConfig> = emptyList(),
    val selectedDataSourceIds: List<String> = emptyList(),
    val selectableSourceIds: Set<String> = emptySet(),
    val autoCompactTriggerPercent: Int = 80,
    val currentParameters: ModelParameters = ModelParameters(),
    val generationOverride: ConversationGenerationOverride = ConversationGenerationOverride(),
    val contextUsageDetail: com.nola.domain.model.ContextUsage? = null,
    val agentCoreSnapshot: AgentCoreSnapshot? = null,
    val agentPermissionRequest: AndroidAgentPermissionRequest? = null,
    val agentPermissionAction: AndroidAgentPermissionAction? = null,
    val answerSources: List<AnswerSource> = emptyList(),
    val hostTaskList: com.nola.data.remote.sse.SseEvent.TaskProjection? = null,
    val coreTaskProjection: AgentCoreTaskProjection = AgentCoreTaskProjection(),
    val coreSkillProjection: com.nola.core.AgentCoreSkillRuntimeProjection =
        com.nola.core.AgentCoreSkillRuntimeProjection(),
    val traceProjection: AgentTraceProjection = AgentTraceProjection(),
    val error: String? = null,
    val pendingCommandId: String? = null,
    val pendingExpertHostAdmission: com.nola.data.local.AndroidPendingExpertAdmission? = null,
    val expertHostConfirmationStatus: String? = null,
    val checkingExpertHostAdmission: Boolean = false,
    val pendingUserQuestion: V2UserQuestionPrompt? = null,
    val pendingUserQuestions: List<V2UserQuestionPrompt> = emptyList(),
    val submittingUserQuestionId: String? = null,
    val v2UiSurfaces: List<JsonObject> = emptyList(),
    val v2SessionId: String? = null,
    val v2CompactionSummary: String? = null,
    val v2WorkspaceReview: V2WorkspaceReviewState? = null,
    val hostWorkspaceRoot: String? = null,
    val hostWorkspaceIsScratch: Boolean = false,
    val hostWorkspaceListing: com.nola.data.remote.api.HostWorkspaceDirectoryListing? = null,
    val hostWorkspaceLoading: Boolean = false,
    val hostWorkspaceSwitching: Boolean = false,
    val hostWorkspaceError: String? = null,
    val hostDisplayName: String? = null,
    val hostOnline: Boolean = false,
    val hostLatencyMs: Int? = null,
    val hostTransportTag: String? = null,
    val hostModels: List<com.nola.data.remote.dto.HostModelProfileDto> = emptyList(),
    val hostDefaultModelName: String? = null,
    val activeHostModelOverride: String? = null,
    val hostModelSwitching: Boolean = false,
) {
    // Updated only at admission/observation/save boundaries, never by a render-time query.
    val permissionApplicationStatus: String get() {
        if (permissionSaving) return "saving"
        if (permissionSaveFailed) return "failed"
        when (val owner = permissionConfigurationOwner) {
            null -> return "checking"
            com.nola.data.local.PermissionConfigurationOwner.Inactive -> return "saved"
            is com.nola.data.local.PermissionConfigurationOwner.Remote -> {
                if (permissionPolicyRunId != null && permissionPolicyRunId != owner.identity.submissionId) return "checking"
                return when (remotePermissionApplicationState) {
                    "inactive" -> "saved"
                    "pending" -> "pending"
                    "active" -> "active"
                    else -> "checking"
                }
            }
            is com.nola.data.local.PermissionConfigurationOwner.Local -> if (owner.key.conversationId != conversationId ||
                owner.key.runId != agentCoreSnapshot?.turnId) return "pending"
        }
        val snapshot = agentCoreSnapshot
        val policy = snapshot?.permissions?.activePolicy
        return if (snapshot?.sessionId == conversationId && policy != null && policy.runId == snapshot.turnId &&
            policy.profile == permissionMode.wireValue && policy.configurationRevision >= permissionCommitRevision) "active" else "pending"
    }
    val responseStyle: String get() = responseStyleOverride ?: currentParameters.responseStyle
    val effectiveGenerationParameters: ModelParameters get() = generationOverride.applyingTo(currentParameters)
    val hostPermissionQueue: List<HostAgentPermissionRequest>
        get() = when {
            pendingPermissionRequests.isNotEmpty() -> pendingPermissionRequests
            permissionRequest != null -> listOf(permissionRequest)
            else -> emptyList()
        }
    /** True when the conversation is blocked on a host/local approval or a V2 user question. */
    val isWaitingForUser: Boolean
        get() = permissionRequest != null || agentPermissionRequest != null ||
            pendingUserQuestion != null || pendingPermissionRequests.isNotEmpty() ||
            pendingUserQuestions.isNotEmpty()
    val userQuestionQueue: List<V2UserQuestionPrompt>
        get() = when {
            pendingUserQuestions.isNotEmpty() -> pendingUserQuestions
            pendingUserQuestion != null -> listOf(pendingUserQuestion)
            else -> emptyList()
        }
}

enum class CompactionSourceStatus { Idle, Loading, Unavailable, Failed }

internal fun ChatUiState.consumeCompactionSourceTarget(request: Long): ChatUiState =
    if (compactionSourceRequest == request && compactionSourceTargetId != null) {
        copy(compactionSourceTargetId = null)
    } else {
        this
    }

private const val CONTEXT_USED_TOKENS_META_KEY = "nola.context.usedTokens"
internal const val AGENT_CORE_TURN_ID_META_KEY = "nola.agent.turnId"
private const val CONTEXT_LIMIT_TOKENS_META_KEY = "nola.context.limitTokens"
private const val CONTEXT_CACHE_READ_TOKENS_META_KEY = "nola.context.cacheReadTokens"
private const val CONTEXT_CACHE_WRITE_TOKENS_META_KEY = "nola.context.cacheWriteTokens"
private const val CONTEXT_CACHE_STATUS_META_KEY = "nola.context.cacheStatus"

internal data class RestoredConversationContextUsage(
    val usedTokens: Int,
    val limitTokens: Int,
    val cachedInputTokens: Int? = null,
    val cacheWriteInputTokens: Int? = null,
    val promptCacheStatus: String? = null,
) {
    val fraction: Float
        get() = (usedTokens.toFloat() / limitTokens.coerceAtLeast(1).toFloat())
            .coerceIn(0f, 1f)
}

internal fun contextUsageMessageMeta(state: ChatUiState): Map<String, String> {
    if (state.contextTokens <= 0 || state.contextMaxTokens <= 0) return emptyMap()
    return mutableMapOf(
        CONTEXT_USED_TOKENS_META_KEY to state.contextTokens.toString(),
        CONTEXT_LIMIT_TOKENS_META_KEY to state.contextMaxTokens.toString(),
    ).apply {
        state.contextUsageDetail?.cachedInputTokens?.let {
            put(CONTEXT_CACHE_READ_TOKENS_META_KEY, it.toString())
        }
        state.contextUsageDetail?.cacheWriteInputTokens?.let {
            put(CONTEXT_CACHE_WRITE_TOKENS_META_KEY, it.toString())
        }
        state.contextUsageDetail?.promptCacheStatus?.let {
            put(CONTEXT_CACHE_STATUS_META_KEY, it)
        }
    }
}

internal fun restoredConversationContextUsage(
    messages: List<ConversationMessage>,
    fallbackLimitTokens: Int,
): RestoredConversationContextUsage {
    val meta = messages
        .asReversed()
        .firstOrNull { message ->
            message.role == ChatRole.assistant &&
                message.meta?.containsKey(CONTEXT_USED_TOKENS_META_KEY) == true
        }
        ?.meta
    val usedTokens = meta?.get(CONTEXT_USED_TOKENS_META_KEY)?.toIntOrNull()?.coerceAtLeast(0) ?: 0
    val limitTokens = meta
        ?.get(CONTEXT_LIMIT_TOKENS_META_KEY)
        ?.toIntOrNull()
        ?.takeIf { it > 0 }
        ?: fallbackLimitTokens.coerceAtLeast(1)
    return RestoredConversationContextUsage(
        usedTokens = usedTokens,
        limitTokens = limitTokens,
        cachedInputTokens = meta?.get(CONTEXT_CACHE_READ_TOKENS_META_KEY)?.toIntOrNull(),
        cacheWriteInputTokens = meta?.get(CONTEXT_CACHE_WRITE_TOKENS_META_KEY)?.toIntOrNull(),
        promptCacheStatus = meta?.get(CONTEXT_CACHE_STATUS_META_KEY),
    )
}

internal fun ChatUiState.beginAssistantTurn(
    responseId: String,
    startedAt: Long,
): ChatUiState = copy(
    permissionCommitRevision = 0,
    permissionConfigurationOwner = null,
    permissionPolicyRunId = null,
    permissionPolicyRevision = 0,
    remotePermissionPolicy = null,
    remotePermissionApplicationState = null,
    processingState = ProcessingState.BuildingContext,
    journalResponse = null,
    currentResponse = "",
    activeResponseId = responseId,
    revealResponseId = null,
    activeTurnId = responseId.removeSuffix(":assistant"),
    activeResponseStartedAt = startedAt,
    thinking = "",
    thinkingFinished = false,
    toolEvents = emptyList(),
    permissionRequest = null,
    pendingPermissionRequests = emptyList(),
    pendingUserQuestion = null,
    pendingUserQuestions = emptyList(),
    submittingUserQuestionId = null,
    v2CompactionSummary = null,
    answerSources = emptyList(),
    coreTaskProjection = AgentCoreTaskProjection(),
    coreSkillProjection = com.nola.core.AgentCoreSkillRuntimeProjection(),
    traceProjection = AgentTraceProjection(),
    error = null,
    pendingCommandId = null,
    pendingExpertHostAdmission = null,
    expertHostConfirmationStatus = null,
    checkingExpertHostAdmission = false,
)

/** Goal rounds can be admitted by Core before the visible chat has an assistant placeholder. */
internal fun ChatUiState.bindRecoveredAssistant(descriptor: com.nola.core.AndroidCanonicalTurnDescriptor): ChatUiState {
    require(conversationId == descriptor.conversationId)
    val response = descriptor.assistantMessageId
    val restored = if (activeResponseId == response) this else {
        val committed = messages.singleOrNull {
            it.id == response && it.conversationId == conversationId && it.role == ChatRole.assistant
        }
        beginAssistantTurn(response, committed?.createdAt ?: descriptor.createdAtMs)
            .copy(journalResponse = committed, currentResponse = committed?.text.orEmpty())
    }
    return restored.copy(activeTurnId = descriptor.submissionId, processingState = ProcessingState.Streaming)
}

internal fun ChatUiState.activeAssistantMessage(): ConversationMessage? {
    val responseId = activeResponseId ?: return null
    journalResponse?.takeIf { it.id == responseId && it.conversationId == conversationId }?.let { return it }
    val hasVisibleActivity = processingState.isGenerating ||
        currentResponse.isNotEmpty() || thinking.isNotEmpty() || toolEvents.isNotEmpty()
    if (!hasVisibleActivity) return null
    return ConversationMessage(
        id = responseId,
        conversationId = conversationId.orEmpty(),
        role = ChatRole.assistant,
        text = currentResponse,
        createdAt = activeResponseStartedAt ?: System.currentTimeMillis(),
    )
}

internal fun ChatUiState.timelineMessages(): List<ConversationMessage> {
    val active = activeAssistantMessage() ?: return messages
    val existingIndex = messages.indexOfFirst { it.id == active.id }
    if (existingIndex < 0) return messages + active
    return messages.toMutableList().also { it[existingIndex] = active }
}

internal fun ChatUiState.completeAssistantTurn(message: ConversationMessage): ChatUiState {
    val existingIndex = messages.indexOfFirst { it.id == message.id }
    val completedMessages = if (existingIndex < 0) {
        messages + message
    } else {
        messages.toMutableList().also { it[existingIndex] = message }
    }
    return copy(
        messages = completedMessages,
        processingState = ProcessingState.Idle,
        journalResponse = null,
        currentResponse = "",
        activeResponseId = null,
        revealResponseId = message.id,
        activeTurnId = null,
        activeResponseStartedAt = null,
        thinking = "",
        thinkingFinished = false,
        toolEvents = emptyList(),
        permissionRequest = null,
        pendingPermissionRequests = emptyList(),
    )
}

internal fun ChatUiState.applyTraceProjection(
    projection: AgentTraceProjection,
): ChatUiState {
    // Request-scoped diagnostics and the cumulative physical ledger are read
    // from canonical usage. A trace carries no authority to replace either.
    return copy(
        traceProjection = projection,
        processingState = when {
            projection.isTerminal -> processingState
            else -> ProcessingState.Streaming
        },
    )
}

internal fun ChatUiState.applyCanonicalContextUsage(
    usage: com.nola.domain.projection.ConversationProjectionV1.ContextUsage,
): ChatUiState {
    val used = usage.usedTokens.coerceIn(0, Int.MAX_VALUE.toLong()).toInt()
    val limit = usage.windowTokens.coerceIn(0, Int.MAX_VALUE.toLong()).toInt()
    val fraction = (used.toFloat() / limit.coerceAtLeast(1)).coerceIn(0f, 1f)
    val diagnostic = usage.promptCacheDiagnostic.takeIf { usage.promptCacheMeasurement != null }
    fun kotlinx.serialization.json.JsonObject?.text(key: String): String? =
        (this?.get(key) as? kotlinx.serialization.json.JsonPrimitive)?.content?.takeUnless { it == "null" }
    val totals = usage.conversationCacheUsage
    return copy(contextTokens = used, contextMaxTokens = limit, contextUsage = fraction,
        contextUsageDetail = (contextUsageDetail ?: com.nola.domain.model.ContextUsage(
            totalTokens = used, maxTokens = limit, usagePercent = fraction * 100f,
            breakdown = com.nola.domain.model.ContextBreakdown(),
        )).copy(totalTokens = used, maxTokens = limit, usagePercent = fraction * 100f,
            contextIsEstimated = usage.estimated, measuredRequestId = usage.measurement.text("request_id"),
            cacheDiagnosticRequestId = usage.promptCacheMeasurement.text("request_id"),
            cacheDiagnosticAttemptId = usage.promptCacheMeasurement.text("attempt_id"),
            promptCacheStatus = diagnostic.text("status"), cachedInputTokens = diagnostic.text("cacheReadInputTokens")?.toIntOrNull(),
            cacheWriteInputTokens = diagnostic.text("cacheWriteInputTokens")?.toIntOrNull(),
            cacheHitRateBps = if (totals != null) totals.text("hit_rate_bps")?.toIntOrNull() else contextUsageDetail?.cacheHitRateBps,
            cacheReportedRequests = if (totals != null) totals.text("reported_requests")?.toLongOrNull() else contextUsageDetail?.cacheReportedRequests,
            cacheUnreportedRequests = if (totals != null) totals.text("unreported_requests")?.toLongOrNull() else contextUsageDetail?.cacheUnreportedRequests))
}

/** Absence of a Run does not erase a committed rejection of its submission. */
internal fun ChatUiState.withRemoteOwnerAbsent(preserveSubmissionOutcome: Boolean): ChatUiState = copy(
    processingState = ProcessingState.Idle, hostGoalInProgress = false,
    permissionRequest = null, pendingPermissionRequests = emptyList(),
    activeResponseId = null, activeResponseStartedAt = null,
    error = if (preserveSubmissionOutcome) error else null,
    permissionConfigurationOwner = com.nola.data.local.PermissionConfigurationOwner.Inactive,
)
