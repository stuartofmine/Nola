package com.nola.ui.screen.chat

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch

/**
 * Owns request generations and the optional history lookup tied to a conversation load.
 *
 * Input: a new load/invalidation signal and a candidate request generation.
 * Output: monotonically increasing generations and an authoritative commit decision.
 */
internal class ConversationLoadCoordinator {
    private var generation: Long = 0
    private var compactionSourceLookup: Job? = null

    // A row being opened is already the selection for the directory, even
    // while its history is still loading. Only the progress indicator waits.
    data class Opening(
        val id: String,
        val showProgress: Boolean = false,
        val selectedInDirectory: Boolean = false,
    )
    private val pending = MutableStateFlow<Opening?>(null)
    val opening = pending.asStateFlow()
    private var progress: Job? = null

    fun beginRequest(): Long {
        cancelCompactionLookup()
        return invalidate()
    }

    fun trackOpening(scope: CoroutineScope, request: Long, id: String) {
        if (!isCurrent(request)) return
        pending.value = Opening(id)
        progress = scope.launch {
            delay(150L)
            if (isCurrent(request)) pending.value = pending.value?.copy(showProgress = true)
        }
    }

    // A cold launch restores the last selection without any user action.
    // Tapping that same row joins its request and enables inline progress.
    suspend fun awaitDirectorySelection(id: String): Boolean {
        val active = pending.value ?: return true
        if (active.id != id) return false
        val request = generation
        pending.value = active.copy(selectedInDirectory = true)
        pending.first { it?.id != id || !isCurrent(request) }
        return isCurrent(request)
    }

    fun finishOpening(request: Long) {
        if (isCurrent(request)) clearOpening()
    }

    fun invalidate(): Long {
        // A directory tap can resume immediately when pending becomes null.
        // Retire the old request before waking anyone waiting for it.
        generation += 1
        clearOpening()
        return generation
    }

    private fun clearOpening() {
        progress?.cancel()
        progress = null
        pending.value = null
    }

    fun currentGeneration(): Long = generation

    // Observation is admitted by the selected load identity, not by whether
    // that same load painted Streaming and disabled the input control.
    fun isCurrent(requestedGeneration: Long): Boolean = requestedGeneration == generation

    fun shouldCommit(requestedGeneration: Long): Boolean =
        ConversationLoadCommitGate.shouldCommit(
            requestedGeneration = requestedGeneration,
            currentGeneration = generation,
        )

    fun startCompactionLookup(
        scope: CoroutineScope,
        block: suspend CoroutineScope.() -> Unit,
    ) {
        compactionSourceLookup?.cancel()
        val job = scope.launch(start = CoroutineStart.LAZY, block = block)
        compactionSourceLookup = job
        job.start()
    }

    fun cancelCompactionLookup() {
        compactionSourceLookup?.cancel()
        compactionSourceLookup = null
    }
}
