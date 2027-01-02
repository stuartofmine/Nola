package com.nola.ui.screen.settings

import com.nola.R
import com.nola.core.NolaJson
import com.nola.core.str
import com.nola.data.remote.dto.BotConversationReceipt
import com.nola.data.remote.dto.BotSummaryDto
import com.nola.data.remote.dto.HOST_PERMISSION_PROTOCOL_VERSION
import com.nola.data.repository.BotDirectory
import com.nola.data.repository.MobileBotRecord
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
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import javax.inject.Inject

data class SettingsUiState(
    val isLoading: Boolean = true,
    val loadFailed: Boolean = false,
    val clientUuid: String = "",
    val localDataSizeBytes: Long? = null,
    val isExportingData: Boolean = false,
    val exportedArchiveFile: File? = null,
    val exportErrorMessage: String? = null,
    val securityPolicy: SecurityPolicyState? = null,
    val securityPolicyFailed: Boolean = false,
    val bots: List<MobileBotRecord> = emptyList(),
    val botsLoading: Boolean = false,
    val botsError: String? = null,
    val startingBotKey: String? = null,
)

@HiltViewModel
class SettingsViewModel @Inject constructor(
    @ApplicationContext private val context: Context,
    private val prefs: PreferenceDataStore,
    private val memoryProfileDataStore: MemoryProfileDataStore,
    private val modelParametersStore: ModelParametersStore,
    private val runtime: AndroidApplicationRuntime,
    private val bots: BotDirectory,
) : ViewModel() {

    val appearance = prefs.appearance
    val readingFont = prefs.readingFont
    val uiFont = prefs.uiFont
    val fontScale = prefs.fontScale
    val autoCompactPercent = memoryProfileDataStore.autoCompactTriggerPercent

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

    fun setAutoCompactPercent(value: Int) {
        viewModelScope.launch { memoryProfileDataStore.saveAutoCompactTriggerPercent(value) }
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
                    runtime.defaultPermissionMode()?.let { put("permission_profile", it.wireValue) }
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

    fun loadSecurityPolicy() = securityPolicy(null)

    fun changeSecurityPolicy(key: String, value: JsonElement) = securityPolicy { changePolicy(key, value) }

    fun revokePermissionRule(ruleId: String?) = securityPolicy {
        buildJsonObject { put("type", "security_policy_revoke_rule"); ruleId?.let { put("rule_id", it) } }
    }

    private fun changePolicy(key: String, value: JsonElement) =
        buildJsonObject { put("type", "security_policy_patch"); put("input", buildJsonObject { put(key, value) }) }

    /** Core answers every one of these with all the settings, so the page shows what Core kept. */
    private fun securityPolicy(change: ((SecurityPolicyState) -> JsonObject)?) {
        val read = { SecurityPolicyState.decode(runtime.executeQuery(buildJsonObject { put("type", "security_policy_get") }).jsonObject) }
        viewModelScope.launch {
            securityPolicyMutex.withLock {
                val shown = _uiState.value.securityPolicy
                val (loaded, failed) = withContext(Dispatchers.IO) {
                    val answer = runCatching { if (change == null) read() else SecurityPolicyState.decode(runtime.execute(change(checkNotNull(shown))).jsonObject) }
                    // A refused change leaves the control where Core has it.
                    val known = if (answer.isSuccess || change == null) answer else runCatching(read)
                    (known.getOrNull() ?: shown) to answer.isFailure
                }
                _uiState.update { it.copy(securityPolicy = loaded, securityPolicyFailed = failed) }
            }
        }
    }

    private var botLoad: Job? = null

    /** Follow Core only after the Bot page has asked for the list. */
    fun refreshLoadedBots() { if (botLoad != null) loadBots(silent = true) }

    fun loadBots() = loadBots(silent = false)

    /** [silent]: a change elsewhere. What became of the person's last action stays on the page. */
    private fun loadBots(silent: Boolean) {
        botLoad?.cancel()
        botLoad = viewModelScope.launch {
            val readFailed = BotEditorStrings(context)("loadFailed")
            if (!silent) _uiState.update { it.copy(botsLoading = true, botsError = null) }
            val local = try {
                bots.device()
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                null
            }
            ensureActive()
            // The Bots of this phone are ready at once. Those of the computer stay until it answers.
            // A list that could not be read again stays as it was.
            _uiState.update { it.copy(
                bots = (local ?: it.bots.filter { row -> row.hostId == null }) + it.bots.filter { row -> row.hostId != null }, botsLoading = false,
                botsError = if (local == null) it.botsError ?: readFailed else it.botsError.takeUnless { error -> error == readFailed },
            ) }
            val paired = bots.paired()
            ensureActive()
            _uiState.update { it.copy(bots = it.bots.filter { row -> row.hostId == null } + paired) }
        }
    }

    fun startBotConversation(record: MobileBotRecord, onOpened: (String) -> Unit) {
        val state = _uiState.value
        if (state.startingBotKey != null ||
            state.bots.none { it.key == record.key && it.bot.enabled }) return
        _uiState.update { it.copy(startingBotKey = record.key, botsError = null) }
        viewModelScope.launch {
            try {
                onOpened(bots.start(record))
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                _uiState.update { it.copy(botsError = bots.explain(failure, record)) }
            } finally {
                _uiState.update { it.copy(startingBotKey = null) }
            }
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
