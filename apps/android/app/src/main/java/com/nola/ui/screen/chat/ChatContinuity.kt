// SPDX-License-Identifier: AGPL-3.0-only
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
/** A chooser never holds a token or the full Host profile (workspace, model names, etc.). */
internal class ComputerSource(
    val profileId: String, val hostId: String, val name: String, val address: String, val pin: String,
    val alias: String?,
) {
    fun matches(config: WebAgentProvider.Config): Boolean = config.expectedHostId == hostId &&
        config.hostBaseUrl == address && config.pinnedCertificateSha256 == pin
}
internal data class ComputerDirectory(
    val source: ComputerSource,
    val storeEpoch: String?,
    val displayName: String,
    val conversations: List<ComputerConversation>,
    val nextOffset: Int?,
)
internal data class ConversationLock(
    val status: HandoffStatus? = null, val requiresHandoff: Boolean = false, val unavailable: Boolean = false,
    val sourceHostId: String? = null, val computerName: String? = null,
) {
    val held: Boolean get() = status?.owned == true && !unavailable
    val blocked: Boolean get() = !held && (requiresHandoff || status?.active == true)
}

internal data class SideQuestion(
    val owner: String,
    val question: String,
    val answer: String? = null,
    val sourceConversation: String? = null,
    val sourceHost: String? = null,
    val failed: Boolean = false,
    val promoting: Boolean = false,
    val promoteFailed: Boolean = false,
) {
    val pending get() = answer == null && !failed
}

internal data class HeldHandoffSummary(
    val localConversationId: String,
    val remoteConversationId: String,
    val title: String,
    val computerName: String,
    val hostId: String,
)

/** App-scoped lease owner so background handoff stays alive across screens until explicitly returned. */
internal class ChatContinuity(
    private val scope: CoroutineScope,
    private val api: WebHostApiService,
    private val runtime: AndroidApplicationRuntime,
    private val roster: suspend () -> List<ComputerSource>,
    private val rememberName: suspend (ComputerSource, String) -> Unit,
    private val savedHost: suspend (String) -> WebAgentProvider.Config?,
    private val route: suspend (String) -> ConversationTarget,
    private val bookmarkHostId: suspend (String) -> String?,
    private val ownSessions: suspend (String) -> Set<String>,
    private val open: suspend (WebAgentProvider.Config, ComputerConversation, String?) -> String,
    private val savePromotion: suspend (WebAgentProvider.Config, String, String) -> String,
    private val relinquish: (String) -> Unit,
) {
    private val acquiring = Mutex()
    // Keep the confirmed source label with the capability. The global default
    // computer can be different and the directory need not stay in memory.
    private class HeldChat(
        val token: HandoffLease,
        val computerName: String,
        val title: String,
        val hostId: String,
    )
    @Volatile private var heldChat: HeldChat? = null
    private val lease: HandoffLease? get() = heldChat?.token
    val currentOwner = MutableStateFlow<String?>(null)
    val heldSummary = MutableStateFlow<HeldHandoffSummary?>(null)
    val heldLock = MutableStateFlow<ConversationLock?>(null)
    val side = MutableStateFlow<SideQuestion?>(null)
    private var sideRequest: Job? = null
    private var heartbeatJob: Job? = null
    val releaseFailed = MutableStateFlow(false)
    val releasing = MutableStateFlow(false)

    suspend fun computers(): List<ComputerSource> = withContext(Dispatchers.IO) { roster() }

    private suspend fun verifiedHost(
        source: ComputerSource, previous: WebAgentProvider.Config? = null,
    ): WebAgentProvider.Config = withContext(Dispatchers.IO) {
        // Locale and time zone may change while a lease is live. Only the
        // selected peer, its credentials and this client's identity bind it.
        savedHost(source.profileId)?.takeIf {
            source.matches(it) && (previous == null || (it.token == previous.token && it.clientId == previous.clientId))
        } ?: throw WebHostStatusException(409, "host_identity_mismatch")
    }

    suspend fun directory(
        source: ComputerSource,
        earlierThan: ComputerDirectory? = null,
        retry: Boolean = false,
    ): ComputerDirectory = withContext(Dispatchers.IO) {
        val host = verifiedHost(source)
        val offset = if (earlierThan == null) 0 else {
            if (source !== earlierThan.source) throw WebHostStatusException(409, "host_identity_mismatch")
            checkNotNull(earlierThan.nextOffset)
        }
        val page = com.nola.data.remote.api.AndroidHostReadGate.read(
            baseUrl = host.hostBaseUrl,
            retry = retry || earlierThan != null,
        ) {
            api.computerConversations(host, offset, expectedEpoch = earlierThan?.storeEpoch)
        }
        verifiedHost(source, host)
        if (earlierThan != null && earlierThan.storeEpoch != page.storeEpoch)
            throw WebHostStatusException(409, "source_store_epoch_mismatch")
        val reported = com.nola.data.local.datastore.computerLabel(page.hostName)
        val name = source.alias ?: reported ?: source.name
        if (earlierThan == null && source.alias == null && reported != null && reported != source.name) {
            try {
                rememberName(source, reported)
            } catch (_: java.io.IOException) {
                // This optional local label cache does not determine access.
            }
        }
        val rows = if (earlierThan == null) page.conversations else {
            // A chat can move between pages while the Host is active. Keep scroll
            // position and let the latest page update its observed lock state.
            (earlierThan.conversations + page.conversations).associateBy { it.id }.values.toList()
        }
        // A chat this phone started on the computer is already in its own list, where it is writable at once.
        val own = ownSessions(source.hostId)
        ComputerDirectory(source, page.storeEpoch, name, rows.filterNot { it.id in own }, page.nextOffset)
    }

    suspend fun acquire(directory: ComputerDirectory, row: ComputerConversation): String = acquiring.withLock {
        check(!row.locked)
        // Cleanly release any prior background handoff before taking over another conversation.
        if (lease != null) {
            leave()
        }
        if (releasing.value) {
            releasing.first { !it }
        }
        val host = verifiedHost(directory.source)
        // Include deep sleep when checking whether a retained foreground key is still usable.
        val token = HandoffLease(host, row.id, android.os.SystemClock::elapsedRealtimeNanos, directory.storeEpoch)
        try {
            val acquired = api.changeHandoff(token, "acquire")
            verifiedHost(directory.source, host)
            val id = open(host, row, directory.storeEpoch)
            currentCoroutineContext().ensureActive()
            check(token.valid())
            heldChat = HeldChat(token, directory.displayName, row.title, directory.source.hostId)
            currentOwner.value = id
            heldSummary.value = HeldHandoffSummary(
                localConversationId = id,
                remoteConversationId = row.id,
                title = row.title,
                computerName = directory.displayName,
                hostId = directory.source.hostId,
            )
            heldLock.value = ConversationLock(
                status = acquired,
                requiresHandoff = true,
                sourceHostId = directory.source.hostId,
                computerName = directory.displayName,
            )
            releaseFailed.value = false
            startHeartbeat(id, directory.source, token, directory.displayName, acquired)
            id
        } catch (failure: Throwable) {
            // The server can have acquired the lease even if its reply was lost.
            if (token.valid() || failure !is WebHostStatusException) discard(token, unconfirmed = true)
            throw failure
        }
    }

    private fun startHeartbeat(
        id: String,
        source: ComputerSource,
        token: HandoffLease,
        computerName: String,
        initialStatus: HandoffStatus,
    ) {
        heartbeatJob?.cancel()
        heartbeatJob = scope.launch {
            try {
                var status = initialStatus
                while (lease === token && status.owned && token.valid()) {
                    heldLock.value = ConversationLock(
                        status = status,
                        requiresHandoff = true,
                        sourceHostId = source.hostId,
                        computerName = computerName,
                    )
                    // A phone may return from the background just before the deadline.
                    val delayMs = (token.remainingMs() - 5_000L).coerceIn(0L, 20_000L)
                    val lost = withTimeoutOrNull(delayMs) { token.invalidated.first { it } } == true
                    if (lost || !token.valid() || lease !== token) break
                    verifiedHost(source, token.host)
                    status = api.changeHandoff(token, "renew")
                }
                if (!status.owned) token.invalidated.value = true
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                // Do not silently continue an unconfirmed handoff as an ordinary client.
            }
            if (lease === token) {
                leave(id)
            }
        }
    }

    private val releaseScope = CoroutineScope(kotlinx.coroutines.SupervisorJob() + Dispatchers.IO)
    private val inFlightReleases = java.util.concurrent.atomic.AtomicInteger(0)

    private fun discard(token: HandoffLease, unconfirmed: Boolean = false) {
        // Detach synchronously so that a late heartbeat cannot reactivate this key.
        val shouldRelease = token.valid() || unconfirmed && token.unconfirmed()
        api.forgetHandoff(token)
        if (!shouldRelease) return
        inFlightReleases.incrementAndGet()
        releasing.value = true
        releaseScope.launch {
            try {
                withTimeout(5_000) { api.changeHandoff(token, "release") }
            } catch (_: Exception) {
                // Without a heartbeat the Host releases it within one TTL.
                releaseFailed.value = true
            } finally {
                if (inFlightReleases.decrementAndGet() <= 0) {
                    releasing.value = false
                }
            }
        }
    }

    fun leave(id: String? = currentOwner.value) {
        if (id != null && side.value?.owner == id) clearQuestion()
        if (id == null || id != currentOwner.value) return
        val token = lease
        heartbeatJob?.cancel()
        heartbeatJob = null
        currentOwner.value = null
        heldSummary.value = null
        heldLock.value = null
        heldChat = null
        relinquish(id)
        if (token != null) discard(token)
    }

    fun owns(id: String) = currentOwner.value == id && lease?.valid() == true
    fun ownsRun(id: String, host: WebAgentProvider.Config, remoteId: String): Boolean {
        val current = lease ?: return false
        return currentOwner.value == id && current.valid() && current.conversation == remoteId &&
            current.host.expectedHostId == host.expectedHostId && current.host.clientId == host.clientId &&
            current.host.hostBaseUrl == host.hostBaseUrl && current.host.pinnedCertificateSha256 == host.pinnedCertificateSha256 &&
            current.host.token == host.token
    }
    fun ownerHostId(id: String?): String? = if (id != null && owns(id)) lease?.host?.expectedHostId else null

    suspend fun ensureWritable(id: String) {
        if (bookmarkHostId(id) != null && !owns(id)) throw WebHostStatusException(409, "handoff_expired")
    }

    suspend fun observe(id: String, show: (ConversationLock) -> Unit) {
        val held = heldChat?.takeIf { currentOwner.value == id }
        if (held != null) {
            val hostId = held.hostId
            heldLock.collect { lock ->
                if (currentOwner.value == id && lock != null) {
                    show(lock)
                } else if (currentOwner.value != id) {
                    show(ConversationLock(requiresHandoff = true, unavailable = true, sourceHostId = hostId))
                }
            }
            return
        }

        val source = bookmarkHostId(id)
        val protected = source != null
        var status: HandoffStatus? = null
        while (currentCoroutineContext().isActive) {
            try {
                val destination = route(id)
                val observed = if (destination.host != null) api.handoffStatus(destination.host, destination.id)
                    else withContext(Dispatchers.IO) { runtime.conversationHandoff(id) }
                status = observed.copy(owned = false)
                show(ConversationLock(status, protected, sourceHostId = source))
                if (!observed.active && (destination.host == null || protected)) return
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                val legacy = failure is WebHostStatusException && failure.statusCode == 404
                show(ConversationLock(status, protected, unavailable = !legacy, sourceHostId = source))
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
                if (side.value === pending) side.value = pending.copy(
                    answer = answer, sourceConversation = target.id, sourceHost = target.host?.expectedHostId,
                )
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                if (side.value === pending) side.value = pending.copy(failed = true)
            }
        }
    }

    fun promote(id: String, question: String, answer: String, locale: String, onPromoted: (String) -> Unit) {
        val current = side.value ?: return
        if (current.owner != id || current.question != question || current.answer != answer ||
            current.pending || current.promoting || question.isBlank() || answer.isBlank()) return
        val promotingState = current.copy(promoting = true, promoteFailed = false)
        side.value = promotingState
        sideRequest = scope.launch {
            try {
                val target = route(id)
                check(target.id == current.sourceConversation && target.host?.expectedHostId == current.sourceHost)
                val promotedId = if (target.host != null) {
                    ensureWritable(id)
                    val (remoteId, title) = api.promoteSideQuestion(target.host, target.id, question, answer, locale)
                    // The Host created a new chat. Its ID is not a local conversation ID.
                    savePromotion(target.host, remoteId, title ?: question)
                } else withContext(Dispatchers.IO) { runtime.promoteSideQuestion(id, question, answer, locale) }
                if (side.value === promotingState) {
                    side.value = null
                    onPromoted(promotedId)
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                if (side.value === promotingState) side.value = promotingState.copy(promoting = false, promoteFailed = true)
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
