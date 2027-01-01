package com.nola.ui.screen.chat

import com.nola.data.repository.AgentTraceRepository
import com.nola.data.remote.api.RemoteRunKey
import com.nola.data.remote.api.RemoteSubmissionIdentity
import com.nola.data.remote.api.RemoteSubmissionIntent
import com.nola.data.remote.api.RemoteSubmissionReceipt
import com.nola.data.local.AndroidJournalTurn
import com.nola.domain.model.ProcessingState
import com.nola.domain.projection.ConversationProjectionV1
import com.nola.llm.provider.WebAgentProvider
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asContextElement
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.collect
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonObject

/** Exists only for a submission made by this process. A receipt alone cannot restore a grant. */
internal class LiveSourceOffer(val identity: RemoteSubmissionIdentity, val tools: Map<String, Set<String>>) {
    val answered = mutableSetOf<String>()
}

/** Run effects and projection belong to this owner, never to the selected tab. */
internal class ChatRunSession(
    var ownerKey: String,
    initial: ChatUiState,
    traceRepository: AgentTraceRepository,
    parentJob: Job?,
) {
    val lifetime = SupervisorJob(parentJob)
    val state = MutableStateFlow(initial)
    private val initialState = initial
    // A failed/abandoned preparation must not roll back separate queue mutations.
    val preparationBase get() = initialState.copy(queuedMessages = state.value.queuedMessages)
    var dispatchStarted = false
    var hasCommittedTerminalSeal = false
    var successorCancellationRequested = false
    var stopRequest: Job? = null
    var steerRequest: Job? = null
    var completedForQueue = false
    // Intent from this screen only. Core still owns the order, contents and admission.
    var queueWindow: Long? = null
    val queuedHere = linkedSetOf<String>()
    val queueMutations = kotlinx.coroutines.sync.Mutex()
    fun markTerminalCommitted() {
        sourceOffer = null
        hasCommittedTerminalSeal = true
        state.update { it.copy(executionTeardownPending = runtime.hasOutstandingGeneration()) }
    }
    var submittedDraft: ConversationComposerDrafts.SubmissionTicket? = null
    var submittedDraftRunId: String? = null
    var draftRetired = false
    var queuedMessageId: String? = null
    val runtime = ChatTurnRuntime()
    val permission = ChatPermissionSession()
    val taskObservation = RemoteTaskObservation()
    val observer = RemoteConversationObserver()
    val trace = AgentTraceCoordinator(traceRepository)
    val v2DeltaCoalescer = V2StreamDeltaCoalescer()
    var configuration: WebAgentProvider.Config? = null
        set(value) {
            // A direct history read may publish only for the exact configuration
            // that started it. Retire it before the next observer checks for work.
            if (field !== value) {
                directHistoryJob?.cancel()
                directHistoryJob = null
            }
            field = value
        }
    var initialKey: RemoteRunKey? = null
    var visibleHeads: List<JsonObject> = emptyList()
    var submission: RemoteSubmissionIntent? = null
    // Only a live, admitted submission can answer source reads advertised by this phone.
    var sourceOffer: LiveSourceOffer? = null
    var admitted = false
    var v2TurnCompleted = false
    var permissionSourceUnconfirmed = false
    var permissionOwnerProjectionRunId: String? = null
    var permissionObservedIdentity: com.nola.data.remote.api.RemoteSubmissionIdentity? = null
    var permissionObservedRecovery: com.nola.data.remote.api.RemoteRunRecovery? = null
    val permissionHydration = com.nola.data.local.PermissionOwnerHydration()
    var receipt: RemoteSubmissionReceipt? = null
    var journalTurn: AndroidJournalTurn? = null
    var journalTransport: (suspend (JsonObject) -> JsonObject)? = null
    var journalProjection: ConversationProjectionV1? = null
    @Volatile var retired = false
    var presentationJob: kotlinx.coroutines.Job? = null
    var directPrepared: RemoteSubmissionIntent? = null
    var directHostHistory = false
    var directHistoryJob: Job? = null
    var directHistoryMissing = false
    var loadingPresentation = false
    /** The last state that reached the screen. */
    var published: ChatUiState? = null
    fun retainsLoadedPresentation(): Boolean {
        val snapshot = state.value
        if (loadingPresentation || runtime.hasOutstandingGeneration() || directHistoryJob?.isActive == true ||
            stopRequest?.isActive == true || snapshot.permissionSaving) return true
        // The first frame restored from disk may still show an old in-progress
        // message. Rehydrate it unless an observer will deliver its next state.
        if (observer.isObserving) return snapshot.processingState.blocksInput
        return snapshot.processingState == ProcessingState.AwaitingRecovery && snapshot.executionHostBinding == null
    }
    fun dispose() {
        sourceOffer = null
        retired = true
        steerRequest?.cancel()
        directHistoryJob?.cancel()
        val hasGeneration = runtime.hasOutstandingGeneration()
        runtime.cancelGeneration()
        if (!hasGeneration) ChatDeviceExecutionLease.release(this)
        observer.reset()
        taskObservation.reset()
        permission.clear()
        v2DeltaCoalescer.reset()
        presentationJob?.cancel()
        lifetime.cancel()
    }
}

/** The physical local model outlives any particular screen/ViewModel. */
private object ChatDeviceExecutionLease {
    private var owner: ChatRunSession? = null
    @Synchronized fun available(): Boolean = owner == null
    @Synchronized fun acquire(session: ChatRunSession): Boolean {
        if (owner != null && owner !== session) return false
        owner = session
        return true
    }
    @Synchronized fun release(session: ChatRunSession) { if (owner === session) owner = null }
}

/** Main-dispatcher registry; a coroutine carries its original session across suspension. */
internal class ChatRunRegistry(
    private val scope: CoroutineScope,
    private val traceRepository: AgentTraceRepository,
    private val generationCompleted: (ChatRunSession) -> Unit = {},
    private val sealedRunObserved: (ChatRunSession) -> Unit = {},
    /** What the screen shows for this owner, if it shows it. */
    private val shown: (String) -> ChatUiState?,
    private val publish: (ChatRunSession, ChatUiState) -> Unit,
) {
    companion object {
        private const val MAX_SESSIONS = 16
    }

    private val sessions = LinkedHashMap<String, ChatRunSession>()
    private var activeKey: String? = null
    private val execution = ThreadLocal<ChatRunSession?>()
    val current: ChatRunSession? get() = execution.get()
    fun find(key: String): ChatRunSession? = sessions[key]?.takeUnless { it.retired }?.also { catchUp(key, it) }
    /** A session that still changes the chat. */
    fun live(key: String): ChatRunSession? = sessions[key]?.takeUnless { it.retired || !it.retainsLoadedPresentation() }
    fun updateAllActiveStates(transform: (ChatUiState) -> ChatUiState) {
        sessions.values.filter { !it.retired && it.retainsLoadedPresentation() }.forEach { it.state.update(transform) }
    }
    /** Once a run is done, the chat goes on without it. Its next change starts from what is on the screen now. */
    private fun catchUp(key: String, session: ChatRunSession) {
        if (session.retainsLoadedPresentation() || session.state.value !== session.published) return
        val now = shown(key)?.takeIf { it !== session.published } ?: return
        session.published = now
        session.state.value = now
        session.published = session.state.value
    }
    fun sessionsForHost(address: String, pin: String): List<ChatRunSession> = sessions.values.filter {
        !it.retired && it.configuration?.hostBaseUrl == address && it.configuration?.pinnedCertificateSha256 == pin
    }
    fun permissionOwner(requestId: String): ChatRunSession? = sessions.values.filter {
        !it.retired && (it.state.value.agentPermissionRequest?.requestId == requestId ||
            it.permission.hasDeviceToolRequest(requestId) || it.permission.findHostRequest(requestId) != null)
    }.singleOrNull()
    fun session(key: String, initial: ChatUiState): ChatRunSession {
        activeKey = key
        val existing = find(key)
        if (existing != null) {
            sessions.remove(key)
            sessions[key] = existing
            return existing
        }
        return create(key, initial)
    }
    fun localAvailable(key: String): Boolean = ChatDeviceExecutionLease.available()
    fun beginExecution(key: String, initial: ChatUiState): ChatRunSession {
        find(key)?.let {
            check(!it.runtime.hasOutstandingGeneration()) { "This owner already has an active execution" }
            it.dispose()
        }
        return create(key, initial)
    }
    private fun create(key: String, initial: ChatUiState): ChatRunSession {
        activeKey = key
        val session = ChatRunSession(key, initial, traceRepository, scope.coroutineContext[Job])
        sessions[key] = session
        session.presentationJob = scope.launch {
            session.state.collect {
                if (session.retired || it === session.published) return@collect
                session.published = it
                publish(session, it)
            }
        }
        evictIdleSessions(protectedKey = key)
        return session
    }
    internal fun isIdleForEviction(key: String, session: ChatRunSession, protectedKey: String?): Boolean {
        if (key == protectedKey || key == activeKey || session === execution.get()) return false
        if (session.retired) return true
        val snapshot = session.state.value
        return !snapshot.processingState.blocksInput &&
            !session.runtime.hasOutstandingGeneration() &&
            session.directHistoryJob?.isActive != true &&
            session.stopRequest?.isActive != true &&
            !snapshot.permissionSaving &&
            snapshot.agentPermissionRequest == null &&
            !session.loadingPresentation &&
            !session.observer.isObserving
    }
    private fun evictIdleSessions(protectedKey: String? = activeKey) {
        if (sessions.size <= MAX_SESSIONS) return
        val toEvict = mutableListOf<Pair<String, ChatRunSession>>()
        var remaining = sessions.size
        for ((key, session) in sessions) {
            if (remaining <= MAX_SESSIONS) break
            if (isIdleForEviction(key, session, protectedKey)) {
                toEvict.add(key to session)
                remaining--
            }
        }
        for ((key, session) in toEvict) {
            sessions.remove(key, session)
            session.dispose()
        }
    }
    fun bind(session: ChatRunSession, conversationId: String) {
        check(!session.retired)
        val key = "conversation:$conversationId"
        val existing = find(key)
        check(existing == null || existing === session) { "Conversation already has an execution owner" }
        if (activeKey == session.ownerKey) activeKey = key
        sessions.remove(session.ownerKey, session)
        session.ownerKey = key
        sessions[key] = session
        session.runtime.bindOwner(conversationId)
        evictIdleSessions(protectedKey = key)
    }
    fun acquireLocal(session: ChatRunSession): Boolean {
        return ChatDeviceExecutionLease.acquire(session)
    }
    fun releaseLocal(session: ChatRunSession) { ChatDeviceExecutionLease.release(session) }
    fun start(session: ChatRunSession, block: suspend CoroutineScope.() -> Unit): Job {
        val job = session.runtime.startGeneration(scope(session), block)
        job.invokeOnCompletion { failure ->
            releaseLocal(session)
            session.state.update { it.copy(executionTeardownPending = false) }
            // A UI action may commit after the last queue promotion but before
            // this job releases its execution lease. Wake only after teardown.
            if (failure == null && session.hasCommittedTerminalSeal && !session.retired && !session.successorCancellationRequested) {
                generationCompleted(session)
            }
            if (session.hasCommittedTerminalSeal && !session.retired) sealedRunObserved(session)
        }
        return job
    }
    fun scope(session: ChatRunSession): CoroutineScope = CoroutineScope(scope.coroutineContext + session.lifetime + execution.asContextElement(session))
    fun <T> enter(session: ChatRunSession, block: () -> T): T {
        val previous = execution.get()
        execution.set(session)
        return try { block() } finally { execution.set(previous) }
    }
    fun remove(key: String) {
        sessions.remove(key)?.dispose()
    }
    fun clear() { sessions.values.toSet().forEach(ChatRunSession::dispose); sessions.clear() }
}
