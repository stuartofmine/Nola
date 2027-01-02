// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.scheduled

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import com.nola.data.repository.AndroidDataSourceRepository
import com.nola.data.repository.ScheduledTask
import com.nola.data.repository.ScheduledTasks
import com.nola.data.repository.TaskSchedule
import com.nola.util.DiagnosticLog as Log
import com.nola.work.TaskScheduler
import dagger.hilt.android.lifecycle.HiltViewModel
import javax.inject.Inject
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** Keeps the wake-up of the phone in step with the tasks for as long as the app is open. */
@HiltViewModel
class TaskWakeViewModel @Inject constructor(private val scheduler: TaskScheduler) : ViewModel() {
    init { follow() }

    fun follow() {
        viewModelScope.launch {
            try { scheduler.plan() } catch (cancelled: CancellationException) { throw cancelled } catch (error: Exception) {
                Log.w("ScheduledTasks", "The next task could not be planned", error)
            }
        }
    }
}

data class ScheduledTasksState(
    /** Null until Core has answered once. */
    val tasks: List<ScheduledTask>? = null,
    val failure: String? = null,
    /** The tasks that are being changed. The editor of a new one has no id. */
    val busy: Set<String> = emptySet(),
    val saveFailure: String? = null,
)

@HiltViewModel
class ScheduledTasksViewModel @Inject constructor(
    private val tasks: ScheduledTasks, private val scheduler: TaskScheduler, private val sources: AndroidDataSourceRepository,
) : ViewModel() {
    private val mutableState = MutableStateFlow(ScheduledTasksState())
    val state = mutableState.asStateFlow()

    init { load() }

    internal suspend fun sourceChoices() = sources.automationChoices()

    fun load() {
        viewModelScope.launch { attempt({ why -> copy(failure = why) }) { read() } }
    }

    private suspend fun read() {
        val found = tasks.list()
        // What runs next comes first, what is off comes last.
        val sorted = found.sortedWith(compareBy<ScheduledTask> { !it.enabled }.thenBy { it.dueAtMs ?: it.nextAtMs ?: Long.MAX_VALUE }.thenBy { it.name.lowercase() })
        mutableState.update { it.copy(tasks = sorted, failure = null) }
    }

    fun beginEditing() = mutableState.update { it.copy(saveFailure = null) }

    internal fun save(task: ScheduledTask?, name: String, prompt: String, schedule: TaskSchedule, source: String?, url: String, onSaved: () -> Unit) =
        change(task?.id ?: NEW, { why -> copy(saveFailure = why) }, onSaved) { tasks.save(task, name, prompt, schedule, source, url) }

    fun setEnabled(id: String, enabled: Boolean, onDone: () -> Unit) = change(id, onDone = onDone) { tasks.setEnabled(id, enabled) }
    fun delete(id: String) = change(id) { tasks.delete(id) }
    fun runNow(id: String) = change(id) { scheduler.runNow(id) }

    private fun change(id: String, failed: ScheduledTasksState.(String) -> ScheduledTasksState = { copy(failure = it) }, onDone: () -> Unit = {}, write: suspend () -> Unit) {
        // Set before launching, so that a second tap cannot write again.
        if (id in state.value.busy) return
        mutableState.update { it.copy(busy = it.busy + id, failure = null, saveFailure = null) }
        viewModelScope.launch {
            val done = attempt(failed) {
                // The phone must wake for what was written, also when the page closes now.
                withContext(NonCancellable) { write(); scheduler.plan() }
                read()
            }
            mutableState.update { it.copy(busy = it.busy - id) }
            if (done) onDone()
        }
    }

    private suspend fun attempt(failed: ScheduledTasksState.(String) -> ScheduledTasksState, block: suspend () -> Unit): Boolean = try {
        block()
        true
    } catch (cancelled: CancellationException) { throw cancelled } catch (error: Exception) {
        mutableState.update { it.failed(error.localizedMessage ?: error.javaClass.simpleName) }
        false
    }

    internal companion object { const val NEW = "" }
}
