package com.nola.data.remote.api

import com.nola.data.remote.dto.AgentSettingsResponse
import com.nola.data.remote.sse.SseEvent
import com.nola.core.AgentCoreTaskProjection
import com.nola.core.AndroidAgentPermissionMode
import java.util.TimeZone
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.decodeFromJsonElement

@Serializable
data class HostWorkspaceDirectoryEntry(
    val name: String = "",
    val path: String = "",
    @SerialName("is_root") val isRoot: Boolean = false,
)

@Serializable
data class HostWorkspaceDirectoryListing(
    val path: String = "",
    val parent: String? = null,
    val entries: List<HostWorkspaceDirectoryEntry> = emptyList(),
    @SerialName("shared_root_dirs") val sharedRootDirs: List<String> = emptyList(),
    @SerialName("default_workspace_dir") val defaultWorkspaceDir: String? = null,
    @SerialName("is_scratch_workspace") val isScratchWorkspace: Boolean = false,
    @SerialName("recent_workspaces") val recentWorkspaces: List<String> = emptyList(),
)

private val workspaceListingJson = Json {
    ignoreUnknownKeys = true
    encodeDefaults = true
}

fun parseHostWorkspaceDirectoryListing(raw: JsonObject): HostWorkspaceDirectoryListing =
    workspaceListingJson.decodeFromJsonElement(raw)

fun parseHostWorkspaceDirectoryListing(rawJson: String): HostWorkspaceDirectoryListing =
    workspaceListingJson.decodeFromString(rawJson)

interface WebHostApiService {
    suspend fun expertMessageCommand(hostBaseUrl: String, token: String, operation: String, request: JsonObject,
        pinnedCertificateSha256: String = ""): JsonObject { error("Host-owned expert messages are unavailable") }

    suspend fun auxiliaryCommand(hostBaseUrl: String, token: String, action: String, request: JsonObject,
        pinnedCertificateSha256: String = ""): JsonObject {
        error("Auxiliary transport is unavailable")
    }
    suspend fun agentRoomCommand(hostBaseUrl: String, token: String, request: JsonObject,
        pinnedCertificateSha256: String = ""): JsonObject {
        error("Host-owned agent room transport is unavailable")
    }
    suspend fun goalControl(hostBaseUrl: String, token: String, request: JsonObject,
        pinnedCertificateSha256: String = ""): JsonObject { error("Remote Goal transport is unavailable") }
    suspend fun conversationProgress(hostBaseUrl: String, token: String, request: JsonObject,
        pinnedCertificateSha256: String = ""): JsonObject {
        error("Remote progress transport is unavailable")
    }
    suspend fun submissionFrontier(hostBaseUrl: String, token: String, request: JsonObject,
        pinnedCertificateSha256: String = ""): JsonObject {
        error("Submission frontier transport is unavailable")
    }
    suspend fun permissionConfiguration(hostBaseUrl: String, token: String, request: JsonObject,
        pinnedCertificateSha256: String = ""): JsonObject {
        error("Permission configuration transport is unavailable")
    }
    suspend fun observeRemoteConversation(hostBaseUrl: String, token: String, request: JsonObject,
        pinnedCertificateSha256: String = ""): JsonObject {
        error("Remote conversation observation is not implemented")
    }
    fun resumeRemoteConversation(hostBaseUrl: String, token: String, request: JsonObject,
        pinnedCertificateSha256: String = ""): kotlinx.coroutines.flow.Flow<SseEvent> {
        error("Exact remote Run resume is not implemented")
    }
    suspend fun generativeUi(hostBaseUrl: String, token: String, operation: String, request: JsonObject,
        pinnedCertificateSha256: String = ""): JsonObject {
        error("Generative UI transport is unavailable")
    }
    suspend fun readAssistantJournal(hostBaseUrl: String, token: String, request: JsonObject,
        pinnedCertificateSha256: String = ""): JsonObject {
        error("Assistant journal transport is not implemented")
    }
    suspend fun requestWebManagementUrl(
        hostBaseUrl: String,
        token: String,
        target: String = "/settings#channels",
        pinnedCertificateSha256: String = ""
    ): String {
        error("Web Agent Host browser handoff is not implemented")
    }

    suspend fun getAgentSettings(
        hostBaseUrl: String,
        token: String,
        pinnedCertificateSha256: String = ""
    ): AgentSettingsResponse

    suspend fun submitAgentPermissionDecision(
        hostBaseUrl: String,
        token: String,
        payload: Map<String, Any>,
        pinnedCertificateSha256: String = ""
    )

    suspend fun parseDocumentAttachment(
        hostBaseUrl: String,
        token: String,
        filename: String,
        mimeType: String,
        base64Data: String,
        pinnedCertificateSha256: String = ""
    ): String? = null

    suspend fun cancelAdmittedRemoteSubmission(
        hostBaseUrl: String,
        token: String,
        identity: RemoteSubmissionIdentity,
        pinnedCertificateSha256: String = ""
    ) {
        error("Web Agent Host cancellation is not implemented")
    }

    suspend fun submitAgentDeviceToolResult(
        hostBaseUrl: String,
        token: String,
        payload: Map<String, Any>,
        pinnedCertificateSha256: String = ""
    )

    suspend fun taskCancellationCommand(hostBaseUrl: String, token: String, request: JsonObject,
        receiptOnly: Boolean, pinnedCertificateSha256: String = ""): JsonObject {
        error("Web Agent Host task cancellation is not implemented")
    }

    suspend fun taskGuidanceCommand(hostBaseUrl: String, token: String, request: JsonObject,
        receiptOnly: Boolean, pinnedCertificateSha256: String = ""): JsonObject {
        error("Web Agent Host task guidance is not implemented")
    }

    fun streamAgentTaskEvents(
        hostBaseUrl: String,
        token: String,
        conversationId: String,
        afterCursor: Long,
        pinnedCertificateSha256: String = "",
    ): kotlinx.coroutines.flow.Flow<SseEvent> = kotlinx.coroutines.flow.emptyFlow()

    suspend fun remoteSubmission(hostBaseUrl: String, token: String, request: JsonObject,
        pinnedCertificateSha256: String = ""): JsonObject

    suspend fun prepareToolPlan(hostBaseUrl: String, token: String, request: JsonObject,
        pinnedCertificateSha256: String = ""): JsonObject

    fun streamBoundAgentRequest(
        hostBaseUrl: String,
        token: String,
        submission: FrozenRemoteSubmission,
        pinnedCertificateSha256: String = "",
    ): kotlinx.coroutines.flow.Flow<SseEvent>

    /** Direct Rust v2 WebHost REST + AgentEvent SSE endpoints (zero v1 compat). */
    suspend fun v2CreateConversation(
        hostBaseUrl: String,
        token: String,
        title: String = "New conversation",
        pinnedCertificateSha256: String = "",
    ): String {
        error("v2 conversation creation is unavailable")
    }

    suspend fun v2ChatHistory(
        hostBaseUrl: String, token: String, localId: String, remoteId: String, expectedHostId: String,
        pinnedCertificateSha256: String, checkExists: Boolean,
    ): WebHostChatHistory? = error("WebHost history is unavailable")

    suspend fun v2DeleteConversation(
        hostBaseUrl: String,
        token: String,
        conversationId: String,
        pinnedCertificateSha256: String = "",
    ) {}

    fun v2StreamMessage(
        hostBaseUrl: String,
        token: String,
        conversationId: String,
        content: String,
        pinnedCertificateSha256: String = "",
        attachments: kotlinx.serialization.json.JsonArray? = null,
        modelId: String? = null,
        reasoningEffort: String? = null,
        permissionProfile: String? = null,
        selectedExperts: kotlinx.serialization.json.JsonArray? = null,
        deviceBridge: JsonObject? = null,
    ): kotlinx.coroutines.flow.Flow<SseEvent> {
        error("v2 SSE message streaming is unavailable")
    }

    suspend fun v2CancelConversation(
        hostBaseUrl: String,
        token: String,
        conversationId: String,
        pinnedCertificateSha256: String = "",
    ) {}

    suspend fun v2RespondPermission(
        hostBaseUrl: String,
        token: String,
        conversationId: String,
        requestId: String,
        allow: Boolean,
        scope: String = "once",
        pinnedCertificateSha256: String = "",
    ): JsonObject = error("v2 permission response is unavailable")

    suspend fun v2RespondUserInput(
        hostBaseUrl: String,
        token: String,
        conversationId: String,
        requestId: String,
        answer: String?,
        pinnedCertificateSha256: String = "",
    ): JsonObject = error("v2 user-input response is unavailable")

    suspend fun v2ListUiSurfaces(
        hostBaseUrl: String,
        token: String,
        conversationId: String,
        pinnedCertificateSha256: String = "",
    ): JsonObject = error("v2 A2UI surfaces are unavailable")

    suspend fun v2PreviewUiSurface(
        hostBaseUrl: String,
        token: String,
        conversationId: String,
        input: JsonObject,
        pinnedCertificateSha256: String = "",
    ): JsonObject = error("v2 A2UI preview is unavailable")

    suspend fun v2SubmitUiInteraction(
        hostBaseUrl: String,
        token: String,
        conversationId: String,
        interaction: JsonObject,
        pinnedCertificateSha256: String = "",
    ): JsonObject = error("v2 A2UI interaction is unavailable")

    suspend fun v2TruncateConversation(
        hostBaseUrl: String,
        token: String,
        conversationId: String,
        fromSeq: Long,
        pinnedCertificateSha256: String = "",
    ): JsonObject = error("v2 truncate is unavailable")

    suspend fun v2CompactConversation(
        hostBaseUrl: String,
        token: String,
        conversationId: String,
        pinnedCertificateSha256: String = "",
    ): JsonObject = error("v2 compact is unavailable")

    suspend fun v2BranchConversation(
        hostBaseUrl: String,
        token: String,
        conversationId: String,
        pinnedCertificateSha256: String = "",
    ): JsonObject = error("v2 branch is unavailable")

    suspend fun v2WorkspaceReview(
        hostBaseUrl: String,
        token: String,
        conversationId: String,
        pinnedCertificateSha256: String = "",
    ): JsonObject = error("v2 workspace review is unavailable")

    suspend fun listWorkspaceDirectories(
        hostBaseUrl: String,
        token: String,
        path: String? = null,
        pinnedCertificateSha256: String = "",
    ): HostWorkspaceDirectoryListing = error("Host workspace directory listing is unavailable")

    suspend fun updateConversationWorkspace(
        hostBaseUrl: String,
        token: String,
        conversationId: String,
        workspaceRoot: String,
        pinnedCertificateSha256: String = "",
    ): Pair<String, Boolean> = error("Host conversation workspace update is unavailable")
}
