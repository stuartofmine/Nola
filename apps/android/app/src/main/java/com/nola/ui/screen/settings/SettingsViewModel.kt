package com.nola.ui.screen.settings

import com.nola.R
import com.nola.core.NolaJson
import com.nola.core.str
import com.nola.data.remote.dto.BotConversationReceipt
import com.nola.data.remote.dto.BotSummaryDto
import com.nola.data.remote.dto.HOST_PERMISSION_PROTOCOL_VERSION
import com.nola.data.repository.ConversationRepository
import com.nola.domain.model.ExecutionHostBinding
import com.nola.ui.components.BotEditorStrings
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.isActive
import kotlinx.coroutines.ensureActive
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.jsonObject
import android.app.ActivityManager
import android.content.Context
import com.nola.data.local.AndroidApplicationRuntime
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import com.nola.data.local.datastore.MemoryProfileDataStore
import com.nola.data.local.datastore.ModelParametersStore
import com.nola.data.local.datastore.PreferenceDataStore
import com.nola.data.remote.api.WebHostApiService
import com.nola.domain.model.ChatMemoryProfile
import dagger.hilt.android.lifecycle.HiltViewModel
import dagger.hilt.android.qualifiers.ApplicationContext
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import java.io.File
import java.io.FileOutputStream
import java.util.Date
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import javax.inject.Inject

data class MobileBotRecord(val bot: BotSummaryDto, val hostId: String? = null) {
    val key: String get() = if (hostId == null) "device:" + bot.id else "host:$hostId:" + bot.id
}

data class SettingsUiState(
    val isLoading: Boolean = true,
    val loadFailed: Boolean = false,
    val clientUuid: String = "",
    val localDataSizeBytes: Long? = null,
    val isExportingData: Boolean = false,
    val exportedArchiveFile: File? = null,
    val exportErrorMessage: String? = null,
    val securityPolicy: AndroidSecurityPolicyState? = null,
    val securityPolicyLoading: Boolean = false,
    val securityPolicyError: String? = null,
    val bots: List<MobileBotRecord> = emptyList(),
    val botsLoading: Boolean = false,
    val botsError: String? = null,
    val startingBotKey: String? = null,
    val deletingBotKey: String? = null,
)

@HiltViewModel
class SettingsViewModel @Inject constructor(
    @ApplicationContext private val context: Context,
    private val prefs: PreferenceDataStore,
    private val memoryProfileDataStore: MemoryProfileDataStore,
    private val modelParametersStore: ModelParametersStore,
    private val runtime: AndroidApplicationRuntime,
    private val webHostApi: WebHostApiService,
    private val conversationRepo: ConversationRepository,
) : ViewModel() {

    val appearance = prefs.appearance
    val readingFont = prefs.readingFont
    val uiFont = prefs.uiFont
    val fontScale = prefs.fontScale

    fun setAppearance(value: com.nola.data.local.datastore.AppearancePreference) {
        viewModelScope.launch { prefs.setAppearance(value) }
    }

    fun setReadingFont(value: com.nola.data.local.datastore.ReadingFontPreference) {
        viewModelScope.launch { prefs.setReadingFont(value) }
    }

    fun setUiFont(value: com.nola.data.local.datastore.ReadingFontPreference) {
        viewModelScope.launch { prefs.setUiFont(value) }
    }

    fun setFontScale(value: com.nola.data.local.datastore.FontScalePreference) {
        viewModelScope.launch { prefs.setFontScale(value) }
    }

    private val _uiState = MutableStateFlow(SettingsUiState())
    val uiState: StateFlow<SettingsUiState> = _uiState.asStateFlow()
    private val securityPolicyMutex = Mutex()

    init {
        refresh()
    }

    fun refresh() {
        viewModelScope.launch {
            _uiState.update { it.copy(isLoading = true, loadFailed = false) }
            runCatching {
                val clientUuid = prefs.getOrCreateClientUuid()
                val dataSize = withContext(Dispatchers.IO) { localDataSizeBytes() }
                clientUuid to dataSize
            }.onSuccess { (clientUuid, size) ->
                _uiState.update {
                    it.copy(isLoading = false, loadFailed = false, clientUuid = clientUuid, localDataSizeBytes = size)
                }
            }.onFailure { error ->
                if (error is kotlinx.coroutines.CancellationException) throw error
                _uiState.update { it.copy(isLoading = false, loadFailed = true) }
            }
        }
    }

    fun localDataSizeBytes(): Long {
        val privateRoots = setOf(context.dataDir, context.createDeviceProtectedStorageContext().dataDir)
        return privateRoots.sumOf { root ->
            root.walkTopDown().onEnter { !java.nio.file.Files.isSymbolicLink(it.toPath()) }
                .filter { it.isFile && !java.nio.file.Files.isSymbolicLink(it.toPath()) }.sumOf { it.length() }
        }
    }

    suspend fun createExportArchive(): File = withContext(Dispatchers.IO) {
        val exportDir = File(context.cacheDir, "export").apply { mkdirs() }
        val now = System.currentTimeMillis()
        exportDir.listFiles()?.filter {
            it.isFile && it.extension == "zip" && now - it.lastModified() > 24 * 60 * 60 * 1000L
        }?.forEach { it.delete() }
        val exportFile = File.createTempFile("nola_export_", ".zip", exportDir)
        try {
            ZipOutputStream(FileOutputStream(exportFile).buffered()).use { zip ->
                writeConversationDocuments(zip, runtime)
                val json = NolaJson.PrettyDefaults
                addTextEntry(zip, "manifest.json", """{"format":"nola.android.personal-export","version":2,"transcripts":"markdown"}""")
                val profile = memoryProfileDataStore.getSnapshot()
                addTextEntry(zip, "profile/memory.json", json.encodeToString(exportableProfile(profile)))
                addTextEntry(zip, "settings/model_parameters.json", json.encodeToString(modelParametersStore.exportSnapshot()))
                val preferences = buildJsonObject {
                    put("auto_compact_percent", memoryProfileDataStore.autoCompactTriggerPercent.first())
                    put("agent_mode_enabled", prefs.isAgentModeEnabled.first())
                    put("permission_profile", prefs.agentPermissionMode.first().wireValue)
                    put("hybrid_device_tools_enabled", prefs.hybridDeviceToolsEnabled.first())
                    put("hybrid_device_capabilities", JsonArray(prefs.hybridDeviceCapabilities.first().sorted().map(::JsonPrimitive)))
                }
                addTextEntry(zip, "settings/preferences.json", json.encodeToString(preferences))
                addTextEntry(zip, "README.txt", """
                    Nola Android personal export
                    created_at=${Date()}
                    format=nola.android.personal-export
                    format_version=2
                    conversations/*.md contains user and assistant text. Markdown can be opened in a text editor or added to the document library.
                    profile/memory.json contains memories, preferences, user documents and skills.
                    settings/ contains model parameters and local agent preferences.
                    Connection details, tool inputs and outputs, credentials and raw databases are excluded.
                    User text is preserved as entered and may include private information.
                """.trimIndent() + "\n")
            }
            exportFile
        } catch (error: Throwable) {
            exportFile.delete()
            throw error
        }
    }

    fun startExportArchive() {
        if (_uiState.value.isExportingData) return
        _uiState.update { it.copy(isExportingData = true, exportedArchiveFile = null, exportErrorMessage = null) }
        viewModelScope.launch {
            try {
                val exportFile = createExportArchive()
                _uiState.update {
                    it.copy(
                        isExportingData = false,
                        exportedArchiveFile = exportFile,
                        exportErrorMessage = null,
                    )
                }
            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                _uiState.update { it.copy(isExportingData = false) }
                throw cancelled
            } catch (e: Exception) {
                _uiState.update {
                    it.copy(
                        isExportingData = false,
                        exportErrorMessage = e.message ?: "",
                    )
                }
            }
        }
    }

    fun consumeExportResult() {
        _uiState.update { it.copy(exportedArchiveFile = null, exportErrorMessage = null) }
    }

    fun clearAllData(): Boolean {
        // Android stops the process and clears all private stores together,
        // including the live Core database, credentials and WorkManager state.
        return context.getSystemService(ActivityManager::class.java).clearApplicationUserData()
    }

    fun refreshSecurityPolicy() {
        submitSecurityPolicy(refresh = true) { loadSecurityPolicy() }
    }

    fun applySecurityPolicyPatch(patch: JsonObject) {
        submitSecurityPolicy { patchSecurityPolicy(patch) }
    }

    fun applySecurityPolicyPrefixEdit(edit: (List<String>) -> List<String>) {
        submitSecurityPolicy {
            val currentPrefixes = _uiState.value.securityPolicy?.bashPrefixes.orEmpty()
            val prefixes = edit(currentPrefixes)
            patchSecurityPolicy(buildJsonObject { put("bash_prefixes", JsonArray(prefixes.map(::JsonPrimitive))) })
        }
    }

    fun applyRevokeSecurityPolicyRule(ruleId: String?) {
        submitSecurityPolicy { revokeSecurityPolicyRule(ruleId) }
    }

    private fun submitSecurityPolicy(
        refresh: Boolean = false,
        command: suspend () -> Result<AndroidSecurityPolicyState>,
    ) {
        viewModelScope.launch {
            securityPolicyMutex.withLock {
                val existing = _uiState.value.securityPolicy
                if (!refresh && (existing == null || existing.usingLocalFallback)) return@withLock
                val showSpinner = existing == null
                if (showSpinner) {
                    _uiState.update { it.copy(securityPolicyLoading = true) }
                }
                try {
                    command().onSuccess { loaded ->
                        _uiState.update {
                            it.copy(
                                securityPolicy = loaded,
                                securityPolicyLoading = false,
                                securityPolicyError = null,
                            )
                        }
                    }.onFailure { failure ->
                        val fallbackPolicy = if (refresh) {
                            _uiState.value.securityPolicy ?: AndroidSecurityPolicyState.localFallback()
                        } else {
                            loadSecurityPolicy().getOrElse {
                                _uiState.value.securityPolicy ?: AndroidSecurityPolicyState.localFallback()
                            }
                        }
                        _uiState.update {
                            it.copy(
                                securityPolicy = fallbackPolicy,
                                securityPolicyLoading = false,
                                securityPolicyError = failure.localizedMessage ?: failure::class.java.simpleName,
                            )
                        }
                    }
                } finally {
                    if (showSpinner) {
                        _uiState.update { it.copy(securityPolicyLoading = false) }
                    }
                }
            }
        }
    }

    private var botLoad: Job? = null
    private val pendingHostBots = mutableMapOf<String, BotConversationReceipt>()

    private fun decodeBotList(payload: JsonObject, hostId: String? = null): List<MobileBotRecord> =
        NolaJson.Default.decodeFromJsonElement<List<BotSummaryDto>>(payload.getValue("bots"))
            .map { MobileBotRecord(it, hostId) }

    fun loadBots() {
        botLoad?.cancel()
        botLoad = viewModelScope.launch {
            _uiState.update { it.copy(botsLoading = true, botsError = null) }
            val local = try {
                withContext(Dispatchers.IO) {
                    decodeBotList(runtime.executeQuery(buildJsonObject { put("type", "bots_list") }).jsonObject)
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                _uiState.update { it.copy(botsError = BotEditorStrings(context)("loadFailed")) }
                emptyList()
            }
            ensureActive()
            // Local bots are ready immediately; do not keep spinner blocking or spam top-level errors if Host is offline.
            _uiState.update { it.copy(bots = local, botsLoading = false) }
            try {
                val host = prefs.pairedWebHost() ?: return@launch
                val remote = withContext(Dispatchers.IO) {
                    decodeBotList(webHostApi.v2ListBots(host.address, host.token, host.pin), host.identity)
                }
                ensureActive()
                if (prefs.pairedWebHost()?.identity == host.identity) {
                    _uiState.update { it.copy(bots = local + remote) }
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                // Paired Host is offline; keep local bots usable without spamming an error banner.
            } finally {
                if (isActive) _uiState.update { it.copy(botsLoading = false) }
            }
        }
    }

    fun deleteBot(record: MobileBotRecord) {
        val state = _uiState.value
        if (record.hostId != null || state.deletingBotKey != null || state.startingBotKey != null) return
        _uiState.update { it.copy(deletingBotKey = record.key, botsError = null) }
        viewModelScope.launch {
            try {
                withContext(Dispatchers.IO) {
                    runtime.execute(buildJsonObject { put("type", "bot_delete"); put("id", record.bot.id) })
                }
                loadBots()
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                _uiState.update { it.copy(botsError = BotEditorStrings(context)("removeFailed")) }
            } finally {
                _uiState.update { it.copy(deletingBotKey = null) }
            }
        }
    }

    private class HostChanged(val messageId: Int) : IllegalStateException()

    private suspend fun startHostBot(record: MobileBotRecord): String {
        val host = prefs.pairedWebHost()?.takeIf { it.identity == record.hostId }
            ?: throw HostChanged(R.string.chat_error_host_identity_changed)
        val identity = webHostApi.getAgentSettings(host.address, host.token, host.pin, modelsOnly = true).hostIdentity
        if (identity?.id != host.identity) throw HostChanged(R.string.chat_error_host_identity_changed)
        if (identity.permissionProtocolVersion != HOST_PERMISSION_PROTOCOL_VERSION) {
            throw HostChanged(R.string.chat_error_host_permission_protocol)
        }
        suspend fun checkPairing() {
            val current = prefs.pairedWebHost()
            if (current?.identity != host.identity || current.address != host.address || current.pin != host.pin) {
                throw HostChanged(R.string.chat_error_host_identity_changed)
            }
        }
        checkPairing()
        val receipt = pendingHostBots[record.key]
            ?: webHostApi.v2CreateBotConversation(host.address, host.token, record.bot.id, host.pin)
                .also { pendingHostBots[record.key] = it }
        checkPairing()
        val binding = ExecutionHostBinding(host.address, host.pin.takeIf(String::isNotBlank))
        val conversation = conversationRepo.attachHostBot(
            host.identity, binding, receipt, modelParametersStore.loadParameters("web-host"),
        )
        checkPairing()
        pendingHostBots.remove(record.key)
        return conversation.id
    }

    fun startBotConversation(record: MobileBotRecord, onOpened: (String) -> Unit) {
        val state = _uiState.value
        if (state.startingBotKey != null || state.deletingBotKey != null ||
            state.bots.none { it.key == record.key && it.bot.enabled }) return
        _uiState.update { it.copy(startingBotKey = record.key, botsError = null) }
        viewModelScope.launch {
            try {
                val id = if (record.hostId != null) startHostBot(record) else withContext(Dispatchers.IO) {
                    val response = runtime.execute(buildJsonObject {
                        put("type", "bot_conversation_create")
                        put("bot_id", record.bot.id)
                    }).jsonObject
                    checkNotNull(response.str("conversation_id")?.takeIf(String::isNotBlank))
                }
                onOpened(id)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                val message = when {
                    failure is HostChanged -> context.getString(failure.messageId)
                    record.key in pendingHostBots -> BotEditorStrings(context)("attachFailed")
                    record.hostId != null && failure is java.io.IOException -> context.getString(R.string.models_error_host_unreachable)
                    else -> BotEditorStrings(context)("createFailed")
                }
                _uiState.update { it.copy(botsError = message) }
            } finally {
                _uiState.update { it.copy(startingBotKey = null) }
            }
        }
    }

    suspend fun loadSecurityPolicy(): Result<AndroidSecurityPolicyState> = withContext(Dispatchers.IO) {
        try {
            val response = runtime.executeQuery(buildJsonObject { put("type", "security_policy_get") })
            val decoded = AndroidSecurityPolicyCodec.decode(response)
                ?: error(context.getString(com.nola.R.string.settings_invalid_security_policy_response))
            Result.success(decoded)
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            Result.failure(error)
        }
    }

    suspend fun patchSecurityPolicy(patch: JsonObject): Result<AndroidSecurityPolicyState> = withContext(Dispatchers.IO) {
        try {
            val response = runtime.execute(AndroidSecurityPolicyCodec.patchCommand(patch))
            val decoded = AndroidSecurityPolicyCodec.decode(response)
                ?: error(context.getString(com.nola.R.string.settings_invalid_security_policy_response))
            Result.success(decoded)
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            Result.failure(error)
        }
    }

    suspend fun revokeSecurityPolicyRule(ruleId: String?): Result<AndroidSecurityPolicyState> = withContext(Dispatchers.IO) {
        try {
            val response = runtime.execute(AndroidSecurityPolicyCodec.revokeRuleCommand(ruleId))
            val decoded = AndroidSecurityPolicyCodec.decode(response)
                ?: error(context.getString(com.nola.R.string.settings_invalid_security_policy_response))
            Result.success(decoded)
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            Result.failure(error)
        }
    }

    private fun addTextEntry(zip: ZipOutputStream, entryName: String, content: String) {
        zip.putNextEntry(ZipEntry(entryName))
        zip.write(content.toByteArray(Charsets.UTF_8))
        zip.closeEntry()
    }
}

/** Export text the user authored, without serializing connection configuration or authority records. */
internal fun exportableProfile(profile: ChatMemoryProfile): ChatMemoryProfile = ChatMemoryProfile(
    longTermMemory = profile.longTermMemory,
    userPreferences = profile.userPreferences,
    uploadedSkills = profile.uploadedSkills.map { it.copy(accessGrants = emptyList(), accessOwnerId = null) },
    uploadedDocuments = profile.uploadedDocuments.map { it.copy(accessGrants = emptyList(), accessOwnerId = null) },
)
