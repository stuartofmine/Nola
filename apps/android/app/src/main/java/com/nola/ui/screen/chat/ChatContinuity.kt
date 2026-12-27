// SPDX-License-Identifier: Apache-2.0
package com.nola.ui.screen.chat

import android.content.Context
import android.net.Uri
import com.nola.data.local.AndroidApplicationRuntime
import com.nola.data.remote.api.ComputerConversation
import com.nola.data.remote.api.HandoffLease
import com.nola.data.remote.api.HandoffStatus
import com.nola.data.remote.api.WebHostApiService
import com.nola.data.remote.api.WebHostStatusException
import com.nola.llm.provider.WebAgentProvider
import java.io.File
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

internal class ConversationTarget(val id: String, val host: WebAgentProvider.Config? = null)
internal data class ComputerDirectory(val hostId: String, val conversations: List<ComputerConversation>)
internal data class ConversationLock(
    val status: HandoffStatus? = null, val requiresHandoff: Boolean = false, val unavailable: Boolean = false,
) {
    val held: Boolean get() = status?.owned == true && !unavailable
    val blocked: Boolean get() = !held && (requiresHandoff || status?.active == true)
}

internal data class SideQuestion(val owner: String, val question: String, val answer: String? = null, val failed: Boolean = false) {
    val pending get() = answer == null && !failed
}

/** Only the active screen retains the temporary capability. Core owns the lock and the transcript. */
internal class ChatContinuity(
    private val scope: CoroutineScope,
    private val api: WebHostApiService,
    private val runtime: AndroidApplicationRuntime,
    private val activeHost: suspend () -> WebAgentProvider.Config,
    private val route: suspend (String) -> ConversationTarget,
    private val requiresHandoff: suspend (String) -> Boolean,
    private val open: suspend (WebAgentProvider.Config, ComputerConversation) -> String,
    private val relinquish: (String) -> Unit,
) {
    private val acquiring = Mutex()
    @Volatile private var lease: HandoffLease? = null
    val currentOwner = MutableStateFlow<String?>(null)
    val side = MutableStateFlow<SideQuestion?>(null)
    private var sideRequest: Job? = null
    val releaseFailed = MutableStateFlow(false)

    suspend fun directory(): ComputerDirectory {
        val host = activeHost()
        val list = api.computerConversations(host)
        check(activeHost() == host)
        return ComputerDirectory(host.expectedHostId, list)
    }

    suspend fun acquire(hostId: String, row: ComputerConversation): String = acquiring.withLock {
        check(!row.locked && lease == null)
        val host = activeHost()
        check(host.expectedHostId == hostId)
        // Include deep sleep when checking whether a retained foreground key is still usable.
        val token = HandoffLease(host, row.id, android.os.SystemClock::elapsedRealtimeNanos)
        try {
            api.changeHandoff(token, "acquire")
            check(activeHost() == host)
            val id = open(host, row)
            currentCoroutineContext().ensureActive()
            check(token.valid())
            lease = token
            currentOwner.value = id
            releaseFailed.value = false
            id
        } catch (failure: Throwable) {
            // The server can have acquired the lease even if its reply was lost.
            if (token.valid() || failure !is WebHostStatusException) discard(token, unconfirmed = true)
            throw failure
        }
    }

    private fun discard(token: HandoffLease, unconfirmed: Boolean = false) {
        // Detach synchronously so that a late heartbeat cannot reactivate this key.
        val shouldRelease = token.valid() || unconfirmed && token.unconfirmed()
        api.forgetHandoff(token)
        if (!shouldRelease) return
        CoroutineScope(Dispatchers.IO).launch {
            try {
                withTimeout(5_000) { api.changeHandoff(token, "release") }
            } catch (_: Exception) {
                // Without a heartbeat the Host releases it within one TTL.
                releaseFailed.value = true
            }
        }
    }

    fun leave(id: String? = currentOwner.value) {
        if (id != null && side.value?.owner == id) clearQuestion()
        if (id == null || id != currentOwner.value) return
        val token = lease
        currentOwner.value = null
        lease = null
        relinquish(id)
        if (token != null) discard(token)
    }

    fun owns(id: String) = currentOwner.value == id && lease?.valid() == true

    suspend fun ensureWritable(id: String) {
        if (requiresHandoff(id) && !owns(id)) throw WebHostStatusException(409, "handoff_expired")
    }

    suspend fun observe(id: String, show: (ConversationLock) -> Unit) {
        val current = lease?.takeIf { currentOwner.value == id }
        if (current != null) {
            try {
                if (!current.valid()) throw WebHostStatusException(409, "handoff_expired")
                var status = api.handoffStatus(current.host, current.conversation)
                while (lease === current && status.owned && current.valid()) {
                    show(ConversationLock(status, requiresHandoff = true))
                    // A phone may return from the background just before the deadline.
                    val delayMs = (current.remainingMs() - 5_000L).coerceIn(0L, 20_000L)
                    val lost = withTimeoutOrNull(delayMs) { current.invalidated.first { it } } == true
                    if (lost || !current.valid() || lease !== current) break
                    status = api.changeHandoff(current, "renew")
                }
                if (!status.owned) current.invalidated.value = true
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                // Do not silently continue an unconfirmed handoff as an ordinary client.
            }
            if (lease === current) {
                leave(id)
                show(ConversationLock(requiresHandoff = true, unavailable = true))
            }
            return
        }

        val protected = requiresHandoff(id)
        var status: HandoffStatus? = null
        while (currentCoroutineContext().isActive) {
            try {
                val destination = route(id)
                val observed = if (destination.host != null) api.handoffStatus(destination.host, destination.id)
                    else withContext(Dispatchers.IO) { runtime.conversationHandoff(id) }
                status = observed.copy(owned = false)
                show(ConversationLock(status, protected))
                if (!observed.active && (destination.host == null || protected)) return
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                val legacy = failure is WebHostStatusException && failure.statusCode == 404
                show(ConversationLock(status, protected, unavailable = !legacy))
                if (legacy || protected) return
            }
            delay(if (status?.active == true) 5_000 else 15_000)
        }
    }

    fun clearQuestion() {
        sideRequest?.cancel()
        side.value = null
    }

    fun ask(id: String, text: String, locale: String) {
        if (text.isBlank() || side.value?.pending == true) return
        val pending = SideQuestion(id, text.trim())
        side.value = pending
        sideRequest = scope.launch {
            try {
                val target = route(id)
                if (target.host != null) ensureWritable(id)
                val answer = if (target.host != null) api.sideAnswer(target.host, target.id, pending.question, locale)
                    else withContext(Dispatchers.IO) { runtime.sideAnswer(id, pending.question, locale) }
                if (side.value === pending) side.value = pending.copy(answer = answer)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                if (side.value === pending) side.value = pending.copy(failed = true)
            }
        }
    }

    suspend fun sourceId(id: String): String = route(id).id

    /** Stage a single revision privately before touching the user's chosen document. */
    suspend fun export(context: Context, owner: String, destination: Uri, locale: String) {
        val target = route(owner)
        withContext(Dispatchers.IO) {
            val file = File.createTempFile("transcript-", ".tmp", context.cacheDir)
            try {
                file.bufferedWriter(Charsets.UTF_8).use { writer ->
                    var offset = 0L
                    var revision: Long? = null
                    while (true) {
                        ensureActive()
                        if (target.host != null) ensureWritable(owner)
                        val page = if (target.host != null) api.transcriptPage(target.host, target.id, offset, revision, locale)
                            else runtime.transcriptPage(target.id, offset, revision, locale)
                        writer.write(page.text)
                        revision = page.revision
                        offset = page.next ?: break
                    }
                }
                ensureActive()
                requireNotNull(context.contentResolver.openOutputStream(destination, "wt")).use { output ->
                    file.inputStream().use { input -> input.copyTo(output) }
                }
            } finally {
                file.delete()
            }
        }
    }
}
