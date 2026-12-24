package com.nola.ui.screen.settings

import com.nola.core.NolaJson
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

data class MobileBotRecord(
    val id: String,
    val name: String,
    val description: String = "",
    val avatarColor: String? = null,
    val avatarImage: String? = null,
    val tags: List<String> = emptyList(),
    val isFromHost: Boolean = false,
)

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
    val startingBotId: String? = null,
)

@HiltViewModel
class SettingsViewModel @Inject constructor(
    @ApplicationContext private val context: Context,
    private val prefs: PreferenceDataStore,
    private val memoryProfileDataStore: MemoryProfileDataStore,
    private val modelParametersStore: ModelParametersStore,
    private val runtime: AndroidApplicationRuntime,
    private val webHostApi: WebHostApiService,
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
                SettingsUiState(
                    isLoading = false,
                    clientUuid = clientUuid,
                    localDataSizeBytes = dataSize
                )
            }.onSuccess { loaded ->
                _uiState.update { current ->
                    loaded.copy(
                        isExportingData = current.isExportingData,
                        exportedArchiveFile = current.exportedArchiveFile,
                        exportErrorMessage = current.exportErrorMessage,
                        securityPolicy = current.securityPolicy,
                        securityPolicyLoading = current.securityPolicyLoading,
                        securityPolicyError = current.securityPolicyError,
                    )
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

    private fun decodeBotList(payload: JsonObject, fromHost: Boolean): List<MobileBotRecord> {
        val arr = payload["bots"] as? JsonArray ?: JsonArray(emptyList())
        return arr.mapNotNull { el ->
            val obj = el as? JsonObject ?: return@mapNotNull null
            val id = (obj["id"] as? JsonPrimitive)?.content?.takeIf { it.isNotBlank() } ?: return@mapNotNull null
            val name = (obj["name"] as? JsonPrimitive)?.content?.takeIf { it.isNotBlank() } ?: "Bot"
            val desc = (obj["description"] as? JsonPrimitive)?.content.orEmpty()
            val color = (obj["avatar_color"] as? JsonPrimitive)?.content?.takeIf { it.isNotBlank() }
            val img = (obj["avatar_image"] as? JsonPrimitive)?.content?.takeIf { it.isNotBlank() }
            val tags = (obj["tags"] as? JsonArray)?.mapNotNull { (it as? JsonPrimitive)?.content?.takeIf { t -> t.isNotBlank() } }.orEmpty()
            MobileBotRecord(id = id, name = name, description = desc, avatarColor = color, avatarImage = img, tags = tags, isFromHost = fromHost)
        }
    }

    fun loadBots() {
        viewModelScope.launch {
            _uiState.update { it.copy(botsLoading = true, botsError = null) }
            val result = withContext(Dispatchers.IO) {
                runCatching {
                    // 1. Always load on-device Bots (completely decoupled from Host).
                    val localPayload = runtime.executeQuery(buildJsonObject { put("type", "bots_list") }) as? JsonObject ?: buildJsonObject {}
                    val localList = decodeBotList(localPayload, fromHost = false)
                    // 2. Optionally append Host Bots if paired Host is reachable; uses canonical WebHostApiService
                    //    (HMAC auth + AES-GCM crypto + pinned TLS + Tailcat routing).
                    val host = prefs.pairedWebHost()
                    val hostList = if (host != null && host.address.isNotBlank() && host.token.isNotBlank()) {
                        runCatching {
                            val resp = webHostApi.v2ListBots(host.address, host.token, host.pin)
                            decodeBotList(resp, fromHost = true)
                        }.getOrDefault(emptyList())
                    } else emptyList()
                    localList + hostList
                }
            }
            result.onSuccess { list ->
                _uiState.update { it.copy(bots = list, botsLoading = false, botsError = null) }
            }.onFailure { err ->
                _uiState.update { it.copy(botsLoading = false, botsError = err.localizedMessage ?: err::class.java.simpleName) }
            }
        }
    }

    fun createBot(
        name: String,
        description: String,
        avatarColor: String,
        avatarImage: String?,
        tags: List<String>,
        onCreated: () -> Unit = {},
    ) {
        viewModelScope.launch {
            _uiState.update { it.copy(botsLoading = true, botsError = null) }
            val result = withContext(Dispatchers.IO) {
                runCatching {
                    // Always create on-device Bot directly via local core (decoupled from Host).
                    val bodyObj = buildJsonObject {
                        put("type", "bot_upsert")
                        put("name", name.trim())
                        put("description", description.trim())
                        put("avatar_color", avatarColor)
                        put("avatar_image", avatarImage.orEmpty())
                        put("mobile_accessible", true)
                        put("tags", JsonArray(tags.map(::JsonPrimitive)))
                    }
                    runtime.execute(bodyObj)
                }
            }
            result.onSuccess {
                onCreated()
                loadBots()
            }.onFailure { err ->
                _uiState.update { it.copy(botsLoading = false, botsError = err.localizedMessage ?: err::class.java.simpleName) }
            }
        }
    }

    fun startBotConversation(botId: String, onOpened: (String) -> Unit) {
        viewModelScope.launch {
            _uiState.update { it.copy(startingBotId = botId, botsError = null) }
            val isHostBot = _uiState.value.bots.firstOrNull { it.id == botId }?.isFromHost == true
            val result = withContext(Dispatchers.IO) {
                runCatching {
                    val host = if (isHostBot) prefs.pairedWebHost() else null
                    val payload: JsonObject = if (host != null && host.address.isNotBlank() && host.token.isNotBlank()) {
                        webHostApi.v2CreateBotConversation(host.address, host.token, botId, host.pin)
                    } else {
                        runtime.execute(buildJsonObject {
                            put("type", "bot_conversation_create")
                            put("bot_id", botId)
                        }) as? JsonObject ?: buildJsonObject {}
                    }
                    ((payload["conversation_id"] as? JsonPrimitive)?.content
                        ?: (payload["conversationId"] as? JsonPrimitive)?.content)
                        ?.takeIf { it.isNotBlank() }
                        ?: error("missing conversation_id")
                }
            }
            _uiState.update { it.copy(startingBotId = null) }
            result.onSuccess { convId ->
                onOpened(convId)
            }.onFailure { err ->
                _uiState.update { it.copy(botsError = err.localizedMessage ?: err::class.java.simpleName) }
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
