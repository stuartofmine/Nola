package com.nola.ui.screen.scheduled

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import com.nola.data.local.db.entity.ExecutionResultEntity
import com.nola.data.local.db.entity.ScheduledActionEntity
import com.nola.data.repository.AndroidDataSourceRepository
import com.nola.data.repository.ScheduledActionRepository
import com.nola.work.ScheduledActionScheduler
import dagger.hilt.android.lifecycle.HiltViewModel
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.NonCancellable
import javax.inject.Inject

data class ScheduledActionsUiState(
    val actions: List<ScheduledActionEntity> = emptyList(),
    val latestResultsByAction: Map<String, ExecutionResultEntity> = emptyMap(),
    val recentResults: List<ExecutionResultEntity> = emptyList(),
    val isLoading: Boolean = false,
    val errorMessage: String? = null,
    val busyActionIds: Set<String> = emptySet(),
    val savingActionId: String? = null,
    val saveErrorMessage: String? = null,
    val savePersistedBeforeFailure: Boolean = false,
)

/** Keeps the device schedule in step with Core for as long as the app is open. */
@HiltViewModel
class AutomationFollowViewModel @Inject constructor(private val repo: ScheduledActionRepository) : ViewModel() {
    init { follow() }

    fun follow() {
        viewModelScope.launch {
            try {
                repo.sync()
            } catch (error: CancellationException) {
                throw error
            } catch (error: Exception) {
                com.nola.util.DiagnosticLog.w("ScheduledActions", "Automations could not be read from Core", error)
            }
        }
    }
}

@HiltViewModel
class ScheduledActionsViewModel @Inject constructor(
    private val repo: ScheduledActionRepository,
    private val scheduler: ScheduledActionScheduler,
    private val dataSources: AndroidDataSourceRepository,
) : ViewModel() {
    internal suspend fun sourceChoices() = dataSources.automationChoices()

    private suspend fun cancel(id: String) = withContext(Dispatchers.IO) { scheduler.cancel(id) }

    private val _uiState = MutableStateFlow(ScheduledActionsUiState())
    val uiState: StateFlow<ScheduledActionsUiState> = _uiState.asStateFlow()

    private var observation: kotlinx.coroutines.Job? = null

    init { loadActions() }

    fun loadActions() {
        observation?.cancel()
        observation = viewModelScope.launch {
            _uiState.update { it.copy(isLoading = true, errorMessage = null) }
            try {
                repo.sync()
                kotlinx.coroutines.flow.combine(
                    repo.observeAll(), repo.observeLatestPerAction(), repo.observeRecentResults(limit = 10),
                ) { actions, latest, recent ->
                    Triple(actions, latest.associateBy { it.actionId }, recent)
                }.collectLatest { (actions, latest, recent) ->
                    _uiState.update { it.copy(actions = actions, latestResultsByAction = latest,
                        recentResults = recent, isLoading = false) }
                }
            } catch (error: CancellationException) {
                throw error
            } catch (error: Exception) {
                _uiState.update { it.copy(isLoading = false, errorMessage = error.localizedMessage.orEmpty()) }
            }
        }
    }

    fun beginEditing() {
        if (_uiState.value.savingActionId == null) {
            _uiState.update { it.copy(saveErrorMessage = null, savePersistedBeforeFailure = false) }
        }
    }

    fun save(action: ScheduledActionEntity, onSaved: () -> Unit = {}) {
        if (_uiState.value.savingActionId != null || action.id in _uiState.value.busyActionIds) return
        // Set synchronously before launching, so a second tap cannot enqueue another write.
        _uiState.update { it.copy(savingActionId = action.id, saveErrorMessage = null, savePersistedBeforeFailure = false) }
        viewModelScope.launch {
            var persisted = false
            try {
                val previous = repo.getById(action.id)
                val replace = withContext(Dispatchers.IO) { scheduler.prepare(action) }
                withContext(NonCancellable + Dispatchers.IO) {
                    repo.create(action)
                    persisted = true
                    try {
                        replace()
                    } catch (error: Throwable) {
                        if (previous == null) {
                            repo.delete(action.id)
                            scheduler.cancel(action.id)
                        } else {
                            repo.create(previous)
                            scheduler.schedule(previous)
                        }
                        persisted = false
                        throw error
                    }
                }
                _uiState.update { it.copy(savingActionId = null) }
                onSaved()
            } catch (error: CancellationException) {
                throw error
            } catch (error: Exception) {
                _uiState.update { it.copy(saveErrorMessage = error.localizedMessage.orEmpty(), savePersistedBeforeFailure = persisted) }
            } finally {
                _uiState.update { it.copy(savingActionId = null) }
            }
        }
    }

    fun delete(id: String) {
        mutate(id) {
            val existing = repo.getById(id)
            repo.delete(id)
            try {
                cancel(id)
            } catch (error: Throwable) {
                if (existing != null) {
                    withContext(NonCancellable) {
                        repo.create(existing)
                        withContext(Dispatchers.IO) { scheduler.schedule(existing) }
                    }
                }
                throw error
            }
        }
    }

    fun toggle(id: String, enabled: Boolean, onToggled: () -> Unit = {}) {
        mutate(id) {
            val previous = requireNotNull(repo.getById(id))
            val replace = withContext(Dispatchers.IO) { scheduler.prepare(previous.copy(enabled = enabled)) }
            withContext(NonCancellable + Dispatchers.IO) {
                repo.setEnabled(id, enabled)
                try {
                    replace()
                } catch (error: Throwable) {
                    repo.setEnabled(id, previous.enabled)
                    scheduler.schedule(previous)
                    throw error
                }
            }
            onToggled()
        }
    }

    fun runNow(id: String) {
        mutate(id) {
            val existing = requireNotNull(repo.getById(id))
            withContext(Dispatchers.IO) { scheduler.runNow(existing) }
        }
    }

    private fun mutate(id: String, operation: suspend () -> Unit) {
        if (id == _uiState.value.savingActionId || id in _uiState.value.busyActionIds) return
        _uiState.update {
            it.copy(
                errorMessage = null,
                busyActionIds = it.busyActionIds + id
            )
        }
        viewModelScope.launch {
            runCatching { operation() }
                .onSuccess {
                    _uiState.update { state ->
                        state.copy(busyActionIds = state.busyActionIds - id)
                    }
                }
                .onFailure { error ->
                    if (error is CancellationException) throw error
                    _uiState.update { state ->
                        state.copy(
                            errorMessage = error.localizedMessage.orEmpty(),
                            busyActionIds = state.busyActionIds - id
                        )
                    }
                }
        }
    }
}
