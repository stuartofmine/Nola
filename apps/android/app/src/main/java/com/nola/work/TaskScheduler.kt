// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.work

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.net.ConnectivityManager
import androidx.work.Constraints
import androidx.work.ExistingWorkPolicy
import androidx.work.NetworkType
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.WorkManager
import androidx.work.await
import androidx.work.workDataOf
import com.nola.data.repository.ScheduledTask
import com.nola.data.repository.ScheduledTasks
import com.nola.util.DiagnosticLog as Log
import dagger.hilt.android.qualifiers.ApplicationContext
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.TimeUnit
import javax.inject.Inject
import javax.inject.Singleton
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/** Wakes the phone for its scheduled tasks. Core says which ones are due and keeps what came of them. */
@Singleton
class TaskScheduler @Inject constructor(
    @ApplicationContext private val context: Context, private val tasks: ScheduledTasks,
) {
    private val work get() = WorkManager.getInstance(context)
    private val planning = Mutex()
    private val running = Mutex()
    /** The wake-up that is at work. It asks for the next one itself, and a new request would stop it. */
    @Volatile private var awake = false
    private val tried = ConcurrentHashMap<String, Long>()

    /** Asks the system to wake Nola for the next task. */
    suspend fun plan() = planning.withLock { if (!awake) plan(ExistingWorkPolicy.REPLACE) }

    private suspend fun plan(policy: ExistingWorkPolicy) {
        val now = System.currentTimeMillis()
        val all = tasks.list()
        // Without a network nothing starts. A due task stays due until the phone is online again.
        val online = online()
        if (!online && all.any { it.dueAtMs != null }) work.enqueueUniqueWork(ONLINE, ExistingWorkPolicy.KEEP,
            OneTimeWorkRequestBuilder<ScheduledActionWorker>().setInputData(workDataOf(ScheduledActionWorker.KEY_WAKE to ONLINE))
                .setConstraints(Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build()).build()).await()
        val next = all.mapNotNull { task ->
            if (task.dueAtMs == null) task.nextAtMs else if (online) maxOf(now, waitsUntil(task)) else null
        }.minOrNull()
        if (next != null) work.enqueueUniqueWork(WAKE, policy,
            OneTimeWorkRequestBuilder<ScheduledActionWorker>().setInputData(workDataOf(ScheduledActionWorker.KEY_WAKE to WAKE))
                .setInitialDelay(next - now, TimeUnit.MILLISECONDS).build()).await()
        else if (policy == ExistingWorkPolicy.REPLACE) work.cancelUniqueWork(WAKE).await()
    }

    /** Runs what is due, one after the other, and asks to be woken for the next one. */
    internal suspend fun wake(by: String, run: suspend (ScheduledTask, Long) -> Unit) = running.withLock {
        val waked = by == WAKE
        if (waked) planning.withLock { awake = true }
        try {
            if (online()) for (task in tasks.list()) {
                val due = task.dueAtMs ?: continue
                if (System.currentTimeMillis() < waitsUntil(task)) continue
                tried[task.id] = System.currentTimeMillis()
                try { run(task, due) } catch (cancelled: CancellationException) { throw cancelled } catch (error: Exception) {
                    Log.w("TaskScheduler", "A scheduled task did not start", error)
                }
            }
            planning.withLock {
                plan(if (waked) ExistingWorkPolicy.APPEND_OR_REPLACE else ExistingWorkPolicy.REPLACE)
                awake = false
            }
        } finally { awake = false }
    }

    /** Starts a task now, whatever its schedule says and also while it is off. */
    suspend fun runNow(id: String) {
        val now = System.currentTimeMillis()
        work.enqueueUniqueWork("scheduled_task_now_$id", ExistingWorkPolicy.KEEP, OneTimeWorkRequestBuilder<ScheduledActionWorker>()
            .setInputData(workDataOf(ScheduledActionWorker.KEY_TASK to id, ScheduledActionWorker.KEY_AT to now)).build()).await()
    }

    private fun waitsUntil(task: ScheduledTask) = (tried[task.id] ?: 0L) + PAUSE_MS

    private fun online() = context.getSystemService(ConnectivityManager::class.java)?.activeNetwork != null

    internal companion object {
        const val WAKE = "scheduled_tasks"
        const val ONLINE = "scheduled_tasks_online"
        /** A due task that could not be settled waits this long, so that it does not run in circles. */
        private const val PAUSE_MS = 5 * 60_000L
    }
}

/** The system wakes the phone after a length of time. When its clock or zone changes, a task is due at another moment. */
class ClockChangeReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != Intent.ACTION_TIMEZONE_CHANGED && intent.action != Intent.ACTION_TIME_CHANGED) return
        WorkManager.getInstance(context).enqueueUniqueWork("scheduled_tasks_clock", ExistingWorkPolicy.REPLACE, OneTimeWorkRequestBuilder<ScheduledActionWorker>().build())
    }
}
