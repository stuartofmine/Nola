package com.nola.ui.screen.chat

import com.nola.data.remote.sse.SseEvent
import com.nola.llm.provider.WebAgentProvider
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collect
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

/**
 * Owns one remote task-projection subscription and its monotonic stream cursor.
 *
 * Input: conversation identity, observation job, and server cursors.
 * Output: whether a subscription is current and the cursor for the next request.
 */
internal class RemoteTaskObservation {
    private var job: Job? = null
    private var conversationId: String? = null
    private var cursor: Long = 0
    private var source: Pair<String, String>? = null

    fun isActiveFor(conversationId: String): Boolean =
        this.conversationId == conversationId && job?.isActive == true

    fun observe(
        scope: CoroutineScope,
        provider: WebAgentProvider,
        configuration: WebAgentProvider.Config,
        conversationId: String,
        /** The conversation as the Host names it, and the epoch of its store. */
        target: suspend () -> Pair<String, String?>,
        isOwnerActive: () -> Boolean,
        shouldReconnect: () -> Boolean,
        onProjection: (SseEvent.TaskProjection) -> Unit,
        onFailure: (Exception) -> Unit,
    ) {
        val owner = configuration.expectedHostId.ifBlank { configuration.hostBaseUrl } to configuration.clientId
        if (source == owner && isActiveFor(conversationId)) return
        this.job?.cancel()
        if (this.conversationId != conversationId || source != owner) cursor = 0
        source = owner
        this.conversationId = conversationId
        val job = scope.launch(start = CoroutineStart.LAZY) {
            var retryDelayMillis = INITIAL_RETRY_DELAY_MILLIS
            while (isActive && isOwnerActive()) {
                try {
                    val (remoteId, epoch) = target()
                    if (!isActive || !isOwnerActive()) break
                    provider.taskProjectionEvents(remoteId, cursor, configuration, epoch).collect { event ->
                        if (!isActive || !isOwnerActive()) throw kotlinx.coroutines.CancellationException("Task observation owner changed")
                        when (event) {
                            is SseEvent.TaskProjection -> if (event.conversationId == remoteId && event.cursor >= cursor)
                                onProjection(event.copy(conversationId = conversationId))
                            is SseEvent.TaskStreamCheckpoint -> if (event.conversationId == remoteId) {
                                if (event.removed) throw kotlinx.coroutines.CancellationException("Host conversation removed")
                                advance(event.cursor)
                            }
                            is SseEvent.V2TaskSnapshot -> if (event.conversationId == remoteId && event.cursor > 0L) {
                                advance(event.cursor)
                            }
                            is SseEvent.V2TaskEvent -> if (event.conversationId == remoteId && event.seq > 0L) {
                                advance(event.seq)
                            }
                            else -> Unit
                        }
                        retryDelayMillis = INITIAL_RETRY_DELAY_MILLIS
                    }
                    if (!shouldReconnect()) break
                    delay(retryDelayMillis)
                } catch (cancelled: kotlinx.coroutines.CancellationException) {
                    throw cancelled
                } catch (error: Exception) {
                    if (!isActive || !isOwnerActive()) break
                    val retryable = when (error) {
                        is com.nola.data.remote.sse.SseStatusException -> error.statusCode in setOf(408, 425, 429) || error.statusCode in 500..599
                        is java.io.IOException -> error !is javax.net.ssl.SSLException
                        else -> false
                    }
                    // A conversation that the Host does not have yet has no tasks either.
                    if ((error as? com.nola.data.remote.sse.SseStatusException)?.statusCode == 404) break
                    if (!retryable) { onFailure(error); break }
                    if (!shouldReconnect()) break
                    delay(retryDelayMillis)
                    retryDelayMillis = (retryDelayMillis * 2).coerceAtMost(MAX_RETRY_DELAY_MILLIS)
                }
            }
        }
        this.job = job
        job.start()
    }

    fun cursor(): Long = cursor

    fun advance(candidate: Long) {
        cursor = maxOf(cursor, candidate)
    }

    fun reset() {
        job?.cancel()
        job = null
        conversationId = null
        source = null
        cursor = 0
    }

    private companion object {
        const val INITIAL_RETRY_DELAY_MILLIS = 500L
        const val MAX_RETRY_DELAY_MILLIS = 4_000L
    }
}
