package com.nola.ui.screen.models

import com.nola.core.str
import com.nola.ui.components.ModelChoiceStrings
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.put
import android.content.Context
import android.os.SystemClock
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import com.nola.R
import com.nola.data.local.AndroidApplicationRuntime
import com.nola.data.local.AndroidModelConfiguration
import com.nola.data.local.SubagentRoutingConfig
import com.nola.data.local.datastore.MemoryProfileDataStore
import com.nola.data.local.datastore.ModelParametersStore
import com.nola.data.local.datastore.PreferenceDataStore
import com.nola.data.local.datastore.SavedWebHostProfile
import com.nola.data.local.datastore.reportedNameFor
import com.nola.data.local.datastore.inferWebHostTransportTag
import com.nola.data.local.ModelProfileTarget
import com.nola.data.local.ModelEditConflict
import com.nola.data.local.DuplicateModelRoute
import com.nola.data.remote.AndroidLanHostDiscovery
import com.nola.data.remote.DiscoveredLanHost
import com.nola.data.remote.api.HostWorkspaceDirectoryListing
import com.nola.data.remote.api.NolaTailcatTransport
import com.nola.data.remote.api.WebHostApiService
import com.nola.data.remote.api.isAllowedWebHostTransport
import com.nola.data.remote.api.normalizeCertificateSha256
import com.nola.data.remote.api.normalizeWebHostBaseUrl
import com.nola.data.remote.dto.AgentSettingsResponse
import com.nola.data.remote.dto.HostModelProfileDto
import com.nola.data.remote.dto.MessagingStatusDto
import com.nola.data.remote.dto.VerifiedHostTransport
import com.nola.data.repository.ApiModelConfig
import com.nola.data.repository.ModelConnectionInventory
import com.nola.data.repository.ModelConnectionRepository
import com.nola.data.repository.ModelRepository
import com.nola.data.repository.toConfiguredModelInfo
import com.nola.domain.model.ModelExecutionCapabilities
import com.nola.domain.model.ModelInfo
import com.nola.domain.model.ModelInput
import com.nola.domain.model.ModelParameters
import com.nola.domain.model.ModelWireProtocol
import com.nola.llm.ModelService
import com.nola.llm.local.DeviceModelCatalog
import com.nola.llm.local.DeviceModelCatalogEntry
import com.nola.llm.local.DeviceModelRecord
import com.nola.llm.local.DeviceModelStore
import com.nola.llm.local.LocalModelDownloadSource
import com.nola.llm.provider.LocalLlamaProvider
import com.nola.llm.provider.LocalModelRuntimeState
import com.nola.llm.provider.OpenAiProvider
import com.nola.llm.provider.WebAgentProvider
import com.nola.ui.screen.failureMessageWithDetail
import dagger.hilt.android.lifecycle.HiltViewModel
import dagger.hilt.android.qualifiers.ApplicationContext
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import javax.inject.Inject

data class HostProbeStatus(
    val online: Boolean,
    val latencyMs: Int? = null,
    val transportTag: String? = null,
    val needsPairing: Boolean = false,
)

/** What a switch did besides turning a model off, in Core's words, and the command that takes it back. */
data class ModelSwitchNotice(val text: String, val modelId: String, val undo: JsonObject)

data class ModelsUiState(
    val connectionInventory: ModelConnectionInventory? = null,
    val connectionInventoryLoading: Boolean = false,
    val connectionInventoryFailed: Boolean = false,
    val configuredApiModels: List<ModelInfo> = emptyList(),
    /** Switches that were pressed and that Core has not confirmed yet. */
    val switching: Map<String, Boolean> = emptyMap(),
    val switchNotice: ModelSwitchNotice? = null,
    val unlistedFiles: List<DeviceModelStore.UnlistedFile> = emptyList(),
    val installedLocalModels: List<ModelInfo> = emptyList(),
    val deviceCatalog: List<DeviceModelCatalogEntry> = DeviceModelCatalog.entries,
    val downloadSource: LocalModelDownloadSource = DeviceModelCatalog.defaultSource(),
    val downloadingModelId: String? = null,
    val downloadProgress: Float? = null,
    val downloadedBytes: Long = 0L,
    val totalBytes: Long? = null,
    val webHostModel: ModelInfo? = null,
    val isLoading: Boolean = false,
    val hasLoaded: Boolean = false,
    val selectedModelId: String? = null,
    val selectedModelSource: ModelInfo.ModelSource? = null,
    val connectionTestResult: String? = null,
    val connectionTestSucceeded: Boolean? = null,
    val activatingModelId: String? = null,
    val activatingModelSource: ModelInfo.ModelSource? = null,
    val savingEndpoint: Boolean = false,
    val endpointSaveError: String? = null,
    val editingApiConfig: ApiModelConfig? = null,
    val webHostUrl: String = "",
    val webHostToken: String = "",
    val webHostCertificateSha256: String = "",
    val savedWebHosts: List<SavedWebHostProfile> = emptyList(),
    val activeWebHostId: String? = null,
    val hostModelNames: List<String> = emptyList(),
    val hostModelProfiles: List<HostModelProfileDto> = emptyList(),
    val hostDefaultModelName: String? = null,
    val hostWorkspaceRoot: String? = null,
    val hostDefaultWorkspaceDir: String? = null,
    val hostSharedRootDirs: List<String> = emptyList(),
    val hostIsScratchWorkspace: Boolean = false,
    val switchingWebHostId: String? = null,
    val verifiedHostTransport: VerifiedHostTransport? = null,
    val activeHostReachable: Boolean? = null,
    val activeHostLatencyMs: Int? = null,
    val activeHostTransportTag: String? = null,
    val hostReachability: Map<String, HostProbeStatus> = emptyMap(),
    val lanDiscoverySearching: Boolean = false,
    val discoveredLanHosts: List<DiscoveredLanHost> = emptyList(),
    val workspaceGeneration: Long = 0,
    val hostWorkspaceListing: HostWorkspaceDirectoryListing? = null,
    val hostWorkspaceLoading: Boolean = false,
    val hostWorkspaceError: String? = null,
    val openingHostManagement: Boolean = false,
    val showParameters: Boolean = false,
    val parameterTarget: ModelInfo? = null,
    val parameterSnapshot: ModelParametersStore.ParameterSnapshot? = null,
    val savingParameters: Boolean = false,
    val parameterEditorVersion: Long = 0,
    val parameterError: String? = null,
    val parameters: ModelParameters = ModelParameters(),
    val runningLocalModelId: String? = null,
    val modelTestTarget: ModelInfo? = null,
    val modelTestPrompt: String = "",
    val modelTestOutput: String = "",
    val modelTestRunning: Boolean = false,
    val modelTestFirstTokenMs: Long? = null,
    val modelTestTotalMs: Long? = null,
    val modelTestError: String? = null,
    val chatGptPlan: AndroidApplicationRuntime.ChatGptPlanStatus? = null,
    val chatGptPlanBusy: Boolean = false,
    val chatGptPlanError: String? = null,
    val subagentRouting: SubagentRoutingConfig = SubagentRoutingConfig(),
    val subagentRoutingLoaded: Boolean = false,
    val subagentRoutingSaving: Boolean = false,
    val subagentRoutingError: String? = null,
) {
    val activeHostOnline: Boolean get() = activeHostReachable == true
}

// Routing belongs to the Host when the active chat model runs on the Host,
// so Direct API / Local users can still configure on-device subagent routing when their Host is offline.
internal val ModelsUiState.subagentRoutingUsesHost: Boolean
    get() = selectedModelSource == ModelInfo.ModelSource.WebHost || (selectedModelSource == null && (activeWebHostId != null || webHostModel != null))

internal fun ModelsUiState.acceptParameterReload(
    baseline: ModelParametersStore.ParameterSnapshot,
    refreshed: ModelParametersStore.ParameterSnapshot,
): ModelsUiState = if (parameterSnapshot !== baseline) this else copy(
    parameters = refreshed.parameters,
    parameterSnapshot = refreshed,
    parameterEditorVersion = parameterEditorVersion + 1,
    parameterError = null,
    savingParameters = false,
)

internal fun modelTestCloudConfiguration(
    endpoint: ApiModelConfig,
    model: ModelInfo,
    parameters: ModelParameters,
): OpenAiProvider.Config = OpenAiProvider.Config(
    baseUrl = endpoint.endpoint,
    apiKey = endpoint.apiKey,
    model = model.id,
    wireProtocol = endpoint.wireProtocol,
    chatGptPlan = endpoint.chatGptPlan,
    executionCapabilities = endpoint.chatGptPlan?.capabilities ?: model.executionCapabilities,
    temperature = parameters.temperature,
    topP = parameters.topP,
    topK = parameters.topK,
    sendTopK = false,
    maxCompletionTokens = parameters.maxCompletionTokens,
).withParameters(parameters).withResolvedRuntime(endpoint.resolvedRuntime)

internal object ModelsSwrCache {
    @Volatile
    var snapshot: ModelsUiState? = null

    fun store(state: ModelsUiState) {
        if (!state.hasLoaded) return
        snapshot = state.copy(
            isLoading = false, connectionInventoryLoading = false, connectionInventoryFailed = false,
            webHostToken = "", connectionTestResult = null, connectionTestSucceeded = null,
            activatingModelId = null, activatingModelSource = null, savingEndpoint = false, endpointSaveError = null,
            editingApiConfig = null, switchingWebHostId = null, lanDiscoverySearching = false, discoveredLanHosts = emptyList(),
            hostWorkspaceLoading = false, hostWorkspaceError = null, openingHostManagement = false,
            showParameters = false, parameterTarget = null, parameterSnapshot = null, savingParameters = false,
            parameterError = null, modelTestTarget = null, modelTestRunning = false, modelTestError = null,
            chatGptPlan = state.chatGptPlan?.takeUnless { it.state == "pending" },
            chatGptPlanBusy = false, chatGptPlanError = null, subagentRoutingLoaded = false, subagentRoutingSaving = false, subagentRoutingError = null,
        )
    }
}

@HiltViewModel
class ModelsViewModel @Inject constructor(
    private val modelRepo: ModelRepository,
    private val modelService: ModelService,
    private val modelParametersStore: ModelParametersStore,
    private val prefs: PreferenceDataStore,
    private val openAiProvider: OpenAiProvider,
    private val localLlamaProvider: LocalLlamaProvider,
    private val deviceModelStore: DeviceModelStore,
    private val webAgentProvider: WebAgentProvider,
    private val webHostApi: WebHostApiService,
    private val tailcatTransport: NolaTailcatTransport,
    private val applicationRuntime: AndroidApplicationRuntime,
    private val memoryProfileDataStore: MemoryProfileDataStore,
    @ApplicationContext private val context: Context
) : ViewModel() {
    private val connections = ModelConnectionRepository(applicationRuntime)
    private val defaultModel = com.nola.data.local.AppDefaultModel(prefs, applicationRuntime)

    internal suspend fun providerPresets() = withContext(Dispatchers.IO) { connections.providerPresets() }


    // Keep credentials in memory while the user visits another tab.
    internal val connectionDraft = EndpointConfigDraft("", "", "", ModelWireProtocol.ChatCompletions)
    private val _uiState = MutableStateFlow(ModelsSwrCache.snapshot ?: ModelsUiState())
    val uiState: StateFlow<ModelsUiState> = _uiState.asStateFlow()
    internal val computerPairing = prefs.computerPairing
    private var installedLocalRecords: List<DeviceModelRecord> = emptyList()
    private var modelTestJob: Job? = null
    private var modelTestGeneration = 0L
    private var activationGeneration = 0L
    private var subagentRoutingGeneration = 0L
    private var hostProbeJob: Job? = null
    private var chatGptPollJob: Job? = null
    private var chatGptStatusJob: Job? = null
    private var modelInventoryJob: Job? = null
    private var editModelJob: Job? = null
    private var browseJob: Job? = null
    private var browseSequence = 0L
    private var webHostConnectionJob: Job? = null
    // Resolving the NSD and Wi-Fi services can block on Binder on a cold start.
    // Subscribe only after the user actually asks to find nearby computers.
    private var lanStart: Job? = null
    private val lanHostDiscovery = lazy {
        AndroidLanHostDiscovery(context).also { discovery ->
            viewModelScope.launch {
                discovery.status.collect { status ->
                    _uiState.update { it.copy(lanDiscoverySearching = status == AndroidLanHostDiscovery.Status.Searching) }
                    if (status == AndroidLanHostDiscovery.Status.Failed) showDiscoveryError()
                }
            }
            viewModelScope.launch {
                discovery.hosts.collect { hosts -> _uiState.update { it.copy(discoveredLanHosts = hosts) } }
            }
        }
    }

    private data class RemoteSubagentRoutingTarget(val hostBaseUrl: String, val token: String, val pinnedCertificateSha256: String)
    private data class HostProbeOutcome(
        val settings: AgentSettingsResponse?,
        val latencyMs: Int?,
        val transportTag: String,
        val modelProfiles: List<HostModelProfileDto>,
        val modelNames: List<String>,
        val defaultModelName: String?,
        val workspaceRoot: String?,
    )

    private inline fun launchCancellable(
        crossinline onError: (Throwable) -> Unit = {},
        crossinline onFinally: () -> Unit = {},
        crossinline block: suspend () -> Unit,
    ): Job = viewModelScope.launch {
        try {
            block()
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Throwable) {
            onError(error)
        } finally {
            onFinally()
        }
    }

    fun loadProviderInformation() {
        loadChatGptPlanStatus()
        loadConnectionInventory()
    }

    private fun applyChatGptStatus(status: AndroidApplicationRuntime.ChatGptPlanStatus) {
        val failure = when (status.error) {
            null, "", "authorization_cancelled" -> null
            "invalid_token_response", "invalid_identity" -> R.string.models_chatgpt_invalid
            "authorization_expired", "authorization_declined" -> R.string.models_chatgpt_incomplete
            else -> R.string.models_chatgpt_failed
        }
        _uiState.update { state ->
            val previous = state.chatGptPlan
            // Status reads omit the sign-in URL. Keep it in memory for this attempt only.
            val url = if (status.state == "pending" && !status.attemptId.isNullOrBlank()) {
                status.authorizationUrl ?: previous?.takeIf { it.attemptId == status.attemptId }?.authorizationUrl
            } else null
            val next = status.copy(authorizationUrl = url)
            if (next == previous) state else state.copy(
                chatGptPlan = next,
                chatGptPlanError = failure?.let(context::getString),
            )
        }
        if (status.state != "pending") ModelsSwrCache.store(_uiState.value)
    }

    fun loadChatGptPlanStatus() {
        if (_uiState.value.chatGptPlanBusy || chatGptStatusJob?.isActive == true || chatGptPollJob?.isActive == true) return
        chatGptStatusJob = launchCancellable(onError = {
            _uiState.update { it.copy(chatGptPlanError = context.getString(R.string.models_chatgpt_failed)) }
        }) {
            val status = withContext(Dispatchers.IO) { applicationRuntime.chatgptPlanStatus() }
            applyChatGptStatus(status)
            if (status.state == "pending") startChatGptPolling()
        }
    }

    private fun runChatGptPlanAction(
        action: String,
        attemptId: String? = null,
        onSuccess: (AndroidApplicationRuntime.ChatGptPlanStatus) -> Unit = {},
    ) {
        if (_uiState.value.chatGptPlanBusy) return
        chatGptStatusJob?.cancel()
        chatGptPollJob?.cancel()
        _uiState.update { it.copy(chatGptPlanBusy = true, chatGptPlanError = null) }
        launchCancellable(onError = {
            _uiState.update { it.copy(chatGptPlanError = context.getString(R.string.models_chatgpt_failed)) }
            if (_uiState.value.chatGptPlan?.state == "pending") startChatGptPolling()
        }, onFinally = {
            _uiState.update { it.copy(chatGptPlanBusy = false) }
        }) {
            val status = withContext(Dispatchers.IO) { applicationRuntime.chatgptPlanAction(action, attemptId) }
            applyChatGptStatus(status)
            if (status.state == "pending") startChatGptPolling()
            onSuccess(status)
        }
    }

    fun startChatGptSignIn(onOpenUrl: (String) -> Unit) = runChatGptPlanAction("start") { status ->
        status.authorizationUrl?.let(onOpenUrl) ?: reportChatGptBrowserFailure()
    }

    fun reportChatGptBrowserFailure() {
        _uiState.update { it.copy(chatGptPlanError = context.getString(R.string.models_chatgpt_browser)) }
    }

    private fun startChatGptPolling() {
        chatGptPollJob?.cancel()
        chatGptPollJob = launchCancellable(onError = {
            _uiState.update { it.copy(chatGptPlanError = context.getString(R.string.models_chatgpt_failed)) }
        }) {
            var failures = 0
            while (_uiState.value.chatGptPlan?.state == "pending") {
                delay(1000)
                val result = withContext(Dispatchers.IO) { runCatching { applicationRuntime.chatgptPlanStatus() } }
                val status = result.getOrNull()
                if (status == null) {
                    if (++failures >= 3) throw requireNotNull(result.exceptionOrNull())
                    continue
                }
                failures = 0
                applyChatGptStatus(status)
            }
        }
    }

    fun cancelChatGptSignIn() = runChatGptPlanAction("cancel", _uiState.value.chatGptPlan?.attemptId)

    fun refreshChatGptModels() = runChatGptPlanAction("refresh-models")
    fun disconnectChatGptAccount() = runChatGptPlanAction("disconnect") {
        val currentSelected = _uiState.value.selectedModelId
        if (currentSelected?.startsWith("chatgpt-plan:") == true) {
            viewModelScope.launch {
                defaultModel.forget(ModelInfo.ModelSource.Cloud)
                _uiState.update { it.copy(selectedModelId = null, selectedModelSource = null) }
            }
        }
        loadModels(silent = true)
    }
    fun selectChatGptModel(modelId: String, modelName: String) =
        selectModel(ModelInfo(id = modelId, name = modelName, source = ModelInfo.ModelSource.Cloud, profileId = modelId))

    private fun activeOnlineWebHostTarget(state: ModelsUiState = _uiState.value): RemoteSubagentRoutingTarget? {
        if (!state.subagentRoutingUsesHost || !state.activeHostOnline) return null
        val url = state.webHostUrl.trim()
        val token = state.webHostToken.trim()
        return if (url.isEmpty() || token.isEmpty()) null else RemoteSubagentRoutingTarget(url, token, state.webHostCertificateSha256)
    }

    private suspend fun loadSubagentRoutingConfig(remoteTarget: RemoteSubagentRoutingTarget?): SubagentRoutingConfig =
        if (remoteTarget != null) webHostApi.getSubagentRoutingConfig(remoteTarget.hostBaseUrl, remoteTarget.token, remoteTarget.pinnedCertificateSha256)
        else applicationRuntime.subagentRoutingConfig()

    fun setDefaultSubagentModel(modelId: String?) = updateSubagentRouting { it.copy(defaultSubagentModel = modelId) }
    fun setFastModel(modelId: String?) = updateSubagentRouting { it.copy(fastModel = modelId) }
    fun setStrongModel(modelId: String?) = updateSubagentRouting { it.copy(strongModel = modelId) }
    fun setDefaultImageModel(modelId: String?) = updateSubagentRouting { it.copy(defaultImageModel = modelId) }
    fun setDefaultVideoModel(modelId: String?) = updateSubagentRouting { it.copy(defaultVideoModel = modelId) }

    fun onRoutingVisible() {
        if (_uiState.value.hasLoaded && modelInventoryJob?.isActive != true) reloadSubagentRouting()
    }

    fun reloadSubagentRouting() {
        if (!_uiState.value.subagentRoutingSaving) loadModels(silent = true)
    }

    private fun updateSubagentRouting(transform: (SubagentRoutingConfig) -> SubagentRoutingConfig) {
        val state = _uiState.value
        if (!state.subagentRoutingLoaded || state.subagentRoutingSaving || state.switchingWebHostId != null) return
        val previous = state.subagentRouting
        val target = transform(previous).normalized()
        if (target == previous && state.subagentRoutingError == null) return
        val remoteTarget = activeOnlineWebHostTarget(state)
        if (remoteTarget == null && state.subagentRoutingUsesHost) {
            reloadSubagentRouting()
            return
        }
        val generation = ++subagentRoutingGeneration
        _uiState.update { it.copy(subagentRouting = target, subagentRoutingSaving = true, subagentRoutingError = null) }
        launchCancellable(onError = { error ->
            if (subagentRoutingGeneration == generation) {
                val msg = failureMessageWithDetail(
                    context.getString(R.string.models_subagent_routing_save_failed), error,
                    secrets = listOfNotNull(remoteTarget?.token),
                )
                _uiState.update { it.copy(subagentRouting = previous, subagentRoutingSaving = false, subagentRoutingError = msg) }
            }
        }) {
            val host = prefs.webHostConfiguration()
            if (state.activeWebHostId != prefs.activeWebHostProfileId() || state.webHostUrl != host?.address.orEmpty() ||
                state.webHostToken != host?.token.orEmpty() || state.webHostCertificateSha256 != host?.pin.orEmpty()) {
                if (subagentRoutingGeneration == generation) {
                    _uiState.update { it.copy(subagentRouting = previous, subagentRoutingSaving = false, subagentRoutingLoaded = false) }
                    reloadSubagentRouting()
                }
                return@launchCancellable
            }
            if (subagentRoutingGeneration != generation) return@launchCancellable
            val saved = withContext(Dispatchers.IO) {
                if (remoteTarget != null) {
                    webHostApi.patchSubagentRoutingConfig(
                        remoteTarget.hostBaseUrl, remoteTarget.token, previous, target, remoteTarget.pinnedCertificateSha256,
                    )
                } else applicationRuntime.patchSubagentRoutingConfig(previous, target)
            }
            if (subagentRoutingGeneration == generation) {
                _uiState.update { it.copy(subagentRouting = saved, subagentRoutingLoaded = true, subagentRoutingSaving = false, subagentRoutingError = null) }
            }
        }
    }

    init {
        loadModels(silent = _uiState.value.hasLoaded)
        viewModelScope.launch {
            localLlamaProvider.state.collect { runtime ->
                val runningId = when (runtime) {
                    is LocalModelRuntimeState.Ready -> runtime.modelId
                    is LocalModelRuntimeState.Generating -> runtime.modelId
                    else -> null
                }
                _uiState.update { it.copy(runningLocalModelId = runningId) }
            }
        }
        viewModelScope.launch {
            deviceModelStore.downloadState.collect { dl ->
                _uiState.update {
                    it.copy(
                        downloadingModelId = dl.downloadingModelId,
                        downloadProgress = dl.progress,
                        downloadedBytes = dl.downloadedBytes,
                        totalBytes = dl.totalBytes,
                    )
                }
                if (dl.completedModelId != null) {
                    val name = dl.completedDisplayName ?: dl.completedModelId
                    deviceModelStore.consumeTerminalDownloadEvent()
                    loadModels()
                    publishStatus(context.getString(R.string.models_download_complete_format, name), true)
                } else if (dl.error != null) {
                    val msg = dl.error
                    loadModels()
                    deviceModelStore.consumeTerminalDownloadEvent()
                    publishStatus(context.getString(R.string.models_download_failed_format, msg), false)
                }
            }
        }
    }

    fun setDownloadSource(source: LocalModelDownloadSource) { _uiState.update { it.copy(downloadSource = source) } }

    fun loadConnectionInventory() {
        if (_uiState.value.connectionInventoryLoading) return
        _uiState.update { it.copy(connectionInventoryLoading = true, connectionInventoryFailed = false) }
        launchCancellable(
            onError = { _uiState.update { it.copy(connectionInventoryFailed = true) } },
            onFinally = { _uiState.update { it.copy(connectionInventoryLoading = false) } },
        ) {
            val inventory = withContext(Dispatchers.IO) { connections.load() }
            _uiState.update { it.copy(connectionInventory = inventory) }
            ModelsSwrCache.store(_uiState.value)
        }
    }

    private suspend fun probeHost(url: String, token: String, pin: String, timeoutMs: Long, retry: Boolean): HostProbeOutcome {
        val startMs = SystemClock.elapsedRealtime()
        val settings = try {
            withTimeoutOrNull(timeoutMs) { webHostApi.getAgentSettings(url, token, pin, modelsOnly = true, retry = retry) }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            null
        }
        val latencyMs = if (settings != null) (SystemClock.elapsedRealtime() - startMs).coerceAtLeast(1L).toInt() else null
        return hostProbeOutcome(url, settings, latencyMs)
    }

    private fun hostProbeOutcome(url: String, settings: AgentSettingsResponse?, latencyMs: Int?): HostProbeOutcome {
        val transportTag = inferWebHostTransportTag(url, settings?.verifiedTransport)
        val profiles = settings?.modelProfiles.orEmpty()
        val modelNames = profiles.map { it.displayName.ifBlank { it.modelName.ifBlank { it.profileId } } }.filter { it.isNotBlank() }
        val defaultProfileId = settings?.defaultChatModelResolution?.profileId?.takeIf { it.isNotBlank() }
        val defaultModelName = profiles.firstOrNull { defaultProfileId != null && it.profileId == defaultProfileId }
            ?.let { it.displayName.ifBlank { it.modelName.ifBlank { it.profileId } } }
            ?: settings?.agentLlmModel?.takeIf { it.isNotBlank() }
            ?: modelNames.firstOrNull()
        val workspaceRoot = settings?.workspaceRoot?.takeIf { it.isNotBlank() } ?: settings?.defaultWorkspaceDir?.takeIf { it.isNotBlank() }
        return HostProbeOutcome(settings, latencyMs, transportTag, profiles, modelNames, defaultModelName, workspaceRoot)
    }

    /** A single verified response can populate both the immediate success card
     * and the ensuing inventory refresh, only for the same saved connection. */
    private class VerifiedProbe(
        val id: String?,
        val host: PreferenceDataStore.WebHostConfiguration,
        val result: HostProbeOutcome,
    ) {
        fun matches(activeId: String?, current: PreferenceDataStore.WebHostConfiguration) =
            id == activeId && host.address == current.address && host.identity == current.identity &&
                host.pin == current.pin && host.token == current.token
    }

    private fun ModelsUiState.withHostProbe(
        activeId: String?,
        probe: HostProbeOutcome?,
        saved: SavedWebHostProfile?,
        preserveTransport: Boolean,
    ): ModelsUiState {
        val settings = probe?.settings
        val online = settings != null
        val reachability = if (activeId == null) hostReachability else hostReachability +
            (activeId to HostProbeStatus(online, probe?.latencyMs, probe?.transportTag))
        return copy(
            hostModelNames = if (online) probe.modelNames else saved?.lastModelNames.orEmpty(),
            hostModelProfiles = probe?.modelProfiles.orEmpty(),
            hostDefaultModelName = if (online) probe.defaultModelName else saved?.lastModelNames?.firstOrNull(),
            hostWorkspaceRoot = if (online) probe.workspaceRoot else saved?.lastWorkspaceRoot,
            hostDefaultWorkspaceDir = settings?.defaultWorkspaceDir,
            hostSharedRootDirs = settings?.sharedRootDirs.orEmpty(),
            hostIsScratchWorkspace = settings?.isScratchWorkspace ?: false,
            activeHostReachable = probe?.let { online },
            activeHostLatencyMs = probe?.latencyMs ?: saved?.lastLatencyMs,
            activeHostTransportTag = probe?.transportTag ?: saved?.lastTransportTag,
            hostReachability = reachability,
            verifiedHostTransport = settings?.verifiedTransport ?: verifiedHostTransport.takeIf { preserveTransport },
        )
    }

    private fun ModelsUiState.matchesHost(id: String?, host: PreferenceDataStore.WebHostConfiguration?) =
        activeWebHostId == id && webHostUrl == host?.address.orEmpty() &&
            webHostToken == host?.token.orEmpty() && webHostCertificateSha256 == host?.pin.orEmpty()

    // Navigation can restore this ViewModel after pairing from the chat directory.
    // Check the local roster first. An unchanged tab needs no new network requests.
    fun syncSavedComputers() {
        val inventory = modelInventoryJob
        if (!_uiState.value.hasLoaded || inventory?.isActive == true) return
        launchCancellable(onError = { publishStatus(webHostConnectionMessage(context, it), false) }) {
            val (roster, host) = prefs.webHostSnapshot()
            val state = _uiState.value
            if (inventory !== modelInventoryJob || state.switchingWebHostId != null || webHostConnectionJob?.isActive == true) {
                return@launchCancellable
            }
            if (!state.matchesHost(roster.activeHostId, host) || state.savedWebHosts != roster.hosts) {
                loadModels(silent = true)
            }
        }
    }

    fun loadModels(silent: Boolean = false, retry: Boolean = false) = loadInventory(silent, retry = retry)

    private fun loadInventory(silent: Boolean, verified: VerifiedProbe? = null, retry: Boolean = false) {
        modelInventoryJob?.cancel()
        hostProbeJob?.cancel()
        // Claim the read before the host probe. A save that starts while we
        // probe must win even if its response arrives before the older read.
        val routingGen = subagentRoutingGeneration.takeUnless { _uiState.value.subagentRoutingSaving }
        modelInventoryJob = launchCancellable(
            onError = { publishStatus(it.message ?: context.getString(R.string.models_endpoint_save_failed), false) },
            onFinally = { _uiState.update { it.copy(isLoading = false) } },
        ) {
            _uiState.update { it.copy(isLoading = !silent) }
            val (roster, host) = prefs.webHostSnapshot()
            val activeHostId = roster.activeHostId
            val activeSavedHost = roster.activeHost?.takeIf { it.identity == host?.identity }
            val webHostUrl = host?.address.orEmpty()
            val webHostToken = host?.token.orEmpty()
            val webHostCertificateSha256 = host?.pin.orEmpty()
            val hasWebHostConfig = host != null
            val savedName = activeSavedHost?.computerName ?: context.getString(R.string.models_web_host)
            val hostModel = host?.let { ModelInfo("web-host", savedName, ModelInfo.ModelSource.WebHost) }
            val configuredModels = modelRepo.listSavedModels()
            val localRecords = deviceModelStore.installedModels()
            val unlistedFiles = deviceModelStore.unlistedFiles()
            val localModels = localRecords.map { ModelInfo(it.id, it.displayName, ModelInfo.ModelSource.Local) }
            val savedDefault = defaultModel.current(configuredModels.filter { it.enabled } + localModels + listOfNotNull(hostModel))

            // Publish the saved selection and forms without waiting for the
            // computer. Its status stays unverified until the probe finishes.
            val hostChanged = !_uiState.value.matchesHost(activeHostId, host)
            if (hostChanged) invalidateWorkspace()
            installedLocalRecords = localRecords
            _uiState.update { previous ->
                val base = if (!hostChanged) previous else previous.resetHost()
                    .withHostProbe(null, null, activeSavedHost, preserveTransport = false)
                    .copy(hostReachability = previous.hostReachability.filterKeys { it != activeHostId })
                base.copy(
                    configuredApiModels = configuredModels, installedLocalModels = localModels, unlistedFiles = unlistedFiles,
                    webHostModel = hostModel, webHostUrl = webHostUrl, webHostToken = webHostToken,
                    webHostCertificateSha256 = webHostCertificateSha256, savedWebHosts = roster.hosts,
                    activeWebHostId = activeHostId,
                    selectedModelId = if (modelService.isPlaceholder) savedDefault?.selectionId else modelService.currentProfileId ?: modelService.currentModelId,
                    selectedModelSource = if (modelService.isPlaceholder) savedDefault?.source else modelService.currentModelSource.toModelSource(),
                    hasLoaded = true,
                )
            }
            ModelsSwrCache.store(_uiState.value)

            val probe = when {
                host == null -> null
                verified?.matches(activeHostId, host) == true -> verified.result
                else -> probeHost(webHostUrl, webHostToken, webHostCertificateSha256, 3_000, retry = retry)
            }
            val hostSettings = probe?.settings

            if (hostSettings != null && activeHostId != null) {
                prefs.updateWebHostMetadata(
                    id = activeHostId, workspaceRoot = probe.workspaceRoot,
                    observedIdentity = hostSettings.hostIdentity?.id, reportedName = hostSettings.hostIdentity.reportedNameFor(host?.identity),
                    modelNames = probe.modelNames.takeIf { it.isNotEmpty() },
                    lastConnectedAtMs = System.currentTimeMillis(), lastLatencyMs = probe.latencyMs, lastTransportTag = probe.transportTag,
                )
            }
            val savedHosts = if (hostSettings != null && activeHostId != null) prefs.listSavedWebHosts() else roster.hosts
            if (probe != null) {
                val saved = savedHosts.firstOrNull { it.id == activeHostId && it.identity == host?.identity }
                val name = saved?.computerName ?: hostSettings?.hostIdentity.reportedNameFor(host?.identity) ?: savedName
                _uiState.update { state ->
                    state.copy(
                        savedWebHosts = savedHosts, webHostModel = ModelInfo("web-host", name, ModelInfo.ModelSource.WebHost),
                    ).withHostProbe(activeHostId, probe, saved, preserveTransport = !hostChanged)
                }
                ModelsSwrCache.store(_uiState.value)
            }
            probeInactiveSavedWebHosts(savedHosts, activeHostId.takeIf { hasWebHostConfig }, retry = retry)

            // A routing save can race either the host probe or the read below.
            if (routingGen != subagentRoutingGeneration) return@launchCancellable
            val remoteRoutingTarget = if (hasWebHostConfig && hostSettings != null && webHostUrl.isNotBlank() && webHostToken.isNotBlank()) {
                RemoteSubagentRoutingTarget(webHostUrl, webHostToken, webHostCertificateSha256)
            } else null
            var loadedSubagentRouting: SubagentRoutingConfig? = null
            var loadedSubagentRoutingError: String? = null
            if ((hasWebHostConfig || activeHostId != null) && remoteRoutingTarget == null) {
                loadedSubagentRoutingError = context.getString(R.string.models_subagent_routing_offline)
            } else {
                try {
                    loadedSubagentRouting = withContext(Dispatchers.IO) { loadSubagentRoutingConfig(remoteRoutingTarget) }
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (error: Throwable) {
                    loadedSubagentRoutingError = failureMessageWithDetail(context.getString(R.string.models_subagent_routing_load_failed), error, secrets = listOf(webHostToken))
                }
            }
            _uiState.update { state ->
                if (subagentRoutingGeneration != routingGen || state.subagentRoutingSaving) state else state.copy(
                    subagentRouting = loadedSubagentRouting ?: SubagentRoutingConfig(),
                    subagentRoutingLoaded = loadedSubagentRouting != null,
                    subagentRoutingError = loadedSubagentRoutingError,
                )
            }
        }
    }

    private val switchMutex = kotlinx.coroutines.sync.Mutex()

    /** A press counts at once, in the picker of every open chat too. */
    fun switchModel(model: ModelInfo, on: Boolean) = pressSwitch(model.selectionId, buildJsonObject {
        put("type", "set_availability"); put("profile_id", model.selectionId); put("enabled", on)
    }, on)

    fun undoSwitch(notice: ModelSwitchNotice) = pressSwitch(notice.modelId, notice.undo, on = true)
    fun forgetSwitch(notice: ModelSwitchNotice) { _uiState.update { if (it.switchNotice === notice) it.copy(switchNotice = null) else it } }

    private fun pressSwitch(id: String, command: JsonObject, on: Boolean) {
        _uiState.update { it.copy(switching = it.switching + (id to on), switchNotice = null) }
        launchCancellable(
            onError = { error ->
                _uiState.update { it.copy(switching = it.switching - id) }
                publishStatus(failureMessageWithDetail(context.getString(R.string.models_endpoint_save_failed), error), false)
            },
        ) {
            val answer = switchMutex.withLock { withContext(Dispatchers.IO) { connections.switch(command) } }
            // The model in use is the one that went off. What Core chose instead follows with the list.
            if (!on && modelService.currentProfileId == id) { openAiProvider.config = null; modelService.usePlaceholder() }
            val words = ModelChoiceStrings(context)
            _uiState.update { state ->
                if (state.switching[id] != on) return@update state
                state.copy(
                    switching = state.switching - id,
                    configuredApiModels = state.configuredApiModels.map { if (it.selectionId == id) it.copy(enabled = on) else it },
                    switchNotice = (answer["notice"] as? JsonObject)?.let { notice ->
                        ModelSwitchNotice(words(checkNotNull(notice.str("text")), "name" to notice.str("name").orEmpty(), "count" to notice["count"].toString()), id, answer.getValue("undo").jsonObject)
                    },
                )
            }
            loadModels(silent = true)
        }
    }

    fun selectModel(requested: ModelInfo) {
        if (_uiState.value.activatingModelId != null || _uiState.value.savingEndpoint) return
        val generation = ++activationGeneration
        val isPlan = requested.isChatGptPlan
        _uiState.update { it.copy(activatingModelId = requested.selectionId, activatingModelSource = requested.source, connectionTestResult = null, connectionTestSucceeded = null) }
        launchCancellable(
            onError = {
                val message = when {
                    it is AndroidModelConfiguration.UnavailableChatGptModel -> context.getString(R.string.models_chatgpt_unavailable)
                    isPlan -> context.getString(R.string.models_chatgpt_failed)
                    else -> context.getString(R.string.models_test_failed_format, it.message.orEmpty())
                }
                publishStatus(message, false)
            },
            onFinally = { if (activationGeneration == generation) _uiState.update { it.copy(activatingModelId = null, activatingModelSource = null) } },
        ) {
            val model = if (isPlan) withContext(Dispatchers.IO) {
                AndroidModelConfiguration(applicationRuntime).selectChatGptProfile(requested.selectionId).toConfiguredModelInfo()
            } else requested
            when (model.source) {
                ModelInfo.ModelSource.Cloud -> {
                    val config = modelRepo.getApiModelConfigFor(model) ?: run {
                        publishStatus(context.getString(R.string.models_error_configure_endpoint_before_cloud), false); return@launchCancellable
                    }
                    configureOpenAiProvider(config, model, "cloud")
                }
                ModelInfo.ModelSource.Local -> {
                    if ((localLlamaProvider.state.value as? LocalModelRuntimeState.Ready)?.modelId != model.id) {
                        val record = installedLocalRecords.firstOrNull { it.id == model.id }
                            ?: deviceModelStore.installedModels().firstOrNull { it.id == model.id }
                            ?: run { publishStatus(context.getString(R.string.models_error_model_unavailable), false); return@launchCancellable }
                        localLlamaProvider.start(record, modelParametersStore.loadLocalParameters(model.id, record.contextWindow))
                    }
                    modelService.reconfigure(localLlamaProvider, model.id, "local")
                }
                ModelInfo.ModelSource.WebHost -> if (!configureWebHostProvider()) {
                    publishStatus(context.getString(R.string.models_error_web_host_config_required), false); return@launchCancellable
                }
            }
            defaultModel.choose(model)
            _uiState.update {
                it.copy(
                    configuredApiModels = if (isPlan) it.configuredApiModels.filterNot { old -> old.selectionId == model.selectionId } + model
                        else it.configuredApiModels,
                    selectedModelId = model.selectionId, selectedModelSource = model.source, endpointSaveError = null,
                    // The computer card already shows the saved default directly.
                    connectionTestResult = if (model.source == ModelInfo.ModelSource.WebHost) null
                        else context.getString(R.string.models_model_activated_format, model.name),
                    connectionTestSucceeded = true,
                )
            }
            ModelsSwrCache.store(_uiState.value)
        }
    }

    fun clearConnectionStatus() { _uiState.update { it.copy(connectionTestResult = null, connectionTestSucceeded = null) } }

    private fun cancelModelTestJob() { modelTestGeneration++; modelTestJob?.cancel(); modelTestJob = null }

    fun openModelTest(model: ModelInfo) {
        if (model.source == ModelInfo.ModelSource.WebHost) return
        cancelModelTestJob()
        _uiState.update {
            it.copy(
                modelTestTarget = model, modelTestPrompt = context.getString(R.string.models_inference_test_default_prompt),
                modelTestOutput = "", modelTestRunning = false, modelTestFirstTokenMs = null, modelTestTotalMs = null, modelTestError = null,
            )
        }
    }

    fun updateModelTestPrompt(prompt: String) { _uiState.update { it.copy(modelTestPrompt = prompt) } }
    fun stopModelTest() { cancelModelTestJob(); _uiState.update { it.copy(modelTestRunning = false) } }
    fun closeModelTest() { cancelModelTestJob(); _uiState.update { it.copy(modelTestTarget = null, modelTestRunning = false) } }

    fun runModelTest() {
        val state = _uiState.value
        val model = state.modelTestTarget ?: return
        val prompt = state.modelTestPrompt.trim()
        if (state.modelTestRunning || prompt.isEmpty()) return
        val generation = ++modelTestGeneration
        fun updateIfCurrent(transform: (ModelsUiState) -> ModelsUiState) {
            _uiState.update { if (modelTestGeneration != generation || it.modelTestTarget != model) it else transform(it) }
        }
        _uiState.update { it.copy(modelTestRunning = true, modelTestOutput = "", modelTestFirstTokenMs = null, modelTestTotalMs = null, modelTestError = null) }
        val startedAt = SystemClock.elapsedRealtime()
        modelTestJob = launchCancellable(
            onError = { error ->
                updateIfCurrent { it.copy(modelTestError = error.localizedMessage ?: error::class.java.simpleName, modelTestTotalMs = SystemClock.elapsedRealtime() - startedAt) }
            },
            onFinally = { updateIfCurrent { it.copy(modelTestRunning = false) } },
        ) {
            val parameters = modelParametersStore.loadParameters(model.parameterProfileId)
            val client = when (model.source) {
                ModelInfo.ModelSource.Cloud -> {
                    val config = modelRepo.getApiModelConfigFor(model, parameters) ?: error(context.getString(R.string.models_error_configure_endpoint_before_cloud))
                    openAiProvider.clientForTurn(modelTestCloudConfiguration(config, model, parameters))
                }
                ModelInfo.ModelSource.Local -> {
                    if ((localLlamaProvider.state.value as? LocalModelRuntimeState.Ready)?.modelId != model.id) {
                        error(context.getString(R.string.models_inference_test_start_local))
                    }
                    localLlamaProvider
                }
                ModelInfo.ModelSource.WebHost -> return@launchCancellable
            }
            client.generateSummaryStream(ModelInput(listOf(mapOf("role" to "user", "content" to prompt)), systemPrompt = parameters.customSystemPrompt.takeIf(String::isNotBlank)))
                .collect { chunk ->
                    if (chunk.isNotEmpty()) updateIfCurrent {
                        it.copy(modelTestOutput = it.modelTestOutput + chunk, modelTestFirstTokenMs = it.modelTestFirstTokenMs ?: (SystemClock.elapsedRealtime() - startedAt))
                    }
                }
            updateIfCurrent { it.copy(modelTestTotalMs = SystemClock.elapsedRealtime() - startedAt) }
        }
    }

    private fun modelEditError(error: Throwable): String? = when {
        error is DuplicateModelRoute -> context.getString(R.string.models_edit_duplicate)
        error is ModelEditConflict || (error is AndroidApplicationRuntime.RejectedMutation && error.code == "conflict") ->
            context.getString(R.string.models_edit_conflict)
        else -> null
    }

    fun clearEndpointSaveError() {
        pendingActivation = null
        _uiState.update { state ->
            if (state.endpointSaveError != null && state.connectionTestResult == state.endpointSaveError) {
                state.copy(endpointSaveError = null, connectionTestResult = null, connectionTestSucceeded = null)
            } else state.copy(endpointSaveError = null)
        }
    }

    // A committed save can still fail during activation. Retry the same profile
    // without writing its credentials or creating another profile.
    private var pendingActivation: Pair<ApiModelConfig, ModelInfo>? = null

    internal fun saveApiEndpoint(draft: EndpointConfigDraft, onSaved: () -> Unit) {
        val state = _uiState.value
        if (state.savingEndpoint || state.activatingModelId != null) return
        val editing = state.editingApiConfig
        val config = ApiModelConfig(draft.endpoint.trim(), draft.key, draft.model.trim(), draft.protocol, target = editing?.target)
        val catalog = draft.catalog
        editModelJob?.cancel()
        _uiState.update {
            it.copy(savingEndpoint = true, endpointSaveError = null, connectionTestResult = null, connectionTestSucceeded = null)
        }
        var committed = false
        launchCancellable(
            onError = { error ->
                val msg = (if (committed) null else modelEditError(error)) ?: failureMessageWithDetail(
                    context.getString(if (committed) R.string.models_saved_not_activated else R.string.models_endpoint_save_failed),
                    error, secrets = listOf(config.apiKey),
                )
                _uiState.update { it.copy(endpointSaveError = msg, connectionTestResult = msg, connectionTestSucceeded = false) }
                if (committed || error is ModelEditConflict) loadModels(silent = true)
            },
            onFinally = { _uiState.update { it.copy(savingEndpoint = false) } },
        ) {
            val pending = pendingActivation?.takeIf { it.first == config }
            val configured = pending?.second ?: modelRepo.saveApiModelConfig(config, catalog)
            committed = true
            val target = editing?.let {
                ModelProfileTarget(requireNotNull(configured.profileId), requireNotNull(configured.profileRevision))
            }
            pendingActivation = config.copy(target = target) to configured
            if (editing != null) _uiState.update { it.copy(editingApiConfig = editing.copy(target = target)) }
            modelInventoryJob?.cancel()
            val configuredModels = modelRepo.listSavedModels()
            _uiState.update { it.copy(configuredApiModels = configuredModels) }
            val resolved = requireNotNull(modelRepo.getApiModelConfigFor(configured)) { context.getString(R.string.models_saved_not_published) }
            configureOpenAiProvider(resolved, configured, "cloud")
            defaultModel.choose(configured)
            _uiState.update {
                it.copy(
                    selectedModelId = configured.selectionId, selectedModelSource = configured.source,
                    connectionTestResult = context.getString(R.string.models_endpoint_saved), connectionTestSucceeded = true,
                )
            }
            pendingActivation = null
            if (editing == null) connectionDraft.reset()
            onSaved()
            ModelsSwrCache.store(_uiState.value)
            loadConnectionInventory()
        }
    }

    fun saveExecutionCapabilities(model: ModelInfo, capabilities: ModelExecutionCapabilities, onResult: (String?) -> Unit) {
        launchCancellable(onError = { onResult(it.localizedMessage ?: context.getString(R.string.models_config_save_failed)) }) {
            modelRepo.updateModelExecutionCapabilities(model, capabilities)
            val refreshed = modelRepo.listSavedModels()
            _uiState.update { it.copy(configuredApiModels = refreshed) }
            if (model.selectionId == modelService.currentProfileId) {
                openAiProvider.config = openAiProvider.config?.copy(executionCapabilities = capabilities)
            }
            onResult(null)
        }
    }

    fun startLocalModel(model: ModelInfo) {
        if (_uiState.value.activatingModelId != null) return
        val record = installedLocalRecords.firstOrNull { it.id == model.id } ?: return
        val generation = ++activationGeneration
        _uiState.update { it.copy(activatingModelId = model.id, activatingModelSource = model.source) }
        launchCancellable(
            onError = { publishStatus(context.getString(R.string.models_test_failed_format, it.message.orEmpty()), false) },
            onFinally = { if (activationGeneration == generation) _uiState.update { it.copy(activatingModelId = null, activatingModelSource = null) } },
        ) {
            localLlamaProvider.start(record, modelParametersStore.loadLocalParameters(model.id, record.contextWindow))
            modelService.reconfigure(localLlamaProvider, model.id, "local")
            defaultModel.choose(model)
            _uiState.update {
                it.copy(
                    selectedModelId = model.selectionId, selectedModelSource = ModelInfo.ModelSource.Local, runningLocalModelId = model.id,
                    connectionTestResult = context.getString(R.string.models_model_activated_format, model.name), connectionTestSucceeded = true,
                )
            }
        }
    }

    fun openEditApiModel(model: ModelInfo) {
        if (_uiState.value.savingEndpoint) return
        editModelJob?.cancel()
        editModelJob = launchCancellable(onError = { error ->
            publishStatus(modelEditError(error) ?: failureMessageWithDetail(context.getString(R.string.models_config_load_failed), error), false)
            if (error is ModelEditConflict) loadModels(silent = true)
        }) {
            val config = modelRepo.getApiModelConfigFor(model) ?: throw ModelEditConflict()
            if (config.target == null) throw ModelEditConflict()
            _uiState.update { it.copy(editingApiConfig = config, endpointSaveError = null) }
        }
    }

    fun dismissEditApiModel() {
        editModelJob?.cancel()
        if (pendingActivation?.first?.target != null) pendingActivation = null
        _uiState.update { it.copy(editingApiConfig = null, endpointSaveError = null) }
    }

    fun stopLocalModel() {
        viewModelScope.launch {
            localLlamaProvider.stopAsync()
            if (_uiState.value.selectedModelSource == ModelInfo.ModelSource.Local) {
                modelService.usePlaceholder()
                defaultModel.forget(ModelInfo.ModelSource.Local)
                _uiState.update { it.copy(selectedModelId = null, selectedModelSource = null) }
                loadModels(silent = true)
            }
        }
    }

    fun deleteModel(model: ModelInfo) {
        if (model.source == ModelInfo.ModelSource.Local) { deleteLocalModel(model); return }
        if (model.source != ModelInfo.ModelSource.Cloud) return
        launchCancellable(onError = { error ->
            publishStatus(modelEditError(error) ?: context.getString(R.string.models_delete_failed_format, error.message.orEmpty()), false)
            if (error is ModelEditConflict) loadModels(silent = true)
        }) {
            val target = ModelProfileTarget(model.profileId ?: throw ModelEditConflict(), model.profileRevision ?: throw ModelEditConflict())
            withContext(Dispatchers.IO) { memoryProfileDataStore.deleteApiModelProfile(target) }
            modelInventoryJob?.cancel()
            val configuredModels = modelRepo.listSavedModels()
            val wasSelected = _uiState.value.selectedModelId == model.selectionId && _uiState.value.selectedModelSource == ModelInfo.ModelSource.Cloud
            if (wasSelected) { openAiProvider.config = null; modelService.usePlaceholder(); defaultModel.forget(ModelInfo.ModelSource.Cloud) }
            _uiState.update {
                it.copy(
                    configuredApiModels = configuredModels,
                    selectedModelId = if (wasSelected) null else it.selectedModelId,
                    selectedModelSource = if (wasSelected) null else it.selectedModelSource,
                )
            }
            ModelsSwrCache.store(_uiState.value)
            loadConnectionInventory()
        }
    }

    fun deleteUnlisted(file: DeviceModelStore.UnlistedFile) {
        launchCancellable(onError = { publishStatus(context.getString(R.string.models_delete_failed_format, it.message.orEmpty()), false) }) {
            deviceModelStore.deleteUnlisted(file); loadModels()
        }
    }

    fun deleteLocalModel(model: ModelInfo) {
        launchCancellable(onError = { publishStatus(context.getString(R.string.models_delete_failed_format, it.message.orEmpty()), false) }) {
            deviceModelStore.delete(model.id, _uiState.value.runningLocalModelId)
            val matchesDefault = defaultModel.current(listOf(model)) != null
            val wasSelected = _uiState.value.selectedModelId == model.selectionId && _uiState.value.selectedModelSource == ModelInfo.ModelSource.Local
            if (wasSelected) modelService.usePlaceholder()
            if (wasSelected || matchesDefault) defaultModel.forget(ModelInfo.ModelSource.Local)
            withContext(Dispatchers.IO) { applicationRuntime.deleteModelProfile(model.profileId ?: model.id, System.currentTimeMillis()) }
            loadModels()
        }
    }

    fun cancelLocalModelDownload() { deviceModelStore.cancelDownload() }

    fun downloadLocalModel(entry: DeviceModelCatalogEntry) {
        if (_uiState.value.downloadingModelId != null) return
        clearConnectionStatus()
        deviceModelStore.startDownload(entry, _uiState.value.downloadSource)
    }

    private fun invalidateWorkspace() { browseSequence++; browseJob?.cancel(); browseJob = null }

    private fun ModelsUiState.resetHost() = copy(
        subagentRouting = SubagentRoutingConfig(), subagentRoutingLoaded = false, subagentRoutingError = null, subagentRoutingSaving = false,
        workspaceGeneration = workspaceGeneration + 1,
        hostWorkspaceListing = null, hostWorkspaceLoading = false, hostWorkspaceError = null,
        hostWorkspaceRoot = null, hostDefaultWorkspaceDir = null, hostSharedRootDirs = emptyList(),
        hostIsScratchWorkspace = false, activeHostReachable = null,
        activeHostLatencyMs = null, activeHostTransportTag = null, hostModelNames = emptyList(),
        hostModelProfiles = emptyList(), hostDefaultModelName = null,
    )

    fun cancelWebHostConnection() { webHostConnectionJob?.cancel(); webHostConnectionJob = null }

    private fun clearActiveWebHostState(clearConnectionStatus: Boolean = false) {
        modelInventoryJob?.cancel()
        subagentRoutingGeneration++
        val wasSelected = _uiState.value.selectedModelSource == ModelInfo.ModelSource.WebHost
        if (modelService.currentModelSource == "web-host") modelService.usePlaceholder()
        webAgentProvider.config = null
        invalidateWorkspace()
        _uiState.update {
            it.resetHost().copy(
                webHostUrl = "", webHostToken = "", webHostCertificateSha256 = "", webHostModel = null,
                activeWebHostId = null, verifiedHostTransport = null, subagentRoutingSaving = false, subagentRoutingError = null,
                connectionTestResult = if (clearConnectionStatus) null else it.connectionTestResult,
                connectionTestSucceeded = if (clearConnectionStatus) null else it.connectionTestSucceeded,
                selectedModelId = if (wasSelected) null else it.selectedModelId,
                selectedModelSource = if (wasSelected) null else it.selectedModelSource,
            )
        }
    }

    fun disconnectWebHost() {
        val state = _uiState.value
        cancelWebHostConnection()
        forgetWebHost(state.activeWebHostId, disconnect = true)
    }

    fun switchWebHost(hostId: String) {
        if (_uiState.value.switchingWebHostId != null) return
        cancelWebHostConnection()
        modelInventoryJob?.cancel()
        hostProbeJob?.cancel()
        subagentRoutingGeneration++
        invalidateWorkspace()
        _uiState.update { it.resetHost().copy(switchingWebHostId = hostId, subagentRoutingSaving = false, subagentRoutingError = null) }
        launchCancellable(
            onError = { publishStatus(webHostConnectionMessage(context, it), false) },
            onFinally = { _uiState.update { it.copy(switchingWebHostId = null) }; loadModels() },
        ) {
            val switched = prefs.selectActiveWebHost(hostId) ?: run {
                publishStatus(context.getString(R.string.host_roster_switch_failed), false); return@launchCancellable
            }
            webAgentProvider.config = null
            if (modelService.currentModelSource == "web-host") configureWebHostProvider()
            val saved = prefs.listSavedWebHosts()
            val targetName = saved.firstOrNull { it.id == hostId && it.identity == switched.identity }?.computerName
                ?: context.getString(R.string.models_web_host)
            invalidateWorkspace()
            _uiState.update {
                it.resetHost().copy(
                    webHostUrl = switched.address, webHostToken = switched.token, webHostCertificateSha256 = switched.pin,
                    activeWebHostId = hostId, savedWebHosts = saved, verifiedHostTransport = null,
                )
            }
            publishStatus(context.getString(R.string.host_roster_switched, targetName), true)
        }
    }

    fun removeSavedWebHost(hostId: String) = forgetWebHost(hostId, disconnect = false)

    private var removingHost = false

    private fun forgetWebHost(hostId: String?, disconnect: Boolean) {
        if (removingHost) return
        val state = _uiState.value
        removingHost = true
        launchCancellable(
            onError = { publishStatus(context.getString(R.string.chat_save_failed), false) },
            onFinally = { removingHost = false },
        ) {
            // A freshly verified profile can be visible before the inventory reload completes.
            val host = state.savedWebHosts.singleOrNull { it.id == hostId && (!disconnect || it.address == state.webHostUrl) }
                ?: prefs.listSavedWebHosts().single { disconnect && it.id == hostId && it.address == state.webHostUrl }
            withContext(NonCancellable) {
                val wasActive = prefs.removeWebHost(host, disconnect, tailcatTransport::forgetRelayTunnel)
                if (wasActive && _uiState.value.activeWebHostId == host.id) clearActiveWebHostState(clearConnectionStatus = disconnect)
                _uiState.update { current -> current.copy(savedWebHosts = current.savedWebHosts.filterNot { it.id == host.id }) }
            }
            if (!disconnect) publishStatus(context.getString(R.string.host_roster_removed), true)
            loadModels()
        }
    }

    fun renameSavedWebHost(hostId: String, name: String) {
        launchCancellable(
            onError = { publishStatus(context.getString(R.string.chat_save_failed), false) },
        ) {
            prefs.renameWebHost(hostId, name)
            _uiState.update { it.copy(savedWebHosts = prefs.listSavedWebHosts()) }
        }
    }

    private fun showDiscoveryError() = publishStatus(context.getString(R.string.host_lan_unavailable), false)

    fun stopLanDiscovery() {
        lanStart?.cancel()
        lanStart = null
        if (lanHostDiscovery.isInitialized()) lanHostDiscovery.value.stop()
    }

    fun toggleLanDiscovery() {
        if (_uiState.value.lanDiscoverySearching || lanStart?.isActive == true) {
            stopLanDiscovery()
            return
        }
        clearConnectionStatus()
        lanStart = launchCancellable(onError = { showDiscoveryError() }) {
            val discovery = withContext(Dispatchers.IO) { lanHostDiscovery.value }
            discovery.start()
        }
    }

    fun browseActiveHostWorkspaceDirectories(path: String? = null) {
        val state = _uiState.value
        if (state.switchingWebHostId != null) return
        invalidateWorkspace()
        val sequence = browseSequence
        fun current(value: ModelsUiState) = sequence == browseSequence &&
            value.workspaceGeneration == state.workspaceGeneration && value.activeWebHostId == state.activeWebHostId &&
            value.webHostUrl == state.webHostUrl && value.webHostToken == state.webHostToken &&
            value.webHostCertificateSha256 == state.webHostCertificateSha256
        if (state.webHostUrl.isBlank() || state.webHostToken.isBlank()) {
            _uiState.update { it.copy(hostWorkspaceLoading = false, hostWorkspaceError = context.getString(R.string.models_error_web_host_config_required)) }
            return
        }
        _uiState.update { it.copy(hostWorkspaceLoading = true, hostWorkspaceError = null) }
        browseJob = launchCancellable(onError = { error ->
            _uiState.update {
                if (!current(it)) it else it.copy(
                    hostWorkspaceLoading = false,
                    hostWorkspaceError = (error as? com.nola.data.remote.api.WebHostStatusException)
                        ?.canonicalError?.userMessage?.takeIf(String::isNotBlank)
                        ?: context.getString(R.string.host_workspace_load_failed),
                )
            }
        }) {
            val listing = withContext(Dispatchers.IO) {
                webHostApi.listWorkspaceDirectories(state.webHostUrl, state.webHostToken, path, state.webHostCertificateSha256)
            }
            _uiState.update {
                if (!current(it)) it else it.copy(
                    hostWorkspaceListing = listing, hostWorkspaceLoading = false, hostWorkspaceError = null,
                    hostWorkspaceRoot = it.hostWorkspaceRoot?.takeIf { r -> r.isNotBlank() }
                        ?: listing.defaultWorkspaceDir?.takeIf { r -> r.isNotBlank() } ?: listing.path.takeIf { r -> r.isNotBlank() },
                    hostIsScratchWorkspace = if (it.hostWorkspaceRoot.isNullOrBlank()) listing.isScratchWorkspace else it.hostIsScratchWorkspace,
                )
            }
        }
    }

    fun clearHostWorkspaceError() { _uiState.update { it.copy(hostWorkspaceError = null) } }

    private fun probeInactiveSavedWebHosts(hosts: List<SavedWebHostProfile>, activeHostId: String?, retry: Boolean) {
        hostProbeJob?.cancel()
        val inactive = hosts.filter { it.id != activeHostId }
        if (inactive.isEmpty()) return
        hostProbeJob = viewModelScope.launch {
            for (savedHost in inactive) {
                val cfg = withContext(Dispatchers.IO) { prefs.savedWebHostConfiguration(savedHost.id) }
                val status = if (cfg == null || cfg.token.isBlank()) {
                    // A restored roster may outlive the Keystore credentials.
                    // There's nothing to probe or switch to until paired again.
                    HostProbeStatus(online = false, needsPairing = true)
                } else {
                    if (cfg.address != savedHost.address || cfg.identity != savedHost.identity || cfg.pin != savedHost.pin) continue
                    val probe = probeHost(cfg.address, cfg.token, cfg.pin, 2_000, retry = retry)
                    if (probe.settings != null) {
                        prefs.updateWebHostMetadata(
                            id = savedHost.id, workspaceRoot = probe.workspaceRoot,
                            observedIdentity = probe.settings.hostIdentity?.id, reportedName = probe.settings.hostIdentity.reportedNameFor(cfg.identity),
                            modelNames = probe.modelNames.takeIf { it.isNotEmpty() },
                            lastLatencyMs = probe.latencyMs, lastTransportTag = probe.transportTag,
                        )
                    }
                    HostProbeStatus(probe.settings != null, probe.latencyMs, probe.transportTag)
                }
                _uiState.update { current ->
                    if ((current.activeWebHostId == savedHost.id && current.webHostModel != null) ||
                        current.savedWebHosts.none { it.id == savedHost.id && it.identity == savedHost.identity }) current
                    else current.copy(hostReachability = current.hostReachability + (savedHost.id to status))
                }
            }
        }
    }

    override fun onCleared() { stopLanDiscovery(); super.onCleared() }

    fun saveWebHostConfig(
        url: String, token: String, certificateSha256: String,
        importedHostIdentity: String? = null, onCommitting: () -> Unit = {},
        onComplete: (Boolean, String) -> Unit = { _, _ -> },
        selectAsDefault: Boolean = true,
    ) {
        fun failConfig(resId: Int) { val msg = context.getString(resId); publishStatus(msg, false); onComplete(false, msg) }
        val invitation = if ('#' in url || url.startsWith("nola-worker-relay:", true)) {
            when (val result = MobileInvitation.read(url)) {
                is MobileInvitation.Ready -> result
                is MobileInvitation.Failure -> { failConfig(result.message); return }
            }
        } else null
        val isRelayPairing = invitation != null
        if (url.isBlank() || (!isRelayPairing && token.isBlank())) { failConfig(R.string.models_error_web_host_config_required); return }
        val normalizedPin = if (isRelayPairing) "" else (normalizeCertificateSha256(certificateSha256) ?: run { failConfig(R.string.models_error_invalid_certificate_pin); return })
        if (!isRelayPairing && !isAllowedWebHostTransport(url)) { failConfig(R.string.models_error_public_http_forbidden); return }
        if (!isRelayPairing && normalizedPin.isNotEmpty() && !url.trim().startsWith("https://", ignoreCase = true)) { failConfig(R.string.models_error_certificate_pin_requires_https); return }

        webHostConnectionJob?.cancel()
        var verifyingPairedHost = false
        webHostConnectionJob = launchCancellable(onError = { e ->
            if (isRelayPairing) {
                android.util.Log.w("ModelsViewModel", "Relay host verification failed (${e::class.java.simpleName}): ${e.message}")
            }
            val message = when {
                isRelayPairing && e is AndroidApplicationRuntime.RejectedMutation ->
                    context.getString(if (e.code == "invalid_params") R.string.models_host_invite_invalid else R.string.models_host_relay_failed)
                isRelayPairing && (e is com.nola.data.remote.api.WebHostStatusException || e is java.io.IOException) ->
                    context.getString(R.string.models_host_relay_failed)
                e is java.net.SocketTimeoutException -> context.getString(R.string.models_error_host_timeout)
                else -> webHostConnectionMessage(context, e, verifyingPairedHost)
            }
            publishStatus(message, false)
            onComplete(false, message)
        }) {
            val normalizedUrl = invitation?.let { relayLogicalOrigin(it.room) } ?: normalizeWebHostBaseUrl(url)
            val previousIdentity = prefs.listSavedWebHosts()
                .firstOrNull { sameWebHostDestination(it.address, normalizedUrl) }?.identity.orEmpty()
            verifyingPairedHost = previousIdentity.isNotEmpty()
            val started = SystemClock.elapsedRealtime()
            var opened: AndroidApplicationRuntime.RelayClientTunnelInfo? = null
            val effectiveToken: String
            val probe: HostProbeOutcome
            val identity: String
            try {
                val settings = withTimeoutOrNull(55_000) {
                    if (invitation != null) {
                        // Verify the candidate on its own loopback endpoint. Live requests keep
                        // using the saved pairing until Core and the host both accept this one.
                        withContext(Dispatchers.IO) { opened = applicationRuntime.startRelayClientTunnel(invitation.link) }
                        val candidate = checkNotNull(opened)
                        check(candidate.logicalOrigin == normalizedUrl && candidate.roomId == invitation.room)
                        webHostApi.getAgentSettings(candidate.localOrigin, candidate.localAccessToken, "", modelsOnly = true, retry = true)
                    } else {
                        tailcatTransport.withDraftPairing(normalizedUrl, token.trim(), importedHostIdentity ?: previousIdentity, normalizedPin) {
                            webHostApi.getAgentSettings(normalizedUrl, token.trim(), normalizedPin, modelsOnly = true, retry = true)
                        }
                    }
                } ?: throw java.net.SocketTimeoutException()
                effectiveToken = opened?.localAccessToken ?: token.trim()
                identity = verifyWebHostConnection(previousIdentity, importedHostIdentity) { settings }
                probe = hostProbeOutcome(normalizedUrl, settings, (SystemClock.elapsedRealtime() - started).coerceAtLeast(1L).toInt())
                // Cancellation is accepted until verification finishes. Once the user sees
                // "Saving", commit the profile and any requested default together.
                currentCoroutineContext().ensureActive()
                onCommitting()
                withContext(NonCancellable) {
                    prefs.saveWebHostConfig(
                        normalizedUrl, effectiveToken, normalizedPin, verifiedHostId = identity,
                        relayInvitation = invitation?.link, selectAsDefault = selectAsDefault,
                        reportedName = settings.hostIdentity.reportedNameFor(identity),
                    ) { retired ->
                        for (origin in retired) tailcatTransport.forgetRelayTunnel(origin)
                        opened?.let { tailcatTransport.useVerifiedRelay(it) }
                    }
                }
            } finally {
                opened?.let(tailcatTransport::discardUnpairedRelay)
            }
            val (roster, configuration) = prefs.webHostSnapshot()
            val saved = checkNotNull(configuration)
            val savedId = roster.activeHostId
            check(saved.identity == identity && saved.token == effectiveToken && saved.pin == normalizedPin &&
                sameWebHostDestination(saved.address, normalizedUrl))
            modelInventoryJob?.cancel()
            hostProbeJob?.cancel()
            subagentRoutingGeneration++
            val previous = webAgentProvider.config
            if (previous != null && previous.expectedHostId == saved.identity &&
                previous.hostBaseUrl == saved.address && previous.pinnedCertificateSha256 == saved.pin) {
                webAgentProvider.config = previous.copy(token = saved.token)
            } else {
                webAgentProvider.config = null
                if (modelService.currentModelSource == "web-host") modelService.usePlaceholder()
            }
            val profiles = roster.hosts
            val hostDisplay = profiles.firstOrNull { it.id == savedId && it.identity == identity }?.computerName
                ?: probe.settings?.hostIdentity.reportedNameFor(identity)
                ?: context.getString(R.string.models_web_host)
            val hostModel = ModelInfo("web-host", hostDisplay, ModelInfo.ModelSource.WebHost)
            val successMessage = context.getString(if (selectAsDefault) R.string.models_web_host_default_verified else R.string.information_host_connected)
            invalidateWorkspace()
            _uiState.update {
                it.resetHost().copy(
                    activeWebHostId = savedId, savedWebHosts = profiles, webHostUrl = saved.address, webHostToken = saved.token, webHostCertificateSha256 = saved.pin,
                    selectedModelId = if (selectAsDefault) hostModel.id else it.selectedModelId,
                    selectedModelSource = if (selectAsDefault) ModelInfo.ModelSource.WebHost else it.selectedModelSource,
                    webHostModel = hostModel, connectionTestResult = successMessage, connectionTestSucceeded = true,
                ).withHostProbe(savedId, probe, null, preserveTransport = false)
            }
            loadInventory(silent = true, verified = VerifiedProbe(savedId, saved, probe))
            onComplete(true, successMessage)
        }
    }

    private suspend fun loadParameterSnapshotFor(model: ModelInfo): ModelParametersStore.ParameterSnapshot =
        if (model.source == ModelInfo.ModelSource.Local) {
            val contextWindow = installedLocalRecords.firstOrNull { it.id == model.id }?.contextWindow ?: 4096
            modelParametersStore.loadLocalParameterSnapshot(model.id, model.name, contextWindow)
        } else {
            modelParametersStore.loadParameterSnapshot(model.parameterProfileId)
        }

    fun openParameters(model: ModelInfo) {
        launchCancellable(onError = { publishStatus(it.localizedMessage ?: context.getString(R.string.models_error_model_unavailable), false) }) {
            val snapshot = loadParameterSnapshotFor(model)
            _uiState.update {
                it.copy(
                    showParameters = true, parameterTarget = model, parameters = snapshot.parameters, parameterSnapshot = snapshot,
                    parameterError = null, savingParameters = false, parameterEditorVersion = it.parameterEditorVersion + 1,
                )
            }
        }
    }

    fun openHostMessagingManagement(target: String, onReady: (String) -> Unit) {
        val state = _uiState.value
        if (state.openingHostManagement) return
        if (state.webHostUrl.isBlank() || state.webHostToken.isBlank()) {
            publishStatus(context.getString(R.string.models_error_web_host_config_required), false); return
        }
        _uiState.update { it.copy(openingHostManagement = true) }
        launchCancellable(
            onError = { publishStatus(webHostConnectionMessage(context, it), false) },
            onFinally = { _uiState.update { it.copy(openingHostManagement = false) } },
        ) {
            val paired = prefs.pairedWebHost() ?: run {
                publishStatus(context.getString(R.string.models_error_web_host_config_required), false); return@launchCancellable
            }
            if (isRelayLogicalOrigin(paired.address)) {
                publishStatus(context.getString(R.string.models_host_relay_manage), false)
                return@launchCancellable
            }
            val url = webHostApi.requestWebManagementUrl(paired.address, paired.token, target, paired.pin)
            val current = prefs.pairedWebHost()
            if (current != null && paired.identity == current.identity && paired.address == current.address &&
                paired.pin == current.pin && paired.token == current.token) onReady(url)
            else publishStatus(context.getString(R.string.models_error_web_host_config_required), false)
        }
    }

    fun reportHostManagementLaunchFailure(error: Throwable) {
        publishStatus(error.localizedMessage?.takeIf { it.isNotBlank() } ?: context.getString(R.string.models_error_web_host_config_required), false)
    }

    fun closeParameters() {
        _uiState.update { it.copy(showParameters = false, parameterTarget = null, parameterSnapshot = null, parameterError = null) }
    }

    fun reloadParameters() {
        val current = _uiState.value
        val target = current.parameterTarget ?: return
        val baseline = current.parameterSnapshot ?: return
        if (current.savingParameters) return
        _uiState.update { it.copy(savingParameters = true) }
        launchCancellable(
            onError = { error ->
                _uiState.update { s -> if (s.parameterSnapshot !== baseline) s else s.copy(parameterError = error.localizedMessage ?: context.getString(R.string.models_error_model_unavailable)) }
            },
            onFinally = { _uiState.update { s -> if (s.parameterSnapshot !== baseline) s else s.copy(savingParameters = false) } },
        ) {
            val refreshed = loadParameterSnapshotFor(target)
            _uiState.update { it.acceptParameterReload(baseline, refreshed) }
        }
    }

    fun updateParameters(params: ModelParameters) {
        val target = _uiState.value.parameterTarget ?: return
        val snapshot = _uiState.value.parameterSnapshot ?: return
        if (_uiState.value.savingParameters) return
        _uiState.update { it.copy(savingParameters = true, parameterError = null) }
        viewModelScope.launch {
            try {
                modelParametersStore.saveParameters(snapshot, params)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                if (_uiState.value.parameterSnapshot === snapshot) {
                    _uiState.update { it.copy(parameterError = error.localizedMessage ?: context.getString(R.string.models_error_model_unavailable)) }
                }
                return@launch
            } finally {
                if (_uiState.value.parameterSnapshot === snapshot) _uiState.update { it.copy(savingParameters = false) }
            }
            if (_uiState.value.parameterSnapshot !== snapshot) return@launch
            _uiState.update { it.copy(parameters = params) }
            closeParameters()
            when (target.source) {
                ModelInfo.ModelSource.Cloud -> {
                    if (target.id == modelService.currentModelId && target.profileId == modelService.currentProfileId) {
                        openAiProvider.config = openAiProvider.config?.withParameters(params)
                    }
                }
                ModelInfo.ModelSource.Local -> {
                    if (_uiState.value.runningLocalModelId == target.id) {
                        val record = installedLocalRecords.firstOrNull { it.id == target.id } ?: return@launch
                        val clamped = params.copy(maxContextTokens = params.maxContextTokens.coerceIn(512, record.contextWindow.coerceAtLeast(512)))
                        try { localLlamaProvider.start(record, clamped) }
                        catch (cancelled: CancellationException) { throw cancelled }
                        catch (error: Throwable) { publishStatus(context.getString(R.string.models_test_failed_format, error.message.orEmpty()), false) }
                    }
                }
                ModelInfo.ModelSource.WebHost -> Unit
            }
        }
    }

    private suspend fun configureOpenAiProvider(config: ApiModelConfig, model: ModelInfo, source: String) {
        val params = modelParametersStore.loadParameters(model.parameterProfileId)
        openAiProvider.config = modelTestCloudConfiguration(config, model, params)
        modelService.reconfigure(openAiProvider, model.id, source, model.profileId)
    }

    private suspend fun configureWebHostProvider(): Boolean {
        val host = prefs.pairedWebHost() ?: return false
        webAgentProvider.config = WebAgentProvider.Config(
            hostBaseUrl = host.address, token = host.token, maxIterations = 0,
            expectedHostId = host.identity, clientId = prefs.getOrCreateClientUuid(), pinnedCertificateSha256 = host.pin,
        )
        modelService.reconfigure(webAgentProvider, "web-host", "web-host")
        return true
    }

    private fun publishStatus(message: String, succeeded: Boolean) {
        _uiState.update { it.copy(connectionTestResult = message, connectionTestSucceeded = succeeded) }
    }

    private fun String.toModelSource(): ModelInfo.ModelSource? = when (this) {
        "local" -> ModelInfo.ModelSource.Local
        "cloud" -> ModelInfo.ModelSource.Cloud
        "web-host" -> ModelInfo.ModelSource.WebHost
        else -> null
    }
}
