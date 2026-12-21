package com.nola.ui.screen.home

import android.content.Context
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import com.nola.R
import com.nola.data.health.AndroidHealthAvailability
import com.nola.data.health.AndroidHealthDataSource
import com.nola.data.health.AndroidHealthPermissionState
import com.nola.data.health.AndroidHealthSummary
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
        loadData(refreshSources = true, silent = _uiState.value.hasLoaded)
    }

    fun refresh() {
        loadData(refreshSources = true, silent = false)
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
                val profileResult = sourceOperation { memoryProfileDataStore.getSnapshot() }
                val profile = profileResult.getOrNull()
                val health = if (!refreshSources) previous.health else sourceOperation {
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
                        error = error.localizedMessage?.takeIf { it.isNotBlank() } ?: fallbackErrorMessage()
                    )
                }
                return DataSourcesUiState(
                    isRefreshing = false,
                    health = health,
                    enabledDocumentCount = profile?.uploadedDocuments?.count { it.enabled && it.content.isNotBlank() }
                        ?: previous.enabledDocumentCount,
                    documentCharacterCount = profile?.uploadedDocuments
                        ?.filter { it.enabled }
                        ?.sumOf { it.content.length }
                        ?: previous.documentCharacterCount,
                    enabledToolCount = profile?.mcpServers?.count { it.enabled }
                        ?: previous.enabledToolCount,
                    enabledSkillCount = profile?.uploadedSkills?.count { it.enabled && it.content.isNotBlank() }
                        ?: previous.enabledSkillCount,
                    lastSuccessfulReadAt = health?.updatedAt
                        ?.takeIf { health.permissionState == AndroidHealthPermissionState.Granted && health.error == null }
                        ?: profile?.customDataSources?.mapNotNull { it.lastSuccessfulReadAt }?.maxOrNull()?.let(Instant::ofEpochMilli)
                        ?: previous.lastSuccessfulReadAt,
                    customSources = profile?.customDataSources ?: previous.customSources,
                    recentUsage = profile?.dataSourceUsageRecords?.sortedByDescending { it.usedAt }?.take(20)
                        ?: previous.recentUsage,
                    validatingSourceId = previous.validatingSourceId,
                    indexingSourceId = previous.indexingSourceId,
                    busySourceIds = previous.busySourceIds,
                    operationError = (refreshResult.exceptionOrNull() ?: profileResult.exceptionOrNull())?.let { error ->
                        error.localizedMessage?.takeIf { it.isNotBlank() } ?: fallbackErrorMessage()
                    }
                )
}

private inline fun <T> sourceOperation(block: () -> T): Result<T> = try {
    Result.success(block())
} catch (error: CancellationException) {
    throw error
} catch (error: Exception) {
    Result.failure(error)
}
