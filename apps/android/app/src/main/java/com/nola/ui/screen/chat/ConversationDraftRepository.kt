package com.nola.ui.screen.chat

import com.nola.core.NolaJson
import java.io.File
import java.util.UUID
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.withContext

/** Device-local store scope is the app's private canonical-store container.
 * Conversation IDs are local canonical IDs, never unscoped remote Run IDs. */
internal class ConversationDraftRepository(
    private val root: File,
    private val attachmentAuthority: String,
    private val runtimeBridge: com.nola.data.local.AndroidApplicationRuntime? = null,
    private val mirrorWriter: ((conversationId: String, draftText: String) -> Unit)? = runtimeBridge?.let { rt ->
        { conversationId, draftText ->
            rt.patchConversationControlState(
                conversationId,
                com.nola.data.local.ConversationControlPatch(draftText = draftText),
            )
        }
    },
) {
    private fun conversationIdFor(key: String): String? {
        key.removePrefix("conversation:")
            .takeIf { key.startsWith("conversation:") && it.isNotBlank() }
            ?.let { return it }
        if (key.startsWith("draft:")) {
            return bindings().entries
                .firstOrNull { it.value == key }
                ?.key
                ?.takeIf { it.isNotBlank() }
        }
        return null
    }
    companion object {
        private val disk = java.util.concurrent.Executors.newSingleThreadExecutor { task ->
            Thread(task, "conversation-drafts-disk").apply { isDaemon = true }
        }
        private val dispatcher = disk.asCoroutineDispatcher()
    }
    @Serializable data class Configuration(val model: com.nola.domain.model.ModelInfo?, val parameters: com.nola.domain.model.ModelParameters,
        val userConfigured: Boolean = true, val hostBinding: com.nola.domain.model.ExecutionHostBinding? = null,
        /** Chosen for this draft. Null follows the default. */
        val permissionMode: com.nola.core.AndroidAgentPermissionMode? = null)
    @Serializable data class Snapshot(val text: String = "", val attachments: List<AndroidChatAttachment> = emptyList(), val missingAttachments: Int = 0, val configuration: Configuration? = null, val mentions: List<InlineExpertMention> = emptyList(), @kotlinx.serialization.Transient val mirrorError: String? = null)
    data class SubmissionRevision(val owner: String, val revision: Long?)
    @Serializable private data class AttachmentRef(val id: String, val digest: String)
    @Serializable private data class Manifest(val owner: String, val revision: Long, val deleted: Boolean = false,
        val text: String = "", val attachments: List<AttachmentRef> = emptyList(), val configuration: Configuration? = null)
    class Conflict : IllegalStateException("Draft changed in another window or was deleted. Your local input is preserved; copy it before reopening.")
    private val revisions = mutableMapOf<String, Long?>()
    private val json = NolaJson.Strict
    private fun digest(value: String): String = java.security.MessageDigest.getInstance("SHA-256").digest(value.toByteArray())
            .joinToString("") { "%02x".format(it) }
    private fun file(key: String): File = File(root, "${digest(key)}.json")
    // Keep the published manifest readable by older clients. Only the sidecar for
    // the exact committed revision can supply identities for its visible text.
    private fun mentionFile(manifest: File, revision: Long) = File(root, "${manifest.nameWithoutExtension}.$revision.mentions.json")
    private fun atomicWrite(file: File, text: String) {
        check(root.isDirectory || root.mkdirs())
        val temporary = File.createTempFile("draft-", ".tmp", root)
        try {
            temporary.outputStream().use { it.write(text.toByteArray()); it.fd.sync() }
            java.nio.file.Files.move(temporary.toPath(), file.toPath(),
                java.nio.file.StandardCopyOption.REPLACE_EXISTING, java.nio.file.StandardCopyOption.ATOMIC_MOVE)
        } finally { temporary.delete() }
    }
    private fun <T> locked(body: () -> T): T {
        check(root.isDirectory || root.mkdirs())
        return java.io.RandomAccessFile(File(root, ".lock"), "rw").use { handle ->
            handle.channel.lock().use { body() }
        }
    }
    // UI ownership only: a prepared empty conversation keeps the exact same
    // draft object/files, including import callbacks and CAS revisions.
    private fun bindings(): Map<String, String> = File(root, "conversation-owners.json").takeIf { it.exists() }
        ?.let { json.decodeFromString<Map<String, String>>(it.readText()) }.orEmpty().also { values ->
            require(values.keys.all { it.isNotBlank() } && values.values.all { it.startsWith("draft:") })
            require(values.values.distinct().size == values.size)
        }
    suspend fun conversationOwners(): Map<String, String> = withContext(dispatcher) { locked { bindings() } }
    suspend fun bindConversation(conversationId: String, owner: String) = withContext(dispatcher) {
        val toSync = locked {
            require(conversationId.isNotBlank() && owner.startsWith("draft:"))
            val current = bindings()
            current[conversationId]?.let {
                require(it == owner)
                return@locked manifest(owner)
            }
            require(owner !in current.values && manifest("conversation:$conversationId") == null)
            validateRevision(owner)
            val existing = manifest(owner)
            if (mirrorWriter != null && existing != null && !existing.deleted && existing.text.isNotEmpty()) {
                atomicWrite(mirrorMarker(existing), "")
            }
            atomicWrite(File(root, "conversation-owners.json"), json.encodeToString(current + (conversationId to owner)))
            existing
        }
        if (toSync != null) {
            runCatching { syncDraft(toSync, conversationId) }
        }
    }
    suspend fun pendingOwner(): String = withContext(dispatcher) { locked {
        val index = File(root, "pending-owner.json")
        val owner = if (index.exists()) json.decodeFromString<String>(index.readText()).also { UUID.fromString(it) } else null
        if (owner == null || manifest("draft:$owner")?.deleted == true || "draft:$owner" in bindings().values) createPendingOwner() else owner
    } }
    private fun createPendingOwner(): String = UUID.randomUUID().toString().also {
        atomicWrite(File(root, "pending-owner.json"), json.encodeToString(it))
    }
    suspend fun newPendingOwner(): String = withContext(dispatcher) { locked { createPendingOwner() } }
    private fun manifest(key: String): Manifest? = file(key).takeIf { it.exists() }?.let {
        json.decodeFromString<Manifest>(it.readText()).also { value -> require(value.owner == key && value.revision > 0) }
    }
    suspend fun load(key: String): Snapshot? = withContext(dispatcher) { locked { loadFromDisk(key) } }
    private fun loadFromDisk(key: String): Snapshot? {
        val manifest = manifest(key)
        revisions[key] = manifest?.revision
        if (manifest == null) {
            val convId = conversationIdFor(key)
            val rt = runtimeBridge
            if (convId != null && rt != null) {
                val remoteText = rt.conversationRuntimeSnapshot(convId).control.draftText
                if (remoteText.isNotEmpty()) {
                    return Snapshot(text = remoteText)
                }
            }
            return null
        }
        if (manifest.deleted) return null
        var missing = 0
        val attachments = manifest.attachments.mapNotNull { reference ->
            try {
            val id = reference.id
            UUID.fromString(id)
            val encoded = file("attachment:$id:${reference.digest}").readText()
            require(digest(encoded) == reference.digest)
            json.decodeFromString<AndroidChatAttachment>(encoded).also { attachment ->
                require(attachment.id == id && attachment.uri.startsWith("content://$attachmentAuthority/chat_attachments/"))
            }
            } catch (_: Exception) { missing++; null }
        }
        val mentions = mentionFile(file(key), manifest.revision).takeIf { it.exists() }?.let {
            json.decodeFromString<List<InlineExpertMention>>(it.readText()).also { refs -> inlineSelection(manifest.text, refs) }
        }.orEmpty()
        val mirrorError = try {
            conversationIdFor(key)?.let { syncDraft(manifest, it) }
            null
        } catch (error: Exception) {
            error.localizedMessage ?: error.toString()
        }
        return Snapshot(manifest.text, attachments, missing, manifest.configuration.takeIf { key.startsWith("draft:") }, mentions, mirrorError)
    }
    private data class DiskSaveResult(
        val submissionRevision: SubmissionRevision,
        val manifest: Manifest,
        val conversationId: String?,
    )

    suspend fun conditionalSave(key: String, value: Snapshot): SubmissionRevision = withContext(dispatcher) {
        val committed = locked { saveToDisk(key, value) }
        if (committed.conversationId != null) {
            runCatching { syncDraft(committed.manifest, committed.conversationId) }
        }
        committed.submissionRevision
    }

    private fun saveToDisk(key: String, value: Snapshot): DiskSaveResult {
        // Imported files must be app-owned content references, never external
        // provider grants whose lifetime ends at process restart.
        require(value.attachments.all { it.uri.startsWith("content://$attachmentAuthority/chat_attachments/") })
        require(value.text.toByteArray().size <= 4_000_000 && value.attachments.size <= 100)
        require(json.encodeToString(value).toByteArray().size <= 8_000_000)
        require(value.configuration == null || key.startsWith("draft:"))
        value.configuration?.hostBinding?.let { com.nola.data.repository.validateExecutionHostBinding(it) }
        val previous = manifest(key)
        if (previous?.deleted == true || previous?.revision != revisions[key]) throw Conflict()
        val revision = Math.addExact(previous?.revision ?: 0L, 1L)
        val references = value.attachments.map { attachment ->
            UUID.fromString(attachment.id)
            val encoded = json.encodeToString(attachment)
            val reference = AttachmentRef(attachment.id, digest(encoded))
            val resource = file("attachment:${reference.id}:${reference.digest}")
            if (!resource.exists()) atomicWrite(resource, encoded)
            else require(resource.readText() == encoded)
            reference
        }
        val manifestFile = file(key)
        val records = mentionFile(manifestFile, revision)
        if (value.mentions.isNotEmpty()) atomicWrite(records, json.encodeToString(value.mentions))
        else java.nio.file.Files.deleteIfExists(records.toPath())
        val updated = Manifest(key, revision, text = value.text, attachments = references, configuration = value.configuration)
        val conversationId = conversationIdFor(key)
        if (mirrorWriter != null && conversationId != null &&
            (previous?.text != value.text || mirrorMarker(previous).exists())) {
            atomicWrite(mirrorMarker(updated), "")
        }
        atomicWrite(manifestFile, json.encodeToString(updated))
        revisions[key] = revision
        previous?.let {
            java.nio.file.Files.deleteIfExists(mentionFile(manifestFile, it.revision).toPath())
            java.nio.file.Files.deleteIfExists(mirrorMarker(it).toPath())
            cleanUnusedAttachments(it.attachments - references.toSet())
        }
        return DiskSaveResult(SubmissionRevision(key, revision), updated, conversationId)
    }
    private fun mirrorMarker(value: Manifest) = File(root, "${file(value.owner).nameWithoutExtension}.${value.revision}.pending")

    private fun syncDraft(value: Manifest, conversationId: String) {
        val marker = mirrorMarker(value)
        val writer = mirrorWriter
        if (writer == null || !marker.exists()) return
        writer(conversationId, value.text)
        java.nio.file.Files.deleteIfExists(marker.toPath())
    }

    private fun cleanUnusedAttachments(removed: List<AttachmentRef>) {
        if (removed.isEmpty()) return
        val unused = removed.toMutableSet()
        // Published attachment blobs are shared across owners. Collect references
        // under the same lock as manifest commits before unlinking any candidate.
        val entries = root.listFiles() ?: throw java.io.IOException(root.path)
        for (entry in entries) {
            if (entry.extension != "json" || entry.nameWithoutExtension.length != 64) continue
            val obj = json.parseToJsonElement(entry.readText()) as? kotlinx.serialization.json.JsonObject ?: continue
            if (!obj.containsKey("owner") || !obj.containsKey("revision")) continue
            val manifest = json.decodeFromString<Manifest>(obj.toString())
            if (!manifest.deleted) unused.removeAll(manifest.attachments.toSet())
            if (unused.isEmpty()) return
        }
        for (reference in unused) {
            java.nio.file.Files.deleteIfExists(file("attachment:${reference.id}:${reference.digest}").toPath())
        }
    }

    suspend fun remove(key: String) = withContext(dispatcher) {
        val conversationId = locked { removeFromDisk(key) }
        val writer = mirrorWriter
        if (conversationId != null && writer != null) {
            runCatching { writer(conversationId, "") }
        }
    }
    private fun validateRevision(key: String, allowObservedDeleted: Boolean = false) {
        val current = manifest(key)
        if (current?.revision != revisions[key]) throw Conflict()
        if (!allowObservedDeleted && current?.deleted == true) throw Conflict()
    }
    suspend fun submissionRevision(key: String): SubmissionRevision = withContext(dispatcher) { locked {
        validateRevision(key, allowObservedDeleted = true)
        SubmissionRevision(key, revisions[key])
    } }
    suspend fun validateForSubmission(frozen: SubmissionRevision) = withContext(dispatcher) { locked {
        val current = manifest(frozen.owner)
        // Later accepted edits by this repository may coexist with the frozen
        // send. A foreign window or tombstone still invalidates the read.
        if (current?.deleted == true || (current?.revision != frozen.revision && current?.revision != revisions[frozen.owner])) throw Conflict()
    } }
    suspend fun retireForSubmission(frozen: SubmissionRevision): SubmissionRevision? = withContext(dispatcher) {
        val committed = locked {
            val current = manifest(frozen.owner)
            if (current?.deleted == true || current?.revision != frozen.revision) return@locked null
            // Submission clears exactly this version, not the owner. A new edit
            // queued while this IO runs must remain writable, including pending drafts.
            // Explicit deletion alone creates a tombstone.
            saveToDisk(frozen.owner, Snapshot())
        } ?: return@withContext null
        if (committed.conversationId != null) {
            runCatching { syncDraft(committed.manifest, committed.conversationId) }
        }
        committed.submissionRevision
    }
    private fun removeFromDisk(key: String): String? {
            val conversationId = conversationIdFor(key)
            val previous = manifest(key)
            val revision = Math.addExact(previous?.revision ?: 0L, 1L)
            val manifestFile = file(key)
            atomicWrite(manifestFile, json.encodeToString(Manifest(key, revision, deleted = true)))
            revisions[key] = revision
            previous?.let {
                java.nio.file.Files.deleteIfExists(mentionFile(manifestFile, it.revision).toPath())
                java.nio.file.Files.deleteIfExists(mirrorMarker(it).toPath())
                cleanUnusedAttachments(it.attachments)
            }
            if (key.startsWith("draft:")) {
                val index = File(root, "pending-owner.json")
                val current = if (index.exists()) json.decodeFromString<String>(index.readText()) else null
                if (key == "draft:$current") createPendingOwner()
            }
            return conversationId
    }
}
