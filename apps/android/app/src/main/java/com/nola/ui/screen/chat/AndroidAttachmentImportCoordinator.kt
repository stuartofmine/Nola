package com.nola.ui.screen.chat

import android.content.ContentResolver
import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import android.util.Base64
import com.nola.core.DocumentLimits
import com.nola.core.IntelligenceEvent
import com.nola.core.IntelligenceIngestRequest
import com.nola.core.PersonalIntelligenceCore
import java.io.ByteArrayOutputStream
import java.io.InputStream
import java.security.MessageDigest
import java.util.UUID
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive

private const val MAX_CHAT_ATTACHMENT_BYTES = 30 * 1024 * 1024
private const val CHAT_ATTACHMENT_MAX_AGE_MS = 7L * 24 * 60 * 60 * 1000L
private const val CHAT_ATTACHMENT_MAX_FILES = 200
private const val DOCX_MIME_TYPE = "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
private const val PPTX_MIME_TYPE = "application/vnd.openxmlformats-officedocument.presentationml.presentation"
private const val XLSX_MIME_TYPE = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"

internal data class AndroidAttachmentImportRequest(
    val uris: List<Uri>,
    val hostDocumentParser: (suspend (filename: String, mimeType: String, bytes: ByteArray) -> String?)? = null,
)

internal data class AndroidAttachmentImportFailure(
    val uri: Uri,
    val displayName: String,
)

internal data class AndroidAttachmentImportResult(
    val attachments: List<AndroidChatAttachment>,
    val failures: List<AndroidAttachmentImportFailure>,
) {
    val failedCount: Int
        get() = failures.size
}

internal fun interface AndroidAttachmentImporter {
    suspend fun import(request: AndroidAttachmentImportRequest): AndroidAttachmentImportResult
}

@kotlinx.serialization.Serializable
internal data class AndroidChatAttachment(
    val id: String = UUID.randomUUID().toString(),
    val name: String,
    val typeLabel: String,
    val sizeBytes: Int,
    val content: String,
    val extractionLabel: String,
    val contentDigest: String,
    val uri: String,
    val mimeType: String,
    val base64Data: String? = null,
) {
    val sizeLabel: String
        get() = when {
            sizeBytes < 1024 -> "$sizeBytes B"
            sizeBytes < 1024 * 1024 -> "%.1f KB".format(sizeBytes / 1024.0)
            else -> "%.1f MB".format(sizeBytes / (1024.0 * 1024.0))
        }
}

/**
 * Owns Android document-provider IO and attachment decoding for the chat composer.
 *
 * Input is a batch of content URIs. Output preserves URI order and reports each failed
 * source without exposing resolver, codec, or intelligence-ingest details to the UI.
 */
internal class AndroidAttachmentImportCoordinator(
    context: Context,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
) : AndroidAttachmentImporter {
    private val applicationContext = context.applicationContext
    private val contentResolver: ContentResolver = applicationContext.contentResolver
    private val intelligence by lazy { PersonalIntelligenceCore.from(applicationContext) }

    override suspend fun import(request: AndroidAttachmentImportRequest): AndroidAttachmentImportResult =
        withContext(ioDispatcher) {
            val attachments = mutableListOf<AndroidChatAttachment>()
            val failures = mutableListOf<AndroidAttachmentImportFailure>()

            request.uris.forEach { uri ->
                runCatching {
                    importOne(uri, request.hostDocumentParser).also(::recordImport)
                }
                    .onSuccess { attachment ->
                        attachments += attachment
                    }
                    .onFailure { error ->
                        val displayName = uri.lastPathSegment ?: defaultAttachmentName()
                        failures += AndroidAttachmentImportFailure(uri, displayName)
                        recordFailure(displayName, error)
                    }
            }

            AndroidAttachmentImportResult(attachments, failures)
        }

    // Context documents stay local. Reuse the chat parser without staging
    // an attachment, emitting an ingestion event or contacting a Host.
    suspend fun contextDocument(uri: Uri): Pair<String, String> = withContext(ioDispatcher) {
        val name = displayName(uri) ?: uri.lastPathSegment ?: defaultAttachmentName()
        val bytes = contentResolver.openInputStream(uri)?.use {
            readLimitedAttachmentBytes(it, context = applicationContext)
        } ?: throw java.io.IOException(applicationContext.getString(com.nola.R.string.chat_document_import_failed))
        val parsed = parseAttachment(name, contentResolver.getType(uri).orEmpty(), bytes, null)
        require(parsed.content.isNotBlank()) { applicationContext.getString(com.nola.R.string.chat_document_import_failed) }
        name to parsed.content
    }

    private suspend fun importOne(
        uri: Uri,
        hostDocumentParser: (suspend (filename: String, mimeType: String, bytes: ByteArray) -> String?)?,
    ): AndroidChatAttachment {
        val bytes = contentResolver.openInputStream(uri)?.use { input ->
            readLimitedAttachmentBytes(input, context = applicationContext)
        } ?: throw java.io.IOException(applicationContext.getString(com.nola.R.string.chat_attachment_open_stream_failed))
        val name = displayName(uri) ?: uri.lastPathSegment ?: defaultAttachmentName()
        val declaredMimeType = contentResolver.getType(uri) ?: "*/*"
        val parsed = parseAttachment(name, declaredMimeType, bytes, hostDocumentParser)
        val attachmentId = UUID.randomUUID().toString()
        val directory = java.io.File(applicationContext.filesDir, "chat-attachments").also { check(it.isDirectory || it.mkdirs()) }
        runCatching { pruneStaleChatAttachments(directory) }
        val ownedFile = java.io.File(directory, attachmentId)
        ownedFile.writeBytes(bytes)
        val ownedUri = androidx.core.content.FileProvider.getUriForFile(applicationContext,
            "${applicationContext.packageName}.fileprovider", ownedFile)
        return AndroidChatAttachment(
            id = attachmentId,
            name = name,
            typeLabel = parsed.typeLabel,
            sizeBytes = bytes.size,
            content = parsed.content,
            extractionLabel = parsed.extractionLabel,
            contentDigest = attachmentDigest(bytes),
            uri = ownedUri.toString(),
            mimeType = parsed.image?.mimeType ?: parsed.resolvedMimeType ?: declaredMimeType,
            base64Data = parsed.image?.bytes?.let { normalizedBytes ->
                Base64.encodeToString(normalizedBytes, Base64.NO_WRAP)
            },
        )
    }

    private fun displayName(uri: Uri): String? =
        contentResolver.query(uri, null, null, null, null)?.use { cursor ->
            val index = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
            if (index >= 0 && cursor.moveToFirst()) cursor.getString(index) else null
        }

    private fun defaultAttachmentName(): String =
        applicationContext.getString(com.nola.R.string.chat_attachment_default_name)

    private suspend fun parseAttachment(
        name: String,
        declaredMimeType: String,
        bytes: ByteArray,
        hostDocumentParser: (suspend (filename: String, mimeType: String, bytes: ByteArray) -> String?)?,
    ): ParsedAndroidAttachment {
        val image = prepareAndroidAttachmentImage(name, declaredMimeType, bytes, context = applicationContext)
        if (image != null) {
            return ParsedAndroidAttachment("IMAGE", "Image", "", image, image.mimeType)
        }

        val metadata = org.json.JSONObject().put("name", name).put("mime", declaredMimeType)
        val payload = com.nola.core.AgentCoreNative.nativeExtractDocument(
            metadata.toString().toByteArray(), bytes,
        )
        val result = payload?.let { org.json.JSONObject(it.decodeToString()) }
            ?: org.json.JSONObject().put("status", "unsupported")
        val format = result.optString("format", if (bytes.size >= 5 && bytes.decodeToString(0, 5) == "%PDF-") "pdf" else "unknown")
        val extension = name.substringAfterLast('.', "").uppercase()
        val mime = when (format) {
            "pdf" -> "application/pdf"
            "docx" -> DOCX_MIME_TYPE
            "ppt" -> "application/vnd.ms-powerpoint"
            "pptx" -> PPTX_MIME_TYPE
            "spreadsheet" -> if (extension == "XLSX") XLSX_MIME_TYPE else declaredMimeType
            "text" -> declaredMimeType.takeUnless { it.isBlank() || it == "*/*" } ?: "text/plain"
            else -> declaredMimeType
        }
        val coreText = result.optString("text").takeIf { result.optBoolean("extracted") && it.isNotBlank() }
        val local = if (format == "pdf" && (coreText == null || result.has("pdf_plan"))) {
            try {
                recoverPdfPages(bytes, result.optJSONObject("pdf_plan")) ?: coreText
            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                coreText
            }
        } else coreText
        val text = local ?: if (result.optString("status") == "unsupported" || format == "pdf") {
            hostDocumentParser?.invoke(name, mime, bytes)?.trim()
        } else null
        require(!text.isNullOrBlank()) {
            applicationContext.getString(com.nola.R.string.chat_document_import_failed)
        }
        val label = when (format) {
            "pdf", "docx", "pptx", "html" -> format.uppercase()
            else -> extension.ifBlank { "TEXT" }
        }
        return ParsedAndroidAttachment(
            label,
            applicationContext.getString(
                if (local != null) com.nola.R.string.chat_attachment_extractor_core
                else com.nola.R.string.chat_attachment_extractor_host
            ),
            if (text.codePointCount(0, text.length) > DocumentLimits.MAX_DOCUMENT_CHARS) {
                text.substring(0, text.offsetByCodePoints(0, DocumentLimits.MAX_DOCUMENT_CHARS))
            } else text,
            resolvedMimeType = mime,
        )
    }

    private suspend fun recoverPdfPages(bytes: ByteArray, plan: org.json.JSONObject?): String? {
        com.tom_roush.pdfbox.android.PDFBoxResourceLoader.init(applicationContext)
        val supplements = org.json.JSONArray()
        val recovery = com.tom_roush.pdfbox.pdmodel.PDDocument.load(bytes).use { document ->
            val count = minOf(document.numberOfPages, DocumentLimits.MAX_PDF_ATTACHMENT_PAGES)
            val base = plan ?: org.json.JSONObject()
                .put("pages", org.json.JSONArray(List(count) { "" }))
                .put("limited", count < document.numberOfPages)
            val pages = base.getJSONArray("pages")
            val stripper = com.tom_roush.pdfbox.text.PDFTextStripper()
            var remaining = DocumentLimits.MAX_DOCUMENT_CHARS
            for (index in 0 until minOf(pages.length(), count)) {
                currentCoroutineContext().ensureActive()
                if (pages.optString(index).isNotBlank()) continue
                stripper.startPage = index + 1
                stripper.endPage = index + 1
                val text = try {
                    stripper.getText(document).trim()
                } catch (_: java.io.IOException) {
                    continue
                }
                if (text.isEmpty()) continue
                val length = minOf(remaining + 1, text.codePointCount(0, text.length))
                val bounded = text.substring(0, text.offsetByCodePoints(0, length))
                supplements.put(org.json.JSONObject().put("page", index + 1).put("text", bounded))
                remaining -= length
                if (remaining <= 0) break
            }
            org.json.JSONObject().put("plan", base).put("supplements", supplements)
        }
        if (supplements.length() == 0) return null
        val merged = com.nola.core.AgentCoreNative.nativeExtractDocument(
            org.json.JSONObject().put("operation", "merge_pdf_pages").toString().toByteArray(),
            recovery.toString().toByteArray(),
        ) ?: return null
        val result = org.json.JSONObject(merged.decodeToString())
        return result.optString("text").takeIf {
            result.optString("format") == "pdf" && result.optBoolean("extracted") && it.isNotBlank()
        }
    }

    private fun recordImport(attachment: AndroidChatAttachment) {
        val eventId = UUID.randomUUID().toString()
        val tags = listOf(
            "attachment",
            "document",
            attachment.typeLabel.lowercase(),
            attachment.name.lowercase(),
        )
        intelligence.ingest(
            IntelligenceIngestRequest(
                events = listOf(
                    IntelligenceEvent(
                        id = eventId,
                        source = "attachment",
                        kind = "document.imported",
                        subject = attachment.contentDigest,
                        summary = applicationContext.getString(
                            com.nola.R.string.chat_attachment_import_summary,
                            attachment.name,
                            attachment.typeLabel,
                            attachment.extractionLabel,
                            attachment.sizeBytes,
                        ),
                        importance = 0.35,
                        confidence = 1.0,
                        tags = tags,
                        dedupe_key = "attachment.import.${attachment.contentDigest}",
                    ),
                ),
            ),
        )
    }

    private fun recordFailure(name: String, error: Throwable) {
        val reason = error.message ?: error::class.java.simpleName
        intelligence.ingest(
            IntelligenceIngestRequest(
                events = listOf(
                    IntelligenceEvent(
                        source = "attachment",
                        kind = "document.import_failed",
                        subject = name,
                        summary = applicationContext.getString(
                            com.nola.R.string.chat_attachment_import_failed_summary,
                            name,
                            reason,
                        ),
                        importance = 0.3,
                        confidence = 1.0,
                        tags = listOf("attachment", "failure", name.lowercase()),
                        dedupe_key = "attachment.failure.$name.$reason",
                    ),
                ),
            ),
        )
    }
}

private data class ParsedAndroidAttachment(
    val typeLabel: String,
    val extractionLabel: String,
    val content: String,
    val image: PreparedAndroidImage? = null,
    val resolvedMimeType: String? = null,
)

internal fun pruneStaleChatAttachments(
    directory: java.io.File,
    nowMs: Long = System.currentTimeMillis(),
    maxAgeMs: Long = CHAT_ATTACHMENT_MAX_AGE_MS,
    maxFiles: Int = CHAT_ATTACHMENT_MAX_FILES,
) {
    if (!directory.isDirectory) return
    val files = directory.listFiles()
        ?.filter { it.isFile && !java.nio.file.Files.isSymbolicLink(it.toPath()) }
        .orEmpty()
    val retained = mutableListOf<java.io.File>()
    for (file in files) {
        if (nowMs - file.lastModified() > maxAgeMs) {
            file.delete()
        } else {
            retained += file
        }
    }
    if (retained.size > maxFiles) {
        retained.sortBy { it.lastModified() }
        val excess = retained.size - maxFiles
        for (index in 0 until excess) {
            retained[index].delete()
        }
    }
}

private fun attachmentDigest(bytes: ByteArray): String =
    MessageDigest.getInstance("SHA-256")
        .digest(bytes)
        .joinToString("") { byte -> "%02x".format(byte) }

internal fun readLimitedAttachmentBytes(
    input: InputStream,
    maximumBytes: Int = MAX_CHAT_ATTACHMENT_BYTES,
    context: Context? = null,
): ByteArray {
    val output = ByteArrayOutputStream()
    val buffer = ByteArray(DEFAULT_BUFFER_SIZE)
    var remaining = maximumBytes + 1
    while (remaining > 0) {
        val read = input.read(buffer, 0, minOf(buffer.size, remaining))
        if (read <= 0) break
        output.write(buffer, 0, read)
        remaining -= read
    }
    val bytes = output.toByteArray()
    require(bytes.size <= maximumBytes) {
        val mb = maximumBytes / (1024 * 1024)
        val limitLabel = if (mb > 0) "$mb MB" else "${maxOf(1, maximumBytes / 1024)} KB"
        context?.getString(com.nola.R.string.chat_attachment_exceeds_limit, limitLabel)
            ?: "Attachment exceeds the $limitLabel limit"
    }
    return bytes
}
