package com.nola.ui.screen.chat

import com.nola.core.AndroidAgentTurnHandle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch

/**
 * Owns process-local state for one active assistant turn.
 *
 * Input: generation jobs, a device coordinator, and Core projection events.
 * Output: cancellable runtime handles and reduced UI state; no persistence is performed here.
 */
internal class ChatTurnRuntime {
    var conversationOwner: String? = null
        private set
    fun bindOwner(conversationId: String) {
        conversationOwner = conversationId
    }
    fun owns(conversationId: String?): Boolean = conversationId != null && conversationOwner == conversationId
    private var generationJob: Job? = null
    private var agentTurnHandle: AndroidAgentTurnHandle? = null

    fun hasActiveGeneration(): Boolean = generationJob?.isActive == true
    fun hasOutstandingGeneration(): Boolean = generationJob?.isCompleted == false
    suspend fun awaitGenerationEnd() { generationJob?.join() }

    fun replaceGeneration(job: Job) {
        generationJob?.cancel()
        generationJob = job
    }

    fun startGeneration(scope: CoroutineScope, block: suspend CoroutineScope.() -> Unit): Job {
        val job = scope.launch(start = CoroutineStart.LAZY, block = block)
        replaceGeneration(job)
        job.invokeOnCompletion { clearGenerationIfCurrent(job) }
        job.start()
        return job
    }

    fun cancelGeneration() {
        generationJob?.cancel()
    }

    fun clearGenerationIfCurrent(job: Job?) {
        if (job != null && job.isCompleted && generationJob == job) generationJob = null
    }

    fun bindAgentTurnHandle(handle: AndroidAgentTurnHandle) {
        agentTurnHandle = handle
    }

    fun clearAgentTurnHandle(handle: AndroidAgentTurnHandle) {
        if (agentTurnHandle === handle) agentTurnHandle = null
    }

    fun agentTurnHandle(): AndroidAgentTurnHandle? = agentTurnHandle
}
