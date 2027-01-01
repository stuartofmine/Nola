package com.nola.ui.screen.chat

import androidx.compose.runtime.MutableState
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.saveable.mapSaver
import java.util.UUID
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.Job
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay

/** Each async importer closes over its own draft, never the selected screen. */
private class PersistedDraftState<T>(initial: T, private val changed: () -> Unit) : MutableState<T> {
    private val state = mutableStateOf(initial)
    var edited = false
        private set
    fun restoreIfUnedited(value: T) { if (!edited) state.value = value }
    /** Changes what is shown, not what is saved. */
    fun show(value: T) { state.value = value }
    override var value: T
        get() = state.value
        set(value) { edited = true; state.value = value; changed() }
    override fun component1(): T = value
    override fun component2(): (T) -> Unit = { value = it }
}

internal class ConversationComposerDraft(
    saved: ConversationDraftRepository.Snapshot = ConversationDraftRepository.Snapshot(),
    changed: () -> Unit = {},
) {
    enum class PersistenceStatus { Loading, Ready, Conflict, Error }
    private var touched = false
    private val edited = { touched = true; changed() }
    private val content = PersistedDraftState(saved.text to saved.mentions, edited)
    val mentions get() = content.value.second
    fun setContent(value: String, mentions: List<InlineExpertMention>) {
        if (content.value != (value to mentions)) content.value = value to mentions
    }
    val text: MutableState<String> = object : MutableState<String> {
        override var value: String
            get() = content.value.first
            set(value) { content.value = value to emptyList() }
        override fun component1() = value
        override fun component2(): (String) -> Unit = { value = it }
    }
    fun insertSuggestion(prompt: String) {
        val draft = text.value
        if (draft == prompt || draft.endsWith("\n$prompt")) return
        val separator = if (draft.isEmpty() || draft.endsWith('\n')) "" else "\n"
        val next = draft + separator + prompt
        caret = next.length
        setContent(next, mentions)
    }
    val hasComposerContent get() = text.value.isNotEmpty() || attachments.value.isNotEmpty()

    // Side questions stay in the current editor. Neither the native draft nor
    // its control-state mirror gets the command, including during a debounce.
    val sideQuestion get() = ComposerCommand.parse(text.value)?.first == ComposerCommand.btw
    val previewText get() = if (sideQuestion) "" else text.value
    fun persistedSnapshot(owner: String): ConversationDraftRepository.Snapshot {
        val privateQuestion = sideQuestion
        return ConversationDraftRepository.Snapshot(
            if (privateQuestion) "" else text.value, attachments.value,
            mentions = if (privateQuestion) emptyList() else mentions,
            configuration = configuration.value.takeIf { owner.startsWith("draft:") },
        )
    }

    fun restoreRetryTextIfEmpty(previousText: String?) {
        if (hasComposerContent || previousText.isNullOrEmpty()) return
        caret = previousText.length
        setContent(previousText, emptyList())
    }

    val textEdited get() = content.edited
    fun restoreText(text: String, mentions: List<InlineExpertMention>) = content.restoreIfUnedited(text to mentions)
    var caret: Int? = null
    private val files = PersistedDraftState(saved.attachments, edited)
    val attachments: MutableState<List<AndroidChatAttachment>> get() = files
    private var sent: ConversationDraftRepository.Snapshot? = null
    /** The editor is free for the next message at once. The saved draft stays until the sent one is accepted. */
    fun handOver() {
        if (sent != null) return
        sent = ConversationDraftRepository.Snapshot(text.value, attachments.value, mentions = mentions)
        touched = false
        content.show("" to emptyList()); files.show(emptyList())
    }
    /** The message was accepted while the next one was already being written. */
    fun forgetSent() { sent = null }
    /** The message was not accepted: put it back, before anything written since.
     * While its outcome is unknown it stays out of the next message, or it could be sent twice. */
    fun takeBack(outcomeUnknown: Boolean = false) {
        val back = sent ?: return
        if (outcomeUnknown && touched) return
        sent = null
        if (!touched) { content.show(back.text to back.mentions); files.show(back.attachments); return }
        val separator = if (back.text.isEmpty() || text.value.isEmpty()) "" else "\n"
        val shift = back.text.length + separator.length
        setContent(back.text + separator + text.value, back.mentions + mentions.map { it.copy(start = it.start + shift) })
        if (back.attachments.isNotEmpty()) attachments.value = back.attachments + attachments.value
    }
    /** The message was accepted. The editor stays the same one, with its focus and the keyboard. */
    fun startNext() {
        sent = null; touched = false; caret = null; notice.value = null; persistenceError.value = null
        content.show("" to emptyList()); files.show(emptyList()); setup.show(null)
    }
    private val setup = PersistedDraftState(saved.configuration, changed)
    val configuration: MutableState<ConversationDraftRepository.Configuration?> get() = setup
    val notice = mutableStateOf<String?>(null)
    val persistenceError = mutableStateOf<String?>(null)
    val importing = mutableStateOf(false)
    val loading = mutableStateOf(false)
    val persistenceStatus = mutableStateOf(PersistenceStatus.Ready)
}

internal class ConversationComposerDrafts(
    private val repository: ConversationDraftRepository? = null,
    private val saveDebounceMs: Long = 300L,
    private val missingAttachmentsNotice: () -> String = { "Some attachments could not be restored. Please attach them again." },
) {
    data class ReadOwner(val key: String, val selectionGeneration: Long)
    data class SubmissionCapture internal constructor(val owner: String, internal val draft: ConversationComposerDraft?,
        internal val content: ConversationDraftRepository.Snapshot,
        internal val editRevision: Long, internal val save: Deferred<ConversationDraftRepository.SubmissionRevision>?,
        internal val loadedRevision: ConversationDraftRepository.SubmissionRevision?)
    data class SubmissionTicket internal constructor(internal val capture: SubmissionCapture,
        internal val frozen: ConversationDraftRepository.SubmissionRevision)
    // Use Dispatchers.Main (not .immediate) so draft loads triggered while entering a conversation
    // never synchronously mutate Compose snapshot state inside an active composition frame.
    private val callbacks = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    // Accepted keystroke saves finish even when the screen's ViewModel closes.
    private val saves = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val drafts = mutableStateMapOf<String, ConversationComposerDraft>()
    private val conversationOwners = mutableMapOf<String, String>()
    private val retired = mutableSetOf<String>()
    private val loads = mutableMapOf<String, Job>()
    private val pendingSaves = mutableSetOf<Job>()
    private val debounceJobs = mutableMapOf<String, Job>()
    private val dirtySnapshots = mutableMapOf<String, Pair<ConversationComposerDraft, ConversationDraftRepository.Snapshot>>()
    private var ownerRotation: Job? = null
    private val editRevisions = mutableMapOf<String, Long>()
    private val lastSaves = mutableMapOf<String, Deferred<ConversationDraftRepository.SubmissionRevision>>()
    private val loadedRevisions = mutableMapOf<String, ConversationDraftRepository.SubmissionRevision>()
    private val pending = mutableStateOf(UUID.randomUUID().toString())
    private var initialized = repository == null
    val initializing = mutableStateOf(repository != null)
    val initializationError = mutableStateOf<String?>(null)
    suspend fun initialize() {
        if (initialized) return
        try {
            conversationOwners.putAll(repository?.conversationOwners().orEmpty())
            pending.value = repository?.pendingOwner() ?: pending.value
            initialized = true
            forConversation(null)
            loads[key(null)]?.join()
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            initializationError.value = error.localizedMessage
        } finally { initializing.value = false }
    }
    fun close() {
        flushPendingDebounces()
        for ((owner, job) in loads) {
            val draft = drafts[owner]
            val edited = draft?.textEdited == true ||
                (draft?.attachments as? PersistedDraftState<*>)?.edited == true ||
                (draft?.configuration as? PersistedDraftState<*>)?.edited == true
            if (!edited) job.cancel()
        }
        val pendingLoads = loads.values.toList()
        val activeSaves = pendingSaves.toList()
        val rotation = ownerRotation
        saves.launch {
            try {
                rotation?.join()
                pendingLoads.forEach { it.join() }
                activeSaves.forEach { it.join() }
            } finally {
                callbacks.cancel()
                saves.cancel()
            }
        }
    }
    suspend fun awaitReady(id: String?): ConversationComposerDraft {
        val draft = forConversation(id)
        loads[key(id)]?.join()
        return draft
    }
    fun flushPendingDebounces() {
        val owners = dirtySnapshots.keys.toList()
        owners.forEach { flushOwnerNow(it) }
    }

    private fun flushOwnerNow(owner: String) {
        debounceJobs.remove(owner)?.cancel()
        val pendingEntry = dirtySnapshots.remove(owner) ?: return
        val (draft, snapshot) = pendingEntry
        if (repository == null || owner in retired || drafts[owner] !== draft) return
        commitSaveNow(owner, draft, snapshot)
    }

    private fun commitSaveNow(
        owner: String,
        draft: ConversationComposerDraft,
        snapshot: ConversationDraftRepository.Snapshot,
    ): Deferred<ConversationDraftRepository.SubmissionRevision> {
        val repo = checkNotNull(repository)
        val save = saves.async {
            try {
                val revision = repo.conditionalSave(owner, snapshot)
                if (owner !in retired && drafts[owner] === draft) {
                    draft.persistenceStatus.value = ConversationComposerDraft.PersistenceStatus.Ready
                    draft.persistenceError.value = null
                }
                revision
            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                if (owner !in retired && drafts[owner] === draft) {
                    draft.persistenceError.value = error.localizedMessage
                    draft.persistenceStatus.value = if (error is ConversationDraftRepository.Conflict)
                        ConversationComposerDraft.PersistenceStatus.Conflict else ConversationComposerDraft.PersistenceStatus.Error
                }
                throw error
            }
        }
        lastSaves[owner] = save
        pendingSaves.add(save)
        save.invokeOnCompletion { pendingSaves.remove(save) }
        return save
    }

    suspend fun flush() {
        flushPendingDebounces()
        ownerRotation?.join()
        loads.values.toList().forEach { it.join() }
        pendingSaves.toList().forEach { it.join() }
    }
    private var pickerOwner: String? = null
    private fun key(id: String?): String = id?.let { conversationOwners[it] ?: "conversation:$it" } ?: "draft:${pending.value}"
    /** Another conversation takes over the message being written. It is saved there before it leaves here. */
    suspend fun handOver(from: String?, to: String) {
        val source = awaitReady(from)
        if (key(from) == key(to) || source.importing.value || source.sideQuestion || !source.hasComposerContent) return
        val target = awaitReady(to)
        if (target.hasComposerContent) return
        target.caret = source.caret
        target.setContent(source.text.value, source.mentions)
        target.attachments.value = source.attachments.value
        flush()
        if (target.persistenceError.value != null) return
        source.setContent("", emptyList())
        source.attachments.value = emptyList()
    }
    suspend fun bindConversation(id: String, expectedOwner: String) {
        require(expectedOwner.startsWith("draft:") && drafts.containsKey(expectedOwner) && expectedOwner !in retired)
        loads[expectedOwner]?.join()
        check(drafts.getValue(expectedOwner).persistenceError.value == null) { "Draft persistence failed; your local input is retained" }
        flush()
        repository?.bindConversation(id, expectedOwner)
        conversationOwners[id] = expectedOwner
    }
    // Execution identity is canonical. Disk ownership may retain the original
    // pending draft to preserve edits/imports across metadata preparation.
    fun ownerKey(id: String?): String = id?.let { "conversation:$it" } ?: key(null)
    /** The page of a new chat and of the chat it becomes are the same page. */
    fun pageKey(id: String?): String = key(id)
    private fun storageOwner(owner: String): String = if (owner.startsWith("conversation:"))
        conversationOwners[owner.removePrefix("conversation:")] ?: owner else owner
    fun editRevision(id: String?): Long = editRevisions[storageOwner(ownerKey(id))] ?: 0
    fun captureRead(id: String?, generation: Long) = ReadOwner(key(id), generation)
    fun ownsRead(read: ReadOwner, id: String?, generation: Long): Boolean =
        read.key == key(id) && read.selectionGeneration == generation
    fun shouldRestorePending(): Boolean = forConversation(null).let {
        it.text.value.isNotEmpty() || it.attachments.value.isNotEmpty() || it.configuration.value?.userConfigured == true
    }
    fun captureSubmission(owner: String): SubmissionCapture = storageOwner(owner).let { storage ->
        flushOwnerNow(storage)
        val draft = drafts[storage]
        val content = ConversationDraftRepository.Snapshot(draft?.text?.value.orEmpty(), draft?.attachments?.value.orEmpty(), mentions = draft?.mentions.orEmpty())
        SubmissionCapture(storage, draft, content, editRevisions[storage] ?: 0, lastSaves[storage], loadedRevisions[storage])
    }
    suspend fun prepareSubmission(capture: SubmissionCapture): SubmissionTicket {
        check(initialized && capture.draft != null && !capture.draft.loading.value) { "Draft is still loading" }
        check(capture.draft.persistenceError.value == null) { "Draft persistence failed; your local input is retained" }
        val frozen = capture.save?.await() ?: capture.loadedRevision
            ?: if (repository == null) ConversationDraftRepository.SubmissionRevision(capture.owner, null)
                else error("Draft has no captured durable version")
        repository?.validateForSubmission(frozen)
        return SubmissionTicket(capture, frozen)
    }
    suspend fun submitted(ticket: SubmissionTicket): Boolean {
        val capture = ticket.capture
        val owner = capture.owner
        if (drafts[owner] !== capture.draft || (editRevisions[owner] ?: 0) != capture.editRevision) { capture.draft?.forgetSent(); return false }
        val retiredDisk = repository?.retireForSubmission(ticket.frozen)
        // An ACK for an earlier edit version cannot clear equal-text re-edits,
        // newly attached files, or a successor draft created during IO.
        if (repository != null && retiredDisk == null || drafts[owner] !== capture.draft || (editRevisions[owner] ?: 0) != capture.editRevision) {
            capture.draft?.forgetSent(); return false
        }
        if (retiredDisk != null && (owner != key(null) || conversationOwners.containsValue(owner))) {
            capture.draft?.startNext()
            lastSaves.remove(owner); loadedRevisions[owner] = retiredDisk
            // The new chat keeps this editor. The next new chat gets its own.
            if (owner == key(null)) pending.value = checkNotNull(repository).pendingOwner()
            return true
        }
        if (owner.startsWith("draft:") && repository == null) retired += owner
        drafts.remove(owner)
        lastSaves.remove(owner); loadedRevisions.remove(owner)
        if (pickerOwner == owner) pickerOwner = null
        // A durable pending owner stays writable across an ACK racing new input.
        // Submission identity is independent; only explicit deletion tombstones it.
        if (owner == key(null)) pending.value = repository?.pendingOwner() ?: UUID.randomUUID().toString()
        return true
    }
    fun restoreBlockedSubmission(ticket: SubmissionTicket, conversationId: String): Boolean {
        val capture=ticket.capture
        if(storageOwner(ownerKey(conversationId))!=capture.owner || (editRevisions[capture.owner]?:0)!=capture.editRevision)return false
        val original=capture.content
        val current=forConversation(conversationId)
        if(current.text.value.isNotEmpty()||current.attachments.value.isNotEmpty())return false
        current.setContent(original.text, original.mentions);current.attachments.value=original.attachments
        return true
    }
    fun forConversation(id: String?): ConversationComposerDraft {
        val owner = key(id)
        drafts[owner]?.let { return it }
        lateinit var draft: ConversationComposerDraft
        draft = ConversationComposerDraft() {
            editRevisions[owner] = (editRevisions[owner] ?: 0) + 1
            if (repository != null && owner !in retired && drafts[owner] === draft) {
                // A read must finish before edits can acquire the observed
                // CAS revision. Never save an empty loading placeholder.
                if (draft.loading.value) return@ConversationComposerDraft
                val snapshot = draft.persistedSnapshot(owner)
                if (saveDebounceMs <= 0L) {
                    debounceJobs.remove(owner)?.cancel()
                    dirtySnapshots.remove(owner)
                    commitSaveNow(owner, draft, snapshot)
                } else {
                    dirtySnapshots[owner] = draft to snapshot
                    debounceJobs.remove(owner)?.cancel()
                    debounceJobs[owner] = saves.launch {
                        delay(saveDebounceMs)
                        flushOwnerNow(owner)
                    }
                }
            }
        }
        draft.loading.value = repository != null
        if (repository != null) draft.persistenceStatus.value = ConversationComposerDraft.PersistenceStatus.Loading
        // An immediately resumed load must already see this owner and draft.
        drafts[owner] = draft
        if (repository != null) loads[owner] = callbacks.launch { loadDraft(owner, draft) }
        return draft
    }

    private suspend fun loadDraft(owner: String, draft: ConversationComposerDraft) {
        if (repository == null) return
        try {
            val saved = repository.load(owner)
            var observedRevision = repository.submissionRevision(owner)
            if (owner in retired || drafts[owner] !== draft) return
            // Inputs entered while IO was pending win over the restored text.
            // They remain local until this read establishes the CAS revision.
            val attachments = draft.attachments as PersistedDraftState<List<AndroidChatAttachment>>
            val configuration = draft.configuration as PersistedDraftState<ConversationDraftRepository.Configuration?>
            draft.restoreText(saved?.text.orEmpty(), saved?.mentions.orEmpty())
            attachments.restoreIfUnedited(saved?.attachments.orEmpty())
            configuration.restoreIfUnedited(saved?.configuration)
            if (draft.textEdited || attachments.edited || configuration.edited) observedRevision = repository.conditionalSave(owner,
                draft.persistedSnapshot(owner))
            loadedRevisions[owner] = observedRevision
            if ((saved?.missingAttachments ?: 0) > 0) draft.notice.value = missingAttachmentsNotice()
            draft.persistenceError.value = saved?.mirrorError
            draft.persistenceStatus.value = if (saved?.mirrorError == null) ConversationComposerDraft.PersistenceStatus.Ready
                else ConversationComposerDraft.PersistenceStatus.Error
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            draft.persistenceError.value = error.localizedMessage
            draft.persistenceStatus.value = if (error is ConversationDraftRepository.Conflict)
                ConversationComposerDraft.PersistenceStatus.Conflict else ConversationComposerDraft.PersistenceStatus.Error
        } finally {
            draft.loading.value = false
        }
    }

    fun beginNewDraft(ready: () -> Unit = {}) {
        if (repository == null) { pending.value = UUID.randomUUID().toString(); ready(); return }
        initializing.value = true
        ownerRotation = callbacks.launch {
            try { pending.value = repository.newPendingOwner(); ready() }
            catch (cancelled: kotlinx.coroutines.CancellationException) { throw cancelled }
            catch (error: Exception) { initializationError.value = error.localizedMessage }
            finally { initializing.value = false }
        }
    }

    fun pendingConfiguration(): ConversationDraftRepository.Configuration? = forConversation(null).configuration.value

    fun savePendingConfiguration(owner: String, configuration: ConversationDraftRepository.Configuration) {
        if (initializing.value || owner != key(null) || owner in retired) return
        val saved = forConversation(null).configuration
        // Choosing a model keeps the permission chosen for the same draft.
        saved.value = configuration.copy(permissionMode = configuration.permissionMode ?: saved.value?.permissionMode)
    }

    suspend fun remove(id: String) {
        val owner = key(id)
        retired += owner
        debounceJobs.remove(owner)?.cancel()
        dirtySnapshots.remove(owner)
        loads.remove(owner)?.cancel()
        drafts.remove(owner)
        if (pickerOwner == owner) pickerOwner = null
        repository?.remove(owner)
    }

    fun beginPicker(id: String?) {
        forConversation(id)
        pickerOwner = key(id)
    }

    fun consumePicker(): ConversationComposerDraft? {
        val owner = pickerOwner ?: return null
        pickerOwner = null
        return if (owner in retired) null else drafts[owner]
    }

    companion object {
        // Production uses the ViewModel-owned repository. Nonpersistent/test
        // hosts may still preserve picker ownership across recreation.
        val Saver = mapSaver(
            save = { store: ConversationComposerDrafts ->
                store.drafts.mapValues { (_, draft) -> draft.previewText }
                    .toMutableMap().also { saved ->
                        saved["pendingOwner"] = store.pending.value
                        store.pickerOwner?.let { saved["pickerOwner"] = it }
                    }
            },
            restore = { saved -> ConversationComposerDrafts().also { store ->
                store.pending.value = saved["pendingOwner"] as? String ?: UUID.randomUUID().toString()
                store.pickerOwner = saved["pickerOwner"] as? String
                saved.forEach { (key, value) ->
                    if (key != "pickerOwner" && key != "pendingOwner") store.drafts[key] = ConversationComposerDraft().also { it.text.value = value as String }
                }
            } },
        )
    }
}
