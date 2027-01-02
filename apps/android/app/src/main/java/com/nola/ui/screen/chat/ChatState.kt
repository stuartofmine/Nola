package com.nola.ui.screen.chat

import androidx.compose.runtime.Immutable
import com.nola.agent.trace.AgentTraceProjection
import com.nola.core.AgentCoreTaskProjection
import com.nola.core.AndroidAgentPermissionAction
import com.nola.core.AndroidAgentPermissionRequest
import com.nola.core.arr
import com.nola.core.bool
import com.nola.core.exactStr
import com.nola.core.int
import com.nola.core.long
import com.nola.core.nonBlankExactStr
import com.nola.core.nonBlankStr
import com.nola.core.obj
import com.nola.core.str
import com.nola.data.remote.dto.ExecutionBackendDto
import com.nola.domain.model.AnswerSource
import com.nola.domain.model.ChatRole
import com.nola.domain.model.ContextBreakdown
import com.nola.domain.model.ContextUsage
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
import com.nola.domain.model.ReplyProgress
import com.nola.domain.model.UnifiedDataSource
import com.nola.domain.model.UploadedContent
import kotlinx.serialization.json.JsonObject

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

@Immutable
data class StreamingTurnState(
    val currentResponse: String = "",
    val thinking: String = "",
    val thinkingFinished: Boolean = false,
    val replyProgress: ReplyProgress? = null,
    val activeToolEvents: List<HostAgentToolEvent> = emptyList(),
    val isStreaming: Boolean = false,
    val conversationId: String? = null,
    val assistantMessageId: String? = null,
)

@Immutable
data class V2UserQuestionPrompt(
    val requestId: String,
    val conversationId: String,
    val question: String,
    val options: List<String> = emptyList(),
)

@Immutable
data class V2WorkspaceReviewState(
    val loading: Boolean = false,
    val workspaceRoot: String = "",
    val changes: com.nola.core.ChangeList? = null,
    /** The patches of a computer whose version does not list the files. */
    val patches: String = "",
    /** The files of a folder without Git. */
    val files: List<File> = emptyList(),
    val truncated: Boolean = false,
    val error: String? = null,
) {
    @Immutable
    data class File(val path: String, val isFolder: Boolean, val size: Long?)
}

internal fun parseV2WorkspaceReview(raw: JsonObject): V2WorkspaceReviewState {
    val review = raw.obj("review")
    val changes = com.nola.core.ChangeList.decode(raw.obj("changes"))
    return V2WorkspaceReviewState(
        workspaceRoot = raw.str("workspace_root").orEmpty(),
        changes = changes,
        patches = if (changes != null) "" else listOfNotNull(review?.obj("staged")?.exactStr("text"), review?.obj("unstaged")?.exactStr("text"))
            .filter(String::isNotBlank).joinToString("\n"),
        files = raw.arr("files")?.mapNotNull { elem ->
            val file = elem as? JsonObject ?: return@mapNotNull null
            V2WorkspaceReviewState.File(file.nonBlankStr("path") ?: return@mapNotNull null, file.bool("is_dir") ?: false, file.long("size"))
        }.orEmpty(),
        truncated = raw.bool("truncated") ?: false,
        error = raw.nonBlankExactStr("error"),
    )
}

enum class RestrictedSourceAction { Revoke, RestoreDefault }

@Immutable
data class ChatUiState(
    val expertContextOwner: com.nola.domain.model.AgentRoomContextOwner? = null,
    val expertContextParentId: String? = null,
    val taskChildOwner: com.nola.domain.projection.ConversationProjectionV1.TaskChildOwner? = null,
    val queuedMessages: List<com.nola.data.local.QueuedMessageItem> = emptyList(),
    @androidx.annotation.StringRes val queueErrorRes: Int? = null,
    val rejectedQueuedUiAction: com.nola.data.remote.api.RemoteSubmissionReceipt? = null,
    val cancellingQueuedUiAction: Boolean = false,
    val messages: List<ConversationMessage> = emptyList(),
    val historyBeforeOrdinal: Long? = null,
    val historyEventSequence: Long? = null,
    val hasMoreHistory: Boolean = false,
    val compactionSourceTargetId: String? = null,
    val compactionSourceRequest: Long = 0,
    val compactionSourceStatus: CompactionSourceStatus = CompactionSourceStatus.Idle,
    val conversationId: String? = null,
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
    val replyProgress: ReplyProgress? = null,
    val toolEvents: List<HostAgentToolEvent> = emptyList(),
    val hostPermissionQueue: List<HostAgentPermissionRequest> = emptyList(),
    val contextUsage: Float = 0f,
    val contextTokens: Int = 0,
    val contextMaxTokens: Int = 32000,
    val planMode: Boolean = false,
    val permissionMode: com.nola.core.AndroidAgentPermissionMode = com.nola.core.AndroidAgentPermissionMode.WorkspaceAuto,
    val permissionSaving: Boolean = false,
    val permissionSaveFailed: Boolean = false,
    val failedPermissionMode: com.nola.core.AndroidAgentPermissionMode? = null,
    val permissionConfigurationOwner: com.nola.data.local.PermissionConfigurationOwner? = null,
    val permissionPolicyRunId: String? = null,
    val permissionPolicyRevision: Long = 0,
    val remotePermissionApplicationState: String? = null,
    val remotePermissionPolicy: com.nola.core.AgentActivePermissionPolicy? = null,
    val hybridDeviceToolsEnabled: Boolean = false,
    val hybridDeviceCapabilities: Set<String> = emptySet(),
    val pairedHostIdentity: String = "",
    val currentModel: ModelInfo? = null,
    val availableReasoningEfforts: List<String> = emptyList(),
    val configurationRevision: Long = 0,
    val executionHostBinding: com.nola.domain.model.ExecutionHostBinding? = null,
    val availableModels: List<ModelInfo> = emptyList(),
    /** The chat named this model, and it was turned off or removed since. */
    val stoppedModelName: String? = null,
    val modelCatalogLoaded: Boolean = false,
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
    val restrictedSourceActions: Map<String, RestrictedSourceAction> = emptyMap(),
    val autoCompactTriggerPercent: Int = com.nola.data.local.CorePresentationPolicy.autoCompactDefault,
    val currentParameters: ModelParameters = ModelParameters(),
    val generationOverride: ConversationGenerationOverride = ConversationGenerationOverride(),
    val contextUsageDetail: com.nola.domain.model.ContextUsage? = null,
    val agentPermissionRequest: AndroidAgentPermissionRequest? = null,
    val agentPermissionAction: AndroidAgentPermissionAction? = null,
    val answerSources: List<AnswerSource> = emptyList(),
    val hostTaskList: com.nola.data.remote.sse.SseEvent.TaskProjection? = null,
    val coreTaskProjection: AgentCoreTaskProjection = AgentCoreTaskProjection(),
    val traceProjection: AgentTraceProjection = AgentTraceProjection(),
    /** Why the reply waits, in the words of Core. Gone as soon as it goes on. */
    val modelRetry: String? = null,
    val error: String? = null,
    val pendingCommandId: String? = null,
    val userQuestionQueue: List<V2UserQuestionPrompt> = emptyList(),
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
    // null while the selected computer is being verified for the first time.
    val hostOnline: Boolean? = null,
    val hostConnectionErrorRes: Int? = null,
    val hostModels: List<com.nola.data.remote.dto.HostModelProfileDto> = emptyList(),
    val hostDefaultModelName: String? = null,
    val activeHostModelOverride: String? = null,
    val hostModelSwitching: Boolean = false,
) {
    val permissionBlocksSubmission: Boolean get() = permissionSaving || permissionSaveFailed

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
            is com.nola.data.local.PermissionConfigurationOwner.Local ->
                return if (owner.key.conversationId == conversationId) "active" else "pending"
        }
    }
    val responseStyle: String get() = responseStyleOverride ?: currentParameters.responseStyle
    val effectiveGenerationParameters: ModelParameters get() = generationOverride.applyingTo(currentParameters)
    val permissionRequest: HostAgentPermissionRequest?
        get() = hostPermissionQueue.firstOrNull()

    val isWaitingForUser: Boolean
        get() = agentPermissionRequest != null || hostPermissionQueue.isNotEmpty() || userQuestionQueue.isNotEmpty()
    /** The chat of a paired computer is being read. Nothing was asked and no reply has started. */
    val isReadingHistory: Boolean
        get() = processingState == ProcessingState.BuildingContext && activeResponseId == null && activeTurnId == null &&
            messages.lastOrNull()?.role != ChatRole.user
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

/** Empty means require idle. An unknown active turn cannot authorize an interruption. */
internal val ChatUiState.queueTargetRunId: String?
    get() = when {
        executionTeardownPending || processingState == ProcessingState.AwaitingRecovery -> null
        processingState.isGenerating -> activeTurnId?.takeIf { it.isNotBlank() && activeResponseId != null }
        hostGoalInProgress -> null
        else -> ""
    }

/** Reading a chat from the computer also keeps the composer busy, but there is nothing to stop then. */
internal val ChatUiState.hasReplyToStop: Boolean
    get() = processingState.isStreaming ||
        processingState.isGenerating && (activeResponseId != null || queuedMessages.firstOrNull()?.hostSend == true)

internal fun ChatUiState.beginAssistantTurn(
    responseId: String,
    startedAt: Long,
): ChatUiState = copy(
    permissionConfigurationOwner = null,
    permissionPolicyRunId = null,
    permissionPolicyRevision = 0,
    remotePermissionPolicy = null,
    remotePermissionApplicationState = null,
    processingState = ProcessingState.BuildingContext,
    journalResponse = null,
    replyProgress = null,
    currentResponse = "",
    activeResponseId = responseId,
    revealResponseId = null,
    activeTurnId = responseId.removeSuffix(":assistant"),
    activeResponseStartedAt = startedAt,
    thinking = "",
    thinkingFinished = false,
    toolEvents = emptyList(),
    hostPermissionQueue = emptyList(),
    userQuestionQueue = emptyList(),
    submittingUserQuestionId = null,
    v2CompactionSummary = null,
    answerSources = emptyList(),
    coreTaskProjection = AgentCoreTaskProjection(),
    traceProjection = AgentTraceProjection(),
    modelRetry = null,
    error = null,
    queueErrorRes = null,
    pendingCommandId = null,
)

/** The page may have no row yet for a reply that Core already writes. */
internal fun ChatUiState.bindFollowedAssistant(descriptor: com.nola.core.AndroidCanonicalTurnDescriptor): ChatUiState {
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
        replyProgress = replyProgress.takeIf { processingState.isGenerating },
        createdAt = activeResponseStartedAt ?: System.currentTimeMillis(),
    )
}

internal fun ChatUiState.timelineMessages(): List<ConversationMessage> {
    val active = activeAssistantMessage() ?: return messages
    val existingIndex = messages.indexOfFirst { it.id == active.id || it.presentationId == active.id }
    if (existingIndex < 0) return messages + active
    return messages.toMutableList().also { it[existingIndex] = active }
}

internal fun ChatUiState.completeAssistantTurn(message: ConversationMessage): ChatUiState {
    val existingIndex = messages.indexOfFirst { it.id == message.id || it.presentationId == message.id }
    val completedMessages = if (existingIndex < 0) {
        messages + message
    } else {
        messages.toMutableList().also { it[existingIndex] = message }
    }
    return copy(
        messages = completedMessages,
        processingState = ProcessingState.Idle,
        journalResponse = null,
        replyProgress = null,
        currentResponse = "",
        activeResponseId = null,
        revealResponseId = message.id,
        activeTurnId = null,
        activeResponseStartedAt = null,
        thinking = "",
        thinkingFinished = false,
        toolEvents = emptyList(),
        hostPermissionQueue = emptyList(),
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
    val totals = usage.conversationCacheUsage
    return copy(contextTokens = used, contextMaxTokens = limit, contextUsage = fraction,
        contextUsageDetail = (contextUsageDetail ?: ContextUsage(
            totalTokens = used, maxTokens = limit, usagePercent = fraction * 100f, breakdown = ContextBreakdown(),
        )).copy(totalTokens = used, maxTokens = limit, usagePercent = fraction * 100f,
            breakdown = usage.breakdown.let { parts ->
                fun part(name: String) = parts?.int("${name}_tokens") ?: 0
                ContextBreakdown(part("system"), part("tools"), part("memory"), part("history"))
            },
            contextIsEstimated = usage.estimated, measuredRequestId = usage.measurement?.str("request_id"),
            cacheDiagnosticRequestId = usage.promptCacheMeasurement?.str("request_id"),
            cacheDiagnosticAttemptId = usage.promptCacheMeasurement?.str("attempt_id"),
            promptCacheStatus = diagnostic?.str("status"), cachedInputTokens = diagnostic?.int("cacheReadInputTokens"),
            cacheWriteInputTokens = diagnostic?.int("cacheWriteInputTokens"),
            cacheHitRateBps = if (totals != null) totals.int("hit_rate_bps") else contextUsageDetail?.cacheHitRateBps,
            cacheReportedRequests = if (totals != null) totals.long("reported_requests") else contextUsageDetail?.cacheReportedRequests,
            cacheUnreportedRequests = if (totals != null) totals.long("unreported_requests") else contextUsageDetail?.cacheUnreportedRequests))
}

/** Absence of a Run does not erase a committed rejection of its submission. */
internal fun ChatUiState.withRemoteOwnerAbsent(preserveSubmissionOutcome: Boolean): ChatUiState = copy(
    processingState = ProcessingState.Idle, hostGoalInProgress = false,
    hostPermissionQueue = emptyList(),
    activeResponseId = null, activeResponseStartedAt = null,
    error = if (preserveSubmissionOutcome) error else null,
    permissionConfigurationOwner = com.nola.data.local.PermissionConfigurationOwner.Inactive,
)

internal val ChatUiState.pairedSourcesEnabled: Boolean
    get() = pairedHostIdentity.isNotBlank() && hybridDeviceToolsEnabled &&
        com.nola.core.AndroidConversationDataTools.CAPABILITY in hybridDeviceCapabilities
