package com.nola.ui.screen.intelligence

import android.content.Context
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import com.nola.R
import com.nola.core.AgentCoreManagedResourceIdentity
import com.nola.core.AgentCoreResourceAccess
import com.nola.core.AgentCoreResourceAccessRequest
import com.nola.core.AgentCoreResourceGrant
import com.nola.core.AgentCoreResourceKind
import com.nola.core.AgentCoreResourcePermission
import com.nola.core.AgentCoreResourcePrincipal
import com.nola.core.AgentCoreResourcePrincipalKind
import com.nola.core.AndroidManagedResourceAccess
import com.nola.core.AndroidManagedResourceAccessProjection
import com.nola.data.local.datastore.MemoryProfileDataStore
import com.nola.data.local.AndroidApplicationRuntime
import com.nola.data.remote.api.GitHubSkillInstallResult
import com.nola.data.remote.api.GitHubSkillSearchItem
import com.nola.data.remote.api.extractGitHubSkillErrorMessage
import kotlinx.serialization.json.jsonPrimitive
import com.nola.domain.model.ChatMemoryProfile
import com.nola.domain.model.McpServerConfig
import com.nola.domain.model.ResourceAccessGrantRecord
import com.nola.domain.model.UploadedContent
import dagger.hilt.android.lifecycle.HiltViewModel
import dagger.hilt.android.qualifiers.ApplicationContext
import java.security.MessageDigest
import java.util.UUID
import javax.inject.Inject
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

enum class IntelligenceEntryKind {
    Preference,
    Memory
}

data class GitHubSkillSheetState(
    val isSearching: Boolean = false,
    val isInstalling: Boolean = false,
    val installingSource: String? = null,
    val results: List<GitHubSkillSearchItem> = emptyList(),
    val hasSearched: Boolean = false,
    val errorMessage: String? = null,
    val installedMessage: String? = null,
)

data class IntelligenceUiState(
    val profile: ChatMemoryProfile = ChatMemoryProfile(),
    val isSaving: Boolean = false,
    val openingPlugins: Boolean = false,
    val isLoadingProfile: Boolean = true,
    val profileLoadError: String? = null,
    val errorMessage: String? = null,
    val saveRevision: Long = 0,
    val rejectedMcpDraft: Pair<String, Long?>? = null,
    val skillAccess: List<AndroidManagedResourceAccessProjection> = emptyList(),
    val mcpAccess: List<AndroidManagedResourceAccessProjection> = emptyList(),
    val gitHubSkillState: GitHubSkillSheetState = GitHubSkillSheetState(),
)

@HiltViewModel
class IntelligenceViewModel @Inject constructor(
    private val memoryProfileDataStore: MemoryProfileDataStore,
    @ApplicationContext private val context: Context,
    private val prefs: com.nola.data.local.datastore.PreferenceDataStore,
    private val webHostApi: com.nola.data.remote.api.WebHostApiService,
) : ViewModel() {
    private val _uiState = MutableStateFlow(IntelligenceUiState())
    val uiState = _uiState.asStateFlow()
    private val saveMutex = Mutex()
    private var profileJob: kotlinx.coroutines.Job? = null

    init {
        reloadProfile()
    }

    val pluginHostAddress = prefs.webHostBaseUrl

    fun openPlugins(address: String, connect: () -> Unit, open: (String) -> Unit) {
        if (_uiState.value.openingPlugins) return
        _uiState.update { it.copy(openingPlugins = true) }
        viewModelScope.launch {
            try {
                val host = prefs.pairedWebHost()
                if (host == null) { connect(); return@launch }
                check(address == host.address) { context.getString(R.string.harness_changed) }
                val settings = webHostApi.getAgentSettings(host.address, host.token, host.pin)
                check(settings.hostIdentity?.id == host.identity) { context.getString(R.string.harness_changed) }
                val url = webHostApi.requestWebManagementUrl(host.address, host.token, "/capabilities?tab=plugins", host.pin)
                val current = prefs.pairedWebHost()
                check(current != null && current.address == host.address && current.identity == host.identity &&
                    current.token == host.token && current.pin == host.pin) { context.getString(R.string.harness_changed) }
                open(url)
            } catch (cancel: kotlinx.coroutines.CancellationException) {
                throw cancel
            } catch (failure: Exception) {
                _uiState.update { it.copy(errorMessage = failure.localizedMessage) }
            } finally {
                _uiState.update { it.copy(openingPlugins = false) }
            }
        }
    }

    fun reloadProfile() {
        profileJob?.cancel()
        _uiState.update { it.copy(isLoadingProfile = true, profileLoadError = null) }
        profileJob = viewModelScope.launch {
            try {
            memoryProfileDataStore.profile.collect { profile ->
                val principalId = memoryProfileDataStore.getOrCreateResourcePrincipalId()
                val (skillAccess, mcpAccess) = withContext(Dispatchers.IO) {
                    val skills = profile.uploadedSkills.map { skill ->
                        AndroidManagedResourceAccess.project(skill, principalId)
                    }
                    val mcps = profile.mcpServers.map { server ->
                        AndroidManagedResourceAccess.project(server, principalId)
                    }
                    skills to mcps
                }
                _uiState.update {
                    it.copy(
                        profile = profile,
                        isLoadingProfile = false,
                        profileLoadError = null,
                        skillAccess = skillAccess,
                        mcpAccess = mcpAccess,
                    )
                }
            }
            } catch (error: Exception) {
                if (error is kotlinx.coroutines.CancellationException) throw error
                _uiState.update { it.copy(isLoadingProfile = false, profileLoadError = error.localizedMessage ?: error.javaClass.simpleName) }
            }
        }
    }

    fun saveEntry(kind: IntelligenceEntryKind, index: Int?, value: String, onCommitted: () -> Unit = {}) {
        val normalized = value.trim()
        if (normalized.isEmpty()) return
        mutateMemory(onCommitted = onCommitted) { profile ->
            when (kind) {
                IntelligenceEntryKind.Preference -> profile.copy(
                    userPreferences = upsert(profile.userPreferences, index, normalized)
                )
                IntelligenceEntryKind.Memory -> profile.copy(
                    longTermMemory = upsert(profile.longTermMemory, index, normalized)
                )
            }
        }
    }

    fun deleteEntry(kind: IntelligenceEntryKind, index: Int, expectedValue: String? = null) {
        mutateMemory { profile ->
            deleteIntelligenceEntry(profile, kind, index, expectedValue)
        }
    }

    fun openSkill(skill: UploadedContent, onLoaded: (UploadedContent, AndroidApplicationRuntime.SkillEditorSnapshot) -> Unit) {
        mutateMcp(recordSave = false) { principalId ->
            requireAccess(skill, principalId, AgentCoreResourcePermission.ReadContent)
            val snapshot = memoryProfileDataStore.skillEditor(requireNotNull(skill.resourceId))
            val record = snapshot.record
            onLoaded(skill.copy(
                name = record.getValue("display_name").jsonPrimitive.content,
                description = record.getValue("summary").jsonPrimitive.content,
                canonicalSkillRecord = record,
                canonicalRevision = snapshot.revision,
                content = record.getValue("instructions_text").jsonPrimitive.content,
                enabled = record.getValue("enabled").jsonPrimitive.content.toBooleanStrict(),
            ), snapshot)
        }
    }

    fun saveSkill(original: UploadedContent, snapshot: AndroidApplicationRuntime.SkillEditorSnapshot?, name: String, description: String, content: String, onCommitted: () -> Unit) {
        val normalizedName = name.trim()
        val normalizedDescription = description.trim()
        val normalizedContent = content.trim()
        if (normalizedName.isEmpty() || normalizedContent.isEmpty()) return
        mutateMcp(onCommitted = onCommitted) { principalId ->
            if (snapshot != null) requireAccess(original, principalId, AgentCoreResourcePermission.EditContent)
            val skill = original.copy(
                name = normalizedName,
                description = normalizedDescription,
                content = normalizedContent,
            )
            memoryProfileDataStore.saveSkill(snapshot, skill)
        }
    }

    fun setSkillEnabled(skill: UploadedContent, enabled: Boolean) {
        mutateMcp { principalId ->
            requireAccess(skill, principalId, AgentCoreResourcePermission.EditContent)
            memoryProfileDataStore.setSkillEnabled(
                memoryProfileDataStore.skillEditor(skill), enabled
            )
        }
    }

    fun deleteSkill(skill: UploadedContent, snapshot: AndroidApplicationRuntime.SkillEditorSnapshot) {
        mutateMcp { principalId ->
            requireAccess(skill, principalId, AgentCoreResourcePermission.Delete)
            memoryProfileDataStore.deleteSkill(snapshot)
        }
    }

    fun saveMcpServer(original: McpServerConfig?, name: String, url: String, onCommitted: () -> Unit = {}) {
        val normalizedName = name.trim()
        val normalizedUrl = url.trim()
        if (normalizedName.isEmpty() || normalizedUrl.isEmpty()) return
        mutateMcp(onCommitted = onCommitted, mcpDraft = original) { principalId ->
            if (original != null) requireAccess(original, principalId, AgentCoreResourcePermission.EditContent)
            val edited = (original ?: McpServerConfig(name = normalizedName, url = normalizedUrl)).copy(
                name = normalizedName,
                url = normalizedUrl,
                resourceId = original?.resourceId ?: UUID.randomUUID().toString().lowercase(),
                accessOwnerId = original?.accessOwnerId ?: principalId,
                accessRevision = AndroidManagedResourceAccess.nextRevision(original?.accessRevision ?: 0),
            )
            memoryProfileDataStore.saveMcpServer(original, edited)
        }
    }

    fun setMcpEnabled(original: McpServerConfig, enabled: Boolean) {
        mutateMcp { principalId ->
            requireAccess(original, principalId, AgentCoreResourcePermission.EditContent)
            memoryProfileDataStore.saveMcpServer(original, original.copy(
                enabled = enabled,
                accessRevision = AndroidManagedResourceAccess.nextRevision(original.accessRevision),
            ))
        }
    }

    fun deleteMcpServer(original: McpServerConfig) {
        mutateMcp { principalId ->
            requireAccess(original, principalId, AgentCoreResourcePermission.Delete)
            memoryProfileDataStore.deleteMcpServer(original)
        }
    }

    private fun mutateMcp(
        recordSave: Boolean = true,
        mcpDraft: McpServerConfig? = null,
        onCommitted: () -> Unit = {},
        operation: suspend (String) -> Unit,
    ) {
        if (_uiState.value.isSaving || _uiState.value.isLoadingProfile || _uiState.value.profileLoadError != null) return
        _uiState.update { it.copy(isSaving = true, errorMessage = null) }
        viewModelScope.launch {
            saveMutex.withLock {
                _uiState.update { it.copy(isSaving = true, errorMessage = null) }
                var committed = false
                try {
                    operation(memoryProfileDataStore.getOrCreateResourcePrincipalId())
                    if (recordSave) _uiState.update { it.copy(saveRevision = it.saveRevision + 1) }
                    committed = true
                } catch (error: Exception) {
                    if (error is kotlinx.coroutines.CancellationException) throw error
                    if (error is AndroidApplicationRuntime.RejectedMutation && error.code == "mcp_revision_conflict") {
                        _uiState.update {
                            it.copy(errorMessage = context.getString(R.string.ui_edit_review_version),
                                rejectedMcpDraft = mcpDraft?.let { draft -> draft.serverId to draft.canonicalRevision })
                        }
                        reloadProfile()
                    } else {
                        _uiState.update { it.copy(errorMessage = error.localizedMessage ?: error.javaClass.simpleName) }
                    }
                } finally {
                    _uiState.update { it.copy(isSaving = false) }
                }
                if (committed) onCommitted()
            }
        }
    }

    fun reportStaleEditor() {
        _uiState.update { it.copy(errorMessage = context.getString(R.string.ui_edit_review_version)) }
    }

    fun clearError() {
        _uiState.update { it.copy(errorMessage = null, rejectedMcpDraft = null) }
    }

    fun clearGitHubSkillState() {
        _uiState.update { it.copy(gitHubSkillState = GitHubSkillSheetState()) }
    }

    fun searchGitHubSkills(query: String, limit: Int = 10) {
        val trimmed = query.trim()
        if (trimmed.isEmpty()) {
            _uiState.update {
                it.copy(
                    gitHubSkillState = it.gitHubSkillState.copy(
                        errorMessage = context.getString(R.string.skill_github_search_empty_query),
                    )
                )
            }
            return
        }
        if (_uiState.value.gitHubSkillState.isSearching) return
        _uiState.update {
            it.copy(
                gitHubSkillState = it.gitHubSkillState.copy(
                    isSearching = true,
                    errorMessage = null,
                    installedMessage = null,
                )
            )
        }
        viewModelScope.launch {
            try {
                val host = prefs.pairedWebHost()
                if (host == null) {
                    _uiState.update {
                        it.copy(
                            gitHubSkillState = it.gitHubSkillState.copy(
                                isSearching = false,
                                errorMessage = context.getString(R.string.skill_github_host_required),
                            )
                        )
                    }
                    return@launch
                }
                val items = webHostApi.searchGitHubSkills(
                    hostBaseUrl = host.address,
                    token = host.token,
                    query = trimmed,
                    limit = limit,
                    pinnedCertificateSha256 = host.pin,
                )
                _uiState.update {
                    it.copy(
                        gitHubSkillState = it.gitHubSkillState.copy(
                            isSearching = false,
                            results = items,
                            hasSearched = true,
                            errorMessage = null,
                        )
                    )
                }
            } catch (cancel: kotlinx.coroutines.CancellationException) {
                throw cancel
            } catch (failure: Exception) {
                val message = extractGitHubSkillErrorMessage(failure.message)
                    ?: failure.localizedMessage
                    ?: failure.javaClass.simpleName
                _uiState.update {
                    it.copy(
                        gitHubSkillState = it.gitHubSkillState.copy(
                            isSearching = false,
                            errorMessage = message,
                        )
                    )
                }
            }
        }
    }

    fun installGitHubSkill(
        source: String,
        skillPath: String? = null,
        onInstalled: (GitHubSkillInstallResult) -> Unit = {},
    ) {
        val trimmedSource = source.trim()
        val normalizedPath = skillPath?.trim()?.takeIf { it.isNotEmpty() }
        if (trimmedSource.isEmpty()) {
            _uiState.update {
                it.copy(
                    gitHubSkillState = it.gitHubSkillState.copy(
                        errorMessage = context.getString(R.string.skill_github_source_required),
                    )
                )
            }
            return
        }
        if (_uiState.value.gitHubSkillState.isInstalling) return
        _uiState.update {
            it.copy(
                gitHubSkillState = it.gitHubSkillState.copy(
                    isInstalling = true,
                    installingSource = trimmedSource,
                    errorMessage = null,
                    installedMessage = null,
                )
            )
        }
        viewModelScope.launch {
            try {
                val host = prefs.pairedWebHost()
                if (host == null) {
                    _uiState.update {
                        it.copy(
                            gitHubSkillState = it.gitHubSkillState.copy(
                                isInstalling = false,
                                installingSource = null,
                                errorMessage = context.getString(R.string.skill_github_host_required),
                            )
                        )
                    }
                    return@launch
                }
                val installed = webHostApi.installGitHubSkill(
                    hostBaseUrl = host.address,
                    token = host.token,
                    source = trimmedSource,
                    skillPath = normalizedPath,
                    pinnedCertificateSha256 = host.pin,
                )
                val displayName = installed.name.ifBlank { trimmedSource }
                _uiState.update {
                    it.copy(
                        gitHubSkillState = it.gitHubSkillState.copy(
                            isInstalling = false,
                            installingSource = null,
                            errorMessage = null,
                            installedMessage = context.getString(R.string.skill_github_installed_success, displayName),
                        )
                    )
                }
                reloadProfile()
                onInstalled(installed)
            } catch (cancel: kotlinx.coroutines.CancellationException) {
                throw cancel
            } catch (failure: Exception) {
                val message = extractGitHubSkillErrorMessage(failure.message)
                    ?: failure.localizedMessage
                    ?: failure.javaClass.simpleName
                _uiState.update {
                    it.copy(
                        gitHubSkillState = it.gitHubSkillState.copy(
                            isInstalling = false,
                            installingSource = null,
                            errorMessage = message,
                        )
                    )
                }
            }
        }
    }

    private fun mutateMemory(onCommitted: () -> Unit = {}, transform: (ChatMemoryProfile) -> ChatMemoryProfile) {
        val state = _uiState.value
        if (state.isSaving || state.isLoadingProfile || state.profileLoadError != null) return
        _uiState.update { it.copy(isSaving = true, errorMessage = null) }
        viewModelScope.launch {
            applyMemoryMutation(
                uiState = _uiState,
                saveMutex = saveMutex,
                save = memoryProfileDataStore::saveMemoryText,
                onCommitted = onCommitted,
                transform = transform,
            )
        }
    }

    private fun upsert(items: List<String>, index: Int?, value: String): List<String> {
        if (index == null || index !in items.indices) return items + value
        return items.mapIndexed { itemIndex, item -> if (itemIndex == index) value else item }
    }

    private fun <T> upsertItem(items: List<T>, index: Int?, value: T): List<T> {
        if (index == null || index !in items.indices) return items + value
        return items.mapIndexed { itemIndex, item -> if (itemIndex == index) value else item }
    }

    private suspend fun requireAccess(
        skill: UploadedContent,
        principalId: String,
        permission: AgentCoreResourcePermission,
    ) {
        requireAccess(
            kind = AgentCoreResourceKind.Skill,
            resourceId = skill.resourceId ?: stableResourceId("skill", skill.name),
            ownerId = skill.accessOwnerId ?: principalId,
            revision = skill.accessRevision,
            content = skill.content,
            grants = skill.accessGrants,
            principalId = principalId,
            permission = permission,
        )
    }

    private suspend fun requireAccess(
        server: McpServerConfig,
        principalId: String,
        permission: AgentCoreResourcePermission,
    ) {
        requireAccess(
            kind = AgentCoreResourceKind.McpServer,
            resourceId = server.resourceId ?: stableResourceId("mcp", server.serverId),
            ownerId = server.accessOwnerId ?: principalId,
            revision = server.accessRevision,
            content = "${server.name}\n${server.url}",
            grants = server.accessGrants,
            principalId = principalId,
            permission = permission,
        )
    }

    private suspend fun requireAccess(
        kind: AgentCoreResourceKind,
        resourceId: String,
        ownerId: String,
        revision: Long,
        content: String,
        grants: List<ResourceAccessGrantRecord>,
        principalId: String,
        permission: AgentCoreResourcePermission,
    ) {
        val decision = withContext(Dispatchers.IO) {
            val actor = AgentCoreResourcePrincipal(AgentCoreResourcePrincipalKind.LocalUser, principalId)
            val identity = AgentCoreManagedResourceIdentity(
                kind = kind,
                resourceId = resourceId,
                owner = AgentCoreResourcePrincipal(AgentCoreResourcePrincipalKind.LocalUser, ownerId),
                revision = revision.coerceAtLeast(1),
                contentDigest = "sha256:${sha256(content)}",
            )
            AgentCoreResourceAccess.evaluate(
                AgentCoreResourceAccessRequest(
                    resource = identity,
                    actor = actor,
                    permission = permission,
                    grants = grants.mapNotNull { it.toCoreGrant(kind, resourceId) },
                )
            )
        }
        if (decision?.allowed != true) {
            throw SecurityException(context.getString(R.string.intelligence_resource_access_denied))
        }
    }

    private fun ResourceAccessGrantRecord.toCoreGrant(
        kind: AgentCoreResourceKind,
        resourceId: String,
    ): AgentCoreResourceGrant? {
        val principalKind = when (principalKind) {
            "local_user" -> AgentCoreResourcePrincipalKind.LocalUser
            "account" -> AgentCoreResourcePrincipalKind.Account
            "device" -> AgentCoreResourcePrincipalKind.Device
            "group" -> AgentCoreResourcePrincipalKind.Group
            "anyone" -> AgentCoreResourcePrincipalKind.Anyone
            else -> return null
        }
        val mappedPermissions = permissions.mapNotNull { value ->
            when (value) {
                "read_metadata" -> AgentCoreResourcePermission.ReadMetadata
                "read_content" -> AgentCoreResourcePermission.ReadContent
                "edit_content" -> AgentCoreResourcePermission.EditContent
                "delete" -> AgentCoreResourcePermission.Delete
                "manage_sharing" -> AgentCoreResourcePermission.ManageSharing
                else -> null
            }
        }.toSet()
        return AgentCoreResourceGrant(
            grantId = grantId,
            resourceKind = kind,
            resourceId = resourceId,
            principal = AgentCoreResourcePrincipal(principalKind, principalId),
            permissions = mappedPermissions,
            hostId = hostId,
            resourceRevision = resourceRevision,
            contentDigest = contentDigest,
            expiresAtEpochMs = expiresAtEpochMs,
        )
    }

    private fun stableResourceId(kind: String, value: String): String =
        UUID.nameUUIDFromBytes("$kind:$value".encodeToByteArray()).toString().lowercase()

    private fun sha256(value: String): String = MessageDigest.getInstance("SHA-256")
        .digest(value.encodeToByteArray())
        .joinToString("") { byte -> "%02x".format(byte) }
}

internal fun deleteIntelligenceEntry(
    profile: ChatMemoryProfile,
    kind: IntelligenceEntryKind,
    index: Int,
    expectedValue: String? = null,
): ChatMemoryProfile {
    val currentEntries = when (kind) {
        IntelligenceEntryKind.Preference -> profile.userPreferences
        IntelligenceEntryKind.Memory -> profile.longTermMemory
    }
    if (expectedValue != null && currentEntries.getOrNull(index) != expectedValue) {
        throw IllegalStateException("The selected entry changed; reload before deleting")
    }
    return when (kind) {
        IntelligenceEntryKind.Preference -> profile.copy(
            userPreferences = profile.userPreferences.filterIndexed { itemIndex, _ -> itemIndex != index }
        )
        IntelligenceEntryKind.Memory -> profile.copy(
            longTermMemory = profile.longTermMemory.filterIndexed { itemIndex, _ -> itemIndex != index }
        )
    }
}

internal suspend fun applyMemoryMutation(
    uiState: MutableStateFlow<IntelligenceUiState>,
    saveMutex: Mutex,
    save: suspend (ChatMemoryProfile) -> Unit,
    onCommitted: () -> Unit = {},
    transform: (ChatMemoryProfile) -> ChatMemoryProfile,
) {
    saveMutex.withLock {
        var committed = false
        try {
            val currentState = uiState.value
            if (currentState.isLoadingProfile || currentState.profileLoadError != null) return@withLock
            val draft = transform(currentState.profile)
            save(draft)
            uiState.update { latest ->
                latest.copy(saveRevision = latest.saveRevision + 1)
            }
            committed = true
        } catch (error: Exception) {
            if (error is kotlinx.coroutines.CancellationException) throw error
            uiState.update { it.copy(errorMessage = error.localizedMessage ?: error.javaClass.simpleName) }
        } finally {
            uiState.update { it.copy(isSaving = false) }
        }
        if (committed) onCommitted()
    }
}
