// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.chat

import android.content.Context
import androidx.core.content.FileProvider
import com.nola.core.NolaJson
import com.nola.domain.model.ChatRole
import com.nola.domain.model.ConversationMessage
import com.nola.domain.projection.ConversationProjectionV1.Part.Attachment
import com.nola.data.remote.api.encodeUrlSegment
import com.nola.domain.model.ModelAttachment
import com.nola.domain.projection.ConversationProjectionV1
import java.io.File
import java.io.FileOutputStream
import java.security.MessageDigest
import java.util.Base64
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.contentOrNull

internal fun attachmentTypeLabel(name: String, mime: String?): String {
    val type = mime?.substringBefore(';')?.trim()?.lowercase()
    val extension = type?.let { android.webkit.MimeTypeMap.getSingleton().getExtensionFromMimeType(it) }
        ?: name.substringAfterLast('.', "").takeIf { it.length in 1..10 && it.all(Char::isLetterOrDigit) }
    return extension?.uppercase().orEmpty()
}

internal fun attachmentSizeLabel(sizeBytes: Int): String = when {
    sizeBytes < 0 -> ""
    sizeBytes < 1024 -> "$sizeBytes B"
    sizeBytes < 1024 * 1024 -> "%.1f KB".format(sizeBytes / 1024.0)
    else -> "%.1f MB".format(sizeBytes / (1024.0 * 1024.0))
}

/** Older turns sent documents and media separately. Only reuse the display metadata
 * of the corresponding occurrence. The original is always opened by its Core id. */
internal fun ConversationMessage.userAttachments(): List<MessageAttachment> {
    if (role != ChatRole.user) return emptyList()
    val rows = decodeMessageAttachments(meta).toMutableList()
    for (part in canonicalParts.filterIsInstance<Attachment>().distinctBy { it.attachmentId }) {
        val mime = part.mimeType.orEmpty()
        val slot = rows.indexOfFirst {
            it.original == null && it.name == part.name && (mime.isBlank() || it.mimeType.equals(mime, ignoreCase = true))
        }.takeIf { it >= 0 } ?: rows.indexOfFirst { it.original == null && it.name == part.name }
        val previous = rows.getOrNull(slot)
        val label = previous?.type?.takeUnless { '/' in it } ?: attachmentTypeLabel(part.name, mime)
        val row = MessageAttachment(part.name, label, previous?.sizeBytes ?: -1, part.uri, mime, part)
        if (previous != null) rows[slot] = row else rows.add(row)
    }
    return rows
}

internal const val RESOURCE_CHUNK_BYTES = 768 * 1024

@Serializable
private data class ResourceChunk(
    @SerialName("conversation_id") val owner: String,
    @SerialName("resource_id") val id: String,
    val filename: String,
    @SerialName("mime_type") val mime: String,
    val sha256: String,
    @SerialName("total_bytes") val total: Long,
    @SerialName("offset_bytes") val offset: Long,
    @SerialName("next_offset_bytes") val next: Long,
    @SerialName("end_of_content") val end: Boolean,
    @SerialName("data_base64") val data: String,
)

private fun MessageDigest.hexDigest() = digest().joinToString("") { "%02x".format(it) }

private fun File.matchesOriginal(head: ResourceChunk): Boolean {
    if (!isFile || length() != head.total) return false
    val hash = MessageDigest.getInstance("SHA-256")
    inputStream().buffered().use { stream ->
        val buffer = ByteArray(64 * 1024)
        while (true) {
            val count = stream.read(buffer)
            if (count < 0) break
            hash.update(buffer, 0, count)
        }
    }
    return hash.hexDigest() == head.sha256
}

internal fun Attachment.requireOwner(owner: String) {
    val id = attachmentId
    require(id.startsWith("doc-") && java.util.UUID.fromString(id.drop(4)).toString().equals(id.drop(4), ignoreCase = true))
    require(uri == "/api/chat/conversations/" + encodeUrlSegment(owner) + "/resources/" + id)
}

private class OriginalReader(
    val owner: String, val id: String, val read: suspend (Long) -> JsonObject,
) {
    private suspend fun chunk(offset: Long): ResourceChunk {
        currentCoroutineContext().ensureActive()
        val block = NolaJson.Default.decodeFromJsonElement(ResourceChunk.serializer(), read(offset))
        require(block.owner == owner && block.id == id && block.offset == offset)
        require(block.total in 1L..MAX_CHAT_ATTACHMENT_BYTES.toLong())
        require(block.next in (offset + 1)..minOf(block.total, offset + RESOURCE_CHUNK_BYTES))
        require(block.end == (block.next == block.total))
        require(block.data.length.toLong() == (block.next - offset + 2) / 3 * 4)
        return block
    }

    suspend fun head(): ResourceChunk {
        val head = chunk(0)
        require(head.sha256.matches(Regex("[0-9a-f]{64}")))
        require(head.filename.isNotBlank() && head.filename !in setOf(".", "..") &&
            head.filename.none { it == '/' || it == '\\' || it.isISOControl() })
        return head
    }

    suspend fun copyVerified(head: ResourceChunk, write: (ByteArray) -> Unit) {
        val digest = MessageDigest.getInstance("SHA-256")
        var block = head
        while (true) {
            currentCoroutineContext().ensureActive()
            require(block.total == head.total && block.sha256 == head.sha256 &&
                block.filename == head.filename && block.mime == head.mime)
            val bytes = Base64.getDecoder().decode(block.data)
            require(bytes.size.toLong() == block.next - block.offset)
            write(bytes)
            digest.update(bytes)
            if (block.end) break
            block = chunk(block.next)
        }
        check(digest.hexDigest() == head.sha256)
    }
}

/** Reuse the admitted bytes directly. Importing a JPEG again would change its digest. */
internal suspend fun ConversationProjectionV1.Message.restoreOriginals(
    owner: String, read: suspend (String, Long) -> JsonObject,
): List<ModelAttachment> {
    val originals = parts.filterIsInstance<Attachment>()
    require(attachmentRecords.size == originals.size)
    if (!attachmentPayload.isNullOrBlank()) {
        require(originals.isNotEmpty())
        val previous = decodeMessageAttachments(mapOf("nola.attachments" to attachmentPayload))
        // Legacy turns could group documents and images separately. Check multiplicity, not names as IDs.
        require(previous.isEmpty() || previous.map { it.name }.sorted() == originals.map { it.name }.sorted())
    }
    require(originals.distinctBy { it.attachmentId }.size == originals.size)
    return originals.mapIndexed { index, part ->
        part.requireOwner(owner)
        val record = attachmentRecords[index]
        require(record["resourceId"] == JsonPrimitive(part.attachmentId))
        val reader = OriginalReader(owner, part.attachmentId) { offset -> read(part.attachmentId, offset) }
        val head = reader.head()
        require(head.filename == part.name && head.mime == part.mimeType)
        require(record["sha256"] == JsonPrimitive(head.sha256) && record["byteCount"] == JsonPrimitive(head.total))
        val bytes = ByteArray(head.total.toInt())
        var offset = 0
        reader.copyVerified(head) { block ->
            block.copyInto(bytes, offset)
            offset += block.size
        }
        val text = listOf("extracted_text", "extractedText", "text").firstNotNullOfOrNull {
            (record[it] as? JsonPrimitive)?.contentOrNull
        }
        ModelAttachment(head.filename, head.mime, Base64.getEncoder().encodeToString(bytes), text)
    }
}

/** A cache hit still needs an authorized read of the live resource from the same store. */
internal suspend fun conversationAttachmentPreview(
    context: Context, source: String, owner: String, id: String,
    read: suspend (Long) -> JsonObject,
): AndroidInlinePreviewRequest {
    val reader = OriginalReader(owner, id, read)
    val head = reader.head()
    val key = MessageDigest.getInstance("SHA-256").apply {
        update(listOf(source, owner, id, head.sha256).joinToString("\u0000").toByteArray())
    }.hexDigest()
    val root = File(context.cacheDir, "export/conversation-attachments")
    val directory = File(root, key)
    check(directory.mkdirs() || directory.isDirectory)
    val target = File(directory, sanitizeAttachmentFileName(head.filename))
    if (!target.matchesOriginal(head)) {
        val partial = File.createTempFile("resource-", ".part", directory)
        try {
            FileOutputStream(partial).use { output -> reader.copyVerified(head) { output.write(it) } }
            check(partial.length() == head.total)
            currentCoroutineContext().ensureActive()
            check(partial.renameTo(target))
        } finally {
            partial.delete()
        }
    }
    directory.setLastModified(System.currentTimeMillis())
    pruneStaleChatAttachments(root)
    val uri = FileProvider.getUriForFile(context, context.packageName + ".fileprovider", target)
    return AndroidInlinePreviewRequest(uri.toString(), head.mime, head.filename, head.total.toInt())
}
