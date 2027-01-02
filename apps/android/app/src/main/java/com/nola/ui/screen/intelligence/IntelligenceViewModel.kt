package com.nola.ui.screen.intelligence

import android.net.Uri
import android.content.Context
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import com.nola.R
import com.nola.core.*
import com.nola.data.local.AndroidApplicationRuntime
import com.nola.data.local.datastore.MemoryProfileDataStore
import com.nola.data.local.datastore.PreferenceDataStore
import com.nola.data.local.datastore.isProfileEntry
import com.nola.data.remote.api.*
import com.nola.domain.model.*
import com.nola.ui.components.McpContact
import com.nola.ui.screen.models.isRelayLogicalOrigin
import dagger.hilt.android.lifecycle.HiltViewModel
import dagger.hilt.android.qualifiers.ApplicationContext
import java.security.MessageDigest
import java.util.UUID
import javax.inject.Inject
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.*
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.json.jsonPrimitive

enum class IntelligenceEntryKind { Preference, Memory }

data class GitHubSkillSheetState(
    val isSearching: Boolean = false, val isInstalling: Boolean = false, val installingSource: String? = null,
    val results: List<GitHubSkillSearchItem> = emptyList(), val hasSearched: Boolean = false,
    val errorMessage: String? = null, val installedMessage: String? = null,
)

data class IntelligenceUiState(
    val profile: ChatMemoryProfile = ChatMemoryProfile(),
    val isSaving: Boolean = false, val openingPlugins: Boolean = false, val isLoadingProfile: Boolean = true,
    val hasLoadedProfile: Boolean = false, val profileLoadError: String? = null, val errorMessage: String? = null,
    val saveRevision: Long = 0, val rejectedMcpDraft: Pair<String, Long?>? = null,
    val skillAccess: List<AndroidManagedResourceAccessProjection> = emptyList(),
    val mcpAccess: List<AndroidManagedResourceAccessProjection> = emptyList(),
    val gitHubSkillState: GitHubSkillSheetState = GitHubSkillSheetState(),
    val mcpContact: McpContact? = null,
)

private val PRINCIPAL_KINDS = mapOf(
    "local_user" to AgentCoreResourcePrincipalKind.LocalUser, "account" to AgentCoreResourcePrincipalKind.Account,
    "device" to AgentCoreResourcePrincipalKind.Device, "group" to AgentCoreResourcePrincipalKind.Group,
    "anyone" to AgentCoreResourcePrincipalKind.Anyone,
)
private val RESOURCE_PERMISSIONS = mapOf(
    "read_metadata" to AgentCoreResourcePermission.ReadMetadata, "read_content" to AgentCoreResourcePermission.ReadContent,
    "edit_content" to AgentCoreResourcePermission.EditContent, "delete" to AgentCoreResourcePermission.Delete,
    "manage_sharing" to AgentCoreResourcePermission.ManageSharing,
)

@HiltViewModel
class IntelligenceViewModel @Inject constructor(
    private val memoryProfileDataStore: MemoryProfileDataStore,
    @ApplicationContext private val context: Context,
    private val prefs: PreferenceDataStore,
    private val webHostApi: WebHostApiService,
) : ViewModel() {
    // Access projections belong to the current profile and principal. Do not
    // replay a previous screen's content while those permissions are loading.
    private val _uiState = MutableStateFlow(IntelligenceUiState())
    val uiState = _uiState.asStateFlow()
    private val saveMutex = Mutex()
    private var profileJob: Job? = null

    init { reloadProfile() }
    val pluginHostAddress = prefs.webHostBaseUrl

    private fun updateGitHubState(transform: GitHubSkillSheetState.() -> GitHubSkillSheetState) =
        _uiState.update { it.copy(gitHubSkillState = it.gitHubSkillState.transform()) }
    private fun Throwable.displayMessage(): String = localizedMessage ?: javaClass.simpleName
    private fun canMutate(): Boolean = _uiState.value.let { !it.isSaving && !it.isLoadingProfile && it.profileLoadError == null }

    fun openPlugins(address: String, connect: () -> Unit, open: (String) -> Unit) {
        if (_uiState.value.openingPlugins) return
        _uiState.update { it.copy(openingPlugins = true) }
        viewModelScope.launch {
            try {
                val host = prefs.pairedWebHost() ?: run { connect(); return@launch }
                val changed = { context.getString(R.string.harness_changed) }
                if (isRelayLogicalOrigin(host.address)) {
                    _uiState.update { it.copy(errorMessage = context.getString(R.string.models_host_relay_manage)) }
                    return@launch
                }
                check(address == host.address, changed)
                check(webHostApi.getAgentSettings(host.address, host.token, host.pin).hostIdentity?.id == host.identity, changed)
                val url = webHostApi.requestWebManagementUrl(host.address, host.token, "/capabilities?tab=plugins", host.pin)
                val cur = prefs.pairedWebHost()
                check(cur != null && cur.address == host.address && cur.identity == host.identity && cur.token == host.token && cur.pin == host.pin, changed)
                open(url)
            } catch (c: CancellationException) { throw c }
            catch (e: Exception) { _uiState.update { it.copy(errorMessage = e.displayMessage()) } }
            finally { _uiState.update { it.copy(openingPlugins = false) } }
        }
    }

    fun reloadProfile() {
        profileJob?.cancel()
        _uiState.update { it.copy(isLoadingProfile = !it.hasLoadedProfile, profileLoadError = null) }
        profileJob = viewModelScope.launch {
            try {
                memoryProfileDataStore.profile.collect { profile ->
                    val pid = memoryProfileDataStore.getOrCreateResourcePrincipalId()
                    val (skills, mcps) = withContext(Dispatchers.IO) {
                        profile.uploadedSkills.map { AndroidManagedResourceAccess.project(it, pid) } to
                            profile.mcpServers.map { AndroidManagedResourceAccess.project(it, pid) }
                    }
                    _uiState.update {
                        it.copy(profile = profile, isLoadingProfile = false, hasLoadedProfile = true, profileLoadError = null, skillAccess = skills, mcpAccess = mcps)
                    }
                }
            } catch (c: CancellationException) { throw c }
            catch (e: Exception) { _uiState.update { it.copy(isLoadingProfile = false, profileLoadError = e.displayMessage()) } }
        }
    }

    fun saveEntry(
        kind: IntelligenceEntryKind, index: Int?, value: String,
        expectedId: String? = null, expectedValue: String? = null, expectedUpdatedAt: Long? = null, onCommitted: () -> Unit = {},
    ) {
        val normalized = value.trim()
        if (normalized.isEmpty()) return
        mutateMemory(onCommitted) { profile ->
            val pref = kind == IntelligenceEntryKind.Preference
            val entries = if (pref) profile.userPreferences else profile.longTermMemory
            val orig = index?.let { profile.entryRecord(kind, it) }
            if (index != null) {
                check(profile.matchesEntry(kind, index, expectedId, expectedValue, expectedUpdatedAt)) {
                    context.getString(R.string.ui_edit_review_version)
                }
            }
            check(entries.indices.none { it != index && entries[it].trim() == normalized }) { context.getString(R.string.memory_entry_duplicate) }
            val updated = entries.toMutableList().apply { if (index == null) add(normalized) else this[index] = normalized }
            profile.copy(
                userPreferences = if (pref) updated else profile.userPreferences,
                longTermMemory = if (pref) profile.longTermMemory else updated,
                memoryRecords = profile.memoryRecords.map { r ->
                    if (r !== orig || normalized == r.content) r else r.copy(
                        content = normalized, updatedAt = System.currentTimeMillis(), contentHash = null,
                        provenanceKind = "explicit_user", sourceReference = "profile://android",
                    )
                },
            )
        }
    }

    fun deleteEntry(kind: IntelligenceEntryKind, index: Int, expectedId: String?, expectedValue: String, expectedUpdatedAt: Long?) =
        mutateMemory { profile ->
            check(profile.matchesEntry(kind, index, expectedId, expectedValue, expectedUpdatedAt)) {
                context.getString(R.string.ui_entry_changed)
            }
            val preference = kind == IntelligenceEntryKind.Preference
            val entries = if (preference) profile.userPreferences else profile.longTermMemory
            val remaining = entries.filterIndexed { i, _ -> i != index }
            val removed = profile.entryRecord(kind, index)
            profile.copy(
                userPreferences = if (preference) remaining else profile.userPreferences,
                longTermMemory = if (preference) profile.longTermMemory else remaining,
                memoryRecords = profile.memoryRecords.filterNot { it === removed },
            )
        }

    fun openSkill(skill: UploadedContent, onLoaded: (UploadedContent, AndroidApplicationRuntime.SkillEditorSnapshot) -> Unit) =
        mutateMcp(recordSave = false) { pid ->
            requireAccess(skill, pid, AgentCoreResourcePermission.ReadContent)
            val snap = memoryProfileDataStore.skillEditor(requireNotNull(skill.resourceId))
            val r = snap.record
            onLoaded(skill.copy(
                name = r.getValue("display_name").jsonPrimitive.content, description = r.getValue("summary").jsonPrimitive.content,
                canonicalSkillRecord = r, canonicalRevision = snap.revision,
                content = r.getValue("instructions_text").jsonPrimitive.content, enabled = r.getValue("enabled").jsonPrimitive.content.toBooleanStrict(),
            ), snap)
        }

    fun saveSkill(original: UploadedContent, snapshot: AndroidApplicationRuntime.SkillEditorSnapshot?, name: String, description: String, content: String, onCommitted: () -> Unit) {
        val nName = name.trim(); val nContent = content.trim()
        if (nName.isEmpty() || nContent.isEmpty()) return
        mutateMcp(onCommitted = onCommitted) { pid ->
            if (snapshot != null) requireAccess(original, pid, AgentCoreResourcePermission.EditContent)
            memoryProfileDataStore.saveSkill(snapshot, original.copy(name = nName, description = description.trim(), content = nContent))
        }
    }

    fun setSkillEnabled(skill: UploadedContent, enabled: Boolean) = mutateMcp(recordSave = false) { pid ->
        requireAccess(skill, pid, AgentCoreResourcePermission.EditContent)
        memoryProfileDataStore.setSkillEnabled(memoryProfileDataStore.skillEditor(skill), enabled)
    }

    fun resetSkill(skill: UploadedContent, snapshot: AndroidApplicationRuntime.SkillEditorSnapshot, onCommitted: () -> Unit) = mutateMcp(onCommitted = onCommitted) { pid ->
        requireAccess(skill, pid, AgentCoreResourcePermission.EditContent)
        memoryProfileDataStore.resetSkill(snapshot)
    }

    fun restoreBuiltInSkills() = mutateMcp(recordSave = false) { memoryProfileDataStore.restoreBuiltInSkills() }

    fun deleteSkill(skill: UploadedContent, snapshot: AndroidApplicationRuntime.SkillEditorSnapshot) = mutateMcp { pid ->
        requireAccess(skill, pid, AgentCoreResourcePermission.Delete)
        memoryProfileDataStore.deleteSkill(snapshot)
    }

    fun saveMcpServer(original: McpServerConfig?, name: String, url: String, onCommitted: () -> Unit = {}) {
        val nName = name.trim(); val nUrl = url.trim()
        if (nName.isEmpty() || nUrl.isEmpty()) return
        mutateMcp(onCommitted = onCommitted, mcpDraft = original) { pid ->
            if (original != null) requireAccess(original, pid, AgentCoreResourcePermission.EditContent)
            memoryProfileDataStore.saveMcpServer(original, (original ?: McpServerConfig(name = nName, url = nUrl)).copy(
                name = nName, url = nUrl,
                resourceId = original?.resourceId ?: UUID.randomUUID().toString().lowercase(),
                accessOwnerId = original?.accessOwnerId ?: pid,
                accessRevision = AndroidManagedResourceAccess.nextRevision(original?.accessRevision ?: 0),
            ))
        }
    }

    fun setMcpEnabled(original: McpServerConfig, enabled: Boolean) = mutateMcp(recordSave = false) { pid ->
        requireAccess(original, pid, AgentCoreResourcePermission.EditContent)
        memoryProfileDataStore.saveMcpServer(original, original.copy(enabled = enabled, accessRevision = AndroidManagedResourceAccess.nextRevision(original.accessRevision)))
    }

    fun deleteMcpServer(original: McpServerConfig) = mutateMcp { pid ->
        requireAccess(original, pid, AgentCoreResourcePermission.Delete)
        memoryProfileDataStore.deleteMcpServer(original)
    }

    private var mcpJob: Job? = null
    private fun contactMcp(started: McpContact, act: suspend () -> Unit) {
        mcpJob?.cancel()
        _uiState.update { it.copy(mcpContact = started) }
        mcpJob = viewModelScope.launch {
            try { act() } catch (c: CancellationException) { throw c }
            catch (e: Exception) { _uiState.update { it.copy(mcpContact = McpContact(started.serverId, failure = e.displayMessage())) } }
        }
    }

    fun checkMcp(server: McpServerConfig) = contactMcp(McpContact(server.serverId, checkedBefore = server.checkedAtMs)) {
        memoryProfileDataStore.checkMcpServer(server.serverId)
        // Longer than Core waits for a server.
        delay(90_000)
        _uiState.update { it.copy(mcpContact = null) }
    }

    fun signInMcp(server: McpServerConfig, open: (Uri) -> Unit) = contactMcp(McpContact(server.serverId, opening = true)) {
        val address = Uri.parse(memoryProfileDataStore.startMcpSignIn(server.serverId))
        require(address.scheme == "https" || address.scheme == "http")
        open(address)
        _uiState.update { it.copy(mcpContact = McpContact(server.serverId, inBrowser = true)) }
    }

    fun signOutMcp(server: McpServerConfig) = contactMcp(McpContact(server.serverId)) { memoryProfileDataStore.signOutMcpServer(server.serverId) }

    private fun mutateMcp(recordSave: Boolean = true, mcpDraft: McpServerConfig? = null, onCommitted: () -> Unit = {}, operation: suspend (String) -> Unit) {
        if (!canMutate()) return
        _uiState.update { it.copy(isSaving = true, errorMessage = null) }
        viewModelScope.launch {
            saveMutex.withLock {
                _uiState.update { it.copy(isSaving = true, errorMessage = null) }
                var committed = false
                try {
                    operation(memoryProfileDataStore.getOrCreateResourcePrincipalId())
                    if (recordSave) _uiState.update { it.copy(saveRevision = it.saveRevision + 1) }
                    committed = true
                } catch (c: CancellationException) { throw c }
                catch (e: Exception) {
                    if (e is AndroidApplicationRuntime.RejectedMutation && e.code == "mcp_revision_conflict") {
                        _uiState.update {
                            it.copy(errorMessage = context.getString(R.string.ui_edit_review_version), rejectedMcpDraft = mcpDraft?.let { d -> d.serverId to d.canonicalRevision })
                        }
                        reloadProfile()
                    } else _uiState.update { it.copy(errorMessage = e.displayMessage()) }
                } finally { _uiState.update { it.copy(isSaving = false) } }
                if (committed) onCommitted()
            }
        }
    }

    fun reportStaleEditor() { _uiState.update { it.copy(errorMessage = context.getString(R.string.ui_edit_review_version)) } }
    fun clearError() { _uiState.update { it.copy(errorMessage = null, rejectedMcpDraft = null) } }
    fun clearGitHubSkillState() { _uiState.update { it.copy(gitHubSkillState = GitHubSkillSheetState()) } }

    fun searchGitHubSkills(query: String, limit: Int = 10) {
        val trimmed = query.trim()
        if (trimmed.isEmpty()) { updateGitHubState { copy(errorMessage = context.getString(R.string.skill_github_search_empty_query)) }; return }
        if (_uiState.value.gitHubSkillState.isSearching) return
        updateGitHubState { copy(isSearching = true, errorMessage = null, installedMessage = null) }
        viewModelScope.launch {
            try {
                val host = prefs.pairedWebHost()
                val items = if (host == null) parseGitHubSkillSearchResults(memoryProfileDataStore.searchGithubSkills(trimmed, limit))
                else webHostApi.searchGitHubSkills(host.address, host.token, trimmed, limit, host.pin)
                updateGitHubState { copy(isSearching = false, results = items, hasSearched = true, errorMessage = null) }
            } catch (c: CancellationException) { throw c }
            catch (e: Exception) { updateGitHubState { copy(isSearching = false, errorMessage = extractGitHubSkillErrorMessage(e.message) ?: e.displayMessage()) } }
        }
    }

    fun installGitHubSkill(source: String, skillPath: String? = null, onInstalled: (GitHubSkillInstallResult) -> Unit = {}) {
        val trimmed = source.trim()
        val path = skillPath?.trim()?.takeIf { it.isNotEmpty() }
        if (trimmed.isEmpty()) { updateGitHubState { copy(errorMessage = context.getString(R.string.skill_github_source_required)) }; return }
        if (_uiState.value.gitHubSkillState.isInstalling) return
        updateGitHubState { copy(isInstalling = true, installingSource = trimmed, errorMessage = null, installedMessage = null) }
        viewModelScope.launch {
            try {
                val host = prefs.pairedWebHost()
                val installed = if (host == null) parseGitHubSkillInstallResult(memoryProfileDataStore.installGithubSkill(trimmed, path))
                else webHostApi.installGitHubSkill(host.address, host.token, trimmed, path, host.pin)
                updateGitHubState {
                    copy(isInstalling = false, installingSource = null, errorMessage = null,
                        installedMessage = context.getString(R.string.skill_github_installed_success, installed.name.ifBlank { trimmed }))
                }
                reloadProfile(); onInstalled(installed)
            } catch (c: CancellationException) { throw c }
            catch (e: Exception) { updateGitHubState { copy(isInstalling = false, installingSource = null, errorMessage = extractGitHubSkillErrorMessage(e.message) ?: e.displayMessage()) } }
        }
    }

    private fun mutateMemory(onCommitted: () -> Unit = {}, transform: (ChatMemoryProfile) -> ChatMemoryProfile) {
        if (!canMutate()) return
        _uiState.update { it.copy(isSaving = true, errorMessage = null) }
        viewModelScope.launch { applyMemoryMutation(_uiState, saveMutex, memoryProfileDataStore::saveMemoryText, onCommitted, transform) }
    }

    private suspend fun requireAccess(skill: UploadedContent, pid: String, perm: AgentCoreResourcePermission) =
        requireAccess(AgentCoreResourceKind.Skill, skill.resourceId ?: stableResourceId("skill", skill.name),
            skill.accessOwnerId ?: pid, skill.accessRevision, skill.content, skill.accessGrants, pid, perm)

    private suspend fun requireAccess(server: McpServerConfig, pid: String, perm: AgentCoreResourcePermission) =
        requireAccess(AgentCoreResourceKind.McpServer, server.resourceId ?: stableResourceId("mcp", server.serverId),
            server.accessOwnerId ?: pid, server.accessRevision, "${server.name}\n${server.url}", server.accessGrants, pid, perm)

    private suspend fun requireAccess(
        kind: AgentCoreResourceKind, resourceId: String, ownerId: String, revision: Long,
        content: String, grants: List<ResourceAccessGrantRecord>, principalId: String, permission: AgentCoreResourcePermission,
    ) {
        val decision = withContext(Dispatchers.IO) {
            AgentCoreResourceAccess.evaluate(AgentCoreResourceAccessRequest(
                resource = AgentCoreManagedResourceIdentity(
                    kind = kind, resourceId = resourceId, owner = AgentCoreResourcePrincipal(AgentCoreResourcePrincipalKind.LocalUser, ownerId),
                    revision = revision.coerceAtLeast(1), contentDigest = "sha256:${sha256(content)}",
                ),
                actor = AgentCoreResourcePrincipal(AgentCoreResourcePrincipalKind.LocalUser, principalId),
                permission = permission,
                grants = grants.mapNotNull { g ->
                    PRINCIPAL_KINDS[g.principalKind]?.let { k ->
                        AgentCoreResourceGrant(g.grantId, kind, resourceId, AgentCoreResourcePrincipal(k, g.principalId),
                            g.permissions.mapNotNull(RESOURCE_PERMISSIONS::get).toSet(), g.hostId, g.resourceRevision, g.contentDigest, g.expiresAtEpochMs)
                    }
                },
            ))
        }
        if (decision?.allowed != true) throw SecurityException(context.getString(R.string.intelligence_resource_access_denied))
    }

    private fun stableResourceId(kind: String, value: String): String =
        UUID.nameUUIDFromBytes("$kind:$value".encodeToByteArray()).toString().lowercase()
    private fun sha256(value: String): String =
        MessageDigest.getInstance("SHA-256").digest(value.encodeToByteArray()).joinToString("") { "%02x".format(it) }
}

internal fun ChatMemoryProfile.matchesEntry(
    kind: IntelligenceEntryKind, index: Int, expectedId: String?, expectedValue: String?, expectedUpdatedAt: Long?,
): Boolean {
    val record = entryRecord(kind, index) ?: return false
    val entries = if (kind == IntelligenceEntryKind.Preference) userPreferences else longTermMemory
    return record.id == expectedId && record.updatedAt == expectedUpdatedAt &&
        record.content == expectedValue && entries.getOrNull(index) == expectedValue
}

internal suspend fun applyMemoryMutation(
    uiState: MutableStateFlow<IntelligenceUiState>, saveMutex: Mutex, save: suspend (ChatMemoryProfile) -> Unit,
    onCommitted: () -> Unit = {}, transform: (ChatMemoryProfile) -> ChatMemoryProfile,
) {
    saveMutex.withLock {
        var committed = false
        try {
            val state = uiState.value
            if (state.isLoadingProfile || state.profileLoadError != null) return@withLock
            save(transform(state.profile))
            uiState.update { it.copy(saveRevision = it.saveRevision + 1) }
            committed = true
        } catch (c: CancellationException) { throw c }
        catch (e: Exception) { uiState.update { it.copy(errorMessage = e.localizedMessage ?: e.javaClass.simpleName) } }
        finally { uiState.update { it.copy(isSaving = false) } }
        if (committed) onCommitted()
    }
}

internal fun ChatMemoryProfile.entryRecord(kind: IntelligenceEntryKind, index: Int) =
    memoryRecords.asSequence().filter { it.isProfileEntry(if (kind == IntelligenceEntryKind.Preference) "user_preferences" else "long_term") }.elementAtOrNull(index)
