package com.nola.data.remote.dto

import kotlinx.serialization.ExperimentalSerializationApi
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNames

const val HOST_PERMISSION_PROTOCOL_VERSION = 1

enum class VerifiedHostTransport { Direct, DirectWithoutTailcat, Tailcat }

@Serializable
data class AgentSettingsResponse(
    @SerialName("source_store_epoch") val sourceStoreEpoch: String? = null,
    @SerialName("enable_local_dev_tools") val enableLocalDevTools: Boolean = false,
    @SerialName("allowed_dirs") val allowedDirs: List<String>? = null,
    @SerialName("bash_prefixes") val bashPrefixes: List<String>? = null,
    @SerialName("bash_allowed_prefixes") val bashAllowedPrefixes: List<String>? = null,
    @SerialName("agent_llm_endpoint") val agentLlmEndpoint: String? = null,
    @SerialName("has_agent_llm_api_key") val hasAgentLlmApiKey: Boolean = false,
    @SerialName("agent_llm_model") val agentLlmModel: String? = null,
    @SerialName("long_term_memory") val longTermMemory: List<String> = emptyList(),
    @SerialName("user_preferences") val userPreferences: List<String> = emptyList(),
    @SerialName("mcp_servers") val mcpServers: List<McpServerDto>? = null,
    @SerialName("uploaded_skills") val uploadedSkills: List<UploadedContentDto>? = null,
    @SerialName("uploaded_documents") val uploadedDocuments: List<UploadedContentDto>? = null,
    @SerialName("computer_use") val computerUse: ComputerUseStatusDto? = null,
    @SerialName("native_browser") val nativeBrowser: NativeBrowserStatusDto? = null,
    @SerialName("host_identity") val hostIdentity: HostIdentityDto? = null,
    @SerialName("execution_backends") val executionBackends: List<ExecutionBackendDto> = emptyList(),
    @SerialName("execution_backend") val executionBackend: String? = null,
    @SerialName("model_profiles") val modelProfiles: List<HostModelProfileDto> = emptyList(),
    @SerialName("default_chat_model_revision") val defaultChatModelRevision: Long? = null,
    @SerialName("default_chat_model_resolution") val defaultChatModelResolution: HostModelResolutionDto? = null,
    @SerialName("workspace_root") val workspaceRoot: String? = null,
    @SerialName("default_workspace_dir") val defaultWorkspaceDir: String? = null,
    @SerialName("shared_root_dirs") val sharedRootDirs: List<String> = emptyList(),
    @SerialName("is_scratch_workspace") val isScratchWorkspace: Boolean = false,
    @SerialName("recent_workspaces") val recentWorkspaces: List<String> = emptyList(),
    val messaging: MessagingStatusDto? = null,
    @kotlinx.serialization.Transient val verifiedTransport: VerifiedHostTransport? = null
)

@Serializable
data class MessagingStatusDto(
    val worker: MessagingWorkerDto = MessagingWorkerDto(),
    val channels: List<MessagingChannelDto> = emptyList(),
    val error: String? = null,
    @SerialName("management_path") val managementPath: String? = null
)

@Serializable
data class MessagingWorkerDto(
    val enabled: Boolean = false
)

@OptIn(ExperimentalSerializationApi::class)
@Serializable
data class MessagingChannelDto(
    @SerialName("connection_id") @JsonNames("id") val connectionId: String = "",
    val kind: String = "",
    @SerialName("display_name") @JsonNames("name") val displayName: String? = null,
    @SerialName("account_id") val accountId: String? = null,
    val enabled: Boolean = false,
    val state: String = "awaiting_verification",
    @SerialName("last_received_at") val lastReceivedAt: String? = null
)

@Serializable
data class ExecutionBackendModelDto(
    val id: String,
    @SerialName("display_name") val displayName: String,
    @SerialName("provider_id") val providerId: String? = null,
    @SerialName("reasoning_efforts") val reasoningEfforts: List<String> = emptyList(),
    @SerialName("default_reasoning_effort") val defaultReasoningEffort: String? = null,
    @SerialName("context_window") val contextWindow: Long? = null,
)

@Serializable
data class InstallCommandSpecDto(
    val command: String,
    val via: String? = null,
)

@Serializable
data class ExecutionBackendDto(
    val id: String,
    @SerialName("display_name") val displayName: String,
    val availability: String = "available",
    val available: Boolean? = null,
    @SerialName("policy_denied") val policyDenied: Boolean = false,
    @SerialName("executable_path") val executablePath: String? = null,
    val version: String? = null,
    val diagnostic: String? = null,
    @SerialName("install_commands") val installCommands: List<InstallCommandSpecDto> = emptyList(),
    @SerialName("default_model_id") val defaultModelId: String? = null,
    @SerialName("default_reasoning_effort") val defaultReasoningEffort: String? = null,
    val capabilities: ExecutionBackendCapabilitiesDto = ExecutionBackendCapabilitiesDto(),
    val models: List<ExecutionBackendModelDto> = emptyList(),
    @SerialName("enabled_model_ids") val enabledModelIds: List<String> = emptyList(),
    @SerialName("usage_quota") val usageQuota: ExecutionBackendUsageQuotaDto? = null,
) {
    /** Every model, with the ones enabled on the computer first. */
    val modelChoices: List<ExecutionBackendModelDto>
        get() = models.sortedBy { it.id !in enabledModelIds }

    val availabilityState: ExecutionBackendAvailability
        get() = if (policyDenied || availability == "policy_denied") {
            ExecutionBackendAvailability.Unavailable
        } else when (availability) {
            "available" -> ExecutionBackendAvailability.Available
            "not_installed" -> ExecutionBackendAvailability.NotInstalled
            "unauthenticated", "sign_in_required" -> ExecutionBackendAvailability.SignInRequired
            "incompatible", "incompatible_version" -> ExecutionBackendAvailability.Incompatible
            "unreachable" -> ExecutionBackendAvailability.Unreachable
            else -> ExecutionBackendAvailability.Unavailable
        }
}

enum class ExecutionBackendAvailability {
    Available,
    NotInstalled,
    SignInRequired,
    Incompatible,
    Unreachable,
    Unavailable,
}

@Serializable
data class ExecutionBackendCapabilitiesDto(
    @SerialName("streams_text") val streamsText: Boolean = false,
    @SerialName("streams_reasoning") val streamsReasoning: Boolean = false,
    @SerialName("streams_tools") val streamsTools: Boolean = false,
    @SerialName("supports_resume") val supportsResume: Boolean = false,
    @SerialName("supports_cancel") val supportsCancel: Boolean = false,
    @SerialName("supports_permission_bridge") val supportsPermissionBridge: Boolean = false,
)

@Serializable
data class ExecutionBackendUsageBucketDto(
    val id: String? = null,
    val group: String? = null,
    val window: String? = null,
    val label: String? = null,
    @SerialName("remaining_percent") val remainingPercent: Double? = null,
    @SerialName("used_percent") val usedPercent: Double? = null,
    @SerialName("reset_time") val resetTime: String? = null,
    @SerialName("reset_at") val resetAt: JsonElement? = null,
)

@Serializable
data class ExecutionBackendUsageQuotaDto(
    val available: Boolean = false,
    val source: String? = null,
    val summary: String? = null,
    @SerialName("plan_type") val planType: String? = null,
    @SerialName("plan_name") val planName: String? = null,
    val allowed: Boolean? = null,
    @SerialName("limit_reached") val limitReached: Boolean? = null,
    @SerialName("used_percent") val usedPercent: Double? = null,
    @SerialName("remaining_percent") val remainingPercent: Double? = null,
    @SerialName("window_seconds") val windowSeconds: Long? = null,
    @SerialName("reset_after_seconds") val resetAfterSeconds: Long? = null,
    @SerialName("has_credits") val hasCredits: Boolean? = null,
    val unlimited: Boolean? = null,
    @SerialName("credits_balance") val creditsBalance: String? = null,
    @SerialName("reset_at") val resetAt: JsonElement? = null,
    val buckets: List<ExecutionBackendUsageBucketDto>? = null,
    val error: String? = null,
    @SerialName("queried_at_ms") val queriedAtMs: Long? = null,
)

@Serializable
data class ExecutionBackendUsageDto(
    val id: String,
    @SerialName("display_name") val displayName: String = "",
    val available: Boolean = false,
    val version: String? = null,
    @SerialName("install_commands") val installCommands: List<InstallCommandSpecDto> = emptyList(),
    @SerialName("default_model_id") val defaultModelId: String? = null,
    @SerialName("default_reasoning_effort") val defaultReasoningEffort: String? = null,
    val models: List<ExecutionBackendModelDto> = emptyList(),
    @SerialName("usage_quota") val usageQuota: ExecutionBackendUsageQuotaDto? = null,
)

@Serializable
data class ExecutionBackendsUsageResponseDto(
    val backends: List<ExecutionBackendUsageDto> = emptyList(),
)

@Serializable
data class BotSummaryDto(
    val id: String,
    val name: String,
    val description: String = "",
    val enabled: Boolean = true,
    val tags: List<String> = emptyList(),
    @SerialName("avatar_color") val avatarColor: String? = null,
    @SerialName("avatar_image") val avatarImage: String? = null,
    @SerialName("permission_profile") val permissionProfile: String? = null,
    @SerialName("model_override") val modelOverride: String? = null,
    @SerialName("reasoning_effort") val reasoningEffort: String? = null,
    @SerialName("updated_at_ms") val updatedAtMs: Long? = null,
    @SerialName("show_in_composer") val showInComposer: Boolean = true,
) {
    init { require(id.isNotBlank() && name.isNotBlank()) }
}

@Serializable
data class BotConversationReceipt(
    @SerialName("conversation_id") val conversationId: String,
    val bot: BotSummaryDto,
)

@Serializable
data class HostIdentityDto(
    val id: String,
    @SerialName("permission_protocol_version") val permissionProtocolVersion: Int,
    val name: String? = null,
    @SerialName("display_name") val displayName: String? = null,
)

@Serializable
data class ComputerUseStatusDto(
    @SerialName("feature_enabled") val featureEnabled: Boolean = false,
    @SerialName("token_configured") val tokenConfigured: Boolean = false,
    val connected: Boolean = false,
    val hosts: List<ComputerUseHostDto>? = null,
    val tools: List<String>? = null
)

@Serializable
data class ComputerUseHostDto(
    @SerialName("host_id") val hostId: String,
    val capabilities: List<String>? = null,
    @SerialName("last_seen_age_sec") val lastSeenAgeSec: Double? = null
)

@Serializable
data class NativeBrowserStatusDto(
    @SerialName("token_configured") val tokenConfigured: Boolean = false,
    val connected: Boolean = false,
    @SerialName("structured_search") val structuredSearch: Boolean = false,
    val hosts: List<NativeBrowserHostDto>? = null,
    val tools: List<String>? = null,
    @SerialName("pending_commands") val pendingCommands: Int = 0,
    @SerialName("in_flight_commands") val inFlightCommands: Int = 0
)

@Serializable
data class NativeBrowserHostDto(
    @SerialName("host_id") val hostId: String,
    val capabilities: List<String>? = null,
    @SerialName("last_seen_age_sec") val lastSeenAgeSec: Double? = null
)

@OptIn(ExperimentalSerializationApi::class)
@Serializable
data class McpServerDto(
    val error: String? = null,
    val name: String = "",
    @SerialName("server_id") val serverId: String = "",
    val endpoint: String? = null,
    val description: String? = null,
    val enabled: Boolean = true,
    val availability: String? = null,
    @SerialName("protocol_version")
    @JsonNames("protocolVersion")
    val protocolVersion: String? = null,
    val tools: Map<String, JsonElement> = emptyMap(),
    val resources: Map<String, JsonElement> = emptyMap(),
    @SerialName("resource_templates")
    val resourceTemplates: Map<String, JsonElement> = emptyMap(),
    val prompts: Map<String, JsonElement> = emptyMap()
) {
    val resolvedUrl: String
        get() = endpoint.orEmpty()

    val resolvedName: String
        get() = name
}

@Serializable
data class UploadedContentDto(
    val name: String = "",
    val content: String? = null,
    val kind: String = "text",
    val enabled: Boolean = true,
    val description: String = "",
    val version: String? = null,
    @SerialName("required_tools") val requiredTools: List<String> = emptyList(),
    @SerialName("validation_steps") val validationSteps: List<String> = emptyList(),
) {
    val resolvedContent: String
        get() = content.orEmpty()
}

@Serializable
data class HostModelProfileDto(
    @SerialName("profile_id") val profileId: String = "",
    val revision: Long = 0L,
    @SerialName("display_name") val displayName: String = "",
    @SerialName("model_name") val modelName: String = "",
    val provider: String? = null,
    val source: String? = null,
    val enabled: Boolean = true,
    val reasoning: HostModelReasoningDto? = null,
    /** Core's answer: it only makes pictures or videos, so nobody can chat with it. */
    @SerialName("only_media") val onlyMedia: Boolean = false,
)

@Serializable
data class HostModelReasoningDto(val control: String = "none", val efforts: List<String> = emptyList())

@Serializable
data class HostModelResolutionDto(
    val kind: String = "default",
    @SerialName("profile_id") val profileId: String? = null,
)
