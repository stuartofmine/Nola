// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.data.remote.api

import java.net.ConnectException
import java.net.NoRouteToHostException
import java.net.SocketTimeoutException
import java.net.URI
import java.net.UnknownHostException
import java.nio.channels.UnresolvedAddressException
import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive

/**
 * Coalesces concurrent reachability probes per host origin and suppresses repeated
 * automatic background retries against an unreachable host for 30 seconds.
 * Manual retries can bypass an offline result or share one follow-up to an in-flight probe.
 */
object AndroidHostReadGate {
    private const val COOLDOWN_NANOS = 30_000_000_000L

    private data class Origin(val scheme: String, val host: String, val port: Int) {
        companion object {
            fun parse(rawUrl: String): Origin? {
                val uri = runCatching { URI(rawUrl.trim()) }.getOrNull() ?: return null
                val scheme = uri.scheme?.lowercase() ?: return null
                val host = uri.host?.lowercase()?.takeIf { it.isNotEmpty() } ?: return null
                val port = if (uri.port > 0) uri.port else if (scheme == "https") 443 else 80
                return Origin(scheme, host, port)
            }
        }
    }

    private sealed interface State {
        data class Probing(val ticket: UUID, val signal: CompletableDeferred<Unit>) : State
        data class Ready(val ticket: UUID, val recordedNano: Long) : State
        data class Offline(val ticket: UUID, val message: String, val recordedNano: Long) : State
    }

    private fun isFresh(recordedNano: Long, nowNano: Long): Boolean {
        return nowNano - recordedNano in 0 until COOLDOWN_NANOS
    }

    private val lock = Any()
    private val origins = HashMap<Origin, State>()

    /** Clear cached offline cooldowns immediately on network change or foreground resume. */
    fun clearOfflineCooldown() {
        synchronized(lock) {
            origins.entries.removeIf { (_, state) -> state is State.Offline }
        }
    }

    fun isOfflineException(error: Throwable): Boolean {
        var current: Throwable? = error
        var depth = 0
        while (current != null && depth < 6) {
            if (current is CancellationException) return false
            if (current is ConnectException ||
                current is NoRouteToHostException ||
                current is UnknownHostException ||
                current is SocketTimeoutException ||
                current is UnresolvedAddressException ||
                current.javaClass.simpleName == "HttpRequestTimeoutException" ||
                current.javaClass.simpleName == "ConnectTimeoutException"
            ) {
                return true
            }
            current = current.cause
            depth++
        }
        return false
    }

    suspend fun <T> read(
        baseUrl: String,
        retry: Boolean = false,
        automatic: Boolean = true,
        operation: suspend () -> T,
    ): T {
        if (!automatic) return operation()
        val origin = Origin.parse(baseUrl) ?: return operation()
        val ticket = acquire(origin, retry)
        return try {
            currentCoroutineContext().ensureActive()
            val value = operation()
            finish(origin, ticket, null)
            value
        } catch (t: Throwable) {
            finish(origin, ticket, t)
            throw t
        }
    }

    private suspend fun acquire(origin: Origin, retry: Boolean): UUID {
        // Only the first waiter may replace the failed probe it joined. Other waiters
        // see the replacement ticket, even if that probe finished before they woke.
        var joined: UUID? = null
        while (true) {
            currentCoroutineContext().ensureActive()
            var waitOn: CompletableDeferred<Unit>? = null
            val acquired: UUID? = synchronized(lock) {
                val now = System.nanoTime()
                when (val state = origins[origin]) {
                    is State.Ready -> if (isFresh(state.recordedNano, now)) state.ticket else null
                    is State.Offline -> {
                        val mayRetry = retry && (joined == null || joined == state.ticket)
                        if (isFresh(state.recordedNano, now) && !mayRetry) {
                            throw ConnectException(state.message)
                        }
                        null
                    }
                    is State.Probing -> {
                        if (joined == null) joined = state.ticket
                        waitOn = state.signal
                        null
                    }
                    null -> null
                } ?: if (waitOn == null) {
                    origins.entries.removeIf { (_, st) ->
                        when (st) {
                            is State.Probing -> false
                            is State.Ready -> !isFresh(st.recordedNano, now)
                            is State.Offline -> !isFresh(st.recordedNano, now)
                        }
                    }
                    val ticket = UUID.randomUUID()
                    origins[origin] = State.Probing(ticket, CompletableDeferred())
                    ticket
                } else {
                    null
                }
            }
            if (acquired != null) return acquired
            waitOn?.await()
        }
    }

    // Cleanup cannot suspend: even a cancelled probe must release its waiters.
    private fun finish(origin: Origin, ticket: UUID, error: Throwable?) {
        val offline = error != null && isOfflineException(error)
        var toWake: CompletableDeferred<Unit>? = null
        synchronized(lock) {
            val now = System.nanoTime()
            when (val current = origins[origin]) {
                is State.Probing -> if (current.ticket == ticket) {
                    toWake = current.signal
                    origins[origin] = when {
                        offline -> State.Offline(ticket, error?.message ?: "Host unreachable", now)
                        error == null -> State.Ready(ticket, now)
                        else -> {
                            origins.remove(origin)
                            return@synchronized
                        }
                    }
                }
                is State.Ready -> if (current.ticket == ticket && offline) {
                    origins[origin] = State.Offline(ticket, error?.message ?: "Host unreachable", now)
                }
                else -> Unit
            }
        }
        toWake?.complete(Unit)
    }
}
