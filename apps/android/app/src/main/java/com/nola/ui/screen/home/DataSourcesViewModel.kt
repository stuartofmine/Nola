package com.nola.ui.screen.home

import android.content.Context
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import com.nola.R
import com.nola.data.health.AndroidHealthAvailability
import com.nola.data.health.AndroidHealthDataSource
import com.nola.data.health.AndroidHealthPermissionState
import com.nola.data.health.AndroidHealthSummary
import com.nola.data.local.AndroidApplicationRuntime
import com.nola.data.local.datastore.MemoryProfileDataStore
import com.nola.data.repository.AndroidDataSourceRepository
import com.nola.domain.model.CustomDataSourceConfig
import com.nola.domain.model.DataSourceUsageRecord
import dagger.hilt.android.lifecycle.HiltViewModel
import dagger.hilt.android.qualifiers.ApplicationContext
import java.time.Instant
import java.util.concurrent.atomic.AtomicLong
import javax.inject.Inject
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.isActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

data class DataSourcesUiState(
    val isRefreshing: Boolean = false,
    val hasLoaded: Boolean = false,
    val health: AndroidHealthSummary? = null,
    val enabledDocumentCount: Int = 0,
    val documentCharacterCount: Int = 0,
    val enabledToolCount: Int = 0,
    val enabledSkillCount: Int = 0,
    val lastSuccessfulReadAt: Instant? = null,
    val customSources: List<CustomDataSourceConfig> = emptyList(),
    val imapPresets: List<AndroidApplicationRuntime.CoreDataSourcePreset> = emptyList(),
    val recentUsage: List<DataSourceUsageRecord> = emptyList(),
    val validatingSourceId: String? = null,
    val indexingSourceId: String? = null,
    val busySourceIds: Set<String> = emptySet(),
    val operationError: String? = null
)

internal object DataSourcesSwrCache {
    @Volatile
    var snapshot: DataSourcesUiState? = null

    fun store(state: DataSourcesUiState) {
        snapshot = state.copy(
            isRefreshing = false,
            hasLoaded = true,
            validatingSourceId = null,
            indexingSourceId = null,
            busySourceIds = emptySet(),
            operationError = null,
        )
    }
}

@HiltViewModel
class DataSourcesViewModel internal constructor(
    private val operations: DataSourcesUiOperations,
    private val ioDispatcher: CoroutineDispatcher,
    private val fallbackErrorMessage: () -> String = { "Unknown error" },
    private val useSwrCache: Boolean = false,
) : ViewModel() {
    @Inject
    constructor(
        @ApplicationContext context: Context,
        healthDataSource: AndroidHealthDataSource,
        memoryProfileDataStore: MemoryProfileDataStore,
        dataSourceRepository: AndroidDataSourceRepository
    ) : this(
        DataSourcesUiOperations(
            load = { refreshSources, previous ->
                loadDataSourcesSnapshot(
                    healthDataSource,
                    memoryProfileDataStore,
                    dataSourceRepository,
                    refreshSources,
                    previous,
                    fallbackErrorMessage = { context.getString(R.string.common_unknown_error) }
                )
            },
            save = { dataSourceRepository.validateAndUpsert(it); Unit },
            delete = { dataSourceRepository.delete(it) },
            setEnabled = { id, enabled -> dataSourceRepository.setEnabled(id, enabled) },
            index = { dataSourceRepository.indexSource(it); Unit }
        ),
        Dispatchers.IO,
        fallbackErrorMessage = { context.getString(R.string.common_unknown_error) },
        useSwrCache = true,
    )

    private val _uiState = MutableStateFlow(
        if (useSwrCache) DataSourcesSwrCache.snapshot ?: DataSourcesUiState() else DataSourcesUiState()
    )
    val uiState = _uiState.asStateFlow()
    private val errorGeneration = AtomicLong(0L)
    private var isLoadInFlight = false
    private var reloadPending = false
    private var sourceReadPending = false

    init {
        // Opening the picker or management page should not start remote reads.
        // Explicit refresh and Core freshness checks own those operations.
        loadData(refreshSources = false, silent = _uiState.value.hasLoaded)
    }

    fun refresh() {
        loadData(refreshSources = true, silent = false)
    }

    /** Show what Core now holds, without reading the sources again. */
    fun reload() {
        loadData(refreshSources = false, silent = true)
    }

    private fun Throwable.displayMessage(): String =
        localizedMessage?.takeIf { it.isNotBlank() } ?: fallbackErrorMessage()

    private fun loadData(refreshSources: Boolean, silent: Boolean = false) {
        if (!viewModelScope.isActive) return
        if (isLoadInFlight) {
            reloadPending = true
            sourceReadPending = sourceReadPending || refreshSources
            return
        }
        isLoadInFlight = true
        val loadErrorGeneration = errorGeneration.get()
        if (!silent) {
            _uiState.update { it.copy(isRefreshing = true) }
        }
        viewModelScope.launch {
            val previous = _uiState.value
            try {
                val outcome = withContext(ioDispatcher) {
                    sourceOperation { operations.load(refreshSources, previous) }
                }
                _uiState.update { current ->
                    val resolvedError = outcome.exceptionOrNull()?.displayMessage()
                        ?: outcome.getOrNull()?.operationError?.takeIf { it.isNotBlank() }
                    val errorChangedDuringLoad = errorGeneration.get() != loadErrorGeneration
                    outcome.getOrElse { current }.copy(
                        isRefreshing = false,
                        hasLoaded = outcome.isSuccess || current.hasLoaded,
                        validatingSourceId = current.validatingSourceId,
                        indexingSourceId = current.indexingSourceId,
                        busySourceIds = current.busySourceIds,
                        operationError = when {
                            errorChangedDuringLoad -> current.operationError ?: resolvedError
                            refreshSources -> resolvedError
                            else -> resolvedError ?: current.operationError
                        }
                    )
                }
                if (useSwrCache && outcome.isSuccess) {
                    DataSourcesSwrCache.store(_uiState.value)
                }
            } finally {
                isLoadInFlight = false
                _uiState.update { it.copy(isRefreshing = false) }
                if (reloadPending) {
                    val readSources = sourceReadPending
                    reloadPending = false
                    sourceReadPending = false
                    if (viewModelScope.isActive) loadData(refreshSources = readSources, silent = _uiState.value.hasLoaded)
                }
            }
        }
    }

    fun validateAndSave(source: CustomDataSourceConfig, onComplete: (Boolean) -> Unit = {}) {
        if (!viewModelScope.isActive) return
        if (_uiState.value.validatingSourceId != null) return
        errorGeneration.incrementAndGet()
        _uiState.update { it.copy(validatingSourceId = source.id, operationError = null) }
        viewModelScope.launch {
            val result = try {
                withContext(ioDispatcher) { sourceOperation { operations.save(source) } }
            } finally {
                _uiState.update { it.copy(validatingSourceId = null) }
            }
            errorGeneration.incrementAndGet()
            _uiState.update {
                it.copy(
                    validatingSourceId = null,
                    operationError = result.exceptionOrNull()?.displayMessage()
                )
            }
            loadData(refreshSources = false)
            onComplete(result.isSuccess)
        }
    }

    fun delete(sourceId: String) {
        mutate(sourceId) { operations.delete(sourceId) }
    }

    fun setEnabled(sourceId: String, enabled: Boolean) {
        mutate(sourceId) { operations.setEnabled(sourceId, enabled) }
    }

    fun indexSource(sourceId: String, onComplete: (Boolean) -> Unit = {}) {
        if (!viewModelScope.isActive) return
        if (sourceId in _uiState.value.busySourceIds || _uiState.value.indexingSourceId != null) return
        errorGeneration.incrementAndGet()
        _uiState.update {
            it.copy(
                indexingSourceId = sourceId,
                busySourceIds = it.busySourceIds + sourceId,
                operationError = null
            )
        }
        viewModelScope.launch {
            val result = try {
                withContext(ioDispatcher) { sourceOperation { operations.index(sourceId) } }
            } finally {
                _uiState.update {
                    it.copy(
                        indexingSourceId = null,
                        busySourceIds = it.busySourceIds - sourceId
                    )
                }
            }
            errorGeneration.incrementAndGet()
            _uiState.update {
                it.copy(
                    indexingSourceId = null,
                    busySourceIds = it.busySourceIds - sourceId,
                    operationError = result.exceptionOrNull()?.displayMessage()
                )
            }
            loadData(refreshSources = false)
            onComplete(result.isSuccess)
        }
    }

    private fun mutate(sourceId: String, operation: suspend () -> Unit) {
        if (!viewModelScope.isActive) return
        if (sourceId in _uiState.value.busySourceIds) return
        errorGeneration.incrementAndGet()
        _uiState.update {
            it.copy(
                busySourceIds = it.busySourceIds + sourceId,
                operationError = null
            )
        }
        viewModelScope.launch {
            val result = try {
                withContext(ioDispatcher) { sourceOperation { operation() } }
            } finally {
                _uiState.update { it.copy(busySourceIds = it.busySourceIds - sourceId) }
            }
            errorGeneration.incrementAndGet()
            _uiState.update {
                it.copy(
                    busySourceIds = it.busySourceIds - sourceId,
                    operationError = result.exceptionOrNull()?.displayMessage()
                )
            }
            loadData(refreshSources = false)
        }
    }

    fun reportOperationError(message: String) {
        errorGeneration.incrementAndGet()
        _uiState.update { it.copy(operationError = message) }
    }

    fun clearOperationError() {
        errorGeneration.incrementAndGet()
        _uiState.update { it.copy(operationError = null) }
    }
}

internal data class DataSourcesUiOperations(
    val load: suspend (Boolean, DataSourcesUiState) -> DataSourcesUiState,
    val save: suspend (CustomDataSourceConfig) -> Unit,
    val delete: suspend (String) -> Unit,
    val setEnabled: suspend (String, Boolean) -> Unit,
    val index: suspend (String) -> Unit = {}
)

private suspend fun loadDataSourcesSnapshot(
    healthDataSource: AndroidHealthDataSource,
    memoryProfileDataStore: MemoryProfileDataStore,
    dataSourceRepository: AndroidDataSourceRepository,
    refreshSources: Boolean,
    previous: DataSourcesUiState,
    fallbackErrorMessage: () -> String
): DataSourcesUiState {
    val refreshResult = sourceOperation {
        if (refreshSources) dataSourceRepository.refreshAll()
    }
    // Let loadData keep the previous snapshot on a failed local read. A failed
    // read must never count as a successful first load of an empty directory.
    val profile = memoryProfileDataStore.getSnapshot()
    val health = if (!refreshSources && previous.health != null) previous.health else sourceOperation {
        healthDataSource.readSummary(days = 7)
    }.getOrElse { error ->
        val availability = healthDataSource.availability()
        AndroidHealthSummary(
            availability = availability,
            permissionState = if (availability == AndroidHealthAvailability.Available) {
                AndroidHealthPermissionState.Missing
            } else {
                AndroidHealthPermissionState.Unavailable
            },
            error = error.localizedMessage?.takeIf { it.isNotBlank() } ?: fallbackErrorMessage(),
        )
    }
    val enabledDocuments = profile.uploadedDocuments.filter { it.enabled && it.content.isNotBlank() }
    val lastSourceRead = profile.customDataSources.mapNotNull { it.lastSuccessfulReadAt }.maxOrNull()?.let(Instant::ofEpochMilli)
    val lastHealthRead = health.updatedAt.takeIf {
        health.permissionState == AndroidHealthPermissionState.Granted && health.error == null
    }
    return DataSourcesUiState(
        health = health,
        enabledDocumentCount = enabledDocuments.size,
        documentCharacterCount = enabledDocuments.sumOf { it.content.length },
        enabledToolCount = profile.mcpServers.count { it.enabled },
        enabledSkillCount = profile.uploadedSkills.count { it.enabled && it.content.isNotBlank() },
        lastSuccessfulReadAt = listOfNotNull(lastHealthRead, lastSourceRead).maxOrNull(),
        customSources = profile.customDataSources,
        imapPresets = memoryProfileDataStore.dataSourcePresets().filter { it.kind == "imap" },
        recentUsage = profile.dataSourceUsageRecords.sortedByDescending { it.usedAt }.take(20),
        operationError = refreshResult.exceptionOrNull()?.let { error ->
            error.localizedMessage?.takeIf { it.isNotBlank() } ?: fallbackErrorMessage()
        },
    )
}

private inline fun <T> sourceOperation(block: () -> T): Result<T> = try {
    Result.success(block())
} catch (error: CancellationException) {
    throw error
} catch (error: Exception) {
    Result.failure(error)
}
