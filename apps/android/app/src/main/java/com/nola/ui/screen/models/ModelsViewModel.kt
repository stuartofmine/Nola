package com.nola.ui.screen.models

import android.content.Context
import android.os.SystemClock
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import com.nola.R
import com.nola.data.local.datastore.ModelParametersStore
import com.nola.data.local.datastore.PreferenceDataStore
import com.nola.data.repository.ModelRepository
import com.nola.data.repository.ApiModelConfig
import com.nola.data.remote.api.normalizeCertificateSha256
import com.nola.data.remote.api.isAllowedWebHostTransport
import com.nola.data.remote.dto.MessagingStatusDto
import com.nola.domain.model.ModelWireProtocol
import com.nola.domain.model.ModelInfo
import com.nola.domain.model.ModelInput
import com.nola.domain.model.ModelParameters
import com.nola.llm.ModelService
import com.nola.llm.local.DeviceModelRecord
import com.nola.llm.local.DeviceModelStore
import com.nola.llm.local.DeviceModelCatalog
import com.nola.llm.local.DeviceModelCatalogEntry
import com.nola.llm.local.LocalModelDownloadSource
import com.nola.llm.provider.LocalLlamaProvider
import com.nola.llm.provider.LocalModelRuntimeState
import com.nola.llm.provider.OpenAiProvider
import com.nola.llm.provider.WebAgentProvider
import dagger.hilt.android.lifecycle.HiltViewModel
import dagger.hilt.android.qualifiers.ApplicationContext
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import javax.inject.Inject

data class HostProbeStatus(
    val online: Boolean,
    val latencyMs: Int? = null,
    val transportTag: String? = null,
)

data class ModelsUiState(
    val connectionInventory: com.nola.data.repository.ModelConnectionInventory? = null,
    val connectionInventoryLoading: Boolean = false,
    val connectionInventoryFailed: Boolean = false,
    val officialModels: List<ModelInfo> = emptyList(),
    val configuredApiModels: List<ModelInfo> = emptyList(),
    val unlistedFiles: List<DeviceModelStore.UnlistedFile> = emptyList(),
    val installedLocalModels: List<ModelInfo> = emptyList(),
    val deviceCatalog: List<DeviceModelCatalogEntry> = DeviceModelCatalog.entries,
    val downloadSource: LocalModelDownloadSource = DeviceModelCatalog.defaultSource(),
    val downloadingModelId: String? = null,
    val downloadProgress: Float? = null,
    val webHostModel: ModelInfo? = null,
    val isLoading: Boolean = false,
    val hasLoaded: Boolean = false,
    val selectedModelId: String? = null,
    val selectedModelSource: ModelInfo.ModelSource? = null,
    val testingConnection: Boolean = false,
    val connectionTestResult: String? = null,
    val connectionTestSucceeded: Boolean? = null,
    val activatingModelId: String? = null,
    val activatingModelSource: ModelInfo.ModelSource? = null,
    val apiEndpoint: String = "",
    val apiKey: String = "",
    val savingEndpoint: Boolean = false,
    val endpointSaveError: String? = null,
    val editingApiConfig: com.nola.data.repository.ApiModelConfig? = null,
    val apiModel: String = "",
    val apiWireProtocol: ModelWireProtocol = ModelWireProtocol.ChatCompletions,
    val webHostUrl: String = "",
    val webHostToken: String = "",
    val webHostCertificateSha256: String = "",
    val savedWebHosts: List<com.nola.data.local.datastore.SavedWebHostProfile> = emptyList(),
    val activeWebHostId: String? = null,
    val hostModelNames: List<String> = emptyList(),
    val hostModelProfiles: List<com.nola.data.remote.dto.HostModelProfileDto> = emptyList(),
    val hostDefaultModelName: String? = null,
    val hostWorkspaceRoot: String? = null,
    val hostDefaultWorkspaceDir: String? = null,
    val hostSharedRootDirs: List<String> = emptyList(),
    val hostIsScratchWorkspace: Boolean = false,
    val switchingWebHostId: String? = null,
    val hostMessaging: MessagingStatusDto? = null,
    val verifiedHostTransport: com.nola.data.remote.dto.VerifiedHostTransport? = null,
    val activeHostOnline: Boolean = false,
    val activeHostLatencyMs: Int? = null,
    val activeHostTransportTag: String? = null,
    val hostReachability: Map<String, HostProbeStatus> = emptyMap(),
    val lanDiscoverySearching: Boolean = false,
    val discoveredLanHosts: List<com.nola.data.remote.DiscoveredLanHost> = emptyList(),
    val workspaceGeneration: Long = 0,
    val hostWorkspaceListing: com.nola.data.remote.api.HostWorkspaceDirectoryListing? = null,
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
    val chatGptPlan: com.nola.data.local.AndroidApplicationRuntime.ChatGptPlanStatus? = null,
    val chatGptPlanBusy: Boolean = false,
    val chatGptPlanError: String? = null,
    val subagentRouting: com.nola.data.local.SubagentRoutingConfig = com.nola.data.local.SubagentRoutingConfig(),
    val subagentRoutingLoaded: Boolean = false,
    val subagentRoutingSaving: Boolean = false,
    val subagentRoutingError: String? = null,
)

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
    executionCapabilities = model.executionCapabilities,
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
        snapshot = state.copy(
            hasLoaded = true,
            isLoading = false,
            connectionInventoryLoading = false,
            connectionInventoryFailed = false,
            testingConnection = false,
            connectionTestResult = null,
            connectionTestSucceeded = null,
            activatingModelId = null,
            activatingModelSource = null,
            savingEndpoint = false,
            endpointSaveError = null,
            editingApiConfig = null,
            switchingWebHostId = null,
            lanDiscoverySearching = false,
            hostWorkspaceLoading = false,
            hostWorkspaceError = null,
            openingHostManagement = false,
            showParameters = false,
            parameterTarget = null,
            parameterSnapshot = null,
            savingParameters = false,
            parameterError = null,
            modelTestTarget = null,
            modelTestRunning = false,
            modelTestError = null,
            chatGptPlanBusy = false,
            chatGptPlanError = null,
            subagentRoutingSaving = false,
            subagentRoutingError = null,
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
    private val webHostApi: com.nola.data.remote.api.WebHostApiService,
    private val tailcatTransport: com.nola.data.remote.api.NolaTailcatTransport,
    private val applicationRuntime: com.nola.data.local.AndroidApplicationRuntime,
    private val memoryProfileDataStore: com.nola.data.local.datastore.MemoryProfileDataStore,
    @ApplicationContext private val context: Context
) : ViewModel() {
    private val connections = com.nola.data.repository.ModelConnectionRepository(applicationRuntime)

    // Keep credentials in memory while the user visits another tab.
    internal val connectionDraft = EndpointConfigDraft("", "", "", ModelWireProtocol.ChatCompletions)
    private val _uiState = MutableStateFlow(ModelsSwrCache.snapshot ?: ModelsUiState())
    val uiState: StateFlow<ModelsUiState> = _uiState.asStateFlow()
    private var installedLocalRecords: List<DeviceModelRecord> = emptyList()
    private var modelTestJob: Job? = null
    private var modelTestGeneration = 0L
    private var activationGeneration = 0L
    private var subagentRoutingGeneration = 0L
    private var hostProbeJob: Job? = null
    private var chatGptPollJob: Job? = null
    private val lanHostDiscovery by lazy { com.nola.data.remote.AndroidLanHostDiscovery(context) }

    fun loadChatGptPlanStatus() {
        viewModelScope.launch {
            withContext(Dispatchers.IO) { runCatching { applicationRuntime.chatgptPlanStatus() } }.onSuccess { status ->
                _uiState.update { it.copy(chatGptPlan = status, chatGptPlanError = status.error) }
                ModelsSwrCache.store(_uiState.value)
                if (status.state == "pending") startChatGptPolling()
            }
        }
    }

    private fun runChatGptPlanAction(
        action: String,
        attemptId: String? = null,
        fallbackErrorRes: Int? = null,
        onSuccess: (com.nola.data.local.AndroidApplicationRuntime.ChatGptPlanStatus) -> Unit = {},
    ) {
        _uiState.update { it.copy(chatGptPlanBusy = true, chatGptPlanError = null) }
        viewModelScope.launch {
            withContext(Dispatchers.IO) {
                runCatching { applicationRuntime.chatgptPlanAction(action, attemptId) }
            }.onSuccess { status ->
                _uiState.update { it.copy(chatGptPlan = status, chatGptPlanBusy = false, chatGptPlanError = status.error) }
                onSuccess(status)
            }.onFailure { err ->
                _uiState.update {
                    it.copy(chatGptPlanBusy = false, chatGptPlanError = err.message ?: fallbackErrorRes?.let(context::getString))
                }
            }
        }
    }

    fun startChatGptSignIn(onOpenUrl: (String) -> Unit) = runChatGptPlanAction(
        action = "start",
        fallbackErrorRes = R.string.models_chatgpt_signin_failed,
    ) { status ->
        status.authorizationUrl?.takeIf { it.startsWith("https://") }?.let(onOpenUrl)
        startChatGptPolling()
    }

    private fun startChatGptPolling() {
        chatGptPollJob?.cancel()
        chatGptPollJob = viewModelScope.launch {
            repeat(180) {
                kotlinx.coroutines.delay(1000)
                val status = withContext(Dispatchers.IO) {
                    runCatching { applicationRuntime.chatgptPlanStatus() }.getOrNull()
                } ?: return@repeat
                _uiState.update { it.copy(chatGptPlan = status, chatGptPlanError = status.error) }
                if (status.state != "pending") return@launch
            }
        }
    }

    fun cancelChatGptSignIn() {
        chatGptPollJob?.cancel()
        val attemptId = _uiState.value.chatGptPlan?.attemptId
        viewModelScope.launch {
            withContext(Dispatchers.IO) {
                runCatching { applicationRuntime.chatgptPlanAction("cancel", attemptId) }.getOrNull()
            }?.let { status -> _uiState.update { it.copy(chatGptPlan = status, chatGptPlanBusy = false) } }
        }
    }

    fun refreshChatGptModels() = runChatGptPlanAction("refresh-models")

    fun disconnectChatGptAccount() {
        chatGptPollJob?.cancel()
        runChatGptPlanAction("disconnect")
    }

    fun selectChatGptModel(modelId: String, modelName: String) =
        selectModel(ModelInfo(id = modelId, name = modelName, source = ModelInfo.ModelSource.Cloud, profileId = modelId))

    private data class RemoteSubagentRoutingTarget(
        val hostBaseUrl: String,
        val token: String,
        val pinnedCertificateSha256: String,
    )

    private fun activeOnlineWebHostTarget(state: ModelsUiState = _uiState.value): RemoteSubagentRoutingTarget? {
        if (!state.activeHostOnline) return null
        val url = state.webHostUrl.trim()
        val token = state.webHostToken.trim()
        if (url.isEmpty() || token.isEmpty()) return null
        return RemoteSubagentRoutingTarget(
            hostBaseUrl = url,
            token = token,
            pinnedCertificateSha256 = state.webHostCertificateSha256,
        )
    }

    private suspend fun loadSubagentRoutingConfig(
        remoteTarget: RemoteSubagentRoutingTarget?,
    ): com.nola.data.local.SubagentRoutingConfig = if (remoteTarget != null) {
        webHostApi.getSubagentRoutingConfig(
            hostBaseUrl = remoteTarget.hostBaseUrl,
            token = remoteTarget.token,
            pinnedCertificateSha256 = remoteTarget.pinnedCertificateSha256,
        )
    } else {
        applicationRuntime.subagentRoutingConfig()
    }

    fun setDefaultSubagentModel(modelId: String?) = updateSubagentRouting { it.copy(defaultSubagentModel = modelId) }

    fun setFastModel(modelId: String?) = updateSubagentRouting { it.copy(fastModel = modelId) }

    fun setStrongModel(modelId: String?) = updateSubagentRouting { it.copy(strongModel = modelId) }

    fun reloadSubagentRouting() {
        val state = _uiState.value
        if (state.subagentRoutingSaving) return
        val remoteTarget = activeOnlineWebHostTarget(state)
        if (remoteTarget == null && state.webHostUrl.isNotBlank() && state.webHostToken.isNotBlank()) {
            loadModels()
            return
        }
        val generation = ++subagentRoutingGeneration
        _uiState.update {
            it.copy(
                subagentRoutingSaving = true,
                subagentRoutingError = null,
            )
        }
        viewModelScope.launch {
            try {
                val loaded = withContext(Dispatchers.IO) {
                    loadSubagentRoutingConfig(remoteTarget)
                }
                if (subagentRoutingGeneration == generation) {
                    _uiState.update {
                        it.copy(
                            subagentRouting = loaded,
                            subagentRoutingLoaded = true,
                            subagentRoutingSaving = false,
                            subagentRoutingError = null,
                        )
                    }
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Throwable) {
                val message = error.message?.takeIf { it.isNotBlank() }
                    ?: context.getString(R.string.models_subagent_routing_load_failed)
                if (subagentRoutingGeneration == generation) {
                    _uiState.update {
                        it.copy(
                            subagentRoutingSaving = false,
                            subagentRoutingError = message,
                        )
                    }
                }
            }
        }
    }

    private fun updateSubagentRouting(
        transform: (com.nola.data.local.SubagentRoutingConfig) -> com.nola.data.local.SubagentRoutingConfig,
    ) {
        val state = _uiState.value
        val previous = state.subagentRouting
        val target = transform(previous).normalized()
        if (target == previous && state.subagentRoutingError == null) return
        val remoteTarget = activeOnlineWebHostTarget(state)
        val generation = ++subagentRoutingGeneration
        _uiState.update {
            it.copy(
                subagentRouting = target,
                subagentRoutingSaving = true,
                subagentRoutingError = null,
            )
        }
        viewModelScope.launch {
            try {
                val saved = withContext(Dispatchers.IO) {
                    if (remoteTarget != null) {
                        val remoteSaved = webHostApi.saveSubagentRoutingConfig(
                            hostBaseUrl = remoteTarget.hostBaseUrl,
                            token = remoteTarget.token,
                            config = target,
                            pinnedCertificateSha256 = remoteTarget.pinnedCertificateSha256,
                        )
                        runCatching { applicationRuntime.saveSubagentRoutingConfig(remoteSaved) }
                        remoteSaved
                    } else {
                        applicationRuntime.saveSubagentRoutingConfig(target)
                    }
                }
                if (subagentRoutingGeneration == generation) {
                    _uiState.update {
                        it.copy(
                            subagentRouting = saved,
                            subagentRoutingLoaded = true,
                            subagentRoutingSaving = false,
                            subagentRoutingError = null,
                        )
                    }
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Throwable) {
                val message = error.message?.takeIf { it.isNotBlank() }
                    ?: context.getString(R.string.models_subagent_routing_save_failed)
                if (subagentRoutingGeneration == generation) {
                    val reverted = try {
                        withContext(Dispatchers.IO) { loadSubagentRoutingConfig(remoteTarget) }
                    } catch (cancelled: CancellationException) {
                        throw cancelled
                    } catch (_: Throwable) {
                        previous
                    }
                    _uiState.update {
                        it.copy(
                            subagentRouting = reverted,
                            subagentRoutingSaving = false,
                            subagentRoutingError = message,
                        )
                    }
                }
                publishStatus(message, false)
            }
        }
    }

    init {
        val seeded = _uiState.value.hasLoaded
        loadConnectionInventory()
        loadModels(silent = seeded)
        viewModelScope.launch { lanHostDiscovery.isSearching.collect { s -> _uiState.update { it.copy(lanDiscoverySearching = s) } } }
        viewModelScope.launch { lanHostDiscovery.hosts.collect { h -> _uiState.update { it.copy(discoveredLanHosts = h) } } }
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
                _uiState.update { it.copy(downloadingModelId = dl.downloadingModelId, downloadProgress = dl.progress) }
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

    private inline fun launchCancellable(
        crossinline onError: (Throwable) -> Unit,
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

    fun loadConnectionInventory() {
        if (_uiState.value.connectionInventoryLoading) return
        val showSpinner = _uiState.value.connectionInventory == null
        _uiState.update { it.copy(connectionInventoryLoading = showSpinner, connectionInventoryFailed = false) }
        launchCancellable(
            onError = { _uiState.update { it.copy(connectionInventoryFailed = true) } },
            onFinally = { _uiState.update { it.copy(connectionInventoryLoading = false) } },
        ) {
            val inventory = withContext(Dispatchers.IO) { connections.load() }
            _uiState.update { it.copy(connectionInventory = inventory) }
            ModelsSwrCache.store(_uiState.value)
        }
    }

    private var modelInventoryJob: Job? = null

    fun loadModels(silent: Boolean = false) {
        modelInventoryJob?.cancel()
        modelInventoryJob = viewModelScope.launch {
            if (!silent) {
                _uiState.update { it.copy(isLoading = true) }
            }

            try {
                val apiConfig = try {
                    modelRepo.getApiModelConfig()
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (error: Exception) {
                    // An unconfirmed model must remain visible so its capabilities can be reviewed.
                    publishStatus(error.message ?: context.getString(R.string.models_endpoint_save_failed), false)
                    null
                }
                val host = prefs.webHostConfiguration()
                val activeHostId = prefs.activeWebHostProfileId()
                val webHostUrl = host?.address.orEmpty()
                val webHostToken = host?.token.orEmpty()
                val webHostCertificateSha256 = host?.pin.orEmpty()
                val hasWebHostConfig = host != null
                val probeStartMs = SystemClock.elapsedRealtime()
                val hostSettings = if (hasWebHostConfig) try {
                    withTimeoutOrNull(3_000) {
                        webHostApi.getAgentSettings(
                            hostBaseUrl = webHostUrl,
                            token = webHostToken,
                            pinnedCertificateSha256 = webHostCertificateSha256
                        )
                    }
                } catch (cancelled: CancellationException) { throw cancelled }
                catch (_: Exception) { null } else null
                val activeLatencyMs = if (hostSettings != null) {
                    (SystemClock.elapsedRealtime() - probeStartMs).coerceAtLeast(1L).toInt()
                } else {
                    null
                }
                val activeTransportTag = if (hasWebHostConfig) {
                    com.nola.data.local.datastore.inferWebHostTransportTag(webHostUrl, hostSettings?.verifiedTransport)
                } else {
                    null
                }

                val hostModelProfiles = hostSettings?.modelProfiles.orEmpty()
                val hostModelNames = hostModelProfiles
                    .map { profile -> profile.displayName.ifBlank { profile.modelName.ifBlank { profile.profileId } } }
                    .filter { it.isNotBlank() }
                val defaultProfileId = hostSettings?.defaultChatModelResolution?.profileId?.takeIf { it.isNotBlank() }
                val hostDefaultModelName = hostModelProfiles
                    .firstOrNull { defaultProfileId != null && it.profileId == defaultProfileId }
                    ?.let { it.displayName.ifBlank { it.modelName.ifBlank { it.profileId } } }
                    ?: hostSettings?.agentLlmModel?.takeIf { it.isNotBlank() }
                    ?: hostModelNames.firstOrNull()
                val hostWorkspaceRoot = hostSettings?.workspaceRoot?.takeIf { it.isNotBlank() }
                    ?: hostSettings?.defaultWorkspaceDir?.takeIf { it.isNotBlank() }
                if (hostSettings != null && activeHostId != null) {
                    prefs.updateWebHostMetadata(
                        id = activeHostId,
                        workspaceRoot = hostWorkspaceRoot,
                        modelNames = hostModelNames.takeIf { it.isNotEmpty() },
                        lastConnectedAtMs = System.currentTimeMillis(),
                        lastLatencyMs = activeLatencyMs,
                        lastTransportTag = activeTransportTag,
                    )
                }
                val savedHosts = prefs.listSavedWebHosts()
                val activeSavedHost = savedHosts.firstOrNull { it.id == activeHostId }
                val updatedReachability = buildMap<String, HostProbeStatus> {
                    putAll(_uiState.value.hostReachability)
                    if (activeHostId != null) {
                        put(
                            activeHostId,
                            HostProbeStatus(
                                online = hostSettings != null,
                                latencyMs = activeLatencyMs,
                                transportTag = activeTransportTag,
                            )
                        )
                    }
                }

                installedLocalRecords = deviceModelStore.installedModels()
                val unlistedFiles = deviceModelStore.unlistedFiles()
                val configuredModels = modelRepo.listConfiguredModels()
                val routingGen = subagentRoutingGeneration
                val remoteRoutingTarget = if (
                    hasWebHostConfig && hostSettings != null &&
                    webHostUrl.isNotBlank() && webHostToken.isNotBlank()
                ) {
                    RemoteSubagentRoutingTarget(
                        hostBaseUrl = webHostUrl,
                        token = webHostToken,
                        pinnedCertificateSha256 = webHostCertificateSha256,
                    )
                } else {
                    null
                }
                var loadedSubagentRouting: com.nola.data.local.SubagentRoutingConfig? = null
                var loadedSubagentRoutingError: String? = null
                try {
                    loadedSubagentRouting = withContext(Dispatchers.IO) {
                        loadSubagentRoutingConfig(remoteRoutingTarget)
                    }
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (error: Throwable) {
                    loadedSubagentRoutingError = error.message?.takeIf { it.isNotBlank() }
                        ?: context.getString(R.string.models_subagent_routing_load_failed)
                }
                val savedDefault = prefs.defaultModelSelection(configuredModels + installedLocalRecords.map {
                    ModelInfo(it.id, it.displayName, ModelInfo.ModelSource.Local)
                } + if (hasWebHostConfig) listOf(ModelInfo("web-host", "Nola Web Host", ModelInfo.ModelSource.WebHost)) else emptyList())
                val current = _uiState.value
                val hostChanged = current.activeWebHostId != activeHostId || current.webHostUrl != webHostUrl ||
                    current.webHostToken != webHostToken || current.webHostCertificateSha256 != webHostCertificateSha256
                if (hostChanged) invalidateWorkspace()
                _uiState.update {
                    val applySubagentRouting = subagentRoutingGeneration == routingGen && !it.subagentRoutingSaving
                    (if (hostChanged) it.resetHost() else it).copy(
                        configuredApiModels = configuredModels,
                        unlistedFiles = unlistedFiles,
                        installedLocalModels = installedLocalRecords.map { record ->
                            ModelInfo(id = record.id, name = record.displayName, source = ModelInfo.ModelSource.Local)
                        },
                        subagentRouting = if (applySubagentRouting) {
                            loadedSubagentRouting ?: it.subagentRouting
                        } else {
                            it.subagentRouting
                        },
                        subagentRoutingLoaded = if (applySubagentRouting) true else it.subagentRoutingLoaded,
                        subagentRoutingError = if (applySubagentRouting) {
                            loadedSubagentRoutingError
                        } else {
                            it.subagentRoutingError
                        },
                        apiEndpoint = apiConfig?.endpoint.orEmpty(),
                        apiKey = apiConfig?.apiKey.orEmpty(),
                        apiModel = apiConfig?.model.orEmpty(),
                        apiWireProtocol = apiConfig?.wireProtocol ?: ModelWireProtocol.ChatCompletions,
                        webHostModel = if (hasWebHostConfig) {
                            ModelInfo(id = "web-host", name = "Nola Web Host", source = ModelInfo.ModelSource.WebHost)
                        } else {
                            null
                        },
                        webHostUrl = webHostUrl,
                        webHostToken = webHostToken,
                        webHostCertificateSha256 = webHostCertificateSha256,
                        savedWebHosts = savedHosts,
                        activeWebHostId = activeHostId,
                        hostModelNames = hostModelNames.ifEmpty { activeSavedHost?.lastModelNames.orEmpty() },
                        hostModelProfiles = hostModelProfiles,
                        hostDefaultModelName = hostDefaultModelName ?: activeSavedHost?.lastModelNames?.firstOrNull(),
                        hostWorkspaceRoot = hostWorkspaceRoot ?: activeSavedHost?.lastWorkspaceRoot,
                        hostDefaultWorkspaceDir = hostSettings?.defaultWorkspaceDir,
                        hostSharedRootDirs = hostSettings?.sharedRootDirs.orEmpty(),
                        hostIsScratchWorkspace = hostSettings?.isScratchWorkspace ?: false,
                        hostMessaging = hostSettings?.messaging,
                        activeHostOnline = hostSettings != null,
                        activeHostLatencyMs = activeLatencyMs ?: activeSavedHost?.lastLatencyMs,
                        activeHostTransportTag = activeTransportTag ?: activeSavedHost?.lastTransportTag,
                        hostReachability = updatedReachability,
                        verifiedHostTransport = hostSettings?.verifiedTransport ?: it.verifiedHostTransport.takeIf { _ ->
                            hasWebHostConfig && it.webHostUrl == webHostUrl && it.webHostToken == webHostToken &&
                                it.webHostCertificateSha256 == webHostCertificateSha256
                        },
                        selectedModelId = if (modelService.isPlaceholder) savedDefault?.selectionId else modelService.currentProfileId ?: modelService.currentModelId,
                        selectedModelSource = if (modelService.isPlaceholder) savedDefault?.source else modelService.currentModelSource.toModelSource(),
                        hasLoaded = true,
                    )
                }
                ModelsSwrCache.store(_uiState.value)
                probeInactiveSavedWebHosts(savedHosts, activeHostId)

                val official = withTimeoutOrNull(3_000) {
                    modelRepo.listOfficialModels()
                }.orEmpty()
                _uiState.update { it.copy(officialModels = official, hasLoaded = true) }
                ModelsSwrCache.store(_uiState.value)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                publishStatus(error.message ?: context.getString(R.string.models_endpoint_save_failed), false)
            } finally {
                _uiState.update { it.copy(isLoading = false) }
            }
        }
    }

    fun selectModel(model: ModelInfo) {
        if (_uiState.value.activatingModelId != null) return
        val generation = ++activationGeneration
        _uiState.update {
            it.copy(
                activatingModelId = model.selectionId,
                activatingModelSource = model.source,
                connectionTestResult = null,
                connectionTestSucceeded = null
            )
        }
        viewModelScope.launch {
            try {
                when (model.source) {
                    ModelInfo.ModelSource.Cloud -> {
                        val config = modelRepo.getApiModelConfigFor(model)
                        if (config == null) {
                            publishStatus(context.getString(R.string.models_error_configure_endpoint_before_cloud), false)
                            return@launch
                        }
                        configureOpenAiProvider(config, model, "cloud")
                    }
                    ModelInfo.ModelSource.Local -> {
                        val ready = localLlamaProvider.state.value as? LocalModelRuntimeState.Ready
                        if (ready?.modelId != model.id) {
                            val record = installedLocalRecords.firstOrNull { it.id == model.id }
                                ?: deviceModelStore.installedModels().firstOrNull { it.id == model.id }
                            if (record == null) {
                                publishStatus(context.getString(R.string.models_error_model_unavailable), false)
                                return@launch
                            }
                            val params = modelParametersStore.loadLocalParameters(model.id, record.contextWindow)
                            localLlamaProvider.start(record, params)
                        }
                        modelService.reconfigure(localLlamaProvider, model.id, "local")
                    }
                    ModelInfo.ModelSource.WebHost -> {
                        if (!configureWebHostProvider()) {
                            publishStatus(context.getString(R.string.models_error_web_host_config_required), false)
                            return@launch
                        }
                    }
                }
                prefs.saveDefaultModelSelection(model)
                _uiState.update {
                    it.copy(
                        selectedModelId = model.selectionId,
                        selectedModelSource = model.source,
                        endpointSaveError = null,
                        connectionTestResult = context.getString(R.string.models_model_activated_format, model.name),
                        connectionTestSucceeded = true
                    )
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                publishStatus(context.getString(R.string.models_test_failed_format, e.message ?: ""), false)
            } finally {
                if (activationGeneration == generation) {
                    _uiState.update { it.copy(activatingModelId = null, activatingModelSource = null) }
                }
            }
        }
    }

    fun testConnection() {
        viewModelScope.launch {
            _uiState.update {
                it.copy(testingConnection = true, connectionTestResult = null, connectionTestSucceeded = null)
            }
            try {
                val endpoint = _uiState.value.apiEndpoint
                val apiKey = _uiState.value.apiKey

                if (endpoint.isBlank()) {
                    publishStatus(context.getString(R.string.models_error_no_endpoint_configured), false)
                    return@launch
                }

                val modelCount = openAiProvider.testConnection(endpoint, apiKey, _uiState.value.apiWireProtocol)
                publishStatus(context.getString(R.string.models_test_ok_format, modelCount), true)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                publishStatus(context.getString(R.string.models_test_failed_format, e.message ?: ""), false)
            } finally {
                _uiState.update { it.copy(testingConnection = false) }
            }
        }
    }

    fun clearConnectionStatus() {
        _uiState.update {
            it.copy(connectionTestResult = null, connectionTestSucceeded = null)
        }
    }

    fun openModelTest(model: ModelInfo) {
        if (model.source == ModelInfo.ModelSource.WebHost) return
        modelTestGeneration++
        modelTestJob?.cancel()
        modelTestJob = null
        _uiState.update { it.copy(
            modelTestTarget = model,
            modelTestPrompt = context.getString(R.string.models_inference_test_default_prompt),
            modelTestOutput = "",
            modelTestRunning = false,
            modelTestFirstTokenMs = null,
            modelTestTotalMs = null,
            modelTestError = null,
        ) }
    }

    fun updateModelTestPrompt(prompt: String) {
        _uiState.update { it.copy(modelTestPrompt = prompt) }
    }

    fun stopModelTest() {
        modelTestGeneration++
        modelTestJob?.cancel()
        modelTestJob = null
        _uiState.update { it.copy(modelTestRunning = false) }
    }

    fun closeModelTest() {
        modelTestGeneration++
        modelTestJob?.cancel()
        modelTestJob = null
        _uiState.update { it.copy(modelTestTarget = null, modelTestRunning = false) }
    }

    fun runModelTest() {
        val state = _uiState.value
        val model = state.modelTestTarget ?: return
        val prompt = state.modelTestPrompt.trim()
        if (state.modelTestRunning || prompt.isEmpty()) return
        val generation = ++modelTestGeneration
        _uiState.update { it.copy(
            modelTestRunning = true,
            modelTestOutput = "",
            modelTestFirstTokenMs = null,
            modelTestTotalMs = null,
            modelTestError = null,
        ) }
        modelTestJob = viewModelScope.launch {
            val startedAt = SystemClock.elapsedRealtime()
            try {
                val parameters = modelParametersStore.loadParameters(model.parameterProfileId)
                val client = when (model.source) {
                    ModelInfo.ModelSource.Cloud -> {
                        val config = modelRepo.getApiModelConfigFor(model, parameters)
                            ?: error(context.getString(R.string.models_error_configure_endpoint_before_cloud))
                        openAiProvider.clientForTurn(modelTestCloudConfiguration(config, model, parameters))
                    }
                    ModelInfo.ModelSource.Local -> {
                        val ready = localLlamaProvider.state.value as? LocalModelRuntimeState.Ready
                        if (ready?.modelId != model.id) {
                            error(context.getString(R.string.models_inference_test_start_local))
                        }
                        localLlamaProvider
                    }
                    ModelInfo.ModelSource.WebHost -> return@launch
                }
                client.generateSummaryStream(ModelInput(
                    messages = listOf(mapOf("role" to "user", "content" to prompt)),
                    systemPrompt = parameters.customSystemPrompt.takeIf(String::isNotBlank),
                )).collect { chunk ->
                    if (chunk.isNotEmpty()) {
                        _uiState.update { current ->
                            if (modelTestGeneration != generation || current.modelTestTarget != model) current else current.copy(
                                modelTestOutput = current.modelTestOutput + chunk,
                                modelTestFirstTokenMs = current.modelTestFirstTokenMs
                                    ?: SystemClock.elapsedRealtime() - startedAt,
                            )
                        }
                    }
                }
                _uiState.update { current ->
                    if (modelTestGeneration != generation || current.modelTestTarget != model) current else current.copy(
                        modelTestTotalMs = SystemClock.elapsedRealtime() - startedAt,
                    )
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                _uiState.update { current ->
                    if (modelTestGeneration != generation || current.modelTestTarget != model) current else current.copy(
                        modelTestError = error.localizedMessage ?: error::class.java.simpleName,
                        modelTestTotalMs = SystemClock.elapsedRealtime() - startedAt,
                    )
                }
            } finally {
                _uiState.update { current ->
                    if (modelTestGeneration != generation || current.modelTestTarget != model) current else current.copy(modelTestRunning = false)
                }
            }
        }
    }

    fun saveApiEndpoint(endpoint: String, apiKey: String, model: String, wireProtocol: ModelWireProtocol, onSaved: () -> Unit = {}) {
        if (_uiState.value.savingEndpoint) return
        _uiState.update { it.copy(savingEndpoint = true, endpointSaveError = null) }
        viewModelScope.launch {
            var savedModels: List<ModelInfo>? = null
            try {
                val normalizedEndpoint = endpoint.trim()
                val primaryModel = com.nola.data.local.parseModelNames(model).firstOrNull() ?: model.trim()
                val config = ApiModelConfig(normalizedEndpoint, apiKey, model, wireProtocol)
                modelRepo.saveApiModelConfig(config)
                val configuredModels = modelRepo.listConfiguredModels()
                savedModels = configuredModels
                val configured = requireNotNull(configuredModels.firstOrNull {
                    it.id == primaryModel && modelRepo.getApiModelConfigFor(it)?.endpoint == normalizedEndpoint
                }) { context.getString(R.string.models_saved_not_published) }
                configureOpenAiProvider(config.copy(model = primaryModel), configured, "cloud")
                prefs.saveDefaultModelSelection(configured)
                _uiState.update {
                    it.copy(
                        apiEndpoint = endpoint,
                        apiKey = apiKey,
                        apiModel = model,
                        apiWireProtocol = wireProtocol,
                        configuredApiModels = configuredModels,
                        selectedModelId = configured.selectionId,
                        selectedModelSource = configured.source,
                        connectionTestResult = context.getString(R.string.models_endpoint_saved),
                        connectionTestSucceeded = true
                    )
                }
                loadConnectionInventory()
                onSaved()
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                val failureMessage = com.nola.ui.screen.failureMessageWithDetail(
                    context.getString(if (savedModels != null) R.string.models_saved_not_activated else R.string.models_endpoint_save_failed),
                    error,
                    secrets = listOf(apiKey),
                )
                _uiState.update {
                    it.copy(
                        configuredApiModels = savedModels ?: it.configuredApiModels,
                        endpointSaveError = failureMessage,
                        connectionTestResult = failureMessage,
                        connectionTestSucceeded = false
                    )
                }
            } finally {
                _uiState.update { it.copy(savingEndpoint = false) }
            }
        }
    }

    fun saveExecutionCapabilities(
        model: ModelInfo,
        capabilities: com.nola.domain.model.ModelExecutionCapabilities,
        onResult: (String?) -> Unit,
    ) {
        viewModelScope.launch {
            val error = try {
                modelRepo.updateModelExecutionCapabilities(model, capabilities)
                val refreshed = modelRepo.listConfiguredModels()
                _uiState.update { it.copy(configuredApiModels = refreshed) }
                if (model.selectionId == modelService.currentProfileId) {
                    openAiProvider.config = openAiProvider.config?.copy(executionCapabilities = capabilities)
                }
                null
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                failure.localizedMessage ?: context.getString(R.string.models_config_save_failed)
            }
            onResult(error)
        }
    }

    fun startLocalModel(model: ModelInfo) {
        if (_uiState.value.activatingModelId != null) return
        val record = installedLocalRecords.firstOrNull { it.id == model.id } ?: return
        val generation = ++activationGeneration
        _uiState.update { it.copy(activatingModelId = model.id, activatingModelSource = model.source) }
        launchCancellable(
            onError = { error -> publishStatus(context.getString(R.string.models_test_failed_format, error.message.orEmpty()), false) },
            onFinally = {
                if (activationGeneration == generation) _uiState.update { it.copy(activatingModelId = null, activatingModelSource = null) }
            },
        ) {
            val params = modelParametersStore.loadLocalParameters(model.id, record.contextWindow)
            localLlamaProvider.start(record, params)
            modelService.reconfigure(localLlamaProvider, model.id, "local")
            prefs.saveDefaultModelSelection(model)
            _uiState.update {
                it.copy(
                    selectedModelId = model.selectionId,
                    selectedModelSource = ModelInfo.ModelSource.Local,
                    runningLocalModelId = model.id,
                    connectionTestResult = context.getString(R.string.models_model_activated_format, model.name),
                    connectionTestSucceeded = true,
                )
            }
        }
    }

    fun openEditApiModel(model: ModelInfo) {
        viewModelScope.launch {
            val config = withContext(Dispatchers.IO) { modelRepo.getApiModelConfigFor(model) } ?: return@launch
            _uiState.update { it.copy(editingApiConfig = config, endpointSaveError = null) }
        }
    }

    fun dismissEditApiModel() {
        _uiState.update { it.copy(editingApiConfig = null, endpointSaveError = null) }
    }

    fun stopLocalModel() {
        viewModelScope.launch {
            localLlamaProvider.stopAsync()
            if (_uiState.value.selectedModelSource == ModelInfo.ModelSource.Local) {
                modelService.usePlaceholder()
                prefs.clearDefaultModelSelection()
                _uiState.update { it.copy(selectedModelId = null, selectedModelSource = null) }
            }
        }
    }

    fun deleteModel(model: ModelInfo) {
        if (model.source == ModelInfo.ModelSource.Local) {
            deleteLocalModel(model)
            return
        }
        if (model.source != ModelInfo.ModelSource.Cloud) return
        val profileId = model.profileId ?: model.id
        launchCancellable(onError = { error ->
            publishStatus(context.getString(R.string.models_delete_failed_format, error.message.orEmpty()), false)
        }) {
            withContext(Dispatchers.IO) { memoryProfileDataStore.deleteApiModelProfile(profileId) }
            val configuredModels = modelRepo.listConfiguredModels()
            val wasSelected = _uiState.value.selectedModelId == model.selectionId &&
                _uiState.value.selectedModelSource == ModelInfo.ModelSource.Cloud
            if (wasSelected) {
                openAiProvider.config = null
                modelService.usePlaceholder()
                prefs.clearDefaultModelSelection()
            }
            _uiState.update {
                it.copy(
                    configuredApiModels = configuredModels,
                    selectedModelId = if (wasSelected) null else it.selectedModelId,
                    selectedModelSource = if (wasSelected) null else it.selectedModelSource,
                    apiEndpoint = if (wasSelected) "" else it.apiEndpoint,
                    apiKey = if (wasSelected) "" else it.apiKey,
                    apiModel = if (wasSelected) "" else it.apiModel,
                )
            }
            loadConnectionInventory()
        }
    }

    fun deleteUnlisted(file: DeviceModelStore.UnlistedFile) {
        launchCancellable(onError = { error ->
            publishStatus(context.getString(R.string.models_delete_failed_format, error.message.orEmpty()), false)
        }) {
            deviceModelStore.deleteUnlisted(file)
            loadModels()
        }
    }

    fun deleteLocalModel(model: ModelInfo) {
        launchCancellable(onError = { error ->
            publishStatus(context.getString(R.string.models_delete_failed_format, error.message.orEmpty()), false)
        }) {
            deviceModelStore.delete(model.id, _uiState.value.runningLocalModelId)
            val matchesDefault = prefs.defaultModelSelection(listOf(model)) != null
            val wasSelected = _uiState.value.selectedModelId == model.selectionId &&
                _uiState.value.selectedModelSource == ModelInfo.ModelSource.Local
            if (wasSelected) modelService.usePlaceholder()
            if (wasSelected || matchesDefault) prefs.clearDefaultModelSelection()
            withContext(Dispatchers.IO) { applicationRuntime.deleteModelProfile(model.profileId ?: model.id, System.currentTimeMillis()) }
            loadModels()
        }
    }

    fun cancelLocalModelDownload() {
        deviceModelStore.cancelDownload()
    }

    fun downloadLocalModel(entry: DeviceModelCatalogEntry) {
        if (_uiState.value.downloadingModelId != null) return
        _uiState.update { it.copy(connectionTestResult = null, connectionTestSucceeded = null) }
        deviceModelStore.startDownload(entry, _uiState.value.downloadSource)
    }

    private var browseJob: Job? = null
    private var browseSequence = 0L

    private fun invalidateWorkspace() {
        browseSequence++
        browseJob?.cancel()
        browseJob = null
    }

    private fun ModelsUiState.resetHost() = copy(
        workspaceGeneration = workspaceGeneration + 1,
        hostWorkspaceListing = null, hostWorkspaceLoading = false, hostWorkspaceError = null,
        hostWorkspaceRoot = null, hostDefaultWorkspaceDir = null, hostSharedRootDirs = emptyList(),
        hostIsScratchWorkspace = false, hostMessaging = null, activeHostOnline = false,
        activeHostLatencyMs = null, activeHostTransportTag = null, hostModelNames = emptyList(),
        hostModelProfiles = emptyList(), hostDefaultModelName = null,
    )

    private var webHostConnectionJob: Job? = null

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
                webHostUrl = "",
                webHostToken = "",
                webHostCertificateSha256 = "",
                webHostModel = null,
                activeWebHostId = null,
                verifiedHostTransport = null,
                subagentRoutingSaving = false,
                subagentRoutingError = null,
                connectionTestResult = if (clearConnectionStatus) null else it.connectionTestResult,
                connectionTestSucceeded = if (clearConnectionStatus) null else it.connectionTestSucceeded,
                selectedModelId = if (wasSelected) null else it.selectedModelId,
                selectedModelSource = if (wasSelected) null else it.selectedModelSource,
            )
        }
    }

    fun disconnectWebHost() {
        cancelWebHostConnection()
        launchCancellable(onError = { error -> publishStatus(webHostConnectionMessage(context, error), false) }) {
            prefs.clearWebHostConfig()
            clearActiveWebHostState(clearConnectionStatus = true)
            loadModels()
        }
    }

    fun switchWebHost(hostId: String) {
        if (_uiState.value.switchingWebHostId != null) return
        cancelWebHostConnection()
        modelInventoryJob?.cancel()
        subagentRoutingGeneration++
        invalidateWorkspace()
        _uiState.update {
            it.resetHost().copy(
                switchingWebHostId = hostId,
                subagentRoutingSaving = false,
                subagentRoutingError = null,
            )
        }
        launchCancellable(
            onError = { error -> publishStatus(webHostConnectionMessage(context, error), false) },
            onFinally = {
                _uiState.update { it.copy(switchingWebHostId = null) }
                loadModels()
            },
        ) {
            val switched = prefs.selectActiveWebHost(hostId) ?: run {
                publishStatus(context.getString(R.string.host_roster_switch_failed), false)
                return@launchCancellable
            }
            webAgentProvider.config = null
            if (modelService.currentModelSource == "web-host") configureWebHostProvider()
            val saved = prefs.listSavedWebHosts()
            val targetName = saved.firstOrNull { it.id == hostId }?.displayName ?: switched.address
            invalidateWorkspace()
            _uiState.update {
                it.resetHost().copy(
                    webHostUrl = switched.address,
                    webHostToken = switched.token,
                    webHostCertificateSha256 = switched.pin,
                    activeWebHostId = hostId,
                    savedWebHosts = saved,
                    verifiedHostTransport = null,
                )
            }
            publishStatus(context.getString(R.string.host_roster_switched, targetName), true)
        }
    }

    fun removeSavedWebHost(hostId: String) {
        launchCancellable(onError = { error -> publishStatus(webHostConnectionMessage(context, error), false) }) {
            val wasActive = _uiState.value.activeWebHostId == hostId
            prefs.removeWebHost(hostId)
            if (wasActive) clearActiveWebHostState()
            val saved = prefs.listSavedWebHosts()
            _uiState.update { it.copy(savedWebHosts = saved) }
            publishStatus(context.getString(R.string.host_roster_removed), true)
            loadModels()
        }
    }

    fun renameSavedWebHost(hostId: String, name: String) {
        viewModelScope.launch {
            prefs.renameWebHost(hostId, name)
            val saved = prefs.listSavedWebHosts()
            _uiState.update { it.copy(savedWebHosts = saved) }
        }
    }

    fun startLanDiscovery() {
        lanHostDiscovery.start()
    }

    fun stopLanDiscovery() {
        lanHostDiscovery.stop()
    }

    fun toggleLanDiscovery() {
        if (_uiState.value.lanDiscoverySearching) {
            lanHostDiscovery.stop()
        } else {
            lanHostDiscovery.start()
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
            _uiState.update {
                it.copy(
                    hostWorkspaceLoading = false,
                    hostWorkspaceError = context.getString(R.string.models_error_web_host_config_required),
                )
            }
            return
        }
        _uiState.update { it.copy(hostWorkspaceLoading = true, hostWorkspaceError = null) }
        browseJob = viewModelScope.launch {
            try {
                val listing = withContext(Dispatchers.IO) {
                    webHostApi.listWorkspaceDirectories(
                        hostBaseUrl = state.webHostUrl,
                        token = state.webHostToken,
                        path = path,
                        pinnedCertificateSha256 = state.webHostCertificateSha256,
                    )
                }
                _uiState.update {
                    if (!current(it)) return@update it
                    it.copy(
                        hostWorkspaceListing = listing,
                        hostWorkspaceLoading = false,
                        hostWorkspaceError = null,
                        hostWorkspaceRoot = it.hostWorkspaceRoot?.takeIf { root -> root.isNotBlank() }
                            ?: listing.defaultWorkspaceDir?.takeIf { root -> root.isNotBlank() }
                            ?: listing.path.takeIf { root -> root.isNotBlank() },
                        hostIsScratchWorkspace = if (it.hostWorkspaceRoot.isNullOrBlank()) {
                            listing.isScratchWorkspace
                        } else {
                            it.hostIsScratchWorkspace
                        },
                    )
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                _uiState.update {
                    if (!current(it)) return@update it
                    it.copy(
                        hostWorkspaceLoading = false,
                        hostWorkspaceError = error.localizedMessage ?: error.message
                            ?: context.getString(R.string.host_workspace_load_failed),
                    )
                }
            }
        }
    }

    fun clearHostWorkspaceError() {
        _uiState.update { it.copy(hostWorkspaceError = null) }
    }

    private fun probeInactiveSavedWebHosts(
        hosts: List<com.nola.data.local.datastore.SavedWebHostProfile>,
        activeHostId: String?,
    ) {
        hostProbeJob?.cancel()
        val inactive = hosts.filter { it.id != activeHostId }
        if (inactive.isEmpty()) return
        hostProbeJob = viewModelScope.launch {
            for (savedHost in inactive) {
                val cfg = prefs.savedWebHostConfiguration(savedHost.id) ?: continue
                val startMs = SystemClock.elapsedRealtime()
                val settings = try {
                    withTimeoutOrNull(2_000) {
                        webHostApi.getAgentSettings(
                            hostBaseUrl = cfg.address,
                            token = cfg.token,
                            pinnedCertificateSha256 = cfg.pin,
                        )
                    }
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (_: Exception) {
                    null
                }
                val latency = if (settings != null) {
                    (SystemClock.elapsedRealtime() - startMs).coerceAtLeast(1L).toInt()
                } else {
                    null
                }
                val transport = com.nola.data.local.datastore.inferWebHostTransportTag(
                    cfg.address,
                    settings?.verifiedTransport,
                )
                if (settings != null) {
                    val ws = settings.workspaceRoot?.takeIf { it.isNotBlank() }
                        ?: settings.defaultWorkspaceDir?.takeIf { it.isNotBlank() }
                    val models = settings.modelProfiles
                        .map { p -> p.displayName.ifBlank { p.modelName.ifBlank { p.profileId } } }
                        .filter { it.isNotBlank() }
                    prefs.updateWebHostMetadata(
                        id = savedHost.id,
                        workspaceRoot = ws,
                        modelNames = models.takeIf { it.isNotEmpty() },
                        lastLatencyMs = latency,
                        lastTransportTag = transport,
                    )
                }
                _uiState.update { current ->
                    current.copy(
                        hostReachability = current.hostReachability + (
                            savedHost.id to HostProbeStatus(
                                online = settings != null,
                                latencyMs = latency,
                                transportTag = transport,
                            )
                        )
                    )
                }
            }
        }
    }

    override fun onCleared() {
        lanHostDiscovery.stop()
        super.onCleared()
    }

    fun saveWebHostConfig(
        url: String,
        token: String,
        certificateSha256: String,
        importedHostIdentity: String? = null,
        onComplete: (Boolean, String) -> Unit = { _, _ -> }
    ) {
        if (url.isBlank() || token.isBlank()) {
            val message = context.getString(R.string.models_error_web_host_config_required)
            publishStatus(message, false)
            onComplete(false, message)
            return
        }
        val normalizedPin = normalizeCertificateSha256(certificateSha256)
        if (normalizedPin == null) {
            val message = context.getString(R.string.models_error_invalid_certificate_pin)
            publishStatus(message, false)
            onComplete(false, message)
            return
        }
        if (!isAllowedWebHostTransport(url)) {
            val message = context.getString(R.string.models_error_public_http_forbidden)
            publishStatus(message, false)
            onComplete(false, message)
            return
        }
        if (normalizedPin.isNotEmpty() && !url.trim().startsWith("https://", ignoreCase = true)) {
            val message = context.getString(R.string.models_error_certificate_pin_requires_https)
            publishStatus(message, false)
            onComplete(false, message)
            return
        }

        webHostConnectionJob?.cancel()
        webHostConnectionJob = viewModelScope.launch {
            var verifyingPairedHost = false
            try {
                val normalizedUrl = com.nola.data.remote.api.normalizeWebHostBaseUrl(url)
                val savedOrigin = prefs.webHostBaseUrl.first()
                val previousIdentity = if (sameWebHostDestination(savedOrigin, normalizedUrl)) prefs.webHostIdentity.first() else ""
                verifyingPairedHost = previousIdentity.isNotEmpty()
                val settings = kotlinx.coroutines.withTimeout(55_000) {
                    tailcatTransport.withDraftPairing(
                        baseUrl = normalizedUrl,
                        token = token.trim(),
                        hostId = importedHostIdentity ?: previousIdentity,
                        certificateSha256 = normalizedPin
                    ) {
                        webHostApi.getAgentSettings(
                            hostBaseUrl = normalizedUrl,
                            token = token.trim(),
                            pinnedCertificateSha256 = normalizedPin
                        )
                    }
                }
                val identity = verifyWebHostConnection(previousIdentity, importedHostIdentity) { settings }
                prefs.saveWebHostConfig(url, token, normalizedPin, verifiedHostId = identity)
                val saved = checkNotNull(prefs.pairedWebHost())
                val savedId = prefs.activeWebHostProfileId()
                modelInventoryJob?.cancel()
                val previous = webAgentProvider.config
                if (previous != null && previous.expectedHostId == saved.identity &&
                    previous.hostBaseUrl == saved.address && previous.pinnedCertificateSha256 == saved.pin) {
                    webAgentProvider.config = previous.copy(token = saved.token)
                } else {
                    webAgentProvider.config = null
                    if (modelService.currentModelSource == "web-host") modelService.usePlaceholder()
                }
                val hostModel = ModelInfo(id = "web-host", name = "Nola Web Host", source = ModelInfo.ModelSource.WebHost)
                val hostIsDefault = prefs.defaultModelSelection(listOf(hostModel)) != null
                val successMessage = context.getString(if (hostIsDefault) R.string.models_web_host_default_verified else R.string.models_web_host_verified)
                invalidateWorkspace()
                _uiState.update {
                    it.resetHost().copy(
                        activeWebHostId = savedId,
                        webHostUrl = saved.address,
                        webHostToken = saved.token,
                        webHostCertificateSha256 = saved.pin,
                        selectedModelId = if (!hostIsDefault && it.selectedModelSource == ModelInfo.ModelSource.WebHost) null else it.selectedModelId,
                        selectedModelSource = if (!hostIsDefault && it.selectedModelSource == ModelInfo.ModelSource.WebHost) null else it.selectedModelSource,
                        webHostModel = hostModel,
                        hostMessaging = settings.messaging,
                        verifiedHostTransport = settings.verifiedTransport,
                        connectionTestResult = successMessage,
                        connectionTestSucceeded = true
                    )
                }
                loadModels()
                onComplete(true, successMessage)
            } catch (e: kotlinx.coroutines.TimeoutCancellationException) {
                val message = context.getString(R.string.models_error_host_timeout)
                publishStatus(message, false)
                onComplete(false, message)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (e: Exception) {
                val message = webHostConnectionMessage(context, e, verifyingPairedHost)
                publishStatus(message, false)
                onComplete(false, message)
            }
        }
    }

    fun openParameters(model: ModelInfo) {
        viewModelScope.launch {
            val snapshot = try {
                if (model.source == ModelInfo.ModelSource.Local) {
                    val contextWindow = installedLocalRecords.firstOrNull { it.id == model.id }?.contextWindow ?: 4096
                    modelParametersStore.loadLocalParameterSnapshot(model.id, model.name, contextWindow)
                } else {
                    modelParametersStore.loadParameterSnapshot(model.parameterProfileId)
                }
            } catch (error: Exception) {
                publishStatus(error.localizedMessage ?: context.getString(R.string.models_error_model_unavailable), false)
                return@launch
            }
            _uiState.update {
                it.copy(
                    showParameters = true,
                    parameterTarget = model,
                    parameters = snapshot.parameters,
                    parameterSnapshot = snapshot,
                    parameterError = null,
                    savingParameters = false,
                    parameterEditorVersion = it.parameterEditorVersion + 1,
                )
            }
        }
    }

    fun openHostMessagingManagement(
        target: String,
        onReady: (String) -> Unit
    ) {
        val state = _uiState.value
        if (state.openingHostManagement) return
        if (state.webHostUrl.isBlank() || state.webHostToken.isBlank()) {
            publishStatus(context.getString(R.string.models_error_web_host_config_required), false)
            return
        }
        _uiState.update { it.copy(openingHostManagement = true) }
        viewModelScope.launch {
            try {
                val paired = prefs.pairedWebHost()
                if (paired == null) {
                    publishStatus(context.getString(R.string.models_error_web_host_config_required), false)
                    return@launch
                }
                val url = webHostApi.requestWebManagementUrl(
                    hostBaseUrl = paired.address,
                    token = paired.token,
                    target = target,
                    pinnedCertificateSha256 = paired.pin
                )
                val current = prefs.pairedWebHost()
                if (current != null && paired.identity == current.identity && paired.address == current.address &&
                    paired.pin == current.pin && paired.token == current.token) {
                    onReady(url)
                } else {
                    publishStatus(context.getString(R.string.models_error_web_host_config_required), false)
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                publishStatus(webHostConnectionMessage(context, error), false)
            } finally {
                _uiState.update { it.copy(openingHostManagement = false) }
            }
        }
    }

    fun reportHostManagementLaunchFailure(error: Throwable) {
        publishStatus(
            error.localizedMessage?.takeIf { it.isNotBlank() }
                ?: context.getString(R.string.models_error_web_host_config_required),
            false,
        )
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
        viewModelScope.launch {
            try {
                val refreshed = if (target.source == ModelInfo.ModelSource.Local) {
                    val contextWindow = installedLocalRecords.firstOrNull { it.id == target.id }?.contextWindow ?: 4096
                    modelParametersStore.loadLocalParameterSnapshot(target.id, target.name, contextWindow)
                } else {
                    modelParametersStore.loadParameterSnapshot(target.parameterProfileId)
                }
                _uiState.update { state ->
                    state.acceptParameterReload(baseline, refreshed)
                }
            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                _uiState.update { state ->
                    if (state.parameterSnapshot !== baseline) state else state.copy(
                        parameterError = error.localizedMessage ?: context.getString(R.string.models_error_model_unavailable),
                    )
                }
            } finally {
                _uiState.update { state -> if (state.parameterSnapshot !== baseline) state else state.copy(savingParameters = false) }
            }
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
            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                if (_uiState.value.parameterSnapshot === snapshot) {
                    _uiState.update { it.copy(parameterError = error.localizedMessage
                        ?: context.getString(R.string.models_error_model_unavailable)) }
                }
                return@launch
            } finally {
                if (_uiState.value.parameterSnapshot === snapshot) {
                    _uiState.update { it.copy(savingParameters = false) }
                }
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
                        val record = installedLocalRecords.firstOrNull { it.id == target.id }
                        if (record != null) {
                            val clamped = params.copy(
                                maxContextTokens = params.maxContextTokens.coerceIn(512, record.contextWindow.coerceAtLeast(512))
                            )
                            try {
                                localLlamaProvider.start(record, clamped)
                            } catch (cancelled: CancellationException) {
                                throw cancelled
                            } catch (error: Throwable) {
                                publishStatus(context.getString(R.string.models_test_failed_format, error.message.orEmpty()), false)
                            }
                        }
                    }
                }
                ModelInfo.ModelSource.WebHost -> Unit
            }
        }
    }

    private suspend fun configureOpenAiProvider(
        config: ApiModelConfig,
        model: ModelInfo,
        source: String
    ) {
        val params = modelParametersStore.loadParameters(model.parameterProfileId)
        openAiProvider.config = OpenAiProvider.Config(
            baseUrl = config.endpoint,
            apiKey = config.apiKey,
            model = model.id,
            wireProtocol = config.wireProtocol,
            executionCapabilities = model.executionCapabilities,
            temperature = params.temperature,
            topP = params.topP,
            topK = params.topK,
            sendTopK = false,
            maxCompletionTokens = params.maxCompletionTokens
        ).withParameters(params).withResolvedRuntime(config.resolvedRuntime)
        modelService.reconfigure(openAiProvider, model.id, source, model.profileId)
    }

    private suspend fun configureWebHostProvider(): Boolean {
        val host = prefs.pairedWebHost() ?: return false
        webAgentProvider.config = WebAgentProvider.Config(
            hostBaseUrl = host.address,
            token = host.token,
            maxIterations = 0,
            expectedHostId = host.identity,
            clientId = prefs.getOrCreateClientUuid(),
            pinnedCertificateSha256 = host.pin
        )
        modelService.reconfigure(webAgentProvider, "web-host", "web-host")
        return true
    }

    private fun publishStatus(message: String, succeeded: Boolean) {
        _uiState.update {
            it.copy(connectionTestResult = message, connectionTestSucceeded = succeeded)
        }
    }

    private fun String.toModelSource(): ModelInfo.ModelSource? {
        return when (this) {
            "local" -> ModelInfo.ModelSource.Local
            "cloud" -> ModelInfo.ModelSource.Cloud
            "web-host" -> ModelInfo.ModelSource.WebHost
            else -> null
        }
    }
}
